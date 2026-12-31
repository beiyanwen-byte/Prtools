//! 设置动作（desktop_backend.py:2019-2115）：`load_settings` /
//! `remember_branch_selection` / `save_settings` / `remember_local_repository_path`。
//!
//! 偏好存储复用 [`prtools_secure::preferences`]（严格 JSON、secret 字段拒绝、
//! 进程/跨进程锁、原子替换）；本模块只做会话编排与字段门槛。

use prtools_proto::{BackendError, ErrorCode};
use serde_json::{json, Value};

use crate::DesktopBackend;

/// 偏好错误 → 后端错误（Python `DesktopBackendError(error.code, str(error))`）。
fn preferences_error(error: &prtools_secure::preferences::PreferencesError) -> BackendError {
    BackendError::with_dynamic(error.code, error.message())
}

impl DesktopBackend {
    /// `load_settings`（desktop_backend.py:2019-2034）。
    pub fn load_settings(&self) -> Result<Value, BackendError> {
        let settings = match prtools_secure::preferences::read_preferences(self.preferences_path()) {
            Ok(settings) => settings,
            Err(error) => {
                if error.code == ErrorCode::GithubAppUnconfigured {
                    return Ok(json!({
                        "draft": {},
                        "branch_selection": null,
                        "reviewer_selection": null,
                        "tag_rules": {},
                    }));
                }
                return Err(preferences_error(&error));
            }
        };
        let draft = settings
            .get("desktop_pr_workflow")
            .filter(|value| value.is_object())
            .cloned()
            .unwrap_or_else(|| json!({}));
        let selection = self.matching_selection(&settings, "desktop_branch_selections");
        let reviewer_selection =
            self.matching_selection(&settings, "desktop_reviewer_selections");
        Ok(json!({
            "draft": draft,
            "branch_selection": selection,
            "reviewer_selection": reviewer_selection,
            "tag_rules": settings.get("desktop_tag_rules").cloned().unwrap_or_else(|| json!({})),
        }))
    }

    /// 当前仓库匹配的 selection 条目（`self.repository` 为 None 时恒为 None）。
    fn matching_selection(&self, settings: &Value, key: &str) -> Value {
        let Some(repository) = &self.repository else {
            return Value::Null;
        };
        let folded = repository.to_lowercase();
        settings
            .get(key)
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .find(|item| {
                item.get("repository")
                    .and_then(Value::as_str)
                    .map(|value| value.to_lowercase() == folded)
                    .unwrap_or(false)
            })
            .cloned()
            .unwrap_or(Value::Null)
    }

    /// `remember_branch_selection`（desktop_backend.py:2036-2054）。
    pub fn remember_branch_selection(
        &mut self,
        base: Option<&str>,
        source: Option<&str>,
    ) -> Result<Value, BackendError> {
        if self.repository.is_none() || !self.branch_fresh()? {
            return Err(BackendError::with_message(
                ErrorCode::FetchRequired,
                "Fetch the selected repository before saving its branches.",
            ));
        }
        let names: std::collections::BTreeSet<&str> =
            self.branches.iter().map(|row| row.name.as_str()).collect();
        for branch in [base, source] {
            let Some(branch) = branch else {
                return Err(BackendError::with_message(
                    ErrorCode::BranchUnverified,
                    "Choose branches from the fetched origin refs.",
                ));
            };
            // 空字符串跳过 branch_valid/归属校验（Python `branch and (...)`）。
            if !branch.is_empty()
                && (!prtools_github::validate::branch_valid(branch) || !names.contains(branch))
            {
                return Err(BackendError::with_message(
                    ErrorCode::BranchUnverified,
                    "Choose branches from the fetched origin refs.",
                ));
            }
            if prtools_common::contains_secret(branch) {
                return Err(BackendError::with_message(
                    ErrorCode::PreferencesInvalid,
                    "A branch name contains credential-like content and was not saved.",
                ));
            }
        }
        let repository = self.repository.clone().expect("checked");
        let selection = json!({
            "repository": repository,
            "base_branch": base.unwrap_or(""),
            "source_branch": source.unwrap_or(""),
        });
        let changes = json!({"desktop_branch_selections": [selection]});
        if let Err(error) = prtools_secure::preferences::save_preferences(
            &changes,
            self.preferences_path(),
            true,
            false,
        ) {
            self.record(
                "settings/branches",
                "warning",
                "Could not save the selected branches.",
            );
            return Err(preferences_error(&error));
        }
        self.record(
            "settings/branches",
            "ok",
            "Selected branches saved locally for this repository.",
        );
        Ok(json!({"saved": true}))
    }

