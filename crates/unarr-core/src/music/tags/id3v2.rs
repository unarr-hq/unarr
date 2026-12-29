//! TagLib's `Id3v2.Tag`, read only: the header, the frames Lidarr's fields
//! come from (text, `TXXX`, `UFID`, `APIC`), the conversion of version 2.2
//! and 2.3 frame ids, and the 2.3 date frames folded into `TDRC`.

use super::genres;
use super::{corrupt, try_parse_date, Extras, Room, TagFields, TagResult};
use chrono::NaiveDate;

pub const HEADER_SIZE: usize = 10;

/// `Id3v2.Header`, the fields read.
#[derive(Debug, Clone, Copy)]
pub struct Header {
    pub major: u8,
    pub flags: u8,
    pub tag_size: u32,
}

const FLAG_UNSYNCH: u8 = 0x80;
const FLAG_EXTENDED: u8 = 0x40;
const FLAG_FOOTER: u8 = 0x10;

impl Header {
    /// `new Header(data)`: `ID3`, a version 2 to 4, sizes in synch-safe
    /// bytes.
    pub fn parse(data: &[u8]) -> TagResult<Header> {
        if data.len() < HEADER_SIZE || &data[..3] != b"ID3" {
            return corrupt("Provided data does not start with the file identifier");
        }
        let major = data[3];
        // Version 2.0 and 2.1 do not exist; frame headers of a size TagLib
        // does not know are refused here, as `FrameHeader` refuses them.
        if major < 2 {
            return corrupt("Unsupported tag version.");
        }
        if major > 4 {
            return corrupt("ID3v2 versions newer than ID3v2.4 are not supported.");
        }
        if data[4] == 0xff {
            return corrupt("Version is invalid.");
        }
        let flags = data[5];
        if data[6..10].iter().any(|b| b & 0x80 != 0) {
            return corrupt("One of the bytes in the header was greater than the allowed 128.");
        }
        Ok(Header {
            major,
            flags,
            tag_size: synch_to_uint(&data[6..10]),
        })
    }

    /// `CompleteTagSize`: the header, the tag and the footer.
    pub fn complete_size(&self) -> usize {
        HEADER_SIZE + self.tag_size as usize + if self.flags & FLAG_FOOTER != 0 { 10 } else { 0 }
    }
}

/// `SynchData.ToUInt`.
pub fn synch_to_uint(d: &[u8]) -> u32 {
    d.iter().fold(0u32, |acc, b| (acc << 7) | (*b as u32 & 0x7f))
}

/// `SynchData.ResynchByteVector`: `FF 00` back to `FF`, in place. Returns
/// the length left.
fn resynch(data: &mut [u8]) -> usize {
    let (mut from, mut to) = (0, 0);
    while from < data.len() {
        data[to] = data[from];
        if data[from] == 0xff && data.get(from + 1) == Some(&0) {
            from += 1;
        }
        from += 1;
        to += 1;
    }
    to
}

/// A frame Lidarr reads, its fields parsed.
#[derive(Debug, Clone)]
enum Frame {
    /// A text frame (`T???`), its fields as `TextInformationFrame.Text`.
    Text {
        id: [u8; 4],
        text: Vec<String>,
    },
    /// `TXXX`: the description and the values.
    UserText {
        description: String,
        text: Vec<String>,
    },
    /// `UFID`: owner and identifier.
    Ufid {
        owner: String,
        identifier: Vec<u8>,
    },
    /// `APIC`: the size of the picture data.
    Picture {
        size: usize,
    },
    Other,
}

/// `Id3v2.Tag`.
#[derive(Debug, Clone)]
pub struct Tag {
    pub version: u8,
    frames: Vec<Frame>,
}

/// String types, as the encoding byte names them.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum StringType {
    Latin1,
    Utf16,
    Utf16Be,
    Utf8,
    Utf16Le,
}

