//! Prtools Rust 重写 L3：安全存储层（prtools-secure）。
//!
//! 逐字段复刻 Python 语义（语义权威 = 下列文件，逐行对照注释见各模块）：
//! - [`credentials`]：每仓库凭据的操作系统原生安全存储
//!   （`prtools/app/repository_credentials.py` + `windows_repository_credentials.py`；
//!   设计依据 design.md §2-Q3：Windows Credential Manager、Linux secret-tool 子进程、
//!   macOS Keychain；键名 `GitHubPRDesk:github.com/<casefold owner/repo>`）。
//! - [`preferences`]：严格、仅本机的偏好存储
//!   （`prtools/app/preferences_store.py`；校验 / secret 字段拒绝 / 重复键拒绝 /
//!   进程与跨进程文件锁 / 原子替换）。
//!
//! 绝不写明文凭据；测试全用内存/临时目录/假 secret-tool 脚本。
#![allow(clippy::needless_range_loop)]

pub mod credentials;
pub mod preferences;

pub use preferences::{PreferencesError, PreferencesValue};
