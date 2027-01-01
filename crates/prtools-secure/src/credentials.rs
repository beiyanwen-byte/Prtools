//! 每仓库凭据的操作系统原生安全存储。
//!
//! 对应 `prtools/app/repository_credentials.py`（Linux/macOS）与
//! `prtools/app/windows_repository_credentials.py`（Windows）。
//!
//! 存储 schema（与 Python 完全一致，保证双轨迁移互通）：
//! - Windows: CredReadW/CredWriteW/CredDeleteW，
//!   TargetName=`GitHubPRDesk:github.com/<casefold owner/repo>`，
//!   blob=UTF-16-LE，Persist=LOCAL_MACHINE，UserName=`GitHub token`
//!   （windows_repository_credentials.py:27-90）
//! - Linux/WSL: `secret-tool` 子进程，属性 `application=GitHubPRDesk repository=<casefold owner/repo>`，
//!   label=`GitHub PR Desk`，Token 经 stdin（不进 argv）（repository_credentials.py:28-50）
//! - macOS: Security.framework generic password，service=`GitHubPRDesk:github.com`，
//!   account=`<casefold owner/repo>`（repository_credentials.py:53-118）
//!
//! 可用性语义（AUTH-02）：secret-tool 缺失 → credential_store_unavailable；
//! lookup exit 1 且 stdout/stderr 全空 = 未找到 ≠ 错误；其余非零 = 存储不可用；
//! 超时（默认 20s）→ 存储不可用。绝不降级明文，绝不把 Token/stderr 放进错误或 argv。

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use prtools_common::stage_timing::StageTimer;
use prtools_proto::ErrorCode;

/// 固定的、可安全展示的凭据存储错误（不携带 stash/Token/stderr 原文）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CredentialStorageError {
    message: String,
}

impl CredentialStorageError {
    pub fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
        }
    }

    /// 安全展示文案（测试与 UI 用）。
    pub fn message(&self) -> &str {
        &self.message
    }

    /// IPC 固定错误码（凭据存储操作均为 `credential_store_unavailable`）。
    pub fn code(&self) -> ErrorCode {
        ErrorCode::CredentialStoreUnavailable
    }
}

impl std::fmt::Display for CredentialStorageError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for CredentialStorageError {}

const INVALID_REPOSITORY: &str = "Invalid repository identity.";
const INVALID_TOKEN: &str = "The credential is invalid.";
const INVALID_SAVED_TOKEN: &str = "The saved credential is invalid.";
const LINUX_MISSING: &str =
    "Linux Secret Service is unavailable. Install libsecret-tools and unlock a keyring.";
const LINUX_UNAVAILABLE: &str =
    "Linux Secret Service is unavailable or locked; unlock the keyring and try again.";

/// 存储后端 trait：可注入测试用 in-memory / 假脚本实现。
pub trait CredentialStore: Send + Sync {
    /// 读取 `owner/repo` 的凭据。`Ok(None)` = 未找到（不是错误）。
    fn read(&self, repository: &str) -> Result<Option<String>, CredentialStorageError>;
    /// 保存 `owner/repo` 的凭据。
    fn save(&self, repository: &str, token: &str) -> Result<(), CredentialStorageError>;
    /// 删除 `owner/repo` 的凭据。`Ok(())` 即使不存在（幂等）。
    fn delete(&self, repository: &str) -> Result<(), CredentialStorageError>;
}

/// 校验 `owner/repo` 并返回规范存储目标名
/// `GitHubPRDesk:github.com/<casefold owner/repo>`（windows_repository_credentials.py:27-31）。
pub fn validate_repository_target(repository: &str) -> Result<String, CredentialStorageError> {
    if !valid_repository(repository) {
        return Err(CredentialStorageError::new(INVALID_REPOSITORY));
    }
    Ok(format!(
        "GitHubPRDesk:github.com/{}",
        repository.to_ascii_lowercase()
    ))
}

/// 校验 Token 为 `[!-~]{1,8192}`（ASCII 可见字符，1..=8192 字节）。
pub fn validate_token(token: &str) -> Result<(), CredentialStorageError> {
    if valid_token(token) {
        Ok(())
    } else {
        Err(CredentialStorageError::new(INVALID_TOKEN))
    }
}

