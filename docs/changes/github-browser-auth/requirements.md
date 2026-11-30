# Requirements: Browser-Based GitHub Authorization in the Desktop GUI

## Input and problem

**Original input:** “重构项目，例如账号登录 能不能跳网页进行授权后 再进行这个gui 上github操作呢” / “Refactor the project so account login can open a browser for authorization, then perform GitHub operations in the GUI.”

No Jira key or URL was supplied; no Jira context was used and no issue was edited.

The wording asks “can it?” but also requests a project refactor and describes the desired user flow. This is treated as an **implementation request**, not a feasibility-only question. The requested outcome is that a user can authorize a GitHub account in a browser and then use that account for online GitHub actions from the native desktop GUI. This artifact defines requirements only and does not select an authorization protocol or implementation.

## Repository evidence and current behavior

- The primary application is a native Tk desktop app (`gui.py`), normally started by `打开PR工具.cmd`. It lets a user select a repository, compare branches and inspect local diffs before online actions.
- Desktop controls provide online reviewer search, **Inspect** for an existing PR, and **Create** for a PR. There is no dedicated sign-in control or desktop account-authorization flow. The desktop uses `webbrowser` to open a compare/PR link, not to initiate account authorization.
- GitHub authentication currently varies by `origin` type:
  - For a supported `https://github.com/...` origin, `server.py` reads an existing Git HTTPS credential through Git's credential mechanism and calls GitHub's API for PR inspection, reviewer search, and PR creation.
  - For SSH or other non-HTTPS GitHub origins handled by the tool, those online actions use the user's existing signed-in GitHub browser through Kimi WebBridge.
  - The CLI `login-status` command opens/inspects the browser session; it does not verify the Git HTTPS credential. Thus current sign-in/status behavior is not a single desktop account flow.
- Local Git operations are distinct from GitHub PR operations: branch listing, comparison, diffs, commit history, and the explicit remote Fetch action use Git in the selected repository. PR creation requires already-pushed branch commits; the tool does not build, commit, push, or merge.
- The legacy web UI is a separate, manually started local server (`server.py serve`, `http://localhost:8766`) with its own form and API routes in `index.html`/`app.js`. Its inspection and creation use the same backend authentication split described above. It is not the requested GUI surface.
- Repository instructions and `README.md` state that the tool does not save or display credentials, does not require GitHub CLI, and must not retry an unconfirmed PR submission automatically. Existing behavior also avoids duplicate PRs and reports reviewer failures separately.
- Existing tests cover parts of the current GitHub API/WebBridge behavior and GUI/local-Git behavior; they do not establish an end-to-end browser authorization flow returning to the desktop.

## Expected behavior

From the desktop GUI, a user can initiate GitHub account authorization, complete it in a browser, and return to the same GUI to perform the supported online GitHub actions as that authorized account. The GUI makes the authorization state and account identity apparent, and clearly reports cancellation, failure, expiry, or insufficient repository permission rather than silently using a different account or auth path.

This request is scoped to the current desktop GitHub PR workflow: inspect existing PRs, search reviewer candidates, and create PRs. Local Git operations remain separate. The legacy web interface is not being redesigned by this request.

## Scope

**In scope**

- A browser-mediated account sign-in/authorization user flow initiated from the native desktop GUI.
- Returning from successful authorization to a usable desktop session with a clear signed-in account/status.
- Using the authorized GitHub identity for desktop PR inspection, reviewer search, and PR creation on supported GitHub.com repositories.
- Clear handling of sign-out/cancel, denied authorization, expired or revoked authorization, network failure, and missing repository permissions.
- Regression coverage for the existing local Git comparison workflow and safe PR behavior.

**Out of scope**

- Reworking local Git branch selection, diff, commit history, or Fetch behavior, or adding push, commit, build, or merge capabilities.
- Redesigning the manually launched legacy web UI or its API.
- Adding support for non-GitHub.com hosting unless separately specified.
- Changing PR form content, reviewer semantics, duplicate-PR behavior, or the existing “do not retry an unconfirmed submission” rule.
- Editing Jira or using undocumented Jira content.

## Acceptance criteria

