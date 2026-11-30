# Requirements: Local repository workflow using Git credentials

**Status: Approved for the Python GUI/backend integration slice.** The user
explicitly directed implementation of the GUI, connection to the backend, and
testing after the requirements were written. The user separately said not to
create a PR during the target-repository validation.

## Goal

Use the native Python GUI to select an already-cloned local GitHub repository,
then use the user's configured Git credential helper to authenticate GitHub
API operations for that repository. Do not require account-wide repository
enumeration or a GitHub App installation on every repository merely to discover
the selected checkout.

## User workflow

1. Choose a local Git repository folder in the Python GUI.
   Automatically remember the last selected directory in the ignored local
   preferences file and prefill it on the next launch; do not auto-connect or
   use that path as repository authority until the user clicks Connect.
2. Read and validate its GitHub.com `origin`; derive the canonical repository
   owner/name from that remote. Do not accept an arbitrary API repository name
   unrelated to the selected checkout.
3. Use Git's credential-helper protocol to request the HTTPS credential for the
   selected GitHub repository. Do not read `.git-credentials`, Windows
   Credential Manager, or other helper storage files directly.
4. Verify the returned credential against `GET /user`; show the verified login
   and bind all online operations to that identity. Never fall back to another
   account, browser session, GitHub App token, or unrelated Git credential.
 5. Use GitHub APIs to list remote branches, compare a selected base/source pair,
    search repository-assignable reviewers, and inspect for an existing open PR.
    A Copilot search result is a separate special code-review action, not an
    `assignableUsers` result or a general reviewer account.
   The user may save selected reviewer logins and draft settings locally; saved
   reviewers are prefills only and must be revalidated against current search
   results before use.
 6. If no matching PR exists, prepare an editable title/body and create only
    after the user reviews and explicitly confirms the exact repository,
    branches, title/body, and optional reviewers.
  7. Provide a Tag tab with one row per fetched remote branch and its reachable
     remote tags. By default, show only branches with tags. A case-insensitive
     substring search across branch and tag names also reveals matching
     tag-less branches. Each row provides a confirmed action to create a remote
     tag by name at that branch's current tip. Do not fetch/map remote tag data
     during repository connection; load it when the user opens the Tag tab.

Local repository selection supplies the repository identity; it does not prove
that the API token has private-repository or pull-request permissions. GitHub
must authorize the verified account and credential for the selected repository.

## Credential behavior and safety

- Use `git credential fill` or an equivalent documented Git credential protocol
  with the validated GitHub.com URL context. The helper is the source of the
  credential; the application must not inspect or parse helper storage files.
- Run credential lookup without a shell, with a bounded timeout, noninteractive
  behavior, captured stdout/stderr, and no secret-bearing arguments or
  environment variables. Parse the credential only in memory. Never print,
  display, persist, or log the returned password/token or raw helper output.
- Do not execute a credential helper configured only by the selected
  repository's local `.git/config`; only the user's installation/system helper
  configuration or an explicitly approved helper is eligible. A missing
  credential must fail clearly rather than prompt invisibly or use another
  account.
- Verify `/user` before enabling online operations. If the returned credential
  is an OAuth/PAT token without the required permissions, report that failure;
  do not infer permissions from the fact that Git Fetch works.
- Keep the token in process memory only and clear it on sign-out, account change,
  authorization failure, and application exit. The Git credential helper remains
  responsible for its configured storage. Do not add a second token store.
- If `origin` is SSH, the SSH key itself is not an API token. The app may use a
  matching GitHub.com HTTPS credential-helper entry for the same repository; if
  none is available, explain that an HTTPS token credential is required. Never
  read private SSH keys or use them as API credentials.
- Git credential helpers are user-configured executables and may have different
  storage/security properties. The app must not claim that credentials are
  encrypted; for example, Git's `store` helper writes plaintext credentials.

## Repository and PR behavior

- Do not enumerate the user's entire GitHub account. Restrict API operations to
  the owner/repository derived from the selected local checkout's GitHub.com
  `origin`.
- Fetch `origin` into local remote-tracking refs using Git and its configured
  credential helper. Show a Fetch action and a sanitized activity log for fetch,
  compare, reviewer search, inspection, and settings operations. Never show raw
  Git output, tokens, credential helper output, or local filesystem paths in the
  activity log.
- Populate branch selectors only from `refs/remotes/origin/*`; display each as
  `origin/<branch>` so remote refs are visually distinct. Do not mix in local
  branches. Strip the display prefix before API requests.
- Compare the selected remote base/source branches through the GitHub compare
  API. Display returned commit/file changes and any patch availability or
  completeness limitations. Do not silently substitute a local diff when the
  requested remote comparison fails. Also show recent source-branch commit
  history from the fetched `origin/<source>` ref, up to a bounded limit.
