//! 会话生命周期（desktop_backend.py:365-546）：describe_repository /
//! connect_repository / connect_saved_repository / save_repository_credential /
//! `_verify_repository_credential` / `_connect_credential_error` /
//! `_credential_for_https_url`（:218-254）。
//!
//! 凭据硬规则：token 只进入内存字段与 git/API 请求；`git credential fill`
//! 的子进程输出绝不保留/回显（desktop_backend.py:252-254 注释）。

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use prtools_common::stage_timing::StageTimer;
use prtools_github::ApiError;
use prtools_gitops::git::{build_git_env, TIMEOUT_LOCAL};
use prtools_gitops::origin::{repository_from_remote, unquote};
use prtools_proto::{BackendError, ErrorCode};
use serde_json::{json, Value};

use crate::support;
use crate::DesktopBackend;

/// `_credential_for_https_url` 的超时（desktop_backend.py:218）。
const CREDENTIAL_TIMEOUT: Duration = Duration::from_secs(15);

impl DesktopBackend {
    /// `describe_repository`（desktop_backend.py:365-376）。
    pub fn describe_repository(&self, path: &str) -> Result<Value, BackendError> {
        let selected = resolve_strict(path)?;
        if !selected.is_dir() {
            return Err(BackendError::with_message(
                ErrorCode::GitRepositoryInvalid,
                "Select a local Git repository folder.",
            ));
        }
        let runner = self.runner_for(&selected);
        let top = runner.output(&["rev-parse", "--show-toplevel"], TIMEOUT_LOCAL)?;
        let root = canonical_or_self(Path::new(&top));
        let remote = self
            .runner_for(&root)
            .output(&["remote", "get-url", "origin"], TIMEOUT_LOCAL)?;
        let info = repository_from_remote(&remote)?;
        Ok(json!({
            "repository": info.repository,
            "root": root.to_string_lossy(),
            // github_api.redact_text(unquote(remote))：无长度限制。
            "origin_url": prtools_common::redact(&unquote(&remote), usize::MAX),
        }))
    }

