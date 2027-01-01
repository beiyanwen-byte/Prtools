//! 本地上下文与证据（desktop_backend.py:1151-1254、1424-1495）：
//! `_commit_log` / `_object_evidence` / `_local_context` / `_verify_graph` /
//! `_lookup_associations` / `_remember_associations` / `_check_association_context`。

use std::collections::BTreeSet;
use std::path::Path;
use std::time::Duration;

use prtools_common::stage_timing::StageTimer;
use prtools_gitops::refs::{direct, parse_refs, REF_FORMAT, HEADS};
use prtools_proto::{BackendError, ErrorCode};
use serde_json::{json, Value};

use crate::{
    DesktopBackend, EvidenceEntry, EvidencePayload, FileStat, LocalContext, ObjectEvidence,
    Require, ShallowEntry,
};

/// `_commit_log` 的超时（desktop_backend.py:1155）。
const COMMIT_LOG_TIMEOUT: Duration = Duration::from_secs(20);

impl DesktopBackend {
    /// `_commit_log`（desktop_backend.py:1151-1176）。
    ///
    /// 返回（按纪元降序的稳定排序、最多 100 条, 是否截断）。
    pub(crate) fn commit_log(
        &self,
        reference: &str,
        exclude_ref: Option<&str>,
    ) -> Result<(Vec<Value>, bool), BackendError> {
        let timer = StageTimer::start("repo.commit_log");
        let result = self.commit_log_inner(reference, exclude_ref);
        let count = result.as_ref().ok().map(|(rows, _)| rows.len() as u64);
        timer.finish_result(&result, |_| "failed", count, None);
        result
    }

    fn commit_log_inner(
        &self,
        reference: &str,
        exclude_ref: Option<&str>,
    ) -> Result<(Vec<Value>, bool), BackendError> {
        let invalid_list = || {
            BackendError::with_message(
                ErrorCode::CommitLogInvalid,
                "Git returned an invalid source commit list.",
            )
        };
        let mut args: Vec<String> = vec![
            "log".to_string(),
            "--no-color".to_string(),
            "--no-show-signature".to_string(),
            "-z".to_string(),
            "--max-count=101".to_string(),
            "--format=%H%x00%aI%x00%an%x00%s".to_string(),
            reference.to_string(),
        ];
        if let Some(exclude) = exclude_ref {
            args.push("--not".to_string());
            args.push(exclude.to_string());
        }
        let arg_refs: Vec<&str> = args.iter().map(String::as_str).collect();
        let output = self.repo_runner().output(&arg_refs, COMMIT_LOG_TIMEOUT)?;
        let mut fields: Vec<&str> = output.split('\0').collect();
        if fields.last() == Some(&"") {
            fields.pop();
        }
        if !fields.len().is_multiple_of(4) {
            return Err(invalid_list());
        }
        let mut commits: Vec<(Value, i64)> = Vec::new();
        for chunk in fields.chunks(4) {
            let (sha, authored_at, author, subject) = (chunk[0], chunk[1], chunk[2], chunk[3]);
            if !is_hex40(sha) {
                return Err(invalid_list());
            }
            let epoch = crate::support::iso8601_to_epoch(authored_at).ok_or_else(|| {
                BackendError::with_message(
                    ErrorCode::CommitLogInvalid,
                    "Git returned an invalid author date.",
                )
            })?;
            commits.push((
                json!({
                    "sha": sha,
                    "authored_at": authored_at,
                    "author": prtools_common::redact(author, 200),
                    "subject": prtools_common::redact(subject, 500),
                }),
                epoch,
            ));
        }
        // Python `sort(key=-epoch)`：稳定降序。
        commits.sort_by_key(|item| std::cmp::Reverse(item.1));
        let truncated = commits.len() > 100;
        let rows: Vec<Value> = commits.into_iter().take(100).map(|(value, _)| value).collect();
        Ok((rows, truncated))
    }

