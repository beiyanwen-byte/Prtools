//! 同用户、同平台的桌面单实例守卫，逐条对齐 `prtools/app/single_instance.py`（208 行）。
//!
//! 语义（single_instance.py:1-11）：
//! - 每用户 OS 文件锁决定运行实例：POSIX `flock(LOCK_EX|LOCK_NB)`（:137-151），
//!   Windows `msvcrt.locking` 锁字节 0（Rust 版以 OS 文件锁等价替代，见下）；
//! - 持锁实例监听本地激活端点；第二次启动请求已有实例前置（`activate\n` 固定
//!   指令），随后自身退出，不创建第二窗口；
//! - 锁由操作系统持有，进程退出或崩溃时自动释放：无 stale-lock 清理、无 PID
//!   复用猜测（AC-N36/AC-N37）；
//! - 锁文件不含敏感数据（仅当前 PID 一行，:199-204）；激活端点仅承载固定指令
//!   `activate\n`（:23）。
//!
//! 平台差异（design §3.7）：
//! - Unix：AF_UNIX socket 文件 `instance.activate`（与 Python 完全一致）。
//! - Windows：Python 使用 AF_UNIX；Rust std 无跨平台 AF_UNIX，按 design §3.7 改为
//!   绑定 `127.0.0.1:0` 的随机端口并把端口号写入 `instance.activate`（仅承载固定
//!   `activate\n`，指令无敏感性）。该分支未在 Linux 上编译验证（ENV-05 人工项）。
//!   双轨期跨实现互斥由共享的 `instance.lock` 锁名保证；激活端点为 best-effort，
//!   无法激活时二启仍不建第二窗口并退出（AC-N36）。
//! - 文件锁：Unix 用 `libc::flock`；Windows 用 Rust std 文件锁
//!   （`File::try_lock`，Rust 1.89+ 稳定，Windows 实现为 LockFileEx）。若需与 Python
//!   msvcrt 的「仅锁字节 0」逐字节一致，需在 Windows 实机验证后调整（见报告偏离）。
//!
//! 锁仅在 `main()` 入口获取（AC-N36）；测试可直接构造 `InstanceLock` 或调用
//! [`acquire_in`] 指向临时目录，不受单实例限制。

use std::fs::{self, File, OpenOptions};
use std::io::{Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Duration;

/// 锁文件名（single_instance.py:21）。
pub const LOCK_NAME: &str = "instance.lock";
/// 激活端点名（single_instance.py:22）。
pub const ACTIVATE_NAME: &str = "instance.activate";
/// 激活指令：仅固定一词（single_instance.py:23）。
pub const ACTIVATE_COMMAND: &[u8] = b"activate\n";
/// 激活请求超时（single_instance.py:24）。
pub const ACTIVATE_TIMEOUT: Duration = Duration::from_secs(5);
/// accept 轮询间隔（single_instance.py:25 的 0.25s socket 超时；Rust 用非阻塞轮询）。
pub const LISTEN_TIMEOUT: Duration = Duration::from_millis(250);

type ActivateCallback = Arc<dyn Fn() + Send + Sync>;
type SharedCallback = Arc<Mutex<Option<ActivateCallback>>>;

/// 持锁句柄与激活监听器（single_instance.py:39-50 的 `InstanceLock`）。
pub struct InstanceLock {
    state_dir: Option<PathBuf>,
    handle: Option<File>,
    thread: Option<JoinHandle<()>>,
    stop: Arc<AtomicBool>,
    on_activate: SharedCallback,
    activate_path: Option<PathBuf>,
    closed: bool,
}

impl InstanceLock {
    /// 未持锁对象：状态目录不可创建或锁文件无法打开时仍允许应用启动
    /// （single_instance.py:176-183、191-192）。
    fn unlocked() -> Self {
        Self {
            state_dir: None,
            handle: None,
            thread: None,
            stop: Arc::new(AtomicBool::new(false)),
            on_activate: Arc::new(Mutex::new(None)),
            activate_path: None,
            closed: false,
        }
    }

    /// 注册「另一启动请求激活本实例」的回调；回调无参数
    /// （single_instance.py:53-57）。首次注册时启动激活监听器。
    pub fn on_activate<F>(&mut self, callback: F)
    where
        F: Fn() + Send + Sync + 'static,
    {
        {
            let mut slot = self
                .on_activate
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            let callback: ActivateCallback = Arc::new(callback);
            *slot = Some(callback);
        }
        self.start_listener();
    }

    /// 启动激活监听器（single_instance.py:59-81）。失败静默（激活是 best-effort）。
    fn start_listener(&mut self) {
        if self.thread.is_some() || self.state_dir.is_none() || self.closed {
            return;
        }
        let Some(state_dir) = self.state_dir.clone() else {
            return;
        };
        let activate_path = state_dir.join(ACTIVATE_NAME);
        let stop = Arc::clone(&self.stop);
        let callback = Arc::clone(&self.on_activate);

        #[cfg(unix)]
        {
            if let Some(handle) = start_unix_listener(&activate_path, stop, callback) {
                self.activate_path = Some(activate_path);
                self.thread = Some(handle);
            }
        }
        #[cfg(windows)]
        {
            if let Some(handle) = start_windows_listener(&activate_path, stop, callback) {
                self.activate_path = Some(activate_path);
                self.thread = Some(handle);
            }
        }
        #[cfg(not(any(unix, windows)))]
        {
            let _ = (activate_path, stop, callback);
        }
    }

    /// 释放锁与监听器（single_instance.py:107-128）。幂等。
    pub fn release(&mut self) {
        if self.closed {
            return;
        }
        self.closed = true;
        self.stop.store(true, Ordering::SeqCst);
        if let Some(handle) = self.thread.take() {
            let _ = handle.join();
        }
        if let Some(path) = self.activate_path.take() {
            let _ = fs::remove_file(path);
        }
        // 关闭文件句柄即释放 OS 锁（flock / LockFileEx 随句柄/进程释放）。
        self.handle = None;
    }

    /// 是否持有锁（single_instance.py:129-130）。
    pub fn holds_lock(&self) -> bool {
        self.handle.is_some() && !self.closed
    }
}

impl Drop for InstanceLock {
    fn drop(&mut self) {
        // RAII 兜底：正常退出与测试丢弃时释放线程/端点/锁。
        // 进程崩溃不走 Drop；OS 文件锁仍随进程终止自动释放（AC-N37）。
        self.release();
    }
}

/// 节点共享的 `run_callback`：克隆回调后执行，panic 视同 Python `except Exception`。
fn run_callback(callback: &SharedCallback) {
    let handler = {
        let guard = callback
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        guard.clone()
    };
    if let Some(handler) = handler {
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| handler()));
    }
}

