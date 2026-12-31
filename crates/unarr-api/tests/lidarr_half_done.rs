//! Lidarr: many artists edited at once, and imports, are done whole or not
//! at all; the queue's count on the hub has the releases on hold; a scan that
//! fails tells what it had done.

use std::path::{Path, PathBuf};
use std::time::Duration;

use axum::body::Body;
use axum::http::{Request, StatusCode};
use http_body_util::BodyExt;
use serde_json::{json, Value};
use tower::ServiceExt;
use unarr_api::{AppState, LogBuffer, RuntimeInfo, Settings};
use unarr_core::{Db, Personality};

const API_KEY: &str = "0123456789abcdef0123456789abcdef";
const ARTIST: i64 = 27;
const ALBUM: i64 = 1344;
/// The release's four tracks and their clips.
const TRACKS: [(i64, &str); 4] = [
    (
        229235,
        "Franz Ferdinand - Remixes - 01 - The Fallen (Ruined by Justice).mp3",
    ),
    (
        229236,
        "Franz Ferdinand - Remixes - 02 - I’m Your Villain (Remixed by Lindstrom).mp3",
    ),
    (
        229237,
        "Franz Ferdinand - Remixes - 03 - Do You Want To (Erol Alkan’s Glam Racket).mp3",
    ),
    (
        229238,
        "Franz Ferdinand - Remixes - 04 - Outsiders (Remixed by Isolée).mp3",
    ),
];
const RELEASE: i64 = 13520;

fn fixture_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures")
}

fn build_state(root: &Path) -> AppState {
    let dir = fixture_dir().join("lidarr");
    let db = Db::open_in_memory_for(Personality::Lidarr).expect("in-memory db");
    unarr_import::lidarr::import(&dir.join("lidarr.db"), &db).expect("import fixture");
    db.call_blocking(|conn| unarr_core::music::defaults::ensure(conn))
        .expect("the start's defaults");
    let host = unarr_import::config_xml::read(&dir.join("config.xml"), Personality::Lidarr.default_port())
        .expect("config.xml");
    let settings = Settings::from_host_config(host, Personality::Lidarr);
    let app_data = root.join("appdata");
    std::fs::create_dir_all(app_data.join("logs")).expect("app data");
    let mut runtime = RuntimeInfo::detect(app_data.clone());
    runtime.media_cover_dir = app_data.join("MediaCover");
    AppState::new(Personality::Lidarr, db, settings, runtime, LogBuffer::new())
}

async fn call(app: &axum::Router, method: &str, path: &str, body: Option<Value>) -> (StatusCode, Value) {
    let mut req = Request::builder()
        .method(method)
        .uri(path)
        .header("X-Api-Key", API_KEY)
        .extension(axum::extract::ConnectInfo(std::net::SocketAddr::from((
            [127, 0, 0, 1],
            40000,
        ))));
    let body = match body {
        Some(json) => {
            req = req.header("content-type", "application/json");
            Body::from(json.to_string())
        }
        None => Body::empty(),
    };
    let response = app.clone().oneshot(req.body(body).unwrap()).await.unwrap();
    let status = response.status();
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    (status, serde_json::from_slice(&bytes).unwrap_or(Value::Null))
}

async fn track_file_of(state: &AppState, track: i64) -> Option<String> {
    state
        .db()
        .call(move |conn| {
            Ok(conn
                .query_row(
                    "SELECT f.path FROM tracks t JOIN track_files f ON f.id = t.track_file_id WHERE t.id = ?1",
                    [track],
                    |r| r.get::<_, String>(0),
                )
                .ok())
        })
        .await
        .unwrap()
}

async fn settle(state: &AppState) {
    let runtime = state.commands().unwrap();
    tokio::time::timeout(Duration::from_secs(60), runtime.wait_idle())
        .await
        .expect("commands finish within a minute");
    tokio::time::timeout(Duration::from_secs(60), runtime.flush_events())
        .await
        .expect("the hub relay catches up");
}

/// `sql` run on the database.
async fn sql(state: &AppState, sql: &str) {
    let sql = sql.to_string();
    state
        .db()
        .call(move |conn| Ok(conn.execute_batch(&sql)?))
        .await
        .unwrap();
}

/// The path of an artist, and whether it is monitored.
async fn artist(state: &AppState, id: i64) -> (String, bool) {
    state
        .db()
        .call(move |conn| {
            Ok(
                conn.query_row("SELECT path, monitored FROM artists WHERE id = ?1", [id], |r| {
                    Ok((r.get(0)?, r.get(1)?))
                })?,
            )
        })
        .await
        .unwrap()
}

