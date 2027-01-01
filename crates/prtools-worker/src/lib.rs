//! Prtools Rust 重写 L4：逐行 JSON IPC worker（prtools-worker）。
//!
//! 语义权威：`prtools/app/desktop_worker.py`（141 行）。本 crate 是**薄分发层**：
//! - 严格请求校验（`_bool_field`、`tag_branch_associations` 作用域、
//!   `list_workflow_tag_runs` 的 revalidate/reset、`confirmed is True`）；
//! - 28 个动作分发到 [`prtools_backend::DesktopBackend`]；
//! - 固定错误映射：`BackendError` → 错误 envelope；panic → `internal_error`；
//! - 请求/响应尺寸门槛（`request_too_large` / `response_too_large`）；
//! - EOF / 管道断裂 → `sign_out` 后退出。
//!
//! 与 Python 版的受控差异（记录于 crate 文档/README）：
//! 1. **类型收敛**：Python 对 IPC 字段的 `isinstance` 边缘行为（非字符串 path
//!    触发 `TypeError` → `invalid_request` 等）由本层的类型收敛替代：字符串字段
//!    的非字符串值收敛为缺省值（GUI 永不发送错误类型；方向安全）。`token` /
//!    `draft` / `reviewers` 保留原始 `Value` 透传，由 backend 做类型门槛。
//! 2. **无效 UTF-8**：Python 在 `readline` 解码时抛 `UnicodeDecodeError`（未捕获
//!    → 进程终止）；本层返回 `invalid_request`（更健壮，方向安全）。
//! 3. **panic 捕获**：`catch_unwind` → `internal_error`（Python `except Exception`
//!    的等价物；保持协议流存活）。
//! 4. **响应计数**：尺寸按 UTF-8 字节（[`prtools_proto::encode_line`]），Python
//!    按转义后字符数——ASCII 一致，非 ASCII 更早拒绝（已记录偏离，方向安全）。

use std::io::{BufRead, Write};

use prtools_backend::{AssocScope, DesktopBackend};
use prtools_common::stage_timing::{start_collection, take_collection, StageMeasurement};
use prtools_proto::{
    encode_line, BackendError, Envelope, ErrorCode, MAX_REQUEST_CHARS,
};
use serde_json::{json, Value};

/// `invalid_request` 默认文案（desktop_worker.py:14-15）。
fn invalid_request() -> BackendError {
    BackendError::with_message(
        ErrorCode::InvalidRequest,
        "The desktop request is invalid.",
    )
}

/// `_bool_field` 的固定文案（desktop_worker.py:16）。
fn invalid_bool() -> BackendError {
    BackendError::with_message(
        ErrorCode::InvalidRequest,
        "The desktop request has an invalid boolean option.",
    )
}

/// `not_found` 固定文案（desktop_worker.py:99）。
fn not_found() -> BackendError {
    BackendError::with_message(
        ErrorCode::NotFound,
        "The requested desktop action is not available.",
    )
}

/// `request_too_large` 固定文案（desktop_worker.py:111）。
fn request_too_large() -> BackendError {
    BackendError::with_message(
        ErrorCode::RequestTooLarge,
        "The desktop request is too large.",
    )
}

/// `response_too_large` 固定文案（desktop_worker.py:131）。
fn response_too_large() -> BackendError {
    BackendError::with_message(
        ErrorCode::ResponseTooLarge,
        "The desktop response is too large to display.",
    )
}

/// `internal_error` 固定文案（desktop_worker.py:126）。
fn internal_error() -> BackendError {
    BackendError::with_message(
        ErrorCode::InternalError,
        "The desktop backend operation failed.",
    )
}

/// `_bool_field`（desktop_worker.py:11-16）：缺失 → default；存在（含 null）
/// 必须为严格 bool，否则 `invalid_request`。
fn bool_field(request: &Value, name: &str, default: bool) -> Result<bool, BackendError> {
    match request.get(name) {
        None => Ok(default),
        Some(value) => value.as_bool().ok_or_else(invalid_bool),
    }
}

/// 字符串字段：缺失/非字符串 → default（受控差异 1）。
fn str_field<'a>(request: &'a Value, name: &str, default: &'a str) -> &'a str {
    match request.get(name) {
        Some(Value::String(text)) => text,
        _ => default,
    }
}

