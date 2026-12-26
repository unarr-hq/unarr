//! Lidarr's searches on a library of some size (issue #140): a few dozen
//! artists with aliases, one with a long discography, and a few hundred
//! releases as the indexers would list them. Fake data only, made here.

use chrono::{DateTime, TimeZone, Utc};
use unarr_core::indexers::rss::ReleaseInfo;
use unarr_core::model::{Protocol, QualityModel};
use unarr_core::music::decision::{
    self, library_albums, BatchLookup, MusicCatalog, MusicDecision, MusicSearch, QueuedAlbum,
    StoreMusicLookup,
};
use unarr_core::music::parser::clean_artist_name;
use unarr_core::music::store;
use unarr_core::{Db, Personality};

/// A small deterministic generator, so the library is the same each run.
struct Lcg(u64);

impl Lcg {
    fn next(&mut self) -> u64 {
        self.0 = self
            .0
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        self.0 >> 33
    }

    fn below(&mut self, n: u64) -> u64 {
        self.next() % n
    }
}

const WORDS: &[&str] = &[
    "Silver", "Lantern", "Echo", "River", "Glass", "Hollow", "Crimson", "Northern", "Velvet", "Static",
    "Paper", "Engine", "Winter", "Orchard", "Signal", "Harbor", "Ember", "Cobalt", "Meadow", "Atlas",
];

/// The searched artist: the one with the long discography.
pub const SEARCHED_ARTIST: &str = "The Silver Lanterns";
const ARTISTS: usize = 40;
const LONG_DISCOGRAPHY: usize = 200;
const ALBUMS_PER_ARTIST: usize = 8;
const RELEASES_PER_ALBUM: usize = 3;
const TRACKS_PER_RELEASE: usize = 10;

fn now() -> DateTime<Utc> {
    Utc.with_ymd_and_hms(2026, 12, 12, 8, 0, 0).unwrap()
}

fn artist_name(i: usize) -> String {
    if i == 0 {
        return SEARCHED_ARTIST.to_string();
    }
    format!("{} {}", WORDS[i % WORDS.len()], WORDS[(i * 7 + 3) % WORDS.len()]) + &format!(" {i}")
}

fn album_title(artist: usize, album: usize) -> String {
    format!(
        "{} {} {}",
        WORDS[(artist + album) % WORDS.len()],
        WORDS[(album * 3 + 1) % WORDS.len()],
        album + 1
    )
}

fn album_year(album: usize) -> i64 {
    1970 + (album as i64 % 55)
}

/// An artist's metadata id: apart from its own id, so that a lookup keyed
/// by the one where the other is meant finds nothing.
fn metadata_id(artist_id: i64) -> i64 {
    artist_id + 1000
}

/// The id of album `b` of artist `a` (by index), as `build_library` numbers
/// them.
fn album_id_of(a: usize, b: usize) -> i64 {
    if a == 0 {
        b as i64 + 1
    } else {
        (LONG_DISCOGRAPHY + (a - 1) * ALBUMS_PER_ARTIST + b) as i64 + 1
    }
}

const FLAC: &str = r#"{"quality": 6, "revision": {"version": 1, "real": 0, "isRepack": false}}"#;
const MP3_320: &str = r#"{"quality": 4, "revision": {"version": 1, "real": 0, "isRepack": false}}"#;