fn valid_repository(repository: &str) -> bool {
    // Python: r"[A-Za-z0-9_-]{1,39}/[A-Za-z0-9_.-]{1,100}"（fullmatch）
    let mut parts = repository.split('/');
    let owner = match parts.next() {
        Some(value) => value,
        None => return false,
    };
    let name = match parts.next() {
        Some(value) => value,
        None => return false,
    };
    if parts.next().is_some() {
        return false;
    }
    if owner.is_empty()
        || owner.len() > 39
        || !owner
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
    {
        return false;
    }
    if name.is_empty() || name.len() > 100 {
        return false;
    }
    name.bytes()
        .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'.' || b == b'-')
}

fn valid_token(token: &str) -> bool {
    // Python: re.fullmatch(r"[!-~]{1,8192}", token)
    !token.is_empty()
        && token.len() <= 8192
        && token.bytes().all(|b| (0x21..=0x7e).contains(&b))
}

/// 读取凭据：先校验仓库身份，保证非法输入零存储访问
/// （test_invalid_repo_and_token_never_reach_a_store）。
pub fn credential_read<S: CredentialStore + ?Sized>(
    store: &S,
    repository: &str,
) -> Result<Option<String>, CredentialStorageError> {
    let timer = StageTimer::start("cred.store.read");
    let result = (|| {
        validate_repository_target(repository)?;
        store.read(repository)
    })();
    timer.finish_result(
        &result,
        |_| "failed",
        result.as_ref().ok().map(|value| value.is_some() as u64),
        None,
    );
    result
}

/// 保存凭据：先校验仓库身份与 Token，保证非法输入零存储访问。
pub fn credential_save<S: CredentialStore + ?Sized>(
    store: &S,
    repository: &str,
    token: &str,
) -> Result<(), CredentialStorageError> {
    let timer = StageTimer::start("cred.store.write");
    let result = (|| {
        validate_repository_target(repository)?;
        validate_token(token)?;
        store.save(repository, token)
    })();
    timer.finish_result(&result, |_| "failed", None, None);
    result
}

/// 删除凭据：先校验仓库身份。
pub fn credential_delete<S: CredentialStore + ?Sized>(
    store: &S,
    repository: &str,
) -> Result<(), CredentialStorageError> {
    let timer = StageTimer::start("cred.store.delete");
    let result = (|| {
        validate_repository_target(repository)?;
        store.delete(repository)
    })();
    timer.finish_result(&result, |_| "failed", None, None);
    result
}

/// 测试/降级用内存后端（不落盘；仅显式注入时使用，绝不替代平台存储）。
#[derive(Debug, Default)]
pub struct MemoryStore {
    entries: std::sync::Mutex<std::collections::HashMap<String, String>>,
}

impl MemoryStore {
    pub fn new() -> Self {
        Self::default()
    }
}

impl CredentialStore for MemoryStore {
    fn read(&self, repository: &str) -> Result<Option<String>, CredentialStorageError> {
        let target = validate_repository_target(repository)?;
        Ok(self
            .entries
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .get(&target)
            .cloned())
    }

    fn save(&self, repository: &str, token: &str) -> Result<(), CredentialStorageError> {
        let target = validate_repository_target(repository)?;
        validate_token(token)?;
        self.entries
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .insert(target, token.to_string());
        Ok(())
    }

    fn delete(&self, repository: &str) -> Result<(), CredentialStorageError> {
        let target = validate_repository_target(repository)?;
        self.entries
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .remove(&target);
        Ok(())
    }
}

// ---------------------------------------------------------------------------
// Linux / WSL: secret-tool 子进程（repository_credentials.py:28-50）
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
struct ProcessOutput {
    code: Option<i32>,
    stdout: Vec<u8>,
    stderr: Vec<u8>,
}

#[cfg(unix)]
extern "C" {
    fn kill(pid: i32, signal: i32) -> i32;
}

/// 终止子进程（Unix 同时终止其独立进程组，避免测试脚本的子进程继续持有管道）。
fn terminate_child(child: &mut std::process::Child) {
    #[cfg(unix)]
    {
        // SIGKILL = 9；process_group(0) 使 -pid 指向该子进程组。
        unsafe {
            kill(-(child.id() as i32), 9);
        }
    }
    let _ = child.kill();
    let _ = child.wait();
}

