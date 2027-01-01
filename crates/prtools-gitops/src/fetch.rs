//! 有边界的 fetch 与 staged sync（`_fetch_output` :806-836、`_staged_sync`
//! :945-1065 及辅助函数 `_branch_prune`/`_check_tag_namespace`/`_symbolic_target`/
//! `_uses_reftable`/`_check_stage_path`/`_require_direct_destination`/`_update_refs`）。
//!
//! 有状态部分（checkout 复核、缓存失效、freeze 标志、活动记录）不在本 crate；
//! 调用方传入 `expected_checkout`，本模块在每个关键点复核并在 `RepositoryChanged`
//! 时返回 `repository_changed` 固定错误（见 lib.rs 偏离 1）。

use std::cell::Cell;
use std::collections::{BTreeMap, BTreeSet};
use std::hash::BuildHasher;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use prtools_proto::{BackendError, ErrorCode};

pub use crate::git::ManualCredential;
use crate::git::{
    manual_credential_env, GitRunner, TIMEOUT_FETCH, TIMEOUT_LOCAL, TIMEOUT_LS_REMOTE_HEADS,
    TIMEOUT_UPDATE_REF,
};
use crate::refs::{
    branch_names_case_insensitive, checkout_identity, direct, is_sha,
    plan_case_insensitive_branches, ref_name_valid, refs, CaseInsensitiveBranchPlan,
    CheckoutIdentity, RefEntry, RefMap, HEADS, TAGS, ZERO,
};
use crate::tags::{tag_rows, TagRow};
use crate::{
    fetch_failed_error, ref_error, workflow_tags_unavailable_error,
};

/// `_session_lost`（desktop_backend.py:63-64）：会话丢失错误码集合。
fn session_lost(error: &BackendError) -> bool {
    matches!(
        error.code,
        ErrorCode::RepositoryChanged
            | ErrorCode::GithubAuthFailed
            | ErrorCode::GithubAuthRequired
    )
}

fn repository_changed_error() -> BackendError {
    BackendError::with_message(
        ErrorCode::RepositoryChanged,
        "Repository checkout or origin changed; reconnect.",
    )
}

/// `_fetch_output`（desktop_backend.py:806-836）。
///
/// - 无手动 token：
///   - `ls-remote` 调用：非零退出或 stderr 非空 → `git_refs_unavailable`，
///     成功返回去掉末尾单个 `\n` 的 stdout；
///   - 其他调用 → `git -C repo <args>`，非零退出 → `git_repository_invalid`，
///     成功返回 `stdout.strip()`。
/// - 有手动 token：token 经 `GIT_CONFIG_*` 环境注入（不进 argv/URL/配置/日志），
///   禁用 credential helper 与重定向并注入 Basic 头 + SSH→HTTPS 改写；
///   任何非零退出（或 ls-remote 的 stderr 非空）→ `git_fetch_failed`。
pub fn fetch_output(
    runner: &GitRunner,
    args: &[&str],
    timeout: Duration,
    credential: Option<&ManualCredential<'_>>,
) -> Result<String, BackendError> {
    let is_ls_remote = args.first() == Some(&"ls-remote");
    match credential {
        None => {
            if is_ls_remote {
                let result = runner.run_capture(args, None, timeout, &[], None)?;
                if result.code() != 0 || result.has_stderr() {
                    return Err(ref_error());
                }
                Ok(result
                    .stdout()
                    .strip_suffix('\n')
                    .unwrap_or(result.stdout())
                    .to_string())
            } else {
                runner.output(args, timeout)
            }
        }
        Some(ManualCredential { token }) => {
            let env_owned = manual_credential_env(token)?;
            let env_refs: Vec<(&str, &str)> = env_owned
                .iter()
                .map(|(key, value)| (key.as_str(), value.as_str()))
                .collect();
            let result = runner.run_capture(args, None, timeout, &env_refs, None)?;
            if result.code() != 0 || (is_ls_remote && result.has_stderr()) {
                return Err(fetch_failed_error());
            }
            if is_ls_remote {
                Ok(result
                    .stdout()
                    .strip_suffix('\n')
                    .unwrap_or(result.stdout())
                    .to_string())
            } else {
                Ok(result.stdout().trim().to_string())
            }
        }
    }
}

