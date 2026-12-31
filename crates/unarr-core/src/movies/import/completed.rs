//! `CompletedDownloadService.Import` and `VerifyImport`, with
//! `DownloadProcessingService`: a download the refresh left `ImportPending`
//! is imported from the path its client reports, marked imported and, when
//! the client's settings say so, removed from the client.

use std::future::Future;
use std::path::Path;
use std::sync::Arc;

use chrono::{DateTime, Utc};

use super::aggregate;
use super::decide::MovieEnvironment;
use super::downloaded;
use super::events::{
    self, MovieDownloadCompleted, MovieEvents, MovieImportEvent, MovieManualInteractionRequired,
};
use super::local::{MovieImportResult, MovieRejectionReason};
use crate::db::Db;
use crate::downloadclients::{Client, DownloadItemStatus};
use crate::downloads::{StatusMessage, TrackedDownloadState, TrackedDownloadStatus};
use crate::extract::{Extraction, Extractor, Standing, Tracked, Trees};
use crate::indexers::settings::NewznabSettings;
use crate::mediafiles::file_name;
use crate::mediafiles::local::{ImportMode, ImportResultType};
use crate::model::ProviderKind;
use crate::movies::downloads::{failed, MovieDownloads, TrackedMovieDownload};
use crate::movies::model::{Movie, MovieHistoryEntry, MovieHistoryEvent};
use crate::movies::store;

/// `FailDownloads` values of an indexer's settings.
const FAIL_EXECUTABLES: i64 = 0;
const FAIL_POTENTIALLY_DANGEROUS: i64 = 1;

/// `Warn(params TrackedDownloadStatusMessage[])`.
fn warn_messages(t: &mut TrackedMovieDownload, messages: Vec<StatusMessage>) {
    t.status = TrackedDownloadStatus::Warning;
    t.status_messages = messages;
}

