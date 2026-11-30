# Implementation review

Local project identifiers in this document have been anonymized.

## Round 1 — 2026-11-20

**Verdict: CHANGES_REQUIRED**

Reviewed the requested implementation scope (`server.py`, `test_server.py`, `gui.py`, `test_gui.py`, `README.md`) against `requirements.md` and the final `design.md`, including the `auth_poll.interval` amendment recorded in `coordinate-log.md`. The separate untracked `example-project.iml` file is outside this task scope and was left untouched.

### Findings

1. **GH-AUTH-R1 — P2 — Desktop session is not cleared for an API 401 carrying an SSO header.**  
   **Location:** `server.py:670-674`; `gui.py:377-379`  
   **Owner:** BE (`server.py`; error contract).  
   **Impact:** `GitHubAPI.request_json` classifies 401/403/404 with `X-GitHub-SSO: required` as `github_sso_required`. The GUI only clears its active token and account label for `github_auth_failed` or `github_auth_required`. Thus an API 401 can leave a rejected token displayed as the current account, contrary to the session-expiry/revocation requirement and design.  
   **Expected correction:** Preserve actionable SSO guidance, but make an API 401 explicitly invalidate the desktop session (for example, return the session-invalid error code the GUI already handles, with a safe message that also points to SSO/app approval). Keep 403/404 SSO permission failures distinct. Add a regression test for 401 with the SSO header asserting the session is cleared.

2. **GH-AUTH-R2 — P2 — Reviewer-request 401 is swallowed as ordinary partial success.**  
   **Location:** `server.py:744-747`  
   **Owner:** BE (`server.py`; desktop result contract).  
   **Impact:** After PR creation, `create()` catches every `ToolError` from reviewer requests and returns `created: true, reviewers_confirmed: false`. If GitHub returns 401 because the desktop token was revoked/expired between the PR create and reviewer request, the GUI receives a normal result and retains the stale token and account identity. The created PR link and partial-success behavior are correctly preserved, but session invalidation is lost.  
   **Expected correction:** Preserve the created PR URL and incomplete-reviewer result while signaling that the token was rejected (using an explicit invalidation field or an equivalent structured result); have the GUI clear the session when consuming that signal. Add a token-backed create test for reviewer-request 401 that checks both the PR link/partial status and invalidation.

3. **GH-AUTH-R3 — P2 — Windows-to-WSL backend does not receive the documented client-ID configuration.**  
   **Location:** `gui.py:68-79`; `server.py:484-488`  
   **Owner:** FE (`gui.py`; backend invocation/config handoff).  
   **Impact:** When the Windows GUI operates on a WSL repository, `backend()` invokes the Python child with `wsl.exe` but does not forward `GITHUB_APP_CLIENT_ID`. The backend reads only its own `os.environ`, and arbitrary Windows environment variables are not automatically imported into WSL unless explicitly passed/configured. Consequently, setting the variable in the environment launching the GUI as documented in `README.md` can still produce `github_app_unconfigured` for WSL repositories, despite WSL being a supported repository mode.  
   **Expected correction:** Forward the non-secret public client ID safely into the WSL child (or document and implement a reliable WSL-side configuration path), without adding it to command-line arguments or persisting it. Add a mocked Windows/WSL invocation test that verifies `auth_begin` reaches the child with the configured client ID.

### Verification and limitations

- `python3 -B -m unittest test_server test_branches` in WSL: **passed, 35 tests**.
- `python -B test_gui.py --unit` with Windows Python 3.12.10: **passed, 8 tests**.
- The same GUI unit command under WSL could not import `tkinter`; the actual Windows Tk repository smoke test was not rerun (the implementation report says it is blocked by temporary Git-directory initialization).
- `git diff --check` returned non-zero and flagged the added README lines as trailing whitespace. `README.md` is CRLF in both the index and working tree; this appears consistent with line-ending handling, but the check did not pass in this environment.
- No live GitHub authorization or PR was attempted. GitHub App registration, permissions, installation policy, and live authorization remain the documented release blocker. The current unit tests do not exercise the 401/SSO invalidation paths or Windows-to-WSL client-ID handoff identified above.

## Round 2 — 2026-11-20

**Verdict: PASS**

Reviewed the final implementation in `server.py`, `test_server.py`, `gui.py`, `test_gui.py`, and `README.md` against `requirements.md`, the final `design.md`, and `coordinate-log.md`. The separate untracked `example-project.iml` remains outside this change and was not modified.

### Round 1 findings

