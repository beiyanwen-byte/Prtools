# Design: Persistent GitHub authorization and remote PR workflow

Repository and account identifiers in this document have been anonymized.

**Status: APPROVED / READY FOR IMPLEMENTATION.**

**Authority note.** The user explicitly approved the revised requirements and
authorized continuous implementation of milestones 1 through 6. The handoff is
authoritative over the stale banner in `requirements.md`. This approval does
not authorize live GitHub access, browser operation, commits, pushes, or
pull-request creation.

**中文摘要.** 本设计只保留个人项目所需的最小闭环：页面直接打开，仅在服务进程
内建立浏览器会话；GitHub 授权保存到项目内按平台隔离的未加密凭据文件；仓库、
分支、比较、审核人和 PR 操作全部使用 GitHub 远端数据；PR 标题和正文直接由远端
比较结果生成，不读取本地工作区，也不调用本地 Git。实现按六个连续里程碑推进，
每个里程碑完成后先通过本地模拟测试，再进入下一个，中间不要求用户确认。最终
端到端验收在六个里程碑全部完成后由用户执行。

## 1. Shortest end-to-end architecture

Keep the existing Python standard-library loopback service and the existing
same-origin `index.html` / `app.js` client. Add only two small backend modules:

1. `runtime_paths.py`: resolves the project root and the platform-specific
   runtime, auth, preferences, and log paths.
2. `credential_store.py`: validates and safely reads, atomically replaces, and
   deletes the single unencrypted credential file.

Authentication and HTTP orchestration remain in `server.py`. GitHub protocol
operations remain in `github_api.py`. Reviewer and draft preferences continue
to use `preferences_store.py`. Sanitized runtime logging continues to use
`runtime_log.py`.

The existing modules are updated in place rather than alongside duplicate old
flows. `server.py` owns the session and authoritative route state; `app.js`
consumes the contract; `github_api.py` remains the only module that knows
GitHub request paths and response shapes.

The complete flow is:

```text
GET /                         static page + process-local browser session
session/status                restore and verify the stored GitHub account
auth/device/start|poll        sign in or reauthorize; persist only after /user
repositories/list             verified remote repository pages
repositories/branches         verified remote branch pages
comparison/run                stable remote comparison + editable title/body
reviewers/search              repository-assignable candidates
pull-requests/inspect         bounded search for a matching open PR
pull-requests/create          fresh checks + explicit confirmed write
```

No separate PR-draft subsystem is needed. `comparison/run` returns both the
remote comparison and the generated, editable default `title` and `body`.
Creation submits the user-edited values together with the current comparison
and inspection revisions.

All API actions are serialized by one server operation lock. This is
intentionally conservative for a single-user local tool: it removes most
refresh, logout, inspect, and create race handling while keeping writes safe.
The browser `generation` value still invalidates stale pages and late responses.

### 1.1 BE/FE ownership

| File or integration point | Sole owner | Responsibility |
|---|---|---|
| `runtime_paths.py` (new) | BE | Dynamic project root; `windows`, `wsl`, `macos`, or `linux` label; relative runtime/auth/log paths. |
| `credential_store.py` (new) | BE | Strict schema, permissions, stable lock, atomic replace, revision compare, safe delete, corruption handling. |
| `server.py` | BE | Sole HTTP-contract owner; process session, direct entry protection, auth state, refresh, route validation, write safeguards, safe errors. |
| `github_api.py` | BE | Device Flow and refresh metadata, identity verification, repository/branch pagination, comparison, reviewer validation, matching-PR inspection, create. |
| `preferences_store.py` | BE | Existing project-local preferences and reviewer/draft memory. No credentials. |
| `runtime_log.py` | BE | Project runtime log path, restrictive permissions, bounded allowlisted records. |
| `launch_web.py`, `打开PR工具.cmd` | BE | Start the foreground service and open the base URL directly. No code or fragment handoff. |
| `.gitignore` | BE | Ignore the entire project runtime directory without altering unrelated ignore rules. |
| `index.html`, `app.js` | FE | Direct-entry states, account/reauthorization, pagination, editable remote draft, reviewer states, confirmation, safe result rendering. |
| `test_runtime_paths.py`, `test_credential_store.py` (new) | BE | Offline tests owned by their modules. |
| `test_github_api.py`, `test_server.py`, `test_preferences_store.py` | BE | Mocked protocol, orchestration, permissions, write safety, and redaction tests. |
| `test_web_smoke.py` | FE | Mocked fetch/browser flow, DOM state, confirmation, duplicate-click, and sanitized-error tests. |
| `server.py` <-> `app.js` HTTP contract | BE | BE defines actions, fields, validation, state transitions, and errors. FE consumes them and must not invent alternate semantics. |
| `README.md`, `docs/zh-CN/README.md`, active skill docs | BE | Updated after behavior is stable; describe the unencrypted credential honestly and remove manual-code instructions. |

Existing unrelated and pre-existing worktree edits are preserved. Builders edit
only their owned files and reconcile against the dirty worktree before changes.
Do not edit or inspect preferences, credential contents, cookies, tokens, or
logs during this design phase.

No second frontend or alternate backend is introduced. The existing browser
client remains the sole UI, and the existing Python service remains the sole
HTTP surface.

## 2. Direct entry and loopback API protection

