#!/usr/bin/env python3
"""Make an anonymised copy of a Sonarr, Radarr, Prowlarr or Lidarr installation's config.xml and database.

Input is either a backup zip (System > Backup > Backup Now; it holds a
consistent snapshot of both files) or a directory with `config.xml` and
`sonarr.db` (plus `sonarr.db-wal` / `sonarr.db-shm` if Sonarr was writing);
`radarr.db` with `--app radarr`. Output is a directory with the two files,
ready to drop into `tests/fixtures/sonarr/` or `tests/fixtures/radarr/`.

    scripts/arr-anonymize.py --from sonarr_backup_v4.0.20.3014_2026.11.07_10.00.00.zip --out .cache/anonymized
    scripts/arr-anonymize.py --app radarr --from radarr_backup_v6.4.4.10685_2026.11.11_12.07.09.zip --out .cache/anonymized

What is removed or replaced, keeping every shape the API exposes:

- config.xml: new API key (random, or `--api-key`), SSL certificate path and
  password blanked, allowed hosts and trusted networks reset,
  Postgres credentials removed (if present), instance name kept unless
  `--instance-name` is given.
- Users: replaced by one forms-auth user `unarr` / `fixture`, so the copy can
  be logged into without the real password hash.
- Config: the Rijndael and HMAC passphrases and salts and the Plex client
  identifier regenerated; paths rewritten like everything else.
- Indexers, DownloadClients, Notifications, ImportLists, Metadata: `Name`
  replaced by the implementation, `Settings` JSON walked and every credential,
  URL, host, e-mail, token, chat/device/user identifier replaced by a
  placeholder of the same type.
- History, DownloadHistory, Blocklist, PendingReleases: download URLs, info
  URLs, indexer and download client names, failure messages redacted; release
  GUIDs, torrent hashes and download client ids replaced by stable pseudonyms
  (rows that referred to the same release still do); paths rewritten.
- Root folders and every path under them rewritten to `/tv`, `/tv2`, ...
  (`/movies`, `/movies2`, ... for Radarr, collections' root folders included);
  paths outside a root folder (download folders) reduced to their last
  component under `/downloads`. Remote path mappings normalised.
- Commands and the provider status tables emptied (stack traces, last RSS
  releases). The database is then checkpointed, vacuumed and integrity-checked.
- Movies, movie files, credits, collections, translations and list items
  are public data and stay as they are.
- Release names (`SceneName`, `ReleaseGroup`, `SourceTitle`) are kept by
  default: they are public and the parser needs them. `--scrub-releases` blanks
  them.

Prowlarr (`--app prowlarr`) is anonymised by an allowlist instead
(docs/phase-5-prowlarr.md, decision 3): a definition may give a setting any
name, so every string of a provider's settings is replaced unless its key is
known to be harmless (`ProwlarrAnonymizer`), and the refusal below still
applies.

Lidarr (`--app lidarr`) is anonymised by an allowlist too (decision 11 of
docs/phase-6-lidarr.md): provider settings, the Config table and History's
Data keep only what `LidarrAnonymizer` names; the artists, albums and tracks
are public MusicBrainz data and kept, their paths under `/music`.
`--keep-artists N` then trims the copy to N artists and what hangs from
them, for the fixture of the tree (the whole backup is far above GitHub's
limit and lives only under `.cache`).

Before writing, the script re-reads the whole output database and fails if any
original secret, path prefix, user name or API key is still present.
"""

from __future__ import annotations

import argparse
import base64
import hashlib
import hmac
import json
import os
import re
import secrets
import shutil
import sqlite3
import sys
import tempfile
import urllib.parse
import uuid
import zipfile
from pathlib import Path, PurePosixPath, PureWindowsPath


def _stand_in_key() -> bytes:
    """The key every stand-in is derived with (HMAC-SHA256). Without one, a
    stand-in hashed from the real value alone could be recomputed by anyone
    who holds the real value (an indexer, of its users' API keys) and tie
    the fixture to the account. A fresh random key per run, never written
    anywhere; UNARR_ANONYMIZE_SECRET, kept out of the repository, makes a
    run repeatable."""
    given = os.environ.get("UNARR_ANONYMIZE_SECRET")
    return given.encode() if given else secrets.token_bytes(32)


STAND_IN_KEY = _stand_in_key()


def stand_in_digest(value: str) -> str:
    return hmac.new(STAND_IN_KEY, value.encode(), hashlib.sha256).hexdigest()

PROVIDER_TABLES = ["Indexers", "DownloadClients", "Notifications", "ImportLists", "Metadata"]
STATUS_TABLES = ["IndexerStatus", "DownloadClientStatus", "ImportListStatus", "NotificationStatus"]

# Settings keys whose string values are replaced. Matched case-insensitively
# against the key name; drawn from the FieldDefinition privacy levels in the
# Sonarr source plus the fields that hold addresses and identifiers.
SECRET_KEY = re.compile(
    r"(token|key|secret|pass|user|login|auth|chat|device|channel|room|recipient|"
    r"account|email|mail|^to$|^from$|^cc$|^bcc$|address|host|url|server|webhook|"
    r"phone|number|^id$|.id$|ids$|path$|folder$|dir$|^topic$|^sender|author|avatar)",
    re.IGNORECASE,
)
# Keys that are plain configuration and must survive even if they match above.
SAFE_KEY = re.compile(
    r"^(port|useSsl|apiPath|categories|animeCategories|animeStandardFormatSearch|"
    r"multiLanguages|failDownloads|tvCategory|tvDirectory|recentTvPriority|olderTvPriority|"
    r"movieCategory|movieDirectory|recentMoviePriority|olderMoviePriority|"
    r"movieMetadata|movieMetadataURL|movieMetadataLanguage|movieImages|useMovieNfo|"
    r"addCollectionName|removeAccents|removeYear|requiredFlags|"
    r"addPaused|initialState|sequentialOrder|firstAndLast|contentLayout|method|"
    r"priority|retention|minimumSeeders|seedCriteria|seedRatio|seedTime|seasonPackSeedTime|"
    r"rejectBlocklistedTorrentHashesWhileGrabbing|removeCompletedDownloads|"
    r"removeFailedDownloads|headers|grabFields|importFields|includeHealthWarnings|"
    r"seriesMetadata|seriesMetadataUrl|seriesMetadataEpisodeGuide|seriesImages|"
    r"seasonImages|episodeMetadata|episodeImages|episodeMetadataUrl|"
    r"episodeMetadataThumbnail|seriesMetadataEpisodeGuide|limit|requireTorrentFiles|"
    r"updateLibrary|notifyOnPlay|mapFrom|mapTo|sound|expire|"
    r"magnetFileExtension|isTorrent|readyForUpload|exclusive|urlBase|language)$",
    re.IGNORECASE,
)
URL_RE = re.compile(r"^[a-z][a-z0-9+.-]*://", re.IGNORECASE)
# What this script writes; an original that already looks like it is not tracked.
PLACEHOLDER_RE = re.compile(r"\.invalid(/|$)|^redacted$|^/(tv|movies|music)\d*(/|$)|^/downloads\d*(/|$)|^/remote\d+/")
EMAIL_RE = re.compile(r"^[^@\s]+@[^@\s]+\.[^@\s]+$")
# The C# source adds these in PascalCase; the stored JSON is camelCase. Compared lowercased.
HISTORY_URL_KEYS = {"downloadurl", "guid", "nzbinfourl", "infourl", "magneturl"}
HISTORY_PATH_KEYS = {"droppedpath", "importedpath", "sourcepath", "destinationpath", "path", "sourcerelativepath", "relativepath"}
HISTORY_TEXT_KEYS = {"indexer": "Indexer", "downloadclientname": "Download client", "message": "redacted"}
HISTORY_RELEASE_KEYS = {"releasegroup", "sourcetitle", "title"}
# Opaque release identifiers: indexer GUIDs that are not URLs, torrent info
# hashes, download client ids. Replaced by a pseudonym of the same length, so
# rows that referred to the same release still do.
TOKEN_KEYS = {"guid", "torrentinfohash", "infohash", "downloadid", "releasehash", "hash"}
HEX_TOKEN_RE = re.compile(r"^[0-9a-fA-F]{24,}$")

# What differs between the applications: the database file, the library
# root the paths are rewritten to, the table holding the library's folders
# and the one holding its files.
APPS = {
    "sonarr": {"name": "Sonarr", "db": "sonarr.db", "root": "/tv", "library": "Series", "files": "EpisodeFiles", "file": "episode file"},
    "radarr": {"name": "Radarr", "db": "radarr.db", "root": "/movies", "library": "Movies", "files": "MovieFiles", "file": "movie file"},
    "prowlarr": {"name": "Prowlarr", "db": "prowlarr.db", "root": "/", "library": "", "files": "", "file": ""},
    "lidarr": {"name": "Lidarr", "db": "lidarr.db", "root": "/music", "library": "Artists", "files": "TrackFiles", "file": "track file"},
}


