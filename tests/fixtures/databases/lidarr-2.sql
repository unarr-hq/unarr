PRAGMA foreign_keys = OFF;
PRAGMA user_version = 2;
BEGIN TRANSACTION;
CREATE TABLE album_releases (
    id                       INTEGER PRIMARY KEY,
    foreign_release_id       TEXT NOT NULL UNIQUE,
    album_id                 INTEGER NOT NULL,
    title                    TEXT NOT NULL,
    status                   TEXT NOT NULL,
    duration                 INTEGER NOT NULL DEFAULT 0,
    label                    TEXT,
    disambiguation           TEXT,
    country                  TEXT,
    release_date             TEXT,
    media                    TEXT,
    track_count              INTEGER,
    monitored                INTEGER NOT NULL DEFAULT 0,
    old_foreign_release_ids  TEXT NOT NULL DEFAULT '[]'
);
INSERT INTO "album_releases" VALUES(689,'5de91b82-113c-40ce-a511-a533a6ee9081',56,'Superkala','Official',2502623,'[
  "Atlantic",
  "Lava"
]','','[
  "United States"
]','2002-02-26T00:00:00Z','[
  {
    "number": 1,
    "name": "",
    "format": "CD"
  }
]',10,1,'[]');
INSERT INTO "album_releases" VALUES(1174,'18b05274-94b1-4fef-ad18-619ff64fadae',95,'Franz Ferdinand','Official',2329141,'[
  "Domino"
]','','[
  "Australia"
]','2004-01-01T00:00:00Z','[
  {
    "number": 1,
    "name": "",
    "format": "CD"
  }
]',11,0,'[]');
CREATE TABLE albums (
    id                    INTEGER PRIMARY KEY,
    foreign_album_id      TEXT NOT NULL UNIQUE,
    artist_metadata_id    INTEGER NOT NULL,
    title                 TEXT NOT NULL,
    clean_title           TEXT NOT NULL,
    overview              TEXT,
    disambiguation        TEXT,
    images                TEXT NOT NULL DEFAULT '[]',
    links                 TEXT,
    genres                TEXT,
    ratings               TEXT,
    monitored             INTEGER NOT NULL DEFAULT 1,
    any_release_ok        INTEGER NOT NULL DEFAULT 1,
    profile_id            INTEGER,
    album_type            TEXT NOT NULL,
    secondary_types       TEXT,
    release_date          TEXT,
    added                 TEXT,
    add_options           TEXT,
    last_info_sync        TEXT,
    last_search_time      TEXT,
    old_foreign_album_ids TEXT NOT NULL DEFAULT '[]'
);
INSERT INTO "albums" VALUES(56,'28faaf1a-3fb3-3cfd-9890-26defe74988e',17,'Superkala','superkala','','','[
  {
    "remoteUrl": "https://images.lidarr.audio/cache/https://coverartarchive.org/release/5de91b82-113c-40ce-a511-a533a6ee9081/14902949682-1200.jpg",
    "coverType": "cover",
    "extension": ".jpg"
  }
]','[
  {
    "url": "https://www.wikidata.org/wiki/Q1951676",
    "name": "wikidata"
  }
]','[
  "Alternative Rock",
  "Post-Grunge"
]','{
  "votes": 2,
  "value": 9.0
}',1,1,0,'Album','[]','2002-02-26T00:00:00Z','2026-03-07T15:30:23.6597735Z','{
  "addType": "automatic",
  "searchForNewAlbum": false
}','2026-10-09T11:42:16.0195282Z',NULL,'[]');
INSERT INTO "albums" VALUES(95,'c145ca26-2556-3780-828f-82729de51f7b',35,'Franz Ferdinand','franzferdinand','','','[
  {
    "coverType": "cover",
    "remoteUrl": "https://images.lidarr.audio/cache/https://coverartarchive.org/release/c70124b2-ac47-4589-8141-cc791f808c8f/33786493235-1200.jpg",
    "extension": ".jpg"
  },
  {
    "coverType": "disc",
    "remoteUrl": "https://images.lidarr.audio/cache/https://coverartarchive.org/release/fe44f756-6566-4bd9-be62-3601ea3a11c1/3783751230-1200.jpg",
    "extension": ".jpg"
  }
]','[
  {
    "url": "https://www.discogs.com/master/4334",
    "name": "discogs"
  },
  {
    "url": "https://www.bbc.co.uk/music/reviews/bx8c",
    "name": "bbc"
  },
  {
    "url": "https://www.allmusic.com/album/mw0000328922",
    "name": "allmusic"
  },
  {
    "url": "https://www.wikidata.org/wiki/Q829973",
    "name": "wikidata"
  },
  {
    "url": "http://www.musik-sammler.de/album/52011",
    "name": "musik-sammler"
  },
  {
    "url": "https://rateyourmusic.com/release/album/franz_ferdinand/franz_ferdinand/",
    "name": "rateyourmusic"
  },
  {
    "url": "https://pitchfork.com/reviews/albums/3279-franz-ferdinand/",
    "name": "pitchfork"
  },
  {
    "url": "https://www.indielondon.co.uk/music/cd_franz_ferdinand.html",
    "name": "indielondon"
  },
  {
    "url": "https://www.last.fm/music/Franz\u002BFerdinand/Franz\u002BFerdinand",
    "name": "last"
  }
]','[
  "Indie Rock",
  "New Wave",
  "Post-Punk Revival",
  "Art Rock",
  "Alternative Punk",
  "Dance-Punk",
  "Rock",
  "Dance-Punk Revival"
]','{
  "votes": 15,
  "value": 8.0
}',1,1,0,'Album','[]','2004-02-09T00:00:00Z','2026-03-07T15:31:55.1773301Z','{
  "addType": "automatic",
  "searchForNewAlbum": false
}','2026-11-09T12:06:44.7740716Z',NULL,'[
  "e4aa06cf-1eac-31f4-9ab7-b5aa441e907c",
  "8edcd384-0d37-4f0d-abed-08184daba3a9",
  "1eb53772-d316-40e1-b4e2-7e6e72effbf0"
]');
CREATE TABLE artist_metadata (
    id                     INTEGER PRIMARY KEY,
    foreign_artist_id      TEXT NOT NULL UNIQUE,
    name                   TEXT NOT NULL,
    overview               TEXT,
    disambiguation         TEXT,
    type                   TEXT,
    -- `ArtistStatusType`: 0 continuing, 1 ended.
    status                 INTEGER NOT NULL DEFAULT 0,
    images                 TEXT NOT NULL DEFAULT '[]',
    links                  TEXT,
    genres                 TEXT,
    ratings                TEXT,
    members                TEXT,
    aliases                TEXT NOT NULL DEFAULT '[]',
    old_foreign_artist_ids TEXT NOT NULL DEFAULT '[]'
);
INSERT INTO "artist_metadata" VALUES(17,'cef7cb41-f001-45e7-9e07-335a78232c05','Course of Nature',NULL,'','Group',1,'[]','[
  {
    "url": "https://en.wikipedia.org/wiki/Course_of_Nature",
    "name": "wikipedia"
  },
  {
    "url": "https://rateyourmusic.com/artist/course_of_nature",
    "name": "rateyourmusic"
  },
  {
    "url": "https://www.allmusic.com/artist/mn0000782815",
    "name": "allmusic"
  },
  {
    "url": "https://www.discogs.com/artist/1072899",
    "name": "discogs"
  },
  {
    "url": "https://play.google.com/store/music/artist?id=Awmfudstufp3w3cerlgr5d44a2e",
    "name": "google"
  },
  {
    "url": "https://itunes.apple.com/us/artist/id150750",
    "name": "apple"
  }
]','[
  "Alternative Rock"
]','{
  "votes": 1,
  "value": 8.0
}','[]','[]','[]');
INSERT INTO "artist_metadata" VALUES(35,'aa7a2827-f74b-473c-bd79-03d065835cf7','Franz Ferdinand',NULL,'Scottish rock band','Group',0,'[]','[
  {
    "url": "http://www.franzferdinand.co.uk/",
    "name": "franzferdinand"
  },
  {
    "url": "https://www.discogs.com/artist/170994",
    "name": "discogs"
  },
  {
    "url": "http://www.franzferdinand.net/",
    "name": "franzferdinand"
  },
  {
    "url": "https://www.imdb.com/name/nm1661222/",
    "name": "imdb"
  },
  {
    "url": "https://myspace.com/franzferdinand",
    "name": "myspace"
  },
  {
    "url": "https://www.facebook.com/officialfranzferdinand",
    "name": "facebook"
  },
  {
    "url": "https://www.youtube.com/channel/UCD04ZvyjMam5BaNq7Qn43QQ",
    "name": "youtube"
  },
  {
    "url": "https://www.bbc.co.uk/music/artists/aa7a2827-f74b-473c-bd79-03d065835cf7",
    "name": "bbc"
  },
  {
    "url": "https://www.allmusic.com/artist/mn0000172582",
    "name": "allmusic"
  },
  {
    "url": "https://www.last.fm/music/Franz\u002BFerdinand",
    "name": "last"
  },
  {
    "url": "https://www.wikidata.org/wiki/Q173180",
    "name": "wikidata"
  },
  {
    "url": "https://rateyourmusic.com/artist/franz-ferdinand",
    "name": "rateyourmusic"
  },
  {
    "url": "https://secondhandsongs.com/artist/18999",
    "name": "secondhandsongs"
  },
  {
    "url": "http://viaf.org/viaf/168721284",
    "name": "viaf"
  },
  {
    "url": "https://twitter.com/Franz_Ferdinand",
    "name": "twitter"
  },
  {
    "url": "https://commons.wikimedia.org/wiki/File:Franz-ferdinand-live-2006-tag.jpg",
    "name": "wikimedia"
  },
  {
    "url": "http://muzikum.eu/en/122-5438/franz-ferdinand/lyrics.html",
    "name": "muzikum"
  },
  {
    "url": "http://rightthoughtsrightwords.tumblr.com/",
    "name": "tumblr"
  },
  {
    "url": "https://soundcloud.com/franzferdinand",
    "name": "soundcloud"
  },
  {
    "url": "http://www.worldcat.org/identities/nc-franz%20ferdinand/",
    "name": "worldcat"
  },
  {
    "url": "https://d-nb.info/gnd/6507800-7",
    "name": "d-nb"
  },
  {
    "url": "http://id.loc.gov/authorities/names/no2004019522",
    "name": "loc"
  },
  {
    "url": "https://catalogue.bnf.fr/ark:/12148/cb145855762",
    "name": "bnf"
  },
  {
    "url": "https://www.instagram.com/franz_ferdinand/",
    "name": "instagram"
  },
  {
    "url": "https://open.spotify.com/artist/0XNa1vTidXlvJ2gHSsRi4A",
    "name": "spotify"
  },
  {
    "url": "https://www.songkick.com/artists/323763",
    "name": "songkick"
  },
  {
    "url": "https://www.deezer.com/artist/919",
    "name": "deezer"
  },
  {
    "url": "https://franzferdinand.com/",
    "name": "franzferdinand"
  },
  {
    "url": "https://www.youtube.com/channel/UCrvJwuMaOeKg1Rb062glUJQ",
    "name": "youtube"
  },
  {
    "url": "https://imvdb.com/n/franz-ferdinand",
    "name": "imvdb"
  },
  {
    "url": "https://tidal.com/artist/27439",
    "name": "tidal"
  },
  {
    "url": "https://www.youtube.com/channel/UCnTyZoYYkO7kVDFFUmqllBg",
    "name": "youtube"
  },
  {
    "url": "https://www.bandsintown.com/a/596",
    "name": "bandsintown"
  },
  {
    "url": "https://www.youtube.com/channel/UC02hzkbqEtyTdwRUpNsUnlA",
    "name": "youtube"
  },
  {
    "url": "https://www.whosampled.com/Franz-Ferdinand/",
    "name": "whosampled"
  },
  {
    "url": "https://music.apple.com/gb/artist/6596751",
    "name": "apple"
  },
  {
    "url": "https://music.apple.com/gb/artist/6596751",
    "name": "apple"
  },
  {
    "url": "https://itunes.apple.com/us/artist/id6596751",
    "name": "apple"
  },
  {
    "url": "https://www.musik-sammler.de/artist/franz-ferdinand/",
    "name": "musik-sammler"
  },
  {
    "url": "https://www.junodownload.com/artists/Franz\u002BFerdinand/",
    "name": "junodownload"
  },
  {
    "url": "https://www.qobuz.com/gb-en/interpreter/franz-ferdinand/53199",
    "name": "qobuz"
  },
  {
    "url": "https://www.qobuz.com/gb-en/interpreter/franz-ferdinand/53199",
    "name": "qobuz"
  },
  {
    "url": "https://www.tiktok.com/@officialfranzferdinand",
    "name": "tiktok"
  },
  {
    "url": "https://www.threads.com/@franz_ferdinand",
    "name": "threads"
  },
  {
    "url": "https://jaxsta.com/profile/b6093a83-08b4-4186-bd6c-45f392dd4028",
    "name": "jaxsta"
  },
  {
    "url": "https://franzferdinand.bandcamp.com/",
    "name": "bandcamp"
  },
  {
    "url": "https://www.punk-lyrics.net/band/franz-ferdinand",
    "name": "punk-lyrics"
  },
  {
    "url": "https://music.youtube.com/channel/UC02hzkbqEtyTdwRUpNsUnlA",
    "name": "youtube"
  }
]','[
  "Indie Rock",
  "Post-Punk Revival",
  "Dance-Punk",
  "Art Rock",
  "Alternative Dance",
  "Alternative Rock",
  "Post-Punk",
  "New Wave",
  "Rock",
  "Indietronica",
  "Dance-Rock",
  "Indie Pop",
  "Britpop",
  "Pop"
]','{
  "votes": 16,
  "value": 8.8
}','[]','[
  "Ferdinand, Franz"
]','[]');
CREATE TABLE artists (
    id                  INTEGER PRIMARY KEY,
    artist_metadata_id  INTEGER NOT NULL UNIQUE,
    clean_name          TEXT NOT NULL,
    sort_name           TEXT,
    path                TEXT NOT NULL,
    monitored           INTEGER NOT NULL DEFAULT 1,
    -- `NewItemMonitorTypes`: 0 all, 1 none, 2 new.
    monitor_new_items   INTEGER NOT NULL DEFAULT 0,
    quality_profile_id  INTEGER NOT NULL DEFAULT 0,
    metadata_profile_id INTEGER NOT NULL DEFAULT 0,
    tags                TEXT NOT NULL DEFAULT '[]',
    added               TEXT,
    add_options         TEXT,
    last_info_sync      TEXT
);
INSERT INTO "artists" VALUES(16,17,'coursenature','course nature','/music/Course of Nature',0,0,2,1,'[]','2026-03-07T15:30:23.5779002Z',NULL,'2026-10-09T11:42:15.842858Z');
INSERT INTO "artists" VALUES(27,35,'franzferdinand','franz ferdinand','/music/Franz Ferdinand',1,0,2,1,'[]','2026-03-07T15:31:54.9876956Z',NULL,'2026-11-09T12:06:44.6750334Z');
CREATE TABLE auto_tagging (
    id                        INTEGER PRIMARY KEY,
    name                      TEXT NOT NULL,
    remove_tags_automatically INTEGER NOT NULL DEFAULT 0,
    tags                      TEXT NOT NULL DEFAULT '[]',
    specifications            TEXT NOT NULL DEFAULT '[]'
);
CREATE TABLE blocklist (
    id                INTEGER PRIMARY KEY,
    artist_id         INTEGER NOT NULL,
    album_ids         TEXT NOT NULL DEFAULT '[]',
    source_title      TEXT NOT NULL,
    quality           TEXT NOT NULL,
    date              TEXT NOT NULL,
    published_date    TEXT,
    size              INTEGER,
    -- `DownloadProtocol` by its class name (`UsenetDownloadProtocol`).
    protocol          TEXT,
    indexer           TEXT,
    message           TEXT,
    torrent_info_hash TEXT,
    indexer_flags     INTEGER NOT NULL DEFAULT 0
);
INSERT INTO "blocklist" VALUES(1,27,'[
  1344
]','Franz.Ferdinand-Some.Remixes.of.Hooked.2025.WEB.FLAC.24bit-44.1kHz.Ep-BLOOM','{
  "quality": 21,
  "revision": {
    "version": 1,
    "real": 0,
    "isRepack": false
  }
}','2026-04-12T10:00:07.5653409Z','2026-01-09T18:44:40Z',528798000,'UsenetDownloadProtocol','Indexer','redacted',NULL,0);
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
INSERT INTO "config" VALUES('plexclientidentifier','cf422572-7aa0-49f7-b159-c2681c2e7870');
INSERT INTO "config" VALUES('rijndaelpassphrase','dd0b675a-e6b4-474c-b94a-00a5cf42e610');
CREATE TABLE custom_filters (
    id      INTEGER PRIMARY KEY,
    type    TEXT NOT NULL,
    label   TEXT NOT NULL,
    filters TEXT NOT NULL DEFAULT '[]'
);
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
, name TEXT, items TEXT NOT NULL DEFAULT '[]');
INSERT INTO "delay_profiles" VALUES(1,1,1,'usenet',0,0,2147483647,'[]',1,0,0,'Default','[{"allowed":true,"delay":0,"name":"Usenet","protocol":"UsenetDownloadProtocol"},{"allowed":true,"delay":0,"name":"Torrent","protocol":"TorrentDownloadProtocol"}]');
CREATE TABLE download_history (
    id                 INTEGER PRIMARY KEY,
    event_type         INTEGER NOT NULL,
    artist_id          INTEGER NOT NULL,
    download_id        TEXT NOT NULL,
    source_title       TEXT NOT NULL,
    date               TEXT NOT NULL,
    protocol           TEXT,
    indexer_id         INTEGER,
    download_client_id INTEGER,
    release            TEXT,
    data               TEXT
);
INSERT INTO "download_history" VALUES(34,1,27,'e2606a245b8c2a19e702cb324800ced5','Franz.Ferdinand-Some.Remixes.of.Hooked.2025.WEB.FLAC.24bit-44.1kHz.Ep-BLOOM','2026-04-12T09:12:35.2247301Z','UsenetDownloadProtocol',1,1,'{
  "guid": "2202d40edfb38e47a71edf56ddc09c4ec5038a72611dc2fd960b15704b590faa2202d40ed",
  "title": "Franz.Ferdinand-Some.Remixes.of.Hooked.2025.WEB.FLAC.24bit-44.1kHz.Ep-BLOOM",
  "size": 528798000,
  "downloadUrl": "http://indexer.invalid/d39f35e2d354",
  "infoUrl": "http://indexer.invalid/05b3479c4db1",
  "commentUrl": "http://indexer.invalid/05b3479c4db1",
  "indexerId": 1,
  "indexer": "Indexer",
  "artist": "",
  "album": "",
  "indexerPriority": 25,
  "downloadProtocol": "usenet",
  "publishDate": "2026-01-09T18:44:40Z",
  "languages": [],
  "age": 92,
  "ageHours": 2222.4653450271944,
  "ageMinutes": 133347.92070195166
}','{
  "indexer": "Indexer",
  "downloadClient": "Download client",
  "downloadClientName": "Download client",
  "customFormatScore": "0"
}');
INSERT INTO "download_history" VALUES(35,6,27,'e2606a245b8c2a19e702cb324800ced5','/downloads/Franz.Ferdinand-Some.Remixes.of.Hooked.2025.WEB.FLAC.24bit-44.1kHz.Ep-BLOOM','2026-04-12T09:15:40.9872097Z','UsenetDownloadProtocol',0,1,NULL,'{
  "downloadClient": "Download client",
  "downloadClientName": "Download client",
  "statusMessages": "redacted"
}');
CREATE TABLE extra_files (
    id            INTEGER PRIMARY KEY,
    artist_id     INTEGER NOT NULL,
    album_id      INTEGER NOT NULL,
    track_file_id INTEGER NOT NULL,
    relative_path TEXT NOT NULL,
    extension     TEXT NOT NULL,
    added         TEXT NOT NULL,
    last_updated  TEXT NOT NULL
);
CREATE TABLE history (
    id           INTEGER PRIMARY KEY,
    artist_id    INTEGER NOT NULL,
    album_id     INTEGER NOT NULL,
    track_id     INTEGER NOT NULL DEFAULT 0,
    source_title TEXT NOT NULL,
    date         TEXT NOT NULL,
    quality      TEXT NOT NULL,
    data         TEXT NOT NULL DEFAULT '{}',
    event_type   INTEGER,
    download_id  TEXT
);
INSERT INTO "history" VALUES(34,27,97,16712,'/music/Franz Ferdinand/Right Thoughts, Right Words, Right Action (2013)/Franz Ferdinand - Right Thoughts, Right Words, Right Action - 11 - Bullet (live).flac','2026-04-07T17:46:54.9994571Z','{
  "quality": 21,
  "revision": {
    "version": 1,
    "real": 0,
    "isRepack": false
  }
}','{
  "reason": "Manual",
  "releaseGroup": null,
  "size": "35052330",
  "indexerFlags": "0"
}',5,NULL);
INSERT INTO "history" VALUES(35,27,97,16713,'/music/Franz Ferdinand/Right Thoughts, Right Words, Right Action (2013)/Franz Ferdinand - Right Thoughts, Right Words, Right Action - 12 - No You Girls (live).flac','2026-04-07T17:46:57.871673Z','{
  "quality": 21,
  "revision": {
    "version": 1,
    "real": 0,
    "isRepack": false
  }
}','{
  "reason": "Manual",
  "releaseGroup": null,
  "size": "43406980",
  "indexerFlags": "0"
}',5,NULL);
CREATE TABLE import_list_exclusions (
    id         INTEGER PRIMARY KEY,
    foreign_id TEXT NOT NULL UNIQUE,
    name       TEXT NOT NULL
);
INSERT INTO "import_list_exclusions" VALUES(1,'efa7171d-7c07-40bc-bb2c-5fca971d5ffb','Pearl Jam - DEEP: Ten');
INSERT INTO "import_list_exclusions" VALUES(2,'1fbb070f-5208-40d9-b62b-b2f510110eb0','Pearl Jam - DEEP: No Code');
CREATE TABLE import_list_status (
    provider_id                      INTEGER PRIMARY KEY,
    last_info_sync                   TEXT,
    has_removed_item_since_last_clean INTEGER NOT NULL DEFAULT 0
);
CREATE TABLE lyric_files (
    id            INTEGER PRIMARY KEY,
    artist_id     INTEGER NOT NULL,
    album_id      INTEGER NOT NULL,
    track_file_id INTEGER NOT NULL,
    relative_path TEXT NOT NULL,
    extension     TEXT NOT NULL,
    added         TEXT,
    last_updated  TEXT NOT NULL
);
CREATE TABLE meta (
    key   TEXT PRIMARY KEY,
    value TEXT NOT NULL
);
INSERT INTO "meta" VALUES('sequence.indexer','26');
INSERT INTO "meta" VALUES('sequence.downloadClient','3');
CREATE TABLE metadata_files (
    id            INTEGER PRIMARY KEY,
    artist_id     INTEGER NOT NULL,
    album_id      INTEGER,
    track_file_id INTEGER,
    consumer      TEXT NOT NULL,
    type          INTEGER NOT NULL,
    relative_path TEXT NOT NULL,
    extension     TEXT NOT NULL,
    hash          TEXT,
    added         TEXT,
    last_updated  TEXT NOT NULL
);
CREATE TABLE metadata_profiles (
    id                    INTEGER PRIMARY KEY,
    name                  TEXT NOT NULL UNIQUE,
    primary_album_types   TEXT NOT NULL DEFAULT '[]',
    secondary_album_types TEXT NOT NULL DEFAULT '[]',
    release_statuses      TEXT NOT NULL DEFAULT '[]'
);
INSERT INTO "metadata_profiles" VALUES(1,'Standard','[
  {
    "primaryAlbumType": 2,
    "allowed": false
  },
  {
    "primaryAlbumType": 4,
    "allowed": false
  },
  {
    "primaryAlbumType": 1,
    "allowed": false
  },
  {
    "primaryAlbumType": 3,
    "allowed": false
  },
  {
    "primaryAlbumType": 0,
    "allowed": true
  }
]','[
  {
    "secondaryAlbumType": 0,
    "allowed": true
  },
  {
    "secondaryAlbumType": 3,
    "allowed": false
  },
  {
    "secondaryAlbumType": 2,
    "allowed": false
  },
  {
    "secondaryAlbumType": 7,
    "allowed": false
  },
  {
    "secondaryAlbumType": 9,
    "allowed": false
  },
  {
    "secondaryAlbumType": 6,
    "allowed": false
  },
  {
    "secondaryAlbumType": 4,
    "allowed": false
  },
  {
    "secondaryAlbumType": 8,
    "allowed": false
  },
  {
    "secondaryAlbumType": 10,
    "allowed": false
  },
  {
    "secondaryAlbumType": 1,
    "allowed": true
  },
  {
    "secondaryAlbumType": 11,
    "allowed": false
  }
]','[
  {
    "releaseStatus": 3,
    "allowed": false
  },
  {
    "releaseStatus": 1,
    "allowed": false
  },
  {
    "releaseStatus": 0,
    "allowed": true
  },
  {
    "releaseStatus": 2,
    "allowed": false
  }
]');
INSERT INTO "metadata_profiles" VALUES(2,'None','[
  {
    "primaryAlbumType": 2,
    "allowed": false
  },
  {
    "primaryAlbumType": 4,
    "allowed": false
  },
  {
    "primaryAlbumType": 1,
    "allowed": false
  },
  {
    "primaryAlbumType": 3,
    "allowed": false
  },
  {
    "primaryAlbumType": 0,
    "allowed": false
  }
]','[
  {
    "secondaryAlbumType": 0,
    "allowed": false
  },
  {
    "secondaryAlbumType": 3,
    "allowed": false
  },
  {
    "secondaryAlbumType": 2,
    "allowed": false
  },
  {
    "secondaryAlbumType": 7,
    "allowed": false
  },
  {
    "secondaryAlbumType": 9,
    "allowed": false
  },
  {
    "secondaryAlbumType": 6,
    "allowed": false
  },
  {
    "secondaryAlbumType": 4,
    "allowed": false
  },
  {
    "secondaryAlbumType": 8,
    "allowed": false
  },
  {
    "secondaryAlbumType": 10,
    "allowed": false
  },
  {
    "secondaryAlbumType": 1,
    "allowed": false
  },
  {
    "secondaryAlbumType": 11,
    "allowed": false
  }
]','[
  {
    "releaseStatus": 3,
    "allowed": false
  },
  {
    "releaseStatus": 1,
    "allowed": false
  },
  {
    "releaseStatus": 0,
    "allowed": false
  },
  {
    "releaseStatus": 2,
    "allowed": false
  }
]');
CREATE TABLE naming_config (
    id                       INTEGER PRIMARY KEY CHECK (id = 1),
    rename_tracks            INTEGER NOT NULL DEFAULT 0,
    replace_illegal_characters INTEGER NOT NULL DEFAULT 1,
    colon_replacement_format INTEGER NOT NULL DEFAULT 4,
    standard_track_format    TEXT,
    multi_disc_track_format  TEXT,
    artist_folder_format     TEXT
);
INSERT INTO "naming_config" VALUES(1,0,1,4,'{Album Title} ({Release Year})/{Artist Name} - {Album Title} - {track:00} - {Track Title}','{Album Title} ({Release Year})/{Medium Format} {medium:00}/{Artist Name} - {Album Title} - {track:00} - {Track Title}','{Artist Name}');
CREATE TABLE pending_releases (
    id                 INTEGER PRIMARY KEY,
    artist_id          INTEGER NOT NULL,
    title              TEXT NOT NULL,
    added              TEXT NOT NULL,
    release            TEXT NOT NULL,
    parsed_album_info  TEXT NOT NULL,
    reason             INTEGER NOT NULL DEFAULT 0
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
INSERT INTO "providers" VALUES('indexer',1,'Newznab 1','Newznab','NewznabSettings','{"apiKey":"5f968810722ad6e4b064a58cac9e1d50","apiPath":"/api","baseUrl":"http://newznab.invalid:9696/","categories":[3000,3010,3030,3040]}','[]','{"downloadClientId":1,"enableAutomaticSearch":true,"enableInteractiveSearch":true,"enableRss":true,"priority":10}');
INSERT INTO "providers" VALUES('indexer',2,'Newznab 2','Newznab','NewznabSettings','{"apiKey":"5f968810722ad6e4b064a58cac9e1d50","apiPath":"/api","baseUrl":"http://newznab.invalid:9696/","categories":[3000,3010,3030,3040,3060,3050]}','[]','{"downloadClientId":1,"enableAutomaticSearch":true,"enableInteractiveSearch":true,"enableRss":false,"priority":40}');
CREATE TABLE quality_definitions (
    id             INTEGER PRIMARY KEY,
    quality_id     INTEGER NOT NULL UNIQUE,
    title          TEXT NOT NULL,
    min_size       REAL,
    max_size       REAL,
    preferred_size REAL
);
INSERT INTO "quality_definitions" VALUES(1,0,'Unknown',0.0,350.0,195.0);
INSERT INTO "quality_definitions" VALUES(2,32,'MP3-8',0.0,10.0,5.0);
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
INSERT INTO "quality_profiles" VALUES(1,'Any',0,0,'[{"quality":0,"items":[],"allowed":true},{"id":1000,"name":"Trash Quality Lossy","items":[{"quality":32,"items":[],"allowed":true},{"quality":31,"items":[],"allowed":true},{"quality":30,"items":[],"allowed":true},{"quality":29,"items":[],"allowed":true},{"quality":28,"items":[],"allowed":true},{"quality":27,"items":[],"allowed":true},{"quality":26,"items":[],"allowed":true},{"quality":25,"items":[],"allowed":true},{"quality":24,"items":[],"allowed":true}],"allowed":true},{"id":1001,"name":"Poor Quality Lossy","items":[{"quality":23,"items":[],"allowed":true},{"quality":33,"items":[],"allowed":true},{"quality":22,"items":[],"allowed":true},{"quality":19,"items":[],"allowed":true},{"quality":5,"items":[],"allowed":true}],"allowed":true},{"id":1002,"name":"Low Quality Lossy","items":[{"quality":1,"items":[],"allowed":true},{"quality":18,"items":[],"allowed":true},{"quality":9,"items":[],"allowed":true},{"quality":20,"items":[],"allowed":true},{"quality":34,"items":[],"allowed":true}],"allowed":true},{"id":1003,"name":"Mid Quality Lossy","items":[{"quality":17,"items":[],"allowed":true},{"quality":8,"items":[],"allowed":true},{"quality":3,"items":[],"allowed":true},{"quality":16,"items":[],"allowed":true},{"quality":10,"items":[],"allowed":true}],"allowed":true},{"id":1004,"name":"High Quality Lossy","items":[{"quality":2,"items":[],"allowed":true},{"quality":12,"items":[],"allowed":true},{"quality":4,"items":[],"allowed":true},{"quality":15,"items":[],"allowed":true},{"quality":11,"items":[],"allowed":true},{"quality":14,"items":[],"allowed":true}],"allowed":true},{"id":1005,"name":"Lossless","items":[{"quality":6,"items":[],"allowed":true},{"quality":7,"items":[],"allowed":true},{"quality":35,"items":[],"allowed":true},{"quality":36,"items":[],"allowed":true},{"quality":21,"items":[],"allowed":true},{"quality":37,"items":[],"allowed":true}],"allowed":true},{"quality":13,"items":[],"allowed":false}]','[]',0,0,1);
INSERT INTO "quality_profiles" VALUES(2,'Lossless',1005,1,'[{"quality":0,"items":[],"allowed":false},{"id":1000,"name":"Trash Quality Lossy","items":[{"quality":32,"items":[],"allowed":false},{"quality":31,"items":[],"allowed":false},{"quality":30,"items":[],"allowed":false},{"quality":29,"items":[],"allowed":false},{"quality":28,"items":[],"allowed":false},{"quality":27,"items":[],"allowed":false},{"quality":26,"items":[],"allowed":false},{"quality":25,"items":[],"allowed":false},{"quality":24,"items":[],"allowed":false}],"allowed":false},{"id":1001,"name":"Poor Quality Lossy","items":[{"quality":23,"items":[],"allowed":false},{"quality":33,"items":[],"allowed":false},{"quality":22,"items":[],"allowed":false},{"quality":19,"items":[],"allowed":false},{"quality":5,"items":[],"allowed":false}],"allowed":false},{"id":1002,"name":"Low Quality Lossy","items":[{"quality":1,"items":[],"allowed":false},{"quality":18,"items":[],"allowed":false},{"quality":9,"items":[],"allowed":false},{"quality":20,"items":[],"allowed":false},{"quality":34,"items":[],"allowed":false}],"allowed":false},{"id":1003,"name":"Mid Quality Lossy","items":[{"quality":17,"items":[],"allowed":false},{"quality":8,"items":[],"allowed":false},{"quality":3,"items":[],"allowed":false},{"quality":16,"items":[],"allowed":false},{"quality":10,"items":[],"allowed":false}],"allowed":false},{"id":1004,"name":"High Quality Lossy","items":[{"quality":2,"items":[],"allowed":false},{"quality":12,"items":[],"allowed":false},{"quality":4,"items":[],"allowed":false},{"quality":15,"items":[],"allowed":false},{"quality":11,"items":[],"allowed":false},{"quality":14,"items":[],"allowed":false}],"allowed":false},{"id":1005,"name":"Lossless","items":[{"quality":6,"items":[],"allowed":true},{"quality":7,"items":[],"allowed":true},{"quality":35,"items":[],"allowed":true},{"quality":36,"items":[],"allowed":true},{"quality":21,"items":[],"allowed":true},{"quality":37,"items":[],"allowed":true}],"allowed":true},{"quality":13,"items":[],"allowed":false}]','[]',0,0,1);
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
, name TEXT, default_metadata_profile_id INTEGER NOT NULL DEFAULT 0, default_quality_profile_id INTEGER NOT NULL DEFAULT 0, default_monitor_option INTEGER NOT NULL DEFAULT 0, default_new_item_monitor_option INTEGER NOT NULL DEFAULT 0, default_tags TEXT NOT NULL DEFAULT '[]');
INSERT INTO "root_folders" VALUES(1,'/music','Music',1,2,0,0,'[]');
CREATE TABLE scheduled_tasks (
    id               INTEGER PRIMARY KEY,
    type_name        TEXT NOT NULL UNIQUE,
    interval_minutes INTEGER NOT NULL,
    last_execution   TEXT,
    last_start_time  TEXT
);
INSERT INTO "scheduled_tasks" VALUES(1,'NzbDrone.Core.Download.RefreshMonitoredDownloadsCommand',1,'2026-12-06T09:59:17.000000Z','2026-12-06T09:59:17.000000Z');
INSERT INTO "scheduled_tasks" VALUES(2,'NzbDrone.Core.Messaging.Commands.MessagingCleanupCommand',5,'2026-12-06T09:58:17.000000Z','2026-12-06T09:58:17.000000Z');
CREATE TABLE sequences (
    name  TEXT PRIMARY KEY,
    value INTEGER NOT NULL
);
INSERT INTO "sequences" VALUES('metadata_profiles',2);
INSERT INTO "sequences" VALUES('artist_metadata',375);
CREATE TABLE tags (
    id    INTEGER PRIMARY KEY,
    label TEXT NOT NULL UNIQUE
);
CREATE TABLE track_files (
    id                 INTEGER PRIMARY KEY,
    album_id           INTEGER NOT NULL,
    path               TEXT NOT NULL UNIQUE,
    size               INTEGER NOT NULL DEFAULT 0,
    quality            TEXT NOT NULL,
    scene_name         TEXT,
    release_group      TEXT,
    media_info         TEXT,
    date_added         TEXT NOT NULL,
    modified           TEXT NOT NULL,
    original_file_path TEXT,
    indexer_flags      INTEGER NOT NULL DEFAULT 0
);
INSERT INTO "track_files" VALUES(35,96,'/music/Franz Ferdinand/Hits to the Head (2022)/Franz Ferdinand - Hits to the Head - 01 - Darts of Pleasure.flac',69661293,'{
  "quality": 21,
  "revision": {
    "version": 1,
    "real": 0,
    "isRepack": false
  }
}',NULL,NULL,'{
  "audioFormat": "Flac Audio",
  "audioBitrate": 3055,
  "audioChannels": 2,
  "audioBits": 24,
  "audioSampleRate": 96000
}','2026-03-07T15:43:58.5135572Z','2026-03-07T15:03:37.1341558Z',NULL,0);
INSERT INTO "track_files" VALUES(42,158,'/music/Nothing But Thieves/Broken Machine (1)/Nothing But Thieves - Broken Machine - 01 - I Was Just a Kid.flac',59655155,'{
  "quality": 21,
  "revision": {
    "version": 1,
    "real": 0,
    "isRepack": false
  }
}',NULL,NULL,'{
  "audioFormat": "Flac Audio",
  "audioBitrate": 1747,
  "audioChannels": 2,
  "audioBits": 24,
  "audioSampleRate": 44100
}','2026-03-07T15:43:58.5934231Z','2026-03-07T15:08:04.6301558Z',NULL,0);
CREATE TABLE tracks (
    id                        INTEGER PRIMARY KEY,
    foreign_track_id          TEXT NOT NULL UNIQUE,
    foreign_recording_id      TEXT NOT NULL,
    album_release_id          INTEGER NOT NULL,
    artist_metadata_id        INTEGER NOT NULL,
    title                     TEXT,
    explicit                  INTEGER NOT NULL DEFAULT 0,
    track_file_id             INTEGER NOT NULL DEFAULT 0,
    ratings                   TEXT,
    duration                  INTEGER NOT NULL DEFAULT 0,
    medium_number             INTEGER NOT NULL DEFAULT 0,
    absolute_track_number     INTEGER NOT NULL DEFAULT 0,
    track_number              TEXT,
    old_foreign_recording_ids TEXT NOT NULL DEFAULT '[]',
    old_foreign_track_ids     TEXT NOT NULL DEFAULT '[]'
);
INSERT INTO "tracks" VALUES(9426,'682b8451-3623-3d31-961f-19bef3be925d','4dfa590c-f2c0-4cca-aa12-efd063c53379',689,17,'Wall of Shame',0,207,'{
  "votes": 0,
  "value": 0
}',242333,1,1,'1','[]','[]');
INSERT INTO "tracks" VALUES(9427,'bff802eb-a80e-3e52-9e15-958db12fd2e9','0ebb01b7-bbe0-49da-88a3-4cb920de98fb',689,17,'Caught in the Sun',0,501,'{
  "votes": 0,
  "value": 0
}',290000,1,2,'2','[]','[]');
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
INSERT INTO "users" VALUES(2,'d33c7765-bef4-450b-8f40-103f4a76e17e','unarr','nHayRthw9Jo0KD9cyGYCIguaEVvQAZTsMV/9UC50Qsg=','xuVxCuRMCHKHZF8Cvj/6kA==',10000);
CREATE INDEX albums_artist_metadata ON albums (artist_metadata_id, release_date);
CREATE INDEX albums_release_date ON albums (release_date);
CREATE INDEX album_releases_album ON album_releases (album_id, monitored);
CREATE INDEX tracks_album_release ON tracks (album_release_id);
CREATE INDEX tracks_track_file ON tracks (track_file_id);
CREATE INDEX track_files_album ON track_files (album_id);
CREATE INDEX history_date ON history (date);
CREATE INDEX history_artist ON history (artist_id, date);
CREATE INDEX history_album ON history (album_id, date);
CREATE INDEX history_download_id ON history (download_id);
CREATE INDEX download_history_download_id ON download_history (download_id);
CREATE INDEX tracks_recording ON tracks (foreign_recording_id);
DELETE FROM "sqlite_sequence";
INSERT INTO "sqlite_sequence" VALUES('update_history',1);
COMMIT;
