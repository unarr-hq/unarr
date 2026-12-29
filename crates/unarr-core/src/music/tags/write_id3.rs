//! `AudioTag.Write` on an MPEG file, on TagLib#'s `Id3v2.Tag` and
//! `Id3v1.Tag` (the bundled TagLib# 2.2.0.27, whose IL was read where its
//! published source differs: the track total is written without padding).
//!
//! TagLib keeps the frames it read in their order, re-renders those any
//! getter or setter parsed and copies the others as they were; a frame a
//! setter creates goes last. A file with no ID3v1 tag gets one, copied
//! from the ID3v2 tag (which parses what the copy reads). Unarr writes the
//! tags it can render as TagLib does: ID3v2.3 and 2.4 without flags,
//! extended header or footer, with text, `TXXX`, `UFID` and `APIC` frames
//! and the frames TagLib keeps as unknown; any other file is left as it
//! is ([`TagError::Unsupported`]).

use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

use chrono::Datelike;

use super::genres;
use super::id3v2::{decode, split_strings, split_v3_text, text_room, StringType};
use super::write::Picture;
use super::{AudioTag, Room, TagError, TagResult};

/// `Id3v2.Tag.UseNumericGenres`: true until Lidarr's first ID3v2 write
/// turns it off, for the rest of the process.
static NUMERIC_GENRES: AtomicBool = AtomicBool::new(true);

const UTF8: u8 = 3;

fn unsupported<T>(why: &str) -> TagResult<T> {
    Err(TagError::Unsupported(why.to_string()))
}

/// `ByteVector.FromString`: Latin-1 with Windows' best fit for the
/// punctuation titles carry, UTF-16 with its BOM, UTF-16BE, UTF-8.
fn encode(text: &str, ty: u8) -> Vec<u8> {
    match ty {
        1 => {
            let mut out = vec![0xff, 0xfe];
            for u in text.encode_utf16() {
                out.extend_from_slice(&u.to_le_bytes());
            }
            out
        }
        2 => text.encode_utf16().flat_map(|u| u.to_be_bytes()).collect(),
        3 => text.as_bytes().to_vec(),
        4 => text.encode_utf16().flat_map(|u| u.to_le_bytes()).collect(),
        _ => latin1(text),
    }
}

/// .NET's Latin-1 encoder, best fit.
pub(crate) fn latin1(text: &str) -> Vec<u8> {
    text.chars()
        .map(|c| match c as u32 {
            0..=0xff => c as u8,
            0x2018 | 0x2019 | 0x201a | 0x201b | 0x2032 | 0x2035 => b'\'',
            0x201c | 0x201d | 0x201e | 0x201f | 0x2033 | 0x2036 => b'"',
            0x2010..=0x2015 => b'-',
            0x2026 => b'.',
            0x2039 => b'<',
            0x203a => b'>',
            _ => b'?',
        })
        .collect()
}

fn delimiter(ty: u8) -> &'static [u8] {
    match ty {
        1 | 2 | 4 => &[0, 0],
        _ => &[0],
    }
}

fn string_type(ty: u8) -> StringType {
    match ty {
        1 => StringType::Utf16,
        2 => StringType::Utf16Be,
        3 => StringType::Utf8,
        4 => StringType::Utf16Le,
        _ => StringType::Latin1,
    }
}

/// `Frame.CorrectEncoding`: UTF-8 is not ID3v2.3's, UTF-16 stands in.
fn correct_encoding(ty: u8, version: u8) -> u8 {
    if version < 4 && ty == UTF8 {
        1
    } else {
        ty
    }
}

/// `TextInformationFrame` (and `UserTextInformationFrame`, `TXXX`, whose
/// first field is the description).
#[derive(Debug, Clone)]
struct Text<'a> {
    /// The data as read, until something parses it.
    raw: Option<&'a [u8]>,
    raw_version: u8,
    raw_encoding: u8,
    encoding: u8,
    fields: Vec<String>,
}

