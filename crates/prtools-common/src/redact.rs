//! `redact(text, max_len)`：对齐 `prtools/app/github_api.py` 的 `redact_text`
//! 语义（github_api.py:56-80）。
//!
//! Python 端用 6 个正则模式脱敏；本实现不引入 regex 依赖，按相同语义手写匹配：
//! 1. `(?i)\b(bearer|basic)\s+[A-Za-z0-9._~+/=-]{8,}`（github_api.py:58）
//! 2. `\b(gh[pousr]_[A-Za-z0-9]{16,}|github_pat_[A-Za-z0-9_]{20,})\b`（:59）
//! 3. `-----BEGIN [A-Z ]*PRIVATE KEY-----.*?-----END [A-Z ]*PRIVATE KEY-----`（:60-61，DOTALL）
//! 4. `(?i)\b(password|passwd|pwd|secret|token|api[_-]?key|client[_-]?secret|access[_-]?token|refresh[_-]?token|authorization)\b\s*[:=]\s*\S+`（:62-63）
//! 5. `(?i)\b(set-cookie|cookie|session[_-]?id)\b\s*[:=]\s*\S+`（:64）
//! 6. `(?i)\b[a-z][a-z0-9+.-]*://[^\s/@]+:[^\s/@]+@`（:65）
//! 7. 追加（任务要求）：`\bsk-[A-Za-z0-9_-]{16,}\b` —— 相对 Python 的超集，
//!    只会更早脱敏，方向安全；Python 侧暂无此模式（偏离已记录）。
//!
//! 占位符：`[REDACTED]`（github_api.py:54 的 REDACTED 常量）。
//! 处理顺序与 Python 一致：控制字符替换 → 脱敏 → 空白折叠 → 空行折叠 →
//! strip → 超长截断（截断在前、占位在后都作用于脱敏后的文本）。

/// 合成占位符（github_api.py:54）。
pub const REDACTED: &str = "[REDACTED]";

/// Python `\s` 在控制字符替换后等价的空白集合（\f/\v 已被替换为空格）。
fn is_ws(c: char) -> bool {
    matches!(c, ' ' | '\t' | '\n' | '\r')
}

fn is_word(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_'
}

fn is_cred_run(c: char) -> bool {
    // github_api.py:58 的 [A-Za-z0-9._~+/=-]
    c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '~' | '+' | '/' | '=' | '-')
}

fn is_token_run(c: char) -> bool {
    // github_api.py:59 的 [A-Za-z0-9]
    c.is_ascii_alphanumeric()
}

fn is_token_run_us(c: char) -> bool {
    // github_pat_ 的 [A-Za-z0-9_]
    is_token_run(c) || c == '_'
}

fn is_sk_run(c: char) -> bool {
    is_token_run(c) || c == '_' || c == '-'
}

fn boundary_before(chars: &[char], i: usize) -> bool {
    i == 0 || !is_word(chars[i - 1])
}

fn boundary_after(chars: &[char], i: usize) -> bool {
    i >= chars.len() || !is_word(chars[i])
}

/// 大小写无关地比较 `chars[i..]` 是否以 `prefix`（小写 ASCII）开头。
fn starts_ci(chars: &[char], i: usize, prefix: &str) -> bool {
    let p = prefix.chars().count();
    if i + p > chars.len() {
        return false;
    }
    prefix
        .chars()
        .zip(&chars[i..i + p])
        .all(|(a, b)| a == b.to_ascii_lowercase())
}

/// 匹配返回值：从起点 i 起匹配成功的结束下标（不含）。
type MatchEnd = Option<usize>;

fn match_bearer_basic(chars: &[char], i: usize) -> MatchEnd {
    if !boundary_before(chars, i) {
        return None;
    }
    let word_len = if starts_ci(chars, i, "bearer") {
        6
    } else if starts_ci(chars, i, "basic") {
        5
    } else {
        return None;
    };
    let mut j = i + word_len;
    if !boundary_after(chars, j) {
        return None;
    }
    while j < chars.len() && is_ws(chars[j]) {
        j += 1;
    }
    let run_start = j;
    while j < chars.len() && is_cred_run(chars[j]) {
        j += 1;
    }
    if j - run_start >= 8 {
        Some(j)
    } else {
        None
    }
}

