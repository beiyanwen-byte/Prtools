//! Ref 解析、校验与 checkout 身份指纹。
//!
//! 对应 `prtools/app/desktop_backend.py`：
//! `_ref_name_valid`（:88-96）、`_parse_refs`（:628-645）、`_refs`（:646-648）、
//! `_direct`（:650-653）、`_branch_rows`（:655-657）、`_checkout_identity`
//! （:548-563）。

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::time::Duration;

use prtools_proto::{BackendError, ErrorCode};

use crate::git::{GitRunner, TIMEOUT_LOCAL};
use crate::ref_error;

/// `_HEADS`（desktop_backend.py:53）。
pub const HEADS: &str = "refs/remotes/origin";
/// `_TAGS`（desktop_backend.py:54）。
pub const TAGS: &str = "refs/remotes/origin-tags";
/// `_ZERO`（desktop_backend.py:56）。
pub const ZERO: &str = "0000000000000000000000000000000000000000";
/// `_REF_FORMAT`（desktop_backend.py:57）。
pub const REF_FORMAT: &str = "--format=%(refname)%09%(objectname)%09%(symref)";

/// 一个 ref 的 OID 与 symref 目标（symref 为空表示直接 ref）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RefEntry {
    pub oid: String,
    pub symref: String,
}

/// ref 全名 → 条目。
pub type RefMap = BTreeMap<String, RefEntry>;

/// Git refname 规则（`_ref_name_valid`，desktop_backend.py:88-96）。
///
/// - 以 `refs/` 开头，不以 `/` 或 `.` 结尾；
/// - 不含控制字符（`<= 0x20`、`0x7f`）、`~ ^ : ? * \ [`、U+FFFD；
/// - 不含 `..` 或 `@{`；
/// - 以 `/` 分隔的每一段非空，不以 `.` 开头，不以 `.lock` 结尾。
pub fn ref_name_valid(ref_name: &str) -> bool {
    if !ref_name.starts_with("refs/") {
        return false;
    }
    if ref_name.ends_with('/') || ref_name.ends_with('.') {
        return false;
    }
    for ch in ref_name.chars() {
        let code = ch as u32;
        if code <= 0x20 || code == 0x7f {
            return false;
        }
        if matches!(ch, '~' | '^' | ':' | '?' | '*' | '\\' | '[') {
            return false;
        }
        if ch == '\u{fffd}' {
            return false;
        }
    }
    if ref_name.contains("..") || ref_name.contains("@{") {
        return false;
    }
    ref_name.split('/').all(|part| {
        !part.is_empty() && !part.starts_with('.') && !part.ends_with(".lock")
    })
}

