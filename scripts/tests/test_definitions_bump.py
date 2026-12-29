"""Tests of scripts/definitions-bump.py: the plan, which recordings it
writes, the summary, the pull request on a throwaway repository and a
made-up GitHub, and the workflow's chain of jobs. No network, no original,
no cargo. Run with `make test-scripts` (part of `make check`)."""

from __future__ import annotations

import contextlib
import importlib.util
import io
import json
import os
import re
import shutil
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path
from unittest import mock

SCRIPTS = Path(__file__).resolve().parent.parent
REPO = SCRIPTS.parent
REPO_SLUG = "unarr-hq/unarr"


def load(name: str, file: str):
    if name in sys.modules:
        return sys.modules[name]
    spec = importlib.util.spec_from_file_location(name, SCRIPTS / file)
    module = importlib.util.module_from_spec(spec)
    sys.modules[spec.name] = module
    spec.loader.exec_module(module)
    return module


db = load("definitions_bump", "definitions-bump.py")

OLD = "1f" * 20
NEW = "2e" * 20


def report(**over) -> dict:
    """A triage's report that passed: two commits, one definition on the list."""
    rep = {
        "pin": {"commit": OLD, "date": "2026-12-01T03:17:37+01:00", "schema": 12},
        "target": {"commit": NEW, "date": "2026-12-04T01:42:07+01:00"},
        "list": ["eztv"],
        "commits": [{"sha": NEW, "subject": "Update eztv", "paths": []}, {"sha": OLD, "subject": "x", "paths": []}],
        "changed": [{"name": "eztv", "on_list": True, "status": "M", "commits": [NEW], "schemas": ["v11"]},
                    {"name": "periodical", "on_list": False, "status": "D", "commits": [NEW], "schemas": ["v11"]}],
        "runs": {"list": {"status": "ok", "passed": 3, "failed": 0, "failures": []},
                 "all": {"status": "ok", "passed": 1, "failed": 0, "failures": []}},
        "warnings": [],
    }
    rep.update(over)
    return rep


def pull(number: int, ref: str, repo: str = REPO_SLUG) -> dict:
    return {"number": number, "draft": True, "head": {"ref": ref, "repo": {"full_name": repo}}}


class Decide(unittest.TestCase):
    def test_a_triage_that_passed_moves_the_pin_on_a_branch_named_as_claude_md_says(self):
        plan = db.decide(report(), [], [], REPO_SLUG)
        self.assertEqual(plan["action"], "bump")
        self.assertEqual(plan["branch"], f"prowlarr/definitions-{NEW[:12]}")
        self.assertRegex(plan["branch"], r"^prowlarr/[a-z0-9]+(-[a-z0-9]+)+$")
        self.assertNotIn("claude", plan["branch"])
        self.assertEqual((plan["from"]["commit"], plan["to"]["commit"]), (OLD, NEW))

    def test_a_list_that_differs_from_the_old_goldens_is_recorded(self):
        differs = report(runs={"list": {"status": "differs", "failures": ["x"]}, "all": {"status": "ok"}})
        self.assertEqual(db.decide(differs, [], [], REPO_SLUG)["action"], "bump")

    def test_a_definition_the_engine_cannot_read_keeps_the_issue_and_moves_nothing(self):
        failing = report(runs={"list": {"status": "ok"}, "all": {"status": "failed", "failures": ["x"]}})
        plan = db.decide(failing, [], [], REPO_SLUG)
        self.assertEqual(plan["action"], "failed")
        self.assertNotIn("branch", plan)

    def test_nothing_changed_does_nothing(self):
        self.assertEqual(db.decide(report(commits=[], changed=[], runs={}), [], [], REPO_SLUG)["action"], "none")

    def test_a_triage_without_its_tests_moves_nothing(self):
        self.assertEqual(db.decide(report(runs={}), [], [], REPO_SLUG)["action"], "untested")

    def test_one_open_move_at_a_time(self):
        older = pull(90, "prowlarr/definitions-0123456789ab")
        plan = db.decide(report(), [older], [], REPO_SLUG)
        self.assertEqual((plan["action"], plan["pr"]), ("open", 90))

    def test_a_port_a_fork_or_another_branch_does_not_count_as_a_move(self):
        others = [pull(28, "prowlarr/upstream-3.2.0.6000"), pull(91, "prowlarr/definitions-0123456789ab", "x/unarr"),
                  pull(92, "prowlarr/cardigann-engine")]
        self.assertEqual(db.decide(report(), others, [], REPO_SLUG)["action"], "bump")

    def test_a_branch_left_without_its_pull_request_is_not_pushed_over(self):
        plan = db.decide(report(), [], [f"prowlarr/definitions-{NEW[:12]}"], REPO_SLUG)
        self.assertEqual(plan["action"], "branch")

    def test_a_branch_pushed_without_its_pull_request_for_an_older_commit_stops_the_next_ones(self):
        plan = db.decide(report(), [], ["prowlarr/definitions-0123456789ab", "prowlarr/cardigann-engine"], REPO_SLUG)
        self.assertEqual(plan["action"], "branch")
        self.assertIn("prowlarr/definitions-0123456789ab", plan["message"])
        self.assertEqual(db.decide(report(), [], ["prowlarr/cardigann-engine"], REPO_SLUG)["action"], "bump")

    def test_a_report_with_odd_values_is_refused(self):
        for bad in (report(target={"commit": "main", "date": "2026-12-04T01:42:07+01:00"}),
                    report(target={"commit": NEW, "date": "yesterday"}), {"pin": {}}, []):
            with self.assertRaises(SystemExit):
                db.check_report(bad)


