"""Tests of scripts/definitions-triage.py, on a local git repository shaped
like Prowlarr/Indexers: no network, no cargo. Run with `make test-scripts`
(part of `make check`)."""

from __future__ import annotations

import contextlib
import importlib.util
import io
import json
import os
import shutil
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path
from unittest import mock

SCRIPTS = Path(__file__).resolve().parent.parent
REPO = SCRIPTS.parent


def load(name: str, file: str):
    if name in sys.modules:
        return sys.modules[name]
    spec = importlib.util.spec_from_file_location(name, SCRIPTS / file)
    module = importlib.util.module_from_spec(spec)
    sys.modules[spec.name] = module
    spec.loader.exec_module(module)
    return module


dt = load("definitions_triage", "definitions-triage.py")

ENV = dict(os.environ, GIT_AUTHOR_NAME="t", GIT_AUTHOR_EMAIL="t@localhost", GIT_COMMITTER_NAME="t",
           GIT_COMMITTER_EMAIL="t@localhost", GIT_CONFIG_GLOBAL="/dev/null", GIT_CONFIG_NOSYSTEM="1")


def git(repo: Path, *args: str) -> str:
    return subprocess.run(["git", "-C", str(repo), *args], check=True, capture_output=True, text=True,
                          env=ENV).stdout.strip()


class Upstream(unittest.TestCase):
    """Three commits on master: the pin, a change of the definitions (one on
    the list, one added, one removed, one outside them) and a schema 13."""

    def setUp(self):
        self.tmp = Path(tempfile.mkdtemp(prefix="definitions-triage-test-"))
        self.addCleanup(shutil.rmtree, self.tmp)
        work = self.tmp / "work"
        work.mkdir()
        git(work, "init", "-q", "-b", "master")

        def write(rel: str, text: str) -> None:
            (work / rel).parent.mkdir(parents=True, exist_ok=True)
            (work / rel).write_text(text)

        write("definitions/v11/eztv.yml", "id: eztv\nv: 11\n")
        write("definitions/v11/gone.yml", "id: gone\n")
        write("definitions/v11/both.yml", "id: both\nv: 11\n")
        write("definitions/v12/both.yml", "id: both\nv: 12\n")
        write("README.md", "x\n")
        git(work, "add", "-A")
        git(work, "commit", "-q", "-m", "pinned")
        self.pin = git(work, "rev-parse", "HEAD")
        write("definitions/v11/eztv.yml", "id: eztv\nv: 11b\n")
        write("definitions/v12/new.yml", "id: new\n")
        (work / "definitions/v11/gone.yml").unlink()
        write("README.md", "y\n")
        git(work, "add", "-A")
        git(work, "commit", "-q", "-m", "eztv: new domain `x` | <b>")
        self.change = git(work, "rev-parse", "HEAD")
        write("definitions/v13/eztv.yml", "id: eztv\nv: 13\n")
        git(work, "add", "-A")
        git(work, "commit", "-q", "-m", "schema 13")
        self.tip = git(work, "rev-parse", "HEAD")
        self.repo = self.tmp / "Indexers.git"
        subprocess.run(["git", "clone", "-q", "--bare", str(work), str(self.repo)], check=True, env=ENV)
        self.pinfile = self.tmp / "prowlarr-definitions.pin"
        self.pinfile.write_text(f"# a pin\ncommit = {self.pin}\ndate = 2026-12-01T00:00:00Z\nschema = 12\n")
        self.dest = self.tmp / "definitions" / "prowlarr"
        self.dest.mkdir(parents=True)
        (self.dest / "COMMIT").write_text(self.pin + "\n")
        (self.dest / "eztv.yml").write_text("pinned\n")
        patches = [mock.patch.object(dt, "PIN", self.pinfile), mock.patch.object(dt, "DEST", self.dest),
                   mock.patch.dict(os.environ, {"UNARR_CACHE": str(self.tmp / "cache")})]
        for p in patches:
            p.start()
            self.addCleanup(p.stop)
        for var in ("GITHUB_STEP_SUMMARY", "GITHUB_OUTPUT", "GITHUB_RUN_ID"):
            os.environ.pop(var, None)

    def triage(self, *extra: str) -> tuple[dict, str]:
        out = io.StringIO()
        with contextlib.redirect_stdout(out):
            dt.main(["triage", "--repo", str(self.repo), "--out", str(self.tmp / "out"), *extra])
        return json.loads((self.tmp / "out" / "report.json").read_text()), out.getvalue()


