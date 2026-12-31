//! GUI headless 状态机（不依赖 egui / 线程）。
//!
//! 语义权威：`prtools/app/desktop_gui.py`
//! - 窗口/导航与初始状态：:78-230、:311-339；
//! - 启动回填上次工作区：:758-770；
//! - 工作区扫描（仅根和直接子目录）：:691-743；
//! - 选择仓库自动连接：:730-743；
//! - 连接/凭据流：:771-1006；
//! - Activity 合并本地凭据通知：:3278-3306；
//! - 设置保存：:3476-3492；`tag_rules` / `workflow_files` 应用：:866-885；
//! - 断开/重置状态：:3677-3791；丢失会话：:4159-4168；
//! - Inspect 结果展示：:3493-3515；
//! - G1b 分支选择器/自动保存/Compare/Inspect：:886-1006、:3118-3224、:3708-3905；
//! - Changes 文件树/Patch 与 Commits 列表/详情：:3225-3277、:3313-3401；
//! - Fetch 结果与 Activity：:1040-1124、:3278-3306；
//! - G2 PR 页面 / 审核人 / 创建流程：:3402-3474、:3493-3515、:3516-3675、
//!   :3943-3986、:3708-3791。
//!
//! 设计：
//! - 状态机自身不执行后端调用：用户动作返回待执行的 [`Job`]，结果通过
//!   [`AppState::complete_job`] 送回（对应 Python `_run_async` + `events` 队列）；
//! - `complete_job` 返回随后需要执行的 [`Job`]（排队意图、自动 Activity 刷新等），
//!   与 Python `_drain_events` 的语义一致；
//! - 异步线程 / channel 调度见 `crate::runtime`（egui App 使用），测试同步驱动。
//!
//! 凭据硬规则：本状态树中**不存在** Token 字段。手输 Token 只出现在瞬时
//! [`JobKind::Connect`] 里，执行完即丢弃；状态只保留 `credential_*_warning`
//! 标志与本地活动通知（提示文案不含 token/路径/仓库名）。

use std::collections::{HashMap, HashSet};
use std::path::Path;

use serde_json::{json, Map, Value};

use crate::ipc::ClientError;
use crate::tag_state::{
    uses_pom_tag_suggestion, TagDialog, TagErrorDialog, TagRow, TagScheduled, TagScope,
    TagWorkflowContext, REACHABLE_TAG_LIMIT,
};
use crate::workflow_state::{WorkflowDetailTicket, WorkflowRowView, WorkflowRunTicket};

/// 凭据存储不可用提示（逐字对齐 desktop_gui.py:31-34）。
pub const CREDENTIAL_STORAGE_WARNING: &str = "连接成功；但 Token 未能安全保存，仅本次会话可用 / \
Connected successfully; token not saved; session only";
/// 保存凭据不可读、已回退 Git helper 提示（逐字对齐 desktop_gui.py:35-38）。
pub const CREDENTIAL_READ_WARNING: &str = "连接成功；但保存的安全凭据不可读，已使用 Git 凭据回退 / \
Connected successfully; saved secure credentials unavailable, Git credential fallback used";

/// `PUSH_WORKFLOW`（desktop_backend.py:103）。
pub const PUSH_WORKFLOW: &str = "build-and-push.yaml";
/// `DEPLOY_WORKFLOW`（desktop_backend.py:102）。
pub const DEPLOY_WORKFLOW: &str = "build-and-deploy.yaml";
/// `POM_TAG_BRANCHES`（desktop_backend.py:104）。
pub const POM_TAG_BRANCHES: [&str; 3] = ["env-d2-2b4", "env_d1_2b4", "env-d1-2b4"];

// ---- G4 Workflow 页常量（desktop_gui.py:43-49，逐字） --------------------

/// 环境过滤选项（desktop_gui.py:43）：key 为 `None` 表示全部。
pub const WORKFLOW_ENVIRONMENTS: [(Option<&str>, &str); 3] = [
    (None, "全部 / All"),
    (Some("d1"), "D1"),
    (Some("t1"), "T1"),
];
/// 状态过滤选项（desktop_gui.py:44）。
pub const WORKFLOW_STATUSES: [&str; 2] = ["仅成功 / Succeeded", "全部状态 / All statuses"];
/// 未选中运行时的详情占位（desktop_gui.py:45）。
pub const WORKFLOW_SELECT_RUN: &str = "选择运行查看详情 / Select a run to view details";
/// 环境过滤无匹配（desktop_gui.py:46）。
pub const WORKFLOW_NO_MATCH: &str = "已加载记录无匹配 / No match in loaded records";
/// 无运行记录（desktop_gui.py:47）。
pub const WORKFLOW_EMPTY: &str = "没有可显示的 Tag 运行记录 / No matching tag runs";
/// 视为失败的 Job 状态（desktop_gui.py:48）。
pub const WORKFLOW_JOB_FAILURES: [&str; 5] = [
    "failure",
    "cancelled",
    "timed_out",
    "action_required",
    "startup_failure",
];
/// 终态 Job 状态（desktop_gui.py:49）。
pub const WORKFLOW_JOB_TERMINAL: [&str; 9] = [
    "failure",
    "cancelled",
    "timed_out",
    "action_required",
    "startup_failure",
    "success",
    "skipped",
    "neutral",
    "stale",
];

/// 初始状态栏（desktop_gui.py:203）。
pub const INITIAL_STATUS: &str = "选择本地 GitHub 仓库，然后连接 / Select a local GitHub repository";
/// 未连接账号文案（desktop_gui.py:182）。
pub const NOT_CONNECTED: &str = "Not connected / 未连接";
/// 空白 Activity 占位（desktop_gui.py:3292-3293）。
pub const NO_ACTIVITY_TEXT: &str = "No activity yet / 暂无运行记录";

/// 对比文件分组（desktop_backend.py:107-110）。
pub const FILE_GROUP_BASE_ONLY: &str = "base_only";
pub const FILE_GROUP_SOURCE_ONLY: &str = "source_only";
pub const FILE_GROUP_BOTH: &str = "both";
pub const FILE_GROUP_ORDER: [&str; 3] = [
    FILE_GROUP_BASE_ONLY,
    FILE_GROUP_SOURCE_ONLY,
    FILE_GROUP_BOTH,
];

/// 对比文件分组归类（desktop_backend.py:113-119）。
pub fn classify_compared_file(status: &str) -> &'static str {
    if status == "removed" {
        FILE_GROUP_BASE_ONLY
    } else if status == "added" {
        FILE_GROUP_SOURCE_ONLY
    } else {
        FILE_GROUP_BOTH
    }
}

/// 分支选择器字段（Base / Source）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BranchField {
    Base,
    Source,
}

impl BranchField {
    /// 稳定字段名（`"base"` / `"source"`），用于 UI 状态盐与查找。
    pub fn as_str(self) -> &'static str {
        match self {
            BranchField::Base => "base",
            BranchField::Source => "source",
        }
    }

    /// 两字段顺序：Base 先、Source 后。
    pub const ALL: [BranchField; 2] = [BranchField::Base, BranchField::Source];
}

/// PR 草稿上下文 `(repository, base, source)`（desktop_gui.py:929、:3155）。
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct DraftContext {
    pub repository: String,
    pub base: Option<String>,
    pub source: Option<String>,
}

/// 审核人搜索候选（`reviewer_results` 一行的数据源，desktop_gui.py:3413-3434）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReviewerCandidate {
    pub login: String,
    pub name: String,
    /// 后端返回的 `kind`（仅 `copilot` 有特殊含义，desktop_gui.py:3430）。
    pub kind: String,
}

impl ReviewerCandidate {
    pub fn from_value(value: &Value) -> Option<Self> {
        let login = value.get("login")?.as_str()?.to_string();
        Some(Self {
            login,
            name: value
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string(),
            kind: value
                .get("kind")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string(),
        })
    }
}

/// PR 创建前的上下文快照（desktop_gui.py:3516-3524 `_pr_create_context`）。
///
/// 验证完成后若该快照与当前状态不一致，按 `reviewer_validation_stale` 处理
/// （desktop_gui.py:3560-3563）。不保存 token。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PrCreateContext {
    pub repository: Option<String>,
    pub base: String,
    pub source: String,
    pub base_sha: Option<String>,
    pub source_sha: Option<String>,
    pub reviewers: Vec<String>,
}

/// PR 创建错误对话框载荷（对应 Python `messagebox.showerror`，desktop_gui.py:3591-3596）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PrCreateError {
    pub title: String,
    pub message: String,
    pub code: String,
}

/// 确认窗口摘要（desktop_gui.py:3615-3618）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PrConfirmation {
    pub base: String,
    pub source: String,
    pub title: String,
    pub body: String,
    pub reviewers: Vec<String>,
    pub summary: String,
}

/// Changes 文件树节点（headless 对齐 Tk Treeview 的 iid/text/values/open）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileTreeNode {
    pub id: String,
    pub parent: Option<String>,
    pub text: String,
    /// Treeview `count` 列（文件节点为空串，目录/分组为数量）。
    pub count: String,
    /// Treeview `+` 列（未知/缺失为 `?`）。
    pub additions: String,
    /// Treeview `−` 列（未知/缺失为 `?`）。
    pub deletions: String,
    pub open: bool,
    /// 文件节点对应的 `file_items` 下标；分组/目录为 `None`。
    pub file_index: Option<usize>,
    pub children: Vec<String>,
}

/// 目录/分组统计（对应 desktop_gui.py:3342-3343、:3329）。
#[derive(Debug, Clone)]
struct DirTotals {
    count: i64,
    add: i64,
    delete: i64,
    add_known: bool,
    delete_known: bool,
}

impl DirTotals {
    fn new() -> Self {
        Self {
            count: 0,
            add: 0,
            delete: 0,
            add_known: true,
            delete_known: true,
        }
    }
}

/// Commits 列表行（对应 Tk Treeview item）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommitRow {
    pub id: String,
    pub sha: String,
    pub short_sha: String,
    pub authored_at: String,
    pub author: String,
    pub subject: String,
}

/// Commits 列表分组（desktop_gui.py:3187-3203）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommitGroup {
    pub key: String,
    pub id: String,
    pub title: String,
    /// 分组标题文本：`{title} ({len})`。
    pub text: String,
    pub truncated: bool,
    pub rows: Vec<CommitRow>,
}

/// 导航页（顺序对齐 desktop_gui.py:331-336）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[derive(Default)]
pub enum Page {
    #[default]
    Workflow,
    Tags,
    Changes,
    Pr,
    Commits,
    Activity,
}

impl Page {
    pub fn index(self) -> usize {
        match self {
            Page::Workflow => 0,
            Page::Tags => 1,
            Page::Changes => 2,
            Page::Pr => 3,
            Page::Commits => 4,
            Page::Activity => 5,
        }
    }

    pub fn from_index(index: usize) -> Page {
        match index {
            0 => Page::Workflow,
            1 => Page::Tags,
            2 => Page::Changes,
            3 => Page::Pr,
            4 => Page::Commits,
            _ => Page::Activity,
        }
    }
}


/// 工作区扫描结果条目（desktop_gui.py:699 `[(str(p), p.name)]`）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkspaceRepository {
    pub path: String,
    pub name: String,
}

/// 当前仓库信息（对应 Python `self.repo_info` 中与 G1a 相关的字段）。
///
/// 仅白名单字段；不保存 token 或任何凭据。
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct RepoInfo {
    pub repository: String,
    pub login: String,
    pub private: bool,
    pub origin_url: String,
    pub current_branch: String,
    pub workflow_files: Vec<String>,
    pub credential_read_warning: bool,
    pub credential_storage_warning: bool,
    pub credential_storage_hint: String,
}

impl RepoInfo {
    /// 从 `connect_repository` 返回的 JSON 对象解析白名单字段。
    pub fn from_value(value: &Value) -> Self {
        let map = value.as_object();
        let get_str = |key: &str| -> String {
            map.and_then(|m| m.get(key))
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string()
        };
        let get_bool = |key: &str| -> bool {
            map.and_then(|m| m.get(key))
                .and_then(Value::as_bool)
                .unwrap_or(false)
        };
        Self {
            repository: get_str("repository"),
            login: get_str("login"),
            private: get_bool("private"),
            origin_url: get_str("origin_url"),
            current_branch: get_str("current_branch"),
            workflow_files: Vec::new(),
            credential_read_warning: get_bool("credential_read_warning"),
            credential_storage_warning: get_bool("credential_storage_warning"),
            credential_storage_hint: get_str("credential_storage_hint"),
        }
    }
}

/// Activity 记录（后端 `activity` 记录或本地凭据通知）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActivityRecord {
    pub time: String,
    pub stage: String,
    pub outcome: String,
    pub detail: String,
}

/// 页切换是否发生（供 UI 触发 `_notebook_tab_changed` 钩子）。
impl AppState {
    pub fn last_page_different(&self, page: Page) -> bool {
        self.selected_page != page
    }

    /// `_notebook_tab_changed`（desktop_gui.py:1272-1292）的进出钩子。
    pub fn notebook_tab_changed(&mut self, new_page: Page) {
        if new_page == Page::Tags {
            self.leave_workflow_details();
            if self.branch_fetch_deferred {
                self.initial_fetch_pending = true;
                // 初始 Fetch 由 drain 经 `initial_fetch_job` 启动。
            }
            self.queue_branch_tag_load();
            if self.tags_fresh || self.tag_sync_blocked || !self.remote_fresh {
                self.queue_tag_preview(false, true);
                self.render_branch_tags(true);
            }
        } else if new_page == Page::Workflow {
            self.leave_tag_details();
            self.queue_workflow_load();
            self.workflow_selected();
        } else {
            self.leave_tag_details();
            self.leave_workflow_details();
        }
    }
}

/// 渲染后的 Activity 行（对应 Tk Treeview item；`id` 对齐 Python iid）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActivityRow {
    pub id: String,
    pub time: String,
    pub stage: String,
    pub outcome: String,
    pub detail: String,
    /// 仅 ok/warning/error/started/skipped 有标签，其余为空串（desktop_gui.py:3297）。
    pub tag: String,
}

/// 待执行任务携带的连接代际与是否需要完成后自动刷新 Activity。
#[derive(Clone)]
pub struct Job {
    pub generation: u64,
    pub refresh_activity: bool,
    pub kind: JobKind,
}

/// 并发任务种类（对应 Python 各处 `_run_async` 的操作闭包）。
///
/// 注意：`Connect { token: Some(_) }` 是 Token 唯一可能出现的载体；调用后即丢弃，
/// 不实现 `Debug`，避免被打印进日志或断言输出。
#[derive(Clone)]
pub enum JobKind {
    SelectWorkspace {
        path: String,
        remember: bool,
    },
    RestoreSettings,
    Connect {
        path: String,
        token: Option<String>,
        quick_start: bool,
    },
    Disconnect {
        keep_credential: bool,
    },
    SaveSettings {
        draft: Value,
    },
    FetchRemote {
        include_tags: bool,
        initial: bool,
    },
    Inspect {
        base: String,
        source: String,
    },
    /// 自动/手动保存当前仓库分支选择（desktop_gui.py:3127-3134）。
    RememberBranchSelection {
        base: String,
        source: String,
    },
    /// 远程比较（desktop_gui.py:3143-3152）。
    Compare {
        base: String,
        source: String,
    },
    /// 读取提交完整说明（desktop_gui.py:3253-3263）。
    SourceCommitDetail {
        sha: String,
    },
    /// 读取远程分支名（desktop_gui.py:1012-1015）。
    ListOriginBranches,
    Activity,
    /// 搜索可分配审核人（desktop_gui.py:3402-3410）。
    SearchReviewers {
        query: String,
    },
    /// 创建前逐一验证未验证审核人（desktop_gui.py:3530-3555）。
    VerifyReviewers {
        context: PrCreateContext,
        selected: Vec<String>,
        special: Vec<String>,
    },
    /// 提交一次 PR 创建请求（desktop_gui.py:3627-3634）。
    CreatePullRequest {
        base: String,
        source: String,
        title: String,
        body: String,
        reviewers: Vec<String>,
    },
    // ---- G3 Tags 页（desktop_gui.py:1125-1267、:2201-2454、:2680-3116）----
    RefreshTags,
    LoadBranchTags,
    TagPreview,
    TagAssociations {
        sha: String,
        snapshot: Option<Value>,
    },
    ReachableTags { sha: String, query: String },
    PrepareOnlineTag { branch: String },
    SuggestTagName { branch: String },
    CreateRemoteTag {
        branch: String,
        tag_name: String,
        expected_sha: Option<String>,
    },
    TagWorkflowLookup { workflow_name: String },
    // ---- G4 Workflow 页（desktop_gui.py:1343-2150）----
    LoadWorkflowRuns {
        reset: bool,
        revalidate_tags: bool,
        update_status: bool,
    },
    WorkflowRunJobs { run_id: i64 },
    WorkflowRunApprovals { run_id: i64 },
    /// 详情双阶段一：本地分支头预览复核（`list_branch_tags(sync=False)`）。
    WorkflowDetailPreview,
    /// 详情双阶段二：运行提交的本地可达分支（run_id/attempt/sha 形态）。
    WorkflowDetailAssociation {
        run_id: i64,
        attempt: i64,
        sha: String,
    },
}

/// 连接成功载荷（desktop_gui.py:819-821 的返回值）。
#[derive(Clone)]
pub struct ConnectSuccess {
    pub info: RepoInfo,
    pub branches: Value,
    pub tags: Value,
    pub settings: Value,
}

/// 连接结果（含失败时回调需要的 `manual_token` 标志与已取得 origin_url）。
pub enum ConnectOutcome {
    Success(ConnectSuccess),
    Failed {
        error: ClientError,
        manual_token: bool,
        origin_url: String,
    },
}

/// 各类任务的结果载荷。
pub enum JobOutcome {
    Workspace(Result<Vec<WorkspaceRepository>, ClientError>),
    RestoreSettings(Result<Value, ClientError>),
    Connect(ConnectOutcome),
    Disconnect(Result<(), ClientError>),
    SaveSettings(Result<Value, ClientError>),
    FetchRemote {
        include_tags: bool,
        initial: bool,
        result: Result<Value, ClientError>,
    },
    Inspect(Result<Value, ClientError>),
    RememberBranchSelection(Result<Value, ClientError>),
    Compare(Result<Value, ClientError>),
    SourceCommitDetail {
        sha: String,
        result: Result<Value, ClientError>,
    },
    OriginBranches(Result<Value, ClientError>),
    Activity(Result<Value, ClientError>),
    /// 审核人搜索结果（desktop_gui.py:3412 `_reviewers_found`）。
    ReviewersFound(Result<Value, ClientError>),
    /// 创建前审核人验证结果（desktop_gui.py:3559 `_reviewers_verified_before_create`）。
    ///
    /// `Ok` 携带 `{"context": ..., "reviewers": [...]}`；`Err` 走 `_pr_create_failed`。
    ReviewersVerified {
        result: Result<Value, ClientError>,
    },
    /// PR 创建结果（desktop_gui.py:3639 `_created` / :3582 `_pr_create_failed`）。
    PullRequestCreated(Result<Value, ClientError>),
    // ---- G3 Tags 页结果（切片 1 桩；切片 2 在 complete_job 实现真实处理）----
    RefreshTags(Result<(Value, Value), ClientError>),
    BranchTags(Result<Value, ClientError>),
    TagPreview(Result<Value, ClientError>),
    TagAssociations {
        sha: String,
        result: Result<Value, ClientError>,
    },
    ReachableTags { result: Result<Value, ClientError> },
    OnlineTagPrepared {
        branch: String,
        result: Result<Value, ClientError>,
    },
    TagSuggested {
        branch: String,
        result: Result<Value, ClientError>,
    },
    RemoteTagCreated(Result<Value, ClientError>),
    TagWorkflowRuns(Result<Value, ClientError>),
    // ---- G4 Workflow 页结果 ----
    WorkflowRuns {
        reset: bool,
        revalidate_tags: bool,
        update_status: bool,
        result: Result<Value, ClientError>,
    },
    WorkflowRunJobs(Result<Value, ClientError>),
    WorkflowRunApprovals(Result<Value, ClientError>),
    WorkflowDetailPreview(Result<Value, ClientError>),
    WorkflowDetailAssociation(Result<Value, ClientError>),
}

/// 任务完成消息（对应 Python `events` 队列元素）。
pub struct JobResult {
    pub generation: u64,
    pub refresh_activity: bool,
    pub outcome: JobOutcome,
}

/// 被排队等待当前任务结束的仓库意图（desktop_gui.py:780-786）。
///
/// 与 `JobKind::Connect` 相同，`token` 只短暂存在，不实现 `Debug`。
#[derive(Clone)]
pub enum RepositoryIntent {
    Connect { path: String, token: Option<String> },
    Disconnect { keep_credential: bool },
}

