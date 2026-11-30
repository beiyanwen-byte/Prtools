# 需求：将英文与简体中文 Markdown 文档分开

## 输入与问题

**输入：** 用户要求将所有仓库维护的 Markdown 拆分为独立的英文文档和中文文档，而不是在同一文件中包含两种语言。用户明确确认，所有中文副本必须放在 `docs/zh-CN/` 下，并镜像每个原始相对路径，以便翻译后的 agent 和 skill 文档不位于其活动发现根目录中。未提供 Jira key 或 URL；未查询或编辑 Jira。

此确认映射取代此前关于 `.zh-CN.md` 命名的提议及相关发现阻塞项。此需求文档授权按下述范围、所有权和检查实施。早先互相冲突的记录属于历史信息，不得覆盖本次已确认决定。后续协调记录也记录了获批设计和实施授权；此前的评审历史保持不变。

## 仓库基线与当前行为

在新增本需求文件之前，当前仓库有 14 个 Markdown 文件。这些文件均为维护中的用户、操作、skill、agent 或变更记录文档；清单中未发现生成文件或 vendored Markdown。清点包括隐藏的 `.github/agents/` 文件。当前 `.gitignore` 不排除 Markdown 文件。

这 14 个文件是：

- `README.md`
- `EXPLORATION.md`
- `skill/github-pr-tool/SKILL.md`
- `.github/agents/coordinator.agent.md`
- `.github/agents/builder.agent.md`
- `.github/agents/requirement-scout.agent.md`
- `.github/agents/solution-scout.agent.md`
- `docs/changes/origin-branch-search/requirements.md`
- `docs/changes/origin-branch-search/design.md`
- `docs/changes/origin-branch-search/review.md`
- `docs/changes/origin-branch-search/coordinate-log.md`
- `docs/changes/bilingual-markdown-docs/design.md`
- `docs/changes/bilingual-markdown-docs/review.md`
- `docs/changes/bilingual-markdown-docs/coordinate-log.md`

在检查的变更目录中，`docs/changes/bilingual-markdown-docs/requirements.md` 尚不存在；本文件是第 15 个逻辑文档。这也纠正了记录中不一致的数量：旧设计假定包含 requirements 共 15 个文件，协调日志写 13 个，评审写创建 requirements 前有 14 个且声称该文件已存在。实际清点结果是新增本文件前 14 个，新增后 15 个。

## 预期行为与已确认映射

每个逻辑 Markdown 文档都由两个独立文件组成：完整英文文档保留在现有路径；完整简体中文文档放在 `docs/zh-CN/` 下并保留原始相对路径和文件名。例如，英文入口仍为 `README.md`，对应 `docs/zh-CN/README.md`；`skill/github-pr-tool/SKILL.md` 对应 `docs/zh-CN/skill/github-pr-tool/SKILL.md`；`.github/agents/coordinator.agent.md` 对应 `docs/zh-CN/.github/agents/coordinator.agent.md`。不要重命名或删除现有英文路径，不要保留同文件双语的第三个版本，也不要把中文副本放在源文件旁边。

中文根目录是唯一的镜像树，也包括 agent/skill 文档，因此译文不放在活动发现根目录 `.github/agents/` 或 `skill/` 中。当前清单有 15 个逻辑文档，包括所有当前变更记录和本需求文件；目标是 15 个英文路径加 15 个映射后的中文路径。

| 保留的英文源文件（现有路径） | `docs/zh-CN/` 下的中文文档 | 所有者 |
|---|---|---|
| `README.md` | `docs/zh-CN/README.md` | BE |
| `EXPLORATION.md` | `docs/zh-CN/EXPLORATION.md` | BE |
| `skill/github-pr-tool/SKILL.md` | `docs/zh-CN/skill/github-pr-tool/SKILL.md` | BE |
| `.github/agents/coordinator.agent.md` | `docs/zh-CN/.github/agents/coordinator.agent.md` | FE |
| `.github/agents/builder.agent.md` | `docs/zh-CN/.github/agents/builder.agent.md` | FE |
| `.github/agents/requirement-scout.agent.md` | `docs/zh-CN/.github/agents/requirement-scout.agent.md` | FE |
| `.github/agents/solution-scout.agent.md` | `docs/zh-CN/.github/agents/solution-scout.agent.md` | FE |
| `docs/changes/origin-branch-search/requirements.md` | `docs/zh-CN/docs/changes/origin-branch-search/requirements.md` | BE |
| `docs/changes/origin-branch-search/design.md` | `docs/zh-CN/docs/changes/origin-branch-search/design.md` | BE |
| `docs/changes/origin-branch-search/review.md` | `docs/zh-CN/docs/changes/origin-branch-search/review.md` | BE |
| `docs/changes/origin-branch-search/coordinate-log.md` | `docs/zh-CN/docs/changes/origin-branch-search/coordinate-log.md` | BE |
| `docs/changes/bilingual-markdown-docs/requirements.md` | `docs/zh-CN/docs/changes/bilingual-markdown-docs/requirements.md` | BE |
| `docs/changes/bilingual-markdown-docs/design.md` | `docs/zh-CN/docs/changes/bilingual-markdown-docs/design.md` | BE |
| `docs/changes/bilingual-markdown-docs/review.md` | `docs/zh-CN/docs/changes/bilingual-markdown-docs/review.md` | BE |
| `docs/changes/bilingual-markdown-docs/coordinate-log.md` | `docs/zh-CN/docs/changes/bilingual-markdown-docs/coordinate-log.md` | BE |

BE 负责 11 组逻辑文档（22 个路径），包括所有仓库及变更记录整合。FE 负责四组 agent 文档（8 个路径）。每组的英文源文件和中文副本由同一所有者负责。BE 独占四份本双语变更记录及最终的仓库级对账；FE 向 BE 报告验证结果及未解决问题，不编辑 BE 所属文档。

