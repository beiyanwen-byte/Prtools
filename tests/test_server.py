"""Offline tests for direct entry, persistent auth, and the HTTP contract."""

import json
import os
import tempfile
import threading
import unittest
from pathlib import Path
from types import SimpleNamespace
from urllib.error import HTTPError
from urllib.request import Request, urlopen
from unittest.mock import patch

import credential_store
import github_api
import launch_web
import preferences_store
import runtime_log
import server


class LocalServiceTest(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.root = Path(self.temp.name)
        self.prefs = self.root / ".preferences.json"
        self.log = runtime_log.RuntimeLog(self.root / "state")
        self.credential = self.root / "runtime" / "wsl" / "auth" / "credential.json"
        self.service = server.create_server(
            0, preferences_path=self.prefs, logger=self.log,
            credential_path=self.credential,
        )
        self.thread = threading.Thread(target=self.service.serve_forever, daemon=True)
        self.thread.start()
        self.origin = self.service.expected_origin
        self.cookie = None
        self.csrf = None
        self.set_cookie_header = None

    def tearDown(self):
        self.service.shutdown()
        self.thread.join(timeout=3)
        self.service.session = None
        self.service.server_close()
        self.temp.cleanup()

    def request(self, path, payload=None, *, cookie=True, csrf=True, origin=None,
                host=None, fetch_site=None, method=None, extra_headers=None):
        url = self.origin + path
        headers = {}
        if payload is not None:
            headers.update({
                "Content-Type": "application/json",
                "X-PRTool-Request": "1",
            })
        if origin is not None:
            headers["Origin"] = origin
        elif path.startswith("/api/"):
            headers["Origin"] = self.origin
        if host is not None:
            headers["Host"] = host
        if fetch_site is not None:
            headers["Sec-Fetch-Site"] = fetch_site
        if cookie and self.cookie:
            headers["Cookie"] = self.cookie
        if csrf and self.csrf:
            headers["X-PRTool-CSRF"] = self.csrf
        if extra_headers:
            headers.update(extra_headers)
        data = None if payload is None else json.dumps(payload).encode("utf-8")
        request = Request(url, data=data, headers=headers, method=method)
        try:
            with urlopen(request, timeout=3) as response:
                body = response.read()
                return response.status, response.headers, json.loads(body) if "json" in response.headers.get("Content-Type", "") else body
        except HTTPError as error:
            raw = error.read()
            error.close()
            try:
                body = json.loads(raw)
            except ValueError:
                body = raw
            return error.code, error.headers, body

    def open_page(self):
        status, headers, body = self.request("/", method="GET", cookie=False, csrf=False)
        self.assertEqual(200, status)
        self.set_cookie_header = headers.get("Set-Cookie")
        self.assertIsNotNone(self.set_cookie_header)
        self.cookie = self.set_cookie_header.split(";", 1)[0]
        status, _, body = self.post("session/status", {}, csrf=False)
        self.assertEqual(200, status)
        self.csrf = body["data"]["csrf"]
        return body["data"]

    def seed_credential(self, **overrides):
        value = credential_store.make_credential(
            "synthetic-account", "synthetic-token-for-tests",
            token_type="bearer", scope="repo",
            access_token_expires_at=credential_store.future_timestamp(3600),
            refresh_token="synthetic-refresh-token",
            refresh_token_expires_at=credential_store.future_timestamp(86400),
        )
        value.update(overrides)
        return credential_store.save(self.credential, value)

    def set_signed_in(self):
        self.open_page()
        session = self.service.session
        session["token"] = "synthetic-token-for-tests"
        session["login"] = "synthetic-account"
        session["state"] = "authenticated"
        session["generation"] += 1
        return session

    def post(self, action, payload=None, **options):
        return self.request("/api/v1/" + action, payload or {}, **options)

    def test_loopback_static_security_headers_and_direct_session(self):
        self.assertEqual("127.0.0.1", self.service.server_address[0])
        status, headers, body = self.request("/", method="GET", cookie=False, csrf=False)
        self.assertEqual(200, status)
        self.assertIn("default-src 'self'", headers["Content-Security-Policy"])
        self.assertEqual("no-store", headers["Cache-Control"])
        self.assertEqual("DENY", headers["X-Frame-Options"])
        self.assertIn(b"<!doctype html", body.lower())
        self.assertIsNotNone(self.service.session)
        self.assertEqual([], list(Path(self.temp.name).glob("*.log")))

    def test_first_page_load_sets_one_host_only_session_and_second_browser_is_rejected(self):
        status, headers, _ = self.request("/", method="GET", cookie=False, csrf=False)
        self.assertEqual(200, status)
        set_cookie = headers["Set-Cookie"]
        self.assertIn("HttpOnly", set_cookie)
        self.assertIn("SameSite=Strict", set_cookie)
        self.assertIn("Path=/", set_cookie)
        self.assertNotIn("Domain=", set_cookie)
        self.assertNotIn("Expires=", set_cookie)
        self.assertNotIn("Max-Age=", set_cookie)
        first_session = self.service.session
        self.assertIsNotNone(first_session)
        status, headers, _ = self.request("/", method="GET", cookie=False, csrf=False)
        self.assertEqual(200, status)
        self.assertIsNone(headers.get("Set-Cookie"))
        self.assertIs(first_session, self.service.session)
        status, _, body = self.request(
            "/api/v1/session/status", {}, cookie=False, csrf=False,
            extra_headers={"Cookie": "prtool_session=incompatible"},
        )
        self.assertEqual(401, status)
        self.assertEqual("session_required", body["error"]["code"])

    def test_session_status_needs_cookie_but_not_csrf_and_has_exact_shape(self):
        status, headers, _ = self.request("/", method="GET", cookie=False, csrf=False)
        self.assertEqual(200, status)
        set_cookie = headers.get("Set-Cookie")
        self.assertIsNotNone(set_cookie)
        self.cookie = set_cookie.split(";", 1)[0]
        status, _, body = self.post("session/status", {}, csrf=False)
        self.assertEqual(200, status)
        data = body["data"]
        self.assertEqual({"state", "authenticated", "account", "generation", "csrf",
                          "reauth_reason", "persistent_logging"}, set(data))
        self.assertEqual("signed_out", data["state"])
        self.assertFalse(data["authenticated"])
        self.assertIsNone(data["account"])
        self.assertTrue(data["csrf"])
        self.assertIsNone(data["reauth_reason"])
        self.csrf = data["csrf"]
        status, _, body = self.post("session/status", {}, csrf=False)
        self.assertEqual(200, status)
        status, _, body = self.post("session/status", {}, csrf=False, cookie=False)
        self.assertEqual(401, status)
        self.assertEqual("session_required", body["error"]["code"])

    def test_host_origin_fetch_metadata_and_preflight_are_rejected(self):
        self.open_page()
        for kwargs in (
            {"origin": "http://localhost:1234"},
            {"host": "localhost:1234"},
            {"fetch_site": "cross-site"},
            {"extra_headers": {"X-Forwarded-Host": "127.0.0.1"}},
        ):
            with self.subTest(kwargs=kwargs):
                status, _, body = self.post("session/status", {}, **kwargs)
                self.assertEqual(403, status)
                self.assertEqual("invalid_origin", body["error"]["code"])
        status, _, body = self.request(
            "/api/v1/session/status", {}, method="OPTIONS",
            origin=self.origin, extra_headers={"X-PRTool-Request": "1"},
        )
        self.assertEqual(405, status)
        self.assertEqual("method_not_allowed", body["error"]["code"])

    def test_status_restores_valid_credential_without_device_flow(self):
        self.open_page()
        self.seed_credential(account_login="Synthetic-Account")
        with patch.object(server.github_api, "verify_identity",
                          return_value="Synthetic-Account") as verify, \
                patch.object(server.github_api, "begin_device_flow") as begin:
            status, _, body = self.post("session/status", {}, csrf=False)
        self.assertEqual(200, status)
        data = body["data"]
        self.assertEqual("authenticated", data["state"])
        self.assertTrue(data["authenticated"])
        self.assertEqual("Synthetic-Account", data["account"])
        self.assertGreaterEqual(data["generation"], 1)
        self.assertIsNone(data["reauth_reason"])
        verify.assert_called_once_with("synthetic-token-for-tests")
        begin.assert_not_called()
        self.assertEqual("synthetic-token-for-tests", self.service.session["token"])

    def test_status_absent_is_signed_out(self):
        data = self.open_page()
        self.assertEqual("signed_out", data["state"])
        self.assertFalse(data["authenticated"])
        self.assertFalse(self.credential.exists())

    def test_status_corrupt_and_incompatible_files_are_deleted(self):
        self.open_page()
        self.credential.parent.mkdir(parents=True, exist_ok=True)
        self.credential.write_bytes(b"{not-json")
        status, _, body = self.post("session/status", {}, csrf=False)
        self.assertEqual(200, status)
        self.assertEqual("reauth_required", body["data"]["state"])
        self.assertEqual("credential_corrupt", body["data"]["reauth_reason"])
        self.assertFalse(self.credential.exists())
        self.credential.write_text(json.dumps({"schema_version": 2}), encoding="utf-8")
        status, _, body = self.post("session/status", {}, csrf=False)
        self.assertEqual("reauth_required", body["data"]["state"])
        self.assertEqual("credential_incompatible", body["data"]["reauth_reason"])
        self.assertFalse(self.credential.exists())

    def test_status_corrupt_delete_failure_is_storage_error(self):
        self.open_page()
        self.credential.parent.mkdir(parents=True, exist_ok=True)
        self.credential.write_bytes(b"{not-json")
        with patch.object(credential_store, "delete",
                          side_effect=credential_store.CredentialError("credential_delete_failed")):
            status, _, body = self.post("session/status", {}, csrf=False)
        self.assertEqual(200, status)
        self.assertEqual("storage_error", body["data"]["state"])
        self.assertEqual("credential_delete_failed", body["data"]["reauth_reason"])
        self.assertTrue(self.credential.exists())

    def test_status_identity_mismatch_deletes_credential(self):
        self.open_page()
        self.seed_credential(account_login="stored-account")
        with patch.object(server.github_api, "verify_identity", return_value="other-account"):
            status, _, body = self.post("session/status", {}, csrf=False)
        self.assertEqual("reauth_required", body["data"]["state"])
        self.assertEqual("identity_mismatch", body["data"]["reauth_reason"])
        self.assertFalse(self.credential.exists())
        self.assertIsNone(self.service.session["token"])

    def test_status_transient_verification_failure_keeps_file_and_retries(self):
        self.open_page()
        self.seed_credential()
        with patch.object(server.github_api, "verify_identity",
                          side_effect=github_api.APIError("github_unavailable", "safe", 502)):
            status, _, body = self.post("session/status", {}, csrf=False)
        self.assertEqual("verification_unavailable", body["data"]["state"])
        self.assertFalse(body["data"]["authenticated"])
        self.assertIsNone(self.service.session["token"])
        self.assertTrue(self.credential.exists())
        with patch.object(server.github_api, "verify_identity", return_value="synthetic-account"):
            status, _, body = self.post("session/status", {}, csrf=False)
        self.assertEqual("authenticated", body["data"]["state"])
        self.assertTrue(body["data"]["authenticated"])

    def test_status_revoked_credential_is_deleted(self):
        self.open_page()
        self.seed_credential()
        with patch.object(server.github_api, "verify_identity",
                          side_effect=github_api.APIError("github_auth_failed", "safe", 401)):
            status, _, body = self.post("session/status", {}, csrf=False)
        self.assertEqual("reauth_required", body["data"]["state"])
        self.assertEqual("revoked", body["data"]["reauth_reason"])
        self.assertFalse(self.credential.exists())

    def test_status_refreshes_near_expiry_access_token(self):
        self.open_page()
        self.prefs.write_text(json.dumps({"github_app_client_id": "synthetic-public-client-id"}),
                              encoding="utf-8")
        self.seed_credential(
            access_token_expires_at=credential_store.future_timestamp(30),
            refresh_token="synthetic-refresh-token",
            refresh_token_expires_at=credential_store.future_timestamp(86400),
        )
        refreshed = {
            "access_token": "synthetic-refreshed-token", "token_type": "bearer",
            "scope": "repo", "expires_in": 28800,
            "refresh_token": "synthetic-rotated-refresh",
            "refresh_token_expires_in": 15897600,
        }
        with patch.object(server.github_api, "refresh_token", return_value=refreshed) as refresh, \
                patch.object(server.github_api, "verify_identity", return_value="synthetic-account"):
            status, _, body = self.post("session/status", {}, csrf=False)
        self.assertEqual("authenticated", body["data"]["state"])
        refresh.assert_called_once_with("synthetic-public-client-id", "synthetic-refresh-token")
        self.assertEqual("synthetic-refreshed-token", self.service.session["token"])
        stored = credential_store.read(self.credential)
        self.assertEqual("synthetic-refreshed-token", stored["access_token"])
        self.assertEqual("synthetic-rotated-refresh", stored["refresh_token"])

    def test_status_refresh_rejection_requires_reauthorization(self):
        self.open_page()
        self.prefs.write_text(json.dumps({"github_app_client_id": "synthetic-public-client-id"}),
                              encoding="utf-8")
        self.seed_credential(access_token_expires_at=credential_store.future_timestamp(30))
        with patch.object(server.github_api, "refresh_token",
                          side_effect=github_api.APIError("refresh_rejected", "safe", 401)):
            status, _, body = self.post("session/status", {}, csrf=False)
        self.assertEqual("reauth_required", body["data"]["state"])
        self.assertEqual("refresh_rejected", body["data"]["reauth_reason"])
        self.assertFalse(self.credential.exists())

    def test_status_refresh_persistence_failure_requires_reauthorization(self):
        self.open_page()
        self.prefs.write_text(json.dumps({"github_app_client_id": "synthetic-public-client-id"}),
                              encoding="utf-8")
        self.seed_credential(access_token_expires_at=credential_store.future_timestamp(30))
        refreshed = {"access_token": "synthetic-refreshed-token", "token_type": "bearer",
                     "scope": "repo", "expires_in": 28800,
                     "refresh_token": "synthetic-rotated-refresh",
                     "refresh_token_expires_in": 15897600}
        with patch.object(server.github_api, "refresh_token", return_value=refreshed), \
                patch.object(server.github_api, "verify_identity", return_value="synthetic-account"), \
                patch.object(credential_store, "save",
                             side_effect=credential_store.CredentialError("credential_write_failed")):
            status, _, body = self.post("session/status", {}, csrf=False)
        self.assertEqual("reauth_required", body["data"]["state"])
        self.assertEqual("refresh_persist_failed", body["data"]["reauth_reason"])
        self.assertIsNone(self.service.session["token"])

    def test_device_flow_keeps_token_and_device_code_server_side(self):
        self.open_page()
        self.prefs.write_text(json.dumps({"github_app_client_id": "synthetic-public-client-id"}),
                              encoding="utf-8")
        with patch.object(server.github_api, "begin_device_flow", return_value={
            "device_code": "synthetic-device-secret-code", "user_code": "ABCD-EFGH",
            "verification_uri": github_api.VERIFY_URL, "expires_in": 600, "interval": 5,
        }) as begin:
            status, _, body = self.post("auth/device/start", {"switch": False})
        self.assertEqual(200, status)
        self.assertEqual("ABCD-EFGH", body["data"]["user_code"])
        self.assertNotIn("device_code", body["data"])
        begin.assert_called_once_with("synthetic-public-client-id")
        authorized = {
            "state": "authorized", "access_token": "synthetic-private-token",
            "token_type": "bearer", "scope": "repo", "expires_in": 28800,
            "refresh_token": "synthetic-refresh-token",
            "refresh_token_expires_in": 15897600,
        }
        with patch.object(server.github_api, "poll_device_flow", return_value=authorized), \
                patch.object(server.github_api, "verify_identity", return_value="verified-account"):
            self.service.session["pending"]["next_poll_at"] = 0
            status, _, body = self.post("auth/device/poll")
        self.assertEqual(200, status)
        self.assertEqual({"state": "authorized", "account": "verified-account", "generation": 2},
                         body["data"])
        self.assertNotIn("token", json.dumps(body))
        self.assertEqual("synthetic-private-token", self.service.session["token"])
        stored = credential_store.read(self.credential)
        self.assertEqual("verified-account", stored["account_login"])
        self.assertEqual("bearer", stored["token_type"])
        self.assertIsNotNone(stored["access_token_expires_at"])
        self.assertIsNotNone(stored["refresh_token_expires_at"])
        self.assertNotIn("synthetic-device-secret-code", json.dumps(stored))
        if os.name != "nt":
            self.assertEqual(0o600, self.credential.stat().st_mode & 0o777)
        raw_log = self.log.path.read_text(encoding="utf-8")
        self.assertNotIn("synthetic-private-token", raw_log)
        self.assertNotIn("synthetic-device-secret-code", raw_log)
        self.assertNotIn("ABCD-EFGH", raw_log)
        status, _, body = self.post("session/logout")
        self.assertEqual(200, status)
        self.assertFalse(body["data"]["authenticated"])
        self.assertIsNone(self.service.session["token"])
        self.assertFalse(self.credential.exists())

    def test_device_poll_persistence_failure_does_not_authenticate(self):
        self.open_page()
        self.prefs.write_text(json.dumps({"github_app_client_id": "synthetic-public-client-id"}),
                              encoding="utf-8")
        with patch.object(server.github_api, "begin_device_flow", return_value={
            "device_code": "synthetic-device-secret-code", "user_code": "ABCD-EFGH",
            "verification_uri": github_api.VERIFY_URL, "expires_in": 600, "interval": 5,
        }):
            self.post("auth/device/start", {"switch": False})
        authorized = {"state": "authorized", "access_token": "synthetic-private-token",
                      "token_type": "bearer", "scope": "repo", "expires_in": 28800,
                      "refresh_token": "synthetic-refresh-token",
                      "refresh_token_expires_in": 15897600}
        with patch.object(server.github_api, "poll_device_flow", return_value=authorized), \
                patch.object(server.github_api, "verify_identity", return_value="verified-account"), \
                patch.object(credential_store, "save",
                             side_effect=credential_store.CredentialError("credential_write_failed")):
            self.service.session["pending"]["next_poll_at"] = 0
            status, _, body = self.post("auth/device/poll")
        self.assertEqual(500, status)
        self.assertEqual("credential_write_failed", body["error"]["code"])
        self.assertIsNone(self.service.session["token"])
        self.assertIsNone(self.service.session["login"])
        self.assertIsNone(self.service.session["pending"])
        self.assertFalse(self.credential.exists())

    def test_start_with_switch_deletes_previous_credential_first(self):
        self.open_page()
        self.seed_credential()
        self.prefs.write_text(json.dumps({"github_app_client_id": "synthetic-public-client-id"}),
                              encoding="utf-8")
        with patch.object(server.github_api, "begin_device_flow", return_value={
            "device_code": "synthetic-device-secret-code", "user_code": "ABCD-EFGH",
            "verification_uri": github_api.VERIFY_URL, "expires_in": 600, "interval": 5,
        }) as begin:
            status, _, _ = self.post("auth/device/start", {"switch": True})
        self.assertEqual(200, status)
        begin.assert_called_once()
        self.assertFalse(self.credential.exists())

    def test_start_with_switch_delete_failure_does_not_start(self):
        self.open_page()
        self.seed_credential()
        with patch.object(credential_store, "delete",
                          side_effect=credential_store.CredentialError("credential_delete_failed")), \
                patch.object(server.github_api, "begin_device_flow") as begin:
            status, _, body = self.post("auth/device/start", {"switch": True})
        self.assertEqual(500, status)
        self.assertEqual("credential_delete_failed", body["error"]["code"])
        begin.assert_not_called()
        self.assertTrue(self.credential.exists())

    def test_missing_config_fails_before_network_and_does_not_read_environment(self):
        self.open_page()
        with patch.dict("os.environ", {"GITHUB_APP_CLIENT_ID": "environment-client-id"}), \
                patch.object(server.github_api, "begin_device_flow") as begin:
            status, _, body = self.post("auth/device/start", {"switch": False})
        self.assertEqual(400, status)
        self.assertEqual("github_app_unconfigured", body["error"]["code"])
        begin.assert_not_called()
        self.assertFalse(self.prefs.exists())

    def test_device_denial_clears_pending_authorization(self):
        self.open_page()
        self.service.session["pending"] = {
            "device_code": "synthetic-device-code", "client_id": "synthetic-public-client-id",
            "interval": 5, "expires": 9999999999, "next_poll_at": 0,
        }
        with patch.object(server.github_api, "poll_device_flow",
                          side_effect=github_api.APIError("github_auth_denied", "safe")):
            status, _, body = self.post("auth/device/poll")
        self.assertEqual(400, status)
        self.assertEqual("github_auth_denied", body["error"]["code"])
        self.assertIsNone(self.service.session["pending"])

    def test_device_poll_respects_server_side_poll_interval(self):
        self.open_page()
        self.service.session["pending"] = {
            "device_code": "synthetic-device-code", "client_id": "synthetic-public-client-id",
            "interval": 10, "expires": 9999999999, "next_poll_at": 9999999999,
        }
        with patch.object(server.github_api, "poll_device_flow") as poll:
            status, _, body = self.post("auth/device/poll")
        self.assertEqual(200, status)
        self.assertEqual({"state": "pending", "interval": 10}, body["data"])
        poll.assert_not_called()

    def test_signin_start_invalidates_previous_account_and_cancellation_clears_device_code(self):
        session = self.set_signed_in()
        self.prefs.write_text(json.dumps({"github_app_client_id": "synthetic-public-client-id"}),
                              encoding="utf-8")
        with patch.object(server.github_api, "begin_device_flow", return_value={
            "device_code": "synthetic-device-secret-code", "user_code": "ABCD-EFGH",
            "verification_uri": github_api.VERIFY_URL, "expires_in": 600, "interval": 5,
        }):
            status, _, _ = self.post("auth/device/start", {"switch": False})
        self.assertEqual(200, status)
        self.assertIsNone(session["token"])
        self.assertIsNone(session["login"])
        self.assertIsNotNone(session["pending"])
        status, _, body = self.post("auth/device/cancel")
        self.assertEqual(200, status)
        self.assertTrue(body["data"]["cancelled"])
        self.assertIsNone(session["pending"])

    def test_remote_401_invalidates_the_server_account(self):
        session = self.set_signed_in()
        with patch.object(github_api.GitHubAPI, "repositories",
                          side_effect=github_api.APIError("github_auth_failed", "safe", 401)):
            status, _, body = self.post("repositories/list", {"page": 1})
        self.assertEqual(401, status)
        self.assertEqual("github_auth_failed", body["error"]["code"])
        self.assertIsNone(session["token"])
        self.assertIsNone(session["login"])
        self.assertGreater(session["generation"], 1)

    def test_browser_cannot_supply_tokens_or_client_ids(self):
        self.set_signed_in()
        for field in ("access_token", "device_code", "client_id", "github_app_client_id",
                      "bootstrap_code"):
            with self.subTest(field=field), patch.object(github_api.GitHubAPI, "repositories") as repos:
                status, _, body = self.post("repositories/list", {"page": 1, field: "synthetic-secret"})
                self.assertEqual(400, status)
                self.assertEqual("credential_not_allowed", body["error"]["code"])
                repos.assert_not_called()
        self.assertNotIn("synthetic-secret", self.log.path.read_text(encoding="utf-8"))

    def test_service_stop_requires_explicit_confirmation(self):
        self.open_page()
        stopped = threading.Event()
        self.service.on_stop = stopped.set
        status, _, body = self.post("service/stop", {"confirm": False})
        self.assertEqual(400, status)
        self.assertEqual("confirmation_required", body["error"]["code"])
        status, _, body = self.post("service/stop", {"confirm": True})
        self.assertEqual(200, status)
        self.assertTrue(body["data"]["stopping"])
        self.assertTrue(stopped.wait(timeout=1))

    def test_paginated_remote_listing_uses_only_verified_session_account(self):
        session = self.set_signed_in()
        repository_page = {"repositories": [{"full_name": "synthetic-owner/synthetic-repo",
                                             "private": True}],
                           "page": 1, "next_page": None, "complete": True}
        branch_page = {"repository": "synthetic-owner/synthetic-repo",
                       "branches": [{"name": "main", "sha": "a" * 40},
                                    {"name": "feature", "sha": "b" * 40}],
                       "page": 1, "next_page": None, "complete": True}
        with patch.object(github_api.GitHubAPI, "repositories", return_value=repository_page) as repos, \
                patch.object(github_api.GitHubAPI, "branches", return_value=branch_page) as branches:
            status, _, result = self.post("repositories/list", {"page": 1})
            self.assertEqual(200, status)
            self.assertTrue(result["data"]["complete"])
            self.assertTrue(result["data"]["repositories"][0]["private"])
            status, _, result = self.post("repositories/branches", {
                "repository": "synthetic-owner/synthetic-repo", "page": 1,
            })
        self.assertEqual(200, status)
        self.assertEqual(2, len(result["data"]["branches"]))
        repos.assert_called_once_with(1)
        branches.assert_called_once_with("synthetic-owner/synthetic-repo", 1)
        self.assertEqual({"synthetic-owner/synthetic-repo"}, session["repositories"])
        self.assertEqual({"main", "feature"}, session["branches"]["synthetic-owner/synthetic-repo"])
        with patch.object(github_api.GitHubAPI, "branches") as untrusted:
            status, _, result = self.post("repositories/branches", {
                "repository": "other-owner/other-repo", "page": 1,
            })
        self.assertEqual(400, status)
        self.assertEqual("repository_unverified", result["error"]["code"])
        untrusted.assert_not_called()

    def test_comparison_inspect_and_create_are_bound_to_server_revision(self):
        session = self.set_signed_in()
        repository = "synthetic-owner/synthetic-repo"
        session["repositories"].add(repository)
        session["branches"][repository] = {"main", "feature"}
        comparison = {
            "repository": repository, "base": "main", "source": "feature",
            "base_sha": "a" * 40, "source_sha": "b" * 40, "status": "ahead",
            "ahead_by": 1, "behind_by": 0, "commits": [], "files": [],
            "complete": True, "truncated": False, "files_complete": True,
            "commits_complete": True,
        }
        inspect = {"exists": False, "pull_request": None}
        created = {"created": True, "pull_request": {
            "number": 123, "url": "https://github.com/synthetic-owner/synthetic-repo/pull/123",
            "title": "Synthetic title",
        }, "reviewers": {"requested": False, "confirmed": True, "failed_count": 0}}
        with patch.object(github_api.GitHubAPI, "compare", return_value=comparison), \
                patch.object(github_api.GitHubAPI, "inspect", return_value=inspect), \
                patch.object(github_api.GitHubAPI, "create", return_value=created) as create:
            status, _, compared = self.post("comparison/run", {
                "repository": repository, "base": "main", "source": "feature",
            })
            self.assertEqual(200, status)
            revision = compared["data"]["revision"]
            status, _, inspected = self.post("pull-requests/inspect", {
                "revision": revision, "repository": repository, "base": "main", "source": "feature",
            })
            self.assertEqual(200, status)
            inspection_revision = inspected["data"]["revision"]
            payload = {
                "comparison_revision": revision, "inspection_revision": inspection_revision,
                "repository": repository, "base": "main", "source": "feature",
                "attempt_id": "synthetic-attempt-id-0001", "title": "Synthetic title",
                "body": "Synthetic description", "reviewers": [], "confirmed": True,
            }
            entered, release = threading.Event(), threading.Event()

            def slow_create(*_args, **_kwargs):
                entered.set()
                release.wait(timeout=3)
                return created

            create.side_effect = slow_create
            outcomes = {}
            first_thread = threading.Thread(
                target=lambda: outcomes.setdefault("first", self.post("pull-requests/create", payload)))
            first_thread.start()
            self.assertTrue(entered.wait(timeout=2))
            second_thread = threading.Thread(
                target=lambda: outcomes.setdefault("second", self.post("pull-requests/create", payload)))
            second_thread.start()
            release.set()
            first_thread.join(timeout=3)
            second_thread.join(timeout=3)
            self.assertFalse(first_thread.is_alive())
            self.assertFalse(second_thread.is_alive())
            first = outcomes["first"]
            second = outcomes["second"]
            self.assertEqual(200, first[0])
            self.assertEqual(200, second[0])
            first, second = first[2], second[2]
        self.assertEqual(first, second)
        self.assertEqual(1, create.call_count)
        self.assertTrue(first["data"]["created"])
        self.assertNotIn("synthetic-private-token", json.dumps(first))

    def _prepare_create(self, *, reviewers=None, comparison=None, inspect=None, created=None):
        """Bring the session to a ready-to-create state and return the create payload."""
        session = self.set_signed_in()
        repository = "synthetic-owner/synthetic-repo"
        session["repositories"].add(repository)
        session["branches"][repository] = {"main", "feature"}
        if reviewers:
            session["reviewers"][repository] = set(reviewers)
        comparison = comparison or {
            "repository": repository, "base": "main", "source": "feature",
            "base_sha": "a" * 40, "source_sha": "b" * 40, "status": "ahead",
            "ahead_by": 1, "behind_by": 0, "commits": [], "files": [],
            "complete": True, "truncated": False, "files_complete": True,
            "commits_complete": True,
        }
        inspect = inspect if inspect is not None else {"exists": False, "pull_request": None}
        created = created or {"created": True, "pull_request": {
            "number": 7, "url": "https://github.com/synthetic-owner/synthetic-repo/pull/7",
            "title": "Synthetic"}, "reviewers": {"requested": False, "confirmed": True}}
        selection = {"repository": repository, "base": "main", "source": "feature"}
        with patch.object(github_api.GitHubAPI, "compare", return_value=comparison), \
                patch.object(github_api.GitHubAPI, "inspect", return_value=inspect), \
                patch.object(github_api.GitHubAPI, "create", return_value=created) as create_mock, \
                patch.object(github_api.GitHubAPI, "reviewers", return_value={
                    "reviewers": [{"login": login, "name": login} for login in (reviewers or [])],
                    "next_cursor": None, "complete": True}):
            _, _, compared = self.post("comparison/run", selection)
            revision = compared["data"]["revision"]
            _, _, inspected = self.post("pull-requests/inspect", {
                **selection, "revision": revision})
            payload = {
                "comparison_revision": revision,
                "inspection_revision": inspected["data"]["revision"],
                "repository": repository, "base": "main", "source": "feature",
                "attempt_id": "synthetic-attempt-id-9001", "title": "Synthetic title",
                "body": "Synthetic body", "reviewers": list(reviewers or []),
            }
            return payload, create_mock

    def test_create_requires_explicit_confirmation(self):
        payload, create_mock = self._prepare_create()
        payload.pop("confirmed", None)
        status, _, body = self.post("pull-requests/create", payload)
        self.assertEqual(400, status)
        self.assertEqual("confirmation_required", body["error"]["code"])
        create_mock.assert_not_called()

    def test_create_returns_existing_pull_request_instead_of_writing(self):
        existing = {"exists": True, "pull_request": {
            "number": 42, "url": "https://github.com/synthetic-owner/synthetic-repo/pull/42",
            "title": "Existing"}}
        payload, create_mock = self._prepare_create()
        payload["confirmed"] = True
        with patch.object(github_api.GitHubAPI, "inspect", return_value=existing):
            status, _, body = self.post("pull-requests/create", payload)
        self.assertEqual(200, status)
        self.assertFalse(body["data"]["created"])
        self.assertEqual(42, body["data"]["existing"]["number"])
        create_mock.assert_not_called()

    def test_create_revalidates_reviewers_against_the_current_repository(self):
        payload, create_mock = self._prepare_create(reviewers=["synthetic-reviewer"])
        payload["confirmed"] = True
        with patch.object(github_api.GitHubAPI, "reviewers", return_value={
                "reviewers": [], "next_cursor": None, "complete": True}):
            status, _, body = self.post("pull-requests/create", payload)
        self.assertEqual(400, status)
        self.assertEqual("reviewer_validation_failed", body["error"]["code"])
        create_mock.assert_not_called()

    def test_create_rejects_credential_like_content(self):
        payload, create_mock = self._prepare_create()
        payload["confirmed"] = True
        payload["title"] = "Authorization: Bearer " + "ghp_" + "abcdefghijklmnopqrstuvwxyz012345"
        status, _, body = self.post("pull-requests/create", payload)
        self.assertEqual(400, status)
        self.assertEqual("content_contains_secret", body["error"]["code"])
        create_mock.assert_not_called()

    def test_comparison_returns_default_title_and_body_from_remote_data_only(self):
        session = self.set_signed_in()
        repository = "synthetic-owner/synthetic-repo"
        session["repositories"].add(repository)
        session["branches"][repository] = {"main", "feature"}
        comparison = {
            "repository": repository, "base": "main", "source": "feature",
            "base_sha": "a" * 40, "source_sha": "b" * 40, "status": "ahead",
            "ahead_by": 2, "behind_by": 0, "complete": True, "truncated": False,
            "files_complete": True, "commits_complete": True,
            "commits": [{"sha": "c" * 40, "message": "First remote subject\nbody"},
                        {"sha": "d" * 40, "message": "Second remote subject"}],
            "files": [{"filename": "src/example.py", "status": "modified",
                       "additions": 3, "deletions": 1, "changes": 4, "patch_status": "available"}],
        }
        with patch.object(github_api.GitHubAPI, "compare", return_value=comparison):
            status, _, compared = self.post("comparison/run", {
                "repository": repository, "base": "main", "source": "feature"})
        self.assertEqual(200, status)
        data = compared["data"]
        self.assertEqual("First remote subject (+2 commits)", data["default_title"])
        self.assertIn("## Summary", data["default_body"])
        self.assertIn("First remote subject", data["default_body"])
        self.assertIn("src/example.py", data["default_body"])
        self.assertIn("`aaaaaaa...bbbbbbb`", data["default_body"])

    def test_incomplete_or_stale_comparison_cannot_be_inspected_or_created(self):
        session = self.set_signed_in()
        repository = "synthetic-owner/synthetic-repo"
        session["repositories"].add(repository)
        session["branches"][repository] = {"main", "feature"}
        partial = {
            "repository": repository, "base": "main", "source": "feature",
            "base_sha": "a" * 40, "source_sha": "b" * 40, "status": "ahead",
            "ahead_by": 1, "behind_by": 0, "commits": [], "files": [],
            "complete": False, "truncated": True, "files_complete": False,
            "commits_complete": True,
        }
        with patch.object(github_api.GitHubAPI, "compare", return_value=partial), \
                patch.object(github_api.GitHubAPI, "inspect") as inspect:
            status, _, compared = self.post("comparison/run", {
                "repository": repository, "base": "main", "source": "feature",
            })
            self.assertEqual(200, status)
            status, _, result = self.post("pull-requests/inspect", {"revision": compared["data"]["revision"]})
        self.assertEqual(400, status)
        self.assertEqual("comparison_incomplete", result["error"]["code"])
        inspect.assert_not_called()
        self.assertIsNone(session["inspection"])

    def test_real_comparison_enforces_patch_safety_before_pr_post(self):
        session = self.set_signed_in()
        repository = "synthetic-owner/synthetic-repo"
        session["repositories"].add(repository)
        session["branches"][repository] = {"main", "feature"}
        selection = {"repository": repository, "base": "main", "source": "feature"}
        branches = [{"name": "main", "commit": {"sha": "a" * 40}},
                    {"name": "feature", "commit": {"sha": "b" * 40}}]
        complete_file = {"filename": "synthetic.txt", "status": "modified",
                         "additions": 1, "deletions": 0, "changes": 1,
                         "patch": "@@ -0,0 +1 @@\n+synthetic\n"}
        comparison = {
            "status": "ahead", "ahead_by": 1, "behind_by": 0, "total_commits": 1,
            "base_commit": {"sha": "a" * 40}, "head_commit": {"sha": "b" * 40},
            "commits": [{"sha": "c" * 40, "commit": {"message": "Synthetic"}}],
            "files": [complete_file],
        }
        state = {"comparison": comparison, "writes": []}

        def fake_request(_token, method, path, body=None, *, write=False, timeout=20):
            if "/branches?" in path:
                return branches, {}
            if "/compare/" in path:
                return state["comparison"], {}
            if "/pulls?" in path:
                return [], {}
            if path.endswith("/pulls") and method == "POST":
                state["writes"].append(body)
                return {"number": 123, "html_url": f"https://github.com/{repository}/pull/123",
                        "title": "Synthetic"}, {}
            self.fail("Unexpected synthetic GitHub request")

        payload = {**selection, "attempt_id": "synthetic-attempt-id-0001",
                   "title": "Synthetic", "body": "", "reviewers": [], "confirmed": True}
        cases = [
            (dict(complete_file, patch=None), "unavailable"),
            ({key: value for key, value in complete_file.items() if key != "patch"}, "unavailable"),
            (dict(complete_file, patch="x" * (github_api.MAX_PATCH_BYTES + 1)), "oversized"),
            (dict(complete_file, patch="@@ -0,0 +1,2 @@\n+synthetic\n"), "unavailable"),
        ]
        with patch.object(github_api, "_request", side_effect=fake_request):
            for file, reason in cases:
                with self.subTest(reason=reason, file=file.get("patch") is None):
                    state["comparison"] = dict(comparison, files=[file])
                    status, _, compared = self.post("comparison/run", selection)
                    self.assertEqual(200, status)
                    self.assertFalse(compared["data"]["complete"])
                    self.assertTrue(compared["data"]["truncated"])
                    self.assertEqual(reason, compared["data"]["files"][0]["patch_status"])
                    revision = compared["data"]["revision"]
                    status, _, file_result = self.post("comparison/file", {
                        "revision": revision, "file": "synthetic.txt"})
                    self.assertEqual(400, status)
                    self.assertEqual("patch_unavailable", file_result["error"]["code"])
                    self.assertIn("too large" if reason == "oversized" else "unavailable or incomplete",
                                  file_result["error"]["message"])
                    status, _, inspected = self.post("pull-requests/inspect", {**selection, "revision": revision})
                    self.assertEqual(400, status)
                    self.assertEqual("comparison_incomplete", inspected["error"]["code"])
                    status, _, created = self.post("pull-requests/create", {
                        **payload, "comparison_revision": revision, "inspection_revision": "synthetic-invalid"})
                    self.assertEqual(400, status)
                    self.assertEqual("comparison_incomplete", created["error"]["code"])
                    self.assertEqual([], state["writes"])

            for partial in (dict(comparison, files=[complete_file] * github_api.MAX_FILES),
                            dict(comparison, total_commits=2)):
                state["comparison"] = partial
                status, _, compared = self.post("comparison/run", selection)
                self.assertEqual(200, status)
                self.assertFalse(compared["data"]["complete"])
                self.assertTrue(compared["data"]["truncated"])
                status, _, created = self.post("pull-requests/create", {
                    **payload, "comparison_revision": compared["data"]["revision"],
                    "inspection_revision": "synthetic-invalid"})
                self.assertEqual(400, status)
                self.assertEqual("comparison_incomplete", created["error"]["code"])
                self.assertEqual([], state["writes"])

            for file in (dict(complete_file, patch=None),
                         dict(complete_file, patch="x" * (github_api.MAX_PATCH_BYTES + 1))):
                state["comparison"] = comparison
                _, _, compared = self.post("comparison/run", selection)
                revision = compared["data"]["revision"]
                status, _, inspected = self.post("pull-requests/inspect", {**selection, "revision": revision})
                self.assertEqual(200, status)
                state["comparison"] = dict(comparison, files=[file])
                status, _, created = self.post("pull-requests/create", {
                    **payload, "comparison_revision": revision,
                    "inspection_revision": inspected["data"]["revision"]})
                self.assertEqual(400, status)
                self.assertEqual("comparison_incomplete", created["error"]["code"])
                self.assertEqual([], state["writes"])

            state["comparison"] = comparison
            _, _, compared = self.post("comparison/run", selection)
            self.assertTrue(compared["data"]["complete"])
            revision = compared["data"]["revision"]
            status, _, displayed = self.post("comparison/file", {"revision": revision, "file": "synthetic.txt"})
            self.assertEqual(200, status)
            self.assertEqual(complete_file["patch"], displayed["data"]["file"]["patch"])
            _, _, inspected = self.post("pull-requests/inspect", {**selection, "revision": revision})
            status, _, created = self.post("pull-requests/create", {
                **payload, "comparison_revision": revision,
                "inspection_revision": inspected["data"]["revision"]})
            self.assertEqual(200, status)
            self.assertTrue(created["data"]["created"])
            self.assertEqual(1, len(state["writes"]))

    def test_inspection_rejects_a_changed_browser_selection(self):
        session = self.set_signed_in()
        repository = "synthetic-owner/synthetic-repo"
        session["repositories"].add(repository)
        session["branches"][repository] = {"main", "feature", "other"}
        comparison = {
            "repository": repository, "base": "main", "source": "feature",
            "base_sha": "a" * 40, "source_sha": "b" * 40, "ahead_by": 1,
            "status": "ahead", "commits": [], "files": [], "complete": True,
        }
        with patch.object(github_api.GitHubAPI, "compare", return_value=comparison), \
                patch.object(github_api.GitHubAPI, "inspect") as inspect:
            status, _, compared = self.post("comparison/run", {
                "repository": repository, "base": "main", "source": "feature",
            })
            self.assertEqual(200, status)
            status, _, body = self.post("pull-requests/inspect", {
                "revision": compared["data"]["revision"], "repository": repository,
                "base": "main", "source": "other",
            })
        self.assertEqual(400, status)
        self.assertEqual("selection_changed", body["error"]["code"])
        inspect.assert_not_called()

    def test_delayed_remote_response_is_discarded_after_logout(self):
        session = self.set_signed_in()
        entered, release = threading.Event(), threading.Event()
        response = {}

        def delayed_repositories(_page):
            entered.set()
            release.wait(timeout=3)
            return {"repositories": [{"full_name": "old-account/private-repo", "private": True}],
                    "page": 1, "next_page": None, "complete": True}

        def load():
            response["value"] = self.post("repositories/list", {"page": 1})

        with patch.object(github_api.GitHubAPI, "repositories", side_effect=delayed_repositories):
            worker = threading.Thread(target=load)
            worker.start()
            self.assertTrue(entered.wait(timeout=2))
            status, _, body = self.post("session/logout")
            self.assertEqual(200, status)
            self.assertFalse(body["data"]["authenticated"])
            release.set()
            worker.join(timeout=3)
        self.assertFalse(worker.is_alive())
        status, _, body = response["value"]
        self.assertEqual(409, status)
        self.assertEqual("session_changed", body["error"]["code"])
        self.assertEqual(set(), session["repositories"])
        self.assertIsNone(session["token"])

    def test_saved_draft_merges_without_overwriting_client_id_or_unrelated_fields(self):
        self.prefs.write_text(json.dumps({
            "github_app_client_id": "synthetic-public-client-id",
            "unrelated_setting": {"keep": True},
            "desktop_pr_workflow": {"repository": "old-local-value", "title": "before"},
        }), encoding="utf-8")
        self.open_page()
        status, _, body = self.post("preferences/save", {"draft": {
            "repository": "synthetic-owner/synthetic-repo", "base_branch": "main",
            "source_branch": "feature", "title": "Synthetic title", "body": "Synthetic body",
            "reviewers": ["synthetic-reviewer"],
        }})
        self.assertEqual(200, status)
        stored = preferences_store.read_preferences(self.prefs)
        self.assertEqual("synthetic-public-client-id", stored["github_app_client_id"])
        self.assertEqual({"keep": True}, stored["unrelated_setting"])
        self.assertEqual("Synthetic title", stored["desktop_pr_workflow"]["title"])
        status, _, body = self.post("preferences/load")
        self.assertEqual(200, status)
        self.assertFalse(body["data"]["verified"])
        self.assertEqual("synthetic-owner/synthetic-repo", body["data"]["draft"]["repository"])

    def test_preferences_failure_never_replaces_malformed_existing_file(self):
        original = b'{"github_app_client_id":'
        self.prefs.write_bytes(original)
        self.open_page()
        status, _, body = self.post("preferences/save", {"draft": {"title": "new"}})
        self.assertEqual(400, status)
        self.assertEqual("preferences_malformed", body["error"]["code"])
        self.assertEqual(original, self.prefs.read_bytes())

    def test_runtime_log_allowlist_redacts_arbitrary_sentinels_and_rotates(self):
        logdir = Path(self.temp.name) / "rotation"
        logger = runtime_log.RuntimeLog(logdir, max_bytes=4096, rotations=2)
        sentinels = ("synthetic-secret-token-xyz", "synthetic-account-name",
                     "synthetic-private-repository", "synthetic-user-code")
        for _ in range(80):
            logger.write(stage=sentinels[0], outcome=sentinels[1], category=sentinels[2],
                         status=200, duration_ms=4)
        self.assertTrue(logger.available)
        text = "\n".join(path.read_text(encoding="utf-8") for path in logdir.glob("runtime.jsonl*"))
        for value in sentinels:
            self.assertNotIn(value, text)
        records = logger.read(100)
        self.assertLessEqual(len(records), 100)
        self.assertTrue(all(set(record) == {
            "timestamp", "correlation_id", "stage", "outcome", "category", "status", "duration_ms"
        } for record in records))
        if os.name != "nt":
            self.assertEqual(0o700, logdir.stat().st_mode & 0o777)
            self.assertEqual(0o600, logger.path.stat().st_mode & 0o777)

    def test_logging_failure_is_explicit_in_status(self):
        class Unavailable:
            available = False

            def write(self, **_):
                return False

            def read(self, _):
                return []

        self.open_page()
        self.service.logger = Unavailable()
        status, _, body = self.post("session/status")
        self.assertEqual(200, status)
        self.assertFalse(body["data"]["persistent_logging"])
        status, _, body = self.post("logs/read")
        self.assertEqual(200, status)
        self.assertFalse(body["data"]["persistent"])

    def test_backend_has_no_local_git_cli_or_legacy_routes(self):
        source = (Path(server.ROOT) / "server.py").read_text(encoding="utf-8")
        self.assertNotIn("import subprocess", source)
        self.assertNotIn("def git(", source)
        self.assertNotIn("desktop_action", source)
        self.assertNotIn("tkinter", source)
        self.assertNotIn("bootstrap_code", source)
        self.open_page()
        status, _, body = self.post("../context")
        self.assertEqual(404, status)
        self.assertEqual("not_found", body["error"]["code"])

    def test_launcher_browser_openers_are_simulated_and_failures_are_reported(self):
        with patch.object(launch_web, "is_wsl", return_value=False), \
                patch.object(launch_web.webbrowser, "open", return_value=False):
            self.assertFalse(launch_web.open_browser("http://127.0.0.1:12345/"))

        with patch.object(launch_web, "is_wsl", return_value=True), \
                patch.object(launch_web.shutil, "which", side_effect=lambda name: "/mock/wslview" if name == "wslview" else None), \
                patch.object(launch_web.subprocess, "run", return_value=SimpleNamespace(returncode=1)):
            self.assertFalse(launch_web.open_browser("http://127.0.0.1:12345/"))

        with patch.object(launch_web, "is_wsl", return_value=True), \
                patch.object(launch_web.shutil, "which", side_effect=lambda name: "/mock/cmd.exe" if name == "cmd.exe" else None), \
                patch.object(launch_web.subprocess, "run", return_value=SimpleNamespace(returncode=0)) as opener:
            self.assertTrue(launch_web.open_browser("http://127.0.0.1:12345/"))
            self.assertEqual("/mock/cmd.exe", opener.call_args.args[0][0])

        adapter = (Path(server.ROOT).parent / "start-desktop.cmd").read_text(encoding="utf-8")
        self.assertIn("desktop_gui.py", adapter)
        self.assertNotIn("launch_web.py", adapter)


if __name__ == "__main__":
    unittest.main()