    /// `_object_evidence`（desktop_backend.py:1208-1240）。
    pub(crate) fn object_evidence(&self) -> ObjectEvidence {
        let timer = StageTimer::start("fs.object_evidence");
        let evidence = self.object_evidence_inner();
        let count = evidence
            .payload
            .as_ref()
            .map(|(entries, shallow)| (entries.len() + shallow.len()) as u64);
        timer.finish(
            if evidence.payload.is_some() { "ok" } else { "unsupported" },
            count,
            None,
        );
        evidence
    }

    fn object_evidence_inner(&self) -> ObjectEvidence {
        let unsupported = || ObjectEvidence {
            payload: None,
            shallow: false,
        };
        let Some(checkout) = &self.checkout else {
            return unsupported();
        };
        let objects = Path::new(&checkout.resolved.3);
        let common = Path::new(&checkout.resolved.2);
        let gitdir = Path::new(&checkout.resolved.1);
        let built = (|| -> Result<ObjectEvidence, ()> {
            let mut evidence = vec![EvidenceEntry {
                name: None,
                stat: file_stat(objects)?,
            }];
            for name in sorted_names(objects)? {
                if is_hex2(&name) {
                    let stat = file_stat(&objects.join(&name))?;
                    evidence.push(EvidenceEntry {
                        name: Some(name),
                        stat,
                    });
                }
            }
            let packs = objects.join("pack");
            if packs.exists() {
                evidence.push(EvidenceEntry {
                    name: None,
                    stat: file_stat(&packs)?,
                });
                for name in sorted_names(&packs)? {
                    if matches!(
                        path_suffix(&name),
                        ".pack" | ".idx" | ".promisor"
                    ) {
                        evidence.push(EvidenceEntry {
                            name: Some(name.clone()),
                            stat: file_stat(&packs.join(&name))?,
                        });
                    }
                    if evidence.len() > 10_000 {
                        return Err(());
                    }
                }
            }
            let mut shallow = Vec::new();
            let mut shallow_paths = vec![common.join("shallow"), gitdir.join("shallow")];
            shallow_paths.sort();
            shallow_paths.dedup();
            for path in &shallow_paths {
                if path.exists() {
                    let mut contents = Vec::new();
                    use std::io::Read;
                    std::fs::File::open(path)
                        .and_then(|stream| stream.take(1_000_001).read_to_end(&mut contents))
                        .map_err(|_| ())?;
                    if contents.len() > 1_000_000 {
                        return Err(());
                    }
                    shallow.push(ShallowEntry {
                        stat: file_stat(path)?,
                        contents,
                    });
                }
            }
            let mut unsupported_paths = lexists(&objects.join("info").join("alternates"))
                || lexists(&objects.join("info").join("http-alternates"))
                || lexists(&common.join("info").join("grafts"));
            let replacement = self
                .repo_runner()
                .local(
                    &["for-each-ref", "--count=1", "--format=%(refname)", "refs/replace"],
                    prtools_gitops::git::TIMEOUT_LOCAL,
                    None,
                )
                .map_err(|_| ())?;
            if replacement.code() != 0 || replacement.has_stderr() {
                return Err(());
            }
            unsupported_paths = unsupported_paths || !replacement.stdout().is_empty();
            if unsupported_paths {
                return Ok(unsupported());
            }
            let shallow_flag = !shallow.is_empty();
            Ok(ObjectEvidence {
                payload: Some((evidence, shallow)),
                shallow: shallow_flag,
            })
        })();
        built.unwrap_or_else(|_| unsupported())
    }

    /// `_local_context`（desktop_backend.py:1242-1254）。
    pub(crate) fn local_context(
        &mut self,
        refs: &(prtools_gitops::refs::RefMap, prtools_gitops::refs::RefMap),
    ) -> Result<(Option<EvidencePayload>, bool), BackendError> {
        let timer = StageTimer::start("repo.local_context");
        let result = self.local_context_inner(refs);
        timer.finish_result(&result, |_| "failed", None, None);
        result
    }