class Anonymizer:
    def __init__(self, con: sqlite3.Connection, scrub_releases: bool, app: dict = APPS["sonarr"]):
        self.con = con
        self.app = app
        self.scrub_releases = scrub_releases
        self.secrets: dict[str, str] = {}  # original value -> kind; none may survive
        self.report: dict[str, int] = {}
        self.tables = {r[0] for r in con.execute("SELECT name FROM sqlite_master WHERE type='table'")}
        self.root_map: dict[str, str] = {}
        # Implementation and contract names stay in the output; a provider the
        # user named exactly like its implementation ("qBittorrent") is not a
        # value to chase.
        self.implementations: set[str] = set()
        for table in PROVIDER_TABLES:
            if self.has(table, "Implementation", "ConfigContract"):
                for impl, contract in con.execute(f"SELECT Implementation, ConfigContract FROM {table}"):
                    for name in (impl, contract):
                        if name:
                            self.implementations.add(name.lower())
                            self.implementations.add(name.lower().removesuffix("settings"))

    # -- helpers -----------------------------------------------------------
    def has(self, table: str, *columns: str) -> bool:
        if table not in self.tables:
            return False
        cols = {r[1] for r in self.con.execute(f"PRAGMA table_info({table})")}
        return all(c in cols for c in columns)

    def count(self, key: str, n: int = 1):
        self.report[key] = self.report.get(key, 0) + n

    def forget(self, value, kind="credential"):
        """Remember an original value so the final scan can prove it is gone."""
        # Short values (user names, labels) are replaced all the same but not
        # scanned for: a common word would show up legitimately elsewhere.
        if isinstance(value, str) and len(value) >= 8 and not value.isdigit():
            if PLACEHOLDER_RE.search(value):
                return  # already looks like what this script writes
            if kind == "provider name" and value.lower() in self.implementations:
                return
            if URL_RE.match(value):
                # Thousands of download URLs share a few hosts: remember the host.
                m = re.match(r"^([a-z][a-z0-9+.-]*://[^/?#]+)", value, re.IGNORECASE)
                value = m.group(1) if m else value
                kind = "url"
            self.secrets.setdefault(value, kind)

    def forget_path(self, path: str):
        """Remember the first components of a path (where user and share names live)."""
        sep = "\\" if self.is_windows(path) and "\\" in path else "/"
        parts = [c for c in re.split(r"[\\/]", path) if c]
        if not parts:
            return
        prefix = sep.join(parts[:3])
        if not self.is_windows(path):
            prefix = "/" + prefix
        self.forget(prefix, "path")

    @staticmethod
    def is_windows(path: str) -> bool:
        return bool(re.match(r"^[A-Za-z]:[\\/]", path)) or path.startswith("\\\\")

    def rewrite_path(self, path):
        """Map a path under a root folder to /tvN/... (/moviesN/...); anything else to /downloads/<last>."""
        if not isinstance(path, str) or not path:
            return path
        norm = path.replace("\\", "/") if self.is_windows(path) else path
        for old, new in self.root_map.items():
            old_norm = old.replace("\\", "/") if self.is_windows(old) else old
            if norm.rstrip("/").lower() == old_norm.rstrip("/").lower():
                return new + ("/" if norm.endswith("/") else "")
            prefix = old_norm.rstrip("/") + "/"
            if norm.lower().startswith(prefix.lower()):
                return new + "/" + norm[len(prefix):]
        last = (PureWindowsPath(path) if self.is_windows(path) else PurePosixPath(path)).name
        new = "/downloads/" + last if last else "/downloads"
        if new != path:
            self.forget_path(path)
        return new

    # -- steps -------------------------------------------------------------
    def root_folders(self):
        if not self.has("RootFolders", "Path"):
            return
        rows = self.con.execute("SELECT Id, Path FROM RootFolders ORDER BY Id").fetchall()
        for n, (id_, path) in enumerate(rows, start=1):
            new = self.app["root"] if n == 1 else f"{self.app['root']}{n}"
            self.root_map[path] = new
            self.forget(path.rstrip("/\\"), "root folder")
            self.con.execute("UPDATE RootFolders SET Path=? WHERE Id=?", (new, id_))
            self.count("root folders renamed")

    def library_paths(self):
        library = self.app["library"]
        if not self.has(library, "Path"):
            return
        for id_, path in self.con.execute(f"SELECT Id, Path FROM {library}").fetchall():
            self.con.execute(f"UPDATE {library} SET Path=? WHERE Id=?", (self.rewrite_path(path), id_))
            self.count(f"{library.lower()} paths rewritten")
        # Radarr's collections remember the root folder their movies go to.
        for table in ("ImportLists", "Collections"):
            if self.has(table, "RootFolderPath"):
                for id_, path in self.con.execute(f"SELECT Id, RootFolderPath FROM {table}").fetchall():
                    self.con.execute(f"UPDATE {table} SET RootFolderPath=? WHERE Id=?", (self.rewrite_path(path), id_))

    def users(self):
        if not self.has("Users", "Identifier", "Username", "Password", "Salt", "Iterations"):
            return
        for username, password in self.con.execute("SELECT Username, Password FROM Users"):
            self.forget(username, "user name")
            self.forget(password, "password hash")
        self.con.execute("DELETE FROM Users")
        salt = os.urandom(16)
        hashed = hashlib.pbkdf2_hmac("sha512", b"fixture", salt, 10000, 32)
        self.con.execute(
            "INSERT INTO Users (Identifier, Username, Password, Salt, Iterations) VALUES (?, ?, ?, ?, ?)",
            (str(uuid.uuid4()), "unarr", base64.b64encode(hashed).decode(), base64.b64encode(salt).decode(), 10000),
        )
        self.count("users replaced")

    def config_table(self):
        if not self.has("Config", "Key", "Value"):
            return
        for id_, key, value in self.con.execute("SELECT Id, Key, Value FROM Config").fetchall():
            new = value
            if key in ("rijndaelpassphrase", "rijndaelsalt", "hmacpassphrase", "hmacsalt", "plexclientidentifier"):
                self.forget(value, "config secret")
                new = str(uuid.uuid4())
            elif isinstance(value, str) and (value.startswith("/") or self.is_windows(value)):
                new = self.rewrite_path(value)
            if new != value:
                self.con.execute("UPDATE Config SET Value=? WHERE Id=?", (new, id_))
                self.count("config values replaced")

    def scrub_json(self, node, implementation: str, path_keys=frozenset()):
        """Walk a settings/release JSON tree replacing sensitive leaves in place."""
        if isinstance(node, dict):
            for key, value in list(node.items()):
                if isinstance(value, (dict, list)):
                    self.scrub_json(value, implementation, path_keys)
                    continue
                if not isinstance(value, str) or value == "":
                    continue
                if key.lower() in path_keys or value.startswith("/") or self.is_windows(value):
                    node[key] = self.rewrite_path(value)
                elif URL_RE.match(value):
                    self.forget(value)
                    node[key] = f"http://{implementation.lower()}.invalid/"
                elif EMAIL_RE.match(value):
                    self.forget(value, "e-mail")
                    node[key] = "user@example.invalid"
                elif re.search(r"indexer$|downloadclient", key, re.IGNORECASE):
                    self.forget(value, "provider name")
                    node[key] = "redacted"
                elif SECRET_KEY.search(key) and not SAFE_KEY.match(key):
                    self.forget(value)
                    node[key] = f"{implementation.lower()}.invalid" if re.search("host|server", key, re.I) else "redacted"
        elif isinstance(node, list):
            for i, item in enumerate(node):
                if isinstance(item, (dict, list)):
                    self.scrub_json(item, implementation, path_keys)
                elif isinstance(item, str) and (EMAIL_RE.match(item) or URL_RE.match(item)):
                    self.forget(item, "e-mail" if EMAIL_RE.match(item) else "url")
                    node[i] = "user@example.invalid" if EMAIL_RE.match(item) else f"http://{implementation.lower()}.invalid/"

    def providers(self):
        for table in PROVIDER_TABLES:
            if not self.has(table, "Name", "Implementation", "Settings"):
                continue
            rows = self.con.execute(f"SELECT Id, Name, Implementation, Settings FROM {table}").fetchall()
            for id_, name, implementation, settings in rows:
                impl = implementation or table[:-1]
                try:
                    tree = json.loads(settings) if settings else {}
                except json.JSONDecodeError:
                    tree = {}
                self.scrub_json(tree, impl)
                self.con.execute(
                    f"UPDATE {table} SET Name=?, Settings=? WHERE Id=?",
                    (f"{impl} {id_}", json.dumps(tree, indent=2), id_),
                )
                self.count(f"{table} scrubbed")
        for table in STATUS_TABLES + ["Commands"]:
            if table in self.tables:
                n = self.con.execute(f"DELETE FROM {table}").rowcount
                if n:
                    self.count(f"{table} rows deleted", n)

    @staticmethod
    def pseudonym(value: str) -> str:
        """A stable stand-in of the same length for an opaque identifier."""
        digest = stand_in_digest(value)
        return (digest * 4)[: max(12, len(value))]

    def token(self, value, kind="release id"):
        """Pseudonymise a release/download identifier column value."""
        if not isinstance(value, str) or len(value) < 8:
            return value
        self.forget(value, kind)
        return self.pseudonym(value)

    def scrub_history_data(self, raw, implementation="indexer"):
        """Scrub a history `Data`, a `ReleaseInfo` or a pending release JSON object.

        Keys are matched case-insensitively (the stored JSON is camelCase, the
        C# source PascalCase). A second pass removes any value replaced in the
        first one from the remaining strings, so an identifier that also appears
        inside another field (a GUID in an info URL, a hash in a message) goes
        with it.
        """
        try:
            data = json.loads(raw) if raw else None
        except json.JSONDecodeError:
            return raw
        if not isinstance(data, dict):
            return raw
        replaced: dict[str, str] = {}
        for key, value in list(data.items()):
            if not isinstance(value, str) or value == "":
                continue
            k = key.lower()
            if value.lower().startswith("magnet:"):
                self.forget(value, "url")
                data[key] = "magnet:?xt=urn:btih:" + self.pseudonym(value)[:40]
            elif URL_RE.match(value):
                self.forget(value, "url")
                data[key] = f"http://{implementation}.invalid/{self.pseudonym(value)[:12]}"
            elif k in HISTORY_URL_KEYS or k in TOKEN_KEYS or HEX_TOKEN_RE.match(value):
                if len(value) >= 8:
                    self.forget(value, "release id")
                    data[key] = self.pseudonym(value)
            elif k in HISTORY_PATH_KEYS or value.startswith("/") or self.is_windows(value):
                data[key] = self.rewrite_path(value)
            elif k in HISTORY_TEXT_KEYS:
                self.forget(value, "provider name" if k != "message" else "message")
                data[key] = HISTORY_TEXT_KEYS[k]
            elif self.scrub_releases and k in HISTORY_RELEASE_KEYS:
                data[key] = ""
            if data[key] != value and len(value) >= 8:
                replaced[value] = data[key] if k in TOKEN_KEYS or HEX_TOKEN_RE.match(value) else "redacted"
        for key, value in list(data.items()):
            if isinstance(value, str):
                for old, new in replaced.items():
                    if old in value:
                        value = value.replace(old, new)
                data[key] = value
        return json.dumps(data, indent=2)

    def source_titles(self, table: str):
        """SourceTitle is a release name, or a full path for file deletion events."""
        if not self.has(table, "SourceTitle"):
            return
        if self.scrub_releases:
            self.con.execute(f"UPDATE {table} SET SourceTitle=''")
            return
        for id_, title in self.con.execute(f"SELECT Id, SourceTitle FROM {table}").fetchall():
            if isinstance(title, str) and (title.startswith("/") or self.is_windows(title)):
                self.con.execute(f"UPDATE {table} SET SourceTitle=? WHERE Id=?", (self.rewrite_path(title), id_))
                self.count(f"{table} path titles rewritten")

    def history(self):
        if self.has("History", "Data"):
            has_download_id = self.has("History", "DownloadId")
            cols = "Id, Data, DownloadId" if has_download_id else "Id, Data, NULL"
            for id_, data, download_id in self.con.execute(f"SELECT {cols} FROM History").fetchall():
                self.con.execute("UPDATE History SET Data=? WHERE Id=?", (self.scrub_history_data(data), id_))
                if has_download_id:
                    self.con.execute("UPDATE History SET DownloadId=? WHERE Id=?", (self.token(download_id), id_))
                self.count("history rows scrubbed")
            self.source_titles("History")
        if self.has("DownloadHistory", "Data", "Release", "DownloadId"):
            for id_, data, release, download_id in self.con.execute(
                "SELECT Id, Data, Release, DownloadId FROM DownloadHistory"
            ).fetchall():
                self.con.execute(
                    "UPDATE DownloadHistory SET Data=?, Release=?, DownloadId=? WHERE Id=?",
                    (self.scrub_history_data(data), self.scrub_history_data(release), self.token(download_id), id_),
                )
                self.count("download history rows scrubbed")
            self.source_titles("DownloadHistory")
        if self.has("Blocklist", "Indexer", "Message"):
            has_hash = self.has("Blocklist", "TorrentInfoHash")
            for id_, indexer, message, info_hash in self.con.execute(
                "SELECT Id, Indexer, Message, " + ("TorrentInfoHash" if has_hash else "NULL") + " FROM Blocklist"
            ).fetchall():
                self.forget(indexer, "provider name")
                self.forget(message, "message")
                self.con.execute("UPDATE Blocklist SET Indexer='Indexer', Message='redacted' WHERE Id=?", (id_,))
                if has_hash:
                    self.con.execute("UPDATE Blocklist SET TorrentInfoHash=? WHERE Id=?", (self.token(info_hash), id_))
                self.count("blocklist rows scrubbed")
            self.source_titles("Blocklist")
        if self.has("PendingReleases", "Release"):
            for id_, release in self.con.execute("SELECT Id, Release FROM PendingReleases").fetchall():
                self.con.execute(
                    "UPDATE PendingReleases SET Release=? WHERE Id=?", (self.scrub_history_data(release), id_)
                )
                self.count("pending releases scrubbed")

    def files(self):
        if self.has("AutoTagging", "Specifications"):
            for id_, specs in self.con.execute("SELECT Id, Specifications FROM AutoTagging").fetchall():
                try:
                    tree = json.loads(specs) if specs else None
                except json.JSONDecodeError:
                    continue
                if tree is None:
                    continue
                self.scrub_json(tree, "autotagging")
                self.con.execute("UPDATE AutoTagging SET Specifications=? WHERE Id=?", (json.dumps(tree, indent=2), id_))
                self.count("auto tagging rules scrubbed")
        if self.has("RemotePathMappings", "Host", "RemotePath", "LocalPath"):
            for id_, host, remote, local in self.con.execute("SELECT Id, Host, RemotePath, LocalPath FROM RemotePathMappings").fetchall():
                self.forget(host, "host")
                self.con.execute(
                    "UPDATE RemotePathMappings SET Host=?, RemotePath=?, LocalPath=? WHERE Id=?",
                    ("downloadclient.invalid", f"/remote{id_}/", f"/downloads{id_}/", id_),
                )
                self.count("remote path mappings rewritten")
        files, kind = self.app["files"], self.app["file"]
        if self.has(files, "MediaInfo"):
            # The raw ffprobe output keeps the full file name; the parsed fields do not.
            for id_, raw in self.con.execute(f"SELECT Id, MediaInfo FROM {files}").fetchall():
                try:
                    info = json.loads(raw) if raw else None
                except json.JSONDecodeError:
                    continue
                if isinstance(info, dict) and "rawStreamData" in info:
                    del info["rawStreamData"]
                    self.con.execute(f"UPDATE {files} SET MediaInfo=? WHERE Id=?", (json.dumps(info, indent=2), id_))
                    self.count(f"{kind} raw ffprobe data dropped")
        if self.has(files, "OriginalFilePath"):
            # Usually "<release folder>/<file>"; absolute when imported from a loose file.
            for id_, original in self.con.execute(f"SELECT Id, OriginalFilePath FROM {files}").fetchall():
                if isinstance(original, str) and (original.startswith("/") or self.is_windows(original)):
                    self.forget_path(original)
                    name = (PureWindowsPath(original) if self.is_windows(original) else PurePosixPath(original)).name
                    self.con.execute(f"UPDATE {files} SET OriginalFilePath=? WHERE Id=?", (name, id_))
                    self.count(f"{kind} original paths reduced")
        if self.scrub_releases and self.has(files, "SceneName", "ReleaseGroup", "OriginalFilePath"):
            self.con.execute(f"UPDATE {files} SET SceneName=NULL, ReleaseGroup=NULL, OriginalFilePath=NULL")
            self.count(f"{kind} release names blanked")

    def run(self):
        self.root_folders()
        self.library_paths()
        self.users()
        self.config_table()
        self.providers()
        self.history()
        self.files()
        self.con.commit()

    def verify(self, extra: dict[str, str]) -> list[tuple[str, str, list[str]]]:
        """Return the remembered original values that survive, with where they are.

        Each entry is (value, kind, ["Table.Column id=..", ...]).
        """
        needles = dict(self.secrets)
        needles.update({v: k for v, k in extra.items() if v})
        lowered = "\n".join(self.con.iterdump()).lower()
        leaked = []
        for value, kind in sorted(needles.items()):
            if value.lower() not in lowered:
                continue
            where = []
            for table in sorted(self.tables - {"sqlite_sequence"}):
                cols = [r[1] for r in self.con.execute(f'PRAGMA table_info("{table}")')]
                key = '"Id"' if "Id" in cols else "rowid"
                for col in cols:
                    rows = self.con.execute(
                        f'SELECT {key} FROM "{table}" WHERE instr(lower(CAST("{col}" AS TEXT)), ?) > 0 LIMIT 5',
                        (value.lower(),),
                    ).fetchall()
                    if rows:
                        where.append(f"{table}.{col} {key}={','.join(str(r[0]) for r in rows)}")
            leaked.append((value, kind, where or ["(schema or index text)"]))
        return leaked


