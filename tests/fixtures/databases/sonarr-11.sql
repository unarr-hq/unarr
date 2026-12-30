PRAGMA foreign_keys = OFF;
PRAGMA user_version = 11;
BEGIN TRANSACTION;
CREATE TABLE auto_tagging (
    id                        INTEGER PRIMARY KEY,
    name                      TEXT NOT NULL,
    remove_tags_automatically INTEGER NOT NULL DEFAULT 0,
    tags                      TEXT NOT NULL DEFAULT '[]',
    specifications            TEXT NOT NULL DEFAULT '[]'
);
CREATE TABLE blocklist (
    id                 INTEGER PRIMARY KEY,
    series_id          INTEGER NOT NULL,
    episode_ids        TEXT NOT NULL DEFAULT '[]',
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
    indexer_flags      INTEGER NOT NULL DEFAULT 0,
    release_type       TEXT NOT NULL DEFAULT 'unknown'
);
INSERT INTO "blocklist" VALUES(1,1,'[8]','The.Pitt.S01E08.200.P.M.1080p.REPACK.MAX.WEB-DL.DDP5.1.x264-NTb',3,2,0,1,'2026-03-06T07:48:43Z','2025-02-21T03:15:52Z',1312139000,'usenet','Indexer','redacted',NULL,'[1]',0,'singleEpisode');
INSERT INTO "blocklist" VALUES(2,1,'[2]','The.Pitt.2025.S01E02.8.00.A.M.1080p.HMAX.WEB-DL.MULTi.DDP5.1.H.265-DUSKLiGHT',3,1,0,0,'2026-03-06T07:48:51Z','2026-03-01T22:31:03Z',2835712000,'usenet','Indexer','redacted',NULL,'[1]',0,'singleEpisode');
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
INSERT INTO "config" VALUES('enablecompleteddownloadhandling','True');
INSERT INTO "config" VALUES('plexclientidentifier','06379e6c-b6a8-4dab-9ca2-d3c11680a12b');
CREATE TABLE custom_filters (
    id      INTEGER PRIMARY KEY,
    type    TEXT NOT NULL,
    label   TEXT NOT NULL,
    filters TEXT NOT NULL DEFAULT '[]'
);
INSERT INTO "custom_filters" VALUES(1,'releases','Usenet','[{"key":"protocol","type":"equal","value":["usenet"]}]');
CREATE TABLE custom_formats (
    id                    INTEGER PRIMARY KEY,
    name                  TEXT NOT NULL UNIQUE,
    include_when_renaming INTEGER NOT NULL DEFAULT 0,
    specifications        TEXT NOT NULL DEFAULT '[]'
);
INSERT INTO "custom_formats" VALUES(1,'Italian 2160p',0,'[{"body":{"exceptLanguage":false,"implementationName":"Language","infoLink":"https://wiki.servarr.com/sonarr/settings#custom-formats-2","name":"Italian","negate":false,"order":3,"required":true,"value":5},"type":"LanguageSpecification"},{"body":{"implementationName":"Resolution","infoLink":"https://wiki.servarr.com/sonarr/settings#custom-formats-2","name":"2160p","negate":false,"order":6,"required":true,"value":2160},"type":"ResolutionSpecification"}]');
INSERT INTO "custom_formats" VALUES(2,'BR-DISK',0,'[{"body":{"implementationName":"Release Title","infoLink":"https://wiki.servarr.com/sonarr/settings#custom-formats-2","name":"BR-DISK","negate":false,"order":1,"required":true,"value":"^(?!.*\\b((?<!HD[._ -]|HD)DVD|BDRip|MKV|XviD|WMV|d3g|(BD)?REMUX|^(?=.*1080p)(?=.*HEVC)|[xh][-_. ]?26[45]|German.*[DM]L|((?<=\\d{4}).*German.*([DM]L)?)(?=.*\\b(AVC|HEVC|VC[-_. ]?1|MVC|MPEG[-_. ]?2)\\b))\\b)(((?=.*\\b(Blu[-_. ]?ray|BD|HD[-_. ]?DVD)\\b)(?=.*\\b(AVC|HEVC|VC[-_. ]?1|MVC|MPEG[-_. ]?2|BDMV|ISO)\\b))|^((?=.*\\b(((?=.*\\b((.*_)?COMPLETE.*|Dis[ck])\\b)(?=.*(Blu[-_. ]?ray|HD[-_. ]?DVD)))|3D[-_. ]?BD|BR[-_. ]?DISK|Full[-_. ]?Blu[-_. ]?ray|^((?=.*((BD|UHD)[-_. ]?(25|50|66|100|ISO)))))))).*"},"type":"ReleaseTitleSpecification"}]');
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
INSERT INTO "delay_profiles" VALUES(2,1,0,'usenet',0,0,1,'[2]',0,0,0);
CREATE TABLE download_history (
    id                 INTEGER PRIMARY KEY,
    event_type         TEXT NOT NULL,
    series_id          INTEGER NOT NULL,
    download_id        TEXT NOT NULL,
    source_title       TEXT NOT NULL,
    date               TEXT NOT NULL,
    protocol           TEXT NOT NULL,
    indexer_id         INTEGER NOT NULL DEFAULT 0,
    download_client_id INTEGER NOT NULL DEFAULT 0,
    release            TEXT,
    data               TEXT NOT NULL DEFAULT '{}'
);
INSERT INTO "download_history" VALUES(1,'downloadGrabbed',1,'0d4b6b4be80f4c06a5218e0d4ca92856','The.Pitt.S01E08.200.P.M.1080p.REPACK.MAX.WEB-DL.DDP5.1.x264-NTb','2026-03-06T07:48:20Z','usenet',1,2,'{"age":378,"ageHours":9076.541292049613,"ageMinutes":544592.4775232333,"commentUrl":"http://indexer.invalid/a576a2d56bbf","downloadProtocol":"usenet","downloadUrl":"http://indexer.invalid/de5207dcb86f","guid":"http://indexer.invalid/a576a2d56bbf","indexer":"Indexer","indexerId":1,"indexerPriority":25,"infoUrl":"http://indexer.invalid/a576a2d56bbf","languages":[{"id":1,"name":"English"}],"publishDate":"2025-02-21T03:15:52Z","seasonSearchMaximumSingleEpisodeAge":0,"size":1312139000,"title":"The.Pitt.S01E08.200.P.M.1080p.REPACK.MAX.WEB-DL.DDP5.1.x264-NTb","tvRageId":0,"tvdbId":448176}','{"customFormatScore":"0","downloadClient":"NZBGet","downloadClientName":"Download client","indexer":"Indexer"}');
INSERT INTO "download_history" VALUES(2,'downloadGrabbed',1,'dbdef387f9b5e9ea0678e17a48d5076e','The.Pitt.2025.S01E01.7.00.A.M.1080p.HMAX.WEB-DL.MULTi.DDP5.1.H.265-DUSKLiGHT','2026-03-06T07:48:22Z','usenet',1,2,'{"age":4,"ageHours":105.3333932046389,"ageMinutes":6320.003592465,"commentUrl":"http://indexer.invalid/b8135edecf4e","downloadProtocol":"usenet","downloadUrl":"http://indexer.invalid/25a886f4c6e7","guid":"http://indexer.invalid/b8135edecf4e","indexer":"Indexer","indexerId":1,"indexerPriority":25,"infoUrl":"http://indexer.invalid/b8135edecf4e","languages":[],"publishDate":"2026-03-01T22:28:22Z","seasonSearchMaximumSingleEpisodeAge":0,"size":2996115000,"title":"The.Pitt.2025.S01E01.7.00.A.M.1080p.HMAX.WEB-DL.MULTi.DDP5.1.H.265-DUSKLiGHT","tvRageId":0,"tvdbId":448176}','{"customFormatScore":"0","downloadClient":"NZBGet","downloadClientName":"Download client","indexer":"Indexer"}');
CREATE TABLE episode_files (
    id                 INTEGER PRIMARY KEY,
    series_id          INTEGER NOT NULL REFERENCES series(id) ON DELETE CASCADE,
    season_number      INTEGER NOT NULL,
    relative_path      TEXT NOT NULL,
    original_file_path TEXT,
    size               INTEGER NOT NULL DEFAULT 0,
    date_added         TEXT NOT NULL,
    scene_name         TEXT,
    release_group      TEXT,
    release_hash       TEXT,
    quality_id         INTEGER NOT NULL DEFAULT 0,
    revision_version   INTEGER NOT NULL DEFAULT 1,
    revision_real      INTEGER NOT NULL DEFAULT 0,
    revision_is_repack INTEGER NOT NULL DEFAULT 0,
    languages          TEXT NOT NULL DEFAULT '[]',
    media_info         TEXT,
    indexer_flags      INTEGER NOT NULL DEFAULT 0,
    release_type       TEXT NOT NULL DEFAULT 'unknown'
);
INSERT INTO "episode_files" VALUES(361,22,4,'Season 04/Silicon Valley (2014) - S04E02 - Terms of Service [HBO][WEBDL-1080p Proper][AC3 5.1][h264]-monkee.mkv','Silicon.Valley.S04E02.Terms.of.Service.REPACK.1080p.HBO.WEB-DL.DD5.1.H.264-monkee-Scrambled/Silicon.Valley.S04E02.Terms.of.Service.REPACK.1080p.HBO.WEB-DL.DD5.1.H.264-monkee-Scrambled.mkv',865765285,'2026-03-07T15:32:45Z','Silicon.Valley.S04E02.Terms.of.Service.REPACK.1080p.HBO.WEB-DL.DD5.1.H.264-monkee-Scrambled','monkee',NULL,3,2,0,1,'[1]','{"audioBitrate":384000,"audioChannelPositions":"5.1(side)","audioChannels":6,"audioCodecID":"[0][0][0][0]","audioFormat":"ac3","audioLanguages":["eng"],"audioStreamCount":1,"containerFormat":"matroska,webm","height":1080,"runTime":"00:29:03.8720000","scanType":"Progressive","schemaRevision":11,"subtitles":["eng"],"videoBitDepth":8,"videoBitrate":0,"videoCodecID":"[0][0][0][0]","videoFormat":"h264","videoFps":23.976023976023978,"videoHdrFormat":"none","videoProfile":"High","width":1920}',0,'singleEpisode');
INSERT INTO "episode_files" VALUES(362,22,4,'Season 04/Silicon Valley (2014) - S04E01 - Success Failure [AMZN][WEBRip-1080p][EAC3 5.1][x264]-NTb.mkv','Silicon.Valley.S04E01.Success.Failure.1080p.AMZN.WEBRip.DD5.1.x264-NTb-Scrambled/Silicon.Valley.S04E01.Success.Failure.1080p.AMZN.WEBRip.DD5.1.x264-NTb-Scrambled.mkv',1912962015,'2026-03-07T15:34:54Z','Silicon.Valley.S04E01.Success.Failure.1080p.AMZN.WEBRip.DD5.1.x264-NTb-Scrambled','NTb',NULL,15,1,0,0,'[1]','{"audioBitrate":640000,"audioChannelPositions":"5.1(side)","audioChannels":6,"audioCodecID":"[0][0][0][0]","audioFormat":"eac3","audioLanguages":["eng"],"audioStreamCount":1,"containerFormat":"matroska,webm","height":1080,"runTime":"00:31:24.6720000","scanType":"Progressive","schemaRevision":11,"subtitles":["eng"],"videoBitDepth":8,"videoBitrate":0,"videoCodecID":"x264","videoFormat":"h264","videoFps":23.976023976023978,"videoHdrFormat":"none","videoProfile":"High","width":1920}',0,'singleEpisode');
CREATE TABLE episodes (
    id                            INTEGER PRIMARY KEY,
    series_id                     INTEGER NOT NULL REFERENCES series(id) ON DELETE CASCADE,
    tvdb_id                       INTEGER NOT NULL DEFAULT 0,
    season_number                 INTEGER NOT NULL,
    episode_number                INTEGER NOT NULL,
    title                         TEXT,
    overview                      TEXT,
    episode_file_id               INTEGER NOT NULL DEFAULT 0,
    absolute_episode_number       INTEGER,
    scene_absolute_episode_number INTEGER,
    scene_season_number           INTEGER,
    scene_episode_number          INTEGER,
    unverified_scene_numbering    INTEGER NOT NULL DEFAULT 0,
    monitored                     INTEGER NOT NULL DEFAULT 1,
    air_date                      TEXT,
    air_date_utc                  TEXT,
    runtime                       INTEGER NOT NULL DEFAULT 0,
    finale_type                   TEXT,
    images                        TEXT NOT NULL DEFAULT '[]',
    ratings_votes                 INTEGER NOT NULL DEFAULT 0,
    ratings_value                 REAL NOT NULL DEFAULT 0,
    last_search_time              TEXT,
    aired_after_season_number     INTEGER,
    aired_before_season_number    INTEGER,
    aired_before_episode_number   INTEGER
);
INSERT INTO "episodes" VALUES(1,1,10407559,1,1,'7:00 A.M.','While attempting to distract himself from the anniversary of his mentor’s death, Dr. Robby introduces a fresh batch of interns to life in the ER.',0,1,NULL,NULL,NULL,0,0,'2025-01-09','2025-01-10T02:00:00Z',53,NULL,'[{"coverType":"screenshot","remoteUrl":"https://artworks.thetvdb.com/banners/v4/episode/10407559/screencap/69681884ba5cd.jpg"}]',0,0.0,'2026-03-06T08:02:28Z',NULL,NULL,NULL);
INSERT INTO "episodes" VALUES(2,1,10851517,1,2,'8:00 A.M.','Robby helps siblings navigate their elderly father’s end-of-life care. Later, Samira fends off cops targeting a woman with a misunderstood condition.',0,2,NULL,NULL,NULL,0,0,'2025-01-09','2025-01-10T02:48:00Z',50,NULL,'[{"coverType":"screenshot","remoteUrl":"https://artworks.thetvdb.com/banners/v4/episode/10851517/screencap/696818b1903e3.jpg"}]',0,0.0,'2026-03-06T07:52:29Z',NULL,NULL,NULL);
CREATE TABLE extra_files (
    id              INTEGER PRIMARY KEY,
    -- 'subtitle' or 'other'.
    kind            TEXT NOT NULL,
    series_id       INTEGER NOT NULL REFERENCES series(id) ON DELETE CASCADE,
    season_number   INTEGER,
    episode_file_id INTEGER,
    relative_path   TEXT NOT NULL,
    extension       TEXT NOT NULL,
    added           TEXT,
    last_updated    TEXT NOT NULL,
    -- Subtitles only.
    language        INTEGER NOT NULL DEFAULT 0,
    language_tags   TEXT NOT NULL DEFAULT '[]',
    title           TEXT,
    copy            INTEGER NOT NULL DEFAULT 0
);
INSERT INTO "extra_files" VALUES(1,'subtitle',3,1,472,'Season 01/Deadwood (2004) - S01E01 - Deadwood [AMZN][WEBDL-1080p][EAC3 2.0][h264]-playWEB.it.srt','.srt','2026-05-03T20:08:40Z','2026-12-30T09:12:15Z',5,'[]',NULL,0);
INSERT INTO "extra_files" VALUES(2,'subtitle',3,1,473,'Season 01/Deadwood (2004) - S01E02 - Deep Water [AMZN][WEBDL-1080p][EAC3 5.1][h264]-playWEB.it.srt','.srt','2026-05-03T20:08:50Z','2026-12-30T09:12:15Z',5,'[]',NULL,0);
CREATE TABLE history (
    id                 INTEGER PRIMARY KEY,
    series_id          INTEGER NOT NULL,
    episode_id         INTEGER NOT NULL,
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
INSERT INTO "history" VALUES(1,1,8,'The.Pitt.S01E08.200.P.M.1080p.REPACK.MAX.WEB-DL.DDP5.1.x264-NTb','2026-03-06T07:48:20Z','grabbed',3,2,0,1,'[1]','{"age":"378","ageHours":"9076.5412771695","ageMinutes":"544592.4766305167","customFormatScore":"0","downloadClient":"NZBGet","downloadClientName":"Download client","downloadUrl":"http://indexer.invalid/de5207dcb86f","guid":"http://indexer.invalid/a576a2d56bbf","imdbId":null,"indexer":"Indexer","indexerFlags":"0","nzbInfoUrl":"http://indexer.invalid/a576a2d56bbf","protocol":"1","publishedDate":"2025-02-21T03:15:52Z","releaseGroup":"NTb","releaseSource":"UserInvokedSearch","releaseType":"SingleEpisode","seriesMatchType":"Title","size":"1312139000","tvRageId":"0","tvdbId":"448176"}','0d4b6b4be80f4c06a5218e0d4ca92856');
INSERT INTO "history" VALUES(2,1,1,'The.Pitt.2025.S01E01.7.00.A.M.1080p.HMAX.WEB-DL.MULTi.DDP5.1.H.265-DUSKLiGHT','2026-03-06T07:48:22Z','grabbed',3,1,0,0,'[1]','{"age":"4","ageHours":"105.33338929036111","ageMinutes":"6320.003357525","customFormatScore":"0","downloadClient":"NZBGet","downloadClientName":"Download client","downloadUrl":"http://indexer.invalid/25a886f4c6e7","guid":"http://indexer.invalid/b8135edecf4e","imdbId":null,"indexer":"Indexer","indexerFlags":"0","nzbInfoUrl":"http://indexer.invalid/b8135edecf4e","protocol":"1","publishedDate":"2026-03-01T22:28:22Z","releaseGroup":"DUSKLiGHT","releaseSource":"UserInvokedSearch","releaseType":"SingleEpisode","seriesMatchType":"Id","size":"2996115000","tvRageId":"0","tvdbId":"448176"}','dbdef387f9b5e9ea0678e17a48d5076e');
CREATE TABLE import_list_exclusions (
    id      INTEGER PRIMARY KEY,
    tvdb_id INTEGER NOT NULL,
    title   TEXT NOT NULL
);
CREATE TABLE import_list_items (
    id             INTEGER PRIMARY KEY AUTOINCREMENT,
    import_list_id INTEGER NOT NULL,
    title          TEXT NOT NULL,
    tvdb_id        INTEGER NOT NULL DEFAULT 0,
    year           INTEGER NOT NULL DEFAULT 0,
    tmdb_id        INTEGER NOT NULL DEFAULT 0,
    imdb_id        TEXT,
    mal_id         INTEGER NOT NULL DEFAULT 0,
    ani_list_id    INTEGER NOT NULL DEFAULT 0
);
INSERT INTO "import_list_items" VALUES(1,1,'Crystal Lake',426669,0,0,'tt23148340',0,0);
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
CREATE TABLE naming_config (
    id                              INTEGER PRIMARY KEY CHECK (id = 1),
    rename_episodes                 INTEGER NOT NULL DEFAULT 0,
    replace_illegal_characters      INTEGER NOT NULL DEFAULT 1,
    colon_replacement_format        INTEGER NOT NULL DEFAULT 4,
    custom_colon_replacement_format TEXT NOT NULL DEFAULT '',
    multi_episode_style             INTEGER NOT NULL DEFAULT 5,
    standard_episode_format         TEXT NOT NULL,
    daily_episode_format            TEXT NOT NULL,
    anime_episode_format            TEXT NOT NULL,
    series_folder_format            TEXT NOT NULL,
    season_folder_format            TEXT NOT NULL,
    specials_folder_format          TEXT NOT NULL
);
INSERT INTO "naming_config" VALUES(1,1,1,4,'',5,'{Series CleanTitleWithoutYear} {(Series Year)} - S{season:00}E{episode:00} - {Episode CleanTitle:90} {[Custom Formats]}{[Quality Full]}{[Mediainfo AudioCodec}{ Mediainfo AudioChannels]}{[MediaInfo VideoDynamicRangeType]}{[Mediainfo VideoCodec]}{-Release Group}','{Series CleanTitleWithoutYear} {(Series Year)} - {Air-Date} - {Episode CleanTitle:90} {[Custom Formats]}{[Quality Full]}{[Mediainfo AudioCodec}{ Mediainfo AudioChannels]}{[MediaInfo VideoDynamicRangeType]}{[Mediainfo VideoCodec]}{-Release Group}','{Series CleanTitleWithoutYear} {(Series Year)} - S{season:00}E{episode:00} - {absolute:000} - {Episode CleanTitle:90} {[Custom Formats]}{[Quality Full]}{[Mediainfo AudioCodec}{ Mediainfo AudioChannels]}{MediaInfo AudioLanguages}{[MediaInfo VideoDynamicRangeType]}[{Mediainfo VideoCodec }{MediaInfo VideoBitDepth}bit]{-Release Group}','{Series CleanTitleWithoutYear} {(Series Year)}','Season {season:00}','Specials');
CREATE TABLE pending_releases (
    id                INTEGER PRIMARY KEY,
    series_id         INTEGER NOT NULL,
    title             TEXT NOT NULL,
    added             TEXT NOT NULL,
    release           TEXT NOT NULL,
    reason            INTEGER NOT NULL DEFAULT 0,
    series_match_type TEXT NOT NULL DEFAULT 'unknown',
    release_source    TEXT NOT NULL DEFAULT 'unknown'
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
INSERT INTO "providers" VALUES('indexer',1,'Newznab 1','Newznab','NewznabSettings','{"animeCategories":[5070],"animeStandardFormatSearch":true,"apiKey":"redacted","apiPath":"/downloads/api","baseUrl":"http://newznab.invalid/","categories":[5000,5020,5030,5040,5045,5050],"failDownloads":[],"multiLanguages":[]}','[]','{"downloadClientId":0,"enableAutomaticSearch":true,"enableInteractiveSearch":true,"enableRss":true,"priority":25,"seasonSearchMaximumSingleEpisodeAge":0}');
INSERT INTO "providers" VALUES('indexer',2,'Newznab 2','Newznab','NewznabSettings','{"animeCategories":[5070],"animeStandardFormatSearch":true,"apiKey":"redacted","apiPath":"/downloads/api","baseUrl":"http://newznab.invalid/","categories":[5000,5020,5030,5040,5045,5050],"failDownloads":[],"multiLanguages":[]}','[]','{"downloadClientId":0,"enableAutomaticSearch":true,"enableInteractiveSearch":true,"enableRss":false,"priority":30,"seasonSearchMaximumSingleEpisodeAge":0}');
CREATE TABLE quality_definitions (
    id             INTEGER PRIMARY KEY,
    quality_id     INTEGER NOT NULL UNIQUE,
    title          TEXT NOT NULL,
    min_size       REAL,
    max_size       REAL,
    preferred_size REAL
);
INSERT INTO "quality_definitions" VALUES(1,0,'Unknown',1.0,199.9,95.0);
INSERT INTO "quality_definitions" VALUES(2,1,'SDTV',2.0,100.0,95.0);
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
INSERT INTO "quality_profiles" VALUES(1,'Any',1002,1,'[{"quality":0,"items":[],"allowed":false},{"quality":1,"items":[],"allowed":false},{"id":1000,"name":"WEB 480p","items":[{"quality":12,"items":[],"allowed":false},{"quality":8,"items":[],"allowed":false}],"allowed":false},{"quality":2,"items":[],"allowed":false},{"quality":13,"items":[],"allowed":false},{"quality":22,"items":[],"allowed":false},{"quality":10,"items":[],"allowed":false},{"quality":20,"items":[],"allowed":false},{"quality":21,"items":[],"allowed":false},{"quality":4,"items":[],"allowed":true},{"quality":6,"items":[],"allowed":true},{"id":1001,"name":"WEB 720p","items":[{"quality":14,"items":[],"allowed":true},{"quality":5,"items":[],"allowed":true}],"allowed":true},{"quality":9,"items":[],"allowed":true},{"quality":7,"items":[],"allowed":true},{"id":1002,"name":"WEB 1080p","items":[{"quality":15,"items":[],"allowed":true},{"quality":3,"items":[],"allowed":true}],"allowed":true},{"quality":16,"items":[],"allowed":true},{"quality":19,"items":[],"allowed":true},{"id":1003,"name":"WEB 2160p","items":[{"quality":17,"items":[],"allowed":true},{"quality":18,"items":[],"allowed":true}],"allowed":true}]','[{"format":41,"score":0},{"format":40,"score":0},{"format":38,"score":0},{"format":37,"score":0},{"format":36,"score":0},{"format":35,"score":2000},{"format":34,"score":0},{"format":33,"score":0},{"format":32,"score":0},{"format":31,"score":0},{"format":30,"score":0},{"format":29,"score":0},{"format":28,"score":0},{"format":27,"score":0},{"format":26,"score":0},{"format":25,"score":0},{"format":24,"score":0},{"format":23,"score":0},{"format":22,"score":0},{"format":21,"score":0},{"format":20,"score":0},{"format":19,"score":0},{"format":18,"score":0},{"format":17,"score":0},{"format":16,"score":0},{"format":15,"score":0},{"format":14,"score":0},{"format":13,"score":0},{"format":12,"score":0},{"format":11,"score":0},{"format":10,"score":0},{"format":9,"score":0},{"format":8,"score":0},{"format":7,"score":0},{"format":6,"score":0},{"format":5,"score":0},{"format":4,"score":0},{"format":3,"score":0},{"format":2,"score":0},{"format":1,"score":0}]',0,0,1);
INSERT INTO "quality_profiles" VALUES(2,'SD',22,1,'[{"quality":0,"items":[],"allowed":false},{"quality":1,"items":[],"allowed":true},{"id":1000,"name":"WEB 480p","items":[{"quality":12,"items":[],"allowed":true},{"quality":8,"items":[],"allowed":true}],"allowed":true},{"quality":2,"items":[],"allowed":true},{"quality":13,"items":[],"allowed":true},{"quality":22,"items":[],"allowed":true},{"quality":4,"items":[],"allowed":false},{"quality":9,"items":[],"allowed":false},{"quality":10,"items":[],"allowed":false},{"id":1001,"name":"WEB 720p","items":[{"quality":14,"items":[],"allowed":false},{"quality":5,"items":[],"allowed":false}],"allowed":false},{"quality":6,"items":[],"allowed":false},{"id":1002,"name":"WEB 1080p","items":[{"quality":15,"items":[],"allowed":false},{"quality":3,"items":[],"allowed":false}],"allowed":false},{"quality":7,"items":[],"allowed":false},{"quality":20,"items":[],"allowed":false},{"quality":16,"items":[],"allowed":false},{"id":1003,"name":"WEB 2160p","items":[{"quality":17,"items":[],"allowed":false},{"quality":18,"items":[],"allowed":false}],"allowed":false},{"quality":19,"items":[],"allowed":false},{"quality":21,"items":[],"allowed":false}]','[{"format":41,"score":0},{"format":40,"score":0},{"format":38,"score":0},{"format":37,"score":0},{"format":36,"score":0},{"format":35,"score":0},{"format":34,"score":0},{"format":33,"score":0},{"format":32,"score":0},{"format":31,"score":0},{"format":30,"score":0},{"format":29,"score":0},{"format":28,"score":0},{"format":27,"score":0},{"format":26,"score":0},{"format":25,"score":0},{"format":24,"score":0},{"format":23,"score":0},{"format":22,"score":0},{"format":21,"score":0},{"format":20,"score":0},{"format":19,"score":0},{"format":18,"score":0},{"format":17,"score":0},{"format":16,"score":0},{"format":15,"score":0},{"format":14,"score":0},{"format":13,"score":0},{"format":12,"score":0},{"format":11,"score":0},{"format":10,"score":0},{"format":9,"score":0},{"format":8,"score":0},{"format":7,"score":0},{"format":6,"score":0},{"format":5,"score":0},{"format":4,"score":0},{"format":3,"score":0},{"format":2,"score":0},{"format":1,"score":0}]',0,0,1);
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
INSERT INTO "root_folders" VALUES(1,'/tv');
CREATE TABLE scene_mappings (
    id                  INTEGER PRIMARY KEY,
    tvdb_id             INTEGER NOT NULL,
    season_number       INTEGER,
    search_term         TEXT,
    parse_term          TEXT,
    title               TEXT NOT NULL,
    type                TEXT,
    scene_season_number INTEGER,
    filter_regex        TEXT,
    scene_origin        TEXT,
    search_mode         INTEGER,
    comment             TEXT
);
INSERT INTO "scene_mappings" VALUES(22783689,257875,NULL,'Lupin III - Mine Fujiko to Iu Onna','lupiniiiminefujikotoiuonna','Lupin III - Mine Fujiko to Iu Onna','XemService',-1,NULL,NULL,NULL,NULL);
INSERT INTO "scene_mappings" VALUES(22783690,257875,NULL,'Lupin III Fujiko to Iu Onna','lupiniiifujikotoiuonna','Lupin III Fujiko to Iu Onna','XemService',-1,NULL,NULL,NULL,NULL);
CREATE TABLE scheduled_tasks (
    id               INTEGER PRIMARY KEY,
    type_name        TEXT NOT NULL UNIQUE,
    interval_minutes INTEGER NOT NULL,
    last_execution   TEXT,
    last_start_time  TEXT
);
INSERT INTO "scheduled_tasks" VALUES(1,'NzbDrone.Core.Download.RefreshMonitoredDownloadsCommand',1,'2026-11-01T09:16:15.000000Z','2026-11-01T09:16:15.000000Z');
INSERT INTO "scheduled_tasks" VALUES(2,'NzbDrone.Core.Messaging.Commands.MessagingCleanupCommand',5,'2026-11-01T09:15:15.000000Z','2026-11-01T09:15:15.000000Z');
CREATE TABLE seasons (
    series_id     INTEGER NOT NULL REFERENCES series(id) ON DELETE CASCADE,
    season_number INTEGER NOT NULL,
    monitored     INTEGER NOT NULL DEFAULT 1,
    images        TEXT NOT NULL DEFAULT '[]',
    PRIMARY KEY (series_id, season_number)
);
INSERT INTO "seasons" VALUES(1,1,0,'[{"coverType":"poster","remoteUrl":"https://artworks.thetvdb.com/banners/v4/season/2119950/posters/67ddc46d44805.jpg"}]');
INSERT INTO "seasons" VALUES(1,2,0,'[{"coverType":"poster","remoteUrl":"https://artworks.thetvdb.com/banners/v4/season/2199878/posters/694b10d733447.jpg"}]');
CREATE TABLE sequences (
    name  TEXT PRIMARY KEY,
    value INTEGER NOT NULL
);
INSERT INTO "sequences" VALUES('episode_files',1072);
INSERT INTO "sequences" VALUES('history',2295);
CREATE TABLE series (
    id                   INTEGER PRIMARY KEY,
    tvdb_id              INTEGER NOT NULL UNIQUE,
    tv_rage_id           INTEGER NOT NULL DEFAULT 0,
    tv_maze_id           INTEGER NOT NULL DEFAULT 0,
    tmdb_id              INTEGER NOT NULL DEFAULT 0,
    imdb_id              TEXT,
    title                TEXT NOT NULL,
    title_slug           TEXT NOT NULL,
    clean_title          TEXT NOT NULL,
    sort_title           TEXT,
    status               TEXT NOT NULL,
    overview             TEXT,
    air_time             TEXT,
    network              TEXT,
    certification        TEXT,
    images               TEXT NOT NULL DEFAULT '[]',
    genres               TEXT NOT NULL DEFAULT '[]',
    actors               TEXT NOT NULL DEFAULT '[]',
    path                 TEXT NOT NULL,
    monitored            INTEGER NOT NULL DEFAULT 1,
    season_folder        INTEGER NOT NULL DEFAULT 1,
    monitor_new_items    TEXT NOT NULL DEFAULT 'all',
    use_scene_numbering  INTEGER NOT NULL DEFAULT 0,
    runtime              INTEGER NOT NULL DEFAULT 0,
    series_type          TEXT NOT NULL DEFAULT 'standard',
    year                 INTEGER NOT NULL DEFAULT 0,
    first_aired          TEXT,
    last_aired           TEXT,
    quality_profile_id   INTEGER NOT NULL,
    original_language_id INTEGER NOT NULL DEFAULT 1,
    ratings_votes        INTEGER NOT NULL DEFAULT 0,
    ratings_value        REAL NOT NULL DEFAULT 0,
    added                TEXT NOT NULL,
    add_options          TEXT,
    last_info_sync       TEXT,
    last_disk_sync       TEXT,
    mal_ids              TEXT,
    anilist_ids          TEXT
);
INSERT INTO "series" VALUES(1,448176,0,75632,250307,'tt31938062','The Pitt','the-pitt','thepitt','pitt','continuing','The staff of Pittsburgh''s Trauma Medical Center work around the clock to save lives in an overcrowded and underfunded emergency department.','21:00','HBO Max',NULL,'[{"coverType":"banner","remoteUrl":"https://artworks.thetvdb.com/banners/v4/series/448176/banners/6972a4aba4c5d.jpg"},{"coverType":"poster","remoteUrl":"https://artworks.thetvdb.com/banners/v4/series/448176/posters/6941c7b719bbb.jpg"},{"coverType":"fanart","remoteUrl":"https://artworks.thetvdb.com/banners/v4/series/448176/backgrounds/675c4f787cfc4.jpg"},{"coverType":"clearlogo","remoteUrl":"https://artworks.thetvdb.com/banners/v4/series/448176/clearlogo/675d049994d06.png"}]','["Drama"]','[{"character":"Michael ''Robby'' Robinavitch","images":[{"coverType":"headshot","remoteUrl":"https://artworks.thetvdb.com/banners/v4/actor/274185/photo/6a2e0a9b4bd56.jpg"}],"name":"Noah Wyle"},{"character":"Frank Langdon","images":[{"coverType":"headshot","remoteUrl":"https://artworks.thetvdb.com/banners/v4/actor/356782/photo/69937d1406fe1.jpg"}],"name":"Patrick Ball"},{"character":"Dana Evans","images":[{"coverType":"headshot","remoteUrl":"https://artworks.thetvdb.com/banners/v4/actor/334975/photo/6078ab0089c77.jpg"}],"name":"Katherine LaNasa"},{"character":"Samira Mohan","images":[{"coverType":"headshot","remoteUrl":"https://artworks.thetvdb.com/banners/v4/actor/8015708/photo/69937d399ec8b.jpg"}],"name":"Supriya Ganesh"},{"character":"Melissa King","images":[{"coverType":"headshot","remoteUrl":"https://artworks.thetvdb.com/banners/v4/actor/596090/photo/69937f34e5633.jpg"}],"name":"Taylor Dearden"},{"character":"Cassie McKay","images":[{"coverType":"headshot","remoteUrl":"https://artworks.thetvdb.com/banners/v4/actor/375383/photo/6a2e0b317ea1e.jpg"}],"name":"Fiona Dourif"},{"character":"Trinity Santos","images":[{"coverType":"headshot","remoteUrl":"https://artworks.thetvdb.com/banners/v4/actor/8160522/photo/65063b1b78352.jpg"}],"name":"Isa Briones"},{"character":"Dennis Whitaker","images":[{"coverType":"headshot","remoteUrl":"https://artworks.thetvdb.com/banners/v4/actor/7922843/photo/6a2e0bd29e120.jpg"}],"name":"Gerran Howell"},{"character":"Victoria Javadi","images":[{"coverType":"headshot","remoteUrl":"https://artworks.thetvdb.com/banners/v4/actor/8199298/photo/69937db568b2d.jpg"}],"name":"Shabana Azeez"},{"character":"Baran Al-Hashimi","images":[{"coverType":"headshot","remoteUrl":"https://artworks.thetvdb.com/banners/v4/actor/7866423/photo/66e8776116dd1.jpg"}],"name":"Sepideh Moafi"},{"character":"Jack Abbot","images":[{"coverType":"headshot","remoteUrl":"https://artworks.thetvdb.com/banners/person/273168/primary.jpg"}],"name":"Shawn Hatosy"},{"character":"Perlah Alawi","images":[{"coverType":"headshot","remoteUrl":"https://artworks.thetvdb.com/banners/v4/actor/8038934/photo/69937f7532909.jpg"}],"name":"Amielynn Abellera"},{"character":"Princess Dela Cruz","images":[{"coverType":"headshot","remoteUrl":"https://artworks.thetvdb.com/banners/v4/actor/524360/photo/69937fe411e71.jpg"}],"name":"Kristin Villanueva"},{"character":"Heather Collins","images":[{"coverType":"headshot","remoteUrl":"https://artworks.thetvdb.com/banners/v4/actor/300405/photo/6229d6b4c8c9c.jpg"}],"name":"Tracy Ifeachor"},{"character":"Donnie Donahue","images":[{"coverType":"headshot","remoteUrl":"https://artworks.thetvdb.com/banners/v4/actor/8104135/photo/69937e45a4669.jpg"}],"name":"Brandon Mendez Homer"},{"character":"Mateo Díaz","images":[{"coverType":"headshot","remoteUrl":"https://artworks.thetvdb.com/banners/v4/actor/9098175/photo/681a97623fa1c.jpg"}],"name":"Jalen Thomas Brooks"},{"character":"Yolanda Garcia","images":[{"coverType":"headshot","remoteUrl":"https://artworks.thetvdb.com/banners/v4/actor/393562/photo/69938047986e6.jpg"}],"name":"Alexandra Metz"},{"character":"Kiara Alfaro","images":[{"coverType":"headshot","remoteUrl":"https://artworks.thetvdb.com/banners/v4/actor/8090956/photo/699380b96edff.jpg"}],"name":"Krystel McNeil"},{"character":"Emma Nolan","images":[{"coverType":"headshot","remoteUrl":"https://artworks.thetvdb.com/banners/v4/actor/9152086/photo/6999bd11ed4b7.jpg"}],"name":"Laëtitia Hollard"},{"character":"Joy Kwon","images":[{"coverType":"headshot","remoteUrl":"https://artworks.thetvdb.com/banners/v4/actor/368412/photo/6084a0cb9a13e.jpg"}],"name":"Irene Choi"},{"character":"James Ogilvie","images":[],"name":"Lucas Iverson"}]','/tv/The Pitt',1,1,'all',0,48,'standard',2025,'2025-01-09T00:00:00Z','2026-04-16T00:00:00Z',10,1,178410,8.9,'2026-03-06T07:44:38Z',NULL,'2026-11-01T07:43:26Z',NULL,'[]','[]');
INSERT INTO "series" VALUES(2,422712,0,63234,202555,'tt18923754','Daredevil: Born Again','daredevil-born-again','daredevilbornagain','daredevil born again','continuing','Matt Murdock finds himself on a collision course with Wilson Fisk when their past identities begin to emerge.','21:00','Disney+','TV-MA','[{"coverType":"banner","remoteUrl":"https://artworks.thetvdb.com/banners/v4/series/422712/banners/6787d1d7187c6.jpg"},{"coverType":"poster","remoteUrl":"https://artworks.thetvdb.com/banners/v4/series/422712/posters/6978fefe94ea5.jpg"},{"coverType":"fanart","remoteUrl":"https://artworks.thetvdb.com/banners/v4/series/422712/backgrounds/69bef1d230b9d.jpg"},{"coverType":"clearlogo","remoteUrl":"https://artworks.thetvdb.com/banners/v4/series/422712/clearlogo/67e60e559c1f8.png"}]','["Action","Drama"]','[{"character":"Matt Murdock","images":[{"coverType":"headshot","remoteUrl":"https://artworks.thetvdb.com/banners/person/475230/69c438ed90924.jpg"}],"name":"Charlie Cox"},{"character":"Wilson Fisk","images":[{"coverType":"headshot","remoteUrl":"https://artworks.thetvdb.com/banners/person/273492/69c438c2ae12f.jpg"}],"name":"Vincent D''Onofrio"},{"character":"Heather Glenn","images":[{"coverType":"headshot","remoteUrl":"https://artworks.thetvdb.com/banners/v4/actor/373606/photo/6589397bea56e.jpg"}],"name":"Margarita Levieva"},{"character":"Karen Page","images":[{"coverType":"headshot","remoteUrl":"https://artworks.thetvdb.com/banners/person/346701/69c438384a1dd.jpg"}],"name":"Deborah Ann Woll"},{"character":"Benjamin Poindexter","images":[{"coverType":"headshot","remoteUrl":"https://artworks.thetvdb.com/banners/v4/actor/329634/photo/6067ae79a6f0e.jpg"}],"name":"Wilson Bethel"},{"character":"Sheila Rivera","images":[{"coverType":"headshot","remoteUrl":"https://artworks.thetvdb.com/banners/v4/actor/341550/photo/68198f94ace05.jpg"}],"name":"Zabryna Guevara"},{"character":"Kirsten McDuffie","images":[],"name":"Nikki M. James"},{"character":"BB Urich","images":[{"coverType":"headshot","remoteUrl":"https://artworks.thetvdb.com/banners/v4/actor/486185/photo/676f57b3f07f9.jpg"}],"name":"Genneya Walton"},{"character":"Buck Cashman","images":[{"coverType":"headshot","remoteUrl":"https://artworks.thetvdb.com/banners/v4/actor/7864558/photo/640c7b84275ec.jpg"}],"name":"Arty Froushan"},{"character":"Cherry","images":[],"name":"Clark Johnson"},{"character":"Daniel Blake","images":[{"coverType":"headshot","remoteUrl":"https://artworks.thetvdb.com/banners/v4/actor/388134/photo/65720b65e8b50.jpg"}],"name":"Michael Gandolfini"},{"character":"Vanessa Fisk","images":[{"coverType":"headshot","remoteUrl":"https://artworks.thetvdb.com/banners/v4/actor/617920/photo/62002af11e5d8.jpg"}],"name":"Ayelet Zurer"},{"character":"Angie Kim","images":[{"coverType":"headshot","remoteUrl":"https://artworks.thetvdb.com/banners/v4/actor/299436/photo/6531f49eaf4b2.jpg"}],"name":"Ruibo Qian"},{"character":"Powell","images":[{"coverType":"headshot","remoteUrl":"https://artworks.thetvdb.com/banners/v4/actor/8669868/photo/61db7993f1d91.jpg"}],"name":"Hamish Allan-Headley"},{"character":"Soledad Ayala","images":[],"name":"Ashley Marie Ortiz"},{"character":"Angela Del Toro","images":[{"coverType":"headshot","remoteUrl":"https://artworks.thetvdb.com/banners/v4/actor/9139447/photo/67dd8e10ae476.jpg"}],"name":"Camila Rodriguez"},{"character":"Cole North","images":[{"coverType":"headshot","remoteUrl":"https://artworks.thetvdb.com/banners/v4/actor/9102318/photo/63361034e1d02.jpg"}],"name":"Jeremy Isaiah Earl"}]','/tv/Daredevil - Born Again',1,1,'all',0,48,'standard',2025,'2025-03-04T00:00:00Z','2026-05-05T00:00:00Z',8,1,118894,8.1,'2026-03-07T11:22:23Z',NULL,'2026-11-01T07:43:12Z',NULL,'[]','[]');
INSERT INTO "series" VALUES(3,72023,3267,565,1406,'tt0348914','Deadwood','deadwood','deadwood','deadwood','ended','In the Black Hills Indian Cession, the town of Deadwood is a settlement violating treaty obligations; a violent and uncivilized outpost that attracts outlaws and entrepreneurs, ex-soldiers and racketeers, Chinese laborers, prostitutes, city slickers and gunfighters.','21:00','HBO','TV-MA','[{"coverType":"banner","remoteUrl":"https://artworks.thetvdb.com/banners/graphical/72023-g.jpg"},{"coverType":"poster","remoteUrl":"https://artworks.thetvdb.com/banners/posters/72023-7.jpg"},{"coverType":"fanart","remoteUrl":"https://artworks.thetvdb.com/banners/fanart/original/72023-1.jpg"},{"coverType":"clearlogo","remoteUrl":"https://artworks.thetvdb.com/banners/v4/series/72023/clearlogo/611b70226830e.png"}]','["Crime","Drama","History","Western"]','[{"character":"Seth Bullock","images":[{"coverType":"headshot","remoteUrl":"https://artworks.thetvdb.com/banners/v4/actor/327861/photo/6892903331835.jpg"}],"name":"Timothy Olyphant"},{"character":"Al Swearengen","images":[{"coverType":"headshot","remoteUrl":"https://artworks.thetvdb.com/banners/v4/actor/256988/photo/64f9b2bd54901.jpg"}],"name":"Ian McShane"},{"character":"Trixie","images":[{"coverType":"headshot","remoteUrl":"https://artworks.thetvdb.com/banners/v4/actor/276081/photo/6783affd7959f.jpg"}],"name":"Paula Malcomson"},{"character":"Calamity Jane","images":[{"coverType":"headshot","remoteUrl":"https://artworks.thetvdb.com/banners/v4/actor/297653/photo/61ce38c917acb.jpg"}],"name":"Robin Weigert"},{"character":"Cy Tolliver","images":[],"name":"Powers Boothe"},{"character":"Doc Cochran","images":[{"coverType":"headshot","remoteUrl":"https://artworks.thetvdb.com/banners/v4/actor/272799/photo/658af6ab99343.jpg"}],"name":"Brad Dourif"},{"character":"Alma Garret","images":[{"coverType":"headshot","remoteUrl":"https://artworks.thetvdb.com/banners/v4/actor/304583/photo/6605784c6c90f.jpg"}],"name":"Molly Parker"},{"character":"Johnny Burns","images":[],"name":"Sean Bridgers"},{"character":"Sol Star","images":[{"coverType":"headshot","remoteUrl":"https://artworks.thetvdb.com/banners/v4/actor/252311/photo/6250009510b94.jpg"}],"name":"John Hawkes"},{"character":"Maddie","images":[{"coverType":"headshot","remoteUrl":"https://artworks.thetvdb.com/banners/v4/actor/261789/photo/67588e46bf933.jpg"}],"name":"Alice Krige"},{"character":"E.B. Farnum","images":[{"coverType":"headshot","remoteUrl":"https://artworks.thetvdb.com/banners/v4/actor/261923/photo/6393137fe162b.jpg"}],"name":"William Sanderson"},{"character":"Silas Adams","images":[{"coverType":"headshot","remoteUrl":"https://artworks.thetvdb.com/banners/person/269601/primary.jpg"}],"name":"Titus Welliver"},{"character":"Sofia Metz","images":[],"name":"Bree Wall"},{"character":"Dan Dority","images":[{"coverType":"headshot","remoteUrl":"https://artworks.thetvdb.com/banners/v4/actor/327933/photo/65a872cc019b8.jpg"}],"name":"W. Earl Brown"},{"character":"Eddie Sawyer","images":[],"name":"Ricky Jay"},{"character":"Francis Wolcott","images":[{"coverType":"headshot","remoteUrl":"https://artworks.thetvdb.com/banners/person/275807/609f9892e4ebd.jpg"}],"name":"Garret Dillahunt"},{"character":"Charlie Utter","images":[],"name":"Dayton Callie"},{"character":"Whitney Ellsworth","images":[{"coverType":"headshot","remoteUrl":"https://artworks.thetvdb.com/banners/v4/actor/255941/photo/60682d1bbe672.jpg"}],"name":"Jim Beaver"},{"character":"Joanie Stubbs","images":[{"coverType":"headshot","remoteUrl":"https://artworks.thetvdb.com/banners/v4/actor/317950/photo/654950c002e25.jpg"}],"name":"Kim Dickens"},{"character":"Martha Bullock","images":[{"coverType":"headshot","remoteUrl":"https://artworks.thetvdb.com/banners/v4/actor/269404/photo/61138b8f549b0.jpg"}],"name":"Anna Gunn"},{"character":"Mr. Wu","images":[{"coverType":"headshot","remoteUrl":"https://artworks.thetvdb.com/banners/v4/actor/280027/photo/649c0eabd0e07.jpg"}],"name":"Keone Young"},{"character":"Tom Nuttall","images":[{"coverType":"headshot","remoteUrl":"https://artworks.thetvdb.com/banners/v4/actor/272412/photo/679629a4b92ed.jpg"}],"name":"Leon Rippy"},{"character":"A.W. Merrick","images":[{"coverType":"headshot","remoteUrl":"https://artworks.thetvdb.com/banners/v4/actor/325557/photo/6314a36f42249.jpg"}],"name":"Jeffrey Jones"},{"character":"Con Stapleton","images":[{"coverType":"headshot","remoteUrl":"https://artworks.thetvdb.com/banners/v4/actor/263740/photo/68d4c9e85d923.jpg"}],"name":"Peter Jason"},{"character":"Jewel","images":[],"name":"Geri Jewell"},{"character":"Richardson ","images":[],"name":"Ralph Richeson"},{"character":"Harry Manning","images":[{"coverType":"headshot","remoteUrl":"https://artworks.thetvdb.com/banners/v4/actor/283612/photo/62daa726c601d.jpg"}],"name":"Brent Sexton"},{"character":"Blazanov","images":[{"coverType":"headshot","remoteUrl":"https://artworks.thetvdb.com/banners/v4/actor/248169/photo/615759a019958.jpg"}],"name":"Pasha D. Lychnikoff"},{"character":"George Hearst","images":[{"coverType":"headshot","remoteUrl":"https://artworks.thetvdb.com/banners/person/257736/5f2693272439b.jpg"}],"name":"Gerald McRaney"},{"character":"Steve","images":[{"coverType":"headshot","remoteUrl":"https://artworks.thetvdb.com/banners/person/252553/primary.jpg"}],"name":"Michael Harney"},{"character":"Reverend H.W. Smith","images":[{"coverType":"headshot","remoteUrl":"https://artworks.thetvdb.com/banners/person/292729/primary.jpg"}],"name":"Ray McKinnon"},{"character":"William Bullock","images":[],"name":"Josh Eriksson"},{"character":"Jack Langrishe","images":[{"coverType":"headshot","remoteUrl":"https://artworks.thetvdb.com/banners/person/255293/primary.jpg"}],"name":"Brian Cox"},{"character":"Miss Isringhausen","images":[{"coverType":"headshot","remoteUrl":"https://artworks.thetvdb.com/banners/person/277202/primary.jpg"}],"name":"Sarah Paulson"},{"character":"Lucretia \"Aunt Lou\" Marchbanks","images":[],"name":"Cleo King"},{"character":"Lee","images":[],"name":"Philip Moon"},{"character":"Lila","images":[],"name":"Meghan Glennon"},{"character":"Leon","images":[{"coverType":"headshot","remoteUrl":"https://artworks.thetvdb.com/banners/v4/actor/269240/photo/6081ced642f90.jpg"}],"name":"Larry Cedar"},{"character":"Andy Cramed","images":[{"coverType":"headshot","remoteUrl":"https://artworks.thetvdb.com/banners/v4/actor/270258/photo/6228fef9357d3.jpg"}],"name":"Zach Grenier"},{"character":"Hugo Jarry","images":[{"coverType":"headshot","remoteUrl":"https://artworks.thetvdb.com/banners/person/252910/primary.jpg"}],"name":"Stephen Tobolowsky"},{"character":"Samuel \"Nigger General\" Fields","images":[{"coverType":"headshot","remoteUrl":"https://artworks.thetvdb.com/banners/v4/actor/266690/photo/68e3cc59e5daf.jpg"}],"name":"Franklyn Ajaye"}]','/tv/Deadwood',1,1,'all',0,53,'standard',2004,'2004-03-21T00:00:00Z','2006-08-27T00:00:00Z',1,1,130842,8.6,'2026-03-07T11:22:23Z',NULL,'2026-10-30T19:40:21Z',NULL,'[]','[]');
INSERT INTO "series" VALUES(22,277165,33759,143,60573,'tt2575988','Silicon Valley','silicon-valley','siliconvalley','silicon valley','ended','In the high-tech gold rush of modern Silicon Valley, the people most qualified to succeed are the least capable of handling success. A comedy partially inspired by Mike Judge''s own experiences as a Silicon Valley engineer in the late 1980s.','22:00','HBO','TV-MA','[{"coverType":"banner","remoteUrl":"https://artworks.thetvdb.com/banners/graphical/277165-g9.jpg"},{"coverType":"poster","remoteUrl":"https://artworks.thetvdb.com/banners/posters/277165-5.jpg"},{"coverType":"fanart","remoteUrl":"https://artworks.thetvdb.com/banners/fanart/original/277165-2.jpg"},{"coverType":"clearlogo","remoteUrl":"https://artworks.thetvdb.com/banners/v4/series/277165/clearlogo/611b714d85107.png"}]','["Comedy","Drama"]','[{"character":"Richard Hendricks","images":[{"coverType":"headshot","remoteUrl":"https://artworks.thetvdb.com/banners/person/336985/5f85eb33c22b3.jpg"}],"name":"Thomas Middleditch"},{"character":"Erlich Bachman","images":[{"coverType":"headshot","remoteUrl":"https://artworks.thetvdb.com/banners/v4/actor/296666/photo/65e5e9ec90dca.jpg"}],"name":"T.J. Miller"},{"character":"Dinesh Chugtai","images":[{"coverType":"headshot","remoteUrl":"https://artworks.thetvdb.com/banners/person/294919/primary.jpg"}],"name":"Kumail Nanjiani"},{"character":"Bertram Gilfoyle","images":[{"coverType":"headshot","remoteUrl":"https://artworks.thetvdb.com/banners/person/363029/primary.jpg"}],"name":"Martin Starr"},{"character":"Nelson ''Big Head'' Bighetti","images":[{"coverType":"headshot","remoteUrl":"https://artworks.thetvdb.com/banners/v4/actor/248155/photo/6519aac94e385.jpg"}],"name":"Josh Brener"},{"character":"Peter Gregory","images":[],"name":"Christopher Evan Welch"},{"character":"Monica Hall","images":[{"coverType":"headshot","remoteUrl":"https://artworks.thetvdb.com/banners/v4/actor/335641/photo/6064354c0f442.jpg"}],"name":"Amanda Crew"},{"character":"Gavin Belson","images":[{"coverType":"headshot","remoteUrl":"https://artworks.thetvdb.com/banners/v4/actor/271535/photo/67a69e338d19a.jpg"}],"name":"Matt Ross"},{"character":"Carla Walton","images":[{"coverType":"headshot","remoteUrl":"https://artworks.thetvdb.com/banners/v4/actor/470481/photo/6640e7daf35a2.jpg"}],"name":"Alice Wetterlund"},{"character":"Jack Barker","images":[{"coverType":"headshot","remoteUrl":"https://artworks.thetvdb.com/banners/person/252910/primary.jpg"}],"name":"Stephen Tobolowsky"},{"character":"Jian-Yang","images":[{"coverType":"headshot","remoteUrl":"https://artworks.thetvdb.com/banners/v4/actor/514361/photo/69aed6c8a77f6.jpg"}],"name":"Jimmy O. Yang"},{"character":"Russ Hanneman","images":[{"coverType":"headshot","remoteUrl":"https://artworks.thetvdb.com/banners/v4/actor/269000/photo/6098cadb0b96a.jpg"}],"name":"Chris Diamantopoulos"},{"character":"Denpok","images":[{"coverType":"headshot","remoteUrl":"https://artworks.thetvdb.com/banners/v4/actor/252230/photo/661033d6b0232.jpg"}],"name":"Bernard White"},{"character":"Donald ''Jared'' Dunn","images":[{"coverType":"headshot","remoteUrl":"https://artworks.thetvdb.com/banners/v4/actor/358475/photo/60fb6b838adfa.jpg"}],"name":"Zach Woods"},{"character":"Laurie Bream","images":[{"coverType":"headshot","remoteUrl":"https://artworks.thetvdb.com/banners/v4/actor/301456/photo/6071257dd3e9f.jpg"}],"name":"Suzanne Cryer"}]','/tv/Silicon Valley',0,1,'all',0,29,'standard',2014,'2014-04-06T00:00:00Z','2019-12-08T00:00:00Z',7,1,185107,8.5,'2026-03-07T11:22:23Z',NULL,'2026-10-30T19:40:50Z',NULL,'[]','[]');
CREATE TABLE series_tags (
    series_id INTEGER NOT NULL REFERENCES series(id) ON DELETE CASCADE,
    tag_id    INTEGER NOT NULL REFERENCES tags(id) ON DELETE CASCADE,
    PRIMARY KEY (series_id, tag_id)
);
INSERT INTO "series_tags" VALUES(1,1);
INSERT INTO "series_tags" VALUES(3,1);
CREATE TABLE tags (
    id    INTEGER PRIMARY KEY,
    label TEXT NOT NULL UNIQUE
);
INSERT INTO "tags" VALUES(1,'ita');
INSERT INTO "tags" VALUES(2,'usenet-only');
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
INSERT INTO "users" VALUES(2,'36b0fbda-4826-4108-9b13-0a06d8a045fa','unarr','0xrzTiiqlNbCsIHMxro8dM6vABr84ep74mCvMfMtSEE=','KcMf1pYwEj5/Eq0UU7+A3A==',10000);
CREATE INDEX episode_files_series ON episode_files(series_id);
CREATE INDEX episodes_series ON episodes(series_id, season_number, episode_number);
CREATE INDEX episodes_air_date_utc ON episodes(air_date_utc);
CREATE INDEX episodes_file ON episodes(episode_file_id);
CREATE INDEX history_date ON history(date);
CREATE INDEX history_series ON history(series_id);
CREATE INDEX history_episode ON history(episode_id);
CREATE INDEX scene_mappings_tvdb ON scene_mappings(tvdb_id);
CREATE INDEX download_history_download_id ON download_history (download_id);
CREATE INDEX pending_releases_series_id ON pending_releases (series_id);
CREATE INDEX history_download_id ON history (download_id);
CREATE INDEX import_list_items_list ON import_list_items (import_list_id);
CREATE INDEX episodes_statistics
    ON episodes(series_id, season_number, air_date_utc, monitored, episode_file_id, air_date);
CREATE INDEX extra_files_series_id ON extra_files (series_id);
CREATE INDEX extra_files_episode_file_id ON extra_files (episode_file_id);
CREATE INDEX scene_mappings_parse_term ON scene_mappings(parse_term);
CREATE INDEX blocklist_series ON blocklist(series_id);
DELETE FROM "sqlite_sequence";
INSERT INTO "sqlite_sequence" VALUES('import_list_items',1);
INSERT INTO "sqlite_sequence" VALUES('update_history',1);
COMMIT;
