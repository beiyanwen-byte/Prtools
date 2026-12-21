"""Backend adapter for the native local-repository PR GUI.

Git supplies the credential through its configured HTTPS credential helper. The
credential is held in memory only and is never returned to the GUI or logged.
"""

from __future__ import annotations

import base64
import json
import os
import re
import stat
import subprocess
import tempfile
import uuid
from concurrent.futures import ThreadPoolExecutor
from datetime import datetime
from pathlib import Path
from urllib.parse import unquote, urlsplit
import xml.etree.ElementTree as ET

import github_api
import preferences_store
import repository_credentials


class DesktopBackendError(Exception):
    """Fixed, safe-to-display backend error."""

    def __init__(self, code, message):
        super().__init__(message)
        self.code = code
        self.message = message


_OWNER_RE = re.compile(r"[A-Za-z0-9_-]{1,39}")
_REPO_RE = re.compile(r"[A-Za-z0-9_.-]{1,100}")
_SCP_REMOTE_RE = re.compile(r"^(?:git@)?github\.com:([^/]+)/(.+)$", re.I)
COPILOT_REVIEWER_ALIAS = "copilot"
_GIT_ENV_TO_REMOVE = (
    "GIT_DIR", "GIT_WORK_TREE", "GIT_INDEX_FILE", "GIT_COMMON_DIR",
    "GIT_CONFIG", "GIT_CONFIG_PARAMETERS", "GIT_CONFIG_COUNT",
    "GIT_ASKPASS", "SSH_ASKPASS", "GIT_TRACE", "GIT_TRACE_SETUP",
    "GIT_TRACE_PACKET", "GIT_TRACE_CURL", "GIT_CURL_VERBOSE",
    "GIT_NAMESPACE", "GIT_OBJECT_DIRECTORY", "GIT_ALTERNATE_OBJECT_DIRECTORIES",
    "GIT_SHALLOW_FILE", "GIT_REPLACE_REF_BASE", "GIT_GRAFT_FILE",
)
MAX_RESPONSE_CHARS = 2_097_152
MAX_REQUEST_CHARS = 100_000
_HISTORY_MAX_TARGETS = 512
_HISTORY_MAX_BYTES = 8 * 1024 * 1024
_HEADS = "refs/remotes/origin"
_TAGS = "refs/remotes/origin-tags"
_SHA = re.compile(r"[0-9a-f]{40}")
_ZERO = "0" * 40
_REF_FORMAT = "--format=%(refname)%09%(objectname)%09%(symref)"
_LOCAL_ENV = {"GIT_NO_LAZY_FETCH": "1", "GIT_ALLOW_PROTOCOL": "",
              "GIT_NO_REPLACE_OBJECTS": "1"}
_SESSION_LOSS_CODES = frozenset({"repository_changed", "github_auth_failed", "github_auth_required"})


def _session_lost(error):
    return isinstance(error, DesktopBackendError) and error.code in _SESSION_LOSS_CODES


def encode_response(response):
    text = json.dumps(response, ensure_ascii=False, separators=(",", ":"))
    # Match the exact wire size even for unpaired surrogate escapes supplied
    # by a remote JSON response or an IPC caller.
    return re.sub(r"[\ud800-\udfff]", lambda match: f"\\u{ord(match[0]):04x}", text) + "\n"


def _response_fits(data):
    return len(encode_response({"ok": True, "data": data})) <= MAX_RESPONSE_CHARS


def _bounded_prefix(items, budget):
    result = []
    for item in items:
        budget -= len(json.dumps(item, ensure_ascii=False, separators=(",", ":"))) + 1
        if budget < 0:
            break
        result.append(item)
    return result


def _ref_name_valid(ref):
    # Git refname rules, not the narrower GitHub API input limits. Never use
    # replacement-decoded names as update-ref destinations.
    return (ref.startswith("refs/") and not ref.endswith(("/", "."))
            and not re.search(r"[\x00-\x20\x7f~^:?*\\\[\ufffd]", ref)
            and ".." not in ref and "@{" not in ref
            and all(part and not part.startswith(".") and not part.endswith(".lock")
                    for part in ref.split("/")))


def _ref_error():
    return DesktopBackendError("git_refs_unavailable", "Git could not safely read or update the tracking references.")


DEPLOY_WORKFLOW = "build-and-deploy.yaml"
PUSH_WORKFLOW = "build-and-push.yaml"
POM_TAG_BRANCHES = ("env-d2-2b4", "env_d1_2b4", "env-d1-2b4")


FILE_GROUP_BASE_ONLY = "base_only"
FILE_GROUP_SOURCE_ONLY = "source_only"
FILE_GROUP_BOTH = "both"
FILE_GROUP_ORDER = (FILE_GROUP_BASE_ONLY, FILE_GROUP_SOURCE_ONLY, FILE_GROUP_BOTH)


def classify_compared_file(status):
    """Map a GitHub comparison status onto the branch pair difference."""
    if status == "removed":
        return FILE_GROUP_BASE_ONLY
    if status == "added":
        return FILE_GROUP_SOURCE_ONLY
    return FILE_GROUP_BOTH


def uses_pom_tag_suggestion(workflow_files, branch):
    return workflow_files == [PUSH_WORKFLOW] and branch in POM_TAG_BRANCHES


def allows_tag_creation(workflow_files, branch):
    if workflow_files not in ([DEPLOY_WORKFLOW], [PUSH_WORKFLOW]):
        return False
    if branch in POM_TAG_BRANCHES:
        return uses_pom_tag_suggestion(workflow_files, branch)
    return branch != "env-d1" or workflow_files == [DEPLOY_WORKFLOW]


def _repository_from_remote(remote):
    """Return canonical repository and HTTPS credential URL, without echoing URL."""
    owner = name = None
    try:
        if re.search(r"[\x00-\x20\x7f]", remote):
            raise ValueError
        if remote.startswith(("https://", "http://", "ssh://")):
            parsed = urlsplit(remote)
            host = (parsed.hostname or "").lower()
            if host != "github.com" or parsed.query or parsed.fragment:
                raise ValueError
            if parsed.scheme == "https":
                if parsed.port not in (None, 443) or parsed.username or parsed.password:
                    raise ValueError
            elif parsed.scheme == "http":
                # Never send an HTTP-origin credential to an unencrypted host.
                raise ValueError
            elif parsed.scheme == "ssh":
                if parsed.port not in (None, 22) or parsed.password or parsed.username not in (None, "git"):
                    raise ValueError
            components = unquote(parsed.path).strip("/").split("/")
            if len(components) != 2:
                raise ValueError
            owner, name = components
        else:
            match = _SCP_REMOTE_RE.fullmatch(remote)
            if not match:
                raise ValueError
            owner, name = match.groups()
            name = unquote(name)
    except (ValueError, UnicodeError):
        raise DesktopBackendError(
            "unsupported_remote",
            "Select a repository whose origin is a GitHub.com HTTPS or SSH remote.",
        ) from None

    if name and name.endswith(".git"):
        name = name[:-4]
    if (not isinstance(owner, str) or not _OWNER_RE.fullmatch(owner)
            or not isinstance(name, str) or not _REPO_RE.fullmatch(name)
            or name in (".", "..")):
        raise DesktopBackendError(
            "unsupported_remote", "The selected GitHub remote is not a valid repository URL.")
    repository = f"{owner}/{name}"
    return repository, f"https://github.com/{owner}/{name}.git"


_IS_WINDOWS = os.name == "nt"
_CREATE_NO_WINDOW = 0x08000000


def _hidden_console():
    """Run Git without flashing a console window under the windowless GUI."""
    return {"creationflags": _CREATE_NO_WINDOW} if _IS_WINDOWS else {}


def _git_run(repo, *args, timeout=10, input_text=None, extra_env=None):
    env = os.environ.copy()
    for key in _GIT_ENV_TO_REMOVE:
        env.pop(key, None)
    env["GIT_TERMINAL_PROMPT"] = "0"
    env["GCM_INTERACTIVE"] = "never"
    if extra_env:
        env.update(extra_env)
    try:
        result = subprocess.run(
            ["git", "-C", str(repo), *args],
            input=input_text,
            capture_output=True, text=True, encoding="utf-8", errors="replace",
            timeout=timeout, check=False, env=env, **_hidden_console(),
        )
    except (OSError, subprocess.TimeoutExpired):
        raise DesktopBackendError("git_unavailable", "Git could not read the selected repository.") from None
    return result


def _git_output(repo, *args, timeout=10):
    result = _git_run(repo, *args, timeout=timeout)
    if result.returncode != 0:
        # Git's stderr may contain a private path or remote URL; never forward it.
        raise DesktopBackendError("git_repository_invalid", "The selected folder is not a usable Git repository.")
    return result.stdout.strip()


def _credential_for_https_url(url, *, timeout=15):
    """Use Git's configured helper without reading its backing store directly."""
    parsed = urlsplit(url)
    if (parsed.scheme != "https" or parsed.hostname != "github.com" or parsed.port
            or parsed.username or parsed.password or parsed.query or parsed.fragment):
        raise DesktopBackendError("unsupported_remote", "GitHub credentials are only requested for a fixed HTTPS host.")
    request = f"protocol=https\nhost=github.com\npath={parsed.path.lstrip('/')}\n\n"
    env = os.environ.copy()
    for key in _GIT_ENV_TO_REMOVE:
        env.pop(key, None)
    env["GIT_TERMINAL_PROMPT"] = "0"
    env["GCM_INTERACTIVE"] = "never"
    try:
        result = subprocess.run(
            ["git", "credential", "fill"], input=request,
            capture_output=True, text=True, encoding="utf-8", errors="replace",
            timeout=timeout, cwd=tempfile.gettempdir(), env=env, check=False,
            **_hidden_console(),
        )
    except subprocess.TimeoutExpired:
        raise DesktopBackendError("credential_helper_timeout", "Git credential lookup timed out; configure a noninteractive Git credential helper.") from None
    except OSError:
        raise DesktopBackendError("credential_helper_unavailable", "Git credential lookup is unavailable.") from None
    if result.returncode != 0:
        raise DesktopBackendError("credential_missing", "No noninteractive GitHub HTTPS credential was returned by Git.")

    fields = {}
    for line in result.stdout.splitlines():
        key, separator, value = line.partition("=")
        if separator and key in ("username", "password"):
            fields[key] = value
    token = fields.get("password")
    if not isinstance(token, str) or not re.fullmatch(r"[!-~]{1,8192}", token):
        raise DesktopBackendError("credential_missing", "Git did not return a usable HTTPS token for this repository.")
    # Do not retain or return the subprocess output. Only return the secret to
    # the backend object, which will use it in Authorization headers in memory.
    return token


