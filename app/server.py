#!/usr/bin/env python3
"""Loopback-only local web service for remote GitHub pull-request workflows."""

from __future__ import annotations

import http.cookies
import json
import re
import secrets
import threading
import time
import uuid
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path

import credential_store
import github_api
import preferences_store
import runtime_log
import runtime_paths


ROOT = Path(__file__).resolve().parent
PREFERENCES = preferences_store.install_path(__file__)
SESSION_COOKIE = "prtool_session"
MAX_REQUEST_BYTES = 256 * 1024
MAX_LOG_RECORDS = 100
API_PREFIX = "/api/v1/"
REFRESH_WINDOW_SECONDS = 60
STATIC_FILES = {"/": ("index.html", "text/html; charset=utf-8"),
                "/app.js": ("app.js", "text/javascript; charset=utf-8")}


class ToolError(Exception):
    def __init__(self, code, message, status=400):
        super().__init__(message)
        self.code = code
        self.status = status


def _request_object(pairs):
    value = {}
    for key, item in pairs:
        if key in value:
            raise ValueError("duplicate key")
        value[key] = item
    return value


def _reject_json_constant(_value):
    raise ValueError("non-standard JSON constant")


def _validate_browser_fields(value, action, root=True):
    if isinstance(value, dict):
        for key, item in value.items():
            normalized = re.sub(r"[^a-z0-9]", "", key.lower())
            if normalized in {"clientid", "githubappclientid", "usercode", "devicecode",
                              "bootstrapcode"}:
                raise ToolError("credential_not_allowed", "Authorization values must stay in the local service.")
            _validate_browser_fields(item, action, root=False)
    elif isinstance(value, list):
        for item in value:
            _validate_browser_fields(item, action, root=False)


def _session():
    return {
        "id": secrets.token_urlsafe(32),
        "csrf": secrets.token_urlsafe(32),
        "token": None,
        "login": None,
        "generation": 0,
        "pending": None,
        "auth_expected_revision": None,
        "state": "signed_out",
        "reauth_reason": None,
        "repositories": set(),
        "branches": {},
        "reviewers": {},
        "comparison": None,
        "inspection": None,
        "consumed_inspections": set(),
        "create_results": {},
    }


def _clear_account(session, increment=True):
    session["token"] = None
    session["login"] = None
    session["pending"] = None
    session["auth_expected_revision"] = None
    session["state"] = "signed_out"
    session["reauth_reason"] = None
    session["repositories"].clear()
    session["branches"].clear()
    session["reviewers"].clear()
    session["comparison"] = None
    session["inspection"] = None
    session["consumed_inspections"].clear()
    session["create_results"].clear()
    if increment:
        session["generation"] += 1


class LocalService(ThreadingHTTPServer):
    """One process-local browser session plus one stored GitHub account."""

    allow_reuse_address = False
    daemon_threads = True
    block_on_close = False

    def __init__(self, address=("127.0.0.1", 0), *, preferences_path=None, logger=None,
                 on_stop=None, runtime_root_path=None, credential_path=None,
                 log_directory=None):
        if address[0] != "127.0.0.1":
            raise ValueError("The local service must bind to IPv4 loopback.")
        self.preferences_path = Path(preferences_path or PREFERENCES)
        if credential_path is not None:
            self.credential_path = Path(credential_path).absolute()
        else:
            self.credential_path = runtime_paths.credential_path(
                runtime_root_path=runtime_root_path)
        if logger is not None:
            self.logger = logger
        else:
            try:
                directory = (Path(log_directory).absolute() if log_directory is not None
                             else runtime_paths.logs_directory(runtime_root_path=runtime_root_path))
            except runtime_paths.RuntimePathsError:
                directory = None
            self.logger = runtime_log.RuntimeLog(directory)
        self.expected_origin = None
        self.session = None
        self.operation_lock = threading.RLock()
        self.request_condition = threading.Condition()
        self.active_requests = 0
        self.on_stop = on_stop
        self.write_in_flight = False
        super().__init__(address, ServiceHandler)
        self.expected_origin = f"http://127.0.0.1:{self.server_port}"
        if self.on_stop is None:
            self.on_stop = self.shutdown

    def process_request_thread(self, request, client_address):
        with self.request_condition:
            self.active_requests += 1
        try:
            super().process_request_thread(request, client_address)
        finally:
            with self.request_condition:
                self.active_requests -= 1
                self.request_condition.notify_all()

    def wait_for_requests(self, timeout=30):
        deadline = time.monotonic() + max(0, timeout)
        with self.request_condition:
            while self.active_requests:
                remaining = deadline - time.monotonic()
                if remaining <= 0:
                    return False
                self.request_condition.wait(remaining)
            return True

    def log_event(self, stage, outcome, category="none", status=None, duration_ms=None):
        try:
            return self.logger.write(stage=stage, outcome=outcome, category=category,
                                     status=status, duration_ms=duration_ms)
        except Exception:
            return False