/// `_branch_prune`（desktop_backend.py:838-846）：读取 `remote.origin.prune`
/// 与 `fetch.prune`，第一个有定义的配置决定是否 prune；非法值 → `_ref_error`。
pub fn branch_prune(runner: &GitRunner) -> Result<bool, BackendError> {
    for key in ["remote.origin.prune", "fetch.prune"] {
        let result = runner.local(
            &["config", "--type=bool", "--get", key],
            TIMEOUT_LOCAL,
            None,
        )?;
        let trimmed = result.stdout().trim();
        if result.code() == 1 && result.stdout().is_empty() && !result.has_stderr() {
            continue;
        }
        if result.code() != 0
            || result.has_stderr()
            || (trimmed != "true" && trimmed != "false")
        {
            return Err(ref_error());
        }
        return Ok(trimmed == "true");
    }
    Ok(false)
}

/// `_check_tag_namespace`（desktop_backend.py:848-852）：`origin-tags` 远端不得
/// 真实存在（否则与跟踪 namespace 冲突）。
pub fn check_tag_namespace(runner: &GitRunner) -> Result<(), BackendError> {
    let result = runner.local(&["remote"], TIMEOUT_LOCAL, None)?;
    if result.code() != 0 || result.has_stderr() {
        return Err(ref_error());
    }
    for line in result.stdout().split('\n') {
        if line.to_lowercase() == "origin-tags" {
            return Err(ref_error());
        }
    }
    Ok(())
}

/// `_symbolic_target`（desktop_backend.py:854-861）。
pub fn symbolic_target(runner: &GitRunner, ref_name: &str) -> Result<Option<String>, BackendError> {
    let result = runner.local(
        &["symbolic-ref", "--quiet", "--no-recurse", ref_name],
        TIMEOUT_LOCAL,
        None,
    )?;
    if result.code() == 1 && result.stdout().is_empty() && !result.has_stderr() {
        return Ok(None);
    }
    let target = result
        .stdout()
        .strip_suffix('\n')
        .unwrap_or(result.stdout())
        .to_string();
    if result.code() != 0 || result.has_stderr() || !ref_name_valid(&target) {
        return Err(ref_error());
    }
    Ok(Some(target))
}

/// `_uses_reftable`（desktop_backend.py:863-869）。
pub fn uses_reftable(runner: &GitRunner) -> Result<bool, BackendError> {
    let storage = runner.local(
        &["config", "--get", "extensions.refstorage"],
        TIMEOUT_LOCAL,
        None,
    )?;
    let value = storage.stdout().trim();
    let valid = (storage.code() == 1 && value.is_empty())
        || (storage.code() == 0 && (value == "files" || value == "reftable"));
    if storage.has_stderr() || !valid {
        return Err(ref_error());
    }
    Ok(value == "reftable")
}

/// `_check_stage_path`（desktop_backend.py:871-892）。
///
/// 逐组件检查 staging namespace 路径：绝不跟随 symlink/junction；已存在组件
/// 必须是目录；`new=true` 时最后一个组件不得已存在。
pub fn check_stage_path(common_dir: &Path, namespace: &str, new: bool) -> Result<(), BackendError> {
    let canonical = common_dir.canonicalize().map_err(|_| ref_error())?;
    if canonical != common_dir {
        return Err(ref_error());
    }
    let parts: Vec<&str> = namespace.split('/').collect();
    let mut path = common_dir.to_path_buf();
    for (index, part) in parts.iter().enumerate() {
        path.push(part);
        let metadata = match std::fs::symlink_metadata(&path) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(_) => return Err(ref_error()),
        };
        if !metadata.is_dir() {
            return Err(ref_error());
        }
        if new && index == parts.len() - 1 {
            return Err(ref_error());
        }
        #[cfg(windows)]
        {
            use std::os::windows::fs::MetadataExt;
            const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
            if metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
                return Err(ref_error());
            }
        }
    }
    Ok(())
}

