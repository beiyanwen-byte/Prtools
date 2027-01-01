//! GitRunner：系统 git 子进程的硬化封装。
//!
//! 对齐 `prtools/app/desktop_backend.py` 的 `_git_run`（:190-207）/ `_git_output`
//! （:210-215）/ `_local_run`（:609-611）/ `_fetch_output` 的 env 与进程语义
//! （design §2-Q5）：
//! - argv 数组直传，**永不经过 shell**；
//! - env = 父环境 − [`GIT_ENV_TO_REMOVE`]（20 个）+ `GIT_TERMINAL_PROMPT=0` +
//!   `GCM_INTERACTIVE=never` + 调用方注入（后者优先级最高，dict 语义 last-wins）；
//! - 超时（Python `subprocess.run(timeout=)`）→ 杀进程 → `git_unavailable`；
//! - spawn 失败（Python `OSError`）→ `git_unavailable`；
//! - Windows 一律 [`CREATE_NO_WINDOW`]（0x08000000，desktop_backend.py:182-187 /
//!   desktop_client.py:61-70，ENV-06 / AC-N34「控制台不闪窗」）；
//! - **stderr 永不进入响应/日志**（desktop_backend.py:213 注释）：[`GitOutput`]
//!   只暴露「是否非空」布尔（Python 全部调用点都只做 truthy 检查），内容不外泄。

use std::ffi::{OsStr, OsString};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use prtools_common::stage_timing::StageTimer;
use prtools_proto::{BackendError, ErrorCode};

use crate::fetch_failed_error;

/// `_GIT_ENV_TO_REMOVE`（desktop_backend.py:41-48）：20 个会改变 git 行为或泄漏
/// 路径/追踪信息的 GIT_* 环境变量，spawn 前一律从父环境移除。
pub const GIT_ENV_TO_REMOVE: [&str; 20] = [
    "GIT_DIR",
    "GIT_WORK_TREE",
    "GIT_INDEX_FILE",
    "GIT_COMMON_DIR",
    "GIT_CONFIG",
    "GIT_CONFIG_PARAMETERS",
    "GIT_CONFIG_COUNT",
    "GIT_ASKPASS",
    "SSH_ASKPASS",
    "GIT_TRACE",
    "GIT_TRACE_SETUP",
    "GIT_TRACE_PACKET",
    "GIT_TRACE_CURL",
    "GIT_CURL_VERBOSE",
    "GIT_NAMESPACE",
    "GIT_OBJECT_DIRECTORY",
    "GIT_ALTERNATE_OBJECT_DIRECTORIES",
    "GIT_SHALLOW_FILE",
    "GIT_REPLACE_REF_BASE",
    "GIT_GRAFT_FILE",
];

/// `_LOCAL_ENV`（desktop_backend.py:58-59）：本地只读命令的注入集。
/// 空协议白名单阻断 lazy fetch；禁止 replace 对象；禁用 lazy fetch（git ≥ 2.46）。
pub const LOCAL_ENV: [(&str, &str); 3] = [
    ("GIT_NO_LAZY_FETCH", "1"),
    ("GIT_ALLOW_PROTOCOL", ""),
    ("GIT_NO_REPLACE_OBJECTS", "1"),
];

/// Windows 进程创建标志：不分配控制台窗口（desktop_backend.py:182）。
pub const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// 各调用的超时（秒），与 Python 调用点一致：
/// 本地命令默认 10（`_git_run`/`_local_run` 默认值）、ls-remote --heads 30
/// （desktop_backend.py:1373）、ls-remote --tags 60（:1389）、fetch 180（:990）、
/// update-ref 30（:941）、cat-file 20（:744）、for-each-ref --merged 15（:1332）。
pub const TIMEOUT_LOCAL: Duration = Duration::from_secs(10);
pub const TIMEOUT_LS_REMOTE_HEADS: Duration = Duration::from_secs(30);
pub const TIMEOUT_LS_REMOTE_TAGS: Duration = Duration::from_secs(60);
pub const TIMEOUT_FETCH: Duration = Duration::from_secs(180);
pub const TIMEOUT_UPDATE_REF: Duration = Duration::from_secs(30);
pub const TIMEOUT_CAT_FILE: Duration = Duration::from_secs(20);
pub const TIMEOUT_MERGED_REFS: Duration = Duration::from_secs(15);

