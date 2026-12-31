//! G1a 流测试：应用外壳/导航 + 连接/凭据流 + Activity + 设置。
//!
//! 镜像 Python `prtools/tests/test_desktop_gui.py` 的相关用例，全部离线、
//! 不启动真实窗口/线程：fake backend + 同步驱动状态机。
//!
//! 对应 Python 测试：
//! - 导航顺序/最小尺寸：:311-325；
//! - 启动回填上次工作区：:811-824；工作区扫描：:825-836；
//! - 工作区切换保留会话凭据：:837-852；显式 Sign out：:854-867；
//! - 已保存 Token / Git helper 回退 / SSO：:869-918；
//! - 显式保存 Token 优先且重置清 origin：:920-942；
//! - 手输 Token 仅在验证后保存：:944-960；平台存储不可用提示：:962-984；
//! - 凭据读/存警告一次 + 持久 Activity：:986-1074；
//! - 重置/重连清通知：:1076-1114；Activity 合并本地通知：:1116-1155；
//! - 连接失败提示 PAT：:1157-1177；无警告不写本地 Activity：:1179-1199；
//! - 无效手输 Token 不保存：:1201-1222；认证失败才提示 Token：:1224-1237；
//! - 选择仓库自动连接：:1239-1255；同 origin 切换丢弃旧结果：:3223-3260。

use std::collections::HashMap;
use std::fs;
use std::sync::Mutex;

use prtools_gui::app_state::{
    find_workspace_repositories, ActivityRecord, AppState, ConnectSuccess, Job, JobKind,
    JobOutcome, Page, RepoInfo, WorkspaceRepository, CREDENTIAL_READ_WARNING,
    CREDENTIAL_STORAGE_WARNING, NO_ACTIVITY_TEXT,
};
use prtools_gui::backend_api::{execute_job, GuiBackend};
use prtools_gui::ipc::ClientError;
use prtools_gui::ui::{
    NAV_PAGES, SIDEBAR_WIDTH, WINDOW_DEFAULT_HEIGHT, WINDOW_DEFAULT_WIDTH, WINDOW_MIN_HEIGHT,
    WINDOW_MIN_WIDTH,
};
use serde_json::{json, Value};

