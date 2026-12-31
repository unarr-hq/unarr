//! The archives of completed downloads, extracted for the import: what
//! Unpackerr does beside the originals. Not in the originals, and off unless
//! asked for (`UNARR_EXTRACT_ARCHIVES`; `docs/DESIGN.md`, section 34).
//!
//! One [`Extractor`] serves every application of the process, one archive at
//! a time. The import of an application asks it about each download it is
//! about to import ([`Extractor::check`]) and is told to go on, to wait, or
//! where the extracted files are; when it has gone through its downloads it
//! says what became of them ([`Extractor::tidy`]), and what is no longer
//! needed is deleted.
//!
//! The files go to a hidden folder beside the download, never into it. The
//! folder is given out only when everything in the download is extracted.

mod archive;
mod memory;
#[cfg(test)]
mod tests;

use std::collections::hash_map::DefaultHasher;
use std::collections::{HashMap, HashSet};
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

use chrono::{DateTime, TimeDelta, Utc};

use crate::sync::Recover;
use archive::{Guard, Stop};

/// How often a failed extraction is tried again, and after how long.
const RETRIES: u32 = 3;
const RETRY_AFTER: TimeDelta = TimeDelta::minutes(5);
/// How deep archives inside archives are extracted, and how many of them.
const MAX_DEPTH: u32 = 3;
const MAX_NESTED: usize = 100;
/// The most an archive may write, those in it included: this many times its
/// size, and this much more. No release comes near.
const MAX_RATIO: u64 = 50;
const MAX_SPARE: u64 = 1024 * 1024 * 1024;
/// The hidden folders of ours: this, the application, the download.
const PREFIX: &str = ".unarr-extracted-";

/// The bytes an extraction may use now.
pub type Memory = Arc<dyn Fn() -> u64 + Send + Sync>;
/// The bytes free on the disk of a folder.
pub type Disk = Arc<dyn Fn(&Path) -> u64 + Send + Sync>;

static SHARED: OnceLock<Arc<Extractor>> = OnceLock::new();

/// Turn the extraction on for the process.
pub fn enable(delete_archives: bool) {
    let _ = SHARED.set(Extractor::new(delete_archives));
}

/// The extractor of the process, when it is on.
pub fn shared() -> Option<Arc<Extractor>> {
    SHARED.get().cloned()
}

/// A download and its extracted files, two folders with the same layout: what
/// was in `Subs/x.rar` of one is in `Subs/` of the other.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Trees {
    /// The download: a folder, or the archive itself.
    pub download: String,
    pub extracted: String,
}

impl Trees {
    /// Whether a file is an extracted one, which the import can move.
    pub fn is_extracted(&self, path: &str) -> bool {
        Path::new(path).starts_with(&self.extracted)
    }

    /// The folder of the other tree that goes with a folder of one: the same
    /// one, or the nearest above it that is there.
    pub fn twin(&self, folder: &str) -> Option<String> {
        let (from, to) = if self.is_extracted(folder) {
            (&self.extracted, &self.download)
        } else {
            (&self.download, &self.extracted)
        };
        let (relative, to) = (Path::new(folder).strip_prefix(from).ok()?, Path::new(to));
        relative
            .ancestors()
            .map(|folder| {
                if folder == Path::new("") {
                    to.to_path_buf()
                } else {
                    to.join(folder)
                }
            })
            .find(|folder| folder.is_dir())
            .map(|folder| folder.to_string_lossy().into_owned())
    }
}

/// What the import of a download has to do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Extraction {
    /// Go on: there is no archive in it.
    Nothing,
    /// Wait: the archives are being extracted, or will be. The text is for
    /// the queue.
    Working(String),
    /// Wait: there is no room for it now. It starts when there is.
    NoRoom(String),
    /// Go on without: it failed, and is not tried again before a restart, or
    /// before the volumes of a lone archive change.
    Failed(String),
    /// Import both.
    Done(Trees),
}

