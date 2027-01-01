//! GUI 侧逐行 JSON IPC 客户端，逐条对齐 `prtools/app/desktop_client.py`
//! （`DesktopBackendClient`，330 行）。
//!
//! 语义要点：
//! - worker 生命周期与 mode 路由（`_command`/`_start`，desktop_client.py:98-143）：
//!   非 Windows 直接 spawn 同目录 worker 二进制；Windows 经 `wsl.exe -d <distro>
//!   --exec <worker>`（复用 `prtools_gitops::wsl` 的路由纯函数）。mode 变化或进程
//!   退出时关闭旧 worker 再启动新 worker；Windows ↔ WSL 切换使旧会话作废。
//! - 请求/响应（`call`，:145-200）：紧凑 JSON + '\n'；请求上限
//!   [`MAX_REQUEST_CHARS`]（`request_too_large`），响应上限 [`MAX_RESPONSE_CHARS`]
//!   （超限/EOF/非法 JSON → `backend_unavailable` 并关闭 worker）；错误 envelope
//!   透传固定错误码与安全文案。
//! - 诊断日志（`_log_event`，:32-50）：复用 `prtools_common::diag_log`（256KB 轮换）；
//!   只写 `时间\t动作\t结果码[\t耗时ms]`，绝不写路径/仓库名/凭据/原始消息。
//! - `close`（:311-330）：终止 worker、关管道、清 mode。
//!
//! 可测性：worker 传输抽象为 [`WorkerTransport`]（生产实现 [`ProcessTransport`]
//! spawn 真子进程；测试用内存假 worker 喂预置响应行），客户端逻辑可完全 headless
//! 测试，无需真实子进程或网络。
//!
//! 与 Python 版的受控差异 / 偏离：
//! 1. 错误类型为 [`ClientError`]（`code: String` + 安全 `message`）：GUI 端专属错误码
//!    `wsl_backend_unavailable` / `backend_unavailable` 不在 `prtools_proto::ErrorCode`
//!    的共享枚举内（见 proto/gitops README 偏离说明），故客户端保留 wire 码字符串。
//! 2. `RouteMode` 只有 `Local`/`Wsl { distro }`（`prtools_gitops::wsl`），Windows 原生
//!    与 Linux/macOS 本地的日志标签统一记作 `start:local`（Python 分别为
//!    `start:windows` / `start:local`）；仅日志标签差异，无行为影响。
//! 3. 请求尺寸按编码后字符数（`.chars().count()`）对齐 Python `len(str)`；真实子进程
//!    读取响应按 UTF-8 字节数（`MAX_RESPONSE_CHARS + 1` 字节）截断，非 ASCII 时比
//!    Python 的字符口径更早判定不可用（偏保守，与 proto/worker 已记录的差异同向）。
//!    响应以 `serde_json::Value` 解析（对齐 Python `json.loads` 后手工检查 envelope 的
//!    宽容语义：未知错误码透传、缺 message 取默认文案、`error` 非对象返回固定文案）。
//! 4. worker 关闭顺序：关闭 stdin（EOF 触发 worker 退出）→ 最长等待 2s → kill →
//!    丢弃 stdout（Python：stdin.close → terminate → wait(2) → kill → stdout.close）。
//!    Rust std 无跨平台 SIGTERM 封装，以 EOF + kill 等价清理。
//! 5. 内部以 `Mutex` 串行化全部请求（对齐 Python `_lock`，:95、:146），保持 GUI 多线程
//!    调用下的行协议完整。

use std::fmt;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::path::PathBuf;
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use prtools_common::{DiagLog, TimingRecord};
use prtools_gitops::wsl::{
    parse_wslpath_output, route_command, same_mode, wsl_worker_argv, wslpath_argv, RouteCommand,
    RouteMode,
};
use prtools_proto::{MAX_REQUEST_CHARS, MAX_RESPONSE_CHARS};
use serde_json::{Map, Value};

/// 隐藏控制台子进程的 Windows 创建标志（desktop_client.py:61、70）。
pub const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// `wslpath -u` 探测超时（desktop_client.py:79）。
const WSLPATH_TIMEOUT: Duration = Duration::from_secs(15);

/// GUI 侧客户端错误：固定 wire 码 + 安全文案（不含凭据/路径/原始异常）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClientError {
    pub code: String,
    pub message: String,
}

