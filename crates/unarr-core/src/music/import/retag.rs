//! Lidarr's `AudioTagService`: the retag preview
//! (`GetRetagPreviewsByArtist` and `ByAlbum`, `GetTrackMetadata`,
//! `AudioTag.Diff`), for each file the tags it has against those the
//! library would write, and the writing itself (`WriteTags`, the
//! `RetagFiles` and `RetagArtist` commands), for the formats
//! [`tags::write::supports`] names (decision 5).

use std::path::{Path, PathBuf};

use chrono::{Datelike, NaiveDate};
use rusqlite::Connection;
use serde_json::{json, Map, Value};

use super::library::date_of;
use crate::music::store;
use crate::music::tags::{self, AudioTag};

fn strings(v: &Value) -> Vec<String> {
    v.as_array()
        .map(|a| a.iter().filter_map(|x| x.as_str().map(String::from)).collect())
        .unwrap_or_default()
}

/// `GetTrackMetadata`: the tags the library gives a file of one track.
fn track_metadata(conn: &Connection, file_id: i64) -> anyhow::Result<Option<AudioTag>> {
    let tracks = store::tracks_where(conn, "WHERE t.track_file_id = ?1 ORDER BY t.id", [file_id])?;
    let Some(track) = tracks.first() else {
        return Ok(None);
    };
    let Some(release) = store::get_release(conn, track.album_release_id)? else {
        return Ok(None);
    };
    let Some(album) = store::get_album(conn, release.album_id)? else {
        return Ok(None);
    };
    let Some(album_artist) = store::get_metadata(conn, album.artist_metadata_id)? else {
        return Ok(None);
    };
    let Some(artist) = store::get_metadata(conn, track.artist_metadata_id)? else {
        return Ok(None);
    };
    let release_tracks = store::tracks_where(conn, "WHERE t.album_release_id = ?1", [release.id])?;
    let country = strings(&release.country)
        .into_iter()
        .next()
        .and_then(|c| crate::music::countries::find(&c))
        .map(|c| c.two_letter_code.to_string());
    let media = release.media.as_array().cloned().unwrap_or_default();
    let album_date = date_of(album.release_date.as_deref());
    let genres = strings(&album.genres);
    Ok(Some(AudioTag {
        title: track.title.clone(),
        performers: vec![artist.name.clone()],
        album_artists: vec![album_artist.name.clone()],
        track: track.absolute_track_number as u32,
        track_count: release_tracks
            .iter()
            .filter(|t| t.medium_number == track.medium_number)
            .count() as u32,
        album: Some(album.title.clone()),
        disc: track.medium_number as u32,
        disc_count: media.len() as u32,
        media: media
            .iter()
            .find(|m| m["number"].as_i64() == Some(track.medium_number))
            .and_then(|m| m["format"].as_str().map(String::from)),
        date: date_of(release.release_date.as_deref()),
        year: album_date.map_or(0, |d| d.year() as u32),
        original_release_date: album_date,
        original_year: album_date.map_or(0, |d| d.year() as u32),
        publisher: strings(&release.label).into_iter().next(),
        genres: if genres.is_empty() {
            strings(&artist.genres)
        } else {
            genres
        },
        mb_release_country: country,
        mb_release_status: Some(release.status.to_lowercase()),
        mb_release_type: Some(album.album_type.to_lowercase()),
        mb_release_id: Some(release.foreign_release_id.clone()),
        mb_artist_id: Some(artist.foreign_artist_id.clone()),
        mb_release_artist_id: Some(album_artist.foreign_artist_id.clone()),
        mb_release_group_id: Some(album.foreign_album_id.clone()),
        mb_track_id: Some(track.foreign_recording_id.clone()),
        mb_release_track_id: Some(track.foreign_track_id.clone()),
        mb_album_comment: album.disambiguation.clone(),
        is_valid: true,
        ..Default::default()
    }))
}

/// `WriteAudioTagsType`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Default)]
pub enum WriteAudioTags {
    #[default]
    No,
    NewFiles,
    AllFiles,
    Sync,
}

/// The settings tag writing reads, and where the album covers are.
#[derive(Debug, Clone, Default)]
pub struct TagSettings {
    pub write: WriteAudioTags,
    pub scrub: bool,
    pub embed_cover_art: bool,
    /// `MediaCover`, when covers are kept.
    pub covers: Option<PathBuf>,
    /// Root folder watching, told of each file before it is written.
    pub changes: crate::music::watch::ChangeReporter,
}