### 2.1 Entry behavior

Opening the displayed `http://127.0.0.1:<port>/` directly loads the page.
There is no manual startup code, URL fragment, launch secret, bootstrap action,
or launch handshake.

On a valid first `GET /`, when the process has no browser session, the service:

1. Creates one process-local random session ID and CSRF token.
2. Serves the static page.
3. Sets a host-only `prtool_session` cookie with `HttpOnly`, `SameSite=Strict`,
   `Path=/`, no `Domain`, and no persistent `Max-Age` or `Expires`.

The page script automatically calls `session/status`. Loading the page only
creates a local browser session; it never grants GitHub authorization. A second
browser with an incompatible cookie receives a session-required state and may
restart the service. Tabs in the normal browser context share the same session.

The process session is deliberately ephemeral: it carries the browser-session
cookie, CSRF value, generation, pending Device Flow timers, and derived remote
state. A fresh `GET /` after process restart recreates it. Non-secret
preferences survive; a valid credential plus a successful `/user` verification
restores the account without any browser bootstrap step.

A page reload in the same browser context reuses the process cookie and session;
it does not create a second authorization identity. If that cookie is missing,
the page shows the session-required state and offers a direct page reload or a
restart of the local service. It does not create a capability URL.

`launch_web.py` prints only the base URL and opens that exact URL. Failure to
open the browser leaves the URL usable and does not expose a reusable secret.

### 2.2 Local API protection

This is the concrete protection for the loopback-only personal tool:

1. Bind only to `127.0.0.1`; reject every request whose peer is not IPv4
   loopback.
2. Require the single exact `Host` header
   `127.0.0.1:<actual-listening-port>`. Do not accept `localhost`, wildcard
   hosts, or arbitrary ports.
3. Require the exact canonical `Origin`
   `http://127.0.0.1:<actual-listening-port>` on every POST.
4. Reject multiple `Origin` or `Sec-Fetch-Site` headers. If
   `Sec-Fetch-Site` is present, it must be `same-origin`.
5. Reject any `Forwarded`, `X-Forwarded-Host`, or `X-Original-Host` header.
6. Accept API actions only as JSON `POST /api/v1/<action>`, with
   `Content-Type: application/json` and `X-PRTool-Request: 1`.
7. Require the host-only session cookie for all API actions.
8. Allow `session/status` without CSRF so a newly loaded same-origin page can
   obtain it. Every other API action requires the exact
   `X-PRTool-CSRF` token returned only by `session/status`.
9. Send no CORS headers and return `405` for `OPTIONS`. A cross-origin custom
   header therefore cannot complete a browser preflight.
10. Use `Cache-Control: no-store`, the existing restrictive CSP,
    `X-Frame-Options: DENY`, `nosniff`, and `Referrer-Policy: no-referrer`.

The CSRF value stays in a JavaScript closure for the current page; it is never
put in DOM text, browser persistent storage, a URL, a cookie set by JavaScript,
or a log. GitHub access and refresh tokens never cross the HTTP client boundary.

This protects against unrelated websites, DNS-rebinding host confusion,
cross-site form posts, and casual unauthenticated loopback requests. It does not
claim to stop a hostile process running as the same OS user, which can inspect
the user's browser or files. That residual same-user risk is accepted because
launch-secret complexity would not remove it.

This is the complete local-protection decision for the approved flow. It uses
the browser's same-origin boundary plus a process session and CSRF header
instead of a launch secret, URL token, or second authentication handshake. The
session cookie is not a GitHub credential and grants no GitHub permission by
itself.

## 3. Runtime paths and credential persistence

### 3.1 Concrete layout

Resolve the runtime root from the Python module location:

```text
<project-root>/.github-pr-tool-runtime/
  <platform>/
    auth/
      credential.json
      credential.json.lock
    logs/
      runtime.jsonl
      runtime.jsonl.1
      runtime.jsonl.2
```

Platform labels:

- `windows` when `os.name == "nt"`.
- `wsl` when running on non-Windows with `WSL_DISTRO_NAME` or `/proc/version`
  evidence.
- `macos` when `sys.platform == "darwin"`.
- `linux` for other POSIX systems.

The platform directory is isolation by runtime environment, not encryption.
Windows, WSL, macOS, and Linux copies do not intentionally reuse each other's
credential. The existing project-local `.preferences.json` remains the
non-credential preferences path. Logs move under this runtime root; no old logs
are migrated. Add `/.github-pr-tool-runtime/` to `.gitignore`.

### 3.2 Permissions and atomic writes

Reuse the restrictive Windows ACL approach from `runtime_log.py`:

- POSIX directories: `0700`; credential, lock, and temporary files: `0600`.
- Windows: reset inherited ACLs and grant only the current user. Apply and
  verify the ACL on the auth directory, temporary file, and final file.
- Reject symlinks and non-regular credential/lock paths. Use `O_NOFOLLOW` where
  available.
- Never use an absolute personal path in an API response, UI message, tracked
  file, or sanitized log.

A successful replacement uses this sequence:

1. Create/secure the platform runtime and auth directories.
2. Acquire a process mutex and the stable sidecar `credential.json.lock`.
3. Re-read the current path and compare its revision, or its absence.
4. Write the complete JSON to a same-directory temporary file.
5. Set private permissions/ACL, flush, and `fsync`.
6. Compare the current raw file/revision again while still locked.
7. Atomically `os.replace` the temporary file onto `credential.json`.
8. `fsync` the directory on supported POSIX systems and verify final
   permissions/ACL.
