# Workspace and repository credentials iteration

The user approved this iteration after confirming the UI layout and credential
storage approach. Where this document differs from the earlier requirements,
it supersedes those requirements for the desktop workflow.

## Workspace

- Select a workspace folder; remember the path without saving tokens in settings.
- Scan the workspace and immediate child folders only. Show Git repositories in
  a left-hand tree and the selected repository's workflow in the right pane.
- Selecting a repository connects automatically. Selecting the workspace tree
  root asks the user to select a repository. Preserve PR, comparison and Tag
  views; remote tags are loaded only when the Tag tab is opened.
- Automatically remember the selected Base and Source branches per canonical
  GitHub repository, separately from manually saved PR drafts and credentials.
  Restore only names present in the loaded origin-tracking branch list; if a
  stored branch is missing, leave that field empty and tell the user. Reuse an
  older saved PR draft's branches if no per-repository selection is available.
  A restore can start the existing automatic comparison but never creates a PR.
- Wrap tag names to the available tag-column width. Sort branch rows by the
  creation time of their newest reachable tag, newest first; order the tags in
  each row newest first. The Branch filter uses a user-local configured default
  and supports case-insensitive wildcard or substring matching. A separate Tag filter searches
  within the matching branches. Without a Tag query, show up to five newest tags
  per branch; with a Tag query, show up to five matching tags, including older
  ones. User-entered branch searches can reveal tag-less branches. During a Tag
  search, suspend only the default branch filter; an explicitly entered Branch
  filter remains active. Show fetched branch-tip matches first; keep other
  reachable branches hidden until the user chooses to show them. If none matches
  a branch tip, explain that reachable branches are available to expand. Clearly
  label matches as current fetched tips or reachable associations, never proof of
  the branch where the tag was created.
- For a branch with a user-local version rule, query all current origin tag refs
  and suggest a name using the configured prefix and suffix with the highest
  matching numeric version incremented. Do not invent an initial version if no
  match exists; permit manual entry if the lookup fails. Never overwrite user
  input, and keep explicit confirmation and the live duplicate-name check. Store
  site-specific branch filters and naming rules only in ignored local preferences.
- The changed-files view groups files by repository path in an initially expanded
  tree. Each directory aggregates descendant file count and addition/deletion
  counts; unavailable counts are marked unknown. Selecting a file still shows
  its corresponding patch, and selecting a directory does not show a stale patch.
- The activity view displays Fetch outcomes, totals, and each new or updated
  remote branch from the current session, without raw Git output or secrets.
- Source history displays up to 100 fetched-source commits sorted by author
  timestamp, with author and subject. Selecting a commit loads its message on
  demand; exceptionally long messages are bounded and explicitly marked.

## Workflow Tag and deployment view

- Provide a separate read-only `build-and-deploy.yaml` page. Load it only when
  opened, refresh only on request, and initially show up to 20 distinct current
  remote tags; allow loading more. Group by tag and show the latest run by GitHub
  run creation time (with its latest reported attempt). Match a run ref and SHA
  against the current remote tag; deleted or moved tags may be omitted.
- Show workflow status, deployment Job success/waiting/failure, creation time,
  run number, and a GitHub run link. Mark a successful Job with ✓ only when its
  Argo sync and health-check step is also reported successful; otherwise label
  the sync unconfirmed. A Job success is an historical outcome, not evidence of
  the environment's current deployed version. If Job data cannot be read,
  display unavailable rather than an empty success list.
- Show fetched head-matching branch names directly in each row; if there is no
  head match, show reachable branch names instead of only a count. Show other
  reachable branches in the details when requested. Label unavailable or
  truncated associations and never claim that a match identifies tag origin.
- Clearly show when the first page was refreshed; statuses are snapshots and do
  not auto-update. A waiting workflow may still contain failed deployment Jobs;
  show those in the failure column and visually distinguish such rows.
- The page must not dispatch, rerun, cancel, approve or modify workflows,
  environments, tags or PRs. Verify using read-only API requests and synthetic
  tests, and never download raw logs or expose credentials.

## Credentials

- Try Git's configured credential helper first, and verify GitHub identity and
  repository access. Do not interpret network or authorization errors as an
  invalid token.
- A previously saved repository-scoped Windows Credential Manager entry remains
  the explicit choice for that repository, even if a generic Git credential also
  works. If no saved credential is available, prompt only for missing or rejected
  authentication; an access-denied error stays visible. A manual token is verified
  before it is saved; invalid tokens are never saved. An explicit button also
  permits choosing another token.
- Windows Credential Manager entries use a repository-scoped target. Two local
  checkouts of the same GitHub repository may share the saved credential.
  The existing Git credential helper and its configuration are not modified;
  in particular, the app does not write tokens through a plaintext `store`
  helper. If secure storage is unavailable or fails, warn that the verified
  credential is available only in the current session.
- For a supplied token, Git fetch uses a transient HTTPS authorization header
  in the Git process environment; it is not placed in command arguments, a URL,
  or a config file. Redirects are disabled. The token must not appear in UI
  status, IPC responses, logs, settings, or errors. The Windows GUI necessarily
  holds a manually entered or retrieved token briefly for IPC to the backend.
- A repository identity is rechecked before a saved token is used. Remote ref
  writes, PR creation and Tag creation retain their separate confirmations.

## Validation

Use synthetic tokens and mocked Git/GitHub/Windows credential APIs. Never write
synthetic credentials to the user's real credential manager or create live PRs
or tags as part of testing. Exercise Windows Tk controls and WSL IPC separately.
