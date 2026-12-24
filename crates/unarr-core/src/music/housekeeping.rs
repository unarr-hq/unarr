//! Lidarr's `HousekeepingService`: the daily clean-up of rows nothing
//! refers to any more, then a `VACUUM` (`compact`), which runs on a
//! connection of its own so that the API is not held behind it. One
//! housekeeper failing does not stop the others.
//!
//! Ported from Lidarr's `NzbDrone.Core/Housekeeping/Housekeepers`, those
//! that have a table here, in the order of their names as the original
//! runs them. The ones with no media in them are the series side's. Not
//! ported, as there: the metadata file cleaners (no metadata consumer
//! writes files yet), the update's temporary files, the log database, the
//! repair of profiles' format items and of clean titles, the removal of
//! bad covers.

use crate::sql::Connection;
use chrono::{DateTime, Utc};

use crate::housekeeping::{
    additional_users, future_status_times, future_task_runs, orphaned_provider_status,
    stale_pending_releases, Report,
};

type Housekeeper = fn(&Connection, DateTime<Utc>) -> anyhow::Result<usize>;

const HOUSEKEEPERS: [(&str, Housekeeper); 14] = [
    ("CleanupAdditionalUsers", additional_users),
    (
        "CleanupDownloadClientUnavailablePendingReleases",
        stale_pending_releases,
    ),
    ("CleanupOrphanedAlbums", orphaned_albums),
    ("CleanupOrphanedArtistMetadata", orphaned_artist_metadata),
    ("CleanupOrphanedBlacklist", orphaned_blocklist),
    ("CleanupOrphanedHistoryItems", orphaned_history),
    ("CleanupOrphanedPendingReleases", orphaned_pending_releases),
    ("CleanupOrphanedProviderStatus", orphaned_provider_status),
    ("CleanupOrphanedReleases", orphaned_releases),
    ("CleanupOrphanedTrackFiles", orphaned_track_files),
    ("CleanupOrphanedTracks", orphaned_tracks),
    ("CleanupUnusedTags", unused_tags),
    ("FixFutureProviderStatusTimes", future_status_times),
    ("FixFutureRunScheduledTasks", future_task_runs),
];

/// Run every housekeeper; `compact` follows, off the database thread.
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
    report
}

/// `DatabaseMaintenance.Vacuum`, after the housekeepers: on a connection
/// of its own (`Db::vacuum_aside`), so that the API's reads go on.
pub fn compact(db: &crate::db::Db) {
    tracing::debug!("Compressing main database after housekeeping");
    if let Err(e) = db.vacuum_aside() {
        tracing::error!(error = %e, "Could not compress the database");
    }
}

/// Albums whose artist is not in the library.
fn orphaned_albums(conn: &Connection, _: DateTime<Utc>) -> anyhow::Result<usize> {
    Ok(conn.execute(
        "DELETE FROM albums WHERE artist_metadata_id NOT IN (SELECT artist_metadata_id FROM artists)",
        [],
    )?)
}

/// Metadata no artist, album or track credits.
fn orphaned_artist_metadata(conn: &Connection, _: DateTime<Utc>) -> anyhow::Result<usize> {
    Ok(conn.execute(
        "DELETE FROM artist_metadata
          WHERE id NOT IN (SELECT artist_metadata_id FROM artists)
            AND id NOT IN (SELECT artist_metadata_id FROM albums)
            AND id NOT IN (SELECT artist_metadata_id FROM tracks)",
        [],
    )?)
}

fn orphaned_blocklist(conn: &Connection, _: DateTime<Utc>) -> anyhow::Result<usize> {
    Ok(conn.execute(
        "DELETE FROM blocklist WHERE artist_id NOT IN (SELECT id FROM artists)",
        [],
    )?)
}

/// History of an artist, or of an album, that went.
fn orphaned_history(conn: &Connection, _: DateTime<Utc>) -> anyhow::Result<usize> {
    let by_artist = conn.execute(
        "DELETE FROM history WHERE artist_id NOT IN (SELECT id FROM artists)",
        [],
    )?;
    let by_album = conn.execute(
        "DELETE FROM history WHERE album_id NOT IN (SELECT id FROM albums)",
        [],
    )?;
    Ok(by_artist + by_album)
}

fn orphaned_pending_releases(conn: &Connection, _: DateTime<Utc>) -> anyhow::Result<usize> {
    Ok(conn.execute(
        "DELETE FROM pending_releases WHERE artist_id NOT IN (SELECT id FROM artists)",
        [],
    )?)
}

fn orphaned_releases(conn: &Connection, _: DateTime<Utc>) -> anyhow::Result<usize> {
    Ok(conn.execute(
        "DELETE FROM album_releases WHERE album_id NOT IN (SELECT id FROM albums)",
        [],
    )?)
}

