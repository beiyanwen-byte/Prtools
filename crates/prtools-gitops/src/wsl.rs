//! WSL 路由纯函数（对齐 `prtools/app/desktop_client.py` `_wsl_path` /
//! `_windows_path_in_wsl` / `_command`，desktop_client.py:18,55-57,73-87,98-120）。
//!
//! 本 crate 只提供纯路由与 argv 构造；`wslpath` 子进程由 backend/client lane
//! 调用（[`wslpath_argv`] 构造 + [`parse_wslpath_output`] 校验）。

use prtools_common::parse_wsl_path;

/// `wsl_backend_unavailable`：GUI 端专属错误码（不在 `prtools_proto::ErrorCode`
/// 的 73 个共享码内，见 lib.rs 偏离 10）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WslError {
    code: &'static str,
    pub message: &'static str,
}

impl WslError {
    fn new(message: &'static str) -> Self {
        Self {
            code: "wsl_backend_unavailable",
            message,
        }
    }

    pub fn code(&self) -> &'static str {
        self.code
    }
}

impl std::fmt::Display for WslError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.code, self.message)
    }
}

impl std::error::Error for WslError {}

const WORKER_ACCESS_MESSAGE: &str =
    "The application directory is not accessible from the selected WSL distribution.";
const DISTRO_MISMATCH_MESSAGE: &str =
    "For a WSL-hosted installation, select a repository in the same WSL distribution.";

/// `_wsl_path`：`//wsl.localhost/<distro>/...` / `//wsl$/<distro>/...`。
pub fn wsl_path(path: &str) -> Option<(String, String)> {
    parse_wsl_path(path)
}

/// `wsl.exe -d <distro> --exec wslpath -u <windows_path>`（desktop_client.py:76）。
pub fn wslpath_argv(windows_path: &str, distro: &str) -> Vec<String> {
    vec![
        "wsl.exe".to_string(),
        "-d".to_string(),
        distro.to_string(),
        "--exec".to_string(),
        "wslpath".to_string(),
        "-u".to_string(),
        windows_path.to_string(),
    ]
}

/// `_windows_path_in_wsl` 的输出校验（desktop_client.py:80-85）：
/// `rstrip("\r\n")` 后必须以 `/` 开头且不含 `\n`/`\r`/`\0`。
pub fn parse_wslpath_output(stdout: &str) -> Result<String, WslError> {
    let converted = stdout.trim_end_matches(['\r', '\n']);
    if !converted.starts_with('/')
        || converted.contains('\n')
        || converted.contains('\r')
        || converted.contains('\0')
    {
        return Err(WslError::new(WORKER_ACCESS_MESSAGE));
    }
    Ok(converted.to_string())
}

/// WSL 内原生 worker 启动 argv（Rust 重写无 `python3 -u`，见 lib.rs 偏离 8）。
pub fn wsl_worker_argv(distro: &str, worker_linux_path: &str) -> Vec<String> {
    vec![
        "wsl.exe".to_string(),
        "-d".to_string(),
        distro.to_string(),
        "--exec".to_string(),
        worker_linux_path.to_string(),
    ]
}

/// 路由结果模式。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RouteMode {
    Local,
    Wsl { distro: String },
}

/// `_command` 路由结果（不含 `wslpath` 转换副作用）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RouteCommand {
    /// 非 Windows 或普通 Windows 路径：直接启动原生 worker。
    Local {
        argv: Vec<String>,
        mode: RouteMode,
        repository_path: Option<String>,
    },
    /// Windows 安装 + WSL 仓库、worker 已在同一发行版内。
    Wsl {
        distro: String,
        worker_linux_path: String,
        repository_path: String,
    },
    /// Windows 安装 + WSL 仓库、worker 位于 Windows 路径：需先调用
    /// [`wslpath_argv`] 解析 worker 路径，再用 [`wsl_worker_argv`] 启动。
    WslConvertWorkerPath {
        distro: String,
        windows_worker_path: String,
        repository_path: String,
    },
}

/// `_command` 的纯路由部分（desktop_client.py:98-120）。
///
/// `is_windows` 表示当前客户端运行于 Windows；`worker_path` 为 worker 二进制
/// 的本机路径；`repository_path` 为所选仓库路径（可空）。
pub fn route_command(
    repository_path: Option<&str>,
    worker_path: &str,
    is_windows: bool,
) -> Result<RouteCommand, WslError> {
    if !is_windows {
        return Ok(RouteCommand::Local {
            argv: vec![worker_path.to_string()],
            mode: RouteMode::Local,
            repository_path: repository_path.map(str::to_string),
        });
    }
    let repo_location = repository_path.and_then(wsl_path);
    let worker_location = wsl_path(worker_path);
    if let Some((distro, repo_linux_path)) = repo_location {
        if let Some((worker_distro, worker_linux_path)) = worker_location {
            if !worker_distro.eq_ignore_ascii_case(&distro) {
                return Err(WslError::new(DISTRO_MISMATCH_MESSAGE));
            }
            return Ok(RouteCommand::Wsl {
                distro,
                worker_linux_path,
                repository_path: repo_linux_path,
            });
        }
        return Ok(RouteCommand::WslConvertWorkerPath {
            distro,
            windows_worker_path: worker_path.to_string(),
            repository_path: repo_linux_path,
        });
    }
    if let Some((distro, worker_linux_path)) = worker_location {
        // 无仓库路径但 worker 本身在 WSL：使用 WSL worker，仓库路径稍后由
        // connect 请求传入（Python 同分支返回 wsl 模式 + repo None）。
        return Ok(RouteCommand::Wsl {
            distro,
            worker_linux_path,
            repository_path: String::new(),
        });
    }
    Ok(RouteCommand::Local {
        argv: vec![worker_path.to_string()],
        mode: RouteMode::Local,
        repository_path: repository_path.map(str::to_string),
    })
}

