//! URL / Link / 查询串解析：手写实现 Python `urllib.parse` 中被
//! `github_api.py` 用到的子集（quote / urlparse / parse_qs / Link 正则），
//! 不引入 regex 依赖。仅覆盖客户端实际需要的判定面。

/// 手写 `urllib.parse.quote(s, safe)`：恒安全字符为 ASCII 字母数字与 `_.-~`，
/// 其余字节（含 UTF-8 多字节）按 `%XX` 大写十六进制转义。
pub fn quote(text: &str, safe: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for &byte in text.as_bytes() {
        let c = byte as char;
        let always_safe = c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-' | '~');
        if always_safe || safe.contains(c) {
            out.push(c);
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

/// 手写 `urlparse` 的判定子集（scheme/host/port/userinfo/path/query/fragment）。
///
/// 返回 `None` 表示连基本结构都不满足（无 `scheme://` 等）——调用方按
/// 「不安全/无效」处理。scheme 与 host 统一小写（对齐 Python urlparse 行为）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedUrl {
    pub scheme: String,
    /// `user[:password]`（存在即含空串形态；调用方只判存在性）。
    pub userinfo: Option<String>,
    pub host: String,
    /// 显式端口原文；空串表示无显式端口（Python `netloc.rpartition(':')` 语义）。
    pub port_text: String,
    pub path: String,
    /// `?` 与 `#` 之间的原文；无 `?` 为 `None`。
    pub query: Option<String>,
    /// 第一个 `#` 之后的所有内容；无 `#` 为空串（Python `parsed.fragment`）。
    pub fragment: String,
}

/// 显式端口非法（对齐 Python `parsed.port` 的 ValueError）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InvalidPort;

impl std::fmt::Display for InvalidPort {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("invalid port")
    }
}

impl std::error::Error for InvalidPort {}

impl ParsedUrl {
    /// 显式端口：无 → `Ok(None)`；纯数字 → `Ok(Some(u16))`；
    /// 其他 → `Err(InvalidPort)`（对齐 Python `parsed.port` 的 ValueError）。
    pub fn explicit_port(&self) -> Result<Option<u16>, InvalidPort> {
        if self.port_text.is_empty() {
            return Ok(None);
        }
        self.port_text
            .parse::<u16>()
            .map(Some)
            .map_err(|_| InvalidPort)
    }
}

pub fn parse_url(url: &str) -> Option<ParsedUrl> {
    let (scheme, rest) = url.split_once("://")?;
    if scheme.is_empty() {
        return None;
    }
    let mut scheme_chars = scheme.chars();
    let first = scheme_chars.next()?;
    if !first.is_ascii_alphabetic()
        || !scheme_chars
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '.' | '-'))
    {
        return None;
    }
    // netloc 到第一个 '/'、'?' 或 '#' 为止
    let netloc_end = rest
        .find(['/', '?', '#'])
        .unwrap_or(rest.len());
    let netloc = &rest[..netloc_end];
    let remainder = &rest[netloc_end..];
    // fragment 从第一个 '#' 起（Python urlparse："p#f?q" → fragment "f?q"）
    let (before_fragment, fragment) = match remainder.split_once('#') {
        Some((head, tail)) => (head, tail),
        None => (remainder, ""),
    };
    let (path, query) = match before_fragment.split_once('?') {
        Some((p, q)) => (p, Some(q.to_string())),
        None => (before_fragment, None),
    };
    // userinfo：最后一个 '@' 之前的部分（Python rpartition('@')）
    let (userinfo, hostport) = match netloc.rsplit_once('@') {
        Some((user, host)) => (Some(user.to_string()), host),
        None => (None, netloc),
    };
    // host[:port]：'[IPv6]' 形式括号内为主机；否则按第一个 ':' 切
    //（Python _hostinfo 的 partition(':')）。
    let (host, port_text) = if let Some(bracketed) = hostport.strip_prefix('[') {
        match bracketed.split_once(']') {
            Some((inner, tail)) => {
                let port = tail.strip_prefix(':').unwrap_or("");
                (inner.to_string(), port.to_string())
            }
            None => return None,
        }
    } else {
        match hostport.split_once(':') {
            Some((h, p)) => (h.to_string(), p.to_string()),
            None => (hostport.to_string(), String::new()),
        }
    };
    Some(ParsedUrl {
        scheme: scheme.to_ascii_lowercase(),
        userinfo,
        host: host.to_ascii_lowercase(),
        port_text,
        path: path.to_string(),
        query,
        fragment: fragment.to_string(),
    })
}