    fn local_context_inner(
        &mut self,
        refs: &(prtools_gitops::refs::RefMap, prtools_gitops::refs::RefMap),
    ) -> Result<(Option<EvidencePayload>, bool), BackendError> {
        let evidence = self.object_evidence();
        let context = LocalContext {
            refs: refs.clone(),
            evidence: evidence.payload.clone(),
            shallow: evidence.shallow,
        };
        if self.context.as_ref() != Some(&context) {
            self.invalidate_context();
            self.context = Some(context);
            self.snapshot = Some(crate::support::snapshot_nonce());
            self.context_heads = direct(&refs.0, HEADS);
            let mut names: Vec<String> = self.context_heads.keys().cloned().collect();
            names.sort_by(|a, b| {
                a.to_lowercase()
                    .cmp(&b.to_lowercase())
                    .then_with(|| a.cmp(b))
            });
            self.context_names = names.clone();
            self.branch_indexes = names
                .iter()
                .enumerate()
                .map(|(index, name)| (name.clone(), index))
                .collect();
            for name in &names {
                let sha = self.context_heads[name].clone();
                self.exact_branches.entry(sha).or_default().push(name.clone());
            }
        }
        Ok((evidence.payload, evidence.shallow))
    }

    /// `_verify_graph`（desktop_backend.py:1424-1442）。
    pub(crate) fn verify_graph(&mut self, retry: bool) -> Result<bool, BackendError> {
        let timer = StageTimer::start("repo.verify_graph");
        let result = self.verify_graph_inner(retry);
        let outcome = match &result {
            Ok(true) => "ok",
            Ok(false) => "unverified",
            Err(_) => "failed",
        };
        timer.finish(outcome, None, None);
        result
    }

    fn verify_graph_inner(&mut self, retry: bool) -> Result<bool, BackendError> {
        if self.graph_verified == Some(true)
            || (self.graph_verified == Some(false) && !(retry && self.graph_retryable))
        {
            return Ok(self.graph_verified.unwrap_or(false));
        }
        self.graph_verified = Some(false);
        self.graph_retryable = false;
        let mut tips: Vec<String> = self.context_heads.values().cloned().collect();
        tips.sort();
        tips.dedup();
        if tips.len() > 100_000 {
            return Ok(false);
        }
        let limit: i64 = 250_001;
        self.graph_retryable = true;
        let input = format!("{}\n", tips.join("\n"));
        let count_arg = format!("--max-count={limit}");
        let result = self.repo_runner().local(
            &["rev-list", "--missing=error", "--count", &count_arg, "--stdin"],
            COMMIT_LOG_TIMEOUT,
            Some(&input),
        )?;
        let text = result.stdout().trim();
        if result.code() == 0
            && !result.has_stderr()
            && text.is_ascii()
            && !text.is_empty()
            && text.len() <= 9
            && text.bytes().all(|b| b.is_ascii_digit())
        {
            self.graph_retryable = false;
            if let Ok(count) = text.parse::<i64>() {
                self.graph_verified = Some(count < limit);
            }
        }
        Ok(self.graph_verified.unwrap_or(false))
    }

    /// `_lookup_associations`（desktop_backend.py:1444-1468）。
    ///
    /// 返回 `(status, related, observed)`；内部命令失败按 Python 的
    /// `except DesktopBackendError: pass` 吞掉（失败不证明否定结论）。
    pub(crate) fn lookup_associations(
        &mut self,
        sha: &str,
        refs: &(prtools_gitops::refs::RefMap, prtools_gitops::refs::RefMap),
        evidence: &Option<EvidencePayload>,
        shallow: bool,
    ) -> (String, Vec<String>, bool) {
        let timer = StageTimer::start("repo.lookup_associations");
        let result = self.lookup_associations_inner(sha, refs, evidence, shallow);
        timer.finish(
            match result.2 {
                true => "ok",
                false => "unavailable",
            },
            Some(result.1.len() as u64),
            None,
        );
        result
    }

