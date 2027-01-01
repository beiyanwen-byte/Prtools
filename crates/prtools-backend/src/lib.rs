//! Prtools Rust 重写 L4：有状态桌面后端会话（prtools-backend）。
//!
//! 语义权威：`prtools/app/desktop_backend.py` 的 `DesktopBackend`（2244 行，
//! 28 个 IPC 动作的有状态编排）。本 crate 组合：
//! - [`prtools_gitops`]：无状态 git 能力（staged sync、refs、ls-remote、tag 行）；
//! - [`prtools_github`]：有界 GitHub API（13 个方法 + verify_identity/元数据/默认标题正文）；
//! - [`prtools_secure`]：平台凭据存储与偏好文件；
//! - [`prtools_proto`]：错误码契约。
//!
//! 移植范围（desktop_backend.py 全量）：
//! - 会话生命周期：describe/connect/connect_saved/save_credential/release/sign_out；
//! - checkout 复核（`_check_checkout`）、观察（`_observe`）、缓存失效族；
//! - 分支：load_branches / list_origin_branches / fetch_remote / fetch_remote_tags；
//! - Tag：list_branch_tags / reachable_tags / tag_branch_associations；
//! - Workflow：list_workflow_tag_runs / workflow_run_approvals / workflow_run_jobs；
//! - 在线 Tag：prepare_online_tag / suggest_tag_name / create_remote_tag；
//! - PR：compare / source_commit_detail / search_reviewers / inspect / create；
//! - 设置：load_settings / save_settings / remember_branch_selection /
//!   remember_local_repository_path；活动记录（activity）。
//!
//! 与 Python 版的受控差异（全部记录，方向以等价/更安全为准）：
//! 1. **并发串行化**：Python 用 `ThreadPoolExecutor` 并发跑「身份+仓库元数据」
//!    与「首页 Actions + 远端 tag 列表」；本实现串行执行（单 worker 线程模型，
//!    净效果相同，仅少一层并发）。
//! 2. **时间戳**：活动记录/Workflow 预览的 `HH:MM:SS` 用 UTC（Python 用本地
//!    时区；std 无时区数据库，与 common::diag_log 的 UTC 裁决一致）。
//! 3. **比较身份**：Python 用 `comparison is self.comparison` 对象同一性；
//!    本实现用比较代际计数（`comparison_generation`，单线程下等价）。
//! 4. **插入序缓存**：`_completed_jobs`/`_workflow_previews` 的「最旧先出」
//!    用插入序 Vec 模拟 Python dict 序（BTreeMap 键序不等价）。
//! 5. **快照 nonce**：`uuid4().hex` → `RandomState` 哈希（非加密随机；碰撞
//!    后果仅为 `snapshot_changed`，fail-safe；与 gitops nonce 同一裁决）。
//! 6. **casefold**：`str.casefold()` → `to_lowercase()`（ASCII 一致；与
//!    gitops/secure 的既有裁决一致）。
//! 7. **Windows 文件身份**：evidence 的 `(st_dev, st_ino, ctime_ns)` 在
//!    Windows 降级为 `(0, 0, …, 0)`（与 gitops checkout_identity 偏离 4 同源）。
//! 8. **`~user` 展开**：`expanduser` 仅处理 `~`（std 无 pwd 数据库）。
//! 9. **类型门槛**：Python 对 IPC 字段的 `isinstance` 边缘行为（非字符串/
//!    非整数透传后的次生错误）由 worker 的类型收敛替代（见 prtools-worker）；
//!    backend 方法签名为强类型，`type(x) is bool` 运行期检查不再需要。
//! 10. **`_response_fits` 计数**：按 Unicode 标点数（Python `len(str)`）；
//!     worker 最终编码按 UTF-8 字节（proto::encode_line 已记录），极端非
//!     ASCII 下可能更早拒绝——方向安全。
//! 11. **PR 写前复核回调**：Python `on_write_start=check_before_first_write`
//!     在首个写请求前复核比较状态；本实现在调用 `GitHubAPI::create` 前显式
//!     复核并传 `None` 回调（单线程下两点之间状态不可能变化，等价）。
//! 12. **git 版本缓存**：`_local_object_reads_safe` 的 `git version` 结果不做
//!     会话缓存（gitops 偏离 9；仅性能差异，结果确定）。
//!
//! 凭据硬规则（SAFE-03）：token 只存在于本结构的内存字段与 git/API 请求中；
//! 绝不进入返回值、活动记录、日志或错误文案。

