//! tags 相关无状态 Git 能力：
//! - `object_types`（`_object_types`，desktop_backend.py:740-760）
//! - `tag_rows`（`_tag_rows`，:761-805）
//! - `origin_tag_targets`（`_origin_tag_targets`，:1384-1423）
//! - `workflow_files`（`_workflow_files`，:691-712）
//! - `reachable_tags`（`reachable_tags`，:1303-1352；关联上下文校验属 backend）
//!
//! 对齐 lib.rs 记录的受控差异 2（不移植 `created_at`）与 9（无版本缓存）。

use std::collections::BTreeMap;
use prtools_proto::{BackendError, ErrorCode};

use crate::fetch::{fetch_output, ManualCredential};
use crate::git::{
    GitRunner, TIMEOUT_CAT_FILE, TIMEOUT_LS_REMOTE_TAGS, TIMEOUT_LOCAL, TIMEOUT_MERGED_REFS,
};
use crate::refs::{
    direct, is_sha, parse_refs, ref_name_valid, refs, RefMap, TAGS, ZERO,
};
use crate::{
    branch_changed_error, history_unavailable_error, invalid_tag_listing_error,
    ref_error, snapshot_changed_error, workflow_tags_unavailable_error,
};

/// DEPLOY_WORKFLOW（desktop_backend.py:100）。
pub const DEPLOY_WORKFLOW: &str = "build-and-deploy.yaml";
/// PUSH_WORKFLOW（desktop_backend.py:101）。
pub const PUSH_WORKFLOW: &str = "build-and-push.yaml";
/// POM_TAG_BRANCHES（desktop_backend.py:102）。
pub const POM_TAG_BRANCHES: [&str; 3] = ["env-d2-2b4", "env_d1_2b4", "env-d1-2b4"];

/// `uses_pom_tag_suggestion`（desktop_backend.py:122-123）。
pub fn uses_pom_tag_suggestion(workflow_files: &[String], branch: &str) -> bool {
    workflow_files == [PUSH_WORKFLOW.to_string()] && POM_TAG_BRANCHES.contains(&branch)
}

/// `allows_tag_creation`（desktop_backend.py:126-132）。
pub fn allows_tag_creation(workflow_files: &[String], branch: &str) -> bool {
    let deploy = [DEPLOY_WORKFLOW.to_string()];
    let push = [PUSH_WORKFLOW.to_string()];
    if workflow_files != deploy && workflow_files != push {
        return false;
    }
    if POM_TAG_BRANCHES.contains(&branch) {
        return uses_pom_tag_suggestion(workflow_files, branch);
    }
    branch != "env-d1" || workflow_files == deploy
}

/// `_local_object_reads_safe`（desktop_backend.py:613-626）。
///
/// 无会话缓存（lib.rs 偏离 9）：每次调用最多执行一次 `git version`。
/// spawn 失败时返回 false（等价于调用方 try/except 处理）。
pub fn local_object_reads_safe(runner: &GitRunner) -> bool {
    let version = match runner.local(&["version"], TIMEOUT_LOCAL, None) {
        Ok(output) => output,
        Err(_) => return false,
    };
    let has_no_lazy_fetch = version.code() == 0
        && !version.has_stderr()
        && parse_git_version(version.stdout())
            .is_some_and(|(major, minor)| (major, minor) >= (2, 46));
    if has_no_lazy_fetch {
        return true;
    }
    let config = match runner.local(
        &[
            "config",
            "--get-regexp",
            r"^(extensions\.partialclone|remote\..*\.promisor)$",
        ],
        TIMEOUT_LOCAL,
        None,
    ) {
        Ok(output) => output,
        Err(_) => return false,
    };
    config.code() == 1 && config.stdout().is_empty() && !config.has_stderr()
}

