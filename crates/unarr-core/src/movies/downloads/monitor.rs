//! `DownloadMonitoringService.Refresh`, Radarr's, with the checks of
//! `FailedDownloadService` and `CompletedDownloadService` that run before
//! an import: every client asked, every item tracked, failures processed,
//! the queue rebuilt.

use crate::sync::Recover;
use chrono::{DateTime, Utc};

use super::failed;
use super::tracked::{self, TrackedMovieDownload};
use super::MovieDownloads;
use crate::decision::lookup::EngineConfig;
use crate::decision::ReleaseSource;
use crate::downloadclients::{Client, DownloadClientDefinition, DownloadClientItem, DownloadItemStatus};
use crate::downloads::TrackedDownloadState;
use crate::movies::decision::{mapping, MovieCatalog, MovieLookup, MovieMatchType, StoreMovieLookup};
use crate::movies::import::events::{MovieImportEvent, MovieManualInteractionRequired};
use crate::movies::model::{Movie, MovieHistoryEvent};
use crate::movies::parser::parse_movie_title;
use crate::movies::store;

/// The queue rebuilt from what the clients hold; `Ok(true)` when it
/// changed.
pub async fn refresh(downloads: &MovieDownloads, now: DateTime<Utc>) -> anyhow::Result<bool> {
    let clients = downloads.clients();
    let definitions = clients.download_handling_enabled(true, now).await?;
    let context = clients.context(now).await?;
    // What each client holds, with the import path of completed items.
    let mut fetched: Vec<(
        DownloadClientDefinition,
        DownloadClientItem,
        Option<DownloadClientItem>,
    )> = Vec::new();
    // The clients that answered: only their downloads can be missing.
    let mut answered: Vec<i64> = Vec::new();
    for definition in definitions {
        let client = Client::new(&definition, &context);
        match client.items().await {
            Ok(items) => {
                clients.record_success(definition.id).await;
                answered.push(definition.id);
                for item in items {
                    let import_item = if item.status == DownloadItemStatus::Completed {
                        client.import_item(&item).await.ok()
                    } else {
                        None
                    };
                    fetched.push((definition.clone(), item, import_item));
                }
            }
            Err(e) => {
                clients.record_failure(definition.id, now).await;
                tracing::warn!(client = %definition.name, error = %e.exception(), exception_type = e.exception_type(), "unable to retrieve queue and history items");
            }
        }
    }
    let existing = downloads.tracked_downloads();
    let config = downloads.db().call(|conn| EngineConfig::load(conn)).await?;
    let (tracked_now, raised): (Vec<TrackedMovieDownload>, Vec<MovieImportEvent>) = downloads
        .db()
        .call(move |conn| {
            let catalog = MovieCatalog::load(conn, now)?;
            let lookup = StoreMovieLookup { conn };
            let mut out = Vec::new();
            let mut raised = Vec::new();
            for (definition, item, import_item) in fetched {
                let previous = existing
                    .iter()
                    .find(|t| t.item.download_id == item.download_id)
                    .cloned();
                let title = item.title.clone();
                match tracked::track(conn, &catalog, &lookup, &definition, item, previous) {
                    Ok(mut t) => {
                        if import_item.is_some() {
                            t.import_item = import_item;
                        }
                        if matches!(
                            t.state,
                            TrackedDownloadState::Downloading | TrackedDownloadState::ImportBlocked
                        ) {
                            failed::check(conn, &mut t)?;
                            completed_check(conn, &lookup, &mut t, &mut raised)?;
                        }
                        out.push(t);
                    }
                    Err(e) => tracing::error!(title, error = %e, "couldn't process tracked download"),
                }
            }
            Ok((out, raised))
        })
        .await?;
    // `DownloadProcessingService`: failures past their check are recorded.
    let mut processed = Vec::with_capacity(tracked_now.len());
    for mut t in tracked_now {
        if t.state == TrackedDownloadState::FailedPending {
            if let Err(e) = failed::process_failed(downloads, &mut t, now).await {
                tracing::error!(title = %t.item.title, error = %e, "failed to process the failed download");
            }
        }
        processed.push(t);
    }
    let trackable = |t: &TrackedMovieDownload| -> bool {
        // Imported, failed or ignored downloads are left alone; so are
        // completed ones when completed download handling is off.
        if matches!(
            t.state,
            TrackedDownloadState::Imported | TrackedDownloadState::Failed | TrackedDownloadState::Ignored
        ) {
            return false;
        }
        if !config.enable_completed_download_handling && t.item.status == DownloadItemStatus::Completed {
            return false;
        }
        true
    };
    let before = downloads.queue();
    {
        let mut cache = downloads.tracked.lock().recover();
        // `StopTrackingMissing` (Radarr 7): the downloads a client that
        // answered no longer reports are dropped rather than kept as not
        // trackable, so the cache does not grow for the life of the
        // process; a finished state comes back from the history. Those of
        // a client that did not answer are kept.
        let seen: Vec<String> = processed.iter().map(|t| t.item.download_id.clone()).collect();
        forget_missing(&mut cache, &seen, &answered);
        for mut t in processed {
            t.is_trackable = trackable(&t);
            cache.insert(t.item.download_id.clone(), t);
        }
    }
    downloads.rebuild_queue(now);
    downloads.raised.lock().recover().extend(raised);
    Ok(downloads.queue() != before)
}

