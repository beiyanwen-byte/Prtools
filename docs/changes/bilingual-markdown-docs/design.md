# Design: Separate English and Chinese Markdown Documents

## Status and decision

**APPROVED — IMPLEMENTATION AUTHORIZED.**

This design implements the user-confirmed requirement in `requirements.md`: retain every existing English Markdown path and create its complete Simplified Chinese counterpart at `docs/zh-CN/<original-relative-path>`. All Chinese copies, including translated agent and skill documents and change records, are below `docs/zh-CN/`; none are placed in active `.github/agents/` or `skill/` discovery roots. The prior `.zh-CN.md` proposal and the associated discovery blocker are superseded.

The scope is documentation-only. Do not modify application code or behavior, APIs, commands, Git/GitHub workflows, Jira state, or historical facts/statuses. Preserve all existing user edits. Implementation is authorized for the exact inventory and ownership below; if another maintained Markdown document is found, BE must map and assign it under the same rule before declaring completion.

The prior review round in `review.md` is historical and remains unchanged. Its `BMD-001` was raised under the superseded same-file bilingual acceptance criteria for an English-only/duplicated README paragraph. Treat that old-format status as **superseded, not fixed**; do not rewrite the historical finding or imply it was fixed. Reassess the actual separate-file implementation under the approved criteria in a new review round.

## Behavior and path contract

Each logical document consists of two separate complete files:

1. The existing path remains the English document, without renaming or deletion.
2. Its complete Simplified Chinese document is written under `docs/zh-CN/` with the source-relative path and filename preserved.

For example, `README.md` remains the English landing document and maps to `docs/zh-CN/README.md`; `.github/agents/coordinator.agent.md` maps to `docs/zh-CN/.github/agents/coordinator.agent.md`. Do not put translated copies beside sources, create mixed-language or `.en.md` alternatives, or add any other output format.

Each pair must convey equivalent complete content: headings, instructions, lists, tables, quotations, facts, dates, status, certainty, limitations, and historical outcomes. English files contain English prose; Chinese copies contain Simplified Chinese prose. Retain language-independent literal material exactly where required, including code, commands, identifiers, paths, URLs, logs, examples, and literal UI labels. Do not add, remove, or alter product behavior, credentials guidance, permissions, authorization boundaries, or claims.

### Exact source-to-copy inventory

The inspected repository inventory contains 15 maintained logical Markdown documents, including all current change records and this change's `requirements.md`. The target is exactly 15 English paths plus 15 Chinese paths: **15 pairs / 30 Markdown paths**.

| # | English source (retained) | Chinese copy | Sole owner |
|---:|---|---|---|
| 1 | `README.md` | `docs/zh-CN/README.md` | BE |
| 2 | `EXPLORATION.md` | `docs/zh-CN/EXPLORATION.md` | BE |
| 3 | `skill/github-pr-tool/SKILL.md` | `docs/zh-CN/skill/github-pr-tool/SKILL.md` | BE |
| 4 | `.github/agents/coordinator.agent.md` | `docs/zh-CN/.github/agents/coordinator.agent.md` | FE |
| 5 | `.github/agents/builder.agent.md` | `docs/zh-CN/.github/agents/builder.agent.md` | FE |
| 6 | `.github/agents/requirement-scout.agent.md` | `docs/zh-CN/.github/agents/requirement-scout.agent.md` | FE |
| 7 | `.github/agents/solution-scout.agent.md` | `docs/zh-CN/.github/agents/solution-scout.agent.md` | FE |
| 8 | `docs/changes/origin-branch-search/requirements.md` | `docs/zh-CN/docs/changes/origin-branch-search/requirements.md` | BE |
| 9 | `docs/changes/origin-branch-search/design.md` | `docs/zh-CN/docs/changes/origin-branch-search/design.md` | BE |
| 10 | `docs/changes/origin-branch-search/review.md` | `docs/zh-CN/docs/changes/origin-branch-search/review.md` | BE |
| 11 | `docs/changes/origin-branch-search/coordinate-log.md` | `docs/zh-CN/docs/changes/origin-branch-search/coordinate-log.md` | BE |
| 12 | `docs/changes/bilingual-markdown-docs/requirements.md` | `docs/zh-CN/docs/changes/bilingual-markdown-docs/requirements.md` | BE |
| 13 | `docs/changes/bilingual-markdown-docs/design.md` | `docs/zh-CN/docs/changes/bilingual-markdown-docs/design.md` | BE |
| 14 | `docs/changes/bilingual-markdown-docs/review.md` | `docs/zh-CN/docs/changes/bilingual-markdown-docs/review.md` | BE |
| 15 | `docs/changes/bilingual-markdown-docs/coordinate-log.md` | `docs/zh-CN/docs/changes/bilingual-markdown-docs/coordinate-log.md` | BE |

BE owns 11 pairs (22 paths): rows 1–3 and 8–15. FE owns exactly four agent-document pairs (8 paths): rows 4–7. The source and its copy are one indivisible ownership unit.

## Shared documentation contract, compatibility, and error states