class Triage(Upstream):
    def test_the_list_is_the_fixture_s_cardigann_indexers(self):
        names = dt.the_list()
        self.assertIn("eztv", names)
        self.assertIn("limetorrents", names)
        self.assertNotIn("knaben", names)  # a native class, not a definition

    def test_the_changes_since_the_pin_the_list_s_first(self):
        rep, text = self.triage("--target", self.change)
        self.assertEqual(rep["target"]["commit"], self.change)
        self.assertEqual([c["sha"] for c in rep["commits"]], [self.change])
        self.assertEqual([(c["name"], c["on_list"], c["status"]) for c in rep["changed"]],
                         [("eztv", True, "M"), ("gone", False, "D"), ("new", False, "A")])
        self.assertEqual(rep["runs"], {})
        self.assertIn("| `eztv` | yes | changed | 1 |", text)
        self.assertIn("RUN=1", text)
        # Upstream text stays in a code span, its pipes escaped.
        self.assertIn("`eztv: new domain 'x' \\| <b>`", text)

    def test_a_newer_schema_is_warned_of_and_not_counted(self):
        rep, text = self.triage()
        self.assertEqual(rep["target"]["commit"], self.tip)
        self.assertEqual([c["sha"] for c in rep["commits"]], [self.change])
        self.assertIn("schema 13", text)

    def test_nothing_since_the_pin(self):
        rep, text = self.triage("--target", self.pin)
        self.assertEqual(rep["changed"], [])
        self.assertIn("Nothing to do", text)

    def test_the_workflow_is_told_whether_anything_changed(self):
        output = self.tmp / "github-output"
        for target, expect in ((self.pin, "changed=false\nfailed=false\n"),
                               (self.change, "changed=true\nfailed=false\n")):
            output.write_text("")
            with mock.patch.dict(os.environ, {"GITHUB_OUTPUT": str(output)}):
                self.triage("--target", target)
            self.assertEqual(output.read_text(), expect)

    def test_a_target_before_the_pin_is_refused(self):
        self.pinfile.write_text(f"commit = {self.change}\nschema = 12\n")
        with self.assertRaises(SystemExit):
            self.triage("--target", self.pin)

    def test_the_definitions_as_the_server_serves_the_schema(self):
        dest = self.tmp / "flat"
        count = dt.definitions_at(self.repo, self.change, 12, dest)
        self.assertEqual(count, 4)  # eztv, both (v11), both (v12 over it), new
        self.assertEqual(sorted(p.name for p in dest.iterdir()), ["COMMIT", "both.yml", "eztv.yml", "new.yml"])
        self.assertEqual((dest / "both.yml").read_text(), "id: both\nv: 12\n")
        self.assertEqual((dest / "COMMIT").read_text(), self.change + "\n")


