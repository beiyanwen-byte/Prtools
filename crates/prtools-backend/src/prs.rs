//! PR 动作（desktop_backend.py:1189-1202、1950-2017、2117-2244）：
//! `compare` / `source_commit_detail` / `search_reviewers` / `_comparison_matches` /
//! `inspect` / `create`。

use std::collections::BTreeSet;
use std::time::Duration;

use prtools_github::{build_default_body, build_default_title};
use prtools_proto::{BackendError, ErrorCode};
use serde_json::{json, Value};

use crate::{DesktopBackend, COPILOT_REVIEWER_ALIAS};

/// `git show` 的超时（desktop_backend.py:1199）。
const SHOW_TIMEOUT: Duration = Duration::from_secs(20);

/// `_SHA.fullmatch(value.lower()) and value != _ZERO` 的等价物。
fn sha_ok(value: Option<&str>) -> bool {
    match value {
        Some(value) => {
            let folded = value.to_lowercase();
            prtools_gitops::refs::is_sha(&folded)
                && folded != prtools_gitops::refs::ZERO
        }
        None => false,
    }
}

impl DesktopBackend {
    /// `compare`（desktop_backend.py:1950-1991）。
    pub fn compare(
        &mut self,
        base: Option<&str>,
        source: Option<&str>,
    ) -> Result<Value, BackendError> {
        // 每次 compare 重置比较/检查状态（desktop_backend.py:1951）。
        self.assign_comparison(None);
        self.inspection = None;
        let tracked: BTreeSet<String> =
            self.branches.iter().map(|row| row.name.clone()).collect();
        let online_only = !self.fetched;
        if !online_only && !self.branch_fresh()? {
            return Err(BackendError::with_message(
                ErrorCode::FetchRequired,
                "Tracking branches changed; refresh before comparing.",
            ));
        }
        let names: BTreeSet<String> = if online_only {
            match &self.online_heads {
                Some(heads) => heads.keys().cloned().collect(),
                None => self
                    .branch_display
                    .branches
                    .iter()
                    .map(|row| row.name.clone())
                    .collect(),
            }
        } else {
            tracked
        };
        let base_text = base.unwrap_or("");
        let source_text = source.unwrap_or("");
        if !names.contains(base_text) || !names.contains(source_text) {
            return Err(BackendError::with_message(
                ErrorCode::BranchUnverified,
                "Choose both branches from the current remote branch list.",
            ));
        }
        if base_text == source_text {
            return Err(BackendError::with_message(
                ErrorCode::InvalidBranch,
                "Base and source branches must be different.",
            ));
        }
        let repository = self.repository_name().expect("connected").to_string();
        let api = self.api()?;
        let mut result = api
            .compare(&repository, base_text, source_text)
            .map_err(|error| self.raise_api_error(error))?;
        let commits = result
            .get("commits")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        let files = result
            .get("files")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        let base_sha = result
            .get("base_sha")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let source_sha = result
            .get("source_sha")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let complete = result.get("complete").and_then(Value::as_bool) == Some(true);
        result
            .as_object_mut()
            .expect("object")
            .insert(
                "default_title".to_string(),
                json!(build_default_title(&commits, base_text, source_text)),
            );
        result
            .as_object_mut()
            .expect("object")
            .insert(
                "default_body".to_string(),
                json!(build_default_body(
                    &commits,
                    &files,
                    base_text,
                    source_text,
                    &base_sha,
                    &source_sha,
                    !complete,
                )),
            );
        if online_only {
            self.check_checkout()?;
            result
                .as_object_mut()
                .expect("object")
                .insert("online_only".to_string(), json!(true));
        } else {
            let base_ref = format!("refs/remotes/origin/{base_text}");
            let source_ref = format!("refs/remotes/origin/{source_text}");
            let (source_commits, source_truncated) = self.commit_log(&source_ref, None)?;
            let (base_only, base_truncated) = self.commit_log(&base_ref, Some(&source_ref))?;
            let (source_only, source_truncated_only) =
                self.commit_log(&source_ref, Some(&base_ref))?;
            let object = result.as_object_mut().expect("object");
            object.insert("source_commits".to_string(), json!(source_commits));
            object.insert(
                "source_commits_truncated".to_string(),
                json!(source_truncated),
            );
            object.insert("base_only_commits".to_string(), json!(base_only));
            object.insert(
                "base_only_commits_truncated".to_string(),
                json!(base_truncated),
            );
            object.insert("source_only_commits".to_string(), json!(source_only));
            object.insert(
                "source_only_commits_truncated".to_string(),
                json!(source_truncated_only),
            );
            if !self.branch_fresh()? {
                return Err(BackendError::with_message(
                    ErrorCode::FetchRequired,
                    "Tracking branches changed; Fetch before comparing again.",
                ));
            }
        }
        self.assign_comparison(Some(result.clone()));
        self.inspection = None;
        self.reviewer_candidates.clear();
        self.copilot_reviewer_available = false;
        let file_count = result
            .get("files")
            .and_then(Value::as_array)
            .map(Vec::len)
            .unwrap_or(0);
        let commit_count = result
            .get("commits")
            .and_then(Value::as_array)
            .map(Vec::len)
            .unwrap_or(0);
        self.record(
            "compare",
            if complete { "ok" } else { "incomplete" },
            &format!(
                "Remote comparison returned {file_count} files and {commit_count} commits."
            ),
        );
        Ok(result)
    }