impl Text<'_> {
    fn new(encoding: u8) -> Self {
        Text {
            raw: None,
            raw_version: 0,
            raw_encoding: 0,
            encoding,
            fields: Vec::new(),
        }
    }

    /// `ParseRawData`.
    fn parse(&mut self, id: &[u8; 4]) {
        let Some(data) = self.raw.take() else { return };
        let Some(&first) = data.first() else { return };
        self.encoding = first;
        let ty = string_type(first);
        let delim = delimiter(first);
        let mut fields: Vec<String> = Vec::new();
        if self.raw_version > 3 || id == b"TXXX" {
            fields = split_strings(&data[1..], ty);
        } else if data.len() > 1 && data.get(1..1 + delim.len()) != Some(delim) {
            fields = split_v3_text(id, &decode(&data[1..], ty));
        }
        while fields.last().is_some_and(|f| f.is_empty()) {
            fields.pop();
        }
        self.fields = fields;
    }

    /// `RenderFields`.
    fn render(&mut self, id: &[u8; 4], version: u8) -> Vec<u8> {
        if let Some(raw) = self.raw {
            if self.raw_version == version && self.raw_encoding == UTF8 {
                return raw.to_vec();
            }
        }
        self.parse(id);
        let encoding = correct_encoding(self.encoding, version);
        let mut v = vec![encoding];
        let txxx = id == b"TXXX";
        if version > 3 || txxx {
            let mut text: Vec<Option<&str>> = self.fields.iter().map(|s| Some(s.as_str())).collect();
            if txxx {
                match text.len() {
                    0 => text = vec![None, None],
                    1 => text.push(None),
                    _ => {}
                }
            }
            for (i, t) in text.iter().enumerate() {
                if i != 0 {
                    v.extend_from_slice(delimiter(encoding));
                }
                if let Some(t) = t {
                    v.extend(encode(t, encoding));
                }
            }
        } else if id == b"TCON" {
            let mut prev_indexed = true;
            let mut data = String::new();
            for s in &self.fields {
                if !prev_indexed {
                    data.push(';');
                    data.push_str(s);
                    continue;
                }
                match genres::parse_byte(s) {
                    Some(n) => data.push_str(&format!("({n})")),
                    None => {
                        prev_indexed = false;
                        data.push_str(s);
                    }
                }
            }
            v.extend(encode(&data, encoding));
        } else {
            v.extend(encode(&self.fields.join("/"), encoding));
        }
        v
    }
}