/// 尝试非阻塞独占 OS 锁（single_instance.py:137-151）。
#[cfg(unix)]
fn take_os_lock(handle: &File) -> bool {
    use std::os::unix::io::AsRawFd;
    // SAFETY: handle 为有效打开的文件描述符，flock 只修改内核锁状态。
    let result = unsafe { libc::flock(handle.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) };
    result == 0
}

/// Windows：Rust std 独占文件锁（LockFileEx）；被占用或出错均返回 false。
#[cfg(windows)]
fn take_os_lock(handle: &File) -> bool {
    matches!(handle.try_lock(), Ok(()))
}

/// 其他平台无 OS 锁实现：保持应用可启动（不阻止运行）。
#[cfg(not(any(unix, windows)))]
fn take_os_lock(_handle: &File) -> bool {
    true
}

/// Unix 激活监听器：AF_UNIX socket 文件（single_instance.py:59-81、133-135）。
#[cfg(unix)]
fn start_unix_listener(
    activate_path: &Path,
    stop: Arc<AtomicBool>,
    callback: SharedCallback,
) -> Option<JoinHandle<()>> {
    use std::os::unix::fs::PermissionsExt;
    use std::os::unix::net::UnixListener;

    if activate_path.exists() {
        let _ = fs::remove_file(activate_path);
    }
    let listener = UnixListener::bind(activate_path).ok()?;
    let _ = listener.set_nonblocking(true);
    // 仅当前用户可访问（single_instance.py:72-75；权限设置失败忽略）。
    let _ = fs::set_permissions(activate_path, fs::Permissions::from_mode(0o600));
    thread::Builder::new()
        .name("instance-activate".to_string())
        .spawn(move || serve_unix(listener, stop, callback))
        .ok()
}

#[cfg(unix)]
fn serve_unix(
    listener: std::os::unix::net::UnixListener,
    stop: Arc<AtomicBool>,
    callback: SharedCallback,
) {
    use std::io::Read;
    loop {
        if stop.load(Ordering::SeqCst) {
            break;
        }
        match listener.accept() {
            Ok((mut stream, _)) => {
                // Python recv(64) 单次读取；设短超时防止异常连接卡住线程。
                let _ = stream.set_read_timeout(Some(Duration::from_millis(1000)));
                let mut buffer = [0_u8; 64];
                let read = stream.read(&mut buffer).unwrap_or(0);
                if read > 0 && &buffer[..read] == ACTIVATE_COMMAND {
                    run_callback(&callback);
                }
            }
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                thread::sleep(Duration::from_millis(25));
            }
            Err(_) => break,
        }
    }
}

