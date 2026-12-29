#!/usr/bin/env python3
"""Triage the changes to Prowlarr's indexer definitions since the pinned copy.

The definitions are a second upstream of the Prowlarr personality (phase 5,
decision 6C): users get them at run time as the original does (decision 7),
and the repository keeps a pinned copy, ``upstream/prowlarr-definitions.pin``,
which is also their cursor. This script is the daily triage of that cursor:
it says which definitions changed upstream since the pin and, with ``--run``,
runs them against the mocks, so that a change that breaks Unarr's engine is
known before the users meet it::

    scripts/definitions-triage.py triage --fetch
    scripts/definitions-triage.py triage --fetch --run          # the tests too
    scripts/definitions-triage.py triage --target <commit> --format json
    scripts/definitions-triage.py issue --report .cache/upstream-definitions/report.json [--tested DIR]

``triage``:

- the commits of ``github.com/Prowlarr/Indexers`` between the pinned commit
  and the target (``--target``, by default the tip of ``master``) that touch
  ``definitions/v11`` or ``definitions/v12`` (the schema the pinned original
  asks for, with the v11 fallback the server applies), from a bare blobless
  clone in ``<UNARR_CACHE or .cache>/upstream/Indexers.git``;
- the definitions they change, those on the list marked: the Cardigann
  indexers of the fixture (``tests/fixtures/prowlarr/prowlarr.db``), the
  maintainer's list, which the goldens of milestone 5c replay against the
  mock trackers;
- with ``--run``, two runs of the tests, each on a copy of the definitions
  put where the tests read them (``crates/unarr-core/definitions/prowlarr``,
  put back as it was afterwards, whatever happens):

  ``list``
      the pinned copy with the list's definitions at the target laid over
      it: ``tests/contract_prowlarr.rs``, the list's searches, logins and
      downloads against the mocks, compared with the goldens the original
      recorded with the pinned copy. It never fails the triage: any change
      of a definition on the list makes them differ (``differs``), and what
      Unarr does with it is compared once the original has recorded with
      the new copy (``scripts/definitions-bump.py``).
  ``all``
      every definition at the target: ``tests/cardigann_sweep.rs``, each
      definition loaded and its selectors, filters and templates checked,
      with no network. A failure is a definition the engine cannot read.

  A run is skipped when nothing it covers changed.

Writes ``report.json`` and ``report.md`` in ``--out`` (default
``<UNARR_CACHE or .cache>/upstream-definitions``), prints the Markdown, and
appends it to the job's summary when ``GITHUB_STEP_SUMMARY`` is set. It
never moves the pin: ``scripts/definitions-bump.py`` does, after a triage
that passed (``upstream/README.md``, "The pin moves by itself"). In
``GITHUB_OUTPUT``: ``changed`` (a definition changed since the pin) and
``failed``.

``issue`` opens the issue "Prowlarr definitions: an upstream change fails
the tests" when the run ``all`` failed or, with ``--tested``, when the tests
still fail after the recording (the test job's ``tests.json``), unless one
with that title is open.

No tracker or indexer is contacted: the tests answer from the mocks. Upstream
text (commit subjects, file names) is untrusted data, printed in code spans.
"""

from __future__ import annotations

import argparse
import importlib.util
import io
import json
import os
import re
import shutil
import sqlite3
import subprocess
import sys
import tarfile
from dataclasses import dataclass
from pathlib import Path

SCRIPTS = Path(__file__).resolve().parent
REPO = SCRIPTS.parent
PIN = REPO / "upstream" / "prowlarr-definitions.pin"
FIXTURE_DB = REPO / "tests" / "fixtures" / "prowlarr" / "prowlarr.db"
DEST = REPO / "crates" / "unarr-core" / "definitions" / "prowlarr"
INDEXERS_REPO = "https://github.com/Prowlarr/Indexers.git"
BRANCH = "master"
ISSUE_TITLE = "Prowlarr definitions: an upstream change fails the tests"
DEFINITION = re.compile(r"^definitions/(v\d+)/([A-Za-z0-9._-]+)\.yml$")
SCHEMA_DIR = re.compile(r"^definitions/v(\d+)/")

# The tests of each run: (cargo package, test target).
RUNS = {
    "list": [("unarr-api", "contract_prowlarr")],
    "all": [("unarr-core", "cardigann_sweep")],
}


def _load(name: str, file: str):
    if name in sys.modules:
        return sys.modules[name]
    spec = importlib.util.spec_from_file_location(name, SCRIPTS / file)
    module = importlib.util.module_from_spec(spec)
    sys.modules[spec.name] = module
    spec.loader.exec_module(module)
    return module


