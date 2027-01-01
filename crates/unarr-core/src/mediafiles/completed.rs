//! `CompletedDownloadService.Import`/`VerifyImport`, `RejectedImportService`,
//! `DownloadProcessingService` and `DownloadEventHub`: the completed
//! downloads the monitor left pending are imported, told apart as fully
//! imported or blocked, marked imported at the client and removed from it
//! when its settings say so.

use std::future::Future;
use std::path::Path;
use std::sync::Arc;

use chrono::{DateTime, Utc};

use super::decide::Environment;
use super::downloaded;
use super::events::{self, DownloadCompleted, Events, ImportEvent, ManualInteractionRequired};
use super::local::{ImportMode, ImportResult, ImportResultType, RejectionReason};
use crate::db::Db;
use crate::downloadclients::{Client, DownloadItemStatus};
use crate::downloads::{
    failed, Downloads, StatusMessage, TrackedDownload, TrackedDownloadState, TrackedDownloadStatus,
};
use crate::extract::{Extraction, Extractor, Standing, Tracked, Trees};
use crate::indexers::settings::NewznabSettings;
use crate::model::{Episode, HistoryEvent, ProviderKind};
use crate::store;

/// `FailDownloads.Executables`.
const FAIL_EXECUTABLES: i64 = 0;
/// `FailDownloads.PotentiallyDangerous`.
const FAIL_POTENTIALLY_DANGEROUS: i64 = 1;

/// `ValidatePath`.
fn validate_path(t: &mut TrackedDownload) -> bool {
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
            "[{output}] is not a valid local path. You may need a Remote Path Mapping. Check the download troubleshooting entry on the wiki for details."
        ));
        return false;
    }
    true
}

/// `SetStateToImportBlocked`: blocked, and told once.
fn set_import_blocked(db: &Db, t: &mut TrackedDownload, events: &mut Events) {
    t.state = TrackedDownloadState::ImportBlocked;
    if t.has_notified_manual_interaction_required {
        return;
    }
    t.has_notified_manual_interaction_required = true;
    let download_id = t.download_id().to_string();
    let grabbed = db
        .call_blocking(move |conn| {
            Ok(store::history::find_by_download_id(conn, &download_id)?
                .into_iter()
                .filter(|h| h.event_type == HistoryEvent::Grabbed)
                .collect::<Vec<_>>())
        })
        .unwrap_or_default();
    let release = (!grabbed.is_empty()).then(|| super::aggregate::grabbed_release(&grabbed));
    events.push(ImportEvent::ManualInteractionRequired(Box::new(
        ManualInteractionRequired {
            tracked: t.clone(),
            release,
        },
    )));
}

/// `RejectedImportService.Process`: a single rejected file is a warning,
/// or a failure when the indexer asks for dangerous or executable files
/// to fail the download.
fn process_rejected(db: &Db, t: &mut TrackedDownload, result: &ImportResult) -> bool {
    let Some(release) = t.remote.as_ref().map(|r| &r.release) else {
        return false;
    };
    if result.result() != ImportResultType::Rejected {
        return false;
    }
    // `RemoteEpisode.Release == null`: the original knows a release only for
    // a download its history has. One put in the client by hand is blocked
    // like any other, and Manual Interaction Required sent.
    let download_id = t.download_id().to_string();
    let known = db
        .call_blocking(move |conn| Ok(!store::history::find_by_download_id(conn, &download_id)?.is_empty()));
    if matches!(known, Ok(false)) {
        return false;
    }
    let indexer_id = release.indexer_id;
    let settings = db
        .call_blocking(move |conn| store::providers::get_provider(conn, ProviderKind::Indexer, indexer_id))
        .ok()
        .flatten()
        .map(|p| NewznabSettings::from_value(&p.settings));
    let reason = result.decision.rejections.first().map(|r| r.reason);
    let title = t.item.title.clone();
    let Some(settings) = settings else {
        t.warn_messages(vec![StatusMessage {
            title,
            messages: result.errors.clone(),
        }]);
        return true;
    };
    match reason {
        Some(RejectionReason::DangerousFile)
            if settings.fail_downloads.contains(&FAIL_POTENTIALLY_DANGEROUS) =>
        {
            tracing::trace!("Download '{title}' contains potentially dangerous file, marking as failed");
            t.fail();
        }
        Some(RejectionReason::ExecutableFile) if settings.fail_downloads.contains(&FAIL_EXECUTABLES) => {
            tracing::trace!("Download '{title}' contains executable file, marking as failed");
            t.fail();
        }
        _ => t.warn_messages(vec![StatusMessage {
            title,
            messages: result.errors.clone(),
        }]),
    }
    true
}

