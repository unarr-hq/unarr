PRAGMA foreign_keys = OFF;
PRAGMA user_version = 3;
BEGIN TRANSACTION;
CREATE TABLE alternative_titles (
    id                INTEGER PRIMARY KEY,
    movie_metadata_id INTEGER NOT NULL,
    title             TEXT NOT NULL,
    clean_title       TEXT,
    source_type       TEXT NOT NULL DEFAULT 'tmdb'
);
INSERT INTO "alternative_titles" VALUES(1,1,'Music Box:  It''s Never Over, Jeff Buckley','musicboxitsneveroverjeffbuckley','tmdb');
INSERT INTO "alternative_titles" VALUES(2,2,'女孩半夜不回家','女孩半夜不回家','tmdb');
CREATE TABLE auto_tagging (
    id                        INTEGER PRIMARY KEY,
    name                      TEXT NOT NULL,
    remove_tags_automatically INTEGER NOT NULL DEFAULT 0,
    tags                      TEXT NOT NULL DEFAULT '[]',
    specifications            TEXT NOT NULL DEFAULT '[]'
);
CREATE TABLE blocklist (
    id                 INTEGER PRIMARY KEY,
    movie_id           INTEGER NOT NULL,
    source_title       TEXT,
    quality_id         INTEGER NOT NULL DEFAULT 0,
    revision_version   INTEGER NOT NULL DEFAULT 1,
    revision_real      INTEGER NOT NULL DEFAULT 0,
    revision_is_repack INTEGER NOT NULL DEFAULT 0,
    date               TEXT NOT NULL,
    published_date     TEXT,
    size               INTEGER,
    protocol           TEXT NOT NULL DEFAULT 'unknown',
    indexer            TEXT,
    message            TEXT,
    torrent_info_hash  TEXT,
    languages          TEXT NOT NULL DEFAULT '[]',
    indexer_flags      INTEGER NOT NULL DEFAULT 0
);
INSERT INTO "blocklist" VALUES(1,62,'Looking.in.the.Mirror.2021.1080p.PCOK.WEB-DL.AAC.2.0.H.264-OnlyWeb',3,1,0,0,'2026-03-12T19:45:01Z','2026-03-12T18:34:13Z',4487891134,'usenet','Indexer','redacted',NULL,'[1]',0);
INSERT INTO "blocklist" VALUES(2,156,'Animal.Kingdom.2010.1080p.BluRay.DTS.x264-BMF',7,1,0,0,'2026-03-15T13:31:39Z','2022-07-10T08:45:38Z',11096107940,'usenet','Indexer','redacted',NULL,'[1]',0);
CREATE TABLE collections (
    id                   INTEGER PRIMARY KEY,
    tmdb_id              INTEGER NOT NULL UNIQUE,
    title                TEXT NOT NULL,
    sort_title           TEXT,
    clean_title          TEXT,
    overview             TEXT,
    images               TEXT NOT NULL DEFAULT '[]',
    monitored            INTEGER NOT NULL DEFAULT 0,
    quality_profile_id   INTEGER NOT NULL,
    root_folder_path     TEXT,
    minimum_availability TEXT NOT NULL DEFAULT 'released',
    search_on_add        INTEGER NOT NULL DEFAULT 0,
    tags                 TEXT NOT NULL DEFAULT '[]',
    added                TEXT,
    last_info_sync       TEXT
);
INSERT INTO "collections" VALUES(1,1434946,'Alien: Romulus Collection','alien romulus collection','alienromuluscollection','A series of films set in the Alien universe, overlapping chronologically with the events of the original series.','[{"coverType":"poster","remoteUrl":"https://image.tmdb.org/t/p/original/pJdItyeP5Ep5oYoqHlPpX4BEnPC.jpg"},{"coverType":"fanart","remoteUrl":"https://image.tmdb.org/t/p/original/nklXuO1cBEViut27TpChoKIzyI5.jpg"}]',0,4,'/movies','released',0,'[]','2026-03-07T09:12:19Z','2026-11-05T07:06:12Z');
INSERT INTO "collections" VALUES(2,2806,'American Pie Collection','american pie collection','americanpiecollection','American Pie is a series of sex comedy films. The first film in the series was released in 1999, by Universal Pictures, and became a worldwide pop culture phenomenon, cult following amongst young people. The second and third films were released at two-year intervals, whereas the fourth film was released in 2012. A spin-off film series titled American Pie Presents, which includes four direct-to-video films was released from 2005 to 2009. - Wikipedia','[{"coverType":"poster","remoteUrl":"https://image.tmdb.org/t/p/original/twY1eM88fu8CCGVtem5ItlrgeDA.jpg"},{"coverType":"fanart","remoteUrl":"https://image.tmdb.org/t/p/original/cshrhPYDGfyZz2EcN0HgFklaKdB.jpg"}]',0,4,'/movies','released',0,'[]','2026-03-07T09:12:23Z','2026-11-05T07:06:13Z');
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
INSERT INTO "config" VALUES('plexclientidentifier','b77809cf-c4e6-47e0-abcb-f1af24c5301b');
INSERT INTO "config" VALUES('rijndaelpassphrase','1d0a1f34-81be-4efb-9e6d-97b44a55c93b');
CREATE TABLE credits (
    id                INTEGER PRIMARY KEY,
    movie_metadata_id INTEGER NOT NULL,
    credit_tmdb_id    TEXT,
    person_tmdb_id    INTEGER NOT NULL DEFAULT 0,
    name              TEXT,
    images            TEXT NOT NULL DEFAULT '[]',
    character         TEXT,
    sort_order        INTEGER NOT NULL DEFAULT 0,
    job               TEXT,
    department        TEXT,
    -- 'cast' or 'crew'.
    type              TEXT NOT NULL
);
INSERT INTO "credits" VALUES(1,1,'689b651b965db5e8f55e3e9b',544962,'Jeff Buckley','[{"coverType":"headshot","remoteUrl":"https://image.tmdb.org/t/p/original/x6e3d61Ua0WREbufK2h089LWoCh.jpg"}]','Self (archive footage)',0,NULL,NULL,'cast');
INSERT INTO "credits" VALUES(2,1,'68780ca14d073c6d4e04e7a2',1592039,'Mary Guibert','[]','Self',1,NULL,NULL,'cast');
CREATE TABLE custom_filters (
    id      INTEGER PRIMARY KEY,
    type    TEXT NOT NULL,
    label   TEXT NOT NULL,
    filters TEXT NOT NULL DEFAULT '[]'
);
INSERT INTO "custom_filters" VALUES(1,'movieIndex','HD BR','[{"key":"qualityProfileId","type":"equal","value":[7]}]');
INSERT INTO "custom_filters" VALUES(2,'releases','Usenet','[{"key":"protocol","type":"equal","value":["usenet"]}]');
CREATE TABLE custom_formats (
    id                    INTEGER PRIMARY KEY,
    name                  TEXT NOT NULL UNIQUE,
    include_when_renaming INTEGER NOT NULL DEFAULT 0,
    specifications        TEXT NOT NULL DEFAULT '[]'
);
INSERT INTO "custom_formats" VALUES(1,'HD Bluray Tier 01',0,'[{"body":{"implementationName":"Source","infoLink":"https://wiki.servarr.com/radarr/settings#custom-formats-2","name":"BLURAY","negate":false,"order":5,"required":true,"value":9},"type":"SourceSpecification"},{"body":{"implementationName":"Quality Modifier","infoLink":"https://wiki.servarr.com/radarr/settings#custom-formats-2","name":"Not REMUX","negate":true,"order":7,"required":true,"value":5},"type":"QualityModifierSpecification"},{"body":{"implementationName":"Resolution","infoLink":"https://wiki.servarr.com/radarr/settings#custom-formats-2","name":"Not 2160p","negate":true,"order":6,"required":true,"value":2160},"type":"ResolutionSpecification"},{"body":{"implementationName":"Release Group","infoLink":"https://wiki.servarr.com/radarr/settings#custom-formats-2","name":"ATELiER","negate":false,"order":9,"required":false,"value":"^(ATELiER)$"},"type":"ReleaseGroupSpecification"},{"body":{"implementationName":"Release Group","infoLink":"https://wiki.servarr.com/radarr/settings#custom-formats-2","name":"BBQ","negate":false,"order":9,"required":false,"value":"^(BBQ)$"},"type":"ReleaseGroupSpecification"},{"body":{"implementationName":"Release Group","infoLink":"https://wiki.servarr.com/radarr/settings#custom-formats-2","name":"BMF","negate":false,"order":9,"required":false,"value":"^(BMF)$"},"type":"ReleaseGroupSpecification"},{"body":{"implementationName":"Release Group","infoLink":"https://wiki.servarr.com/radarr/settings#custom-formats-2","name":"c0kE","negate":false,"order":9,"required":false,"value":"^(c0kE)$"},"type":"ReleaseGroupSpecification"},{"body":{"implementationName":"Release Group","infoLink":"https://wiki.servarr.com/radarr/settings#custom-formats-2","name":"Chotab","negate":false,"order":9,"required":false,"value":"^(Chotab)$"},"type":"ReleaseGroupSpecification"},{"body":{"implementationName":"Release Group","infoLink":"https://wiki.servarr.com/radarr/settings#custom-formats-2","name":"CRiSC","negate":false,"order":9,"required":false,"value":"^(CRiSC)$"},"type":"ReleaseGroupSpecification"},{"body":{"implementationName":"Release Group","infoLink":"https://wiki.servarr.com/radarr/settings#custom-formats-2","name":"CtrlHD","negate":false,"order":9,"required":false,"value":"^(CtrlHD)$"},"type":"ReleaseGroupSpecification"},{"body":{"implementationName":"Release Group","infoLink":"https://wiki.servarr.com/radarr/settings#custom-formats-2","name":"D-Z0N3","negate":false,"order":9,"required":false,"value":"^(D-Z0N3)$"},"type":"ReleaseGroupSpecification"},{"body":{"implementationName":"Release Group","infoLink":"https://wiki.servarr.com/radarr/settings#custom-formats-2","name":"Dariush","negate":false,"order":9,"required":false,"value":"^(Dariush)$"},"type":"ReleaseGroupSpecification"},{"body":{"implementationName":"Release Group","infoLink":"https://wiki.servarr.com/radarr/settings#custom-formats-2","name":"decibeL","negate":false,"order":9,"required":false,"value":"^(decibeL)$"},"type":"ReleaseGroupSpecification"},{"body":{"implementationName":"Release Group","infoLink":"https://wiki.servarr.com/radarr/settings#custom-formats-2","name":"DON","negate":false,"order":9,"required":false,"value":"^(DON)$"},"type":"ReleaseGroupSpecification"},{"body":{"implementationName":"Release Group","infoLink":"https://wiki.servarr.com/radarr/settings#custom-formats-2","name":"EbP","negate":false,"order":9,"required":false,"value":"^(EbP)$"},"type":"ReleaseGroupSpecification"},{"body":{"implementationName":"Release Group","infoLink":"https://wiki.servarr.com/radarr/settings#custom-formats-2","name":"EDPH","negate":false,"order":9,"required":false,"value":"^(EDPH)$"},"type":"ReleaseGroupSpecification"},{"body":{"implementationName":"Release Group","infoLink":"https://wiki.servarr.com/radarr/settings#custom-formats-2","name":"Geek","negate":false,"order":9,"required":false,"value":"^(Geek)$"},"type":"ReleaseGroupSpecification"},{"body":{"implementationName":"Release Group","infoLink":"https://wiki.servarr.com/radarr/settings#custom-formats-2","name":"LolHD","negate":false,"order":9,"required":false,"value":"^(LolHD)$"},"type":"ReleaseGroupSpecification"},{"body":{"implementationName":"Release Group","infoLink":"https://wiki.servarr.com/radarr/settings#custom-formats-2","name":"NCmt","negate":false,"order":9,"required":false,"value":"^(NCmt)$"},"type":"ReleaseGroupSpecification"},{"body":{"implementationName":"Release Group","infoLink":"https://wiki.servarr.com/radarr/settings#custom-formats-2","name":"PTer","negate":false,"order":9,"required":false,"value":"^(PTer)$"},"type":"ReleaseGroupSpecification"},{"body":{"implementationName":"Release Group","infoLink":"https://wiki.servarr.com/radarr/settings#custom-formats-2","name":"TayTO","negate":false,"order":9,"required":false,"value":"^(TayTO)$"},"type":"ReleaseGroupSpecification"},{"body":{"implementationName":"Release Group","infoLink":"https://wiki.servarr.com/radarr/settings#custom-formats-2","name":"TDD","negate":false,"order":9,"required":false,"value":"^(TDD)$"},"type":"ReleaseGroupSpecification"},{"body":{"implementationName":"Release Group","infoLink":"https://wiki.servarr.com/radarr/settings#custom-formats-2","name":"TnP","negate":false,"order":9,"required":false,"value":"^(TnP)$"},"type":"ReleaseGroupSpecification"},{"body":{"implementationName":"Release Group","infoLink":"https://wiki.servarr.com/radarr/settings#custom-formats-2","name":"VietHD","negate":false,"order":9,"required":false,"value":"^(VietHD)$"},"type":"ReleaseGroupSpecification"},{"body":{"implementationName":"Release Group","infoLink":"https://wiki.servarr.com/radarr/settings#custom-formats-2","name":"ZQ","negate":false,"order":9,"required":false,"value":"^(ZQ)$"},"type":"ReleaseGroupSpecification"},{"body":{"implementationName":"Release Group","infoLink":"https://wiki.servarr.com/radarr/settings#custom-formats-2","name":"ZoroSenpai","negate":false,"order":9,"required":false,"value":"^(ZoroSenpai)$"},"type":"ReleaseGroupSpecification"}]');
INSERT INTO "custom_formats" VALUES(2,'HD Bluray Tier 02',0,'[{"body":{"implementationName":"Source","infoLink":"https://wiki.servarr.com/radarr/settings#custom-formats-2","name":"BLURAY","negate":false,"order":5,"required":true,"value":9},"type":"SourceSpecification"},{"body":{"implementationName":"Quality Modifier","infoLink":"https://wiki.servarr.com/radarr/settings#custom-formats-2","name":"Not REMUX","negate":true,"order":7,"required":true,"value":5},"type":"QualityModifierSpecification"},{"body":{"implementationName":"Resolution","infoLink":"https://wiki.servarr.com/radarr/settings#custom-formats-2","name":"Not 2160p","negate":true,"order":6,"required":true,"value":2160},"type":"ResolutionSpecification"},{"body":{"implementationName":"Release Group","infoLink":"https://wiki.servarr.com/radarr/settings#custom-formats-2","name":"EA","negate":false,"order":9,"required":false,"value":"^(EA)$"},"type":"ReleaseGroupSpecification"},{"body":{"implementationName":"Release Group","infoLink":"https://wiki.servarr.com/radarr/settings#custom-formats-2","name":"HiDt","negate":false,"order":9,"required":false,"value":"^(HiDt)$"},"type":"ReleaseGroupSpecification"},{"body":{"implementationName":"Release Group","infoLink":"https://wiki.servarr.com/radarr/settings#custom-formats-2","name":"HiSD","negate":false,"order":9,"required":false,"value":"^(HiSD)$"},"type":"ReleaseGroupSpecification"},{"body":{"implementationName":"Release Group","infoLink":"https://wiki.servarr.com/radarr/settings#custom-formats-2","name":"iFT","negate":false,"order":9,"required":false,"value":"^(iFT)$"},"type":"ReleaseGroupSpecification"},{"body":{"implementationName":"Release Group","infoLink":"https://wiki.servarr.com/radarr/settings#custom-formats-2","name":"NTb","negate":false,"order":9,"required":false,"value":"^(NTb)$"},"type":"ReleaseGroupSpecification"},{"body":{"implementationName":"Release Group","infoLink":"https://wiki.servarr.com/radarr/settings#custom-formats-2","name":"QOQ","negate":false,"order":9,"required":false,"value":"^(QOQ)$"},"type":"ReleaseGroupSpecification"},{"body":{"implementationName":"Release Group","infoLink":"https://wiki.servarr.com/radarr/settings#custom-formats-2","name":"SA89","negate":false,"order":9,"required":false,"value":"^(SA89)$"},"type":"ReleaseGroupSpecification"},{"body":{"implementationName":"Release Group","infoLink":"https://wiki.servarr.com/radarr/settings#custom-formats-2","name":"sbR","negate":false,"order":9,"required":false,"value":"^(sbR)$"},"type":"ReleaseGroupSpecification"}]');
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
INSERT INTO "delay_profiles" VALUES(1,1,1,'usenet',0,0,2147483647,'[]',1,0,0);
INSERT INTO "delay_profiles" VALUES(2,1,0,'usenet',0,0,1,'[3]',0,0,0);
CREATE TABLE download_history (
    id                 INTEGER PRIMARY KEY,
    event_type         TEXT NOT NULL,
    movie_id           INTEGER NOT NULL,
    download_id        TEXT NOT NULL,
    source_title       TEXT NOT NULL,
    date               TEXT NOT NULL,
    protocol           TEXT NOT NULL,
    indexer_id         INTEGER NOT NULL DEFAULT 0,
    download_client_id INTEGER NOT NULL DEFAULT 0,
    release            TEXT,
    data               TEXT NOT NULL DEFAULT '{}'
);
INSERT INTO "download_history" VALUES(1,'1',1,'d9c3f50de17282da46e7d44c2914a071','Its.Never.Over.Jeff.Buckley.2025.1080p.BluRay.REMUX.AVC.DTS-HD-MA.5.1-UnKn0wn','2026-03-05T22:38:59Z','usenet',1,1,'{"age":10,"ageHours":245.96783907305556,"ageMinutes":14758.070344591666,"commentUrl":"http://indexer.invalid/7f7ab1c151a4","downloadProtocol":"usenet","downloadUrl":"http://indexer.invalid/71b2b996860b","guid":"http://indexer.invalid/7f7ab1c151a4","imdbId":34966650,"indexer":"Indexer","indexerId":1,"indexerPriority":25,"infoUrl":"http://indexer.invalid/7f7ab1c151a4","languages":[],"publishDate":"2026-02-23T16:40:55Z","size":26672029000,"title":"Its.Never.Over.Jeff.Buckley.2025.1080p.BluRay.REMUX.AVC.DTS-HD-MA.5.1-UnKn0wn","tmdbId":0}','{"customFormatScore":"0","downloadClient":"NZBGet","downloadClientName":"Download client","indexer":"Indexer"}');
INSERT INTO "download_history" VALUES(2,'1',1,'bcc1eb53ed47afc8e70666bfd654c966','Its.Never.Over.Jeff.Buckley.2025.2160p.HMAX.WEB-DL.DD.5.1.H.265-playWEB','2026-03-05T22:40:25Z','usenet',1,1,'{"age":89,"ageHours":2156.585518855611,"ageMinutes":129395.13113143,"commentUrl":"http://indexer.invalid/61af05b119a9","downloadProtocol":"usenet","downloadUrl":"http://indexer.invalid/dc3b6b8af2bd","guid":"http://indexer.invalid/61af05b119a9","imdbId":34966650,"indexer":"Indexer","indexerId":1,"indexerPriority":25,"infoUrl":"http://indexer.invalid/61af05b119a9","languages":[{"id":1,"name":"English"}],"publishDate":"2025-12-06T02:05:18Z","size":12136892000,"title":"Its.Never.Over.Jeff.Buckley.2025.2160p.HMAX.WEB-DL.DD.5.1.H.265-playWEB","tmdbId":0}','{"customFormatScore":"0","downloadClient":"NZBGet","downloadClientName":"Download client","indexer":"Indexer"}');
CREATE TABLE extra_files (
    id            INTEGER PRIMARY KEY,
    -- 'subtitle', 'metadata' or 'other'; ids are unique within a kind, as
    -- the originals keep one table for each.
    kind          TEXT NOT NULL,
    source_id     INTEGER NOT NULL,
    movie_id      INTEGER NOT NULL,
    movie_file_id INTEGER,
    relative_path TEXT NOT NULL,
    extension     TEXT NOT NULL,
    added         TEXT,
    last_updated  TEXT,
    -- Subtitles only.
    language      INTEGER NOT NULL DEFAULT 0,
    language_tags TEXT NOT NULL DEFAULT '[]',
    title         TEXT,
    copy          INTEGER NOT NULL DEFAULT 0,
    -- Metadata files only.
    consumer      TEXT,
    metadata_type INTEGER,
    hash          TEXT
);
INSERT INTO "extra_files" VALUES(1,'subtitle',1,6,0,'Alien Romulus (2024) WEBRip-1080p.srt','.srt','2026-03-07T09:12:26Z','2026-03-07T09:12:26Z',0,'[]',NULL,0,NULL,NULL,NULL);
INSERT INTO "extra_files" VALUES(2,'subtitle',2,6,0,'Alien Romulus (2024) WEBRip-1080p.it.srt','.srt','2026-03-07T09:12:26Z','2026-03-07T09:12:26Z',5,'[]',NULL,0,NULL,NULL,NULL);
CREATE TABLE history (
    id                 INTEGER PRIMARY KEY,
    movie_id           INTEGER NOT NULL,
    source_title       TEXT,
    date               TEXT NOT NULL,
    event_type         TEXT NOT NULL,
    quality_id         INTEGER NOT NULL DEFAULT 0,
    revision_version   INTEGER NOT NULL DEFAULT 1,
    revision_real      INTEGER NOT NULL DEFAULT 0,
    revision_is_repack INTEGER NOT NULL DEFAULT 0,
    languages          TEXT NOT NULL DEFAULT '[]',
    data               TEXT NOT NULL DEFAULT '{}',
    download_id        TEXT
);
INSERT INTO "history" VALUES(1,1,'Its.Never.Over.Jeff.Buckley.2025.1080p.BluRay.REMUX.AVC.DTS-HD-MA.5.1-UnKn0wn','2026-03-05T22:38:59Z','grabbed',30,1,0,0,'[1]','{"age":"10","ageHours":"245.96781416297222","ageMinutes":"14758.068850553333","customFormatScore":"0","downloadClient":"NZBGet","downloadClientName":"Download client","downloadUrl":"http://indexer.invalid/71b2b996860b","guid":"http://indexer.invalid/7f7ab1c151a4","imdbId":"34966650","indexer":"Indexer","indexerFlags":"0","indexerId":"1","movieMatchType":"Id","nzbInfoUrl":"http://indexer.invalid/7f7ab1c151a4","protocol":"1","publishedDate":"2026-02-23T16:40:55Z","releaseGroup":"UnKn0wn","releaseSource":"Search","size":"26672029000","tmdbId":"0"}','d9c3f50de17282da46e7d44c2914a071');
INSERT INTO "history" VALUES(2,1,'Its.Never.Over.Jeff.Buckley.2025.2160p.HMAX.WEB-DL.DD.5.1.H.265-playWEB','2026-03-05T22:40:25Z','grabbed',18,1,0,0,'[1]','{"age":"89","ageHours":"2156.5855140221665","ageMinutes":"129395.13084147","customFormatScore":"0","downloadClient":"NZBGet","downloadClientName":"Download client","downloadUrl":"http://indexer.invalid/dc3b6b8af2bd","guid":"http://indexer.invalid/61af05b119a9","imdbId":"34966650","indexer":"Indexer","indexerFlags":"0","indexerId":"1","movieMatchType":"Id","nzbInfoUrl":"http://indexer.invalid/61af05b119a9","protocol":"1","publishedDate":"2025-12-06T02:05:18Z","releaseGroup":"playWEB","releaseSource":"InteractiveSearch","size":"12136892000","tmdbId":"0"}','bcc1eb53ed47afc8e70666bfd654c966');
CREATE TABLE import_exclusions (
    id          INTEGER PRIMARY KEY,
    tmdb_id     INTEGER NOT NULL,
    movie_title TEXT,
    movie_year  INTEGER NOT NULL DEFAULT 0
);
INSERT INTO "import_exclusions" VALUES(1,595280,'Fever Dream',2021);
INSERT INTO "import_exclusions" VALUES(2,630240,'Titane',2021);
CREATE TABLE import_list_movies (
    id                INTEGER PRIMARY KEY,
    import_list_id    INTEGER NOT NULL,
    movie_metadata_id INTEGER NOT NULL
);
INSERT INTO "import_list_movies" VALUES(1,1,109);
INSERT INTO "import_list_movies" VALUES(2,1,53);
CREATE TABLE import_list_status (
    provider_id                      INTEGER PRIMARY KEY,
    last_info_sync                   TEXT,
    has_removed_item_since_last_clean INTEGER NOT NULL DEFAULT 0
);
CREATE TABLE meta (
    key   TEXT PRIMARY KEY,
    value TEXT NOT NULL
);
INSERT INTO "meta" VALUES('sequence.indexer','19');
INSERT INTO "meta" VALUES('sequence.downloadClient','3');
CREATE TABLE movie_files (
    id                 INTEGER PRIMARY KEY,
    movie_id           INTEGER NOT NULL,
    relative_path      TEXT NOT NULL,
    original_file_path TEXT,
    size               INTEGER NOT NULL DEFAULT 0,
    date_added         TEXT NOT NULL,
    scene_name         TEXT,
    release_group      TEXT,
    edition            TEXT,
    quality_id         INTEGER NOT NULL DEFAULT 0,
    revision_version   INTEGER NOT NULL DEFAULT 1,
    revision_real      INTEGER NOT NULL DEFAULT 0,
    revision_is_repack INTEGER NOT NULL DEFAULT 0,
    languages          TEXT NOT NULL DEFAULT '[]',
    media_info         TEXT,
    indexer_flags      INTEGER NOT NULL DEFAULT 0
);
INSERT INTO "movie_files" VALUES(1,1,'Its.Never.Over.Jeff.Buckley.2025.2160p.HMAX.WEB-DL.DD.5.1.H.265-playWEB.mkv','Its.Never.Over.Jeff.Buckley.2025.2160p.HMAX.WEB-DL.DD.5.1.H.265-playWEB/Its.Never.Over.Jeff.Buckley.2025.2160p.HMAX.WEB-DL.DD+5.1.H.265-playWEB.mkv',9795855896,'2026-03-05T22:44:42Z','Its.Never.Over.Jeff.Buckley.2025.2160p.HMAX.WEB-DL.DD.5.1.H.265-playWEB','playWEB','',18,1,0,0,'[1]','{"audioStreamCount":1,"containerFormat":"matroska,webm","height":2160,"runTime":"01:47:06.7200000","scanType":"Progressive","schemaRevision":14,"videoBitDepth":10,"videoBitrate":11935628,"videoCodecID":"[0][0][0][0]","videoColourPrimaries":"bt709","videoFormat":"hevc","videoFps":23.976023976023978,"videoHdrFormat":"none","videoMultiViewCount":1,"videoProfile":"Main 10","videoTransferCharacteristics":"bt709","width":3840,"audioStreams":[{"language":"eng","format":"eac3","codecId":"[0][0][0][0]","profile":null,"bitrate":256000,"channels":6,"channelPositions":"5.1(side)"}],"subtitleStreams":[{"language":"eng"},{"language":"eng"}]}',0);
INSERT INTO "movie_files" VALUES(2,2,'A Girl Walks Home Alone at Night (2014) Bluray-1080p.mkv',NULL,2800571392,'2026-03-07T09:12:16Z',NULL,NULL,'',7,1,0,0,'[5,33]','{"audioStreamCount":2,"containerFormat":"matroska,webm","height":804,"runTime":"01:40:41.5680000","scanType":"Progressive","schemaRevision":14,"videoBitDepth":8,"videoBitrate":0,"videoCodecID":"x264","videoColourPrimaries":"bt709","videoFormat":"h264","videoFps":23.976023976023978,"videoHdrFormat":"none","videoMultiViewCount":1,"videoProfile":"Main","videoTransferCharacteristics":"bt709","width":1920,"audioStreams":[{"language":"ita","format":"ac3","codecId":"[0][0][0][0]","profile":null,"bitrate":448000,"channels":6,"channelPositions":"5.1(side)"},{"language":"per"}],"subtitleStreams":[]}',0);
CREATE TABLE movie_metadata (
    id                   INTEGER PRIMARY KEY,
    tmdb_id              INTEGER NOT NULL UNIQUE,
    imdb_id              TEXT,
    title                TEXT NOT NULL,
    sort_title           TEXT,
    clean_title          TEXT,
    original_title       TEXT,
    clean_original_title TEXT,
    original_language_id INTEGER NOT NULL DEFAULT 1,
    status               TEXT NOT NULL,
    overview             TEXT,
    images               TEXT NOT NULL DEFAULT '[]',
    genres               TEXT NOT NULL DEFAULT '[]',
    keywords             TEXT NOT NULL DEFAULT '[]',
    ratings              TEXT NOT NULL DEFAULT '{}',
    recommendations      TEXT NOT NULL DEFAULT '[]',
    runtime              INTEGER NOT NULL DEFAULT 0,
    in_cinemas           TEXT,
    physical_release     TEXT,
    digital_release      TEXT,
    year                 INTEGER NOT NULL DEFAULT 0,
    secondary_year       INTEGER,
    certification        TEXT,
    youtube_trailer_id   TEXT,
    studio               TEXT,
    website              TEXT,
    popularity           REAL NOT NULL DEFAULT 0,
    collection_tmdb_id   INTEGER NOT NULL DEFAULT 0,
    collection_title     TEXT,
    last_info_sync       TEXT
);
INSERT INTO "movie_metadata" VALUES(1,1400381,'tt34966650','It''s Never Over, Jeff Buckley','its never over jeff buckley','itsneveroverjeffbuckley','It''s Never Over, Jeff Buckley','itsneveroverjeffbuckley',1,'released','Rising musician Jeff Buckley had only released one album when he died suddenly in 1997. Now, never-before-seen footage, exclusive voice messages, and accounts from those closest to him offer a portrait of the captivating singer.','[{"coverType":"poster","remoteUrl":"https://image.tmdb.org/t/p/original/rrKe8bC6UKFKvfZHvbwA9Bq5hkR.jpg"},{"coverType":"fanart","remoteUrl":"https://image.tmdb.org/t/p/original/rU0P9XGl2thKlC7BbOdGc1mQFQ7.jpg"}]','["Documentary","Music"]','["documentary","jeff buckley","singer"]','{"imdb":{"type":"user","value":7.6,"votes":3496},"metacritic":{"type":"user","value":72,"votes":0},"rottenTomatoes":{"type":"user","value":99,"votes":0},"tmdb":{"type":"user","value":7.729,"votes":48},"trakt":{"type":"user","value":7.87234,"votes":188}}','[1642859,1226841,13963,879805,1076708,1461714,936643,653567,957457,159014]',106,'2025-08-08T00:00:00Z',NULL,'2025-08-25T00:00:00Z',2025,NULL,'NR','DRrcgLRX8Qc','Disarming Films','https://www.magpictures.com/jeffbuckley',1.406000018119812,0,NULL,'2026-01-01T00:00:00Z');
INSERT INTO "movie_metadata" VALUES(2,252171,'tt2326554','A Girl Walks Home Alone at Night','girl walks home alone at night','agirlwalkshomealoneatnight','A Girl Walks Home Alone at Night','agirlwalkshomealoneatnight',33,'released','In the Iranian ghost-town Bad City, a place that reeks of death and loneliness, the townspeople are unaware they are being stalked by a lonesome vampire.','[{"coverType":"poster","remoteUrl":"https://image.tmdb.org/t/p/original/cd2rCE1nun7CESjBI8PGNEof1tb.jpg"},{"coverType":"fanart","remoteUrl":"https://image.tmdb.org/t/p/original/5mUTmmBFbsXlJE66XOumJSzYK7M.jpg"}]','["Horror","Romance"]','["black and white","critical","depressing","drugs","loneliness","powerful","prostitution","vampire","vampiress (female vampire)","woman director"]','{"imdb":{"type":"user","value":6.9,"votes":41939},"metacritic":{"type":"user","value":81,"votes":0},"rottenTomatoes":{"type":"user","value":96,"votes":0},"tmdb":{"type":"user","value":6.8,"votes":999},"trakt":{"type":"user","value":7.02713,"votes":1585}}','[913290,764,1029281,285923,9871,28260,460885,10351,1426297,354251]',101,'2015-01-14T00:00:00Z','2015-07-27T00:00:00Z','2014-10-23T00:00:00Z',2014,NULL,NULL,'2zyGQuEkDT8','Black Light District','https://www.kinolorber.com/film/view/id/1833',3.0357000827789307,0,NULL,'2026-01-01T00:00:00Z');
CREATE TABLE movie_translations (
    id                INTEGER PRIMARY KEY,
    movie_metadata_id INTEGER NOT NULL,
    language_id       INTEGER NOT NULL,
    title             TEXT,
    clean_title       TEXT,
    overview          TEXT
);
INSERT INTO "movie_translations" VALUES(1,1,1,'It''s Never Over, Jeff Buckley','itsneveroverjeffbuckley','Rising musician Jeff Buckley had only released one album when he died suddenly in 1997. Now, never-before-seen footage, exclusive voice messages, and accounts from those closest to him offer a portrait of the captivating singer.');
INSERT INTO "movie_translations" VALUES(2,1,5,'It''s Never Over, Jeff Buckley','itsneveroverjeffbuckley','Un solo album, il primo (Grace, 1994), è bastato perché Jeff Buckley, figlio del grande Tim Buckley (1947-1975), entrasse nella storia della musica, prima della tragica morte nelle acque di un affluente del Mississippi a trent’anni, nel 1997. Il documentario di Amy Berg ne ricostruisce la vita e l’itinerario artistico nel contesto culturale della New York degli anni Ottanta e Novanta, grazie a materiali inediti e testimonianze di familiari e di altri artisti come Ben Harper e Aimee Mann. Brad Pitt, che in passato avrebbe voluto interpretare Buckley in un biopic, è il produttore esecutivo.');
CREATE TABLE movies (
    id                   INTEGER PRIMARY KEY,
    movie_metadata_id    INTEGER NOT NULL UNIQUE REFERENCES movie_metadata(id),
    path                 TEXT NOT NULL,
    monitored            INTEGER NOT NULL DEFAULT 1,
    quality_profile_id   INTEGER NOT NULL,
    minimum_availability TEXT NOT NULL DEFAULT 'released',
    movie_file_id        INTEGER NOT NULL DEFAULT 0,
    tags                 TEXT NOT NULL DEFAULT '[]',
    added                TEXT,
    add_options          TEXT,
    last_search_time     TEXT
);
INSERT INTO "movies" VALUES(1,1,'/movies/It''s Never Over, Jeff Buckley (2025)',1,11,'released',1,'[1]','2026-03-05T22:38:47Z',NULL,'2026-03-05T22:40:07Z');
INSERT INTO "movies" VALUES(2,2,'/movies/A Girl Walks Home Alone at Night (2014)',0,11,'released',2,'[]','2026-03-07T09:12:06Z',NULL,NULL);
CREATE TABLE naming_config (
    id                         INTEGER PRIMARY KEY CHECK (id = 1),
    rename_movies              INTEGER NOT NULL DEFAULT 0,
    replace_illegal_characters INTEGER NOT NULL DEFAULT 1,
    colon_replacement_format   INTEGER NOT NULL DEFAULT 0,
    standard_movie_format      TEXT NOT NULL,
    movie_folder_format        TEXT NOT NULL
);
INSERT INTO "naming_config" VALUES(1,1,1,4,'{Movie CleanTitle} {(Release Year)} {tmdb-{TmdbId}} - {edition-{Edition Tags}} {[MediaInfo 3D]}{[Custom Formats]}{[Quality Full]}{[Mediainfo AudioCodec}{ Mediainfo AudioChannels]}{[MediaInfo VideoDynamicRangeType]}{[Mediainfo VideoCodec]}{-Release Group}','{Movie CleanTitle} ({Release Year}) {tmdb-{TmdbId}}');
CREATE TABLE pending_releases (
    id          INTEGER PRIMARY KEY,
    movie_id    INTEGER NOT NULL,
    title       TEXT NOT NULL,
    added       TEXT NOT NULL,
    release     TEXT NOT NULL,
    parsed_info TEXT,
    reason      INTEGER NOT NULL DEFAULT 0,
    additional_info TEXT
);
CREATE TABLE provider_status (
    kind                       TEXT NOT NULL,
    provider_id                INTEGER NOT NULL,
    initial_failure            TEXT,
    most_recent_failure        TEXT,
    escalation_level           INTEGER NOT NULL DEFAULT 0,
    disabled_till              TEXT,
    last_rss_sync_release_info TEXT,
    PRIMARY KEY (kind, provider_id)
);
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
INSERT INTO "providers" VALUES('indexer',1,'Newznab 1','Newznab','NewznabSettings','{"apiKey":"redacted","apiPath":"/downloads/api","baseUrl":"http://newznab.invalid/","categories":[2000,2010,2020,2030,2040,2045,2050,2060],"failDownloads":[],"multiLanguages":[],"removeYear":false}','[]','{"downloadClientId":1,"enableAutomaticSearch":true,"enableInteractiveSearch":true,"enableRss":true,"priority":15}');
INSERT INTO "providers" VALUES('indexer',2,'Newznab 2','Newznab','NewznabSettings','{"apiKey":"redacted","apiPath":"/downloads/api","baseUrl":"http://newznab.invalid/","categories":[2000,2010,2030,2040,2045,2060,2050,2070,2020],"failDownloads":[],"multiLanguages":[],"removeYear":false}','[]','{"downloadClientId":1,"enableAutomaticSearch":true,"enableInteractiveSearch":true,"enableRss":false,"priority":30}');
CREATE TABLE quality_definitions (
    id             INTEGER PRIMARY KEY,
    quality_id     INTEGER NOT NULL UNIQUE,
    title          TEXT NOT NULL,
    min_size       REAL,
    max_size       REAL,
    preferred_size REAL
);
INSERT INTO "quality_definitions" VALUES(1,0,'Unknown',0.0,100.0,95.0);
INSERT INTO "quality_definitions" VALUES(2,24,'WORKPRINT',0.0,100.0,95.0);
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
, language INTEGER NOT NULL DEFAULT -1);
INSERT INTO "quality_profiles" VALUES(1,'Any',1002,1,'[{"quality":0,"items":[],"allowed":false},{"quality":24,"items":[],"allowed":false},{"quality":25,"items":[],"allowed":false},{"quality":26,"items":[],"allowed":false},{"quality":27,"items":[],"allowed":false},{"quality":29,"items":[],"allowed":false},{"quality":28,"items":[],"allowed":false},{"quality":1,"items":[],"allowed":false},{"quality":2,"items":[],"allowed":false},{"quality":23,"items":[],"allowed":false},{"id":1000,"name":"WEB 480p","items":[{"quality":8,"items":[],"allowed":false},{"quality":12,"items":[],"allowed":false}],"allowed":false},{"quality":20,"items":[],"allowed":false},{"quality":21,"items":[],"allowed":false},{"quality":22,"items":[],"allowed":false},{"quality":10,"items":[],"allowed":false},{"quality":4,"items":[],"allowed":true},{"quality":6,"items":[],"allowed":true},{"id":1001,"name":"WEB 720p","items":[{"quality":14,"items":[],"allowed":true},{"quality":5,"items":[],"allowed":true}],"allowed":true},{"quality":9,"items":[],"allowed":true},{"quality":7,"items":[],"allowed":true},{"quality":30,"items":[],"allowed":true},{"id":1002,"name":"WEB 1080p","items":[{"quality":15,"items":[],"allowed":true},{"quality":3,"items":[],"allowed":true}],"allowed":true},{"quality":16,"items":[],"allowed":true},{"quality":19,"items":[],"allowed":true},{"quality":31,"items":[],"allowed":true},{"id":1003,"name":"WEB 2160p","items":[{"quality":17,"items":[],"allowed":true},{"quality":18,"items":[],"allowed":true}],"allowed":true}]','[{"format":62,"score":0},{"format":61,"score":0},{"format":60,"score":0},{"format":59,"score":0},{"format":58,"score":0},{"format":57,"score":2000},{"format":56,"score":0},{"format":55,"score":0},{"format":54,"score":0},{"format":53,"score":0},{"format":52,"score":0},{"format":51,"score":0},{"format":50,"score":0},{"format":49,"score":0},{"format":48,"score":0},{"format":47,"score":0},{"format":46,"score":0},{"format":45,"score":0},{"format":44,"score":0},{"format":43,"score":0},{"format":42,"score":0},{"format":41,"score":0},{"format":40,"score":0},{"format":39,"score":0},{"format":38,"score":0},{"format":37,"score":0},{"format":36,"score":0},{"format":35,"score":0},{"format":34,"score":0},{"format":33,"score":0},{"format":32,"score":0},{"format":31,"score":0},{"format":30,"score":0},{"format":29,"score":0},{"format":28,"score":0},{"format":27,"score":0},{"format":26,"score":0},{"format":25,"score":0},{"format":24,"score":0},{"format":23,"score":0},{"format":22,"score":0},{"format":21,"score":0},{"format":20,"score":0},{"format":19,"score":0},{"format":18,"score":0},{"format":17,"score":0},{"format":16,"score":0},{"format":15,"score":0},{"format":14,"score":0},{"format":13,"score":0},{"format":12,"score":0},{"format":11,"score":0},{"format":10,"score":0},{"format":9,"score":0},{"format":8,"score":0},{"format":7,"score":0},{"format":6,"score":0},{"format":5,"score":0},{"format":4,"score":0},{"format":3,"score":0},{"format":2,"score":0},{"format":1,"score":0}]',0,0,1,-2);
INSERT INTO "quality_profiles" VALUES(2,'SD',20,0,'[{"quality":0,"items":[],"allowed":false},{"quality":24,"items":[],"allowed":true},{"quality":25,"items":[],"allowed":true},{"quality":26,"items":[],"allowed":true},{"quality":27,"items":[],"allowed":true},{"quality":29,"items":[],"allowed":true},{"quality":28,"items":[],"allowed":true},{"quality":1,"items":[],"allowed":true},{"quality":2,"items":[],"allowed":true},{"quality":23,"items":[],"allowed":false},{"id":1000,"name":"WEB 480p","items":[{"quality":8,"items":[],"allowed":true},{"quality":12,"items":[],"allowed":true}],"allowed":true},{"quality":20,"items":[],"allowed":true},{"quality":21,"items":[],"allowed":true},{"quality":4,"items":[],"allowed":false},{"id":1001,"name":"WEB 720p","items":[{"quality":5,"items":[],"allowed":false},{"quality":14,"items":[],"allowed":false}],"allowed":false},{"quality":6,"items":[],"allowed":false},{"quality":9,"items":[],"allowed":false},{"id":1002,"name":"WEB 1080p","items":[{"quality":3,"items":[],"allowed":false},{"quality":15,"items":[],"allowed":false}],"allowed":false},{"quality":7,"items":[],"allowed":false},{"quality":30,"items":[],"allowed":false},{"quality":16,"items":[],"allowed":false},{"id":1003,"name":"WEB 2160p","items":[{"quality":18,"items":[],"allowed":false},{"quality":17,"items":[],"allowed":false}],"allowed":false},{"quality":19,"items":[],"allowed":false},{"quality":31,"items":[],"allowed":false},{"quality":22,"items":[],"allowed":false},{"quality":10,"items":[],"allowed":false}]','[{"format":62,"score":0},{"format":61,"score":0},{"format":60,"score":0},{"format":59,"score":0},{"format":58,"score":0},{"format":57,"score":0},{"format":56,"score":0},{"format":55,"score":0},{"format":54,"score":0},{"format":53,"score":0},{"format":52,"score":0},{"format":51,"score":0},{"format":50,"score":0},{"format":49,"score":0},{"format":48,"score":0},{"format":47,"score":0},{"format":46,"score":0},{"format":45,"score":0},{"format":44,"score":0},{"format":43,"score":0},{"format":42,"score":0},{"format":41,"score":0},{"format":40,"score":0},{"format":39,"score":0},{"format":38,"score":0},{"format":37,"score":0},{"format":36,"score":0},{"format":35,"score":0},{"format":34,"score":0},{"format":33,"score":0},{"format":32,"score":0},{"format":31,"score":0},{"format":30,"score":0},{"format":29,"score":0},{"format":28,"score":0},{"format":27,"score":0},{"format":26,"score":0},{"format":25,"score":0},{"format":24,"score":0},{"format":23,"score":0},{"format":22,"score":0},{"format":21,"score":0},{"format":20,"score":0},{"format":19,"score":0},{"format":18,"score":0},{"format":17,"score":0},{"format":16,"score":0},{"format":15,"score":0},{"format":14,"score":0},{"format":13,"score":0},{"format":12,"score":0},{"format":11,"score":0},{"format":10,"score":0},{"format":9,"score":0},{"format":8,"score":0},{"format":7,"score":0},{"format":6,"score":0},{"format":5,"score":0},{"format":4,"score":0},{"format":3,"score":0},{"format":2,"score":0},{"format":1,"score":0}]',0,0,1,-2);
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
INSERT INTO "root_folders" VALUES(1,'/movies');
CREATE TABLE scheduled_tasks (
    id               INTEGER PRIMARY KEY,
    type_name        TEXT NOT NULL UNIQUE,
    interval_minutes INTEGER NOT NULL,
    last_execution   TEXT,
    last_start_time  TEXT
);
INSERT INTO "scheduled_tasks" VALUES(1,'NzbDrone.Core.Messaging.Commands.MessagingCleanupCommand',5,'2026-11-11T12:06:43.000000Z','2026-11-11T12:06:43.000000Z');
INSERT INTO "scheduled_tasks" VALUES(2,'NzbDrone.Core.Update.Commands.ApplicationCheckUpdateCommand',360,'2026-11-11T11:13:09.000000Z','2026-11-11T11:13:09.000000Z');
CREATE TABLE sequences (
    name  TEXT PRIMARY KEY,
    value INTEGER NOT NULL
);
INSERT INTO "sequences" VALUES('movies',327);
INSERT INTO "sequences" VALUES('movie_metadata',518);
CREATE TABLE tags (
    id    INTEGER PRIMARY KEY,
    label TEXT NOT NULL UNIQUE
);
INSERT INTO "tags" VALUES(1,'ita');
INSERT INTO "tags" VALUES(3,'usenet-only');
CREATE TABLE update_history (
    id         INTEGER PRIMARY KEY AUTOINCREMENT,
    date       TEXT NOT NULL,
    version    TEXT NOT NULL,
    -- `UpdateHistoryEventType`: 1 Installed.
    event_type INTEGER NOT NULL
);
INSERT INTO "update_history" VALUES(1,'2026-12-30T09:12:15Z','0.1.0',1);
CREATE TABLE users (
    id         INTEGER PRIMARY KEY,
    identifier TEXT NOT NULL,
    username   TEXT NOT NULL,
    password   TEXT NOT NULL,
    salt       TEXT,
    iterations INTEGER
);
INSERT INTO "users" VALUES(2,'3222c9c1-3e1b-4e9a-aca2-1660c2b1b953','unarr','vpm0pzNQQ7u2LLK74gSs0drVR8CSDWLyjdxo8qvEL9k=','1xt0UuPd4Yd4zmOKm4RvKw==',10000);
CREATE INDEX movie_metadata_collection ON movie_metadata(collection_tmdb_id);
CREATE INDEX movie_files_movie ON movie_files(movie_id);
CREATE INDEX alternative_titles_metadata ON alternative_titles(movie_metadata_id);
CREATE INDEX movie_translations_metadata ON movie_translations(movie_metadata_id, language_id);
CREATE INDEX credits_metadata ON credits(movie_metadata_id);
CREATE INDEX history_date ON history(date);
CREATE INDEX history_movie ON history(movie_id);
CREATE INDEX history_download_id ON history(download_id);
CREATE INDEX download_history_download_id ON download_history(download_id);
CREATE INDEX extra_files_movie ON extra_files(movie_id);
DELETE FROM "sqlite_sequence";
INSERT INTO "sqlite_sequence" VALUES('update_history',1);
COMMIT;
