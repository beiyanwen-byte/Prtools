"""Offline frontend smoke tests for the local web application."""

from __future__ import annotations

import html.parser
import contextlib
import http.client
import io
import json
import os
import re
import shutil
import subprocess
import tempfile
import threading
import time
import unittest
from pathlib import Path
from unittest.mock import patch

import github_api
import launch_web
import server


PROJECT_ROOT = Path(__file__).resolve().parent.parent
ROOT = PROJECT_ROOT / "app"


class _MemoryLog:
    available = False

    def write(self, **kwargs):
        return False


# Real cmd.exe executes the desktop GUI launcher. These local dummy executables
# record each argument separately, never dispatching to WSL, Python or GitHub.
WINDOWS_STUB = r"""
using System;
using System.IO;
using System.Text;
public class AdapterStub {
    public static int Main(string[] args) {
        string name = Path.GetFileNameWithoutExtension(
            System.Diagnostics.Process.GetCurrentProcess().MainModule.FileName);
        using (var file = new StreamWriter(Environment.GetEnvironmentVariable("SMOKE_ARGS"), true)) {
            file.WriteLine(name);
            foreach (string arg in args)
                file.WriteLine(Convert.ToBase64String(Encoding.UTF8.GetBytes(arg)));
            file.WriteLine("-");
        }
        if (name.Equals("wsl", StringComparison.OrdinalIgnoreCase) &&
            Array.IndexOf(args, "wslpath") >= 0) {
            Console.WriteLine("/tmp/project with spaces/");
            return 0;
        }
        return 37;
    }
}
"""


class _PageParser(html.parser.HTMLParser):
    def __init__(self):
        super().__init__()
        self.ids = []
        self.controls = []

    def handle_starttag(self, tag, attrs):
        values = dict(attrs)
        if "id" in values:
            self.ids.append(values["id"])
        if tag in {"input", "select", "textarea", "button"} and values.get("id"):
            self.controls.append(values["id"])


