"""Tests of scripts/arr-anonymize.py on Prowlarr's tables: the allowlist of
decision 3 (docs/phase-5-prowlarr.md) keeps what is known to be harmless,
replaces every other string, and the final scan finds what it missed. An
in-memory database with made-up values; no network, no definitions folder.
Run with `make test-scripts` (part of `make check`)."""

from __future__ import annotations

import importlib.util
import json
import sqlite3
import sys
import unittest
from pathlib import Path

SCRIPTS = Path(__file__).resolve().parent.parent


def load(name: str, file: str):
    spec = importlib.util.spec_from_file_location(name, SCRIPTS / file)
    module = importlib.util.module_from_spec(spec)
    sys.modules[spec.name] = module
    spec.loader.exec_module(module)
    return module


anonymize = load("arr_anonymize", "arr-anonymize.py")

SCHEMA = """
CREATE TABLE Config (Id INTEGER PRIMARY KEY, Key TEXT, Value TEXT);
CREATE TABLE Users (Id INTEGER PRIMARY KEY, Identifier TEXT, Username TEXT, Password TEXT, Salt TEXT, Iterations INTEGER);
CREATE TABLE Indexers (Id INTEGER PRIMARY KEY, Name TEXT, Implementation TEXT, Settings TEXT, ConfigContract TEXT);
CREATE TABLE Applications (Id INTEGER PRIMARY KEY, Name TEXT, Implementation TEXT, Settings TEXT, ConfigContract TEXT);
CREATE TABLE DownloadClients (Id INTEGER PRIMARY KEY, Name TEXT, Implementation TEXT, Settings TEXT, ConfigContract TEXT);
CREATE TABLE Notifications (Id INTEGER PRIMARY KEY, Name TEXT, Implementation TEXT, Settings TEXT, ConfigContract TEXT);
CREATE TABLE IndexerProxies (Id INTEGER PRIMARY KEY, Name TEXT, Implementation TEXT, Settings TEXT, ConfigContract TEXT);
CREATE TABLE IndexerStatus (Id INTEGER PRIMARY KEY, ProviderId INTEGER, Cookies TEXT, LastRssSyncReleaseInfo TEXT);
CREATE TABLE Commands (Id INTEGER PRIMARY KEY, Name TEXT);
CREATE TABLE History (Id INTEGER PRIMARY KEY, IndexerId INTEGER, Data TEXT, DownloadId TEXT);
"""

API_KEY = "a1b2c3d4e5f60718293a4b5c6d7e8f90"
TRACKER_PASSWORD = "hunter2-but-longer"
SECRET_FIELD = "a-field-no-list-knows"


def database() -> sqlite3.Connection:
    con = sqlite3.connect(":memory:")
    con.executescript(SCHEMA)
    con.execute("INSERT INTO Config VALUES (1, 'downloadprotectionkey', '0f0e0d0c0b0a09080706050403020100')")
    con.execute("INSERT INTO Users VALUES (1, 'x', 'someone-real', 'hash-of-a-password', 'salt', 10000)")
    newznab = {"baseUrl": "https://api.nzbgeek.info", "apiPath": "/api", "apiKey": API_KEY,
               "baseSettings": {"limitsUnit": 0, "queryLimit": 100},
               "capabilities": {"categories": [{"id": 2000, "name": "Movies"}], "searchParams": ["q"]}}
    lan = {"baseUrl": "http://my-nas.lan:8940", "apiPath": "/api", "apiKey": API_KEY}
    cardigann = {"definitionFile": "somesite", "baseUrl": "https://somesite.example/",
                 "extraFieldData": {"username": "someone", "password": TRACKER_PASSWORD, "sort": 1,
                                    "freeleech": True, "info_note": "A note the definition writes.",
                                    "newfield": SECRET_FIELD}}
    for id_, impl, settings in ((1, "Newznab", newznab), (2, "Torznab", lan), (3, "Cardigann", cardigann)):
        con.execute("INSERT INTO Indexers VALUES (?, ?, ?, ?, ?)", (id_, f"Site {id_}", impl, json.dumps(settings), impl + "Settings"))
    con.execute("INSERT INTO Applications VALUES (1, 'Sonarr', 'Sonarr', ?, 'SonarrSettings')", (json.dumps(
        {"prowlarrUrl": "http://my-nas.lan:9696", "baseUrl": "http://my-nas.lan:8989", "apiKey": API_KEY.upper(),
         "syncCategories": [5000, 5040]}),))
    con.execute("INSERT INTO IndexerStatus VALUES (1, 3, '{\"session\":\"a-session-cookie-value\"}', NULL)")
    con.execute("INSERT INTO Commands VALUES (1, 'ApplicationIndexerSync')")
    history = {"source": "Sonarr", "host": "my-phone", "query": "Some Show",
               "url": f"https://api.nzbgeek.info/getnzb/0123456789abcdef0123456789abcdef.nzb&i=1&r={API_KEY}?t=get&apikey={API_KEY}"}
    con.execute("INSERT INTO History VALUES (1, 1, ?, NULL)", (json.dumps(history),))
    return con