/// 请求已有实例前置（single_instance.py:154-168）。返回是否已投递。
#[cfg(unix)]
pub fn request_activate(activate_path: &Path) -> bool {
    use std::os::unix::net::UnixStream;

    if !activate_path.exists() {
        return false;
    }
    let mut stream = match UnixStream::connect(activate_path) {
        Ok(stream) => stream,
        Err(_) => return false,
    };
    let _ = stream.set_write_timeout(Some(ACTIVATE_TIMEOUT));
    stream.write_all(ACTIVATE_COMMAND).is_ok()
}

/// Windows 激活监听器：127.0.0.1 随机端口，端口号写入 `instance.activate`
/// （design §3.7；未在 Linux 编译验证）。
#[cfg(windows)]
fn start_windows_listener(
    activate_path: &Path,
    stop: Arc<AtomicBool>,
    callback: SharedCallback,
) -> Option<JoinHandle<()>> {
    use std::net::TcpListener;

    if activate_path.exists() {
        let _ = fs::remove_file(activate_path);
    }
    let listener = TcpListener::bind(("127.0.0.1", 0)).ok()?;
    let port = listener.local_addr().ok()?.port();
    fs::write(activate_path, format!("{port}\n")).ok()?;
    let _ = listener.set_nonblocking(true);
    thread::Builder::new()
        .name("instance-activate".to_string())
        .spawn(move || serve_windows(listener, stop, callback))
        .ok()
}

#[cfg(windows)]
fn serve_windows(
    listener: std::net::TcpListener,
    stop: Arc<AtomicBool>,
    callback: SharedCallback,
) {
    use std::io::Read;
    loop {
        if stop.load(Ordering::SeqCst) {
            break;
        }
        match listener.accept() {
            Ok((mut stream, _)) => {
                let _ = stream.set_read_timeout(Some(Duration::from_millis(1000)));
                let mut buffer = [0_u8; 64];
                let read = stream.read(&mut buffer).unwrap_or(0);
                if read > 0 && &buffer[..read] == ACTIVATE_COMMAND {
                    run_callback(&callback);
                }
            }
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                thread::sleep(Duration::from_millis(25));
            }
            Err(_) => break,
        }
    }
}

#[cfg(windows)]
pub fn request_activate(activate_path: &Path) -> bool {
    use std::net::{SocketAddr, TcpStream};

    if !activate_path.exists() {
        return false;
    }
    let Ok(text) = fs::read_to_string(activate_path) else {
        return false;
    };
    let Ok(port) = text.trim().parse::<u16>() else {
        return false;
    };
    let address = SocketAddr::from(([127, 0, 0, 1], port));
    let Ok(mut stream) = TcpStream::connect_timeout(&address, ACTIVATE_TIMEOUT) else {
        return false;
    };
    let _ = stream.set_write_timeout(Some(ACTIVATE_TIMEOUT));
    stream.write_all(ACTIVATE_COMMAND).is_ok()
}

#[cfg(not(any(unix, windows)))]
pub fn request_activate(_activate_path: &Path) -> bool {
    false
}

/// 获取单实例锁：成为唯一实例，或请求激活已有实例后返回 `None`
/// （single_instance.py:171-208）。
///
/// 返回 `None` 表示另一实例持锁（已 best-effort 请求激活）；若锁文件本身无法
/// 打开，仍返回未持锁的 `Some(InstanceLock)` 而非拒绝启动（:176-177、191-192）。
pub fn acquire() -> Option<InstanceLock> {
    acquire_in(&crate::state_directory())
}

/// 同 [`acquire`]，使用指定状态目录（测试注入点，等价于 Python 测试
/// `patch.object(single_instance, "_state_directory", …)`）。
pub fn acquire_in(state_dir: &Path) -> Option<InstanceLock> {
    if fs::create_dir_all(state_dir).is_err() {
        return Some(InstanceLock::unlocked());
    }
    let lock_path = state_dir.join(LOCK_NAME);
    let mut options = OpenOptions::new();
    options.read(true).write(true).create(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut handle = match options.open(&lock_path) {
        Ok(file) => file,
        Err(_) => return Some(InstanceLock::unlocked()),
    };
    if !take_os_lock(&handle) {
        drop(handle);
        request_activate(&state_dir.join(ACTIVATE_NAME));
        return None;
    }
    // 写入当前 PID（失败静默，:199-204）；文件不含敏感数据（AC-N38）。
    let _ = handle.seek(SeekFrom::Start(0));
    let _ = handle.set_len(0);
    let _ = handle.write_all(format!("{}\n", std::process::id()).as_bytes());
    let _ = handle.flush();
    Some(InstanceLock {
        state_dir: Some(state_dir.to_path_buf()),
        handle: Some(handle),
        thread: None,
        stop: Arc::new(AtomicBool::new(false)),
        on_activate: Arc::new(Mutex::new(None)),
        activate_path: None,
        closed: false,
    })
}