fn match_github_token(chars: &[char], i: usize) -> MatchEnd {
    if !boundary_before(chars, i) {
        return None;
    }
    if starts_ci(chars, i, "github_pat_") {
        let mut j = i + "github_pat_".len();
        let run_start = j;
        while j < chars.len() && is_token_run_us(chars[j]) {
            j += 1;
        }
        if j - run_start >= 20 && boundary_after(chars, j) {
            return Some(j);
        }
        return None;
    }
    if starts_ci(chars, i, "gh") && i + 3 < chars.len() {
        let kind = chars[i + 2].to_ascii_lowercase();
        if matches!(kind, 'p' | 'o' | 'u' | 's' | 'r') && chars[i + 3] == '_' {
            let mut j = i + 4;
            let run_start = j;
            while j < chars.len() && is_token_run(chars[j]) {
                j += 1;
            }
            if j - run_start >= 16 && boundary_after(chars, j) {
                return Some(j);
            }
        }
    }
    None
}

fn match_sk_token(chars: &[char], i: usize) -> MatchEnd {
    if !boundary_before(chars, i) || !starts_ci(chars, i, "sk-") {
        return None;
    }
    let mut j = i + 3;
    let run_start = j;
    while j < chars.len() && is_sk_run(chars[j]) {
        j += 1;
    }
    if j - run_start >= 16 && boundary_after(chars, j) {
        Some(j)
    } else {
        None
    }
}

/// 在 `chars[from..]` 中查找 `needle`（精确 ASCII），返回绝对起点。
fn find_sub(chars: &[char], from: usize, needle: &str) -> Option<usize> {
    let n: Vec<char> = needle.chars().collect();
    if n.is_empty() || chars.len() < n.len() {
        return None;
    }
    let mut k = from;
    while k + n.len() <= chars.len() {
        if chars[k..k + n.len()] == n[..] {
            return Some(k);
        }
        k += 1;
    }
    None
}

fn match_private_key(chars: &[char], i: usize) -> MatchEnd {
    if !starts_ci(chars, i, "-----begin ") {
        return None;
    }
    // github_api.py:60：大小写敏感，这里按字面匹配大写形式。
    if find_sub(chars, i, "-----BEGIN ").map(|p| p != i).unwrap_or(true) {
        return None;
    }
    let j = i + "-----BEGIN ".len();
    // [A-Z ]* 贪婪 + 字面 "PRIVATE KEY-----"：从 run 末尾回退找最长可行前缀。
    let mut run_end = j;
    while run_end < chars.len() && (chars[run_end].is_ascii_uppercase() || chars[run_end] == ' ') {
        run_end += 1;
    }
    let mut lit_start = None;
    let mut k = run_end;
    loop {
        if k < j {
            break;
        }
        if find_sub(chars, k, "PRIVATE KEY-----") == Some(k) {
            lit_start = Some(k);
            break;
        }
        k -= 1;
    }
    let lit = lit_start?;
    let after_begin = lit + "PRIVATE KEY-----".len();
    // .*?（DOTALL）懒惰：找第一个 "-----END [A-Z ]*PRIVATE KEY-----"
    let end_pos = find_sub(chars, after_begin, "-----END ")?;
    let m = end_pos + "-----END ".len();
    let mut run2_end = m;
    while run2_end < chars.len() && (chars[run2_end].is_ascii_uppercase() || chars[run2_end] == ' ')
    {
        run2_end += 1;
    }
    let mut lit2 = None;
    let mut k2 = run2_end;
    loop {
        if k2 < m {
            break;
        }
        if find_sub(chars, k2, "PRIVATE KEY-----") == Some(k2) {
            lit2 = Some(k2);
            break;
        }
        k2 -= 1;
    }
    let lit2 = lit2?;
    Some(lit2 + "PRIVATE KEY-----".len())
}