/// 解析 `git version X.Y...` 的主/次版本（正则 `([0-9]{1,3})\.([0-9]{1,3})`）。
fn parse_git_version(stdout: &str) -> Option<(u32, u32)> {
    let rest = stdout.strip_prefix("git version ")?;
    let mut parts = rest.split(['.', ' ', '\n', '\r', '\t', '-']);
    let major = parts.next()?;
    let minor = parts.next()?;
    if major.is_empty()
        || minor.is_empty()
        || major.len() > 3
        || minor.len() > 3
        || !major.bytes().all(|b| b.is_ascii_digit())
        || !minor.bytes().all(|b| b.is_ascii_digit())
    {
        return None;
    }
    // 匹配 `git version ([0-9]{1,3})\.([0-9]{1,3})(?:\.|\s|$)`
    let after_minor_index = "git version ".len() + major.len() + 1 + minor.len();
    let ch = stdout[after_minor_index..].chars().next();
    match ch {
        None | Some('.') => {}
        Some(c) if c.is_ascii_whitespace() => {}
        _ => return None,
    }
    Some((major.parse().ok()?, minor.parse().ok()?))
}

/// `_object_types`（desktop_backend.py:740-760）。
///
/// 输入批量表达式（`<oid>` 或 `<oid>^{}`），返回 `expr -> (oid, kind)`；
/// `missing` 行跳过。
pub fn object_types(
    runner: &GitRunner,
    expressions: &[String],
) -> Result<BTreeMap<String, (String, String)>, BackendError> {
    if expressions.is_empty() {
        return Ok(BTreeMap::new());
    }
    let input = format!("{}\n", expressions.join("\n"));
    let result = runner.local(
        &["cat-file", "--batch-check=%(objectname) %(objecttype)"],
        TIMEOUT_CAT_FILE,
        Some(&input),
    )?;
    let lines = crate::split_lines(result.stdout());
    if result.code() != 0 || result.has_stderr() || lines.len() != expressions.len() {
        return Err(ref_error());
    }
    let mut objects = BTreeMap::new();
    for (expr, line) in expressions.iter().zip(lines) {
        let (oid, sep, kind) = match line.split_once(' ') {
            Some((oid, rest)) => (oid, " ", rest),
            None => (line, "", ""),
        };
        if sep.is_empty() {
            return Err(ref_error());
        }
        if oid == expr && kind == "missing" {
            continue;
        }
        if !is_sha(oid)
            || oid == ZERO
            || !matches!(kind, "commit" | "tag" | "blob" | "tree")
            || (!expr.ends_with("^{}") && oid != expr)
        {
            return Err(ref_error());
        }
        objects.insert(expr.clone(), (oid.to_string(), kind.to_string()));
    }
    Ok(objects)
}

/// tag 展示行（`_tag_rows`；`created_at` 不移植，见 lib.rs 偏离 2）。
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct TagRow {
    pub name: String,
    pub sha: Option<String>,
    pub created_epoch: Option<i64>,
}

