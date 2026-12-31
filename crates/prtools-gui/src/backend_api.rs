//! GUI 依赖的后端动作抽象（`GuiBackend`）。
//!
//! 语义权威：`prtools/app/desktop_gui.py:771-1006`（连接/凭据流）与
//! `prtools/app/desktop_client.py:202-310`（28 个动作便捷方法）。
//!
//! - 生产实现直接包 [`DesktopBackendClient`]（`crate::ipc`，已移植的逐行 JSON IPC）；
//! - 测试实现为内存 fake，可记录调用序列并注入错误，全部离线；
//! - 返回值统一用 `serde_json::Value`，字段与 worker wire 协议一致；
//! - 凭据边界：`token` 仅作为方法参数在调用瞬间存在，不进入任何状态树、
//!   日志或偏好；`save_repository_credential` 由 worker 负责写入平台安全存储。
//!
//! 动作名 / 字段对齐 `desktop_client.py`：
//! - `connect_repository(path, token, expected_repository, auto_saved)`（:205-207）
//! - `connect_saved_repository(path, expected_repository)`（:209-210）
//! - `save_repository_credential()`（:212-213）
//! - `load_branches(cached)`（:215-217）
//! - `fetch_remote(include_tags)`（:219-220）
//! - `list_origin_branches()`（:222-223）
//! - `list_branch_tags(sync)`（:225-226）
//! - `activity()`（:259-260）、`compare(base, source)`（:262-263）
//! - `load_settings()` / `save_settings(draft)`（:271-282）
//! - `inspect(base, source)`（:290-291）
//! - `release_repository()` / `sign_out()`（:297-309，错误忽略）
//! - `close()`（:311-330）

use serde_json::{json, Value};

use crate::app_state::{
    find_workspace_repositories, ConnectOutcome, ConnectSuccess, Job, JobKind, JobOutcome, JobResult,
    PrCreateContext, RepoInfo, WorkspaceRepository,
};
use crate::ipc::{ClientError, DesktopBackendClient};
use crate::tag_state::safe_session_lost_message;

/// 创建前审核人已不可分配（desktop_gui.py:3542-3546）。
///
/// 固定 wire 码 + 安全文案；不含登录名、路径或凭据。
const REVIEWER_VALIDATION_FAILED_CODE: &str = "reviewer_validation_failed";
const REVIEWER_VALIDATION_FAILED_MESSAGE: &str =
    "A selected reviewer is no longer assignable; remove it or choose a current candidate.";

