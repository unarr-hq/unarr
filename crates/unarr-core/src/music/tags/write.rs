//! Lidarr's `AudioTag.Write` and `AudioTagService.RemoveAllTags`, on
//! TagLib#'s writers (decision 5 of phase 6, B): the formats whose files
//! Unarr writes byte for byte as the original does, the padding set aside,
//! checked against the files the original wrote
//! (`tests/fixtures/lidarr/golden-retag/written`). The others are not
//! written: [`supports`] says which.
//!
//! FLAC: the Vorbis comment is TagLib's `XiphComment`, whose fields live in
//! a .NET `Dictionary`: a removed key frees its slot and the next new key
//! takes the slot freed last, which is what orders the fields the original
//! writes ([`Fields`]).

use std::borrow::Cow;
use std::collections::HashMap;
use std::io::Write as _;
use std::path::Path;

use chrono::{Datelike, NaiveDate};

use super::{corrupt, AudioTag, Room, TagError, TagResult};

/// Whether Unarr writes the tags of a file of this name.
pub fn supports(path: &Path) -> bool {
    matches!(extension(path).as_str(), "flac" | "mp3")
}

fn extension(path: &Path) -> String {
    path.extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase()
}

/// `AudioTag.Write`, after `RemoveAllTags` when `scrub`: the library's
/// tags, and `image` (the album's cover) embedded when given.
pub fn write(path: &Path, tag: &AudioTag, image: Option<&Path>, scrub: bool) -> TagResult<()> {
    let picture = match image {
        Some(p) => Some(Picture::from_file(p)?),
        None => None,
    };
    match extension(path).as_str() {
        "flac" => write_flac(path, tag, picture, scrub),
        "mp3" => super::write_id3::write_mpeg(path, tag, picture, scrub),
        other => Err(TagError::Unsupported(format!("no tag writer for .{other}"))),
    }
}

/// `ToUpper(CultureInfo.InvariantCulture)`: one character for one.
fn invariant_upper(s: &str) -> String {
    s.chars()
        .map(|c| {
            let mut up = c.to_uppercase();
            match (up.next(), up.next()) {
                (Some(u), None) => u,
                _ => c,
            }
        })
        .collect()
}

/// The fields of an `XiphComment`, as its `Dictionary<string, string[]>`
/// keeps them.
#[derive(Debug, Clone, Default)]
struct Fields {
    entries: Vec<Option<(String, Vec<String>)>>,
    /// The slot of each key.
    index: HashMap<String, usize>,
    /// The slots freed, the last freed on top.
    free: Vec<usize>,
}

impl Fields {
    fn find(&self, key: &str) -> Option<usize> {
        self.index.get(key).copied()
    }

    fn put(&mut self, key: String, values: Vec<String>) {
        if let Some(i) = self.find(&key) {
            self.entries[i] = Some((key, values));
        } else if let Some(i) = self.free.pop() {
            self.index.insert(key.clone(), i);
            self.entries[i] = Some((key, values));
        } else {
            self.index.insert(key.clone(), self.entries.len());
            self.entries.push(Some((key, values)));
        }
    }

    fn first(&self, key: &str) -> Option<&str> {
        self.find(key)
            .and_then(|i| self.entries[i].as_ref())
            .and_then(|(_, v)| v.first().map(String::as_str))
    }

    /// `RemoveField`.
    fn remove(&mut self, key: &str) {
        let key = invariant_upper(key);
        if let Some(i) = self.index.remove(&key) {
            self.entries[i] = None;
            self.free.push(i);
        }
    }

    /// `SetField(key, params string[])`: the values that are not blank,
    /// or the field removed.
    fn set(&mut self, key: &str, values: &[&str]) {
        let key = invariant_upper(key);
        let kept: Vec<String> = values
            .iter()
            .filter(|v| !v.trim().is_empty())
            .map(|v| v.to_string())
            .collect();
        if kept.is_empty() {
            self.remove(&key);
        } else {
            self.put(key, kept);
        }
    }

    fn set_opt(&mut self, key: &str, value: Option<&str>) {
        self.set(key, value.as_slice());
    }

    /// `SetField(key, uint number, format)`: 0 removes.
    fn set_number(&mut self, key: &str, number: u32, width: usize) {
        if number == 0 {
            self.remove(key);
        } else {
            self.set(key, &[&format!("{number:0width$}")]);
        }
    }