class Runs(Upstream):
    def test_the_list_s_run_and_the_sweep_on_their_own_copies(self):
        seen = {}

        def run_tests(name, logs):
            seen[name] = {p.name: p.read_text() for p in self.dest.iterdir()}
            return {"status": "failed" if name == "list" else "ok", "passed": 3, "failed": int(name == "list"),
                    "failures": ["contract_prowlarr::golden_responses_match"] if name == "list" else [], "exit": 0}

        with mock.patch.object(dt, "run_tests", run_tests):
            rep, text = self.triage("--target", self.change, "--run")
        # The list's run: the pinned copy, the list's definition at the target.
        self.assertEqual(seen["list"]["eztv.yml"], "id: eztv\nv: 11b\n")
        self.assertIn("gone.yml", seen["list"])  # not on the list: as pinned
        self.assertNotIn("new.yml", seen["list"])
        # The sweep: everything at the target.
        self.assertIn("new.yml", seen["all"])
        self.assertNotIn("gone.yml", seen["all"])
        # The pinned copy is back where the tests read it.
        self.assertEqual(sorted(p.name for p in self.dest.iterdir()), ["COMMIT", "eztv.yml"])
        self.assertEqual((self.dest / "eztv.yml").read_text(), "pinned\n")
        # The goldens are the old copy's: a difference, not a failure.
        self.assertFalse(dt.failed(rep))
        self.assertIn("| list | `contract_prowlarr` | differs: 3 passed, 1 failed |", text)
        self.assertIn("- list: `contract_prowlarr::golden_responses_match`", text)

    def test_a_definition_the_engine_cannot_read_is_a_failure(self):
        def run_tests(name, logs):
            return {"status": "failed" if name == "all" else "ok", "passed": 0, "failed": int(name == "all"),
                    "failures": [], "exit": 0}

        with mock.patch.object(dt, "run_tests", run_tests):
            rep, _ = self.triage("--target", self.change, "--run")
        self.assertTrue(dt.failed(rep))

    def test_a_run_with_nothing_of_its_own_is_skipped(self):
        with mock.patch.object(dt, "run_tests", side_effect=AssertionError("no test should run")):
            rep, _ = self.triage("--target", self.pin, "--run")
        self.assertEqual(rep["runs"]["list"]["status"], "skipped")
        self.assertEqual(rep["runs"]["all"]["status"], "skipped")
        self.assertFalse(dt.failed(rep))

    def test_the_pinned_copy_comes_back_whatever_happens(self):
        def broken(dest):
            dest.mkdir()
            (dest / "half.yml").write_text("x")
            raise RuntimeError("stopped halfway")

        with self.assertRaises(RuntimeError):
            dt.with_definitions(broken, lambda: None)
        self.assertEqual(sorted(p.name for p in self.dest.iterdir()), ["COMMIT", "eztv.yml"])

    def test_a_copy_left_aside_by_a_killed_run_is_the_pinned_one(self):
        # A run killed during the tests: the pinned copy aside, upstream's in place.
        self.dest.rename(dt.pinned_aside())
        self.dest.mkdir()
        (self.dest / "eztv.yml").write_text("target\n")
        seen = []
        dt.with_definitions(lambda dest: (dest.mkdir(), (dest / "x.yml").write_text("x")),
                            lambda: seen.append(dt.pinned_aside().is_dir()))
        self.assertEqual(seen, [True])
        self.assertFalse(dt.pinned_aside().exists())
        self.assertEqual((self.dest / "eztv.yml").read_text(), "pinned\n")
        self.assertEqual(sorted(p.name for p in self.dest.iterdir()), ["COMMIT", "eztv.yml"])

    def test_the_copy_aside_is_ignored_by_git(self):
        out = subprocess.run(["git", "-C", str(REPO), "check-ignore", "-q",
                              "crates/unarr-core/definitions/.prowlarr.pinned/eztv.yml"])
        self.assertEqual(out.returncode, 0)


def tested(**over) -> dict:
    """A test job's tests.json: green, but for what `over` says of cargo."""
    cargo = {"passed": 9, "failed": 0, "exit": 0, "compile_errors": [], "failed_targets": [], "failures": []}
    return {"cargo": dict(cargo, **over), "scripts": {"exit": 0, "failures": []}, "seconds": 1.0}


def failure(name: str, rerun: str) -> dict:
    return {"name": name, "target": "tests/contract_prowlarr", "args": [], "output": [], "rerun": rerun}


