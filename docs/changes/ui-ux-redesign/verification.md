# AiTools desktop UI/UX verification

Date: 2026-11-30

Target repository: AiTools. No commit, push or live GitHub write was performed.

## Automated checks

| Check | Result |
|---|---|
| `python3 -B -m unittest discover -s tests -t .` | Passed: 271 tests; 12 environment/opt-in skips (including live GitHub, Windows-specific launch/path checks and unavailable platform fixtures). |
| Windows `py -3 -B -m unittest tests.test_desktop_gui` | Passed: 61 Tk GUI tests. |
| Windows `py -3 -B tests/capture_ui_screenshots.py` | Passed: generated 14 synthetic screenshots. |
| `git diff --check` | Passed. |
| Python compile checks for changed GUI/backend/tests/screenshot script | Passed. |

No real repository credentials, PR/Tag writes or live GitHub APIs were used in the screenshot harness.

## Synthetic screenshots

All captures are in [`screenshots/`](screenshots/). The Windows desktop capture host is 1280×820. Page screenshots use 1280×820; compact layout screenshots use 1120×720. The harness removes the OS window frame for the synthetic client area and clamps geometry to the available display. Dialog screenshots use the captured dialog size.

| File | View |
|---|---|
| `00-workspace.png` | Synthetic workspace selection, disconnected state |
| `01-workflow.png` | Workflow run list and run summary/actor/approval cards |
| `01-workflow-details-bottom.png` | Scrolled Workflow details: deployment Jobs and branch associations |
| `02-tags.png` | Tag filters, associations and create actions |
| `03-changes.png` | Comparison summary, file tree and patch |
| `04-pr-reviewers.png` | PR description and reviewer selection |
| `05-pr-confirmation.png` | Final PR confirmation dialog |
| `06-create-tag.png` | Remote Tag confirmation dialog |
| `07-source-commits.png` | Source commit list and message details |
| `08-activity.png` | Activity table with success, warning and error rows |
| `09-workflow-compact.png` | Workflow at 1120×720 |
| `10-pr-compact.png` | PR page at compact width, upper content |
| `10-pr-compact-unverified.png` | Unverified reviewers; Create stays clickable and explains automatic verification |
| `10-pr-compact-bottom.png` | PR page at compact width, actions and result |

The fixture values use `example-owner/example-service`, `synthetic-user`, `reviewer_example`, `C:\Synthetic\workspace`, demo branches and dummy SHAs. The privacy test now scans tracked and untracked non-ignored project text. PNGs are binary and outside that heuristic scan; all 14 screenshots were visually reviewed for real account/repository/path/Token disclosure.

## Known limits

- The screenshot harness proves representative synthetic views, not every empty/loading/error transition or every real-DPI/OS-theme combination.
- GitHub reviewer validation and Tag/PR write failures are tested with stubs; no real repository write was attempted.
- The publication scope was confirmed as the full current AiTools worktree, including the earlier repository-credential, GitHub API, documentation and test changes.
- Prtools remains a separate repository with its own unsynchronized uncommitted UI edits from an earlier misdirected attempt. Those edits were left untouched (not reverted, committed or pushed) and must be reconciled separately; this change does not assume Prtools matches AiTools.