/// What became of a download.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Standing {
    /// It is still to be imported.
    Open,
    /// It is imported. `may_delete`: its client no longer needs its files.
    Imported { may_delete: bool },
    /// It failed, or was ignored.
    Dropped,
}

/// A download an application tracks, for [`Extractor::tidy`].
#[derive(Debug, Clone)]
pub struct Tracked {
    pub id: String,
    pub path: Option<String>,
    pub standing: Standing,
}

#[derive(Debug, Clone)]
enum State {
    Waiting,
    Running(String),
    NoRoom {
        /// Tells whether there is by now.
        needed: Needed,
        message: String,
    },
    Failed {
        reason: String,
        again_at: Option<DateTime<Utc>>,
    },
    Done,
    /// Imported, the extracted files deleted, the archives not yet.
    Cleared,
}

#[derive(Debug, Clone, Copy)]
enum Needed {
    Memory(u64),
    Disk(u64),
}

struct Job {
    /// Its place in the line, and what tells it from another for the same
    /// download.
    number: u64,
    download: PathBuf,
    /// The hidden folder, and the one in it named as the release.
    outer: PathBuf,
    root: PathBuf,
    state: State,
    failures: u32,
    cancelled: Arc<AtomicBool>,
    /// The files of the download's archives, once extracted: not the volumes
    /// beside a lone archive, which are downloads of their own.
    archives: Vec<PathBuf>,
    /// The volumes of a lone archive at the last try, with their sizes.
    tried: Vec<(PathBuf, u64)>,
    /// Imported, but not every file: the folder stays with the download.
    kept: bool,
    /// The log of the application that asked.
    log: tracing::Dispatch,
}

impl Job {
    fn trees(&self) -> Trees {
        Trees {
            download: self.download.to_string_lossy().into_owned(),
            extracted: self.root.to_string_lossy().into_owned(),
        }
    }
}

