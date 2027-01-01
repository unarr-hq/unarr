//! Files on disk: the originals' `DiskTransferService`, `RecycleBinProvider`
//! and `MediaFileAttributeService`, for what the import and the renames
//! need: move, hardlink-or-copy, copy, send to the recycling bin, set
//! permissions, create and prune folders.

use std::collections::VecDeque;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use chrono::{DateTime, Utc};

use crate::store::config::MediaManagementConfig;

/// `TransferMode`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TransferMode {
    Move,
    Copy,
    HardLinkOrCopy,
}

#[derive(Debug, thiserror::Error)]
pub enum TransferError {
    #[error("Episode file path does not exist: {0}")]
    SourceMissing(String),
    #[error("File not moved, source and destination are the same: {0}")]
    SameFile(String),
    #[error("Destination already exists: {0}")]
    DestinationExists(String),
    #[error("The file to import is the one already in the library: {0}")]
    AlreadyInLibrary(String),
    #[error("Root folder '{0}' was not found.")]
    RootFolderMissing(String),
    #[error("Unable to move '{path}' to the recycling bin: '{destination}'")]
    RecycleBin { path: String, destination: String },
    #[error("{0}")]
    Io(#[from] io::Error),
}

/// A move that never replaces a file, as .NET's `File.Move` on Unix: a
/// link, which fails when the target exists even if another move got
/// there after the check, then the source unlinked. On another file
/// system, a verified copy; where links are not supported, a rename.
fn move_no_replace(source: &Path, target: &Path) -> Result<(), TransferError> {
    match fs::hard_link(source, target) {
        Ok(()) => {
            if let Err(e) = fs::remove_file(source) {
                // Leave the source as it was.
                let _ = fs::remove_file(target);
                return Err(e.into());
            }
            Ok(())
        }
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
            Err(TransferError::DestinationExists(target.display().to_string()))
        }
        Err(e) if e.raw_os_error() == Some(libc::EXDEV) => move_by_copy(source, target),
        Err(_) => match fs::rename(source, target) {
            Ok(()) => Ok(()),
            Err(e) if e.raw_os_error() == Some(libc::EXDEV) => move_by_copy(source, target),
            Err(e) => Err(e.into()),
        },
    }
}

/// A move to another file system: a copy, its size verified, that is on the
/// disk before the source goes, so that a power cut leaves one of the two.
fn move_by_copy(source: &Path, target: &Path) -> Result<(), TransferError> {
    copy_verified(source, target)?;
    if let Err(e) = sync_to_disk(target) {
        let _ = fs::remove_file(target);
        return Err(e.into());
    }
    fs::remove_file(source)?;
    Ok(())
}

/// The file written through to the disk, with its name in its folder. A file
/// system that cannot do it (some network and FUSE ones) is taken as it is.
fn sync_to_disk(file: &Path) -> io::Result<()> {
    match fs::File::open(file)?.sync_all() {
        Err(e)
            if !matches!(
                e.raw_os_error(),
                Some(libc::EINVAL | libc::ENOSYS | libc::EOPNOTSUPP)
            ) =>
        {
            return Err(e)
        }
        _ => {}
    }
    if let Some(folder) = file.parent() {
        let _ = fs::File::open(folder).and_then(|f| f.sync_all());
    }
    Ok(())
}

/// A renamed file put back under the name its row still has.
pub fn undo_rename(renamed: &str, previous: &str) {
    if let Err(e) = transfer_file(Path::new(renamed), Path::new(previous), TransferMode::Move) {
        tracing::error!(error = %e, "Failed to move {renamed} back to {previous}");
    }
}

/// `TransferFile(source, target, mode)`: the target's folder exists when
/// this is called. A move across filesystems copies then deletes; a
/// hardlink that fails falls back to a copy; the result says what happened.
/// A symbolic link stays one: it is made anew at the target.
pub fn transfer_file(
    source: &Path,
    target: &Path,
    mode: TransferMode,
) -> Result<TransferMode, TransferError> {
    if !source.is_file() {
        return Err(TransferError::SourceMissing(source.display().to_string()));
    }
    if only_case_differs(source, target) {
        if mode != TransferMode::Move {
            return Err(TransferError::SameFile(source.display().to_string()));
        }
        // Out of the way first: on a file system that ignores case the
        // target is the source itself.
        let aside = aside(source);
        fs::rename(source, &aside)?;
        let moved = if target.exists() {
            Err(TransferError::DestinationExists(target.display().to_string()))
        } else {
            fs::rename(&aside, target).map_err(TransferError::from)
        };
        return match moved {
            Ok(()) => Ok(TransferMode::Move),
            Err(e) => {
                fs::rename(&aside, source)?;
                Err(e)
            }
        };
    }
    if same_path(source, target) {
        return Err(TransferError::SameFile(source.display().to_string()));
    }
    if target.exists() {
        return Err(TransferError::DestinationExists(target.display().to_string()));
    }
    let is_link = source.is_symlink();
    match mode {
        TransferMode::Move => {
            if is_link {
                relink(source, target)?;
                if let Err(e) = fs::remove_file(source) {
                    let _ = fs::remove_file(target);
                    return Err(e.into());
                }
            } else {
                move_no_replace(source, target)?;
            }
            Ok(TransferMode::Move)
        }
        TransferMode::Copy | TransferMode::HardLinkOrCopy if is_link => {
            relink(source, target)?;
            Ok(TransferMode::Copy)
        }
        TransferMode::Copy => {
            copy_verified(source, target)?;
            Ok(TransferMode::Copy)
        }
        TransferMode::HardLinkOrCopy => match fs::hard_link(source, target) {
            Ok(()) => Ok(TransferMode::HardLinkOrCopy),
            Err(e) => {
                tracing::debug!(error = %e, "hardlink failed, copying instead");
                copy_verified(source, target)?;
                Ok(TransferMode::Copy)
            }
        },
    }
}

/// Whether two paths are one but for the case of their letters.
fn only_case_differs(a: &Path, b: &Path) -> bool {
    a != b && a.to_string_lossy().to_lowercase() == b.to_string_lossy().to_lowercase()
}

/// The name a file or a folder has while only its case changes.
fn aside(path: &Path) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(".backup~");
    name.into()
}

/// The link at `source` made again at `target`: as it is in the same
/// folder, else with the folder it is in before a relative one.
fn relink(source: &Path, target: &Path) -> io::Result<()> {
    let points_to = fs::read_link(source)?;
    let points_to = match source.parent() {
        Some(folder) if target.parent() != Some(folder) => folder.join(points_to),
        _ => points_to,
    };
    symlink(&points_to, target)
}