impl StringType {
    fn from_byte(b: u8) -> StringType {
        match b {
            1 => StringType::Utf16,
            2 => StringType::Utf16Be,
            3 => StringType::Utf8,
            4 => StringType::Utf16Le,
            _ => StringType::Latin1,
        }
    }
    fn delimiter_len(self) -> usize {
        match self {
            StringType::Latin1 | StringType::Utf8 => 1,
            _ => 2,
        }
    }
}

/// `ByteVector.ToString(type)`: Latin-1, UTF-8 or UTF-16 (the byte order
/// from the BOM, little endian without one), a leading BOM dropped.
pub fn decode(data: &[u8], ty: StringType) -> String {
    let s = match ty {
        StringType::Latin1 => data.iter().map(|b| *b as char).collect(),
        StringType::Utf8 => String::from_utf8_lossy(data).into_owned(),
        StringType::Utf16 => {
            let be = data.len() > 1 && data[0] == 0xfe && data[1] == 0xff;
            utf16(data, be)
        }
        StringType::Utf16Be => utf16(data, true),
        StringType::Utf16Le => utf16(data, false),
    };
    match s.strip_prefix('\u{feff}') {
        Some(rest) => rest.to_string(),
        None => s,
    }
}

fn utf16(data: &[u8], be: bool) -> String {
    let units: Vec<u16> = data
        .chunks(2)
        .map(|c| {
            if c.len() < 2 {
                0xfffd
            } else if be {
                u16::from_be_bytes([c[0], c[1]])
            } else {
                u16::from_le_bytes([c[0], c[1]])
            }
        })
        .collect();
    let s = String::from_utf16_lossy(&units);
    // `Encoding.Unicode.GetString` reads a BOM of the other order as the
    // character U+FFFE; TagLib strips it as a BOM.
    match s.strip_prefix('\u{fffe}') {
        Some(rest) => rest.to_string(),
        None => s,
    }
}

/// `ByteVector.ToStrings(type, offset)`: split on the delimiter, aligned on
/// its width.
pub fn split_strings(data: &[u8], ty: StringType) -> Vec<String> {
    let align = ty.delimiter_len();
    let mut out = Vec::new();
    let mut pos = 0;
    while pos < data.len() {
        let start = pos;
        let mut end = data.len();
        let mut i = start;
        while i + align <= data.len() {
            if data[i..i + align].iter().all(|b| *b == 0) {
                end = i;
                break;
            }
            i += align;
        }
        out.push(if end == start {
            String::new()
        } else {
            decode(&data[start..end], ty)
        });
        pos = end + align;
    }
    out
}

const V2_FRAMES: &[(&[u8; 3], &[u8; 4])] = &[
    (b"BUF", b"RBUF"),
    (b"CNT", b"PCNT"),
    (b"COM", b"COMM"),
    (b"CRA", b"AENC"),
    (b"ETC", b"ETCO"),
    (b"GEO", b"GEOB"),
    (b"IPL", b"TIPL"),
    (b"MCI", b"MCDI"),
    (b"MLL", b"MLLT"),
    (b"PIC", b"APIC"),
    (b"POP", b"POPM"),
    (b"REV", b"RVRB"),
    (b"SLT", b"SYLT"),
    (b"STC", b"SYTC"),
    (b"TAL", b"TALB"),
    (b"TBP", b"TBPM"),
    (b"TCM", b"TCOM"),
    (b"TCO", b"TCON"),
    (b"TCP", b"TCMP"),
    (b"TCR", b"TCOP"),
    (b"TDA", b"TDAT"),
    (b"TIM", b"TIME"),
    (b"TDY", b"TDLY"),
    (b"TEN", b"TENC"),
    (b"TFT", b"TFLT"),
    (b"TKE", b"TKEY"),
    (b"TLA", b"TLAN"),
    (b"TLE", b"TLEN"),
    (b"TMT", b"TMED"),
    (b"TOA", b"TOAL"),
    (b"TOF", b"TOFN"),
    (b"TOL", b"TOLY"),
    (b"TOR", b"TDOR"),
    (b"TOT", b"TOAL"),
    (b"TP1", b"TPE1"),
    (b"TP2", b"TPE2"),
    (b"TP3", b"TPE3"),
    (b"TP4", b"TPE4"),
    (b"TPA", b"TPOS"),
    (b"TPB", b"TPUB"),
    (b"TRC", b"TSRC"),
    (b"TRK", b"TRCK"),
    (b"TSS", b"TSSE"),
    (b"TT1", b"TIT1"),
    (b"TT2", b"TIT2"),
    (b"TT3", b"TIT3"),
    (b"TXT", b"TOLY"),
    (b"TXX", b"TXXX"),
    (b"TYE", b"TDRC"),
    (b"UFI", b"UFID"),
    (b"ULT", b"USLT"),
    (b"WAF", b"WOAF"),
    (b"WAR", b"WOAR"),
    (b"WAS", b"WOAS"),
    (b"WCM", b"WCOM"),
    (b"WCP", b"WCOP"),
    (b"WPB", b"WPUB"),
    (b"WXX", b"WXXX"),
    (b"XRV", b"RVA2"),
];