    /// The `uint` the first value of `key`, or the part `index` of
    /// `fallback` split on `/`, reads as (`TrackCount`, `DiscCount`).
    fn count(&self, key: &str, fallback: &str) -> u32 {
        if let Some(n) = self.first(key).and_then(|t| t.parse::<u32>().ok()) {
            return n;
        }
        self.first(fallback)
            .and_then(|t| t.split('/').nth(1)?.parse::<u32>().ok())
            .unwrap_or(0)
    }
}

/// `XiphComment`: the vendor and the fields.
#[derive(Debug, Clone, Default)]
struct XiphComment {
    vendor: String,
    fields: Fields,
}

impl XiphComment {
    /// `XiphComment.Parse`: a key seen again gets the value appended,
    /// blank or not; a new key goes through `SetField`.
    fn parse(data: &[u8], room: &mut Room) -> TagResult<XiphComment> {
        let mut c = XiphComment::default();
        let le = |i: usize| -> Option<usize> {
            data.get(i..)?
                .get(..4)
                .map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]) as usize)
        };
        let Some(vendor_len) = le(0) else { return Ok(c) };
        c.vendor = data
            .get(4..)
            .and_then(|d| d.get(..vendor_len))
            .map(|v| String::from_utf8_lossy(v).into_owned())
            .unwrap_or_default();
        let mut pos = vendor_len.saturating_add(4);
        let Some(count) = le(pos) else { return Ok(c) };
        pos += 4;
        for _ in 0..count {
            let Some(len) = le(pos) else { break };
            pos += 4;
            let Some(entry) = data.get(pos..).and_then(|d| d.get(..len)) else {
                break;
            };
            pos += len;
            let entry = String::from_utf8_lossy(entry);
            let Some(eq) = entry.find('=') else { continue };
            room.values(1)?;
            let key = invariant_upper(&entry[..eq]);
            let value = &entry[eq + 1..];
            match c.fields.find(&key) {
                Some(i) => {
                    if let Some((_, values)) = c.fields.entries[i].as_mut() {
                        values.push(value.to_string());
                    }
                }
                None => c.fields.set(&key, &[value]),
            }
        }
        Ok(c)
    }

    /// `XiphComment.Render(false)`, at the end of `out`.
    fn render(&self, out: &mut Vec<u8>) {
        out.extend_from_slice(&(self.vendor.len() as u32).to_le_bytes());
        out.extend_from_slice(self.vendor.as_bytes());
        let entries: Vec<(&String, &String)> = self
            .fields
            .entries
            .iter()
            .flatten()
            .flat_map(|(k, values)| values.iter().map(move |v| (k, v)))
            .collect();
        out.extend_from_slice(&(entries.len() as u32).to_le_bytes());
        for (k, v) in entries {
            let len = k.len() + 1 + v.len();
            out.extend_from_slice(&(len as u32).to_le_bytes());
            out.extend_from_slice(k.as_bytes());
            out.push(b'=');
            out.extend_from_slice(v.as_bytes());
        }
    }

    /// The generic `Tag` setters `AudioTag.Write` calls, as `XiphComment`
    /// implements them, then its Xiph branch.
    fn apply(&mut self, t: &AudioTag) {
        let f = &mut self.fields;
        f.set_opt("TITLE", t.title.as_deref());
        f.set("ARTIST", &strs(&t.performers));
        f.set("ALBUMARTIST", &strs(&t.album_artists));
        // `Track`: the total first, as the file has it.
        let count = f.count("TRACKTOTAL", "TRACKNUMBER");
        f.set_number("TRACKTOTAL", count, 1);
        f.set_number("TRACKNUMBER", t.track, 2);
        f.set_number("TRACKTOTAL", t.track_count, 1);
        f.set_opt("ALBUM", t.album.as_deref());
        let count = f.count("DISCTOTAL", "DISCNUMBER");
        f.set_number("DISCTOTAL", count, 1);
        f.set_number("DISCNUMBER", t.disc, 1);
        f.set_number("DISCTOTAL", t.disc_count, 1);
        f.set_opt("ORGANIZATION", t.publisher.as_deref());
        f.set("GENRE", &strs(&t.genres));
        f.set_opt("RELEASECOUNTRY", t.mb_release_country.as_deref());
        f.set_opt("MUSICBRAINZ_ALBUMSTATUS", t.mb_release_status.as_deref());
        f.set_opt("MUSICBRAINZ_ALBUMTYPE", t.mb_release_type.as_deref());
        f.set_opt("MUSICBRAINZ_ALBUMID", t.mb_release_id.as_deref());
        let ids = split_ids(t.mb_artist_id.as_deref());
        f.set("MUSICBRAINZ_ARTISTID", &ids);
        let ids = split_ids(t.mb_release_artist_id.as_deref());
        f.set("MUSICBRAINZ_ALBUMARTISTID", &ids);
        f.set_opt("MUSICBRAINZ_RELEASEGROUPID", t.mb_release_group_id.as_deref());
        f.set_opt("MUSICBRAINZ_TRACKID", t.mb_track_id.as_deref());

        // Lidarr's Xiph branch: `Publisher` and `Track` cleared, then
        // Picard's names.
        f.remove("ORGANIZATION");
        let count = f.count("TRACKTOTAL", "TRACKNUMBER");
        f.set_number("TRACKTOTAL", count, 1);
        f.remove("TRACKNUMBER");
        f.set_opt("DATE", day(t.date).as_deref());
        f.set_opt("ORIGINALDATE", day(t.original_release_date).as_deref());
        let year = t.original_release_date.map(|d| d.year().to_string());
        f.set_opt("ORIGINALYEAR", year.as_deref());
        f.set_number("TRACKTOTAL", t.track_count, 1);
        f.set_number("TOTALTRACKS", t.track_count, 1);
        f.set_number("TRACKNUMBER", t.track, 1);
        f.set_number("TOTALDISCS", t.disc_count, 1);
        f.set_opt("MEDIA", t.media.as_deref());
        f.set_opt("LABEL", t.publisher.as_deref());
        f.set_opt("MUSICBRAINZ_ALBUMCOMMENT", t.mb_album_comment.as_deref());
        f.set_opt("MUSICBRAINZ_RELEASETRACKID", t.mb_release_track_id.as_deref());
        f.set_opt("RELEASESTATUS", t.mb_release_status.as_deref());
        f.set_opt("RELEASETYPE", t.mb_release_type.as_deref());
    }
}

