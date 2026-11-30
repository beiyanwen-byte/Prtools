# Requirements: Separate English and Chinese Markdown Documents

## Input and problem

**Input:** The user requires all repository-maintained Markdown to be split into separate English and Chinese documents, not contain both languages in one file. The user explicitly confirmed that all Chinese copies must live under `docs/zh-CN/`, mirroring each original relative path, so translated agent and skill documents are outside their active discovery roots. No Jira key or URL was supplied; no Jira lookup or edit was performed.

This confirmed mapping supersedes prior `.zh-CN.md` naming proposals and the associated discovery blocker. This requirements document authorizes implementation against the scope, ownership, and checks below. Conflicting earlier records are historical and must not override this confirmed decision. The follow-up coordination update also records the approved design and implementation authorization; the prior review history remains unchanged.

## Repository baseline and current behavior

The current repository contains 14 Markdown files before this requirements file is added. They are maintained user, operational, skill, agent, or change-record documents; the inventory contains no identified generated or vendored Markdown. Hidden `.github/agents/` files are included. The current `.gitignore` contains no Markdown exclusions.

The 14 files are:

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

`docs/changes/bilingual-markdown-docs/requirements.md` did not exist in the inspected change folder; this file is the fifteenth logical document. This corrects the records' inconsistent counts: the old design assumes 15 files including requirements; the coordinate log says 13; and the review says 14 before review and claims requirements existed. The observed inventory is 14 before this file and 15 after it.

## Expected behavior and confirmed mapping

Every maintained logical Markdown document has two independent files: the complete English document remains at its existing path, and the complete Simplified Chinese document is written under `docs/zh-CN/` at the same relative path. For example, `README.md` remains the English entry point and maps to `docs/zh-CN/README.md`; `skill/github-pr-tool/SKILL.md` maps to `docs/zh-CN/skill/github-pr-tool/SKILL.md`; and `.github/agents/coordinator.agent.md` maps to `docs/zh-CN/.github/agents/coordinator.agent.md`. Do not rename or delete existing English paths, keep a mixed-language third copy, or place Chinese copies beside originals.

The Chinese root is deliberately the single mirrored tree, including agent/skill documents, so translated files are not placed in the active `.github/agents/` or `skill/` discovery roots. The current inventory is 15 logical documents, including all current change records and this requirements file; the target is 15 English paths plus 15 mapped Chinese paths.

| Existing/logical English source (retained) | Chinese document under `docs/zh-CN/` | Owner |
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

BE owns 11 logical pairs (22 paths), including all repository and change-record integration. FE owns exactly the four agent-document pairs (8 paths). Pair ownership includes the English source and its Chinese mirror. BE alone owns the four bilingual-change records and final repository-wide reconciliation; FE reports validation and unresolved issues to BE and does not edit BE-owned documents.

## Impact on prior requirements and records

- Replace all earlier same-file or adjacent `.zh-CN.md` proposals with the mirrored-root mapping above. They are superseded by the user's confirmed mapping.
- Retain the old semantic, factual, literal-text, product-flow, safety, and compatibility requirements, but verify equivalence across each English/Chinese file pair.
- Update inventory and verification counts to 15 logical documents and 30 output paths, including hidden agent documents and the requirements pair.
- Preserve code, commands, identifiers, paths, URLs, observed facts, dates, status, certainty, historical findings, and authorization boundaries. Where complete translated documents need literal examples, repeat the literal material unchanged.
- Preserve links and anchors. Check for path references that should point to the appropriate language document; do not silently change link targets or semantic destinations.
- Keep each existing source path as the English document. Preserve machine-readable metadata and active agent/skill entry points; place translated agent/skill files only under the mirrored `docs/zh-CN/` root.
- The old review's `BMD-001` was raised under the superseded same-file bilingual acceptance criteria for an English-only/duplicated README paragraph. Preserve its historical text and verdict; treat that old-format status as **superseded, not fixed**, not as a completed fix. Reassess the actual separate-file result under these acceptance criteria in a new review.
- BE's 11 logical documents and FE's four agent documents are disjoint owners. The earlier same-file transformation instructions and inventory are superseded.