impl ClientError {
    pub fn new(code: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            code: code.into(),
            message: message.into(),
        }
    }

    fn backend_unavailable(message: &str) -> Self {
        Self::new("backend_unavailable", message)
    }

    fn wsl_backend_unavailable(message: &str) -> Self {
        Self::new("wsl_backend_unavailable", message)
    }

    fn request_too_large() -> Self {
        Self::new("request_too_large", "The desktop request is too large.")
    }

    fn invalid_request(message: &str) -> Self {
        Self::new("invalid_request", message)
    }
}

impl fmt::Display for ClientError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.code, self.message)
    }
}

impl std::error::Error for ClientError {}

/// `wslpath -u` 子进程结果（desktop_client.py:76-85）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WslpathOutput {
    pub returncode: i32,
    pub stdout: String,
}

/// 单个 worker 进程句柄（`subprocess.Popen` 的最小操作集）。
pub trait WorkerProcess: Send {
    /// 进程是否仍在运行（Python `poll() is None`）。
    fn is_running(&mut self) -> bool;
    /// 写入一行完整请求并 flush。
    fn write_line(&mut self, line: &str) -> io::Result<()>;
    /// 读取一行响应，最多 `max_chars + 1` 字节；空串表示 EOF
    /// （Python `readline(MAX_RESPONSE_CHARS + 1)`）。
    fn read_line(&mut self, max_chars: usize) -> io::Result<String>;
    /// 终止进程并关闭管道。
    fn close(&mut self);
}

/// worker 传输抽象：生产实现 spawn 真子进程；测试实现用内存假 worker。
pub trait WorkerTransport: Send {
    /// 启动 worker 子进程（`subprocess.Popen`，stderr 丢弃）。
    fn spawn(&mut self, argv: &[String]) -> io::Result<Box<dyn WorkerProcess>>;
    /// 运行 `wsl.exe ... wslpath -u <windows_path>`（`_windows_path_in_wsl`）。
    fn run_wslpath(&mut self, argv: &[String]) -> io::Result<WslpathOutput>;
}

/// 生产传输：真实子进程。
#[derive(Debug, Default)]
pub struct ProcessTransport;

fn native_command(argv: &[String]) -> io::Result<Command> {
    let Some((program, args)) = argv.split_first() else {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "empty worker command",
        ));
    };
    let mut command = Command::new(program);
    command.args(args);
    // worker 通过环境变量启用脱敏子阶段耗时收集，保持请求/响应 wire 字段不变。
    command.env("PRTOOLS_STAGE_TIMINGS", "1");
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // 隐藏 wsl.exe / worker 控制台窗口（desktop_client.py:64-70；ENV-06）。
        command.creation_flags(CREATE_NO_WINDOW);
        // WSL 不默认转发 Windows 环境变量；显式声明转发 timing 开关。
        let entry = "PRTOOLS_STAGE_TIMINGS/w";
        let existing = std::env::var("WSLENV").unwrap_or_default();
        let combined = if existing.is_empty() {
            entry.to_string()
        } else if existing
            .split(':')
            .any(|part| part.starts_with("PRTOOLS_STAGE_TIMINGS"))
        {
            existing
        } else {
            format!("{existing}:{entry}")
        };
        command.env("WSLENV", combined);
    }
    Ok(command)
}

struct ChildProcess {
    child: Child,
    stdin: Option<ChildStdin>,
    stdout: Option<BufReader<ChildStdout>>,
}

impl WorkerProcess for ChildProcess {
    fn is_running(&mut self) -> bool {
        matches!(self.child.try_wait(), Ok(None))
    }

    fn write_line(&mut self, line: &str) -> io::Result<()> {
        let stdin = self.stdin.as_mut().ok_or_else(|| {
            io::Error::new(io::ErrorKind::BrokenPipe, "worker stdin is closed")
        })?;
        stdin.write_all(line.as_bytes())?;
        stdin.flush()
    }

    fn read_line(&mut self, max_chars: usize) -> io::Result<String> {
        let stdout = self.stdout.as_mut().ok_or_else(|| {
            io::Error::new(io::ErrorKind::BrokenPipe, "worker stdout is closed")
        })?;
        let mut buffer = Vec::new();
        {
            // 与 Python readline(limit) 同义：最多读取 limit 字节（+1 用于检测超限）。
            let mut limited = (&mut *stdout).take(max_chars as u64 + 1);
            limited.read_until(b'\n', &mut buffer)?;
        }
        // Python 以 encoding="utf-8", errors="replace" 读取：非法 UTF-8 替换后交由
        // JSON 解析判定（非法响应），不视为管道 I/O 失败。
        Ok(String::from_utf8_lossy(&buffer).into_owned())
    }

