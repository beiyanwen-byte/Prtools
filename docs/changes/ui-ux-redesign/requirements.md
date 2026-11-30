# AiTools desktop UI/UX redesign requirements

## Scope

Redesign the existing Tk desktop application pages and interactions: workspace/repository, remote branches, Workflow, Tags, Changes, PR & Reviewers, Source Commits and Activity. Keep the legacy web components out of this UI change.

## Confirmed decisions

- Workflow is the first tab and uses a left run list with a right detail pane.
- Repository sidebar target width is 220 px.
- Tab order: Workflow, Tags, Changes, PR, Commits, Activity.
- Preserve Chinese-first bilingual labels.
- Default window 1280×820; minimum Tk client 1120×720, with predictable scrolling on shorter displays.

## Interaction requirements

- Preserve all current GitHub/API contracts, branch/Tag semantics, repository credential isolation, PR duplicate checks and explicit write confirmation.
- Workflow remains read-only. Distinguish run actor, environment approver and Job state; show approvals only from the read-only approval API.
- PR Create remains clickable when reviewer verification is the only outstanding condition. Clicking it performs read-only reviewer validation; only a successful validation opens the final PR confirmation. Failures are shown inline, in an error dialog and in the sanitized Activity log.
- Default Copilot code review is selected after connecting/reconnecting a repository. Restored regular reviewers remain subject to current repository/comparison validation.
- Confirmed remote Tag creation remains explicit. Failed or uncertain attempts are shown in the Tags result, an error dialog and sanitized Activity records. Uncertain writes require a GitHub check before retry.
- Loading, empty, unavailable, incomplete, stale and error states must identify the next action. No tokens, raw Git stderr, machine paths or real account data may appear in screenshots or fixtures.

## Acceptance criteria

1. The six tabs appear in the confirmed order and the primary controls work at the 1280×820 and 1120×720 client sizes.
2. The repository sidebar uses the approved target width and branch selectors remain usable.
3. Workflow has readable run summaries and distinct, scrollable detail sections for summary, approvals, jobs and branches; actor/approver/job concepts are not conflated.
4. PR button gating explains missing non-reviewer prerequisites. Unverified reviewers alone do not gray it out; clicking triggers read-only validation before confirmation.
5. PR/Tag failures are visible in-page and by dialog, with safe Activity outcomes; uncertain writes are not silently retried.
6. Existing backend/write-confirmation rules and repository switching/no-mix behavior remain intact.
7. Synthetic screenshots cover each page and key PR/Tag dialogs; no real repository/account/path/Token appears.
8. The full offline suite and Windows Tk GUI tests pass before publishing.

## Implementation status

The AiTools worktree implements the confirmed tab order/sidebar/window sizing, Workflow split view and detail cards, scrollable PR content, Activity outcome table, clickable PR Create with automatic read-only reviewer verification, default Copilot selection and PR/Tag inline+dialog+Activity error handling. Synthetic screenshots cover all six pages and key dialogs. Current evidence: 271 offline tests passed (12 skips) and 61 Windows Tk GUI tests passed. Real GitHub writes and visual behavior on other OS/DPI/theme combinations remain unverified; see [verification](verification.md).
