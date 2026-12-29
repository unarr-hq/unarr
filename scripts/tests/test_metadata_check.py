"""Tests of scripts/metadata-check.py, the metadata servers' check (issue #9,
section 7): the requests rebuilt from the fixtures, the shape comparison,
the issue opened once. Made-up answers and a made-up GitHub; no network.
Run with `make test-scripts` (part of `make check`)."""

from __future__ import annotations

import contextlib
import importlib.util
import io
import json
import re
import sys
import tempfile
import unittest
import urllib.error
import urllib.parse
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


mc = sys.modules.get("metadata_check") or load("metadata_check", "metadata-check.py")
servarr = sys.modules.get("mock_servarr") or load("mock_servarr", "mock-servarr.py")


def quiet(fn, *args, **kwargs):
    with contextlib.redirect_stdout(io.StringIO()):
        return fn(*args, **kwargs)


class Requests(unittest.TestCase):
    """Each fixture is asked as Unarr asks it, and the answer is the one the
    mock would serve from that fixture."""

    def test_every_fixture_of_the_hosts_is_asked_or_said_hand_made(self):
        requests, skipped = mc.plan()
        asked = {r.fixture for r in requests}
        names = {f"{h}/{n}" for h, n in mc.fixtures()}
        self.assertEqual(asked | {f for f, _ in skipped}, names)
        self.assertFalse(asked & {f for f, _ in skipped})
        self.assertGreater(len(asked), 50)
        for fixture in mc.HAND_MADE:
            self.assertIn(fixture, names, "a hand-made entry with no fixture")

    def test_the_mock_serves_each_request_from_its_fixture(self):
        for r in mc.plan()[0]:
            url = urllib.parse.urlsplit(r.url)
            host = url.hostname
            query = "" if host in servarr.SERVICES_HOSTS else url.query
            if r.body is not None:
                # A POST: the mock names it by its body.
                query = r.body.decode()
            with self.subTest(r.fixture):
                self.assertEqual(f"{host}/{servarr.metadata_name(url.path, query)}", r.fixture)
                self.assertTrue(r.url.startswith(f"https://{host}/"))

    def test_the_hand_made_hosts_and_the_artwork_are_not_asked(self):
        hosts = {urllib.parse.urlsplit(r.url).hostname for r in mc.plan()[0]}
        self.assertEqual(hosts, set(mc.HOSTS))
        for host in ("thexem.info", "api.simkl.com", "artworks.thetvdb.com", "image.tmdb.org"):
            self.assertNotIn(host, hosts)

    def test_the_queries_are_unarrs(self):
        urls = {r.fixture: r.url for r in mc.plan()[0]}
        sky = "skyhook.sonarr.tv/v1/tvdb/search/en/"
        self.assertEqual(urls[sky + "term-the-pitt"], f"https://{sky}?term=the%20pitt")
        self.assertEqual(urls[sky + "term-tmdb-95396"], f"https://{sky}?term=tmdb%3A95396")
        self.assertEqual(urls[sky + "term-imdb-tt0185906"], f"https://{sky}?term=imdb%3Att0185906")
        self.assertEqual(urls["api.radarr.video/v1/search/q-the-holdovers-year"],
                         "https://api.radarr.video/v1/search?q=the+holdovers&year=")
        self.assertEqual(urls["api.radarr.video/v1/search/q-titane-year-2021"],
                         "https://api.radarr.video/v1/search?q=titane&year=2021")
        self.assertEqual(urls["services.sonarr.tv/v1/ping"], "https://services.sonarr.tv/v1/ping")
        # The same routes as Unarr's providers build them.
        skyhook = (REPO / "crates/unarr-core/src/metadata/skyhook.rs").read_text()
        movies = (REPO / "crates/unarr-core/src/movies/metadata.rs").read_text()
        self.assertIn('const SKYHOOK: &str = "https://skyhook.sonarr.tv/v1/tvdb";', skyhook)
        self.assertIn('"{SKYHOOK}/search/en/?term={}"', skyhook)
        self.assertIn('format!("{SKYHOOK}/shows/en/{tvdb_id}")', skyhook)
        self.assertIn('const RADARR_METADATA: &str = "https://api.radarr.video/v1";', movies)
        self.assertIn('"{RADARR_METADATA}/search?q={}&year={}"', movies)

    def test_lidarr_s_requests_are_unarrs(self):
        reqs = {r.fixture: r for r in mc.plan()[0]}
        base = "api.lidarr.audio/api/v0.4/"
        self.assertEqual(reqs[base + "search/type-artist-query-the-la-s"].url,
                         "https://api.lidarr.audio/api/v0.4/search?type=artist&query=the+la%27s")
        self.assertEqual(reqs[base + "search/type-album-query-taoism-artist-includetracks-1"].url,
                         "https://api.lidarr.audio/api/v0.4/search?type=album&query=taoism&artist=&includeTracks=1")
        artist = reqs[base + "artist/ff3e88b3-7354-4f30-967c-1a61ebc8c642"]
        self.assertEqual((artist.url, artist.body, artist.app),
                         ("https://api.lidarr.audio/api/v0.4/artist/ff3e88b3-7354-4f30-967c-1a61ebc8c642", None, "lidarr"))
        self.assertEqual(reqs[base + "artist/00000000-0000-0000-0000-000000000000"].status, 404)
        fp = next(r for f, r in reqs.items() if f.startswith(base + "search/fingerprint/"))
        self.assertEqual(fp.url, "https://api.lidarr.audio/api/v0.4/search/fingerprint")
        ids = json.loads(fp.body)
        self.assertEqual(len(ids), 4)
        self.assertEqual(fp.fixture, base + "search/fingerprint/" + "-".join(ids))
        self.assertNotIn(b" ", fp.body)
        # The routes and the body as Unarr's provider builds them.
        music = (REPO / "crates/unarr-core/src/music/metadata.rs").read_text()
        self.assertIn('pub const DEFAULT_METADATA_URL: &str = "https://api.lidarr.audio/api/v0.4/";', music)
        self.assertIn('format!("{}search/fingerprint", self.base)', music)
        self.assertIn("serde_json::to_string(&distinct)", music)
        self.assertIn('("includeTracks", "1".to_string())', music)
        q = dict(urllib.parse.parse_qsl(urllib.parse.urlsplit(reqs["lidarr.servarr.com/v1/update/master"].url).query))
        self.assertEqual((q["version"], q["runtimeVer"], q["dbType"]), (mc.pin_version("lidarr"), "8.0.27", "sqLite"))
        self.assertEqual(reqs["lidarr.servarr.com/v1/ping"].url, "https://lidarr.servarr.com/v1/ping")

    def test_a_post_goes_with_its_body(self):
        seen = []

        def fetcher(url, ua, body=None):
            seen.append((url, ua, body))
            return 200, b"[]"

        req = mc.Request("api.lidarr.audio/api/v0.4/search/fingerprint/x", "lidarr",
                         "https://api.lidarr.audio/api/v0.4/search/fingerprint", 200, b'["x"]')
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / "api.lidarr.audio/api/v0.4/search/fingerprint/x.json"
            path.parent.mkdir(parents=True)
            path.write_text("[]")
            outcomes = quiet(mc.ask, [req], fetcher=fetcher, delay=0, root=Path(tmp))
        self.assertEqual(outcomes[0].differences, [])
        self.assertEqual(seen, [(req.url, mc.user_agent("lidarr"), b'["x"]')])

    def test_the_update_check_carries_the_originals_query(self):
        urls = {r.fixture: r.url for r in mc.plan()[0]}
        url = urllib.parse.urlsplit(urls["radarr.servarr.com/v1/update/master"])
        q = dict(urllib.parse.parse_qsl(url.query))
        self.assertEqual(q["version"], mc.pin_version("radarr"))
        self.assertEqual((q["os"], q["runtime"], q["includeMajorVersion"]), ("linux", "netcore", "true"))
        q = dict(urllib.parse.parse_qsl(urllib.parse.urlsplit(urls["services.sonarr.tv/v1/notification"]).query))
        self.assertEqual((q["version"], q["branch"]), (mc.pin_version("sonarr"), "main"))

    def test_the_recorded_status_is_expected(self):
        statuses = {r.fixture: r.status for r in mc.plan()[0]}
        self.assertEqual(statuses["skyhook.sonarr.tv/v1/tvdb/shows/en/999999999"], 404)
        self.assertEqual(statuses["skyhook.sonarr.tv/v1/tvdb/shows/en/81189"], 200)

    def test_a_fixture_with_no_rule_stops_the_plan(self):
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / "api.radarr.video" / "v2" / "something.json"
            path.parent.mkdir(parents=True)
            path.write_text("{}")
            with self.assertRaises(SystemExit), contextlib.redirect_stderr(io.StringIO()):
                mc.plan(Path(tmp))


