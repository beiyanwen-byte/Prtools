//! `GitHubAPI`：远端 GitHub 操作（对齐 `prtools/app/github_api.py` 的
//! `GitHubAPI` 类 + 模块级 `_request` / `_next_page` / `_pr_summary`）。
//!
//! 仅接受来自本地 worker 的凭据；token 只存在于本结构与请求头中，
//! 不落入日志、错误文案或返回值（SAFE-03）。

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::Arc;
use std::time::{Duration, Instant};

use prtools_common::redact;
use prtools_common::stage_timing::StageTimer;
use prtools_proto::ErrorCode as EC;
use serde_json::{json, Value};

use crate::error::{map_transport_failure, ApiError};
use crate::transport::{Transport, TransportRequest};
use crate::url;
use crate::validate::{
    branch_valid, casefold, contains_word_ci, extract_environment, is_hex, is_login, is_repo_name,
    is_sha40, parse_workflow_timestamp, patch_is_complete, repo_parts, token_syntax_ok,
    WorkflowTimestamp, ARGO_SYNC_STEP, WORKFLOW_TERMINAL_CONCLUSIONS,
};
use crate::{MAX_COMMITS, MAX_FILES, MAX_OPERATION_SECONDS, MAX_PAGES, MAX_PATCH_BYTES, MAX_RESPONSE_BYTES, PAGE_SIZE};

const USER_AGENT: &str = "github-pr-tool";

/// 注入的 API origin（Python 硬编码 `https://api.github.com` 的可注入化）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct BaseOrigin {
    scheme: String,
    host: String,
    port: Option<u16>,
}

impl BaseOrigin {
    fn parse(base_url: &str) -> Result<Self, ApiError> {
        let parsed = url::parse_url(base_url)
            .ok_or_else(not_trusted)?;
        let port = parsed.explicit_port().map_err(|_| not_trusted())?;
        Ok(Self {
            scheme: parsed.scheme,
            host: parsed.host,
            port,
        })
    }

    /// Link 头识别用前缀（github_api.py:528 的 `<https://api.github.com/...>`）。
    fn link_prefix(&self) -> String {
        match self.port {
            Some(port) => format!("{}://{}:{port}", self.scheme, self.host),
            None => format!("{}://{}", self.scheme, self.host),
        }
    }
}

fn not_trusted() -> ApiError {
    ApiError::full(EC::GithubApiError, "GitHub API host is not trusted.", 502)
}

fn invalid_response(message: &'static str) -> ApiError {
    ApiError::full(EC::GithubInvalidResponse, message, 502)
}

fn comparison_entry_invalid() -> ApiError {
    invalid_response("GitHub returned an invalid comparison entry.")
}

fn environment_review_invalid() -> ApiError {
    invalid_response("GitHub returned an invalid environment review.")
}

/// Python `redact_text(value, limit)`：非字符串 → ""；截断语义由
/// `prtools_common::redact` 提供（脱敏先于截断）。
fn redact_field(value: Option<&Value>, limit: usize) -> String {
    value
        .and_then(Value::as_str)
        .map_or_else(String::new, |s| redact(s, limit))
}

/// 头大小写无关查找（Python `headers.get("Link", "")`）。
pub(crate) fn header_value(headers: &[(String, String)], name: &str) -> String {
    headers
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case(name))
        .map(|(_, v)| v.clone())
        .unwrap_or_default()
}

/// 手写 `_next_page`（github_api.py:455-489）：解析 Link 中的下一页，
/// 校验 origin、路径、查询参数序列与页上限。
pub(crate) fn next_page(
    headers: &[(String, String)],
    page: i64,
    path: &str,
    expected_params: &[(&str, &[&str])],
    repository_id: Option<i64>,
    base: &BaseOrigin,
) -> Result<Option<i64>, ApiError> {
    let link = header_value(headers, "Link");
    let targets = url::parse_link_targets(&link);
    let next_links: Vec<&str> = targets
        .iter()
        .filter(|(_, rel)| rel.split_whitespace().any(|w| w == "next"))
        .map(|(target, _)| target.as_str())
        .collect();
    if next_links.len() > 1 {
        return Err(ApiError::full(
            EC::PaginationInvalid,
            "GitHub returned an invalid pagination link.",
            502,
        ));
    }
    if next_links.is_empty() {
        if url::has_next_rel_marker(&link) {
            return Err(ApiError::full(
                EC::PaginationInvalid,
                "GitHub returned an invalid pagination link.",
                502,
            ));
        }
        return Ok(None);
    }
    let unsafe_link = || {
        ApiError::full(
            EC::PaginationInvalid,
            "GitHub returned an unsafe pagination link.",
            502,
        )
    };
    let sequence_link = || {
        ApiError::full(
            EC::PaginationInvalid,
            "GitHub returned an invalid pagination sequence.",
            502,
        )
    };
    let parsed = url::parse_url(next_links[0]).ok_or_else(unsafe_link)?;
    let link_port = parsed.explicit_port().map_err(|_| unsafe_link())?;
    // 允许的路径：原路径 + （有仓库 id 时的）/repositories/{id} 规范化路径
    let canonical_path: Option<String> = repository_id
        .filter(|&id| id > 0)
        .and_then(|id| canonical_repositories_suffix(path).map(|suffix| format!("/repositories/{id}{suffix}")));
    let mut allowed_paths: Vec<&str> = vec![path];
    if let Some(canonical) = canonical_path.as_deref() {
        allowed_paths.push(canonical);
    }
    let origin_ok = parsed.scheme == base.scheme
        && parsed.host == base.host
        && link_port == base.port
        && parsed.userinfo.is_none()
        && parsed.fragment.is_empty()
        && allowed_paths.contains(&parsed.path.as_str());
    if !origin_ok {
        return Err(unsafe_link());
    }
    // 查询串序列校验（parse_qs strict；缺 query 等价空表 → 键集不匹配）
    let query = url::parse_query_strict(parsed.query.as_deref().unwrap_or(""))
        .ok_or_else(sequence_link)?;
    let values = |key: &str| -> Option<&Vec<String>> {
        query.iter().find(|(k, _)| k == key).map(|(_, v)| v)
    };
    let mut expected_keys: BTreeSet<&str> = BTreeSet::from(["page", "per_page"]);
    for (key, _) in expected_params {
        expected_keys.insert(key);
    }
    let actual_keys: BTreeSet<&str> = query.iter().map(|(k, _)| k.as_str()).collect();
    let per_page_ok = values("per_page").is_some_and(|v| v.len() == 1 && v[0] == "100");
    let expected_ok = expected_params.iter().all(|(key, wanted)| {
        values(key).is_some_and(|v| {
            v.len() == wanted.len() && v.iter().zip(wanted.iter()).all(|(a, b)| a == b)
        })
    });
    let npage = values("page")
        .filter(|v| v.len() == 1)
        .and_then(|v| v[0].parse::<i64>().ok());
    let sequence_ok = actual_keys == expected_keys
        && per_page_ok
        && expected_ok
        && npage == Some(page + 1)
        && page < MAX_PAGES;
    if !sequence_ok {
        return Err(sequence_link());
    }
    Ok(npage)
}

/// 手写 github_api.py:472 的 `^/repos/[^/]+/[^/]+(?P<suffix>/.*)?$`：返回
/// `suffix`（空串或以 '/' 起始）。
fn canonical_repositories_suffix(path: &str) -> Option<String> {
    let rest = path.strip_prefix("/repos/")?;
    let mut parts = rest.splitn(3, '/');
    let owner = parts.next()?;
    let name = parts.next()?;
    if owner.is_empty() || name.is_empty() {
        return None;
    }
    match parts.next() {
        None => Some(String::new()),
        Some("") => Some("/".to_string()),
        Some(suffix) => Some(format!("/{suffix}")),
    }
}

/// 远端 GitHub 操作（一个已验证账号）。
///
/// 构造即校验 token 语法并设置 60 秒操作时限（github_api.py:492-500）；
/// `base_url` / `Transport` 可注入（mock、离线测试）。
pub struct GitHubAPI {
    token: String,
    base_url: String,
    base: BaseOrigin,
    transport: Arc<dyn Transport>,
    deadline: Instant,
    repository_ids: RefCell<HashMap<(String, String), i64>>,
}

