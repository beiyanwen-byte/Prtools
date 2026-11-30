"""Capture synthetic Tk UI review screenshots on Windows with Pillow installed.

Run from the AiTools project root with Windows Python:
    py -3 -B tests/capture_ui_screenshots.py
The harness does not connect to GitHub or perform a write operation.
"""

from __future__ import annotations

import ctypes
from ctypes import wintypes
import sys
import time
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
APP = ROOT / "app"
if str(APP) not in sys.path:
    sys.path.insert(0, str(APP))

try:
    from PIL import ImageGrab
except ImportError as error:
    raise SystemExit("Install Pillow in the Windows Python environment to capture screenshots.") from error

import tkinter as tk
from desktop_gui import DesktopApp


class SyntheticBackend:
    def sign_out(self):
        pass

    def close(self):
        pass

    def activity(self):
        return {"records": []}

    def list_workflow_tag_runs(self, *, reset=False, workflow_name=None):
        return {"runs": [], "has_more": False, "scan_limited": False, "warning": ""}

    def workflow_run_approvals(self, _run_id):
        return {"records": [], "truncated": False}

    def suggest_tag_name(self, branch):
        return {"suggestion": "v1.2.3-example" if branch == "release-example" else "1.2.3-demo",
                "matched_count": 2, "source": "origin"}

    def create_remote_tag(self, *_args, **_kwargs):
        raise AssertionError("Screenshot harness must not create remote tags")

    def load_settings(self):
        return {"draft": {}, "tag_rules": {"branch_filter": "env-d*", "suggestions": [
            {"branch": "release-example", "prefix": "v1.", "suffix": "-example"}]}}


def wait_for_idle(app, timeout=10):
    deadline = time.monotonic() + timeout
    while app.busy and time.monotonic() < deadline:
        app.update()
        time.sleep(.02)
    app.update()
    if app.busy:
        raise RuntimeError("Synthetic UI action did not finish in time")


def capture(app, path, window=None):
    target = window or app
    target.update_idletasks()
    target.update()
    user32 = ctypes.windll.user32
    hwnd = user32.GetAncestor(target.winfo_id(), 2) or target.winfo_id()
    time.sleep(.15)
    try:
        image = ImageGrab.grab(window=hwnd)
    except (TypeError, OSError):
        rect = wintypes.RECT()
        if not user32.GetWindowRect(hwnd, ctypes.byref(rect)):
            raise OSError("Could not locate the Tk window for screenshot capture")
        image = ImageGrab.grab(bbox=(rect.left, rect.top, rect.right, rect.bottom))
    image.save(path)
    print(f"Captured {path.name}: size={image.size}")