/// `StopTrackingMissing` and `UpdateTrackable`: a tracked download of a
/// client that answered and no longer reports it is forgotten; one of a
/// client that did not answer is kept, no longer trackable, out of the
/// queue until its client answers again.
fn forget_missing(
    cache: &mut std::collections::HashMap<String, TrackedMovieDownload>,
    seen: &[String],
    answered: &[i64],
) {
    cache.retain(|id, t| seen.contains(id) || !answered.contains(&t.download_client));
    for t in cache.values_mut() {
        if !seen.contains(&t.item.download_id) {
            t.is_trackable = false;
        }
    }
}

/// `ParsingService.GetMovie(title)`.
pub(crate) fn movie_for_title(lookup: &dyn MovieLookup, title: &str) -> Option<Movie> {
    match parse_movie_title(title, false) {
        Some(parsed) => mapping::find_movie(lookup, &parsed, "", 0, None)
            .ok()
            .flatten()
            .map(|(movie, _)| movie),
        None => mapping::find_by_title(lookup, &[title.to_string()], None)
            .ok()
            .flatten(),
    }
}

/// `SetStateToImportBlocked`: blocked, and `ManualInteractionRequiredEvent`
/// raised the first time, with what the grabs of the download say.
fn set_import_blocked(
    t: &mut TrackedMovieDownload,
    grabbed: &[crate::movies::model::MovieHistoryEntry],
    raised: &mut Vec<MovieImportEvent>,
) {
    t.state = TrackedDownloadState::ImportBlocked;
    if t.has_notified_manual_interaction_required {
        return;
    }
    t.has_notified_manual_interaction_required = true;
    let release = (!grabbed.is_empty()).then(|| crate::movies::import::aggregate::grabbed_release(grabbed));
    raised.push(MovieImportEvent::ManualInteractionRequired(Box::new(
        MovieManualInteractionRequired {
            tracked: t.clone(),
            release,
        },
    )));
}