    /// `connect_repository`（desktop_backend.py:398-494）。
    ///
    /// `token` 为 IPC 原始值（None = 未提供；JSON null 亦按未提供处理——
    /// Python `request.get("token")` 对缺失与 null 同为 None）。
    pub fn connect_repository(
        &mut self,
        path: &str,
        token: Option<Value>,
        expected_repository: Option<&str>,
        auto_saved: bool,
    ) -> Result<Value, BackendError> {
        self.release_repository();
        let selected = resolve_strict(path)?;
        if path.is_empty() || !selected.is_dir() {
            return Err(BackendError::with_message(
                ErrorCode::GitRepositoryInvalid,
                "Select a local Git repository folder.",
            ));
        }
        let checkout = self.checkout_identity(&selected)?;
        let root = PathBuf::from(&checkout.resolved.0);
        let repository = repository_from_remote(&checkout.origin)?.repository;
        if let Some(expected) = expected_repository {
            if !eq_casefold(&repository, expected) {
                return Err(BackendError::with_message(
                    ErrorCode::RepositoryChanged,
                    "Repository origin changed; reconnect before using the saved token.",
                ));
            }
        }
        let credential_url = format!("https://github.com/{repository}.git");

        // auto_saved 且未提供 token → 读取平台存储（失败仅警告，不阻断）。
        let mut storage_warning = false;
        let mut token_value: Option<String> = None;
        if let Some(value) = &token {
            match value.as_str() {
                Some(text) if support::token_syntax_ok(text) => token_value = Some(text.to_string()),
                _ => {
                    return Err(BackendError::with_message(
                        ErrorCode::CredentialInvalid,
                        "Enter a valid GitHub token.",
                    ))
                }
            }
        }
        if auto_saved && token_value.is_none() {
            match prtools_secure::credentials::credential_read(self.credentials(), &repository) {
                Ok(Some(saved)) if !saved.is_empty() => token_value = Some(saved),
                Ok(_) => {}
                Err(_) => storage_warning = true,
            }
        }

        let current_branch = self
            .runner_for(&root)
            .output(&["branch", "--show-current"], TIMEOUT_LOCAL)
            .unwrap_or_default();

        // supplied 在 auto_saved 读取之后判定（desktop_backend.py:421）。
        let supplied = token_value.is_some();
        if supplied {
            let text = token_value.as_deref().unwrap_or("");
            if !support::token_syntax_ok(text) {
                return Err(BackendError::with_message(
                    ErrorCode::CredentialInvalid,
                    "Enter a valid GitHub token.",
                ));
            }
        }
        let mut source: Option<&str> = if supplied { Some("manual") } else { None };
        let mut reused_error: Option<ApiError> = None;
        // 声明即初始化：会话凭据被拒（非 auth_failed）等路径下，后续 helper
        // 块会重新赋值；默认值保证所有路径均已初始化。
        let mut login = String::new();
        let mut metadata = Value::Null;

        if token_value.is_some() {
            let text = token_value.clone().expect("supplied");
            match self.verify_repository_credential(&text, &repository) {
                Ok((account, repo_metadata)) => {
                    login = account;
                    metadata = repo_metadata;
                }
                Err(error) => {
                    self.release_repository();
                    return Err(self.connect_credential_error(&error, "manual"));
                }
            }
        } else if self.session_token.is_some() {
            // 会话凭据早已验证过身份；只需证明对新仓库的访问。
            let session_token = self.session_token.clone().expect("checked");
            let api = match (self.api_factory)(&session_token) {
                Ok(api) => api,
                Err(error) => {
                    self.release_repository();
                    return Err(self.raise_api_error(error));
                }
            };
            match api.repository_metadata(&repository) {
                Ok(repo_metadata) => {
                    metadata = repo_metadata;
                    login = self
                        .session_login
                        .clone()
                        .expect("session login set with session token");
                    token_value = Some(session_token);
                    source = Some("session");
                }
                Err(error) => {
                    if error.code == ErrorCode::GithubAuthFailed {
                        // 被拒绝的凭据不得在本会话重试。
                        self.session_token = None;
                        self.session_manual = false;
                        self.session_login = None;
                    } else {
                        reused_error = Some(error);
                    }
                }
            }
        } else {
            metadata = Value::Null;
            login = String::new();
        }

        if token_value.is_none() {
            let candidate = match credential_for_https_url(&credential_url) {
                Ok(candidate) => candidate,
                Err(error) => {
                    if let Some(reused) = reused_error {
                        self.release_repository();
                        return Err(self.connect_credential_error(&reused, "session"));
                    }
                    return Err(error);
                }
            };
            match self.verify_repository_credential(&candidate, &repository) {
                Ok((account, repo_metadata)) => {
                    login = account;
                    metadata = repo_metadata;
                }
                Err(error) => {
                    self.release_repository();
                    return Err(self.connect_credential_error(&error, "helper"));
                }
            }
            token_value = Some(candidate);
            source = Some("helper");
        }

        // 凭据获取期间 checkout 可能被替换（desktop_backend.py:461-462）；
        // 身份读取错误按 Python 原样传播（不吞掉）。
        let current = self.checkout_identity(&root)?;
        if Some(&checkout) != Some(&current) {
            return Err(BackendError::with_message(
                ErrorCode::RepositoryChanged,
                "Repository checkout or origin changed; reconnect.",
            ));
        }

        let token = token_value.expect("resolved above");
        self.checkout = Some(checkout);
        self.repository_path = Some(root);
        self.repository = Some(repository.clone());
        self.credential_url = Some(credential_url);
        self.current_branch = current_branch.clone();
        self.token = Some(token.clone());
        // 会话复用的凭据保留 manual/helper 来源，保存动作只对用户提供的 PAT 出现。
        let manual = source == Some("manual")
            || (source == Some("session") && self.session_manual);
        self.manual_token = manual;
        if self.session_token.as_deref() != Some(token.as_str())
            || self.session_login.as_deref() != Some(login.as_str())
        {
            self.completed_jobs.clear();
            self.workflow_previews.clear();
        }
        self.session_token = Some(token.clone());
        self.session_manual = manual;
        self.session_login = Some(login.clone());
        self.login = Some(login.clone());
        self.repository_info = Some(json!({
            "repository": repository,
            "private": metadata.get("private").and_then(Value::as_bool) == Some(true),
            "default_branch": metadata.get("default_branch").and_then(Value::as_str).unwrap_or(""),
            "permissions": metadata.get("permissions").filter(|v| v.is_object()).cloned().unwrap_or_else(|| json!({})),
        }));
        self.record(
            "connect",
            "ok",
            if source == Some("session") {
                "Session credential reused; target repository access verified."
            } else {
                "GitHub identity and selected repository verified."
            },
        );
        let mut info = self.repository_info.clone().expect("just set");
        info.as_object_mut().expect("object").extend([
            ("login".to_string(), json!(login)),
            ("current_branch".to_string(), json!(current_branch)),
            (
                "origin_url".to_string(),
                json!(prtools_common::redact(&unquote(&self.checkout_identity_origin()), usize::MAX)),
            ),
        ]);
        if storage_warning {
            info.as_object_mut().expect("object").insert(
                "credential_read_warning".to_string(),
                json!(true),
            );
        }
        Ok(info)
    }

