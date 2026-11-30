# Design: Browser-Based GitHub Authorization in the Desktop GUI

> **Follow-up design:** [Desktop GitHub Device Flow configuration, diagnostics, and privacy](followup-design.md). The follow-up proposes `.preferences.json` as the sole Client ID source, sanitized runtime diagnostics, and separate working-tree and Git-history privacy scans. It is ready for review, not approved for implementation. The original design below remains the baseline for unchanged behavior.

## Readiness and decision

**Design readiness: READY WITH A RELEASE/IMPLEMENTATION BLOCKER.** The desktop flow and backend contract can be implemented without changing the legacy web UI. The recommended feasible flow is GitHub App Device Authorization (public client): the GUI opens GitHub in the system browser, displays the one-time user code, and polls while the user authorizes. It needs no callback listener, client secret in the desktop app, pasted password/PAT, cookie access, or browser automation. GitHub's API can then use a user access token for the existing PR operations.

**Blocker before end-to-end implementation/release:** the repository contains no GitHub App registration or product owner decision for its app identity. An app owner must register/provision a GitHub App, enable Device Flow, determine who installs/approves it, provide its public client ID, and approve the minimum permissions/repository-access policy below. The client ID is not a credential, but inventing one or assuming a production app/organization policy would make the flow unusable. Do not ship a client secret. The design may be implemented behind an explicit unconfigured state, but it cannot be verified against GitHub until this blocker is resolved.

Session persistence is resolved conservatively for this design: authorization is **in-memory for the lifetime of the running GUI only**. Closing/restarting the app requires sign-in again. This avoids inventing token persistence contrary to the repository's no-saved-credentials rule. If persistence across restarts is later required, treat it as a new decision requiring an approved OS credential-store design; do not put a token in preferences or a file.

## Behavior and flow

1. On startup the GUI is unauthenticated; it shows **Sign in to GitHub** and no account identity. Local repository selection, branch listing, comparison, diffs, history, and Fetch remain available without authorization.
2. Sign-in asks the backend to start a device authorization. The GUI opens only the returned HTTPS GitHub verification URL with the system browser and displays the short user code, expiry, and Cancel action. If opening the browser fails, the same verified URL remains available to open/copy. The GUI polls asynchronously at the returned interval; it honors `slow_down`, `authorization_pending`, and expiry, and never blocks Tk's event loop. Cancel discards the device code and stops polling; no success state is shown.
3. On token response, the backend validates it with `GET https://api.github.com/user` and returns the account login plus the token over the existing captured subprocess pipe. The GUI sets account state only after this validation. The raw device/access/refresh token, if returned by GitHub, must remain transient and in memory; never render it, include it in activity/status text, errors, preferences, logs, command arguments, or inherited stdout/stderr. Do not request or retain a refresh token for this session-only design; expiry requires reauthorization.
4. **Sign out** immediately clears the GUI's token, login, and pending device code from memory and resets the account indicator. It is local sign-out; without a client secret the desktop cannot promise server-side token revocation. Tell users that they can revoke the app authorization in GitHub settings if they need remote revocation. Starting sign-in while signed in is an explicit account switch: clear the previous token/status before starting; only adopt the new identity after verification. Never silently keep/use the previous account after a failed switch.
5. Inspect, reviewer search, and Create use the same in-memory user token and the selected repository's GitHub.com owner/repository, regardless of HTTPS or SSH `origin`. No desktop PR action may fall back to Git's saved HTTPS credential, Kimi WebBridge, or the browser's signed-in identity. Validate the selected origin as a supported github.com repository before issuing API requests. A missing token returns `github_auth_required`; a non-GitHub.com origin is an explicit unsupported-host error. Local Git operations and explicit Fetch continue on their existing Git/remote path.
6. Existing duplicate prevention, submission-uncertainty behavior, and reviewer partial-success behavior remain unchanged. An expired/revoked token clears the GUI's stale identity and requires sign-in; a permission/SSO failure gives a repo/action-specific correction or reauthorization route without switching identities.

## Feasibility, least privilege, and credential safety

Use a **GitHub App**, not a classic OAuth App `repo` scope and not a PAT. Device Flow suits a native desktop app because it avoids a localhost callback and desktop-held client secret. Enable device flow in the registered app. Configure only **Pull requests: read and write** for the selected repositories (needed to inspect/create PRs and request reviewers); GitHub App Metadata read is the minimal repository metadata access. Prefer installation limited to explicitly selected repositories over all repositories. Confirm whether the current GraphQL `assignableUsers` reviewer query works with these permissions before adding any permission. Add the smallest necessary permission only if a focused test proves it is required; retain manual username entry as the existing fallback. Use the user token for `GET /user` and show only `login` as account identity. Organization policy/SSO may require a browser-side app approval or installation; surface GitHub's denial/SSO result and do not bypass it.

Token-handling constraints:

- TLS-validated HTTPS only; accept only GitHub's expected authorization/API hosts and reject redirects for authenticated API requests so an Authorization header cannot be forwarded elsewhere. Do not log request/response bodies or authorization headers.
- Device code, access token, and any refresh material travel only in memory and internal JSON stdin/captured-stdout IPC between the GUI and its existing short-lived backend child. Do not place them in argv, preferences, environment variables, crash text, activity records, or user-facing output. Backend stdout must remain captured by `gui.py` and parsed as protocol data, never inherited by a console. Sanitize failures; never include raw GitHub response bodies or token-bearing URLs.
- Authenticate every desktop PR API request from the GUI-held token. Do not treat Git credential availability or browser login as evidence of this desktop account. Keep auth data out of `.preferences.json`; only non-secret UI preferences may continue to be saved.
- The GUI's memory is the session boundary; clear state on sign-out, account-switch start, expiry/401, and application exit. Do not claim server-side revocation on local sign-out.

## Backend/frontend ownership and sequencing

| Owner | Files / integration points | Responsibilities |
|---|---|---|
| **BE** | `server.py`, `test_server.py` | Add device-flow HTTP client and response validation; accept the public client-ID configuration; add the desktop-only auth actions below; implement a desktop GitHub API client that accepts the supplied token and validates GitHub.com origin; map API failures to secret-safe `ToolError`s; preserve `serve`/legacy web and CLI authentication behavior. `desktop_action` is the authoritative JSON contract owner. |
| **FE** | `gui.py`, `test_gui.py` (Windows Tk smoke test) | Add signed-out/signed-in identity display, Sign in/Cancel/Switch/Sign out controls, user code and expiry UI, async polling through existing worker/queue and Tk `after`, and transient token storage/injection for the three online actions only. Clear identity on auth/session failures and keep local operations operable. Do not write auth fields via the preferences action. |
| **FE** | `README.md` | Update the desktop-auth description and explain session-only sign-in/local sign-out. Do not rewrite legacy web behavior documentation beyond correcting desktop-specific text. |
| **No change** | `app.js`, `index.html`, `打开PR工具.cmd`, `.preferences.json` | Legacy web UI, launcher, and stored user preferences are not part of this feature; no authorization token/config is stored there. |
| **Contract point** | `desktop_action` JSON stdin/stdout protocol in `server.py` | Owned by BE. FE consumes it from `gui.py`; no separate shared source file. Both builders must use the exact schema below. BE lands the contract/actions before FE wires controls, or coordinate an atomic integration; FE must not invent alternate fields or edit `server.py`. |

Sequencing: (1) resolve/provision GitHub App registration and permission policy; (2) BE implements and mocks device-flow/API contract plus tests; (3) FE implements controls and transient session lifecycle against that contract; (4) update README and run backend, GUI/unit, and Windows smoke checks. FE can develop against mocks before app registration, but live authorization is blocked until step 1. No file has two owners.

## Desktop API contract

All actions continue through the existing `python server.py desktop` JSON-over-stdin protocol. Error responses retain the existing `{ok:false,error:{code,message}}` envelope. New actions are desktop-only; do not route the legacy `serve` API through them.

- `{"action":"auth_begin"}` → `{device_code, user_code, verification_uri, expires_in, interval}`. `device_code` is internal-only, transient, and not shown/logged. GUI displays the user code and verified URI.
- `{"action":"auth_poll","device_code":"...","interval":...}` → pending `{state:"pending", interval}`; success `{state:"authorized", access_token:"...", login:"...", expires_in:...}` only after a successful `GET /user`; terminal OAuth errors map to safe codes. The GUI starts with the `interval` from `auth_begin` and sends back the latest interval on each poll so GitHub's `slow_down` increment survives the existing fresh-process-per-action backend. On `slow_down`, return pending with the increased server-recommended interval. Never return tokens in an error.
- Cancel is local to FE: drop the device code and stop scheduled polls. Remote device-code expiry is bounded by the server's `expires_in`; no token is issued or represented as authorized on cancellation.
- `{"action":"auth_identity","github_token":"..."}` is optional for revalidation if needed; if used, it must only return `{login:...}` and safe errors. Prefer validating identity in the successful poll so the GUI need not make a second action.
- Existing online actions `inspect`, `reviewers`, and `create` accept a transient `github_token` property. BE consumes it without saving it. They retain existing result schemas (`existing/url`, `reviewers`, `created/reviewers_confirmed/message`). Missing/invalid token fails before any API operation. The GUI injects the token only for these actions; `branches`, `compare`, `patch`, `fetch`, `config`, and `preferences` do not receive it.

Expected GitHub endpoints: device-code start `POST https://github.com/login/device/code` with the registered public `client_id`; poll `POST https://github.com/login/oauth/access_token` with `client_id`, `device_code`, and `grant_type=urn:ietf:params:oauth:grant-type:device_code`; account identity `GET https://api.github.com/user`; existing PR operations remain `GET /repos/{owner}/{repo}/pulls`, GraphQL `repository.assignableUsers`, `POST /repos/{owner}/{repo}/pulls`, and `POST /repos/{owner}/{repo}/pulls/{number}/requested_reviewers`. Use GitHub's documented API media/version headers and bounded timeouts. Never follow authenticated API redirects.

