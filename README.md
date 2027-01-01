# prtools-rust

Prtools Rust 重写的 L0 脚手架（workspace 骨架 + IPC 契约层 + 共享辅助层）。

> **平台优先级（2026-12-23 用户修订）**：P0=WSL/Linux（当前开发与验证环境，
> 功能完成后先在此试运行）、P1=Windows（实机验收：IME/DPI、单实例 Windows
> 分支、原生凭据库）、macOS 延后（用户后续取源码自行编译）。详见
> `prtools/docs/changes/rust-rewrite/requirements.md` NFR-1 修订说明与
> `design.md` Q1/S1/S2/M1 修订。

## 工具链（NFR-3 / AC-N39 / AC-40）

- 全局工具链：`rustup` stable（1.100.1）；crates.io 通过 `~/.cargo` 的 rsproxy 镜像访问（直连 403）。
- **本项目禁止**出现 `rust-toolchain` / `rust-toolchain.toml` 文件，禁止 `rustup override`。
  该约束由 `crates/prtools-common` 中的 `nfr3_toolchain_guard` 测试自动执行，违规即测试失败。
- 无需在项目内做任何工具链切换；直接使用全局 `cargo` 即可。

## 结构

| 路径 | 说明 |
|---|---|
| `crates/prtools-proto` | 桌面 JSON IPC 契约：71 个错误码、28 个动作的 Request/Response 类型、envelope、逐行编解码与尺寸上限 |
| `crates/prtools-common` | 共享辅助：凭据脱敏 `redact`、诊断日志（256KB 轮换）、WSL 路径解析、NFR-3 守卫 |

依赖白名单：`serde`（derive）、`serde_json`（`prtools-common` 故意零依赖）。

## 验证

首次检出后在 WSL/Linux 执行 `bash scripts/generate-tls-fixtures.sh`（需要 OpenSSL 3），在本地生成被 Git 忽略的回环 TLS 测试证书和密钥；不要提交这些文件。/ Generate the local test fixtures before the first test run. Never commit the generated keys.

设计讨论：[分支、标签与工作流缓存方案](docs/分支标签与工作流缓存方案.md)（待评审，未改变当前刷新行为）。

```sh
cd prtools-rust && cargo build && cargo test
```

## 契约来源

- `prtools/docs/接口文档.md` §2：28 个 IPC 动作、字段、envelope 形态
- `prtools/app/desktop_backend.py`：上限常量（:49-50）、错误码、`encode_response`
- `prtools/app/desktop_worker.py`：dispatch、错误封装、`request_too_large` / `internal_error`
- `prtools/app/github_api.py`：GitHub 侧错误码与 `redact_text` 语义
- `prtools/app/desktop_client.py`：诊断日志与 WSL 路径正则（辅助层对齐基准）

## 已记录的 L0 偏离

- `decode_line` 对超长请求返回 `request_too_large`（对齐 desktop_worker.py:111）。
- 诊断日志时间戳为 UTC（`+00:00`）；Python 端为本地时区（std 无时区库、common 零依赖），
  是否引入 chrono 待 L6 决策。
- `redact` 在 Python 6 个模式外追加 `sk-…` 超集（更安全的方向，Python 输入不受影响）。
- license 暂定 MIT（仓库尚无 LICENSE 文件，待协调者确认）。
- 诊断日志时间戳为 UTC（`+00:00`）；Python 端为本地时区。Rust std 无时区库且
  本 crate 零依赖，L1 可再评估。
- `redact` 在 Python 六个模式之外增加 `sk-...` 长令牌脱敏（任务要求的超集，
  只会更早脱敏，方向安全）。
- `wsl_backend_unavailable`（desktop_client.py）未纳入错误码枚举：仅存在于
  GUI 端，不属于本契约层的三个授权来源文件（backend / worker / github_api）。

## L4 进度（backend / worker）

