//! 错误码与后端错误类型。
//!
//! 错误码全集来自对以下三个文件的逐个 grep（枚举全部 `DesktopBackendError(...)` /
//! `APIError(...)` 字符串字面量及错误码集合字面量）：
//! - `prtools/app/desktop_backend.py`
//! - `prtools/app/github_api.py`
//! - `prtools/app/desktop_worker.py`
//!
//! 已知但不入本枚举的相邻字符串（见 README 偏离说明）：
//! - `credential_read_warning`（desktop_backend.py:493）是成功标志，不是错误码；
//! - `wsl_backend_unavailable`（desktop_client.py:82,85,108）仅存在于 GUI 端
//!   desktop_client.py，不属于上述三个授权来源文件；
//! - `runtime_log.py` / `server.py` 中的类别属于旧网页接口，不在桌面 IPC 契约内。

use std::fmt;

/// 全部桌面 IPC 后端错误码。
///
/// 序列化统一 snake_case（`#[serde(rename_all = "snake_case")]`），
/// 与 Python 端 `error.code` 字符串逐一对应；每个变体注释其来源 `文件:行`。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ErrorCode {
    /// desktop_backend.py:1078,1263,1499,1504,1531,1574; desktop_worker.py:16,22,48,54,121; github_api.py:574,620,689
    InvalidRequest,
    /// desktop_worker.py:99
    NotFound,
    /// desktop_worker.py:111; desktop_client.py:167（同名码，来源经 IPC 透传）
    RequestTooLarge,
    /// desktop_worker.py:126
    InternalError,
    /// desktop_worker.py:131; desktop_backend.py:1378,1678
    ResponseTooLarge,
    /// desktop_backend.py:99（另见 1315,1490,1508,1510,1582,1660,1717,1736 的比较点）
    GitRefsUnavailable,
    /// desktop_backend.py:166,176,223
    UnsupportedRemote,
    /// desktop_backend.py:206
    GitUnavailable,
    /// desktop_backend.py:214,369,371,403,405,550
    GitRepositoryInvalid,
    /// desktop_backend.py:238
    CredentialHelperTimeout,
    /// desktop_backend.py:240
    CredentialHelperUnavailable,
    /// desktop_backend.py:242,251
    CredentialMissing,
    /// desktop_backend.py:60,410,464,505,512,577
    RepositoryChanged,
    /// desktop_backend.py:424
    CredentialInvalid,
    /// desktop_backend.py:518,534
    CredentialStoreUnavailable,
    /// desktop_backend.py:529,539,567,1944; github_api.py:497
    GithubAuthRequired,
    /// desktop_backend.py:716,1804
    TagWorkflowUnavailable,
    /// desktop_backend.py:835,1100
    GitFetchFailed,
    /// desktop_backend.py:1097
    GitRefCaseConflict,
    /// desktop_backend.py:1100
    GitSyncFailed,
    /// desktop_backend.py:1130,1955,1983,2038
    FetchRequired,
    /// desktop_backend.py:1143,1895
    TagSyncFailed,
    /// desktop_backend.py:1161,1166,1170
    CommitLogInvalid,
    /// desktop_backend.py:1196
    CommitUnverified,
    /// desktop_backend.py:1311,1501
    SnapshotChanged,
    /// desktop_backend.py:1320
    HistoryUnavailable,
    /// desktop_backend.py:1398,1408,1416,1419
    WorkflowTagsUnavailable,
    /// desktop_backend.py:1516,1585,1664,1720,1739
    WorkflowStale,
    /// desktop_backend.py:1520,1713,1732
    WorkflowUnverified,
    /// desktop_backend.py:1767,1797,1859,1869
    TagSuggestionUnavailable,
    /// desktop_backend.py:1810,1828,1893,1938,1962,2043
    BranchUnverified,
    /// desktop_backend.py:2077（save_settings 的仓库一致性门槛）
    RepositoryUnverified,
    /// desktop_backend.py:1879,2153
    ConfirmationRequired,
    /// desktop_backend.py:1901,1940; github_api.py:750
    InvalidTag,
    /// desktop_backend.py:1964; github_api.py:720,786,939
    InvalidBranch,
    /// desktop_backend.py:1995; github_api.py:889
    InvalidQuery,
    /// desktop_backend.py:2045,2058,2062,2071,2097
    PreferencesInvalid,
    /// preferences_store.py:71（重复键拒绝）
    PreferencesDuplicateKey,
    /// preferences_store.py:115（secret 字段拒绝）
    PreferencesSecretField,
    /// preferences_store.py:322（严格 JSON 解析失败）
    PreferencesMalformed,
    /// preferences_store.py:307（读取失败）
    PreferencesUnreadable,
    /// preferences_store.py:472（保存失败）
    PreferencesSaveFailed,
    /// preferences_store.py:463（保存期间外部修改冲突）
    PreferencesConflict,
    /// preferences_store.py:302,341（缺少公开 client ID）
    GithubAppUnconfigured,
    /// preferences_store.py:151（client ID 语法非法）
    GithubAppClientIdInvalid,
    /// desktop_backend.py:2073,2177,2239
    ContentContainsSecret,
    /// desktop_backend.py:2139,2145,2159,2193,2197,2235
    ComparisonStale,
    /// desktop_backend.py:2161,2236
    InspectionRequired,
    /// desktop_backend.py:2166; github_api.py:1002
    NoChanges,
    /// desktop_backend.py:2170,2175,2237
    ReviewersUnverified,
    /// desktop_backend.py:2186,2238
    ReviewerValidationFailed,
    /// desktop_backend.py:2240,2242; github_api.py:216,219,777,1016
    GithubWriteUncertain,
    /// desktop_backend.py:1308,1325,1890,1899,1914,2205; github_api.py:805,811,831,1000
    BranchChanged,
    /// github_api.py:727; desktop_backend.py:1920,2205
    BranchNotFound,
    /// github_api.py:790,821,998; desktop_backend.py:2205
    ComparisonIncomplete,
    /// github_api.py:167
    GithubResponseTooLarge,
    /// github_api.py:171,240,247,261,263,266,269,272,274,300,316,340,345,522,537,545,556,563,585,589,627,630,693,698,704,710,733,743,762,794,836,843,847,862,918,946,981
    GithubInvalidResponse,
    /// github_api.py:201,313; desktop_backend.py:60,2215,2222
    GithubAuthFailed,
    /// github_api.py:203
    GithubRateLimit,
    /// github_api.py:206
    GithubSsoRequired,
    /// github_api.py:206
    GithubAccessDenied,
    /// github_api.py:212
    GithubPrConflict,
    /// github_api.py:214
    GithubPrRejected,
    /// github_api.py:217,362
    GithubApiError,
    /// github_api.py:222
    GithubTlsVerificationFailed,
    /// github_api.py:224
    GithubUnavailable,
    /// github_api.py:309
    GithubAuthDenied,
    /// github_api.py:311
    GithubAuthExpired,
    /// github_api.py:324,342
    RefreshRejected,
    /// github_api.py:355
    GithubIdentityFailed,
    /// github_api.py:392,396
    InvalidRepository,
    /// github_api.py:460,463,469,477,488
    PaginationInvalid,
    /// github_api.py:505
    GithubOperationTimeout,
    /// github_api.py:512
    InvalidPage,
    /// github_api.py:582
    WorkflowUnavailable,
    /// github_api.py:761,771
    TagExists,
    /// github_api.py:891
    InvalidCursor,
    /// github_api.py:924
    InvalidAttempt,
    /// github_api.py:987
    InvalidContent,
    /// github_api.py:989,992
    InvalidReviewers,
}

