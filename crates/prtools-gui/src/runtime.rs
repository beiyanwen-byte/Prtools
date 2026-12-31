//! GUI 异步任务调度：后台线程执行 [`Job`] 并通过 channel 送回结果。
//!
//! 状态机 [`crate::app_state::AppState`] 本身不依赖线程；egui App 在每帧
//! 调用 [`BackendRuntime::try_recv`] 收取结果并交回状态机。
//! 测试不经过本模块，直接用 [`crate::backend_api::execute_job`] 同步驱动。
//!
//! 对应 Python `_run_async` 的后台线程 + `events` 队列（desktop_gui.py:4077-4087）。
//! 状态机保证同一时刻最多只有一个在途任务；任务完成后 `wake` 唤醒界面重绘。

use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::Arc;

use crate::app_state::{Job, JobResult};
use crate::backend_api::{execute_job, GuiBackend};

/// 生产调度器：把任务交给后台线程，完成后写回 channel 并唤醒 UI。
pub struct BackendRuntime {
    backend: Arc<dyn GuiBackend>,
    sender: Sender<JobResult>,
    receiver: Receiver<JobResult>,
    wake: Arc<dyn Fn() + Send + Sync>,
}

impl BackendRuntime {
    /// `wake` 用于任务完成时请求 UI 重绘（egui 侧传 `ctx.request_repaint`）。
    pub fn new(backend: Arc<dyn GuiBackend>, wake: impl Fn() + Send + Sync + 'static) -> Self {
        let (sender, receiver) = mpsc::channel();
        Self {
            backend,
            sender,
            receiver,
            wake: Arc::new(wake),
        }
    }

    /// 启动一个后台任务（对齐 `_run_async` 启动的 worker 线程）。
    ///
    /// `Job` 执行完即随线程结束被丢弃；手输 Token 不会出现在任何状态或日志里。
    pub fn submit(&self, job: Job) {
        let backend = Arc::clone(&self.backend);
        let sender = self.sender.clone();
        let wake = Arc::clone(&self.wake);
        std::thread::spawn(move || {
            let result = execute_job(backend.as_ref(), &job);
            let _ = sender.send(result);
            (wake)();
        });
    }

    /// 非阻塞收取已完成任务（对应 `events.get_nowait`）。
    pub fn try_recv(&self) -> Option<JobResult> {
        self.receiver.try_recv().ok()
    }
}