- **prtools-backend**（有状态会话，10 模块）与 **prtools-worker**（逐行分发层）编译通过；
  worker 的 5 个编译错误已修复：
  - `str_field` / `opt_str_field` 补生命周期（E0106）；
  - `connect_saved_repository` 臂：backend 返回 `Result<Option<Value>>`，IPC 契约容忍
    `data:null`（proto `ConnectSavedRepositoryResponse` 注释），worker 收敛为
    `Value::Null`（此为 E0308 的真实成因，非 E0106 级联）；
  - `run_stdio` 改用 `StdinLock`（`BufRead::read_until` 在锁上而非 `Stdin` 本体）；
    采用官方 doctest 的两段绑定形态（`let stdin = …; let mut input = stdin.lock();`），
    与单行 `stdin().lock()` 语义等价（本轮会话无法运行 cargo 验证单行形态的
    临时值生命周期，两段形态在任意签名假设下均成立）。
- **新增 `crates/prtools-backend/tests/integration.rs`**（27 个离线集成测试）：
  describe / connect / load_branches / fetch_remote / list_origin_branches / compare /
  settings / release-sign_out，断言错误码 + 精确文案（逐字对照 desktop_backend.py）。
  离线搭建手法（方案 C，镜像 Python `SyntheticCheckoutTests` 的 `_fetch_output`
  包装器，test_desktop_backend.py:1405-1412）：origin 保持假 `https://github.com/...`
  URL（checkout 身份指纹含 origin URL，保持稳定才能通过 `_check_checkout`），但
  **不**把 insteadOf 写进仓库配置（持久配置会连同 `get-url` 一起改写 → connect 的
  `repository_from_remote` 失败）；改经 `with_git_binary` 注入一个假 git 包装脚本，
  仅对 `fetch`/`ls-remote` 子命令 **per-command** 前置
  `-c url.<本地 bare file URI>.insteadOf=<假 URL>` 再转交真 git，其余子命令原样透传。
  于是 `get-url` 仍返回假 GitHub URL（connect 通过、身份稳定），fetch/ls-remote 被
  重定向到本地 bare（离线成功）。API 经 `github::testing::FakeTransport`、凭据经
  `secure::credentials::MemoryStore`、偏好文件指向临时目录。全程无网络、无真实
  GitHub 写操作。
  - 受控偏离（环境相关）：Python 另设 `GIT_ALLOW_PROTOCOL=file` 禁网；但本机
    git 2.53.0 上该变量会把 file 传输静默阻断（ls-remote/fetch 返回空、退出码 0），
    故此处**不设**它。网络安全性由 insteadOf 全 URL 匹配（可靠重定向到 file://）+
    离线沙箱保证；若 insteadOf 失配，git 会尝试 github 并由离线环境快速失败。
- **新增 `crates/prtools-worker/tests/dispatch.rs`**（端到端 envelope 形态，与 crate 内
  单测分工：单测管字段校验，此处管 wire 形态）：not_found / invalid_request（非法
  JSON/UTF-8/非对象/缺 action）/ request_too_large / bool 严格性（含 null）/ tag
  作用域 / revalidate-reset / confirmed 严格 true / release-sign_out 响应形态 /
  envelope 编码-解码往返。
- 语义对齐说明（非偏离）：auto_saved 从平台存储读出的 token 同样记为 manual
  （desktop_backend.py:421-425 的 `supplied` 判定时序），backend 实现与 Python 一致，
  集成测试 `connect_auto_saved_uses_platform_store` 覆盖该语义。

## L5 进度（GUI 基础设施）

- **prtools-gui** 已搭建：`Cargo.toml`（eframe/egui 0.38.1 glow）+ workspace member。
- `src/ipc.rs`：移植 `DesktopBackendClient`（`desktop_client.py`）——`WorkerTransport`
  抽象 + `ProcessTransport` 真子进程；WSL 路由复用 `prtools_gitops::wsl`；尺寸门槛
  （request 按字符数、response 按 UTF-8 字节更保守口径）、错误 envelope 透传、
  `diag_log`（仅 action/outcome/duration）、28 动作封装、`windows_wsl_visible_path`、
  `load_settings` 的 `\\wsl.localhost\<distro>` 回写；`ClientError { code: String, message: String }`
  （GUI 专属 `wsl_backend_unavailable`/`backend_unavailable` 及 Python 透传的未知码不在
  proto 枚举内，不改共享契约）。
