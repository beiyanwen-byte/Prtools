//! 28 个桌面 IPC 动作的响应类型。
//!
//! 字段名以 `prtools/docs/接口文档.md` §2 表为准，并与 desktop_backend.py 的
//! 返回字典字段名对齐（来源行写在各结构注释中）。L0 阶段聚合形状未完全定型
//! 的字段用 `serde_json::Value` 宽容承载；全部字段带 default、None 跳过序列化，
//! 解码忽略未知字段，因此对未来新增字段向后兼容。
//!
//! [`Response`] enum 用于统一承载/序列化；因其 wire 层无 tag，`#[serde(untagged)]`
//! 反序列化按变体顺序首个匹配生效（多空结构会产生歧义），因此确定性的类型化解码
//! 应使用 [`Response::decode_data`]（按 action 名分发到具体结构）。

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// describe_repository：desktop_backend.py:375-376（repository/root/origin_url 均脱敏）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct DescribeRepositoryResponse {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub repository: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub root: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub origin_url: Option<String>,
}

/// connect_repository：desktop_backend.py:485-491 + credential_read_warning（:493）。
/// credential_read_warning 是成功标志（读取保存凭据失败但 Git 回退成功），不是错误码。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct ConnectRepositoryResponse {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub account: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub repository: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub permissions: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub current_branch: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub origin_url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub credential_read_warning: Option<bool>,
}

/// connect_saved_repository：同连接信息；接口文档注明"结果或 null"，
/// null 由 envelope 层（data 为 Value::Null）容忍。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct ConnectSavedRepositoryResponse {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub account: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub repository: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub permissions: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub current_branch: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub origin_url: Option<String>,
}

/// save_repository_credential：desktop_backend.py:535（{"saved": true}）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct SaveRepositoryCredentialResponse {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub saved: Option<bool>,
}

/// load_branches：desktop_backend.py:728,733,736-737。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct LoadBranchesResponse {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub branches: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cache_state: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub workflow_files: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub preview: Option<Value>,
}

/// fetch_remote：desktop_backend.py:1123（count/added/updated/tags_fresh/workflow_files）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct FetchRemoteResponse {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub count: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub added: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub updated: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tags_fresh: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub workflow_files: Option<Value>,
}

/// list_origin_branches：desktop_backend.py:1382。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct ListOriginBranchesResponse {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub origin_branches: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub branches_fresh: Option<bool>,
}

/// list_branch_tags：desktop_backend.py:1257-1259,1299-1301。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct ListBranchTagsResponse {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub snapshot: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub branches: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tags: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub limited: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cache_state: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tags_fresh: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub branches_fresh: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub workflow_stale: Option<bool>,
}

/// reachable_tags：desktop_backend.py:1351。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct ReachableTagsResponse {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub names: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub shallow: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub local: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub snapshot: Option<Value>,
}

/// tag_branch_associations：desktop_backend.py:1524-1525,1567-1568。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct TagBranchAssociationsResponse {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub snapshot: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub status: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub exact: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub related: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub exact_count: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub related_count: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub truncated: Option<bool>,
}

/// list_workflow_tag_runs：desktop_backend.py:1673-1676,1702。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct ListWorkflowTagRunsResponse {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub runs: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub has_more: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub scan_limited: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub warning: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tags_fresh: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub origin_branches: Option<Value>,
}

/// workflow_run_approvals：接口文档 §2"环境、审批状态、审批用户、截断标记"。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct WorkflowRunApprovalsResponse {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub records: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub truncated: Option<bool>,
}

/// workflow_run_jobs：desktop_backend.py:1751,1762（cached 仅命中会话缓存时出现）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct WorkflowRunJobsResponse {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub run_id: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub jobs: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cached: Option<bool>,
}

/// prepare_online_tag：接口文档 §2"GitHub 上的分支最新 SHA"；backend 记忆该 SHA（:1818）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct PrepareOnlineTagResponse {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sha: Option<String>,
}

/// suggest_tag_name：desktop_backend.py:1799,1843,1871-1872。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct SuggestTagNameResponse {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub suggestion: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub matched_count: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
}

