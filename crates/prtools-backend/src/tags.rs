//! Tag 动作（desktop_backend.py:1256-1358、1497-1568）：`_frozen_tag_view` /
//! `list_branch_tags` / `reachable_tags` / `_local_tag_refs` /
//! `tag_branch_associations`。

use std::collections::BTreeSet;

use prtools_common::stage_timing::StageTimer;
use prtools_gitops::refs::{
    branch_rows, direct, is_sha, parse_refs, REF_FORMAT, HEADS, TAGS, ZERO,
};
use prtools_proto::{BackendError, ErrorCode, MAX_RESPONSE_CHARS};
use serde_json::{json, Value};

use crate::support;
use crate::{session_lost, DesktopBackend, Require};

/// `tag_branch_associations` 的作用域（worker 已校验键集合与非 null）。
#[derive(Debug, Clone)]
pub enum AssocScope {
    /// Tags 快照上下文（`snapshot` 原始值；格式校验在 backend）。
    Snapshot(Value),
    /// Workflow 运行上下文（`run_id`/`attempt` 原始值；类型校验在 backend）。
    Run {
        run_id: Option<i64>,
        attempt: Option<i64>,
    },
}

impl DesktopBackend {
    /// `_frozen_tag_view`（desktop_backend.py:1256-1259）。
    fn frozen_tag_view(&self) -> Value {
        let mut map = match &self.tag_display {
            Some(display) => json!({
                "snapshot": display.snapshot,
                "branches": display.branches,
                "tags": display.tags,
                "limited": display.limited,
            }),
            None => json!({"snapshot": null, "branches": [], "tags": [], "limited": false}),
        };
        let object = map.as_object_mut().expect("object");
        object.insert("tags_fresh".to_string(), json!(false));
        object.insert(
            "cache_state".to_string(),
            json!(if self.tag_display.is_some() {
                "partial"
            } else {
                "unavailable"
            }),
        );
        object.insert("branches_fresh".to_string(), json!(self.fetched));
        object.insert("workflow_stale".to_string(), json!(self.workflow_stale));
        map
    }

    /// `list_branch_tags`（desktop_backend.py:1261-1301）。
    pub fn list_branch_tags(&mut self, sync: bool) -> Result<Value, BackendError> {
        self.check_checkout()?;
        let mut refs: Option<(Option<prtools_gitops::refs::RefMap>, Option<prtools_gitops::refs::RefMap>)> =
            None;
        match self.observe(Require::Both) {
            Ok(observed) => refs = Some(observed),
            Err(error) => {
                if session_lost(&error) {
                    return Err(error);
                }
            }
        }
        if sync && !self.tags_fresh && self.fetched {
            self.fetch_remote_tags()?;
            refs = self.observed.clone();
        }
        let Some((Some(heads), Some(tag_refs))) = refs else {
            // refs 为 None 或含 None：冻结视图。Python 在 refs 含 None 且非
            // None 元组时会 AttributeError → internal_error（近不可达边）；
            // 此处统一按冻结视图处理（受控差异，见 crate 文档）。
            return Ok(self.frozen_tag_view());
        };
        if self.freeze_branches || self.freeze_tags {
            return Ok(self.frozen_tag_view());
        }
        self.local_context(&(heads.clone(), tag_refs.clone()))?;
        let all_branches = branch_rows(&direct(&heads, HEADS));
        let tag_timer = StageTimer::start("tag.tag_rows");
        let (all_tags, _targets, resolved) =
            prtools_gitops::tags::tag_rows(&self.repo_runner(), &tag_refs);
        tag_timer.finish(
            if resolved { "ok" } else { "partial" },
            Some(all_tags.len() as u64),
            None,
        );
        let unchanged = match self.observe(Require::Both) {
            Ok(current) => {
                current == (Some(heads.clone()), Some(tag_refs.clone()))
            }
            Err(error) => {
                if session_lost(&error) {
                    return Err(error);
                }
                false
            }
        };
        if !unchanged {
            return Ok(self.frozen_tag_view());
        }
        if !resolved && self.tags_fresh {
            self.invalidate_tags();
        }
        let budget = ((MAX_RESPONSE_CHARS - 2048) / 2) as isize;
        let branches = support::bounded_prefix(&all_branches, budget);
        let tags = support::bounded_prefix(&all_tags, budget);
        let limited = branches.len() != all_branches.len() || tags.len() != all_tags.len();
        let cache_state = if limited || !resolved {
            "partial"
        } else if !all_branches.is_empty() || !all_tags.is_empty() || self.tags_fresh {
            "readable"
        } else {
            "missing"
        };
        self.tag_scope = Some(
            all_tags
                .iter()
                .filter_map(|row| row.sha.clone())
                .collect::<BTreeSet<String>>(),
        );
        self.tag_display = Some(crate::TagDisplay {
            snapshot: self.snapshot.clone(),
            branches: branches.clone(),
            tags: tags.clone(),
            limited,
        });
        Ok(json!({
            "snapshot": self.snapshot,
            "branches": branches,
            "tags": tags,
            "limited": limited,
            "cache_state": cache_state,
            "tags_fresh": self.tags_fresh && resolved,
            "branches_fresh": self.fetched,
            "workflow_stale": self.workflow_stale,
        }))
    }