class Plan(unittest.TestCase):
    def setUp(self):
        self.tmp = Path(tempfile.mkdtemp(prefix="definitions-bump-plan-"))
        self.addCleanup(shutil.rmtree, self.tmp)

    def run_plan(self, rep: dict, pulls: list) -> tuple[dict, dict]:
        (self.tmp / "report.json").write_text(json.dumps(rep))
        (self.tmp / "pulls.json").write_text(json.dumps(pulls))
        (self.tmp / "branches.json").write_text("[]")
        output = self.tmp / "github-output"
        output.write_text("")
        with mock.patch.dict(os.environ, {"GITHUB_REPOSITORY": REPO_SLUG, "GITHUB_STEP_SUMMARY": ""}), \
                contextlib.redirect_stdout(io.StringIO()):
            db.main(["plan", "--report", str(self.tmp / "report.json"), "--out", str(self.tmp / "out"),
                     "--pulls", str(self.tmp / "pulls.json"), "--branches", str(self.tmp / "branches.json"),
                     "--github-output", str(output)])
        outputs = dict(line.split("=", 1) for line in output.read_text().splitlines())
        return outputs, json.loads((self.tmp / "out" / "plan.json").read_text())

    def test_the_outputs_the_workflow_reads(self):
        outputs, plan = self.run_plan(report(), [])
        self.assertEqual((outputs["action"], outputs["target"], outputs["branch"]),
                         ("bump", NEW, f"prowlarr/definitions-{NEW[:12]}"))
        self.assertEqual((plan["commits"], plan["changed"], plan["listed"]), (2, 2, ["eztv"]))

    def test_an_open_move_is_named(self):
        outputs, _ = self.run_plan(report(), [pull(90, "prowlarr/definitions-0123456789ab")])
        self.assertEqual((outputs["action"], outputs["pr"]), ("open", "90"))

    def test_a_definition_name_that_could_be_markdown_is_not_listed(self):
        rep = report()
        rep["changed"][0]["name"] = "[x](https://example.com)"
        _, plan = self.run_plan(rep, [])
        self.assertEqual(plan["listed"], [])


class Lists(unittest.TestCase):
    def test_every_list_but_the_natives_which_read_no_definition(self):
        ctx = db.bump.Context(app=db.APP, work=Path("/nonexistent"))
        keys = [g.key for g in db.recordable(ctx)]
        self.assertEqual(keys[0], "golden")
        self.assertEqual(sorted(keys), ["engine", "golden", "sync", "writes"])

    def test_the_originals_beside_are_the_pinned_ones(self):
        script = (SCRIPTS / "prowlarr-fixture.sh").read_text()
        for key, variable in db.BESIDE.items():
            self.assertTrue((REPO / "upstream" / f"{key}.pin").is_file(), key)
            self.assertIn(variable, script)