## Scope

**In scope:** The 15 logical documents and their 15 Chinese mirrors listed above, including the current `requirements.md`; pairwise language completeness and semantic equivalence; preserving all English paths; links, anchors, metadata, agent/skill compatibility, and cross-document factual consistency.

**Out of scope:** Application code, product behavior, APIs, commands, Git workflows, online GitHub actions, Jira edits, and changes to facts or historical statuses. No edits to `design.md`, `coordinate-log.md`, or `review.md` are authorized by this requirements task.

## Testable acceptance criteria

1. **Complete inventory and exact mapping:** Every current English path in the table remains present and has exactly one Chinese counterpart at `docs/zh-CN/<original-relative-path>`. The final set has 15 logical pairs / 30 Markdown paths, including all four current change records, this requirements file, and hidden `.github/agents/` files. No Chinese counterpart is placed alongside a source. Any additional maintained Markdown found before or during implementation is mapped under the same root before it is considered complete; generated/vendor exclusions require evidence.
2. **Separate language documents:** Each English path contains a complete English document and no Chinese prose translation; each companion contains the corresponding complete Simplified Chinese document and no English prose translation. Neither file uses English/Chinese paired sections as a substitute for the pair.
3. **Pairwise semantic parity:** Headings, instructions, lists, tables, notes, quotations, facts, dates, statuses, results, limitations, and certainty match in meaning across each pair. No unique source information is dropped or invented.
4. **Literal and machine-readable preservation:** Existing commands, code, identifiers, paths, URLs, logs, literal UI labels, and examples remain exact. Active English front matter and agent/skill entry points remain unchanged and parse as before. Translated agent/skill companions exist only under `docs/zh-CN/`, not in active discovery roots. Applicable metadata is parsed and compared to its pre-change baseline.
5. **Compatibility and navigation:** Every existing English path remains available, especially `README.md`. Links and anchors are checked in both documents; Chinese-document links to maintained Markdown resolve to the corresponding mirrored document when appropriate, without changing external URLs, literal command paths, or semantic destinations.
6. **Flow and authorization parity:** README preserves the distinctions among desktop, legacy web, local Git, and online GitHub flows, and accurately preserves credential handling, permissions, build/commit/push/merge restrictions, and verification limits in both languages.
7. **Disjoint ownership and handoff:** BE edits only its 11 mapped logical pairs and owns shared integration; FE edits only its four mapped agent pairs. Each pair has one owner. FE reports pairwise parity, frontmatter/literal preservation, links, and unresolved issues to BE. BE reconciles all 30 paths and records the final validation; neither lane edits the other's documents.
8. **Validation record:** Record the inventory and mirror-path check, pairwise completeness/semantic checks, exact-text and metadata checks, link/anchor checks, whitespace checks (including new files), and any unavailable baseline or tooling. Do not claim checks that were not run. Application tests are not required because application files are out of scope.

## Constraints, assumptions, and unknowns

- Preserve all existing worktree edits; do not reset, overwrite, or fold unrelated changes into this change.
- The confirmed mapping preserves existing English paths, including the GitHub `README.md` landing document, and places every Chinese copy under the user-selected root. The current inspected inventory has no existing `docs/zh-CN/` translations.
- No Jira input was supplied, so no Jira lookup or issue change was performed.
- The root relocation resolves the prior concern about placing Chinese agent/skill documents inside active discovery roots. No separate hosting-loader assumption is needed to choose or authorize this mapping.
- Existing design and coordination records still describe earlier layouts. They are not modified by this requirements-only update; implementation must follow this confirmed requirements mapping and must not treat a conflicting historical status as a blocker.

## Readiness

**Requirements: READY — IMPLEMENTATION AUTHORIZED.** The user-confirmed root mapping, 15-pair inventory, disjoint BE/FE ownership, and testable checks are defined. Implement only the documentation scope above, preserve unrelated work, and do not modify application files. The prior same-file format and discovery blocker are superseded for this task.