    /// `source_commit_detail`（desktop_backend.py:1189-1202）。
    pub fn source_commit_detail(&mut self, sha: Option<&str>) -> Result<Value, BackendError> {
        let mut known: BTreeSet<String> = BTreeSet::new();
        if let Some(comparison) = &self.comparison {
            for key in ["source_commits", "base_only_commits", "source_only_commits"] {
                if let Some(items) = comparison.get(key).and_then(Value::as_array) {
                    for item in items {
                        if let Some(sha) = item.get("sha").and_then(Value::as_str) {
                            known.insert(sha.to_string());
                        }
                    }
                }
            }
        }
        let sha_text = sha.unwrap_or("");
        if !self.fetched
            || self.comparison.is_none()
            || !is_hex40(sha_text)
            || !known.contains(sha_text)
        {
            return Err(BackendError::with_message(
                ErrorCode::CommitUnverified,
                "Select a commit from the current comparison history.",
            ));
        }
        let message = self.repo_runner().output(
            &[
                "show",
                "--no-color",
                "--no-show-signature",
                "--no-patch",
                "--format=%B",
                sha_text,
                "--",
            ],
            SHOW_TIMEOUT,
        )?;
        let safe_message = prtools_common::redact(&message, usize::MAX);
        let limit = 100_000usize;
        let char_count = safe_message.chars().count();
        let truncated = char_count > limit;
        let shown: String = safe_message.chars().take(limit).collect();
        Ok(json!({"sha": sha_text, "message": shown, "truncated": truncated}))
    }

    /// `search_reviewers`（desktop_backend.py:1993-2017）。
    pub fn search_reviewers(&mut self, query: &str) -> Result<Value, BackendError> {
        if query.trim().is_empty() {
            return Err(BackendError::with_message(
                ErrorCode::InvalidQuery,
                "Enter a GitHub login or name to search.",
            ));
        }
        if query.to_lowercase().contains("copilot") {
            let special = json!({
                "login": COPILOT_REVIEWER_ALIAS,
                "name": "GitHub Copilot code review (special reviewer)",
                "kind": "copilot",
            });
            self.reviewer_candidates.insert(COPILOT_REVIEWER_ALIAS.to_string());
            self.copilot_reviewer_available = true;
            self.record(
                "reviewers/search",
                "ok",
                "Copilot code-review option displayed as a special candidate.",
            );
            return Ok(json!({"reviewers": [special], "next_cursor": null, "complete": true}));
        }
        let repository = self.repository_name().expect("connected").to_string();
        let api = self.api()?;
        let result = api
            .reviewers(&repository, query.trim(), None)
            .map_err(|error| {
                self.record(
                    "reviewers/search",
                    "error",
                    &format!("Reviewer search failed ({}).", error.code.wire_name()),
                );
                self.raise_api_error(error)
            })?;
        if let Some(reviewers) = result.get("reviewers").and_then(Value::as_array) {
            for item in reviewers {
                if let Some(login) = item.get("login").and_then(Value::as_str) {
                    self.reviewer_candidates.insert(login.to_string());
                }
            }
        }
        let count = result
            .get("reviewers")
            .and_then(Value::as_array)
            .map(Vec::len)
            .unwrap_or(0);
        self.record(
            "reviewers/search",
            "ok",
            &format!("Returned {count} assignable reviewers."),
        );
        Ok(result)
    }