    fn close(&mut self) {
        // 关闭 stdin 触发 worker EOF 退出（desktop_client.py:318-330）。
        drop(self.stdin.take());
        for _ in 0..20 {
            match self.child.try_wait() {
                Ok(Some(_)) => break,
                Ok(None) => std::thread::sleep(Duration::from_millis(100)),
                Err(_) => break,
            }
        }
        if let Ok(None) = self.child.try_wait() {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
        drop(self.stdout.take());
    }
}

impl WorkerTransport for ProcessTransport {
    fn spawn(&mut self, argv: &[String]) -> io::Result<Box<dyn WorkerProcess>> {
        let mut command = native_command(argv)?;
        command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        let mut child = command.spawn()?;
        let stdin = child.stdin.take();
        let stdout = child.stdout.take().map(BufReader::new);
        Ok(Box::new(ChildProcess {
            child,
            stdin,
            stdout,
        }))
    }

    fn run_wslpath(&mut self, argv: &[String]) -> io::Result<WslpathOutput> {
        let mut command = native_command(argv)?;
        command
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        let mut child = command.spawn()?;
        let deadline = Instant::now() + WSLPATH_TIMEOUT;
        loop {
            match child.try_wait()? {
                Some(status) => {
                    let mut output = Vec::new();
                    if let Some(mut stdout) = child.stdout.take() {
                        let _ = stdout.read_to_end(&mut output);
                    }
                    // Python text=True, encoding="utf-8", errors="replace"。
                    let stdout = String::from_utf8_lossy(&output).into_owned();
                    return Ok(WslpathOutput {
                        returncode: status.code().unwrap_or(-1),
                        stdout,
                    });
                }
                None => {
                    if Instant::now() >= deadline {
                        let _ = child.kill();
                        let _ = child.wait();
                        return Err(io::Error::new(
                            io::ErrorKind::TimedOut,
                            "wslpath timed out",
                        ));
                    }
                    std::thread::sleep(Duration::from_millis(10));
                }
            }
        }
    }
}

/// `_command` 的完整解析结果。
struct WorkerCommand {
    argv: Vec<String>,
    mode: RouteMode,
    repository_path: Option<String>,
}

/// worker 随响应返回的脱敏子阶段耗时（仅固定标识与数值）。
#[derive(Debug, Clone)]
struct OwnedStageTiming {
    stage: String,
    outcome: String,
    cache_hit: Option<bool>,
    duration_ms: u64,
    count: Option<u64>,
}

const MAX_STAGE_TIMINGS: usize = 256;

fn safe_stage_token(value: &str) -> bool {
    value.len() <= 64
        && value
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'_' || byte == b'.')
        && value.contains('.')
        && ["git.", "repo.", "fs.", "tag.", "cred.", "api."]
            .iter()
            .any(|prefix| value.starts_with(prefix))
}

fn safe_outcome_token(value: &str) -> bool {
    matches!(
        value,
        "ok"
            | "failed"
            | "unsupported"
            | "partial"
            | "unverified"
            | "unavailable"
            | "git_failed"
            | "git_stderr"
            | "git_unavailable"
            | "git_ref_case_conflict"
            | "api_error"
    )
}

/// 从响应 envelope 取出内部 `_timings` 并移除，防止进入业务数据。
/// 只接受固定阶段/结果字符集与数值字段；非法条目静默丢弃。
fn extract_stage_timings(response: &mut Value) -> Vec<OwnedStageTiming> {
    let Some(object) = response.as_object_mut() else {
        return Vec::new();
    };
    let Some(Value::Array(items)) = object.remove("_timings") else {
        return Vec::new();
    };
    let mut timings = Vec::new();
    for item in items.into_iter().take(MAX_STAGE_TIMINGS) {
        let Some(object) = item.as_object() else {
            continue;
        };
        let Some(stage) = object.get("stage").and_then(Value::as_str) else {
            continue;
        };
        let Some(outcome) = object.get("outcome").and_then(Value::as_str) else {
            continue;
        };
        let Some(duration_ms) = object.get("duration_ms").and_then(Value::as_u64) else {
            continue;
        };
        if !safe_stage_token(stage) || !safe_outcome_token(outcome) {
            continue;
        }
        timings.push(OwnedStageTiming {
            stage: stage.to_string(),
            outcome: outcome.to_string(),
            cache_hit: object.get("cache_hit").and_then(Value::as_bool),
            duration_ms,
            count: object.get("count").and_then(Value::as_u64),
        });
    }
    timings
}

