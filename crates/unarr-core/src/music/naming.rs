//! Lidarr's `FileNameBuilder.BuildTrackFileName` with renaming on: the
//! standard or multi-disc track format, split on its folder separators,
//! each component's artist, album, medium, track, file, quality and media
//! info tokens replaced, the track title fitted to what is left of the
//! path. The token machinery is the shared one (`crate::naming`); the
//! tokens and the cleaning are Lidarr's.

use std::sync::OnceLock;

use crate::sql::Connection;
use fancy_regex::Regex;

use crate::music::store::{self, Artist, NamingConfig, TrackFile};
use crate::naming::{replace_tokens_by, truncate, Handlers, TokenMatch};

/// `LongPathSupport.MaxFilePathLength` on Linux.
pub const MAX_FILE_PATH_LENGTH: i64 = 4096;
/// `LongPathSupport.MaxFileNameLength` on Linux.
const MAX_FILE_NAME_LENGTH: i64 = 255;

macro_rules! regex {
    ($name:ident, $pattern:expr) => {
        fn $name() -> &'static Regex {
            static RE: OnceLock<Regex> = OnceLock::new();
            RE.get_or_init(|| Regex::new($pattern).expect(stringify!($name)))
        }
    };
}

regex!(track_re, r"(?i)(?<track>\{track(?::0+)?\})");
regex!(medium_re, r"(?i)(?<medium>\{medium(?::0+)?\})");
regex!(cleanup_re, r"([- ._])(\1)+");
regex!(trim_separators_re, r"[- ._]+$");
regex!(
    scenify_remove_re,
    r#"(?i)(?<=\s)(,|<|>|\/|\\|;|:|'|"|\||`|~|!|\?|@|$|%|^|\*|-|_|=){1}(?=\s)|('|:|\?|,)(?=(?:(?:s|m)\s)|\s|$)|(\(|\)|\[|\]|\{|\})"#
);
regex!(multi_part_re, r"(?i)(?:\(\d+\)|(Part|Pt\.?)\s?\d+)$");
regex!(title_prefix_re, r"(?i)^(The|An|A) (.*?)((?: *\([^)]+\))*)$");
regex!(
    reserved_device_re,
    r"(?i)^(?:aux|com[1-9]|con|lpt[1-9]|nul|prn)\."
);

const BAD_CHARACTERS: [&str; 8] = ["\\", "/", "<", ">", "?", "*", "|", "\""];
const GOOD_CHARACTERS: [&str; 8] = ["+", "+", "", "", "!", "-", "", ""];

/// `CleanFileName(name, namingConfig)`: Lidarr's colon replacement (0
/// delete, 1 dash, 2 space dash, 3 space dash space, 4 smart).
pub fn clean_file_name(name: &str, config: &NamingConfig) -> String {
    let mut result = name.to_string();
    if config.replace_illegal_characters {
        match config.colon_replacement_format {
            4 => {
                result = result.replace(": ", " - ");
                result = result.replace(':', "-");
            }
            other => {
                let replacement = match other {
                    1 => "-",
                    2 => " -",
                    3 => " - ",
                    _ => "",
                };
                result = result.replace(':', replacement);
            }
        }
    } else {
        result = result.replace(':', "");
    }
    for (bad, good) in BAD_CHARACTERS.iter().zip(GOOD_CHARACTERS) {
        result = result.replace(
            bad,
            if config.replace_illegal_characters {
                good
            } else {
                ""
            },
        );
    }
    result
        .trim_start_matches([' ', '.'])
        .trim_end_matches(' ')
        .to_string()
}

fn remove_diacritics(text: &str) -> String {
    use unicode_normalization::UnicodeNormalization;
    text.nfd()
        .filter(|c| !unicode_normalization::char::is_combining_mark(*c))
        .collect()
}

/// `CleanTitle`.
pub fn clean_title(title: &str) -> String {
    let title = title.replace('&', "and").replace('/', " ");
    let title = scenify_remove_re().replace_all(&title, "").into_owned();
    remove_diacritics(&title)
}

/// `TitleThe`.
pub fn title_the(title: &str) -> String {
    title_prefix_re().replace(title, "$2, $1$3").into_owned()
}

/// `CleanTitleThe`.
pub fn clean_title_the(title: &str) -> String {
    if let Ok(Some(c)) = title_prefix_re().captures(title) {
        return format!(
            "{}, {}{}",
            clean_title(&c[2]).trim(),
            &c[1],
            clean_title(c.get(3).map_or("", |m| m.as_str()))
        );
    }
    clean_title(title)
}