/// `FrameHeader.ConvertId` towards version 4. `None` for the frames TagLib
/// drops (`EQUA`, `RVAD`, `TRDA`, `TSIZ`); a 2.2 id with no 2.4 name keeps
/// its three letters, padded with a space so that it matches nothing.
fn convert_id(id: &[u8], version: u8) -> Option<[u8; 4]> {
    if version >= 4 {
        return Some([id[0], id[1], id[2], id[3]]);
    }
    if matches!(id, b"EQUA" | b"RVAD" | b"TRDA" | b"TSIZ") {
        return None;
    }
    if version == 2 {
        for (from, to) in V2_FRAMES {
            if &id[..3] == *from {
                return Some(**to);
            }
        }
        return Some([id[0], id[1], id[2], b' ']);
    }
    match id {
        b"TORY" => Some(*b"TDOR"),
        b"TYER" => Some(*b"TDRC"),
        b"XRVA" => Some(*b"RVA2"),
        _ => Some([id[0], id[1], id[2], id[3]]),
    }
}

// Frame flags, as version 4 numbers them.
const F_COMPRESSION: u16 = 0x0008;
const F_ENCRYPTION: u16 = 0x0004;
const F_UNSYNCH: u16 = 0x0002;
const F_DATA_LENGTH: u16 = 0x0001;
const F_GROUPING: u16 = 0x0040;