    /// `inspect`（desktop_backend.py:2135-2149）。
    pub fn inspect(
        &mut self,
        base: Option<&str>,
        source: Option<&str>,
    ) -> Result<Value, BackendError> {
        self.inspection = None;
        let generation = self.comparison_generation;
        if !self.comparison_matches(generation, base, source)? {
            return Err(BackendError::with_message(
                ErrorCode::ComparisonStale,
                "Compare the selected remote branches before inspecting PRs.",
            ));
        }
        let repository = self.repository_name().expect("connected").to_string();
        let api = self.api()?;
        let result = api
            .inspect(&repository, base.unwrap_or(""), source.unwrap_or(""))
            .map_err(|error| self.raise_api_error(error))?;
        if !self.comparison_matches(generation, base, source)? {
            return Err(BackendError::with_message(
                ErrorCode::ComparisonStale,
                "Tracking branches changed while checking for open PRs.",
            ));
        }
        self.inspection = Some(json!({
            "base": base.unwrap_or(""),
            "source": source.unwrap_or(""),
        }));
        // 合并 API 结果（{base, source, **result}）。
        if let (Some(object), Some(result_object)) = (
            self.inspection.as_mut().and_then(Value::as_object_mut),
            result.as_object(),
        ) {
            for (key, value) in result_object {
                object.insert(key.clone(), value.clone());
            }
        }
        self.record(
            "pull-requests/inspect",
            "ok",
            if result.get("exists").and_then(Value::as_bool) == Some(true) {
                "Matching open PR found."
            } else {
                "No matching open PR found."
            },
        );
        Ok(result)
    }

    /// `create`（desktop_backend.py:2151-2244）。
    ///
    /// `confirmed` 由 worker 以 `is True` 严格判定后传入。PR 写前复核回调
    /// （`on_write_start`）以调用 `GitHubAPI::create` 前的显式
    /// `comparison_matches` 复核替代（受控差异 11）。
    pub fn create(
        &mut self,
        base: Option<&str>,
        source: Option<&str>,
        title: Option<&str>,
        body: Option<&str>,
        reviewers: Option<&Value>,
        confirmed: bool,
    ) -> Result<Value, BackendError> {
        if !confirmed {
            return Err(BackendError::with_message(
                ErrorCode::ConfirmationRequired,
                "Review and confirm the pull request before creating it.",
            ));
        }
        self.record(
            "pull-requests/create",
            "started",
            "PR create confirmed; validating current state before the GitHub request.",
        );
        let result = self
            .create_inner(base, source, title, body, reviewers)
            .inspect_err(|error| {
                let detail: String = match error.code {
                    ErrorCode::ComparisonStale => "PR creation blocked: comparison is incomplete or stale.".to_string(),
                    ErrorCode::InspectionRequired => "PR creation blocked: inspect for an existing PR first.".to_string(),
                    ErrorCode::ReviewersUnverified => "PR creation blocked: a selected reviewer was not verified for this repository.".to_string(),
                    ErrorCode::ReviewerValidationFailed => "PR creation blocked: a selected reviewer is no longer assignable.".to_string(),
                    ErrorCode::ContentContainsSecret => "PR creation blocked: credential-like content was detected.".to_string(),
                    ErrorCode::GithubWriteUncertain => "GitHub did not confirm PR creation; inspect GitHub before retrying.".to_string(),
                    other => format!("PR creation failed ({}).", other.wire_name()),
                };
                let outcome = if error.code == ErrorCode::GithubWriteUncertain {
                    "warning"
                } else {
                    "error"
                };
                self.record("pull-requests/create", outcome, &detail);
            });
        result
    }