#[derive(Debug, Clone)]
enum Body<'a> {
    Text(Text<'a>),
    Ufid {
        owner: String,
        identifier: Vec<u8>,
    },
    /// `AttachmentFrame` as read: written back as it was.
    RawPicture(&'a [u8]),
    NewPicture(Picture<'a>),
    /// `UnknownFrame`: its data as it was.
    Unknown(&'a [u8]),
}

#[derive(Debug, Clone)]
struct Frame<'a> {
    /// The ID3v2.4 identifier (`TORY` and `TYER` read as `TDOR`, `TDRC`).
    id: [u8; 4],
    body: Body<'a>,
}

/// ID3v2.3's names for ID3v2.4 frames (`FrameHeader.ConvertId`).
const V3_FRAMES: &[(&[u8; 4], &[u8; 4])] = &[(b"TORY", b"TDOR"), (b"TYER", b"TDRC"), (b"XRVA", b"RVA2")];

fn to_v4(id: [u8; 4], version: u8) -> [u8; 4] {
    if version == 3 {
        if let Some((_, v4)) = V3_FRAMES.iter().find(|(v3, _)| **v3 == id) {
            return **v4;
        }
    }
    id
}

fn from_v4(id: [u8; 4], version: u8) -> [u8; 4] {
    if version == 3 {
        if let Some((v3, _)) = V3_FRAMES.iter().find(|(_, v4)| **v4 == id) {
            return **v3;
        }
    }
    id
}

/// The frame classes Unarr does not render (TagLib re-renders them).
fn known_unsupported(id: &[u8; 4]) -> bool {
    matches!(
        id,
        b"IPLS"
            | b"MCDI"
            | b"USLT"
            | b"SYLT"
            | b"COMM"
            | b"RVA2"
            | b"GEOB"
            | b"PCNT"
            | b"POPM"
            | b"USER"
            | b"PRIV"
            | b"WXXX"
            | b"ETCO"
            | b"CHAP"
            | b"CTOC"
            | b"TMCL"
    ) || id[0] == b'W'
}

fn syncsafe(b: &[u8]) -> u32 {
    b.iter().take(4).fold(0, |acc, x| (acc << 7) | (*x as u32 & 0x7f))
}

fn syncsafe_bytes(v: u32) -> [u8; 4] {
    [
        ((v >> 21) & 0x7f) as u8,
        ((v >> 14) & 0x7f) as u8,
        ((v >> 7) & 0x7f) as u8,
        (v & 0x7f) as u8,
    ]
}

/// `Id3v2.Tag` as `AudioTag.Write` uses it.
#[derive(Debug, Clone)]
struct Id3v2<'a> {
    version: u8,
    revision: u8,
    /// The size the header gave (padding included), 0 for a new tag.
    tag_size: u32,
    frames: Vec<Frame<'a>>,
}

impl<'a> Id3v2<'a> {
    /// A tag `StartTag.AddTag` creates: ID3v2.3 (`DefaultVersion`).
    fn new() -> Self {
        Id3v2 {
            version: 3,
            revision: 0,
            tag_size: 0,
            frames: Vec::new(),
        }
    }

    /// `Tag(ByteVector)` over the whole tag, header included.
    fn parse(data: &'a [u8], room: &mut Room) -> TagResult<Self> {
        if data.len() < 10 || &data[..3] != b"ID3" {
            return unsupported("no ID3v2 header");
        }
        let version = data[3];
        let revision = data[4];
        if !(3..=4).contains(&version) {
            return unsupported("an ID3v2 version other than 2.3 and 2.4");
        }
        if data[5] != 0 {
            return unsupported("an ID3v2 tag with flags");
        }
        let tag_size = syncsafe(&data[6..10]);
        let body = data
            .get(10..10 + tag_size as usize)
            .ok_or_else(|| TagError::Corrupt("Does not contain enough tag data.".into()))?;
        let mut frames = Vec::new();
        let mut pos = 0usize;
        while pos + 10 < body.len() {
            if body[pos] == 0 {
                break;
            }
            let raw_id: [u8; 4] = body[pos..pos + 4].try_into().expect("four bytes");
            if !raw_id
                .iter()
                .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit())
            {
                break;
            }
            let size = if version == 4 {
                syncsafe(&body[pos + 4..pos + 8])
            } else {
                u32::from_be_bytes(body[pos + 4..pos + 8].try_into().expect("four bytes"))
            } as usize;
            let flags = &body[pos + 8..pos + 10];
            let start = pos + 10;
            // Past the tag's end, however far, is past it.
            pos = start.saturating_add(size);
            if size == 0 {
                // Kept out of the render (`TagAlterPreservation`).
                continue;
            }
            if flags != [0, 0] {
                return unsupported("an ID3v2 frame with flags");
            }
            if pos > body.len() {
                return unsupported("an ID3v2 frame past its tag");
            }
            if version == 3 && matches!(&raw_id, b"EQUA" | b"RVAD" | b"TRDA" | b"TSIZ") {
                return unsupported("an ID3v2.3 frame TagLib drops");
            }
            let data = &body[start..pos];
            let id = to_v4(raw_id, version);
            if known_unsupported(&id) {
                return unsupported("an ID3v2 frame Unarr does not render");
            }
            if id[0] == b'T' {
                text_room(&id, data, version, room)?;
            }
            room.values(1)?;
            let body = if id == *b"APIC" {
                Body::RawPicture(data)
            } else if id[0] == b'T' {
                Body::Text(Text {
                    raw: Some(data),
                    raw_version: version,
                    raw_encoding: data.first().copied().unwrap_or(0),
                    encoding: UTF8,
                    fields: Vec::new(),
                })
            } else if id == *b"UFID" {
                let zeros = data.iter().filter(|b| **b == 0).count();
                let Some(nul) = data.iter().position(|b| *b == 0).filter(|_| zeros == 1) else {
                    return unsupported("a UFID frame TagLib would not read back");
                };
                Body::Ufid {
                    owner: data[..nul].iter().map(|b| *b as char).collect(),
                    identifier: data[nul + 1..].to_vec(),
                }
            } else {
                Body::Unknown(data)
            };
            frames.push(Frame { id, body });
        }
        let mut tag = Id3v2 {
            version,
            revision,
            tag_size,
            frames,
        };
        if version == 3 {
            tag.merge_v3_date();
        }
        Ok(tag)
    }

    /// `Parse`'s end for ID3v2.3: `TYER` and `TDAT` (and `TIME`) read as
    /// one `TDRC`.
    fn merge_v3_date(&mut self) {
        let Some(tdrc) = self.first_index(b"TDRC") else {
            return;
        };
        let Some(tdat) = self.first_index(b"TDAT") else {
            return;
        };
        let year = self.text_string(tdrc).unwrap_or_default();
        if year.chars().count() != 4 {
            return;
        }
        let mut text = year;
        let dat: Vec<char> = self.text_string(tdat).unwrap_or_default().chars().collect();
        if dat.len() == 4 {
            text.push_str(&format!("-{}{}-{}{}", dat[0], dat[1], dat[2], dat[3]));
            if let Some(time) = self.first_index(b"TIME") {
                let t: Vec<char> = self.text_string(time).unwrap_or_default().chars().collect();
                if t.len() == 4 {
                    text.push_str(&format!("T{}{}:{}{}", t[0], t[1], t[2], t[3]));
                }
                self.remove_frames(b"TIME");
            }
        }
        self.remove_frames(b"TDAT");
        if let Some(i) = self.first_index(b"TDRC") {
            if let Body::Text(t) = &mut self.frames[i].body {
                t.parse(b"TDRC");
                t.raw = None;
                t.fields = vec![text];
            }
        }
    }

    fn first_index(&self, id: &[u8; 4]) -> Option<usize> {
        self.frames
            .iter()
            .position(|f| &f.id == id && matches!(f.body, Body::Text(_)))
    }

    /// `TextInformationFrame.ToString` of frame `i`, parsed.
    fn text_string(&mut self, i: usize) -> Option<String> {
        let id = self.frames[i].id;
        match &mut self.frames[i].body {
            Body::Text(t) => {
                t.parse(&id);
                Some(t.fields.join("; "))
            }
            _ => None,
        }
    }

    /// `GetTextAsString`: the first frame's text, or `None` when empty.
    fn get_text(&mut self, id: &[u8; 4]) -> Option<String> {
        let i = self.first_index(id)?;
        self.text_string(i).filter(|s| !s.is_empty())
    }

    /// `GetTextAsArray`.
    fn get_array(&mut self, id: &[u8; 4]) -> Vec<String> {
        let Some(i) = self.first_index(id) else {
            return Vec::new();
        };
        match &mut self.frames[i].body {
            Body::Text(t) => {
                t.parse(id);
                t.fields.clone()
            }
            _ => Vec::new(),
        }
    }

    /// `GetTextAsUInt32`.
    fn get_number(&mut self, id: &[u8; 4], index: usize) -> u32 {
        let Some(text) = self.get_text(id) else { return 0 };
        let values: Vec<&str> = text.splitn(index + 2, '/').collect();
        values.get(index).and_then(|v| genres::parse_uint(v)).unwrap_or(0)
    }

    fn remove_frames(&mut self, id: &[u8; 4]) {
        self.frames.retain(|f| &f.id != id);
    }

    /// `SetTextFrame`: the first frame of the id gets the text and the
    /// default encoding, or a new one goes last; no text removes them all.
    fn set_text(&mut self, id: &[u8; 4], text: &[&str]) {
        if text.iter().all(|t| t.is_empty()) {
            self.remove_frames(id);
            return;
        }
        let i = match self.first_index(id) {
            Some(i) => i,
            None => {
                self.frames.push(Frame {
                    id: *id,
                    body: Body::Text(Text::new(UTF8)),
                });
                self.frames.len() - 1
            }
        };
        if let Body::Text(t) = &mut self.frames[i].body {
            t.raw = None;
            t.fields = text.iter().map(|s| s.to_string()).collect();
            t.encoding = UTF8;
        }
    }

    fn set_opt(&mut self, id: &[u8; 4], text: Option<&str>) {
        self.set_text(id, text.as_slice());
    }

    /// `SetNumberFrame`.
    fn set_number(&mut self, id: &[u8; 4], number: u32, count: u32, width: usize) {
        if number == 0 && count == 0 {
            self.remove_frames(id);
        } else if count != 0 {
            self.set_text(id, &[&format!("{number:0width$}/{count}")]);
        } else {
            self.set_text(id, &[&format!("{number:0width$}")]);
        }
    }

    /// `UserTextInformationFrame.Get(tag, description, create)`, case
    /// sensitive: each `TXXX` before the match is parsed.
    fn user_text_index(&mut self, description: &str, create: bool) -> Option<usize> {
        for i in 0..self.frames.len() {
            if &self.frames[i].id != b"TXXX" {
                continue;
            }
            if let Body::Text(t) = &mut self.frames[i].body {
                t.parse(b"TXXX");
                if t.fields.first().map(String::as_str) == Some(description) {
                    return Some(i);
                }
            }
        }
        if !create {
            return None;
        }
        let mut t = Text::new(UTF8);
        t.fields = vec![description.to_string()];
        self.frames.push(Frame {
            id: *b"TXXX",
            body: Body::Text(t),
        });
        Some(self.frames.len() - 1)
    }

    /// `SetUserTextAsString`: the text split on `;`, or the frame removed.
    fn set_user_text(&mut self, description: &str, text: Option<&str>) {
        let i = self.user_text_index(description, true).expect("created");
        match text.filter(|t| !t.is_empty()) {
            Some(text) => {
                if let Body::Text(t) = &mut self.frames[i].body {
                    let mut fields = vec![description.to_string()];
                    fields.extend(text.split(';').map(String::from));
                    t.fields = fields;
                }
            }
            None => {
                self.frames.remove(i);
            }
        }
    }

    /// `SetUfidText`.
    fn set_ufid(&mut self, owner: &str, text: Option<&str>) {
        let i = match self
            .frames
            .iter()
            .position(|f| matches!(&f.body, Body::Ufid { owner: o, .. } if o == owner))
        {
            Some(i) => i,
            None => {
                self.frames.push(Frame {
                    id: *b"UFID",
                    body: Body::Ufid {
                        owner: owner.to_string(),
                        identifier: Vec::new(),
                    },
                });
                self.frames.len() - 1
            }
        };
        match text.filter(|t| !t.is_empty()) {
            Some(text) => {
                if let Body::Ufid { identifier, .. } = &mut self.frames[i].body {
                    *identifier = text.as_bytes().to_vec();
                }
            }
            None => {
                self.frames.remove(i);
            }
        }
    }

    /// The `Genres` getter: numbers read as their names.
    fn genres(&mut self) -> Vec<String> {
        self.get_array(b"TCON")
            .into_iter()
            .filter(|g| !g.is_empty())
            .map(|g| genres::text_to_audio(&g).map(String::from).unwrap_or(g))
            .collect()
    }

    /// The `Genres` setter.
    fn set_genres(&mut self, values: &[String]) {
        let mut values: Vec<String> = values.to_vec();
        if NUMERIC_GENRES.load(Ordering::SeqCst) {
            for v in values.iter_mut() {
                let index = genres::audio_to_index(v);
                if index != 255 {
                    *v = index.to_string();
                }
            }
        }
        let refs: Vec<&str> = values.iter().map(String::as_str).collect();
        self.set_text(b"TCON", &refs);
    }

    /// `Render`: the frames, the padding the tag had room for or 1 KiB,
    /// the header. `TMCL` goes (`PerformersRole` was never set).
    fn render(&mut self) -> Vec<u8> {
        self.remove_frames(b"TMCL");
        let version = self.version;
        // The header first, its size written once the rest is.
        let mut out = Vec::with_capacity(self.tag_size as usize + 4096);
        out.extend(b"ID3");
        out.extend([version, self.revision, 0, 0, 0, 0, 0]);
        let start = out.len();
        for i in 0..self.frames.len() {
            let id = self.frames[i].id;
            match &mut self.frames[i].body {
                Body::Text(t) => {
                    // `Render(3)` of a full `TDRC` date: `TYER` and `TDAT`.
                    if version == 3 && &id == b"TDRC" {
                        t.parse(&id);
                        let c: Vec<char> = t.fields.join("; ").chars().collect();
                        if c.len() >= 10 && c[4] == '-' && c[7] == '-' {
                            let encoding = t.encoding;
                            let mut part = |pid: &[u8; 4], s: String| {
                                let mut f = Text::new(encoding);
                                f.fields = vec![s];
                                let fields = f.render(pid, version);
                                push_frame(&mut out, *pid, &[&fields], version);
                            };
                            let at = |r: std::ops::Range<usize>| c[r].iter().collect::<String>();
                            part(b"TYER", at(0..4));
                            part(b"TDAT", format!("{}{}", at(5..7), at(8..10)));
                            if c.len() >= 16 && c[10] == 'T' && c[13] == ':' {
                                part(b"TIME", format!("{}{}", at(11..13), at(14..16)));
                            }
                            continue;
                        }
                    }
                    let fields = t.render(&id, version);
                    push_frame(&mut out, from_v4(id, version), &[&fields], version);
                }
                Body::Ufid { owner, identifier } => {
                    let mut fields = latin1(owner);
                    fields.push(0);
                    push_frame(&mut out, id, &[&fields, identifier], version);
                }
                Body::RawPicture(raw) => push_frame(&mut out, id, &[raw], version),
                Body::NewPicture(p) => {
                    let encoding = correct_encoding(UTF8, version);
                    let mut fields = vec![encoding];
                    fields.extend(latin1(&p.mime));
                    fields.push(0);
                    fields.push(p.kind as u8);
                    fields.extend(encode(&p.description, encoding));
                    fields.extend_from_slice(delimiter(encoding));
                    push_frame(&mut out, id, &[&fields, &p.data], version);
                }
                Body::Unknown(raw) => push_frame(&mut out, from_v4(id, version), &[raw], version),
            }
        }
        let len = out.len() - start;
        let len = if len < self.tag_size as usize {
            self.tag_size as usize
        } else {
            len + 1024
        };
        out.resize(start + len, 0);
        out[start - 4..start].copy_from_slice(&syncsafe_bytes(len as u32));
        out
    }
}