class UserAgent(unittest.TestCase):
    def test_it_is_the_pinned_originals_as_unarr_sends_it(self):
        for app, name in (("sonarr", "Sonarr"), ("radarr", "Radarr"), ("lidarr", "Lidarr")):
            self.assertEqual(mc.user_agent(app), f"{name}/{mc.pin_version(app)} (ubuntu 24.04)")
        http = (REPO / "crates/unarr-core/src/http.rs").read_text()
        self.assertIn(f'const ORIGINAL_PLATFORM: &str = "{mc.PLATFORM}";', http)
        self.assertIn('format!("{}/{} ({ORIGINAL_PLATFORM})", personality.app_name(), pin.version)', http)

    def test_no_pinned_value_is_written_in_the_script(self):
        text = (SCRIPTS / "metadata-check.py").read_text()
        for app in ("sonarr", "radarr", "lidarr"):
            self.assertNotIn(mc.pin_version(app), text)

    def test_the_runtime_is_the_pinned_tarballs_when_it_is_here(self):
        found = 0
        for app, name in (("sonarr", "Sonarr"), ("radarr", "Radarr"), ("lidarr", "Lidarr")):
            config = REPO / ".cache" / app / name / f"{name}.runtimeconfig.json"
            if not config.is_file():
                continue
            found += 1
            frameworks = json.loads(config.read_text())["runtimeOptions"]["includedFrameworks"]
            core = next(f["version"] for f in frameworks if f["name"] == "Microsoft.NETCore.App")
            self.assertEqual(mc.RUNTIME[app], core, f"{name}.runtimeconfig.json")
        if not found:
            self.skipTest("no tarball fetched (make ui)")


