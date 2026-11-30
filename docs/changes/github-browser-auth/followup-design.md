# Follow-up design: Account-backed desktop GitHub PR workflow

**Status: Ready for separate design review; not approved.** This is a proposal based on the approved follow-up requirements and inspection of the current desktop/backend flow. No implementation, tests, live GitHub requests, configuration inspection, or privacy scan has been performed for this design. Implementation, automated test execution, and the privacy scan remain blocked until the user separately and explicitly approves this design.

## Goals and preserved behavior

The desktop workflow will authenticate with GitHub Device Flow, verify the resulting account, enumerate repositories available to that verified account, choose remote branches, compare their code through GitHub, edit PR content, select repository-assignable reviewers, save settings, inspect for a matching open PR, and create only after an explicit user action when no match exists.

All desktop online operations use the same verified in-memory session. The selected repository and branches are remote identifiers returned by GitHub; no local checkout, `origin`, local refs, Git credentials, legacy web identity, or alternate account may supply or replace them. The existing local Git comparison and Fetch behavior, and the legacy web and CLI workflows, remain distinct and unchanged. Preserve existing duplicate-PR checks, create-time recheck, explicit create action, safe handling of uncertain submissions, and separate reporting of PR creation versus reviewer-request outcomes.

The reported authorization failure does not establish a root cause. Live authorization and effective app permissions remain unverified.

## Proposed user flow and states

1. **Load settings and configure sign-in.** Read the installation's ignored `.preferences.json` beside `gui.py`. The exact public Client ID member is `github_app_client_id`. This is the only desktop Client ID source. Ignore `GITHUB_APP_CLIENT_ID` and `.github-app.json` completely: do not read, forward, migrate from, or fall back to either. Resolve the file from the application installation, never the working directory, selected repository, or backend temporary/source location.
2. **Authorize and verify.** Validate the configured value before any network request. Start Device Flow, show the verification URL and user code only in the pending authorization UI, and poll with the same Client ID snapshot. On authorization, verify the token using the account identity endpoint before showing a signed-in state. Keep the token and verified login in a single GUI session-generation object in memory. A changed configuration during the flow either leaves the captured value in use or cancels the flow and asks the user to restart; it must not silently switch IDs.
3. **Choose account repository.** Fetch the authenticated account's accessible repository pages, show canonical repository identity and visibility, and allow selection. A repository not returned by GitHub cannot be typed as an arbitrary API target. When the account/session changes, clear repository, branch, comparison, reviewer, inspect, and create state.
4. **Choose remote branches and compare.** List the selected repository's remote branches, with pagination. Require distinct base and source branches from that result. Compare using GitHub's remote comparison API and display the returned change summary, file list, and available patches. No local operation may fill gaps or silently replace a missing remote branch/ref.
5. **Edit PR and reviewers.** Provide editable title and description. Search candidates through the selected repository's PR-assignable reviewer connection; only returned candidates may be selected. Allow adding/removing candidates and show empty, denied, and unavailable states distinctly. Do not label results as organization/team membership.
6. **Save, inspect, and create.** Save the selected repository, branch pair, title, body, and reviewer selections through the settings store. Inspect is read-only and matches only an open PR for the exact selected repository/base/source pair. If found, display the PR and disable Create. If none is found, make an explicit Create action available. The backend repeats the match check immediately before creating to reduce races. Inspection alone never creates a PR.
7. **Report outcomes.** Report PR creation and reviewer requests independently. If a submission times out or returns an ambiguous server failure, do not retry automatically; show that the result is uncertain and direct the user to inspect GitHub before deciding what to do. A reviewer-request failure after successful PR creation does not change the PR's success state.

## Proposed endpoints and permission blockers

These are endpoint proposals, not claims about the registered app, current permissions, or guaranteed access. Before implementation, the app owner must confirm the app type and Device Flow setting, token model, minimum permission set, installation/account access policy, and that each proposed endpoint is supported for that app. Effective permissions and organization approval/SSO behavior are currently unknown.

