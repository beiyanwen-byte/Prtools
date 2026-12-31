//! Prtools 桌面 GUI 入口（G1a：外壳/导航 + 连接/凭据流 + Activity + 设置）。
//!
//! - 单实例闸门只在 `main()` 入口获取（AC-N36；对齐 `desktop_gui.py:4205-4218`）：
//!   已有实例持锁时请求激活并退出码 0，不创建第二窗口。
//! - eframe 0.38 + glow 装配与 `lite-idea-rust/src/main.rs` 同形（design §2-Q1；
//!   版本已由 lite-idea-rust spike 验证）；窗口默认 1280×820、最小 1120×720、
//!   Renderer::Glow（desktop_gui.py:82-83、AC-N31）。
//! - 启动时通过状态机回填上次工作区（desktop_gui.py:758-769），
//!   后端调用经 [`BackendRuntime`] 在后台线程执行，结果交回 [`AppState`]。
//! - Windows 子系统：release 构建不弹控制台窗口（design §2-Q7）。

#![cfg_attr(windows, windows_subsystem = "windows")]

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use eframe::egui;
use prtools_gui::app_state::AppState;
use prtools_gui::backend_api::GuiBackend;
use prtools_gui::ipc::DesktopBackendClient;
use prtools_gui::runtime::BackendRuntime;
use prtools_gui::single_instance;
use prtools_gui::ui::{
    DesktopUi, WINDOW_DEFAULT_HEIGHT, WINDOW_DEFAULT_WIDTH, WINDOW_MIN_HEIGHT, WINDOW_MIN_WIDTH,
};

/// 入口线程与激活监听线程共享的窗口唤醒状态。
struct SharedActivation {
    /// `CreationContext` 建立后填充；回调据此直接发送聚焦指令并请求重绘。
    context: Mutex<Option<egui::Context>>,
    /// 回调在窗口尚未建立时先置位，由首帧消费。
    pending: AtomicBool,
}

impl SharedActivation {
    fn new() -> Self {
        Self {
            context: Mutex::new(None),
            pending: AtomicBool::new(false),
        }
    }

    /// 监听线程回调：请求窗口前置（无参数，等价 Python `focus_window`）。
    fn request_focus(&self) {
        let context = self
            .context
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone();
        match context {
            Some(context) => {
                context.send_viewport_cmd(egui::ViewportCommand::Focus);
                context.request_repaint();
            }
            None => self.pending.store(true, Ordering::SeqCst),
        }
    }

    /// 窗口建立后绑定 `egui::Context`，并处理建立前的待处理激活。
    fn attach(&self, context: egui::Context) {
        {
            let mut slot = self
                .context
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            *slot = Some(context.clone());
        }
        if self.pending.swap(false, Ordering::SeqCst) {
            context.send_viewport_cmd(egui::ViewportCommand::Focus);
            context.request_repaint();
        }
    }
}

/// 应用外壳：持有状态机、后台运行时与 UI 瞬时状态。
struct PrtoolsApp {
    activation: Arc<SharedActivation>,
    state: AppState,
    runtime: BackendRuntime,
    desktop_ui: DesktopUi,
}

impl PrtoolsApp {
    fn new(activation: Arc<SharedActivation>, state: AppState, runtime: BackendRuntime) -> Self {
        Self {
            activation,
            state,
            runtime,
            desktop_ui: DesktopUi::new(),
        }
    }

    /// 收集已完成的后台任务并交回状态机（对应 `_drain_events`，desktop_gui.py:4089-4121）。
    fn pump_results(&mut self) {
        while let Some(result) = self.runtime.try_recv() {
            if let Some(next) = self.state.complete_job(result) {
                self.runtime.submit(next);
            }
        }
    }
}

impl eframe::App for PrtoolsApp {
    // eframe 0.38 的 `App` 以 `ui(&mut Ui, &mut Frame)` 为入口（与 lite-idea-rust 同形）。
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        if self.activation.pending.swap(false, Ordering::SeqCst) {
            ui.ctx().send_viewport_cmd(egui::ViewportCommand::Focus);
        }
        self.pump_results();
        egui::CentralPanel::default()
            .frame(
                egui::Frame::NONE
                    .fill(prtools_gui::ui::theme::BG)
                    .inner_margin(10),
            )
            .show(ui, |ui| {
                if let Some(job) = self.desktop_ui.draw(ui, &mut self.state) {
                    self.runtime.submit(job);
                }
            });
    }
}

