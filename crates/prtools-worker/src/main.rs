//! Prtools 桌面 worker 二进制入口（逐行 JSON IPC；token 只生存在本进程）。
//!
//! 对应 `prtools/app/desktop_worker.py` 的 `main()`；分发逻辑在
//! [`prtools_worker::run_stdio`] / [`prtools_worker::process_line`]（可测试）。

fn main() {
    prtools_worker::run_stdio();
}