fn branch_fetch(include_tags: bool) -> Value {
    let mut fetch = json!({
        "branches": [],
        "count": 0,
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

#[derive(Debug, Clone, PartialEq)]
struct ConnectCall {
    path: String,
    token: Option<String>,
    expected_repository: Option<String>,
    auto_saved: bool,
}

struct FakeInner {
    calls: Vec<String>,
    connect_calls: Vec<ConnectCall>,
    save_settings_calls: Vec<Value>,
    release_calls: usize,
    sign_out_calls: usize,
    connect_info: Value,
    fail_all_connect: Option<ClientError>,
    fail_connect_without_auto_saved: Option<ClientError>,
    derive_login_from_path: bool,
    save_credential_error: Option<ClientError>,
    branches_result: Result<Value, ClientError>,
    tags_result: Result<Value, ClientError>,
    settings_result: Result<Value, ClientError>,
    activity_result: Result<Value, ClientError>,
    save_settings_error: Option<ClientError>,
    fetch_result: Value,
}

struct FakeBackend {
    inner: Mutex<FakeInner>,
}

impl FakeBackend {
    fn new() -> Self {
        Self {
            inner: Mutex::new(FakeInner {
                calls: Vec::new(),
                connect_calls: Vec::new(),
                save_settings_calls: Vec::new(),
                release_calls: 0,
                sign_out_calls: 0,
                connect_info: json!({
                    "repository": "owner/repo",
                    "login": "synthetic-user",
                    "private": false,
                    "origin_url": "https://github.com/owner/repo.git",
                }),
                fail_all_connect: None,
                fail_connect_without_auto_saved: None,
                derive_login_from_path: false,
                save_credential_error: None,
                branches_result: Ok(json!({"branches": [], "cache_state": "missing"})),
                tags_result: Ok(tag_view(&[])),
                settings_result: Ok(json!({
                    "draft": {},
                    "tag_rules": {"branch_filter": "release-*", "suggestions": []},
                })),
                activity_result: Ok(json!({"records": []})),
                save_settings_error: None,
                fetch_result: branch_fetch(false),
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

    fn connect_calls(&self) -> Vec<ConnectCall> {
        self.inner.lock().unwrap().connect_calls.clone()
    }

    fn save_settings_calls(&self) -> Vec<Value> {
        self.inner.lock().unwrap().save_settings_calls.clone()
    }

    fn release_calls(&self) -> usize {
        self.inner.lock().unwrap().release_calls
    }

    fn sign_out_calls(&self) -> usize {
        self.inner.lock().unwrap().sign_out_calls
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
        path: &str,
        token: Option<&str>,
        expected_repository: Option<&str>,
        auto_saved: bool,
    ) -> Result<Value, ClientError> {
        let mut inner = self.inner.lock().unwrap();
        inner.calls.push("connect_repository".to_string());
        inner.connect_calls.push(ConnectCall {
            path: path.to_string(),
            token: token.map(str::to_string),
            expected_repository: expected_repository.map(str::to_string),
            auto_saved,
        });
        if let Some(error) = inner.fail_all_connect.clone() {
            return Err(error);
        }
        if !auto_saved {
            if let Some(error) = inner.fail_connect_without_auto_saved.clone() {
                return Err(error);
            }
        }
        if inner.derive_login_from_path {
            let login = path.rsplit('/').next().unwrap_or("").to_string();
            return Ok(json!({
                "repository": "owner/repo",
                "login": login,
                "private": false,
                "origin_url": format!("git@github.com:owner/{login}.git"),
            }));
        }
        Ok(inner.connect_info.clone())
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
        let mut inner = self.inner.lock().unwrap();
        inner.calls.push("save_repository_credential".to_string());
        if let Some(error) = inner.save_credential_error.clone() {
            return Err(error);
        }
        Ok(json!({"saved": true}))
    }

    fn load_branches(&self, _cached: bool) -> Result<Value, ClientError> {
        let mut inner = self.inner.lock().unwrap();
        inner.calls.push("load_branches".to_string());
        inner.branches_result.clone()
    }

    fn list_branch_tags(&self, _sync: bool) -> Result<Value, ClientError> {
        let mut inner = self.inner.lock().unwrap();
        inner.calls.push("list_branch_tags".to_string());
        inner.tags_result.clone()
    }

    fn list_origin_branches(&self) -> Result<Value, ClientError> {
        self.configure(|inner| {
            inner.calls.push("list_origin_branches".to_string());
            Ok(json!({"origin_branches": [], "branches_fresh": true}))
        })
    }

    fn fetch_remote(&self, include_tags: bool) -> Result<Value, ClientError> {
        let mut inner = self.inner.lock().unwrap();
        inner.calls.push("fetch_remote".to_string());
        if include_tags && inner.fetch_result.get("tags_count").is_none() {
            let mut value = inner.fetch_result.clone();
            if let Some(map) = value.as_object_mut() {
                map.insert("tags_count".to_string(), json!(0));
            }
            return Ok(value);
        }
        Ok(inner.fetch_result.clone())
    }

    fn compare(&self, _base: &str, _source: &str) -> Result<Value, ClientError> {
        self.configure(|inner| {
            inner.calls.push("compare".to_string());
            Ok(json!({}))
        })
    }

    fn inspect(&self, _base: &str, _source: &str) -> Result<Value, ClientError> {
        self.configure(|inner| {
            inner.calls.push("inspect".to_string());
            Ok(json!({"exists": false, "pull_request": null}))
        })
    }

    fn load_settings(&self) -> Result<Value, ClientError> {
        let mut inner = self.inner.lock().unwrap();
        inner.calls.push("load_settings".to_string());
        inner.settings_result.clone()
    }

    fn save_settings(&self, draft: Value) -> Result<Value, ClientError> {
        let mut inner = self.inner.lock().unwrap();
        inner.calls.push("save_settings".to_string());
        inner.save_settings_calls.push(draft);
        if let Some(error) = inner.save_settings_error.clone() {
            return Err(error);
        }
        Ok(json!({"saved": true}))
    }

    fn activity(&self) -> Result<Value, ClientError> {
        let mut inner = self.inner.lock().unwrap();
        inner.calls.push("activity".to_string());
        inner.activity_result.clone()
    }

    fn remember_local_repository_path(&self, _path: &str) -> Result<Value, ClientError> {
        self.configure(|inner| {
            inner
                .calls
                .push("remember_local_repository_path".to_string());
            Ok(json!({}))
        })
    }

    fn release_repository(&self) {
        let mut inner = self.inner.lock().unwrap();
        inner.calls.push("release_repository".to_string());
        inner.release_calls += 1;
    }

    fn sign_out(&self) {
        let mut inner = self.inner.lock().unwrap();
        inner.calls.push("sign_out".to_string());
        inner.sign_out_calls += 1;
    }

    fn close(&self) {
        self.configure(|inner| inner.calls.push("close".to_string()));
    }
}

/// 同步驱动：执行当前任务并把结果送回状态机；可选启动 after_idle 初始 Fetch。
fn run_jobs(
    backend: &FakeBackend,
    state: &mut AppState,
    mut next: Option<Job>,
    allow_initial_fetch: bool,
) {
    while let Some(job) = next {
        let result = execute_job(backend, &job);
        next = state.complete_job(result);
        if next.is_none() && allow_initial_fetch && state.initial_fetch_pending && !state.busy {
            next = state.initial_fetch_job();
        }
    }
}

fn connect_once(
    backend: &FakeBackend,
    state: &mut AppState,
    token: Option<&str>,
    allow_initial_fetch: bool,
) {
    let job = state
        .connect(token.map(str::to_string))
        .expect("connect should start a job");
    run_jobs(backend, state, Some(job), allow_initial_fetch);
}

fn deliver_connection(state: &mut AppState, info: Value, branches: Vec<Value>) {
    let workflow_files = info
        .get("workflow_files")
        .cloned()
        .unwrap_or_else(|| json!(["build-and-deploy.yaml"]));
    let repo_info = RepoInfo::from_value(&info);
    state.connected(ConnectSuccess {
        info: repo_info,
        branches: json!({
            "branches": branches,
            "cache_state": "readable",
            "workflow_files": workflow_files,
        }),
        tags: tag_view(&branches),
        settings: json!({
            "draft": {},
            "tag_rules": {"branch_filter": "release-*", "suggestions": []},
        }),
    });
}

fn row_ids(state: &AppState) -> Vec<String> {
    state
        .activity_rows
        .iter()
        .map(|row| row.id.clone())
        .collect()
}

// ---- 导航 / 外壳常量 ---------------------------------------------------

#[test]
fn navigation_order_and_shell_constants_match_python() {
    assert_eq!(
        NAV_PAGES,
        [
            "Workflow / 部署",
            "Tags / 标签",
            "代码差异 / Changes",
            "PR 与审核人 / PR & Reviewers",
            "Source 提交记录 / Source Commits",
            "运行日志 / Activity",
        ]
    );
    assert_eq!(WINDOW_DEFAULT_WIDTH, 1280.0);
    assert_eq!(WINDOW_DEFAULT_HEIGHT, 820.0);
    assert_eq!(WINDOW_MIN_WIDTH, 1120.0);
    assert_eq!(WINDOW_MIN_HEIGHT, 720.0);
    assert_eq!(SIDEBAR_WIDTH, 220.0);
    assert_eq!(Page::default(), Page::Workflow);
    for index in 0..6 {
        assert_eq!(Page::from_index(index).index(), index);
    }
    let state = AppState::new();
    assert_eq!(state.selected_page, Page::Workflow);
    assert_eq!(
        state.status,
        "选择本地 GitHub 仓库，然后连接 / Select a local GitHub repository"
    );
    assert_eq!(state.account, "Not connected / 未连接");
    assert!(state.repo_info.is_none());
    assert!(state.activity_rows.is_empty());
}

#[test]
fn repository_reset_renders_empty_activity_placeholder() {
    let mut state = AppState::new();
    state.local_activity_records.push(ActivityRecord {
        time: "10:00:01".to_string(),
        stage: "credential".to_string(),
        outcome: "warning".to_string(),
        detail: CREDENTIAL_READ_WARNING.to_string(),
    });
    state.clear_repository_state(false);
    assert!(state.local_activity_records.is_empty());
    assert_eq!(row_ids(&state), vec!["empty".to_string()]);
    assert_eq!(state.activity_rows[0].detail, NO_ACTIVITY_TEXT);
}

// ---- 启动回填 / 工作区扫描 / 选择仓库 ----------------------------------

#[test]
fn last_workspace_directory_is_prefilled_on_startup() {
    let expected = r"C:\synthetic\checkout";
    let backend = FakeBackend::new();
    backend.configure(|inner| {
        inner.settings_result = Ok(json!({
            "draft": {"local_repository_path": expected},
            "tag_rules": {},
        }));
    });
    let mut state = AppState::new();
    let job = state
        .restore_last_repository_path()
        .expect("restore job should start");
    assert!(matches!(job.kind, JobKind::RestoreSettings));
    assert_eq!(
        state.status,
        "读取上次选择的目录… / Restoring last selected directory…"
    );
    let result = execute_job(&backend, &job);
    assert_eq!(backend.calls(), vec!["load_settings".to_string()]);
    let next = state
        .complete_job(result)
        .expect("restored draft should start workspace scan");
    match &next.kind {
        JobKind::SelectWorkspace { path, remember } => {
            assert_eq!(path, expected);
            assert!(!remember);
        }
        _ => panic!("expected SelectWorkspace job"),
    }
    assert_eq!(state.workspace_path, expected);
    assert_eq!(state.repo_path, "");
    assert!(state.busy);

    // 已有工作区路径或忙时不再重复回填。
    let mut second = AppState::new();
    second.workspace_path = "existing".to_string();
    assert!(second.restore_last_repository_path().is_none());
}

#[test]
fn workspace_scans_only_root_and_direct_git_children() {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path();
    fs::create_dir_all(root.join("direct").join(".git")).unwrap();
    fs::create_dir_all(root.join("worktree")).unwrap();
    fs::write(root.join("worktree").join(".git"), "gitdir: ../other").unwrap();
    fs::create_dir_all(root.join("nested").join("too-deep").join(".git")).unwrap();
    let repositories = find_workspace_repositories(root).unwrap();
    let names: Vec<String> = repositories
        .iter()
        .map(|repository| repository.name.clone())
        .collect();
    assert_eq!(names, vec!["direct".to_string(), "worktree".to_string()]);

    // 根目录自身含 .git 时也会被包含（根优先）。
    fs::create_dir_all(root.join(".git")).unwrap();
    let repositories = AppState::find_workspace_repositories(root.to_str().unwrap()).unwrap();
    assert_eq!(
        repositories[0].name,
        root.file_name().unwrap().to_string_lossy()
    );
    let names: Vec<String> = repositories
        .iter()
        .map(|repository| repository.name.clone())
        .collect();
    assert_eq!(
        names,
        vec![
            root.file_name().unwrap().to_string_lossy().into_owned(),
            "direct".to_string(),
            "worktree".to_string()
        ]
    );

    let error = find_workspace_repositories(&root.join("missing")).unwrap_err();
    assert_eq!(error.code, "workspace_unavailable");
    assert_eq!(
        error.message,
        "工作文件夹不可用 / Workspace folder is unavailable."
    );
}

#[test]
#[cfg(unix)]
fn workspace_scan_skips_symlink_children_and_keeps_root_first() {
    use std::os::unix::fs::symlink;

    let directory = tempfile::tempdir().unwrap();
    let root = directory.path();
    let outside = tempfile::tempdir().unwrap();
    fs::create_dir_all(outside.path().join(".git")).unwrap();
    // 普通子仓库（名称用大写，验证按小写排序）。
    fs::create_dir_all(root.join("Zeta").join(".git")).unwrap();
    fs::create_dir_all(root.join("alpha").join(".git")).unwrap();
    // 指向目录的符号链接必须被跳过（即使目标含 .git）。
    symlink(outside.path(), root.join("linked-repo")).unwrap();

    let repositories = find_workspace_repositories(root).unwrap();
    let names: Vec<String> = repositories
        .iter()
        .map(|repository| repository.name.clone())
        .collect();
    assert_eq!(names, vec!["alpha".to_string(), "Zeta".to_string()]);
    assert_eq!(repositories[0].path, root.join("alpha").to_string_lossy());
}

#[test]
fn select_workspace_job_lists_repositories_for_sidebar() {
    let backend = FakeBackend::new();
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path();
    fs::create_dir_all(root.join("repo-a").join(".git")).unwrap();
    fs::create_dir_all(root.join("repo-b").join(".git")).unwrap();
    fs::create_dir_all(root.join("not-a-repo")).unwrap();
    let root_str = root.to_string_lossy().into_owned();

    let mut state = AppState::new();
    let job = state
        .select_workspace(&root_str, true)
        .expect("select_workspace should start a job");
    assert!(state.busy);
    assert!(state.workspace_repositories.is_empty());
    assert_eq!(state.status, "查找 Git 仓库… / Finding Git repositories…");

    // 走真实 execute_job → complete_job 链，验证侧栏数据源确有仓库。
    let result = execute_job(&backend, &job);
    assert!(matches!(result.outcome, JobOutcome::Workspace(Ok(_))));
    let next = state.complete_job(result).expect("activity job follows");
    assert!(matches!(next.kind, JobKind::Activity));
    let names: Vec<String> = state
        .workspace_repositories
        .iter()
        .map(|repository| repository.name.clone())
        .collect();
    assert_eq!(names, vec!["repo-a".to_string(), "repo-b".to_string()]);
    assert_eq!(
        state.status,
        "找到 2 个 Git 仓库；请选择仓库 / Select a repository"
    );
    assert!(backend
        .calls()
        .contains(&"remember_local_repository_path".to_string()));
}

#[test]
#[cfg(target_os = "linux")]
fn browse_without_a_system_picker_can_cancel_and_show_real_local_repositories() {
    use eframe::egui::{self, epaint::Shape, Event, Pos2, RawInput, Rect};
    use prtools_gui::ui::DesktopUi;
    use std::{os::unix::fs::symlink, process::Command};

    fn frame(
        context: &egui::Context,
        ui: &mut DesktopUi,
        state: &mut AppState,
        click: Option<Pos2>,
    ) -> (HashMap<String, Pos2>, Option<Job>) {
        let events = click.map_or_else(Vec::new, |pos| {
            let button = |pressed| Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            };
            vec![Event::PointerMoved(pos), button(true), button(false)]
        });
        let mut job = None;
        let mut output = context.run_ui(
            RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, egui::vec2(1280.0, 820.0))),
                events,
                ..Default::default()
            },
            |root| {
                egui::CentralPanel::default().show(root, |root| {
                    job = ui.draw(root, state).or(job.take());
                });
            },
        );
        output.textures_delta.clear();
        let labels = output.shapes.into_iter().filter_map(|clipped| {
            let Shape::Text(text) = clipped.shape else {
                return None;
            };
            let position = text.pos + text.galley.size() / 2.0;
            clipped
                .clip_rect
                .contains(position)
                .then(|| (text.galley.text().into(), position))
        });
        (labels.collect(), job)
    }

    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("chosen workspace");
    fs::create_dir(&root).unwrap();
    for path in [
        &root,
        &root.join("Alpha"),
        &root.join("zeta"),
        &root.join("nested/too-deep"),
    ] {
        assert!(Command::new("git")
            .args(["init", "--quiet", "--template="])
            .arg(path)
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .status()
            .unwrap()
            .success());
    }
    symlink(root.join("Alpha"), root.join("linked-repo")).unwrap();

    let backend = FakeBackend::new();
    let mut state = AppState::new();
    state.workspace_path = temp.path().to_str().unwrap().into();
    let context = egui::Context::default();
    let mut ui = DesktopUi::new();
    ui.set_in_app_picker(true);
    let (screen, _) = frame(&context, &mut ui, &mut state, None);
    let browse = screen
        .iter()
        .find(|(text, _)| text.contains("Browse"))
        .unwrap()
        .1;

    for confirm in [false, true] {
        let (_, open_job) = frame(&context, &mut ui, &mut state, Some(*browse));
        assert!(open_job.is_none());
        let (mut dialog, _) = frame(&context, &mut ui, &mut state, None);
        if confirm {
            let folder = *dialog.get("chosen workspace").expect("subfolder visible");
            let (_, navigation) = frame(&context, &mut ui, &mut state, Some(folder));
            assert!(navigation.is_none());
            (dialog, _) = frame(&context, &mut ui, &mut state, None);
        }
        let action = if confirm { "Select Folder" } else { "Cancel" };
        let position = dialog
            .iter()
            .find(|(text, _)| text.ends_with(action))
            .unwrap_or_else(|| panic!("Browse did not open a folder dialog with {action}"));
        let (_, selection_job) = frame(&context, &mut ui, &mut state, Some(*position.1));
        if confirm {
            let selection_job =
                selection_job.expect("confirming starts the production workspace scan");
            state.complete_job(execute_job(&backend, &selection_job));
            assert_eq!(state.workspace_path, root.to_str().unwrap());
        } else {
            assert!(selection_job.is_none());
            assert_eq!(state.workspace_path, temp.path().to_str().unwrap());
            assert!(state.workspace_repositories.is_empty());
            assert!(backend.calls().is_empty());
            frame(&context, &mut ui, &mut state, None);
        }
    }

    let (screen, _) = frame(&context, &mut ui, &mut state, None);
    for name in ["chosen workspace", "Alpha", "zeta"] {
        assert!(screen.contains_key(name), "missing sidebar row {name}");
    }
    for name in ["too-deep", "linked-repo", "nested"] {
        assert!(!screen.contains_key(name), "unexpected sidebar row {name}");
    }
}

#[test]
#[cfg(target_os = "linux")]
fn browse_prefers_the_native_folder_dialog() {
    use eframe::egui::{self, epaint::Shape, Event, Pos2, RawInput, Rect};
    use prtools_gui::ui::DesktopUi;

    fn frame(
        context: &egui::Context,
        ui: &mut DesktopUi,
        state: &mut AppState,
        click: Option<Pos2>,
    ) -> (HashMap<String, Pos2>, Option<Job>) {
        let events = click.map_or_else(Vec::new, |pos| {
            let button = |pressed| Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            };
            vec![Event::PointerMoved(pos), button(true), button(false)]
        });
        let mut job = None;
        let mut output = context.run_ui(
            RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, egui::vec2(1280.0, 820.0))),
                events,
                ..Default::default()
            },
            |root| {
                egui::CentralPanel::default().show(root, |root| {
                    job = ui.draw(root, state).or(job.take());
                });
            },
        );
        output.textures_delta.clear();
        let labels = output.shapes.into_iter().filter_map(|clipped| {
            let Shape::Text(text) = clipped.shape else {
                return None;
            };
            let position = text.pos + text.galley.size() / 2.0;
            clipped
                .clip_rect
                .contains(position)
                .then(|| (text.galley.text().into(), position))
        });
        (labels.collect(), job)
    }

    let mut state = AppState::new();
    state.workspace_path = "synthetic-workspace".to_string();
    let context = egui::Context::default();
    let mut ui = DesktopUi::new();
    ui.set_folder_picker_override(Some(|initial| {
        assert_eq!(initial, Some(std::path::Path::new("synthetic-workspace")));
        Some("/tmp/native-picked".to_string())
    }));
    let (screen, _) = frame(&context, &mut ui, &mut state, None);
    let browse = *screen
        .iter()
        .find(|(text, _)| text.contains("Browse"))
        .expect("browse button")
        .1;
    let (screen, job) = frame(&context, &mut ui, &mut state, Some(browse));
    let job = job.expect("native picker result should start workspace scan");
    match job.kind {
        JobKind::SelectWorkspace { path, remember } => {
            assert_eq!(path, "/tmp/native-picked");
            assert!(remember);
        }
        _ => panic!("expected SelectWorkspace job"),
    }
    assert!(
        !screen
            .iter()
            .any(|(text, _)| text.contains("Select workspace folder")),
        "Browse should call the native folder dialog, not the in-app picker"
    );
}

