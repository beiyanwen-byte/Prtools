//! origin 校验与规范化（`_repository_from_remote`，desktop_backend.py:134-178）。
//!
//! 只接受 GitHub.com 的 HTTPS / SSH 或 SCP 形式远端；永不回显原始 URL。

use prtools_proto::BackendError;

use crate::{unsupported_remote_invalid_error, unsupported_remote_parse_error};

/// 规范化结果：`repository` = `owner/name`；`credential_url` =
/// `https://github.com/owner/name.git`。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteInfo {
    pub repository: String,
    pub credential_url: String,
}

fn has_control(remote: &str) -> bool {
    remote
        .chars()
        .any(|c| (c as u32) <= 0x20 || (c as u32) == 0x7f)
}

/// Python `urllib.parse.unquote`（UTF-8，`errors="replace"`）。
pub fn unquote(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out: Vec<u8> = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            let h = hex_val(bytes[i + 1]);
            let l = hex_val(bytes[i + 2]);
            if let (Some(h), Some(l)) = (h, l) {
                out.push((h << 4) | l);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

struct ParsedRemote {
    scheme: String,
    username: Option<String>,
    password: Option<String>,
    host: String,
    port: Option<u16>,
    path: String,
}

/// 简化版 Python `urlsplit`（仅覆盖远端 URL 所需部分）。
fn urlsplit(remote: &str) -> Option<ParsedRemote> {
    let (scheme, rest) = remote.split_once("://")?;
    // fragment 先于 query 切分（Python urlsplit 语义）
    let (before_frag, fragment) = match rest.split_once('#') {
        Some((a, b)) => (a, Some(b)),
        None => (rest, None),
    };
    let (before_query, query) = match before_frag.split_once('?') {
        Some((a, b)) => (a, Some(b)),
        None => (before_frag, None),
    };
    // query/fragment 非空即拒绝（空字符串等价于 None，Python 允许纯 `?`/`#`）
    if query.is_some_and(|q| !q.is_empty()) || fragment.is_some_and(|f| !f.is_empty()) {
        return None;
    }
    let (authority, path) = match before_query.find('/') {
        Some(i) => (&before_query[..i], before_query[i..].to_string()),
        None => (before_query, String::new()),
    };
    let (userinfo, hostport) = match authority.rfind('@') {
        Some(i) => (Some(&authority[..i]), &authority[i + 1..]),
        None => (None, authority),
    };
    let (username, password) = match userinfo {
        Some(info) => match info.split_once(':') {
            Some((u, p)) => (Some(u.to_string()), Some(p.to_string())),
            None => (Some(info.to_string()), None),
        },
        None => (None, None),
    };
    // IPv6 字面量不适用于 github.com；按最后一个 ':' 拆分端口
    let (host_raw, port_text) = match hostport.rsplit_once(':') {
        Some((h, p)) if !h.contains(':') => (h, p),
        _ => (hostport, ""),
    };
    let port = if port_text.is_empty() {
        None
    } else {
        Some(port_text.parse::<u16>().ok()?)
    };
    Some(ParsedRemote {
        scheme: scheme.to_ascii_lowercase(),
        username,
        password,
        host: host_raw.to_ascii_lowercase(),
        port,
        path,
    })
}

/// `_repository_from_remote`（desktop_backend.py:134-178）。
pub fn repository_from_remote(remote: &str) -> Result<RemoteInfo, BackendError> {
    let parsed = parse_remote(remote).map_err(|_| unsupported_remote_parse_error())?;
    let (owner, mut name) = parsed;
    if name.ends_with(".git") {
        name.truncate(name.len() - 4);
    }
    if !valid_owner(&owner) || !valid_name(&name) || name == "." || name == ".." {
        return Err(unsupported_remote_invalid_error());
    }
    let repository = format!("{owner}/{name}");
    let credential_url = format!("https://github.com/{owner}/{name}.git");
    Ok(RemoteInfo {
        repository,
        credential_url,
    })
}

/// 描述仓库时的展示 origin：校验后 unquote + redact（对齐 describe_repository
/// 的 `github_api.redact_text(unquote(remote))`，desktop_backend.py:375-376）。
pub fn display_origin(remote: &str) -> Result<String, BackendError> {
    repository_from_remote(remote)?;
    Ok(prtools_common::redact(&unquote(remote), 4096))
}

fn parse_remote(remote: &str) -> Result<(String, String), ()> {
    if has_control(remote) {
        return Err(());
    }
    if remote.starts_with("https://")
        || remote.starts_with("http://")
        || remote.starts_with("ssh://")
    {
        let parsed = urlsplit(remote).ok_or(())?;
        if parsed.host != "github.com" {
            return Err(());
        }
        match parsed.scheme.as_str() {
            "https" => {
                if !matches!(parsed.port, None | Some(443)) {
                    return Err(());
                }
                // Python truthy 检查：空的 userinfo 不拒绝，非空即拒绝
                if parsed.username.as_deref().is_some_and(|u| !u.is_empty())
                    || parsed.password.as_deref().is_some_and(|p| !p.is_empty())
                {
                    return Err(());
                }
            }
            "http" => return Err(()),
            "ssh" => {
                if !matches!(parsed.port, None | Some(22)) {
                    return Err(());
                }
                if parsed.password.as_deref().is_some_and(|p| !p.is_empty()) {
                    return Err(());
                }
                match parsed.username.as_deref() {
                    None | Some("git") => {}
                    _ => return Err(()),
                }
            }
            _ => return Err(()),
        }
        let decoded = unquote(&parsed.path);
        let trimmed = decoded.trim_matches('/');
        let components: Vec<&str> = trimmed.split('/').collect();
        if components.len() != 2 {
            return Err(());
        }
        Ok((components[0].to_string(), components[1].to_string()))
    } else {
        // _SCP_REMOTE_RE = ^(?:git@)?github\.com:([^/]+)/(.+)$（re.I）
        let lower = remote.to_ascii_lowercase();
        let after = if lower.starts_with("git@github.com:") {
            &remote["git@github.com:".len()..]
        } else if lower.starts_with("github.com:") {
            &remote["github.com:".len()..]
        } else {
            return Err(());
        };
        let slash = after.find('/').ok_or(())?;
        let owner = &after[..slash];
        let rest = &after[slash + 1..];
        if owner.is_empty() || rest.is_empty() {
            return Err(());
        }
        Ok((owner.to_string(), unquote(rest)))
    }
}

fn valid_owner(owner: &str) -> bool {
    !owner.is_empty()
        && owner.len() <= 39
        && owner
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 100
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b'-'))
}