pub mod branches;
pub mod context;
pub mod fetching;
pub mod prs;
pub mod session;
pub mod settings;
pub mod support;
pub mod tagging;
pub mod tags;
pub mod workflow;

use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use prtools_common::stage_timing::StageTimer;
use prtools_github::{ApiError, GitHubAPI};
use prtools_gitops::git::GitRunner;
use prtools_gitops::refs::{CheckoutIdentity, RefMap, HEADS, TAGS};
use prtools_proto::{BackendError, ErrorCode};
use prtools_secure::credentials::{CredentialStore, CredentialStorageError};
use serde_json::{json, Value};

pub use prtools_gitops::refs::BranchRow;
pub use prtools_gitops::tags::{TagRow, DEPLOY_WORKFLOW, PUSH_WORKFLOW, POM_TAG_BRANCHES};
pub use tags::AssocScope;

/// `COPILOT_REVIEWER_ALIAS`（desktop_backend.py:40）。
pub const COPILOT_REVIEWER_ALIAS: &str = "copilot";
/// `_HISTORY_MAX_TARGETS`（desktop_backend.py:61）。
pub const HISTORY_MAX_TARGETS: usize = 512;
/// `_HISTORY_MAX_BYTES`（desktop_backend.py:62）。
pub const HISTORY_MAX_BYTES: usize = 8 * 1024 * 1024;
/// 活动记录 detail 总字节预算（desktop_backend.py:317-320）。
pub const ACTIVITY_DETAIL_BUDGET: usize = 500_000;
/// 活动记录条数上限（desktop_backend.py:316）。
pub const ACTIVITY_MAX_RECORDS: usize = 100;

/// API 工厂注入点（默认 `GitHubAPI::new`；测试注入 FakeTransport）。
pub type ApiFactory = Arc<dyn Fn(&str) -> Result<GitHubAPI, ApiError> + Send + Sync>;

/// `_observe` 的 require 参数（desktop_backend.py:659）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Require {
    Both,
    Branches,
    Tags,
}

/// 活动记录条目（desktop_backend.py:312-318）。
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct ActivityRecord {
    pub time: String,
    pub stage: String,
    pub outcome: String,
    pub detail: String,
}

/// 分支展示缓存（`_branch_display`；desktop_backend.py:303）。
///
/// `workflow_files` 为 `None` 表示初始形态（Python 初始 dict 无该键）。
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct BranchDisplay {
    pub branches: Vec<BranchRow>,
    pub cache_state: String,
    pub workflow_files: Option<Vec<String>>,
}

/// Tag 展示缓存（`_tag_display`；desktop_backend.py:307）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TagDisplay {
    pub snapshot: Option<String>,
    pub branches: Vec<BranchRow>,
    pub tags: Vec<TagRow>,
    pub limited: bool,
}

/// 文件身份指纹（`_file_evidence`；desktop_backend.py:1204-1206）：
/// `(st_dev, st_ino, st_size, st_mtime_ns, st_ctime_ns)`。
pub type FileStat = (u64, u64, u64, u64, u64);

/// 对象目录证据条目（objects 本体无名；子项带名字）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EvidenceEntry {
    pub name: Option<String>,
    pub stat: FileStat,
}

/// 浅克隆证据（文件指纹 + 内容快照）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShallowEntry {
    pub stat: FileStat,
    pub contents: Vec<u8>,
}

/// 对象证据载荷（evidence 条目 + 浅克隆条目）。
pub type EvidencePayload = (Vec<EvidenceEntry>, Vec<ShallowEntry>);

/// `_object_evidence` 的结果（desktop_backend.py:1208-1240）：
/// Python 返回 `(None | (evidence, shallow), bool(shallow))`；
/// 这里建模为 `payload`（None = 不受支持/读取失败）+ `shallow` 标志。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ObjectEvidence {
    pub payload: Option<EvidencePayload>,
    pub shallow: bool,
}

