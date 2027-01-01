//! Lidarr's `CompletedDownloadService` (`Check`, `Import`, `VerifyImport`),
//! `DownloadedTracksImportService.ProcessPath` and the part of
//! `DownloadProcessingService` that imports: a finished download whose
//! artist is known is imported from the folder its client reports, and
//! the download is marked imported, or failed with the files it left.

use std::future::Future;
use std::path::Path;
use std::sync::Arc;

use chrono::{DateTime, Utc};
use rusqlite::params;
use serde_json::json;

use super::approve;
use super::decide::{self, DecisionConfig, DecisionEnv, DecisionOverrides};
use super::events::{ImportIncomplete, MusicImportEvent};
use super::local::TrackImportResult;
use crate::db::Db;
use crate::downloadclients::download::may_delete_imported_folder;
use crate::downloadclients::{Client, DownloadClientItem, DownloadItemStatus};
use crate::downloads::grab::file_flag_names;
use crate::downloads::{StatusMessage, TrackedDownloadState, TrackedDownloadStatus};
use crate::extract::{Extraction, Extractor, Standing, Tracked, Trees};
use crate::mediafiles::local::{ImportMode, ImportResultType};
use crate::music::decision::{history_event, protocol_name};
use crate::music::downloads::tracked::{download_event, history_by_download_id, TrackedAlbumDownload};
use crate::music::downloads::MusicDownloads;
use crate::music::store::{self, Artist};

/// `ValidatePath`.
fn validate_path(t: &mut TrackedAlbumDownload) -> bool {
    let output = t.output_path().to_string();
    if output.is_empty() {
        t.warn("Download doesn't contain intermediate path, Skipping.");
        return false;
    }
    if !crate::downloadclients::remote_path::is_rooted(&output)
        || output.contains('\\') && !output.starts_with('/')
    {
        t.warn(format!(
            "[{output}] is not a valid local path. You may need a Remote Path Mapping."
        ));
        return false;
    }
    true
}

/// `Check`: a finished download whose artist can be told waits for its
/// import.
pub fn check(conn: &rusqlite::Connection, t: &mut TrackedAlbumDownload) -> anyhow::Result<()> {
    if t.item.status != DownloadItemStatus::Completed {
        return Ok(());
    }
    if !matches!(
        t.state,
        TrackedDownloadState::Downloading | TrackedDownloadState::ImportBlocked
    ) {
        return Ok(());
    }
    let history = history_by_download_id(conn, t.download_id())?;
    if history.is_empty() && t.item.category.as_deref().is_none_or(|c| c.trim().is_empty()) {
        t.warn("Download wasn't grabbed by Lidarr and not in a category, Skipping.");
        return Ok(());
    }
    if !validate_path(t) {
        return Ok(());
    }
    let lookup = crate::music::decision::StoreMusicLookup::new(conn);
    let mut artist = crate::music::decision::mapping::get_artist_by_title(&lookup, &t.item.title)?;
    if artist.is_none() {
        if let Some(h) = history.first() {
            artist = store::get_artist(conn, h.artist_id)?;
        }
    }
    if artist.is_none() {
        t.warn("Artist name mismatch, automatic import is not possible. Check the download troubleshooting entry on the wiki for common causes.");
        t.state = TrackedDownloadState::ImportBlocked;
        return Ok(());
    }
    t.state = TrackedDownloadState::ImportPending;
    Ok(())
}

/// `ArtistService.ArtistPathExists`.
fn artist_path_exists(db: &Db, path: &str) -> bool {
    let path = path.to_string();
    db.call_blocking(move |conn| crate::music::manage::artist_path_exists(conn, &path))
        .unwrap_or(false)
}

