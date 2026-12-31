//! The archives of completed downloads in Sonarr and in Radarr, end to end: a
//! download at a mock client, its extraction, the video files in the library,
//! the client's own files as they should be and the queue empty. What an archive can hold
//! and how an extraction goes are tested where they are done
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
use unarr_core::downloadclients::{DownloadClientService, RADARR, SONARR};
use unarr_core::downloads::{Downloads, StatusMessage, TrackedDownloadState, TrackedDownloadStatus};
use unarr_core::extract::Extractor;
use unarr_core::indexers::{IndexerClient, IndexerService};
use unarr_core::mediafiles::decide::Environment;
use unarr_core::mediafiles::manual;
use unarr_core::model::{Provider, ProviderKind};
use unarr_core::movies::commands::MovieSide;
use unarr_core::movies::downloads::MovieDownloads;
use unarr_core::movies::import::decide::MovieEnvironment;
use unarr_core::movies::import::manual as movie_manual;
use unarr_core::movies::search::MovieSearchService;
use unarr_core::{store, Personality};
use unarr_mock::clients::{Item, ItemState, MOCK_PASSWORD, MOCK_USER};
use unarr_mock::{fixtures_dir, Mock, MockDirs, API_KEY};

const PITT: &str = "The.Pitt.S01E01.1080p.WEB.H264-GROUP";
const HOLDOVERS: &str = "The.Holdovers.2023.1080p.WEB.H264-GROUP";
const APPS: [Personality; 2] = [Personality::Sonarr, Personality::Radarr];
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

/// The downloads of the application.
enum Tracker {
    Sonarr(Arc<Downloads>),
    Radarr(Arc<MovieDownloads>),
}

/// A download, as it is tracked or in the queue.
#[derive(Debug)]
struct Seen {
    state: Option<TrackedDownloadState>,
    status: Option<TrackedDownloadStatus>,
    messages: Vec<String>,
}

impl Seen {
    fn new(
        state: Option<TrackedDownloadState>,
        status: Option<TrackedDownloadStatus>,
        messages: &[StatusMessage],
    ) -> Seen {
        let messages = messages.iter().flat_map(|m| m.messages.clone()).collect();
        Seen {
            state,
            status,
            messages,
        }
    }
}

/// The fixture library under a temporary folder, SABnzbd and qBittorrent,
/// and a webhook for what is notified.
struct Stage {
    /// A release of something the library lacks.
    title: &'static str,
    library: &'static str,
    root: PathBuf,
    mock: Mock,
    db: Db,
    downloads: Tracker,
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
    async fn new(app: Personality, test: &str) -> Stage {
        Stage::with(app, test, Some(false)).await
    }