triage = _load("upstream_triage", "upstream-triage.py")


def log(msg: str) -> None:
    print(f"[definitions] {msg}", file=sys.stderr, flush=True)


def die(msg: str) -> None:
    raise SystemExit(f"[definitions] {msg}")


# --- the pin and the list -----------------------------------------------------


@dataclass
class Pin:
    commit: str
    date: str
    schema: int


def read_pin(path: Path | None = None) -> Pin:
    path = path or PIN
    values = {}
    for line in path.read_text().splitlines():
        line = line.strip()
        if line and not line.startswith("#"):
            key, _, value = line.partition("=")
            values[key.strip()] = value.strip()
    commit, schema = values.get("commit", ""), values.get("schema", "")
    if not triage.SHA.match(commit):
        die(f"{path}: commit is not a full SHA: {commit!r}")
    if not schema.isdigit():
        die(f"{path}: schema is not a number: {schema!r}")
    return Pin(commit, values.get("date", ""), int(schema))


def the_list(db: Path | None = None) -> list[str]:
    """The definitions of the fixture's Cardigann indexers: the maintainer's
    list, which the goldens replay against the mocks."""
    db = db or FIXTURE_DB
    con = sqlite3.connect(f"file:{db}?mode=ro", uri=True)
    try:
        rows = con.execute("SELECT Settings FROM Indexers WHERE Implementation = 'Cardigann'").fetchall()
    finally:
        con.close()
    names = set()
    for (settings,) in rows:
        try:
            name = json.loads(settings or "{}").get("definitionFile")
        except ValueError:
            continue
        if isinstance(name, str) and re.fullmatch(r"[A-Za-z0-9._-]+", name):
            names.add(name)
    return sorted(names)


# --- the changes --------------------------------------------------------------


def schema_dirs(schema: int) -> tuple[str, ...]:
    """The folders the server serves for `schema`: the fallback first, as
    scripts/prowlarr-fixture.sh lays them (v11, then v12 over it)."""
    return tuple(f"definitions/v{v}" for v in range(11, schema + 1))


def changed_definitions(commits: list, on_list: set[str]) -> list[dict]:
    """Per definition, the commits that changed one of its files, and what
    became of it (A, M, D: the last status seen)."""
    out: dict[str, dict] = {}
    for c in commits:
        for status, path in c.changes:
            m = DEFINITION.match(path)
            if not m:
                continue
            entry = out.setdefault(m.group(2), {"name": m.group(2), "on_list": m.group(2) in on_list,
                                                "schemas": [], "commits": [], "status": status[0]})
            if m.group(1) not in entry["schemas"]:
                entry["schemas"].append(m.group(1))
            if c.sha not in entry["commits"]:
                entry["commits"].append(c.sha)
            entry["status"] = status[0]
    return sorted(out.values(), key=lambda e: (not e["on_list"], e["name"]))


def newer_schemas(repo_dir: Path, target: str, schema: int) -> list[int]:
    """Schema folders at the target newer than the pin's: a newer Prowlarr
    would ask the server for them."""
    names = triage.git(repo_dir, "ls-tree", "--name-only", f"{target}:definitions").split()
    return sorted(int(m.group(1)) for n in names if (m := re.fullmatch(r"v(\d+)", n)) and int(m.group(1)) > schema)


def definitions_at(repo_dir: Path, commit: str, schema: int, dest: Path) -> int:
    """The definitions at `commit` as the server serves `schema`: one flat
    folder of `<name>.yml`, the newer schema over the older. Extracted with
    the `data` filter: names from upstream stay inside `dest`."""
    tree = dest.parent / f"{dest.name}.tree"
    shutil.rmtree(tree, ignore_errors=True)
    shutil.rmtree(dest, ignore_errors=True)
    tree.mkdir(parents=True)
    dest.mkdir(parents=True)
    done = subprocess.run(["git", "-C", str(repo_dir), "archive", "--format=tar", commit, "--",
                           *schema_dirs(schema)], capture_output=True)
    if done.returncode != 0:
        die(f"cannot read the definitions at {commit[:12]}: {done.stderr.decode(errors='replace').strip()}")
    with tarfile.open(fileobj=io.BytesIO(done.stdout)) as tar:
        tar.extractall(tree, filter="data")
    count = 0
    for folder in schema_dirs(schema):
        for f in sorted((tree / folder).glob("*.yml")):
            if f.is_file() and not f.is_symlink():
                shutil.copyfile(f, dest / f.name)
                count += 1
    shutil.rmtree(tree)
    (dest / "COMMIT").write_text(commit + "\n")
    return count


