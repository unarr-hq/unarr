//! The archives of completed downloads in Lidarr, end to end: a download at
//! a mock client, its extraction, the album in the library, the client's own
//! files as they should be and the queue empty. What an archive can hold and
//! how an extraction goes are tested where they are done
//! (`crates/unarr-core/src/extract/tests.rs`).

use std::collections::BTreeMap;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
use std::sync::Arc;
use std::time::Duration;

use chrono::{DateTime, TimeDelta, Utc};
use rars::{ArchiveVersion, Builder};
use serde_json::{json, Value};
use unarr_core::commands::{CommandBody, CommandPriority, CommandStatus, CommandTrigger, Runtime};
use unarr_core::db::Db;
use unarr_core::downloadclients::{DownloadClientService, LIDARR};
use unarr_core::downloads::{TrackedDownloadState, TrackedDownloadStatus};
use unarr_core::extract::Extractor;
use unarr_core::indexers::{IndexerClient, IndexerService};
use unarr_core::model::{Provider, ProviderKind};
use unarr_core::music::commands::MusicSide;
use unarr_core::music::downloads::{MusicDownloads, TrackedAlbumDownload};
use unarr_core::music::import::decide::FilterFiles;
use unarr_core::music::import::manual;
use unarr_core::music::search::MusicSearchService;
use unarr_core::{store, Personality};
use unarr_mock::clients::{Item, ItemState, MOCK_PASSWORD, MOCK_USER};
use unarr_mock::{fixtures_dir, Mock, MockDirs, API_KEY};

/// An album of the fixture library, of four tracks and with no file.
const REMIXES: &str = "Franz Ferdinand - Remixes (2006) [MP3]";
const REMIXES_ID: i64 = 1344;
/// Another album of the same artist, of eleven tracks.
const FIRST_ALBUM_ID: i64 = 95;
const USENET: &str = "nzo_1";
const TORRENT: &str = "0123456789ABCDEF0123456789ABCDEF01234567";
const GB: u64 = 1024 * 1024 * 1024;

type Files = BTreeMap<String, Vec<u8>>;

fn provider(kind: ProviderKind, id: i64, implementation: &str, settings: Value, on: Value) -> Provider {
    Provider {
        kind,
        id,
        name: format!("Mock {implementation}"),
        implementation: implementation.into(),
        config_contract: format!("{implementation}Settings"),
        settings,
        tags: vec![],
        attributes: on,
    }
}

/// The fixture library under a temporary folder, SABnzbd and qBittorrent,
/// and a webhook for what is notified.
struct Stage {
    root: PathBuf,
    mock: Mock,
    db: Db,
    extract: Option<bool>,
    downloads: Arc<MusicDownloads>,
    runtime: Arc<Runtime>,
    minutes: Arc<AtomicI64>,
    /// Extractions wait until it is set.
    go: Arc<AtomicBool>,
}

