#!/usr/bin/env python3
"""The same packed downloads through Unpackerr and through Unarr: what reaches
the library, and what is left behind.

    make compare-unpackerr UNPACKERR=/path/to/unpackerr RAR=/path/to/rar

Side A is unarrd with the extraction off and the real Unpackerr beside it;
side B is unarrd that extracts (`UNARR_EXTRACT_ARCHIVES`), alone. Each has its
own copy of the fixtures' databases, of the library's folders and of the
downloads, and its own download clients: `mock-servarr.py`, and one that plays
Mularr (a lone file, no output path). Both run at once, until nothing moves.

A case is one way a download can be packed, for each application it makes
sense for, with a series, a movie or an artist of its own. The report is
``.cache/compare-unpackerr/report.md``. Status 1: B misses a file that A
brings, or neither brings a download that is whole, which proves nothing. What
B alone brings is listed, and so is the rest that differs: the files left in
the downloads, the queue, the modes. A comparison that could not finish fails
too.

`rar` must be 6.x or older: 7 no longer writes RAR4. `7z`, `tar`, `gzip` and
`bzip2` are the system's, and so is `ffprobe`, which the import uses.
"""

from __future__ import annotations

import argparse
import contextlib
import datetime
import hashlib
import importlib.util
import json
import os
import random
import re
import shutil
import sqlite3
import subprocess
import sys
import threading
import time
import urllib.parse
import urllib.request
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from typing import Callable, NamedTuple

SCRIPTS = Path(__file__).resolve().parent
spec = importlib.util.spec_from_file_location("compare_unusual_data", SCRIPTS / "compare-unusual-data.py")
data = importlib.util.module_from_spec(spec)
sys.modules[spec.name] = data
spec.loader.exec_module(data)
checks, confinement = data.load_script("upstream-checks"), data.load_script("confine-to-mock")

REPO, KEY = data.REPO, data.KEY
APPS = ("sonarr", "radarr", "lidarr")
VIDEO = ("sonarr", "radarr")
OUT = REPO / ".cache/compare-unpackerr"
PORTS = {"A": 21000, "B": 22000}  # the mock, Mularr, then the applications
PASSWORD = "secret"
TABLE = {"sonarr": "Series", "radarr": "Movies", "lidarr": "Artists"}
# What Unarr says in the queue while it has not finished with an archive.
WORKING = re.compile(r"Waiting for its turn to be extracted|Extracting|to be tried again soon|It starts when there is enough")
QUIET = {"A": 120, "B": 60}  # seconds without a change that end a side
AT_LEAST, AT_MOST = 180, 45 * 60


def log(*a) -> None:
    print("[compare-unpackerr]", *a, file=sys.stderr, flush=True)


# ------------------------------------------------------------- the downloads
#
# A packer writes the archives of `files` in `out`, named after `stem`.

Packer = Callable[[list[Path], Path, str], None]
TOOLS = {"rar": "rar"}


def run(*command, **kwargs) -> None:
    subprocess.run([str(c) for c in command], check=True, stdout=kwargs.pop("stdout", subprocess.DEVNULL), **kwargs)


def rar(*flags: str) -> Packer:
    return lambda files, out, stem: run(TOOLS["rar"], "a", "-idq", "-cfg-", "-ep", *flags, out / f"{stem}.rar", *files)


def seven(ext: str, *flags: str) -> Packer:
    return lambda files, out, stem: run("7z", "a", "-bso0", *flags, out / f"{stem}.{ext}", *files)


def tar(ext: str) -> Packer:
    return lambda files, out, stem: run("tar", "-C", files[0].parent, "-caf", out / f"{stem}.{ext}", *[f.name for f in files])


def each(tool: str, ext: str) -> Packer:
    """An archive of its own for each file: these formats hold one."""
    def pack(files: list[Path], out: Path, stem: str) -> None:
        for file in files:
            with (out / f"{file.name}.{ext}").open("wb") as f:
                run(tool, "-c", file, stdout=f)
    return pack


def nested(inner: Packer, outer: Packer) -> Packer:
    def pack(files: list[Path], out: Path, stem: str) -> None:
        inside = out.with_name(out.name + ".inside")
        inside.mkdir()
        inner(files, inside, stem)
        outer(sorted(inside.iterdir()), out, stem)
    return pack


