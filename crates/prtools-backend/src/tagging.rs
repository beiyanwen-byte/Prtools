//! 在线 Tag 动作（desktop_backend.py:1764-1948）：`_pom_tag_suggestion` /
//! `_online_tag_workflow` / `prepare_online_tag` / `suggest_tag_name` /
//! `create_remote_tag`。

use std::collections::BTreeSet;
use std::time::Duration;

use prtools_github::validate::branch_valid;
use prtools_gitops::tags::{allows_tag_creation, uses_pom_tag_suggestion, DEPLOY_WORKFLOW, PUSH_WORKFLOW};
use prtools_proto::{BackendError, ErrorCode};
use serde_json::{json, Value};

use crate::support;
use crate::{session_lost, DesktopBackend};

/// pom.xml 版本建议失败的固定文案（desktop_backend.py:1765）。
const POM_MESSAGE: &str = "Could not read a valid project version from the selected branch's root pom.xml; enter a tag manually.";
/// 远端 tag 列表读取失败的固定文案（desktop_backend.py:1858-1859）。
const TAG_SUGGESTION_MESSAGE: &str =
    "Could not check origin tags for a suggested version; enter a name manually.";
/// 建议版本非法的固定文案（desktop_backend.py:1868-1869）。
const INVALID_SUGGESTION_MESSAGE: &str =
    "The next suggested version is not a valid Git tag name.";

impl DesktopBackend {
    /// `prepare_online_tag`（desktop_backend.py:1807-1819）。
    pub fn prepare_online_tag(&mut self, branch: &str) -> Result<Value, BackendError> {
        self.online_tag_target = None;
        let cached: BTreeSet<&str> = self
            .branch_display
            .branches
            .iter()
            .map(|row| row.name.as_str())
            .collect();
        if !self.freeze_branches || !cached.contains(branch) {
            return Err(BackendError::with_message(
                ErrorCode::BranchUnverified,
                "Select a cached branch after a failed Fetch.",
            ));
        }
        let api = self.api()?;
        let repository = self.repository_name().expect("connected").to_string();
        self.online_tag_workflow(&api, branch, &repository)?;
        let tip = api
            .branch_tip(&repository, branch)
            .map_err(|error| self.raise_api_error(error))?;
        self.check_checkout()?;
        let sha = tip.get("sha").and_then(Value::as_str).unwrap_or("").to_string();
        self.online_tag_target = Some((branch.to_string(), sha));
        Ok(tip)
    }

    /// `_online_tag_workflow`（desktop_backend.py:1801-1805）。
    fn online_tag_workflow(
        &self,
        api: &prtools_github::GitHubAPI,
        branch: &str,
        repository: &str,
    ) -> Result<Vec<String>, BackendError> {
        let online = api
            .workflow_files(repository)
            .map_err(|error| self.raise_api_error_clone(&error))?;
        let mut files: Vec<String> = Vec::new();
        if let Some(names) = online.as_array() {
            for name in names {
                if let Some(name) = name.as_str() {
                    if (name == DEPLOY_WORKFLOW || name == PUSH_WORKFLOW)
                        && !files.iter().any(|existing: &String| existing == name)
                    {
                        files.push(name.to_string());
                    }
                }
            }
        }
        files.sort();
        let local = self.branch_display.workflow_files.as_ref();
        if local != Some(&files) || !allows_tag_creation(&files, branch) {
            return Err(BackendError::with_message(
                ErrorCode::TagWorkflowUnavailable,
                "GitHub workflow differs from the supported local workflow.",
            ));
        }
        Ok(files)
    }

