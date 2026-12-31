//! The archives of completed downloads in Sonarr, end to end: a download at
//! a mock client, its extraction, the episodes in the library, the client's
//! own files as they should be and the queue empty. What an archive can hold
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
use unarr_core::downloadclients::{DownloadClientService, SONARR};
use unarr_core::downloads::{Downloads, TrackedDownload, TrackedDownloadState, TrackedDownloadStatus};
use unarr_core::extract::Extractor;
use unarr_core::mediafiles::decide::Environment;
use unarr_core::mediafiles::manual;
use unarr_core::model::{HistoryEntry, HistoryEvent, Protocol, Provider, ProviderKind, QualityModel};
use unarr_core::store::download_history::{DownloadHistoryEntry, DownloadHistoryEvent};
use unarr_core::{store, Personality};
use unarr_mock::clients::{Item, ItemState, MOCK_PASSWORD, MOCK_USER};
use unarr_mock::{fixtures_dir, Mock, MockDirs, API_KEY};

const PITT: &str = "The.Pitt.S01E01.1080p.WEB.H264-GROUP";
const USENET: &str = "nzo_1";
const TORRENT: &str = "0123456789ABCDEF0123456789ABCDEF01234567";
const INDEXER: i64 = 3;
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
    downloads: Arc<Downloads>,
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
        let root = std::env::temp_dir().join(format!("unarr-archives-{}-{test}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let dirs = MockDirs {
            downloads: Some(root.join("downloads")),
            ..MockDirs::default()
        };
        let mock = Mock::start_with(fixtures_dir(), 0, dirs).await.unwrap();
        // It starts empty at its first request, which would forget what
        // the test gives it.
        mock.clients().reset();
        let db = Db::open_in_memory_for(Personality::Sonarr).unwrap();
        unarr_import::sonarr::import(&fixtures_dir().join("sonarr/sonarr.db"), &db).unwrap();
        std::fs::create_dir_all(root.join("tv")).unwrap();
        let (url, port, base) = (mock.url(), mock.port(), root.to_str().unwrap().to_string());
        // Archives are deleted only where the client lets them, and a client
        // that drops the download deletes everything by itself.
        let remove = extract != Some(true);
        db.call(move |conn| {
            conn.execute(
                "DELETE FROM providers WHERE kind IN ('indexer', 'downloadClient', 'notification')",
                [],
            )?;
            for table in ["root_folders", "series"] {
                conn.execute(&format!("UPDATE {table} SET path = ?1 || path"), [&base])?;
            }
            let on = json!({"enable": true, "priority": 1, "removeCompletedDownloads": remove, "removeFailedDownloads": true});
            for (id, client, settings) in [
                (
                    4,
                    "Sabnzbd",
                    json!({"host": "127.0.0.1", "port": port, "urlBase": "/sabnzbd", "apiKey": API_KEY, "tvCategory": "tv"}),
                ),
                (
                    5,
                    "QBittorrent",
                    json!({"host": "127.0.0.1", "port": port, "urlBase": "/qbittorrent", "username": MOCK_USER,
                        "password": MOCK_PASSWORD, "tvCategory": "tv"}),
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
        let clients = DownloadClientService::with_client(db.clone(), http, SONARR);
        let downloads = Arc::new(Downloads::new(db.clone(), clients));
        let go = Arc::new(AtomicBool::new(true));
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
        let minutes = Arc::new(AtomicI64::new(0));
        let clock = {
            let minutes = minutes.clone();
            move || {
                let start: DateTime<Utc> = "2026-11-11T17:00:00Z".parse().unwrap();
                start + TimeDelta::minutes(minutes.load(Ordering::SeqCst))
            }
        };
        let runtime = Runtime::new(db.clone(), downloads.clone(), Arc::new(clock), Default::default())
            .await
            .unwrap();
        Stage {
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
            category: "tv".into(),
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
        let entry = HistoryEntry {
            id: 0,
            series_id: 1,
            episode_id: 1,
            source_title: Some(PITT.into()),
            date: self.runtime.now(),
            event_type: HistoryEvent::Grabbed,
            quality: QualityModel::default(),
            languages: vec![1],
            data: json!({"indexer": "Indexer", "protocol": "1"}),
            download_id: Some(id.into()),
        };
        self.db
            .call(move |conn| {
                store::history::insert(conn, &entry)?;
                let grab = DownloadHistoryEntry {
                    id: 0,
                    event_type: DownloadHistoryEvent::DownloadGrabbed,
                    series_id: 1,
                    download_id: entry.download_id.clone().unwrap(),
                    source_title: PITT.into(),
                    date: entry.date,
                    protocol: Protocol::Usenet,
                    indexer_id: INDEXER,
                    download_client_id: 4,
                    release: None,
                    data: json!({"indexer": "Indexer"}),
                };
                store::download_history::insert(conn, &grab)?;
                Ok(())
            })
            .await
            .unwrap();
    }

    /// The check of the downloads, as the timer asks for it.
    async fn tick(&self) {
        let model = self
            .runtime
            .queue()
            .push(
                CommandBody::RefreshMonitoredDownloads,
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
        panic!("not imported: {:?}", self.downloads.tracked(id));
    }

    /// How many files of a download were imported, by the history.
    async fn imports(&self, id: &str) -> usize {
        let id = id.to_string();
        self.db
            .call(move |conn| {
                Ok(store::history::find_by_download_id(conn, &id)?
                    .iter()
                    .filter(|h| h.event_type == HistoryEvent::DownloadFolderImported)
                    .count())
            })
            .await
            .unwrap()
    }

    fn notified(&self) -> usize {
        self.mock
            .requests()
            .iter()
            .filter(|r| r.path == "/webhook")
            .count()
    }

    /// The episodes in the library, by the end of their names.
    fn library(&self) -> Vec<Vec<u8>> {
        files(&self.root.join("tv")).into_values().collect()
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

/// Bytes that do not pack, different for each episode.
fn video(episode: u32) -> Vec<u8> {
    let mut x = episode.wrapping_mul(2_654_435_761) | 1;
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

fn messages(t: &TrackedDownload) -> Vec<String> {
    t.status_messages
        .iter()
        .flat_map(|m| m.messages.clone())
        .collect()
}

/// The sample beside the archives is all that Sonarr sees at first.
#[tokio::test(flavor = "multi_thread")]
async fn a_usenet_download_left_packed_with_its_sample_is_extracted_and_imported() {
    let stage = Stage::new("usenet").await;
    let folder = stage.completed(USENET, PITT);
    write_volumes(&folder, PITT, &video(1));
    let sample = std::fs::read(fixtures_dir().join("media/sample.mkv")).unwrap();
    write(&folder.join(format!("{PITT}-sample.mkv")), &sample);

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
        let messages = queue[0].status_messages.as_ref().unwrap();
        assert_eq!(messages.len(), 1);
        assert!(messages[0].messages[0].contains("xtract"), "{messages:?}");
        assert_eq!(stage.imports(USENET).await, 0);
        assert_eq!(stage.notified(), 0);
    }
    stage.go.store(true, Ordering::SeqCst);

    stage.imported(USENET, 1).await;
    assert_eq!(stage.library(), [video(1)]);
    assert!(stage.notified() > 0);
    stage.tick().await;
    assert!(stage.downloads.queue().is_empty());
    assert_eq!(stage.hidden(), Vec::<PathBuf>::new());
    assert!(stage.mock.clients().sabnzbd.is_empty(), "the client dropped it");
    assert!(!folder.exists());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_season_pack_that_seeds_is_imported_and_keeps_its_archives() {
    let stage = Stage::new("pack").await;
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
    assert!(stage.downloads.queue().is_empty());
    assert_eq!(stage.hidden(), Vec::<PathBuf>::new());
    assert_eq!(stage.mock.clients().qbittorrent.len(), 1);
    assert_eq!(files(&folder), before);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_download_that_is_an_archive_with_no_folder_is_imported() {
    let stage = Stage::new("lone").await;
    let archive = stage.completed(TORRENT, &format!("{PITT}.rar"));
    // The name of the release says which episode it is, not this one.
    let contents = rar(&[(&flv("abc123"), &video(1))]);
    write(&archive, &contents);
    stage.imported(TORRENT, 1).await;
    assert_eq!(stage.library(), [video(1)]);
    assert_eq!(std::fs::read(&archive).unwrap(), contents);
    assert_eq!(stage.hidden(), Vec::<PathBuf>::new());
}

/// One beside the archive, one packed in an archive of its own.
#[tokio::test(flavor = "multi_thread")]
async fn the_subtitles_of_an_extracted_episode_are_imported_with_it() {
    let stage = Stage::new("subtitles").await;
    stage
        .db
        .call(|conn| {
            store::config::set_config(conn, "ImportExtraFiles", "True")?;
            store::config::set_config(conn, "ExtraFileExtensions", "srt")?;
            Ok(())
        })
        .await
        .unwrap();
    let folder = stage.completed(TORRENT, PITT);
    write(&folder.join("a.rar"), &rar(&[(&flv(PITT), &video(1))]));
    write(
        &folder.join("b.rar"),
        &rar(&[(&format!("{PITT}.it.srt"), b"packed")]),
    );
    write(&folder.join(format!("{PITT}.en.srt")), b"loose");
    let before = files(&folder);
    stage.imported(TORRENT, 1).await;
    let mut library = stage.library();
    library.sort();
    let mut expected = [video(1), b"packed".to_vec(), b"loose".to_vec()];
    expected.sort();
    assert_eq!(library, expected);
    assert_eq!(files(&folder), before);
    assert_eq!(stage.hidden(), Vec::<PathBuf>::new());
}

#[tokio::test(flavor = "multi_thread")]
async fn the_extracted_files_get_the_permissions_of_the_application() {
    let stage = Stage::new("permissions").await;
    let folder = stage.completed(USENET, PITT);
    let mut archive = Builder::new(ArchiveVersion::Rar50).store(true);
    archive
        .add_bytes(flv(PITT).into_bytes(), video(1), None, Some(0o100_777))
        .unwrap();
    write(&folder.join("a.rar"), &archive.to_bytes().unwrap());
    stage.imported(USENET, 1).await;
    let name = files(&stage.root.join("tv")).into_keys().next().unwrap();
    let file = std::fs::metadata(stage.root.join("tv").join(name)).unwrap();
    assert_eq!(file.permissions().mode() & 0o777, 0o640);
}

/// They stay for a manual import, which lists them, until the download
/// leaves the client.
#[tokio::test(flavor = "multi_thread")]
async fn nothing_extracted_is_deleted_when_a_file_is_not_imported() {
    let stage = Stage::new("kept").await;
    let folder = stage.completed(TORRENT, PITT);
    // An episode the series does not have.
    let other = flv("The.Pitt.S01E99.1080p.WEB.H264-GROUP");
    let contents = rar(&[(&flv(PITT), &video(1)), (&other, &video(99))]);
    write(&folder.join("a.rar"), &contents);
    stage.imported(TORRENT, 1).await;
    stage.tick().await;
    let hidden = stage.hidden();
    assert_eq!(hidden.len(), 1);
    assert_eq!(files(&hidden[0]).into_values().collect::<Vec<_>>(), [video(99)]);

    let (db, downloads) = (stage.db.clone(), stage.downloads.clone());
    let now = stage.runtime.now();
    let listed = tokio::task::spawn_blocking(move || {
        let env = db
            .call_blocking(move |conn| Environment::load(conn, now))
            .unwrap();
        manual::get_media_files(&db, &env, &downloads, None, Some(TORRENT), None, false)
    })
    .await
    .unwrap();
    assert!(
        listed.iter().any(|item| item.path.ends_with(&other)),
        "{:?}",
        listed.iter().map(|item| &item.path).collect::<Vec<_>>()
    );

    stage.mock.clients().qbittorrent.clear();
    stage.tick().await;
    assert_eq!(stage.hidden(), Vec::<PathBuf>::new());
    assert_eq!(files(&folder).into_values().collect::<Vec<_>>(), [contents]);
}

#[tokio::test(flavor = "multi_thread")]
async fn the_archives_are_deleted_after_a_full_import_when_asked() {
    let stage = Stage::with("delete", Some(true)).await;
    let folder = stage.completed(USENET, PITT);
    write_volumes(&folder, PITT, &video(1));
    write(&folder.join("a.nfo"), b"x");
    stage.imported(USENET, 1).await;
    assert_eq!(files(&folder).into_keys().collect::<Vec<_>>(), ["a.nfo"]);
    assert_eq!(stage.hidden(), Vec::<PathBuf>::new());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_failed_extraction_waits_for_its_tries_then_says_why() {
    let stage = Stage::new("failed").await;
    stage.grabbed(USENET).await;
    let folder = stage.completed(USENET, PITT);
    let whole = rar(&[(&flv(PITT), &video(1))]);
    write(&folder.join("a.rar"), &whole[..whole.len() / 2]);
    let mut waited = 0;
    let last = loop {
        stage.tick().await;
        let t = stage.downloads.tracked(USENET).unwrap();
        assert_eq!(t.state, TrackedDownloadState::ImportPending);
        if t.status != TrackedDownloadStatus::Ok {
            break t;
        }
        assert_eq!(stage.notified(), 0);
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
        why[0].starts_with("Unable to extract the archives: a.rar"),
        "{why:?}"
    );
    assert!(stage.library().is_empty());
    assert_eq!(stage.hidden(), Vec::<PathBuf>::new());
    assert_eq!(files(&folder).len(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn with_the_extraction_off_the_archives_are_left_to_the_user() {
    let stage = Stage::with("off", None).await;
    stage.grabbed(USENET).await;
    let folder = stage.completed(USENET, PITT);
    write(&folder.join("a.rar"), &rar(&[(&flv(PITT), &video(1))]));
    for _ in 0..3 {
        stage.tick().await;
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let t = stage.downloads.tracked(USENET).unwrap();
    assert_eq!(t.state, TrackedDownloadState::ImportPending);
    assert_eq!(t.status, TrackedDownloadStatus::Warning);
    assert_eq!(messages(&t), ["Found archive file, might need to be extracted"]);
    assert_eq!(stage.imports(USENET).await, 0);
    assert_eq!(stage.hidden(), Vec::<PathBuf>::new());
    assert_eq!(files(&folder).len(), 1);
}

/// A fake release: what is in its archive is no video.
async fn fake(test: &str, fail_downloads: &[i64]) -> Stage {
    let stage = Stage::new(test).await;
    let mut indexer = provider(
        ProviderKind::Indexer,
        INDEXER,
        "Newznab",
        json!({ "failDownloads": fail_downloads }),
        json!({}),
    );
    indexer.name = "Indexer".into();
    stage
        .db
        .call(move |conn| {
            store::providers::insert_provider(conn, &indexer)?;
            store::config::set_config(conn, "AutoRedownloadFailed", "False")?;
            Ok(())
        })
        .await
        .unwrap();
    stage.grabbed(USENET).await;
    let folder = stage.completed(USENET, PITT);
    write(&folder.join("a.rar"), &rar(&[("setup.exe", b"x")]));
    stage
}

#[tokio::test(flavor = "multi_thread")]
async fn an_executable_in_an_archive_fails_the_download_when_the_indexer_says_so() {
    let stage = fake("fake-failed", &[0]).await;
    for _ in 0..1000 {
        stage.tick().await;
        let blocked = stage
            .db
            .call(|conn| store::history::blocklist_for_series(conn, 1))
            .await
            .unwrap();
        if !blocked.is_empty() {
            assert_eq!(stage.imports(USENET).await, 0);
            assert_eq!(stage.hidden(), Vec::<PathBuf>::new());
            return;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("not failed: {:?}", stage.downloads.tracked(USENET));
}

#[tokio::test(flavor = "multi_thread")]
async fn an_executable_in_an_archive_is_named_in_the_warning() {
    let stage = fake("fake-warned", &[]).await;
    for _ in 0..1000 {
        stage.tick().await;
        let t = stage.downloads.tracked(USENET).unwrap();
        if t.status == TrackedDownloadStatus::Warning {
            assert_eq!(messages(&t), ["Caution: Found executable file"]);
            assert_eq!(t.state, TrackedDownloadState::ImportPending);
            return;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("no warning: {:?}", stage.downloads.tracked(USENET));
}