/// `TitleFirstCharacter`.
fn title_first_character(title: &str) -> String {
    let chars: Vec<char> = title.chars().collect();
    for c in chars.iter().take(2) {
        if c.is_alphanumeric() {
            let upper: String = c.to_uppercase().collect();
            return remove_diacritics(&upper)
                .chars()
                .next()
                .map(String::from)
                .unwrap_or_default();
        }
    }
    "_".into()
}

fn replace_number_token(token: &str, value: i64) -> String {
    let inner = token.trim_matches(['{', '}']);
    match inner.split_once(':') {
        Some((_, zeros)) => format!("{value:0width$}", width = zeros.len()),
        None => value.to_string(),
    }
}

/// The tracks of a file, with their release's media.
struct NamingTrack {
    title: String,
    absolute_track_number: i64,
    medium_number: i64,
    album_release_id: i64,
    artist_name: Option<String>,
    artist_foreign_id: Option<String>,
}

fn track_titles(tracks: &[NamingTrack]) -> Vec<String> {
    let trim = |t: &str| t.trim_end_matches([' ', '.', '?']).to_string();
    if tracks.len() == 1 {
        return vec![trim(&tracks[0].title)];
    }
    let mut titles: Vec<String> = Vec::new();
    for t in tracks {
        let cleaned = multi_part_re().replace(&trim(&t.title), "").trim().to_string();
        if !titles.contains(&cleaned) {
            titles.push(cleaned);
        }
    }
    if titles.iter().all(|t| t.trim().is_empty()) {
        titles.clear();
        for t in tracks {
            let plain = trim(&t.title);
            if !titles.contains(&plain) {
                titles.push(plain);
            }
        }
    }
    titles
}

/// The tracks a file is named after: those of the file already in the
/// library (`GetTracksByFileId`, as a rename asks), or those an import
/// matched it to (`LocalTrack.Tracks`), since a file not yet inserted has
/// no id of its own.
#[derive(Debug, Clone, Copy)]
pub enum NamedTracks<'a> {
    OfFile,
    Ids(&'a [i64]),
}