/// `_require_direct_destination`（desktop_backend.py:894-912）。
pub fn require_direct_destination(
    runner: &GitRunner,
    common_dir: &Path,
    ref_name: &str,
    reftable: bool,
) -> Result<(), BackendError> {
    if reftable {
        if symbolic_target(runner, ref_name)?.is_some() {
            return Err(ref_error());
        }
        return Ok(());
    }
    let mut path = common_dir.to_path_buf();
    for part in ref_name.split('/') {
        path.push(part);
    }
    let metadata = match std::fs::symlink_metadata(&path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(_) => return Err(ref_error()),
    };
    // 任何组件/文件是符号链接，或解析结果与字面路径不同 → 拒绝
    if metadata.file_type().is_symlink() {
        return Err(ref_error());
    }
    let canonical = path.canonicalize().map_err(|_| ref_error())?;
    if canonical != path {
        return Err(ref_error());
    }
    let metadata = std::fs::metadata(&path).map_err(|_| ref_error())?;
    if !metadata.is_file() {
        return Err(ref_error());
    }
    use std::io::Read;
    let mut file = std::fs::File::open(&path).map_err(|_| ref_error())?;
    let mut prefix = [0u8; 4];
    let mut read = 0usize;
    while read < 4 {
        match file.read(&mut prefix[read..]) {
            Ok(0) => break,
            Ok(n) => read += n,
            Err(_) => return Err(ref_error()),
        }
    }
    if read >= 4 && &prefix == b"ref:" {
        return Err(ref_error());
    }
    Ok(())
}

/// `_update_refs`（desktop_backend.py:914-943）：`git update-ref --stdin`
/// 原子事务（start / option no-deref / update|delete|verify / prepare / commit），
/// 以 `core.hooksPath=<临时空目录>` 隔离用户 hook。
pub fn update_refs(
    runner: &GitRunner,
    common_dir: &Path,
    old: &RefMap,
    new: &RefMap,
    hooks_path: &Path,
    verify: bool,
) -> Result<(), BackendError> {
    if old.is_empty() && new.is_empty() {
        return Ok(());
    }
    let mut ops: Vec<String> = vec!["start".to_string()];
    let reftable = uses_reftable(runner)?;
    let mut keys: BTreeSet<String> = BTreeSet::new();
    keys.extend(old.keys().cloned());
    keys.extend(new.keys().cloned());
    let zero_entry = RefEntry {
        oid: ZERO.to_string(),
        symref: String::new(),
    };
    for ref_name in keys {
        let prior = old.get(&ref_name).unwrap_or(&zero_entry);
        let wanted = new.get(&ref_name).unwrap_or(&zero_entry);
        if !prior.symref.is_empty() || !wanted.symref.is_empty() {
            if old.get(&ref_name) != new.get(&ref_name) {
                return Err(ref_error());
            }
            continue;
        }
        let op = if prior.oid != wanted.oid {
            require_direct_destination(runner, common_dir, &ref_name, reftable)?;
            if wanted.oid == ZERO {
                format!("delete {ref_name} {}", prior.oid)
            } else {
                format!("update {ref_name} {} {}", wanted.oid, prior.oid)
            }
        } else if verify {
            format!("verify {ref_name} {}", prior.oid)
        } else {
            continue;
        };
        // 旧版 Git 的 CAS 即使带 no-deref 也比较解析后的 OID；隔离符号目标。
        ops.push("option no-deref".to_string());
        ops.push(op);
    }
    if ops.len() == 1 {
        return Ok(());
    }
    ops.push("prepare".to_string());
    ops.push("commit".to_string());
    ops.push(String::new());
    let input = ops.join("\n");
    let hooks_config = format!("core.hooksPath={}", hooks_path.display());
    let result = runner.local(
        &["-c", &hooks_config, "update-ref", "--stdin"],
        TIMEOUT_UPDATE_REF,
        Some(&input),
    )?;
    if result.code() != 0 || result.has_stderr() {
        return Err(ref_error());
    }
    Ok(())
}