impl Tag {
    /// `new Id3v2.Tag(file, position)`, from the bytes of the whole tag
    /// (its header first).
    pub(crate) fn parse(mut data: Vec<u8>, room: &mut Room) -> TagResult<Tag> {
        let header = Header::parse(&data)?;
        let mut tag = Tag {
            version: header.major,
            frames: Vec::new(),
        };
        if header.tag_size == 0 {
            return Ok(tag);
        }
        let end = HEADER_SIZE + header.tag_size as usize;
        if data.len() < end {
            return corrupt("Does not contain enough tag data.");
        }
        let mut body = &mut data[HEADER_SIZE..end];
        let full_unsynch = header.major < 4 && header.flags & FLAG_UNSYNCH != 0;
        if full_unsynch {
            let len = resynch(body);
            body = &mut body[..len];
        }
        let frame_header_size = if header.major < 3 { 6 } else { 10 };
        let mut pos = 0usize;
        let mut endpos = body.len().saturating_sub(frame_header_size);
        if header.flags & FLAG_EXTENDED != 0 && body.len() >= 4 {
            // `ExtendedHeader`: its size, synch-safe in 2.4 and counting
            // itself, plain in 2.3 and not counting its four bytes.
            let size = if header.major == 4 {
                synch_to_uint(&body[..4]) as usize
            } else {
                (u32::from_be_bytes([body[0], body[1], body[2], body[3]]) as usize).saturating_add(4)
            };
            if size <= body.len() {
                pos += size;
                endpos = endpos.saturating_sub(size);
            }
        }
        let mut tdrc: Option<usize> = None;
        let mut tdat: Option<usize> = None;
        let mut time: Option<usize> = None;
        while pos < endpos {
            if body[pos] == 0 {
                break;
            }
            let hdr = &body[pos..(pos + frame_header_size).min(body.len())];
            let (raw_id, size, flags): (&[u8], u32, u16) = match header.major {
                2 => (&hdr[..3], u32::from_be_bytes([0, hdr[3], hdr[4], hdr[5]]), 0),
                3 => (
                    &hdr[..4],
                    u32::from_be_bytes([hdr[4], hdr[5], hdr[6], hdr[7]]),
                    ((((hdr[8] as u16) << 7) & 0x7000)
                        | (((hdr[9] as u16) >> 4) & 0x000c)
                        | (((hdr[9] as u16) << 1) & 0x0040)),
                ),
                _ => (
                    &hdr[..4],
                    synch_to_uint(&hdr[4..8]),
                    u16::from_be_bytes([hdr[8], hdr[9]]),
                ),
            };
            let frame_start = pos;
            // A size past the tag's end counts as one that reaches it: added
            // as it is, it would wrap on a 32-bit build.
            let size = (size as usize).min(body.len());
            pos += frame_header_size + size;
            let Some(id) = convert_id(raw_id, header.major) else {
                // `NotImplementedException`: skipped.
                continue;
            };
            if !raw_id
                .iter()
                .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit())
            {
                break;
            }
            let mut flags = flags;
            if full_unsynch {
                flags &= !F_UNSYNCH;
            }
            if size == 0 || flags & (F_COMPRESSION | F_ENCRYPTION) != 0 {
                continue;
            }
            // `Frame.FieldData`.
            let mut data_offset = frame_start + frame_header_size;
            let mut data_len = size as isize;
            if flags & (F_COMPRESSION | F_DATA_LENGTH) != 0 {
                data_offset += 4;
                data_len -= 4;
            }
            if flags & F_GROUPING != 0 {
                // TagLib's test is inverted: a frame with a grouping
                // identity throws, and the whole tag with it.
                return corrupt("Frame data incomplete.");
            }
            let avail = body.len() as isize - data_offset as isize;
            let data_len = data_len.min(avail);
            if data_len < 0 {
                return corrupt("Frame size less than zero.");
            }
            let mut field = &mut body[data_offset..data_offset + data_len as usize];
            if flags & F_UNSYNCH != 0 {
                let len = resynch(field);
                field = &mut field[..len];
            }
            let frame = parse_frame(&id, field, header.major, room)?;
            if matches!(frame, Frame::Other) {
                continue;
            }
            if header.major < 4 {
                if let Frame::Text { id, .. } = &frame {
                    match id {
                        b"TDRC" if tdrc.is_none() => tdrc = Some(tag.frames.len()),
                        b"TDAT" if tdat.is_none() => tdat = Some(tag.frames.len()),
                        b"TIME" if time.is_none() => time = Some(tag.frames.len()),
                        _ => {}
                    }
                }
            }
            tag.frames.push(frame);
        }
        tag.fold_dates(tdrc, tdat, time);
        Ok(tag)
    }

    /// 2.3's `TYER` (now `TDRC`) with `TDAT` and `TIME`, as TagLib folds
    /// them: `yyyy-DD-MM[THH:mm]`, day before month, as `TDAT` holds them.
    fn fold_dates(&mut self, tdrc: Option<usize>, tdat: Option<usize>, time: Option<usize>) {
        let (Some(tdrc), Some(tdat)) = (tdrc, tdat) else {
            return;
        };
        let year = self.text_of(tdrc);
        if year.chars().count() != 4 {
            return;
        }
        let mut text = year;
        let tdat_text = self.text_of(tdat);
        if tdat_text.chars().count() == 4 {
            let c: Vec<char> = tdat_text.chars().collect();
            text.push('-');
            text.extend(&c[0..2]);
            text.push('-');
            text.extend(&c[2..4]);
            if let Some(time) = time {
                let t: Vec<char> = self.text_of(time).chars().collect();
                if t.len() == 4 {
                    text.push('T');
                    text.extend(&t[0..2]);
                    text.push(':');
                    text.extend(&t[2..4]);
                }
            }
            self.remove_frames(b"TIME");
        }
        self.remove_frames(b"TDAT");
        if let Some(Frame::Text { text: t, .. }) = self
            .frames
            .iter_mut()
            .find(|f| matches!(f, Frame::Text { id, .. } if id == b"TDRC"))
        {
            *t = vec![text];
        }
    }

    fn text_of(&self, index: usize) -> String {
        match &self.frames[index] {
            Frame::Text { text, .. } => text.join("; "),
            _ => String::new(),
        }
    }

    fn remove_frames(&mut self, ident: &[u8; 4]) {
        self.frames
            .retain(|f| !matches!(f, Frame::Text { id, .. } if id == ident));
    }

    fn text_frame(&self, ident: &[u8; 4]) -> Option<&Vec<String>> {
        self.frames.iter().find_map(|f| match f {
            Frame::Text { id, text } if id == ident => Some(text),
            _ => None,
        })
    }

    /// `GetTextAsString`: the fields joined by `; `, null when empty.
    pub fn text(&self, ident: &[u8; 4]) -> Option<String> {
        let s = self.text_frame(ident)?.join("; ");
        if s.is_empty() {
            None
        } else {
            Some(s)
        }
    }

    fn text_array(&self, ident: &[u8; 4]) -> Vec<String> {
        self.text_frame(ident).cloned().unwrap_or_default()
    }

    /// `GetTextAsUInt32`: the field `index` of `n/m`.
    fn text_uint(&self, ident: &[u8; 4], index: usize) -> u32 {
        let Some(text) = self.text(ident) else {
            return 0;
        };
        let values: Vec<&str> = text.splitn(index + 2, '/').collect();
        if values.len() < index + 1 {
            return 0;
        }
        genres::parse_uint(values[index]).unwrap_or(0)
    }

    /// `UserTextInformationFrame.Get(...)?.Text`: the values of the first
    /// `TXXX` of that description.
    fn user_text_frame(&self, description: &str, case_sensitive: bool) -> Option<&Vec<String>> {
        self.frames.iter().find_map(|f| match f {
            Frame::UserText { description: d, text } => {
                let same = if case_sensitive {
                    d == description
                } else {
                    d.to_lowercase() == description.to_lowercase()
                };
                same.then_some(text)
            }
            _ => None,
        })
    }

    /// `GetUserTextAsString`: the values joined by `;`, null when empty.
    pub fn user_text(&self, description: &str, case_sensitive: bool) -> Option<String> {
        let s = self.user_text_frame(description, case_sensitive)?.join(";");
        if s.is_empty() {
            None
        } else {
            Some(s)
        }
    }

    fn ufid(&self, owner: &str) -> Option<String> {
        self.frames.iter().find_map(|f| match f {
            Frame::Ufid { owner: o, identifier } if o == owner => {
                let s = String::from_utf8_lossy(identifier).into_owned();
                if s.is_empty() {
                    None
                } else {
                    Some(s)
                }
            }
            _ => None,
        })
    }

    /// The generic properties of TagLib's `Id3v2.Tag`.
    pub fn fields(&self) -> TagFields {
        let genres = self
            .text_array(b"TCON")
            .into_iter()
            .filter(|g| !g.is_empty())
            .map(|g| genres::text_to_audio(&g).map(str::to_string).unwrap_or(g))
            .collect();
        TagFields {
            title: self.text(b"TIT2"),
            performers: self.text_array(b"TPE1"),
            album_artists: self.text_array(b"TPE2"),
            album: self.text(b"TALB"),
            track: self.text_uint(b"TRCK", 0),
            track_count: self.text_uint(b"TRCK", 1),
            disc: self.text_uint(b"TPOS", 0),
            disc_count: self.text_uint(b"TPOS", 1),
            year: self
                .text(b"TDRC")
                .filter(|t| t.chars().count() >= 4)
                .and_then(|t| genres::parse_uint(&t.chars().take(4).collect::<String>()))
                .unwrap_or(0),
            publisher: self.text(b"TPUB"),
            genres,
            picture_sizes: self
                .frames
                .iter()
                .filter_map(|f| match f {
                    Frame::Picture { size } => Some(*size),
                    _ => None,
                })
                .collect(),
            mb_release_country: self.user_text("MusicBrainz Album Release Country", false),
            mb_release_status: self.user_text("MusicBrainz Album Status", false),
            mb_release_type: self.user_text("MusicBrainz Album Type", false),
            mb_release_id: self.user_text("MusicBrainz Album Id", false),
            mb_artist_id: self.user_text("MusicBrainz Artist Id", false),
            mb_release_artist_id: self.user_text("MusicBrainz Album Artist Id", false),
            mb_release_group_id: self.user_text("MusicBrainz Release Group Id", false),
            mb_track_id: self.ufid("http://musicbrainz.org"),
        }
    }

    /// `AudioTag.Read`'s ID3v2 branch.
    pub fn extras(&self) -> Extras {
        Extras {
            media: self.text(b"TMED"),
            date: self.read_date(b"TDRC"),
            original_date: self.read_date(b"TDOR"),
            publisher: None,
            album_comment: exclusive(self.user_text_frame("MusicBrainz Album Comment", false)),
            release_track_id: exclusive(self.user_text_frame("MusicBrainz Release Track Id", false)),
            release_status: None,
            release_type: None,
        }
    }

    /// `ReadId3Date`.
    fn read_date(&self, ident: &[u8; 4]) -> Option<NaiveDate> {
        let date = self.text(ident);
        if self.version == 4 {
            return date.as_deref().and_then(try_parse_date);
        }
        let date = date?;
        if ident == b"TDRC" {
            // `yyyy-dd-MM`, exactly.
            return NaiveDate::parse_from_str(&date, "%Y-%d-%m")
                .ok()
                .filter(|_| date.len() == 10);
        }
        let year: i32 = date.trim().parse().ok()?;
        let max = chrono::Utc::now()
            .format("%Y")
            .to_string()
            .parse::<i32>()
            .unwrap_or(9999)
            + 1;
        if (1860..=max).contains(&year) {
            NaiveDate::from_ymd_opt(year, 1, 1)
        } else {
            None
        }
    }
}