/// 客户端内部状态（受 `Mutex` 保护，对齐 Python `_lock`）。
struct ClientInner {
    transport: Box<dyn WorkerTransport>,
    process: Option<Box<dyn WorkerProcess>>,
    mode: Option<RouteMode>,
    wsl_repo_path: Option<String>,
    pending_stage_timings: Vec<OwnedStageTiming>,
}

impl ClientInner {
    fn process_running(&mut self) -> bool {
        match self.process.as_mut() {
            Some(process) => process.is_running(),
            None => false,
        }
    }

    /// `close`（desktop_client.py:311-330）：终止 worker、关管道、清 mode。
    fn close(&mut self, log: &DiagLog) {
        let process = self.process.take();
        self.mode = None;
        self.wsl_repo_path = None;
        if let Some(mut process) = process {
            log.log_event("worker", "stop", None);
            process.close();
        }
    }

    /// `_command`（desktop_client.py:98-121）：路由纯函数 + wslpath 探测。
    fn resolve_command(
        &mut self,
        worker_path: &str,
        is_windows: bool,
        repository_path: Option<&str>,
    ) -> Result<WorkerCommand, ClientError> {
        match route_command(repository_path, worker_path, is_windows) {
            Err(error) => Err(ClientError::new(error.code(), error.message)),
            Ok(RouteCommand::Local {
                argv,
                mode,
                repository_path,
            }) => Ok(WorkerCommand {
                argv,
                mode,
                repository_path,
            }),
            Ok(RouteCommand::Wsl {
                distro,
                worker_linux_path,
                repository_path,
            }) => {
                let argv = wsl_worker_argv(&distro, &worker_linux_path);
                let repository_path = if repository_path.is_empty() {
                    None
                } else {
                    Some(repository_path)
                };
                Ok(WorkerCommand {
                    argv,
                    mode: RouteMode::Wsl { distro },
                    repository_path,
                })
            }
            Ok(RouteCommand::WslConvertWorkerPath {
                distro,
                windows_worker_path,
                repository_path,
            }) => {
                let probe_argv = wslpath_argv(&windows_worker_path, &distro);
                let output = self
                    .transport
                    .run_wslpath(&probe_argv)
                    .map_err(|_| {
                        ClientError::wsl_backend_unavailable(
                            "Could not locate the application in the selected WSL distribution.",
                        )
                    })?;
                if output.returncode != 0 {
                    return Err(ClientError::wsl_backend_unavailable(
                        "The application directory is not accessible from the selected WSL distribution.",
                    ));
                }
                let worker_linux_path = parse_wslpath_output(&output.stdout)
                    .map_err(|error| ClientError::new(error.code(), error.message))?;
                let argv = wsl_worker_argv(&distro, &worker_linux_path);
                Ok(WorkerCommand {
                    argv,
                    mode: RouteMode::Wsl { distro },
                    repository_path: Some(repository_path),
                })
            }
        }
    }

    /// `_start`（desktop_client.py:123-143）：复用同 mode 存活 worker，否则重启。
    fn start(
        &mut self,
        worker_path: &str,
        is_windows: bool,
        repository_path: Option<&str>,
        log: &DiagLog,
    ) -> Result<(), ClientError> {
        let command = self.resolve_command(worker_path, is_windows, repository_path)?;
        let alive = self.process_running();
        let reusable = alive
            && self
                .mode
                .as_ref()
                .is_some_and(|mode| same_mode(mode, &command.mode));
        if reusable {
            if command.repository_path.is_some() {
                self.wsl_repo_path = command.repository_path;
            }
            return Ok(());
        }
        self.close(log);
        let process = self.transport.spawn(&command.argv).map_err(|_| {
            ClientError::backend_unavailable("The desktop backend could not be started.")
        })?;
        let mode_label = match &command.mode {
            RouteMode::Local => "local",
            RouteMode::Wsl { .. } => "wsl",
        };
        log.log_event("worker", &format!("start:{mode_label}"), None);
        self.process = Some(process);
        self.mode = Some(command.mode);
        self.wsl_repo_path = command.repository_path;
        Ok(())
    }

