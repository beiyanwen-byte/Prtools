# Project change instructions

- Before changing behavior, read `docs/功能需求与规则.md` and the relevant code and tests. The document describes the working-tree baseline, including the legacy web component present only in AiTools.
- When changing a feature, default, rule, security boundary, supported environment, or user-visible error, update `docs/功能需求与规则.md` in the same change; also update affected user instructions and tests. If the behavior does not change, review the document and report why no update was needed.
- Keep implementation status, unverified assumptions, limits and evidence accurate; do not describe an intended or untested behavior as verified. Preserve existing unrelated work and never add real credentials or private data to documentation or fixtures.
- A separate Prtools repository may have its own copy of this baseline. Do not silently assume it has been synchronized or edit it without authorization; report any known divergence.