impl TagSettings {
    pub fn load(conn: &Connection, covers: Option<PathBuf>) -> anyhow::Result<TagSettings> {
        use crate::store::config::config;
        let write = match config(conn, "WriteAudioTags")?
            .unwrap_or_default()
            .to_ascii_lowercase()
            .as_str()
        {
            "newfiles" => WriteAudioTags::NewFiles,
            "allfiles" => WriteAudioTags::AllFiles,
            "sync" => WriteAudioTags::Sync,
            _ => WriteAudioTags::No,
        };
        let flag = |v: Option<String>, default: bool| v.map_or(default, |v| v.eq_ignore_ascii_case("true"));
        Ok(TagSettings {
            write,
            scrub: flag(config(conn, "ScrubAudioTags")?, false),
            embed_cover_art: flag(config(conn, "EmbedCoverArt")?, true),
            covers,
            changes: Default::default(),
        })
    }
}

/// `GetTrackMetadata`'s cover: the album's, when covers are embedded and
/// it is on disk.
fn cover_file(conn: &Connection, settings: &TagSettings, album_id: i64) -> anyhow::Result<Option<PathBuf>> {
    let Some(dir) = settings.covers.as_ref().filter(|_| settings.embed_cover_art) else {
        return Ok(None);
    };
    let Some(album) = store::get_album(conn, album_id)? else {
        return Ok(None);
    };
    let Some(cover) = album
        .images
        .as_array()
        .into_iter()
        .flatten()
        .find(|i| i["coverType"].as_str() == Some("cover"))
    else {
        return Ok(None);
    };
    let extension = cover["extension"]
        .as_str()
        .map(String::from)
        .or_else(|| {
            let url = cover["remoteUrl"].as_str().or(cover["url"].as_str())?;
            let path = url.split(['?', '#']).next()?;
            Path::new(path)
                .extension()
                .and_then(|e| e.to_str())
                .map(|e| format!(".{e}"))
        })
        .unwrap_or_default();
    let file = dir
        .join("Albums")
        .join(album_id.to_string())
        .join(format!("cover{extension}"));
    Ok(file.is_file().then_some(file))
}

fn date_text(d: Option<NaiveDate>) -> Option<String> {
    d.map(|d| d.format("%Y-%m-%d").to_string())
}

/// `AudioTag.Diff`: the fields that differ, in the original's order, with
/// their old and new values.
pub fn diff(old: &AudioTag, new: &AudioTag) -> Vec<(&'static str, Option<String>, Option<String>)> {
    let mut out = Vec::new();
    if !old.is_valid || !new.is_valid {
        return out;
    }
    let joined = |v: &[String]| (!v.is_empty()).then(|| v.join(" / "));
    if old.title != new.title {
        out.push(("Title", old.title.clone(), new.title.clone()));
    }
    if old.performers != new.performers {
        out.push(("Artist", joined(&old.performers), joined(&new.performers)));
    }
    if old.album != new.album {
        out.push(("Album", old.album.clone(), new.album.clone()));
    }
    if old.album_artists != new.album_artists {
        out.push((
            "Album Artist",
            joined(&old.album_artists),
            joined(&new.album_artists),
        ));
    }
    if old.track != new.track {
        out.push(("Track", Some(old.track.to_string()), Some(new.track.to_string())));
    }
    if old.track_count != new.track_count {
        out.push((
            "Track Count",
            Some(old.track_count.to_string()),
            Some(new.track_count.to_string()),
        ));
    }
    if old.disc != new.disc {
        out.push(("Disc", Some(old.disc.to_string()), Some(new.disc.to_string())));
    }
    if old.disc_count != new.disc_count {
        out.push((
            "Disc Count",
            Some(old.disc_count.to_string()),
            Some(new.disc_count.to_string()),
        ));
    }
    if old.media != new.media {
        out.push(("Media Format", old.media.clone(), new.media.clone()));
    }
    if old.date != new.date {
        out.push(("Date", date_text(old.date), date_text(new.date)));
    }
    if old.original_release_date != new.original_release_date {
        // ID3v2.3 keeps only the year of the original date.
        match old.original_release_date {
            Some(d) if d.month() == 1 && d.day() == 1 => {
                let new_year = new.original_release_date.map(|n| n.year());
                if Some(d.year()) != new_year {
                    out.push((
                        "Original Year",
                        Some(d.year().to_string()),
                        new_year.map(|y| y.to_string()),
                    ));
                }
            }
            _ => out.push((
                "Original Release Date",
                date_text(old.original_release_date),
                date_text(new.original_release_date),
            )),
        }
    }
    if old.publisher != new.publisher {
        out.push(("Label", old.publisher.clone(), new.publisher.clone()));
    }
    if old.genres != new.genres {
        out.push((
            "Genres",
            Some(old.genres.join(" / ")),
            Some(new.genres.join(" / ")),
        ));
    }
    if old.image_size != new.image_size {
        out.push((
            "Image Size",
            Some(old.image_size.to_string()),
            Some(new.image_size.to_string()),
        ));
    }
    out
}