/// `_tag_rows`（desktop_backend.py:761-805）：
/// 返回（rows, targets, complete）。字典解析错误被吞掉（与 Python 一致）。
pub fn tag_rows(
    runner: &GitRunner,
    refs_map: &RefMap,
) -> (Vec<TagRow>, BTreeMap<String, String>, bool) {
    let direct_map = direct(refs_map, TAGS);
    let mut objects: BTreeMap<String, (String, String)> = BTreeMap::new();
    let can_read = if direct_map.is_empty() {
        true
    } else {
        local_object_reads_safe(runner)
    };
    if can_read {
        let oids: Vec<String> = {
            let mut values: Vec<String> = direct_map.values().cloned().collect();
            values.sort();
            values.dedup();
            values
        };
        let mut read_objects = |runner: &GitRunner, oids: &[String]| -> Result<(), BackendError> {
            let first = object_types(runner, oids)?;
            objects.extend(first);
            let annotated: Vec<String> = oids
                .iter()
                .filter(|oid| {
                    objects
                        .get(*oid)
                        .is_some_and(|(_, kind)| kind == "tag")
                })
                .map(|oid| format!("{oid}^{{}}"))
                .collect();
            let second = object_types(runner, &annotated)?;
            objects.extend(second);
            Ok(())
        };
        let _ = read_objects(runner, &oids);
    }
    let mut dates: BTreeMap<String, i64> = BTreeMap::new();
    if !direct_map.is_empty() && can_read {
        let result = runner.local(
            &[
                "for-each-ref",
                "--format=%(refname)%09%(objectname)%09%(creatordate:unix)",
                TAGS,
            ],
            TIMEOUT_LOCAL,
            None,
        );
        if let Ok(result) = result {
            if result.code() == 0 && !result.has_stderr() {
                for line in result.stdout().split('\n') {
                    let (ref_name, sep, values) = match line.split_once('\t') {
                        Some(parts) => (parts.0, "\t", parts.1),
                        None => continue,
                    };
                    if sep.is_empty() {
                        continue;
                    }
                    let (oid, osep, text) = match values.split_once('\t') {
                        Some(parts) => (parts.0, "\t", parts.1),
                        None => continue,
                    };
                    if osep.is_empty() {
                        continue;
                    }
                    let matches_ref = refs_map
                        .get(ref_name)
                        .is_some_and(|entry| entry.oid == oid && entry.symref.is_empty());
                    if matches_ref && valid_epoch_text(text) {
                        if let Ok(value) = text.parse::<i64>() {
                            dates.insert(ref_name.to_string(), value);
                        }
                    }
                }
            }
        }
    }
    let mut rows: Vec<TagRow> = Vec::new();
    let mut targets: BTreeMap<String, String> = BTreeMap::new();
    for (name, raw) in &direct_map {
        let (mut oid, mut kind) = match objects.get(raw) {
            Some((oid, kind)) => (Some(oid.clone()), Some(kind.clone())),
            None => (None, None),
        };
        if kind.as_deref() == Some("tag") {
            match objects.get(&format!("{raw}^{{}}")) {
                Some((peeled_oid, peeled_kind)) => {
                    oid = Some(peeled_oid.clone());
                    kind = Some(peeled_kind.clone());
                }
                None => {
                    oid = None;
                    kind = None;
                }
            }
        }
        if let Some(oid_value) = &oid {
            if kind.as_deref() != Some("tag") {
                targets.insert(name.clone(), oid_value.clone());
            }
        }
        let ref_name = format!("{TAGS}/{name}");
        let epoch = dates.get(&ref_name).copied();
        let sha = if kind.as_deref() == Some("commit") {
            oid.clone()
        } else {
            None
        };
        rows.push(TagRow {
            name: name.clone(),
            sha,
            created_epoch: epoch,
        });
    }
    rows.sort_by(|a, b| {
        let a_none = a.created_epoch.is_none();
        let b_none = b.created_epoch.is_none();
        a_none
            .cmp(&b_none)
            .then_with(|| {
                (-(a.created_epoch.unwrap_or(0))).cmp(&(-(b.created_epoch.unwrap_or(0))))
            })
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
            .then_with(|| a.name.cmp(&b.name))
    });
    let complete = targets.len() == direct_map.len() && direct_map.len() == refs_map.len();
    (rows, targets, complete)
}

fn valid_epoch_text(text: &str) -> bool {
    let rest = text.strip_prefix('-').unwrap_or(text);
    !rest.is_empty() && rest.len() <= 18 && rest.bytes().all(|b| b.is_ascii_digit())
}