/// `BuildTrackFileName` with renaming on.
pub fn track_file_name(
    conn: &Connection,
    naming: &NamingConfig,
    artist: &Artist,
    file: &TrackFile,
    tracks: NamedTracks<'_>,
    extension: &str,
    max_path: i64,
) -> anyhow::Result<String> {
    if naming.standard_track_format.trim().is_empty() || naming.multi_disc_track_format.trim().is_empty() {
        anyhow::bail!("Standard and Multi track formats cannot be empty");
    }
    let album = store::get_album(conn, file.album_id)?;
    let mut tracks: Vec<NamingTrack> = {
        const COLUMNS: &str = "SELECT t.title, t.absolute_track_number, t.medium_number, t.album_release_id, m.name, m.foreign_artist_id
               FROM tracks t LEFT JOIN artist_metadata m ON m.id = t.artist_metadata_id";
        let row = |r: &crate::sql::Row<'_>| {
            Ok(NamingTrack {
                title: r.get::<_, Option<String>>(0)?.unwrap_or_default(),
                absolute_track_number: r.get(1)?,
                medium_number: r.get(2)?,
                album_release_id: r.get(3)?,
                artist_name: r.get(4)?,
                artist_foreign_id: r.get(5)?,
            })
        };
        match tracks {
            // A file without an id has no tracks yet: `track_file_id = 0`
            // is every track without a file.
            NamedTracks::OfFile if file.id <= 0 => Vec::new(),
            NamedTracks::OfFile => conn
                .prepare_cached(&format!("{COLUMNS} WHERE t.track_file_id = ?1 ORDER BY t.id"))?
                .query_map([file.id], row)?
                .collect::<Result<_, _>>()?,
            NamedTracks::Ids([]) => Vec::new(),
            NamedTracks::Ids(ids) => {
                let marks = vec!["?"; ids.len()].join(", ");
                conn.prepare(&format!("{COLUMNS} WHERE t.id IN ({marks}) ORDER BY t.id"))?
                    .query_map(crate::sql::params_from_iter(ids.iter()), row)?
                    .collect::<Result<_, _>>()?
            }
        }
    };
    if tracks.is_empty() {
        return Ok(format!(
            "{}{extension}",
            super::import::rename::original_title(file)
        ));
    }
    tracks.sort_by_key(|t| (t.album_release_id, t.absolute_track_number));
    let release = store::get_release(conn, tracks[0].album_release_id)?;
    let media: Vec<serde_json::Value> = release
        .as_ref()
        .and_then(|r| r.media.as_array().cloned())
        .unwrap_or_default();
    let pattern = if media.len() > 1 {
        &naming.multi_disc_track_format
    } else {
        &naming.standard_track_format
    };
    let medium = media
        .iter()
        .find(|m| m["number"].as_i64() == Some(tracks[0].medium_number));
    let quality_id = crate::music::decision::quality_of(&file.quality);
    let quality_title = crate::store::catalog::list_quality_definitions(conn)?
        .into_iter()
        .find(|d| d.quality_id == quality_id.quality_id)
        .map(|d| d.title)
        .unwrap_or_else(|| {
            crate::music::quality::by_id(quality_id.quality_id)
                .name
                .to_string()
        });
    let quality_proper = if quality_id.version > 1 {
        if quality_id.is_repack {
            "Repack"
        } else {
            "Proper"
        }
    } else {
        ""
    };
    let clean = |t: &str| clean_file_name(t, naming);
    let mut components: Vec<String> = Vec::new();
    let parts: Vec<&str> = pattern.split(['\\', '/']).filter(|p| !p.is_empty()).collect();
    for (i, part) in parts.iter().enumerate() {
        let mut component = track_re()
            .replace_all(part, |c: &fancy_regex::Captures<str>| {
                replace_number_token(&c["track"], tracks[0].absolute_track_number)
            })
            .into_owned();
        component = medium_re()
            .replace_all(&component, |c: &fancy_regex::Captures<str>| {
                replace_number_token(&c["medium"], tracks[0].medium_number)
            })
            .into_owned();
        let mut h = Handlers::new();
        let name = artist.metadata.name.clone();
        let n = name.clone();
        h.set("{Artist Name}", move |m: &TokenMatch| {
            Some(truncate(&n, m.custom_format.as_deref()))
        });
        let n = name.clone();
        h.set("{Artist CleanName}", move |m: &TokenMatch| {
            Some(truncate(&clean_title(&n), m.custom_format.as_deref()))
        });
        let n = name.clone();
        h.set("{Artist NameThe}", move |m: &TokenMatch| {
            Some(truncate(&title_the(&n), m.custom_format.as_deref()))
        });
        let n = name.clone();
        h.set("{Artist CleanNameThe}", move |m: &TokenMatch| {
            Some(truncate(&clean_title_the(&n), m.custom_format.as_deref()))
        });
        h.value(
            "{Artist Genre}",
            artist
                .metadata
                .genres
                .get(0)
                .and_then(|g| g.as_str())
                .unwrap_or("")
                .to_string(),
        );
        h.value(
            "{Artist NameFirstCharacter}",
            title_first_character(&title_the(&name)),
        );
        h.value("{Artist MbId}", artist.metadata.foreign_artist_id.clone());
        if let Some(d) = &artist.metadata.disambiguation {
            h.value("{Artist Disambiguation}", d.clone());
        }
        if let Some(album) = &album {
            let t = album.title.clone();
            h.set("{Album Title}", move |m: &TokenMatch| {
                Some(truncate(&t, m.custom_format.as_deref()))
            });
            let t = album.title.clone();
            h.set("{Album CleanTitle}", move |m: &TokenMatch| {
                Some(truncate(&clean_title(&t), m.custom_format.as_deref()))
            });
            let t = album.title.clone();
            h.set("{Album TitleThe}", move |m: &TokenMatch| {
                Some(truncate(&title_the(&t), m.custom_format.as_deref()))
            });
            let t = album.title.clone();
            h.set("{Album CleanTitleThe}", move |m: &TokenMatch| {
                Some(truncate(&clean_title_the(&t), m.custom_format.as_deref()))
            });
            h.value("{Album Type}", album.album_type.clone());
            h.value(
                "{Album Genre}",
                album
                    .genres
                    .get(0)
                    .and_then(|g| g.as_str())
                    .unwrap_or("")
                    .to_string(),
            );
            h.value("{Album MbId}", album.foreign_album_id.clone());
            if let Some(d) = &album.disambiguation {
                h.value("{Album Disambiguation}", d.clone());
            }
            h.value(
                "{Release Year}",
                super::import::library::date_of(album.release_date.as_deref())
                    .map(|d| chrono::Datelike::year(&d).to_string())
                    .unwrap_or_else(|| "Unknown".into()),
            );
        }
        if let Some(m) = medium {
            h.value("{Medium Name}", m["name"].as_str().unwrap_or("").to_string());
            h.value("{Medium Format}", m["format"].as_str().unwrap_or("").to_string());
        }
        let track_artist = tracks[0]
            .artist_name
            .clone()
            .map(|n| (n, tracks[0].artist_foreign_id.clone().unwrap_or_default()))
            .unwrap_or_else(|| (name.clone(), artist.metadata.foreign_artist_id.clone()));
        let n = track_artist.0.clone();
        h.set("{Track ArtistName}", move |m: &TokenMatch| {
            Some(truncate(&n, m.custom_format.as_deref()))
        });
        let n = track_artist.0.clone();
        h.set("{Track ArtistCleanName}", move |m: &TokenMatch| {
            Some(truncate(&clean_title(&n), m.custom_format.as_deref()))
        });
        let n = track_artist.0.clone();
        h.set("{Track ArtistNameThe}", move |m: &TokenMatch| {
            Some(truncate(&title_the(&n), m.custom_format.as_deref()))
        });
        let n = track_artist.0.clone();
        h.set("{Track ArtistCleanNameThe}", move |m: &TokenMatch| {
            Some(truncate(&clean_title_the(&n), m.custom_format.as_deref()))
        });
        h.value("{Track ArtistMbId}", track_artist.1.clone());
        h.set("{Track Title}", |_: &TokenMatch| None);
        h.set("{Track CleanTitle}", |_: &TokenMatch| None);
        let original = super::import::rename::original_title(file);
        h.value("{Original Title}", original);
        h.value(
            "{Original Filename}",
            crate::mediafiles::file_stem(&file.path).to_string(),
        );
        let group = file.release_group.clone().filter(|g| !g.trim().is_empty());
        h.set("{Release Group}", move |m: &TokenMatch| {
            Some(match &group {
                Some(g) => truncate(g, m.custom_format.as_deref()),
                None => m.default_value("Lidarr"),
            })
        });
        h.value("{Quality Full}", quality_title.clone());
        h.value("{Quality Title}", quality_title.clone());
        h.value("{Quality Proper}", quality_proper.to_string());
        if file.media_info.is_object() {
            let mi = &file.media_info;
            h.value(
                "{MediaInfo AudioCodec}",
                crate::music::quality::format_audio_codec(mi["audioFormat"].as_str().unwrap_or(""))
                    .to_string(),
            );
            let channels = mi["audioChannels"].as_i64().unwrap_or(0);
            h.value(
                "{MediaInfo AudioChannels}",
                if channels > 0 {
                    format!("{channels}.0")
                } else {
                    String::new()
                },
            );
            h.value(
                "{MediaInfo AudioBitRate}",
                format!("{} kbps", mi["audioBitrate"].as_i64().unwrap_or(0)),
            );
            let bits = mi["audioBits"].as_i64().unwrap_or(0);
            h.value(
                "{MediaInfo AudioBitsPerSample}",
                if bits == 0 {
                    String::new()
                } else {
                    format!("{bits}bit")
                },
            );
            let rate = mi["audioSampleRate"].as_i64().unwrap_or(0);
            let tenths = (rate * 10 + 500) / 1000;
            h.value(
                "{MediaInfo AudioSampleRate}",
                if tenths % 10 == 0 {
                    format!("{}kHz", tenths / 10)
                } else {
                    format!("{}.{}kHz", tenths / 10, tenths % 10)
                },
            );
        }
        h.value("{Custom Formats}", String::new());
        h.value("{Custom Format}", String::new());
        let mut segment = replace_tokens_by(&component, &h, &clean, true).trim().to_string();
        let mut max_segment = MAX_FILE_NAME_LENGTH.min(max_path);
        if i == parts.len() - 1 {
            max_segment -= extension.len() as i64;
        }
        // `GetLengthWithoutTrackTitle`.
        let without_title = {
            let mut e = Handlers::new();
            e.value("{Track Title}", String::new());
            e.value("{Track CleanTitle}", String::new());
            e.value("{ellipsis}", "...".into());
            replace_tokens_by(&segment, &e, &clean, false).len() as i64
        };
        let max_title = max_segment - without_title;
        let titles = track_titles(&tracks);
        let t = titles.clone();
        h.set("{Track Title}", move |m: &TokenMatch| {
            Some(crate::naming::episode_title(
                &t,
                "+",
                max_title,
                m.custom_format.as_deref(),
            ))
        });
        let cleaned: Vec<String> = titles.iter().map(|t| clean_title(t)).collect();
        h.set("{Track CleanTitle}", move |m: &TokenMatch| {
            Some(crate::naming::episode_title(
                &cleaned,
                "and",
                max_title,
                m.custom_format.as_deref(),
            ))
        });
        segment = replace_tokens_by(&segment, &h, &clean, false).trim().to_string();
        segment = cleanup_re()
            .replace_all(&segment, |c: &fancy_regex::Captures<str>| {
                c[0].chars().next().map(String::from).unwrap_or_default()
            })
            .into_owned();
        segment = trim_separators_re().replace_all(&segment, "").into_owned();
        segment = segment.replace("{ellipsis}", "...");
        segment = reserved_device_re()
            .replace_all(&segment, |c: &fancy_regex::Captures<str>| c[0].replace('.', "_"))
            .into_owned();
        if !segment.trim().is_empty() {
            components.push(segment);
        }
    }
    Ok(format!("{}{extension}", components.join("/")))
}

