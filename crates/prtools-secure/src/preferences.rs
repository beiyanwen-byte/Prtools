//! 严格、仅本机的偏好存储。
//!
//! 逐条对应 `prtools/app/preferences_store.py`：
//! - 不读环境变量、遗留 `.github-app.json` 或仓库配置；
//! - 严格 JSON：拒绝非对象顶层、拒绝任何层级重复键（`preferences_duplicate_key`）、
//!   拒绝 NaN/Infinity 常量、非法 UTF-8/语法（`preferences_malformed`）、
//!   孤立代理转义（`preferences_invalid`）；
//! - 拒绝 credential 类字段（含分隔符 / camelCase 拆词 / `github|gh|oauth` 前缀组合）
//!   → `preferences_secret_field`，错误文案绝不回显字段值；
//! - 已知字段 schema 校验（client ID 语法、tag rules、branch/reviewer selections、
//!   desktop_pr_workflow）；
//! - 进程内互斥 + 跨进程 sidecar 文件锁 + 同目录临时文件 fsync + 冲突检查 + 原子替换；
//! - 输出与 Python `json.dump(ensure_ascii=False, indent=2)` + 结尾换行兼容。
//!
//! 已知受控差异：`desktop_pr_workflow` 文本字段长度/字符校验与 Python 一致使用
//! Unicode 标量计数；字符串 casefold 使用 `to_lowercase` 近似 Python `str.casefold`。

use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::Write;
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

use prtools_common::stage_timing::StageTimer;
use prtools_proto::ErrorCode;

/// 偏好文件值（`serde_json::Value` 别名，供 crate 外公共 API 使用）。
pub type PreferencesValue = serde_json::Value;

/// 偏好文件支持的顶层字段（preferences_store.py:22-26）。
pub const SUPPORTED_FIELDS: &[&str] = &[
    "repo",
    "base",
    "base_ref",
    "reviewers",
    "desktop_configured",
    "github_app_client_id",
    "desktop_pr_workflow",
    "desktop_branch_selections",
    "desktop_reviewer_selections",
    "desktop_tag_rules",
];

/// 疑似 secret 的词（preferences_store.py:27-35）。
const SECRET_FIELD_NAMES: &[&str] = &[
    "token",
    "tokens",
    "secret",
    "secrets",
    "privatekey",
    "credential",
    "credentials",
    "password",
    "passwd",
    "devicecode",
    "usercode",
    "authorization",
    "pat",
    "personalaccesstoken",
    "accesstoken",
    "refreshtoken",
    "bearertoken",
    "idtoken",
    "apikey",
    "accesskey",
    "secretkey",
    "clientsecret",
    "authorizationcode",
    "accesstokens",
    "refreshtokens",
    "apikeys",
    "accesskeys",
    "clientsecrets",
];
const SECRET_FIELD_PREFIXES: &[&str] = &["github", "gh", "oauth"];

// 固定错误文案（preferences_store.py 对应行）。
const MSG_DUPLICATE: &str = "The preferences file contains duplicate JSON keys.";
const MSG_MALFORMED: &str = "The preferences file is malformed. Fix it before sign-in.";
const MSG_UNREADABLE: &str = "The preferences file could not be read safely.";
const MSG_UNCONFIGURED: &str =
    "GitHub App sign-in is not configured. Add the public client ID to the installation preferences.";
const MSG_CLIENT_ID_INVALID: &str = "The public GitHub App client ID is missing or invalid.";
const MSG_INVALID_DOCUMENT: &str = "The preferences file must contain a JSON object.";
const MSG_INVALID_UNICODE: &str = "Preferences contain invalid Unicode text.";
const MSG_SECRET_FIELD: &str =
    "Preferences must not contain credentials or authorization codes.";
const MSG_LOCK_FAILED: &str =
    "The preferences could not be locked safely. The existing file was not replaced.";
const MSG_SAVE_FAILED: &str =
    "The preferences could not be saved safely. The existing file was not replaced.";
const MSG_CONFLICT: &str =
    "The preferences changed while they were being saved. Reload them and try again.";

/// 固定、可安全展示的偏好错误。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PreferencesError {
    pub code: ErrorCode,
    pub message: &'static str,
}

impl PreferencesError {
    pub fn new(code: ErrorCode, message: &'static str) -> Self {
        Self { code, message }
    }

    /// 线协议错误码字符串（与 Python `error.code` 逐字一致）。
    pub fn code(&self) -> &'static str {
        self.code.wire_name()
    }

    /// 安全展示文案（不含用户输入/凭据值）。
    pub fn message(&self) -> &str {
        self.message
    }
}

impl std::fmt::Display for PreferencesError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.message)
    }
}

impl std::error::Error for PreferencesError {}

fn invalid(message: &'static str) -> PreferencesError {
    PreferencesError::new(ErrorCode::PreferencesInvalid, message)
}

fn secret_error() -> PreferencesError {
    PreferencesError::new(ErrorCode::PreferencesSecretField, MSG_SECRET_FIELD)
}

fn malformed() -> PreferencesError {
    PreferencesError::new(ErrorCode::PreferencesMalformed, MSG_MALFORMED)
}

// ---------------------------------------------------------------------------
// install_path / client ID
// ---------------------------------------------------------------------------

fn lexical_absolute(path: &Path) -> PathBuf {
    let absolute = if path.is_absolute() {
        path.to_path_buf()
    } else {
        match std::env::current_dir() {
            Ok(cwd) => cwd.join(path),
            Err(_) => path.to_path_buf(),
        }
    };
    let mut normalized = PathBuf::new();
    for component in absolute.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                normalized.pop();
            }
            other => normalized.push(other.as_os_str()),
        }
    }
    normalized
}