def subfolders(inner: Packer) -> Packer:
    """An archive in a folder of its own for each episode, or for each half
    of an album."""
    def pack(files: list[Path], out: Path, stem: str) -> None:
        media = [f for f in files if f.suffix != ".nfo"]
        groups = {"CD1": media[:2], "CD2": media[2:]} if media[0].suffix == ".mp3" else {f.stem: [f] for f in media}
        for name, group in groups.items():
            (out / name).mkdir()
            inner(group, out / name, name)
    return pack


def with_sample(inner: Packer) -> Packer:
    def pack(files: list[Path], out: Path, stem: str) -> None:
        inner(files, out, stem)
        (out / "Sample").mkdir()
        shutil.copyfile(REPO / "tests/fixtures/media/sample.mkv", out / "Sample" / f"{stem}-sample.mkv")
    return pack


def cut(inner: Packer) -> Packer:
    """The last volume is missing; of an archive in one file, its second half."""
    def pack(files: list[Path], out: Path, stem: str) -> None:
        inner(files, out, stem)
        # `.r00`, `.r01` and so on come after the `.rar`, but not by name.
        volumes = sorted(out.iterdir(), key=lambda f: (f.suffix != ".rar", f.name))
        if len(volumes) > 1:
            volumes[-1].unlink()
        else:
            os.truncate(volumes[0], volumes[0].stat().st_size // 2)
    return pack


class Case(NamedTuple):
    label: str
    pack: Packer
    client: str = "usenet"  # or "torrent", which seeds to the end, or "Mularr"
    apps: tuple[str, ...] = APPS
    lone: bool = False  # the download is the archive, with no folder
    whole: bool = True  # there is something to import
    pack_of: int = 1  # the episodes of a season pack
    password: bool = False


CASES = [
    Case("RAR4", rar("-ma4")),
    Case("RAR4, solid", rar("-ma4", "-s"), "torrent"),
    Case("RAR4 in volumes, `.part01.rar`", rar("-ma4", "-v10k"), "torrent"),
    Case("RAR4 in volumes, `.r00`", rar("-ma4", "-vn", "-v10k")),
    Case("RAR4 in volumes, `.r00`", rar("-ma4", "-vn", "-v10k"), "torrent"),
    Case("RAR4 in volumes, solid", rar("-ma4", "-s", "-v10k")),
    Case("RAR5", rar("-ma5")),
    Case("RAR5", rar("-ma5"), "torrent"),
    Case("RAR5, solid", rar("-ma5", "-s")),
    Case("RAR5 in volumes, `.part01.rar`", rar("-ma5", "-v10k")),
    Case("RAR5 in volumes, solid", rar("-ma5", "-s", "-v10k"), "torrent"),
    Case("ZIP", seven("zip", "-tzip")),
    Case("7z", seven("7z", "-t7z"), "torrent"),
    Case("7z in volumes, `.7z.001`", seven("7z", "-t7z", "-v40k")),
    Case("tar", tar("tar")),
    Case("tar.gz", tar("tar.gz"), "torrent"),
    Case("tgz", tar("tgz")),
    Case("tar.bz2", tar("tar.bz2"), "torrent"),
    Case("tbz2", tar("tbz2")),
    Case("gz", each("gzip", "gz")),
    Case("bz2", each("bzip2", "bz2"), "torrent"),
    Case("lone RAR, no folder", rar("-ma5"), "torrent", lone=True),
    Case("lone RAR, no folder, no output path", rar("-ma5"), "Mularr", lone=True),
    Case("lone ZIP, no folder, no output path", seven("zip", "-tzip"), "Mularr", lone=True),
    Case("season pack, an archive in each subfolder", subfolders(rar("-ma4", "-vn", "-v10k")), "torrent", ("sonarr",), pack_of=3),
    Case("season pack, an archive in each subfolder", subfolders(rar("-ma5")), "usenet", ("sonarr",), pack_of=3),
    Case("two discs, an archive in each subfolder", subfolders(rar("-ma5")), "usenet", ("lidarr",)),
    Case("RAR in a ZIP", nested(rar("-ma4"), seven("zip", "-tzip"))),
    Case("RAR in a RAR", nested(rar("-ma5"), rar("-ma5")), "torrent"),
    Case("RAR in volumes with a sample beside", with_sample(rar("-ma4", "-vn", "-v10k")), "usenet", VIDEO),
    Case("RAR in volumes with a sample beside", with_sample(rar("-ma4", "-vn", "-v10k")), "torrent", VIDEO),
    Case("RAR4 with a password", rar("-ma4", f"-p{PASSWORD}"), password=True),
    Case("RAR5 with a password, names encrypted", rar("-ma5", f"-hp{PASSWORD}"), password=True),
    Case("7z with a password, names encrypted", seven("7z", "-t7z", f"-p{PASSWORD}", "-mhe=on"), password=True),
    Case("ZIP with a password", seven("zip", "-tzip", f"-p{PASSWORD}"), password=True),
    Case("damaged: a RAR cut in half", cut(rar("-ma5")), whole=False),
    Case("damaged: the last volume missing", cut(rar("-ma4", "-vn", "-v10k")), "torrent", whole=False),
]


def media_of(app: str, home: data.Home, stem: str, episodes: int) -> dict[str, bytes]:
    """The files to pack. The videos are random digits: they compress to half,
    and `ffprobe` takes them for nothing, where it takes some random bytes for
    a video with no audio, which Radarr refuses. `.flv`, since a small file of
    another kind is taken for a sample."""
    if app == "lidarr":
        return {f"{n:02d} - Part {n}.mp3": home.clip(n) for n in (1, 2, 3, 4)}
    noise = random.Random(home.slug)
    names = [stem] if episodes == 1 else [stem.replace(".S01.", f".S01E{n:02d}.") for n in range(1, episodes + 1)]
    return {f"{name}.flv": noise.randbytes(100_000).hex().encode() for name in names}


class Download(NamedTuple):
    app: str
    slug: str
    case: Case
    title: str
    path: Path  # what the client has: a folder or an archive
    hashes: frozenset[str]  # of the files to import


def make(app: str, home: data.Home, case: Case, samples: Path) -> Download:
    work = samples / home.slug
    stem = data.release_title(app, home.title)
    if case.pack_of > 1:
        stem = stem.replace(".S01E01.", ".S01.")
    title = stem + (f"{{{{{PASSWORD}}}}}" if case.password else "")
    media, out = work / "media", work / title
    media.mkdir(parents=True)
    out.mkdir()
    files = media_of(app, home, stem, case.pack_of)
    for name, content in files.items():
        (media / name).write_bytes(content)
    (media / f"{stem}.nfo").write_text("A second file, for the solid ones.\n")
    case.pack(sorted(media.iterdir()), out, stem)
    if case.lone:
        (out,) = out.iterdir()
    return Download(app, home.slug, case, out.name, out, frozenset(hashlib.sha256(c).hexdigest() for c in files.values()))


# ----------------------------------------------------------------- the sides

class Mularr(ThreadingHTTPServer):
    """What Mularr's qBittorrent interface answers, as recorded in
    `tests/fixtures/downloadclients/*qbittorrent-compat-import`: lone files in
    one shared folder, an API too old to say each one's path."""

    def __init__(self, port: int, folder: Path):
        self.folder, self.items = folder, []
        super().__init__(("127.0.0.1", port), MularrHandler)
        threading.Thread(target=self.serve_forever, daemon=True).start()


class MularrHandler(BaseHTTPRequestHandler):
    def log_message(self, *a) -> None:
        pass

    def answer(self) -> None:
        url = urllib.parse.urlsplit(self.path)
        form = self.rfile.read(int(self.headers.get("Content-Length") or 0)).decode()
        q = dict(urllib.parse.parse_qsl(url.query) + urllib.parse.parse_qsl(form))
        what, folder, items = url.path.removeprefix("/api/v2/"), str(self.server.folder), self.server.items
        body: object = "Ok."
        if what == "app/webapiVersion":
            body = "2.0"
        elif what == "app/preferences":
            body = {"save_path": folder, "dht": True, "max_ratio_enabled": False, "max_ratio": -1, "max_seeding_time_enabled": False, "max_seeding_time": -1}
        elif what == "torrents/info":
            body = [i for i in items if q.get("category") in (None, i["category"])]
        elif what == "torrents/files":
            body = [{"index": 0, "name": i["name"], "size": i["size"], "progress": 1, "priority": 1} for i in items if i["hash"] == q["hash"].lower()]
        elif what == "torrents/properties":
            body = {"save_path": folder, "seeding_time": 67}
        elif what == "torrents/delete":
            for i in [i for i in items if i["hash"] in q["hashes"].lower().split("|")]:
                items.remove(i)
                if q.get("deleteFiles") == "true":
                    (self.server.folder / i["name"]).unlink(missing_ok=True)
        raw = (body if isinstance(body, str) else json.dumps(body)).encode()
        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(raw)))
        self.end_headers()
        self.wfile.write(raw)

    do_GET = do_POST = answer