/// A file the retag preview reads: its tracks, the tags the library gives
/// it, its artist.
pub struct RetagFile {
    file: store::TrackFile,
    tracks: Vec<store::Track>,
    tags: AudioTag,
    cover: Option<PathBuf>,
    artist_id: i64,
}

/// What the previews of an album's files, or of an artist's, need from the
/// database, in `RetagTrackResource`'s order. `None` when neither is asked
/// for. The files themselves are read by [`previews`], off the database.
pub fn load(
    conn: &Connection,
    artist_id: i64,
    album_id: Option<i64>,
    settings: &TagSettings,
) -> anyhow::Result<Option<Vec<RetagFile>>> {
    let files = match album_id {
        Some(id) => store::track_files_where(conn, "WHERE f.album_id = ?1 ORDER BY f.id", [id])?,
        None => match store::get_artist(conn, artist_id)? {
            Some(a) => store::track_files_where(
                conn,
                "JOIN albums b ON b.id = f.album_id WHERE b.artist_metadata_id = ?1 ORDER BY f.id",
                [a.metadata.id],
            )?,
            None => Vec::new(),
        },
    };
    // Each file with its album's title and its first track.
    let mut keyed = Vec::with_capacity(files.len());
    for f in files {
        let tracks = store::tracks_where(conn, "WHERE t.track_file_id = ?1 ORDER BY t.id", [f.id])?;
        let title = store::get_album(conn, f.album_id)?
            .map(|a| a.title)
            .unwrap_or_default();
        keyed.push((f, tracks, title));
    }
    keyed.sort_by(|a, b| {
        let first = |t: &[store::Track]| t.first().map(|t| (t.medium_number, t.absolute_track_number));
        a.2.cmp(&b.2).then(first(&a.1).cmp(&first(&b.1)))
    });
    let mut out = Vec::new();
    for (f, tracks, _) in keyed {
        if tracks.is_empty() {
            tracing::warn!("File {} is not linked to any tracks", f.path);
            continue;
        }
        if tracks.len() > 1 {
            tracing::debug!("File {} is linked to multiple tracks. Not writing tags.", f.path);
            continue;
        }
        let Some(tags) = track_metadata(conn, f.id)? else {
            continue;
        };
        let artist_id = store::get_album(conn, f.album_id)?.map_or(0, |a| a.artist_id);
        let cover = cover_file(conn, settings, f.album_id)?;
        out.push(RetagFile {
            file: f,
            tracks,
            tags,
            cover,
            artist_id,
        });
    }
    Ok(Some(out))
}

/// The previews of [`load`]'s files as `RetagTrackResource` writes them:
/// each file's tags read from disk and diffed against the library's.
pub fn previews(files: Vec<RetagFile>, scrub: bool) -> Vec<Value> {
    let mut out = Vec::new();
    for RetagFile {
        file: f,
        tracks,
        tags: mut new,
        cover,
        artist_id: artist,
    } in files
    {
        let old = tags::read(Path::new(&f.path));
        set_image_size(&mut new, &old, cover.as_deref(), scrub);
        let changes = diff(&old, &new);
        if changes.is_empty() {
            continue;
        }
        out.push(json!({
            "artistId": artist,
            "albumId": f.album_id,
            "trackNumbers": tracks.iter().map(|t| t.absolute_track_number).collect::<Vec<_>>(),
            "trackFileId": f.id,
            "path": f.path,
            "changes": changes
                .into_iter()
                .map(|(field, old, new)| {
                    let mut m = Map::new();
                    m.insert("field".into(), json!(field));
                    if let Some(o) = old {
                        m.insert("oldValue".into(), json!(o));
                    }
                    if let Some(n) = new {
                        m.insert("newValue".into(), json!(n));
                    }
                    Value::Object(m)
                })
                .collect::<Vec<_>>(),
        }));
    }
    out
}