NODE_SMOKE = r"""
const fs = require('fs');
const vm = require('vm');
const assert = require('assert');

const scenario = process.env.SMOKE_SCENARIO || 'authenticated';

class Element {
  constructor(id = '') {
    this.id = id;
    this.listeners = {};
    this.children = [];
    this.options = [];
    this.value = '';
    this.textContent = '';
    this.hidden = false;
    this.disabled = false;
    this.attributes = {};
    this.dataset = {};
    this.className = '';
    this.tabIndex = 0;
  }
  addEventListener(name, fn) { (this.listeners[name] ||= []).push(fn); }
  async dispatch(name, extras = {}) {
    const event = { preventDefault() {}, key: '', ...extras };
    for (const fn of this.listeners[name] || []) await fn(event);
  }
  append(...nodes) {
    this.children.push(...nodes);
    if (this.id === 'repo' || this.id === 'base' || this.id === 'source') {
      this.options = this.children.slice();
    }
  }
  replaceChildren(...nodes) {
    this.children = nodes;
    if (this.id === 'repo' || this.id === 'base' || this.id === 'source') {
      this.options = nodes.slice();
      this.value = '';
    }
  }
  setAttribute(name, value) { this.attributes[name] = String(value); }
  removeAttribute(name) { delete this.attributes[name]; }
  focus() {}
}
class FakeOption extends Element {
  constructor(text, value) { super(); this.textContent = text; this.value = value; }
}
class FakeBroadcastChannel {
  addEventListener() {}
  postMessage() {}
}

const ids = `appPanel status statusText loggingWarning authStateMessage accountName signin cancelSignin
retrySession signout loadRepos moreRepos repo base source moreBranches compare comparisonSummary fileList
patch title body reviewerQuery searchReviewers moreReviewers reviewerStatus candidateList selectedReviewers
saveDraft inspectionSummary inspectionLink createSummary createLink reviewerOutcome inspect create
confirmationPanel confirmationRepository confirmationBase confirmationSource confirmationShas
confirmationInspection confirmationReviewers confirmationTitle confirmationBody confirmCreate
cancelCreate remoteDraftNotice
stopService readLogs activityList logPersistence devicePanel deviceCode verifyLink repoPageStatus
branchPageStatus workflowPanel activityPanel`.trim().split(/\s+/);
const elements = {};
const requestedIds = [];
const tabs = ['workflow', 'activity'].map(name => {
  const e = new Element(`${name}Tab`);
  e.dataset.tab = name;
  return e;
});
const panels = ['workflow', 'activity'].map(name => {
  const e = new Element(`${name}Panel`);
  e.dataset.panel = name;
  return e;
});
const document = {
  getElementById(id) {
    requestedIds.push(id);
    return elements[id] ||= new Element(id);
  },
  createElement() { return new Element(); },
  querySelectorAll(selector) {
    if (selector === '[data-tab]') return tabs;
    if (selector === '[data-panel]') return panels;
    return [];
  },
};

const statusByScenario = {
  authenticated: {state: 'authenticated', authenticated: true, account: 'synthetic-user', generation: 1, csrf: 'synthetic-csrf', reauth_reason: null, persistent_logging: true},
  signed_out: {state: 'signed_out', authenticated: false, account: null, generation: 1, csrf: 'synthetic-csrf', reauth_reason: null, persistent_logging: true},
  reauth_required: {state: 'reauth_required', authenticated: false, account: null, generation: 1, csrf: 'synthetic-csrf', reauth_reason: 'saved authorization is unusable', persistent_logging: true},
  verification_unavailable: {state: 'verification_unavailable', authenticated: false, account: null, generation: 1, csrf: 'synthetic-csrf', reauth_reason: null, persistent_logging: true},
  storage_error: {state: 'storage_error', authenticated: false, account: null, generation: 1, csrf: 'synthetic-csrf', reauth_reason: null, persistent_logging: false},
};
const status = statusByScenario[scenario];
if (!status) throw new Error(`Unknown scenario: ${scenario}`);

const replies = {
  'session/status': status,
  'preferences/load': {draft: {repository: 'sample/repo', base_branch: 'main', source_branch: 'feature', title: '<script>not markup</script>', body: '', reviewers: []}},
  'repositories/list': {repositories: [{full_name: 'sample/repo', owner: 'sample', name: 'repo', private: true}], page: 1, next_page: null, complete: true},
  'repositories/branches': {repository: 'sample/repo', branches: [{name: 'main', sha: 'a'.repeat(40)}, {name: 'feature', sha: 'b'.repeat(40)}], page: 1, next_page: null, complete: true},
  'reviewers/search': {reviewers: [{login: 'reviewer-one', name: '<img src=x onerror=alert(1)>'}], next_cursor: null, complete: true},
  'comparison/run': {repository: 'sample/repo', base: 'main', source: 'feature', status: 'ahead', ahead_by: 1, behind_by: 0, complete: true, revision: 'comparison-revision', base_sha: 'a'.repeat(40), source_sha: 'b'.repeat(40), default_title: 'Synthetic pull request', default_body: 'Generated body', files: [{filename: '<svg onload=alert(1)>', status: 'modified', additions: 1, deletions: 0, patch: '@@ -1 +1 @@\\n-safe\\n+safe', patch_status: 'available'}]},
  'pull-requests/inspect': {exists: false, pull_request: null, revision: 'inspection-revision', comparison_revision: 'comparison-revision'},
  'pull-requests/create': {created: true, pull_request: {number: 17, url: 'https://github.com/sample/repo/pull/17', title: 'Synthetic'}, reviewers: {requested: true, confirmed: true, failed_count: 0}},
};

const requests = [];
async function fetch(url, options) {
  const action = url.replace('/api/v1/', '');
  const body = JSON.parse(options.body);
  requests.push({action, body, headers: options.headers});
  const data = replies[action];
  if (!data) throw new Error(`Unexpected mock action: ${action}`);
  return {ok: true, status: 200, async json() { return {ok: true, data}; }};
}
const context = {
  document, fetch, Option: FakeOption, BroadcastChannel: FakeBroadcastChannel,
  crypto: {getRandomValues(bytes) { bytes.fill(7); return bytes; }},
  window: {confirm() { return true; }},
  console, setTimeout, clearTimeout,
};
vm.runInNewContext(fs.readFileSync(process.argv[1], 'utf8'), context);

async function settle() {
  for (let i = 0; i < 8; i += 1) await new Promise(resolve => setImmediate(resolve));
}

function collectText(node, out) {
  if (!node) return;
  out.push(node.textContent || '');
  out.push(node.value || '');
  for (const child of node.children || []) collectText(child, out);
}

(async () => {
  await settle();

  assert.deepStrictEqual(
    requestedIds.filter(id => id.toLowerCase().startsWith('bootstrap')), [],
    'page must not look up any startup-code element');
  const statusRequests = requests.filter(item => item.action === 'session/status');
  assert(statusRequests.length >= 1, 'page must call session/status on load');
  for (const request of statusRequests) {
    assert.strictEqual(request.headers['X-PRTool-CSRF'], undefined,
      'session/status must be callable before CSRF is known');
  }
  assert.strictEqual(document.getElementById('appPanel').hidden, false);

  const texts = [];
  for (const element of Object.values(elements)) collectText(element, texts);
  assert.strictEqual(texts.some(text => text.includes('synthetic-csrf')), false,
    'CSRF must stay in the JavaScript closure, never in the DOM');
  assert.strictEqual(JSON.stringify(requests.map(item => item.body)).includes('synthetic-csrf'), false,
    'CSRF must never be sent in a request body');

  if (scenario === 'authenticated') {
    assert.strictEqual(elements.accountName.textContent, 'Signed in as synthetic-user / 已登录 synthetic-user');
    assert.strictEqual(elements.signin.disabled, true);
    assert.strictEqual(elements.retrySession.hidden, true);
    assert.strictEqual(elements.loadRepos.disabled, false);
    assert.strictEqual(elements.repo.disabled, false);
    assert.strictEqual(elements.title.value, '<script>not markup</script>');
    assert.strictEqual(elements.repo.value, 'sample/repo');
    assert.strictEqual(elements.base.value, 'main');
    assert.strictEqual(elements.source.value, 'feature');

    const protectedRequest = requests.find(item => item.action === 'repositories/list');
    assert(protectedRequest, 'authenticated page must load repositories');
    assert.strictEqual(protectedRequest.headers['X-PRTool-CSRF'], 'synthetic-csrf');
    assert.strictEqual(protectedRequest.headers['X-PRTool-Request'], '1');
    assert.strictEqual(protectedRequest.headers['Content-Type'], 'application/json');

    elements.reviewerQuery.value = 'reviewer';
    await elements.searchReviewers.dispatch('click');
    await settle();
    assert.strictEqual(elements.candidateList.children[0].textContent, 'reviewer-one — <img src=x onerror=alert(1)>');
    await elements.candidateList.children[0].dispatch('click');
    elements.title.value = 'Synthetic pull request';
    elements.body.value = 'Offline smoke test.';
    await elements.compare.dispatch('click');
    await settle();
    assert.strictEqual(elements.fileList.children[0].children[0].textContent.startsWith('<svg onload='), true);
    await elements.fileList.children[0].children[0].dispatch('click');
    assert.strictEqual(elements.patch.textContent.startsWith('@@ -1 +1 @@'), true);
    await elements.inspect.dispatch('click');
    await settle();
    assert.strictEqual(elements.create.disabled, false);
    await elements.create.dispatch('click');
    await settle();
    assert.strictEqual(elements.confirmationPanel.hidden, false);
    assert.strictEqual(elements.confirmationTitle.textContent, 'Synthetic pull request');
    assert.strictEqual(elements.confirmationShas.textContent, 'aaaaaaa...bbbbbbb');
    await elements.confirmCreate.dispatch('click');
    await settle();
    const createRequest = requests.find(item => item.action === 'pull-requests/create');
    assert(createRequest);
    assert.strictEqual(createRequest.body.confirmed, true);
    assert.strictEqual(createRequest.body.comparison_revision, 'comparison-revision');
    assert.strictEqual(createRequest.body.inspection_revision, 'inspection-revision');
    assert.match(createRequest.body.attempt_id, /^[A-Za-z0-9_-]{16,128}$/);
    assert.deepStrictEqual(createRequest.body.reviewers, ['reviewer-one']);
    assert.strictEqual(elements.createLink.href, 'https://github.com/sample/repo/pull/17');
  } else if (scenario === 'signed_out') {
    assert.strictEqual(elements.accountName.textContent, 'Not signed in / 尚未登录');
    assert.strictEqual(elements.signin.disabled, false);
    assert.strictEqual(elements.retrySession.hidden, true);
    assert.strictEqual(elements.loadRepos.disabled, true);
    assert.strictEqual(elements.repo.disabled, true);
    assert.strictEqual(elements.title.disabled, true);
    assert.match(elements.authStateMessage.textContent, /does not grant GitHub authorization/);
    assert.strictEqual(requests.some(item => item.action === 'repositories/list'), false);
  } else if (scenario === 'reauth_required') {
    assert.strictEqual(elements.signin.disabled, false);
    assert.strictEqual(elements.retrySession.hidden, true);
    assert.strictEqual(elements.loadRepos.disabled, true);
    assert.match(elements.authStateMessage.textContent, /must be renewed/);
    assert.match(elements.authStateMessage.textContent, /saved authorization is unusable/);
    assert.strictEqual(requests.some(item => item.action === 'repositories/list'), false);
  } else if (scenario === 'verification_unavailable') {
    assert.strictEqual(elements.signin.disabled, true);
    assert.strictEqual(elements.retrySession.hidden, false);
    assert.strictEqual(elements.retrySession.disabled, false);
    assert.strictEqual(elements.loadRepos.disabled, true);
    assert.match(elements.authStateMessage.textContent, /could not be reached/);
    const before = requests.filter(item => item.action === 'session/status').length;
    await elements.retrySession.dispatch('click');
    await settle();
    const after = requests.filter(item => item.action === 'session/status').length;
    assert(after > before, 'retry must call session/status again');
    assert.strictEqual(elements.loadRepos.disabled, true);
  } else if (scenario === 'storage_error') {
    assert.strictEqual(elements.signin.disabled, true);
    assert.strictEqual(elements.retrySession.hidden, true);
    assert.strictEqual(elements.loadRepos.disabled, true);
    assert.match(elements.authStateMessage.textContent, /could not be read or written safely/);
    assert.strictEqual(requests.some(item => item.action === 'repositories/list'), false);
  } else {
    throw new Error(`Unhandled scenario: ${scenario}`);
  }

  process.stdout.write(JSON.stringify({requests: requests.map(item => item.action)}));
})().catch(error => { console.error(error.stack || error); process.exitCode = 1; });
"""