/// `CheckEmptyResultForIssue`. `loose`: a folder whose archives are extracted
/// into the first, so that only an executable in it is an issue.
fn empty_result_issue(folder: &str, loose: Option<&str>) -> Option<TrackImportResult> {
    let list = |folder: &str| {
        crate::mediafiles::transfer::files_under(Path::new(folder))
            .inspect_err(|e| tracing::error!(error = %e, "Unable to read {folder}"))
            .ok()
    };
    let files = list(folder)?;
    let loose = loose.and_then(list).unwrap_or_default();
    let has = |files: &[std::path::PathBuf], exts: &[&str]| {
        files.iter().any(|f| {
            let ext = f
                .extension()
                .map(|e| format!(".{}", e.to_string_lossy().to_ascii_lowercase()))
                .unwrap_or_default();
            exts.contains(&ext.as_str())
        })
    };
    let executables = &[".exe", ".bat", ".cmd", ".sh"];
    if has(&files, executables) || has(&loose, executables) {
        return Some(TrackImportResult::rejected("Caution: Found executable file"));
    }
    let archives = &[
        ".7z", ".bz2", ".gz", ".r00", ".rar", ".tar.bz2", ".tar.gz", ".tar", ".tb2", ".tbz2", ".tgz", ".zip",
        ".zipx",
    ];
    if has(&files, archives) {
        return Some(TrackImportResult::rejected(
            "Found archive file, might need to be extracted",
        ));
    }
    None
}

/// `ShouldDeleteFolder`: no audio file and no large archive left.
fn should_delete_folder(folder: &str) -> bool {
    if !Path::new(folder).is_dir() {
        return false;
    }
    let files = match crate::mediafiles::transfer::all_files_under(Path::new(folder)) {
        Ok(files) => files,
        Err(e) => {
            tracing::debug!(error = %e, "Unable to determine whether folder {folder} should be removed");
            return false;
        }
    };
    if files.iter().any(|f| decide::is_audio_file(&f.to_string_lossy())) {
        tracing::warn!("Audio file detected in {folder}");
        return false;
    }
    let big_rar = files.iter().any(|f| {
        f.extension().is_some_and(|e| e.eq_ignore_ascii_case("rar"))
            && std::fs::metadata(f).map_or(true, |m| m.len() > 10 * 1024 * 1024)
    });
    if big_rar {
        tracing::warn!("RAR file detected, will require manual cleanup");
        return false;
    }
    true
}

/// The folder of an import that is done, deleted if `ShouldDeleteFolder`
/// says so by now. A failure leaves it there.
pub async fn delete_imported_folder(db: Db, folder: String) {
    let deleted = tokio::task::spawn_blocking(move || {
        if !may_delete_imported_folder(&db, &folder) || !should_delete_folder(&folder) {
            return Ok(());
        }
        tracing::debug!("Deleting folder after importing valid files");
        std::fs::remove_dir_all(&folder)
    })
    .await;
    if let Err(e) = deleted.map_err(std::io::Error::from).and_then(|r| r) {
        tracing::debug!(error = %e, "Unable to delete folder after importing");
    }
}