fn strs(v: &[String]) -> Vec<&str> {
    v.iter().map(String::as_str).collect()
}

fn split_ids(v: Option<&str>) -> Vec<&str> {
    v.map(|s| s.split('/').collect()).unwrap_or_default()
}

fn day(d: Option<NaiveDate>) -> Option<String> {
    d.map(|d| d.format("%Y-%m-%d").to_string())
}

/// `TagLib.Picture` as `new Picture(path)` makes it, or as a FLAC
/// `PICTURE` block holds it.
#[derive(Debug, Clone)]
pub(super) struct Picture<'a> {
    pub(super) kind: u32,
    pub(super) mime: String,
    pub(super) description: String,
    width: u32,
    height: u32,
    depth: u32,
    colors: u32,
    pub(super) data: Cow<'a, [u8]>,
}

impl<'a> Picture<'a> {
    /// `new Picture(path)`: the front cover, named by the file, its type
    /// by its extension.
    fn from_file(path: &Path) -> TagResult<Picture<'static>> {
        Room::default().bytes(std::fs::metadata(path)?.len())?;
        let data = std::fs::read(path)?;
        let name = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("")
            .to_string();
        let mime = mime_from_extension(&extension(path)).to_string();
        Ok(Picture {
            kind: if mime.starts_with("image/") { 3 } else { 0 },
            mime,
            description: name,
            width: 0,
            height: 0,
            depth: 0,
            colors: 0,
            data: data.into(),
        })
    }

    /// `Flac.Picture(ByteVector)`.
    fn parse_flac(b: &'a [u8]) -> TagResult<Picture<'a>> {
        let mut rest = b;
        let mut take = |n: usize| -> TagResult<&'a [u8]> {
            let (taken, left) = rest
                .split_at_checked(n)
                .ok_or_else(|| TagError::Corrupt("Invalid picture block".into()))?;
            rest = left;
            Ok(taken)
        };
        let number = |b: &[u8]| u32::from_be_bytes([b[0], b[1], b[2], b[3]]);
        let kind = number(take(4)?);
        let mime_len = number(take(4)?) as usize;
        let mime: String = take(mime_len)?.iter().map(|&c| c as char).collect();
        let desc_len = number(take(4)?) as usize;
        let description = String::from_utf8_lossy(take(desc_len)?).into_owned();
        let width = number(take(4)?);
        let height = number(take(4)?);
        let depth = number(take(4)?);
        let colors = number(take(4)?);
        let len = number(take(4)?) as usize;
        let data = take(len)?.into();
        Ok(Picture {
            kind,
            mime,
            description,
            width,
            height,
            depth,
            colors,
            data,
        })
    }

    /// `Flac.Picture.Render`, at the end of `out`.
    fn render_flac(&self, out: &mut Vec<u8>) {
        out.extend_from_slice(&self.kind.to_be_bytes());
        let mime: Vec<u8> = self
            .mime
            .chars()
            .map(|c| if (c as u32) < 256 { c as u8 } else { b'?' })
            .collect();
        out.extend_from_slice(&(mime.len() as u32).to_be_bytes());
        out.extend_from_slice(&mime);
        out.extend_from_slice(&(self.description.len() as u32).to_be_bytes());
        out.extend_from_slice(self.description.as_bytes());
        for v in [self.width, self.height, self.depth, self.colors] {
            out.extend_from_slice(&v.to_be_bytes());
        }
        out.extend_from_slice(&(self.data.len() as u32).to_be_bytes());
        out.extend_from_slice(&self.data);
    }
}