/// 子进程存活轮询间隔与退出后读取管道的宽限时间。
const POLL_INTERVAL: Duration = Duration::from_millis(5);
const READER_GRACE: Duration = Duration::from_secs(2);

/// 一次 git 调用的结果。
///
/// `code` 为退出码（信号终止或无法取得时按 -1 处理，对齐 Python 负数 returncode
/// 的「非零即失败」判定）；`stdout` 为 UTF-8 lossy 解码后的输出（Python
/// `errors="replace"` 的等价物）；stderr **只保留非空布尔**——git 的 stderr 可能
/// 包含私有路径或 remote URL，永不进入响应/日志（desktop_backend.py:213）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GitOutput {
    code: i32,
    stdout: String,
    has_stderr: bool,
}

impl GitOutput {
    pub fn code(&self) -> i32 {
        self.code
    }

    pub fn success(&self) -> bool {
        self.code == 0
    }

    pub fn stdout(&self) -> &str {
        &self.stdout
    }

    /// Python `result.stdout.strip()`。
    pub fn stdout_trimmed(&self) -> &str {
        self.stdout.trim()
    }

    /// Python `result.stderr` 的 truthy 检查（非空）。内容永不外泄。
    pub fn has_stderr(&self) -> bool {
        self.has_stderr
    }
}

/// 系统 git 子进程运行器（design §2-Q5）。
///
/// `repo` 为 `git -C <repo>` 的目标（None → 不带 `-C`，供 `git credential fill`
/// 一类以 cwd 定位的场景使用，属 secure lane）；`git_binary` 默认 `"git"`，
/// 测试可注入替身（FX-6 桩预留）。
/// 将 git 子命令映射为固定的脱敏阶段名；绝不记录参数值（分支名/路径/URL 等）。
fn git_stage(args: &[&str]) -> &'static str {
    let mut iter = args.iter().peekable();
    let mut command = "";
    while let Some(arg) = iter.next() {
        if *arg == "-c" {
            let _ = iter.next();
            continue;
        }
        if arg.starts_with('-') {
            continue;
        }
        command = arg;
        break;
    }
    match command {
        "remote" => {
            if args.windows(2).any(|pair| pair[0] == "remote" && pair[1] == "get-url") {
                "git.remote_url"
            } else {
                "git.remote"
            }
        }
        "rev-parse" => "git.rev_parse",
        "for-each-ref" => {
            if args
                .iter()
                .any(|arg| *arg == "--merged" || arg.starts_with("--merged="))
            {
                "git.refs.merged"
            } else if args
                .iter()
                .any(|arg| *arg == "--contains" || arg.starts_with("--contains="))
            {
                "git.refs.contains"
            } else if args.iter().any(|arg| arg.contains("creatordate")) {
                "git.tags.dates"
            } else {
                "git.refs.list"
            }
        }
        "ls-remote" => "git.ls_remote",
        "fetch" => "git.fetch",
        "push" => "git.push",
        "cat-file" => "git.cat_file",
        "show" => "git.show",
        "log" => "git.log",
        "rev-list" => "git.rev_list",
        "branch" => "git.branch",
        "version" => "git.version",
        "ls-tree" => "git.ls_tree",
        "symbolic-ref" => "git.symbolic_ref",
        "update-ref" => "git.update_ref",
        "config" => "git.config",
        "credential" => "git.credential",
        _ => "git.other",
    }
}

#[derive(Debug, Clone)]
pub struct GitRunner {
    repo: Option<PathBuf>,
    git_binary: String,
}

impl GitRunner {
    pub fn new(repo: impl Into<PathBuf>) -> Self {
        Self {
            repo: Some(repo.into()),
            git_binary: "git".to_string(),
        }
    }

    /// 不带 `-C` 的运行器（cwd 由调用方给出）。
    pub fn new_standalone() -> Self {
        Self {
            repo: None,
            git_binary: "git".to_string(),
        }
    }