/// `+` 转空格、`%XX` 解码（非法 `%` 序列原样保留）；UTF-8 无效字节以
/// U+FFFD 替换（对齐 Python `unquote_plus` 的 errors="replace"）。
fn unquote_plus(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out: Vec<u8> = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'+' => {
                out.push(b' ');
                i += 1;
            }
            b'%' if i + 2 < bytes.len()
                && bytes[i + 1].is_ascii_hexdigit()
                && bytes[i + 2].is_ascii_hexdigit() =>
            {
                let hi = (bytes[i + 1] as char).to_digit(16).unwrap_or(0) as u8;
                let lo = (bytes[i + 2] as char).to_digit(16).unwrap_or(0) as u8;
                out.push(hi * 16 + lo);
                i += 3;
            }
            b => {
                out.push(b);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// 手写 `parse_qs(query, strict_parsing=True)`（keep_blank_values=False）。
///
/// 返回按出现顺序的 key → values 列表；`None` 表示 strict 解析失败
/// （空字段、无 `=` 的字段）。
pub fn parse_query_strict(query: &str) -> Option<Vec<(String, Vec<String>)>> {
    if query.is_empty() {
        return Some(Vec::new());
    }
    let mut out: Vec<(String, Vec<String>)> = Vec::new();
    for field in query.split('&') {
        if field.is_empty() {
            return None; // strict_parsing：空字段
        }
        let (key, value) = field.split_once('=')?; // strict_parsing：必须有 '='
        let key = unquote_plus(key);
        let value = unquote_plus(value);
        if value.is_empty() {
            continue; // keep_blank_values=False：空值字段整体丢弃
        }
        match out.iter_mut().find(|(k, _)| *k == key) {
            Some((_, values)) => values.push(value),
            None => out.push((key, vec![value])),
        }
    }
    Some(out)
}

/// 在 `link` 中找出全部 `<url>; rel="…"` 目标
///（Python `re.findall(r'<([^<>]+)>\s*;\s*rel="([^"]+)"', link)`）。
/// 全程按字节扫描（响应头可能含非 UTF-8 字节，用 lossy 解码，不 panic）。
pub fn parse_link_targets(link: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let bytes = link.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] != b'<' {
            i += 1;
            continue;
        }
        // URL 部分不得包含 '<'（正则 [^<>]+）
        let mut j = i + 1;
        let mut close = None;
        while j < bytes.len() {
            if bytes[j] == b'<' {
                break;
            }
            if bytes[j] == b'>' {
                close = Some(j);
                break;
            }
            j += 1;
        }
        let Some(close) = close else {
            i += 1;
            continue;
        };
        let url = String::from_utf8_lossy(&bytes[i + 1..close]).into_owned();
        let mut k = close + 1;
        while k < bytes.len() && is_py_space(bytes[k] as char) {
            k += 1;
        }
        let mut ok = k < bytes.len() && bytes[k] == b';';
        if ok {
            k += 1;
            while k < bytes.len() && is_py_space(bytes[k] as char) {
                k += 1;
            }
            ok = bytes[k..].starts_with(b"rel=\"");
        }
        if ok {
            let value_start = k + "rel=\"".len();
            if let Some(value_end) = bytes[value_start..].iter().position(|&b| b == b'"') {
                if value_end > 0 {
                    // [^"]+ 要求至少一个字符
                    out.push((
                        url,
                        String::from_utf8_lossy(&bytes[value_start..value_start + value_end])
                            .into_owned(),
                    ));
                    i = value_start + value_end + 1;
                    continue;
                }
            }
        }
        i += 1; // findall：该处不匹配则前进一个字符继续扫描
    }
    out
}