    /// `suggest_tag_name`（desktop_backend.py:1821-1875）。
    pub fn suggest_tag_name(&mut self, branch: &str) -> Result<Value, BackendError> {
        let online = self
            .online_tag_target
            .as_ref()
            .map(|(target_branch, _)| target_branch == branch)
            .unwrap_or(false);
        let files: Vec<String>;
        let sha: String;
        if online {
            files = self.branch_display.workflow_files.clone().unwrap_or_default();
            sha = self
                .online_tag_target
                .as_ref()
                .map(|(_, sha)| sha.clone())
                .unwrap_or_default();
        } else {
            // 与 Python 短路顺序一致：先 branch_fresh，再分支归属。
            if !self.branch_fresh()? {
                return Err(BackendError::with_message(
                    ErrorCode::BranchUnverified,
                    "Fetch origin and select a remote branch first.",
                ));
            }
            let branch_names: BTreeSet<String> =
                self.branches.iter().map(|row| row.name.clone()).collect();
            if !branch_names.contains(branch) {
                return Err(BackendError::with_message(
                    ErrorCode::BranchUnverified,
                    "Fetch origin and select a remote branch first.",
                ));
            }
            files = self.require_tag_workflow(branch)?;
            sha = self
                .branches
                .iter()
                .find(|row| row.name == branch)
                .map(|row| row.sha.clone())
                .unwrap_or_default();
        }
        if uses_pom_tag_suggestion(&files, branch) {
            return self.pom_tag_suggestion(&sha);
        }
        let settings = self.load_settings()?;
        let rules = settings.get("tag_rules").cloned().unwrap_or_else(|| json!({}));
        let rule = rules
            .get("suggestions")
            .and_then(Value::as_array)
            .and_then(|items| {
                items.iter().find(|item| {
                    item.get("branch").and_then(Value::as_str) == Some(branch)
                })
            })
            .cloned();
        let refreshed = branch == "env-d1" && !online;
        let (prefix, suffix): (String, String) = if let Some(rule) = &rule {
            (
                rule.get("prefix").and_then(Value::as_str).unwrap_or("").to_string(),
                rule.get("suffix").and_then(Value::as_str).unwrap_or("").to_string(),
            )
        } else if files == [DEPLOY_WORKFLOW.to_string()] {
            ("v1.0.".to_string(), "-2b4".to_string())
        } else {
            return Ok(json!({"suggestion": "", "matched_count": 0}));
        };
        if refreshed {
            self.fetch_remote_tags()?;
        }
        let cached_names = if self.tags_fresh {
            self.remote_tag_names.clone()
        } else {
            None
        };
        let cached = !online && (cached_names.is_some() || self.tag_truth.is_some());
        let names: Vec<String> = if cached {
            match &cached_names {
                Some(names) => names.iter().cloned().collect(),
                None => self
                    .tag_truth
                    .as_ref()
                    .map(|truth| truth.keys().cloned().collect())
                    .unwrap_or_default(),
            }
        } else {
            match self.origin_tag_targets_checked(true, false) {
                Ok((targets, _)) => targets.keys().cloned().collect(),
                Err(error) => {
                    if session_lost(&error) {
                        return Err(error);
                    }
                    return Err(BackendError::with_message(
                        ErrorCode::TagSuggestionUnavailable,
                        TAG_SUGGESTION_MESSAGE,
                    ));
                }
            }
        };
        let mut best: Option<String> = None;
        let mut matched_count = 0usize;
        for name in &names {
            if name.chars().count() > 255 {
                continue;
            }
            if let Some(digits) = match_version(&prefix, &suffix, name) {
                matched_count += 1;
                let normalized = normalize_digits(digits);
                match &best {
                    Some(current) => {
                        if support::compare_decimal(&normalized, current) == std::cmp::Ordering::Greater
                        {
                            best = Some(normalized);
                        }
                    }
                    None => best = Some(normalized),
                }
            }
        }
        let suggestion = match &best {
            Some(digits) => format!("{prefix}{}{suffix}", support::increment_decimal(digits)),
            None => String::new(),
        };
        if !suggestion.is_empty() && !branch_valid(&suggestion) {
            return Err(BackendError::with_message(
                ErrorCode::TagSuggestionUnavailable,
                INVALID_SUGGESTION_MESSAGE,
            ));
        }
        self.record(
            "tags/suggest",
            "ok",
            "Checked origin tags for the configured version suggestion.",
        );
        let mut result = json!({
            "suggestion": suggestion,
            "matched_count": matched_count,
            "source": if refreshed {
                "refreshed_tags"
            } else if cached {
                "cached_tags"
            } else {
                "origin"
            },
        });
        if refreshed {
            result
                .as_object_mut()
                .expect("object")
                .insert("tags_fresh".to_string(), json!(self.tags_fresh));
            result
                .as_object_mut()
                .expect("object")
                .insert("workflow_stale".to_string(), json!(self.workflow_stale));
        }
        Ok(result)
    }