/// `Frame.Render` at the end of `out`: the header, then the fields, in
/// `parts`; no fields, no frame.
fn push_frame(out: &mut Vec<u8>, id: [u8; 4], parts: &[&[u8]], version: u8) {
    let len = parts.iter().map(|p| p.len()).sum::<usize>() as u32;
    if len == 0 {
        return;
    }
    out.extend(id);
    out.extend(if version == 4 {
        syncsafe_bytes(len)
    } else {
        len.to_be_bytes()
    });
    out.extend([0, 0]);
    for part in parts {
        out.extend_from_slice(part);
    }
}

/// `Id3v1.Tag`.
#[derive(Debug, Clone, Default)]
struct Id3v1 {
    title: Option<String>,
    artist: Option<String>,
    album: Option<String>,
    year: Option<String>,
    comment: Option<String>,
    track: u8,
    genre: u8,
}

impl Id3v1 {
    fn new() -> Id3v1 {
        Id3v1 {
            genre: 255,
            ..Default::default()
        }
    }

    /// `StringHandler.Parse`: Latin-1, trimmed, cut at the first NUL.
    fn field(data: &[u8]) -> String {
        let s: String = data.iter().map(|b| *b as char).collect();
        let s = s.trim().to_string();
        match s.find('\0') {
            Some(i) => s[..i].to_string(),
            None => s,
        }
    }