/// GUI 依赖的后端动作集（覆盖 G1a 外壳/连接/凭据/Activity/设置切片）。
///
/// 所有错误沿用 [`ClientError`]：固定 wire 错误码 + 安全文案（不含凭据/路径）。
pub trait GuiBackend: Send + Sync {
    fn describe_repository(&self, path: &str) -> Result<Value, ClientError>;
    fn connect_repository(
        &self,
        path: &str,
        token: Option<&str>,
        expected_repository: Option<&str>,
        auto_saved: bool,
    ) -> Result<Value, ClientError>;
    fn connect_saved_repository(
        &self,
        path: &str,
        expected_repository: Option<&str>,
    ) -> Result<Value, ClientError>;
    fn save_repository_credential(&self) -> Result<Value, ClientError>;
    fn load_branches(&self, cached: bool) -> Result<Value, ClientError>;
    fn list_branch_tags(&self, sync: bool) -> Result<Value, ClientError>;
    fn list_origin_branches(&self) -> Result<Value, ClientError>;
    fn fetch_remote(&self, include_tags: bool) -> Result<Value, ClientError>;
    fn compare(&self, base: &str, source: &str) -> Result<Value, ClientError>;
    fn inspect(&self, base: &str, source: &str) -> Result<Value, ClientError>;
    /// 搜索可分配审核人（desktop_client.py:246-247、desktop_gui.py:3402-3410）。
    ///
    /// 默认实现保持既有 fake 兼容（返回空候选）；生产实现由
    /// [`DesktopBackendClient`] 转发，G2 fake 需要覆盖以注入候选。
    fn search_reviewers(&self, _query: &str) -> Result<Value, ClientError> {
        Ok(json!({"reviewers": [], "next_cursor": null, "complete": true}))
    }
    /// 提交一次 PR 创建请求（desktop_client.py:267-268、desktop_gui.py:3627-3634）。
    ///
    /// `reviewers` 为已选登录名数组；`confirmed=true` 表示来自确认窗口。
    /// 默认实现保持既有 fake 兼容；生产实现由 [`DesktopBackendClient`] 转发。
    fn create(
        &self,
        _base: &str,
        _source: &str,
        _title: &str,
        _body: &str,
        _reviewers: Value,
        _confirmed: bool,
    ) -> Result<Value, ClientError> {
        Ok(json!({"created": false}))
    }
    /// 记住当前仓库的分支选择（desktop_client.py:284-285）。
    ///
    /// 默认实现保持 G1a fake 兼容；生产实现由 [`DesktopBackendClient`] 转发。
    fn remember_branch_selection(&self, _base: &str, _source: &str) -> Result<Value, ClientError> {
        Ok(json!({"saved": true}))
    }
    /// 查询分支头可达 Tag（desktop_client.py:228-229、desktop_gui.py:2447-2450）。
    ///
    /// 默认实现保持既有 fake 兼容（空结果）；G3 fake 需要覆盖以注入可达历史。
    fn reachable_tags(&self, sha: &str, _query: &str) -> Result<Value, ClientError> {
        let _ = sha;
        Ok(json!({"names": [], "shallow": false, "local": false, "snapshot": null}))
    }
    /// 查询单个分支头的 Tag 关联分支（desktop_client.py:231-236、desktop_gui.py:2359-2362）。
    ///
    /// GUI 只使用 snapshot 模式（与 run_id/attempt 互斥）；默认实现返回空关联。
    fn tag_branch_associations(
        &self,
        sha: &str,
        snapshot: Option<Value>,
    ) -> Result<Value, ClientError> {
        let _ = sha;
        Ok(json!({
            "snapshot": snapshot,
            "status": "complete",
            "exact": [],
            "related": [],
            "exact_count": 0,
            "related_count": 0,
            "truncated": false,
        }))
    }
    /// 在线创建前核对分支（desktop_client.py:243-244、desktop_gui.py:2710-2711）。
    fn prepare_online_tag(&self, _branch: &str) -> Result<Value, ClientError> {
        Ok(json!({"sha": null}))
    }
    /// 读取 Tag 名建议（desktop_client.py:248-249、desktop_gui.py:2808-2811）。
    fn suggest_tag_name(&self, _branch: &str) -> Result<Value, ClientError> {
        Ok(json!({"suggestion": "", "matched_count": 0}))
    }
    /// 创建远端 Tag（desktop_client.py:251-258、desktop_gui.py:2781-2786）。
    fn create_remote_tag(
        &self,
        _branch: &str,
        _tag_name: &str,
        _expected_sha: Option<&str>,
        _confirmed: bool,
    ) -> Result<Value, ClientError> {
        Ok(json!({"created": false}))
    }
    /// 查询 Tag 对应的 Workflow 运行（desktop_client.py:238-241、desktop_gui.py:2987-2995）。
    fn list_workflow_tag_runs(
        &self,
        _reset: bool,
        _workflow_name: Option<&str>,
        _revalidate_tags: bool,
    ) -> Result<Value, ClientError> {
        Ok(json!({"runs": [], "has_more": false, "scan_limited": false, "warning": ""}))
    }
    /// 懒加载部署 Job（desktop_client.py 对应动作；默认空实现保持旧 fake 兼容）。
    fn workflow_run_jobs(&self, _run_id: i64) -> Result<Value, ClientError> {
        Ok(json!({"jobs": []}))
    }
    /// 懒加载环境审批记录（默认空实现保持旧 fake 兼容）。
    fn workflow_run_approvals(&self, _run_id: i64) -> Result<Value, ClientError> {
        Ok(json!({"records": []}))
    }
    /// 运行提交的本地可达分支（run_id/attempt/sha 形态，desktop_client.py）。
    fn workflow_branch_associations(
        &self,
        _run_id: i64,
        _attempt: i64,
        sha: &str,
    ) -> Result<Value, ClientError> {
        Ok(json!({
            "snapshot": null, "status": "complete", "exact": [], "related": [],
            "exact_count": 0, "related_count": 0, "truncated": false, "sha": sha,
        }))
    }
    /// 读取提交完整说明（desktop_client.py:286-287）。
    fn source_commit_detail(&self, _sha: &str) -> Result<Value, ClientError> {
        Ok(json!({"sha": _sha, "message": "", "truncated": false}))
    }
    fn load_settings(&self) -> Result<Value, ClientError>;
    fn save_settings(&self, draft: Value) -> Result<Value, ClientError>;
    fn activity(&self) -> Result<Value, ClientError>;
    fn remember_local_repository_path(&self, path: &str) -> Result<Value, ClientError>;
    /// 切换仓库时释放当前会话仓库，但保留本会话已验证的凭据
    /// （desktop_client.py:297-302：仅在 worker 存活时发送且忽略错误）。
    fn release_repository(&self);
    /// 显式断开：丢弃会话凭据（desktop_client.py:304-309，忽略错误）。
    fn sign_out(&self);
    /// 关闭 worker（desktop_client.py:311-330）。
    fn close(&self);
}

