//! G1b 流测试：分支选择器（搜索/建议/确认/自动保存）+ 远程 Compare + Changes 文件树
//! + Commits 列表/详情 + Fetch Activity。
//!
//! 镜像 Python `prtools/tests/test_desktop_gui.py` 的相关用例，全部离线、
//! 不启动真实窗口/线程：fake backend + 同步驱动状态机。
//!
//! 对应 Python 测试：
//! - Commits 页初始分割：:327-338；
//! - Base/Source 搜索大小写不敏感：:340-361；
//! - 可编辑选择器必须显式确认：:363-395；
//! - 建议列表随输入更新/键盘/点击选中/取消：:397-445；
//! - 仅 `origin/` 前缀才算已选：:447-456；
//! - 记住的分支恢复不混入无关草稿 / 缺失留空：:526-564；
//! - 分支选择自动保存 / 保存失败警告且不自动 compare：:566-625；
//! - Fetch 不自动 compare / 手动 compare 后 inspect：:1412-1475；
//! - compare 失败使旧结果失效：:1477-1510；
//! - 文件树目录分组/展开/合计 + 同名不同目录 patch + 三类分组：:1512-1641；
//! - Source commit 列表与详情 / commits 分组与 base-only 详情：:1585-1609、:1643-1675；
//! - Fetch Activity 显示 changed branches：:1677-1691；
//! - 在线比较可 inspect/create 而不 fetch：:3172-3204。

use std::sync::Mutex;

use prtools_gui::app_state::{
    classify_compared_file, AppState, BranchField, ConnectSuccess, Job, Page, RepoInfo,
    FILE_GROUP_BASE_ONLY, FILE_GROUP_BOTH, FILE_GROUP_ORDER, FILE_GROUP_SOURCE_ONLY,
};
use prtools_gui::backend_api::{execute_job, GuiBackend};
use prtools_gui::ipc::ClientError;
use serde_json::{json, Value};

fn tag_view(branches: &[Value]) -> Value {
    json!({
        "snapshot": "synthetic",
        "branches": branches,
        "tags": [],
        "cache_state": "readable",
        "tags_fresh": false,
        "limited": false,
        "workflow_stale": false,
    })
}

fn branch_fetch(branches: &[Value], include_tags: bool) -> Value {
    let mut fetch = json!({
        "branches": branches,
        "count": branches.len(),
        "added": 0,
        "updated": 0,
        "tags_fresh": include_tags,
        "workflow_files": ["build-and-deploy.yaml"],
    });
    if include_tags {
        fetch["tags_count"] = json!(1);
    }
    fetch
}

fn branch_items(names: &[&str]) -> Vec<Value> {
    names
        .iter()
        .enumerate()
        .map(|(index, name)| {
            json!({
                "name": name,
                "sha": format!("{:040}", index + 1),
            })
        })
        .collect()
}

fn sha(prefix: &str) -> String {
    let mut value = String::from(prefix);
    while value.len() < 40 {
        value.push_str("0123456789abcdef");
    }
    value.truncate(40);
    value
}

/// Python `StubBackend.comparison`（test_desktop_gui.py:211-217）。
fn base_comparison() -> Value {
    json!({
        "repository": "owner/repo",
        "base": "main",
        "source": "feature",
        "base_sha": sha("a"),
        "source_sha": sha("b"),
        "status": "ahead",
        "ahead_by": 1,
        "behind_by": 0,
        "complete": true,
        "files": [],
        "commits": [],
        "default_title": "Synthetic title",
        "default_body": "Synthetic body",
    })
}

#[derive(Debug, Clone, PartialEq)]
struct SavedSelectionCall {
    base: String,
    source: String,
}

struct FakeInner {
    calls: Vec<String>,
    compare_calls: Vec<(String, String)>,
    inspect_calls: Vec<(String, String)>,
    branch_save_calls: Vec<SavedSelectionCall>,
    commit_detail_calls: Vec<String>,
    comparison: Value,
    compare_error: Option<ClientError>,
    branch_save_error: Option<ClientError>,
    fetch_result: Value,
    origin_branches: Vec<String>,
    origin_branches_fresh: bool,
}

struct FakeBackend {
    inner: Mutex<FakeInner>,
}

impl FakeBackend {
    fn new() -> Self {
        Self {
            inner: Mutex::new(FakeInner {
                calls: Vec::new(),
                compare_calls: Vec::new(),
                inspect_calls: Vec::new(),
                branch_save_calls: Vec::new(),
                commit_detail_calls: Vec::new(),
                comparison: base_comparison(),
                compare_error: None,
                branch_save_error: None,
                fetch_result: branch_fetch(&branch_items(&[]), false),
                origin_branches: Vec::new(),
                origin_branches_fresh: true,
            }),
        }
    }

    fn configure<T>(&self, update: impl FnOnce(&mut FakeInner) -> T) -> T {
        let mut inner = self.inner.lock().unwrap();
        update(&mut inner)
    }

    fn calls(&self) -> Vec<String> {
        self.inner.lock().unwrap().calls.clone()
    }

    fn compare_calls(&self) -> Vec<(String, String)> {
        self.inner.lock().unwrap().compare_calls.clone()
    }

    fn inspect_calls(&self) -> Vec<(String, String)> {
        self.inner.lock().unwrap().inspect_calls.clone()
    }

    fn branch_save_calls(&self) -> Vec<SavedSelectionCall> {
        self.inner.lock().unwrap().branch_save_calls.clone()
    }

    fn commit_detail_calls(&self) -> Vec<String> {
        self.inner.lock().unwrap().commit_detail_calls.clone()
    }
}

impl GuiBackend for FakeBackend {
    fn describe_repository(&self, _path: &str) -> Result<Value, ClientError> {
        self.configure(|inner| {
            inner.calls.push("describe_repository".to_string());
            Ok(json!({}))
        })
    }

    fn connect_repository(
        &self,
        _path: &str,
        _token: Option<&str>,
        _expected_repository: Option<&str>,
        _auto_saved: bool,
    ) -> Result<Value, ClientError> {
        self.configure(|inner| {
            inner.calls.push("connect_repository".to_string());
            Ok(json!({
                "repository": "owner/repo",
                "login": "synthetic-user",
                "private": false,
                "origin_url": "git@github.com:owner/repo.git",
            }))
        })
    }

    fn connect_saved_repository(
        &self,
        _path: &str,
        _expected_repository: Option<&str>,
    ) -> Result<Value, ClientError> {
        self.configure(|inner| {
            inner.calls.push("connect_saved_repository".to_string());
            Ok(json!({}))
        })
    }

    fn save_repository_credential(&self) -> Result<Value, ClientError> {
        self.configure(|inner| {
            inner.calls.push("save_repository_credential".to_string());
            Ok(json!({"saved": true}))
        })
    }

