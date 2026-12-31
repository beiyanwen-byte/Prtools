//! 行协议 envelope 与逐行编解码。
//!
//! wire 契约（接口文档 §2 / desktop_worker.py:110-131）：
//! - 成功：`{"ok":true,"data":...}` + '\n'
//! - 失败：`{"ok":false,"error":{"code":"...","message":"..."}}` + '\n'
//!
//! 上限常量来源：desktop_backend.py:49-50。

use crate::error::{BackendError, ErrorCode};
use crate::request::Request;
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// 请求行上限（desktop_backend.py:50）。
pub const MAX_REQUEST_CHARS: usize = 100_000;
/// 响应行上限（desktop_backend.py:49）。
pub const MAX_RESPONSE_CHARS: usize = 2_097_152;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct OkMarker;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ErrorMarker;

impl Serialize for OkMarker {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_bool(true)
    }
}

impl<'de> Deserialize<'de> for OkMarker {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        bool::deserialize(d).and_then(|b| {
            if b {
                Ok(OkMarker)
            } else {
                Err(serde::de::Error::custom("expected ok == true"))
            }
        })
    }
}

impl Serialize for ErrorMarker {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_bool(false)
    }
}

impl<'de> Deserialize<'de> for ErrorMarker {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        bool::deserialize(d).and_then(|b| {
            if !b {
                Ok(ErrorMarker)
            } else {
                Err(serde::de::Error::custom("expected ok == false"))
            }
        })
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct OkEnvelope {
    pub ok: OkMarker,
    #[serde(skip_serializing_if = "Value::is_null")]
    pub data: Value,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ErrorEnvelope {
    pub ok: ErrorMarker,
    pub error: ErrorBody,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ErrorBody {
    pub code: ErrorCode,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
}

impl ErrorBody {
    pub fn new(code: ErrorCode, message: impl Into<String>) -> Self {
        Self {
            code,
            message: Some(message.into()),
        }
    }
}

impl From<&BackendError> for ErrorBody {
    fn from(err: &BackendError) -> Self {
        ErrorBody {
            code: err.code,
            message: Some(err.message.clone()),
        }
    }
}

/// `{"ok":true,"data":...}` 或 `{"ok":false,"error":{code,message}}`。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Envelope {
    Ok(OkEnvelope),
    Error(ErrorEnvelope),
}

impl Envelope {
    pub fn ok(data: Value) -> Self {
        Envelope::Ok(OkEnvelope {
            ok: OkMarker,
            data,
        })
    }

    pub fn error(code: ErrorCode, message: impl Into<String>) -> Self {
        Envelope::Error(ErrorEnvelope {
            ok: ErrorMarker,
            error: ErrorBody::new(code, message),
        })
    }

    pub fn from_backend_error(err: &BackendError) -> Self {
        Envelope::Error(ErrorEnvelope {
            ok: ErrorMarker,
            error: ErrorBody::from(err),
        })
    }

    /// 兼容 Python 端省略 message 的情况（{"ok":false,"error":{"code":...}}）。
    pub fn error_message(&self) -> Option<&str> {
        match self {
            Envelope::Ok(_) => None,
            Envelope::Error(e) => e.error.message.as_deref(),
        }
    }
}

/// 编码一行：紧凑 JSON + '\n'；超过 [`MAX_RESPONSE_CHARS`] 报
/// `response_too_large`（desktop_worker.py:129-131）。
///
/// 尺寸按编码后 UTF-8 字节数计（wire 实际字节；Python 端按转义后字符数计，
/// ASCII 下两者一致，非 ASCII 时本实现偏保守更早拒绝）。
pub fn encode_line<T: Serialize + ?Sized>(value: &T) -> Result<String, BackendError> {
    let json = serde_json::to_string(value)
        .map_err(|_| BackendError::new(ErrorCode::InternalError))?;
    let mut line = String::with_capacity(json.len() + 1);
    line.push_str(&json);
    line.push('\n');
    if line.len() > MAX_RESPONSE_CHARS {
        return Err(BackendError::with_message(
            ErrorCode::ResponseTooLarge,
            "The desktop response is too large to display.",
        ));
    }
    Ok(line)
}

/// 解码一行请求：去掉行尾 '\n'；超 [`MAX_REQUEST_CHARS`] 报
/// `request_too_large`（对齐 desktop_worker.py:110-112）；非法 UTF-8 或非法
/// JSON 报 `invalid_request`。
pub fn decode_line(bytes: &[u8]) -> Result<Request, BackendError> {
    let trimmed: &[u8] = if bytes.last() == Some(&b'\n') {
        &bytes[..bytes.len() - 1]
    } else {
        bytes
    };
    if trimmed.len() > MAX_REQUEST_CHARS {
        return Err(BackendError::with_message(
            ErrorCode::RequestTooLarge,
            "The desktop request is too large.",
        ));
    }
    let text = std::str::from_utf8(trimmed)
        .map_err(|_| BackendError::new(ErrorCode::InvalidRequest))?;
    serde_json::from_str(text).map_err(|_| BackendError::new(ErrorCode::InvalidRequest))
}

/// 解码一行响应 envelope（同样的大小与 UTF-8 守卫）。
pub fn decode_envelope(bytes: &[u8]) -> Result<Envelope, BackendError> {
    let trimmed: &[u8] = if bytes.last() == Some(&b'\n') {
        &bytes[..bytes.len() - 1]
    } else {
        bytes
    };
    if trimmed.len() > MAX_RESPONSE_CHARS {
        return Err(BackendError::new(ErrorCode::ResponseTooLarge));
    }
    let text = std::str::from_utf8(trimmed)
        .map_err(|_| BackendError::new(ErrorCode::InvalidRequest))?;
    serde_json::from_str(text).map_err(|_| BackendError::new(ErrorCode::InvalidRequest))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::request::DescribeRepositoryRequest;
    use crate::response::{ReleaseRepositoryResponse, Response};

    #[test]
    fn constants_match_python_backend() {
        // desktop_backend.py:49-50
        assert_eq!(MAX_REQUEST_CHARS, 100_000);
        assert_eq!(MAX_RESPONSE_CHARS, 2_097_152);
    }

    #[test]
    fn encode_line_is_compact_and_newline_terminated() {
        let line = encode_line(&Envelope::ok(serde_json::json!({"released": true})))
            .expect("encode ok envelope");
        assert_eq!(line, "{\"ok\":true,\"data\":{\"released\":true}}\n");
        assert!(!line.contains(", "), "must be compact JSON");
    }

    #[test]
    fn encode_line_rejects_oversized_response() {
        // 2 MB 的字符串 payload，超 MAX_RESPONSE_CHARS
        let big = "x".repeat(MAX_RESPONSE_CHARS);
        let err = encode_line(&Envelope::ok(serde_json::json!({ "data": big })))
            .expect_err("must exceed response limit");
        assert_eq!(err.code, ErrorCode::ResponseTooLarge);
    }

    #[test]
    fn decode_line_round_trips_request() {
        let req = Request::DescribeRepository(DescribeRepositoryRequest {
            path: Some("C:/repos/demo".into()),
        });
        let line = encode_line(&req).expect("encode request");
        assert!(line.starts_with("{\"action\":\"describe_repository\""));
        let back: Request = decode_line(line.as_bytes()).expect("decode request");
        assert_eq!(back, req);
    }

    #[test]
    fn decode_line_rejects_oversize_bad_utf8_and_bad_json() {
        let oversized = format!("{}\n", "x".repeat(MAX_REQUEST_CHARS + 1));
        assert_eq!(
            decode_line(oversized.as_bytes()).expect_err("oversize").code,
            ErrorCode::RequestTooLarge
        );
        let bad_utf8 = [b'{', b'"', 0xff, b'}', b'\n'];
        assert_eq!(
            decode_line(&bad_utf8).expect_err("invalid utf8").code,
            ErrorCode::InvalidRequest
        );
        assert_eq!(
            decode_line(b"not json\n").expect_err("bad json").code,
            ErrorCode::InvalidRequest
        );
    }

    #[test]
    fn envelope_ok_and_error_wire_shapes() {
        // 成功路径
        let ok = Envelope::ok(serde_json::json!(null));
        let text = encode_line(&ok).expect("encode");
        assert_eq!(text, "{\"ok\":true}\n");
        let back = decode_envelope(text.as_bytes()).expect("decode");
        assert_eq!(back, Envelope::Ok(OkEnvelope { ok: OkMarker, data: Value::Null }));

        // 错误路径
        let err = Envelope::error(ErrorCode::InvalidRequest, "The desktop request is invalid.");
        let text = encode_line(&err).expect("encode");
        assert_eq!(
            text,
            "{\"ok\":false,\"error\":{\"code\":\"invalid_request\",\"message\":\"The desktop request is invalid.\"}}\n"
        );
        let back = decode_envelope(text.as_bytes()).expect("decode");
        assert_eq!(back.error_message(), Some("The desktop request is invalid."));
        match &back {
            Envelope::Error(e) => assert_eq!(e.error.code, ErrorCode::InvalidRequest),
            other => panic!("expected error envelope, got {other:?}"),
        }

        // 缺 message 的错误（Python 兼容）
        let sparse: Envelope =
            serde_json::from_str("{\"ok\":false,\"error\":{\"code\":\"not_found\"}}")
                .expect("sparse error envelope");
        assert_eq!(sparse.error_message(), None);

        // ok=false 不会被解码成 Ok 变体
        let decoded: Envelope =
            serde_json::from_str("{\"ok\":false,\"error\":{\"code\":\"not_found\"}}")
                .expect("untagged picks Error variant");
        assert!(matches!(decoded, Envelope::Error(_)));
    }

    #[test]
    fn response_data_decodes_by_action() {
        let payload = Response::ReleaseRepository(ReleaseRepositoryResponse {
            released: Some(true),
        });
        let data = serde_json::to_value(&payload).expect("to value");
        let decoded = Response::decode_data("release_repository", &data).expect("decode data");
        assert_eq!(decoded, payload);
        assert_eq!(decoded.action(), "release_repository");
        assert!(Response::decode_data("no_such_action", &data).is_err());
    }

    #[test]
    fn backend_error_becomes_error_envelope() {
        let err = BackendError::new(ErrorCode::WorkflowStale);
        let env = Envelope::from_backend_error(&err);
        let text = encode_line(&env).expect("encode");
        assert!(text.contains("\"code\":\"workflow_stale\""), "{text}");
    }
}