class Written(unittest.TestCase):
    """Only what the new copy changed reaches the tree."""

    # One link of the fixture, protected twice: the same text, another IV.
    LINKS = ("TURFeU16UTFOamM0T1dGaVkyUmxacTJ0Zi9YNkJkS3B2Y3Y3M04wa2M3eSt5R0tHbzlqNG9kbkxKV0UwWmEwaA",
             "Wm1Wa1kySmhPVGczTmpVME16SXhNQ0YxQ0lTb0FjK1BxdDhGUndHcXd4WWJGZXE4N1gvNDhjS3htWDFtME9oMg")

    def setUp(self):
        self.tmp = Path(tempfile.mkdtemp(prefix="definitions-bump-written-"))
        self.addCleanup(shutil.rmtree, self.tmp)
        self.ctx = db.bump.Context(app=db.APP, work=self.tmp / "work")
        patch = mock.patch.object(db, "REPO", self.tmp)
        patch.start()
        self.addCleanup(patch.stop)

    def written(self, files: dict, folder: str = "golden") -> tuple[list[str], list[str]]:
        """`written` on `files`: name -> the tree's, the new copy's and the
        pinned copy's value (None: not there)."""
        dest = self.tmp / "tests/fixtures/prowlarr/golden"
        kinds, base_kinds, copies = {}, {}, []
        for name, (tree, new, base) in files.items():
            for root, value in ((dest, tree), (self.ctx.path("recorded", folder), new),
                                (self.ctx.path("baseline", folder), base)):
                root.mkdir(parents=True, exist_ok=True)
                (root / name).unlink(missing_ok=True)
                if value is not None:
                    (root / name).write_text(json.dumps(value))
            kinds[name] = db.bump.compare_json(tree, new)
            base_kinds[name] = db.bump.compare_json(tree, base) if base is not None else {"kind": "not recorded"}
            copies.append((str(self.ctx.path("recorded", folder, name)), str(dest / name)))
        none = {"files": {}, "copy": []}
        if folder == "schemas":
            changes = {"lists": {}, "copy": []}, {"files": kinds, "copy": copies}
            base = {"lists": {}}, {"files": base_kinds}
        else:
            changes = {"lists": {folder: kinds}, "copy": copies}, none
            base = {"lists": {folder: base_kinds}}, none
        out, noisy = db.written(self.ctx, *changes, *base)
        return [Path(d).name for _, d in out], [Path(n).name for n in noisy]

    def test_what_the_new_copy_changed_is_written_and_the_rest_named(self):
        quiet = {
            "machine.json": ({"a": 1}, {"a": 2}, {"a": 2}),
            "back.json": ({"a": 1}, {"a": 1}, {"a": 2}),
            "log.json": ([1], [2], [1]),
        }
        self.assertEqual(self.written(quiet), ([], ["log.json", "machine.json"]))
        for changed in (({"a": 1}, {"a": 2}, {"a": 1}),
                        # The tree's is older than both: written when the copies differ.
                        ({"a": 1}, {"a": 2}, {"a": 3}),
                        (None, {"a": 1}, {"a": 2})):
            # One session of the original: the list is written whole.
            self.assertEqual(self.written({**quiet, "changed.json": changed}),
                             (["machine.json", "back.json", "log.json", "changed.json"], []))

    def test_a_schema_is_written_alone(self):
        self.assertEqual(self.written({
            "changed.json": ({"a": 1}, {"a": 2}, {"a": 1}),
            "machine.json": ({"a": 1}, {"a": 2}, {"a": 2}),
        }, "schemas"), (["changed.json"], ["machine.json"]))

    def test_the_run_s_own_values_are_no_change(self):
        def served(link: str, day: str, ms: str, title: str = "x") -> dict:
            return {"status": 200, "body": {
                "xml": f"<title>{title}</title><pubDate>{day}</pubDate><link>http://h/1/download?link={link}&amp;f=x",
                "elapsedTime": ms}}

        one, two = self.LINKS
        tree = served(one, "Mon, 07 Dec 2026", "4")
        self.assertEqual(self.written({
            "same.json": (tree, served(two, "Tue, 08 Dec 2026", "9"), served(one, "Tue, 08 Dec 2026", "1")),
            "title.json": (tree, served(two, "Tue, 08 Dec 2026", "9", "y"), served(one, "Tue, 08 Dec 2026", "1")),
        }), (["same.json", "title.json"], []))
        self.assertEqual(self.written({"same.json": (tree, served(two, "Tue, 08 Dec 2026", "9"),
                                                     served(one, "Tue, 08 Dec 2026", "1"))}), ([], []))

    def test_a_command_that_started_before_it_answered_is_no_change(self):
        def command(status: str, **more) -> dict:
            return {"status": 201, "body": {"commandName": "Sync", "status": status, **more}}

        queued, started = command("queued"), command("started", started="2026-12-29T10:26:52Z")
        self.assertEqual(self.written({"sync.json": (queued, started, queued)}), ([], []))
        self.assertEqual(self.written({"done.json": (command("completed"), command("failed"), command("completed"))}),
                         (["done.json"], []))

    def test_a_link_is_read_back_and_what_is_none_is_left(self):
        one, two = self.LINKS
        self.assertNotEqual(one, two)
        self.assertEqual(db.plain_link(one), "https://a.test/x")
        self.assertEqual(db.plain_link(two), "https://a.test/x")
        self.assertEqual(db.plain_link("x" * 24), "x" * 24)

    def test_a_list_or_schema_the_baseline_did_not_record_is_not_written(self):
        for folder in ("golden", "schemas"):
            self.assertEqual(self.written({"a.json": ({"a": 1}, {"a": 2}, None)}, folder), ([], ["a.json"]))