- **GH-AUTH-R1 — Resolved.** Desktop API 401 responses, including SSO-header 401s, now map to `github_auth_failed`, which clears the current GUI session. SSO 403 remains a distinct permission/approval error that retains the account identity. Backend regression coverage asserts safe guidance without exposing the SSO URL or token.
- **GH-AUTH-R2 — Resolved.** Reviewer-request 401 after PR creation returns `session_invalidated: true` while preserving the PR URL and incomplete reviewer status. The GUI consumes the signal only for the matching auth generation, retaining the created link and not clearing a newer session. Tests cover partial success and stale-result handling.
- **GH-AUTH-R3 — Resolved.** Windows-to-WSL `auth_begin` and `auth_poll` forward only the public client ID through child-only `WSLENV`; it is not placed in argv and the parent environment is unchanged. Coverage exercises same- and cross-distro invocation modeling and confirms non-auth actions do not receive the forwarding.

No new actionable findings. The implementation meets the reviewed acceptance criteria: explicit browser device authorization and verified identity; one token-backed path for desktop Inspect, reviewer search, and Create on supported HTTPS/SSH GitHub.com origins; no Git-credential/WebBridge fallback; session clearing and actionable permission errors; session-only in-memory credential handling; duplicate prevention, uncertain-submit protection, and reviewer partial success; preserved local Git/Fetch and legacy web behavior; and README coverage of setup and sign-out limitations.

### Verification and limitations

- `python3 -B -m unittest test_server test_branches` in Ubuntu-26.04 WSL: **passed, 37 tests**.
- `python -B test_gui.py --unit` with Windows Python 3.12: **passed, 12 tests**.
- The actual Windows Tk smoke test was attempted but could not initialize its temporary Git repository: Git for Windows reported `cannot mkdir ...\\Temp\\pr-tool-...: File exists`. This is an environment/test-harness limitation; the mock-based GUI tests passed.
- Plain `git diff --check` reports the added README lines as trailing whitespace because the repository README uses CRLF. `git -c core.whitespace=cr-at-eol diff --check` passed, consistent with the existing line-ending convention.
- The WSL forwarding behavior was reviewed and the same-/cross-distro child invocation tests passed; the real WSL environment handoff recorded in the coordination log was not independently repeated in this review round.
- No live GitHub authorization or PR was attempted. An owner-provisioned GitHub App/client ID and approved installation/permission policy remain required for live verification, as documented in the design.

## Round 3 — PARTIAL REVIEW (2026-11-21)

**Narrow-scope verdict: CHANGES_REQUIRED**

This is a bounded partial review, not a final review of the GitHub App workflow. Reviewed `preferences_store.py`, `test_preferences_store.py`, `gui.py`, `test_gui.py`, `README.md`, `.gitignore`, and their interaction with the existing preference/authentication paths in `server.py`, against `followup-design.md` and the requirements. Prior Round 1 findings GH-AUTH-R1 through GH-AUTH-R3 remain recorded as resolved in Round 2; they were not re-reviewed as part of this narrow pass. Other uncommitted repository changes were left untouched and outside this review.

### Findings

1. **GH-PREF-SECRET-1 — P2 — A GitHub PAT alias is accepted and preserved as an unknown preference.**  
   **Location:** `preferences_store.py:26-28,84-90,302-305`  
   **Owner:** BE (`preferences_store.py`; preference validation contract).  
   **Impact:** The secret-key detector recognizes names containing `token`, `secret`, `credential`, and related terms, but not the common `pat` alias. A synthetic `github_pat` preference passed `read_preferences()` validation and was copied forward by an unrelated `save_preferences()` update. This permits a personal access token stored under that key to remain in the local preferences file, contrary to the no-credentials-in-preferences requirement. This finding is based only on a synthetic temporary file; no local configuration was read.  
   **Expected correction:** Reject recognized PAT aliases (and other common credential aliases such as API/access keys) without broad substring rules that misclassify ordinary names. Add regression tests proving such a field is rejected on read and cannot survive an unrelated save.

2. **GH-PREF-SIDECAR-1 — P3 — Runtime preference sidecars are not ignored.**  
   **Location:** `.gitignore:1-3`; `preferences_store.py:254-258,335-337`  
   **Owner:** FE (`.gitignore`; coordinate the exact generated names with the BE store owner).  
   **Impact:** Every save creates the persistent `.preferences.json.lock` sidecar, and an interrupted save can leave a `.preferences.*.tmp` file containing the serialized preferences. The ignore file covers `.preferences.json` and `.github-app.json`, but neither generated pattern. These files can appear as untracked files in the installation repository and may be accidentally staged; a leftover temporary file can include user settings.  
   **Expected correction:** Ignore the lock and temporary-file patterns (or place them in an already ignored location), and verify with a regression check that the generated names are ignored.

### Verification and limitations