/// GUI 控制器状态机。
pub struct AppState {
    // ---- 导航 / 外壳 ----------------------------------------------------
    pub selected_page: Page,
    // ---- 工作区 / 仓库选择 ---------------------------------------------
    pub workspace_path: String,
    pub workspace_repositories: Vec<WorkspaceRepository>,
    pub repo_path: String,
    pub origin_url: String,
    pub account: String,
    pub status: String,
    // ---- 任务状态 --------------------------------------------------------
    pub busy: bool,
    pub read_only_worker: bool,
    pub association_worker: bool,
    pub connection_generation: u64,
    pub pending_intent: Option<RepositoryIntent>,
    // ---- 仓库/分支/标签（G1a 最小状态）---------------------------------
    pub repo_info: Option<RepoInfo>,
    pub remote_branches: Vec<String>,
    pub remote_branch_shas: HashMap<String, String>,
    pub remote_fresh: bool,
    pub tags_fresh: bool,
    pub tag_cache_state: String,
    pub tag_snapshot: Option<Value>,
    pub tag_freshness_notice: String,
    pub tag_branch_default: String,
    pub tag_branch_search: String,
    pub tag_suggestion_branches: Vec<String>,
    pub tag_branch_default_active: bool,
    pub tag_rules: Value,
    // ---- Tags 页（G3 切片 2 状态字段）-----------------------------------
    pub tag_load_pending: bool,
    pub tag_snapshot_generation: u64,
    pub tag_limited: bool,
    pub tag_operation_notice: String,
    pub tag_workflow_lookup_generation: u64,
    pub tag_workflow_lookup_context: Option<TagWorkflowContext>,
    pub tag_workflow_lookup_state: String,
    pub tag_workflow_lookup_pending: bool,
    /// Python `_tag_workflow_after_load` 存回调；Rust 简化为完成后需触发
    /// workflow lookup 的标志（切片 3 可调整）。
    pub tag_workflow_after_load: bool,
    pub tag_workflow_link_run_id: Option<i64>,
    pub tag_workflow_link_run_number: Option<i64>,
    pub tag_workflow_message: String,
    /// Workflow 运行链接文案（`_render_tag_workflow_link_surface` 的 label，
    /// desktop_gui.py:2936-2938；空串=隐藏链接）。
    pub tag_workflow_link_label: String,
    pub tag_names: Vec<Value>,
    pub tag_exact_by_sha: HashMap<String, Vec<Value>>,
    pub tag_history: HashMap<String, Value>,
    pub reachable_by_tip: HashMap<String, Value>,
    pub reachable_pending: Vec<String>,
    pub reachable_inflight: HashSet<String>,
    pub pending_tag_history: Option<TagScheduled>,
    pub pending_tag_preview: Option<TagScheduled>,
    /// TagPreview 任务在飞时的 scope（对应 Python 闭包捕获的 scope）。
    pub(crate) tag_preview_inflight: Option<TagScope>,
    /// TagPreview 在飞时捕获的 recover 标志（Python 闭包捕获）。
    pub(crate) tag_preview_inflight_recover: bool,
    /// TagAssociations 任务在飞时的 scope+sha。
    pub(crate) tag_history_inflight: Option<(TagScope, String, Option<Value>)>,
    /// ReachableTags 任务在飞时的 scope+sha。
    pub(crate) reachable_job_inflight: Option<(TagScope, String, Option<Value>)>,
    /// 组合刷新在当前任务完成后需补执行（desktop_gui.py:1131）。
    pub(crate) pending_ref_refresh: bool,
    pub tag_preview_checking: bool,
    pub tag_preview_failed: bool,
    pub tag_history_scope: u64,
    pub tag_sync_blocked: bool,
    pub online_tag_available: bool,
    pub tag_search: String,
    pub tag_show_related: bool,
    pub branch_tag_data: Vec<Value>,
    pub tag_rows: HashMap<String, TagRow>,
    pub tag_result: String,
    pub tag_candidates: Vec<String>,
    pub tag_dialog: Option<TagDialog>,
    pub pending_tag_branch: Option<String>,
    pub verifying_tag_branch: Option<String>,
    pub tag_error_dialog: Option<TagErrorDialog>,
    pub reachable_tag_limit: usize,
    pub workflow_files: Vec<String>,
    pub workflow_name: String,
    // ---- G4 Workflow 页状态（desktop_gui.py:133-157）----------------------
    pub workflow_loaded: bool,
    pub workflow_generation: u64,
    pub workflow_stale: bool,
    pub workflow_revalidate_pending: bool,
    pub workflow_detail_scope: u64,
    pub pending_workflow_detail: Option<WorkflowDetailTicket>,
    pub workflow_exact_override: Option<HashMap<String, String>>,
    /// 详情/预览票据 key（Python tuple 的字符串化；切片 1b 消费）。
    pub workflow_preview_key: Option<String>,
    pub workflow_preview_state: String,
    pub workflow_preview_snapshot: Option<Value>,
    pub workflow_load_pending: bool,
    pub workflow_has_more: bool,
    pub workflow_rows: Vec<Value>,
    pub workflow_refreshed_at: String,
    pub workflow_visible_ids: HashSet<String>,
    /// 投影后的可见顺序（iid 列表；Python `tree.set_children` 的等价物）。
    pub workflow_visible_order: Vec<String>,
    pub workflow_environment_options: Vec<(Option<String>, String)>,
    pub workflow_environment: Option<String>,
    pub workflow_all_statuses: bool,
    pub workflow_snapshot_notices: Vec<String>,
    pub workflow_load_error: bool,
    pub workflow_selected_index: Option<String>,
    pub pending_workflow_approval_row: Option<usize>,
    pub workflow_show_related: bool,
    /// `_render_workflow_result` 的多行结果文案。
    pub workflow_result: String,
    /// `_workflow_selected` 在无选中时的详情占位文案。
    pub workflow_detail_message: String,
    /// 投影后的行视图（UI 与测试直接消费）。
    pub workflow_row_views: Vec<WorkflowRowView>,
    /// 懒加载 Job 在飞票据（generation/repository/行 index，Python 闭包捕获）。
    pub(crate) workflow_jobs_inflight: Option<WorkflowRunTicket>,
    /// 审批懒加载在飞票据。
    pub(crate) workflow_approvals_inflight: Option<WorkflowRunTicket>,
    /// `workflow_selected` 内部派生的任务队列（无返回通道时暂存，drain 消费；
    /// 对齐 Python `_run_async` 事件队列的顺序语义）。
    pub spawned_jobs: Vec<Job>,
    // ---- 凭据通知 / Activity --------------------------------------------
    pub connection_notice: String,
    pub local_activity_records: Vec<ActivityRecord>,
    pub activity_rows: Vec<ActivityRow>,
    // ---- 本地设置草稿字段 -----------------------------------------------
    pub base: String,
    pub source: String,
    /// 分支选择器的搜索输入（desktop_gui.py:185-188、:212-215）。
    pub base_search: String,
    pub source_search: String,
    pub base_search_count: String,
    pub source_search_count: String,
    /// 过滤后的建议取值（对应 Combobox `values`）。
    pub base_suggestions: Vec<String>,
    pub source_suggestions: Vec<String>,
    /// 当前展开的建议列表（对应 `branch_suggestion_box` / `branch_suggestions`）。
    pub branch_suggestion_field: Option<BranchField>,
    pub branch_suggestion_values: Vec<String>,
    pub branch_suggestion_selected: Option<usize>,
    /// 获得焦点的分支输入框（headless 对应 `focus_get()`）。
    pub focused_branch_field: Option<BranchField>,
    pub saved_branches_pending: HashMap<String, String>,
    pub pending_branch_save: bool,
    compare_after_swap_save: bool,
    // 仅在本次仓库连接中保留交换前编辑过的草稿，按目标和来源分开。
    swap_drafts: HashMap<DraftContext, (String, String, bool, bool)>,
    // None 表示该字段已手动编辑；Some 保留最近一次由比较生成的默认文本。
    auto_title: Option<String>,
    auto_body: Option<String>,
    pub connected_draft: Option<Value>,
    pub draft_context: Option<DraftContext>,
    /// 保存分支失败时的警告正文（messagebox 内容；状态栏另有固定文案）。
    pub branch_save_warning: Option<String>,
    pub title: String,
    pub body: String,
    pub selected_reviewers: Vec<String>,
    pub verified_reviewers: Vec<String>,
    pub special_reviewers: Vec<String>,
    // ---- G2 PR / 审核人 / 创建流程 ---------------------------------------
    /// 审核人搜索输入框（desktop_gui.py:189 `self.query`）。
    pub reviewer_query: String,
    /// 最近一次搜索返回的候选（desktop_gui.py:3413 `self.reviewers`）。
    pub reviewer_results: Vec<ReviewerCandidate>,
    /// 候选列表当前高亮下标（desktop_gui.py:3440 `reviewer_results.curselection()`）。
    pub reviewer_result_selection: Option<usize>,
    /// 已选审核人当前高亮下标（desktop_gui.py:3454 `reviewer_selected.curselection()`）。
    pub reviewer_selected: Option<usize>,
    /// 待确认创建弹窗：Some 表示确认窗口正在等待用户选择
    /// （desktop_gui.py:3598-3637 `_show_create_confirmation`）。
    pub pending_pr_confirmation: Option<PrConfirmation>,
    /// 最近一次 PR 创建失败的错误对话框载荷（desktop_gui.py:3591-3596）。
    pub pr_create_error: Option<PrCreateError>,
    // ---- 比较 / Changes 文件树 / Commits --------------------------------
    pub comparison: Option<Value>,
    pub inspection: Option<Value>,
    pub file_items: Vec<Value>,
    pub file_tree_nodes: Vec<FileTreeNode>,
    pub file_tree_roots: Vec<String>,
    pub file_tree_files: HashMap<String, usize>,
    pub file_tree_selection: Option<String>,
    pub patch_text: String,
    pub summary: String,
    pub source_commit_items: Vec<Value>,
    pub commit_groups: Vec<CommitGroup>,
    pub commit_rows: HashMap<String, String>,
    pub commit_detail_cache: HashMap<String, String>,
    pub pending_commit_sha: Option<String>,
    pub commit_selection: Option<String>,
    pub commit_summary: String,
    pub commit_view: String,
    pub result_url: String,
    pub pr_result_text: String,
    pub initial_fetch_pending: bool,
    pub branch_fetch_deferred: bool,
    // ---- Token 输入 UI 标志（不保存 Token）------------------------------
    pub token_prompt_requested: bool,
    pub token_prompt_requests: u32,
}

impl Default for AppState {
    fn default() -> Self {
        Self::new()
    }
}

impl AppState {
    pub fn new() -> Self {
        Self {
            selected_page: Page::Workflow,
            workspace_path: String::new(),
            workspace_repositories: Vec::new(),
            repo_path: String::new(),
            origin_url: String::new(),
            account: NOT_CONNECTED.to_string(),
            status: INITIAL_STATUS.to_string(),
            busy: false,
            read_only_worker: false,
            association_worker: false,
            connection_generation: 0,
            pending_intent: None,
            repo_info: None,
            remote_branches: Vec::new(),
            remote_branch_shas: HashMap::new(),
            remote_fresh: false,
            tags_fresh: false,
            tag_cache_state: "missing".to_string(),
            tag_snapshot: None,
            tag_freshness_notice: String::new(),
            tag_branch_default: "env-d*".to_string(),
            tag_branch_search: String::new(),
            tag_suggestion_branches: Vec::new(),
            tag_branch_default_active: true,
            tag_rules: Value::Object(Map::new()),
            tag_load_pending: false,
            tag_snapshot_generation: 0,
            tag_limited: false,
            tag_operation_notice: String::new(),
            tag_workflow_lookup_generation: 0,
            tag_workflow_lookup_context: None,
            tag_workflow_lookup_state: "idle".to_string(),
            tag_workflow_lookup_pending: false,
            tag_workflow_after_load: false,
            tag_workflow_link_run_id: None,
            tag_workflow_link_run_number: None,
            tag_workflow_message: String::new(),
            tag_workflow_link_label: String::new(),
            tag_names: Vec::new(),
            tag_exact_by_sha: HashMap::new(),
            tag_history: HashMap::new(),
            reachable_by_tip: HashMap::new(),
            reachable_pending: Vec::new(),
            reachable_inflight: HashSet::new(),
            pending_tag_history: None,
            pending_tag_preview: None,
            tag_preview_inflight: None,
            tag_preview_inflight_recover: false,
            tag_history_inflight: None,
            reachable_job_inflight: None,
            pending_ref_refresh: false,
            tag_preview_checking: false,
            tag_preview_failed: false,
            tag_history_scope: 0,
            tag_sync_blocked: false,
            online_tag_available: false,
            tag_search: String::new(),
            tag_show_related: false,
            branch_tag_data: Vec::new(),
            tag_rows: HashMap::new(),
            tag_result: String::new(),
            tag_candidates: Vec::new(),
            tag_dialog: None,
            pending_tag_branch: None,
            verifying_tag_branch: None,
            tag_error_dialog: None,
            reachable_tag_limit: REACHABLE_TAG_LIMIT,
            workflow_files: Vec::new(),
            workflow_name: String::new(),
            workflow_loaded: false,
            workflow_generation: 0,
            workflow_stale: false,
            workflow_revalidate_pending: false,
            workflow_detail_scope: 0,
            pending_workflow_detail: None,
            workflow_exact_override: None,
            workflow_preview_key: None,
            workflow_preview_state: "unavailable".to_string(),
            workflow_preview_snapshot: None,
            workflow_load_pending: false,
            workflow_has_more: false,
            workflow_rows: Vec::new(),
            workflow_refreshed_at: String::new(),
            workflow_visible_ids: HashSet::new(),
            workflow_visible_order: Vec::new(),
            workflow_environment_options: WORKFLOW_ENVIRONMENTS
                .iter()
                .map(|(key, label)| (key.map(str::to_string), label.to_string()))
                .collect(),
            workflow_environment: None,
            workflow_all_statuses: false,
            workflow_snapshot_notices: Vec::new(),
            workflow_load_error: false,
            workflow_selected_index: None,
            pending_workflow_approval_row: None,
            workflow_show_related: false,
            workflow_result: String::new(),
            workflow_detail_message: String::new(),
            workflow_row_views: Vec::new(),
            workflow_jobs_inflight: None,
            workflow_approvals_inflight: None,
            spawned_jobs: Vec::new(),
            connection_notice: String::new(),
            local_activity_records: Vec::new(),
            activity_rows: Vec::new(),
            base: String::new(),
            source: String::new(),
            base_search: String::new(),
            source_search: String::new(),
            base_search_count: "0".to_string(),
            source_search_count: "0".to_string(),
            base_suggestions: Vec::new(),
            source_suggestions: Vec::new(),
            branch_suggestion_field: None,
            branch_suggestion_values: Vec::new(),
            branch_suggestion_selected: None,
            focused_branch_field: None,
            saved_branches_pending: HashMap::new(),
            pending_branch_save: false,
            compare_after_swap_save: false,
            swap_drafts: HashMap::new(),
            auto_title: None,
            auto_body: None,
            connected_draft: None,
            draft_context: None,
            branch_save_warning: None,
            title: String::new(),
            body: String::new(),
            selected_reviewers: Vec::new(),
            verified_reviewers: Vec::new(),
            special_reviewers: Vec::new(),
            reviewer_query: String::new(),
            reviewer_results: Vec::new(),
            reviewer_result_selection: None,
            reviewer_selected: None,
            pending_pr_confirmation: None,
            pr_create_error: None,
            comparison: None,
            inspection: None,
            file_items: Vec::new(),
            file_tree_nodes: Vec::new(),
            file_tree_roots: Vec::new(),
            file_tree_files: HashMap::new(),
            file_tree_selection: None,
            patch_text: String::new(),
            summary: "选择远程分支并比较 / Select remote branches and compare".to_string(),
            source_commit_items: Vec::new(),
            commit_groups: Vec::new(),
            commit_rows: HashMap::new(),
            commit_detail_cache: HashMap::new(),
            pending_commit_sha: None,
            commit_selection: None,
            commit_summary: "Fetch origin and compare remote branches to view source history."
                .to_string(),
            commit_view: String::new(),
            result_url: String::new(),
            pr_result_text: String::new(),
            initial_fetch_pending: false,
            branch_fetch_deferred: false,
            token_prompt_requested: false,
            token_prompt_requests: 0,
        }
    }

    // ---- 派生条件（对齐 `_update_controls`，desktop_gui.py:3999-4063） ----

    /// `can_switch = not busy or read_only_worker`（desktop_gui.py:4001）。
    pub fn can_switch(&self) -> bool {
        !self.busy || self.read_only_worker
    }

    pub fn can_browse(&self) -> bool {
        !self.busy
    }

    pub fn can_connect(&self) -> bool {
        !self.repo_path.trim().is_empty() && self.can_switch()
    }

    pub fn can_use_token(&self) -> bool {
        !self.repo_path.trim().is_empty() && !self.busy
    }

    pub fn can_sign_out(&self) -> bool {
        self.can_switch() && (self.repo_info.is_some() || (self.busy && !self.repo_path.is_empty()))
    }

    /// `save_button` 启用条件（desktop_gui.py:4024）。
    pub fn can_save_settings(&self) -> bool {
        self.repo_info.is_some() && !self.busy && !self.branch_input_pending()
    }

    /// 分支选择框是否可编辑（desktop_gui.py:4062-4063）。
    pub fn branch_choices_editable(&self) -> bool {
        self.repo_info.is_some() && (!self.busy || self.read_only_worker)
    }

    /// 任一分支搜索框文本尚未确认（desktop_gui.py:3843-3844）。
    pub fn branch_input_pending(&self) -> bool {
        self.base_search != self.base || self.source_search != self.source
    }

    /// Compare 按钮启用条件（desktop_gui.py:4016-4020）。
    pub fn can_compare(&self) -> bool {
        let base = Self::selected_remote_branch(&self.base);
        let source = Self::selected_remote_branch(&self.source);
        self.repo_info.is_some()
            && !self.busy
            && !self.branch_input_pending()
            && !base.is_empty()
            && !source.is_empty()
            && base != source
            && self.remote_branches.contains(&base)
            && self.remote_branches.contains(&source)
    }

