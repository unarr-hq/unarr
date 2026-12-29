//! Lidarr's `AudioTag` read side: the fields and audio properties TagLibSharp
//! (Lidarr's fork, 2.2) gives for the formats the maintainer's library has,
//! MP3, FLAC, WMA, WavPack and M4A (docs/phase-6-lidarr.md, 6c point 1,
//! decision 3). Each container is read by a reader of Unarr's own, ported
//! from TagLibSharp's classes; what the original does with the result, the
//! quality, the media info and the `ParsedTrackInfo`, is `AudioTag.Read`.
//! A file of another format, or one a reader refuses, is what the original
//! makes of a file TagLib throws on: no tags, the quality from the path.

pub mod ape;
pub mod asf;
pub mod flac;
pub mod genres;
pub mod id3v1;
pub mod id3v2;
pub mod mp4;
pub mod mpeg;
pub mod source;
pub mod wavpack;
pub mod write;
mod write_id3;
pub mod xiph;

use std::path::Path;

use chrono::{Datelike, NaiveDate};
use serde_json::{json, Value};

use super::parser::clean_track_title;
use super::parser::quality::{parse_quality, ParsedAudioQuality};

/// 100-nanosecond ticks, as .NET's `TimeSpan` counts.
pub type Ticks = i64;
pub const TICKS_PER_SECOND: i64 = 10_000_000;

/// `TimeSpan.FromSeconds(double)` on .NET 8: the ticks, truncated.
pub fn ticks_from_seconds(seconds: f64) -> Ticks {
    if !seconds.is_finite() {
        return 0;
    }
    (seconds * TICKS_PER_SECOND as f64) as i64
}

/// `TimeSpan.TotalSeconds`.
pub fn total_seconds(t: Ticks) -> f64 {
    t as f64 / TICKS_PER_SECOND as f64
}

/// `TimeSpan.ToString()`: `[-][d.]hh:mm:ss[.fffffff]`.
pub fn format_ticks(t: Ticks) -> String {
    let neg = t < 0;
    let t = t.unsigned_abs();
    let frac = t % TICKS_PER_SECOND as u64;
    let secs = t / TICKS_PER_SECOND as u64;
    let (d, h, m, s) = (secs / 86400, secs / 3600 % 24, secs / 60 % 60, secs % 60);
    let mut out = String::new();
    if neg {
        out.push('-');
    }
    if d > 0 {
        out.push_str(&format!("{d}."));
    }
    out.push_str(&format!("{h:02}:{m:02}:{s:02}"));
    if frac > 0 {
        out.push_str(&format!(".{frac:07}"));
    }
    out
}

/// `TagTypes`, the kinds of tag a file has on disk.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct TagTypes(u32);

impl TagTypes {
    pub const XIPH: TagTypes = TagTypes(1);
    pub const ID3V1: TagTypes = TagTypes(2);
    pub const ID3V2: TagTypes = TagTypes(4);
    pub const APE: TagTypes = TagTypes(8);
    pub const APPLE: TagTypes = TagTypes(16);
    pub const ASF: TagTypes = TagTypes(32);
    pub const FLAC_METADATA: TagTypes = TagTypes(512);

    pub fn has(self, other: TagTypes) -> bool {
        self.0 & other.0 != 0
    }
    pub fn insert(&mut self, other: TagTypes) {
        self.0 |= other.0;
    }
}

/// The generic fields of `TagLib.Tag` that `AudioTag.Read` asks for, as one
/// tag answers them. A file's `Tag` combines its tags, the first that has a
/// field giving it (`CombinedTag`).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct TagFields {
    pub title: Option<String>,
    pub performers: Vec<String>,
    pub album_artists: Vec<String>,
    pub album: Option<String>,
    pub track: u32,
    pub track_count: u32,
    pub disc: u32,
    pub disc_count: u32,
    pub year: u32,
    pub publisher: Option<String>,
    pub genres: Vec<String>,
    /// The size of the first picture's data, when the tag has pictures.
    pub picture_sizes: Vec<usize>,
    pub mb_release_country: Option<String>,
    pub mb_release_status: Option<String>,
    pub mb_release_type: Option<String>,
    pub mb_release_id: Option<String>,
    pub mb_artist_id: Option<String>,
    pub mb_release_artist_id: Option<String>,
    pub mb_release_group_id: Option<String>,
    pub mb_track_id: Option<String>,
}