    /// `create` 主体（外层 record/raise 包装在调用处）。
    fn create_inner(
        &mut self,
        base: Option<&str>,
        source: Option<&str>,
        title: Option<&str>,
        body: Option<&str>,
        reviewers: Option<&Value>,
    ) -> Result<Value, BackendError> {
        let generation = self.comparison_generation;
        if !self.comparison_matches(generation, base, source)? {
            return Err(BackendError::with_message(
                ErrorCode::ComparisonStale,
                "Run a complete remote comparison before creating a PR.",
            ));
        }
        let complete = self
            .comparison
            .as_ref()
            .and_then(|comparison| comparison.get("complete"))
            .and_then(Value::as_bool)
            == Some(true);
        if !complete {
            return Err(BackendError::with_message(
                ErrorCode::ComparisonStale,
                "Run a complete remote comparison before creating a PR.",
            ));
        }
        let inspection = self.inspection.clone();
        let base_text = base.unwrap_or("");
        let source_text = source.unwrap_or("");
        let inspection_valid = inspection.as_ref().map(|inspection| {
            inspection.get("base").and_then(Value::as_str) == Some(base_text)
                && inspection.get("source").and_then(Value::as_str) == Some(source_text)
        }) == Some(true);
        if !inspection_valid {
            return Err(BackendError::with_message(
                ErrorCode::InspectionRequired,
                "Inspect for an existing PR before creating one.",
            ));
        }
        let inspection = inspection.expect("checked");
        if inspection.get("exists").and_then(Value::as_bool) == Some(true) {
            self.record(
                "pull-requests/create",
                "skipped",
                "A matching open PR already exists.",
            );
            return Ok(json!({
                "created": false,
                "existing": inspection.get("pull_request").cloned().unwrap_or(Value::Null),
            }));
        }
        let ahead_by = self
            .comparison
            .as_ref()
            .and_then(|comparison| comparison.get("ahead_by"))
            .filter(|value| value.is_i64())
            .and_then(Value::as_i64);
        if ahead_by.is_none_or(|value| value <= 0) {
            return Err(BackendError::with_message(
                ErrorCode::NoChanges,
                "The source branch has no new commits to include in a pull request.",
            ));
        }
        let empty_reviewers = json!([]);
        let reviewers_value = reviewers.unwrap_or(&empty_reviewers);
        if !reviewers_value.is_array() || reviewers_value.as_array().is_some_and(|list| list.len() > 50)
        {
            return Err(BackendError::with_message(
                ErrorCode::ReviewersUnverified,
                "Select reviewers returned by the repository-scoped search.",
            ));
        }
        let reviewer_list = reviewers_value.as_array().expect("array checked");
        let mut selected: Vec<String> = Vec::new();
        for login in reviewer_list {
            let Some(login) = login.as_str() else {
                return Err(BackendError::with_message(
                    ErrorCode::ReviewersUnverified,
                    "Select reviewers returned by the repository-scoped search.",
                ));
            };
            if !self.reviewer_candidates.contains(login) {
                return Err(BackendError::with_message(
                    ErrorCode::ReviewersUnverified,
                    "Select reviewers returned by the repository-scoped search.",
                ));
            }
            selected.push(login.to_string());
        }
        let copilot_requested = selected
            .iter()
            .any(|login| login == COPILOT_REVIEWER_ALIAS);
        if copilot_requested && !self.copilot_reviewer_available {
            return Err(BackendError::with_message(
                ErrorCode::ReviewersUnverified,
                "Search for Copilot again before requesting its review.",
            ));
        }
        let title_text = title.unwrap_or("");
        let body_text = body.unwrap_or("");
        if prtools_common::contains_secret(title_text) || prtools_common::contains_secret(body_text)
        {
            return Err(BackendError::with_message(
                ErrorCode::ContentContainsSecret,
                "Remove credential-like content before creating a PR.",
            ));
        }
        let repository = self.repository_name().expect("connected").to_string();
        let api = self.api()?;
        let regular_reviewers: Vec<String> = selected
            .into_iter()
            .filter(|login| login != COPILOT_REVIEWER_ALIAS)
            .collect();
        for login in &regular_reviewers {
            let reviewer_result = api
                .reviewers(&repository, login, None)
                .map_err(|error| self.raise_api_error(error))?;
            let assignable: BTreeSet<&str> = reviewer_result
                .get("reviewers")
                .and_then(Value::as_array)
                .map(|items| {
                    items
                        .iter()
                        .filter_map(|item| item.get("login").and_then(Value::as_str))
                        .collect()
                })
                .unwrap_or_default();
            if !assignable.contains(login.as_str()) {
                return Err(BackendError::with_message(
                    ErrorCode::ReviewerValidationFailed,
                    "Recheck the reviewer for this repository.",
                ));
            }
        }
        let base_sha = self
            .comparison
            .as_ref()
            .and_then(|comparison| comparison.get("base_sha"))
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let source_sha = self
            .comparison
            .as_ref()
            .and_then(|comparison| comparison.get("source_sha"))
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        // 写前复核（受控差异 11：替代 on_write_start 回调；单线程下等价）。
        if !self.comparison_matches(generation, base, source)? {
            return Err(BackendError::with_message(
                ErrorCode::ComparisonStale,
                "Tracking branches changed before the PR write.",
            ));
        }
        let mut result = match api.create(
            &repository,
            base_text,
            source_text,
            title_text,
            body_text,
            &regular_reviewers,
            &base_sha,
            &source_sha,
            None,
            None,
        ) {
            Ok(result) => result,
            Err(error) => {
                self.inspection = None;
                if matches!(
                    error.code,
                    ErrorCode::BranchChanged | ErrorCode::BranchNotFound | ErrorCode::ComparisonIncomplete
                ) {
                    self.assign_comparison(None);
                }
                return Err(self.raise_api_error(error));
            }
        };
        self.inspection = None;
        let session_invalidated = result
            .get("reviewers")
            .and_then(|reviewers| reviewers.get("session_invalidated"))
            .and_then(Value::as_bool)
            == Some(true);
        if session_invalidated {
            self.sign_out();
            if copilot_requested {
                result
                    .as_object_mut()
                    .expect("object")
                    .insert(
                        "copilot_review".to_string(),
                        json!({"requested": true, "confirmed": false, "error_code": "github_auth_failed"}),
                    );
            }
        } else if copilot_requested
            && result.get("created").and_then(Value::as_bool) == Some(true)
            && result.get("pull_request").is_some()
        {
            let pull_number = result
                .get("pull_request")
                .and_then(|pull| pull.get("number"))
                .filter(|value| value.is_i64())
                .and_then(Value::as_i64)
                .unwrap_or(0);
            match api.request_copilot_review(&repository, pull_number) {
                Ok(copilot_review) => {
                    result
                        .as_object_mut()
                        .expect("object")
                        .insert("copilot_review".to_string(), copilot_review);
                }
                Err(error) => {
                    if error.code == ErrorCode::GithubAuthFailed {
                        self.sign_out();
                    }
                    self.record(
                        "pull-requests/review",
                        "error",
                        &format!(
                            "Copilot review request was not confirmed ({}); inspect the PR.",
                            error.code.wire_name()
                        ),
                    );
                    result
                        .as_object_mut()
                        .expect("object")
                        .insert(
                            "copilot_review".to_string(),
                            json!({
                                "requested": true,
                                "confirmed": false,
                                "error_code": error.code.wire_name(),
                            }),
                        );
                }
            }
        }
        let created = result.get("created").and_then(Value::as_bool) == Some(true);
        self.record(
            "pull-requests/create",
            if created { "ok" } else { "skipped" },
            if created {
                "Pull request created."
            } else {
                "No pull request was created."
            },
        );
        Ok(result)
    }