/// `[0-9a-f]{40}` 的 SHA 校验（`_SHA`，desktop_backend.py:55）。
pub fn is_sha(value: &str) -> bool {
    value.len() == 40 && value.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// 解析 `for-each-ref` 输出（`_parse_refs`，desktop_backend.py:628-645）。
///
/// 与 Python 一致：`returncode != 0` 或 stderr 非空 → `git_refs_unavailable`；
/// 行按 `\t` 切分必须恰好 3 段；ref 必须属于某个给定 namespace、合法、
/// OID 为 40 位小写 hex 且非全零；symref 非空时必须合法；同 namespace 内
/// 重复 ref 拒绝。返回与 `namespaces` 同序的映射。
pub fn parse_refs(
    stdout: &str,
    returncode: i32,
    has_stderr: bool,
    namespaces: &[&str],
) -> Result<Vec<RefMap>, BackendError> {
    if returncode != 0 || has_stderr {
        return Err(ref_error());
    }
    let mut groups: Vec<RefMap> = namespaces.iter().map(|_| RefMap::new()).collect();
    for line in stdout.split('\n') {
        if line.is_empty() {
            continue;
        }
        let fields: Vec<&str> = line.split('\t').collect();
        if fields.len() != 3 {
            return Err(ref_error());
        }
        let (ref_name, oid, symref) = (fields[0], fields[1], fields[2]);
        let Some(index) = namespaces
            .iter()
            .position(|ns| ref_name.starts_with(&format!("{ns}/")))
        else {
            return Err(ref_error());
        };
        if !ref_name_valid(ref_name)
            || !is_sha(oid)
            || oid == ZERO
            || (!symref.is_empty() && !ref_name_valid(symref))
            || groups[index].contains_key(ref_name)
        {
            return Err(ref_error());
        }
        groups[index].insert(
            ref_name.to_string(),
            RefEntry {
                oid: oid.to_string(),
                symref: symref.to_string(),
            },
        );
    }
    Ok(groups)
}

/// `_refs`（desktop_backend.py:646-648）：读取给定 namespace 的全部 ref。
pub fn refs(runner: &GitRunner, namespaces: &[&str]) -> Result<Vec<RefMap>, BackendError> {
    let mut args: Vec<&str> = Vec::with_capacity(2 + namespaces.len());
    args.push("for-each-ref");
    args.push(REF_FORMAT);
    args.extend_from_slice(namespaces);
    let result = runner.local(&args, TIMEOUT_LOCAL, None)?;
    parse_refs(
        result.stdout(),
        result.code(),
        result.has_stderr(),
        namespaces,
    )
}

/// `_direct`（desktop_backend.py:650-653）：去掉 symref 与 `origin/HEAD`，
/// 返回 `去掉 namespace/ 前缀后的名字 → OID`。
pub fn direct(refs_map: &RefMap, namespace: &str) -> BTreeMap<String, String> {
    let prefix = format!("{namespace}/");
    let head = format!("{HEADS}/HEAD");
    let mut out = BTreeMap::new();
    for (ref_name, entry) in refs_map {
        if !entry.symref.is_empty() || *ref_name == head {
            continue;
        }
        if let Some(name) = ref_name.strip_prefix(&prefix) {
            out.insert(name.to_string(), entry.oid.clone());
        }
    }
    out
}

/// 分支列表条目（`_branch_rows`）。
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct BranchRow {
    pub name: String,
    pub sha: String,
}

/// 当前系统的 Git 工作区是否按大小写不敏感处理分支名。
///
/// Windows 原生构建始终启用（即使仓库配置缺失）；其他系统按
/// `core.ignorecase=true` 判定，便于在 Linux/macOS 上测试与模拟 Windows 行为。
pub fn branch_names_case_insensitive(runner: &GitRunner) -> Result<bool, BackendError> {
    if cfg!(windows) {
        return Ok(true);
    }
    let result = runner.local(
        &["config", "--type=bool", "--get", "core.ignorecase"],
        TIMEOUT_LOCAL,
        None,
    )?;
    let value = result.stdout().trim();
    if result.code() == 1 && value.is_empty() && !result.has_stderr() {
        return Ok(false);
    }
    if result.code() != 0 || result.has_stderr() {
        return Err(ref_error());
    }
    match value {
        "true" => Ok(true),
        "false" => Ok(false),
        _ => Err(ref_error()),
    }
}

/// 大小写不敏感文件系统上的分支折叠计划。
///
/// - `local_aliases`：每个本地跟踪分支名 → 该大小写组的规范名（用于移除重复项）；
/// - `remote_heads`：规范名 → 远端 OID（已按大小写折叠并去重）；
/// - `remote_fetch`：`(远端分支名, 规范名)`，每个大小写组只抓取一次。
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct CaseInsensitiveBranchPlan {
    pub local_aliases: BTreeMap<String, String>,
    pub remote_heads: BTreeMap<String, String>,
    pub remote_fetch: Vec<(String, String)>,
}

fn casefold_branch_groups(
    heads: &BTreeMap<String, String>,
) -> BTreeMap<String, Vec<(String, String)>> {
    let mut groups: BTreeMap<String, Vec<(String, String)>> = BTreeMap::new();
    for (name, sha) in heads {
        groups
            .entry(name.to_lowercase())
            .or_default()
            .push((name.clone(), sha.clone()));
    }
    groups
}

fn ensure_same_commit_per_casefold(
    groups: &BTreeMap<String, Vec<(String, String)>>,
) -> Result<(), BackendError> {
    for entries in groups.values() {
        if entries.len() > 1 {
            let first = &entries[0].1;
            if entries.iter().any(|(_, sha)| sha != first) {
                return Err(BackendError::new(ErrorCode::GitRefCaseConflict));
            }
        }
    }
    Ok(())
}

/// 计算大小写不敏感分支同步/列表计划。
///
/// 同一大小写组内 OID 相同 → 折叠并去重；OID 不同 → 返回
/// [`ErrorCode::GitRefCaseConflict`] 阻止同步。组内规范名优先沿用本地已有
/// 名称（避免在大小写不敏感文件系统上无故改大小写），本地不存在时取远端
/// 名称中字典序最小者。
pub fn plan_case_insensitive_branches(
    local_heads: &BTreeMap<String, String>,
    remote_heads: &BTreeMap<String, String>,
) -> Result<CaseInsensitiveBranchPlan, BackendError> {
    let local_groups = casefold_branch_groups(local_heads);
    let remote_groups = casefold_branch_groups(remote_heads);
    ensure_same_commit_per_casefold(&local_groups)?;
    ensure_same_commit_per_casefold(&remote_groups)?;

    let mut keys: BTreeSet<String> = BTreeSet::new();
    keys.extend(local_groups.keys().cloned());
    keys.extend(remote_groups.keys().cloned());

    let mut plan = CaseInsensitiveBranchPlan::default();
    for key in keys {
        let local_entries = local_groups.get(&key);
        let remote_entries = remote_groups.get(&key);
        let canonical = local_entries
            .and_then(|entries| entries.first())
            .or_else(|| remote_entries.and_then(|entries| entries.first()))
            .map(|(name, _)| name.clone())
            .ok_or_else(ref_error)?;
        if let Some(entries) = local_entries {
            for (name, _) in entries {
                plan.local_aliases.insert(name.clone(), canonical.clone());
            }
        }
        if let Some(entries) = remote_entries {
            let (_, sha) = entries.first().ok_or_else(ref_error)?;
            plan.remote_heads.insert(canonical.clone(), sha.clone());
            let fetch_name = entries
                .iter()
                .find(|(name, _)| *name == canonical)
                .map(|(name, _)| name)
                .unwrap_or(&entries[0].0);
            plan.remote_fetch
                .push((fetch_name.clone(), canonical));
        }
    }
    plan.remote_fetch.sort();
    Ok(plan)
}

/// `_branch_rows`（desktop_backend.py:655-657）：按 `(casefold, name)` 排序。
pub fn branch_rows(direct_map: &BTreeMap<String, String>) -> Vec<BranchRow> {
    let mut names: Vec<&String> = direct_map.keys().collect();
    names.sort_by(|a, b| {
        a.to_lowercase()
            .cmp(&b.to_lowercase())
            .then_with(|| a.cmp(b))
    });
    names
        .into_iter()
        .map(|name| BranchRow {
            name: name.clone(),
            sha: direct_map[name].clone(),
        })
        .collect()
}

/// checkout 身份指纹（`_checkout_identity` 返回元组的结构化形式）：
/// 解析后的 4 个绝对路径（toplevel、git-dir、common-dir、objects）+
/// 前 3 个路径的 `(st_dev, st_ino)` + origin URL。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CheckoutIdentity {
    pub resolved: (String, String, String, String),
    pub identity: ((u64, u64), (u64, u64), (u64, u64)),
    pub origin: String,
}