impl GuiBackend for DesktopBackendClient {
    fn describe_repository(&self, path: &str) -> Result<Value, ClientError> {
        DesktopBackendClient::describe_repository(self, path)
    }

    fn connect_repository(
        &self,
        path: &str,
        token: Option<&str>,
        expected_repository: Option<&str>,
        auto_saved: bool,
    ) -> Result<Value, ClientError> {
        DesktopBackendClient::connect_repository(self, path, token, expected_repository, auto_saved)
    }

    fn connect_saved_repository(
        &self,
        path: &str,
        expected_repository: Option<&str>,
    ) -> Result<Value, ClientError> {
        DesktopBackendClient::connect_saved_repository(self, path, expected_repository)
    }

    fn save_repository_credential(&self) -> Result<Value, ClientError> {
        DesktopBackendClient::save_repository_credential(self)
    }

    fn load_branches(&self, cached: bool) -> Result<Value, ClientError> {
        DesktopBackendClient::load_branches(self, cached)
    }

    fn list_branch_tags(&self, sync: bool) -> Result<Value, ClientError> {
        DesktopBackendClient::list_branch_tags(self, sync)
    }

    fn list_origin_branches(&self) -> Result<Value, ClientError> {
        DesktopBackendClient::list_origin_branches(self)
    }

    fn fetch_remote(&self, include_tags: bool) -> Result<Value, ClientError> {
        DesktopBackendClient::fetch_remote(self, include_tags)
    }

    fn compare(&self, base: &str, source: &str) -> Result<Value, ClientError> {
        DesktopBackendClient::compare(self, base, source)
    }

    fn inspect(&self, base: &str, source: &str) -> Result<Value, ClientError> {
        DesktopBackendClient::inspect(self, base, source)
    }

    fn search_reviewers(&self, query: &str) -> Result<Value, ClientError> {
        DesktopBackendClient::search_reviewers(self, query)
    }

    fn create(
        &self,
        base: &str,
        source: &str,
        title: &str,
        body: &str,
        reviewers: Value,
        confirmed: bool,
    ) -> Result<Value, ClientError> {
        DesktopBackendClient::create(self, base, source, title, body, reviewers, confirmed)
    }

    fn remember_branch_selection(&self, base: &str, source: &str) -> Result<Value, ClientError> {
        DesktopBackendClient::remember_branch_selection(self, base, source)
    }

    fn reachable_tags(&self, sha: &str, query: &str) -> Result<Value, ClientError> {
        DesktopBackendClient::reachable_tags(self, sha, query)
    }

    fn tag_branch_associations(
        &self,
        sha: &str,
        snapshot: Option<Value>,
    ) -> Result<Value, ClientError> {
        // GUI 只使用 snapshot 模式（desktop_gui.py:2360）。
        DesktopBackendClient::tag_branch_associations(self, sha, snapshot, None, None)
    }

    fn prepare_online_tag(&self, branch: &str) -> Result<Value, ClientError> {
        DesktopBackendClient::prepare_online_tag(self, branch)
    }