# --- the runs -----------------------------------------------------------------


def run_tests(name: str, logs: Path) -> dict:
    """The tests of run `name` on the definitions now in DEST."""
    bump = _load("pin_bump", "pin-bump.py")
    logfile = logs / f"{name}.log"
    logfile.unlink(missing_ok=True)
    code = 0
    result = {"passed": 0, "failed": 0, "failures": []}
    for package, target in RUNS[name]:
        code |= bump.run(["cargo", "test", "-p", package, "--test", target, "--no-fail-fast"], logfile)
    parsed = bump.parse_cargo(logfile.read_text(errors="replace"))
    result.update({k: parsed.get(k, result[k]) for k in ("passed", "failed")})
    result["failures"] = [f.get("name") for f in parsed.get("failures", []) if isinstance(f, dict)]
    result["exit"] = code
    result["status"] = "ok" if code == 0 else "failed"
    return result


def with_definitions(prepare, fn):
    """`fn()` with DEST as `prepare(folder)` makes it; DEST put back after.
    A copy left aside by a run killed before its `finally` (SIGTERM, SIGHUP)
    is the pinned one: it is put back first, and what DEST then held, the
    upstream copy that run laid, goes."""
    keep = pinned_aside()
    if keep.exists():
        log(f"{keep} was left by a run that did not finish: the pinned copy is put back first")
        shutil.rmtree(DEST, ignore_errors=True)
        keep.rename(DEST)
    had = DEST.exists()
    if had:
        DEST.rename(keep)
    try:
        prepare(DEST)
        return fn()
    finally:
        shutil.rmtree(DEST, ignore_errors=True)
        if had:
            keep.rename(DEST)


def pinned_aside() -> Path:
    """Where the pinned copy waits while a run's copy is in DEST (ignored
    by git, as DEST is)."""
    return DEST.parent / f".{DEST.name}.pinned"


# --- the report ---------------------------------------------------------------


def md_code(text: str, limit: int = 100) -> str:
    return triage.md_code(text, limit)


def render(rep: dict) -> str:
    pin, target = rep["pin"], rep["target"]
    lines = [f"## Prowlarr definitions: `{pin['commit'][:12]}` → `{target['commit'][:12]}`", ""]
    lines.append(f"Pinned copy `{pin['commit'][:12]}` ({md_code(pin['date'], 40)}), schema {pin['schema']}; "
                 f"target `{target['commit'][:12]}` on `{BRANCH}` ({md_code(target['date'], 40)}).")
    if not rep["commits"]:
        lines += ["", "Nothing to do: no definition changed since the pin."]
        return "\n".join(lines) + "\n"
    changed = rep["changed"]
    listed = [c for c in changed if c["on_list"]]
    lines.append(f"{len(rep['commits'])} commits touch the definitions; {len(changed)} definitions changed, "
                 f"{len(listed)} of them on the list ({', '.join(f'`{n}`' for n in rep['list'])}).")
    lines += ["", "| Definition | On the list | Change | Commits |", "|---|---|---|---:|"]
    for c in changed[:200]:
        lines.append(f"| {md_code(c['name'], 60)} | {'yes' if c['on_list'] else ''} | "
                     f"{ {'A': 'added', 'D': 'removed'}.get(c['status'], 'changed')} | {len(c['commits'])} |")
    if len(changed) > 200:
        lines.append(f"| … {len(changed) - 200} more | | | |")
    if listed:
        lines += ["", "Commits that change a definition on the list:", ""]
        shas = {s for c in listed for s in c["commits"]}
        for c in rep["commits"]:
            if c["sha"] in shas:
                lines.append(f"- `{c['sha'][:10]}` {md_code(c['subject'])}")
    runs = rep.get("runs") or {}
    if runs:
        lines += ["", "| Run | Tests | Result |", "|---|---|---|"]
        for name, r in runs.items():
            tests = ", ".join(f"`{t}`" for _, t in RUNS[name])
            if r["status"] == "skipped":
                result = f"skipped: {r['why']}"
            else:
                result = f"{r['status']}: {r.get('passed', 0)} passed, {r.get('failed', 0)} failed"
            lines.append(f"| {name} | {tests} | {result} |")
        failing = [(name, f) for name, r in runs.items() for f in r.get("failures", [])]
        if failing:
            lines += ["", "Failing:", ""]
            lines += [f"- {name}: {md_code(str(f), 160)}" for name, f in failing[:40]]
    elif rep["commits"]:
        lines += ["", "The tests were not run (`RUN=1`)."]
    for w in rep.get("warnings", []):
        lines += ["", f"Warning: {w}"]
    if rep.get("run_url"):
        lines += ["", f"Run: {rep['run_url']}"]
    return "\n".join(lines) + "\n"