fn main() -> eframe::Result<()> {
    // WSLg/同时提供 X11 与 Wayland 时优先 X11，保证原生标题栏与最小化/最大化
    // （直接运行二进制与 start-desktop.sh 行为一致）。
    prtools_gui::platform::prepare_display_environment();
    let Some(mut lock) = single_instance::acquire() else {
        // 另一实例已持锁并已被请求激活：不创建第二窗口，退出码 0（AC-N36）。
        return Ok(());
    };
    let activation = Arc::new(SharedActivation::new());
    {
        let shared = Arc::clone(&activation);
        lock.on_activate(move || shared.request_focus());
    }
    // 生产后端：逐行 JSON IPC 客户端（worker 子进程，凭据仅在 worker 内存）。
    let backend: Arc<dyn GuiBackend> = Arc::new(DesktopBackendClient::new());
    // AC-N31：默认 1280×820、最小内容区 1120×720（逻辑点）。
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([WINDOW_DEFAULT_WIDTH, WINDOW_DEFAULT_HEIGHT])
            .with_min_inner_size([WINDOW_MIN_WIDTH, WINDOW_MIN_HEIGHT])
            .with_title(prtools_gui::ui::WINDOW_TITLE)
            .with_icon(app_icon()),
        renderer: eframe::Renderer::Glow,
        ..Default::default()
    };
    let result = eframe::run_native(
        "Prtools",
        options,
        Box::new(move |cc| {
            // 对齐 Python ttk clam 主题（desktop_gui.py:230-245）。
            prtools_gui::ui::theme::apply_tk_style(&cc.egui_ctx);
            prtools_gui::ui::fonts::configure_fonts(&cc.egui_ctx);
            activation.attach(cc.egui_ctx.clone());
            let context = cc.egui_ctx.clone();
            let runtime = BackendRuntime::new(backend, move || context.request_repaint());
            let mut state = AppState::new();
            // 启动时回填上次工作区（desktop_gui.py:758-769）。
            if let Some(job) = state.restore_last_repository_path() {
                runtime.submit(job);
            }
            Ok(Box::new(PrtoolsApp::new(activation, state, runtime)))
        }),
    );
    lock.release();
    result
}

/// 内嵌应用图标（AC-N41；无外部资源文件，64×64 RGBA 运行时生成）。
fn app_icon() -> egui::IconData {
    const SIZE: usize = 64;
    let mut rgba = vec![0u8; SIZE * SIZE * 4];
    let blue = [9u8, 105, 218, 255];
    let white = [255u8, 255, 255, 255];
    let mut put = |x: usize, y: usize, color: [u8; 4]| {
        if x < SIZE && y < SIZE {
            let offset = (y * SIZE + x) * 4;
            rgba[offset..offset + 4].copy_from_slice(&color);
        }
    };
    // 圆角蓝底（半径 8）。
    for y in 0..SIZE {
        for x in 0..SIZE {
            let dx = if x < 8 {
                8 - x
            } else if x >= SIZE - 8 {
                x - (SIZE - 9)
            } else {
                0
            };
            let dy = if y < 8 {
                8 - y
            } else if y >= SIZE - 8 {
                y - (SIZE - 9)
            } else {
                0
            };
            if dx * dx + dy * dy <= 8 * 8 {
                put(x, y, blue);
            }
        }
    }
    // Pull-request 分支图形：左主干 + 上下节点、右分支 + 节点、横向连接。
    for y in 16..50 {
        for x in 21..27 {
            put(x, y, white);
        }
    }
    for y in 18..36 {
        for x in 37..43 {
            put(x, y, white);
        }
    }
    for y in 31..37 {
        for x in 24..40 {
            put(x, y, white);
        }
    }
    for (cx, cy) in [(24isize, 14isize), (24, 50), (40, 16), (40, 36)] {
        for y in 0..SIZE as isize {
            for x in 0..SIZE as isize {
                let dx = x - cx;
                let dy = y - cy;
                if dx * dx + dy * dy <= 6 * 6 {
                    put(x as usize, y as usize, white);
                }
            }
        }
    }
    egui::IconData {
        rgba,
        width: SIZE as u32,
        height: SIZE as u32,
    }
}