class Paths(unittest.TestCase):
    def test_what_a_move_of_the_definitions_may_commit(self):
        for path in ("upstream/prowlarr-definitions.pin", "tests/fixtures/prowlarr/golden/indexer-schema.json",
                     "tests/fixtures/prowlarr/engine/golden/signalr.json",
                     "crates/unarr-api/schemas/prowlarr/notification-schema.json"):
            self.assertTrue(db.allowed_path(path), path)
        for path in ("upstream/prowlarr.pin", "upstream/prowlarr.lock", "tests/fixtures/prowlarr/prowlarr.db",
                     "crates/unarr-core/definitions/prowlarr/eztv.yml", "scripts/definitions-bump.py",
                     "tests/fixtures/radarr/golden/system-status.json"):
            self.assertFalse(db.allowed_path(path), path)


def write_work(work: Path) -> None:
    work.mkdir(parents=True)
    data = {"app": db.KEY, "from": {"commit": OLD, "date": "2026-12-01T03:17:37+01:00"},
            "to": {"commit": NEW, "date": "2026-12-04T01:42:07+01:00"}, "branch": f"prowlarr/definitions-{NEW[:12]}",
            "commits": 2, "changed": 2, "listed": ["eztv"],
            "prowlarr": {"version": "2.3.0.5236", "sha256": "a" * 64, "asset": "Prowlarr.master.2.3.0.5236.tgz"}}
    (work / "bump.json").write_text(json.dumps(data))
    (work / "triage.json").write_text(json.dumps(report()))
    record = {"lists": [{"list": "golden", "exit": 0, "seconds": 60.0, "ok": True, "missing": []},
                        {"list": "writes", "exit": 1, "seconds": 9.0, "ok": False, "missing": ["x.json"]}],
              "baseline": {"lists": [{"list": "golden", "exit": 0, "seconds": 59.0, "ok": True}]},
              "seconds": 130.0}
    (work / "record.json").write_text(json.dumps(record))
    applied = {"pin": data["to"], "recordings": {"golden": {"indexer-schema.json": {"kind": "shape"}}},
               "schemas": {}, "written": ["tests/fixtures/prowlarr/golden/indexer-schema.json"],
               "noisy": ["tests/fixtures/prowlarr/golden/history.json"], "seconds": 3.0}
    (work / "apply.json").write_text(json.dumps(applied))
    tests = {"cargo": {"passed": 900, "failed": 1, "exit": 101, "compile_errors": [], "failed_targets": [],
                       "failures": [{"name": "golden_responses_match", "target": "tests/contract_prowlarr",
                                     "args": [], "output": [], "rerun": "failed"}]},
             "scripts": {"exit": 0, "failures": []}, "seconds": 300.0}
    (work / "tests.json").write_text(json.dumps(tests))


def green(work: Path) -> None:
    """The same tests, the failed one passed when run again."""
    tests = json.loads((work / "tests.json").read_text())
    tests["cargo"]["failures"][0]["rerun"] = "passed"
    (work / "tests.json").write_text(json.dumps(tests))


