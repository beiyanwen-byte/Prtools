//! Fetch 编排（desktop_backend.py:1066-1149）：`_publish_tags` /
//! `fetch_remote` / `fetch_remote_tags`。
//!
//! staged sync 的 git 机制在 [`prtools_gitops::fetch::staged_sync`]；本模块只做
//! 会话编排（freeze 标志、缓存失效、活动记录、错误映射）。

use std::collections::{BTreeMap, BTreeSet};

use prtools_common::stage_timing::StageTimer;
use prtools_gitops::refs::{direct, HEADS, TAGS};
use prtools_proto::{BackendError, ErrorCode, MAX_RESPONSE_CHARS};
use serde_json::{json, Value};

use crate::support;
use crate::{session_lost, DesktopBackend};

/// 大小写冲突的固定双语文案（大小写不敏感文件系统阻止同步时使用）。
pub(crate) const CASE_CONFLICT_MESSAGE: &str = "当前系统分支名不区分大小写（例如 Windows）：本地缓存中存在仅大小写不同且指向不同提交的分支，无法安全同步。请先重命名或删除其中一个分支；创建 Tag 可单独核对 GitHub 分支。 / Branch names are case-insensitive on this system (for example Windows): cached branches differing only by case point to different commits, so sync is blocked. Rename or remove one branch; create tag can verify a branch online.";
/// 同步失败的固定文案（desktop_backend.py:1094-1096）。
const SYNC_FAILED_MESSAGE: &str =
    "Git could not safely synchronize origin refs. Check origin access and ref conflicts, then retry.";
/// Tag 同步失败的固定文案（desktop_backend.py:1147-1148）。
const TAG_SYNC_FAILED_MESSAGE: &str =
    "Could not safely synchronize origin tags. Check origin access and ref conflicts, then retry.";

impl DesktopBackend {
    /// `_publish_tags`（desktop_backend.py:1066-1074）。
    pub(crate) fn publish_tags(
        &mut self,
        targets: &BTreeMap<String, String>,
        previous_truth: Option<&BTreeMap<String, String>>,
    ) {
        if let Some(previous) = previous_truth {
            if previous != targets {
                self.invalidate_workflow();
            }
        }
        if let Some(state) = &self.workflow_state {
            if &state.tags != targets {
                self.invalidate_workflow();
            }
        }
        self.tags_fresh = true;
        self.synced_tag_targets = Some(targets.clone());
        self.tag_truth = Some(targets.clone());
        self.remote_tag_names = Some(targets.keys().cloned().collect());
        self.freeze_tags = false;
    }

    /// `fetch_remote`（desktop_backend.py:1076-1126）。
    ///
    /// `include_tags` 的 `type() is bool` 运行期检查由强类型签名替代
    /// （受控差异 9；worker 端 `_bool_field` 仍做严格 bool 校验）。
    pub fn fetch_remote(&mut self, include_tags: bool) -> Result<Value, BackendError> {
        self.check_checkout()?;
        self.record(
            "fetch",
            "started",
            if include_tags {
                "Fetching origin branches and tags."
            } else {
                "Fetching origin branches."
            },
        );
        self.invalidate_branches();
        self.invalidate_tags();
        self.invalidate_context();
        let sync = self.staged_sync(true, include_tags);
        let sync = match sync {
            Ok(sync) => sync,
            Err(error) => {
                if session_lost(&error) {
                    return Err(error);
                }
                self.freeze_branches = true;
                if include_tags {
                    self.freeze_tags = true;
                }
                if error.code == ErrorCode::GitRefCaseConflict {
                    self.record("fetch", "error", CASE_CONFLICT_MESSAGE);
                    return Err(BackendError::with_message(
                        ErrorCode::GitRefCaseConflict,
                        CASE_CONFLICT_MESSAGE,
                    ));
                }
                let names: Vec<&str> = self
                    .branch_display
                    .branches
                    .iter()
                    .map(|row| row.name.as_str())
                    .collect();
                let folded: BTreeSet<String> =
                    names.iter().map(|name| name.to_lowercase()).collect();
                if folded.len() < names.len() {
                    self.record("fetch", "error", CASE_CONFLICT_MESSAGE);
                    return Err(BackendError::with_message(
                        ErrorCode::GitRefCaseConflict,
                        CASE_CONFLICT_MESSAGE,
                    ));
                }
                self.record(
                    "fetch",
                    "error",
                    "Origin sync failed; raw Git output was suppressed.",
                );
                return Err(BackendError::with_message(
                    if include_tags {
                        ErrorCode::GitSyncFailed
                    } else {
                        ErrorCode::GitFetchFailed
                    },
                    SYNC_FAILED_MESSAGE,
                ));
            }
        };
        let old = direct(&sync.before.0, HEADS);
        let new = direct(&sync.after.0, HEADS);
        let added: Vec<String> = new
            .keys()
            .filter(|name| !old.contains_key(*name))
            .cloned()
            .collect();
        let updated: Vec<String> = new
            .iter()
            .filter(|(name, oid)| old.get(*name).is_some_and(|old_oid| old_oid != *oid))
            .map(|(name, _)| name.clone())
            .collect();
        self.branches = prtools_gitops::refs::branch_rows(&new);
        let prefix = support::bounded_prefix(&self.branches, (MAX_RESPONSE_CHARS - 1024) as isize);
        let files = self.workflow_files_for(&new);
        self.branch_display = crate::BranchDisplay {
            branches: prefix.clone(),
            cache_state: if prefix.len() == new.len() {
                "readable".to_string()
            } else {
                "partial".to_string()
            },
            workflow_files: Some(files.clone()),
        };
        self.online_heads = None;
        self.verified_heads = Some(sync.after.0.clone());
        self.fetched = true;
        self.freeze_branches = false;
        if include_tags {
            self.publish_tags(&sync.tag_targets, None);
        }
        let mut details = vec![format!(
            "Fetched {} origin branches; {} new and {} updated.",
            new.len(),
            added.len(),
            updated.len()
        )];
        for (mark, names) in [("+", &added), ("~", &updated)] {
            let mut sorted: Vec<&String> = names.iter().collect();
            sorted.sort_by(|a, b| {
                a.to_lowercase()
                    .cmp(&b.to_lowercase())
                    .then_with(|| a.cmp(b))
            });
            for name in sorted.into_iter().take(100) {
                details.push(format!(
                    "  {mark} origin/{}",
                    prtools_common::redact(name, 255)
                ));
            }
        }
        self.record("fetch", "ok", &details.join("\n"));
        let mut result = json!({
            "branches": prefix,
            "count": new.len(),
            "added": added.len(),
            "updated": updated.len(),
            "tags_fresh": self.tags_fresh,
            "workflow_files": files,
        });
        if include_tags {
            result
                .as_object_mut()
                .expect("object")
                .insert("tags_count".to_string(), json!(sync.tag_targets.len()));
        }
        Ok(result)
    }