#[derive(Debug, Clone)]
pub struct SyncOptions {
    /// Git 仓库路径（用于 checkout 复核）。
    pub repository_path: PathBuf,
    /// 期望的 checkout 身份指纹（`checkout_identity` 的结果）。
    pub checkout: CheckoutIdentity,
    /// 同步 `refs/remotes/origin/*`。
    pub branches: bool,
    /// 同步 `refs/remotes/origin-tags/*`。
    pub tags: bool,
    /// `branches=false` 时用于校验 tracking refs 未被移动（Python
    /// `self._verified_heads`）。
    pub verified_heads: Option<RefMap>,
}

/// `_staged_sync` 的结果：前后状态 + tag 行 + tag 目标。
#[derive(Debug, Clone)]
pub struct SyncResult {
    pub before: (RefMap, RefMap),
    pub after: (RefMap, RefMap),
    pub tag_rows: Vec<TagRow>,
    pub tag_targets: BTreeMap<String, String>,
}

fn check_checkout(
    runner: &GitRunner,
    repository_path: &Path,
    expected: &CheckoutIdentity,
) -> Result<(), BackendError> {
    let current = checkout_identity(runner, repository_path)?;
    if current != *expected {
        return Err(repository_changed_error());
    }
    Ok(())
}

fn check_owned_stage(
    runner: &GitRunner,
    common_dir: &Path,
    nonce: &str,
    mappings: &[(&str, &str, bool)],
    reftable: bool,
) -> Result<(), BackendError> {
    if uses_reftable(runner)? != reftable {
        return Err(ref_error());
    }
    if !reftable {
        for (group, _, _) in mappings {
            check_stage_path(common_dir, &format!("{nonce}/{group}"), false)?;
        }
    }
    Ok(())
}

/// 手写临时目录（lib.rs 偏离 6）：显式 [`finish`](TempHooksDir::finish) 传播
/// 清理错误，Drop 兜底尽力删除。
struct TempHooksDir {
    path: Option<PathBuf>,
}

impl TempHooksDir {
    fn create() -> Result<Self, BackendError> {
        let nonce = random_nonce();
        let path = std::env::temp_dir().join(format!(
            "aitools-hooks-{}-{nonce}",
            std::process::id()
        ));
        std::fs::create_dir(&path).map_err(|_| ref_error())?;
        Ok(Self { path: Some(path) })
    }

    fn path(&self) -> &Path {
        self.path.as_deref().unwrap_or_else(|| Path::new(""))
    }

    fn finish(mut self) -> std::io::Result<()> {
        if let Some(path) = self.path.take() {
            std::fs::remove_dir_all(path)?;
        }
        Ok(())
    }
}

impl Drop for TempHooksDir {
    fn drop(&mut self) {
        if let Some(path) = self.path.take() {
            let _ = std::fs::remove_dir_all(path);
        }
    }
}

static NONCE_COUNTER: AtomicU64 = AtomicU64::new(0);

/// 进程内唯一 nonce（lib.rs 偏离 7：`RandomState` 哈希，非加密随机；碰撞只会
/// 导致同步中止，fail-safe）。
fn random_nonce() -> String {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(0);
    let counter = NONCE_COUNTER.fetch_add(1, Ordering::Relaxed);
    let pid = std::process::id() as u64;
    let state = std::collections::hash_map::RandomState::new();
    
    
    let first = state.hash_one((pid, nanos, counter, 0x9e37_79b9_7f4a_7c15u64));
    
    
    let second = state.hash_one((counter, nanos, pid, first));
    format!("{first:016x}{second:016x}")
}

fn shapes(rows: &RefMap) -> BTreeMap<String, (Option<String>, String)> {
    rows.iter()
        .map(|(ref_name, entry)| {
            (
                ref_name.clone(),
                (
                    if entry.symref.is_empty() {
                        Some(entry.oid.clone())
                    } else {
                        None
                    },
                    entry.symref.clone(),
                ),
            )
        })
        .collect()
}

/// 读取 `ls-remote --heads origin` 并校验为 `name -> SHA`。
fn ls_remote_heads(
    runner: &GitRunner,
    credential: Option<&ManualCredential<'_>>,
) -> Result<BTreeMap<String, String>, BackendError> {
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
    crate::remote::read_origin_heads(&lines)
}

