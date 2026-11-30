#!/usr/bin/env python3
"""Foreground cross-platform launcher for the loopback web service."""

from __future__ import annotations

import os
from pathlib import Path
import shutil
import subprocess
import webbrowser

import server


def is_wsl():
    if os.name == "nt":
        return False
    try:
        version = Path("/proc/version").read_text(encoding="utf-8", errors="ignore").lower()
        return "microsoft" in version or bool(os.environ.get("WSL_DISTRO_NAME"))
    except OSError:
        return bool(os.environ.get("WSL_DISTRO_NAME"))


def open_browser(url):
    """Open the local URL using the native platform handoff, if available."""
    if is_wsl():
        opener = shutil.which("wslview")
        if opener:
            try:
                result = subprocess.run(
                    [opener, url], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
                    timeout=10, check=False,
                )
                if result.returncode == 0:
                    return True
            except (OSError, subprocess.SubprocessError):
                pass
        windows_cmd = shutil.which("cmd.exe")
        if windows_cmd:
            try:
                completed = subprocess.run(
                    [windows_cmd, "/c", "start", "", url],
                    stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
                    timeout=5, check=False,
                )
                return completed.returncode == 0
            except (OSError, subprocess.SubprocessError):
                return False
        return False
    try:
        return bool(webbrowser.open(url, new=2, autoraise=True))
    except Exception:
        return False


def run():
    service = server.create_server(0)
    service.on_stop = service.shutdown
    origin = service.expected_origin
    print(f"GitHub PR Tool: {origin}/", flush=True)
    if not open_browser(origin + "/"):
        print("The browser could not be opened automatically. Open the local address above in your browser.",
              flush=True)
    try:
        service.serve_forever(poll_interval=0.25)
    except KeyboardInterrupt:
        print("\nStopping the local service...", flush=True)
    finally:
        service.wait_for_requests(30)
        write_was_in_flight = bool(getattr(service, "write_in_flight", False))
        service.session = None
        service.server_close()
        if write_was_in_flight:
            print("A GitHub write may have an uncertain outcome. Inspect GitHub before deciding whether to retry.",
                  flush=True)
    return 0


if __name__ == "__main__":
    raise SystemExit(run())