class Summary(unittest.TestCase):
    def setUp(self):
        self.tmp = Path(tempfile.mkdtemp(prefix="definitions-bump-summary-"))
        self.addCleanup(shutil.rmtree, self.tmp)
        self.work = self.tmp / "work"
        write_work(self.work)
        self.ctx = db.bump.Context(app=db.APP, work=self.work)

    def test_the_summary_says_what_moved_what_was_written_and_what_is_left(self):
        text, data = db.render_summary(self.ctx)
        self.assertIn(f"`{OLD[:12]}` → `{NEW[:12]}`", text)
        self.assertIn("`tests/fixtures/prowlarr/golden/indexer-schema.json`", text)
        self.assertIn("`tests/fixtures/prowlarr/golden/history.json`", text)
        self.assertIn("`writes`", text)
        self.assertIn("900 passed, 1 failed", text)
        self.assertEqual((data["written"], data["failed_lists"]), (1, ["writes"]))

    def test_a_recording_job_that_leaves_odd_values_stops_the_summary(self):
        record = json.loads((self.work / "record.json").read_text())
        record["lists"][0]["list"] = "[x](https://example.com)"
        (self.work / "record.json").write_text(json.dumps(record))
        with self.assertRaises(SystemExit):
            db.render_summary(self.ctx)

    def test_the_pull_request_quotes_no_upstream_subject(self):
        _, data = db.render_summary(self.ctx)
        title, body = db.render_pr(json.loads((self.work / "bump.json").read_text()), data, "")
        self.assertEqual(title, f"Prowlarr definitions {OLD[:12]} → {NEW[:12]}")
        self.assertNotIn("Update eztv", body)
        self.assertNotIn("claude", (title + body).lower())


class PullRequest(unittest.TestCase):
    """`pr` on a throwaway repository and a made-up GitHub."""

    class FakeGitHub:
        def __init__(self, pulls):
            self.repo, self.token, self.pulls, self.calls = REPO_SLUG, "t", pulls, []

        def open_pulls(self):
            return self.pulls

        def call(self, method, path, body=None, ok404=False):
            self.calls.append((method, path))
            if (method, path) == ("POST", "/pulls"):
                return {"number": 77, "html_url": "https://github.com/unarr-hq/unarr/pull/77"}
            return [] if method == "GET" else {}

    def setUp(self):
        self.tmp = Path(tempfile.mkdtemp(prefix="definitions-bump-pr-"))
        self.addCleanup(shutil.rmtree, self.tmp)
        self.repo, remote = self.tmp / "repo", self.tmp / "remote.git"
        subprocess.run(["git", "init", "-q", "--bare", str(remote)], check=True)
        (self.repo / "upstream").mkdir(parents=True)
        self.pin = self.repo / "upstream" / "prowlarr-definitions.pin"
        self.pin.write_text(f"commit = {OLD}\ndate = 2026-12-01T03:17:37+01:00\nschema = 12\n")
        git = ["git", "-C", str(self.repo)]
        subprocess.run(["git", "init", "-q", str(self.repo)], check=True)
        subprocess.run(git + ["add", "-A"], check=True)
        subprocess.run(git + ["-c", "user.name=t", "-c", "user.email=t@t", "commit", "-qm", "a"], check=True)
        self.pin.write_text(f"commit = {NEW}\ndate = 2026-12-04T01:42:07+01:00\nschema = 12\n")
        self.remote = str(remote)
        self.work = self.tmp / "work"
        write_work(self.work)
        green(self.work)
        ctx = db.bump.Context(app=db.APP, work=self.work)
        text, data = db.render_summary(ctx)
        (self.work / "summary.md").write_text(text)
        (self.work / "summary.json").write_text(json.dumps(data))

    def run_pr(self, pulls, token):
        fake = self.FakeGitHub(pulls)
        output = self.tmp / "github-output"
        output.write_text("")
        env = {"GITHUB_REPOSITORY": REPO_SLUG, "GITHUB_STEP_SUMMARY": "", "UPSTREAM_TOKEN": token}
        with mock.patch.object(db.wf, "REPO", self.repo), mock.patch.object(db, "PIN", self.pin), \
                mock.patch.object(db, "allowed_path", lambda path: True), \
                mock.patch.object(db.wf, "github_from_env", lambda *a: fake), \
                mock.patch.dict(os.environ, env), contextlib.redirect_stdout(io.StringIO()):
            db.main(["pr", "--work", str(self.work), "--remote", self.remote, "--github-output", str(output)])
        return dict(line.split("=", 1) for line in output.read_text().splitlines()), fake

    def test_the_draft_pr_is_opened_from_the_pushed_branch_with_no_label(self):
        out, fake = self.run_pr([], "a-token")
        self.assertEqual((out["opened"], out["pr"], out["branch"]),
                         ("true", "77", f"prowlarr/definitions-{NEW[:12]}"))
        self.assertIn(("POST", "/pulls"), fake.calls)
        self.assertFalse([c for c in fake.calls if "/labels" in c[1]])
        log = subprocess.run(["git", "-C", self.remote, "log", "-1", "--format=%an <%ae>|%cn <%ce>|%B",
                              f"prowlarr/definitions-{NEW[:12]}"], capture_output=True, text=True, check=True).stdout
        who = "Fabio Calefato <bateman@users.noreply.github.com>"
        self.assertTrue(log.startswith(f"{who}|{who}|Move Prowlarr's definitions to {NEW[:12]}"), log)
        self.assertNotRegex(log.lower(), r"claude|co-authored-by|session")

    def test_without_upstream_token_the_branch_is_pushed_and_the_texts_left(self):
        out, fake = self.run_pr([], "")
        self.assertEqual((out["opened"], out["pr"]), ("false", ""))
        self.assertNotIn(("POST", "/pulls"), fake.calls)
        self.assertTrue((self.work / "pr-body.md").exists())

    def test_nothing_is_pushed_when_a_test_still_fails_after_the_recording(self):
        tests = json.loads((self.work / "tests.json").read_text())
        tests["cargo"]["failures"][0]["rerun"] = "failed"
        (self.work / "tests.json").write_text(json.dumps(tests))
        out, fake = self.run_pr([], "a-token")
        self.assertEqual((out["opened"], out["pr"], out["branch"]), ("false", "", ""))
        self.assertEqual(fake.calls, [])
        pushed = subprocess.run(["git", "-C", self.remote, "branch", "--list"], capture_output=True, text=True,
                                check=True).stdout
        self.assertEqual(pushed, "")

    def test_a_move_opened_since_the_plan_wins(self):
        out, fake = self.run_pr([pull(90, "prowlarr/definitions-0123456789ab")], "a-token")
        self.assertEqual((out["opened"], out["pr"], out["branch"]), ("false", "90", ""))
        self.assertNotIn(("POST", "/pulls"), fake.calls)