type Key = (&'static str, String);

#[derive(Default)]
struct Jobs {
    jobs: HashMap<Key, Job>,
    last_number: u64,
    /// The thread that extracts is there.
    working: bool,
    /// The folders already looked at for what an earlier run left.
    swept: HashSet<(&'static str, PathBuf)>,
}

pub struct Extractor {
    delete_archives: bool,
    memory: Memory,
    disk: Disk,
    /// [`MAX_SPARE`], less in the tests.
    spare: u64,
    jobs: Mutex<Jobs>,
}

impl Extractor {
    pub fn new(delete_archives: bool) -> Arc<Extractor> {
        let disk = |folder: &Path| crate::fs::free_space(folder).map_or(u64::MAX, |free| free.max(0) as u64);
        Extractor::with_room(delete_archives, Arc::new(memory::available), Arc::new(disk))
    }

    /// With other measures of the memory and of the disk, for the tests.
    pub fn with_room(delete_archives: bool, memory: Memory, disk: Disk) -> Arc<Extractor> {
        Arc::new(Extractor {
            delete_archives,
            memory,
            disk,
            spare: MAX_SPARE,
            jobs: Mutex::default(),
        })
    }

    /// Where a completed download of an application is with its archives. The
    /// first time it starts their extraction, which goes on by itself. Reads
    /// the disk: for a blocking thread.
    pub fn check(
        self: &Arc<Self>,
        app: &'static str,
        id: &str,
        download: &Path,
        now: DateTime<Utc>,
    ) -> Extraction {
        let key = (app, id.to_string());
        let mut jobs = self.jobs.lock().recover();
        if jobs.jobs.get(&key).is_some_and(|job| job.download != download) {
            forget(&mut jobs, &key);
        }
        if !jobs.jobs.contains_key(&key) {
            match archive::find(download) {
                Ok(archives) if !archives.is_empty() => {}
                // What cannot be read the import tells.
                _ => return Extraction::Nothing,
            }
            let Some(parent) = download.parent() else {
                return Extraction::Nothing;
            };
            sweep(&mut jobs, app, parent);
            let mut hasher = DefaultHasher::new();
            id.hash(&mut hasher);
            let outer = parent.join(format!("{PREFIX}{app}-{:016x}", hasher.finish()));
            let name = if download.is_dir() {
                download
                    .file_name()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .into_owned()
            } else {
                archive::stem(download)
            };
            jobs.last_number += 1;
            let job = Job {
                number: jobs.last_number,
                download: download.to_path_buf(),
                root: outer.join(name),
                outer,
                state: State::Waiting,
                failures: 0,
                cancelled: Arc::default(),
                archives: Vec::new(),
                tried: Vec::new(),
                kept: false,
                log: tracing::dispatcher::get_default(Clone::clone),
            };
            jobs.jobs.insert(key.clone(), job);
        }
        let job = jobs.jobs.get_mut(&key).expect("it was there or is now");
        if matches!(job.state, State::Done) && !job.root.is_dir() {
            job.failures += 1;
            job.state = State::Failed {
                reason: "the extracted files are gone".into(),
                again_at: Some(now),
            };
        }
        if let State::Failed { again_at, .. } = &mut job.state {
            // A volume that was missing can come later: one more try, not at
            // once, for it may still be growing.
            if job.failures > RETRIES && lone_volumes(download) != job.tried {
                job.failures = RETRIES;
                *again_at = None;
            }
        }
        let told = match &mut job.state {
            State::Waiting => Extraction::Working("Waiting for its turn to be extracted".into()),
            State::Running(what) => Extraction::Working(what.clone()),
            State::NoRoom { needed, message } => {
                let there = match needed {
                    Needed::Memory(bytes) => (self.memory)() >= *bytes,
                    Needed::Disk(bytes) => (self.disk)(&job.outer) >= *bytes,
                };
                let told = Extraction::NoRoom(message.clone());
                if there {
                    job.state = State::Waiting;
                }
                told
            }
            State::Failed { reason, .. } if job.failures > RETRIES => {
                Extraction::Failed(format!("Unable to extract the archives: {reason}"))
            }
            State::Failed { reason, again_at } => {
                let told = format!("Unable to extract the archives, to be tried again soon: {reason}");
                if *again_at.get_or_insert(now + RETRY_AFTER) <= now {
                    job.state = State::Waiting;
                }
                Extraction::Working(told)
            }
            State::Done => Extraction::Done(job.trees()),
            State::Cleared => Extraction::Nothing,
        };
        if !jobs.working && jobs.jobs.values().any(|job| matches!(job.state, State::Waiting)) {
            let extractor = self.clone();
            let thread = std::thread::Builder::new().name("extract".into());
            match thread.spawn(move || extractor.work()) {
                Ok(_) => jobs.working = true,
                Err(e) => tracing::error!(error = %e, "Unable to start the extraction"),
            }
        }
        told
    }

    /// A download with its extracted files, when they are there.
    pub fn extracted(&self, app: &'static str, id: &str) -> Option<Trees> {
        let jobs = self.jobs.lock().recover();
        let job = jobs.jobs.get(&(app, id.to_string()))?;
        (matches!(job.state, State::Done) && job.root.is_dir()).then(|| job.trees())
    }

    /// What an application no longer needs, deleted: the extracted files of a
    /// download that is imported, unless `all_in` says that one in the folder
    /// is not, and those of a download it does not track any more; then, when
    /// asked for, the archives. `tracked` are all the downloads it tracks.
    pub fn tidy(&self, app: &'static str, tracked: &[Tracked], all_in: impl Fn(&str, &str) -> bool) {
        let mut jobs = self.jobs.lock().recover();
        for parent in tracked
            .iter()
            .filter_map(|t| Path::new(t.path.as_deref()?).parent())
        {
            sweep(&mut jobs, app, parent);
        }
        let keys: Vec<Key> = jobs.jobs.keys().filter(|(of, _)| *of == app).cloned().collect();
        for key in keys {
            let standing = tracked
                .iter()
                .find(|t| t.id == key.1)
                .map_or(Standing::Dropped, |t| t.standing);
            let may_delete = match standing {
                Standing::Open => continue,
                Standing::Dropped => {
                    forget(&mut jobs, &key);
                    continue;
                }
                Standing::Imported { may_delete } => may_delete,
            };
            let Some(job) = jobs.jobs.get_mut(&key) else {
                continue;
            };
            if matches!(job.state, State::Done) && !job.kept {
                if all_in(&key.1, &job.root.to_string_lossy()) {
                    delete_folder(&job.outer);
                    job.state = State::Cleared;
                } else {
                    tracing::warn!(
                        "Not every extracted file was imported, they are kept in {}",
                        job.root.display()
                    );
                    job.kept = true;
                }
            }
            match job.state {
                State::Done => {}
                // A client that still seeds them has its archives.
                State::Cleared if self.delete_archives && !may_delete => {}
                State::Cleared => {
                    if self.delete_archives {
                        delete_files(&job.archives);
                    }
                    jobs.jobs.remove(&key);
                }
                // Imported by hand meanwhile.
                _ => forget(&mut jobs, &key),
            }
        }
    }

    /// The thread that extracts: one download after the other, until none
    /// waits.
    fn work(&self) {
        loop {
            let mut jobs = self.jobs.lock().recover();
            let next = jobs
                .jobs
                .iter_mut()
                .filter(|(_, job)| matches!(job.state, State::Waiting))
                .min_by_key(|(_, job)| job.number);
            let Some((key, job)) = next else {
                jobs.working = false;
                return;
            };
            job.state = State::Running("Extracting".into());
            job.tried = lone_volumes(&job.download);
            let (key, number, log) = (key.clone(), job.number, job.log.clone());
            let (download, outer, root) = (job.download.clone(), job.outer.clone(), job.root.clone());
            let cancelled = job.cancelled.clone();
            drop(jobs);
            tracing::dispatcher::with_default(&log, || {
                tracing::info!("Extracting the archives of {}", file_name(&download));
                let run = Run {
                    extractor: self,
                    key: &key,
                    outer: &outer,
                    guard: Guard::new(&outer, self.disk.clone(), cancelled),
                    password: password(&download),
                    stages: 0,
                    nested: 0,
                };
                let done = crate::panics::catch_sync(|| run.download(&download, &root))
                    .unwrap_or_else(|panic| Err(Trouble::failed(panic)));
                self.finished(&key, number, &outer, done);
            });
            // The decoders' memory goes back to the system.
            crate::fs::release_memory();
        }
    }

    fn finished(&self, key: &Key, number: u64, outer: &Path, done: Result<Vec<PathBuf>, Trouble>) {
        if done.is_err() {
            delete_folder(outer);
        }
        let mut jobs = self.jobs.lock().recover();
        let Some(job) = jobs.jobs.get_mut(key).filter(|job| job.number == number) else {
            // Forgotten meanwhile. One that took its place waits for this
            // thread, and starts from nothing.
            delete_folder(outer);
            return;
        };
        job.state = match done {
            Ok(archives) => {
                tracing::info!("Extracted the archives of {}", job.download.display());
                job.archives = archives;
                job.archives.retain(|file| file.starts_with(&job.download));
                State::Done
            }
            Err(Trouble { archive, stop }) => {
                let of = |archive: &str| match archive {
                    "" => String::new(),
                    archive => format!("{archive}: "),
                };
                let no_room = |needed, bytes, what: &str, free| {
                    State::NoRoom {
                    needed,
                    message: format!(
                        "Unable to extract {archive}: it needs {} of {what}, and {} are free. It starts when there is enough",
                        in_words(bytes),
                        in_words(free)
                    ),
                }
                };
                match stop {
                    Stop::Failed(_) => job.failures += 1,
                    Stop::Final(_) => job.failures = RETRIES + 1,
                    Stop::Memory(_) | Stop::Disk(_) => {}
                }
                let state = match stop {
                    Stop::Memory(bytes) => no_room(Needed::Memory(bytes), bytes, "memory", (self.memory)()),
                    Stop::Disk(bytes) => {
                        no_room(Needed::Disk(bytes), bytes, "disk space", (self.disk)(outer))
                    }
                    Stop::Failed(why) | Stop::Final(why) => State::Failed {
                        reason: format!("{}{why}", of(&archive)),
                        again_at: None,
                    },
                };
                match &state {
                    State::NoRoom { message, .. } => tracing::warn!("{message}"),
                    State::Failed { reason, .. } => tracing::warn!(
                        "Unable to extract the archives of {}: {reason}",
                        job.download.display()
                    ),
                    _ => {}
                }
                state
            }
        };
    }

    fn progress(&self, key: &Key, what: String) {
        if let Some(job) = self.jobs.lock().recover().jobs.get_mut(key) {
            if matches!(job.state, State::Running(_)) {
                job.state = State::Running(what);
            }
        }
    }
}

/// Why a download was not extracted, and which archive of it.
struct Trouble {
    archive: String,
    stop: Stop,
}

impl Trouble {
    fn failed(e: impl std::fmt::Display) -> Trouble {
        Trouble {
            archive: String::new(),
            stop: Stop::Failed(e.to_string()),
        }
    }
}

impl From<std::io::Error> for Trouble {
    fn from(e: std::io::Error) -> Trouble {
        Trouble::failed(e)
    }
}

/// One download being extracted.
struct Run<'a> {
    extractor: &'a Extractor,
    key: &'a Key,
    outer: &'a Path,
    guard: Guard,
    password: Option<String>,
    stages: u32,
    nested: usize,
}

impl Run<'_> {
    /// Every archive of the download extracted under `root`. Gives the files
    /// the archives are made of.
    fn download(mut self, download: &Path, root: &Path) -> Result<Vec<PathBuf>, Trouble> {
        // What a run that was cut short left.
        if self.outer.exists() {
            std::fs::remove_dir_all(self.outer)?;
        }
        std::fs::create_dir(self.outer)?;
        std::fs::create_dir(root)?;
        let base = if download.is_dir() {
            download
        } else {
            download.parent().unwrap_or(download)
        };
        let archives = archive::find(download)?;
        let mut files = Vec::new();
        for (i, archive) in archives.iter().enumerate() {
            let name = file_name(archive);
            let place = match archives.len() {
                1 => String::new(),
                many => format!(" ({} of {many})", i + 1),
            };
            self.extractor
                .progress(self.key, format!("Extracting {name}{place}"));
            tracing::debug!("Extracting {}", archive.display());
            let folder = archive.parent().and_then(|p| p.strip_prefix(base).ok());
            let volumes = archive::volumes(archive);
            let mut size = 0u64;
            for volume in &volumes {
                size = size.saturating_add(std::fs::metadata(volume)?.len());
            }
            self.guard.allow(
                size.saturating_mul(MAX_RATIO)
                    .saturating_add(self.extractor.spare),
            );
            self.unpack(archive, &root.join(folder.unwrap_or(Path::new(""))), 1)?;
            files.extend(volumes);
        }
        Ok(files)
    }

    /// An archive, with the archives in it, extracted into a folder that can
    /// have files already.
    fn unpack(&mut self, archive: &Path, into: &Path, depth: u32) -> Result<(), Trouble> {
        self.stages += 1;
        let stage = self.outer.join(format!(".stage-{}", self.stages));
        std::fs::create_dir(&stage)?;
        let memory = (self.extractor.memory)();
        archive::extract(
            archive,
            &stage,
            self.password.as_deref(),
            memory,
            self.guard.clone(),
        )
        .map_err(|stop| Trouble {
            archive: file_name(archive),
            stop,
        })?;
        for inner in archive::find(&stage)? {
            if depth == MAX_DEPTH || self.nested == MAX_NESTED {
                tracing::warn!(
                    "Not extracting {}: too many archives inside archives",
                    file_name(&inner)
                );
                continue;
            }
            self.nested += 1;
            let volumes = archive::volumes(&inner);
            self.unpack(&inner, inner.parent().unwrap_or(&stage), depth + 1)?;
            for volume in volumes {
                std::fs::remove_file(volume)?;
            }
        }
        merge(&stage, into, &archive::stem(archive))?;
        Ok(())
    }
}