/// 带超时的子进程执行：stdin 只承载 Token（不进 argv/env），stdout/stderr 并发读取。
fn run_with_timeout(
    executable: &Path,
    args: &[&str],
    stdin_data: Option<&[u8]>,
    timeout: Duration,
) -> Result<ProcessOutput, ()> {
    use std::io::{Read, Write};

    let mut command = Command::new(executable);
    command
        .args(args)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        command.process_group(0);
    }
    if stdin_data.is_some() {
        command.stdin(Stdio::piped());
    } else {
        command.stdin(Stdio::null());
    }
    // 并发测试中其它线程 fork 可能短暂继承脚本的可写 fd，导致 exec 返回
    // ETXTBSY（os error 26）；生产中极罕见，短暂重试即可安全消除该竞态。
    let mut spawn_attempt = 0;
    let mut child = loop {
        match command.spawn() {
            Ok(child) => break child,
            Err(error)
                if error.raw_os_error() == Some(26) && spawn_attempt < 50 =>
            {
                spawn_attempt += 1;
                std::thread::sleep(Duration::from_millis(2));
            }
            Err(_) => return Err(()),
        }
    };

    if let Some(data) = stdin_data {
        if let Some(mut stdin) = child.stdin.take() {
            if stdin.write_all(data).is_err() {
                terminate_child(&mut child);
                return Err(());
            }
            // 显式关闭 stdin，让子进程读到 EOF。
            drop(stdin);
        } else {
            terminate_child(&mut child);
            return Err(());
        }
    }

    let stdout_pipe = child.stdout.take().ok_or_else(|| terminate_child(&mut child))?;
    let stderr_pipe = child.stderr.take().ok_or_else(|| terminate_child(&mut child))?;
    let stdout_thread = std::thread::spawn(move || {
        let mut pipe = stdout_pipe;
        let mut buffer = Vec::new();
        let _ = pipe.read_to_end(&mut buffer);
        buffer
    });
    let stderr_thread = std::thread::spawn(move || {
        let mut pipe = stderr_pipe;
        let mut buffer = Vec::new();
        let _ = pipe.read_to_end(&mut buffer);
        buffer
    });

    let deadline = Instant::now() + timeout;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) => {
                if Instant::now() >= deadline {
                    terminate_child(&mut child);
                    let _ = stdout_thread.join();
                    let _ = stderr_thread.join();
                    return Err(());
                }
                std::thread::sleep(Duration::from_millis(5));
            }
            Err(_) => {
                terminate_child(&mut child);
                let _ = stdout_thread.join();
                let _ = stderr_thread.join();
                return Err(());
            }
        }
    };
    let stdout = stdout_thread.join().unwrap_or_default();
    let stderr = stderr_thread.join().unwrap_or_default();
    Ok(ProcessOutput {
        code: status.code(),
        stdout,
        stderr,
    })
}

fn is_executable_file(path: &Path) -> bool {
    let metadata = match std::fs::metadata(path) {
        Ok(metadata) => metadata,
        Err(_) => return false,
    };
    if !metadata.is_file() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        metadata.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    {
        true
    }
}

/// 在 PATH 中查找可执行文件（等价 Python `shutil.which` 的本项目用例）。
fn find_on_path(name: &str) -> Option<PathBuf> {
    if name.is_empty() {
        return None;
    }
    let candidate = Path::new(name);
    if candidate.components().count() > 1 || candidate.is_absolute() {
        return is_executable_file(candidate).then(|| candidate.to_path_buf());
    }
    let path_value = std::env::var_os("PATH")?;
    for directory in std::env::split_paths(&path_value) {
        let full = directory.join(name);
        if is_executable_file(&full) {
            return Some(full);
        }
    }
    None
}

/// Linux/WSL：`secret-tool` 子进程后端。
#[derive(Debug, Clone)]
pub struct SecretToolStore {
    executable: PathBuf,
    timeout: Duration,
}

impl SecretToolStore {
    /// 使用指定的 `secret-tool` 可执行路径（测试注入假脚本）。
    pub fn with_executable(executable: impl AsRef<Path>) -> Self {
        Self {
            executable: executable.as_ref().to_path_buf(),
            timeout: Duration::from_secs(20),
        }
    }