impl Default for ErrorCode {
    /// `internal_error` 是 Python worker 的兜底码（desktop_worker.py:126）。
    fn default() -> Self {
        ErrorCode::InternalError
    }
}

impl ErrorCode {
    /// 每个错误码的默认静态文案（与 Python 端典型默认文案对齐；后端可覆盖）。
    pub fn default_message(self) -> &'static str {
        match self {
            ErrorCode::InvalidRequest => "The desktop request is invalid.",
            ErrorCode::NotFound => "The requested desktop action is not available.",
            ErrorCode::RequestTooLarge => "The desktop request is too large.",
            ErrorCode::InternalError => "The desktop backend operation failed.",
            ErrorCode::ResponseTooLarge => "The desktop response is too large to display.",
            ErrorCode::GitRefsUnavailable => {
                "Git could not safely read or update the tracking references."
            }
            ErrorCode::UnsupportedRemote => {
                "The selected GitHub remote is not a valid repository URL."
            }
            ErrorCode::GitUnavailable => "Git could not read the selected repository.",
            ErrorCode::GitRepositoryInvalid => {
                "The selected folder is not a usable Git repository."
            }
            ErrorCode::CredentialHelperTimeout => {
                "Git credential lookup timed out; configure a noninteractive Git credential helper."
            }
            ErrorCode::CredentialHelperUnavailable => "Git credential lookup is unavailable.",
            ErrorCode::CredentialMissing => {
                "No noninteractive GitHub HTTPS credential was returned by Git."
            }
            ErrorCode::RepositoryChanged => "Repository origin changed; reconnect.",
            ErrorCode::CredentialInvalid => "Enter a valid GitHub token.",
            ErrorCode::CredentialStoreUnavailable => "The credential store is unavailable.",
            ErrorCode::GithubAuthRequired => {
                "Connect a local GitHub repository before online actions."
            }
            ErrorCode::TagWorkflowUnavailable => {
                "No unambiguous supported Tag workflow for this branch."
            }
            ErrorCode::GitFetchFailed => "Git could not fetch from origin with this credential.",
            ErrorCode::GitRefCaseConflict => "Git reported a reference case conflict.",
            ErrorCode::GitSyncFailed => "Git could not synchronize with origin.",
            ErrorCode::FetchRequired => "Fetch remote branches before this action.",
            ErrorCode::TagSyncFailed => "Could not safely synchronize origin tags.",
            ErrorCode::CommitLogInvalid => "Git returned an invalid source commit list.",
            ErrorCode::CommitUnverified => {
                "Select a commit from the current comparison history."
            }
            ErrorCode::SnapshotChanged => {
                "Local tracking references or history changed; reload the preview."
            }
            ErrorCode::HistoryUnavailable => "Local history cannot be checked safely.",
            ErrorCode::WorkflowTagsUnavailable => {
                "Could not read origin tags for workflow matching."
            }
            ErrorCode::WorkflowStale => "Refresh Workflow before this action.",
            ErrorCode::WorkflowUnverified => "Select a run from the current workflow results.",
            ErrorCode::TagSuggestionUnavailable => "Could not suggest a tag name.",
            ErrorCode::BranchUnverified => "Fetch origin and select a remote branch first.",
            ErrorCode::RepositoryUnverified => {
                "Connect the draft's repository before saving its reviewers."
            }
            ErrorCode::ConfirmationRequired => "Review and confirm this write before retrying.",
            ErrorCode::InvalidTag => "Enter a valid tag name.",
            ErrorCode::InvalidBranch => "Select a valid remote branch.",
            ErrorCode::InvalidQuery => "Enter a GitHub login or name to search.",
            ErrorCode::PreferencesInvalid => "The saved PR settings are invalid.",
            ErrorCode::PreferencesDuplicateKey => "Duplicate key in preferences file.",
            ErrorCode::PreferencesSecretField => "Remove credential-like content before saving.",
            ErrorCode::PreferencesMalformed => {
                "The preferences file is malformed. Fix it before sign-in."
            }
            ErrorCode::PreferencesUnreadable => "The preferences file could not be read safely.",
            ErrorCode::PreferencesSaveFailed => {
                "The preferences could not be saved safely. The existing file was not replaced."
            }
            ErrorCode::PreferencesConflict => {
                "The preferences changed while they were being saved. Reload them and try again."
            }
            ErrorCode::GithubAppUnconfigured => {
                "GitHub App sign-in is not configured. Add the public client ID to the installation preferences."
            }
            ErrorCode::GithubAppClientIdInvalid => {
                "The public GitHub App client ID is missing or invalid."
            }
            ErrorCode::ContentContainsSecret => {
                "Remove credential-like content before saving or creating."
            }
            ErrorCode::ComparisonStale => {
                "Compare the selected remote branches before inspecting PRs."
            }
            ErrorCode::InspectionRequired => {
                "Inspect for an existing PR before creating one."
            }
            ErrorCode::NoChanges => {
                "The source branch has no new commits to include in a pull request."
            }
            ErrorCode::ReviewersUnverified => {
                "Select reviewers returned by the repository-scoped search."
            }
            ErrorCode::ReviewerValidationFailed => {
                "Recheck the reviewer for this repository."
            }
            ErrorCode::GithubWriteUncertain => {
                "GitHub did not confirm the write. Inspect GitHub before retrying."
            }
            ErrorCode::BranchChanged => "A remote branch changed. Reload and compare again.",
            ErrorCode::BranchNotFound => "The selected remote branch no longer exists.",
            ErrorCode::ComparisonIncomplete => "GitHub did not return full remote commit IDs.",
            ErrorCode::GithubResponseTooLarge => {
                "GitHub returned too much data to process safely."
            }
            ErrorCode::GithubInvalidResponse => "GitHub returned an invalid response.",
            ErrorCode::GithubAuthFailed => {
                "GitHub authorization expired or was revoked; sign in again."
            }
            ErrorCode::GithubRateLimit => "GitHub API rate limit reached. Retry later.",
            ErrorCode::GithubSsoRequired => {
                "Complete organization approval or SSO for this GitHub App."
            }
            ErrorCode::GithubAccessDenied => {
                "GitHub denied access. Check app approval and repository permissions."
            }
            ErrorCode::GithubPrConflict => {
                "GitHub reported a conflicting pull request. Inspect before retrying."
            }
            ErrorCode::GithubPrRejected => {
                "GitHub rejected the pull request. Inspect before retrying."
            }
            ErrorCode::GithubApiError => "GitHub returned an API error.",
            ErrorCode::GithubTlsVerificationFailed => {
                "GitHub API certificate verification failed. Check your CA certificates or HTTPS proxy."
            }
            ErrorCode::GithubUnavailable => "Could not reach GitHub. Retry the request.",
            ErrorCode::GithubAuthDenied => "GitHub authorization was denied or cancelled.",
            ErrorCode::GithubAuthExpired => "The GitHub device code expired. Start sign-in again.",
            ErrorCode::RefreshRejected => {
                "The saved GitHub authorization cannot be refreshed. Sign in again."
            }
            ErrorCode::GithubIdentityFailed => {
                "GitHub did not return a valid account identity."
            }
            ErrorCode::InvalidRepository => "Select a repository returned by GitHub.",
            ErrorCode::PaginationInvalid => "GitHub returned an invalid pagination link.",
            ErrorCode::GithubOperationTimeout => {
                "The GitHub operation took too long. Retry from the current selection."
            }
            ErrorCode::InvalidPage => "The requested page is invalid.",
            ErrorCode::WorkflowUnavailable => {
                "Workflow not found or Actions access is unavailable."
            }
            ErrorCode::TagExists => "A tag with that name already exists on GitHub.",
            ErrorCode::InvalidCursor => "The reviewer page is invalid.",
            ErrorCode::InvalidAttempt => "The pull request number is invalid.",
            ErrorCode::InvalidContent => {
                "Enter a title up to 256 characters and a description up to 60000 characters."
            }
            ErrorCode::InvalidReviewers => "The reviewer selection is invalid.",
        }
    }
}