/// `_checkout_identity`（desktop_backend.py:548-563）。
///
/// 任一 git 调用失败 → `git_repository_invalid`（来自 `_git_output`）；
/// 路径数量/绝对性/解析/stat 失败 → `git_refs_unavailable`（`_ref_error`）。
pub fn checkout_identity(
    runner: &GitRunner,
    path: &Path,
) -> Result<CheckoutIdentity, BackendError> {
    if path.as_os_str().is_empty() {
        return Err(BackendError::with_message(
            prtools_proto::ErrorCode::GitRepositoryInvalid,
            "Select a local Git repository.",
        ));
    }
    // Python 用线程并发跑 origin 与 rev-parse；两者独立，串行等价。
    let origin = runner.output(&["remote", "get-url", "origin"], TIMEOUT_LOCAL)?;
    let output = runner.output(
        &[
            "rev-parse",
            "--path-format=absolute",
            "--show-toplevel",
            "--absolute-git-dir",
            "--git-common-dir",
            "--git-path",
            "objects",
        ],
        TIMEOUT_LOCAL,
    )?;
    let paths: Vec<&str> = output.split('\n').collect();
    if paths.len() != 4 || !paths.iter().all(|value| Path::new(value).is_absolute()) {
        return Err(ref_error());
    }
    let mut resolved: Vec<String> = Vec::with_capacity(4);
    let mut identity: Vec<(u64, u64)> = Vec::with_capacity(3);
    for (index, value) in paths.iter().enumerate() {
        let canonical = PathBuf::from(value)
            .canonicalize()
            .map_err(|_| ref_error())?;
        let canonical_str = canonical
            .to_str()
            .ok_or_else(ref_error)?
            .to_string();
        resolved.push(canonical_str);
        if index < 3 {
            let metadata = std::fs::metadata(&canonical).map_err(|_| ref_error())?;
            identity.push(file_identity(&metadata));
        }
    }
    Ok(CheckoutIdentity {
        resolved: (
            resolved[0].clone(),
            resolved[1].clone(),
            resolved[2].clone(),
            resolved[3].clone(),
        ),
        identity: (identity[0], identity[1], identity[2]),
        origin,
    })
}