    /// 写入请求行并读取响应行（desktop_client.py:162-182 的 I/O 部分）。
    fn exchange(&mut self, encoded: &str, log: &DiagLog) -> Result<String, ClientError> {
        let write_failed = match self.process.as_mut() {
            Some(process) => process.write_line(encoded).is_err(),
            None => {
                return Err(ClientError::backend_unavailable(
                    "The desktop backend is not running.",
                ))
            }
        };
        if write_failed {
            self.close(log);
            return Err(ClientError::backend_unavailable(
                "The desktop backend stopped unexpectedly.",
            ));
        }
        let read_result = match self.process.as_mut() {
            Some(process) => process.read_line(MAX_RESPONSE_CHARS),
            None => {
                return Err(ClientError::backend_unavailable(
                    "The desktop backend is not running.",
                ))
            }
        };
        let line = match read_result {
            Ok(line) => line,
            Err(_) => {
                self.close(log);
                return Err(ClientError::backend_unavailable(
                    "The desktop backend stopped unexpectedly.",
                ));
            }
        };
        if line.is_empty() || line.chars().count() > MAX_RESPONSE_CHARS {
            self.close(log);
            return Err(ClientError::backend_unavailable(
                "The desktop backend returned no usable response.",
            ));
        }
        Ok(line)
    }
}

/// GUI 侧 worker 客户端（`DesktopBackendClient`）。
pub struct DesktopBackendClient {
    inner: Mutex<ClientInner>,
    worker_path: String,
    is_windows: bool,
    log: DiagLog,
}

impl Default for DesktopBackendClient {
    fn default() -> Self {
        Self::new()
    }
}

impl DesktopBackendClient {
    /// 生产构造函数：同目录 `prtools-worker(.exe)`、当前平台路由、真实子进程传输、
    /// 可执行文件所在目录日志。
    pub fn new() -> Self {
        let is_windows = cfg!(windows);
        let log_directory = std::env::current_exe()
            .ok()
            .and_then(|path| path.parent().map(std::path::Path::to_path_buf))
            .unwrap_or_else(|| std::path::PathBuf::from("."));
        Self::with_parts(
            default_worker_path(is_windows),
            is_windows,
            Box::new(ProcessTransport),
            log_directory,
        )
    }

    /// 可注入构造：测试传入假 transport / 临时日志目录 / 模拟 Windows 路由。
    pub fn with_parts(
        worker_path: impl Into<String>,
        is_windows: bool,
        transport: Box<dyn WorkerTransport>,
        log_directory: PathBuf,
    ) -> Self {
        Self {
            inner: Mutex::new(ClientInner {
                transport,
                process: None,
                mode: None,
                wsl_repo_path: None,
                pending_stage_timings: Vec::new(),
            }),
            worker_path: worker_path.into(),
            is_windows,
            log: DiagLog::new(log_directory),
        }
    }

    /// `call`（desktop_client.py:145-200）：带锁串行请求 + 日志。
    pub fn call(&self, action: &str, fields: Value) -> Result<Value, ClientError> {
        let started = Instant::now();
        let mut inner = self
            .inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let result = self.call_locked(&mut inner, action, fields);
        let outcome = match &result {
            Ok(_) => "ok".to_string(),
            Err(error) => error.code.clone(),
        };
        let duration_ms = started.elapsed().as_millis() as u64;
        // 只记录 action / outcome / duration（desktop_client.py:32-50）。
        self.log.log_event(action, &outcome, Some(duration_ms));
        let platform = if cfg!(windows) { "windows" } else { "unix" };
        let mode = match &inner.mode {
            Some(RouteMode::Wsl { .. }) => "wsl",
            _ => "local",
        };
        let stage = match action {
            "describe_repository" => "repo.identify",
            "connect_repository" | "connect_saved_repository" => "repo.connect",
            "load_branches" => "branch.cache.read",
            "list_origin_branches" => "branch.remote.list",
            "compare" => "github.compare",
            "inspect" => "github.pr.inspect",
            "fetch_remote" => "branch.fetch",
            "list_branch_tags" => "tag.list",
            "reachable_tags" => "tag.reachable",
            "tag_branch_associations" => "tag.associations",
            "list_workflow_tag_runs" => "workflow.runs",
            "workflow_run_approvals" | "workflow_run_jobs" => "workflow.run",
            "prepare_online_tag" => "tag.prepare",
            "suggest_tag_name" => "tag.suggest",
            "create_remote_tag" => "tag.create",
            "load_settings" => "settings.load",
            "save_settings" => "settings.save",
            _ => "ipc.action",
        };
        let count = result.as_ref().ok().and_then(|value| {
            value.get("branches").and_then(Value::as_array).map(Vec::len)
                .or_else(|| value.get("origin_branches").and_then(Value::as_array).map(Vec::len))
                .or_else(|| value.get("files").and_then(Value::as_array).map(Vec::len))
        });
        self.log.log_timing(TimingRecord::new(
            platform,
            mode,
            stage,
            None,
            duration_ms,
            &outcome,
            count.map(|value| value as u64),
        ));
        let stage_timings = std::mem::take(&mut inner.pending_stage_timings);
        if !stage_timings.is_empty() {
            let records: Vec<TimingRecord<'_>> = stage_timings
                .iter()
                .map(|timing| {
                    TimingRecord::new(
                        platform,
                        mode,
                        timing.stage.as_str(),
                        timing.cache_hit,
                        timing.duration_ms,
                        timing.outcome.as_str(),
                        timing.count,
                    )
                })
                .collect();
            self.log.log_timings(&records);
        }
        result
    }