- `src/single_instance.rs`：移植 `single_instance.py`——Unix `flock(LOCK_EX|LOCK_NB)` +
  AF_UNIX `instance.activate`（0600），Windows `File::try_lock` + `127.0.0.1:0` 激活端点
  （按 design §3.7；Windows 分支未实机验证）。
- `src/main.rs`：单实例闸门（二启不建窗口、退出码 0）+ 占位 eframe App（1280×820，
  最小 1120×720，`Renderer::Glow`；激活回调发送 `ViewportCommand::Focus`）。
- 测试：`tests/ipc.rs` 11 个 + `tests/single_instance.rs` 7 个，全离线。workspace 合计
  **259 测试全绿**。
- 受控偏离（已核对）：（1）worker 改原生二进制 `prtools-worker(.exe)`，关闭顺序为
  关 stdin→轮询 2s→kill→关 stdout（Python 为 terminate/wait/kill）；（2）`mode` 日志
  标签 `RouteMode::Local/Wsl` 使 Windows 原生与 Unix 本地同为 `start:local`（仅日志
  标签差异）；（3）`load_branches(cached=false)` 缺 `branches` 键返回 `internal_error`
  （与 Python 日志结果一致）；（4）响应超限按字节口径截断（非 ASCII 更保守，与
  proto/worker 既有偏离同向）。
- 未验证：eframe 窗口真实渲染、Windows 单实例/激活分支、`cargo check --target
  x86_64-pc-windows-msvc`。

## L5 G1a 进度（外壳 / 连接 / 凭据 / Activity / 设置）

- `src/backend_api.rs`：`GuiBackend` trait（生产实现转调 `DesktopBackendClient`，
  测试用可记录 fake）+ `execute_job`（连接/工作区扫描/断开/设置/Activity/Fetch/
  Inspect 执行语义，对照 desktop_gui.py:788-831）。
- `src/app_state.rs`：headless `AppState` 状态机（无 egui/线程依赖）：导航页枚举与
  外壳常量、工作区扫描/回填、仓库选择自动连接与代际丢弃、连接/凭据优先级/回退/保存
  时机、凭据读/存警告单次+持久 Activity、Activity 合并/空态占位、Settings 保存、
  Sign out/丢失会话、Fetch/Inspect 状态。**状态与 Job/Intent 不保存 Token**（不实现
  Debug；token 不进日志/偏好/状态树）。
- `src/runtime.rs`：`BackendRuntime`（mpsc channel + 后台线程跑 `execute_job`，完成后
  `request_repaint`）。
- `src/ui/mod.rs`：egui 渲染（导航顺序 Workflow/Tags/Changes/PR/Commits/Activity、
  1280×820 / min 1120×720 / 侧栏 220、工作区/仓库列表、手动 PAT 密码框提交后清空、
  警告/状态/Activity/设置/Sign out；其余页占位）。
- `tests/g1a_flow.rs` 27 个 headless 测试；prtools-gui 合计 45 个，workspace **286
  测试全绿**（`cargo test --workspace`）。
- 已知占位/受控偏离：工作文件夹选择为「原生文件夹对话框（`rfd` 0.18）或文本输入
  手动路径」；工作区排序用 `to_lowercase()` 近似 Python casefold（对 `ß`/`ẞ` 等
  特殊 Unicode 名称与 casefold 排序不同）；窗口标题已对齐 Python 原文
  `"GitHub PR 小助手 · Desktop"`。

## L5 G1b 进度（分支选择 / compare / Changes / Commits / 构建体积）

- G1b 新增：Base/Source 可编辑选择器（过滤/建议/显式选择/前缀剥离/草稿恢复/
  自动保存+失败警告）、Compare+Inspect 流程、Changes 文件树（分组/目录折叠/合计/
  patch）、Commits 列表与详情、origin 分支刷新、fetch activity 展示；UI 侧在
  `src/ui/mod.rs` 有对应最小 egui 绑定。
