//! Import of a Lidarr SQLite or PostgreSQL database into Unarr's schema.
//!
//! The twin of [`crate::radarr`]: the tables every application has are read
//! by [`crate::shared`], the music side here. The library is three levels
//! deep and its track table the largest any personality meets (a quarter of
//! a million rows on the maintainer's NAS), so each music table is streamed
//! in bounded batches. Between SQLite databases the original's file is
//! attached to Unarr's connection for a single `INSERT … SELECT` per table.
//! Both paths use one transaction. Unarr's music tables keep the
//! original's columns (`migrations/lidarr/0001_music.sql`), its embedded
//! documents as the JSON it wrote, its timestamps with their fraction of a
//! second.

use std::path::Path;

use anyhow::Context;
use chrono::Utc;
use serde_json::{json, Value};
use unarr_core::model::*;
use unarr_core::sql::{params_from_iter, Connection, Transaction};
use unarr_core::store;
use unarr_core::store::provider_status::ProviderStatus;
use unarr_core::{time, Db};

use crate::legacy::{
    provider_row as provider, read_library, read_only_uri, read_statuses, read_table, skipped_tables,
    write_row, ImportReport, Legacy, Source,
};
use crate::shared::{provider_sequences, SharedTables};

/// Oldest migration level accepted: 81, Lidarr 3.1's, the one the
/// maintainer's NAS and the pin are at and the only one checked against a
/// real database. The copy below names the columns of 81; an older
/// database is refused with what to do rather than read half.
pub const MIN_MIGRATION: i64 = 81;
/// Newest migration level the mapping was written against (Lidarr 3.1.6).
pub const MAX_KNOWN_MIGRATION: i64 = 81;

/// Legacy tables the importer reads. Anything else with rows is logged.
pub(crate) const HANDLED_TABLES: &[&str] = &[
    "Tags",
    "RootFolders",
    "QualityDefinitions",
    "CustomFormats",
    "QualityProfiles",
    "MetadataProfiles",
    "ArtistMetadata",
    "Artists",
    "Albums",
    "AlbumReleases",
    "Tracks",
    "TrackFiles",
    "History",
    "Blocklist",
    "DownloadHistory",
    "PendingReleases",
    "ImportListExclusions",
    "NamingConfig",
    "LyricFiles",
    "ExtraFiles",
    "MetadataFiles",
    "Indexers",
    "DownloadClients",
    "Notifications",
    "ImportLists",
    "Metadata",
    "DelayProfiles",
    "ReleaseProfiles",
    "RemotePathMappings",
    "CustomFilters",
    "AutoTagging",
    "Users",
    "ScheduledTasks",
    "Config",
    "IndexerStatus",
    "DownloadClientStatus",
    "ImportListStatus",
    "NotificationStatus",
    "Commands",
    "VersionInfo",
    "sqlite_sequence",
];