DEFAULT_DEFINITIONS = Path(__file__).resolve().parent.parent / "crates/unarr-core/definitions/prowlarr"

# The base URLs of Prowlarr 3.1.0's indexers that are not Cardigann
# definitions (its native classes and the Newznab and Torznab presets), as
# its `indexer/schema` lists them: public addresses, kept as they are.
NATIVE_PUBLIC_URLS = """
alpharatio.cc anidex.info tr.anidub.com animebytes.tv animez.to avistaz.to bakabt.me beyond-hd.me
www.bit-hdtv.com api.broadcasthe.net brokenstones.is cinemaz.to desigaane.rocks dicmusic.com exoticaz.to
filelist.io thefl.org gazellegames.net greatposterwall.com hdts.ru hd-torrents.org hd-torrents.net
hd-torrents.me hdbits.org indexer.codeshy.com immortalseed.me iptorrents.com iptorrents.me
nemo.iptorrents.com ipt.getcrazy.me knaben.org api.knaben.org libble.me kp.m-team.cc tp.m-team.cc pt.m-team.cc
www.myanonamouse.net nebulance.io abnzb.com api.althub.co.za feed.animetosho.org api.dognzb.cr
drunkenslug.com www.gingadaddy.com www.miatrix.com newz69.keagaming.com ninjacentral.co.za api.nzb.life
nzb.cat nzbfinder.ws api.nzbgeek.info www.nzbnoob.com www.nzbndx.com api.nzbplanet.net nzbstars.com
www.tabula-rasa.pw norbits.net nzbindex.com orpheus.network passthepopcorn.me pixelhd.me pretome.info
privatehd.to redacted.sh retroflix.club revott.me rutracker.org rutracker.net rutracker.nl scenehd.org
secret-cinema.pw www.shazbat.tube speedapp.io speed.cd speed.click speeders.me subsplease.org
toloka.to www.torrentbytes.net showrss.info tday.love torrentday.cool secure.torrentday.com
classic.torrentday.com torrents-csv.com torrent-syndikat.org anthelion.me tntracker.org
tracker.uniotaku.com www.xspeeds.eu
""".split()
# Public indexers reviewed one by one (decision 3: what the goldens want to
# keep is allowed by name): sites with an address of their own and no
# account in it, which neither a definition nor a preset names.
REVIEWED_PUBLIC_HOSTS = ["www.usenet-crawler.com", "therarbg.com", "treasure-maps.com"]
# The string settings of the native indexer classes at the pin, reviewed
# one by one for milestone 5d (decision 3): each is an account's secret
# (a user name, a password, an API key or passkey, a PID, a cookie, a 2FA
# code or PIN, a session id) or a browser's user agent sent with a cookie.
# None is allowed: the allowlist replaces them all, and the refusal stays.
# scripts/tests/test_arr_anonymize.py checks this list against the
# classes' recorded schema, so a field a new pin adds has to be reviewed.
NATIVE_STRING_SETTINGS_REVIEWED = {
    "username", "password", "passkey", "pid", "apiKey", "apikey", "rssKey", "cookie", "email",
    "twoFactorAuthCode", "mamId", "aPIUser", "aPIKey", "pin", "user", "userAgent",
}
# Settings keys whose strings are kept (matched on the key's last part).
PROWLARR_SAFE_STRINGS = {"apiPath", "definitionFile", "vipExpiration", "category", "name"}
# Cardigann settings whose strings are kept, by definition: a select whose
# options are the definition's own (reviewed one by one).
PROWLARR_SAFE_EXTRA = {("thepiratebay", "apiurl")}
# The keys of a History row's Data kept as they are: public release names,
# search terms and the ids of the media searched for, and how the query ran.
PROWLARR_HISTORY_KEYS = {
    "source", "query", "queryType", "categories", "queryResults", "cached", "limit", "offset", "imdbId",
    "season", "episode", "tmdbId", "tvdbId", "tvMazeId", "rId", "traktId", "doubanId", "artist", "album",
    "label", "track", "year", "genre", "author", "title", "publisher", "elapsedTime", "grabMethod",
    "grabTitle",
}
# The names of a URL's query parameters that carry an account's secret.
QUERY_SECRET_KEY = re.compile(r"key|pass|token|auth|session|sid|uid|user|hash|cookie|secret|sig", re.IGNORECASE)
# Clients named in History.Data's `host` that are kept: no one's device.
PROWLARR_CLIENT_HOSTS = {"localhost", "127.0.0.1", "::1", "sonarr", "radarr", "lidarr", "readarr", "prowlarr",
                         "unarr", "whisparr", "mylar", "lazylibrarian"}