    /// `extract`: whether the archives are deleted, or `None` with the
    /// extraction off.
    async fn with(app: Personality, test: &str, extract: Option<bool>) -> Stage {
        let root = std::env::temp_dir().join(format!("unarr-archives-{}-{app:?}-{test}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let dirs = MockDirs {
            downloads: Some(root.join("downloads")),
            ..MockDirs::default()
        };
        let mock = Mock::start_with(fixtures_dir(), 0, dirs).await.unwrap();
        // It starts empty at its first request, which would forget what
        // the test gives it.
        mock.clients().reset();
        let db = Db::open_in_memory_for(app).unwrap();
        let (title, library, table, setting) = if app == Personality::Sonarr {
            unarr_import::sonarr::import(&fixtures_dir().join("sonarr/sonarr.db"), &db).unwrap();
            (PITT, "tv", "series", "tvCategory")
        } else {
            unarr_import::radarr::import(&fixtures_dir().join("radarr/radarr.db"), &db).unwrap();
            (HOLDOVERS, "movies", "movies", "movieCategory")
        };
        std::fs::create_dir_all(root.join(library)).unwrap();
        let (url, port, base) = (mock.url(), mock.port(), root.to_str().unwrap().to_string());
        // Archives are deleted only where the client lets them, and a client
        // that drops the download deletes everything by itself.
        let remove = extract != Some(true);
        db.call(move |conn| {
            conn.execute(
                "DELETE FROM providers WHERE kind IN ('indexer', 'downloadClient', 'notification')",
                [],
            )?;
            for table in ["root_folders", table] {
                conn.execute(&format!("UPDATE {table} SET path = ?1 || path"), [&base])?;
            }
            let on = json!({"enable": true, "priority": 1, "removeCompletedDownloads": remove, "removeFailedDownloads": true});
            for (id, client, settings) in [
                (
                    4,
                    "Sabnzbd",
                    json!({"host": "127.0.0.1", "port": port, "urlBase": "/sabnzbd", "apiKey": API_KEY, setting: library}),
                ),
                (
                    5,
                    "QBittorrent",
                    json!({"host": "127.0.0.1", "port": port, "urlBase": "/qbittorrent", "username": MOCK_USER,
                        "password": MOCK_PASSWORD, setting: library}),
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
                    json!({"onDownload": true, "onUpgrade": true, "onImportComplete": true, "onManualInteractionRequired": true}),
                ),
            )?;
            for (key, value) in [
                // The disk of whoever runs the test has no say.
                ("SkipFreeSpaceCheckWhenImporting", "True"),
                ("SetPermissionsLinux", "True"),
                ("ChmodFolder", "750"),
            ] {
                store::config::set_config(conn, key, value)?;
            }
            Ok(())
        })
        .await
        .unwrap();

        let http = unarr_core::http::build(Duration::from_secs(10));
        let go = Arc::new(AtomicBool::new(true));
        let extractor = extract.map(|delete_archives| {
            let go = go.clone();
            // Asked before each archive.
            let memory = move || {
                while !go.load(Ordering::SeqCst) {
                    std::thread::sleep(Duration::from_millis(2));
                }
                GB
            };
            let disk = |_: &Path| 100 * GB;
            Extractor::with_room(delete_archives, Arc::new(memory), Arc::new(disk))
        });
        let minutes = Arc::new(AtomicI64::new(0));
        let clock = {
            let minutes = minutes.clone();
            move || {
                let start: DateTime<Utc> = "2026-11-11T17:00:00Z".parse().unwrap();
                start + TimeDelta::minutes(minutes.load(Ordering::SeqCst))
            }
        };
        let (downloads, runtime) = if app == Personality::Sonarr {
            let clients = DownloadClientService::with_client(db.clone(), http, SONARR);
            let downloads = Arc::new(Downloads::new(db.clone(), clients));
            if let Some(extractor) = extractor {
                downloads.set_extractor(extractor);
            }
            let runtime = Runtime::new(db.clone(), downloads.clone(), Arc::new(clock), Default::default());
            (Tracker::Sonarr(downloads), runtime.await.unwrap())
        } else {
            let clients = DownloadClientService::with_client(db.clone(), http.clone(), RADARR);
            let downloads = Arc::new(MovieDownloads::new(db.clone(), clients));
            if let Some(extractor) = extractor {
                downloads.set_extractor(extractor);
            }
            let client = Box::leak(Box::new(IndexerClient::for_personality(http, app)));
            let indexers = IndexerService::with_client(db.clone(), client);
            let side = MovieSide {
                downloads: downloads.clone(),
                search: MovieSearchService::new(db.clone(), indexers.clone()),
                indexers,
                http: None,
                notification_http: None,
            };
            let runtime = Runtime::new_radarr(db.clone(), side, Arc::new(clock), Default::default());
            (Tracker::Radarr(downloads), runtime.await.unwrap())
        };
        Stage {
            title,
            library,
            root,
            mock,
            db,
            downloads,
            runtime,
            minutes,
            go,
        }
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
            category: self.library.into(),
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

    /// The history knows the download: one put in the client by hand is
    /// blocked when nothing in it can be imported.
    async fn grabbed(&self, id: &str) {
        let (id, title) = (id.to_string(), self.title);
        let date = self.runtime.now().format("%Y-%m-%dT%H:%M:%SZ").to_string();
        let of = match self.downloads {
            Tracker::Sonarr(_) => ("series_id, episode_id", "1, 1"),
            Tracker::Radarr(_) => ("movie_id", "116"),
        };
        self.db
            .call(move |conn| {
                // From the counter, or the next row would have the same.
                let row = store::sequence::next_id(conn, "history")?;
                conn.execute(
                    &format!(
                        "INSERT INTO history (id, {}, source_title, date, event_type, quality_id, languages, data, download_id)
                         VALUES ({row}, {}, ?1, ?2, 'grabbed', 3, '[1]', '{{\"indexer\": \"Indexer\", \"protocol\": \"1\"}}', ?3)",
                        of.0, of.1
                    ),
                    [title, &date, &id],
                )?;
                Ok(())
            })
            .await
            .unwrap();
    }

    /// The check of the downloads, as the timer asks for it.
    async fn tick(&self) {
        self.run(CommandBody::RefreshMonitoredDownloads).await;
    }

    async fn run(&self, body: CommandBody) {
        let model = self
            .runtime
            .queue()
            .push(
                body,
                CommandPriority::Normal,
                CommandTrigger::Manual,
                self.runtime.now(),
            )
            .await
            .unwrap();
        while let Some(started) = self.runtime.queue().try_start(self.runtime.now()) {
            self.runtime.execute(started).await;
        }
        let model = self.runtime.queue().get(model.id).await.unwrap().unwrap();
        assert_eq!(model.status, CommandStatus::Completed, "{:?}", model.exception);
    }

    /// Checked until `files` files of the download are imported.
    async fn imported(&self, id: &str, files: usize) {
        for _ in 0..1000 {
            self.tick().await;
            if self.imports(id).await == files {
                return;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!("not imported: {:?}", self.tracked(id));
    }

    /// How many files of a download were imported, by the history.
    async fn imports(&self, id: &str) -> usize {
        let id = id.to_string();
        self.db
            .call(move |conn| {
                Ok(conn.query_row(
                    "SELECT COUNT(*) FROM history WHERE download_id = ?1 AND event_type = 'downloadFolderImported'",
                    [id],
                    |row| row.get::<_, i64>(0),
                )? as usize)
            })
            .await
            .unwrap()
    }

    fn tracked(&self, id: &str) -> Option<Seen> {
        Some(match &self.downloads {
            Tracker::Sonarr(d) => {
                let t = d.tracked(id)?;
                Seen::new(Some(t.state), Some(t.status), &t.status_messages)
            }
            Tracker::Radarr(d) => {
                let t = d.tracked(id)?;
                Seen::new(Some(t.state), Some(t.status), &t.status_messages)
            }
        })
    }

    fn queue(&self) -> Vec<Seen> {
        macro_rules! seen {
            ($queue:expr) => {
                $queue
                    .iter()
                    .map(|q| {
                        let messages = q.status_messages.as_deref().unwrap_or_default();
                        Seen::new(
                            q.tracked_download_state,
                            q.tracked_download_status,
                            messages,
                        )
                    })
                    .collect()
            };
        }
        match &self.downloads {
            Tracker::Sonarr(d) => seen!(d.queue()),
            Tracker::Radarr(d) => seen!(d.queue()),
        }
    }

    /// The files of a download, as the manual import lists them.
    async fn listed(&self, id: &'static str) -> Vec<String> {
        let (db, now) = (self.db.clone(), self.runtime.now());
        let list: Box<dyn FnOnce() -> Vec<String> + Send> = match &self.downloads {
            Tracker::Sonarr(d) => {
                let d = d.clone();
                Box::new(move || {
                    let env = db
                        .call_blocking(move |conn| Environment::load(conn, now))
                        .unwrap();
                    let items = manual::get_media_files(&db, &env, &d, None, Some(id), None, false);
                    items.into_iter().map(|item| item.path).collect()
                })
            }
            Tracker::Radarr(d) => {
                let d = d.clone();
                Box::new(move || {
                    let env = db
                        .call_blocking(move |conn| MovieEnvironment::load(conn, now))
                        .unwrap();
                    let items = movie_manual::get_media_files(&db, &env, &d, None, Some(id), None, false);
                    items.unwrap().into_iter().map(|item| item.path).collect()
                })
            }
        };
        tokio::task::spawn_blocking(list).await.unwrap()
    }

    fn notified(&self) -> usize {
        self.mock
            .requests()
            .iter()
            .filter(|r| r.path == "/webhook")
            .count()
    }

    /// The files in the library.
    fn library(&self) -> Vec<Vec<u8>> {
        files(&self.root.join(self.library)).into_values().collect()
    }

    /// The permissions of the file in the library with these contents.
    fn mode(&self, contents: &[u8]) -> u32 {
        let library = self.root.join(self.library);
        let (name, _) = files(&library).into_iter().find(|(_, c)| c == contents).unwrap();
        let file = std::fs::metadata(library.join(name)).unwrap();
        file.permissions().mode() & 0o777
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

/// A `.flv` is never a sample, so its length is not asked of ffprobe, which
/// the machine may not have.
fn flv(name: &str) -> String {
    format!("{name}.flv")
}

/// Bytes that do not pack, different for each number.
fn video(number: u32) -> Vec<u8> {
    let mut x = number.wrapping_mul(2_654_435_761) | 1;
    (0..200_000)
        .map(|_| {
            x ^= x << 13;
            x ^= x >> 17;
            x ^= x << 5;
            x as u8
        })
        .collect()
}

fn rar(contents: &[(&str, &[u8])]) -> Vec<u8> {
    let mut archive = Builder::new(ArchiveVersion::Rar50).store(true);
    for (name, data) in contents {
        archive
            .add_bytes(name.as_bytes().to_vec(), data.to_vec(), None, None)
            .unwrap();
    }
    archive.to_bytes().unwrap()
}

/// `<name>.part1.rar` and the others, in a folder.
fn write_volumes(folder: &Path, name: &str, contents: &[u8]) {
    let mut archive = Builder::new(ArchiveVersion::Rar50)
        .store(true)
        .volume_size(Some(64 * 1024));
    archive
        .add_bytes(flv(name).into_bytes(), contents.to_vec(), None, None)
        .unwrap();
    let volumes = archive.build_volumes(None).unwrap();
    assert!(volumes.len() > 1);
    for (i, volume) in volumes.iter().enumerate() {
        write(&folder.join(format!("{name}.part{}.rar", i + 1)), volume);
    }
}

/// The sample beside the archives is all that the application sees at first.
#[tokio::test(flavor = "multi_thread")]
async fn a_usenet_download_left_packed_with_its_sample_is_extracted_and_imported() {
    for app in APPS {
        let stage = Stage::new(app, "usenet").await;
        let folder = stage.completed(USENET, stage.title);
        write_volumes(&folder, stage.title, &video(1));
        let sample = std::fs::read(fixtures_dir().join("media/sample.mkv")).unwrap();
        write(&folder.join(format!("{}-sample.mkv", stage.title)), &sample);

        stage.go.store(false, Ordering::SeqCst);
        for _ in 0..3 {
            stage.tick().await;
            let queue = stage.queue();
            assert_eq!(queue.len(), 1);
            assert_eq!(queue[0].status, Some(TrackedDownloadStatus::Ok));
            assert_eq!(queue[0].state, Some(TrackedDownloadState::ImportPending));
            assert_eq!(queue[0].messages.len(), 1);
            assert!(queue[0].messages[0].contains("xtract"), "{queue:?}");
            assert_eq!(stage.imports(USENET).await, 0);
            assert_eq!(stage.notified(), 0);
        }
        stage.go.store(true, Ordering::SeqCst);

        stage.imported(USENET, 1).await;
        assert_eq!(stage.library(), [video(1)]);
        assert!(stage.notified() > 0);
        stage.tick().await;
        assert!(stage.queue().is_empty());
        assert_eq!(stage.hidden(), Vec::<PathBuf>::new());
        assert!(stage.mock.clients().sabnzbd.is_empty(), "the client dropped it");
        assert!(!folder.exists());
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_season_pack_that_seeds_is_imported_and_keeps_its_archives() {
    let stage = Stage::new(Personality::Sonarr, "pack").await;
    let title = "The.Pitt.S01E01E02E03.1080p.WEB.H264-GROUP";
    let folder = stage.completed(TORRENT, title);
    let name = |n: u32| format!("The.Pitt.S01E0{n}.1080p.WEB.H264-GROUP");
    // One is not in an archive.
    write(&folder.join(flv(&name(1))), &video(1));
    for n in 2..=3 {
        write_volumes(&folder.join(name(n)), &name(n), &video(n));
    }
    let before = files(&folder);

    stage.imported(TORRENT, 3).await;
    let mut library = stage.library();
    library.sort();
    let mut expected = [video(1), video(2), video(3)];
    expected.sort();
    assert_eq!(library, expected);
    stage.tick().await;
    assert!(stage.queue().is_empty());
    assert_eq!(stage.hidden(), Vec::<PathBuf>::new());
    assert_eq!(stage.mock.clients().qbittorrent.len(), 1);
    assert_eq!(files(&folder), before);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_download_that_is_an_archive_with_no_folder_is_imported() {
    for app in APPS {
        let stage = Stage::new(app, "lone").await;
        let archive = stage.completed(TORRENT, &format!("{}.rar", stage.title));
        // The name of the release says what it is, not this one.
        let contents = rar(&[(&flv("abc123"), &video(1))]);
        write(&archive, &contents);
        stage.imported(TORRENT, 1).await;
        assert_eq!(stage.library(), [video(1)]);
        assert_eq!(std::fs::read(&archive).unwrap(), contents);
        assert_eq!(stage.hidden(), Vec::<PathBuf>::new());
    }
}

/// One beside the archive, one packed in an archive of its own.
#[tokio::test(flavor = "multi_thread")]
async fn the_subtitles_of_an_extracted_video_are_imported_with_it() {
    for app in APPS {
        let stage = Stage::new(app, "subtitles").await;
        stage
            .db
            .call(|conn| {
                store::config::set_config(conn, "ImportExtraFiles", "True")?;
                store::config::set_config(conn, "ExtraFileExtensions", "srt")?;
                Ok(())
            })
            .await
            .unwrap();
        let folder = stage.completed(TORRENT, stage.title);
        write(&folder.join("a.rar"), &rar(&[(&flv(stage.title), &video(1))]));
        write(
            &folder.join("b.rar"),
            &rar(&[(&format!("{}.it.srt", stage.title), b"packed")]),
        );
        write(&folder.join(format!("{}.en.srt", stage.title)), b"loose");
        let before = files(&folder);
        stage.imported(TORRENT, 1).await;
        let mut library = stage.library();
        library.sort();
        let mut expected = [video(1), b"packed".to_vec(), b"loose".to_vec()];
        expected.sort();
        assert_eq!(library, expected);
        assert_eq!(stage.mode(b"packed"), 0o640);
        assert_eq!(files(&folder), before);
        assert_eq!(stage.hidden(), Vec::<PathBuf>::new());
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn the_extracted_files_get_the_permissions_of_the_application() {
    for app in APPS {
        let stage = Stage::new(app, "permissions").await;
        let folder = stage.completed(USENET, stage.title);
        let mut archive = Builder::new(ArchiveVersion::Rar50).store(true);
        archive
            .add_bytes(flv(stage.title).into_bytes(), video(1), None, Some(0o100_777))
            .unwrap();
        write(&folder.join("a.rar"), &archive.to_bytes().unwrap());
        stage.imported(USENET, 1).await;
        assert_eq!(stage.mode(&video(1)), 0o640);
    }
}

/// They stay for a manual import, which lists them, until the download
/// leaves the client.
#[tokio::test(flavor = "multi_thread")]
async fn nothing_extracted_is_deleted_when_a_file_is_not_imported() {
    for app in APPS {
        let stage = Stage::new(app, "kept").await;
        let folder = stage.completed(TORRENT, stage.title);
        // An episode the series does not have, or a second file of the movie,
        // which takes the larger one.
        let other = flv(match app {
            Personality::Sonarr => "The.Pitt.S01E99.1080p.WEB.H264-GROUP",
            _ => "The.Holdovers.2023.Bonus.1080p.WEB.H264-GROUP",
        });
        let bonus = &video(99)[..100_000];
        let contents = rar(&[(&other, bonus), (&flv(stage.title), &video(1))]);
        write(&folder.join("a.rar"), &contents);
        stage.imported(TORRENT, 1).await;
        stage.tick().await;
        let hidden = stage.hidden();
        assert_eq!(hidden.len(), 1);
        assert_eq!(files(&hidden[0]).into_values().collect::<Vec<_>>(), [bonus]);

        let listed = stage.listed(TORRENT).await;
        assert!(listed.iter().any(|path| path.ends_with(&other)), "{listed:?}");

        stage.mock.clients().qbittorrent.clear();
        stage.tick().await;
        assert_eq!(stage.hidden(), Vec::<PathBuf>::new());
        assert_eq!(files(&folder).into_values().collect::<Vec<_>>(), [contents]);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn the_archives_are_deleted_after_a_full_import_when_asked() {
    for app in APPS {
        let stage = Stage::with(app, "delete", Some(true)).await;
        let folder = stage.completed(USENET, stage.title);
        write_volumes(&folder, stage.title, &video(1));
        write(&folder.join("a.nfo"), b"x");
        stage.imported(USENET, 1).await;
        assert_eq!(files(&folder).into_keys().collect::<Vec<_>>(), ["a.nfo"]);
        assert_eq!(stage.hidden(), Vec::<PathBuf>::new());
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_failed_extraction_waits_for_its_tries_then_says_why() {
    for app in APPS {
        let stage = Stage::new(app, "failed").await;
        stage.grabbed(USENET).await;
        let folder = stage.completed(USENET, stage.title);
        let whole = rar(&[(&flv(stage.title), &video(1))]);
        write(&folder.join("a.rar"), &whole[..whole.len() / 2]);
        let mut waited = 0;
        let last = loop {
            stage.tick().await;
            let t = stage.tracked(USENET).unwrap();
            assert_eq!(t.state, Some(TrackedDownloadState::ImportPending));
            if t.status != Some(TrackedDownloadStatus::Ok) {
                break t;
            }
            assert_eq!(stage.notified(), 0);
            waited += 1;
            assert!(waited < 1000, "{:?}", t.messages);
            stage.minutes.fetch_add(1, Ordering::SeqCst);
            tokio::time::sleep(Duration::from_millis(5)).await;
        };
        // Three more tries, five minutes apart.
        assert!(waited >= 15, "{waited}");
        assert_eq!(last.status, Some(TrackedDownloadStatus::Warning));
        let why = last.messages;
        assert!(
            why[0].starts_with("Unable to extract the archives: a.rar"),
            "{why:?}"
        );
        assert!(stage.library().is_empty());
        assert_eq!(stage.hidden(), Vec::<PathBuf>::new());
        assert_eq!(files(&folder).len(), 1);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn with_the_extraction_off_the_archives_are_left_to_the_user() {
    for app in APPS {
        let stage = Stage::with(app, "off", None).await;
        stage.grabbed(USENET).await;
        let folder = stage.completed(USENET, stage.title);
        write(&folder.join("a.rar"), &rar(&[(&flv(stage.title), &video(1))]));
        for _ in 0..3 {
            stage.tick().await;
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        let t = stage.tracked(USENET).unwrap();
        assert_eq!(t.state, Some(TrackedDownloadState::ImportPending));
        assert_eq!(t.status, Some(TrackedDownloadStatus::Warning));
        assert_eq!(t.messages, ["Found archive file, might need to be extracted"]);
        assert_eq!(stage.imports(USENET).await, 0);
        assert_eq!(stage.hidden(), Vec::<PathBuf>::new());
        assert_eq!(files(&folder).len(), 1);
    }
}

/// The library knows it as if it had been extracted into the download.
#[tokio::test(flavor = "multi_thread")]
async fn a_movie_that_seeds_is_imported_and_keeps_its_archives() {
    let stage = Stage::new(Personality::Radarr, "movie").await;
    let folder = stage.completed(TORRENT, HOLDOVERS);
    write_volumes(&folder, "abc123", &video(1));
    let before = files(&folder);

    stage.imported(TORRENT, 1).await;
    assert_eq!(stage.library(), [video(1)]);
    stage.tick().await;
    assert!(stage.queue().is_empty());
    assert_eq!(stage.hidden(), Vec::<PathBuf>::new());
    assert_eq!(stage.mock.clients().qbittorrent.len(), 1);
    assert_eq!(files(&folder), before);
    let known: (String, String) = stage
        .db
        .call(|conn| {
            Ok(conn.query_row(
                "SELECT original_file_path, scene_name FROM movie_files WHERE movie_id = 116",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )?)
        })
        .await
        .unwrap();
    assert_eq!(known, (format!("{HOLDOVERS}/abc123.flv"), HOLDOVERS.to_string()));
}

/// Radarr takes no movie in parts: the user chooses, and what they import
/// from the extracted files is moved, though the torrent seeds.
#[tokio::test(flavor = "multi_thread")]
async fn a_movie_in_two_parts_is_left_to_a_manual_import() {
    let stage = Stage::new(Personality::Radarr, "parts").await;
    let folder = stage.completed(TORRENT, HOLDOVERS);
    let part = |n: u32| format!("{HOLDOVERS}.cd{n}");
    for n in 1..=2 {
        write_volumes(&folder, &part(n), &video(n));
    }
    let before = files(&folder);
    let mut tries = 0;
    let blocked = loop {
        stage.tick().await;
        let t = stage.tracked(TORRENT).unwrap();
        if t.state == Some(TrackedDownloadState::ImportBlocked) {
            break t;
        }
        tries += 1;
        assert!(tries < 1000, "{t:?}");
        tokio::time::sleep(Duration::from_millis(10)).await;
    };
    let multi_part = "File is suspected multi-part file, Radarr doesn't support this";
    assert_eq!(blocked.messages, [multi_part, multi_part]);
    stage.tick().await;
    assert_eq!(stage.notified(), 1);
    let listed = stage.listed(TORRENT).await;
    assert_eq!(listed.len(), 2, "{listed:?}");

    let first = listed.iter().find(|p| p.ends_with(&flv(&part(1)))).unwrap();
    let choice = json!({
        "path": first, "folderName": HOLDOVERS, "movieId": 116, "downloadId": TORRENT,
        "quality": {"quality": {"id": 3}, "revision": {"version": 1}}, "languages": [{"id": 1}],
    });
    let body = json!({"importMode": "auto", "files": [choice]});
    stage
        .run(CommandBody::parse_for(Personality::Radarr, "ManualImport", &body).unwrap())
        .await;
    stage.tick().await;
    assert_eq!(stage.imports(TORRENT).await, 1);
    assert_eq!(stage.library(), [video(1)]);
    let hidden = stage.hidden();
    assert_eq!(hidden.len(), 1);
    assert_eq!(files(&hidden[0]).into_values().collect::<Vec<_>>(), [video(2)]);
    assert_eq!(files(&folder), before);
}

/// A download whose archive holds no video but a program, from an indexer
/// with these Fail Downloads.
async fn fake(app: Personality, test: &str, fail_downloads: &[i64]) -> Stage {
    let stage = Stage::new(app, test).await;
    let settings = json!({ "failDownloads": fail_downloads });
    let indexer = provider(ProviderKind::Indexer, 3, "Newznab", settings, json!({}));
    stage.grabbed(USENET).await;
    let (of, id, event) = match app {
        Personality::Sonarr => ("series_id", 1, "downloadGrabbed"),
        _ => ("movie_id", 116, "1"),
    };
    let title = stage.title;
    let date = stage.runtime.now().format("%Y-%m-%dT%H:%M:%SZ").to_string();
    stage
        .db
        .call(move |conn| {
            store::providers::insert_provider(conn, &indexer)?;
            // No search for another one.
            store::config::set_config(conn, "AutoRedownloadFailed", "False")?;
            let row = store::sequence::next_id(conn, "download_history")?;
            conn.execute(
                &format!(
                    "INSERT INTO download_history (id, {of}, event_type, download_id, source_title, date, protocol, indexer_id)
                     VALUES ({row}, {id}, '{event}', ?1, ?2, ?3, 'usenet', 3)"
                ),
                [USENET, title, &date],
            )?;
            Ok(())
        })
        .await
        .unwrap();
    let folder = stage.completed(USENET, title);
    write(&folder.join("a.rar"), &rar(&[("setup.exe", b"x")]));
    stage
}

/// How many times the release of the stage is in the blocklist.
async fn blocked(stage: &Stage) -> i64 {
    let title = stage.title;
    stage
        .db
        .call(move |conn| {
            let count = "SELECT COUNT(*) FROM blocklist WHERE source_title = ?1";
            Ok(conn.query_row(count, [title], |row| row.get(0))?)
        })
        .await
        .unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_program_in_an_archive_fails_the_download_when_the_indexer_says_so() {
    for app in APPS {
        let stage = fake(app, "fake-failed", &[0]).await;
        let mut tries = 0;
        while blocked(&stage).await == 0 {
            stage.tick().await;
            tries += 1;
            assert!(tries < 1000, "{app:?}: {:?}", stage.tracked(USENET));
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        stage.tick().await;
        assert_eq!(blocked(&stage).await, 1);
        assert_eq!(stage.imports(USENET).await, 0);
        assert_eq!(stage.hidden(), Vec::<PathBuf>::new());
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_program_in_an_archive_is_what_the_queue_warns_of() {
    for app in APPS {
        let stage = fake(app, "fake-warned", &[]).await;
        let mut tries = 0;
        let warned = loop {
            stage.tick().await;
            let t = stage.tracked(USENET).unwrap();
            if t.status != Some(TrackedDownloadStatus::Ok) {
                break t;
            }
            tries += 1;
            assert!(tries < 1000, "{app:?}: {t:?}");
            tokio::time::sleep(Duration::from_millis(10)).await;
        };
        assert_eq!(warned.messages, ["Caution: Found executable file"], "{app:?}");
        assert_eq!(warned.state, Some(TrackedDownloadState::ImportPending));
        assert_eq!(blocked(&stage).await, 0);
    }
}