/// `ProcessPath(path, importMode, artist, downloadClientItem)` for a
/// known artist.
pub fn process_path(
    env: &DecisionEnv,
    path: &str,
    mode: ImportMode,
    artist: &Artist,
    item: Option<&DownloadClientItem>,
) -> (Vec<TrackImportResult>, Vec<MusicImportEvent>) {
    tracing::debug!("Processing path: {path}");
    let overrides = DecisionOverrides {
        artist_id: Some(artist.id),
        ..Default::default()
    };
    let config = DecisionConfig {
        new_download: true,
        ..Default::default()
    };
    if Path::new(path).is_dir() {
        if artist_path_exists(&env.db, path) {
            tracing::warn!("Unable to process folder that is mapped to an existing artist");
            return (
                vec![TrackImportResult::rejected(
                    "Import path is mapped to an artist folder",
                )],
                Vec::new(),
            );
        }
        let folder_info = crate::music::parser::parse_album_title(crate::mediafiles::file_name(path));
        let files = match decide::audio_files(Path::new(path), true) {
            Ok(files) => decide::filter_files(path, files),
            Err(e) => {
                tracing::error!(error = %e, "Import failed, unable to read {path}");
                return (Vec::new(), Vec::new());
            }
        };
        let decisions = decide::import_decisions(env, files, &overrides, item, folder_info.as_ref(), &config);
        let (mut results, mut events) = approve::import(env, decisions, true, item, Some(path), mode);
        let mode = match mode {
            ImportMode::Auto if item.is_none_or(|i| i.can_move_files) => ImportMode::Move,
            ImportMode::Auto => ImportMode::Copy,
            m => m,
        };
        if mode == ImportMode::Move && results.iter().any(|r| r.result() == ImportResultType::Imported) {
            events.push(MusicImportEvent::FolderImported {
                folder: path.to_string(),
            });
        } else if results.is_empty() {
            results.extend(empty_result_issue(path, None));
        }
        return (results, events);
    }
    if Path::new(path).is_file() {
        let name = crate::mediafiles::file_name(path);
        if crate::mediafiles::file_stem(path).starts_with("._") {
            let message = "Invalid music file, filename starts with '._'";
            return (vec![TrackImportResult::rejected(message)], Vec::new());
        }
        if !decide::is_audio_file(name) {
            let message = format!(
                "Invalid audio file, unsupported extension: '.{}'",
                crate::mediafiles::extension(name).trim_start_matches('.')
            );
            return (vec![TrackImportResult::rejected(&message)], Vec::new());
        }
        let decisions =
            decide::import_decisions(env, vec![path.to_string()], &overrides, item, None, &config);
        return approve::import(env, decisions, true, item, None, mode);
    }
    tracing::error!(
        "Import failed, path does not exist or is not accessible by Lidarr: {path}. Ensure the path exists and the user running Lidarr has the correct permissions to access this file/folder"
    );
    (Vec::new(), Vec::new())
}

/// [`process_path`] for a download whose archives were extracted: the
/// extracted files and the loose ones together, as if they had been extracted
/// into it.
fn process_extracted(
    env: &DecisionEnv,
    trees: &Trees,
    artist: &Artist,
    item: &DownloadClientItem,
) -> (Vec<TrackImportResult>, Vec<MusicImportEvent>) {
    tracing::debug!("Processing path: {} and {}", trees.download, trees.extracted);
    if artist_path_exists(&env.db, &trees.download) {
        tracing::warn!("Unable to process folder that is mapped to an existing artist");
        let mapped = TrackImportResult::rejected("Import path is mapped to an artist folder");
        return (vec![mapped], Vec::new());
    }
    let mut files = Vec::new();
    for folder in [&trees.extracted, &trees.download] {
        // The download can be the archive itself.
        if Path::new(folder).is_file() {
            continue;
        }
        match decide::audio_files(Path::new(folder), true) {
            Ok(found) => files.extend(decide::filter_files(folder, found)),
            Err(e) => {
                tracing::error!(error = %e, "Import failed, unable to read {folder}");
                return (Vec::new(), Vec::new());
            }
        }
    }
    let overrides = DecisionOverrides {
        artist_id: Some(artist.id),
        ..Default::default()
    };
    let config = DecisionConfig {
        new_download: true,
        ..Default::default()
    };
    let folder_info = crate::music::parser::parse_album_title(crate::mediafiles::file_name(&trees.extracted));
    let decisions =
        decide::extracted_decisions(env, trees, files, &overrides, item, folder_info.as_ref(), &config);
    let (mut results, events) = approve::import(
        env,
        decisions,
        true,
        Some(item),
        Some(&trees.download),
        ImportMode::Auto,
    );
    if results.is_empty() {
        let loose = Some(trees.download.as_str()).filter(|path| Path::new(path).is_dir());
        results.extend(empty_result_issue(&trees.extracted, loose));
    }
    // The archives are still in the folder, which leaves with the client.
    (results, events)
}