/// 偏好文件位置（preferences_store.py:42-47）。
///
/// `module_file` 为 `Some` 时按 Python `install_path(module_file)`：
/// 解析路径所在目录；若目录名是 `app` 则取上一级，返回 `<root>/.preferences.json`。
/// `None` 时按 design Q4/BR-05：GUI 可执行文件所在目录的 `.preferences.json`。
pub fn install_path(module_file: Option<&Path>) -> PathBuf {
    match module_file {
        Some(file) => {
            let location = lexical_absolute(file);
            let directory = location.parent().unwrap_or_else(|| Path::new(""));
            let root = if directory.file_name().and_then(|n| n.to_str()) == Some("app") {
                directory.parent().unwrap_or(directory)
            } else {
                directory
            };
            root.join(".preferences.json")
        }
        None => {
            let exe_dir = std::env::current_exe()
                .ok()
                .and_then(|p| p.parent().map(|d| d.to_path_buf()))
                .unwrap_or_else(|| PathBuf::from("."));
            exe_dir.join(".preferences.json")
        }
    }
}

/// client ID 语法校验（preferences_store.py:50-55）。
///
/// `(?:[A-Za-z0-9]+(?:-[A-Za-z0-9]+)*|Iv1\.[A-Za-z0-9]+)`，长度 ≤256。
pub fn validate_client_id(value: &serde_json::Value) -> bool {
    let text = match value.as_str() {
        Some(text) => text,
        None => return false,
    };
    if text.len() > 256 || !text.is_ascii() {
        return false;
    }
    if let Some(rest) = text.strip_prefix("Iv1.") {
        return !rest.is_empty() && rest.bytes().all(|b| b.is_ascii_alphanumeric());
    }
    let mut parts = text.split('-');
    let first = match parts.next() {
        Some(part) if !part.is_empty() => part,
        _ => return false,
    };
    if !first.bytes().all(|b| b.is_ascii_alphanumeric()) {
        return false;
    }
    for part in parts {
        if part.is_empty() || !part.bytes().all(|b| b.is_ascii_alphanumeric()) {
            return false;
        }
    }
    true
}

// ---------------------------------------------------------------------------
// 严格 JSON 解析器
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum JsonError {
    Syntax,
    DuplicateKey,
}

struct StrictParser<'a> {
    text: &'a str,
    bytes: &'a [u8],
    pos: usize,
    has_surrogate: bool,
}

impl<'a> StrictParser<'a> {
    fn new(text: &'a str) -> Self {
        Self {
            text,
            bytes: text.as_bytes(),
            pos: 0,
            has_surrogate: false,
        }
    }

    fn parse_document(mut self) -> Result<(serde_json::Value, bool), JsonError> {
        self.skip_ws();
        let value = self.parse_value(0)?;
        self.skip_ws();
        if self.pos != self.bytes.len() {
            return Err(JsonError::Syntax);
        }
        Ok((value, self.has_surrogate))
    }

    fn skip_ws(&mut self) {
        while let Some(&byte) = self.bytes.get(self.pos) {
            match byte {
                b' ' | b'\t' | b'\n' | b'\r' => self.pos += 1,
                _ => break,
            }
        }
    }

    fn peek(&self) -> Option<u8> {
        self.bytes.get(self.pos).copied()
    }

    fn parse_value(&mut self, depth: usize) -> Result<serde_json::Value, JsonError> {
        if depth > 512 {
            return Err(JsonError::Syntax);
        }
        self.skip_ws();
        match self.peek() {
            Some(b'{') => self.parse_object(depth),
            Some(b'[') => self.parse_array(depth),
            Some(b'"') => Ok(serde_json::Value::String(self.parse_string()?)),
            Some(b't') => {
                self.expect_literal("true")?;
                Ok(serde_json::Value::Bool(true))
            }
            Some(b'f') => {
                self.expect_literal("false")?;
                Ok(serde_json::Value::Bool(false))
            }
            Some(b'n') => {
                self.expect_literal("null")?;
                Ok(serde_json::Value::Null)
            }
            Some(b'-') | Some(b'0'..=b'9') => self.parse_number(),
            _ => Err(JsonError::Syntax),
        }
    }

    fn expect_literal(&mut self, literal: &str) -> Result<(), JsonError> {
        if self.text[self.pos..].starts_with(literal) {
            self.pos += literal.len();
            Ok(())
        } else {
            Err(JsonError::Syntax)
        }
    }

    fn parse_object(&mut self, depth: usize) -> Result<serde_json::Value, JsonError> {
        self.pos += 1; // '{'
        self.skip_ws();
        let mut map = serde_json::Map::new();
        if self.peek() == Some(b'}') {
            self.pos += 1;
            return Ok(serde_json::Value::Object(map));
        }
        loop {
            self.skip_ws();
            if self.peek() != Some(b'"') {
                return Err(JsonError::Syntax);
            }
            let key = self.parse_string()?;
            self.skip_ws();
            if self.peek() != Some(b':') {
                return Err(JsonError::Syntax);
            }
            self.pos += 1;
            let value = self.parse_value(depth + 1)?;
            if map.contains_key(&key) {
                return Err(JsonError::DuplicateKey);
            }
            map.insert(key, value);
            self.skip_ws();
            match self.peek() {
                Some(b',') => {
                    self.pos += 1;
                }
                Some(b'}') => {
                    self.pos += 1;
                    return Ok(serde_json::Value::Object(map));
                }
                _ => return Err(JsonError::Syntax),
            }
        }
    }