/// `VerifyImport(trackedDownload, importResults)`: `true` when every
/// episode of the release is in the library, by this import or by an
/// earlier one the history remembers.
pub fn verify_import(
    db: &Db,
    t: &mut TrackedDownload,
    results: &[ImportResult],
    now: DateTime<Utc>,
    events: &mut Events,
) -> bool {
    let Some(remote) = t.remote.clone() else {
        return false;
    };
    let Some(series) = remote.series.as_ref() else {
        return false;
    };
    let imported_count: usize = results
        .iter()
        .filter(|r| r.result() == ImportResultType::Imported)
        .filter_map(|r| r.decision.local_episode.as_ref())
        // An extra episode does not stand in for one that is expected.
        .map(|l| {
            let expected = |id| remote.episodes.iter().any(|e| e.id == id);
            let counts = |e: &&Episode| !l.extra_episode || expected(e.id);
            l.episodes.iter().filter(counts).count()
        })
        .sum();
    let all_imported = imported_count >= remote.episodes.len().max(1);
    let download_id = t.download_id().to_string();
    let mut history = db
        .call_blocking(move |conn| store::history::find_by_download_id(conn, &download_id))
        .unwrap_or_default();
    history.sort_by(|a, b| b.date.cmp(&a.date).then(b.id.cmp(&a.id)));
    let grabbed: Vec<_> = history
        .iter()
        .filter(|h| h.event_type == HistoryEvent::Grabbed)
        .cloned()
        .collect();
    let release = (!grabbed.is_empty()).then(|| super::aggregate::grabbed_release(&grabbed));
    let complete = |t: &mut TrackedDownload, files, events: &mut Events| {
        t.state = TrackedDownloadState::Imported;
        let ev = DownloadCompleted {
            tracked: t.clone(),
            series_id: series.id,
            files,
            release: release.clone(),
        };
        let ev2 = ev.clone();
        if let Err(e) = db.call_blocking(move |conn| events::record_download_completed(conn, &ev2, now)) {
            tracing::error!(error = %e, "failed to record the completed download");
        }
        events.push(ImportEvent::DownloadCompleted(Box::new(ev)));
    };
    if all_imported {
        tracing::debug!("All episodes were imported for {}", t.item.title);
        let files = results
            .iter()
            .filter(|r| r.result() == ImportResultType::Imported)
            .filter_map(|r| r.episode_file.clone())
            .collect();
        complete(t, files, events);
        return true;
    }
    // `TrackedDownloadAlreadyImported.IsImported`: the newest history row of
    // every episode is an import.
    let at_least_one = results.iter().any(|r| r.result() == ImportResultType::Imported);
    let all_in_history = !history.is_empty()
        && remote.episodes.iter().all(|e| {
            history
                .iter()
                .find(|h| h.episode_id == e.id)
                .is_some_and(|h| h.event_type == HistoryEvent::DownloadFolderImported)
        });
    if all_in_history {
        if at_least_one {
            tracing::debug!("All episodes were imported in history for {}", t.item.title);
        } else {
            tracing::debug!(
                "No Episodes were just imported, but all episodes were previously imported, possible issue with download history."
            );
        }
        let ids: Vec<i64> = remote.episodes.iter().map(|e| e.id).collect();
        let files = db
            .call_blocking(move |conn| {
                let episodes = store::episodes::list_episodes_by_ids(conn, &ids)?;
                let mut file_ids: Vec<i64> = episodes
                    .iter()
                    .map(|e| e.episode_file_id)
                    .filter(|i| *i > 0)
                    .collect();
                file_ids.sort_unstable();
                file_ids.dedup();
                store::episodes::list_files_by_ids(conn, &file_ids)
            })
            .unwrap_or_default();
        complete(t, files, events);
        return true;
    }
    tracing::debug!(
        "Not all episodes have been imported for the release '{}'",
        t.item.title
    );
    false
}