/// `_local_context` 缓存（desktop_backend.py:1242-1254）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocalContext {
    pub refs: (RefMap, RefMap),
    pub evidence: Option<EvidencePayload>,
    pub shallow: bool,
}

/// Workflow 会话状态（`workflow_state`；desktop_backend.py:1600-1604）。
#[derive(Debug, Clone)]
pub struct WorkflowState {
    pub workflow_name: String,
    pub tags: BTreeMap<String, String>,
    pub next_page: Option<i64>,
    pub pending: VecDeque<Value>,
    pub seen: BTreeSet<String>,
    pub run_ids: BTreeSet<i64>,
    pub targets: BTreeSet<(i64, i64, String)>,
    pub details: BTreeMap<i64, RunDetails>,
    pub scan_limited: bool,
}

/// `workflow_state["details"]` 条目（desktop_backend.py:1663-1666）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunDetails {
    pub run_attempt: i64,
    pub sha: String,
    pub status: Option<String>,
    pub conclusion: Option<String>,
}

/// `_completed_jobs` 缓存键（desktop_backend.py:1745-1746）。
pub type CompletedJobKey = (String, String, i64, i64, String, Option<String>);

/// `_workflow_previews` 条目（desktop_backend.py:1697）。
#[derive(Debug, Clone)]
pub struct WorkflowPreview {
    pub runs: Vec<Value>,
    pub time: String,
}

/// 插入序缓存（模拟 Python dict 的「最旧先出」；desktop_backend.py:1758-1759,
/// 1698-1699）。容量溢出时弹出最旧条目。
#[derive(Debug, Clone)]
struct InsertionCache<K, V> {
    entries: Vec<(K, V)>,
    max_len: usize,
}

impl<K: PartialEq, V> InsertionCache<K, V> {
    fn new(max_len: usize) -> Self {
        Self {
            entries: Vec::new(),
            max_len,
        }
    }

    fn get(&self, key: &K) -> Option<&V> {
        self.entries.iter().find(|(k, _)| k == key).map(|(_, v)| v)
    }

    /// `cache[key] = value`（已存在则原位更新，保持插入序）。
    fn put(&mut self, key: K, value: V) {
        if let Some(slot) = self.entries.iter_mut().find(|(k, _)| *k == key) {
            slot.1 = value;
        } else {
            self.entries.push((key, value));
        }
        while self.entries.len() > self.max_len {
            self.entries.remove(0);
        }
    }

    /// `cache.pop(key, None)`。
    fn remove(&mut self, key: &K) {
        if let Some(index) = self.entries.iter().position(|(k, _)| k == key) {
            self.entries.remove(index);
        }
    }

    fn clear(&mut self) {
        self.entries.clear();
    }

    /// 插入序的键列表（`[item for item in cache]` 的键遍历等价物）。
    fn keys(&self) -> Vec<K>
    where
        K: Clone,
    {
        self.entries.iter().map(|(key, _)| key.clone()).collect()
    }
}

/// 平台凭据存储不可用时的占位后端：所有操作返回构造时的固定错误
/// （Python 端 secret-tool 缺失时 `repository_credentials.read` 同样抛
/// `CredentialStorageError`；backend 将其映射为 `credential_store_unavailable`）。
struct UnavailableCredentialStore {
    message: String,
}

impl CredentialStore for UnavailableCredentialStore {
    fn read(&self, _repository: &str) -> Result<Option<String>, CredentialStorageError> {
        Err(CredentialStorageError::new(self.message.clone()))
    }
    fn save(&self, _repository: &str, _token: &str) -> Result<(), CredentialStorageError> {
        Err(CredentialStorageError::new(self.message.clone()))
    }
    fn delete(&self, _repository: &str) -> Result<(), CredentialStorageError> {
        Err(CredentialStorageError::new(self.message.clone()))
    }
}

