//! `TrackGroupingServiceFixture`.

use super::{nbuilder_local_track, nbuilder_parsed_track_info};
use crate::music::identification::grouping::{group_tracks, is_various_artists, looks_like_single_release};
use crate::music::identification::model::LocalTrack;
use crate::music::tags::ParsedTrackInfo;

/// `AsOsAgnostic` off Windows: `C:\x\y` is `/C/x/y`.
fn os_agnostic(path: &str) -> String {
    let mut p = path.to_string();
    if p.len() > 2 && p.as_bytes()[1] == b':' {
        p = format!("/{}", p.replace(':', ""));
    }
    p.replace('\\', "/")
}

/// `Path.Combine`.
fn combine(root: &str, name: &str) -> String {
    format!("{}/{}", root.trim_end_matches('/'), name)
}

/// `GivenTracks`: `Builder<ParsedTrackInfo>.CreateListOfSize(count)` with
/// the artist and album, no MusicBrainz ids, each file named by its title.
fn given_tracks(root: &str, artist: &str, album: &str, count: i32) -> Vec<LocalTrack> {
    (1..=count)
        .map(|i| {
            let info = ParsedTrackInfo {
                artist_title: Some(artist.into()),
                album_title: Some(album.into()),
                album_mbid: None,
                release_mbid: None,
                ..nbuilder_parsed_track_info(i)
            };
            let path = combine(root, info.title.as_deref().unwrap_or_default());
            LocalTrack {
                path,
                ..nbuilder_local_track(1, info)
            }
        })
        .collect()
}

/// `GivenTracksWithNoTags`.
fn given_tracks_with_no_tags(root: &str, count: i32) -> Vec<LocalTrack> {
    (0..count)
        .map(|i| LocalTrack {
            path: combine(root, &format!("{i}.mp3")),
            ..nbuilder_local_track(1, ParsedTrackInfo::default())
        })
        .collect()
}

/// The fixture's `RandomGenerator`: a xorshift, seeded per repetition so a
/// failure can be replayed.
struct Random(u64);

impl Random {
    /// `Next(min, max)`: `min` to `max - 1`.
    fn next(&mut self, min: usize, max: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        min + (self.0 % (max - min) as u64) as usize
    }
}

/// `RandomValueNamerShortStrings.GetString`: 1 to 99 characters out of
/// `a`..`y`, `A`..`Y` and `0`..`7` (the C# loops stop before the last
/// letter, and the index before the last of the list).
// The original's loops stop short of `z`, `Z` and `9`: the ranges are
// half-open on purpose.
#[allow(clippy::almost_complete_range)]
fn random_string(rng: &mut Random) -> String {
    let allowed: Vec<char> = ('a'..'z').chain('A'..'Z').chain('0'..'9').collect();
    let length = rng.next(1, 100);
    (0..length)
        .map(|_| allowed[rng.next(0, allowed.len() - 1)])
        .collect()
}

/// `GivenVaTracks`: every string tag random but the album, no MusicBrainz
/// ids, in `C:\music\incoming`.
fn given_va_tracks(rng: &mut Random, _root: &str, _album: &str, count: i32) -> Vec<LocalTrack> {
    let root = os_agnostic(r"C:\music\incoming");
    (0..count)
        .map(|_| {
            let mut s = || Some(random_string(rng));
            let info = ParsedTrackInfo {
                title: s(),
                clean_title: s(),
                artist_title: s(),
                album_title: Some("album".into()),
                artist_mbid: s(),
                album_mbid: None,
                release_mbid: None,
                recording_mbid: s(),
                track_mbid: s(),
                label: s(),
                catalog_number: s(),
                disambiguation: s(),
                release_group: s(),
                release_hash: s(),
                ..Default::default()
            };
            let path = combine(&root, info.title.as_deref().unwrap_or_default());
            LocalTrack {
                path,
                ..nbuilder_local_track(1, info)
            }
        })
        .collect()
}

/// `[Repeat(100)]`.
fn repeat(test: impl Fn(&mut Random)) {
    for seed in 1..=100u64 {
        let mut rng = Random(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15));
        test(&mut rng);
    }
}

fn counts(output: &[crate::music::identification::model::LocalAlbumRelease]) -> Vec<usize> {
    output.iter().map(|r| r.local_tracks.len()).collect()
}

fn single_artist_is_not_various_artists(count: i32) {
    let tracks = given_tracks(&os_agnostic(r"C:\music\incoming"), "artist", "album", count);
    assert!(!is_various_artists(&tracks));
}

#[test]
fn single_artist_is_not_various_artists_1() {
    single_artist_is_not_various_artists(1);
}

#[test]
fn single_artist_is_not_various_artists_2() {
    single_artist_is_not_various_artists(2);
}

#[test]
fn single_artist_is_not_various_artists_10() {
    single_artist_is_not_various_artists(10);
}

#[test]
fn all_different_artists_is_various_artists() {
    repeat(|rng| {
        let tracks = given_va_tracks(rng, &os_agnostic(r"C:\music\incoming"), "album", 10);
        assert!(is_various_artists(&tracks));
    });
}