| Purpose | Proposed endpoint | Permission/access proposal requiring owner confirmation |
|---|---|---|
| Device Flow and identity | Existing GitHub Device Flow endpoints; then `GET /user` | Confirm that the registered app/client supports Device Flow and that its user token can verify the basic account identity. |
| Account repositories | `GET /user/repos`, follow REST `Link` pagination | Confirm which public/private repositories this app can enumerate under the user's authorization and installation policy. Do not promise repositories GitHub does not return. |
| Remote branches | `GET /repos/{owner}/{repo}/branches` | Likely repository metadata/content read access; confirm the exact least-privilege permission for this app and repository. |
| Remote comparison | `GET /repos/{owner}/{repo}/compare/{base}...{head}` | Likely repository contents read access; confirm remote ref visibility, comparison behavior, and documented response/file limits. |
| Assignable reviewers | Existing GraphQL `repository.assignableUsers` query, extended with cursor pagination | Confirm GraphQL access and the repository permission required to enumerate PR-assignable users. This is not a general member directory. |
| Existing PR inspection | `GET /repos/{owner}/{repo}/pulls` filtered to open state, base, and head | Likely pull-request read access; confirm exact permission and filtering behavior. |
| PR creation and reviewer requests | `POST /repos/{owner}/{repo}/pulls`, then `POST /repos/{owner}/{repo}/pulls/{number}/requested_reviewers` | Pull-request write access is expected; app owner must confirm and approve it. Do not request broader permissions without explicit owner decision. |

Use the fixed GitHub API host only. Build paths from validated owner/repository/branch values returned by GitHub, encode path components, and send GraphQL values as variables. Never accept arbitrary endpoint URLs from the GUI. A 403, 404, SSO/approval requirement, or missing result must be reported as an access/permission outcome without asserting a cause or using another credential.

## JSON IPC and data ownership

Keep the existing one-request/one-response JSON child-process boundary. The backend owns action validation, GitHub requests, pagination state, endpoint/path construction, typed errors, comparison completeness, matching-PR logic, and create-time safeguards. The frontend owns display, user choices, explicit save/inspect/create gestures, and the verified in-memory session. The contract is versioned by action/field shape; new fields are additive only when their semantics are defined.

Every response retains the existing envelope shape: success is `{ok: true, data: ...}`; failure is `{ok: false, error: {code, message}}`. Error messages are static, concise, and safe for display. Do not pass raw GitHub bodies, headers, exception strings, or arbitrary backend diagnostics through this envelope.

| Action | Request fields (in addition to `action`) | Successful `data` |
|---|---|---|
| `auth_begin` | `client_id` from the installation preferences snapshot | `device_code`, `user_code`, fixed `verification_uri`, `expires_in`, `interval`; codes are returned only for the authorization UI and are never logged or persisted. |
| `auth_poll` | Same `client_id` snapshot, `device_code`, `interval` | Pending state and next interval, or authorized state with access token, verified login, and expiry. The token is passed to the GUI only after identity verification. |
| `repositories` | In-memory session token and page/cursor | Repository items with canonical owner/name/full name and privacy label, plus next-page/completion state. |
| `remote_branches` | Session token, selected canonical repository, page/cursor | Branch names and stable commit identifiers returned by GitHub, plus next-page/completion state. |
| `remote_compare` | Session token, selected repository, base, source | Comparison metadata, reviewed `base_sha` and `source_sha`, changed-file items, commit summary where available, and explicit completeness/truncation indicators. |
| `remote_file_diff` | Session token, repository, base/source, file path from the comparison response | Patch/content summary or a typed unavailable/binary/oversized result; the backend revalidates the requested path against the selected comparison. |
| `reviewers` | Session token, selected repository, search query, cursor | Assignable candidates and next-page state; no manual free-form username is represented as a confirmed candidate. |
| `inspect` | Session token, repository, base, source | Exact matching open PR or `existing: null`; read-only. |
| `create` | Session token, repository, base, source, title, body, selected reviewer logins, `expected_base_sha`, `expected_source_sha` | Created PR result or matching-existing result, plus per-reviewer request outcomes. A matching PR is checked again server-side before POST; branch tips are rechecked against the reviewed SHAs immediately before submission. |

The GUI sends the session token and one-time auth data only in the captured JSON stdin payload; never in argv, environment variables, logs, settings, or ordinary UI activity text. These fields are allowed only on the actions that require them. Backend actions reject absent or malformed session credentials and never fall back to Git credentials, local `origin`, browser/WebBridge state, or environment configuration. A stale response from a previous sign-in generation is discarded. Clear pending code, token, identity, repository selection, and dependent state on sign-out, expiry, denial, cancellation, account switch, malformed identity, or failed verification.

### Pagination and remote comparison

