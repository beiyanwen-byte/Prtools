"""Private, bounded, allowlisted persistent event log for the local service."""

from __future__ import annotations

import json
import os
import re
import secrets
import subprocess
import threading
from datetime import datetime, timezone
from pathlib import Path


MAX_BYTES = 256 * 1024
ROTATIONS = 2
_STAGES = frozenset({
    "bootstrap", "session/status", "auth/device/start", "auth/device/poll",
    "auth/device/cancel", "session/logout", "repositories/list",
    "repositories/branches", "comparison/run", "comparison/file",
    "reviewers/search", "preferences/load", "preferences/save",
    "pull-requests/inspect", "pull-requests/create", "logs/read",
    "service/stop", "request", "unknown",
})
_OUTCOMES = frozenset({"ok", "error"})
_CATEGORIES = frozenset({
    "none", "internal_error", "invalid_origin", "request_header_required",
    "invalid_content_type", "invalid_request", "not_found", "not_allowed",
    "session_required", "csrf_rejected", "credential_not_allowed", "bootstrap_invalid", "bootstrap_unavailable",
    "bootstrap_expired", "bootstrap_rate_limited", "github_auth_required",
    "github_auth_failed", "github_auth_denied", "github_auth_expired",
    "github_identity_failed", "github_unavailable", "github_access_denied", "github_sso_required",
    "github_rate_limit", "github_api_error", "github_write_uncertain", "github_operation_timeout",
    "github_pr_conflict", "github_pr_rejected", "github_invalid_response", "github_response_too_large",
    "invalid_repository", "invalid_branch", "repository_unverified", "branch_unverified",
    "branch_changed", "comparison_incomplete", "comparison_stale",
    "branch_not_found", "pagination_invalid", "invalid_page", "selection_changed",
    "file_unavailable", "patch_unavailable", "invalid_file", "invalid_query", "invalid_cursor",
    "reviewers_unverified", "invalid_reviewers", "invalid_content", "confirmation_required",
    "session_changed", "inspection_required", "invalid_attempt", "preferences_invalid",
    "no_changes",
    "preferences_malformed", "preferences_unreadable", "preferences_conflict",
    "preferences_save_failed", "preferences_duplicate_key", "preferences_secret_field",
    "github_app_unconfigured", "github_app_client_id_invalid",
})


def default_log_directory():
    if os.name == "nt":
        root = os.environ.get("LOCALAPPDATA")
        if not root:
            raise OSError("Private application data directory is unavailable.")
        return Path(root) / "GitHubPRTool" / "logs"
    root = os.environ.get("XDG_STATE_HOME")
    return (Path(root) if root else Path.home() / ".local" / "state") / "github-pr-tool"