    fn parse(data: &[u8]) -> Id3v1 {
        let mut t = Id3v1 {
            title: Some(Self::field(&data[3..33])),
            artist: Some(Self::field(&data[33..63])),
            album: Some(Self::field(&data[63..93])),
            year: Some(Self::field(&data[93..97])),
            genre: data[127],
            ..Default::default()
        };
        if data[125] == 0 && data[126] != 0 {
            t.comment = Some(Self::field(&data[97..125]));
            t.track = data[126];
        } else {
            t.comment = Some(Self::field(&data[97..127]));
        }
        t
    }

    fn set_genres(&mut self, values: &[String]) {
        self.genre = match values.first() {
            None => 255,
            Some(g) => genres::audio_to_index(g.trim()),
        };
    }

    fn set_year(&mut self, year: u32) {
        self.year = Some(if year > 0 && year < 10000 {
            year.to_string()
        } else {
            String::new()
        });
    }

    fn render(&self) -> Vec<u8> {
        let fixed = |s: &Option<String>, n: usize| {
            let mut b = s.as_deref().map(latin1).unwrap_or_default();
            b.resize(n, 0);
            b
        };
        let mut out = b"TAG".to_vec();
        out.extend(fixed(&self.title, 30));
        out.extend(fixed(&self.artist, 30));
        out.extend(fixed(&self.album, 30));
        out.extend(fixed(&self.year, 4));
        out.extend(fixed(&self.comment, 28));
        out.push(0);
        out.push(self.track);
        out.push(self.genre);
        out
    }

