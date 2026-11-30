# Local-repository feature removal and desktop simplification requirements

## Problem and current behavior

The project has one local-Git implementation shared by several access paths:

- The desktop GUI exposes a folder/repository selector, local and cached `origin` branch selectors, branch refresh/Fetch, local branch comparison, file patches, commit history, and Fetch Details.
- The legacy web UI exposes a repository dropdown restricted to directories in the workspace, a target branch, the current local branch, local diff text, and PR Inspect/Create controls.
- The CLI exposes `inspect --repo ... --base ...`, which calls the same local checkout/context implementation, and `serve`, which serves the legacy web UI.
- The CLI `login-status` subcommand only checks the browser bridge login status; it does not read a local repository or branch.
- The desktop also has an independent account-backed **Online PR** flow. It lists authenticated-account repositories and remote branches, compares and diffs remote branches through GitHub, searches assignable reviewers, and can Inspect or Create a PR. It must not require or consult a local checkout.

The desktop local workflow and the online remote workflow are therefore separate, and legacy web/CLI local behavior must not be retained accidentally as a hidden or shared fallback.

## Clarified problem and expected behavior

Remove local-repository workflow features across **desktop, legacy web, and CLI**, rather than removing only desktop controls. This includes local checkout selection, local/cached branch selection, local `git fetch`/refresh, local branch comparison/file patches/commit history, local context generation, local push/dirty/status checks, local credential fallback, and local preferences tied only to that workflow.

Remove or rework only the dedicated backend and UI code that implements these workflows. The goal is not to delete all legacy web or CLI code unless explicitly decided; only local-repository functionality and its dependencies are in scope for removal.

Keep the desktop **Online PR** and **Run Log** workflows, account-backed authentication/session handling, remote GitHub repository/branch comparison and PR operations, privacy-safe runtime logging, and existing save/Inspect/Create protections.

Online operations must remain online/remote and must not fall back to local `origin`, cached refs, local Git credentials, local repository context, or browser identity.

## In scope

### Desktop

- Remove local folder/repository selection and all local branch controls.
- Remove Fetch/refresh, Fetch Details, local Changes/file-diff, commit-history, push-status, and dirty-checkout views.
- Remove desktop-only handlers/callbacks for the local `branches`, `compare`, and `patch` actions.
- Keep exactly two desktop primary tabs: **Online PR** and **Run Log**.
- Preserve remote repository and branch pagination, distinct base/source selection, remote comparison and file diffs, PR title/description, reviewer search/selection, save, Inspect, explicit Create, authentication lifecycle, and duplicate/incomplete/stale/uncertain-result handling.

### Legacy web

- Remove local-repository features from the legacy web UI: repository-folder selection/dropdown, target/local branch selection, local branch loading, local diff display, push-status/dirty-repository notices, and preferences solely for local repository/base/reviewer state.
- Remove or make unsupported the local web routes and callers:
  - `GET /api/config` repository enumeration and local preference payload.
  - `POST /api/context`, which currently reads the local checkout, current branch, origin match, diff, and commit title/body.
  - `POST /api/preferences`, where supported only for local repository/base/reviewer state.
  - `POST /api/inspect`, which currently combines local `context()` with PR inspection.
  - `POST /api/create`, which currently validates local context and creates from locally derived push/status/title/body.
- Remove `app.js` and `index.html` legacy local-workflow controls as applicable, or replace them with a clear unsupported page only if the legacy server/UI entry point is intentionally retained.
- Do not delete or rewrite remote desktop Online PR code merely because the legacy UI is removed.

### CLI

- Remove local-repository behavior from `inspect --repo ... --base ...`; it must no longer accept or use checkout, branch, origin, local diff, or push state to determine PR work.
- Remove `serve` if the legacy local web UI is no longer supported. If `serve` is retained for another explicit purpose, it must not expose repository enumeration or the local context/Inspect/Create routes.
- Keep `login-status` only if it remains a useful authentication/bridge diagnostic; it is not a local repository feature and must not imply local branch or PR support.
- Remove or revise CLI help, examples, README text, tests, and fixtures that advertise local repository/branch work.
- Do not silently repurpose `inspect` into a remote operation unless account/repository/base/source arguments are explicitly added and implemented under the remote online design.

### Dedicated backend code and dependencies

Remove code with no retained caller after the cross-interface local-workflow removal:

- `branch_list(refresh=...)`, `branch_refs`, `fetch_updates`, local `git fetch --no-tags origin`, and Fetch-update data.
- `resolve_branch`, `selection_context`, `context`, and `comparison` if no supported local caller remains.
- Desktop `branches`, `compare`, and `patch` dispatch actions.
- Legacy route calls to local `context`, local `validate_request`, and local `create_pr` behavior.
- CLI `inspect` calls to `context()`/`inspect_pr()` based on a local checkout.
- Desktop local branch labels/search, repository path handling, and checkout-to-backend WSL routing that exists only for local-Git actions.
- Obsolete `test_branches.py` local branch/fetch/comparison coverage and local sections of `test_gui.py` and `test_server.py`.

The removal review must be based on actual callers; shared code may remain only where it is needed by a supported online remote or authentication/session path.