/// The track count the download stands for: the monitored releases of its
/// albums.
fn expected_tracks(db: &Db, album_ids: Vec<i64>) -> i64 {
    db.call_blocking(move |conn| {
        let mut n = 0;
        for id in album_ids {
            n += conn.query_row(
                "SELECT coalesce(sum(coalesce(track_count, 0)), 0) FROM album_releases WHERE album_id = ?1 AND monitored = 1",
                [id],
                |r| r.get::<_, i64>(0),
            )?;
        }
        Ok(n)
    })
    .unwrap_or(0)
}

/// `VerifyImport`: whether the download is imported, its completion
/// recorded when it is.
pub fn verify_import(
    db: &Db,
    t: &mut TrackedAlbumDownload,
    results: &[TrackImportResult],
    now: DateTime<Utc>,
    events: &mut Vec<MusicImportEvent>,
) -> bool {
    let Some(remote) = t.remote.clone() else {
        return false;
    };
    let album_ids = remote.album_ids();
    let imported_tracks: usize = results
        .iter()
        .filter(|r| r.result() == ImportResultType::Imported)
        .filter_map(|r| r.decision.item.as_ref())
        .map(|i| i.tracks().len())
        .sum();
    let all = (!results.is_empty() && results.iter().all(|r| r.result() == ImportResultType::Imported))
        || imported_tracks as i64 >= expected_tracks(db, album_ids.clone()).max(1);
    let all_in_history = || {
        let download_id = t.download_id().to_string();
        let history = db
            .call_blocking(move |conn| history_by_download_id(conn, &download_id))
            .unwrap_or_default();
        if history.is_empty() {
            return false;
        }
        album_ids.iter().all(|album| {
            history.iter().find(|h| h.album_id == *album).is_some_and(|h| {
                h.event_type == history_event::DOWNLOAD_IMPORTED
                    || h.event_type == history_event::TRACK_FILE_IMPORTED
            })
        })
    };
    if all || all_in_history() {
        tracing::debug!("All albums were imported for {}", t.item.title);
        t.state = TrackedDownloadState::Imported;
        record_completed(db, t, now);
        let artist_id = remote.artist.as_ref().map_or(0, |a| a.id);
        events.push(MusicImportEvent::DownloadCompleted {
            artist_id,
            download_id: t.download_id().to_string(),
        });
        return true;
    }
    tracing::debug!(
        "Not all albums have been imported for the release '{}'",
        t.item.title
    );
    false
}

/// The history of `DownloadCompletedEvent`: one row per album, and the
/// download history's.
pub(crate) fn record_completed(db: &Db, t: &TrackedAlbumDownload, now: DateTime<Utc>) {
    let Some(remote) = t.remote.clone() else { return };
    let item = t.item.clone();
    let protocol = t.protocol;
    let client = t.download_client;
    let _ = db.call_blocking(move |conn| {
        let tx = conn.transaction()?;
        let date = crate::time::format_utc_precise(now);
        let quality = remote.parsed.as_ref().map(|p| p.quality.quality).unwrap_or_default();
        let group = remote.parsed.as_ref().and_then(|p| p.release_group.clone());
        for album in remote.albums.iter() {
            let id = crate::store::sequence::next_id(&tx, "history")?;
            tx.execute(
                "INSERT INTO history (id, artist_id, album_id, track_id, source_title, date, quality, data, event_type, download_id)
                 VALUES (?1, ?2, ?3, 0, ?4, ?5, ?6, ?7, ?8, ?9)",
                params![
                    id,
                    album.album.artist_id,
                    album.album.id,
                    item.title,
                    date,
                    approve::quality_json(&quality).to_string(),
                    json!({"releaseGroup": group}).to_string(),
                    history_event::DOWNLOAD_IMPORTED,
                    item.download_id,
                ],
            )?;
        }
        let id = crate::store::sequence::next_id(&tx, "download_history")?;
        tx.execute(
            "INSERT INTO download_history (id, event_type, artist_id, download_id, source_title, date, protocol,
                download_client_id, data)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
            params![
                id,
                download_event::IMPORTED,
                remote.artist.as_ref().map_or(0, |a| a.id),
                item.download_id,
                item.title,
                date,
                protocol_name(protocol),
                client,
                json!({"downloadClient": item.client.kind.display_name(), "downloadClientName": item.client.name}).to_string(),
            ],
        )?;
        tx.commit()?;
        Ok(())
    });
}