impl std::fmt::Debug for GitHubAPI {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GitHubAPI")
            .field("base_url", &self.base_url)
            .field("deadline", &self.deadline)
            .finish_non_exhaustive()
    }
}

/// 固定 HTTP 阶段名（只按方法与路径形状归类，绝不记录仓库/分支/查询值）。
fn api_stage(method: &str, path: &str) -> &'static str {
    if path == "/user" {
        return "api.http.identity";
    }
    if path.starts_with("/repos/") {
        if path.contains("/compare/") {
            return "api.http.compare";
        }
        if path.contains("/matching-refs/") {
            return "api.http.branch_tips";
        }
        if path.contains("/actions/runs") {
            return if method == "GET" {
                "api.http.workflow_runs"
            } else {
                "api.http.workflow_write"
            };
        }
        if path.contains("/pulls") {
            return if method == "GET" {
                "api.http.pr_list"
            } else {
                "api.http.pr_write"
            };
        }
        if path.contains("/git/") {
            return if method == "GET" {
                "api.http.git_read"
            } else {
                "api.http.git_write"
            };
        }
        if path.trim_matches('/').split('/').count() == 3 {
            return "api.http.repository_metadata";
        }
        return "api.http.repo_other";
    }
    "api.http.other"
}

impl GitHubAPI {
    /// 默认 origin `https://api.github.com` + 真实 HTTP 传输。
    pub fn new(token: &str) -> Result<Self, ApiError> {
        Self::with_base_url(token, "https://api.github.com")
    }

    /// 可注入 base_url（mock / 自建网关）+ 真实 HTTP 传输。
    pub fn with_base_url(token: &str, base_url: &str) -> Result<Self, ApiError> {
        let transport: Arc<dyn Transport> = Arc::new(crate::transport::HttpTransport::new()?);
        Self::with_transport(token, base_url, transport)
    }

    /// 可注入 base_url + 可注入传输层（Python 测试 patch `_opener` 的等价物）。
    pub fn with_transport(
        token: &str,
        base_url: &str,
        transport: Arc<dyn Transport>,
    ) -> Result<Self, ApiError> {
        Self::assemble(token, base_url, transport, Instant::now() + Duration::from_secs(MAX_OPERATION_SECONDS))
    }

    fn assemble(
        token: &str,
        base_url: &str,
        transport: Arc<dyn Transport>,
        deadline: Instant,
    ) -> Result<Self, ApiError> {
        if !token_syntax_ok(token) {
            return Err(ApiError::full(
                EC::GithubAuthRequired,
                "Sign in to GitHub before using online PR actions.",
                401,
            ));
        }
        let base_url = base_url.trim_end_matches('/');
        let base = BaseOrigin::parse(base_url)?;
        Ok(Self {
            token: token.to_string(),
            base_url: base_url.to_string(),
            base,
            transport,
            deadline,
            repository_ids: RefCell::new(HashMap::new()),
        })
    }

    // ---- 请求核心（github_api.py:359-387, 502-507） ----

    /// `_get`：时限检查 + 默认方法选择（有 body → POST）。
    fn get(
        &self,
        path: &str,
        body: Option<&Value>,
        write: bool,
        method: Option<&str>,
    ) -> Result<(Value, Vec<(String, String)>), ApiError> {
        let remaining = self
            .deadline
            .checked_duration_since(Instant::now())
            .unwrap_or(Duration::ZERO);
        if remaining.is_zero() {
            return Err(ApiError::with_status(EC::GithubOperationTimeout, 504));
        }
        let timeout = remaining.min(Duration::from_secs(20));
        let method = method.unwrap_or(if body.is_some() { "POST" } else { "GET" });
        self.request(method, path, body, write, timeout)
    }

    /// `_request`：origin 校验、固定头、有界读取、固定错误映射。
    fn request(
        &self,
        method: &str,
        path: &str,
        body: Option<&Value>,
        write: bool,
        timeout: Duration,
    ) -> Result<(Value, Vec<(String, String)>), ApiError> {
        if !path.starts_with('/') {
            return Err(not_trusted());
        }
        let full_url = format!("{}{}", self.base_url, path);
        // Python 校验 scheme/hostname/port（github_api.py:360-362）；
        // 可注入化后等价校验为「目标 origin == 注入 origin」。
        let parsed = url::parse_url(&full_url).ok_or_else(not_trusted)?;
        let port = parsed.explicit_port().map_err(|_| not_trusted())?;
        if parsed.scheme != self.base.scheme
            || parsed.host != self.base.host
            || port != self.base.port
        {
            return Err(not_trusted());
        }
        let data = body.map(|b| serde_json::to_vec(b).expect("JSON body serializes"));
        let headers = vec![
            ("Authorization".to_string(), format!("Bearer {}", self.token)),
            ("Accept".to_string(), "application/vnd.github+json".to_string()),
            ("Content-Type".to_string(), "application/json".to_string()),
            ("User-Agent".to_string(), USER_AGENT.to_string()),
            ("X-GitHub-Api-Version".to_string(), crate::API_VERSION.to_string()),
        ];
        let transport_request = TransportRequest {
            method: method.to_string(),
            url: full_url,
            headers,
            body: data,
            write,
            timeout,
            max_response_bytes: MAX_RESPONSE_BYTES,
        };
        let timer = StageTimer::start(api_stage(method, path));
        let transport_result = self.transport.request(transport_request);
        timer.finish(
            if transport_result.is_ok() { "ok" } else { "api_error" },
            None,
            None,
        );
        match transport_result {
            Ok(success) => {
                let payload = parse_json_body(&success.body).map_err(|error| {
                    // Python：读响应失败的 APIError 在写模式下归入写入不确定
                    //（github_api.py:376-382；TooLarge 同理见 error.rs）。
                    if write {
                        ApiError::with_status(EC::GithubWriteUncertain, 502)
                    } else {
                        error
                    }
                })?;
                Ok((payload, success.headers))
            }
            Err(failure) => Err(map_transport_failure(failure, write)),
        }
    }

    // ---- 内部辅助（github_api.py:509-530） ----

    /// `_page`：页码 1..=20。
    fn check_page(page: i64) -> Result<(), ApiError> {
        if !(1..=MAX_PAGES).contains(&page) {
            return Err(ApiError::new(EC::InvalidPage));
        }
        Ok(())
    }

    /// `_repository_id`：按 (owner.lower, name.lower) 缓存仓库 id。
    fn repository_id(&self, repository: &str) -> Result<i64, ApiError> {
        let (owner, name) = repo_parts(repository)?;
        let key = (owner.to_lowercase(), name.to_lowercase());
        if let Some(id) = self.repository_ids.borrow().get(&key) {
            return Ok(*id);
        }
        let (payload, _) = self.get(
            &format!("/repos/{}/{}", url::quote(owner, ""), url::quote(name, "")),
            None,
            false,
            None,
        )?;
        let id = payload.get("id").and_then(Value::as_i64);
        match id {
            Some(id) if id > 0 => {
                self.repository_ids.borrow_mut().insert(key, id);
                Ok(id)
            }
            _ => Err(invalid_response("GitHub returned invalid repository metadata.")),
        }
    }

    /// `_repository_id_for_pagination`：仅当 Link 带 /repositories/{id}/ 时才查。
    fn repository_id_for_pagination(
        &self,
        headers: &[(String, String)],
        repository: &str,
    ) -> Result<Option<i64>, ApiError> {
        let link = header_value(headers, "Link");
        if url::has_repository_id_link(&link, &self.base.link_prefix()) {
            Ok(Some(self.repository_id(repository)?))
        } else {
            Ok(None)
        }
    }

    /// `_branch_tips`：选中分支名 → 当前远端 sha（github_api.py:780-781）。
    fn branch_tips(
        &self,
        repository: &str,
        selected: &BTreeSet<&str>,
    ) -> Result<BTreeMap<String, String>, ApiError> {
        let mut out = BTreeMap::new();
        for name in selected {
            let tip = self.branch_tip(repository, name)?;
            let sha = tip
                .get("sha")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string();
            out.insert((*name).to_string(), sha);
        }
        Ok(out)
    }