def ask(url: str, body: bytes | None = None, headers: dict | None = None) -> bytes:
    opener = urllib.request.build_opener(urllib.request.ProxyHandler({}))
    with opener.open(urllib.request.Request(url, body, {"X-Api-Key": KEY, **(headers or {})}), timeout=60) as r:
        return r.read()


class Side:
    def __init__(self, name: str, stack: contextlib.ExitStack):
        self.name, self.stack = name, stack
        self.root = OUT / f"side-{name}"
        self.downloads = self.root / "downloads"
        self.mock, self.mularr_port = PORTS[name], PORTS[name] + 1
        self.ports = {app: PORTS[name] + 2 + i for i, app in enumerate(APPS)}
        for folder in (self.downloads / "emule", *(self.library(app) for app in APPS)):
            folder.mkdir(parents=True)
        self.start("mock", sys.executable, "-I", SCRIPTS / "mock-servarr.py", "--listen", f"127.0.0.1:{self.mock}", "--fixtures", REPO / "tests/fixtures",
                   "--downloads", self.downloads, "--tv", self.library("sonarr"), "--movies", self.library("radarr"), "--music", self.library("lidarr"))
        self.mularr = Mularr(self.mularr_port, self.downloads / "emule")
        stack.callback(self.mularr.shutdown)
        self.seen: dict = {}
        self.changed = time.monotonic()

    def library(self, app: str) -> Path:
        return self.root / data.ROOT[app].lstrip("/")

    def start(self, name: str, *command, env: dict | None = None) -> object:
        return self.stack.enter_context(checks.Process([str(c) for c in command], OUT / "logs" / f"{name}-{self.name}.log", {**os.environ, **(env or {})}))

    def add(self, d: Download) -> str:
        """Gives a finished download to its client: its id there."""
        category, link = data.CATEGORY[d.app], f"http://x/{d.title}"
        mock = f"http://127.0.0.1:{self.mock}"
        if d.case.client == "Mularr":
            place, id_ = self.downloads / "emule" / d.title, hashlib.sha1(link.encode()).hexdigest()
            self.mularr.items.append({"hash": id_, "name": d.title, "size": d.path.stat().st_size, "progress": 1, "state": "pausedUP", "save_path": str(place.parent), "added_on": 1794229810, "eta": 0,
                                      "category": category, "ratio": 0, "seeding_time": 67, "ratio_limit": 0, "seeding_time_limit": -1, "inactive_seeding_time_limit": -1})
            id_ = id_.upper()
        elif d.case.client == "torrent":
            # The mock's torrents seed to the end: no limit, never removable.
            ask(f"{mock}/qbittorrent/api/v2/torrents/add", urllib.parse.urlencode({"urls": link, "category": category}).encode(), {"Authorization": f"Bearer {KEY}"})
            place, id_ = self.downloads / category / d.title, hashlib.sha1(link.encode()).hexdigest().upper()
            ask(f"{mock}/mock/qbittorrent/complete?clip=none&id={id_}", b"")
        else:
            query = urllib.parse.urlencode({"mode": "addurl", "apikey": KEY, "cat": category, "name": f"{link}.nzb"})
            (id_,) = json.loads(ask(f"{mock}/sabnzbd/api?{query}"))["nzo_ids"]
            place = self.downloads / "complete" / category / d.title
            ask(f"{mock}/mock/sabnzbd/complete?clip=none&id={id_}", b"")
        shutil.rmtree(place, ignore_errors=True)
        place.parent.mkdir(parents=True, exist_ok=True)
        (shutil.copyfile if d.path.is_file() else shutil.copytree)(d.path, place)
        return id_

    def plant(self, app: str, first: int, made: dict[str, Download], now: datetime.datetime) -> None:
        """The database: an item for each case, its download grabbed."""
        folder = self.root / "unarr" / app
        folder.mkdir(parents=True)
        fixture = REPO / "tests/fixtures" / app
        config = (fixture / "config.xml").read_text(encoding="utf-8")
        (folder / "config.xml").write_text(re.sub(r"<Port>\d+</Port>", f"<Port>{self.ports[app]}</Port>", config), encoding="utf-8")
        db = folder / f"{app}.db"
        shutil.copyfile(fixture / db.name, db)
        confinement.confine(db, self.mock, app)
        with contextlib.closing(sqlite3.connect(db)) as connection, connection:
            stage = data.Stage(app, connection, self.mock, now)
            client, grabbed = stage.row("DownloadClients"), stage.row("History", "EventType = 1")
            data.only_clones(stage)
            # The numbers go on from an application to the next: the slug
            # alone then says whose a file is.
            stage.labels = {str(n): "" for n in range(first)}
            media = data.MEDIA[app]
            category = {f"{media[0].lower()}{media[1:]}Category": data.CATEGORY[app], f"recent{media}Priority": 0, f"older{media}Priority": 0}
            local = {"host": "127.0.0.1", "useSsl": False, "apiKey": KEY, "username": "", "password": "", **category}
            for name, kind, more in (("SABnzbd", "Sabnzbd", {"port": self.mock, "urlBase": "sabnzbd", f"recent{media}Priority": -100, f"older{media}Priority": -100}),
                                     ("qBittorrent", "QBittorrent", {"port": self.mock, "urlBase": "qbittorrent", "initialState": 0}),
                                     ("Mularr", "QBittorrent", {"port": self.mularr_port, "urlBase": "", "initialState": 0})):
                stage.add("DownloadClients", client, Enable=1, Name=name, Implementation=kind, ConfigContract=f"{kind}Settings", Settings={**local, **more},
                          Priority=1, RemoveCompletedDownloads=1, RemoveFailedDownloads=1, Tags=[])
            quality = {"quality": 1 if app == "lidarr" else 3, "revision": {"version": 1, "real": 0, "isRepack": False}}
            for case in CASES:
                if app not in case.apps:
                    continue
                home = data.Home(stage, case.label)
                if home.slug not in made:
                    made[home.slug] = make(app, home, case, OUT / "samples")
                download = made[home.slug]
                row = {**grabbed, "SourceTitle": download.title, "DownloadId": self.add(download), "Quality": quality, "Date": stage.date(hours=1)}
                ids = stage.ids
                for n in range(1, case.pack_of + 1):
                    stage.add("History", row, **{"sonarr": lambda: {"SeriesId": home.id, "EpisodeId": ids[f"{home.slug}-{n}"]}, "radarr": lambda: {"MovieId": home.id},
                                                 "lidarr": lambda: {"ArtistId": home.id, "AlbumId": ids[f"{home.slug}-album"], "TrackId": 0}}[app]())
            for table in ("RootFolders", TABLE[app]):
                connection.execute(f"UPDATE {table} SET Path = ? || Path", (str(self.root),))

    def go(self, unarrd: Path, unpackerr: Path) -> None:
        # The owner of the instance this answers for has the originals of the
        # three applications deleted, by either.
        extract = {"UNARR_EXTRACT_ARCHIVES": "true", "UNARR_EXTRACT_DELETE_ARCHIVES": "true"} if self.name == "B" else {"UNARR_EXTRACT_ARCHIVES": "false"}
        process = self.start("unarrd", unarrd, "--data", self.root / "unarr", "--personalities", ",".join(APPS), "--bind", "127.0.0.1", env={"RUST_LOG": "info,unarr_core=debug", **extract})
        for app in APPS:
            checks.wait_up(self.api(app, "system/status"), 300, process)
        if self.name == "A":
            # The owner's settings, with the times as short as it takes them.
            config = ('debug = true\ninterval = "15s"\nstart_delay = "15s"\nretry_delay = "5s"\nmax_retries = 3\nparallel = 1\nfile_mode = "0664"\ndir_mode = "0775"\n'
                      '[webserver]\nlisten_addr = ""\n')
            for app in APPS:
                config += (f'[{app}.0]\nurl = "http://127.0.0.1:{self.ports[app]}"\napi_key = "{KEY}"\npaths = {json.dumps([str(self.downloads), str(self.downloads / "emule")])}\n'
                           'protocols = "torrent,TorrentDownloadProtocol,usenet,UsenetDownloadProtocol"\ndelete_orig = true\ndelete_delay = "1s"\n')
            (self.root / "unpackerr").mkdir()
            (self.root / "unpackerr/unpackerr.conf").write_text(config)
            self.unpackerr = self.start("unpackerr", unpackerr, "-c", self.root / "unpackerr/unpackerr.conf")

    def api(self, app: str, path: str) -> str:
        return f"http://127.0.0.1:{self.ports[app]}{data.API[app]}/{path}"

    # -- what came of it
    def look(self) -> bool:
        """Looks at everything again; whether this side has finished."""
        if self.name == "A" and self.unpackerr.proc.poll() is not None:
            raise SystemExit(f"Unpackerr ended with {self.unpackerr.proc.returncode}, see {OUT}/logs")
        seen = {"library": {}, "left": {}, "queue": {}}
        for app in APPS:
            ask(self.api(app, "command"), b'{"name": "RefreshMonitoredDownloads"}', {"Content-Type": "application/json"})
            for item in json.loads(ask(self.api(app, data.QUEUE.lstrip("/"))))["records"]:
                told = [m for s in item.get("statusMessages") or [] for m in s["messages"]] + ([item["errorMessage"]] if item.get("errorMessage") else [])
                said = f"{item['status']}, {item.get('trackedDownloadState')}" + (f": {'; '.join(dict.fromkeys(told))}" if told else "")
                seen["queue"][slug_of(item["title"])] = said.replace(str(self.root), "")
        for kind, folders in (("library", [self.library(app) for app in APPS]), ("left", [self.downloads])):
            for folder in folders:
                # Files move while they are looked at, which `os.walk` does not mind.
                for path in (Path(at, name) for at, _, names in os.walk(folder) for name in names):
                    with contextlib.suppress(FileNotFoundError):
                        value = [path.stat().st_size, hashlib.sha256(path.read_bytes()).hexdigest(), f"{path.stat().st_mode & 0o7777:o}"]
                        name = str(path.relative_to(folder))
                        seen[kind].setdefault(slug_of(name), {})[name] = value
        now = time.monotonic()
        if seen != self.seen:
            self.seen, self.changed = seen, now
        working = self.name == "B" and any(WORKING.search(q) for q in seen["queue"].values())
        return now - self.changed >= QUIET[self.name] and not working