- `tests/g1b_flow.rs` 20 个 headless 测试（镜像 Python test_desktop_gui.py:327/340/
  363/397/447/526/547/566/593/1412/1440/1477/1512/1563/1585/1611/1643/1677/3172 等）；
  prtools-gui 合计 65 个，workspace **306 测试全绿**。
- **空间优化（受控偏离）**：`Cargo.toml` 增加 `[profile.dev] debug = 0` 与
  `[profile.test] debug = 0`——egui/wgpu/vello 静态链接的测试二进制由 ~330MB 降到
  ~5MB（主程序 120MB）；代价是 panic 无完整 debug 信息（调试可临时改回 2）。
  `target` 体积会随重链接累积旧产物，可定期 `cargo clean -p prtools-gui` 或整
  `cargo clean` 回收（清理不影响源码/测试）。
  - **自动清理**：`scripts/clean-stale-build.sh [--dry-run] [--keep N]` 按 mtime
    清理 `target/debug/build/*/<hash>/` 中 323 个多哈希目录里的旧版本（每 crate
    保留最新 1 个哈希；清理后下次报错并重建该 crate 即可）。重建后执行一次；
    已把它接入 `tests/` 之外的手动流程，未改 cargo 调用方式（无自动 pre/post 钩子）。
- G1b UI 绑定仍为最小实现（`ui/mod.rs` 尚未接 compare 按钮/文件树/建议列表的全部
  交互）；后续切片处理。

## L5 G2 进度（PR 页 / 审核人 / 创建 PR）

- G2 新增：审核人搜索/Copilot 特殊审核人/已保存 reviewer 预填但未验证/搜索追加、
  PR 创建确认（未验证 reviewer 确认前校验、`reviewer_validation_failed`）、失败
  inline+错误对话框、成功保留链接（含后续 auth loss）、`create_disabled_reason`
  各分支逐字对齐、inspect 已有 PR 抑制重复创建；`backend_api.rs` 的
  `SearchReviewers`/`VerifyReviewers`/`CreatePullRequest` 与 PR 页 egui 正文。
- `tests/g2_flow.rs` 15 个 headless 测试（镜像 Python test_desktop_gui.py:458/474/
  496/627/645/678/691/738/752/3172 与 desktop_gui.py:3961-3986 等）；prtools-gui
  合计 80 个，workspace **321 测试全绿**。
- 已知：`single_instance` 的 `acquire_release_and_reacquire` 在并发跑多目标测试时
  曾偶发失败一次（单独/重复跑均通过），疑为单测试二进制内并行 + 端口/端点回收
  时序竞态，待后续加隔离（如串行或重试端口）。其余稳定。

## L5 G3 进度（Tags 页：状态机 + 测试；UI 待切片 4b）

- G3 按 5 个小切片完成（切片 1 地基 → 2 数据模型 → 3a 状态机 → 3b 渲染 →
  3c 弹窗/workflow 链接 → 4a 测试）：
  - `tag_state.rs`：`TagScope`/`TagScheduled`/`TagRow`/`TagDialog`/
    `TagWorkflowContext` 等类型；常量（`TAG_COMPUTING`、`REACHABLE_TAG_LIMIT=32`、
    `TAG_WORKFLOW_*`、`SAFE_SESSION_LOST_MESSAGES`）；纯函数
    （`allows_tag_creation`/`uses_pom_tag_suggestion` 转调 prtools-gitops、
    `fnmatch_casefold` 仅 `*`/`?`、`matches_branch_filter`）；`impl AppState`
    全量移植：refresh/load/preview/history/reachable 状态机、
    `render_branch_tags`（行/coverage/freshness/counts 逐字文案）、
    创建弹窗（online 核对/POM/内置/配置建议三分支）、创建成功/失败、
    Workflow 运行链接（found/not_found/failed/retry/URL）。
  - `app_state.rs`：9 个 `JobKind`/`JobOutcome` + `complete_job` 真实臂 +
    `drain_idle_jobs` 按 desktop_gui.py:4122-4153 重排；inflight 字段
    （preview/history/reachable 携带发起时捕获的 snapshot）。
