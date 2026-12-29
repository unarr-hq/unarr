//! TagLib's `Ogg.XiphComment`: the Vorbis comments FLAC files carry.

use super::genres;
use super::{try_parse_date, Extras, Room, TagFields, TagResult};

/// `XiphComment`: the fields by upper-case key, in their first order.
#[derive(Debug, Clone, Default)]
pub struct Comment {
    fields: Vec<(String, Vec<String>)>,
    /// The position of each key in `fields`: a million entries stay linear.
    index: std::collections::HashMap<String, usize>,
}

impl Comment {
    /// `XiphComment.Parse`: the vendor, then `KEY=value` entries.
    pub(crate) fn parse(data: &[u8], room: &mut Room) -> TagResult<Comment> {
        let mut c = Comment::default();
        let le = |i: usize| -> Option<usize> {
            data.get(i..)?
                .get(..4)
                .map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]) as usize)
        };
        let Some(vendor_len) = le(0) else { return Ok(c) };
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
            let key = entry[..eq].to_uppercase();
            let value = entry[eq + 1..].to_string();
            match c.index.get(&key) {
                Some(i) => c.fields[*i].1.push(value),
                None => {
                    c.index.insert(key.clone(), c.fields.len());
                    c.fields.push((key, vec![value]));
                }
            }
        }
        Ok(c)
    }

    /// `GetField`.
    pub fn field(&self, key: &str) -> Vec<String> {
        self.index
            .get(&key.to_uppercase())
            .map(|i| self.fields[*i].1.clone())
            .unwrap_or_default()
    }

    /// `GetFirstField`.
    pub fn first(&self, key: &str) -> Option<String> {
        self.field(key).into_iter().next()
    }

    /// `GetField(key).ExclusiveOrDefault()`.
    pub fn exclusive(&self, key: &str) -> Option<String> {
        let v = self.field(key);
        if v.len() == 1 {
            v.into_iter().next()
        } else {
            None
        }
    }

    fn number(&self, key: &str, index: usize) -> Option<u32> {
        let text = self.first(key)?;
        text.split('/').nth(index).and_then(genres::parse_uint)
    }

    pub fn fields(&self) -> TagFields {
        let mut album_artists = self.field("ALBUMARTIST");
        if album_artists.is_empty() {
            album_artists = self.field("ALBUM ARTIST");
        }
        if album_artists.is_empty() {
            album_artists = self.field("ENSEMBLE");
        }
        let join = |key: &str| {
            let v = self.field(key);
            if v.is_empty() {
                None
            } else {
                Some(v.join("/"))
            }
        };
        TagFields {
            title: self.first("TITLE"),
            performers: self.field("ARTIST"),
            album_artists,
            album: self.first("ALBUM"),
            track: self.number("TRACKNUMBER", 0).unwrap_or(0),
            track_count: self
                .first("TRACKTOTAL")
                .and_then(|t| genres::parse_uint(&t))
                .or_else(|| self.number("TRACKNUMBER", 1))
                .unwrap_or(0),
            disc: self.number("DISCNUMBER", 0).unwrap_or(0),
            disc_count: self
                .first("DISCTOTAL")
                .and_then(|t| genres::parse_uint(&t))
                .or_else(|| self.number("DISCNUMBER", 1))
                .unwrap_or(0),
            year: self
                .first("DATE")
                .and_then(|t| {
                    let t: String = if t.chars().count() > 4 {
                        t.chars().take(4).collect()
                    } else {
                        t
                    };
                    genres::parse_uint(&t)
                })
                .unwrap_or(0),
            publisher: self.first("ORGANIZATION"),
            genres: self.field("GENRE"),
            picture_sizes: Vec::new(),
            mb_release_country: self.first("RELEASECOUNTRY"),
            mb_release_status: self.first("MUSICBRAINZ_ALBUMSTATUS"),
            mb_release_type: self.first("MUSICBRAINZ_ALBUMTYPE"),
            mb_release_id: self.first("MUSICBRAINZ_ALBUMID"),
            mb_artist_id: join("MUSICBRAINZ_ARTISTID"),
            mb_release_artist_id: join("MUSICBRAINZ_ALBUMARTISTID"),
            mb_release_group_id: self.first("MUSICBRAINZ_RELEASEGROUPID"),
            mb_track_id: self.first("MUSICBRAINZ_TRACKID"),
        }
    }

    /// `AudioTag.Read`'s Xiph branch.
    pub fn extras(&self) -> Extras {
        Extras {
            media: self.exclusive("MEDIA"),
            date: self.exclusive("DATE").as_deref().and_then(try_parse_date),
            original_date: self.exclusive("ORIGINALDATE").as_deref().and_then(try_parse_date),
            publisher: Some(self.exclusive("LABEL")),
            album_comment: self.exclusive("MUSICBRAINZ_ALBUMCOMMENT"),
            release_track_id: self.exclusive("MUSICBRAINZ_RELEASETRACKID"),
            release_status: self.exclusive("RELEASESTATUS"),
            release_type: self.exclusive("RELEASETYPE"),
        }
    }
}