    fn suggest_tag_name(&self, branch: &str) -> Result<Value, ClientError> {
        DesktopBackendClient::suggest_tag_name(self, branch)
    }

    fn create_remote_tag(
        &self,
        branch: &str,
        tag_name: &str,
        expected_sha: Option<&str>,
        confirmed: bool,
    ) -> Result<Value, ClientError> {
        DesktopBackendClient::create_remote_tag(self, branch, tag_name, expected_sha, confirmed)
    }

    fn list_workflow_tag_runs(
        &self,
        reset: bool,
        workflow_name: Option<&str>,
        revalidate_tags: bool,
    ) -> Result<Value, ClientError> {
        DesktopBackendClient::list_workflow_tag_runs(self, reset, workflow_name, revalidate_tags)
    }

    fn workflow_run_jobs(&self, run_id: i64) -> Result<Value, ClientError> {
        DesktopBackendClient::workflow_run_jobs(self, json!(run_id))
    }

    fn workflow_run_approvals(&self, run_id: i64) -> Result<Value, ClientError> {
        DesktopBackendClient::workflow_run_approvals(self, json!(run_id))
    }

    fn workflow_branch_associations(
        &self,
        run_id: i64,
        attempt: i64,
        sha: &str,
    ) -> Result<Value, ClientError> {
        DesktopBackendClient::tag_branch_associations(
            self,
            sha,
            None,
            Some(json!(run_id)),
            Some(json!(attempt)),
        )
    }

    fn source_commit_detail(&self, sha: &str) -> Result<Value, ClientError> {
        DesktopBackendClient::source_commit_detail(self, sha)
    }

    fn load_settings(&self) -> Result<Value, ClientError> {
        DesktopBackendClient::load_settings(self)
    }

    fn save_settings(&self, draft: Value) -> Result<Value, ClientError> {
        DesktopBackendClient::save_settings(self, draft)
    }

    fn activity(&self) -> Result<Value, ClientError> {
        DesktopBackendClient::activity(self)
    }

    fn remember_local_repository_path(&self, path: &str) -> Result<Value, ClientError> {
        DesktopBackendClient::remember_local_repository_path(self, path)
    }

    fn release_repository(&self) {
        DesktopBackendClient::release_repository(self)
    }

    fn sign_out(&self) {
        DesktopBackendClient::sign_out(self)
    }

    fn close(&self) {
        DesktopBackendClient::close(self)
    }
}

