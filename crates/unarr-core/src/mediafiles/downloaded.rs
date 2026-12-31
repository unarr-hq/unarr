//! `DownloadedEpisodesImportService`: a completed download's folder (or a
//! lone file, or a drop folder of them) turned into import decisions and
//! imported, the folder removed when only samples remain.

use std::path::Path;

use chrono::{DateTime, Utc};

use super::approve::{self, Imported};
use super::decide::{self, Environment, Probes};
use super::events::ImportEvent;
use super::local::{
    ImportDecision, ImportMode, ImportRejection, ImportResult, LocalEpisode, RejectionReason as R,
};
use super::sample::{self, DetectSampleResult};
use super::scan;
use crate::db::Db;
use crate::decision::lookup::StoreLookup;
use crate::decision::mapping;
use crate::downloadclients::download::may_delete_imported_folder;
use crate::downloadclients::DownloadClientItem;
use crate::extract::Trees;
use crate::model::Series;
use crate::parser;
use crate::parser::media_extensions::is_media_extension;
use crate::store;

/// `FileExtensions.ArchiveExtensions`.
pub const ARCHIVE_EXTENSIONS: &[&str] = &[
    ".7z", ".bz2", ".gz", ".r00", ".rar", ".tar.bz2", ".tar.gz", ".tar", ".tb2", ".tbz2", ".tgz", ".zip",
];
/// `FileExtensions.DangerousExtensions`.
pub const DANGEROUS_EXTENSIONS: &[&str] = &[".arj", ".lnk", ".lzh", ".ps1", ".scr", ".vbs", ".zipx"];
/// `FileExtensions.ExecutableExtensions`.
pub const EXECUTABLE_EXTENSIONS: &[&str] = &[".bat", ".cmd", ".exe", ".sh"];

fn has_extension(list: &[&str], path: &str) -> bool {
    let ext = super::extension(path);
    list.iter().any(|e| e.eq_ignore_ascii_case(ext))
}

fn rejection_result(path: Option<&str>, reason: R, message: &str) -> ImportResult {
    let local = path.map(|p| LocalEpisode {
        path: p.to_string(),
        ..Default::default()
    });
    ImportResult::failed(
        ImportDecision::rejected(local, ImportRejection::new(reason, message)),
        vec![message.to_string()],
    )
}

/// `ProcessRootFolder(directoryInfo)`: every subfolder, then every loose
/// video file, each on its own.
pub fn process_root_folder(db: &Db, env: &Environment, path: &str, now: DateTime<Utc>) -> Imported {
    let mut out = Imported::default();
    let mut folders = super::transfer::directories_under(Path::new(path));
    folders.sort();
    for folder in folders {
        let folder = folder.to_string_lossy().into_owned();
        merge(
            &mut out,
            process_folder(db, env, &folder, ImportMode::Auto, None, None, None, now),
        );
    }
    let files = scan::video_files(path, false)
        .inspect_err(|e| tracing::error!(error = %e, "Unable to read {path}"))
        .unwrap_or_default();
    for file in files {
        merge(
            &mut out,
            process_file(db, env, &file, ImportMode::Auto, None, None, None, now),
        );
    }
    out
}

fn merge(into: &mut Imported, from: Imported) {
    into.results.extend(from.results);
    into.events.extend(from.events);
}

/// `ProcessPath` for a download whose archives were extracted: the extracted
/// files and the loose ones together, as if they had been extracted into it.
#[allow(clippy::too_many_arguments)]
pub fn process_extracted(
    db: &Db,
    env: &Environment,
    trees: &Trees,
    series: &Series,
    item: Option<&DownloadClientItem>,
    tracked_flags: Option<i64>,
    now: DateTime<Utc>,
) -> Imported {
    tracing::debug!("Processing path: {} and {}", trees.download, trees.extracted);
    process_folder_with(
        db,
        env,
        &trees.download,
        ImportMode::Auto,
        Some(series),
        item,
        tracked_flags,
        Some(trees),
        now,
    )
}

