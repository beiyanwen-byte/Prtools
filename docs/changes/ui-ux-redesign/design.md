# AiTools desktop UI/UX redesign design

## Shell and navigation

- Default 1280×820 window; minimum 1120×720 Tk client.
- 220 px repository sidebar alongside the responsive main pane.
- Keep workspace path and connection/repository controls compact; keep Base/Source selection and filtering together.
- Tab order: Workflow, Tags, Changes, PR & Reviewers, Source Commits, Activity.

## Page presentation

- **Workflow:** selected run list on the left; right detail pane scrolls through separate cards for run summary/actor, approvals, deployment Jobs and branch associations. Keep Refresh/Load more, related-branch toggle and safe GitHub link; no workflow writes.
- **Tags:** retain the branch/tag search and relationship list; keep remote tag creation in a dedicated explicit-confirmation dialog.
- **Changes:** retain directory summaries and read-only patch; provide a concise comparison status.
- **PR:** keep title/body/reviewer controls and duplicate check in a vertically scrollable page. The Create button is enabled once the comparison, ahead count, title and no-open-PR check are ready, even if selected reviewers need verification. Clicking it performs repository-scoped read-only verification and opens the confirmation dialog only on success. A failure is shown inline, in an error dialog and in Activity.
- **Commits:** keep the commit list/detail split and give both panes initial usable space.
- **Activity:** present time, operation, outcome and detail in a table with outcome colors; use session-only sanitized records.

## Safety and verification

- Do not change backend API contracts or GitHub write confirmation.
- Preserve repository/run isolation, stale-data indicators and bilingual labels.
- PR/Tag create failures must not be reported as successes. Uncertain writes instruct the user to inspect GitHub before retrying.
- Use synthetic screenshot data only. Full regression and Windows Tk GUI tests must pass before publishing.