    /// connect 成功后的 origin 展示（`checkout[-1]`，即身份指纹里的原始 origin）。
    fn checkout_identity_origin(&self) -> String {
        self.checkout
            .as_ref()
            .map(|identity| identity.origin.clone())
            .unwrap_or_default()
    }

    /// `connect_saved_repository`（desktop_backend.py:496-525）。
    pub fn connect_saved_repository(
        &mut self,
        path: &str,
        expected_repository: Option<&str>,
    ) -> Result<Option<Value>, BackendError> {
        let description = match self.describe_repository(path) {
            Ok(value) => value,
            Err(error) => {
                self.release_repository();
                return Err(error);
            }
        };
        if self.checkout.is_some() {
            let root = PathBuf::from(
                description
                    .get("root")
                    .and_then(Value::as_str)
                    .unwrap_or(""),
            );
            let candidate = match self.checkout_identity(&root) {
                Ok(candidate) => candidate,
                Err(error) => {
                    self.release_repository();
                    return Err(error);
                }
            };
            if self.checkout.as_ref() != Some(&candidate) {
                let same_root = candidate.resolved.0
                    == self
                        .checkout
                        .as_ref()
                        .map(|identity| identity.resolved.0.clone())
                        .unwrap_or_default();
                self.release_repository();
                if same_root {
                    return Err(BackendError::with_message(
                        ErrorCode::RepositoryChanged,
                        "Repository checkout or origin changed; reconnect.",
                    ));
                }
            }
        }
        let identity = description
            .get("repository")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        if let Some(expected) = expected_repository {
            if !eq_casefold(&identity, expected) {
                self.release_repository();
                return Err(BackendError::with_message(
                    ErrorCode::RepositoryChanged,
                    "Repository origin changed; reconnect before using the saved token.",
                ));
            }
        }
        let token = match prtools_secure::credentials::credential_read(self.credentials(), &identity) {
            Ok(token) => token,
            Err(error) => {
                if self.checkout.is_some() {
                    // _check_checkout 的错误优先于存储错误（desktop_backend.py:516-518）。
                    self.check_checkout()?;
                }
                return Err(BackendError::with_dynamic(
                    ErrorCode::CredentialStoreUnavailable,
                    error.message(),
                ));
            }
        };
        if self.checkout.is_some() {
            self.check_checkout()?;
        }
        let Some(token) = token.filter(|token| !token.is_empty()) else {
            return Ok(None);
        };
        // 身份与仓库都要重新验证；被拒绝的已存 PAT 不得留下活跃会话。
        self.connect_repository(path, Some(json!(token)), Some(&identity), false)
            .map(Some)
    }