/// `_staged_sync`（desktop_backend.py:945-1065）。
///
/// 将 `origin` 的 heads/tags fetch 到 `refs/aitools/sync/<nonce>/...` 私有
/// staging namespace，校验 staging 产物与现有 tracking refs 未变化后，通过
/// 单个 `update-ref --stdin` 原子事务 promote；随后无论成败清理 staging
/// namespace（会话丢失时除外）。
pub fn staged_sync(
    runner: &GitRunner,
    options: &SyncOptions,
    credential: Option<&ManualCredential<'_>>,
) -> Result<SyncResult, BackendError> {
    let repository_path = options.repository_path.as_path();
    let expected_checkout = &options.checkout;
    check_checkout(runner, repository_path, expected_checkout)?;
    let before_vec = refs(runner, &[HEADS, TAGS])?;
    let before = (before_vec[0].clone(), before_vec[1].clone());
    if !options.branches && options.verified_heads.as_ref() != Some(&before.0) {
        return Err(ref_error());
    }
    if options.tags {
        check_tag_namespace(runner)?;
        if before.1.values().any(|entry| !entry.symref.is_empty()) {
            return Err(ref_error());
        }
    }
    let branch_plan: Option<CaseInsensitiveBranchPlan> = if options.branches
        && branch_names_case_insensitive(runner)?
    {
        let local_heads = direct(&before.0, HEADS);
        let remote_heads = ls_remote_heads(runner, credential)?;
        check_checkout(runner, repository_path, expected_checkout)?;
        Some(plan_case_insensitive_branches(
            &local_heads,
            &remote_heads,
        )?)
    } else {
        None
    };
    let prune = if options.branches {
        branch_prune(runner)?
    } else {
        false
    };
    let mut mappings: Vec<(&str, &str, bool)> = Vec::new();
    if options.branches {
        mappings.push(("heads", HEADS, prune));
    }
    if options.tags {
        mappings.push(("tags", TAGS, true));
    }
    let reftable = uses_reftable(runner)?;
    let nonce = format!("refs/aitools/sync/{}", random_nonce());
    let common = PathBuf::from(&expected_checkout.resolved.2);
    if !reftable {
        check_stage_path(&common, &nonce, true)?;
    }
    let stage_refs = refs(runner, &[nonce.as_str()])?;
    if !stage_refs[0].is_empty() {
        return Err(ref_error());
    }
    let hooks = TempHooksDir::create()?;
    let fetch_started = Cell::new(false);
    let finished = Cell::new(false);

    type SyncOutcome = (RefMap, RefMap, Vec<TagRow>, BTreeMap<String, String>);
    let inner_result: Result<SyncOutcome, BackendError> = (|| {
            check_checkout(runner, repository_path, expected_checkout)?;
            if uses_reftable(runner)? != reftable {
                return Err(ref_error());
            }
            if !reftable {
                check_stage_path(&common, &nonce, true)?;
            }
            let hooks_config = format!("core.hooksPath={}", hooks.path().display());
            let mut args_owned: Vec<String> = vec![
                "-c".into(),
                hooks_config,
                "-c".into(),
                "gc.auto=0".into(),
                "-c".into(),
                "maintenance.auto=false".into(),
                "-c".into(),
                "fetch.writeCommitGraph=false".into(),
                "-c".into(),
                "fetch.pruneTags=false".into(),
                "-c".into(),
                "remote.origin.pruneTags=false".into(),
                "-c".into(),
                "remote.origin.followRemoteHEAD=never".into(),
                "fetch".into(),
                "--atomic".into(),
                "--no-auto-gc".into(),
                "--no-prune".into(),
                "--no-tags".into(),
                "--no-recurse-submodules".into(),
                "--refmap=".into(),
                "origin".into(),
            ];
            let mut has_refspec = false;
            for (group, dst, _) in &mappings {
                if *dst == HEADS {
                    if let Some(plan) = &branch_plan {
                        for (remote_name, canonical) in &plan.remote_fetch {
                            args_owned.push(format!(
                                "+refs/heads/{remote_name}:{nonce}/heads/{canonical}"
                            ));
                            has_refspec = true;
                        }
                    } else {
                        args_owned.push(format!("+refs/{group}/*:{nonce}/{group}/*"));
                        has_refspec = true;
                    }
                } else {
                    args_owned.push(format!("+refs/{group}/*:{nonce}/{group}/*"));
                    has_refspec = true;
                }
            }
            let args_refs: Vec<&str> = args_owned.iter().map(String::as_str).collect();
            if has_refspec {
                fetch_started.set(true);
                fetch_output(runner, &args_refs, TIMEOUT_FETCH, credential)?;
            }
            check_checkout(runner, repository_path, expected_checkout)?;
            check_owned_stage(runner, &common, &nonce, &mappings, reftable)?;
            let staged_vec = refs(runner, &[nonce.as_str()])?;
            let staged = staged_vec[0].clone();
            let mut expected: (RefMap, RefMap) = (before.0.clone(), before.1.clone());
            for (ref_name, entry) in &staged {
                if !entry.symref.is_empty()
                    || !mappings
                        .iter()
                        .any(|(group, _, _)| ref_name.starts_with(&format!("{nonce}/{group}/")))
                {
                    return Err(ref_error());
                }
            }
            for (group, dst, clean) in &mappings {
                let dst_index = if *dst == HEADS { 0 } else { 1 };
                let rows = if dst_index == 0 {
                    expected.0.clone()
                } else {
                    expected.1.clone()
                };
                let rows = if dst_index == 0 {
                    if let Some(plan) = &branch_plan {
                        let prefix = format!("{HEADS}/");
                        rows.into_iter()
                            .filter(|(ref_name, entry)| {
                                if !entry.symref.is_empty() {
                                    return true;
                                }
                                let Some(rest) = ref_name.strip_prefix(&prefix) else {
                                    return true;
                                };
                                let Some(canonical) = plan.local_aliases.get(rest) else {
                                    return true;
                                };
                                rest == canonical
                            })
                            .collect()
                    } else {
                        rows
                    }
                } else {
                    rows
                };
                let src = format!("{nonce}/{group}/");
                let mut incoming: RefMap = RefMap::new();
                for (ref_name, pair) in &staged {
                    if let Some(rest) = ref_name.strip_prefix(&src) {
                        incoming.insert(format!("{dst}/{rest}"), pair.clone());
                    }
                }
                let head_ref = format!("{HEADS}/HEAD");
                for ref_name in incoming.keys() {
                    if !ref_name_valid(ref_name)
                        || *ref_name == head_ref
                        || rows
                            .get(ref_name)
                            .is_some_and(|entry| !entry.symref.is_empty())
                    {
                        return Err(ref_error());
                    }
                }
                let mut new_rows = if *clean {
                    rows.into_iter()
                        .filter(|(ref_name, pair)| {
                            !pair.symref.is_empty()
                                || *ref_name == head_ref
                                || incoming.contains_key(ref_name)
                        })
                        .collect()
                } else {
                    rows
                };
                for (ref_name, pair) in incoming {
                    new_rows.insert(ref_name, pair);
                }
                if dst_index == 0 {
                    expected.0 = new_rows;
                } else {
                    expected.1 = new_rows;
                }
            }
            check_checkout(runner, repository_path, expected_checkout)?;
            if options.tags {
                check_tag_namespace(runner)?;
            }
            check_owned_stage(runner, &common, &nonce, &mappings, reftable)?;
            let current_vec = refs(runner, &[HEADS, TAGS])?;
            if current_vec[0] != before.0
                || current_vec[1] != before.1
                || refs(runner, &[nonce.as_str()])?[0] != staged
            {
                return Err(ref_error());
            }
            let active_has = |ns: &str| mappings.iter().any(|(_, dst, _)| *dst == ns);
            let mut old: RefMap = RefMap::new();
            if active_has(HEADS) {
                old.extend(before.0.clone());
            }
            if active_has(TAGS) {
                old.extend(before.1.clone());
            }
            let mut new: RefMap = RefMap::new();
            for (_, dst, _) in &mappings {
                if *dst == HEADS {
                    new.extend(expected.0.clone());
                } else {
                    new.extend(expected.1.clone());
                }
            }
            update_refs(runner, &common, &old, &new, hooks.path(), true)?;
            let after_vec = refs(runner, &[HEADS, TAGS])?;
            let after = (after_vec[0].clone(), after_vec[1].clone());
            for (actual_rows, desired_rows) in [
                (&after.0, &expected.0),
                (&after.1, &expected.1),
            ] {
                let mut actual = shapes(actual_rows);
                let desired = shapes(desired_rows);
                for (ref_name, (_, symref)) in &desired {
                    if !symref.is_empty() && !actual.contains_key(ref_name) {
                        let target = symbolic_target(runner, ref_name)?;
                        if target.as_deref() != Some(symref.as_str()) {
                            return Err(ref_error());
                        }
                        actual.insert(ref_name.clone(), (None, symref.clone()));
                    }
                }
                if actual != desired {
                    return Err(ref_error());
                }
            }
            let (rows, targets) = if options.tags {
                let (rows, targets, complete) = tag_rows(runner, &after.1);
                if !complete {
                    return Err(ref_error());
                }
                (rows, targets)
            } else {
                (Vec::new(), BTreeMap::new())
            };
            let confirm_vec = refs(runner, &[HEADS, TAGS])?;
            if confirm_vec[0] != after.0 || confirm_vec[1] != after.1 {
                return Err(ref_error());
            }
            check_checkout(runner, repository_path, expected_checkout)?;
            finished.set(true);
            Ok((after.0, after.1, rows, targets))
        })();

    let terminal_failure = inner_result
        .as_ref()
        .err()
        .is_some_and(session_lost);
    if fetch_started.get() && !terminal_failure {
        let cleanup: Result<(), BackendError> = (|| {
            check_checkout(runner, repository_path, expected_checkout)?;
            check_owned_stage(runner, &common, &nonce, &mappings, reftable)?;
            let remaining_vec = refs(runner, &[nonce.as_str()])?;
            let remaining = &remaining_vec[0];
            for (ref_name, entry) in remaining {
                if !entry.symref.is_empty()
                    || !mappings
                        .iter()
                        .any(|(group, _, _)| ref_name.starts_with(&format!("{nonce}/{group}/")))
                {
                    return Err(ref_error());
                }
            }
            let empty = RefMap::new();
            update_refs(runner, &common, remaining, &empty, hooks.path(), false)?;
            Ok(())
        })();
        if let Err(cleanup_error) = cleanup {
            if finished.get() || session_lost(&cleanup_error) {
                let _ = hooks.finish();
                return Err(cleanup_error);
            }
        }
    }
    if hooks.finish().is_err() {
        return Err(ref_error());
    }
    let (after_heads, after_tags, tag_rows, tag_targets) = inner_result?;
    Ok(SyncResult {
        before,
        after: (after_heads, after_tags),
        tag_rows,
        tag_targets,
    })
}

