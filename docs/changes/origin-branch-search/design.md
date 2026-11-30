# Design: Origin-only desktop branch search

## Summary

Limit the desktop app's base and head **search results** to cached refs under
`refs/remotes/origin/*`. Keep local refs in the backend branch-list response and
in the GUI's full ref-to-label mapping so existing local comparison and explicit
ref resolution continue to work outside search. Do not change the legacy web
interface or the desktop/backend branch-list contract.

Search is local and read-only: it must not fetch or push. The existing explicit
**刷新远端 / Fetch** action remains the only branch-list path that fetches
`origin`; PR readiness checks continue to prevent creating a PR from an
unpushed commit.

## Behavior and contract

- Both desktop search boxes use the same origin-only candidate set.
- Display choices with the existing `origin/<branch>` label and map each choice
  to its exact `refs/remotes/origin/<branch>` ref. A same-name local ref is not
  a choice and must not replace or duplicate that origin choice.
- Preserve current matching: case-insensitive substring matching and wildcard
  matching, including matching the branch portion of an unscoped query.
  `local/...`-scoped searches return no choices; `origin/...`-scoped searches
  match the displayed origin label.
- No matching cached origin ref means an empty result set. Never substitute a
  local-only ref. The count shown beside each search is based on origin
  candidates, not the full set of refs.
- Keep the full label/ref map and local-ref selection/resolution behavior
  separate from the search candidate set. Existing current/saved local refs may
  still be resolved for local comparison; this does not add local refs to search
  results or change PR eligibility.
- Keep the `branches` action response unchanged:
  `branches` remains the union, with `local`, `remote`, `current`, `repo`, and
  `cached` fields as before. `remote` continues to mean cached `origin`
  branches; no other remote is added. No endpoint, payload, or error-code
  changes are required.
- Preserve current failure behavior for repository/Git errors. An empty origin
  list is a valid empty search, not an instruction to fall back to local refs.
  Existing refresh errors remain refresh errors and do not silently become
  search results.
- Leave `index.html`, `app.js`, and the legacy web form/API behavior unchanged.

## Ownership and files

| Owner | File | Symbols / scope |
|---|---|---|
| FE | `gui.py` | `branch_labels`, `matching_branch_labels`, `App.add_branch_search` (candidate filtering and count for both boxes), and `App.loaded_branches` (retain full ref mapping and current local-ref resolution). |
| FE | `test_gui.py` | Windows GUI smoke assertions for both search boxes, origin labels, empty/local-only behavior, same-name refs, matching, and retained local-ref resolution where the environment supports it. |
| BE | `server.py` | No application change intended. `branch_list`, `branch_refs`, `resolve_branch`, `context`, and `desktop_action` are the contract/invariant boundary: preserve cached-origin enumeration, local refs, explicit selected-ref resolution, and refresh-only fetch behavior. |
| BE | `test_branches.py` | Focused contract regression assertions that the branch response still includes local and cached-origin refs and that explicit local-ref resolution remains available. |
| FE | `app.js`, `index.html` | No changes; explicitly preserve the legacy interface. |

`server.py` is the shared backend boundary and has one BE owner; `gui.py` and
the Tk smoke test have one FE owner each. The unchanged branch-list response is
the BE/FE integration contract. No shared application file needs concurrent
ownership or a contract migration.

## Sequencing

1. BE owner confirms/locks the existing `branches` payload and local-ref
   resolution invariants with `test_branches.py`; do not change the response
   shape or fetch semantics.
2. FE owner keeps all refs in the internal mapping but derives the origin-only
   candidate set for both search widgets and their counts.
3. FE owner adds/updates GUI smoke coverage against the resulting contract.
   The integration test depends on step 1's unchanged payload and step 2's
   filtering.

## Compatibility and edge cases

- Same branch name in `refs/heads` and `refs/remotes/origin`: only
  `origin/<name>` appears among search choices and resolves to the remote ref.
- Local-only branch: omitted from both search candidate lists, but its ref
  remains represented internally for existing local comparison/resolution.
- No cached `origin` refs, or no matching cached `origin` ref: both searches
  return no branch choice; do not fetch automatically or use local fallback.
- Wildcards, case folding, slash-containing branch names, and ordinary
  substring searches retain their existing semantics for origin refs.
- Explicit refresh continues to fetch `origin` through the existing action;
  ordinary load/search uses cached refs. No code path added by this design may
  run `git fetch` implicitly or execute `git push`.
- Existing create/inspect validation remains authoritative: the UI search
  change neither claims an unpushed commit is on GitHub nor weakens the
  `not_pushed` / base readiness checks.
- Legacy web form remains a typed base plus current-branch head and gets no
  branch-search control or behavior change.

## Verification plan

1. Run focused branch tests (`python -m unittest test_branches`) and verify
   response compatibility, same-name refs, and local-ref resolution.
2. Run the Windows Tk GUI smoke test (`python test_gui.py`) in its supported
   Windows/WSL environment. Verify both base and head search choices contain
   only `origin/` labels; local-only and local duplicate choices are absent;
   substring, case-insensitive, and wildcard queries work; empty matches stay
   empty; and existing selected local refs remain resolvable for local
   comparison.
3. Run the complete Python test suite (`python -m unittest discover`) and
   confirm no legacy web/API regressions.
4. Inspect the diff to confirm `app.js`/`index.html` are unchanged and search
   does not introduce fetch/push operations; explicit refresh and existing PR
   readiness checks remain unchanged.

## Acceptance-criteria traceability

| Requirement | Design response / verification |
|---|---|
| AC1–3: both searches show cached origin refs only; local-only refs and local duplicates are absent, with origin identity clear | FE filtering over `origin/<branch>` labels in both widgets; GUI smoke test. |
| AC4: case-insensitive substring and wildcard matching | Preserve `matching_branch_labels` matching semantics over origin candidates; targeted GUI assertions. |
| AC5: no match gives no branch result, not a local fallback | Empty candidate list is retained; test with local-only refs and no matching remote. |
| AC6: no push or implication that local commits are on GitHub; readiness checks remain | No push path or readiness changes; backend contract/test and diff inspection. Explicit refresh may fetch only as it does today. |
| AC7: legacy web interface unchanged | No edits to `app.js` or `index.html`; run full Python tests and inspect diff. |