class ProwlarrAllowlist(unittest.TestCase):
    def setUp(self):
        self.con = database()
        hosts = {"api.nzbgeek.info"}
        self.anon = anonymize.ProwlarrAnonymizer(self.con, hosts)
        self.anon.run()

    def settings(self, table: str, id_: int) -> dict:
        return json.loads(self.con.execute(f"SELECT Settings FROM {table} WHERE Id=?", (id_,)).fetchone()[0])

    def test_nothing_original_survives(self):
        self.assertEqual(self.anon.verify({name: "user name" for name in self.anon.user_names}), [])

    def test_what_is_harmless_is_kept(self):
        newznab = self.settings("Indexers", 1)
        self.assertEqual(newznab["baseUrl"], "https://api.nzbgeek.info")
        self.assertEqual(newznab["apiPath"], "/api")
        self.assertEqual(newznab["baseSettings"], {"limitsUnit": 0, "queryLimit": 100})
        self.assertEqual(newznab["capabilities"]["categories"], [{"id": 2000, "name": "Movies"}])
        cardigann = self.settings("Indexers", 3)["extraFieldData"]
        self.assertEqual((cardigann["sort"], cardigann["freeleech"]), (1, True))
        self.assertEqual(cardigann["info_note"], "A note the definition writes.")

    def test_every_other_string_is_replaced(self):
        newznab = self.settings("Indexers", 1)
        self.assertNotEqual(newznab["apiKey"], API_KEY)
        self.assertRegex(newznab["apiKey"], r"^[0-9a-f]{32}$")
        self.assertEqual(self.settings("Indexers", 2)["baseUrl"], "http://torznab.invalid:8940")
        cardigann = self.settings("Indexers", 3)
        self.assertEqual(cardigann["baseUrl"], "https://cardigann.invalid/")
        # A field no list foresaw is replaced: the allowlist fails closed.
        self.assertEqual(cardigann["extraFieldData"]["newfield"], "redacted")
        self.assertEqual(cardigann["extraFieldData"]["password"], "redacted")
        app = self.settings("Applications", 1)
        self.assertEqual(app["prowlarrUrl"], "http://prowlarr.invalid:9696")
        self.assertEqual(app["baseUrl"], "http://sonarr.invalid:8989")
        self.assertEqual(app["syncCategories"], [5000, 5040])

    def test_history_and_status(self):
        data = json.loads(self.con.execute("SELECT Data FROM History").fetchone()[0])
        self.assertEqual((data["source"], data["query"]), ("Sonarr", "Some Show"))
        self.assertEqual(data["host"], "client1")
        # The parameters in the path keep their names, never their values.
        self.assertRegex(data["url"], r"^https://api\.nzbgeek\.info/getnzb/[0-9a-f]{32}\.nzb&i=000000&r=[0-9a-f]{32}$")
        self.assertNotIn(API_KEY, data["url"])
        self.assertEqual(self.con.execute("SELECT Cookies FROM IndexerStatus").fetchone()[0], "{}")
        self.assertEqual(self.con.execute("SELECT COUNT(*) FROM Commands").fetchone()[0], 0)
        key = self.con.execute("SELECT Value FROM Config").fetchone()[0]
        self.assertRegex(key, r"^[0-9a-f]{32}$")
        self.assertNotEqual(key, "0f0e0d0c0b0a09080706050403020100")

    def test_a_public_base_url_keeps_no_account(self):
        con = database()
        secret_key = "f00dfeedcafe0123456789abcdef0123"
        settings = {"baseUrl": f"https://someone:hunter2-longer@api.nzbgeek.info/feed/{secret_key}x/?apikey={secret_key}",
                    "apiPath": "/api"}
        con.execute("UPDATE Indexers SET Settings=? WHERE Id=1", (json.dumps(settings),))
        anon = anonymize.ProwlarrAnonymizer(con, {"api.nzbgeek.info"})
        anon.run()
        url = json.loads(con.execute("SELECT Settings FROM Indexers WHERE Id=1").fetchone()[0])["baseUrl"]
        self.assertTrue(url.startswith("https://api.nzbgeek.info/feed/"), url)
        for gone in ("someone", "hunter2", "?", secret_key):
            self.assertNotIn(gone, url)
        self.assertIn("hunter2-longer", anon.secrets)
        self.assertIn(secret_key, anon.secrets)
        self.assertEqual(anon.verify({}), [])

    def test_the_scan_refuses_a_value_left_behind(self):
        self.con.execute("UPDATE Indexers SET Name=? WHERE Id=3", (TRACKER_PASSWORD,))
        leaked = self.anon.verify({})
        self.assertEqual([value for value, _, _ in leaked], [TRACKER_PASSWORD])


