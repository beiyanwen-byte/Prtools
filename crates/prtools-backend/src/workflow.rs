//! Workflow 动作（desktop_backend.py:1384-1423 `_origin_tag_targets`、
//! 1570-1762 `list_workflow_tag_runs` / `workflow_run_approvals` /
//! `workflow_run_jobs`）。

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use prtools_common::stage_timing::StageTimer;
use prtools_github::ApiError;
use prtools_proto::{BackendError, ErrorCode};
use serde_json::{json, Value};

use crate::support;
use crate::{DesktopBackend, Require, DEPLOY_WORKFLOW};

/// `_origin_tag_targets` fetch 失败的固定文案（gitops 映射后的消息；
/// backend 用它区分「fetch 失败」与「解析失败」，见 crate 文档）。
const ORIGIN_TAGS_FETCH_MESSAGE: &str = "Could not read origin tags for workflow matching.";

impl DesktopBackend {
    /// `_origin_tag_targets`（desktop_backend.py:1384-1423）的会话包装。
    ///
    /// Python 的错误分层：fetch 失败 → 非会话丢失时先 `_check_checkout`
    /// （传播其错误）再包装为 `workflow_tags_unavailable`；解析失败原样传播。
    /// gitops 的无状态实现把 fetch 失败统一映射为固定文案，这里按消息判别
    /// （受控差异，见 crate 文档）。返回 `(tag_targets, online_heads)`。
    pub(crate) fn origin_tag_targets_checked(
        &mut self,
        names_only: bool,
        include_heads: bool,
    ) -> Result<prtools_gitops::tags::TagTargetsWithHeads, BackendError> {
        self.check_checkout()?;
        let runner = self.repo_runner();
        let credential = self.manual_credential();
        let timer = StageTimer::start("tag.origin_targets");
        let result = prtools_gitops::tags::origin_tag_targets_with_heads(
            &runner,
            credential.as_ref(),
            names_only,
            include_heads,
        );
        timer.finish_result(&result, |_| "failed", None, None);
        match result {
            Ok(value) => {
                self.check_checkout()?;
                Ok(value)
            }
            Err(error) => {
                if error.code == ErrorCode::WorkflowTagsUnavailable
                    && error.message == ORIGIN_TAGS_FETCH_MESSAGE
                {
                    // fetch 失败：先复核 checkout（传播其错误），再包装。
                    self.check_checkout()?;
                    Err(prtools_gitops::workflow_tags_unavailable_error())
                } else {
                    // 解析失败（invalid tag listing / heads）：原样传播。
                    Err(error)
                }
            }
        }
    }