/// `Picture.GetMimeFromExtension`, for the images a cover can be.
fn mime_from_extension(ext: &str) -> &'static str {
    match ext {
        "bmp" | "bm" => "image/bmp",
        "gif" => "image/gif",
        "ico" => "image/x-icon",
        "jpg" | "jpeg" => "image/jpeg",
        "png" => "image/png",
        "svg" => "image/svg+xml",
        "tif" | "tiff" => "image/tiff",
        "webp" => "image/webp",
        _ => "application/octet-stream",
    }
}

/// One FLAC metadata block.
struct Block {
    kind: u8,
    data: Vec<u8>,
}

const BLOCK_HEADER: usize = 4;
const STREAM_INFO: u8 = 0;
const PADDING: u8 = 1;
const VORBIS_COMMENT: u8 = 4;
const PICTURE: u8 = 6;

/// The metadata of a FLAC file as it is written, one block after the other.
struct Metadata {
    out: Vec<u8>,
    /// Where the last block begins.
    last: usize,
}

impl Metadata {
    /// A block whose data `render` appends.
    fn push(&mut self, kind: u8, render: impl FnOnce(&mut Vec<u8>)) -> TagResult<()> {
        self.last = self.out.len();
        self.out.extend_from_slice(&[kind, 0, 0, 0]);
        let start = self.out.len();
        render(&mut self.out);
        let len = check_block(self.out.len() - start)?.to_be_bytes();
        self.out[start - 3..start].copy_from_slice(&len[1..]);
        Ok(())
    }
}

/// The length of a FLAC block, which has 24 bits.
fn check_block(len: usize) -> TagResult<u32> {
    if len > 0xff_ffff {
        return Err(TagError::Unsupported("a FLAC block over 16 MiB".into()));
    }
    Ok(len as u32)
}