NATIVE_SCHEMA = SCRIPTS.parent / "crates/unarr-core/definitions/prowlarr-native-schema.json"


class NativeSettingsReviewed(unittest.TestCase):
    """Milestone 5d, point 3: every native class's settings, as its recorded
    schema has them, go through the allowlist with nothing kept but the
    public link, the numbers, the booleans and the lists of numbers."""

    def setUp(self):
        self.entries = [e for e in json.loads(NATIVE_SCHEMA.read_text(encoding="utf-8"))
                        if e["implementation"] not in ("Newznab", "Torznab", "Cardigann")]

    def string_fields(self, entry):
        for f in entry["fields"]:
            if f["name"] == "baseUrl" or f["name"].startswith(("baseSettings.", "torrentBaseSettings.")):
                continue
            if f["type"] in ("textbox", "password", "textArea") or isinstance(f.get("value"), str):
                yield f["name"]

    def test_every_string_field_was_reviewed(self):
        found = {name for e in self.entries for name in self.string_fields(e)}
        self.assertEqual(found - anonymize.NATIVE_STRING_SETTINGS_REVIEWED, set(),
                         "a native class has a string setting no one reviewed (NATIVE_STRING_SETTINGS_REVIEWED)")

    def test_their_secrets_are_replaced_and_the_rest_kept(self):
        con = sqlite3.connect(":memory:")
        con.executescript(SCHEMA)
        con.execute("INSERT INTO Config VALUES (1, 'downloadprotectionkey', '0f0e0d0c0b0a09080706050403020100')")
        secrets_set = {}
        for i, e in enumerate(self.entries, 1):
            settings = {"baseUrl": (e.get("indexerUrls") or [""])[0], "baseSettings": {"limitsUnit": 0, "queryLimit": 7}}
            for f in e["fields"]:
                name = f["name"]
                if name == "baseUrl" or "." in name:
                    continue
                if name in set(self.string_fields(e)):
                    value = f"{e['implementation']}-{name}-0123456789abcdef"
                    secrets_set[(i, name)] = value
                elif f["type"] == "checkbox":
                    value = True
                elif f["type"] in ("select", "number"):
                    value = 1
                else:
                    value = [1, 2]
                settings[name] = value
            con.execute("INSERT INTO Indexers VALUES (?, ?, ?, ?, ?)",
                        (i, e["implementation"], e["implementation"], json.dumps(settings), e["configContract"]))
        hosts = {h.split("/")[2] for h in anonymize.NATIVE_PUBLIC_URLS if "://" in h} | set(anonymize.NATIVE_PUBLIC_URLS)
        anon = anonymize.ProwlarrAnonymizer(con, hosts)
        anon.run()
        self.assertEqual(anon.verify({}), [])
        for (i, name), value in secrets_set.items():
            kept = json.loads(con.execute("SELECT Settings FROM Indexers WHERE Id=?", (i,)).fetchone()[0])
            self.assertNotEqual(kept[name], value, f"indexer {i} kept its {name}")
        for i, e in enumerate(self.entries, 1):
            kept = json.loads(con.execute("SELECT Settings FROM Indexers WHERE Id=?", (i,)).fetchone()[0])
            self.assertEqual(kept["baseSettings"], {"limitsUnit": 0, "queryLimit": 7})
            url = (e.get("indexerUrls") or [""])[0]
            if url.startswith("https://"):
                self.assertEqual(kept["baseUrl"], url, e["implementation"])