    /// `Tag.CopyTo` from the ID3v2 tag into a new ID3v1 one: the getters
    /// the copy calls, which parse their frames, and what ID3v1 keeps.
    fn copied_from(v2: &mut Id3v2<'_>) -> Id3v1 {
        let mut t = Id3v1::new();
        let title = v2.get_text(b"TIT2");
        t.title = Some(title.map(|s| s.trim().to_string()).unwrap_or_default());
        v2.get_text(b"TIT3");
        v2.user_text_index("Description", false);
        v2.get_array(b"TPE2");
        let performers = v2.get_array(b"TPE1");
        t.artist = Some(performers.join(";"));
        v2.get_array(b"TCOM");
        let album = v2.get_text(b"TALB");
        t.album = Some(album.map(|s| s.trim().to_string()).unwrap_or_default());
        t.comment = Some(String::new());
        let genres = v2.genres();
        t.set_genres(&genres);
        let year = v2
            .get_text(b"TDRC")
            .filter(|y| y.len() >= 4)
            .and_then(|y| y.get(..4).and_then(genres::parse_uint))
            .unwrap_or(0);
        t.set_year(if year > 9999 { 0 } else { year });
        let track = v2.get_number(b"TRCK", 0);
        t.track = if track < 256 { track as u8 } else { 0 };
        v2.get_number(b"TRCK", 1);
        v2.get_number(b"TPOS", 0);
        v2.get_number(b"TPOS", 1);
        for id in [
            b"TBPM", b"TKEY", b"TPUB", b"TSRC", b"TPE4", b"TIT1", b"TPE3", b"TCOP", b"TDTG",
        ] {
            v2.get_text(id);
        }
        t
    }
}