/// 手写 `re.search(r'\brel\s*=\s*"?next\b', link, re.I)`。
pub fn has_next_rel_marker(link: &str) -> bool {
    let chars: Vec<char> = link.chars().collect();
    let is_word = |c: char| c.is_ascii_alphanumeric() || c == '_';
    for i in 0..chars.len() {
        if !chars[i].eq_ignore_ascii_case(&'r') {
            continue;
        }
        if i > 0 && is_word(chars[i - 1]) {
            continue; // \b：rel 前不得是单词字符
        }
        if i + 3 > chars.len()
            || !chars[i].eq_ignore_ascii_case(&'r')
            || !chars[i + 1].eq_ignore_ascii_case(&'e')
            || !chars[i + 2].eq_ignore_ascii_case(&'l')
        {
            continue;
        }
        let mut j = i + 3;
        while j < chars.len() && is_py_space(chars[j]) {
            j += 1;
        }
        if j >= chars.len() || chars[j] != '=' {
            continue;
        }
        j += 1;
        while j < chars.len() && is_py_space(chars[j]) {
            j += 1;
        }
        if j < chars.len() && chars[j] == '"' {
            j += 1;
        }
        let word: &[char] = &['n', 'e', 'x', 't'];
        if j + word.len() > chars.len() {
            continue;
        }
        if !word
            .iter()
            .enumerate()
            .all(|(k, w)| chars[j + k].eq_ignore_ascii_case(w))
        {
            continue;
        }
        let end = j + word.len();
        if end == chars.len() || !is_word(chars[end]) {
            return true;
        }
    }
    false
}

/// 手写 `re.search(r'<{origin}/repositories/[0-9]+/', link)`
///（github_api.py:528，用于识别 GitHub 规范化 Link 中的仓库 id）。
pub fn has_repository_id_link(link: &str, origin: &str) -> bool {
    let mut search_from = 0;
    while let Some(pos) = link[search_from..].find('<') {
        let start = search_from + pos + 1;
        let rest = &link[start..];
        if let Some(after) = rest.strip_prefix(origin) {
            if let Some(digits_part) = after.strip_prefix("/repositories/") {
                let digits_end = digits_part
                    .bytes()
                    .take_while(|b| b.is_ascii_digit())
                    .count();
                if digits_end > 0 && digits_part[digits_end..].starts_with('/') {
                    return true;
                }
            }
        }
        search_from = start;
        if search_from >= link.len() {
            break;
        }
    }
    false
}