    /// Compare 按钮文案（desktop_gui.py:4017）。
    pub fn compare_button_text(&self) -> &'static str {
        if self.remote_fresh || self.repo_info.is_none() {
            "比较 / Compare"
        } else {
            "在线比较 / Compare"
        }
    }

    // ---- 用户动作（返回待执行 Job / None）--------------------------------

    /// 选择工作文件夹（desktop_gui.py:708-721 `_select_workspace`）。
    ///
    /// 先清空当前仓库状态，再扫描仓库；与 Python 一样即使当前忙也会先清状态，
    /// 但 `_run_async` 在忙时不会启动新任务。
    pub fn select_workspace(&mut self, path: &str, remember: bool) -> Option<Job> {
        self.clear_repository_state(false);
        self.workspace_path = path.to_string();
        self.workspace_repositories.clear();
        if self.busy {
            return None;
        }
        self.busy = true;
        self.read_only_worker = false;
        self.association_worker = false;
        self.status = "查找 Git 仓库… / Finding Git repositories…".to_string();
        Some(Job {
            generation: self.connection_generation,
            refresh_activity: true,
            kind: JobKind::SelectWorkspace {
                path: path.to_string(),
                remember,
            },
        })
    }

    /// 左侧仓库列表选择（desktop_gui.py:730-743 `_repository_selected`）。
    pub fn repository_selected(&mut self, path: Option<&str>) -> Option<Job> {
        if self.busy && !self.read_only_worker {
            return None;
        }
        let Some(path) = path else {
            let mut job = None;
            if !self.repo_path.is_empty() {
                job = self.sign_out(true);
                self.repo_path.clear();
            }
            self.status = "请选择一个 Git 仓库 / Select a Git repository".to_string();
            return job;
        };
        self.repo_path = path.to_string();
        self.connect(None)
    }

    /// 连接当前仓库（desktop_gui.py:771-780 `connect`）。
    pub fn connect(&mut self, token: Option<String>) -> Option<Job> {
        let path = self.repo_path.trim().to_string();
        if path.is_empty() {
            self.status = "先选择本地仓库文件夹 / Choose a local repository folder first".to_string();
            return None;
        }
        if self.busy && !self.read_only_worker {
            return None;
        }
        self.clear_repository_state(true);
        self.origin_url.clear();
        let intent = RepositoryIntent::Connect { path, token };
        if self.busy {
            // 对读任务进行中：排队意图，后到者覆盖（test_same_origin_switch）。
            self.pending_intent = Some(intent);
            return None;
        }
        self.start_intent(intent)
    }

    /// 提交用户输入的 PAT（desktop_gui.py:857-864）。
    ///
    /// Token 只传给本次连接任务，不写入状态；空输入直接忽略。
    pub fn submit_token(&mut self, token: &str) -> Option<Job> {
        self.token_prompt_requested = false;
        if token.is_empty() {
            return None;
        }
        let trimmed = token.trim().to_string();
        self.connect(Some(trimmed))
    }

    pub fn dismiss_token_prompt(&mut self) {
        self.token_prompt_requested = false;
    }

    /// 断开连接（desktop_gui.py:3677-3690 `sign_out`）。
    ///
    /// `keep_credential=true` 用于工作区切换/清空选择：只 `release_repository`，
    /// 保留本会话已验证凭据；`false` 为显式 Sign out：调用 `sign_out` 清除。
    pub fn sign_out(&mut self, keep_credential: bool) -> Option<Job> {
        if self.busy && !self.read_only_worker {
            return None;
        }
        self.clear_repository_state(true);
        self.account = NOT_CONNECTED.to_string();
        self.status = if keep_credential {
            "已切换仓库；本会话已验证的凭据继续复用 / Repository changed; the verified session credential is reused"
                .to_string()
        } else {
            "已断开；Git 凭据仍由本机 Git helper 管理 / Disconnected; Git helper storage is unchanged"
                .to_string()
        };
        let intent = RepositoryIntent::Disconnect { keep_credential };
        if self.busy {
            self.pending_intent = Some(intent);
            None
        } else {
            self.start_intent(intent)
        }
    }

    /// 启动时回填上次工作区（desktop_gui.py:758-769 `restore_last_repository_path`）。
    pub fn restore_last_repository_path(&mut self) -> Option<Job> {
        if self.busy || !self.workspace_path.trim().is_empty() {
            return None;
        }
        self.busy = true;
        self.read_only_worker = false;
        self.association_worker = false;
        self.status = "读取上次选择的目录… / Restoring last selected directory…".to_string();
        Some(Job {
            generation: self.connection_generation,
            refresh_activity: true,
            kind: JobKind::RestoreSettings,
        })
    }

    /// 保存本地 PR 设置（不含 token）（desktop_gui.py:3476-3491）。
    pub fn save_settings(&mut self) -> Option<Job> {
        let Some(info) = self.repo_info.as_ref() else {
            self.status = "先连接本地仓库 / Connect a local repository first".to_string();
            return None;
        };
        if self.busy {
            return None;
        }
        let repository = info.repository.clone();
        let draft = json!({
            "repository": repository,
            "local_repository_path": self.workspace_path,
            "base_branch": Self::selected_remote_branch(&self.base),
            "source_branch": Self::selected_remote_branch(&self.source),
            "title": self.title,
            "body": self.body,
            "reviewers": self.selected_reviewers,
        });
        self.busy = true;
        self.read_only_worker = false;
        self.association_worker = false;
        self.status = "保存本地 PR 设置（不含 token）… / Saving local PR settings (no token)…".to_string();
        Some(Job {
            generation: self.connection_generation,
            refresh_activity: true,
            kind: JobKind::SaveSettings { draft },
        })
    }

    /// 刷新本次运行日志（desktop_gui.py:3278-3280 `refresh_activity`）。
    pub fn refresh_activity(&mut self) -> Option<Job> {
        if self.busy {
            return None;
        }
        self.busy = true;
        self.read_only_worker = false;
        self.association_worker = false;
        self.status = "读取本次运行日志… / Loading activity log…".to_string();
        Some(Job {
            generation: self.connection_generation,
            refresh_activity: true,
            kind: JobKind::Activity,
        })
    }

    /// `_start_initial_fetch`（desktop_gui.py:1007-1010）：
    /// 连接完成后（非 deferred）的 after_idle 初始 Fetch。
    pub fn initial_fetch_job(&mut self) -> Option<Job> {
        if !self.initial_fetch_pending || self.busy || self.repo_info.is_none() {
            return None;
        }
        self.initial_fetch_pending = false;
        self.start_fetch(true)
    }

    /// 手动 Fetch（desktop_gui.py:1040-1053 `fetch_remote`）。
    pub fn fetch_remote(&mut self) -> Option<Job> {
        if self.repo_info.is_none() {
            self.status = "先连接本地仓库 / Connect a local repository first".to_string();
            return None;
        }
        if self.busy {
            return None;
        }
        // 手动 Fetch 同样结束 pending 的初始 Fetch（避免完成后再次触发）。
        self.initial_fetch_pending = false;
        self.start_fetch(false)
    }

    fn start_fetch(&mut self, initial: bool) -> Option<Job> {
        // `_begin_ref_sync(combined=False)` 状态部分（desktop_gui.py:1055-1072）。
        self.begin_ref_sync(false);
        self.busy = true;
        self.read_only_worker = true;
        self.association_worker = false;
        if !initial {
            // `update_status=not initial`（desktop_gui.py:1053）。
            self.status = "Fetch origin，更新本地远程跟踪分支… / Fetching origin…".to_string();
        }
        Some(Job {
            generation: self.connection_generation,
            refresh_activity: true,
            kind: JobKind::FetchRemote {
                include_tags: false,
                initial,
            },
        })
    }

    /// 检查是否已有匹配的开放 PR（desktop_gui.py:3493-3499 `inspect`）。
    pub fn inspect(&mut self) -> Option<Job> {
        if !self.can_inspect() {
            return None;
        }
        self.inspection = None;
        let base = Self::selected_remote_branch(&self.base);
        let source = Self::selected_remote_branch(&self.source);
        self.busy = true;
        self.read_only_worker = false;
        self.association_worker = false;
        self.status = "检查是否已有匹配的开放 PR… / Inspecting open PRs…".to_string();
        Some(Job {
            generation: self.connection_generation,
            refresh_activity: true,
            kind: JobKind::Inspect { base, source },
        })
    }

    fn start_intent(&mut self, intent: RepositoryIntent) -> Option<Job> {
        if self.busy {
            self.pending_intent = Some(intent);
            return None;
        }
        match intent {
            RepositoryIntent::Connect { path, token } => {
                // `_connect_path`（desktop_gui.py:788-831）。
                let quick_start = matches!(
                    self.selected_page,
                    Page::Workflow | Page::Changes | Page::Pr
                );
                self.busy = true;
                self.read_only_worker = true;
                self.association_worker = false;
                self.status =
                    "校验目标仓库权限并读取本地缓存… / Checking repository access and reading cache…"
                        .to_string();
                Some(Job {
                    generation: self.connection_generation,
                    refresh_activity: false,
                    kind: JobKind::Connect {
                        path,
                        token,
                        quick_start,
                    },
                })
            }
            RepositoryIntent::Disconnect { keep_credential } => {
                // `_run_async("断开连接 / Disconnecting", ..., update_status=False, ...)`。
                self.busy = true;
                self.read_only_worker = true;
                self.association_worker = false;
                Some(Job {
                    generation: self.connection_generation,
                    refresh_activity: false,
                    kind: JobKind::Disconnect { keep_credential },
                })
            }
        }
    }

    // ---- 结果处理（对应 Python `_connected` / `_connect_failed` / ...） --

    /// 应用一个任务结果；返回随后需要执行的任务。
    ///
    /// 对齐 `_drain_events`（desktop_gui.py:4089-4121）：
    /// 1. 清除 busy；若有排队意图则优先启动它并丢弃当前结果；
    /// 2. 过期代际结果丢弃；
    /// 3. 丢失会话错误统一清空状态（`_clear_lost_session`）；
    /// 4. 否则调用对应回调；失败无回调时显示 `error.message`；
    /// 5. 回调后空闲且需刷新 Activity 时追加一次 Activity 任务。
    pub fn complete_job(&mut self, result: JobResult) -> Option<Job> {
        self.busy = false;
        self.read_only_worker = false;
        self.association_worker = false;
        if let Some(intent) = self.pending_intent.take() {
            return self.start_intent(intent);
        }
        let JobResult {
            generation,
            refresh_activity,
            outcome,
        } = result;
        if generation != self.connection_generation {
            return None;
        }
        match outcome {
            JobOutcome::Workspace(Ok(repositories)) => self.workspace_loaded(repositories),
            JobOutcome::Workspace(Err(error)) => {
                if self.clear_lost_session(&error) {
                    return None;
                }
                self.status = error.message;
            }
            JobOutcome::RestoreSettings(Ok(settings)) => {
                if let Some(path) = restore_path_from_settings(&settings) {
                    // desktop_gui.py:762-766：loaded 中调用 `_select_workspace(path)`（不记住路径）。
                    return self.select_workspace(&path, false);
                }
            }
            JobOutcome::RestoreSettings(Err(error)) => {
                if self.clear_lost_session(&error) {
                    return None;
                }
                self.status = error.message;
            }
            JobOutcome::Connect(ConnectOutcome::Success(success)) => {
                if let Some(next) = self.connected(success) {
                    return Some(next);
                }
            }
            JobOutcome::Connect(ConnectOutcome::Failed {
                error,
                manual_token,
                origin_url,
            }) => {
                if self.clear_lost_session(&error) {
                    return None;
                }
                // failed 回调（desktop_gui.py:826-828）：先回填已取得的 origin_url。
                self.origin_url = origin_url;
                self.connect_failed(&error, manual_token);
            }
            JobOutcome::Disconnect(Err(error)) => {
                if self.clear_lost_session(&error) {
                    return None;
                }
                self.status = error.message;
            }
            JobOutcome::Disconnect(Ok(())) => {}
            JobOutcome::SaveSettings(Ok(_)) => {
                self.status =
                    "设置已保存；reviewer 下次加载时需重新验证 / Settings saved; reviewers will be revalidated next time"
                        .to_string();
            }
            JobOutcome::SaveSettings(Err(error)) => {
                if self.clear_lost_session(&error) {
                    return None;
                }
                self.status = error.message;
            }
            JobOutcome::FetchRemote { result: Ok(fetch), .. } => self.fetch_loaded(&fetch, false),
            JobOutcome::FetchRemote {
                initial, result: Err(error), ..
            } => {
                if self.clear_lost_session(&error) {
                    return None;
                }
                self.tags_refresh_failed(&error, initial);
            }
            JobOutcome::Inspect(Ok(result)) => self.inspected(&result),
            JobOutcome::Inspect(Err(error)) => {
                if self.clear_lost_session(&error) {
                    return None;
                }
                self.status = error.message;
            }
            JobOutcome::RememberBranchSelection(saved) => {
                let compare = std::mem::take(&mut self.compare_after_swap_save);
                match saved {
                    Ok(_) => self.branch_selection_saved(),
                    Err(error) => {
                        if self.clear_lost_session(&error) {
                            return None;
                        }
                        self.branch_selection_save_failed(&error);
                    }
                }
                if compare {
                    return self.compare();
                }
            }
            JobOutcome::Compare(Ok(result)) => {
                if let Some(next) = self.compared(&result) {
                    return Some(next);
                }
            }
            JobOutcome::Compare(Err(error)) => {
                if self.clear_lost_session(&error) {
                    return None;
                }
                self.status = error.message;
            }
            JobOutcome::SourceCommitDetail { sha, result } => match result {
                Ok(value) => self.commit_detail_loaded(&sha, &value),
                Err(error) => {
                    if self.clear_lost_session(&error) {
                        return None;
                    }
                    self.commit_detail_failed(&sha, &error);
                }
            },
            JobOutcome::OriginBranches(Ok(result)) => self.origin_branches_loaded(&result),
            JobOutcome::OriginBranches(Err(error)) => {
                if self.clear_lost_session(&error) {
                    return None;
                }
                self.status = error.message;
            }
            JobOutcome::Activity(Ok(result)) => self.render_activity(&result),
            JobOutcome::Activity(Err(error)) => {
                // desktop_gui.py:4115-4118：仅尝试清理丢失会话，不改状态栏。
                let _ = self.clear_lost_session(&error);
            }
            JobOutcome::ReviewersFound(Ok(result)) => self.reviewers_found(&result),
            JobOutcome::ReviewersFound(Err(error)) => {
                if self.clear_lost_session(&error) {
                    return None;
                }
                self.status = error.message;
            }
            JobOutcome::ReviewersVerified { result } => match result {
                Ok(value) => self.reviewers_verified_before_create(&value),
                Err(error) => {
                    if !self.clear_lost_session(&error) {
                        self.pr_create_failed(&error);
                    }
                    return None;
                }
            },
            JobOutcome::PullRequestCreated(Ok(result)) => self.created(&result),
            JobOutcome::PullRequestCreated(Err(error)) => {
                if !self.clear_lost_session(&error) {
                    self.pr_create_failed(&error);
                }
                return None;
            }
            JobOutcome::RefreshTags(Ok((fetch, tags))) => {
                let valid = if !is_valid_tag_view(&tags) {
                    false
                } else {
                    let branches_fresh_ok =
                        !matches!(tags.get("branches_fresh"), Some(Value::Bool(false)));
                    let tags_fresh = tags.get("tags_fresh").map(python_truthy).unwrap_or(false);
                    let snapshot_ok = tags.get("snapshot").map(python_truthy).unwrap_or(false);
                    let limited = tags.get("limited").map(python_truthy).unwrap_or(false);
                    let fetch_count = fetch.get("count").and_then(Value::as_i64).unwrap_or(0);
                    let tags_branches = tags
                        .get("branches")
                        .and_then(Value::as_array)
                        .cloned()
                        .unwrap_or_default();
                    let count_ok = limited || tags_branches.len() as i64 == fetch_count;
                    let mut branch_shas: HashMap<&str, &str> = HashMap::new();
                    if let Some(items) = fetch.get("branches").and_then(Value::as_array) {
                        for item in items {
                            if let (Some(name), Some(sha)) = (
                                item.get("name").and_then(Value::as_str),
                                item.get("sha").and_then(Value::as_str),
                            ) {
                                branch_shas.insert(name, sha);
                            }
                        }
                    }
                    let sha_ok = tags_branches.iter().all(|item| {
                        let name = item.get("name").and_then(Value::as_str);
                        let sha = item.get("sha").and_then(Value::as_str);
                        match name {
                            Some(name) => branch_shas.get(name).copied() == sha,
                            None => false,
                        }
                    });
                    branches_fresh_ok && tags_fresh && snapshot_ok && count_ok && sha_ok
                };
                if valid {
                    self.fetch_loaded(&fetch, true);
                    self.tag_freshness_notice.clear();
                    self.branch_tags_loaded(&tags, true);
                } else {
                    let error = ClientError::new(
                        "snapshot_changed",
                        "Local refs changed after synchronization; refresh again.",
                    );
                    self.tags_refresh_failed(&error, false);
                }
            }
            JobOutcome::RefreshTags(Err(error)) => {
                if self.clear_lost_session(&error) {
                    return None;
                }
                self.tags_refresh_failed(&error, false);
            }
            JobOutcome::BranchTags(Ok(tags)) => {
                self.branch_tags_loaded(&tags, true);
                if !self.tags_fresh && !self.tag_sync_blocked {
                    let error = ClientError::new(
                        "tag_sync_failed",
                        "Tags could not be verified; refresh again.",
                    );
                    self.branch_tags_failed(&error);
                }
                if let Some(job) = self.finish_branch_tag_load() {
                    return Some(job);
                }
            }
            JobOutcome::BranchTags(Err(error)) => {
                if self.clear_lost_session(&error) {
                    return None;
                }
                self.branch_tags_failed(&error);
                if let Some(job) = self.finish_branch_tag_load() {
                    return Some(job);
                }
            }
            JobOutcome::TagPreview(Ok(result)) => {
                let scope = self.tag_preview_inflight.take();
                let recover = self.tag_preview_inflight_recover;
                if let Some(scope) = scope {
                    if self.tag_history_current(scope) {
                        if !is_valid_tag_view(&result) {
                            self.mark_tag_preview_failed();
                        } else {
                            self.apply_preview_branch_gate(&result);
                            // desktop_gui.py:2240-2242 `_load_tag_preview.loaded`：
                            // 结果显式携带 workflow_stale 时标记过期。
                            if result.get("workflow_stale").map(python_truthy).unwrap_or(false) {
                                self.mark_workflow_stale();
                            }
                            let cache_state = result
                                .get("cache_state")
                                .and_then(Value::as_str)
                                .unwrap_or("unavailable");
                            if cache_state == "unavailable" {
                                self.mark_tag_preview_failed();
                            } else {
                                let tags_fresh = result
                                    .get("tags_fresh")
                                    .map(python_truthy)
                                    .unwrap_or(false);
                                let frozen = !tags_fresh
                                    && result.get("snapshot") == self.tag_snapshot.as_ref()
                                    && (self.tags_fresh
                                        || (self.tag_preview_failed && cache_state == "partial"));
                                if frozen || self.preview_has_historical_branches(&result) {
                                    self.mark_tag_preview_failed();
                                } else {
                                    let _ = self.observe_preview_branches(&result);
                                    if self.tags_fresh && !tags_fresh {
                                        self.tag_sync_blocked = true;
                                    }
                                    self.tag_freshness_notice.clear();
                                    self.branch_tags_loaded(&result, false);
                                    self.schedule_tag_history(recover, false);
                                }
                            }
                        }
                    }
                }
            }
            JobOutcome::TagPreview(Err(error)) => {
                if self.clear_lost_session(&error) {
                    return None;
                }
                let scope = self.tag_preview_inflight.take();
                if let Some(scope) = scope {
                    if self.tag_history_current(scope) {
                        self.mark_tag_preview_failed();
                    }
                }
            }
            JobOutcome::TagAssociations { sha, result } => {
                if let Err(error) = &result {
                    if self.clear_lost_session(error) {
                        return None;
                    }
                }
                let inflight = self.tag_history_inflight.take();
                match result {
                    Ok(value) => {
                        if let Some((scope, _, captured)) = inflight {
                            if self.tag_history_current(scope) {
                                // Python 比较发起时捕获的 snapshot（desktop_gui.py:2333）。
                                if snapshot_of(&value) != captured.as_ref() {
                                    let error =
                                        ClientError::new("snapshot_changed", "Local refs changed.");
                                    self.tag_association_failed(&sha, &error);
                                } else {
                                    self.tag_history.insert(sha, value);
                                    self.render_branch_tags(true);
                                }
                            }
                        }
                    }
                    Err(error) => {
                        if let Some((scope, _, _)) = inflight {
                            if self.tag_history_current(scope) {
                                self.tag_association_failed(&sha, &error);
                            }
                        }
                    }
                }
            }
            JobOutcome::ReachableTags { result } => {
                if let Err(error) = &result {
                    if self.clear_lost_session(error) {
                        return None;
                    }
                }
                let inflight = self.reachable_job_inflight.take();
                if let Some((scope, sha, captured)) = inflight {
                    self.reachable_inflight.remove(&sha);
                    if self.tag_history_current(scope) {
                        match result {
                            Ok(value) => {
                                // Python 比较发起时捕获的 snapshot（desktop_gui.py:2437）。
                                if snapshot_of(&value) != captured.as_ref() {
                                    self.local_refs_changed();
                                } else {
                                    self.reachable_by_tip.insert(sha, value);
                                    self.render_branch_tags(true);
                                }
                            }
                            Err(error) => {
                                if matches!(
                                    error.code.as_str(),
                                    "snapshot_changed" | "branch_changed"
                                ) {
                                    self.local_refs_changed();
                                } else {
                                    self.reachable_by_tip.insert(
                                        sha,
                                        json!({"error": error.message, "code": error.code}),
                                    );
                                    self.render_branch_tags(true);
                                }
                            }
                        }
                    }
                }
            }
            JobOutcome::OnlineTagPrepared { branch, result } => {
                if self.verifying_tag_branch.as_deref() != Some(branch.as_str()) {
                    return None;
                }
                self.verifying_tag_branch = None;
                match result {
                    Ok(tip) => {
                        self.status =
                            "已核对 GitHub 分支，请确认提交 / GitHub branch verified; review the commit"
                                .to_string();
                        let sha = tip.get("sha").and_then(Value::as_str).unwrap_or("");
                        if let Some(job) = self.show_tag_dialog(&branch, sha, true) {
                            return Some(job);
                        }
                    }
                    Err(error) => {
                        self.status = error.message.clone();
                        self.tag_error_dialog = Some(TagErrorDialog {
                            title: "无法核对 GitHub 分支 / Cannot verify branch".to_string(),
                            message: error.message.clone(),
                        });
                    }
                }
            }
            JobOutcome::TagSuggested { branch, result } => {
                let dialog_matches = self
                    .tag_dialog
                    .as_ref()
                    .map(|dialog| dialog.branch == branch)
                    .unwrap_or(false);
                if !dialog_matches {
                    return None;
                }
                match result {
                    Ok(payload) => {
                        let suggest_result = payload
                            .get("result")
                            .cloned()
                            .unwrap_or_else(|| Value::Object(Map::new()));
                        let view = payload.get("view").filter(|value| !value.is_null()).cloned();
                        if let Some(dialog) = self.tag_dialog.as_mut() {
                            dialog.pending_suggestion = false;
                        }
                        if let Some(view) = view {
                            self.branch_tags_loaded(&view, true);
                        }
                        // Python `result.get("tags_fresh") is False`：仅在显式
                        // false 时撤销（缺省 None 不触发）。
                        if matches!(
                            suggest_result.get("tags_fresh"),
                            Some(Value::Bool(false))
                        ) {
                            self.revoke_tag_freshness(
                                "Tags 未同步；请取消并刷新 / Tags not synchronized; cancel and refresh",
                            );
                        }
                        self.tag_dialog.as_ref()?;
                        let suggestion = suggest_result
                            .get("suggestion")
                            .and_then(Value::as_str)
                            .unwrap_or("")
                            .to_string();
                        let message = if !suggestion.is_empty() {
                            if let Some(dialog) = self.tag_dialog.as_mut() {
                                if dialog.input.trim().is_empty() {
                                    dialog.input = suggestion.clone();
                                }
                            }
                            match suggest_result.get("source").and_then(Value::as_str) {
                                Some("pom") => "默认值来自所选分支的 pom.xml；创建前仍会检查重名 / Suggested from pom.xml; duplicates are checked",
                                Some("refreshed_tags") => "已重新 Fetch 并按远端版本建议；创建前仍会检查重名 / Refreshed origin tags; duplicates are checked",
                                Some("cached_tags") => "按上次同步的远端 Tag 建议；创建前会检查重名 / Suggested from last fetched tags; duplicates are checked",
                                _ => "已按远端版本建议；创建前仍会检查重名 / Suggested from origin; duplicates are checked before creation",
                            }
                        } else {
                            "远端没有同格式 Tag，请手动输入 / No matching origin tags; enter a name manually"
                        };
                        if let Some(dialog) = self.tag_dialog.as_mut() {
                            dialog.suggestion_status = message.to_string();
                        }
                    }
                    Err(error) => {
                        if let Some(dialog) = self.tag_dialog.as_mut() {
                            dialog.pending_suggestion = false;
                        }
                        if matches!(
                            error.code.as_str(),
                            "branch_unverified" | "branch_changed" | "repository_changed"
                        ) {
                            self.local_refs_changed();
                            // desktop_gui.py:2844-2846 `suggestion_failed`：
                            // 分支失效 → 标记 Workflow 过期。
                            self.mark_workflow_stale();
                        }
                        let refresh_suggestion = self
                            .tag_dialog
                            .as_ref()
                            .map(|dialog| dialog.branch == "env-d1" && !dialog.online)
                            .unwrap_or(false);
                        if error.code == "tag_sync_failed" || refresh_suggestion {
                            self.tag_sync_blocked = true;
                            self.revoke_tag_freshness(
                                "Tag 同步失败；取消并刷新 / Tag sync failed; cancel and refresh",
                            );
                            // desktop_gui.py:2847-2850 `suggestion_failed`：
                            // 同步失败 → 标记 Workflow 过期。
                            self.mark_workflow_stale();
                        }
                        let is_pom = self
                            .tag_dialog
                            .as_ref()
                            .map(|dialog| uses_pom_tag_suggestion(&self.workflow_files, &dialog.branch))
                            .unwrap_or(false);
                        let message = if is_pom {
                            "无法读取 pom.xml 版本，请手动输入 / Could not read pom.xml version; enter a name manually"
                        } else if refresh_suggestion || error.code == "tag_sync_failed" {
                            "Tag 同步失败，可编辑；请取消并刷新后重新核对 / Tag sync failed; cancel and refresh before confirming"
                        } else {
                            "无法读取远端版本，请手动输入 / Could not check origin versions; enter a name manually"
                        };
                        if let Some(dialog) = self.tag_dialog.as_mut() {
                            dialog.suggestion_status = message.to_string();
                        }
                        self.status = error.message.clone();
                    }
                }
            }
            JobOutcome::RemoteTagCreated(Ok(result)) => {
                if let Some(job) = self.tag_created(&result) {
                    return Some(job);
                }
            }
            JobOutcome::RemoteTagCreated(Err(error)) => {
                if self.clear_lost_session(&error) {
                    return None;
                }
                self.tag_create_failed(&error);
                return None;
            }
            JobOutcome::TagWorkflowRuns(Ok(result)) => {
                self.tag_workflow_lookup_loaded(&result);
            }
            JobOutcome::TagWorkflowRuns(Err(error)) => {
                if self.clear_lost_session(&error) {
                    return None;
                }
                self.tag_workflow_lookup_failed(&error);
                return None;
            }
            JobOutcome::WorkflowRuns {
                reset,
                revalidate_tags,
                update_status,
                result,
            } => match result {
                Ok(value) => self.workflow_tags_loaded(&value, reset, update_status),
                Err(error) => {
                    if self.clear_lost_session(&error) {
                        return None;
                    }
                    self.workflow_load_failed(&error, reset, update_status, revalidate_tags);
                }
            },
            JobOutcome::WorkflowRunJobs(result) => {
                self.workflow_jobs_result(result);
            }
            JobOutcome::WorkflowRunApprovals(result) => {
                self.workflow_approvals_result(result);
            }
            JobOutcome::WorkflowDetailPreview(result) => {
                self.workflow_detail_preview_result(result);
            }
            JobOutcome::WorkflowDetailAssociation(result) => {
                self.workflow_detail_association_result(result);
            }
        }
        if !self.busy && refresh_activity && generation == self.connection_generation {
            return Some(self.start_activity_job());
        }
        self.drain_pending_jobs()
    }

    /// Drive pending work after a UI frame or a worker completion, like `_drain_events`.
    pub fn drain_pending_jobs(&mut self) -> Option<Job> {
        // A job queued by `workflow_selected` already reserved the worker by setting busy.
        // Hand it off before checking whether a new job can start.
        if !self.spawned_jobs.is_empty() {
            return Some(self.spawned_jobs.remove(0));
        }
        if self.busy {
            return None;
        }
        if self.pending_ref_refresh {
            self.pending_ref_refresh = false;
            if let Some(job) = self.refresh_tags() {
                return Some(job);
            }
        }
        if let Some(sha) = self.pending_commit_sha.take() {
            if let Some(job) = self.load_commit_detail(&sha) {
                return Some(job);
            }
        }
        if !self.busy && self.tag_load_pending && self.selected_page == Page::Tags {
            if let Some(job) = self.load_branch_tags(true, false) {
                return Some(job);
            }
        }
        if let Some(job) = self.resume_tag_request() {
            return Some(job);
        }
        if !self.busy {
            if let Some(job) = self.maybe_start_tag_workflow_lookup() {
                return Some(job);
            }
        }
        // desktop_gui.py:4145-4148：Workflow 页 pending 加载（explicit=revalidate）。
        if !self.busy
            && self.workflow_load_pending
            && self.selected_page == Page::Workflow
        {
            let explicit = self.workflow_revalidate_pending;
            if let Some(job) = self.load_workflow_tags(true, explicit, explicit) {
                return Some(job);
            }
        }
        if let Some(index) = self.pending_workflow_approval_row.take() {
            if self.selected_page == Page::Workflow {
                if let Some(job) = self.authorize_workflow_approvals(index) {
                    return Some(job);
                }
            }
        }
        // desktop_gui.py:2035-2091：行点击时若 worker 已被审批请求占用，懒加载 Job
        // 只被标记 `jobs_waiting`；worker 释放后必须补发一次，否则该行永远停在
        // “正在读取部署 Job”。仅消费仍为当前选中行的等待标记。
        if self.selected_page == Page::Workflow {
            let waiting = self
                .workflow_visible_selection()
                .map(|(_, index)| index)
                .filter(|index| {
                    self.workflow_rows
                        .get(*index)
                        .map(|row| row.get("jobs_waiting").map(python_truthy).unwrap_or(false))
                        .unwrap_or(false)
                });
            if let Some(index) = waiting {
                if let Some(job) = self.queue_workflow_jobs(index) {
                    return Some(job);
                }
            }
        }
        if !self.busy && self.pending_branch_save && self.remote_fresh {
            return self.save_branch_selection();
        }
        if !self.busy {
            if let Some(job) = self.load_tag_preview() {
                return Some(job);
            }
        }
        if !self.busy && self.tag_dialog.is_none() {
            if let Some(job) = self.load_next_tag_history() {
                return Some(job);
            }
            if !self.busy {
                if let Some(job) = self.load_reachable_tags() {
                    return Some(job);
                }
            }
        }
        // desktop_gui.py:4152：空闲时推进 Workflow 详情（预览/关联双阶段）。
        if !self.busy {
            if let Some(job) = self.load_workflow_detail() {
                return Some(job);
            }
        }
        None
    }

    fn start_activity_job(&mut self) -> Job {
        // Python 在 drain 内同步调用 activity()；Rust 侧作为一次性任务执行，
        // 完成后不再触发自动刷新（refresh_activity=false）。
        self.busy = true;
        self.read_only_worker = false;
        self.association_worker = false;
        Job {
            generation: self.connection_generation,
            refresh_activity: false,
            kind: JobKind::Activity,
        }
    }

    /// `_workspace_loaded`（desktop_gui.py:723-728）。
    pub fn workspace_loaded(&mut self, repositories: Vec<WorkspaceRepository>) {
        let count = repositories.len();
        self.workspace_repositories = repositories;
        self.status = format!("找到 {count} 个 Git 仓库；请选择仓库 / Select a repository");
    }

    /// `_connected`（desktop_gui.py:886-1005）。
    ///
    /// 返回 Changes/PR 页 deferred 分支刷新需要执行的 [`Job`]（其余场景为 None，
    /// 初始 Fetch 仍由调用方通过 [`AppState::initial_fetch_job`] 触发）。
    pub fn connected(&mut self, success: ConnectSuccess) -> Option<Job> {
        let ConnectSuccess {
            info,
            branches: cache,
            tags,
            settings,
        } = success;

        self.origin_url = info.origin_url.clone();
        self.tag_load_pending_reset();
        let tag_rules = settings
            .get("tag_rules")
            .cloned()
            .unwrap_or_else(|| json!({}));
        self.apply_tag_rules(&tag_rules);

        let branches_list = cache
            .get("branches")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        let mut names = Vec::new();
        let mut shas = HashMap::new();
        for item in &branches_list {
            if let Some(name) = item.get("name").and_then(Value::as_str) {
                names.push(name.to_string());
                if let Some(sha) = item.get("sha").and_then(Value::as_str) {
                    shas.insert(name.to_string(), sha.to_string());
                }
            }
        }
        self.remote_branches = names.clone();
        self.remote_branch_shas = shas;
        self.remote_fresh = false;
        self.tags_fresh = false;
        self.filter_branch_options();

        // 仓库信息与 workflow 文件（desktop_gui.py:895-896）。
        let workflow_files: Vec<String> = cache
            .get("workflow_files")
            .and_then(Value::as_array)
            .map(|items| {
                items
                    .iter()
                    .filter_map(Value::as_str)
                    .map(str::to_string)
                    .collect()
            })
            .unwrap_or_default();
        let repository = info.repository.clone();
        let login = info.login.clone();
        let visibility = if info.private { "private" } else { "public" };
        let current_branch = info.current_branch.clone();
        let credential_read_warning = info.credential_read_warning;
        let credential_storage_warning = info.credential_storage_warning;
        let credential_storage_hint = info.credential_storage_hint.clone();
        self.repo_info = Some(info);
        self.apply_workflow_files(&workflow_files);

        // 分支选择恢复与旧版草稿兼容（desktop_gui.py:900-933）。
        let repo_key = repository.to_lowercase();
        let draft_value = settings.get("draft").cloned().unwrap_or(Value::Null);
        let draft_map = draft_value.as_object();
        let draft_base = draft_map
            .and_then(|map| map.get("base_branch"))
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let draft_source = draft_map
            .and_then(|map| map.get("source_branch"))
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let legacy_matches = draft_map
            .and_then(|map| map.get("repository"))
            .and_then(Value::as_str)
            .map(|value| value.to_lowercase() == repo_key)
            .unwrap_or(false)
            && !draft_base.is_empty()
            && !draft_source.is_empty()
            && draft_base != draft_source;
        self.connected_draft = if legacy_matches {
            Some(draft_value.clone())
        } else {
            None
        };

        let saved_selection = settings
            .get("branch_selection")
            .and_then(Value::as_object)
            .and_then(|map| {
                let saved_repository = map.get("repository")?.as_str()?;
                if saved_repository.to_lowercase() != repo_key {
                    return None;
                }
                Some((
                    map.get("base_branch")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_string(),
                    map.get("source_branch")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_string(),
                ))
            });
        let (wanted_base, wanted_source) = match saved_selection {
            Some(pair) => pair,
            None if legacy_matches => (draft_base.clone(), draft_source.clone()),
            None => (
                String::new(),
                if names.iter().any(|name| name == &current_branch) {
                    current_branch
                } else {
                    String::new()
                },
            ),
        };
        let base_name = if names.iter().any(|name| name == &wanted_base) {
            wanted_base.clone()
        } else {
            String::new()
        };
        let source_name = if names.iter().any(|name| name == &wanted_source) {
            wanted_source.clone()
        } else {
            String::new()
        };
        self.saved_branches_pending.clear();
        for (field, name) in [("base", &wanted_base), ("source", &wanted_source)] {
            if !name.is_empty() && !names.iter().any(|item| item == name) {
                self.saved_branches_pending
                    .insert(field.to_string(), name.clone());
            }
        }
        self.base = if base_name.is_empty() {
            String::new()
        } else {
            format!("origin/{base_name}")
        };
        self.base_search = self.base.clone();
        self.source = if source_name.is_empty() {
            String::new()
        } else {
            format!("origin/{source_name}")
        };
        self.source_search = self.source.clone();
        self.filter_branch_options();
        let draft_matches =
            legacy_matches && base_name == draft_base && source_name == draft_source;
        if draft_matches {
            self.title = draft_map
                .and_then(|map| map.get("title"))
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            self.body = draft_map
                .and_then(|map| map.get("body"))
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            self.draft_context = Some(DraftContext {
                repository: repository.clone(),
                base: (!base_name.is_empty()).then(|| base_name.clone()),
                source: (!source_name.is_empty()).then(|| source_name.clone()),
            });
            self.auto_title = None;
            self.auto_body = None;
        } else {
            self.title.clear();
            self.body.clear();
            self.auto_title = None;
            self.auto_body = None;
            self.draft_context = None;
        }

        // Reviewer 预填（desktop_gui.py:935-951）。
        let saved_reviewers = settings
            .get("reviewer_selection")
            .and_then(Value::as_object)
            .and_then(|map| {
                let saved_repository = map.get("repository")?.as_str()?;
                if saved_repository.to_lowercase() != repo_key {
                    return None;
                }
                let reviewers = map.get("reviewers")?.as_array()?;
                Some(
                    reviewers
                        .iter()
                        .filter_map(Value::as_str)
                        .map(str::to_string)
                        .collect::<Vec<String>>(),
                )
            });
        if let Some(reviewers) = saved_reviewers {
            self.selected_reviewers = reviewers;
        } else if legacy_matches && (wanted_base.clone(), wanted_source.clone()) == (draft_base.clone(), draft_source.clone()) {
            let mut reviewers: Vec<String> = draft_map
                .and_then(|map| map.get("reviewers"))
                .and_then(Value::as_array)
                .map(|items| {
                    items
                        .iter()
                        .filter_map(Value::as_str)
                        .map(str::to_string)
                        .collect()
                })
                .unwrap_or_default();
            if !reviewers
                .iter()
                .any(|login| login.eq_ignore_ascii_case("copilot"))
            {
                reviewers.push("copilot".to_string());
            }
            self.selected_reviewers = reviewers;
        } else {
            self.selected_reviewers = vec!["copilot".to_string()];
        }
        self.special_reviewers = self
            .selected_reviewers
            .iter()
            .filter(|login| login.eq_ignore_ascii_case("copilot"))
            .cloned()
            .collect();
        self.verified_reviewers.clear();

        // 标签视图状态（desktop_gui.py:958-959）。
        self.tag_freshness_notice = "正在刷新 / Refreshing".to_string();
        self.branch_tags_loaded(&tags, true);

        // 账号与状态栏（desktop_gui.py:961-994）。
        self.account = format!("Connected as {login} / 已连接 {login}");
        let cache_state = cache
            .get("cache_state")
            .and_then(Value::as_str)
            .unwrap_or("");
        let cache_notice = match cache_state {
            "readable" => format!(
                "已显示 {} 个缓存分支 / Showing {} cached branches",
                names.len(),
                names.len()
            ),
            "partial" => "分支缓存不完整 / Partial branch cache".to_string(),
            "missing" => "无缓存分支 / No cached branches".to_string(),
            _ => "无法读取分支缓存 / Branch cache unreadable".to_string(),
        };
        self.connection_notice.clear();
        let mut activity_detail = String::new();
        if credential_storage_warning {
            let notice = if credential_storage_hint.is_empty() {
                CREDENTIAL_STORAGE_WARNING.to_string()
            } else {
                format!("{CREDENTIAL_STORAGE_WARNING}；{credential_storage_hint}")
            };
            self.connection_notice = notice;
            activity_detail = CREDENTIAL_STORAGE_WARNING.to_string();
        } else if credential_read_warning {
            self.connection_notice = CREDENTIAL_READ_WARNING.to_string();
            activity_detail = CREDENTIAL_READ_WARNING.to_string();
        }
        if !self.connection_notice.is_empty() {
            // 本地凭据通知只写一次；持久化到 Activity 列表（desktop_gui.py:979-985）。
            self.local_activity_records.push(ActivityRecord {
                time: local_time_hms(),
                stage: "credential".to_string(),
                outcome: "warning".to_string(),
                detail: activity_detail,
            });
        }
        let branch_only = matches!(self.selected_page, Page::Changes | Page::Pr);
        let deferred = branch_only
            || (self.selected_page == Page::Workflow && self.workflow_files.len() == 1);
        self.branch_fetch_deferred = deferred;
        let next_step = if deferred {
            "正在读取部署记录 / Loading deployments"
        } else {
            "等待刷新 / Refresh pending"
        };
        let mut status = format!("已连接 {repository} ({visibility})；{cache_notice}；{next_step}");
        if !self.connection_notice.is_empty() {
            status.push('；');
            status.push_str(&self.connection_notice);
        }
        self.status = status;
        self.connection_notice.clear();

        if deferred {
            if branch_only {
                return self.refresh_origin_branches();
            }
            // desktop_gui.py:995-1000：preview 缓存先行渲染，随后排队实时加载
            //（drain 路径 update_status=false，与 Python `_drain_events` 一致）。
            if let Some(preview) = cache.get("preview").filter(|value| !value.is_null()) {
                self.workflow_tags_loaded(preview, true, false);
            }
            self.queue_workflow_load();
        } else {
            // desktop_gui.py:1004-1005：after_idle 触发初始 Fetch。
            self.initial_fetch_pending = true;
        }
        None
    }

    /// `_connect_failed`（desktop_gui.py:833-838）。
    pub fn connect_failed(&mut self, error: &ClientError, manual_token: bool) {
        if manual_token
            || !matches!(
                error.code.as_str(),
                "credential_missing" | "credential_invalid" | "github_auth_failed"
            )
        {
            self.status = format!("{} · 见连接诊断 / See Connection Help", error.message);
            return;
        }
        self.status =
            "Git 凭据无效或缺失，请输入另一账号的 PAT（不会覆盖无关仓库凭据） / Enter this repository's PAT"
                .to_string();
        self.enter_token();
    }

    /// `_enter_token`（desktop_gui.py:857-864）：仅在有仓库路径且空闲时请求输入。
    fn enter_token(&mut self) {
        if self.repo_path.trim().is_empty() || self.busy {
            return;
        }
        self.token_prompt_requested = true;
        self.token_prompt_requests += 1;
    }

    /// `_apply_tag_rules`（desktop_gui.py:866-870）。
    pub fn apply_tag_rules(&mut self, tag_rules: &Value) {
        let default_filter = tag_rules
            .get("branch_filter")
            .and_then(Value::as_str)
            .unwrap_or("env-d*")
            .to_string();
        self.tag_rules = tag_rules.clone();
        self.tag_branch_default = default_filter.clone();
        self.tag_branch_search = default_filter;
        self.tag_branch_default_active = true;
        self.tag_suggestion_branches = tag_rules
            .get("suggestions")
            .and_then(Value::as_array)
            .map(|items| {
                items
                    .iter()
                    .filter_map(|rule| rule.get("branch").and_then(Value::as_str))
                    .map(str::to_string)
                    .collect()
            })
            .unwrap_or_default();
    }

    /// `_apply_workflow_files`（desktop_gui.py:872-881）。
    /// `_tags_need_retry`（desktop_gui.py:3988-3993，AC-1）：
    /// 已连接但视图不新鲜（未加载/失败/过期）时提供重试入口。
    pub fn tags_need_retry(&self) -> bool {
        self.repo_info.is_some() && !self.tags_fresh
    }

    pub fn apply_workflow_files(&mut self, files: &[String]) {
        if let Some(info) = self.repo_info.as_mut() {
            info.workflow_files = files.to_vec();
        }
        self.workflow_files = files.to_vec();
        self.workflow_name = if files.len() == 1 {
            files[0].clone()
        } else {
            String::new()
        };
        if self.tag_branch_default_active {
            let mut branch_filter = self.tag_branch_default.clone();
            if files.len() == 1 && files[0] == PUSH_WORKFLOW {
                branch_filter = POM_TAG_BRANCHES
                    .iter()
                    .find(|name| self.remote_branch_shas.contains_key(**name))
                    .map(|name| name.to_string())
                    .unwrap_or_else(|| POM_TAG_BRANCHES[0].to_string());
            }
            self.tag_branch_search = branch_filter;
            self.tag_branch_default_active = true;
        }
    }

    fn tag_load_pending_reset(&mut self) {
        self.tag_load_pending = false;
        self.tag_freshness_notice.clear();
    }

    /// `_render_activity`（desktop_gui.py:3282-3304）：
    /// 把本地凭据通知插入到最后一条 `stage=connect` 记录之后，不重复、不丢空态。
    pub fn render_activity(&mut self, result: &Value) {
        let backend_records: Vec<ActivityRecord> = result
            .get("records")
            .and_then(Value::as_array)
            .map(|items| {
                items
                    .iter()
                    .filter_map(activity_record_from_value)
                    .collect()
            })
            .unwrap_or_default();
        let local_records = self.local_activity_records.clone();
        let mut insert_at = 0usize;
        for (index, item) in backend_records.iter().enumerate() {
            if item.stage == "connect" {
                insert_at = index + 1;
            }
        }
        let mut records = Vec::with_capacity(backend_records.len() + local_records.len());
        records.extend_from_slice(&backend_records[..insert_at]);
        records.extend(local_records);
        records.extend_from_slice(&backend_records[insert_at..]);
        self.activity_rows.clear();
        if records.is_empty() {
            self.activity_rows.push(ActivityRow {
                id: "empty".to_string(),
                time: "—".to_string(),
                stage: "—".to_string(),
                outcome: "—".to_string(),
                detail: NO_ACTIVITY_TEXT.to_string(),
                tag: String::new(),
            });
            return;
        }
        for (index, item) in records.into_iter().enumerate() {
            let tag = match item.outcome.as_str() {
                "ok" | "warning" | "error" | "started" | "skipped" => item.outcome.clone(),
                _ => String::new(),
            };
            self.activity_rows.push(ActivityRow {
                id: index.to_string(),
                time: item.time,
                stage: item.stage,
                outcome: item.outcome,
                detail: item.detail,
                tag,
            });
        }
    }

    /// `_fetched` 的状态部分（desktop_gui.py:1074-1119）。
    pub fn fetch_loaded(&mut self, fetch: &Value, combined: bool) {
        let branches_list = fetch
            .get("branches")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        self.tag_load_pending = false;
        let mut names = Vec::new();
        let mut shas = HashMap::new();
        for item in &branches_list {
            if let Some(name) = item.get("name").and_then(Value::as_str) {
                names.push(name.to_string());
                if let Some(sha) = item.get("sha").and_then(Value::as_str) {
                    shas.insert(name.to_string(), sha.to_string());
                }
            }
        }
        let previous_base = Self::selected_remote_branch(&self.base);
        let previous_source = Self::selected_remote_branch(&self.source);
        let wanted_base = if !previous_base.is_empty() {
            previous_base
        } else {
            self.saved_branches_pending
                .get("base")
                .cloned()
                .unwrap_or_default()
        };
        let wanted_source = if !previous_source.is_empty() {
            previous_source
        } else {
            self.saved_branches_pending
                .get("source")
                .cloned()
                .unwrap_or_default()
        };
        let wanted = [wanted_base.clone(), wanted_source.clone()];
        self.saved_branches_pending.clear();
        self.remote_branches = names;
        self.remote_branch_shas = shas;
        let workflow_files: Vec<String> = fetch
            .get("workflow_files")
            .and_then(Value::as_array)
            .map(|items| {
                items
                    .iter()
                    .filter_map(Value::as_str)
                    .map(str::to_string)
                    .collect()
            })
            .unwrap_or_default();
        if workflow_files != self.workflow_files {
            self.apply_workflow_files(&workflow_files);
        }
        self.remote_fresh = true;
        self.tags_fresh = fetch
            .get("tags_fresh")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        self.filter_branch_options();
        self.apply_fetched_branch(BranchField::Base, &wanted_base);
        self.apply_fetched_branch(BranchField::Source, &wanted_source);
        self.filter_branch_options();

        // 旧版草稿迁移（desktop_gui.py:1095-1101）。
        let draft = self.connected_draft.take();
        if let Some(draft) = draft {
            let draft_map = draft.as_object();
            let draft_base = draft_map
                .and_then(|map| map.get("base_branch"))
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            let draft_source = draft_map
                .and_then(|map| map.get("source_branch"))
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            if self.draft_context.is_none()
                && self.title.is_empty()
                && self.body.is_empty()
                && Self::selected_remote_branch(&self.base) == draft_base
                && Self::selected_remote_branch(&self.source) == draft_source
            {
                self.title = draft_map
                    .and_then(|map| map.get("title"))
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                self.body = draft_map
                    .and_then(|map| map.get("body"))
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                let repository = self
                    .repo_info
                    .as_ref()
                    .map(|info| info.repository.clone())
                    .unwrap_or_default();
                self.draft_context = Some(DraftContext {
                    repository,
                    base: (!draft_base.is_empty()).then_some(draft_base),
                    source: (!draft_source.is_empty()).then_some(draft_source),
                });
                self.auto_title = None;
                self.auto_body = None;
            }
        }

        self.comparison = None;
        self.inspection = None;
        self.file_items.clear();
        self.file_tree_nodes.clear();
        self.file_tree_roots.clear();
        self.file_tree_files.clear();
        self.file_tree_selection = None;
        self.set_patch("Fetch completed. Compare the selected remote branches.");
        self.clear_commit_history("Compare branches to view source branch history.");
        self.summary = "Remote branch refs refreshed from origin.".to_string();
        self.result_url.clear();
        self.pr_result_text.clear();
        let count = fetch.get("count").and_then(Value::as_i64).unwrap_or(0);
        let added = fetch.get("added").and_then(Value::as_i64).unwrap_or(0);
        let updated = fetch.get("updated").and_then(Value::as_i64).unwrap_or(0);
        let mut status = format!(
            "Fetch 完成：{count} 个远程分支，新增 {added}，更新 {updated} / Fetch complete: {count} branches, {added} new, {updated} updated"
        );
        if combined {
            let tags_count = fetch.get("tags_count").and_then(Value::as_i64).unwrap_or(0);
            status.push_str(&format!(" · {tags_count} Tags"));
        }
        if wanted
            .iter()
            .any(|name| !name.is_empty() && !self.remote_branch_shas.contains_key(name))
        {
            status.push_str("；原选分支已不可用，请重新选择 / A selected branch is unavailable; select it again");
        }
        self.status = status;
        if combined {
            self.tag_freshness_notice.clear();
        } else {
            self.tag_freshness_notice = "本地 Tags 待同步 / Local tags await sync".to_string();
            self.render_branch_tags(true);
            if self.selected_page == Page::Tags {
                self.queue_branch_tag_load();
            }
            // desktop_gui.py `_fetched`：Workflow 页在打开时按需加载；
            // 非组合 Fetch 完成后标记重新加载（`_queue_workflow_load` 内部
            // 有 loaded/initial_fetch_pending 守卫，排队本身无副作用）。
            if self.selected_page == Page::Workflow {
                self.queue_workflow_load();
            }
        }
    }

    /// `_fetched` 逐个分支恢复选择并保留用户正在输入的搜索文本
    /// （desktop_gui.py:1088-1094）。
    fn apply_fetched_branch(&mut self, field: BranchField, name: &str) {
        let selected = if self.remote_branch_shas.contains_key(name) {
            format!("origin/{name}")
        } else {
            String::new()
        };
        let (current, search) = match field {
            BranchField::Base => (&mut self.base, &mut self.base_search),
            BranchField::Source => (&mut self.source, &mut self.source_search),
        };
        if *current != selected {
            let typed = if *search != *current {
                Some(search.clone())
            } else {
                None
            };
            *current = selected.clone();
            *search = selected;
            if let Some(typed) = typed {
                *search = typed;
            }
        }
    }

    /// `_tags_refresh_failed` 的状态部分（desktop_gui.py:1158-1171）。
    pub fn tags_refresh_failed(&mut self, error: &ClientError, initial: bool) {
        self.cancel_tag_history();
        self.remote_fresh = false;
        self.tags_fresh = false;
        self.tag_load_pending = false;
        self.online_tag_available = matches!(
            error.code.as_str(),
            "git_ref_case_conflict" | "git_fetch_failed" | "git_sync_failed"
        );
        self.tag_freshness_notice = if self.online_tag_available {
            "列表过期，创建 Tag 时将在线核对所选分支 / Stale list; Create tag verifies the branch on GitHub"
                .to_string()
        } else {
            "刷新失败，已显示数据过期；请重试 / Refresh failed; displayed data is stale. Retry."
                .to_string()
        };
        self.render_branch_tags(true);
        self.status = format!(
            "Fetch 失败；缓存可能过期 / Fetch failed; cache may be stale: {}",
            error.message
        );
        if initial && self.selected_page == Page::Workflow {
            self.queue_workflow_load();
        }
    }

    /// `_inspected`（desktop_gui.py:3501-3514）。
    pub fn inspected(&mut self, result: &Value) {
        self.inspection = Some(result.clone());
        let exists = result.get("exists").and_then(Value::as_bool) == Some(true);
        if exists {
            let pr = result.get("pull_request").cloned().unwrap_or(Value::Null);
            let url = pr.get("url").and_then(Value::as_str).unwrap_or("").to_string();
            let number = pr.get("number").map(json_scalar_text).unwrap_or_default();
            let title = pr.get("title").and_then(Value::as_str).unwrap_or("");
            self.result_url = url;
            self.pr_result_text =
                format!("已有匹配的开放 PR #{number}：{title} / Existing matching open PR");
            self.status = "发现匹配 PR；已禁用重复创建 / Matching PR found; duplicate creation disabled"
                .to_string();
        } else {
            self.result_url.clear();
            self.pr_result_text =
                "未发现匹配的开放 PR / No matching open PR found".to_string();
            self.status = if self.comparison.as_ref().is_some_and(|result| result["ahead_by"] == 0) {
                "Source 没有独有提交 / No commits unique to Source".to_string()
            } else {
                "可核对标题和正文后创建 / Review the title and description before creating".to_string()
            };
        }
    }

    // ---- G2：审核人 / PR 创建流程 ---------------------------------------

    /// 搜索输入文本框（对应 Python `query.set(text)`）。
    pub fn set_reviewer_query(&mut self, text: &str) {
        self.reviewer_query = text.to_string();
    }

    /// `search_reviewers`（desktop_gui.py:3402-3410）：需要已连接且空闲。
    ///
    /// 空查询只更新状态栏，不发起任务。
    pub fn search_reviewers(&mut self) -> Option<Job> {
        if self.repo_info.is_none() || self.busy {
            return None;
        }
        let query = self.reviewer_query.trim().to_string();
        if query.is_empty() {
            self.status = "请输入审核人搜索词 / Enter a reviewer search query".to_string();
            return None;
        }
        self.busy = true;
        self.read_only_worker = false;
        self.association_worker = false;
        self.status = "搜索可分配审核人… / Searching assignable reviewers…".to_string();
        Some(Job {
            generation: self.connection_generation,
            refresh_activity: true,
            kind: JobKind::SearchReviewers { query },
        })
    }

    /// `reviewer_search_button` 启用条件（desktop_gui.py:4021）。
    pub fn can_search_reviewers(&self) -> bool {
        self.repo_info.is_some() && !self.busy
    }

    /// `reviewer_add_button` 启用条件（desktop_gui.py:4022）。
    pub fn can_add_reviewer(&self) -> bool {
        !self.reviewer_results.is_empty() && !self.busy
    }

    /// `reviewer_remove_button` 启用条件（desktop_gui.py:4023）。
    pub fn can_remove_reviewer(&self) -> bool {
        !self.selected_reviewers.is_empty() && !self.busy
    }

    /// `_reviewers_found`（desktop_gui.py:3412-3437）。
    ///
    /// 搜索是当前比较内的追加式验证：候选列表整体替换；已选审核人按大小写不敏感
    /// 匹配到候选时替换成候选的规范登录名并标记已验证，未匹配的保持未验证。
    pub fn reviewers_found(&mut self, result: &Value) {
        let candidates: Vec<ReviewerCandidate> = result
            .get("reviewers")
            .and_then(Value::as_array)
            .map(|items| {
                items
                    .iter()
                    .filter_map(ReviewerCandidate::from_value)
                    .collect()
            })
            .unwrap_or_default();
        for item in &candidates {
            if item.kind == "copilot" && !self.special_reviewers.iter().any(|l| l == &item.login) {
                self.special_reviewers.push(item.login.clone());
            }
        }
        let mut canonical: Vec<String> = Vec::with_capacity(self.selected_reviewers.len());
        for login in &self.selected_reviewers {
            let matched = candidates
                .iter()
                .find(|item| item.login.eq_ignore_ascii_case(login))
                .map(|item| item.login.clone());
            match matched {
                Some(canonical_login) => {
                    if !self.verified_reviewers.iter().any(|l| l == &canonical_login) {
                        self.verified_reviewers.push(canonical_login.clone());
                    }
                    canonical.push(canonical_login);
                }
                None => canonical.push(login.clone()),
            }
        }
        self.selected_reviewers = canonical;
        self.reviewer_results = candidates;
        self.reviewer_result_selection = None;
        self.status = format!(
            "找到 {} 个可分配候选人 / {} assignable candidates",
            self.reviewer_results.len(),
            self.reviewer_results.len()
        );
    }

    /// 候选列表当前行标签（desktop_gui.py:3429-3434）。
    pub fn reviewer_result_labels(&self) -> Vec<String> {
        self.reviewer_results
            .iter()
            .map(|item| {
                if item.kind == "copilot" {
                    "GitHub Copilot code review / Copilot 代码审查".to_string()
                } else if !item.name.is_empty() {
                    format!("{} — {}", item.login, item.name)
                } else {
                    item.login.clone()
                }
            })
            .collect()
    }

    /// 已选审核人列表当前行标签（desktop_gui.py:3463-3474 `_render_selected_reviewers`）。
    pub fn reviewer_selected_labels(&self) -> Vec<String> {
        self.selected_reviewers
            .iter()
            .map(|login| {
                if self.special_reviewers.iter().any(|item| item == login) {
                    let mut label = "GitHub Copilot code review / Copilot 代码审查".to_string();
                    let mut marker = " · 特殊 reviewer / special reviewer".to_string();
                    if !self.verified_reviewers.iter().any(|item| item == login) {
                        marker.push_str(" · 未验证 / unverified");
                    }
                    label.push_str(&marker);
                    label
                } else if self.verified_reviewers.iter().any(|item| item == login) {
                    login.clone()
                } else {
                    format!("{login} · 未验证 / unverified")
                }
            })
            .collect()
    }

    /// 在候选列表高亮一行（对应 `reviewer_results.selection_set(index)`，desktop_gui.py:3439-3443）。
    pub fn select_reviewer_candidate(&mut self, index: Option<usize>) {
        self.reviewer_result_selection = index.filter(|i| *i < self.reviewer_results.len());
    }

    /// 在已选审核人列表高亮一行（对应 `reviewer_selected.selection_set(index)`，desktop_gui.py:3453-3457）。
    pub fn select_reviewer_selected(&mut self, index: Option<usize>) {
        self.reviewer_selected = index.filter(|i| *i < self.selected_reviewers.len());
    }

    /// 选择并添加候选（UI 点击用）。
    pub fn add_reviewer_at(&mut self, index: usize) {
        self.select_reviewer_candidate(Some(index));
        self.add_reviewer();
    }

    /// 移除已选审核人（UI 点击用）。
    pub fn remove_reviewer_at(&mut self, index: usize) {
        self.select_reviewer_selected(Some(index));
        self.remove_reviewer();
    }

    /// `add_reviewer`（desktop_gui.py:3439-3451）。
    ///
    /// 无选中行直接返回；相同登录名（大小写不敏感）不重复加入已选列表；
    /// 加入即标记已验证，Copilot 候选同时记入特殊审核人。
    pub fn add_reviewer(&mut self) {
        let Some(index) = self.reviewer_result_selection else {
            return;
        };
        let Some(candidate) = self.reviewer_results.get(index).cloned() else {
            return;
        };
        let login = candidate.login;
        if !self
            .selected_reviewers
            .iter()
            .any(|item| item.eq_ignore_ascii_case(&login))
        {
            self.selected_reviewers.push(login.clone());
        }
        if !self.verified_reviewers.iter().any(|item| item == &login) {
            self.verified_reviewers.push(login.clone());
        }
        if candidate.kind == "copilot" && !self.special_reviewers.iter().any(|item| item == &login) {
            self.special_reviewers.push(login);
        }
    }

    /// `remove_reviewer`（desktop_gui.py:3453-3461）。
    ///
    /// 从已选、已验证、特殊审核人三处同时移除同一登录名。
    pub fn remove_reviewer(&mut self) {
        let Some(index) = self.reviewer_selected else {
            return;
        };
        if index >= self.selected_reviewers.len() {
            return;
        }
        let login = self.selected_reviewers.remove(index);
        self.verified_reviewers.retain(|item| item != &login);
        self.special_reviewers.retain(|item| item != &login);
        self.reviewer_selected = None;
    }

    /// `_pr_create_context`（desktop_gui.py:3516-3524）。
    pub fn pr_create_context(&self) -> PrCreateContext {
        let comparison = self.comparison.as_ref();
        let base_sha = comparison
            .and_then(|value| value.get("base_sha"))
            .and_then(Value::as_str)
            .map(str::to_string);
        let source_sha = comparison
            .and_then(|value| value.get("source_sha"))
            .and_then(Value::as_str)
            .map(str::to_string);
        PrCreateContext {
            repository: self
                .repo_info
                .as_ref()
                .map(|info| info.repository.clone()),
            base: Self::selected_remote_branch(&self.base),
            source: Self::selected_remote_branch(&self.source),
            base_sha,
            source_sha,
            reviewers: self.selected_reviewers.clone(),
        }
    }

    /// `confirm_create` 的入口（desktop_gui.py:3526-3557）。
    ///
    /// - 未验证的已选审核人非空 → 启动验证任务（`JobKind::VerifyReviewers`）；
    /// - 全部已验证 → 直接进入确认步骤（`_show_create_confirmation`），返回 None。
    pub fn confirm_create(&mut self) -> Option<Job> {
        if !self.can_start_create() {
            return None;
        }
        let unverified: Vec<String> = self
            .selected_reviewers
            .iter()
            .filter(|login| !self.verified_reviewers.iter().any(|item| item == *login))
            .cloned()
            .collect();
        if unverified.is_empty() {
            self.show_create_confirmation();
            return None;
        }
        let context = self.pr_create_context();
        let special = self.special_reviewers.clone();
        self.busy = true;
        self.read_only_worker = false;
        self.association_worker = false;
        self.status =
            "正在验证所选审核人… / Verifying selected reviewers…".to_string();
        Some(Job {
            generation: self.connection_generation,
            refresh_activity: true,
            kind: JobKind::VerifyReviewers {
                context,
                selected: unverified,
                special,
            },
        })
    }

    /// `_reviewers_verified_before_create`（desktop_gui.py:3559-3580）。
    ///
    /// 上下文（仓库/分支/SHA/审核人列表）在验证期间变化时按
    /// `reviewer_validation_stale` 走失败路径；否则合并规范登录名、更新验证集合
    /// 与特殊审核人，满足 `_can_create` 后进入确认步骤。
    pub fn reviewers_verified_before_create(&mut self, result: &Value) {
        let context_changed = result
            .get("context")
            .cloned()
            .unwrap_or(Value::Null);
        let current_context = self.pr_create_context_value();
        if context_changed != current_context {
            let error = ClientError::new(
                "reviewer_validation_stale",
                "Branch or reviewer selection changed; verify again.",
            );
            self.pr_create_failed(&error);
            return;
        }
        let mut canonical: HashMap<String, String> = HashMap::new();
        if let Some(items) = result.get("reviewers").and_then(Value::as_array) {
            for item in items {
                let login = item.get("login").and_then(Value::as_str).unwrap_or("");
                if login.is_empty() {
                    continue;
                }
                canonical.insert(login.to_lowercase(), login.to_string());
                if !self.verified_reviewers.iter().any(|l| l == login) {
                    self.verified_reviewers.push(login.to_string());
                }
                if item.get("kind").and_then(Value::as_str) == Some("copilot")
                    && !self.special_reviewers.iter().any(|l| l == login)
                {
                    self.special_reviewers.push(login.to_string());
                }
            }
        }
        self.selected_reviewers = self
            .selected_reviewers
            .iter()
            .map(|login| {
                canonical
                    .get(&login.to_lowercase())
                    .cloned()
                    .unwrap_or_else(|| login.clone())
            })
            .collect();
        if self.can_create() {
            self.status =
                "审核人已验证；请在复核窗口确认 / Reviewers verified; confirm in the review dialog"
                    .to_string();
            self.show_create_confirmation();
        } else {
            self.status = self.create_disabled_reason();
        }
    }

    /// `_pr_create_context` 的 JSON 形式，用于与后端返回的 `context` 逐字段比较。
    fn pr_create_context_value(&self) -> Value {
        let context = self.pr_create_context();
        json!([
            context.repository,
            context.base,
            context.source,
            context.base_sha,
            context.source_sha,
            context.reviewers,
        ])
    }

    /// `_pr_create_failed`（desktop_gui.py:3582-3596）。
    ///
    /// 分支/比较类错误先使旧比较失效；内联文案 + 状态栏 + 错误对话框载荷；
    /// `github_*` 类错误清空 `inspection` 迫使重新检查。
    pub fn pr_create_failed(&mut self, error: &ClientError) {
        if matches!(
            error.code.as_str(),
            "branch_changed" | "branch_not_found" | "comparison_incomplete" | "comparison_stale"
        ) {
            self.invalidate_selection();
        }
        self.pr_result_text = format!(
            "PR 创建失败：{} / Pull request failed: {}",
            error.message, error.message
        );
        self.status = error.message.clone();
        if error.code.starts_with("github_") {
            self.inspection = None;
        }
        let mut dialog_message = error.message.clone();
        if error.code == "github_write_uncertain" {
            dialog_message.push_str("\n请先到 GitHub 核实 PR 是否已创建，再检查或重试。");
        }
        self.pr_create_error = Some(PrCreateError {
            title: "PR 创建失败 / Pull request failed".to_string(),
            message: dialog_message,
            code: error.code.clone(),
        });
    }

    /// 关闭 PR 创建失败错误对话框（对应 Python `messagebox.showerror` 关闭）。
    pub fn dismiss_pr_create_error(&mut self) {
        self.pr_create_error = None;
    }

    /// `_show_create_confirmation`（desktop_gui.py:3598-3637）的状态部分：
    /// 仅在 `can_create` 时生成确认摘要，供 UI 模态确认框展示。
    pub fn show_create_confirmation(&mut self) {
        if !self.can_create() {
            return;
        }
        let base = Self::selected_remote_branch(&self.base);
        let source = Self::selected_remote_branch(&self.source);
        let title = self.title.trim().to_string();
        let body = self.body.clone();
        let reviewers = self.selected_reviewers.clone();
        let info = self.comparison.clone().unwrap_or(Value::Null);
        let repository = self
            .repo_info
            .as_ref()
            .map(|value| value.repository.clone())
            .unwrap_or_default();
        let base_sha = info
            .get("base_sha")
            .and_then(Value::as_str)
            .unwrap_or("");
        let source_sha = info
            .get("source_sha")
            .and_then(Value::as_str)
            .unwrap_or("");
        let short = |value: &str| -> String { value.chars().take(7).collect() };
        let reviewers_text = if reviewers.is_empty() {
            "None".to_string()
        } else {
            reviewers
                .iter()
                .map(|login| {
                    if self.special_reviewers.iter().any(|item| item == login) {
                        "GitHub Copilot code review".to_string()
                    } else {
                        login.clone()
                    }
                })
                .collect::<Vec<_>>()
                .join(", ")
        };
        let summary = format!(
            "合并方向 / Merge: {source} → {base}\nRepository: {repository}\nBase: origin/{base}\nSource: origin/{source}\nSHAs: {}...{}\nReviewers: {reviewers_text}\n\nTitle: {title}\n\nBody:\n{body}",
            short(base_sha),
            short(source_sha)
        );
        self.pending_pr_confirmation = Some(PrConfirmation {
            base,
            source,
            title,
            body,
            reviewers,
            summary,
        });
    }

    /// 确认窗口点击「返回编辑 / Back」（desktop_gui.py:3625 `dialog.destroy`）。
    pub fn cancel_pr_confirmation(&mut self) {
        self.pending_pr_confirmation = None;
    }

    /// 确认窗口点击「确认并创建 / Confirm and create」（desktop_gui.py:3627-3634）。
    ///
    /// 关闭确认窗口并向 GitHub 提交一次确认过的创建请求（`confirmed=True`）。
    pub fn confirm_pr_creation(&mut self) -> Option<Job> {
        let confirmation = self.pending_pr_confirmation.take()?;
        self.busy = true;
        self.read_only_worker = false;
        self.association_worker = false;
        self.status =
            "向 GitHub 提交一次 PR 创建请求… / Submitting one PR create request…".to_string();
        Some(Job {
            generation: self.connection_generation,
            refresh_activity: true,
            kind: JobKind::CreatePullRequest {
                base: confirmation.base,
                source: confirmation.source,
                title: confirmation.title,
                body: confirmation.body,
                reviewers: confirmation.reviewers,
            },
        })
    }

    /// `_created`（desktop_gui.py:3639-3675）。
    ///
    /// - `created=true`：若审核人请求使会话失效则先清空仓库状态（`_clear_lost_session`），
    ///   但无论是否丢失会话都**保留**成功文案和 PR 链接；
    /// - `existing`：创建前发现已有 PR，不重复创建，保留链接并标为已存在。
    pub fn created(&mut self, result: &Value) {
        if result.get("created").map(python_truthy).unwrap_or(false) {
            let pr = result
                .get("pull_request")
                .cloned()
                .unwrap_or(Value::Null);
            let reviewers = result
                .get("reviewers")
                .cloned()
                .unwrap_or_else(|| json!({}));
            let copilot = result
                .get("copilot_review")
                .cloned()
                .unwrap_or_else(|| json!({}));
            let reviewers_lost_session = reviewers.get("session_invalidated") == Some(&Value::Bool(true));
            let lost_session = reviewers_lost_session
                || copilot.get("error_code").and_then(Value::as_str) == Some("github_auth_failed");
            if lost_session {
                // desktop_gui.py:3647-3650：BE 已登出，先清空旧仓库状态再发布成功结果。
                self.clear_lost_session(&ClientError::new(
                    "github_auth_failed",
                    "GitHub authentication was rejected during the review request.",
                ));
            } else {
                self.inspection = Some(json!({"exists": true, "pull_request": pr}));
            }
            self.result_url = pr
                .get("url")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            let reviewer_status = if reviewers.get("confirmed") == Some(&Value::Bool(false)) {
                "；审核人请求未确认，请检查 PR / Reviewer request not confirmed; inspect the PR"
            } else {
                ""
            };
            let copilot_status = if copilot.get("confirmed").map(python_truthy).unwrap_or(false) {
                "；Copilot review 已请求 / Copilot review requested"
            } else if copilot.get("requested").map(python_truthy).unwrap_or(false) {
                "；Copilot review 未确认，请检查 PR / Copilot review not confirmed; inspect the PR"
            } else {
                ""
            };
            let number = pr.get("number").map(json_scalar_text).unwrap_or_default();
            self.pr_result_text = format!(
                "PR 已创建 #{number} / Pull request created{reviewer_status}{copilot_status}"
            );
            self.status = if lost_session {
                "PR 已创建；审核请求未确认，请重新连接 / PR created; review request not confirmed. Reconnect to continue"
                    .to_string()
            } else {
                "PR 已创建；审核人请求结果见返回状态 / PR created; reviewer outcome is in the result"
                    .to_string()
            };
        } else if let Some(existing) = result.get("existing").filter(|v| !v.is_null()) {
            let url = existing
                .get("url")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            let number = existing.get("number").map(json_scalar_text).unwrap_or_default();
            self.result_url = url;
            self.pr_result_text = format!(
                "创建前发现已有 PR #{number}，未重复创建 / Existing PR; no duplicate created"
            );
            self.inspection = Some(json!({"exists": true, "pull_request": existing}));
            self.status = "没有创建重复 PR / No duplicate was created".to_string();
        }
    }

    // ---- G1b：分支选择器 / Compare / Changes / Commits -----------------

    /// `_filter_branch_options`（desktop_gui.py:3884-3896）。
    pub fn filter_branch_options(&mut self) {
        let filter_values = |query: &str, branches: &[String]| -> Vec<String> {
            let term = query.trim().to_lowercase();
            branches
                .iter()
                .filter(|name| {
                    if term.is_empty() {
                        return true;
                    }
                    name.to_lowercase().contains(&term)
                        || format!("origin/{}", name).to_lowercase().contains(&term)
                })
                .map(|name| format!("origin/{name}"))
                .collect()
        };
        let base_query = if self.base_search == self.base {
            ""
        } else {
            self.base_search.as_str()
        };
        let source_query = if self.source_search == self.source {
            ""
        } else {
            self.source_search.as_str()
        };
        self.base_suggestions = filter_values(base_query, &self.remote_branches);
        self.source_suggestions = filter_values(source_query, &self.remote_branches);
        let total = self.remote_branches.len();
        self.base_search_count = format!("{}/{}", self.base_suggestions.len(), total);
        self.source_search_count = format!("{}/{}", self.source_suggestions.len(), total);
    }

    /// 设置分支输入焦点（headless 对应 `focus_get()`）。
    pub fn set_branch_focus(&mut self, field: Option<BranchField>) {
        self.focused_branch_field = field;
    }

    /// 等价 Python `selected.set(value)`：同步搜索框并触发 `_branch_input_changed`。
    pub fn set_branch_selected(&mut self, field: BranchField, value: &str) {
        match field {
            BranchField::Base => {
                self.base = value.to_string();
                self.base_search = self.base.clone();
            }
            BranchField::Source => {
                self.source = value.to_string();
                self.source_search = self.source.clone();
            }
        }
        self.branch_input_changed(field);
    }

    /// 等价 Python `entry.set(value)`：用户编辑搜索文本。
    pub fn edit_branch_search(&mut self, field: BranchField, text: &str) {
        match field {
            BranchField::Base => self.base_search = text.to_string(),
            BranchField::Source => self.source_search = text.to_string(),
        }
        self.branch_input_changed(field);
    }

    /// `_branch_input_changed`（desktop_gui.py:3793-3803）。
    pub fn branch_input_changed(&mut self, field: BranchField) {
        self.filter_branch_options();
        if self.focused_branch_field != Some(field) {
            return;
        }
        let (selected, text) = match field {
            BranchField::Base => (&self.base, &self.base_search),
            BranchField::Source => (&self.source, &self.source_search),
        };
        if text == selected {
            self.hide_branch_suggestions();
        } else {
            self.show_branch_suggestions(field);
        }
    }

    /// 当前建议列表是否可见。
    pub fn branch_suggestions_open(&self) -> bool {
        self.branch_suggestion_field.is_some()
    }

    /// `_show_branch_suggestions`（desktop_gui.py:3805-3816）。
    pub fn show_branch_suggestions(&mut self, field: BranchField) {
        let matches = match field {
            BranchField::Base => self.base_suggestions.clone(),
            BranchField::Source => self.source_suggestions.clone(),
        };
        if matches.is_empty()
            || !self.branch_choices_editable()
            || self.focused_branch_field != Some(field)
        {
            self.hide_branch_suggestions();
            return;
        }
        self.branch_suggestion_field = Some(field);
        self.branch_suggestion_values = matches;
        self.branch_suggestion_selected = None;
    }

    /// 打开下拉箭头 / Down/Up 的完整候选列表（Tk Combobox 原生下拉）。
    ///
    /// 与筛选建议一致使用 `origin/<branch>` 值；当前已选分支在列表中高亮，
    /// 点击或 Enter 仍走 [`Self::accept_branch_input`]。
    pub fn open_branch_dropdown(&mut self, field: BranchField) {
        self.focused_branch_field = Some(field);
        self.filter_branch_options();
        if !self.branch_choices_editable() {
            self.hide_branch_suggestions();
            return;
        }
        let (matches, selected_value) = match field {
            BranchField::Base => (self.base_suggestions.clone(), self.base.clone()),
            BranchField::Source => (self.source_suggestions.clone(), self.source.clone()),
        };
        if matches.is_empty() {
            self.hide_branch_suggestions();
            return;
        }
        self.branch_suggestion_selected = matches.iter().position(|value| *value == selected_value);
        self.branch_suggestion_values = matches;
        self.branch_suggestion_field = Some(field);
    }

    /// 点击下拉箭头：同字段已展开时收起，否则打开完整列表（Tk Combobox 切换）。
    pub fn toggle_branch_dropdown(&mut self, field: BranchField) {
        if self.branch_suggestion_field == Some(field) {
            self.hide_branch_suggestions();
        } else {
            self.open_branch_dropdown(field);
        }
    }

    /// 当前展开建议列表的字段（`branch_suggestion_field`）。
    pub fn branch_suggestions_field(&self) -> Option<BranchField> {
        self.branch_suggestion_field
    }

    /// 当前展开建议列表的条目（Tk Listbox `get(0, "end")`）。
    pub fn branch_suggestion_values(&self) -> &[String] {
        &self.branch_suggestion_values
    }

    /// 当前高亮条目索引（Tk Listbox `curselection()`）。
    pub fn branch_suggestion_selected_index(&self) -> Option<usize> {
        self.branch_suggestion_selected
    }

    /// 当前字段的输入框文本（Tk Combobox `get()`）。
    pub fn branch_search_text(&self, field: BranchField) -> &str {
        match field {
            BranchField::Base => &self.base_search,
            BranchField::Source => &self.source_search,
        }
    }

    /// `_hide_branch_suggestions`（desktop_gui.py:3818-3820）。
    pub fn hide_branch_suggestions(&mut self) {
        self.branch_suggestion_field = None;
        self.branch_suggestion_selected = None;
    }

    /// `_move_branch_suggestion`（desktop_gui.py:3822-3832）。
    ///
    /// 返回 true 表示已消费方向键（Python 返回 `"break"`）。
    pub fn move_branch_suggestion(&mut self, field: BranchField, direction: i32) -> bool {
        if self.branch_suggestion_field != Some(field) {
            return false;
        }
        let last = match self.branch_suggestion_values.len().checked_sub(1) {
            Some(last) => last as i32,
            None => return false,
        };
        let index = match self.branch_suggestion_selected {
            Some(current) => current as i32 + direction,
            None => {
                if direction > 0 {
                    0
                } else {
                    last
                }
            }
        };
        let clamped = index.clamp(0, last) as usize;
        self.branch_suggestion_selected = Some(clamped);
        true
    }

    /// `_click_branch_suggestion`（desktop_gui.py:3834-3841）：选择并确认。
    pub fn click_branch_suggestion(&mut self, index: usize) -> Option<Job> {
        let field = self.branch_suggestion_field?;
        if self.branch_suggestion_values.is_empty() {
            return None;
        }
        let clamped = index.min(self.branch_suggestion_values.len() - 1);
        self.branch_suggestion_selected = Some(clamped);
        self.accept_branch_input(field)
    }

    /// `_accept_branch_input`（desktop_gui.py:3846-3877）。
    pub fn accept_branch_input(&mut self, field: BranchField) -> Option<Job> {
        if !self.branch_choices_editable() {
            return None;
        }
        self.filter_branch_options();
        let (text, matches, selected_value) = match field {
            BranchField::Base => (
                self.base_search.trim().to_string(),
                self.base_suggestions.clone(),
                self.base.clone(),
            ),
            BranchField::Source => (
                self.source_search.trim().to_string(),
                self.source_suggestions.clone(),
                self.source.clone(),
            ),
        };
        let mut exact = if text.starts_with("origin/") {
            text.clone()
        } else {
            format!("origin/{text}")
        };
        let highlighted = if self.branch_suggestion_field == Some(field) {
            self.branch_suggestion_selected
                .and_then(|index| self.branch_suggestion_values.get(index).cloned())
        } else {
            None
        };
        if let Some(value) = highlighted.as_ref() {
            exact = value.clone();
        }
        if text.is_empty() && highlighted.is_none() {
            exact = String::new();
        } else if !matches.contains(&exact) {
            if text.is_empty() || matches.len() != 1 {
                if !text.is_empty() && matches.is_empty() {
                    let repository = self
                        .repo_info
                        .as_ref()
                        .map(|info| info.repository.as_str())
                        .unwrap_or("");
                    self.status = format!(
                        "{repository} 未找到匹配分支，请核对仓库或点击「刷新分支」 / No match; check the repository or refresh branches"
                    );
                } else {
                    self.status =
                        "请选择匹配的远程分支 / Select a matching remote branch".to_string();
                }
                return None;
            }
            exact = matches[0].clone();
        }
        let previous = selected_value;
        let key = match field {
            BranchField::Base => "base",
            BranchField::Source => "source",
        };
        self.saved_branches_pending.remove(key);
        // Python `selected.set(exact)` 触发搜索变量同步与 `_branch_input_changed`。
        match field {
            BranchField::Base => {
                self.base = exact.clone();
                self.base_search = exact.clone();
            }
            BranchField::Source => {
                self.source = exact.clone();
                self.source_search = exact.clone();
            }
        }
        self.filter_branch_options();
        self.hide_branch_suggestions();
        if exact != previous || exact.is_empty() {
            return self.branch_selection_changed();
        }
        None
    }

    /// `_cancel_branch_input`（desktop_gui.py:3879-3882）。
    pub fn cancel_branch_input(&mut self, field: BranchField) {
        match field {
            BranchField::Base => self.base_search = self.base.clone(),
            BranchField::Source => self.source_search = self.source.clone(),
        }
        self.hide_branch_suggestions();
        self.filter_branch_options();
    }

    /// `_invalidate_selection`（desktop_gui.py:3692-3706）。
    pub fn invalidate_selection(&mut self) {
        self.cancel_pr_confirmation();
        self.comparison = None;
        self.inspection = None;
        self.file_items.clear();
        self.file_tree_nodes.clear();
        self.file_tree_roots.clear();
        self.file_tree_files.clear();
        self.file_tree_selection = None;
        self.set_patch("Compare the new branch pair to view remote patches.");
        self.clear_commit_history("分支已变更，请点击比较 / Branch changed; press Compare");
        self.summary =
            "分支选择已变更，请点击比较 / Branch selection changed; press Compare".to_string();
        self.verified_reviewers.clear();
        self.pr_result_text.clear();
        self.result_url.clear();
        // desktop_gui.py:3701-3705：_render_selected_reviewers 由 UI 每帧读取状态。
    }

    /// `_branch_selection_changed`（desktop_gui.py:3118-3125）。
    pub fn branch_selection_changed(&mut self) -> Option<Job> {
        self.invalidate_selection();
        self.repo_info.as_ref()?;
        if !self.remote_fresh || self.busy {
            self.pending_branch_save = true;
            return None;
        }
        self.save_branch_selection()
    }

    /// `_save_branch_selection`（desktop_gui.py:3127-3134）。
    pub fn save_branch_selection(&mut self) -> Option<Job> {
        self.pending_branch_save = false;
        if self.busy {
            return None;
        }
        let base = Self::selected_remote_branch(&self.base);
        let source = Self::selected_remote_branch(&self.source);
        self.busy = true;
        self.read_only_worker = false;
        self.association_worker = false;
        self.status = "记住此仓库的分支选择… / Remembering branch selection…".to_string();
        Some(Job {
            generation: self.connection_generation,
            refresh_activity: true,
            kind: JobKind::RememberBranchSelection { base, source },
        })
    }

    /// `_branch_selection_saved`（desktop_gui.py:3136-3137）。
    pub fn branch_selection_saved(&mut self) {
        self.branch_save_warning = None;
        self.status =
            "已记住此仓库的分支选择；请按比较按钮 / Branch selection saved; press Compare"
                .to_string();
    }

    /// `_branch_selection_save_failed`（desktop_gui.py:3139-3141）。
    pub fn branch_selection_save_failed(&mut self, error: &ClientError) {
        self.status = "分支选择未能保存；选择仍可用于比较 / Branch selection could not be saved; it can still be compared"
            .to_string();
        self.branch_save_warning = Some(error.message.clone());
    }

    /// 关闭分支保存失败警告（对应 Python messagebox 关闭）。
    pub fn dismiss_branch_save_warning(&mut self) {
        self.branch_save_warning = None;
    }

    /// 只有显式交换才在保存选择后自动比较；普通下拉选择仍等待手动比较。
    pub fn swap_and_compare(&mut self) -> Option<Job> {
        if !self.can_compare() {
            return None;
        }
        let title_manual = !self.title.is_empty()
            && self.auto_title.as_deref() != Some(self.title.as_str());
        let body_manual =
            !self.body.is_empty() && self.auto_body.as_deref() != Some(self.body.as_str());
        if title_manual || body_manual {
            let context = self.draft_context.take().unwrap_or_else(|| DraftContext {
                repository: self.repo_info.as_ref().expect("can_compare").repository.clone(),
                base: Some(Self::selected_remote_branch(&self.base)),
                source: Some(Self::selected_remote_branch(&self.source)),
            });
            self.swap_drafts.insert(
                context,
                (
                    std::mem::take(&mut self.title),
                    std::mem::take(&mut self.body),
                    title_manual,
                    body_manual,
                ),
            );
        }
        self.title.clear();
        self.body.clear();
        self.auto_title = None;
        self.auto_body = None;
        self.draft_context = None;
        self.saved_branches_pending.clear();
        self.hide_branch_suggestions();
        self.focused_branch_field = None;
        std::mem::swap(&mut self.base, &mut self.source);
        std::mem::swap(&mut self.base_search, &mut self.source_search);
        self.filter_branch_options();
        if self.selected_page != Page::Changes {
            self.notebook_tab_changed(Page::Changes);
            self.selected_page = Page::Changes;
        }
        if self.remote_fresh {
            self.compare_after_swap_save = true;
            self.branch_selection_changed()
        } else {
            self.pending_branch_save = true;
            self.compare()
        }
    }

    /// `compare`（desktop_gui.py:3143-3152）。
    pub fn compare(&mut self) -> Option<Job> {
        if self.repo_info.is_none() || self.busy || self.branch_input_pending() {
            return None;
        }
        let base = Self::selected_remote_branch(&self.base);
        let source = Self::selected_remote_branch(&self.source);
        if base.is_empty()
            || source.is_empty()
            || base == source
            || !self.remote_branches.contains(&base)
            || !self.remote_branches.contains(&source)
        {
            self.status =
                "请选择两个不同的远程分支 / Choose two distinct remote branches".to_string();
            return None;
        }
        self.invalidate_selection();
        self.busy = true;
        self.read_only_worker = false;
        self.association_worker = false;
        self.status = "读取远程比较… / Comparing remote branches…".to_string();
        Some(Job {
            generation: self.connection_generation,
            refresh_activity: true,
            kind: JobKind::Compare { base, source },
        })
    }

    /// 用户编辑标题后，即使改回曾生成的文本也不再视为自动内容。
    pub fn note_title_edited(&mut self) {
        self.auto_title = None;
    }

    /// 用户编辑正文后，即使改回曾生成的文本也不再视为自动内容。
    pub fn note_body_edited(&mut self) {
        self.auto_body = None;
    }

    /// `_compared`（desktop_gui.py:3154-3223）。
    pub fn compared(&mut self, result: &Value) -> Option<Job> {
        let repository = self
            .repo_info
            .as_ref()
            .map(|info| info.repository.clone())
            .unwrap_or_default();
        let result_base = result
            .get("base")
            .and_then(Value::as_str)
            .map(str::to_string);
        let result_source = result
            .get("source")
            .and_then(Value::as_str)
            .map(str::to_string);
        let context = DraftContext {
            repository,
            base: result_base,
            source: result_source,
        };
        self.verified_reviewers.clear();
        self.comparison = Some(result.clone());
        self.inspection = None;
        // desktop_gui.py:3161-3162：新比较清空候选搜索列表与候选状态。
        self.reviewer_results.clear();
        self.reviewer_result_selection = None;
        self.reviewer_selected = None;
        let online_only = result
            .get("online_only")
            .map(python_truthy)
            .unwrap_or(false);
        if let Some((title, body, title_manual, body_manual)) =
            self.swap_drafts.remove(&context)
        {
            self.title = title;
            self.body = body;
            self.auto_title = if !title_manual && !self.title.is_empty() {
                Some(self.title.clone())
            } else {
                None
            };
            self.auto_body = if !body_manual && !self.body.is_empty() {
                Some(self.body.clone())
            } else {
                None
            };
            self.draft_context = Some(context.clone());
        }
        // 按字段独立更新，避免已有标题阻止正文初始化，或旧为空草稿阻止
        // 在线比较填充。字段改为其他内容即视为手写；清空后可重新自动填写。
        if self.auto_title.as_deref() != Some(self.title.as_str()) {
            self.auto_title = None;
        }
        if self.auto_body.as_deref() != Some(self.body.as_str()) {
            self.auto_body = None;
        }
        if self.title.trim().is_empty() || self.auto_title.is_some() {
            let generated = value_text_or_empty(result.get("default_title"));
            if !generated.is_empty() {
                self.title = generated.clone();
                self.auto_title = Some(generated);
            }
        }
        if self.body.trim().is_empty() || self.auto_body.is_some() {
            let generated = value_text_or_empty(result.get("default_body"));
            if !generated.is_empty() {
                self.body = generated.clone();
                self.auto_body = Some(generated);
            }
        }
        self.draft_context = Some(context);
        self.file_items = result
            .get("files")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        self.render_file_tree();
        self.set_patch("Select a changed file to view its remote patch.");
        let mut grouped = [0usize; 3];
        for item in &self.file_items {
            let status = item.get("status").and_then(Value::as_str).unwrap_or("");
            let group = classify_compared_file(status);
            match group {
                FILE_GROUP_BASE_ONLY => grouped[0] += 1,
                FILE_GROUP_SOURCE_ONLY => grouped[1] += 1,
                _ => grouped[2] += 1,
            }
        }
        let base_sha = result
            .get("base_sha")
            .and_then(Value::as_str)
            .map(|value| value.chars().take(7).collect::<String>())
            .unwrap_or_default();
        let source_sha = result
            .get("source_sha")
            .and_then(Value::as_str)
            .map(|value| value.chars().take(7).collect::<String>())
            .unwrap_or_default();
        let status_text = python_value_text(result.get("status"), "unknown");
        let ahead_text = python_value_text(result.get("ahead_by"), "?");
        let behind_text = python_value_text(result.get("behind_by"), "?");
        let complete_text = python_value_text(result.get("complete"), "None");
        self.summary = format!(
            "{status_text} · +{ahead_text} / -{behind_text} commits · {} files · complete={complete_text}\n仅 Base {} · 仅 Source {} · 双方修改 {} · {base_sha}...{source_sha}",
            self.file_items.len(),
            grouped[0],
            grouped[1],
            grouped[2]
        );

        self.source_commit_items = result
            .get("source_commits")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        self.commit_detail_cache.clear();
        self.pending_commit_sha = None;
        self.commit_rows.clear();
        self.commit_groups.clear();
        self.commit_selection = None;
        let groups = [
            (
                "base_only",
                "仅 Base 有 / only in Base",
                "base_only_commits",
                "base_only_commits_truncated",
            ),
            (
                "source_only",
                "仅 Source 有 / only in Source",
                "source_only_commits",
                "source_only_commits_truncated",
            ),
            (
                "history",
                "Source 历史 / Source history",
                "source_commits",
                "source_commits_truncated",
            ),
        ];
        for (key, title, items_key, truncated_key) in groups {
            let items = if key == "history" {
                self.source_commit_items.clone()
            } else {
                result
                    .get(items_key)
                    .and_then(Value::as_array)
                    .cloned()
                    .unwrap_or_default()
            };
            let group_id = format!("commits:{key}");
            let group_truncated = result
                .get(truncated_key)
                .map(python_truthy)
                .unwrap_or(false);
            let mut rows = Vec::with_capacity(items.len());
            for (index, item) in items.iter().enumerate() {
                let sha = item
                    .get("sha")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                let row_id = format!("{group_id}:{index}");
                self.commit_rows.insert(row_id.clone(), sha.clone());
                rows.push(CommitRow {
                    id: row_id,
                    short_sha: sha.chars().take(8).collect(),
                    sha,
                    authored_at: value_text_or_empty(item.get("authored_at")),
                    author: value_text_or_empty(item.get("author")),
                    subject: value_text_or_empty(item.get("subject")),
                });
            }
            self.commit_groups.push(CommitGroup {
                key: key.to_string(),
                id: group_id,
                title: title.to_string(),
                text: format!("{title} ({})", rows.len()),
                truncated: group_truncated,
                rows,
            });
        }
        let base_only = result
            .get("base_only_commits")
            .and_then(Value::as_array)
            .map(Vec::len)
            .unwrap_or(0);
        let source_only = result
            .get("source_only_commits")
            .and_then(Value::as_array)
            .map(Vec::len)
            .unwrap_or(0);
        let truncated = if result
            .get("source_commits_truncated")
            .map(python_truthy)
            .unwrap_or(false)
        {
            "（最多 100 条） / (maximum 100)"
        } else {
            ""
        };
        self.commit_summary = format!(
            "仅 Base 有 {base_only} 条 · 仅 Source 有 {source_only} 条 · Source 历史 {} 条 {truncated}",
            self.source_commit_items.len()
        );
        self.commit_view =
            "选择提交查看完整说明 / Select a commit to view its message".to_string();
        self.pr_result_text.clear();
        self.result_url.clear();
        if online_only {
            self.clear_commit_history(
                "在线比较仅显示远端差异；完整历史需要 Fetch / Fetch for local commit history",
            );
        }
        let complete = result
            .get("complete")
            .map(python_truthy)
            .unwrap_or(false);
        if complete {
            self.status = "远程比较完成 / Remote comparison complete".to_string();
        } else {
            self.status =
                "远程比较不完整，PR 操作不可用 / Incomplete comparison; PR actions are disabled"
                    .to_string();
        }
        if complete {
            self.pr_result_text =
                "检查匹配的开放 PR… / Checking for a matching open PR…".to_string();
            return self.inspect();
        }
        None
    }

    /// `_render_file_tree`（desktop_gui.py:3313-3374）。
    pub fn render_file_tree(&mut self) {
        let mut grouped: HashMap<&'static str, Vec<usize>> = HashMap::new();
        for group in FILE_GROUP_ORDER {
            grouped.insert(group, Vec::new());
        }
        for (index, item) in self.file_items.iter().enumerate() {
            let status = item.get("status").and_then(Value::as_str).unwrap_or("");
            grouped
                .entry(classify_compared_file(status))
                .or_default()
                .push(index);
        }
        let titles = [
            (FILE_GROUP_BASE_ONLY, "仅 Base 有 / only in Base"),
            (FILE_GROUP_SOURCE_ONLY, "仅 Source 有 / only in Source"),
            (FILE_GROUP_BOTH, "双方修改 / changed in both"),
        ];
        let mut nodes: Vec<FileTreeNode> = Vec::new();
        let mut lookup: HashMap<String, usize> = HashMap::new();
        let mut roots: Vec<String> = Vec::new();
        let mut file_tree_files: HashMap<String, usize> = HashMap::new();

        for (group, title) in titles {
            let indices = grouped.get(group).cloned().unwrap_or_default();
            let group_iid = format!("group:{group}");
            let group_node = FileTreeNode {
                id: group_iid.clone(),
                parent: None,
                text: format!("{title} ({})", indices.len()),
                count: indices.len().to_string(),
                additions: String::new(),
                deletions: String::new(),
                open: true,
                file_index: None,
                children: Vec::new(),
            };
            tree_insert(&mut nodes, &mut lookup, &mut roots, None, group_node);
            let mut group_total = DirTotals::new();
            let mut directories: HashMap<Vec<String>, String> = HashMap::new();
            let mut totals: HashMap<String, DirTotals> = HashMap::new();
            for index in indices.iter().copied() {
                let item = self.file_items[index].clone();
                let filename = item
                    .get("filename")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                let additions_value = item.get("additions").cloned().unwrap_or(Value::Null);
                let deletions_value = item.get("deletions").cloned().unwrap_or(Value::Null);
                let add_value = json_nonneg_int(&additions_value);
                let delete_value = json_nonneg_int(&deletions_value);
                let parts: Vec<&str> = filename.split('/').collect();
                let mut parent = group_iid.clone();
                for depth in 1..parts.len() {
                    let path: Vec<String> = parts[..depth]
                        .iter()
                        .map(|part| (*part).to_string())
                        .collect();
                    if !directories.contains_key(&path) {
                        let iid = format!("{group}:dir:{}", directories.len());
                        directories.insert(path.clone(), iid.clone());
                        totals.insert(iid.clone(), DirTotals::new());
                        let part = parts[depth - 1];
                        let text = if part.is_empty() {
                            "(empty)/".to_string()
                        } else {
                            format!("{part}/")
                        };
                        tree_insert(
                            &mut nodes,
                            &mut lookup,
                            &mut roots,
                            Some(&parent),
                            FileTreeNode {
                                id: iid.clone(),
                                parent: None,
                                text,
                                count: String::new(),
                                additions: String::new(),
                                deletions: String::new(),
                                open: true,
                                file_index: None,
                                children: Vec::new(),
                            },
                        );
                    }
                    parent = directories[&path].clone();
                    if let Some(total) = totals.get_mut(&parent) {
                        total.count += 1;
                        match add_value {
                            Some(value) => total.add += value,
                            None => total.add_known = false,
                        }
                        match delete_value {
                            Some(value) => total.delete += value,
                            None => total.delete_known = false,
                        }
                    }
                }
                // DIFF-02: count each file once in its group, including root-level files.
                match add_value {
                    Some(value) => group_total.add += value,
                    None => group_total.add_known = false,
                }
                match delete_value {
                    Some(value) => group_total.delete += value,
                    None => group_total.delete_known = false,
                }
                let file_iid = format!("{group}:file:{index}");
                file_tree_files.insert(file_iid.clone(), index);
                let last = parts.last().copied().unwrap_or("");
                let text = if !last.is_empty() {
                    last.to_string()
                } else if !filename.is_empty() {
                    filename.clone()
                } else {
                    "(empty)".to_string()
                };
                let add_display = add_value
                    .map(|value| value.to_string())
                    .unwrap_or_else(|| "?".to_string());
                let delete_display = delete_value
                    .map(|value| value.to_string())
                    .unwrap_or_else(|| "?".to_string());
                tree_insert(
                    &mut nodes,
                    &mut lookup,
                    &mut roots,
                    Some(&parent),
                    FileTreeNode {
                        id: file_iid,
                        parent: None,
                        text,
                        count: String::new(),
                        additions: add_display,
                        deletions: delete_display,
                        open: false,
                        file_index: Some(index),
                        children: Vec::new(),
                    },
                );
            }
            for (iid, total) in totals.iter() {
                if let Some(&node_index) = lookup.get(iid) {
                    let node = &mut nodes[node_index];
                    node.count = total.count.to_string();
                    node.additions = if total.add_known {
                        total.add.to_string()
                    } else {
                        "?".to_string()
                    };
                    node.deletions = if total.delete_known {
                        total.delete.to_string()
                    } else {
                        "?".to_string()
                    };
                }
            }
            if let Some(&node_index) = lookup.get(&group_iid) {
                let node = &mut nodes[node_index];
                node.count = indices.len().to_string();
                node.additions = if group_total.add_known {
                    group_total.add.to_string()
                } else {
                    "?".to_string()
                };
                node.deletions = if group_total.delete_known {
                    group_total.delete.to_string()
                } else {
                    "?".to_string()
                };
            }
            let texts: HashMap<String, String> = nodes
                .iter()
                .map(|node| (node.id.clone(), node.text.clone()))
                .collect();
            let dir_ids: HashSet<String> = totals.keys().cloned().collect();
            let mut parents: Vec<String> = vec![group_iid];
            for directory in directories.values() {
                parents.push(directory.clone());
            }
            for parent_id in parents {
                let Some(&parent_index) = lookup.get(&parent_id) else {
                    continue;
                };
                let mut children = nodes[parent_index].children.clone();
                children.sort_by(|left, right| {
                    let left_dir = if dir_ids.contains(left) { 0 } else { 1 };
                    let right_dir = if dir_ids.contains(right) { 0 } else { 1 };
                    let left_text = texts.get(left).cloned().unwrap_or_default();
                    let right_text = texts.get(right).cloned().unwrap_or_default();
                    (
                        left_dir,
                        left_text.to_lowercase(),
                        left_text,
                    )
                        .cmp(&(
                            right_dir,
                            right_text.to_lowercase(),
                            right_text,
                        ))
                });
                nodes[parent_index].children = children;
            }
        }
        self.file_tree_nodes = nodes;
        self.file_tree_roots = roots;
        self.file_tree_files = file_tree_files;
        self.file_tree_selection = None;
    }

    /// 取得文件树某父节点的子节点（按显示顺序）。
    pub fn file_tree_children(&self, parent: Option<&str>) -> Vec<&FileTreeNode> {
        let ids: Vec<&str> = match parent {
            Some(parent_id) => self
                .file_tree_nodes
                .iter()
                .find(|node| node.id == parent_id)
                .map(|node| node.children.iter().map(String::as_str).collect())
                .unwrap_or_default(),
            None => self.file_tree_roots.iter().map(String::as_str).collect(),
        };
        ids.into_iter()
            .filter_map(|id| self.file_tree_nodes.iter().find(|node| node.id == id))
            .collect()
    }

    /// 折叠/展开分组或目录（UI 交互）。
    pub fn toggle_file_tree_node(&mut self, node_id: &str) {
        if let Some(node) = self
            .file_tree_nodes
            .iter_mut()
            .find(|node| node.id == node_id)
        {
            node.open = !node.open;
        }
    }

    /// 仅更新 Changes 树选择（对应 Treeview selection_set）。
    pub fn select_file_tree(&mut self, node_id: &str) {
        self.file_tree_selection = Some(node_id.to_string());
    }

    /// 选择并显示 patch（UI 点击用）。
    pub fn open_file_tree_node(&mut self, node_id: &str) {
        self.select_file_tree(node_id);
        self.show_file();
    }

    /// `show_file`（desktop_gui.py:3376-3390）。
    pub fn show_file(&mut self) {
        let Some(selection) = self.file_tree_selection.clone() else {
            return;
        };
        let Some(&index) = self.file_tree_files.get(&selection) else {
            self.set_patch("请选择文件查看差异 / Select a file to view its patch.");
            return;
        };
        let Some(item) = self.file_items.get(index) else {
            self.set_patch("请选择文件查看差异 / Select a file to view its patch.");
            return;
        };
        let patch_status = item
            .get("patch_status")
            .and_then(Value::as_str)
            .unwrap_or("unavailable");
        let patch = item
            .get("patch")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let forward_text = if patch_status != "available"
            || item.get("patch").and_then(Value::as_str).is_none()
        {
            if patch_status == "oversized" {
                "Patch is oversized.".to_string()
            } else {
                "GitHub did not provide a complete patch.".to_string()
            }
        } else {
            patch
        };
        self.patch_text = forward_text;
    }

    pub fn set_patch(&mut self, text: &str) {
        self.patch_text = text.to_string();
    }

    /// `_clear_commit_history`（desktop_gui.py:3225-3232）。
    pub fn clear_commit_history(&mut self, summary: &str) {
        self.source_commit_items.clear();
        self.commit_rows.clear();
        self.commit_detail_cache.clear();
        self.pending_commit_sha = None;
        self.commit_groups.clear();
        self.commit_selection = None;
        self.commit_summary = summary.to_string();
        self.commit_view.clear();
    }

    /// `_selected_commit_sha`（desktop_gui.py:3234-3238）。
    pub fn selected_commit_sha(&self) -> String {
        let Some(selection) = self.commit_selection.as_ref() else {
            return String::new();
        };
        self.commit_rows.get(selection).cloned().unwrap_or_default()
    }

    /// 仅更新 Commits 列表选择（对应 Treeview selection_set）。
    pub fn select_commit_row(&mut self, row_id: &str) {
        self.commit_selection = Some(row_id.to_string());
    }

    /// 选择并触发读取详情（UI 点击用）。
    pub fn select_commit(&mut self, row_id: &str) -> Option<Job> {
        self.select_commit_row(row_id);
        self.commit_selected()
    }

    /// `_commit_selected`（desktop_gui.py:3240-3251）。
    pub fn commit_selected(&mut self) -> Option<Job> {
        let sha = self.selected_commit_sha();
        if sha.is_empty() {
            return None;
        }
        self.pending_commit_sha = None;
        if let Some(message) = self.commit_detail_cache.get(&sha).cloned() {
            self.commit_view = message;
            return None;
        }
        if self.busy {
            self.pending_commit_sha = Some(sha);
            self.commit_view = "等待当前操作完成… / Waiting for the current operation…".to_string();
            return None;
        }
        self.load_commit_detail(&sha)
    }

    /// `_load_commit_detail`（desktop_gui.py:3253-3263）。
    pub fn load_commit_detail(&mut self, sha: &str) -> Option<Job> {
        if sha != self.selected_commit_sha() {
            return None;
        }
        let has_comparison = self
            .comparison
            .as_ref()
            .map(python_truthy)
            .unwrap_or(false);
        if !has_comparison {
            return None;
        }
        if let Some(message) = self.commit_detail_cache.get(sha).cloned() {
            self.commit_view = message;
            return None;
        }
        self.commit_view = "读取提交说明… / Loading commit message…".to_string();
        if self.busy {
            return None;
        }
        self.busy = true;
        self.read_only_worker = false;
        self.association_worker = false;
        self.status = "读取提交详情… / Loading commit details…".to_string();
        Some(Job {
            generation: self.connection_generation,
            refresh_activity: true,
            kind: JobKind::SourceCommitDetail {
                sha: sha.to_string(),
            },
        })
    }

    /// `_commit_detail_loaded`（desktop_gui.py:3265-3271）。
    pub fn commit_detail_loaded(&mut self, sha: &str, result: &Value) {
        let mut message = result
            .get("message")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        if message.is_empty() {
            message = "（无提交说明 / No commit message）".to_string();
        }
        if result
            .get("truncated")
            .map(python_truthy)
            .unwrap_or(false)
        {
            message.push_str("\n\n[提交说明超过长度限制，已截断 / Commit message truncated]");
        }
        self.commit_detail_cache
            .insert(sha.to_string(), message.clone());
        if sha == self.selected_commit_sha() {
            self.commit_view = message;
        }
    }

    /// `_commit_detail_failed`（desktop_gui.py:3273-3276）。
    pub fn commit_detail_failed(&mut self, sha: &str, error: &ClientError) {
        self.status = error.message.clone();
        if sha == self.selected_commit_sha() {
            self.commit_view = "读取提交说明失败 / Could not load commit message".to_string();
        }
    }

    /// `refresh_origin_branches`（desktop_gui.py:1012-1015）。
    pub fn refresh_origin_branches(&mut self) -> Option<Job> {
        if self.repo_info.is_none() || self.busy {
            return None;
        }
        self.busy = true;
        self.read_only_worker = true;
        self.association_worker = false;
        self.status = "读取远程分支名… / Listing origin branches…".to_string();
        Some(Job {
            generation: self.connection_generation,
            refresh_activity: true,
            kind: JobKind::ListOriginBranches,
        })
    }

    /// `_origin_branches_loaded`（desktop_gui.py:1017-1038）。
    pub fn origin_branches_loaded(&mut self, result: &Value) {
        let names: Vec<String> = result
            .get("origin_branches")
            .and_then(Value::as_array)
            .map(|items| {
                items
                    .iter()
                    .filter_map(Value::as_str)
                    .map(str::to_string)
                    .collect()
            })
            .unwrap_or_default();
        self.remote_branches = names.clone();
        let branches_fresh = result
            .get("branches_fresh")
            .map(python_truthy)
            .unwrap_or(false);
        if self.remote_fresh && !branches_fresh {
            self.remote_fresh = false;
            self.tags_fresh = false;
            self.invalidate_selection();
        }
        for field in [BranchField::Base, BranchField::Source] {
            let key = match field {
                BranchField::Base => "base",
                BranchField::Source => "source",
            };
            let (selected, search) = match field {
                BranchField::Base => (&mut self.base, &mut self.base_search),
                BranchField::Source => (&mut self.source, &mut self.source_search),
            };
            let typed = search.clone();
            let selected_name = Self::selected_remote_branch(selected);
            if !selected_name.is_empty() && !names.contains(&selected_name) {
                *selected = String::new();
                *search = typed;
            }
            let saved = self.saved_branches_pending.get(key).cloned();
            if let Some(saved) = saved {
                if names.contains(&saved) && search.is_empty() {
                    *selected = format!("origin/{saved}");
                    *search = selected.clone();
                    self.saved_branches_pending.remove(key);
                }
            }
        }
        self.filter_branch_options();
        for field in [BranchField::Base, BranchField::Source] {
            if self.focused_branch_field == Some(field) {
                self.branch_input_changed(field);
            }
        }
        self.status = format!("远程分支已更新 / Origin branches: {}", names.len());
    }

    /// `_can_start_create`（desktop_gui.py:3951-3955；PR 创建本身留待后续切片）。
    pub fn can_start_create(&self) -> bool {
        let Some(comparison) = self.comparison.as_ref().and_then(Value::as_object) else {
            return false;
        };
        let ahead_ok = comparison
            .get("ahead_by")
            .and_then(Value::as_i64)
            .map(|value| value > 0)
            .unwrap_or(false);
        let inspection_ok = self
            .inspection
            .as_ref()
            .map(python_truthy)
            .unwrap_or(false);
        let exists = self
            .inspection
            .as_ref()
            .and_then(|value| value.get("exists"))
            .map(python_truthy)
            .unwrap_or(false);
        self.can_inspect()
            && ahead_ok
            && inspection_ok
            && !exists
            && !self.title.trim().is_empty()
    }

    /// `_can_create`（desktop_gui.py:3957-3959）。
    pub fn can_create(&self) -> bool {
        self.can_start_create()
            && self
                .selected_reviewers
                .iter()
                .all(|login| self.verified_reviewers.contains(login))
    }

    /// `_create_disabled_reason`（desktop_gui.py:3961-3986）。
    pub fn create_disabled_reason(&self) -> String {
        if self.busy {
            return "正在执行其他操作，请稍候 / Another operation is in progress; wait for it to finish."
                .to_string();
        }
        if self.repo_info.is_none() {
            return "请先连接仓库 / Connect a repository first.".to_string();
        }
        if self.branch_input_pending() {
            return "请先确认分支，或按 Esc 取消筛选 / Select a branch or press Esc to cancel filtering."
                .to_string();
        }
        let Some(comparison) = self.comparison.as_ref() else {
            return "请先比较 Base 和 Source / Compare Base and Source first.".to_string();
        };
        let complete = comparison
            .get("complete")
            .map(python_truthy)
            .unwrap_or(false);
        if !complete {
            return "比较结果不完整，暂不能创建 PR / Comparison is incomplete; PR creation is disabled."
                .to_string();
        }
        if !self.can_inspect() {
            return "请重新比较当前分支 / Compare the selected branches again.".to_string();
        }
        let ahead_ok = comparison
            .get("ahead_by")
            .and_then(Value::as_i64)
            .map(|value| value > 0)
            .unwrap_or(false);
        if !ahead_ok {
            return "Source 没有领先提交 / Source has no commits ahead of Base.".to_string();
        }
        let Some(inspection) = self.inspection.as_ref() else {
            return "请先检查是否已有开放 PR / Inspect for an existing open PR first."
                .to_string();
        };
        if inspection.get("exists").map(python_truthy).unwrap_or(false) {
            return "已有匹配的开放 PR，不能重复创建 / A matching open PR already exists."
                .to_string();
        }
        if self.title.trim().is_empty() {
            return "请填写 PR 标题 / Enter a PR title.".to_string();
        }
        if self
            .selected_reviewers
            .iter()
            .any(|login| !self.verified_reviewers.contains(login))
        {
            return "点击创建按钮后会自动验证审核人 / Click Create to verify selected reviewers, then review the confirmation."
                .to_string();
        }
        "条件已满足；仍须在确认窗口检查并确认 / Ready; review and confirm before creating."
            .to_string()
    }

    // ---- 重置 / 会话清理 ------------------------------------------------

    /// `_clear_lost_session`（desktop_gui.py:4159-4168）。
    pub fn clear_lost_session(&mut self, error: &ClientError) -> bool {
        if self.repo_info.is_none()
            || !matches!(
                error.code.as_str(),
                "repository_changed" | "github_auth_failed" | "github_auth_required"
            )
        {
            return false;
        }
        self.clear_repository_state(true);
        self.origin_url.clear();
        self.status = format!("{} · 请重新连接 / Reconnect to continue", error.message);
        true
    }

    /// `_clear_repository_state`（desktop_gui.py:3708-3791）。
    pub fn clear_repository_state(&mut self, keep_path: bool) {
        self.connection_generation += 1;
        self.pending_intent = None;
        // desktop_gui.py:3710-3716：关闭仍打开的确认窗口（丢弃待确认创建）。
        self.pending_pr_confirmation = None;
        self.initial_fetch_pending = false;
        self.branch_fetch_deferred = false;
        self.pending_branch_save = false;
        self.compare_after_swap_save = false;
        self.swap_drafts.clear();
        self.saved_branches_pending.clear();
        self.connected_draft = None;
        self.pending_commit_sha = None;
        self.connection_notice.clear();
        self.local_activity_records.clear();
        if !keep_path {
            self.origin_url.clear();
        }
        self.repo_info = None;
        self.remote_fresh = false;
        self.tags_fresh = false;
        self.tag_cache_state = "missing".to_string();
        self.tag_snapshot = None;
        self.tag_freshness_notice.clear();
        self.tag_branch_search.clear();
        self.tag_suggestion_branches.clear();
        self.tag_branch_default_active = true;
        self.tag_rules = Value::Object(Map::new());
        // G3 Tags 页清理（desktop_gui.py:3728-3758、2916-2924；_invalidate_tag_associations）。
        self.tag_load_pending = false;
        self.tag_snapshot_generation += 1;
        self.tag_limited = false;
        self.tag_operation_notice.clear();
        self.tag_names.clear();
        self.tag_exact_by_sha.clear();
        self.tag_history.clear();
        self.reachable_by_tip.clear();
        self.reachable_pending.clear();
        self.reachable_inflight.clear();
        self.pending_tag_history = None;
        self.pending_tag_preview = None;
        self.tag_preview_inflight = None;
        self.tag_preview_inflight_recover = false;
        self.tag_history_inflight = None;
        self.reachable_job_inflight = None;
        self.pending_ref_refresh = false;
        self.tag_preview_checking = false;
        self.tag_preview_failed = false;
        self.tag_history_scope += 1;
        self.tag_sync_blocked = false;
        self.online_tag_available = false;
        self.tag_search.clear();
        self.tag_show_related = false;
        self.branch_tag_data.clear();
        self.tag_rows.clear();
        self.tag_result.clear();
        self.tag_candidates.clear();
        self.tag_dialog = None;
        self.pending_tag_branch = None;
        self.verifying_tag_branch = None;
        self.tag_error_dialog = None;
        self.tag_workflow_lookup_generation += 1;
        self.tag_workflow_lookup_context = None;
        self.tag_workflow_lookup_state = "idle".to_string();
        self.tag_workflow_lookup_pending = false;
        self.tag_workflow_after_load = false;
        self.tag_workflow_link_run_id = None;
        self.tag_workflow_link_run_number = None;
        self.tag_workflow_message.clear();
        self.tag_workflow_link_label.clear();
        self.workflow_name.clear();
        // desktop_gui.py `_clear_repository_state` 内调用 `_reset_workflow_view()`。
        self.reset_workflow_view(false);
        self.workflow_jobs_inflight = None;
        self.workflow_approvals_inflight = None;
        self.spawned_jobs.clear();
        self.workflow_files.clear();
        self.comparison = None;
        self.inspection = None;
        self.file_items.clear();
        self.file_tree_nodes.clear();
        self.file_tree_roots.clear();
        self.file_tree_files.clear();
        self.file_tree_selection = None;
        self.set_patch("Choose and connect a local repository.");
        self.summary = "选择本地仓库并连接 / Choose and connect a local repository".to_string();
        self.clear_commit_history(
            "Fetch origin and compare remote branches to view source commits.",
        );
        self.result_url.clear();
        self.pr_result_text.clear();
        self.remote_branches.clear();
        self.remote_branch_shas.clear();
        self.selected_reviewers.clear();
        self.verified_reviewers.clear();
        self.special_reviewers.clear();
        // desktop_gui.py:3764-3786：清空候选、搜索词、确认状态与错误对话框。
        self.reviewer_query.clear();
        self.reviewer_results.clear();
        self.reviewer_result_selection = None;
        self.reviewer_selected = None;
        self.pending_pr_confirmation = None;
        self.pr_create_error = None;
        self.base.clear();
        self.source.clear();
        self.base_search.clear();
        self.source_search.clear();
        self.base_search_count = "0".to_string();
        self.source_search_count = "0".to_string();
        self.base_suggestions.clear();
        self.source_suggestions.clear();
        self.hide_branch_suggestions();
        self.branch_save_warning = None;
        self.draft_context = None;
        self.title.clear();
        self.body.clear();
        self.auto_title = None;
        self.auto_body = None;
        // desktop_gui.py:3782：重置后立即按空后端记录重绘 Activity（含本地通知）。
        let empty = json!({"records": []});
        self.render_activity(&empty);
        self.account = NOT_CONNECTED.to_string();
        if !keep_path {
            self.repo_path.clear();
        }
    }

    /// 工作区扫描（`_find_workspace_repositories`，desktop_gui.py:691-701）。
    pub fn find_workspace_repositories(path: &str) -> Result<Vec<WorkspaceRepository>, ClientError> {
        find_workspace_repositories(Path::new(path))
    }

    /// `_selected_remote_branch`（desktop_gui.py:3899-3901）。
    pub fn selected_remote_branch(value: &str) -> String {
        value
            .strip_prefix("origin/")
            .map(str::to_string)
            .unwrap_or_default()
    }

    /// `_can_inspect`（desktop_gui.py:3943-3949）。
    pub fn can_inspect(&self) -> bool {
        let Some(info) = self.repo_info.as_ref() else {
            return false;
        };
        let Some(comparison) = self.comparison.as_ref().and_then(Value::as_object) else {
            return false;
        };
        let complete = comparison
            .get("complete")
            .map(python_truthy)
            .unwrap_or(false);
        let online_only = comparison
            .get("online_only")
            .map(python_truthy)
            .unwrap_or(false);
        let repository_matches =
            comparison.get("repository").and_then(Value::as_str) == Some(info.repository.as_str());
        let base = Self::selected_remote_branch(&self.base);
        let source = Self::selected_remote_branch(&self.source);
        let base_matches = comparison.get("base").and_then(Value::as_str) == Some(base.as_str());
        let source_matches =
            comparison.get("source").and_then(Value::as_str) == Some(source.as_str());
        complete
            && (self.remote_fresh || online_only)
            && repository_matches
            && base_matches
            && source_matches
            && !self.busy
            && !self.branch_input_pending()
    }
}