/// 键值型凭据：password=... / token: ... 等（github_api.py:62-63）。
fn match_key_value_secret(chars: &[char], i: usize) -> MatchEnd {
    match_key_value(chars, i, KEY_VALUE_KEYS)
}

fn match_key_value_cookie(chars: &[char], i: usize) -> MatchEnd {
    match_key_value(chars, i, COOKIE_KEYS)
}

fn match_key_value(chars: &[char], i: usize, keys: &[&str]) -> MatchEnd {
    if !boundary_before(chars, i) {
        return None;
    }
    let mut word_end = None;
    for key in keys {
        if starts_ci(chars, i, key) {
            let end = i + key.chars().count();
            if boundary_after(chars, end) {
                word_end = Some(end);
                break;
            }
        }
    }
    let we = word_end?;
    let mut j = we;
    while j < chars.len() && is_ws(chars[j]) {
        j += 1;
    }
    if j >= chars.len() || (chars[j] != ':' && chars[j] != '=') {
        return None;
    }
    j += 1;
    while j < chars.len() && is_ws(chars[j]) {
        j += 1;
    }
    let value_start = j;
    while j < chars.len() && !is_ws(chars[j]) {
        j += 1;
    }
    if j > value_start {
        Some(j)
    } else {
        None
    }
}

fn match_url_credentials(chars: &[char], i: usize) -> MatchEnd {
    if !boundary_before(chars, i) {
        return None;
    }
    // scheme: [a-z][a-z0-9+.-]*，大小写无关
    if !chars[i].is_ascii_alphabetic() {
        return None;
    }
    let mut j = i + 1;
    while j < chars.len()
        && (chars[j].is_ascii_alphanumeric()
            || matches!(chars[j], '+' | '.' | '-'))
    {
        j += 1;
    }
    if !starts_ci(chars, j, "://") {
        return None;
    }
    j += 3;
    let user_start = j;
    // Python `[^\s/@]+`：user 段不含 `:`（`:` 是 user:password 分隔符）。
    while j < chars.len() && !is_ws(chars[j]) && chars[j] != '/' && chars[j] != '@' && chars[j] != ':'
    {
        j += 1;
    }
    if j == user_start || j >= chars.len() || chars[j] != ':' {
        return None;
    }
    j += 1;
    let pass_start = j;
    while j < chars.len() && !is_ws(chars[j]) && chars[j] != '/' && chars[j] != '@' {
        j += 1;
    }
    if j == pass_start || j >= chars.len() || chars[j] != '@' {
        return None;
    }
    Some(j + 1)
}

const KEY_VALUE_KEYS: &[&str] = &[
    "password",
    "passwd",
    "pwd",
    "secret",
    "token",
    "api_key",
    "api-key",
    "apikey",
    "client_secret",
    "client-secret",
    "clientsecret",
    "access_token",
    "access-token",
    "accesstoken",
    "refresh_token",
    "refresh-token",
    "refreshtoken",
    "authorization",
];

const COOKIE_KEYS: &[&str] = &[
    "set-cookie",
    "setcookie",
    "cookie",
    "session_id",
    "session-id",
    "sessionid",
];

/// 单模式全文替换 pass（对应 Python 的一次 `pattern.sub(REDACTED, text)`）。
fn redact_pass(chars: Vec<char>, matcher: PassFn) -> Vec<char> {
    let mut out: Vec<char> = Vec::with_capacity(chars.len());
    let mut i = 0;
    while i < chars.len() {
        if let Some(end) = matcher(&chars, i) {
            out.extend(REDACTED.chars());
            i = end;
        } else {
            out.push(chars[i]);
            i += 1;
        }
    }
    out
}

type PassFn = fn(&[char], usize) -> MatchEnd;