    /// `fetch_remote_tags`（desktop_backend.py:1128-1149）。
    pub fn fetch_remote_tags(&mut self) -> Result<Value, BackendError> {
        if !self.branch_fresh()? {
            return Err(BackendError::with_message(
                ErrorCode::FetchRequired,
                "Fetch remote branches before loading tags.",
            ));
        }
        let prior_truth = self.tag_truth.clone();
        self.tags_fresh = false;
        self.remote_tag_names = None;
        self.tag_truth = None;
        self.synced_tag_targets = None;
        self.invalidate_context();
        let sync = match self.staged_sync(false, true) {
            Ok(sync) => sync,
            Err(error) => {
                if session_lost(&error) {
                    return Err(error);
                }
                self.invalidate_tags();
                self.freeze_tags = true;
                self.record(
                    "fetch/tags",
                    "warning",
                    "Could not safely synchronize origin tags.",
                );
                return Err(BackendError::with_message(
                    ErrorCode::TagSyncFailed,
                    TAG_SYNC_FAILED_MESSAGE,
                ));
            }
        };
        self.publish_tags(&sync.tag_targets, prior_truth.as_ref());
        let old = direct(&sync.before.1, TAGS);
        let new = direct(&sync.after.1, TAGS);
        let added = new.keys().filter(|name| !old.contains_key(*name)).count();
        let updated = old
            .iter()
            .filter(|(name, oid)| new.get(*name).is_some_and(|new_oid| new_oid != *oid))
            .count();
        self.record(
            "fetch/tags",
            "ok",
            &format!("Fetched {} tags; {} new and {} updated.", new.len(), added, updated),
        );
        Ok(json!({"count": new.len(), "added": added, "updated": updated}))
    }

    /// `_staged_sync` 的会话封装（gitops 实现 + checkout/凭据注入）。
    fn staged_sync(
        &mut self,
        branches: bool,
        tags: bool,
    ) -> Result<prtools_gitops::fetch::SyncResult, BackendError> {
        let repository_path = self
            .repository_path
            .clone()
            .expect("repository_path set after check_checkout");
        let checkout = self
            .checkout
            .clone()
            .expect("checkout set after check_checkout");
        let options = prtools_gitops::fetch::SyncOptions {
            repository_path,
            checkout,
            branches,
            tags,
            verified_heads: self.verified_heads.clone(),
        };
        let runner = self.repo_runner();
        let credential = self.manual_credential();
        let timer = StageTimer::start("repo.staged_sync");
        let result = prtools_gitops::fetch::staged_sync(&runner, &options, credential.as_ref());
        let outcome = match &result {
            Ok(_) => "ok",
            Err(error) if error.code == ErrorCode::GitRefCaseConflict => "git_ref_case_conflict",
            Err(_) => "failed",
        };
        timer.finish(outcome, None, None);
        result
    }
}