    // ---- 13 个公开业务方法 ----

    /// `repositories`（github_api.py:532-548）。
    pub fn repositories(&self, page: i64) -> Result<Value, ApiError> {
        Self::check_page(page)?;
        let path = "/user/repos";
        let (payload, headers) =
            self.get(&format!("{path}?per_page={PAGE_SIZE}&page={page}"), None, false, None)?;
        let list = payload
            .as_array()
            .ok_or_else(|| invalid_response("GitHub did not return a repository list."))?;
        let mut items = Vec::with_capacity(list.len());
        for item in list {
            let obj = item
                .as_object()
                .ok_or_else(|| invalid_response("GitHub returned an invalid repository entry."))?;
            let owner = obj
                .get("owner")
                .and_then(Value::as_object)
                .and_then(|o| o.get("login"))
                .and_then(Value::as_str);
            let name = obj.get("name").and_then(Value::as_str);
            let private = obj.get("private").and_then(Value::as_bool);
            let (owner, name, private) = match (owner, name, private) {
                (Some(o), Some(n), Some(p)) if is_login(o) && is_repo_name(n) => (o, n, p),
                _ => {
                    return Err(invalid_response(
                        "GitHub returned an invalid repository entry.",
                    ))
                }
            };
            items.push(json!({"full_name": format!("{owner}/{name}"), "private": private}));
        }
        let next = next_page(&headers, page, path, &[], None, &self.base)?;
        Ok(json!({
            "repositories": items,
            "page": page,
            "next_page": next,
            "complete": next.is_none(),
        }))
    }

    /// `branches`（github_api.py:550-568）。
    pub fn branches(&self, repository: &str, page: i64) -> Result<Value, ApiError> {
        let (owner, name) = repo_parts(repository)?;
        Self::check_page(page)?;
        let path = format!(
            "/repos/{}/{}/branches",
            url::quote(owner, ""),
            url::quote(name, "")
        );
        let (payload, headers) =
            self.get(&format!("{path}?per_page={PAGE_SIZE}&page={page}"), None, false, None)?;
        let list = payload
            .as_array()
            .ok_or_else(|| invalid_response("GitHub did not return a branch list."))?;
        let mut branches = Vec::with_capacity(list.len());
        for item in list {
            let obj = item
                .as_object()
                .ok_or_else(|| invalid_response("GitHub returned an invalid branch entry."))?;
            let branch = obj.get("name").and_then(Value::as_str);
            let sha = obj
                .get("commit")
                .and_then(Value::as_object)
                .and_then(|c| c.get("sha"))
                .and_then(Value::as_str);
            match (branch, sha) {
                (Some(b), Some(s)) if branch_valid(b) && is_hex(s, 7, 64) => {
                    branches.push(json!({"name": b, "sha": s}));
                }
                _ => {
                    return Err(invalid_response(
                        "GitHub returned an invalid branch entry.",
                    ))
                }
            }
        }
        let full_name = format!("{owner}/{name}");
        let repository_id = self.repository_id_for_pagination(&headers, &full_name)?;
        let next = next_page(&headers, page, &path, &[], repository_id, &self.base)?;
        Ok(json!({
            "repository": full_name,
            "branches": branches,
            "page": page,
            "next_page": next,
            "complete": next.is_none(),
        }))
    }

    /// `workflow_runs`（github_api.py:570-615）。
    pub fn workflow_runs(
        &self,
        repository: &str,
        page: i64,
        workflow_name: &str,
    ) -> Result<Value, ApiError> {
        let (owner, name) = repo_parts(repository)?;
        Self::check_page(page)?;
        let workflow_name = workflow_name.trim();
        if workflow_name.is_empty() {
            return Err(ApiError::full(EC::InvalidRequest, "Select a valid workflow name.", 400));
        }
        let workflow_ref = if !workflow_name.contains('.') {
            format!("{}.yaml", url::quote(workflow_name, ""))
        } else {
            url::quote(workflow_name, "").to_string()
        };
        let path = format!(
            "/repos/{}/{}/actions/workflows/{}/runs",
            url::quote(owner, ""),
            url::quote(name, ""),
            workflow_ref
        );
        let (payload, headers) = match self
            .get(&format!("{path}?per_page={PAGE_SIZE}&page={page}"), None, false, None)
        {
            Ok(ok) => ok,
            Err(error) if error.status == 404 => {
                return Err(ApiError::full(
                    EC::WorkflowUnavailable,
                    "Workflow not found or Actions access is unavailable.",
                    404,
                ));
            }
            Err(error) => return Err(error),
        };
        let runs_obj = payload
            .as_object()
            .ok_or_else(|| invalid_response("GitHub returned an invalid workflow run list."))?;
        let runs_list = runs_obj
            .get("workflow_runs")
            .and_then(Value::as_array)
            .ok_or_else(|| invalid_response("GitHub returned an invalid workflow run list."))?;
        let mut runs = Vec::with_capacity(runs_list.len());
        for item in runs_list {
            let obj = item
                .as_object()
                .ok_or_else(|| invalid_response("GitHub returned an invalid workflow run."))?;
            let run_id = obj.get("id").and_then(Value::as_i64);
            let number = obj.get("run_number").and_then(Value::as_i64);
            let head_ref = obj.get("head_branch").and_then(Value::as_str);
            let head_sha = obj.get("head_sha").and_then(Value::as_str);
            let (run_id, number, head_ref, head_sha) = match (run_id, number, head_ref, head_sha) {
                (Some(id), Some(n), Some(r), Some(s))
                    if id > 0 && n > 0 && branch_valid(r) && is_sha40(s) =>
                {
                    (id, n, r, s)
                }
                // GitHub 可能返回无 head ref 的 run（如已删除的 ref），
                // 无法与当前 tag 核对，跳过（github_api.py:595-597）。
                _ => continue,
            };
            let attempt = obj
                .get("run_attempt")
                .and_then(Value::as_i64)
                .filter(|a| *a > 0)
                .unwrap_or(1);
            let actor_login = obj.get("actor").and_then(Value::as_object).and_then(|a| a.get("login"));
            runs.push(json!({
                "id": run_id,
                "run_number": number,
                "run_attempt": attempt,
                "ref": head_ref,
                "sha": head_sha,
                "event": redact_field(obj.get("event"), 40),
                "status": redact_field(obj.get("status"), 40),
                "conclusion": redact_field(obj.get("conclusion"), 40),
                "created_at": redact_field(obj.get("created_at"), 64),
                "actor": redact_field(actor_login, 39),
                "url": format!("https://github.com/{owner}/{name}/actions/runs/{run_id}"),
            }));
        }
        let repository_id = self.repository_id_for_pagination(&headers, repository)?;
        let link = header_value(&headers, "Link");
        let (next, scan_limited) =
            if page == MAX_PAGES && !headers.is_empty() && url::has_next_rel_marker(&link) {
                (None, true)
            } else {
                (next_page(&headers, page, &path, &[], repository_id, &self.base)?, false)
            };
        Ok(json!({"runs": runs, "next_page": next, "scan_limited": scan_limited}))
    }