- `python -B -m unittest test_preferences_store`: **passed, 8 tests**.
- `python -B test_gui.py --unit`: **passed, 20 tests**. The Windows Tk/WSL smoke portion was not run.
- Synthetic temporary-file checks exercised the normal `server.desktop_action` preferences save, the Windows-to-WSL cross-distro preferences route, and a mocked same-distro WSL child route. Each preserved the synthetic Client ID and unrelated settings while updating requested legacy preferences. No actual preferences/configuration values were read.
- A synthetic `github_pat` key was accepted and preserved, confirming GH-PREF-SECRET-1.
- `git check-ignore -v` confirmed `.preferences.json` and `.github-app.json` are ignored; `git ls-files` confirmed neither is tracked.
- Scoped `git diff --check` passed with `core.whitespace=cr-at-eol`. The default check reports the README additions as trailing whitespace because of the repository's CRLF convention.
- No live network request or GitHub write was made. App access and the broader workflow remain unconfirmed/incomplete; this partial verdict must not be treated as overall workflow completion.

## Round 4 — PARTIAL REVIEW, preferences follow-up round 2 (2026-11-21)

**Narrow-scope verdict: PASS**

Re-reviewed the fixes for GH-PREF-SECRET-1 and GH-PREF-SIDECAR-1 and their related preference-store paths in `preferences_store.py`, `test_preferences_store.py`, `gui.py`, `server.py`, and `.gitignore`, against the scoped requirements and `followup-design.md`. This is only the second pass on those bounded preferences findings; it is not a full review or completion verdict for the broader remote GitHub workflow. Existing unrelated workspace changes were left untouched.

### Previous partial-review findings

- **GH-PREF-SECRET-1 — Resolved.** The recursive key validator normalizes separators and camel/Pascal case, then matches whole normalized aliases including `pat`, `githubpat`, and API/access-key variants. It rejects nested aliases during both read and save validation, without matching incidental substrings such as `pat` in `pattern` or `secret` in `secretary`. Regression coverage also verifies preservation of allowed `github_app_client_id`, workflow fields, and benign unknown settings during an unrelated merge.
- **GH-PREF-SIDECAR-1 — Resolved.** The ignore rules cover the store's actual lock name (`.preferences.json.lock`) and same-directory `mkstemp` names (`.preferences.<random>.tmp`). `.github-app.json` remains ignored.

No new high-confidence actionable regression was found in the bounded scope.

### Verification and limitations

- `python3 -B -m unittest -v test_preferences_store` in Ubuntu-26.04 WSL: **passed, 10 tests**, including nested normalized credential aliases, safe benign names, unknown-setting preservation, and failure-safe writes.
- `git check-ignore -v` confirmed `.preferences.json`, `.preferences.json.lock`, a representative generated `.preferences.<random>.tmp`, and `.github-app.json` are ignored.
- `python3 -B test_gui.py --unit` could not run in this WSL Python because `tkinter` is unavailable. The Windows GUI unit/smoke tests were not run in this pass.
- No real configuration or log values were read; no network request or GitHub write was made.
- The broader account-backed remote workflow remains incomplete and its app permissions/live behavior remain unverified. This partial PASS must not be treated as an overall workflow PASS.

## Round 5 — 2026-11-21

**Verdict: CHANGES_REQUIRED**

Independently reviewed the actual scoped implementation diff and relevant uncommitted changes against `followup-requirements.md`, the approved SHA-contract design in `followup-design.md`, `coordinate-log.md`, prior review rounds, and `privacy-scan-report.md`. The task's app-code edits were distinguished from unrelated workspace changes. Existing local/legacy paths and privacy/history surfaces were not modified.

### Findings

1. **GH-FOLLOWUP-CLIENT-ID-1 — P2 — Public Client ID validation accepts arbitrary printable text.**
   **Location:** `preferences_store.py:34-36`; used by `server.py:486-505` and `gui.py:41-44,564-578`
   **Owner:** BE (`preferences_store.py` and `server.py`; FE must continue to surface the fixed setup error).
   **Impact:** `validate_client_id()` currently accepts every nonblank ASCII printable string up to 256 characters. A syntactically invalid value such as URL-like or command-like text passes local validation and may be sent to the authorization endpoint. This does not satisfy the requirement that missing, blank, malformed, or invalid preference values fail before any authorization request; it could also produce a misleading setup/network failure instead of actionable configuration guidance.
   **Expected correction:** Define and test a narrow public GitHub App/OAuth client-ID syntax appropriate to the app owner while retaining synthetic test IDs, or adopt an owner-confirmed allowlisted format. Reject URL, whitespace, separator, slash, and other non-ID characters before any `auth_begin` or `auth_poll` network call. Add a preference-read and direct-auth regression test proving arbitrary printable text is rejected and that no opener/request is created.