/// 可选字符串字段：缺失/null/非字符串 → None。
fn opt_str_field<'a>(request: &'a Value, name: &str) -> Option<&'a str> {
    match request.get(name) {
        Some(Value::String(text)) => Some(text),
        _ => None,
    }
}

/// 可选整数字段：仅严格 i64（排除 bool/float/string/null）→ Some，否则 None。
/// Python `type(run_id) is not int` 的等价收敛（bool/float 均 → None →
/// backend 的 `workflow_unverified`）。
fn opt_i64_field(request: &Value, name: &str) -> Option<i64> {
    match request.get(name) {
        Some(value) if value.is_i64() => value.as_i64(),
        _ => None,
    }
}

/// `confirmed is True`（desktop_worker.py:73,90）：仅严格 bool true。
fn confirmed_field(request: &Value) -> bool {
    matches!(request.get("confirmed"), Some(Value::Bool(true)))
}

/// `tag_branch_associations` 的作用域提取（desktop_worker.py:46-50）。
///
/// 键集合（去掉 `action`/`sha`）必须恰为 `{"snapshot"}` 或 `{"run_id","attempt"}`，
/// 且任一作用域键的值为 null → `invalid_request`。
fn extract_scope(request: &Value) -> Result<AssocScope, BackendError> {
    let scope_error = || {
        BackendError::with_message(
            ErrorCode::InvalidRequest,
            "Select a Tag snapshot or a loaded Workflow run.",
        )
    };
    let Some(object) = request.as_object() else {
        return Err(scope_error());
    };
    let mut scope_keys: Vec<&str> = object
        .keys()
        .map(String::as_str)
        .filter(|key| *key != "action" && *key != "sha")
        .collect();
    scope_keys.sort();
    for key in &scope_keys {
        if object.get(*key).is_some_and(|value| value.is_null()) {
            return Err(scope_error());
        }
    }
    match scope_keys.as_slice() {
        ["snapshot"] => Ok(AssocScope::Snapshot(object["snapshot"].clone())),
        ["attempt", "run_id"] => Ok(AssocScope::Run {
            run_id: object
                .get("run_id")
                .and_then(|value| if value.is_i64() { value.as_i64() } else { None }),
            attempt: object
                .get("attempt")
                .and_then(|value| if value.is_i64() { value.as_i64() } else { None }),
        }),
        _ => Err(scope_error()),
    }
}