class OfflineCheckout(unittest.TestCase):
    """The definitions' checkout survives an artifact upload, which drops
    empty folders, and is read again with no network (the record job)."""

    def test_the_checkout_is_a_repository_after_its_empty_folders_are_gone(self):
        tmp = Path(tempfile.mkdtemp(prefix="definitions-bump-checkout-"))
        self.addCleanup(shutil.rmtree, tmp)
        upstream = tmp / "Indexers"
        env = dict(os.environ, GIT_AUTHOR_NAME="t", GIT_AUTHOR_EMAIL="t@t", GIT_COMMITTER_NAME="t",
                   GIT_COMMITTER_EMAIL="t@t", GIT_CONFIG_GLOBAL="/dev/null", GIT_CONFIG_NOSYSTEM="1")
        for v in ("v11", "v12"):
            (upstream / "definitions" / v).mkdir(parents=True)
            (upstream / "definitions" / v / "eztv.yml").write_text(f"id: eztv\nv: {v}\n")
        subprocess.run(["git", "init", "-q", str(upstream)], check=True, env=env)
        subprocess.run(["git", "-C", str(upstream), "config", "uploadpack.allowAnySHA1InWant", "true"], check=True,
                       env=env)
        subprocess.run(["git", "-C", str(upstream), "add", "-A"], check=True, env=env)
        subprocess.run(["git", "-C", str(upstream), "commit", "-qm", "a"], check=True, env=env)
        sha = subprocess.run(["git", "-C", str(upstream), "rev-parse", "HEAD"], check=True, env=env,
                             capture_output=True, text=True).stdout.strip()
        cache = tmp / "cache"

        def fetch(repo_url: str) -> int:
            return subprocess.run(["bash", str(SCRIPTS / "prowlarr-fixture.sh"), "fetch-definitions"],
                                  env=dict(env, UNARR_CACHE=str(cache), PROWLARR_DEFINITIONS_COMMIT=sha,
                                           PROWLARR_DEFINITIONS_REPO=repo_url),
                                  capture_output=True).returncode

        self.assertEqual(fetch(f"file://{upstream}"), 0)
        for d in sorted(cache.rglob("*"), reverse=True):  # what upload-artifact keeps
            if d.is_dir() and not any(d.iterdir()):
                d.rmdir()
        self.assertEqual(fetch(f"file://{tmp / 'unreachable'}"), 0)