2. **GH-FOLLOWUP-LEGACY-TESTS-1 — P2 — Seven independent legacy desktop tests are globally skipped.**
   **Location:** `test_server.py:372-373`
   **Owner:** BE (`test_server.py`; preserve independent legacy/web/CLI coverage).
   **Impact:** `@unittest.skip('replaced by account-backed, checkout-independent desktop actions')` disables seven existing tests covering token fallback, duplicate prevention, uncertain submission, reviewer partial success, SSO, and missing-token behavior. The suite then reports seven skips, so a regression in those legacy desktop paths or in a later shared helper can escape coverage. This conflicts with the requirement to preserve and independently test local and legacy behavior rather than silently replacing its tests.
   **Expected correction:** Remove the global skip. Retain the tests as an explicit legacy-only suite with accurate fixtures/contracts, or replace each obsolete assertion with equivalent independent tests for the still-supported legacy path and for separation from the account-backed remote path. Do not count an obsolete or skipped test as passing coverage.

3. **GH-FOLLOWUP-PRIVACY-1 — P2 — The existing privacy report is usable only with an out-of-band opaque-locator rescan and does not provide a complete remediable inventory.**
   **Location:** `docs/changes/github-browser-auth/privacy-scan-report.md:5-7,76-85`
   **Owner:** Coordinator; implementation owner must not treat this as remediation approval.
   **Impact:** The report records material indicator categories and explicitly limits coverage, but opaque locators and partial binary/media techniques mean the findings cannot be independently mapped or dispositioned from the artifact alone. It does not enumerate which unsupported/partial media or archive types were unverified, does not disclose enough safe revision/file inventory to independently confirm Git and ignored-config coverage, and explicitly defers remediation. This is an audit-result limitation rather than proof of exposure, but it leaves the required personal-data/privacy verification incomplete for completion sign-off.
   **Expected correction:** Produce a second, authorized, read-only privacy manifest that uses safe repo-relative file/revision locators or a stable mapping available only to the authorized holder, separately classifies tracked/untracked/ignored and ref/reflog/object coverage, and lists per-type verification limits. Independently verify credential-like indicators and any real values locally; report indicators and remediation only, without adding values or excerpts to tracked artifacts. Remediation and history rewrite remain explicit follow-up work, not silently assumed.

### Verification

- WSL Ubuntu: `python3 -B -m unittest -v test_server test_preferences_store` — 74 tests run, 67 passed, 7 legacy tests skipped; no failures.
- WSL Ubuntu: `python3 -B -m unittest -v test_branches` — 1 test passed.
- Windows Python: `python -B test_gui.py --unit` — 33 tests passed.
- Scoped whitespace check with `-c core.whitespace=cr-at-eol` — passed.
- Standard scoped `git diff --check` — still reports existing CRLF README lines as trailing whitespace because the working copy line ending convention differs from the default check; it passed under `cr-at-eol`.
- No live network request, live authorization, live PR, live reviewer write, or real preferences/configuration read was performed. Effective GitHub App permissions and installation access remain unverified.
- The existing ignored configuration was not modified by this review.

## Round 6 — 2026-11-21

**Verdict: CHANGES_REQUIRED**

Independently reviewed the actual fixes and relevant code against the approved follow-up design and acceptance criteria. The task's diffs were distinguished from unrelated workspace changes. No app code or configuration was modified.

### Previous findings

- **GH-FOLLOWUP-CLIENT-ID-1 — Resolved.** `preferences_store.py` now accepts only the narrow alphanumeric, hyphenated synthetic/alphanumeric, or `Iv1.`-prefixed public-ID syntax; malformed values are rejected on read and before authentication. `server.py` and `gui.py` preserve preference-only resolution, and the store/auth tests cover invalid explicit values and environment/legacy-file fallback rejection.
- **GH-FOLLOWUP-LEGACY-TESTS-1 — Resolved.** No global legacy skip remains in `test_server.py`. The combined isolated WSL run reported 80 tests with no skips or failures, including migrated legacy cases and independent preference and branch coverage.
- **GH-FOLLOWUP-PRIVACY-1 — Resolved at the manifest level.** The latest rescan supplies surface counts, safe credential-candidate categories and locations, explicitly lists unsupported/partial media and history gaps, and records that no remediation or history mutation occurred. It is still an indicator report, not proof of credential validity or absence.

### Findings

1. **GH-FOLLOWUP-PRIVACY-TRACKED-PATH-1 — P2 — Tracked documentation exposes machine-specific private paths.**
   **Location:** `docs/zh-CN/README.md:32`; `skill/github-pr-tool/SKILL.md:12,19-22,27,38`; `docs/zh-CN/skill/github-pr-tool/SKILL.md:12,19-22,27,38`  
   **Owner:** FE/Documentation (`README.md` and skill documentation; remove user/environment-specific paths).  
   **Impact:** The tracked documentation contains concrete private machine/WSL path components, contrary to the requirement that private repository/user paths and identifiers not appear in tracked source or documentation. This increases disclosure risk and provides unnecessary environment-specific information.
   **Expected correction:** Replace each machine-specific path with the repository-relative launch form or a clearly synthetic placeholder. Verify tracked source/documentation with a private-path and private-identifier scan, and do not copy local absolute paths into tracked artifacts.