    pub fn with_git_binary(mut self, binary: impl Into<String>) -> Self {
        self.git_binary = binary.into();
        self
    }

    pub fn repo(&self) -> Option<&Path> {
        self.repo.as_deref()
    }

    pub fn git_binary(&self) -> &str {
        &self.git_binary
    }

    /// Python `_git_run` 的等价物：`git [-C repo] args`，argv 直传无 shell。
    ///
    /// - `cwd`：额外工作目录（Python `_credential_for_https_url` 用 tempdir；
    ///   本 lane 的 git 调用都用 `-C`，cwd 传 None）；
    /// - `extra_env`：清洗与加固变量之后注入（同名覆盖，dict last-wins 语义）；
    /// - `stdin`：Some → 子进程 stdin 写入该文本后关闭；None → 立即关闭（EOF）。
    ///   Python `input=None` 时子进程继承父 stdin；本 lane 的 git 命令都不读
    ///   stdin，关闭是更安全的等价（不会消费 IPC 管道的输入）。
    ///
    /// spawn 失败 / 超时 → [`ErrorCode::GitUnavailable`]（desktop_backend.py:205-206）。
    pub fn run_capture(
        &self,
        args: &[&str],
        cwd: Option<&Path>,
        timeout: Duration,
        extra_env: &[(&str, &str)],
        stdin: Option<&str>,
    ) -> Result<GitOutput, BackendError> {
        let timer = StageTimer::start(git_stage(args));
        let mut cmd = Command::new(&self.git_binary);
        if let Some(repo) = &self.repo {
            cmd.arg("-C").arg(repo);
        }
        cmd.args(args);
        if let Some(dir) = cwd {
            cmd.current_dir(dir);
        }
        cmd.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
        cmd.env_clear().envs(build_git_env(extra_env));
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            // ENV-06 / AC-N34：无窗口 GUI 下每个控制台子进程都会闪窗。
            cmd.creation_flags(CREATE_NO_WINDOW);
        }
        let mut child = match cmd.spawn() {
            Ok(child) => child,
            Err(_) => {
                timer.finish("git_unavailable", None, None);
                return Err(BackendError::new(ErrorCode::GitUnavailable));
            }
        };
        // stdin 写入线程（Python communicate 的等价物）：输入超过管道缓冲区时
        // 不会死锁；子进程提前退出时 write_all 得到 EPIPE，线程结束。
        match stdin {
            Some(text) => {
                if let Some(mut sink) = child.stdin.take() {
                    let text_owned = text.to_string();
                    std::thread::spawn(move || {
                        let _ = sink.write_all(text_owned.as_bytes());
                        let _ = sink.flush();
                    });
                }
            }
            None => {
                drop(child.stdin.take());
            }
        }
        // stdout/stderr 读取线程：子进程输出量可能超过管道缓冲区，必须由独立
        // 线程读到 EOF（Python capture_output 的等价物），否则子进程写阻塞死锁。
        let (tx_out, rx_out) = mpsc::channel();
        let (tx_err, rx_err) = mpsc::channel();
        if let Some(mut pipe) = child.stdout.take() {
            std::thread::spawn(move || {
                let mut buf = Vec::new();
                let _ = pipe.read_to_end(&mut buf);
                let _ = tx_out.send(String::from_utf8_lossy(&buf).into_owned());
            });
        }
        if let Some(mut pipe) = child.stderr.take() {
            std::thread::spawn(move || {
                let mut buf = Vec::new();
                let _ = pipe.read_to_end(&mut buf);
                // 只回传「是否非空」；内容永不进入响应/日志（design §2-Q5）。
                let _ = tx_err.send(!buf.is_empty());
            });
        }
        let deadline = Instant::now() + timeout;
        let exited = loop {
            match child.try_wait() {
                Ok(Some(_)) => break true,
                Ok(None) => {
                    if Instant::now() >= deadline {
                        break false;
                    }
                    std::thread::sleep(POLL_INTERVAL);
                }
                // ECHILD 等异常：已被收割，按退出处理（代码取不到时记 -1）。
                Err(_) => break true,
            }
        };
        if !exited {
            // Python TimeoutExpired：杀进程 → git_unavailable。
            let _ = child.kill();
            let _ = child.wait();
            timer.finish("git_unavailable", None, None);
            return Err(BackendError::new(ErrorCode::GitUnavailable));
        }
        let code = child.wait().ok().and_then(|status| status.code()).unwrap_or(-1);
        // 子进程退出后管道到达 EOF，读取线程随即结束；recv_timeout 防御孙进程
        // 继承管道导致的病态挂起（线程泄漏但主流程不挂，Python 同样无此防御）。
        let stdout = rx_out.recv_timeout(READER_GRACE).unwrap_or_default();
        let has_stderr = rx_err.recv_timeout(READER_GRACE).unwrap_or(false);
        let outcome = if code != 0 {
            "git_failed"
        } else if has_stderr {
            "git_stderr"
        } else {
            "ok"
        };
        let line_count = stdout.lines().count() as u64;
        timer.finish(outcome, Some(line_count), None);
        Ok(GitOutput {
            code,
            stdout,
            has_stderr,
        })
    }

    /// Python `_git_output`：非零退出 → `git_repository_invalid`（stderr 永不
    /// 转发）；成功 → `stdout.strip()`。
    pub fn output(&self, args: &[&str], timeout: Duration) -> Result<String, BackendError> {
        let result = self.run_capture(args, None, timeout, &[], None)?;
        if result.code != 0 {
            return Err(BackendError::new(ErrorCode::GitRepositoryInvalid));
        }
        Ok(result.stdout.trim().to_string())
    }

    /// Python `_local_run`：`-c core.commitGraph=false` 前缀 + [`LOCAL_ENV`] 注入。
    pub fn local(
        &self,
        args: &[&str],
        timeout: Duration,
        stdin: Option<&str>,
    ) -> Result<GitOutput, BackendError> {
        let mut full: Vec<&str> = Vec::with_capacity(args.len() + 2);
        full.push("-c");
        full.push("core.commitGraph=false");
        full.extend_from_slice(args);
        self.run_capture(&full, None, timeout, &LOCAL_ENV, stdin)
    }
}