    /// `workflow_run_jobs`（github_api.py:617-683）：跨页收集 deploy job，
    /// 校验时间字段并降级坏时间（不失败、不回显原值）。
    pub fn workflow_run_jobs(&self, repository: &str, run_id: i64) -> Result<Value, ApiError> {
        let (owner, name) = repo_parts(repository)?;
        if run_id <= 0 {
            return Err(ApiError::full(EC::InvalidRequest, "Select a valid workflow run.", 400));
        }
        let path = format!(
            "/repos/{}/{}/actions/runs/{run_id}/jobs",
            url::quote(owner, ""),
            url::quote(name, "")
        );
        let mut jobs: Vec<Value> = Vec::new();
        let mut page: i64 = 1;
        loop {
            let (payload, headers) =
                self.get(&format!("{path}?per_page={PAGE_SIZE}&page={page}"), None, false, None)?;
            let obj = payload
                .as_object()
                .ok_or_else(|| invalid_response("GitHub returned an invalid workflow job list."))?;
            let jobs_list = obj
                .get("jobs")
                .and_then(Value::as_array)
                .ok_or_else(|| invalid_response("GitHub returned an invalid workflow job list."))?;
            for item in jobs_list {
                let job = item.as_object().ok_or_else(|| {
                    invalid_response("GitHub returned an invalid workflow job.")
                })?;
                let raw_name = job
                    .get("name")
                    .and_then(Value::as_str)
                    .ok_or_else(|| invalid_response("GitHub returned an invalid workflow job."))?;
                let name_text = redact(raw_name, 300);
                if !contains_word_ci(&name_text, "deploy") {
                    continue;
                }
                let environment = extract_environment(&name_text);
                let status = redact_field(job.get("status"), 40);
                let conclusion = redact_field(job.get("conclusion"), 40);
                let state = if status == "completed" {
                    if conclusion.is_empty() { "unknown" } else { conclusion.as_str() }
                } else if matches!(
                    status.as_str(),
                    "waiting" | "queued" | "requested" | "pending"
                ) {
                    "waiting"
                } else if status == "in_progress" {
                    "in_progress"
                } else {
                    "unknown"
                };
                // 终态与时间字段使用原始值判定（redact 之后的文本仅用于 state）
                let raw_status = job.get("status");
                let raw_conclusion = job.get("conclusion");
                let terminal = raw_status.and_then(Value::as_str) == Some("completed")
                    && raw_conclusion
                        .and_then(Value::as_str)
                        .is_some_and(|c| WORKFLOW_TERMINAL_CONCLUSIONS.contains(&c));
                let mut started_at: Option<WorkflowTimestamp> = None;
                let mut completed_at: Option<WorkflowTimestamp> = None;
                if terminal {
                    started_at = parse_workflow_timestamp(job.get("started_at"));
                    completed_at = parse_workflow_timestamp(job.get("completed_at"));
                    if let (Some(c), Some(s)) = (completed_at, started_at) {
                        if c < s {
                            completed_at = None;
                        }
                    }
                }
                let successful =
                    terminal && raw_conclusion.and_then(Value::as_str) == Some("success");
                let mut sync_confirmed = false;
                let mut sync_completed_at: Option<WorkflowTimestamp> = None;
                if let Some(steps) = job.get("steps").and_then(Value::as_array) {
                    for step in steps {
                        let Some(step_obj) = step.as_object() else {
                            continue;
                        };
                        let Some(step_name) = step_obj.get("name").and_then(Value::as_str) else {
                            continue;
                        };
                        if casefold(step_name) != ARGO_SYNC_STEP
                            || step_obj.get("status").and_then(Value::as_str) != Some("completed")
                            || step_obj.get("conclusion").and_then(Value::as_str) != Some("success")
                        {
                            continue;
                        }
                        sync_confirmed = true;
                        if !successful {
                            break;
                        }
                        let Some(step_end) = parse_workflow_timestamp(step_obj.get("completed_at"))
                        else {
                            continue;
                        };
                        let step_start = parse_workflow_timestamp(step_obj.get("started_at"));
                        if step_start.is_some_and(|s| step_end < s)
                            || started_at.is_some_and(|s| step_end < s)
                            || completed_at.is_some_and(|c| step_end > c)
                        {
                            continue;
                        }
                        if sync_completed_at.is_none_or(|current| step_end > current) {
                            sync_completed_at = Some(step_end);
                        }
                    }
                }
                jobs.push(json!({
                    "environment": environment.unwrap_or_default(),
                    "job_name": name_text,
                    "state": state,
                    "sync_confirmed": sync_confirmed,
                    "completed_at": completed_at.map(|t| t.iso_utc()),
                    "sync_completed_at": sync_completed_at.map(|t| t.iso_utc()),
                }));
            }
            let repository_id = self.repository_id_for_pagination(&headers, repository)?;
            let following =
                next_page(&headers, page, &path, &[], repository_id, &self.base)?;
            match following {
                None => return Ok(Value::Array(jobs)),
                Some(next) => page = next,
            }
        }
    }

    /// `workflow_run_approvals`（github_api.py:685-715）：只读取环境审查历史，
    /// 不携带评论字段，记录数有界。
    pub fn workflow_run_approvals(&self, repository: &str, run_id: i64) -> Result<Value, ApiError> {
        let (owner, name) = repo_parts(repository)?;
        if run_id <= 0 {
            return Err(ApiError::full(EC::InvalidRequest, "Select a valid workflow run.", 400));
        }
        let path = format!(
            "/repos/{}/{}/actions/runs/{run_id}/approvals",
            url::quote(owner, ""),
            url::quote(name, "")
        );
        let (payload, _) = self.get(&path, None, false, None)?;
        let list = payload
            .as_array()
            .ok_or_else(|| invalid_response("GitHub did not return environment review history."))?;
        let mut truncated = list.len() > 200;
        let mut records: Vec<Value> = Vec::new();
        for review in list.iter().take(200) {
            let obj = review.as_object().ok_or_else(environment_review_invalid)?;
            let state = obj
                .get("state")
                .and_then(Value::as_str)
                .ok_or_else(environment_review_invalid)?;
            if !matches!(state, "approved" | "rejected" | "pending") {
                return Err(environment_review_invalid());
            }
            let login = obj
                .get("user")
                .and_then(Value::as_object)
                .and_then(|u| u.get("login"))
                .and_then(Value::as_str);
            let environments = obj.get("environments").and_then(Value::as_array);
            let (login, environments) = match (login, environments) {
                (Some(l), Some(e)) if is_login(l) => (l, e),
                _ => return Err(environment_review_invalid()),
            };
            if environments.len() > 50 {
                truncated = true;
            }
            for environment in environments.iter().take(50) {
                let value = environment
                    .as_object()
                    .and_then(|e| e.get("name"))
                    .and_then(Value::as_str);
                let value = match value {
                    Some(v) if !v.trim().is_empty() && v.chars().count() <= 300 => v,
                    _ => return Err(environment_review_invalid()),
                };
                if records.len() >= 500 {
                    truncated = true;
                    break;
                }
                records.push(json!({
                    "environment": redact(value, 300),
                    "state": state,
                    "user": login,
                }));
            }
        }
        Ok(json!({"records": records, "truncated": truncated}))
    }

    /// `branch_tip`（github_api.py:717-734）。
    pub fn branch_tip(&self, repository: &str, branch: &str) -> Result<Value, ApiError> {
        let (owner, name) = repo_parts(repository)?;
        if !branch_valid(branch) {
            return Err(ApiError::new(EC::InvalidBranch));
        }
        let path = format!(
            "/repos/{}/{}/branches/{}",
            url::quote(owner, ""),
            url::quote(name, ""),
            url::quote(branch, "/")
        );
        let (payload, _) = match self.get(&path, None, false, None) {
            Ok(ok) => ok,
            Err(error) if error.status == 404 => {
                return Err(ApiError::full(
                    EC::BranchNotFound,
                    "The selected remote branch no longer exists.",
                    404,
                ));
            }
            Err(error) => return Err(error),
        };
        let obj = payload.as_object();
        let got_name = obj.and_then(|o| o.get("name")).and_then(Value::as_str);
        let got_sha = obj
            .and_then(|o| o.get("commit"))
            .and_then(Value::as_object)
            .and_then(|c| c.get("sha"))
            .and_then(Value::as_str);
        match (got_name, got_sha) {
            (Some(n), Some(s)) if n == branch && is_sha40(s) => {
                Ok(json!({"name": branch, "sha": s}))
            }
            _ => Err(invalid_response("GitHub returned invalid branch metadata.")),
        }
    }