    fn lookup_associations_inner(
        &mut self,
        sha: &str,
        refs: &(prtools_gitops::refs::RefMap, prtools_gitops::refs::RefMap),
        evidence: &Option<EvidencePayload>,
        shallow: bool,
    ) -> (String, Vec<String>, bool) {
        let heads = self.context_heads.clone();
        let exact = self.exact_branches.get(sha).cloned().unwrap_or_default();
        let mut related: Vec<String> = Vec::new();
        let mut status = if exact.is_empty() {
            "unavailable".to_string()
        } else {
            "partial".to_string()
        };
        let mut observed = false;
        if evidence.is_none() {
            return (status, related, observed);
        }
        let runner = self.repo_runner();
        if !prtools_gitops::tags::local_object_reads_safe(&runner) {
            return (status, related, observed);
        }
        let types = match prtools_gitops::tags::object_types(&runner, &[sha.to_string()]) {
            Ok(types) => types,
            Err(_) => return (status, related, observed),
        };
        let is_commit = types
            .get(sha)
            .is_some_and(|(oid, kind)| oid == sha && kind == "commit");
        if !is_commit {
            return (status, related, observed);
        }
        let contains_arg = format!("--contains={sha}");
        let result = match runner.local(
            &["for-each-ref", &contains_arg, REF_FORMAT, HEADS],
            COMMIT_LOG_TIMEOUT,
            None,
        ) {
            Ok(result) => result,
            Err(_) => return (status, related, observed),
        };
        let groups = match parse_refs(result.stdout(), result.code(), result.has_stderr(), &[HEADS])
        {
            Ok(groups) => groups,
            Err(_) => return (status, related, observed),
        };
        let contained = &groups[0];
        for (name, entry) in contained {
            if refs.0.get(name) != Some(entry) {
                return (status, related, observed);
            }
        }
        let found = direct(contained, HEADS);
        if exact.iter().any(|name| !found.contains_key(name)) {
            return (status, related, observed);
        }
        let mut names: Vec<String> = found
            .iter()
            .filter(|(_, oid)| oid.as_str() != sha)
            .map(|(name, _)| name.clone())
            .collect();
        names.sort_by_key(|a| a.to_lowercase());
        related = names;
        status = "partial".to_string();
        observed = true;
        let found_keys: BTreeSet<&String> = found.keys().collect();
        let heads_keys: BTreeSet<&String> = heads.keys().collect();
        let complete = found_keys == heads_keys
            || (!shallow && self.verify_graph(false).unwrap_or(false));
        if complete {
            status = "complete".to_string();
        }
        (status, related, observed)
    }

    /// `_remember_associations`（desktop_backend.py:1470-1484）。
    pub(crate) fn remember_associations(&mut self, sha: &str, status: &str, related: &[String]) -> bool {
        let byte_count = if related.is_empty() {
            0
        } else {
            self.branch_indexes.len().div_ceil(8)
        };
        let cost = byte_count + 256;
        if self.history.len() >= crate::HISTORY_MAX_TARGETS
            || self.history_bytes + cost > crate::HISTORY_MAX_BYTES
        {
            return false;
        }
        let mut mask = vec![0u8; byte_count];
        for name in related {
            // 名字缺失时跳过（防御性；单线程下 refs 不会在上下文建立后移动，
            // Python 此处为 KeyError → internal_error，见 crate 文档）。
            if let Some(&index) = self.branch_indexes.get(name) {
                mask[index >> 3] |= 1 << (index & 7);
            }
        }
        self.history
            .insert(sha.to_string(), (status.to_string(), mask));
        self.history_bytes += cost;
        true
    }