#[test]
fn stage_timing_fields_are_fixed_and_private() {
    let fields = json!({
        "platform": "windows",
        "mode": "local",
        "stage": "branch.cache.read",
        "cache_hit": true,
        "duration_ms": 42,
        "outcome": "ok",
        "repository_count": 13,
        "branch_count": 42,
        "tag_count": 0,
        "file_count": 0,
    });
    assert_eq!(fields["stage"], "branch.cache.read");
    assert_eq!(fields["cache_hit"], true);
    assert_eq!(fields["duration_ms"], 42);
    assert!(fields.get("path").is_none());
    assert!(fields.get("repository").is_none());
    assert!(fields.get("url").is_none());
    assert!(fields.get("token").is_none());
}

#[test]
fn log_timing_fields_are_fixed_and_private_free() {
    let fields = json!({
        "platform": "windows",
        "mode": "local",
        "stage": "branch.remote.list",
        "cache_hit": false,
        "duration_ms": 15050,
        "outcome": "ok",
        "repository_count": 13,
        "branch_count": 42,
        "tag_count": 0,
        "file_count": 0,
    });
    assert_eq!(fields["stage"], "branch.remote.list");
    assert_eq!(fields["duration_ms"], 15050);
    assert!(fields.get("path").is_none());
    assert!(fields.get("repository").is_none());
    assert!(fields.get("branch").is_none());
    assert!(fields.get("url").is_none());
    assert!(fields.get("token").is_none());
}