    /// `save_repository_credential`（desktop_backend.py:527-535）。
    pub fn save_repository_credential(&mut self) -> Result<Value, BackendError> {
        if self.repository.is_none()
            || self.token.is_none()
            || self.login.is_none()
            || !self.manual_token
        {
            return Err(BackendError::with_message(
                ErrorCode::GithubAuthRequired,
                "Verify a repository token before saving it.",
            ));
        }
        self.check_checkout()?;
        let repository = self.repository.clone().expect("checked");
        let token = self.token.clone().expect("checked");
        prtools_secure::credentials::credential_save(self.credentials(), &repository, &token)
            .map_err(|error| {
                BackendError::with_dynamic(ErrorCode::CredentialStoreUnavailable, error.message())
            })?;
        Ok(json!({"saved": true}))
    }

    /// `_verify_repository_credential`（desktop_backend.py:378-384）。
    ///
    /// Python 用 ThreadPoolExecutor 并发跑身份与仓库元数据；串行等价（受控差异 1）。
    fn verify_repository_credential(
        &self,
        token: &str,
        repository: &str,
    ) -> Result<(String, Value), ApiError> {
        let api = (self.api_factory)(token)?;
        let login = api.verify_identity()?;
        let metadata = api.repository_metadata(repository)?;
        Ok((login, metadata))
    }

    /// `_connect_credential_error`（desktop_backend.py:385-396）。
    fn connect_credential_error(&self, error: &ApiError, source: &str) -> BackendError {
        let message: &'static str = match error.code {
            ErrorCode::GithubAuthFailed => {
                if source == "manual" {
                    "GitHub rejected this PAT. Check whether it is valid, expired or revoked."
                } else {
                    "GitHub rejected the Git credential. Refresh it with your Git credential helper, then reconnect."
                }
            }
            ErrorCode::GithubAccessDenied | ErrorCode::GithubSsoRequired => {
                "This credential cannot access the selected repository through the GitHub API. Check this repository in the PAT's selection or organization approval."
            }
            _ => {
                return BackendError::with_dynamic(error.code, error.message.to_string());
            }
        };
        BackendError::with_message(error.code, message)
    }
}

/// `Path(path).expanduser().resolve(strict=True)` 的等价物。
fn resolve_strict(path: &str) -> Result<PathBuf, BackendError> {
    let timer = StageTimer::start("fs.resolve_path");
    let expanded = support::expanduser(path);
    let result = std::fs::canonicalize(&expanded).map_err(|_| {
        BackendError::with_message(
            ErrorCode::GitRepositoryInvalid,
            "The selected folder is not available.",
        )
    });
    timer.finish_result(&result, |_| "failed", None, None);
    result
}

/// Python `Path(value).resolve()`（非严格）：存在则规范化，否则按原样。
fn canonical_or_self(path: &Path) -> PathBuf {
    std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
}

/// Python `a.casefold() == b.casefold()` 的 to_lowercase 等价（受控差异 6）。
pub(crate) fn eq_casefold(left: &str, right: &str) -> bool {
    left.to_lowercase() == right.to_lowercase()
}

/// `_credential_for_https_url`（desktop_backend.py:218-254）。
///
/// 通过 git 配置的凭据 helper 获取 token（绝不直接读取其存储后端）。
/// 超时/不可用/缺失分别映射固定错误码；子进程输出绝不保留。
fn credential_for_https_url(credential_url: &str) -> Result<String, BackendError> {
    let timer = StageTimer::start("cred.git_fill");
    let result = credential_for_https_url_inner(credential_url);
    timer.finish_result(&result, |_| "failed", None, None);
    result
}

