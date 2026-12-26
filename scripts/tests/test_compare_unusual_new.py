"""Tests of scripts/compare-unusual-new.py: what is new against the baseline,
the run that did not finish, the issue opened once, and the workflow around
it. Made-up reports and a made-up GitHub; nothing is run.
Run with `make test-scripts` (part of `make check`)."""

from __future__ import annotations

import contextlib
import importlib.util
import io
import json
import re
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path
from unittest import mock

SCRIPTS = Path(__file__).resolve().parent.parent
REPO = SCRIPTS.parent


def load(name: str, file: str):
    spec = importlib.util.spec_from_file_location(name, SCRIPTS / file)
    module = importlib.util.module_from_spec(spec)
    sys.modules[spec.name] = module
    spec.loader.exec_module(module)
    return module


new = sys.modules.get("compare_unusual_new") or load("compare_unusual_new", "compare-unusual-new.py")
mc = sys.modules.get("metadata_check") or load("metadata_check", "metadata-check.py")


def quiet(fn, *args):
    with contextlib.redirect_stdout(io.StringIO()), contextlib.redirect_stderr(io.StringIO()):
        return fn(*args)


def save(field="label", original="400 “no”; nothing changes", unarr="202; stored as sent", method="PUT", known="", rank=0, case="null") -> dict:
    return {"request": f"{method} /api/v3/tag/{{id}}", "case": case, "field": field, "original": original, "unarr": unarr, "rank": rank, "known": known}


def seen(look="search", field="size", original="1", unarr="2", case="odd") -> dict:
    return {"look": look, "case": case, "field": field, "original": original, "unarr": unarr, "rank": 1, "known": ""}


def reports(requests=(), data=()) -> dict:
    return {of: {"cases": 10, "partial": False, "each": list(each)} for of, each in (("requests", requests), ("data", data))}


def baseline_of(found: dict) -> dict:
    """The baseline as `baseline` writes it from those reports, for Sonarr."""
    with tempfile.TemporaryDirectory() as tmp, mock.patch.object(new, "BASELINE", Path(tmp) / "baseline.json"):
        put(Path(tmp), found)
        quiet(new.write_baseline, Path(tmp))
        return json.loads(new.BASELINE.read_text())


def put(root: Path, found: dict) -> None:
    for of, report in found.items():
        folder = root / new.COMPARISONS[of] / "sonarr"
        folder.mkdir(parents=True, exist_ok=True)
        (folder / "report.json").write_text(json.dumps(report))


class New(unittest.TestCase):
    before = reports([save("label"), save("name"), save("x", known="wanted")], [seen()])

    def test_the_same_run_again_has_nothing_new(self):
        got = new.compared("sonarr", self.before, baseline_of(self.before))
        self.assertEqual((got["new"], got["gone"], got["cases"]), ([], [], 20))

    def test_what_is_wanted_is_not_in_the_baseline(self):
        self.assertEqual(sum(n for where in baseline_of(self.before)["sonarr"]["requests"].values() for n in where.values()), 2)

    def test_one_more_field_of_a_known_cause_is_new(self):
        got = new.compared("sonarr", reports([save("label"), save("name"), save("other")], [seen()]), baseline_of(self.before))["new"]
        self.assertEqual([(e["where"], e["count"], e["known"]) for e in got], [("tag", 3, 2)])

    def test_another_outcome_resource_or_loss_is_new(self):
        for other in (save(unarr="500 “x”"), save(rank=1), save(case="only spaces"), save(method="DELETE")):
            with self.subTest(other):
                got = new.compared("sonarr", reports([save(), other]), baseline_of(reports([save()])))
                self.assertEqual(len(got["new"]), 1)
        got = new.compared("sonarr", reports(data=[seen(), seen(look="queue"), seen(field="title")]), baseline_of(reports(data=[seen()])))
        self.assertEqual(len(got["new"]), 2)

    def test_the_words_of_an_answer_do_not_make_it_new(self):
        got = new.compared("sonarr", reports([save(original="400 “other words”; nothing changes")]), baseline_of(reports([save()])))
        self.assertEqual(got["new"], [])

    def test_a_known_case_may_move_to_what_is_no_worse(self):
        lost, refused = save(), save(unarr="400 “no”, in other words", rank=3)
        before = baseline_of(reports([lost, lost]))
        self.assertEqual(new.compared("sonarr", reports([lost, refused]), before)["new"], [])
        self.assertEqual(new.compared("sonarr", reports([refused, refused]), before)["new"], [])
        # Each moves once, and not to something worse, nor to another resource.
        self.assertEqual([e["count"] - e["known"] for e in new.compared("sonarr", reports([lost, refused, refused]), before)["new"]], [1])
        self.assertEqual(len(new.compared("sonarr", reports([lost]), baseline_of(reports([refused])))["new"]), 1)
        elsewhere = {**refused, "request": "PUT /api/v3/customfilter/{id}"}
        self.assertEqual(len(new.compared("sonarr", reports([elsewhere]), before)["new"]), 1)

    def test_a_provider_not_reached_is_one_outcome(self):
        before = baseline_of(reports([save(original="500 “An error occurred while sending the request.”; nothing changes")]))
        got = new.compared("sonarr", reports([save(original="400 “Unable to post to webhook”; nothing changes")]), before)
        self.assertEqual((got["new"], got["gone"]), ([], []))

    def test_an_entry_gone_or_smaller_is_said_and_is_no_error(self):
        got = new.compared("sonarr", reports([save()]), baseline_of(self.before))
        self.assertEqual((got["new"], [(e["known"], e["count"]) for e in got["gone"]]), ([], [(2, 1), (1, 0)]))
        self.assertIn("no longer so", new.text(got))

    def test_an_application_without_a_baseline(self):
        self.assertEqual(len(new.compared("sonarr", self.before, {})["new"]), 2)

    def test_a_run_of_a_part_never_becomes_the_baseline(self):
        part = {"requests": {**self.before["requests"], "partial": True}}
        with self.assertRaises(SystemExit):
            baseline_of(part)

    def test_the_baseline_is_as_the_command_writes_it(self):
        text = new.BASELINE.read_text(encoding="utf-8")
        self.assertEqual(new.written(json.loads(text)), text)
        self.assertEqual(set(json.loads(text)), set(new.APPS))


