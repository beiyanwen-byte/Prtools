---
name: github-pr-tool
description: 当用户需要比较 GitHub 分支、检查拉取请求、管理 Tag 或查看 Workflow 部署结果时，使用桌面 PR 工具。
---

# GitHub PR Desk

Windows 桌面启动器为 `start-desktop.cmd`；应用代码位于 `app/`，离线测试位于 `tests/`。运行条件、Token 权限和本地隐私说明参见 `docs/操作说明.md`。

## 安全流程

1. 选择工作文件夹和仓库，使用相应环境的 Git credential helper 或桌面 Token 输入框；不要在聊天中索取或输出凭据。
2. 选择已 Fetch 的远程 Base、Source 并检查比较结果。工具按仓库记住分支选择。
3. 检查是否已有 PR，重新验证审核人，再向用户展示确认信息。
4. 只有用户明确批准具体操作后才能创建 PR、请求审核人或创建 Tag。写入结果不确定时不要自动重试。
5. Workflow 信息为只读；Job 成功只代表历史运行结果，关联分支不能证明 Tag 的创建来源。
6. 使用 `python -B -m unittest discover -s tests -t .` 运行离线测试；不得用真实 PR、Tag 或部署做测试。

不得提交本地偏好、凭据、日志或机器特有文件。
