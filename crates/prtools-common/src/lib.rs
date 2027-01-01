//! Prtools Rust 重写 L0：共享辅助层。
//!
//! - [`redact`]：凭据脱敏 + 截断（对齐 prtools/app/github_api.py `redact_text`）
//! - [`diag_log`]：256KB 轮换的诊断日志（对齐 prtools/app/desktop_client.py `_log_event`）
//! - [`stage_timing`]：仅 worker 请求期间启用的脱敏子阶段计时
//! - [`wsl`]：`//wsl.localhost/...` / `//wsl$/...` 路径解析（对齐 `_WSL_PATH_RE`）
//!
//! 本 crate 故意零外部依赖（std only）。

pub mod diag_log;
pub mod redact;
pub mod stage_timing;
pub mod wsl;

pub use diag_log::{log_event, DiagLog, TimingRecord, LOG_MAX_BYTES};
pub use redact::{contains_secret, redact, REDACTED};
pub use wsl::parse_wsl_path;

#[cfg(test)]
mod nfr3_guard {
    //! NFR-3 守卫（AC-N39 / AC-40）：workspace 内禁止 rust-toolchain* 文件。
    //!
    //! 全局工具链由 rustup stable（1.100.1）+ `~/.cargo` rsproxy 镜像管理；
    //! 任何 `rust-toolchain` / `rust-toolchain.toml` 都会改变本项目的工具链
    //! 解析，必须被测试立即发现。

    use std::fs;
    use std::path::{Path, PathBuf};

    fn workspace_root() -> PathBuf {
        // crates/prtools-common → ../.. = prtools-rust（workspace 根）
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("..")
    }

    fn is_forbidden(name: &str) -> bool {
        name == "rust-toolchain" || name == "rust-toolchain.toml"
    }

    fn walk(dir: &Path, depth: usize, hits: &mut Vec<PathBuf>) {
        if depth > 20 {
            return; // 防御性深度上限
        }
        let Ok(entries) = fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let name = entry.file_name();
            let name = name.to_string_lossy().into_owned();
            if path.is_symlink() {
                continue;
            }
            if path.is_dir() {
                // 跳过构建产物与 VCS 目录，避免巨型遍历
                if name == "target" || name == ".git" || name == ".cargo" {
                    continue;
                }
                walk(&path, depth + 1, hits);
            } else if is_forbidden(&name) {
                hits.push(path);
            }
        }
    }

    #[test]
    fn workspace_tree_must_not_contain_rust_toolchain_files() {
        let root = workspace_root();
        assert!(
            root.join("Cargo.toml").exists(),
            "workspace root expected at {}",
            root.display()
        );
        let mut hits = Vec::new();
        walk(&root, 0, &mut hits);
        assert!(
            hits.is_empty(),
            "NFR-3 violation: rust-toolchain* 文件禁止出现在 workspace 内: {hits:?}"
        );
    }
}