fn symlink(points_to: &Path, target: &Path) -> io::Result<()> {
    #[cfg(unix)]
    return std::os::unix::fs::symlink(points_to, target);
    #[cfg(not(unix))]
    return Err(io::Error::other(format!(
        "{} would be a link to {}",
        target.display(),
        points_to.display()
    )));
}

fn copy_verified(source: &Path, target: &Path) -> Result<(), TransferError> {
    let expected = fs::metadata(source)?.len();
    // `TryCopyFileVerified` deletes the target whatever went wrong: a copy
    // that stops half way (a full disk, a share that drops) must not leave
    // a truncated file for the next scan to take as the real one.
    let copied = fs::copy(source, target).inspect_err(|_| {
        let _ = fs::remove_file(target);
    })?;
    if copied != expected {
        let _ = fs::remove_file(target);
        return Err(io::Error::other(format!(
            "copy of {} wrote {copied} bytes of {expected}",
            source.display()
        ))
        .into());
    }
    // .NET's copy keeps the dates of the file, and does not fail over them.
    if let Ok(dates) = fs::metadata(source) {
        let mut times = fs::FileTimes::new();
        if let Ok(at) = dates.accessed() {
            times = times.set_accessed(at);
        }
        if let Ok(at) = dates.modified() {
            times = times.set_modified(at);
        }
        let _ = fs::File::open(target).and_then(|f| f.set_times(times));
    }
    Ok(())
}

fn same_path(a: &Path, b: &Path) -> bool {
    a == b
        || match (fs::canonicalize(a), fs::canonicalize(b)) {
            (Ok(x), Ok(y)) => x == y,
            _ => false,
        }
}

/// Whether two paths lead to one file or folder, through a link or a second
/// mount.
pub fn same_file(a: &Path, b: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let id = |path: &Path| fs::metadata(path).ok().map(|m| (m.dev(), m.ino()));
        id(a).is_some_and(|a| id(b) == Some(a))
    }
    #[cfg(not(unix))]
    same_path(a, b)
}

/// An import is refused when one of its `sources` is one of the library files
/// it would replace, by another path or through a link to it: to remove the
/// library's would lose it. Two names of one file, hard links or symbolic
/// ones, are two: to remove the library's leaves the other.
pub fn ensure_not_in_library<'a>(
    sources: impl IntoIterator<Item = &'a str>,
    library_files: impl IntoIterator<Item = &'a str>,
) -> Result<(), TransferError> {
    #[cfg(unix)]
    let id = |path: &Path| {
        use std::os::unix::fs::MetadataExt;
        fs::symlink_metadata(path).ok().map(|m| (m.dev(), m.ino()))
    };
    #[cfg(not(unix))]
    let id = |path: &Path| fs::canonicalize(path).ok();
    let sources: Vec<_> = sources
        .into_iter()
        .flat_map(|path| [Some(PathBuf::from(path)), fs::canonicalize(path).ok()])
        .flatten()
        .filter_map(|path| Some((id(&path)?, path)))
        .collect();
    for file in library_files {
        let file = Path::new(file);
        let Some(library) = id(file) else { continue };
        if sources
            .iter()
            .any(|(source, path)| *source == library && same_name(path, file))
        {
            return Err(TransferError::AlreadyInLibrary(file.display().to_string()));
        }
    }
    Ok(())
}

/// Whether two paths to one file are one name of it, not two hard links: they
/// are in one folder, which does not list both. The folder is asked because
/// its file system may ignore case.
fn same_name(a: &Path, b: &Path) -> bool {
    let (Some(folder), Some(other)) = (a.parent(), b.parent()) else {
        return true;
    };
    if !same_file(folder, other) {
        return false;
    }
    let listed = |name| {
        fs::read_dir(folder)
            .is_ok_and(|entries| entries.flatten().any(|e| Some(e.file_name().as_os_str()) == name))
    };
    a.file_name() == b.file_name() || !listed(a.file_name()) || !listed(b.file_name())
}

/// Whether `file`, listed under `folder`, is in a folder that a link leads to
/// outside of it: such a file is not the download's to give away. The way to
/// `folder` itself may go through links; a link to a file moves as a link.
pub fn is_linked_from_outside(folder: Option<&str>, file: &str) -> bool {
    let Some(folder) = folder.map(Path::new) else {
        return false;
    };
    let Some(parent) = Path::new(file)
        .parent()
        .filter(|parent| parent.starts_with(folder))
    else {
        return false;
    };
    match (fs::canonicalize(folder), fs::canonicalize(parent)) {
        (Ok(folder), Ok(parent)) => !parent.starts_with(folder),
        _ => true,
    }
}

/// `RecycleBinProvider.DeleteFile(path, subfolder)`: to the recycling bin
/// when one is configured (under `subfolder`, numbered when the name is
/// taken), else deleted for good. Returns where the file went.
pub fn recycle_file(
    config: &MediaManagementConfig,
    path: &Path,
    subfolder: &str,
) -> Result<Option<PathBuf>, TransferError> {
    let bin = config.recycle_bin.trim();
    if bin.is_empty() {
        tracing::info!(
            "Recycling Bin has not been configured, deleting permanently. {}",
            path.display()
        );
        fs::remove_file(path)?;
        return Ok(None);
    }
    let folder = Path::new(bin).join(subfolder.trim_start_matches('/'));
    fs::create_dir_all(&folder).map_err(|e| {
        tracing::error!(error = %e, "Unable to create the folder '{}' in the recycling bin", folder.display());
        TransferError::RecycleBin {
            path: path.display().to_string(),
            destination: folder.display().to_string(),
        }
    })?;
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let stem = path
        .file_stem()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let ext = path
        .extension()
        .map(|e| format!(".{}", e.to_string_lossy()))
        .unwrap_or_default();
    let mut destination = folder.join(&name);
    let mut index = 1;
    while destination.exists() {
        index += 1;
        destination = if ext.is_empty() {
            folder.join(format!("{name}_{index}"))
        } else {
            folder.join(format!("{stem}_{index}{ext}"))
        };
    }
    tracing::debug!("Moving '{}' to '{}'", path.display(), destination.display());
    transfer_file(path, &destination, TransferMode::Move).map_err(|e| {
        tracing::error!(error = %e, "Unable to move '{}' to the recycling bin", path.display());
        TransferError::RecycleBin {
            path: path.display().to_string(),
            destination: destination.display().to_string(),
        }
    })?;
    set_last_write_time(&destination, Utc::now());
    Ok(Some(destination))
}