def failed(rep: dict) -> bool:
    return any(r.get("status") == "failed" for r in (rep.get("runs") or {}).values())


def still_failing(tests: dict) -> list[str]:
    """What fails in a bump's ``tests.json``, the tests that passed when run
    again left out; empty when all is green."""
    cargo, scripts = tests["cargo"], tests["scripts"]
    names = [f["name"] for f in cargo["failures"] if f.get("rerun") != "passed"]
    if cargo["exit"] != 0 and (cargo.get("compile_errors") or not cargo["failures"]):
        names.append(f"cargo test (exit {cargo['exit']})")
    if scripts["exit"] != 0:
        names += [f["name"] for f in scripts["failures"]] or [f"make test-scripts (exit {scripts['exit']})"]
    return names


# --- main ---------------------------------------------------------------------


def cmd_triage(args) -> int:
    pin = read_pin()
    repo_dir = args.repo or triage.cache_dir() / "upstream" / "Indexers.git"
    lock = triage.Lock(INDEXERS_REPO, BRANCH, triage.Version.parse("0.0.0.0"), pin.commit)
    if args.fetch:
        triage.fetch(repo_dir, lock)
    elif not repo_dir.exists():
        die(f"no clone in {repo_dir}: run with --fetch")
    if triage.run_git(repo_dir, "cat-file", "-e", f"{pin.commit}^{{commit}}").returncode != 0:
        die(f"the pinned commit {pin.commit} is not in {repo_dir}: run with --fetch")
    target = triage.git(repo_dir, "rev-parse", "--verify", f"{args.target or 'refs/heads/' + BRANCH}^{{commit}}").strip()
    if not triage.is_ancestor(repo_dir, pin.commit, target):
        die(f"the pinned commit {pin.commit[:12]} is not an ancestor of {target[:12]}")
    names = the_list()
    commits = triage.commits_between(repo_dir, pin.commit, target, schema_dirs(pin.schema))
    changed = changed_definitions(commits, set(names))
    date = triage.git(repo_dir, "log", "-1", "--format=%cI", target).strip()
    warnings = []
    newer = newer_schemas(repo_dir, target, pin.schema)
    if newer:
        warnings.append(f"the target has definitions for schema {', '.join(map(str, newer))}, newer than the "
                        f"pin's {pin.schema}: a newer Prowlarr asks the server for them")
    out = args.out or triage.cache_dir() / "upstream-definitions"
    out.mkdir(parents=True, exist_ok=True)
    rep = {
        "pin": {"commit": pin.commit, "date": pin.date, "schema": pin.schema},
        "target": {"commit": target, "date": date},
        "list": names,
        "commits": [{"sha": c.sha, "date": c.date, "subject": c.subject,
                     "paths": [{"status": s, "path": p} for s, p in c.changes]} for c in commits],
        "changed": changed,
        "runs": {},
        "warnings": warnings,
        "run_url": "",
    }
    if os.environ.get("GITHUB_RUN_ID") and re.fullmatch(r"[\w.-]+/[\w.-]+", os.environ.get("GITHUB_REPOSITORY", "")):
        rep["run_url"] = (f"https://github.com/{os.environ['GITHUB_REPOSITORY']}/actions/runs/"
                          f"{int(os.environ['GITHUB_RUN_ID'])}")
    if args.run:
        rep["runs"] = run_both(repo_dir, pin, target, changed, out / "logs")
    (out / "report.json").write_text(json.dumps(rep, indent=1) + "\n")
    text = render(rep)
    (out / "report.md").write_text(text)
    summary = os.environ.get("GITHUB_STEP_SUMMARY")
    if summary and (args.run or not commits):
        with open(summary, "a", encoding="utf-8") as f:
            f.write(text)
    output = os.environ.get("GITHUB_OUTPUT")
    if output:
        with open(output, "a", encoding="utf-8") as f:
            f.write(f"changed={str(bool(commits)).lower()}\nfailed={str(failed(rep)).lower()}\n")
    if args.format == "json":
        json.dump(rep, sys.stdout, indent=2, ensure_ascii=True)
        print()
    else:
        sys.stdout.write(text)
    return 0