/// `_origin_tag_targets`（desktop_backend.py:1384-1423）。
///
/// `include_heads` 时同时校验 `refs/heads/*` 行（可通过 [`origin_heads_of`]
/// 获取）。所有失败均按 Python 的会话外包装映射为
/// `workflow_tags_unavailable` 固定错误。
pub fn origin_tag_targets(
    runner: &GitRunner,
    credential: Option<&ManualCredential<'_>>,
    names_only: bool,
    include_heads: bool,
) -> Result<BTreeMap<String, String>, BackendError> {
    let mut args: Vec<&str> = vec!["ls-remote"];
    if include_heads {
        args.push("--heads");
    }
    args.push("--tags");
    if names_only {
        args.push("--refs");
    }
    args.push("origin");
    let output = fetch_output(runner, &args, TIMEOUT_LS_REMOTE_TAGS, credential)
        .map_err(|_| workflow_tags_unavailable_error())?;
    let mut direct: BTreeMap<String, String> = BTreeMap::new();
    let mut peeled: BTreeMap<String, String> = BTreeMap::new();
    let mut heads: Vec<String> = Vec::new();
    let trimmed = output.strip_suffix('\n').unwrap_or(&output);
    if !trimmed.is_empty() {
        for line in trimmed.split('\n') {
            let (sha, separator, ref_name) = match line.split_once('\t') {
                Some((sha, rest)) => (sha, "\t", rest),
                None => (line, "", ""),
            };
            if include_heads && ref_name.starts_with("refs/heads/") {
                heads.push(line.to_string());
                continue;
            }
            if separator.is_empty()
                || !is_sha(sha)
                || sha == ZERO
                || !ref_name.starts_with("refs/tags/")
            {
                return Err(invalid_tag_listing_error());
            }
            let mut name = &ref_name["refs/tags/".len()..];
            let is_peeled = name.ends_with("^{}");
            if is_peeled {
                name = &name[..name.len() - 3];
            }
            let group = if is_peeled { &mut peeled } else { &mut direct };
            if !ref_name_valid(&format!("refs/tags/{name}"))
                || group.contains_key(name)
                || (names_only && is_peeled)
            {
                return Err(invalid_tag_listing_error());
            }
            group.insert(name.to_string(), sha.to_string());
        }
    }
    if !peeled.keys().all(|name| direct.contains_key(name)) {
        return Err(invalid_tag_listing_error());
    }
    if include_heads {
        let refs_heads: Vec<&str> = heads.iter().map(String::as_str).collect();
        let _ = crate::remote::read_origin_heads(&refs_heads)
            .map_err(|_| invalid_tag_listing_error())?;
    }
    Ok(direct
        .iter()
        .map(|(name, sha)| {
            (
                name.clone(),
                peeled.get(name).unwrap_or(sha).clone(),
            )
        })
        .collect())
}

/// 远端 Tag 目标与线上 heads 的组合结果。
pub type TagTargetsWithHeads = (BTreeMap<String, String>, BTreeMap<String, String>);

/// 解析 `origin_tag_targets(include_heads=true)` 同时读取的 heads（对齐
/// `_read_origin_heads` 副作用）；返回 `(tag_targets, online_heads)`。
pub fn origin_tag_targets_with_heads(
    runner: &GitRunner,
    credential: Option<&ManualCredential<'_>>,
    names_only: bool,
    include_heads: bool,
) -> Result<TagTargetsWithHeads, BackendError> {
    if !include_heads {
        let targets = origin_tag_targets(runner, credential, names_only, false)?;
        return Ok((targets, BTreeMap::new()));
    }
    let mut args: Vec<&str> = vec!["ls-remote", "--heads", "--tags"];
    if names_only {
        args.push("--refs");
    }
    args.push("origin");
    let output = fetch_output(runner, &args, TIMEOUT_LS_REMOTE_TAGS, credential)
        .map_err(|_| workflow_tags_unavailable_error())?;
    let trimmed = output.strip_suffix('\n').unwrap_or(&output);
    let mut direct: BTreeMap<String, String> = BTreeMap::new();
    let mut peeled: BTreeMap<String, String> = BTreeMap::new();
    let mut heads: Vec<&str> = Vec::new();
    if !trimmed.is_empty() {
        for line in trimmed.split('\n') {
            let (sha, separator, ref_name) = match line.split_once('\t') {
                Some((sha, rest)) => (sha, "\t", rest),
                None => (line, "", ""),
            };
            if ref_name.starts_with("refs/heads/") {
                heads.push(line);
                continue;
            }
            if separator.is_empty()
                || !is_sha(sha)
                || sha == ZERO
                || !ref_name.starts_with("refs/tags/")
            {
                return Err(invalid_tag_listing_error());
            }
            let mut name = &ref_name["refs/tags/".len()..];
            let is_peeled = name.ends_with("^{}");
            if is_peeled {
                name = &name[..name.len() - 3];
            }
            let group = if is_peeled { &mut peeled } else { &mut direct };
            if !ref_name_valid(&format!("refs/tags/{name}"))
                || group.contains_key(name)
                || (names_only && is_peeled)
            {
                return Err(invalid_tag_listing_error());
            }
            group.insert(name.to_string(), sha.to_string());
        }
    }
    if !peeled.keys().all(|name| direct.contains_key(name)) {
        return Err(invalid_tag_listing_error());
    }
    let online_heads = crate::remote::read_origin_heads(&heads)
        .map_err(|_| workflow_tags_unavailable_error())?;
    let targets = direct
        .into_iter()
        .map(|(name, sha)| {
            let target = peeled.get(&name).cloned().unwrap_or(sha);
            (name, target)
        })
        .collect();
    Ok((targets, online_heads))
}

