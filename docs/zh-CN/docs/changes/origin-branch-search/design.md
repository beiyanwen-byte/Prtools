# 设计：桌面端仅搜索 Origin 分支

## 摘要

将桌面应用 base 和 head 的**搜索结果**限制为缓存的 `refs/remotes/origin/*` refs。保留后端分支列表响应中的本地 refs，以及 GUI 完整的 ref-to-label 映射，以便现有本地比较和显式 ref 解析仍可在搜索之外继续工作。不要更改旧版网页界面或桌面端/后端分支列表契约。

搜索是本地只读操作：不得执行 fetch 或 push。现有显式**刷新远端 / Fetch**操作仍是唯一会 fetch `origin` 的分支列表路径；PR 就绪检查继续阻止从未推送的提交创建 PR。

## 行为与契约

- 两个桌面搜索框使用相同的仅 origin 候选集。
- 使用现有的 `origin/<branch>` 标签显示选项，并将每个选项映射到准确的 `refs/remotes/origin/<branch>` ref。同名本地 ref 不是搜索选项，也不得替代或重复 origin 选项。
- 保留现有匹配行为：不区分大小写的子串匹配和通配符匹配，包括匹配未限定查询中的分支部分。`local/...` 限定范围的搜索不返回选项；`origin/...` 限定范围的搜索匹配显示的 origin 标签。
- 没有匹配的缓存 origin ref 时，结果集为空。绝不以仅本地 ref 替代。每个搜索旁显示的计数基于 origin 候选项，而不是所有 refs。
- 将完整 label/ref 映射及本地 ref 选择/解析行为与搜索候选集分开。现有当前/已保存本地 refs 仍可为本地比较而解析；这不会将本地 refs 加入搜索结果，也不会改变 PR 资格。
- 保持 `branches` 操作响应不变：`branches` 仍是并集，包含原有的 `local`、`remote`、`current`、`repo` 和 `cached` 字段。`remote` 仍表示缓存的 `origin` 分支；不添加其他远程。无需更改 endpoint、payload 或错误代码。
- 保留仓库/Git 错误的当前失败行为。空 origin 列表是有效的空搜索，不表示应回退到本地 refs。现有刷新错误仍是刷新错误，不会静默变成搜索结果。
- 保持 `index.html`、`app.js` 和旧版网页表单/API 行为不变。

## 所有权与文件

| 所有者 | 文件 | 符号 / 范围 |
|---|---|---|
| FE | `gui.py` | `branch_labels`、`matching_branch_labels`、`App.add_branch_search`（两个搜索框的候选筛选和计数），以及 `App.loaded_branches`（保留完整 ref 映射和当前本地 ref 解析）。 |
| FE | `test_gui.py` | 在环境支持时，对两个搜索框、origin 标签、空/仅本地行为、同名 refs、匹配行为及保留本地 ref 解析执行 Windows GUI smoke 断言。 |
| BE | `server.py` | 不预期更改应用。`branch_list`、`branch_refs`、`resolve_branch`、`context` 和 `desktop_action` 是契约/不变量边界：保留缓存 origin 枚举、本地 refs、显式选择 ref 解析以及仅在刷新时 fetch 的行为。 |
| BE | `test_branches.py` | 有针对性的契约回归断言：分支响应仍包含本地和缓存 origin refs，且显式本地 ref 解析仍可用。 |
| FE | `app.js`、`index.html` | 不做更改；明确保留旧版界面。 |

`server.py` 是共享后端边界，由一名 BE 负责人拥有；`gui.py` 和 Tk smoke test 各由一名 FE 负责人拥有。未变更的分支列表响应是 BE/FE 集成契约。无需让共享应用文件由多人同时负责，也不需要迁移契约。

## 执行顺序

1. BE 负责人使用 `test_branches.py` 确认/锁定现有 `branches` payload 和本地 ref 解析不变量；不得更改响应结构或 fetch 语义。
2. FE 负责人在内部映射中保留所有 refs，但为两个搜索控件及其计数派生仅 origin 候选集。
3. FE 负责人根据最终契约添加/更新 GUI smoke 覆盖。集成测试依赖第 1 步未变更的 payload 和第 2 步的筛选。

## 兼容性与边界情况

- `refs/heads` 和 `refs/remotes/origin` 中存在同名分支时，搜索选项中只出现 `origin/<name>`，并解析到远程 ref。
- 仅本地分支：从两个搜索候选列表中排除，但其 ref 仍在内部表示，以支持现有本地比较/解析。
- 没有缓存的 `origin` refs 或没有匹配的缓存 `origin` ref：两个搜索都不返回分支选项；不得自动 fetch 或回退到本地。
- 对 origin refs，通配符、大小写折叠、包含斜线的分支名和普通子串搜索均保留现有语义。
- 显式刷新继续通过现有操作 fetch `origin`；普通加载/搜索使用缓存 refs。本设计不得新增隐式运行 `git fetch` 或执行 `git push` 的代码路径。
- 现有 create/inspect 验证仍具有决定性：UI 搜索变更既不声称未推送提交已在 GitHub 上，也不削弱 `not_pushed` / base 就绪检查。
- 旧版网页表单仍由手动输入的 base 和当前分支 head 组成，不增加分支搜索控件或改变其行为。

## 验证计划

1. 运行针对性的分支测试（`python -m unittest test_branches`），并验证响应兼容性、同名 refs 和本地 ref 解析。
2. 在受支持的 Windows/WSL 环境中运行 Windows Tk GUI smoke test（`python test_gui.py`）。验证 base 和 head 搜索选项均只包含 `origin/` 标签；仅本地及本地重复选项均被排除；子串、不区分大小写和通配符查询有效；空匹配保持为空；现有已选本地 refs 仍可为本地比较解析。
3. 运行完整 Python 测试套件（`python -m unittest discover`），并确认没有旧版网页/API 回归。
4. 检查 diff，确认 `app.js`/`index.html` 未变更，搜索没有引入 fetch/push 操作；显式刷新和现有 PR 就绪检查保持不变。

## 验收标准追踪

| 需求 | 设计响应 / 验证 |
|---|---|
| AC1–3：两个搜索只显示缓存 origin refs；排除仅本地 refs 和本地同名项，并清楚标明 origin 身份 | 两个控件均按 `origin/<branch>` 标签筛选；运行 GUI smoke test。 |
| AC4：不区分大小写的子串和通配符匹配 | 在 origin 候选项上保留 `matching_branch_labels` 匹配语义；执行针对性 GUI 断言。 |
| AC5：无匹配时不返回分支结果，而不是回退到本地 | 保留空候选列表；使用仅本地分支和无匹配远程的情形测试。 |
| AC6：不 push、不暗示本地提交已在 GitHub；就绪检查保持不变 | 不添加 push 路径或更改就绪检查；通过后端契约/测试及 diff 检查验证。显式刷新仅可按现有行为 fetch。 |
| AC7：旧版网页界面保持不变 | 不编辑 `app.js` 或 `index.html`；运行完整 Python 测试并检查 diff。 |
