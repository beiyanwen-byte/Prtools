# Prtools · 桌面版（WSL/Linux 与 Windows）

## 启动 / Run

Windows：双击 `start-desktop.cmd` 启动原生 `Prtools.exe` 与 `prtools-worker.exe`，不依赖 WSL。

在 WSL2（启用 WSLg）或 Linux 图形桌面的终端中进入本目录，运行：

```sh
./start-desktop.sh
```

若复制或解压时丢失执行权限，先运行 `chmod +x start-desktop.sh prtools-gui prtools-worker`。设置保存在可执行程序所在目录的 `.preferences.json`，不是全局用户目录或状态目录。
脚本会查找同目录的两个程序。路径有空格时请使用双引号。运行需要 Git 和系统图形库，无需安装 Rust、Python 或 Tk。

Run the script in WSLg or a graphical Linux session. Keep both binaries beside the script. Git is required. To store credentials, install `libsecret-tools` and unlock a Secret Service keyring. Otherwise credentials are session-only.

1. 选择工作文件夹，再选择仓库。需要保存凭据时请安装 `libsecret-tools` 并解锁密钥环。
2. 选择目标 Base 和来源 Source，点击比较。点击 ⇄ 会交换实际分支并自动重新比较。
3. 在 Changes 查看文件，在 PR 页核对合并方向。只有明确确认后才会提交创建请求。

[操作说明](../../docs/操作说明.md) · [功能需求与规则](../../docs/功能需求与规则.md) · [接口文档](../../docs/接口文档.md)

## 从源码构建 / Build from source

源码位于 `crates/`，依赖版本由 `Cargo.lock` 锁定。使用 Rust stable、系统编译工具和 Linux 图形开发库。
首次构建可先运行 `cargo fetch --locked` 下载依赖。随后在项目根目录运行：

```sh
cargo build --offline --locked --release -p prtools-gui -p prtools-worker
./target/release/prtools-gui
```

根目录中的程序不会随构建自动替换。运行 `bash scripts/package-wsl-source.sh dist/new-package` 生成包含源码、Linux/Windows 程序、启动脚本与文档的新目录，目标路径必须尚不存在。Windows 产物需先放入 `target/release/Prtools.exe` 与 `target/release/prtools-worker.exe`。独立集成测试、测试证书和本地设置不随包分发。

The root binaries are prebuilt. The build above writes to `target/release/`. To assemble a new package, use `bash scripts/package-wsl-source.sh dist/new-package` with a new directory name.