/// The application, to the extractor.
pub(super) const APP: &str = "sonarr";

fn output_path(t: &TrackedDownload) -> Option<&str> {
    let item = t.import_item.as_ref().unwrap_or(&t.item);
    item.output_path.as_deref().filter(|p| !p.is_empty())
}

/// Where the archives of a download are, their extraction started if it was
/// not.
fn extraction(extractor: &Arc<Extractor>, t: &TrackedDownload, now: DateTime<Utc>) -> Extraction {
    output_path(t).map_or(Extraction::Nothing, |path| {
        extractor.check(APP, t.download_id(), Path::new(path), now)
    })
}

/// [`import`], once the archives of the download are extracted. Not in the
/// original: until then the download waits, and the queue says why.
fn import_extracted(
    extractor: &Arc<Extractor>,
    db: &Db,
    env: &Environment,
    t: &mut TrackedDownload,
    now: DateTime<Utc>,
) -> Events {
    match extraction(extractor, t, now) {
        Extraction::Nothing => import(db, env, t, None, now),
        Extraction::Working(what) => {
            t.status = TrackedDownloadStatus::Ok;
            t.status_messages = vec![StatusMessage {
                title: t.item.title.clone(),
                messages: vec![what],
            }];
            Events::default()
        }
        Extraction::NoRoom(why) => {
            t.warn(why);
            Events::default()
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
                messages.insert(
                    0,
                    StatusMessage {
                        title: t.item.title.clone(),
                        messages: vec![why],
                    },
                );
                t.warn_messages(messages);
            }
            events
        }
    }
}

/// The extracted files no longer needed deleted. Reads the disk.
fn tidy_extracted(extractor: &Extractor, tracked: &[TrackedDownload]) {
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
            .and_then(|t| t.remote.as_ref()?.series.as_ref())
            .is_some_and(|series| downloaded::should_delete_folder(folder, series))
    });
}

/// `Import(trackedDownload)`: the download's folder processed, the state
/// moved on. `trees`: with its extracted files. Runs on a blocking thread.
pub fn import(
    db: &Db,
    env: &Environment,
    t: &mut TrackedDownload,
    trees: Option<&Trees>,
    now: DateTime<Utc>,
) -> Events {
    let mut events = Events::default();
    if t.import_item.is_none() {
        t.import_item = Some(t.item.clone());
    }
    if !validate_path(t) {
        return events;
    }
    let Some(series) = t.remote.as_ref().and_then(|r| r.series.clone()) else {
        t.warn("Unable to parse download, automatic import is not possible.");
        set_import_blocked(db, t, &mut events);
        return events;
    };
    t.state = TrackedDownloadState::Importing;
    let import_item = t.import_item.clone().expect("set above");
    let output_path = import_item.output_path.clone().unwrap_or_default();
    // The flags of the release the download is tracked with, as the
    // decision maker reads them from the tracked download.
    let tracked_flags = t.remote.as_ref().map(|r| r.release.indexer_flags);
    let item = Some(&import_item);
    let imported = match trees {
        Some(trees) => downloaded::process_extracted(db, env, trees, &series, item, tracked_flags, now),
        None => downloaded::process_path(
            db,
            env,
            &output_path,
            ImportMode::Auto,
            Some(&series),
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
        title: "One or more episodes expected in this release were not imported or missing from the release"
            .into(),
        messages: Vec::new(),
    }];
    let mut not_imported: Vec<&ImportResult> = results
        .iter()
        .filter(|r| r.result() != ImportResultType::Imported && r.decision.local_episode.is_some())
        .collect();
    not_imported.sort_by(|a, b| {
        let pa = &a.decision.local_episode.as_ref().unwrap().path;
        let pb = &b.decision.local_episode.as_ref().unwrap().path;
        pa.cmp(pb)
    });
    for r in not_imported {
        let path = &r.decision.local_episode.as_ref().unwrap().path;
        messages.push(StatusMessage {
            title: super::file_name(path).to_string(),
            messages: r.errors.clone(),
        });
    }
    t.warn_messages(messages);
    set_import_blocked(db, t, &mut events);
    events
}