/// create_remote_tag：desktop_backend.py:1935（{**created, "branch": branch}）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct CreateRemoteTagResponse {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub created: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tag: Option<Value>,
}

/// activity：desktop_backend.py:324（脱敏运行记录，最多 100 条）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct ActivityResponse {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub records: Option<Value>,
}

/// compare：接口文档 §2（ahead/behind、SHA、提交、目录补丁、online_only）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct CompareResponse {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ahead: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub behind: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub base_sha: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source_sha: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub commits: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub files: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub online_only: Option<bool>,
}

/// source_commit_detail：desktop_backend.py:1201。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct SourceCommitDetailResponse {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sha: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub truncated: Option<bool>,
}

/// search_reviewers：desktop_backend.py:2005（Copilot 为特殊候选）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct SearchReviewersResponse {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reviewers: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub next_cursor: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub complete: Option<bool>,
}

/// load_settings：desktop_backend.py:2025,2032（不含凭据）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct LoadSettingsResponse {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub draft: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub branch_selection: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reviewer_selection: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tag_rules: Option<Value>,
}

/// save_settings：desktop_backend.py:2054。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct SaveSettingsResponse {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub saved: Option<bool>,
}

/// remember_branch_selection：desktop_backend.py:2115。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct RememberBranchSelectionResponse {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub saved: Option<bool>,
}

/// remember_local_repository_path：desktop_backend.py 同为 {"saved": true}。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct RememberLocalRepositoryPathResponse {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub saved: Option<bool>,
}

/// inspect：接口文档 §2"是否已有匹配开放 PR"；desktop_backend.py:2146,2164。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct InspectResponse {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pull_request: Option<Value>,
}

/// create：desktop_backend.py:2198-2229（created/pull_request/reviewers/copilot_review）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct CreateResponse {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub created: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pull_request: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reviewers: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub copilot_review: Option<Value>,
}

/// release_repository：desktop_worker.py:95（{"released": true}）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct ReleaseRepositoryResponse {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub released: Option<bool>,
}

/// sign_out：desktop_worker.py:98（{"signed_out": true}）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct SignOutResponse {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub signed_out: Option<bool>,
}

/// 响应 enum（28 变体，untagged：仅用于统一序列化承载；确定性解码用 decode_data）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Response {
    DescribeRepository(DescribeRepositoryResponse),
    ConnectRepository(ConnectRepositoryResponse),
    ConnectSavedRepository(ConnectSavedRepositoryResponse),
    SaveRepositoryCredential(SaveRepositoryCredentialResponse),
    LoadBranches(LoadBranchesResponse),
    FetchRemote(FetchRemoteResponse),
    ListOriginBranches(ListOriginBranchesResponse),
    ListBranchTags(ListBranchTagsResponse),
    ReachableTags(ReachableTagsResponse),
    TagBranchAssociations(TagBranchAssociationsResponse),
    ListWorkflowTagRuns(ListWorkflowTagRunsResponse),
    WorkflowRunApprovals(WorkflowRunApprovalsResponse),
    WorkflowRunJobs(WorkflowRunJobsResponse),
    PrepareOnlineTag(PrepareOnlineTagResponse),
    SuggestTagName(SuggestTagNameResponse),
    CreateRemoteTag(CreateRemoteTagResponse),
    Activity(ActivityResponse),
    Compare(CompareResponse),
    SourceCommitDetail(SourceCommitDetailResponse),
    SearchReviewers(SearchReviewersResponse),
    LoadSettings(LoadSettingsResponse),
    SaveSettings(SaveSettingsResponse),
    RememberBranchSelection(RememberBranchSelectionResponse),
    RememberLocalRepositoryPath(RememberLocalRepositoryPathResponse),
    Inspect(InspectResponse),
    Create(CreateResponse),
    ReleaseRepository(ReleaseRepositoryResponse),
    SignOut(SignOutResponse),
}

