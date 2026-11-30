# 协调记录：Markdown 双语整理

## 澄清后的重评

- **2026-11-20 13:56 +08:00 — 输入 / Input:** 用户明确要求将全部仓库 Markdown 拆分为独立中文、英文文档，而非在同一文件中并列双语；仅授权协调与设计，不授权应用代码或文档对的实施。无 Jira key。
- **需求交接与结果 / Requirements handoff and result:** 已将原始澄清、变更目录和无 Jira key 的信息交给 `requirement-scout`。其创建 `requirements.md`，记录 15 组文档的 `.zh-CN.md` 映射建议、BE/FE 所有权及可测试验收标准，并指出旧设计与评审假设冲突。其盘点认为该文件创建前有 14 份 Markdown，创建后 15 份；与旧记录的数量及文件存在情况不一致，须以实施前实际清单核实。
- **设计交接与结果 / Design handoff and result:** 已将需求及用户边界交给 `solution-scout` 以 DESIGN 模式评估。更新后的 `design.md` 保留现有英文路径，将中文副本命名为 `.zh-CN.md`；BE 负责 11 组、FE 负责四个 agent 文档组，所有权不重叠。设计**未获批准，状态为 `BLOCKED — NOT APPROVED FOR IMPLEMENTATION`**。旧 `BMD-001` 被视为基于已废弃版式、需新一轮评审重新检查的历史发现，不标记为已修复。
- **阻塞事项 / Blocker:** 尚无仓库证据确定托管工具是否会将 `.github/agents/` 或 `skill/` 中 `.zh-CN.md` 副本加载为活动指令。实施前须取得权威加载规则及可验证检查，或修改需求与映射，将译文移至可证明不参与加载的位置。不得在解决前实施这些副本。
- **分配与范围 / Assignment and scope:** 按用户本次限定，未派发 BE/FE builder，也未开始实施。待阻塞解除并获批设计后，再依设计分别派发不重叠的 BE/FE 文档任务。
- **验证及工作区状态 / Validation and worktree state:** 本轮未运行应用测试，也未执行 Git 状态/差异检查；可用执行环境未能提供该检查。因此无法确认工作区基线或独立验证文件清单，实施前必须核验并保留所有现有编辑。未提交、推送、发布、创建 PR 或修改 Jira。
- **当前状态 / Current status:** 需求已记录；建议映射与分工已定义；设计及实施均因加载器兼容性决策而暂停。旧日志中关于同文件双语格式、实施和评审待办的记录仅作为先前阶段记录，不能视为本次澄清后的授权或完成状态。

## 用户确认映射后的更新

- **2026-11-20 14:04 +08:00 — 输入与范围 / Input and scope:** 用户确认所有仓库维护的 Markdown 均拆分为独立英文与中文文档；保留每个英文原路径，中文文件统一映射至 `docs/zh-CN/<原始相对路径>`，包括当前变更记录。该决定解决此前的发现根目录阻塞。无 Jira key；沿用 `docs/changes/bilingual-markdown-docs/`。用户授权按获批设计实施；本轮限定为仅更新需求、设计和协调记录，因此尚未执行文档实施或修改应用代码。
- **需求交接与结果 / Requirements handoff and result:** 已将原始确认、无 key 和变更目录交给 `requirement-scout`。其更新 `requirements.md`，记录确认映射、验收标准和实施所有权。仓库清点为 **15 个逻辑文档 / 15 对 / 30 个最终路径**；清单包括两个根文档、一个 skill、四个 agent 文件，以及两个变更目录各四份记录（当前需求、设计、评审、协调日志）。没有 `docs/zh-CN/` 副本。最终复核清单列于 `requirements.md` 和 `design.md`。
- **设计交接与结果 / Design handoff and result:** 已将更新后的需求交给 `solution-scout`，以 DESIGN 模式更新 `design.md`。设计批准并授权文档实施：**BE 独占 11 对（README、EXPLORATION、skill 文档及两个变更目录的全部记录）；FE 独占四对 `.github/agents/*.agent.md` 文件**。每对只有一个所有者，不得编辑对方路径；BE 负责清单、共享链接契约及最终整合。
- **接口、决策与检查 / Contract, decisions, and checks:** 每个源保持现有英文路径，中文副本严格镜像至 `docs/zh-CN/`；活动英文 frontmatter、命令、代码、路径、标识符、URL、历史事实和授权边界须保留。获批检查包括：精确清单及一一映射（15 对/30 路径）、语言完整性和语义一致性、字面内容及 frontmatter 比对、双语链接与锚点、README 流程/安全内容对应、所有权和最终空白检查（`git diff --check` 不涵盖未跟踪文件，须另行检查）。应用测试不适用；不声称未运行的检查已通过。
- **评审历史 / Review history:** `review.md` 未修改。旧 `BMD-001` 是按已废弃的同文件双语验收标准提出的 README 英文段落/重复内容发现；其旧格式评审状态为**已被取代，非已修复**。实施后须依新标准另开评审，不得把旧发现记为已修复。
- **验证与工作区 / Verification and worktree:** 已阅读本变更的需求、设计、协调日志和旧评审；只读 Markdown 清点确认上述 15 个路径。用户报告的基线为：`EXPLORATION.md`、`README.md`、`gui.py`、`server.py`、`SKILL.md`、`test_branches.py`、`test_gui.py` 有跟踪修改，`.github/`、`.idea/`、`docs/` 为未跟踪内容。指定的一次性 `safe.directory` Git 状态查询未能执行，故该状态仅记录为用户提供的信息，未能独立验证；不得重置、暂存或覆盖这些改动。未运行应用测试，未检查实施结果。
- **实施状态 / Implementation status:** 实施已由需求与设计授权，且分工与检查已明确；遵照本次“仅更新需求/设计/协调记录”的范围，尚未派发 BE/FE 实施任务，未创建中文副本。没有 Jira 操作、提交、推送、发布或 PR 操作。下一步如获准实施，应分别派发上述两个互不重叠的 builder 车道，按设计记录完成检查后再交由 `solution-scout` 进行新一轮 REVIEW。