/// The rows of the files at `path`.
async fn rows_at(state: &AppState, path: &str) -> i64 {
    let path = path.to_string();
    state
        .db()
        .call(move |conn| {
            Ok(
                conn.query_row("SELECT count(*) FROM track_files WHERE path = ?1", [path], |r| {
                    r.get(0)
                })?,
            )
        })
        .await
        .unwrap()
}

#[tokio::test]
async fn an_edit_of_many_artists_changes_all_or_none() {
    let root = std::env::temp_dir().join(format!("unarr-lidarr-editor-{}", std::process::id()));
    let state = build_state(&root);
    let app = unarr_api::router(state.clone());
    let edit = |body: Value| call(&app, "PUT", "/api/v1/artist/editor", Some(body));
    let before = (artist(&state, 27).await, artist(&state, 51).await);
    assert!(before.0 .1 && before.1 .1, "{before:?}");

    // The second write fails: the first artist is as it was.
    sql(
        &state,
        "CREATE TRIGGER refused BEFORE UPDATE ON artists WHEN OLD.id = 51
           BEGIN SELECT RAISE(ABORT, 'refused'); END;",
    )
    .await;
    let (status, answer) = edit(json!({"artistIds": [27, 51], "monitored": false})).await;
    assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR, "{answer}");
    assert_eq!((artist(&state, 27).await, artist(&state, 51).await), before);
    sql(&state, "DROP TRIGGER refused").await;

    // A root folder the library does not have.
    let (status, answer) = edit(json!({"artistIds": [27], "rootFolderPath": "/nowhere"})).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{answer}");
    assert_eq!(answer[0]["propertyName"], "RootFolderPath", "{answer}");

    // The second artist's new folder is another's: neither is moved.
    sql(
        &state,
        "INSERT INTO root_folders (path) VALUES ('/other');
         UPDATE artists SET path = '/other/Franz Ferdinand' WHERE id = 39;",
    )
    .await;
    let (status, answer) = edit(json!({"artistIds": [51, 27], "rootFolderPath": "/other"})).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{answer}");
    assert_eq!(answer[0]["errorCode"], "ArtistPathValidator", "{answer}");
    assert_eq!((artist(&state, 27).await, artist(&state, 51).await), before);
    let _ = std::fs::remove_dir_all(&root);
}

#[tokio::test]
async fn the_queue_status_on_the_hub_counts_the_releases_on_hold() {
    let root = std::env::temp_dir().join(format!("unarr-lidarr-hold-{}", std::process::id()));
    let state = build_state(&root);
    state
        .db()
        .call(|conn| {
            conn.execute("DELETE FROM providers WHERE kind = 'downloadclient'", [])?;
            let title = "Franz Ferdinand - Remixes (2006) FLAC";
            let release = unarr_core::indexers::rss::ReleaseInfo {
                guid: "on-hold".into(),
                title: title.into(),
                ..Default::default()
            };
            conn.execute(
                "INSERT INTO pending_releases (id, artist_id, title, added, release, parsed_album_info, reason)
                 VALUES (1, ?1, ?2, '2026-12-25T10:00:00Z', ?3, ?4, 0)",
                rusqlite::params![
                    ARTIST,
                    title,
                    serde_json::to_string(&release)?,
                    json!({"albumIds": [ALBUM]}).to_string()
                ],
            )?;
            Ok(())
        })
        .await
        .unwrap();
    let app = unarr_api::router(state.clone());
    let (status, answered) = call(&app, "GET", "/api/v1/queue/status", None).await;
    assert_eq!(status, StatusCode::OK, "{answered}");
    assert_eq!(answered["totalCount"], 1, "{answered}");
    assert_eq!(answered["count"], 1, "{answered}");

    let mut hub = state.hub().subscribe();
    unarr_api::routes::lidarr::queue::broadcast_queue(&state);
    let told = tokio::time::timeout(Duration::from_secs(30), async {
        loop {
            let message = hub.recv().await.unwrap();
            if message["name"] == "queue/status" {
                return message["body"]["resource"].clone();
            }
        }
    })
    .await
    .expect("the status on the hub");
    assert_eq!(told, answered);
    let _ = std::fs::remove_dir_all(&root);
}