/// `ExclusiveOrDefault`: the one value, null for none or several.
pub fn exclusive(values: Option<&Vec<String>>) -> Option<String> {
    match values {
        Some(v) if v.len() == 1 => Some(v[0].clone()),
        _ => None,
    }
}

/// The room a text frame's fields take, asked before it is parsed.
pub(crate) fn text_room(id: &[u8; 4], data: &[u8], version: u8, room: &mut Room) -> TagResult<()> {
    let Some((encoding, text)) = data.split_first() else {
        return Ok(());
    };
    let separators: &[u8] = if version > 3 || id == b"TXXX" {
        b"\0"
    } else {
        b"/;("
    };
    room.text(text, StringType::from_byte(*encoding).delimiter_len(), separators)
}

fn parse_frame(id: &[u8; 4], data: &[u8], version: u8, room: &mut Room) -> TagResult<Frame> {
    if data.is_empty() {
        return Ok(Frame::Other);
    }
    if id[0] == b'T' {
        text_room(id, data, version, room)?;
    }
    if id == b"TXXX" {
        let mut fields = text_fields(id, data, version);
        if fields.is_empty() {
            return Ok(Frame::UserText {
                description: String::new(),
                text: Vec::new(),
            });
        }
        let description = fields.remove(0);
        return Ok(Frame::UserText {
            description,
            text: fields,
        });
    }
    if id[0] == b'T' {
        return Ok(Frame::Text {
            id: *id,
            text: text_fields(id, data, version),
        });
    }
    if id == b"UFID" {
        // The owner, Latin-1 up to a NUL, then the identifier.
        let Some(nul) = data.iter().position(|b| *b == 0) else {
            return Ok(Frame::Other);
        };
        room.text(data, 1, b"")?;
        return Ok(Frame::Ufid {
            owner: decode(&data[..nul], StringType::Latin1),
            identifier: data[nul + 1..].to_vec(),
        });
    }
    if id == b"APIC" {
        room.values(1)?;
        return Ok(picture(data, version).map_or(Frame::Other, |size| Frame::Picture { size }));
    }
    Ok(Frame::Other)
}