/// `dispatch`（desktop_worker.py:19-99）：按 action 分发到 backend。
pub fn dispatch_value(
    backend: &mut DesktopBackend,
    request: &Value,
) -> Result<Value, BackendError> {
    let Some(object) = request.as_object() else {
        return Err(invalid_request());
    };
    let Some(action) = object.get("action").and_then(Value::as_str) else {
        return Err(invalid_request());
    };
    match action {
        "describe_repository" => backend.describe_repository(str_field(request, "path", "")),
        "connect_repository" => {
            // token 保留原始 Value（null/缺失 → None；非字符串由 backend 门槛）。
            let token = request.get("token").filter(|value| !value.is_null()).cloned();
            backend.connect_repository(
                str_field(request, "path", ""),
                token,
                opt_str_field(request, "expected_repository"),
                bool_field(request, "auto_saved", false)?,
            )
        }
        // backend 返回 Option（无已存凭据 → None）；IPC 契约容忍 data:null
        //（proto ConnectSavedRepositoryResponse 注释）→ 收敛为 Value::Null。
        "connect_saved_repository" => backend
            .connect_saved_repository(
                str_field(request, "path", ""),
                opt_str_field(request, "expected_repository"),
            )
            .map(|value| value.unwrap_or(Value::Null)),
        "save_repository_credential" => backend.save_repository_credential(),
        "load_branches" => backend.load_branches(),
        "list_origin_branches" => backend.list_origin_branches(),
        "fetch_remote" => backend.fetch_remote(bool_field(request, "include_tags", false)?),
        "list_branch_tags" => backend.list_branch_tags(bool_field(request, "sync", true)?),
        "reachable_tags" => {
            backend.reachable_tags(opt_str_field(request, "sha"), str_field(request, "query", ""))
        }
        "tag_branch_associations" => {
            let scope = extract_scope(request)?;
            backend.tag_branch_associations(opt_str_field(request, "sha"), scope)
        }
        "list_workflow_tag_runs" => {
            let reset = bool_field(request, "reset", false)?;
            let revalidate = bool_field(request, "revalidate_tags", false)?;
            if revalidate && !reset {
                return Err(BackendError::with_message(
                    ErrorCode::InvalidRequest,
                    "Tag revalidation requires a Workflow reset.",
                ));
            }
            backend.list_workflow_tag_runs(reset, opt_str_field(request, "workflow_name"), revalidate)
        }
        "workflow_run_approvals" => backend.workflow_run_approvals(opt_i64_field(request, "run_id")),
        "workflow_run_jobs" => backend.workflow_run_jobs(opt_i64_field(request, "run_id")),
        "prepare_online_tag" => backend.prepare_online_tag(str_field(request, "branch", "")),
        "suggest_tag_name" => backend.suggest_tag_name(str_field(request, "branch", "")),
        "create_remote_tag" => backend.create_remote_tag(
            str_field(request, "branch", ""),
            str_field(request, "tag_name", ""),
            opt_str_field(request, "expected_sha"),
            confirmed_field(request),
        ),
        "activity" => Ok(backend.activity()),
        "compare" => {
            backend.compare(opt_str_field(request, "base"), opt_str_field(request, "source"))
        }
        "source_commit_detail" => backend.source_commit_detail(opt_str_field(request, "sha")),
        "search_reviewers" => backend.search_reviewers(str_field(request, "query", "")),
        "load_settings" => backend.load_settings(),
        "save_settings" => backend.save_settings(request.get("draft")),
        "remember_branch_selection" => backend.remember_branch_selection(
            opt_str_field(request, "base"),
            opt_str_field(request, "source"),
        ),
        "remember_local_repository_path" => {
            backend.remember_local_repository_path(str_field(request, "path", ""))
        }
        "inspect" => backend.inspect(opt_str_field(request, "base"), opt_str_field(request, "source")),
        "create" => backend.create(
            opt_str_field(request, "base"),
            opt_str_field(request, "source"),
            opt_str_field(request, "title"),
            opt_str_field(request, "body"),
            request.get("reviewers"),
            confirmed_field(request),
        ),
        "release_repository" => {
            backend.release_repository();
            Ok(json!({"released": true}))
        }
        "sign_out" => {
            backend.sign_out();
            Ok(json!({"signed_out": true}))
        }
        _ => Err(not_found()),
    }
}

/// 把请求行解码为响应 envelope（纯函数，便于测试）。
///
/// `line` 为含结尾换行的原始请求行。返回 `None` 表示应终止（EOF/管道断裂由
/// [`run_stdio`] 处理；此函数只对单行负责）。
pub fn process_line(backend: &mut DesktopBackend, line: &[u8]) -> Result<Envelope, BackendError> {
    process_line_timed(backend, line).map(|(envelope, _)| envelope)
}

/// 同 [`process_line`]，并返回请求期间的脱敏子阶段耗时（仅当请求携带内部
/// `_timings: true` 时收集；该内部字段在分发前移除）。
pub fn process_line_timed(
    backend: &mut DesktopBackend,
    line: &[u8],
) -> Result<(Envelope, Vec<StageMeasurement>), BackendError> {
    // 尺寸门槛（Python `len(line) > MAX_REQUEST_CHARS`，含结尾换行）。
    let char_count = String::from_utf8_lossy(line).chars().count();
    if char_count > MAX_REQUEST_CHARS {
        return Err(request_too_large());
    }
    // UTF-8 解码（受控差异 2：无效 → invalid_request，而非进程终止）。
    let text = std::str::from_utf8(line)
        .map_err(|_| invalid_request())?
        .trim_end_matches(['\n', '\r']);
    // JSON 解析（desktop_worker.py:118 的 ValueError → invalid_request）。
    let mut request: Value = serde_json::from_str(text).map_err(|_| invalid_request())?;
    let env_timed = std::env::var("PRTOOLS_STAGE_TIMINGS").is_ok_and(|value| value == "1");
    let requested_timed = request
        .as_object_mut()
        .map(|object| matches!(object.remove("_timings"), Some(Value::Bool(true))))
        .unwrap_or(false);
    let timed = env_timed || requested_timed;
    if timed {
        start_collection();
    }
    // 分发（panic → internal_error，受控差异 3）。
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        dispatch_value(backend, &request)
    }));
    let timings = if timed { take_collection() } else { Vec::new() };
    let envelope = match result {
        Ok(Ok(data)) => Envelope::ok(data),
        Ok(Err(error)) => Envelope::from_backend_error(&error),
        Err(_) => Envelope::from_backend_error(&internal_error()),
    };
    Ok((envelope, timings))
}