    pub fn with_timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
        self
    }

    /// 按名字在 PATH 中检测可执行文件；缺失 → 安装提示。
    pub fn detect_named(name: &str) -> Result<Self, CredentialStorageError> {
        match find_on_path(name) {
            Some(path) => Ok(Self::with_executable(path)),
            None => Err(CredentialStorageError::new(LINUX_MISSING)),
        }
    }

    fn unavailable() -> CredentialStorageError {
        CredentialStorageError::new(LINUX_UNAVAILABLE)
    }

    fn run_read(&self, canonical: &str) -> Result<Option<String>, CredentialStorageError> {
        let result = run_with_timeout(
            &self.executable,
            &[
                "lookup",
                "application",
                "GitHubPRDesk",
                "repository",
                canonical,
            ],
            None,
            self.timeout,
        )
        .map_err(|_| Self::unavailable())?;
        if result.code == Some(1) && result.stdout.is_empty() && result.stderr.is_empty() {
            return Ok(None);
        }
        if result.code != Some(0) {
            return Err(Self::unavailable());
        }
        let decoded = String::from_utf8_lossy(&result.stdout);
        let value = decoded.trim_end_matches(['\r', '\n']);
        if !valid_token(value) {
            return Err(CredentialStorageError::new(INVALID_SAVED_TOKEN));
        }
        Ok(Some(value.to_string()))
    }

    fn run_save(&self, canonical: &str, token: &str) -> Result<(), CredentialStorageError> {
        let result = run_with_timeout(
            &self.executable,
            &[
                "store",
                "--label=GitHub PR Desk",
                "application",
                "GitHubPRDesk",
                "repository",
                canonical,
            ],
            Some(token.as_bytes()),
            self.timeout,
        )
        .map_err(|_| Self::unavailable())?;
        if result.code == Some(0) {
            Ok(())
        } else {
            Err(Self::unavailable())
        }
    }

    fn run_delete(&self, canonical: &str) -> Result<(), CredentialStorageError> {
        let result = run_with_timeout(
            &self.executable,
            &[
                "clear",
                "application",
                "GitHubPRDesk",
                "repository",
                canonical,
            ],
            None,
            self.timeout,
        )
        .map_err(|_| Self::unavailable())?;
        match result.code {
            Some(0) => Ok(()),
            // clear 无匹配（exit 1、无输出）→ 幂等成功（Rust 扩展决策）。
            Some(1) if result.stdout.is_empty() && result.stderr.is_empty() => Ok(()),
            _ => Err(Self::unavailable()),
        }
    }
}

impl CredentialStore for SecretToolStore {
    fn read(&self, repository: &str) -> Result<Option<String>, CredentialStorageError> {
        let target = validate_repository_target(repository)?;
        let canonical = target
            .strip_prefix("GitHubPRDesk:github.com/")
            .unwrap_or(repository);
        self.run_read(canonical)
    }

    fn save(&self, repository: &str, token: &str) -> Result<(), CredentialStorageError> {
        let target = validate_repository_target(repository)?;
        validate_token(token)?;
        let canonical = target
            .strip_prefix("GitHubPRDesk:github.com/")
            .unwrap_or(repository);
        self.run_save(canonical, token)
    }

    fn delete(&self, repository: &str) -> Result<(), CredentialStorageError> {
        let target = validate_repository_target(repository)?;
        let canonical = target
            .strip_prefix("GitHubPRDesk:github.com/")
            .unwrap_or(repository);
        self.run_delete(canonical)
    }
}

// ---------------------------------------------------------------------------
// Windows: Credential Manager（windows_repository_credentials.py:27-90）
// ---------------------------------------------------------------------------

#[cfg(windows)]
mod windows_store {
    use super::*;
    use std::ptr;
    use windows::core::PWSTR;
    use windows::Win32::Foundation::ERROR_NOT_FOUND;
    use windows::Win32::Security::Credentials::{
        CredDeleteW, CredFree, CredReadW, CredWriteW, CREDENTIALW, CRED_PERSIST_LOCAL_MACHINE,
        CRED_TYPE_GENERIC,
    };

    #[derive(Debug, Default)]
    pub struct WindowsCredentialStore;

    fn wide(value: &str) -> Vec<u16> {
        value.encode_utf16().chain(std::iter::once(0)).collect()
    }