class Unfinished(unittest.TestCase):
    def ran(self, found: dict, baseline: dict) -> tuple[int, bool]:
        """`run` with the two comparisons replaced by what they leave."""
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp).resolve()
            known, left = root / "baseline.json", root / "compare-unusual-new" / "sonarr.json"
            known.write_text(json.dumps(baseline))
            # Of the run before: never taken for this one's.
            put(root, reports([save()], [seen()]))
            left.parent.mkdir()
            left.write_text("{}")
            started = []

            def comparison(cmd, **_):
                of = "data" if cmd[2].endswith("-data.py") else "requests"
                started.append(of)
                put(root, {of: found[of]} if of in found else {})
                return subprocess.CompletedProcess(cmd, 1)

            with mock.patch.object(new, "BASELINE", known), mock.patch.object(new.subprocess, "run", comparison):
                code = quiet(new.run, "sonarr", REPO, Path("unarrd"), root)
            self.assertEqual(started, ["requests", "data"])
            return code, left.is_file()

    def test_a_run_that_finished_leaves_its_result_whatever_differs(self):
        self.assertEqual(self.ran(reports([save()], [seen()]), {}), (0, True))

    def test_a_comparison_that_broke(self):
        self.assertEqual(self.ran({"requests": reports([save()])["requests"]}, {}), (1, False))
        self.assertEqual(self.ran({}, {}), (1, False))

    def test_an_original_that_answers_no_more_or_did_not_start(self):
        for found in (reports([save(original="no answer (ConnectionRefusedError)")]),
                      reports(data=[seen(field="", original="no answer (TimeoutError)", unarr="200")]),
                      reports(data=[seen(look="the application starts", field="", original="no", unarr="yes")])):
            with self.subTest(found):
                self.assertEqual(self.ran(found, {}), (1, False))
                # Where it did so before, it is what the data makes of it.
                self.assertEqual(self.ran(found, baseline_of(found)), (0, True))

    def test_unarr_that_answers_no_more_is_a_difference(self):
        self.assertEqual(self.ran(reports([save(unarr="no answer (ConnectionResetError)")]), {}), (0, True))


class FakeGitHub(mc.GitHub):
    def __init__(self, titles=()):
        super().__init__("unarr-hq/unarr", "token")
        self.titles, self.posted = titles, []

    def call(self, method, path, body=None):
        if method == "GET":
            return [{"number": i, "title": t} for i, t in enumerate(self.titles, 1)] if "page=1" in path else []
        self.posted.append(body)
        return {"number": 99}