9. Remove the temporary file on every failure.

A failed write leaves the previous valid file or an absent path. There is no
privilege escalation, alternate store, environment-token lookup, preferences
fallback, or in-memory credential fallback.

The safety level is intentionally bounded to one personal runtime: private
permissions, a stable sidecar lock, revision compare, a same-directory temporary
file, fsync, and atomic replace. A future encryption or OS-keychain layer is not
part of this design. Atomic-write helpers may be shared with preferences only
when credential validation and permission checks stay separate; preferences are
never a credential fallback.

Deletion uses the same lock and revision check, unlinks the active path, and
`fsync`s its directory where supported. A deletion failure is reported as
`credential_delete_failed`; the session is still cleared so no further GitHub
action uses the account.

The credential is unencrypted. The UI and README must say that clearly: anyone
able to read the file as the same OS user can use the stored GitHub
authorization. Do not call it secure storage.

### 3.3 Credential schema

Use a strict JSON object with schema version `1`:

```json
{
  "schema_version": 1,
  "revision": "opaque random value",
  "account_login": "verified canonical login",
  "access_token": "opaque token",
  "token_type": "actual value or null",
  "scope": "actual value or null",
  "access_token_expires_at": "UTC timestamp or null",
  "refresh_token": "opaque token or null",
  "refresh_token_expires_at": "UTC timestamp or null",
  "saved_at": "UTC timestamp"
}
```

Rules:

- `account_login` is written only after a successful `/user` verification.
- Expiry timestamps are derived only from actual positive integer
  `expires_in` / `refresh_token_expires_in` values received from GitHub.
- Missing expiry metadata remains `null`; do not synthesize an eight-hour or
  six-month lifetime.
- Duplicate keys, invalid UTF-8, unknown schema versions, wrong types,
  malformed timestamps, non-finite values, and invalid token syntax are
  rejected without echoing content.
- Tokens are opaque bounded printable strings. They are never included in
  exceptions, API responses, UI text, or logs.
- A corrupt or incompatible file is deleted under the credential lock. If
  deletion succeeds, require fresh authorization. If deletion fails, return a
  safe storage error and do not load or silently replace it.

## 4. Device Flow, restore, refresh, switch, and logout

### 4.1 Device Flow metadata

`github_api.poll_device_flow` returns the access token and preserves these
actual response fields when present:

- `token_type`
- `scope`
- `expires_in`
- `refresh_token`
- `refresh_token_expires_in`

Validate present fields before use. Convert relative lifetimes to absolute UTC
timestamps only when received. Keep Device Flow poll deadlines as monotonic
session timers. Honor `slow_down` and the current bounded polling interval.

On successful authorization:

1. Verify the new token with `/user`.
2. Require a valid canonical login.
3. Persist the credential before making the account usable.
4. On persistence failure, clear all token/pending state and require retry.
   There is no memory-only success path.
5. Increment `generation` only after persistence succeeds, then clear derived
   repository, branch, comparison, inspection, reviewer, and create state.

Device Flow remains a short-lived, process-memory interaction: the device code,
poll deadline, and interval never enter preferences or an API response. A
restart while authorization is pending discards that flow and returns to
sign-in.

### 4.2 Restore after restart

The first authenticated `session/status` request after page entry performs the
restore:

1. Read and validate `credential.json`; never expose its contents.
2. Absent: `signed_out`.
3. Valid but near/expired access expiry with a usable refresh token: refresh.
4. Corrupt/incompatible: delete as specified, then `reauth_required`.
5. Verify `/user`, compare the returned canonical login case-insensitively with
   the stored account, and use the returned canonical spelling.
6. On identity mismatch, delete the credential and require authorization.
7. On 401/revocation, delete the credential when possible and require
   authorization.
8. On transient network failure while verifying an otherwise valid credential,
   return `verification_unavailable`; keep the file but do not mark the user
   signed in or permit GitHub actions. The user may retry.
9. Only after successful verification enter `authenticated` and load the token
   into process memory.

### 4.3 Conditional refresh

Refresh capability exists only when a valid refresh token was actually received
and has not expired. Do not infer refresh support from a default lifetime.

- Pre-refresh when a known access expiry is within 60 seconds.
- If no access expiry is known, attempt the operation; a 401 may trigger one
  refresh when a usable refresh token exists.
- Exchange only the refresh token and public client ID through GitHub. Do not
  add a client secret or broaden permissions.
- Verify identity before persisting the refreshed credential.
- Replace the credential atomically using its observed revision.
- If GitHub rotates the refresh token, persist the actual replacement. If the
  response omits a replacement, retain the previous refresh token only when its
  stored expiry is still valid.
- If refresh is absent, expired, rejected, unsupported, or persistence fails,
  fail closed and require interactive authorization. Do not use an unpersisted
  token as a fallback.
- A read request may retry once after a successful refresh. Derived data from
  the rejected token is discarded.

Because API actions are serialized, a refresh cannot race a create request
inside this server process.

### 4.4 One account, switch, and logout

Only one account and one credential file are active.