    /// `list_workflow_tag_runs`（desktop_backend.py:1570-1708）。
    pub fn list_workflow_tag_runs(
        &mut self,
        reset: bool,
        workflow_name: Option<&str>,
        revalidate_tags: bool,
    ) -> Result<Value, BackendError> {
        if revalidate_tags && !reset {
            // worker 已做同样校验（desktop_worker.py:52-55）；此处双保险。
            return Err(BackendError::with_message(
                ErrorCode::InvalidRequest,
                "Tag revalidation requires a Workflow reset.",
            ));
        }
        let api = self.api()?;
        let remote_only = reset && !self.fetched && !self.tags_fresh;
        let mut preview_tags: Option<prtools_gitops::refs::RefMap> = None;
        if !remote_only {
            match self.observe(Require::Tags) {
                Ok((_, Some(tags))) => preview_tags = Some(tags),
                // require=Tags 成功时 tags 必为 Some；此臂不可达（编译器穷尽性）。
                Ok((_, None)) => {}
                Err(error) => {
                    if error.code != ErrorCode::GitRefsUnavailable {
                        return Err(error);
                    }
                }
            }
        }
        if self.workflow_stale && !reset {
            return Err(BackendError::with_message(
                ErrorCode::WorkflowStale,
                "Refresh Workflow before loading more runs.",
            ));
        }
        let requested = match workflow_name {
            Some(name) if !name.trim().is_empty() => {
                name.trim().chars().take(100).collect::<String>()
            }
            _ => {
                let heads: BTreeMap<String, String> = self
                    .branches
                    .iter()
                    .map(|row| (row.name.clone(), row.sha.clone()))
                    .collect();
                let files = self.workflow_files_for(&heads);
                if files.len() == 1 {
                    files[0].clone()
                } else {
                    DEPLOY_WORKFLOW.to_string()
                }
            }
        };
        let workflow_name = requested;

        let mut first_page: Option<Result<Value, ApiError>> = None;
        let mut state: crate::WorkflowState;
        if reset || self.workflow_state.is_none() {
            let tags: BTreeMap<String, String>;
            if revalidate_tags || self.tag_truth.is_none() {
                // 首页 Actions 与远端 tag 列表在 Python 中并发；串行等价
                // （受控差异 1）：先取 tag 列表，失败即传播（不再发 API 请求）。
                let (fetched_tags, _heads) =
                    match self.origin_tag_targets_checked(false, remote_only) {
                        Ok(value) => value,
                        Err(error) => {
                            self.invalidate_tags();
                            return Err(error);
                        }
                    };
                tags = fetched_tags;
                let repository = self.repository_key()?;
                first_page = Some(
                    api.workflow_runs(&repository, 1, &workflow_name),
                );
                if let Some(synced) = &self.synced_tag_targets {
                    if synced != &tags {
                        self.invalidate_tags();
                    }
                }
                if let Some(previous) = &self.workflow_state {
                    if previous.tags != tags {
                        self.invalidate_workflow();
                    }
                }
                self.tag_truth = Some(tags.clone());
            } else {
                tags = self.tag_truth.clone().expect("checked above");
            }
            state = crate::WorkflowState {
                workflow_name: workflow_name.clone(),
                tags,
                next_page: Some(1),
                pending: VecDeque::new(),
                seen: BTreeSet::new(),
                run_ids: BTreeSet::new(),
                targets: BTreeSet::new(),
                details: BTreeMap::new(),
                scan_limited: false,
            };
        } else {
            let previous = self.workflow_state.clone().expect("checked above");
            state = crate::WorkflowState {
                workflow_name: previous.workflow_name.clone(),
                tags: previous.tags.clone(),
                next_page: previous.next_page,
                pending: previous.pending.clone(),
                seen: previous.seen.clone(),
                run_ids: previous.run_ids.clone(),
                targets: previous.targets.clone(),
                details: previous.details.clone(),
                scan_limited: previous.scan_limited,
            };
        }

        let mut candidates: Vec<Value> = Vec::new();
        let mut warning = String::new();
        let batch_size = if reset && !revalidate_tags { 5 } else { 20 };
        while candidates.len() < batch_size {
            if state.pending.is_empty() {
                let Some(next_page) = state.next_page else {
                    break;
                };
                let page = if let Some(first) = first_page.take() {
                    first
                } else {
                    let repository = self.repository_key()?;
                    api.workflow_runs(&repository, next_page, &state.workflow_name)
                };
                let page = match page {
                    Ok(page) => page,
                    Err(error) => {
                        if error.code == ErrorCode::GithubAuthFailed || candidates.is_empty() {
                            return Err(self.raise_api_error(error));
                        }
                        warning =
                            "Some workflow history could not be loaded; retry Load more.".to_string();
                        break;
                    }
                };
                let runs = page
                    .get("runs")
                    .and_then(Value::as_array)
                    .cloned()
                    .unwrap_or_default();
                state.pending = runs.into();
                state.next_page = if !state.tags.is_empty() {
                    page.get("next_page").and_then(Value::as_i64)
                } else {
                    None
                };
                state.scan_limited = state.scan_limited
                    || page
                        .get("scan_limited")
                        .and_then(Value::as_bool)
                        .unwrap_or(false);
                if state.pending.is_empty() {
                    continue;
                }
            }
            let Some(run) = state.pending.pop_front() else {
                break;
            };
            let tag = run.get("ref").and_then(Value::as_str).unwrap_or("");
            let sha = run.get("sha").and_then(Value::as_str).unwrap_or("");
            if state.seen.contains(tag) || state.tags.get(tag) != Some(&sha.to_lowercase()) {
                continue;
            }
            state.seen.insert(tag.to_string());
            candidates.push(run);
        }

        let rows: Vec<Value> = candidates
            .iter()
            .map(|run| {
                let mut row = run.as_object().cloned().unwrap_or_default();
                row.insert(
                    "tag".to_string(),
                    run.get("ref").cloned().unwrap_or(Value::Null),
                );
                row.insert("jobs".to_string(), Value::Null);
                row.insert("jobs_error".to_string(), json!(""));
                Value::Object(row)
            })
            .collect();

        if let Some(preview) = &preview_tags {
            let unchanged = match self.observe(Require::Tags) {
                Ok((_, Some(tags))) => &tags == preview,
                // require=Tags 成功时 tags 必为 Some；此臂不可达（编译器穷尽性）。
                Ok((_, None)) => false,
                Err(error) => {
                    if error.code != ErrorCode::GitRefsUnavailable {
                        return Err(error);
                    }
                    false
                }
            };
            if !unchanged {
                return Err(BackendError::with_message(
                    ErrorCode::WorkflowStale,
                    "Local tracking tags changed; refresh Workflow.",
                ));
            }
        } else if remote_only {
            self.check_checkout()?;
        }

        for row in &rows {
            let Some(id) = row.get("id").filter(|v| v.is_i64()).and_then(Value::as_i64) else {
                continue;
            };
            if id > 0 {
                state.run_ids.insert(id);
            }
        }
        for row in &rows {
            let Some(id) = row.get("id").filter(|v| v.is_i64()).and_then(Value::as_i64) else {
                continue;
            };
            if !state.run_ids.contains(&id) {
                continue;
            }
            let attempt = row
                .get("run_attempt")
                .filter(|v| v.is_i64())
                .and_then(Value::as_i64)
                .unwrap_or(1);
            let sha = row
                .get("sha")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_lowercase();
            state.targets.insert((id, attempt, sha.clone()));
            state.details.insert(
                id,
                crate::RunDetails {
                    run_attempt: attempt,
                    sha,
                    status: row.get("status").and_then(Value::as_str).map(String::from),
                    conclusion: row
                        .get("conclusion")
                        .and_then(Value::as_str)
                        .map(String::from),
                },
            );
        }

        let has_more = !state.pending.is_empty() || state.next_page.is_some();
        let mut payload = json!({
            "runs": rows,
            "has_more": has_more,
            "scan_limited": state.scan_limited,
            "warning": warning,
            "tags_fresh": self.tags_fresh,
        });
        if !support::response_fits(&payload) {
            return Err(BackendError::with_message(
                ErrorCode::ResponseTooLarge,
                "The Workflow page is too large to display; no runs were added.",
            ));
        }
        if reset && revalidate_tags {
            let repository = self.repository_key()?;
            let keys: Vec<crate::CompletedJobKey> = self
                .completed_jobs
                .keys()
                .into_iter()
                .filter(|(repo, _, _, _, _, _)| *repo == repository)
                .collect();
            for key in keys {
                self.completed_jobs.remove(&key);
            }
        }
        if reset {
            let mut preview_rows: Vec<Value> = Vec::new();
            for row in rows.iter().take(5) {
                let mut item = row.clone();
                let id = row.get("id").and_then(Value::as_i64).unwrap_or(0);
                if let Some(details) = state.details.get(&id) {
                    if details.status.as_deref() == Some("completed") {
                        let key = (
                            self.repository_key()?,
                            state.workflow_name.clone(),
                            id,
                            details.run_attempt,
                            details.sha.clone(),
                            details.conclusion.clone(),
                        );
                        if let Some(cached) = self.completed_jobs.get(&key) {
                            item.as_object_mut()
                                .expect("object")
                                .insert("jobs".to_string(), cached.clone());
                        }
                    }
                }
                preview_rows.push(item);
            }
            let key = (self.repository_key()?, state.workflow_name.clone());
            self.workflow_previews.put(
                key,
                crate::WorkflowPreview {
                    runs: preview_rows,
                    time: support::clock_hms(),
                },
            );
        }
        if remote_only {
            if let Some(online_heads) = &self.online_heads {
                let mut names: Vec<String> = online_heads.keys().cloned().collect();
                names.sort_by(|a, b| {
                    a.to_lowercase()
                        .cmp(&b.to_lowercase())
                        .then_with(|| a.cmp(b))
                });
                let mut candidate = payload.clone();
                candidate
                    .as_object_mut()
                    .expect("object")
                    .insert("origin_branches".to_string(), json!(names));
                if support::response_fits(&candidate) {
                    payload = candidate;
                }
            }
        }
        self.workflow_state = Some(state);
        self.workflow_stale = false;
        self.record(
            "workflow/list",
            if warning.is_empty() { "ok" } else { "incomplete" },
            &format!(
                "Loaded {} latest tag-matching workflow runs.",
                rows.len()
            ),
        );
        Ok(payload)
    }