/// 编码响应行；有子阶段耗时时在 envelope 顶层附加内部 `_timings` 数组
/// （仅固定阶段/结果码与数值）。超出响应上限时回退为不带耗时的响应。
fn encode_timed_response(
    envelope: &Envelope,
    timings: &[StageMeasurement],
) -> Result<String, BackendError> {
    if timings.is_empty() {
        return encode_response(envelope);
    }
    if let Ok(mut value) = serde_json::to_value(envelope) {
        if let Some(object) = value.as_object_mut() {
            let items: Vec<Value> = timings
                .iter()
                .map(|measurement| {
                    let mut item = serde_json::Map::new();
                    item.insert(
                        "stage".to_string(),
                        Value::String(measurement.stage.to_string()),
                    );
                    item.insert(
                        "outcome".to_string(),
                        Value::String(measurement.outcome.to_string()),
                    );
                    item.insert(
                        "duration_ms".to_string(),
                        Value::from(measurement.duration_ms),
                    );
                    if let Some(cache_hit) = measurement.cache_hit {
                        item.insert("cache_hit".to_string(), Value::Bool(cache_hit));
                    }
                    if let Some(count) = measurement.count {
                        item.insert("count".to_string(), Value::from(count));
                    }
                    Value::Object(item)
                })
                .collect();
            object.insert("_timings".to_string(), Value::Array(items));
            if let Ok(line) = encode_line(&value) {
                return Ok(line);
            }
        }
    }
    encode_response(envelope)
}

/// 编码一个 envelope 为响应行（超尺寸 → `response_too_large` 兜底）。
fn encode_response(envelope: &Envelope) -> Result<String, BackendError> {
    match encode_line(envelope) {
        Ok(line) => Ok(line),
        Err(_) => encode_line(&Envelope::from_backend_error(&response_too_large())),
    }
}

