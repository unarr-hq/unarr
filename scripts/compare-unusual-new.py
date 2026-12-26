#!/usr/bin/env python3
"""What differs from the originals on unusual requests and data, and did not.

    make compare-unusual-new APP=sonarr      # both comparisons, against the baseline
    make compare-unusual-baseline            # the baseline again, from the reports in .cache

``compare-unusual.py`` and ``compare-unusual-data.py`` list everything that
differs. ``compare-unusual-known.json`` has what is meant to; what is not
fixed yet is in ``compare-unusual-baseline.json``, so that a run which nobody
watches (.github/workflows/compare-unusual.yml, upstream-checks.yml) can tell
what is new.

The baseline counts, it does not list cases. For each application and each
comparison an entry is a cause: what was altered and what each side did of it
(for the data, what was looked at). Under it stands each resource (for the
data, the fields that differ) with the number of cases that differ. More cases
than that are new, and so is a resource or a cause that is not there: a second
field that breaks as a known one does is seen. What the count cannot show is
one case fixed and another broken by the same cause in the same resource.

A fix often leaves a smaller difference behind: a save that lost data is now
refused, in other words. So a known case of a request may move to another
outcome of the same alteration and resource that is no worse; one that moves
to a worse one is new.

Fewer cases, or none, is no error: the report says the entry can go.

A run that could not finish is no difference: ``run`` then exits with 1 and
leaves no ``compare-unusual-new/<app>.json``. Otherwise it exits with 0,
whatever differs. That file comes from a job that ran an original: who opens
the issue or writes the comment reads it as data (``checked``, ``fence``).
"""

from __future__ import annotations

import argparse
import importlib.util
import json
import os
import re
import shutil
import subprocess
import sys
from collections import Counter
from pathlib import Path

SCRIPTS = Path(__file__).resolve().parent
REPO = SCRIPTS.parent
BASELINE = SCRIPTS / "compare-unusual-baseline.json"
COMPARISONS = {"requests": "compare-unusual", "data": "compare-unusual-data"}
EXAMPLES = 4  # cases shown for each thing that is new


def load_script(name: str):
    spec = importlib.util.spec_from_file_location(name.replace("-", "_"), SCRIPTS / f"{name}.py")
    module = importlib.util.module_from_spec(spec)
    sys.modules[spec.name] = module
    spec.loader.exec_module(module)
    return module


unusual = load_script("compare-unusual")
checks = load_script("upstream-checks")
APPS = unusual.APPS


def die(msg: str) -> None:
    raise SystemExit(f"compare-unusual-new: {msg}")


# ------------------------------------------------------------- the baseline

def did(text: str) -> str:
    """What a side did, without its words: they name the case. A provider
    that cannot be reached is a 400 one time and a 500 the next."""
    if unusual.PASSING.search(text):
        return "not reached"
    found = re.match(r"\d{3}\b|no answer|<absent>|(yes|no)$", text)
    return found.group(0) if found else "an answer"


def key_of(of: str, each: dict) -> tuple[str, str]:
    """The cause and the resource a case is counted under; a PUT and a POST
    of it are told apart by what they answer."""
    sides = f"{did(each['original'])} → {did(each['unarr'])}"
    if of == "data":
        return each["look"], each["field"] or sides
    method, route = each["request"].split(" ", 1)
    family = unusual.family_of(unusual.Case(each["case"], method, route, route))
    resource = re.sub(r"(/\{id\}|/1)$", "", unusual.short(route))
    return f"{family}: {sides}. {unusual.RANKS[each['rank']]}", resource if method in ("PUT", "POST") else f"{method} {resource}"


def counted(of: str, report: dict) -> dict[tuple[str, str], list[dict]]:
    out: dict[tuple[str, str], list[dict]] = {}
    for each in report["each"]:
        if not each["known"]:
            out.setdefault(key_of(of, each), []).append(each)
    return out


def written(baseline: dict) -> str:
    """One line a cause, so that a change of it reads as one."""
    apps = []
    for app in APPS:
        parts = []
        for of in COMPARISONS:
            causes = baseline.get(app, {}).get(of, {})
            rows = ",\n".join(f"   {json.dumps(c, ensure_ascii=False)}: {json.dumps(dict(sorted(causes[c].items())), ensure_ascii=False)}" for c in sorted(causes))
            parts.append(f'  "{of}": {{\n{rows}\n  }}' if rows else f'  "{of}": {{}}')
        apps.append(f' "{app}": {{\n' + ",\n".join(parts) + "\n }")
    return "{\n" + ",\n".join(apps) + "\n}\n"


def read_reports(root: Path, app: str) -> dict[str, dict]:
    return {of: json.loads(path.read_text(encoding="utf-8")) for of, name in COMPARISONS.items()
            if (path := root / name / app / "report.json").is_file()}