class Issue(unittest.TestCase):
    def issues(self, gh: FakeGitHub, **apps) -> list[dict]:
        with tempfile.TemporaryDirectory() as tmp:
            for app, result in apps.items():
                path = Path(tmp) / f"compare-unusual-{app}" / "compare-unusual-new" / f"{app}.json"
                path.parent.mkdir(parents=True)
                path.write_text(json.dumps(result))
            quiet(new.open_issues, Path(tmp), gh, "abc", "https://github.com/unarr-hq/unarr/actions/runs/1")
        return gh.posted

    def found(self, app="sonarr", each=()) -> dict:
        return {**new.compared("sonarr", reports(each or [save()]), {}), "app": app}

    def test_one_issue_an_application(self):
        quiet_one = {"app": "radarr", "cases": 1, "new": [], "gone": []}
        got = self.issues(FakeGitHub(), sonarr=self.found(), radarr=quiet_one, lidarr=self.found("lidarr"))
        self.assertEqual([i["title"] for i in got], [new.title("sonarr"), new.title("lidarr")])
        form = (REPO / ".github/ISSUE_TEMPLATE/differs.yml").read_text()
        for label in re.findall(r"^      label: (.*)$", form, re.M):
            self.assertIn(f"### {label}\n", got[0]["body"])
        self.assertIn("make compare-unusual APP=sonarr", got[0]["body"])
        self.assertNotIn("make compare-unusual-data APP", got[0]["body"])

    def test_no_second_issue_while_its_own_is_open(self):
        got = self.issues(FakeGitHub([new.title("sonarr")]), sonarr=self.found(), lidarr=self.found("lidarr"))
        self.assertEqual([i["title"] for i in got], [new.title("lidarr")])

    def test_a_run_that_did_not_finish_opens_none(self):
        self.assertEqual(self.issues(FakeGitHub()), [])

    def test_text_of_the_report_stays_in_its_block(self):
        got = self.issues(FakeGitHub(), sonarr=self.found(each=[save(field="```\n@someone [x](https://x.invalid) #1")]))[0]["body"]
        before, block, after = got.split("```", 2)[0], *got.split("```", 2)[1:]
        self.assertIn("@someone", block)
        self.assertNotIn("@someone", before + after)

    def test_a_long_report_fits_an_issue(self):
        each = [save(field="x" * 500, case=c, unarr=f"{s} “{'y' * 500}”") for s in range(200, 400) for c in ("null", "only spaces")]
        self.assertLess(len(self.issues(FakeGitHub(), sonarr=self.found(each=each))[0]["body"]), 60000)

    def test_a_result_out_of_shape_stops_it(self):
        good = self.found()
        for bad in ([], {**good, "app": "radarr"}, {**good, "cases": "1"}, {**good, "new": [{}]}, {**good, "new": [{**good["new"][0], "count": "@x"}]},
                    {**good, "new": [{**good["new"][0], "examples": [1]}]}, {**good, "gone": None}):
            with self.subTest(bad), self.assertRaises(SystemExit):
                self.issues(FakeGitHub(), sonarr=bad)


class Workflow(unittest.TestCase):
    TEXT = (REPO / ".github/workflows/compare-unusual.yml").read_text()

    def test_it_runs_on_a_schedule_and_by_hand_only(self):
        on = self.TEXT.split("\non:\n", 1)[1].split("\npermissions:", 1)[0]
        self.assertEqual(re.findall(r"^  (\w+):", on, re.M), ["schedule", "workflow_dispatch"])

    def test_the_originals_run_without_permission_secret_or_cache(self):
        compare, issue = self.TEXT.split("\n  issue:\n", 1)
        self.assertNotIn("secrets.", self.TEXT)
        self.assertNotIn("actions/cache", self.TEXT)
        self.assertNotIn("github.token", compare)
        self.assertIn("\n    permissions: {}\n", compare)
        self.assertRegex(compare, r"run-unprivileged\.sh unarr-checks \\\n +make -s -C /srv/checks/work compare-unusual-new")
        self.assertIn("\n    permissions: { issues: write }\n", issue)
        self.assertIn("github.ref == 'refs/heads/main'", issue)
        self.assertEqual(self.TEXT.count("persist-credentials: false"), 2)

    def test_the_actions_are_those_of_the_other_workflows(self):
        others = "".join(p.read_text() for p in (REPO / ".github/workflows").glob("*.yml") if p.name != "compare-unusual.yml")
        for action in re.findall(r"uses: (\S+)", self.TEXT):
            self.assertRegex(action, r"@[0-9a-f]{40}$")
            self.assertIn(action, others)


if __name__ == "__main__":
    unittest.main()
