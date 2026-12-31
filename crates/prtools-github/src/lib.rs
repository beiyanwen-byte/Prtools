//! Prtools Rust 重写 L1：有界 GitHub API 客户端。
//!
//! 语义权威：`prtools/app/github_api.py`（13 个公开业务方法、上限、固定错误码
//! 映射、workflow_run_jobs 时间字段校验、分页 Link 解析、`redact_text`）。
//!
//! 结构：
//! - [`api::GitHubAPI`]：token + 可注入 base_url（mock/测试）+ 可注入
//!   [`transport::Transport`]；13 个同步阻塞方法；
//! - [`error::ApiError`]：`prtools_proto::ErrorCode` + 固定文案 + HTTP 语义状态码
//!   （对齐 Python `APIError`）；
//! - [`testing`]：不联网的内存 FakeTransport（Python 测试 patch `_opener`/`_get`
//!   的等价物，亦供后续 lane 的 FX-3 复用）。
//!
//! 与 Python 版的受控差异（均记录于 crate 文档/README）：
//! 1. API origin 可注入（Python 硬编码 `api.github.com`）：请求与分页 Link 的
//!    来源校验改为「必须与注入 origin 一致」；`_pr_summary` 对 `github.com` 的
//!    校验保持硬编码（Python 同）。
//! 2. 输出为 `serde_json::Value`（对齐 Python dict 形态，供 IPC 层直接序列化）。
//! 3. Python `int` 无界；Rust 侧 id/页码等为 `i64`，超出 `i64` 的值按
//!    `github_invalid_response`/参数校验拒绝（更严格的安全方向）。
//! 4. TLS 证书失败分类采用保守文本匹配（design §2-Q6-4 的兜底策略；S3 spike
//!    后可精化），证书校验永不关闭。
//! 5. 模块级 device-flow（`begin_device_flow`/`poll_device_flow`/`refresh_token`）
//!    不在桌面 IPC 契约内（属旧网页接口），不移植。协调者裁决（L4 前置）：
//!    `verify_identity` / `repository_metadata` 归入 [`GitHubAPI`]（connect 流程
//!    需要），`build_default_title/body` 归入 [`defaults`]（compare 流程需要）。

pub mod api;
pub mod defaults;
pub mod error;
pub mod testing;
pub mod transport;
pub mod url;
pub mod validate;

pub use api::GitHubAPI;
pub use defaults::{build_default_body, build_default_title};
pub use error::ApiError;
pub use transport::{HttpTransport, Transport, TransportFailure, TransportRequest, TransportSuccess};

/// GitHub REST API 版本头（github_api.py:25）。
pub const API_VERSION: &str = "2022-11-28";
/// 每页条数上限（github_api.py:26）。
pub const PAGE_SIZE: i64 = 100;
/// 最大翻页数（github_api.py:27）。
pub const MAX_PAGES: i64 = 20;
/// 单响应体积上限：2 MiB（github_api.py:28）。
pub const MAX_RESPONSE_BYTES: usize = 2 * 1024 * 1024;
/// 单个 patch 体积上限（github_api.py:29）。
pub const MAX_PATCH_BYTES: usize = 200_000;
/// compare 文件数上限（github_api.py:30）。
pub const MAX_FILES: usize = 300;
/// compare 提交数上限（github_api.py:31）。
pub const MAX_COMMITS: usize = 250;
/// 单次操作总时限（秒）（github_api.py:32）。
pub const MAX_OPERATION_SECONDS: u64 = 60;
