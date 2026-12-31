//! 测试辅助：内存 FakeTransport（不联网）。
//!
//! Python 版测试通过 patch `_opener` / `_get` 注入 `FakeResponse`；Rust 版通过
//! `GitHubAPI::with_transport(token, base_url, FakeTransport…)` 注入同语义的假
//! 传输层，并记录全部请求供断言。本模块亦供后续 lane 的 FX-3（内存 GitHub
//! mock）复用；生产代码不得依赖本模块。

use std::collections::VecDeque;
use std::fmt;
use std::sync::{Arc, Mutex};

use crate::transport::{Transport, TransportFailure, TransportRequest, TransportSuccess};

#[derive(Debug)]
struct FakeExhausted;

impl fmt::Display for FakeExhausted {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("fake transport sequence exhausted")
    }
}

impl std::error::Error for FakeExhausted {}

type FakeHandler =
    Box<dyn Fn(&TransportRequest) -> Result<TransportSuccess, TransportFailure> + Send + Sync>;

/// 按脚本应答的假传输层（Python `Mock(side_effect=…)` 的等价物）。
pub struct FakeTransport {
    handler: FakeHandler,
    requests: Mutex<Vec<TransportRequest>>,
}

impl FakeTransport {
    /// 用闭包路由请求（可按 URL/方法区分多端点、维护计数状态）。
    pub fn from_fn(
        f: impl Fn(&TransportRequest) -> Result<TransportSuccess, TransportFailure>
            + Send
            + Sync
            + 'static,
    ) -> Arc<Self> {
        Arc::new(Self {
            handler: Box::new(f),
            requests: Mutex::new(Vec::new()),
        })
    }

    /// 按顺序弹出应答（Python `side_effect=[…]`）；用尽后返回
    /// `Unreachable`，使多余请求在测试中显式失败。
    pub fn from_seq(steps: Vec<Result<TransportSuccess, TransportFailure>>) -> Arc<Self> {
        let queue = Mutex::new(VecDeque::from(steps));
        Self::from_fn(move |_req| {
            let mut queue = queue.lock().expect("fake transport queue");
            match queue.pop_front() {
                Some(step) => step,
                None => Err(TransportFailure::Unreachable(Box::new(FakeExhausted))),
            }
        })
    }

    /// 迄今收到的全部请求（Python `get.call_args_list` 的等价物）。
    pub fn recorded(&self) -> Vec<TransportRequest> {
        self.requests.lock().expect("fake transport records").clone()
    }
}

impl Transport for FakeTransport {
    fn request(&self, req: TransportRequest) -> Result<TransportSuccess, TransportFailure> {
        self.requests
            .lock()
            .expect("fake transport records")
            .push(req.clone());
        (self.handler)(&req)
    }
}

/// 2xx + JSON body 的成功响应。
pub fn json_ok(status: u16, value: &serde_json::Value) -> Result<TransportSuccess, TransportFailure> {
    Ok(TransportSuccess {
        status,
        headers: Vec::new(),
        body: serde_json::to_vec(value).expect("test payload serializes"),
    })
}

/// 2xx + JSON body + 自定义头（如 `Link`）。
pub fn json_ok_with_headers(
    status: u16,
    value: &serde_json::Value,
    headers: Vec<(&str, &str)>,
) -> Result<TransportSuccess, TransportFailure> {
    Ok(TransportSuccess {
        status,
        headers: headers
            .into_iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect(),
        body: serde_json::to_vec(value).expect("test payload serializes"),
    })
}

/// 非 2xx 状态（Python `HTTPError` 语义；错误体不读取）。
pub fn http_status(status: u16, headers: Vec<(&str, &str)>) -> Result<TransportSuccess, TransportFailure> {
    Err(TransportFailure::Status(TransportSuccess {
        status,
        headers: headers
            .into_iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect(),
        body: Vec::new(),
    }))
}