### Independent privacy-candidate disposition

No credential values or excerpts are recorded here. Candidate disposition is limited to category and confidence:

- `server.py:609` — the identified generic-secret-assignment line is ordinary response validation/error-state code, not a hard-coded credential literal; high confidence false positive.
- `server.py:1418` — the identified line creates an ephemeral application/session nonce through the runtime crypto helper; not a hard-coded real credential; high confidence false positive.
- History-object candidates at `server.py:591` and `server.py:609` — ordinary response-validation/error-handling context is present in the corresponding inspected code categories; no literal real credential is confirmed; needs verification remains appropriate for historical objects.
- The index/tracked needs-verification candidates in `app.js`, GUI redaction code, and test sentinels — ordinary variable assignment, runtime HTML metadata, redaction logic, or synthetic test fixtures; no real credential literal is confirmed.
- The ignored `.preferences.json` is git-ignored and contains a public-ID key with no sensitive-key aliases in the independent shape-only check; no secret value was read or printed.
- The tracked-email scan found indicator matches, but no confirmed private identifier or value was established in the files inspected; synthetic/public-domain and documentation examples remain the dominant context.

### Verification

- WSL Ubuntu: `python3 -B -m unittest -v test_server test_preferences_store test_branches` — **80 tests ran, 80 passed, 0 skipped**.
- Windows Python: `python -B test_gui.py --unit` — **33 tests passed**.
- Scoped whitespace check with `git -c core.whitespace=cr-at-eol diff --check` — **passed**.
- `.preferences.json`, lock sidecar, temp sidecar pattern, and legacy app-config name are ignored; protected Git metadata/index/ref/reflog/object surfaces were not changed.
- Local shape-only preference check found no sensitive secret-key alias and confirmed the public-ID key is present in the ignored local file. No preference value or other secret was printed.
- No live network request, live authorization, live PR/reviewer write, real configuration read, history rewrite, ref/index mutation, or live app-permission test was performed.
- Privacy rescan coverage includes 43 tracked files, 10 untracked files, 14 ignored entries (10 binary/UTF-16 candidates unclassified), 43 index entries, 73 local objects, 2 refs/5 reflogs and 24 repository metadata entries. The report limits remote/unfetched history, unsupported media/archives, encrypted/transformed data and other media semantics. It also did not validate credential activity or validity.

**Blockers:** Correct the tracked machine-specific path disclosure in the scoped documentation. Live GitHub authorization/permissions and live PR behavior remain outside the validated scope and require separate approved test context.

## Round 7 — 2026-11-21

**Verdict: CHANGES_REQUIRED**

Independently reviewed the actual diff and relevant implementation scope, while distinguishing the task changes from unrelated workspace edits. No implementation, configuration, live GitHub call, history change, or commit was performed in this round.

### Previous findings

- **GH-FOLLOWUP-CLIENT-ID-1 — Resolved.** The public-ID validator and read/auth tests remain narrow and explicit, with no environment or legacy-file fallback.
- **GH-FOLLOWUP-LEGACY-TESTS-1 — Resolved.** The independent legacy and account-backed suites are no longer globally skipped.
- **GH-FOLLOWUP-PRIVACY-1 — Resolved at the manifest level.** The inventory and limitations remain documented; it is still a non-validating indicator report, not proof of credential absence.
- **GH-FOLLOWUP-PRIVACY-TRACKED-PATH-1 — Resolved.** The three scoped FE documentation fixes remove the concrete private WSL paths and private default branch/reviewer/email examples. The scoped fixes use repository-relative commands/placeholders and keep English/Chinese skill documentation bilingual and structurally aligned.

### Findings

1. **GH-FOLLOWUP-PRIVACY-IDENTIFIERS-1 — P2 — Tracked source and internal/user-facing documentation still retain real-account, branch, and reviewer indicators.**
   **Location:** `server.py:27,109,117`; `gui.py:167`; `index.html:40`; `EXPLORATION.md:5`; `docs/zh-CN/EXPLORATION.md:5`.  
   **Owner:** FE/Documentation for user-facing defaults and internal documentation; BE (`server.py`) for legacy normalization/default behavior.  
   **Impact:** The scoped machine-path fix is present, but private account-specific branch/reviewer/name indicators remain in tracked source and documentation. This weakens the final privacy outcome and can expose unnecessary personal or organization-specific identifiers through installation, legacy UI, or tracked research artifacts.
   **Expected correction:** Replace tracked real branch/reviewer/account indicators with generic synthetic examples or neutral defaults, and remove observed-account mapping/names from tracked research docs. Preserve only synthetic fixtures in tests. Do not read or print ignored preference values while remediating. A separate account/branch/reviewer remapping change is not required for the later account workflow if it is not approved.

