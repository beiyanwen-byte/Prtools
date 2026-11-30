"""Strict, atomic, unencrypted credential file storage.

The store validates a single JSON document with schema version 1, reads it
without exposing its contents, replaces it atomically under a stable sidecar
lock, and deletes it under the same lock. Errors are fixed safe codes; no
token, timestamp body, or filesystem path is ever included in an error.
"""

from __future__ import annotations

import json
import os
import re
import secrets
import stat
import tempfile
import threading
from contextlib import contextmanager
from datetime import datetime, timedelta, timezone
from pathlib import Path

import runtime_paths


SCHEMA_VERSION = 1
MAX_CREDENTIAL_BYTES = 64 * 1024
FIELDS = (
    "schema_version",
    "revision",
    "account_login",
    "access_token",
    "token_type",
    "scope",
    "access_token_expires_at",
    "refresh_token",
    "refresh_token_expires_at",
    "saved_at",
)
_MESSAGES = {
    "credential_missing": "No stored GitHub authorization is available.",
    "credential_corrupt": "The stored GitHub authorization is unreadable and was discarded.",
    "credential_incompatible": "The stored GitHub authorization uses an unsupported format.",
    "credential_read_failed": "The stored GitHub authorization could not be read safely.",
    "credential_write_failed": "The GitHub authorization could not be saved safely.",
    "credential_delete_failed": "The stored GitHub authorization could not be deleted. Restarting may still find it.",
    "credential_conflict": "The stored GitHub authorization changed while it was being updated.",
    "credential_permission_failed": "The stored GitHub authorization does not have private permissions.",
    "runtime_directory_failed": "The local runtime directory is unavailable.",
    "reauth_required": "GitHub authorization is required again.",
    "verification_unavailable": "GitHub could not be reached to verify the stored authorization.",
}
_TOKEN_RE = re.compile(r"[!-~]{1,8192}")
# Enterprise Managed User logins include an underscore and enterprise shortcode.
_LOGIN_RE = re.compile(r"[A-Za-z0-9_-]{1,39}")
_REVISION_RE = re.compile(r"[A-Za-z0-9_-]{8,128}")
_TOKEN_TYPE_RE = re.compile(r"[A-Za-z0-9._-]{1,64}")
_SCOPE_RE = re.compile(r"[ -~]{0,1024}")
_WRITE_LOCK = threading.Lock()


class CredentialError(Exception):
    """A fixed safe error with an optional reauthorization reason."""

    def __init__(self, code, message=None, *, reason=None):
        super().__init__(message or _MESSAGES.get(code, "The stored GitHub authorization is unavailable."))
        self.code = code
        self.reason = reason


def utc_now():
    return datetime.now(timezone.utc).isoformat(timespec="seconds")


def _parse_timestamp(value):
    if not isinstance(value, str) or not 1 <= len(value) <= 64:
        raise ValueError
    text = value[:-1] + "+00:00" if value.endswith("Z") else value
    parsed = datetime.fromisoformat(text)
    if parsed.tzinfo is None or parsed.utcoffset() != timedelta(0):
        raise ValueError
    return parsed


def future_timestamp(seconds):
    if type(seconds) is not int or not 1 <= seconds <= 315_360_000:
        raise CredentialError("credential_incompatible")
    return (datetime.now(timezone.utc) + timedelta(seconds=seconds)).isoformat(timespec="seconds")


def timestamp_is_past(value, *, now=None):
    if value is None:
        return False
    current = datetime.now(timezone.utc) if now is None else now
    return _parse_timestamp(value) <= current


def timestamp_within(value, seconds, *, now=None):
    if value is None:
        return False
    current = datetime.now(timezone.utc) if now is None else now
    return _parse_timestamp(value) <= current + timedelta(seconds=seconds)


def make_credential(account_login, access_token, *, token_type=None, scope=None,
                    access_token_expires_at=None, refresh_token=None,
                    refresh_token_expires_at=None):
    """Build a complete schema-1 document; validation happens on save/read."""
    return {
        "schema_version": SCHEMA_VERSION,
        "revision": secrets.token_urlsafe(32),
        "account_login": account_login,
        "access_token": access_token,
        "token_type": token_type,
        "scope": scope,
        "access_token_expires_at": access_token_expires_at,
        "refresh_token": refresh_token,
        "refresh_token_expires_at": refresh_token_expires_at,
        "saved_at": utc_now(),
    }


def _reject_duplicate_keys(pairs):
    value = {}
    for key, item in pairs:
        if key in value:
            raise CredentialError("credential_corrupt")
        value[key] = item
    return value


def _reject_constant(_value):
    raise CredentialError("credential_corrupt")