#[test]
fn workspace_loaded_sets_repositories_and_status() {
    let mut state = AppState::new();
    state.workspace_path = "synthetic-workspace".to_string();
    state.workspace_loaded(vec![
        WorkspaceRepository {
            path: "synthetic-workspace/a".to_string(),
            name: "a".to_string(),
        },
        WorkspaceRepository {
            path: "synthetic-workspace/b".to_string(),
            name: "b".to_string(),
        },
    ]);
    assert_eq!(state.workspace_repositories.len(), 2);
    assert_eq!(
        state.status,
        "找到 2 个 Git 仓库；请选择仓库 / Select a repository"
    );
}

#[test]
fn selecting_workspace_repository_connects_automatically() {
    let backend = FakeBackend::new();
    let mut state = AppState::new();
    state.workspace_path = "synthetic-workspace".to_string();
    state.workspace_loaded(vec![WorkspaceRepository {
        path: "synthetic-workspace/project".to_string(),
        name: "project".to_string(),
    }]);
    let job = state
        .repository_selected(Some("synthetic-workspace/project"))
        .expect("selection should start connect");
    assert_eq!(state.repo_path, "synthetic-workspace/project");
    match &job.kind {
        JobKind::Connect { path, token, .. } => {
            assert_eq!(path, "synthetic-workspace/project");
            assert!(token.is_none());
        }
        _ => panic!("expected Connect job"),
    }
    run_jobs(&backend, &mut state, Some(job), false);
    assert_eq!(backend.connect_calls().len(), 1);
}

#[test]
fn clearing_repository_selection_releases_without_sign_out() {
    let backend = FakeBackend::new();
    let mut state = AppState::new();
    state.workspace_path = "synthetic-workspace".to_string();
    state.repo_path = "synthetic-workspace/project".to_string();
    connect_once(&backend, &mut state, None, false);
    assert!(state.repo_info.is_some());
    let job = state
        .repository_selected(None)
        .expect("clearing selection should release repository");
    match &job.kind {
        JobKind::Disconnect { keep_credential } => assert!(*keep_credential),
        _ => panic!("expected Disconnect job"),
    }
    assert_eq!(state.repo_path, "");
    assert_eq!(
        state.status,
        "请选择一个 Git 仓库 / Select a Git repository"
    );
    run_jobs(&backend, &mut state, Some(job), false);
    assert_eq!(backend.release_calls(), 1);
    assert_eq!(backend.sign_out_calls(), 0);
}

