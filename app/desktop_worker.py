#!/usr/bin/env python3
"""Line-oriented JSON IPC worker; GitHub credentials remain in this process."""

from __future__ import annotations

import json
import sys

from desktop_backend import (MAX_REQUEST_CHARS, MAX_RESPONSE_CHARS, DesktopBackend,
                             DesktopBackendError, encode_response)


def _bool_field(request, name, default=False):
    value = request.get(name, default)
    if type(value) is not bool:
        raise DesktopBackendError("invalid_request", "The desktop request has an invalid boolean option.")
    return value


def dispatch(backend, request):
    if not isinstance(request, dict) or not isinstance(request.get("action"), str):
        raise DesktopBackendError("invalid_request", "The desktop request is invalid.")
    action = request["action"]
    if action == "describe_repository":
        return backend.describe_repository(request.get("path", ""))
    if action == "connect_repository":
        return backend.connect_repository(request.get("path", ""), token=request.get("token"),
                                          expected_repository=request.get("expected_repository"),
                                          auto_saved=_bool_field(request, "auto_saved"))
    if action == "connect_saved_repository":
        return backend.connect_saved_repository(request.get("path", ""),
                                                expected_repository=request.get("expected_repository"))
    if action == "save_repository_credential":
        return backend.save_repository_credential()
    if action == "load_branches":
        return backend.load_branches()
    if action == "list_origin_branches":
        return backend.list_origin_branches()
    if action == "fetch_remote":
        return backend.fetch_remote(include_tags=_bool_field(request, "include_tags"))
    if action == "list_branch_tags":
        return backend.list_branch_tags(sync=_bool_field(request, "sync", True))
    if action == "reachable_tags":
        return backend.reachable_tags(request.get("sha"), request.get("query", ""))
    if action == "tag_branch_associations":
        scope = set(request) - {"action", "sha"}
        if scope not in ({"snapshot"}, {"run_id", "attempt"}) or any(request[key] is None for key in scope):
            raise DesktopBackendError("invalid_request", "Select a Tag snapshot or a loaded Workflow run.")
        return backend.tag_branch_associations(sha=request.get("sha"), **{key: request[key] for key in scope})
    if action == "list_workflow_tag_runs":
        reset = _bool_field(request, "reset")
        revalidate = _bool_field(request, "revalidate_tags")
        if revalidate and not reset:
            raise DesktopBackendError("invalid_request", "Tag revalidation requires a Workflow reset.")
        return backend.list_workflow_tag_runs(reset=reset, workflow_name=request.get("workflow_name"),
                                              revalidate_tags=revalidate)
    if action == "workflow_run_approvals":
        return backend.workflow_run_approvals(request.get("run_id"))
    if action == "workflow_run_jobs":
        return backend.workflow_run_jobs(request.get("run_id"))
    if action == "prepare_online_tag":
        return backend.prepare_online_tag(request.get("branch", ""))
    if action == "suggest_tag_name":
        return backend.suggest_tag_name(request.get("branch", ""))
    if action == "create_remote_tag":
        return backend.create_remote_tag(
            request.get("branch", ""), request.get("tag_name", ""),
            expected_sha=request.get("expected_sha"), confirmed=request.get("confirmed") is True)
    if action == "activity":
        return backend.activity()
    if action == "compare":
        return backend.compare(request.get("base"), request.get("source"))
    if action == "source_commit_detail":
        return backend.source_commit_detail(request.get("sha"))
    if action == "search_reviewers":
        return backend.search_reviewers(request.get("query", ""))
    if action == "load_settings":
        return backend.load_settings()
    if action == "save_settings":
        return backend.save_settings(request.get("draft"))
    if action == "remember_branch_selection":
        return backend.remember_branch_selection(request.get("base"), request.get("source"))
    if action == "remember_local_repository_path":
        return backend.remember_local_repository_path(request.get("path", ""))
    if action == "inspect":
        return backend.inspect(request.get("base"), request.get("source"))
    if action == "create":
        return backend.create(
            request.get("base"), request.get("source"),
            request.get("title"), request.get("body"), request.get("reviewers", []),
            confirmed=request.get("confirmed") is True,
        )
    if action == "release_repository":
        backend.release_repository()
        return {"released": True}
    if action == "sign_out":
        backend.sign_out()
        return {"signed_out": True}
    raise DesktopBackendError("not_found", "The requested desktop action is not available.")


def main():
    sys.stdin.reconfigure(encoding="utf-8", errors="strict", newline=None)
    sys.stdout.reconfigure(encoding="utf-8", errors="backslashreplace", newline="\n")
    backend = DesktopBackend()
    while line := sys.stdin.readline(MAX_REQUEST_CHARS + 1):
        if len(line) > MAX_REQUEST_CHARS:
            while line and not line.endswith("\n"):
                line = sys.stdin.readline(MAX_REQUEST_CHARS + 1)
            response = {"ok": False, "error": {
                "code": "request_too_large", "message": "The desktop request is too large."}}
        else:
            try:
                request = json.loads(line)
                data = dispatch(backend, request)
                response = {"ok": True, "data": data}
            except DesktopBackendError as error:
                response = {"ok": False, "error": {"code": error.code, "message": error.message}}
            except (ValueError, TypeError, RecursionError):
                response = {"ok": False, "error": {
                    "code": "invalid_request", "message": "The desktop request is invalid."}}
            except Exception:
                # Never forward a traceback, helper output, or raw exception to
                # the GUI protocol stream.
                response = {"ok": False, "error": {
                    "code": "internal_error", "message": "The desktop backend operation failed."}}
        try:
            encoded = encode_response(response)
            if len(encoded) > MAX_RESPONSE_CHARS:
                encoded = encode_response({"ok": False, "error": {
                    "code": "response_too_large", "message": "The desktop response is too large to display."}})
            sys.stdout.write(encoded)
            sys.stdout.flush()
        except (BrokenPipeError, OSError):
            backend.sign_out()
            return
    backend.sign_out()


if __name__ == "__main__":
    main()