/// The library: artists with aliases, albums with releases and tracks,
/// files for half of the long discography's albums; and, aimed at some of
/// the releases `listed()` makes, blocklist rows (by torrent hash, by
/// usenet title and date), history (recent grabs, a grab imported at
/// another quality), pending releases and a delay on usenet, so that each
/// of the specifications reading them rejects some. Returns the id of an
/// album of the searched artist.
pub fn build_library(db: &Db) -> i64 {
    db.call_blocking(|conn| {
        unarr_core::music::defaults::ensure(conn)?;
        // "Standard" upgrades, so that the upgrade and cutoff checks weigh.
        conn.execute("UPDATE quality_profiles SET upgrade_allowed = 1 WHERE id = 3", [])?;
        let tx = conn.transaction()?;
        let mut rng = Lcg(140);
        let (mut album_id, mut release_id, mut track_id, mut file_id) = (0i64, 0i64, 0i64, 0i64);
        for a in 0..ARTISTS {
            let id = a as i64 + 1;
            let name = artist_name(a);
            let aliases: Vec<String> = (0..4).map(|k| format!("{name} alias {k}")).collect();
            tx.execute(
                "INSERT INTO artist_metadata (id, foreign_artist_id, name, aliases) VALUES (?1, ?2, ?3, ?4)",
                rusqlite::params![
                    metadata_id(id),
                    format!("artist-{id}"),
                    name,
                    serde_json::to_string(&aliases)?
                ],
            )?;
            tx.execute(
                "INSERT INTO artists (id, artist_metadata_id, clean_name, path, quality_profile_id,
                    metadata_profile_id, added) VALUES (?1, ?5, ?2, ?3, ?4, 1, '2020-01-01T00:00:00Z')",
                rusqlite::params![
                    id,
                    clean_artist_name(&name).to_lowercase(),
                    format!("/music/{id}"),
                    3 - (a as i64 % 3),
                    metadata_id(id)
                ],
            )?;
            let albums = if a == 0 { LONG_DISCOGRAPHY } else { ALBUMS_PER_ARTIST };
            for b in 0..albums {
                album_id += 1;
                let title = album_title(a, b);
                let year = album_year(b);
                tx.execute(
                    "INSERT INTO albums (id, foreign_album_id, artist_metadata_id, title, clean_title,
                        album_type, release_date, monitored, secondary_types)
                     VALUES (?1, ?2, ?3, ?4, ?5, 'Album', ?6, 1, '[]')",
                    rusqlite::params![
                        album_id,
                        format!("album-{album_id}"),
                        metadata_id(id),
                        title,
                        clean_artist_name(&title),
                        format!("{year}-06-15T00:00:00Z")
                    ],
                )?;
                let with_files = a == 0 && b % 2 == 0;
                for r in 0..RELEASES_PER_ALBUM {
                    release_id += 1;
                    tx.execute(
                        "INSERT INTO album_releases (id, foreign_release_id, album_id, title, status,
                            duration, release_date, track_count, monitored)
                         VALUES (?1, ?2, ?3, ?4, 'Official', ?5, ?6, ?7, ?8)",
                        rusqlite::params![
                            release_id,
                            format!("release-{release_id}"),
                            album_id,
                            title,
                            2_400_000 + rng.below(1_200_000) as i64,
                            format!("{}-06-15T00:00:00Z", year + r as i64),
                            TRACKS_PER_RELEASE as i64,
                            r == 0
                        ],
                    )?;
                    for t in 0..TRACKS_PER_RELEASE {
                        track_id += 1;
                        let file = if with_files && r == 0 {
                            file_id += 1;
                            tx.execute(
                                "INSERT INTO track_files (id, album_id, path, size, quality, date_added, modified)
                                 VALUES (?1, ?2, ?3, 30000000, ?4, '2021-01-01T00:00:00Z', '2021-01-01T00:00:00Z')",
                                rusqlite::params![
                                    file_id,
                                    album_id,
                                    format!("/music/{id}/{album_id}/{t}.flac"),
                                    // MP3-320 for some, FLAC for others: some
                                    // releases are upgrades, some are not.
                                    format!(
                                        r#"{{"quality": {}, "revision": {{"version": 1, "real": 0, "isRepack": false}}}}"#,
                                        if b % 4 == 0 { 4 } else { 6 }
                                    )
                                ],
                            )?;
                            file_id
                        } else {
                            0
                        };
                        tx.execute(
                            "INSERT INTO tracks (id, foreign_track_id, foreign_recording_id, album_release_id,
                                artist_metadata_id, title, track_file_id, absolute_track_number)
                             VALUES (?1, ?2, ?2, ?3, ?4, ?5, ?6, ?7)",
                            rusqlite::params![
                                track_id,
                                format!("track-{track_id}"),
                                release_id,
                                metadata_id(id),
                                format!("Track {t}"),
                                file,
                                t as i64 + 1
                            ],
                        )?;
                    }
                }
                if a == 0 && b % 5 == 0 {
                    tx.execute(
                        "INSERT INTO history (artist_id, album_id, source_title, date, quality, event_type, download_id)
                         VALUES (?1, ?2, ?3, ?4, ?5, 1, ?6)",
                        rusqlite::params![
                            id,
                            album_id,
                            format!("{} - {} ({}) [MP3 320]", artist_name(a), album_title(a, b), album_year(b)),
                            "2026-12-11T20:00:00Z",
                            MP3_320,
                            format!("dl-{album_id}")
                        ],
                    )?;
                }
            }
        }
        aim_at_releases(&tx)?;
        tx.commit()?;
        Ok(())
    })
    .unwrap();
    // The searched album: one of the long discography with files.
    5
}