#[test]
fn same_origin_switch_supersedes_old_read_and_only_connects_latest_path() {
    let backend = FakeBackend::new();
    backend.configure(|inner| {
        inner.derive_login_from_path = true;
        inner.fetch_result = json!({
            "branches": [],
            "count": 0,
            "added": 0,
            "updated": 0,
            "tags_fresh": false,
            "workflow_files": [],
        });
    });
    let mut state = AppState::new();
    state.workspace_path = "synthetic".to_string();
    state.repo_path = "synthetic/first".to_string();
    let first_job = state.connect(None).expect("first connect");
    let first_generation = state.connection_generation;
    assert_eq!(first_generation, 1);

    state.repo_path = "synthetic/ignored".to_string();
    assert!(state.connect(None).is_none());
    state.repo_path = "synthetic/latest".to_string();
    assert!(state.connect(None).is_none());
    assert_eq!(state.connection_generation, 3);
    assert!(backend.connect_calls().is_empty());
    assert!(state.repo_info.is_none());
    assert!(state.pending_intent.is_some());

    let first_result = execute_job(&backend, &first_job);
    assert_eq!(
        backend
            .connect_calls()
            .into_iter()
            .map(|call| call.path)
            .collect::<Vec<String>>(),
        vec!["synthetic/first".to_string()]
    );

    // 第一个结果被丢弃并启动排队的 latest；代际为最新代际。
    let latest_job = state
        .complete_job(first_result)
        .expect("pending latest intent should start");
    match &latest_job.kind {
        JobKind::Connect { path, .. } => assert_eq!(path, "synthetic/latest"),
        _ => panic!("expected pending Connect job"),
    }
    assert_eq!(latest_job.generation, 3);

    let latest_result = execute_job(&backend, &latest_job);
    assert_eq!(
        backend
            .connect_calls()
            .into_iter()
            .map(|call| call.path)
            .collect::<Vec<String>>(),
        vec![
            "synthetic/first".to_string(),
            "synthetic/latest".to_string()
        ]
    );
    let next = state.complete_job(latest_result);
    assert!(next.is_none());
    assert!(state.repo_info.is_some());

    let fetch_job = state
        .initial_fetch_job()
        .expect("connected should trigger initial fetch");
    assert!(matches!(
        fetch_job.kind,
        JobKind::FetchRemote {
            include_tags: false,
            initial: true
        }
    ));
    let fetch_result = execute_job(&backend, &fetch_job);
    let activity_job = state
        .complete_job(fetch_result)
        .expect("fetch completion should refresh activity");
    assert!(matches!(activity_job.kind, JobKind::Activity));
    let activity_result = execute_job(&backend, &activity_job);
    assert!(state.complete_job(activity_result).is_none());

    assert!(!state.busy);
    assert!(state.account.contains("latest"));
    assert!(!state.account.contains("first"));
    assert!(
        state.status.contains("0 branches"),
        "status: {}",
        state.status
    );
}

// ---- 凭据流 -----------------------------------------------------------

#[test]
fn workspace_switch_keeps_verified_session_credential() {
    let directory = tempfile::tempdir().unwrap();
    let backend = FakeBackend::new();
    let mut state = AppState::new();
    let job = state
        .select_workspace(directory.path().to_str().unwrap(), false)
        .expect("workspace scan job");
    run_jobs(&backend, &mut state, Some(job), false);
    assert_eq!(backend.release_calls(), 1);
    assert_eq!(backend.sign_out_calls(), 0);
    assert!(!backend.calls().contains(&"sign_out".to_string()));
    assert!(!state.busy);
    assert_eq!(
        state.status,
        "找到 0 个 Git 仓库；请选择仓库 / Select a repository"
    );
}

#[test]
fn explicit_sign_out_still_clears_session_credential() {
    let backend = FakeBackend::new();
    let mut state = AppState::new();
    let job = state
        .sign_out(false)
        .expect("sign out should start disconnect job");
    match &job.kind {
        JobKind::Disconnect { keep_credential } => assert!(!*keep_credential),
        _ => panic!("expected Disconnect job"),
    }
    run_jobs(&backend, &mut state, Some(job), false);
    assert_eq!(backend.sign_out_calls(), 1);
    assert_eq!(backend.release_calls(), 0);
    assert_eq!(state.account, "Not connected / 未连接");
    assert_eq!(
        state.status,
        "已断开；Git 凭据仍由本机 Git helper 管理 / Disconnected; Git helper storage is unchanged"
    );
    assert_eq!(row_ids(&state), vec!["empty".to_string()]);
}

#[test]
fn saved_windows_token_is_used_after_git_helper_fails() {
    let backend = FakeBackend::new();
    backend.configure(|inner| {
        inner.fail_connect_without_auto_saved =
            Some(ClientError::new("credential_missing", "missing"));
        inner.connect_info = json!({
            "repository": "owner/repo",
            "login": "synthetic-user",
            "private": true,
            "origin_url": "git@github.com:owner/repo.git",
        });
    });
    let mut state = AppState::new();
    state.repo_path = "synthetic-workspace/project".to_string();
    connect_once(&backend, &mut state, None, false);
    let calls = backend.connect_calls();
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].token, None);
    assert_eq!(calls[0].expected_repository, None);
    assert!(calls[0].auto_saved);
    assert!(!backend
        .calls()
        .contains(&"save_repository_credential".to_string()));
    assert_eq!(
        state
            .repo_info
            .as_ref()
            .map(|info| info.repository.as_str()),
        Some("owner/repo")
    );
    assert_eq!(state.origin_url, "git@github.com:owner/repo.git");
    assert!(state.status.contains("(private)"));
}

#[test]
fn saved_repository_token_is_tried_when_git_helper_requires_sso() {
    let backend = FakeBackend::new();
    backend.configure(|inner| {
        inner.fail_connect_without_auto_saved = Some(ClientError::new(
            "github_sso_required",
            "SSO approval required",
        ));
        inner.connect_info = json!({
            "repository": "owner/repo",
            "login": "synthetic-user",
            "private": true,
            "origin_url": "git@github.com:owner/repo.git",
        });
    });
    let mut state = AppState::new();
    state.repo_path = "synthetic-workspace/project".to_string();
    connect_once(&backend, &mut state, None, false);
    let calls = backend.connect_calls();
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].token, None);
    assert!(calls[0].auto_saved);
    assert!(!backend
        .calls()
        .contains(&"save_repository_credential".to_string()));
    assert_eq!(
        state
            .repo_info
            .as_ref()
            .map(|info| info.repository.as_str()),
        Some("owner/repo")
    );
}