    fn call_locked(
        &self,
        inner: &mut ClientInner,
        action: &str,
        fields: Value,
    ) -> Result<Value, ClientError> {
        inner.pending_stage_timings.clear();
        let mut fields_map = match fields {
            Value::Object(map) => map,
            _ => Map::new(),
        };
        let is_path_action = matches!(
            action,
            "describe_repository"
                | "connect_repository"
                | "connect_saved_repository"
                | "remember_local_repository_path"
        );
        if is_path_action {
            // 路径类动作从 path 推断执行环境（desktop_client.py:150-154）。
            let path = fields_map
                .get("path")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            inner.start(
                &self.worker_path,
                self.is_windows,
                Some(path.as_str()),
                &self.log,
            )?;
            if matches!(&inner.mode, Some(RouteMode::Wsl { .. }))
                && action != "remember_local_repository_path"
            {
                let normalized = match inner.wsl_repo_path.clone() {
                    Some(path) => Value::String(path),
                    None => Value::Null,
                };
                fields_map.insert("path".to_string(), normalized);
            }
        } else if !inner.process_running() {
            // worker 是会话状态：不根据已规范化的 Linux 路径重新推断环境
            // （desktop_client.py:156-160）。
            inner.start(&self.worker_path, self.is_windows, None, &self.log)?;
        }
        if !inner.process_running() {
            return Err(ClientError::backend_unavailable(
                "The desktop backend is not running.",
            ));
        }
        // `{"action": action, **fields}`（desktop_client.py:164）。
        let mut request = Map::new();
        request.insert("action".to_string(), Value::String(action.to_string()));
        for (key, value) in fields_map {
            request.insert(key, value);
        }
        let mut encoded = serde_json::to_string(&Value::Object(request)).map_err(|_| {
            ClientError::new("internal_error", "The desktop backend operation failed.")
        })?;
        encoded.push('\n');
        if encoded.chars().count() > MAX_REQUEST_CHARS {
            return Err(ClientError::request_too_large());
        }
        let line = inner.exchange(&encoded, &self.log)?;
        // desktop_client.py:178-191：非法 JSON → 关闭 worker + invalid response；
        // 其余情况保留 worker 并按 envelope 语义返回或透传错误码/文案。
        let mut response: Value = match serde_json::from_str(&line) {
            Ok(value) => value,
            Err(_) => {
                inner.close(&self.log);
                return Err(ClientError::backend_unavailable(
                    "The desktop backend returned an invalid response.",
                ));
            }
        };
        inner.pending_stage_timings = extract_stage_timings(&mut response);
        let object = response.as_object();
        let ok = object
            .and_then(|map| map.get("ok"))
            .and_then(Value::as_bool)
            == Some(true);
        if !ok {
            let error = object
                .and_then(|map| map.get("error"))
                .and_then(Value::as_object);
            let Some(error) = error else {
                return Err(ClientError::backend_unavailable(
                    "The desktop backend operation failed.",
                ));
            };
            let code = error
                .get("code")
                .and_then(Value::as_str)
                .unwrap_or("unknown_error")
                .to_string();
            let message = error
                .get("message")
                .and_then(Value::as_str)
                .unwrap_or("The desktop backend operation failed.")
                .to_string();
            return Err(ClientError::new(code, message));
        }
        Ok(object
            .and_then(|map| map.get("data"))
            .cloned()
            .unwrap_or(Value::Null))
    }

    // ---- 28 动作便捷封装（desktop_client.py:202-310） ----------------------

    pub fn describe_repository(&self, path: &str) -> Result<Value, ClientError> {
        self.call("describe_repository", serde_json::json!({ "path": path }))
    }

    pub fn connect_repository(
        &self,
        path: &str,
        token: Option<&str>,
        expected_repository: Option<&str>,
        auto_saved: bool,
    ) -> Result<Value, ClientError> {
        self.call(
            "connect_repository",
            serde_json::json!({
                "path": path,
                "token": token,
                "expected_repository": expected_repository,
                "auto_saved": auto_saved,
            }),
        )
    }