class Workflow(unittest.TestCase):
    """The definitions' workflow shares the releases' jobs, with their rules
    (tests/test_upstream_workflow.py has those of upstream-bump.yml)."""

    WORKFLOWS = REPO / ".github" / "workflows"
    TEXT = (WORKFLOWS / "prowlarr-definitions.yml").read_text()

    def job(self, name: str) -> str:
        match = re.search(rf"(?ms)^  {re.escape(name)}:\n(.*?)(?=^  [a-z][a-z0-9-]*:\n|\Z)",
                          self.TEXT.split("\njobs:\n", 1)[1])
        self.assertIsNotNone(match, name)
        return match.group(1)

    def test_it_calls_the_releases_jobs_and_upstream_yml_holds_none_of_it(self):
        bump = self.job("bump")
        self.assertIn("uses: ./.github/workflows/upstream-bump.yml", bump)
        self.assertIn("app: prowlarr-definitions", bump)
        self.assertNotIn("secrets: inherit", bump)
        self.assertNotIn("APP: prowlarr-definitions", (self.WORKFLOWS / "upstream.yml").read_text())

    def test_the_other_jobs_hold_no_more_than_they_need(self):
        self.assertIn("\npermissions: {}\n", self.TEXT)
        triage = self.job("triage")
        self.assertIn("permissions: { contents: read, pull-requests: read }", triage)
        self.assertNotIn("secrets.", triage)
        self.assertIn("permissions: { issues: write }", self.job("issue"))
        for name in ("triage", "issue"):
            self.assertIn("timeout-minutes:", self.job(name))
        for ref in re.findall(r"uses:\s*([^\s#]+)", self.TEXT):
            if not ref.startswith("./"):
                self.assertRegex(ref, r"^[A-Za-z0-9_.-]+/[A-Za-z0-9_.-]+@[0-9a-f]{40}$")

    def test_the_pin_moves_only_after_a_triage_that_passed(self):
        self.assertIn("needs.triage.outputs.action == 'bump'", self.job("bump"))
        issue = self.job("issue")
        self.assertIn("needs.triage.outputs.failed == 'true'", issue)
        self.assertIn("needs.bump.outputs.tested == 'success'", issue)
        self.assertIn("needs: [triage, bump]", issue)
        self.assertIn("name: tested-prowlarr-definitions", issue)
        self.assertNotIn("upstream-loop", self.TEXT)

    def test_it_runs_every_day_and_a_day_with_nothing_new_ends_at_once(self):
        crons = re.findall(r'(?m)^    - cron: "([^"]+)"$', self.TEXT)
        self.assertEqual(len(crons), 1)
        self.assertRegex(crons[0], r"^\d+ \d+ \* \* \*$")
        self.assertNotIn(crons[0].split()[0], ("0", "30"))
        self.assertIn("\n  workflow_dispatch:\n", self.TEXT)
        # Every step after the one that looks is left out when nothing changed.
        steps = re.split(r"(?m)^      - ", self.job("triage").split("    steps:\n", 1)[1])[1:]
        after = steps[[i for i, s in enumerate(steps) if "id: changes" in s][0] + 1:]
        self.assertTrue(after)
        for step in after:
            self.assertRegex(step, r"if: (steps\.changes\.outputs\.changed == 'true'"
                                   r"|steps\.plan\.outputs\.action == 'bump'|\$\{\{ !cancelled\(\) \}\})")

    def test_the_makefile_has_the_targets_the_chain_calls(self):
        makefile = (REPO / "Makefile").read_text()
        for target in {"upstream-plan", "bump", "upstream-assemble", "upstream-apply", "upstream-pr"}:
            self.assertRegex(makefile, rf"(?m)^{target}-prowlarr-definitions:", target)


if __name__ == "__main__":
    unittest.main()