def _validate(value):
    if not isinstance(value, dict):
        raise CredentialError("credential_corrupt")
    version = value.get("schema_version")
    if type(version) is not int:
        raise CredentialError("credential_corrupt")
    if version != SCHEMA_VERSION:
        raise CredentialError("credential_incompatible")
    if set(value) != set(FIELDS):
        raise CredentialError("credential_corrupt")
    revision = value["revision"]
    if not isinstance(revision, str) or not _REVISION_RE.fullmatch(revision):
        raise CredentialError("credential_corrupt")
    login = value["account_login"]
    if not isinstance(login, str) or not _LOGIN_RE.fullmatch(login):
        raise CredentialError("credential_corrupt")
    token = value["access_token"]
    if not isinstance(token, str) or not _TOKEN_RE.fullmatch(token):
        raise CredentialError("credential_corrupt")
    token_type = value["token_type"]
    if token_type is not None and (not isinstance(token_type, str)
                                   or not _TOKEN_TYPE_RE.fullmatch(token_type)):
        raise CredentialError("credential_corrupt")
    scope = value["scope"]
    if scope is not None and (not isinstance(scope, str) or not _SCOPE_RE.fullmatch(scope)):
        raise CredentialError("credential_corrupt")
    refresh = value["refresh_token"]
    if refresh is not None and (not isinstance(refresh, str) or not _TOKEN_RE.fullmatch(refresh)):
        raise CredentialError("credential_corrupt")
    for field in ("access_token_expires_at", "refresh_token_expires_at"):
        item = value[field]
        if item is None:
            continue
        try:
            _parse_timestamp(item)
        except (TypeError, ValueError):
            raise CredentialError("credential_corrupt") from None
    if value["refresh_token_expires_at"] is not None and refresh is None:
        raise CredentialError("credential_corrupt")
    try:
        _parse_timestamp(value["saved_at"])
    except (TypeError, ValueError):
        raise CredentialError("credential_corrupt") from None
    return value


def _read_bytes(path, error_code):
    target = Path(path)
    if target.is_symlink():
        raise CredentialError(error_code)
    flags = os.O_RDONLY | getattr(os, "O_BINARY", 0) | getattr(os, "O_NOFOLLOW", 0)
    try:
        descriptor = os.open(str(target), flags)
    except FileNotFoundError:
        raise CredentialError("credential_missing") from None
    except OSError:
        raise CredentialError(error_code) from None
    try:
        info = os.fstat(descriptor)
        if not stat.S_ISREG(info.st_mode):
            raise CredentialError(error_code)
        if info.st_size > MAX_CREDENTIAL_BYTES:
            raise CredentialError("credential_corrupt")
        with os.fdopen(descriptor, "rb") as handle:
            descriptor = -1
            raw = handle.read(MAX_CREDENTIAL_BYTES + 1)
    finally:
        if descriptor != -1:
            os.close(descriptor)
    if len(raw) > MAX_CREDENTIAL_BYTES:
        raise CredentialError("credential_corrupt")
    return raw


def read(path):
    """Read and strictly validate the credential without returning raw bytes."""
    raw = _read_bytes(path, "credential_read_failed")
    try:
        text = raw.decode("utf-8", "strict")
        value = json.loads(text, object_pairs_hook=_reject_duplicate_keys,
                           parse_constant=_reject_constant)
    except CredentialError:
        raise
    except (UnicodeError, ValueError, RecursionError):
        raise CredentialError("credential_corrupt") from None
    return _validate(value)


def _current_revision(path):
    try:
        return read(path)["revision"]
    except CredentialError as error:
        if error.code == "credential_missing":
            return None
        raise CredentialError("credential_conflict") from None


def _ensure_parent(path):
    try:
        runtime_paths.ensure_directory(Path(path).parent)
    except runtime_paths.RuntimePathsError:
        raise CredentialError("runtime_directory_failed") from None


@contextmanager
def _interprocess_lock(path, *, error_code):
    lock_path = Path(path).with_name(Path(path).name + ".lock")
    descriptor = None
    handle = None
    try:
        if lock_path.is_symlink():
            raise CredentialError(error_code)
        flags = os.O_CREAT | os.O_RDWR | getattr(os, "O_BINARY", 0) | getattr(os, "O_NOFOLLOW", 0)
        descriptor = os.open(str(lock_path), flags, 0o600)
        handle = os.fdopen(descriptor, "r+b")
        descriptor = None
        if not stat.S_ISREG(os.fstat(handle.fileno()).st_mode):
            raise CredentialError(error_code)
        if os.name != "nt":
            os.chmod(lock_path, 0o600)
            import fcntl
            fcntl.flock(handle.fileno(), fcntl.LOCK_EX)
            try:
                yield
            finally:
                fcntl.flock(handle.fileno(), fcntl.LOCK_UN)
        else:
            import msvcrt
            handle.seek(0, os.SEEK_END)
            if handle.tell() == 0:
                handle.write(b"\0")
                handle.flush()
            while True:
                try:
                    handle.seek(0)
                    msvcrt.locking(handle.fileno(), msvcrt.LK_NBLCK, 1)
                    break
                except OSError:
                    import time
                    time.sleep(0.05)
            try:
                yield
            finally:
                handle.seek(0)
                msvcrt.locking(handle.fileno(), msvcrt.LK_UNLCK, 1)
    except CredentialError:
        raise
    except OSError:
        raise CredentialError(error_code) from None
    finally:
        if handle is not None:
            handle.close()
        if descriptor is not None:
            os.close(descriptor)