/// `GetArtistFolder`: the artist folder format with the artist's tokens,
/// each component cleaned as a folder name.
pub fn artist_folder(
    name: &str,
    genre: Option<&str>,
    foreign_artist_id: &str,
    disambiguation: Option<&str>,
    naming: &NamingConfig,
) -> String {
    let clean = |t: &str| clean_file_name(t, naming);
    let mut h = Handlers::new();
    let n = name.to_string();
    h.set("{Artist Name}", move |m: &TokenMatch| {
        Some(truncate(&n, m.custom_format.as_deref()))
    });
    let n = name.to_string();
    h.set("{Artist CleanName}", move |m: &TokenMatch| {
        Some(truncate(&clean_title(&n), m.custom_format.as_deref()))
    });
    let n = name.to_string();
    h.set("{Artist NameThe}", move |m: &TokenMatch| {
        Some(truncate(&title_the(&n), m.custom_format.as_deref()))
    });
    let n = name.to_string();
    h.set("{Artist CleanNameThe}", move |m: &TokenMatch| {
        Some(truncate(&clean_title_the(&n), m.custom_format.as_deref()))
    });
    h.value("{Artist Genre}", genre.unwrap_or("").to_string());
    h.value(
        "{Artist NameFirstCharacter}",
        title_first_character(&title_the(name)),
    );
    h.value("{Artist MbId}", foreign_artist_id.to_string());
    if let Some(d) = disambiguation {
        h.value("{Artist Disambiguation}", d.to_string());
    }
    let mut components = Vec::new();
    for part in naming
        .artist_folder_format
        .split(['\\', '/'])
        .filter(|p| !p.is_empty())
    {
        let mut component = replace_tokens_by(part, &h, &clean, false);
        component = cleanup_re()
            .replace_all(&component, |c: &fancy_regex::Captures<str>| {
                c[0].chars().next().map(String::from).unwrap_or_default()
            })
            .into_owned();
        component = component.trim_matches([' ', '.']).to_string();
        component = reserved_device_re()
            .replace_all(&component, |c: &fancy_regex::Captures<str>| {
                c[0].replace('.', "_")
            })
            .into_owned();
        component = component.replace("{ellipsis}", "...");
        if !component.trim().is_empty() {
            components.push(component);
        }
    }
    components.join("/")
}