    /// `_check_association_context`（desktop_backend.py:1486-1495）。
    pub(crate) fn check_association_context(
        &mut self,
        refs: &(prtools_gitops::refs::RefMap, prtools_gitops::refs::RefMap),
        evidence: &Option<EvidencePayload>,
        shallow: bool,
        changed: BackendError,
    ) -> Result<(), BackendError> {
        let current = match self.observe(Require::Both) {
            Ok(current) => current,
            Err(error) => {
                if error.code == ErrorCode::GitRefsUnavailable {
                    return Err(changed);
                }
                return Err(error);
            }
        };
        let expected = ObjectEvidence {
            payload: evidence.clone(),
            shallow,
        };
        // `current` 是 observe 的 (Option, Option)；refs 是调用方持有的
        // (RefMap, RefMap)（require=Both 成功时两者必为 Some）。
        let refs_match =
            current.0.as_ref() == Some(&refs.0) && current.1.as_ref() == Some(&refs.1);
        if !refs_match || self.object_evidence() != expected {
            self.invalidate_context();
            return Err(changed);
        }
        Ok(())
    }
}

/// `[0-9a-f]{40}`（大小写均可；desktop_backend.py:1163）。
fn is_hex40(value: &str) -> bool {
    value.len() == 40 && value.bytes().all(|b| b.is_ascii_hexdigit())
}

/// `[0-9a-f]{2}`（小写；desktop_backend.py:1216）。
fn is_hex2(name: &str) -> bool {
    name.len() == 2 && name.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// 目录项名字排序（Python `sorted(...)` 对字符串按码点）。
fn sorted_names(directory: &Path) -> Result<Vec<String>, ()> {
    let entries = std::fs::read_dir(directory).map_err(|_| ())?;
    let mut names: Vec<String> = entries
        .filter_map(|entry| entry.ok())
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    Ok(names)
}

/// Python `Path.suffix`（隐藏文件无前缀点 → 空）。
fn path_suffix(name: &str) -> &str {
    match name.rfind('.') {
        Some(index) if index > 0 => &name[index..],
        _ => "",
    }
}

/// `os.path.lexists`（不跟随符号链接）。
fn lexists(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_ok()
}

/// `_file_evidence`（desktop_backend.py:1204-1206）。
///
/// 本 Rust 版本的 `MetadataExt::mtime()/ctime()` 返回 `i64` 秒、`*_nsec()`
/// 返回纳秒偏移；`st_*_ns = 秒 * 1e9 + 纳秒`（与 Python 逐字段一致）。
fn file_stat(path: &Path) -> Result<FileStat, ()> {
    let metadata = std::fs::metadata(path).map_err(|_| ())?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let mtime_ns = (metadata.mtime().saturating_mul(1_000_000_000)
            + metadata.mtime_nsec() as i64) as u64;
        let ctime_ns = (metadata.ctime().saturating_mul(1_000_000_000)
            + metadata.ctime_nsec() as i64) as u64;
        Ok((
            metadata.dev(),
            metadata.ino(),
            metadata.size(),
            mtime_ns,
            ctime_ns,
        ))
    }
    #[cfg(not(unix))]
    {
        // 受控差异 7：Windows 无 std 的 ino/ctime API（与 gitops 偏离 4 同源）。
        let mtime_ns = metadata
            .modified()
            .ok()
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|d| d.as_nanos() as u64)
            .unwrap_or(0);
        Ok((0, 0, metadata.len(), mtime_ns, 0))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hex_checks() {
        assert!(is_hex40(&"a".repeat(40)));
        assert!(is_hex40(&"A1".repeat(20)));
        assert!(!is_hex40(&"a".repeat(39)));
        assert!(!is_hex40(&"g".repeat(40)));
        assert!(is_hex2("ab"));
        assert!(is_hex2("0f"));
        assert!(!is_hex2("AB"));
        assert!(!is_hex2("a"));
    }

    #[test]
    fn path_suffix_matches_python() {
        assert_eq!(path_suffix("x.pack"), ".pack");
        assert_eq!(path_suffix(".pack"), "");
        assert_eq!(path_suffix("plain"), "");
        assert_eq!(path_suffix("a.idx"), ".idx");
    }
}