/// The tags of an MPEG file, read from its two ends: its ID3v2 tag (the
/// first `start` bytes) and its ID3v1 one (the last `end_len` bytes); the
/// audio between them is not read.
struct MpegTags {
    id3v2: Option<Vec<u8>>,
    id3v1: Option<Vec<u8>>,
    start: u64,
    end_len: u64,
}

fn read_mpeg(path: &Path, room: &mut Room) -> TagResult<MpegTags> {
    use std::io::{Read, Seek, SeekFrom};
    let mut file = std::fs::File::open(path)?;
    let len = file.metadata()?.len();
    let mut read_at = |at: u64, n: u64| -> std::io::Result<Vec<u8>> {
        let n = n.min(len.saturating_sub(at));
        let mut buf = vec![0u8; n as usize];
        file.seek(SeekFrom::Start(at))?;
        file.read_exact(&mut buf)?;
        Ok(buf)
    };
    let head = read_at(0, 10)?;
    let mut start = 0u64;
    let mut id3v2 = None;
    if head.starts_with(b"ID3") {
        if head.len() < 10 {
            return unsupported("a truncated ID3v2 tag");
        }
        let size = 10 + syncsafe(&head[6..10]) as u64;
        if size > len {
            return Err(TagError::Corrupt("Does not contain enough tag data.".into()));
        }
        room.bytes(size)?;
        id3v2 = Some(read_at(0, size)?);
        start = size;
        let next = read_at(start, 8)?;
        if next.starts_with(b"ID3") || next.starts_with(super::ape::IDENTIFIER) {
            return unsupported("more than one tag at the start");
        }
    } else if head.starts_with(&super::ape::IDENTIFIER[..head.len().min(8)]) && head.len() >= 8 {
        return unsupported("an APE tag at the start");
    }
    let mut end = len;
    let mut id3v1 = None;
    if end >= start + 128 {
        let t = read_at(end - 128, 128)?;
        if &t[..3] == b"TAG" {
            id3v1 = Some(t);
            end -= 128;
        }
    }
    if end >= start + 32 && read_at(end - 32, 8)? == super::ape::IDENTIFIER {
        return unsupported("an APE tag at the end");
    }
    if end >= start + 10 && read_at(end - 10, 3)? == b"3DI" {
        return unsupported("an ID3v2 tag at the end");
    }
    Ok(MpegTags {
        id3v2,
        id3v1,
        start,
        end_len: len - end,
    })
}

/// `AudioTag.Write` on an MPEG file, after `RemoveAllTags` when `scrub`.
pub(super) fn write_mpeg(
    path: &Path,
    tag: &AudioTag,
    picture: Option<Picture<'_>>,
    scrub: bool,
) -> TagResult<()> {
    let mut room = Room::default();
    let parts = read_mpeg(path, &mut room)?;
    // `ReadEnd`: the ID3v1 tag made first, from the ID3v2 tag, then an
    // ID3v2 tag made if there is none (from the ID3v1 tag: only a scrubbed
    // file, whose ID3v1 tag is empty, gets here).
    let (mut v2, mut v1) = if scrub {
        (Id3v2::new(), Id3v1::new())
    } else {
        match (parts.id3v2.as_deref(), parts.id3v1.as_deref()) {
            (Some(v2), Some(v1)) => (Id3v2::parse(v2, &mut room)?, Id3v1::parse(v1)),
            (Some(v2), None) => {
                let mut v2 = Id3v2::parse(v2, &mut room)?;
                let v1 = Id3v1::copied_from(&mut v2);
                (v2, v1)
            }
            (None, None) => (Id3v2::new(), Id3v1::new()),
            (None, Some(_)) => return unsupported("an ID3v1 tag and no ID3v2 tag"),
        }
    };
    apply(&mut v2, &mut v1, tag, picture);
    super::write::rewrite(path, &v2.render(), parts.start, &v1.render(), parts.end_len)
}