    /// `workflow_files`（github_api.py:736-744）。
    pub fn workflow_files(&self, repository: &str) -> Result<Value, ApiError> {
        let (owner, name) = repo_parts(repository)?;
        let path = format!(
            "/repos/{}/{}/contents/.github/workflows",
            url::quote(owner, ""),
            url::quote(name, "")
        );
        let (payload, _) = self.get(&path, None, false, None)?;
        let entries = payload
            .as_array()
            .ok_or_else(|| invalid_response("Cannot verify the default branch workflows."))?;
        if entries.len() >= 1000 {
            return Err(invalid_response("Cannot verify the default branch workflows."));
        }
        let mut names = Vec::with_capacity(entries.len());
        for item in entries {
            let obj = item
                .as_object()
                .ok_or_else(|| invalid_response("Cannot verify the default branch workflows."))?;
            let file_name = obj
                .get("name")
                .and_then(Value::as_str)
                .ok_or_else(|| invalid_response("Cannot verify the default branch workflows."))?;
            if obj.get("type").and_then(Value::as_str) == Some("file") {
                names.push(Value::String(file_name.to_string()));
            }
        }
        Ok(Value::Array(names))
    }

    /// `create_tag`（github_api.py:746-778）：先查 ref 防重名，再原子创建。
    pub fn create_tag(&self, repository: &str, tag: &str, sha: &str) -> Result<Value, ApiError> {
        let (owner, name) = repo_parts(repository)?;
        if !branch_valid(tag) || !is_sha40(sha) {
            return Err(ApiError::full(
                EC::InvalidTag,
                "Enter a valid tag name and target commit.",
                400,
            ));
        }
        let full_ref = format!("refs/tags/{tag}");
        let ref_path = format!(
            "/repos/{}/{}/git/ref/tags/{}",
            url::quote(owner, ""),
            url::quote(name, ""),
            url::quote(tag, "/")
        );
        match self.get(&ref_path, None, false, None) {
            Err(error) if error.status == 404 => {} // 不存在 → 继续创建
            Err(error) => return Err(error),
            Ok((existing, _)) => {
                let got_ref = existing
                    .as_object()
                    .and_then(|o| o.get("ref"))
                    .and_then(Value::as_str);
                if got_ref == Some(full_ref.as_str()) {
                    return Err(ApiError::full(
                        EC::TagExists,
                        "A tag with that name already exists on GitHub.",
                        409,
                    ));
                }
                return Err(invalid_response("GitHub returned an unexpected tag reference."));
            }
        }
        let create_path = format!(
            "/repos/{}/{}/git/refs",
            url::quote(owner, ""),
            url::quote(name, "")
        );
        let body = json!({"ref": full_ref, "sha": sha});
        let (payload, _) = match self.get(&create_path, Some(&body), true, Some("POST")) {
            Ok(ok) => ok,
            Err(error) if error.status == 422 => {
                return Err(ApiError::full(
                    EC::TagExists,
                    "A tag with that name already exists on GitHub.",
                    409,
                ));
            }
            Err(error) => return Err(error),
        };
        let got_ref = payload
            .as_object()
            .and_then(|o| o.get("ref"))
            .and_then(Value::as_str);
        let got_sha = payload
            .as_object()
            .and_then(|o| o.get("object"))
            .and_then(Value::as_object)
            .and_then(|o| o.get("sha"))
            .and_then(Value::as_str);
        if got_ref != Some(full_ref.as_str()) || got_sha != Some(sha) {
            return Err(ApiError::full(
                EC::GithubWriteUncertain,
                "GitHub did not confirm the tag. Inspect before retrying.",
                502,
            ));
        }
        Ok(json!({"created": true, "tag": tag, "sha": sha}))
    }

    /// `compare`（github_api.py:783-884）：远端比较 + 上限 + 完整性判定。
    #[allow(clippy::too_many_lines)]
    pub fn compare(&self, repository: &str, base: &str, source: &str) -> Result<Value, ApiError> {
        let (owner, name) = repo_parts(repository)?;
        if !branch_valid(base) || !branch_valid(source) || base == source {
            return Err(ApiError::full(
                EC::InvalidBranch,
                "Select distinct, valid remote branches.",
                400,
            ));
        }
        let selected: BTreeSet<&str> = [base, source].into_iter().collect();
        let before = self.branch_tips(repository, &selected)?;
        for key in &selected {
            let sha = before.get(*key).map(String::as_str).unwrap_or("");
            if !is_sha40(sha) {
                return Err(ApiError::new(EC::ComparisonIncomplete));
            }
        }
        let before_base = before.get(base).cloned().unwrap_or_default();
        let before_source = before.get(source).cloned().unwrap_or_default();
        let path = format!(
            "/repos/{}/{}/compare/{}...{}",
            url::quote(owner, ""),
            url::quote(name, ""),
            url::quote(base, "/"),
            url::quote(source, "/")
        );
        let (payload, mut headers) =
            self.get(&format!("{path}?per_page={PAGE_SIZE}&page=1"), None, false, None)?;
        let obj = payload
            .as_object()
            .ok_or_else(|| invalid_response("GitHub did not return a remote comparison."))?;
        let files = obj
            .get("files")
            .and_then(Value::as_array)
            .ok_or_else(|| invalid_response("GitHub did not return a remote comparison."))?;
        let commits_list = obj
            .get("commits")
            .and_then(Value::as_array)
            .ok_or_else(|| invalid_response("GitHub did not return a remote comparison."))?;
        let mut commits: Vec<Value> = commits_list.clone();
        let total = obj.get("total_commits").and_then(Value::as_i64);
        // GitHub 可能缺 head_commit，因此两侧仅在响应实际携带时核对；
        // 比较前后的 branch-tip 复查仍能发现比较期间移动的分支。
        let base_sha = obj
            .get("base_commit")
            .and_then(Value::as_object)
            .and_then(|c| c.get("sha"));
        if let Some(base_sha) = base_sha {
            if base_sha.as_str() != Some(before_base.as_str()) {
                return Err(ApiError::full(
                    EC::BranchChanged,
                    "A remote branch changed during comparison. Reload and compare again.",
                    400,
                ));
            }
        }
        let mut head_sha = obj
            .get("head_commit")
            .and_then(Value::as_object)
            .and_then(|c| c.get("sha"))
            .cloned();
        if head_sha.is_none()
            && total.is_some()
            && total == Some(commits.len() as i64)
            && !commits.is_empty()
        {
            head_sha = commits
                .last()
                .and_then(|c| c.as_object())
                .and_then(|c| c.get("sha"))
                .cloned();
        }
        if let Some(head_sha) = &head_sha {
            if head_sha.as_str() != Some(before_source.as_str()) {
                return Err(ApiError::full(
                    EC::BranchChanged,
                    "A remote branch changed during comparison. Reload and compare again.",
                    400,
                ));
            }
        }
        let mut page: i64 = 1;
        while let Some(total) = total {
            // Python：len(commits) < min(total, MAX_COMMITS)；total 非正时不翻页
            if commits.len() as i64 >= total.min(MAX_COMMITS as i64) {
                break;
            }
            let repository_id = self.repository_id_for_pagination(&headers, repository)?;
            let following = match next_page(&headers, page, &path, &[], repository_id, &self.base)? {
                Some(next) => next,
                None => break,
            };
            let (data, new_headers) =
                self.get(&format!("{path}?per_page={PAGE_SIZE}&page={following}"), None, false, None)?;
            headers = new_headers;
            let data_obj = data
                .as_object()
                .ok_or_else(|| ApiError::full(
                    EC::ComparisonIncomplete,
                    "GitHub returned inconsistent comparison pages.",
                    502,
                ))?;
            let data_commits = data_obj
                .get("commits")
                .and_then(Value::as_array)
                .ok_or_else(|| ApiError::full(
                    EC::ComparisonIncomplete,
                    "GitHub returned inconsistent comparison pages.",
                    502,
                ))?;
            if data_obj.get("total_commits").and_then(Value::as_i64) != Some(total) {
                return Err(ApiError::full(
                    EC::ComparisonIncomplete,
                    "GitHub returned inconsistent comparison pages.",
                    502,
                ));
            }
            commits.extend(data_commits.iter().cloned());
            page = following;
            if page >= 3 {
                break;
            }
        }
        let repository_id = self.repository_id_for_pagination(&headers, repository)?;
        let commits_complete = total
            .is_some_and(|t| t == commits.len() as i64 && t < MAX_COMMITS as i64)
            && next_page(&headers, page, &path, &[], repository_id, &self.base)?.is_none();
        let after = self.branch_tips(repository, &selected)?;
        if before != after {
            return Err(ApiError::full(
                EC::BranchChanged,
                "A remote branch changed during comparison. Reload and compare again.",
                400,
            ));
        }
        let files_complete = files.len() < MAX_FILES;
        let mut result_files = Vec::with_capacity(files.len().min(MAX_FILES));
        for item in files.iter().take(MAX_FILES) {
            let f_obj = item.as_object().ok_or_else(comparison_entry_invalid)?;
            let filename = f_obj
                .get("filename")
                .and_then(Value::as_str)
                .ok_or_else(comparison_entry_invalid)?;
            if filename.chars().count() > 4096 {
                return Err(comparison_entry_invalid());
            }
            let patch = f_obj.get("patch").filter(|v| !v.is_null());
            let mut patch_out: Option<String> = None;
            let mut patch_status = "unavailable";
            match patch {
                None => {}
                Some(Value::String(text)) => {
                    patch_status = "available";
                    if text.len() > MAX_PATCH_BYTES {
                        patch_status = "oversized";
                    } else if !patch_is_complete(text, item) {
                        patch_status = "unavailable";
                    } else {
                        patch_out = Some(text.to_string());
                    }
                }
                Some(_) => return Err(comparison_entry_invalid()),
            }
            result_files.push(json!({
                "filename": redact(filename, 4096),
                "status": f_obj.get("status").and_then(Value::as_str).unwrap_or(""),
                "additions": f_obj.get("additions").and_then(Value::as_i64),
                "deletions": f_obj.get("deletions").and_then(Value::as_i64),
                "changes": f_obj.get("changes").and_then(Value::as_i64),
                "patch": patch_out,
                "patch_status": patch_status,
            }));
        }
        let mut result_commits = Vec::with_capacity(commits.len().min(MAX_COMMITS));
        for item in commits.iter().take(MAX_COMMITS) {
            let sha = item
                .as_object()
                .and_then(|o| o.get("sha"))
                .and_then(Value::as_str);
            let sha = match sha {
                Some(s) if is_hex(s, 7, 64) => s,
                _ => return Err(comparison_entry_invalid()),
            };
            let message = item
                .as_object()
                .and_then(|o| o.get("commit"))
                .and_then(Value::as_object)
                .and_then(|c| c.get("message"))
                .and_then(Value::as_str)
                .unwrap_or("");
            result_commits.push(json!({"sha": sha, "message": redact(message, 2000)}));
        }
        let status = obj
            .get("status")
            .and_then(Value::as_str)
            .filter(|s| matches!(*s, "identical" | "ahead" | "behind" | "diverged"));
        let ahead_by = obj
            .get("ahead_by")
            .and_then(Value::as_i64)
            .filter(|v| (0..=10_000_000).contains(v));
        let behind_by = obj
            .get("behind_by")
            .and_then(Value::as_i64)
            .filter(|v| (0..=10_000_000).contains(v));
        let complete = status.is_some()
            && ahead_by.is_some()
            && behind_by.is_some()
            && files_complete
            && commits_complete
            && result_files.iter().all(|f| {
                f.get("patch_status").and_then(Value::as_str) == Some("available")
            });
        Ok(json!({
            "repository": repository,
            "base": base,
            "source": source,
            "base_sha": before_base,
            "source_sha": before_source,
            "status": status,
            "ahead_by": ahead_by,
            "behind_by": behind_by,
            "commits": result_commits,
            "files": result_files,
            "complete": complete,
            "truncated": !complete,
            "files_complete": files_complete,
            "commits_complete": commits_complete,
        }))
    }