/// Python `\s`（含 \v）；Rust `is_ascii_whitespace` 不含 \x0B。
pub(crate) fn is_py_space(c: char) -> bool {
    matches!(c, ' ' | '\t' | '\n' | '\r' | '\u{b}' | '\u{c}')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quote_encodes_like_urllib_parse_quote() {
        assert_eq!(quote("release/v1", "/"), "release/v1");
        assert_eq!(quote("release/v1", ""), "release%2Fv1");
        assert_eq!(quote("a b+c", ""), "a%20b%2Bc");
        assert_eq!(quote("o_1.r-2", ""), "o_1.r-2");
        assert_eq!(quote("工作流", ""), "%E5%B7%A5%E4%BD%9C%E6%B5%81");
        // safe 集只追加，不缩减恒安全字符
        assert_eq!(quote("a~b", ""), "a~b");
    }

    #[test]
    fn parse_url_covers_needed_fields() {
        let parsed = parse_url("https://API.github.com/repos/o/r/branches?per_page=100&page=2")
            .expect("parses");
        assert_eq!(parsed.scheme, "https");
        assert_eq!(parsed.host, "api.github.com");
        assert_eq!(parsed.port_text, "");
        assert_eq!(parsed.path, "/repos/o/r/branches");
        assert_eq!(parsed.query.as_deref(), Some("per_page=100&page=2"));
        assert_eq!(parsed.fragment, "");
        assert!(parsed.userinfo.is_none());
        assert_eq!(parsed.explicit_port(), Ok(None));

        let with_port = parse_url("https://github.com:443/pull/7#frag").expect("parses");
        assert_eq!(with_port.explicit_port(), Ok(Some(443)));
        assert_eq!(with_port.fragment, "frag");

        let userinfo = parse_url("https://user:pw@github.com/x").expect("parses");
        assert_eq!(userinfo.userinfo.as_deref(), Some("user:pw"));

        // fragment 在 '?' 之后出现：query 为空，fragment 吞掉剩余
        let odd = parse_url("https://h/p#f?q").expect("parses");
        assert_eq!(odd.path, "/p");
        assert_eq!(odd.query.as_deref(), None);
        assert_eq!(odd.fragment, "f?q");

        assert!(parse_url("not-a-url").is_none());
        assert!(parse_url("https:///path").is_some(), "空 netloc 也能解析，host 为空串");
        assert_eq!(parse_url("https:///path").unwrap().host, "");
    }

    #[test]
    fn parse_query_strict_matches_parse_qs() {
        let parsed = parse_query_strict("page=2&per_page=100").expect("ok");
        assert_eq!(
            parsed,
            vec![
                ("page".to_string(), vec!["2".to_string()]),
                ("per_page".to_string(), vec!["100".to_string()])
            ]
        );
        assert_eq!(parse_query_strict(""), Some(Vec::new()));
        assert_eq!(parse_query_strict("a"), None, "无 '=' → strict 失败");
        assert_eq!(parse_query_strict("a=1&&b=2"), None, "空字段 → strict 失败");
        assert_eq!(parse_query_strict("a"), None);
        // keep_blank_values=False：空值字段丢弃
        assert_eq!(parse_query_strict("a=&b=2").unwrap(), vec![("b".into(), vec!["2".into()])]);
        // %XX 与 + 解码
        assert_eq!(
            parse_query_strict("base=release%2Fv1&x=a+b").unwrap(),
            vec![
                ("base".into(), vec!["release/v1".into()]),
                ("x".into(), vec!["a b".into()])
            ]
        );
        // 同键多值
        assert_eq!(
            parse_query_strict("k=1&k=2").unwrap(),
            vec![("k".into(), vec!["1".into(), "2".into()])]
        );
    }

    #[test]
    fn link_targets_and_next_marker() {
        let link = r#"<https://api.github.com/a?x=1>; rel="next", <https://api.github.com/a?x=1&page=9>; rel="prev""#;
        let targets = parse_link_targets(link);
        assert_eq!(targets.len(), 2);
        assert_eq!(targets[0].0, "https://api.github.com/a?x=1");
        assert_eq!(targets[0].1, "next");
        assert_eq!(targets[1].1, "prev");
        // rel 含多个 token：按空白拆分后含 "next" 才算
        let multi = parse_link_targets(r#"<https://h/x>; rel="prev next""#);
        assert_eq!(multi.len(), 1);
        assert!(multi[0].1.split_whitespace().any(|w| w == "next"));

        assert!(has_next_rel_marker(r#"<https://h/x>; rel="next""#));
        assert!(has_next_rel_marker("rel=next"));
        assert!(has_next_rel_marker("REL = \"Next\""));
        assert!(has_next_rel_marker(r#"rel="next""#));
        assert!(!has_next_rel_marker(r#"rel="previous""#));
        assert!(!has_next_rel_marker(r#"xrel="next""#), "\\b 前置词边界");
        assert!(!has_next_rel_marker("rel=nextx"));
        assert!(!has_next_rel_marker(""));
    }

    #[test]
    fn repository_id_link_detection() {
        let link = r#"<https://api.github.com/repositories/123/branches?per_page=100&page=2>; rel="next""#;
        assert!(has_repository_id_link(link, "https://api.github.com"));
        assert!(!has_repository_id_link(link, "https://evil.invalid"));
        assert!(!has_repository_id_link(
            r#"<https://api.github.com/repositories/abc/branches>; rel="next""#,
            "https://api.github.com"
        ));
        assert!(!has_repository_id_link(
            r#"<https://api.github.com/repositories//branches>; rel="next""#,
            "https://api.github.com"
        ));
    }
}