fn date(d: DateTime<Utc>) -> String {
    d.format("%Y-%m-%dT%H:%M:%SZ").to_string()
}

/// The rows aimed at `listed()`'s releases, each by the artist and the
/// album it was made for.
fn aim_at_releases(tx: &unarr_core::sql::Transaction) -> anyhow::Result<()> {
    let mut pending = 0i64;
    for (n, (r, aim)) in listed().into_iter().enumerate() {
        let Some((artist, album)) = aim else { continue };
        if r.protocol == Protocol::Torrent && r.info_hash.is_some() && n % 2 == 0 {
            tx.execute(
                "INSERT INTO blocklist (artist_id, album_ids, source_title, quality, date, protocol,
                    indexer, torrent_info_hash)
                 VALUES (?1, ?2, 'Something else entirely', ?3, '2026-12-01T00:00:00Z',
                    'TorrentDownloadProtocol', 'Another Indexer', ?4)",
                rusqlite::params![
                    artist,
                    format!("[{album}]"),
                    FLAC,
                    r.info_hash.as_deref().map(str::to_lowercase)
                ],
            )?;
        }
        if r.protocol == Protocol::Usenet && n % 4 == 0 {
            tx.execute(
                "INSERT INTO blocklist (artist_id, album_ids, source_title, quality, date, published_date,
                    protocol, indexer)
                 VALUES (?1, ?2, ?3, ?4, '2026-12-01T00:00:00Z', ?5, 'UsenetDownloadProtocol', ?6)",
                rusqlite::params![
                    artist,
                    format!("[{album}]"),
                    format!("{} (repost)", r.title),
                    FLAC,
                    date(r.publish_date),
                    r.indexer
                ],
            )?;
        }
        // A recent grab at FLAC: the history check (RSS) rejects what is
        // not better.
        if n % 3 == 1 {
            tx.execute(
                "INSERT INTO history (artist_id, album_id, source_title, date, quality, event_type, download_id)
                 VALUES (?1, ?2, ?3, ?4, ?5, 1, ?6)",
                rusqlite::params![
                    artist,
                    album,
                    format!("{} [grabbed]", r.title),
                    date(now() - chrono::Duration::hours(2)),
                    FLAC,
                    format!("recent-{n}")
                ],
            )?;
        }
        // Grabbed by this very title and imported at another quality:
        // already imported (an album with files).
        if n % 5 == 2 {
            for (event, quality, hours) in [(1, MP3_320, 72), (8, FLAC, 70)] {
                tx.execute(
                    "INSERT INTO history (artist_id, album_id, source_title, date, quality, event_type, download_id)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                    rusqlite::params![
                        artist,
                        album,
                        r.title,
                        date(now() - chrono::Duration::hours(hours)),
                        quality,
                        event,
                        format!("imported-{n}")
                    ],
                )?;
            }
        }
        // Pending for long enough that the delay lets a new release of the
        // album through; not the searched artist's, whose releases the
        // delay then holds.
        if artist != 1 && n % 6 == 3 {
            pending += 1;
            let held = ReleaseInfo {
                guid: format!("pending-{n}"),
                title: format!("{} [held]", r.title),
                publish_date: now() - chrono::Duration::days(60),
                ..r.clone()
            };
            tx.execute(
                "INSERT INTO pending_releases (id, artist_id, title, added, release, parsed_album_info, reason)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, 0)",
                rusqlite::params![
                    pending,
                    artist,
                    held.title,
                    date(now() - chrono::Duration::days(59)),
                    serde_json::to_string(&held)?,
                    serde_json::json!({ "albumIds": [album] }).to_string()
                ],
            )?;
        }
    }
    // Thirty days on usenet, the highest quality held too: the RSS sync
    // holds what is newer, unless an older release of the album is pending.
    tx.execute(
        "UPDATE delay_profiles SET items = ?1, bypass_if_highest_quality = 0",
        [serde_json::json!([
            {"name": "Usenet", "protocol": "UsenetDownloadProtocol", "allowed": true, "delay": 43200},
            {"name": "Torrent", "protocol": "TorrentDownloadProtocol", "allowed": true, "delay": 0}
        ])
        .to_string()],
    )?;
    Ok(())
}

