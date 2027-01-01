//! 分支动作（desktop_backend.py:719-738 `load_branches`、1371-1383
//! `list_origin_branches`）。

use std::collections::BTreeMap;
use std::time::Duration;

use prtools_gitops::refs::{
    branch_names_case_insensitive, branch_rows, direct, plan_case_insensitive_branches, HEADS,
};
use prtools_proto::{BackendError, ErrorCode, MAX_RESPONSE_CHARS};
use serde_json::{json, Value};

use crate::support;
use crate::{session_lost, DesktopBackend, Require};

impl DesktopBackend {
    /// `load_branches`（desktop_backend.py:719-738）。
    pub fn load_branches(&mut self) -> Result<Value, BackendError> {
        if self.freeze_branches {
            self.check_checkout()?;
            return Ok(self.branch_display_json(None));
        }
        let heads = match self.observe(Require::Branches) {
            Ok((Some(heads), _)) => heads,
            // require=Branches 成功时 heads 必为 Some；此臂不可达（编译器穷尽性）。
            Ok((None, _)) => {
                return Ok(json!({"branches": [], "cache_state": "unavailable"}));
            }
            Err(error) => {
                if session_lost(&error) {
                    return Err(error);
                }
                return Ok(json!({"branches": [], "cache_state": "unavailable"}));
            }
        };
        let direct_map = direct(&heads, HEADS);
        let rows = branch_rows(&direct_map);
        let prefix = support::bounded_prefix(&rows, (MAX_RESPONSE_CHARS - 1024) as isize);
        let cache_state = if rows.len() != prefix.len() {
            "partial"
        } else if !rows.is_empty() || self.fetched {
            "readable"
        } else {
            "missing"
        };
        let files = self.workflow_files_for(&direct_map);
        self.branch_display = crate::BranchDisplay {
            branches: prefix.clone(),
            cache_state: cache_state.to_string(),
            workflow_files: Some(files.clone()),
        };
        if files.len() == 1 {
            if let Some(repository) = self.repository.clone() {
                let key = (repository, files[0].clone());
                if let Some(preview) = self.workflow_previews.get(&key) {
                    let candidate = self.branch_display_json(Some(&json!({
                        "runs": preview.runs,
                        "time": preview.time,
                    })));
                    if support::response_fits(&candidate) {
                        return Ok(candidate);
                    }
                }
            }
        }
        Ok(self.branch_display_json(None))
    }

    /// `_branch_display` 的 JSON 形态（初始形态无 `workflow_files` 键）。
    pub(crate) fn branch_display_json(&self, preview: Option<&Value>) -> Value {
        let mut map = serde_json::Map::new();
        map.insert("branches".to_string(), json!(self.branch_display.branches));
        map.insert(
            "cache_state".to_string(),
            json!(self.branch_display.cache_state),
        );
        map.insert(
            "branch_count".to_string(),
            json!(self.branch_display.branches.len()),
        );
        map.insert(
            "cache_hit".to_string(),
            json!(self.branch_display.cache_state == "readable" || self.branch_display.cache_state == "partial"),
        );
        if let Some(files) = &self.branch_display.workflow_files {
            map.insert("workflow_files".to_string(), json!(files));
        }
        if let Some(preview) = preview {
            map.insert("preview".to_string(), preview.clone());
        }
        Value::Object(map)
    }

    /// `list_origin_branches`（desktop_backend.py:1371-1383）。
    pub fn list_origin_branches(&mut self) -> Result<Value, BackendError> {
        self.check_checkout()?;
        let runner = self.repo_runner();
        let credential = self.manual_credential();
        let output = prtools_gitops::fetch::fetch_output(
            &runner,
            &["ls-remote", "--heads", "origin"],
            Duration::from_secs(30),
            credential.as_ref(),
        )?;
        self.check_checkout()?;
        let lines: Vec<&str> = if output.is_empty() {
            Vec::new()
        } else {
            output.split('\n').collect()
        };
        let mut online_heads = prtools_gitops::remote::read_origin_heads(&lines)?;
        if branch_names_case_insensitive(&runner)? {
            let local_heads: BTreeMap<String, String> = if self.fetched {
                self.branches
                    .iter()
                    .map(|row| (row.name.clone(), row.sha.clone()))
                    .collect()
            } else {
                BTreeMap::new()
            };
            let plan = match plan_case_insensitive_branches(&local_heads, &online_heads) {
                Ok(plan) => plan,
                Err(error) if error.code == ErrorCode::GitRefCaseConflict => {
                    return Err(BackendError::with_message(
                        ErrorCode::GitRefCaseConflict,
                        crate::fetching::CASE_CONFLICT_MESSAGE,
                    ));
                }
                Err(error) => return Err(error),
            };
            online_heads = plan.remote_heads;
        }
        self.online_heads = Some(online_heads.clone());
        let mut names: Vec<String> = online_heads.keys().cloned().collect();
        names.sort_by(|a, b| {
            a.to_lowercase()
                .cmp(&b.to_lowercase())
                .then_with(|| a.cmp(b))
        });
        if !support::response_fits(&json!(names)) {
            return Err(BackendError::with_message(
                ErrorCode::ResponseTooLarge,
                "Too many remote branches to display.",
            ));
        }
        if self.fetched {
            let fetched: BTreeMap<String, String> = self
                .branches
                .iter()
                .map(|row| (row.name.clone(), row.sha.clone()))
                .collect();
            if fetched != online_heads {
                self.invalidate_branches();
            }
        }
        self.record(
            "branches/list",
            "ok",
            &format!("Read {} branch names from origin.", names.len()),
        );
        Ok(json!({
            "origin_branches": names.clone(),
            "origin_branch_count": names.len(),
            "cache_hit": false,
            "branches_fresh": self.fetched,
        }))
    }
}