    impl CredentialStore for WindowsCredentialStore {
        fn read(&self, repository: &str) -> Result<Option<String>, CredentialStorageError> {
            let target = validate_repository_target(repository)?;
            let target_w = wide(&target);
            let mut entry: *mut CREDENTIALW = ptr::null_mut();
            let ok = unsafe {
                CredReadW(
                    windows::core::PCWSTR(target_w.as_ptr()),
                    CRED_TYPE_GENERIC,
                    0,
                    &mut entry,
                )
            };
            if let Err(error) = ok {
                if error.code() == ERROR_NOT_FOUND.to_hresult() {
                    return Ok(None);
                }
                return Err(CredentialStorageError::new(
                    "Windows Credential Manager could not read this credential.",
                ));
            }
            if entry.is_null() {
                return Err(CredentialStorageError::new(
                    "The saved credential is invalid.",
                ));
            }
            let result = unsafe {
                let credential = &*entry;
                let size = credential.CredentialBlobSize as usize;
                let blob = if size > 0 && !credential.CredentialBlob.is_null() {
                    std::slice::from_raw_parts(credential.CredentialBlob, size).to_vec()
                } else {
                    Vec::new()
                };
                CredFree(entry as *const core::ffi::c_void);
                blob
            };
            if result.is_empty() || result.len() > 16384 || result.len() % 2 != 0 {
                return Err(CredentialStorageError::new(
                    "The saved credential is invalid.",
                ));
            }
            let units: Vec<u16> = result
                .chunks_exact(2)
                .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
                .collect();
            let token = String::from_utf16(&units)
                .map_err(|_| CredentialStorageError::new("The saved credential is invalid."))?;
            if !valid_token(&token) {
                return Err(CredentialStorageError::new(
                    "The saved credential is invalid.",
                ));
            }
            Ok(Some(token))
        }

        fn save(&self, repository: &str, token: &str) -> Result<(), CredentialStorageError> {
            let target = validate_repository_target(repository)?;
            validate_token(token)?;
            let mut blob: Vec<u8> = Vec::new();
            for unit in token.encode_utf16() {
                blob.extend_from_slice(&unit.to_le_bytes());
            }
            if blob.len() > 2560 {
                return Err(CredentialStorageError::new(
                    "The credential is too large for Windows Credential Manager.",
                ));
            }
            let mut target_w = wide(&target);
            let mut user_w = wide("GitHub token");
            let mut credential: CREDENTIALW = unsafe { std::mem::zeroed() };
            credential.Type = CRED_TYPE_GENERIC;
            credential.TargetName = PWSTR(target_w.as_mut_ptr());
            credential.CredentialBlobSize = blob.len() as u32;
            credential.CredentialBlob = blob.as_mut_ptr();
            credential.Persist = CRED_PERSIST_LOCAL_MACHINE;
            credential.UserName = PWSTR(user_w.as_mut_ptr());
            let ok = unsafe { CredWriteW(&credential, 0) };
            for byte in blob.iter_mut() {
                unsafe { ptr::write_volatile(byte, 0) };
            }
            if ok.is_ok() {
                Ok(())
            } else {
                Err(CredentialStorageError::new(
                    "Windows Credential Manager could not save this credential.",
                ))
            }
        }

        fn delete(&self, repository: &str) -> Result<(), CredentialStorageError> {
            let target = validate_repository_target(repository)?;
            let target_w = wide(&target);
            let ok = unsafe {
                CredDeleteW(
                    windows::core::PCWSTR(target_w.as_ptr()),
                    CRED_TYPE_GENERIC,
                    0,
                )
            };
            if ok.is_ok() || ok.is_err_and(|error| error.code() == ERROR_NOT_FOUND.to_hresult()) {
                Ok(())
            } else {
                Err(CredentialStorageError::new(
                    "Windows Credential Manager could not delete this credential.",
                ))
            }
        }
    }
}

// ---------------------------------------------------------------------------
// macOS: Security.framework generic password（repository_credentials.py:53-118）
// ---------------------------------------------------------------------------

#[cfg(target_os = "macos")]
mod macos_store {
    use super::*;
    use std::ffi::c_void;

    const SERVICE: &[u8] = b"GitHubPRDesk:github.com";
    const ERR_SEC_ITEM_NOT_FOUND: i32 = -25300;
    type SecKeychainItemRef = *mut c_void;

