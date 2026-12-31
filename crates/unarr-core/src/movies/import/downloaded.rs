//! `DownloadedMovieImportService`: a download's folder or file, or a drop
//! folder, turned into import decisions and imported.

use std::path::Path;

use chrono::{DateTime, Utc};

use super::approve::{self, ImportedMovies};
use super::decide::{self, MovieEnvironment};
use super::events::MovieImportEvent;
use super::local::{
    LocalMovie, MovieImportDecision, MovieImportRejection, MovieImportResult, MovieRejectionReason as R,
};
use super::sample;
use crate::db::Db;
use crate::downloadclients::download::may_delete_imported_folder;
use crate::downloadclients::DownloadClientItem;
use crate::extract::Trees;
use crate::mediafiles::decide::Probes;
use crate::mediafiles::downloaded::{ARCHIVE_EXTENSIONS, DANGEROUS_EXTENSIONS, EXECUTABLE_EXTENSIONS};
use crate::mediafiles::local::{ImportMode, ImportResultType};
use crate::mediafiles::sample::DetectSampleResult;
use crate::mediafiles::scan::files_in;
use crate::mediafiles::{extension, file_name, file_stem};
use crate::movies::decision::StoreMovieLookup;
use crate::movies::downloads::monitor::movie_for_title;
use crate::movies::model::Movie;
use crate::movies::parser::parse_movie_title;
use crate::movies::parser::quality::is_media_extension;
use crate::movies::store;

fn has_extension(list: &[&str], path: &str) -> bool {
    let ext = extension(path);
    list.iter().any(|e| e.eq_ignore_ascii_case(ext))
}

fn rejection_result(path: Option<&str>, reason: R, message: &str) -> MovieImportResult {
    let local = path.map(|p| LocalMovie {
        path: p.to_string(),
        ..Default::default()
    });
    MovieImportResult::new(
        MovieImportDecision::rejected(local, MovieImportRejection::new(reason, message)),
        vec![message.to_string()],
    )
}

fn only(result: MovieImportResult) -> ImportedMovies {
    ImportedMovies {
        results: vec![result],
        ..Default::default()
    }
}

/// `UnknownMovieResult`: the rejection always says "Unknown Movie"; the
/// result's own message may say which file.
fn unknown_movie(message: &str, file: Option<&str>) -> ImportedMovies {
    let local = file.map(|p| LocalMovie {
        path: p.to_string(),
        ..Default::default()
    });
    only(MovieImportResult::new(
        MovieImportDecision::rejected(local, MovieImportRejection::new(R::UnknownMovie, "Unknown Movie")),
        vec![message.to_string()],
    ))
}

/// `GetCleanedUpFolderName`.
fn cleaned_up_folder_name(folder: &str) -> String {
    folder.replace("_UNPACK_", "").replace("_FAILED_", "")
}

/// `ParsingService.GetMovie(title)`.
fn movie_named(db: &Db, title: &str) -> Option<Movie> {
    let title = title.to_string();
    db.call_blocking(move |conn| Ok(movie_for_title(&StoreMovieLookup { conn }, &title)))
        .ok()
        .flatten()
}

/// `ProcessRootFolder(directoryInfo)`: every subfolder, then every loose
/// video file, each on its own.
pub fn process_root_folder(
    db: &Db,
    env: &MovieEnvironment,
    path: &str,
    now: DateTime<Utc>,
) -> ImportedMovies {
    let mut out = ImportedMovies::default();
    for folder in crate::mediafiles::transfer::directories_under(Path::new(path)) {
        let folder = folder.to_string_lossy();
        let done = process_folder(db, env, &folder, ImportMode::Auto, None, None, None, now);
        out.results.extend(done.results);
        out.events.extend(done.events);
    }
    let files = super::scan::video_files(path, false)
        .inspect_err(|e| tracing::error!(error = %e, "Unable to read {path}"))
        .unwrap_or_default();
    for file in files {
        let done = process_file(db, env, &file, ImportMode::Auto, None, None, None, now);
        out.results.extend(done.results);
        out.events.extend(done.events);
    }
    out
}