    fn load_branches(&self, _cached: bool) -> Result<Value, ClientError> {
        self.configure(|inner| {
            inner.calls.push("load_branches".to_string());
            Ok(json!({"branches": [], "cache_state": "missing"}))
        })
    }

    fn list_branch_tags(&self, _sync: bool) -> Result<Value, ClientError> {
        self.configure(|inner| {
            inner.calls.push("list_branch_tags".to_string());
            Ok(tag_view(&[]))
        })
    }

    fn list_origin_branches(&self) -> Result<Value, ClientError> {
        self.configure(|inner| {
            inner.calls.push("list_origin_branches".to_string());
            Ok(json!({
                "origin_branches": inner.origin_branches.clone(),
                "branches_fresh": inner.origin_branches_fresh,
            }))
        })
    }

    fn fetch_remote(&self, _include_tags: bool) -> Result<Value, ClientError> {
        self.configure(|inner| {
            inner.calls.push("fetch_remote".to_string());
            Ok(inner.fetch_result.clone())
        })
    }

    fn compare(&self, base: &str, source: &str) -> Result<Value, ClientError> {
        let mut inner = self.inner.lock().unwrap();
        inner.calls.push("compare".to_string());
        inner.compare_calls.push((base.to_string(), source.to_string()));
        if let Some(error) = inner.compare_error.clone() {
            return Err(error);
        }
        let mut result = inner.comparison.clone();
        if let Some(map) = result.as_object_mut() {
            map.insert("base".to_string(), json!(base));
            map.insert("source".to_string(), json!(source));
        }
        Ok(result)
    }

    fn inspect(&self, base: &str, source: &str) -> Result<Value, ClientError> {
        let mut inner = self.inner.lock().unwrap();
        inner.calls.push("inspect".to_string());
        inner.inspect_calls.push((base.to_string(), source.to_string()));
        Ok(json!({"exists": false, "pull_request": null}))
    }

    fn remember_branch_selection(&self, base: &str, source: &str) -> Result<Value, ClientError> {
        let mut inner = self.inner.lock().unwrap();
        inner.calls.push("remember_branch_selection".to_string());
        inner.branch_save_calls.push(SavedSelectionCall {
            base: base.to_string(),
            source: source.to_string(),
        });
        if let Some(error) = inner.branch_save_error.clone() {
            return Err(error);
        }
        Ok(json!({"saved": true}))
    }

    fn source_commit_detail(&self, sha: &str) -> Result<Value, ClientError> {
        let mut inner = self.inner.lock().unwrap();
        inner.calls.push("source_commit_detail".to_string());
        inner.commit_detail_calls.push(sha.to_string());
        Ok(json!({
            "sha": sha,
            "message": "Synthetic title\n\nFull message body",
            "truncated": false,
        }))
    }

    fn load_settings(&self) -> Result<Value, ClientError> {
        self.configure(|inner| {
            inner.calls.push("load_settings".to_string());
            Ok(json!({"draft": {}, "tag_rules": {}}))
        })
    }

    fn save_settings(&self, _draft: Value) -> Result<Value, ClientError> {
        self.configure(|inner| {
            inner.calls.push("save_settings".to_string());
            Ok(json!({"saved": true}))
        })
    }

    fn activity(&self) -> Result<Value, ClientError> {
        self.configure(|inner| {
            inner.calls.push("activity".to_string());
            Ok(json!({"records": []}))
        })
    }

    fn remember_local_repository_path(&self, _path: &str) -> Result<Value, ClientError> {
        self.configure(|inner| {
            inner.calls.push("remember_local_repository_path".to_string());
            Ok(json!({}))
        })
    }

    fn release_repository(&self) {
        self.configure(|inner| inner.calls.push("release_repository".to_string()));
    }

    fn sign_out(&self) {
        self.configure(|inner| inner.calls.push("sign_out".to_string()));
    }

    fn close(&self) {
        self.configure(|inner| inner.calls.push("close".to_string()));
    }
}

/// 同步驱动：执行当前任务并把结果送回状态机，直到没有后续任务。
fn run_jobs(backend: &FakeBackend, state: &mut AppState, next: impl Into<Option<Job>>) {
    let mut next: Option<Job> = next.into();
    let mut guard = 0;
    while let Some(job) = next {
        guard += 1;
        assert!(guard < 50, "job loop did not terminate");
        let result = execute_job(backend, &job);
        next = state.complete_job(result);
    }
}

/// Python `deliver_connection`（test_desktop_gui.py:135-138）。
fn deliver_connection(
    state: &mut AppState,
    info: Value,
    branches: &[Value],
    draft: Value,
    selection: Value,
) {
    let workflow_files = info
        .get("workflow_files")
        .cloned()
        .unwrap_or_else(|| json!(["build-and-deploy.yaml"]));
    let settings = json!({
        "draft": draft,
        "branch_selection": selection,
        "tag_rules": {},
    });
    let _ = state.connected(ConnectSuccess {
        info: RepoInfo::from_value(&info),
        branches: json!({
            "branches": branches,
            "cache_state": "readable",
            "workflow_files": workflow_files,
        }),
        tags: tag_view(branches),
        settings,
    });
}

fn worktree_repo() -> RepoInfo {
    RepoInfo {
        repository: "owner/repo".to_string(),
        workflow_files: vec!["build-and-deploy.yaml".to_string()],
        ..RepoInfo::default()
    }
}

fn connected_state(branch_names: &[&str]) -> AppState {
    let mut state = AppState::new();
    state.repo_info = Some(worktree_repo());
    state.remote_fresh = true;
    state.remote_branches = branch_names.iter().map(|name| name.to_string()).collect();
    state
}

fn select_branch(state: &mut AppState, field: BranchField, value: &str) {
    state.set_branch_selected(field, value);
}

// ---- 1. Commits 页初始分割 ---------------------------------------------

#[test]
fn commit_page_initial_split_has_list_and_detail_regions() {
    // Python :327-338 校验 Tk 分割窗格 sash/高度；headless 等价物为 Page::Commits 的
    // 初始状态：空提交列表 + 空详情视图 + 提示文案。
    let state = AppState::new();
    assert_eq!(state.selected_page, Page::Workflow);
    assert_eq!(Page::from_index(4), Page::Commits);
    assert!(state.commit_groups.is_empty());
    assert!(state.commit_rows.is_empty());
    assert_eq!(state.commit_view, "");
    assert_eq!(
        state.commit_summary,
        "Fetch origin and compare remote branches to view source history."
    );
    // 进入 Commits 页后两个区域均存在可渲染状态（列表分组 + 详情文本）。
    let mut state = state;
    state.selected_page = Page::Commits;
    let _ = state.compared(&json!({
        "repository": "owner/repo",
        "base": "main",
        "source": "feature",
        "status": "ahead",
        "ahead_by": 1,
        "behind_by": 0,
        "complete": false,
        "files": [],
        "source_commits": [{
            "sha": sha("a"),
            "authored_at": "2026-01-03T00:00:00+00:00",
            "author": "History Author",
            "subject": "History",
        }],
    }));
    assert_eq!(state.selected_page, Page::Commits);
    let history = state
        .commit_groups
        .iter()
        .find(|group| group.key == "history")
        .expect("history group");
    assert_eq!(history.rows.len(), 1);
    assert_eq!(
        state.commit_view,
        "选择提交查看完整说明 / Select a commit to view its message"
    );
}