    #[link(name = "Security", kind = "framework")]
    extern "C" {
        fn SecKeychainFindGenericPassword(
            keychain: *mut c_void,
            service_len: u32,
            service: *const u8,
            account_len: u32,
            account: *const u8,
            password_len: *mut u32,
            password_data: *mut *mut c_void,
            item_ref: *mut SecKeychainItemRef,
        ) -> i32;
        fn SecKeychainAddGenericPassword(
            keychain: *mut c_void,
            service_len: u32,
            service: *const u8,
            account_len: u32,
            account: *const u8,
            password_len: u32,
            password_data: *const c_void,
            item_ref: *mut SecKeychainItemRef,
        ) -> i32;
        fn SecKeychainItemModifyAttributesAndData(
            item_ref: SecKeychainItemRef,
            attributes: *mut c_void,
            length: u32,
            data: *const c_void,
        ) -> i32;
        fn SecKeychainItemFreeContent(attributes: *mut c_void, data: *mut c_void) -> i32;
        fn SecKeychainItemDelete(item_ref: SecKeychainItemRef) -> i32;
    }

    #[link(name = "CoreFoundation", kind = "framework")]
    extern "C" {
        fn CFRelease(value: *const c_void);
    }

    #[derive(Debug, Default)]
    pub struct MacKeychainStore;

    fn find_item(
        account: &[u8],
    ) -> Result<
        (
            i32,
            Vec<u8>,
            SecKeychainItemRef,
            *mut c_void,
        ),
        CredentialStorageError,
    > {
        let mut length: u32 = 0;
        let mut content: *mut c_void = std::ptr::null_mut();
        let mut item: SecKeychainItemRef = std::ptr::null_mut();
        let status = unsafe {
            SecKeychainFindGenericPassword(
                std::ptr::null_mut(),
                SERVICE.len() as u32,
                SERVICE.as_ptr(),
                account.len() as u32,
                account.as_ptr(),
                &mut length,
                &mut content,
                &mut item,
            )
        };
        let data = if status == 0 && !content.is_null() && length > 0 {
            unsafe { std::slice::from_raw_parts(content as *const u8, length as usize) }.to_vec()
        } else {
            Vec::new()
        };
        Ok((status, data, item, content))
    }

    fn release(item: SecKeychainItemRef, content: *mut c_void) {
        if !content.is_null() {
            unsafe {
                SecKeychainItemFreeContent(std::ptr::null_mut(), content);
            }
        }
        if !item.is_null() {
            unsafe { CFRelease(item as *const c_void) };
        }
    }

    impl CredentialStore for MacKeychainStore {
        fn read(&self, repository: &str) -> Result<Option<String>, CredentialStorageError> {
            let target = validate_repository_target(repository)?;
            let account = target
                .strip_prefix("GitHubPRDesk:github.com/")
                .unwrap_or("")
                .as_bytes();
            let (status, data, item, content) = find_item(account)?;
            release(item, content);
            if status == ERR_SEC_ITEM_NOT_FOUND {
                return Ok(None);
            }
            if status != 0 {
                return Err(CredentialStorageError::new(
                    "macOS Keychain is unavailable or locked.",
                ));
            }
            if data.is_empty() || data.len() > 8192 {
                return Err(CredentialStorageError::new(
                    "The saved credential is invalid.",
                ));
            }
            let saved = std::str::from_utf8(&data)
                .map_err(|_| CredentialStorageError::new("The saved credential is invalid."))?;
            if !valid_token(saved) {
                return Err(CredentialStorageError::new(
                    "The saved credential is invalid.",
                ));
            }
            Ok(Some(saved.to_string()))
        }

        fn save(&self, repository: &str, token: &str) -> Result<(), CredentialStorageError> {
            let target = validate_repository_target(repository)?;
            validate_token(token)?;
            let account = target
                .strip_prefix("GitHubPRDesk:github.com/")
                .unwrap_or("")
                .as_bytes();
            let (status, data, item, content) = find_item(account)?;
            let result = if status == ERR_SEC_ITEM_NOT_FOUND {
                let mut added: SecKeychainItemRef = std::ptr::null_mut();
                let code = unsafe {
                    SecKeychainAddGenericPassword(
                        std::ptr::null_mut(),
                        SERVICE.len() as u32,
                        SERVICE.as_ptr(),
                        account.len() as u32,
                        account.as_ptr(),
                        token.len() as u32,
                        token.as_ptr() as *const c_void,
                        &mut added,
                    )
                };
                if !added.is_null() {
                    unsafe { CFRelease(added as *const c_void) };
                }
                code
            } else if status == 0 {
                unsafe {
                    SecKeychainItemModifyAttributesAndData(
                        item,
                        std::ptr::null_mut(),
                        token.len() as u32,
                        token.as_ptr() as *const c_void,
                    )
                }
            } else {
                release(item, content);
                return Err(CredentialStorageError::new(
                    "macOS Keychain is unavailable or locked.",
                ));
            };
            release(item, content);
            if result != 0 {
                return Err(CredentialStorageError::new(
                    "macOS Keychain could not save this credential.",
                ));
            }
            Ok(())
        }