/// 有状态后端会话（一个选中的本地 checkout + 一个账户）。
pub struct DesktopBackend {
    // ---- 会话状态（desktop_backend.py:260-286）----
    repository_path: Option<PathBuf>,
    repository: Option<String>,
    credential_url: Option<String>,
    current_branch: String,
    token: Option<String>,
    manual_token: bool,
    session_token: Option<String>,
    session_manual: bool,
    session_login: Option<String>,
    completed_jobs: InsertionCache<CompletedJobKey, Value>,
    workflow_previews: InsertionCache<(String, String), WorkflowPreview>,
    login: Option<String>,
    repository_info: Option<Value>,
    branches: Vec<BranchRow>,
    fetched: bool,
    tags_fresh: bool,
    remote_tag_names: Option<BTreeSet<String>>,
    comparison: Option<Value>,
    /// 比较代际（受控差异 3：Python 用对象同一性）。
    comparison_generation: u64,
    inspection: Option<Value>,
    reviewer_candidates: BTreeSet<String>,
    copilot_reviewer_available: bool,
    workflow_state: Option<WorkflowState>,

    // ---- 预览/快照状态（`_reset_preview`；desktop_backend.py:288-310）----
    checkout: Option<CheckoutIdentity>,
    observed: Option<(Option<RefMap>, Option<RefMap>)>,
    verified_heads: Option<RefMap>,
    online_tag_target: Option<(String, String)>,
    tag_truth: Option<BTreeMap<String, String>>,
    synced_tag_targets: Option<BTreeMap<String, String>>,
    workflow_stale: bool,
    branch_display: BranchDisplay,
    online_heads: Option<BTreeMap<String, String>>,
    tag_display: Option<TagDisplay>,
    freeze_branches: bool,
    freeze_tags: bool,
    context: Option<LocalContext>,
    snapshot: Option<String>,
    tag_scope: Option<BTreeSet<String>>,
    /// `_context_heads`（desktop_backend.py:1250）：上下文分支 name → sha。
    context_heads: BTreeMap<String, String>,
    /// 上下文分支名（casefold 排序；`related` 列表的输出序来源，受控差异 4）。
    context_names: Vec<String>,
    branch_indexes: HashMap<String, usize>,
    exact_branches: BTreeMap<String, Vec<String>>,
    history: BTreeMap<String, (String, Vec<u8>)>,
    history_bytes: usize,
    graph_verified: Option<bool>,
    graph_retryable: bool,

    // ---- 活动记录 ----
    activity_records: Vec<ActivityRecord>,

    // ---- 注入点（测试/部署）----
    credentials: Box<dyn CredentialStore>,
    api_factory: ApiFactory,
    preferences_path: PathBuf,
    git_binary: String,
}

impl DesktopBackend {
    /// 生产构造：平台凭据存储 + 真实 API + 可执行文件目录偏好 + 系统 git。
    pub fn new() -> Self {
        let credentials: Box<dyn CredentialStore> =
            match prtools_secure::credentials::default_store() {
                Ok(store) => store,
                Err(error) => Box::new(UnavailableCredentialStore {
                    message: error.message().to_string(),
                }),
            };
        Self {
            repository_path: None,
            repository: None,
            credential_url: None,
            current_branch: String::new(),
            token: None,
            manual_token: false,
            session_token: None,
            session_manual: false,
            session_login: None,
            completed_jobs: InsertionCache::new(128),
            workflow_previews: InsertionCache::new(12),
            login: None,
            repository_info: None,
            branches: Vec::new(),
            fetched: false,
            tags_fresh: false,
            remote_tag_names: None,
            comparison: None,
            comparison_generation: 0,
            inspection: None,
            reviewer_candidates: BTreeSet::new(),
            copilot_reviewer_available: false,
            workflow_state: None,
            checkout: None,
            observed: None,
            verified_heads: None,
            online_tag_target: None,
            tag_truth: None,
            synced_tag_targets: None,
            workflow_stale: false,
            branch_display: BranchDisplay {
                branches: Vec::new(),
                cache_state: "unavailable".to_string(),
                workflow_files: None,
            },
            online_heads: None,
            tag_display: None,
            freeze_branches: false,
            freeze_tags: false,
            context: None,
            snapshot: None,
            tag_scope: None,
            context_heads: BTreeMap::new(),
            context_names: Vec::new(),
            branch_indexes: HashMap::new(),
            exact_branches: BTreeMap::new(),
            history: BTreeMap::new(),
            history_bytes: 0,
            graph_verified: None,
            graph_retryable: false,
            activity_records: Vec::new(),
            credentials,
            api_factory: Arc::new(GitHubAPI::new),
            preferences_path: prtools_secure::preferences::install_path(None),
            git_binary: "git".to_string(),
        }
    }