class WebSmokeTests(unittest.TestCase):
    def test_html_controls_have_unique_ids_and_accessible_landmarks(self):
        parser = _PageParser()
        parser.feed((ROOT / "index.html").read_text(encoding="utf-8"))
        duplicates = {item for item in parser.ids if parser.ids.count(item) > 1}
        self.assertFalse(duplicates, f"duplicate HTML ids: {sorted(duplicates)}")
        self.assertNotIn("bootstrapForm", parser.ids)
        self.assertNotIn("bootstrapPanel", parser.ids)
        self.assertNotIn("bootstrapCode", parser.ids)
        self.assertFalse(
            [item for item in parser.ids if item.lower().startswith("bootstrap")],
            "startup-code UI must not exist in direct-entry mode",
        )
        for control in ("repo", "base", "source", "title", "body", "reviewerQuery",
                        "compare", "inspect", "create", "stopService", "retrySession",
                        "signin"):
            self.assertIn(control, parser.controls)
        html = (ROOT / "index.html").read_text(encoding="utf-8")
        self.assertIn('aria-live="polite"', html)
        self.assertIn('role="tablist"', html)
        self.assertIn('name="viewport"', html)
        self.assertIn('id="fileList"', html)
        self.assertIn('id="activityList"', html)
        self.assertIn("does not grant GitHub authorization", html)
        self.assertIn("不会授予 GitHub 授权", html)

    def test_frontend_avoids_persistent_auth_storage_and_unsafe_html(self):
        source = (ROOT / "app.js").read_text(encoding="utf-8")
        for forbidden in ("localStorage", "sessionStorage", "indexedDB",
                          "innerHTML", "outerHTML", "insertAdjacentHTML"):
            self.assertNotIn(forbidden, source)
        self.assertNotIn("bootstrap", source.lower())
        self.assertIn("textContent", source)
        self.assertIn("BroadcastChannel", source)
        self.assertIn("session/status", source)
        self.assertIn("X-PRTool-CSRF", source)
        self.assertRegex(source, r"comparison_revision:\s*snapshot\.revision")
        self.assertRegex(source, r"inspection_revision:\s*inspection\.revision")
        self.assertRegex(source, r"attempt_id:\s*attemptId")

    @unittest.skipUnless(shutil.which("node"), "Node.js is not installed")
    def test_javascript_syntax(self):
        result = subprocess.run(
            ["node", "--check", str(ROOT / "app.js")],
            capture_output=True, text=True, timeout=15, check=False,
        )
        self.assertEqual(result.returncode, 0, result.stderr)

    @unittest.skipUnless(shutil.which("node"), "Node.js is not installed")
    def test_mock_browser_direct_entry_states_and_flow(self):
        scenarios = ("authenticated", "signed_out", "reauth_required",
                     "verification_unavailable", "storage_error")
        observed = {}
        for scenario in scenarios:
            with self.subTest(scenario=scenario):
                env = dict(os.environ, SMOKE_SCENARIO=scenario)
                result = subprocess.run(
                    ["node", "-e", NODE_SMOKE, str(ROOT / "app.js")],
                    capture_output=True, text=True, timeout=30, check=False, env=env,
                )
                self.assertEqual(result.returncode, 0, result.stderr)
                data = json.loads(result.stdout)
                observed[scenario] = data["requests"]
                self.assertIn("session/status", data["requests"])
                self.assertNotIn("bootstrap", data["requests"])
        self.assertIn("repositories/list", observed["authenticated"])
        for scenario in ("signed_out", "reauth_required",
                         "verification_unavailable", "storage_error"):
            self.assertNotIn("repositories/list", observed[scenario])
        flow = observed["authenticated"]
        self.assertIn("comparison/run", flow)
        self.assertIn("pull-requests/inspect", flow)
        self.assertIn("pull-requests/create", flow)
        self.assertNotIn("comparison/file", flow)