The backend follows GitHub pagination safely, using the provider's page/cursor continuation rather than guessing that one page is complete. It validates continuation links/cursors against the fixed API host, detects repeated cursors, and applies bounded page and response sizes. The GUI may request pages incrementally, but it must distinguish incomplete/loading results from a complete empty list. Rate limits and transient errors offer retry without silently presenting partial data as complete.

For comparison, use the remote compare endpoint's returned refs, commits, files, and patch fields only. Check API-documented file/page limits and whether the file list is complete. If GitHub omits or caps content, label the comparison incomplete and disable Create until a complete comparison is available; do not infer completeness from a nonempty response. Binary, oversized, or unavailable patches are individually labeled and are not represented as full text. Bound diff display and response sizes; if a safe complete result cannot be obtained, fail clearly and offer no local comparison fallback.

## Settings schema and compatibility

The existing ignored `.preferences.json` remains the single local settings file. Add/retain this top-level member:

```json
{
  "github_app_client_id": "<public-client-id>",
  "desktop_pr_workflow": {
    "repository": "<canonical-owner-and-repository>",
    "base_branch": "<selected-base>",
    "source_branch": "<selected-source>",
    "title": "<draft-title>",
    "body": "<draft-description>",
    "reviewers": ["<selected-login>"]
  }
}
```

The strings above are schema placeholders, not configuration values. The `preferences_store.py` module is the only code allowed to parse or write this file. It preserves every existing supported setting and the Client ID when changing workflow fields; it changes only explicitly requested settings and does not rebuild the file from a partial UI payload. The GUI resolves the store path from its installed module location, not the current directory or a backend location. The desktop backend receives needed settings through IPC and does not independently select a different preferences file. Existing non-desktop callers must use the same store module rather than implementing a second serializer.

Parse strict UTF-8 JSON, reject duplicate object keys and a non-object root, and validate known fields. Missing, unreadable, malformed, invalid, or blank Client ID configuration fails before authorization with fixed setup guidance. Do not treat syntax validation as proof the ID is registered. On any unreadable/malformed file or save conflict, fail closed and do not replace it with defaults. Use a same-directory temporary file, an inter-process write lock, and atomic replacement; preserve supported and unknown existing members, and clean up temporary files. Save only after successful parse and validation. Store no token, device code, user code, private key, or credential. The repository/branch/reviewer selections and PR draft fields are local preferences; they are not added to tracked source or logs.

Keep web and CLI authentication/configuration behavior separate. Do not use the legacy desktop local-folder value as the online repository identity. The desktop local Git compare and Fetch remain available as local operations, but their results do not populate or authorize remote PR operations. `app.js` and `index.html` remain on their existing legacy workflow unless a later approved requirement changes it.

## Errors, edge cases, and security

| Condition | Required behavior |
|---|---|
| Missing/blank/invalid Client ID, malformed preferences, duplicate keys, unreadable file, or failed save | Fixed setup/settings message; no authorization request on invalid config; no destructive overwrite; local Git use remains available. |
| Device-code start, token poll, or identity verification HTTP failure | Clear pending/verified state as appropriate; concise next step; sanitized runtime diagnostic with stage, fixed host/path, status and canonical reason when an HTTP response exists, and allowlisted OAuth error code/description when recognized. |
| No-response transport failure | Log a fixed transport exception class/category and stage; do not fabricate an HTTP status or include a raw exception message. |
| OAuth denial, expiry, cancellation, malformed identity, or stale response | Remain signed out, clear pending state, discard stale replies, and do not list repositories or run online actions. |
| Empty/denied/partially paged repository or branch list | Distinguish a complete empty list from loading, permission denial, and incomplete/error state. Never substitute local values. |
| Same base/source branch, missing or inaccessible ref, or ref changed during compare | Reject the pair or invalidate comparison and require a fresh remote comparison; no local refs as substitute. |
| Oversized, capped, binary, or omitted patch | Bound rendering; mark partial/unavailable explicitly. Do not claim a complete diff or enable Create with an incomplete comparison. |
| Reviewer search empty, denied, or partial | Explain that results are repository-assignable candidates only; allow retry/load-more; do not treat unreturned/free-form users as validated candidates. |
| Existing open PR | Display the exact match, expose its link, and disable Create. Closed/merged PRs are not matches under the accepted open-PR definition. |
| Concurrent create/race or duplicate validation | Recheck immediately before create; translate a matching duplicate/race result into an existing/duplicate outcome when verifiable. Never retry automatically. |
| PR create succeeded but reviewer request failed | Preserve successful PR result and report each reviewer outcome separately. |
| 401/403/404/422, rate limit, or 5xx | Map to safe session, access, validation/duplicate, rate-limit, or uncertain-write categories. Do not disclose raw response data or infer unverified app/SSO causes. Uncertain writes require a user-directed follow-up inspect. |