    fn parse_array(&mut self, depth: usize) -> Result<serde_json::Value, JsonError> {
        self.pos += 1; // '['
        self.skip_ws();
        let mut items = Vec::new();
        if self.peek() == Some(b']') {
            self.pos += 1;
            return Ok(serde_json::Value::Array(items));
        }
        loop {
            let value = self.parse_value(depth + 1)?;
            items.push(value);
            self.skip_ws();
            match self.peek() {
                Some(b',') => {
                    self.pos += 1;
                }
                Some(b']') => {
                    self.pos += 1;
                    return Ok(serde_json::Value::Array(items));
                }
                _ => return Err(JsonError::Syntax),
            }
        }
    }

    fn parse_number(&mut self) -> Result<serde_json::Value, JsonError> {
        let start = self.pos;
        if self.peek() == Some(b'-') {
            self.pos += 1;
        }
        match self.peek() {
            Some(b'0') => {
                self.pos += 1;
            }
            Some(b'1'..=b'9') => {
                self.pos += 1;
                while matches!(self.peek(), Some(b'0'..=b'9')) {
                    self.pos += 1;
                }
            }
            _ => return Err(JsonError::Syntax),
        }
        if self.peek() == Some(b'.') {
            self.pos += 1;
            if !matches!(self.peek(), Some(b'0'..=b'9')) {
                return Err(JsonError::Syntax);
            }
            while matches!(self.peek(), Some(b'0'..=b'9')) {
                self.pos += 1;
            }
        }
        if matches!(self.peek(), Some(b'e') | Some(b'E')) {
            self.pos += 1;
            if matches!(self.peek(), Some(b'+') | Some(b'-')) {
                self.pos += 1;
            }
            if !matches!(self.peek(), Some(b'0'..=b'9')) {
                return Err(JsonError::Syntax);
            }
            while matches!(self.peek(), Some(b'0'..=b'9')) {
                self.pos += 1;
            }
        }
        let token = &self.text[start..self.pos];
        let number: serde_json::Number =
            serde_json::from_str(token).map_err(|_| JsonError::Syntax)?;
        Ok(serde_json::Value::Number(number))
    }

    fn parse_hex4(&mut self) -> Result<u16, JsonError> {
        if self.pos + 4 > self.bytes.len() {
            return Err(JsonError::Syntax);
        }
        let mut value: u16 = 0;
        for _ in 0..4 {
            let byte = self.bytes[self.pos];
            let digit = match byte {
                b'0'..=b'9' => (byte - b'0') as u16,
                b'a'..=b'f' => (byte - b'a' + 10) as u16,
                b'A'..=b'F' => (byte - b'A' + 10) as u16,
                _ => return Err(JsonError::Syntax),
            };
            value = (value << 4) | digit;
            self.pos += 1;
        }
        Ok(value)
    }

    fn peek_hex4(&self, offset: usize) -> Option<u16> {
        if offset + 4 > self.bytes.len() {
            return None;
        }
        let mut value: u16 = 0;
        for index in 0..4 {
            let byte = self.bytes[offset + index];
            let digit = match byte {
                b'0'..=b'9' => (byte - b'0') as u16,
                b'a'..=b'f' => (byte - b'a' + 10) as u16,
                b'A'..=b'F' => (byte - b'A' + 10) as u16,
                _ => return None,
            };
            value = (value << 4) | digit;
        }
        Some(value)
    }

    fn parse_string(&mut self) -> Result<String, JsonError> {
        self.pos += 1; // opening quote
        let mut result = String::new();
        loop {
            let byte = match self.peek() {
                Some(byte) => byte,
                None => return Err(JsonError::Syntax),
            };
            match byte {
                b'"' => {
                    self.pos += 1;
                    return Ok(result);
                }
                b'\\' => {
                    self.pos += 1;
                    let escape = self.peek().ok_or(JsonError::Syntax)?;
                    self.pos += 1;
                    match escape {
                        b'"' => result.push('"'),
                        b'\\' => result.push('\\'),
                        b'/' => result.push('/'),
                        b'b' => result.push('\u{0008}'),
                        b'f' => result.push('\u{000c}'),
                        b'n' => result.push('\n'),
                        b'r' => result.push('\r'),
                        b't' => result.push('\t'),
                        b'u' => {
                            let first = self.parse_hex4()?;
                            if (0xD800..=0xDBFF).contains(&first) {
                                // 高代理：只有紧随其后的 \uXXXX 低代理才合并。
                                let next_is_escape =
                                    self.bytes.get(self.pos) == Some(&b'\\')
                                        && self.bytes.get(self.pos + 1) == Some(&b'u');
                                let low = if next_is_escape {
                                    self.peek_hex4(self.pos + 2)
                                } else {
                                    None
                                };
                                if let Some(low) = low {
                                    if (0xDC00..=0xDFFF).contains(&low) {
                                        self.pos += 6;
                                        let combined = 0x10000
                                            + (((first as u32) - 0xD800) << 10)
                                            + ((low as u32) - 0xDC00);
                                        if let Some(ch) = char::from_u32(combined) {
                                            result.push(ch);
                                        } else {
                                            self.has_surrogate = true;
                                            result.push('\u{FFFD}');
                                        }
                                    } else {
                                        self.has_surrogate = true;
                                        result.push('\u{FFFD}');
                                    }
                                } else {
                                    self.has_surrogate = true;
                                    result.push('\u{FFFD}');
                                }
                            } else if (0xDC00..=0xDFFF).contains(&first) {
                                self.has_surrogate = true;
                                result.push('\u{FFFD}');
                            } else {
                                result.push(char::from_u32(first as u32).unwrap_or('\u{FFFD}'));
                            }
                        }
                        _ => return Err(JsonError::Syntax),
                    }
                }
                0x00..=0x1f => return Err(JsonError::Syntax),
                0x20..=0x7f => {
                    result.push(byte as char);
                    self.pos += 1;
                }
                _ => {
                    let ch = self.text[self.pos..].chars().next().ok_or(JsonError::Syntax)?;
                    result.push(ch);
                    self.pos += ch.len_utf8();
                }
            }
        }
    }
}