- `auth/device/start` with `switch: true` first deletes the current credential
  and clears account state. If deletion fails, do not start the new flow.
- Starting a normal new authorization when signed out writes to the single
  credential path and cannot merge or retain a second account.
- `session/logout` clears process account state and deletes only the local
  credential. It does not revoke tokens remotely and the UI must not imply
  remote logout.
- If local deletion fails during logout, report `credential_delete_failed` and
  state that restart may still find the credential. Never claim the file was
  deleted.
- Late Device Flow, restore, or refresh results are ignored if `generation`
  changed.

The practical recovery rule is: restore a verifiable credential; delete it when
possible and require fresh authorization when it is absent, corrupt, revoked,
or definitively unusable. A temporary verification outage keeps the file but
keeps all GitHub actions disabled until a retry succeeds.

## 5. Repository and remote branch selection

Use only the verified session token and existing remote API paths.

The approved target is preserved as validation data, not hard-coded product
policy: `example-owner/example-repo`, source `dev`, base `master`. The user may
select another repository or branch pair returned by the account. Target
presence is reported only after pagination is complete.

### 5.1 Repositories

`repositories/list` requests up to 100 repositories per page with bounded
pages. Use the verified account's current repository endpoint without local
visibility filtering:

```text
/user/repos?per_page=100&page=<page>
```

GitHub may return private and public repositories according to the current
credential's permissions and installation access. Preserve the returned
`private` boolean and never filter out private repositories client-side.
Validate strict same-host pagination links, page sequence, and a maximum of 20
pages. Return:

```json
{
  "repositories": [{"full_name": "owner/name", "private": false}],
  "page": 1,
  "next_page": 2,
  "complete": false
}
```

The FE accumulates and deduplicates by canonical `full_name`. A repository is
selectable only after a page for the current account returned it. No guessed
path is accepted.

For `example-owner/example-repo`:

- If returned, show its private/public marker and allow selection.
- If all pages are complete and it is absent, state that GitHub did not return
  it to this account and suggest checking account, App installation, SSO, and
  organization policy.
- If pagination is partial, say the result is incomplete and do not assert
  absence.

When the target selection is needed, the same rules apply: accumulate pages
until it is found or pagination completes. A later-page failure produces an
incomplete state rather than a false “repository missing” message.

### 5.2 Branches

`repositories/branches` uses bounded `/branches?per_page=100&page=<page>` pages
and returns:

```json
{
  "repository": "owner/name",
  "branches": [{"name": "master", "sha": "40-char-sha"}],
  "page": 1,
  "next_page": null,
  "complete": true
}
```

Require a repository returned for the current `generation`. Accumulate branch
pages and accept only loaded branch names. Base and source must both belong to
the selected repository and must be different. Changing the repository clears
all loaded branches, comparison, inspection, and reviewer verification.

For the target repository, complete loading exposes remote `master` and `dev`.
Pagination errors are explicit and do not silently treat a missing page as
proof that a branch does not exist.

## 6. Remote comparison and editable PR draft

### 6.1 Comparison source and readiness

Title and body come only from GitHub's selected base/source repository
comparison. No local working-tree inspection, local Git subprocess, local
credential helper, local remote URL, or local diff is used.

`github_api.compare` validates repository/branch syntax, fetches bounded
comparison data, captures full base/source SHAs, and checks those branch tips
again before returning. Branch movement returns `branch_changed`.

Separate two concepts:

- `comparison_ready`: stable remote SHAs, known status/ahead/behind, positive
  stable identity, and no branch movement during the request. This is required
  for PR creation.
- `truncated`: commit/file/patch display was bounded. This does not by itself
  disable PR creation because the duplicate-PR and branch-tip checks are the
  write safeguards.

This avoids an unnecessary failure when a large patch is unavailable while
still preventing creation from a stale or moving branch comparison.

The server's route state is authoritative. FE may retain a locally edited draft
for the current interaction, but it submits the current `comparison_revision`;
it cannot turn an old local draft or an incomplete display into a creatable
comparison. The server rejects a stale revision and the FE re-runs comparison
before inspection.

### 6.2 Response

`comparison/run` returns the remote comparison plus an opaque current
`revision` and editable defaults:

```json
{
  "repository": "owner/name",
  "base": "master",
  "source": "dev",
  "base_sha": "40-char-sha",
  "source_sha": "40-char-sha",
  "status": "ahead",
  "ahead_by": 3,
  "behind_by": 0,
  "commits": [{"sha": "...", "message": "..."}],
  "files": [{
    "filename": "...",
    "status": "modified",
    "additions": 1,
    "deletions": 1,
    "changes": 2,
    "patch_status": "available"
  }],
  "comparison_ready": true,
  "truncated": false,
  "revision": "opaque session revision",
  "default_title": "...",
  "default_body": "..."
}
```

Practical bounds: at most 100 commits, 300 file summaries, 2 MiB total GitHub
response data, 200,000 bytes per displayed patch, and 15,000 characters of
generated body. The editable title is bounded to 256 characters and the
editable body to 60,000 characters, matching the create contract.

For a truncated but stable comparison, the response may carry
`comparison_ready: true` with display truncation. Creation still requires a
positive `ahead_by`, stable full SHAs, a fresh inspection, and a fresh
comparison check; truncation alone does not justify a second local diff.

