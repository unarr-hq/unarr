//! Backups in the originals' layout: a zip of the database, `config.xml` and
//! an `INFO` note under `<backup folder>/{scheduled,manual,update}/`.
//!
//! Unarr's own zips hold its own database; a zip the original wrote holds
//! the original's. Both restore: the files are staged in
//! `<app data>/restore/` and the next start takes them from there, an
//! original's database through the importer (the originals stage theirs the
//! same way, as `<app>.restore`).

use std::io::{Read, Write};
use std::path::{Path, PathBuf};

use anyhow::Context;
use chrono::{DateTime, Utc};
use rusqlite::Connection;

use crate::commands::BackupType;
use crate::db::Db;
use crate::Personality;

/// Folder under the app data a restore waits in for the next start.
pub const RESTORE_DIR: &str = "restore";

/// What a backup needs to know about the installation.
#[derive(Debug, Clone)]
pub struct BackupContext {
    pub personality: Personality,
    /// Directory holding Unarr's database and `config.xml`.
    pub app_data: PathBuf,
    /// Unarr's version, for the file name and the `INFO` note.
    pub version: String,
}

/// One zip in the backup folder.
#[derive(Debug, Clone, PartialEq)]
pub struct BackupFile {
    pub id: i64,
    pub name: String,
    pub kind: BackupType,
    pub size: u64,
    pub time: DateTime<Utc>,
    pub path: PathBuf,
}

impl BackupType {
    pub const ALL: [BackupType; 3] = [BackupType::Scheduled, BackupType::Manual, BackupType::Update];

    /// The folder and the API's name for the type.
    pub fn as_str(self) -> &'static str {
        match self {
            BackupType::Scheduled => "scheduled",
            BackupType::Manual => "manual",
            BackupType::Update => "update",
        }
    }

    /// The enum member's name, as the originals hash it into the id.
    fn member(self) -> &'static str {
        match self {
            BackupType::Scheduled => "Scheduled",
            BackupType::Manual => "Manual",
            BackupType::Update => "Update",
        }
    }
}

/// `HashConverter.GetHashInt31("backup-{type}-{name}")`.
pub fn backup_id(kind: BackupType, name: &str) -> i64 {
    let digest = ring::digest::digest(
        &ring::digest::SHA1_FOR_LEGACY_USE_ONLY,
        format!("backup-{}-{name}", kind.member()).as_bytes(),
    );
    let d = digest.as_ref();
    i64::from(u32::from_le_bytes([d[0], d[1], d[2], d[3]]) & 0x7fff_ffff)
}

/// `<app>_backup_v<version>_<stamp>.zip` as the originals name theirs, or
/// Unarr's own with `unarr_` in front.
fn is_backup_name(personality: Personality, name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    let rest = lower.strip_prefix("unarr_").unwrap_or(&lower);
    let app = personality.app_name().to_ascii_lowercase();
    let Some(rest) = rest
        .strip_prefix(app.as_str())
        .and_then(|r| r.strip_prefix("_backup_"))
        .and_then(|r| r.strip_suffix(".zip"))
    else {
        return false;
    };
    let stamp = match rest.strip_prefix('v') {
        // `v4.0.20.3014_2026.11.09_22.54.12`
        Some(versioned) => match versioned.split_once('_') {
            Some((version, stamp)) if version.chars().all(|c| c.is_ascii_digit() || c == '.') => stamp,
            _ => return false,
        },
        None => rest,
    };
    !stamp.is_empty() && stamp.chars().all(|c| c.is_ascii_digit() || c == '.' || c == '_')
}

/// The `BackupFolder` setting: under the app data unless absolute.
pub fn backup_root(ctx: &BackupContext, backup_folder: Option<&str>) -> PathBuf {
    let folder = backup_folder
        .filter(|f| !f.trim().is_empty())
        .unwrap_or("Backups");
    let path = Path::new(folder);
    if path.is_absolute() {
        path.to_path_buf()
    } else {
        ctx.app_data.join(path)
    }
}

/// The backup folder as configured.
pub async fn configured_root(db: &Db, ctx: &BackupContext) -> anyhow::Result<PathBuf> {
    let folder = db
        .call(|conn| crate::store::config::config(conn, "BackupFolder"))
        .await?;
    Ok(backup_root(ctx, folder.as_deref()))
}