// ---------------------------------------------------------------------------
// 文档校验
// ---------------------------------------------------------------------------

fn is_control_char(ch: char) -> bool {
    (ch as u32) < 32 || ch == '\u{7f}'
}

fn is_secret_alias(candidate: &str) -> bool {
    if SECRET_FIELD_NAMES.contains(&candidate) {
        return true;
    }
    for prefix in SECRET_FIELD_PREFIXES {
        if let Some(rest) = candidate.strip_prefix(prefix) {
            if SECRET_FIELD_NAMES.contains(&rest) {
                return true;
            }
        }
    }
    false
}

/// 对齐 preferences_store.py:98-121：按分隔符与 camel/Pascal 边界拆词，
/// 连续 1..=3 个词的组合命中别名集即拒绝。
fn key_looks_secret(key: &str) -> bool {
    let chars: Vec<char> = key.chars().collect();
    let mut normalized = String::new();
    for index in 0..chars.len() {
        let current = chars[index];
        if index > 0 {
            let previous = chars[index - 1];
            let next_lower = chars
                .get(index + 1)
                .is_some_and(|next| next.is_ascii_lowercase());
            let boundary = (previous.is_ascii_lowercase() || previous.is_ascii_digit())
                && current.is_ascii_uppercase()
                || (previous.is_ascii_uppercase()
                    && current.is_ascii_uppercase()
                    && next_lower);
            if boundary {
                normalized.push(' ');
            }
        }
        if current.is_ascii() {
            normalized.push(current.to_ascii_lowercase());
        } else {
            normalized.push(' ');
        }
    }
    let words: Vec<&str> = normalized
        .split(|ch: char| !(ch.is_ascii_lowercase() || ch.is_ascii_digit()))
        .filter(|word| !word.is_empty())
        .collect();
    for start in 0..words.len() {
        for length in 1..=3 {
            if start + length > words.len() {
                break;
            }
            let mut candidate = String::new();
            for word in &words[start..start + length] {
                candidate.push_str(word);
            }
            if is_secret_alias(&candidate) {
                return true;
            }
        }
    }
    false
}

fn reject_secret_fields(value: &serde_json::Value) -> Result<(), PreferencesError> {
    match value {
        serde_json::Value::Object(map) => {
            for (key, item) in map {
                if key_looks_secret(key) {
                    return Err(secret_error());
                }
                reject_secret_fields(item)?;
            }
            Ok(())
        }
        serde_json::Value::Array(items) => {
            for item in items {
                reject_secret_fields(item)?;
            }
            Ok(())
        }
        _ => Ok(()),
    }
}

/// `[A-Za-z0-9_-]{1,39}/[A-Za-z0-9_.-]{1,100}`，且仓库名不是 `.`/`..`；
/// 返回 casefold 后的去重键。
fn repository_casefold(repository: &str) -> Option<String> {
    let (owner, name) = repository.split_once('/')?;
    if name.contains('/') {
        return None;
    }
    if owner.is_empty()
        || owner.len() > 39
        || !owner
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
    {
        return None;
    }
    if name.is_empty()
        || name.len() > 100
        || !name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'.' || b == b'-')
    {
        return None;
    }
    if name == "." || name == ".." {
        return None;
    }
    Some(repository.to_lowercase())
}

