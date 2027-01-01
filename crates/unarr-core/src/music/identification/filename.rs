//! Lidarr's `AggregateFilenameInfo`: when a group's files lack a title, a
//! track number or a disc number in their tags, the file names are matched
//! against a list of layouts (`01 - Artist - Title`, `Artist - Title`...),
//! and a layout every file of the group fits fills what the tags lack.

use fancy_regex::Regex;

use super::model::{LocalAlbumRelease, LocalTrack};
use super::service::Augment;
use crate::parser::title::remove_accent;

/// `CharsAndSeps`.
const CHARS_AND_SEPS: [(&str, &str); 2] = [(r"a-z0-9,\(\)\.&'’\s", r"\s_-"), (r"a-z0-9,\(\)\.\&'’_", r"\s-")];

fn patterns(chars: &str, sep: &str) -> Vec<Regex> {
    let sep1 = format!(r"(?<sep>[{sep}]+)");
    let sepn = r"\k<sep>";
    let artist = format!(r"(?<artist>[{chars}]+)");
    let track = r"(?<track>\d+)";
    let title = format!(r"(?<title>[{chars}]+)");
    let tag = format!(r"(?<tag>[{chars}]+)");
    [
        format!("^{track}{sep1}{artist}{sepn}{title}{sepn}{tag}$"),
        format!("^{track}{sep1}{artist}{sepn}{tag}{sepn}{title}$"),
        format!("^{track}{sep1}{artist}{sepn}{title}$"),
        format!("^{artist}{sep1}{tag}{sepn}{track}{sepn}{title}$"),
        format!("^{artist}{sep1}{track}{sepn}{title}{sepn}{tag}$"),
        format!("^{artist}{sep1}{track}{sepn}{title}$"),
        format!("^{artist}{sep1}{title}{sepn}{tag}$"),
        format!("^{artist}{sep1}{tag}{sepn}{title}$"),
        format!("^{artist}{sep1}{title}$"),
        format!("^{track}{sep1}{title}$"),
        format!("^{track}{sep1}{tag}{sepn}{title}$"),
        format!("^{track}{sep1}{title}{sepn}{tag}$"),
        format!("^{title}$"),
    ]
    .iter()
    .filter_map(|p| Regex::new(&format!("(?i){p}")).ok())
    .collect()
}

/// `Path.GetFileNameWithoutExtension`.
fn stem(path: &str) -> &str {
    let name = path.rsplit(['/', '\\']).next().unwrap_or(path);
    match name.rfind('.') {
        Some(i) => &name[..i],
        None => name,
    }
}

/// The groups of a match, by name.
type Groups = Vec<(&'static str, String)>;

fn group<'a>(c: &'a Groups, name: &str) -> &'a str {
    c.iter().find(|(n, _)| *n == name).map_or("", |(_, v)| v.as_str())
}

/// `AggregateFilenameInfo.Aggregate`.
pub fn aggregate(release: &mut LocalAlbumRelease) {
    let tracks = &release.local_tracks;
    // A file whose tags could not be read has no title, and no track numbers.
    let lacking = tracks.iter().any(|t| {
        t.file_track_info
            .title
            .as_deref()
            .is_none_or(|s| s.trim().is_empty())
            || t.file_track_info.track_numbers.first().is_none_or(|n| *n == 0)
            || t.file_track_info.disc_number == 0
    });
    if !lacking {
        return;
    }
    for (chars, sep) in CHARS_AND_SEPS {
        for pattern in patterns(chars, sep) {
            apply(&mut release.local_tracks, &pattern);
        }
    }
}

fn apply(tracks: &mut [LocalTrack], pattern: &Regex) {
    let names: Vec<String> = tracks.iter().map(|t| remove_accent(stem(&t.path))).collect();
    let mut matches = Vec::with_capacity(names.len());
    for n in &names {
        match pattern.captures(n) {
            Ok(Some(c)) => matches.push(
                ["artist", "track", "title", "tag"]
                    .iter()
                    .map(|g| (*g, c.name(g).map_or(String::new(), |m| m.as_str().to_string())))
                    .collect::<Groups>(),
            ),
            _ => return,
        }
    }
    let Some(first) = matches.first() else { return };
    let has = |g: &str| pattern.capture_names().flatten().any(|n| n == g);
    let equal = |g: &str| {
        let mut values: Vec<&str> = matches.iter().map(|c| group(c, g)).collect();
        values.dedup();
        values.iter().all(|v| *v == values[0])
    };
    if has("tag") && !equal("tag") {
        return;
    }
    let title_field = if has("artist") {
        let (artist, field) = if equal("artist") {
            (group(first, "artist").trim().to_string(), "title")
        } else if equal("title") {
            (group(first, "title").trim().to_string(), "artist")
        } else {
            return;
        };
        for t in tracks.iter_mut() {
            if t.file_track_info
                .artist_title
                .as_deref()
                .is_none_or(|a| a.trim().is_empty())
            {
                t.file_track_info.artist_title = Some(artist.clone());
            }
        }
        field
    } else {
        "title"
    };
    for (t, c) in tracks.iter_mut().zip(&matches) {
        let info = &mut t.file_track_info;
        if info.title.as_deref().is_none_or(|s| s.trim().is_empty()) {
            info.title = Some(group(c, title_field).trim().to_string());
        }
        if has("track") && info.track_numbers.first().is_none_or(|n| *n == 0) {
            let mut n: i32 = group(c, "track").parse().unwrap_or(0);
            if n > 100 {
                info.disc_number = n / 100;
                n %= 100;
            }
            info.track_numbers = vec![n];
        }
    }
}

/// The augmenter of identification: the file names' tags.
pub struct FilenameInfo;

impl Augment for FilenameInfo {
    fn augment_release(&self, release: &mut LocalAlbumRelease) {
        aggregate(release);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_without_tags_is_named_by_its_file_name() {
        let track = LocalTrack {
            path: "/music/Artist/Artist - Album - 01 - Title.ogg".into(),
            ..Default::default()
        };
        assert!(track.file_track_info.track_numbers.is_empty());
        let mut release = LocalAlbumRelease::new(vec![track]);
        aggregate(&mut release);
        let info = &release.local_tracks[0].file_track_info;
        assert_eq!(info.artist_title.as_deref(), Some("Artist"));
        assert_eq!(info.title.as_deref(), Some("Title"));
        assert_eq!(info.track_numbers, [1]);
    }
}