/// Every backup under `root`, newest first.
pub fn list(ctx: &BackupContext, root: &Path) -> Vec<BackupFile> {
    let mut found = Vec::new();
    for kind in BackupType::ALL {
        let Ok(entries) = std::fs::read_dir(root.join(kind.as_str())) else {
            continue;
        };
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            let Ok(meta) = entry.metadata() else { continue };
            if !meta.is_file() || !is_backup_name(ctx.personality, &name) {
                continue;
            }
            let time = meta
                .modified()
                .map(DateTime::<Utc>::from)
                .unwrap_or(DateTime::UNIX_EPOCH);
            found.push(BackupFile {
                id: backup_id(kind, &name),
                kind,
                size: meta.len(),
                time,
                path: entry.path(),
                name,
            });
        }
    }
    found.sort_by(|a, b| b.time.cmp(&a.time).then_with(|| b.name.cmp(&a.name)));
    found
}

/// `BackupService.Backup`: snapshot the database, zip it with `config.xml`
/// and the `INFO` note, then drop the backups of this type older than the
/// retention, unless it is one made by hand.
pub async fn create(
    db: &Db,
    ctx: &BackupContext,
    kind: BackupType,
    now: DateTime<Utc>,
) -> anyhow::Result<PathBuf> {
    let settings = db.call(|conn| settings(conn)).await?;
    let temp = scratch_dir(ctx)?;
    let copy = temp.join(ctx.personality.db_file());
    let target = copy.clone();
    let written = db
        .call(move |conn| snapshot(conn, &target))
        .await
        .and_then(|()| write(ctx, kind, now, &settings, &copy));
    let _ = std::fs::remove_dir_all(&temp);
    written
}

/// The backup the originals make before they install an update, here before
/// the first migration of a database an older version wrote: on the
/// connection about to migrate it, so that a write-ahead log left by a hard
/// stop is in it. It carries the version that wrote the database, the one to
/// go back to. As there, no backup means no update.
pub fn before_migration(conn: &Connection, ctx: &BackupContext, now: DateTime<Utc>) -> anyhow::Result<()> {
    let settings = settings(conn)?;
    let folder = backup_root(ctx, settings.folder.as_deref()).join(BackupType::Update.as_str());
    // Nothing else runs yet: what a start cut short left goes.
    remove_leftovers(&ctx.app_data, SCRATCH_PREFIX);
    remove_leftovers(&folder, &format!(".{}", name_prefix(ctx.personality)));
    let made = (|| {
        let ctx = BackupContext {
            version: crate::store::update_history::last_installed(conn)?
                .unwrap_or_else(|| ctx.version.clone()),
            ..ctx.clone()
        };
        let temp = scratch_dir(&ctx)?;
        let copy = temp.join(ctx.personality.db_file());
        let written =
            snapshot(conn, &copy).and_then(|()| write(&ctx, BackupType::Update, now, &settings, &copy));
        let _ = std::fs::remove_dir_all(&temp);
        written
    })()
    .with_context(|| {
        format!(
            "this version has to update the database, and the backup to make first failed, so nothing was \
             changed. Make room on the disk, or let Unarr write in {}, and start it again; or start the \
             previous version",
            folder.display()
        )
    })?;
    tracing::info!(backup = %made.display(), "backed up the database before updating it");
    Ok(())
}

fn remove_leftovers(dir: &Path, prefix: &str) {
    for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        if entry.file_name().to_string_lossy().starts_with(prefix) {
            let path = entry.path();
            let _ = std::fs::remove_dir_all(&path).or_else(|_| std::fs::remove_file(&path));
        }
    }
}

struct BackupSettings {
    folder: Option<String>,
    retention_days: i64,
}

fn settings(conn: &Connection) -> anyhow::Result<BackupSettings> {
    let retention = crate::store::config::config(conn, "BackupRetention")?;
    Ok(BackupSettings {
        folder: crate::store::config::config(conn, "BackupFolder")?,
        retention_days: retention.and_then(|v| v.parse().ok()).unwrap_or(28),
    })
}