    /// `save_settings`（desktop_backend.py:2056-2093）。
    pub fn save_settings(&mut self, draft: Option<&Value>) -> Result<Value, BackendError> {
        let Some(draft) = draft.filter(|value| value.is_object()) else {
            return Err(BackendError::with_message(
                ErrorCode::PreferencesInvalid,
                "The saved PR settings are invalid.",
            ));
        };
        let allowed = [
            "repository",
            "base_branch",
            "source_branch",
            "title",
            "body",
            "reviewers",
            "local_repository_path",
        ];
        if let Some(object) = draft.as_object() {
            if object.keys().any(|key| !allowed.contains(&key.as_str())) {
                return Err(BackendError::with_message(
                    ErrorCode::PreferencesInvalid,
                    "The saved PR settings contain unsupported fields.",
                ));
            }
        }
        // 文本字段：存在时必须为字符串且不超过上限（字符数）。
        for (key, limit) in [
            ("repository", 200usize),
            ("base_branch", 255),
            ("source_branch", 255),
            ("title", 256),
            ("body", 60000),
            ("local_repository_path", 4096),
        ] {
            if let Some(value) = draft.get(key) {
                let valid = value
                    .as_str()
                    .map(|text| text.chars().count() <= limit)
                    .unwrap_or(false);
                if !valid {
                    return Err(BackendError::with_message(
                        ErrorCode::PreferencesInvalid,
                        "The saved PR settings contain invalid values.",
                    ));
                }
            }
        }
        // reviewers：缺省 []；存在时必须为 ≤50 元素的字符串数组（每个 ≤39）。
        let empty_reviewers = json!([]);
        let reviewers = draft.get("reviewers").unwrap_or(&empty_reviewers);
        if !reviewers.is_array() || reviewers.as_array().is_some_and(|list| list.len() > 50) {
            return Err(BackendError::with_message(
                ErrorCode::PreferencesInvalid,
                "The saved PR settings contain invalid values.",
            ));
        }
        if let Some(list) = reviewers.as_array() {
            for login in list {
                let valid = login
                    .as_str()
                    .map(|text| text.chars().count() <= 39)
                    .unwrap_or(false);
                if !valid {
                    return Err(BackendError::with_message(
                        ErrorCode::PreferencesInvalid,
                        "The saved PR settings contain invalid values.",
                    ));
                }
            }
        }
        let title = draft.get("title").and_then(Value::as_str).unwrap_or("");
        let body = draft.get("body").and_then(Value::as_str).unwrap_or("");
        if prtools_common::contains_secret(title) || prtools_common::contains_secret(body) {
            return Err(BackendError::with_message(
                ErrorCode::ContentContainsSecret,
                "Remove credential-like content before saving the draft.",
            ));
        }
        let repository_field = draft.get("repository").and_then(Value::as_str).unwrap_or("");
        let connected = self.repository.as_deref();
        let repository_matches = connected.map(|repository| {
            repository.to_lowercase() == repository_field.to_lowercase()
        }) == Some(true);
        if connected.is_none() || !repository_matches {
            return Err(BackendError::with_message(
                ErrorCode::RepositoryUnverified,
                "Connect the draft's repository before saving its reviewers.",
            ));
        }
        let repository = connected.expect("checked").to_string();
        let reviewer_selection = json!({
            "repository": repository,
            "reviewers": reviewers,
        });
        let changes = json!({
            "desktop_pr_workflow": draft,
            "desktop_reviewer_selections": [reviewer_selection],
        });
        prtools_secure::preferences::save_preferences(
            &changes,
            self.preferences_path(),
            true,
            false,
        )
        .map_err(|error| preferences_error(&error))?;
        let saved = prtools_secure::preferences::read_preferences(self.preferences_path())
            .map_err(|error| preferences_error(&error))?;
        let saved_reviewers = self.matching_selection(&saved, "desktop_reviewer_selections");
        self.record(
            "settings/save",
            "ok",
            "Local PR settings and repository reviewers saved without credentials.",
        );
        Ok(json!({
            "draft": saved.get("desktop_pr_workflow").cloned().unwrap_or_else(|| json!({})),
            "reviewer_selection": saved_reviewers,
        }))
    }

    /// `remember_local_repository_path`（desktop_backend.py:2095-2115）。
    pub fn remember_local_repository_path(&mut self, path: &str) -> Result<Value, BackendError> {
        if path.trim().is_empty() || path.chars().count() > 4096 {
            return Err(BackendError::with_message(
                ErrorCode::PreferencesInvalid,
                "The selected local directory path is invalid.",
            ));
        }
        let preferences_path = self.preferences_path().to_path_buf();
        let settings = match prtools_secure::preferences::read_preferences(&preferences_path) {
            Ok(settings) => settings,
            Err(error) => {
                if error.code != ErrorCode::GithubAppUnconfigured {
                    return Err(preferences_error(&error));
                }
                json!({})
            }
        };
        let mut workflow = settings
            .get("desktop_pr_workflow")
            .filter(|value| value.is_object())
            .cloned()
            .unwrap_or_else(|| json!({}));
        workflow
            .as_object_mut()
            .expect("object")
            .insert("local_repository_path".to_string(), json!(path));
        let changes = json!({"desktop_pr_workflow": workflow});
        prtools_secure::preferences::save_preferences(
            &changes,
            &preferences_path,
            true,
            false,
        )
        .map_err(|error| preferences_error(&error))?;
        self.record(
            "settings/save",
            "ok",
            "Last selected directory saved locally.",
        );
        Ok(json!({"saved": true}))
    }
}