fn strs(v: &[String]) -> Vec<&str> {
    v.iter().map(String::as_str).collect()
}

/// The setters `AudioTag.Write` calls on the file's tag (both tags), then
/// its ID3v2 branch.
fn apply<'a>(v2: &mut Id3v2<'a>, v1: &mut Id3v1, t: &AudioTag, picture: Option<Picture<'a>>) {
    v2.set_opt(b"TIT2", t.title.as_deref());
    v1.title = Some(t.title.as_deref().map(str::trim).unwrap_or("").to_string());
    v2.set_text(b"TPE1", &strs(&t.performers));
    v1.artist = Some(t.performers.join(";"));
    v2.set_text(b"TPE2", &strs(&t.album_artists));
    let count = v2.get_number(b"TRCK", 1);
    v2.set_number(b"TRCK", t.track, count, 2);
    v1.track = if t.track < 256 { t.track as u8 } else { 0 };
    let track = v2.get_number(b"TRCK", 0);
    v2.set_number(b"TRCK", track, t.track_count, 1);
    v2.set_opt(b"TALB", t.album.as_deref());
    v1.album = Some(t.album.as_deref().map(str::trim).unwrap_or("").to_string());
    let count = v2.get_number(b"TPOS", 1);
    v2.set_number(b"TPOS", t.disc, count, 1);
    let disc = v2.get_number(b"TPOS", 0);
    v2.set_number(b"TPOS", disc, t.disc_count, 1);
    v2.set_opt(b"TPUB", t.publisher.as_deref());
    v2.set_genres(&t.genres);
    v1.set_genres(&t.genres);
    v2.set_user_text(
        "MusicBrainz Album Release Country",
        t.mb_release_country.as_deref(),
    );
    v2.set_user_text("MusicBrainz Album Status", t.mb_release_status.as_deref());
    v2.set_user_text("MusicBrainz Album Type", t.mb_release_type.as_deref());
    v2.set_user_text("MusicBrainz Album Id", t.mb_release_id.as_deref());
    v2.set_user_text("MusicBrainz Artist Id", t.mb_artist_id.as_deref());
    v2.set_user_text("MusicBrainz Album Artist Id", t.mb_release_artist_id.as_deref());
    v2.set_user_text("MusicBrainz Release Group Id", t.mb_release_group_id.as_deref());
    v2.set_ufid("http://musicbrainz.org", t.mb_track_id.as_deref());
    if let Some(p) = picture {
        v2.remove_frames(b"APIC");
        v2.remove_frames(b"GEOB");
        v2.frames.push(Frame {
            id: *b"APIC",
            body: Body::NewPicture(p),
        });
    }

    // Lidarr's ID3v2 branch.
    NUMERIC_GENRES.store(false, Ordering::SeqCst);
    v2.set_opt(b"TMED", t.media.as_deref());
    let date = |d: Option<chrono::NaiveDate>, f: &str| d.map(|d| d.format(f).to_string());
    if v2.version == 4 {
        v2.remove_frames(b"TYER");
        v2.remove_frames(b"TDAT");
        v2.set_opt(b"TDRC", date(t.date, "%Y-%m-%d").as_deref());
        v2.remove_frames(b"TORY");
        v2.set_opt(b"TDOR", date(t.original_release_date, "%Y-%m-%d").as_deref());
    } else {
        v2.remove_frames(b"TDRC");
        v2.set_opt(b"TYER", t.date.map(|d| d.year().to_string()).as_deref());
        v2.set_opt(b"TDAT", date(t.date, "%d%m").as_deref());
        v2.remove_frames(b"TDOR");
        let year = t.original_release_date.map(|d| d.year().to_string());
        v2.set_opt(b"TORY", year.as_deref());
    }
    v2.set_user_text("MusicBrainz Album Comment", t.mb_album_comment.as_deref());
    v2.set_user_text("MusicBrainz Release Track Id", t.mb_release_track_id.as_deref());
}