class Shapes(unittest.TestCase):
    def diff(self, recorded, answered):
        return mc.compare(mc.shape(recorded), mc.shape(answered))

    def test_other_values_of_the_same_shape_are_no_difference(self):
        self.assertEqual(self.diff({"a": 1, "b": "x", "c": [{"d": True}]},
                                   {"a": 2.5, "b": "y", "c": [{"d": False}, {"d": True}]}), [])

    def test_a_key_gone_or_new_is_a_difference(self):
        self.assertEqual(self.diff({"a": 1, "b": {"c": 1}}, {"a": 1, "b": {"d": 1}}),
                         ["$.b.c: missing", "$.b.d: new"])

    def test_a_type_never_recorded_is_a_difference(self):
        self.assertEqual(self.diff({"a": 1}, {"a": "1"}), ["$.a: string where it was number"])
        self.assertEqual(self.diff([{"a": 1}], [{"a": [1]}]), ["$[].a: array where it was number"])

    def test_null_is_no_difference(self):
        self.assertEqual(self.diff({"a": None, "b": 1}, {"a": "x", "b": None}), [])

    def test_an_empty_array_compares_with_anything(self):
        self.assertEqual(self.diff({"a": []}, {"a": [{"b": 1}]}), [])
        self.assertEqual(self.diff([], [1]), [])

    def test_a_key_some_items_lack_may_come_and_go(self):
        # Skyhook leaves out the keys that are null: an episode without an
        # image is no difference, nor an answer whose episodes all lack it.
        recorded = [{"n": 1, "image": "x"}, {"n": 2}]
        self.assertEqual(self.diff(recorded, [{"n": 3}]), [])
        self.assertEqual(self.diff(recorded, [{"n": 3, "finale": "x"}, {"n": 4}]), [])
        self.assertEqual(self.diff(recorded, [{"image": "x"}]), ["$[].n: missing"])

    def test_the_recorded_fixtures_match_themselves(self):
        for host, name in mc.fixtures():
            text = (mc.FIXTURES / host / f"{name}.json").read_text()
            if not text.strip():
                continue  # a 404 with no body: the status is compared alone
            data = json.loads(text)
            self.assertEqual(self.diff(data, data), [], name)