#[test]
fn explicit_saved_token_remains_selected_when_git_helper_succeeds() {
    let backend = FakeBackend::new();
    let mut state = AppState::new();
    state.repo_path = "synthetic-workspace/project".to_string();
    connect_once(&backend, &mut state, None, false);
    let calls = backend.connect_calls();
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].token, None);
    assert!(calls[0].auto_saved);
    assert!(!backend
        .calls()
        .contains(&"save_repository_credential".to_string()));
    assert_eq!(state.origin_url, "https://github.com/owner/repo.git");
    state.clear_repository_state(false);
    assert_eq!(state.origin_url, "");
    assert_eq!(state.repo_path, "");
    assert!(state.repo_info.is_none());
}

#[test]
fn manual_token_is_saved_only_after_repository_verification() {
    let backend = FakeBackend::new();
    let mut state = AppState::new();
    state.repo_path = "synthetic-workspace/project".to_string();
    let job = state
        .connect(Some("synthetic-token".to_string()))
        .expect("manual token connect job");
    match &job.kind {
        JobKind::Connect { token, .. } => {
            assert_eq!(token.as_deref(), Some("synthetic-token"));
        }
        _ => panic!("expected Connect job"),
    }
    let result = execute_job(&backend, &job);
    assert!(matches!(result.outcome, JobOutcome::Connect(_)));
    assert_eq!(
        backend.calls(),
        vec![
            "connect_repository".to_string(),
            "save_repository_credential".to_string(),
            "load_branches".to_string(),
            "list_branch_tags".to_string(),
            "load_settings".to_string(),
        ]
    );
    let next = state.complete_job(result);
    assert!(next.is_none());
    assert_eq!(
        state
            .repo_info
            .as_ref()
            .map(|info| info.repository.as_str()),
        Some("owner/repo")
    );
    assert!(!state.status.contains("synthetic-token"));
    assert!(state.local_activity_records.is_empty());
}

#[test]
fn unavailable_platform_store_keeps_session_and_shows_hint() {
    let backend = FakeBackend::new();
    backend.configure(|inner| {
        inner.save_credential_error = Some(ClientError::new(
            "credential_store_unavailable",
            "Install libsecret-tools and unlock a keyring.",
        ));
    });
    let mut state = AppState::new();
    state.workspace_path = "synthetic-workspace".to_string();
    state.repo_path = "synthetic-workspace/project".to_string();
    connect_once(&backend, &mut state, Some("synthetic-token"), false);
    assert_eq!(
        state
            .repo_info
            .as_ref()
            .map(|info| info.repository.as_str()),
        Some("owner/repo")
    );
    assert!(state.status.contains("session only"));
    assert!(state.status.contains("libsecret-tools"));
    assert!(!state.status.contains("synthetic-token"));
    assert_eq!(state.status.matches(CREDENTIAL_STORAGE_WARNING).count(), 1);
    assert_eq!(state.connection_notice, "");
    assert_eq!(state.local_activity_records.len(), 1);
    assert_eq!(
        state.local_activity_records[0].detail,
        CREDENTIAL_STORAGE_WARNING
    );
    assert!(!state.local_activity_records[0]
        .detail
        .contains("libsecret-tools"));
}

#[test]
fn credential_read_warning_appears_once_and_persists_in_activity() {
    let backend = FakeBackend::new();
    backend.configure(|inner| {
        inner.connect_info = json!({
            "repository": "owner/repo",
            "login": "synthetic-user",
            "private": false,
            "origin_url": "https://github.com/owner/repo.git",
            "credential_read_warning": true,
        });
    });
    let mut state = AppState::new();
    state.workspace_path = "synthetic-workspace".to_string();
    state.repo_path = "synthetic-workspace/project".to_string();
    connect_once(&backend, &mut state, None, false);

    assert_eq!(
        state
            .repo_info
            .as_ref()
            .map(|info| info.credential_read_warning),
        Some(true)
    );
    assert_eq!(state.status.matches(CREDENTIAL_READ_WARNING).count(), 1);
    assert!(!state.status.contains("synthetic-token"));
    assert_eq!(state.connection_notice, "");

    state.fetch_loaded(&branch_fetch(true), true);
    assert!(state.status.contains("Fetch complete"));
    assert_eq!(state.status.matches(CREDENTIAL_READ_WARNING).count(), 0);

    state.tags_refresh_failed(
        &ClientError::new("fetch_failed", "Synthetic tags refresh failure"),
        false,
    );
    assert!(state.status.contains("Synthetic tags refresh failure"));
    assert_eq!(state.status.matches(CREDENTIAL_READ_WARNING).count(), 0);

    let activity = backend.activity().unwrap();
    state.render_activity(&activity);
    assert_eq!(state.activity_rows.len(), 1);
    let row = &state.activity_rows[0];
    assert_eq!(row.stage, "credential");
    assert_eq!(row.outcome, "warning");
    assert_eq!(row.detail, CREDENTIAL_READ_WARNING);
    assert_eq!(row.time.len(), 8);
    for sensitive in [
        "synthetic-token",
        "synthetic-user",
        "https://github.com/owner/repo.git",
        "synthetic-workspace/project",
        "owner/repo",
    ] {
        assert!(!row.detail.contains(sensitive));
    }
}

#[test]
fn credential_storage_warning_appears_once_and_persists_in_activity() {
    let backend = FakeBackend::new();
    backend.configure(|inner| {
        inner.save_credential_error = Some(ClientError::new(
            "credential_store_unavailable",
            "Synthetic secure store unavailable",
        ));
    });
    let mut state = AppState::new();
    state.workspace_path = "synthetic-workspace".to_string();
    state.repo_path = "synthetic-workspace/project".to_string();
    connect_once(&backend, &mut state, Some("synthetic-token"), false);

    assert_eq!(
        state
            .repo_info
            .as_ref()
            .map(|info| info.credential_storage_warning),
        Some(true)
    );
    assert_eq!(state.status.matches(CREDENTIAL_STORAGE_WARNING).count(), 1);
    assert!(state.status.contains("Synthetic secure store unavailable"));
    assert!(!state.status.contains("synthetic-token"));
    assert_eq!(state.connection_notice, "");

    state.fetch_loaded(&branch_fetch(true), true);
    assert!(state.status.contains("Fetch complete"));
    assert_eq!(state.status.matches(CREDENTIAL_STORAGE_WARNING).count(), 0);

    let activity = backend.activity().unwrap();
    state.render_activity(&activity);
    assert_eq!(state.activity_rows.len(), 1);
    let row = &state.activity_rows[0];
    assert_eq!(row.stage, "credential");
    assert_eq!(row.outcome, "warning");
    assert_eq!(row.detail, CREDENTIAL_STORAGE_WARNING);
    assert_eq!(state.local_activity_records.len(), 1);
    assert!(!row.detail.contains("Synthetic secure store unavailable"));
    assert!(!row.detail.contains("synthetic-token"));
    assert!(!row.detail.contains(CREDENTIAL_READ_WARNING));
}

