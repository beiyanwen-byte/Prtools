//! 传输层抽象：真实 HTTP（reqwest blocking + rustls）与可注入实现。
//!
//! 对齐 Python `_opener`/`Request`/`response.read(limit+1)` 的语义：
//! - 不跟随重定向（Python `NoRedirect`；3xx 作为非 2xx 走固定错误映射）；
//! - 响应体最多读取 `max_response_bytes + 1` 字节，超出即
//!   [`TransportFailure::TooLarge`]（github_api.py:164-171）；
//! - 证书校验永不关闭（design §2-Q6）。

use std::time::Duration;

use crate::error::ApiError;

/// 一次 GitHub API 请求的完整描述。
#[derive(Debug, Clone)]
pub struct TransportRequest {
    pub method: String,
    pub url: String,
    /// 头名保持构造时的原样；读取侧做大小写无关匹配。
    pub headers: Vec<(String, String)>,
    pub body: Option<Vec<u8>>,
    /// 写请求（Python `write=True`）：任何非 HTTP 传输失败 → 写入不确定。
    pub write: bool,
    pub timeout: Duration,
    /// 响应体读取上限（对齐 `response.read(limit + 1)`）。
    pub max_response_bytes: usize,
}

/// 2xx 响应：状态、头（HttpTransport 将头名小写化）与已读取的响应体。
#[derive(Debug, Clone, Default)]
pub struct TransportSuccess {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

/// 传输失败（github_api.py 的 HTTPError / URLError / OSError / TimeoutError 语义）。
pub enum TransportFailure {
    /// 收到非 2xx 状态（含 3xx NoRedirect）。错误体不读取（Python 仅 close）。
    Status(TransportSuccess),
    /// 2xx 响应体超过 `max_response_bytes`。
    TooLarge,
    /// 证书验证失败（或保守判定为 TLS 相关）。
    Tls(Box<dyn std::error::Error + Send + Sync>),
    /// 其余连接/读取失败（含超时）。
    Unreachable(Box<dyn std::error::Error + Send + Sync>),
}

/// 可注入的传输层（Python `_opener().open(...)` 的等价物）。
pub trait Transport: Send + Sync {
    fn request(&self, req: TransportRequest) -> Result<TransportSuccess, TransportFailure>;
}

/// 真实 HTTP 传输：reqwest 0.12 blocking + rustls（系统信任根）。
///
/// AC-N35/ENV-08 加法语义：信任库 = 系统信任库 + `SSL_CERT_FILE`/`SSL_CERT_DIR`
/// 显式**追加**。rustls-native-certs 0.8 在环境变量存在时会**替换**系统库，
/// 因此 Linux 侧不用 reqwest 的内建 native 加载，而是自行收集 PEM 后注入。
pub struct HttpTransport {
    client: reqwest::blocking::Client,
}

/// 从文件/目录收集 PEM 证书块（含 BEGIN/END 标记行）。
///
/// - 非 PEM 内容、损坏文件与不可读路径安静跳过（不 panic、不报错）；
/// - 目录只扫描一层（与 `openssl rehash` 产物兼容，符号链接跟随）。
pub fn collect_trust_pems(
    system_file: Option<&std::path::Path>,
    system_dirs: &[std::path::PathBuf],
    extra_file: Option<&std::path::Path>,
    extra_dirs: &[std::path::PathBuf],
) -> Vec<Vec<u8>> {
    let mut out = Vec::new();
    for file in system_file.into_iter().chain(extra_file) {
        read_pem_file(file, &mut out);
    }
    let dirs = system_dirs.iter().chain(extra_dirs);
    for dir in dirs {
        let entries = match std::fs::read_dir(dir) {
            Ok(entries) => entries,
            Err(_) => continue,
        };
        let mut paths: Vec<_> = entries
            .filter_map(|entry| entry.ok())
            .map(|e| e.path())
            .collect();
        paths.sort();
        for path in paths {
            read_pem_file(&path, &mut out);
        }
    }
    out
}

fn read_pem_file(path: &std::path::Path, out: &mut Vec<Vec<u8>>) {
    let bytes = match std::fs::read(path) {
        Ok(bytes) => bytes,
        Err(_) => return,
    };
    out.extend(extract_pem_blocks(&bytes));
}

/// 按 `-----BEGIN CERTIFICATE-----` / `-----END CERTIFICATE-----` 标记切块。
fn extract_pem_blocks(bytes: &[u8]) -> Vec<Vec<u8>> {
    const BEGIN: &[u8] = b"-----BEGIN CERTIFICATE-----";
    const END: &[u8] = b"-----END CERTIFICATE-----";
    let mut blocks = Vec::new();
    let mut offset = 0usize;
    while let Some(relative) = find_offset(&bytes[offset..], BEGIN) {
        let start = offset + relative;
        let after_begin = &bytes[start + BEGIN.len()..];
        match find_offset(after_begin, END) {
            Some(end_relative) => {
                // 块含 END 标记行及其行尾（兼容 LF 与 CRLF）。
                let mut stop = start + BEGIN.len() + end_relative + END.len();
                if bytes.get(stop) == Some(&b'\r') && bytes.get(stop + 1) == Some(&b'\n') {
                    stop += 2;
                } else if bytes.get(stop) == Some(&b'\n') {
                    stop += 1;
                }
                blocks.push(bytes[start..stop].to_vec());
                offset = stop;
            }
            None => break,
        }
    }
    blocks
}

fn find_offset(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.len() > haystack.len() {
        return None;
    }
    haystack
        .windows(needle.len())
        .position(|window| window == needle)
}

impl HttpTransport {
    pub fn new() -> Result<Self, ApiError> {
        #[cfg(target_os = "linux")]
        {
            // AC-N35：系统库（openssl-probe 定位，不受环境变量替换）+ 显式追加。
            let probe = openssl_probe::probe();
            let system_dirs: Vec<std::path::PathBuf> = probe.cert_dir.into_iter().collect();
            let extra_file = std::env::var_os("SSL_CERT_FILE").map(std::path::PathBuf::from);
            let extra_dirs: Vec<std::path::PathBuf> = std::env::var_os("SSL_CERT_DIR")
                .map(|value| std::env::split_paths(&value).collect())
                .unwrap_or_default();
            let pems = collect_trust_pems(
                probe.cert_file.as_deref(),
                &system_dirs,
                extra_file.as_deref(),
                &extra_dirs,
            );
            if !pems.is_empty() {
                return Self::from_trust_pems(pems);
            }
            // 系统库为空时退回 reqwest 内建 native 加载（保持旧行为/错误路径）。
        }
        let client = reqwest::blocking::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .map_err(|_| ApiError::with_status(prtools_proto::ErrorCode::GithubUnavailable, 502))?;
        Ok(Self { client })
    }