impl fmt::Display for ErrorCode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.wire_name())
    }
}

impl ErrorCode {
    /// 本变体在线协议中的 snake_case 字符串（与 serde rename_all 结果一致，
    /// 由测试 `error_code_wire_names_are_snake_case` 逐项对齐保障）。
    pub fn wire_name(self) -> &'static str {
        match self {
            ErrorCode::InvalidRequest => "invalid_request",
            ErrorCode::NotFound => "not_found",
            ErrorCode::RequestTooLarge => "request_too_large",
            ErrorCode::InternalError => "internal_error",
            ErrorCode::ResponseTooLarge => "response_too_large",
            ErrorCode::GitRefsUnavailable => "git_refs_unavailable",
            ErrorCode::UnsupportedRemote => "unsupported_remote",
            ErrorCode::GitUnavailable => "git_unavailable",
            ErrorCode::GitRepositoryInvalid => "git_repository_invalid",
            ErrorCode::CredentialHelperTimeout => "credential_helper_timeout",
            ErrorCode::CredentialHelperUnavailable => "credential_helper_unavailable",
            ErrorCode::CredentialMissing => "credential_missing",
            ErrorCode::RepositoryChanged => "repository_changed",
            ErrorCode::CredentialInvalid => "credential_invalid",
            ErrorCode::CredentialStoreUnavailable => "credential_store_unavailable",
            ErrorCode::GithubAuthRequired => "github_auth_required",
            ErrorCode::TagWorkflowUnavailable => "tag_workflow_unavailable",
            ErrorCode::GitFetchFailed => "git_fetch_failed",
            ErrorCode::GitRefCaseConflict => "git_ref_case_conflict",
            ErrorCode::GitSyncFailed => "git_sync_failed",
            ErrorCode::FetchRequired => "fetch_required",
            ErrorCode::TagSyncFailed => "tag_sync_failed",
            ErrorCode::CommitLogInvalid => "commit_log_invalid",
            ErrorCode::CommitUnverified => "commit_unverified",
            ErrorCode::SnapshotChanged => "snapshot_changed",
            ErrorCode::HistoryUnavailable => "history_unavailable",
            ErrorCode::WorkflowTagsUnavailable => "workflow_tags_unavailable",
            ErrorCode::WorkflowStale => "workflow_stale",
            ErrorCode::WorkflowUnverified => "workflow_unverified",
            ErrorCode::TagSuggestionUnavailable => "tag_suggestion_unavailable",
            ErrorCode::BranchUnverified => "branch_unverified",
            ErrorCode::RepositoryUnverified => "repository_unverified",
            ErrorCode::ConfirmationRequired => "confirmation_required",
            ErrorCode::InvalidTag => "invalid_tag",
            ErrorCode::InvalidBranch => "invalid_branch",
            ErrorCode::InvalidQuery => "invalid_query",
            ErrorCode::PreferencesInvalid => "preferences_invalid",
            ErrorCode::ContentContainsSecret => "content_contains_secret",
            ErrorCode::ComparisonStale => "comparison_stale",
            ErrorCode::InspectionRequired => "inspection_required",
            ErrorCode::NoChanges => "no_changes",
            ErrorCode::ReviewersUnverified => "reviewers_unverified",
            ErrorCode::ReviewerValidationFailed => "reviewer_validation_failed",
            ErrorCode::GithubWriteUncertain => "github_write_uncertain",
            ErrorCode::BranchChanged => "branch_changed",
            ErrorCode::BranchNotFound => "branch_not_found",
            ErrorCode::ComparisonIncomplete => "comparison_incomplete",
            ErrorCode::GithubResponseTooLarge => "github_response_too_large",
            ErrorCode::GithubInvalidResponse => "github_invalid_response",
            ErrorCode::GithubAuthFailed => "github_auth_failed",
            ErrorCode::GithubRateLimit => "github_rate_limit",
            ErrorCode::GithubSsoRequired => "github_sso_required",
            ErrorCode::GithubAccessDenied => "github_access_denied",
            ErrorCode::GithubPrConflict => "github_pr_conflict",
            ErrorCode::GithubPrRejected => "github_pr_rejected",
            ErrorCode::GithubApiError => "github_api_error",
            ErrorCode::GithubTlsVerificationFailed => "github_tls_verification_failed",
            ErrorCode::GithubUnavailable => "github_unavailable",
            ErrorCode::GithubAuthDenied => "github_auth_denied",
            ErrorCode::GithubAuthExpired => "github_auth_expired",
            ErrorCode::RefreshRejected => "refresh_rejected",
            ErrorCode::GithubIdentityFailed => "github_identity_failed",
            ErrorCode::InvalidRepository => "invalid_repository",
            ErrorCode::PaginationInvalid => "pagination_invalid",
            ErrorCode::GithubOperationTimeout => "github_operation_timeout",
            ErrorCode::InvalidPage => "invalid_page",
            ErrorCode::WorkflowUnavailable => "workflow_unavailable",
            ErrorCode::TagExists => "tag_exists",
            ErrorCode::InvalidCursor => "invalid_cursor",
            ErrorCode::InvalidAttempt => "invalid_attempt",
            ErrorCode::InvalidContent => "invalid_content",
            ErrorCode::InvalidReviewers => "invalid_reviewers",
            ErrorCode::PreferencesDuplicateKey => "preferences_duplicate_key",
            ErrorCode::PreferencesSecretField => "preferences_secret_field",
            ErrorCode::PreferencesMalformed => "preferences_malformed",
            ErrorCode::PreferencesUnreadable => "preferences_unreadable",
            ErrorCode::PreferencesSaveFailed => "preferences_save_failed",
            ErrorCode::PreferencesConflict => "preferences_conflict",
            ErrorCode::GithubAppUnconfigured => "github_app_unconfigured",
            ErrorCode::GithubAppClientIdInvalid => "github_app_client_id_invalid",
        }
    }
}