// ---- 2. Base/Source 搜索大小写不敏感 -----------------------------------

#[test]
fn base_and_source_search_filter_remote_branches_case_insensitively() {
    // Python :340-361。
    let mut state = AppState::new();
    state.remote_branches = ["main", "release-example", "feature/example_developing", "feature/payment"]
        .iter()
        .map(|name| name.to_string())
        .collect();
    state.filter_branch_options();
    assert_eq!(state.base_search_count, "4/4");
    assert_eq!(state.source_search_count, "4/4");

    state.edit_branch_search(BranchField::Base, "RELEASE-EXAMPLE");
    assert_eq!(state.base_suggestions, vec!["origin/release-example".to_string()]);
    assert_eq!(state.base_search_count, "1/4");
    let source_values: Vec<String> = state.source_suggestions.clone();
    assert_eq!(
        source_values,
        vec![
            "origin/main".to_string(),
            "origin/release-example".to_string(),
            "origin/feature/example_developing".to_string(),
            "origin/feature/payment".to_string(),
        ]
    );

    state.edit_branch_search(BranchField::Source, "EXAMPLE_DEVELOPING");
    assert_eq!(
        state.source_suggestions,
        vec!["origin/feature/example_developing".to_string()]
    );
    assert_eq!(state.source_search_count, "1/4");

    state.edit_branch_search(BranchField::Base, "");
    assert_eq!(state.base_suggestions.len(), 4);
}

// ---- 3. 可编辑选择器必须显式确认 ---------------------------------------

#[test]
fn editable_branch_picker_requires_an_explicit_selection() {
    // Python :363-395。
    let backend = FakeBackend::new();
    let mut state = AppState::new();
    state.repo_info = Some(worktree_repo());
    state.remote_fresh = true;
    state.remote_branches = ["main", "feature/example", "feature/other", "release-example"]
        .iter()
        .map(|name| name.to_string())
        .collect();
    state.set_branch_selected(BranchField::Base, "origin/main");
    state.set_branch_selected(BranchField::Source, "origin/feature/example");
    assert_eq!(state.source_search_count, "4/4");
    assert!(state.can_compare());

    // 输入筛选文本：建议更新、原选中值不变、Compare 禁用（输入未确认）。
    state.edit_branch_search(BranchField::Source, "feature/");
    assert_eq!(state.source_search_count, "2/4");
    assert_eq!(state.source, "origin/feature/example");
    assert!(!state.can_compare());

    // 确认："feature/" 命中 2 个分支，不是唯一匹配，不触发保存/选择变化。
    assert!(state.accept_branch_input(BranchField::Source).is_none());
    assert_eq!(state.source, "origin/feature/example");
    assert!(backend.branch_save_calls().is_empty());
    assert!(state.branch_input_pending());

    // 取消：恢复搜索框为已选值。
    state.cancel_branch_input(BranchField::Source);
    assert_eq!(state.source_search, "origin/feature/example");
    assert!(state.can_compare());
    assert!(state.branch_suggestion_field.is_none());

    // 精确匹配（大小写不敏感）→ 确认后触发一次保存。
    state.edit_branch_search(BranchField::Source, "RELEASE-EX");
    let job = state.accept_branch_input(BranchField::Source);
    assert_eq!(state.source, "origin/release-example");
    assert_eq!(state.source_search, "origin/release-example");
    assert_eq!(state.source_search_count, "4/4");
    run_jobs(&backend, &mut state, job);
    assert_eq!(
        backend.branch_save_calls(),
        vec![SavedSelectionCall {
            base: "main".to_string(),
            source: "release-example".to_string(),
        }]
    );
}

// ---- 4. 建议列表随输入更新 / 键盘 / 点击 / 取消 ------------------------

#[test]
fn branch_suggestions_open_and_update_while_the_picker_keeps_focus() {
    // Python :397-445。
    let backend = FakeBackend::new();
    let mut state = AppState::new();
    state.repo_info = Some(worktree_repo());
    state.remote_branches = ["main", "feature-one", "feature-two"]
        .iter()
        .map(|name| name.to_string())
        .collect();
    state.set_branch_selected(BranchField::Base, "origin/main");
    state.filter_branch_options();
    state.remote_fresh = true;

    // 聚焦 Source 并输入：建议列表展开，仅匹配 feature-two，选中值仍为空。
    state.set_branch_focus(Some(BranchField::Source));
    state.edit_branch_search(BranchField::Source, "feature-t");
    assert!(state.branch_suggestions_open());
    assert_eq!(
        state.branch_suggestion_values,
        vec!["origin/feature-two".to_string()]
    );
    assert_eq!(state.focused_branch_field, Some(BranchField::Source));
    assert_eq!(state.source, "");

    // 退格回到 "feature-" → 两个建议。
    state.edit_branch_search(BranchField::Source, "feature-");
    assert_eq!(
        state.branch_suggestion_values,
        vec![
            "origin/feature-one".to_string(),
            "origin/feature-two".to_string()
        ]
    );
    assert_eq!(state.focused_branch_field, Some(BranchField::Source));
    assert_eq!(state.branch_suggestion_selected, None);

    // Down 选中第一项后确认 → 选择 feature-one，建议关闭。
    assert!(state.move_branch_suggestion(BranchField::Source, 1));
    assert_eq!(state.branch_suggestion_selected, Some(0));
    let job = state.accept_branch_input(BranchField::Source);
    assert_eq!(state.source, "origin/feature-one");
    assert!(!state.branch_suggestions_open());
    run_jobs(&backend, &mut state, job);

    // 无匹配 → 建议关闭。
    state.set_branch_focus(Some(BranchField::Source));
    state.edit_branch_search(BranchField::Source, "no-match");
    assert!(!state.branch_suggestions_open());

    // 清空 → 3 个建议；点击第 3 项 → 选择 feature-two，建议关闭。
    state.edit_branch_search(BranchField::Source, "");
    assert!(state.branch_suggestions_open());
    assert_eq!(state.branch_suggestion_values.len(), 3);
    let job = state.click_branch_suggestion(2);
    assert_eq!(state.source, "origin/feature-two");
    assert!(!state.branch_suggestions_open());
    run_jobs(&backend, &mut state, job);
    assert_eq!(
        backend.branch_save_calls(),
        vec![
            SavedSelectionCall {
                base: "main".to_string(),
                source: "feature-one".to_string(),
            },
            SavedSelectionCall {
                base: "main".to_string(),
                source: "feature-two".to_string(),
            },
        ]
    );
}

