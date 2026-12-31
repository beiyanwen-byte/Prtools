//! 固定错误码映射：对齐 `prtools/app/github_api.py` 的 `APIError` /
//! `_safe_transport_error`（github_api.py:155-224）。
//!
//! `code` 一律为 `prtools_proto::ErrorCode`（禁止裸字符串构造）；
//! 文案为固定静态字符串，不拼接外部输入（SAFE-03：TLS 诊断细节不得回显）。

use std::borrow::Cow;
use std::fmt;

use prtools_proto::ErrorCode;

use crate::transport::{TransportFailure, TransportSuccess};

/// 后端 API 错误：类型化 `code` + 固定文案 + HTTP 语义状态码。
///
/// `status` 对齐 Python `APIError.status`（默认 400），供上层重映射使用
/// （404 → `workflow_unavailable`/`branch_not_found`、422 → `tag_exists` 等，
/// github_api.py:580-582,725-728,769-771）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApiError {
    pub code: ErrorCode,
    pub message: Cow<'static, str>,
    pub status: u16,
}

impl ApiError {
    /// 该错误码的默认文案 + 默认状态 400（Python `APIError.__init__` 默认值）。
    pub fn new(code: ErrorCode) -> Self {
        Self {
            code,
            message: Cow::Borrowed(code.default_message()),
            status: 400,
        }
    }

    /// 错误码 + 自定义固定文案（状态 400）。
    pub fn with_message(code: ErrorCode, message: &'static str) -> Self {
        Self {
            code,
            message: Cow::Borrowed(message),
            status: 400,
        }
    }

    /// 错误码默认文案 + 指定状态。
    pub fn with_status(code: ErrorCode, status: u16) -> Self {
        Self {
            code,
            message: Cow::Borrowed(code.default_message()),
            status,
        }
    }

    /// 错误码 + 固定文案 + 状态（Python `APIError(code, message, status)`）。
    pub fn full(code: ErrorCode, message: &'static str, status: u16) -> Self {
        Self {
            code,
            message: Cow::Borrowed(message),
            status,
        }
    }
}

impl fmt::Display for ApiError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.code, self.message)
    }
}

impl std::error::Error for ApiError {}

impl From<ErrorCode> for ApiError {
    fn from(code: ErrorCode) -> Self {
        ApiError::new(code)
    }
}

/// 保守的 TLS 证书失败判定：沿错误源链做文本匹配（design §2-Q6-4 的兜底策略）。
///
/// rustls 的证书失败在源链中表现为 `invalid peer certificate: …` /
/// `certificate verify failed` 等；包含 "certificate" 即判为证书验证失败。
/// 该判定只影响错误码映射（固定 `github_tls_verification_failed`），
/// 证书校验本身永不关闭。
pub(crate) fn is_tls_error(error: &dyn std::error::Error) -> bool {
    let mut current: Option<&dyn std::error::Error> = Some(error);
    while let Some(err) = current {
        if err.to_string().to_ascii_lowercase().contains("certificate") {
            return true;
        }
        current = err.source();
    }
    false
}

/// 非 2xx HTTP 状态 → 固定错误码（github_api.py:193-217 的 HTTPError 分支）。
///
/// 顺序与 Python 一致：401 → 限流 → 403/404（SSO）→ 写 409/422 → 写 408/5xx
/// → 其余 `github_api_error`。
pub(crate) fn map_http_status(success: &TransportSuccess, write: bool) -> ApiError {
    let status = success.status;
    let header = |name: &str| {
        success
            .headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    };
    let sso = header("X-GitHub-SSO")
        .map(|v| v.to_lowercase().contains("required"))
        .unwrap_or(false);
    let rate_limited = status == 429 || header("X-RateLimit-Remaining") == Some("0");
    if status == 401 {
        return ApiError::full(
            ErrorCode::GithubAuthFailed,
            "GitHub authorization expired or was revoked; sign in again.",
            401,
        );
    }
    if rate_limited {
        return ApiError::full(
            ErrorCode::GithubRateLimit,
            "GitHub API rate limit reached. Retry later.",
            429,
        );
    }
    if status == 403 || status == 404 {
        return if sso {
            ApiError::full(
                ErrorCode::GithubSsoRequired,
                "Complete organization approval or SSO for this GitHub App.",
                status,
            )
        } else {
            ApiError::full(
                ErrorCode::GithubAccessDenied,
                "GitHub denied access. Check app approval and repository permissions.",
                status,
            )
        };
    }
    if write && status == 409 {
        return ApiError::full(
            ErrorCode::GithubPrConflict,
            "GitHub reported a conflicting pull request. Inspect before retrying.",
            status,
        );
    }
    if write && status == 422 {
        return ApiError::full(
            ErrorCode::GithubPrRejected,
            "GitHub rejected the pull request. Inspect before retrying.",
            status,
        );
    }
    if write && (status == 408 || status >= 500) {
        return ApiError::with_status(ErrorCode::GithubWriteUncertain, 502);
    }
    ApiError::full(ErrorCode::GithubApiError, "GitHub returned an API error.", status)
}

