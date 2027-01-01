//! origin 分支枚举（`ls-remote --heads`）。
//!
//! 对应 `prtools/app/desktop_backend.py`：`_read_origin_heads`（:1360-1370）、
//! `list_origin_branches`（:1371-1383）。

use std::collections::BTreeMap;
use std::time::Duration;

use prtools_proto::{BackendError, ErrorCode};

use crate::fetch::{fetch_output, ManualCredential};
use crate::git::{GitRunner, TIMEOUT_LS_REMOTE_HEADS};
use crate::ref_error;
use crate::refs::{
    branch_names_case_insensitive, is_sha, plan_case_insensitive_branches, ref_name_valid, ZERO,
};

/// 解析 `ls-remote --heads` 的行（`_read_origin_heads`）。
///
/// 每行必须是 `<40 hex>\trefs/heads/<name>`；名字/ref 非法或重名 → `_ref_error`。
pub fn read_origin_heads(lines: &[&str]) -> Result<BTreeMap<String, String>, BackendError> {
    let mut heads: BTreeMap<String, String> = BTreeMap::new();
    for line in lines {
        let (sha, sep, ref_name) = match line.split_once('\t') {
            Some((sha, rest)) => (sha, "\t", rest),
            None => (*line, "", ""),
        };
        let name = ref_name.strip_prefix("refs/heads/");
        if sep.is_empty()
            || !is_sha(sha)
            || sha == ZERO
            || !ref_name.starts_with("refs/heads/")
            || !ref_name_valid(ref_name)
            || name.is_none()
            || heads.contains_key(name.unwrap_or(""))
        {
            return Err(ref_error());
        }
        heads.insert(name.unwrap_or("").to_string(), sha.to_string());
    }
    Ok(heads)
}

/// `list_origin_branches` 的结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OriginBranches {
    /// 排序后的远端分支名（`(casefold, name)`）。
    pub origin_branches: Vec<String>,
    /// 解析出的 `name -> sha`。
    pub online_heads: BTreeMap<String, String>,
    /// `fetched_heads` 为 `Some` 时，线上 heads 是否与本地已 fetch 的
    /// heads 一致（不一致时 backend 应使 branches 缓存失效）。
    pub branches_fresh: bool,
}

/// `list_origin_branches`（desktop_backend.py:1371-1383）。
///
/// `fetched_heads`：当前已 fetch 的分支 map（等价于 Python 的
/// `self.fetched` 为真时的 `{row["name"]: row["sha"]}`）；`None` 表示尚未
/// fetch。响应大小检查对齐 `_response_fits(names)`。
pub fn list_origin_branches(
    runner: &GitRunner,
    credential: Option<&ManualCredential<'_>>,
    fetched_heads: Option<&BTreeMap<String, String>>,
) -> Result<OriginBranches, BackendError> {
    let output = fetch_output(
        runner,
        &["ls-remote", "--heads", "origin"],
        TIMEOUT_LS_REMOTE_HEADS,
        credential,
    )?;
    let lines: Vec<&str> = if output.is_empty() {
        Vec::new()
    } else {
        output.split('\n').collect()
    };
    let mut online_heads = read_origin_heads(&lines)?;
    if branch_names_case_insensitive(runner)? {
        let local_heads = fetched_heads.cloned().unwrap_or_default();
        online_heads = plan_case_insensitive_branches(&local_heads, &online_heads)?.remote_heads;
    }
    let mut names: Vec<String> = online_heads.keys().cloned().collect();
    names.sort_by(|a, b| {
        a.to_lowercase()
            .cmp(&b.to_lowercase())
            .then_with(|| a.cmp(b))
    });
    // _response_fits(names)：encode_response({"ok": True, "data": names}) 尺寸
    let encoded = serde_json::to_string(&serde_json::json!({"ok": true, "data": names}))
        .map_err(|_| BackendError::new(ErrorCode::InternalError))?;
    if encoded.len() + 1 > prtools_proto::MAX_RESPONSE_CHARS {
        return Err(BackendError::with_message(
            ErrorCode::ResponseTooLarge,
            "Too many remote branches to display.",
        ));
    }
    let branches_fresh = match fetched_heads {
        Some(fetched) => fetched == &online_heads,
        None => false,
    };
    Ok(OriginBranches {
        origin_branches: names,
        online_heads,
        branches_fresh,
    })
}

/// 调用方可直接断言 `list_origin_branches` 使用的超时与参数（文档/测试辅助）。
pub const LIST_TIMEOUT: Duration = TIMEOUT_LS_REMOTE_HEADS;

#[cfg(test)]
mod tests {
    use super::*;

    fn sha(ch: char) -> String {
        std::iter::repeat_n(ch, 40).collect()
    }

    #[test]
    fn read_origin_heads_accepts_valid_listing() {
        let a = format!("{}\trefs/heads/main", sha('a'));
        let b = format!("{}\trefs/heads/feature", sha('b'));
        let heads = read_origin_heads(&[a.as_str(), b.as_str()]).unwrap();
        assert_eq!(heads.len(), 2);
        assert_eq!(heads["main"], sha('a'));
        assert_eq!(heads["feature"], sha('b'));
    }

    #[test]
    fn read_origin_heads_rejects_invalid_lines() {
        let good = sha('a');
        let bad_lines = vec![
            format!("{good} refs/heads/main"), // 无 tab
            format!("{}\trefs/heads/main", "A".repeat(40)), // 大写 SHA
            format!("{}\trefs/heads/main", ZERO), // 全零
            format!("{good}\trefs/tags/v1"), // 非 heads
            format!("{good}\trefs/heads/bad name"), // 非法 ref
            format!("{good}\trefs/heads/"), // 空名字
        ];
        for line in bad_lines {
            assert!(read_origin_heads(&[line.as_str()]).is_err());
        }
        let dup = format!("{good}\trefs/heads/main");
        assert!(read_origin_heads(&[dup.as_str(), dup.as_str()]).is_err());
    }
}