    /// 注入凭据存储（测试）。
    pub fn with_credentials(mut self, store: Box<dyn CredentialStore>) -> Self {
        self.credentials = store;
        self
    }

    /// 注入 API 工厂（测试 FakeTransport）。
    pub fn with_api_factory(mut self, factory: ApiFactory) -> Self {
        self.api_factory = factory;
        self
    }

    /// 注入偏好文件路径（测试）。
    pub fn with_preferences_path(mut self, path: PathBuf) -> Self {
        self.preferences_path = path;
        self
    }

    /// 注入 git 可执行路径（测试桩）。
    pub fn with_git_binary(mut self, binary: impl Into<String>) -> Self {
        self.git_binary = binary.into();
        self
    }

    // ---- 内部工具 ----

    /// `GitRunner::new(path)` + 注入的 git 二进制。
    pub(crate) fn runner_for(&self, path: &Path) -> GitRunner {
        GitRunner::new(path.to_path_buf()).with_git_binary(self.git_binary.clone())
    }

    /// 当前仓库的 runner（调用前必须已 [`check_checkout`](Self::check_checkout)）。
    pub(crate) fn repo_runner(&self) -> GitRunner {
        let path = self
            .repository_path
            .clone()
            .expect("repository_path is set after check_checkout");
        self.runner_for(&path)
    }