    /// `reachable_tags`（desktop_backend.py:1303-1351）。
    ///
    /// `sha` 为 IPC 原始值（None = 缺失/非字符串 → `branch_changed`）；
    /// `query` 由 worker 收敛为字符串（缺失 → ""）。
    pub fn reachable_tags(&mut self, sha: Option<&str>, query: &str) -> Result<Value, BackendError> {
        self.check_checkout()?;
        let display: Value = match &self.tag_display {
            Some(display) => json!({
                "snapshot": display.snapshot,
                "branches": display.branches,
                "tags": display.tags,
                "limited": display.limited,
            }),
            None => self.branch_display_json(None),
        };
        let sha_text = sha.unwrap_or("");
        let in_display = display
            .get("branches")
            .and_then(Value::as_array)
            .map(|rows| {
                rows.iter()
                    .any(|row| row.get("sha").and_then(Value::as_str) == Some(sha_text))
            })
            .unwrap_or(false);
        if !is_sha(sha_text) || !in_display {
            return Err(prtools_gitops::branch_changed_error());
        }
        let snapshot = display
            .get("snapshot")
            .and_then(Value::as_str)
            .map(String::from);
        let changed = prtools_gitops::snapshot_changed_error();
        let observed = match self.observe(Require::Both) {
            Ok(observed) => observed,
            Err(error) => {
                if error.code == ErrorCode::GitRefsUnavailable {
                    return Err(changed);
                }
                return Err(error);
            }
        };
        let (Some(heads), Some(tag_refs)) = observed else {
            return Err(changed);
        };
        let (evidence, shallow) = self.local_context(&(heads.clone(), tag_refs.clone()))?;
        if evidence.is_none() || !prtools_gitops::tags::local_object_reads_safe(&self.repo_runner())
        {
            return Err(prtools_gitops::history_unavailable_error());
        }
        if !self.freeze_branches {
            let current = direct(&heads, HEADS);
            if !current.values().any(|value| value == sha_text) {
                return Err(prtools_gitops::branch_changed_error());
            }
        }
        let namespaces: Vec<&str> = if self.tags_fresh {
            vec![TAGS]
        } else {
            vec![TAGS, "refs/tags"]
        };
        let local_tags = if !self.tags_fresh {
            Some(self.local_tag_refs(&changed)?)
        } else {
            None
        };
        let merged_arg = format!("--merged={sha_text}");
        let mut args: Vec<&str> = vec![
            "for-each-ref",
            merged_arg.as_str(),
            "--sort=-creatordate",
            REF_FORMAT,
        ];
        args.extend_from_slice(&namespaces);
        let result = self
            .repo_runner()
            .local(&args, prtools_gitops::git::TIMEOUT_MERGED_REFS, None)?;
        let groups = parse_refs(result.stdout(), result.code(), result.has_stderr(), &namespaces)?;
        let mut names: Vec<String> = Vec::new();
        let query_folded = query.to_lowercase();
        for line in result.stdout().split('\n') {
            let ref_name = line.split('\t').next().unwrap_or("");
            for (namespace, group) in namespaces.iter().zip(groups.iter()) {
                if let Some(entry) = group.get(ref_name) {
                    if entry.symref.is_empty() {
                        let name = &ref_name[namespace.len() + 1..];
                        if name.to_lowercase().contains(&query_folded)
                            && !names.iter().any(|existing| existing == name)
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
            if self.local_tag_refs(&changed)? != local {
                return Err(changed);
            }
        }
        self.check_association_context(&(heads, tag_refs), &evidence, shallow, changed)?;
        Ok(json!({
            "names": names,
            "shallow": shallow,
            "local": !self.tags_fresh,
            "snapshot": snapshot,
        }))
    }

    /// `_local_tag_refs`（desktop_backend.py:1353-1358）。
    fn local_tag_refs(
        &self,
        changed: &BackendError,
    ) -> Result<prtools_gitops::refs::RefMap, BackendError> {
        match prtools_gitops::refs::refs(&self.repo_runner(), &["refs/tags"]) {
            Ok(mut groups) => Ok(groups.remove(0)),
            Err(_) => Err(changed.clone()),
        }
    }

    /// `tag_branch_associations`（desktop_backend.py:1497-1568）。
    pub fn tag_branch_associations(
        &mut self,
        sha: Option<&str>,
        scope: AssocScope,
    ) -> Result<Value, BackendError> {
        let sha_text = sha.unwrap_or("");
        if !is_sha(sha_text) || sha_text == ZERO {
            return Err(BackendError::with_message(
                ErrorCode::InvalidRequest,
                "Select a valid association target.",
            ));
        }
        let workflow = matches!(scope, AssocScope::Run { .. });
        let changed = prtools_gitops::snapshot_changed_error();
        if let AssocScope::Snapshot(value) = &scope {
            let valid = value.as_str().map(is_snapshot_id).unwrap_or(false);
            if !valid {
                return Err(BackendError::with_message(
                    ErrorCode::InvalidRequest,
                    "Select a valid preview snapshot.",
                ));
            }
        }
        let refs: Option<(prtools_gitops::refs::RefMap, prtools_gitops::refs::RefMap)> =
            match self.observe(Require::Both) {
                Ok(observed) => Some((
                    // require=Both 成功时两组必为非 None。
                    observed.0.expect("both required"),
                    observed.1.expect("both required"),
                )),
                Err(error) => {
                    if error.code == ErrorCode::GitRefsUnavailable {
                        if workflow {
                            None
                        } else {
                            return Err(changed);
                        }
                    } else {
                        return Err(error);
                    }
                }
            };
        if workflow {
            if self.workflow_stale {
                return Err(BackendError::with_message(
                    ErrorCode::WorkflowStale,
                    "Refresh Workflow before looking up this run.",
                ));
            }
            let AssocScope::Run { run_id, attempt } = &scope else {
                unreachable!("workflow scope handled above")
            };
            let verified = match (run_id, attempt) {
                (Some(run_id), Some(attempt)) if *run_id > 0 && *attempt > 0 => self
                    .workflow_state
                    .as_ref()
                    .map(|state| {
                        state
                            .targets
                            .contains(&(*run_id, *attempt, sha_text.to_string()))
                    })
                    .unwrap_or(false),
                _ => false,
            };
            if !verified {
                return Err(BackendError::with_message(
                    ErrorCode::WorkflowUnverified,
                    "Select a run from the current workflow results.",
                ));
            }
        }
        let Some((heads, tag_refs)) = refs else {
            if !workflow {
                return Err(changed);
            }
            return Ok(unavailable_associations());
        };
        if self.freeze_branches || (self.freeze_tags && !workflow) {
            if !workflow {
                return Err(changed);
            }
            return Ok(unavailable_associations());
        }
        let (evidence, shallow) = self.local_context(&(heads.clone(), tag_refs.clone()))?;
        if let AssocScope::Snapshot(snapshot_value) = &scope {
            let snapshot_text = snapshot_value.as_str().unwrap_or("");
            if Some(snapshot_text) != self.snapshot.as_deref() || self.tag_scope.is_none() {
                return Err(changed);
            }
            if !self
                .tag_scope
                .as_ref()
                .map(|scope| scope.contains(sha_text))
                .unwrap_or(false)
            {
                return Err(BackendError::with_message(
                    ErrorCode::InvalidRequest,
                    "Select a target from the current Tag snapshot.",
                ));
            }
        }
        let exact = self.exact_branches.get(sha_text).cloned().unwrap_or_default();
        let mut cache_limited = false;
        let (mut status, related);
        if let Some((cached_status, mask)) = self.history.get(sha_text).cloned() {
            status = cached_status;
            related = if mask.is_empty() {
                Vec::new()
            } else {
                self.context_names
                    .iter()
                    .filter(|name| {
                        self.branch_indexes
                            .get(*name)
                            .is_some_and(|&index| mask[index >> 3] & (1 << (index & 7)) != 0)
                    })
                    .cloned()
                    .collect()
            };
            if status == "partial" && !shallow {
                let mut proven = self.graph_verified == Some(true);
                if !proven && self.graph_retryable {
                    proven = self.verify_graph(true).unwrap_or_default();
                    self.check_association_context(
                        &(heads.clone(), tag_refs.clone()),
                        &evidence,
                        shallow,
                        changed.clone(),
                    )?;
                }
                if proven {
                    status = "complete".to_string();
                    if let Some(slot) = self.history.get_mut(sha_text) {
                        slot.0 = status.clone();
                    }
                }
            }
        } else {
            let (looked_status, looked_related, observed) = self.lookup_associations(
                sha_text,
                &(heads.clone(), tag_refs.clone()),
                &evidence,
                shallow,
            );
            self.check_association_context(
                &(heads.clone(), tag_refs.clone()),
                &evidence,
                shallow,
                changed.clone(),
            )?;
            status = looked_status;
            related = looked_related;
            if observed && !self.remember_associations(sha_text, &status, &related) {
                cache_limited = true;
                status = "partial".to_string();
            }
        }
        let exact_count = exact.len();
        let related_count = related.len();
        let mut exact = exact;
        let mut related = related;
        if workflow {
            exact.truncate(100);
            related.truncate(100);
        }
        let budget = ((MAX_RESPONSE_CHARS - 1024) / 2) as isize;
        exact = support::bounded_prefix(&exact, budget);
        related = support::bounded_prefix(&related, budget);
        let truncated =
            cache_limited || (exact.len(), related.len()) != (exact_count, related_count);
        if truncated && !workflow {
            status = "partial".to_string();
        }
        Ok(json!({
            "snapshot": self.snapshot,
            "status": status,
            "exact": exact,
            "related": related,
            "exact_count": exact_count,
            "related_count": related_count,
            "truncated": truncated,
        }))
    }
}

/// `[0-9a-f]{32}` 快照 ID（desktop_backend.py:1503）。
fn is_snapshot_id(value: &str) -> bool {
    value.len() == 32
        && value
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// workflow 且 refs 不可用/冻结时的固定 unavailable 载荷（desktop_backend.py:1527-1529）。
fn unavailable_associations() -> Value {
    json!({
        "snapshot": null,
        "status": "unavailable",
        "exact": [],
        "related": [],
        "exact_count": 0,
        "related_count": 0,
        "truncated": false,
    })
}