- `tests/g3_flow.rs` **39 个** headless 测试（fake 覆写 8 个后端方法 +
  `run_jobs`/`pump` 显式排空，无定时器受控偏离），镜像 Python
  test_desktop_gui.py 的 Tag 相关测试（:795/:1256/:1328/:2369-2969/:3866-3926/
  :4032-4160/:4251-4533 等）。workspace **360 测试全绿**。
- 测试驱动修复的 src 缺陷（相对此前切片的偏差，均已验证）：
  1. `TagSuggested` 仅在 `tags_fresh` **显式 false** 时撤销新鲜度
     （Python `is False`；缺省 None 不触发）；
  2. 可达/历史查询的 snapshot 比较用**发起时捕获值**（存入 inflight），
     而非当前值——修复创建 Tag 后 revoke 导致的无限重查循环；
  3. `finish_branch_tag_load` 返回 `Option<Job>`（workflow 查找任务此前被
     丢弃）；`new_tag_workflow_context` 现在写回 `tag_workflow_lookup_context`；
  4. `_tag_workflow_files` 以 `repo_info.workflow_files` 为准；
  5. `drain_tag_jobs` 空闲时先 `resume_tag_request`（对齐 `_drain_events`）；
  6. `clear_tag_workflow_link` 同时清空链接文案；`{number}` 替换保留 `#`。
- 受控偏离：无 250ms/`after_idle` 定时器（`debounce` 忽略，由
  `drain_tag_jobs`/每帧驱动）；`render_branch_tags` 无 canvas 几何/滚动；
  workflow stale/has_more 快照恢复为 TODO G4。
- 待办（切片 4b）：`ui/mod.rs` Tags 页 egui 正文（过滤/搜索/关联 checkbox/
  行列表/创建按钮/弹窗/工作流链接面），随后全量回归与 WSL 冒烟。
- **切片 4b（UI）已完成**：`ui/mod.rs` Tags 页正文——控制行（Branch 筛选/搜索/
  刷新/查找其他可达 checkbox）、候选列表（只读展示）、行列表（ScrollArea +
  创建 Tag 链接）、结果条、Workflow 链接面（pending spinner/found 超链接/
  not_found+failed 重试按钮）、创建弹窗与错误对话框（egui 非模态 Window，
  对齐 PR 页做法）；每帧 `fire_tag_schedule` + `drain_tag_jobs`，任务经既有
  `job` 通道派发。G3 全部切片完成，workspace 360 测试全绿。

## L5 G4 进度（Workflow 页：切片 1a 列表状态机完成；1b/测试/UI 待做）

- 新增 `src/workflow_state.rs`（G4-1a，协调者实现——builder 连续空产出）：
  - 常量逐字（WORKFLOW_ENVIRONMENTS/STATUSES/SELECT_RUN/NO_MATCH/EMPTY、
    JOB_FAILURES/TERMINAL）；
  - `_workflow_job_groups`、时间解析（受控偏离：无 chrono/regex——手工 ISO
    形状校验 + Hinnant 民历算法，时间以 UTC 展示）；
  - 状态机：`queue_workflow_load`/`load_workflow_tags`/`workflow_tags_loaded`
    （preview 缓存、origin_branches、快照 notices、revoke 联动）/
    `workflow_load_failed`/`reset_workflow_view`/`mark_workflow_stale`/
    `invalidate_workflow_tag_dependencies`/`rebuild_workflow_environments`/
    环境与状态过滤/`project_workflow_rows`（产出 `workflow_row_views` +
    可见集合/排序/选中恢复）/`render_workflow_result`（多行文案逐字）/
    `workflow_selected`（四张详情卡片文案：运行摘要/环境审批/部署 Job/
    分支关联——懒加载字段留待 1b 填充）；
  - `JobKind::LoadWorkflowRuns`（携带 update_status，对齐 Python 事件载荷）/
    `WorkflowRunJobs`/`WorkflowRunApprovals`（complete_job 桩臂，切片 1b 实装）；
    `drain_idle_jobs` 增加 Workflow 页 pending 加载（explicit=revalidate）；
    `connected` deferred 分支接 preview+queue；非组合 Fetch/初始失败重试联动。
