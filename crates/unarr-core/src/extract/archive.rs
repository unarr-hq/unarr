//! The archives a release comes in: which files are one, which files belong
//! to it, and what is in it written to a folder. What is read here comes from
//! strangers: only regular files are made, only inside the folder given, and
//! only while there is room for them.

use std::cell::Cell;
use std::collections::HashSet;
use std::fs::File;
use std::io::{self, BufReader, BufWriter, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use rars::{ArchiveReadOptions, ArchiveReader as RarReader, ErrorKind, LimitKind};

use super::Disk;
use crate::sync::Recover;

/// What an extraction leaves free on the disk.
const DISK_FLOOR: u64 = 100 * 1024 * 1024;
/// How much is written between two looks at the free space.
const DISK_CHECK: u64 = 16 * 1024 * 1024;
/// What a file takes at least, an empty one too.
const FILE_SIZE: u64 = 4096;
/// The most that stands between two files of a tar: their names.
const TAR_HEADERS: u64 = 1024 * 1024;
/// The most the volumes of a RAR can say about its files, all together: they
/// are kept in memory.
const RAR_HEADERS: u64 = 100_000;
const RAR_HEADER_BYTES: u64 = 64 * 1024 * 1024;

/// Why an archive was not extracted.
#[derive(Debug)]
pub(super) enum Stop {
    /// It needs this many bytes of memory.
    Memory(u64),
    /// It needs this many bytes free on the disk.
    Disk(u64),
    Failed(String),
    /// Another try can only end in the same way.
    Final(String),
}

fn failed(e: impl std::fmt::Display) -> Stop {
    Stop::Failed(e.to_string())
}

impl From<io::Error> for Stop {
    fn from(e: io::Error) -> Stop {
        failed(e)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Packing {
    None,
    Gzip,
    Bzip2,
    Xz,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Format {
    Rar,
    Zip,
    SevenZip,
    /// `.7z.001`, `.7z.002`...: one 7z cut in pieces.
    SevenZipParts,
    Tar(Packing),
    /// One file, packed on its own.
    Single(Packing),
}

const SUFFIXES: &[(&str, Format)] = &[
    (".rar", Format::Rar),
    (".r00", Format::Rar),
    (".zip", Format::Zip),
    (".7z", Format::SevenZip),
    (".7z.001", Format::SevenZipParts),
    (".tar", Format::Tar(Packing::None)),
    (".tar.gz", Format::Tar(Packing::Gzip)),
    (".tgz", Format::Tar(Packing::Gzip)),
    (".tar.bz2", Format::Tar(Packing::Bzip2)),
    (".tbz2", Format::Tar(Packing::Bzip2)),
    (".tb2", Format::Tar(Packing::Bzip2)),
    (".tar.xz", Format::Tar(Packing::Xz)),
    (".txz", Format::Tar(Packing::Xz)),
    (".gz", Format::Single(Packing::Gzip)),
    (".bz2", Format::Single(Packing::Bzip2)),
];

/// The number of a volume named `x.part07`, and the name without it.
fn part_number(stem: &str) -> Option<(&str, u64)> {
    let at = stem.to_ascii_lowercase().rfind(".part")?;
    let number = &stem[at + 5..];
    (!number.is_empty() && number.bytes().all(|b| b.is_ascii_digit()))
        .then(|| (&stem[..at], number.parse().unwrap_or(u64::MAX)))
}

/// The format of an archive by its name, and that name without what says so.
/// A volume after the first is none.
fn format_of(path: &Path) -> Option<(Format, String)> {
    let name = path.file_name()?.to_str()?;
    let lower = name.to_ascii_lowercase();
    // `.tar.gz` is not a `.gz`: the longest wins.
    let (suffix, format) = SUFFIXES
        .iter()
        .filter(|(suffix, _)| lower.len() > suffix.len() && lower.ends_with(suffix))
        .max_by_key(|(suffix, _)| suffix.len())?;
    let stem = &name[..name.len() - suffix.len()];
    match (suffix, part_number(stem)) {
        (&".rar", Some((stem, 1))) => Some((*format, stem.to_string())),
        (&".rar", Some(_)) => None,
        _ => Some((*format, stem.to_string())),
    }
}

/// The name of an archive without its extensions, for a file or a folder.
pub(super) fn stem(path: &Path) -> String {
    let stem = format_of(path).map_or_else(
        || {
            path.file_stem()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned()
        },
        |(_, stem)| stem,
    );
    // `...rar` leaves no name.
    match stem.as_str() {
        "" | "." | ".." => "archive".into(),
        _ => stem,
    }
}

/// The regular files under a folder, all the way down. Links are not
/// followed, and a subfolder that cannot be read is passed over.
pub(super) fn files_under(folder: &Path) -> io::Result<Vec<PathBuf>> {
    let mut files = Vec::new();
    let mut folders = vec![folder.to_path_buf()];
    while let Some(next) = folders.pop() {
        let entries = match std::fs::read_dir(&next) {
            Ok(entries) => entries,
            Err(e) if next == folder => return Err(e),
            Err(e) => {
                tracing::debug!(error = %e, "Unable to read {}", next.display());
                continue;
            }
        };
        for entry in entries {
            let entry = entry?;
            let kind = entry.file_type()?;
            if kind.is_dir() {
                folders.push(entry.path());
            } else if kind.is_file() {
                files.push(entry.path());
            }
        }
    }
    files.sort();
    Ok(files)
}

/// The archives of a download, which can be one itself: of a set of volumes
/// the first only.
pub(super) fn find(path: &Path) -> io::Result<Vec<PathBuf>> {
    if path.is_file() {
        return Ok(format_of(path).map(|_| path.to_path_buf()).into_iter().collect());
    }
    let files = files_under(path)?;
    let lower = |path: &Path| path.to_string_lossy().to_lowercase();
    let names: HashSet<String> = files.iter().map(|f| lower(f)).collect();
    Ok(files
        .iter()
        .filter(|f| {
            let hidden = f
                .file_name()
                .is_some_and(|n| n.to_string_lossy().starts_with('.'));
            // `.r00` comes after `.rar`, and is the first only without one.
            let later = lower(f)
                .strip_suffix(".r00")
                .is_some_and(|stem| names.contains(&format!("{stem}.rar")));
            !hidden && !later && format_of(f).is_some()
        })
        .cloned()
        .collect())
}

/// The files an archive is made of.
pub(super) fn volumes(archive: &Path) -> Vec<PathBuf> {
    match format_of(archive) {
        Some((Format::Rar, _)) => rars::volume_name::find_set(archive),
        Some((Format::SevenZipParts, _)) => (1..)
            .map(|n| archive.with_extension(format!("{n:03}")))
            .take_while(|part| part.is_file())
            .collect(),
        _ => vec![archive.to_path_buf()],
    }
}

/// Watches over what an extraction writes: it stops when it was called off,
/// when the disk is about to be full or when an archive holds far more than
/// its size can explain.
#[derive(Clone)]
pub(super) struct Guard(Arc<Watch>);

struct Watch {
    folder: PathBuf,
    disk: Disk,
    cancelled: Arc<AtomicBool>,
    unchecked: AtomicU64,
    /// The most to write, and what was written of it.
    allowed: AtomicU64,
    written: AtomicU64,
    /// Why it stopped: the libraries tell it in their own words.
    stopped: Mutex<Option<Stop>>,
}

impl Guard {
    pub(super) fn new(folder: &Path, disk: Disk, cancelled: Arc<AtomicBool>) -> Guard {
        Guard(Arc::new(Watch {
            folder: folder.to_path_buf(),
            disk,
            cancelled,
            // The first write looks.
            unchecked: AtomicU64::new(DISK_CHECK),
            allowed: AtomicU64::new(0),
            written: AtomicU64::new(0),
            stopped: Mutex::new(None),
        }))
    }

    /// The most an archive may write from here on, those in it included.
    pub(super) fn allow(&self, bytes: u64) {
        self.0.allowed.store(bytes, Ordering::Relaxed);
        self.0.written.store(0, Ordering::Relaxed);
    }

    fn stop(&self, stop: Stop) -> io::Error {
        *self.0.stopped.lock().recover() = Some(stop);
        io::Error::other("stopped")
    }

    fn before_writing(&self, bytes: u64) -> io::Result<()> {
        if self.0.cancelled.load(Ordering::Relaxed) {
            return Err(self.stop(failed("the download is gone")));
        }
        let written = self.0.written.fetch_add(bytes, Ordering::Relaxed);
        if written.saturating_add(bytes) > self.0.allowed.load(Ordering::Relaxed) {
            return Err(self.stop(Stop::Final("it holds far more than its size can explain".into())));
        }
        let unchecked = self.0.unchecked.fetch_add(bytes, Ordering::Relaxed);
        if unchecked >= DISK_CHECK {
            self.0.unchecked.store(0, Ordering::Relaxed);
            if (self.0.disk)(&self.0.folder) < DISK_FLOOR {
                return Err(self.stop(failed("there is no more space on the disk")));
            }
        }
        Ok(())
    }

    /// Whether what an archive says it holds fits.
    fn room_for(&self, bytes: u64) -> Result<(), Stop> {
        let needed = bytes.saturating_add(DISK_FLOOR);
        if (self.0.disk)(&self.0.folder) < needed {
            return Err(Stop::Disk(needed));
        }
        Ok(())
    }
}

struct Output {
    file: File,
    guard: Guard,
}

impl Write for Output {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.guard.before_writing(bytes.len() as u64)?;
        self.file.write(bytes)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.file.flush()
    }
}

/// What is read and not kept, which counts as if it was.
struct Discard(Guard);

impl Write for Discard {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0.before_writing(bytes.len() as u64)?;
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// A tar on its way to the library, which keeps in memory all that it reads
/// between two files.
struct TarReader<R> {
    inner: R,
    guard: Guard,
    /// How much more it may read before the next file; `None` in a file.
    headers: Rc<Cell<Option<u64>>>,
}

impl<R: Read> Read for TarReader<R> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        let read = self.inner.read(buffer)?;
        if let Some(left) = self.headers.get() {
            self.guard.before_writing(read as u64)?;
            let Some(left) = left.checked_sub(read as u64) else {
                return Err(self
                    .guard
                    .stop(Stop::Final("the names in it are too long".into())));
            };
            self.headers.set(Some(left));
        }
        Ok(read)
    }
}

/// One archive on its way into a folder.
struct Extraction<'a> {
    archive: &'a Path,
    into: &'a Path,
    password: Option<&'a str>,
    memory: u64,
    guard: Guard,
}

/// Extract an archive into a folder, with at most `memory` bytes. On an
/// error the folder holds what was written before it.
pub(super) fn extract(
    archive: &Path,
    into: &Path,
    password: Option<&str>,
    memory: u64,
    guard: Guard,
) -> Result<(), Stop> {
    let (format, _) = format_of(archive).ok_or_else(|| failed("not an archive"))?;
    let job = Extraction {
        archive,
        into,
        password,
        memory,
        guard,
    };
    let done = match format {
        Format::Rar => job.rar(),
        Format::Zip => job.zip(),
        Format::SevenZip => job.seven_zip(File::open(archive)?),
        Format::SevenZipParts => job.seven_zip(Parts::open(&volumes(archive))?),
        Format::Tar(packing) => job.tar(packing),
        Format::Single(packing) => job.single(packing, &stem(archive)),
    };
    let stopped = job.guard.0.stopped.lock().recover().take();
    stopped.map_or(done, Err)
}

const PASSWORD_NEEDED: &str =
    "it needs a password, which can be given in the name of the download as {{password}}";
const PASSWORD_WRONG: &str = "the password in the name of the download is not the right one";

impl Extraction<'_> {
    /// The file an entry becomes, in the folder and nowhere else.
    fn create(&self, name: &[u8]) -> io::Result<BufWriter<Output>> {
        // The importer names files in UTF-8.
        let name = String::from_utf8_lossy(name).replace('\u{fffd}', "_");
        let relative = rars::filename::entry_relative_path(name.as_bytes())
            .map_err(|_| io::Error::other(format!("'{name}' would be written outside of the folder")))?;
        let path = self.into.join(relative);
        if let Some(folder) = path.parent() {
            std::fs::create_dir_all(folder)?;
        }
        self.guard.before_writing(FILE_SIZE)?;
        let output = Output {
            file: File::create(path)?,
            guard: self.guard.clone(),
        };
        Ok(BufWriter::with_capacity(256 * 1024, output))
    }

    fn write(&self, name: &[u8], from: &mut dyn Read, size: Option<u64>) -> io::Result<()> {
        let mut file = self.create(name)?;
        let written = io::copy(from, &mut file)?;
        file.flush()?;
        if size.is_some_and(|size| size != written) {
            return Err(io::Error::other("the archive is cut"));
        }
        Ok(())
    }

    fn rar(&self) -> Result<(), Stop> {
        let stop = |e| rar_stop(e, self.memory);
        let options = ArchiveReadOptions::with_optional_password(self.password.map(str::as_bytes))
            .with_max_rar50_dictionary_bytes(self.memory)
            .with_max_reader_workspace_bytes(self.memory)
            .with_threads(1);
        let paths = volumes(self.archive);
        // The library counts afresh in each volume, and tells how many headers
        // it kept but not their size: that is shared out.
        let mut headers = RAR_HEADERS;
        let limited = options.with_max_header_bytes(RAR_HEADER_BYTES / paths.len().max(1) as u64);
        let mut set = Vec::with_capacity(paths.len());
        for path in &paths {
            let volume = RarReader::read_path_with_options(path, limited.with_max_header_count(headers))
                .map_err(stop)?;
            headers = headers.saturating_sub(rar_headers(&volume));
            set.push(volume);
        }
        if let (Some(last), Some(path)) = (set.last(), paths.last()) {
            if last.has_next_volume() == Some(true) {
                let name = path.file_name().unwrap_or_default().to_string_lossy();
                return Err(Stop::Failed(format!("the volume after {name} is missing")));
            }
        }
        let declared = set
            .iter()
            .flat_map(|volume| volume.members())
            .filter(|member| !member.meta.is_split_after)
            .fold(0u64, |sum, member| sum.saturating_add(member.meta.unpacked_size));
        self.guard.room_for(declared)?;
        // Links never come here: the library passes over them.
        let open = |entry: &rars::ExtractedEntryMeta| -> rars::Result<Box<dyn Write>> {
            if entry.is_directory {
                return Ok(Box::new(io::sink()));
            }
            Ok(Box::new(self.create(&entry.name)?))
        };
        match set.as_slice() {
            [one] => one.extract_to_with_options(options, open),
            set => rars::extract_volumes_to_with_options(set, options, open),
        }
        .map_err(stop)
    }

    fn zip(&self) -> Result<(), Stop> {
        use zip::result::ZipError;
        let stop = |e: ZipError| match e {
            ZipError::InvalidPassword => failed(PASSWORD_WRONG),
            ZipError::UnsupportedArchive(ZipError::PASSWORD_REQUIRED) => failed(PASSWORD_NEEDED),
            e => failed(e),
        };
        let mut zip = zip::ZipArchive::new(BufReader::new(File::open(self.archive)?)).map_err(stop)?;
        let declared = zip.decompressed_size().unwrap_or(0);
        self.guard.room_for(u64::try_from(declared).unwrap_or(u64::MAX))?;
        for i in 0..zip.len() {
            let mut entry = match self.password {
                Some(password) => zip.by_index_decrypt(i, password.as_bytes()),
                None => zip.by_index(i),
            }
            .map_err(stop)?;
            if entry.is_dir() || entry.is_symlink() {
                continue;
            }
            let name = entry.name().map_err(stop)?.into_owned();
            self.write(name.as_bytes(), &mut entry, None)?;
        }
        Ok(())
    }

    fn seven_zip(&self, source: impl Read + Seek) -> Result<(), Stop> {
        use sevenz_rust2::{ArchiveReader, Error, Password};
        let stop = |e: Error| match e {
            Error::MaxMemLimited { actaul_kb, .. } => Stop::Memory((actaul_kb as u64).saturating_mul(1024)),
            Error::PasswordRequired => failed(PASSWORD_NEEDED),
            Error::MaybeBadPassword(_) if self.password.is_none() => failed(PASSWORD_NEEDED),
            Error::MaybeBadPassword(_) => failed(PASSWORD_WRONG),
            e => failed(e),
        };
        let password = self.password.map_or_else(Password::empty, Password::from);
        let limit = usize::try_from(self.memory / 1024).unwrap_or(usize::MAX);
        let mut archive =
            ArchiveReader::new_with_memory_limit(BufReader::new(source), password, limit).map_err(stop)?;
        archive.set_thread_count(1);
        let declared = archive
            .archive()
            .files
            .iter()
            .fold(0u64, |sum, entry| sum.saturating_add(entry.size()));
        self.guard.room_for(declared)?;
        archive
            .for_each_entries(|entry, data| {
                // Of a file made on Unix the type is in the high half, and
                // on Windows a link is a reparse point.
                let attributes = entry.windows_attributes();
                let unix_type = (attributes >> 16) & 0o170_000;
                let special = attributes & 0x8000 != 0 && unix_type != 0 && unix_type != 0o100_000
                    || attributes & 0x400 != 0;
                if !entry.is_directory() && !entry.is_anti_item() && !special {
                    self.write(entry.name().as_bytes(), data, None)?;
                } else {
                    io::copy(data, &mut Discard(self.guard.clone()))?;
                }
                Ok(true)
            })
            .map_err(stop)
    }

    /// The archive's contents with the packing taken off.
    fn unpacked(&self, packing: Packing) -> Result<Box<dyn Read>, Stop> {
        let file = BufReader::new(File::open(self.archive)?);
        Ok(match packing {
            Packing::None => Box::new(file),
            Packing::Gzip => Box::new(flate2::read::MultiGzDecoder::new(file)),
            Packing::Bzip2 => Box::new(bzip2::read::MultiBzDecoder::new(file)),
            Packing::Xz => {
                if let Some(needed) = xz_memory(self.archive)?.filter(|needed| *needed > self.memory) {
                    return Err(Stop::Memory(needed));
                }
                let limit = u32::try_from(self.memory / 1024).unwrap_or(u32::MAX);
                Box::new(lzma_rust2::XzReader::new_mem_limit(file, true, limit))
            }
        })
    }

    fn tar(&self, packing: Packing) -> Result<(), Stop> {
        let mut size = 0;
        if packing == Packing::None {
            size = std::fs::metadata(self.archive)?.len();
        }
        self.guard.room_for(size)?;
        let headers = Rc::new(Cell::new(None));
        let mut archive = tar::Archive::new(TarReader {
            inner: self.unpacked(packing)?,
            guard: self.guard.clone(),
            headers: headers.clone(),
        });
        let mut entries = archive.entries()?;
        loop {
            headers.set(Some(TAR_HEADERS));
            let Some(entry) = entries.next() else {
                break;
            };
            let mut entry = entry?;
            headers.set(None);
            let kind = entry.header().entry_type();
            if kind.is_file() || kind.is_contiguous() || kind.is_gnu_sparse() {
                let (name, size) = (entry.path_bytes().into_owned(), entry.size());
                self.write(&name, &mut entry, Some(size))?;
            } else {
                io::copy(&mut entry, &mut Discard(self.guard.clone()))?;
            }
        }
        // To the end, where the packing keeps its checksum.
        headers.set(None);
        io::copy(&mut archive.into_inner(), &mut Discard(self.guard.clone()))?;
        Ok(())
    }

    fn single(&self, packing: Packing, name: &str) -> Result<(), Stop> {
        self.guard.room_for(0)?;
        let mut contents = self.unpacked(packing)?;
        Ok(self.write(name.as_bytes(), &mut contents, None)?)
    }
}