1. **Start authorization from desktop:** When not authorized, the desktop provides a clear sign-in action. Activating it opens the user's system browser to the GitHub authorization flow; the user is not asked to paste a password, personal access token, cookie, or other credential into the app.
2. **Return and identify account:** After successful authorization, the user can return to the running desktop app without restarting it. The app shows that authorization succeeded and identifies the GitHub account whose authorization is active. The app does not claim authorization succeeded when the user cancels or authorization fails.
3. **Use one authorized identity for supported desktop GitHub actions:** Once authorized, Inspect, online reviewer search, and Create use the displayed account for the selected supported GitHub.com repository, independent of whether the repository's `origin` is HTTPS or SSH. They must not silently fall back to a different saved Git credential or browser identity.
4. **Permission and session failures are actionable:** If authorization is absent, expired, revoked, denied, or lacks access to the selected repository/action, the GUI reports the failure and offers a clear route to reauthorize or correct access. Local comparison remains available when online authorization is unavailable.
5. **Account state can be safely changed:** A user can explicitly sign out or authorize a different account; after the change, subsequent desktop online actions use the newly selected account. The GUI must not present stale account status as current.
6. **Preserve PR safeguards:** Existing open PRs are returned without creating a duplicate. If submission outcome is uncertain, the tool does not automatically resubmit and instructs the user to verify on GitHub. Reviewer-request failures continue to expose the created PR link and incomplete status.
7. **Separate local Git from online PR operations:** Branch listing, local comparison, diffs, and commit history continue to work without GitHub authorization. Fetch continues to use the repository's existing Git remote behavior; no automatic push, commit, build, or merge is added.
8. **Legacy web remains outside this change:** The manually started localhost web interface retains its existing user flow and is not required to adopt or share the desktop GUI authorization state.
9. **Protect authentication material:** The app does not display or write passwords, raw access tokens, browser cookies, or comparable secrets to preferences, logs, status messages, or ordinary application output. Authorization failure diagnostics do not reveal secret values.
10. **Verification:** Unit/integration checks use mocked authorization and GitHub responses for success, cancellation/failure, expiry/permission denial, identity consistency, and uncertain PR submission. They verify local compare behavior without creating a live PR. No disposable live PR is created without explicit authorization.

## Constraints

- Keep native desktop behavior and supported repository selection intact; existing supported online operations are for `github.com` origins.
- Preserve the current separation between local Git actions and online GitHub PR actions. Branches must already be pushed for PR creation; this tool does not push.
- Keep authorization secret handling consistent with the repository's documented rule: do not save or display credentials. Do not read browser cookies or automate entry of account passwords.
- Preserve duplicate-prevention and uncertain-submission safeguards. Live PR creation is not a routine test.
- Respect existing user edits. This task authorizes a requirements artifact only; no application code or Jira issue is to be changed at this stage.

## Assumptions

- The phrasing “this GUI” refers to the native Tk desktop app rather than the separate legacy web UI.
- “GitHub operations” means the current desktop online PR features: inspect an existing PR, search reviewer candidates, and create a PR. Local Git Fetch is explicitly distinguished and remains on its current Git-remote path.
- The intended browser authorization is for GitHub.com and the desktop tool's supported repositories. The requirement concerns the user-visible flow and account consistency, not a particular OAuth/device authorization mechanism.
- Authorization should be attributable to the GitHub account visible in the desktop app and should be used consistently for the supported desktop online actions.

## Material unknowns

- Which GitHub authorization mechanism and application registration/permissions are available to this project, and whether required organization SSO approval must be handled in the browser.
- Whether authorization should be limited to a per-user local session or persisted across application restarts, and what expiry/revocation UX is expected.
- Whether the user intends browser authorization to cover the existing Fetch operation as well as PR-related online actions. This document keeps Fetch on its existing local Git remote behavior.
- Whether support is needed for GitHub Enterprise Server or for multiple GitHub accounts simultaneously; current repository evidence only documents `github.com`.
- Whether a successful PR create with reviewer assignment is expected to require one permission set or whether partial success (PR created, reviewer not confirmed) remains acceptable. Existing product behavior treats this as partial success.

## Readiness

**Requirements: READY — implementation intent is sufficiently clear for design.** The desktop authorization goal and existing distinct local Git, legacy web, and online GitHub paths are documented. Authorization protocol, persistence, and scope of Fetch remain explicit design/product unknowns; no implementation choice is made here.

**Follow-up: BLOCKED pending explicit user approval.** The readiness statement above applies only to the original request. The latest problem statement, current behavior, scope, acceptance criteria, constraints, assumptions, and open items are in [followup-requirements.md](followup-requirements.md). Do not begin follow-up design before the user approves those requirements or begin implementation before the user separately approves the design.