/// `ProcessPath(path, importMode, series, downloadClientItem)`.
/// `tracked_flags` are the indexer flags of the release the download was
/// tracked with, when it has one.
#[allow(clippy::too_many_arguments)]
pub fn process_path(
    db: &Db,
    env: &Environment,
    path: &str,
    mode: ImportMode,
    series: Option<&Series>,
    item: Option<&DownloadClientItem>,
    tracked_flags: Option<i64>,
    now: DateTime<Utc>,
) -> Imported {
    tracing::debug!("Processing path: {path}");
    if Path::new(path).is_dir() {
        return process_folder(db, env, path, mode, series, item, tracked_flags, now);
    }
    if Path::new(path).is_file() {
        return process_file(db, env, path, mode, series, item, tracked_flags, now);
    }
    tracing::error!(
        "Import failed, path does not exist or is not accessible by Sonarr: {path}. Ensure the path exists and the user running Sonarr has the correct permissions to access this file/folder"
    );
    Imported::default()
}

/// `ShouldDeleteFolder(directoryInfo, series)`: only when every video file
/// is a sample and no sizeable archive is left.
pub fn should_delete_folder(folder: &str, series: &Series) -> bool {
    let files = match super::transfer::all_files_under(Path::new(folder)) {
        Ok(files) => files,
        Err(e) => {
            tracing::debug!(error = %e, "Unable to determine whether folder {folder} should be removed");
            return false;
        }
    };
    let (video_files, others): (Vec<String>, Vec<String>) = files
        .iter()
        .map(|f| f.to_string_lossy().into_owned())
        .partition(|f| is_media_extension(super::extension(f)));
    for video in &video_files {
        let Some(parsed) = parser::parse_title(super::file_name(video)) else {
            tracing::warn!("Unable to parse file on import: [{video}]");
            return false;
        };
        if sample::is_sample_file(series, video, parsed.is_possible_special_episode())
            != DetectSampleResult::Sample
        {
            tracing::warn!("Non-sample file detected: [{video}]");
            return false;
        }
    }
    if others.iter().any(|f| {
        super::extension(f).eq_ignore_ascii_case(".rar")
            && std::fs::metadata(f).map_or(true, |m| m.len() > 10 * 1024 * 1024)
    }) {
        tracing::warn!("RAR file detected, will require manual cleanup");
        return false;
    }
    true
}