/// 主循环（desktop_worker.py:104-137）：逐行读取 → 处理 → 写回；EOF/管道断裂
/// → `sign_out` 后退出。
pub fn run_stdio() {
    let mut backend = DesktopBackend::new();
    // `Stdin` 本体无 `read_until`；BufRead 在 `StdinLock` 上（两段绑定为官方
    // doctest 模式：锁的借用挂在 `stdin` 句柄上，生命周期覆盖整个循环）。
    let stdin = std::io::stdin();
    let mut input = stdin.lock();
    let mut output = std::io::stdout();
    loop {
        let mut line: Vec<u8> = Vec::new();
        match input.read_until(b'\n', &mut line) {
            Ok(0) => break, // EOF
            Ok(_) => {}
            Err(_) => {
                backend.sign_out();
                return;
            }
        }
        let (envelope, timings) = match process_line_timed(&mut backend, &line) {
            Ok(pair) => pair,
            // process_line_timed 只在编码前返回 Err 的情况不存在（错误已入 envelope）；
            // 此处兜底。
            Err(error) => (Envelope::from_backend_error(&error), Vec::new()),
        };
        let encoded = match encode_timed_response(&envelope, &timings) {
            Ok(encoded) => encoded,
            Err(error) => match encode_line(&Envelope::from_backend_error(&error)) {
                Ok(line) => line,
                Err(_) => {
                    backend.sign_out();
                    return;
                }
            },
        };
        if output.write_all(encoded.as_bytes()).is_err() || output.flush().is_err() {
            // BrokenPipe / OSError → sign_out（desktop_worker.py:135-137）。
            backend.sign_out();
            return;
        }
    }
    backend.sign_out();
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn backend() -> DesktopBackend {
        DesktopBackend::new()
    }

    #[test]
    fn bool_field_strictness() {
        let request = json!({"include_tags": true});
        assert!(bool_field(&request, "include_tags", false).unwrap());
        let request = json!({"include_tags": "yes"});
        assert_eq!(
            bool_field(&request, "include_tags", false).unwrap_err().code,
            ErrorCode::InvalidRequest
        );
        let request = json!({"include_tags": null});
        assert_eq!(
            bool_field(&request, "include_tags", false).unwrap_err().code,
            ErrorCode::InvalidRequest
        );
        let request = json!({});
        assert!(bool_field(&request, "include_tags", true).unwrap());
    }

    #[test]
    fn confirmed_requires_strict_true() {
        assert!(confirmed_field(&json!({"confirmed": true})));
        assert!(!confirmed_field(&json!({"confirmed": false})));
        assert!(!confirmed_field(&json!({"confirmed": 1})));
        assert!(!confirmed_field(&json!({"confirmed": "true"})));
        assert!(!confirmed_field(&json!({})));
    }

    #[test]
    fn opt_i64_excludes_bool_and_float() {
        assert_eq!(opt_i64_field(&json!({"run_id": 5}), "run_id"), Some(5));
        assert_eq!(opt_i64_field(&json!({"run_id": true}), "run_id"), None);
        assert_eq!(opt_i64_field(&json!({"run_id": 1.5}), "run_id"), None);
        assert_eq!(opt_i64_field(&json!({"run_id": "5"}), "run_id"), None);
        assert_eq!(opt_i64_field(&json!({"run_id": null}), "run_id"), None);
    }

    #[test]
    fn scope_extraction() {
        // 合法：snapshot
        let request = json!({"action": "tag_branch_associations", "sha": "a", "snapshot": "snap"});
        assert!(matches!(extract_scope(&request), Ok(AssocScope::Snapshot(_))));
        // 合法：run_id + attempt
        let request = json!({"action": "tag_branch_associations", "sha": "a", "run_id": 1, "attempt": 2});
        assert!(matches!(extract_scope(&request), Ok(AssocScope::Run { .. })));
        // 非法：混合作用域
        let request = json!({"action": "x", "snapshot": "s", "run_id": 1});
        assert_eq!(extract_scope(&request).unwrap_err().code, ErrorCode::InvalidRequest);
        // 非法：null 值
        let request = json!({"action": "x", "snapshot": null});
        assert_eq!(extract_scope(&request).unwrap_err().code, ErrorCode::InvalidRequest);
        // 非法：空作用域
        let request = json!({"action": "x", "sha": "a"});
        assert_eq!(extract_scope(&request).unwrap_err().code, ErrorCode::InvalidRequest);
    }

    #[test]
    fn unknown_action_is_not_found() {
        let mut backend = backend();
        let error = dispatch_value(&mut backend, &json!({"action": "no_such_action"})).unwrap_err();
        assert_eq!(error.code, ErrorCode::NotFound);
        assert_eq!(error.message, "The requested desktop action is not available.");
    }

    #[test]
    fn non_object_request_is_invalid() {
        let mut backend = backend();
        assert_eq!(
            dispatch_value(&mut backend, &json!("string")).unwrap_err().code,
            ErrorCode::InvalidRequest
        );
        assert_eq!(
            dispatch_value(&mut backend, &json!({"action": 123})).unwrap_err().code,
            ErrorCode::InvalidRequest
        );
    }

    #[test]
    fn release_and_sign_out_shapes() {
        let mut backend = backend();
        let released = dispatch_value(&mut backend, &json!({"action": "release_repository"})).unwrap();
        assert_eq!(released, json!({"released": true}));
        let signed_out = dispatch_value(&mut backend, &json!({"action": "sign_out"})).unwrap();
        assert_eq!(signed_out, json!({"signed_out": true}));
    }

    #[test]
    fn revalidate_without_reset_is_invalid() {
        let mut backend = backend();
        let error = dispatch_value(
            &mut backend,
            &json!({"action": "list_workflow_tag_runs", "revalidate_tags": true}),
        )
        .unwrap_err();
        assert_eq!(error.code, ErrorCode::InvalidRequest);
        assert_eq!(error.message, "Tag revalidation requires a Workflow reset.");
    }

    #[test]
    fn process_line_oversize_request() {
        let mut backend = backend();
        let line = format!("{}\n", "x".repeat(MAX_REQUEST_CHARS + 1));
        let error = process_line(&mut backend, line.as_bytes()).unwrap_err();
        assert_eq!(error.code, ErrorCode::RequestTooLarge);
    }

    #[test]
    fn process_line_invalid_json_and_utf8() {
        let mut backend = backend();
        let error = process_line(&mut backend, b"not json\n").unwrap_err();
        assert_eq!(error.code, ErrorCode::InvalidRequest);
        let error = process_line(&mut backend, &[b'{', b'"', 0xff, b'}', b'\n']).unwrap_err();
        assert_eq!(error.code, ErrorCode::InvalidRequest);
    }

    #[test]
    fn process_line_unconnected_action_maps_auth_required() {
        let mut backend = backend();
        // load_branches 在未连接时 → github_auth_required（backend 门槛）。
        let envelope = process_line(&mut backend, b"{\"action\":\"load_branches\"}\n").unwrap();
        match envelope {
            Envelope::Error(error) => {
                assert_eq!(error.error.code, ErrorCode::GithubAuthRequired);
            }
            other => panic!("expected error envelope, got {other:?}"),
        }
    }

    #[test]
    fn process_line_activity_needs_no_repository() {
        let mut backend = backend();
        let envelope = process_line(&mut backend, b"{\"action\":\"activity\"}\n").unwrap();
        match envelope {
            Envelope::Ok(ok) => {
                assert!(ok.data.get("records").is_some());
            }
            other => panic!("expected ok envelope, got {other:?}"),
        }
    }
    #[test]
    fn timed_request_returns_fixed_stage_measurements_without_reserved_key() {
        let mut backend = backend();
        let line = b"{\"action\":\"load_branches\",\"_timings\":true}\n";
        let Ok((envelope, timings)) = process_line_timed(&mut backend, line) else {
            panic!("timed request should succeed");
        };
        assert!(envelope_message(&envelope).is_some());
        assert!(
            timings.iter().any(|item| item.stage == "repo.observe"),
            "timings = {timings:?}"
        );
        assert!(timings.iter().any(|item| item.stage == "repo.check_checkout"));
    }

    fn envelope_message(envelope: &Envelope) -> Option<&str> {
        match envelope {
            Envelope::Error(error) => error.error.message.as_deref(),
            Envelope::Ok(_) => None,
        }
    }

    #[test]
    fn timed_response_encoding_is_fixed_and_sanitized() {
        let envelope = Envelope::error(
            ErrorCode::GithubAuthRequired,
            "Connect a local GitHub repository first.",
        );
        let timings = vec![StageMeasurement {
            stage: "repo.observe",
            outcome: "ok",
            cache_hit: Some(false),
            duration_ms: 7,
            count: Some(3),
        }];
        let Ok(line) = encode_timed_response(&envelope, &timings) else {
            panic!("timed response encoding should succeed");
        };
        let Ok(parsed) = serde_json::from_str::<Value>(line.trim_end()) else {
            panic!("timed response should be JSON");
        };
        assert_eq!(parsed["ok"], json!(false));
        assert_eq!(parsed["_timings"][0]["stage"], json!("repo.observe"));
        assert_eq!(parsed["_timings"][0]["outcome"], json!("ok"));
        assert_eq!(parsed["_timings"][0]["duration_ms"], json!(7));
        assert_eq!(parsed["_timings"][0]["cache_hit"], json!(false));
        assert_eq!(parsed["_timings"][0]["count"], json!(3));
        assert!(!line.contains("/home"));
        assert!(!line.contains("github.com"));
        assert!(!line.contains("synthetic"));
    }

    #[test]
    fn internal_timings_flag_does_not_break_scoped_request_validation() {
        let mut backend = backend();
        let line = b"{\"action\":\"tag_branch_associations\",\"sha\":\"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\",\"snapshot\":\"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\",\"_timings\":true}\n";
        let Ok(envelope) = process_line(&mut backend, line) else {
            panic!("scoped request should return an envelope");
        };
        match envelope {
            Envelope::Error(error) => {
                assert_ne!(error.error.code, ErrorCode::InvalidRequest);
            }
            other => panic!("expected unauthenticated error, got {other:?}"),
        }
    }

}