fn validate_known_fields(value: &serde_json::Value) -> Result<(), PreferencesError> {
    let map = match value.as_object() {
        Some(map) => map,
        None => return Err(invalid(MSG_INVALID_DOCUMENT)),
    };

    for field in ["repo", "base", "base_ref"] {
        if let Some(item) = map.get(field) {
            if !item.is_string() {
                return Err(invalid("A text preference has an invalid value."));
            }
        }
    }
    if let Some(reviewers) = map.get("reviewers") {
        let valid = reviewers.is_string()
            || reviewers
                .as_array()
                .is_some_and(|items| items.iter().all(|item| item.is_string()));
        if !valid {
            return Err(invalid("The reviewer preference has an invalid value."));
        }
    }
    if let Some(configured) = map.get("desktop_configured") {
        if !configured.is_boolean() {
            return Err(invalid(
                "The desktop configuration preference has an invalid value.",
            ));
        }
    }
    if let Some(client_id) = map.get("github_app_client_id") {
        if !validate_client_id(client_id) {
            return Err(PreferencesError::new(
                ErrorCode::GithubAppClientIdInvalid,
                MSG_CLIENT_ID_INVALID,
            ));
        }
    }

    // desktop_tag_rules（preferences_store.py:155-174）
    let empty_object = serde_json::Map::new();
    let rules_map = match map.get("desktop_tag_rules") {
        Some(item) => item
            .as_object()
            .ok_or_else(|| invalid("The local tag rules are invalid."))?,
        None => &empty_object,
    };
    if rules_map
        .keys()
        .any(|key| key != "branch_filter" && key != "suggestions")
    {
        return Err(invalid("The local tag rules are invalid."));
    }
    let branch_filter = match rules_map.get("branch_filter") {
        Some(item) => item
            .as_str()
            .ok_or_else(|| invalid("The local tag rules are invalid."))?,
        None => "",
    };
    if branch_filter.chars().count() > 255
        || branch_filter.chars().any(is_control_char)
    {
        return Err(invalid("The local tag rules are invalid."));
    }
    let empty_suggestions = Vec::new();
    let suggestions = match rules_map.get("suggestions") {
        Some(item) => item
            .as_array()
            .ok_or_else(|| invalid("The local tag rules are invalid."))?,
        None => &empty_suggestions,
    };
    if suggestions.len() > 50 {
        return Err(invalid("The local tag rules are invalid."));
    }
    let mut rule_branches: HashSet<String> = HashSet::new();
    for rule in suggestions {
        let rule_map = match rule.as_object() {
            Some(map) => map,
            None => return Err(invalid("A local tag suggestion rule is invalid.")),
        };
        if rule_map.len() != 3
            || !rule_map.contains_key("branch")
            || !rule_map.contains_key("prefix")
            || !rule_map.contains_key("suffix")
        {
            return Err(invalid("A local tag suggestion rule is invalid."));
        }
        let branch = match rule_map.get("branch").and_then(|v| v.as_str()) {
            Some(value) => value,
            None => return Err(invalid("A local tag suggestion rule is invalid.")),
        };
        let prefix = match rule_map.get("prefix").and_then(|v| v.as_str()) {
            Some(value) => value,
            None => return Err(invalid("A local tag suggestion rule is invalid.")),
        };
        let suffix = match rule_map.get("suffix").and_then(|v| v.as_str()) {
            Some(value) => value,
            None => return Err(invalid("A local tag suggestion rule is invalid.")),
        };
        if branch.is_empty()
            || branch.chars().count() > 255
            || prefix.chars().count() > 100
            || suffix.chars().count() > 100
            || branch.chars().any(is_control_char)
            || prefix.chars().any(is_control_char)
            || suffix.chars().any(is_control_char)
            || rule_branches.contains(branch)
        {
            return Err(invalid("A local tag suggestion rule is invalid."));
        }
        rule_branches.insert(branch.to_string());
    }

    // desktop_branch_selections（preferences_store.py:176-193）
    let empty_array = Vec::new();
    let selections = match map.get("desktop_branch_selections") {
        Some(item) => item
            .as_array()
            .ok_or_else(|| invalid("The saved branch selections are invalid."))?,
        None => &empty_array,
    };
    if selections.len() > 1000 {
        return Err(invalid("The saved branch selections are invalid."));
    }
    let mut seen_repositories: HashSet<String> = HashSet::new();
    for selection in selections {
        let selection_map = match selection.as_object() {
            Some(map) => map,
            None => return Err(invalid("A saved branch selection is invalid.")),
        };
        if selection_map.len() != 3
            || !selection_map.contains_key("repository")
            || !selection_map.contains_key("base_branch")
            || !selection_map.contains_key("source_branch")
        {
            return Err(invalid("A saved branch selection is invalid."));
        }
        let repository = match selection_map.get("repository").and_then(|v| v.as_str()) {
            Some(value) => value,
            None => return Err(invalid("A saved repository identity is invalid.")),
        };
        let folded = match repository_casefold(repository) {
            Some(value) if !seen_repositories.contains(&value) => value,
            _ => return Err(invalid("A saved repository identity is invalid.")),
        };
        seen_repositories.insert(folded);
        for field in ["base_branch", "source_branch"] {
            let valid = selection_map
                .get(field)
                .and_then(|v| v.as_str())
                .is_some_and(|value| value.chars().count() <= 255);
            if !valid {
                return Err(invalid("A saved branch name is invalid."));
            }
        }
    }

    // desktop_reviewer_selections（preferences_store.py:195-218）
    let reviewer_selections = match map.get("desktop_reviewer_selections") {
        Some(item) => item
            .as_array()
            .ok_or_else(|| invalid("The saved reviewer selections are invalid."))?,
        None => &empty_array,
    };
    if reviewer_selections.len() > 1000 {
        return Err(invalid("The saved reviewer selections are invalid."));
    }
    let mut seen_reviewer_repositories: HashSet<String> = HashSet::new();
    for selection in reviewer_selections {
        let selection_map = match selection.as_object() {
            Some(map) => map,
            None => return Err(invalid("A saved reviewer selection is invalid.")),
        };
        if selection_map.len() != 2
            || !selection_map.contains_key("repository")
            || !selection_map.contains_key("reviewers")
        {
            return Err(invalid("A saved reviewer selection is invalid."));
        }
        let repository = match selection_map.get("repository").and_then(|v| v.as_str()) {
            Some(value) => value,
            None => return Err(invalid("A saved repository identity is invalid.")),
        };
        let folded = match repository_casefold(repository) {
            Some(value) if !seen_reviewer_repositories.contains(&value) => value,
            _ => return Err(invalid("A saved repository identity is invalid.")),
        };
        seen_reviewer_repositories.insert(folded);
        let reviewers = match selection_map.get("reviewers").and_then(|v| v.as_array()) {
            Some(items) if items.len() <= 50 => items,
            _ => return Err(invalid("A saved reviewer selection is invalid.")),
        };
        let mut seen_logins: HashSet<String> = HashSet::new();
        for login in reviewers {
            let login = match login.as_str() {
                Some(value) => value,
                None => return Err(invalid("A saved reviewer login is invalid.")),
            };
            let folded_login = login.to_lowercase();
            if login.is_empty()
                || login.chars().count() > 39
                || login.chars().any(is_control_char)
                || seen_logins.contains(&folded_login)
            {
                return Err(invalid("A saved reviewer login is invalid."));
            }
            seen_logins.insert(folded_login);
        }
    }

    // desktop_pr_workflow（preferences_store.py:220-249）
    let workflow = match map.get("desktop_pr_workflow") {
        Some(item) => item,
        None => return Ok(()),
    };
    let workflow_map = match workflow.as_object() {
        Some(map) => map,
        None => return Err(invalid("The desktop workflow preference is invalid.")),
    };
    for field in [
        "repository",
        "base_branch",
        "source_branch",
        "title",
        "body",
        "local_repository_path",
    ] {
        if let Some(item) = workflow_map.get(field) {
            if !item.is_string() {
                return Err(invalid(
                    "A desktop workflow text preference has an invalid value.",
                ));
            }
        }
    }
    if let Some(path) = workflow_map.get("local_repository_path").and_then(|v| v.as_str()) {
        if path.chars().count() > 4096 {
            return Err(invalid("The saved local repository path is too long."));
        }
    }
    if let Some(reviewers) = workflow_map.get("reviewers") {
        if !reviewers.is_null() {
            let valid = reviewers
                .as_array()
                .is_some_and(|items| items.iter().all(|item| item.is_string()));
            if !valid {
                return Err(invalid(
                    "The desktop workflow reviewer preference is invalid.",
                ));
            }
        }
    }
    Ok(())
}

