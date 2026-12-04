# GitHub PR Desk

A Python/Tk desktop tool for reviewing GitHub repository branches, pull requests,
tags, and read-only workflow deployment results. It supports Windows repositories
and WSL repositories when the required Git and Python runtimes are available.

## Start

On Windows, double-click `start-desktop.cmd`. On Linux or WSL, run
`./start-desktop.sh`; on macOS, open `start-desktop.command`. Python 3 with Tk
support and Git must be installed. On Debian/Ubuntu, install Tk with
`sudo apt install python3-tk`; custom Python installations may need a matching
Tk-enabled Python instead. Select a workspace, then select a Git repository in
the left pane.
The application uses Git's configured credential helper; an alternative token can
be supplied through the desktop dialog when needed.

For setup, token permissions, operations, local privacy and troubleshooting,
see [操作说明](docs/操作说明.md).

## Release contents

- `app/`: desktop application, GitHub client and supporting modules.
- `docs/操作说明.md`: desktop setup and usage.
- `start-desktop.cmd`, `start-desktop.sh`, `start-desktop.command`: platform launchers.

Local preferences, credentials, logs, and machine-specific data are not tracked.
Never store tokens, local preferences, machine-specific paths, or private
repository data in the release tree.