/// 判断两个 worker 模式是否可复用同一进程（desktop_client.py:122-125）：
/// wsl 模式忽略发行版大小写差异；其他模式精确相等。
pub fn same_mode(left: &RouteMode, right: &RouteMode) -> bool {
    match (left, right) {
        (RouteMode::Local, RouteMode::Local) => true,
        (RouteMode::Wsl { distro: a }, RouteMode::Wsl { distro: b }) => {
            a.eq_ignore_ascii_case(b)
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_repo_in_wsl_routes_with_same_distro_worker() {
        let route = route_command(
            Some(r"\\wsl.localhost\Ubuntu\home\demo\repo"),
            r"\\wsl.localhost\Ubuntu\opt\prtools\prtools-worker.exe",
            true,
        )
        .unwrap();
        assert_eq!(
            route,
            RouteCommand::Wsl {
                distro: "Ubuntu".into(),
                worker_linux_path: "/opt/prtools/prtools-worker.exe".into(),
                repository_path: "/home/demo/repo".into(),
            }
        );
        assert_eq!(
            wsl_worker_argv("Ubuntu", "/opt/prtools/prtools-worker.exe"),
            vec!["wsl.exe", "-d", "Ubuntu", "--exec", "/opt/prtools/prtools-worker.exe"]
        );
    }

    #[test]
    fn distro_mismatch_is_wsl_backend_unavailable() {
        let err = route_command(
            Some(r"\\wsl$\Ubuntu\home\demo\repo"),
            r"\\wsl.localhost\Debian\opt\worker",
            true,
        )
        .unwrap_err();
        assert_eq!(err.code(), "wsl_backend_unavailable");
        assert_eq!(err.message, DISTRO_MISMATCH_MESSAGE);
    }

    #[test]
    fn windows_worker_with_wsl_repo_needs_wslpath_conversion() {
        let route = route_command(
            Some(r"\\wsl.localhost\Ubuntu\home\demo\repo"),
            r"C:\Tools\Prtools\prtools-worker.exe",
            true,
        )
        .unwrap();
        assert_eq!(
            route,
            RouteCommand::WslConvertWorkerPath {
                distro: "Ubuntu".into(),
                windows_worker_path: r"C:\Tools\Prtools\prtools-worker.exe".into(),
                repository_path: "/home/demo/repo".into(),
            }
        );
        assert_eq!(
            wslpath_argv(r"C:\Tools\Prtools\prtools-worker.exe", "Ubuntu"),
            vec![
                "wsl.exe",
                "-d",
                "Ubuntu",
                "--exec",
                "wslpath",
                "-u",
                r"C:\Tools\Prtools\prtools-worker.exe"
            ]
        );
    }

    #[test]
    fn wslpath_output_validation() {
        assert_eq!(parse_wslpath_output("/opt/tools/worker\r\n").unwrap(), "/opt/tools/worker");
        assert_eq!(
            parse_wslpath_output("C:\\opt\\worker").unwrap_err().code(),
            "wsl_backend_unavailable"
        );
        assert!(parse_wslpath_output("/a\nb").is_err());
        assert!(parse_wslpath_output("/a\0b").is_err());
    }

    #[test]
    fn non_windows_and_plain_windows_paths_route_locally() {
        let route = route_command(Some("/home/demo/repo"), "/opt/worker", false).unwrap();
        assert_eq!(
            route,
            RouteCommand::Local {
                argv: vec!["/opt/worker".into()],
                mode: RouteMode::Local,
                repository_path: Some("/home/demo/repo".into()),
            }
        );
        let route = route_command(Some(r"C:\repo"), r"C:\worker.exe", true).unwrap();
        assert_eq!(
            route,
            RouteCommand::Local {
                argv: vec![r"C:\worker.exe".into()],
                mode: RouteMode::Local,
                repository_path: Some(r"C:\repo".into()),
            }
        );
    }

    #[test]
    fn mode_matching_is_case_insensitive_for_wsl() {
        assert!(same_mode(
            &RouteMode::Wsl { distro: "Ubuntu".into() },
            &RouteMode::Wsl { distro: "ubuntu".into() }
        ));
        assert!(!same_mode(
            &RouteMode::Wsl { distro: "Ubuntu".into() },
            &RouteMode::Wsl { distro: "Debian".into() }
        ));
        assert!(same_mode(&RouteMode::Local, &RouteMode::Local));
    }
}