fn validate_document(value: &serde_json::Value) -> Result<(), PreferencesError> {
    if !value.is_object() {
        return Err(invalid(MSG_INVALID_DOCUMENT));
    }
    reject_secret_fields(value)?;
    validate_known_fields(value)
}

/// 对齐 preferences_store.py:263-292：Rust `serde_json::Value` 已排除非 JSON 值、
/// 非有限浮点与非字符串键；这里仅做防御性数值/递归检查。
fn validate_json_value(value: &serde_json::Value) -> Result<(), PreferencesError> {
    match value {
        serde_json::Value::Number(number) => {
            if let Some(float) = number.as_f64() {
                if !float.is_finite() {
                    return Err(invalid("Preferences contain a non-finite number."));
                }
            }
            Ok(())
        }
        serde_json::Value::Array(items) => {
            for item in items {
                validate_json_value(item)?;
            }
            Ok(())
        }
        serde_json::Value::Object(map) => {
            for item in map.values() {
                validate_json_value(item)?;
            }
            Ok(())
        }
        _ => Ok(()),
    }
}

// ---------------------------------------------------------------------------
// 读
// ---------------------------------------------------------------------------

fn parse_strict(text: &str) -> Result<serde_json::Value, PreferencesError> {
    let (value, has_surrogate) = match StrictParser::new(text).parse_document() {
        Ok(result) => result,
        Err(JsonError::DuplicateKey) => {
            return Err(PreferencesError::new(
                ErrorCode::PreferencesDuplicateKey,
                MSG_DUPLICATE,
            ))
        }
        Err(JsonError::Syntax) => return Err(malformed()),
    };
    if has_surrogate {
        return Err(invalid(MSG_INVALID_UNICODE));
    }
    validate_document(&value)?;
    Ok(value)
}

fn read_raw(
    path: &Path,
    missing_ok: bool,
) -> Result<(Option<Vec<u8>>, serde_json::Value), PreferencesError> {
    let raw = match fs::read(path) {
        Ok(raw) => raw,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            if missing_ok {
                return Ok((
                    None,
                    serde_json::Value::Object(serde_json::Map::new()),
                ));
            }
            return Err(PreferencesError::new(
                ErrorCode::GithubAppUnconfigured,
                MSG_UNCONFIGURED,
            ));
        }
        Err(_) => {
            return Err(PreferencesError::new(
                ErrorCode::PreferencesUnreadable,
                MSG_UNREADABLE,
            ))
        }
    };
    let text = std::str::from_utf8(&raw).map_err(|_| malformed())?;
    let value = parse_strict(text)?;
    Ok((Some(raw), value))
}

/// 读取并校验偏好文件（preferences_store.py:330-333）。
pub fn read_preferences(path: &Path) -> Result<serde_json::Value, PreferencesError> {
    let timer = StageTimer::start("fs.preferences.read");
    let result = read_raw(path, false).map(|(_, value)| value);
    timer.finish_result(&result, |_| "failed", None, None);
    result
}

/// 读取公开 client ID（preferences_store.py:336-344）；不读环境变量/遗留文件。
pub fn get_client_id(path: &Path) -> Result<String, PreferencesError> {
    let value = read_preferences(path)?;
    let client_id = value.get("github_app_client_id");
    let valid = client_id.is_some_and(validate_client_id);
    if !valid {
        return Err(PreferencesError::new(
            ErrorCode::GithubAppUnconfigured,
            MSG_UNCONFIGURED,
        ));
    }
    Ok(client_id.and_then(|v| v.as_str()).unwrap_or("").to_string())
}

// ---------------------------------------------------------------------------
// 写（锁 + 合并 + 原子替换）
// ---------------------------------------------------------------------------

static WRITE_LOCK: Mutex<()> = Mutex::new(());
static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

struct InterprocessLock {
    file: fs::File,
}

impl Drop for InterprocessLock {
    fn drop(&mut self) {
        let _ = self.file.unlock();
    }
}

fn lock_error() -> PreferencesError {
    PreferencesError::new(ErrorCode::PreferencesSaveFailed, MSG_LOCK_FAILED)
}

fn save_failed() -> PreferencesError {
    PreferencesError::new(ErrorCode::PreferencesSaveFailed, MSG_SAVE_FAILED)
}

fn conflict_error() -> PreferencesError {
    PreferencesError::new(ErrorCode::PreferencesConflict, MSG_CONFLICT)
}