/// 在 i 处找出最早的脱敏匹配（仅供诊断用途；主路径按 Python 顺序逐模式 pass）。
#[allow(dead_code)]
fn secret_match_at(chars: &[char], i: usize) -> MatchEnd {
    match_bearer_basic(chars, i)
        .or_else(|| match_github_token(chars, i))
        .or_else(|| match_private_key(chars, i))
        .or_else(|| match_key_value(chars, i, KEY_VALUE_KEYS))
        .or_else(|| match_key_value(chars, i, COOKIE_KEYS))
        .or_else(|| match_url_credentials(chars, i))
        .or_else(|| match_sk_token(chars, i))
}

fn has_control_char(c: char) -> bool {
    // github_api.py:56：[\x00-\x08\x0b\x0c\x0e-\x1f\x7f]
    matches!(
        c,
        '\u{0}'..='\u{8}' | '\u{b}' | '\u{c}' | '\u{e}'..='\u{1f}' | '\u{7f}'
    )
}

/// 返回脱敏、折叠后的文本（截断前）。
fn sanitize_and_redact(text: &str) -> String {
    let mut chars: Vec<char> = text
        .chars()
        .map(|c| if has_control_char(c) { ' ' } else { c })
        .collect();
    // Python 语义（github_api.py:72-74）：按 `_SECRET_PATTERNS` 顺序逐个对全文
    // `re.sub`，后一个模式作用于前一个模式的替换结果。因此这里按相同顺序做
    // 全文 pass，而不是单次最早匹配——例如 "Authorization: Bearer x" 必须先由
    // bearer 模式替换、再被 authorization 键值模式整体吞掉（Python 输出
    // "[REDACTED]"）。sk- 模式是任务要求的追加超集，置于最后（对 Python 输入
    // 不改变结果）。
    let passes: [PassFn; 7] = [
        match_bearer_basic,
        match_github_token,
        match_private_key,
        match_key_value_secret,
        match_key_value_cookie,
        match_url_credentials,
        match_sk_token,
    ];
    for matcher in passes {
        chars = redact_pass(chars, matcher);
    }
    // [ \t]+ → " "（github_api.py:76）
    let mut collapsed = String::with_capacity(chars.len());
    let mut in_space_run = false;
    for &c in chars.iter() {
        if c == ' ' || c == '\t' {
            if !in_space_run {
                collapsed.push(' ');
            }
            in_space_run = true;
        } else {
            collapsed.push(c);
            in_space_run = false;
        }
    }
    // \n{3,} → "\n\n"（github_api.py:77）
    let mut final_text = String::with_capacity(collapsed.len());
    let mut newline_run = 0usize;
    for c in collapsed.chars() {
        if c == '\n' {
            newline_run += 1;
            if newline_run <= 2 {
                final_text.push(c);
            }
        } else {
            newline_run = 0;
            final_text.push(c);
        }
    }
    final_text.trim().to_string()
}

/// 脱敏并按 `max_len` 截断。
///
/// 与 Python `redact_text(value, limit)`（github_api.py:69-80）语义对齐：
/// 脱敏先于截断；`len` 按 Unicode 码点计；截断后 rstrip 并追加省略号 `…`，
/// 因此超长结果为 `max_len + 1` 个码点（省略号占 1 个），与 Python 一致。
pub fn redact(text: &str, max_len: usize) -> String {
    let clean = sanitize_and_redact(text);
    let char_count = clean.chars().count();
    if char_count > max_len {
        let mut cut: String = clean.chars().take(max_len).collect();
        cut = cut.trim_end().to_string();
        cut.push('…');
        cut
    } else {
        clean
    }
}