/// The music tables, each copied whole: Unarr's table, its columns, and the
/// expressions that read them from the original's table.
/// A table copied: the original's name, Unarr's, and each column with the
/// expression that reads it.
type TableCopy = (&'static str, &'static str, Vec<(&'static str, String)>);

fn music_copies(source: &Source) -> Vec<TableCopy> {
    // A missing column must fail the copy. SQLite can read double quotes
    // as a string literal, while PostgreSQL requires them to preserve case.
    let c = |s: &str| match source {
        Source::Sqlite(..) => format!("[{s}]"),
        #[cfg(feature = "postgres")]
        Source::Postgres(_) => format!("\"{s}\""),
    };
    // Keep the original's fractional seconds when changing its space to T.
    let ts = |column: &str| format!("replace({}, ' ', 'T')", c(column));
    vec![
        (
            "MetadataProfiles",
            "metadata_profiles",
            vec![
                ("id", c("Id")),
                ("name", c("Name")),
                ("primary_album_types", c("PrimaryAlbumTypes")),
                ("secondary_album_types", c("SecondaryAlbumTypes")),
                (
                    "release_statuses",
                    format!("coalesce(nullif({}, ''), '[]')", c("ReleaseStatuses")),
                ),
            ],
        ),
        (
            "ArtistMetadata",
            "artist_metadata",
            vec![
                ("id", c("Id")),
                ("foreign_artist_id", c("ForeignArtistId")),
                ("name", c("Name")),
                ("overview", c("Overview")),
                ("disambiguation", c("Disambiguation")),
                ("type", c("Type")),
                ("status", c("Status")),
                ("images", c("Images")),
                ("links", c("Links")),
                ("genres", c("Genres")),
                ("ratings", c("Ratings")),
                ("members", c("Members")),
                ("aliases", c("Aliases")),
                ("old_foreign_artist_ids", c("OldForeignArtistIds")),
            ],
        ),
        (
            "Artists",
            "artists",
            vec![
                ("id", c("Id")),
                ("artist_metadata_id", c("ArtistMetadataId")),
                ("clean_name", c("CleanName")),
                ("sort_name", c("SortName")),
                ("path", c("Path")),
                ("monitored", c("Monitored")),
                ("monitor_new_items", c("MonitorNewItems")),
                (
                    "quality_profile_id",
                    format!("coalesce({}, 0)", c("QualityProfileId")),
                ),
                ("metadata_profile_id", c("MetadataProfileId")),
                ("tags", format!("coalesce({}, '[]')", c("Tags"))),
                ("added", ts("Added")),
                ("add_options", c("AddOptions")),
                ("last_info_sync", ts("LastInfoSync")),
            ],
        ),
        (
            "Albums",
            "albums",
            vec![
                ("id", c("Id")),
                ("foreign_album_id", c("ForeignAlbumId")),
                ("artist_metadata_id", c("ArtistMetadataId")),
                ("title", c("Title")),
                ("clean_title", c("CleanTitle")),
                ("overview", c("Overview")),
                ("disambiguation", c("Disambiguation")),
                ("images", c("Images")),
                ("links", c("Links")),
                ("genres", c("Genres")),
                ("ratings", c("Ratings")),
                ("monitored", c("Monitored")),
                ("any_release_ok", c("AnyReleaseOk")),
                ("profile_id", c("ProfileId")),
                ("album_type", c("AlbumType")),
                ("secondary_types", c("SecondaryTypes")),
                ("release_date", ts("ReleaseDate")),
                ("added", ts("Added")),
                ("add_options", c("AddOptions")),
                ("last_info_sync", ts("LastInfoSync")),
                ("last_search_time", ts("LastSearchTime")),
                ("old_foreign_album_ids", c("OldForeignAlbumIds")),
            ],
        ),
        (
            "AlbumReleases",
            "album_releases",
            vec![
                ("id", c("Id")),
                ("foreign_release_id", c("ForeignReleaseId")),
                ("album_id", c("AlbumId")),
                ("title", c("Title")),
                ("status", c("Status")),
                ("duration", c("Duration")),
                ("label", c("Label")),
                ("disambiguation", c("Disambiguation")),
                ("country", c("Country")),
                ("release_date", ts("ReleaseDate")),
                ("media", c("Media")),
                ("track_count", c("TrackCount")),
                ("monitored", c("Monitored")),
                ("old_foreign_release_ids", c("OldForeignReleaseIds")),
            ],
        ),
        (
            "Tracks",
            "tracks",
            vec![
                ("id", c("Id")),
                ("foreign_track_id", c("ForeignTrackId")),
                ("foreign_recording_id", c("ForeignRecordingId")),
                ("album_release_id", c("AlbumReleaseId")),
                ("artist_metadata_id", c("ArtistMetadataId")),
                ("title", c("Title")),
                ("explicit", c("Explicit")),
                ("track_file_id", format!("coalesce({}, 0)", c("TrackFileId"))),
                ("ratings", c("Ratings")),
                ("duration", c("Duration")),
                ("medium_number", c("MediumNumber")),
                ("absolute_track_number", c("AbsoluteTrackNumber")),
                ("track_number", c("TrackNumber")),
                ("old_foreign_recording_ids", c("OldForeignRecordingIds")),
                ("old_foreign_track_ids", c("OldForeignTrackIds")),
            ],
        ),
        (
            "TrackFiles",
            "track_files",
            vec![
                ("id", c("Id")),
                ("album_id", c("AlbumId")),
                ("path", c("Path")),
                ("size", c("Size")),
                ("quality", c("Quality")),
                ("scene_name", c("SceneName")),
                ("release_group", c("ReleaseGroup")),
                ("media_info", c("MediaInfo")),
                ("date_added", ts("DateAdded")),
                ("modified", ts("Modified")),
                ("original_file_path", c("OriginalFilePath")),
                ("indexer_flags", c("IndexerFlags")),
            ],
        ),
        (
            "History",
            "history",
            vec![
                ("id", c("Id")),
                ("artist_id", c("ArtistId")),
                ("album_id", c("AlbumId")),
                ("track_id", c("TrackId")),
                ("source_title", c("SourceTitle")),
                ("date", ts("Date")),
                ("quality", c("Quality")),
                ("data", c("Data")),
                ("event_type", c("EventType")),
                ("download_id", c("DownloadId")),
            ],
        ),
        (
            "Blocklist",
            "blocklist",
            vec![
                ("id", c("Id")),
                ("artist_id", c("ArtistId")),
                ("album_ids", c("AlbumIds")),
                ("source_title", c("SourceTitle")),
                ("quality", c("Quality")),
                ("date", ts("Date")),
                ("published_date", ts("PublishedDate")),
                ("size", c("Size")),
                ("protocol", c("Protocol")),
                ("indexer", c("Indexer")),
                ("message", c("Message")),
                ("torrent_info_hash", c("TorrentInfoHash")),
                ("indexer_flags", c("IndexerFlags")),
            ],
        ),
        (
            "DownloadHistory",
            "download_history",
            vec![
                ("id", c("Id")),
                ("event_type", c("EventType")),
                ("artist_id", c("ArtistId")),
                ("download_id", c("DownloadId")),
                ("source_title", c("SourceTitle")),
                ("date", ts("Date")),
                ("protocol", c("Protocol")),
                ("indexer_id", c("IndexerId")),
                ("download_client_id", c("DownloadClientId")),
                ("release", c("Release")),
                ("data", c("Data")),
            ],
        ),
        (
            "PendingReleases",
            "pending_releases",
            vec![
                ("id", c("Id")),
                ("artist_id", c("ArtistId")),
                ("title", c("Title")),
                ("added", ts("Added")),
                ("release", c("Release")),
                ("parsed_album_info", c("ParsedAlbumInfo")),
                ("reason", c("Reason")),
            ],
        ),
        (
            "ImportListExclusions",
            "import_list_exclusions",
            vec![
                ("id", c("Id")),
                ("foreign_id", c("ForeignId")),
                ("name", c("Name")),
            ],
        ),
        (
            "LyricFiles",
            "lyric_files",
            vec![
                ("id", c("Id")),
                ("artist_id", c("ArtistId")),
                ("album_id", c("AlbumId")),
                ("track_file_id", c("TrackFileId")),
                ("relative_path", c("RelativePath")),
                ("extension", c("Extension")),
                ("added", ts("Added")),
                ("last_updated", ts("LastUpdated")),
            ],
        ),
        (
            "ExtraFiles",
            "extra_files",
            vec![
                ("id", c("Id")),
                ("artist_id", c("ArtistId")),
                ("album_id", c("AlbumId")),
                ("track_file_id", c("TrackFileId")),
                ("relative_path", c("RelativePath")),
                ("extension", c("Extension")),
                ("added", ts("Added")),
                ("last_updated", ts("LastUpdated")),
            ],
        ),
        (
            "MetadataFiles",
            "metadata_files",
            vec![
                ("id", c("Id")),
                ("artist_id", c("ArtistId")),
                ("album_id", c("AlbumId")),
                ("track_file_id", c("TrackFileId")),
                ("consumer", c("Consumer")),
                ("type", c("Type")),
                ("relative_path", c("RelativePath")),
                ("extension", c("Extension")),
                ("hash", c("Hash")),
                ("added", ts("Added")),
                ("last_updated", ts("LastUpdated")),
            ],
        ),
    ]
}

/// Import `legacy_db` into `db`, which must hold no library yet.
pub fn import(legacy_db: &Path, db: &Db) -> anyhow::Result<ImportReport> {
    import_from(Legacy::open(legacy_db)?, db)
}

pub(crate) fn import_from(legacy: Legacy, db: &Db) -> anyhow::Result<ImportReport> {
    let started = std::time::Instant::now();
    let migration_version = legacy.version;
    let source = legacy.label();
    let mut report = ImportReport {
        migration_version,
        ..ImportReport::default()
    };
    anyhow::ensure!(
        legacy.tables.contains("ArtistMetadata"),
        "{source} has no ArtistMetadata table: it is not a Lidarr database"
    );
    tracing::info!(version = migration_version, "legacy database migration level");
    anyhow::ensure!(
        migration_version >= MIN_MIGRATION,
        "Lidarr is at migration {migration_version}, older than {MIN_MIGRATION} which this importer \
         supports; upgrade Lidarr to 3.1 first"
    );
    if migration_version > MAX_KNOWN_MIGRATION {
        let note = format!(
            "Lidarr is at migration {migration_version}, newer than {MAX_KNOWN_MIGRATION} which this \
             importer knows; unknown columns are ignored"
        );
        tracing::warn!("{note}");
        report.notes.push(note);
    }

    // --- the small tables, read first: a mapping error leaves the target untouched
    let shared = SharedTables::read(&legacy)?;
    let sequences = provider_sequences(&legacy);
    let quality_profiles = read_table(&legacy, "QualityProfiles", |r| {
        Ok(QualityProfile {
            id: r.req("Id")?,
            name: r.req("Name")?,
            cutoff: r.req("Cutoff")?,
            upgrade_allowed: r.flag("UpgradeAllowed", false)?,
            items: r.json("Items")?,
            format_items: r.json("FormatItems")?,
            min_format_score: r.or("MinFormatScore", 0)?,
            cutoff_format_score: r.or("CutoffFormatScore", 0)?,
            min_upgrade_format_score: r.or("MinUpgradeFormatScore", 1)?,
        })
    })?;
    // Lidarr's delay profiles and root folders carry columns the shared
    // reader does not know.
    let delay_profile_extras = read_table(&legacy, "DelayProfiles", |r| {
        Ok((
            r.req::<i64>("Id")?,
            r.opt::<String>("Name")?,
            r.json_opt("Items")?.unwrap_or(json!([])),
        ))
    })?;
    let root_folder_extras = read_library(&legacy, "RootFolders", |r| {
        Ok((
            r.req::<i64>("Id")?,
            r.opt::<String>("Name")?,
            r.or("DefaultMetadataProfileId", 0i64)?,
            r.or("DefaultQualityProfileId", 0i64)?,
            r.or("DefaultMonitorOption", 0i64)?,
            r.or("DefaultNewItemMonitorOption", 0i64)?,
            r.json_opt("DefaultTags")?.unwrap_or(json!([])),
        ))
    })?;
    let naming = read_library(&legacy, "NamingConfig", |r| {
        Ok((
            r.flag("RenameTracks", false)?,
            r.flag("ReplaceIllegalCharacters", true)?,
            r.or("ColonReplacementFormat", 4i64)?,
            r.opt::<String>("StandardTrackFormat")?,
            r.opt::<String>("MultiDiscTrackFormat")?,
            r.opt::<String>("ArtistFolderFormat")?,
        ))
    })?;

    let mut providers = read_table(&legacy, "Indexers", |r| {
        let attributes = json!({
            "enableRss": r.flag("EnableRss", false)?,
            "enableAutomaticSearch": r.flag("EnableAutomaticSearch", false)?,
            "enableInteractiveSearch": r.flag("EnableInteractiveSearch", false)?,
            "priority": r.or("Priority", 25)?,
            "downloadClientId": r.or("DownloadClientId", 0)?,
        });
        provider(r, ProviderKind::Indexer, attributes)
    })?;
    providers.extend(read_table(&legacy, "DownloadClients", |r| {
        let attributes = json!({
            "enable": r.flag("Enable", false)?,
            "priority": r.or("Priority", 1)?,
            "removeCompletedDownloads": r.flag("RemoveCompletedDownloads", true)?,
            "removeFailedDownloads": r.flag("RemoveFailedDownloads", true)?,
        });
        provider(r, ProviderKind::DownloadClient, attributes)
    })?);
    providers.extend(read_table(&legacy, "Notifications", |r| {
        let mut attributes = serde_json::Map::new();
        for (column, name) in [
            ("OnGrab", "onGrab"),
            ("OnReleaseImport", "onReleaseImport"),
            ("OnUpgrade", "onUpgrade"),
            ("OnRename", "onRename"),
            ("OnArtistAdd", "onArtistAdd"),
            ("OnArtistDelete", "onArtistDelete"),
            ("OnAlbumDelete", "onAlbumDelete"),
            ("OnHealthIssue", "onHealthIssue"),
            ("OnHealthRestored", "onHealthRestored"),
            ("OnDownloadFailure", "onDownloadFailure"),
            ("OnImportFailure", "onImportFailure"),
            ("OnTrackRetag", "onTrackRetag"),
            ("OnApplicationUpdate", "onApplicationUpdate"),
            ("IncludeHealthWarnings", "includeHealthWarnings"),
        ] {
            attributes.insert(name.into(), json!(r.flag(column, false)?));
        }
        provider(r, ProviderKind::Notification, Value::Object(attributes))
    })?);
    providers.extend(read_table(&legacy, "ImportLists", |r| {
        let attributes = json!({
            "enableAutomaticAdd": r.flag("EnableAutomaticAdd", false)?,
            "shouldMonitor": monitor_type(r.or("ShouldMonitor", 0)?),
            "shouldMonitorExisting": r.flag("ShouldMonitorExisting", false)?,
            "shouldSearch": r.flag("ShouldSearch", true)?,
            "rootFolderPath": r.opt::<String>("RootFolderPath")?,
            "monitorNewItems": new_item_monitor_type(r.or("MonitorNewItems", 0)?),
            "qualityProfileId": r.or("ProfileId", 0)?,
            "metadataProfileId": r.or("MetadataProfileId", 0)?,
        });
        provider(r, ProviderKind::ImportList, attributes)
    })?);
    providers.extend(read_table(&legacy, "Metadata", |r| {
        let attributes = json!({ "enable": r.flag("Enable", false)? });
        provider(r, ProviderKind::Metadata, attributes)
    })?);
    let provider_exists =
        |kind: ProviderKind, id: i64| providers.iter().any(|p| p.kind == kind && p.id == id);
    let mut statuses: Vec<(ProviderKind, i64, ProviderStatus)> = Vec::new();
    for (table, kind) in [
        ("IndexerStatus", ProviderKind::Indexer),
        ("DownloadClientStatus", ProviderKind::DownloadClient),
        ("ImportListStatus", ProviderKind::ImportList),
        ("NotificationStatus", ProviderKind::Notification),
    ] {
        for (id, mut status) in read_statuses(&legacy, table)? {
            // The last release an RSS sync saw is the acquisition's (6b).
            status.last_rss_sync_release_info = None;
            if provider_exists(kind, id) {
                statuses.push((kind, id, status));
            }
        }
    }
    report.skipped = skipped_tables(&legacy, HANDLED_TABLES)?;
    for (table, rows) in &report.skipped {
        let note = format!("{table}: {rows} rows not imported (no Unarr counterpart)");
        tracing::warn!("{note}");
        report.notes.push(note);
    }
    let commands = legacy.count("Commands")?;
    if commands > 0 {
        // The originals' command history is a day's log of what ran; the
        // command runtime starts its own.
        report.notes.push(format!(
            "Commands: {commands} rows of the original's command log not imported"
        ));
    }
    let sequence = |table: &str| legacy.sequences.get(table).copied();
    let music_sequences: Vec<(&'static str, i64)> = music_copies(&legacy.source)
        .iter()
        .filter_map(|(table, ours, _)| sequence(table).map(|seq| (*ours, seq)))
        .chain(
            [
                ("Tags", "tags"),
                ("RootFolders", "root_folders"),
                ("QualityProfiles", "quality_profiles"),
                ("CustomFormats", "custom_formats"),
                ("DelayProfiles", "delay_profiles"),
                ("ReleaseProfiles", "release_profiles"),
                ("RemotePathMappings", "remote_path_mappings"),
                ("CustomFilters", "custom_filters"),
                ("AutoTagging", "auto_tagging"),
                ("Commands", "commands"),
            ]
            .into_iter()
            .filter_map(|(table, ours)| sequence(table).map(|seq| (ours, seq))),
        )
        .collect();
    let mut small_counts: Vec<(&'static str, usize)> = vec![
        ("Tags", shared.tags.len()),
        ("RootFolders", shared.root_folders.len()),
        ("QualityDefinitions", shared.quality_definitions.len()),
        ("CustomFormats", shared.custom_formats.len()),
        ("QualityProfiles", quality_profiles.len()),
        ("DelayProfiles", shared.delay_profiles.len()),
        ("ReleaseProfiles", shared.release_profiles.len()),
        ("RemotePathMappings", shared.remote_path_mappings.len()),
        ("CustomFilters", shared.custom_filters.len()),
        ("AutoTagging", shared.auto_tagging.len()),
        ("Users", shared.users.len()),
        ("ScheduledTasks", shared.scheduled_tasks.len()),
        ("Config", shared.config.len()),
        ("NamingConfig", naming.len()),
    ];
    for (table, kind) in [
        ("Indexers", ProviderKind::Indexer),
        ("DownloadClients", ProviderKind::DownloadClient),
        ("Notifications", ProviderKind::Notification),
        ("ImportLists", ProviderKind::ImportList),
        ("Metadata", ProviderKind::Metadata),
    ] {
        small_counts.push((table, providers.iter().filter(|p| p.kind == kind).count()));
    }
    report.counts.extend(small_counts);
    let music_counts = db.call_blocking(move |conn| {
        anyhow::ensure!(
            conn.query_row("SELECT count(*) FROM artists", [], |r| r.get::<_, i64>(0))? == 0,
            "target database already holds data; import into an empty database"
        );
        let attached = match &legacy.source {
            Source::Sqlite(_, path) if !conn.is_postgres() => {
                conn.execute("ATTACH DATABASE ?1 AS legacy", [read_only_uri(path)?])
                    .context("attaching the original's database")?;
                true
            }
            _ => false,
        };
        let copied = copy_all(conn, &legacy, attached, |tx| {
            shared.write(tx)?;
            for p in &quality_profiles {
                write_row(tx, format_args!("QualityProfiles {}", p.id), |tx| {
                    store::catalog::insert_quality_profile(tx, p)
                })?;
            }
            for (id, name, items) in &delay_profile_extras {
                tx.execute(
                    "UPDATE delay_profiles SET name = ?2, items = ?3 WHERE id = ?1",
                    rusqlite::params![id, name, items.to_string()],
                )?;
            }
            for (id, name, metadata, quality, monitor, new_items, tags) in &root_folder_extras {
                tx.execute(
                    "UPDATE root_folders SET name = ?2, default_metadata_profile_id = ?3,
                        default_quality_profile_id = ?4, default_monitor_option = ?5,
                        default_new_item_monitor_option = ?6, default_tags = ?7 WHERE id = ?1",
                    rusqlite::params![id, name, metadata, quality, monitor, new_items, tags.to_string()],
                )?;
            }
            if let Some((rename, replace, colon, standard, multi, folder)) = naming.first() {
                tx.execute(
                    "INSERT INTO naming_config (id, rename_tracks, replace_illegal_characters,
                        colon_replacement_format, standard_track_format, multi_disc_track_format,
                        artist_folder_format) VALUES (1, ?1, ?2, ?3, ?4, ?5, ?6)",
                    rusqlite::params![rename, replace, colon, standard, multi, folder],
                )?;
            }
            for p in &providers {
                write_row(tx, format_args!("{} {}", p.kind, p.id), |tx| {
                    store::providers::insert_provider(tx, p)
                })?;
            }
            for (kind, id, status) in &statuses {
                store::provider_status::upsert_provider_status(tx, *kind, *id, status)?;
            }
            for (kind, last_id) in &sequences {
                store::providers::set_provider_sequence(tx, *kind, *last_id)?;
            }
            for (ours, seq) in &music_sequences {
                store::sequence::seed(tx, ours, *seq)?;
            }
            store::config::set_meta(tx, "source.app", "Lidarr")?;
            store::config::set_meta(tx, "source.path", &source)?;
            store::config::set_meta(tx, "source.migration", &migration_version.to_string())?;
            store::config::set_meta(tx, "imported_at", &time::format_utc(Utc::now()))?;
            Ok(())
        });
        let detached = attached.then(|| conn.execute("DETACH DATABASE legacy", []));
        let copied = copied?;
        detached
            .transpose()
            .context("detaching the original's database")?;
        Ok(copied)
    })?;
    report.counts.extend(music_counts);
    for (table, n) in &report.counts {
        tracing::info!(table, rows = n, "imported");
    }
    for note in &report.notes {
        tracing::warn!("{note}");
    }
    tracing::info!(
        elapsed_ms = started.elapsed().as_millis() as u64,
        "Lidarr database imported"
    );
    Ok(report)
}

/// Copy the music tables from the read-only `legacy` database, after
/// `small` wrote the rest, in one transaction. The rows per table.
fn copy_all(
    conn: &mut Connection,
    legacy: &Legacy,
    attached: bool,
    small: impl FnOnce(&Transaction) -> anyhow::Result<()>,
) -> anyhow::Result<Vec<(&'static str, usize)>> {
    let tx = conn.transaction()?;
    small(&tx)?;
    let mut counts = Vec::new();
    for (table, ours, columns) in music_copies(&legacy.source) {
        if !legacy.tables.contains(table) {
            tracing::warn!(table, "legacy table missing, skipping");
            continue;
        }
        let names: Vec<&str> = columns.iter().map(|(name, _)| *name).collect();
        let reads: Vec<&str> = columns.iter().map(|(_, read)| read.as_str()).collect();
        let n = if attached {
            let sql = format!(
                "INSERT INTO main.{ours} ({}) SELECT {} FROM legacy.\"{table}\" ORDER BY \"Id\"",
                names.join(", "),
                reads.join(", ")
            );
            tx.execute(&sql, []).map_err(anyhow::Error::from)
        } else {
            copy_rows(&tx, legacy, table, ours, &names, &reads.join(", "))
        }
        .with_context(|| format!("copying {table}"))?;
        counts.push((table, n));
    }
    tx.commit()?;
    Ok(counts)
}

/// Keep peak memory independent of the size of the library and avoid a
/// network round trip per track. Only fixed column and table names from
/// `music_copies` enter SQL. Each value travels as a bound parameter.
fn copy_rows(
    tx: &Transaction,
    legacy: &Legacy,
    table: &'static str,
    ours: &str,
    names: &[&str],
    reads: &str,
) -> anyhow::Result<usize> {
    const BATCH: usize = 128;
    let width = names.len();
    let row = format!("({})", vec!["?"; width].join(", "));
    let insert = |n: usize| {
        format!(
            "INSERT INTO {ours} ({}) VALUES {}",
            names.join(", "),
            vec![row.as_str(); n].join(", ")
        )
    };
    let batch = insert(BATCH);
    let mut values = Vec::with_capacity(BATCH * width);
    let mut copied = 0;
    legacy.rows(table, reads, |r| {
        for i in 0..width {
            values.push(r.get::<rusqlite::types::Value>(i)?);
        }
        if values.len() == BATCH * width {
            copied += tx
                .prepare_cached(&batch)?
                .execute(params_from_iter(values.iter()))?;
            values.clear();
        }
        Ok(())
    })?;
    if !values.is_empty() {
        copied += tx.execute(&insert(values.len() / width), params_from_iter(values.iter()))?;
    }
    Ok(copied)
}

/// Lidarr's `ImportListMonitorType`, in declaration order.
fn monitor_type(v: i64) -> &'static str {
    match v {
        1 => "specificAlbum",
        2 => "entireArtist",
        _ => "none",
    }
}

/// Lidarr's `NewItemMonitorTypes`, in declaration order.
fn new_item_monitor_type(v: i64) -> &'static str {
    match v {
        1 => "none",
        2 => "new",
        _ => "all",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use unarr_core::Personality;

    /// The importer reads a database of the pinned Lidarr
    /// (`upstream/lidarr.pin`): a new pin with a higher migration level
    /// fails here until the mapping is checked against it.
    #[test]
    fn the_pinned_release_is_within_the_known_migrations() {
        let pinned = unarr_core::pin::LIDARR.migration;
        assert!(
            (MIN_MIGRATION..=MAX_KNOWN_MIGRATION).contains(&pinned),
            "{pinned}"
        );
    }

    /// A directory of its own for one test, emptied first.
    fn scratch(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("unarr-import-lidarr-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// A database with the schema the pinned Lidarr creates
    /// (`tests/fixtures/lidarr/schema-81.sql`) and a small library.
    fn legacy(dir: &Path) -> std::path::PathBuf {
        let path = dir.join("lidarr.db");
        let conn = rusqlite::Connection::open(&path).unwrap();
        let schema = std::fs::read_to_string(
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/lidarr/schema-81.sql"),
        )
        .unwrap();
        conn.execute_batch(&schema).unwrap();
        conn.execute_batch(
            r#"
            INSERT INTO VersionInfo (Version, AppliedOn, Description) VALUES (81, '2026-12-06T10:00:00', 'test');
            INSERT INTO MetadataProfiles (Id, Name, PrimaryAlbumTypes, SecondaryAlbumTypes, ReleaseStatuses)
                VALUES (1, 'Standard', '[]', '[]', '[]');
            INSERT INTO QualityProfiles (Id, Name, Cutoff, Items, UpgradeAllowed) VALUES (1, 'Lossless', 7, '[]', 1);
            INSERT INTO RootFolders (Id, Path, Name, DefaultMetadataProfileId, DefaultQualityProfileId,
                DefaultMonitorOption, DefaultTags, DefaultNewItemMonitorOption) VALUES (1, '/music', 'Music', 1, 1, 0, '[2]', 2);
            INSERT INTO DelayProfiles (Id, "Order", Tags, Name, Items) VALUES (1, 2147483647, '[]', 'Default',
                '[{"name": "Usenet", "protocol": "UsenetDownloadProtocol", "allowed": true, "delay": 0}]');
            INSERT INTO ArtistMetadata (Id, ForeignArtistId, Name, Status, Images) VALUES (1, 'a1', 'Ane Brun', 0, '[]');
            INSERT INTO ArtistMetadata (Id, ForeignArtistId, Name, Status, Images) VALUES (2, 'a2', 'A Guest', 0, '[]');
            INSERT INTO Artists (Id, CleanName, Path, Monitored, QualityProfileId, Tags, Added, MetadataProfileId,
                ArtistMetadataId, MonitorNewItems) VALUES (1, 'anebrun', '/music/Ane Brun', 1, 1, '[]',
                '2026-03-28 09:00:00Z', 1, 1, 0);
            INSERT INTO Albums (Id, ForeignAlbumId, Title, CleanTitle, Images, Monitored, ReleaseDate, AlbumType,
                ArtistMetadataId, AnyReleaseOk, OldForeignAlbumIds) VALUES (1, 'b1', 'Album', 'album', '[]', 1,
                '2011-05-01 00:00:00Z', 'Album', 1, 1, '[]');
            INSERT INTO AlbumReleases (Id, ForeignReleaseId, AlbumId, Title, Status, Duration, Media, TrackCount,
                Monitored, OldForeignReleaseIds) VALUES (1, 'r1', 1, 'Album', 'Official', 480000,
                '[{"number": 1, "name": "", "format": "CD"}]', 2, 1, '[]');
            INSERT INTO Tracks (Id, ForeignTrackId, Title, Explicit, TrackFileId, Duration, MediumNumber,
                AbsoluteTrackNumber, TrackNumber, ForeignRecordingId, AlbumReleaseId, ArtistMetadataId)
                VALUES (1, 't1', 'One', 0, 1, 240000, 1, 1, '1', 'rec1', 1, 1),
                       (2, 't2', 'Two', 0, 0, 240000, 1, 2, '2', 'rec2', 1, 2);
            INSERT INTO TrackFiles (Id, AlbumId, Quality, Size, DateAdded, Modified, Path)
                VALUES (1, 1, '{"quality": 6}', 1000, '2026-03-28 10:00:00.1234567Z', '2026-03-28 10:00:00Z',
                '/music/Ane Brun/Album/01.flac');
            INSERT INTO History (SourceTitle, Date, Quality, Data, EventType, ArtistId, AlbumId, TrackId)
                VALUES ('Ane Brun - Album', '2026-03-28 09:30:00.5Z', '{"quality": 6}', '{}', 1, 1, 1, 0);
            INSERT INTO NamingConfig (ReplaceIllegalCharacters, ArtistFolderFormat, RenameTracks,
                StandardTrackFormat, MultiDiscTrackFormat, ColonReplacementFormat) VALUES (1, '{Artist Name}', 1, 'a', 'b', 4);
            INSERT INTO Indexers (Id, Name, Implementation, Settings, ConfigContract, EnableRss, EnableAutomaticSearch,
                EnableInteractiveSearch, Priority, DownloadClientId, Tags) VALUES (3, 'Newznab 3', 'Newznab',
                '{"baseUrl": "http://newznab.invalid/"}', 'NewznabSettings', 1, 1, 1, 25, 0, '[]');
            INSERT INTO Notifications (Id, Name, OnGrab, Settings, Implementation, ConfigContract, Tags, OnRename,
                OnReleaseImport, OnHealthIssue, IncludeHealthWarnings, OnDownloadFailure, OnImportFailure, OnTrackRetag)
                VALUES (1, 'Discord 1', 1, '{}', 'Discord', 'DiscordSettings', '[]', 0, 1, 0, 0, 0, 0, 0);
            INSERT INTO Commands (Name, Body, Priority, Status, QueuedAt, Trigger) VALUES ('X', '{}', 0, 0, '2026-01-01', 0);
            UPDATE sqlite_sequence SET seq = 7 WHERE name = 'Artists';
            "#,
        )
        .unwrap();
        path
    }

    #[test]
    fn a_database_of_the_pinned_lidarr_is_imported() {
        let dir = scratch("import");
        let path = legacy(&dir);
        let db = Db::open_in_memory_for(Personality::Lidarr).unwrap();
        let report = import(&path, &db).unwrap();
        assert_eq!(report.migration_version, 81);
        for (table, rows) in [
            ("Artists", 1),
            ("ArtistMetadata", 2),
            ("Albums", 1),
            ("AlbumReleases", 1),
            ("Tracks", 2),
            ("TrackFiles", 1),
            ("History", 1),
            ("Indexers", 1),
            ("Notifications", 1),
            ("NamingConfig", 1),
        ] {
            assert_eq!(report.counts.get(table).copied(), Some(rows), "{table}");
        }
        assert!(report.skipped.is_empty(), "{:?}", report.skipped);
        assert!(
            report.notes.iter().any(|n| n.starts_with("Commands: 1 rows")),
            "{:?}",
            report.notes
        );
        let (added, date, file_added, root, delay, next) = db
            .call_blocking(|c| {
                Ok((
                    c.query_row("SELECT added FROM artists", [], |r| r.get::<_, String>(0))?,
                    c.query_row("SELECT date FROM history", [], |r| r.get::<_, String>(0))?,
                    c.query_row("SELECT date_added FROM track_files", [], |r| r.get::<_, String>(0))?,
                    c.query_row(
                        "SELECT name || ' ' || default_new_item_monitor_option || ' ' || default_tags FROM root_folders",
                        [],
                        |r| r.get::<_, String>(0),
                    )?,
                    c.query_row("SELECT name FROM delay_profiles", [], |r| r.get::<_, String>(0))?,
                    store::sequence::next_id(c, "artists")?,
                ))
            })
            .unwrap();
        assert_eq!(added, "2026-03-28T09:00:00Z");
        assert_eq!(date, "2026-03-28T09:30:00.5Z");
        assert_eq!(file_added, "2026-03-28T10:00:00.1234567Z");
        assert_eq!(root, "Music 2 [2]");
        assert_eq!(delay, "Default");
        assert_eq!(next, 8, "the original's sequence goes on");
        // A second import into the same database is refused.
        assert!(import(&path, &db).is_err());
    }

    #[test]
    fn streaming_music_rolls_back_whole_batches_and_copies_the_tail() {
        let path = legacy(&scratch("stream"));
        rusqlite::Connection::open(&path)
            .unwrap()
            .execute_batch(
                "WITH RECURSIVE new_ids(id) AS (
                     VALUES (3) UNION ALL SELECT id + 1 FROM new_ids WHERE id < 259
                 )
                 INSERT INTO Tracks (Id, ForeignTrackId, Explicit, Duration, MediumNumber,
                     AbsoluteTrackNumber, ForeignRecordingId, AlbumReleaseId, ArtistMetadataId)
                 SELECT id, 't' || id, 0, 120000, 1, id, 'rec' || id, 1, 1 FROM new_ids",
            )
            .unwrap();
        let source = Legacy::open(&path).unwrap();
        let db = Db::open_in_memory_for(Personality::Lidarr).unwrap();
        db.call_blocking(move |conn| {
            // Force a conflict in the last partial batch. Even the first
            // two full batches must roll back before a retry can succeed.
            let result = copy_all(conn, &source, false, |tx| {
                tx.execute(
                    "INSERT INTO tracks (id, foreign_track_id, foreign_recording_id,
                         album_release_id, artist_metadata_id) VALUES (259, 'duplicate', 'x', 1, 1)",
                    [],
                )?;
                Ok(())
            });
            assert!(result.unwrap_err().to_string().contains("copying Tracks"));
            let counts = copy_all(conn, &source, false, |_| Ok(()))?;
            assert!(counts.contains(&("Tracks", 259)));
            let tail: i64 = conn.query_row(
                "SELECT COUNT(*) FROM tracks WHERE foreign_track_id = 't259'
                    AND title IS NULL AND track_file_id = 0",
                [],
                |r| r.get(0),
            )?;
            assert_eq!(tail, 1);
            Ok(())
        })
        .unwrap();
    }

    #[test]
    fn an_older_lidarr_is_refused() {
        let dir = scratch("older");
        let path = legacy(&dir);
        rusqlite::Connection::open(&path)
            .unwrap()
            .execute("UPDATE VersionInfo SET Version = 70", [])
            .unwrap();
        let db = Db::open_in_memory_for(Personality::Lidarr).unwrap();
        let err = import(&path, &db).unwrap_err().to_string();
        assert!(err.contains("older than 81"), "{err}");
    }
}