/// 后端错误：类型化 `code` + 静态文案。
///
/// 约束：`code` 只能是 [`ErrorCode`] 变体（禁止裸字符串构造）；
/// 文案为 `String`（L4 起支持转发运行时生成的固定安全文案），
/// 默认取 [`ErrorCode::default_message`]。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BackendError {
    pub code: ErrorCode,
    pub message: String,
}

impl BackendError {
    /// 用该错误码的默认静态文案构造。
    pub fn new(code: ErrorCode) -> Self {
        Self {
            code,
            message: String::from(code.default_message()),
        }
    }

    /// 用错误码 + 自定义静态文案构造。
    pub fn with_message(code: ErrorCode, message: &'static str) -> Self {
        Self {
            code,
            message: String::from(message),
        }
    }

    /// 用错误码 + 运行时生成的固定安全文案构造。
    ///
    /// L4 backend 需要转发 `CredentialStorageError` / `ApiError` /
    /// `PreferencesError` 的消息（Python `DesktopBackendError(code, str(error))`）；
    /// 这些消息本身已是固定安全文案（不含凭据/路径），仅生命周期非 'static。
    pub fn with_dynamic(code: ErrorCode, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }
}

impl fmt::Display for BackendError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.code, self.message)
    }
}

impl std::error::Error for BackendError {}