class ServiceHandler(BaseHTTPRequestHandler):
    server: LocalService

    def setup(self):
        super().setup()
        self.connection.settimeout(10)

    def log_message(self, *_):
        # HTTP request lines may contain private query data; never log them.
        return

    def log_error(self, *_):
        return

    def _peer_is_loopback(self):
        return self.client_address[0] == "127.0.0.1"

    def _host_ok(self):
        hosts = self.headers.get_all("Host", [])
        return (len(hosts) == 1
                and hosts[0] == self.server.expected_origin[len("http://"):])

    def _origin_ok(self):
        if not self._peer_is_loopback():
            return False
        if not self._host_ok():
            return False
        origins = self.headers.get_all("Origin", [])
        if len(origins) != 1 or origins[0] != self.server.expected_origin:
            return False
        fetch_sites = self.headers.get_all("Sec-Fetch-Site", [])
        if len(fetch_sites) > 1 or fetch_sites and fetch_sites[0] != "same-origin":
            return False
        if any(self.headers.get(name) for name in ("Forwarded", "X-Forwarded-Host", "X-Original-Host")):
            return False
        return True

    def _headers(self, mime):
        self.send_header("Content-Type", mime)
        self.send_header("Cache-Control", "no-store")
        self.send_header("Pragma", "no-cache")
        self.send_header("X-Content-Type-Options", "nosniff")
        self.send_header("Referrer-Policy", "no-referrer")
        self.send_header("X-Frame-Options", "DENY")
        self.send_header(
            "Content-Security-Policy",
            "default-src 'self'; script-src 'self'; connect-src 'self'; "
            "style-src 'self' 'unsafe-inline'; img-src 'self' data:; "
            "object-src 'none'; frame-ancestors 'none'; base-uri 'none'; form-action 'self'",
        )

    def _respond(self, status, value, *, mime="application/json; charset=utf-8", extra_headers=()):
        raw = value if isinstance(value, bytes) else json.dumps(
            value, ensure_ascii=False, separators=(",", ":"), allow_nan=False
        ).encode("utf-8")
        self.send_response(status)
        self._headers(mime)
        self.send_header("Content-Length", str(len(raw)))
        for key, val in extra_headers:
            self.send_header(key, val)
        self.end_headers()
        try:
            self.wfile.write(raw)
        except (BrokenPipeError, ConnectionResetError, OSError):
            pass

    def _error(self, status, code, message, request_id=None):
        request_id = request_id or uuid.uuid4().hex
        self._respond(status, {"ok": False, "error": {
            "code": code, "message": message, "request_id": request_id,
        }})

    def do_OPTIONS(self):
        self._error(405, "method_not_allowed", "Use a same-origin JSON POST request.")

    def do_GET(self):
        if not self._peer_is_loopback() or not self._host_ok():
            return self._error(403, "invalid_origin", "Open the local tool page from its displayed address.")
        if self.path == "/":
            with self.server.operation_lock:
                created = self.server.session is None
                if created:
                    self.server.session = _session()
                session = self.server.session
            try:
                content = (ROOT / "index.html").read_bytes()
            except OSError:
                return self._error(500, "asset_unavailable", "The local application file is unavailable.")
            headers = ()
            if created:
                headers = (("Set-Cookie", f"{SESSION_COOKIE}={session['id']}; Path=/; HttpOnly; SameSite=Strict"),)
            return self._respond(200, content, mime="text/html; charset=utf-8",
                                 extra_headers=headers)
        entry = STATIC_FILES.get(self.path)
        if entry is None:
            return self._error(404, "not_found", "Not found.")
        name, mime = entry
        try:
            content = (ROOT / name).read_bytes()
        except OSError:
            return self._error(500, "asset_unavailable", "The local application file is unavailable.")
        self._respond(200, content, mime=mime)

    def _read_json(self):
        if self.headers.get_all("X-PRTool-Request", []) != ["1"]:
            raise ToolError("request_header_required", "The request was not made by this application.", 403)
        content_types = self.headers.get_all("Content-Type", [])
        if len(content_types) != 1:
            raise ToolError("invalid_content_type", "Send a JSON request.")
        content_type = content_types[0].split(";", 1)[0].strip().lower()
        if content_type != "application/json":
            raise ToolError("invalid_content_type", "Send a JSON request.")
        try:
            lengths = self.headers.get_all("Content-Length", [])
            if len(lengths) != 1:
                raise ValueError
            length = int(lengths[0])
        except (TypeError, ValueError):
            raise ToolError("invalid_request", "The request body is invalid.") from None
        if not 0 < length <= MAX_REQUEST_BYTES:
            raise ToolError("invalid_request", "The request body is empty or too large.")
        raw = self.rfile.read(length)
        if len(raw) != length:
            raise ToolError("invalid_request", "The request body is incomplete.")
        try:
            data = json.loads(raw.decode("utf-8", "strict"), object_pairs_hook=_request_object,
                              parse_constant=_reject_json_constant)
        except (UnicodeError, ValueError, RecursionError):
            raise ToolError("invalid_request", "The request must contain valid JSON.") from None
        if not isinstance(data, dict):
            raise ToolError("invalid_request", "The request must be a JSON object.")
        return data

    def _cookie_session(self):
        cookie = http.cookies.SimpleCookie()
        try:
            cookies = self.headers.get_all("Cookie", [])
            if len(cookies) > 1:
                return None
            cookie.load(cookies[0] if cookies else "")
            value = cookie.get(SESSION_COOKIE)
        except (http.cookies.CookieError, TypeError):
            return None
        if value is None or self.server.session is None:
            return None
        if not secrets.compare_digest(value.value, self.server.session["id"]):
            return None
        return self.server.session

    def _require_session(self, *, require_csrf):
        session = self._cookie_session()
        if session is None:
            raise ToolError("session_required", "Reload the local page to connect this browser.", 401)
        if require_csrf:
            csrf_values = self.headers.get_all("X-PRTool-CSRF", [])
            supplied = csrf_values[0] if len(csrf_values) == 1 else ""
            if not supplied or not secrets.compare_digest(supplied, session["csrf"]):
                raise ToolError("csrf_rejected", "Refresh the local page and try again.", 403)
        return session

    def _require_account(self, session):
        if not session["token"] or not session["login"]:
            raise ToolError("github_auth_required", "Sign in to GitHub before using this action.", 401)
        return github_api.GitHubAPI(session["token"])

    def _delete_credential_quietly(self):
        try:
            credential_store.delete(self.server.credential_path)
        except credential_store.CredentialError:
            pass

    def do_POST(self):
        request_id = uuid.uuid4().hex
        started = time.monotonic()
        stage = "request"
        try:
            if not self._origin_ok():
                raise ToolError("invalid_origin", "This request must come from the local application.", 403)
            data = self._read_json()
            if not self.path.startswith(API_PREFIX):
                raise ToolError("not_found", "Not found.", 404)
            action = self.path[len(API_PREFIX):]
            try:
                preferences_store._reject_secret_fields(data)
            except preferences_store.PreferencesError:
                raise ToolError("credential_not_allowed", "Authorization values must stay in the local service.")
            _validate_browser_fields(data, action)
            stage = action if action in {
                "session/status", "auth/device/start", "auth/device/poll",
                "auth/device/cancel", "session/logout", "repositories/list",
                "repositories/branches", "comparison/run", "comparison/file",
                "reviewers/search", "preferences/load", "preferences/save",
                "pull-requests/inspect", "pull-requests/create", "logs/read", "service/stop",
            } else "unknown"
            session = self._require_session(require_csrf=action != "session/status")
            generation = session["generation"]
            if action in ("session/status", "auth/device/start", "auth/device/poll",
                          "auth/device/cancel", "session/logout"):
                with self.server.operation_lock:
                    result = self._dispatch(action, data, session)
            else:
                result = self._dispatch(action, data, session)
            with self.server.operation_lock:
                if action in {
                    "repositories/list", "repositories/branches", "comparison/run",
                    "comparison/file", "reviewers/search", "pull-requests/inspect",
                } and generation != session["generation"]:
                    session["repositories"].clear()
                    session["branches"].clear()
                    session["reviewers"].clear()
                    session["comparison"] = None
                    session["inspection"] = None
                    raise ToolError("session_changed", "The signed-in account changed. Reload the current selection.", 409)
                self._respond(200, {"ok": True, "data": result})
            self.server.log_event(stage, "ok", status=200, duration_ms=int((time.monotonic() - started) * 1000))
        except ToolError as error:
            if error.code == "github_auth_failed":
                session = self._cookie_session()
                if session is not None:
                    _clear_account(session)
                    self._delete_credential_quietly()
            message = str(error)
            self._error(error.status, error.code, message, request_id)
            self.server.log_event(stage, "error", error.code, error.status,
                                  int((time.monotonic() - started) * 1000))
        except preferences_store.PreferencesError as error:
            self._error(400, error.code, str(error), request_id)
            self.server.log_event(stage, "error", error.code, 400,
                                  int((time.monotonic() - started) * 1000))
        except github_api.APIError as error:
            if error.code == "github_auth_failed":
                session = self._cookie_session()
                if session is not None:
                    _clear_account(session)
                    self._delete_credential_quietly()
            self._error(error.status, error.code, str(error), request_id)
            self.server.log_event(stage, "error", error.code, error.status,
                                  int((time.monotonic() - started) * 1000))
        except Exception:
            self._error(500, "internal_error", "The request could not be completed. Check the sanitized runtime log.", request_id)
            self.server.log_event(stage, "error", "internal_error", 500,
                                  int((time.monotonic() - started) * 1000))

    # -- session status and credential restore ---------------------------

    def _status_payload(self, session):
        return {
            "state": session.get("state", "signed_out"),
            "authenticated": bool(session.get("token") and session.get("login")),
            "account": session.get("login"),
            "generation": session.get("generation", 0),
            "csrf": session.get("csrf"),
            "reauth_reason": session.get("reauth_reason"),
            "persistent_logging": bool(getattr(self.server.logger, "available", False)),
        }

    def _status(self, session):
        if session.get("token") and session.get("login"):
            session["state"] = "authenticated"
            return self._status_payload(session)
        try:
            credential = credential_store.read(self.server.credential_path)
        except credential_store.CredentialError as error:
            return self._restore_read_error(session, error)
        return self._restore_credential(session, credential)

    def _restore_read_error(self, session, error):
        if error.code == "credential_missing":
            session["state"] = "signed_out"
            session["reauth_reason"] = None
            return self._status_payload(session)
        if error.code in ("credential_corrupt", "credential_incompatible"):
            try:
                credential_store.delete(self.server.credential_path)
            except credential_store.CredentialError:
                session["state"] = "storage_error"
                session["reauth_reason"] = "credential_delete_failed"
                return self._status_payload(session)
            session["state"] = "reauth_required"
            session["reauth_reason"] = error.code
            return self._status_payload(session)
        session["state"] = "storage_error"
        session["reauth_reason"] = error.code
        return self._status_payload(session)

    def _refresh_is_usable(self, credential):
        if not credential.get("refresh_token"):
            return False
        return not credential_store.timestamp_is_past(credential.get("refresh_token_expires_at"))

    def _refresh_credential_if_needed(self, session, credential):
        if not (credential_store.timestamp_within(
                    credential.get("access_token_expires_at"), REFRESH_WINDOW_SECONDS)
                and self._refresh_is_usable(credential)):
            return credential, None
        try:
            client_id = preferences_store.get_client_id(self.server.preferences_path)
        except preferences_store.PreferencesError:
            raise credential_store.CredentialError("reauth_required", reason="refresh_unavailable") from None
        try:
            refreshed = github_api.refresh_token(client_id, credential["refresh_token"])
        except github_api.APIError:
            self._delete_credential_quietly()
            raise credential_store.CredentialError("reauth_required", reason="refresh_rejected") from None
        try:
            login = github_api.verify_identity(refreshed["access_token"])
        except github_api.APIError as error:
            if error.code == "github_auth_failed":
                self._delete_credential_quietly()
                raise credential_store.CredentialError("reauth_required", reason="revoked") from None
            raise credential_store.CredentialError("verification_unavailable") from None
        if login.lower() != credential["account_login"].lower():
            self._delete_credential_quietly()
            raise credential_store.CredentialError("reauth_required", reason="identity_mismatch")
        replacement = refreshed.get("refresh_token")
        if replacement is None and self._refresh_is_usable(credential):
            replacement = credential["refresh_token"]
            refresh_expiry = credential.get("refresh_token_expires_at")
        else:
            refresh_expiry = (credential_store.future_timestamp(refreshed["refresh_token_expires_in"])
                              if refreshed.get("refresh_token_expires_in") is not None else None)
        access_expiry = (credential_store.future_timestamp(refreshed["expires_in"])
                         if refreshed.get("expires_in") is not None else None)
        candidate = credential_store.make_credential(
            login, refreshed["access_token"],
            token_type=refreshed.get("token_type"),
            scope=refreshed.get("scope"),
            access_token_expires_at=access_expiry,
            refresh_token=replacement,
            refresh_token_expires_at=refresh_expiry,
        )
        try:
            saved = credential_store.save(self.server.credential_path, candidate,
                                          expected_revision=credential["revision"])
        except credential_store.CredentialError:
            self._delete_credential_quietly()
            raise credential_store.CredentialError("reauth_required", reason="refresh_persist_failed") from None
        return saved, login

    def _activate_verified_credential(self, session, credential, verified_login=None):
        if verified_login is None:
            try:
                login = github_api.verify_identity(credential["access_token"])
            except github_api.APIError as error:
                if error.code == "github_auth_failed":
                    self._delete_credential_quietly()
                    raise credential_store.CredentialError("reauth_required", reason="revoked") from None
                raise credential_store.CredentialError("verification_unavailable") from None
        else:
            login = verified_login
        if login.lower() != credential["account_login"].lower():
            self._delete_credential_quietly()
            raise credential_store.CredentialError("reauth_required", reason="identity_mismatch")
        session["token"] = credential["access_token"]
        session["login"] = login
        session["state"] = "authenticated"
        session["reauth_reason"] = None
        session["generation"] += 1

    def _restore_credential(self, session, credential):
        try:
            credential, verified_login = self._refresh_credential_if_needed(session, credential)
            self._activate_verified_credential(session, credential, verified_login)
        except credential_store.CredentialError as error:
            if error.code == "verification_unavailable":
                session["state"] = "verification_unavailable"
                session["reauth_reason"] = None
            elif error.code == "reauth_required":
                session["state"] = "reauth_required"
                session["reauth_reason"] = error.reason or "reauth_required"
            else:
                session["state"] = "storage_error"
                session["reauth_reason"] = error.code
        return self._status_payload(session)

    # -- credential helpers for authorization flows ----------------------

    def _credential_revision_or_none(self):
        try:
            return credential_store.read(self.server.credential_path)["revision"]
        except credential_store.CredentialError as error:
            if error.code == "credential_missing":
                return None
            if error.code in ("credential_corrupt", "credential_incompatible"):
                credential_store.delete(self.server.credential_path)
                return None
            raise

    def _credential_from_authorization(self, result, login):
        access_expiry = (credential_store.future_timestamp(result["expires_in"])
                         if result.get("expires_in") is not None else None)
        refresh_expiry = (credential_store.future_timestamp(result["refresh_token_expires_in"])
                          if result.get("refresh_token_expires_in") is not None else None)
        return credential_store.make_credential(
            login, result["access_token"],
            token_type=result.get("token_type"),
            scope=result.get("scope"),
            access_token_expires_at=access_expiry,
            refresh_token=result.get("refresh_token"),
            refresh_token_expires_at=refresh_expiry,
        )

    # -- dispatch --------------------------------------------------------

    def _dispatch(self, action, data, session):
        if action == "session/status":
            return self._status(session)
        if action == "auth/device/start":
            switch = data.get("switch", False)
            if type(switch) is not bool:
                raise ToolError("invalid_request", "The sign-in request is invalid.")
            if switch:
                try:
                    revision = self._credential_revision_or_none()
                    credential_store.delete(self.server.credential_path, expected_revision=revision)
                except credential_store.CredentialError:
                    raise ToolError("credential_delete_failed", "The previous local authorization could not be deleted. Restart the local service and try again.", 500)
                _clear_account(session)
                expected_revision = None
            else:
                _clear_account(session)
                try:
                    expected_revision = self._credential_revision_or_none()
                except credential_store.CredentialError as error:
                    raise ToolError(error.code, str(error), 500)
            try:
                client_id = preferences_store.get_client_id(self.server.preferences_path)
                pending = github_api.begin_device_flow(client_id)
            except preferences_store.PreferencesError:
                raise
            session["pending"] = {
                "device_code": pending["device_code"], "client_id": client_id,
                "interval": pending["interval"], "expires": time.monotonic() + pending["expires_in"],
                "next_poll_at": time.monotonic() + pending["interval"],
            }
            session["auth_expected_revision"] = expected_revision
            return {"user_code": pending["user_code"], "verification_uri": pending["verification_uri"],
                    "expires_in": pending["expires_in"], "interval": pending["interval"],
                    "generation": session["generation"]}
        if action == "auth/device/poll":
            pending = session["pending"]
            if pending is None or time.monotonic() >= pending["expires"]:
                session["pending"] = None
                raise ToolError("github_auth_expired", "The GitHub device code expired. Start sign-in again.")
            if time.monotonic() < pending.get("next_poll_at", 0):
                return {"state": "pending", "interval": pending["interval"]}
            try:
                result = github_api.poll_device_flow(pending["client_id"], pending["device_code"], pending["interval"])
            except github_api.APIError as error:
                if error.code in ("github_auth_denied", "github_auth_expired", "github_auth_failed"):
                    session["pending"] = None
                raise
            pending["interval"] = result.get("interval", pending["interval"])
            if result["state"] == "pending":
                pending["next_poll_at"] = time.monotonic() + pending["interval"]
                return {"state": "pending", "interval": pending["interval"]}
            try:
                login = github_api.verify_identity(result["access_token"])
            except github_api.APIError:
                session["pending"] = None
                raise
            try:
                candidate = self._credential_from_authorization(result, login)
                saved = credential_store.save(
                    self.server.credential_path, candidate,
                    expected_revision=session.get("auth_expected_revision"))
            except credential_store.CredentialError as error:
                session["pending"] = None
                session["token"] = None
                session["login"] = None
                session["auth_expected_revision"] = None
                raise ToolError(error.code, str(error), 500)
            session["token"] = saved["access_token"]
            session["login"] = login
            session["pending"] = None
            session["auth_expected_revision"] = None
            session["generation"] += 1
            session["state"] = "authenticated"
            session["reauth_reason"] = None
            session["repositories"].clear()
            session["branches"].clear()
            session["reviewers"].clear()
            session["comparison"] = None
            session["inspection"] = None
            session["consumed_inspections"].clear()
            session["create_results"].clear()
            return {"state": "authorized", "account": login, "generation": session["generation"]}
        if action == "auth/device/cancel":
            session["pending"] = None
            session["auth_expected_revision"] = None
            return {"cancelled": True}
        if action == "session/logout":
            try:
                revision = credential_store.read(self.server.credential_path)["revision"]
            except credential_store.CredentialError:
                revision = None
            _clear_account(session)
            try:
                credential_store.delete(self.server.credential_path, expected_revision=revision)
            except credential_store.CredentialError:
                raise ToolError("credential_delete_failed", "The local GitHub authorization could not be deleted. Restarting may still find it.", 500)
            return {"authenticated": False, "generation": session["generation"]}
        if action == "repositories/list":
            api = self._require_account(session)
            result = api.repositories(data.get("page", 1))
            session["repositories"].update(item["full_name"] for item in result["repositories"])
            return result
        if action == "repositories/branches":
            api = self._require_account(session)
            repository = data.get("repository")
            self._require_repository(session, repository)
            if session["comparison"] and session["comparison"]["repository"] != repository:
                session["comparison"] = None
                session["inspection"] = None
                session["consumed_inspections"].clear()
                session["create_results"].clear()
            result = api.branches(repository, data.get("page", 1))
            session["branches"].setdefault(repository, set()).update(x["name"] for x in result["branches"])
            return result
        if action == "comparison/run":
            api = self._require_account(session)
            repository, base, source = data.get("repository"), data.get("base"), data.get("source")
            self._require_pair(session, repository, base, source)
            session["comparison"] = None
            session["inspection"] = None
            session["consumed_inspections"].clear()
            session["create_results"].clear()
            result = api.compare(repository, base, source)
            revision = secrets.token_urlsafe(24)
            session["comparison"] = {
                "revision": revision, "generation": session["generation"],
                "repository": repository, "base": base, "source": source,
                "base_sha": result["base_sha"], "source_sha": result["source_sha"],
                "ahead_by": result.get("ahead_by"), "complete": result["complete"],
                "files": [x["filename"] for x in result["files"]],
            }
            session["inspection"] = None
            result["revision"] = revision
            result["default_title"] = github_api.build_default_title(
                result.get("commits", []), base, source)
            result["default_body"] = github_api.build_default_body(
                result.get("commits", []), result.get("files", []), base, source,
                result.get("base_sha", ""), result.get("source_sha", ""),
                truncated=not result.get("complete", False))
            return result
        if action == "comparison/file":
            api = self._require_account(session)
            comparison = self._require_comparison(session, data.get("revision"))
            filename = data.get("file")
            if filename not in comparison["files"]:
                raise ToolError("invalid_file", "Select a file from the current remote comparison.")
            result = api.compare(comparison["repository"], comparison["base"], comparison["source"])
            item = next((f for f in result["files"] if f["filename"] == filename), None)
            if item is None:
                raise ToolError("file_unavailable", "The file is no longer in the current comparison.")
            if item["patch_status"] != "available":
                message = ("The remote patch is too large to display safely." if item["patch_status"] == "oversized"
                           else "The remote patch is unavailable or incomplete.")
                raise ToolError("patch_unavailable", message)
            return {"revision": comparison["revision"], "file": item}
        if action == "reviewers/search":
            self._require_repository(session, data.get("repository"))
            result = self._require_account(session).reviewers(
                data.get("repository"), data.get("query"), data.get("cursor"))
            session["reviewers"].setdefault(data["repository"], set()).update(
                item["login"] for item in result["reviewers"])
            return result
        if action == "preferences/load":
            stored = preferences_store.read_preferences(self.server.preferences_path)
            draft = stored.get("desktop_pr_workflow", {})
            if not isinstance(draft, dict):
                raise ToolError("preferences_invalid", "The saved draft is invalid.")
            return {"draft": draft, "verified": False}
        if action == "preferences/save":
            draft = data.get("draft")
            if not isinstance(draft, dict):
                raise ToolError("invalid_request", "The saved draft must be a JSON object.")
            allowed = {"repository", "base_branch", "source_branch", "title", "body", "reviewers"}
            if set(draft) - allowed:
                raise ToolError("invalid_request", "The saved draft contains unsupported fields.")
            if (any(not isinstance(draft.get(key, ""), str) or len(draft.get(key, "")) > maximum
                    for key, maximum in (("repository", 200), ("base_branch", 255),
                                         ("source_branch", 255), ("title", 256), ("body", 60000)))
                    or not isinstance(draft.get("reviewers", []), list)
                    or len(draft.get("reviewers", [])) > 50
                    or any(not isinstance(login, str) or len(login) > 39
                           for login in draft.get("reviewers", []))):
                raise ToolError("invalid_request", "The saved draft contains invalid values.")
            try:
                preferences_store.save_preferences({"desktop_pr_workflow": draft}, self.server.preferences_path)
                saved = preferences_store.read_preferences(self.server.preferences_path)
            except preferences_store.PreferencesError:
                raise
            return {"draft": saved.get("desktop_pr_workflow", {}), "verified": False}
        if action == "pull-requests/inspect":
            api = self._require_account(session)
            comparison = self._require_comparison(session, data.get("revision"), require_complete=True)
            self._assert_selection(comparison, data)
            session["inspection"] = None
            result = api.inspect(comparison["repository"], comparison["base"], comparison["source"])
            inspect_revision = secrets.token_urlsafe(24)
            session["inspection"] = {
                "revision": inspect_revision, "comparison_revision": comparison["revision"],
                "generation": session["generation"], "exists": result["exists"],
            }
            return {**result, "revision": inspect_revision, "comparison_revision": comparison["revision"]}
        if action == "pull-requests/create":
            return self._create(data, session)
        if action == "logs/read":
            records = self.server.logger.read(MAX_LOG_RECORDS)
            return {"records": records, "persistent": bool(getattr(self.server.logger, "available", False))}
        if action == "service/stop":
            if data.get("confirm") is not True:
                raise ToolError("confirmation_required", "Confirm that you want to stop the local service.")
            if self.server.on_stop:
                threading.Thread(target=self.server.on_stop, daemon=True).start()
            return {"stopping": True}
        raise ToolError("not_found", "Not found.", 404)

    @staticmethod
    def _require_repository(session, repository):
        if not isinstance(repository, str) or repository not in session["repositories"]:
            raise ToolError("repository_unverified", "Reload repositories for the signed-in account before continuing.")

    @classmethod
    def _require_pair(cls, session, repository, base, source):
        cls._require_repository(session, repository)
        known = session["branches"].get(repository, set())
        if (not isinstance(base, str) or not isinstance(source, str) or base == source
                or base not in known or source not in known):
            raise ToolError("branch_unverified", "Reload remote branches and select distinct base and source branches.")

    @staticmethod
    def _require_comparison(session, revision, require_complete=False):
        comparison = session["comparison"]
        if (comparison is None or not isinstance(revision, str)
                or not secrets.compare_digest(comparison["revision"], revision)
                or comparison["generation"] != session["generation"]):
            raise ToolError("comparison_stale", "Run a fresh remote comparison before continuing.")
        if require_complete and not comparison["complete"]:
            raise ToolError("comparison_incomplete", "The remote comparison is incomplete; pull request actions are disabled.")
        return comparison

    def _create(self, data, session):
        if data.get("confirmed") is not True:
            raise ToolError("confirmation_required", "Review and confirm the pull request details before creating.")
        request_key = data.get("attempt_id")
        if not isinstance(request_key, str) or not re.fullmatch(r"[A-Za-z0-9_-]{16,128}", request_key):
            raise ToolError("invalid_attempt", "The create attempt is invalid.")
        with self.server.operation_lock:
            if request_key in session["create_results"]:
                return session["create_results"][request_key]
            comparison = self._require_comparison(session, data.get("comparison_revision"), require_complete=True)
            self._assert_selection(comparison, data)
            inspection = session["inspection"]
            inspect_revision = data.get("inspection_revision")
            if (inspection is None or not isinstance(inspect_revision, str)
                    or not secrets.compare_digest(inspection["revision"], inspect_revision)
                    or inspection["comparison_revision"] != comparison["revision"]
                    or inspection["generation"] != session["generation"] or inspection["exists"]):
                raise ToolError("inspection_required", "Inspect this current comparison and resolve any existing pull request first.")
            if type(comparison.get("ahead_by")) is not int or comparison["ahead_by"] <= 0:
                raise ToolError("no_changes", "The source branch has no new commits to include in a pull request.")
            title, body = data.get("title"), data.get("body")
            if github_api.contains_secret(title) or github_api.contains_secret(body):
                raise ToolError("content_contains_secret", "Remove credential-like content from the title and description.")
            reviewers = data.get("reviewers", [])
            if (not isinstance(reviewers, list) or len(reviewers) > 50
                    or any(not isinstance(login, str) or login not in
                           session["reviewers"].get(comparison["repository"], set()) for login in reviewers)):
                raise ToolError("reviewers_unverified", "Search assignable reviewers for this repository before creating.")
            api = self._require_account(session)
            for login in reviewers:
                fresh = api.reviewers(comparison["repository"], login)
                if login not in {item["login"] for item in fresh.get("reviewers", [])}:
                    raise ToolError("reviewer_validation_failed", "Re-validate the reviewer for the current repository.")
            matching = api.inspect(comparison["repository"], comparison["base"], comparison["source"])
            if matching.get("exists"):
                session["inspection"] = None
                return {"created": False, "existing": matching.get("pull_request")}
            consume_key = (comparison["revision"], inspection["revision"])
            if consume_key in session["consumed_inspections"]:
                return {"created": False, "uncertain": True,
                        "message": "This create attempt was already consumed. Inspect GitHub before deciding whether to retry."}
            session["consumed_inspections"].add(consume_key)
            try:
                result = api.create(
                    comparison["repository"], comparison["base"], comparison["source"],
                    title, body, reviewers, comparison["base_sha"], comparison["source_sha"],
                    on_write_start=lambda: setattr(self.server, "write_in_flight", True),
                    on_write_end=lambda: setattr(self.server, "write_in_flight", False),
                )
            except github_api.APIError as error:
                if error.code == "github_write_uncertain":
                    session["create_results"][request_key] = {
                        "created": False, "uncertain": True,
                        "message": "GitHub did not confirm the result. Inspect GitHub before deciding whether to retry.",
                    }
                raise
            session["create_results"][request_key] = result
            if result.get("reviewers", {}).get("session_invalidated"):
                _clear_account(session)
            return result

    @staticmethod
    def _assert_selection(comparison, data):
        if (data.get("repository") != comparison["repository"]
                or data.get("base") != comparison["base"]
                or data.get("source") != comparison["source"]):
            raise ToolError("selection_changed", "The repository or branch selection changed. Compare and inspect again.")


def create_server(port=0, *, preferences_path=None, logger=None, on_stop=None,
                  runtime_root_path=None, credential_path=None, log_directory=None):
    return LocalService(("127.0.0.1", port), preferences_path=preferences_path,
                        logger=logger, on_stop=on_stop, runtime_root_path=runtime_root_path,
                        credential_path=credential_path, log_directory=log_directory)


def serve(port=0, *, preferences_path=None, logger=None, runtime_root_path=None,
          credential_path=None):
    service = create_server(port, preferences_path=preferences_path, logger=logger,
                            runtime_root_path=runtime_root_path, credential_path=credential_path)
    service.on_stop = service.shutdown
    print(f"GitHub PR Tool is ready at {service.expected_origin}/", flush=True)
    try:
        service.serve_forever(poll_interval=0.25)
    except KeyboardInterrupt:
        pass
    finally:
        service.wait_for_requests(30)
        service.session = None
        service.server_close()


if __name__ == "__main__":
    serve()