    /// `create_remote_tag`（desktop_backend.py:1877-1948）。
    ///
    /// `confirmed` 由 worker 以 `is True` 严格判定后传入。
    pub fn create_remote_tag(
        &mut self,
        branch: &str,
        tag_name: &str,
        expected_sha: Option<&str>,
        confirmed: bool,
    ) -> Result<Value, BackendError> {
        if !confirmed {
            return Err(BackendError::with_message(
                ErrorCode::ConfirmationRequired,
                "Review and confirm the remote tag before creating it.",
            ));
        }
        self.record(
            "tag/create",
            "started",
            "Explicitly confirmed remote Tag creation; checking branch and name.",
        );
        let result = self.create_remote_tag_inner(branch, tag_name, expected_sha);
        match result {
            Ok(value) => Ok(value),
            Err(error) => {
                let detail: String = match error.code {
                    ErrorCode::BranchUnverified => "Remote Tag creation blocked: fetch and select a current origin branch.".to_string(),
                    ErrorCode::BranchChanged => "Remote Tag creation blocked: the branch tip changed; fetch and review again.".to_string(),
                    ErrorCode::InvalidTag => "Remote Tag creation blocked: the supplied name is invalid.".to_string(),
                    ErrorCode::TagExists => "Remote Tag creation failed: that name already exists; nothing was changed.".to_string(),
                    ErrorCode::GithubWriteUncertain => "Remote Tag result is uncertain; inspect GitHub before retrying.".to_string(),
                    ErrorCode::GithubAuthFailed => "Remote Tag creation failed: GitHub authentication was rejected.".to_string(),
                    ErrorCode::GithubAuthRequired => "Remote Tag creation failed: connect to GitHub first.".to_string(),
                    other => format!("Remote Tag creation failed ({}).", other.wire_name()),
                };
                let outcome = if matches!(
                    error.code,
                    ErrorCode::BranchChanged | ErrorCode::TagExists | ErrorCode::GithubWriteUncertain
                ) {
                    "warning"
                } else {
                    "error"
                };
                self.record("tag/create", outcome, &detail);
                Err(error)
            }
        }
    }