def public_hosts(definitions: Path) -> set[str]:
    """The host names a Prowlarr setting or history URL may keep: every
    host the definitions name (their links and the addresses their paths
    and settings give), the native indexers' and the reviewed ones."""
    files = sorted(definitions.glob("*.yml")) if definitions.is_dir() else []
    if not files:
        sys.exit(f"{definitions}: no definitions; run scripts/prowlarr-fixture.sh definitions first")
    hosts = set(NATIVE_PUBLIC_URLS) | set(REVIEWED_PUBLIC_HOSTS)
    # Any dotted name ending in letters: a public file can only make public
    # names public.
    host_re = re.compile(r"(?<![\w.-])([a-z0-9-]+(?:\.[a-z0-9-]+)*\.[a-z]{2,})(?![\w-])", re.IGNORECASE)
    for f in files:
        hosts.update(h.lower() for h in host_re.findall(f.read_text(encoding="utf-8", errors="replace")))
    return hosts


class ProwlarrAnonymizer(Anonymizer):
    """Prowlarr's database by allowlist (decision 3 of docs/phase-5-prowlarr.md).

    A provider's settings keep their numbers, booleans and lists of numbers,
    the strings of PROWLARR_SAFE_STRINGS, the capabilities an indexer read
    from its caps, and a base URL whose host is public; every other string
    is replaced. Status tables keep their dates and lose their cookies and
    releases. History keeps PROWLARR_HISTORY_KEYS; its URLs lose their
    query and any host that is not public, its clients their names.
    """

    PROVIDERS = ["Indexers", "Applications", "DownloadClients", "Notifications", "IndexerProxies"]

    def __init__(self, con: sqlite3.Connection, hosts: set[str]):
        super().__init__(con, False, APPS["prowlarr"])
        self.public = hosts
        self.user_names: list[str] = []
        self.clients: dict[str, str] = {}
        for table in self.PROVIDERS:
            if self.has(table, "Implementation", "ConfigContract"):
                for impl, contract in con.execute(f"SELECT Implementation, ConfigContract FROM {table}"):
                    for name in (impl, contract):
                        if name:
                            self.implementations.add(name.lower())

    def is_public(self, url: str) -> bool:
        try:
            host = (urllib.parse.urlsplit(url).hostname or "").lower()
        except ValueError:
            return False
        return bool(host) and host in self.public

    def fake_key(self, value: str) -> str:
        """A stand-in of the same length, in hex: an API key keeps its shape."""
        digest = stand_in_digest("unarr-fixture:" + value)
        return (digest * 4)[: len(value)]

    def replace_url(self, value: str, implementation: str) -> str:
        """A URL to a host that is not public: the same scheme and port, on
        the implementation's `.invalid` host, with no path or query."""
        self.forget(value)
        parts = urllib.parse.urlsplit(value)
        port = f":{parts.port}" if parts.port else ""
        if (parts.hostname or "").lower() not in PROWLARR_CLIENT_HOSTS:
            self.forget(parts.hostname or "", "host")
        trailing = "/" if value.endswith("/") else ""
        return f"{parts.scheme or 'http'}://{implementation.lower()}.invalid{port}{trailing}"

    def scrub_settings(self, node, implementation: str, definition: str | None, under: str = ""):
        if isinstance(node, dict):
            for key, value in list(node.items()):
                where = f"{under}.{key}" if under else key
                if key == "capabilities" and not under:
                    # The categories and search parameters the indexer's caps
                    # gave: public, and checked by the final scan all the same.
                    continue
                if isinstance(value, (dict, list)):
                    self.scrub_settings(value, implementation, definition, where)
                    continue
                node[key] = self.scrub_leaf(key, value, implementation, definition, where)
        elif isinstance(node, list):
            for i, item in enumerate(node):
                if isinstance(item, (dict, list)):
                    self.scrub_settings(item, implementation, definition, under)
                else:
                    node[i] = self.scrub_leaf("", item, implementation, definition, under)

    def scrub_leaf(self, key: str, value, implementation: str, definition: str | None, where: str):
        if not isinstance(value, str) or value == "":
            return value
        if URL_RE.match(value):
            if key == "baseUrl" and self.is_public(value):
                kept = self.public_url(value)
                if kept != value:
                    self.count("settings URLs cleaned")
                return kept
            self.count("settings URLs replaced")
            # An application's settings hold Prowlarr's own address too.
            return self.replace_url(value, "prowlarr" if key == "prowlarrUrl" else implementation)
        if key in PROWLARR_SAFE_STRINGS and not EMAIL_RE.match(value):
            return value
        if where.startswith("extraFieldData.") and (key.startswith("info") or (definition, key) in PROWLARR_SAFE_EXTRA):
            return value
        # The name of an application (a Discord user named "Prowlarr") is
        # replaced all the same, but is no secret to chase elsewhere.
        if value.lower() not in PROWLARR_CLIENT_HOSTS:
            self.forget(value)
        self.count("settings strings replaced")
        if re.search("apikey|token|key$", key, re.IGNORECASE):
            return self.fake_key(value)
        if re.search("host|server", key, re.IGNORECASE):
            return f"{implementation.lower()}.invalid"
        return "redacted"

    def providers(self):
        for table in self.PROVIDERS:
            if not self.has(table, "Implementation", "Settings"):
                continue
            for id_, implementation, settings in self.con.execute(
                f"SELECT Id, Implementation, Settings FROM {table}"
            ).fetchall():
                try:
                    tree = json.loads(settings) if settings else {}
                except json.JSONDecodeError:
                    sys.exit(f"{table} {id_}: settings are not JSON; refusing to guess what they hold")
                definition = tree.get("definitionFile") if isinstance(tree, dict) else None
                self.scrub_settings(tree, implementation or table[:-1], definition)
                self.con.execute(f"UPDATE {table} SET Settings=? WHERE Id=?", (json.dumps(tree, indent=2), id_))
                self.count(f"{table} scrubbed")
        if self.has("IndexerStatus", "Cookies", "LastRssSyncReleaseInfo"):
            for id_, cookies, release in self.con.execute(
                "SELECT Id, Cookies, LastRssSyncReleaseInfo FROM IndexerStatus"
            ).fetchall():
                for value in (cookies, release):
                    if value:
                        self.forget(value, "cookie or release")
            # A login's cookies go; an empty set stays as the original wrote it.
            n = self.con.execute(
                "UPDATE IndexerStatus SET Cookies=CASE WHEN Cookies IS NULL THEN NULL ELSE '{}' END, "
                "LastRssSyncReleaseInfo=NULL "
                "WHERE (Cookies IS NOT NULL AND Cookies != '{}') OR LastRssSyncReleaseInfo IS NOT NULL"
            ).rowcount
            if n:
                self.count("indexer status cookies and releases cleared", n)
        if "Commands" in self.tables:
            n = self.con.execute("DELETE FROM Commands").rowcount
            if n:
                self.count("Commands rows deleted", n)

    def users(self):
        if self.has("Users", "Username"):
            self.user_names = [r[0] for r in self.con.execute("SELECT Username FROM Users") if r[0]]
        super().users()

    def config_table(self):
        super().config_table()
        if self.has("Config", "Key", "Value"):
            for id_, value in self.con.execute(
                "SELECT Id, Value FROM Config WHERE Key='downloadprotectionkey'"
            ).fetchall():
                self.forget(value, "config secret")
                # A Guid without its dashes, as ConfigService makes it.
                new = uuid.uuid4().hex
                self.con.execute("UPDATE Config SET Value=? WHERE Id=?", (new, id_))
                self.count("config values replaced")

    def history_url(self, value: str) -> str:
        if value.lower().startswith("magnet:"):
            self.forget(value, "url")
            return "magnet:?xt=urn:btih:" + self.pseudonym(value)[:40]
        if not URL_RE.match(value):
            self.forget(value, "url")
            return f"http://indexer.invalid/{self.pseudonym(value)[:12]}"
        if not self.is_public(value):
            return self.replace_url(value, "indexer")
        return self.public_url(value)

    def public_url(self, value: str) -> str:
        """A URL to a public host, kept without what may be an account's:
        the user and password go, and the query; in the path, a run that
        looks like a key, a token or a release id (some sites put `&r=<key>`
        in the path itself) becomes a pseudonym of the same length, and any
        other value of such a `&name=value` becomes 000000. What goes is
        remembered, so the final scan finds it anywhere else."""
        parts = urllib.parse.urlsplit(value)
        for secret in (parts.username, parts.password):
            if secret:
                self.forget(urllib.parse.unquote(secret), "credential")
        # The query goes whole; what it held that may be an account's (a
        # key, a passkey, a session, any value that looks like a token) is
        # remembered. A search term is not: the history keeps those.
        in_path = parts.path.partition("&")[2]
        for k, v in urllib.parse.parse_qsl(f"{parts.query}&{in_path}", keep_blank_values=True):
            if QUERY_SECRET_KEY.search(k) or re.fullmatch(r"[A-Za-z0-9_-]{16,}", v) and re.search(r"\d", v):
                self.forget(v, "credential")
        path = re.sub(
            r"(&[^&=]*=)([^&]+)",
            lambda m: m[0] if re.fullmatch(r"(?=.*\d)[A-Za-z0-9]{16,}", m[2]) else m[1] + "000000",
            parts.path,
        )
        path = re.sub(
            r"[A-Za-z0-9]{16,}",
            lambda m: self.pseudonym(m.group(0))[: len(m.group(0))] if re.search(r"\d", m.group(0)) else m.group(0),
            path,
        )
        return urllib.parse.urlunsplit((parts.scheme, parts.netloc.rsplit("@", 1)[-1], path, "", ""))

    def history(self):
        if not self.has("History", "Data"):
            return
        for id_, raw, download_id in self.con.execute("SELECT Id, Data, DownloadId FROM History").fetchall():
            try:
                data = json.loads(raw) if raw else {}
            except json.JSONDecodeError:
                sys.exit(f"History {id_}: Data is not JSON; refusing to guess what it holds")
            for key, value in list(data.items()):
                if key in PROWLARR_HISTORY_KEYS or not isinstance(value, str) or value == "":
                    continue
                if key == "url":
                    data[key] = self.history_url(value)
                elif key == "host":
                    if value.lower() not in PROWLARR_CLIENT_HOSTS:
                        self.forget(value, "client host")
                        data[key] = self.clients.setdefault(value, f"client{len(self.clients) + 1}")
                else:
                    self.forget(value, "history value")
                    data[key] = "redacted"
            self.con.execute(
                "UPDATE History SET Data=?, DownloadId=? WHERE Id=?",
                (json.dumps(data, indent=2), self.token(download_id), id_),
            )
            self.count("history rows scrubbed")

    def run(self):
        self.users()
        self.config_table()
        self.providers()
        self.history()
        self.con.commit()