        fn delete(&self, repository: &str) -> Result<(), CredentialStorageError> {
            let target = validate_repository_target(repository)?;
            let account = target
                .strip_prefix("GitHubPRDesk:github.com/")
                .unwrap_or("")
                .as_bytes();
            let (status, _data, item, content) = find_item(account)?;
            let result = if status == 0 {
                unsafe { SecKeychainItemDelete(item) }
            } else if status == ERR_SEC_ITEM_NOT_FOUND {
                0
            } else {
                release(item, content);
                return Err(CredentialStorageError::new(
                    "macOS Keychain is unavailable or locked.",
                ));
            };
            release(item, content);
            if result == 0 {
                Ok(())
            } else {
                Err(CredentialStorageError::new(
                    "macOS Keychain could not delete this credential.",
                ))
            }
        }
    }
}

/// 平台原生存储的分派（结构性保证绝不跨 OS 读取其它平台存储）。
///
/// - Linux/WSL：只走 `secret-tool`（缺失时返回含 `libsecret-tools` 的固定错误）；
/// - Windows：只走 Credential Manager；
/// - macOS：只走 Security.framework Keychain。
#[cfg(not(any(windows, target_os = "macos")))]
pub fn default_store() -> Result<Box<dyn CredentialStore>, CredentialStorageError> {
    Ok(Box::new(SecretToolStore::detect_named("secret-tool")?))
}

#[cfg(windows)]
pub fn default_store() -> Result<Box<dyn CredentialStore>, CredentialStorageError> {
    Ok(Box::new(windows_store::WindowsCredentialStore))
}

#[cfg(target_os = "macos")]
pub fn default_store() -> Result<Box<dyn CredentialStore>, CredentialStorageError> {
    Ok(Box::new(macos_store::MacKeychainStore))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_repository_identity() {
        assert!(valid_repository("owner/repo"));
        assert!(valid_repository("Owner_Name-1/re.po-name_2"));
        assert!(!valid_repository("owner/../bad"));
        assert!(valid_repository("owner/.repo"));
        assert!(!valid_repository("a/b/c"));
        assert!(!valid_repository("/repo"));
        assert!(!valid_repository("owner/"));
        assert!(!valid_repository(&format!("{}/repo", "a".repeat(40))));
        assert!(!valid_repository(&format!("owner/{}", "a".repeat(101))));
        assert!(!valid_repository("owner/repo\n"));
        assert!(!valid_repository("ownér/repo"));
        assert_eq!(
            validate_repository_target("Owner/Repo").unwrap(),
            "GitHubPRDesk:github.com/owner/repo"
        );
    }

    #[test]
    fn validates_tokens() {
        assert!(validate_token("abc").is_ok());
        assert!(validate_token(&"!".repeat(8192)).is_ok());
        assert!(validate_token(&"!".repeat(8193)).is_err());
        assert!(validate_token("").is_err());
        assert!(validate_token("with space").is_err());
        assert!(validate_token("line\nbreak").is_err());
        assert!(validate_token("non-ascii-é").is_err());
        assert!(validate_token("\u{7f}").is_err());
    }

    #[test]
    fn memory_store_roundtrip_and_validation() {
        let store = MemoryStore::new();
        assert_eq!(credential_read(&store, "Owner/Repo").unwrap(), None);
        credential_save(&store, "Owner/Repo", "synthetic-token").unwrap();
        assert_eq!(
            credential_read(&store, "owner/repo").unwrap(),
            Some("synthetic-token".to_string())
        );
        assert_eq!(credential_read(&store, "owner/other").unwrap(), None);
        credential_delete(&store, "OWNER/REPO").unwrap();
        assert_eq!(credential_read(&store, "owner/repo").unwrap(), None);
        credential_delete(&store, "owner/repo").unwrap();
        assert!(credential_read(&store, "bad").is_err());
    }

    #[test]
    fn error_displays_only_safe_message() {
        let error = CredentialStorageError::new(INVALID_TOKEN);
        assert_eq!(error.message(), "The credential is invalid.");
        assert_eq!(format!("{error}"), "The credential is invalid.");
        assert_eq!(error.code(), ErrorCode::CredentialStoreUnavailable);
    }
}