### End-to-end account workflow review

- No actionable acceptance regression was found in the account-backed implementation beyond the residual privacy indicator finding above.
- Mocked account authentication, repository pagination, remote branches, remote comparison, reviewers, duplicate PR inspection, create-time SHA/recheck, uncertain writes, and partial reviewer outcomes remain implemented and covered.
- Session-generation and stale-response invalidation are present in the GUI; online payloads use the in-memory token and do not use local origin or checkout state.
- Live GitHub permissions, registration, installation policy, authorization, PR creation, and reviewer writes remain unverified and were not attempted.

### Verification

- WSL: `python3 -B -m unittest test_preferences_store test_server test_branches` — **80 tests passed, 0 skipped**.
- WSL: a second isolated combined module run — **160 tests passed** (module-level command duplicated modules, but all reported tests passed).
- Windows Python: `python -B test_gui.py --unit` — **33 tests passed**.
- Targeted documentation diff and bilingual parity review passed: repository-relative commands and generic examples are present in the three required FE files.
- Safe tracked privacy scan completed; it reports only path:line:category, with no private values printed. It found the new residual category locations above. It did not read ignored `.preferences.json`, browser state, credentials, live secrets, or real configuration values.
- Privacy coverage remains partial: source/docs are scannable with text regexes, but unsupported/binary/media/archives, remote/unfetched Git history, transformed/encrypted content, ignored-runtime state, live credential validity, and complete object/reflog semantics were not exhaustively covered. This round does not claim zero exposure or credential absence.
- No live network request, real account action, real preference read, live PR/reviewer write, history rewrite, ref/index mutation, implementation modification, or commit was performed.

## Round 8 — 2026-11-21

**Verdict: CHANGES_REQUIRED**

Independently reviewed the actual privacy remediation diff and relevant implementation scope. No implementation change, live GitHub request, real ignored-configuration read, history change, ref/index mutation, or commit was performed.

### Previous findings

- **GH-FOLLOWUP-PRIVACY-IDENTIFIERS-1 — Resolved.** The tracked source and both research documents no longer contain the account-specific alias, reviewer/name mapping, or private branch/repository indicators reported in Round 7. Backend defaults are neutral (`repo`, `base`, and `reviewers` are empty); FE defaults/reviewer placeholders are generic; English and Chinese documentation use synthetic or authorized test context.

### Findings

1. **GH-FOLLOWUP-PREFS-LEGACY-REVIEWERS-LIST-1 — P2 — A valid saved top-level reviewer list can make the desktop GUI fail during preference load.**
   **Location:** `gui.py:765-766`.
   **Owner:** FE (`gui.py`) reviewer legacy-preference normalization.
   **Impact:** `preferences_store.py` deliberately accepts both a string and a list for the top-level `reviewers` preference. `gui.loaded_config()` unconditionally calls `.split(',')` on that value, so a previously accepted list preference raises an exception instead of preserving it. This can leave the saved settings unusable even though the preference store and backend accepted the file.
   **Expected correction:** Normalize top-level `reviewers` to a text or list shape in FE before loading: accept a list of strings and a comma-separated string, deduplicate/trim entries, and retain the current empty and `desktop_configured` behavior. Add an FE round-trip test for list and string legacy reviewer preferences, and preserve existing valid repo/base settings.

### Privacy and residual scan

- The tracked `git grep` scan found no private WSL path, private account/login, private branch, or account-specific reviewer/name mapping in scoped tracked source or documentation. The only email-like matches were synthetic invalid-domain fixtures.
- The legacy ignored preferences and runtime state were not read or printed for this review. The actual private alias/remapping values remain excluded from the result.
- The repository currently contains unrelated workspace modifications and untracked files; they are outside this finding and were not altered.

### Verification

- WSL isolated suite: `python3 -B -m unittest test_preferences_store test_server test_branches` — **84 tests passed, 0 skipped**.
- Windows GUI unit suite: `python.exe -B test_gui.py --unit` — **33 tests passed**.
- Disposable branch fixture: `test_branches.py` uses `tempfile.TemporaryDirectory()` and real local Git refs, including local/remote divergence; no live remote or repository state was changed.
- The suite does not cover the newly identified top-level reviewer-list loading case in `gui.loaded_config()`, so the result is an independent coverage gap as well as the BE/FE compatibility finding above.
- No live network request, real PR/reviewer write, real preference read, live account operation, history rewrite, ref/index mutation, implementation modification, or commit was performed.

## Round 9 — 2026-11-21

**Verdict: PASS**

Independently reviewed the current implementation and diff for the legacy reviewer-preference follow-up, with no implementation change, live network request, real preference/config read, live PR/reviewer write, history/ref mutation, or commit performed.

### Previous findings

