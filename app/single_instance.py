"""Same-user, same-platform single-instance guard for the desktop GUI.

A per-user OS file lock decides who is the running instance. The instance that
holds the lock also listens on a small local endpoint; a second launch asks that
instance to come to the front, then exits without creating a window.

The lock is an operating-system lock (flock on POSIX, msvcrt.locking on
Windows), so it is released automatically when the process exits or crashes:
there is no stale-lock cleanup and no PID reuse guessing. Nothing sensitive is
stored in the lock file; the activation endpoint only carries one fixed word.
"""

from __future__ import annotations

import os
import socket
import sys
import threading
from pathlib import Path

_LOCK_NAME = "instance.lock"
_ACTIVATE_NAME = "instance.activate"
_ACTIVATE_COMMAND = b"activate\n"
_ACTIVATE_TIMEOUT = 5.0
_LISTEN_TIMEOUT = 0.25


def _state_directory():
    """Return the per-user state directory used by the desktop client log."""
    if os.name == "nt":
        base = os.environ.get("LOCALAPPDATA") or os.path.join(os.path.expanduser("~"), "AppData", "Local")
    elif sys.platform == "darwin":
        base = os.path.join(os.path.expanduser("~"), "Library", "Logs")
    else:
        base = os.environ.get("XDG_STATE_HOME") or os.path.join(os.path.expanduser("~"), ".local", "state")
    return Path(base) / "GitHubPRDesk"


class InstanceLock:
    """Holds the instance lock handle and the activation listener."""

    def __init__(self, state_dir):
        self._state_dir = state_dir
        self._handle = None
        self._listener = None
        self._thread = None
        self._stop = threading.Event()
        self._on_activate = None
        self._activate_path = None
        self._closed = False

    # -- activation ---------------------------------------------------------
    def on_activate(self, callback):
        """Register the callback run when another launch asks this instance to
        come to the front. It receives no arguments."""
        self._on_activate = callback
        self._start_listener()

    def _start_listener(self):
        if self._thread is not None or self._state_dir is None:
            return
        if not _can_listen():
            return
        path = self._state_dir / _ACTIVATE_NAME
        try:
            if path.exists():
                path.unlink()
            server = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
            server.bind(str(path))
            server.listen(1)
            server.settimeout(_LISTEN_TIMEOUT)
            try:
                os.chmod(path, 0o600)
            except OSError:
                pass
        except OSError:
            return
        self._listener = server
        self._activate_path = path
        self._thread = threading.Thread(target=self._serve, daemon=True, name="instance-activate")
        self._thread.start()

    def _serve(self):
        while not self._stop.is_set():
            try:
                connection, _ = self._listener.accept()
            except socket.timeout:
                continue
            except OSError:
                break
            try:
                data = connection.recv(64)
            except OSError:
                data = b""
            finally:
                try:
                    connection.close()
                except OSError:
                    pass
            if data == _ACTIVATE_COMMAND and self._on_activate is not None:
                try:
                    self._on_activate()
                except Exception:
                    pass

    # -- lifecycle ----------------------------------------------------------
    def release(self):
        if self._closed:
            return
        self._closed = True
        self._stop.set()
        if self._listener is not None:
            try:
                self._listener.close()
            except OSError:
                pass
        if self._activate_path is not None:
            try:
                self._activate_path.unlink()
            except OSError:
                pass
        if self._handle is not None:
            try:
                self._handle.close()
            except OSError:
                pass
            self._handle = None

    def holds_lock(self):
        return self._handle is not None and not self._closed


def _can_listen():
    return hasattr(socket, "AF_UNIX")


def _take_os_lock(handle):
    """Try a non-blocking exclusive OS lock; Windows locks byte 0 only."""
    try:
        if os.name == "nt":
            import msvcrt

            handle.seek(0)
            msvcrt.locking(handle.fileno(), msvcrt.LK_NBLCK, 1)
            return True
        import fcntl

        fcntl.flock(handle.fileno(), fcntl.LOCK_EX | fcntl.LOCK_NB)
        return True
    except (OSError, ValueError):
        return False


def _request_activate(activate_path):
    """Ask the running instance to come to the front. Returns True on delivery."""
    if not _can_listen() or not activate_path.exists():
        return False
    try:
        client = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
        client.settimeout(_ACTIVATE_TIMEOUT)
        try:
            client.connect(str(activate_path))
            client.sendall(_ACTIVATE_COMMAND)
        finally:
            client.close()
        return True
    except OSError:
        return False


def acquire():
    """Become the single instance, or request activation and return None.

    Returns an ``InstanceLock`` when this process should run the window, or
    ``None`` when another instance already holds the lock (after best-effort
    activation). If the lock file itself cannot be opened the app still starts
    with an unlocked lock object rather than refusing to run.
    """
    state = _state_directory()
    try:
        state.mkdir(parents=True, exist_ok=True)
    except OSError:
        return InstanceLock(None)

    lock_path = state / _LOCK_NAME
    handle = None
    try:
        flags = os.O_RDWR | os.O_CREAT | getattr(os, "O_CLOEXEC", 0)
        descriptor = os.open(str(lock_path), flags, 0o600)
        handle = os.fdopen(descriptor, "r+b", buffering=0)
    except OSError:
        return InstanceLock(None)

    if not _take_os_lock(handle):
        handle.close()
        _request_activate(state / _ACTIVATE_NAME)
        return None

    try:
        handle.seek(0)
        handle.truncate()
        handle.write(f"{os.getpid()}\n".encode("ascii"))
    except OSError:
        pass

    lock = InstanceLock(state)
    lock._handle = handle
    return lock