    pub fn connect_saved_repository(
        &self,
        path: &str,
        expected_repository: Option<&str>,
    ) -> Result<Value, ClientError> {
        self.call(
            "connect_saved_repository",
            serde_json::json!({
                "path": path,
                "expected_repository": expected_repository,
            }),
        )
    }

    pub fn save_repository_credential(&self) -> Result<Value, ClientError> {
        self.call("save_repository_credential", serde_json::json!({}))
    }

    pub fn load_branches(&self, cached: bool) -> Result<Value, ClientError> {
        let result = self.call("load_branches", serde_json::json!({}))?;
        if cached {
            return Ok(result);
        }
        result.get("branches").cloned().ok_or_else(|| {
            ClientError::new("internal_error", "The desktop backend operation failed.")
        })
    }

    pub fn fetch_remote(&self, include_tags: bool) -> Result<Value, ClientError> {
        self.call(
            "fetch_remote",
            serde_json::json!({ "include_tags": include_tags }),
        )
    }

    pub fn list_origin_branches(&self) -> Result<Value, ClientError> {
        self.call("list_origin_branches", serde_json::json!({}))
    }

    pub fn list_branch_tags(&self, sync: bool) -> Result<Value, ClientError> {
        self.call("list_branch_tags", serde_json::json!({ "sync": sync }))
    }

    pub fn reachable_tags(&self, sha: &str, query: &str) -> Result<Value, ClientError> {
        self.call(
            "reachable_tags",
            serde_json::json!({ "sha": sha, "query": query }),
        )
    }

    /// `tag_branch_associations`：snapshot 与 run_id/attempt 互斥
    /// （desktop_client.py:231-236）。
    pub fn tag_branch_associations(
        &self,
        sha: &str,
        snapshot: Option<Value>,
        run_id: Option<Value>,
        attempt: Option<Value>,
    ) -> Result<Value, ClientError> {
        if snapshot.is_some() {
            if run_id.is_some() || attempt.is_some() {
                return Err(ClientError::invalid_request(
                    "Select a Tag snapshot or a loaded Workflow run.",
                ));
            }
            return self.call(
                "tag_branch_associations",
                serde_json::json!({ "snapshot": snapshot, "sha": sha }),
            );
        }
        self.call(
            "tag_branch_associations",
            serde_json::json!({ "run_id": run_id, "attempt": attempt, "sha": sha }),
        )
    }

    pub fn list_workflow_tag_runs(
        &self,
        reset: bool,
        workflow_name: Option<&str>,
        revalidate_tags: bool,
    ) -> Result<Value, ClientError> {
        // 仅 revalidate_tags 为真时发送该字段（desktop_client.py:238-241）。
        let mut fields = Map::new();
        fields.insert("reset".to_string(), Value::Bool(reset));
        fields.insert(
            "workflow_name".to_string(),
            match workflow_name {
                Some(name) => Value::String(name.to_string()),
                None => Value::Null,
            },
        );
        if revalidate_tags {
            fields.insert("revalidate_tags".to_string(), Value::Bool(true));
        }
        self.call("list_workflow_tag_runs", Value::Object(fields))
    }

    pub fn workflow_run_approvals(&self, run_id: Value) -> Result<Value, ClientError> {
        self.call(
            "workflow_run_approvals",
            serde_json::json!({ "run_id": run_id }),
        )
    }

    pub fn workflow_run_jobs(&self, run_id: Value) -> Result<Value, ClientError> {
        self.call("workflow_run_jobs", serde_json::json!({ "run_id": run_id }))
    }

    pub fn prepare_online_tag(&self, branch: &str) -> Result<Value, ClientError> {
        self.call("prepare_online_tag", serde_json::json!({ "branch": branch }))
    }

    pub fn suggest_tag_name(&self, branch: &str) -> Result<Value, ClientError> {
        self.call("suggest_tag_name", serde_json::json!({ "branch": branch }))
    }

    pub fn create_remote_tag(
        &self,
        branch: &str,
        tag_name: &str,
        expected_sha: Option<&str>,
        confirmed: bool,
    ) -> Result<Value, ClientError> {
        self.call(
            "create_remote_tag",
            serde_json::json!({
                "branch": branch,
                "tag_name": tag_name,
                "expected_sha": expected_sha,
                "confirmed": confirmed,
            }),
        )
    }

    pub fn activity(&self) -> Result<Value, ClientError> {
        self.call("activity", serde_json::json!({}))
    }

    pub fn compare(&self, base: &str, source: &str) -> Result<Value, ClientError> {
        self.call(
            "compare",
            serde_json::json!({ "base": base, "source": source }),
        )
    }