/// The folder of an import that is done, deleted if `ShouldDeleteFolder`
/// says so by now. A failure leaves it there.
pub async fn delete_imported_folder(db: Db, folder: String, series: Box<Series>) {
    let deleted = tokio::task::spawn_blocking(move || {
        if !may_delete_imported_folder(&db, &folder) || !should_delete_folder(&folder, &series) {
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

/// `GetCleanedUpFolderName`.
fn cleaned_up_folder_name(folder: &str) -> String {
    folder.replace("_UNPACK_", "").replace("_FAILED_", "")
}

fn series_for_title(db: &Db, title: &str) -> Option<Series> {
    let title = title.to_string();
    db.call_blocking(move |conn| {
        let lookup = StoreLookup::new(conn);
        Ok(mapping::get_series(&lookup, &title).ok().flatten())
    })
    .ok()
    .flatten()
}

#[allow(clippy::too_many_arguments)]
fn process_folder(
    db: &Db,
    env: &Environment,
    folder: &str,
    mode: ImportMode,
    series: Option<&Series>,
    item: Option<&DownloadClientItem>,
    tracked_flags: Option<i64>,
    now: DateTime<Utc>,
) -> Imported {
    process_folder_with(db, env, folder, mode, series, item, tracked_flags, None, now)
}

/// `ProcessFolder`, with the extracted files of the folder when `trees` says
/// where they are. The folder can then be a lone archive.
#[allow(clippy::too_many_arguments)]
fn process_folder_with(
    db: &Db,
    env: &Environment,
    folder: &str,
    mode: ImportMode,
    series: Option<&Series>,
    item: Option<&DownloadClientItem>,
    tracked_flags: Option<i64>,
    trees: Option<&Trees>,
    now: DateTime<Utc>,
) -> Imported {
    let name = super::file_name(trees.map_or(folder, |t| &t.extracted)).to_string();
    let series = match series {
        Some(s) => s.clone(),
        None => {
            let cleaned = cleaned_up_folder_name(&name);
            match series_for_title(db, &cleaned) {
                Some(s) => s,
                None => {
                    tracing::debug!("Unknown Series {cleaned}");
                    return Imported {
                        results: vec![rejection_result(None, R::UnknownSeries, "Unknown Series")],
                        ..Default::default()
                    };
                }
            }
        }
    };
    let folder_owned = folder.to_string();
    let mapped = db
        .call_blocking(move |conn| store::series::path_exists(conn, &folder_owned))
        .unwrap_or(false);
    if mapped {
        tracing::warn!("Unable to process folder that is mapped to an existing series");
        return Imported {
            results: vec![rejection_result(
                None,
                R::SeriesFolder,
                "Import path is mapped to a series folder",
            )],
            ..Default::default()
        };
    }
    let folder_info = parser::parse_title(&name);
    // The extracted ones first: of two files as good, the one to move.
    let mut video_files = Vec::new();
    for folder in trees.map(|t| t.extracted.as_str()).into_iter().chain([folder]) {
        if trees.is_some() && Path::new(folder).is_file() {
            continue;
        }
        match scan::video_files(folder, true) {
            Ok(files) => video_files.extend(scan::filter_paths(folder, &files, true)),
            Err(e) => {
                tracing::error!(error = %e, "Import failed, unable to read {folder}");
                return Imported::default();
            }
        }
    }
    let mut imported = import_files(
        db,
        env,
        &video_files,
        &series,
        item,
        tracked_flags,
        Some((folder, folder_info.as_ref())),
        trees,
        mode,
        now,
    );
    if let Some(trees) = trees {
        if imported.results.is_empty() {
            imported
                .results
                .extend(check_empty_result_for_issue(folder, Some(trees)));
        }
        // The archives are still in the folder, which leaves with the client.
        return imported;
    }
    let effective = match mode {
        ImportMode::Auto => {
            if item.is_none_or(|i| i.can_move_files) {
                ImportMode::Move
            } else {
                ImportMode::Copy
            }
        }
        other => other,
    };
    let any_imported = imported.results.iter().any(|r| r.episode_file.is_some());
    if effective == ImportMode::Move && any_imported {
        imported.events.push(ImportEvent::FolderImported {
            folder: folder.to_string(),
            series: Box::new(series),
        });
    } else if imported.results.is_empty() {
        imported
            .results
            .extend(check_empty_result_for_issue(folder, None));
    }
    imported
}

#[allow(clippy::too_many_arguments)]
fn process_file(
    db: &Db,
    env: &Environment,
    file: &str,
    mode: ImportMode,
    series: Option<&Series>,
    item: Option<&DownloadClientItem>,
    tracked_flags: Option<i64>,
    now: DateTime<Utc>,
) -> Imported {
    let name = super::file_name(file);
    let series = match series {
        Some(s) => s.clone(),
        None => match series_for_title(db, super::file_stem(file)) {
            Some(s) => s,
            None => {
                tracing::debug!("Unknown Series for file: {name}");
                return Imported {
                    results: vec![ImportResult::failed(
                        ImportDecision::rejected(
                            Some(LocalEpisode {
                                path: file.to_string(),
                                ..Default::default()
                            }),
                            ImportRejection::new(R::UnknownSeries, "Unknown Series"),
                        ),
                        vec![format!("Unknown Series for file: {name}")],
                    )],
                    ..Default::default()
                };
            }
        },
    };
    if super::file_stem(file).starts_with("._") {
        tracing::debug!("[{file}] starts with '._', skipping");
        return Imported {
            results: vec![rejection_result(
                Some(file),
                R::InvalidFilePath,
                "Invalid video file, filename starts with '._'",
            )],
            ..Default::default()
        };
    }
    let extension = super::extension(file);
    if has_extension(DANGEROUS_EXTENSIONS, file) {
        let message = format!("Caution: Found potentially dangerous file with extension: {extension}");
        return Imported {
            results: vec![rejection_result(Some(file), R::DangerousFile, &message)],
            ..Default::default()
        };
    }
    if has_extension(EXECUTABLE_EXTENSIONS, file) {
        let message = format!("Caution: Found executable file with extension: '{extension}'");
        return Imported {
            results: vec![rejection_result(Some(file), R::ExecutableFile, &message)],
            ..Default::default()
        };
    }
    if extension.trim().is_empty() || !is_media_extension(extension) {
        tracing::debug!("[{file}] has an unsupported extension: '{extension}'");
        let message = format!("Invalid video file, unsupported extension: '{extension}'");
        return Imported {
            results: vec![rejection_result(Some(file), R::UnsupportedExtension, &message)],
            ..Default::default()
        };
    }
    import_files(
        db,
        env,
        &[file.to_string()],
        &series,
        item,
        tracked_flags,
        None,
        None,
        mode,
        now,
    )
}

/// The decisions for `files` (probed first, off the database thread), then
/// `ImportApprovedEpisodes.Import(decisions, true, item, mode)`.
#[allow(clippy::too_many_arguments)]
fn import_files(
    db: &Db,
    env: &Environment,
    files: &[String],
    series: &Series,
    item: Option<&DownloadClientItem>,
    tracked_flags: Option<i64>,
    folder: Option<(&str, Option<&parser::title::ParsedEpisodeInfo>)>,
    trees: Option<&Trees>,
    mode: ImportMode,
    now: DateTime<Utc>,
) -> Imported {
    let probes = Probes::probe_all(files);
    let (files2, series2, item2, folder_info2) = (
        files.to_vec(),
        series.clone(),
        item.cloned(),
        folder.and_then(|(_, info)| info.cloned()),
    );
    let (catalog, config, naming) = (env.catalog.clone(), env.config.clone(), env.naming.clone());
    let decisions = db.call_blocking(move |conn| {
        let env = Environment {
            catalog,
            config,
            naming,
            now,
        };
        decide::get_import_decisions(
            conn,
            &env,
            &probes,
            &files2,
            &series2,
            item2.as_ref(),
            folder_info2.as_ref(),
            true,
            true,
            tracked_flags,
        )
    });
    let mut decisions = match decisions {
        Ok(d) => d,
        Err(e) => {
            tracing::error!(error = %e, "unable to make import decisions");
            return Imported::default();
        }
    };
    for local in decisions.iter_mut().filter_map(|d| d.local_episode.as_mut()) {
        local.trees = trees.cloned();
    }
    approve::import(
        db,
        env,
        decisions,
        true,
        item,
        folder.map(|(path, _)| path),
        mode,
        now,
    )
}

/// `CheckEmptyResultForIssue(folder)`, with what was in its archives.
fn check_empty_result_for_issue(folder: &str, trees: Option<&Trees>) -> Option<ImportResult> {
    let mut files = Vec::new();
    for folder in trees.map(|t| t.extracted.as_str()).into_iter().chain([folder]) {
        // The download can be a lone archive.
        if trees.is_some() && Path::new(folder).is_file() {
            continue;
        }
        files.extend(
            scan::files_in(folder, true)
                .inspect_err(|e| tracing::error!(error = %e, "Unable to read {folder}"))
                .ok()?,
        );
    }
    if files.iter().any(|f| has_extension(DANGEROUS_EXTENSIONS, f)) {
        return Some(rejection_result(
            None,
            R::DangerousFile,
            "Caution: Found potentially dangerous file",
        ));
    }
    if files.iter().any(|f| has_extension(EXECUTABLE_EXTENSIONS, f)) {
        return Some(rejection_result(
            None,
            R::ExecutableFile,
            "Caution: Found executable file",
        ));
    }
    // Those of the download itself were.
    let extracted = |f: &str| trees.is_some_and(|t| !t.is_extracted(f));
    if files
        .iter()
        .any(|f| has_extension(ARCHIVE_EXTENSIONS, f) && !extracted(f))
    {
        return Some(rejection_result(
            None,
            R::ArchiveFile,
            "Found archive file, might need to be extracted",
        ));
    }
    None
}
