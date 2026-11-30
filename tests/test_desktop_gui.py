"""Tk GUI smoke tests; skipped on Python builds without tkinter."""

import unittest

try:
    import tkinter  # noqa: F401
except ModuleNotFoundError:
    tkinter_available = False
else:
    tkinter_available = True

if tkinter_available:
    from desktop_gui import DesktopApp


SYNTHETIC_TAG_RULES = {"branch_filter": "release-*", "suggestions": [
    {"branch": "release-example", "prefix": "v2.5.", "suffix": "-demo"},
]}


def workflow_detail_text(app):
    """Collect visible text from the structured read-only Workflow detail cards."""
    parts = []

    def visit(widget):
        if widget.winfo_class() in ("TLabel", "Label"):
            text = widget.cget("text")
            if text:
                parts.append(str(text))
        elif widget.winfo_class() == "TLabelframe":
            title = widget.cget("text")
            if title:
                parts.append(str(title))
        for child in widget.winfo_children():
            visit(child)

    visit(app._workflow_detail_content)
    return "\n".join(parts)


@unittest.skipUnless(tkinter_available, "tkinter is unavailable in this Python environment")
class DesktopGuiBranchSearchTests(unittest.TestCase):
    class StubBackend:
        def __init__(self, draft=None):
            self.draft = draft or {}
            self.compare_calls = []
            self.inspect_calls = []
            self.branch_save_calls = []
            self.commit_detail_calls = []
            self.tag_suggestion_calls = []
            self.workflow_calls = []
            self.workflow_approval_calls = []
            self.tag_load_calls = 0
            self.comparison = {
                "repository": "owner/repo", "base": "main", "source": "feature",
                "base_sha": "a" * 40, "source_sha": "b" * 40,
                "status": "ahead", "ahead_by": 1, "behind_by": 0,
                "complete": True, "files": [], "commits": [],
                "default_title": "Synthetic title", "default_body": "Synthetic body",
            }

        def sign_out(self):
            pass

        def close(self):
            pass

        def connect_saved_repository(self, path, *, expected_repository=None):
            return None

        def save_repository_credential(self):
            return {"saved": True}

        def load_settings(self):
            return {"draft": self.draft, "tag_rules": SYNTHETIC_TAG_RULES}

        def remember_branch_selection(self, base, source):
            self.branch_save_calls.append((base, source))
            return {"saved": True}

        def compare(self, base, source):
            self.compare_calls.append((base, source))
            return {**self.comparison, "base": base, "source": source}

        def inspect(self, base, source):
            self.inspect_calls.append((base, source))
            return {"exists": False, "pull_request": None}

        def list_branch_tags(self):
            self.tag_load_calls += 1
            return {"branch_count": 0, "tagged_branch_count": 0, "branches": []}

        def list_workflow_tag_runs(self, *, reset=False, workflow_name="build-and-push"):

            self.workflow_calls.append((reset, workflow_name))
            return {"runs": [], "has_more": False, "scan_limited": False, "warning": ""}

        def workflow_run_approvals(self, run_id):
            self.workflow_approval_calls.append(run_id)
            return {"records": [], "truncated": False}

        def source_commit_detail(self, sha):
            self.commit_detail_calls.append(sha)
            return {"sha": sha, "message": "Synthetic title\n\nFull message body", "truncated": False}

        def suggest_tag_name(self, branch):
            self.tag_suggestion_calls.append(branch)
            return {"suggestion": "v2.5.1014-demo", "matched_count": 7}

        def activity(self):
            return {"records": []}

    def test_ui_navigation_order_and_minimum_geometry(self):
        app = DesktopApp(self.StubBackend())
        app.withdraw()
        try:
            tabs = [app.notebook.tab(tab, "text") for tab in app.notebook.tabs()]
            self.assertEqual([
                "Workflow / 部署", "Tags / 标签", "代码差异 / Changes",
                "PR 与审核人 / PR & Reviewers", "Source 提交记录 / Source Commits",
                "运行日志 / Activity",
            ], tabs)
            self.assertEqual((1120, 720), tuple(map(int, app.minsize())))
            self.assertEqual("220", str(app.repo_sidebar.cget("width")))
            self.assertTrue(hasattr(app, "pr_canvas"))
        finally:
            app.destroy()

    def test_commit_page_initial_split_shows_list_and_detail(self):
        app = DesktopApp(self.StubBackend())
        try:
            app.geometry("1120x720+0+0")
            app.deiconify()
            app.notebook.select(app.notebook.tabs()[4])
            app.update()
            self.assertGreaterEqual(app.commit_panes.sashpos(0), 80)
            self.assertGreater(app.commit_list.winfo_height(), 80)
            self.assertGreater(app.commit_view.winfo_height(), 40)
        finally:
            app.destroy()

    def test_base_and_source_search_filter_remote_branches_case_insensitively(self):
        app = DesktopApp(self.StubBackend())
        app.withdraw()
        try:
            app.remote_branches = ["main", "release-example", "feature/example_developing", "feature/payment"]
            app._filter_branch_options()
            self.assertEqual("4/4", app.base_search_count.get())

            app.base_search.set("RELEASE-EXAMPLE")
            self.assertEqual(("origin/release-example",), tuple(app.base_box["values"]))
            self.assertEqual("1/4", app.base_search_count.get())
            self.assertEqual(("origin/main", "origin/release-example", "origin/feature/example_developing", "origin/feature/payment"),
                             tuple(app.source_box["values"]))

            app.source_search.set("EXAMPLE_DEVELOPING")
            self.assertEqual(("origin/feature/example_developing",), tuple(app.source_box["values"]))
            self.assertEqual("1/4", app.source_search_count.get())

            app.base_search.set("")
            self.assertEqual(4, len(app.base_box["values"]))
        finally:
            app.destroy()

    def test_api_branch_value_is_unprefixed_only_after_remote_selection(self):
        class Variable:
            def __init__(self, value):
                self.value = value

            def get(self):
                return self.value

        self.assertEqual("release-example", DesktopApp._selected_remote_branch(Variable("origin/release-example")))
        self.assertEqual("", DesktopApp._selected_remote_branch(Variable("feature/local-only")))

    def test_copilot_is_default_reviewer_after_repository_reconnect(self):
        app = DesktopApp(self.StubBackend())
        app.withdraw()
        try:
            info = {"repository": "owner/repo", "login": "synthetic-user", "private": True,
                    "default_branch": "main", "current_branch": "feature"}
            branches = [{"name": "main", "sha": "a" * 40},
                        {"name": "feature", "sha": "b" * 40}]
            app._connected((info, branches, {}, {"tags_fresh": True}, "", None, SYNTHETIC_TAG_RULES))
            self.assertEqual(["copilot"], app.selected_reviewers)
            self.assertEqual({"copilot"}, app.special_reviewers)
            self.assertEqual(set(), app.verified_reviewers)
            self.assertIn("unverified", app.reviewer_selected.get(0))
        finally:
            app.destroy()

    def test_saved_reviewers_are_prefilled_unverified_until_current_search_matches(self):
        app = DesktopApp(self.StubBackend())
        app.withdraw()
        try:
            app._connected(({
                "repository": "owner/repo", "login": "synthetic-user", "private": True,
                "default_branch": "main", "current_branch": "feature",
            }, [{"name": "main", "sha": "a" * 40},
                {"name": "feature", "sha": "b" * 40}], {
                "repository": "owner/repo", "base_branch": "main", "source_branch": "feature",
                "title": "Saved title", "body": "Saved body", "reviewers": ["REVIEWER_EXAMPLE"],
            }, {"count": 2, "added": 0, "updated": 0}, "", None, SYNTHETIC_TAG_RULES))
            self.assertEqual(["REVIEWER_EXAMPLE", "copilot"], app.selected_reviewers)
            self.assertEqual(set(), app.verified_reviewers)
            self.assertTrue(app.create_button.instate(["disabled"]))

            app._reviewers_found({"reviewers": [{"login": "reviewer_example", "name": "Reviewer"}]})
            self.assertEqual(["reviewer_example", "copilot"], app.selected_reviewers)
            self.assertEqual({"reviewer_example"}, app.verified_reviewers)
        finally:
            app.destroy()

    def test_remembered_repository_branches_restore_without_reusing_unrelated_draft(self):
        from unittest.mock import patch
        app = DesktopApp(self.StubBackend())
        app.withdraw()
        try:
            info = {"repository": "owner/repo", "login": "synthetic-user", "private": True,
                    "current_branch": "feature"}
            branches = [{"name": name, "sha": "a" * 40} for name in ("main", "feature", "dev")]
            draft = {"repository": "owner/repo", "base_branch": "main", "source_branch": "feature",
                     "title": "Old title", "body": "Old body", "reviewers": ["old-reviewer"]}
            selection = {"repository": "OWNER/REPO", "base_branch": "dev", "source_branch": "feature"}
            with patch.object(app, "_schedule_auto_compare") as compare:
                app._connected((info, branches, draft, {"tags_fresh": False}, "", selection, SYNTHETIC_TAG_RULES))
            self.assertEqual("origin/dev", app.base.get())
            self.assertEqual("origin/feature", app.source.get())
            self.assertEqual("", app.title_var.get())
            self.assertEqual(["copilot"], app.selected_reviewers)
            compare.assert_called_once()
        finally:
            app.destroy()

    def test_missing_remembered_branch_is_left_blank_not_replaced(self):
        from unittest.mock import patch
        app = DesktopApp(self.StubBackend())
        app.withdraw()
        try:
            info = {"repository": "owner/repo", "login": "synthetic-user", "private": True,
                    "current_branch": "feature"}
            branches = [{"name": "feature", "sha": "a" * 40}]
            selection = {"repository": "owner/repo", "base_branch": "removed", "source_branch": "feature"}
            with patch.object(app, "_schedule_auto_compare") as compare:
                app._connected((info, branches, {}, {"tags_fresh": False}, "", selection, SYNTHETIC_TAG_RULES))
            self.assertEqual("", app.base.get())
            self.assertEqual("origin/feature", app.source.get())
            self.assertIn("saved branch is unavailable", app.status.get())
            compare.assert_not_called()
        finally:
            app.destroy()

    def test_branch_changes_are_saved_automatically_per_selection(self):
        from unittest.mock import patch
        backend = self.StubBackend()
        app = DesktopApp(backend)
        app.withdraw()
        try:
            app.repo_info = {"repository": "owner/repo"}
            app.remote_fresh = True
            app.remote_branches = ["main", "feature"]
            with patch.object(app, "_schedule_auto_compare"):
                app.base.set("origin/main")
                app._branch_selection_changed()
                deadline = __import__("time").monotonic() + 5
                while app.busy and __import__("time").monotonic() < deadline:
                    app.update()
                    __import__("time").sleep(.02)
                app.source.set("origin/feature")
                app._branch_selection_changed()
                deadline = __import__("time").monotonic() + 5
                while app.busy and __import__("time").monotonic() < deadline:
                    app.update()
                    __import__("time").sleep(.02)
            self.assertEqual([("main", ""), ("main", "feature")], backend.branch_save_calls)
        finally:
            app.destroy()

    def test_branch_save_failure_warns_and_does_not_block_comparison(self):
        from unittest.mock import patch
        from desktop_backend import DesktopBackendError
        backend = self.StubBackend()
        def fail(_base, _source):
            raise DesktopBackendError("preferences_save_failed", "Could not save preferences.")
        backend.remember_branch_selection = fail
        app = DesktopApp(backend)
        app.withdraw()
        try:
            app.workspace_path.set("synthetic-workspace")
            app.repo_info = {"repository": "owner/repo"}
            app.remote_fresh = True
            app.base.set("origin/main")
            app.source.set("origin/feature")
            with patch("desktop_gui.messagebox.showwarning") as warning, \
                    patch.object(app, "_schedule_auto_compare") as compare:
                app._branch_selection_changed()
                deadline = __import__("time").monotonic() + 5
                while app.busy and __import__("time").monotonic() < deadline:
                    app.update()
                    __import__("time").sleep(.02)
                warning.assert_called_once()
                compare.assert_called_once()
        finally:
            app.destroy()

    def test_copilot_appears_as_special_reviewer_and_can_be_selected(self):
        app = DesktopApp(self.StubBackend())
        app.withdraw()
        try:
            bot = "copilot"
            app._reviewers_found({"reviewers": [{
                "login": bot, "name": "GitHub Copilot code review (special reviewer)",
                "kind": "copilot",
            }]})
            self.assertIn("Copilot code review", app.reviewer_results.get(0))
            app.reviewer_results.selection_set(0)
            app.add_reviewer()
            self.assertEqual([bot], app.selected_reviewers)
            self.assertIn(bot, app.special_reviewers)
            self.assertIn(bot, app.verified_reviewers)
        finally:
            app.destroy()

    def test_reviewer_searches_are_additive_within_the_current_comparison(self):
        app = DesktopApp(self.StubBackend())
        app.withdraw()
        try:
            app.selected_reviewers = ["copilot", "reviewer_example"]
            app.special_reviewers = {"copilot"}
            app.verified_reviewers = {"copilot"}
            app._reviewers_found({"reviewers": [{"login": "reviewer_example", "name": "Reviewer"}]})
            self.assertEqual({"copilot", "reviewer_example"}, app.verified_reviewers)
            self.assertNotIn("unverified", app.reviewer_selected.get(0))
        finally:
            app.destroy()

    def test_unverified_reviewers_keep_create_clickable_and_are_checked_before_confirmation(self):
        from unittest.mock import patch
        backend = self.StubBackend()
        search_calls = []

        def search_reviewers(query):
            search_calls.append(query)
            if query == "copilot":
                return {"reviewers": [{"login": "copilot", "name": "Copilot", "kind": "copilot"}]}
            return {"reviewers": [{"login": "reviewer_example", "name": "Reviewer"}]}

        backend.search_reviewers = search_reviewers
        app = DesktopApp(backend)
        app.withdraw()
        try:
            app.repo_info = {"repository": "owner/repo"}
            app.base.set("origin/main")
            app.source.set("origin/feature")
            app.comparison = {
                "base": "main", "source": "feature", "base_sha": "a" * 40,
                "source_sha": "b" * 40, "complete": True, "ahead_by": 2,
            }
            app.inspection = {"base": "main", "source": "feature", "exists": False}
            app.title_var.set("Synthetic PR")
            app.selected_reviewers = ["reviewer_example", "copilot"]
            app.special_reviewers = {"copilot"}
            app.verified_reviewers.clear()
            app._render_selected_reviewers()
            app._update_controls()
            self.assertTrue(app.create_button.instate(["!disabled"]))
            self.assertIn("Click Create to verify", app.create_hint.cget("text"))

            with patch.object(app, "_show_create_confirmation") as show_confirmation:
                app.confirm_create()
                deadline = __import__("time").monotonic() + 5
                while app.busy and __import__("time").monotonic() < deadline:
                    app.update()
                    __import__("time").sleep(.02)
                self.assertFalse(app.busy)
                self.assertEqual(["reviewer_example", "copilot"], search_calls)
                self.assertEqual({"reviewer_example", "copilot"}, app.verified_reviewers)
                show_confirmation.assert_called_once()
        finally:
            app.destroy()

    def test_pr_create_failure_is_shown_inline_and_in_error_dialog(self):
        from unittest.mock import patch
        from desktop_backend import DesktopBackendError
        app = DesktopApp(self.StubBackend())
        app.withdraw()
        try:
            error = DesktopBackendError("reviewer_validation_failed", "Synthetic reviewer validation error")
            with patch("desktop_gui.messagebox.showerror") as show_error:
                app._pr_create_failed(error)
            self.assertIn("Synthetic reviewer validation error", app.pr_result.cget("text"))
            show_error.assert_called_once()
        finally:
            app.destroy()

    def test_tag_create_failure_is_shown_inline_and_in_error_dialog(self):
        from unittest.mock import patch
        from desktop_backend import DesktopBackendError
        app = DesktopApp(self.StubBackend())
        app.withdraw()
        try:
            app.tags_fresh = True
            error = DesktopBackendError("tag_exists", "Synthetic tag already exists")
            with patch("desktop_gui.messagebox.showerror") as show_error:
                app._tag_create_failed(error)
            self.assertFalse(app.tags_fresh)
            self.assertIn("Synthetic tag already exists", app.tag_result.cget("text"))
            show_error.assert_called_once()
        finally:
            app.destroy()

    def test_last_workspace_directory_is_prefilled_on_startup(self):
        expected = r"C:\synthetic\checkout"
        app = DesktopApp(self.StubBackend({"local_repository_path": expected}))
        app.withdraw()
        try:
            deadline = __import__("time").monotonic() + 3
            while not app.workspace_path.get() and __import__("time").monotonic() < deadline:
                app.update()
                __import__("time").sleep(.02)
            self.assertEqual(expected, app.workspace_path.get())
            self.assertEqual("", app.repo_path.get())
        finally:
            app.destroy()

    def test_workspace_scans_only_root_and_direct_git_children(self):
        import tempfile
        from pathlib import Path
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            (root / "direct" / ".git").mkdir(parents=True)
            (root / "worktree").mkdir()
            (root / "worktree" / ".git").write_text("gitdir: ../other", encoding="utf-8")
            (root / "nested" / "too-deep" / ".git").mkdir(parents=True)
            repositories = DesktopApp._find_workspace_repositories(directory)
        self.assertEqual(["direct", "worktree"], [name for _path, name in repositories])

    def test_saved_windows_token_is_used_after_git_helper_fails(self):
        from unittest.mock import patch
        from desktop_backend import DesktopBackendError
        backend = self.StubBackend()
        backend.describe_repository = lambda _path: {"repository": "owner/repo"}
        calls = []
        def connect(_path, **kwargs):
            calls.append(kwargs)
            if not kwargs:
                raise DesktopBackendError("credential_missing", "missing")
            return {"repository": "owner/repo", "login": "synthetic-user", "private": True}
        backend.connect_repository = connect
        backend.fetch_remote = lambda: {"count": 0, "added": 0, "updated": 0, "tags_fresh": False}
        backend.load_branches = lambda: []
        app = DesktopApp(backend)
        app.withdraw()
        try:
            app.repo_path.set("synthetic-workspace/project")
            with patch.object(backend, "connect_saved_repository", return_value={"repository": "owner/repo", "login": "synthetic-user", "private": True}) as read, \
                    patch.object(backend, "save_repository_credential") as save:
                app.connect()
                deadline = __import__("time").monotonic() + 5
                while app.busy and __import__("time").monotonic() < deadline:
                    app.update()
                    __import__("time").sleep(.02)
                read.assert_called_once_with("synthetic-workspace/project", expected_repository="owner/repo")
                save.assert_not_called()
            self.assertEqual([{}], calls)
        finally:
            app.destroy()

    def test_saved_repository_token_is_tried_when_git_helper_requires_sso(self):
        from unittest.mock import patch
        from desktop_backend import DesktopBackendError
        backend = self.StubBackend()
        backend.describe_repository = lambda _path: {"repository": "owner/repo"}
        calls = []
        def connect(_path, **kwargs):
            calls.append(kwargs)
            if not kwargs:
                raise DesktopBackendError("github_sso_required", "SSO approval required")
            return {"repository": "owner/repo", "login": "synthetic-user", "private": True}
        backend.connect_repository = connect
        backend.fetch_remote = lambda: {"tags_fresh": False}
        backend.load_branches = lambda: []
        app = DesktopApp(backend)
        app.withdraw()
        try:
            app.repo_path.set("synthetic-workspace/project")
            with patch.object(backend, "connect_saved_repository", return_value={"repository": "owner/repo", "login": "synthetic-user", "private": True}) as saved:
                app.connect()
                deadline = __import__("time").monotonic() + 5
                while app.busy and __import__("time").monotonic() < deadline:
                    app.update()
                    __import__("time").sleep(.02)
            self.assertEqual([{}], calls)
            saved.assert_called_once_with("synthetic-workspace/project", expected_repository="owner/repo")
            self.assertEqual("owner/repo", app.repo_info["repository"])
        finally:
            app.destroy()

    def test_explicit_saved_token_remains_selected_when_git_helper_succeeds(self):
        from unittest.mock import patch
        backend = self.StubBackend()
        calls = []
        def connect(_path, **kwargs):
            calls.append(kwargs)
            return {"repository": "owner/repo", "login": "synthetic-user", "private": True}
        backend.connect_repository = connect
        backend.fetch_remote = lambda: {"count": 0, "added": 0, "updated": 0, "tags_fresh": False}
        backend.load_branches = lambda: []
        app = DesktopApp(backend)
        app.withdraw()
        try:
            app.repo_path.set("synthetic-workspace/project")
            with patch.object(backend, "connect_saved_repository", return_value={"repository": "owner/repo", "login": "synthetic-user", "private": True}) as saved:
                app.connect()
                deadline = __import__("time").monotonic() + 5
                while app.busy and __import__("time").monotonic() < deadline:
                    app.update()
                    __import__("time").sleep(.02)
            self.assertEqual([{}], calls)
            saved.assert_called_once_with("synthetic-workspace/project", expected_repository="owner/repo")
        finally:
            app.destroy()

    def test_manual_token_is_saved_only_after_repository_verification(self):
        from unittest.mock import patch
        backend = self.StubBackend()
        backend.describe_repository = lambda _path: {"repository": "owner/repo"}
        backend.connect_repository = lambda _path, **_kwargs: {
            "repository": "owner/repo", "login": "synthetic-user", "private": True}
        backend.fetch_remote = lambda: {"count": 0, "added": 0, "updated": 0, "tags_fresh": False}
        backend.load_branches = lambda: []
        app = DesktopApp(backend)
        app.withdraw()
        try:
            app.repo_path.set("synthetic-workspace/project")
            with patch.object(backend, "save_repository_credential") as save:
                app.connect(token="synthetic-token")
                deadline = __import__("time").monotonic() + 5
                while app.busy and __import__("time").monotonic() < deadline:
                    app.update()
                    __import__("time").sleep(.02)
                save.assert_called_once_with()
            self.assertEqual("owner/repo", app.repo_info["repository"])
        finally:
            app.destroy()

    def test_unavailable_platform_store_keeps_session_and_shows_hint(self):
        from unittest.mock import patch
        from desktop_backend import DesktopBackendError
        backend = self.StubBackend()
        backend.describe_repository = lambda _path: {"repository": "owner/repo"}
        backend.connect_repository = lambda _path, **_kwargs: {
            "repository": "owner/repo", "login": "synthetic-user", "private": True}
        backend.fetch_remote = lambda: {"tags_fresh": False}
        backend.load_branches = lambda: []
        app = DesktopApp(backend)
        app.withdraw()
        try:
            app.workspace_path.set("synthetic-workspace")
            app.repo_path.set("synthetic-workspace/project")
            with patch.object(backend, "save_repository_credential", side_effect=DesktopBackendError(
                    "credential_store_unavailable", "Install libsecret-tools and unlock a keyring.")):
                app.connect(token="synthetic-token")
                deadline = __import__("time").monotonic() + 5
                while app.busy and __import__("time").monotonic() < deadline:
                    app.update()
                    __import__("time").sleep(.02)
            self.assertEqual("owner/repo", app.repo_info["repository"])
            self.assertIn("session only", app.status.get())
            self.assertIn("libsecret-tools", app.status.get())
            self.assertNotIn("synthetic-token", app.status.get())
        finally:
            app.destroy()

    def test_invalid_manual_token_is_never_saved(self):
        from unittest.mock import patch
        from desktop_backend import DesktopBackendError
        backend = self.StubBackend()
        backend.describe_repository = lambda _path: {"repository": "owner/repo"}
        def reject(_path, **_kwargs):
            raise DesktopBackendError("github_auth_failed", "bad token")
        backend.connect_repository = reject
        app = DesktopApp(backend)
        app.withdraw()
        try:
            app.repo_path.set("synthetic-workspace/project")
            with patch.object(backend, "save_repository_credential") as save, \
                    patch("desktop_gui.simpledialog.askstring", return_value=None):
                app.connect(token="invalid-synthetic-token")
                deadline = __import__("time").monotonic() + 5
                while app.busy and __import__("time").monotonic() < deadline:
                    app.update()
                    __import__("time").sleep(.02)
                save.assert_not_called()
        finally:
            app.destroy()

    def test_auth_failure_prompts_for_token_but_network_failure_does_not(self):
        from unittest.mock import patch
        from desktop_backend import DesktopBackendError
        app = DesktopApp(self.StubBackend())
        app.withdraw()
        try:
            app.repo_path.set("synthetic-workspace/project")
            with patch("desktop_gui.simpledialog.askstring", return_value=None) as prompt:
                app._connect_failed(DesktopBackendError("github_unavailable", "network unavailable"))
                prompt.assert_not_called()
                app._connect_failed(DesktopBackendError("credential_missing", "missing"))
                prompt.assert_called_once()
        finally:
            app.destroy()

    def test_selecting_workspace_repository_connects_automatically(self):
        from unittest.mock import patch
        app = DesktopApp(self.StubBackend())
        app.withdraw()
        try:
            app.workspace_path.set("synthetic-workspace")
            app._workspace_loaded([("synthetic-workspace/project", "project")])
            root = app.repo_tree.get_children()[0]
            row = app.repo_tree.get_children(root)[0]
            app.repo_tree.selection_set(row)
            with patch.object(app, "connect") as connect:
                app._repository_selected()
            self.assertEqual("synthetic-workspace/project", app.repo_path.get())
            connect.assert_called_once_with()
        finally:
            app.destroy()

    def test_selecting_both_branches_auto_compares_then_inspects(self):
        backend = self.StubBackend()
        app = DesktopApp(backend)
        app.withdraw()
        try:
            startup_deadline = __import__("time").monotonic() + 3
            while app.busy and __import__("time").monotonic() < startup_deadline:
                app.update()
                __import__("time").sleep(.02)
            app.repo_info = {"repository": "owner/repo"}
            app.remote_fresh = True
            app.remote_branches = ["main", "feature"]
            app._filter_branch_options()
            app.base.set("origin/main")
            app.source.set("origin/feature")
            app._branch_selection_changed()

            deadline = __import__("time").monotonic() + 5
            while (app.busy or not backend.compare_calls or not backend.inspect_calls) \
                    and __import__("time").monotonic() < deadline:
                app.update()
                __import__("time").sleep(.02)
            self.assertEqual([("main", "feature")], backend.compare_calls)
            self.assertEqual([("main", "feature")], backend.inspect_calls)
            self.assertIsNotNone(app.inspection)
        finally:
            app.destroy()

    def test_changed_files_are_grouped_in_expanded_directories_with_totals(self):
        backend = self.StubBackend()
        app = DesktopApp(backend)
        app.withdraw()
        try:
            app.repo_info = {"repository": "owner/repo"}
            files = [
                {"filename": "src/main/java/Order.py", "additions": 4, "deletions": 2,
                 "patch_status": "available", "patch": "@@ first\n+order"},
                {"filename": "README.md", "additions": 1, "deletions": 1,
                 "patch_status": "available", "patch": "@@ readme\n+readme"},
                {"filename": "src/test/OrderTest.py", "additions": 2, "deletions": 0,
                 "patch_status": "available", "patch": "@@ test\n+test"},
                {"filename": "src/main/java/Util.py", "additions": 1, "deletions": 3,
                 "patch_status": "available", "patch": "@@ util\n+util"},
                {"filename": "src/main/resources/data.json", "additions": None, "deletions": 5,
                 "patch_status": "unavailable"},
            ]
            app._compared({**backend.comparison, "complete": False, "files": files})
            def child(parent, name):
                return next(iid for iid in app.files.get_children(parent)
                            if app.files.item(iid, "text") == name)
            roots = app.files.get_children()
            self.assertEqual(["src/", "README.md"], [app.files.item(iid, "text") for iid in roots])
            src = child("", "src/")
            main = child(src, "main/")
            java = child(main, "java/")
            order = child(java, "Order.py")
            self.assertTrue(app.files.item(src, "open"))
            self.assertTrue(app.files.item(main, "open"))
            self.assertTrue(app.files.item(java, "open"))
            self.assertEqual(("4", "?", "10"), tuple(map(str, app.files.item(src, "values"))))
            self.assertEqual(("3", "?", "10"), tuple(map(str, app.files.item(main, "values"))))
            self.assertEqual(("2", "5", "5"), tuple(map(str, app.files.item(java, "values"))))
            app.files.selection_set(order)
            app.show_file()
            self.assertIn("+order", app.patch.get("1.0", "end-1c"))
            app.files.selection_set(java)
            app.show_file()
            self.assertIn("Select a file", app.patch.get("1.0", "end-1c"))
            app.files.selection_set(child("", "README.md"))
            app.show_file()
            self.assertIn("+readme", app.patch.get("1.0", "end-1c"))
        finally:
            app.destroy()

    def test_same_filename_in_different_directories_opens_correct_patch(self):
        backend = self.StubBackend()
        app = DesktopApp(backend)
        app.withdraw()
        try:
            app.file_items = [
                {"filename": "alpha/config.yaml", "additions": 1, "deletions": 0,
                 "patch_status": "available", "patch": "+alpha"},
                {"filename": "beta/config.yaml", "additions": 0, "deletions": 1,
                 "patch_status": "available", "patch": "-beta"},
            ]
            app._render_file_tree()
            beta = next(iid for iid in app.files.get_children() if app.files.item(iid, "text") == "beta/")
            file_row = app.files.get_children(beta)[0]
            app.files.selection_set(file_row)
            app.show_file()
            self.assertEqual("-beta", app.patch.get("1.0", "end-1c"))
        finally:
            app.destroy()

    def test_source_commit_list_shows_author_time_and_loads_message_on_selection(self):
        backend = self.StubBackend()
        app = DesktopApp(backend)
        app.withdraw()
        try:
            app.repo_info = {"repository": "owner/repo"}
            app._compared({**backend.comparison, "complete": False, "source_commits": [
                {"sha": "a" * 40, "authored_at": "2026-01-02T03:04:05+00:00",
                 "author": "Synthetic Author", "subject": "Synthetic title"},
            ]})
            rows = app.commit_list.get_children()
            self.assertEqual(1, len(rows))
            self.assertEqual(("2026-01-02T03:04:05+00:00", "Synthetic Author", "Synthetic title"),
                             app.commit_list.item(rows[0], "values"))
            self.assertEqual([], backend.commit_detail_calls)
            app.commit_list.selection_set(rows[0])
            app._commit_selected()
            deadline = __import__("time").monotonic() + 5
            while app.busy and __import__("time").monotonic() < deadline:
                app.update()
                __import__("time").sleep(.02)
            self.assertEqual(["a" * 40], backend.commit_detail_calls)
            self.assertIn("Full message body", app.commit_view.get("1.0", "end-1c"))
        finally:
            app.destroy()

    def test_fetch_activity_displays_changed_branches(self):
        app = DesktopApp(self.StubBackend())
        app.withdraw()
        try:
            app._render_activity({"records": [{"time": "10:00:00", "stage": "fetch", "outcome": "ok",
                                                "detail": "Fetched 2 branches.\n  + origin/feature\n  ~ origin/main"}]})
            rows = app.activity_view.get_children()
            self.assertEqual(1, len(rows))
            values = app.activity_view.item(rows[0], "values")
            self.assertEqual("fetch", values[1])
            self.assertEqual("ok", values[2])
            self.assertIn("+ origin/feature", values[3])
            self.assertIn("~ origin/main", values[3])
        finally:
            app.destroy()

    def test_workflow_page_accepts_build_and_push_and_related_repository_name(self):
        app = DesktopApp(self.StubBackend())
        app.withdraw()
        try:
            app.repo_info = {"repository": "example-owner/example-model"}
            app.workflow_name.set("build-and-push")
            app._workflow_tags_loaded({"runs": [{
                "id": 123, "tag": "v1.0.0-test-d1", "status": "completed",
                "conclusion": "success", "jobs": [], "branches": {
                    "available": True, "exact": ["main"], "exact_count": 1,
                    "related": [], "related_count": 0,
                }}], "has_more": False}, reset=True)
            self.assertIn("build-and-push", app.workflow_result.cget("text") or "")
            self.assertEqual("v1.0.0-test-d1", app.workflow_list.item("0", "text"))
        finally:
            app.destroy()

    def test_workflow_page_accepts_build_and_push_or_build_and_deploy_name(self):
        app = DesktopApp(self.StubBackend())
        app.withdraw()
        try:
            app.repo_info = {"repository": "owner/repo"}
            app.workflow_name.set("build-and-push")
            app.load_workflow_tags(reset=True)
            deadline = __import__("time").monotonic() + 5
            while app.busy and __import__("time").monotonic() < deadline:
                app.update()
                __import__("time").sleep(.02)
            self.assertTrue(app.workflow_loaded)
            app.workflow_name.set("build-and-deploy.yaml")
            app.load_workflow_tags(reset=True)
            deadline = __import__("time").monotonic() + 5
            while app.busy and __import__("time").monotonic() < deadline:
                app.update()
                __import__("time").sleep(.02)
            self.assertTrue(app.workflow_loaded)
        finally:
            app.destroy()

    def test_workflow_page_displays_run_environments_and_safe_link(self):
        from unittest.mock import patch
        app = DesktopApp(self.StubBackend())
        app.withdraw()
        try:
            app.repo_info = {"repository": "owner/repo"}
            row = {"id": 123, "tag": "v2.5.1013-demo", "run_number": 27, "run_attempt": 1,
                   "status": "waiting", "conclusion": "", "created_at": "2026-01-02T03:04:05Z",
                   "actor": "synthetic-user", "jobs_error": "", "jobs": [
                       {"environment": "cluster/d1", "state": "success", "sync_confirmed": True},
                       {"environment": "cluster/d2", "state": "waiting"},
                       {"environment": "cluster/t1", "state": "failure"},
                   ], "branches": {"available": True, "exact": ["main"], "exact_count": 1,
                                   "related": ["release-example"], "related_count": 1},
                   "url": "https://evil.invalid/"}
            app.workflow_name.set("build-and-push")
            app._workflow_tags_loaded({"runs": [row], "has_more": True, "scan_limited": False,
                                       "warning": ""}, reset=True)
            deadline = __import__("time").monotonic() + 5
            while app.busy and __import__("time").monotonic() < deadline:
                app.update()
                __import__("time").sleep(.02)
            ids = app.workflow_list.get_children()
            self.assertEqual(1, len(ids))
            self.assertEqual("v2.5.1013-demo", app.workflow_list.item(ids[0], "text"))
            values = app.workflow_list.item(ids[0], "values")
            self.assertIn("✓1", values[1])
            self.assertIn("◷1", values[1])
            self.assertIn("✕1", values[1])
            self.assertIn("has_failures", app.workflow_list.item(ids[0], "tags"))
            self.assertIn("状态不会自动更新", app.workflow_result.cget("text"))
            detail = workflow_detail_text(app)
            self.assertIn("origin/main", detail)
            self.assertNotIn("origin/release-example", detail)
            self.assertIn("cluster/d1", detail)
            self.assertIn("cluster/d2", detail)
            self.assertIn("cluster/t1", detail)
            self.assertIn("Job 成功不保证", detail)
            app.workflow_show_related.set(True)
            app._workflow_selected()
            self.assertIn("origin/release-example", workflow_detail_text(app))
            with patch("desktop_gui.webbrowser.open") as open_url:
                app._open_workflow_run()
            open_url.assert_called_once_with("https://github.com/owner/repo/actions/runs/123")
            self.assertTrue(app.workflow_more_button.instate(["!disabled"]))
        finally:
            app.destroy()

    def test_workflow_detail_uses_scrollable_read_only_cards_for_distinct_sections(self):
        app = DesktopApp(self.StubBackend())
        app.withdraw()
        try:
            app.repo_info = {"repository": "owner/repo"}
            app._workflow_tags_loaded({"runs": [{
                "id": 123, "tag": "v1-synthetic", "run_number": 4, "run_attempt": 1,
                "status": "completed", "conclusion": "success", "actor": "synthetic-actor",
                "jobs": [{"environment": "synthetic-cluster/d1", "state": "success"}],
                "branches": {"available": True, "exact": ["main"], "exact_count": 1,
                             "related": [], "related_count": 0},
            }], "has_more": False}, reset=True)

            cards = [child for child in app._workflow_detail_content.winfo_children()
                     if child.winfo_class() == "TLabelframe"]
            titles = [card.cget("text") for card in cards]
            self.assertEqual([
                "运行摘要与触发者 / Run summary & trigger actor",
                "环境审批 / Environment approvals",
                "部署 Job / Deployment jobs",
                "分支关联 / Branch associations",
            ], titles)
            self.assertEqual("Treeview", app.workflow_list.winfo_class())
            self.assertEqual("Canvas", app.workflow_detail_canvas.winfo_class())
            self.assertEqual("vertical", str(app.workflow_detail_scrollbar.cget("orient")))
            self.assertIn("synthetic-actor", workflow_detail_text(app))
            self.assertIn("synthetic-cluster/d1", workflow_detail_text(app))
            self.assertEqual([], [widget for card in cards for widget in card.winfo_children()
                                 if widget.winfo_class() in ("TEntry", "Text", "Entry")])
        finally:
            app.destroy()

    def test_workflow_details_show_environment_approvers_as_run_history(self):
        backend = self.StubBackend()
        backend.workflow_run_approvals = lambda _id: {"records": [
            {"environment": "cluster/d1", "state": "approved", "user": "reviewer-d1"},
            {"environment": "cluster/t1", "state": "approved", "user": "reviewer-t1"},
            {"environment": "cluster/t3", "state": "rejected", "user": "reviewer-t3"},
        ], "truncated": False}
        app = DesktopApp(backend)
        app.withdraw()
        try:
            app.workspace_path.set("synthetic-workspace")
            app.repo_info = {"repository": "owner/repo"}
            row = {"id": 123, "tag": "v1", "run_attempt": 2, "actor": "run-actor",
                   "jobs": [{"environment": "cluster/t1", "state": "success"}],
                   "branches": {"available": False}}
            app._workflow_tags_loaded({"runs": [row], "has_more": False}, reset=True)
            deadline = __import__("time").monotonic() + 5
            while app.busy and __import__("time").monotonic() < deadline:
                app.update()
                __import__("time").sleep(.02)
            detail = workflow_detail_text(app)
            self.assertIn("Run actor: run-actor", detail)
            self.assertIn("cluster/d1 · 已批准 / approved: @reviewer-d1", detail)
            self.assertIn("cluster/t1 · 已批准 / approved: @reviewer-t1", detail)
            self.assertIn("cluster/t3 · 已拒绝 / rejected: @reviewer-t3", detail)
            self.assertIn("可能包含其他重跑尝试", detail)
            self.assertIn("审批人不等同于实际执行者", detail)
        finally:
            app.destroy()

    def test_workflow_cards_preserve_empty_and_truncated_states(self):
        app = DesktopApp(self.StubBackend())
        app.withdraw()
        try:
            app.repo_info = {"repository": "owner/repo"}
            app._workflow_tags_loaded({"runs": [], "has_more": False}, reset=True)
            self.assertIn("No matching tag runs", workflow_detail_text(app))

            row = {"id": 123, "tag": "v1", "status": "completed", "jobs": [],
                   "approval_state": "loaded",
                   "approvals": {"records": [{"environment": "synthetic-env", "state": "approved",
                                                 "user": "synthetic-approver"}], "truncated": True},
                   "branches": {"available": True, "exact": ["main"], "exact_count": 2,
                                "related": ["release-example"], "related_count": 3}}
            app._workflow_tags_loaded({"runs": [row], "has_more": False}, reset=True)
            app.workflow_show_related.set(True)
            app._workflow_selected()
            detail = workflow_detail_text(app)
            self.assertIn("审批记录已截断 / Review history truncated", detail)
            self.assertIn("Tip match list truncated (2 total)", detail)
            self.assertIn("Association list truncated (3 total)", detail)
        finally:
            app.destroy()

    def test_workflow_approval_selection_changes_do_not_mix_run_histories(self):
        import threading
        backend = self.StubBackend()
        released = threading.Event()
        calls = []
        def read_reviews(run_id):
            calls.append(run_id)
            if run_id == 1:
                released.wait(5)
            return {"records": [{"environment": "cluster/t1", "state": "approved",
                                  "user": "reviewer-one" if run_id == 1 else "reviewer-two"}],
                    "truncated": False}
        backend.workflow_run_approvals = read_reviews
        app = DesktopApp(backend)
        app.withdraw()
        try:
            app.workspace_path.set("synthetic-workspace")
            app.repo_info = {"repository": "owner/repo"}
            rows = [{"id": 1, "tag": "v1", "jobs": [], "branches": {"available": False}},
                    {"id": 2, "tag": "v2", "jobs": [], "branches": {"available": False}}]
            app._workflow_tags_loaded({"runs": rows, "has_more": False}, reset=True)
            app.workflow_list.selection_set("1")
            app._workflow_selected()
            released.set()
            deadline = __import__("time").monotonic() + 8
            while (app.busy or app._pending_workflow_approval_row is not None) and __import__("time").monotonic() < deadline:
                app.update()
                __import__("time").sleep(.02)
            self.assertEqual([1, 2], calls)
            detail = workflow_detail_text(app)
            self.assertIn("reviewer-two", detail)
            self.assertNotIn("reviewer-one", detail)
        finally:
            released.set()
            app.destroy()

    def test_workflow_approval_result_is_discarded_after_repository_switch(self):
        import threading
        backend = self.StubBackend()
        released = threading.Event()
        def read_reviews(run_id):
            if run_id == 1:
                released.wait(5)
            return {"records": [{"environment": "cluster/t1", "state": "approved",
                                  "user": "old-reviewer" if run_id == 1 else "new-reviewer"}],
                    "truncated": False}
        backend.workflow_run_approvals = read_reviews
        app = DesktopApp(backend)
        app.withdraw()
        try:
            app.workspace_path.set("synthetic-workspace")
            app.repo_info = {"repository": "owner/old-repo"}
            app._workflow_tags_loaded({"runs": [{"id": 1, "tag": "v1", "jobs": [],
                                                  "branches": {"available": False}}]}, reset=True)
            app._reset_workflow_view()
            app.repo_info = {"repository": "owner/new-repo"}
            app._workflow_tags_loaded({"runs": [{"id": 2, "tag": "v2", "jobs": [],
                                                  "branches": {"available": False}}]}, reset=True)
            released.set()
            deadline = __import__("time").monotonic() + 8
            while (app.busy or app._pending_workflow_approval_row is not None) and __import__("time").monotonic() < deadline:
                app.update()
                __import__("time").sleep(.02)
            detail = workflow_detail_text(app)
            self.assertIn("new-reviewer", detail)
            self.assertNotIn("old-reviewer", detail)
        finally:
            released.set()
            app.destroy()

    def test_workflow_approval_failure_is_not_reported_as_no_reviews(self):
        from desktop_backend import DesktopBackendError
        backend = self.StubBackend()
        def fail(_id):
            raise DesktopBackendError("github_access_denied", "Review history unavailable")
        backend.workflow_run_approvals = fail
        app = DesktopApp(backend)
        app.withdraw()
        try:
            app.workspace_path.set("synthetic-workspace")
            app.repo_info = {"repository": "owner/repo"}
            row = {"id": 123, "tag": "v1", "actor": "run-actor", "jobs": [], "branches": {"available": False}}
            app._workflow_tags_loaded({"runs": [row], "has_more": False}, reset=True)
            deadline = __import__("time").monotonic() + 5
            while app.busy and __import__("time").monotonic() < deadline:
                app.update()
                __import__("time").sleep(.02)
            detail = workflow_detail_text(app)
            self.assertIn("审批记录不可用", detail)
            self.assertNotIn("未找到审批记录", detail)
        finally:
            app.destroy()

    def test_workflow_shows_associated_branch_names_when_no_tip_matches(self):
        app = DesktopApp(self.StubBackend())
        app.withdraw()
        try:
            app.repo_info = {"repository": "owner/repo"}
            row = {"id": 123, "tag": "v1", "status": "completed", "jobs": [],
                   "branches": {"available": True, "exact": [], "exact_count": 0,
                                "related": ["release-example", "feature/payment"], "related_count": 2}}
            app._workflow_tags_loaded({"runs": [row], "has_more": False}, reset=True)
            detail = workflow_detail_text(app)
            self.assertIn("关联 2", detail)
            self.assertIn("origin/release-example", detail)
            self.assertIn("origin/feature/payment", detail)
            self.assertIn("origin/release-example", detail)
            self.assertIn("origin/feature/payment", detail)
        finally:
            app.destroy()

    def test_failed_environments_precede_cancelled_ones_in_summary(self):
        app = DesktopApp(self.StubBackend())
        app.withdraw()
        try:
            app.repo_info = {"repository": "owner/repo"}
            jobs = [{"environment": f"example-cluster/d{i}", "state": "cancelled"} for i in range(7)]
            jobs.append({"environment": "example-cluster/t1", "state": "failure"})
            app._workflow_tags_loaded({"runs": [{"id": 1, "tag": "v1", "status": "waiting",
                "jobs": jobs, "branches": {"available": False}}], "has_more": False}, reset=True)
            environment_summary = app.workflow_list.item("0", "values")[1]
            self.assertIn("✕8", environment_summary)
            detail = workflow_detail_text(app)
            self.assertIn("example-cluster/t1 (failure)", detail)
            self.assertIn("example-cluster/d6 (cancelled)", detail)
        finally:
            app.destroy()

    def test_workflow_refresh_displays_failed_t1_even_when_run_waits(self):
        app = DesktopApp(self.StubBackend())
        app.withdraw()
        try:
            app.repo_info = {"repository": "owner/repo"}
            row = {"id": 123, "tag": "v2.5.1014-demo", "run_number": 29,
                   "run_attempt": 1, "status": "waiting", "conclusion": "",
                   "jobs": [{"environment": "example-cluster/t1", "state": "waiting"}],
                   "branches": {"available": False}}
            app._workflow_tags_loaded({"runs": [row], "has_more": False}, reset=True)
            self.assertEqual("◷1", app.workflow_list.item("0", "values")[1])
            failed = {**row, "jobs": [{"environment": "example-cluster/t1", "state": "failure"}]}
            app._workflow_tags_loaded({"runs": [failed], "has_more": False}, reset=True)
            values = app.workflow_list.item("0", "values")
            self.assertEqual("waiting", values[0])
            self.assertEqual("✕1", values[1])
            self.assertIn("example-cluster/t1 (failure)", workflow_detail_text(app))
            self.assertIn("has_failures", app.workflow_list.item("0", "tags"))
            self.assertIn(app.workflow_refreshed_at, app.workflow_result.cget("text"))
        finally:
            app.destroy()

    def test_workflow_default_follows_repository_switch_and_is_visible(self):
        from unittest.mock import patch
        backend = self.StubBackend()
        app = DesktopApp(backend)
        app.withdraw()
        try:
            cases = (("owner/tsp-service", "build-and-deploy.yaml"),
                     ("owner/example-common-model", "build-and-push.yaml"),
                     ("owner/example-common-lib", "build-and-push.yaml"),
                     ("owner/tsp-service", "build-and-deploy.yaml"))
            for repository, expected in cases:
                with self.subTest(repository=repository):
                    app._clear_repository_state(keep_path=True)
                    self.assertEqual("", app.workflow_name.get())
                    info = {"repository": repository, "login": "synthetic-user", "private": True}
                    with patch.object(app, "_queue_workflow_load"):
                        app._connected((info, [], {}, None, "", None, {}))
                    self.assertEqual(expected, app.workflow_name.get())
                    self.assertTrue(app.workflow_name_entry.grid_info())
                    with patch.object(app, "_run_async", side_effect=lambda _label, work, *_args, **_kwargs: work()):
                        app.load_workflow_tags(reset=True)
                    self.assertEqual((True, expected), backend.workflow_calls[-1])
        finally:
            app.destroy()

    def test_workflow_page_only_loads_on_open_and_supports_manual_refresh(self):
        backend = self.StubBackend()
        app = DesktopApp(backend)
        app.withdraw()
        try:
            app.workspace_path.set("synthetic-workspace")
            app.repo_info = {"repository": "owner/repo"}
            app.workflow_name.set("build-and-push")
            self.assertEqual([], backend.workflow_calls)
            app.notebook.select(app.workflow_tab)
            app._notebook_tab_changed()
            deadline = __import__("time").monotonic() + 5
            while app.busy and __import__("time").monotonic() < deadline:
                app.update()
                __import__("time").sleep(.02)
            self.assertEqual([(True, "build-and-push")], backend.workflow_calls)
            app._notebook_tab_changed()
            self.assertEqual([(True, "build-and-push")], backend.workflow_calls)
            app.load_workflow_tags(reset=True)
            deadline = __import__("time").monotonic() + 5
            while app.busy and __import__("time").monotonic() < deadline:
                app.update()
                __import__("time").sleep(.02)
            self.assertEqual([(True, "build-and-push"), (True, "build-and-push")], backend.workflow_calls)
        finally:
            app.destroy()

    def test_workflow_page_marks_unavailable_jobs_and_branches(self):
        app = DesktopApp(self.StubBackend())
        app.withdraw()
        try:
            app.repo_info = {"repository": "owner/repo"}
            app._workflow_tags_loaded({"runs": [{"id": 1, "tag": "v1", "status": "completed",
                "jobs": [], "jobs_error": "unavailable", "branches": {"available": False}}],
                "has_more": False}, reset=True)
            values = app.workflow_list.item("0", "values")
            self.assertIn("读取失败", values[1])
            self.assertIn("unavailable", workflow_detail_text(app))
            self.assertIn("部署 Job 未能读取", workflow_detail_text(app))
        finally:
            app.destroy()

    def test_tag_tab_defaults_to_tagged_branches_and_search_includes_untagged(self):
        app = DesktopApp(self.StubBackend())
        app.withdraw()
        try:
            app._branch_tags_loaded({
                "branch_count": 3, "tagged_branch_count": 2,
                "tags": [{"name": "v2.0", "sha": "c" * 40},
                         {"name": "prod-2026", "sha": "e" * 40}],
                "branches": [
                    {"name": "main", "sha": "a" * 40, "tag_indexes": [0]},
                    {"name": "feature/no-tags", "sha": "b" * 40, "tag_indexes": []},
                    {"name": "release", "sha": "e" * 40, "tag_indexes": [1]},
                ],
            })
            app.tag_branch_search.set("")
            rows = list(app.tag_rows.values())
            self.assertEqual(2, len(rows))
            self.assertIn("main", [row["branch"]["name"] for row in rows])
            self.assertNotIn("feature/no-tags", [row["branch"]["name"] for row in rows])

            app.tag_branch_search.set("NO-TAGS")
            rows = list(app.tag_rows.values())
            self.assertEqual(1, len(rows))
            self.assertEqual("feature/no-tags", rows[0]["branch"]["name"])
            self.assertIn("no tags", rows[0]["tags"].lower())

            app.tag_branch_search.set("")
            app.tag_search.set("PROD")
            rows = list(app.tag_rows.values())
            self.assertEqual(1, len(rows))
            self.assertEqual("release", rows[0]["branch"]["name"])
            self.assertEqual("prod-2026", rows[0]["tags"])
        finally:
            app.destroy()

    def test_missing_tag_filter_defaults_to_env_d_and_respects_configured_value(self):
        app = DesktopApp(self.StubBackend())
        app.withdraw()
        try:
            app._apply_tag_rules({})
            self.assertEqual("env-d*", app.tag_branch_search.get())
            self.assertTrue(app._tag_branch_default_active)
            app._branch_tags_loaded({"tags": [{"name": "v1", "sha": "a" * 40}], "branches": [
                {"name": "env-d1", "sha": "a" * 40, "tag_indexes": [0]},
                {"name": "main", "sha": "a" * 40, "tag_indexes": [0]},
                {"name": "env_d1_2b4", "sha": "a" * 40, "tag_indexes": [0]},
            ]})
            self.assertEqual(["env-d1"], [row["branch"]["name"] for row in app.tag_rows.values()])
            app.tag_branch_search.set("env_d*")
            self.assertEqual(["env_d1_2b4"], [row["branch"]["name"] for row in app.tag_rows.values()])
            app._apply_tag_rules({"branch_filter": ""})
            self.assertEqual("", app.tag_branch_search.get())
            app._apply_tag_rules({"branch_filter": "custom-*"})
            self.assertEqual("custom-*", app.tag_branch_search.get())
        finally:
            app.destroy()

    def test_model_lib_default_filter_includes_target_branch_without_tags(self):
        app = DesktopApp(self.StubBackend())
        app.withdraw()
        try:
            for repository in ("owner/example-common-model", "owner/example-common-lib"):
                with self.subTest(repository=repository):
                    app.repo_info = {"repository": repository}
                    app._apply_tag_rules({"branch_filter": "env-d*"}, repository)
                    self.assertEqual("env_d1_2b4", app.tag_branch_search.get())
                    app._branch_tags_loaded({"tags": [], "branches": [
                        {"name": "env_d1_2b4", "sha": "a" * 40, "tag_indexes": []},
                        {"name": "main", "sha": "b" * 40, "tag_indexes": []},
                    ]})
                    self.assertEqual(["env_d1_2b4"], [row["branch"]["name"] for row in app.tag_rows.values()])
                    self.assertIn("no tags", next(iter(app.tag_rows.values()))["tags"].lower())
        finally:
            app.destroy()

    def test_default_branch_filter_latest_five_and_old_tag_search(self):
        app = DesktopApp(self.StubBackend())
        app.withdraw()
        try:
            app._apply_tag_rules(SYNTHETIC_TAG_RULES)
            self.assertEqual("release-*", app.tag_branch_search.get())
            tags = [{"name": f"v2.5.{i}-demo", "sha": "a" * 40} for i in range(7, 0, -1)]
            app._branch_tags_loaded({"branch_count": 3, "tagged_branch_count": 2,
                "tags": tags,
                "branches": [
                    {"name": "release-example", "sha": "a" * 40, "tag_indexes": list(range(7))},
                    {"name": "release-other", "sha": "b" * 40, "tag_indexes": []},
                    {"name": "release", "sha": "c" * 40, "tag_indexes": list(range(7))},
                ]})
            rows = list(app.tag_rows.values())
            self.assertEqual(["release-example"], [row["branch"]["name"] for row in rows])
            self.assertEqual(", ".join(tag["name"] for tag in tags[:5]), rows[0]["tags"])
            self.assertNotIn(tags[-1]["name"], rows[0]["tags"])
            app.tag_search.set("V2.5.1-DEMO")
            rows = list(app.tag_rows.values())
            self.assertEqual(["release-example"], [row["branch"]["name"] for row in rows])
            self.assertEqual("v2.5.1-demo", rows[0]["tags"])
            app.tag_search.set("")
            app.tag_branch_search.set("RELEASE-*")
            self.assertEqual(["release-example", "release-other"],
                             [row["branch"]["name"] for row in app.tag_rows.values()])
            app.tag_branch_search.set("")
            app.tag_search.set("v2.5.1-demo")
            self.assertEqual(["release-example"], [row["branch"]["name"] for row in app.tag_rows.values()])
            app.tag_show_related.set(True)
            app._render_branch_tags()
            self.assertEqual(["release-example", "release"],
                             [row["branch"]["name"] for row in app.tag_rows.values()])
        finally:
            app.destroy()

    def test_tag_search_shows_tip_first_and_hides_other_reachable_branches(self):
        app = DesktopApp(self.StubBackend())
        app.withdraw()
        try:
            app._apply_tag_rules(SYNTHETIC_TAG_RULES)
            self.assertEqual("release-*", app.tag_branch_search.get())
            app._branch_tags_loaded({"branch_count": 3, "tagged_branch_count": 3,
                "tags": [{"name": "v2.5.1012-demo", "sha": "a" * 40}],
                "branches": [
                    {"name": "release-other", "sha": "b" * 40, "tag_indexes": [0]},
                    {"name": "main", "sha": "a" * 40, "tag_indexes": [0]},
                    {"name": "other", "sha": "c" * 40, "tag_indexes": [0]},
                ]})
            self.assertEqual(["release-other"], [row["branch"]["name"] for row in app.tag_rows.values()])
            app.tag_search.set("v2.5.1012-demo")
            rows = list(app.tag_rows.values())
            self.assertEqual(["main"], [row["branch"]["name"] for row in rows])
            self.assertIn("分支头匹配", rows[0]["relation"])
            self.assertIn("其他关联分支 2", app.tag_result.cget("text"))
            app.tag_show_related.set(True)
            app._render_branch_tags()
            rows = list(app.tag_rows.values())
            self.assertEqual(["main", "release-other", "other"], [row["branch"]["name"] for row in rows])
            self.assertIn("关联分支", rows[1]["relation"])
            app.tag_branch_search.set("release-*")
            self.assertEqual(["release-other"], [row["branch"]["name"] for row in app.tag_rows.values()])
            app.tag_search.set("")
            self.assertFalse(app.tag_show_related.get())
        finally:
            app.destroy()

    def test_tag_search_keeps_older_tip_matching_tag_visible(self):
        app = DesktopApp(self.StubBackend())
        app.withdraw()
        try:
            tags = [{"name": f"release-{i}", "sha": "b" * 40} for i in range(6)]
            tags.append({"name": "release-tip", "sha": "a" * 40})
            app._branch_tags_loaded({"branch_count": 1, "tagged_branch_count": 1,
                "tags": tags,
                "branches": [{"name": "main", "sha": "a" * 40,
                              "tag_indexes": list(range(len(tags)))}]})
            app.tag_search.set("release")
            row = app.tag_rows["0"]
            self.assertIn("分支头匹配", row["relation"])
            self.assertIn("release-tip", row["tags"])
            self.assertEqual(5, len(row["tags"].split(", ")))
        finally:
            app.destroy()

    def test_tag_search_without_tip_match_offers_reachable_branches(self):
        app = DesktopApp(self.StubBackend())
        app.withdraw()
        try:
            app._branch_tags_loaded({"branch_count": 1, "tagged_branch_count": 1,
                "tags": [{"name": "v1-old", "sha": "a" * 40}],
                "branches": [{"name": "release-example", "sha": "b" * 40, "tag_indexes": [0]}]})
            app.tag_search.set("v1-old")
            self.assertEqual(0, len(app.tag_rows))
            self.assertIn("分支头匹配 0 个", app.tag_result.cget("text"))
            self.assertIn("其他关联分支 1 个", app.tag_result.cget("text"))
            app.tag_show_related.set(True)
            app._render_branch_tags()
            self.assertEqual(["release-example"], [row["branch"]["name"] for row in app.tag_rows.values()])
        finally:
            app.destroy()

    @staticmethod
    def _tag_dialog_controls(app):
        from tkinter import ttk
        dialog = next(child for child in app.winfo_children() if isinstance(child, tkinter.Toplevel))
        def descendants(widget):
            for child in widget.winfo_children():
                yield child
                yield from descendants(child)
        widgets = list(descendants(dialog))
        entry = next(widget for widget in widgets if isinstance(widget, ttk.Entry))
        button = next(widget for widget in widgets if isinstance(widget, ttk.Button)
                      and "确认创建远端 Tag" in widget.cget("text"))
        return dialog, entry, button

    def test_configured_branch_tag_dialog_prefills_live_suggestion_without_creating(self):
        from unittest.mock import Mock
        backend = self.StubBackend()
        backend.create_remote_tag = Mock()
        app = DesktopApp(backend)
        app.withdraw()
        try:
            app.repo_info = {"repository": "owner/repo"}
            app.remote_fresh = app.tags_fresh = True
            app.remote_branch_shas = {"release-example": "a" * 40}
            app._apply_tag_rules(SYNTHETIC_TAG_RULES)
            app.confirm_create_tag({"name": "release-example", "sha": "a" * 40})
            dialog, entry, button = self._tag_dialog_controls(app)
            deadline = __import__("time").monotonic() + 5
            while app.busy and __import__("time").monotonic() < deadline:
                app.update()
                __import__("time").sleep(.02)
            self.assertEqual("v2.5.1014-demo", entry.get())
            self.assertEqual(["release-example"], backend.tag_suggestion_calls)
            self.assertTrue(button.instate(["!disabled"]))
            backend.create_remote_tag.assert_not_called()
            dialog.destroy()
        finally:
            app.destroy()

    def test_pom_tag_suggestion_is_loaded_without_a_configured_rule(self):
        from unittest.mock import Mock
        backend = self.StubBackend()
        backend.suggest_tag_name = Mock(return_value={"suggestion": "1.2.3-2b4", "source": "pom"})
        backend.create_remote_tag = Mock()
        app = DesktopApp(backend)
        app.withdraw()
        try:
            app.repo_info = {"repository": "owner/example-common-model"}
            app.remote_fresh = app.tags_fresh = True
            app.remote_branch_shas = {"env_d1_2b4": "a" * 40}
            app.confirm_create_tag({"name": "env_d1_2b4", "sha": "a" * 40})
            dialog, entry, button = self._tag_dialog_controls(app)
            deadline = __import__("time").monotonic() + 5
            while app.busy and __import__("time").monotonic() < deadline:
                app.update()
                __import__("time").sleep(.02)
            self.assertEqual("1.2.3-2b4", entry.get())
            self.assertTrue(button.instate(["!disabled"]))
            backend.suggest_tag_name.assert_called_once_with("env_d1_2b4")
            backend.create_remote_tag.assert_not_called()
            dialog.destroy()
        finally:
            app.destroy()

    def test_suggestion_does_not_replace_name_typed_while_loading(self):
        import threading
        backend = self.StubBackend()
        released = threading.Event()
        def slow_suggestion(branch):
            released.wait(5)
            return {"suggestion": "v2.5.1014-demo", "matched_count": 7}
        backend.suggest_tag_name = slow_suggestion
        app = DesktopApp(backend)
        app.withdraw()
        try:
            app.repo_info = {"repository": "owner/repo"}
            app.remote_fresh = app.tags_fresh = True
            app.remote_branch_shas = {"release-example": "a" * 40}
            app._apply_tag_rules(SYNTHETIC_TAG_RULES)
            app.confirm_create_tag({"name": "release-example", "sha": "a" * 40})
            dialog, entry, button = self._tag_dialog_controls(app)
            entry.insert(0, "v2.5.20-demo")
            self.assertTrue(button.instate(["disabled"]))
            released.set()
            deadline = __import__("time").monotonic() + 5
            while app.busy and __import__("time").monotonic() < deadline:
                app.update()
                __import__("time").sleep(.02)
            self.assertEqual("v2.5.20-demo", entry.get())
            self.assertTrue(button.instate(["!disabled"]))
            dialog.destroy()
        finally:
            released.set()
            app.destroy()

    def test_closing_dialog_during_suggestion_does_not_create_tag(self):
        import threading
        from unittest.mock import Mock
        backend = self.StubBackend()
        released = threading.Event()
        def slow_suggestion(_branch):
            released.wait(5)
            return {"suggestion": "v2.5.1014-demo", "matched_count": 7}
        backend.suggest_tag_name = slow_suggestion
        backend.create_remote_tag = Mock()
        app = DesktopApp(backend)
        app.withdraw()
        try:
            app.repo_info = {"repository": "owner/repo"}
            app.remote_fresh = app.tags_fresh = True
            app.remote_branch_shas = {"release-example": "a" * 40}
            app._apply_tag_rules(SYNTHETIC_TAG_RULES)
            app.confirm_create_tag({"name": "release-example", "sha": "a" * 40})
            dialog, _entry, _button = self._tag_dialog_controls(app)
            dialog.destroy()
            released.set()
            deadline = __import__("time").monotonic() + 5
            while app.busy and __import__("time").monotonic() < deadline:
                app.update()
                __import__("time").sleep(.02)
            self.assertFalse(app.busy)
            backend.create_remote_tag.assert_not_called()
        finally:
            released.set()
            app.destroy()

    def test_failed_suggestion_allows_manual_name(self):
        from desktop_backend import DesktopBackendError
        backend = self.StubBackend()
        def fail(_branch):
            raise DesktopBackendError("tag_suggestion_unavailable", "Could not check origin tags.")
        backend.suggest_tag_name = fail
        app = DesktopApp(backend)
        app.withdraw()
        try:
            app.workspace_path.set("synthetic-workspace")
            app.repo_info = {"repository": "owner/repo"}
            app.remote_fresh = app.tags_fresh = True
            app.remote_branch_shas = {"release-example": "a" * 40}
            app._apply_tag_rules(SYNTHETIC_TAG_RULES)
            app.confirm_create_tag({"name": "release-example", "sha": "a" * 40})
            dialog, entry, button = self._tag_dialog_controls(app)
            deadline = __import__("time").monotonic() + 5
            while app.busy and __import__("time").monotonic() < deadline:
                app.update()
                __import__("time").sleep(.02)
            self.assertIn("Could not check origin tags", app.status.get())
            entry.insert(0, "v2.5.20-demo")
            self.assertTrue(button.instate(["!disabled"]))
            dialog.destroy()
        finally:
            app.destroy()

    def test_unconfigured_branch_does_not_request_suggestion(self):
        backend = self.StubBackend()
        app = DesktopApp(backend)
        app.withdraw()
        try:
            app.repo_info = {"repository": "owner/repo"}
            app.remote_fresh = app.tags_fresh = True
            app.remote_branch_shas = {"release-example": "a" * 40}
            self.assertEqual("", app.tag_branch_search.get())
            app.confirm_create_tag({"name": "release-example", "sha": "a" * 40})
            dialog, entry, _button = self._tag_dialog_controls(app)
            self.assertEqual("", entry.get())
            self.assertEqual([], backend.tag_suggestion_calls)
            dialog.destroy()
        finally:
            app.destroy()

    def test_other_branch_tag_dialog_does_not_request_suggestion(self):
        backend = self.StubBackend()
        app = DesktopApp(backend)
        app.withdraw()
        try:
            app.repo_info = {"repository": "owner/repo"}
            app.remote_fresh = app.tags_fresh = True
            app.remote_branch_shas = {"main": "a" * 40}
            app.confirm_create_tag({"name": "main", "sha": "a" * 40})
            dialog, entry, _button = self._tag_dialog_controls(app)
            self.assertEqual("", entry.get())
            self.assertEqual([], backend.tag_suggestion_calls)
            dialog.destroy()
        finally:
            app.destroy()

    def test_tag_text_wraps_and_create_action_still_targets_branch(self):
        from types import SimpleNamespace
        from unittest.mock import patch
        app = DesktopApp(self.StubBackend())
        app.withdraw()
        try:
            app.repo_info = {"repository": "owner/repo"}
            app.remote_fresh = True
            app.tag_branch_search.set("")
            tags = [{"name": f"release-version-{i:02}"} for i in range(20)]
            app._branch_tags_loaded({"branch_count": 1, "tagged_branch_count": 1,
                                     "tags": tags,
                                     "branches": [{"name": "main", "sha": "a" * 40,
                                                   "tag_indexes": list(range(len(tags)))}]})
            row = app.tag_rows["0"]
            bounds = app.tag_list.bbox(row["tag_item"])
            self.assertGreater(bounds[3] - bounds[1], 40)
            self.assertGreater(row["bottom"] - row["top"], 40)
            with patch.object(app.tag_list, "winfo_width", return_value=650):
                app._render_branch_tags()
                narrow_height = app.tag_rows["0"]["bottom"] - app.tag_rows["0"]["top"]
            with patch.object(app.tag_list, "winfo_width", return_value=1100):
                app._render_branch_tags()
                wide_height = app.tag_rows["0"]["bottom"] - app.tag_rows["0"]["top"]
            self.assertGreater(narrow_height, wide_height)
            row = app.tag_rows["0"]
            with patch.object(app, "confirm_create_tag") as confirm:
                app._tag_list_click(SimpleNamespace(x=row["action_x"] + 2, y=row["top"] + 10))
            self.assertEqual("main", confirm.call_args.args[0]["name"])
        finally:
            app.destroy()

    def test_remote_tags_are_loaded_only_when_the_tag_tab_is_opened(self):
        backend = self.StubBackend()
        app = DesktopApp(backend)
        app.withdraw()
        try:
            app.repo_info = {"repository": "owner/repo"}
            app.remote_fresh = True
            self.assertEqual(0, backend.tag_load_calls)

            app.notebook.select(app.tags_tab)
            app._notebook_tab_changed()
            deadline = __import__("time").monotonic() + 5
            while app.busy and __import__("time").monotonic() < deadline:
                app.update()
                __import__("time").sleep(.02)
            app.update()

            self.assertEqual(1, backend.tag_load_calls)
            self.assertTrue(app.tags_fresh)
        finally:
            app.destroy()


if __name__ == "__main__":
    unittest.main()