/// 工作区扫描（desktop_gui.py:691-701）：
/// 仅扫描根目录和直接子目录（非符号链接）中含 `.git` 的路径；
/// 子目录按名称 casefold 排序；根目录优先级最高。
pub fn find_workspace_repositories(path: &Path) -> Result<Vec<WorkspaceRepository>, ClientError> {
    if !path.is_dir() {
        return Err(ClientError::new(
            "workspace_unavailable",
            "工作文件夹不可用 / Workspace folder is unavailable.",
        ));
    }
    let entries = std::fs::read_dir(path).map_err(|_| {
        ClientError::new(
            "workspace_unavailable",
            "无法读取工作文件夹 / Cannot read workspace folder.",
        )
    })?;
    let mut children: Vec<(String, std::path::PathBuf)> = Vec::new();
    for entry in entries {
        let entry = entry.map_err(|_| {
            ClientError::new(
                "workspace_unavailable",
                "无法读取工作文件夹 / Cannot read workspace folder.",
            )
        })?;
        let file_type = entry.file_type().map_err(|_| {
            ClientError::new(
                "workspace_unavailable",
                "无法读取工作文件夹 / Cannot read workspace folder.",
            )
        })?;
        if file_type.is_symlink() || !file_type.is_dir() {
            continue;
        }
        let name = entry.file_name().to_string_lossy().into_owned();
        children.push((name, entry.path()));
    }
    children.sort_by_key(|a| a.0.to_lowercase());

    let mut candidates: Vec<WorkspaceRepository> = Vec::new();
    let root_name = path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    candidates.push(WorkspaceRepository {
        path: path.to_string_lossy().into_owned(),
        name: root_name,
    });
    for (name, child_path) in children {
        candidates.push(WorkspaceRepository {
            path: child_path.to_string_lossy().into_owned(),
            name,
        });
    }
    Ok(candidates
        .into_iter()
        .filter(|candidate| Path::new(&candidate.path).join(".git").exists())
        .collect())
}

