//! The original's seven identification cases (`IdentificationServiceFixture`,
//! `Files/Identification/*.json`), each on the library its artists had on
//! the metadata server when recorded (tests/vectors/lidarr/identification,
//! made by scripts/identification-vectors.py).

use std::io::Read;
use std::path::Path;
use std::sync::Arc;

use serde_json::Value;

use super::candidates::{Overrides, RemoteAlbums};
use super::filename::FilenameInfo;
use super::memory::MemoryLibrary;
use super::model::{LocalTrack, ReleaseInfo};
use super::service::{identify, matched_release_ids, Config, Fingerprints, Sources};
use crate::music::countries;
use crate::music::fingerprint::AllowFingerprinting;
use crate::music::metadata::{lower_keys, AlbumResource, ArtistResource};
use crate::music::tags::{ArtistTitleInfo, ParsedTrackInfo};

fn dir() -> std::path::PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/vectors/lidarr/identification")
}

/// `[d.]hh:mm:ss[.fffffff]` to ticks.
fn ticks(s: &str) -> i64 {
    let (days, rest) = match s.split_once('.') {
        Some((d, r)) if !d.contains(':') => (d.parse::<i64>().unwrap_or(0), r),
        _ => (0, s),
    };
    let (hms, frac) = rest.split_once('.').unwrap_or((rest, ""));
    let parts: Vec<i64> = hms.split(':').map(|p| p.parse().unwrap_or(0)).collect();
    let secs = days * 86400 + parts[0] * 3600 + parts[1] * 60 + parts[2];
    let frac: i64 = format!("{frac:0<7}")[..7].parse().unwrap_or(0);
    secs * 10_000_000 + frac
}

fn s(v: &Value, k: &str) -> Option<String> {
    v.get(k).and_then(Value::as_str).map(str::to_string)
}

fn info(v: &Value) -> ParsedTrackInfo {
    ParsedTrackInfo {
        title: s(v, "title"),
        clean_title: s(v, "cleanTitle"),
        artist_title: s(v, "artistTitle"),
        album_title: s(v, "albumTitle"),
        artist_title_info: v.get("artistTitleInfo").map(|a| ArtistTitleInfo {
            title: s(a, "title"),
            year: a.get("year").and_then(Value::as_i64).unwrap_or(0) as i32,
        }),
        artist_mbid: s(v, "artistMBId"),
        album_mbid: s(v, "albumMBId"),
        release_mbid: s(v, "releaseMBId"),
        recording_mbid: s(v, "recordingMBId"),
        track_mbid: s(v, "trackMBId"),
        disc_number: v.get("discNumber").and_then(Value::as_i64).unwrap_or(0) as i32,
        disc_count: v.get("discCount").and_then(Value::as_i64).unwrap_or(0) as i32,
        country: v
            .get("country")
            .and_then(|c| s(c, "twoLetterCode"))
            .and_then(|c| countries::find(&c)),
        year: v.get("year").and_then(Value::as_u64).unwrap_or(0) as u32,
        label: s(v, "label"),
        catalog_number: s(v, "catalogNumber"),
        disambiguation: s(v, "disambiguation"),
        duration: s(v, "duration").map(|d| ticks(&d)).unwrap_or(0),
        track_numbers: v
            .get("trackNumbers")
            .and_then(Value::as_array)
            .map(|a| a.iter().filter_map(Value::as_i64).map(|n| n as i32).collect())
            .unwrap_or_default(),
        ..Default::default()
    }
}

/// The case's fingerprints, by path.
struct GivenFingerprints(Vec<(String, Option<Vec<String>>)>);

impl Fingerprints for GivenFingerprints {
    fn lookup(&self, tracks: &mut [LocalTrack], _: f64) {
        for t in tracks {
            t.acoust_id_results = self
                .0
                .iter()
                .find(|(p, _)| *p == t.path)
                .and_then(|(_, r)| r.clone());
        }
    }
}

/// `AddNewArtists` is off in the cases: the metadata server is not asked.
struct NoRemote;

impl RemoteAlbums for NoRemote {
    fn search_by_mbid(&self, _: &str) -> Result<Vec<Arc<ReleaseInfo>>, String> {
        Ok(Vec::new())
    }
    fn search_by_recording_ids(&self, _: &[String]) -> Result<Vec<Arc<ReleaseInfo>>, String> {
        Ok(Vec::new())
    }
    fn search(&self, _: &str, _: &str) -> Result<Vec<Arc<ReleaseInfo>>, String> {
        Ok(Vec::new())
    }
}

/// The cases whose expectation the metadata server's answers have moved
/// away from since the original wrote them (its fixture asks the server
/// live, and runs only by hand): the release the original's rules pick on
/// the recorded answers, and why.
const MOVED: &[(&str, &str, &str)] = &[
    (
        "CorruptFile",
        "1a933b48-c3e2-49a9-94ba-946e3cec0189",
        "the server now has a United States release beside the expected European one, the files name no \
         country, and `PreferredCountries` ranks the United States first",
    ),
    (
        "PreferMissingToBadMatch",
        "abd5b4b0-485d-4729-a9dc-13ba79110553",
        "the 1984 release and the expected 2015 remaster are at the same distance, and the first in the \
         library's order wins (`GetBestRelease` keeps a strictly smaller one)",
    ),
    (
        "SucceedWhenManyAlbumsHaveSameTitle",
        "5f0922e6-c2a3-4644-8eb8-f383347033dd",
        "the vinyl and the expected CD are at the same distance, and the server now lists the vinyl first",
    ),
];