fn first_str(tags: &[TagFields], f: impl Fn(&TagFields) -> &Option<String>) -> Option<String> {
    tags.iter().find_map(|t| f(t).clone())
}

fn first_list(tags: &[TagFields], f: impl Fn(&TagFields) -> &Vec<String>) -> Vec<String> {
    tags.iter()
        .map(&f)
        .find(|v| !v.is_empty())
        .cloned()
        .unwrap_or_default()
}

fn first_num(tags: &[TagFields], f: impl Fn(&TagFields) -> u32) -> u32 {
    tags.iter().map(f).find(|v| *v != 0).unwrap_or(0)
}

fn sizes<'a>(texts: impl IntoIterator<Item = &'a Option<String>>) -> usize {
    texts.into_iter().flatten().map(String::len).sum()
}

impl TagFields {
    /// The bytes its texts take.
    fn text_size(&self) -> usize {
        let lists = [&self.performers, &self.album_artists, &self.genres];
        sizes([
            &self.title,
            &self.album,
            &self.publisher,
            &self.mb_release_country,
            &self.mb_release_status,
            &self.mb_release_type,
            &self.mb_release_id,
            &self.mb_artist_id,
            &self.mb_release_artist_id,
            &self.mb_release_group_id,
            &self.mb_track_id,
        ]) + lists
            .into_iter()
            .flatten()
            .map(|v| size_of::<String>() + v.len())
            .sum::<usize>()
    }

    /// `CombinedTag` over the tags in their order.
    pub fn combine(tags: &[TagFields]) -> TagFields {
        TagFields {
            title: first_str(tags, |t| &t.title),
            performers: first_list(tags, |t| &t.performers),
            album_artists: first_list(tags, |t| &t.album_artists),
            album: first_str(tags, |t| &t.album),
            track: first_num(tags, |t| t.track),
            track_count: first_num(tags, |t| t.track_count),
            disc: first_num(tags, |t| t.disc),
            disc_count: first_num(tags, |t| t.disc_count),
            year: first_num(tags, |t| t.year),
            publisher: first_str(tags, |t| &t.publisher),
            genres: first_list(tags, |t| &t.genres),
            picture_sizes: tags
                .iter()
                .map(|t| &t.picture_sizes)
                .find(|v| !v.is_empty())
                .cloned()
                .unwrap_or_default(),
            mb_release_country: first_str(tags, |t| &t.mb_release_country),
            mb_release_status: first_str(tags, |t| &t.mb_release_status),
            mb_release_type: first_str(tags, |t| &t.mb_release_type),
            mb_release_id: first_str(tags, |t| &t.mb_release_id),
            mb_artist_id: first_str(tags, |t| &t.mb_artist_id),
            mb_release_artist_id: first_str(tags, |t| &t.mb_release_artist_id),
            mb_release_group_id: first_str(tags, |t| &t.mb_release_group_id),
            mb_track_id: first_str(tags, |t| &t.mb_track_id),
        }
    }
}

/// What `AudioTag.Read` takes from the one tag of the kind it looks at
/// first (ID3v2, then Xiph, APE, ASF, Apple): the fields TagLib has no
/// generic property for.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Extras {
    pub media: Option<String>,
    pub date: Option<NaiveDate>,
    pub original_date: Option<NaiveDate>,
    /// `Some` when the branch reads the label itself (`LABEL`, `Label`,
    /// `WM/Publisher`), replacing the generic publisher.
    pub publisher: Option<Option<String>>,
    pub album_comment: Option<String>,
    pub release_track_id: Option<String>,
    /// Xiph's alternate mappings, used when the generic ones are blank.
    pub release_status: Option<String>,
    pub release_type: Option<String>,
}

impl Extras {
    fn text_size(&self) -> usize {
        sizes([
            &self.media,
            self.publisher.as_ref().unwrap_or(&None),
            &self.album_comment,
            &self.release_track_id,
            &self.release_status,
            &self.release_type,
        ])
    }
}

/// One audio codec's properties, as `IAudioCodec` gives them.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Codec {
    pub description: String,
    pub bitrate: i32,
    pub sample_rate: i32,
    pub channels: i32,
    /// `ILosslessAudioCodec.BitsPerSample`, 0 for a lossy codec.
    pub bits_per_sample: i32,
}

