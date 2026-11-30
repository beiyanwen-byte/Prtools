"""Offline tests for strict credential validation and atomic storage."""

import json
import os
import tempfile
import unittest
from datetime import datetime, timedelta, timezone
from pathlib import Path
from unittest.mock import patch

import credential_store


class CredentialStoreTest(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.root = Path(self.temp.name)
        self.path = self.root / "runtime" / "wsl" / "auth" / "credential.json"

    def tearDown(self):
        self.temp.cleanup()

    def write_raw(self, raw):
        self.path.parent.mkdir(parents=True, exist_ok=True)
        if isinstance(raw, str):
            raw = raw.encode("utf-8")
        self.path.write_bytes(raw)

    def credential(self, **overrides):
        value = credential_store.make_credential(
            "synthetic-account", "synthetic-access-token",
            token_type="bearer", scope="repo",
            access_token_expires_at=credential_store.future_timestamp(3600),
            refresh_token="synthetic-refresh-token",
            refresh_token_expires_at=credential_store.future_timestamp(86400),
        )
        value.update(overrides)
        return value

    def test_absent_credential_is_missing(self):
        with self.assertRaises(credential_store.CredentialError) as error:
            credential_store.read(self.path)
        self.assertEqual("credential_missing", error.exception.code)

    def test_save_read_round_trip_and_private_permissions(self):
        saved = credential_store.save(self.path, self.credential())
        loaded = credential_store.read(self.path)
        self.assertEqual(saved["revision"], loaded["revision"])
        self.assertEqual("synthetic-account", loaded["account_login"])
        self.assertEqual("synthetic-access-token", loaded["access_token"])
        self.assertEqual("bearer", loaded["token_type"])
        self.assertEqual("repo", loaded["scope"])
        self.assertIsNotNone(loaded["access_token_expires_at"])
        self.assertIsNotNone(loaded["refresh_token_expires_at"])
        lock = self.path.with_name("credential.json.lock")
        self.assertTrue(lock.exists())
        if os.name != "nt":
            self.assertEqual(0o600, self.path.stat().st_mode & 0o777)
            self.assertEqual(0o600, lock.stat().st_mode & 0o777)
            self.assertEqual(0o700, self.path.parent.stat().st_mode & 0o777)

    def test_enterprise_managed_username_with_shortcode_is_valid(self):
        value = self.credential(account_login="example-user_enterprise")
        saved = credential_store.save(self.path, value)
        self.assertEqual("example-user_enterprise", saved["account_login"])
        self.assertEqual("example-user_enterprise", credential_store.read(self.path)["account_login"])

    def test_save_rotates_revision_and_updates_saved_at(self):
        first = credential_store.save(self.path, self.credential())
        second = credential_store.save(self.path, self.credential(),
                                       expected_revision=first["revision"])
        self.assertNotEqual(first["revision"], second["revision"])
        self.assertEqual(second["revision"], credential_store.read(self.path)["revision"])

    def test_duplicate_keys_and_invalid_utf8_are_corrupt(self):
        base = json.dumps(self.credential())[:-1]
        self.write_raw(base + ',"schema_version":1}')
        with self.assertRaises(credential_store.CredentialError) as error:
            credential_store.read(self.path)
        self.assertEqual("credential_corrupt", error.exception.code)
        self.write_raw(b"\xff\xfe\x00not-utf8")
        with self.assertRaises(credential_store.CredentialError) as error:
            credential_store.read(self.path)
        self.assertEqual("credential_corrupt", error.exception.code)

    def test_unknown_schema_version_is_incompatible(self):
        self.write_raw(json.dumps({"schema_version": 2}))
        with self.assertRaises(credential_store.CredentialError) as error:
            credential_store.read(self.path)
        self.assertEqual("credential_incompatible", error.exception.code)

    def test_wrong_types_malformed_timestamps_and_non_finite_are_rejected(self):
        cases = []
        cases.append(dict(self.credential(), access_token=123))
        cases.append(dict(self.credential(), account_login="bad login"))
        cases.append(dict(self.credential(), token_type="bad token type"))
        cases.append(dict(self.credential(), access_token_expires_at="not-a-time"))
        cases.append(dict(self.credential(), saved_at="2026-01-01T00:00:00"))
        cases.append(dict(self.credential(), revision="short"))
        cases.append(dict(self.credential(), extra_field=True))
        for value in cases:
            with self.subTest(value=value):
                self.write_raw(json.dumps(value))
                with self.assertRaises(credential_store.CredentialError) as error:
                    credential_store.read(self.path)
                self.assertIn(error.exception.code,
                              ("credential_corrupt", "credential_incompatible"))
        self.write_raw('{"schema_version": NaN}')
        with self.assertRaises(credential_store.CredentialError) as error:
            credential_store.read(self.path)
        self.assertEqual("credential_corrupt", error.exception.code)

    @unittest.skipIf(os.name == "nt", "symlink fixture is POSIX-only")
    def test_symlink_is_rejected(self):
        target = self.root / "real.json"
        target.write_text(json.dumps(self.credential()), encoding="utf-8")
        self.path.parent.mkdir(parents=True, exist_ok=True)
        self.path.symlink_to(target)
        with self.assertRaises(credential_store.CredentialError) as error:
            credential_store.read(self.path)
        self.assertEqual("credential_read_failed", error.exception.code)

    def test_non_regular_file_is_rejected(self):
        self.path.parent.mkdir(parents=True, exist_ok=True)
        self.path.mkdir()
        with self.assertRaises(credential_store.CredentialError) as error:
            credential_store.read(self.path)
        self.assertEqual("credential_read_failed", error.exception.code)

    def test_revision_conflicts_fail_closed(self):
        first = credential_store.save(self.path, self.credential())
        with self.assertRaises(credential_store.CredentialError) as error:
            credential_store.save(self.path, self.credential())
        self.assertEqual("credential_conflict", error.exception.code)
        with self.assertRaises(credential_store.CredentialError) as error:
            credential_store.save(self.path, self.credential(), expected_revision="wrong-revision")
        self.assertEqual("credential_conflict", error.exception.code)
        self.assertEqual(first["revision"], credential_store.read(self.path)["revision"])

    def test_atomic_replace_failure_leaves_previous_file_and_no_temp(self):
        first = credential_store.save(self.path, self.credential())
        with patch.object(credential_store.os, "replace", side_effect=OSError("synthetic")):
            with self.assertRaises(credential_store.CredentialError) as error:
                credential_store.save(self.path, self.credential(),
                                      expected_revision=first["revision"])
        self.assertEqual("credential_write_failed", error.exception.code)
        self.assertEqual(first["revision"], credential_store.read(self.path)["revision"])
        self.assertEqual([], list(self.path.parent.glob(".credential.*.tmp")))

    def test_fsync_failure_is_a_safe_write_error(self):
        with patch.object(credential_store.os, "fsync", side_effect=OSError("synthetic")):
            with self.assertRaises(credential_store.CredentialError) as error:
                credential_store.save(self.path, self.credential())
        self.assertEqual("credential_write_failed", error.exception.code)

    def test_permission_verification_failure_is_reported(self):
        with patch.object(credential_store, "_verify_final",
                          side_effect=credential_store.CredentialError("credential_permission_failed")):
            with self.assertRaises(credential_store.CredentialError) as error:
                credential_store.save(self.path, self.credential())
        self.assertEqual("credential_permission_failed", error.exception.code)

    def test_save_rejects_invalid_input_without_echoing_it(self):
        with self.assertRaises(credential_store.CredentialError) as error:
            credential_store.save(self.path, self.credential(access_token="synthetic secret"))
        self.assertEqual("credential_write_failed", error.exception.code)
        self.assertNotIn("synthetic secret", str(error.exception))

    def test_delete_requires_the_observed_revision(self):
        saved = credential_store.save(self.path, self.credential())
        with self.assertRaises(credential_store.CredentialError) as error:
            credential_store.delete(self.path, expected_revision="wrong-revision")
        self.assertEqual("credential_conflict", error.exception.code)
        self.assertTrue(self.path.exists())
        self.assertTrue(credential_store.delete(self.path, expected_revision=saved["revision"]))
        self.assertFalse(self.path.exists())
        self.assertTrue(credential_store.delete(self.path))

    def test_delete_failure_is_a_safe_delete_error(self):
        credential_store.save(self.path, self.credential())
        with patch.object(Path, "unlink", side_effect=OSError("synthetic")):
            with self.assertRaises(credential_store.CredentialError) as error:
                credential_store.delete(self.path)
        self.assertEqual("credential_delete_failed", error.exception.code)

    def test_timestamp_helpers_use_actual_values_only(self):
        now = datetime.now(timezone.utc)
        self.assertTrue(credential_store.timestamp_is_past(
            (now - timedelta(seconds=5)).isoformat(timespec="seconds"), now=now))
        self.assertFalse(credential_store.timestamp_is_past(None, now=now))
        self.assertTrue(credential_store.timestamp_within(
            (now + timedelta(seconds=30)).isoformat(timespec="seconds"), 60, now=now))
        self.assertFalse(credential_store.timestamp_within(None, 60, now=now))
        with self.assertRaises(credential_store.CredentialError):
            credential_store.future_timestamp(0)


if __name__ == "__main__":
    unittest.main()