/// The history of `AlbumImportIncompleteEvent`.
fn record_incomplete(db: &Db, t: &TrackedAlbumDownload, now: DateTime<Utc>) {
    let Some(remote) = t.remote.clone() else { return };
    let item = t.item.clone();
    let messages = status_messages_json(&t.status_messages);
    let (protocol, client) = (t.protocol, t.download_client);
    let _ = db.call_blocking(move |conn| {
        let tx = conn.transaction()?;
        let date = crate::time::format_utc_precise(now);
        let quality = remote.parsed.as_ref().map(|p| p.quality.quality).unwrap_or_default();
        let group = remote.parsed.as_ref().and_then(|p| p.release_group.clone());
        for album in remote.albums.iter() {
            let id = crate::store::sequence::next_id(&tx, "history")?;
            tx.execute(
                "INSERT INTO history (id, artist_id, album_id, track_id, source_title, date, quality, data, event_type, download_id)
                 VALUES (?1, ?2, ?3, 0, ?4, ?5, ?6, ?7, ?8, ?9)",
                params![
                    id,
                    album.album.artist_id,
                    album.album.id,
                    item.title,
                    date,
                    approve::quality_json(&quality).to_string(),
                    json!({
                        "statusMessages": messages,
                        "releaseGroup": group,
                        "indexerFlags": file_flag_names(remote.release.indexer_flags),
                    })
                    .to_string(),
                    history_event::ALBUM_IMPORT_INCOMPLETE,
                    item.download_id,
                ],
            )?;
        }
        let id = crate::store::sequence::next_id(&tx, "download_history")?;
        tx.execute(
            "INSERT INTO download_history (id, event_type, artist_id, download_id, source_title, date, protocol,
                download_client_id, data)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
            params![
                id,
                download_event::IMPORT_INCOMPLETE,
                remote.artist.as_ref().map_or(0, |a| a.id),
                item.download_id,
                item.output_path.clone().unwrap_or_default(),
                date,
                protocol_name(protocol),
                client,
                json!({
                    "downloadClient": item.client.kind.display_name(),
                    "downloadClientName": item.client.name,
                    "statusMessages": messages,
                })
                .to_string(),
            ],
        )?;
        tx.commit()?;
        Ok(())
    });
}

/// `StatusMessages.ToJson()`: indented, as the original stores it.
pub fn status_messages_json(messages: &[StatusMessage]) -> String {
    // `title` before `messages`, as the class declares them.
    let items: Vec<String> = messages
        .iter()
        .map(|m| {
            let list = if m.messages.is_empty() {
                "[]".to_string()
            } else {
                let lines: Vec<String> = m
                    .messages
                    .iter()
                    .map(|x| format!("      {}", serde_json::Value::String(x.clone())))
                    .collect();
                format!("[\n{}\n    ]", lines.join(",\n"))
            };
            format!(
                "  {{\n    \"title\": {},\n    \"messages\": {list}\n  }}",
                serde_json::Value::String(m.title.clone())
            )
        })
        .collect();
    if items.is_empty() {
        return "[]".into();
    }
    format!("[\n{}\n]", items.join(",\n"))
}

/// The application, to the extractor.
pub(super) const APP: &str = "lidarr";

/// Where the archives of a download are, their extraction started if it was
/// not.
fn extraction(extractor: &Arc<Extractor>, t: &TrackedAlbumDownload, now: DateTime<Utc>) -> Extraction {
    match t.output_path() {
        "" => Extraction::Nothing,
        path => extractor.check(APP, t.download_id(), Path::new(path), now),
    }
}