/// 同步执行一个 [`Job`]（对应 Python `_run_async` 里的 `work()` 闭包）。
///
/// 生产环境在后台线程调用（见 `crate::runtime::BackendRuntime`），
/// 测试同步调用；两处走完全相同的逻辑。
///
/// 连接任务逐条对齐 `desktop_gui.py:788-831`：
/// 1. `connect_repository(path, token, expected_repository=None, auto_saved=token is None)`
///    —— 未手输 token 时由后端按「已保存 Windows 凭据 / 仓库凭据 → Git helper → SSO
///    回退」顺序选择凭据（desktop_backend.py:398-526），GUI 只区分是否成功；
/// 2. 手输 token 成功后**才**调用 `save_repository_credential`；其中
///    `credential_store_unavailable` 转成 `credential_storage_warning` + hint，
///    不中断连接（:797-804）；
/// 3. 缓存分支 / 标签读取允许 `git_refs_unavailable` / `response_too_large`
///    回退并标记 `cache_state=unavailable`（:805-817）；
/// 4. 读取设置（:818）；
/// 5. 任一步失败：`release_repository()` 后把错误交回状态机（:822-824）。
pub fn execute_job(backend: &dyn GuiBackend, job: &Job) -> JobResult {
    let generation = job.generation;
    let refresh_activity = job.refresh_activity;
    let outcome = match &job.kind {
        JobKind::SelectWorkspace { path, remember } => {
            JobOutcome::Workspace(execute_select_workspace(backend, path, *remember))
        }
        JobKind::RestoreSettings => JobOutcome::RestoreSettings(backend.load_settings()),
        JobKind::Connect {
            path,
            token,
            quick_start,
        } => JobOutcome::Connect(execute_connect(
            backend,
            path,
            token.as_deref(),
            *quick_start,
        )),
        JobKind::Disconnect { keep_credential } => {
            JobOutcome::Disconnect(execute_disconnect(backend, *keep_credential))
        }
        JobKind::SaveSettings { draft } => JobOutcome::SaveSettings(backend.save_settings(draft.clone())),
        JobKind::FetchRemote {
            include_tags,
            initial,
        } => JobOutcome::FetchRemote {
            include_tags: *include_tags,
            initial: *initial,
            result: backend.fetch_remote(*include_tags),
        },
        JobKind::Inspect { base, source } => JobOutcome::Inspect(backend.inspect(base, source)),
        JobKind::RememberBranchSelection { base, source } => {
            JobOutcome::RememberBranchSelection(backend.remember_branch_selection(base, source))
        }
        JobKind::Compare { base, source } => {
            JobOutcome::Compare(backend.compare(base, source))
        }
        JobKind::SourceCommitDetail { sha } => JobOutcome::SourceCommitDetail {
            sha: sha.clone(),
            result: backend.source_commit_detail(sha),
        },
        JobKind::ListOriginBranches => {
            JobOutcome::OriginBranches(backend.list_origin_branches())
        }
        JobKind::Activity => JobOutcome::Activity(backend.activity()),
        JobKind::SearchReviewers { query } => {
            JobOutcome::ReviewersFound(backend.search_reviewers(query))
        }
        JobKind::VerifyReviewers {
            context,
            selected,
            special,
        } => JobOutcome::ReviewersVerified {
            result: execute_verify_reviewers(backend, context, selected, special),
        },
        JobKind::CreatePullRequest {
            base,
            source,
            title,
            body,
            reviewers,
        } => JobOutcome::PullRequestCreated(backend.create(
            base,
            source,
            title,
            body,
            Value::Array(reviewers.iter().cloned().map(Value::String).collect()),
            true,
        )),
        // ---- G3 Tags 页（desktop_gui.py:1125-1267、:2201-2454、:2680-3116）----
        JobKind::RefreshTags => JobOutcome::RefreshTags(execute_refresh_tags(backend)),
        JobKind::LoadBranchTags => JobOutcome::BranchTags(backend.list_branch_tags(true)),
        JobKind::TagPreview => JobOutcome::TagPreview(backend.list_branch_tags(false)),
        JobKind::TagAssociations { sha, snapshot } => JobOutcome::TagAssociations {
            sha: sha.clone(),
            result: backend.tag_branch_associations(sha, snapshot.clone()),
        },
        JobKind::ReachableTags { sha, query } => JobOutcome::ReachableTags {
            result: backend.reachable_tags(sha, query),
        },
        JobKind::PrepareOnlineTag { branch } => JobOutcome::OnlineTagPrepared {
            branch: branch.clone(),
            result: backend.prepare_online_tag(branch),
        },
        JobKind::SuggestTagName { branch } => JobOutcome::TagSuggested {
            branch: branch.clone(),
            result: execute_suggest_tag_name(backend, branch),
        },
        JobKind::CreateRemoteTag {
            branch,
            tag_name,
            expected_sha,
        } => JobOutcome::RemoteTagCreated(backend.create_remote_tag(
            branch,
            tag_name,
            expected_sha.as_deref(),
            true,
        )),
        JobKind::TagWorkflowLookup { workflow_name } => {
            JobOutcome::TagWorkflowRuns(execute_tag_workflow_lookup(backend, workflow_name))
        }
        // ---- G4 Workflow 页（desktop_gui.py:1399-1431、:2035-2146）----
        JobKind::LoadWorkflowRuns {
            reset,
            revalidate_tags,
            update_status,
        } => JobOutcome::WorkflowRuns {
            reset: *reset,
            revalidate_tags: *revalidate_tags,
            update_status: *update_status,
            result: backend.list_workflow_tag_runs(*reset, None, *revalidate_tags),
        },
        JobKind::WorkflowRunJobs { run_id } => {
            JobOutcome::WorkflowRunJobs(backend.workflow_run_jobs(*run_id))
        }
        JobKind::WorkflowRunApprovals { run_id } => {
            JobOutcome::WorkflowRunApprovals(backend.workflow_run_approvals(*run_id))
        }
        JobKind::WorkflowDetailPreview => {
            JobOutcome::WorkflowDetailPreview(backend.list_branch_tags(false))
        }
        JobKind::WorkflowDetailAssociation { run_id, attempt, sha } => {
            JobOutcome::WorkflowDetailAssociation(
                backend.workflow_branch_associations(*run_id, *attempt, sha),
            )
        }
    };
    JobResult {
        generation,
        refresh_activity,
        outcome,
    }
}