/// What a few mock indexers answer to the search of an album of the long
/// discography: its releases and those of the artist's other albums, of
/// other artists of the library (by name, by alias, misspelt), of artists
/// not in it, discographies, and titles that do not parse.
pub fn releases() -> Vec<ReleaseInfo> {
    listed().into_iter().map(|(r, _)| r).collect()
}

/// `releases()`, each with the artist and the album it was made for (ids),
/// when it was made for one of the library.
fn listed() -> Vec<(ReleaseInfo, Option<(i64, i64)>)> {
    let mut rng = Lcg(2026);
    let mut out = Vec::new();
    let formats = [
        "[FLAC]",
        "[MP3 320]",
        "(2019) FLAC 24bit",
        "[MP3 V0]",
        "WEB FLAC",
        "[AAC 256]",
    ];
    let mut push = |title: String, aim: Option<(usize, usize)>, rng: &mut Lcg| {
        let n = out.len();
        let indexer = (n % 16) as i64 + 1;
        let torrent = n % 3 != 0;
        let release = ReleaseInfo {
            guid: format!("guid-{n}"),
            title,
            size: (50 + rng.below(900) as i64) * 1024 * 1024,
            download_url: Some(format!("http://indexer.invalid/{n}.torrent")),
            indexer_id: indexer,
            indexer: format!("Mock Indexer {indexer}"),
            indexer_priority: 25,
            protocol: if torrent {
                Protocol::Torrent
            } else {
                Protocol::Usenet
            },
            // Usenet's within sixty days: half of them within the delay.
            publish_date: now()
                - chrono::Duration::hours(rng.below(24 * if torrent { 400 } else { 60 }) as i64),
            seeders: torrent.then(|| rng.below(200) as i64),
            peers: torrent.then(|| rng.below(300) as i64),
            info_hash: (torrent && n % 5 == 0).then(|| format!("{n:040X}")),
            ..ReleaseInfo::default()
        };
        let aim = aim.map(|(a, b)| (a as i64 + 1, album_id_of(a, b)));
        out.push((release, aim));
    };
    // The searched artist's albums: the searched one many times, and others.
    for k in 0..180 {
        let album = if k % 3 == 0 {
            4
        } else {
            rng.below(LONG_DISCOGRAPHY as u64) as usize
        };
        let f = formats[k % formats.len()];
        push(
            format!(
                "{} - {} ({}) {f}",
                SEARCHED_ARTIST,
                album_title(0, album),
                album_year(album)
            ),
            Some((0, album)),
            &mut rng,
        );
    }
    // Its name spelt otherwise, and without "The".
    for k in 0..30 {
        let album = rng.below(LONG_DISCOGRAPHY as u64) as usize;
        let name = if k % 2 == 0 {
            "Silver Lanterns"
        } else {
            "The Silvr Lanterns"
        };
        push(
            format!("{name} - {} {} [FLAC]", album_title(0, album), album_year(album)),
            Some((0, album)),
            &mut rng,
        );
    }
    // Discographies.
    for k in 0..10 {
        push(
            format!("{SEARCHED_ARTIST} - Discography {}-{} [FLAC]", 1970 + k, 2000 + k),
            Some((0, k)),
            &mut rng,
        );
    }
    // Other artists of the library, by name and by alias, and misspelt.
    for k in 0..50 {
        let a = 1 + rng.below(ARTISTS as u64 - 1) as usize;
        let b = rng.below(ALBUMS_PER_ARTIST as u64) as usize;
        let name = match k % 3 {
            0 => artist_name(a),
            1 => format!("{} alias {}", artist_name(a), k % 4),
            _ => artist_name(a).replacen('e', "a", 1),
        };
        push(
            format!("{name} - {} ({}) [MP3 320]", album_title(a, b), album_year(b)),
            Some((a, b)),
            &mut rng,
        );
    }
    // Artists not in the library.
    for k in 0..30 {
        push(
            format!(
                "Unknown Ensemble {k} - {} ({}) [FLAC]",
                album_title(k, k),
                1990 + k
            ),
            None,
            &mut rng,
        );
    }
    // Titles that do not parse.
    for word in &WORDS[..10] {
        push(word.to_string(), None, &mut rng);
    }
    out
}