class DesktopBackend:
    """Stateful backend session for one selected local checkout and account."""

    def __init__(self):
        self.repository_path = None
        self.repository = None
        self.credential_url = None
        self.current_branch = ""
        self.token = None
        self.manual_token = False
        # Credential verified in this background session. It stays in memory so
        # switching repositories does not discard it; only sign_out clears it.
        self._session_token = None
        self._session_manual = False
        self._session_login = None
        self._completed_jobs = {}
        self._workflow_previews = {}
        self.login = None
        self.repository_info = None
        self.branches = []
        self.fetched = False
        self.tags_fresh = False
        self._remote_tag_names = None
        self.comparison = None
        self.inspection = None
        self.reviewer_candidates = set()
        self.copilot_reviewer_available = False
        self.workflow_state = None
        self._reset_preview()
        self.activity_records = []

    def _reset_preview(self):
        self._checkout = None
        self._observed = None
        self._verified_heads = None
        self._online_tag_target = None
        self._tag_truth = None
        self._synced_tag_targets = None
        self._workflow_stale = False
        self._branch_display = {"branches": [], "cache_state": "unavailable"}
        self._online_heads = None
        self._tag_display = None
        self._freeze_branches = self._freeze_tags = False
        self._context = None
        self._snapshot = None
        self._tag_scope = None
        self._context_heads = {}
        self._branch_indexes = {}
        self._exact_branches = {}
        self._history = {}
        self._history_bytes = 0
        self._graph_verified = None
        self._graph_retryable = False
        self._git_has_no_lazy_fetch = None

    def _record(self, stage, outcome, detail):
        self.activity_records.append({
            "time": datetime.now().astimezone().strftime("%H:%M:%S"),
            "stage": stage, "outcome": outcome, "detail": detail,
        })
        del self.activity_records[:-100]
        # Bound the IPC payload even when a Fetch changes many branch names.
        while len(self.activity_records) > 1 and sum(
                len(item["detail"]) for item in self.activity_records) > 500_000:
            self.activity_records.pop(0)

    def activity(self):
        return {"records": [dict(record) for record in self.activity_records]}

    def _clear_repository(self):
        self.repository_path = None
        self.repository = None
        self.credential_url = None
        self.current_branch = ""
        self.token = None
        self.manual_token = False
        self.login = None
        self.repository_info = None
        self.branches = []
        self.fetched = False
        self.tags_fresh = False
        self._remote_tag_names = None
        self.comparison = None
        self.inspection = None
        self.reviewer_candidates.clear()
        self.copilot_reviewer_available = False
        self.workflow_state = None
        self._reset_preview()
        # Activity is sanitized, session-only data and stays visible when the
        # user reconnects or selects another repository in the same worker.

    def release_repository(self):
        """Drop the current repository but keep this session's verified credential.

        Switching repositories in one running application must not demand the
        same account again; the retained token is re-verified against the new
        repository before any result is shown.
        """
        self._clear_repository()

    def sign_out(self):
        self._completed_jobs.clear()
        self._workflow_previews.clear()
        self._clear_repository()
        self._session_token = None
        self._session_manual = False
        self._session_login = None

    def describe_repository(self, path):
        try:
            selected = Path(path).expanduser().resolve(strict=True)
        except (OSError, RuntimeError):
            raise DesktopBackendError("git_repository_invalid", "The selected folder is not available.") from None
        if not selected.is_dir():
            raise DesktopBackendError("git_repository_invalid", "Select a local Git repository folder.")
        root = Path(_git_output(selected, "rev-parse", "--show-toplevel")).resolve()
        remote = _git_output(root, "remote", "get-url", "origin")
        repository, _credential_url = _repository_from_remote(remote)
        return {"repository": repository, "root": str(root),
                "origin_url": github_api.redact_text(unquote(remote))}

    def _verify_repository_credential(self, token, repository):
        with ThreadPoolExecutor(max_workers=1) as executor:
            account = executor.submit(github_api.verify_identity, token)
            metadata, _ = github_api._request(token, "GET", f"/repos/{repository}")
            login = account.result()
        return login, metadata

    def _connect_credential_error(self, error, source):
        if error.code == "github_auth_failed":
            if source == "manual":
                message = "GitHub rejected this PAT. Check whether it is valid, expired or revoked."
            else:
                message = "GitHub rejected the Git credential. Refresh it with your Git credential helper, then reconnect."
        elif error.code in ("github_access_denied", "github_sso_required"):
            message = ("This credential cannot access the selected repository through the GitHub API. "
                       "Check this repository in the PAT's selection or organization approval.")
        else:
            message = str(error)
        return DesktopBackendError(error.code, message)

    def connect_repository(self, path, *, token=None, expected_repository=None, auto_saved=False):
        self.release_repository()
        try:
            selected = Path(path).expanduser().resolve(strict=True)
        except (TypeError, ValueError, OSError, RuntimeError):
            raise DesktopBackendError("git_repository_invalid", "The selected folder is not available.") from None
        if not path or not selected.is_dir():
            raise DesktopBackendError("git_repository_invalid", "Select a local Git repository folder.")
        checkout = self._checkout_identity(selected)
        root = Path(checkout[0])
        repository = _repository_from_remote(checkout[-1])[0]
        if expected_repository is not None and repository.casefold() != expected_repository.casefold():
            raise DesktopBackendError("repository_changed", "Repository origin changed; reconnect before using the saved token.")
        credential_url = f"https://github.com/{repository}.git"
        storage_warning = False
        if auto_saved and token is None:
            try:
                token = repository_credentials.read(repository) or None
            except repository_credentials.CredentialStorageError:
                storage_warning = True
        try:
            current_branch = _git_output(root, "branch", "--show-current")
        except DesktopBackendError:
            current_branch = ""
        supplied = token is not None
        if supplied and (not isinstance(token, str) or not re.fullmatch(r"[!-~]{1,8192}", token)):
            raise DesktopBackendError("credential_invalid", "Enter a valid GitHub token.")
        source = "manual" if supplied else None
        reused_error = None
        if token is not None:
            try:
                login, metadata = self._verify_repository_credential(token, repository)
            except github_api.APIError as error:
                self.release_repository()
                raise self._connect_credential_error(error, "manual") from None
        elif self._session_token is not None:
            try:
                # The account was verified earlier in this session; only the
                # target repository's access still needs proof.
                metadata, _ = github_api._request(self._session_token, "GET", f"/repos/{repository}")
            except github_api.APIError as error:
                if error.code == "github_auth_failed":
                    # A rejected credential must not be retried in this session.
                    self._session_token = None
                    self._session_manual = False
                    self._session_login = None
                else:
                    reused_error = error
            else:
                login, token, source = self._session_login, self._session_token, "session"
        if token is None:
            try:
                candidate = _credential_for_https_url(credential_url)
            except DesktopBackendError:
                if reused_error is not None:
                    self.release_repository()
                    raise self._connect_credential_error(reused_error, "session") from None
                raise
            try:
                login, metadata = self._verify_repository_credential(candidate, repository)
            except github_api.APIError as error:
                self.release_repository()
                raise self._connect_credential_error(error, "helper") from None
            token, source = candidate, "helper"

        if checkout != self._checkout_identity(root):
            raise DesktopBackendError("repository_changed", "Repository checkout or origin changed; reconnect.")
        self._checkout = checkout
        self.repository_path = str(root)
        self.repository = repository
        self.credential_url = credential_url
        self.current_branch = current_branch
        self.token = token
        # A reused session credential keeps the manual/helper origin of the
        # credential so the save action only appears for user-supplied PATs.
        self.manual_token = source == "manual" or (source == "session" and self._session_manual)
        if token != self._session_token or login != self._session_login:
            self._completed_jobs.clear()
            self._workflow_previews.clear()
        self._session_token = token
        self._session_manual = self.manual_token
        self._session_login = login
        self.login = login
        self.repository_info = {
            "repository": repository,
            "private": metadata.get("private") is True,
            "default_branch": metadata.get("default_branch") if isinstance(metadata.get("default_branch"), str) else "",
            "permissions": metadata.get("permissions") if isinstance(metadata.get("permissions"), dict) else {},
        }
        self._record("connect", "ok",
                     "Session credential reused; target repository access verified." if source == "session"
                     else "GitHub identity and selected repository verified.")
        info = {**self.repository_info, "login": login, "current_branch": current_branch,
                "origin_url": github_api.redact_text(unquote(checkout[-1]))}
        if storage_warning:
            info["credential_read_warning"] = True
        return info

    def connect_saved_repository(self, path, *, expected_repository=None):
        try:
            description = self.describe_repository(path)
            if self._checkout:
                candidate = self._checkout_identity(description["root"])
                if candidate != self._checkout:
                    same_root = candidate[0] == self._checkout[0]
                    self.release_repository()
                    if same_root:
                        raise DesktopBackendError("repository_changed", "Repository checkout or origin changed; reconnect.")
        except DesktopBackendError:
            self.release_repository()
            raise
        identity = description["repository"]
        if expected_repository is not None and identity.casefold() != expected_repository.casefold():
            self.release_repository()
            raise DesktopBackendError("repository_changed", "Repository origin changed; reconnect before using the saved token.")
        try:
            token = repository_credentials.read(identity)
        except repository_credentials.CredentialStorageError as error:
            if self._checkout:
                self._check_checkout()
            raise DesktopBackendError("credential_store_unavailable", str(error)) from None
        if self._checkout:
            self._check_checkout()
        if not token:
            return None
        # Re-authenticate both identity and repository; a stored PAT which is
        # present but rejected must not leave the helper session active.
        return self.connect_repository(path, token=token, expected_repository=identity)

    def save_repository_credential(self):
        if not self.repository or not self.token or not self.login or not self.manual_token:
            raise DesktopBackendError("github_auth_required", "Verify a repository token before saving it.")
        self._check_checkout()
        try:
            repository_credentials.save(self.repository, self.token)
        except repository_credentials.CredentialStorageError as error:
            raise DesktopBackendError("credential_store_unavailable", str(error)) from None
        return {"saved": True}

    def _api(self):
        if not self.token or not self.login or not self.repository:
            raise DesktopBackendError("github_auth_required", "Connect a local GitHub repository before online actions.")
        self._check_checkout()
        return github_api.GitHubAPI(self.token)

    def _raise_api_error(self, error):
        if error.code == "github_auth_failed":
            self.sign_out()
        raise DesktopBackendError(error.code, str(error)) from None

    def _checkout_identity(self, path):
        if not path:
            raise DesktopBackendError("git_repository_invalid", "Select a local Git repository.")
        with ThreadPoolExecutor(max_workers=1) as executor:
            origin = executor.submit(_git_output, path, "remote", "get-url", "origin")
            output = _git_output(path, "rev-parse", "--path-format=absolute", "--show-toplevel",
                                 "--absolute-git-dir", "--git-common-dir", "--git-path", "objects")
        paths = output.split("\n")
        if len(paths) != 4 or not all(Path(value).is_absolute() for value in paths):
            raise _ref_error()
        try:
            resolved = tuple(str(Path(value).resolve(strict=True)) for value in paths)
            identity = tuple((stat.st_dev, stat.st_ino) for stat in (Path(p).stat() for p in resolved[:3]))
        except (OSError, RuntimeError):
            raise _ref_error() from None
        return (*resolved, identity, origin.result())

    def _check_checkout(self):
        if not self._checkout or not self.token or not self.login:
            raise DesktopBackendError("github_auth_required", "Connect a local GitHub repository first.")
        try:
            current = self._checkout_identity(self.repository_path)
        except DesktopBackendError:
            self._invalidate_branches()
            self._invalidate_tags()
            self._invalidate_context()
            raise
        if current != self._checkout:
            self.sign_out()
            raise DesktopBackendError("repository_changed", "Repository checkout or origin changed; reconnect.")

    def _invalidate_context(self):
        self._context = self._snapshot = self._tag_scope = None
        self._context_heads = {}
        self._branch_indexes = {}
        self._exact_branches = {}
        self._history.clear()
        self._history_bytes = 0
        self._graph_verified = None
        self._graph_retryable = False

    def _invalidate_branches(self):
        self._online_tag_target = None
        self.fetched = False
        self._verified_heads = None
        self.comparison = self.inspection = None
        self.reviewer_candidates.clear()
        self.copilot_reviewer_available = False

    def _invalidate_workflow(self):
        self._workflow_stale = self._workflow_stale or self.workflow_state is not None

    def _invalidate_tags(self):
        # The verified online target survives a Tag cache invalidation: a
        # rejected name or an uncertain write must not spend the result of an
        # online verification. It is cleared on a target mismatch, a moved or
        # missing branch, and after a successful write.
        self.tags_fresh = False
        self._remote_tag_names = self._tag_truth = self._synced_tag_targets = None
        self._invalidate_workflow()

    def _local_run(self, *args, timeout=10, input_text=None):
        return _git_run(self.repository_path, "-c", "core.commitGraph=false", *args,
                        timeout=timeout, input_text=input_text, extra_env=_LOCAL_ENV)

    def _local_object_reads_safe(self):
        # On older Git the empty protocol allowlist blocks transfers, but Git
        # may still spawn a lazy fetch process. Skip promisor object reads if
        # we cannot rely on GIT_NO_LAZY_FETCH as well.
        if self._git_has_no_lazy_fetch is None:
            version = self._local_run("version")
            match = re.match(r"git version ([0-9]{1,3})\.([0-9]{1,3})(?:\.|\s|$)", version.stdout)
            self._git_has_no_lazy_fetch = bool(not version.returncode and not version.stderr and match
                                               and tuple(map(int, match.groups())) >= (2, 46))
        if self._git_has_no_lazy_fetch:
            return True
        config = self._local_run("config", "--get-regexp", r"^(extensions\.partialclone|remote\..*\.promisor)$")
        return config.returncode == 1 and not config.stdout and not config.stderr

    @staticmethod
    def _parse_refs(result, *namespaces):
        if result.returncode or result.stderr:
            raise _ref_error()
        groups = {ns: {} for ns in namespaces}
        for line in result.stdout.split("\n"):
            if not line:
                continue
            fields = line.split("\t")
            if len(fields) != 3:
                raise _ref_error()
            ref, oid, symref = fields
            ns = next((prefix for prefix in namespaces if ref.startswith(prefix + "/")), None)
            if (not ns or not _ref_name_valid(ref) or not _SHA.fullmatch(oid) or oid == _ZERO
                    or (symref and not _ref_name_valid(symref)) or ref in groups[ns]):
                raise _ref_error()
            groups[ns][ref] = (oid, symref)
        return tuple(groups[ns] for ns in namespaces)

    def _refs(self, *namespaces):
        return self._parse_refs(self._local_run("for-each-ref", _REF_FORMAT, *namespaces), *namespaces)

    @staticmethod
    def _direct(refs, namespace):
        return {ref[len(namespace) + 1:]: oid for ref, (oid, symref) in refs.items()
                if not symref and ref != _HEADS + "/HEAD"}

    @staticmethod
    def _branch_rows(refs):
        return [{"name": name, "sha": refs[name]}
                for name in sorted(refs, key=lambda name: (name.casefold(), name))]

    def _observe(self, *, require="both"):
        self._check_checkout()
        try:
            refs = self._refs(_HEADS, _TAGS)
        except DesktopBackendError:
            # A damaged branch ref must not hide an independently readable
            # Tag namespace from the remote Workflow cursor.
            def read_group(namespace):
                try:
                    return self._refs(namespace)[0]
                except DesktopBackendError:
                    return None

            refs = (read_group(_HEADS), read_group(_TAGS))
        previous = self._observed or (None, None)
        if refs != previous:
            self._invalidate_context()
        if refs[0] is None or (previous[0] is not None and refs[0] != previous[0]):
            self._invalidate_branches()
        if refs[1] is None or (previous[1] is not None and refs[1] != previous[1]):
            self._invalidate_tags()
        self._observed = refs
        if ((require in ("both", "branches") and refs[0] is None)
                or (require in ("both", "tags") and refs[1] is None)):
            raise _ref_error()
        return refs

    def _branch_fresh(self):
        if not self.fetched or self._verified_heads is None:
            return False
        return self._observe(require="branches")[0] == self._verified_heads and self.fetched

    def _workflow_files(self, heads):
        default = (self.repository_info or {}).get("default_branch")
        sha = heads.get(default)
        if not isinstance(sha, str) or not _SHA.fullmatch(sha):
            return []
        prefix = ".github/workflows/"
        paths = {prefix + name for name in (DEPLOY_WORKFLOW, PUSH_WORKFLOW)}
        try:
            if not self._local_object_reads_safe():
                return []
            result = self._local_run("ls-tree", "-r", sha, "--", *sorted(paths))
        except DesktopBackendError:
            return []
        if result.returncode or result.stderr:
            return []
        files = []
        for line in result.stdout.splitlines():
            mode, separator, path = line.partition("\t")
            if separator and path in paths and mode.startswith(("100644 blob ", "100755 blob ")):
                files.append(path[len(prefix):])
        return sorted(files)

    def _require_tag_workflow(self, branch):
        files = self._workflow_files({row["name"]: row["sha"] for row in self.branches})
        if not allows_tag_creation(files, branch):
            raise DesktopBackendError("tag_workflow_unavailable", "No unambiguous supported Tag workflow for this branch.")
        return files

    def load_branches(self):
        if self._freeze_branches:
            self._check_checkout()
            return self._branch_display
        try:
            heads, _tags = self._observe(require="branches")
        except DesktopBackendError as error:
            if _session_lost(error):
                raise
            return {"branches": [], "cache_state": "unavailable"}
        rows = self._branch_rows(self._direct(heads, _HEADS))
        prefix = _bounded_prefix(rows, MAX_RESPONSE_CHARS - 1024)
        state = "partial" if len(rows) != len(prefix) else ("readable" if rows or self.fetched else "missing")
        files = self._workflow_files(self._direct(heads, _HEADS))
        self._branch_display = {"branches": prefix, "cache_state": state, "workflow_files": files}
        if len(files) == 1:
            preview = self._workflow_previews.get((self.repository, files[0]))
            if preview and _response_fits({**self._branch_display, "preview": preview}):
                return {**self._branch_display, "preview": preview}
        return self._branch_display

    def _object_types(self, expressions):
        if not expressions:
            return {}
        result = self._local_run("cat-file", "--batch-check=%(objectname) %(objecttype)",
                                 input_text="\n".join(expressions) + "\n", timeout=20)
        lines = result.stdout.splitlines()
        if result.returncode or result.stderr or len(lines) != len(expressions):
            raise _ref_error()
        objects = {}
        for expr, line in zip(expressions, lines):
            oid, separator, kind = line.partition(" ")
            if not separator:
                raise _ref_error()
            if oid == expr and kind == "missing":
                continue
            if (not _SHA.fullmatch(oid) or oid == _ZERO or kind not in ("commit", "tag", "blob", "tree")
                    or (not expr.endswith("^{}") and oid != expr)):
                raise _ref_error()
            objects[expr] = oid, kind
        return objects

    def _tag_rows(self, refs):
        direct = self._direct(refs, _TAGS)
        objects = {}
        try:
            can_read = not direct or self._local_object_reads_safe()
        except DesktopBackendError:
            can_read = False
        try:
            oids = sorted(set(direct.values())) if can_read else []
            objects.update(self._object_types(oids))
            annotated = [oid + "^{}" for oid in oids if objects.get(oid, (None, None))[1] == "tag"]
            objects.update(self._object_types(annotated))
        except DesktopBackendError:
            pass
        dates = {}
        if direct and can_read:
            try:
                dates_result = self._local_run("for-each-ref",
                    "--format=%(refname)%09%(objectname)%09%(creatordate:unix)", _TAGS)
                if not dates_result.returncode and not dates_result.stderr:
                    for line in dates_result.stdout.split("\n"):
                        ref, _, values = line.partition("\t")
                        oid, _, text = values.partition("\t")
                        if refs.get(ref) == (oid, "") and re.fullmatch(r"-?[0-9]{1,18}", text):
                            dates[ref] = int(text)
            except DesktopBackendError:
                pass
        rows, targets = [], {}
        for name, raw in direct.items():
            oid, kind = objects.get(raw, (None, None))
            if kind == "tag":
                oid, kind = objects.get(raw + "^{}", (None, None))
            if oid is not None and kind != "tag":
                targets[name] = oid
            epoch = dates.get(_TAGS + "/" + name)
            try:
                created = datetime.fromtimestamp(epoch).astimezone().isoformat(timespec="seconds") if epoch is not None else None
            except (ValueError, OverflowError, OSError):
                created = epoch = None
            rows.append({"name": name, "sha": oid if kind == "commit" else None,
                         "created_epoch": epoch, "created_at": created})
        rows.sort(key=lambda row: (row["created_epoch"] is None, -(row["created_epoch"] or 0),
                                   row["name"].casefold(), row["name"]))
        return rows, targets, len(targets) == len(direct) and len(direct) == len(refs)

    def _fetch_output(self, *args, timeout=180):
        if not self.manual_token:
            if args and args[0] == "ls-remote":
                result = _git_run(self.repository_path, *args, timeout=timeout)
                if result.returncode or result.stderr:
                    raise _ref_error()
                return result.stdout.removesuffix("\n")
            return _git_output(self.repository_path, *args, timeout=timeout)
        # Git receives the validated token through its process environment, never
        # an argument, URL, config file, helper, or activity log. Redirects are
        # disabled so an authorization header cannot be forwarded to another host.
        basic = base64.b64encode(("x-access-token:" + self.token).encode("ascii")).decode("ascii")
        settings = [
            ("credential.helper", ""),
            ("http.followRedirects", "false"),
            ("http.https://github.com/.extraHeader", "Authorization: Basic " + basic),
            ("url.https://github.com/.insteadOf", "git@github.com:"),
            ("url.https://github.com/.insteadOf", "github.com:"),
            ("url.https://github.com/.insteadOf", "ssh://git@github.com/"),
            ("url.https://github.com/.insteadOf", "ssh://github.com/"),
            ("url.https://github.com/.insteadOf", "ssh://git@github.com:22/"),
            ("url.https://github.com/.insteadOf", "ssh://github.com:22/"),
        ]
        env = {"GIT_CONFIG_COUNT": str(len(settings))}
        for index, (key, value) in enumerate(settings):
            env[f"GIT_CONFIG_KEY_{index}"] = key
            env[f"GIT_CONFIG_VALUE_{index}"] = value
        result = _git_run(self.repository_path, *args, timeout=timeout, extra_env=env)
        if result.returncode or (args and args[0] == "ls-remote" and result.stderr):
            raise DesktopBackendError("git_fetch_failed", "Git could not fetch from origin with this credential.")
        return result.stdout.removesuffix("\n") if args and args[0] == "ls-remote" else result.stdout.strip()

    def _branch_prune(self):
        for key in ("remote.origin.prune", "fetch.prune"):
            result = self._local_run("config", "--type=bool", "--get", key)
            if result.returncode == 1 and not result.stdout and not result.stderr:
                continue
            if result.returncode or result.stderr or result.stdout.strip() not in ("true", "false"):
                raise _ref_error()
            return result.stdout.strip() == "true"
        return False

    def _check_tag_namespace(self):
        remotes = self._local_run("remote")
        if (remotes.returncode or remotes.stderr
                or "origin-tags" in {name.casefold() for name in remotes.stdout.splitlines()}):
            raise _ref_error()

    def _symbolic_target(self, ref):
        result = self._local_run("symbolic-ref", "--quiet", "--no-recurse", ref)
        if result.returncode == 1 and not result.stdout and not result.stderr:
            return None
        target = result.stdout.removesuffix("\n")
        if result.returncode or result.stderr or not _ref_name_valid(target):
            raise _ref_error()
        return target

    def _uses_reftable(self):
        storage = self._local_run("config", "--get", "extensions.refstorage")
        value = storage.stdout.strip()
        if storage.stderr or not ((storage.returncode == 1 and not value)
                                  or (storage.returncode == 0 and value in ("files", "reftable"))):
            raise _ref_error()
        return value == "reftable"

    def _check_stage_path(self, namespace, *, new=False):
        # The files backend may follow filesystem redirects before a logical
        # ref appears in for-each-ref. Inspect each component without following
        # it, including Windows junctions and other reparse points.
        common = Path(self._checkout[2])
        path = common
        parts = namespace.split("/")
        try:
            if common.resolve(strict=True) != common:
                raise _ref_error()
            for index, part in enumerate(parts):
                path /= part
                try:
                    info = path.lstat()
                except FileNotFoundError:
                    return
                if (not stat.S_ISDIR(info.st_mode)
                        or getattr(info, "st_file_attributes", 0) & getattr(stat, "FILE_ATTRIBUTE_REPARSE_POINT", 0x400)
                        or (new and index == len(parts) - 1)):
                    raise _ref_error()
        except (OSError, RuntimeError):
            raise _ref_error() from None

    def _require_direct_destination(self, ref, *, reftable):
        if reftable:
            if self._symbolic_target(ref) is not None:
                raise _ref_error()
            return
        # Some Git versions omit dangling symrefs in for-each-ref. Guard
        # against replacing a pre-existing loose symref, including a dangling
        # one, and don't follow a filesystem link out of the ref namespace.
        path = Path(self._checkout[2], *ref.split("/"))
        try:
            if path.resolve() != path or not stat.S_ISREG(path.stat().st_mode):
                raise _ref_error()
            with path.open("rb") as stream:
                if stream.read(4) == b"ref:":
                    raise _ref_error()
        except FileNotFoundError:
            pass
        except (OSError, RuntimeError):
            raise _ref_error() from None

    def _update_refs(self, old, new, hooks_path, *, verify=False):
        if not old and not new:
            return
        ops = ["start"]
        reftable = self._uses_reftable()
        for ref in sorted(old.keys() | new.keys()):
            prior, symref = old.get(ref, (_ZERO, ""))
            wanted, wanted_symref = new.get(ref, (_ZERO, ""))
            if symref or wanted_symref:
                if old.get(ref) != new.get(ref):
                    raise _ref_error()
                continue
            if prior != wanted:
                self._require_direct_destination(ref, reftable=reftable)
                op = f"delete {ref} {prior}" if wanted == _ZERO else f"update {ref} {wanted} {prior}"
            elif verify:
                op = f"verify {ref} {prior}"
            else:
                continue
            # Older Git CAS compares the resolved OID even with no-deref. A
            # racing same-OID symbolic destination may itself be replaced, but
            # its referent (for example a user branch) must never be written.
            ops.extend(("option no-deref", op))
        if len(ops) == 1:
            return
        ops.extend(("prepare", "commit", ""))
        result = self._local_run("-c", f"core.hooksPath={hooks_path}", "update-ref", "--stdin",
                                 input_text="\n".join(ops), timeout=30)
        if result.returncode or result.stderr:
            raise _ref_error()

    def _staged_sync(self, *, branches, tags):
        self._check_checkout()
        before = self._refs(_HEADS, _TAGS)
        if not branches and before[0] != self._verified_heads:
            self._invalidate_branches()
            raise _ref_error()
        if tags:
            self._check_tag_namespace()
            if any(symref for _oid, symref in before[1].values()):
                raise _ref_error()
        prune = branches and self._branch_prune()
        nonce = "refs/aitools/sync/" + uuid.uuid4().hex
        mappings = [(group, dst, clean) for active, group, dst, clean in (
            (branches, "heads", _HEADS, prune), (tags, "tags", _TAGS, True)) if active]
        reftable = self._uses_reftable()
        if not reftable:
            self._check_stage_path(nonce, new=True)
        # Do not clean this namespace if it was not ours to begin with.
        if self._refs(nonce)[0]:
            raise _ref_error()
        with tempfile.TemporaryDirectory(prefix="aitools-hooks-") as hooks:
            finished = False
            fetch_started = False
            terminal_failure = False

            def check_owned_stage():
                if self._uses_reftable() != reftable:
                    raise _ref_error()
                if not reftable:
                    for group, _, _ in mappings:
                        self._check_stage_path(f"{nonce}/{group}")

            try:
                self._check_checkout()
                if self._uses_reftable() != reftable:
                    raise _ref_error()
                if not reftable:
                    self._check_stage_path(nonce, new=True)
                fetch_started = True
                self._fetch_output(
                    "-c", f"core.hooksPath={hooks}", "-c", "gc.auto=0", "-c", "maintenance.auto=false",
                    "-c", "fetch.writeCommitGraph=false", "-c", "fetch.pruneTags=false",
                    "-c", "remote.origin.pruneTags=false", "-c", "remote.origin.followRemoteHEAD=never",
                    "fetch", "--atomic", "--no-auto-gc", "--no-prune", "--no-tags",
                    "--no-recurse-submodules", "--refmap=", "origin",
                    *(f"+refs/{group}/*:{nonce}/{group}/*" for group, _, _ in mappings), timeout=180)
                self._check_checkout()
                check_owned_stage()
                staged, = self._refs(nonce)
                expected = {ns: dict(rows) for ns, rows in zip((_HEADS, _TAGS), before)}
                for ref, (_oid, symref) in staged.items():
                    if symref or not any(ref.startswith(f"{nonce}/{group}/") for group, _, _ in mappings):
                        raise _ref_error()
                for group, dst, clean in mappings:
                    rows = expected[dst]
                    src = f"{nonce}/{group}/"
                    incoming = {dst + "/" + ref[len(src):]: pair for ref, pair in staged.items()
                                if ref.startswith(src)}
                    for ref in incoming:
                        if not _ref_name_valid(ref) or ref == _HEADS + "/HEAD" or rows.get(ref, (None, ""))[1]:
                            raise _ref_error()
                    if clean:
                        rows = {ref: pair for ref, pair in rows.items()
                                if pair[1] or ref == _HEADS + "/HEAD" or ref in incoming}
                    expected[dst] = {**rows, **incoming}
                self._check_checkout()
                if tags:
                    self._check_tag_namespace()
                check_owned_stage()
                if self._refs(_HEADS, _TAGS) != before or self._refs(nonce)[0] != staged:
                    raise _ref_error()
                active = {namespace for _, namespace, _ in mappings}
                old = {ref: pair for ns, rows in zip((_HEADS, _TAGS), before) if ns in active
                       for ref, pair in rows.items()}
                new = {ref: pair for ns in active for ref, pair in expected[ns].items()}
                self._update_refs(old, new, hooks, verify=True)
                after = self._refs(_HEADS, _TAGS)
                # Symbols are never destinations. Their resolved OID can change
                # legitimately when the tracking ref they point to is promoted.
                def shapes(rows):
                    return {ref: (oid if not symref else None, symref) for ref, (oid, symref) in rows.items()}
                for ns, rows in zip((_HEADS, _TAGS), after):
                    actual = shapes(rows)
                    desired = shapes(expected[ns])
                    for ref, (_oid, symref) in desired.items():
                        if symref and ref not in actual:
                            # Pruning the target may make an unchanged symref
                            # invisible to for-each-ref. Don't write it.
                            actual[ref] = None, self._symbolic_target(ref)
                    if actual != desired:
                        raise _ref_error()
                tag_rows, targets, complete = self._tag_rows(after[1]) if tags else ([], None, True)
                if not complete or self._refs(_HEADS, _TAGS) != after:
                    raise _ref_error()
                self._check_checkout()
                finished = True
            except DesktopBackendError as error:
                terminal_failure = _session_lost(error)
                raise
            finally:
                # Do not run any cleanup command in a replacement checkout.
                # Preserve a known session loss, including one first detected
                # here after an ordinary Fetch or transaction failure.
                if fetch_started and not terminal_failure:
                    try:
                        self._check_checkout()
                        check_owned_stage()
                        remaining, = self._refs(nonce)
                        if any(symref or not any(ref.startswith(f"{nonce}/{group}/") for group, _, _ in mappings)
                               for ref, (_oid, symref) in remaining.items()):
                            raise _ref_error()
                        self._update_refs(remaining, {}, hooks)
                    except DesktopBackendError as error:
                        if finished or _session_lost(error):
                            raise
        self._check_checkout()
        if self._refs(_HEADS, _TAGS) != after:
            raise _ref_error()
        self._observed = after
        return before, after, tag_rows, targets

    def _publish_tags(self, targets, previous_truth):
        if previous_truth is not None and previous_truth != targets:
            self._invalidate_workflow()
        if self.workflow_state is not None and self.workflow_state["tags"] != targets:
            self._invalidate_workflow()
        self.tags_fresh = True
        self._synced_tag_targets = self._tag_truth = targets
        self._remote_tag_names = frozenset(targets)
        self._freeze_tags = False

    def fetch_remote(self, *, include_tags=False):
        if type(include_tags) is not bool:
            raise DesktopBackendError("invalid_request", "include_tags must be a boolean.")
        self._check_checkout()
        self._record("fetch", "started", "Fetching origin branches and tags." if include_tags else "Fetching origin branches.")
        self._invalidate_branches()
        self._invalidate_tags()
        self._invalidate_context()
        try:
            before, after, _rows, targets = self._staged_sync(branches=True, tags=include_tags)
        except (DesktopBackendError, OSError) as error:
            if _session_lost(error):
                raise
            self._freeze_branches = True
            if include_tags:
                self._freeze_tags = True
            names = [row["name"] for row in self._branch_display["branches"]]
            if len(set(map(str.casefold, names))) < len(names):
                message = ("本地分支缓存中有仅大小写不同的名称，可能导致同步失败。创建 Tag 可单独核对 GitHub 分支。"
                           " / Case-colliding branch names in cache. Create tag can verify a branch online.")
                self._record("fetch", "error", message)
                raise DesktopBackendError("git_ref_case_conflict", message) from None
            self._record("fetch", "error", "Origin sync failed; raw Git output was suppressed.")
            raise DesktopBackendError(
                "git_sync_failed" if include_tags else "git_fetch_failed",
                "Git could not safely synchronize origin refs. Check origin access and ref conflicts, then retry.") from None
        old = self._direct(before[0], _HEADS)
        new = self._direct(after[0], _HEADS)
        added = new.keys() - old.keys()
        updated = {name for name in new.keys() & old.keys() if new[name] != old[name]}
        self.branches = self._branch_rows(new)
        prefix = _bounded_prefix(self.branches, MAX_RESPONSE_CHARS - 1024)
        files = self._workflow_files(new)
        self._branch_display = {"branches": prefix, "cache_state": "readable" if len(prefix) == len(new) else "partial",
                                "workflow_files": files}
        self._online_heads = None
        self._verified_heads = after[0]
        self.fetched = True
        self._freeze_branches = False
        if include_tags:
            self._publish_tags(targets, None)
        details = [f"Fetched {len(new)} origin branches; {len(added)} new and {len(updated)} updated."]
        for mark, names in (("+", added), ("~", updated)):
            details.extend(f"  {mark} origin/" + github_api.redact_text(name, 255)
                           for name in sorted(names, key=str.casefold)[:100])
        self._record("fetch", "ok", "\n".join(details))
        result = {"branches": prefix, "count": len(new), "added": len(added),
                  "updated": len(updated), "tags_fresh": self.tags_fresh, "workflow_files": files}
        if include_tags:
            result["tags_count"] = len(targets)
        return result

    def fetch_remote_tags(self):
        if not self._branch_fresh():
            raise DesktopBackendError("fetch_required", "Fetch remote branches before loading tags.")
        prior_truth = self._tag_truth
        self.tags_fresh = False
        self._remote_tag_names = self._tag_truth = self._synced_tag_targets = None
        self._invalidate_context()
        try:
            before, after, _rows, targets = self._staged_sync(branches=False, tags=True)
        except (DesktopBackendError, OSError) as error:
            if _session_lost(error):
                raise
            self._invalidate_tags()
            self._freeze_tags = True
            self._record("fetch/tags", "warning", "Could not safely synchronize origin tags.")
            raise DesktopBackendError("tag_sync_failed", "Could not safely synchronize origin tags. Check origin access and ref conflicts, then retry.") from None
        self._publish_tags(targets, prior_truth)
        old, new = self._direct(before[1], _TAGS), self._direct(after[1], _TAGS)
        added = len(new.keys() - old.keys())
        updated = sum(old[name] != new[name] for name in old.keys() & new.keys())
        self._record("fetch/tags", "ok", f"Fetched {len(new)} tags; {added} new and {updated} updated.")
        return {"count": len(new), "added": added, "updated": updated}

    def _commit_log(self, ref, exclude_ref=None):
        arguments = ["log", "--no-color", "--no-show-signature", "-z",
                     "--max-count=101", "--format=%H%x00%aI%x00%an%x00%s", ref]
        if exclude_ref:
            arguments.extend(["--not", exclude_ref])
        output = _git_output(self.repository_path, *arguments, timeout=20)
        fields = output.split("\x00")
        if fields and fields[-1] == "":
            fields.pop()
        if len(fields) % 4:
            raise DesktopBackendError("commit_log_invalid", "Git returned an invalid source commit list.")
        commits = []
        for index in range(0, len(fields), 4):
            sha, authored_at, author, subject = fields[index:index + 4]
            if not re.fullmatch(r"[0-9a-fA-F]{40}", sha):
                raise DesktopBackendError("commit_log_invalid", "Git returned an invalid source commit list.")
            try:
                epoch = datetime.fromisoformat(authored_at).timestamp()
            except (ValueError, OverflowError, OSError):
                raise DesktopBackendError("commit_log_invalid", "Git returned an invalid author date.") from None
            commits.append({"sha": sha, "authored_at": authored_at,
                            "author": github_api.redact_text(author, 200),
                            "subject": github_api.redact_text(subject, 500), "_epoch": epoch})
        commits.sort(key=lambda item: -item["_epoch"])
        return [{key: value for key, value in item.items() if key != "_epoch"}
                for item in commits[:100]], len(commits) > 100

    def _source_commit_log(self, source):
        return self._commit_log(f"refs/remotes/origin/{source}")

    def _diverged_commit_logs(self, base, source):
        """Commits that exist on only one side of the compared branch pair."""
        base_ref = f"refs/remotes/origin/{base}"
        source_ref = f"refs/remotes/origin/{source}"
        base_only, base_truncated = self._commit_log(base_ref, source_ref)
        source_only, source_truncated = self._commit_log(source_ref, base_ref)
        return base_only, base_truncated, source_only, source_truncated

    def source_commit_detail(self, sha):
        known = set()
        for key in ("source_commits", "base_only_commits", "source_only_commits"):
            known.update(item["sha"] for item in self.comparison.get(key, []) if isinstance(item, dict))
        if (not self.fetched or not self.comparison or not isinstance(sha, str)
                or not re.fullmatch(r"[0-9a-fA-F]{40}", sha)
                or sha not in known):
            raise DesktopBackendError("commit_unverified", "Select a commit from the current comparison history.")
        message = _git_output(self.repository_path, "show", "--no-color", "--no-show-signature",
                              "--no-patch", "--format=%B", sha, "--", timeout=20)
        safe_message = github_api.redact_text(message)
        limit = 100_000
        return {"sha": sha, "message": safe_message[:limit], "truncated": len(safe_message) > limit}

    @staticmethod
    def _file_evidence(path):
        stat = path.stat()
        return stat.st_dev, stat.st_ino, stat.st_size, stat.st_mtime_ns, stat.st_ctime_ns

    def _object_evidence(self):
        _root, gitdir, common, objects, _identity, _origin = self._checkout
        objects, common, gitdir = Path(objects), Path(common), Path(gitdir)
        try:
            evidence = [self._file_evidence(objects)]
            for path in sorted(objects.iterdir()):
                if re.fullmatch(r"[0-9a-f]{2}", path.name):
                    evidence.append((path.name, self._file_evidence(path)))
            packs = objects / "pack"
            if packs.exists():
                evidence.append(self._file_evidence(packs))
                for path in sorted(packs.iterdir()):
                    if path.suffix in (".pack", ".idx", ".promisor"):
                        evidence.append((path.name, self._file_evidence(path)))
                    if len(evidence) > 10_000:
                        return None, False
            shallow = []
            for path in sorted({common / "shallow", gitdir / "shallow"}):
                if path.exists():
                    with path.open("rb") as stream:
                        contents = stream.read(1_000_001)
                    if len(contents) > 1_000_000:
                        return None, False
                    shallow.append((self._file_evidence(path), contents))
            unsupported = any(os.path.lexists(path) for path in (
                objects / "info" / "alternates", objects / "info" / "http-alternates", common / "info" / "grafts"))
            replacement = self._local_run("for-each-ref", "--count=1", "--format=%(refname)", "refs/replace")
            if replacement.returncode or replacement.stderr:
                return None, False
            unsupported = unsupported or bool(replacement.stdout)
            return None if unsupported else (tuple(evidence), tuple(shallow)), bool(shallow)
        except (DesktopBackendError, OSError):
            return None, False

    def _local_context(self, refs):
        evidence, shallow = self._object_evidence()
        context = (refs, evidence, shallow)
        if context != self._context:
            self._invalidate_context()
            self._context = context
            self._snapshot = uuid.uuid4().hex
            self._context_heads = self._direct(refs[0], _HEADS)
            names = sorted(self._context_heads, key=lambda value: (value.casefold(), value))
            self._branch_indexes = {name: index for index, name in enumerate(names)}
            for name in names:
                self._exact_branches.setdefault(self._context_heads[name], []).append(name)
        return evidence, shallow

    def _frozen_tag_view(self):
        frozen = self._tag_display or {"snapshot": None, "branches": [], "tags": [], "limited": False}
        return {**frozen, "tags_fresh": False, "cache_state": "partial" if self._tag_display else "unavailable",
                "branches_fresh": self.fetched, "workflow_stale": self._workflow_stale}

    def list_branch_tags(self, *, sync=True):
        if type(sync) is not bool:
            raise DesktopBackendError("invalid_request", "sync must be a boolean.")
        self._check_checkout()
        refs = None
        try:
            refs = self._observe()
        except DesktopBackendError as error:
            if _session_lost(error):
                raise
        if sync and not self.tags_fresh and self.fetched:
            self.fetch_remote_tags()
            refs = self._observed
        if refs is None or self._freeze_branches or self._freeze_tags:
            return self._frozen_tag_view()
        self._local_context(refs)
        all_branches = self._branch_rows(self._direct(refs[0], _HEADS))
        all_tags, _targets, resolved = self._tag_rows(refs[1])
        try:
            unchanged = self._observe() == refs
        except DesktopBackendError as error:
            if _session_lost(error):
                raise
            unchanged = False
        if not unchanged:
            # The final observation may have revoked branch freshness. Do not
            # lose that signal in a generic error or publish the in-flight rows.
            return self._frozen_tag_view()
        if not resolved and self.tags_fresh:
            self._invalidate_tags()
        # Reserve bounded independent prefixes so a huge branch list does not
        # remove every tag (or vice versa); no prefix is used as remote truth.
        budget = (MAX_RESPONSE_CHARS - 2048) // 2
        branches, tags = _bounded_prefix(all_branches, budget), _bounded_prefix(all_tags, budget)
        limited = len(branches) != len(all_branches) or len(tags) != len(all_tags)
        state = ("partial" if limited or not resolved else
                 "readable" if all_branches or all_tags or self.tags_fresh else "missing")
        self._tag_scope = {row["sha"] for row in tags if row["sha"] is not None}
        self._tag_display = {"snapshot": self._snapshot, "branches": branches, "tags": tags, "limited": limited}
        return {**self._tag_display, "cache_state": state, "tags_fresh": self.tags_fresh and resolved,
                "branches_fresh": self.fetched, "workflow_stale": self._workflow_stale}

    def reachable_tags(self, sha, query):
        self._check_checkout()
        display = self._tag_display or self._branch_display
        if (not isinstance(sha, str) or not _SHA.fullmatch(sha) or not isinstance(query, str)
                or not any(row["sha"] == sha for row in display["branches"])):
            raise DesktopBackendError("branch_changed", "Refresh the branch list before checking history.")
        # The result belongs to the branch list that supplied this SHA.
        snapshot = display.get("snapshot")
        changed = DesktopBackendError("snapshot_changed", "Local tracking references or history changed; reload the preview.")
        try:
            refs = self._observe()
        except DesktopBackendError as error:
            if error.code == "git_refs_unavailable":
                raise changed from None
            raise
        evidence, shallow = self._local_context(refs)
        if evidence is None or not self._local_object_reads_safe():
            raise DesktopBackendError("history_unavailable", "Local history cannot be checked safely.")
        # The answer belongs to the branch list that supplied this SHA. When
        # the local refs moved after that list was built, the old head is no
        # longer a current branch and the caller must reload the preview.
        if not self._freeze_branches and sha not in set(self._direct(refs[0], _HEADS).values()):
            raise DesktopBackendError("branch_changed", "Refresh the branch list before checking history.")
        # Local tags are display-only; never publish them as verified origin refs.
        namespaces = (_TAGS,) if self.tags_fresh else (_TAGS, "refs/tags")
        # A stale Tag cache also reads the user's local refs/tags, so a local
        # Tag added or removed during the lookup must discard the result.
        local_tags = None if self.tags_fresh else self._local_tag_refs(changed)
        result = self._local_run("for-each-ref", f"--merged={sha}", "--sort=-creatordate",
                                 _REF_FORMAT, *namespaces, timeout=15)
        groups = self._parse_refs(result, *namespaces)
        names = []
        query = query.casefold()
        for line in result.stdout.splitlines():
            ref = line.partition("\t")[0]
            for ns, group in zip(namespaces, groups):
                if ref in group and not group[ref][1]:
                    name = ref[len(ns) + 1:]
                    if query in name.casefold() and name not in names:
                        names.append(name)
                    break
            if len(names) == 5:
                break
        if local_tags is not None and self._local_tag_refs(changed) != local_tags:
            raise changed
        # The answer must belong to the same local snapshot as the branch list
        # that requested it; a concurrent Fetch or history change discards it.
        self._check_association_context(refs, evidence, shallow, changed)
        return {"names": names, "shallow": shallow, "local": not self.tags_fresh, "snapshot": snapshot}

    def _local_tag_refs(self, changed):
        """Read the user's local Tag refs so a concurrent change invalidates a result."""
        try:
            return self._refs("refs/tags")[0]
        except DesktopBackendError:
            raise changed from None

    def _read_origin_heads(self, lines):
        heads = {}
        for line in lines:
            sha, sep, ref = line.partition("\t")
            name = ref.removeprefix("refs/heads/")
            if (not sep or not _SHA.fullmatch(sha) or sha == _ZERO or not ref.startswith("refs/heads/")
                    or not _ref_name_valid(ref) or name in heads):
                raise _ref_error()
            heads[name] = sha
        self._online_heads = heads

    def list_origin_branches(self):
        self._check_checkout()
        output = self._fetch_output("ls-remote", "--heads", "origin", timeout=30)
        self._check_checkout()
        self._read_origin_heads(output.splitlines())
        names = sorted(self._online_heads, key=lambda name: (name.casefold(), name))
        if not _response_fits(names):
            raise DesktopBackendError("response_too_large", "Too many remote branches to display.")
        if self.fetched and self._online_heads != {item["name"]: item["sha"] for item in self.branches}:
            self._invalidate_branches()
        self._record("branches/list", "ok", f"Read {len(names)} branch names from origin.")
        return {"origin_branches": names, "branches_fresh": self.fetched}

    def _origin_tag_targets(self, *, names_only=False, include_heads=False):
        try:
            self._check_checkout()
            try:
                options = ("--heads", "--tags") if include_heads else ("--tags",)
                output = self._fetch_output("ls-remote", *options, *(("--refs",) if names_only else ()), "origin", timeout=60)
            except DesktopBackendError as error:
                if not _session_lost(error):
                    self._check_checkout()
                raise
            self._check_checkout()
        except DesktopBackendError as error:
            if _session_lost(error):
                raise
            raise DesktopBackendError("workflow_tags_unavailable", "Could not read origin tags for workflow matching.") from None
        direct, peeled = {}, {}
        output = output.removesuffix("\n")
        heads = []
        for line in output.split("\n") if output else ():
            sha, separator, ref = line.partition("\t")
            if include_heads and ref.startswith("refs/heads/"):
                heads.append(line)
                continue
            if not separator or not _SHA.fullmatch(sha) or sha == _ZERO or not ref.startswith("refs/tags/"):
                raise DesktopBackendError("workflow_tags_unavailable", "Origin returned an invalid tag listing.")
            name = ref[len("refs/tags/"):]
            is_peeled = name.endswith("^{}")
            if is_peeled:
                name = name[:-3]
            group = peeled if is_peeled else direct
            if (not _ref_name_valid("refs/tags/" + name) or name in group
                    or (names_only and is_peeled)):
                raise DesktopBackendError("workflow_tags_unavailable", "Origin returned an invalid tag listing.")
            group[name] = sha
        if not peeled.keys() <= direct.keys():
            raise DesktopBackendError("workflow_tags_unavailable", "Origin returned an invalid tag listing.")
        if include_heads:
            self._read_origin_heads(heads)
        return {name: peeled.get(name, sha) for name, sha in direct.items()}

    def _verify_graph(self, heads, *, retry=False):
        if self._graph_verified is True or (self._graph_verified is False and not (retry and self._graph_retryable)):
            return self._graph_verified
        self._graph_verified = False
        self._graph_retryable = False
        # A missing intermediate parent must not turn a silent --contains omission
        # into proof of absence. Check the whole graph once on demand, not per tip.
        tips = sorted(set(heads.values()))
        if len(tips) > 100_000:
            return False
        limit = 250_001
        self._graph_retryable = True
        result = self._local_run("rev-list", "--missing=error", "--count", f"--max-count={limit}", "--stdin",
                                 input_text="\n".join(tips) + "\n", timeout=20)
        text = result.stdout.strip()
        if not result.returncode and not result.stderr and text.isascii() and text.isdecimal() and len(text) <= 9:
            self._graph_retryable = False
            self._graph_verified = int(text) < limit
        return self._graph_verified

    def _lookup_associations(self, sha, refs, evidence, shallow):
        heads = self._context_heads
        exact = self._exact_branches.get(sha, [])
        related, status = [], "partial" if exact else "unavailable"
        observed = False
        if evidence is None:
            return status, related, observed
        try:
            if not self._local_object_reads_safe() or self._object_types([sha]).get(sha) != (sha, "commit"):
                return status, related, observed
            result = self._local_run("for-each-ref", f"--contains={sha}", _REF_FORMAT, _HEADS, timeout=20)
            contained, = self._parse_refs(result, _HEADS)
            if any(refs[0].get(ref) != pair for ref, pair in contained.items()):
                raise _ref_error()
            found = self._direct(contained, _HEADS)
            if any(name not in found for name in exact):
                raise _ref_error()
            related = sorted((name for name, oid in found.items() if oid != sha), key=lambda n: (n.casefold(), n))
            status = "partial"
            observed = True
            if found.keys() == heads.keys() or (not shallow and self._verify_graph(heads)):
                status = "complete"
        except DesktopBackendError:
            pass
        return status, related, observed

    def _remember_associations(self, sha, status, related):
        # Share branch names in this context instead of storing a copy for each
        # target. Keep a stable admitted prefix rather than evicting it on a
        # wider search and thrashing when that same search repeats.
        byte_count = (len(self._branch_indexes) + 7) // 8 if related else 0
        cost = byte_count + 256  # bound entry and index/key overhead as well
        if len(self._history) >= _HISTORY_MAX_TARGETS or self._history_bytes + cost > _HISTORY_MAX_BYTES:
            return False
        mask = bytearray(byte_count)
        for name in related:
            index = self._branch_indexes[name]
            mask[index >> 3] |= 1 << (index & 7)
        self._history[sha] = (status, bytes(mask))
        self._history_bytes += cost
        return True

    def _check_association_context(self, refs, evidence, shallow, changed):
        try:
            current = self._observe()
        except DesktopBackendError as error:
            if error.code == "git_refs_unavailable":
                raise changed from None
            raise
        if current != refs or self._object_evidence() != (evidence, shallow):
            self._invalidate_context()
            raise changed

    def tag_branch_associations(self, *, sha, snapshot=None, run_id=None, attempt=None):
        if not isinstance(sha, str) or not _SHA.fullmatch(sha) or sha == _ZERO:
            raise DesktopBackendError("invalid_request", "Select a valid association target.")
        workflow = snapshot is None
        changed = DesktopBackendError("snapshot_changed", "Local tracking references or history changed; reload the preview.")
        if not workflow and (not isinstance(snapshot, str) or not re.fullmatch(r"[0-9a-f]{32}", snapshot)
                             or run_id is not None or attempt is not None):
            raise DesktopBackendError("invalid_request", "Select a valid preview snapshot.")
        try:
            refs = self._observe()
        except DesktopBackendError as error:
            if error.code == "git_refs_unavailable" and not workflow:
                raise changed from None
            if error.code == "git_refs_unavailable" and workflow:
                refs = None
            else:
                raise
        if workflow:
            if self._workflow_stale:
                raise DesktopBackendError("workflow_stale", "Refresh Workflow before looking up this run.")
            if (type(run_id) is not int or run_id <= 0 or type(attempt) is not int or attempt <= 0
                    or not self.workflow_state
                    or (run_id, attempt, sha) not in self.workflow_state["targets"]):
                raise DesktopBackendError("workflow_unverified", "Select a run from the current workflow results.")
        if refs is None or self._freeze_branches or (self._freeze_tags and not workflow):
            if not workflow:
                raise changed
            return {"snapshot": None, "status": "unavailable", "exact": [], "related": [],
                    "exact_count": 0, "related_count": 0, "truncated": False}
        evidence, shallow = self._local_context(refs)
        if not workflow:
            if snapshot != self._snapshot or self._tag_scope is None:
                raise changed
            if sha not in self._tag_scope:
                raise DesktopBackendError("invalid_request", "Select a target from the current Tag snapshot.")
        exact = self._exact_branches.get(sha, [])
        cache_limited = False
        if sha in self._history:
            status, mask = self._history[sha]
            related = ([name for name, i in self._branch_indexes.items() if mask[i >> 3] & (1 << (i & 7))]
                       if mask else [])
            if status == "partial" and not shallow:
                # Repeat requests can retry an unresolved graph proof without
                # discarding proven positives or running --contains again.
                proven = self._graph_verified
                if not proven and self._graph_retryable:
                    try:
                        proven = self._verify_graph(self._context_heads, retry=True)
                    except DesktopBackendError:
                        proven = False
                    self._check_association_context(refs, evidence, shallow, changed)
                if proven:
                    status = "complete"
                    self._history[sha] = (status, mask)
        else:
            status, related, observed = self._lookup_associations(sha, refs, evidence, shallow)
            self._check_association_context(refs, evidence, shallow, changed)
            # Failed commands prove no negatives. A repeat can rerun them;
            # exact has its own index and remains available in the meantime.
            if observed and not self._remember_associations(sha, status, related):
                cache_limited = True
                status = "partial"
        exact_count, related_count = len(exact), len(related)
        if workflow:
            exact, related = exact[:100], related[:100]
        budget = (MAX_RESPONSE_CHARS - 1024) // 2
        exact, related = _bounded_prefix(exact, budget), _bounded_prefix(related, budget)
        truncated = cache_limited or (len(exact), len(related)) != (exact_count, related_count)
        if truncated and not workflow:
            status = "partial"
        return {"snapshot": self._snapshot, "status": status, "exact": exact, "related": related,
                "exact_count": exact_count, "related_count": related_count, "truncated": truncated}

    def list_workflow_tag_runs(self, *, reset=False, workflow_name=None, revalidate_tags=False):
        if (type(reset) is not bool or type(revalidate_tags) is not bool
                or (revalidate_tags and not reset)
                or (workflow_name is not None and not isinstance(workflow_name, str))):
            raise DesktopBackendError("invalid_request", "Invalid Workflow refresh options.")
        api = self._api()
        remote_only = reset and not self.fetched and not self.tags_fresh
        preview_tags = None
        if not remote_only:
            try:
                preview_tags = self._observe(require="tags")[1]
            except DesktopBackendError as error:
                if error.code != "git_refs_unavailable":
                    raise
        if self._workflow_stale and not reset:
            raise DesktopBackendError("workflow_stale", "Refresh Workflow before loading more runs.")
        if isinstance(workflow_name, str) and workflow_name.strip():
            requested = workflow_name.strip()[:100]
        else:
            files = self._workflow_files({row["name"]: row["sha"] for row in self.branches})
            requested = files[0] if len(files) == 1 else DEPLOY_WORKFLOW
        workflow_name = requested
        first_page = None
        if reset or self.workflow_state is None:
            if revalidate_tags or self._tag_truth is None:
                # The first Actions page is independent of the remote tag listing.
                with ThreadPoolExecutor(max_workers=1) as executor:
                    page_task = executor.submit(api.workflow_runs, self.repository, 1, workflow_name=workflow_name)
                    try:
                        tags = self._origin_tag_targets(include_heads=remote_only)
                    except DesktopBackendError:
                        self._invalidate_tags()
                        raise
                    try:
                        first_page = page_task.result()
                    except github_api.APIError as error:
                        self._raise_api_error(error)
                if self._synced_tag_targets is not None and tags != self._synced_tag_targets:
                    self._invalidate_tags()
                if self.workflow_state is not None and tags != self.workflow_state["tags"]:
                    self._invalidate_workflow()
                self._tag_truth = tags
            else:
                tags = self._tag_truth
            state = {"workflow_name": workflow_name,
                     "tags": tags, "next_page": 1,
                     "pending": [], "seen": set(), "run_ids": set(), "targets": set(),
                     "details": {}, "scan_limited": False}
        else:
            previous = self.workflow_state
            state = {**previous, "pending": list(previous["pending"]), "seen": set(previous["seen"]),
                     "run_ids": set(previous["run_ids"]), "targets": set(previous["targets"]),
                     "details": dict(previous.get("details", {}))}
        candidates = []
        warning = ""
        batch_size = 5 if reset and not revalidate_tags else 20
        while len(candidates) < batch_size:
            if not state["pending"]:
                if state["next_page"] is None:
                    break
                try:
                    if first_page is not None:
                        page, first_page = first_page, None
                    else:
                        page = api.workflow_runs(self.repository, state["next_page"],
                                                 workflow_name=state["workflow_name"])
                except github_api.APIError as error:
                    if error.code == "github_auth_failed" or not candidates:
                        self._raise_api_error(error)
                    warning = "Some workflow history could not be loaded; retry Load more."
                    break
                state["pending"] = page["runs"]
                state["next_page"] = page["next_page"] if state["tags"] else None
                state["scan_limited"] = state["scan_limited"] or page["scan_limited"]
                if not state["pending"]:
                    continue
            run = state["pending"].pop(0)
            tag = run["ref"]
            if tag in state["seen"] or state["tags"].get(tag) != run["sha"].lower():
                continue
            state["seen"].add(tag)
            candidates.append(run)

        # Deployment jobs are read lazily per selected run (WF-11): the list
        # stage only scans runs so a 20-run page does not fan out 20 job calls.
        results = [({**run, "tag": run["ref"], "jobs": None, "jobs_error": ""}, None) for run in candidates]
        if preview_tags is not None:
            try:
                unchanged = self._observe(require="tags")[1] == preview_tags
            except DesktopBackendError as error:
                if error.code != "git_refs_unavailable":
                    raise
                unchanged = False
            if not unchanged:
                raise DesktopBackendError("workflow_stale", "Local tracking tags changed; refresh Workflow.")
        elif remote_only:
            self._check_checkout()
        rows = [row for row, _error in results]
        state["run_ids"].update(row["id"] for row in rows if type(row.get("id")) is int and row["id"] > 0)
        state["targets"].update((row["id"], row.get("run_attempt", 1), row["sha"].lower())
                                for row in rows if row["id"] in state["run_ids"])
        state["details"].update({
            row["id"]: {"run_attempt": row.get("run_attempt", 1), "sha": row["sha"].lower(),
                        "status": row.get("status"), "conclusion": row.get("conclusion")}
            for row in rows if row["id"] in state["run_ids"]})
        payload = {"runs": rows, "has_more": bool(state["pending"] or state["next_page"]),
                   "scan_limited": state["scan_limited"], "warning": warning, "tags_fresh": self.tags_fresh}
        if not _response_fits(payload):
            raise DesktopBackendError("response_too_large", "The Workflow page is too large to display; no runs were added.")
        if reset and revalidate_tags:
            # A manual refresh re-reads the deployment jobs of completed runs
            # on their next selection instead of reusing this session's cache.
            for key in [item for item in self._completed_jobs if item[0] == self.repository]:
                self._completed_jobs.pop(key, None)
        if reset:
            preview_rows = []
            for row in rows[:5]:
                item = dict(row)
                details = state["details"].get(row["id"])
                if details and details["status"] == "completed":
                    cached = self._completed_jobs.get((
                        self.repository, state["workflow_name"], row["id"],
                        details["run_attempt"], details["sha"], details["conclusion"]))
                    if cached is not None:
                        item["jobs"] = cached
                preview_rows.append(item)
            key = self.repository, state["workflow_name"]
            self._workflow_previews[key] = {"runs": preview_rows, "time": datetime.now().strftime("%H:%M:%S")}
            if len(self._workflow_previews) > 12:
                self._workflow_previews.pop(next(iter(self._workflow_previews)))
        if remote_only and self._online_heads is not None:
            names = sorted(self._online_heads, key=lambda name: (name.casefold(), name))
            if _response_fits({**payload, "origin_branches": names}):
                payload["origin_branches"] = names
        self.workflow_state = state
        self._workflow_stale = False
        self._record("workflow/list", "ok" if not warning else "incomplete",
                     f"Loaded {len(rows)} latest tag-matching workflow runs.")
        return payload

    def workflow_run_approvals(self, run_id):
        if (type(run_id) is not int or run_id <= 0 or not self.workflow_state
                or run_id not in self.workflow_state.get("run_ids", set())):
            raise DesktopBackendError("workflow_unverified", "Select a run from the current workflow results.")
        try:
            self._observe(require="tags")
        except DesktopBackendError as error:
            if error.code != "git_refs_unavailable":
                raise
        if self._workflow_stale:
            raise DesktopBackendError("workflow_stale", "Refresh Workflow before reading approvals for this run.")
        try:
            result = self._api().workflow_run_approvals(self.repository, run_id)
        except github_api.APIError as error:
            self._raise_api_error(error)
        self._record("workflow/approvals", "ok", "Read environment review history for the selected run.")
        return result

    def workflow_run_jobs(self, run_id):
        """Read deployment jobs for one selected run on demand (WF-11, read-only)."""
        if (type(run_id) is not int or run_id <= 0 or not self.workflow_state
                or run_id not in self.workflow_state.get("run_ids", set())):
            raise DesktopBackendError("workflow_unverified", "Select a run from the current workflow results.")
        try:
            self._observe(require="tags")
        except DesktopBackendError as error:
            if error.code != "git_refs_unavailable":
                raise
        if self._workflow_stale:
            raise DesktopBackendError("workflow_stale", "Refresh Workflow before reading jobs for this run.")
        state = self.workflow_state
        details = state.get("details", {}).get(run_id) or {}
        # Completed runs reuse the deployment jobs read earlier in this session;
        # running or re-run attempts are always queried again.
        cache_key = None
        if details.get("status") == "completed" and isinstance(details.get("sha"), str):
            cache_key = (self.repository, state["workflow_name"], run_id,
                         details.get("run_attempt", 1), details["sha"], details.get("conclusion"))
            cached = self._completed_jobs.get(cache_key)
            if cached is not None:
                self._record("workflow/jobs", "ok", "Reused cached deployment jobs for the selected run.")
                return {"run_id": run_id, "jobs": cached, "cached": True}
        try:
            jobs = self._api().workflow_run_jobs(self.repository, run_id)
        except github_api.APIError as error:
            self._raise_api_error(error)
        if cache_key is not None:
            self._completed_jobs.pop(cache_key, None)
            self._completed_jobs[cache_key] = jobs
            if len(self._completed_jobs) > 128:
                self._completed_jobs.pop(next(iter(self._completed_jobs)))
        self._record("workflow/jobs", "ok", "Read deployment jobs for the selected run.")
        return {"run_id": run_id, "jobs": jobs}

    def _pom_tag_suggestion(self, sha):
        message = "Could not read a valid project version from the selected branch's root pom.xml; enter a tag manually."
        if not isinstance(sha, str) or not re.fullmatch(r"[0-9a-fA-F]{40}", sha):
            raise DesktopBackendError("tag_suggestion_unavailable", message)
        ref = f"{sha}:pom.xml"
        try:
            if not self._local_object_reads_safe():
                raise ValueError
            info = self._local_run("cat-file", "-s", ref)
            size = info.stdout.strip()
            if info.returncode or info.stderr or not size.isascii() or not size.isdigit() or int(size) > 1_000_000:
                raise ValueError
            contents = self._local_run("cat-file", "blob", ref)
            if contents.returncode or contents.stderr or len(contents.stdout) > 1_000_000:
                raise ValueError
            xml = contents.stdout
            if re.search(r"<!\s*(?:DOCTYPE|ENTITY)\b", xml, re.IGNORECASE):
                raise ValueError
            root = ET.fromstring(xml)
            namespace = "{http://maven.apache.org/POM/4.0.0}"
            if root.tag not in ("project", namespace + "project"):
                raise ValueError
            version_tag = namespace + "version" if root.tag.startswith("{") else "version"
            versions = root.findall(version_tag)
            if len(versions) != 1 or len(versions[0]):
                raise ValueError
            version = (versions[0].text or "").strip()
            if "${" in version or not github_api._branch_valid(version):
                raise ValueError
            suggestion = version if version.startswith("v") else f"v{version}"
            if not github_api._branch_valid(suggestion):
                raise ValueError
        except (DesktopBackendError, ET.ParseError, ValueError):
            raise DesktopBackendError("tag_suggestion_unavailable", message) from None
        self._record("tags/suggest", "ok", "Read the selected branch project version from pom.xml.")
        return {"suggestion": suggestion, "matched_count": 0, "source": "pom"}

    def _online_tag_workflow(self, api, branch):
        files = sorted({DEPLOY_WORKFLOW, PUSH_WORKFLOW}.intersection(api.workflow_files(self.repository)))
        if files != self._branch_display.get("workflow_files") or not allows_tag_creation(files, branch):
            raise DesktopBackendError("tag_workflow_unavailable", "GitHub workflow differs from the supported local workflow.")
        return files

    def prepare_online_tag(self, branch):
        self._online_tag_target = None
        if not self._freeze_branches or branch not in {row["name"] for row in self._branch_display["branches"]}:
            raise DesktopBackendError("branch_unverified", "Select a cached branch after a failed Fetch.")
        api = self._api()
        try:
            self._online_tag_workflow(api, branch)
            tip = api.branch_tip(self.repository, branch)
        except github_api.APIError as error:
            self._raise_api_error(error)
        self._check_checkout()
        self._online_tag_target = (branch, tip["sha"])
        return tip

    def suggest_tag_name(self, branch):
        online = self._online_tag_target is not None and self._online_tag_target[0] == branch
        if online:
            files = self._branch_display["workflow_files"]
            sha = self._online_tag_target[1]
        else:
            if not self._branch_fresh() or branch not in {item["name"] for item in self.branches}:
                raise DesktopBackendError("branch_unverified", "Fetch origin and select a remote branch first.")
            files = self._require_tag_workflow(branch)
            sha = next(item["sha"] for item in self.branches if item["name"] == branch)
        if uses_pom_tag_suggestion(files, branch):
            return self._pom_tag_suggestion(sha)
        rules = self.load_settings().get("tag_rules", {})
        rule = next((item for item in rules.get("suggestions", []) if item["branch"] == branch), None)
        refreshed = branch == "env-d1" and not online
        if rule is not None:
            prefix, suffix = rule["prefix"], rule["suffix"]
        elif files == [DEPLOY_WORKFLOW]:
            # A deploy-only repository shares one built-in increment rule for
            # every branch; env-d1 used to be the only branch covered by it.
            prefix, suffix = "v1.0.", "-2b4"
        else:
            return {"suggestion": "", "matched_count": 0}
        version_pattern = re.compile(re.escape(prefix) + r"([0-9]+)" + re.escape(suffix))
        if refreshed:
            # env-d1 suggestions must include tags created after the Tags page was loaded.
            self.fetch_remote_tags()
        cached_names = self._remote_tag_names if self.tags_fresh else None
        cached = not online and (cached_names is not None or self._tag_truth is not None)
        if cached:
            names = cached_names if cached_names is not None else self._tag_truth.keys()
        else:
            try:
                names = self._origin_tag_targets(names_only=True)
            except DesktopBackendError as error:
                if _session_lost(error):
                    raise
                raise DesktopBackendError(
                    "tag_suggestion_unavailable", "Could not check origin tags for a suggested version; enter a name manually.") from None
        versions = []
        for name in names:
            if len(name) > 255:
                continue
            match = version_pattern.fullmatch(name)
            if match:
                versions.append(int(match.group(1)))
        suggestion = f"{prefix}{max(versions) + 1}{suffix}" if versions else ""
        if suggestion and not github_api._branch_valid(suggestion):
            raise DesktopBackendError("tag_suggestion_unavailable", "The next suggested version is not a valid Git tag name.")
        self._record("tags/suggest", "ok", "Checked origin tags for the configured version suggestion.")
        result = {"suggestion": suggestion, "matched_count": len(versions),
                  "source": "refreshed_tags" if refreshed else ("cached_tags" if cached else "origin")}
        if refreshed:
            result.update(tags_fresh=self.tags_fresh, workflow_stale=self._workflow_stale)
        return result

    def create_remote_tag(self, branch, tag_name, *, expected_sha=None, confirmed=False):
        if confirmed is not True:
            raise DesktopBackendError("confirmation_required", "Review and confirm the remote tag before creating it.")
        self._record("tag/create", "started", "Explicitly confirmed remote Tag creation; checking branch and name.")
        try:
            online = self._online_tag_target is not None
            if online:
                # The verified target stays usable until the write is actually
                # attempted: a rejected name or a failed pre-check must not
                # force the user to repeat the online verification.
                target = self._online_tag_target
                if target != (branch, expected_sha):
                    self._online_tag_target = None
                    raise DesktopBackendError("branch_changed", "Reopen Create tag and review the GitHub branch tip.")
            else:
                if not self._branch_fresh() or branch not in {item["name"] for item in self.branches}:
                    raise DesktopBackendError("branch_unverified", "Fetch origin and select a remote branch first.")
                if not self.tags_fresh:
                    raise DesktopBackendError("tag_sync_failed", "Refresh Tags before creating a remote tag.")
                self._require_tag_workflow(branch)
                branch_info = next(item for item in self.branches if item["name"] == branch)
                if not isinstance(expected_sha, str) or expected_sha != branch_info["sha"]:
                    raise DesktopBackendError("branch_changed", "The confirmed branch tip does not match. Refresh and review again.")
            if not github_api._branch_valid(tag_name):
                raise DesktopBackendError("invalid_tag", "Enter a valid tag name.")
            api = self._api()
            try:
                if online:
                    self._online_tag_workflow(api, branch)
                current = api.branch_tip(self.repository, branch)
                if current["sha"] != expected_sha:
                    self._invalidate_branches()
                    raise DesktopBackendError(
                        "branch_changed", "分支已更新，请重新核对 / The selected branch moved; review its tip again.")
                if online:
                    self._check_checkout()
                elif not self._branch_fresh() or not self.tags_fresh:
                    raise DesktopBackendError("branch_changed", "Tracking references changed; refresh and review again.")
                created = api.create_tag(self.repository, tag_name, current["sha"])
            except github_api.APIError as error:
                if error.code in ("tag_exists", "github_write_uncertain"):
                    self._invalidate_tags()
                    self._invalidate_context()
                if error.code == "branch_not_found":
                    # The verified branch is gone: the target no longer matches
                    # anything and the user has to verify a branch again.
                    self._online_tag_target = None
                    raise DesktopBackendError(
                        "branch_changed", "分支已不存在，请重新核对 / The selected branch no longer exists; review it again.") from None
                if error.code == "tag_exists":
                    raise DesktopBackendError(
                        "tag_exists", "That tag already exists on GitHub; nothing was changed.") from None
                self._raise_api_error(error)
            if online:
                self._online_tag_target = None
            self._record("tag/create", "ok", "Remote tag created at the selected branch tip.")
            self._invalidate_tags()
            self._invalidate_context()
            return {**created, "branch": branch}
        except DesktopBackendError as error:
            detail = {
                "branch_unverified": "Remote Tag creation blocked: fetch and select a current origin branch.",
                "branch_changed": "Remote Tag creation blocked: the branch tip changed; fetch and review again.",
                "invalid_tag": "Remote Tag creation blocked: the supplied name is invalid.",
                "tag_exists": "Remote Tag creation failed: that name already exists; nothing was changed.",
                "github_write_uncertain": "Remote Tag result is uncertain; inspect GitHub before retrying.",
                "github_auth_failed": "Remote Tag creation failed: GitHub authentication was rejected.",
                "github_auth_required": "Remote Tag creation failed: connect to GitHub first.",
            }.get(error.code, f"Remote Tag creation failed ({error.code}).")
            outcome = "warning" if error.code in ("branch_changed", "tag_exists", "github_write_uncertain") else "error"
            self._record("tag/create", outcome, detail)
            raise

    def compare(self, base, source):
        self.comparison = self.inspection = None
        tracked = {item["name"] for item in self.branches}
        online_only = not self.fetched
        if not online_only and not self._branch_fresh():
            raise DesktopBackendError("fetch_required", "Tracking branches changed; refresh before comparing.")
        names = tracked
        if online_only:
            names = self._online_heads
            if names is None:
                names = {item["name"] for item in self._branch_display["branches"]}
        if base not in names or source not in names:
            raise DesktopBackendError("branch_unverified", "Choose both branches from the current remote branch list.")
        if base == source:
            raise DesktopBackendError("invalid_branch", "Base and source branches must be different.")
        try:
            result = self._api().compare(self.repository, base, source)
        except github_api.APIError as error:
            self._raise_api_error(error)
        result["default_title"] = github_api.build_default_title(result.get("commits", []), base, source)
        result["default_body"] = github_api.build_default_body(
            result.get("commits", []), result.get("files", []), base, source,
            result.get("base_sha", ""), result.get("source_sha", ""),
            truncated=not result.get("complete", False))
        if online_only:
            self._check_checkout()
            result["online_only"] = True
        else:
            result["source_commits"], result["source_commits_truncated"] = self._source_commit_log(source)
            (result["base_only_commits"], result["base_only_commits_truncated"],
             result["source_only_commits"], result["source_only_commits_truncated"]) = \
                self._diverged_commit_logs(base, source)
            if not self._branch_fresh():
                raise DesktopBackendError("fetch_required", "Tracking branches changed; Fetch before comparing again.")
        self.comparison = result
        self.inspection = None
        self.reviewer_candidates.clear()
        self.copilot_reviewer_available = False
        self._record("compare", "ok" if result.get("complete") else "incomplete",
                     f"Remote comparison returned {len(result.get('files', []))} files and "
                     f"{len(result.get('commits', []))} commits.")
        return result

    def search_reviewers(self, query):
        if not isinstance(query, str) or not query.strip():
            raise DesktopBackendError("invalid_query", "Enter a GitHub login or name to search.")
        if "copilot" in query.casefold():
            special = {
                "login": COPILOT_REVIEWER_ALIAS,
                "name": "GitHub Copilot code review (special reviewer)",
                "kind": "copilot",
            }
            self.reviewer_candidates.add(special["login"])
            self.copilot_reviewer_available = True
            self._record("reviewers/search", "ok", "Copilot code-review option displayed as a special candidate.")
            return {"reviewers": [special], "next_cursor": None, "complete": True}
        try:
            result = self._api().reviewers(self.repository, query.strip())
        except github_api.APIError as error:
            self._record("reviewers/search", "error", f"Reviewer search failed ({error.code}).")
            self._raise_api_error(error)
        except DesktopBackendError as error:
            self._record("reviewers/search", "error", f"Reviewer search failed ({error.code}).")
            raise
        self.reviewer_candidates.update(item["login"] for item in result.get("reviewers", []))
        self._record("reviewers/search", "ok",
                     f"Returned {len(result.get('reviewers', []))} assignable reviewers.")
        return result

    def load_settings(self):
        path = preferences_store.install_path(__file__)
        try:
            settings = preferences_store.read_preferences(path)
        except preferences_store.PreferencesError as error:
            if error.code == "github_app_unconfigured":
                return {"draft": {}, "branch_selection": None, "reviewer_selection": None, "tag_rules": {}}
            raise DesktopBackendError(error.code, str(error)) from None
        draft = settings.get("desktop_pr_workflow", {})
        selection = next((item for item in settings.get("desktop_branch_selections", [])
                          if self.repository and item["repository"].casefold() == self.repository.casefold()), None)
        reviewer_selection = next((item for item in settings.get("desktop_reviewer_selections", [])
                                   if self.repository and item["repository"].casefold() == self.repository.casefold()), None)
        return {"draft": draft if isinstance(draft, dict) else {}, "branch_selection": selection,
                "reviewer_selection": reviewer_selection,
                "tag_rules": settings.get("desktop_tag_rules", {})}

    def remember_branch_selection(self, base, source):
        if not self.repository or not self._branch_fresh():
            raise DesktopBackendError("fetch_required", "Fetch the selected repository before saving its branches.")
        names = {item["name"] for item in self.branches}
        for branch in (base, source):
            if not isinstance(branch, str) or (branch and (
                    not github_api._branch_valid(branch) or branch not in names)):
                raise DesktopBackendError("branch_unverified", "Choose branches from the fetched origin refs.")
            if github_api.contains_secret(branch):
                raise DesktopBackendError("preferences_invalid", "A branch name contains credential-like content and was not saved.")
        selection = {"repository": self.repository, "base_branch": base, "source_branch": source}
        try:
            preferences_store.save_preferences({"desktop_branch_selections": [selection]},
                                               preferences_store.install_path(__file__))
        except preferences_store.PreferencesError as error:
            self._record("settings/branches", "warning", "Could not save the selected branches.")
            raise DesktopBackendError(error.code, str(error)) from None
        self._record("settings/branches", "ok", "Selected branches saved locally for this repository.")
        return {"saved": True}

    def save_settings(self, draft):
        if not isinstance(draft, dict):
            raise DesktopBackendError("preferences_invalid", "The saved PR settings are invalid.")
        allowed = {"repository", "base_branch", "source_branch", "title", "body",
                   "reviewers", "local_repository_path"}
        if set(draft) - allowed:
            raise DesktopBackendError("preferences_invalid", "The saved PR settings contain unsupported fields.")
        if (any(not isinstance(draft.get(key, ""), str) or len(draft.get(key, "")) > limit
                for key, limit in (("repository", 200), ("base_branch", 255),
                                   ("source_branch", 255), ("title", 256), ("body", 60000),
                                   ("local_repository_path", 4096)))
                or not isinstance(draft.get("reviewers", []), list)
                or len(draft.get("reviewers", [])) > 50
                or any(not isinstance(login, str) or len(login) > 39
                       for login in draft.get("reviewers", []))):
            raise DesktopBackendError("preferences_invalid", "The saved PR settings contain invalid values.")
        if github_api.contains_secret(draft.get("title", "")) or github_api.contains_secret(draft.get("body", "")):
            raise DesktopBackendError("content_contains_secret", "Remove credential-like content before saving the draft.")
        repository = draft.get("repository", "")
        if not self.repository or repository.casefold() != self.repository.casefold():
            raise DesktopBackendError(
                "repository_unverified", "Connect the draft's repository before saving its reviewers.")
        reviewer_selection = {"repository": self.repository,
                              "reviewers": list(draft.get("reviewers", []))}
        path = preferences_store.install_path(__file__)
        try:
            preferences_store.save_preferences({
                "desktop_pr_workflow": draft,
                "desktop_reviewer_selections": [reviewer_selection],
            }, path)
            saved = preferences_store.read_preferences(path)
        except preferences_store.PreferencesError as error:
            raise DesktopBackendError(error.code, str(error)) from None
        saved_reviewers = next((item for item in saved.get("desktop_reviewer_selections", [])
                                if item["repository"].casefold() == self.repository.casefold()), None)
        self._record("settings/save", "ok", "Local PR settings and repository reviewers saved without credentials.")
        return {"draft": saved.get("desktop_pr_workflow", {}),
                "reviewer_selection": saved_reviewers}

    def remember_local_repository_path(self, path):
        if not isinstance(path, str) or not path.strip() or len(path) > 4096:
            raise DesktopBackendError("preferences_invalid", "The selected local directory path is invalid.")
        preferences_path = preferences_store.install_path(__file__)
        try:
            try:
                settings = preferences_store.read_preferences(preferences_path)
            except preferences_store.PreferencesError as error:
                if error.code != "github_app_unconfigured":
                    raise
                settings = {}
            workflow = settings.get("desktop_pr_workflow", {})
            if not isinstance(workflow, dict):
                workflow = {}
            workflow = {**workflow, "local_repository_path": path}
            preferences_store.save_preferences(
                {"desktop_pr_workflow": workflow}, preferences_path)
        except preferences_store.PreferencesError as error:
            raise DesktopBackendError(error.code, str(error)) from None
        self._record("settings/save", "ok", "Last selected directory saved locally.")
        return {"saved": True}

    def _comparison_matches(self, comparison, base, source):
        if (not comparison or comparison is not self.comparison or not comparison.get("complete")
                or comparison.get("repository") != self.repository):
            return False
        if comparison.get("online_only"):
            self._check_checkout()
            names = self._online_heads
            if names is None:
                names = {item["name"] for item in self._branch_display["branches"]}
        else:
            if not self._branch_fresh():
                return False
            names = {item["name"] for item in self.branches}
        return (comparison.get("base") == base and comparison.get("source") == source
                and base in names and source in names and base != source
                and all(isinstance(comparison.get(key), str) and _SHA.fullmatch(comparison[key].lower())
                        and comparison[key] != _ZERO for key in ("base_sha", "source_sha")))

    def inspect(self, base, source):
        self.inspection = None
        comparison = self.comparison
        if not self._comparison_matches(comparison, base, source):
            raise DesktopBackendError("comparison_stale", "Compare the selected remote branches before inspecting PRs.")
        try:
            result = self._api().inspect(self.repository, base, source)
        except github_api.APIError as error:
            self._raise_api_error(error)
        if not self._comparison_matches(comparison, base, source):
            raise DesktopBackendError("comparison_stale", "Tracking branches changed while checking for open PRs.")
        self.inspection = {"base": base, "source": source, **result}
        self._record("pull-requests/inspect", "ok",
                     "Matching open PR found." if result.get("exists") else "No matching open PR found.")
        return result

    def create(self, base, source, title, body, reviewers, *, confirmed=False):
        if confirmed is not True:
            raise DesktopBackendError("confirmation_required", "Review and confirm the pull request before creating it.")
        self._record("pull-requests/create", "started", "PR create confirmed; validating current state before the GitHub request.")
        try:
            comparison = self.comparison
            inspection = self.inspection
            if not self._comparison_matches(comparison, base, source) or not comparison.get("complete"):
                raise DesktopBackendError("comparison_stale", "Run a complete remote comparison before creating a PR.")
            if not inspection or inspection.get("base") != base or inspection.get("source") != source:
                raise DesktopBackendError("inspection_required", "Inspect for an existing PR before creating one.")
            if inspection.get("exists"):
                self._record("pull-requests/create", "skipped", "A matching open PR already exists.")
                return {"created": False, "existing": inspection.get("pull_request")}
            if type(comparison.get("ahead_by")) is not int or comparison["ahead_by"] <= 0:
                raise DesktopBackendError("no_changes", "The source branch has no new commits to include in a pull request.")
            if (not isinstance(reviewers, list) or len(reviewers) > 50
                    or any(not isinstance(login, str) or login not in self.reviewer_candidates for login in reviewers)):
                raise DesktopBackendError(
                    "reviewers_unverified", "Select reviewers returned by the repository-scoped search.")
            copilot_login = COPILOT_REVIEWER_ALIAS
            copilot_requested = copilot_login in reviewers
            if copilot_requested and not self.copilot_reviewer_available:
                raise DesktopBackendError(
                    "reviewers_unverified", "Search for Copilot again before requesting its review.")
            if github_api.contains_secret(title) or github_api.contains_secret(body):
                raise DesktopBackendError("content_contains_secret", "Remove credential-like content before creating a PR.")
            api = self._api()
            regular_reviewers = [login for login in reviewers if login != copilot_login]
            for login in regular_reviewers:
                try:
                    reviewer_result = api.reviewers(self.repository, login)
                except github_api.APIError as error:
                    self._raise_api_error(error)
                if login not in {item["login"] for item in reviewer_result.get("reviewers", [])}:
                    raise DesktopBackendError("reviewer_validation_failed", "Recheck the reviewer for this repository.")
            try:
                checked_write = False

                def check_before_first_write():
                    nonlocal checked_write
                    if not checked_write and not self._comparison_matches(comparison, base, source):
                        raise DesktopBackendError("comparison_stale", "Tracking branches changed before the PR write.")
                    checked_write = True

                if not self._comparison_matches(comparison, base, source):
                    raise DesktopBackendError("comparison_stale", "Tracking branches changed before the PR write.")
                result = api.create(
                    self.repository, base, source, title, body, regular_reviewers,
                    comparison["base_sha"], comparison["source_sha"], on_write_start=check_before_first_write)
            except github_api.APIError as error:
                # A failed/uncertain write requires a fresh read-only inspection
                # before another explicit attempt can be enabled.
                self.inspection = None
                if error.code in ("branch_changed", "branch_not_found", "comparison_incomplete"):
                    self.comparison = None
                self._raise_api_error(error)
            self.inspection = None
            if (result.get("reviewers") or {}).get("session_invalidated") is True:
                self.sign_out()
                if copilot_requested:
                    # Do not try another review with a credential just rejected
                    # by GitHub. Keep both outcomes in the existing payload.
                    result["copilot_review"] = {
                        "requested": True, "confirmed": False, "error_code": "github_auth_failed",
                    }
            elif copilot_requested and result.get("created") and result.get("pull_request"):
                pull_number = result["pull_request"].get("number")
                try:
                    result["copilot_review"] = api.request_copilot_review(self.repository, pull_number)
                except github_api.APIError as error:
                    if error.code == "github_auth_failed":
                        self.sign_out()
                    self._record(
                        "pull-requests/review", "error",
                        f"Copilot review request was not confirmed ({error.code}); inspect the PR.")
                    result["copilot_review"] = {
                        "requested": True, "confirmed": False, "error_code": error.code,
                    }
            self._record("pull-requests/create", "ok" if result.get("created") else "skipped",
                         "Pull request created." if result.get("created") else "No pull request was created.")
            return result
        except DesktopBackendError as error:
            detail = {
                "comparison_stale": "PR creation blocked: comparison is incomplete or stale.",
                "inspection_required": "PR creation blocked: inspect for an existing PR first.",
                "reviewers_unverified": "PR creation blocked: a selected reviewer was not verified for this repository.",
                "reviewer_validation_failed": "PR creation blocked: a selected reviewer is no longer assignable.",
                "content_contains_secret": "PR creation blocked: credential-like content was detected.",
                "github_write_uncertain": "GitHub did not confirm PR creation; inspect GitHub before retrying.",
            }.get(error.code, f"PR creation failed ({error.code}).")
            outcome = "warning" if error.code == "github_write_uncertain" else "error"
            self._record("pull-requests/create", outcome, detail)
            raise