`comparison/file` may remain as a bounded, redacted patch-detail route. Patch
availability is display-only and is not a create prerequisite.

### 6.3 Deterministic default title/body

Generate defaults server-side from the current remote comparison:

- Title: use the first non-empty commit subject, normalized and truncated to
  120 characters; append ` (+N commits)` when more commits exist. If no usable
  subject exists, use `Merge <source> into <base>`.
- Body:

```markdown
## Summary

- First-line commit summaries, up to 20 entries, 300 characters each.

## Changed files

- File paths with status and addition/deletion counts, up to 50 entries.

Generated from the GitHub comparison of `<base>` and `<source>` at
`<short-base-sha>...<short-source-sha>`.
```

- Add one fixed note when commit or file display is truncated.

Run redaction before truncation and before response. Remove unsafe control
characters, collapse excessive whitespace, and keep only plain text values.
Commit messages, filenames, patches, and PR titles are rendered with
`textContent` or form values, never HTML.

Redact at least bearer/basic authorization values, OAuth tokens, GitHub token
patterns, private-key blocks, password/secret assignments, cookies/session
values, credential-bearing URLs, and client-secret-like assignments. Use
`[REDACTED]` and never include the original match.

At create time, scan the submitted title and body. If credential-like content
is detected, reject with `content_contains_secret`; do not silently alter or
return the risky text. Title/body are never logged.

The default generator is deterministic for the same remote comparison data. It
never uses preferences for the default text. Preferences may offer a user's
prior edit, but after a new comparison the default title/body must come from
that comparison alone.

## 7. Reviewer search, memory, and current-repository validation

Reviewer search remains repository-scoped through GitHub GraphQL
`repository.assignableUsers`. Reviewer selection is optional.

`reviewers/search` returns bounded pages:

```json
{
  "reviewers": [{"login": "octocat", "name": "The Octocat"}],
  "next_cursor": "opaque-cursor-or-null",
  "complete": true
}
```

Requests accept `{repository, query, cursor}` with a current repository already
verified for this account and a trimmed query of 1 to 100 characters. Only
returned repository-assignable logins are selectable.

Store previous repository/draft/reviewer choices in the existing
non-credential `desktop_pr_workflow` preferences. On load, previous reviewer
logins are an offer only:

- mark them `verified: false`;
- never auto-select them for create;
- never treat the preference as current permission;
- allow the user to revalidate or clear them.

Revalidation performs an exact-login `assignableUsers` search against the
currently selected repository. Only an exact returned login becomes verified in
the current session/generation. Before create, the server repeats this exact
search for every submitted reviewer. If any selection no longer matches, reject
with `reviewers_unverified`; the user must reselect or clear it. No PR write
occurs.

The preference value is only a remembered offer. It has no durable `verified`
flag: the server always treats a loaded value as unverified until a fresh
repository-scoped query returns the exact login. Clearing a reviewer removes
the current selection without requiring deletion of unrelated preferences.

Self-review is supported only by searching the current account login and
receiving it in `assignableUsers`. There is no client-side override. No
reviewer remains valid and results in no reviewer-request API call.

## 8. Matching-PR inspection and explicit creation

### 8.1 Inspection

Inspect all bounded pages of open PRs for the selected base and source:

- require the same repository for both head and base;
- require exact base ref and source ref matches;
- ignore unrelated PRs;
- return a validated GitHub PR link and number when a match exists.

`pull-requests/inspect` binds its result to the current `generation`,
`comparison_revision`, repository, base, source, and both SHAs. Any account or
selection change invalidates it.

Inspection is read-only and may be safely repeated after a transport failure;
only a later explicit create request can write. The UI must distinguish “no
match after complete pagination” from “inspection incomplete.” An incomplete
scan never proves that no duplicate exists.

### 8.2 Explicit create

The FE shows a confirmation surface containing repository, base/source, SHAs,
matching-PR result, editable title/body, and optional verified reviewers. Only
the final explicit button sends:

```json
{
  "repository": "owner/name",
  "base": "master",
  "source": "dev",
  "comparison_revision": "...",
  "inspection_revision": "...",
  "title": "...",
  "body": "...",
  "reviewers": [],
  "attempt_id": "random-16-to-128-char-id",
  "confirmed": true
}
```

The server performs these steps under the operation lock:

1. Require `confirmed: true`, a valid one-use `attempt_id`, the current
   comparison and inspection, positive `ahead_by`, and `comparison_ready`.
2. Validate and redact-check title/body.
3. Revalidate every reviewer with a fresh exact `assignableUsers` query, or
   accept an empty list.
4. Perform a fresh matching-open-PR inspection. If a match exists, return it
   and do not POST.
5. Re-fetch stable remote base/source tips and require the same SHAs.
6. Mark the inspection and attempt consumed, then send exactly one GitHub PR
   create request.
7. Store the attempt result before releasing the lock.

The lock serializes reviewer revalidation, fresh inspection, branch-tip
comparison, create, and result storage. This is a single-user tool, so one lock
is preferable to independent race subsystems. The lock does not replace the
one-use attempt ID: transport retries must be idempotent and one click must not
become multiple writes.

The FE disables the create control immediately and reuses the same attempt ID
for transport retries. A repeated attempt ID returns the stored result and
never writes again. A second attempt against a consumed inspection is blocked.

### 8.3 Outcomes

