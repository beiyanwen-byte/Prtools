"""Project-relative runtime path resolution for the loopback PR tool.

The runtime root is resolved from this module's location so that copied
clients keep their own private state. Platform labels isolate Windows, WSL,
macOS, and other POSIX runtimes. Paths are returned as absolute ``Path``
objects; callers must never put them in API responses, UI text, or logs.
"""

from __future__ import annotations

import os
import stat
import subprocess
import sys
from pathlib import Path


RUNTIME_DIRECTORY = ".github-pr-tool-runtime"
CREDENTIAL_FILENAME = "credential.json"
CREDENTIAL_LOCK_FILENAME = "credential.json.lock"
LOG_FILENAME = "runtime.jsonl"
PLATFORM_LABELS = frozenset({"windows", "wsl", "macos", "linux"})
_SAFE_MESSAGE = "The local runtime directory is unavailable."


class RuntimePathsError(Exception):
    """A fixed, safe-to-display runtime path error."""

    def __init__(self, code="runtime_directory_failed", message=_SAFE_MESSAGE):
        super().__init__(message)
        self.code = code


def project_root(module_file=None):
    """Return the project root derived from a module file location."""
    location = Path(module_file).resolve() if module_file else Path(__file__).resolve()
    directory = location.parent
    return directory.parent if directory.name == "app" else directory


def _read_proc_version():
    try:
        return Path("/proc/version").read_text(encoding="utf-8", errors="ignore")
    except OSError:
        return ""


def detect_platform(*, os_name=None, sys_platform=None, environ=None, proc_version=None):
    """Return ``windows``, ``wsl``, ``macos``, or ``linux``."""
    os_name = os.name if os_name is None else os_name
    if os_name == "nt":
        return "windows"
    environ = os.environ if environ is None else environ
    if environ.get("WSL_DISTRO_NAME"):
        return "wsl"
    version = _read_proc_version() if proc_version is None else proc_version
    if "microsoft" in str(version).lower():
        return "wsl"
    sys_platform = sys.platform if sys_platform is None else sys_platform
    if sys_platform == "darwin":
        return "macos"
    return "linux"


def runtime_root(*, project_root_path=None):
    """Return ``<project-root>/.github-pr-tool-runtime`` as an absolute path."""
    base = Path(project_root_path) if project_root_path is not None else project_root()
    return (base / RUNTIME_DIRECTORY).absolute()


def platform_root(platform=None, *, runtime_root_path=None, project_root_path=None):
    label = detect_platform() if platform is None else platform
    if label not in PLATFORM_LABELS:
        raise RuntimePathsError()
    base = Path(runtime_root_path) if runtime_root_path is not None else runtime_root(
        project_root_path=project_root_path)
    return (base / label).absolute()


def auth_directory(platform=None, *, runtime_root_path=None, project_root_path=None):
    return platform_root(platform, runtime_root_path=runtime_root_path,
                         project_root_path=project_root_path) / "auth"


def logs_directory(platform=None, *, runtime_root_path=None, project_root_path=None):
    return platform_root(platform, runtime_root_path=runtime_root_path,
                         project_root_path=project_root_path) / "logs"


def credential_path(platform=None, *, runtime_root_path=None, project_root_path=None):
    return auth_directory(platform, runtime_root_path=runtime_root_path,
                          project_root_path=project_root_path) / CREDENTIAL_FILENAME


def credential_lock_path(platform=None, *, runtime_root_path=None, project_root_path=None):
    return auth_directory(platform, runtime_root_path=runtime_root_path,
                          project_root_path=project_root_path) / CREDENTIAL_LOCK_FILENAME


def runtime_log_path(platform=None, *, runtime_root_path=None, project_root_path=None):
    return logs_directory(platform, runtime_root_path=runtime_root_path,
                          project_root_path=project_root_path) / LOG_FILENAME


def _secure_windows_path(path, *, directory=False):
    username = os.environ.get("USERNAME")
    if not username or any(character in username for character in ('"', "\r", "\n")):
        return False
    grant = f"{username}:(OI)(CI)F" if directory else f"{username}:F"
    reset = subprocess.run(
        ["icacls", str(path), "/reset"],
        capture_output=True, timeout=10, check=False,
    )
    if reset.returncode:
        return False
    result = subprocess.run(
        ["icacls", str(path), "/inheritance:r", "/grant:r", grant],
        capture_output=True, timeout=10, check=False,
    )
    return result.returncode == 0


def ensure_directory(path):
    """Create or secure a private runtime directory and return it."""
    target = Path(path).absolute()
    try:
        target.mkdir(mode=0o700, parents=True, exist_ok=True)
        if target.is_symlink() or not target.is_dir():
            raise RuntimePathsError()
        if os.name == "nt":
            if not _secure_windows_path(target, directory=True):
                raise RuntimePathsError()
        else:
            os.chmod(target, 0o700)
            if stat.S_IMODE(target.stat().st_mode) != 0o700:
                raise RuntimePathsError()
        return target
    except RuntimePathsError:
        raise
    except (OSError, ValueError, subprocess.SubprocessError):
        raise RuntimePathsError() from None


def ensure_auth_directory(platform=None, *, runtime_root_path=None, project_root_path=None):
    directory = ensure_directory(auth_directory(
        platform, runtime_root_path=runtime_root_path, project_root_path=project_root_path))
    for candidate in (
        credential_path(platform, runtime_root_path=runtime_root_path,
                        project_root_path=project_root_path),
        credential_lock_path(platform, runtime_root_path=runtime_root_path,
                             project_root_path=project_root_path),
    ):
        if candidate.is_symlink():
            raise RuntimePathsError()
    return directory


def ensure_logs_directory(platform=None, *, runtime_root_path=None, project_root_path=None):
    return ensure_directory(logs_directory(
        platform, runtime_root_path=runtime_root_path, project_root_path=project_root_path))


def ensure_runtime_directories(platform=None, *, runtime_root_path=None, project_root_path=None):
    auth = ensure_auth_directory(platform, runtime_root_path=runtime_root_path,
                                 project_root_path=project_root_path)
    logs = ensure_logs_directory(platform, runtime_root_path=runtime_root_path,
                                 project_root_path=project_root_path)
    return auth, logs