    /// `create_remote_tag` 的主体（外层 record/raise 包装在调用处）。
    fn create_remote_tag_inner(
        &mut self,
        branch: &str,
        tag_name: &str,
        expected_sha: Option<&str>,
    ) -> Result<Value, BackendError> {
        let online = self.online_tag_target.is_some();
        if online {
            let target = self.online_tag_target.clone().expect("checked");
            if target != (branch.to_string(), expected_sha.map(String::from).unwrap_or_default())
                || expected_sha.is_none()
            {
                self.online_tag_target = None;
                return Err(BackendError::with_message(
                    ErrorCode::BranchChanged,
                    "Reopen Create tag and review the GitHub branch tip.",
                ));
            }
        } else {
            // 与 Python 短路顺序一致：先 branch_fresh，再分支归属。
            if !self.branch_fresh()? {
                return Err(BackendError::with_message(
                    ErrorCode::BranchUnverified,
                    "Fetch origin and select a remote branch first.",
                ));
            }
            let branch_names: BTreeSet<String> =
                self.branches.iter().map(|row| row.name.clone()).collect();
            if !branch_names.contains(branch) {
                return Err(BackendError::with_message(
                    ErrorCode::BranchUnverified,
                    "Fetch origin and select a remote branch first.",
                ));
            }
            if !self.tags_fresh {
                return Err(BackendError::with_message(
                    ErrorCode::TagSyncFailed,
                    "Refresh Tags before creating a remote tag.",
                ));
            }
            self.require_tag_workflow(branch)?;
            let branch_sha = self
                .branches
                .iter()
                .find(|row| row.name == branch)
                .map(|row| row.sha.clone());
            if expected_sha.is_none() || branch_sha.as_deref() != expected_sha {
                return Err(BackendError::with_message(
                    ErrorCode::BranchChanged,
                    "The confirmed branch tip does not match. Refresh and review again.",
                ));
            }
        }
        if !branch_valid(tag_name) {
            return Err(BackendError::with_message(
                ErrorCode::InvalidTag,
                "Enter a valid tag name.",
            ));
        }
        let api = self.api()?;
        let repository = self.repository_name().expect("connected").to_string();
        if online {
            self.online_tag_workflow(&api, branch, &repository)?;
        }
        let current = api
            .branch_tip(&repository, branch)
            .map_err(|error| self.raise_api_error(error))?;
        let current_sha = current.get("sha").and_then(Value::as_str).unwrap_or("");
        if Some(current_sha) != expected_sha {
            self.invalidate_branches();
            return Err(BackendError::with_message(
                ErrorCode::BranchChanged,
                "分支已更新，请重新核对 / The selected branch moved; review its tip again.",
            ));
        }
        if online {
            self.check_checkout()?;
        } else if !self.branch_fresh()? || !self.tags_fresh {
            return Err(BackendError::with_message(
                ErrorCode::BranchChanged,
                "Tracking references changed; refresh and review again.",
            ));
        }
        let created = match api.create_tag(&repository, tag_name, current_sha) {
            Ok(created) => created,
            Err(error) => {
                if matches!(error.code, ErrorCode::TagExists | ErrorCode::GithubWriteUncertain) {
                    self.invalidate_tags();
                    self.invalidate_context();
                }
                if error.code == ErrorCode::BranchNotFound {
                    self.online_tag_target = None;
                    return Err(BackendError::with_message(
                        ErrorCode::BranchChanged,
                        "分支已不存在，请重新核对 / The selected branch no longer exists; review it again.",
                    ));
                }
                if error.code == ErrorCode::TagExists {
                    return Err(BackendError::with_message(
                        ErrorCode::TagExists,
                        "That tag already exists on GitHub; nothing was changed.",
                    ));
                }
                return Err(self.raise_api_error(error));
            }
        };
        if online {
            self.online_tag_target = None;
        }
        self.record(
            "tag/create",
            "ok",
            "Remote tag created at the selected branch tip.",
        );
        self.invalidate_tags();
        self.invalidate_context();
        let mut result = created;
        if let Some(object) = result.as_object_mut() {
            object.insert("branch".to_string(), json!(branch));
        }
        Ok(result)
    }

    /// `_pom_tag_suggestion`（desktop_backend.py:1764-1799）。
    fn pom_tag_suggestion(&mut self, sha: &str) -> Result<Value, BackendError> {
        if !is_hex40_any_case(sha) {
            return Err(BackendError::with_message(
                ErrorCode::TagSuggestionUnavailable,
                POM_MESSAGE,
            ));
        }
        let outcome = self.pom_tag_suggestion_inner(sha);
        match outcome {
            Ok(suggestion) => {
                self.record(
                    "tags/suggest",
                    "ok",
                    "Read the selected branch project version from pom.xml.",
                );
                Ok(json!({"suggestion": suggestion, "matched_count": 0, "source": "pom"}))
            }
            Err(()) => Err(BackendError::with_message(
                ErrorCode::TagSuggestionUnavailable,
                POM_MESSAGE,
            )),
        }
    }