// ---- 5. 仅 origin/ 前缀才算已选 ----------------------------------------

#[test]
fn api_branch_value_is_unprefixed_only_after_remote_selection() {
    // Python :447-456。
    assert_eq!(
        AppState::selected_remote_branch("origin/release-example"),
        "release-example"
    );
    assert_eq!(AppState::selected_remote_branch("feature/local-only"), "");
    assert_eq!(AppState::selected_remote_branch(""), "");
}

// ---- 6. 记住的分支恢复不混入无关草稿 -----------------------------------

#[test]
fn remembered_repository_branches_restore_without_reusing_unrelated_draft() {
    // Python :526-545。
    let backend = FakeBackend::new();
    let mut state = AppState::new();
    let info = json!({
        "repository": "owner/repo",
        "login": "synthetic-user",
        "private": true,
        "current_branch": "feature",
    });
    let branches = branch_items(&["main", "feature", "dev"]);
    let draft = json!({
        "repository": "owner/repo",
        "base_branch": "main",
        "source_branch": "feature",
        "title": "Old title",
        "body": "Old body",
        "reviewers": ["old-reviewer"],
    });
    // `OWNER/REPO` 大小写不同仍视为同仓库。
    let selection = json!({
        "repository": "OWNER/REPO",
        "base_branch": "dev",
        "source_branch": "feature",
    });
    deliver_connection(&mut state, info, &branches, draft, selection);
    assert_eq!(state.base, "origin/dev");
    assert_eq!(state.source, "origin/feature");
    assert_eq!(state.title, "");
    assert_eq!(state.selected_reviewers, vec!["copilot".to_string()]);
    assert!(backend.compare_calls().is_empty());
    // 连接后尚未 Fetch：Compare 按钮处于「在线比较」状态，不自动触发比较。
    assert!(state.can_compare());
    assert_eq!(state.compare_button_text(), "在线比较 / Compare");
}

#[test]
fn missing_remembered_branch_is_left_blank_not_replaced() {
    // Python :547-564。
    let backend = FakeBackend::new();
    let mut state = AppState::new();
    let info = json!({
        "repository": "owner/repo",
        "login": "synthetic-user",
        "private": true,
        "current_branch": "feature",
    });
    let branches = branch_items(&["feature"]);
    let selection = json!({
        "repository": "owner/repo",
        "base_branch": "removed",
        "source_branch": "feature",
    });
    deliver_connection(&mut state, info, &branches, json!({}), selection);
    assert_eq!(state.base, "");
    assert_eq!(state.source, "origin/feature");
    assert_eq!(
        state.saved_branches_pending.get("base").map(String::as_str),
        Some("removed")
    );
    // `_fetched` 恢复：缺失的基准分支仍为空，不替换成默认分支；状态提示不可用。
    state.fetch_loaded(&branch_fetch(&branches, false), false);
    assert_eq!(state.base, "");
    assert_eq!(state.source, "origin/feature");
    assert!(
        state.status.contains("selected branch is unavailable"),
        "status: {}",
        state.status
    );
    assert!(backend.compare_calls().is_empty());
}

// ---- 7. 分支选择自动保存 / 保存失败警告且不自动 compare ----------------

#[test]
fn branch_changes_are_saved_automatically_per_selection() {
    // Python :566-591。
    let backend = FakeBackend::new();
    let mut state = connected_state(&["main", "feature"]);
    select_branch(&mut state, BranchField::Base, "origin/main");
    let job = state.branch_selection_changed();
    run_jobs(&backend, &mut state, job);

    select_branch(&mut state, BranchField::Source, "origin/feature");
    let job = state.branch_selection_changed();
    run_jobs(&backend, &mut state, job);

    assert_eq!(
        backend.branch_save_calls(),
        vec![
            SavedSelectionCall {
                base: "main".to_string(),
                source: String::new(),
            },
            SavedSelectionCall {
                base: "main".to_string(),
                source: "feature".to_string(),
            },
        ]
    );
    assert!(backend.compare_calls().is_empty());
    assert_eq!(
        state.status,
        "已记住此仓库的分支选择；请按比较按钮 / Branch selection saved; press Compare"
    );
}

#[test]
fn branch_save_failure_warns_without_automatic_comparison() {
    // Python :593-625。
    let backend = FakeBackend::new();
    backend.configure(|inner| {
        inner.branch_save_error = Some(ClientError::new(
            "preferences_save_failed",
            "Could not save preferences.",
        ));
    });
    let mut state = connected_state(&["main", "feature"]);
    state.workspace_path = "synthetic-workspace".to_string();
    select_branch(&mut state, BranchField::Base, "origin/main");
    select_branch(&mut state, BranchField::Source, "origin/feature");

    let job = state.branch_selection_changed();
    run_jobs(&backend, &mut state, job);
    assert_eq!(
        state.branch_save_warning.as_deref(),
        Some("Could not save preferences.")
    );
    assert_eq!(
        state.status,
        "分支选择未能保存；选择仍可用于比较 / Branch selection could not be saved; it can still be compared"
    );
    assert!(backend.compare_calls().is_empty());

    // 用户仍需手动 Compare。
    assert!(state.can_compare());
    let job = state.compare();
    run_jobs(&backend, &mut state, job);
    assert_eq!(
        backend.compare_calls(),
        vec![("main".to_string(), "feature".to_string())]
    );
    assert!(backend.inspect_calls().len() == 1);
}

// ---- 8. Fetch 不自动 compare / 手动 compare 后 inspect -----------------

#[test]
fn fetch_does_not_compare_selected_branches_automatically() {
    // Python :1412-1438。
    let backend = FakeBackend::new();
    backend.configure(|inner| {
        inner.fetch_result = branch_fetch(&branch_items(&["main", "feature"]), false);
    });
    let mut state = connected_state(&["main", "feature"]);
    select_branch(&mut state, BranchField::Base, "origin/main");
    select_branch(&mut state, BranchField::Source, "origin/feature");

    let job = state.fetch_remote().expect("fetch job");
    run_jobs(&backend, &mut state, job);
    assert!(!state.busy);
    assert!(backend.compare_calls().is_empty());
    assert_eq!(state.base, "origin/main");
    assert_eq!(state.source, "origin/feature");
}