class StandInsAreKeyed(unittest.TestCase):
    """A stand-in cannot be recomputed from the real value alone: an
    indexer holding its users' keys could otherwise find the maintainer's
    account in the fixture."""

    def test_a_fake_key_is_not_a_plain_hash_and_holds_within_a_run(self):
        import hashlib

        con = sqlite3.connect(":memory:")
        con.executescript(SCHEMA)
        anon = anonymize.ProwlarrAnonymizer(con, set())
        real = "fedcba98765432100123456789abcdef"
        fake = anon.fake_key(real)
        plain = hashlib.sha256(("unarr-fixture:" + real).encode()).hexdigest()[: len(real)]
        self.assertNotEqual(fake, plain)
        self.assertEqual(len(fake), len(real))
        self.assertEqual(fake, anon.fake_key(real))
        self.assertNotEqual(anonymize.Anonymizer.pseudonym(real), hashlib.sha256(real.encode()).hexdigest()[:32])



class LidarrAllowlist(unittest.TestCase):
    """Lidarr's database by allowlist (decision 11 of docs/phase-6-lidarr.md),
    on the schema the pinned Lidarr creates and a made-up library."""

    def setUp(self):
        sys.path.insert(0, str(Path(__file__).resolve().parent))
        import lidarr_library

        self.library = lidarr_library
        self.con = lidarr_library.blank()
        lidarr_library.populate(self.con)
        self.anon = anonymize.LidarrAnonymizer(self.con)
        self.anon.run()
        self.addCleanup(self.con.close)

    def settings(self, table: str, id_: int) -> dict:
        return json.loads(self.con.execute(f"SELECT Settings FROM {table} WHERE Id = ?", (id_,)).fetchone()[0])

    def test_nothing_original_survives(self):
        self.assertEqual(self.anon.verify({}), [])
        dump = "\n".join(self.con.iterdump())
        for kind, secret in self.library.SECRETS.items():
            self.assertNotIn(secret, dump, kind)

    def test_the_library_is_kept_under_music(self):
        self.assertEqual(self.con.execute("SELECT Path FROM RootFolders").fetchone()[0], "/music")
        self.assertEqual(
            [r[0] for r in self.con.execute("SELECT Path FROM Artists ORDER BY Id")],
            ["/music/Ane Brun", "/music/The Unknown Band"],
        )
        path = self.con.execute("SELECT Path FROM TrackFiles WHERE Id = 1").fetchone()[0]
        self.assertTrue(path.startswith("/music/Ane Brun/"), path)
        self.assertEqual(self.con.execute("SELECT count(*) FROM Tracks").fetchone()[0], 9)
        self.assertEqual(self.con.execute("SELECT Title FROM Albums WHERE Id = 1").fetchone()[0], "Ane Brun Album 1")
        self.assertEqual(self.anon.facts["trackFileFormats"], {".flac": 3})
        self.assertEqual(self.anon.facts["metadataSource"], "the official server")

    def test_providers_keep_configuration_only(self):
        newznab = self.settings("Indexers", 1)
        self.assertEqual(newznab["apiPath"], "/api")
        self.assertEqual(newznab["categories"], [3000, 3010, 3040])
        self.assertEqual(newznab["baseUrl"], "http://newznab.invalid:9696/")
        self.assertEqual(len(newznab["apiKey"]), 32)
        nzbget = self.settings("DownloadClients", 1)
        self.assertEqual((nzbget["musicCategory"], nzbget["port"]), ("lidarr", 6789))
        self.assertEqual((nzbget["username"], nzbget["password"], nzbget["host"]), ("redacted", "redacted", "nzbget.invalid"))
        plex = self.settings("Notifications", 2)
        self.assertEqual((plex["mapFrom"], plex["mapTo"]), ("/music", "/downloads/music"))
        self.assertEqual(
            [r[0] for r in self.con.execute("SELECT Name FROM Indexers UNION ALL SELECT Name FROM Notifications")],
            ["Newznab 1", "Discord 1", "PlexServer 2"],
        )

    def test_history_keeps_how_not_where(self):
        grabbed = json.loads(self.con.execute("SELECT Data FROM History WHERE EventType = 1 AND ArtistId = 1").fetchone()[0])
        self.assertEqual((grabbed["releaseGroup"], grabbed["size"], grabbed["protocol"]), ("GRP", "75000000", "1"))
        self.assertEqual(grabbed["indexer"], "Indexer")
        self.assertTrue(grabbed["downloadUrl"].startswith("http://indexer.invalid/"))
        imported = json.loads(self.con.execute("SELECT Data FROM History WHERE EventType = 3").fetchone()[0])
        self.assertTrue(imported["importedPath"].startswith("/music/"))
        self.assertEqual(imported["droppedPath"], "/downloads/01.flac")
        message = self.con.execute("SELECT Message FROM Blocklist").fetchone()[0]
        self.assertEqual(message, "redacted")

    def test_config_by_allowlist(self):
        config = dict(self.con.execute("SELECT Key, Value FROM Config"))
        self.assertEqual(config["proxypassword"], "redacted")
        self.assertEqual(config["allowfingerprinting"], "newFiles")
        self.assertEqual(config["downloadclientworkingfolders"], "_UNPACK_|_FAILED_")

    def test_the_trim_keeps_whole_artists(self):
        deleted = anonymize.lidarr_trim(self.con, [1])
        self.assertEqual(deleted["Artists"], 1)
        self.assertEqual(self.con.execute("SELECT count(*) FROM Albums").fetchone()[0], 2)
        self.assertEqual(self.con.execute("SELECT count(*) FROM Tracks").fetchone()[0], 6)
        self.assertEqual(self.con.execute("SELECT count(*) FROM TrackFiles").fetchone()[0], 3)
        self.assertEqual(self.con.execute("SELECT count(*) FROM History").fetchone()[0], 2)
        self.assertEqual(self.con.execute("SELECT count(*) FROM Blocklist").fetchone()[0], 0)
        self.assertEqual(self.con.execute("SELECT count(*) FROM ArtistMetadata").fetchone()[0], 1)

    def test_the_pick_takes_monitored_artists_with_files_first(self):
        self.assertEqual(anonymize.lidarr_pick_artists(self.con, 1), [1])
        self.assertEqual(anonymize.lidarr_pick_artists(self.con, 2), [1, 2])

    def test_the_scan_refuses_a_value_left_behind(self):
        self.con.execute("UPDATE Albums SET Overview = ? WHERE Id = 1", (self.library.SECRETS["plex token"],))
        leaked = self.anon.verify({})
        self.assertEqual([kind for _, kind, _ in leaked], ["credential"])

    def test_a_public_service_host_in_the_library_is_no_leak(self):
        # The webhook's host is Discord's, which an artist's links name too:
        # the webhook's path is the secret, not the host.
        con = self.library.blank()
        self.library.populate(con)
        con.execute("UPDATE ArtistMetadata SET Links = ? WHERE Id = 1",
                    (json.dumps([{"url": "https://discord.com/invite/someband", "name": "discord"}]),))
        anon = anonymize.LidarrAnonymizer(con)
        anon.run()
        self.assertEqual(anon.verify({}), [])
        self.assertNotIn("AbCdEfGhIjKlMnOpQrStUvWxYz0123456789", "\n".join(con.iterdump()))
        con.close()

    def test_nested_history_data_is_scrubbed_at_any_depth(self):
        con = self.library.blank()
        self.library.populate(con)
        url = "https://tracker.example.org/download.php?id=7&passkey=0123456789abcdef0123456789abcdef"
        con.execute("UPDATE History SET Data = ? WHERE Id = 1",
                    (json.dumps({"nested": {"downloadUrl": url, "list": [{"note": "my own words here"}]}}),))
        anon = anonymize.LidarrAnonymizer(con)
        anon.run()
        data = json.loads(con.execute("SELECT Data FROM History WHERE Id = 1").fetchone()[0])
        self.assertTrue(data["nested"]["downloadUrl"].startswith("http://indexer.invalid/"), data)
        self.assertEqual(data["nested"]["list"][0]["note"], "redacted")
        dump = "\n".join(con.iterdump())
        self.assertNotIn("0123456789abcdef0123456789abcdef", dump)
        self.assertNotIn("my own words here", dump)
        self.assertEqual(anon.verify({}), [])
        con.close()

    def test_the_users_words_are_replaced_and_the_originals_kept(self):
        con = self.library.blank()
        self.library.populate(con)
        con.execute("INSERT INTO QualityProfiles (Id, Name, Cutoff, Items, UpgradeAllowed, FormatItems, "
                    "MinFormatScore, CutoffFormatScore) VALUES (7, 'Lossless', 6, '[]', 0, '[]', 0, 0), "
                    "(8, 'Someone Real Favourites', 6, '[]', 0, '[]', 0, 0)")
        con.execute("INSERT INTO ReleaseProfiles (Id, Enabled, Required, Ignored, IndexerId, Tags) "
                    "VALUES (1, 1, '[\"secret-term-of-someone\"]', '[]', 0, '[]')")
        anon = anonymize.LidarrAnonymizer(con)
        anon.run()
        names = dict(con.execute("SELECT Id, Name FROM QualityProfiles"))
        self.assertEqual((names[7], names[8]), ("Lossless", "Profile 8"))
        self.assertEqual(con.execute("SELECT Label FROM Tags WHERE Id = 1").fetchone()[0], "tag1")
        self.assertEqual(con.execute("SELECT Name FROM RootFolders").fetchone()[0], "Music")
        self.assertEqual(json.loads(con.execute("SELECT Required FROM ReleaseProfiles").fetchone()[0]), ["redacted"])
        dump = "\n".join(con.iterdump())
        self.assertNotIn("Someone Real Favourites", dump)
        self.assertNotIn("secret-term-of-someone", dump)
        con.close()

    def test_what_was_not_reviewed_is_refused(self):
        for setup, refused in (
            ("CREATE TABLE NewThings (Id INTEGER PRIMARY KEY, Note TEXT); INSERT INTO NewThings VALUES (1, 'x')",
             "NewThings"),
            ("ALTER TABLE Artists ADD COLUMN Notes TEXT; UPDATE Artists SET Notes = 'about someone'",
             "Artists.Notes"),
            ("UPDATE NamingConfig SET ArtistFolderFormat = 'Someone Real/{Artist Name}'", "NamingConfig"),
        ):
            con = self.library.blank()
            self.library.populate(con)
            if "NamingConfig" in setup and not con.execute("SELECT count(*) FROM NamingConfig").fetchone()[0]:
                con.execute("INSERT INTO NamingConfig (Id, RenameTracks, ReplaceIllegalCharacters, ArtistFolderFormat, "
                            "StandardTrackFormat, MultiDiscTrackFormat, ColonReplacementFormat) "
                            "VALUES (1, 0, 1, '{Artist Name}', '{Track Title}', '{Track Title}', 4)")
            con.executescript(setup)
            with self.assertRaises(SystemExit) as refusal:
                anonymize.LidarrAnonymizer(con).run()
            self.assertIn(refused, str(refusal.exception))
            con.close()


if __name__ == "__main__":
    unittest.main()
