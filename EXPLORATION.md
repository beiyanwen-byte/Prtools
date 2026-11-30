# GitHub PR Desk implementation notes

These notes describe the retained legacy web implementation, not the current desktop launcher. See README.md for the desktop entry points.

The supported workflow is a local web page backed by a loopback-only Python service. The browser bootstrap code printed by the launcher is distinct from GitHub's temporary Device Flow user code. The backend owns both the GitHub token and device code; the frontend holds only its same-origin CSRF value in memory and temporarily renders the user code during authorization.

The web client consumes the versioned `/api/v1/` action contract in `server.py`. It requests paginated accessible repositories and remote branches, compares remote refs, renders GitHub response text with DOM `textContent`, and uses the comparison's original patch data so a displayed file diff stays tied to that comparison revision. Inspect and create are separate actions; create submits the comparison revision, inspection revision, and a one-use attempt identifier. The UI does not retry uncertain writes.

Saved drafts are local application preferences, not verified account state. Repository and branch selections are checked against the current account; saved reviewer selections remain unusable until returned by an assignable-reviewer search for that repository. Authorization values are never part of a draft.

The page uses a same-origin `BroadcastChannel` only for in-memory CSRF handoff to another already-open tab in the same browser profile and for session-generation invalidation. It does not use local/session storage, IndexedDB, or persistent cookies for authorization material. If no connected tab remains after the single-use bootstrap code has been consumed, restart the service to establish a new session.

## Verification boundary

Frontend checks are offline and use synthetic account, repository, branch, patch, reviewer, and pull-request values. Backend GitHub requests in tests use mocks. No live authorization, real configuration read, PR creation, or reviewer request was performed as part of this implementation. Actual GitHub App Device Flow and repository permissions remain unverified.
