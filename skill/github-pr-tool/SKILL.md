---
name: github-pr-tool
description: Use the desktop PR tool when a user asks to compare GitHub branches, inspect pull requests, manage tags, or view workflow deployment results.
---

# GitHub PR Desk

The Windows desktop launcher is `start-desktop.cmd`; application modules live in `app/` and offline tests in `tests/`. See `docs/操作说明.md` for prerequisites, GitHub token permissions and local privacy.

## Safe workflow

1. Select the workspace and repository. Use its configured Git credential helper or the desktop token dialog; never request a token in chat or print credential material.
2. Select fetched origin Base and Source branches and review their comparison. The app remembers branch selections per repository.
3. Inspect existing pull requests and validate reviewers before presenting a create confirmation.
4. Only create a PR, request reviewers or create a tag after explicit user approval of the exact operation. Never retry an uncertain write automatically.
5. Workflow information is read-only. Job success describes a historical run, not necessarily the environment's current version. Reachable branches do not prove where a tag was created.
6. Run offline tests with `python -B -m unittest discover -s tests -t .`; do not create real PRs, tags or deployments for testing.

Local preferences, credential stores, logs and machine-specific files must not be committed.