    /// 以给定 PEM 证书块为唯一信任根构建传输层（校验永不关闭）。
    ///
    /// 供 `new()` 的加法语义组装与 `tls_trust.rs` 离线回归使用；不读取
    /// 环境变量、不加载系统库。无效 PEM 块安静跳过；全部无效时信任库为空，
    /// 任何连接都会失败（不会退化为不校验）。
    ///
    /// `reqwest::Certificate::from_pem` 只解析 PEM 标记、不校验 DER：含损坏
    /// 主体的块会在 `build()` 时使整体失败。此时逐块回退重建，只保留可注入
    /// 的块（正常系统库路径不触发，仅损坏数据时付出一次重建成本）。
    pub fn from_trust_pems(pems: Vec<Vec<u8>>) -> Result<Self, ApiError> {
        match build_client_with_pems(&pems) {
            Ok(client) => Ok(Self { client }),
            Err(_) => {
                let mut good: Vec<Vec<u8>> = Vec::new();
                for pem in &pems {
                    if build_client_with_pems(std::slice::from_ref(pem)).is_ok() {
                        good.push(pem.clone());
                    }
                }
                let client = build_client_with_pems(&good).map_err(|_| {
                    ApiError::with_status(prtools_proto::ErrorCode::GithubUnavailable, 502)
                })?;
                Ok(Self { client })
            }
        }
    }
}

fn build_client_with_pems(pems: &[Vec<u8>]) -> Result<reqwest::blocking::Client, reqwest::Error> {
    let mut builder = reqwest::blocking::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .use_rustls_tls()
        .tls_built_in_root_certs(false);
    for pem in pems {
        if let Ok(cert) = reqwest::Certificate::from_pem(pem) {
            builder = builder.add_root_certificate(cert);
        }
    }
    builder.build()
}

fn classify_boxed_error(boxed: Box<dyn std::error::Error + Send + Sync>) -> TransportFailure {
    if crate::error::is_tls_error(boxed.as_ref()) {
        TransportFailure::Tls(boxed)
    } else {
        TransportFailure::Unreachable(boxed)
    }
}

fn classify_reqwest_error(error: reqwest::Error) -> TransportFailure {
    classify_boxed_error(Box::new(error))
}

fn read_capped(
    response: reqwest::blocking::Response,
    cap: usize,
) -> Result<Vec<u8>, TransportFailure> {
    use std::io::Read;
    let mut body = Vec::new();
    // 最多读取 cap+1 字节：与 Python response.read(limit + 1) 等价，
    // 超限即 TooLarge（不必读完剩余数据）。
    let mut limited = response.take(cap as u64 + 1);
    limited
        .read_to_end(&mut body)
        .map_err(|e| classify_boxed_error(Box::new(e)))?;
    if body.len() > cap {
        return Err(TransportFailure::TooLarge);
    }
    Ok(body)
}

impl Transport for HttpTransport {
    fn request(&self, req: TransportRequest) -> Result<TransportSuccess, TransportFailure> {
        let method = reqwest::Method::from_bytes(req.method.as_bytes())
            .map_err(|e| TransportFailure::Unreachable(Box::new(e)))?;
        let mut builder = self.client.request(method, &req.url).timeout(req.timeout);
        for (name, value) in &req.headers {
            builder = builder.header(name.as_str(), value.as_str());
        }
        if let Some(body) = &req.body {
            builder = builder.body(body.clone());
        }
        let response = builder.send().map_err(classify_reqwest_error)?;
        let status = response.status().as_u16();
        let headers: Vec<(String, String)> = response
            .headers()
            .iter()
            .map(|(name, value)| {
                (
                    name.as_str().to_string(),
                    String::from_utf8_lossy(value.as_bytes()).into_owned(),
                )
            })
            .collect();
        if !(200..300).contains(&status) {
            // 非 2xx（含 3xx NoRedirect 语义）：错误体不读取。
            return Err(TransportFailure::Status(TransportSuccess {
                status,
                headers,
                body: Vec::new(),
            }));
        }
        let body = read_capped(response, req.max_response_bytes)?;
        Ok(TransportSuccess {
            status,
            headers,
            body,
        })
    }
}