/// Whether the import of a download failed because it is a lone archive: the
/// original records that, and does not try again.
fn failed_as_archive(t: &TrackedAlbumDownload) -> bool {
    t.state == TrackedDownloadState::ImportFailed
        && t.status_messages
            .iter()
            .flat_map(|m| &m.messages)
            .any(|m| m.starts_with("Invalid audio file, unsupported extension"))
}

/// [`import`], once the archives of the download are extracted. Not in the
/// original: until then the download waits, and the queue says why.
fn import_extracted(
    extractor: &Arc<Extractor>,
    env: &DecisionEnv,
    t: &mut TrackedAlbumDownload,
) -> Vec<MusicImportEvent> {
    let told = extraction(extractor, t, env.now);
    if told == Extraction::Nothing {
        // One that failed before stays so.
        return match t.state {
            TrackedDownloadState::ImportPending => import(env, t, None),
            _ => Vec::new(),
        };
    }
    t.state = TrackedDownloadState::ImportPending;
    match told {
        Extraction::Nothing => Vec::new(),
        Extraction::Working(what) => {
            t.warn(what);
            t.status = TrackedDownloadStatus::Ok;
            Vec::new()
        }
        Extraction::NoRoom(why) => {
            t.warn(why);
            Vec::new()
        }
        Extraction::Done(trees) => {
            t.status = TrackedDownloadStatus::Ok;
            t.status_messages.clear();
            import(env, t, Some(&trees))
        }
        // What is not in the archives is imported all the same.
        Extraction::Failed(why) => {
            let events = import(env, t, None);
            if t.state != TrackedDownloadState::Imported {
                let others = std::mem::take(&mut t.status_messages);
                t.warn(why);
                t.status_messages.extend(others);
            }
            events
        }
    }
}

/// The extracted files no longer needed deleted. Reads the disk.
fn tidy_extracted(extractor: &Extractor, tracked: &[TrackedAlbumDownload]) {
    let of: Vec<Tracked> = tracked
        .iter()
        .map(|t| Tracked {
            id: t.download_id().to_string(),
            path: Some(t.output_path().to_string()).filter(|p| !p.is_empty()),
            standing: match t.state {
                TrackedDownloadState::Imported => Standing::Imported {
                    may_delete: t.item.can_move_files,
                },
                TrackedDownloadState::Failed | TrackedDownloadState::Ignored => Standing::Dropped,
                _ => Standing::Open,
            },
        })
        .collect();
    extractor.tidy(APP, &of, |_, folder| should_delete_folder(folder));
}