/// A consistent copy of the live database, whatever is being written.
fn snapshot(conn: &Connection, target: &Path) -> anyhow::Result<()> {
    conn.execute("VACUUM INTO ?1", [target.to_string_lossy()])?;
    forget_session_key(target)
}

fn name_prefix(personality: Personality) -> String {
    format!("unarr_{}_backup_", personality.app_name().to_ascii_lowercase())
}

/// Zip the copy of the database, and clean up after it.
fn write(
    ctx: &BackupContext,
    kind: BackupType,
    now: DateTime<Utc>,
    settings: &BackupSettings,
    copy: &Path,
) -> anyhow::Result<PathBuf> {
    let root = backup_root(ctx, settings.folder.as_deref());
    let folder = root.join(kind.as_str());
    std::fs::create_dir_all(&folder).with_context(|| format!("creating {}", folder.display()))?;

    let local = now.with_timezone(&chrono::Local);
    let name = format!(
        "{}v{}_{}.zip",
        name_prefix(ctx.personality),
        ctx.version,
        local.format("%Y.%m.%d_%H.%M.%S")
    );
    let target = folder.join(&name);
    let db_file = ctx.personality.db_file();
    let info = format!("v{}\n{}\n", ctx.version, local.format("%Y-%m-%d %H:%M:%S"));
    let config = ctx.app_data.join("config.xml");
    let partial = folder.join(format!(".{name}.partial"));
    let same = create_file(ctx, &partial)
        .and_then(|file| write_zip(file, copy, db_file, &config, &info))
        .and_then(|()| {
            // A start that fails after its backup is tried again, with the
            // same database: the backup it has made is enough.
            let same = (kind == BackupType::Update)
                .then(|| same_database(ctx, &root, &partial))
                .flatten();
            if same.is_none() {
                std::fs::rename(&partial, &target)?;
            }
            Ok(same)
        })
        .with_context(|| format!("writing {}", target.display()));
    // Gone already when it became the backup.
    let _ = std::fs::remove_file(&partial);
    if let Some(same) = same? {
        return Ok(same);
    }

    // `CleanupOldBackups`, which leaves the ones made by hand.
    let cutoff = now
        .checked_sub_signed(chrono::Duration::days(settings.retention_days))
        .filter(|_| kind != BackupType::Manual);
    if let Some(cutoff) = cutoff {
        for old in list(ctx, &root) {
            if old.kind == kind && old.time < cutoff && old.path != target {
                match std::fs::remove_file(&old.path) {
                    Ok(()) => tracing::debug!(path = %old.path.display(), "removed an old backup"),
                    Err(e) => {
                        tracing::warn!(path = %old.path.display(), error = %e, "could not remove an old backup")
                    }
                }
            }
        }
    }
    Ok(target)
}

/// The backup made before an update that holds the same database as `zip`,
/// by the size and the checksum the archives keep.
fn same_database(ctx: &BackupContext, root: &Path, zip: &Path) -> Option<PathBuf> {
    let database = |path: &Path| {
        let mut archive = zip::ZipArchive::new(std::fs::File::open(path).ok()?).ok()?;
        let entry = archive.by_name(ctx.personality.db_file()).ok()?;
        Some((entry.size(), entry.crc32()))
    };
    let new = database(zip)?;
    list(ctx, root)
        .into_iter()
        .find(|b| b.kind == BackupType::Update && database(&b.path) == Some(new))
        .map(|b| b.path)
}

/// Who may open what is made of the settings and the database (a backup, the
/// files of a restore): whoever may read both. The mode of a folder; a file
/// has no execute bit.
#[cfg(unix)]
fn shared_mode(ctx: &BackupContext) -> u32 {
    use std::os::unix::fs::PermissionsExt;
    let mut mode = 0o777;
    for source in ["config.xml", ctx.personality.db_file()] {
        if let Ok(meta) = std::fs::metadata(ctx.app_data.join(source)) {
            for (read, all) in [(0o040, 0o070), (0o004, 0o007)] {
                if meta.permissions().mode() & read == 0 {
                    mode &= !all;
                }
            }
        }
    }
    mode
}