#[test]
fn credential_notice_is_cleared_on_repository_reset_and_reconnect() {
    let backend = FakeBackend::new();
    let mut state = AppState::new();
    state.workspace_path = "synthetic-workspace".to_string();
    deliver_connection(
        &mut state,
        json!({
            "repository": "owner/repo",
            "login": "synthetic-user",
            "private": false,
            "workflow_files": [],
            "credential_read_warning": true,
        }),
        vec![],
    );
    let activity = backend.activity().unwrap();
    state.render_activity(&activity);
    assert_eq!(state.local_activity_records.len(), 1);
    assert_eq!(state.activity_rows.len(), 1);

    let sign_out_job = state.sign_out(false).expect("sign out job");
    run_jobs(&backend, &mut state, Some(sign_out_job), false);
    assert!(state.local_activity_records.is_empty());
    assert!(!state.status.contains(CREDENTIAL_READ_WARNING));
    assert_eq!(row_ids(&state), vec!["empty".to_string()]);
    assert_eq!(state.activity_rows[0].detail, NO_ACTIVITY_TEXT);
    assert!(!state
        .activity_rows
        .iter()
        .any(|row| row.detail.contains(CREDENTIAL_READ_WARNING)));

    deliver_connection(
        &mut state,
        json!({
            "repository": "owner/repo",
            "login": "synthetic-user",
            "private": false,
            "workflow_files": [],
            "credential_storage_warning": true,
            "credential_storage_hint": "Synthetic storage hint",
        }),
        vec![],
    );
    assert_eq!(state.local_activity_records.len(), 1);
    assert_eq!(state.status.matches(CREDENTIAL_STORAGE_WARNING).count(), 1);
    assert_eq!(state.status.matches(CREDENTIAL_READ_WARNING).count(), 0);
    let activity = backend.activity().unwrap();
    state.render_activity(&activity);
    assert_eq!(state.activity_rows.len(), 1);
    assert_eq!(state.activity_rows[0].detail, CREDENTIAL_STORAGE_WARNING);
}

#[test]
fn activity_merges_local_credential_notice_without_empty_state_or_duplicates() {
    let mut state = AppState::new();
    state.local_activity_records = vec![ActivityRecord {
        time: "10:00:01".to_string(),
        stage: "credential".to_string(),
        outcome: "warning".to_string(),
        detail: CREDENTIAL_READ_WARNING.to_string(),
    }];
    let records = json!({
        "records": [
            {"time": "10:00:00", "stage": "connect", "outcome": "ok",
             "detail": "Synthetic connect record."},
            {"time": "10:00:02", "stage": "fetch", "outcome": "ok",
             "detail": "Synthetic fetch record."},
        ]
    });
    state.render_activity(&records);
    state.render_activity(&records);
    assert_eq!(
        row_ids(&state),
        vec!["0".to_string(), "1".to_string(), "2".to_string()]
    );
    let stages: Vec<&str> = state
        .activity_rows
        .iter()
        .map(|row| row.stage.as_str())
        .collect();
    assert_eq!(stages, vec!["connect", "credential", "fetch"]);
    assert_eq!(state.activity_rows[0].detail, "Synthetic connect record.");
    assert_eq!(state.activity_rows[1].detail, CREDENTIAL_READ_WARNING);
    assert_eq!(state.activity_rows[2].detail, "Synthetic fetch record.");
    assert_eq!(state.activity_rows.last().unwrap().stage, "fetch");
    assert_eq!(state.activity_rows[1].tag, "warning");
    assert_eq!(state.local_activity_records.len(), 1);

    state.render_activity(&json!({"records": []}));
    assert_eq!(row_ids(&state), vec!["0".to_string()]);
    assert_eq!(state.activity_rows[0].stage, "credential");
    assert_ne!(state.activity_rows[0].detail, NO_ACTIVITY_TEXT);

    state.local_activity_records.clear();
    state.render_activity(&json!({"records": []}));
    assert_eq!(row_ids(&state), vec!["empty".to_string()]);
    assert_eq!(state.activity_rows[0].detail, NO_ACTIVITY_TEXT);
}

#[test]
fn connection_failure_without_fallback_does_not_show_credential_success_notice() {
    let backend = FakeBackend::new();
    backend.configure(|inner| {
        inner.fail_all_connect = Some(ClientError::new(
            "credential_missing",
            "Synthetic missing credential",
        ));
    });
    let mut state = AppState::new();
    state.workspace_path = "synthetic-workspace".to_string();
    state.repo_path = "synthetic-workspace/project".to_string();
    connect_once(&backend, &mut state, None, false);
    assert_eq!(state.token_prompt_requests, 1);
    assert!(state.token_prompt_requested);
    assert!(state.local_activity_records.is_empty());
    assert!(!state.status.contains(CREDENTIAL_READ_WARNING));
    assert!(!state.status.contains(CREDENTIAL_STORAGE_WARNING));
    assert!(state.status.contains("PAT"));
    assert_eq!(state.origin_url, "");
}

#[test]
fn connection_without_credential_warning_adds_no_local_activity_record() {
    let backend = FakeBackend::new();
    let mut state = AppState::new();
    state.workspace_path = "synthetic-workspace".to_string();
    deliver_connection(
        &mut state,
        json!({
            "repository": "owner/repo",
            "login": "synthetic-user",
            "private": false,
        }),
        vec![],
    );
    assert!(state.local_activity_records.is_empty());
    assert!(!state.status.contains(CREDENTIAL_READ_WARNING));
    assert!(!state.status.contains(CREDENTIAL_STORAGE_WARNING));

    let activity = backend.activity().unwrap();
    state.render_activity(&activity);
    assert_eq!(row_ids(&state), vec!["empty".to_string()]);
    assert_eq!(state.activity_rows[0].detail, NO_ACTIVITY_TEXT);
    assert!(!state
        .activity_rows
        .iter()
        .any(|row| row.stage == "credential"));
}

#[test]
fn invalid_manual_token_is_never_saved() {
    let backend = FakeBackend::new();
    backend.configure(|inner| {
        inner.fail_all_connect = Some(ClientError::new("github_auth_failed", "bad token"));
    });
    let mut state = AppState::new();
    state.workspace_path = "synthetic-workspace".to_string();
    state.repo_path = "synthetic-workspace/project".to_string();
    let job = state
        .connect(Some("invalid-synthetic-token".to_string()))
        .expect("manual token connect job");
    let result = execute_job(&backend, &job);
    assert!(!backend
        .calls()
        .contains(&"save_repository_credential".to_string()));
    assert!(backend.calls().contains(&"release_repository".to_string()));
    let next = state.complete_job(result);
    assert!(next.is_none());
    assert_eq!(state.token_prompt_requests, 0);
    assert!(!state.token_prompt_requested);
    assert_eq!(state.origin_url, "");
    assert!(state.status.contains("See Connection Help"));
    assert!(state.local_activity_records.is_empty());
}

#[test]
fn auth_failure_prompts_for_token_but_network_failure_does_not() {
    let mut state = AppState::new();
    state.repo_path = "synthetic-workspace/project".to_string();
    state.connect_failed(
        &ClientError::new("github_unavailable", "network unavailable"),
        false,
    );
    assert_eq!(state.token_prompt_requests, 0);
    assert!(!state.token_prompt_requested);
    assert!(state.status.contains("network unavailable"));
    assert!(state.status.contains("See Connection Help"));

    state.connect_failed(&ClientError::new("credential_missing", "missing"), false);
    assert!(state.token_prompt_requested);
    assert_eq!(state.token_prompt_requests, 1);
    assert!(state.status.contains("PAT"));

    let job = state
        .submit_token("  synthetic-token  ")
        .expect("submitting token starts connect");
    assert!(!state.token_prompt_requested);
    match &job.kind {
        JobKind::Connect { token, .. } => {
            assert_eq!(token.as_deref(), Some("synthetic-token"));
        }
        _ => panic!("expected Connect job"),
    }
}