/// A container read: its tags in `CombinedTag` order, the kinds on disk,
/// the special fields, the codec and the duration (`File.Properties`).
#[derive(Debug, Clone, Default)]
pub struct ReadFile {
    pub tags: Vec<TagFields>,
    pub on_disk: TagTypes,
    pub extras: Extras,
    pub codec: Option<Codec>,
    pub duration: Ticks,
}

/// Why a reader gave up: TagLib's `CorruptFileException` and
/// `UnsupportedFormatException`, and the I/O errors.
#[derive(Debug, thiserror::Error)]
pub enum TagError {
    #[error("corrupt file: {0}")]
    Corrupt(String),
    #[error("unsupported format: {0}")]
    Unsupported(String),
    /// Over what [`Room`] gives one file. Not in the original.
    #[error("over the limit of {0}")]
    TooLarge(&'static str),
    #[error(transparent)]
    Io(#[from] std::io::Error),
}

pub type TagResult<T> = Result<T, TagError>;

pub(crate) fn corrupt<T>(why: impl Into<String>) -> TagResult<T> {
    Err(TagError::Corrupt(why.into()))
}

/// What the tags of one file may take of the memory, all together: far more
/// than any file a tagger writes, covers of tens of MB and the index of a
/// week-long audiobook included. Not in the original.
#[derive(Debug)]
pub(crate) struct Room {
    bytes: usize,
    text: usize,
    values: usize,
}

impl Default for Room {
    fn default() -> Room {
        Room {
            bytes: 96 << 20,
            text: 16 << 20,
            values: 1 << 16,
        }
    }
}

impl Room {
    fn take(left: &mut usize, n: usize, limit: &'static str) -> TagResult<()> {
        *left = left.checked_sub(n).ok_or(TagError::TooLarge(limit))?;
        Ok(())
    }

    /// Room for `n` bytes of a tag, asked before they are read.
    pub(crate) fn bytes(&mut self, n: u64) -> TagResult<usize> {
        let n = usize::try_from(n).unwrap_or(usize::MAX);
        Self::take(&mut self.bytes, n, "96 MiB of tags")?;
        Ok(n)
    }

    /// Room for `n` more values, frames, items or blocks.
    pub(crate) fn values(&mut self, n: usize) -> TagResult<()> {
        Self::take(&mut self.values, n, "65,536 values in the tags")
    }

    /// Room for a text in characters of `width` bytes, and for the values
    /// that `separators` split it into.
    pub(crate) fn text(&mut self, data: &[u8], width: usize, separators: &[u8]) -> TagResult<()> {
        Self::take(&mut self.text, data.len(), "16 MiB of text in the tags")?;
        let splits = data
            .chunks_exact(width)
            .filter(|c| separators.contains(&c.iter().fold(0, |all, b| all | b)))
            .count();
        self.values(1 + splits)
    }
}

/// The text a library scan keeps of each file, limited: a title, an artist
/// and the ids are a few hundred bytes. Not in the original.
fn kept(file: ReadFile) -> TagResult<ReadFile> {
    let size: usize = file.tags.iter().map(TagFields::text_size).sum::<usize>() + file.extras.text_size();
    if size > 64 << 10 {
        return Err(TagError::TooLarge("64 KiB in the fields read"));
    }
    Ok(file)
}

/// `AudioTag`: what Lidarr reads from a track file.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct AudioTag {
    pub title: Option<String>,
    pub performers: Vec<String>,
    pub album_artists: Vec<String>,
    pub track: u32,
    pub track_count: u32,
    pub album: Option<String>,
    pub disc: u32,
    pub disc_count: u32,
    pub media: Option<String>,
    pub date: Option<NaiveDate>,
    pub original_release_date: Option<NaiveDate>,
    pub year: u32,
    pub original_year: u32,
    pub publisher: Option<String>,
    pub duration: Ticks,
    pub genres: Vec<String>,
    pub image_size: i64,
    pub mb_release_country: Option<String>,
    pub mb_release_status: Option<String>,
    pub mb_release_type: Option<String>,
    pub mb_release_id: Option<String>,
    pub mb_artist_id: Option<String>,
    pub mb_release_artist_id: Option<String>,
    pub mb_release_group_id: Option<String>,
    pub mb_track_id: Option<String>,
    pub mb_release_track_id: Option<String>,
    pub mb_album_comment: Option<String>,
    pub is_valid: bool,
    pub quality: ParsedAudioQuality,
    pub media_info: MediaInfo,
}

/// `MediaInfoModel` as the music side fills it.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct MediaInfo {
    pub audio_format: Option<String>,
    pub audio_bitrate: i32,
    pub audio_channels: i32,
    pub audio_bits: i32,
    pub audio_sample_rate: i32,
}