/// `confirm_create` 的未验证审核人校验闭包（desktop_gui.py:3535-3548）。
///
/// 1. 逐个 login 调 `search_reviewers(query)`；Copilot 特殊审核人或 login
///    含 "copilot"（不区分大小写）时 query 固定为 "copilot"；
/// 2. 在返回的 `reviewers` 中按 `login` 大小写不敏感精确匹配，任一未匹配即
///    `reviewer_validation_failed`；任一后端错误原样传出；
/// 3. 全部通过返回 `{"context": <6 元组 JSON 数组>, "reviewers": [候选...]}`，
///    形状与 `AppState::pr_create_context_value()` 完全一致，供
///    `reviewers_verified_before_create` 做 `==` 比较。
fn execute_verify_reviewers(
    backend: &dyn GuiBackend,
    context: &PrCreateContext,
    selected: &[String],
    special: &[String],
) -> Result<Value, ClientError> {
    let mut verified: Vec<Value> = Vec::with_capacity(selected.len());
    for login in selected {
        let query = if login.to_lowercase().contains("copilot")
            || special.iter().any(|item| item == login)
        {
            "copilot".to_string()
        } else {
            login.clone()
        };
        let result = backend.search_reviewers(&query)?;
        let candidate = result
            .get("reviewers")
            .and_then(Value::as_array)
            .and_then(|items| {
                items
                    .iter()
                    .find(|item| {
                        item.get("login")
                            .and_then(Value::as_str)
                            .map(|value| value.eq_ignore_ascii_case(login))
                            .unwrap_or(false)
                    })
                    .cloned()
            });
        let Some(candidate) = candidate else {
            return Err(ClientError::new(
                REVIEWER_VALIDATION_FAILED_CODE,
                REVIEWER_VALIDATION_FAILED_MESSAGE,
            ));
        };
        verified.push(candidate);
    }
    Ok(json!({
        "context": pr_create_context_json(context),
        "reviewers": verified,
    }))
}

/// `_pr_create_context`（desktop_gui.py:3516-3524）的 6 元组 JSON 数组形式。
///
/// 顺序：`[repository, base, source, base_sha, source_sha, reviewers]`；
/// 与 `AppState::pr_create_context_value()` 逐字段对齐（缺值为 `null`）。
fn pr_create_context_json(context: &PrCreateContext) -> Value {
    json!([
        context.repository,
        context.base,
        context.source,
        context.base_sha,
        context.source_sha,
        context.reviewers,
    ])
}

/// `_select_workspace` 的 work 闭包（desktop_gui.py:714-719）：
/// 先释放当前仓库（保留会话凭据），再扫描工作区，必要时记住路径。
fn execute_select_workspace(
    backend: &dyn GuiBackend,
    path: &str,
    remember: bool,
) -> Result<Vec<WorkspaceRepository>, ClientError> {
    backend.release_repository();
    let repositories = find_workspace_repositories(std::path::Path::new(path))?;
    if remember {
        backend.remember_local_repository_path(path)?;
    }
    Ok(repositories)
}

/// `sign_out(keep_credential=...)` 的后端动作选择（desktop_gui.py:3682-3690）。
fn execute_disconnect(
    backend: &dyn GuiBackend,
    keep_credential: bool,
) -> Result<(), ClientError> {
    if keep_credential {
        backend.release_repository();
    } else {
        backend.sign_out();
    }
    Ok(())
}