- 受控偏离：`workflow_detail_key`/`pending_workflow_detail` 以字符串 key +
  行 index 表达 Python 的对象身份 tuple；无定时器（detail 调度由 drain/帧驱动）。
- 待办（1b）：懒加载 jobs（WF-11 仅选中行）、审批授权/队列/结果校验、
  详情调度与 preview 复核（`_load_workflow_detail` 双阶段）、related 开关重试；
  之后 g4_flow 测试（~33 个 Python 测试镜像）与 UI。
- **界面重设计（对齐 Python 版布局，2026-12-25）**：`ui/mod.rs` 重排为 Python
  `desktop_gui.py` 的结构——顶部「工作文件夹 / Workspace」卡片；左侧 220px
  「Git 仓库 / Repositories」栏 + 右侧主区（标题/账号/断开 → 当前仓库卡片
  （含连接诊断弹窗）→ 远程分支卡片（Base/Source、比较、Fetch origin、
  刷新分支、计数与筛选提示）→ Notebook 页签 → 页面内容）；底部状态栏；
  浅色主题与 `#f2f5f8` 背景（main.rs 设置 `Visuals::light`）。
  - Workflow：头部「Workflow · 只读」+ 名称框 + 刷新/加载更多；列表 | 详情
    双栏（Tag/ref 列 + 失败红字）；Tags/Changes/PR/Commits 页按原版标题、
    卡片与操作行（PR 审核人卡片、保存/检查/核对并创建）；Activity 表头网格。
  - 受控偏离：Tk Treeview/Canvas → egui 列表/文本；模态对话框用居中 Window。
  - g4 两处测试夹具修正：preview 本地分支头与运行 sha 不匹配才进入阶段二
    关联查询（对齐 Python `_schedule_workflow_detail` 守卫），补展开断言。
- **界面按 Python Tk 版 1:1 复刻（2026-12-25 第二轮）**：用户反馈布局不一致，
  新增 `ui/theme.rs` 复刻 ttk `clam` 主题（背景 `#dcdad5`、白底字段、深灰选中、
  细边框方角按钮、LabelFrame 缺口标题、Notebook 连通页签、Treeview 表头/行、
  `Accent.TButton` 蓝底 `#0969da`、强调色与行高 24-26px）；`ui/mod.rs` 全部页面
  改用主题控件重写：
  - 仓库栏 Treeview 白底树、右侧主区完整保留标题/当前仓库/远程分支/页签/状态栏；
  - Workflow：列表 Treeview（5 列）+ 右侧「运行详情」LabelFrame（`#f2f5f8` 画布 +
    底部复选框/「在 GitHub 查看」按钮）+ 页脚结果文案；
  - Tags：`Branch 筛选`/`搜索 Tag` 行 + `查找其他可达` 复选框 + 列头画布
    （远程 Branch/关联 Tags/操作）+ 白底行与分隔线 + 候选 Listbox + 创建/错误弹窗；
  - Changes：`比较摘要` 卡片（副标题色 `#57606a`）+ 文件 Treeview（4 列）+
    等宽 patch 区（增/删/块背景着色 `#e6ffec/#ffebe9/#ddf4ff`）；
  - PR：`#f2f5f8` 滚动画布、标题/正文、审核人 LabelFrame（双 Listbox + 搜索/添加/移除）、
    右对齐操作行与蓝底主按钮；
  - Commits：上下列表 Treeview（Commit/时间/作者/标题）+ 下方详情等宽文本；
  - Activity：带表头 Treeview 与 ok/warning/error/started/skipped 状态色。
  - 字体：内嵌 Noto Sans CJK SC（OFL）确保跨平台中文显示；`main.rs` 改用
    `theme::apply_tk_style` + 10px 外边距。workspace 全量测试通过，已重建
    release 并更新 `dist/wsl/`。
  - **文案/主题细化（对齐 Python 原文）**：窗口标题改为 `GitHub PR 小助手 · Desktop`；
    `ui/fonts.rs` 集中字体配置（Windows 优先读取系统 `Segoe UI`/`Consolas`，缺失安静
    回退内嵌 Noto CJK）；主题字号按 Segoe UI 9/10/18pt 与 Consolas 10pt 对齐，
    Treeview 行高 26、表头高 26、`Accent.TButton` padding (12,6) 与 `#0550ae` 悬停；
    状态栏应用 `#f1f5f9`/`#334155` + padding (8,5)；移除 PR 页额外
    `PR 检查 / Inspection:` 调试文案、Tags 页重复 freshness 标签与 PR 额外 Dismiss
    按钮；补 Token 提示原文并统一对话框按钮文案/顺序；Tags 候选列表移至结果与
    Workflow 链接之后；新增 `tests/ui_parity.rs` 文案/主题/字体断言。