/// 计算 `_direct` 便捷包装（供测试与 backend 复用）。
pub fn direct_names(map: &RefMap, namespace: &str) -> BTreeMap<String, String> {
    direct(map, namespace)
}

/// 格式化用于诊断的 tag 数量（不泄漏路径/URL；供测试）。
pub fn nonce_is_well_formed(nonce: &str) -> bool {
    nonce
        .strip_prefix("refs/aitools/sync/")
        .is_some_and(|tail| {
            tail.len() == 32 && tail.bytes().all(|b| b.is_ascii_hexdigit())
        })
}

/// 供 `remote`/测试使用的最小辅助：验证字符串 SHA（重新导出避免重复）。
pub fn valid_sha(value: &str) -> bool {
    is_sha(value)
}

/// 供 diagnostics 使用：`workflow_tags_unavailable` 构造器别名。
pub fn tags_unavailable_error() -> BackendError {
    workflow_tags_unavailable_error()
}

/// 供 `tags`/测试使用：TAGS 常量别名。
pub const TAG_NAMESPACE: &str = TAGS;

/// 供调用方检查 ref map 是否全部为直接 ref（无 symref）。
pub fn has_only_direct(rows: &RefMap) -> bool {
    rows.values().all(|entry| entry.symref.is_empty())
}