impl Response {
    /// 对应的请求动作名（用于 envelope 分发与测试）。
    pub fn action(&self) -> &'static str {
        match self {
            Response::DescribeRepository(_) => "describe_repository",
            Response::ConnectRepository(_) => "connect_repository",
            Response::ConnectSavedRepository(_) => "connect_saved_repository",
            Response::SaveRepositoryCredential(_) => "save_repository_credential",
            Response::LoadBranches(_) => "load_branches",
            Response::FetchRemote(_) => "fetch_remote",
            Response::ListOriginBranches(_) => "list_origin_branches",
            Response::ListBranchTags(_) => "list_branch_tags",
            Response::ReachableTags(_) => "reachable_tags",
            Response::TagBranchAssociations(_) => "tag_branch_associations",
            Response::ListWorkflowTagRuns(_) => "list_workflow_tag_runs",
            Response::WorkflowRunApprovals(_) => "workflow_run_approvals",
            Response::WorkflowRunJobs(_) => "workflow_run_jobs",
            Response::PrepareOnlineTag(_) => "prepare_online_tag",
            Response::SuggestTagName(_) => "suggest_tag_name",
            Response::CreateRemoteTag(_) => "create_remote_tag",
            Response::Activity(_) => "activity",
            Response::Compare(_) => "compare",
            Response::SourceCommitDetail(_) => "source_commit_detail",
            Response::SearchReviewers(_) => "search_reviewers",
            Response::LoadSettings(_) => "load_settings",
            Response::SaveSettings(_) => "save_settings",
            Response::RememberBranchSelection(_) => "remember_branch_selection",
            Response::RememberLocalRepositoryPath(_) => "remember_local_repository_path",
            Response::Inspect(_) => "inspect",
            Response::Create(_) => "create",
            Response::ReleaseRepository(_) => "release_repository",
            Response::SignOut(_) => "sign_out",
        }
    }

    /// 按 action 名把 envelope 的 `data` 确定性地解码为具体响应类型。
    pub fn decode_data(
        action: &str,
        data: &Value,
    ) -> Result<Response, serde_json::Error> {
        Ok(match action {
            "describe_repository" => Response::DescribeRepository(from_data(data)?),
            "connect_repository" => Response::ConnectRepository(from_data(data)?),
            "connect_saved_repository" => Response::ConnectSavedRepository(from_data(data)?),
            "save_repository_credential" => {
                Response::SaveRepositoryCredential(from_data(data)?)
            }
            "load_branches" => Response::LoadBranches(from_data(data)?),
            "fetch_remote" => Response::FetchRemote(from_data(data)?),
            "list_origin_branches" => Response::ListOriginBranches(from_data(data)?),
            "list_branch_tags" => Response::ListBranchTags(from_data(data)?),
            "reachable_tags" => Response::ReachableTags(from_data(data)?),
            "tag_branch_associations" => Response::TagBranchAssociations(from_data(data)?),
            "list_workflow_tag_runs" => Response::ListWorkflowTagRuns(from_data(data)?),
            "workflow_run_approvals" => Response::WorkflowRunApprovals(from_data(data)?),
            "workflow_run_jobs" => Response::WorkflowRunJobs(from_data(data)?),
            "prepare_online_tag" => Response::PrepareOnlineTag(from_data(data)?),
            "suggest_tag_name" => Response::SuggestTagName(from_data(data)?),
            "create_remote_tag" => Response::CreateRemoteTag(from_data(data)?),
            "activity" => Response::Activity(from_data(data)?),
            "compare" => Response::Compare(from_data(data)?),
            "source_commit_detail" => Response::SourceCommitDetail(from_data(data)?),
            "search_reviewers" => Response::SearchReviewers(from_data(data)?),
            "load_settings" => Response::LoadSettings(from_data(data)?),
            "save_settings" => Response::SaveSettings(from_data(data)?),
            "remember_branch_selection" => {
                Response::RememberBranchSelection(from_data(data)?)
            }
            "remember_local_repository_path" => {
                Response::RememberLocalRepositoryPath(from_data(data)?)
            }
            "inspect" => Response::Inspect(from_data(data)?),
            "create" => Response::Create(from_data(data)?),
            "release_repository" => Response::ReleaseRepository(from_data(data)?),
            "sign_out" => Response::SignOut(from_data(data)?),
            other => {
                return Err(serde::de::Error::custom(format!(
                    "unknown action: {other}"
                )))
            }
        })
    }
}

fn from_data<T: serde::de::DeserializeOwned>(data: &Value) -> Result<T, serde_json::Error> {
    // data 为 null 时按空对象处理，保持与 Python 端 `data: null` 的兼容。
    match data {
        Value::Null => serde_json::from_value(Value::Object(Default::default())),
        other => serde_json::from_value(other.clone()),
    }
}