/// `RecycleBinProvider.DeleteFolder`.
pub fn recycle_folder(config: &MediaManagementConfig, path: &Path) -> Result<(), TransferError> {
    let bin = config.recycle_bin.trim();
    if bin.is_empty() {
        tracing::info!(
            "Recycling Bin has not been configured, deleting permanently. {}",
            path.display()
        );
        fs::remove_dir_all(path)?;
        return Ok(());
    }
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let destination = Path::new(bin).join(name);
    move_folder(path, &destination)?;
    set_last_write_time(&destination, Utc::now());
    for file in files_under(&destination)? {
        set_last_write_time(&file, Utc::now());
    }
    Ok(())
}

/// `RecycleBinProvider.Cleanup` (`CleanUpRecycleBin`, daily): the files
/// that have been in the bin for more than the configured days are
/// deleted, and the folders left empty with them. Returns how many files
/// went; nothing happens without a bin, or with the days at zero.
pub fn clean_up_recycle_bin(config: &MediaManagementConfig, now: DateTime<Utc>) -> usize {
    let bin = config.recycle_bin.trim();
    if bin.is_empty() {
        tracing::info!("Recycle Bin has not been configured, cannot cleanup.");
        return 0;
    }
    let days = config.recycle_bin_cleanup_days;
    if days == 0 {
        tracing::info!("Automatic cleanup of Recycle Bin is disabled");
        return 0;
    }
    tracing::info!("Removing items older than {days} days from the recycling bin");
    let files = match files_under(Path::new(bin)) {
        Ok(files) => files,
        Err(e) => {
            tracing::warn!(error = %e, "Unable to read the Recycling Bin {bin}");
            return 0;
        }
    };
    let mut removed = 0;
    for file in files {
        // The time it was put in the bin: `recycle_file` stamps it.
        let written: Option<DateTime<Utc>> = fs::metadata(&file)
            .and_then(|m| m.modified())
            .ok()
            .map(DateTime::<Utc>::from);
        if written.is_none_or(|at| at + chrono::Duration::days(days) > now) {
            tracing::debug!("File hasn't expired yet, skipping: {}", file.display());
            continue;
        }
        match fs::remove_file(&file) {
            Ok(()) => removed += 1,
            Err(e) => tracing::warn!(error = %e, "Unable to delete {}", file.display()),
        }
    }
    remove_empty_subfolders(Path::new(bin));
    tracing::debug!("Recycling Bin has been cleaned up.");
    removed
}

/// What was there when its folder was listed and is not any more.
fn gone(e: &io::Error) -> bool {
    matches!(e.kind(), io::ErrorKind::NotFound | io::ErrorKind::NotADirectory)
}

/// Whether the error says that nothing is there: a link that leads round in
/// circles leads nowhere.
pub fn absent(e: &io::Error) -> bool {
    gone(e) || e.raw_os_error() == Some(libc::ELOOP)
}

/// Whether the folder is there; a link that leads round in circles is none.
/// A disk that cannot say is an error: a scan that took it for "no" would
/// forget every file below it.
pub fn folder_exists(path: &Path) -> io::Result<bool> {
    match fs::metadata(path) {
        Ok(m) => Ok(m.is_dir()),
        Err(e) if absent(&e) => Ok(false),
        Err(e) => Err(e),
    }
}

/// Every file under `root`, recursively, sorted. A link to a folder is a
/// folder, as .NET lists them. A folder that denies access is passed over,
/// as the originals do (`IgnoreInaccessible`). Any other error ends the
/// walk: files out of reach for a moment are not files gone.
pub fn files_under(root: &Path) -> io::Result<Vec<PathBuf>> {
    let mut files = files_as_listed(root)?;
    files.sort();
    Ok(files)
}

/// [`files_under`] in the order the disk gives them, a folder's files before
/// those of its subfolders, as .NET lists them: of two files that are equally
/// good for an import, the originals take the first.
pub fn files_as_listed(root: &Path) -> io::Result<Vec<PathBuf>> {
    walk(root, |e| e.kind() == io::ErrorKind::PermissionDenied)
}

/// [`files_under`] for who deletes a folder with nothing left in it: one
/// that denies access is an error too.
pub fn all_files_under(root: &Path) -> io::Result<Vec<PathBuf>> {
    let mut files = walk(root, |_| false)?;
    files.sort();
    Ok(files)
}

fn walk(root: &Path, pass_over: fn(&io::Error) -> bool) -> io::Result<Vec<PathBuf>> {
    let mut out = Vec::new();
    // Each folder with those the walk left through a link to reach it.
    let mut queue = VecDeque::from([(root.to_path_buf(), Vec::new())]);
    while let Some((dir, left)) = queue.pop_front() {
        let entries = match fs::read_dir(&dir) {
            Ok(entries) => entries,
            Err(e) if pass_over(&e) || (dir != root && gone(&e)) => continue,
            Err(e) => return Err(e),
        };
        for entry in entries {
            let entry = entry?;
            let path = entry.path();
            let kind = match entry.file_type() {
                Ok(kind) => kind,
                Err(e) if pass_over(&e) || gone(&e) => continue,
                Err(e) => return Err(e),
            };
            if kind.is_dir() {
                queue.push_back((path, left.clone()));
            } else if kind.is_symlink() && links_to_folder(&path)? {
                match follow(&dir, &path, &left) {
                    Ok(Some(left)) => queue.push_back((path, left)),
                    Ok(None) => {}
                    Err(e) if pass_over(&e) || gone(&e) => {}
                    Err(e) => return Err(e),
                }
            } else if kind.is_file() || kind.is_symlink() {
                out.push(path);
            }
        }
    }
    Ok(out)
}

/// The files directly under `root`, links to one too, with the errors of
/// [`files_under`].
pub fn files_directly_under(root: &Path) -> io::Result<Vec<PathBuf>> {
    let entries = match fs::read_dir(root) {
        Err(e) if e.kind() == io::ErrorKind::PermissionDenied => return Ok(Vec::new()),
        entries => entries?.collect::<io::Result<Vec<_>>>()?,
    };
    Ok(entries.iter().map(|e| e.path()).filter(|p| p.is_file()).collect())
}