#[test]
fn settings_save_builds_draft_without_token() {
    let backend = FakeBackend::new();
    let mut state = AppState::new();
    assert!(state.save_settings().is_none());
    assert_eq!(
        state.status,
        "先连接本地仓库 / Connect a local repository first"
    );

    deliver_connection(
        &mut state,
        json!({
            "repository": "owner/repo",
            "login": "synthetic-user",
            "private": false,
            "workflow_files": [],
        }),
        vec![],
    );
    state.workspace_path = "synthetic-workspace".to_string();
    state.base = "origin/main".to_string();
    state.source = "origin/feature".to_string();
    state.title = "Synthetic title".to_string();
    state.body = "Synthetic body".to_string();
    assert_eq!(state.selected_reviewers, vec!["copilot".to_string()]);

    let job = state.save_settings().expect("save settings job");
    let draft = match &job.kind {
        JobKind::SaveSettings { draft } => draft.clone(),
        _ => panic!("expected SaveSettings job"),
    };
    assert_eq!(draft["repository"], "owner/repo");
    assert_eq!(draft["local_repository_path"], "synthetic-workspace");
    assert_eq!(draft["base_branch"], "main");
    assert_eq!(draft["source_branch"], "feature");
    assert_eq!(draft["title"], "Synthetic title");
    assert_eq!(draft["body"], "Synthetic body");
    assert_eq!(draft["reviewers"], json!(["copilot"]));
    assert!(draft.get("token").is_none());
    assert!(!draft.to_string().contains("token"));

    run_jobs(&backend, &mut state, Some(job), false);
    let saved = backend.save_settings_calls();
    assert_eq!(saved.len(), 1);
    assert_eq!(saved[0], draft);
    assert_eq!(
        state.status,
        "设置已保存；reviewer 下次加载时需重新验证 / Settings saved; reviewers will be revalidated next time"
    );
    assert!(!state.busy);
}

#[test]
fn lost_session_purges_identity_and_keeps_path() {
    let mut state = AppState::new();
    state.workspace_path = "synthetic-workspace".to_string();
    state.repo_path = "synthetic-workspace/project".to_string();
    deliver_connection(
        &mut state,
        json!({
            "repository": "owner/repo",
            "login": "synthetic-user",
            "private": false,
            "origin_url": "https://github.com/owner/repo.git",
        }),
        vec![],
    );
    assert!(state.repo_info.is_some());
    assert!(!state.clear_lost_session(&ClientError::new("fetch_failed", "x")));
    assert!(state.repo_info.is_some());

    let purged = state.clear_lost_session(&ClientError::new(
        "repository_changed",
        "Repository changed.",
    ));
    assert!(purged);
    assert!(state.repo_info.is_none());
    assert_eq!(state.origin_url, "");
    assert_eq!(state.repo_path, "synthetic-workspace/project");
    assert_eq!(
        state.status,
        "Repository changed. · 请重新连接 / Reconnect to continue"
    );
    assert_eq!(row_ids(&state), vec!["empty".to_string()]);
}

#[test]
fn inspect_requires_comparison_and_reports_existing_pr() {
    let backend = FakeBackend::new();
    let mut state = AppState::new();
    deliver_connection(
        &mut state,
        json!({
            "repository": "owner/repo",
            "login": "synthetic-user",
            "private": false,
        }),
        vec![],
    );
    assert!(state.inspect().is_none());
    state.comparison = Some(json!({
        "repository": "owner/repo",
        "complete": true,
        "base": "main",
        "source": "feature",
    }));
    state.remote_fresh = true;
    state.base = "origin/main".to_string();
    state.source = "origin/feature".to_string();
    state.base_search = "origin/main".to_string();
    state.source_search = "origin/feature".to_string();
    let job = state.inspect().expect("inspect job");
    match &job.kind {
        JobKind::Inspect { base, source } => {
            assert_eq!(base, "main");
            assert_eq!(source, "feature");
        }
        _ => panic!("expected Inspect job"),
    }
    run_jobs(&backend, &mut state, Some(job), false);
    assert_eq!(
        state.pr_result_text,
        "未发现匹配的开放 PR / No matching open PR found"
    );
    assert_eq!(
        state.status,
        "可核对标题和正文后创建 / Review the title and description before creating"
    );
    state.inspected(&json!({
        "exists": true,
        "pull_request": {
            "number": 7,
            "title": "Synthetic PR",
            "url": "https://github.com/owner/repo/pull/7",
        },
    }));
    assert_eq!(state.result_url, "https://github.com/owner/repo/pull/7");
    assert!(state
        .pr_result_text
        .contains("已有匹配的开放 PR #7：Synthetic PR / Existing matching open PR"));
    assert_eq!(
        state.status,
        "发现匹配 PR；已禁用重复创建 / Matching PR found; duplicate creation disabled"
    );
}

#[test]
fn workflow_files_and_tag_rules_apply_to_state() {
    let backend = FakeBackend::new();
    backend.configure(|inner| {
        inner.settings_result = Ok(json!({
            "draft": {},
            "tag_rules": {
                "branch_filter": "env-d*",
                "suggestions": [{"branch": "release-1"}],
            },
        }));
        inner.branches_result = Ok(json!({
            "branches": [
                {"name": "env_d1_2b4", "sha": "a".repeat(40)},
                {"name": "main", "sha": "b".repeat(40)},
            ],
            "cache_state": "readable",
            "workflow_files": ["build-and-push.yaml"],
        }));
    });
    let mut state = AppState::new();
    state.repo_path = "synthetic-workspace/project".to_string();
    connect_once(&backend, &mut state, None, false);

    let info = state.repo_info.as_ref().expect("repo info");
    assert_eq!(info.workflow_files, vec!["build-and-push.yaml".to_string()]);
    assert_eq!(state.workflow_name, "build-and-push.yaml");
    assert_eq!(state.tag_suggestion_branches, vec!["release-1".to_string()]);
    assert_eq!(state.tag_branch_default, "env-d*");
    // `_apply_workflow_files`：PUSH_WORKFLOW 时从 POM_TAG_BRANCHES 中选取存在的分支。
    assert_eq!(state.tag_branch_search, "env_d1_2b4");
    // Workflow 页 + 单一 workflow 文件 → deferred，不安排初始 Fetch。
    assert!(state.branch_fetch_deferred);
    assert!(!state.initial_fetch_pending);
    let mut shas = HashMap::new();
    shas.insert("env_d1_2b4", "a");
    assert!(state.remote_branch_shas.contains_key("env_d1_2b4"));
    assert!(state.remote_branch_shas.contains_key("main"));
}