Keep PR creation and reviewer request as separate outcomes:

- `created: true`: include the validated PR number/URL and the separate
  reviewer result.
- `created: false, existing: {...}`: a matching PR appeared; no duplicate was
  created.
- `created: false, uncertain: true`: GitHub did not confirm the write. The
  attempt is consumed, no automatic retry occurs, and the user is told to
  inspect GitHub.
- A successful PR followed by reviewer-request failure still returns
  `created: true`, the PR link, and `reviewers.confirmed: false` or the safe
  reviewer error category.
- Reviewer request must never change a confirmed PR result into an apparent PR
  failure.

Any timeout, transport failure, malformed success response, 409, or 422 after
the PR request may have reached GitHub is treated conservatively as unconfirmed
or rejected-but-possibly-existing. Never state that creation definitely failed.

The user-facing result must not collapse the two writes into one success
message. PR-created/reviewer-failed, existing PR, and uncertain PR are distinct
states. If creation is uncertain, the safe next step is to inspect again, not
to click repeatedly against an unverified write.

## 9. Stable HTTP contract

All API requests are same-origin JSON POSTs under `/api/v1/`. Success and error
envelopes remain stable:

```json
{"ok": true, "data": {}}
{"ok": false, "error": {
  "code": "fixed_code",
  "message": "fixed safe text",
  "request_id": "opaque-id"
}}
```

### 9.1 Core routes

| Action | Request | Response data |
|---|---|---|
| `session/status` | `{}` | `state`, `authenticated`, `account`, `generation`, `csrf`, `reauth_reason`, `persistent_logging`. State is `signed_out`, `authenticated`, `reauth_required`, `verification_unavailable`, or `storage_error`. |
| `auth/device/start` | `{"switch": false}` | `user_code`, fixed `verification_uri`, `expires_in`, `interval`, `generation`. No device/access/refresh token. |
| `auth/device/poll` | `{}` | `state: pending`, `interval`; or `state: authorized`, `account`, `generation`. No token metadata. |
| `auth/device/cancel` | `{}` | `{"cancelled": true}`. |
| `session/logout` | `{}` | `authenticated: false`, `generation`; success implies the local credential path is absent and no remote revocation is claimed. |
| `repositories/list` | `{"page": 1}` | Repository page shape from section 5.1. |
| `repositories/branches` | `{"repository": "owner/name", "page": 1}` | Branch page shape from section 5.2. |
| `comparison/run` | `{"repository": "...", "base": "...", "source": "..."}` | Comparison, `comparison_ready`, `truncated`, `revision`, `default_title`, `default_body`. |
| `comparison/file` | `{"revision": "...", "file": "..."}` | Current redacted file detail or a fixed unavailable error. |
| `reviewers/search` | `{"repository": "...", "query": "...", "cursor": null}` | Reviewer page shape from section 7. |
| `preferences/load` | `{}` | Existing `draft` values and `verified: false`; reviewer values are only a prefill offer. |
| `preferences/save` | `{"draft": {...}}` | Saved non-secret draft values and `verified: false`. |
| `pull-requests/inspect` | Selection plus `revision` | `exists`, `pull_request` or `null`, `revision`, `comparison_revision`. |
| `pull-requests/create` | Shape from section 8.2 | Created, existing, or uncertain outcome from section 8.3, with reviewers separate. |

The contract is stable at the envelope and field-name level; builders must not
invent route aliases for the same action. `session/status` is the only
authenticated bootstrap call and is safe to call repeatedly. Every
state-changing route is POST and requires the current session plus the CSRF
header. Responses contain state and error categories, never exception strings,
raw GitHub payloads, or local paths.

| Server state/result | FE behavior |
|---|---|
| `signed_out` or `reauth_required` | Show the Device Flow sign-in action; disable repository actions. |
| `authenticated` | Load repositories and allow only server-validated selections. |
| `comparison_ready: false` | Keep PR actions disabled and offer a re-compare. |
| Incomplete inspection | Show an explicit warning; do not offer create. |
| Existing PR | Show the validated link; do not offer create. |
| `created: true` | Show the PR link and a separate reviewer outcome. |
| Uncertain write | Tell the user to inspect GitHub; never retry automatically. |

The status response may include safe display data such as account login,
generation, `persistent_logging`, reauthorization reason, and CSRF. It must not
include access or refresh tokens, device codes, cookies, credential file
contents, or raw GitHub headers.

`logs/read` and `service/stop` may retain their existing safe shapes, but their
data and local confirmations never authorize a GitHub write.

### 9.2 Stable safe errors

Use fixed categories, including:

- session/local protection: `session_required`, `csrf_rejected`,
  `invalid_origin`, `request_header_required`, `invalid_content_type`;
- authorization/storage: `github_auth_required`, `github_auth_failed`,
  `reauth_required`, `verification_unavailable`, `refresh_rejected`,
  `credential_missing`, `credential_corrupt`, `credential_incompatible`,
  `credential_read_failed`, `credential_write_failed`,
  `credential_delete_failed`, `credential_conflict`,
  `credential_permission_failed`, `runtime_directory_failed`;
- remote selection: `repository_unverified`, `branch_unverified`,
  `branch_changed`, `pagination_invalid`, `comparison_stale`,
  `comparison_unavailable`;