/// Whether a link leads to a folder: not when it leads nowhere, round in
/// circles or where access is denied.
fn links_to_folder(link: &Path) -> io::Result<bool> {
    match folder_exists(link) {
        Err(e) if e.kind() == io::ErrorKind::PermissionDenied => Ok(false),
        known => known,
    }
}

/// The folders the walk left through a link on its way to `link`, `dir`, the
/// one `link` is in, the last; `None` when it leads back to one above them.
fn follow(dir: &Path, link: &Path, left: &[PathBuf]) -> io::Result<Option<Vec<PathBuf>>> {
    let mut left = left.to_vec();
    left.push(fs::canonicalize(dir)?);
    let leads_to = fs::canonicalize(link)?;
    let leads_back = left.iter().any(|folder| folder.starts_with(&leads_to));
    Ok((!leads_back).then_some(left))
}

/// Every directory directly under `root`, links to one too, sorted; none
/// when `root` cannot be read.
pub fn directories_under(root: &Path) -> Vec<PathBuf> {
    subfolders(root).unwrap_or_default()
}

/// [`directories_under`], for who must not miss one.
fn subfolders(root: &Path) -> io::Result<Vec<PathBuf>> {
    let mut out = Vec::new();
    for entry in fs::read_dir(root)? {
        let entry = entry?;
        let kind = entry.file_type()?;
        if kind.is_dir() || kind.is_symlink() && entry.path().is_dir() {
            out.push(entry.path());
        }
    }
    out.sort();
    Ok(out)
}

/// `FolderEmpty`. A folder that cannot be read is an error: a scan that took
/// it for "not empty" would forget every file below it.
pub fn folder_empty(path: &Path) -> io::Result<bool> {
    Ok(fs::read_dir(path)?.next().transpose()?.is_none())
}

/// `RemoveEmptySubfolders`: every empty folder below `path`, deepest first.
pub fn remove_empty_subfolders(path: &Path) {
    let mut dirs: Vec<PathBuf> = Vec::new();
    let mut stack = vec![(path.to_path_buf(), Vec::new())];
    while let Some((dir, left)) = stack.pop() {
        for sub in directories_under(&dir) {
            let left = if sub.is_symlink() {
                follow(&dir, &sub, &left).ok().flatten()
            } else {
                Some(left.clone())
            };
            if let Some(left) = left {
                dirs.push(sub.clone());
                stack.push((sub, left));
            }
        }
    }
    dirs.sort_by_key(|d| std::cmp::Reverse(d.components().count()));
    for d in dirs {
        if folder_empty(&d).unwrap_or(false) {
            let _ = if d.is_symlink() {
                fs::remove_file(&d)
            } else {
                fs::remove_dir(&d)
            };
        }
    }
}

/// `MediaFileAttributeService.SetFilePermissions` / `SetFolderPermissions`
/// on Linux: the configured folder mode, files without the execute bits,
/// the group when one is named.
pub fn set_permissions(config: &MediaManagementConfig, path: &Path) {
    if !config.set_permissions_linux {
        return;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let Ok(folder_mode) = u32::from_str_radix(config.chmod_folder.trim(), 8) else {
            tracing::warn!(
                "Unable to apply permissions to: {}: bad folder mode {}",
                path.display(),
                config.chmod_folder
            );
            return;
        };
        let is_dir = path.is_dir();
        // The originals derive the file mode from the folder mode by
        // dropping the execute bits, and keep the set-group-id and sticky
        // bits the path has unless the setting has four digits.
        let mut mode = if is_dir { folder_mode } else { folder_mode & !0o111 };
        if config.chmod_folder.trim().len() < 4 {
            if let Ok(now) = fs::metadata(path) {
                mode |= now.permissions().mode() & 0o7000;
            }
        }
        if let Err(e) = fs::set_permissions(path, fs::Permissions::from_mode(mode)) {
            tracing::warn!(error = %e, "Unable to apply permissions to: {}", path.display());
        }
        let group = config.chown_group.trim();
        if !group.is_empty() {
            if let Err(e) = chown_group(path, group) {
                tracing::warn!(error = %e, "Unable to apply group {group} to: {}", path.display());
            }
        }
    }
    #[cfg(not(unix))]
    {
        let _ = path;
    }
}