## L6 打包（WSL/Linux 包已落地；Windows 待 Windows 侧构建）

**2026-12-31 交付规则更新**：`dist/wsl` 为仅运行包。正式 WSL 交付包含 Rust workspace 源码、锁文件、字体与许可、打包脚本、三份用户文档、启动脚本及 GUI/worker。先构建两个 release 程序，再用 `bash scripts/package-wsl-source.sh dist/wsl-source` 组装到不存在的目录，按 `packaging/wsl/source-files.txt` 和 `check-release-tree.sh --kind wsl-source` 核查。不要直接对 Git 仓库执行打包脚本。排除旧 Python 应用、独立测试目录、测试证书、用户设置、日志和开发工具配置。正式目录独立管理；先备份、回滚和核对基线，再交付，不自动提交或推送。

- 新增 `packaging/wsl/`（`start-desktop.sh`、`README.md`、`gitignore`）与
  `scripts/build-wsl-package.sh`：构建 release 二进制并组装 `dist/wsl/`
  （`prtools-gui`、`prtools-worker`、`start-desktop.sh`、`README.md`、
  `docs/操作说明.md`、`.gitignore`）后自动执行边界核查。
- 新增 `scripts/check-release-tree.sh`：AC-N41 发布树白名单边界核查，支持
  `--kind wsl`（当前 WSL/Linux 包）与 `--kind full`（完整 Prtools 发布树，待
  Windows 侧产出 exe/启动脚本后使用）；检查必需文件、白名单目录、ELF/PE 形态、
  可执行权限、无 Python/Tk 探测逻辑、无凭据/私有路径/禁止文件。
- `prtools/docs/` 三件套（`功能需求与规则.md`、`接口文档.md`、`操作说明.md`）
  已按 AC-N43 同步为 Rust 版：运行环境与启动脚本、WSL exec 路由、worker 二进制与
  逐行 IPC（非 UTF-8 → `invalid_request`、80 个固定错误码）、rustls 信任库语义、
  `.preferences.json` 与 `desktop.log` 均位于可执行程序所在目录；日志只含脱敏阶段、数量、耗时与固定结果码，`cargo test --workspace` 测试入口；Windows exe
  与 macOS 明确标注未构建/未验证。
- 当前分支：`prtools-rust-release`（由 `prtools-rust` 切出；尚未 commit/push）。

## 窗口后端与分支下拉框（2026-12-30，mock 验证）

- Windows 原生入口为 `packaging/windows/start-desktop.cmd`，须与 `Prtools.exe` 和 `prtools-worker.exe` 一同交付。启动及访问 Windows 本地仓库不需要 WSL。Linux/WSL 包使用 `start-desktop.sh`。

- WSL 启动脚本 `packaging/wsl/start-desktop.sh` 放在两份可执行程序旁边；可从其他工作目录用带引号的完整路径启动。脚本分别提示程序缺失和无执行权限；双显示后端时保留显式的 `LIBGL_ALWAYS_SOFTWARE` 值。