/// `TagLib.File.Create`: the reader the extension names (TagLib goes by
/// the MIME type its extension gives).
pub fn read_container(path: &Path) -> TagResult<ReadFile> {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    let reader: fn(&mut source::Source) -> TagResult<ReadFile> = match ext.as_str() {
        "mp3" | "mp2" | "mp1" => mpeg::read,
        "flac" => flac::read,
        "wma" | "asf" | "wmv" => asf::read,
        "wv" => wavpack::read,
        "m4a" | "m4b" | "m4p" | "mp4" | "m4v" => mp4::read,
        other => return Err(TagError::Unsupported(format!(".{other}"))),
    };
    kept(reader(&mut source::Source::open(std::fs::File::open(path)?)?)?)
}

/// The reader of a format, on bytes in memory (the tests).
pub fn read_bytes(extension: &str, data: Vec<u8>) -> TagResult<ReadFile> {
    let mut src = source::Source::Memory(data);
    let file = match extension {
        "mp3" => mpeg::read(&mut src),
        "flac" => flac::read(&mut src),
        "wma" => asf::read(&mut src),
        "wv" => wavpack::read(&mut src),
        "m4a" => mp4::read(&mut src),
        other => Err(TagError::Unsupported(format!(".{other}"))),
    }?;
    kept(file)
}

/// `AudioTag.Read(path)`.
pub fn read(path: &Path) -> AudioTag {
    let mut tag = AudioTag::default();
    let name = path.to_string_lossy().to_string();
    let file_size = std::fs::metadata(path).map(|m| m.len()).ok();
    let mut duration_for_estimate: Option<Ticks> = None;
    match read_container(path) {
        Ok(file) => {
            duration_for_estimate = Some(file.duration);
            fill(&mut tag, &file, &name, file_size);
            tag.is_valid = true;
        }
        Err(TagError::Corrupt(why)) => {
            tracing::warn!("Tag reading failed for {name}.  File is corrupt: {why}");
        }
        Err(e) => {
            tracing::error!("Tag reading failed for {name}: {e}");
        }
    }
    if !tag.is_valid {
        // `Quality ??= ParseQuality(path, null, EstimateBitrate(file, path))`:
        // the file is null when TagLib threw, the estimate 0.
        let bitrate = match (duration_for_estimate, file_size) {
            (Some(d), Some(size)) => estimate_bitrate(size, d),
            _ => 0,
        };
        tag.quality = parse_quality(&name, None, bitrate as i64, 0);
    }
    tag
}

/// `EstimateBitrate`: the size over the duration, in kibibits.
fn estimate_bitrate(size: u64, duration: Ticks) -> i32 {
    let secs = total_seconds(duration);
    let v = (size as f64 * 8.0) / (secs * 1024.0);
    // `(int)` of a double: truncation, and .NET 8 saturates (an infinity or
    // NaN of a zero duration gives int.MinValue on x64; the original logs it
    // and goes on). Out of range values saturate here.
    // .NET on x64 gives int.MinValue for any value out of range, an
    // infinity or NaN among them.
    if !v.is_finite() || !(-2147483648.0..2147483648.0).contains(&v) {
        return i32::MIN;
    }
    v as i32
}