/// `Flac.File.Save` after the setters: the stream header and the blocks
/// TagLib does not handle kept, then the comment, the pictures and the
/// padding left, or 4 KiB of it when the blocks outgrow their room.
fn write_flac(path: &Path, tag: &AudioTag, picture: Option<Picture<'_>>, scrub: bool) -> TagResult<()> {
    use std::io::{Read, Seek, SeekFrom};
    let mut file = std::fs::File::open(path)?;
    let file_len = file.metadata()?.len();
    let mut magic = [0u8; 4];
    if file.read_exact(&mut magic).is_err() {
        return corrupt("FLAC stream not found at starting position.");
    }
    if magic[..3] == *b"ID3" || magic == super::ape::IDENTIFIER[..4] {
        return Err(TagError::Unsupported(
            "FLAC with a leading ID3v2 or APE tag".into(),
        ));
    }
    if &magic != b"fLaC" {
        return Err(TagError::Unsupported(
            "a FLAC stream that does not start the file".into(),
        ));
    }
    // The metadata blocks only, the audio after them left on disk; the
    // padding's zeros are not read.
    let start = 4u64;
    let mut pos = start;
    let mut blocks = Vec::new();
    let mut room = Room::default();
    loop {
        room.values(1)?;
        let mut h = [0u8; BLOCK_HEADER];
        file.seek(SeekFrom::Start(pos))?;
        if file.read_exact(&mut h).is_err() {
            return corrupt("Block header could not be read.");
        }
        let last = h[0] & 0x80 != 0;
        let kind = h[0] & 0x7f;
        let len = u32::from_be_bytes([0, h[1], h[2], h[3]]) as u64;
        if pos + BLOCK_HEADER as u64 + len > file_len {
            return corrupt("Block data could not be read.");
        }
        let data = if kind == PADDING {
            Vec::new()
        } else {
            let mut data = vec![0u8; room.bytes(len)?];
            file.read_exact(&mut data)?;
            data
        };
        blocks.push(Block { kind, data });
        pos += BLOCK_HEADER as u64 + len;
        if last {
            break;
        }
    }
    let end = pos;
    let tail_len = (file_len - end).min(128) as usize;
    let mut tail = vec![0u8; tail_len];
    file.seek(SeekFrom::Start(file_len - tail_len as u64))?;
    file.read_exact(&mut tail)?;
    drop(file);
    if has_end_tag(&tail) {
        return Err(TagError::Unsupported(
            "FLAC with a trailing ID3v1 or APE tag".into(),
        ));
    }
    if blocks.first().map(|b| b.kind) != Some(STREAM_INFO) {
        return corrupt("FLAC stream does not begin with StreamInfo.");
    }

    // `Metadata`: the first comment, the pictures with data.
    let mut comment = None;
    let mut pictures = Vec::new();
    if !scrub {
        for b in &blocks {
            if b.data.is_empty() {
                continue;
            }
            match b.kind {
                VORBIS_COMMENT if comment.is_none() => {
                    comment = Some(XiphComment::parse(&b.data, &mut room)?)
                }
                PICTURE => pictures.push(Picture::parse_flac(&b.data)?),
                _ => {}
            }
        }
    }
    let mut comment = comment.unwrap_or_default();
    comment.apply(tag);
    if let Some(p) = picture {
        pictures = vec![p];
    }

    let mut metadata = Metadata {
        out: Vec::with_capacity(blocks.iter().map(|b| BLOCK_HEADER + b.data.len()).sum::<usize>() + 8192),
        last: 0,
    };
    metadata.out.extend_from_slice(b"fLaC");
    let kept = blocks[1..]
        .iter()
        .filter(|b| !matches!(b.kind, STREAM_INFO | VORBIS_COMMENT | PICTURE | PADDING));
    for b in std::iter::once(&blocks[0]).chain(kept) {
        metadata.push(b.kind, |out| out.extend_from_slice(&b.data))?;
    }
    metadata.push(VORBIS_COMMENT, |out| comment.render(out))?;
    for p in &pictures {
        metadata.push(PICTURE, |out| p.render_flac(out))?;
    }
    // From the first block to the end of a padding of no size.
    let length = metadata.out.len() as u64;
    let padding = match end.checked_sub(length + BLOCK_HEADER as u64) {
        Some(room) => usize::try_from(room).unwrap_or(usize::MAX),
        None => 4096,
    };
    if padding != 0 {
        check_block(padding)?;
        metadata.push(PADDING, |out| out.resize(out.len() + padding, 0))?;
    }
    let Metadata { mut out, last } = metadata;
    out[last] |= 0x80;
    rewrite(path, &out, end, &[], 0)
}

/// Whether the bytes after the stream end with an ID3v1 or APE tag.
fn has_end_tag(tail: &[u8]) -> bool {
    let n = tail.len();
    (n >= 128 && &tail[n - 128..n - 125] == b"TAG")
        || (n >= 32 && &tail[n - 32..n - 24] == super::ape::IDENTIFIER)
}