/// The fields of an ID3v2.3 text frame's text: up to its first NUL, split
/// for the frames that hold a list.
pub(super) fn split_v3_text(id: &[u8; 4], value: &str) -> Vec<String> {
    let mut rest = value.split('\0').next().unwrap_or_default();
    let mut fields: Vec<String> = Vec::new();
    if matches!(
        id,
        b"TCOM"
            | b"TEXT"
            | b"TMCL"
            | b"TOLY"
            | b"TOPE"
            | b"TSOC"
            | b"TSOP"
            | b"TSO2"
            | b"TPE1"
            | b"TPE2"
            | b"TPE3"
            | b"TPE4"
    ) {
        fields.extend(rest.split('/').map(str::to_string));
    } else if id == b"TCON" {
        while rest.len() > 1 && rest.starts_with('(') {
            let Some(closing) = rest.find(')') else {
                break;
            };
            let number = &rest[1..closing];
            rest = rest[closing + 1..].trim_start_matches(['/', ' ']);
            if let Some(after) = genres::text_to_audio(number).and_then(|text| rest.strip_prefix(text)) {
                rest = after.trim_start_matches(['/', ' ']);
            }
            fields.push(number.to_string());
        }
        if !rest.is_empty() {
            fields.extend(rest.split(['/', ';']).map(str::to_string));
        }
    } else {
        fields.push(rest.to_string());
    }
    fields
}