- 用户反馈窗口缺少最小化/最大化、分支下拉框需参考 Python 版。根因：直接运行
  `target/debug/prtools-gui` 时继承 WSLg 的 `WAYLAND_DISPLAY=wayland-0`，winit 优先
  选择 Wayland，而 Python Tk 与 `start-desktop.sh` 都走 X11；WSLg 的 Wayland 路径
  会无窗口装饰/触发 weston 重启。`crates/prtools-gui/src/platform.rs` 新增
  `prepare_display_environment()`：当 `DISPLAY` 非空且存在 Wayland 变量时，在
  `eframe::run_native` 前清除 `WAYLAND_DISPLAY`/`WAYLAND_SOCKET`，并在未显式设置时
  设置 `LIBGL_ALWAYS_SOFTWARE=1`；纯 Wayland（无 `DISPLAY`）不受影响。已记入
  `prtools/docs/功能需求与规则.md` UI-01。
- 分支下拉框对齐 Python `ttk.Combobox`：`edit_combo` 的 `▾` 改为可点击箭头，新增
  `AppState::open_branch_dropdown`/`toggle_branch_dropdown`；输入框聚焦且列表关闭时
  Down/Up 也打开候选列表（当前已选分支高亮），选择仍走 `accept_branch_input` 并保存
  分支选择，输入过滤/7 行上限/Esc 行为保持原样。补充 UI-02 说明。
- 验证：`branch_dropdown.rs` 6 项通过（新增箭头点击、Down 打开两项）；mock worker
  下启动新二进制（继承 Wayland 环境变量）确认走 X11、窗口存在且带原生
  `MINBOX/MAXBOX/THICKFRAME` 标题栏；最大化后 X11 窗口从 1280×820 变为 1908×975
  且界面正确重绘。未执行 commit/push 或重建 `dist/`。

## Changes 页交换分支（Rust 版受控偏离，DIFF-03A）

- Base 是目标，Source 是来源。手动选择仍需按 Compare；点击两框之间的 `⇄` 则交换实际分支，切到 Changes 并自动比较。已 Fetch 时先保存选择，在线模式直接比较。
- 单面板按 `Source → Base` 标注拟合入方向，展示 GitHub `base...source` 的 PR 差异。交换后重新请求 `source...base`，文件列表可以不同。无文件变化且 Base 有独有提交时，面板提供同一交换入口。此操作不创建或合并 PR。
- 交换使旧比较、检查、审核人验证及待确认创建失效。自动文案随新比较生成，手改草稿仅在当前连接内按分支方向暂存。创建前核对来源、目标和 SHA。
- 离线回归：`branch_dropdown` 检查两个点击入口，`g1b_flow` 检查保存、比较、检查和草稿，后端 `integration` 检查两个方向的请求与非对称结果。

## Python 桌面版对照验收（2026-12-30，Linux 离线）

- Changes：按 DIFF-02 每个文件只计入分组一次，根目录文件同样计入。Python 参考实现的分组累加位于目录循环内，Rust 按规则修正。目录缩进只作用于名称列，文件数和增删列对齐表头。
- PR：对齐 Tk 的模态复核流程，长正文可滚动查看，操作按钮固定在滚动区外。分支计数与筛选提示保留间距；最小窗口优先缩小页签留白，必要时改用表格字号。
- 本轮 Python `test_desktop_gui`、`test_desktop_backend`、`test_desktop_client`、`test_github_api` 共 313 项通过、1 项 Windows 专用跳过。Rust workspace 436 项通过，Clippy 无警告。两端 worker 的 28 个动作名一致；动作名核对不覆盖所有参数、响应或异常分支。
- Xvfb 上用实际 Rust GUI 和 mock worker 检查 1280×820 与 1120×720，覆盖无文件变化、交换后查看嵌套文件、交换回来。PR 长正文使用 egui 合成渲染。连接、Tags、Workflow 以源码抽查和离线回归为主；未验证真实 GitHub 读写、原生 Windows 或 macOS。