## 对此前需求和记录的影响

- 以这里的镜像根目录映射取代所有早先的同文件双语或相邻 `.zh-CN.md` 提议；这些提议已被用户确认的映射取代。
- 保留旧有语义、事实、字面文本、产品流程、安全及兼容性要求，但要逐组验证英文与中文文档是否等义。
- 清点与验证数量更新为 15 个逻辑文档、30 个输出路径，包括隐藏 agent 文档及本需求文件。
- 保留代码、命令、标识符、路径、URL、观察到的事实、日期、状态、确定性、历史发现和授权边界。完整译文需要包含字面示例时，原样保留这些字面内容。
- 保留链接和锚点。检查应链接到对应语言文档的路径引用；不得悄悄更改链接目标或语义目的地。
- 每个现有源路径继续作为英文文档。保留机器可读元数据及活动 agent/skill 入口；翻译后的 agent/skill 文件仅放在镜像根目录 `docs/zh-CN/` 下。
- 旧评审中的 `BMD-001` 是按已废弃的同文件双语验收标准提出的，针对 README 中仅英文/重复的段落。保留其历史文本和结论；该旧格式状态应视为**已被取代，非已修复**，而不是已完成修复。按本验收标准重新评审实际的分文件结果。
- BE 负责 11 组逻辑文档，FE 负责四组 agent 文档，两者所有权不重叠。早先关于同文件格式的转换指令和清单均已被取代。

## 范围

**范围内：** 表中列出的 15 个逻辑文档及其 15 个中文副本，包括当前 `requirements.md`；逐组验证语言完整性和语义等价；保留所有英文路径；检查链接、锚点、元数据、agent/skill 兼容性和跨文档事实一致性。

**范围外：** 应用代码、产品行为、API、命令、Git 工作流、在线 GitHub 操作、Jira 编辑，以及事实或历史状态变更。本需求任务不授权编辑 `design.md`、`coordinate-log.md` 或 `review.md`。

## 可测试验收标准

1. **完整清单及精确映射：** 表中的每个当前英文路径继续存在，并且在 `docs/zh-CN/<原始相对路径>` 下恰有一个中文对应文件。最终集合为 15 组文档 / 30 个 Markdown 路径，包括当前全部四份变更记录、本需求文件及隐藏的 `.github/agents/` 文件。源文件旁边不得有中文副本。实施前或实施期间若发现额外维护中的 Markdown，必须先按同一规则映射到此根目录，再判定完成；排除生成文件或 vendored 文件须有证据。
2. **文档语言分离：** 每个英文路径包含完整英文文档，不含中文翻译散文；对应文件包含完整的简体中文文档，不含英文散文。任何一个文件都不得以双语配对章节替代两个独立文件。
3. **逐组语义等价：** 标题、指令、列表、表格、备注、引文、事实、日期、状态、结果、限制和确定性在两种语言中含义一致。不得遗漏源内容或擅自添加信息。
4. **字面文本和机器可读内容保留：** 现有命令、代码、标识符、路径、URL、日志、字面 UI 标签和示例必须保持准确。活动英文 frontmatter 及 agent/skill 入口保持不变并能按原样解析。译文 agent/skill 文件只能位于 `docs/zh-CN/`，不能位于活动发现根目录。适用的元数据须解析，并与修改前基线比对。
5. **兼容性与导航：** 所有英文源路径继续可用，尤其是 `README.md`。检查两种语言文档中的链接和锚点；中文文档中指向维护中的 Markdown 的链接，在适当情况下应指向对应镜像，且不得改动外部 URL、字面命令路径或语义目的地。
6. **README 流程和安全内容等价：** 两份 README 都准确区分桌面端、旧版网页、本地 Git 和在线 GitHub 流程，并保留凭据处理、权限、build/commit/push/merge 限制、授权要求和验证限制。
7. **所有权分离与交接：** BE 只编辑其 11 组映射文档并负责共享整合；FE 只编辑其四组映射 agent 文档。每组只有一个所有者。FE 向 BE 报告逐组等价性、frontmatter/字面文本保留、链接检查及未解决问题。BE 对全部 30 个路径进行对账；任何一方都不编辑另一方的文档。
8. **验证记录：** 记录清点及镜像路径检查、逐组完整性/语义检查、字面内容和元数据检查、链接/锚点检查、空白检查（包括新增文件）以及不可用的基线或工具。条件允许时运行 `git diff --check`，并单独检查未跟踪的新文件，因为该命令不涵盖这些文件。不得声称未运行的检查已通过。应用文件不在范围内，因此不要求应用测试。

## 约束、假设与未知事项

- 保留所有现有工作区编辑；不得 reset、覆盖或把无关编辑并入本次工作。
- 已确认的映射保留现有英文路径，包括 GitHub `README.md` 入口，并将所有中文副本放在用户指定根目录下。当前检查未发现已有的 `docs/zh-CN/` 译文。
- 未提供 Jira 信息，因此未查询 Jira 或修改 Jira issue。
- 将中文副本统一放在该根目录，解决了此前关于把中文 agent/skill 文档放入活动发现根目录的顾虑。无需再假定托管加载器行为来决定或批准映射。
- 现有设计和协调记录仍可能描述此前的布局。本需求更新不修改它们；实施必须遵循本次确认的映射，不得将冲突的历史状态视为阻塞。

## 就绪状态

**需求状态：就绪——已授权实施。** 用户确认的根目录映射、15 组清单、BE/FE 分工及可测试检查均已明确。仅实施上述文档范围，保留无关工作，不修改应用文件。此前的同文件格式和发现根目录阻塞均已被取代。