/// How many headers a volume has.
fn rar_headers(volume: &rars::Archive) -> u64 {
    let blocks = match volume {
        rars::Archive::Rar13(v) => v.entries.len(),
        rars::Archive::Rar15To40(v) => v.blocks.len() + v.skipped_blocks().len(),
        rars::Archive::Rar50Plus(v) => v.blocks.len(),
        _ => 0,
    };
    // And the one of the volume itself.
    blocks as u64 + 1
}

/// A RAR that asks for more than the `memory` it was given can wait for it.
/// The library has limits of its own, which more memory does not move.
pub(super) fn rar_stop(e: rars::Error, memory: u64) -> Stop {
    match e.kind() {
        ErrorKind::PasswordRequired => failed(PASSWORD_NEEDED),
        ErrorKind::BadPassword => failed(PASSWORD_WRONG),
        _ => match e.limit_detail() {
            Some(limit)
                if matches!(limit.kind, LimitKind::Rar50Dictionary | LimitKind::CodecWorkspace)
                    && limit.required > memory =>
            {
                Stop::Memory(limit.required)
            }
            Some(limit) if matches!(limit.kind, LimitKind::HeaderCount | LimitKind::HeaderBytes) => {
                Stop::Final("the list of its files is too long".into())
            }
            _ => failed(e),
        },
    }
}