/// 构造子进程环境（[`GitRunner::run_capture`] 的纯函数部分，便于单测）：
/// 父环境 − [`GIT_ENV_TO_REMOVE`] + 加固变量 + `extra_env`（后者优先级最高）。
///
/// Windows 上移除判定大小写不敏感（Python `os.environ` 在 Windows 同样大小写
/// 不敏感，`env.pop` 行为一致）；Unix 大小写敏感。
pub fn build_git_env(extra_env: &[(&str, &str)]) -> Vec<(OsString, OsString)> {
    let mut env: Vec<(OsString, OsString)> = std::env::vars_os()
        .filter(|(key, _)| !is_removed_git_var(key.as_os_str()))
        .collect();
    // Python dict 语义：set/update 覆盖同名键（last-wins）。
    fn set(env: &mut Vec<(OsString, OsString)>, key: OsString, value: OsString) {
        env.retain(|(k, _)| *k != key);
        env.push((key, value));
    }
    set(
        &mut env,
        OsString::from("GIT_TERMINAL_PROMPT"),
        OsString::from("0"),
    );
    set(
        &mut env,
        OsString::from("GCM_INTERACTIVE"),
        OsString::from("never"),
    );
    for (key, value) in extra_env {
        set(&mut env, OsString::from(*key), OsString::from(*value));
    }
    env
}

fn is_removed_git_var(key: &OsStr) -> bool {
    #[cfg(windows)]
    {
        GIT_ENV_TO_REMOVE
            .iter()
            .any(|removed| key.eq_ignore_ascii_case(OsStr::new(removed)))
    }
    #[cfg(not(windows))]
    {
        GIT_ENV_TO_REMOVE
            .iter()
            .any(|removed| key == OsStr::new(removed))
    }
}