fn fill(tag: &mut AudioTag, file: &ReadFile, name: &str, file_size: Option<u64>) {
    let t = TagFields::combine(&file.tags);
    tag.title = t.title;
    tag.performers = t.performers;
    tag.album_artists = t.album_artists;
    tag.track = t.track;
    tag.track_count = t.track_count;
    tag.album = t.album;
    tag.disc = t.disc;
    tag.disc_count = t.disc_count;
    tag.year = t.year;
    tag.publisher = t.publisher;
    tag.duration = file.duration;
    tag.genres = t.genres;
    tag.image_size = t.picture_sizes.first().copied().unwrap_or(0) as i64;
    tag.mb_release_country = t.mb_release_country;
    tag.mb_release_status = t.mb_release_status;
    tag.mb_release_type = t.mb_release_type;
    tag.mb_release_id = t.mb_release_id;
    tag.mb_artist_id = t.mb_artist_id;
    tag.mb_release_artist_id = t.mb_release_artist_id;
    tag.mb_release_group_id = t.mb_release_group_id;
    tag.mb_track_id = t.mb_track_id;

    let x = &file.extras;
    tag.media = x.media.clone();
    tag.date = x.date;
    tag.original_release_date = x.original_date;
    if let Some(p) = &x.publisher {
        tag.publisher = p.clone();
    }
    tag.mb_album_comment = x.album_comment.clone();
    tag.mb_release_track_id = x.release_track_id.clone();
    if tag
        .mb_release_status
        .as_deref()
        .is_none_or(|s| s.trim().is_empty())
        && x.release_status.is_some()
    {
        tag.mb_release_status = x.release_status.clone();
    }
    if tag.mb_release_type.as_deref().is_none_or(|s| s.trim().is_empty()) && x.release_type.is_some() {
        tag.mb_release_type = x.release_type.clone();
    }
    tag.original_year = tag.original_release_date.map(|d| d.year() as u32).unwrap_or(0);

    if let Some(codec) = &file.codec {
        let mut bitrate = codec.bitrate;
        if bitrate == 0 {
            bitrate = file_size.map(|s| estimate_bitrate(s, file.duration)).unwrap_or(0);
        }
        tag.quality = parse_quality(
            name,
            Some(&codec.description),
            bitrate as i64,
            codec.bits_per_sample as i64,
        );
        tag.media_info = MediaInfo {
            audio_format: Some(codec.description.clone()),
            audio_bitrate: bitrate,
            audio_channels: codec.channels,
            audio_bits: codec.bits_per_sample,
            audio_sample_rate: codec.sample_rate,
        };
    } else {
        let bitrate = file_size.map(|s| estimate_bitrate(s, file.duration)).unwrap_or(0);
        tag.quality = parse_quality(name, None, bitrate as i64, 0);
    }
}

/// `ArtistTitleInfo`.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ArtistTitleInfo {
    pub title: Option<String>,
    pub year: i32,
}

/// `ParsedTrackInfo`, what identification works on.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ParsedTrackInfo {
    pub title: Option<String>,
    pub clean_title: Option<String>,
    pub artist_title: Option<String>,
    pub album_title: Option<String>,
    pub artist_title_info: Option<ArtistTitleInfo>,
    pub artist_mbid: Option<String>,
    pub album_mbid: Option<String>,
    pub release_mbid: Option<String>,
    pub recording_mbid: Option<String>,
    pub track_mbid: Option<String>,
    pub disc_number: i32,
    pub disc_count: i32,
    /// The ISO country, as `IsoCountries.Find` resolves the tag.
    pub country: Option<&'static super::countries::IsoCountry>,
    pub year: u32,
    pub label: Option<String>,
    pub catalog_number: Option<String>,
    pub disambiguation: Option<String>,
    pub duration: Ticks,
    pub quality: ParsedAudioQuality,
    pub media_info: MediaInfo,
    pub track_numbers: Vec<i32>,
    pub release_group: Option<String>,
    pub release_hash: Option<String>,
}

impl From<&AudioTag> for ParsedTrackInfo {
    /// `implicit operator ParsedTrackInfo(AudioTag)`.
    fn from(tag: &AudioTag) -> Self {
        if !tag.is_valid {
            return ParsedTrackInfo {
                quality: tag.quality.clone(),
                media_info: tag.media_info.clone(),
                ..Default::default()
            };
        }
        let mut artist = tag.album_artists.first().cloned();
        if artist.as_deref().is_none_or(|a| a.trim().is_empty()) {
            artist = tag.performers.first().cloned();
        }
        ParsedTrackInfo {
            album_title: tag.album.clone(),
            artist_title: artist.clone(),
            artist_mbid: tag.mb_release_artist_id.clone(),
            album_mbid: tag.mb_release_group_id.clone(),
            release_mbid: tag.mb_release_id.clone(),
            recording_mbid: tag.mb_track_id.clone(),
            track_mbid: tag.mb_release_track_id.clone(),
            disc_number: tag.disc as i32,
            disc_count: tag.disc_count as i32,
            year: tag.year,
            label: tag.publisher.clone(),
            track_numbers: vec![tag.track as i32],
            artist_title_info: Some(ArtistTitleInfo {
                title: artist,
                year: tag.year as i32,
            }),
            title: tag.title.clone(),
            clean_title: tag.title.as_deref().map(clean_track_title),
            country: tag.mb_release_country.as_deref().and_then(super::countries::find),
            duration: tag.duration,
            disambiguation: tag.mb_album_comment.clone(),
            quality: tag.quality.clone(),
            media_info: tag.media_info.clone(),
            ..Default::default()
        }
    }
}