def slug_of(name: str) -> str:
    found = re.search(r"case\d{3}x", name)
    return found[0] if found else "none"


# ---------------------------------------------------------------- the report

def cell(text: str) -> str:
    return re.sub(r"\s+", " ", text).replace("|", "\\|")


def few(names: list[str]) -> str:
    """The files left, by their names alone."""
    names = [f"`{n.rsplit('/', 1)[-1]}`" for n in names]
    return "nothing" if not names else ", ".join(names[:2]) + (f" and {len(names) - 2} more" if len(names) > 2 else "")


def compare(made: dict[str, Download], a: dict, b: dict) -> tuple[str, list[str]]:
    """The report, and what makes it a failure."""
    problems, rows, rest = [], [], []
    alone, neither = 0, 0
    for slug, d in made.items():
        name = f"{d.case.label} | {d.app.title()} | {d.case.client}"
        sides = [{n: tuple(v[:2]) for n, v in side["library"].get(slug, {}).items()} for side in (a, b)]
        missing = [n for n, v in sides[0].items() if sides[1].get(n) != v]
        more = [n for n, v in sides[1].items() if sides[0].get(n) != v]
        cells = []
        for side in sides:
            good = sum(v[1] in d.hashes for v in side.values())
            cells.append("nothing" if not side else f"{good} of {len(d.hashes)}" + (f", {len(side) - good} other" if len(side) > good else ""))
        if missing:
            verdict = f"**no, B misses {few(missing)}**"
            problems.append(f"{d.app}, {d.case.label} ({d.case.client}): B misses {', '.join(missing)}")
        elif more:
            verdict = "B alone brings it" if not sides[0] else f"B also brings {few(more)}"
            alone += 1
        else:
            verdict = "yes"
        if d.case.whole and not sides[0] and not sides[1]:
            verdict = "**neither brings it**"
            problems.append(f"{d.app}, {d.case.label} ({d.case.client}): neither side brings it, so it proves nothing")
            neither += 1
        rows.append(f"| {name} | {' | '.join(cells)} | {verdict} |")
        for what, values in (
            ("left in the downloads", [few(sorted(side["left"].get(slug, {}))) for side in (a, b)]),
            ("queue", [side["queue"].get(slug, "not there") for side in (a, b)]),
            ("mode in the library", [", ".join(sorted({v[2] for v in side["library"].get(slug, {}).values()})) for side in (a, b)] if all(sides) else ["", ""]),
        ):
            if values[0] != values[1]:
                rest.append(f"| {name} | {what} | {cell(values[0])} | {cell(values[1])} |")
    for side, seen in (("A", a), ("B", b)):
        if of_none := sorted(seen["left"].get("none", {})) + sorted(seen["library"].get("none", {})):
            rest.append(f"| of no case | | | files on side {side} | {few(of_none)} | |")
    for app in APPS:
        # A side that does nothing would miss nothing.
        if not any(a["library"].get(d.slug) for d in made.values() if d.app == app):
            problems.append(f"{app}: Unpackerr's side brought nothing at all, there is nothing to compare with")
    lines = ["## The same downloads through Unpackerr and through Unarr", "",
             "A: Unarr with the extraction off, and Unpackerr. B: Unarr that extracts, alone. *n of m*: the files of the download that are in the library, unchanged. "
             "The torrents seed to the end; Mularr gives a lone file and no path.", "",
             f"{len(made)} downloads: B misses files that A brings in {sum('B misses' in r for r in rows)}, B alone brings files in {alone}, neither brings what is there in {neither}.", "",
             *(f"- {p}" for p in problems), *([""] if problems else []),
             "| Case | Application | Client | A | B | Same |", "|---|---|---|---|---|---|", *rows, "",
             "### What else differs", "", "Not a failure: what is left in the downloads (names alone), what the queue says, the files' modes.", "",
             "| Case | Application | Client | What | A | B |", "|---|---|---|---|---|---|", *rest, ""]
    return "\n".join(lines), problems


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument("--unarrd", type=Path, required=True)
    ap.add_argument("--unpackerr", type=Path, required=True)
    ap.add_argument("--rar", required=True, help="rar 6.x")
    args = ap.parse_args()
    TOOLS["rar"] = args.rar
    for tool in (args.unarrd, args.unpackerr, args.rar, "7z", "bzip2", "ffprobe"):
        if not shutil.which(tool):
            log(f"{tool} is not there")
            return 2
    os.umask(0o002)  # Unpackerr's modes go through it
    shutil.rmtree(OUT, ignore_errors=True)
    made: dict[str, Download] = {}
    now = datetime.datetime.now(datetime.timezone.utc)
    with contextlib.ExitStack() as stack:
        sides = [Side(name, stack) for name in PORTS]
        for side in sides:
            checks.wait_up(f"http://127.0.0.1:{side.mock}/sabnzbd/api?mode=version", 60)
            first = 0
            for app in APPS:
                side.plant(app, first, made, now)
                first += sum(app in c.apps for c in CASES)
        for side in sides:
            side.go(args.unarrd.resolve(), args.unpackerr.resolve())
        start = time.monotonic()
        while True:
            time.sleep(15)
            done, spent = [side.look() for side in sides], time.monotonic() - start
            log(f"{spent:.0f} s:", ", ".join(f"{s.name} {sum(map(len, s.seen['library'].values()))} files, {len(s.seen['queue'])} in the queue{', done' if d else ''}" for s, d in zip(sides, done)))
            if all(done) and spent > AT_LEAST:
                break
            if spent > AT_MOST:
                log("still moving, no comparison")
                return 2
    a, b = (side.seen for side in sides)
    (OUT / "seen.json").write_text(json.dumps({"A": a, "B": b}, indent=1))
    report, problems = compare(made, a, b)
    (OUT / "report.md").write_text(report)
    print(report)
    return 1 if problems else 0


if __name__ == "__main__":
    sys.exit(main())