- Reviewer lookup is repository-scoped and returns PR-assignable candidates;
  it is not a general organization-member directory. Validate selected reviewers
  again before create. GitHub Copilot code review is offered as a separate
  special candidate and requested through GitHub's dedicated Copilot review
  endpoint after PR creation; availability and entitlement failures are
  reported separately.
- Inspect is read-only and checks for a matching open PR for the exact
  repository/base/source pair. If one exists, display it and disable Create.
- Create rechecks for an existing PR and verifies the reviewed branch revisions
  before writing. A matching PR is never duplicated. Ambiguous writes are never
  retried automatically. Reviewer-request outcomes are reported separately from
  PR creation.
- PR branches must exist remotely for GitHub to create a PR. This change does
  not add automatic push, commit, checkout, merge, or build behavior.
- Git Fetch and local Git commands remain distinct from GitHub API operations.
  No Git command may be used as an unannounced API-authentication fallback.

## Testable acceptance criteria

1. The native GUI can select a local Git repository; the backend derives and
   validates its GitHub.com `origin` without exposing local paths in logs or UI
   errors.
2. With a synthetic credential helper, the backend requests credentials for the
   selected repository context, never reads credential storage files, never
   invokes shell commands from the selected repository's local config, and
   returns only safe identity/error data to the GUI.
3. A real credential is checked with `GET /user`; the displayed account matches
   the identity used for every subsequent API call. Missing, invalid, wrong-
   account, and insufficient-permission credentials fail closed without
   fallback.
4. For the selected repository, backend checks can list remote branches,
   compare two remote branches, search assignable reviewers, and inspect for a
   matching open PR. Pagination, empty results, rate limits, permission errors,
   incomplete comparisons, and stale refs are distinguishable.
5. Create is unavailable until a complete comparison and successful duplicate
   inspection exist. Live create requires final user review/confirmation of the
   exact request. No live write is part of automated tests.
6. Saved workflow settings may include the last selected local directory,
   repository, branches, title, body, and reviewer logins, but never a
   credential or token. The directory is stored only in the ignored local
   preferences file and must not appear in logs, API responses, or error text.
   Reloaded reviewers are marked unverified and cannot be submitted until a
   repository-scoped search returns the matching login.
7. Sentinel credentials never appear in application stdout/stderr, logs, GUI
   text, settings, command arguments, or persisted test artifacts.
8. Unsupported remotes, including SSH remotes without a matching HTTPS helper
   credential, fail with actionable guidance and do not read SSH key files.
 9. After Fetch, only origin-tracking refs appear in branch search/selectors,
    each visibly prefixed `origin/`. The activity view records operation stage,
    outcome, and sanitized summary; the source commit tab shows bounded history
    for the selected fetched origin branch.
10. Tag listing maps only origin tags reachable from fetched origin branches.
    The default view omits tag-less branches; a case-insensitive substring
    search over branch and tag names includes matching tag-less branches. A
    branch-row action requires explicit confirmation, revalidates the current
    branch tip, creates a remote tag from the entered name, and reports duplicate
    names without overwriting an existing ref. Tag refs and reachability are
    fetched/calculated on demand when the Tag tab is opened, not during Connect.

## Backend validation requested for this change

After requirements are accepted, perform a bounded live backend validation
against the user-selected local checkout. Use Git's credential protocol in
memory and do not output token/helper contents. Test only:

1. Identify the selected checkout's origin and verify `/user` identity.
2. Retrieve its remote branch list.
3. Compare the user-selected pair of remote branches.
4. Search reviewers for a user-selected query and report count/results safely.
5. Inspect for an existing open PR for that pair.
6. Before any live Create request, present the exact title/body/reviewers and
   duplicate-check result; require the user's explicit final confirmation.

Report which calls actually reached GitHub, the safe status/result category,
and any permission or network blockers. Do not call Create merely to prove the
endpoint exists; it has a real side effect.

## Known permission and policy limits

- GitHub REST API tokens act as the token owner's identity and remain limited by
  both that account's repository access and the token's scopes/permissions.
- Fine-grained PATs can be limited to a resource owner and selected repositories,
  but an organization/enterprise may block them or require administrator
  approval. Classic PATs are broader and may also be restricted. GitHub App or
  OAuth credentials returned by a helper may have their own installation and
  approval constraints.
- A successful Git clone/fetch does not prove that the credential has Pull
  Requests read/write permission. Effective API access must be tested against
  the selected repository.

## Scope change and preserved work

This proposal supersedes the earlier remote-account repository chooser and
remote-only workflow for the desktop surface. The existing browser/web flow is
not changed by this requirements document. Do not restore or overwrite the
currently deleted `gui.py` worktree path without a separate implementation
decision; the historical GUI is only a reference for requirements discovery.

The implementation authorization covers the native GUI, its credential-helper
backend adapter, offline verification, and read-only live branch/compare/reviewer/
inspection checks. It does **not** authorize a live PR create or reviewer write;
those remain disabled until a separate explicit confirmation of the exact PR
payload. The user explicitly requested no PR creation in the current validation.