/// `_workflow_files`（desktop_backend.py:691-712）。
pub fn workflow_files(
    runner: &GitRunner,
    heads: &BTreeMap<String, String>,
    default_branch: Option<&str>,
) -> Vec<String> {
    let sha = match default_branch.and_then(|name| heads.get(name)) {
        Some(value) if is_sha(value) => value.clone(),
        _ => return Vec::new(),
    };
    let prefix = ".github/workflows/";
    let mut paths: Vec<String> = [DEPLOY_WORKFLOW, PUSH_WORKFLOW]
        .iter()
        .map(|name| format!("{prefix}{name}"))
        .collect();
    paths.sort();
    if !local_object_reads_safe(runner) {
        return Vec::new();
    }
    let mut args: Vec<&str> = vec!["ls-tree", "-r", &sha, "--"];
    for path in &paths {
        args.push(path.as_str());
    }
    let result = match runner.local(&args, TIMEOUT_LOCAL, None) {
        Ok(output) => output,
        Err(_) => return Vec::new(),
    };
    if result.code() != 0 || result.has_stderr() {
        return Vec::new();
    }
    let mut files: Vec<String> = Vec::new();
    for line in result.stdout().split('\n') {
        let (mode, separator, path) = match line.split_once('\t') {
            Some(parts) => (parts.0, "\t", parts.1),
            None => continue,
        };
        if !separator.is_empty()
            && paths.iter().any(|p| p == path)
            && (mode.starts_with("100644 blob ") || mode.starts_with("100755 blob "))
        {
            files.push(path[prefix.len()..].to_string());
        }
    }
    files.sort();
    files
}

/// `reachable_tags`（desktop_backend.py:1303-1352）的结果。
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ReachableTags {
    pub names: Vec<String>,
    pub shallow: bool,
    pub local: bool,
    pub snapshot: Option<String>,
}

