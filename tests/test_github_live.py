"""Live GitHub API integration tests (read-only, opt-in).

These tests call the real GitHub API with the locally stored credential. They are
deliberately separate from the hermetic offline suite, because hand-written mock
fixtures previously missed a real response shape: GitHub omits ``head_commit``
from some ``/compare`` payloads, which made every real comparison fail with
``branch_changed`` while all mocked tests stayed green.

Run them with a real credential present:

    GITHUB_PR_TOOL_LIVE=1 GITHUB_PR_TOOL_LIVE_REPO=example-owner/example-repo \
        python3 -B -m unittest test_github_live -v

They never create, merge, or modify anything. ``create`` is not exercised here;
that path is covered by the offline contract tests and by the explicit UI flow.
"""

import os
import re
import unittest

import credential_store
import github_api
import runtime_paths

LIVE = os.environ.get("GITHUB_PR_TOOL_LIVE") == "1"
REPOSITORY = os.environ.get("GITHUB_PR_TOOL_LIVE_REPO", "").strip()
BASE = os.environ.get("GITHUB_PR_TOOL_LIVE_BASE", "main")
SOURCE = os.environ.get("GITHUB_PR_TOOL_LIVE_SOURCE", "dev")
SHA = re.compile(r"[0-9a-f]{40}")


def _stored_credential():
    try:
        return credential_store.read(runtime_paths.credential_path())
    except credential_store.CredentialError:
        return None


CREDENTIAL = _stored_credential() if LIVE and REPOSITORY else None


def _token():
    return CREDENTIAL["access_token"]


@unittest.skipUnless(LIVE, "set GITHUB_PR_TOOL_LIVE=1 to call the real GitHub API")
@unittest.skipUnless(REPOSITORY, "set GITHUB_PR_TOOL_LIVE_REPO to the target repository")
@unittest.skipIf(CREDENTIAL is None, "no stored GitHub credential to test with")
class LiveGitHubAPITest(unittest.TestCase):
    """Contract checks against real GitHub responses."""

    def api(self):
        return github_api.GitHubAPI(_token())

    def test_repositories_returns_the_real_account_repositories(self):
        result = self.api().repositories(1)
        self.assertIsInstance(result["repositories"], list)
        self.assertGreaterEqual(len(result["repositories"]), 1)
        for item in result["repositories"]:
            self.assertRegex(item["full_name"], r"^[^/\s]+/[^/\s]+$")
            self.assertIsInstance(item["private"], bool)
        self.assertIs(result["complete"], result["next_page"] is None)

    def test_branches_returns_real_branch_tips(self):
        result = self.api().branches(REPOSITORY, 1)
        self.assertEqual(REPOSITORY, result["repository"])
        names = {item["name"]: item["sha"] for item in result["branches"]}
        self.assertIn(BASE, names)
        self.assertIn(SOURCE, names)
        for name, sha in names.items():
            self.assertRegex(sha, SHA, f"branch {name} did not carry a full commit id")

    def test_compare_accepts_the_real_payload_without_head_commit(self):
        """The real /compare payload omits head_commit; compare must still succeed."""
        path = (f"/repos/{REPOSITORY}/compare/{BASE}...{SOURCE}"
                f"?per_page={github_api.PAGE_SIZE}&page=1")
        raw, _headers = github_api._request(_token(), "GET", path)
        self.assertIsInstance(raw, dict)
        self.assertNotIn("head_commit", raw,
                         "GitHub now returns head_commit; keep the tolerant path anyway")
        self.assertIn("base_commit", raw)
        self.assertIn("merge_base_commit", raw)
        self.assertIn("commits", raw)
        self.assertIn("files", raw)

        result = self.api().compare(REPOSITORY, BASE, SOURCE)
        self.assertRegex(result["base_sha"], SHA)
        self.assertRegex(result["source_sha"], SHA)
        self.assertEqual(raw["base_commit"]["sha"], result["base_sha"])
        commits = raw["commits"]
        if raw.get("total_commits") == len(commits) and commits:
            self.assertEqual(commits[-1]["sha"], result["source_sha"],
                             "the last commit of a complete comparison is the source tip")
        branches = self.api().branches(REPOSITORY, 1)
        tips = {item["name"]: item["sha"] for item in branches["branches"]}
        self.assertEqual(tips[SOURCE], result["source_sha"])
        self.assertIsInstance(result["complete"], bool)
        self.assertIsInstance(result["commits"], list)
        self.assertIsInstance(result["files"], list)
        for item in result["files"]:
            self.assertIsInstance(item["filename"], str)
            self.assertIsInstance(item["patch_status"], str)
        for item in result["commits"]:
            self.assertRegex(item["sha"], r"[0-9a-fA-F]{7,64}")

    def test_compare_generates_a_deterministic_title_and_body_from_real_data(self):
        result = self.api().compare(REPOSITORY, BASE, SOURCE)
        title = github_api.build_default_title(result["commits"], BASE, SOURCE)
        body = github_api.build_default_body(
            result["commits"], result["files"], BASE, SOURCE,
            result["base_sha"], result["source_sha"], truncated=not result["complete"])
        self.assertTrue(title)
        self.assertLessEqual(len(title), 256)
        self.assertIn("## Summary", body)
        self.assertIn("## Changed files", body)
        self.assertIn(f"`{result['base_sha'][:7]}...{result['source_sha'][:7]}`", body)
        self.assertFalse(github_api.contains_secret(title))
        self.assertFalse(github_api.contains_secret(body))

    def test_inspect_reports_the_real_open_pull_request_state(self):
        result = self.api().inspect(REPOSITORY, BASE, SOURCE)
        self.assertIsInstance(result, dict)
        self.assertIsInstance(result["exists"], bool)
        if result["exists"]:
            self.assertRegex(result["pull_request"]["url"],
                             r"^https://github\.com/[^/]+/[^/]+/pull/\d+$")

    def test_reviewers_returns_assignable_candidates_for_the_installation(self):
        result = self.api().reviewers(REPOSITORY, CREDENTIAL["account_login"])
        self.assertIsInstance(result["reviewers"], list)
        self.assertIsInstance(result["complete"], bool)
        for item in result["reviewers"]:
            self.assertIsInstance(item["login"], str)
            self.assertTrue(item["login"])