def write_baseline(root: Path) -> None:
    """What the reports there say; the rest of the baseline stays."""
    baseline = json.loads(BASELINE.read_text(encoding="utf-8")) if BASELINE.is_file() else {}
    for app in APPS:
        for of, report in read_reports(root, app).items():
            if report["partial"]:
                die(f"{root / COMPARISONS[of] / app}: not a whole run against Unarr, run it again")
            causes: dict[str, dict[str, int]] = {}
            for (cause, where), cases in counted(of, report).items():
                causes.setdefault(cause, {})[where] = len(cases)
            baseline.setdefault(app, {})[of] = causes
            print(f"{app}, {of}: {len(causes)} causes, {sum(map(len, causes.values()))} entries")
    BASELINE.write_text(written(baseline), encoding="utf-8")


# ------------------------------------------------------------- what is new

def rank_of(cause: str) -> int:
    """How bad a cause of the requests is, 0 the worst; the data's has no rank."""
    return next((i for i, rank in enumerate(unusual.RANKS) if cause.endswith(f". {rank}")), len(unusual.RANKS))


def shown(of: str, each: dict) -> str:
    place = f"{each['request']}, {each['field'] or 'the body'}, " if of == "requests" else ""
    return f"{place}{each['case']}: {each['original']} → {each['unarr']}"[:600]


def compared(app: str, reports: dict[str, dict], baseline: dict) -> dict:
    """What the reports have beyond the baseline, and what of it they no longer have."""
    new, gone, cases = [], [], 0
    for of, report in reports.items():
        cases += report["cases"]
        now = counted(of, report)
        before = {(c, r): n for c, requests in baseline.get(app, {}).get(of, {}).items() for r, n in requests.items()}
        # What the baseline has too many of, for the cases that moved.
        spare = {k: n - len(now.get(k, [])) for k, n in before.items() if n > len(now.get(k, []))}
        for (cause, where), found in sorted(now.items(), key=lambda x: (rank_of(x[0][0]), x[0])):
            known = before.get((cause, where), 0)
            for (other, place), n in spare.items() if of == "requests" else ():
                if place == where and other.split(": ")[0] == cause.split(": ")[0] and rank_of(other) <= rank_of(cause):
                    moved = max(0, min(n, len(found) - known))
                    spare[other, place] -= moved
                    known += moved
            if len(found) > known:
                new.append({"of": of, "cause": cause, "where": where, "count": len(found), "known": known,
                            "examples": [shown(of, e) for e in found[:EXAMPLES]]})
        gone += [{"of": of, "cause": c, "where": r, "count": len(now.get((c, r), [])), "known": n}
                 for (c, r), n in sorted(before.items()) if len(now.get((c, r), [])) < n]
    return {"app": app, "cases": cases, "new": new, "gone": gone}


def unfinished(reports: dict[str, dict], result: dict) -> str:
    """Why the run is no comparison, or nothing. An original that answers no
    more, or did not start, where it did before, is the run's failure."""
    missing = [name for of, name in COMPARISONS.items() if of not in reports]
    if missing:
        return f"{' and '.join(missing)} did not finish"
    for entry in result["new"]:
        if "no answer → " in f"{entry['cause']} {entry['where']}" or (entry["cause"], entry["where"]) == ("the application starts", "no → yes"):
            return f"the original did not answer ({entry['examples'][0][:300]})"
    return ""


def run(app: str, repo: Path, unarrd: Path, out: Path) -> int:
    """Both comparisons, with the scripts of `repo`, and what is new."""
    new = out / "compare-unusual-new" / f"{app}.json"
    new.parent.mkdir(parents=True, exist_ok=True)
    new.unlink(missing_ok=True)
    for name in COMPARISONS.values():
        shutil.rmtree(out / name / app, ignore_errors=True)
        # Their status is 1 when something differs and when they break: the report tells.
        subprocess.run([sys.executable, "-I", str(repo / "scripts" / f"{name}.py"), "--app", app, "--unarrd", str(unarrd), "--out", str(out / name)],
                       cwd=repo, check=False)
    reports = read_reports(out, app)
    result = compared(app, reports, json.loads(BASELINE.read_text(encoding="utf-8")))
    why = unfinished(reports, result)
    if why:
        print(f"{app}: not finished, so nothing is said of what differs: {why}", file=sys.stderr)
        return 1
    new.write_text(json.dumps(result, indent=1, ensure_ascii=False) + "\n", encoding="utf-8")
    print(text(result))
    return 0


# --------------------------------------------------------------- the report

def checked(result, app: str) -> dict:
    """What `run` left, read as untrusted: its shape, and nothing else in it."""
    def entry(e, examples: bool) -> dict:
        if not isinstance(e, dict) or e.get("of") not in COMPARISONS or not all(isinstance(e.get(k), str) for k in ("cause", "where")) \
                or not all(type(e.get(k)) is int for k in ("count", "known")):
            die("the result: an entry not understood")
        given = e.get("examples") if examples else []
        if not isinstance(given, list) or not all(isinstance(x, str) for x in given):
            die("the result: examples not understood")
        return {**{k: e[k] for k in ("of", "cause", "where", "count", "known")}, "examples": given[:EXAMPLES]}

    if not isinstance(result, dict) or result.get("app") != app or type(result.get("cases")) is not int \
            or not all(isinstance(result.get(k), list) for k in ("new", "gone")):
        die(f"the result is not {app}'s")
    return {"app": app, "cases": result["cases"], "new": [entry(e, True) for e in result["new"]], "gone": [entry(e, False) for e in result["gone"]]}