# Lidarr (decision 11 of docs/phase-6-lidarr.md): the allowlist of
# Prowlarr's decision 3, with the refusal kept. A provider's settings keep
# their numbers, booleans and lists of numbers and the strings below, read
# from the recorded schemas of the kinds the maintainer has (Newznab,
# Torznab, NZBGet, qBittorrent, Discord, Plex, the three metadata writers):
# each kept string is configuration, not an account's or a machine's.
LIDARR_SAFE_STRINGS = {"apiPath", "musicCategory", "musicImportedCategory", "minimumSeeders",
                       "discographySeedTime", "seedTime", "seedRatio", "port"}
# Config keys whose values are kept whatever they look like: enumerations,
# numbers, flags and formats of Lidarr's settings pages. A key not listed
# keeps its value only when it is a number, a boolean or a path (rewritten).
LIDARR_SAFE_CONFIG = {
    "allowfingerprinting", "writeaudiotags", "scrubaudiotags", "embedcoverart", "filedate",
    "downloadpropersandrepacks", "rescanafterrefresh", "chmodfolder", "extrafileextensions",
    "calendarweekcolumnheader", "shortdateformat", "longdateformat", "timeformat", "theme",
    "proxytype", "proxybypassfilter", "certificatevalidation", "downloadclientworkingfolders",
    "updatemechanism", "branch",
}
# The keys of a History row's Data kept as they are: how and when the
# release was grabbed or imported, never by whom or from where.
LIDARR_HISTORY_KEYS = {
    "age", "ageHours", "ageMinutes", "publishedDate", "size", "protocol", "downloadForced", "releaseGroup",
    "releaseSource", "indexerFlags", "customFormatScore", "reason", "fileId", "trackFileId", "importedTrackFileId",
    "preferredWordScore", "qualityVersion", "skipped",
    # DownloadHistory's release: its public name (the History's SourceTitle
    # keeps it too) and what the release says of itself.
    "title", "artist", "album", "downloadProtocol",
}
# Public services a notification posts to: their host is no one's (an
# artist's links may name it), the rest of the URL is the user's secret.
LIDARR_PUBLIC_SERVICES = {"discord.com", "discordapp.com", "ptb.discord.com", "canary.discord.com",
                          "hooks.slack.com", "api.telegram.org", "api.pushover.net", "ntfy.sh", "plex.tv"}
# Values kept whatever their key: dates, numbers, booleans.
LIDARR_PLAIN_VALUE = re.compile(r"\d{4}-\d{2}-\d{2}(T[\d:.]+Z?)?|-?\d+(\.\d+)?|true|false|True|False")
# The metadata server the original asks unless `metadatasource` says
# another: an address of a mirror that is not this one is replaced.
LIDARR_PUBLIC_METADATA = {"api.lidarr.audio"}


# Every text column of Lidarr's schema at migration 81, and what happens
# to it: the anonymiser refuses a table with rows that is not here, and a
# text column that is not here (a later migration's), rather than copy what
# nobody reviewed. "public" is MusicBrainz's data or the original's own
# words; "derived" is built from them (a clean name, a relative path).
LIDARR_TEXT_COLUMNS: dict[str, dict[str, str]] = {
    "AlbumReleases": dict.fromkeys(["ForeignReleaseId", "Title", "Status", "Label", "Disambiguation",
                                    "Country", "Media", "OldForeignReleaseIds"], "public"),
    "Albums": dict.fromkeys(["ForeignAlbumId", "Title", "CleanTitle", "Overview", "Images", "Ratings",
                             "Genres", "AlbumType", "SecondaryTypes", "Disambiguation", "Links",
                             "OldForeignAlbumIds"], "public") | {"AddOptions": "options"},
    "ArtistMetadata": dict.fromkeys(["ForeignArtistId", "Name", "Overview", "Disambiguation", "Type",
                                     "Images", "Links", "Genres", "Ratings", "Members", "Aliases",
                                     "OldForeignArtistIds"], "public"),
    "Artists": {"CleanName": "derived", "SortName": "derived", "Path": "library_paths", "Tags": "ids",
                "AddOptions": "options"},
    "AutoTagging": {"Name": "free_text", "Specifications": "files", "Tags": "ids"},
    "Blocklist": {"SourceTitle": "history", "Quality": "options", "Protocol": "options",
                  "Indexer": "history", "Message": "history", "TorrentInfoHash": "history", "AlbumIds": "ids"},
    "Commands": dict.fromkeys(["Name", "Body", "Duration", "Exception"], "deleted"),
    "Config": {"Key": "public", "Value": "config_table"},
    "CustomFilters": {"Type": "public", "Label": "free_text", "Filters": "free_text"},
    "CustomFormats": {"Name": "free_text", "Specifications": "free_text"},
    "DelayProfiles": {"Tags": "ids", "Name": "free_text", "Items": "options"},
    "DownloadClients": {"Name": "providers", "Implementation": "public", "Settings": "providers",
                        "ConfigContract": "public", "Tags": "ids"},
    "DownloadHistory": {"DownloadId": "history", "SourceTitle": "history", "Protocol": "options",
                        "Release": "history", "Data": "history"},
    "ExtraFiles": {"RelativePath": "derived", "Extension": "derived"},
    "History": {"SourceTitle": "history", "Quality": "options", "Data": "history", "DownloadId": "history"},
    "ImportListExclusions": {"ForeignId": "public", "Name": "public"},
    "ImportLists": {"Name": "providers", "Implementation": "public", "Settings": "providers",
                    "ConfigContract": "public", "RootFolderPath": "library_paths", "Tags": "ids"},
    "IndexerStatus": {"LastRssSyncReleaseInfo": "deleted"},
    "Indexers": {"Name": "providers", "Implementation": "public", "Settings": "providers",
                 "ConfigContract": "public", "Tags": "ids"},
    "LyricFiles": {"RelativePath": "derived", "Extension": "derived"},
    "Metadata": {"Name": "public", "Implementation": "public", "Settings": "providers", "ConfigContract": "public"},
    "MetadataFiles": {"Consumer": "public", "RelativePath": "derived", "Hash": "derived", "Extension": "derived"},
    "MetadataProfiles": {"Name": "free_text", "PrimaryAlbumTypes": "options", "SecondaryAlbumTypes": "options",
                         "ReleaseStatuses": "options"},
    "NamingConfig": dict.fromkeys(["ArtistFolderFormat", "StandardTrackFormat", "MultiDiscTrackFormat"], "free_text"),
    "Notifications": {"Name": "providers", "Settings": "providers", "Implementation": "public",
                      "ConfigContract": "public", "Tags": "ids"},
    "PendingReleases": dict.fromkeys(["Title", "Release", "ParsedAlbumInfo"], "deleted"),
    "QualityDefinitions": {"Title": "free_text"},
    "QualityProfiles": {"Name": "free_text", "Items": "options", "FormatItems": "options"},
    "ReleaseProfiles": {"Required": "free_text", "Ignored": "free_text", "Tags": "ids"},
    "RemotePathMappings": {"Host": "files", "RemotePath": "files", "LocalPath": "files"},
    "RootFolders": {"Path": "root_folders", "Name": "free_text", "DefaultTags": "ids"},
    "ScheduledTasks": {"TypeName": "public"},
    "Tags": {"Label": "free_text"},
    "TrackFiles": {"Quality": "options", "SceneName": "files", "ReleaseGroup": "files", "MediaInfo": "files",
                   "Path": "library_paths", "OriginalFilePath": "files"},
    "Tracks": dict.fromkeys(["ForeignTrackId", "Title", "Ratings", "TrackNumber", "ForeignRecordingId",
                             "OldForeignRecordingIds", "OldForeignTrackIds"], "public"),
    "Users": dict.fromkeys(["Identifier", "Username", "Password", "Salt"], "deleted"),
    "VersionInfo": {"Description": "public"},
}
# Tables with no text column, reviewed all the same.
LIDARR_PLAIN_TABLES = {"DownloadClientStatus", "ImportListStatus", "NotificationStatus"}
# The names the original gives what it creates (`music/lidarr-blank.json`),
# kept; a name the user gave is replaced.
LIDARR_BLANK = Path(__file__).resolve().parent.parent / "crates/unarr-core/src/music/lidarr-blank.json"
# A naming format of tokens and separators only; anything else may be the
# user's own words.
LIDARR_NAMING_RE = re.compile(r"(?:\{[A-Za-z0-9 :._-]+\}|[\s/\\()\[\]._-])*")


