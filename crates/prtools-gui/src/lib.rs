//! Prtools Rust 重写 L4/L5：GUI 基础设施层（`prtools-gui`）。
//!
//! 语义权威：
//! - IPC 客户端：`prtools/app/desktop_client.py`（`DesktopBackendClient`，330 行）；
//! - 单实例锁：`prtools/app/single_instance.py`（208 行）；
//! - 用户状态目录：`desktop_client.py:22-29` 与 `single_instance.py:28-36` 的同名逻辑。
//!
//! 模块：
//! - [`ipc`]：逐行 JSON IPC 客户端（`DesktopBackendClient`）；
//! - [`single_instance`]：单实例文件锁；
//! - [`backend_api`]：GUI 依赖的后端动作 trait（`GuiBackend`）与任务执行器；
//! - [`app_state`]：headless 状态机（连接/凭据流、工作区、Activity、设置）；
//! - [`runtime`]：后台线程 + channel 任务调度（egui App 使用）；
//! - [`ui`]：eframe/egui 0.38 外壳、导航与占位页面。
//!
//! 边界（design §3.2）：gui 只依赖 proto/common/gitops，不依赖 backend；
//! 凭据只存在于 worker 进程内存，GUI 状态树中不存在 Token 字段。

pub mod app_state;
pub mod backend_api;
pub mod ipc;
pub mod platform;
pub mod runtime;
pub mod single_instance;
pub mod tag_state;
pub mod ui;
pub mod workflow_state;

use std::env;
use std::path::PathBuf;

/// 每用户状态目录（`<base>/GitHubPRDesk`）。
///
/// 对齐 `desktop_client.py:22-29` `_log_directory` 与
/// `single_instance.py:28-36` `_state_directory`（两处逻辑相同）：
/// - Windows：`%LOCALAPPDATA%`（缺省 `~/AppData/Local`）
/// - macOS：`~/Library/Logs`
/// - 其他（Linux/WSL）：`$XDG_STATE_HOME`（缺省 `~/.local/state`）
pub fn state_directory() -> PathBuf {
    let base = if cfg!(windows) {
        env::var_os("LOCALAPPDATA")
            .map(PathBuf::from)
            .unwrap_or_else(|| home_directory().join("AppData").join("Local"))
    } else if cfg!(target_os = "macos") {
        home_directory().join("Library").join("Logs")
    } else {
        env::var_os("XDG_STATE_HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|| home_directory().join(".local").join("state"))
    };
    base.join("GitHubPRDesk")
}

/// `os.path.expanduser("~")` 的等价物：优先 `HOME`，Windows 回退 `USERPROFILE`。
fn home_directory() -> PathBuf {
    env::var_os("HOME")
        .or_else(|| env::var_os("USERPROFILE"))
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."))
}