/// The search the album search builds (`MusicSearchService::album_search`).
pub fn album_search(db: &Db, album_id: i64) -> MusicSearch {
    db.call_blocking(move |conn| {
        let album = store::get_album(conn, album_id)?.unwrap();
        let artist = store::get_artist(conn, album.artist_id)?.unwrap();
        let albums = library_albums(conn, vec![album.clone()])?;
        Ok(MusicSearch {
            album_title: Some(album.title.clone()),
            artist: artist.into(),
            albums: albums.into(),
            user_invoked: true,
            interactive: true,
        })
    })
    .unwrap()
}

/// A decision as the golden keeps it.
fn summary(d: &MusicDecision) -> String {
    format!(
        "{} | artist {:?} | albums {:?} | {}",
        d.remote.release.title,
        d.remote.artist.as_ref().map(|a| a.id),
        d.remote.album_ids(),
        if d.rejections.is_empty() {
            "approved".to_string()
        } else {
            d.rejections
                .iter()
                .map(|r| format!("{:?}: {}", r.kind, r.message))
                .collect::<Vec<_>>()
                .join("; ")
        }
    )
}

fn summaries(decisions: &[MusicDecision]) -> Vec<String> {
    decisions.iter().map(summary).collect()
}

/// The download queue: the searched album and another, at FLAC.
fn queue() -> Vec<QueuedAlbum> {
    let flac = QualityModel {
        quality_id: 6,
        version: 1,
        real: 0,
        is_repack: false,
    };
    vec![
        QueuedAlbum {
            artist_id: 1,
            album_ids: vec![5],
            quality: flac,
            size: 300 * 1024 * 1024,
            failed_pending: false,
        },
        QueuedAlbum {
            artist_id: 2,
            album_ids: vec![album_id_of(1, 0), album_id_of(1, 1)],
            quality: flac,
            size: 300 * 1024 * 1024,
            failed_pending: false,
        },
    ]
}

/// The decisions as the database thread made them before #140: the
/// lookup that reads as the specifications ask.
fn decide_on_the_thread(
    db: &Db,
    releases: Vec<ReleaseInfo>,
    search: Option<MusicSearch>,
) -> Vec<MusicDecision> {
    db.call_blocking(move |conn| {
        let catalog = MusicCatalog::load(conn, now())?.with_queue(queue());
        let lookup = StoreMusicLookup::new(conn);
        Ok(decision::decide(
            &catalog,
            &lookup,
            &releases,
            search.as_ref(),
            false,
        ))
    })
    .unwrap()
}

/// The decisions as the search service makes them: on what the batch's
/// lookup reads, outside the database thread.
fn decide_in_a_batch(db: &Db, releases: &[ReleaseInfo], search: Option<&MusicSearch>) -> Vec<MusicDecision> {
    let (catalog, lookup) = BatchLookup::load(db, now(), search).unwrap();
    decision::decide(&catalog.with_queue(queue()), &lookup, releases, search, false)
}

/// The goldens: the decisions on this library of the interactive search
/// and of an RSS sync, one line each (`summary`), as the engine made them
/// at `9453259`, before #140, on the database thread.
const SEARCH_GOLDEN: &str = include_str!("../../../tests/fixtures/lidarr/search-scale/search.txt");
const RSS_GOLDEN: &str = include_str!("../../../tests/fixtures/lidarr/search-scale/rss.txt");