    /// 当前手动凭据（`_fetch_output` 的 credential 参数）。
    pub(crate) fn manual_credential(&self) -> Option<prtools_gitops::git::ManualCredential<'_>> {
        if self.manual_token {
            self.token
                .as_deref()
                .map(|token| prtools_gitops::git::ManualCredential { token })
        } else {
            None
        }
    }

    /// `_api`（desktop_backend.py:537-542）。
    pub(crate) fn api(&mut self) -> Result<GitHubAPI, BackendError> {
        if self.token.is_none() || self.login.is_none() || self.repository.is_none() {
            return Err(BackendError::with_message(
                ErrorCode::GithubAuthRequired,
                "Connect a local GitHub repository before online actions.",
            ));
        }
        self.check_checkout()?;
        let token = self.token.clone().expect("checked above");
        (self.api_factory)(&token).map_err(|error| self.raise_api_error(error))
    }

    /// `_raise_api_error`（desktop_backend.py:543-546）。
    pub(crate) fn raise_api_error(&mut self, error: ApiError) -> BackendError {
        if error.code == ErrorCode::GithubAuthFailed {
            self.sign_out();
        }
        BackendError::with_dynamic(error.code, error.message.to_string())
    }

    /// `_record`（desktop_backend.py:312-320）。
    pub(crate) fn record(&mut self, stage: &str, outcome: &str, detail: &str) {
        let safe_detail = prtools_common::redact(detail, ACTIVITY_DETAIL_BUDGET);
        self.activity_records.push(ActivityRecord {
            time: support::clock_hms(),
            stage: stage.to_string(),
            outcome: outcome.to_string(),
            detail: safe_detail,
        });
        if self.activity_records.len() > ACTIVITY_MAX_RECORDS {
            let excess = self.activity_records.len() - ACTIVITY_MAX_RECORDS;
            self.activity_records.drain(..excess);
        }
        while self.activity_records.len() > 1
            && self
                .activity_records
                .iter()
                .map(|record| record.detail.chars().count())
                .sum::<usize>()
                > ACTIVITY_DETAIL_BUDGET
        {
            self.activity_records.remove(0);
        }
    }

    /// `activity`（desktop_backend.py:323-324）。
    pub fn activity(&self) -> Value {
        json!({"records": self.activity_records})
    }

    /// `_clear_repository`（desktop_backend.py:326-346）：活动记录保留。
    fn clear_repository(&mut self) {
        self.repository_path = None;
        self.repository = None;
        self.credential_url = None;
        self.current_branch = String::new();
        self.token = None;
        self.manual_token = false;
        self.login = None;
        self.repository_info = None;
        self.branches = Vec::new();
        self.fetched = false;
        self.tags_fresh = false;
        self.remote_tag_names = None;
        self.comparison = None;
        self.comparison_generation += 1;
        self.inspection = None;
        self.reviewer_candidates.clear();
        self.copilot_reviewer_available = false;
        self.workflow_state = None;
        self.reset_preview();
    }

    /// `_reset_preview`（desktop_backend.py:288-310）。
    fn reset_preview(&mut self) {
        self.checkout = None;
        self.observed = None;
        self.verified_heads = None;
        self.online_tag_target = None;
        self.tag_truth = None;
        self.synced_tag_targets = None;
        self.workflow_stale = false;
        self.branch_display = BranchDisplay {
            branches: Vec::new(),
            cache_state: "unavailable".to_string(),
            workflow_files: None,
        };
        self.online_heads = None;
        self.tag_display = None;
        self.freeze_branches = false;
        self.freeze_tags = false;
        self.context = None;
        self.snapshot = None;
        self.tag_scope = None;
        self.context_heads = BTreeMap::new();
        self.context_names = Vec::new();
        self.branch_indexes = HashMap::new();
        self.exact_branches = BTreeMap::new();
        self.history = BTreeMap::new();
        self.history_bytes = 0;
        self.graph_verified = None;
        self.graph_retryable = false;
    }

    /// `release_repository`（desktop_backend.py:348-355）：保留会话凭据。
    pub fn release_repository(&mut self) {
        self.clear_repository();
    }

    /// `sign_out`（desktop_backend.py:357-364）：清空会话凭据。
    pub fn sign_out(&mut self) {
        self.completed_jobs.clear();
        self.workflow_previews.clear();
        self.clear_repository();
        self.session_token = None;
        self.session_manual = false;
        self.session_login = None;
    }

    /// `_invalidate_context`（desktop_backend.py:579-587）。
    pub(crate) fn invalidate_context(&mut self) {
        self.context = None;
        self.snapshot = None;
        self.tag_scope = None;
        self.context_heads = BTreeMap::new();
        self.context_names = Vec::new();
        self.branch_indexes = HashMap::new();
        self.exact_branches = BTreeMap::new();
        self.history = BTreeMap::new();
        self.history_bytes = 0;
        self.graph_verified = None;
        self.graph_retryable = false;
    }

    /// `_invalidate_branches`（desktop_backend.py:589-595）。
    pub(crate) fn invalidate_branches(&mut self) {
        self.online_tag_target = None;
        self.fetched = false;
        self.verified_heads = None;
        self.comparison = None;
        self.comparison_generation += 1;
        self.inspection = None;
        self.reviewer_candidates.clear();
        self.copilot_reviewer_available = false;
    }

    /// `_invalidate_workflow`（desktop_backend.py:597-598）。
    pub(crate) fn invalidate_workflow(&mut self) {
        if self.workflow_state.is_some() {
            self.workflow_stale = true;
        }
    }

    /// `_invalidate_tags`（desktop_backend.py:600-607）：已验证的在线目标保留。
    pub(crate) fn invalidate_tags(&mut self) {
        self.tags_fresh = false;
        self.remote_tag_names = None;
        self.tag_truth = None;
        self.synced_tag_targets = None;
        self.invalidate_workflow();
    }

    /// `_check_checkout`（desktop_backend.py:565-577）。
    pub(crate) fn check_checkout(&mut self) -> Result<(), BackendError> {
        let timer = StageTimer::start("repo.check_checkout");
        let result = self.check_checkout_inner();
        timer.finish_result(&result, |_| "failed", None, None);
        result
    }

    fn check_checkout_inner(&mut self) -> Result<(), BackendError> {
        if self.checkout.is_none() || self.token.is_none() || self.login.is_none() {
            return Err(BackendError::with_message(
                ErrorCode::GithubAuthRequired,
                "Connect a local GitHub repository first.",
            ));
        }
        let path = self
            .repository_path
            .clone()
            .expect("repository_path is set with checkout");
        match self.checkout_identity(&path) {
            Err(error) => {
                self.invalidate_branches();
                self.invalidate_tags();
                self.invalidate_context();
                Err(error)
            }
            Ok(current) => {
                if Some(&current) != self.checkout.as_ref() {
                    self.sign_out();
                    Err(BackendError::with_message(
                        ErrorCode::RepositoryChanged,
                        "Repository checkout or origin changed; reconnect.",
                    ))
                } else {
                    Ok(())
                }
            }
        }
    }

    /// `_checkout_identity`（desktop_backend.py:548-563；gitops 实现）。
    pub(crate) fn checkout_identity(&self, path: &Path) -> Result<CheckoutIdentity, BackendError> {
        let timer = StageTimer::start("repo.checkout_identity");
        let runner = self.runner_for(path);
        let result = prtools_gitops::refs::checkout_identity(&runner, path);
        timer.finish_result(&result, |_| "failed", None, None);
        result
    }

    /// `_observe`（desktop_backend.py:659-684）。
    pub(crate) fn observe(&mut self, require: Require) -> Result<(Option<RefMap>, Option<RefMap>), BackendError> {
        let timer = StageTimer::start("repo.observe");
        let result = self.observe_inner(require);
        timer.finish_result(&result, |_| "failed", None, None);
        result
    }

    fn observe_inner(&mut self, require: Require) -> Result<(Option<RefMap>, Option<RefMap>), BackendError> {
        self.check_checkout()?;
        let runner = self.repo_runner();
        let refs: (Option<RefMap>, Option<RefMap>) =
            match prtools_gitops::refs::refs(&runner, &[HEADS, TAGS]) {
                Ok(groups) => (Some(groups[0].clone()), Some(groups[1].clone())),
                Err(_) => {
                    // 损坏的分支 ref 不得掩盖可独立读取的 Tag namespace。
                    let heads = prtools_gitops::refs::refs(&runner, &[HEADS])
                        .ok()
                        .and_then(|mut groups| groups.pop());
                    let tags = prtools_gitops::refs::refs(&runner, &[TAGS])
                        .ok()
                        .and_then(|mut groups| groups.pop());
                    (heads, tags)
                }
            };
        let previous = self.observed.clone().unwrap_or((None, None));
        if refs != previous {
            self.invalidate_context();
        }
        if refs.0.is_none() || (previous.0.is_some() && refs.0 != previous.0) {
            self.invalidate_branches();
        }
        if refs.1.is_none() || (previous.1.is_some() && refs.1 != previous.1) {
            self.invalidate_tags();
        }
        self.observed = Some(refs.clone());
        let heads_required = matches!(require, Require::Both | Require::Branches);
        let tags_required = matches!(require, Require::Both | Require::Tags);
        if (heads_required && refs.0.is_none()) || (tags_required && refs.1.is_none()) {
            return Err(prtools_gitops::ref_error());
        }
        Ok(refs)
    }

    /// `_branch_fresh`（desktop_backend.py:686-689）。
    pub(crate) fn branch_fresh(&mut self) -> Result<bool, BackendError> {
        let timer = StageTimer::start("repo.branch_fresh");
        let result = (|| {
            if !self.fetched || self.verified_heads.is_none() {
                return Ok(false);
            }
            let observed = self.observe(Require::Branches)?;
            Ok(observed.0 == self.verified_heads && self.fetched)
        })();
        timer.finish_result(&result, |_| "failed", None, None);
        result
    }

    /// `_workflow_files`（desktop_backend.py:691-712；gitops 实现）。
    pub(crate) fn workflow_files_for(&self, heads: &BTreeMap<String, String>) -> Vec<String> {
        let timer = StageTimer::start("repo.workflow_files");
        let default_branch = self
            .repository_info
            .as_ref()
            .and_then(|info| info.get("default_branch"))
            .and_then(Value::as_str);
        let files = match &self.repository_path {
            Some(path) => {
                let runner = self.runner_for(path);
                prtools_gitops::tags::workflow_files(&runner, heads, default_branch)
            }
            None => Vec::new(),
        };
        timer.finish("ok", Some(files.len() as u64), None);
        files
    }

    /// `_require_tag_workflow`（desktop_backend.py:713-717）。
    pub(crate) fn require_tag_workflow(&self, branch: &str) -> Result<Vec<String>, BackendError> {
        let heads: BTreeMap<String, String> = self
            .branches
            .iter()
            .map(|row| (row.name.clone(), row.sha.clone()))
            .collect();
        let files = self.workflow_files_for(&heads);
        if !prtools_gitops::tags::allows_tag_creation(&files, branch) {
            return Err(BackendError::new(ErrorCode::TagWorkflowUnavailable));
        }
        Ok(files)
    }

    /// 偏好文件路径（测试注入点）。
    pub(crate) fn preferences_path(&self) -> &Path {
        &self.preferences_path
    }

    /// 凭据存储访问。
    pub(crate) fn credentials(&self) -> &dyn CredentialStore {
        &*self.credentials
    }

    /// 当前仓库名（connect 后非 None）。
    pub(crate) fn repository_name(&self) -> Option<&str> {
        self.repository.as_deref()
    }
}

