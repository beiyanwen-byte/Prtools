"""Offline tests for project-relative runtime path resolution."""

import os
import tempfile
import unittest
from pathlib import Path

import runtime_paths


class RuntimePathsTest(unittest.TestCase):
    def test_platform_labels_cover_windows_wsl_macos_and_linux(self):
        self.assertEqual("windows", runtime_paths.detect_platform(
            os_name="nt", sys_platform="linux", environ={}, proc_version=""))
        self.assertEqual("wsl", runtime_paths.detect_platform(
            os_name="posix", sys_platform="linux",
            environ={"WSL_DISTRO_NAME": "Ubuntu"}, proc_version=""))
        self.assertEqual("wsl", runtime_paths.detect_platform(
            os_name="posix", sys_platform="linux", environ={},
            proc_version="Linux version 5.15 microsoft-standard-WSL2"))
        self.assertEqual("macos", runtime_paths.detect_platform(
            os_name="posix", sys_platform="darwin", environ={}, proc_version=""))
        self.assertEqual("linux", runtime_paths.detect_platform(
            os_name="posix", sys_platform="linux", environ={}, proc_version="Linux version 6.1"))

    def test_project_root_comes_from_module_location(self):
        self.assertEqual(Path(runtime_paths.__file__).resolve().parent.parent,
                         runtime_paths.project_root())
        self.assertEqual(Path(__file__).resolve().parent,
                         runtime_paths.project_root(Path(__file__)))

    def test_layout_is_exactly_project_relative_per_platform(self):
        with tempfile.TemporaryDirectory() as temp:
            root = runtime_paths.runtime_root(project_root_path=temp)
            self.assertEqual(Path(temp).absolute() / ".github-pr-tool-runtime", root)
            for platform in ("windows", "wsl", "macos", "linux"):
                with self.subTest(platform=platform):
                    auth = runtime_paths.auth_directory(platform, runtime_root_path=root)
                    logs = runtime_paths.logs_directory(platform, runtime_root_path=root)
                    self.assertEqual(root / platform / "auth", auth)
                    self.assertEqual(root / platform / "logs", logs)
                    self.assertEqual(auth / "credential.json",
                                     runtime_paths.credential_path(platform, runtime_root_path=root))
                    self.assertEqual(auth / "credential.json.lock",
                                     runtime_paths.credential_lock_path(platform, runtime_root_path=root))
                    self.assertEqual(logs / "runtime.jsonl",
                                     runtime_paths.runtime_log_path(platform, runtime_root_path=root))
                    self.assertTrue(auth.is_absolute())
                    self.assertTrue(logs.is_absolute())

    def test_ensure_functions_create_private_directories(self):
        with tempfile.TemporaryDirectory() as temp:
            root = runtime_paths.runtime_root(project_root_path=temp)
            auth, logs = runtime_paths.ensure_runtime_directories("wsl", runtime_root_path=root)
            self.assertTrue(auth.is_dir())
            self.assertTrue(logs.is_dir())
            if os.name != "nt":
                self.assertEqual(0o700, auth.stat().st_mode & 0o777)
                self.assertEqual(0o700, logs.stat().st_mode & 0o777)

    @unittest.skipIf(os.name == "nt", "symlink fixture is POSIX-only")
    def test_symlinked_auth_directory_is_rejected(self):
        with tempfile.TemporaryDirectory() as temp:
            root = runtime_paths.runtime_root(project_root_path=temp)
            platform_root = runtime_paths.platform_root("wsl", runtime_root_path=root)
            platform_root.mkdir(parents=True)
            elsewhere = Path(temp) / "elsewhere"
            elsewhere.mkdir()
            (platform_root / "auth").symlink_to(elsewhere)
            with self.assertRaises(runtime_paths.RuntimePathsError) as error:
                runtime_paths.ensure_auth_directory("wsl", runtime_root_path=root)
            self.assertEqual("runtime_directory_failed", error.exception.code)

    def test_error_message_has_no_personal_path(self):
        error = runtime_paths.RuntimePathsError()
        self.assertEqual("runtime_directory_failed", error.code)
        self.assertNotIn("/home", str(error))


if __name__ == "__main__":
    unittest.main()