def run_both(repo_dir: Path, pin: Pin, target: str, changed: list[dict], logs: Path) -> dict:
    logs.mkdir(parents=True, exist_ok=True)
    runs: dict = {}
    work = triage.cache_dir() / "upstream-definitions"
    listed = [c["name"] for c in changed if c["on_list"]]
    if not listed:
        runs["list"] = {"status": "skipped", "why": "no definition on the list changed"}
    else:
        pinned, newest = work / "pinned", work / "target"
        definitions_at(repo_dir, pin.commit, pin.schema, pinned)
        definitions_at(repo_dir, target, pin.schema, newest)

        def lay_list(dest: Path) -> None:
            shutil.copytree(pinned, dest)
            for name in listed:
                src = newest / f"{name}.yml"
                if src.is_file():
                    shutil.copyfile(src, dest / src.name)
                else:
                    (dest / f"{name}.yml").unlink(missing_ok=True)
            (dest / "COMMIT").write_text(f"{pin.commit} with {', '.join(listed)} at {target}\n")

        log(f"run list: the pinned copy with {', '.join(listed)} at {target[:12]}")
        runs["list"] = with_definitions(lay_list, lambda: run_tests("list", logs))
        if runs["list"]["status"] == "failed":
            runs["list"]["status"] = "differs"
    if not changed:
        runs["all"] = {"status": "skipped", "why": "no definition changed"}
    else:
        log(f"run all: every definition at {target[:12]}")
        runs["all"] = with_definitions(lambda dest: definitions_at(repo_dir, target, pin.schema, dest),
                                       lambda: run_tests("all", logs))
    return runs


def cmd_issue(args) -> int:
    rep = json.loads(args.report.read_text())
    if not isinstance(rep, dict) or not isinstance(rep.get("pin"), dict) or not isinstance(rep.get("target"), dict):
        die("the report is not a triage's")
    broken: list[str] = []
    if args.tested:
        workflow = _load("upstream_workflow", "upstream-workflow.py")
        broken = still_failing(workflow.check_tests(json.loads((args.tested / "tests.json").read_text())))
    if not failed(rep) and not broken:
        print("no run failed: no issue")
        return 0
    checker = _load("metadata_check", "metadata-check.py")
    gh = checker.GitHub(os.environ.get("GITHUB_REPOSITORY", ""), os.environ.get("GITHUB_TOKEN", ""),
                        os.environ.get("GITHUB_API_URL") or "https://api.github.com")
    found = gh.open_issue_titled(ISSUE_TITLE)
    if found:
        print(f"issue #{found} is open with the same title: no second one")
        return 0
    body = render(rep)
    if broken:
        body += "\nThe tests that still fail after the pinned original recorded with the new copy:\n\n"
        body += "".join(f"- {md_code(n, 160)}\n" for n in broken[:40])
    body += ("\nThe definitions users get at run time come from the Servarr server, as the "
             "original's (phase 5, decision 7): this change reaches them before a new pin. "
             "Fix the engine or the mock's pages: the first daily run that passes then moves "
             "`upstream/prowlarr-definitions.pin` (`upstream/README.md`, \"The pin moves by "
             "itself\").\n")
    issue = gh.call("POST", "/issues", {"title": ISSUE_TITLE, "body": body})
    print(f"opened issue #{issue.get('number') if isinstance(issue, dict) else '?'}")
    return 0


def main(argv: list[str] | None = None) -> int:
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    sub = ap.add_subparsers(dest="cmd", required=True)
    t = sub.add_parser("triage", help="list the changes since the pin; --run runs the tests")
    t.add_argument("--repo", type=Path, help="a bare clone of Prowlarr/Indexers "
                   "(default: <UNARR_CACHE or .cache>/upstream/Indexers.git)")
    t.add_argument("--fetch", action="store_true", help="clone or update the clone first")
    t.add_argument("--target", help="the commit to go to (default: the tip of master)")
    t.add_argument("--run", action="store_true", help="run the tests on the changed definitions")
    t.add_argument("--out", type=Path, help="where the report goes (default: <cache>/upstream-definitions)")
    t.add_argument("--format", choices=("markdown", "json"), default="markdown")
    i = sub.add_parser("issue", help="open the issue of a failed run, unless one is open")
    i.add_argument("--report", type=Path, required=True)
    i.add_argument("--tested", type=Path, help="the test job's results (tests.json), after the recording")
    args = ap.parse_args(argv)
    try:
        return cmd_triage(args) if args.cmd == "triage" else cmd_issue(args)
    except (triage.GitError, ValueError) as err:
        die(f"error: {err}")
    return 1


if __name__ == "__main__":
    sys.exit(main())