    pub fn source_commit_detail(&self, sha: &str) -> Result<Value, ClientError> {
        self.call("source_commit_detail", serde_json::json!({ "sha": sha }))
    }

    pub fn search_reviewers(&self, query: &str) -> Result<Value, ClientError> {
        self.call("search_reviewers", serde_json::json!({ "query": query }))
    }

    /// `load_settings`：Windows + WSL 模式下把 draft 的 Linux 仓库路径还原为
    /// `\\wsl.localhost\<distro>\...`，保持 GUI 可见路径（desktop_client.py:271-278）。
    pub fn load_settings(&self) -> Result<Value, ClientError> {
        let mut result = self.call("load_settings", serde_json::json!({}))?;
        if !self.is_windows {
            return Ok(result);
        }
        let mode = {
            let inner = self
                .inner
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            inner.mode.clone()
        };
        let Some(RouteMode::Wsl { distro }) = mode else {
            return Ok(result);
        };
        let draft_path = result
            .get("draft")
            .and_then(|draft| draft.get("local_repository_path"))
            .and_then(Value::as_str)
            .map(str::to_string);
        if let Some(path) = draft_path {
            if path.starts_with('/') {
                let converted = windows_wsl_visible_path(&distro, &path);
                if let Some(draft) = result
                    .get_mut("draft")
                    .and_then(|draft| draft.as_object_mut())
                {
                    draft.insert(
                        "local_repository_path".to_string(),
                        Value::String(converted),
                    );
                }
            }
        }
        Ok(result)
    }

    pub fn save_settings(&self, draft: Value) -> Result<Value, ClientError> {
        // 保留 GUI 可见的 workspace 路径（desktop_client.py:280-282）。
        self.call("save_settings", serde_json::json!({ "draft": draft }))
    }

    pub fn remember_local_repository_path(&self, path: &str) -> Result<Value, ClientError> {
        self.call(
            "remember_local_repository_path",
            serde_json::json!({ "path": path }),
        )
    }

    pub fn remember_branch_selection(&self, base: &str, source: &str) -> Result<Value, ClientError> {
        self.call(
            "remember_branch_selection",
            serde_json::json!({ "base": base, "source": source }),
        )
    }

    pub fn inspect(&self, base: &str, source: &str) -> Result<Value, ClientError> {
        self.call(
            "inspect",
            serde_json::json!({ "base": base, "source": source }),
        )
    }

    pub fn create(
        &self,
        base: &str,
        source: &str,
        title: &str,
        body: &str,
        reviewers: Value,
        confirmed: bool,
    ) -> Result<Value, ClientError> {
        self.call(
            "create",
            serde_json::json!({
                "base": base,
                "source": source,
                "title": title,
                "body": body,
                "reviewers": reviewers,
                "confirmed": confirmed,
            }),
        )
    }

    /// `release_repository`：仅在 worker 存活时发送，错误忽略（desktop_client.py:297-302）。
    pub fn release_repository(&self) {
        let alive = {
            let mut inner = self
                .inner
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            inner.process_running()
        };
        if alive {
            let _ = self.call("release_repository", serde_json::json!({}));
        }
    }

    /// `sign_out`：仅在 worker 存活时发送，错误忽略（desktop_client.py:304-309）。
    pub fn sign_out(&self) {
        let alive = {
            let mut inner = self
                .inner
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            inner.process_running()
        };
        if alive {
            let _ = self.call("sign_out", serde_json::json!({}));
        }
    }

    /// `close`（desktop_client.py:311-330）。
    pub fn close(&self) {
        let mut inner = self
            .inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        inner.close(&self.log);
    }
}

/// 当前可执行文件同目录的 worker 二进制路径（Rust 重写为原生二进制，无 `python3 -u`）。
pub fn default_worker_path(is_windows: bool) -> String {
    let name = if is_windows {
        "prtools-worker.exe"
    } else {
        "prtools-worker"
    };
    match std::env::current_exe() {
        Ok(path) => match path.parent() {
            Some(directory) => directory.join(name).to_string_lossy().into_owned(),
            None => name.to_string(),
        },
        Err(_) => name.to_string(),
    }
}

/// 把 WSL 内 Linux 路径还原为 GUI 可见的 Windows 路径
/// （desktop_client.py:275-277）。
pub fn windows_wsl_visible_path(distro: &str, linux_path: &str) -> String {
    format!(
        "\\\\wsl.localhost\\{}{}",
        distro,
        linux_path.replace('/', "\\")
    )
}