fn run(name: &str) {
    let wrapped: Value =
        serde_json::from_slice(&std::fs::read(dir().join(format!("{name}.json"))).unwrap()).unwrap();
    let case = wrapped["data"].clone();
    let mut gz = Vec::new();
    flate2::read::GzDecoder::new(&std::fs::read(dir().join(format!("{name}.library.json.gz"))).unwrap()[..])
        .read_to_end(&mut gz)
        .unwrap();
    let library_json: Value = serde_json::from_slice(&gz).unwrap();
    let mut library = MemoryLibrary::default();
    for entry in library_json.as_array().unwrap() {
        let artist: ArtistResource = serde_json::from_value(lower_keys(entry["artist"].clone())).unwrap();
        let albums: Vec<AlbumResource> = entry["albums"]
            .as_array()
            .unwrap()
            .iter()
            .map(|a| AlbumResource::from_json(a.clone()).unwrap())
            .collect();
        library.add_artist(&artist, &albums);
    }
    let specified = s(&case, "artist").and_then(|id| {
        library
            .artists
            .iter()
            .find(|a| a.artist.foreign_artist_id == id)
            .map(|a| a.artist.clone())
    });
    let overrides = Overrides {
        artist: specified,
        ..Default::default()
    };
    let tracks: Vec<LocalTrack> = case["tracks"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| LocalTrack {
            path: s(t, "path").unwrap(),
            file_track_info: info(&t["fileTrackInfo"]),
            ..Default::default()
        })
        .collect();
    let given = case.get("fingerprints").and_then(Value::as_array).map(|f| {
        GivenFingerprints(
            f.iter()
                .map(|x| {
                    (
                        s(x, "path").unwrap_or_default(),
                        x.get("acoustIdResults")
                            .and_then(Value::as_array)
                            .map(|a| a.iter().filter_map(Value::as_str).map(str::to_string).collect()),
                    )
                })
                .collect(),
        )
    });
    let none = GivenFingerprints(Vec::new());
    // The fixture's config service is a mock: fingerprinting is `Never`
    // (the enum's default) unless the case gives fingerprints.
    let allow = if given.is_some() {
        AllowFingerprinting::AllFiles
    } else {
        AllowFingerprinting::Never
    };
    let config = Config {
        new_download: case["newDownload"].as_bool().unwrap_or(false),
        single_release: case["singleRelease"].as_bool().unwrap_or(false),
        include_existing: false,
        add_new_artists: false,
        allow_fingerprinting: allow,
    };
    let read_tags = |_: &str| ParsedTrackInfo::default();
    let sources = Sources {
        library: &library,
        remote: &NoRemote,
        fingerprints: given
            .as_ref()
            .map_or(&none as &dyn Fingerprints, |g| g as &dyn Fingerprints),
        augment: &FilenameInfo,
        read_tags: &read_tags,
    };
    let result = identify(&sources, tracks, &overrides, &config);
    let mut expected: Vec<String> = case["expectedMusicBrainzReleaseIds"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap().to_string())
        .collect();
    let mut found = matched_release_ids(&result);
    assert_eq!(result.len(), expected.len(), "{name}: groups");
    if let Some((_, today, why)) = MOVED.iter().find(|(n, ..)| *n == name) {
        assert_eq!(found, vec![today.to_string()], "{name}: {why}");
        return;
    }
    expected.sort();
    found.sort();
    assert_eq!(found, expected, "{name}");
}

/// More files than [`super::service::MAX_FILES`] taken for one album: left
/// unmatched, nothing asked of the library or the fingerprints.
#[test]
fn too_many_files_for_one_album_are_not_identified() {
    struct NotAsked;
    impl Fingerprints for NotAsked {
        fn lookup(&self, _: &mut [LocalTrack], _: f64) {
            panic!("fingerprints asked for");
        }
    }
    let tracks = vec![LocalTrack::default(); super::service::MAX_FILES + 1];
    let config = Config {
        new_download: true,
        single_release: true,
        include_existing: false,
        add_new_artists: false,
        allow_fingerprinting: AllowFingerprinting::AllFiles,
    };
    let sources = Sources {
        library: &MemoryLibrary::default(),
        remote: &NoRemote,
        fingerprints: &NotAsked,
        augment: &super::service::NoAugment,
        read_tags: &|_| ParsedTrackInfo::default(),
    };
    let result = identify(&sources, tracks, &Overrides::default(), &config);
    assert_eq!(result.len(), 1);
    assert!(result[0].album_release.is_none());
}

#[test]
fn should_match_tracks_files_with_mb_ids() {
    run("FilesWithMBIds");
}

#[test]
fn should_match_tracks_prefer_missing_to_bad_match() {
    run("PreferMissingToBadMatch");
}

#[test]
fn should_match_tracks_inconsistent_typos_in_album() {
    run("InconsistentTyposInAlbum");
}

#[test]
fn should_match_tracks_succeed_when_many_albums_have_same_title() {
    run("SucceedWhenManyAlbumsHaveSameTitle");
}

#[test]
fn should_match_tracks_penalize_unknown_media() {
    run("PenalizeUnknownMedia");
}

#[test]
fn should_match_tracks_corrupt_file() {
    run("CorruptFile");
}

#[test]
fn should_match_tracks_files_without_tags() {
    run("FilesWithoutTags");
}