/// `ProcessPath` for a download whose archives were extracted: the extracted
/// files and the loose ones together, as if they had been extracted into it.
pub fn process_extracted(
    db: &Db,
    env: &MovieEnvironment,
    trees: &Trees,
    movie: &Movie,
    item: Option<&DownloadClientItem>,
    tracked_flags: Option<i64>,
    now: DateTime<Utc>,
) -> ImportedMovies {
    tracing::debug!("Processing path: {} and {}", trees.download, trees.extracted);
    process_folder_with(
        db,
        env,
        &trees.download,
        ImportMode::Auto,
        Some(movie),
        item,
        tracked_flags,
        Some(trees),
        now,
    )
}

/// `ProcessPath(path, importMode, movie, downloadClientItem)`.
/// `tracked_flags` are the indexer flags of the release the download was
/// tracked with, when it has one.
#[allow(clippy::too_many_arguments)]
pub fn process_path(
    db: &Db,
    env: &MovieEnvironment,
    path: &str,
    mode: ImportMode,
    movie: Option<&Movie>,
    item: Option<&DownloadClientItem>,
    tracked_flags: Option<i64>,
    now: DateTime<Utc>,
) -> ImportedMovies {
    tracing::debug!("Processing path: {path}");
    if Path::new(path).is_dir() {
        return process_folder(db, env, path, mode, movie, item, tracked_flags, now);
    }
    if Path::new(path).is_file() {
        return process_file(db, env, path, mode, movie, item, tracked_flags, now);
    }
    tracing::error!(
        "Import failed, path does not exist or is not accessible by Radarr: {path}. Ensure the path exists and the user running Radarr has the correct permissions to access this file/folder"
    );
    ImportedMovies::default()
}

/// `ShouldDeleteFolder`: nothing left in it but samples and small
/// archives.
pub fn should_delete_folder(folder: &str, movie: &Movie) -> bool {
    let files = match crate::mediafiles::transfer::all_files_under(Path::new(folder)) {
        Ok(files) => files,
        Err(e) => {
            tracing::debug!(error = %e, "Unable to determine whether folder {folder} should be removed");
            return false;
        }
    };
    let (video_files, others): (Vec<String>, Vec<String>) = files
        .iter()
        .map(|f| f.to_string_lossy().into_owned())
        .partition(|f| is_media_extension(extension(f)));
    for video in &video_files {
        if parse_movie_title(file_name(video), false).is_none() {
            tracing::warn!("Unable to parse file on import: [{video}]");
            return false;
        }
        let probe = crate::mediafiles::mediainfo::probe_for(Path::new(video), crate::Personality::Radarr);
        if sample::is_sample(&movie.metadata, video, probe.as_ref()) != DetectSampleResult::Sample {
            tracing::warn!("Non-sample file detected: [{video}]");
            return false;
        }
    }
    if others.iter().any(|f| {
        extension(f).eq_ignore_ascii_case(".rar")
            && std::fs::metadata(f).map_or(true, |m| m.len() > 10 * 1024 * 1024)
    }) {
        tracing::warn!("RAR file detected, will require manual cleanup");
        return false;
    }
    true
}