/// A new file for a copy of the settings or the database.
pub fn create_file(ctx: &BackupContext, path: &Path) -> anyhow::Result<std::fs::File> {
    // One left there would keep its mode.
    let _ = std::fs::remove_file(path);
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, shared_mode(ctx) & 0o666);
    #[cfg(not(unix))]
    let _ = ctx;
    options
        .open(path)
        .with_context(|| format!("creating {}", path.display()))
}

/// The same for a folder; one already there is emptied.
fn create_dir(ctx: &BackupContext, path: &Path) -> anyhow::Result<()> {
    let _ = std::fs::remove_dir_all(path);
    let mut builder = std::fs::DirBuilder::new();
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, shared_mode(ctx));
    #[cfg(not(unix))]
    let _ = ctx;
    builder
        .create(path)
        .with_context(|| format!("creating {}", path.display()))
}

/// Take the key of the session cookies out of a copy of the database: it
/// stays with the installation, as the originals' does.
fn forget_session_key(db: &Path) -> anyhow::Result<()> {
    let conn = Connection::open(db)?;
    // The bytes too, not the row alone.
    conn.pragma_update(None, "secure_delete", "ON")?;
    crate::store::config::delete_meta(&conn, crate::store::config::SESSION_SECRET)?;
    conn.close().map_err(|(_, e)| e)?;
    Ok(())
}

const SCRATCH_PREFIX: &str = ".backup-tmp-";

fn scratch_dir(ctx: &BackupContext) -> anyhow::Result<PathBuf> {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let dir = ctx
        .app_data
        .join(format!("{SCRATCH_PREFIX}{}-{n}", std::process::id()));
    create_dir(ctx, &dir)?;
    Ok(dir)
}

fn write_zip(
    target: std::fs::File,
    db: &Path,
    db_name: &str,
    config: &Path,
    info: &str,
) -> anyhow::Result<()> {
    let options =
        zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
    let mut zip = zip::ZipWriter::new(target);
    if config.is_file() {
        zip.start_file("config.xml", options)?;
        std::io::copy(&mut std::fs::File::open(config)?, &mut zip)?;
    }
    zip.start_file(db_name, options.large_file(true))?;
    std::io::copy(&mut std::fs::File::open(db)?, &mut zip)?;
    zip.start_file("INFO", options)?;
    zip.write_all(info.as_bytes())?;
    zip.finish()?.sync_all()?;
    Ok(())
}

/// Whose database a staged restore holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RestoreSource {
    /// Unarr's own: it replaces the database as it is.
    Unarr,
    /// The original application's: it goes through the importer.
    Original,
}

/// `BackupService.Restore`: take the database and `config.xml` out of the
/// zip into the restore folder, for the next start to apply. Only those two
/// entries are ever read from the archive, by name.
pub fn stage_restore(ctx: &BackupContext, zip_path: &Path) -> anyhow::Result<RestoreSource> {
    let mut archive = zip::ZipArchive::new(std::fs::File::open(zip_path)?)
        .with_context(|| format!("{} is not a zip archive", zip_path.display()))?;
    let (db_name, source) = if archive.by_name(ctx.personality.db_file()).is_ok() {
        (ctx.personality.db_file(), RestoreSource::Unarr)
    } else if archive.by_name(ctx.personality.legacy_db_file()).is_ok() {
        (ctx.personality.legacy_db_file(), RestoreSource::Original)
    } else {
        anyhow::bail!(
            "the backup holds neither {} nor {}",
            ctx.personality.db_file(),
            ctx.personality.legacy_db_file()
        );
    };

    let staging = ctx.app_data.join(format!("{RESTORE_DIR}.partial"));
    create_dir(ctx, &staging)?;
    let staged = (|| {
        extract(&mut archive, db_name, create_file(ctx, &staging.join(db_name))?)?;
        if archive.by_name("config.xml").is_ok() {
            extract(
                &mut archive,
                "config.xml",
                create_file(ctx, &staging.join("config.xml"))?,
            )?;
        }
        check_database(ctx.personality, &staging.join(db_name), source)?;
        if source == RestoreSource::Unarr {
            // One made by an earlier version may hold it.
            forget_session_key(&staging.join(db_name))?;
        }
        let dir = ctx.app_data.join(RESTORE_DIR);
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::rename(&staging, &dir)?;
        Ok(())
    })();
    if staged.is_err() {
        let _ = std::fs::remove_dir_all(&staging);
    }
    staged.map(|()| source)
}

