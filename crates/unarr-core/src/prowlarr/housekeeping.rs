//! Prowlarr's `HousekeepingService` and `CleanUpHistory`, for what this
//! personality stores so far: one user, the statuses and history of
//! providers that went, status times and scheduled tasks' last runs in
//! the future, the tags nothing uses; then a `VACUUM`. The clean-up of
//! the log database and of the update's files have no counterpart (the
//! log is in memory, the image updates itself).

use crate::sql::Connection;
use chrono::{DateTime, Duration, Utc};

use crate::housekeeping::Report;

type Housekeeper = fn(&Connection, DateTime<Utc>) -> anyhow::Result<usize>;

const HOUSEKEEPERS: [(&str, Housekeeper); 6] = [
    ("CleanupAdditionalUsers", crate::housekeeping::additional_users),
    ("CleanupOrphanedHistoryItems", orphaned_history),
    ("CleanupOrphanedIndexerStatus", orphaned_statuses),
    (
        "FixFutureProviderStatusTimes",
        crate::housekeeping::future_status_times,
    ),
    (
        "FixFutureRunScheduledTasks",
        crate::housekeeping::future_task_runs,
    ),
    ("CleanupUnusedTags", unused_tags),
];

/// Run every housekeeper, one failing not stopping the others, then
/// compact the database.
pub fn run(conn: &Connection, now: DateTime<Utc>) -> Report {
    tracing::info!("Running housecleaning tasks");
    let mut report = Report::new();
    for (name, clean) in HOUSEKEEPERS {
        tracing::debug!("Starting {name}");
        match clean(conn, now) {
            Ok(rows) => {
                tracing::debug!(rows, "Completed {name}");
                report.push((name, rows));
            }
            Err(e) => tracing::error!(error = %e, "Error running housekeeping task: {name}"),
        }
    }
    if let Err(e) = conn.execute_batch("VACUUM") {
        tracing::error!(error = %e, "Could not compress the database");
    }
    report
}

/// `HistoryService.Cleanup`: the history older than `HistoryCleanupDays`
/// (30 by default; 0 keeps everything).
pub fn clean_up_history(conn: &Connection, now: DateTime<Utc>) -> anyhow::Result<usize> {
    let days = crate::store::config::config(conn, "HistoryCleanupDays")?
        .and_then(|v| v.trim().parse::<i64>().ok())
        .unwrap_or(30);
    if days == 0 {
        tracing::info!("Automatic cleanup of History is disabled");
        return Ok(0);
    }
    tracing::info!("Removing items older than {days} days from history");
    crate::store::prowlarr::delete_history_before(conn, now - Duration::days(days))
}

/// `HistoryService.Execute(ClearHistoryCommand)`: every row removed, then
/// the database compacted (`Purge(vacuum: true)`).
pub fn clear_history(conn: &mut Connection) -> anyhow::Result<()> {
    conn.execute("DELETE FROM history", [])?;
    conn.execute_batch("VACUUM")?;
    Ok(())
}

/// `CleanupOrphanedHistoryItems`: the history of indexers that went.
fn orphaned_history(conn: &Connection, _: DateTime<Utc>) -> anyhow::Result<usize> {
    Ok(conn.execute(
        "DELETE FROM history WHERE indexer_id NOT IN (SELECT id FROM providers WHERE kind = 'indexer')",
        [],
    )?)
}

/// `CleanupOrphaned{Indexer,Application,DownloadClient,Notification}Status`.
fn orphaned_statuses(conn: &Connection, _: DateTime<Utc>) -> anyhow::Result<usize> {
    Ok(conn.execute(
        "DELETE FROM provider_status
         WHERE NOT EXISTS (SELECT 1 FROM providers p
                           WHERE p.kind = provider_status.kind AND p.id = provider_status.provider_id)",
        [],
    )?)
}

/// `CleanupUnusedTags`: tags no indexer, application, download client,
/// notification or indexer proxy carries.
fn unused_tags(conn: &Connection, _: DateTime<Utc>) -> anyhow::Result<usize> {
    Ok(conn.execute(
        "DELETE FROM tags WHERE id NOT IN (SELECT value FROM providers, json_each(providers.tags))",
        [],
    )?)
}