- reviewer/content: `reviewers_unverified`, `reviewer_validation_failed`,
  `content_contains_secret`;
- PR safety: `confirmation_required`, `inspection_required`,
  `invalid_attempt`, `invalid_content`, `github_write_uncertain`,
  `github_pr_conflict`, `github_pr_rejected`;
- remote access: `github_unavailable`, `github_access_denied`,
  `github_sso_required`, `github_rate_limit`, `github_invalid_response`.

Errors never include exception text, GitHub response bodies, tokens, cookies,
credential contents, headers, or personal filesystem paths. Each error names a
safe recovery action. Runtime logs remain allowlisted records of stage,
outcome/category, status, and duration only.

## 10. Six continuous implementation milestones

Milestones 1 through 6 are implemented continuously. No user confirmation is
required between milestones. Each milestone is an internal gate: implementation
and its focused offline tests must finish before the next begins. Final
end-to-end user acceptance occurs only after all six are complete.

Every milestone has two required parts: (a) its server-side safety tests pass
offline with synthetic data, and (b) its FE/mock integration renders the
required state without inventing alternate semantics. A screen or a mocked
endpoint alone is not completion.

| Milestone | Scope | Acceptance/verification before advancing | Dependency |
|---|---|---|---|
| M1. Persistent auth, direct entry, account, repositories | Runtime paths, credential store, direct page session, Device Flow metadata, restore/refresh, verified account, repository pages | Mocked restart restores a synthetic credential without Device Flow; missing/corrupt/write-failure/verification failure states are safe; no token reaches browser; private paginated repository list loads; direct-entry/API protection tests pass. Branch selection remains for M2. | None |
| M2. Repository and remote branches | Paginated branch selection for loaded repositories, distinct base/source checks, target `example-repo`, `master`, `dev` | Mock pages load `master`/`dev`; incomplete/partial/unsafe pagination is rejected; unloaded/wrong-repository/equal branches are rejected. Comparison remains for M3. | M1 |
| M3. Remote comparison and editable PR draft | Remote-only `comparison/run`, stable SHAs, bounded display, deterministic redacted title/body, editable fields | Mocked comparison produces expected defaults from commits/files only; no subprocess/local-file access; branch movement and secret-like content are safe; user edits survive locally until submit. Reviewer/inspect/create remain for later. | M2 |
| M4. Reviewer search and memory | Assignable-user search/pagination, unverified preferences prefill, exact repository revalidation, optional/self-review rules | Previous login appears unverified; only exact current-repository results become selectable; self-review works only when returned; stale/denied/partial/empty states are safe. Create remains for M5. | M3 |
| M5. Inspect and explicit create | Matching-PR pagination, confirmation, one-use attempts, fresh PR/reviewer/branch checks, separate outcomes | Existing PR prevents duplicates; missing confirmation blocks; repeated clicks do not double-create; uncertain write is not retried; created PR survives reviewer failure. Recovery sweep remains M6. | M4 |
| M6. Recovery and focused tests | Error-state polish, logout/switch/corrupt/delete/refresh paths, redaction/privacy sweep, complete mock integration | All six acceptance criteria have offline mock coverage; route/error contract matches FE; temporary credential/preference files and sentinel secrets do not appear in responses, logs, DOM, or tracked files. | M1-M5 |

The ownership table in section 1.1 governs the build. M1 establishes the
`server.py` contract, `runtime_paths.py`, and `credential_store.py`; M2-M5 add
one responsibility at a time through the same owners; M6 adds recovery and
privacy coverage without relaxing those boundaries. BE owns the HTTP contract
FEs consume. A helper is added only when it removes real duplicated work.

The build order within each milestone is: shared BE contract and module tests,
then FE integration, then mock browser/integration checks. A milestone is not
"finished" because the UI merely renders; its server-side safety and failure
tests must pass.

## 11. Offline verification and final authorization boundary

All automated verification for this change is offline and mocked. Use synthetic
tokens, device codes, cookies, accounts, repositories, branches, PRs, URLs,
preferences, and temporary project roots. No test calls real GitHub, Device
Flow, a credential helper, the user's browser profile, or a real PR endpoint.

The verification environment must provide Python standard-library unit tests
and the existing local web smoke harness. A mocked test may assert that no
subprocess or credential-helper call happened, but it must not read a real
credential or preference file.

### 11.1 Backend tests

| Area | Required mock checks |
|---|---|
| Runtime paths | Windows/WSL/macOS/Linux fixture labels; temporary project root; project-relative auth/log paths; `.gitignore` coverage. |
| Credential store | Absent/valid/corrupt/incompatible; duplicate keys; wrong types; malformed expiry; revision conflict; stable lock; temp/fsync/replace failure; POSIX modes; Windows ACL command fixtures; safe delete; no partial load. |
| Auth/restore | Device Flow actual metadata; missing refresh; expiry conversion; restore verification; identity mismatch; transient verification failure; refresh success/rotation/rejection/persistence failure; switch/logout; stale generation. |
| API boundary | Exact Host/Origin; forwarded header rejection; cross-site rejection; missing request header; missing/wrong session; missing/wrong CSRF; no CORS; direct page load only creates a local session. |
| Repositories/branches | First/later pages, private items, complete empty, partial later-page error, malformed/foreign pagination, page cap, target presence/absence, distinct branches, `master`/`dev`. |
| Comparison/draft | Stability, branch movement, complete/truncated display, deterministic title/body, control-character cleanup, redaction, size limits, no local Git/subprocess. |
| Reviewers/preferences | Search pagination, optional reviewer, self when returned, ignored self when absent, unverified saved prefill, exact repository recheck at create, safe preferences write failure. |
| Inspect/create | Matching PR on later page, no duplicate, confirmation required, fresh PR/reviewer/branch checks, one-use/second-click behavior, existing PR race, timeout/malformed/409/422 outcomes, PR/reviewer outcome separation. |
| Privacy | Synthetic token/cookie/code sentinels never appear in response JSON, logs, temporary names, preferences, tracked fixtures, or rendered content. Tests read only synthetic fixtures. |