/// The interactive search and the RSS sync decide as before #140, by
/// either lookup; and the goldens hold what each of the specifications
/// that read the library rejects, so that a lookup reading the wrong rows
/// would change them.
#[test]
fn the_decisions_are_those_made_before() {
    let db = Db::open_in_memory_for(Personality::Lidarr).unwrap();
    let album = build_library(&db);
    let search = album_search(&db, album);
    let releases = releases();

    let started = std::time::Instant::now();
    let before = decide_on_the_thread(&db, releases.clone(), Some(search.clone()));
    let on_the_thread = started.elapsed();
    let started = std::time::Instant::now();
    let batch = decide_in_a_batch(&db, &releases, Some(&search));
    let in_a_batch = started.elapsed();
    eprintln!(
        "{} releases: {on_the_thread:?} on the database thread, {in_a_batch:?} in a batch",
        releases.len()
    );
    let search_golden: Vec<&str> = SEARCH_GOLDEN.lines().collect();
    assert_eq!(summaries(&batch), search_golden);
    assert_eq!(summaries(&before), search_golden);
    // Whole, not only as the golden sums them up.
    assert_eq!(before, batch);

    // RSS: no search, every artist mapped by name, the history and the
    // delay weighed.
    let rss_before = decide_on_the_thread(&db, releases.clone(), None);
    let rss_batch = decide_in_a_batch(&db, &releases, None);
    let rss_golden: Vec<&str> = RSS_GOLDEN.lines().collect();
    assert_eq!(summaries(&rss_batch), rss_golden);
    assert_eq!(summaries(&rss_before), rss_golden);
    assert_eq!(rss_before, rss_batch);

    for (golden, wanted) in [
        (SEARCH_GOLDEN, "Release is blocklisted"),
        (
            SEARCH_GOLDEN,
            "Has same release name as a grabbed and imported release",
        ),
        (SEARCH_GOLDEN, "Release in queue"),
        (SEARCH_GOLDEN, "Existing files on disk"),
        (RSS_GOLDEN, "Release is blocklisted"),
        (RSS_GOLDEN, "Recent grab event in history"),
        (RSS_GOLDEN, "Waiting for better quality release"),
        (RSS_GOLDEN, "Release in queue"),
    ] {
        assert!(golden.contains(wanted), "no decision says {wanted:?}");
    }
    // The pending releases weigh too: without them, some usenet release
    // the delay let through, by an older release of its album pending, is
    // held.
    db.call_blocking(|conn| Ok(conn.execute("DELETE FROM pending_releases", [])?))
        .unwrap();
    let without_pending = decide_in_a_batch(&db, &releases, None);
    let held = |d: &MusicDecision| {
        d.rejections
            .iter()
            .any(|r| r.message == "Waiting for better quality release")
    };
    assert!(
        rss_batch
            .iter()
            .zip(&without_pending)
            .any(|(with, without)| !held(with) && held(without)),
        "no release passes the delay by a pending release"
    );
}

/// What a batch asks of the database does not grow with its releases: the
/// first call, then one per artist the releases map to besides the
/// searched one, each a few statements (#140: thousands before).
#[test]
fn a_search_reads_the_library_a_bounded_number_of_times() {
    let db = Db::open_in_memory_for(Personality::Lidarr).unwrap();
    let album = build_library(&db);
    let search = album_search(&db, album);
    let statements = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let counter = statements.clone();
    db.call_blocking(move |conn| {
        conn.as_sqlite_mut().unwrap().trace_v2(
            rusqlite::trace::TraceEventCodes::SQLITE_TRACE_STMT,
            Some(move |_: rusqlite::trace::TraceEvent<'_>| {
                counter.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            }),
        )?;
        Ok(())
    })
    .unwrap();
    let count = |releases: &[ReleaseInfo], search: Option<&MusicSearch>| {
        statements.store(0, std::sync::atomic::Ordering::Relaxed);
        decide_in_a_batch(&db, releases, search);
        statements.load(std::sync::atomic::Ordering::Relaxed)
    };

    let releases = releases();
    // The same releases four times over, from other indexers.
    let more: Vec<ReleaseInfo> = (0..4)
        .flat_map(|k| {
            releases.iter().map(move |r| ReleaseInfo {
                guid: format!("{}-{k}", r.guid),
                indexer_id: r.indexer_id + 16 * k,
                ..r.clone()
            })
        })
        .collect();
    let search_reads = count(&releases, Some(&search));
    assert_eq!(count(&more, Some(&search)), search_reads);
    let rss_reads = count(&releases, None);
    assert_eq!(count(&more, None), rss_reads);
    // The artists the releases map to: the searched one and some twenty
    // others, each read in one call of a few statements.
    let mapped: std::collections::HashSet<i64> = decide_in_a_batch(&db, &releases, None)
        .iter()
        .filter_map(|d| d.remote.artist.as_ref().map(|a| a.id))
        .collect();
    let bound = 30 + 8 * mapped.len();
    assert!(
        search_reads <= bound && rss_reads <= bound,
        "{search_reads} statements for a search, {rss_reads} for an RSS sync of {} releases \
         mapped to {} artists: more than {bound}",
        releases.len(),
        mapped.len()
    );
}
