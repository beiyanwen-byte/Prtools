//! Prtools Rust 重写 L2：无状态 Git 能力层。
//!
//! 语义权威：`prtools/app/desktop_backend.py`（逐条复用 Python 版的 git 命令行与
//! 参数，design §2-Q5）；WSL 路由对齐 `prtools/app/desktop_client.py` 的 `_command` /
//! `_wsl_path` / `_windows_path_in_wsl`。
//!
//! 模块：
//! - [`git`]：[`git::GitRunner`]——系统 git 子进程硬化封装（argv 直传无 shell、
//!   env 清洗 + 注入、超时杀进程、Windows `CREATE_NO_WINDOW`、stderr 永不外泄）；
//! - [`refs`]：ref 名校验（`_ref_name_valid`）、for-each-ref 解析（`_parse_refs`）、
//!   checkout 身份指纹（`_checkout_identity`）；
//! - [`fetch`]：staged sync（`_staged_sync`：refspecs + origin-tags + prune 隔离 +
//!   原子更新）、`_fetch_output`、ref 更新机制（`_update_refs`/`_symbolic_target`/
//!   `_check_stage_path`）；
//! - [`origin`]：origin 校验/解析（`_repository_from_remote`）+ 脱敏 display url；
//! - [`remote`]：`list_origin_branches`（ls-remote --heads + 解析 + 排序）；
//! - [`tags`]：`origin_tag_targets`（peeled 解析）、`workflow_files`、
//!   `reachable_tags`（--merged + 5 上限 + snapshot 失效）、`_tag_rows`/`_object_types`；
//! - [`wsl`]：路由纯函数（Windows 路径 → wsl.exe argv；发行版不匹配 →
//!   `wsl_backend_unavailable`）。
//!
//! 边界（design §3.2）：本 crate 只提供**无状态** Git 能力；有状态会话编排
//! （`_check_checkout`、缓存/快照、freeze 标志、`_observed`、evidence/shallow、
//! 响应截断 `_bounded_prefix`/`response_too_large`、活动记录、凭据存储）属于
//! backend / secure lane，不在本 crate。
//!
//! 与 Python 版的受控差异（全部记录，方向以等价为准）：
//! 1. `_check_checkout` 及其触发的会话失效逻辑不移植；调用方（backend）需在
//!    `staged_sync` / `list_origin_branches` / `origin_tag_targets` /
//!    `reachable_tags` 前后自行执行 checkout 复核。
//! 2. `TagRow.created_at`（带时区 ISO 字符串）不移植：std 无时区库（L0 README
//!    已记录 chrono 待 L6 决策）；`created_epoch` 完整移植。
//! 3. Python `str.casefold()` 用 `str::to_lowercase()` 替代（分支排序/大小写冲突、
//!    查询匹配）：ASCII 名称行为一致；Unicode 特殊字符（如 ß→ss）存在边缘差异。
//! 4. checkout 身份指纹的 `(st_dev, st_ino)`：Unix 用 `MetadataExt` 精确对齐；
//!    Windows 无 std 文件索引 API（winapi 为禁止依赖），降级为 `(0, 0)`——
//!    Windows 上「同路径目录被替换」场景的 `repository_changed` 检测被削弱
//!    （其余仍靠路径解析 + rev-parse 输出比较）。
//! 5. `_require_direct_destination` 的非严格 `Path.resolve()` 用逐组件
//!    symlink 行走替代（等价判定：common_dir 已规范化时，路径含 symlink ⟺
//!    resolve != path）。
//! 6. hooks 临时目录手写 RAII（tempfile 仅 dev 依赖）：显式 `finish()` 传播清理
//!    错误（对齐 Python `TemporaryDirectory.__exit__`），Drop 兜底尽力删除。
//! 7. staged sync nonce 用 `RandomState` 哈希（pid+纳秒+进程内计数器）替代
//!    uuid4：非加密随机，但碰撞后果仅为同步中止（fail-safe）。
//! 8. WSL argv 的 WSL 内启动命令参数化（Rust 重写无 `python3 -u`，worker 为原生
//!    二进制）；`wslpath` 子进程拆为纯 argv 构造 + 输出校验两个函数。
//! 9. `local_object_reads_safe` 无会话缓存（Python 每次调用可能多跑一次
//!    `git version`），且 spawn 失败时返回 false 而非抛错——本 crate 内调用方
//!    对两种情形的处理结果与 Python 的 try/except 相同。
//! 10. `wsl_backend_unavailable` 不在 `prtools_proto::ErrorCode`（GUI 端专属，
//!     见 proto README 偏离说明）：[`wsl`] 用独立错误类型携带该固定码。
//! 11. `GitRunner::with_git_binary` 提供测试注入点（默认 `"git"`，行为不变；
//!     亦为 design 提到的 FX-6 子进程桩预留）。
//! 12. `reachable_tags` 总是校验 sha 为当前分支头（Python 在 `_freeze_branches`
//!     时跳过该校验；freeze 属会话状态，由 backend 决定是否调用本函数）。
//! 13. `splitlines()` 的等价物按 `\n` 切分（git 输出不含 `\r`/其他行分隔符）。
//!
//! 未移植项（属其他 lane，见 design §3.2/§4）：`_commit_log`、`_verify_graph`、
//! `_object_evidence`/`_local_context`（evidence/shallow）、`_lookup_associations`、
//! `tag_branch_associations`、`list_workflow_tag_runs`、`list_branch_tags`、
//! `fetch_remote`/`fetch_remote_tags` 编排、`connect_repository`/`describe_repository`
//! 会话封装、`_credential_for_https_url`（L3 secure）。

