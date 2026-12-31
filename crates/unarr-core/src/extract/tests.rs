use std::collections::BTreeMap;
use std::io::{Cursor, Write};
use std::sync::atomic::AtomicU64;
use std::time::{Duration, Instant};

use rars::{ArchiveVersion, Builder};
use sevenz_rust2::encoder_options::{AesEncoderOptions, Lzma2Options};
use sevenz_rust2::{ArchiveEntry, ArchiveWriter};
use zip::write::SimpleFileOptions;

use super::*;

const APP: &str = "sonarr";
const ID: &str = "download";
const GB: u64 = 1024 * 1024 * 1024;

type Files = BTreeMap<String, Vec<u8>>;

fn now() -> DateTime<Utc> {
    "2026-11-11T17:00:00Z".parse().unwrap()
}

/// A folder of downloads, with an extractor that has all the room it wants
/// until a test says otherwise.
struct Place {
    root: PathBuf,
    memory: Arc<AtomicU64>,
    disk: Arc<AtomicU64>,
    extractor: Arc<Extractor>,
}

impl Drop for Place {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

impl Place {
    fn new(test: &str) -> Place {
        Place::deleting(test, false)
    }

    fn deleting(test: &str, delete_archives: bool) -> Place {
        let root = std::env::temp_dir().join(format!("unarr-extract-{}-{test}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let (memory, disk) = (Arc::new(AtomicU64::new(GB)), Arc::new(AtomicU64::new(100 * GB)));
        let extractor = Place::extractor(delete_archives, &memory, &disk);
        Place {
            root,
            memory,
            disk,
            extractor,
        }
    }

    fn extractor(delete_archives: bool, memory: &Arc<AtomicU64>, disk: &Arc<AtomicU64>) -> Arc<Extractor> {
        let (memory, disk) = (memory.clone(), disk.clone());
        Extractor::with_room(
            delete_archives,
            Arc::new(move || memory.load(Ordering::SeqCst)),
            Arc::new(move |_| disk.load(Ordering::SeqCst)),
        )
    }

    /// The process started again.
    fn restart(&mut self) {
        self.extractor = Place::extractor(self.extractor.delete_archives, &self.memory, &self.disk);
    }

    fn write(&self, path: &str, contents: &[u8]) -> PathBuf {
        let path = self.root.join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, contents).unwrap();
        path
    }

    fn check(&self, download: &str, now: DateTime<Utc>) -> Extraction {
        self.extractor.check(APP, ID, &self.root.join(download), now)
    }

    /// Asked again until the thread that extracts has nothing to do.
    fn settle(&self, download: &str, now: DateTime<Utc>) -> Extraction {
        let started = Instant::now();
        loop {
            let told = self.check(download, now);
            let jobs = self.extractor.jobs.lock().recover();
            let busy = jobs.working
                || jobs
                    .jobs
                    .values()
                    .any(|job| matches!(job.state, State::Waiting | State::Running(_)));
            drop(jobs);
            // What was told before it finished is old.
            if !busy && told == self.check(download, now) {
                return told;
            }
            assert!(started.elapsed() < Duration::from_secs(60), "{told:?}");
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    fn extracted(&self, download: &str) -> Files {
        match self.settle(download, now()) {
            Extraction::Done(trees) => files(Path::new(&trees.extracted)),
            other => panic!("{download}: {other:?}"),
        }
    }

    /// Why it failed the first time, with nothing left on the disk.
    fn failure(&self, download: &str) -> String {
        let told = self.settle(download, now());
        assert_eq!(self.hidden(), Vec::<String>::new(), "{told:?}");
        match told {
            Extraction::Working(why) if why.starts_with("Unable to extract") => why,
            other => panic!("{download}: {other:?}"),
        }
    }

    fn hidden(&self) -> Vec<String> {
        std::fs::read_dir(&self.root)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .filter(|name| name.starts_with('.'))
            .collect()
    }

    fn tidy(&self, standing: Standing, all_in: bool) {
        let tracked = Tracked {
            id: ID.into(),
            path: None,
            standing,
        };
        self.extractor.tidy(APP, &[tracked], |_, _| all_in);
    }
}

fn files(folder: &Path) -> Files {
    archive::files_under(folder)
        .unwrap()
        .iter()
        .map(|f| {
            let name = f.strip_prefix(folder).unwrap().to_string_lossy().into_owned();
            (name, std::fs::read(f).unwrap())
        })
        .collect()
}

fn holding(expected: &[(&str, &[u8])]) -> Files {
    expected
        .iter()
        .map(|(name, data)| (name.to_string(), data.to_vec()))
        .collect()
}

fn fixture(name: &str) -> Vec<u8> {
    std::fs::read(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../tests/fixtures/archives")
            .join(name),
    )
    .unwrap()
}

/// Bytes that do not pack, different for each seed.
fn noise(seed: u32, size: usize) -> Vec<u8> {
    let mut x = seed.wrapping_mul(2_654_435_761) | 1;
    (0..size)
        .map(|_| {
            x ^= x << 13;
            x ^= x >> 17;
            x ^= x << 5;
            x as u8
        })
        .collect()
}

fn zip_with(contents: &[(&str, &[u8])], options: SimpleFileOptions) -> Vec<u8> {
    let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
    for (name, data) in contents {
        zip.start_file(*name, options).unwrap();
        zip.write_all(data).unwrap();
    }
    zip.finish().unwrap().into_inner()
}

fn zip(contents: &[(&str, &[u8])]) -> Vec<u8> {
    zip_with(contents, SimpleFileOptions::default())
}

fn seven_zip(contents: &[(&str, &[u8])], password: Option<&str>) -> Vec<u8> {
    let mut archive = ArchiveWriter::new(Cursor::new(Vec::new())).unwrap();
    let mut methods = vec![Lzma2Options::from_level(1).into()];
    if let Some(password) = password {
        methods.insert(0, AesEncoderOptions::new(password.into()).into());
    }
    archive.set_content_methods(methods);
    for (name, data) in contents {
        archive
            .push_archive_entry(ArchiveEntry::new_file(name), Some(*data))
            .unwrap();
    }
    archive.finish().unwrap().into_inner()
}

fn tar(contents: &[(&str, &[u8])]) -> Vec<u8> {
    let mut archive = tar::Builder::new(Vec::new());
    for (name, data) in contents {
        archive.append(&tar_header(name, data.len()), *data).unwrap();
    }
    archive.into_inner().unwrap()
}

/// With the name as it is: the library refuses the bad ones.
fn tar_header(name: &str, size: usize) -> tar::Header {
    let mut header = tar::Header::new_gnu();
    header.as_old_mut().name[..name.len()].copy_from_slice(name.as_bytes());
    header.set_size(size as u64);
    header.set_mode(0o777);
    header.set_cksum();
    header
}

fn gz(data: &[u8]) -> Vec<u8> {
    let mut out = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
    out.write_all(data).unwrap();
    out.finish().unwrap()
}

fn bz2(data: &[u8]) -> Vec<u8> {
    let mut out = bzip2::write::BzEncoder::new(Vec::new(), bzip2::Compression::fast());
    out.write_all(data).unwrap();
    out.finish().unwrap()
}

fn xz(data: &[u8]) -> Vec<u8> {
    let options = lzma_rust2::XzOptions::with_preset(0);
    let mut out = lzma_rust2::XzWriter::new(Vec::new(), options).unwrap();
    out.write_all(data).unwrap();
    out.finish().unwrap()
}

fn rar5(contents: &[(&str, &[u8])]) -> Builder {
    let mut archive = Builder::new(ArchiveVersion::Rar50).store(true);
    for (name, data) in contents {
        archive
            .add_bytes(name.as_bytes().to_vec(), data.to_vec(), None, None)
            .unwrap();
    }
    archive
}

#[test]
fn rar4_and_rar5_solid_or_not_in_one_file_or_in_volumes() {
    const HELLO: &[u8] = b"Hello, RAR 5.0 fixture world.\n";
    for (volumes, contents) in [
        (&["compressed_text_rar300.rar"][..], &["text.txt"][..]),
        (&["solid_simple_rar300.rar"], &["one.txt", "two.txt"]),
        (
            &["multivol_oldnaming_rar300.rar", "multivol_oldnaming_rar300.r00"],
            &["bigtext_64k.bin"],
        ),
        (
            &[
                "multivol_newnaming_rar300.part01.rar",
                "multivol_newnaming_rar300.part02.rar",
            ],
            &["bigtext_64k.bin"],
        ),
        (&["stored.rar"], &["hello.txt"]),
        (&["solid.rar"], &["hello.txt", "tiny.txt"]),
        (
            &["multivol.part1.rar", "multivol.part2.rar", "multivol.part3.rar"],
            &["random_4k.bin"],
        ),
    ] {
        let place = Place::new(&format!("rar-{}", volumes[0]));
        for volume in volumes {
            place.write(&format!("Show/{volume}"), &fixture(volume));
        }
        let extracted = place.extracted("Show");
        assert_eq!(extracted.keys().collect::<Vec<_>>(), contents, "{volumes:?}");
        // The library compares the checksums.
        assert!(extracted.values().all(|data| !data.is_empty()), "{volumes:?}");
        if volumes == ["stored.rar"] {
            assert_eq!(extracted["hello.txt"], HELLO);
        }
        if volumes[0].starts_with("multivol.") {
            assert_eq!(extracted["random_4k.bin"].len(), 4096);
        }
    }
}

#[test]
fn zip_7z_in_one_file_or_in_parts_tar_in_every_packing_and_lone_gz_and_bz2() {
    let video = noise(1, 100_000);
    let contents: &[(&str, &[u8])] = &[("a.mkv", &video), ("Subs/a.srt", b"1"), ("empty.nfo", b"")];
    let tarred = tar(contents);
    for (name, archive) in [
        ("a.zip", zip(contents)),
        ("a.7z", seven_zip(contents, None)),
        ("a.tar", tarred.clone()),
        ("a.tar.gz", gz(&tarred)),
        ("A.TGZ", gz(&tarred)),
        ("a.tar.bz2", bz2(&tarred)),
        ("a.tbz2", bz2(&tarred)),
        ("a.tar.xz", xz(&tarred)),
        ("a.txz", xz(&tarred)),
    ] {
        let place = Place::new(&format!("format-{name}"));
        place.write(&format!("Show/{name}"), &archive);
        assert_eq!(place.extracted("Show"), holding(contents), "{name}");
    }

    let place = Place::new("format-parts");
    for (i, part) in seven_zip(contents, None).chunks(30_000).enumerate() {
        place.write(&format!("Show/a.7z.{:03}", i + 1), part);
    }
    assert_eq!(place.extracted("Show"), holding(contents));

    for (name, archive) in [("a.mkv.gz", gz(&video)), ("a.mkv.bz2", bz2(&video))] {
        let place = Place::new(&format!("format-{name}"));
        place.write(&format!("Show/{name}"), &archive);
        assert_eq!(place.extracted("Show"), holding(&[("a.mkv", &video)]), "{name}");
    }
}

#[test]
fn a_download_that_is_an_archive_with_no_folder() {
    let place = Place::new("lone");
    let archive = place.write("The.Show.S01E01.tar.gz", &gz(&tar(&[("a.mkv", b"video")])));
    let Extraction::Done(trees) = place.settle("The.Show.S01E01.tar.gz", now()) else {
        panic!("not extracted");
    };
    // The folder is named as the release, for its title.
    assert!(trees.extracted.ends_with("/The.Show.S01E01"));
    assert_eq!(
        files(Path::new(&trees.extracted)),
        holding(&[("a.mkv", b"video")])
    );
    assert!(archive.is_file());
    // Its twin is no folder.
    assert_eq!(trees.twin(&trees.extracted), None);
}

#[test]
fn a_season_pack_with_an_archive_in_each_subfolder() {
    let place = Place::new("pack");
    for n in 1..=3 {
        let name = format!("Show.S01E0{n}");
        let volumes = {
            let mut archive = Builder::new(ArchiveVersion::Rar50)
                .store(true)
                .volume_size(Some(64 * 1024));
            archive
                .add_bytes(format!("{name}.mkv").into_bytes(), noise(n, 150_000), None, None)
                .unwrap();
            archive.build_volumes(None).unwrap()
        };
        assert!(volumes.len() > 1);
        for (i, volume) in volumes.iter().enumerate() {
            place.write(&format!("Show.S01/{name}/{name}.part{}.rar", i + 1), volume);
        }
    }
    let before = files(&place.root);
    let extracted = place.extracted("Show.S01");
    for n in 1..=3 {
        assert_eq!(
            extracted[&format!("Show.S01E0{n}/Show.S01E0{n}.mkv")],
            noise(n, 150_000)
        );
    }
    assert_eq!(extracted.len(), 3);
    // The download is as it was.
    let after = files(&place.root);
    assert!(before.iter().all(|(name, data)| after.get(name) == Some(data)));
}

#[test]
fn archives_in_one_folder_with_files_of_the_same_name_keep_them_all() {
    let place = Place::new("clash");
    place.write("Show/one.zip", &zip(&[("video.mkv", b"1"), ("one.nfo", b"1")]));
    place.write("Show/two.zip", &zip(&[("video.mkv", b"2")]));
    let expected = holding(&[("video.mkv", b"1"), ("one.nfo", b"1"), ("two/video.mkv", b"2")]);
    assert_eq!(place.extracted("Show"), expected);
}

#[test]
fn an_archive_inside_an_archive() {
    let place = Place::new("nested");
    let inner = rar5(&[("a.mkv", b"video")]).to_bytes().unwrap();
    let subtitles = zip(&[("a.srt", b"1")]);
    let middle = tar(&[
        ("Disc/inner.rar", &inner),
        ("Subs/subs.zip", &subtitles),
        ("a.nfo", b"x"),
    ]);
    place.write("Show/outer.zip", &zip(&[("middle.tar", &middle)]));
    let expected = holding(&[("Disc/a.mkv", b"video"), ("Subs/a.srt", b"1"), ("a.nfo", b"x")]);
    assert_eq!(place.extracted("Show"), expected);
}

#[test]
fn archives_inside_archives_stop_somewhere() {
    let place = Place::new("deep");
    let mut archive = zip(&[("a.mkv", b"video")]);
    for depth in 0..MAX_DEPTH {
        archive = zip(&[(&format!("{depth}.zip"), &archive)]);
    }
    place.write("Show/outer.zip", &archive);
    assert_eq!(place.extracted("Show").keys().collect::<Vec<_>>(), ["0.zip"]);
}

#[test]
fn the_password_is_in_the_name_of_the_folder() {
    let contents: &[(&str, &[u8])] = &[("a.mkv", b"video")];
    let aes = SimpleFileOptions::default().with_aes_encryption(zip::AesMode::Aes256, "password");
    for (name, archive) in [
        ("rar4_password.rar", fixture("rar4_password.rar")),
        ("password_aes.rar", fixture("password_aes.rar")),
        ("a.zip", zip_with(contents, aes)),
        ("a.7z", seven_zip(contents, Some("password"))),
    ] {
        let place = Place::new(&format!("password-{name}"));
        place.write(&format!("Show {{{{password}}}}/{name}"), &archive);
        assert_eq!(place.extracted("Show {{password}}").len(), 1, "{name}");

        let place = Place::new(&format!("no-password-{name}"));
        place.write(&format!("Show/{name}"), &archive);
        let why = place.failure("Show");
        assert!(why.contains("it needs a password"), "{name}: {why}");
        assert!(why.contains(name), "{why}");
    }
    let place = Place::new("wrong-password");
    let aes = SimpleFileOptions::default().with_aes_encryption(zip::AesMode::Aes256, "password");
    place.write("Show {{other}}/a.zip", &zip_with(contents, aes));
    let why = place.failure("Show {{other}}");
    assert!(why.contains("not the right one"), "{why}");
}

#[test]
fn a_download_without_archives_is_imported_at_once() {
    let place = Place::new("none");
    place.write("Show/a.mkv", b"video");
    // A volume after the first, a hidden file: neither is an archive.
    place.write("Show/a.part02.rar", b"x");
    place.write("Show/._a.rar", b"x");
    assert_eq!(place.check("Show", now()), Extraction::Nothing);
    assert_eq!(place.check("Show/a.mkv", now()), Extraction::Nothing);
    assert_eq!(place.check("gone", now()), Extraction::Nothing);
    assert_eq!(place.hidden(), Vec::<String>::new());
}

#[test]
fn a_failed_extraction_is_tried_again_some_minutes_apart_then_left() {
    let place = Place::new("retries");
    place.write("Show/a.zip", b"no zip at all");
    let mut at = now();
    for _ in 0..RETRIES {
        assert!(matches!(place.settle("Show", at), Extraction::Working(_)));
        // Not before its time.
        let soon = at + RETRY_AFTER - TimeDelta::seconds(1);
        assert!(matches!(place.settle("Show", soon), Extraction::Working(_)));
        at += RETRY_AFTER;
        place.check("Show", at);
    }
    let Extraction::Failed(why) = place.settle("Show", at) else {
        panic!("still tried");
    };
    assert!(why.contains("a.zip"), "{why}");
    // It is good by now, and left alone all the same.
    place.write("Show/a.zip", &zip(&[("a.mkv", b"video")]));
    assert_eq!(
        place.settle("Show", at + TimeDelta::days(1)),
        Extraction::Failed(why)
    );
}

#[test]
fn an_archive_that_is_whole_at_a_later_try_is_extracted() {
    let place = Place::new("later");
    let archive = zip(&[("a.mkv", b"video")]);
    place.write("Show/a.zip", &archive[..archive.len() / 2]);
    assert!(matches!(place.settle("Show", now()), Extraction::Working(_)));
    place.write("Show/a.zip", &archive);
    let later = now() + RETRY_AFTER;
    place.check("Show", later);
    assert!(matches!(place.settle("Show", later), Extraction::Done(_)));
}

/// In a folder all downloads share, the other volumes are downloads of their
/// own: they can come days later, and are not ours to delete.
#[test]
fn a_lone_volume_is_tried_again_when_the_others_come_and_they_stay() {
    let place = Place::deleting("lone-volume", true);
    let volume = |n: usize| format!("multivol.part{n}.rar");
    place.write(&volume(1), &fixture(&volume(1)));
    let mut at = now();
    while !matches!(place.settle(&volume(1), at), Extraction::Failed(_)) {
        assert!(at < now() + TimeDelta::hours(1));
        at += RETRY_AFTER;
        place.check(&volume(1), at);
    }
    at += TimeDelta::days(1);
    assert!(matches!(place.settle(&volume(1), at), Extraction::Failed(_)));
    for n in 2..=3 {
        place.write(&volume(n), &fixture(&volume(n)));
    }
    // Not at once.
    assert!(matches!(place.settle(&volume(1), at), Extraction::Working(_)));
    at += RETRY_AFTER;
    place.check(&volume(1), at);
    assert!(matches!(place.settle(&volume(1), at), Extraction::Done(_)));
    place.tidy(Standing::Imported { may_delete: true }, true);
    let left = files(&place.root).into_keys().collect::<Vec<_>>();
    assert_eq!(left, [volume(2), volume(3)]);
}

#[test]
fn damaged_and_cut_archives_leave_nothing() {
    let (one, two) = (noise(1, 50_000), noise(2, 50_000));
    let contents: &[(&str, &[u8])] = &[("1.mkv", &one), ("2.mkv", &two)];
    let mut damaged = zip(contents);
    let at = damaged.len() * 3 / 4;
    damaged[at] ^= 0xff;
    let mut damaged_rar = rar5(contents).to_bytes().unwrap();
    let at = damaged_rar.len() * 3 / 4;
    damaged_rar[at] ^= 0xff;
    let half = |archive: Vec<u8>| archive[..archive.len() / 2].to_vec();
    for (name, archive) in [
        ("damaged.zip", damaged),
        ("damaged.rar", damaged_rar),
        ("cut.zip", half(zip(contents))),
        ("cut.rar", half(rar5(contents).to_bytes().unwrap())),
        ("cut.7z", half(seven_zip(contents, None))),
        ("cut.tar", half(tar(contents))),
        ("cut.tar.gz", half(gz(&tar(contents)))),
        ("cut.tar.bz2", half(bz2(&tar(contents)))),
        ("cut.tar.xz", half(xz(&tar(contents)))),
        ("cut.mkv.gz", half(gz(&one))),
    ] {
        let place = Place::new(&format!("bad-{name}"));
        // The good one beside it is not given either: never half a download.
        place.write("Show/a.zip", &zip(&[("a.mkv", b"video")]));
        place.write(&format!("Show/{name}"), &archive);
        let why = place.failure("Show");
        assert!(why.contains(name), "{why}");
    }
}

#[test]
fn a_missing_volume() {
    for missing in 1..=2 {
        let place = Place::new(&format!("volume-{missing}"));
        for n in (0..3).filter(|n| *n != missing) {
            let volume = format!("multivol.part{}.rar", n + 1);
            place.write(&format!("Show/{volume}"), &fixture(&volume));
        }
        place.failure("Show");
    }
    let place = Place::new("volume-last");
    place.write("Show/a.rar", &fixture("multivol_oldnaming_rar300.rar"));
    let why = place.failure("Show");
    assert!(why.contains("the volume after a.rar is missing"), "{why}");

    let place = Place::new("volume-7z");
    let archive = seven_zip(&[("a.mkv", &noise(1, 100_000))], None);
    for (i, part) in archive.chunks(30_000).enumerate().filter(|(i, _)| *i != 2) {
        place.write(&format!("Show/a.7z.{:03}", i + 1), part);
    }
    place.failure("Show");
}

#[test]
fn nothing_is_written_outside_of_the_folder() {
    for (i, bad) in [
        "../out.mkv",
        "a/../../out.mkv",
        "/tmp/unarr-out.mkv",
        "..\\out.mkv",
        "C:\\out.mkv",
    ]
    .iter()
    .enumerate()
    {
        for (name, archive) in [
            ("a.tar", tar(&[(bad, b"x")])),
            ("a.7z", seven_zip(&[(bad, b"x")], None)),
            ("a.zip", zip(&[(bad, b"x")])),
        ] {
            let place = Place::new(&format!("outside-{i}-{name}"));
            place.write(&format!("Show/{name}"), &archive);
            // Refused, or written inside under another name, as the library
            // of zip makes them when it writes.
            if let Extraction::Done(_) = place.settle("Show", now()) {
                assert_eq!(name, "a.zip", "{bad}");
            }
            let outside: Vec<String> = files(&place.root)
                .into_keys()
                .filter(|f| !f.starts_with(PREFIX) && *f != format!("Show/{name}"))
                .collect();
            assert_eq!(outside, Vec::<String>::new(), "{bad} in {name}");
            assert!(!Path::new("/tmp/unarr-out.mkv").exists());
        }
    }
}

#[test]
fn links_and_other_special_files_are_left_out() {
    let mut tarred = tar::Builder::new(Vec::new());
    for (name, kind) in [
        ("link", tar::EntryType::Symlink),
        ("hard", tar::EntryType::Link),
        ("pipe", tar::EntryType::Fifo),
    ] {
        let mut header = tar_header(name, 0);
        header.set_entry_type(kind);
        header.as_old_mut().linkname[..11].copy_from_slice(b"/etc/passwd");
        header.set_cksum();
        tarred.append(&header, &[][..]).unwrap();
    }
    tarred
        .append(&tar_header("link/a.mkv", 5), &b"video"[..])
        .unwrap();

    let mut zipped = zip::ZipWriter::new(Cursor::new(Vec::new()));
    zipped
        .add_symlink("link", "/etc", SimpleFileOptions::default())
        .unwrap();
    zipped
        .start_file("link/a.mkv", SimpleFileOptions::default())
        .unwrap();
    zipped.write_all(b"video").unwrap();

    let mut rar = Builder::new(ArchiveVersion::Rar50).store(true);
    rar.add_unix_symlink(b"link".to_vec(), b"/etc".to_vec(), true, None, None)
        .unwrap();
    rar.add_bytes(b"other/a.mkv".to_vec(), b"video".to_vec(), None, None)
        .unwrap();

    for (name, archive, video) in [
        ("a.tar", tarred.into_inner().unwrap(), "link/a.mkv"),
        ("a.zip", zipped.finish().unwrap().into_inner(), "link/a.mkv"),
        ("a.rar", rar.to_bytes().unwrap(), "other/a.mkv"),
    ] {
        let place = Place::new(&format!("links-{name}"));
        place.write(&format!("Show/{name}"), &archive);
        assert_eq!(place.extracted("Show"), holding(&[(video, b"video")]), "{name}");
    }
}

#[test]
fn an_archive_that_needs_more_memory_waits_for_it() {
    let video = noise(1, 200_000);
    let contents: &[(&str, &[u8])] = &[("a.mkv", &video)];
    let mut rar = Builder::new(ArchiveVersion::Rar50).dictionary_size(Some(4 * 1024 * 1024));
    rar.add_bytes(b"a.mkv".to_vec(), vec![b'x'; 200_000], None, None)
        .unwrap();
    for (name, archive) in [
        ("a.7z", seven_zip(contents, None)),
        ("a.tar.xz", xz(&tar(contents))),
        ("a.rar", rar.to_bytes().unwrap()),
    ] {
        let place = Place::new(&format!("memory-{name}"));
        place.write(&format!("Show/{name}"), &archive);
        place.memory.store(64 * 1024, Ordering::SeqCst);
        for _ in 0..2 {
            let Extraction::NoRoom(why) = place.settle("Show", now()) else {
                panic!("{name}: extracted");
            };
            assert!(why.contains(name) && why.contains(" MB of memory"), "{why}");
        }
        assert_eq!(place.hidden(), Vec::<String>::new());
        place.memory.store(GB, Ordering::SeqCst);
        // It starts by itself, and it did not cost a try.
        place.check("Show", now());
        assert_eq!(place.extracted("Show").len(), 1, "{name}");
    }
}

/// It would wait for memory that is there already, or that is of no use.
#[test]
fn a_limit_that_is_not_the_memory_is_a_failure() {
    let limit = 64 * 1024 * 1024;
    for required in [2 * limit, 5 * GB] {
        let e = rars::Error::Rar50BufferedDecodeLimitExceeded { limit, required };
        assert!(matches!(archive::rar_stop(e, GB), Stop::Failed(_)));
    }
    let dictionary = |required| rars::Error::Rar50DictionaryLimitExceeded { limit: GB, required };
    assert!(matches!(archive::rar_stop(dictionary(2 * GB), GB), Stop::Memory(n) if n == 2 * GB));
}

#[test]
fn an_archive_that_needs_more_disk_waits_for_it() {
    let place = Place::new("disk");
    place.write("Show/a.zip", &zip(&[("a.mkv", b"video")]));
    place.disk.store(1000, Ordering::SeqCst);
    let Extraction::NoRoom(why) = place.settle("Show", now()) else {
        panic!("extracted");
    };
    assert!(why.contains(" MB of disk space"), "{why}");
    assert_eq!(place.hidden(), Vec::<String>::new());
    place.disk.store(100 * GB, Ordering::SeqCst);
    place.check("Show", now());
    assert_eq!(place.extracted("Show").len(), 1);
}

#[test]
fn a_disk_that_fills_up_stops_the_extraction() {
    let mut place = Place::new("full");
    // What is in it is known only once it is written.
    place.write("Show/a.mkv.gz", &gz(&noise(1, 1_000_000)));
    let looks = AtomicU64::new(0);
    place.extractor = Extractor::with_room(
        false,
        Arc::new(|| GB),
        Arc::new(move |_| {
            if looks.fetch_add(1, Ordering::SeqCst) == 0 {
                GB
            } else {
                0
            }
        }),
    );
    let why = place.failure("Show");
    assert!(why.contains("no more space on the disk"), "{why}");
}

/// A place where an archive may write 50 times its size and 100 kB.
fn strict(test: &str) -> Place {
    let mut place = Place::new(test);
    place.extractor = Arc::new(Extractor {
        delete_archives: false,
        memory: Arc::new(|| GB),
        disk: Arc::new(|_| 100 * GB),
        spare: 100_000,
        jobs: Mutex::default(),
    });
    place
}

#[test]
fn an_archive_that_holds_far_more_than_its_size_fails_at_once() {
    let zeros = vec![0; 20_000_000];
    let contents: &[(&str, &[u8])] = &[("a.mkv", &zeros)];
    let mut folder = tar_header("folder", zeros.len());
    folder.set_entry_type(tar::EntryType::Symlink);
    folder.set_cksum();
    let mut skipped = tar::Builder::new(Vec::new());
    skipped.append(&folder, &zeros[..]).unwrap();
    let mut rar = Builder::new(ArchiveVersion::Rar50);
    rar.add_bytes(b"a.mkv".to_vec(), zeros.clone(), None, None)
        .unwrap();
    for (name, archive) in [
        ("a.mkv.gz", gz(&zeros)),
        ("a.mkv.bz2", bz2(&zeros)),
        ("a.tar.xz", xz(&tar(contents))),
        ("a.zip", zip(contents)),
        ("a.7z", seven_zip(contents, None)),
        ("a.rar", rar.to_bytes().unwrap()),
        ("nested.zip", zip(&[("a.mkv.gz", &gz(&zeros))])),
        ("skipped.tar.gz", gz(&skipped.into_inner().unwrap())),
        ("empty.tar.gz", {
            let names: Vec<String> = (0..5_000).map(|n| format!("{n}.nfo")).collect();
            gz(&tar(&names
                .iter()
                .map(|n| (n.as_str(), &b""[..]))
                .collect::<Vec<_>>()))
        }),
    ] {
        assert!((archive.len() as u64) < 300_000, "{name}: {}", archive.len());
        let place = strict(&format!("ratio-{name}"));
        place.write(&format!("Show/{name}"), &archive);
        let told = place.settle("Show", now());
        assert!(
            matches!(&told, Extraction::Failed(why) if why.contains("far more than its size")),
            "{name}: {told:?}"
        );
        assert_eq!(place.hidden(), Vec::<String>::new());
    }
    // What does not pack is no trouble.
    let place = strict("ratio-ok");
    place.write("Show/a.zip", &zip(&[("a.mkv", &noise(1, 3_000_000))]));
    assert_eq!(place.extracted("Show").len(), 1);
}

#[test]
fn a_tar_with_a_name_of_many_megabytes_fails() {
    let mut header = tar_header("././@LongLink", 30_000_000);
    header.set_entry_type(tar::EntryType::GNULongName);
    header.set_cksum();
    let mut archive = tar::Builder::new(Vec::new());
    archive.append(&header, &vec![b'a'; 30_000_000][..]).unwrap();
    archive.append(&tar_header("a.mkv", 5), &b"video"[..]).unwrap();
    let place = Place::new("long-name");
    place.write("Show/a.tar.gz", &gz(&archive.into_inner().unwrap()));
    let told = place.settle("Show", now());
    assert!(
        matches!(&told, Extraction::Failed(why) if why.contains("the names in it are too long")),
        "{told:?}"
    );

    // One a release can have.
    let name = format!("{}/a.mkv", "folder".repeat(30));
    let mut archive = tar::Builder::new(Vec::new());
    let mut header = tar_header("x", 5);
    archive.append_data(&mut header, &name, &b"video"[..]).unwrap();
    let place = Place::new("name");
    place.write("Show/a.tar", &archive.into_inner().unwrap());
    assert_eq!(place.extracted("Show"), holding(&[(&name, b"video")]));
}

/// A volume that says little in many headers.
fn volume_of_headers(number: u8, headers: usize, last: bool) -> Vec<u8> {
    let header = |fields: &[u8]| {
        let mut sized = vec![fields.len() as u8];
        sized.extend(fields);
        let mut crc = flate2::Crc::new();
        crc.update(&sized);
        [&crc.sum().to_le_bytes()[..], &sized].concat()
    };
    let mut volume = b"Rar!\x1a\x07\x01\x00".to_vec();
    // One of a set, with its number.
    volume.extend(header(&[1, 0, 3, number]));
    // Of a type to pass over when it is not known.
    volume.extend(header(&[9, 4]).repeat(headers));
    volume.extend(header(&[5, 0, u8::from(!last)]));
    volume
}

#[test]
fn the_headers_of_a_rar_are_counted_in_all_its_volumes() {
    let told = |test: &str, headers: usize| {
        let place = Place::new(test);
        place.write("Show/a.part1.rar", &volume_of_headers(0, headers, false));
        place.write("Show/a.part2.rar", &volume_of_headers(1, headers, true));
        place.settle("Show", now())
    };
    // Each volume alone is within the limit.
    let many = told("headers-many", 60_000);
    assert!(
        matches!(&many, Extraction::Failed(why) if why.contains("the list of its files is too long")),
        "{many:?}"
    );
    let few = told("headers-few", 40_000);
    assert!(
        !matches!(&few, Extraction::Failed(why) if why.contains("the list of its files")),
        "{few:?}"
    );
}

#[test]
fn an_archive_with_no_name_but_its_extension() {
    for name in ["...rar", "..rar"] {
        let place = Place::new(&format!("nameless{}", name.len()));
        place.write(name, &rar5(&[("a.mkv", b"video")]).to_bytes().unwrap());
        assert_eq!(place.extracted(name), holding(&[("a.mkv", b"video")]), "{name}");
    }
}

#[test]
fn a_restart_in_the_middle_starts_again() {
    let mut place = Place::new("restart");
    place.write("Show/a.zip", &zip(&[("a.mkv", b"video")]));
    let Extraction::Done(trees) = place.settle("Show", now()) else {
        panic!("not extracted");
    };
    // As a stop in the middle leaves it.
    std::fs::write(Path::new(&trees.extracted).join("half.mkv"), b"vi").unwrap();
    place.write(&format!("{PREFIX}sonarr-0/Gone/half.mkv"), b"vi");
    let other = place.write(&format!("{PREFIX}radarr-0/Movie/a.mkv"), b"video");
    place.restart();
    // Nothing is taken for extracted.
    assert_eq!(place.extractor.extracted(APP, ID), None);
    assert!(matches!(place.check("Show", now()), Extraction::Working(_)));
    assert_eq!(place.extracted("Show"), holding(&[("a.mkv", b"video")]));
    // That of a download no longer there is gone, another application's not.
    assert!(!place.root.join(format!("{PREFIX}sonarr-0")).exists());
    assert!(other.is_file());

    // Nor does it take an extraction to come after what was left.
    place.restart();
    let tracked = Tracked {
        id: ID.into(),
        path: Some(place.root.join("Show").to_string_lossy().into_owned()),
        standing: Standing::Imported { may_delete: false },
    };
    place.extractor.tidy(APP, &[tracked], |_, _| true);
    assert_eq!(place.hidden(), [format!("{PREFIX}radarr-0")]);
}

#[test]
fn the_extracted_files_are_deleted_once_imported_and_the_archives_are_not() {
    let place = Place::new("tidy");
    let archive = place.write("Show/a.zip", &zip(&[("a.mkv", b"video")]));
    place.extracted("Show");
    place.tidy(Standing::Open, true);
    assert_eq!(place.hidden().len(), 1);
    place.tidy(Standing::Imported { may_delete: true }, true);
    assert_eq!(place.hidden(), Vec::<String>::new());
    assert!(archive.is_file());
}

#[test]
fn nothing_is_deleted_while_a_file_is_not_imported() {
    let place = Place::deleting("kept", true);
    let archive = place.write("Show/a.zip", &zip(&[("a.mkv", b"video")]));
    place.extracted("Show");
    place.tidy(Standing::Imported { may_delete: true }, false);
    assert_eq!(place.hidden().len(), 1);
    assert!(archive.is_file());
    // Until the download is gone.
    place.extractor.tidy(APP, &[], |_, _| false);
    assert_eq!(place.hidden(), Vec::<String>::new());
    assert!(archive.is_file());
}

#[test]
fn the_archives_are_deleted_after_a_full_import_when_asked() {
    let place = Place::deleting("archives", true);
    let volumes = ["multivol.part1.rar", "multivol.part2.rar", "multivol.part3.rar"];
    for volume in volumes {
        place.write(&format!("Show/Disc/{volume}"), &fixture(volume));
    }
    place.write("Show/a.zip", &zip(&[("b.mkv", b"video")]));
    place.write("Show/a.nfo", b"x");
    place.write("Show/a.sfv", b"x");
    place.extracted("Show");
    // Its client still seeds it.
    place.tidy(Standing::Imported { may_delete: false }, true);
    assert_eq!(place.hidden(), Vec::<String>::new());
    assert_eq!(files(&place.root).len(), 6);
    // Now it does not: the volumes go, and nothing else.
    place.tidy(Standing::Imported { may_delete: true }, true);
    let left = files(&place.root).into_keys().collect::<Vec<_>>();
    assert_eq!(left, ["Show/a.nfo", "Show/a.sfv"]);
}

#[test]
fn a_download_that_leaves_the_queue_takes_its_extraction_with_it() {
    let place = Place::new("gone");
    place.write("Show/a.zip", &zip(&[("a.mkv", &noise(1, 3_000_000))]));
    place.check("Show", now());
    // Being extracted, or waiting to be.
    place.extractor.tidy(APP, &[], |_, _| true);
    let started = Instant::now();
    while place.extractor.jobs.lock().recover().working {
        assert!(started.elapsed() < Duration::from_secs(60));
        std::thread::sleep(Duration::from_millis(2));
    }
    assert_eq!(place.hidden(), Vec::<String>::new());
}

#[test]
fn the_twin_of_a_folder_is_the_nearest_one_there() {
    let place = Place::new("twin");
    place.write("Show/Subs/a.srt", b"1");
    place.write("out/Show/E01/a.mkv", b"video");
    let path = |p: &str| place.root.join(p).to_string_lossy().into_owned();
    let trees = Trees {
        download: path("Show"),
        extracted: path("out/Show"),
    };
    assert!(trees.is_extracted(&path("out/Show/E01/a.mkv")));
    assert!(!trees.is_extracted(&path("Show/a.mkv")));
    assert_eq!(trees.twin(&path("out/Show/E01")), Some(path("Show")));
    assert_eq!(trees.twin(&path("Show/Subs")), Some(path("out/Show")));
    assert_eq!(trees.twin(&path("elsewhere")), None);
}