impl Drop for Stage {
    fn drop(&mut self) {
        self.go.store(true, Ordering::SeqCst);
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

impl Stage {
    async fn new(test: &str) -> Stage {
        Stage::with(test, Some(false)).await
    }

    /// `extract`: whether the archives are deleted, or `None` with the
    /// extraction off.
    async fn with(test: &str, extract: Option<bool>) -> Stage {
        let root = std::env::temp_dir().join(format!("unarr-music-archives-{}-{test}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let dirs = MockDirs {
            downloads: Some(root.join("downloads")),
            ..MockDirs::default()
        };
        let mock = Mock::start_with(fixtures_dir(), 0, dirs).await.unwrap();
        // It starts empty at its first request, which would forget what
        // the test gives it.
        mock.clients().reset();
        let db = Db::open_in_memory_for(Personality::Lidarr).unwrap();
        unarr_import::lidarr::import(&fixtures_dir().join("lidarr/lidarr.db"), &db).unwrap();
        std::fs::create_dir_all(root.join("music")).unwrap();
        let (url, port, base) = (mock.url(), mock.port(), root.to_str().unwrap().to_string());
        // Archives are deleted only where the client lets them, and a client
        // that drops the download deletes everything by itself.
        let remove = extract != Some(true);
        db.call(move |conn| {
            conn.execute(
                "DELETE FROM providers WHERE kind IN ('indexer', 'downloadClient', 'notification')",
                [],
            )?;
            for table in ["root_folders", "artists"] {
                conn.execute(&format!("UPDATE {table} SET path = ?1 || path"), [&base])?;
            }
            let on = json!({"enable": true, "priority": 1, "removeCompletedDownloads": remove, "removeFailedDownloads": true});
            for (id, client, settings) in [
                (
                    4,
                    "Sabnzbd",
                    json!({"host": "127.0.0.1", "port": port, "urlBase": "/sabnzbd", "apiKey": API_KEY, "musicCategory": "music"}),
                ),
                (
                    5,
                    "QBittorrent",
                    json!({"host": "127.0.0.1", "port": port, "urlBase": "/qbittorrent", "username": MOCK_USER,
                        "password": MOCK_PASSWORD, "musicCategory": "music"}),
                ),
            ] {
                let client = provider(ProviderKind::DownloadClient, id, client, settings, on.clone());
                store::providers::insert_provider(conn, &client)?;
            }
            store::providers::insert_provider(
                conn,
                &provider(
                    ProviderKind::Notification,
                    1,
                    "Webhook",
                    json!({"url": format!("{url}/webhook"), "method": 1}),
                    json!({"onReleaseImport": true, "onUpgrade": true, "onImportFailure": true}),
                ),
            )?;
            for (key, value) in [
                // The disk of whoever runs the test has no say, nor what
                // fpcalc would ask of AcoustID.
                ("SkipFreeSpaceCheckWhenImporting", "True"),
                ("AllowFingerprinting", "Never"),
                ("SetPermissionsLinux", "True"),
                ("ChmodFolder", "750"),
            ] {
                store::config::set_config(conn, key, value)?;
            }
            Ok(())
        })
        .await
        .unwrap();
        let (minutes, go) = (Arc::new(AtomicI64::new(0)), Arc::new(AtomicBool::new(true)));
        let (runtime, downloads) = start(&db, extract, &minutes, &go).await;
        Stage {
            root,
            mock,
            db,
            extract,
            downloads,
            runtime,
            minutes,
            go,
        }
    }

    /// The process started again.
    async fn restart(&mut self) {
        (self.runtime, self.downloads) = start(&self.db, self.extract, &self.minutes, &self.go).await;
    }

    /// A download its client has finished. Gives where it is, with nothing
    /// there yet.
    fn completed(&self, id: &str, title: &str) -> PathBuf {
        let mut clients = self.mock.clients();
        let (client, items) = if id == USENET {
            ("sabnzbd", &mut clients.sabnzbd)
        } else {
            ("qbittorrent", &mut clients.qbittorrent)
        };
        let item = Item {
            id: id.into(),
            number: 1,
            title: title.into(),
            category: "music".into(),
            labels: vec![],
            dir: String::new(),
            priority: 0,
            size: 1_000_000,
            done: 0,
            state: ItemState::Downloading,
            paused: false,
            added_with: BTreeMap::new(),
        };
        items.push(item.clone());
        assert!(clients.advance_with(client, id, ItemState::Completed, &BTreeMap::new()));
        let path = PathBuf::from(clients.complete_dir(client, &item));
        assert!(path.starts_with(&self.root));
        std::fs::remove_dir_all(&path).unwrap();
        path
    }

    /// An archive with no folder of its own, that its client lets go at once.
    fn lone(&self, contents: &[(String, Vec<u8>)]) -> PathBuf {
        self.mock.clients().qbittorrent_removes_at_the_limit = true;
        let archive = self.completed(TORRENT, &format!("{REMIXES}.rar"));
        write(&archive, &rar(contents));
        archive
    }

    /// The history knows the download as a grab of this album.
    async fn grabbed(&self, id: &'static str, album_id: i64) {
        self.db
            .call(move |conn| {
                conn.execute(
                    "INSERT INTO history (id, artist_id, album_id, source_title, date, quality, data, event_type, download_id)
                     SELECT coalesce(max(id), 0) + 1000, 27, ?1, ?2, '2026-11-11T16:00:00Z',
                            '{\"quality\": 1, \"revision\": {\"version\": 1, \"real\": 0, \"isRepack\": false}}', '{}', 1, ?3
                       FROM history",
                    [album_id.to_string().as_str(), REMIXES, id],
                )?;
                Ok(())
            })
            .await
            .unwrap();
    }

    async fn run(&self, body: CommandBody) {
        let queue = self.runtime.queue();
        let now = self.runtime.now();
        let model = queue
            .push(body, CommandPriority::Normal, CommandTrigger::Manual, now)
            .await
            .unwrap();
        while let Some(started) = queue.try_start(self.runtime.now()) {
            self.runtime.execute(started).await;
        }
        let model = queue.get(model.id).await.unwrap().unwrap();
        assert_eq!(model.status, CommandStatus::Completed, "{:?}", model.exception);
    }

    /// The check of the downloads, as the timer asks for it.
    async fn tick(&self) {
        self.run(CommandBody::RefreshMonitoredDownloads).await;
    }

    /// Checked until the download is as asked.
    async fn until(&self, id: &str, what: impl Fn(&Stage, Option<&TrackedAlbumDownload>) -> bool) {
        for _ in 0..1000 {
            self.tick().await;
            if what(self, self.downloads.tracked(id).as_ref()) {
                return;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!("still not: {:?}", self.downloads.tracked(id));
    }

    /// Checked until this many tracks are in the library, and once more.
    async fn imported(&self, id: &str, tracks: usize) {
        self.until(id, |stage, _| stage.library().len() == tracks).await;
        self.tick().await;
        assert!(self.downloads.queue().is_empty(), "{:?}", self.downloads.queue());
        assert_eq!(self.hidden(), Vec::<PathBuf>::new());
        assert_eq!(self.notified(), ["Download"]);
    }

    /// The kinds of what was notified.
    fn notified(&self) -> Vec<String> {
        self.mock
            .requests()
            .iter()
            .filter(|r| r.path == "/webhook")
            .map(|r| {
                let body: Value = serde_json::from_slice(&r.body).unwrap();
                body["eventType"].as_str().unwrap().to_string()
            })
            .collect()
    }

    fn library(&self) -> Files {
        files(&self.root.join("music"))
    }

    /// What the manual import of a download shows: each file, with why it is
    /// not imported.
    async fn listed(&self, id: &'static str) -> Vec<(String, Vec<String>)> {
        let (env, downloads) = (self.runtime.music_env().await.unwrap(), self.downloads.clone());
        let items = tokio::task::spawn_blocking(move || {
            manual::media_files(&env, &downloads, None, Some(id), None, FilterFiles::None, true)
        })
        .await
        .unwrap();
        items
            .into_iter()
            .map(|item| {
                let why = item.decision.rejections.into_iter().map(|r| r.reason).collect();
                (item.decision.item.unwrap().path().to_string(), why)
            })
            .collect()
    }

    /// The folders of ours beside the downloads.
    fn hidden(&self) -> Vec<PathBuf> {
        fn look(folder: &Path, found: &mut Vec<PathBuf>) {
            for entry in std::fs::read_dir(folder).unwrap().flatten() {
                if entry.file_name().to_string_lossy().starts_with(".unarr") {
                    found.push(entry.path());
                } else if entry.path().is_dir() {
                    look(&entry.path(), found);
                }
            }
        }
        let mut found = Vec::new();
        look(&self.root.join("downloads"), &mut found);
        found
    }
}

/// Lidarr's side of the process.
async fn start(
    db: &Db,
    extract: Option<bool>,
    minutes: &Arc<AtomicI64>,
    go: &Arc<AtomicBool>,
) -> (Arc<Runtime>, Arc<MusicDownloads>) {
    let http = unarr_core::http::build(Duration::from_secs(10));
    let clients = DownloadClientService::with_client(db.clone(), http.clone(), LIDARR);
    let downloads = Arc::new(MusicDownloads::new(db.clone(), clients));
    if let Some(delete_archives) = extract {
        let go = go.clone();
        // Asked before each archive.
        let memory = move || {
            while !go.load(Ordering::SeqCst) {
                std::thread::sleep(Duration::from_millis(2));
            }
            GB
        };
        let disk = |_: &Path| 100 * GB;
        downloads.set_extractor(Extractor::with_room(
            delete_archives,
            Arc::new(memory),
            Arc::new(disk),
        ));
    }
    let indexers = Box::leak(Box::new(IndexerClient::for_personality(
        http,
        Personality::Lidarr,
    )));
    let indexers = IndexerService::with_client(db.clone(), indexers);
    let side = MusicSide {
        downloads: downloads.clone(),
        search: MusicSearchService::new(db.clone(), indexers.clone()),
        indexers,
        http: None,
        notification_http: None,
    };
    let minutes = minutes.clone();
    let clock = move || {
        let start: DateTime<Utc> = "2026-11-11T17:00:00Z".parse().unwrap();
        start + TimeDelta::minutes(minutes.load(Ordering::SeqCst))
    };
    let runtime = Runtime::new_lidarr(db.clone(), side, Arc::new(clock), Default::default())
        .await
        .unwrap();
    (runtime, downloads)
}

fn write(path: &Path, contents: &[u8]) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, contents).unwrap();
}

/// Everything under a folder, by its relative path.
fn files(folder: &Path) -> Files {
    fn look(folder: &Path, root: &Path, found: &mut Files) {
        for entry in std::fs::read_dir(folder).unwrap().flatten() {
            let path = entry.path();
            if path.is_dir() {
                look(&path, root, found);
            } else {
                let name = path.strip_prefix(root).unwrap().to_string_lossy().into_owned();
                found.insert(name, std::fs::read(&path).unwrap());
            }
        }
    }
    let mut found = Files::new();
    look(folder, folder, &mut found);
    found
}

/// The four tracks of the album, `<n>.mp3` each in the folder given for it.
fn remixes(folder: impl Fn(usize) -> &'static str) -> Vec<(String, Vec<u8>)> {
    let tagged = files(&fixtures_dir().join("music/tagged"));
    assert_eq!(tagged.len(), 4);
    tagged
        .into_values()
        .enumerate()
        .map(|(i, track)| (format!("{}{}.mp3", folder(i + 1), i + 1), track))
        .collect()
}

/// A track of the other album, alone: not enough to import it.
fn other_album() -> (String, Vec<u8>) {
    let path = "lidarr/golden-retag/written/Franz Ferdinand (2004)/01.mp3";
    (
        "other.mp3".into(),
        std::fs::read(fixtures_dir().join(path)).unwrap(),
    )
}

fn rar(contents: &[(String, Vec<u8>)]) -> Vec<u8> {
    let mut archive = Builder::new(ArchiveVersion::Rar50).store(true);
    for (name, data) in contents {
        archive
            .add_bytes(name.as_bytes().to_vec(), data.clone(), None, Some(0o100_777))
            .unwrap();
    }
    archive.to_bytes().unwrap()
}

fn messages(t: &TrackedAlbumDownload) -> Vec<String> {
    t.status_messages
        .iter()
        .flat_map(|m| m.messages.clone())
        .collect()
}

/// In the folder all the downloads of the client share. Two discs, in the
/// ways a release has them.
#[tokio::test(flavor = "multi_thread")]
async fn a_lone_archive_in_a_shared_folder_is_imported_and_the_rest_is_untouched() {
    let discs: [fn(usize) -> &'static str; 3] = [
        |_| "",
        |n| if n < 3 { "Disc 1/" } else { "Disc 2/" },
        |n| if n < 3 { "Release/CD1/" } else { "Release/CD2/" },
    ];
    for (i, disc) in discs.into_iter().enumerate() {
        let stage = Stage::new(&format!("lone-{i}")).await;
        stage.grabbed(TORRENT, REMIXES_ID).await;
        let mut contents = remixes(disc);
        for left_over in ["cover.jpg", "Release/a.nfo", "Release/a.m3u"] {
            contents.push((left_over.into(), b"x".to_vec()));
        }
        let archive = stage.lone(&contents);
        let shared = archive.parent().unwrap().to_path_buf();
        for other in [
            "Another - Release (2001).rar",
            "Another - Album (2002)/01.mp3",
            ".incomplete/1.part",
            "cover.jpg",
        ] {
            write(&shared.join(other), other.as_bytes());
        }
        let mut others = files(&shared);
        others.remove(&format!("{REMIXES}.rar"));

        stage.go.store(false, Ordering::SeqCst);
        for _ in 0..3 {
            stage.tick().await;
            let queue = stage.downloads.queue();
            assert_eq!(queue.len(), 1);
            assert_eq!(queue[0].tracked_download_status, Some(TrackedDownloadStatus::Ok));
            assert_eq!(
                queue[0].tracked_download_state,
                Some(TrackedDownloadState::ImportPending)
            );
            let message = &queue[0].status_messages[0].messages[0];
            assert!(message.contains("xtract"), "{message}");
            assert!(stage.library().is_empty());
            assert_eq!(stage.notified(), Vec::<String>::new());
        }
        stage.go.store(true, Ordering::SeqCst);

        stage.imported(TORRENT, 4).await;
        assert!(
            stage.mock.clients().qbittorrent.is_empty(),
            "the client dropped it"
        );
        assert_eq!(files(&shared), others);
    }
}

/// Mularr's list does not say where a file is: it is asked for.
#[tokio::test(flavor = "multi_thread")]
async fn a_lone_archive_whose_client_gives_no_path_is_imported() {
    let stage = Stage::new("no-path").await;
    stage.mock.clients().qbittorrent_gives_no_path = true;
    stage.grabbed(TORRENT, REMIXES_ID).await;
    let archive = stage.lone(&remixes(|_| ""));

    stage.go.store(false, Ordering::SeqCst);
    stage.tick().await;
    let tracked = stage.downloads.tracked(TORRENT).unwrap();
    assert_eq!(tracked.item.output_path, None);
    assert_eq!(tracked.output_path(), archive.to_str().unwrap());
    stage.go.store(true, Ordering::SeqCst);

    stage.imported(TORRENT, 4).await;
}

/// Each disc in an archive of its own, with a cover of the same name.
#[tokio::test(flavor = "multi_thread")]
async fn a_usenet_download_with_an_archive_for_each_disc_is_imported() {
    let stage = Stage::new("usenet").await;
    let folder = stage.completed(USENET, REMIXES);
    let tracks = remixes(|_| "");
    for (disc, tracks) in tracks.chunks(2).enumerate() {
        let mut contents = tracks.to_vec();
        contents.push(("cover.jpg".into(), b"x".to_vec()));
        write(
            &folder.join(format!("remixes (disc {}).rar", disc + 1)),
            &rar(&contents),
        );
    }
    write(&folder.join("a.nfo"), b"x");
    stage.imported(USENET, 4).await;
    assert!(stage.mock.clients().sabnzbd.is_empty(), "the client dropped it");
    assert!(!folder.exists());
}

/// One track is not in the archive.
#[tokio::test(flavor = "multi_thread")]
async fn a_torrent_that_seeds_is_imported_and_keeps_its_archives() {
    let stage = Stage::new("seeds").await;
    let folder = stage.completed(TORRENT, REMIXES);
    let tracks = remixes(|_| "");
    write(&folder.join(&tracks[0].0), &tracks[0].1);
    write(&folder.join("a.rar"), &rar(&tracks[1..]));
    let before = files(&folder);
    stage.imported(TORRENT, 4).await;
    assert_eq!(stage.mock.clients().qbittorrent.len(), 1);
    assert_eq!(files(&folder), before);
}

/// The album is imported, a track of another one is not: it stays, with the
/// download, until the user imports it.
#[tokio::test(flavor = "multi_thread")]
async fn nothing_is_deleted_while_a_track_is_not_imported() {
    let stage = Stage::new("partial").await;
    stage.grabbed(TORRENT, REMIXES_ID).await;
    let mut contents = remixes(|_| "");
    contents.push(other_album());
    let archive = stage.lone(&contents);
    let failed = |_: &Stage, t: Option<&TrackedAlbumDownload>| {
        t.is_some_and(|t| t.state == TrackedDownloadState::ImportFailed)
    };
    stage.until(TORRENT, failed).await;
    stage.tick().await;
    assert_eq!(stage.library().len(), 4);
    assert!(archive.is_file());
    assert_eq!(stage.mock.clients().qbittorrent.len(), 1);
    let queue = stage.downloads.queue();
    assert_eq!(queue.len(), 1);
    assert_eq!(
        queue[0].tracked_download_status,
        Some(TrackedDownloadStatus::Warning)
    );
    let of_file = queue[0].status_messages.iter().find(|m| m.title == "other.mp3");
    assert!(
        of_file.is_some_and(|m| !m.messages.is_empty()),
        "{:?}",
        queue[0].status_messages
    );
    let hidden = stage.hidden();
    assert_eq!(hidden.len(), 1);
    assert_eq!(files(&hidden[0]).len(), 1);
    let listed = stage.listed(TORRENT).await;
    assert_eq!(listed.len(), 1);
    assert!(Path::new(&listed[0].0).starts_with(&hidden[0]));

    let by_hand = json!({"importMode": "auto", "replaceExistingFiles": false, "files": [{
        "path": listed[0].0, "artistId": 27, "albumId": FIRST_ALBUM_ID, "albumReleaseId": 1191,
        "trackIds": [16414], "downloadId": TORRENT,
        "quality": {"quality": {"id": 1}, "revision": {"version": 1}},
    }]});
    let by_hand = CommandBody::parse_for(Personality::Lidarr, "ManualImport", &by_hand).unwrap();
    stage.run(by_hand).await;
    assert_eq!(stage.library().len(), 5);
    stage.tick().await;
    assert!(stage.downloads.queue().is_empty());
    assert!(stage.mock.clients().qbittorrent.is_empty());
    assert!(!archive.exists());
    assert_eq!(stage.hidden(), Vec::<PathBuf>::new());
}

/// Whole, and in the library, but not what was asked for. A restart extracts
/// it again for the user, and imports nothing.
#[tokio::test(flavor = "multi_thread")]
async fn an_album_that_was_not_grabbed_is_left_to_the_user() {
    let mut stage = Stage::new("not-grabbed").await;
    stage.grabbed(TORRENT, FIRST_ALBUM_ID).await;
    let archive = stage.lone(&remixes(|_| ""));
    let failed = |stage: &Stage, t: Option<&TrackedAlbumDownload>| {
        t.is_some_and(|t| t.state == TrackedDownloadState::ImportFailed)
            && stage
                .downloads
                .extractor()
                .unwrap()
                .extracted("lidarr", TORRENT)
                .is_some()
    };
    for _ in 0..2 {
        stage.until(TORRENT, failed).await;
        let why = messages(&stage.downloads.tracked(TORRENT).unwrap());
        assert_eq!(
            why[0],
            format!("Album Remixes was not found in the grabbed release: {REMIXES}.rar")
        );
        let listed = stage.listed(TORRENT).await;
        assert_eq!(listed.len(), 4);
        assert!(listed.iter().all(|(_, why)| why.len() == 1), "{listed:?}");
        assert!(stage.library().is_empty());
        assert!(archive.is_file());
        assert_eq!(stage.notified(), ["ImportFailure"]);
        stage.restart().await;
    }
}

/// In the archive, or beside one with nothing to import.
#[tokio::test(flavor = "multi_thread")]
async fn an_executable_in_place_of_the_album_is_told() {
    let stage = Stage::new("executable").await;
    let program = ("remixes.exe".to_string(), b"x".to_vec());
    let archive = stage.lone(std::slice::from_ref(&program));
    let folder = stage.completed(USENET, REMIXES);
    write(
        &folder.join("a.rar"),
        &rar(&[("cover.jpg".into(), b"x".to_vec())]),
    );
    write(&folder.join(&program.0), &program.1);
    for id in [TORRENT, USENET] {
        let warned = |_: &Stage, t: Option<&TrackedAlbumDownload>| {
            t.is_some_and(|t| t.status == TrackedDownloadStatus::Warning)
        };
        stage.until(id, warned).await;
        let t = stage.downloads.tracked(id).unwrap();
        assert_eq!(t.state, TrackedDownloadState::ImportPending);
        assert_eq!(t.status_messages.len(), 1);
        assert_eq!(t.status_messages[0].title, "Caution: Found executable file");
    }
    assert!(stage.library().is_empty());
    assert_eq!(stage.notified(), Vec::<String>::new());
    assert!(archive.is_file() && folder.is_dir());
}

/// The original records the failure of an archive it cannot read, and does
/// not try again.
#[tokio::test(flavor = "multi_thread")]
async fn an_archive_that_failed_before_the_extraction_was_on_is_imported() {
    let stage = Stage::new("before").await;
    stage
        .db
        .call(|conn| {
            let messages = json!([
                {"title": "One or more tracks expected in this release were not imported or missing from the release", "messages": []},
                {"title": format!("{REMIXES}.rar"), "messages": ["Invalid audio file, unsupported extension: '.rar'"]},
            ]);
            conn.execute(
                "INSERT INTO download_history (id, event_type, artist_id, download_id, source_title, date, data)
                 SELECT coalesce(max(id), 0) + 1000, 6, 27, ?1, '', '2026-11-11T16:00:00Z', ?2 FROM download_history",
                [TORRENT, &json!({"statusMessages": messages.to_string()}).to_string()],
            )?;
            Ok(())
        })
        .await
        .unwrap();
    stage.lone(&remixes(|_| ""));
    stage.imported(TORRENT, 4).await;
    assert!(stage.mock.clients().qbittorrent.is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn the_archives_are_deleted_after_a_full_import_when_asked() {
    let stage = Stage::with("delete", Some(true)).await;
    let folder = stage.completed(USENET, REMIXES);
    write(&folder.join("a.rar"), &rar(&remixes(|_| "")));
    write(&folder.join("a.nfo"), b"x");
    stage.imported(USENET, 4).await;
    assert_eq!(files(&folder).into_keys().collect::<Vec<_>>(), ["a.nfo"]);
}

/// The archive gives its files to everyone.
#[tokio::test(flavor = "multi_thread")]
async fn the_extracted_files_get_the_permissions_of_the_application() {
    let stage = Stage::new("permissions").await;
    stage.lone(&remixes(|_| ""));
    stage.imported(TORRENT, 4).await;
    for name in stage.library().into_keys() {
        let file = std::fs::metadata(stage.root.join("music").join(&name)).unwrap();
        assert_eq!(file.permissions().mode() & 0o777, 0o640, "{name}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_failed_extraction_waits_for_its_tries_then_says_why() {
    let stage = Stage::new("failed").await;
    let archive = stage.lone(&remixes(|_| ""));
    let whole = std::fs::read(&archive).unwrap();
    write(&archive, &whole[..whole.len() / 2]);
    let mut waited = 0;
    let last = loop {
        stage.tick().await;
        let t = stage.downloads.tracked(TORRENT).unwrap();
        assert_eq!(t.state, TrackedDownloadState::ImportPending);
        if t.status != TrackedDownloadStatus::Ok {
            break t;
        }
        waited += 1;
        assert!(waited < 1000, "{:?}", messages(&t));
        stage.minutes.fetch_add(1, Ordering::SeqCst);
        tokio::time::sleep(Duration::from_millis(5)).await;
    };
    // Three more tries, five minutes apart.
    assert!(waited >= 15, "{waited}");
    assert_eq!(last.status, TrackedDownloadStatus::Warning);
    let why = messages(&last);
    assert!(
        why[0].starts_with(&format!("Unable to extract the archives: {REMIXES}.rar")),
        "{why:?}"
    );
    assert_eq!(stage.notified(), Vec::<String>::new());
    assert!(stage.library().is_empty());
    assert_eq!(stage.hidden(), Vec::<PathBuf>::new());
    assert!(archive.is_file());
}

#[tokio::test(flavor = "multi_thread")]
async fn with_the_extraction_off_the_archives_are_left_to_the_user() {
    let stage = Stage::with("off", None).await;
    let archive = stage.lone(&remixes(|_| ""));
    for _ in 0..3 {
        stage.tick().await;
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let t = stage.downloads.tracked(TORRENT).unwrap();
    assert_eq!(t.state, TrackedDownloadState::ImportPending);
    assert_eq!(t.status, TrackedDownloadStatus::Warning);
    assert_eq!(
        t.status_messages[0].title,
        "Invalid audio file, unsupported extension: '.rar'"
    );
    assert!(stage.library().is_empty());
    assert_eq!(stage.hidden(), Vec::<PathBuf>::new());
    assert!(archive.is_file());
}