impl Default for DesktopBackend {
    fn default() -> Self {
        Self::new()
    }
}

/// `_session_lost`（desktop_backend.py:63-64）。
pub(crate) fn session_lost(error: &BackendError) -> bool {
    matches!(
        error.code,
        ErrorCode::RepositoryChanged | ErrorCode::GithubAuthFailed | ErrorCode::GithubAuthRequired
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn insertion_cache_evicts_oldest_and_updates_in_place() {
        let mut cache: InsertionCache<String, u32> = InsertionCache::new(2);
        cache.put("a".into(), 1);
        cache.put("b".into(), 2);
        cache.put("a".into(), 3); // 原位更新保持插入序：[a, b]
        assert_eq!(cache.get(&"a".into()), Some(&3));
        assert_eq!(cache.get(&"b".into()), Some(&2));
        // 溢出 → 弹出最旧（a：最先插入，原位更新不刷新其位置；Python dict 语义）
        cache.put("c".into(), 4);
        assert_eq!(cache.get(&"a".into()), None);
        assert_eq!(cache.get(&"b".into()), Some(&2));
        assert_eq!(cache.get(&"c".into()), Some(&4));
        cache.remove(&"b".into());
        assert_eq!(cache.get(&"b".into()), None);
        assert_eq!(cache.entries.len(), 1);
    }

    #[test]
    fn session_lost_matches_python_codes() {
        assert!(session_lost(&BackendError::new(ErrorCode::RepositoryChanged)));
        assert!(session_lost(&BackendError::new(ErrorCode::GithubAuthFailed)));
        assert!(session_lost(&BackendError::new(ErrorCode::GithubAuthRequired)));
        assert!(!session_lost(&BackendError::new(ErrorCode::GitRefsUnavailable)));
    }

    #[test]
    fn record_redacts_tokens_and_url_credentials() {
        let mut backend = DesktopBackend::new();
        backend.record(
            "connect",
            "error",
            "Bearer abcdefgh12345678 https://alice:s3cret@example.invalid/owner/repo",
        );
        let records = backend.activity();
        let detail = records["records"][0]["detail"]
            .as_str()
            .expect("detail text");
        assert!(!detail.contains("abcdefgh"));
        assert!(!detail.contains("s3cret"));
        assert!(!detail.contains("https://alice"));
    }

    #[test]
    fn record_caps_at_100_and_bounds_detail_budget() {
        let mut backend = DesktopBackend::new();
        for index in 0..150 {
            backend.record("stage", "ok", &format!("detail-{index}"));
        }
        assert_eq!(backend.activity_records.len(), ACTIVITY_MAX_RECORDS);
        // 最新条目保留
        assert_eq!(
            backend.activity_records.last().unwrap().detail,
            "detail-149"
        );
        // detail 预算：单条超大时只保留最后一条
        let mut backend2 = DesktopBackend::new();
        backend2.record("s", "ok", &"x".repeat(400_000));
        backend2.record("s", "ok", &"y".repeat(400_000));
        assert_eq!(backend2.activity_records.len(), 1);
        assert_eq!(backend2.activity_records[0].detail.chars().next(), Some('y'));
    }
}