def request(fixture="skyhook.sonarr.tv/v1/tvdb/shows/en/81189", status=200):
    return mc.Request(fixture, "sonarr", f"https://{fixture}", status)


class Asking(unittest.TestCase):
    def test_an_answer_with_the_recorded_shape(self):
        recorded = json.loads((mc.FIXTURES / "skyhook.sonarr.tv/v1/tvdb/shows/en/81189.json").read_text())
        recorded["title"] = "Something else"
        out = mc.check(request(), 200, json.dumps(recorded).encode())
        self.assertEqual(out.differences, [])

    def test_an_empty_recording_compares_the_status_alone(self):
        empty = request("api.radarr.video/v1/movie/999999999", 404)
        self.assertEqual(mc.check(empty, 404, b'{"message": "x"}').differences, [])
        self.assertEqual(mc.check(empty, 200, b"{}").differences, ["status 200 where it was 404"])

    def test_another_status_is_a_difference(self):
        out = mc.check(request(), 404, b"{}")
        self.assertEqual(out.differences, ["status 404 where it was 200"])

    def test_an_answer_that_is_not_json_is_a_difference(self):
        out = mc.check(request(), 200, b"<html>blocked</html>")
        self.assertEqual(out.differences, ["the answer is not JSON"])

    def test_a_host_down_is_noted_not_a_difference(self):
        calls = []

        def fetcher(url, ua):
            calls.append((url, ua))
            if "81189" in url:
                return 503, b""
            raise urllib.error.URLError("timed out")

        outcomes = quiet(mc.ask, [request(), request("skyhook.sonarr.tv/v1/tvdb/shows/en/72023")],
                         fetcher=fetcher, delay=0)
        self.assertEqual([o.unreachable for o in outcomes], ["status 503", "no answer: <urlopen error timed out>"])
        self.assertEqual([o.differences for o in outcomes], [[], []])
        self.assertEqual(len(calls), 4, "each asked twice")
        self.assertTrue(all(ua == mc.user_agent("sonarr") for _, ua in calls))

    def test_too_many_requests_is_no_difference(self):
        outcomes = quiet(mc.ask, [request()], fetcher=lambda url, ua: (429, b""), delay=0)
        self.assertEqual((outcomes[0].unreachable, outcomes[0].differences), ("status 429", []))

    def test_a_second_try_that_answers_counts(self):
        answers = iter([(502, b""), (200, (mc.FIXTURES / "skyhook.sonarr.tv/v1/tvdb/shows/en/81189.json").read_bytes())])
        outcomes = quiet(mc.ask, [request()], fetcher=lambda url, ua: next(answers), delay=0)
        self.assertEqual((outcomes[0].unreachable, outcomes[0].differences, outcomes[0].status), (None, [], 200))


class Report(unittest.TestCase):
    def rep(self, details=("$.a: new",)):
        out = mc.Outcome("api.radarr.video/v1/movie/78", "https://api.radarr.video/v1/movie/78", 200,
                         list(details))
        down = mc.Outcome("radarr.servarr.com/v1/ping", "https://radarr.servarr.com/v1/ping",
                          unreachable="status 526")
        return mc.report([out, down, mc.Outcome("x", "https://x", 200)], [("a/b", "hand-made")], "2026-11-30")

    def test_the_report_lists_differences_and_hosts_down_apart(self):
        rep = self.rep()
        self.assertEqual(rep["asked"], 3)
        self.assertEqual([d["fixture"] for d in rep["differences"]], ["api.radarr.video/v1/movie/78"])
        self.assertEqual([u["fixture"] for u in rep["unreachable"]], ["radarr.servarr.com/v1/ping"])
        body = mc.render(rep)
        self.assertIn("## Differences (1)", body)
        self.assertIn("`$.a: new`", body)
        self.assertIn("not counted as differences", body)

    def test_upstream_text_stays_inert(self):
        body = mc.render(self.rep(["$.`x`\n@someone: new"]))
        self.assertNotIn("@someone", body)
        self.assertNotIn("`x`", body)
        self.assertIn("`$. x  @\u200bsomeone: new`", body)

    def test_a_long_report_is_cut(self):
        body = mc.render(self.rep([f"$.k{i}: new" for i in range(100)]))
        self.assertIn("and 75 more", body)
        rep = self.rep()
        rep["differences"] = rep["differences"] * 2000
        self.assertLess(len(mc.render(rep)), mc.MAX_BODY + 200)

    def test_ask_writes_the_report_and_the_output(self):
        with tempfile.TemporaryDirectory() as tmp:
            out, gh_out = Path(tmp) / "out", Path(tmp) / "github_output"
            original = mc.ask
            mc.ask = lambda requests, delay: [mc.Outcome(requests[0].fixture, requests[0].url, 200, ["$.a: new"])]
            try:
                with mock.patch.dict("os.environ", {"GITHUB_OUTPUT": str(gh_out)}, clear=False):
                    quiet(mc.main, ["ask", "--out", str(out)])
            finally:
                mc.ask = original
            self.assertEqual(gh_out.read_text(), "differs=true\n")
            rep = json.loads((out / "report.json").read_text())
            self.assertEqual(len(rep["differences"]), 1)
            self.assertTrue((out / "report.md").read_text().startswith("Checked on "))