impl From<ErrorCode> for BackendError {
    fn from(code: ErrorCode) -> Self {
        BackendError::new(code)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 全部 79 个变体：snake_case 序列化名与来源抽查（完整逐行来源见变体注释）。
    #[test]
    fn error_code_wire_names_are_snake_case() {
        let cases: &[(ErrorCode, &str)] = &[
            (ErrorCode::InvalidRequest, "invalid_request"),
            (ErrorCode::NotFound, "not_found"),
            (ErrorCode::RequestTooLarge, "request_too_large"),
            (ErrorCode::InternalError, "internal_error"),
            (ErrorCode::ResponseTooLarge, "response_too_large"),
            (ErrorCode::GitRefsUnavailable, "git_refs_unavailable"),
            (ErrorCode::UnsupportedRemote, "unsupported_remote"),
            (ErrorCode::GitUnavailable, "git_unavailable"),
            (ErrorCode::GitRepositoryInvalid, "git_repository_invalid"),
            (ErrorCode::CredentialHelperTimeout, "credential_helper_timeout"),
            (
                ErrorCode::CredentialHelperUnavailable,
                "credential_helper_unavailable",
            ),
            (ErrorCode::CredentialMissing, "credential_missing"),
            (ErrorCode::RepositoryChanged, "repository_changed"),
            (ErrorCode::CredentialInvalid, "credential_invalid"),
            (
                ErrorCode::CredentialStoreUnavailable,
                "credential_store_unavailable",
            ),
            (ErrorCode::GithubAuthRequired, "github_auth_required"),
            (ErrorCode::TagWorkflowUnavailable, "tag_workflow_unavailable"),
            (ErrorCode::GitFetchFailed, "git_fetch_failed"),
            (ErrorCode::GitRefCaseConflict, "git_ref_case_conflict"),
            (ErrorCode::GitSyncFailed, "git_sync_failed"),
            (ErrorCode::FetchRequired, "fetch_required"),
            (ErrorCode::TagSyncFailed, "tag_sync_failed"),
            (ErrorCode::CommitLogInvalid, "commit_log_invalid"),
            (ErrorCode::CommitUnverified, "commit_unverified"),
            (ErrorCode::SnapshotChanged, "snapshot_changed"),
            (ErrorCode::HistoryUnavailable, "history_unavailable"),
            (
                ErrorCode::WorkflowTagsUnavailable,
                "workflow_tags_unavailable",
            ),
            (ErrorCode::WorkflowStale, "workflow_stale"),
            (ErrorCode::WorkflowUnverified, "workflow_unverified"),
            (
                ErrorCode::TagSuggestionUnavailable,
                "tag_suggestion_unavailable",
            ),
            (ErrorCode::BranchUnverified, "branch_unverified"),
            (ErrorCode::RepositoryUnverified, "repository_unverified"),
            (ErrorCode::ConfirmationRequired, "confirmation_required"),
            (ErrorCode::InvalidTag, "invalid_tag"),
            (ErrorCode::InvalidBranch, "invalid_branch"),
            (ErrorCode::InvalidQuery, "invalid_query"),
            (ErrorCode::PreferencesInvalid, "preferences_invalid"),
            (ErrorCode::PreferencesDuplicateKey, "preferences_duplicate_key"),
            (ErrorCode::PreferencesSecretField, "preferences_secret_field"),
            (ErrorCode::PreferencesMalformed, "preferences_malformed"),
            (ErrorCode::PreferencesUnreadable, "preferences_unreadable"),
            (ErrorCode::PreferencesSaveFailed, "preferences_save_failed"),
            (ErrorCode::PreferencesConflict, "preferences_conflict"),
            (ErrorCode::GithubAppUnconfigured, "github_app_unconfigured"),
            (
                ErrorCode::GithubAppClientIdInvalid,
                "github_app_client_id_invalid",
            ),
            (ErrorCode::ContentContainsSecret, "content_contains_secret"),
            (ErrorCode::ComparisonStale, "comparison_stale"),
            (ErrorCode::InspectionRequired, "inspection_required"),
            (ErrorCode::NoChanges, "no_changes"),
            (ErrorCode::ReviewersUnverified, "reviewers_unverified"),
            (
                ErrorCode::ReviewerValidationFailed,
                "reviewer_validation_failed",
            ),
            (ErrorCode::GithubWriteUncertain, "github_write_uncertain"),
            (ErrorCode::BranchChanged, "branch_changed"),
            (ErrorCode::BranchNotFound, "branch_not_found"),
            (ErrorCode::ComparisonIncomplete, "comparison_incomplete"),
            (
                ErrorCode::GithubResponseTooLarge,
                "github_response_too_large",
            ),
            (ErrorCode::GithubInvalidResponse, "github_invalid_response"),
            (ErrorCode::GithubAuthFailed, "github_auth_failed"),
            (ErrorCode::GithubRateLimit, "github_rate_limit"),
            (ErrorCode::GithubSsoRequired, "github_sso_required"),
            (ErrorCode::GithubAccessDenied, "github_access_denied"),
            (ErrorCode::GithubPrConflict, "github_pr_conflict"),
            (ErrorCode::GithubPrRejected, "github_pr_rejected"),
            (ErrorCode::GithubApiError, "github_api_error"),
            (
                ErrorCode::GithubTlsVerificationFailed,
                "github_tls_verification_failed",
            ),
            (ErrorCode::GithubUnavailable, "github_unavailable"),
            (ErrorCode::GithubAuthDenied, "github_auth_denied"),
            (ErrorCode::GithubAuthExpired, "github_auth_expired"),
            (ErrorCode::RefreshRejected, "refresh_rejected"),
            (ErrorCode::GithubIdentityFailed, "github_identity_failed"),
            (ErrorCode::InvalidRepository, "invalid_repository"),
            (ErrorCode::PaginationInvalid, "pagination_invalid"),
            (
                ErrorCode::GithubOperationTimeout,
                "github_operation_timeout",
            ),
            (ErrorCode::InvalidPage, "invalid_page"),
            (ErrorCode::WorkflowUnavailable, "workflow_unavailable"),
            (ErrorCode::TagExists, "tag_exists"),
            (ErrorCode::InvalidCursor, "invalid_cursor"),
            (ErrorCode::InvalidAttempt, "invalid_attempt"),
            (ErrorCode::InvalidContent, "invalid_content"),
            (ErrorCode::InvalidReviewers, "invalid_reviewers"),
        ];
        assert_eq!(cases.len(), 80, "错误码变体总数应为 80");
        for (code, expected) in cases {
            let encoded = serde_json::to_string(code).expect("serialize");
            assert_eq!(encoded, format!("\"{expected}\""), "wire name of {code:?}");
            let decoded: ErrorCode =
                serde_json::from_str(&encoded).expect("deserialize snake_case name");
            assert_eq!(&decoded, code, "round-trip of {expected}");
            // wire_name 手写映射必须与 serde rename_all 结果逐项一致
            assert_eq!(code.wire_name(), *expected, "wire_name of {code:?}");
        }
    }

    #[test]
    fn backend_error_uses_typed_code_and_static_message() {
        let err = BackendError::new(ErrorCode::InvalidRequest);
        assert_eq!(err.code, ErrorCode::InvalidRequest);
        assert_eq!(err.message, "The desktop request is invalid.");
        let custom = BackendError::with_message(
            ErrorCode::InvalidRequest,
            "include_tags must be a boolean.",
        );
        assert_eq!(custom.message, "include_tags must be a boolean.");
        let from_code: BackendError = ErrorCode::NotFound.into();
        assert_eq!(from_code.code, ErrorCode::NotFound);
        // Display 含 wire 名
        let text = format!("{err}");
        assert!(text.starts_with("invalid_request:"), "display = {text}");
    }
}