    /// `workflow_run_approvals`（desktop_backend.py:1710-1726）。
    pub fn workflow_run_approvals(&mut self, run_id: Option<i64>) -> Result<Value, BackendError> {
        self.verify_run_selection(run_id)?;
        match self.observe(Require::Tags) {
            Ok(_) => {}
            Err(error) => {
                if error.code != ErrorCode::GitRefsUnavailable {
                    return Err(error);
                }
            }
        }
        if self.workflow_stale {
            return Err(BackendError::with_message(
                ErrorCode::WorkflowStale,
                "Refresh Workflow before reading approvals for this run.",
            ));
        }
        let repository = self.repository_key()?;
        let api = self.api()?;
        let result = api
            .workflow_run_approvals(&repository, run_id.expect("verified"))
            .map_err(|error| self.raise_api_error(error))?;
        self.record(
            "workflow/approvals",
            "ok",
            "Read environment review history for the selected run.",
        );
        Ok(result)
    }

    /// `workflow_run_jobs`（desktop_backend.py:1728-1762）。
    pub fn workflow_run_jobs(&mut self, run_id: Option<i64>) -> Result<Value, BackendError> {
        self.verify_run_selection(run_id)?;
        match self.observe(Require::Tags) {
            Ok(_) => {}
            Err(error) => {
                if error.code != ErrorCode::GitRefsUnavailable {
                    return Err(error);
                }
            }
        }
        if self.workflow_stale {
            return Err(BackendError::with_message(
                ErrorCode::WorkflowStale,
                "Refresh Workflow before reading jobs for this run.",
            ));
        }
        let run_id = run_id.expect("verified");
        let details = self
            .workflow_state
            .as_ref()
            .and_then(|state| state.details.get(&run_id).cloned());
        let mut cache_key: Option<crate::CompletedJobKey> = None;
        if let Some(details) = &details {
            if details.status.as_deref() == Some("completed") {
                let key = (
                    self.repository_key()?,
                    self.workflow_state
                        .as_ref()
                        .map(|state| state.workflow_name.clone())
                        .unwrap_or_default(),
                    run_id,
                    details.run_attempt,
                    details.sha.clone(),
                    details.conclusion.clone(),
                );
                if let Some(cached) = self.completed_jobs.get(&key) {
                    let cached = cached.clone();
                    self.record(
                        "workflow/jobs",
                        "ok",
                        "Reused cached deployment jobs for the selected run.",
                    );
                    return Ok(json!({"run_id": run_id, "jobs": cached, "cached": true}));
                }
                cache_key = Some(key);
            }
        }
        let repository = self.repository_key()?;
        let api = self.api()?;
        let jobs = api
            .workflow_run_jobs(&repository, run_id)
            .map_err(|error| self.raise_api_error(error))?;
        if let Some(key) = cache_key {
            self.completed_jobs.remove(&key);
            self.completed_jobs.put(key, jobs.clone());
        }
        self.record(
            "workflow/jobs",
            "ok",
            "Read deployment jobs for the selected run.",
        );
        Ok(json!({"run_id": run_id, "jobs": jobs}))
    }

    /// run 选择校验（desktop_backend.py:1711-1713 / 1729-1731）。
    fn verify_run_selection(&self, run_id: Option<i64>) -> Result<(), BackendError> {
        let valid = match run_id {
            Some(run_id) if run_id > 0 => self
                .workflow_state
                .as_ref()
                .map(|state| state.run_ids.contains(&run_id))
                .unwrap_or(false),
            _ => false,
        };
        if !valid {
            return Err(BackendError::with_message(
                ErrorCode::WorkflowUnverified,
                "Select a run from the current workflow results.",
            ));
        }
        Ok(())
    }

    /// 当前仓库名（connect 后非 None）。
    fn repository_key(&self) -> Result<String, BackendError> {
        self.repository.clone().ok_or_else(|| {
            BackendError::with_message(
                ErrorCode::GithubAuthRequired,
                "Connect a local GitHub repository before online actions.",
            )
        })
    }
}