/// `_render_activity` 的记录解析（desktop_gui.py:3296-3301）。
fn activity_record_from_value(value: &Value) -> Option<ActivityRecord> {
    let map = value.as_object()?;
    Some(ActivityRecord {
        time: map
            .get("time")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string(),
        stage: map
            .get("stage")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string(),
        outcome: map
            .get("outcome")
            .and_then(Value::as_str)
            .unwrap_or("unknown")
            .to_string(),
        detail: map
            .get("detail")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string(),
    })
}

/// `restore_last_repository_path` 的 loaded 解析（desktop_gui.py:762-766）。
fn restore_path_from_settings(value: &Value) -> Option<String> {
    let draft = value.get("draft")?;
    let map = draft.as_object()?;
    let path = map.get("local_repository_path")?.as_str()?;
    if path.is_empty() {
        None
    } else {
        Some(path.to_string())
    }
}

/// `_valid_tag_view`（desktop_gui.py:1232-1237）。
pub(crate) fn is_valid_tag_view(value: &Value) -> bool {
    let Some(map) = value.as_object() else {
        return false;
    };
    for group in ["branches", "tags"] {
        let Some(items) = map.get(group).and_then(Value::as_array) else {
            return false;
        };
        for item in items {
            let Some(item_map) = item.as_object() else {
                return false;
            };
            if item_map.get("name").and_then(Value::as_str).is_none() {
                return false;
            }
            match item_map.get("sha") {
                None | Some(Value::Null) | Some(Value::String(_)) => {}
                _ => return false,
            }
        }
    }
    true
}