class LidarrAnonymizer(Anonymizer):
    """Lidarr's database by allowlist (decision 11 of docs/phase-6-lidarr.md).

    The library (artists, albums, releases, tracks: public MusicBrainz data)
    is kept, its paths rewritten under `/music`. Provider settings, the
    Config table and History's Data keep what LIDARR_SAFE_STRINGS,
    LIDARR_SAFE_CONFIG and LIDARR_HISTORY_KEYS allow; every other string is
    replaced and remembered, and the final scan refuses the output if one
    survives anywhere.
    """

    def __init__(self, con: sqlite3.Connection, scrub_releases: bool = False):
        super().__init__(con, scrub_releases, APPS["lidarr"])
        self.facts: dict[str, object] = {}

    def fake_key(self, value: str) -> str:
        digest = stand_in_digest("unarr-fixture:" + value)
        return (digest * 4)[: len(value)]

    def replace_url(self, value: str, implementation: str) -> str:
        try:
            public = (urllib.parse.urlsplit(value).hostname or "").lower() in LIDARR_PUBLIC_SERVICES
        except ValueError:
            public = False
        if public:
            # A public service's host is in the library's own links (an
            # artist's Discord): what is the user's is the rest of the URL,
            # remembered whole and segment by segment.
            self.secrets.setdefault(value, "url")
            for part in re.split(r"[/?&=#]", urllib.parse.urlsplit(value).path + "?" + urllib.parse.urlsplit(value).query):
                if len(part) >= 8:
                    self.forget(part, "credential")
            trailing = "/" if value.endswith("/") else ""
            return f"https://{implementation.lower()}.invalid{trailing}"
        self.forget(value)
        try:
            parts = urllib.parse.urlsplit(value)
            port = f":{parts.port}" if parts.port else ""
            host = parts.hostname or ""
        except ValueError:
            port, host, parts = "", "", urllib.parse.urlsplit("http://x")
        if host:
            self.forget(host, "host")
        trailing = "/" if value.endswith("/") else ""
        return f"{parts.scheme or 'http'}://{implementation.lower()}.invalid{port}{trailing}"

    def scrub_settings(self, node, implementation: str):
        if isinstance(node, dict):
            for key, value in list(node.items()):
                if isinstance(value, (dict, list)):
                    self.scrub_settings(value, implementation)
                else:
                    node[key] = self.scrub_leaf(key, value, implementation)
        elif isinstance(node, list):
            for i, item in enumerate(node):
                if isinstance(item, (dict, list)):
                    self.scrub_settings(item, implementation)
                else:
                    node[i] = self.scrub_leaf("", item, implementation)

    def scrub_leaf(self, key: str, value, implementation: str):
        if not isinstance(value, str) or value == "":
            return value
        if key in LIDARR_SAFE_STRINGS and not EMAIL_RE.match(value) and not URL_RE.match(value):
            return value
        if value.startswith("/") or self.is_windows(value):
            return self.rewrite_path(value)
        if URL_RE.match(value):
            self.count("settings URLs replaced")
            return self.replace_url(value, implementation)
        self.forget(value)
        self.count("settings strings replaced")
        if re.search("apikey|token|key$", key, re.IGNORECASE):
            return self.fake_key(value)
        if re.search("host|server", key, re.IGNORECASE):
            return f"{implementation.lower()}.invalid"
        return "redacted"

    def providers(self):
        for table in PROVIDER_TABLES:
            if not self.has(table, "Name", "Implementation", "Settings"):
                continue
            for id_, name, implementation, settings in self.con.execute(
                f"SELECT Id, Name, Implementation, Settings FROM {table}"
            ).fetchall():
                try:
                    tree = json.loads(settings) if settings else {}
                except json.JSONDecodeError:
                    sys.exit(f"{table} {id_}: settings are not JSON; refusing to guess what they hold")
                impl = implementation or table[:-1]
                self.scrub_settings(tree, impl)
                # A provider's name may be a host or a person's: the
                # implementation and the id stand in for it. The metadata
                # writers' are the original's own ("Kodi (XBMC) / Emby").
                if table != "Metadata":
                    self.forget(name, "provider name")
                    name = f"{impl} {id_}"
                self.con.execute(f"UPDATE {table} SET Name=?, Settings=? WHERE Id=?", (name, json.dumps(tree, indent=2), id_))
                self.count(f"{table} scrubbed")
        for table in STATUS_TABLES + ["Commands", "PendingReleases"]:
            if table in self.tables:
                n = self.con.execute(f"DELETE FROM {table}").rowcount
                if n:
                    self.count(f"{table} rows deleted", n)

    def config_table(self):
        if not self.has("Config", "Key", "Value"):
            return
        for id_, key, value in self.con.execute("SELECT Id, Key, Value FROM Config").fetchall():
            k = key.lower()
            new = value
            if k in ("rijndaelpassphrase", "rijndaelsalt", "hmacpassphrase", "hmacsalt", "plexclientidentifier"):
                self.forget(value, "config secret")
                new = str(uuid.uuid4())
            elif k == "metadatasource":
                host = (urllib.parse.urlsplit(value).hostname or "").lower() if URL_RE.match(value or "") else ""
                self.facts["metadataSource"] = "the official server" if not value else (
                    host if host in LIDARR_PUBLIC_METADATA else "a mirror (address replaced)")
                if value and host not in LIDARR_PUBLIC_METADATA:
                    new = self.replace_url(value, "metadata")
            elif not isinstance(value, str) or value == "" or k in LIDARR_SAFE_CONFIG:
                pass
            elif re.fullmatch(r"-?\d+(\.\d+)?|true|false", value, re.IGNORECASE):
                pass
            elif value.startswith("/") or self.is_windows(value):
                new = self.rewrite_path(value)
            else:
                self.forget(value, "config value")
                new = "redacted"
            if new != value:
                self.con.execute("UPDATE Config SET Value=? WHERE Id=?", (new, id_))
                self.count("config values replaced")

    def history_data(self, raw: str | None, row: str) -> str | None:
        try:
            data = json.loads(raw) if raw else None
        except json.JSONDecodeError:
            sys.exit(f"{row}: Data is not JSON; refusing to guess what it holds")
        if not isinstance(data, dict):
            return raw
        self.history_node(data)
        return json.dumps(data, indent=2)

    def history_node(self, node, parent: str = ""):
        """Each leaf by its key's rule, at any depth: a list's items by the
        key that holds the list."""
        items = node.items() if isinstance(node, dict) else enumerate(node)
        for key, value in list(items):
            name = key if isinstance(key, str) else parent
            if isinstance(value, (dict, list)):
                self.history_node(value, name)
            else:
                node[key] = self.history_leaf(name, value)

    def history_leaf(self, key: str, value):
        if key in LIDARR_HISTORY_KEYS or not isinstance(value, str) or value == "":
            return value
        # A date, a number or a flag says nothing of anyone.
        if LIDARR_PLAIN_VALUE.fullmatch(value):
            return value
        k = key.lower()
        if value.lower().startswith("magnet:"):
            self.forget(value, "url")
            return "magnet:?xt=urn:btih:" + self.pseudonym(value)[:40]
        if URL_RE.match(value):
            self.forget(value, "url")
            return f"http://indexer.invalid/{self.pseudonym(value)[:12]}"
        if k in TOKEN_KEYS or HEX_TOKEN_RE.match(value):
            return self.token(value)
        if k in HISTORY_PATH_KEYS or value.startswith("/") or self.is_windows(value):
            return self.rewrite_path(value)
        if k in HISTORY_TEXT_KEYS or k == "downloadclient":
            # The names the user gave the indexers and clients, as the
            # providers' own are replaced.
            self.forget(value, "provider name" if k != "message" else "message")
            return HISTORY_TEXT_KEYS.get(k, "Download client")
        self.forget(value, "history value")
        return "redacted"

    def history(self):
        for table in ("History", "DownloadHistory"):
            if not self.has(table, "Data", "DownloadId"):
                continue
            release = ", Release" if self.has(table, "Release") else ", NULL"
            for id_, raw, download_id, rel in self.con.execute(
                f"SELECT Id, Data, DownloadId{release} FROM {table}"
            ).fetchall():
                sets = [self.history_data(raw, f"{table} {id_}"), self.token(download_id)]
                sql = f"UPDATE {table} SET Data=?, DownloadId=?"
                if rel is not None:
                    sql += ", Release=?"
                    sets.append(self.history_data(rel, f"{table} {id_} release"))
                self.con.execute(sql + " WHERE Id=?", (*sets, id_))
                self.count(f"{table} rows scrubbed")
            self.source_titles(table)
        if self.has("Blocklist", "Indexer", "Message"):
            for id_, indexer, message, info_hash in self.con.execute(
                "SELECT Id, Indexer, Message, TorrentInfoHash FROM Blocklist"
            ).fetchall():
                self.forget(indexer, "provider name")
                self.forget(message, "message")
                self.con.execute(
                    "UPDATE Blocklist SET Indexer=CASE WHEN Indexer IS NULL THEN NULL ELSE 'Indexer' END, "
                    "Message=CASE WHEN Message IS NULL THEN NULL ELSE 'redacted' END, TorrentInfoHash=? WHERE Id=?",
                    (self.token(info_hash), id_),
                )
                self.count("blocklist rows scrubbed")
            self.source_titles("Blocklist")

    def library_paths(self):
        super().library_paths()
        if self.has("TrackFiles", "Path"):
            for id_, path in self.con.execute("SELECT Id, Path FROM TrackFiles").fetchall():
                self.con.execute("UPDATE TrackFiles SET Path=? WHERE Id=?", (self.rewrite_path(path), id_))
                self.count("track file paths rewritten")

    def refuse_unreviewed(self):
        """Refuse a table with rows, or a text column, that nobody reviewed:
        what LIDARR_TEXT_COLUMNS does not name is not copied unchecked."""
        for table in sorted(self.tables):
            if table.startswith("sqlite_"):
                continue  # SQLite's own: table names and counters
            columns = [(r[1], (r[2] or "").upper()) for r in self.con.execute(f'PRAGMA table_info("{table}")')]
            reviewed = LIDARR_TEXT_COLUMNS.get(table)
            if reviewed is None:
                if table in LIDARR_PLAIN_TABLES:
                    reviewed = {}
                elif self.con.execute(f'SELECT count(*) FROM "{table}"').fetchone()[0]:
                    sys.exit(f"{table}: a table this script has not reviewed holds rows; "
                             "review it in LIDARR_TEXT_COLUMNS before anonymising")
                else:
                    continue
            for name, kind in columns:
                if kind in ("TEXT", "") and name not in reviewed and self.con.execute(
                    f'SELECT count(*) FROM "{table}" WHERE "{name}" IS NOT NULL AND "{name}" != \'\''
                ).fetchone()[0]:
                    sys.exit(f"{table}.{name}: a text column this script has not reviewed holds values; "
                             "review it in LIDARR_TEXT_COLUMNS before anonymising")

    def free_text(self):
        """The columns where the user writes their own words: kept when they
        are the original's own (its defaults, tokens), replaced otherwise."""
        blank = json.loads(LIDARR_BLANK.read_text())
        default_names = {
            "QualityProfiles": {p["Name"] for p in blank["qualityProfiles"]},
            "MetadataProfiles": {p["Name"] for p in blank["metadataProfiles"]},
            "DelayProfiles": {p["Name"] for p in blank["delayProfiles"]},
            "RootFolders": {"Music"},
        }
        stand_in = {"QualityProfiles": "Profile", "MetadataProfiles": "Metadata profile",
                    "DelayProfiles": "Delay profile", "RootFolders": "Root folder"}
        for table, defaults in default_names.items():
            if not self.has(table, "Name"):
                continue
            for id_, name in self.con.execute(f"SELECT Id, Name FROM {table}").fetchall():
                if name is None or name in defaults:
                    continue
                self.forget(name, "name")
                self.con.execute(f"UPDATE {table} SET Name=? WHERE Id=?", (f"{stand_in[table]} {id_}", id_))
                self.count(f"{table} names replaced")
        titles = {d["Quality"]: d["Title"] for d in blank["qualityDefinitions"]}
        if self.has("QualityDefinitions", "Quality", "Title"):
            for id_, quality, title in self.con.execute("SELECT Id, Quality, Title FROM QualityDefinitions").fetchall():
                if title not in titles.values():
                    self.forget(title, "name")
                    self.con.execute("UPDATE QualityDefinitions SET Title=? WHERE Id=?",
                                     (titles.get(quality, f"Quality {quality}"), id_))
                    self.count("quality titles replaced")
        if self.has("Tags", "Label"):
            for id_, label in self.con.execute("SELECT Id, Label FROM Tags").fetchall():
                self.forget(label, "name")
                self.con.execute("UPDATE Tags SET Label=? WHERE Id=?", (f"tag{id_}", id_))
                self.count("tags renamed")
        for table, name_col, json_cols in (("AutoTagging", "Name", ()),
                                           ("CustomFormats", "Name", ("Specifications",)),
                                           ("CustomFilters", "Label", ("Filters",)),
                                           ("ReleaseProfiles", None, ("Required", "Ignored"))):
            if not self.has(table, *([name_col] if name_col else []), *json_cols):
                continue
            cols = ", ".join([c for c in (name_col, *json_cols) if c])
            for row in self.con.execute(f"SELECT Id, {cols} FROM {table}").fetchall():
                id_, values = row[0], list(row[1:])
                sets = {}
                if name_col:
                    self.forget(values.pop(0), "name")
                    sets[name_col] = f"{table[:-1]} {id_}"
                for col, raw in zip(json_cols, values):
                    try:
                        tree = json.loads(raw) if raw else None
                    except json.JSONDecodeError:
                        sys.exit(f"{table} {id_}: {col} is not JSON; refusing to guess what it holds")
                    if tree is not None:
                        self.scrub_settings(tree, table[:-1])
                        sets[col] = json.dumps(tree, indent=2)
                if sets:
                    assignments = ", ".join(f"{c}=?" for c in sets)
                    self.con.execute(f"UPDATE {table} SET {assignments} WHERE Id=?", (*sets.values(), id_))
                    self.count(f"{table} rows scrubbed")
        if self.has("NamingConfig", "ArtistFolderFormat", "StandardTrackFormat", "MultiDiscTrackFormat"):
            for row in self.con.execute(
                "SELECT ArtistFolderFormat, StandardTrackFormat, MultiDiscTrackFormat FROM NamingConfig"
            ):
                for value in row:
                    if value is not None and not LIDARR_NAMING_RE.fullmatch(value):
                        sys.exit("NamingConfig: a format holds words of its own beside the tokens; "
                                 "review it before anonymising")

    def read_facts(self):
        """What later milestones need from the installation, printed and
        never written: the track files' formats (decision 3)."""
        if self.has("TrackFiles", "Path"):
            formats: dict[str, int] = {}
            for (path,) in self.con.execute("SELECT Path FROM TrackFiles"):
                ext = PurePosixPath(str(path).replace("\\", "/")).suffix.lower() or "(none)"
                formats[ext] = formats.get(ext, 0) + 1
            self.facts["trackFileFormats"] = dict(sorted(formats.items(), key=lambda kv: -kv[1]))

    def run(self):
        self.refuse_unreviewed()
        self.read_facts()
        self.root_folders()
        self.library_paths()
        self.users()
        self.config_table()
        self.providers()
        self.history()
        self.files()
        self.free_text()
        self.con.commit()