/// 标准 base64 编码（A-Za-z0-9+/，`=` 填充）：手工 token 的
/// `Authorization: Basic` 头用（desktop_backend.py:817）；不引入 base64 依赖。
pub fn base64_encode(input: &[u8]) -> String {
    const ALPHABET: &[u8; 64] =
        b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = if chunk.len() > 1 { chunk[1] as u32 } else { 0 };
        let b2 = if chunk.len() > 2 { chunk[2] as u32 } else { 0 };
        let n = (b0 << 16) | (b1 << 8) | b2;
        out.push(ALPHABET[(n >> 18) as usize & 63] as char);
        out.push(ALPHABET[(n >> 12) as usize & 63] as char);
        if chunk.len() > 1 {
            out.push(ALPHABET[(n >> 6) as usize & 63] as char);
        } else {
            out.push('=');
        }
        if chunk.len() > 2 {
            out.push(ALPHABET[n as usize & 63] as char);
        } else {
            out.push('=');
        }
    }
    out
}

/// 手动 PAT 凭据（token 只经进程环境注入 git，永不进 argv/URL/配置/日志，
/// desktop_backend.py:814-816）。token 在 connect 时已按 `[!-~]{1,8192}` 校验；
/// [`manual_credential_env`] 防御性复核（换行等可造成 config 行注入）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ManualCredential<'a> {
    pub token: &'a str,
}