    /// `reviewers`（github_api.py:886-918）：仓库范围 GraphQL 搜索。
    pub fn reviewers(
        &self,
        repository: &str,
        query: &str,
        cursor: Option<&str>,
    ) -> Result<Value, ApiError> {
        let (owner, name) = repo_parts(repository)?;
        let trimmed = query.trim();
        if trimmed.is_empty() || query.chars().count() > 100 {
            return Err(ApiError::full(
                EC::InvalidQuery,
                "Enter a reviewer name or GitHub login to search.",
                400,
            ));
        }
        if let Some(cursor) = cursor {
            if cursor.chars().count() > 1024 {
                return Err(ApiError::new(EC::InvalidCursor));
            }
        }
        const REVIEWERS_QUERY: &str = r#"query($owner:String!,$repo:String!,$search:String!,$after:String){
          repository(owner:$owner,name:$repo){
            assignableUsers(first:50,query:$search,after:$after){
              nodes{login name} pageInfo{hasNextPage endCursor}
            }
          }
        }"#;
        let body = json!({
            "query": REVIEWERS_QUERY,
            "variables": {"owner": owner, "repo": name, "search": trimmed, "after": cursor},
        });
        let (payload, _) = self.get("/graphql", Some(&body), false, None)?;
        let invalid = || invalid_response("GitHub did not return assignable reviewers.");
        let candidates = payload
            .get("data")
            .and_then(|d| d.get("repository"))
            .and_then(|r| r.get("assignableUsers"))
            .ok_or_else(invalid)?;
        let nodes = candidates
            .get("nodes")
            .and_then(Value::as_array)
            .ok_or_else(invalid)?;
        let info = candidates
            .get("pageInfo")
            .and_then(Value::as_object)
            .ok_or_else(invalid)?;
        let has_next = info
            .get("hasNextPage")
            .and_then(Value::as_bool)
            .ok_or_else(invalid)?;
        let mut users = Vec::with_capacity(nodes.len());
        for entry in nodes {
            let login = entry
                .as_object()
                .and_then(|e| e.get("login"))
                .and_then(Value::as_str);
            if let Some(login) = login.filter(|l| is_login(l)) {
                let display = entry
                    .as_object()
                    .and_then(|e| e.get("name"))
                    .and_then(Value::as_str)
                    .unwrap_or("");
                users.push(json!({"login": login, "name": display}));
            }
        }
        let end_cursor = info.get("endCursor");
        if has_next {
            match end_cursor.and_then(Value::as_str) {
                Some(c) if !c.is_empty() && c.chars().count() <= 1024 => {}
                _ => return Err(invalid()),
            }
        }
        let next_cursor = if has_next {
            end_cursor.and_then(Value::as_str).map(String::from)
        } else {
            None
        };
        Ok(json!({
            "reviewers": users,
            "next_cursor": next_cursor,
            "complete": !has_next,
        }))
    }

    /// `request_copilot_review`（github_api.py:920-934）。
    pub fn request_copilot_review(
        &self,
        repository: &str,
        pull_number: i64,
    ) -> Result<Value, ApiError> {
        let (owner, name) = repo_parts(repository)?;
        if pull_number <= 0 {
            return Err(ApiError::new(EC::InvalidAttempt));
        }
        let path = format!(
            "/repos/{}/{}/pulls/{pull_number}/copilot-code-review",
            url::quote(owner, ""),
            url::quote(name, "")
        );
        let (payload, _) = self.get(&path, None, true, Some("POST"))?;
        let confirmed = payload
            .as_object()
            .and_then(|o| o.get("state"))
            .and_then(Value::as_str)
            == Some("PENDING");
        if !confirmed {
            return Err(ApiError::full(
                EC::GithubWriteUncertain,
                "GitHub did not confirm the Copilot review request. Inspect the pull request before retrying.",
                502,
            ));
        }
        Ok(json!({"requested": true, "confirmed": true, "state": "PENDING"}))
    }

    /// `inspect`（github_api.py:936-963）：跨页寻找 open PR。
    pub fn inspect(&self, repository: &str, base: &str, source: &str) -> Result<Value, ApiError> {
        let (owner, name) = repo_parts(repository)?;
        if !branch_valid(base) || !branch_valid(source) || base == source {
            return Err(ApiError::full(
                EC::InvalidBranch,
                "Select distinct, valid remote branches.",
                400,
            ));
        }
        let path = format!(
            "/repos/{}/{}/pulls",
            url::quote(owner, ""),
            url::quote(name, "")
        );
        let full_name = format!("{owner}/{name}");
        let mut page: i64 = 1;
        loop {
            let (payload, headers) = self.get(
                &format!(
                    "{path}?state=open&base={}&per_page={PAGE_SIZE}&page={page}",
                    url::quote(base, "")
                ),
                None,
                false,
                None,
            )?;
            let list = payload
                .as_array()
                .ok_or_else(|| invalid_response("GitHub did not return a pull request list."))?;
            for item in list {
                let obj = item.as_object();
                let head = obj.and_then(|o| o.get("head")).and_then(Value::as_object);
                let base_info = obj.and_then(|o| o.get("base")).and_then(Value::as_object);
                let head_repo = head.and_then(|h| h.get("repo")).and_then(Value::as_object);
                let base_repo = base_info.and_then(|b| b.get("repo")).and_then(Value::as_object);
                let matches = head_repo
                    .and_then(|r| r.get("full_name"))
                    .and_then(Value::as_str)
                    == Some(full_name.as_str())
                    && base_repo
                        .and_then(|r| r.get("full_name"))
                        .and_then(Value::as_str)
                        == Some(full_name.as_str())
                    && head.and_then(|h| h.get("ref")).and_then(Value::as_str) == Some(source)
                    && base_info.and_then(|b| b.get("ref")).and_then(Value::as_str) == Some(base);
                if matches {
                    return Ok(json!({
                        "exists": true,
                        "pull_request": Self::pr_summary(item, Some(&full_name))?,
                    }));
                }
            }
            let repository_id = self.repository_id_for_pagination(&headers, repository)?;
            let expected: [(&str, &[&str]); 2] =
                [("state", &["open"]), ("base", &[base])];
            let following =
                next_page(&headers, page, &path, &expected, repository_id, &self.base)?;
            match following {
                None => return Ok(json!({"exists": false, "pull_request": null})),
                Some(next) => page = next,
            }
        }
    }

    /// `_pr_summary`（github_api.py:965-982）：校验 PR 编号与 github.com URL。
    fn pr_summary(item: &Value, repository: Option<&str>) -> Result<Value, ApiError> {
        let invalid_pr = || invalid_response("GitHub returned an invalid pull request.");
        let obj = item.as_object();
        let number = obj
            .and_then(|o| o.get("number"))
            .and_then(Value::as_i64)
            .ok_or_else(invalid_pr)?;
        let url_text = obj
            .and_then(|o| o.get("html_url"))
            .and_then(Value::as_str)
            .ok_or_else(invalid_pr)?;
        let title = obj
            .and_then(|o| o.get("title"))
            .and_then(Value::as_str)
            .unwrap_or("");
        let expected_path = repository.map(|r| format!("/{r}/pull/{number}"));
        // Python：urlparse 失败或 port ValueError 都按无效处理
        let parsed = url::parse_url(url_text).ok_or_else(invalid_pr)?;
        let port = parsed.explicit_port().map_err(|_| invalid_pr())?;
        let bad = parsed.scheme != "https"
            || parsed.host != "github.com"
            || parsed.userinfo.is_some()
            || port.is_some()
            || !parsed.fragment.is_empty()
            || expected_path.as_deref().is_some_and(|exp| parsed.path != exp);
        if bad {
            return Err(invalid_pr());
        }
        Ok(json!({"number": number, "url": url_text, "title": title}))
    }

    /// `create`（github_api.py:984-1037）：三重门槛（无重复、比较完整、
    /// 分支未移动）后才发起写请求；写请求不重试；reviewer 请求失败单独报告。
    #[allow(clippy::too_many_arguments)]
    pub fn create(
        &self,
        repository: &str,
        base: &str,
        source: &str,
        title: &str,
        body: &str,
        reviewer_logins: &[String],
        expected_base_sha: &str,
        expected_source_sha: &str,
        mut on_write_start: Option<&mut dyn FnMut()>,
        mut on_write_end: Option<&mut dyn FnMut()>,
    ) -> Result<Value, ApiError> {
        if title.trim().is_empty()
            || title.chars().count() > 256
            || body.chars().count() > 60000
        {
            return Err(ApiError::new(EC::InvalidContent));
        }
        if reviewer_logins.len() > 50 || reviewer_logins.iter().any(|l| !is_login(l)) {
            return Err(ApiError::new(EC::InvalidReviewers));
        }
        let existing = self.inspect(repository, base, source)?;
        if existing.get("exists").and_then(Value::as_bool) == Some(true) {
            return Ok(json!({
                "created": false,
                "existing": existing.get("pull_request").cloned().unwrap_or(Value::Null),
                "reviewers": {"requested": false},
            }));
        }
        let fresh = self.compare(repository, base, source)?;
        if fresh.get("complete").and_then(Value::as_bool) != Some(true) {
            return Err(ApiError::full(
                EC::ComparisonIncomplete,
                "The remote comparison is incomplete; pull request creation is disabled.",
                400,
            ));
        }
        let fresh_base = fresh.get("base_sha").and_then(Value::as_str).unwrap_or("");
        let fresh_source = fresh.get("source_sha").and_then(Value::as_str).unwrap_or("");
        if fresh_base != expected_base_sha || fresh_source != expected_source_sha {
            return Err(ApiError::full(
                EC::BranchChanged,
                "Remote branches changed. Compare and inspect again.",
                400,
            ));
        }
        match fresh.get("ahead_by").and_then(Value::as_i64) {
            Some(ahead) if ahead > 0 => {}
            _ => return Err(ApiError::new(EC::NoChanges)),
        }
        let (owner, name) = repo_parts(repository)?;
        let path = format!(
            "/repos/{}/{}/pulls",
            url::quote(owner, ""),
            url::quote(name, "")
        );
        let pr_body = json!({
            "title": title.trim(),
            "body": body,
            "head": source,
            "base": base,
        });
        if let Some(start) = on_write_start.as_mut() {
            start();
        }
        let post_result = self.get(&path, Some(&pr_body), true, None);
        if let Some(end) = on_write_end.as_mut() {
            end();
        }
        let (payload, _) = post_result?;
        let pr = match Self::pr_summary(&payload, Some(&format!("{owner}/{name}"))) {
            Ok(pr) => pr,
            Err(_) => {
                return Err(ApiError::full(
                    EC::GithubWriteUncertain,
                    "GitHub did not confirm the pull request. Inspect before retrying.",
                    502,
                ));
            }
        };
        let mut reviewer_result = json!({
            "requested": reviewer_logins.is_empty(),
            "confirmed": reviewer_logins.is_empty(),
            "failed_count": 0,
        });
        if !reviewer_logins.is_empty() {
            let number = pr
                .get("number")
                .and_then(Value::as_i64)
                .expect("pr_summary validated the number");
            let reviewers_path = format!(
                "/repos/{}/{}/pulls/{number}/requested_reviewers",
                url::quote(owner, ""),
                url::quote(name, "")
            );
            let reviewers_body = json!({"reviewers": reviewer_logins});
            if let Some(start) = on_write_start {
                start();
            }
            let reviewers_result = self.get(&reviewers_path, Some(&reviewers_body), true, None);
            if let Some(end) = on_write_end {
                end();
            }
            match reviewers_result {
                Ok((result, _)) => {
                    reviewer_result = json!({
                        "requested": true,
                        "confirmed": result.is_object(),
                        "failed_count": 0,
                    });
                }
                Err(error) => {
                    reviewer_result = json!({
                        "requested": true,
                        "confirmed": false,
                        "failed_count": reviewer_logins.len(),
                        "error_code": error.code.wire_name(),
                        "session_invalidated": error.code == EC::GithubAuthFailed,
                        "uncertain": error.code == EC::GithubWriteUncertain,
                    });
                }
            }
        }
        Ok(json!({
            "created": true,
            "pull_request": pr,
            "reviewers": reviewer_result,
        }))
    }

    /// `verify_identity`（github_api.py:350-357）：GET /user → login。
    ///
    /// L4 backend 的 connect 流程需要（Python `github_api.verify_identity`）；
    /// login 语法 `[A-Za-z0-9_-]{1,39}`（Enterprise Managed User 后缀兼容）。
    pub fn verify_identity(&self) -> Result<String, ApiError> {
        let (payload, _) = self.get("/user", None, false, None)?;
        let login = payload.get("login").and_then(Value::as_str);
        match login {
            Some(login) if is_login(login) => Ok(login.to_string()),
            _ => Err(ApiError::full(
                EC::GithubIdentityFailed,
                "GitHub did not return a valid account identity.",
                502,
            )),
        }
    }

    /// Python `_request(token, "GET", f"/repos/{repository}")` 的等价物
    /// （desktop_backend.py:404/455 的仓库元数据读取）。
    ///
    /// repository 必须已是 `owner/name` 形态（`repo_parts` 校验）；
    /// 返回 GitHub 的仓库对象原样（backend 只取 private/default_branch/permissions）。
    pub fn repository_metadata(&self, repository: &str) -> Result<Value, ApiError> {
        let (owner, name) = repo_parts(repository)?;
        // owner/name 已通过 URL-safe 语法校验（repo_parts），无需再 quote；
        // 与 Python f"/repos/{repository}" 逐字一致。
        let (payload, _) = self
            .get(&format!("/repos/{owner}/{name}"), None, false, None)?;
        Ok(payload)
    }
}