#[test]
fn selecting_both_branches_waits_for_manual_compare_then_inspects() {
    // Python :1440-1475。
    let backend = FakeBackend::new();
    let mut state = connected_state(&["main", "feature"]);
    state.filter_branch_options();
    select_branch(&mut state, BranchField::Base, "origin/main");
    select_branch(&mut state, BranchField::Source, "origin/feature");
    let job = state.branch_selection_changed();
    run_jobs(&backend, &mut state, job);

    assert!(backend.compare_calls().is_empty());
    assert!(backend.inspect_calls().is_empty());
    assert!(state.can_compare());

    let job = state.compare().expect("compare job");
    run_jobs(&backend, &mut state, job);
    assert_eq!(
        backend.compare_calls(),
        vec![("main".to_string(), "feature".to_string())]
    );
    assert_eq!(
        backend.inspect_calls(),
        vec![("main".to_string(), "feature".to_string())]
    );
    assert!(state.inspection.is_some());
    assert_eq!(
        state.status,
        "可核对标题和正文后创建 / Review the title and description before creating"
    );
}

// ---- 9. compare 失败使旧结果失效 ---------------------------------------

#[test]
fn swap_recompares_empty_direction_and_keeps_drafts_separate() {
    let backend = FakeBackend::new();
    let mut state = connected_state(&["main", "feature"]);
    select_branch(&mut state, BranchField::Base, "origin/main");
    select_branch(&mut state, BranchField::Source, "origin/feature");
    backend.configure(|inner| {
        inner.comparison["ahead_by"] = json!(0);
        inner.comparison["behind_by"] = json!(3);
    });
    let job = state.compare();
    run_jobs(&backend, &mut state, job);
    assert!(state.file_items.is_empty());
    state.title = "Edited title".into();
    backend.configure(|inner| {
        inner.comparison = base_comparison();
        inner.comparison["default_title"] = json!("Reverse PR");
        inner.comparison["files"] = json!([{"filename":"main.rs", "status":"added"}]);
    });
    let job = state.swap_and_compare().unwrap();
    assert!(state.comparison.is_none() && state.inspection.is_none());
    assert_eq!(state.base_search, "origin/feature");
    assert_eq!(state.source_search, "origin/main");
    assert!(state.swap_and_compare().is_none());
    run_jobs(&backend, &mut state, job);
    assert_eq!(backend.compare_calls(), [("main".into(), "feature".into()), ("feature".into(), "main".into())]);
    assert_eq!(backend.inspect_calls(), backend.compare_calls());
    assert_eq!(backend.branch_save_calls().len(), 1);
    assert_eq!(state.file_items[0]["filename"], "main.rs");
    assert_eq!(state.title, "Reverse PR");
    state.show_create_confirmation();
    assert!(state.pending_pr_confirmation.as_ref().unwrap().summary.contains("main → feature"));
    let job = state.swap_and_compare().unwrap();
    assert!(state.confirm_pr_creation().is_none());
    run_jobs(&backend, &mut state, job);
    assert_eq!(state.title, "Edited title");
    assert_eq!(state.body, "Synthetic body");
}

#[test]
fn swap_continues_after_preference_failure_and_leaves_no_stale_result_on_error() {
    let backend = FakeBackend::new();
    backend.configure(|inner| {
        inner.branch_save_error = Some(ClientError::new("preferences_save_failed", "save error"));
        inner.compare_error = Some(ClientError::new("compare_failed", "compare error"));
    });
    let mut state = connected_state(&["main", "feature"]);
    select_branch(&mut state, BranchField::Base, "origin/main");
    select_branch(&mut state, BranchField::Source, "origin/feature");
    state.comparison = Some(base_comparison());
    state.inspection = Some(json!({"exists":false}));
    let job = state.swap_and_compare().unwrap();
    run_jobs(&backend, &mut state, job);
    assert_eq!(state.selected_page, prtools_gui::app_state::Page::Changes);
    assert_eq!(state.branch_save_warning.as_deref(), Some("save error"));
    assert_eq!(state.status, "compare error");
    assert!(state.comparison.is_none() && state.inspection.is_none());
    assert!(state.can_compare());
    assert!(!state.can_create());
}

#[test]
fn swap_requires_confirmed_branches_and_online_swap_skips_save() {
    let backend = FakeBackend::new();
    let mut state = connected_state(&["main", "feature"]);
    state.remote_fresh = false;
    select_branch(&mut state, BranchField::Base, "origin/main");
    select_branch(&mut state, BranchField::Source, "origin/feature");
    state.source_search = "fea".into();
    assert!(state.swap_and_compare().is_none());
    state.source_search = state.source.clone();
    backend.configure(|inner| inner.comparison["online_only"] = json!(true));
    let job = state.swap_and_compare().unwrap();
    run_jobs(&backend, &mut state, job);
    assert!(backend.branch_save_calls().is_empty());
    assert_eq!(backend.compare_calls(), [("feature".into(), "main".into())]);
}

#[test]
fn failed_manual_recompare_invalidates_previous_result() {
    // Python :1477-1510。
    let backend = FakeBackend::new();
    backend.configure(|inner| {
        inner.compare_error = Some(ClientError::new(
            "compare_failed",
            "Synthetic comparison failure",
        ));
    });
    let mut state = connected_state(&["main", "feature"]);
    select_branch(&mut state, BranchField::Base, "origin/main");
    select_branch(&mut state, BranchField::Source, "origin/feature");
    state.comparison = Some(base_comparison());
    state.inspection = Some(json!({"exists": false}));
    state.verified_reviewers.push("synthetic-reviewer".to_string());

    let job = state.compare().expect("compare job");
    run_jobs(&backend, &mut state, job);
    assert!(state.comparison.is_none());
    assert!(state.inspection.is_none());
    assert!(state.verified_reviewers.is_empty());
    assert!(!state.can_create());
    assert_eq!(state.status, "Synthetic comparison failure");
}

// ---- 10. 文件树目录分组 / 展开 / 合计 -----------------------------------

fn child_node<'a>(
    state: &'a AppState,
    parent: Option<&str>,
    text: &str,
) -> &'a prtools_gui::app_state::FileTreeNode {
    state
        .file_tree_children(parent)
        .into_iter()
        .find(|node| node.text == text)
        .unwrap_or_else(|| panic!("missing child {text}"))
}

