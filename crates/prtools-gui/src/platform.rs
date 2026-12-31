//! Linux/WSL 显示后端选择与环境准备。
//!
//! Python Tk 版在 WSLg 下始终通过 X11（Xwayland）运行，因此窗口由 WSLg/Windows
//! 提供原生标题栏（最小化/最大化/关闭）。Rust 版 eframe/winit 在
//! `WAYLAND_DISPLAY` 存在时优先选择 Wayland；WSLg 的 Wayland + Zink 路径会失败
//! 或导致无窗口装饰，且直接运行二进制时不会经过 `packaging/wsl/start-desktop.sh`
//! 的环境修正。这里在创建 eframe 事件循环前执行与启动脚本相同的选择：
//! - 同时存在非空 `DISPLAY` 与 Wayland 变量时，清除 Wayland 变量以强制 X11；
//! - 仅在未显式配置 `LIBGL_ALWAYS_SOFTWARE` 时设为 `1`，与启动脚本一致；
//! - 纯 Wayland（没有 `DISPLAY`）环境保持 Wayland 不受影响。

/// 判断是否应在同时提供 Wayland 与 X11 时优先使用 X11。
///
/// 与 winit 0.30 的后端检测保持一致：空字符串视为未设置。
#[cfg(any(target_os = "linux", test))]
pub fn should_prefer_x11(
    display: Option<&str>,
    wayland_display: Option<&str>,
    wayland_socket: Option<&str>,
) -> bool {
    let has_x11 = display.is_some_and(|value| !value.is_empty());
    let has_wayland = wayland_display.is_some_and(|value| !value.is_empty())
        || wayland_socket.is_some_and(|value| !value.is_empty());
    has_x11 && has_wayland
}

/// 在 Linux/WSL 上为 eframe/winit 准备显示环境（非 Linux 为空操作）。
#[cfg(target_os = "linux")]
pub fn prepare_display_environment() {
    let display = std::env::var("DISPLAY").ok();
    let wayland_display = std::env::var("WAYLAND_DISPLAY").ok();
    let wayland_socket = std::env::var("WAYLAND_SOCKET").ok();
    if !should_prefer_x11(
        display.as_deref(),
        wayland_display.as_deref(),
        wayland_socket.as_deref(),
    ) {
        return;
    }
    // 注意：winit 在创建事件循环时读取这些变量；必须在 eframe::run_native 之前调用。
    std::env::remove_var("WAYLAND_DISPLAY");
    std::env::remove_var("WAYLAND_SOCKET");
    if std::env::var_os("LIBGL_ALWAYS_SOFTWARE").is_none() {
        std::env::set_var("LIBGL_ALWAYS_SOFTWARE", "1");
    }
}

/// 非 Linux 平台无需调整显示环境。
#[cfg(not(target_os = "linux"))]
pub fn prepare_display_environment() {}

#[cfg(test)]
mod tests {
    use super::should_prefer_x11;

    #[test]
    fn prefers_x11_only_when_both_backends_are_available() {
        assert!(should_prefer_x11(Some(":0"), Some("wayland-0"), None));
        assert!(should_prefer_x11(Some(":0"), None, Some("3")));
        // 纯 X11 已是 winit 默认选择，无需修改环境。
        assert!(!should_prefer_x11(Some(":0"), None, None));
        // 纯 Wayland（无 DISPLAY）不能清掉唯一可用的后端。
        assert!(!should_prefer_x11(None, Some("wayland-0"), None));
        assert!(!should_prefer_x11(Some(""), Some("wayland-0"), None));
        // 空变量与 winit 一致，视为未设置。
        assert!(!should_prefer_x11(Some(":0"), Some(""), Some("")));
        assert!(!should_prefer_x11(None, None, None));
    }
}