/// `DownloadEventHub.Handle(DownloadCompletedEvent)`: the item marked
/// imported at the client, and removed when the client's settings say so.
async fn download_completed(downloads: &Downloads, t: &mut TrackedDownload, now: DateTime<Utc>) {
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
async fn download_can_be_removed(downloads: &Downloads, t: &mut TrackedDownload, now: DateTime<Utc>) {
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

async fn remove_from_client(client: &Client<'_>, t: &mut TrackedDownload) {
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
pub async fn complete(downloads: &Downloads, t: TrackedDownload, now: DateTime<Utc>) {
    let state = t.state;
    let mut t = downloads.tracked(t.download_id()).unwrap_or(t);
    t.state = state;
    download_completed(downloads, &mut t, now).await;
    downloads.update_tracked(t);
}

/// `DownloadProcessingService.Execute(ProcessMonitoredDownloadsCommand)`:
/// the pending imports, then the failures, then the imported downloads the
/// clients may drop. `emit` hands a download's events to the notifications
/// and the relays, before that download leaves its client.
pub async fn process_monitored_downloads<F: Future<Output = ()>>(
    downloads: &Arc<Downloads>,
    now: DateTime<Utc>,
    emit: impl Fn(Vec<ImportEvent>) -> F,
) -> anyhow::Result<()> {
    let db = downloads.db().clone();
    let env = db.call(move |conn| Environment::load(conn, now)).await?;
    let enabled = env.config.enable_completed_download_handling;
    let tracked: Vec<TrackedDownload> = downloads
        .tracked_downloads()
        .into_iter()
        .filter(|t| t.is_trackable)
        .collect();
    for t in tracked {
        // As it is by now: the scripts of the ones before may have taken
        // minutes.
        let Some(mut t) = downloads.tracked(t.download_id()) else {
            continue;
        };
        if enabled && t.state == TrackedDownloadState::ImportPending {
            let (db2, env2) = (db.clone(), env.clone());
            let extractor = downloads.extractor().cloned();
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
            // An import that panics costs this download, which stays as
            // it was and is tried again at the next run; the ones after
            // it are still looked at, at every run.
            let (updated, ev) = match imported {
                Ok(imported) => imported,
                Err(e) => {
                    tracing::error!(error = %e, "Couldn't import the download '{title}'");
                    continue;
                }
            };
            t = updated;
            let completed =
                ev.0.iter()
                    .any(|e| matches!(e, ImportEvent::DownloadCompleted(_)));
            downloads.update_tracked(t.clone());
            downloads.rebuild_queue_now(now);
            if let Err(e) = crate::panics::catch(emit(ev.0)).await {
                tracing::error!(error = %e, "Couldn't notify of the import of '{}'", t.item.title);
            }
            if completed {
                complete(downloads, t, now).await;
                continue;
            }
        }
        // Left to the user, who finds its archives extracted.
        if let (true, TrackedDownloadState::ImportBlocked, Some(x)) =
            (enabled, t.state, downloads.extractor().cloned())
        {
            let t = t.clone();
            let _ = tokio::task::spawn_blocking(move || extraction(&x, &t, now)).await;
        }
        if t.state == TrackedDownloadState::FailedPending {
            if let Err(e) = failed::process_failed(downloads, &mut t, now).await {
                tracing::debug!(error = %e, "Failed to process download: {}", t.item.title);
            }
            downloads.update_tracked(t.clone());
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
    use crate::decision::{testing, RemoteEpisode};
    use crate::downloadclients::{
        ClientKind, DownloadClientDefinition, DownloadClientItem, DownloadClientService, SONARR,
    };
    use crate::indexers::rss::ReleaseInfo;
    use crate::model::{HistoryEntry, QualityModel};
    use crate::model::{Protocol, Provider, ProviderKind};

    const TITLE: &str = "The.Show.S01E01.1080p.WEB-DL-GRP";

    /// A finished download whose folder holds one executable, from an
    /// indexer with this *Fail Downloads*: as the import leaves it, then as
    /// the processing does, with how many releases are blocklisted.
    fn processed(test: &str, fail_downloads: &[i64]) -> (TrackedDownload, TrackedDownload, usize) {
        let root = std::env::temp_dir().join(format!("unarr-fail-show-{}-{test}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let folder = root.join(TITLE);
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join("setup.exe"), b"x").unwrap();
        let now = Utc::now();
        let db = Db::open_in_memory().unwrap();
        let series = testing::series(1, "The Show", 1);
        let series2 = series.clone();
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
                store::catalog::insert_quality_profile(conn, &testing::default_profile(&[], 7, true))?;
                store::series::insert(conn, &series2)?;
                store::episodes::insert_episode(conn, &testing::episode(1, 1, 1, 1))?;
                store::history::insert(
                    conn,
                    &HistoryEntry {
                        id: 1,
                        series_id: 1,
                        episode_id: 1,
                        source_title: Some(TITLE.into()),
                        date: now,
                        event_type: HistoryEvent::Grabbed,
                        quality: QualityModel::default(),
                        languages: vec![1],
                        data: json!({"indexer": "Indexer", "protocol": "2"}),
                        download_id: Some("ID".into()),
                    },
                )?;
                Environment::load(conn, now)
            })
            .unwrap();
        let client = DownloadClientDefinition::from_provider(
            SONARR,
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
        let mut pending = TrackedDownload::new(&client, item);
        assert_eq!(pending.protocol, Protocol::Torrent);
        pending.state = TrackedDownloadState::ImportPending;
        let release = ReleaseInfo {
            title: TITLE.into(),
            indexer_id: 3,
            ..Default::default()
        };
        let mut remote = RemoteEpisode::new(release);
        remote.series = Some(Arc::new(series));
        remote.episodes = Arc::from([testing::episode(1, 1, 1, 1)]);
        pending.remote = Some(remote);

        let mut imported = pending.clone();
        import(&db, &env, &mut imported, None, now);

        let downloads = Arc::new(Downloads::new(db.clone(), DownloadClientService::new(db.clone())));
        downloads.track_for_test(pending);
        tokio::runtime::Runtime::new()
            .unwrap()
            .block_on(process_monitored_downloads(&downloads, now, |_| async {}))
            .unwrap();
        let blocklisted = db
            .call_blocking(|conn| store::history::blocklist_for_series(conn, 1))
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

    const GRAB: &str = "The.Show.S01E04.1080p.WEB-DL-GRP";
    const BOTH: &str = "The.Show.S01e04-05.1080p.WEB-DL-GRP";
    const FOUR: &str = "The.Show.S01E04.1080p.WEB-DL-GRP.flv";
    const FIVE: &str = "The.Show.S01E05.1080p.WEB-DL-GRP.flv";
    const NO_FIVE: &str =
        "Episode 1x05 was not found in the grabbed release: The.Show.S01E04.1080p.WEB-DL-GRP";

    /// A torrent grabbed as episode 1x04 (id 1). The series has 1x05 (id 2)
    /// and 2x01 (id 3) too. A `.flv` is never a sample, so ffprobe has no say.
    struct Grabbed {
        root: std::path::PathBuf,
        db: Db,
        env: Environment,
        t: TrackedDownload,
    }

    impl Drop for Grabbed {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.root);
        }
    }

    impl Grabbed {
        /// `title` is the torrent's name in the client, and its folder's.
        fn new(test: &str, title: &str, files: &[&str]) -> Grabbed {
            let root = std::env::temp_dir().join(format!("unarr-extra-{}-{test}", std::process::id()));
            let _ = std::fs::remove_dir_all(&root);
            let (tv, folder) = (root.join("tv"), root.join("downloads").join(title));
            std::fs::create_dir_all(&tv).unwrap();
            for file in files {
                let path = folder.join(file);
                std::fs::create_dir_all(path.parent().unwrap()).unwrap();
                std::fs::write(path, file).unwrap();
            }
            let now = Utc::now();
            let mut series = testing::series(1, "The Show", 1);
            series.path = tv.join("The Show").to_string_lossy().into_owned();
            let release = ReleaseInfo {
                title: title.into(),
                ..Default::default()
            };
            let parsed = crate::parser::parse_title(title).unwrap();
            let db = Db::open_in_memory().unwrap();
            let (env, remote) = db
                .call_blocking(move |conn| {
                    let path = tv.to_string_lossy().into_owned();
                    store::catalog::insert_root_folder(conn, &crate::model::RootFolder { id: 1, path })?;
                    store::catalog::insert_quality_profile(conn, &testing::default_profile(&[], 7, true))?;
                    store::config::set_config(conn, "SkipFreeSpaceCheckWhenImporting", "True")?;
                    store::series::insert(conn, &series)?;
                    store::series::insert(conn, &testing::series(2, "Other Show", 1))?;
                    for (id, season, number) in [(1, 1, 4), (2, 1, 5), (3, 2, 1)] {
                        store::episodes::insert_episode(conn, &testing::episode(id, 1, season, number))?;
                    }
                    let grab = HistoryEntry {
                        id: store::history::next_ids(conn, 1)?,
                        series_id: 1,
                        episode_id: 1,
                        source_title: Some(GRAB.into()),
                        date: now - chrono::Duration::hours(1),
                        event_type: HistoryEvent::Grabbed,
                        quality: QualityModel::default(),
                        languages: vec![1],
                        data: json!({"indexer": "Indexer", "protocol": "2"}),
                        download_id: Some("ID".into()),
                    };
                    store::history::insert(conn, &grab)?;
                    let lookup = crate::decision::lookup::StoreLookup::new(conn);
                    let remote =
                        crate::decision::mapping::map_to_series(&lookup, release, parsed, Arc::new(series));
                    Ok((Environment::load(conn, now)?, remote.unwrap()))
                })
                .unwrap();
            let client = DownloadClientDefinition::from_provider(
                SONARR,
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
            let mut item = DownloadClientItem::new(client.item_client_info(false), "ID", title);
            item.status = DownloadItemStatus::Completed;
            item.output_path = Some(folder.to_string_lossy().into_owned());
            let mut t = TrackedDownload::new(&client, item);
            t.remote = Some(remote);
            Grabbed { root, db, env, t }
        }

        /// One pass over the download: the episodes in the library after it,
        /// what it says of its files, and whether it is done.
        fn pass(&mut self) -> (Vec<i64>, Vec<String>, bool) {
            self.t.status_messages.clear();
            import(&self.db, &self.env, &mut self.t, None, Utc::now());
            let episodes = self
                .db
                .call_blocking(|conn| store::episodes::list_episodes(conn, 1, None))
                .unwrap();
            let said = self.t.status_messages.iter().flat_map(|m| m.messages.clone());
            (
                episodes
                    .iter()
                    .filter(|e| e.episode_file_id > 0)
                    .map(|e| e.id)
                    .collect(),
                said.collect(),
                self.t.state == TrackedDownloadState::Imported,
            )
        }
    }

    #[test]
    fn an_episode_the_grab_did_not_name_is_imported_with_the_one_it_did() {
        for (i, title) in [GRAB, BOTH].into_iter().enumerate() {
            for (j, files) in [["a", "b"], ["b", "a"]].into_iter().enumerate() {
                let files = [format!("{}/{FOUR}", files[0]), format!("{}/{FIVE}", files[1])];
                let mut g = Grabbed::new(&format!("both-{i}{j}"), title, &[&files[0], &files[1]]);
                assert_eq!(g.pass(), (vec![1, 2], vec![], true), "{title} {files:?}");
                let history =
                    g.db.call_blocking(|conn| store::history::find_by_download_id(conn, "ID"))
                        .unwrap();
                let extra = history.iter().find(|h| h.episode_id == 2).unwrap();
                assert_eq!(extra.source_title.as_deref(), FIVE.strip_suffix(".flv"));
            }
        }
    }

    /// Off, the first pass is the original's.
    #[test]
    fn a_download_imported_by_half_is_completed() {
        let mut g = Grabbed::new("half", BOTH, &[FOUR, FIVE]);
        g.env.import_extra_episodes = false;
        assert_eq!(g.pass(), (vec![1], vec![NO_FIVE.to_string()], false));
        g.env.import_extra_episodes = true;
        assert_eq!(g.pass(), (vec![1, 2], vec![], true));
    }

    #[test]
    fn an_extra_episode_does_not_stand_in_for_the_one_grabbed() {
        let mut g = Grabbed::new("stand-in", GRAB, &[FOUR, FIVE]);
        let in_the_way = g.root.join("tv/The Show/Season 1").join(FOUR);
        std::fs::create_dir_all(in_the_way.parent().unwrap()).unwrap();
        std::fs::write(&in_the_way, "x").unwrap();
        let why = "Failed to import episode, Destination already exists.";
        assert_eq!(g.pass(), (vec![2], vec![why.to_string()], false));
        std::fs::remove_file(&in_the_way).unwrap();
        assert_eq!(g.pass(), (vec![1, 2], vec![], true));
    }

    #[test]
    fn an_extra_episode_that_breaks_the_rule_is_refused_as_in_the_original() {
        fn nothing(_: &rusqlite::Connection) -> anyhow::Result<()> {
            Ok(())
        }
        /// A Blu-ray of the episode is in the library.
        fn better(conn: &rusqlite::Connection, episode: i64) -> anyhow::Result<()> {
            let file = crate::model::EpisodeFile {
                id: store::sequence::next_id(conn, "episode_files")?,
                series_id: 1,
                season_number: 1,
                relative_path: "Season 1/better.mkv".into(),
                original_file_path: None,
                size: 1,
                date_added: Utc::now(),
                scene_name: None,
                release_group: None,
                release_hash: None,
                quality: QualityModel {
                    quality_id: 7,
                    ..Default::default()
                },
                languages: vec![1],
                media_info: None,
                indexer_flags: 0,
                release_type: Default::default(),
            };
            store::episodes::insert_file(conn, &file)?;
            store::episodes::set_episode_file_id(conn, episode, file.id)
        }
        fn unmonitored(conn: &rusqlite::Connection) -> anyhow::Result<()> {
            conn.execute("UPDATE episodes SET monitored = 0 WHERE id = 2", [])?;
            Ok(())
        }
        type Setup = fn(&rusqlite::Connection) -> anyhow::Result<()>;
        /// Name, files, setup, a refusal, the library after the pass.
        type Case<'a> = (&'a str, &'a [&'a str], Setup, &'a str, &'a [i64]);
        let no_season_2 = NO_FIVE.replace("1x05", "2x01");
        let cases: [Case; 8] = [
            ("wrong-torrent", &[FIVE], nothing, NO_FIVE, &[]),
            (
                "other-season",
                &[FOUR, "The.Show.S02E01.1080p.WEB-DL-GRP.flv"],
                nothing,
                &no_season_2,
                &[1],
            ),
            (
                "other-series",
                &[FOUR, "Other.Show.S01E05.1080p.WEB-DL-GRP.flv"],
                nothing,
                NO_FIVE,
                &[1],
            ),
            (
                "unknown-series",
                &[FOUR, "Stranger.S01E05.1080p.WEB-DL-GRP.flv"],
                nothing,
                NO_FIVE,
                &[1],
            ),
            (
                "no-name",
                &[FOUR, "The.Show.S01E05.1080p.WEB-DL-GRP/abc.flv"],
                nothing,
                NO_FIVE,
                &[1],
            ),
            ("unmonitored", &[FOUR, FIVE], unmonitored, NO_FIVE, &[1]),
            (
                "no-upgrade",
                &[FOUR, FIVE],
                |conn| better(conn, 2),
                "Not an upgrade for existing episode file(s). Existing quality: Bluray-1080p. New Quality WEBDL-1080p.",
                &[1, 2],
            ),
            // The episode grabbed is refused, and the other with it.
            ("named-refused", &[FOUR, FIVE], |conn| better(conn, 1), NO_FIVE, &[1]),
        ];
        for (test, files, setup, refusal, library) in cases {
            let mut g = Grabbed::new(test, BOTH, files);
            g.db.call_blocking(move |conn| setup(conn)).unwrap();
            let (episodes, said, done) = g.pass();
            assert_eq!(episodes, library, "{test}");
            assert!(said.iter().any(|m| m == refusal), "{test}: {said:?}");
            assert!(!done, "{test}");
        }
    }
}