#[test]
fn changed_files_are_grouped_in_expanded_directories_with_totals() {
    // Python :1512-1561。
    let mut state = AppState::new();
    state.repo_info = Some(worktree_repo());
    let files = json!([
        {"filename": "src/main/java/Order.py", "additions": 4, "deletions": 2,
         "patch_status": "available", "patch": "@@ first\n+order"},
        {"filename": "README.md", "additions": 1, "deletions": 1,
         "patch_status": "available", "patch": "@@ readme\n+readme"},
        {"filename": "src/test/OrderTest.py", "additions": 2, "deletions": 0,
         "patch_status": "available", "patch": "@@ test\n+test"},
        {"filename": "src/main/java/Util.py", "additions": 1, "deletions": 3,
         "patch_status": "available", "patch": "@@ util\n+util"},
        {"filename": "src/main/resources/data.json", "additions": null, "deletions": 5,
         "patch_status": "unavailable"},
    ]);
    let mut comparison = base_comparison();
    comparison["complete"] = json!(false);
    comparison["files"] = files;
    let _ = state.compared(&comparison);

    let groups: Vec<String> = state
        .file_tree_children(None)
        .into_iter()
        .map(|node| node.text.clone())
        .collect();
    assert_eq!(
        groups,
        vec![
            "仅 Base 有 / only in Base (0)".to_string(),
            "仅 Source 有 / only in Source (0)".to_string(),
            "双方修改 / changed in both (5)".to_string(),
        ]
    );
    let group_id = state
        .file_tree_children(None)
        .into_iter()
        .nth(2)
        .unwrap()
        .id
        .clone();
    let roots: Vec<String> = state
        .file_tree_children(Some(&group_id))
        .into_iter()
        .map(|node| node.text.clone())
        .collect();
    assert_eq!(roots, vec!["src/".to_string(), "README.md".to_string()]);

    let src = child_node(&state, Some(&group_id), "src/");
    assert!(src.open);
    let src_id = src.id.clone();
    let main = child_node(&state, Some(&src_id), "main/");
    assert!(main.open);
    let main_id = main.id.clone();
    let java = child_node(&state, Some(&main_id), "java/");
    assert!(java.open);
    let java_id = java.id.clone();
    let _order = child_node(&state, Some(&java_id), "Order.py");

    let src_node = child_node(&state, Some(&group_id), "src/");
    assert_eq!(
        (src_node.count.as_str(), src_node.additions.as_str(), src_node.deletions.as_str()),
        ("4", "?", "10")
    );
    let main_node = child_node(&state, Some(&src_id), "main/");
    assert_eq!(
        (main_node.count.as_str(), main_node.additions.as_str(), main_node.deletions.as_str()),
        ("3", "?", "10")
    );
    let java_node = child_node(&state, Some(&main_id), "java/");
    assert_eq!(
        (java_node.count.as_str(), java_node.additions.as_str(), java_node.deletions.as_str()),
        ("2", "5", "5")
    );

    // 文件节点：展示 patch。
    let order_id = child_node(&state, Some(&java_id), "Order.py").id.clone();
    state.open_file_tree_node(&order_id);
    assert!(state.patch_text.contains("+order"));

    // 目录节点：提示选择文件。
    let java_id = child_node(&state, Some(&main_id), "java/").id.clone();
    state.open_file_tree_node(&java_id);
    assert!(state.patch_text.contains("Select a file"));

    // README.md：展示 patch。
    let readme_id = child_node(&state, Some(&group_id), "README.md").id.clone();
    state.open_file_tree_node(&readme_id);
    assert!(state.patch_text.contains("+readme"));

    // 折叠/展开切换 open 状态。
    let before = child_node(&state, Some(&group_id), "src/").open;
    state.toggle_file_tree_node(&src_id);
    assert_eq!(child_node(&state, Some(&group_id), "src/").open, !before);
}

#[test]
fn same_filename_in_different_directories_opens_correct_patch() {
    // Python :1563-1583。
    let mut state = AppState::new();
    state.file_items = vec![
        json!({"filename": "alpha/config.yaml", "additions": 1, "deletions": 0,
               "patch_status": "available", "patch": "+alpha"}),
        json!({"filename": "beta/config.yaml", "additions": 0, "deletions": 1,
               "patch_status": "available", "patch": "-beta"}),
    ];
    state.render_file_tree();
    let group_id = state
        .file_tree_children(None)
        .into_iter()
        .find(|node| node.text.starts_with("双方修改"))
        .expect("both group")
        .id
        .clone();
    let beta_id = child_node(&state, Some(&group_id), "beta/").id.clone();
    let file_id = child_node(&state, Some(&beta_id), "config.yaml").id.clone();
    state.open_file_tree_node(&file_id);
    assert_eq!(state.patch_text, "-beta");
}

#[test]
fn file_tree_group_counts_each_file_once_regardless_of_depth() {
    let mut state = AppState::new();
    state.file_items = vec![
        json!({"filename": "a/b/c/d/e/file.rs", "status": "modified", "additions": 3, "deletions": 1}),
        json!({"filename": "README.md", "status": "modified", "additions": 2, "deletions": 0}),
        json!({"filename": "new.bin", "status": "added", "additions": null, "deletions": 0}),
        json!({"filename": "old.bin", "status": "removed", "additions": 0}),
    ];
    state.render_file_tree();
    let groups = state.file_tree_children(None);
    let totals: Vec<_> = groups
        .iter()
        .map(|g| (g.count.as_str(), g.additions.as_str(), g.deletions.as_str()))
        .collect();
    assert_eq!(totals, [("1", "0", "?"), ("1", "?", "0"), ("2", "5", "1")]);
    let dir = state.file_tree_children(Some(&groups[2].id))[0];
    assert_eq!((dir.additions.as_str(), dir.deletions.as_str()), ("3", "1"));
}

#[test]
fn file_tree_groups_base_only_source_only_and_changed_files() {
    // Python :1611-1641。
    let mut state = AppState::new();
    state.repo_info = Some(worktree_repo());
    let files = json!([
        {"filename": "removed.yaml", "status": "removed", "additions": 0, "deletions": 4,
         "patch_status": "available", "patch": "-gone"},
        {"filename": "added.yaml", "status": "added", "additions": 3, "deletions": 0,
         "patch_status": "available", "patch": "+new"},
        {"filename": "changed.yaml", "status": "modified", "additions": 1, "deletions": 1,
         "patch_status": "available", "patch": "@@ hunk"},
    ]);
    let mut comparison = base_comparison();
    comparison["complete"] = json!(false);
    comparison["files"] = files;
    let _ = state.compared(&comparison);

    assert_eq!(classify_compared_file("removed"), FILE_GROUP_BASE_ONLY);
    assert_eq!(classify_compared_file("added"), FILE_GROUP_SOURCE_ONLY);
    assert_eq!(classify_compared_file("modified"), FILE_GROUP_BOTH);
    assert_eq!(classify_compared_file(""), FILE_GROUP_BOTH);
    assert_eq!(
        FILE_GROUP_ORDER,
        [FILE_GROUP_BASE_ONLY, FILE_GROUP_SOURCE_ONLY, FILE_GROUP_BOTH]
    );

    let groups = state.file_tree_children(None);
    assert_eq!(groups.len(), 3);
    let base_group = groups
        .iter()
        .find(|node| node.text.starts_with("仅 Base 有"))
        .unwrap()
        .id
        .clone();
    let source_group = groups
        .iter()
        .find(|node| node.text.starts_with("仅 Source 有"))
        .unwrap()
        .id
        .clone();
    let both_group = groups
        .iter()
        .find(|node| node.text.starts_with("双方修改"))
        .unwrap()
        .id
        .clone();
    assert_eq!(
        state.file_tree_children(Some(&base_group))[0].text,
        "removed.yaml"
    );
    assert_eq!(
        state.file_tree_children(Some(&source_group))[0].text,
        "added.yaml"
    );
    assert_eq!(
        state.file_tree_children(Some(&both_group))[0].text,
        "changed.yaml"
    );
    assert!(state.summary.contains("仅 Base 1"), "summary: {}", state.summary);
    assert!(state.summary.contains("仅 Source 1"), "summary: {}", state.summary);
    assert!(state.summary.contains("双方修改 1"), "summary: {}", state.summary);
}