/// The memory the first block of an xz file asks for.
fn xz_memory(path: &Path) -> io::Result<Option<u64>> {
    let mut head = Vec::new();
    File::open(path)?.take(4096).read_to_end(&mut head)?;
    // With no memory allowed it stops at the block's header, which says.
    let mut stream = lzma_rust2::XzStream::new_mem_limit(true, 0);
    let _ = stream.process(&head, &mut [0; 1], lzma_rust2::Action::Run);
    Ok(stream.memory_usage().map(|kb| u64::from(kb) * 1024))
}

/// The pieces of a cut file, read as the whole.
struct Parts {
    parts: Vec<(File, u64)>,
    at: u64,
}

impl Parts {
    fn open(paths: &[PathBuf]) -> io::Result<Parts> {
        let mut parts = Vec::with_capacity(paths.len());
        for path in paths {
            let file = File::open(path)?;
            let size = file.metadata()?.len();
            parts.push((file, size));
        }
        Ok(Parts { parts, at: 0 })
    }
}

impl Read for Parts {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        let mut start = 0;
        for (file, size) in &mut self.parts {
            if self.at < start + *size {
                file.seek(SeekFrom::Start(self.at - start))?;
                let read = file.read(buffer)?;
                self.at += read as u64;
                return Ok(read);
            }
            start += *size;
        }
        Ok(0)
    }
}

impl Seek for Parts {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        let whole: u64 = self.parts.iter().map(|(_, size)| size).sum();
        let at = match to {
            SeekFrom::Start(at) => Some(at),
            SeekFrom::End(by) => whole.checked_add_signed(by),
            SeekFrom::Current(by) => self.at.checked_add_signed(by),
        };
        self.at = at.ok_or_else(|| io::Error::from(io::ErrorKind::InvalidInput))?;
        Ok(self.at)
    }
}