/// `_connect_path` 的 work 闭包（desktop_gui.py:788-824）。
fn execute_connect(
    backend: &dyn GuiBackend,
    path: &str,
    token: Option<&str>,
    quick_start: bool,
) -> ConnectOutcome {
    let manual_token = token.is_some();
    let mut origin_url = String::new();
    let result: Result<ConnectSuccess, ClientError> = (|| {
        let info_value = backend.connect_repository(path, token, None, token.is_none())?;
        origin_url = info_value
            .get("origin_url")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let mut info = RepoInfo::from_value(&info_value);
        if token.is_some() {
            match backend.save_repository_credential() {
                Ok(_) => {}
                Err(error) if error.code == "credential_store_unavailable" => {
                    info.credential_storage_warning = true;
                    info.credential_storage_hint = error.message;
                }
                Err(error) => return Err(error),
            }
        }
        let branches = cached_read(
            || backend.load_branches(true),
            json!({"branches": [], "cache_state": "unavailable"}),
        )?;

        let workflow_file_count = branches
            .get("workflow_files")
            .and_then(Value::as_array)
            .map(|items| items.len())
            .unwrap_or(0);
        let tags = if quick_start && workflow_file_count == 1 {
            // desktop_gui.py:814-815：Workflow/Changes/PR 页且只有一个 workflow 时复用缓存分支。
            json!({
                "branches": branches.get("branches").cloned().unwrap_or_else(|| json!([])),
                "tags": [],
                "cache_state": "missing",
            })
        } else {
            cached_read(
                || backend.list_branch_tags(false),
                json!({"branches": [], "tags": [], "cache_state": "unavailable"}),
            )?
        };
        let settings = backend.load_settings()?;
        Ok(ConnectSuccess {
            info,
            branches,
            tags,
            settings,
        })
    })();
    match result {
        Ok(success) => ConnectOutcome::Success(success),
        Err(error) => {
            // desktop_gui.py:822-824：失败时释放当前仓库再上报。
            backend.release_repository();
            ConnectOutcome::Failed {
                error,
                manual_token,
                origin_url,
            }
        }
    }
}

/// `_combined_ref_sync` 的 work 闭包（desktop_gui.py:1137-1139）：
/// 先带 Tags 的 Fetch，再读本地分支 Tag 映射；任一失败原样上报。
fn execute_refresh_tags(backend: &dyn GuiBackend) -> Result<(Value, Value), ClientError> {
    let fetch = backend.fetch_remote(true)?;
    let tags = backend.list_branch_tags(false)?;
    Ok((fetch, tags))
}

/// `suggestion_work` 闭包（desktop_gui.py:2808-2811）：
/// 读取建议后，仅当 `tags_fresh is True` 时连带读取最新分支 Tag 视图。
fn execute_suggest_tag_name(backend: &dyn GuiBackend, branch: &str) -> Result<Value, ClientError> {
    let result = backend.suggest_tag_name(branch)?;
    let view = if result.get("tags_fresh").and_then(Value::as_bool) == Some(true) {
        Some(backend.list_branch_tags(false)?)
    } else {
        None
    };
    Ok(json!({"result": result, "view": view}))
}

/// `_start_tag_workflow_lookup` 的 operation 闭包（desktop_gui.py:2987-2995）：
/// 会话失效类错误码替换为安全文案（不含后端原始消息/凭据线索）。
fn execute_tag_workflow_lookup(
    backend: &dyn GuiBackend,
    workflow_name: &str,
) -> Result<Value, ClientError> {
    match backend.list_workflow_tag_runs(true, Some(workflow_name), true) {
        Err(error) => match safe_session_lost_message(&error.code) {
            Some(message) => Err(ClientError::new(&error.code, message)),
            None => Err(error),
        },
        Ok(value) => Ok(value),
    }
}

/// `cached(read, fallback)`（desktop_gui.py:805-811）：可降级的缓存读取。
fn cached_read<F>(read: F, fallback: Value) -> Result<Value, ClientError>
where
    F: FnOnce() -> Result<Value, ClientError>,
{
    match read() {
        Ok(value) => Ok(value),
        Err(error)
            if matches!(
                error.code.as_str(),
                "git_refs_unavailable" | "response_too_large"
            ) =>
        {
            let mut merged = fallback;
            if let Some(map) = merged.as_object_mut() {
                map.insert(
                    "cache_state".to_string(),
                    Value::String("unavailable".to_string()),
                );
            }
            Ok(merged)
        }
        Err(error) => Err(error),
    }
}