pub mod fetch;
pub mod git;
pub mod origin;
pub mod refs;
pub mod remote;
pub mod tags;
pub mod wsl;

use prtools_proto::BackendError;

/// `_ref_error()`（desktop_backend.py:98-99）：ref 读写安全的固定错误。
///
/// L4 backend 的 `_observe` 回退路径与关联上下文校验需要构造同款错误，故公开。
pub fn ref_error() -> BackendError {
    BackendError::with_message(
        prtools_proto::ErrorCode::GitRefsUnavailable,
        "Git could not safely read or update the tracking references.",
    )
}

// 以下构造器携带 Python 端的精确固定文案（部分与 `ErrorCode::default_message`
// 不同，逐字对齐 desktop_backend.py 的调用点）。

pub fn branch_changed_error() -> BackendError {
    BackendError::with_message(
        prtools_proto::ErrorCode::BranchChanged,
        "Refresh the branch list before checking history.",
    )
}

pub fn snapshot_changed_error() -> BackendError {
    BackendError::with_message(
        prtools_proto::ErrorCode::SnapshotChanged,
        "Local tracking references or history changed; reload the preview.",
    )
}

pub fn fetch_failed_error() -> BackendError {
    BackendError::with_message(
        prtools_proto::ErrorCode::GitFetchFailed,
        "Git could not fetch from origin with this credential.",
    )
}

pub fn workflow_tags_unavailable_error() -> BackendError {
    BackendError::with_message(
        prtools_proto::ErrorCode::WorkflowTagsUnavailable,
        "Could not read origin tags for workflow matching.",
    )
}

pub fn invalid_tag_listing_error() -> BackendError {
    BackendError::with_message(
        prtools_proto::ErrorCode::WorkflowTagsUnavailable,
        "Origin returned an invalid tag listing.",
    )
}


pub fn history_unavailable_error() -> BackendError {
    BackendError::with_message(
        prtools_proto::ErrorCode::HistoryUnavailable,
        "Local history cannot be checked safely.",
    )
}

pub fn unsupported_remote_parse_error() -> BackendError {
    BackendError::with_message(
        prtools_proto::ErrorCode::UnsupportedRemote,
        "Select a repository whose origin is a GitHub.com HTTPS or SSH remote.",
    )
}

pub fn unsupported_remote_invalid_error() -> BackendError {
    BackendError::with_message(
        prtools_proto::ErrorCode::UnsupportedRemote,
        "The selected GitHub remote is not a valid repository URL.",
    )
}

/// 把子进程输出按 `\n` 切分，语义对齐 Python `str.splitlines()`（对 `\n` 分隔的
/// git 输出等价）：空串 → 空列表；末尾单个 `\n` 不产生空行；中间空行保留。
pub(crate) fn split_lines(s: &str) -> Vec<&str> {
    if s.is_empty() {
        return Vec::new();
    }
    let mut parts: Vec<&str> = s.split('\n').collect();
    if parts.last() == Some(&"") {
        parts.pop();
    }
    parts
}

pub use fetch::{
    fetch_output, staged_sync, ManualCredential, SyncOptions, SyncResult,
};
pub use git::{GitOutput, GitRunner};
pub use origin::{repository_from_remote, RemoteInfo};
pub use refs::{BranchRow, CheckoutIdentity};
pub use remote::{list_origin_branches, OriginBranches};
pub use tags::{ReachableTags, TagRow};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn split_lines_matches_python_splitlines_for_newline_output() {
        assert_eq!(split_lines(""), Vec::<&str>::new());
        assert_eq!(split_lines("a"), vec!["a"]);
        assert_eq!(split_lines("a\n"), vec!["a"]);
        assert_eq!(split_lines("a\nb"), vec!["a", "b"]);
        assert_eq!(split_lines("a\nb\n"), vec!["a", "b"]);
        // 中间空行保留（Python splitlines 同样保留 → 调用方按各自规则处理）
        assert_eq!(split_lines("a\n\nb\n"), vec!["a", "", "b"]);
        assert_eq!(split_lines("a\n\n"), vec!["a", ""]);
    }

    #[test]
    fn ref_error_uses_fixed_message() {
        let err = ref_error();
        assert_eq!(
            err.code,
            prtools_proto::ErrorCode::GitRefsUnavailable
        );
        assert_eq!(
            err.message,
            "Git could not safely read or update the tracking references."
        );
    }
}