class LauncherLifecycleTests(unittest.TestCase):
    def test_browser_handoffs_use_safe_url_and_fallback_on_failure(self):
        url = "http://127.0.0.1:12345/"
        with patch.object(launch_web, "is_wsl", return_value=False), \
                patch.object(launch_web.webbrowser, "open", return_value=True) as browser:
            self.assertTrue(launch_web.open_browser(url))
            browser.assert_called_once_with(url, new=2, autoraise=True)
        with patch.object(launch_web, "is_wsl", return_value=True), \
                patch.object(launch_web.shutil, "which", side_effect=lambda name: {
                    "wslview": "/mock path/wslview", "cmd.exe": "/mock path/cmd.exe",
                }.get(name)), \
                patch.object(launch_web.subprocess, "run") as process:
            process.side_effect = [
                subprocess.CompletedProcess([], 1), subprocess.CompletedProcess([], 0),
            ]
            self.assertTrue(launch_web.open_browser(url))
            self.assertEqual(process.call_args_list[0].args[0], ["/mock path/wslview", url])
            self.assertEqual(process.call_args_list[1].args[0], ["/mock path/cmd.exe", "/c", "start", "", url])
        with patch.object(launch_web, "is_wsl", return_value=True), \
                patch.object(launch_web.shutil, "which", return_value=None), \
                patch.object(launch_web.subprocess, "run") as process:
            self.assertFalse(launch_web.open_browser(url))
            process.assert_not_called()

    def test_foreground_local_http_and_failed_opener_shutdown(self):
        created = []
        output = io.StringIO()
        create_server = server.create_server
        with tempfile.TemporaryDirectory() as temp:
            def create(port):
                self.assertEqual(port, 0)
                service = create_server(
                    port, preferences_path=Path(temp) / "preferences.json",
                    logger=_MemoryLog(),
                )
                created.append(service)
                return service

            def post(connection, service, action, payload, extra=None):
                headers = {
                    "Host": service.expected_origin.removeprefix("http://"),
                    "Origin": service.expected_origin,
                    "Content-Type": "application/json",
                    "X-PRTool-Request": "1",
                }
                headers.update(extra or {})
                connection.request("POST", "/api/v1/" + action, json.dumps(payload), headers)
                response = connection.getresponse()
                data = json.loads(response.read())
                self.assertEqual(response.status, 200, data)
                return response, data["data"]

            def open_failed(url):
                service = created[0]
                self.assertEqual(url, service.expected_origin + "/")
                self.assertNotIn("?", url)
                self.assertNotIn("#", url)
                self.assertEqual(service.server_address[0], "127.0.0.1")
                self.assertGreater(service.server_port, 0)
                return False

            result = []
            with patch.object(launch_web.server, "create_server", side_effect=create), \
                    patch.object(launch_web, "open_browser", side_effect=open_failed), \
                    patch.object(github_api, "GitHubAPI", side_effect=AssertionError("unexpected GitHub access")), \
                    patch.object(github_api, "begin_device_flow", side_effect=AssertionError("unexpected GitHub access")), \
                    contextlib.redirect_stdout(output):
                thread = threading.Thread(target=lambda: result.append(launch_web.run()), daemon=True)
                thread.start()
                try:
                    # The mocked opener is invoked synchronously after the socket binds.
                    # Poll only local service readiness, with a bounded wait.
                    for _ in range(100):
                        if created and "could not be opened" in output.getvalue():
                            break
                        threading.Event().wait(0.05)
                    self.assertTrue(created)
                    service = created[0]
                    self.assertTrue(thread.is_alive(), "launcher must remain in foreground")
                    self.assertIn("could not be opened automatically", output.getvalue())
                    self.assertEqual(
                        output.getvalue().splitlines()[0],
                        f"GitHub PR Tool: {service.expected_origin}/",
                    )
                    conn = http.client.HTTPConnection("127.0.0.1", service.server_port, timeout=5)
                    try:
                        conn.request("GET", "/")
                        response = conn.getresponse()
                        self.assertEqual(response.status, 200)
                        page = response.read()
                        self.assertIn(b"<!doctype html>", page.lower())
                        cookie = response.getheader("Set-Cookie").split(";", 1)[0]
                        self.assertTrue(cookie.startswith("prtool_session="), cookie)
                        self.assertIsNotNone(service.session)
                        _, data = post(conn, service, "session/status", {}, {"Cookie": cookie})
                        self.assertIn("csrf", data)
                        post(conn, service, "service/stop", {"confirm": True},
                             {"Cookie": cookie, "X-PRTool-CSRF": data["csrf"]})
                    finally:
                        conn.close()
                    thread.join(10)
                    self.assertFalse(thread.is_alive(), "service did not stop")
                    self.assertEqual(result, [0])
                    self.assertIsNone(service.session)
                    self.assertEqual(service.socket.fileno(), -1)
                    self.assertFalse((Path(temp) / "preferences.json").exists())
                finally:
                    if thread.is_alive() and created:
                        created[0].shutdown()
                        thread.join(10)