/// The files of a folder moved into another. When one of them has the name
/// of a file already there, all go to a subfolder.
fn merge(from: &Path, into: &Path, name: &str) -> std::io::Result<()> {
    let files = archive::files_under(from)?;
    let relative: Vec<&Path> = files.iter().filter_map(|f| f.strip_prefix(from).ok()).collect();
    let free = |folder: &Path| !relative.iter().any(|file| folder.join(file).exists());
    let folder = std::iter::once(into.to_path_buf())
        .chain(std::iter::once(into.join(name)))
        .chain((2..).map(|n| into.join(format!("{name} {n}"))))
        .find(|folder| free(folder))
        .expect("the names do not end");
    for (file, relative) in files.iter().zip(&relative) {
        let target = folder.join(relative);
        if let Some(parent) = target.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::rename(file, target)?;
    }
    std::fs::remove_dir_all(from)
}

fn file_name(path: &Path) -> String {
    path.file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned()
}

/// The volumes of a download that is an archive with no folder, with their
/// sizes: the ones beside it come and go on their own. None for a folder.
fn lone_volumes(download: &Path) -> Vec<(PathBuf, u64)> {
    if !download.is_file() {
        return Vec::new();
    }
    archive::volumes(download)
        .into_iter()
        .map(|file| {
            let size = std::fs::metadata(&file).map_or(0, |m| m.len());
            (file, size)
        })
        .collect()
}