// ---- 11. Source commit 列表 / 详情 --------------------------------------

#[test]
fn source_commit_list_shows_author_time_and_loads_message_on_selection() {
    // Python :1585-1609。
    let backend = FakeBackend::new();
    let mut state = AppState::new();
    state.repo_info = Some(worktree_repo());
    let mut comparison = base_comparison();
    comparison["complete"] = json!(false);
    comparison["source_commits"] = json!([{
        "sha": sha("a"),
        "authored_at": "2026-01-02T03:04:05+00:00",
        "author": "Synthetic Author",
        "subject": "Synthetic title",
    }]);
    let _ = state.compared(&comparison);

    let history = state
        .commit_groups
        .iter()
        .find(|group| group.key == "history")
        .expect("history group");
    assert_eq!(history.id, "commits:history");
    assert_eq!(history.rows.len(), 1);
    let row = &history.rows[0];
    assert_eq!(row.authored_at, "2026-01-02T03:04:05+00:00");
    assert_eq!(row.author, "Synthetic Author");
    assert_eq!(row.subject, "Synthetic title");
    assert_eq!(row.short_sha, sha("a")[..8].to_string());
    let row_id = row.id.clone();
    assert!(backend.commit_detail_calls().is_empty());

    // 选择并加载详情。
    state.select_commit_row(&row_id);
    let job = state.commit_selected().expect("commit detail job");
    run_jobs(&backend, &mut state, job);
    assert_eq!(backend.commit_detail_calls(), vec![sha("a")]);
    assert!(
        state.commit_view.contains("Full message body"),
        "view: {}",
        state.commit_view
    );
    assert_eq!(state.commit_detail_cache.get(&sha("a")), Some(&state.commit_view.clone()));
}

#[test]
fn commit_list_shows_commits_unique_to_each_branch_and_loads_base_only_detail() {
    // Python :1643-1675。
    let backend = FakeBackend::new();
    let mut state = AppState::new();
    state.repo_info = Some(worktree_repo());
    let mut comparison = base_comparison();
    comparison["complete"] = json!(false);
    comparison["base_only_commits"] = json!([{
        "sha": sha("b"),
        "authored_at": "2026-01-01T00:00:00+00:00",
        "author": "Base Author",
        "subject": "Base only",
    }]);
    comparison["source_only_commits"] = json!([{
        "sha": sha("c"),
        "authored_at": "2026-01-02T00:00:00+00:00",
        "author": "Source Author",
        "subject": "Source only",
    }]);
    comparison["source_commits"] = json!([{
        "sha": sha("a"),
        "authored_at": "2026-01-03T00:00:00+00:00",
        "author": "History Author",
        "subject": "History",
    }]);
    let _ = state.compared(&comparison);

    let base_group = state
        .commit_groups
        .iter()
        .find(|group| group.key == "base_only")
        .expect("base_only group");
    let source_group = state
        .commit_groups
        .iter()
        .find(|group| group.key == "source_only")
        .expect("source_only group");
    let history_group = state
        .commit_groups
        .iter()
        .find(|group| group.key == "history")
        .expect("history group");
    assert_eq!(base_group.rows.len(), 1);
    assert_eq!(source_group.rows.len(), 1);
    assert_eq!(history_group.rows.len(), 1);
    assert_eq!(base_group.text, "仅 Base 有 / only in Base (1)");
    assert_eq!(source_group.text, "仅 Source 有 / only in Source (1)");
    assert_eq!(history_group.text, "Source 历史 / Source history (1)");
    assert!(state.commit_summary.contains("仅 Base 有 1 条"));
    assert!(state.commit_summary.contains("仅 Source 有 1 条"));
    let base_row_id = base_group.rows[0].id.clone();
    state.select_commit_row(&base_row_id);
    let job = state.commit_selected().expect("commit detail job");
    run_jobs(&backend, &mut state, job);
    assert_eq!(backend.commit_detail_calls(), vec![sha("b")]);
    assert!(state.commit_view.contains("Full message body"));
}

// ---- 12. Fetch Activity 显示 changed branches --------------------------

#[test]
fn fetch_activity_displays_changed_branches() {
    // Python :1677-1691。
    let mut state = AppState::new();
    state.render_activity(&json!({
        "records": [{
            "time": "10:00:00",
            "stage": "fetch",
            "outcome": "ok",
            "detail": "Fetched 2 branches.\n  + origin/feature\n  ~ origin/main",
        }]
    }));
    assert_eq!(state.activity_rows.len(), 1);
    let row = &state.activity_rows[0];
    assert_eq!(row.stage, "fetch");
    assert_eq!(row.outcome, "ok");
    assert!(row.detail.contains("+ origin/feature"));
    assert!(row.detail.contains("~ origin/main"));
    assert_eq!(row.tag, "ok");
}

// ---- 13. 在线比较可 inspect/create 而不 fetch ---------------------------

#[test]
fn pr_autofill_respects_each_field_and_refreshes_untouched_defaults() {
    for online in [true, false] {
        let mut state = connected_state(&["main", "feature"]);
        let mut result = base_comparison();
        result["online_only"] = json!(online);
        state.compared(&result);
        state.title.clear();
        state.body = "  \n".into();
        state.invalidate_selection();
        state.compared(&result);
        assert_eq!(state.title, "Synthetic title");
        assert_eq!(state.body, "Synthetic body");
        state.title = "Manual".into();
        state.invalidate_selection();
        result["default_title"] = json!("New title");
        result["default_body"] = json!("New body");
        state.compared(&result);
        assert_eq!(state.title, "Manual");
        assert_eq!(state.body, "New body");
        state.title.clear();
        state.body = "Edited".into();
        state.compared(&result);
        assert_eq!(state.title, "New title");
        assert_eq!(state.body, "Edited");
        // Even an edit back to the generated text is manual when the UI reports it.
        state.title = "New title".into();
        state.note_title_edited();
        state.body = "Edited".into();
        state.note_body_edited();
        result["default_title"] = json!("Latest title");
        result["default_body"] = json!("Latest body");
        state.compared(&result);
        assert_eq!(state.title, "New title");
        assert_eq!(state.body, "Edited");
        state.invalidate_selection();
        state.compared(&result);
        assert_eq!(state.title, "New title");
        assert_eq!(state.body, "Edited");
    }
}