class FakeGitHub(mc.GitHub):
    def __init__(self, issues):
        super().__init__("unarr-hq/unarr", "token")
        self.issues, self.calls = issues, []

    def call(self, method, path, body=None):
        self.calls.append((method, path, body))
        if method == "GET":
            return self.issues if "page=1" in path else []
        return {"number": 99}


class Issue(unittest.TestCase):
    rep = {"checked_at": "2026-11-30", "asked": 1,
           "differences": [{"fixture": "f", "url": "https://f", "status": 200, "details": ["$.a: new"]}]}

    def test_a_difference_opens_the_issue(self):
        gh = FakeGitHub([{"number": 5, "title": "Something else"},
                         {"number": 6, "title": mc.ISSUE_TITLE, "pull_request": {}}])
        self.assertEqual(quiet(mc.open_issue, self.rep, gh), 99)
        method, path, body = gh.calls[-1]
        self.assertEqual((method, path, body["title"]), ("POST", "/issues", mc.ISSUE_TITLE))
        self.assertIn("`$.a: new`", body["body"])

    def test_no_second_issue_while_one_is_open(self):
        gh = FakeGitHub([{"number": 7, "title": mc.ISSUE_TITLE}])
        self.assertEqual(quiet(mc.open_issue, self.rep, gh), 7)
        self.assertEqual([c[0] for c in gh.calls], ["GET"])

    def test_no_difference_no_issue(self):
        gh = FakeGitHub([])
        self.assertIsNone(quiet(mc.open_issue, {"differences": []}, gh))
        self.assertEqual(gh.calls, [])


class Workflow(unittest.TestCase):
    """metadata-servers.yml: apart, scheduled, no secret, least permissions."""

    TEXT = (REPO / ".github" / "workflows" / "metadata-servers.yml").read_text()

    def test_it_runs_on_a_schedule_and_by_hand_only(self):
        on = self.TEXT.split("\non:\n", 1)[1].split("\npermissions:", 1)[0]
        self.assertIn("schedule:", on)
        self.assertIn("workflow_dispatch:", on)
        for event in ("pull_request", "push:", "workflow_call", "workflow_run"):
            self.assertNotIn(event, on)

    def test_no_secret_and_the_least_permissions(self):
        self.assertNotIn("secrets.", self.TEXT)
        self.assertIn("\npermissions: {}\n", self.TEXT)
        self.assertEqual(re.findall(r"permissions: \{ ([a-z-]+: [a-z]+) \}", self.TEXT),
                         ["contents: read", "issues: write"])
        self.assertEqual(self.TEXT.count("${{ github.token }}"), 1)
        self.assertEqual(self.TEXT.count("persist-credentials: false"), 2)

    def test_it_starts_no_other_workflow(self):
        code = "\n".join(line for line in self.TEXT.splitlines() if not line.lstrip().startswith("#"))
        for other in ("upstream", "gh workflow", "dispatches", "actions: write", "uses: ./"):
            self.assertNotIn(other, code)

    def test_the_issue_job_runs_only_on_a_difference(self):
        issue = self.TEXT.split("\n  issue:\n", 1)[1]
        self.assertIn("if: needs.ask.outputs.differs == 'true'", issue)
        self.assertIn("run: make metadata-check-issue", issue)
        self.assertIn("run: make metadata-check\n", self.TEXT)


if __name__ == "__main__":
    unittest.main()