/// Files no track points at are unlinked from their album (they stay, as
/// unmapped files), and tracks pointing at a file that went are unlinked.
fn orphaned_track_files(conn: &Connection, _: DateTime<Utc>) -> anyhow::Result<usize> {
    let files = conn.execute(
        "UPDATE track_files SET album_id = 0
          WHERE album_id <> 0 AND id NOT IN (SELECT track_file_id FROM tracks)",
        [],
    )?;
    let tracks = conn.execute(
        "UPDATE tracks SET track_file_id = 0
          WHERE track_file_id <> 0 AND track_file_id NOT IN (SELECT id FROM track_files)",
        [],
    )?;
    Ok(files + tracks)
}

fn orphaned_tracks(conn: &Connection, _: DateTime<Utc>) -> anyhow::Result<usize> {
    Ok(conn.execute(
        "DELETE FROM tracks WHERE album_release_id NOT IN (SELECT id FROM album_releases)",
        [],
    )?)
}

/// Tags no artist, provider, delay or release profile or auto tagging rule
/// carries, and no rule names in a condition.
fn unused_tags(conn: &Connection, _: DateTime<Utc>) -> anyhow::Result<usize> {
    Ok(conn.execute(
        "DELETE FROM tags WHERE id NOT IN (
            SELECT value FROM artists, json_each(artists.tags)
            UNION SELECT value FROM providers, json_each(providers.tags)
            UNION SELECT value FROM delay_profiles, json_each(delay_profiles.tags)
            UNION SELECT value FROM release_profiles, json_each(release_profiles.tags)
            UNION SELECT value FROM auto_tagging, json_each(auto_tagging.tags)
            UNION SELECT json_extract(spec.value, '$.body.value')
                  FROM auto_tagging, json_each(auto_tagging.specifications) AS spec
                  WHERE json_extract(spec.value, '$.type') = 'TagSpecification'
                    AND json_extract(spec.value, '$.body.value') IS NOT NULL
         )",
        [],
    )?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::Db;
    use crate::Personality;

    fn count(conn: &Connection, sql: &str) -> i64 {
        conn.query_row(sql, [], |r| r.get(0)).unwrap()
    }

    #[test]
    fn orphans_go_and_what_is_referred_to_stays() {
        let db = Db::open_in_memory_for(Personality::Lidarr).unwrap();
        db.call_blocking(|conn| {
            conn.execute_batch(
                "INSERT INTO artist_metadata (id, foreign_artist_id, name) VALUES
                    (1, 'a1', 'Kept'), (2, 'a2', 'Gone');
                 INSERT INTO artists (id, artist_metadata_id, clean_name, path, tags)
                    VALUES (1, 1, 'kept', '/music/Kept', '[1]');
                 INSERT INTO albums (id, foreign_album_id, artist_metadata_id, title, clean_title, album_type)
                    VALUES (1, 'b1', 1, 'Kept', 'kept', 'Album'), (2, 'b2', 2, 'Gone', 'gone', 'Album');
                 INSERT INTO album_releases (id, foreign_release_id, album_id, title, status)
                    VALUES (1, 'r1', 1, 'Kept', 'Official'), (2, 'r2', 2, 'Gone', 'Official');
                 INSERT INTO tracks (id, foreign_track_id, foreign_recording_id, album_release_id,
                                     artist_metadata_id, track_file_id)
                    VALUES (1, 't1', 'rec1', 1, 1, 9), (2, 't2', 'rec2', 2, 2, 0);
                 INSERT INTO tags (id, label) VALUES (1, 'used'), (2, 'unused');",
            )?;
            let report = run(conn, Utc::now());
            let removed = |name: &str| report.iter().find(|(n, _)| *n == name).map(|(_, rows)| *rows);
            assert_eq!(report.len(), HOUSEKEEPERS.len(), "every housekeeper ran");
            assert_eq!(removed("CleanupOrphanedAlbums"), Some(1));
            assert_eq!(removed("CleanupOrphanedReleases"), Some(1));
            assert_eq!(removed("CleanupOrphanedTracks"), Some(1));
            // The track's metadata went with the track, after it was read.
            assert_eq!(removed("CleanupOrphanedArtistMetadata"), Some(0));
            assert_eq!(removed("CleanupOrphanedTrackFiles"), Some(1));
            assert_eq!(removed("CleanupUnusedTags"), Some(1));
            assert_eq!(count(conn, "SELECT track_file_id FROM tracks"), 0);
            let report = run(conn, Utc::now());
            assert!(report.contains(&("CleanupOrphanedArtistMetadata", 1)));
            assert_eq!(count(conn, "SELECT count(*) FROM artist_metadata"), 1);
            Ok(())
        })
        .unwrap();
    }
}