/// The names in a folder, sorted.
fn names(folder: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(folder)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_import_whose_rows_cannot_be_written_moves_nothing() {
    let root = std::env::temp_dir().join(format!("unarr-lidarr-undo-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let (music, other) = (root.join("music"), root.join("other"));
    let downloads = root.join("downloads/remixes");
    std::fs::create_dir_all(music.join("Franz Ferdinand")).unwrap();
    std::fs::create_dir_all(&other).unwrap();
    std::fs::create_dir_all(&downloads).unwrap();
    let mock = unarr_mock::Mock::start_with(
        unarr_mock::fixtures_dir(),
        0,
        unarr_mock::MockDirs {
            downloads: Some(root.join("downloads")),
            tv: None,
            movies: None,
            music: Some(music.clone()),
        },
    )
    .await
    .expect("a mock on a free port");
    let state = build_state(&root);
    state.set_metadata_upstreams(unarr_core::metadata::Upstreams::mock(&mock.url()));
    let (music_text, other_text) = (
        music.to_string_lossy().into_owned(),
        other.to_string_lossy().into_owned(),
    );
    let new_root = other_text.clone();
    state
        .db()
        .call(move |conn| {
            for table in ["root_folders", "artists"] {
                conn.execute(
                    &format!("UPDATE {table} SET path = ?1 || substr(path, 7) WHERE path LIKE '/music%'"),
                    [&music_text],
                )?;
            }
            conn.execute("INSERT INTO root_folders (path) VALUES (?1)", [&new_root])?;
            conn.execute_batch("UPDATE tracks SET track_file_id = 0; DELETE FROM track_files;")?;
            Ok(())
        })
        .await
        .unwrap();
    state.start_runtime().await.expect("the runtime");
    let runtime = state.commands().unwrap().clone();
    if let Some(watching) = runtime.root_folder_watching() {
        // The scans below are queued by hand.
        watching.set_debounce(Duration::from_secs(86_400));
    }
    let app = unarr_api::router(state.clone());
    let sources: Vec<PathBuf> = TRACKS
        .iter()
        .map(|(_, name)| {
            let source = downloads.join(name);
            std::fs::copy(fixture_dir().join("music/tagged").join(name), &source).unwrap();
            source
        })
        .collect();
    let import = |mode: &'static str, which: std::ops::Range<usize>| {
        let files: Vec<Value> = which
            .map(|i| {
                json!({
                    "path": sources[i].to_string_lossy(),
                    "artistId": ARTIST,
                    "albumId": ALBUM,
                    "albumReleaseId": RELEASE,
                    "trackIds": [TRACKS[i].0],
                    "quality": {"quality": {"id": 22, "name": "MP3-128"}, "revision": {"version": 1, "real": 0, "isRepack": false}},
                    "indexerFlags": 0,
                    "disableReleaseSwitching": false
                })
            })
            .collect();
        let body = json!({
            "name": "ManualImport",
            "importMode": mode,
            "replaceExistingFiles": false,
            "files": files
        });
        let (app, state) = (app.clone(), state.clone());
        async move {
            let (status, answer) = call(&app, "POST", "/api/v1/command", Some(body)).await;
            assert_eq!(status, StatusCode::CREATED, "{answer}");
            settle(&state).await;
        }
    };

    import("copy", 0..1).await;
    let first = track_file_of(&state, TRACKS[0].0).await.expect("the import");

    // The file gone from the disk, its row left with no track: the files
    // imported now, one at that path, all get their rows.
    std::fs::remove_file(&first).unwrap();
    sql(&state, "UPDATE tracks SET track_file_id = 0").await;
    assert_eq!(rows_at(&state, &first).await, 1);
    import("copy", 0..2).await;
    assert_eq!(track_file_of(&state, TRACKS[0].0).await, Some(first.clone()));
    assert!(track_file_of(&state, TRACKS[1].0).await.is_some());
    assert_eq!(rows_at(&state, &first).await, 1);

    // The rows refused: what was moved is back, what was copied is gone.
    let album = Path::new(&first).parent().unwrap();
    let (library, waiting) = (names(album), names(&downloads));
    sql(
        &state,
        "CREATE TRIGGER refused BEFORE INSERT ON track_files BEGIN SELECT RAISE(ABORT, 'refused'); END;",
    )
    .await;
    for (mode, which) in [("move", 2..3), ("copy", 3..4)] {
        import(mode, which).await;
        assert_eq!(names(album), library, "{mode}");
        assert_eq!(names(&downloads), waiting, "{mode}");
    }
    sql(&state, "DROP TRIGGER refused").await;
    import("move", 2..3).await;
    assert!(track_file_of(&state, TRACKS[2].0).await.is_some());
    assert!(!sources[2].exists());

    // A folder and one inside it scanned together: one row for the file.
    let unknown = music.join("Other/unknown.mp3");
    std::fs::create_dir_all(unknown.parent().unwrap()).unwrap();
    std::fs::write(&unknown, b"not audio").unwrap();
    let (status, answer) = call(
        &app,
        "POST",
        "/api/v1/command",
        Some(json!({
            "name": "RescanFolders",
            "folders": [music.to_string_lossy(), unknown.parent().unwrap().to_string_lossy()],
            "filter": "known",
            "addNewArtists": false
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{answer}");
    settle(&state).await;
    assert_eq!(rows_at(&state, &unknown.to_string_lossy()).await, 1);

    // A new root folder for the artist: the files follow the edit.
    let (status, answer) = call(
        &app,
        "PUT",
        "/api/v1/artist/editor",
        Some(json!({"artistIds": [ARTIST], "rootFolderPath": other_text, "moveFiles": true})),
    )
    .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{answer}");
    settle(&state).await;
    let moved = track_file_of(&state, TRACKS[0].0).await.unwrap();
    assert!(Path::new(&moved).starts_with(&other), "{moved}");
    assert!(Path::new(&moved).is_file(), "{moved}");

    // Files that stay: the artist keeps the name of its folder, which is
    // not the naming's, and the rows follow.
    std::fs::rename(other.join("Franz Ferdinand"), other.join("FF")).unwrap();
    sql(
        &state,
        "UPDATE artists SET path = replace(path, 'other/Franz Ferdinand', 'other/FF');
         UPDATE track_files SET path = replace(path, 'other/Franz Ferdinand/', 'other/FF/');",
    )
    .await;
    let (status, answer) = call(
        &app,
        "PUT",
        "/api/v1/artist/editor",
        Some(json!({"artistIds": [ARTIST], "rootFolderPath": music.to_string_lossy(), "moveFiles": false})),
    )
    .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{answer}");
    settle(&state).await;
    let kept = music.join("FF");
    assert_eq!(artist(&state, ARTIST).await.0, kept.to_string_lossy());
    let row = track_file_of(&state, TRACKS[0].0).await.unwrap();
    assert!(Path::new(&row).starts_with(&kept), "{row}");
    assert!(other.join("FF").is_dir() && !kept.exists());
    let _ = std::fs::remove_dir_all(&root);
}

/// The folder read first lost its file, the next one cannot be read: the
/// command fails, and the hub hears of the file.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_scan_that_fails_tells_what_it_deleted() {
    let root = std::env::temp_dir().join(format!("unarr-lidarr-scan-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let music = root.join("music");
    std::fs::create_dir_all(music.join("Other")).unwrap();
    let state = build_state(&root);
    let (folder, artist) = (
        music.to_string_lossy().into_owned(),
        music.join("Franz Ferdinand").to_string_lossy().into_owned(),
    );
    let gone = format!("{artist}/gone.mp3");
    sql(
        &state,
        &format!(
            "UPDATE tracks SET track_file_id = 0; DELETE FROM track_files; DELETE FROM root_folders;
             INSERT INTO root_folders (path) VALUES ('{folder}');
             UPDATE artists SET path = '{artist}' WHERE id = {ARTIST};
             INSERT INTO track_files (id, album_id, path, quality, date_added, modified)
               VALUES (1, {ALBUM}, '{gone}', '{{\"quality\": 3, \"revision\": {{\"version\": 1, \"real\": 0, \"isRepack\": false}}}}',
                       '2020-01-01T00:00:00Z', '2020-01-01T00:00:00Z');
             UPDATE tracks SET track_file_id = 1 WHERE id = {};",
            TRACKS[0].0
        ),
    )
    .await;
    state.start_runtime().await.expect("the runtime");
    if let Some(watching) = state.commands().unwrap().root_folder_watching() {
        watching.set_debounce(Duration::from_secs(86_400));
    }
    let app = unarr_api::router(state.clone());
    let mut hub = state.hub().subscribe();
    // Longer than a name can be: the disk does not say whether it is there.
    let unreadable = format!("{folder}/{}", "x".repeat(300));
    let (status, answer) = call(
        &app,
        "POST",
        "/api/v1/command",
        Some(json!({"name": "RescanFolders", "folders": [artist, unreadable], "filter": "known"})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{answer}");
    settle(&state).await;
    let (_, command) = call(&app, "GET", &format!("/api/v1/command/{}", answer["id"]), None).await;
    assert_eq!(command["status"], "failed", "{command}");
    assert_eq!(rows_at(&state, &gone).await, 0);
    let mut told = false;
    while let Ok(m) = hub.try_recv() {
        told |= m["name"] == "trackfile" && m["body"]["action"] == "deleted";
    }
    assert!(told, "the hub hears of the file deleted");
    let _ = std::fs::remove_dir_all(&root);
}
