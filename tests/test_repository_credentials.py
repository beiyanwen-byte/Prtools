"""Synthetic tests for isolated OS-specific credential stores; no real secrets."""

import ctypes
import subprocess
import unittest
from unittest.mock import Mock, patch

import repository_credentials as credentials


class FakeMacSecurity:
    def __init__(self):
        self.items = {}
        self.current = None
        self.buffer = None
        self.freed = 0
        self.released = 0

    def SecKeychainFindGenericPassword(self, _keychain, _sl, service, _al, account, length, content, item):
        key = (service, account)
        if key not in self.items:
            return -25300
        self.current = key
        value = self.items[key]
        self.buffer = ctypes.create_string_buffer(value)
        ctypes.cast(length, ctypes.POINTER(ctypes.c_uint32))[0] = len(value)
        ctypes.cast(content, ctypes.POINTER(ctypes.c_void_p))[0] = ctypes.cast(self.buffer, ctypes.c_void_p)
        ctypes.cast(item, ctypes.POINTER(ctypes.c_void_p))[0] = ctypes.c_void_p(1)
        return 0

    def SecKeychainAddGenericPassword(self, _keychain, _sl, service, _al, account, length, data, item):
        self.items[(service, account)] = ctypes.string_at(data, length)
        ctypes.cast(item, ctypes.POINTER(ctypes.c_void_p))[0] = ctypes.c_void_p(2)
        return 0

    def SecKeychainItemModifyAttributesAndData(self, _item, _attrs, length, data):
        self.items[self.current] = ctypes.string_at(data, length)
        return 0

    def SecKeychainItemFreeContent(self, _attrs, _data):
        self.freed += 1
        return 0

    def CFRelease(self, _item):
        self.released += 1


class RepositoryCredentialTests(unittest.TestCase):
    def test_linux_secret_service_uses_repository_attributes_and_stdin(self):
        token = "synthetic-token-not-in-arguments"
        with patch.object(credentials.shutil, "which", return_value="secret-tool"), \
                patch.object(credentials.subprocess, "run", return_value=Mock(returncode=0, stdout="", stderr="")) as run:
            credentials._linux_request("save", "Owner/Repo", token)
        args, kwargs = run.call_args
        self.assertNotIn(token, repr(args))
        self.assertNotIn(token, repr(kwargs.get("env")))
        self.assertEqual(token, kwargs["input"])
        self.assertIn("owner/repo", args[0])
        self.assertIn("GitHubPRDesk", args[0])

    def test_linux_lookup_missing_and_errors_are_safe(self):
        cases = ((Mock(returncode=1, stdout="", stderr=""), None),
                 (Mock(returncode=0, stdout="synthetic-token\n", stderr=""), "synthetic-token"))
        for response, expected in cases:
            with self.subTest(expected=bool(expected)), \
                    patch.object(credentials.shutil, "which", return_value="secret-tool"), \
                    patch.object(credentials.subprocess, "run", return_value=response):
                self.assertEqual(expected, credentials._linux_request("read", "owner/repo"))
        for response in (Mock(returncode=1, stdout="", stderr="synthetic-secret"),
                         Mock(returncode=0, stdout="invalid token\n", stderr=""),
                         subprocess.TimeoutExpired("synthetic-secret", 20)):
            with self.subTest(response=type(response).__name__), \
                    patch.object(credentials.shutil, "which", return_value="secret-tool"), \
                    patch.object(credentials.subprocess, "run", side_effect=[response]):
                with self.assertRaises(credentials.CredentialStorageError) as caught:
                    credentials._linux_request("read", "owner/repo")
                self.assertNotIn("synthetic-secret", str(caught.exception))
        with patch.object(credentials.shutil, "which", return_value=None):
            with self.assertRaises(credentials.CredentialStorageError) as caught:
                credentials._linux_request("save", "owner/repo", "synthetic-token")
            self.assertIn("libsecret-tools", str(caught.exception))

    def test_macos_keychain_round_trip_and_repository_isolation(self):
        api = FakeMacSecurity()
        with patch.object(credentials, "_mac_api", return_value=(api, api)):
            self.assertIsNone(credentials._mac_request("read", "owner/repo"))
            credentials._mac_request("save", "Owner/Repo", "synthetic-token")
            self.assertEqual("synthetic-token", credentials._mac_request("read", "owner/repo"))
            self.assertIsNone(credentials._mac_request("read", "owner/other"))
            credentials._mac_request("save", "owner/repo", "synthetic-new-token")
            self.assertEqual("synthetic-new-token", credentials._mac_request("read", "owner/repo"))
        self.assertGreaterEqual(api.freed, 3)
        self.assertGreaterEqual(api.released, 4)

    def test_platform_dispatch_never_crosses_os_stores(self):
        for system, os_name, expected in (("linux", "posix", "linux"), ("darwin", "posix", "mac"),
                                          ("win32", "nt", "windows")):
            with self.subTest(system=system), patch.object(credentials.os, "name", os_name), \
                    patch.object(credentials.sys, "platform", system), \
                    patch.object(credentials, "_linux_request", return_value="linux-value") as linux, \
                    patch.object(credentials, "_mac_request", return_value="mac-value") as mac, \
                    patch.object(credentials.windows_credentials, "read", return_value="windows-value") as windows:
                self.assertEqual(expected + "-value", credentials.read("owner/repo"))
                self.assertEqual(expected == "linux", linux.called)
                self.assertEqual(expected == "mac", mac.called)
                self.assertEqual(expected == "windows", windows.called)

    def test_invalid_repo_and_token_never_reach_a_store(self):
        with patch.object(credentials, "_linux_request") as linux:
            with self.assertRaises(credentials.CredentialStorageError):
                credentials.save("owner/../bad", "synthetic-token")
            with self.assertRaises(credentials.CredentialStorageError):
                credentials.save("owner/repo", "invalid token")
        linux.assert_not_called()


if __name__ == "__main__":
    unittest.main()