/// The folder of an import that is done, deleted if `ShouldDeleteFolder`
/// says so by now. A failure leaves it there.
pub async fn delete_imported_folder(db: Db, folder: String, movie: Box<Movie>) {
    let deleted = tokio::task::spawn_blocking(move || {
        if !may_delete_imported_folder(&db, &folder) || !should_delete_folder(&folder, &movie) {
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

/// `CheckEmptyResultForIssue`: why a folder gave nothing to import.
fn check_empty_result_for_issue(folder: &str) -> Option<MovieImportResult> {
    let files = files_in(folder, true)
        .inspect_err(|e| tracing::error!(error = %e, "Unable to read {folder}"))
        .ok()?;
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
    if files.iter().any(|f| has_extension(ARCHIVE_EXTENSIONS, f)) {
        return Some(rejection_result(
            None,
            R::ArchiveFile,
            "Found archive file, might need to be extracted",
        ));
    }
    None
}

/// The decisions for `files`, their probes taken off the database thread.
#[allow(clippy::too_many_arguments)]
fn decide_and_import(
    db: &Db,
    env: &MovieEnvironment,
    files: Vec<String>,
    movie: &Movie,
    item: Option<&DownloadClientItem>,
    folder: Option<(&str, &str)>,
    trees: Option<&Trees>,
    mode: ImportMode,
    tracked_flags: Option<i64>,
    now: DateTime<Utc>,
) -> ImportedMovies {
    let probes = Probes::probe_all_for(&files, crate::Personality::Radarr);
    let folder_info = folder.and_then(|(_, title)| parse_movie_title(title, false));
    let (env2, movie2, item2) = (env.clone(), movie.clone(), item.cloned());
    let decisions = db.call_blocking(move |conn| {
        decide::get_import_decisions(
            conn,
            &env2,
            &probes,
            &files,
            &movie2,
            item2.as_ref(),
            folder_info.as_ref(),
            true,
            true,
            tracked_flags,
        )
    });
    match decisions {
        Ok(mut decisions) => {
            for local in decisions.iter_mut().filter_map(|d| d.local_movie.as_mut()) {
                local.trees = trees.cloned();
            }
            let folder = folder.map(|(path, _)| path);
            approve::import(db, env, decisions, true, item, folder, mode, now)
        }
        Err(e) => {
            tracing::error!(error = %e, "failed to decide the import of {}", movie.path);
            ImportedMovies::default()
        }
    }
}

/// `ProcessFolder`, with the movie known or found from the folder's name.
#[allow(clippy::too_many_arguments)]
fn process_folder(
    db: &Db,
    env: &MovieEnvironment,
    folder: &str,
    mode: ImportMode,
    movie: Option<&Movie>,
    item: Option<&DownloadClientItem>,
    tracked_flags: Option<i64>,
    now: DateTime<Utc>,
) -> ImportedMovies {
    process_folder_with(db, env, folder, mode, movie, item, tracked_flags, None, now)
}

/// `ProcessFolder`, with the extracted files of the folder when `trees` says
/// where they are. The folder can then be a lone archive.
#[allow(clippy::too_many_arguments)]
fn process_folder_with(
    db: &Db,
    env: &MovieEnvironment,
    folder: &str,
    mode: ImportMode,
    movie: Option<&Movie>,
    item: Option<&DownloadClientItem>,
    tracked_flags: Option<i64>,
    trees: Option<&Trees>,
    now: DateTime<Utc>,
) -> ImportedMovies {
    let named = trees.map_or(folder, |t| &t.extracted);
    let cleaned_up_name = cleaned_up_folder_name(file_name(named.trim_end_matches('/')));
    let found;
    let movie = match movie {
        Some(m) => m,
        None => match movie_named(db, &cleaned_up_name) {
            Some(m) => {
                found = m;
                &found
            }
            None => {
                tracing::debug!("Unknown Movie {cleaned_up_name}");
                return unknown_movie("Unknown Movie", None);
            }
        },
    };
    let folder2 = folder.to_string();
    if db
        .call_blocking(move |conn| store::movie_path_exists(conn, &folder2))
        .unwrap_or(false)
    {
        tracing::warn!("Unable to process folder that is mapped to an existing movie");
        return only(rejection_result(
            None,
            R::MovieFolder,
            "Import path is mapped to a movie folder",
        ));
    }
    // The extracted ones first: of two files as good, the one to move.
    let folders: Vec<&str> = match trees {
        Some(t) if Path::new(folder).is_file() => vec![&t.extracted],
        Some(t) => vec![&t.extracted, folder],
        None => vec![folder],
    };
    let mut video_files = Vec::new();
    for folder in &folders {
        match super::scan::video_files(folder, true) {
            Ok(files) => video_files.extend(super::scan::filter_paths(folder, &files, true)),
            Err(e) => {
                tracing::error!(error = %e, "Import failed, unable to read {folder}");
                return ImportedMovies::default();
            }
        }
    }
    let mut imported = decide_and_import(
        db,
        env,
        video_files,
        movie,
        item,
        Some((folder, &cleaned_up_name)),
        trees,
        mode,
        tracked_flags,
        now,
    );
    if trees.is_some() {
        // The archives are still in the folder, which leaves with the client.
        // That they are there is no issue any more; what was in them can be.
        if imported.results.is_empty() {
            let issue = folders
                .iter()
                .filter_map(|folder| check_empty_result_for_issue(folder))
                .find(|r| r.decision.rejections.iter().all(|r| r.reason != R::ArchiveFile));
            imported.results.extend(issue);
        }
        return imported;
    }
    let mode = match mode {
        ImportMode::Auto if item.is_none_or(|i| i.can_move_files) => ImportMode::Move,
        ImportMode::Auto => ImportMode::Copy,
        other => other,
    };
    let any_imported = imported
        .results
        .iter()
        .any(|r| r.result() == ImportResultType::Imported);
    if mode == ImportMode::Move && any_imported {
        imported.events.push(MovieImportEvent::FolderImported {
            folder: folder.to_string(),
            movie: Box::new(movie.clone()),
        });
    } else if imported.results.is_empty() {
        imported.results.extend(check_empty_result_for_issue(folder));
    }
    imported
}

/// `ProcessFile`, with the movie known or found from the file's name.
#[allow(clippy::too_many_arguments)]
fn process_file(
    db: &Db,
    env: &MovieEnvironment,
    file: &str,
    mode: ImportMode,
    movie: Option<&Movie>,
    item: Option<&DownloadClientItem>,
    tracked_flags: Option<i64>,
    now: DateTime<Utc>,
) -> ImportedMovies {
    let found;
    let movie = match movie {
        Some(m) => m,
        None => match movie_named(db, file_stem(file)) {
            Some(m) => {
                found = m;
                &found
            }
            None => {
                tracing::debug!("Unknown Movie for file: {}", file_name(file));
                return unknown_movie(
                    &format!("Unknown Movie for file: {}", file_name(file)),
                    Some(file),
                );
            }
        },
    };
    if file_stem(file).starts_with("._") {
        tracing::debug!("[{file}] starts with '._', skipping");
        return only(rejection_result(
            Some(file),
            R::InvalidFilePath,
            "Invalid video file, filename starts with '._'",
        ));
    }
    let ext = extension(file);
    if has_extension(DANGEROUS_EXTENSIONS, file) {
        return only(rejection_result(
            Some(file),
            R::DangerousFile,
            &format!("Caution: Found potentially dangerous file with extension: {ext}"),
        ));
    }
    if has_extension(EXECUTABLE_EXTENSIONS, file) {
        return only(rejection_result(
            Some(file),
            R::ExecutableFile,
            &format!("Caution: Found executable file with extension: '{ext}'"),
        ));
    }
    if ext.trim().is_empty() || !is_media_extension(ext) {
        tracing::debug!("[{file}] has an unsupported extension: '{ext}'");
        return only(rejection_result(
            Some(file),
            R::UnsupportedExtension,
            &format!("Invalid video file, unsupported extension: '{ext}'"),
        ));
    }
    decide_and_import(
        db,
        env,
        vec![file.to_string()],
        movie,
        item,
        None,
        None,
        mode,
        tracked_flags,
        now,
    )
}