### 11.2 Frontend/mock tests

- Direct load automatically requests `session/status` and never shows a startup
  code form or consumes a fragment.
- Signed-out, verifying, authenticated, reauthorization, transient verification,
  storage-error, and deletion-failure states render safely.
- Repository and branch load-more, private markers, target status, partial
  warnings, and distinct-selection validation.
- Remote comparison and editable title/body, redaction warning, truncation
  notice, and no claim of a local diff.
- Reviewer prefill is visibly unverified; revalidate/clear; optional reviewer;
  self-review only from a returned current account.
- Explicit confirmation summary, disabled duplicate click, uncertain result,
  existing PR link, and separate reviewer-request outcome.
- `textContent`/form value rendering, no `innerHTML`, no persistent browser
  auth storage, no CSRF/token in DOM/URL/logs, keyboard/focus/narrow-layout
  smoke checks.

### 11.3 Live and browser boundary

No live action is authorized in this design phase. After implementation and all
offline suites pass, live API/browser verification requires separate explicit
user authorization. PR inspection or creation then requires another explicit
authorization naming the exact repository, branches, title/body, and optional
reviewer.

Live verification may report only sanitized outcomes: operation, status/
category, counts, repository/branch names, short/full SHAs where needed, PR
number/URL after creation, and booleans. It must not expose tokens, cookies,
authorization codes, credential files, raw headers, or private browser data.

Offline tests cannot prove the registered GitHub App's live refresh support,
organization SSO/App approval, private repository availability, exact Windows
ACL behavior on the user's filesystem, or real browser handoff. These remain
explicit post-implementation verification limits, not reasons to broaden
permissions or organization policy.

Final user acceptance is intentionally simple: open the page directly, sign in
if needed, choose the repository and branches, review the remote-generated
draft and reviewer, inspect, confirm, then observe separate PR and reviewer
outcomes. It happens only after M1-M6 and offline suites pass, with separate
authorization for live GitHub actions and any real PR creation.

## 12. Requirements traceability

| Acceptance criterion | Design sections | Milestone and offline verification |
|---|---|---|
| AC1 Persistent direct entry | 2, 3, 4, 9 | M1; direct GET/session tests, mocked restart restore, no Device Flow on valid credential, reauth for unusable credentials. |
| AC2 Repository and branches | 5, 9 | M1-M2; private repository pagination, target presence, remote branch pages, `master`/`dev`, distinct selection, partial/error states. |
| AC3 Remote PR draft | 6, 9 | M3-M2 dependency; comparison display, deterministic remote-only title/body, editable fields, redaction, no local Git/local working tree. |
| AC4 Reviewer memory | 7, 9 | M4; unverified preference offer, exact repository revalidation, optional selection, self-review only when returned, clear action. |
| AC5 Explicit create | 8, 9 | M4-M5; all-page matching PR check, explicit confirmation, fresh reviewer/branch/PR checks, one-use click, no duplicate, separate outcomes. |
| AC6 Safe failures | 2-4, 6-11 | M1-M6; auth/storage/refresh/pagination/comparison/reviewer/create failures, corrupt deletion, delete failure, no token/secret leak, no account or storage fallback. |

## 13. Open design decisions and readiness

There are no remaining product or technical design choices blocking
implementation. The technical owner resolves local API protection, storage
format, redaction limits, comparison readiness, and milestone sequencing in
this document.

Explicitly resolved rather than deferred:

- Direct entry uses a loopback process session with exact Host/Origin checks,
  an HttpOnly session cookie, SameSite, a custom request header, and CSRF for
  state-changing actions. No launch secret is required.
- Credential persistence uses one project-relative, per-platform, unencrypted
  file with restrictive permissions, a stable lock, and atomic replacement.
- Reviewer memory is a non-secret prefill; repository-assignable validation is
  always fresh and repeated immediately before create.
- Remote comparison is the sole source of default title/body; local Git,
  working-tree inspection, and local credential helpers are out of scope.
- PR creation uses a serialized operation, fresh inspection and revalidation,
  explicit confirmation, and a one-use attempt ID. Uncertain writes are never
  automatically retried.

Potential live GitHub App refresh capability or organization approval is an
external verification condition. If refresh is unsupported, the approved flow
degrades to fresh authorization without adding a client secret, permissions, or
policy changes. Live validation and any real PR action remain separately
authorized.

**APPROVED / READY FOR IMPLEMENTATION.**

No application code, tests, GitHub requests, browser operations, commits,
pushes, or PR actions were performed while writing this design.