## Failure and migration behavior

| Condition | Backend/GUI behavior |
|---|---|
| App not configured | Sign-in is disabled or returns a clear `github_app_unconfigured` message; no local-credential fallback. This is the current implementation gate. |
| User cancels, denies, or closes browser | Keep signed out; explain that authorization was not completed; allow retry. Do not show a stale/false success. |
| Device code expires, network/rate limit, malformed token or identity response | Stop polling; keep signed out; safe, actionable error and retry path. No code/token in message. Respect polling interval and server `slow_down`; use bounded request timeouts. |
| API 401 / revoked / expired | Clear local session and login label, report that sign-in expired/revoked, offer reauthorization; do not retry an online write automatically. |
| API 403 / SSO / missing app installation or repository permission | Preserve current account identity but report repository/action permission and organization-approval guidance; no alternate auth source. Distinguish rate limits from permission failures. |
| API 404 | Report inaccessible/missing repository without leaking private repository details; check selected origin and app installation access. |
| Reviewer lookup denied/unavailable | Preserve current manual reviewer entry; do not broaden permissions silently. |
| Create returns existing PR | Return its link; never create a duplicate. |
| Create write outcome uncertain (timeout, 5xx, invalid/missing response) | Return current `submission_unconfirmed` equivalent with compare/PR verification guidance; no automatic resubmit. If PR exists but reviewer request fails, return link and incomplete reviewer status, as today. |
| HTTPS, SSH, GitHub Enterprise, or non-GitHub origin | For GitHub.com HTTPS and SSH, use the same app token. Unsupported host/remote is a clear error for PR online actions; no Git credential or browser bridge fallback. Local comparison remains available. |
| Sign out/account switch | Forget local token and pending flow immediately; account label becomes signed out. Remote authorization is not claimed revoked. New account is active only after successful device authorization and `/user` verification. |

Migration is additive and desktop-only. Do not modify the legacy web routes, existing `.preferences.json` schema, CLI `login-status`, branch/diff/fetch implementation, launcher, or PR form semantics. Existing saved Git credentials remain untouched but cease to be an auth source for the three desktop PR actions after this change. Existing SSH WebBridge behavior remains only where it is already used outside the new desktop PR path. This intentionally causes unauthenticated desktop PR actions to ask for this app's explicit sign-in rather than quietly using a different identity.

## Acceptance criteria and focused verification

| Requirement acceptance | Focused verification |
|---|---|
| 1–2: browser sign-in, return to same running GUI, visible verified identity | Mock device-code issue, poll-pending then success, `/user` login; assert browser URL opened, code shown, polling is asynchronous, identity changes only after success, and cancel/denial/expiry never displays signed-in. Test failed browser launch/manual URL path. |
| 3: one identity for HTTPS and SSH GitHub.com origins, no fallback | For each origin type, mock Inspect/reviewer/Create and assert the same supplied token is the only Authorization value; assert Git HTTPS credential/WebBridge functions are not called. Missing token and unsupported host fail before API calls. |
| 4: expiry, revoke, denial, permission, SSO, local compare | Mock OAuth errors; API 401/403/404 with/without SSO/rate limit; assert safe distinct UI messages, session invalidation on 401, no fallback, and branch/compare/patch still work without auth. |
| 5 and 9: sign out/switch, no secret persistence/leak | Assert sign-out clears token/login/flow, switching clears old identity before new auth, preferences omit token/device code, activity/status/error strings and captured ordinary output do not contain sentinel secrets. Confirm app restart begins signed out. |
| 6: duplicate/write safeguards and partial reviewer result | Keep existing duplicate and uncertain-create tests; add tests through the token-backed desktop path proving no POST on existing PR, no automatic retry after uncertain POST, and PR link plus incomplete result on reviewer failure. |
| 7–8: local work and legacy web unchanged | Run `python3 -B -m unittest test_server test_branches`; keep or extend `test_gui.py` for unauthenticated local branch/compare behavior. Assert legacy `serve` routes retain their present auth split and no auth token is saved/shared. Run the existing Windows GUI smoke test where Tk/repository prerequisites are available. No live PR creation. |

Tests must use mocked GitHub responses and deterministic fake browser/polling behavior; do not require a GitHub account, create a live PR, or print real tokens. Test app permission behavior on a dedicated test app/repository before release, including organization SSO/install approval. The existing GUI smoke script is environment-dependent and covers repository/branch/comparison UI, not authorization; add a focused mock-based GUI test rather than making the smoke test depend on interactive browser consent.

## Open decisions / limits

1. **Blocking:** GitHub App owner, client ID, Device Flow setting, installation/selection policy, and permission approval as stated above.
2. Session behavior is intentionally per-process; persistence across restarts is not part of this design. If stakeholders require it, stop and approve an OS-backed secret-store/token-refresh design before implementation.
3. Local sign-out forgets the token but does not revoke the server-side grant. If remote revocation is a requirement, it needs a separate safe revocation design and an authorized app-side mechanism.
4. GitHub Enterprise Server and authorization for local Fetch are explicitly out of scope.