    /// pom.xml 读取与解析（任何失败 → Err(())，由调用处映射固定文案）。
    fn pom_tag_suggestion_inner(&mut self, sha: &str) -> Result<String, ()> {
        let reference = format!("{sha}:pom.xml");
        if !prtools_gitops::tags::local_object_reads_safe(&self.repo_runner()) {
            return Err(());
        }
        let runner = self.repo_runner();
        let info = runner
            .local(&["cat-file", "-s", &reference], Duration::from_secs(20), None)
            .map_err(|_| ())?;
        let size = info.stdout().trim();
        if info.code() != 0
            || info.has_stderr()
            || size.is_empty()
            || !size.bytes().all(|b| b.is_ascii_digit())
            || size.parse::<u64>().map_err(|_| ())? > 1_000_000
        {
            return Err(());
        }
        let contents = runner
            .local(&["cat-file", "blob", &reference], Duration::from_secs(20), None)
            .map_err(|_| ())?;
        if contents.code() != 0
            || contents.has_stderr()
            || contents.stdout().chars().count() > 1_000_000
        {
            return Err(());
        }
        let xml = contents.stdout();
        if contains_doctype_or_entity(xml) {
            return Err(());
        }
        let version = parse_pom_version(xml)?;
        let version = version.trim();
        if version.contains("${") || !branch_valid(version) {
            return Err(());
        }
        let suggestion = if version.starts_with('v') {
            version.to_string()
        } else {
            format!("v{version}")
        };
        if !branch_valid(&suggestion) {
            return Err(());
        }
        Ok(suggestion)
    }

    /// API 错误的只读克隆包装（`online_tag_workflow` 在不可变上下文调用）。
    fn raise_api_error_clone(&self, error: &prtools_github::ApiError) -> BackendError {
        BackendError::with_dynamic(error.code, error.message.to_string())
    }
}

/// `re.escape(prefix) + ([0-9]+) + re.escape(suffix)` 的 fullmatch 等价物：
/// 字面量锚定两端，中间必须是非空 ASCII 数字段（见 crate 文档的等价性论证）。
fn match_version<'a>(prefix: &str, suffix: &str, name: &'a str) -> Option<&'a str> {
    if !name.starts_with(prefix) || !name.ends_with(suffix) {
        return None;
    }
    let start = prefix.len();
    let end = name.len().checked_sub(suffix.len())?;
    if end <= start {
        return None;
    }
    let middle = &name[start..end];
    if middle.bytes().all(|b| b.is_ascii_digit()) {
        Some(middle)
    } else {
        None
    }
}

/// 去掉前导零（`int()` 语义；至少保留一位）。
fn normalize_digits(digits: &str) -> String {
    let trimmed = digits.trim_start_matches('0');
    if trimmed.is_empty() {
        "0".to_string()
    } else {
        trimmed.to_string()
    }
}

/// `re.search(r"<!\s*(?:DOCTYPE|ENTITY)\b", xml, re.IGNORECASE)` 的等价扫描。
fn contains_doctype_or_entity(xml: &str) -> bool {
    let bytes = xml.as_bytes();
    let mut index = 0;
    while let Some(position) = xml[index..].find("<!") {
        let mut cursor = index + position + 2;
        while cursor < bytes.len() && (bytes[cursor] as char).is_ascii_whitespace() {
            cursor += 1;
        }
        let rest = &xml[cursor..];
        let lowered = rest.to_ascii_lowercase();
        let matched = if lowered.starts_with("doctype") {
            Some("doctype")
        } else if lowered.starts_with("entity") {
            Some("entity")
        } else {
            None
        };
        if let Some(keyword) = matched {
            let after = &lowered[keyword.len()..];
            // \b：关键字后必须是非 [A-Za-z0-9_] 或结尾。
            let boundary = after.chars().next().is_none_or(|c| {
                !(c.is_ascii_alphanumeric() || c == '_')
            });
            if boundary {
                return true;
            }
        }
        index += position + 2;
    }
    false
}

/// 从 QName 字节切分 `(prefix, local)`（不依赖包装类型 API）。
fn split_qname(qname: &[u8]) -> (Option<&[u8]>, &[u8]) {
    match qname.iter().position(|&b| b == b':') {
        Some(index) => (Some(&qname[..index]), &qname[index + 1..]),
        None => (None, qname),
    }
}