- **GH-FOLLOWUP-PREFS-LEGACY-REVIEWERS-LIST-1 — Resolved.**
  - `gui.py:765-766` now accepts top-level `reviewers` as either a comma-separated string or a list.
  - `gui.py:768-774` trims entries, deduplicates case-insensitively, and excludes blank entries.
  - `gui.py:760-763` preserves the saved `repo` and `base_ref` values (with the existing `base` fallback) and applies reviewer normalization only when `desktop_configured` is true.
  - `test_gui.py:112-139` exercises both valid shapes through preference save/load, verifies exact repo/base preservation, deduped reviewer selection, save normalization back to a comma-separated string, and reload behavior.
  - `test_gui.py:141-151` verifies empty string/list shapes and `desktop_configured=false` behavior.

### Regression and workflow consistency

- No high-confidence newly introduced implementation regression was found in the reviewed GUI preference-loading path or the relevant preference/backend contract.
- The fix remains additive to preference loading: it does not alter secret handling, authorization state, legacy `serve` routes, branch/compare/fetch behavior, PR duplicate prevention, or uncertain-submission handling.
- The list/string round-trip test uses synthetic repository, base, and reviewer values only.

### Privacy and safe coverage

- This round did not read or print ignored `.preferences.json`, browser state, credentials, live configuration, live GitHub data, or runtime account state.
- The scoped tracked-text scan found no private WSL path, private account/login, private branch/repository indicator, or account-specific reviewer mapping in the reviewed implementation/documentation. Synthetic `@example.*`-domain fixtures and placeholder names remain test-only.
- Authentication terminology in source/tests is field and schema coverage only; no secret value or live credential was emitted.
- Unsupported coverage remains as in prior rounds: binary/unsupported archives/media, encrypted or transformed content, complete remote Git history/reflogs, ignored-runtime state, credential validity, and live account/repository permissions are not exhaustively or conclusively covered.

### Verification

- WSL isolated suites: `python3 -B -m unittest test_preferences_store test_server test_branches` — **84 tests passed, 0 skipped**.
- Windows GUI unit suite: `python.exe -B test_gui.py --unit` — **35 tests passed**.
- The targeted legacy reviewer tests are included in the 35-test Windows GUI unit suite.
- WSL GUI execution was attempted but unavailable because the WSL Python environment lacks `tkinter`; the Windows GUI unit suite passed instead.
- Disposable test paths remain synthetic or tempfile-based. No live PR, reviewer assignment, network authorization, real preference read, account action, commit, history change, or ref/index mutation was performed.

## Local web replacement review round 1 — 2026-11-21

**Verdict: CHANGES_REQUIRED**

Reviewed the actual replacement diff and current uncommitted workspace against `local-web-replacement-requirements.md` and the approved `local-web-replacement-design.md`. The local web replacement is the task scope. The older `GH-FOLLOWUP-PREFS-LEGACY-REVIEWERS-LIST-1` finding is resolved by retiring `gui.py` and `test_gui.py`; there were no earlier local-web review findings. Unrelated workspace changes, including the coordinator-agent edits and `example-project.iml`, were preserved and not treated as application changes.

### Findings

1. **GH-LOCAL-WEB-R1-BE-1 — P1 — Comparison is marked complete and creation remains enabled when a patch is unavailable or oversized.**
   **Location:** `github_api.py:348-384`; regression assertion in `test_github_api.py:146-163`.
   **Owner:** BE (`github_api.py`, `test_github_api.py`).
   **Impact:** `complete` is computed from comparison status/counts and file-count truncation only. A changed file whose patch is missing or exceeds `MAX_PATCH_BYTES` receives `patch_status` of `unavailable` or `oversized`, but `complete` remains true. `server.py` consequently permits inspection and creation, and the UI enables Create for this comparison even though the user cannot review every returned change. The test explicitly asserts `complete == True` for an oversized patch, contrary to AC6 and the design rule that incomplete/truncated comparison evidence must not authorize creation.
   **Expected correction:** Treat omitted/oversized patch data as an incomplete or otherwise non-creatable comparison (with a distinct reason surfaced to the UI), or introduce an explicit safe review/acknowledgment contract if the approved requirements permit it. Update tests to assert that Create is rejected for missing/oversized patch data and remains available only when the comparison is safe to review.