/// `{{password}}` in the path of a download.
fn password(download: &Path) -> Option<String> {
    let path = download.to_string_lossy();
    let (_, rest) = path.split_once("{{")?;
    let (password, _) = rest.split_once("}}")?;
    (!password.is_empty()).then(|| password.to_string())
}

fn in_words(bytes: u64) -> String {
    const MB: u64 = 1024 * 1024;
    if bytes >= 1024 * MB {
        format!("{:.1} GB", bytes as f64 / (1024 * MB) as f64)
    } else {
        format!("{} MB", bytes.div_ceil(MB))
    }
}

/// A download that is no longer to be extracted. One being extracted now is
/// told to stop, and the thread that does it deletes the folder.
fn forget(jobs: &mut Jobs, key: &Key) {
    if let Some(job) = jobs.jobs.remove(key) {
        job.cancelled.store(true, Ordering::Relaxed);
        if !matches!(job.state, State::Running(_)) {
            delete_folder(&job.outer);
        }
    }
}

/// The folders an earlier run of this application left beside the downloads,
/// deleted the first time a folder is looked at.
fn sweep(jobs: &mut Jobs, app: &'static str, parent: &Path) {
    if !jobs.swept.insert((app, parent.to_path_buf())) {
        return;
    }
    let Ok(entries) = std::fs::read_dir(parent) else {
        return;
    };
    let prefix = format!("{PREFIX}{app}-");
    for entry in entries.flatten() {
        let ours = entry.file_name().to_string_lossy().starts_with(&prefix)
            && entry.file_type().is_ok_and(|kind| kind.is_dir());
        if ours && !jobs.jobs.values().any(|job| job.outer == entry.path()) {
            tracing::debug!("Deleting {}, left by an extraction", entry.path().display());
            delete_folder(&entry.path());
        }
    }
}

fn delete_folder(folder: &Path) {
    match std::fs::remove_dir_all(folder) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
            tracing::warn!(error = %e, "Unable to delete {}", folder.display());
        }
        _ => {}
    }
}

fn delete_files(files: &[PathBuf]) {
    for file in files {
        match std::fs::remove_file(file) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
                tracing::warn!(error = %e, "Unable to delete {}", file.display());
            }
            _ => tracing::debug!("Deleted {}, extracted and imported", file.display()),
        }
    }
}
