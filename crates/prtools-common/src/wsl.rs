//! WSL 路径解析：对齐 `prtools/app/desktop_client.py:18,55-57`。
//!
//! Python 正则：`^//wsl(?:\.localhost|\$)/([^/]+)(/.*)?$`（re.I，忽略大小写），
//! 匹配前先把 `\` 全部替换为 `/`；返回 `(distro, linux_path)`，第二组缺失时为 `/`。

/// 解析 `//wsl.localhost/<distro>/...` 或 `//wsl$/<distro>/...`。
///
/// 返回 `(distro, linux_path)`；不匹配时返回 `None`。
pub fn parse_wsl_path(path: &str) -> Option<(String, String)> {
    let normalized = path.replace('\\', "/");
    const PREFIX_A: &str = "//wsl.localhost/"; // 15 字符
    const PREFIX_B: &str = "//wsl$/"; //        7 字符
    let after_prefix = if normalized.len() >= PREFIX_A.len()
        && normalized[..PREFIX_A.len()].eq_ignore_ascii_case(PREFIX_A)
    {
        &normalized[PREFIX_A.len()..]
    } else if normalized.len() >= PREFIX_B.len()
        && normalized[..PREFIX_B.len()].eq_ignore_ascii_case(PREFIX_B)
    {
        &normalized[PREFIX_B.len()..]
    } else {
        return None;
    };
    // 正则 [^/]+ 要求发行版名非空。
    let mut parts = after_prefix.splitn(2, '/');
    let distro = parts.next().unwrap_or("");
    if distro.is_empty() {
        return None;
    }
    // Python: match.group(2) or "/"
    let linux_path = match parts.next() {
        Some(tail) => format!("/{tail}"),
        None => "/".to_string(),
    };
    Some((distro.to_string(), linux_path))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_wsl_localhost_form() {
        assert_eq!(
            parse_wsl_path("//wsl.localhost/Ubuntu-22.04/home/demo/repo"),
            Some(("Ubuntu-22.04".into(), "/home/demo/repo".into()))
        );
        assert_eq!(
            parse_wsl_path("//wsl.localhost/Debian/var/log"),
            Some(("Debian".into(), "/var/log".into()))
        );
    }

    #[test]
    fn parses_wsl_dollar_form() {
        assert_eq!(
            parse_wsl_path("//wsl$/Debian/var/log"),
            Some(("Debian".into(), "/var/log".into()))
        );
    }

    #[test]
    fn case_insensitive_prefix() {
        assert_eq!(
            parse_wsl_path("//WSL.LOCALHOST/ubuntu/home"),
            Some(("ubuntu".into(), "/home".into()))
        );
        assert_eq!(
            parse_wsl_path("//WSL$/Debian/x"),
            Some(("Debian".into(), "/x".into()))
        );
    }

    #[test]
    fn backslashes_are_normalized() {
        // desktop_client.py:56 的 replace("\\", "/")
        assert_eq!(
            parse_wsl_path(r"\\wsl.localhost\Ubuntu\home\demo"),
            Some(("Ubuntu".into(), "/home/demo".into()))
        );
    }

    #[test]
    fn missing_linux_path_defaults_to_root() {
        // Python: match.group(2) or "/"
        assert_eq!(
            parse_wsl_path("//wsl$/Ubuntu"),
            Some(("Ubuntu".into(), "/".into()))
        );
    }

    #[test]
    fn non_matches_return_none() {
        assert_eq!(parse_wsl_path("/home/demo"), None);
        assert_eq!(parse_wsl_path(""), None);
        // 只有 wsl.localhost 形式，无 $ 别名裸形式
        assert_eq!(parse_wsl_path("//wsl/Debian/x"), None);
        assert_eq!(parse_wsl_path("//wsl.localhost/"), None);
        assert_eq!(parse_wsl_path("//wsl$/"), None);
        assert_eq!(parse_wsl_path("https://wsl.localhost/x"), None);
        assert_eq!(parse_wsl_path("//wsl.localhost//x"), None);
    }
}