    /// `_comparison_matches`（desktop_backend.py:2117-2133）的代际等价物。
    ///
    /// Python 用 `comparison is self.comparison` 对象同一性；这里用
    /// `comparison_generation`（受控差异 3，单线程下等价）。
    fn comparison_matches(
        &mut self,
        generation: u64,
        base: Option<&str>,
        source: Option<&str>,
    ) -> Result<bool, BackendError> {
        let Some(comparison) = self.comparison.clone() else {
            return Ok(false);
        };
        if self.comparison_generation != generation {
            return Ok(false);
        }
        if comparison.get("complete").and_then(Value::as_bool) != Some(true) {
            return Ok(false);
        }
        if comparison.get("repository").and_then(Value::as_str) != self.repository.as_deref() {
            return Ok(false);
        }
        let names: BTreeSet<String> =
            if comparison.get("online_only").and_then(Value::as_bool) == Some(true) {
                self.check_checkout()?;
                match &self.online_heads {
                    Some(heads) => heads.keys().cloned().collect(),
                    None => self
                        .branch_display
                        .branches
                        .iter()
                        .map(|row| row.name.clone())
                        .collect(),
                }
            } else {
                if !self.branch_fresh()? {
                    return Ok(false);
                }
                self.branches.iter().map(|row| row.name.clone()).collect()
            };
        let base_text = base.unwrap_or("");
        let source_text = source.unwrap_or("");
        Ok(comparison.get("base").and_then(Value::as_str) == Some(base_text)
            && comparison.get("source").and_then(Value::as_str) == Some(source_text)
            && names.contains(base_text)
            && names.contains(source_text)
            && base_text != source_text
            && sha_ok(comparison.get("base_sha").and_then(Value::as_str))
            && sha_ok(comparison.get("source_sha").and_then(Value::as_str)))
    }

    /// 赋值比较结果并推进代际（Python 的对象同一性由代际承载）。
    fn assign_comparison(&mut self, value: Option<Value>) {
        self.comparison = value;
        self.comparison_generation += 1;
    }
}

/// `[0-9a-fA-F]{40}`（desktop_backend.py:1194）。
fn is_hex40(value: &str) -> bool {
    value.len() == 40 && value.bytes().all(|b| b.is_ascii_hexdigit())
}