/// 传输失败 → 固定错误码（github_api.py:218-224 的 URLError/OSError 分支）。
///
/// 写请求的任何非 HTTP 传输失败固定 `github_write_uncertain`（写入是否生效
/// 未知，AC-N14 语义）；读请求按 TLS 证书失败 / 其余连接失败二分。
pub(crate) fn map_transport_failure(failure: TransportFailure, write: bool) -> ApiError {
    match failure {
        TransportFailure::Status(success) => map_http_status(&success, write),
        TransportFailure::TooLarge => {
            // Python：_read_json 的 APIError 在写模式下同样归入写入不确定
            //（github_api.py:376-382）。
            if write {
                ApiError::with_status(ErrorCode::GithubWriteUncertain, 502)
            } else {
                ApiError::new(ErrorCode::GithubResponseTooLarge)
            }
        }
        TransportFailure::Tls(_) => {
            if write {
                ApiError::with_status(ErrorCode::GithubWriteUncertain, 502)
            } else {
                ApiError::with_status(ErrorCode::GithubTlsVerificationFailed, 502)
            }
        }
        TransportFailure::Unreachable(error) => {
            if write {
                ApiError::with_status(ErrorCode::GithubWriteUncertain, 502)
            } else if is_tls_error(error.as_ref()) {
                ApiError::with_status(ErrorCode::GithubTlsVerificationFailed, 502)
            } else {
                ApiError::with_status(ErrorCode::GithubUnavailable, 502)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 合成错误（无源链），对齐 Python 测试对 `_safe_transport_error` 的直调。
    #[derive(Debug)]
    struct SyntheticError(&'static str);
    impl fmt::Display for SyntheticError {
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.write_str(self.0)
        }
    }
    impl std::error::Error for SyntheticError {}

    fn unreachable_err(text: &'static str) -> TransportFailure {
        TransportFailure::Unreachable(Box::new(SyntheticError(text)))
    }

    /// 对齐 test_github_api.py::test_tls_verification_failure_maps_to_a_fixed_error…
    #[test]
    fn tls_verification_failure_maps_to_fixed_error_without_disabling_checks() {
        let tls = map_transport_failure(
            unreachable_err("certificate verify failed: self-signed in chain"),
            false,
        );
        assert_eq!(tls.code, ErrorCode::GithubTlsVerificationFailed);
        assert_eq!(tls.status, 502);
        assert!(!tls.message.contains("self-signed"), "诊断细节不得回显: {tls}");
        let refused = map_transport_failure(unreachable_err("connection refused"), false);
        assert_eq!(refused.code, ErrorCode::GithubUnavailable);
        // 写不确定映射优先于 TLS 判定（write=True 时不被证书失败遮蔽）。
        let tls_write = map_transport_failure(
            unreachable_err("certificate verify failed"),
            true,
        );
        assert_eq!(tls_write.code, ErrorCode::GithubWriteUncertain);
    }

    #[test]
    fn tls_detection_walks_the_source_chain() {
        #[derive(Debug)]
        struct Outer(&'static str, #[allow(dead_code)] Box<SyntheticError>);
        impl fmt::Display for Outer {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(self.0)
            }
        }
        impl std::error::Error for Outer {
            fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
                Some(&self.1)
            }
        }
        let chained = TransportFailure::Unreachable(Box::new(Outer(
            "error sending request",
            Box::new(SyntheticError("invalid peer certificate: UnknownIssuer")),
        )));
        assert_eq!(
            map_transport_failure(chained, false).code,
            ErrorCode::GithubTlsVerificationFailed
        );
    }

    #[test]
    fn http_status_mapping_follows_python_order() {
        let resp = |status: u16, headers: Vec<(&str, &str)>| TransportSuccess {
            status,
            headers: headers
                .into_iter()
                .map(|(k, v)| (k.to_string(), v.to_string()))
                .collect(),
            body: Vec::new(),
        };
        // 401 优先于限流头
        let err = map_http_status(&resp(401, vec![("X-RateLimit-Remaining", "0")]), false);
        assert_eq!(err.code, ErrorCode::GithubAuthFailed);
        assert_eq!(err.status, 401);
        // 429 / 剩余额度 0 → 限流
        assert_eq!(
            map_http_status(&resp(429, vec![]), false).code,
            ErrorCode::GithubRateLimit
        );
        assert_eq!(
            map_http_status(&resp(403, vec![("X-RateLimit-Remaining", "0")]), false).code,
            ErrorCode::GithubRateLimit
        );
        // 403/404：SSO 头决定细分码
        assert_eq!(
            map_http_status(&resp(403, vec![("X-GitHub-SSO", "REQUIRED for org")]), false).code,
            ErrorCode::GithubSsoRequired
        );
        let plain_403 = map_http_status(&resp(403, vec![]), false);
        assert_eq!(plain_403.code, ErrorCode::GithubAccessDenied);
        assert_eq!(plain_403.status, 403);
        assert_eq!(
            map_http_status(&resp(404, vec![]), false).code,
            ErrorCode::GithubAccessDenied
        );
        // 写路径的固定映射
        assert_eq!(
            map_http_status(&resp(409, vec![]), true).code,
            ErrorCode::GithubPrConflict
        );
        assert_eq!(
            map_http_status(&resp(422, vec![]), true).code,
            ErrorCode::GithubPrRejected
        );
        assert_eq!(
            map_http_status(&resp(500, vec![]), true).code,
            ErrorCode::GithubWriteUncertain
        );
        assert_eq!(
            map_http_status(&resp(408, vec![]), true).code,
            ErrorCode::GithubWriteUncertain
        );
        // 非写路径的 408/5xx、3xx、其余 4xx → github_api_error（保留状态）
        for status in [302u16, 408, 418, 500, 503] {
            let err = map_http_status(&resp(status, vec![]), false);
            assert_eq!(err.code, ErrorCode::GithubApiError);
            assert_eq!(err.status, status);
        }
    }

    #[test]
    fn response_too_large_respects_write_uncertainty() {
        assert_eq!(
            map_transport_failure(TransportFailure::TooLarge, false).code,
            ErrorCode::GithubResponseTooLarge
        );
        assert_eq!(
            map_transport_failure(TransportFailure::TooLarge, true).code,
            ErrorCode::GithubWriteUncertain
        );
    }
}