#[cfg(unix)]
fn file_identity(metadata: &std::fs::Metadata) -> (u64, u64) {
    use std::os::unix::fs::MetadataExt;
    (metadata.dev(), metadata.ino())
}

#[cfg(not(unix))]
fn file_identity(_metadata: &std::fs::Metadata) -> (u64, u64) {
    // 已记录的受控偏离（见 lib.rs 偏离 4）：Windows 无 std 文件索引 API。
    (0, 0)
}

/// 供测试/调用方按任意超时读取（与 `refs` 相同但可定制超时）。
pub fn refs_with_timeout(
    runner: &GitRunner,
    namespaces: &[&str],
    timeout: Duration,
) -> Result<Vec<RefMap>, BackendError> {
    let mut args: Vec<&str> = Vec::with_capacity(2 + namespaces.len());
    args.push("for-each-ref");
    args.push(REF_FORMAT);
    args.extend_from_slice(namespaces);
    let result = runner.local(&args, timeout, None)?;
    parse_refs(
        result.stdout(),
        result.code(),
        result.has_stderr(),
        namespaces,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn map(pairs: &[(&str, &str, &str)]) -> RefMap {
        pairs
            .iter()
            .map(|(r, o, s)| {
                (
                    r.to_string(),
                    RefEntry {
                        oid: o.to_string(),
                        symref: s.to_string(),
                    },
                )
            })
            .collect()
    }

    #[test]
    fn ref_name_valid_rules() {
        assert!(ref_name_valid("refs/remotes/origin/main"));
        assert!(ref_name_valid("refs/tags/v1.0"));
        for bad in [
            "heads/main",
            "refs/heads/",
            "refs/heads/main.",
            "refs/heads/a b",
            "refs/heads/a\nb",
            "refs/heads/a~b",
            "refs/heads/a^b",
            "refs/heads/a:b",
            "refs/heads/a?b",
            "refs/heads/a*b",
            "refs/heads/a\\b",
            "refs/heads/a[b",
            "refs/heads/a..b",
            "refs/heads/a@{b",
            "refs/heads/.hidden",
            "refs/heads/foo.lock",
            "refs/heads//x",
            "refs/heads/x\u{fffd}",
        ] {
            assert!(!ref_name_valid(bad), "{bad:?}");
        }
    }

    #[test]
    fn parse_refs_preserves_direct_tag_at_end_of_output_with_trailing_tab() {
        let oid = "a".repeat(40);
        let output = format!("refs/remotes/origin-tags/v1\t{oid}\t");
        let groups = parse_refs(&output, 0, false, &[TAGS]).unwrap();
        assert_eq!(groups.len(), 1);
        let entry = &groups[0][&format!("{TAGS}/v1")];
        assert_eq!(entry.oid, oid);
        assert_eq!(entry.symref, "");
    }

    #[test]
    fn parse_refs_rejects_bad_input() {
        let oid = "a".repeat(40);
        let zero = "0".repeat(40);
        // 非零退出 / stderr
        assert!(parse_refs("", 1, false, &[HEADS]).is_err());
        assert!(parse_refs("", 0, true, &[HEADS]).is_err());
        // 字段数不对
        assert!(parse_refs("refs/remotes/origin/main\twhatever", 0, false, &[HEADS]).is_err());
        // 非法 SHA / 全零
        assert!(parse_refs(&format!("refs/remotes/origin/main\t{}\t", "A".repeat(40)), 0, false, &[HEADS]).is_err());
        assert!(parse_refs(&format!("refs/remotes/origin/main\t{zero}\t"), 0, false, &[HEADS]).is_err());
        // 不在 namespace
        assert!(parse_refs(&format!("refs/tags/v1\t{oid}\t"), 0, false, &[HEADS]).is_err());
        // 重复 ref
        let dup = format!("refs/remotes/origin/main\t{oid}\t\nrefs/remotes/origin/main\t{oid}\t");
        assert!(parse_refs(&dup, 0, false, &[HEADS]).is_err());
        // 非法 symref
        let bad_sym = format!("refs/remotes/origin/HEAD\t{oid}\tbad ref");
        assert!(parse_refs(&bad_sym, 0, false, &[HEADS]).is_err());
    }

    #[test]
    fn direct_excludes_symrefs_and_origin_head() {
        let oid_a = "a".repeat(40);
        let oid_b = "b".repeat(40);
        let refs_map = map(&[
            (&format!("{HEADS}/main"), &oid_a, ""),
            (&format!("{HEADS}/HEAD"), &oid_a, &format!("{HEADS}/main")),
            (&format!("{HEADS}/other"), &oid_b, &format!("{HEADS}/main")),
        ]);
        let d = direct(&refs_map, HEADS);
        assert_eq!(d.len(), 1);
        assert_eq!(d["main"], oid_a);
    }

    #[test]
    fn branch_rows_sorted_case_insensitively() {
        let oid = "a".repeat(40);
        let mut d = BTreeMap::new();
        for n in ["zeta", "Alpha", "beta"] {
            d.insert(n.to_string(), oid.clone());
        }
        let rows = branch_rows(&d);
        let names: Vec<&str> = rows.iter().map(|r| r.name.as_str()).collect();
        assert_eq!(names, vec!["Alpha", "beta", "zeta"]);
    }
    #[test]
    fn case_insensitive_plan_dedupes_same_sha_and_prefers_existing_local_name() {
        let a = "a".repeat(40);
        let b = "b".repeat(40);
        let local = BTreeMap::from([
            ("Release".to_string(), a.clone()),
            ("release".to_string(), a.clone()),
        ]);
        let remote = BTreeMap::from([
            ("Release".to_string(), a.clone()),
            ("release".to_string(), a.clone()),
            ("main".to_string(), b.clone()),
        ]);
        let Ok(plan) = plan_case_insensitive_branches(&local, &remote) else {
            panic!("case-insensitive plan");
        };
        assert_eq!(plan.local_aliases.get("Release"), Some(&"Release".to_string()));
        assert_eq!(plan.local_aliases.get("release"), Some(&"Release".to_string()));
        assert_eq!(plan.remote_heads.len(), 2);
        assert_eq!(plan.remote_heads.get("Release"), Some(&a));
        assert_eq!(plan.remote_heads.get("main"), Some(&b));
        assert_eq!(
            plan.remote_fetch,
            vec![
                ("Release".to_string(), "Release".to_string()),
                ("main".to_string(), "main".to_string())
            ]
        );
    }

    #[test]
    fn case_insensitive_plan_keeps_local_casing_when_remote_case_differs() {
        let a = "a".repeat(40);
        let local = BTreeMap::from([("release".to_string(), a.clone())]);
        let remote = BTreeMap::from([("Release".to_string(), a.clone())]);
        let Ok(plan) = plan_case_insensitive_branches(&local, &remote) else {
            panic!("case-insensitive plan");
        };
        assert_eq!(plan.local_aliases.get("release"), Some(&"release".to_string()));
        assert_eq!(plan.remote_heads.get("release"), Some(&a));
        assert_eq!(
            plan.remote_fetch,
            vec![("Release".to_string(), "release".to_string())]
        );
    }

    #[test]
    fn case_insensitive_plan_rejects_different_commits() {
        let a = "a".repeat(40);
        let b = "b".repeat(40);
        let local = BTreeMap::from([
            ("Release".to_string(), a.clone()),
            ("release".to_string(), b.clone()),
        ]);
        let error = plan_case_insensitive_branches(&local, &BTreeMap::new()).unwrap_err();
        assert_eq!(error.code, ErrorCode::GitRefCaseConflict);

        let remote = BTreeMap::from([
            ("Release".to_string(), a.clone()),
            ("release".to_string(), b.clone()),
        ]);
        let error = plan_case_insensitive_branches(&BTreeMap::new(), &remote).unwrap_err();
        assert_eq!(error.code, ErrorCode::GitRefCaseConflict);
    }

}