## Online remote dependencies that remain

The desktop Online PR path depends on the account/session and remote API layers, including:

- GitHub device-flow sign-in, sign-out/switch/cancel, verified identity, session expiry, and public client-ID configuration.
- `RemoteGitHubAPI` operations: repository listing, remote branch listing/pagination, remote comparison, remote file diff, assignable-user/reviewer search, existing-PR Inspect, and Create.
- Desktop remote action dispatch: `repositories`, `remote_branches`, `remote_compare`, `remote_file_diff`, `reviewers`, `inspect`, and `create`.
- Distinct remote base/source validation and expected commit SHAs for stale or uncertain comparison outcomes.
- Save, duplicate/empty/incomplete/denied/stale/uncertain-result protections.
- Privacy-safe Run Log and persistent runtime logging where available.

The online path must not depend on `git_executable`, repository-path resolution, `git`, `branch_name`, local ref resolution, `branch_refs`, `fetch_updates`, `context`, `selection_context`, `comparison`, `inspect_pr`, or browser/HTTPS Git credential fallback.

Platform WSL routing may remain only if it is needed for the desktop remote or server process itself. WSL checkout routing and repository-path conversion are out of scope and must be removed if no longer needed.

## Out of scope

- Adding a new local repository workflow or rebuilding a local compare/Fetch feature.
- Changing GitHub App registration, permissions, authorization model, or the remote PR API contract.
- Choosing or implementing UI/removal design details.
- Reproducing authorization failures or making live GitHub requests.
- Editing application code, configuration/preferences, tests, or repository data as part of requirements analysis.
- Silent deletion of a currently supported legacy web/CLI interface beyond its local-repository features.

## Acceptance criteria

1. The desktop primary notebook contains exactly **Online PR** and **Run Log**. It has no repository/folder chooser, local or origin branch selector, Fetch control/details, local Changes/file patch view, commit history, local push/dirty status, or hidden local desktop command.
2. Desktop dispatch no longer accepts or performs local `branches`, `compare`, or `patch`. It performs no `git fetch`, local ref resolution, local diff, or local commit-history action for desktop use.
3. Legacy web code no longer enumerates workspace repositories or exposes local repository/branch controls or `/api/context`, `/api/preferences` for local state, `/api/inspect`, or `/api/create` local behavior. Any still-present legacy page clearly contains no core local PR workflow.
4. CLI `inspect` no longer reads a repository or branch or performs local context/diff/status/credential fallback. `serve` is absent or does not expose local repository/branch/Inspect/Create functionality. `login-status` remains only a browser-auth diagnostic if retained.
5. Online remote operations remain account-backed and require no local checkout. Repository enumeration, remote branch listing, remote comparison/file diff, reviewer search, Inspect, and Create work solely with GitHub remote data and the authenticated account.
6. Dedicated local implementations and obsolete local-only tests/docs are removed only after caller search. Shared remote/auth/session/preferences/logging code remains. Repository search shows no stale desktop or legacy local workflow claims or code paths.
7. Obsolete local desktop and legacy web/CLI tests are removed or revised. Remote Online PR, auth/session, privacy, and retained non-local CLI behavior have mocked/offline regression coverage.
8. Run Log remains timestamped and bounded, records concise operation outcomes, and persists safely where available. Logs must not expose credentials, authorization/device codes, account or repository values, branch/reviewer values, titles or bodies, diffs, raw responses, exception text, or local paths.
9. Authorization and runtime diagnostics distinguish stage and safe HTTP/transport category without inventing a root cause or exposing private data.
10. At constrained work areas and display scaling, essential Online PR and Run Log controls remain usable and are not clipped or forced beyond the work area solely by an arbitrary fixed size.

## Constraints and assumptions

- The removal applies explicitly to local-repository features across desktop, legacy web, and CLI.
- Existing repository edits and application code are preserved; this task changes only the requirements artifact.
- Offline/mocked verification is sufficient for requirements analysis; no live GitHub request or authorization reproduction is required.
- Desktop sign-in and remote flow remain account-bound and do not use local Git credentials or browser identity.
- Legacy web route removal or CLI subcommand removal is acceptable only as an implementation decision after the remaining-UI question below.
- Local helper dependencies must be removed or retained according to actual caller use, not merely hidden from one interface.

## Material unknown and decision required

**The only explicit unresolved scope question is whether the legacy web entry point is retained as a shell with no local/core PR workflow, or removed entirely.**

This affects `serve`, `/`, `/app.js`, `index.html`, and the legacy route handlers. The accepted direction above requires the legacy UI to lose repository/folder, branch, diff, Inspect/Create, and local preference behavior regardless of the answer. It does not require keeping a misleading empty UI.

The CLI decision is narrower: `inspect` must be removed or changed so it does not use local repository context; `serve` should be removed if no legacy UI shell is wanted. `login-status` can remain because it is authentication-only, but must not be described or used as local PR support.

## Status

READY for requirements review. The clarified scope requires implementation removal across desktop, legacy web, and CLI; the single remaining decision is whether to keep or remove the legacy web shell itself.