/// `File.Insert`, at both ends: the first `old_head` bytes become `head`
/// and the last `old_tail` bytes `tail`, what lies between them kept. In
/// place when the head keeps its length (the tail rewritten or appended);
/// else the file is written anew beside itself, the middle streamed from
/// the old one, and renamed over it with the old one's mode and owner. Of a
/// link, the file it leads to is written, as the original does.
pub(super) fn rewrite(path: &Path, head: &[u8], old_head: u64, tail: &[u8], old_tail: u64) -> TagResult<()> {
    use std::io::{Read, Seek, SeekFrom};
    let path = &std::fs::canonicalize(path)?;
    let len = std::fs::metadata(path)?.len();
    let middle = len
        .checked_sub(old_head + old_tail)
        .ok_or_else(|| TagError::Corrupt("tags larger than the file".into()))?;
    if head.len() as u64 == old_head && (tail.len() as u64 == old_tail || old_tail == 0) {
        let mut f = std::fs::OpenOptions::new().write(true).open(path)?;
        f.write_all(head)?;
        f.seek(SeekFrom::Start(old_head + middle))?;
        f.write_all(tail)?;
        f.set_len(old_head + middle + tail.len() as u64)?;
        f.sync_all()?;
        return Ok(());
    }
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let temp = path.with_file_name(format!(".{name}.unarr-tags"));
    let written = (|| -> std::io::Result<()> {
        let mut source = std::fs::File::open(path)?;
        let meta = source.metadata()?;
        let mut out = std::fs::File::create(&temp)?;
        out.write_all(head)?;
        source.seek(SeekFrom::Start(old_head))?;
        let copied = std::io::copy(&mut (&mut source).take(middle), &mut out)?;
        if copied != middle {
            return Err(std::io::Error::new(
                std::io::ErrorKind::UnexpectedEof,
                "the file shrank while its tags were written",
            ));
        }
        out.write_all(tail)?;
        out.sync_all()?;
        let _ = std::fs::set_permissions(&temp, meta.permissions());
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            let _ = std::os::unix::fs::fchown(&out, Some(meta.uid()), Some(meta.gid()));
        }
        std::fs::rename(&temp, path)
    })();
    if written.is_err() {
        let _ = std::fs::remove_file(&temp);
    }
    Ok(written?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_removed_key_frees_its_slot_for_the_next_new_one() {
        let mut f = Fields::default();
        for k in ["A", "B", "C", "D"] {
            f.set(k, &["1"]);
        }
        f.remove("B");
        f.remove("D");
        f.set("E", &["1"]);
        f.set("F", &["1"]);
        f.set("G", &["1"]);
        let keys: Vec<&str> = f.entries.iter().flatten().map(|(k, _)| k.as_str()).collect();
        assert_eq!(keys, ["A", "F", "C", "E", "G"]);
        // Blank values remove, and a missing key removes nothing.
        f.set("A", &[" "]);
        f.remove("Z");
        f.set("H", &["1"]);
        let keys: Vec<&str> = f.entries.iter().flatten().map(|(k, _)| k.as_str()).collect();
        assert_eq!(keys, ["H", "F", "C", "E", "G"]);
    }

    /// An ID3v2 tag around `frames`, then a few bytes of "audio".
    fn mp3(version: u8, frames: &[u8]) -> Vec<u8> {
        let size = frames.len() as u32;
        let mut out = vec![b'I', b'D', b'3', version, 0, 0];
        out.extend([
            (size >> 21) as u8 & 0x7f,
            (size >> 14) as u8 & 0x7f,
            (size >> 7) as u8 & 0x7f,
            size as u8 & 0x7f,
        ]);
        out.extend_from_slice(frames);
        out.extend_from_slice(&[0xff, 0xfb, 0x90, 0xc0, 1, 2, 3, 4]);
        out
    }

    fn frame(id: &[u8; 4], body: &[u8], size: u32) -> Vec<u8> {
        let mut out = id.to_vec();
        out.extend([
            (size >> 21) as u8 & 0x7f,
            (size >> 14) as u8 & 0x7f,
            (size >> 7) as u8 & 0x7f,
            size as u8 & 0x7f,
        ]);
        out.extend([0, 0]);
        out.extend_from_slice(body);
        out
    }

    #[test]
    fn what_cannot_be_written_as_the_original_does_is_left_as_it_is() {
        let tit2 = frame(b"TIT2", b"\x03Title", 6);
        let mut comm = tit2.clone();
        comm.extend(frame(b"COMM", b"\x03eng\x00A comment", 15));
        let mut past_end = tit2.clone();
        past_end.extend(frame(b"TALB", b"\x03Album", 400));
        let mut flac = b"fLaC".to_vec();
        flac.extend([0x80, 0, 0, 34]);
        flac.extend([0u8; 10]);
        let cases: Vec<(&str, &str, Vec<u8>)> = vec![
            ("a COMM frame", "comm.mp3", mp3(4, &comm)),
            ("an ID3v2.2 tag", "v22.mp3", mp3(2, b"TT2\x00\x00\x06\x00Title")),
            ("a frame past its tag", "past.mp3", mp3(4, &past_end)),
            ("a truncated FLAC block", "short.flac", flac),
        ];
        let dir = std::env::temp_dir().join(format!("unarr-write-refused-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let tag = AudioTag {
            title: Some("New".into()),
            ..Default::default()
        };
        for (why, name, bytes) in cases {
            let path = dir.join(name);
            std::fs::write(&path, &bytes).unwrap();
            assert!(write(&path, &tag, None, false).is_err(), "{why}: written");
            assert_eq!(std::fs::read(&path).unwrap(), bytes, "{why}: the file changed");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn tags_over_the_limits_are_not_written() {
        let dir = std::env::temp_dir().join(format!("unarr-write-limits-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        // An ID3v2 tag of 100 MiB, the file sparse.
        let mp3 = dir.join("large.mp3");
        std::fs::write(&mp3, [b'I', b'D', b'3', 4, 0, 0, 0x32, 0, 0, 0]).unwrap();
        let len = 101 << 20;
        std::fs::File::options()
            .write(true)
            .open(&mp3)
            .unwrap()
            .set_len(len)
            .unwrap();
        // 70,000 blocks of no size.
        let flac = dir.join("blocks.flac");
        let mut bytes = b"fLaC".to_vec();
        bytes.extend([1, 0, 0, 0].repeat(70_000));
        std::fs::write(&flac, &bytes).unwrap();
        for path in [&mp3, &flac] {
            let refused = write(path, &AudioTag::default(), None, false);
            assert!(matches!(refused, Err(TagError::TooLarge(_))), "{refused:?}");
        }
        assert_eq!(std::fs::metadata(&mp3).unwrap().len(), len);
        assert_eq!(std::fs::read(&flac).unwrap(), bytes);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Written anew and in place, the file a link leads to has the tags and
    /// the link stays one.
    #[cfg(unix)]
    #[test]
    fn a_link_is_written_through() {
        let dir = std::env::temp_dir().join(format!("unarr-write-link-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("files")).unwrap();
        let file = dir.join("files/song.mp3");
        std::fs::write(&file, mp3(4, &frame(b"TIT2", b"\x03Title", 6))).unwrap();
        let link = dir.join("link.mp3");
        std::os::unix::fs::symlink("files/song.mp3", &link).unwrap();
        for title in [
            "A title longer than the one before",
            "B title longer than the one before",
        ] {
            let tag = AudioTag {
                title: Some(title.into()),
                ..Default::default()
            };
            write(&link, &tag, None, false).unwrap();
            assert!(link.is_symlink(), "{title}");
            let written = std::fs::read(&file).unwrap();
            assert!(
                written.windows(title.len()).any(|w| w == title.as_bytes()),
                "{title}"
            );
        }
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 2);
        assert_eq!(std::fs::read_dir(dir.join("files")).unwrap().count(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A comment of many keys is read, set and written in their order.
    #[test]
    fn a_comment_of_many_keys_keeps_their_order() {
        let mut data = 0u32.to_le_bytes().to_vec();
        data.extend(60_000u32.to_le_bytes());
        for i in 0..60_000 {
            let entry = format!("K{i}=v");
            data.extend((entry.len() as u32).to_le_bytes());
            data.extend(entry.as_bytes());
        }
        let comment = XiphComment::parse(&data, &mut Room::default()).unwrap();
        let mut out = Vec::new();
        comment.render(&mut out);
        assert!(out == data);
        let mut small = Room {
            values: 10,
            ..Room::default()
        };
        assert!(XiphComment::parse(&data, &mut small).is_err());
    }
}