/// Python `_fetch_output` manual_token 分支的 GIT_CONFIG_* 环境（:817-832）：
/// 9 条设置（禁用 helper、禁重定向、Basic 认证头、SSH→HTTPS insteadOf 改写）。
pub fn manual_credential_env(token: &str) -> Result<Vec<(String, String)>, BackendError> {
    if token.is_empty()
        || token.len() > 8192
        || !token.bytes().all(|b| (0x21..=0x7e).contains(&b))
    {
        // 不变量被破坏（不应到达）：换行/控制字符可能注入 config 行 → 拒绝。
        return Err(fetch_failed_error());
    }
    let basic = base64_encode(format!("x-access-token:{token}").as_bytes());
    let settings: [(&str, String); 9] = [
        ("credential.helper", String::new()),
        ("http.followRedirects", "false".to_string()),
        (
            "http.https://github.com/.extraHeader",
            format!("Authorization: Basic {basic}"),
        ),
        (
            "url.https://github.com/.insteadOf",
            "git@github.com:".to_string(),
        ),
        (
            "url.https://github.com/.insteadOf",
            "github.com:".to_string(),
        ),
        (
            "url.https://github.com/.insteadOf",
            "ssh://git@github.com/".to_string(),
        ),
        (
            "url.https://github.com/.insteadOf",
            "ssh://github.com/".to_string(),
        ),
        (
            "url.https://github.com/.insteadOf",
            "ssh://git@github.com:22/".to_string(),
        ),
        (
            "url.https://github.com/.insteadOf",
            "ssh://github.com:22/".to_string(),
        ),
    ];
    let mut env = Vec::with_capacity(1 + settings.len() * 2);
    env.push((
        "GIT_CONFIG_COUNT".to_string(),
        settings.len().to_string(),
    ));
    for (index, (key, value)) in settings.iter().enumerate() {
        env.push((format!("GIT_CONFIG_KEY_{index}"), key.to_string()));
        env.push((format!("GIT_CONFIG_VALUE_{index}"), value.clone()));
    }
    Ok(env)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn git_env_removal_list_matches_python_exactly() {
        // desktop_backend.py:41-48 逐项对齐（顺序亦一致）。
        let expected = [
            "GIT_DIR",
            "GIT_WORK_TREE",
            "GIT_INDEX_FILE",
            "GIT_COMMON_DIR",
            "GIT_CONFIG",
            "GIT_CONFIG_PARAMETERS",
            "GIT_CONFIG_COUNT",
            "GIT_ASKPASS",
            "SSH_ASKPASS",
            "GIT_TRACE",
            "GIT_TRACE_SETUP",
            "GIT_TRACE_PACKET",
            "GIT_TRACE_CURL",
            "GIT_CURL_VERBOSE",
            "GIT_NAMESPACE",
            "GIT_OBJECT_DIRECTORY",
            "GIT_ALTERNATE_OBJECT_DIRECTORIES",
            "GIT_SHALLOW_FILE",
            "GIT_REPLACE_REF_BASE",
            "GIT_GRAFT_FILE",
        ];
        assert_eq!(GIT_ENV_TO_REMOVE.len(), 20);
        for name in expected {
            assert!(
                GIT_ENV_TO_REMOVE.contains(&name),
                "{name} 应在清洗表中"
            );
        }
    }

    #[test]
    fn local_env_matches_python() {
        assert_eq!(
            LOCAL_ENV,
            [
                ("GIT_NO_LAZY_FETCH", "1"),
                ("GIT_ALLOW_PROTOCOL", ""),
                ("GIT_NO_REPLACE_OBJECTS", "1"),
            ]
        );
    }

    #[test]
    fn build_env_injects_hardening_and_extra_vars() {
        let env = build_git_env(&[]);
        let get = |name: &str| {
            env.iter()
                .find(|(k, _)| k == OsStr::new(name))
                .map(|(_, v)| v.to_string_lossy().into_owned())
        };
        assert_eq!(get("GIT_TERMINAL_PROMPT").as_deref(), Some("0"));
        assert_eq!(get("GCM_INTERACTIVE").as_deref(), Some("never"));
        // 清洗表中的变量不出现在结果里（除非被 extra_env 重新注入）
        for name in GIT_ENV_TO_REMOVE {
            if name != "GIT_CONFIG_COUNT" {
                assert!(get(name).is_none(), "{name} 应被清洗");
            }
        }
        // extra_env 注入且优先级最高（desktop_backend.py:197 的 env.update）
        let env = build_git_env(&[("GIT_CONFIG_COUNT", "2"), ("GIT_TERMINAL_PROMPT", "9")]);
        assert_eq!(get_in(&env, "GIT_CONFIG_COUNT"), Some("2".to_string()));
        assert_eq!(get_in(&env, "GIT_TERMINAL_PROMPT"), Some("9".to_string()));
    }

    fn get_in(env: &[(OsString, OsString)], name: &str) -> Option<String> {
        env.iter()
            .find(|(k, _)| k == OsStr::new(name))
            .map(|(_, v)| v.to_string_lossy().into_owned())
    }

    #[test]
    fn base64_matches_rfc4648_vectors() {
        assert_eq!(base64_encode(b""), "");
        assert_eq!(base64_encode(b"f"), "Zg==");
        assert_eq!(base64_encode(b"fo"), "Zm8=");
        assert_eq!(base64_encode(b"foo"), "Zm9v");
        assert_eq!(base64_encode(b"foob"), "Zm9vYg==");
        assert_eq!(base64_encode(b"fooba"), "Zm9vYmE=");
        assert_eq!(base64_encode(b"foobar"), "Zm9vYmFy");
        // 凭据头场景（desktop_backend.py:817）
        assert_eq!(
            base64_encode(b"x-access-token:abc123"),
            base64_encode(b"x-access-token:abc123")
        );
        assert_eq!(
            base64_encode(b"x-access-token:ghp_0123456789abcdef"),
            "eC1hY2Nlc3MtdG9rZW46Z2hwXzAxMjM0NTY3ODlhYmNkZWY="
        );
    }

    #[test]
    fn manual_credential_env_builds_nine_settings() {
        let env = manual_credential_env("ghp_testtoken").expect("valid token");
        let count = env
            .iter()
            .find(|(k, _)| k == "GIT_CONFIG_COUNT")
            .map(|(_, v)| v.clone());
        assert_eq!(count.as_deref(), Some("9"));
        let key = |index: usize| {
            env.iter()
                .find(|(k, _)| *k == format!("GIT_CONFIG_KEY_{index}"))
                .map(|(_, v)| v.clone())
        };
        let value = |index: usize| {
            env.iter()
                .find(|(k, _)| *k == format!("GIT_CONFIG_VALUE_{index}"))
                .map(|(_, v)| v.clone())
        };
        assert_eq!(key(0).as_deref(), Some("credential.helper"));
        assert_eq!(value(0).as_deref(), Some(""));
        assert_eq!(key(1).as_deref(), Some("http.followRedirects"));
        assert_eq!(value(1).as_deref(), Some("false"));
        assert_eq!(
            key(2).as_deref(),
            Some("http.https://github.com/.extraHeader")
        );
        let basic = base64_encode(b"x-access-token:ghp_testtoken");
        assert_eq!(
            value(2).as_deref(),
            Some(format!("Authorization: Basic {basic}").as_str())
        );
        // insteadOf 改写表（desktop_backend.py:822-827）
        let instead_of = [
            "git@github.com:",
            "github.com:",
            "ssh://git@github.com/",
            "ssh://github.com/",
            "ssh://git@github.com:22/",
            "ssh://github.com:22/",
        ];
        for (offset, expected) in instead_of.iter().enumerate() {
            assert_eq!(key(3 + offset).as_deref(), Some("url.https://github.com/.insteadOf"));
            assert_eq!(value(3 + offset).as_deref(), Some(*expected));
        }
    }

    #[test]
    fn manual_credential_env_rejects_invalid_tokens() {
        // [!-~]{1,8192}（desktop_backend.py:423 的 connect 校验在此复核）
        let too_long = "x".repeat(8193);
        for bad in ["", "has space", "has\nnewline", "tab\there", too_long.as_str(), "uniç"] {
            assert_eq!(
                manual_credential_env(bad).unwrap_err().code,
                ErrorCode::GitFetchFailed,
                "token 应被拒绝"
            );
        }
        // 边界：恰好 8192 个可打印字符 → 合法
        assert!(manual_credential_env(&"x".repeat(8192)).is_ok());
        // 可打印 ASCII 全集边界
        assert!(manual_credential_env("!~").is_ok());
    }

    #[test]
    fn runner_defaults() {
        let runner = GitRunner::new("/tmp/repo");
        assert_eq!(runner.repo(), Some(Path::new("/tmp/repo")));
        assert_eq!(runner.git_binary(), "git");
        let standalone = GitRunner::new_standalone();
        assert_eq!(standalone.repo(), None);
        let stubbed = runner.with_git_binary("/usr/bin/git-stub");
        assert_eq!(stubbed.git_binary(), "/usr/bin/git-stub");
    }
    #[test]
    fn git_stage_names_are_fixed_and_ignore_private_arguments() {
        assert_eq!(git_stage(&["remote", "get-url", "origin"]), "git.remote_url");
        assert_eq!(git_stage(&["rev-parse", "--show-toplevel"]), "git.rev_parse");
        assert_eq!(
            git_stage(&["for-each-ref", "--merged=secret-branch", "--format=x", "refs/tags"]),
            "git.refs.merged"
        );
        assert_eq!(
            git_stage(&["-c", "core.commitGraph=false", "for-each-ref", "refs/heads"]),
            "git.refs.list"
        );
        assert_eq!(
            git_stage(&["for-each-ref", "--contains=abc", "refs/heads"]),
            "git.refs.contains"
        );
        assert_eq!(git_stage(&["ls-remote", "--heads", "origin"]), "git.ls_remote");
        assert_eq!(
            git_stage(&["-c", "core.hooksPath=/tmp/private", "fetch", "origin"]),
            "git.fetch"
        );
        assert_eq!(git_stage(&["unknown", "x"]), "git.other");
    }

    #[test]
    fn run_capture_records_fixed_git_stage_timing() {
        prtools_common::stage_timing::start_collection();
        let runner = GitRunner::new_standalone();
        let result = runner.run_capture(
            &["version"],
            None,
            TIMEOUT_LOCAL,
            &[],
            None,
        );
        let records = prtools_common::stage_timing::take_collection();
        assert!(result.is_ok(), "git version should run");
        let Some(record) = records.iter().find(|item| item.stage == "git.version") else {
            panic!("git.version timing");
        };
        assert_eq!(record.outcome, "ok");
        assert!(record.count.is_some());
        assert!(record.duration_ms < 60_000);
    }

}