/// 在 root 的 xmlns 绑定中解析前缀 → URI（默认命名空间前缀为 `None`/空）。
fn resolve_uri(prefixes: &[(Vec<u8>, Vec<u8>)], prefix: Option<&[u8]>) -> Option<String> {
    let key: &[u8] = prefix.unwrap_or(b"");
    prefixes
        .iter()
        .rev()
        .find(|(bound, _)| bound == key)
        .map(|(_, uri)| String::from_utf8_lossy(uri).into_owned())
}

/// `xmlns` / `xmlns:prefix` 绑定 → 前缀字节（默认命名空间为 `b""`）。
fn namespace_binding(attr_qname: &[u8]) -> Option<&[u8]> {
    if !attr_qname.starts_with(b"xmlns") {
        return None;
    }
    match attr_qname.get(5) {
        None => Some(b""),
        Some(&b':') => Some(&attr_qname[6..]),
        _ => None,
    }
}

/// quick-xml 解析 pom.xml 的 `<version>`（root 直接子元素、恰好一个、无子元素）。
///
/// 对齐 Python `ET.fromstring` + `root.findall(version_tag)` 的语义：
/// - root 必须是 `project`，其命名空间为空或 POM 命名空间；
/// - version 的命名空间必须与 root 一致（root 有命名空间 → POM；否则 → 空）；
/// - version 必须无子元素；文本经实体反转义。
///
/// 使用原始 QName 字节 API（quick-xml 0.41 不自动解析 xmlns，命名空间需手工
/// 从 root 的 xmlns 属性解析）。
fn parse_pom_version(xml: &str) -> Result<String, ()> {
    use quick_xml::events::Event;
    use quick_xml::Reader;
    const POM_NAMESPACE: &str = "http://maven.apache.org/POM/4.0.0";

    let mut reader = Reader::from_str(xml);
    let mut depth = 0i32;
    let mut root_seen = false;
    let mut root_namespaced = false;
    let mut prefixes: Vec<(Vec<u8>, Vec<u8>)> = Vec::new();
    let mut version_text: Option<String> = None;
    let mut version_child_seen = false;
    let mut version_count = 0usize;
    let mut inside_version = false;

    loop {
        match reader.read_event() {
            Ok(Event::Start(event)) => {
                depth += 1;
                let qname = event.name().into_inner();
                let (prefix, local) = split_qname(qname);
                if depth == 1 {
                    root_seen = true;
                    if local != b"project" {
                        return Err(());
                    }
                    for attribute in event.attributes() {
                        let attribute = attribute.map_err(|_| ())?;
                        let attr_qname = attribute.key.into_inner();
                        if let Some(binding) = namespace_binding(attr_qname) {
                            let value = attribute
                            .normalized_value(quick_xml::XmlVersion::Implicit1_0)
                            .map_err(|_| ())?;
                            prefixes.push((binding.to_vec(), value.as_bytes().to_vec()));
                        }
                    }
                    match resolve_uri(&prefixes, prefix).as_deref() {
                        None | Some("") => root_namespaced = false,
                        Some(POM_NAMESPACE) => root_namespaced = true,
                        Some(_) => return Err(()),
                    }
                } else if depth == 2 {
                    if local == b"version" {
                        let expected = if root_namespaced {
                            POM_NAMESPACE
                        } else {
                            ""
                        };
                        let actual = resolve_uri(&prefixes, prefix).unwrap_or_default();
                        if actual != expected {
                            return Err(());
                        }
                        version_count += 1;
                        if version_count > 1 {
                            return Err(());
                        }
                        version_text = Some(String::new());
                        inside_version = true;
                    } else {
                        inside_version = false;
                    }
                } else if inside_version {
                    version_child_seen = true;
                }
            }
            Ok(Event::Empty(event)) => {
                // 自闭合元素位于 depth+1 层，不改变 open 深度。
                let level = depth + 1;
                let qname = event.name().into_inner();
                let (prefix, local) = split_qname(qname);
                if level == 2 && local == b"version" {
                    let expected = if root_namespaced {
                        POM_NAMESPACE
                    } else {
                        ""
                    };
                    let actual = resolve_uri(&prefixes, prefix).unwrap_or_default();
                    if actual != expected {
                        return Err(());
                    }
                    version_count += 1;
                    if version_count > 1 {
                        return Err(());
                    }
                    version_text = Some(String::new());
                    // 自闭合 → 无文本、无子元素。
                } else if level >= 3 && inside_version {
                    version_child_seen = true;
                }
            }
            Ok(Event::End(_)) => {
                depth -= 1;
                if depth <= 1 {
                    inside_version = false;
                }
            }
            Ok(Event::Text(event)) => {
                if inside_version && depth == 2 {
                    let decoded = event.decode().map_err(|_| ())?;
                    let unescaped = quick_xml::escape::unescape(&decoded).map_err(|_| ())?;
                    if let Some(slot) = &mut version_text {
                        slot.push_str(&unescaped);
                    }
                }
            }
            Ok(Event::CData(event)) => {
                if inside_version && depth == 2 {
                    let decoded = event.decode().map_err(|_| ())?;
                    if let Some(slot) = &mut version_text {
                        slot.push_str(&decoded);
                    }
                }
            }
            Ok(Event::Eof) => break,
            Err(_) => return Err(()),
            _ => {}
        }
    }
    if !root_seen || version_count != 1 || version_child_seen {
        return Err(());
    }
    Ok(version_text.unwrap_or_default())
}