/// The new tags' image: the cover's size, or, with none and no scrubbing,
/// the file's own ("We don't overwrite image when new image is null").
fn set_image_size(new: &mut AudioTag, old: &AudioTag, cover: Option<&Path>, scrub: bool) {
    match cover.and_then(|c| std::fs::metadata(c).ok()) {
        Some(meta) => new.image_size = meta.len() as i64,
        None if !scrub => new.image_size = old.image_size,
        None => new.image_size = 0,
    }
}

/// A file re-tagged: what `TrackFileRetaggedEvent` carries.
#[derive(Debug, Clone)]
pub struct Retagged {
    pub artist_id: i64,
    pub track_file_id: i64,
    pub path: String,
    pub size: i64,
    pub modified: String,
    pub scrubbed: bool,
    pub changes: Vec<(&'static str, Option<String>, Option<String>)>,
}

/// `AudioTagService.WriteTags`: the library's tags written to a file when
/// the settings ask for it (always when `force`), if they differ from what
/// it has; the file's size and time then stored. `None` when nothing was
/// written. A format Unarr does not write yet is left as it is.
pub fn write_tags(
    db: &crate::db::Db,
    settings: &TagSettings,
    file_id: i64,
    new_download: bool,
    force: bool,
) -> anyhow::Result<Option<Retagged>> {
    if !force
        && (settings.write == WriteAudioTags::No
            || (settings.write == WriteAudioTags::NewFiles && !new_download))
    {
        return Ok(None);
    }
    let settings_for_db = settings.clone();
    let loaded = db.call_blocking(move |conn| {
        let Some(file) = store::track_files_where(conn, "WHERE f.id = ?1", [file_id])?.pop() else {
            return Ok(None);
        };
        let tracks = store::tracks_where(conn, "WHERE t.track_file_id = ?1", [file_id])?;
        if tracks.len() != 1 {
            if tracks.len() > 1 {
                tracing::debug!(
                    "File {} is linked to multiple tracks. Not writing tags.",
                    file.path
                );
            }
            return Ok(None);
        }
        let Some(tags) = track_metadata(conn, file_id)? else {
            anyhow::bail!("Unable to write tags: Track information is missing from the database");
        };
        let cover = cover_file(conn, &settings_for_db, file.album_id)?;
        let artist_id = store::get_album(conn, file.album_id)?.map_or(0, |a| a.artist_id);
        Ok(Some((file, tags, cover, artist_id)))
    })?;
    let Some((file, mut new, cover, artist_id)) = loaded else {
        return Ok(None);
    };
    let path = PathBuf::from(&file.path);
    if !tags::write::supports(&path) {
        tracing::info!(
            "Not writing tags for {}: Unarr does not write this format yet",
            file.path
        );
        return Ok(None);
    }
    let old = tags::read(&path);
    set_image_size(&mut new, &old, cover.as_deref(), settings.scrub);
    let changes = diff(&old, &new);
    if changes.is_empty() {
        tracing::debug!("No tags update for {} due to no difference", file.path);
        return Ok(None);
    }
    if settings.scrub {
        tracing::debug!("Scrubbing tags for {}", file.path);
    }
    tracing::debug!("Writing tags for {}", file.path);
    settings.changes.report(&[&file.path]);
    if let Err(e) = tags::write::write(&path, &new, cover.as_deref(), settings.scrub) {
        tracing::warn!(error = %e, "Tag writing failed for {}", file.path);
        return Ok(None);
    }
    // `UpdateTrackfileSizeAndModified`.
    let meta = std::fs::symlink_metadata(&path)?;
    let size = meta.len() as i64;
    let modified = meta
        .modified()
        .map(|t| crate::time::format_utc_precise(chrono::DateTime::<chrono::Utc>::from(t)))
        .unwrap_or_default();
    let stored = modified.clone();
    db.call_blocking(move |conn| {
        conn.execute(
            "UPDATE track_files SET size = ?1, modified = ?2 WHERE id = ?3",
            rusqlite::params![size, stored, file_id],
        )?;
        Ok(())
    })?;
    Ok(Some(Retagged {
        artist_id,
        track_file_id: file_id,
        path: file.path,
        size,
        modified,
        scrubbed: settings.scrub,
        changes,
    }))
}
