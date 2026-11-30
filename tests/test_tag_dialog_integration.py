"""Synthetic end-to-end coverage of Tag filtering and the real Tk dialog."""

import subprocess
import tempfile
import time
import unittest
from pathlib import Path
from unittest.mock import Mock

try:
    import tkinter as tk
    from tkinter import ttk
except ImportError:
    tk = None

if tk is not None:
    from desktop_backend import DesktopBackend
    from desktop_gui import DesktopApp


@unittest.skipUnless(tk is not None, "tkinter is unavailable")
class TagDialogIntegrationTests(unittest.TestCase):
    def test_real_dialog_uses_pom_or_existing_rule_without_creating_tag(self):
        with tempfile.TemporaryDirectory(prefix="synthetic-tag-repo-") as temp:
            def git(*args):
                return subprocess.run(["git", "-C", temp, *args], capture_output=True,
                                      text=True, check=True).stdout.strip()

            git("init", "-q")
            pom = Path(temp) / "pom.xml"
            pom.write_text('<project xmlns="http://maven.apache.org/POM/4.0.0"><version>1.2.3-2b4</version></project>', encoding="utf-8")
            git("add", "pom.xml")
            git("-c", "user.name=Test", "-c", "user.email=test@example.com", "-c", "commit.gpgsign=false", "commit", "-qm", "synthetic")
            sha = git("rev-parse", "HEAD")
            pom.write_text("<project><version>9.9.9-local</version></project>", encoding="utf-8")

            for repository, branch, expected in (
                ("example-owner/example-common-model", "env_d1_2b4", "1.2.3-2b4"),
                ("example-owner/example-common-lib", "env_d1_2b4", "1.2.3-2b4"),
                ("example-owner/example-order-service", "env-d1", "v1.10-example"),
            ):
                with self.subTest(repository=repository):
                    backend = DesktopBackend()
                    backend.repository_path, backend.repository = temp, repository
                    backend.fetched = backend.tags_fresh = True
                    backend._remote_tag_names = frozenset({"v1.9-example"})
                    backend.branches = [{"name": branch, "sha": sha}]
                    rules = {"suggestions": [{"branch": branch, "prefix": "v1.", "suffix": "-example"}]}
                    backend.load_settings = Mock(return_value={"tag_rules": rules})
                    backend._fetch_output = Mock(return_value=sha + "\trefs/tags/v1.9-example")
                    backend.create_remote_tag = Mock()
                    app = DesktopApp(backend)
                    try:
                        # Keep this test isolated from local preferences and environment dialogs.
                        for attr in ("_restore_after_id", "_environment_check_after_id"):
                            identifier = getattr(app, attr)
                            if identifier:
                                app.after_cancel(identifier)
                                setattr(app, attr, None)
                        app.repo_info = {"repository": repository}
                        app.remote_fresh = app.tags_fresh = True
                        app.remote_branch_shas = {branch: sha}
                        app._apply_tag_rules(rules, repository)
                        self.assertEqual("env_d1_2b4" if branch.startswith("env_") else "env-d*",
                                         app.tag_branch_search.get())
                        indexes = [] if branch.startswith("env_") else [0]
                        app._branch_tags_loaded({"tags": [{"name": "v1.9-example", "sha": sha}],
                                                 "branches": [{"name": branch, "sha": sha, "tag_indexes": indexes}]})
                        app.notebook.select(app.tags_tab)
                        app.update()
                        row = next(iter(app.tag_rows.values()))
                        app.tag_list.event_generate("<Button-1>", x=int(row["action_x"]) + 5,
                                                    y=int(row["top"]) + 10)
                        app.update()
                        dialogs = [child for child in app.winfo_children() if isinstance(child, tk.Toplevel)]
                        self.assertEqual(1, len(dialogs))
                        dialog = dialogs[0]
                        def descendants(widget):
                            for child in widget.winfo_children():
                                yield child
                                yield from descendants(child)
                        widgets = list(descendants(dialog))
                        entry = next(widget for widget in widgets if isinstance(widget, ttk.Entry))
                        button = next(widget for widget in widgets if isinstance(widget, ttk.Button)
                                      and "确认创建远端 Tag" in widget.cget("text"))
                        # POM lookup can run two bounded Git subprocesses on slow Windows filesystems.
                        deadline = time.monotonic() + 30
                        while app.busy and time.monotonic() < deadline:
                            app.update()
                            time.sleep(.02)
                        app.update()
                        self.assertFalse(app.busy, "suggestion did not complete")
                        self.assertTrue(dialog.winfo_viewable(), "dialog was not displayed")
                        self.assertTrue(entry.winfo_viewable(), "tag entry was not displayed")
                        self.assertTrue(button.winfo_viewable(), "create button was not displayed")
                        self.assertGreater(dialog.winfo_width(), 400)
                        self.assertEqual(expected, entry.get())
                        self.assertTrue(button.instate(["!disabled"]))
                        backend.create_remote_tag.assert_not_called()
                        backend._fetch_output.assert_not_called()
                        dialog.destroy()
                    finally:
                        app.destroy()


if __name__ == "__main__":
    unittest.main()
