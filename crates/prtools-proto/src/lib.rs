//! Prtools Rust 重写 L0：桌面 JSON IPC 契约层（逐行协议）。
//!
//! 契约来源：
//! - `prtools/docs/接口文档.md` §2（28 个动作、字段、envelope）
//! - `prtools/app/desktop_backend.py`（上限常量 :49-50、错误码、encode_response）
//! - `prtools/app/desktop_worker.py`（dispatch 与错误封装 :110-131）
//! - `prtools/app/github_api.py`（GitHub 侧错误码）
//!
//! 依赖仅限 serde（derive）与 serde_json（白名单内）。

pub mod envelope;
pub mod error;
pub mod request;
pub mod response;

pub use envelope::{
    decode_envelope, decode_line, encode_line, Envelope, ErrorBody, ErrorEnvelope, ErrorMarker,
    OkEnvelope, OkMarker, MAX_REQUEST_CHARS, MAX_RESPONSE_CHARS,
};
pub use error::{BackendError, ErrorCode};
pub use request::Request;
pub use request::*;
pub use response::Response;
pub use response::*;
