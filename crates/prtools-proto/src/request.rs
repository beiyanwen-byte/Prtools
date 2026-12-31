//! 28 个桌面 IPC 动作的请求类型。
//!
//! 字段以 `prtools/docs/接口文档.md` §2 表为准；所有字段带 serde default，
//! 反序列化容忍缺失字段；serde 默认即忽略未知字段（不使用 deny_unknown_fields）。
//! Option 字段序列化时跳过 None，避免向 Python 端发送显式 null。

use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct DescribeRepositoryRequest {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct ConnectRepositoryRequest {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    /// 凭据仅存在于请求侧（worker 进程），不落日志、不回显。接口文档 §5。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub token: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub expected_repository: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub auto_saved: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct ConnectSavedRepositoryRequest {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub expected_repository: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct SaveRepositoryCredentialRequest {}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct LoadBranchesRequest {}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct ListOriginBranchesRequest {}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct FetchRemoteRequest {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub include_tags: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct ListBranchTagsRequest {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sync: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct ReachableTagsRequest {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sha: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub query: Option<String>,
}

/// `sha` + `snapshot`（Tags 上下文）或 `run_id`,`attempt`（Workflow 上下文）；
/// desktop_worker.py:46-49 校验 scope，属运行期规则，L0 类型层保持宽容。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct TagBranchAssociationsRequest {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sha: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub snapshot: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub run_id: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub attempt: Option<Value>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct ListWorkflowTagRunsRequest {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reset: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub workflow_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub revalidate_tags: Option<bool>,
}

/// run_id 在 Python 端为 int/str 透传，类型层用 Value 容忍两种形态。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct WorkflowRunApprovalsRequest {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub run_id: Option<Value>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct WorkflowRunJobsRequest {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub run_id: Option<Value>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct PrepareOnlineTagRequest {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct SuggestTagNameRequest {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct CreateRemoteTagRequest {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tag_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub expected_sha: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub confirmed: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct ActivityRequest {}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct CompareRequest {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub base: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct SourceCommitDetailRequest {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sha: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct SearchReviewersRequest {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub query: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct LoadSettingsRequest {}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct SaveSettingsRequest {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub draft: Option<Value>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct RememberBranchSelectionRequest {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub base: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct RememberLocalRepositoryPathRequest {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct InspectRequest {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub base: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct CreateRequest {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub base: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub body: Option<String>,
    /// 审核人列表元素形状宽松（普通用户对象 / copilot 别名字符串），用 Value 容忍。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reviewers: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub confirmed: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct ReleaseRepositoryRequest {}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct SignOutRequest {}

/// 请求 enum：wire 格式为内部 tag `action`（`{"action":"describe_repository", ...}`），
/// 与 desktop_worker.py dispatch 的字符串逐一对应（共 28 个变体）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case")]
pub enum Request {
    DescribeRepository(DescribeRepositoryRequest),
    ConnectRepository(ConnectRepositoryRequest),
    ConnectSavedRepository(ConnectSavedRepositoryRequest),
    SaveRepositoryCredential(SaveRepositoryCredentialRequest),
    LoadBranches(LoadBranchesRequest),
    ListOriginBranches(ListOriginBranchesRequest),
    FetchRemote(FetchRemoteRequest),
    ListBranchTags(ListBranchTagsRequest),
    ReachableTags(ReachableTagsRequest),
    TagBranchAssociations(TagBranchAssociationsRequest),
    ListWorkflowTagRuns(ListWorkflowTagRunsRequest),
    WorkflowRunApprovals(WorkflowRunApprovalsRequest),
    WorkflowRunJobs(WorkflowRunJobsRequest),
    PrepareOnlineTag(PrepareOnlineTagRequest),
    SuggestTagName(SuggestTagNameRequest),
    CreateRemoteTag(CreateRemoteTagRequest),
    Activity(ActivityRequest),
    Compare(CompareRequest),
    SourceCommitDetail(SourceCommitDetailRequest),
    SearchReviewers(SearchReviewersRequest),
    LoadSettings(LoadSettingsRequest),
    SaveSettings(SaveSettingsRequest),
    RememberBranchSelection(RememberBranchSelectionRequest),
    RememberLocalRepositoryPath(RememberLocalRepositoryPathRequest),
    Inspect(InspectRequest),
    Create(CreateRequest),
    ReleaseRepository(ReleaseRepositoryRequest),
    SignOut(SignOutRequest),
}

impl Request {
    /// 对应的 `action` wire 字符串。
    pub fn action(&self) -> &'static str {
        match self {
            Request::DescribeRepository(_) => "describe_repository",
            Request::ConnectRepository(_) => "connect_repository",
            Request::ConnectSavedRepository(_) => "connect_saved_repository",
            Request::SaveRepositoryCredential(_) => "save_repository_credential",
            Request::LoadBranches(_) => "load_branches",
            Request::ListOriginBranches(_) => "list_origin_branches",
            Request::FetchRemote(_) => "fetch_remote",
            Request::ListBranchTags(_) => "list_branch_tags",
            Request::ReachableTags(_) => "reachable_tags",
            Request::TagBranchAssociations(_) => "tag_branch_associations",
            Request::ListWorkflowTagRuns(_) => "list_workflow_tag_runs",
            Request::WorkflowRunApprovals(_) => "workflow_run_approvals",
            Request::WorkflowRunJobs(_) => "workflow_run_jobs",
            Request::PrepareOnlineTag(_) => "prepare_online_tag",
            Request::SuggestTagName(_) => "suggest_tag_name",
            Request::CreateRemoteTag(_) => "create_remote_tag",
            Request::Activity(_) => "activity",
            Request::Compare(_) => "compare",
            Request::SourceCommitDetail(_) => "source_commit_detail",
            Request::SearchReviewers(_) => "search_reviewers",
            Request::LoadSettings(_) => "load_settings",
            Request::SaveSettings(_) => "save_settings",
            Request::RememberBranchSelection(_) => "remember_branch_selection",
            Request::RememberLocalRepositoryPath(_) => "remember_local_repository_path",
            Request::Inspect(_) => "inspect",
            Request::Create(_) => "create",
            Request::ReleaseRepository(_) => "release_repository",
            Request::SignOut(_) => "sign_out",
        }
    }
}