/// Python `result.get("snapshot")` 语义：缺失与 null 都视为 `None`。
fn snapshot_of(value: &Value) -> Option<&Value> {
    value.get("snapshot").filter(|snapshot| !snapshot.is_null())
}

/// Python 真值语义（JSON 值）。
pub(crate) fn python_truthy(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(flag) => *flag,
        Value::Number(number) => number.as_f64().map(|n| n != 0.0).unwrap_or(false),
        Value::String(text) => !text.is_empty(),
        Value::Array(items) => !items.is_empty(),
        Value::Object(map) => !map.is_empty(),
    }
}

/// Python `str(value)` 默认值语义：缺失取 `default`，`None` 显示 `"None"`。
fn python_value_text(value: Option<&Value>, default: &str) -> String {
    match value {
        None => default.to_string(),
        Some(value) => json_scalar_text(value),
    }
}

/// Python `result.get(key, "")` 近似（字符串字段）。
fn value_text_or_empty(value: Option<&Value>) -> String {
    match value {
        None | Some(Value::Null) => String::new(),
        Some(Value::String(text)) => text.clone(),
        Some(other) => json_scalar_text(other),
    }
}

/// Python `type(value) is int and value >= 0`（desktop_gui.py:3350）。
fn json_nonneg_int(value: &Value) -> Option<i64> {
    match value {
        Value::Number(number) => number
            .as_i64()
            .filter(|v| *v >= 0)
            .or_else(|| number.as_u64().and_then(|v| i64::try_from(v).ok())),
        _ => None,
    }
}