# The trimmed copy the tree gets (docs/phase-6-lidarr.md, 6a point 2): a
# few artists with everything that hangs from them; settings and
# providers whole. The tables keyed by an artist or below it.
LIDARR_TRIM_ORDER = ["Artists", "Albums", "AlbumReleases", "Tracks", "TrackFiles"]


def lidarr_trim(con: sqlite3.Connection, keep: list[int]) -> dict[str, int]:
    """Keep the artists `keep` (ids) and what belongs to them; delete the
    rest. Artist metadata named by a kept album or track (a featured
    artist's) stays. Returns the rows deleted per table."""
    deleted: dict[str, int] = {}

    def run(table: str, sql: str, args=()):
        n = con.execute(sql, args).rowcount
        if n:
            deleted[table] = deleted.get(table, 0) + n

    marks = ",".join("?" * len(keep)) or "NULL"
    con.execute("CREATE TEMP TABLE keep_artists (Id INTEGER PRIMARY KEY)")
    con.executemany("INSERT INTO keep_artists VALUES (?)", [(i,) for i in keep])
    run("Artists", f"DELETE FROM Artists WHERE Id NOT IN ({marks})", keep)
    run("Albums", "DELETE FROM Albums WHERE ArtistMetadataId NOT IN (SELECT ArtistMetadataId FROM Artists)")
    run("AlbumReleases", "DELETE FROM AlbumReleases WHERE AlbumId NOT IN (SELECT Id FROM Albums)")
    run("Tracks", "DELETE FROM Tracks WHERE AlbumReleaseId NOT IN (SELECT Id FROM AlbumReleases)")
    run("TrackFiles", "DELETE FROM TrackFiles WHERE AlbumId NOT IN (SELECT Id FROM Albums)")
    run("ArtistMetadata", "DELETE FROM ArtistMetadata WHERE Id NOT IN (SELECT ArtistMetadataId FROM Artists) "
        "AND Id NOT IN (SELECT ArtistMetadataId FROM Albums) AND Id NOT IN (SELECT ArtistMetadataId FROM Tracks)")
    for table in ("History", "DownloadHistory", "Blocklist", "PendingReleases", "MetadataFiles", "LyricFiles", "ExtraFiles"):
        if con.execute("SELECT 1 FROM sqlite_master WHERE type='table' AND name=?", (table,)).fetchone():
            run(table, f"DELETE FROM {table} WHERE ArtistId NOT IN (SELECT Id FROM Artists)")
    for table in ("LyricFiles", "ExtraFiles"):
        if con.execute("SELECT 1 FROM sqlite_master WHERE type='table' AND name=?", (table,)).fetchone():
            run(table, f"DELETE FROM {table} WHERE TrackFileId NOT IN (SELECT Id FROM TrackFiles)")
    con.execute("DROP TABLE keep_artists")
    con.commit()
    return deleted