/// `Import(trackedDownload)`. `trees`: with its extracted files.
pub fn import(
    env: &DecisionEnv,
    t: &mut TrackedAlbumDownload,
    trees: Option<&Trees>,
) -> Vec<MusicImportEvent> {
    let mut events = Vec::new();
    if !validate_path(t) {
        return events;
    }
    let Some(remote) = t.remote.clone() else {
        t.warn("Unable to parse download, automatic import is not possible.");
        t.state = TrackedDownloadState::ImportBlocked;
        return events;
    };
    let Some(artist) = remote.artist.clone() else {
        t.warn("Unable to parse download, automatic import is not possible.");
        t.state = TrackedDownloadState::ImportBlocked;
        return events;
    };
    t.state = TrackedDownloadState::Importing;
    let output = t.output_path().to_string();
    let (results, ev) = match trees {
        Some(trees) => process_extracted(env, trees, &artist, t.import_item()),
        None => process_path(env, &output, ImportMode::Auto, &artist, Some(t.import_item())),
    };
    events.extend(ev);
    // The original takes one track of the album for the whole of it, and the
    // client then deletes the rest: not with files that only the archives have.
    let left = trees.is_some() && results.iter().any(|r| r.result() != ImportResultType::Imported);
    if !left && verify_import(&env.db, t, &results, env.now, &mut events) {
        return events;
    }
    t.state = TrackedDownloadState::ImportPending;
    if results.is_empty() {
        t.warn(format!("No files found are eligible for import in {output}"));
        return events;
    }
    if results.len() == 1
        && results[0].result() == ImportResultType::Rejected
        && results[0].decision.item.is_none()
    {
        t.status = TrackedDownloadStatus::Warning;
        t.status_messages = vec![StatusMessage {
            title: results[0].errors.first().cloned().unwrap_or_default(),
            messages: Vec::new(),
        }];
        return events;
    }
    let mut messages = vec![StatusMessage {
        title: "One or more tracks expected in this release were not imported or missing from the release"
            .into(),
        messages: Vec::new(),
    }];
    if results.iter().any(|r| r.result() != ImportResultType::Imported) {
        let mut not_imported: Vec<&TrackImportResult> = results
            .iter()
            .filter(|r| r.result() != ImportResultType::Imported && r.decision.item.is_some())
            .collect();
        not_imported.sort_by(|a, b| {
            let pa = a.decision.item.as_ref().map(|i| i.path()).unwrap_or("");
            let pb = b.decision.item.as_ref().map(|i| i.path()).unwrap_or("");
            crate::collation::compare(pa, pb)
        });
        for r in not_imported {
            let path = r.decision.item.as_ref().map(|i| i.path()).unwrap_or("");
            messages.push(StatusMessage {
                title: crate::mediafiles::file_name(path).to_string(),
                messages: r.errors.clone(),
            });
        }
        t.state = TrackedDownloadState::ImportFailed;
        t.status = TrackedDownloadStatus::Warning;
        t.status_messages = messages;
        record_incomplete(&env.db, t, env.now);
        events.push(MusicImportEvent::AlbumImportIncomplete(Box::new(
            ImportIncomplete {
                artist_id: artist.id,
                album_ids: remote.album_ids(),
                item: t.item.clone(),
                status_messages: t.status_messages.clone(),
                release_title: remote.release.title.clone(),
                quality: remote.quality(),
                release_group: remote.parsed.as_ref().and_then(|p| p.release_group.clone()),
                indexer: t.indexer.clone(),
            },
        )));
        return events;
    }
    t.status = TrackedDownloadStatus::Warning;
    t.status_messages = messages;
    t.state = TrackedDownloadState::ImportBlocked;
    events
}

/// `DownloadEventHub`: an imported download marked as such in its client,
/// and removed from it when the client is set to remove them.
async fn download_completed(
    downloads: &MusicDownloads,
    t: &mut TrackedAlbumDownload,
    now: DateTime<Utc>,
    remove: bool,
) {
    let Ok(Some(definition)) = downloads.clients().available(t.download_client).await else {
        return;
    };
    let Ok(context) = downloads.clients().context(now).await else {
        return;
    };
    let client = Client::new(&definition, &context);
    if !remove {
        tracing::debug!(
            "[{}] Marking download as imported from {}",
            t.item.title,
            t.item.client.name
        );
        if let Err(e) = client.mark_imported(&t.item).await {
            tracing::debug!(error = %e.exception(), "couldn't mark the item as imported");
        }
    }
    if t.item.removed || !t.item.can_be_removed || t.item.status == DownloadItemStatus::Downloading {
        return;
    }
    if !definition.remove_completed_downloads {
        return;
    }
    tracing::debug!(
        "[{}] Removing download from {} history",
        t.item.title,
        t.item.client.name
    );
    match client.remove(&t.item, true).await {
        Ok(()) => t.item.removed = true,
        Err(e) => {
            tracing::error!(error = %e.exception(), "Couldn't remove item {} from client {}", t.item.title, t.item.client.name)
        }
    }
}