/// 向树中插入节点并维护 parent / children / roots（对齐 `Treeview.insert`）。
fn tree_insert(
    nodes: &mut Vec<FileTreeNode>,
    lookup: &mut HashMap<String, usize>,
    roots: &mut Vec<String>,
    parent: Option<&str>,
    mut node: FileTreeNode,
) {
    node.parent = parent.map(str::to_string);
    let id = node.id.clone();
    let index = nodes.len();
    match parent {
        Some(parent_id) => {
            if let Some(&parent_index) = lookup.get(parent_id) {
                nodes[parent_index].children.push(id.clone());
            }
        }
        None => roots.push(id.clone()),
    }
    nodes.push(node);
    lookup.insert(id, index);
}

/// Python `str(value)` 对 JSON 标量的近似（用于 PR 编号展示）。
fn json_scalar_text(value: &Value) -> String {
    match value {
        Value::Null => "None".to_string(),
        Value::String(text) => text.clone(),
        Value::Bool(true) => "True".to_string(),
        Value::Bool(false) => "False".to_string(),
        other => other.to_string(),
    }
}

/// 本地时间 `%H:%M:%S`（desktop_gui.py:981）；非 Unix 平台退化为 UTC。
fn local_time_hms() -> String {
    let seconds = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_secs())
        .unwrap_or(0);
    #[cfg(unix)]
    {
        let epoch = seconds as libc::time_t;
        let mut tm_value: libc::tm = unsafe { std::mem::zeroed() };
        let result = unsafe { libc::localtime_r(&epoch, &mut tm_value) };
        if !result.is_null() {
            return format!(
                "{:02}:{:02}:{:02}",
                tm_value.tm_hour, tm_value.tm_min, tm_value.tm_sec
            );
        }
    }
    format_utc_hms(seconds)
}

fn format_utc_hms(seconds: u64) -> String {
    let seconds_of_day = seconds % 86_400;
    format!(
        "{:02}:{:02}:{:02}",
        seconds_of_day / 3600,
        (seconds_of_day % 3600) / 60,
        seconds_of_day % 60
    )
}