#[test]
fn pr_draft_restore_never_marks_saved_fields_as_generated() {
    let mut state = connected_state(&["main", "feature"]);
    let info = json!({"repository": "owner/repo", "login": "synthetic-user"});
    let branches = branch_items(&["main", "feature"]);
    let mut settings = json!({
        "draft": {"repository": "owner/repo", "base_branch": "main", "source_branch": "feature",
                  "title": "Old title", "body": "Old body"},
    });
    let _ = state.connected(ConnectSuccess {
        info: RepoInfo::from_value(&info),
        branches: json!({"branches": branches, "cache_state": "readable"}),
        tags: tag_view(&[]),
        settings: settings.take(),
    });
    let mut result = base_comparison();
    result["online_only"] = json!(true);
    state.compared(&result);
    assert_eq!((state.title.as_str(), state.body.as_str()), ("Old title", "Old body"));
    state.title.clear();
    state.compared(&result);
    assert_eq!(state.title, "Synthetic title");
    assert_eq!(state.body, "Old body");
    state.title = "New manual title".into();
    result["default_title"] = json!("Another title");
    state.compared(&result);
    assert_eq!(state.title, "New manual title");
    assert_eq!(state.body, "Old body");
}

#[test]
fn pr_generated_text_updates_after_recomparison_but_manual_changes_do_not() {
    let mut state = connected_state(&["main", "feature"]);
    let first = base_comparison();
    state.compared(&first);
    assert_eq!(state.title, "Synthetic title");
    let mut second = base_comparison();
    second["default_title"] = json!("Updated title");
    state.compared(&second);
    assert_eq!(state.title, "Updated title");
    assert_eq!(state.body, "Synthetic body");
    state.body = "My description".into();
    let mut third = base_comparison();
    third["default_title"] = json!("Third title");
    state.compared(&third);
    assert_eq!(state.title, "Third title");
    assert_eq!(state.body, "My description");
}

#[test]
fn pr_autofill_fills_missing_fields_on_first_online_compare() {
    for (title, body) in [("My title", ""), ("", "My body"), ("", "")] {
        let mut state = connected_state(&["main", "feature"]);
        state.title = title.into();
        state.body = body.into();
        let mut result = base_comparison();
        result["online_only"] = json!(true);
        state.compared(&result);
        assert_eq!(state.title, if title.is_empty() { "Synthetic title" } else { title });
        assert_eq!(state.body, if body.is_empty() { "Synthetic body" } else { body });
    }
}

#[test]
fn online_compare_allows_inspection_and_create_without_fetch() {
    // Python :3172-3204。
    let backend = FakeBackend::new();
    backend.configure(|inner| {
        let mut online = base_comparison();
        online["online_only"] = json!(true);
        online["commits"] = json!([]);
        inner.comparison = online;
    });
    let mut state = AppState::new();
    state.workspace_path = "synthetic-workspace".to_string();
    state.repo_info = Some(worktree_repo());
    state.remote_branches = vec!["main".to_string(), "feature".to_string()];
    state.remote_fresh = false;
    select_branch(&mut state, BranchField::Base, "origin/main");
    select_branch(&mut state, BranchField::Source, "origin/feature");
    state.title = "Keep my title".to_string();
    state.body = "Keep my body".to_string();
    state.filter_branch_options();

    assert!(state.can_compare());
    assert_eq!(state.compare_button_text(), "在线比较 / Compare");
    assert!(!state.can_inspect());

    let job = state.compare().expect("online compare job");
    run_jobs(&backend, &mut state, job);
    assert_eq!(
        backend.compare_calls(),
        vec![("main".to_string(), "feature".to_string())]
    );
    assert!(state.comparison.is_some());
    assert_eq!(state.title, "Keep my title");
    assert_eq!(state.body, "Keep my body");
    assert!(
        state.commit_summary.contains("Fetch for local commit history"),
        "summary: {}",
        state.commit_summary
    );
    assert!(state.inspection.is_some());
    assert!(state.can_inspect());
    assert_eq!(state.compare_button_text(), "在线比较 / Compare");
    assert_eq!(
        backend.inspect_calls(),
        vec![("main".to_string(), "feature".to_string())]
    );
    assert!(!backend.calls().contains(&"fetch_remote".to_string()));
    // 未选 reviewer（AppState::new 默认空列表）时，在线比较 + inspect 后即可创建；
    // 一旦选了 reviewer，未验证前 `can_create` 为 false（对齐 Python `_can_create`）。
    assert!(state.can_start_create());
    assert!(state.can_create());
    state.selected_reviewers = vec!["copilot".to_string()];
    assert!(!state.can_create());
    state.verified_reviewers = vec!["copilot".to_string()];
    assert!(state.can_create());
}

// ---- 14. 建议移动边界与隐藏 --------------------------------------------

#[test]
fn branch_suggestion_navigation_clamps_and_hides_on_cancel() {
    // 对应 Python :3822-3832 `_move_branch_suggestion` 与 :3818-3820 隐藏。
    let mut state = AppState::new();
    state.repo_info = Some(worktree_repo());
    state.remote_branches = ["main", "feature"].iter().map(|s| s.to_string()).collect();
    state.set_branch_focus(Some(BranchField::Base));
    state.edit_branch_search(BranchField::Base, "o");
    assert!(state.branch_suggestions_open());
    assert!(!state.move_branch_suggestion(BranchField::Source, 1));

    // 无选中时向上跳到最后一项。
    assert!(state.move_branch_suggestion(BranchField::Base, -1));
    assert_eq!(state.branch_suggestion_selected, Some(1));
    // 向下钳制在最后一项。
    assert!(state.move_branch_suggestion(BranchField::Base, 1));
    assert_eq!(state.branch_suggestion_selected, Some(1));
    // 向上到第一项。
    assert!(state.move_branch_suggestion(BranchField::Base, -1));
    assert_eq!(state.branch_suggestion_selected, Some(0));

    // Esc/取消：隐藏建议并恢复搜索文本。
    state.cancel_branch_input(BranchField::Base);
    assert!(!state.branch_suggestions_open());
    assert_eq!(state.base_search, state.base);
    assert_eq!(state.base_search_count, "2/2");
}