Runtime diagnostics use a dedicated, bounded, access-restricted application log. Auth diagnostics may contain only a fixed stage, fixed endpoint host/path, numeric HTTP status and locally mapped reason, recognized OAuth code plus a locally authored safe description, and a transport exception class from an allowlist. Never log response bodies, raw OAuth descriptions/reasons, headers, request payloads, client IDs, tokens, private keys, device/user codes, account identity, local paths, repository/branch/reviewer identifiers, raw exception strings, or tracebacks. The user code may appear only in the pending authorization UI; it must not appear in error UI or logs. Keep access token in GUI memory only; never persist it, put it in a command line/environment variable, or emit it in stdout/stderr. Do not log normal pending polls. If logging is unavailable, show the actionable error without falling back to project/repository/console logs.

## Ownership and sequencing

Each shared file and contract has one accountable owner. The backend owns the API/IPC contract; the frontend consumes it without redefining backend semantics.

| Owner | Files or integration point | Responsibility |
|---|---|---|
| BE | `server.py` | Device Flow and identity verification; fixed-host GitHub API client; pagination; remote repository/branch/compare/reviewer/inspect/create actions; typed errors; duplicate and uncertain-write safeguards. Sole owner of backend IPC response/action semantics. |
| BE | New `preferences_store.py` | Sole parser/writer for `.preferences.json`; strict schema/duplicate-key handling, preservation, atomic and locked saves, install-relative path API. Both GUI and legacy callers use this module; neither implements a second file serializer. |
| BE | `test_server.py` | Mocked endpoint, permission/error mapping, pagination, comparison completeness, identity binding, inspect/create race, reviewer outcomes, and no-network tests. |
| FE | `gui.py` | Account-backed desktop UI, verified session state, token-in-memory lifecycle, repository/branch selection, remote diff rendering, title/body and reviewer UI, Save/Inspect/Create gating, safe user messages, and installation-relative store invocation. Preserve separate local Git/Fetch behavior. |
| FE | `test_gui.py` and the existing Windows GUI smoke test | GUI state, settings round trip, stale-session behavior, remote workflow presentation, and platform smoke coverage. |
| FE | `README.md` | Setup instructions naming `.preferences.json` beside the installed GUI, exact `github_app_client_id` member, sole-source precedence, public-ID-only limitation, and approval/setup caveats. |
| FE | `.gitignore` (only if an approved implementation needs a change) | Keep local preferences and temporary settings files ignored; do not add local values. |
| No feature edits | `app.js`, `index.html`, `test_branches.py`, launchers, local ignored files, Git history | Preserve legacy/local workflows; include relevant surfaces in regression/privacy verification. |
| Coordinator | `followup-design.md`, later privacy-scan report | Maintain this approved decision record; conduct the authorized read-only scan and report only safe locations/categories and coverage gaps. |

Sequence after separate design approval: (1) resolve the app-owner blockers below and confirm endpoint/permission assumptions; (2) BE implements the settings helper and finalized backend contracts, with mocked BE tests; (3) FE integrates GUI and settings store against the contract; (4) run agreed automated/regression checks; (5) execute the required read-only privacy scan and report gaps. Keep each shared interface owned as above; coordinate any contract change before either side implements it. Approval of this design does not approve live GitHub requests or writes.

## Verification plan (not executed)