/// `ValidatePath`.
fn validate_path(t: &mut TrackedMovieDownload) -> bool {
    let output = t
        .import_item
        .as_ref()
        .and_then(|i| i.output_path.clone())
        .unwrap_or_default();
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

/// The grabs of a download.
pub(super) fn grabbed_history(db: &Db, download_id: &str) -> Vec<MovieHistoryEntry> {
    let download_id = download_id.to_string();
    db.call_blocking(move |conn| {
        Ok(store::history_by_download_id(conn, &download_id)?
            .into_iter()
            .filter(|h| h.event_type == MovieHistoryEvent::Grabbed)
            .collect::<Vec<_>>())
    })
    .unwrap_or_default()
}

/// `SetStateToImportBlocked`: blocked, and whoever listens told once.
fn set_import_blocked(db: &Db, t: &mut TrackedMovieDownload, events: &mut MovieEvents) {
    t.state = TrackedDownloadState::ImportBlocked;
    if t.has_notified_manual_interaction_required {
        return;
    }
    t.has_notified_manual_interaction_required = true;
    let grabbed = grabbed_history(db, t.download_id());
    let release = (!grabbed.is_empty()).then(|| aggregate::grabbed_release(&grabbed));
    events.push(MovieImportEvent::ManualInteractionRequired(Box::new(
        MovieManualInteractionRequired {
            tracked: t.clone(),
            release,
        },
    )));
}

/// `RejectedImportService.Process`: a single rejected result becomes the
/// download's warning, or its failure when the indexer says a dangerous or
/// executable file fails the download.
fn process_rejected(db: &Db, t: &mut TrackedMovieDownload, result: &MovieImportResult) -> bool {
    let Some(release) = t.remote.as_ref().map(|r| &r.release) else {
        return false;
    };
    if result.result() != ImportResultType::Rejected {
        return false;
    }
    // `RemoteMovie.Release == null`: the original knows a release only for
    // a download its history has. One put in the client by hand is blocked
    // like any other, and Manual Interaction Required sent.
    let download_id = t.download_id().to_string();
    let known =
        db.call_blocking(move |conn| Ok(!store::history_by_download_id(conn, &download_id)?.is_empty()));
    if matches!(known, Ok(false)) {
        return false;
    }
    let indexer_id = release.indexer_id;
    let settings = db
        .call_blocking(move |conn| {
            crate::store::providers::get_provider(conn, ProviderKind::Indexer, indexer_id)
        })
        .ok()
        .flatten()
        .map(|p| NewznabSettings::from_value(&p.settings));
    let reason = result.decision.rejections.first().map(|r| r.reason);
    let title = t.item.title.clone();
    let warning = vec![StatusMessage {
        title: title.clone(),
        messages: result.errors.clone(),
    }];
    let Some(settings) = settings else {
        warn_messages(t, warning);
        return true;
    };
    match reason {
        Some(MovieRejectionReason::DangerousFile)
            if settings.fail_downloads.contains(&FAIL_POTENTIALLY_DANGEROUS) =>
        {
            tracing::trace!("Download '{title}' contains potentially dangerous file, marking as failed");
            t.fail();
        }
        Some(MovieRejectionReason::ExecutableFile) if settings.fail_downloads.contains(&FAIL_EXECUTABLES) => {
            tracing::trace!("Download '{title}' contains executable file, marking as failed");
            t.fail();
        }
        _ => warn_messages(t, warning),
    }
    true
}

/// `VerifyImport`: the download is done when a file of it was imported
/// now, or when the history says its movie was imported from it before.
pub fn verify_import(
    db: &Db,
    t: &mut TrackedMovieDownload,
    results: &[MovieImportResult],
    now: DateTime<Utc>,
    events: &mut MovieEvents,
) -> bool {
    let Some(movie_id) = t.remote.as_ref().and_then(|r| r.movie.as_ref()).map(|m| m.id) else {
        return false;
    };
    let complete = |t: &mut TrackedMovieDownload, events: &mut MovieEvents| {
        t.state = TrackedDownloadState::Imported;
        let grabbed = grabbed_history(db, t.download_id());
        let ev = MovieDownloadCompleted {
            tracked: t.clone(),
            movie_id,
            release: (!grabbed.is_empty()).then(|| aggregate::grabbed_release(&grabbed)),
        };
        let ev2 = ev.clone();
        if let Err(e) = db.call_blocking(move |conn| events::record_download_completed(conn, &ev2, now)) {
            tracing::error!(error = %e, "failed to record the completed download");
        }
        events.push(MovieImportEvent::DownloadCompleted(Box::new(ev)));
    };
    let at_least_one = results.iter().any(|r| {
        r.result() == ImportResultType::Imported
            && r.decision.local_movie.as_ref().is_some_and(|l| l.movie.is_some())
    });
    if at_least_one {
        tracing::debug!("All movies were imported for {}", t.item.title);
        complete(t, events);
        return true;
    }
    // `TrackedDownloadAlreadyImported.IsImported`: the newest history row
    // of the download's movie is an import.
    let download_id = t.download_id().to_string();
    let mut history = db
        .call_blocking(move |conn| store::history_by_download_id(conn, &download_id))
        .unwrap_or_default();
    history.sort_by(|a, b| b.date.cmp(&a.date).then(b.id.cmp(&a.id)));
    let imported_in_history = history
        .iter()
        .find(|h| h.movie_id == movie_id)
        .is_some_and(|h| h.event_type == MovieHistoryEvent::DownloadFolderImported);
    if imported_in_history {
        tracing::debug!(
            "No Movies were just imported, but all movies were previously imported, possible issue with download history."
        );
        complete(t, events);
        return true;
    }
    tracing::debug!("Not all movies have been imported for {}", t.item.title);
    false
}

/// The movie as the database has it now. A tracked download keeps the
/// movie it was matched to and, once past downloading, is handed back
/// unchanged at every refresh: by the time it is imported another download
/// of the same movie may have put a file in, and the copy still says the
/// movie has none, which skips the upgrade and already-imported rules and
/// lets a worse file replace a better one, left on disk without a row.
/// The original reads its copy the same way; this is a deliberate
/// departure, visible only in that race.
pub fn current_movie(db: &Db, tracked: Movie) -> Movie {
    let id = tracked.id;
    match db.call_blocking(move |conn| store::get_movie(conn, id)) {
        Ok(Some(movie)) => movie,
        Ok(None) => tracked,
        Err(e) => {
            tracing::warn!(error = %format!("{e:#}"), "could not read the movie again before importing");
            tracked
        }
    }
}

/// The application, to the extractor.
pub(super) const APP: &str = "radarr";

fn output_path(t: &TrackedMovieDownload) -> Option<&str> {
    let item = t.import_item.as_ref().unwrap_or(&t.item);
    item.output_path.as_deref().filter(|p| !p.is_empty())
}

/// Where the archives of a download are, their extraction started if it was
/// not.
fn extraction(extractor: &Arc<Extractor>, t: &TrackedMovieDownload, now: DateTime<Utc>) -> Extraction {
    output_path(t).map_or(Extraction::Nothing, |path| {
        extractor.check(APP, t.download_id(), Path::new(path), now)
    })
}

/// [`import`], once the archives of the download are extracted. Not in the
/// original: until then the download waits, and the queue says why.
fn import_extracted(
    extractor: &Arc<Extractor>,
    db: &Db,
    env: &MovieEnvironment,
    t: &mut TrackedMovieDownload,
    now: DateTime<Utc>,
) -> MovieEvents {
    let message = |t: &TrackedMovieDownload, what: String| StatusMessage {
        title: t.item.title.clone(),
        messages: vec![what],
    };
    match extraction(extractor, t, now) {
        Extraction::Nothing => import(db, env, t, None, now),
        Extraction::Working(what) => {
            t.status = TrackedDownloadStatus::Ok;
            t.status_messages = vec![message(t, what)];
            MovieEvents::default()
        }
        Extraction::NoRoom(why) => {
            t.warn(why);
            MovieEvents::default()
        }
        Extraction::Done(trees) => {
            t.status = TrackedDownloadStatus::Ok;
            t.status_messages.clear();
            import(db, env, t, Some(&trees), now)
        }
        // What is not in the archives is imported all the same.
        Extraction::Failed(why) => {
            let events = import(db, env, t, None, now);
            if matches!(
                t.state,
                TrackedDownloadState::ImportPending | TrackedDownloadState::ImportBlocked
            ) {
                let mut messages = std::mem::take(&mut t.status_messages);
                messages.insert(0, message(t, why));
                warn_messages(t, messages);
            }
            events
        }
    }
}

/// The extracted files no longer needed deleted. Reads the disk.
fn tidy_extracted(extractor: &Extractor, tracked: &[TrackedMovieDownload]) {
    let of: Vec<Tracked> = tracked
        .iter()
        .map(|t| Tracked {
            id: t.download_id().to_string(),
            path: output_path(t).map(String::from),
            standing: match t.state {
                TrackedDownloadState::Imported => Standing::Imported {
                    may_delete: t.item.can_move_files,
                },
                TrackedDownloadState::Failed | TrackedDownloadState::Ignored => Standing::Dropped,
                _ => Standing::Open,
            },
        })
        .collect();
    extractor.tidy(APP, &of, |id, folder| {
        tracked
            .iter()
            .find(|t| t.download_id() == id)
            .and_then(|t| t.remote.as_ref()?.movie.as_ref())
            .is_some_and(|movie| downloaded::should_delete_folder(folder, movie))
    });
}

/// `Import(trackedDownload)`. `trees`: with its extracted files. File work:
/// call it off the async runtime.
pub fn import(
    db: &Db,
    env: &MovieEnvironment,
    t: &mut TrackedMovieDownload,
    trees: Option<&Trees>,
    now: DateTime<Utc>,
) -> MovieEvents {
    let mut events = MovieEvents::default();
    if t.import_item.is_none() {
        t.import_item = Some(t.item.clone());
    }
    if !validate_path(t) {
        return events;
    }
    let Some(movie) = t.remote.as_ref().and_then(|r| r.movie.as_deref().cloned()) else {
        t.warn("Unable to parse download, automatic import is not possible.");
        set_import_blocked(db, t, &mut events);
        return events;
    };
    let movie = current_movie(db, movie);
    t.state = TrackedDownloadState::Importing;
    let import_item = t.import_item.clone().expect("set above");
    let output_path = import_item.output_path.clone().unwrap_or_default();
    // The flags of the release the download is tracked with, as the
    // decision maker reads them from the tracked download.
    let tracked_flags = t.remote.as_ref().map(|r| r.release.indexer_flags);
    let item = Some(&import_item);
    let imported = match trees {
        Some(trees) => downloaded::process_extracted(db, env, trees, &movie, item, tracked_flags, now),
        None => downloaded::process_path(
            db,
            env,
            &output_path,
            ImportMode::Auto,
            Some(&movie),
            item,
            tracked_flags,
            now,
        ),
    };
    events.extend(imported.events);
    let results = imported.results;
    if verify_import(db, t, &results, now, &mut events) {
        return events;
    }
    t.state = TrackedDownloadState::ImportPending;
    if results.is_empty() {
        t.warn(format!("No files found are eligible for import in {output_path}"));
        return events;
    }
    if results.len() == 1 && process_rejected(db, t, &results[0]) {
        return events;
    }
    let mut messages = vec![StatusMessage {
        title: "One or more movies expected in this release were not imported or missing".into(),
        messages: Vec::new(),
    }];
    let mut not_imported: Vec<&MovieImportResult> = results
        .iter()
        .filter(|r| r.result() != ImportResultType::Imported && r.decision.local_movie.is_some())
        .collect();
    not_imported.sort_by(|a, b| {
        let pa = &a.decision.local_movie.as_ref().unwrap().path;
        let pb = &b.decision.local_movie.as_ref().unwrap().path;
        pa.cmp(pb)
    });
    for r in not_imported {
        let path = &r.decision.local_movie.as_ref().unwrap().path;
        messages.push(StatusMessage {
            title: file_name(path).to_string(),
            messages: r.errors.clone(),
        });
    }
    warn_messages(t, messages);
    set_import_blocked(db, t, &mut events);
    events
}

/// `DownloadEventHub.Handle(DownloadCompletedEvent)`: the client told the
/// item was imported, and the item removed when its client is set to.
async fn download_completed(downloads: &MovieDownloads, t: &mut TrackedMovieDownload, now: DateTime<Utc>) {
    let Ok(Some(definition)) = downloads.clients().available(t.download_client).await else {
        return;
    };
    let Ok(context) = downloads.clients().context(now).await else {
        return;
    };
    let client = Client::new(&definition, &context);
    tracing::debug!(
        "[{}] Marking download as imported from {}",
        t.item.title,
        t.item.client.name
    );
    if let Err(e) = client.mark_imported(&t.item).await {
        tracing::debug!(error = %e.exception(), exception_type = e.exception_type(), "couldn't mark the item as imported");
    }
    if t.item.removed || !t.item.can_be_removed || t.item.status == DownloadItemStatus::Downloading {
        return;
    }
    if !definition.remove_completed_downloads {
        return;
    }
    remove_from_client(&client, t).await;
}

/// `DownloadEventHub.Handle(DownloadCanBeRemovedEvent)`.
async fn download_can_be_removed(
    downloads: &MovieDownloads,
    t: &mut TrackedMovieDownload,
    now: DateTime<Utc>,
) {
    if t.item.removed || !t.item.can_be_removed {
        return;
    }
    let Ok(Some(definition)) = downloads.clients().available(t.download_client).await else {
        return;
    };
    if !definition.remove_completed_downloads {
        return;
    }
    let Ok(context) = downloads.clients().context(now).await else {
        return;
    };
    let client = Client::new(&definition, &context);
    remove_from_client(&client, t).await;
}

async fn remove_from_client(client: &Client<'_>, t: &mut TrackedMovieDownload) {
    tracing::debug!(
        "[{}] Removing download from {} history",
        t.item.title,
        t.item.client.name
    );
    match client.remove(&t.item, true).await {
        Ok(()) => t.item.removed = true,
        Err(e) => {
            tracing::error!(error = %e.exception(), exception_type = e.exception_type(), "Couldn't remove item {} from client {}", t.item.title, t.item.client.name)
        }
    }
}

/// `DownloadCompletedEvent` as `DownloadEventHub` handles it, for a download
/// whose notifications are out: the client told, the item removed when its
/// client is set to. A script may have held them for minutes: the item is
/// the one a refresh read last.
pub async fn complete(downloads: &MovieDownloads, t: TrackedMovieDownload, now: DateTime<Utc>) {
    let state = t.state;
    let mut t = downloads.tracked(t.download_id()).unwrap_or(t);
    t.state = state;
    download_completed(downloads, &mut t, now).await;
    downloads.update_tracked(t);
}

/// `DownloadProcessingService.Execute(ProcessMonitoredDownloadsCommand)`:
/// the pending imports, those that failed then and there, then the imported
/// downloads the clients may drop. The other failed ones are dealt with as
/// the refresh finds them. `emit` hands a download's events to the
/// notifications and the relays, before that download leaves its client.
pub async fn process_monitored_downloads<F: Future<Output = ()>>(
    downloads: &Arc<MovieDownloads>,
    now: DateTime<Utc>,
    emit: impl Fn(Vec<MovieImportEvent>) -> F,
) -> anyhow::Result<()> {
    let db = downloads.db().clone();
    let env = db.call(move |conn| MovieEnvironment::load(conn, now)).await?;
    let enabled = env.config.enable_completed_download_handling;
    let mut tracked: Vec<TrackedMovieDownload> = downloads
        .tracked_downloads()
        .into_iter()
        .filter(|t| t.is_trackable)
        .collect();
    tracked.sort_by(|a, b| a.item.download_id.cmp(&b.item.download_id));
    for t in tracked {
        // As it is by now: the scripts of the ones before may have taken
        // minutes.
        let Some(t) = downloads.tracked(t.download_id()) else {
            continue;
        };
        let extractor = downloads.extractor().cloned();
        // Left to the user, who finds its archives extracted.
        if let (true, TrackedDownloadState::ImportBlocked, Some(x)) = (enabled, t.state, &extractor) {
            let x = x.clone();
            let _ = tokio::task::spawn_blocking(move || extraction(&x, &t, now)).await;
            continue;
        }
        if !(enabled && t.state == TrackedDownloadState::ImportPending) {
            continue;
        }
        let (db2, env2) = (db.clone(), env.clone());
        let title = t.item.title.clone();
        let imported = tokio::task::spawn_blocking(move || {
            let mut t = t;
            let ev = match extractor {
                Some(x) => import_extracted(&x, &db2, &env2, &mut t, now),
                None => import(&db2, &env2, &mut t, None, now),
            };
            (t, ev)
        })
        .await;
        // An import that panics costs this download, which stays as it
        // was and is tried again at the next run; the ones after it are
        // still looked at, at every run.
        let (mut t, ev) = match imported {
            Ok(imported) => imported,
            Err(e) => {
                tracing::error!(error = %e, "Couldn't import the download '{title}'");
                continue;
            }
        };
        let completed =
            ev.0.iter()
                .any(|e| matches!(e, MovieImportEvent::DownloadCompleted(_)));
        downloads.update_tracked(t.clone());
        downloads.rebuild_queue_now(now);
        if let Err(e) = crate::panics::catch(emit(ev.0)).await {
            tracing::error!(error = %e, "Couldn't notify of the import of '{}'", t.item.title);
        }
        if completed {
            complete(downloads, t, now).await;
        } else if t.state == TrackedDownloadState::FailedPending {
            if let Err(e) = failed::process_failed(downloads, &mut t, now).await {
                tracing::debug!(error = %e, "Failed to process download: {}", t.item.title);
            }
            downloads.update_tracked(t);
        }
    }
    // `RemoveCompletedDownloads`: imported downloads are no longer
    // trackable, so they are processed after the trackable ones.
    for mut t in downloads.tracked_downloads() {
        if !t.item.removed && t.item.can_be_removed && t.state == TrackedDownloadState::Imported {
            download_can_be_removed(downloads, &mut t, now).await;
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
    use serde_json::json;

    use super::*;
    use crate::downloadclients::{
        ClientKind, DownloadClientDefinition, DownloadClientItem, DownloadClientService, RADARR,
    };
    use crate::indexers::rss::ReleaseInfo;
    use crate::model::QualityModel;
    use crate::model::{Protocol, Provider, ProviderKind};
    use crate::movies::decision::{testing, RemoteMovie};
    use crate::Personality;

    const TITLE: &str = "The.Movie.2018.1080p.WEB-DL-GRP";

    /// A finished download whose folder holds one executable, from an
    /// indexer with this *Fail Downloads*: as the import leaves it, then as
    /// the processing does, with how many releases are blocklisted.
    fn processed(test: &str, fail_downloads: &[i64]) -> (TrackedMovieDownload, TrackedMovieDownload, usize) {
        let root = std::env::temp_dir().join(format!("unarr-fail-movie-{}-{test}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let folder = root.join(TITLE);
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join("setup.exe"), b"x").unwrap();
        let now = Utc::now();
        let db = Db::open_in_memory_for(Personality::Radarr).unwrap();
        let movie = testing::movie(1, "The Movie", 2018);
        let movie2 = movie.clone();
        let indexer = Provider {
            kind: ProviderKind::Indexer,
            id: 3,
            name: "Indexer".into(),
            implementation: "Torznab".into(),
            config_contract: "TorznabSettings".into(),
            settings: json!({ "failDownloads": fail_downloads }),
            tags: Vec::new(),
            attributes: json!({}),
        };
        let env = db
            .call_blocking(move |conn| {
                crate::store::providers::insert_provider(conn, &indexer)?;
                store::insert_metadata(conn, &movie2.metadata)?;
                store::insert_movie(conn, &movie2)?;
                store::insert_history(
                    conn,
                    &MovieHistoryEntry {
                        id: 1,
                        movie_id: 1,
                        source_title: Some(TITLE.into()),
                        date: now,
                        event_type: MovieHistoryEvent::Grabbed,
                        quality: QualityModel::default(),
                        languages: vec![1],
                        data: json!({"indexer": "Indexer", "protocol": "2"}),
                        download_id: Some("ID".into()),
                    },
                )?;
                MovieEnvironment::load(conn, now)
            })
            .unwrap();
        let client = DownloadClientDefinition::from_provider(
            RADARR,
            &Provider {
                kind: ProviderKind::DownloadClient,
                id: 1,
                name: "Client".into(),
                implementation: ClientKind::QBittorrent.implementation().into(),
                config_contract: String::new(),
                settings: json!({}),
                tags: Vec::new(),
                attributes: json!({}),
            },
        )
        .unwrap();
        let mut item = DownloadClientItem::new(client.item_client_info(false), "ID", TITLE);
        item.status = DownloadItemStatus::Completed;
        item.output_path = Some(folder.to_string_lossy().into_owned());
        let mut pending = TrackedMovieDownload::new(&client, item);
        assert_eq!(pending.protocol, Protocol::Torrent);
        pending.state = TrackedDownloadState::ImportPending;
        let release = ReleaseInfo {
            title: TITLE.into(),
            indexer_id: 3,
            ..Default::default()
        };
        let mut remote = RemoteMovie::new(release);
        remote.movie = Some(Arc::new(movie));
        pending.remote = Some(remote);

        let mut imported = pending.clone();
        import(&db, &env, &mut imported, None, now);

        // The same when it was in an archive.
        let trees = Trees {
            download: root.join("packed").join(TITLE).to_string_lossy().into_owned(),
            extracted: root.join("extracted").join(TITLE).to_string_lossy().into_owned(),
        };
        for (folder, file) in [(&trees.download, "a.rar"), (&trees.extracted, "setup.exe")] {
            std::fs::create_dir_all(folder).unwrap();
            std::fs::write(Path::new(folder).join(file), b"x").unwrap();
        }
        let mut packed = pending.clone();
        packed.item.output_path = Some(trees.download.clone());
        import(&db, &env, &mut packed, Some(&trees), now);
        assert_eq!((packed.state, packed.status), (imported.state, imported.status));
        assert_eq!(packed.status_messages, imported.status_messages);

        let downloads = Arc::new(MovieDownloads::new(
            db.clone(),
            DownloadClientService::new(db.clone()),
        ));
        downloads.track_for_test(pending);
        tokio::runtime::Runtime::new()
            .unwrap()
            .block_on(process_monitored_downloads(&downloads, now, |_| async {}))
            .unwrap();
        let blocklisted = db
            .call_blocking(|conn| store::blocklist_of_movie(conn, 1))
            .unwrap();
        let _ = std::fs::remove_dir_all(&root);
        (imported, downloads.tracked("ID").unwrap(), blocklisted.len())
    }

    #[test]
    fn an_executable_fails_the_download_when_the_indexer_says_so() {
        let (imported, done, blocklisted) = processed("on", &[FAIL_EXECUTABLES]);
        assert_eq!(imported.status, TrackedDownloadStatus::Error);
        assert_eq!(imported.state, TrackedDownloadState::FailedPending);
        assert!(imported.item.can_be_removed);
        assert_eq!(done.state, TrackedDownloadState::Failed);
        assert_eq!(blocklisted, 1);
    }

    #[test]
    fn an_executable_is_a_warning_without_the_option() {
        for (test, options) in [("off", &[][..]), ("other", &[FAIL_POTENTIALLY_DANGEROUS])] {
            let (imported, done, blocklisted) = processed(test, options);
            for t in [imported, done] {
                assert_eq!(t.status, TrackedDownloadStatus::Warning);
                assert_eq!(t.state, TrackedDownloadState::ImportPending);
                assert!(!t.item.can_be_removed);
            }
            assert_eq!(blocklisted, 0);
        }
    }
}
