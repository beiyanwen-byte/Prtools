# Prtools（WSL/Linux 运行包）

Rust 桌面版免安装目录，**无需安装 Python 或 Tk**。WSL/Linux 与 Windows 原生程序可放在同一目录，分别使用对应启动脚本。

| 文件 | 说明 |
|---|---|
| `prtools-gui` | 桌面 GUI（eframe/egui 渲染，界面按 Python Tk `clam` 主题复刻，内嵌 Noto Sans CJK SC 字体） |
| `prtools-worker` | 后台 JSON IPC worker（Token 只在 worker 进程内存与系统安全存储中） |
| `start-desktop.sh` | WSL/Linux 启动脚本 |
| `start-desktop.cmd` | Windows 启动脚本（定位并启动同目录原生 EXE） |
| `Prtools.exe`、`prtools-worker.exe` | Windows 原生 GUI 与 Worker |
| `docs/操作说明.md` | 完整操作说明；设置放在可执行程序所在目录的 `.preferences.json`，不放全局用户目录。 |
| `README.md` | 本文件 |
| `.gitignore` | 忽略本机偏好与日志 |

`prtools-gui` 与 `prtools-worker` 必须保持在同一目录。

## 启动

在发布目录运行：

```sh
./start-desktop.sh
```

或直接运行 `./prtools-gui`。

当环境同时提供 Wayland 与 X11 时，脚本使用 X11 软件渲染；仅有 Wayland 时保留原显示设置。 /
When both Wayland and X11 are available, the script uses X11 software rendering.
Wayland-only sessions keep their display settings.

## 要求

- WSL2（由 WSLg 提供图形显示）或带图形界面的 Linux（X11 / Wayland）。
- `git`（Git 仓库操作与 Git credential helper）。
- 可选：`secret-tool` 与已解锁的 Secret Service，用于按仓库保存 PAT。Debian/Ubuntu 可执行
  `sudo apt install libsecret-tools gnome-keyring`；不可用时 Token 仅本次会话使用并提示，
  不会写入明文。

## 首次使用

1. 点击「选择工作文件夹 / Browse」，可在对话框中浏览目录或输入路径，无需桌面 Portal 或 Zenity；
   也可按「系统对话框」使用系统选择器。确认后，侧栏列出所选目录自身及其直接子目录中的 Git 仓库，
   选中仓库即可连接。 / Click **Browse** to navigate or enter a folder path without a desktop portal
   or Zenity, or use **System Dialog**. Confirm the folder to list Git repositories at its root and one
   level below, then select a repository to connect.
2. 连接时自动尝试读取该仓库在系统安全存储中的 Token；没有可用 Token 时可点击
   「使用 Token… / Use token…」输入 GitHub PAT（按仓库保存，不落明文）。
3. 六个页签：Workflow（只读部署记录）、Tags（标签刷新/创建）、Changes（分支比较/文件/
   Patch）、PR（审核人/创建）、Source Commits（提交记录）、Activity（本次运行脱敏记录）。

更详细的连接诊断、可分配审核人、Tag 创建与 Workflow 说明见 `docs/操作说明.md`。

## 已知限制

- Windows 原生 GUI/Worker 已构建并完成隔离启动验证；真实仓库与 macOS 尚未验证。
- 凭据保存使用 Linux Secret Service（`secret-tool`）；不可用时仅本次会话使用，不会
  回退明文文件。
- 诊断日志 `desktop.log`（UTC 时间戳）位于 `$XDG_STATE_HOME/GitHubPRDesk/`
  （默认 `~/.local/state/GitHubPRDesk/`），超过 256 KB 轮换为 `desktop.log.1`。

## 构建与测试来源

- 源码工作区：AiTools 仓库 `prtools-rust/`（分支 `prtools-rust-release`）。
- 构建：`cargo build --release --offline --locked -p prtools-gui -p prtools-worker`。
- 开发仓库离线测试：`cargo test --workspace --offline --locked`。