fn acquire_interprocess_lock(path: &Path) -> Result<InterprocessLock, PreferencesError> {
    let file_name = path.file_name().ok_or_else(lock_error)?;
    let mut lock_name = file_name.to_os_string();
    lock_name.push(".lock");
    let lock_path = path.with_file_name(lock_name);
    let mut options = fs::OpenOptions::new();
    options.create(true).read(true).write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let file = options.open(&lock_path).map_err(|_| lock_error())?;
    file.lock().map_err(|_| lock_error())?;
    Ok(InterprocessLock { file })
}

fn merge_preferences(
    existing: &serde_json::Value,
    changes: &serde_json::Map<String, serde_json::Value>,
    merge: bool,
) -> Result<serde_json::Value, PreferencesError> {
    let mut updated = if merge {
        existing.as_object().cloned().unwrap_or_default()
    } else {
        serde_json::Map::new()
    };
    for (key, value) in changes {
        if !SUPPORTED_FIELDS.contains(&key.as_str()) {
            continue;
        }
        if key == "desktop_pr_workflow" && merge && value.is_object() {
            let mut combined = match updated.get(key) {
                Some(serde_json::Value::Object(previous)) => previous.clone(),
                _ => serde_json::Map::new(),
            };
            if let Some(incoming) = value.as_object() {
                for (field, field_value) in incoming {
                    combined.insert(field.clone(), field_value.clone());
                }
            }
            updated.insert(key.clone(), serde_json::Value::Object(combined));
        } else if (key == "desktop_branch_selections"
            || key == "desktop_reviewer_selections")
            && merge
        {
            let mut single = serde_json::Map::new();
            single.insert(key.clone(), value.clone());
            validate_known_fields(&serde_json::Value::Object(single))?;
            let mut combined = match updated.get(key) {
                Some(serde_json::Value::Array(previous)) => previous.clone(),
                _ => Vec::new(),
            };
            let mut positions: HashMap<String, usize> = HashMap::new();
            for (index, item) in combined.iter().enumerate() {
                if let Some(repository) = item.get("repository").and_then(|v| v.as_str()) {
                    positions.insert(repository.to_lowercase(), index);
                }
            }
            if let Some(incoming) = value.as_array() {
                for item in incoming {
                    let repository = item
                        .get("repository")
                        .and_then(|v| v.as_str())
                        .unwrap_or("")
                        .to_lowercase();
                    if let Some(&position) = positions.get(&repository) {
                        combined[position] = item.clone();
                    } else {
                        positions.insert(repository, combined.len());
                        combined.push(item.clone());
                    }
                }
            }
            updated.insert(key.clone(), serde_json::Value::Array(combined));
        } else {
            updated.insert(key.clone(), value.clone());
        }
    }
    let updated_value = serde_json::Value::Object(updated);
    validate_document(&updated_value)?;
    Ok(updated_value)
}

fn create_temp_file(parent: &Path) -> Result<(PathBuf, fs::File), PreferencesError> {
    for _ in 0..100 {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let counter = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
        let name = format!(
            ".preferences.{}.{}.{}.tmp",
            std::process::id(),
            nanos,
            counter
        );
        let path = parent.join(name);
        let mut options = fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        match options.open(&path) {
            Ok(file) => return Ok((path, file)),
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(_) => return Err(save_failed()),
        }
    }
    Err(save_failed())
}

fn write_atomic(
    path: &Path,
    original_raw: Option<&[u8]>,
    updated: &serde_json::Value,
) -> Result<(), PreferencesError> {
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    let parent = if parent.as_os_str().is_empty() {
        Path::new(".")
    } else {
        parent
    };
    let mut serialized =
        serde_json::to_string_pretty(updated).map_err(|_| save_failed())?;
    serialized.push('\n');

    let (temp_path, mut file) = create_temp_file(parent)?;
    let result: Result<(), PreferencesError> = (|| {
        file.write_all(serialized.as_bytes())
            .map_err(|_| save_failed())?;
        file.flush().map_err(|_| save_failed())?;
        file.sync_all().map_err(|_| save_failed())?;
        drop(file);

        let current_raw = match fs::read(path) {
            Ok(bytes) => Some(bytes),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
            Err(_) => return Err(save_failed()),
        };
        if current_raw.as_deref() != original_raw {
            return Err(conflict_error());
        }
        fs::rename(&temp_path, path).map_err(|_| save_failed())?;
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temp_path);
    }
    result
}

/// 保存偏好（preferences_store.py:427-480）。
///
/// 语义：先校验 changes（对象、JSON 值、secret 字段）→ 进程锁 + 跨进程 sidecar
/// 文件锁 → 读取现有文件 → only_if_missing 过滤 → 合并/校验 → 同目录临时文件
/// 写入 + fsync → 冲突检测 → 原子替换；任何失败旧文件不被替换。
pub fn save_preferences(
    changes: &serde_json::Value,
    path: &Path,
    merge: bool,
    only_if_missing: bool,
) -> Result<(), PreferencesError> {
    let timer = StageTimer::start("fs.preferences.write");
    let result = save_preferences_inner(changes, path, merge, only_if_missing);
    timer.finish_result(&result, |_| "failed", None, None);
    result
}

