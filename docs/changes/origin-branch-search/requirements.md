# Requirements: Origin branch search

## Problem

The desktop PR helper's branch search currently offers both local Git branches and cached `origin` branches. The user's requirement asks whether branch search should show `origin` branches instead of local branches because PRs are submitted through `origin`.

## Repository evidence and current behavior

- The desktop UI has separate branch search controls for the base and head. It labels refs as `local/<branch>` and `origin/<branch>`; both are searchable and selectable.
- The branch-list action collects local `refs/heads/*` and remote-tracking `refs/remotes/origin/*`, and returns both sets. It currently does not enumerate other remote names.
- The README says local and `origin` branches are shown separately, including same-name branches, and that PR creation requires the selected commits to match `origin`. It also says the tool does not push.
- Existing branch tests cover local and `origin` refs, including same-name refs; GUI tests cover filtering and selecting an `origin` ref.
- The legacy web interface has no branch-search control: it accepts a typed base and reads the current branch as head. The request is therefore interpreted as applying to the desktop branch-search controls, not as a redesign of the legacy web form.
- `origin` is a local Git remote-tracking view, not a live GitHub branch listing. It may be stale until refreshed.

## Expected behavior

Interpret branch search as showing cached branches under the configured `origin` remote only, and omitting local-only branches from its search results. The intended scope is the desktop base/head branch search. This does not by itself establish whether local refs remain available for other local comparison workflows or whether a selected head must resolve to the remote-tracking ref rather than only changing the search suggestions.

## In scope

- Desktop branch-search results for both base and head.
- Clear, consistent indication that displayed choices are `origin` branches.
- Search results must correspond to the repository's cached `refs/remotes/origin/*` branches.

## Out of scope

- Changing local comparison, diff, or branch-ref resolution behavior beyond what is necessary to clarify the search result set.
- Changing GitHub PR creation, authentication, pushing, merging, fetching/refresh behavior, or the legacy web interface.
- Adding branches from all configured remotes or changing remote configuration.

## Acceptance criteria

1. In the desktop app, searching either the base or head branch list returns matching cached `origin` branches and does not return local branches under `refs/heads/*`.
2. A local-only branch is absent from both branch-search result lists.
3. If a local branch and an `origin` branch have the same name, the search result represents the `origin` branch only and identifies it as such; it must not present a `local/<name>` choice.
4. Existing supported search matching behavior (case-insensitive substring and wildcard matching) continues to work for `origin` branch names.
5. If no matching cached `origin` branch exists, the branch search presents no branch result rather than substituting a local branch.
6. This change does not cause a Git push or imply that an unpushed local commit is available on GitHub. Existing PR readiness checks remain in force unless separately specified.
7. The legacy web interface remains unchanged; it does not gain or lose branch-search behavior as part of this requirement.

## Constraints

- Preserve unrelated existing repository edits. At inspection time, `README.md`, `gui.py`, `server.py`, `test_branches.py`, and `test_gui.py` had uncommitted changes; they were not modified for this requirements artifact.
- The current desktop branch list is based on locally cached `origin` refs. A refresh currently fetches `origin`; search itself need not imply a fetch.
- No application changes or implementation choices are authorized by this requirements document.
- No Jira key was supplied, and no Jira connector is available in this environment; the provided plain-language input and repository evidence are the basis for these requirements.

## Assumptions

- “Branch search” refers to the desktop app's base and head search boxes, as these are the repository's actual branch-search controls.
- “Origin branches” means cached branches under the configured remote named `origin`, consistent with the existing product behavior and README.
- The requested change concerns what branch search displays; it does not automatically remove internal use of local refs for local comparison.

## Material unknowns

- Should branch search include only `origin`, or branches from every configured remote? The wording says `origin`; repository behavior and documentation also focus on `origin`, so this document scopes acceptance to `origin` only.
- Should local branches be hidden only from search suggestions, or should the desktop app prohibit selecting local refs anywhere, including for local comparison? The wording supports hiding them from search but does not settle the broader behavior.
- Should the branch list be refreshed automatically before search, or should it continue to use cached `origin` refs and rely on the existing explicit refresh action? Existing behavior suggests explicit refresh, but this was not specified.