#[test]
fn two_artists_is_not_various_artists() {
    let dir = os_agnostic(r"C:\music\incoming");
    let mut tracks = given_tracks(&dir, "artist1", "album", 10);
    tracks.extend(given_tracks(&dir, "artist2", "album", 10));

    assert!(!is_various_artists(&tracks));
}

#[test]
fn mostly_different_artists_is_various_artists() {
    repeat(|rng| {
        let dir = os_agnostic(r"C:\music\incoming");
        let mut tracks = given_va_tracks(rng, &dir, "album", 10);
        tracks.extend(given_tracks(&dir, "single_artist", "album", 2));
        assert!(is_various_artists(&tracks));
    });
}

fn va_artist_title_is_various_artists(artist: &str) {
    let tracks = given_tracks(&os_agnostic(r"C:\music\incoming"), artist, "album", 10);
    assert!(is_various_artists(&tracks), "{artist}");
}

#[test]
fn va_artist_title_is_various_artists_empty() {
    va_artist_title_is_various_artists("");
}

#[test]
fn va_artist_title_is_various_artists_various_artists() {
    va_artist_title_is_various_artists("Various Artists");
}

#[test]
fn va_artist_title_is_various_artists_various() {
    va_artist_title_is_various_artists("Various");
}

#[test]
fn va_artist_title_is_various_artists_va() {
    va_artist_title_is_various_artists("VA");
}

#[test]
fn va_artist_title_is_various_artists_unknown() {
    va_artist_title_is_various_artists("Unknown");
}

fn va_in_artist_name_is_not_various_artists(artist: &str) {
    let tracks = given_tracks(&os_agnostic(r"C:\music\incoming"), artist, "album", 10);
    assert!(!is_various_artists(&tracks), "{artist}");
}

#[test]
fn va_in_artist_name_is_not_various_artists_va_punctuation() {
    va_in_artist_name_is_not_various_artists("Va?!");
}

#[test]
fn va_in_artist_name_is_not_various_artists_va_va_voom() {
    va_in_artist_name_is_not_various_artists("Va Va Voom");
}

#[test]
fn va_in_artist_name_is_not_various_artists_v_a_jr() {
    va_in_artist_name_is_not_various_artists("V.A. Jr.");
}

#[test]
fn va_in_artist_name_is_not_various_artists_ca_va() {
    va_in_artist_name_is_not_various_artists("Ca Va");
}

fn should_group_single_artist_album(count: i32) {
    let tracks = given_tracks(&os_agnostic(r"C:\music\incoming"), "artist", "album", count);
    let output = group_tracks(&tracks);

    assert!(!is_various_artists(&tracks));
    assert!(looks_like_single_release(&tracks));

    assert_eq!(counts(&output), vec![count as usize]);
}

#[test]
fn should_group_single_artist_album_1() {
    should_group_single_artist_album(1);
}

#[test]
fn should_group_single_artist_album_2() {
    should_group_single_artist_album(2);
}

#[test]
fn should_group_single_artist_album_10() {
    should_group_single_artist_album(10);
}

fn should_group_multi_disc_release(media_name: &str) {
    let mut tracks = given_tracks(
        &os_agnostic(&format!(r"C:\music\incoming\artist - album\{media_name} 1")),
        "artist",
        "album",
        10,
    );
    tracks.extend(given_tracks(
        &os_agnostic(&format!(r"C:\music\incoming\artist - album\{media_name} 2")),
        "artist",
        "album",
        5,
    ));

    assert!(!is_various_artists(&tracks));
    assert!(looks_like_single_release(&tracks));

    let output = group_tracks(&tracks);
    assert_eq!(counts(&output), vec![15], "{media_name}");
}

#[test]
fn should_group_multi_disc_release_cd() {
    should_group_multi_disc_release("cd");
}

#[test]
fn should_group_multi_disc_release_disc() {
    should_group_multi_disc_release("disc");
}

#[test]
fn should_group_multi_disc_release_disk() {
    should_group_multi_disc_release("disk");
}

#[test]
fn should_not_group_two_different_albums_by_same_artist() {
    let mut tracks = given_tracks(
        &os_agnostic(r"C:\music\incoming\artist - album1"),
        "artist",
        "album1",
        10,
    );
    tracks.extend(given_tracks(
        &os_agnostic(r"C:\music\incoming\artist - album2"),
        "artist",
        "album2",
        5,
    ));

    assert!(!is_various_artists(&tracks));
    assert!(!looks_like_single_release(&tracks));

    let output = group_tracks(&tracks);
    assert_eq!(counts(&output), vec![10, 5]);
}

#[test]
fn should_group_albums_with_typos() {
    let dir = os_agnostic(r"C:\music\incoming\artist - album");
    let mut tracks = given_tracks(&dir, "artist", "Rastaman Vibration (Remastered)", 10);
    tracks.extend(given_tracks(&dir, "artist", "Rastaman Vibration (Remastered", 5));

    assert!(!is_various_artists(&tracks));
    assert!(looks_like_single_release(&tracks));

    let output = group_tracks(&tracks);
    assert_eq!(counts(&output), vec![15]);
}