fn save_preferences_inner(
    changes: &serde_json::Value,
    path: &Path,
    merge: bool,
    only_if_missing: bool,
) -> Result<(), PreferencesError> {
    if only_if_missing && !merge {
        return Err(invalid("Only-if-missing updates require merge mode."));
    }
    let changes_map = changes
        .as_object()
        .ok_or_else(|| invalid("Preferences changes must be a JSON object."))?;
    validate_json_value(changes)?;
    reject_secret_fields(changes)?;

    let _process_guard = WRITE_LOCK
        .lock()
        .unwrap_or_else(|poison| poison.into_inner());
    let _file_lock = acquire_interprocess_lock(path)?;

    let (original_raw, existing) = read_raw(path, true)?;
    let effective: serde_json::Map<String, serde_json::Value> = if only_if_missing {
        let existing_map = existing.as_object();
        changes_map
            .iter()
            .filter(|(key, _)| {
                !existing_map.is_some_and(|map| map.contains_key(key.as_str()))
            })
            .map(|(key, value)| (key.clone(), value.clone()))
            .collect()
    } else {
        changes_map.clone()
    };
    if only_if_missing && effective.is_empty() {
        return Ok(());
    }
    let updated = merge_preferences(&existing, &effective, merge)?;
    write_atomic(path, original_raw.as_deref(), &updated)
}

/// 内容凭据门槛（desktop_backend.py:2073 语义）：保存/创建前拒绝包含疑似凭据的文本。
pub fn ensure_no_secret_content(text: &str) -> Result<(), PreferencesError> {
    if prtools_common::contains_secret(text) {
        return Err(PreferencesError::new(
            ErrorCode::ContentContainsSecret,
            "Remove credential-like content before saving or creating.",
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "prtools-secure-unit-{}-{}-{}",
            tag,
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn secret_word_splitting_matches_python_cases() {
        for alias in [
            "pat",
            "github_pat",
            "GITHUB-PAT",
            "githubpat",
            "GitHubPAT",
            "personal_access_token",
            "accessToken",
            "refresh_token",
            "accesstokens",
            "refresh_tokens",
            "github.p-a-t",
            "githubaccesstoken",
            "oauthRefreshToken",
            "secret",
            "client_secret",
            "api_key",
            "githubApiKey",
            "githubapikey",
            "access-key",
            "accesskey",
            "secret_key",
            "private_key",
            "password",
            "device_code",
            "user_code",
            "authorization",
        ] {
            assert!(key_looks_secret(alias), "alias should be rejected: {alias}");
        }
        for benign in [
            "repo",
            "base",
            "base_ref",
            "reviewers",
            "desktop_configured",
            "github_app_client_id",
            "desktop_pr_workflow",
            "desktop_branch_selections",
            "desktop_reviewer_selections",
            "desktop_tag_rules",
            "pattern",
            "path",
            "compatible",
            "secretary",
            "tokenization",
            "keyboard",
            "monkey",
        ] {
            assert!(
                !key_looks_secret(benign),
                "benign key should be accepted: {benign}"
            );
        }
    }

    #[test]
    fn strict_parser_distinguishes_duplicate_and_malformed() {
        assert_eq!(
            StrictParser::new(r#"{"repo":"one","repo":"two"}"#)
                .parse_document()
                .unwrap_err(),
            JsonError::DuplicateKey
        );
        assert_eq!(
            StrictParser::new(r#"{"nested":{"a":1,"a":2}}"#)
                .parse_document()
                .unwrap_err(),
            JsonError::DuplicateKey
        );
        for raw in [
            r#"{"repo":NaN}"#,
            r#"{"repo":Infinity}"#,
            r#"{"repo":"ok""#,
            r#"{"repo":"a" "b"}"#,
            r#"{"repo":01}"#,
        ] {
            assert_eq!(
                StrictParser::new(raw).parse_document().unwrap_err(),
                JsonError::Syntax,
                "raw = {raw}"
            );
        }
        let (value, surrogate) = StrictParser::new(r#"{"repo":"\ud800"}"#)
            .parse_document()
            .unwrap();
        assert!(surrogate);
        assert!(value.is_object());
        let (value, surrogate) = StrictParser::new(r#"{"repo":"\ud83d\ude00"}"#)
            .parse_document()
            .unwrap();
        assert!(!surrogate);
        assert_eq!(value["repo"], json!("\u{1F600}"));
    }

    #[test]
    fn conflict_detection_preserves_external_change() {
        let dir = temp_dir("conflict");
        let path = dir.join(".preferences.json");
        fs::write(&path, br#"{"repo":"before"}"#).unwrap();
        // 直接调用 write_atomic 并伪造 original_raw 与现状不一致。
        let updated = json!({"repo": "after"});
        let error = write_atomic(&path, Some(br#"{"repo":"other"}"#), &updated).unwrap_err();
        assert_eq!(error.code(), "preferences_conflict");
        assert_eq!(fs::read(&path).unwrap(), br#"{"repo":"before"}"#.to_vec());
        let leftovers: Vec<_> = fs::read_dir(&dir)
            .unwrap()
            .filter_map(|entry| entry.ok())
            .filter(|entry| {
                let name = entry.file_name();
                let name = name.to_string_lossy();
                name.starts_with(".preferences.") && name.ends_with(".tmp")
            })
            .collect();
        assert!(leftovers.is_empty(), "no temp files left");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn merge_order_and_empty_reviewer_choice() {
        let existing = json!({
            "desktop_reviewer_selections": [
                {"repository": "owner/repo-a", "reviewers": ["a"]},
                {"repository": "owner/repo-b", "reviewers": ["b"]}
            ]
        });
        let mut changes = serde_json::Map::new();
        changes.insert(
            "desktop_reviewer_selections".into(),
            json!([{"repository": "OWNER/REPO-A", "reviewers": []}]),
        );
        let updated = merge_preferences(&existing, &changes, true).unwrap();
        assert_eq!(
            updated["desktop_reviewer_selections"],
            json!([
                {"repository": "OWNER/REPO-A", "reviewers": []},
                {"repository": "owner/repo-b", "reviewers": ["b"]}
            ])
        );
    }
}