#[cfg(unix)]
fn chown_group(path: &Path, group: &str) -> io::Result<()> {
    use crate::sync::Recover;
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt;
    let gid: libc::gid_t = match group.parse::<u32>() {
        Ok(n) => n,
        Err(_) => {
            let c = CString::new(group).map_err(|_| io::Error::other("bad group name"))?;
            // Every call answers in the same storage: one at a time, until
            // the answer is read.
            static ONE_AT_A_TIME: std::sync::Mutex<()> = std::sync::Mutex::new(());
            let _one = ONE_AT_A_TIME.lock().recover();
            // SAFETY: getgrnam takes a NUL-terminated name and returns a
            // pointer to static storage or NULL.
            let gr = unsafe { libc::getgrnam(c.as_ptr()) };
            if gr.is_null() {
                return Err(io::Error::other(format!("unknown group {group}")));
            }
            // SAFETY: non-null, points at a valid group record.
            unsafe { (*gr).gr_gid }
        }
    };
    let c = CString::new(path.as_os_str().as_bytes()).map_err(|_| io::Error::other("bad path"))?;
    // SAFETY: valid NUL-terminated path; -1 leaves the owner alone.
    let rc = unsafe { libc::chown(c.as_ptr(), u32::MAX, gid) };
    if rc != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

/// `FileSetLastWriteTime`, errors swallowed as the originals swallow them.
pub fn set_last_write_time(path: &Path, at: DateTime<Utc>) {
    let _ = try_set_last_write_time(path, at);
}

/// `FileSetLastWriteTime`, for the callers that tell a refusal from a
/// success: a file on a share the process does not own keeps its date.
pub fn try_set_last_write_time(path: &Path, at: DateTime<Utc>) -> io::Result<()> {
    // Opened for reading: the time is the owner's to set, and a file that
    // cannot be written must still say when it reached the recycling bin.
    fs::File::open(path)?.set_modified(std::time::SystemTime::from(at))
}

/// `SetFolderLastWriteTime`: the folder an import or a rename changed takes
/// the file's date, on Windows alone.
pub fn set_folder_last_write_time(path: &Path, at: DateTime<Utc>) {
    if cfg!(windows) {
        set_last_write_time(path, at);
    }
}

/// `GetFileSize`: that of the file a link leads to, and an error when it
/// leads nowhere. A link that leads round in circles has its own.
pub fn file_size(path: &str) -> io::Result<i64> {
    match fs::metadata(path) {
        Err(e) if e.raw_os_error() == Some(libc::ELOOP) => fs::symlink_metadata(path),
        known => known,
    }
    .map(|m| m.len() as i64)
}

/// `FileGetLastWrite`.
pub fn last_write_time(path: &Path) -> Option<DateTime<Utc>> {
    fs::metadata(path)
        .ok()?
        .modified()
        .ok()
        .map(DateTime::<Utc>::from)
}

/// `CreateFolder` up to the root, with the configured permissions on each
/// folder created.
pub fn create_folder(config: &MediaManagementConfig, path: &Path) -> io::Result<Vec<PathBuf>> {
    let mut created = Vec::new();
    let mut missing = Vec::new();
    let mut current = Some(path);
    while let Some(p) = current {
        if p.exists() {
            break;
        }
        missing.push(p.to_path_buf());
        current = p.parent();
    }
    for p in missing.iter().rev() {
        fs::create_dir(p)?;
        set_permissions(config, p);
        created.push(p.clone());
    }
    Ok(created)
}

/// `DiskTransferService.TransferFolder(source, destination, Move)`: a
/// rename when both are on one file system and the destination is not
/// there yet, else every file moved, into what the destination holds, then
/// the source removed.
///
/// Two paths to one folder (a link, a second mount) have nothing to move.
/// The original does not look, and deletes every file as the one in its way.
pub fn move_folder(source: &Path, destination: &Path) -> io::Result<()> {
    if source != destination && !only_case_differs(source, destination) && same_file(source, destination) {
        return Ok(());
    }
    move_into(source, destination)
}

/// The link at `source` moved to `target` with the item it is in. What it
/// leads to stays where it is, unless it is moved along with it: then a
/// relative link leads there still.
/// shortcut: a relative link up and into another folder of the item keeps
/// leading to the old place; resolve it from the item's folder if someone
/// has such links.
fn move_link(source: &Path, target: &Path) -> io::Result<()> {
    let text = fs::read_link(source)?;
    let beside = source.parent().and_then(|folder| fs::canonicalize(folder).ok());
    match fs::canonicalize(source) {
        Ok(leads_to) if text.is_relative() && !beside.is_some_and(|folder| leads_to.starts_with(folder)) => {
            symlink(&leads_to, target)?
        }
        _ => symlink(&text, target)?,
    }
    fs::remove_file(source)
}

fn move_into(source: &Path, destination: &Path) -> io::Result<()> {
    if source == destination || (!only_case_differs(source, destination) && same_file(source, destination)) {
        return Err(io::Error::other(format!(
            "Source and destination can't be the same {}",
            source.display()
        )));
    }
    if let Some(parent) = destination.parent() {
        fs::create_dir_all(parent)?;
    }
    if only_case_differs(source, destination) && destination.is_dir() {
        // On a file system that ignores case the destination is the source.
        let aside = aside(source);
        fs::rename(source, &aside)?;
        if !destination.is_dir() {
            return fs::rename(&aside, destination);
        }
        fs::rename(&aside, source)?;
    }
    if !destination.is_dir() {
        match fs::rename(source, destination) {
            Err(e) if e.raw_os_error() == Some(libc::EXDEV) => {}
            done => return done,
        }
        if source.is_symlink() {
            return move_link(source, destination);
        }
        fs::create_dir(destination)?;
        if let Ok(like) = fs::metadata(source) {
            let _ = fs::set_permissions(destination, like.permissions());
        }
    }
    let name = |path: &Path| {
        path.file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default()
    };
    for folder in subfolders(source)? {
        if folder.is_symlink() {
            move_link(&folder, &destination.join(name(&folder)))?;
        } else if !name(&folder).starts_with(".nfs") {
            move_into(&folder, &destination.join(name(&folder)))?;
        }
    }
    let files = || -> io::Result<Vec<PathBuf>> {
        let entries = fs::read_dir(source)?.collect::<io::Result<Vec<_>>>()?;
        Ok(entries.iter().map(|e| e.path()).filter(|p| !p.is_dir()).collect())
    };
    for file in files()? {
        let name = name(&file);
        if name.starts_with(".nfs") || name == "debug.log" || name.ends_with(".socket") {
            continue;
        }
        let target = destination.join(&name);
        if file.is_symlink() && same_file(&file, &target) {
            return Err(io::Error::other(format!(
                "{} is a link to {}, which it would replace",
                file.display(),
                target.display()
            )));
        }
        if target.is_symlink() || target.exists() {
            fs::remove_file(&target)?;
        }
        if file.is_symlink() {
            move_link(&file, &target)?;
        } else {
            transfer_file(&file, &target, TransferMode::Move).map_err(io::Error::other)?;
        }
    }
    let left: u64 = files()?
        .iter()
        .filter_map(|f| fs::metadata(f).ok())
        .map(|m| m.len())
        .sum();
    if left > 100 * 1024 * 1024 {
        return Err(io::Error::other(format!(
            "Large files still exist in {} after folder move, not deleting source folder",
            source.display()
        )));
    }
    fs::remove_dir_all(source)
}

/// Folders below `folder` nested until their path is longer than the system
/// opens: reading the last ones fails, for root too, and not for want of
/// permission.
#[cfg(test)]
pub(crate) fn nest_out_of_reach(folder: &Path) {
    let name = "d".repeat(50);
    let nest = |from: &Path| {
        let mut end = from.to_path_buf();
        while end.as_os_str().len() < libc::PATH_MAX as usize / 2 + 150 {
            end.push(&name);
        }
        fs::create_dir_all(&end).unwrap();
        end
    };
    let aside = folder.join("aside");
    nest(&aside);
    fs::rename(aside.join(&name), nest(folder).join(&name)).unwrap();
    fs::remove_dir(&aside).unwrap();
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp() -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("unarr-transfer-{}-{}", std::process::id(), rand_suffix()));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn rand_suffix() -> u128 {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    }

    /// A copy that fails after the target exists: `/proc/self/mem` opens
    /// and cannot be read from its start.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_copy_that_fails_half_way_leaves_no_target() {
        let dir = temp();
        let target = dir.join("partial.mkv");
        let result = copy_verified(Path::new("/proc/self/mem"), &target);
        assert!(result.is_err(), "reading /proc/self/mem from offset 0 fails");
        assert!(!target.exists(), "the partial copy was left behind");
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn a_move_by_copy_leaves_one_file_and_a_failed_one_the_source() {
        let dir = temp();
        let (source, target) = (dir.join("a.flv"), dir.join("b.flv"));
        fs::write(&source, b"film").unwrap();
        assert!(move_by_copy(&source, &dir.join("missing/b.flv")).is_err());
        assert_eq!(fs::read(&source).unwrap(), b"film");
        move_by_copy(&source, &target).unwrap();
        assert!(!source.exists());
        assert_eq!(fs::read(&target).unwrap(), b"film");
        assert!(
            sync_to_disk(&source).is_err(),
            "a file that is not there is not synced"
        );
        fs::remove_dir_all(dir).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn a_linked_folder_leads_outside_of_a_download() {
        use std::os::unix::fs::symlink;
        let dir = temp();
        for folder in ["download/sub", "other"] {
            fs::create_dir_all(dir.join(folder)).unwrap();
        }
        symlink(dir.join("other"), dir.join("download/out")).unwrap();
        symlink(dir.join("download/sub"), dir.join("download/in")).unwrap();
        symlink(dir.join("download"), dir.join("linked")).unwrap();
        let path = |relative: &str| dir.join(relative).to_string_lossy().into_owned();
        let outside = |folder: &str, file: &str| is_linked_from_outside(Some(&path(folder)), &path(file));
        assert!(outside("download", "download/out/a.flv"));
        assert!(outside("linked", "linked/out/a.flv"));
        assert!(!outside("download", "download/a.flv"));
        assert!(!outside("download", "download/in/a.flv"));
        assert!(
            !outside("linked", "linked/sub/a.flv"),
            "the way to the download may be a link"
        );
        assert!(!outside("download", "other/a.flv"), "not listed in the download");
        assert!(!is_linked_from_outside(None, &path("download/out/a.flv")));
        fs::remove_dir_all(dir).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn a_library_file_is_not_its_own_replacement() {
        use std::os::unix::fs::symlink;
        let dir = temp();
        let path = |relative: &str| dir.join(relative).to_string_lossy().into_owned();
        for file in ["library.flv", "other.flv", "remote.flv"] {
            fs::write(dir.join(file), file).unwrap();
        }
        symlink(&dir, dir.join("folder")).unwrap();
        symlink(dir.join("library.flv"), dir.join("link.flv")).unwrap();
        fs::hard_link(dir.join("library.flv"), dir.join("hard.flv")).unwrap();
        let own = |source: &str, library: &str| {
            ensure_not_in_library([path(source).as_str()], [path(library).as_str()]).is_err()
        };
        symlink(dir.join("hard.flv"), dir.join("to-hard.flv")).unwrap();
        for source in ["library.flv", "folder/library.flv", "link.flv"] {
            assert!(own(source, "library.flv"), "{source}");
        }
        // Another name of the file: it stays when the library's goes.
        for source in ["hard.flv", "folder/hard.flv", "to-hard.flv", "other.flv"] {
            assert!(!own(source, "library.flv"), "{source}");
        }
        assert!(!own("missing.flv", "missing.flv"));
        // A library of links: another link to the same file replaces one.
        symlink(dir.join("remote.flv"), dir.join("in-library.flv")).unwrap();
        symlink(dir.join("remote.flv"), dir.join("in-download.flv")).unwrap();
        assert!(!own("in-download.flv", "in-library.flv"));
        assert!(own("folder/in-library.flv", "in-library.flv"));
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn moves_links_and_copies() {
        let dir = temp();
        let src = dir.join("a.mkv");
        fs::write(&src, b"video").unwrap();
        let linked = dir.join("b.mkv");
        assert_eq!(
            transfer_file(&src, &linked, TransferMode::HardLinkOrCopy).unwrap(),
            TransferMode::HardLinkOrCopy
        );
        assert_eq!(fs::read(&linked).unwrap(), b"video");
        let copied = dir.join("c.mkv");
        assert_eq!(
            transfer_file(&src, &copied, TransferMode::Copy).unwrap(),
            TransferMode::Copy
        );
        let moved = dir.join("sub").join("d.mkv");
        fs::create_dir_all(moved.parent().unwrap()).unwrap();
        assert_eq!(
            transfer_file(&src, &moved, TransferMode::Move).unwrap(),
            TransferMode::Move
        );
        assert!(!src.exists());
        assert!(matches!(
            transfer_file(&moved, &moved, TransferMode::Move),
            Err(TransferError::SameFile(_))
        ));
        assert!(matches!(
            transfer_file(&moved, &copied, TransferMode::Move),
            Err(TransferError::DestinationExists(_))
        ));
        assert!(matches!(
            transfer_file(&src, &dir.join("e.mkv"), TransferMode::Move),
            Err(TransferError::SourceMissing(_))
        ));
        fs::remove_dir_all(&dir).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn links_stay_links() {
        use std::os::unix::fs::symlink;
        let dir = temp();
        fs::write(dir.join("real.mkv"), b"video").unwrap();
        for folder in ["downloads", "library"] {
            fs::create_dir_all(dir.join(folder)).unwrap();
        }
        let link = dir.join("downloads/a.mkv");
        symlink("../real.mkv", &link).unwrap();
        let elsewhere = dir.join("downloads").join("../real.mkv");
        for (name, mode, done) in [
            ("b.mkv", TransferMode::Copy, TransferMode::Copy),
            ("c.mkv", TransferMode::HardLinkOrCopy, TransferMode::Copy),
            ("d.mkv", TransferMode::Move, TransferMode::Move),
        ] {
            let target = dir.join("library").join(name);
            assert_eq!(transfer_file(&link, &target, mode).unwrap(), done);
            assert_eq!(fs::read_link(&target).unwrap(), elsewhere);
            assert_eq!(fs::read(&target).unwrap(), b"video");
        }
        assert!(!link.is_symlink(), "moved");
        // In the same folder it points where it did.
        let near = dir.join("near.mkv");
        symlink("real.mkv", &near).unwrap();
        transfer_file(&near, &dir.join("renamed.mkv"), TransferMode::Move).unwrap();
        assert_eq!(
            fs::read_link(dir.join("renamed.mkv")).unwrap(),
            Path::new("real.mkv")
        );
        fs::remove_dir_all(&dir).unwrap();
    }

    /// The destination is there, so the item is merged into it file by file,
    /// as between two disks.
    #[cfg(unix)]
    #[test]
    fn a_moved_item_takes_its_links_and_not_what_they_lead_to() {
        use std::os::unix::fs::symlink;
        let dir = temp();
        let (item, moved, away) = (dir.join("item"), dir.join("moved"), dir.join("away"));
        for folder in [&item, &moved, &away] {
            fs::create_dir_all(folder).unwrap();
        }
        fs::write(away.join("x.mkv"), b"v").unwrap();
        fs::write(item.join("notes.txt"), b"n").unwrap();
        for (name, leads_to) in [
            ("absolute", away.to_str().unwrap()),
            ("relative", "../away"),
            ("file", "../away/x.mkv"),
            ("inside", "notes.txt"),
            ("broken", "/nowhere"),
        ] {
            symlink(leads_to, item.join(name)).unwrap();
        }
        move_folder(&item, &moved).unwrap();
        assert!(!item.exists());
        assert!(away.join("x.mkv").is_file(), "the linked folder keeps its files");
        for link in ["absolute", "relative", "file", "inside", "broken"] {
            assert!(moved.join(link).is_symlink(), "{link}");
            assert_eq!(moved.join(link).exists(), link != "broken", "{link}");
        }
        fs::remove_dir_all(&dir).unwrap();
    }

    /// A file stands for a folder that cannot be read: tests run as root.
    #[test]
    fn a_folder_that_cannot_be_read_is_not_known_to_be_empty() {
        let dir = temp();
        assert!(folder_empty(&dir).unwrap());
        fs::write(dir.join("a"), b"").unwrap();
        assert!(!folder_empty(&dir).unwrap());
        assert!(folder_empty(&dir.join("a")).is_err());
        fs::remove_dir_all(&dir).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn linked_folders_are_listed_and_left_when_they_lead_back() {
        use std::os::unix::fs::symlink;
        let dir = temp();
        fs::create_dir_all(dir.join("other/Season 02")).unwrap();
        fs::write(dir.join("other/Season 02/b.mkv"), b"v").unwrap();
        fs::create_dir_all(dir.join("show/Season 01")).unwrap();
        fs::write(dir.join("show/Season 01/a.mkv"), b"v").unwrap();
        symlink(dir.join("other/Season 02"), dir.join("show/Season 02")).unwrap();
        symlink(dir.join("show"), dir.join("show/Season 01/up")).unwrap();
        symlink(dir.join("show"), dir.join("other/Season 02/back")).unwrap();
        symlink(dir.join("nowhere"), dir.join("show/broken")).unwrap();
        let show = dir.join("show");
        assert_eq!(
            files_under(&show).unwrap(),
            [
                show.join("Season 01/a.mkv"),
                show.join("Season 02/b.mkv"),
                show.join("broken")
            ]
        );
        assert_eq!(
            directories_under(&show),
            [show.join("Season 01"), show.join("Season 02")]
        );
        remove_empty_subfolders(&show);
        assert!(show.join("Season 02/b.mkv").exists());
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_folder_that_cannot_be_read_is_not_an_empty_one() {
        let dir = temp();
        fs::write(dir.join("a.mkv"), b"v").unwrap();
        nest_out_of_reach(&dir);
        let error = files_under(&dir).unwrap_err();
        assert_eq!(error.raw_os_error(), Some(libc::ENAMETOOLONG));
        // What is passed over, as a folder that denies access is.
        assert_eq!(
            walk(&dir, |e| e.raw_os_error() == Some(libc::ENAMETOOLONG)).unwrap(),
            [dir.join("a.mkv")]
        );
        assert!(files_under(&dir.join("missing")).is_err());
        assert!(!folder_exists(&dir.join("missing")).unwrap());
        assert!(!folder_exists(&dir.join("a.mkv/b")).unwrap());
        #[cfg(unix)]
        {
            let circle = dir.join("circle");
            std::os::unix::fs::symlink(&circle, &circle).unwrap();
            assert!(!folder_exists(&circle).unwrap());
        }
        assert!(folder_exists(&dir.join("d".repeat(300))).is_err());
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn copies_keep_their_date() {
        let dir = temp();
        let source = dir.join("a.mkv");
        fs::write(&source, b"video").unwrap();
        let at: DateTime<Utc> = "2020-01-02T03:04:05Z".parse().unwrap();
        set_last_write_time(&source, at);
        let target = dir.join("b.mkv");
        transfer_file(&source, &target, TransferMode::Copy).unwrap();
        assert_eq!(last_write_time(&target), Some(at));
        fs::remove_dir_all(&dir).unwrap();
    }

    /// Whether the file system tells the two apart (Linux) or not (macOS).
    #[test]
    fn only_the_case_of_a_name_changes() {
        let names = |dir: &Path| -> Vec<String> {
            let mut names: Vec<String> = fs::read_dir(dir)
                .unwrap()
                .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
                .collect();
            names.sort();
            names
        };
        let dir = temp();
        fs::create_dir_all(dir.join("Show")).unwrap();
        fs::write(dir.join("Show/A File.mkv"), b"video").unwrap();
        move_folder(&dir.join("Show"), &dir.join("show")).unwrap();
        assert_eq!(names(&dir), ["show"]);
        let show = dir.join("show");
        transfer_file(
            &show.join("A File.mkv"),
            &show.join("a file.mkv"),
            TransferMode::Move,
        )
        .unwrap();
        assert_eq!(names(&show), ["a file.mkv"]);
        fs::remove_dir_all(&dir).unwrap();
    }

    /// None of these may cost a file: the one in the way is the one to move.
    #[cfg(unix)]
    #[test]
    fn a_folder_moved_onto_itself_keeps_its_files() {
        use std::os::unix::fs::symlink;
        let dir = temp();
        let file = |path: &str| {
            fs::create_dir_all(dir.join(path).parent().unwrap()).unwrap();
            fs::write(dir.join(path), "video").unwrap();
        };
        // The library's folder by another path.
        file("tv/Show/a.mkv");
        symlink(dir.join("tv"), dir.join("media")).unwrap();
        move_folder(&dir.join("tv/Show"), &dir.join("media/Show")).unwrap();
        assert!(dir.join("tv/Show/a.mkv").is_file());
        // A season of the destination that is a link to the source's.
        file("from/Season 01/b.mkv");
        fs::create_dir(dir.join("to")).unwrap();
        symlink(dir.join("from/Season 01"), dir.join("to/Season 01")).unwrap();
        assert!(move_folder(&dir.join("from"), &dir.join("to")).is_err());
        assert!(dir.join("from/Season 01/b.mkv").is_file());
        // A file that is a link to the one it would replace.
        file("new/c.mkv");
        fs::create_dir(dir.join("old")).unwrap();
        symlink(dir.join("new/c.mkv"), dir.join("old/c.mkv")).unwrap();
        assert!(move_folder(&dir.join("old"), &dir.join("new")).is_err());
        assert!(dir.join("new/c.mkv").is_file());
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_folder_moves_into_one_with_content() {
        let dir = temp();
        for (path, content) in [
            ("from/Season 01/a.mkv", "new"),
            ("from/Season 02/b.mkv", "new"),
            ("from/note.txt", "new"),
            ("to/Season 01/a.mkv", "old"),
            ("to/Season 01/keep.mkv", "old"),
            ("to/keep.txt", "old"),
        ] {
            fs::create_dir_all(dir.join(path).parent().unwrap()).unwrap();
            fs::write(dir.join(path), content).unwrap();
        }
        let to = dir.join("to");
        move_folder(&dir.join("from"), &to).unwrap();
        assert!(!dir.join("from").exists());
        let found: Vec<(String, String)> = files_under(&to)
            .unwrap()
            .iter()
            .map(|f| {
                let name = f.strip_prefix(&to).unwrap().to_string_lossy().into_owned();
                (name, fs::read_to_string(f).unwrap())
            })
            .collect();
        let expected = [
            ("Season 01/a.mkv", "new"),
            ("Season 01/keep.mkv", "old"),
            ("Season 02/b.mkv", "new"),
            ("keep.txt", "old"),
            ("note.txt", "new"),
        ];
        assert_eq!(
            found,
            expected.map(|(name, content)| (name.to_string(), content.to_string()))
        );
        assert!(move_folder(&to, &to).is_err());
        fs::remove_dir_all(&dir).unwrap();
    }

    /// A shared folder keeps its set-group-id bit under a mode of three
    /// digits; one of four says it all.
    #[cfg(unix)]
    #[test]
    fn permissions_keep_the_group_bit() {
        use std::os::unix::fs::PermissionsExt;
        let dir = temp();
        let mode = |path: &Path| fs::metadata(path).unwrap().permissions().mode() & 0o7777;
        let folder = dir.join("show");
        fs::create_dir(&folder).unwrap();
        fs::set_permissions(&folder, fs::Permissions::from_mode(0o2700)).unwrap();
        let mut config = MediaManagementConfig {
            set_permissions_linux: true,
            chmod_folder: "775".into(),
            ..MediaManagementConfig::default()
        };
        set_permissions(&config, &folder);
        assert_eq!(mode(&folder), 0o2775);
        config.chmod_folder = "0755".into();
        set_permissions(&config, &folder);
        assert_eq!(mode(&folder), 0o755);
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn recycles_or_deletes() {
        let dir = temp();
        let file = dir.join("x.mkv");
        fs::write(&file, b"v").unwrap();
        let mut config = MediaManagementConfig::default();
        assert_eq!(recycle_file(&config, &file, "Show/Season 01").unwrap(), None);
        assert!(!file.exists());

        config.recycle_bin = dir.join("bin").display().to_string();
        fs::write(&file, b"v").unwrap();
        let first = recycle_file(&config, &file, "Show/Season 01").unwrap().unwrap();
        assert_eq!(first, dir.join("bin/Show/Season 01/x.mkv"));
        fs::write(&file, b"v").unwrap();
        let second = recycle_file(&config, &file, "Show/Season 01").unwrap().unwrap();
        assert_eq!(second, dir.join("bin/Show/Season 01/x_2.mkv"));

        // The clean-up takes what has been in the bin for longer than the
        // days set, and the folders that leaves empty.
        let old = dir.join("bin/Gone/Season 02/old.mkv");
        fs::create_dir_all(old.parent().unwrap()).unwrap();
        fs::write(&old, b"v").unwrap();
        let now = Utc::now();
        set_last_write_time(&old, now - chrono::Duration::days(8));
        config.recycle_bin_cleanup_days = 0;
        assert_eq!(clean_up_recycle_bin(&config, now), 0, "disabled");
        config.recycle_bin_cleanup_days = 7;
        assert_eq!(clean_up_recycle_bin(&config, now), 1);
        assert!(!dir.join("bin/Gone").exists(), "emptied folders go");
        assert!(first.exists() && second.exists(), "recent files stay");
        assert_eq!(clean_up_recycle_bin(&config, now + chrono::Duration::days(8)), 2);
        assert!(dir.join("bin").exists() && !dir.join("bin/Show").exists());
        assert_eq!(
            clean_up_recycle_bin(&MediaManagementConfig::default(), now),
            0,
            "no bin"
        );

        fs::create_dir_all(dir.join("show/Season 01/empty")).unwrap();
        fs::write(dir.join("show/Season 01/keep.mkv"), b"v").unwrap();
        remove_empty_subfolders(&dir.join("show"));
        assert!(!dir.join("show/Season 01/empty").exists());
        assert!(dir.join("show/Season 01").exists());
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn files_are_listed_in_the_order_of_the_disk() {
        let dir = temp();
        fs::create_dir_all(dir.join("A/B")).unwrap();
        for name in ["A/B/1", "A/2", "z", "y", "x", "w"] {
            fs::write(dir.join(name), b"").unwrap();
        }
        let mut listed: Vec<PathBuf> = fs::read_dir(&dir)
            .unwrap()
            .map(|e| e.unwrap().path())
            .filter(|p| p.is_file())
            .collect();
        listed.extend([dir.join("A/2"), dir.join("A/B/1")]);
        assert_eq!(files_as_listed(&dir).unwrap(), listed);
        fs::remove_dir_all(&dir).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn the_size_of_a_link_is_that_of_its_file() {
        use std::os::unix::fs::symlink;
        let dir = temp();
        let size = |name: &str| file_size(&dir.join(name).to_string_lossy());
        fs::write(dir.join("file"), b"twelve bytes").unwrap();
        symlink("file", dir.join("link")).unwrap();
        symlink("nowhere", dir.join("broken")).unwrap();
        symlink("circle", dir.join("circle")).unwrap();
        assert_eq!(size("file").unwrap(), 12);
        assert_eq!(size("link").unwrap(), 12);
        assert_eq!(size("broken").unwrap_err().kind(), io::ErrorKind::NotFound);
        assert_eq!(size("circle").unwrap(), "circle".len() as i64, "its own");
        fs::remove_dir_all(&dir).unwrap();
    }
}