/// True 当文本携带凭据样内容（对齐 github_api.py:83-87 `contains_secret`）。
pub fn contains_secret(text: &str) -> bool {
    let chars: Vec<char> = text.chars().collect();
    (0..chars.len()).any(|i| secret_match_at(&chars, i).is_some())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn non_secret_text_passes_through() {
        assert_eq!(redact("feat: add env sync", 100), "feat: add env sync");
        assert_eq!(redact("", 10), "");
    }

    #[test]
    fn bearer_and_basic_are_redacted() {
        // Python 顺序替换：bearer 先整体替换，authorization 键值模式再吞掉前缀
        //（github_api.redact_text 实测输出 "[REDACTED]"）。
        assert_eq!(redact("Authorization: Bearer abcdefgh1234", 200), "[REDACTED]");
        assert_eq!(redact("basic dXNlcjpwYXNzd29yZA==", 200), "[REDACTED]");
        // 短于 8 的 run 不脱敏（对齐 {8,} 语义）
        assert_eq!(redact("Bearer ab1", 200), "Bearer ab1");
    }

    #[test]
    fn github_tokens_are_redacted() {
        assert_eq!(redact(concat!("token ghp_", "0123456789abcdef1234 done"), 200), "token [REDACTED] done");
        assert_eq!(
            redact(concat!("github_pat_", "A1b2C3d4E5f6G7h8I9j0K1l2 tail"), 200),
            "[REDACTED] tail"
        );
        // 16 位不足的 ghp_ 不构成完整 token（{16,}）
        assert_eq!(redact("ghp_short", 200), "ghp_short");
    }

    #[test]
    fn sk_style_tokens_are_redacted() {
        // 任务要求的 sk- 超集（Python 无此模式，方向为更安全）
        assert_eq!(redact("key sk-abcdefghijklmnopqrstuvwxyz01", 200), "key [REDACTED]");
    }

    #[test]
    fn key_value_pairs_are_redacted() {
        assert_eq!(redact(concat!("token=ghp_", "0123456789abcdef1234"), 200), "[REDACTED]");
        assert_eq!(redact("password: hunter2!", 200), "[REDACTED]");
        assert_eq!(redact("api-key: abcd1234efgh", 200), "[REDACTED]");
        assert_eq!(redact("refresh_token = abcdef123456", 200), "[REDACTED]");
        assert_eq!(redact("Set-Cookie: session=xyz123", 200), "[REDACTED]");
    }

    #[test]
    fn url_credentials_are_redacted() {
        // Python 模式 6 匹配 scheme://user:pass@ 全段（含 @），替换后 scheme 不保留。
        assert_eq!(
            redact("https://alice:s3cret@github.com/owner/repo", 200),
            "[REDACTED]github.com/owner/repo"
        );
    }

    #[test]
    fn private_key_block_is_redacted() {
        let pem = "head\n-----BEGIN RSA PRIVATE KEY-----\nMIIEowA\n-----END RSA PRIVATE KEY-----\ntail";
        assert_eq!(redact(pem, 500), "head\n[REDACTED]\ntail");
    }

    #[test]
    fn control_chars_and_whitespace_are_normalized() {
        // \x01 与 \x07 替换为空格，制表符折叠
        assert_eq!(redact("a\u{1}b\u{7}c", 100), "a b c");
        assert_eq!(redact("a\t\tb   c", 100), "a b c");
        assert_eq!(redact("x\n\n\n\ny", 100), "x\n\ny");
        assert_eq!(redact("  padded  ", 100), "padded");
    }

    #[test]
    fn truncation_applies_after_redaction() {
        // 脱敏先于截断：凭据跨过截断点也不会泄漏
        let text = "token=abcdefghijklmnopqrst";
        let out = redact(text, 10);
        assert_eq!(out, "[REDACTED]");
        // 恰好等于上限：不追加省略号
        assert_eq!(redact("abcdefghij", 10), "abcdefghij");
        // 超限 1 个字符：截断 + 省略号（11 个码点，Python 语义一致）
        assert_eq!(redact("abcdefghijk", 10), "abcdefghij…");
        // 截断点尾部空白被 rstrip
        assert_eq!(redact("ab  cd", 3), "ab…");
        // 多字节字符按码点计数
        assert_eq!(redact("你好世界", 2), "你好…");
    }

    #[test]
    fn contains_secret_detects_patterns() {
        assert!(contains_secret(concat!("ghp_", "0123456789abcdef1234")));
        assert!(contains_secret("token: abcdef123456"));
        assert!(!contains_secret("plain commit message"));
    }
}