/// `TextInformationFrame.ParseRawData`.
fn text_fields(id: &[u8; 4], data: &[u8], version: u8) -> Vec<String> {
    let ty = StringType::from_byte(data[0]);
    let delim = ty.delimiter_len();
    let mut fields: Vec<String> = Vec::new();
    if version > 3 || id == b"TXXX" {
        fields = split_strings(&data[1..], ty);
    } else if data.len() > 1 && !data[1..].iter().take(delim).all(|b| *b == 0) {
        fields = split_v3_text(id, &decode(&data[1..], ty));
    }
    while fields.last().is_some_and(|f| f.is_empty()) {
        fields.pop();
    }
    fields
}

/// `AttachmentFrame`'s data size: after the encoding, the MIME type (three
/// letters in 2.2), the picture type and the description.
fn picture(data: &[u8], version: u8) -> Option<usize> {
    let ty = StringType::from_byte(data[0]);
    let mut pos = 1;
    if version == 2 {
        pos += 3;
    } else {
        let nul = data[pos..].iter().position(|b| *b == 0)?;
        pos += nul + 1;
    }
    pos += 1; // picture type
    let align = ty.delimiter_len();
    let mut i = pos;
    loop {
        if i + align > data.len() {
            return None;
        }
        if data[i..i + align].iter().all(|b| *b == 0) {
            break;
        }
        i += align;
    }
    let start = i + align;
    Some(data.len().saturating_sub(start))
}