def lidarr_pick_artists(con: sqlite3.Connection, count: int) -> list[int]:
    """A few artists that show what the library holds: the monitored ones
    with the most track files first, then unmonitored ones with files, then
    one with none; `count` in all, ids ascending."""
    rows = con.execute(
        "SELECT a.Id, a.Monitored, (SELECT count(*) FROM TrackFiles f JOIN Albums b ON b.Id = f.AlbumId "
        "WHERE b.ArtistMetadataId = a.ArtistMetadataId) AS files, "
        "(SELECT count(*) FROM Albums b WHERE b.ArtistMetadataId = a.ArtistMetadataId) AS albums FROM Artists a"
    ).fetchall()
    # Prefer small discographies: the trimmed copy must stay a few MB.
    monitored = sorted((r for r in rows if r[1] and r[2]), key=lambda r: (r[3], -r[2]))
    unmonitored = sorted((r for r in rows if not r[1] and r[2]), key=lambda r: (r[3], -r[2]))
    empty = sorted((r for r in rows if not r[2]), key=lambda r: r[3])
    picked: list[int] = []
    for group, n in ((monitored, (count + 1) // 2), (unmonitored, count // 2), (empty, 1)):
        for r in group[:n]:
            if len(picked) < count and r[0] not in picked:
                picked.append(r[0])
    for r in sorted(rows, key=lambda r: r[3]):
        if len(picked) >= count:
            break
        if r[0] not in picked:
            picked.append(r[0])
    return sorted(picked)


def random_api_key() -> str:
    return secrets.token_hex(16)


def anonymize_config_xml(text: str, new_key: str, instance_name: str | None) -> tuple[str, dict[str, str]]:
    found: dict[str, str] = {}

    def replace(tag: str, value: str | None):
        nonlocal text
        m = re.search(rf"<{tag}>(.*?)</{tag}>", text, re.DOTALL)
        if not m:
            return
        found[tag] = m.group(1)
        if value is None:
            text = text[: m.start()] + text[m.end():]
            text = re.sub(r"\n[ \t]*\n", "\n", text)
        else:
            text = text[: m.start(1)] + value + text[m.end(1):]

    replace("ApiKey", new_key)
    replace("SslCertPath", "")
    replace("SslCertPassword", "")
    # Host names and subnets of the LAN.
    replace("AllowedHosts", "*")
    replace("TrustedNetworks", "")
    for tag in ("PostgresUser", "PostgresPassword", "PostgresHost", "PostgresPort", "PostgresMainDb", "PostgresLogDb"):
        replace(tag, None)
    if instance_name is not None:
        replace("InstanceName", instance_name)
    return text, found


def locate_inputs(source: Path, work: Path, app: dict) -> tuple[Path, Path]:
    """Copy config.xml and the database (with WAL side files) from a zip or a directory into `work`."""
    db, name = app["db"], app["name"]
    if source.is_file() and zipfile.is_zipfile(source):
        with zipfile.ZipFile(source) as z:
            names = {Path(n).name.lower(): n for n in z.namelist()}
            for wanted in ("config.xml", db):
                if wanted not in names:
                    sys.exit(f"{source}: no {wanted} inside the zip")
                with z.open(names[wanted]) as src, open(work / wanted, "wb") as dst:
                    shutil.copyfileobj(src, dst)
    elif source.is_dir():
        for wanted in ("config.xml", db):
            if not (source / wanted).exists():
                sys.exit(f"{source}: no {wanted}. If {name} uses PostgreSQL there is no {db} to anonymise.")
            shutil.copy2(source / wanted, work / wanted)
        for side in (db + "-wal", db + "-shm"):
            if (source / side).exists():
                shutil.copy2(source / side, work / side)
    else:
        sys.exit(f"{source}: expected a {name} backup zip or a directory with config.xml and {db}")
    return work / "config.xml", work / db


def main():
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument("--app", choices=sorted(APPS), default="sonarr", help="the application the backup is from (default: sonarr)")
    ap.add_argument("--from", dest="source", required=True, type=Path, help="backup zip, or a directory with config.xml and the database")
    ap.add_argument("--out", required=True, type=Path, help="output directory (created; must be empty)")
    ap.add_argument("--instance-name", help="replace <InstanceName> in config.xml (kept by default)")
    ap.add_argument("--api-key", help="API key to write in config.xml, 32 hex digits (default: random); the contract tests expect 0123456789abcdef0123456789abcdef")
    ap.add_argument("--scrub-releases", action="store_true", help="also blank release names and groups")
    ap.add_argument("--definitions", type=Path, default=DEFAULT_DEFINITIONS,
                    help="Prowlarr: the folder of indexer definitions whose hosts are public (default: the pinned copy, "
                         "scripts/prowlarr-fixture.sh definitions)")
    ap.add_argument("--keep-artists", type=int, metavar="N",
                    help="Lidarr: keep N artists with all their albums, releases, tracks and files, and delete the "
                         "others (the trimmed fixture of the tree); the whole copy is written without it")
    ap.add_argument("--artist", type=int, action="append", default=[],
                    help="Lidarr, with --keep-artists: an artist id to keep (repeatable) instead of the script's choice")
    args = ap.parse_args()
    app = APPS[args.app]

    args.out.mkdir(parents=True, exist_ok=True)
    if any(args.out.iterdir()):
        sys.exit(f"{args.out} is not empty; refusing to overwrite")

    with tempfile.TemporaryDirectory(prefix="arr-anonymize-") as tmp:
        work = Path(tmp)
        xml_path, db_path = locate_inputs(args.source, work, app)

        new_key = args.api_key or random_api_key()
        if not re.fullmatch(r"[0-9a-f]{32}", new_key):
            sys.exit("--api-key must be 32 lowercase hex digits")
        xml, found = anonymize_config_xml(xml_path.read_text(encoding="utf-8"), new_key, args.instance_name)
        old_key = found.get("ApiKey", "")

        con = sqlite3.connect(db_path)
        con.execute("PRAGMA wal_checkpoint(TRUNCATE)")
        con.execute("PRAGMA journal_mode=DELETE")
        level = con.execute("SELECT MAX(Version) FROM VersionInfo").fetchone()[0] if con.execute(
            "SELECT 1 FROM sqlite_master WHERE name='VersionInfo'").fetchone() else None
        if args.app == "prowlarr":
            anon = ProwlarrAnonymizer(con, public_hosts(args.definitions))
        elif args.app == "lidarr":
            anon = LidarrAnonymizer(con, args.scrub_releases)
        else:
            anon = Anonymizer(con, args.scrub_releases, app)
        anon.run()
        if args.app == "lidarr" and args.keep_artists is not None:
            keep = args.artist or lidarr_pick_artists(con, args.keep_artists)
            for table, n in lidarr_trim(con, keep).items():
                anon.count(f"{table} rows trimmed", n)
            print(f"  kept the artists {keep}")
        con.execute("VACUUM")
        integrity = con.execute("PRAGMA integrity_check").fetchone()[0]
        if integrity != "ok":
            sys.exit(f"integrity check failed after anonymisation: {integrity}")
        user_names = {}
        if args.app == "prowlarr":
            user_names = {name: "user name" for name in anon.user_names}
        leaked = anon.verify({**user_names, old_key: "api key", found.get("SslCertPassword", ""): "ssl password", found.get("PostgresPassword", ""): "postgres password"})
        con.close()
        if leaked:
            print("REFUSING TO WRITE: these original values are still in the database.", file=sys.stderr)
            print("Report the kind and the location lines (not the values) so the scrubber can be fixed:", file=sys.stderr)
            for value, kind, where in leaked[:20]:
                print(f"  [{kind}] {value[:80]!r}", file=sys.stderr)
                for w in where[:6]:
                    print(f"      at {w}", file=sys.stderr)
            if len(leaked) > 20:
                print(f"  ... and {len(leaked) - 20} more", file=sys.stderr)
            sys.exit(1)
        for side in (app["db"] + "-wal", app["db"] + "-shm"):
            if (work / side).exists():
                (work / side).unlink()
        shutil.copy2(db_path, args.out / app["db"])
        (args.out / "config.xml").write_text(xml, encoding="utf-8")

    print(f"wrote {args.out / 'config.xml'} and {args.out / app['db']} (migration level {level})")
    print(f"  API key: {new_key}  (old key removed)")
    print("  web login: unarr / fixture  (original users removed)")
    if "InstanceName" in found and args.instance_name is None:
        print(f"  instance name kept: {found['InstanceName']!r}  (use --instance-name to change)")
    for key in sorted(anon.report):
        print(f"  {anon.report[key]:>6}  {key}")
    print(f"  {len(anon.secrets):>6}  original values checked absent from the output")
    for key, value in getattr(anon, "facts", {}).items():
        print(f"  {key}: {value}")


if __name__ == "__main__":
    main()