fn credential_for_https_url_inner(credential_url: &str) -> Result<String, BackendError> {
    // 固定 HTTPS host 校验（desktop_backend.py:220-223）。
    let path = match credential_url.strip_prefix("https://github.com/") {
        Some(path) => path,
        None => {
            return Err(BackendError::with_message(
                ErrorCode::UnsupportedRemote,
                "GitHub credentials are only requested for a fixed HTTPS host.",
            ))
        }
    };
    if path.contains('@')
        || path.contains('?')
        || path.contains('#')
        || path.contains(':')
        || path.is_empty()
    {
        return Err(BackendError::with_message(
            ErrorCode::UnsupportedRemote,
            "GitHub credentials are only requested for a fixed HTTPS host.",
        ));
    }
    let request = format!("protocol=https\nhost=github.com\npath={}\n\n", path.trim_start_matches('/'));

    // git credential fill：cwd=tempdir（desktop_backend.py:231），env 清洗 + 加固。
    let env = build_git_env(&[]);
    let mut command = Command::new("git");
    command
        .arg("credential")
        .arg("fill")
        .current_dir(std::env::temp_dir())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .env_clear()
        .envs(env);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // ENV-06 / AC-N34：无窗口 GUI 下不闪控制台（desktop_backend.py:182-187）。
        command.creation_flags(prtools_gitops::git::CREATE_NO_WINDOW);
    }
    let mut child = command.spawn().map_err(|_| {
        BackendError::with_message(
            ErrorCode::CredentialHelperUnavailable,
            "Git credential lookup is unavailable.",
        )
    })?;
    {
        let request = request.clone();
        if let Some(mut sink) = child.stdin.take() {
            std::thread::spawn(move || {
                let _ = sink.write_all(request.as_bytes());
                let _ = sink.flush();
            });
        }
    }
    let (tx_out, rx_out) = mpsc::channel();
    if let Some(mut pipe) = child.stdout.take() {
        std::thread::spawn(move || {
            let mut buf = Vec::new();
            let _ = pipe.read_to_end(&mut buf);
            let _ = tx_out.send(String::from_utf8_lossy(&buf).into_owned());
        });
    }
    let deadline = Instant::now() + CREDENTIAL_TIMEOUT;
    let exited = loop {
        match child.try_wait() {
            Ok(Some(_)) => break true,
            Ok(None) => {
                if Instant::now() >= deadline {
                    break false;
                }
                std::thread::sleep(Duration::from_millis(5));
            }
            Err(_) => break true,
        }
    };
    if !exited {
        let _ = child.kill();
        let _ = child.wait();
        return Err(BackendError::with_message(
            ErrorCode::CredentialHelperTimeout,
            "Git credential lookup timed out; configure a noninteractive Git credential helper.",
        ));
    }
    let code = child.wait().ok().and_then(|status| status.code()).unwrap_or(-1);
    let stdout = rx_out.recv_timeout(Duration::from_secs(2)).unwrap_or_default();
    if code != 0 {
        return Err(BackendError::with_message(
            ErrorCode::CredentialMissing,
            "No noninteractive GitHub HTTPS credential was returned by Git.",
        ));
    }
    // 只解析 username/password 两行（desktop_backend.py:245-248）。
    let mut password: Option<String> = None;
    for line in stdout.lines() {
        if let Some((key, value)) = line.split_once('=') {
            if key == "password" {
                password = Some(value.to_string());
            }
        }
    }
    let token = password.unwrap_or_default();
    if !support::token_syntax_ok(&token) {
        return Err(BackendError::with_message(
            ErrorCode::CredentialMissing,
            "Git did not return a usable HTTPS token for this repository.",
        ));
    }
    Ok(token)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn casefold_comparison_is_ascii_equivalent() {
        assert!(eq_casefold("Owner/Repo", "owner/repo"));
        assert!(!eq_casefold("Owner/Repo", "other/repo"));
    }

    #[test]
    fn credential_url_validation_rejects_non_fixed_host() {
        // 固定 host 校验在 credential_for_https_url 内部；这里验证公开形态。
        let err = credential_for_https_url("https://example.invalid/owner/repo.git").unwrap_err();
        assert_eq!(err.code, ErrorCode::UnsupportedRemote);
        let err = credential_for_https_url("https://github.com/owner:443/repo.git").unwrap_err();
        assert_eq!(err.code, ErrorCode::UnsupportedRemote);
    }

    #[test]
    fn resolve_strict_missing_folder_has_fixed_message() {
        let err = resolve_strict("/definitely/not/here/synthetic").unwrap_err();
        assert_eq!(err.code, ErrorCode::GitRepositoryInvalid);
        assert_eq!(err.message, "The selected folder is not available.");
    }
}
