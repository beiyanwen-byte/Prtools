# Requirements: Persistent GitHub authorization and remote PR workflow

Repository and account identifiers in this document have been anonymized.

**Status: APPROVED BY USER.**

The user explicitly approved this revision on 2026-11-22. The coordinator may
proceed through design and implementation milestones 1-6 continuously, with
focused offline verification at each milestone and final user acceptance only
after all six are complete.

## User goal

This small personal web project should open directly, keep a valid GitHub sign-in
across local-service restarts, and support a simple remote PR workflow:

1. Sign in with GitHub and load the repositories that account can access,
   including private repositories returned by GitHub.
2. Select a repository and its remote base/source branches.
3. Generate an editable default PR title/body from that remote branch
   comparison.
4. Search repository members available as reviewers, optionally offering the
   previous reviewer selection.
5. Inspect for an existing matching PR, then create through GitHub APIs only
   after explicit user action.

The designated validation target is `example-owner/example-repo`, source `dev`, base
`master`.

## Required behavior

- The feature page opens directly, without a manual startup code or a
  URL-fragment bootstrap handshake. Page access does not itself grant GitHub
  authorization and never exposes a GitHub token to the browser.
- A valid stored GitHub authorization is restored after restart; missing,
  expired, revoked, or corrupt authorization requires sign-in again.
- Store authorization in an unencrypted credential file under a project-relative
  runtime directory. Keep Windows, WSL, and macOS isolated; do not share
  credentials across platforms or copied clients. Encryption is deferred.
- Preserve the actual Device Flow expiry/refresh metadata. Refresh only when
  supported; otherwise reauthorize. Keep one current account. Switching deletes
  the prior credential; logout is local-only; corrupt credentials are deleted.
- Repositories and branches returned to the signed-in account are selectable.
  Private/public status does not exclude a returned repository. Base and source
  must be distinct.
- Generate title/body only from GitHub's remote comparison of the selected
  branches. Do not use local working-tree changes, local Git state, or local Git
  commands. Keep both fields editable.
- Reviewer search uses repository-scoped assignable-user data. Remember the
  previous selection/operation only to prefill or offer it. Revalidate before
  create; if unverified, warn and require a fresh valid selection or clear it.
  Reviewers remain optional, and self-review is allowed when GitHub returns the
  current user as assignable.
- Inspect for a matching open PR before creation. Never create a duplicate.
  Creating requires explicit user action after reviewing the current repository,
  remote branches, comparison, title/body, and optional verified reviewer.
- Redact credential-like content and never expose or record tokens,
  authorization codes, cookies, credential files, or other secrets. Runtime
  write failures must show a safe error with no privileged or session-only
  credential fallback.

## Acceptance criteria

1. **Persistent direct entry:** The feature page opens directly. After restart,
   a valid stored account is restored without Device Flow; unusable
   authorization requires sign-in.
2. **Repository and branches:** Returned repositories, including private and
   paginated results, can be selected. Selecting the target repository exposes
   remote branches including `master` and `dev`.
3. **Remote PR draft:** The selected remote comparison is displayed and produces
   an editable default title/body derived only from GitHub's comparison data.
4. **Reviewer memory:** A prior reviewer can be offered without re-entry, is
   clearly unverified, and must pass current repository-scoped validation before
   use. No reviewer and valid self-review remain supported.
5. **Explicit create:** A matching-open-PR check precedes creation; no duplicate
   is made. Creation occurs only after explicit user confirmation and reports
   PR and reviewer-request outcomes safely.
6. **Safe failures:** Authorization, repository, branch, comparison, reviewer,
   inspection, create, and runtime failures remain recoverable and never expose
   secrets or fall back to another account or credential.

## Delivery milestones

Each milestone must leave a usable result and be reviewed before the next
milestone starts. These delivery gates are in addition to the coordinator's
requirements and design approval gates.

1. **Persistent auth, direct entry, account and repositories.** The page opens
   directly; a stored account restores after restart or sign-in is requested;
   the verified account and accessible repository list load. Branch selection,
   remote drafting, reviewer memory, and PR actions remain for later.
2. **Repository and remote branches.** Choosing a loaded repository loads its
   remote branches; the user can select distinct base/source branches. Remote
   comparison, reviewer search, and PR actions remain for later.
3. **Remote comparison and editable PR draft.** The app displays the selected
   remote comparison and generates an editable default title/body from it only.
   Reviewer memory, matching-PR inspection, and creation remain for later.
4. **Reviewer search and memory.** Repository-assignable members can be
   searched and selected; a prior reviewer can be prefilled/offered as
   unverified and revalidated. Matching-PR creation remains for later.
5. **Inspect and create.** The user can inspect for an existing PR and, when
   none matches, explicitly create one through GitHub APIs and see PR and
   reviewer-request results. Recovery polish and broader tests remain for later.
6. **Recovery and focused tests.** Expected failures have usable safe recovery;
   offline tests with synthetic credentials and mocked GitHub responses cover
   the completed flow.

## Constraints

- Use one GitHub account, existing Device Flow behavior, and a loopback-only
  service. The local API protection design for direct entry is deferred and
  must be separately designed and approved; do not invent a weakened mechanism
  here.
- Use remote GitHub APIs for PR work. Do not commit, push, merge, or use local
  Git credentials. Do not broaden GitHub App permissions or organization policy;
  a permission change requires explicit user authorization.
- Preserve existing preferences, drafts, ignored files, credentials, and
  unrelated worktree edits.
- In this requirements phase, do not edit application code or other change files,
  read credential files, make live GitHub requests, operate the browser, run
  tests, commit, push, or create a PR.
- Live API/browser validation and actual PR creation require separate explicit
  authorization.

## Deferred details

- Local API/session/origin/CSRF design for direct entry.
- Credential and reviewer-memory storage format, permissions, and write details.
- Exact remote-comparison-to-title/body algorithm and limits.
- Route schemas, exhaustive errors and edge cases, and the full test matrix.

## Readiness

**APPROVED FOR DESIGN AND IMPLEMENTATION.**

No requirement-level questions remain. The approved delivery sequence is the
six milestones above. Live GitHub/browser validation and actual PR creation
remain separately authorized actions after implementation and offline tests.