/// `[0-9a-fA-F]{40}`（desktop_backend.py:1768）。
fn is_hex40_any_case(value: &str) -> bool {
    value.len() == 40 && value.bytes().all(|b| b.is_ascii_hexdigit())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn version_matching_is_anchored() {
        assert_eq!(match_version("v1.0.", "-2b4", "v1.0.12-2b4"), Some("12"));
        assert_eq!(match_version("v1.0.", "-2b4", "v1.0.-2b4"), None);
        assert_eq!(match_version("v1.0.", "-2b4", "v1.0.1x-2b4"), None);
        assert_eq!(match_version("", "", "123"), Some("123"));
        assert_eq!(match_version("1", "1", "111"), Some("1"));
        assert_eq!(match_version("12", "21", "12321"), Some("3"));
        assert_eq!(normalize_digits("007"), "7");
        assert_eq!(normalize_digits("000"), "0");
    }

    #[test]
    fn doctype_detection() {
        assert!(contains_doctype_or_entity("<!DOCTYPE project>"));
        assert!(contains_doctype_or_entity("<!doctype project>"));
        assert!(contains_doctype_or_entity("<!  ENTITY x>"));
        assert!(!contains_doctype_or_entity("<project><version>1</version></project>"));
        assert!(!contains_doctype_or_entity("<!notadoctype>"));
    }

    #[test]
    fn pom_version_extraction() {
        let plain = "<project><version>1.2.3</version></project>";
        assert_eq!(parse_pom_version(plain).unwrap(), "1.2.3");
        let namespaced = r#"<project xmlns="http://maven.apache.org/POM/4.0.0"><version>2.0.0</version></project>"#;
        assert_eq!(parse_pom_version(namespaced).unwrap(), "2.0.0");
        // 多个 version → 拒绝
        assert!(parse_pom_version("<project><version>1</version><version>2</version></project>").is_err());
        // version 有子元素 → 拒绝
        assert!(parse_pom_version("<project><version><b>1</b></version></project>").is_err());
        // 非 project root → 拒绝
        assert!(parse_pom_version("<other><version>1</version></other>").is_err());
    }

    #[test]
    fn hex40_any_case() {
        assert!(is_hex40_any_case(&"aF".repeat(20)));
        assert!(!is_hex40_any_case(&"a".repeat(39)));
        assert!(!is_hex40_any_case(&"g".repeat(40)));
    }
}