| Acceptance criteria | Planned verification |
|---|---|
| 1–2: sole Client ID source and settings preservation | Use synthetic values and temporary preference files. Prove only the installation-local preference controls Device Flow despite conflicting environment/legacy config and different CWD, selected repository, WSL distribution, or backend location. Exercise missing/blank/invalid ID, malformed/unreadable/non-object/duplicate-key files, and preservation of existing settings while saving each workflow field. Assert no request on invalid configuration and no overwrite after parse/save failure. |
| 3: project privacy scan | Execute only after separate design approval. Use the read-only plan below; report safe locations/categories and coverage gaps, never values or excerpts. |
| 4–5: sanitized diagnostics and auth success | Mock representative start/poll/identity HTTP failures, OAuth outcomes, malformed/oversized response, and no-response transport error. Use synthetic sentinels. Assert detailed safe runtime diagnostics, concise actionable UI, no raw body/header/payload/exception, and no sentinel, token, code, ID, identity, or path in logs/UI errors. Separately mock full success through identity verification; this is not live verification. |
| 6: verified identity binding | Mock success, cancellation, denial, expiry, malformed identity, account switch, and stale responses. Assert only verified sessions are signed in; every online action uses that session; clearing/switching invalidates all dependent state; no credential/local-origin/web fallback. |
| 7: account repository chooser | Mock multiple pages, empty result, permission denial, rate limit, malformed/repeated continuation, and mid-pagination failure. Assert canonical API-provided selections, completion state, retry behavior, and no local checkout/origin use. |
| 8: remote branches and comparison | Mock paginated branches, distinct and same branch, missing/inaccessible/ref-changed cases, empty diff, complete diff, omitted/binary patch, and API file/page caps. Assert remote-only content, explicit truncation/completeness, and Create disabled for incomplete comparison. |
| 9: reviewer search | Mock cursor pages, empty/denied/error responses and selected/removal flows. Assert only assignable candidates for the selected repository are selectable, no team/member-directory claim, and reviewer writes are separately reported. |
| 10: save current settings | Save/reload repository, both branches, title, body, and reviewer selections with existing settings and Client ID present. Assert no token/device/user code is persisted, malformed/unreadable preferences are preserved without overwrite, and the local store path is independent of CWD/backend location. |
| 11–12: inspect/create safeguards | Mock exact open match, no match, closed/merged PR, pagination, create-time race/duplicate, success, permission/validation denial, rate-limit, timeout/5xx uncertainty, and reviewer-request partial failure. Assert Inspect has no writes; Create requires explicit UI action and complete comparison; backend rechecks; no automatic retry; PR and reviewer outcomes remain distinct. |
| 13: workflow separation | Run local Git/Fetch and legacy web tests independently. Prove remote account flow works without a checkout and does not change local/legacy behavior. Run Python unit tests and the existing Windows GUI smoke test after implementation approval; report any platform-unavailable test as unrun. No live write is part of automated tests. |

## Required read-only privacy scan — planned, not run

After separate explicit approval of this design, perform the project-wide, read-only scan required by the approved requirements. Do not run it during this design task. Include all current project files, not only tracked source:

1. Inventory and scan tracked, staged/index, untracked, ignored, hidden, generated, and cached project files, including local preferences/configuration, scripts, docs, fixtures, logs, images and embedded metadata. Inspect symlink metadata without following external targets; report inaccessible, unsupported, or unexpandable content as a gap.
2. Separately inspect all locally available Git history and metadata: every available ref and reflog, `HEAD`, stashes, cached remote-tracking refs, reachable and locally available unreachable objects, snapshots/trees, deleted or renamed content, commit/tag messages and metadata, ref names, and repository-local configuration. Do not fetch, rewrite history, or modify objects, refs, index, or worktree.
3. Keep scanner inputs and findings private. Report only safe file/revision/field locations, data categories, coverage counts, and unresolved gaps. Never output values, excerpts, raw matches, local/private paths, account/repository/branch identifiers, credentials, or identifier-derived masks. Confirm `.preferences.json` remains ignored and inspect it for prohibited secrets/tokens without revealing contents. Do not edit ignored configuration or historical objects. Present proposed cleanup separately for explicit user direction.

## Blockers and approval gates

- **App-owner confirmation is a blocker before implementation of live API behavior:** confirm app type and Device Flow availability; token/user-identity model; least-privilege permissions and effective access for repository listing, branch listing, comparison, PR read, PR write, and reviewer requests; installation/account access policy; and API response/pagination limits. These are proposals, not verified facts. Do not expand permissions or claim access until confirmed.
- **Separate design approval is required before implementation, automated tests, or the privacy scan.** Approval of the revised requirements or permission to write this design is not approval of this design. Readiness, silence, or a passing review is not approval.
- **Live read-only GitHub requests require separate explicit user go-ahead plus confirmed app and test context.** Live PR creation or reviewer-request writes require their own separate explicit approval and an agreed side-effect/cleanup plan. No live request or write is authorized by this design.