2. **GH-LOCAL-WEB-R1-FE-1 — P2 — Launcher verification is static/mocked and does not exercise the promised Windows/WSL startup path.**
   **Location:** `test_server.py:562-584`; the browser-flow smoke is a mocked DOM in `test_web_smoke.py:218-232`.
   **Owner:** FE (`test_web_smoke.py`, launcher smoke coverage; BE owns the launcher contract).
   **Impact:** The tests simulate browser openers and check that the `.cmd` text contains `wslpath -u` and `python3 launch_web.py`, but do not execute or meaningfully validate UNC-to-WSL distro/path discovery, argument quoting, invocation of the selected Python, exit-code propagation, or local service start/stop. The Node smoke uses a fake DOM and fake API responses rather than an HTTP/browser integration. The platform-specific launcher acceptance therefore remains unsupported by the reported passing test count.
   **Expected correction:** Add offline tests for native and WSL adapter selection using mocked process/interop calls, including UNC path and paths with spaces, and a local-only launcher/service lifecycle smoke that verifies port binding, browser-open failure guidance, and shutdown without accessing live GitHub or printing/storing a real credential. Keep Windows ACL behavior separately mocked where it cannot be exercised on the test host.

### Resolved and newly introduced issues

- **Resolved from the prior review history:** `GH-FOLLOWUP-PREFS-LEGACY-REVIEWERS-LIST-1` no longer applies because the legacy Tk GUI and its tests are retired under the approved replacement.
- **New in this review round:** `GH-LOCAL-WEB-R1-BE-1` and `GH-LOCAL-WEB-R1-FE-1` above.

### Verification

- WSL offline suite: `python3 -B -m unittest test_server test_github_api test_preferences_store test_web_smoke` — **48 tests passed**, no skips.
- WSL JavaScript syntax check: `node --check app.js` — passed.
- `git diff --check` — **failed** on the rewritten English and Chinese README files because the added lines are CRLF; normalize line endings or configure the repository whitespace policy so this check passes.
- No live GitHub request, PR/reviewer write, real ignored preferences/configuration read, secret inspection, or actual browser launch was performed.

### Verification limitations

- Windows `.cmd` execution, WSL interoperability/browser handoff, Windows ACLs, and real-browser rendering were not exercised. The current suite substitutes mocks/static checks for those paths.
- GitHub App Device Flow enablement, identity authorization, repository visibility, effective permissions, and live API behavior remain unverified. No live write or reviewer request was attempted.
- Offline mocked tests do not establish atomic uniqueness against concurrent external GitHub actors.

## Local web replacement review round 2 — 2026-11-21

**Verdict: PASS**

Reviewed the actual replacement changes in `server.py`, `github_api.py`, `preferences_store.py`, `runtime_log.py`, `launch_web.py`, `打开PR工具.cmd`, `index.html`, `app.js`, and their replacement tests and active product documentation against `local-web-replacement-requirements.md` and the approved `local-web-replacement-design.md`. Unrelated workspace edits, including `.github/agents/coordinator.agent.md` and `example-project.iml`, were not modified or treated as application changes. No application code, configuration, logs, or history were changed.

### Previous findings

- **GH-LOCAL-WEB-R1-BE-1 — Resolved.** `github_api.py` now marks a comparison incomplete if any changed-file patch is missing, malformed/truncated, or oversized. The server requires a complete comparison both for inspection and in the final create-time remote recheck. Regression tests cover unavailable/oversized patches and assert that neither inspection nor a PR POST proceeds.
- **GH-LOCAL-WEB-R1-FE-1 — Resolved.** `test_web_smoke.py` now covers the local loopback HTTP lifecycle, browser-open failure guidance and foreground shutdown. Windows adapter tests execute the `.cmd` using stub executables to verify native/WSL selection, UNC distro/path conversion, space-safe arguments and exit propagation; they do not launch the real Python service through the adapter or contact GitHub.

No new high-confidence actionable issues were found in the reviewed scope. The session/bootstrap and origin/CSRF boundaries, server-held authorization, account invalidation, preference preservation, sanitized logs, remote-only repository/branch/compare/reviewer operations, stale comparison checks and one-use PR creation flow are consistent with the approved design in the reviewed paths.

### Verification

- WSL offline suite: `python3 -B -m unittest -v test_server test_github_api test_preferences_store test_web_smoke` — **55 tests run; 53 passed, 2 Windows-only adapter tests skipped**. This includes local loopback HTTP lifecycle tests and mocked frontend flow.
- Windows offline adapter tests: `python -B -m unittest -v test_web_smoke.WindowsAdapterTests` — **2 passed**, using stub executables and the real `.cmd`/PowerShell argument path.
- `node --check app.js` — passed.
- `git -c core.whitespace=cr-at-eol diff --check` — passed.
- Source/test coverage confirms no local Git runtime path or legacy route is exposed. No live GitHub request, authorization, PR/reviewer write, actual preferences/log read, or real browser session was performed.

### Verification limitations

- Windows ACL behavior, real WSL browser handoff and real-browser rendering were not exercised. The Windows adapter tests use stubs and do not invoke the real WSL distribution or Python launcher.
- GitHub App Device Flow enablement, effective permissions, installation access and live API behavior remain unverified. Offline tests cannot guarantee uniqueness against concurrent external GitHub actors.