/// `ReadTags(path)`.
pub fn read_tags(path: &Path) -> ParsedTrackInfo {
    ParsedTrackInfo::from(&read(path))
}

fn quality_json(q: &ParsedAudioQuality) -> Value {
    json!({
        "quality": super::quality::resource(q.quality.quality_id),
        "revision": {
            "version": q.quality.version,
            "real": q.quality.real,
            "isRepack": q.quality.is_repack,
        }
    })
}

/// `ParsedTrackInfo` as the API writes it (`trackfile/{id}`'s
/// `audioTags`): camel case, nulls left out.
pub fn parsed_track_info_resource(p: &ParsedTrackInfo) -> Value {
    let mut o = serde_json::Map::new();
    let mut put = |k: &str, v: Option<Value>| {
        if let Some(v) = v {
            o.insert(k.to_string(), v);
        }
    };
    put("title", p.title.clone().map(Value::from));
    put("cleanTitle", p.clean_title.clone().map(Value::from));
    put("artistTitle", p.artist_title.clone().map(Value::from));
    put("albumTitle", p.album_title.clone().map(Value::from));
    put(
        "artistTitleInfo",
        p.artist_title_info.as_ref().map(|a| {
            let mut m = serde_json::Map::new();
            if let Some(t) = &a.title {
                m.insert("title".into(), t.clone().into());
            }
            m.insert("year".into(), a.year.into());
            Value::Object(m)
        }),
    );
    put("artistMBId", p.artist_mbid.clone().map(Value::from));
    put("albumMBId", p.album_mbid.clone().map(Value::from));
    put("releaseMBId", p.release_mbid.clone().map(Value::from));
    put("recordingMBId", p.recording_mbid.clone().map(Value::from));
    put("trackMBId", p.track_mbid.clone().map(Value::from));
    put("discNumber", Some(p.disc_number.into()));
    put("discCount", Some(p.disc_count.into()));
    put(
        "country",
        p.country
            .map(|c| json!({"twoLetterCode": c.two_letter_code, "name": c.name})),
    );
    put("year", Some(p.year.into()));
    put("label", p.label.clone().map(Value::from));
    put("catalogNumber", p.catalog_number.clone().map(Value::from));
    put("disambiguation", p.disambiguation.clone().map(Value::from));
    put("duration", Some(format_ticks(p.duration).into()));
    put("quality", Some(quality_json(&p.quality)));
    let mi = &p.media_info;
    let mut m = serde_json::Map::new();
    if let Some(f) = &mi.audio_format {
        m.insert("audioFormat".into(), f.clone().into());
    }
    m.insert("audioBitrate".into(), mi.audio_bitrate.into());
    m.insert("audioChannels".into(), mi.audio_channels.into());
    m.insert("audioBits".into(), mi.audio_bits.into());
    m.insert("audioSampleRate".into(), mi.audio_sample_rate.into());
    put("mediaInfo", Some(Value::Object(m)));
    put("trackNumbers", Some(json!(p.track_numbers)));
    put("releaseGroup", p.release_group.clone().map(Value::from));
    put("releaseHash", p.release_hash.clone().map(Value::from));
    Value::Object(o)
}

/// `DateTime.TryParse` on the invariant culture, for the date forms tags
/// hold: `yyyy-MM-dd`, `yyyy-MM`, `yyyy/MM/dd`, `MM/dd/yyyy`, each with an
/// optional time after `T` or a space. A year alone is not a date to .NET.
pub fn try_parse_date(text: &str) -> Option<NaiveDate> {
    let t = text.trim();
    if t.is_empty() {
        return None;
    }
    let date_part = t.split(['T', ' ']).next().unwrap_or(t);
    for fmt in ["%Y-%m-%d", "%Y/%m/%d", "%m/%d/%Y", "%Y.%m.%d"] {
        if let Ok(d) = NaiveDate::parse_from_str(date_part, fmt) {
            return Some(d);
        }
    }
    // `yyyy-MM`: the first of the month.
    let parts: Vec<&str> = date_part.split(['-', '/']).collect();
    if parts.len() == 2 && parts[0].len() == 4 {
        let y = parts[0].parse().ok()?;
        let m = parts[1].parse().ok()?;
        return NaiveDate::from_ymd_opt(y, m, 1);
    }
    None
}

#[cfg(test)]
mod tests;