/// What `config/naming/examples` answers (`FileNameSampleService` and
/// `NamingConfigController.GetExamples`): the standard and multi-disc
/// samples (`ValidateTrackFilename` of the pin refuses none), and the
/// artist folder's, `None` when there is no folder format.
pub struct NamingExamples {
    pub single_track: Option<String>,
    pub multi_disc_track: Option<String>,
    pub artist_folder: Option<String>,
}

/// The samples of the pin's `FileNameSampleService`, released `today`.
pub fn naming_examples(naming: &NamingConfig, today: chrono::NaiveDate) -> anyhow::Result<NamingExamples> {
    let single = sample_track_name(naming, today, false)?;
    let multi = sample_track_name(naming, today, true)?;
    let artist_folder = (!naming.artist_folder_format.trim().is_empty()).then(|| {
        artist_folder(
            "The Artist Name",
            Some("Pop"),
            "db92a151-1ac2-438b-bc43-b82e149ddd50",
            Some("US Rock Band"),
            naming,
        )
    });
    Ok(NamingExamples {
        single_track: Some(single),
        multi_disc_track: Some(multi),
        artist_folder,
    })
}

fn sample_track_name(naming: &NamingConfig, today: chrono::NaiveDate, multi: bool) -> anyhow::Result<String> {
    if !naming.rename_tracks {
        return Ok("Artist.Name.Album.Name.TrackNum.Track.Title.MP3256".into());
    }
    let mut conn = Connection::open_in_memory()?;
    crate::db::migrate(
        conn.as_sqlite_mut().expect("in-memory SQLite"),
        crate::Personality::Lidarr,
    )?;
    let media = if multi {
        serde_json::json!([
            {"number": 1, "name": "First Years", "format": "CD"},
            {"number": 2, "name": "Second Best", "format": "CD"}
        ])
    } else {
        serde_json::json!([{"number": 1, "name": "First Years", "format": "CD"}])
    };
    conn.execute(
        "INSERT INTO artist_metadata (id, foreign_artist_id, name, disambiguation, genres)
         VALUES (1, 'db92a151-1ac2-438b-bc43-b82e149ddd50', 'The Artist Name', 'US Rock Band', '[\"Pop\"]')",
        [],
    )?;
    conn.execute(
        "INSERT INTO artists (id, artist_metadata_id, clean_name, path) VALUES (1, 1, 'theartistname', '/music/a')",
        [],
    )?;
    conn.execute(
        "INSERT INTO albums (id, foreign_album_id, artist_metadata_id, title, clean_title, album_type, release_date,
                             disambiguation, genres)
         VALUES (1, '082c6aff-a7cc-36e0-a960-35a578ecd937', 1, 'The Album Title', 'thealbumtitle', 'Album', ?1,
                 'The Best Album', '[\"Rock\"]')",
        [format!("{}T00:00:00Z", today.format("%Y-%m-%d"))],
    )?;
    conn.execute(
        "INSERT INTO album_releases (id, foreign_release_id, album_id, title, status, media, monitored)
         VALUES (1, 'r', 1, 'The Album Title', 'Official', ?1, 1)",
        [media.to_string()],
    )?;
    conn.execute(
        "INSERT INTO track_files (id, album_id, path, quality, scene_name, release_group, media_info, date_added, modified)
         VALUES (1, 1, '/music/Artist.Name.Album.Name.TrackNum.Track.Title.MP3256.mp3', ?1,
                 'Artist.Name.Album.Name.TrackNum.Track.Title.MP3256', 'RlsGrp', ?2, '2020-01-01', '2020-01-01')",
        [
            serde_json::json!({"quality": 3, "revision": {"version": 2, "real": 0, "isRepack": false}}).to_string(),
            serde_json::json!({"audioFormat": "Flac Audio", "audioChannels": 2, "audioBitrate": 875,
                               "audioBits": 24, "audioSampleRate": 44100})
            .to_string(),
        ],
    )?;
    conn.execute(
        "INSERT INTO tracks (id, foreign_track_id, foreign_recording_id, album_release_id, artist_metadata_id,
                             title, track_file_id, medium_number, absolute_track_number)
         VALUES (1, 't', 't', 1, 1, 'Track Title (1)', 1, 1, 3)",
        [],
    )?;
    crate::music::defaults::ensure(&conn)?;
    let artist = store::get_artist(&conn, 1)?.ok_or_else(|| anyhow::anyhow!("the sample artist"))?;
    let file = store::track_files_where(&conn, "WHERE f.id = ?1", [1])?.remove(0);
    // `NamingFormatException` gives an empty sample.
    Ok(track_file_name(
        &conn,
        naming,
        &artist,
        &file,
        NamedTracks::OfFile,
        "",
        MAX_FILE_PATH_LENGTH,
    )
    .unwrap_or_default())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn titles_are_cleaned_as_lidarr_cleans_them() {
        assert_eq!(clean_title("Rock & Roll: Part 1"), "Rock and Roll Part 1");
        assert_eq!(title_the("The Glove"), "Glove, The");
        assert_eq!(clean_title_the("The Glove (Live)"), "Glove, The Live");
        assert_eq!(replace_number_token("{track:00}", 3), "03");
        assert_eq!(replace_number_token("{medium}", 2), "2");
    }

    #[test]
    fn a_long_title_is_cut_with_an_ellipsis() {
        let titles = vec!["A very long title indeed".to_string()];
        assert_eq!(
            crate::naming::episode_title(&titles, "+", 10, None),
            "A very{ellipsis}"
        );
    }

    /// An in-memory library: one artist, one album, one release with the
    /// given media numbers and names, its tracks (title, medium, number),
    /// all on one file of the given quality.
    struct Library {
        conn: Connection,
    }

    impl Library {
        fn new(
            artist: &str,
            album: &str,
            media: &[(i64, &str)],
            tracks: &[(&str, i64, i64)],
            quality: i64,
        ) -> Library {
            let mut conn = Connection::open_in_memory().unwrap();
            crate::db::migrate(
                conn.as_sqlite_mut().expect("in-memory SQLite"),
                crate::Personality::Lidarr,
            )
            .unwrap();
            let media: Vec<serde_json::Value> = media
                .iter()
                .map(|(n, name)| serde_json::json!({"number": n, "name": name, "format": "CD"}))
                .collect();
            conn.execute(
                "INSERT INTO artist_metadata (id, foreign_artist_id, name) VALUES (1, 'a', ?1)",
                [artist],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO artists (id, artist_metadata_id, clean_name, path) VALUES (1, 1, 'a', '/music/a')",
                [],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO albums (id, foreign_album_id, artist_metadata_id, title, clean_title, album_type, release_date)
                 VALUES (1, 'b', 1, ?1, 'b', 'Album', '2020-01-15T00:00:00Z')",
                [album],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO album_releases (id, foreign_release_id, album_id, title, status, media, monitored)
                 VALUES (1, 'r', 1, ?1, 'Official', ?2, 1)",
                rusqlite::params![album, serde_json::Value::Array(media).to_string()],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO track_files (id, album_id, path, quality, release_group, date_added, modified)
                 VALUES (1, 1, '/downloads/x.mp3', ?1, 'LidarrTest', '2020-01-01', '2020-01-01')",
                [serde_json::json!({"quality": quality, "revision": {"version": 1, "real": 0, "isRepack": false}}).to_string()],
            )
            .unwrap();
            for (i, (title, medium, number)) in tracks.iter().enumerate() {
                conn.execute(
                    "INSERT INTO tracks (id, foreign_track_id, foreign_recording_id, album_release_id, artist_metadata_id,
                                         title, track_file_id, medium_number, absolute_track_number)
                     VALUES (?1, ?2, ?2, 1, 1, ?3, 1, ?4, ?5)",
                    rusqlite::params![i as i64 + 1, format!("t{i}"), title, medium, number],
                )
                .unwrap();
            }
            Library { conn }
        }

        fn name(&self, naming: &NamingConfig, extension: &str) -> String {
            let artist = store::get_artist(&self.conn, 1).unwrap().unwrap();
            let file = store::track_files_where(&self.conn, "WHERE f.id = ?1", [1])
                .unwrap()
                .remove(0);
            track_file_name(
                &self.conn,
                naming,
                &artist,
                &file,
                NamedTracks::OfFile,
                extension,
                MAX_FILE_PATH_LENGTH,
            )
            .unwrap()
        }
    }

    fn renaming(standard: &str, multi: &str) -> NamingConfig {
        NamingConfig {
            rename_tracks: true,
            standard_track_format: standard.into(),
            multi_disc_track_format: multi.into(),
            ..NamingConfig::default()
        }
    }

    // `TruncatedTrackTitlesFixture` of the pin.
    const LONG_FORMAT: &str = "{Artist Name} - {Album Title} - {track:00} - {Track Title} [{Quality Title}]";
    const MP3_320: i64 = 4;
    const SEVEN: [&str; 7] = [
        "First Track Title 1",
        "Another Track Title",
        "Yet Another Track Title",
        "Yet Another Track Title Take 2",
        "Yet Another Track Title Take 3",
        "Yet Another Track Title Take 4",
        "A Really Really Really Really Long Track Title",
    ];

    fn truncated(artist: &str, titles: &[&str]) -> String {
        let tracks: Vec<(&str, i64, i64)> = titles
            .iter()
            .enumerate()
            .map(|(i, t)| (*t, 1, i as i64 + 1))
            .collect();
        let library = Library::new(artist, "Hail to the King", &[(14, "")], &tracks, MP3_320);
        let name = library.name(&renaming(LONG_FORMAT, LONG_FORMAT), "");
        assert!(name.len() <= 255, "{} bytes", name.len());
        name
    }

    #[test]
    fn should_truncate_with_extension() {
        let title = "This title has to be 197 characters in length, combined with the series title, quality and episode number it becomes 254ish and the extension puts it above the 255 limit and triggers the truncation";
        let library = Library::new(
            "The Fantastic Life of Mr. Sisko",
            "Hail to the King",
            &[(14, "")],
            &[(title, 1, 18)],
            6,
        );
        let name = library.name(&renaming(LONG_FORMAT, LONG_FORMAT), ".flac");
        assert!(name.len() <= 255);
        assert_eq!(name, "The Fantastic Life of Mr. Sisko - Hail to the King - 18 - This title has to be 197 characters in length, combined with the series title, quality and episode number it becomes 254ish and the extension puts it above the 255 limit and triggers... [FLAC].flac");
    }

    #[test]
    fn should_truncate_with_ellipsis_between_first_and_last_episode_titles() {
        assert_eq!(
            truncated("Avenged Sevenfold", &SEVEN),
            "Avenged Sevenfold - Hail to the King - 01 - First Track Title 1...A Really Really Really Really Long Track Title [MP3-320]"
        );
    }

    #[test]
    fn should_truncate_with_ellipsis_if_only_first_episode_title_fits() {
        let artist = "Lorem ipsum dolor sit amet, consectetur adipiscing elit Maecenas et magna sem Morbi vitae volutpat quam, id porta arcu Orci varius natoque penatibus et magnis dis parturient montes";
        assert_eq!(
            truncated(artist, &SEVEN),
            format!("{artist} - Hail to the King - 01 - First Track Title 1... [MP3-320]")
        );
    }

    #[test]
    fn should_truncate_first_episode_title_with_ellipsis_if_only_partially_fits() {
        let artist = "Lorem ipsum dolor sit amet, consectetur adipiscing elit Maecenas et magna sem Morbi vitae volutpat quam, id porta arcu Orci varius natoque penatibus et magnis dis parturient montes nascetur ridiculus musu Cras";
        assert_eq!(
            truncated(artist, &SEVEN[..1]),
            format!("{artist} - Hail to the King - 01 - First... [MP3-320]")
        );
    }

    #[test]
    fn should_truncate_titles_measuring_artist_title_bytes() {
        let artist = "Lor\u{e9}m ipsum dolor sit amet, consectetur adipiscing elit Maecenas et magna sem Morbi vitae volutpat quam, id porta arcu Orci varius natoque penatibus et magnis dis parturient montes nascetur ridiculus musu";
        assert_eq!(
            truncated(artist, &SEVEN[..1]),
            format!("{artist} - Hail to the King - 01 - First Trac... [MP3-320]")
        );
    }

    #[test]
    fn should_truncate_titles_measuring_episode_title_bytes() {
        let artist = "Lorem ipsum dolor sit amet, consectetur adipiscing elit Maecenas et magna sem Morbi vitae volutpat quam, id porta arcu Orci varius natoque penatibus et magnis dis parturient montes nascetur ridiculus musu";
        assert_eq!(
            truncated(artist, &["Episod\u{e9} Track Title"]),
            format!("{artist} - Hail to the King - 01 - Episod\u{e9} Tr... [MP3-320]")
        );
    }

    #[test]
    fn should_truncate_titles_measuring_episode_title_bytes_middle() {
        let artist = "Lorem ipsum dolor sit amet, consectetur adipiscing elit Maecenas et magna sem Morbi vitae volutpat quam, id porta arcu Orci varius natoque penatibus et magnis dis parturient montes nascetur ridiculus musu";
        assert_eq!(
            truncated(artist, &["Episode Track T\u{e9}tle"]),
            format!("{artist} - Hail to the King - 01 - Episode Tra... [MP3-320]")
        );
    }

    // `NestedFileNameBuilderFixture` of the pin.
    const MP3_256: i64 = 3;

    fn nested(standard: &str, multi: &str, two_media: bool) -> String {
        let media: &[(i64, &str)] = if two_media {
            &[(3, "Hybrid Theory"), (4, "Reanimation")]
        } else {
            &[(3, "Hybrid Theory")]
        };
        let library = Library::new(
            "Linkin Park",
            "Hybrid Theory",
            media,
            &[("City Sushi", 3, 6)],
            MP3_256,
        );
        library.name(&renaming(standard, multi), "")
    }

    #[test]
    fn should_build_nested_standard_track_filename_with_forward_slash() {
        let format =
            "{Album Title} {(Release Year)}/{Artist Name} - {track:00} [{Quality Title}] {[Quality Proper]}";
        assert_eq!(
            nested(format, format, false),
            "Hybrid Theory (2020)/Linkin Park - 06 [MP3-256]"
        );
    }

    #[test]
    fn should_build_nested_standard_track_filename_with_back_slash() {
        let format =
            "{Album Title} {(Release Year)}\\{Artist Name} - {track:00} [{Quality Title}] {[Quality Proper]}";
        assert_eq!(
            nested(format, format, false),
            "Hybrid Theory (2020)/Linkin Park - 06 [MP3-256]"
        );
    }

    #[test]
    fn should_build_nested_multi_track_filename_with_forward_slash() {
        let multi = "{Album Title} {(Release Year)}/CD {medium:00}/{Artist Name} - {track:00} [{Quality Title}] {[Quality Proper]}";
        assert_eq!(
            nested(LONG_FORMAT, multi, true),
            "Hybrid Theory (2020)/CD 03/Linkin Park - 06 [MP3-256]"
        );
    }

    #[test]
    fn should_build_nested_multi_track_filename_with_back_slash() {
        let multi = "{Album Title} {(Release Year)}\\CD {medium:00}\\{Artist Name} - {track:00} [{Quality Title}] {[Quality Proper]}";
        assert_eq!(
            nested(LONG_FORMAT, multi, true),
            "Hybrid Theory (2020)/CD 03/Linkin Park - 06 [MP3-256]"
        );
    }

    #[test]
    fn should_build_nested_multi_track_filename_with_medium_name() {
        let multi = "{Album Title} {(Release Year)}/CD {medium:00} - {Medium Name}/{Artist Name} - {track:00} [{Quality Title}] {[Quality Proper]}";
        assert_eq!(
            nested(LONG_FORMAT, multi, true),
            "Hybrid Theory (2020)/CD 03 - Hybrid Theory/Linkin Park - 06 [MP3-256]"
        );
    }
}
