PRAGMA foreign_keys = OFF;
PRAGMA user_version = 2;
BEGIN TRANSACTION;
CREATE TABLE app_sync_profiles (
    id                      INTEGER PRIMARY KEY,
    name                    TEXT NOT NULL UNIQUE,
    enable_rss              INTEGER NOT NULL,
    enable_interactive_search INTEGER NOT NULL,
    enable_automatic_search INTEGER NOT NULL,
    minimum_seeders         INTEGER NOT NULL DEFAULT 1
);
INSERT INTO "app_sync_profiles" VALUES(1,'Standard',1,1,1,1);
INSERT INTO "app_sync_profiles" VALUES(2,'Search only',0,1,1,1);
CREATE TABLE application_indexer_mapping (
    id                  INTEGER PRIMARY KEY,
    indexer_id          INTEGER NOT NULL,
    app_id              INTEGER NOT NULL,
    remote_indexer_id   INTEGER NOT NULL,
    remote_indexer_name TEXT
);
INSERT INTO "application_indexer_mapping" VALUES(1,1,1,1,NULL);
INSERT INTO "application_indexer_mapping" VALUES(2,1,2,1,NULL);
CREATE TABLE auto_tagging (
    id                        INTEGER PRIMARY KEY,
    name                      TEXT NOT NULL,
    remove_tags_automatically INTEGER NOT NULL DEFAULT 0,
    tags                      TEXT NOT NULL DEFAULT '[]',
    specifications            TEXT NOT NULL DEFAULT '[]'
);
CREATE TABLE commands (
    id          INTEGER PRIMARY KEY,
    name        TEXT NOT NULL,
    body        TEXT NOT NULL DEFAULT '{}',
    priority    INTEGER NOT NULL DEFAULT 0,
    status      INTEGER NOT NULL DEFAULT 0,
    result      INTEGER NOT NULL DEFAULT 0,
    queued_at   TEXT NOT NULL,
    started_at  TEXT,
    ended_at    TEXT,
    duration_ms INTEGER,
    exception   TEXT,
    trigger     INTEGER NOT NULL DEFAULT 0,
    message     TEXT
);
CREATE TABLE config (
    key   TEXT PRIMARY KEY,
    value TEXT NOT NULL
);
INSERT INTO "config" VALUES('plexclientidentifier','4d15d6ff-5fda-4615-b7d2-e19649080a13');
INSERT INTO "config" VALUES('rijndaelpassphrase','b493ae1a-adf4-43a6-8153-44c69580298c');
CREATE TABLE custom_filters (
    id      INTEGER PRIMARY KEY,
    type    TEXT NOT NULL,
    label   TEXT NOT NULL,
    filters TEXT NOT NULL DEFAULT '[]'
);
INSERT INTO "custom_filters" VALUES(1,'history','LimeTorrents','[{"key":"indexerIds","type":"equal","value":[22]}]');
INSERT INTO "custom_filters" VALUES(2,'indexerIndex','Usenet','[{"key":"protocol","type":"equal","value":["usenet"]}]');
CREATE TABLE custom_formats (
    id                    INTEGER PRIMARY KEY,
    name                  TEXT NOT NULL UNIQUE,
    include_when_renaming INTEGER NOT NULL DEFAULT 0,
    specifications        TEXT NOT NULL DEFAULT '[]'
);
CREATE TABLE delay_profiles (
    id                                  INTEGER PRIMARY KEY,
    enable_usenet                       INTEGER NOT NULL DEFAULT 1,
    enable_torrent                      INTEGER NOT NULL DEFAULT 1,
    preferred_protocol                  TEXT NOT NULL DEFAULT 'usenet',
    usenet_delay                        INTEGER NOT NULL DEFAULT 0,
    torrent_delay                       INTEGER NOT NULL DEFAULT 0,
    sort_order                          INTEGER NOT NULL,
    tags                                TEXT NOT NULL DEFAULT '[]',
    bypass_if_highest_quality           INTEGER NOT NULL DEFAULT 0,
    bypass_if_above_custom_format_score INTEGER NOT NULL DEFAULT 0,
    minimum_custom_format_score         INTEGER NOT NULL DEFAULT 0
);
CREATE TABLE history (
    id          INTEGER PRIMARY KEY,
    indexer_id  INTEGER NOT NULL,
    date        TEXT NOT NULL,
    data        TEXT NOT NULL DEFAULT '{}',
    event_type  INTEGER,
    download_id TEXT,
    successful  INTEGER NOT NULL
);
INSERT INTO "history" VALUES(357827,13,'2026-11-01T07:54:52.7244976Z','{"cached":"0","categories":"2000,2040,2030,2045,2070,2010,2060,2020","elapsedTime":"430","host":"radarr","limit":"100","offset":"0","query":"","queryResults":"29","queryType":"movie","source":"Radarr","url":"https://api.knaben.org/v1"}',3,NULL,1);
INSERT INTO "history" VALUES(357828,3,'2026-11-01T07:54:52.7620191Z','{"cached":"0","categories":"2000,2060,2050,2080,2010,2040,2020,2030,2045","elapsedTime":"329","host":"radarr","limit":"100","offset":"0","query":"","queryResults":"100","queryType":"search","source":"Radarr","url":"https://api.nzbplanet.net/api"}',3,NULL,1);
CREATE TABLE import_list_status (
    provider_id                      INTEGER PRIMARY KEY,
    last_info_sync                   TEXT,
    has_removed_item_since_last_clean INTEGER NOT NULL DEFAULT 0
);
CREATE TABLE indexer_definition_versions (
    id            INTEGER PRIMARY KEY,
    definition_id TEXT NOT NULL UNIQUE,
    file          TEXT NOT NULL UNIQUE,
    sha           TEXT,
    last_updated  TEXT
);
CREATE TABLE meta (
    key   TEXT PRIMARY KEY,
    value TEXT NOT NULL
);
INSERT INTO "meta" VALUES('sequence.indexer','33');
INSERT INTO "meta" VALUES('sequence.application','3');
CREATE TABLE provider_status (
    kind                       TEXT NOT NULL,
    provider_id                INTEGER NOT NULL,
    initial_failure            TEXT,
    most_recent_failure        TEXT,
    escalation_level           INTEGER NOT NULL DEFAULT 0,
    disabled_till              TEXT,
    last_rss_sync_release_info TEXT, cookies TEXT, cookies_expiration_date TEXT, solver_user_agents TEXT,
    PRIMARY KEY (kind, provider_id)
);
INSERT INTO "provider_status" VALUES('indexer',1,'2026-10-06T05:23:30Z','2026-10-06T05:23:30Z',0,NULL,NULL,'{}','2026-12-31T19:22:21.718612Z',NULL);
INSERT INTO "provider_status" VALUES('indexer',2,'2026-11-22T15:43:05Z','2026-11-22T15:43:05Z',0,NULL,NULL,'{}','2026-12-31T06:58:54.170867Z',NULL);
CREATE TABLE providers (
    kind            TEXT NOT NULL,
    id              INTEGER NOT NULL,
    name            TEXT NOT NULL,
    implementation  TEXT NOT NULL,
    config_contract TEXT NOT NULL,
    settings        TEXT NOT NULL DEFAULT '{}',
    tags            TEXT NOT NULL DEFAULT '[]',
    attributes      TEXT NOT NULL DEFAULT '{}',
    PRIMARY KEY (kind, id)
);
INSERT INTO "providers" VALUES('indexer',1,'NZBgeek','Newznab','NewznabSettings','{"apiKey":"fb936f49bdfe436178175b9080ce2be2","apiPath":"/api","baseSettings":{"limitsUnit":0},"baseUrl":"https://api.nzbgeek.info","capabilities":{"bookSearchParams":[],"categories":[{"id":1000,"name":"Console","subCategories":[]},{"id":1010,"name":"Console/NDS","subCategories":[]},{"id":1020,"name":"Console/PSP","subCategories":[]},{"id":1030,"name":"Console/Wii","subCategories":[]},{"id":1090,"name":"Console/Other","subCategories":[]},{"id":1040,"name":"Console/XBox","subCategories":[]},{"id":1050,"name":"Console/XBox 360","subCategories":[]},{"id":1060,"name":"Console/Wiiware","subCategories":[]},{"id":1070,"name":"Console/XBox 360 DLC","subCategories":[]},{"id":1080,"name":"Console/PS3","subCategories":[]},{"id":1140,"name":"Console/XBox One","subCategories":[]},{"id":1180,"name":"Console/PS4","subCategories":[]},{"id":1110,"name":"Console/3DS","subCategories":[]},{"id":101010,"name":"Console/NDS","subCategories":[]},{"id":101020,"name":"Console/PSP","subCategories":[]},{"id":101030,"name":"Console/Wii","subCategories":[]},{"id":101035,"name":"Console/Switch","subCategories":[]},{"id":101040,"name":"Console/Xbox","subCategories":[]},{"id":101050,"name":"Console/Xbox 360","subCategories":[]},{"id":101060,"name":"Console/WiiWare/VC","subCategories":[]},{"id":101070,"name":"Console/XBOX 360 DLC","subCategories":[]},{"id":101080,"name":"Console/PS3","subCategories":[]},{"id":101090,"name":"Console/Xbox One","subCategories":[]},{"id":101100,"name":"Console/PS4","subCategories":[]},{"id":101110,"name":"Console/NSW","subCategories":[]},{"id":101000,"name":"Console","subCategories":[]},{"id":2000,"name":"Movies","subCategories":[]},{"id":2010,"name":"Movies/Foreign","subCategories":[]},{"id":2020,"name":"Movies/Other","subCategories":[]},{"id":2030,"name":"Movies/SD","subCategories":[]},{"id":2040,"name":"Movies/HD","subCategories":[]},{"id":2045,"name":"Movies/UHD","subCategories":[]},{"id":2050,"name":"Movies/BluRay","subCategories":[]},{"id":2060,"name":"Movies/3D","subCategories":[]},{"id":102010,"name":"Movies/Foreign","subCategories":[]},{"id":102020,"name":"Movies/Other","subCategories":[]},{"id":102030,"name":"Movies/SD","subCategories":[]},{"id":102040,"name":"Movies/HD","subCategories":[]},{"id":102045,"name":"Movies/UHD","subCategories":[]},{"id":102050,"name":"Movies/BluRay","subCategories":[]},{"id":102060,"name":"Movies/3D","subCategories":[]},{"id":102000,"name":"Movies","subCategories":[]},{"id":3000,"name":"Audio","subCategories":[]},{"id":3010,"name":"Audio/MP3","subCategories":[]},{"id":3020,"name":"Audio/Video","subCategories":[]},{"id":3030,"name":"Audio/Audiobook","subCategories":[]},{"id":3040,"name":"Audio/Lossless","subCategories":[]},{"id":103010,"name":"Audio/MP3","subCategories":[]},{"id":103020,"name":"Audio/Video","subCategories":[]},{"id":103030,"name":"Audio/Audiobook","subCategories":[]},{"id":103040,"name":"Audio/Lossless","subCategories":[]},{"id":103000,"name":"Audio","subCategories":[]},{"id":4000,"name":"PC","subCategories":[]},{"id":4010,"name":"PC/0day","subCategories":[]},{"id":4020,"name":"PC/ISO","subCategories":[]},{"id":4030,"name":"PC/Mac","subCategories":[]},{"id":4040,"name":"PC/Mobile-Other","subCategories":[]},{"id":4050,"name":"PC/Games","subCategories":[]},{"id":4060,"name":"PC/Mobile-iOS","subCategories":[]},{"id":4070,"name":"PC/Mobile-Android","subCategories":[]},{"id":104010,"name":"PC/0day","subCategories":[]},{"id":104020,"name":"PC/ISO","subCategories":[]},{"id":104030,"name":"PC/Mac","subCategories":[]},{"id":104040,"name":"PC/Mobile-Other","subCategories":[]},{"id":104050,"name":"PC/Games","subCategories":[]},{"id":104060,"name":"PC/Mobile-iOS","subCategories":[]},{"id":104070,"name":"PC/Mobile-Android","subCategories":[]},{"id":104000,"name":"PC","subCategories":[]},{"id":5000,"name":"TV","subCategories":[]},{"id":5020,"name":"TV/Foreign","subCategories":[]},{"id":5030,"name":"TV/SD","subCategories":[]},{"id":5040,"name":"TV/HD","subCategories":[]},{"id":5045,"name":"TV/UHD","subCategories":[]},{"id":5050,"name":"TV/Other","subCategories":[]},{"id":5060,"name":"TV/Sport","subCategories":[]},{"id":5070,"name":"TV/Anime","subCategories":[]},{"id":5080,"name":"TV/Documentary","subCategories":[]},{"id":105020,"name":"TV/Foreign","subCategories":[]},{"id":105030,"name":"TV/SD","subCategories":[]},{"id":105040,"name":"TV/HD","subCategories":[]},{"id":105045,"name":"TV/UHD","subCategories":[]},{"id":105050,"name":"TV/Other","subCategories":[]},{"id":105060,"name":"TV/Sport","subCategories":[]},{"id":105070,"name":"TV/Anime","subCategories":[]},{"id":105080,"name":"TV/Documentary","subCategories":[]},{"id":105000,"name":"TV","subCategories":[]},{"id":6000,"name":"XXX","subCategories":[]},{"id":6010,"name":"XXX/DVD","subCategories":[]},{"id":6020,"name":"XXX/WMV","subCategories":[]},{"id":6030,"name":"XXX/XviD","subCategories":[]},{"id":6040,"name":"XXX/x264","subCategories":[]},{"id":6050,"name":"XXX/Pack","subCategories":[]},{"id":6060,"name":"XXX/ImageSet","subCategories":[]},{"id":6070,"name":"XXX/Other","subCategories":[]},{"id":106010,"name":"XXX/DVD","subCategories":[]},{"id":106020,"name":"XXX/WMV","subCategories":[]},{"id":106030,"name":"XXX/XviD","subCategories":[]},{"id":106040,"name":"XXX/x264","subCategories":[]},{"id":106050,"name":"XXX/Pack","subCategories":[]},{"id":106060,"name":"XXX/ImgSet","subCategories":[]},{"id":106070,"name":"XXX/Other","subCategories":[]},{"id":106000,"name":"XXX","subCategories":[]},{"id":7000,"name":"Books","subCategories":[]},{"id":7010,"name":"Books/Mags","subCategories":[]},{"id":7020,"name":"Books/EBook","subCategories":[]},{"id":7030,"name":"Books/Comics","subCategories":[]},{"id":107010,"name":"Books/Mags","subCategories":[]},{"id":107020,"name":"Books/Ebook","subCategories":[]},{"id":107030,"name":"Books/Comics","subCategories":[]},{"id":107000,"name":"Books","subCategories":[]},{"id":8000,"name":"Other","subCategories":[]},{"id":8010,"name":"Other/Misc","subCategories":[]},{"id":108010,"name":"Other/Misc","subCategories":[]},{"id":108000,"name":"Other","subCategories":[]}],"movieSearchParams":["q","imdbId","genre"],"musicSearchParams":["q"],"searchParams":["q"],"supportsRawSearch":false,"tvSearchParams":["q","rId","tvdbId","tvMazeId","season","ep"]},"vipExpiration":""}','[3,5,6]','{"added":"2026-02-28T16:17:34Z","appProfileId":1,"downloadClientId":0,"enable":true,"priority":10,"redirect":true}');
INSERT INTO "providers" VALUES('indexer',2,'NZBFinder','Newznab','NewznabSettings','{"apiKey":"80dc800c27d6882a23376ffff25d38a5","apiPath":"/api","baseSettings":{"grabLimit":3,"limitsUnit":0,"queryLimit":15},"baseUrl":"https://nzbfinder.ws","capabilities":{"bookSearchParams":["title","author"],"categories":[{"id":8000,"name":"Other","subCategories":[]},{"id":8010,"name":"Other/Misc","subCategories":[]},{"id":8020,"name":"Other/Hashed","subCategories":[]},{"id":100010,"name":"Other/Misc","subCategories":[]},{"id":100020,"name":"Other/Hashed","subCategories":[]},{"id":100001,"name":"Other","subCategories":[]},{"id":2000,"name":"Movies","subCategories":[]},{"id":2010,"name":"Movies/Foreign","subCategories":[]},{"id":2030,"name":"Movies/SD","subCategories":[]},{"id":2040,"name":"Movies/HD","subCategories":[]},{"id":2045,"name":"Movies/UHD","subCategories":[]},{"id":2060,"name":"Movies/3D","subCategories":[]},{"id":2050,"name":"Movies/BluRay","subCategories":[]},{"id":2070,"name":"Movies/DVD","subCategories":[]},{"id":2020,"name":"Movies/Other","subCategories":[]},{"id":102010,"name":"Movies/Foreign","subCategories":[]},{"id":102030,"name":"Movies/SD","subCategories":[]},{"id":102040,"name":"Movies/HD","subCategories":[]},{"id":102045,"name":"Movies/UHD","subCategories":[]},{"id":102050,"name":"Movies/3D","subCategories":[]},{"id":102060,"name":"Movies/BluRay","subCategories":[]},{"id":102070,"name":"Movies/DVD","subCategories":[]},{"id":102999,"name":"Movies/Other","subCategories":[]},{"id":102000,"name":"Movies","subCategories":[]},{"id":3000,"name":"Audio","subCategories":[]},{"id":3010,"name":"Audio/MP3","subCategories":[]},{"id":3020,"name":"Audio/Video","subCategories":[]},{"id":3030,"name":"Audio/Audiobook","subCategories":[]},{"id":3040,"name":"Audio/Lossless","subCategories":[]},{"id":3060,"name":"Audio/Foreign","subCategories":[]},{"id":3050,"name":"Audio/Other","subCategories":[]},{"id":103010,"name":"Audio/MP3","subCategories":[]},{"id":103020,"name":"Audio/Video","subCategories":[]},{"id":103030,"name":"Audio/Audiobook","subCategories":[]},{"id":103040,"name":"Audio/Lossless","subCategories":[]},{"id":103060,"name":"Audio/Foreign","subCategories":[]},{"id":103999,"name":"Audio/Other","subCategories":[]},{"id":103000,"name":"Audio","subCategories":[]},{"id":5000,"name":"TV","subCategories":[]},{"id":5020,"name":"TV/Foreign","subCategories":[]},{"id":5030,"name":"TV/SD","subCategories":[]},{"id":5040,"name":"TV/HD","subCategories":[]},{"id":5045,"name":"TV/UHD","subCategories":[]},{"id":5060,"name":"TV/Sport","subCategories":[]},{"id":5070,"name":"TV/Anime","subCategories":[]},{"id":5080,"name":"TV/Documentary","subCategories":[]},{"id":5050,"name":"TV/Other","subCategories":[]},{"id":105020,"name":"TV/Foreign","subCategories":[]},{"id":105030,"name":"TV/SD","subCategories":[]},{"id":105040,"name":"TV/HD","subCategories":[]},{"id":105045,"name":"TV/UHD","subCategories":[]},{"id":105060,"name":"TV/Sport","subCategories":[]},{"id":105070,"name":"TV/Anime","subCategories":[]},{"id":105080,"name":"TV/Documentary","subCategories":[]},{"id":105999,"name":"TV/Other","subCategories":[]},{"id":105000,"name":"TV","subCategories":[]},{"id":6000,"name":"XXX","subCategories":[]},{"id":6010,"name":"XXX/DVD","subCategories":[]},{"id":6080,"name":"XXX/SD","subCategories":[]},{"id":6040,"name":"XXX/x264","subCategories":[]},{"id":6045,"name":"XXX/UHD","subCategories":[]},{"id":6070,"name":"XXX/Other","subCategories":[]},{"id":6050,"name":"XXX/Pack","subCategories":[]},{"id":6060,"name":"XXX/ImageSet","subCategories":[]},{"id":106010,"name":"XXX/DVD","subCategories":[]},{"id":106030,"name":"XXX/SD","subCategories":[]},{"id":106040,"name":"XXX/HD","subCategories":[]},{"id":106045,"name":"XXX/UHD","subCategories":[]},{"id":106046,"name":"XXX/VR","subCategories":[]},{"id":106047,"name":"XXX/OnlyFans","subCategories":[]},{"id":106048,"name":"XXX/JAV","subCategories":[]},{"id":106050,"name":"XXX/Pack","subCategories":[]},{"id":106060,"name":"XXX/Imageset","subCategories":[]},{"id":106999,"name":"XXX/Other","subCategories":[]},{"id":106000,"name":"XXX","subCategories":[]},{"id":7000,"name":"Books","subCategories":[]},{"id":7010,"name":"Books/Mags","subCategories":[]},{"id":7020,"name":"Books/EBook","subCategories":[]},{"id":7030,"name":"Books/Comics","subCategories":[]},{"id":7040,"name":"Books/Technical","subCategories":[]},{"id":7060,"name":"Books/Foreign","subCategories":[]},{"id":7050,"name":"Books/Other","subCategories":[]},{"id":107010,"name":"Books/Magazines","subCategories":[]},{"id":107020,"name":"Books/Ebook","subCategories":[]},{"id":107030,"name":"Books/Comics","subCategories":[]},{"id":107040,"name":"Books/Technical","subCategories":[]},{"id":107060,"name":"Books/Foreign","subCategories":[]},{"id":107999,"name":"Books/Other","subCategories":[]},{"id":107000,"name":"Books","subCategories":[]}],"movieSearchParams":["q","imdbId","tmdbId","traktId"],"musicSearchParams":[],"searchParams":["q"],"supportsRawSearch":false,"tvSearchParams":["q","tvdbId","traktId","rId","tvMazeId","imdbId","tmdbId","season","ep"]},"vipExpiration":""}','[3,5,6]','{"added":"2026-02-28T16:19:48Z","appProfileId":2,"downloadClientId":0,"enable":true,"priority":40,"redirect":true}');
CREATE TABLE quality_definitions (
    id             INTEGER PRIMARY KEY,
    quality_id     INTEGER NOT NULL UNIQUE,
    title          TEXT NOT NULL,
    min_size       REAL,
    max_size       REAL,
    preferred_size REAL
);
CREATE TABLE quality_profiles (
    id                       INTEGER PRIMARY KEY,
    name                     TEXT NOT NULL UNIQUE,
    cutoff                   INTEGER NOT NULL,
    upgrade_allowed          INTEGER NOT NULL DEFAULT 0,
    items                    TEXT NOT NULL,
    format_items             TEXT NOT NULL DEFAULT '[]',
    min_format_score         INTEGER NOT NULL DEFAULT 0,
    cutoff_format_score      INTEGER NOT NULL DEFAULT 0,
    min_upgrade_format_score INTEGER NOT NULL DEFAULT 1
);
CREATE TABLE release_profiles (
    id         INTEGER PRIMARY KEY,
    name       TEXT,
    enabled    INTEGER NOT NULL DEFAULT 1,
    required   TEXT NOT NULL DEFAULT '[]',
    ignored    TEXT NOT NULL DEFAULT '[]',
    indexer_id INTEGER NOT NULL DEFAULT 0,
    tags       TEXT NOT NULL DEFAULT '[]'
);
CREATE TABLE remote_path_mappings (
    id          INTEGER PRIMARY KEY,
    host        TEXT NOT NULL,
    remote_path TEXT NOT NULL,
    local_path  TEXT NOT NULL
);
CREATE TABLE root_folders (
    id   INTEGER PRIMARY KEY,
    path TEXT NOT NULL UNIQUE
);
CREATE TABLE scheduled_tasks (
    id               INTEGER PRIMARY KEY,
    type_name        TEXT NOT NULL UNIQUE,
    interval_minutes INTEGER NOT NULL,
    last_execution   TEXT,
    last_start_time  TEXT
);
INSERT INTO "scheduled_tasks" VALUES(1,'NzbDrone.Core.Messaging.Commands.MessagingCleanupCommand',5,'2026-12-01T19:25:48.000000Z','2026-12-01T19:25:47.000000Z');
INSERT INTO "scheduled_tasks" VALUES(2,'NzbDrone.Core.Update.Commands.ApplicationUpdateCheckCommand',360,'2026-12-01T17:13:15.000000Z','2026-12-01T17:13:14.000000Z');
CREATE TABLE sequences (
    name  TEXT PRIMARY KEY,
    value INTEGER NOT NULL
);
INSERT INTO "sequences" VALUES('commands',62329);
INSERT INTO "sequences" VALUES('history',379754);
CREATE TABLE tags (
    id    INTEGER PRIMARY KEY,
    label TEXT NOT NULL UNIQUE
);
INSERT INTO "tags" VALUES(1,'flaresolverr');
INSERT INTO "tags" VALUES(3,'music');
CREATE TABLE update_history (
    id         INTEGER PRIMARY KEY AUTOINCREMENT,
    date       TEXT NOT NULL,
    version    TEXT NOT NULL,
    -- `UpdateHistoryEventType`: 1 Installed.
    event_type INTEGER NOT NULL
);
INSERT INTO "update_history" VALUES(1,'2026-12-30T09:12:16Z','0.1.0',1);
CREATE TABLE users (
    id         INTEGER PRIMARY KEY,
    identifier TEXT NOT NULL,
    username   TEXT NOT NULL,
    password   TEXT NOT NULL,
    salt       TEXT,
    iterations INTEGER
);
INSERT INTO "users" VALUES(2,'e39eb341-6385-4d17-b8a0-86f3afad87cb','unarr','FoI9kpX+1jmrWYLh7oXv7yw8YRGMVLPYxY+mycasbAY=','iVaPKX8UIljevv7AoDW4hw==',10000);
CREATE INDEX history_date ON history (date);
CREATE INDEX history_indexer ON history (indexer_id, date);
CREATE INDEX history_download_id ON history (download_id);
DELETE FROM "sqlite_sequence";
INSERT INTO "sqlite_sequence" VALUES('update_history',1);
COMMIT;