class RuntimeLog:
    def __init__(self, directory=None, *, max_bytes=MAX_BYTES, rotations=ROTATIONS):
        self.directory = Path(directory) if directory is not None else default_log_directory()
        self.path = self.directory / "runtime.jsonl"
        self.max_bytes = max(4096, min(int(max_bytes), MAX_BYTES))
        self.rotations = max(1, min(int(rotations), ROTATIONS))
        self._lock = threading.Lock()
        self.available = self._prepare()

    def _prepare(self):
        try:
            self.directory.mkdir(mode=0o700, parents=True, exist_ok=True)
            if os.name == "nt":
                if not self._secure_windows_path(self.directory, directory=True):
                    return False
                for existing in self.directory.glob("runtime.jsonl*"):
                    if not self._secure_windows_path(existing):
                        return False
            else:
                os.chmod(self.directory, 0o700)
                if self.path.exists():
                    os.chmod(self.path, 0o600)
            return True
        except (OSError, ValueError, subprocess.SubprocessError):
            return False

    @staticmethod
    def _secure_windows_path(path, *, directory=False):
        username = os.environ.get("USERNAME")
        if not username or any(c in username for c in ('"', "\r", "\n")):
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

    @staticmethod
    def _safe_record(stage, outcome, category, status, duration_ms):
        stage = stage if stage in _STAGES else "unknown"
        outcome = outcome if outcome in _OUTCOMES else "error"
        category = category if category in _CATEGORIES else "internal_error"
        if type(status) is not int or not 100 <= status <= 599:
            status = None
        if type(duration_ms) is not int:
            duration_ms = None
        elif duration_ms < 0:
            duration_ms = 0
        else:
            duration_ms = min(duration_ms, 120_000)
        return {
            "timestamp": datetime.now(timezone.utc).isoformat(timespec="seconds"),
            "correlation_id": secrets.token_hex(8),
            "stage": stage,
            "outcome": outcome,
            "category": category,
            "status": status,
            "duration_ms": duration_ms,
        }

    def write(self, *, stage, outcome, category="none", status=None, duration_ms=None):
        record = self._safe_record(stage, outcome, category, status, duration_ms)
        if not self.available:
            return False
        raw = (json.dumps(record, separators=(",", ":"), ensure_ascii=True) + "\n").encode("utf-8")
        if len(raw) >= self.max_bytes:
            self.available = False
            return False
        with self._lock:
            try:
                if self.path.exists() and self.path.stat().st_size > self.max_bytes:
                    self.path.unlink()
                if self.path.exists() and self.path.stat().st_size + len(raw) > self.max_bytes:
                    for index in range(self.rotations - 1, 0, -1):
                        src = self.path.with_name(f"runtime.jsonl.{index}")
                        dst = self.path.with_name(f"runtime.jsonl.{index + 1}")
                        if src.exists():
                            if index + 1 > self.rotations:
                                src.unlink()
                            else:
                                os.replace(src, dst)
                    if self.path.exists():
                        os.replace(self.path, self.path.with_name("runtime.jsonl.1"))
                if os.name == "nt":
                    if not self.path.exists():
                        initial = os.open(str(self.path), os.O_CREAT | os.O_EXCL | os.O_WRONLY, 0o600)
                        os.close(initial)
                    if not self._secure_windows_path(self.path):
                        self.available = False
                        return False
                descriptor = os.open(str(self.path), os.O_APPEND | os.O_CREAT | os.O_WRONLY, 0o600)
                if os.name != "nt":
                    os.chmod(self.path, 0o600)
                with os.fdopen(descriptor, "ab") as handle:
                    handle.write(raw)
                    handle.flush()
                    os.fsync(handle.fileno())
                return True
            except (OSError, ValueError):
                self.available = False
                return False

    def read(self, limit=100):
        if not self.available:
            return []
        limit = max(0, min(int(limit), 100))
        records = []
        for index in range(self.rotations, -1, -1):
            path = self.path if index == 0 else self.path.with_name(f"runtime.jsonl.{index}")
            try:
                if path.exists():
                    lines = path.read_bytes()[-self.max_bytes:].decode("utf-8", "strict").splitlines()
                    for line in lines:
                        value = json.loads(line)
                        if (isinstance(value, dict) and set(value) == {
                            "timestamp", "correlation_id", "stage", "outcome", "category", "status", "duration_ms"
                        } and isinstance(value["timestamp"], str)
                                and re.fullmatch(r"\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d\+00:00", value["timestamp"])
                                and isinstance(value["correlation_id"], str)
                                and re.fullmatch(r"[0-9a-f]{16}", value["correlation_id"])
                                and value["stage"] in _STAGES and value["outcome"] in _OUTCOMES
                                and value["category"] in _CATEGORIES
                                and (value["status"] is None or
                                     type(value["status"]) is int and 100 <= value["status"] <= 599)
                                and (value["duration_ms"] is None or
                                     type(value["duration_ms"]) is int and 0 <= value["duration_ms"] <= 120_000)):
                            records.append(value)
            except (OSError, UnicodeError, ValueError, TypeError):
                self.available = False
                return []
        return records[-limit:] if limit else []