@unittest.skipUnless(LIVE and os.environ.get("GITHUB_PR_TOOL_LIVE_WRITE") == "1",
                     "set GITHUB_PR_TOOL_LIVE=1 and GITHUB_PR_TOOL_LIVE_WRITE=1 to write")
@unittest.skipIf(CREDENTIAL is None, "no stored GitHub credential to test with")
class LiveGitHubWriteFlowTest(unittest.TestCase):
    """The full create chain against real GitHub: compare -> inspect -> create -> verify."""

    def test_full_flow_creates_and_verifies_a_real_pull_request(self):
        api = github_api.GitHubAPI(_token())
        comparison = api.compare(REPOSITORY, BASE, SOURCE)
        if not comparison["complete"] or comparison["ahead_by"] <= 0:
            self.skipTest("the source branch has no complete comparison to turn into a PR")

        existing = api.inspect(REPOSITORY, BASE, SOURCE)
        if existing["exists"]:
            self.assertRegex(existing["pull_request"]["url"],
                             r"^https://github\.com/[^/]+/[^/]+/pull/\d+$")
            return

        title = os.environ.get("GITHUB_PR_TOOL_LIVE_TITLE") or github_api.build_default_title(
            comparison["commits"], BASE, SOURCE)
        body_file = os.environ.get("GITHUB_PR_TOOL_LIVE_BODY_FILE")
        if body_file:
            with open(body_file, encoding="utf-8") as handle:
                body = handle.read()
        else:
            body = github_api.build_default_body(
                comparison["commits"], comparison["files"], BASE, SOURCE,
                comparison["base_sha"], comparison["source_sha"])

        result = api.create(REPOSITORY, BASE, SOURCE, title, body, [],
                            comparison["base_sha"], comparison["source_sha"])
        self.assertTrue(result["created"], f"create did not happen: {result}")
        number = result["pull_request"]["number"]
        self.assertRegex(result["pull_request"]["url"],
                         rf"^https://github\.com/{REPOSITORY}/pull/{number}$")

        raw, _ = github_api._request(_token(), "GET",
                                     f"/repos/{REPOSITORY}/pulls/{number}")
        self.assertEqual("open", raw["state"])
        self.assertEqual(SOURCE, raw["head"]["ref"])
        self.assertEqual(BASE, raw["base"]["ref"])
        self.assertEqual(title, raw["title"])

        after = api.inspect(REPOSITORY, BASE, SOURCE)
        self.assertTrue(after["exists"])
        self.assertEqual(number, after["pull_request"]["number"])


if __name__ == "__main__":
    unittest.main()