- **Navigation:** Preserve all existing English destinations, especially `README.md`. In a Chinese copy, internal links to maintained Markdown should target the corresponding `docs/zh-CN/` copy where appropriate. Preserve external URLs, literal command/configuration paths, and semantic destinations. Check anchors after translation; do not silently redirect to an unrelated section.
- **Machine-readable metadata:** Preserve active English frontmatter and its values exactly, and verify it still parses. Chinese copies live only under `docs/zh-CN/`, outside active agent/skill discovery roots. Translate relevant explanatory prose, but do not alter active metadata or create active translated definitions.
- **Historical records:** Translate recorded content faithfully, including prior decisions and findings. Do not rewrite old outcomes as current facts or mark historical findings fixed. Current supersession is recorded here; the old review file remains unchanged.
- **Compatibility:** Existing English paths remain available and no application/runtime interface changes. Chinese paths are additive. No Chinese copy may be created alongside a source or under an active discovery root.
- **Failure/stop states:** Missing or duplicate mapping, unassigned Markdown, incomplete or mixed-language pair, semantic mismatch, changed literal/frontmatter, broken internal link/anchor, unauthorized scope edit, or unresolved conflict is a validation failure. The owner corrects its pair; BE owns repository-wide reconciliation. Do not report completion while any such issue remains. Preserve conflicting user edits and escalate rather than overwrite them.

## Ownership and execution order

- **BE — sole owner of 11 pairs and integration:** Owns the BE rows above, the complete inventory/mapping, shared path/link contract, cross-document factual consistency, change-record integration, and final repository-wide reconciliation. BE alone owns the four bilingual-change records and the final validation handoff.
- **FE — sole owner of four agent pairs:** Owns only the four `.github/agents/*.agent.md` source/copy pairs in rows 4–7. FE checks translated prose, preserved active frontmatter/literals, and navigation, then reports its results and unresolved issues to BE. FE must not edit BE-owned paths or integration records.
- **Shared integration point:** The inventory, path mapping, cross-lane links, and final validation summary each have BE as their single owner. No file or pair has joint ownership.
- **Sequence:** (1) Before editing, record the actual worktree state and a readable baseline for all 15 sources; preserve tracked, untracked, and user-edited content. Reconcile the complete Markdown inventory. (2) BE and FE may translate in parallel only within their disjoint assigned pairs. (3) FE reports validation and any exceptions to BE. (4) BE validates all 15 pairs, links, ownership, and repository-wide counts. (5) The owner of a failing pair corrects it, followed by that pair's checks and BE's affected integration checks. If inventory differs from the table, stop completion until BE records the additional maintained source and assigns its copy and sole owner.

## Acceptance criteria and validation plan

Use the acceptance criteria in `requirements.md`; application tests are not required because application files are out of scope.

| Requirement AC | Validation and accountable owner |
|---|---|
| AC1 — Inventory and exact mapping | **BE:** enumerate all repository Markdown, including hidden `.github/agents/` and all change records; compare the source set to the 15 rows; confirm every retained English path exists and exactly one mapped `docs/zh-CN/` copy exists; confirm 15 pairs / 30 paths and no adjacent copies. Investigate any additional Markdown and document any generated/vendor exclusion with evidence. |
| AC2 — Separate language documents | **BE/FE, each for owned pairs; BE reconciles:** inspect each file for completeness and the correct prose language; confirm files are not paired-language sections or mixed-language substitutes. |
| AC3 — Semantic parity | **BE/FE, each for owned pairs; BE reconciles:** compare headings, prose, lists, tables, notes, quotations, facts, dates, statuses, results, limitations, certainty, and historical findings pairwise. Check that no unique information is omitted or invented. |
| AC4 — Literal and metadata preservation | **BE/FE, each for owned pairs; BE reconciles:** compare commands, code, identifiers, paths, URLs, logs, UI labels, and examples with the recorded pre-edit baseline. Parse applicable active frontmatter and compare its values/text to baseline. Confirm Chinese agent/skill copies exist only beneath `docs/zh-CN/`. |
| AC5 — Compatibility and navigation | **BE/FE, each for owned pairs; BE reconciles:** confirm every English source path remains unchanged; inspect relative links and anchors in both languages; verify Chinese links to maintained Markdown target the corresponding mirror when appropriate and that external URLs/literal paths remain unchanged. |
| AC6 — README flow and safety parity | **BE:** verify both README pair members preserve distinctions among desktop, legacy web, local Git, and online GitHub flows, including credential handling, permissions, build/commit/push/merge restrictions, authorization, and verification limits. |
| AC7 — Disjoint ownership and handoff | **BE:** compare changed paths to the ownership table; confirm FE changes only its four pairs and reports results to BE; confirm BE owns the other 11 pairs and integration, with no jointly owned pair. |
| AC8 — Validation record | **BE:** record actual inventory/mapping, pair and semantic checks, literal/frontmatter checks, link/anchor checks, whitespace checks for tracked and new/untracked files, and limitations. Run `git diff --check` where available and separately inspect/check new untracked files because that command does not cover them. Do not claim checks that were not run. |

The final review should distinguish checks actually performed from untested scenarios. No application tests are a substitute for these documentation checks.

## Approval

**Design readiness: APPROVED. Implementation authorization: CONFIRMED** for the documentation scope, exact 15-pair mapping, and BE/FE ownership above. The requirements' confirmed `docs/zh-CN/` root resolves the previous discovery concern; no loader assumption or additional compatibility blocker remains. Preserve unrelated work and do not modify application files.