def text(result: dict) -> str:
    """Plain lines: whoever puts them on GitHub fences them."""
    lines = [f"{result['app']}: {result['cases']} cases, {len(result['new'])} new" + (f", {len(result['gone'])} entries of the baseline that can go or shrink" if result["gone"] else "")]
    for e in result["new"]:
        lines += ["", f"[{e['of']}] {e['cause']} | {e['where']}", f"  {e['count']} cases" + (f", {e['known']} of them known. Some of the {e['count']}:" if e["known"] else ", such as:")]
        lines += [f"  - {x}" for x in e["examples"]]
    if result["gone"]:
        lines += ["", "In the baseline and no longer so:"] + [f"  [{e['of']}] {e['cause']} | {e['where']}: {e['known']} cases, now {e['count']}" for e in result["gone"]]
    return "\n".join(lines)


def title(app: str) -> str:
    return f"{app.capitalize()}: something new differs from the original on unusual requests or data"


def body(result: dict, version: str, commit: str, run_url: str) -> str:
    """The issue, under the headings of .github/ISSUE_TEMPLATE/differs.yml."""
    app, kinds = result["app"], sorted({e["of"] for e in result["new"]}, reverse=True)
    return "\n".join([
        "### Personality", "", app, "", "### Version of the original compared", "", version, "", "### Unarr version", "", f"`main` at {commit}", "",
        "### Request or screen", "",
        f"The weekly comparison found {len(result['new'])} things that differ and are not in `scripts/compare-unusual-baseline.json`. "
        "Each has what was altered (or looked at), its resource (or fields), and some cases as *original → Unarr*.", "",
        checks.fence(text({**result, "gone": []}), lines=400, chars=45000), "",
        f"The whole reports are in the run's artifact `compare-unusual-{app}`: {run_url}", "", "To repeat it:", "",
        "```sh", *(f"make {COMPARISONS[k]} APP={app}" for k in kinds), "```", "",
        "### What the original answers or does", "", "Above, before each arrow.", "", "### What Unarr answers or does", "", "Above, after each arrow.", "",
        "### What to do", "",
        "Fix it; or, when it is wanted, add it to `scripts/compare-unusual-known.json` with its reason; or, to fix it later, "
        f"run `make compare-unusual-new APP={app}` and `make compare-unusual-baseline`, and commit the baseline. "
        "While this issue is open the weekly run opens no other for this application.", ""])


def open_issues(reports: Path, gh, commit: str, run_url: str) -> None:
    """One issue an application with something new, unless it has one open."""
    for app in APPS:
        path = reports / f"compare-unusual-{app}" / "compare-unusual-new" / f"{app}.json"
        if not path.is_file():
            print(f"{app}: its run did not finish, no issue")
            continue
        result = checked(json.loads(path.read_text(encoding="utf-8")), app)
        if not result["new"]:
            print(f"{app}: nothing new")
        elif found := gh.open_issue_titled(title(app)):
            print(f"{app}: issue #{found} is open")
        else:
            version = checks.read_pin(REPO / "upstream" / f"{app}.pin").get("version", "")
            print(f"{app}: opened issue #{gh.call('POST', '/issues', {'title': title(app), 'body': body(result, version, commit, run_url)})['number']}")


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    sub = parser.add_subparsers(dest="cmd", required=True)
    r = sub.add_parser("run", help="run both comparisons on one application and say what is new")
    r.add_argument("--app", choices=APPS, required=True)
    r.add_argument("--repo", type=Path, default=REPO, help="the checkout whose originals and scripts are run")
    r.add_argument("--unarrd", type=Path)
    r.add_argument("--out", type=Path, default=REPO / ".cache")
    b = sub.add_parser("baseline", help="write the baseline from the reports there are")
    b.add_argument("--reports", type=Path, nargs="+", default=[REPO / ".cache"], help="folders with compare-unusual/<app>/report.json and compare-unusual-data/<app>/report.json")
    i = sub.add_parser("issue", help="open the issues of what the runs found new")
    i.add_argument("--reports", type=Path, required=True)
    args = parser.parse_args()
    if args.cmd == "run":
        repo = args.repo.resolve()
        return run(args.app, repo, (args.unarrd or repo / "target/debug/unarrd").resolve(), args.out.resolve())
    if args.cmd == "baseline":
        for root in args.reports:
            write_baseline(root)
        return 0
    env = os.environ
    gh = load_script("metadata-check").GitHub(env.get("GITHUB_REPOSITORY", ""), env.get("GITHUB_TOKEN", ""), env.get("GITHUB_API_URL") or "https://api.github.com")
    open_issues(args.reports, gh, env.get("GITHUB_SHA", ""), env.get("RUN_URL", ""))
    return 0


if __name__ == "__main__":
    sys.exit(main())