def main():
    output = ROOT / "docs" / "changes" / "ui-ux-redesign" / "screenshots"
    output.mkdir(parents=True, exist_ok=True)
    app = DesktopApp(SyntheticBackend())
    user32 = ctypes.windll.user32
    screen_width, screen_height = user32.GetSystemMetrics(0), user32.GetSystemMetrics(1)
    app.overrideredirect(True)
    app.geometry(f"{min(1280, screen_width)}x{min(820, screen_height)}+0+0")
    app.deiconify()
    app.update()
    for attribute in ("_restore_after_id", "_environment_check_after_id"):
        identifier = getattr(app, attribute, None)
        if identifier:
            app.after_cancel(identifier)
            setattr(app, attribute, None)

    try:
        app.workspace_path.set(r"C:\Synthetic\workspace")
        app.account.set("Not connected / 未连接")
        app.status.set("选择本地仓库 / Choose a local repository")
        root = app.repo_tree.insert("", "end", text=r"C:\Synthetic\workspace", open=True)
        for name in ("example-model", "example-library", "example-service"):
            item = app.repo_tree.insert(root, "end", text=name)
            if name == "example-service":
                app.repo_tree.selection_set(item)
        capture(app, output / "00-workspace.png")

        app.account.set("Connected as synthetic-user / 已连接 synthetic-user")
        app.repo_path.set(r"C:\Synthetic\workspace\example-service")
        app.repo_info = {"repository": "example-owner/example-service", "login": "synthetic-user",
                         "private": True, "current_branch": "demo-deploy-1"}
        app.remote_fresh = app.tags_fresh = True
        app.remote_branches = ["main", "demo-deploy-1", "demo-deploy-2", "feature-example", "release-example"]
        app.remote_branch_shas = {name: f"{i:040x}" for i, name in enumerate(app.remote_branches, 1)}
        app.base.set("origin/main")
        app.source.set("origin/demo-deploy-1")
        app._filter_branch_options()
        app._apply_tag_rules({"branch_filter": "demo-deploy-*", "suggestions": [
            {"branch": "release-example", "prefix": "v1.", "suffix": "-example"}]},
            app.repo_info["repository"])
        app.status.set("合成界面检查 / Synthetic UI review data")

        app._workflow_tags_loaded({"runs": [{
            "id": 12345, "tag": "v1.2.3-demo", "run_number": 42, "run_attempt": 1,
            "status": "waiting", "conclusion": "", "created_at": "2026-11-27T09:30:00Z",
            "actor": "trigger_user", "jobs": [
                {"environment": "synthetic-cluster/d1", "state": "success", "sync_confirmed": True},
                {"environment": "synthetic-cluster/t1", "state": "waiting"},
                {"environment": "synthetic-cluster/t3", "state": "failure"}],
            "approval_state": "loaded",
            "approvals": {"records": [
                {"environment": "synthetic-cluster/t1", "state": "approved", "user": "reviewer_example"}],
                "truncated": False},
            "branches": {"available": True, "exact": ["demo-deploy-1"], "exact_count": 1,
                         "related": ["main"], "related_count": 1},
        }], "has_more": True, "scan_limited": False, "warning": ""}, reset=True)
        wait_for_idle(app)
        app.notebook.select(app.workflow_tab)
        capture(app, output / "01-workflow.png")
        app.workflow_detail_canvas.yview_moveto(1.0)
        capture(app, output / "01-workflow-details-bottom.png")

        app.branch_tag_data = [
            {"name": "demo-deploy-1", "sha": "a" * 40, "tags": [{"name": "v1.2.3-demo"}, {"name": "v1.2.2-demo"}]},
            {"name": "demo-deploy-2", "sha": "b" * 40, "tags": [{"name": "v1.2.1-demo"}]},
            {"name": "release-example", "sha": "c" * 40, "tags": [{"name": "v1.2.0-example"}]},
        ]
        app.notebook.select(app.tags_tab)
        app.update()
        app._render_branch_tags()
        time.sleep(.15)
        app.update()
        capture(app, output / "02-tags.png")

        app.comparison = {"status": "ahead", "ahead_by": 3, "behind_by": 1, "complete": True,
                          "base_sha": "a" * 40, "source_sha": "b" * 40}
        app.file_items = [
            {"filename": "src/main/java/example/Service.java", "additions": 8, "deletions": 2,
             "patch_status": "available", "patch": "@@ -1,2 +1,8 @@\n-old line\n+new line\n"},
            {"filename": "src/test/java/example/ServiceTest.java", "additions": 4, "deletions": 0,
             "patch_status": "available", "patch": "@@ -1 +1,5 @@\n+synthetic test\n"},
        ]
        app._render_file_tree()
        app.summary.set("ahead · +3 / -1 commits · 2 files · complete=True")
        app.files.selection_set("file:0")
        app.show_file()
        app.notebook.select(app.notebook.tabs()[2])
        capture(app, output / "03-changes.png")

        app.notebook.select(app.notebook.tabs()[3])
        app.title_var.set("Synthetic PR title")
        app.body.delete("1.0", "end")
        app.body.insert("1.0", "Synthetic description for UI review.\n\nNo real repository data.")
        app.repo_info["repository"] = "example-owner/synthetic-repo"
        app.selected_reviewers = ["copilot", "reviewer_example"]
        app.special_reviewers = {"copilot"}
        app.verified_reviewers = {"reviewer_example"}
        app._render_selected_reviewers()
        app._reviewers_found({"reviewers": [{"login": "reviewer_example", "name": "Synthetic Reviewer"}]})
        app.reviewer_results.selection_set(0)
        app._update_controls()
        capture(app, output / "04-pr-reviewers.png")
        app.comparison = {"complete": True, "ahead_by": 1, "base_sha": "a" * 40, "source_sha": "b" * 40}
        app.inspection = {"exists": False}
        app.pr_result.configure(text="未发现匹配的开放 PR / No matching open PR found")
        app.verified_reviewers = set(app.selected_reviewers)
        app._update_controls()
        app.confirm_create()
        pr_dialog = next(child for child in app.winfo_children() if isinstance(child, tk.Toplevel))
        capture(app, output / "05-pr-confirmation.png", pr_dialog)
        pr_dialog.destroy()

        app.tags_fresh = app.remote_fresh = True
        app.repo_info["repository"] = "example-owner/example-service"
        app.remote_branch_shas["release-example"] = "c" * 40
        app.confirm_create_tag({"name": "release-example", "sha": "c" * 40})
        wait_for_idle(app)
        tag_dialog = next(child for child in app.winfo_children() if isinstance(child, tk.Toplevel))
        capture(app, output / "06-create-tag.png", tag_dialog)
        tag_dialog.destroy()
        app.status.set("合成界面检查 / Synthetic UI review data")

        app.source_commit_items = [{"sha": "a" * 40, "authored_at": "2026-11-27T09:00:00+00:00",
                                    "author": "Synthetic Author", "subject": "Synthetic commit subject"}]
        app.commit_list.delete(*app.commit_list.get_children())
        app.commit_list.insert("", "end", iid="0", text="aaaaaaaa", values=(
            "2026-11-27 09:00", "Synthetic Author", "Synthetic commit subject"))
        app.commit_summary.set("1 个 Source 提交 / 1 source commit · Synthetic data")
        app._set_text(app.commit_view, "Synthetic commit body\n\nDetails shown on selection.")
        app.notebook.select(app.notebook.tabs()[4])
        capture(app, output / "07-source-commits.png")

        app._render_activity({"records": [
            {"time": "09:30:00", "stage": "fetch", "outcome": "ok", "detail": "Fetched 12 origin branches."},
            {"time": "09:31:00", "stage": "workflow/list", "outcome": "warning", "detail": "Approval history unavailable for one run."},
            {"time": "09:32:00", "stage": "compare", "outcome": "error", "detail": "Synthetic comparison error."},
        ]})
        app.notebook.select(app.notebook.tabs()[5])
        capture(app, output / "08-activity.png")

        app.geometry(f"{min(1120, screen_width)}x{min(720, screen_height)}+0+0")
        app.update()
        app.notebook.select(app.workflow_tab)
        capture(app, output / "09-workflow-compact.png")
        app.notebook.select(app.notebook.tabs()[3])
        capture(app, output / "10-pr-compact.png")
        app.pr_canvas.yview_moveto(1.0)
        app.verified_reviewers.clear()
        app._render_selected_reviewers()
        app._update_controls()
        capture(app, output / "10-pr-compact-unverified.png")
        app.verified_reviewers = set(app.selected_reviewers)
        app._update_controls()
        capture(app, output / "10-pr-compact-bottom.png")

        screenshots = sorted(output.glob("*.png"))
        print(f"Captured {len(screenshots)} synthetic UI screenshots:")
        for path in screenshots:
            print(path.name)
    finally:
        app.destroy()


if __name__ == "__main__":
    main()
