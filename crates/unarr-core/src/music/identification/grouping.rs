//! Lidarr's `TrackGroupingService`: files split into the releases they
//! look like, by folder (multi-disc folders joined), then by album tag,
//! then by artist and album tags.

use super::model::{LocalAlbumRelease, LocalTrack};
use crate::music::decision::mapping::levenshtein_coefficient;
use crate::net_regex;
use crate::parser::netregex::Lazy;

const VARIOUS_ARTIST_TITLES: &[&str] = &["", "various artists", "various", "va", "unknown"];

static MULTI_DISC: [Lazy; 2] = [
    net_regex!(r"^(?<root>.*dis[ck][\W_]*)\d"),
    net_regex!(r"^(?<root>.*cd[\W_]*)\d"),
];

/// `GroupBy` in first-seen order, the groups with their items.
fn group_by<K: PartialEq + Clone, T: Clone>(items: &[T], key: impl Fn(&T) -> K) -> Vec<(K, Vec<T>)> {
    let mut groups: Vec<(K, Vec<T>)> = Vec::new();
    for item in items {
        let k = key(item);
        match groups.iter_mut().find(|(g, _)| *g == k) {
            Some((_, v)) => v.push(item.clone()),
            None => groups.push((k, vec![item.clone()])),
        }
    }
    groups
}

/// `HasCommonEntry`.
fn has_common_entry(values: &[Option<String>], threshold: f64, fuzz: f64) -> bool {
    let mut groups = group_by(values, |v| v.clone());
    // `OrderByDescending(count)`, stable.
    groups.sort_by_key(|g| std::cmp::Reverse(g.1.len()));
    let mut distinct = groups.len();
    let Some((most_common, first)) = groups.first() else {
        return true;
    };
    let mut most_common_count = first.len();
    let total = values.len();
    for (key, group) in groups.iter().skip(1) {
        if let (Some(m), Some(k)) = (most_common.as_deref(), key.as_deref()) {
            if !m.trim().is_empty() && !k.trim().is_empty() && levenshtein_coefficient(m, k) > fuzz {
                distinct -= 1;
                most_common_count += group.len();
            }
        }
    }
    !(distinct > 1
        && (distinct as f64 / total as f64 > threshold
            || (most_common_count as f64 / total as f64) < 1.0 - threshold))
}

/// `LooksLikeSingleRelease`.
pub fn looks_like_single_release(tracks: &[LocalTrack]) -> bool {
    let distinct_non_blank = |f: &dyn Fn(&LocalTrack) -> Option<String>| {
        let mut seen: Vec<String> = Vec::new();
        for t in tracks {
            if let Some(v) = f(t).filter(|v| !v.trim().is_empty()) {
                if !seen.contains(&v) {
                    seen.push(v);
                }
            }
        }
        seen.len()
    };
    if distinct_non_blank(&|t| t.file_track_info.album_mbid.clone()) > 1
        || distinct_non_blank(&|t| t.file_track_info.release_mbid.clone()) > 1
    {
        return false;
    }
    let albums: Vec<Option<String>> = tracks
        .iter()
        .map(|t| t.file_track_info.album_title.clone())
        .collect();
    if !has_common_entry(&albums, 0.25, 0.9) {
        return false;
    }
    if !is_various_artists(tracks) {
        let artists: Vec<Option<String>> = tracks
            .iter()
            .map(|t| t.file_track_info.artist_title.clone())
            .collect();
        if !has_common_entry(&artists, 0.25, 0.9) {
            return false;
        }
    }
    true
}

/// `IsVariousArtists`.
pub fn is_various_artists(tracks: &[LocalTrack]) -> bool {
    let artists: Vec<Option<String>> = tracks
        .iter()
        .map(|t| t.file_track_info.artist_title.clone())
        .collect();
    if !has_common_entry(&artists, 0.75, 0.9) {
        return true;
    }
    let mut groups = group_by(&artists, |v| v.clone());
    groups.sort_by_key(|g| std::cmp::Reverse(g.1.len()));
    // A null artist is not among the titles (`StringComparer.Contains(null)`
    // is false for these non-null entries).
    match groups.first().and_then(|(k, _)| k.as_deref()) {
        Some(top) => VARIOUS_ARTIST_TITLES.iter().any(|v| v.eq_ignore_ascii_case(top)),
        None => false,
    }
}

/// `Path.GetDirectoryName`, on `/` or `\`.
fn directory_name(path: &str) -> String {
    match path.rfind(['/', '\\']) {
        Some(i) => path[..i].to_string(),
        None => String::new(),
    }
}

/// `GroupTracksByDirectory`: the folders in order, a multi-disc folder
/// (`CD1`, `Disc 2`) gathering its siblings.
fn group_by_directory(tracks: &[LocalTrack]) -> Vec<Vec<LocalTrack>> {
    let mut folders: Vec<String> = Vec::new();
    for t in tracks {
        let f = directory_name(&t.path);
        if !folders.contains(&f) {
            folders.push(f);
        }
    }
    folders.sort();
    let mut out = Vec::new();
    let mut current: Vec<LocalTrack> = Vec::new();
    let mut subdir: Option<fancy_regex::Regex> = None;
    for folder in &folders {
        if let Some(re) = &subdir {
            if re.is_match(folder).unwrap_or(false) {
                // The original takes every path that starts as the folder's:
                // `CD2` takes the files of `CD20` too, which come twice.
                current.extend(
                    tracks
                        .iter()
                        .filter(|t| directory_name(&t.path) == *folder)
                        .cloned(),
                );
                continue;
            }
        }
        if !current.is_empty() {
            out.push(std::mem::take(&mut current));
        }
        subdir = None;
        current.extend(
            tracks
                .iter()
                .filter(|t| directory_name(&t.path) == *folder)
                .cloned(),
        );
        for re in &MULTI_DISC {
            if let Some(c) = re.captures(folder) {
                let root = c.value("root").unwrap_or("");
                subdir = fancy_regex::Regex::new(&format!("(?i)^{}\\d+$", escape(root))).ok();
                break;
            }
        }
        if subdir.is_none() {
            out.push(std::mem::take(&mut current));
        }
    }
    if !current.is_empty() {
        out.push(current);
    }
    out
}

/// `GroupTracks`.
pub fn group_tracks(tracks: &[LocalTrack]) -> Vec<LocalAlbumRelease> {
    let mut releases = Vec::new();
    let mut unprocessed = Vec::new();
    for group in group_by_directory(tracks) {
        if looks_like_single_release(&group) {
            releases.push(LocalAlbumRelease::new(group));
        } else {
            unprocessed.extend(group);
        }
    }
    let mut unprocessed2 = Vec::new();
    for (_, group) in group_by(&unprocessed, |t| t.file_track_info.album_title.clone()) {
        if looks_like_single_release(&group) {
            releases.push(LocalAlbumRelease::new(group));
        } else {
            unprocessed2.extend(group);
        }
    }
    for (_, group) in group_by(&unprocessed2, |t| {
        (
            t.file_track_info.artist_title.clone(),
            t.file_track_info.album_title.clone(),
        )
    }) {
        releases.push(LocalAlbumRelease::new(group));
    }
    releases
}

/// `Regex.Escape`.
fn escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        if "\\*+?|{}[]()^$.# \t\n".contains(c) {
            out.push('\\');
        }
        out.push(c);
    }
    out
}