class StillFailing(unittest.TestCase):
    def test_only_what_fails_again_counts(self):
        self.assertEqual(dt.still_failing(tested()), [])
        flaky, broken = failure("flaky", "passed"), failure("broken", "failed")
        self.assertEqual(dt.still_failing(tested(exit=101, failed=1, failures=[flaky])), [])
        self.assertEqual(dt.still_failing(tested(exit=101, failed=2, failures=[flaky, broken])), ["broken"])

    def test_a_run_that_failed_with_no_test_named_is_not_green(self):
        self.assertEqual(dt.still_failing(tested(exit=101)), ["cargo test (exit 101)"])
        scripts = dict(tested(), scripts={"exit": 2, "failures": []})
        self.assertEqual(dt.still_failing(scripts), ["make test-scripts (exit 2)"])


class Issue(Upstream):
    def test_no_issue_without_a_failed_run(self):
        rep, _ = self.triage("--target", self.change)
        out = io.StringIO()
        with contextlib.redirect_stdout(out), mock.patch.object(dt, "_load", side_effect=AssertionError("no API")):
            dt.main(["issue", "--report", str(self.tmp / "out" / "report.json")])
        self.assertIn("no issue", out.getvalue())

    def test_one_issue_unless_one_is_open(self):
        report = self.tmp / "report.json"
        rep, _ = self.triage("--target", self.change)
        rep["runs"] = {"all": {"status": "failed", "passed": 1, "failed": 1, "failures": ["t"]}}
        report.write_text(json.dumps(rep))
        self.check_issue(report, [], "- all: `t`")

    def test_the_tests_that_fail_after_the_recording_open_it_too(self):
        report, results = self.tmp / "report.json", self.tmp / "tested"
        rep, _ = self.triage("--target", self.change)
        rep["runs"] = {"list": {"status": "differs", "passed": 1, "failed": 1, "failures": ["t"]}}
        report.write_text(json.dumps(rep))
        results.mkdir()
        (results / "tests.json").write_text(json.dumps(tested()))
        out = io.StringIO()
        with contextlib.redirect_stdout(out):
            dt.main(["issue", "--report", str(report), "--tested", str(results)])
        self.assertIn("no issue", out.getvalue())
        broken = tested(exit=101, failed=1, failures=[failure("golden_responses_match", "failed")])
        (results / "tests.json").write_text(json.dumps(broken))
        self.check_issue(report, ["--tested", str(results)], "- `golden_responses_match`")

    def check_issue(self, report: Path, extra: list[str], text: str) -> None:
        real = dt._load
        calls, bodies = [], []

        class FakeGitHub:
            def __init__(self, repo, token, api):
                pass

            def open_issue_titled(self, title):
                calls.append(("find", title))
                return open_number

            def call(self, method, path, body=None):
                calls.append((method, path, body["title"]))
                bodies.append(body["body"])
                return {"number": 7}

        checker = mock.Mock(GitHub=FakeGitHub)
        for open_number, expect in ((None, "opened issue #7"), (12, "issue #12 is open")):
            calls.clear()
            out = io.StringIO()
            with contextlib.redirect_stdout(out), mock.patch.object(
                    dt, "_load", lambda name, file: checker if name == "metadata_check" else real(name, file)):
                dt.main(["issue", "--report", str(report), *extra])
            self.assertIn(expect, out.getvalue())
            self.assertEqual(("POST", "/issues", dt.ISSUE_TITLE) in calls, open_number is None)
        self.assertEqual(len(bodies), 1)
        self.assertIn(text, bodies[0])


class ThePin(unittest.TestCase):
    def test_the_shipped_pin_is_read(self):
        pin = dt.read_pin()
        self.assertRegex(pin.commit, r"^[0-9a-f]{40}$")
        self.assertEqual(pin.schema, 12)
        self.assertEqual(dt.schema_dirs(12), ("definitions/v11", "definitions/v12"))

    def test_a_pin_without_a_full_commit_is_refused(self):
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / "x.pin"
            path.write_text("commit = abc\nschema = 12\n")
            with self.assertRaises(SystemExit):
                dt.read_pin(path)


if __name__ == "__main__":
    unittest.main()