#[test]
fn should_not_group_two_different_tracks_in_same_directory() {
    let dir = os_agnostic(r"C:\music\incoming");
    let mut tracks = given_tracks(&dir, "artist", "album1", 1);
    tracks.extend(given_tracks(&dir, "artist", "album2", 1));

    assert!(!is_various_artists(&tracks));
    assert!(!looks_like_single_release(&tracks));

    let output = group_tracks(&tracks);
    assert_eq!(counts(&output), vec![1, 1]);
}

#[test]
fn should_separate_two_albums_in_same_directory() {
    let mut tracks = given_tracks(
        &os_agnostic(r"C:\music\incoming\artist discog"),
        "artist",
        "album1",
        10,
    );
    tracks.extend(given_tracks(
        &os_agnostic(r"C:\music\incoming\artist disog"),
        "artist",
        "album2",
        5,
    ));

    assert!(!is_various_artists(&tracks));
    assert!(!looks_like_single_release(&tracks));

    let output = group_tracks(&tracks);
    assert_eq!(counts(&output), vec![10, 5]);
}

#[test]
fn should_separate_many_albums_in_same_directory() {
    let mut tracks = Vec::new();
    for i in 0..100 {
        tracks.extend(given_tracks(
            &os_agnostic(r"C:\music"),
            &format!("artist{i}"),
            &format!("album{i}"),
            10,
        ));
    }

    // don't test various artists here because it's designed to only work if there's a common album
    assert!(!looks_like_single_release(&tracks));

    let output = group_tracks(&tracks);
    assert_eq!(output.len(), 100);
    let mut distinct = counts(&output);
    distinct.sort();
    distinct.dedup();
    assert_eq!(distinct, vec![10]);
}

#[test]
fn should_separate_two_albums_by_different_artists_in_same_directory() {
    let dir = os_agnostic(r"C:\music\incoming");
    let mut tracks = given_tracks(&dir, "artist1", "album1", 10);
    tracks.extend(given_tracks(&dir, "artist2", "album2", 5));

    assert!(!is_various_artists(&tracks));
    assert!(!looks_like_single_release(&tracks));

    let output = group_tracks(&tracks);
    assert_eq!(counts(&output), vec![10, 5]);
}

#[test]
fn should_group_va_release() {
    repeat(|rng| {
        let tracks = given_va_tracks(rng, &os_agnostic(r"C:\music\incoming"), "album", 10);

        assert!(is_various_artists(&tracks));
        assert!(looks_like_single_release(&tracks));

        let output = group_tracks(&tracks);
        assert_eq!(counts(&output), vec![10]);
    });
}

#[test]
fn should_not_group_two_albums_by_different_artists_with_same_title() {
    let dir = os_agnostic(r"C:\music\incoming\album");
    let mut tracks = given_tracks(&dir, "artist1", "album", 10);
    tracks.extend(given_tracks(&dir, "artist2", "album", 5));

    assert!(!is_various_artists(&tracks));
    assert!(!looks_like_single_release(&tracks));

    let output = group_tracks(&tracks);
    assert_eq!(counts(&output), vec![10, 5]);
}

#[test]
fn should_not_fail_if_all_tags_null() {
    let tracks = given_tracks_with_no_tags(&os_agnostic(r"C:\music\incoming\album"), 10);

    assert!(!is_various_artists(&tracks));
    assert!(looks_like_single_release(&tracks));

    let output = group_tracks(&tracks);
    assert_eq!(counts(&output), vec![10]);
}

#[test]
fn should_not_fail_if_some_tags_null() {
    let dir = os_agnostic(r"C:\music\incoming\album");
    let mut tracks = given_tracks(&dir, "artist1", "album", 10);
    tracks.extend(given_tracks_with_no_tags(&dir, 2));

    assert!(!is_various_artists(&tracks));
    assert!(looks_like_single_release(&tracks));

    let output = group_tracks(&tracks);
    assert_eq!(counts(&output), vec![12]);
}

#[test]
fn should_cope_with_one_album_in_subfolder_of_another() {
    let mut tracks = given_tracks(&os_agnostic(r"C:\music\incoming\album"), "artist1", "album", 10);
    tracks.extend(given_tracks(
        &os_agnostic(r"C:\music\incoming\album\anotheralbum"),
        "artist2",
        "album2",
        10,
    ));

    assert!(!is_various_artists(&tracks));
    assert!(!looks_like_single_release(&tracks));

    let output = group_tracks(&tracks);
    assert_eq!(counts(&output), vec![10, 10]);
}

/// Disc 2's folder does not take the files of disc 20.
#[test]
fn should_take_the_files_of_each_disc_once() {
    let mut tracks = Vec::new();
    for disc in 1..=21 {
        tracks.extend(given_tracks(
            &format!("/music/artist - album/CD{disc}"),
            "artist",
            "album",
            2,
        ));
    }
    assert_eq!(counts(&group_tracks(&tracks)), vec![42]);
}