/// 严格 JSON 读取（github_api.py:164-171 的 `_read_json`）。
fn parse_json_body(raw: &[u8]) -> Result<Value, ApiError> {
    let text = std::str::from_utf8(raw)
        .map_err(|_| ApiError::new(EC::GithubInvalidResponse))?;
    serde_json::from_str(text).map_err(|_| ApiError::new(EC::GithubInvalidResponse))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{json_ok, FakeTransport};
    use std::sync::Arc;

    fn api_with_past_deadline() -> GitHubAPI {
        let transport: Arc<dyn Transport> = FakeTransport::from_seq(vec![]);
        GitHubAPI::assemble(
            "synthetic-server-token",
            "https://api.github.com",
            transport,
            Instant::now() - Duration::from_secs(1),
        )
        .expect("assembles")
    }

    /// 超过 60 秒操作时限 → github_operation_timeout（github_api.py:503-505）。
    #[test]
    fn expired_deadline_maps_to_operation_timeout_before_any_request() {
        let api = api_with_past_deadline();
        let error = api.repositories(1).unwrap_err();
        assert_eq!(error.code, EC::GithubOperationTimeout);
        assert_eq!(error.status, 504);
        assert_eq!(error.message, "The GitHub operation took too long. Retry from the current selection.");
    }

    /// `_next_page` 的核心单测（对齐 test_pages_are_validated_for_host_path_…）。
    #[test]
    fn next_page_validates_host_path_sequence_and_parameters() {
        let base = BaseOrigin::parse("https://api.github.com").unwrap();
        let headers = |link: &str| vec![("Link".to_string(), link.to_string())];
        let valid = headers(r#"<https://api.github.com/user/repos?per_page=100&page=2>; rel="next""#);
        assert_eq!(next_page(&valid, 1, "/user/repos", &[], None, &base).unwrap(), Some(2));
        let evil = headers(r#"<https://evil.invalid/user/repos?per_page=100&page=2>; rel="next""#);
        assert_eq!(
            next_page(&evil, 1, "/user/repos", &[], None, &base).unwrap_err().code,
            EC::PaginationInvalid
        );
        let skip = headers(r#"<https://api.github.com/user/repos?per_page=100&page=3>; rel="next""#);
        assert_eq!(
            next_page(&skip, 1, "/user/repos", &[], None, &base).unwrap_err().code,
            EC::PaginationInvalid
        );
        let filtered = headers(
            r#"<https://api.github.com/repos/o/r/pulls?state=open&base=main&per_page=100&page=2>; rel="next""#,
        );
        let expected: [(&str, &[&str]); 2] = [("state", &["open"]), ("base", &["main"])];
        assert_eq!(
            next_page(&filtered, 1, "/repos/o/r/pulls", &expected, None, &base).unwrap(),
            Some(2)
        );
        let canonical = headers(
            r#"<https://api.github.com/repositories/123/branches?per_page=100&page=2>; rel="next""#,
        );
        assert_eq!(
            next_page(&canonical, 1, "/repos/o/r/branches", &[], Some(123), &base).unwrap(),
            Some(2)
        );
        assert_eq!(
            next_page(&canonical, 1, "/repos/o/r/branches", &[], Some(456), &base)
                .unwrap_err()
                .code,
            EC::PaginationInvalid
        );
        // 无 Link → None；有畸形 next 标记 → invalid link
        assert_eq!(next_page(&[], 1, "/user/repos", &[], None, &base).unwrap(), None);
        let malformed = headers(r#"rel=next"#);
        assert_eq!(
            next_page(&malformed, 1, "/user/repos", &[], None, &base).unwrap_err().code,
            EC::PaginationInvalid
        );
        // 双 next 链接 → invalid link
        let double = headers(
            r#"<https://api.github.com/user/repos?per_page=100&page=2>; rel="next", <https://api.github.com/user/repos?per_page=100&page=3>; rel="next""#,
        );
        assert_eq!(
            next_page(&double, 1, "/user/repos", &[], None, &base).unwrap_err().code,
            EC::PaginationInvalid
        );
    }

    /// canonical_repositories_suffix 与 Python 正则 suffix 组一致。
    #[test]
    fn canonical_repositories_suffix_matches_python_regex() {
        assert_eq!(super::canonical_repositories_suffix("/repos/o/r"), Some("".to_string()));
        assert_eq!(
            super::canonical_repositories_suffix("/repos/o/r/branches"),
            Some("/branches".to_string())
        );
        assert_eq!(
            super::canonical_repositories_suffix("/repos/o/r/"),
            Some("/".to_string())
        );
        assert_eq!(super::canonical_repositories_suffix("/user/repos"), None);
        assert_eq!(super::canonical_repositories_suffix("/repos//r"), None);
    }

    /// 响应体 JSON 无效 → github_invalid_response（默认文案）。
    #[test]
    fn invalid_json_body_maps_to_invalid_response() {
        let transport: Arc<dyn Transport> = FakeTransport::from_seq(vec![Ok(
            crate::transport::TransportSuccess {
                status: 200,
                headers: vec![],
                body: b"not json".to_vec(),
            },
        )]);
        let api = GitHubAPI::assemble(
            "synthetic-server-token",
            "https://api.github.com",
            transport,
            Instant::now() + Duration::from_secs(60),
        )
        .unwrap();
        let error = api.repositories(1).unwrap_err();
        assert_eq!(error.code, EC::GithubInvalidResponse);
        assert_eq!(error.message, "GitHub returned an invalid response.");
    }

    /// 2xx + JSON 正常时请求头与 URL 的形态（黄金抽查）。
    #[test]
    fn request_shape_matches_python_headers() {
        let transport = FakeTransport::from_seq(vec![json_ok(200, &json!([]))]);
        let transport_dyn: Arc<dyn Transport> = transport.clone();
        let api = GitHubAPI::assemble(
            "synthetic-server-token",
            "https://api.github.com",
            transport_dyn,
            Instant::now() + Duration::from_secs(60),
        )
        .unwrap();
        api.repositories(1).unwrap();
        let recorded = transport.recorded();
        assert_eq!(recorded.len(), 1);
        let req = &recorded[0];
        assert_eq!(req.url, "https://api.github.com/user/repos?per_page=100&page=1");
        assert_eq!(req.method, "GET");
        assert!(!req.write);
        let header = |name: &str| {
            req.headers
                .iter()
                .find(|(k, _)| k == name)
                .map(|(_, v)| v.as_str())
                .expect("header present")
        };
        assert_eq!(header("Authorization"), "Bearer synthetic-server-token");
        assert_eq!(header("Accept"), "application/vnd.github+json");
        assert_eq!(header("Content-Type"), "application/json");
        assert_eq!(header("User-Agent"), "github-pr-tool");
        assert_eq!(header("X-GitHub-Api-Version"), "2022-11-28");
    }
}