/// `DownloadCompletedEvent` as `DownloadEventHub` handles it, for a download
/// whose notifications are out: the client told, the item removed when its
/// client is set to. A script may have held them for minutes: the item is
/// the one a refresh read last.
pub async fn complete(downloads: &MusicDownloads, t: TrackedAlbumDownload, now: DateTime<Utc>) {
    let state = t.state;
    let mut t = downloads.tracked(t.download_id()).unwrap_or(t);
    t.state = state;
    download_completed(downloads, &mut t, now, false).await;
    downloads.update_tracked(t);
}

/// `DownloadProcessingService.Execute(ProcessMonitoredDownloadsCommand)`:
/// the pending imports, then the imported downloads the clients may drop.
/// `emit` hands a download's events to the notifications and the relays,
/// before that download leaves its client.
pub async fn process_monitored_downloads<F: Future<Output = ()>>(
    downloads: &Arc<MusicDownloads>,
    env: DecisionEnv,
    emit: impl Fn(Vec<MusicImportEvent>) -> F,
) -> anyhow::Result<()> {
    let now = env.now;
    let enabled = env.config.enable_completed_download_handling;
    let mut tracked: Vec<TrackedAlbumDownload> = downloads
        .tracked_downloads()
        .into_iter()
        .filter(|t| t.is_trackable)
        .collect();
    tracked.sort_by_key(|t| t.order);
    for t in tracked {
        // As it is by now: the scripts of the ones before may have taken
        // minutes.
        let Some(t) = downloads.tracked(t.download_id()) else {
            continue;
        };
        let extractor = downloads.extractor().cloned();
        let again = extractor.is_some() && failed_as_archive(&t);
        if !(enabled && (t.state == TrackedDownloadState::ImportPending || again)) {
            // Left to the user, who finds its archives extracted.
            if let (true, TrackedDownloadState::ImportBlocked | TrackedDownloadState::ImportFailed, Some(x)) =
                (enabled, t.state, extractor)
            {
                let _ = tokio::task::spawn_blocking(move || extraction(&x, &t, now)).await;
            }
            continue;
        }
        let env2 = env.clone();
        let title = t.item.title.clone();
        let done = tokio::task::spawn_blocking(move || {
            let mut t = t;
            let ev = match extractor {
                Some(x) => import_extracted(&x, &env2, &mut t),
                None => import(&env2, &mut t, None),
            };
            (t, ev)
        })
        .await;
        let (t, ev) = match done {
            Ok(d) => d,
            Err(e) => {
                tracing::error!(error = %e, "Couldn't import the download '{title}'");
                continue;
            }
        };
        let completed = ev
            .iter()
            .any(|e| matches!(e, MusicImportEvent::DownloadCompleted { .. }));
        downloads.update_tracked(t.clone());
        downloads.rebuild_queue_now(now);
        if let Err(e) = crate::panics::catch(emit(ev)).await {
            tracing::error!(error = %e, "Couldn't notify of the import of '{}'", t.item.title);
        }
        if completed {
            complete(downloads, t, now).await;
        }
    }
    for mut t in downloads.tracked_downloads() {
        if !t.item.removed && t.item.can_be_removed && t.state == TrackedDownloadState::Imported {
            download_completed(downloads, &mut t, now, true).await;
            downloads.update_tracked(t);
        }
    }
    if let Some(x) = downloads.extractor().cloned() {
        let tracked = downloads.tracked_downloads();
        if let Err(e) = tokio::task::spawn_blocking(move || tidy_extracted(&x, &tracked)).await {
            tracing::error!(error = %e, "Couldn't delete the extracted files no longer needed");
        }
    }
    downloads.rebuild_queue_now(now);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_what_the_original_calls_executable_is_an_issue() {
        let dir = std::env::temp_dir().join(format!("unarr-music-issue-{}", std::process::id()));
        let issue = |file: &str| {
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(dir.join(file), b"x").unwrap();
            empty_result_issue(&dir.to_string_lossy(), None).map(|r| r.errors[0].clone())
        };
        assert_eq!(issue("x.SH").as_deref(), Some("Caution: Found executable file"));
        assert_eq!(issue("x.ps1"), None);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
