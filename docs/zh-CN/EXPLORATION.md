# GitHub PR Desk 实现说明

本文记录保留的旧版网页实现，不代表当前桌面启动方式。桌面入口请参阅 README。

当前支持的工作流是由 loopback-only Python 服务提供支持的本地网页。启动器打印的浏览器启动码与 GitHub Device Flow 临时用户码不同。后端持有 GitHub token 和 device code；前端只在 JavaScript 内存中保留同源 CSRF 值，并在授权期间临时显示用户码。

网页客户端使用 `server.py` 中版本化的 `/api/v1/` action contract。它分页加载当前账户可访问仓库和远程分支，比较远程 refs，并使用 DOM `textContent` 安全显示 GitHub 响应文本。文件差异直接来自原始比较结果，使展示内容与比较 revision 对应。检查和创建是不同操作；创建请求携带比较 revision、检查 revision 和一次性 attempt ID。写入结果不确定时不会自动重试。

已保存草稿属于本地应用偏好，并不代表已验证的账户状态。仓库和分支会针对当前账户重新验证；已保存审核人必须先由该仓库的可分配审核人搜索返回，才能用于后续操作。草稿不包含授权值。

页面只通过同源 `BroadcastChannel` 在同一浏览器配置文件中仍打开的标签页之间以内存方式交接 CSRF 值，并通知会话 generation 变化。不会使用 local/session storage、IndexedDB 或持久化 cookie 保存授权材料。如果一次性启动码已消费且所有已连接标签页都关闭，需要重启服务建立新会话。

## 验证边界

前端检查离线运行，使用合成账户、仓库、分支、差异、审核人及 PR 数据。测试中的后端 GitHub 请求均使用 mock。本次实现没有执行真实授权、读取真实配置、创建 PR 或请求审核人。实际 GitHub App Device Flow 和仓库权限尚未验证。