#[cfg(test)]
mod tests {
    use super::*;
    use prtools_proto::ErrorCode;

    #[test]
    fn https_ssh_and_scp_resolve_to_one_repo() {
        let expected = RemoteInfo {
            repository: "example-owner_enterprise/private-repo".into(),
            credential_url:
                "https://github.com/example-owner_enterprise/private-repo.git".into(),
        };
        for remote in [
            "https://github.com/example-owner_enterprise/private-repo.git",
            "git@github.com:example-owner_enterprise/private-repo.git",
            "ssh://git@github.com/example-owner_enterprise/private-repo.git",
        ] {
            assert_eq!(repository_from_remote(remote).unwrap(), expected, "{remote}");
        }
    }

    #[test]
    fn rejects_credentials_non_github_and_http() {
        for remote in [
            "https://user:synthetic-token@github.com/owner/repo.git",
            "https://example.invalid/owner/repo.git",
            "http://github.com/owner/repo.git",
            "ssh://user:password@github.com/owner/repo.git",
            "ssh://git@git\nhub.com/owner/repo.git",
        ] {
            let err = repository_from_remote(remote).unwrap_err();
            assert_eq!(err.code, ErrorCode::UnsupportedRemote);
            assert!(!err.message.contains("synthetic-token"));
        }
    }

    #[test]
    fn rejects_bad_owner_or_name() {
        for remote in [
            "https://github.com/../repo",
            "https://github.com/owner/..",
            "https://github.com/owner/a/b",
            "https://github.com/owner/repo%2Fextra",
            "https://github.com/Bad Owner/repo",
        ] {
            let err = repository_from_remote(remote).unwrap_err();
            assert_eq!(err.code, ErrorCode::UnsupportedRemote, "{remote}");
        }
    }

    #[test]
    fn display_origin_keeps_ssh_and_redacts() {
        let remote = "ssh://git@github.com:22/owner/repo.git";
        assert_eq!(display_origin(remote).unwrap(), remote);
        assert!(display_origin("https://user:secret@github.com/owner/repo.git").is_err());
    }
}