/// 无状态版 `reachable_tags`：只返回前 5 个匹配 tag 名（按 creatordate 排序）。
///
/// 与 Python 的差异（见 lib.rs 偏离 12 与未移植项说明）：
/// - 不做 checkout 身份校验（由调用方在调用前后执行）；
/// - 不计算/校验 association context 与 evidence（属 backend）；
///   `shallow` 由调用方提供；`local_object_reads_safe` 仍在此校验；
/// - 校验 `sha` 必须是当前 `branch_heads` 之一。
pub fn reachable_tags(
    runner: &GitRunner,
    sha: &str,
    query: &str,
    branch_heads: &[String],
    tags_fresh: bool,
    shallow: bool,
    snapshot: Option<String>,
) -> Result<ReachableTags, BackendError> {
    if !is_sha(sha) || !branch_heads.iter().any(|head| head == sha) {
        return Err(branch_changed_error());
    }
    let observed = refs(runner, &[crate::refs::HEADS, TAGS]).map_err(|error| {
        if error.code == ErrorCode::GitRefsUnavailable {
            snapshot_changed_error()
        } else {
            error
        }
    })?;
    if !local_object_reads_safe(runner) {
        return Err(history_unavailable_error());
    }
    let heads = direct(&observed[0], crate::refs::HEADS);
    if !heads.values().any(|value| value == sha) {
        return Err(branch_changed_error());
    }
    let namespaces_vec: Vec<&str> = if tags_fresh {
        vec![TAGS]
    } else {
        vec![TAGS, "refs/tags"]
    };
    let namespaces: &[&str] = &namespaces_vec;
    let local_tags = if tags_fresh {
        None
    } else {
        Some(refs(runner, &["refs/tags"]).map_err(|_| snapshot_changed_error())?[0].clone())
    };
    let merged_arg = format!("--merged={sha}");
    let mut args: Vec<&str> = vec![
        "for-each-ref",
        merged_arg.as_str(),
        "--sort=-creatordate",
        crate::refs::REF_FORMAT,
    ];
    args.extend_from_slice(namespaces);
    let result = runner.local(&args, TIMEOUT_MERGED_REFS, None)?;
    let groups = parse_refs(
        result.stdout(),
        result.code(),
        result.has_stderr(),
        namespaces,
    )?;
    let mut names: Vec<String> = Vec::new();
    let query_folded = query.to_lowercase();
    for line in result.stdout().split('\n') {
        let ref_name = line.split('\t').next().unwrap_or("");
        for (ns, group) in namespaces.iter().zip(groups.iter()) {
            if let Some(entry) = group.get(ref_name) {
                if entry.symref.is_empty() {
                    let name = &ref_name[ns.len() + 1..];
                    if name.to_lowercase().contains(&query_folded) && !names.iter().any(|n| n == name)
                    {
                        names.push(name.to_string());
                    }
                    break;
                }
            }
        }
        if names.len() == 5 {
            break;
        }
    }
    if let Some(local) = local_tags {
        let current =
            refs(runner, &["refs/tags"]).map_err(|_| snapshot_changed_error())?;
        if current[0] != local {
            return Err(snapshot_changed_error());
        }
    }
    Ok(ReachableTags {
        names,
        shallow,
        local: !tags_fresh,
        snapshot,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn workflow_policy_matches_python() {
        let deploy = vec![DEPLOY_WORKFLOW.to_string()];
        let push = vec![PUSH_WORKFLOW.to_string()];
        assert!(allows_tag_creation(&deploy, "main"));
        assert!(allows_tag_creation(&push, "main"));
        assert!(allows_tag_creation(&deploy, "env-d1"));
        assert!(!allows_tag_creation(&push, "env-d1"));
        assert!(!allows_tag_creation(&deploy, "env-d2-2b4"));
        assert!(allows_tag_creation(&push, "env-d2-2b4"));
        assert!(!allows_tag_creation(&[], "main"));
        assert!(uses_pom_tag_suggestion(&push, "env_d1_2b4"));
    }

    #[test]
    fn parse_git_version_works() {
        assert_eq!(parse_git_version("git version 2.46.0\n"), Some((2, 46)));
        assert_eq!(parse_git_version("git version 2.43.0.windows.1"), Some((2, 43)));
        assert_eq!(parse_git_version("git version 2.46"), Some((2, 46)));
        assert_eq!(parse_git_version("git version 2.46-rc0"), None);
        assert_eq!(parse_git_version("not git"), None);
        assert_eq!(parse_git_version("git version 246"), None);
    }

    #[test]
    fn epoch_text_validation() {
        assert!(valid_epoch_text("0"));
        assert!(valid_epoch_text("-1"));
        assert!(valid_epoch_text("1700000000"));
        assert!(!valid_epoch_text(""));
        assert!(!valid_epoch_text("-"));
        assert!(!valid_epoch_text("1234567890123456789"));
        assert!(!valid_epoch_text("abc"));
    }
}