fn extract<R: Read + std::io::Seek>(
    archive: &mut zip::ZipArchive<R>,
    name: &str,
    mut out: std::fs::File,
) -> anyhow::Result<()> {
    let mut entry = archive.by_name(name)?;
    std::io::copy(&mut entry, &mut out)?;
    out.sync_all()?;
    Ok(())
}

/// A file that is not the database it claims to be must not reach the next
/// start, which would have nothing to open; nor one of Unarr's own that a
/// newer version made, which this one does not open.
fn check_database(personality: Personality, path: &Path, source: RestoreSource) -> anyhow::Result<()> {
    let table = match source {
        RestoreSource::Unarr => "meta",
        RestoreSource::Original => "VersionInfo",
    };
    let conn = Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    let found: i64 = conn
        .query_row(
            "SELECT count(*) FROM sqlite_master WHERE type = 'table' AND name = ?1",
            [table],
            |r| r.get(0),
        )
        .context("the database in the backup cannot be read")?;
    anyhow::ensure!(found == 1, "the database in the backup has no {table} table");
    if source == RestoreSource::Unarr {
        let made: i64 = conn.pragma_query_value(None, "user_version", |r| r.get(0))?;
        let known = crate::db::schema_version(personality);
        anyhow::ensure!(
            made <= known,
            "the backup was made by a newer version of Unarr (database version {made}, this one knows {known}): \
             update Unarr, then restore it"
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ctx(dir: &Path) -> BackupContext {
        BackupContext {
            personality: Personality::Sonarr,
            app_data: dir.to_path_buf(),
            version: "0.0.1".into(),
        }
    }

    fn temp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("unarr_backup_test_{name}_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// The id the real Sonarr gave this file.
    #[test]
    fn id_is_the_originals_hash() {
        assert_eq!(
            backup_id(
                BackupType::Manual,
                "sonarr_backup_v4.0.20.3014_2026.11.09_22.54.12.zip"
            ),
            695_069_839
        );
    }

    #[test]
    fn names_of_both_applications_are_recognised() {
        let p = Personality::Sonarr;
        assert!(is_backup_name(
            p,
            "sonarr_backup_v4.0.20.3014_2026.11.09_22.54.12.zip"
        ));
        assert!(is_backup_name(p, "sonarr_backup_2026.11.09_22.54.12.zip"));
        assert!(is_backup_name(
            p,
            "unarr_sonarr_backup_v0.0.1_2026.11.09_22.54.12.zip"
        ));
        assert!(!is_backup_name(p, "radarr_backup_v5.0_2026.11.09_22.54.12.zip"));
        assert!(!is_backup_name(p, "sonarr_backup_v4_notes.zip"));
        assert!(!is_backup_name(
            p,
            "sonarr_backup_v4.0.20.3014_2026.11.09_22.54.12.zip.partial"
        ));
    }

    /// The retention is for the backups the schedule makes.
    #[tokio::test]
    async fn a_backup_made_by_hand_is_never_cleaned_up() {
        let dir = temp("by-hand");
        let db = Db::open_in_memory().unwrap();
        let ctx = ctx(&dir);
        let now = Utc::now();
        for (kind, kept) in [(BackupType::Manual, true), (BackupType::Scheduled, false)] {
            let folder = dir.join("Backups").join(kind.as_str());
            std::fs::create_dir_all(&folder).unwrap();
            let old = folder.join("sonarr_backup_v4.0.20.3014_2020.01.01_00.00.00.zip");
            std::fs::write(&old, "x").unwrap();
            crate::mediafiles::transfer::set_last_write_time(&old, now - chrono::Duration::days(400));
            create(&db, &ctx, kind, now).await.unwrap();
            assert_eq!(old.exists(), kept, "{}", kind.as_str());
        }
        let _ = std::fs::remove_dir_all(dir);
    }

    #[tokio::test]
    async fn backup_round_trips_through_the_restore_folder() {
        let dir = temp("roundtrip");
        std::fs::write(dir.join("config.xml"), "<Config><Port>8989</Port></Config>").unwrap();
        let db = Db::open_in_memory().unwrap();
        db.call_blocking(|conn| crate::store::config::set_meta(conn, "probe", "kept"))
            .unwrap();
        let ctx = ctx(&dir);
        let now = Utc::now();

        let zip = create(&db, &ctx, BackupType::Manual, now).await.unwrap();
        assert!(zip.starts_with(dir.join("Backups/manual")), "{}", zip.display());
        let listed = list(&ctx, &dir.join("Backups"));
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].kind, BackupType::Manual);
        assert_eq!(listed[0].id, backup_id(BackupType::Manual, &listed[0].name));
        // Nothing of the snapshot is left behind.
        let leftovers: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|n| n.starts_with(".backup-tmp"))
            .collect();
        assert!(leftovers.is_empty(), "{leftovers:?}");

        assert_eq!(stage_restore(&ctx, &zip).unwrap(), RestoreSource::Unarr);
        let restored = dir.join(RESTORE_DIR);
        assert!(restored.join("config.xml").is_file());
        let conn = rusqlite::Connection::open(restored.join("unarr-sonarr.db")).unwrap();
        assert_eq!(
            crate::store::config::meta(&conn, "probe").unwrap().as_deref(),
            Some("kept")
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn old_backups_of_the_same_type_are_removed() {
        let dir = temp("retention");
        let db = Db::open_in_memory().unwrap();
        db.call_blocking(|conn| crate::store::config::set_config(conn, "BackupRetention", "7"))
            .unwrap();
        let ctx = ctx(&dir);
        let now = Utc::now();
        let stale = |kind: &str| {
            let folder = dir.join("Backups").join(kind);
            std::fs::create_dir_all(&folder).unwrap();
            let path = folder.join("sonarr_backup_v4.0.20.3014_2020.01.01_00.00.00.zip");
            let file = std::fs::File::create(&path).unwrap();
            file.set_modified((now - chrono::Duration::days(8)).into())
                .unwrap();
            path
        };
        let (scheduled, manual) = (stale("scheduled"), stale("manual"));

        create(&db, &ctx, BackupType::Scheduled, now).await.unwrap();
        assert!(!scheduled.exists(), "past the retention");
        assert!(manual.exists(), "another type is left alone");
        assert_eq!(list(&ctx, &dir.join("Backups")).len(), 2);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The files of a zip, by name.
    fn unzipped(path: &Path) -> std::collections::HashMap<String, Vec<u8>> {
        let mut archive = zip::ZipArchive::new(std::fs::File::open(path).unwrap()).unwrap();
        (0..archive.len())
            .map(|i| {
                let mut entry = archive.by_index(i).unwrap();
                let mut bytes = Vec::new();
                entry.read_to_end(&mut bytes).unwrap();
                (entry.name().unwrap().into_owned(), bytes)
            })
            .collect()
    }

    /// The key of the sessions stays with the installation: not in a new
    /// backup, not taken from an older one that has it.
    #[tokio::test]
    async fn a_backup_leaves_the_session_key_out() {
        use crate::store::config::{meta, set_meta, SESSION_SECRET};
        let dir = temp("session-key");
        let key = "5e55104e5e55104e5e55104e5e55104e";
        let path = dir.join("unarr-sonarr.db");
        let db = Db::open(&path, Personality::Sonarr).unwrap();
        db.call_blocking(move |conn| set_meta(conn, SESSION_SECRET, key))
            .unwrap();
        let ctx = ctx(&dir);
        let made = create(&db, &ctx, BackupType::Manual, Utc::now()).await.unwrap();
        let copy = &unzipped(&made)["unarr-sonarr.db"];
        assert!(!copy.windows(key.len()).any(|w| w == key.as_bytes()));
        let kept = db.call_blocking(|conn| meta(conn, SESSION_SECRET)).unwrap();
        assert_eq!(kept.as_deref(), Some(key), "the installation keeps its own");
        db.close();

        let older = dir.join("unarr_sonarr_backup_v0.5.3_2026.12.29_00.00.00.zip");
        write_zip(
            std::fs::File::create(&older).unwrap(),
            &path,
            "unarr-sonarr.db",
            &dir.join("config.xml"),
            "",
        )
        .unwrap();
        assert!(stage_restore(&ctx, &older).is_ok());
        let staged = rusqlite::Connection::open(dir.join(RESTORE_DIR).join("unarr-sonarr.db")).unwrap();
        assert_eq!(meta(&staged, SESSION_SECRET).unwrap(), None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn a_backup_of_a_newer_version_is_refused() {
        let dir = temp("newer");
        let ctx = ctx(&dir);
        let known = crate::db::schema_version(ctx.personality);
        for (version, accepted) in [(known, true), (known + 1, false)] {
            let db = Db::open_in_memory().unwrap();
            db.call_blocking(move |conn| Ok(conn.pragma_update(None, "user_version", version)?))
                .unwrap();
            let zip = create(&db, &ctx, BackupType::Manual, Utc::now()).await.unwrap();
            let staged = stage_restore(&ctx, &zip);
            assert_eq!(staged.is_ok(), accepted, "{version}: {staged:?}");
            assert_eq!(dir.join(RESTORE_DIR).exists(), accepted, "{version}");
            let _ = std::fs::remove_dir_all(dir.join(RESTORE_DIR));
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Who may not read the settings or the database may not read a copy.
    #[cfg(unix)]
    #[tokio::test]
    async fn copies_are_as_private_as_their_sources() {
        use std::os::unix::fs::PermissionsExt;
        let dir = temp("modes");
        let db = Db::open_in_memory().unwrap();
        let ctx = ctx(&dir);
        let config = dir.join("config.xml");
        std::fs::write(&config, "<Config />").unwrap();
        let mode = |path: &Path| std::fs::metadata(path).unwrap().permissions().mode() & 0o777;
        for (source, hidden) in [(0o600, 0o077), (0o640, 0o007)] {
            std::fs::set_permissions(&config, std::fs::Permissions::from_mode(source)).unwrap();
            let zip = create(&db, &ctx, BackupType::Manual, Utc::now()).await.unwrap();
            stage_restore(&ctx, &zip).unwrap();
            let staged = dir.join(RESTORE_DIR);
            let scratch = scratch_dir(&ctx).unwrap();
            for path in [
                &zip,
                &staged,
                &staged.join("config.xml"),
                &staged.join("unarr-sonarr.db"),
                &scratch,
            ] {
                assert_eq!(mode(path) & hidden, 0, "{source:o}: {}", path.display());
            }
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_zip_without_a_database_is_refused() {
        let dir = temp("refused");
        let ctx = ctx(&dir);
        let path = dir.join("sonarr_backup_v4.0.20.3014_2026.11.09_22.54.12.zip");
        let mut zip = zip::ZipWriter::new(std::fs::File::create(&path).unwrap());
        let options = zip::write::SimpleFileOptions::default();
        zip.start_file("../../evil.db", options).unwrap();
        zip.write_all(b"x").unwrap();
        zip.finish().unwrap();
        assert!(stage_restore(&ctx, &path).is_err());

        // A file by the right name that is no database.
        let mut zip = zip::ZipWriter::new(std::fs::File::create(&path).unwrap());
        zip.start_file("sonarr.db", options).unwrap();
        zip.write_all(b"not a database").unwrap();
        zip.finish().unwrap();
        assert!(stage_restore(&ctx, &path).is_err());
        assert!(!dir.join(RESTORE_DIR).exists());
        assert!(!dir.join("evil.db").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// An installation of the version that wrote Sonarr's schema 11, with
    /// a session's key; the connection leaves its write-ahead log behind, as
    /// a hard stop does.
    fn behind(dir: &Path) -> (PathBuf, Connection) {
        let path = dir.join("unarr-sonarr.db");
        let conn = Connection::open(&path).unwrap();
        crate::db::released::load(&conn, "sonarr-11");
        conn.pragma_update(None, "journal_mode", "WAL").unwrap();
        conn.pragma_update(None, "wal_autocheckpoint", 0).unwrap();
        crate::store::config::set_meta(&conn, crate::store::config::SESSION_SECRET, "key").unwrap();
        crate::store::config::set_meta(&conn, "probe", "in the log").unwrap();
        (path, conn)
    }

    fn open(path: &Path, ctx: &BackupContext) -> anyhow::Result<Db> {
        Db::open_with(path, ctx.personality, |conn| {
            before_migration(conn, ctx, Utc::now())
        })
    }

    fn level(conn: &Connection) -> i64 {
        conn.pragma_query_value(None, "user_version", |r| r.get(0))
            .unwrap()
    }

    #[test]
    fn a_database_behind_is_backed_up_before_it_is_migrated() {
        let dir = temp("behind");
        let (path, writer) = behind(&dir);
        let ctx = ctx(&dir);
        // What a start killed while it made the backup left.
        let update = dir.join("Backups/update");
        std::fs::create_dir_all(&update).unwrap();
        std::fs::create_dir_all(dir.join(".backup-tmp-1-0")).unwrap();
        std::fs::write(update.join(".unarr_sonarr_backup_v0.1.0_x.zip.partial"), "x").unwrap();

        let db = open(&path, &ctx).unwrap();
        let now = db.call_blocking(|conn| Ok(level(conn))).unwrap();
        assert_eq!(now, crate::db::schema_version(ctx.personality));
        assert_eq!(std::fs::read_dir(&update).unwrap().count(), 1);
        assert!(!dir.join(".backup-tmp-1-0").exists());

        let made = list(&ctx, &dir.join("Backups"));
        assert_eq!(made.len(), 1);
        assert_eq!(made[0].kind, BackupType::Update);
        // The version that wrote the database, not this one.
        assert!(
            made[0].name.starts_with("unarr_sonarr_backup_v0.1.0_"),
            "{}",
            made[0].name
        );
        let copy = dir.join("copy.db");
        std::fs::write(&copy, &unzipped(&made[0].path)["unarr-sonarr.db"]).unwrap();
        let copy = Connection::open(&copy).unwrap();
        assert_eq!(level(&copy), 11);
        let meta = |key| crate::store::config::meta(&copy, key).unwrap();
        assert_eq!(meta("probe").as_deref(), Some("in the log"));
        assert_eq!(meta(crate::store::config::SESSION_SECRET), None);
        assert_eq!(stage_restore(&ctx, &made[0].path).unwrap(), RestoreSource::Unarr);

        // Current by now: no other.
        db.close();
        drop(writer);
        open(&path, &ctx).unwrap().close();
        assert_eq!(list(&ctx, &dir.join("Backups")).len(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_new_database_is_not_backed_up() {
        let dir = temp("new");
        let ctx = ctx(&dir);
        open(&dir.join("unarr-sonarr.db"), &ctx).unwrap().close();
        assert!(!dir.join("Backups").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Starts that fail after the backup make no more of them, until the
    /// database is another one.
    #[test]
    fn the_same_database_is_backed_up_once() {
        let dir = temp("once");
        let (_, conn) = behind(&dir);
        let ctx = ctx(&dir);
        let backups = |hours| {
            before_migration(&conn, &ctx, Utc::now() + chrono::Duration::hours(hours)).unwrap();
            list(&ctx, &dir.join("Backups")).len()
        };
        assert_eq!([backups(0), backups(1)], [1, 1]);
        crate::store::config::set_meta(&conn, "probe", "changed").unwrap();
        assert_eq!(backups(2), 2);
        drop(conn);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn without_its_backup_a_database_is_not_migrated() {
        let dir = temp("no-backup");
        let (path, conn) = behind(&dir);
        // A file where the folder goes: nobody can write there.
        std::fs::write(dir.join("Backups"), "").unwrap();
        let error = format!("{:#}", open(&path, &ctx(&dir)).unwrap_err());
        assert!(error.contains("nothing was changed"), "{error}");
        assert!(error.contains("Backups"), "{error}");
        assert_eq!(level(&conn), 11);
        assert_eq!(
            crate::store::config::meta(&conn, "probe").unwrap().as_deref(),
            Some("in the log")
        );
        drop(conn);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