def _secure_temp(path):
    if os.name == "nt":
        if not runtime_paths._secure_windows_path(path, directory=False):
            raise CredentialError("credential_permission_failed")
    else:
        os.chmod(path, 0o600)


def _fsync_directory(directory):
    if os.name == "nt":
        return
    descriptor = os.open(str(directory), os.O_RDONLY)
    try:
        os.fsync(descriptor)
    finally:
        os.close(descriptor)


def _verify_final(path):
    target = Path(path)
    if target.is_symlink():
        raise CredentialError("credential_permission_failed")
    info = target.stat()
    if not stat.S_ISREG(info.st_mode):
        raise CredentialError("credential_permission_failed")
    if os.name != "nt" and stat.S_IMODE(info.st_mode) != 0o600:
        raise CredentialError("credential_permission_failed")


def save(path, credential, *, expected_revision=None):
    """Atomically replace the credential, comparing the observed revision."""
    target = Path(path)
    if not isinstance(credential, dict):
        raise CredentialError("credential_write_failed")
    if expected_revision is not None and not isinstance(expected_revision, str):
        raise CredentialError("credential_write_failed")
    stored = dict(credential)
    stored["schema_version"] = SCHEMA_VERSION
    stored["revision"] = secrets.token_urlsafe(32)
    stored["saved_at"] = utc_now()
    try:
        _validate(stored)
    except CredentialError:
        raise CredentialError("credential_write_failed") from None
    raw = json.dumps(stored, ensure_ascii=False, separators=(",", ":"),
                     allow_nan=False).encode("utf-8")
    _ensure_parent(target)
    with _WRITE_LOCK:
        with _interprocess_lock(target, error_code="credential_write_failed"):
            current = _current_revision(target)
            if expected_revision is None:
                if current is not None:
                    raise CredentialError("credential_conflict")
            elif current is None or not secrets.compare_digest(current, expected_revision):
                raise CredentialError("credential_conflict")
            descriptor = -1
            temp = None
            try:
                descriptor, name = tempfile.mkstemp(
                    prefix=".credential.", suffix=".tmp", dir=str(target.parent))
                temp = Path(name)
                _secure_temp(temp)
                with os.fdopen(descriptor, "wb") as handle:
                    descriptor = -1
                    handle.write(raw)
                    handle.flush()
                    os.fsync(handle.fileno())
                if _current_revision(target) != current:
                    raise CredentialError("credential_conflict")
                os.replace(temp, target)
                temp = None
                _fsync_directory(target.parent)
                _verify_final(target)
            except CredentialError:
                raise
            except (OSError, ValueError, TypeError):
                raise CredentialError("credential_write_failed") from None
            finally:
                if descriptor != -1:
                    os.close(descriptor)
                if temp is not None:
                    try:
                        temp.unlink()
                    except OSError:
                        pass
    return stored


def delete(path, *, expected_revision=None):
    """Delete the credential under the lock; ``None`` means unconditional."""
    target = Path(path)
    if expected_revision is not None and not isinstance(expected_revision, str):
        raise CredentialError("credential_delete_failed")
    try:
        if not target.parent.exists():
            return True
        if not target.exists() and not target.is_symlink():
            return True
    except OSError:
        raise CredentialError("credential_delete_failed") from None
    with _WRITE_LOCK:
        with _interprocess_lock(target, error_code="credential_delete_failed"):
            if target.is_symlink():
                raise CredentialError("credential_delete_failed")
            if not target.exists():
                return True
            if expected_revision is not None:
                current = _current_revision(target)
                if current is None:
                    return True
                if not secrets.compare_digest(current, expected_revision):
                    raise CredentialError("credential_conflict")
            try:
                target.unlink()
            except FileNotFoundError:
                return True
            except OSError:
                raise CredentialError("credential_delete_failed") from None
            try:
                _fsync_directory(target.parent)
            except OSError:
                raise CredentialError("credential_delete_failed") from None
            return True