@unittest.skipUnless(os.name == "nt", "requires Windows cmd.exe and PowerShell")
class WindowsAdapterTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.temp = tempfile.TemporaryDirectory(prefix="pr adapter stubs ")
        cls.directory = Path(cls.temp.name)
        source = cls.directory / "stub.cs"
        source.write_text(WINDOWS_STUB, encoding="utf-8")
        env = os.environ.copy()
        env["SMOKE_STUB_SOURCE"] = str(source)
        env["SMOKE_STUB_EXE"] = str(cls.directory / "wsl.exe")
        result = subprocess.run(
            ["powershell.exe", "-NoProfile", "-NonInteractive", "-Command",
             "Add-Type -Path $env:SMOKE_STUB_SOURCE -OutputAssembly $env:SMOKE_STUB_EXE -OutputType ConsoleApplication"],
            env=env, capture_output=True, text=True, timeout=30, check=False,
        )
        if result.returncode:
            cls.temp.cleanup()
            raise RuntimeError("Cannot compile offline adapter stub: " + result.stderr)

    @classmethod
    def tearDownClass(cls):
        cls.temp.cleanup()

    def execute_adapter(self, adapter, stub_names):
        import base64
        log = self.directory / "arguments.txt"
        log.unlink(missing_ok=True)
        for name in ("pyw", "pythonw"):
            (self.directory / (name + ".exe")).unlink(missing_ok=True)
        for name in stub_names:
            if name != "wsl":
                shutil.copyfile(self.directory / "wsl.exe", self.directory / (name + ".exe"))
        env = os.environ.copy()
        env["SMOKE_ARGS"] = str(log)
        # where searches the current directory and PATH. Keep real py/python
        # outside PATH so native selection cannot run an installed interpreter.
        system32 = os.path.join(os.environ["SystemRoot"], "System32")
        env["PATH"] = os.pathsep.join((str(self.directory), system32,
                                      os.path.join(system32, "WindowsPowerShell", "v1.0")))
        result = subprocess.run(
            '"' + os.environ["COMSPEC"] + '" /d /c call "' + str(adapter) + '"',
            cwd=self.directory, env=env, capture_output=True, text=True, timeout=30, check=False,
        )
        deadline = time.monotonic() + 3
        while not log.exists() and time.monotonic() < deadline:
            time.sleep(.02)
        calls = []
        if log.exists():
            lines = iter(log.read_text(encoding="utf-8").splitlines())
            for name in lines:
                args = []
                for line in lines:
                    if line == "-":
                        break
                    args.append(base64.b64decode(line).decode("utf-8"))
                calls.append((name.lower(), args))
        return result, calls

    def test_native_gui_selection_with_spaces(self):
        with tempfile.TemporaryDirectory(prefix="project with spaces ") as temp:
            adapter = Path(temp) / "launch.cmd"
            shutil.copytree(PROJECT_ROOT / "app", Path(temp) / "app")
            shutil.copyfile(PROJECT_ROOT / "start-desktop.cmd", adapter)
            for stubs, selected in ((("pyw", "pythonw"), "pyw"), (("pythonw",), "pythonw")):
                with self.subTest(selected=selected):
                    result, calls = self.execute_adapter(adapter, stubs)
                    self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
                    expected = [str(adapter.parent / "app" / "desktop_gui.py")]
                    if selected == "pyw":
                        expected.insert(0, "-3")
                    self.assertEqual(calls, [(selected, expected)])

    def test_unc_distro_path_uses_windows_gui_and_preserves_spaces(self):
        root = str(ROOT)
        match = re.match(r"^\\\\wsl(?:\.localhost|\$)\\([^\\]+)\\", root, re.I)
        if not match:
            self.skipTest("project must be on a Windows WSL UNC share")
        with tempfile.TemporaryDirectory(prefix="project with spaces ", dir=PROJECT_ROOT) as temp:
            adapter = Path(temp) / "launch.cmd"
            shutil.copytree(PROJECT_ROOT / "app", Path(temp) / "app")
            shutil.copyfile(PROJECT_ROOT / "start-desktop.cmd", adapter)
            for prefix in ("wsl.localhost", "wsl$"):
                unc = re.sub(r"^\\\\wsl(?:\.localhost|\$)", lambda _: "\\\\" + prefix,
                             str(adapter), flags=re.I)
                if not Path(unc).exists():
                    continue
                with self.subTest(prefix=prefix):
                    result, calls = self.execute_adapter(Path(unc), ("pyw", "pythonw"))
                    self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
                    self.assertEqual(calls, [
                        ("pyw", ["-3", str(Path(unc).parent / "app" / "desktop_gui.py")]),
                    ])


if __name__ == "__main__":
    unittest.main()