/// `CompletedDownloadService.Check` up to the point an import would start:
/// the download is left `ImportPending` for the importer of milestone 4c.
fn completed_check(
    conn: &crate::sql::Connection,
    lookup: &dyn MovieLookup,
    t: &mut TrackedMovieDownload,
    raised: &mut Vec<MovieImportEvent>,
) -> anyhow::Result<()> {
    if t.item.status != DownloadItemStatus::Completed {
        return Ok(());
    }
    if t.import_item.is_none() {
        t.import_item = Some(t.item.clone());
    }
    if !matches!(
        t.state,
        TrackedDownloadState::Downloading | TrackedDownloadState::ImportBlocked
    ) {
        return Ok(());
    }
    let grabbed: Vec<_> = store::history_by_download_id(conn, t.download_id())?
        .into_iter()
        .filter(|h| h.event_type == MovieHistoryEvent::Grabbed)
        .collect();
    let history_item = grabbed.iter().max_by_key(|h| h.date);
    if history_item.is_none() && t.item.category.as_deref().unwrap_or("").trim().is_empty() {
        t.warn("Download wasn't grabbed by Radarr and not in a category, Skipping.");
        return Ok(());
    }
    let output = t
        .import_item
        .as_ref()
        .and_then(|i| i.output_path.clone())
        .unwrap_or_default();
    if output.is_empty() {
        t.warn("Download doesn't contain intermediate path, Skipping.");
        return Ok(());
    }
    if !crate::downloadclients::remote_path::is_rooted(&output)
        || output.contains('\\') && !output.starts_with('/')
    {
        t.warn(format!(
            "[{output}] is not a valid local path. You may need a Remote Path Mapping."
        ));
        return Ok(());
    }
    if movie_for_title(lookup, &t.item.title).is_none() {
        let movie = match history_item {
            Some(h) => store::get_movie(conn, h.movie_id)?,
            None => None,
        };
        let (Some(_), Some(h)) = (movie, history_item) else {
            t.warn("Movie title mismatch, automatic import is not possible. Manual Import required.");
            set_import_blocked(t, &grabbed, raised);
            return Ok(());
        };
        let match_type = h.data["movieMatchType"].as_str().unwrap_or("");
        let source = h.data["releaseSource"].as_str().unwrap_or("");
        if match_type.eq_ignore_ascii_case(MovieMatchType::Id.as_str())
            && !source.eq_ignore_ascii_case(ReleaseSource::InteractiveSearch.as_str())
        {
            t.warn(
                "Found matching movie via grab history, but release was matched to movie by ID. Manual Import required.",
            );
            set_import_blocked(t, &grabbed, raised);
            return Ok(());
        }
    }
    t.state = TrackedDownloadState::ImportPending;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `TrackedDownloadServiceFixture` (Radarr 7): the downloads a client
    /// that answered no longer reports are forgotten; those of a client
    /// that did not answer stay, out of the queue.
    #[test]
    fn a_download_gone_from_its_client_is_forgotten() {
        let tracked = |client: i64, id: &str| {
            let item = DownloadClientItem::new(
                crate::downloadclients::ItemClientInfo {
                    protocol: crate::model::Protocol::Usenet,
                    kind: crate::downloadclients::ClientKind::Sabnzbd,
                    id: client,
                    name: "SABnzbd".into(),
                    remove_completed_downloads: true,
                    has_post_import_category: false,
                },
                id,
                id,
            );
            let t = TrackedMovieDownload {
                download_client: client,
                item,
                import_item: None,
                state: TrackedDownloadState::Downloading,
                status: crate::downloads::TrackedDownloadStatus::Ok,
                remote: None,
                status_messages: Vec::new(),
                protocol: crate::model::Protocol::Usenet,
                indexer: None,
                added: None,
                is_trackable: true,
                has_notified_manual_interaction_required: false,
                movie_by_id: false,
            };
            (id.to_string(), t)
        };
        let mut cache: std::collections::HashMap<String, TrackedMovieDownload> =
            [tracked(1, "kept"), tracked(1, "gone"), tracked(2, "unanswered")]
                .into_iter()
                .collect();
        forget_missing(&mut cache, &["kept".to_string()], &[1]);
        let mut ids: Vec<&str> = cache.keys().map(String::as_str).collect();
        ids.sort();
        assert_eq!(ids, ["kept", "unanswered"]);
        assert!(cache["kept"].is_trackable);
        assert!(!cache["unanswered"].is_trackable);
    }
}
