//! TagLib's `Ape.Tag`: the APEv2 tag WavPack and Monkey's Audio files end
//! with, sometimes found on MP3s.

use super::genres;
use super::id3v2::{split_strings, StringType};
use super::{corrupt, try_parse_date, Extras, Room, TagFields, TagResult};

pub const FOOTER_SIZE: usize = 32;
pub const IDENTIFIER: &[u8; 8] = b"APETAGEX";

const HEADER_PRESENT: u32 = 1 << 31;
const IS_HEADER: u32 = 1 << 29;

/// `Ape.Footer`.
#[derive(Debug, Clone, Copy)]
pub struct Footer {
    pub tag_size: u32,
    pub item_count: u32,
    pub flags: u32,
}

impl Footer {
    pub fn parse(data: &[u8]) -> TagResult<Footer> {
        if data.len() < FOOTER_SIZE || &data[..8] != IDENTIFIER {
            return corrupt("Provided data does not start with File Identifier");
        }
        let le = |i: usize| u32::from_le_bytes([data[i], data[i + 1], data[i + 2], data[i + 3]]);
        Ok(Footer {
            tag_size: le(12),
            item_count: le(16),
            flags: le(20),
        })
    }
    pub fn is_header(&self) -> bool {
        self.flags & IS_HEADER != 0
    }
    /// `CompleteTagSize`: the items and the footer, and the header if there
    /// is one.
    pub fn complete_size(&self) -> usize {
        (self.tag_size as usize).saturating_add(if self.flags & HEADER_PRESENT != 0 {
            FOOTER_SIZE
        } else {
            0
        })
    }
}

#[derive(Debug, Clone)]
struct Item {
    key: String,
    binary: bool,
    text: Vec<String>,
    /// The size of a binary item's data after its file name, as a picture
    /// has one.
    picture: Option<usize>,
}

/// `Ape.Tag`.
#[derive(Debug, Clone, Default)]
pub struct Tag {
    items: Vec<Item>,
}

const PICTURE_ITEMS: &[&str] = &[
    "Cover Art (other)",
    "Cover Art (icon)",
    "Cover Art (other icon)",
    "Cover Art (front)",
    "Cover Art (back)",
    "Cover Art (leaflet)",
    "Cover Art (media)",
    "Cover Art (lead)",
    "Cover Art (artist)",
    "Cover Art (conductor)",
    "Cover Art (band)",
    "Cover Art (composer)",
    "Cover Art (lyricist)",
    "Cover Art (studio)",
    "Cover Art (recording)",
    "Cover Art (performance)",
    "Cover Art (movie scene)",
    "Cover Art (colored fish)",
    "Cover Art (illustration)",
    "Cover Art (band logo)",
    "Cover Art (publisher logo)",
    "Embedded Object",
];

impl Tag {
    /// The tag whose footer ends at `footer_end` in `data`.
    pub(crate) fn parse_at_footer(data: &[u8], footer_start: usize, room: &mut Room) -> TagResult<Tag> {
        let footer = Footer::parse(&data[footer_start..])?;
        let items_len = (footer.tag_size as usize).saturating_sub(FOOTER_SIZE);
        if footer_start < items_len {
            return corrupt("Does not contain enough tag data.");
        }
        let items = &data[footer_start - items_len..footer_start];
        let mut tag = Tag::default();
        let mut pos = 0usize;
        for _ in 0..footer.item_count {
            if pos + 9 > items.len() {
                break;
            }
            let le = |i: usize| u32::from_le_bytes([items[i], items[i + 1], items[i + 2], items[i + 3]]);
            let size = le(pos) as usize;
            let flags = le(pos + 4);
            let Some(nul) = items[pos + 8..].iter().position(|b| *b == 0) else {
                break;
            };
            let key = String::from_utf8_lossy(&items[pos + 8..pos + 8 + nul]).into_owned();
            let value_start = pos + 8 + nul + 1;
            if size > items.len() - value_start {
                break;
            }
            let value = &items[value_start..value_start + size];
            let binary = (flags >> 1) & 3 == 1;
            room.text(key.as_bytes(), 1, b"")?;
            if !binary {
                room.text(value, 1, b"\0")?;
            }
            tag.items.push(Item {
                key,
                binary,
                text: if binary {
                    Vec::new()
                } else {
                    split_strings(value, StringType::Utf8)
                },
                picture: if binary {
                    value.iter().position(|b| *b == 0).map(|n| size - n - 1)
                } else {
                    None
                },
            });
            pos = value_start + size;
        }
        Ok(tag)
    }

    fn item(&self, key: &str) -> Option<&Item> {
        let k = key.to_lowercase();
        self.items.iter().find(|i| i.key.to_lowercase() == k)
    }

    /// `GetItem(key)?.ToString()`: the values joined by `, `.
    pub fn string(&self, key: &str) -> Option<String> {
        let i = self.item(key)?;
        if i.binary {
            return None;
        }
        Some(i.text.join(", "))
    }

    fn strings(&self, key: &str) -> Vec<String> {
        match self.item(key) {
            Some(i) if !i.binary => i.text.clone(),
            _ => Vec::new(),
        }
    }

    fn uint(&self, key: &str, index: usize) -> u32 {
        let Some(text) = self.string(key) else { return 0 };
        let values: Vec<&str> = text.splitn(index + 2, '/').collect();
        if values.len() < index + 1 {
            return 0;
        }
        genres::parse_uint(values[index]).unwrap_or(0)
    }

    pub fn fields(&self) -> TagFields {
        let mut album_artists = self.strings("Album Artist");
        if album_artists.is_empty() {
            album_artists = self.strings("AlbumArtist");
        }
        let year = self
            .string("Year")
            .filter(|t| !t.is_empty())
            .and_then(|t| {
                genres::parse_uint(&t).or_else(|| {
                    (t.chars().count() >= 4)
                        .then(|| genres::parse_uint(&t.chars().take(4).collect::<String>()))
                        .flatten()
                })
            })
            .unwrap_or(0);
        let picture_sizes = self
            .items
            .iter()
            .filter(|i| PICTURE_ITEMS.iter().any(|p| p.eq_ignore_ascii_case(&i.key)))
            .filter_map(|i| i.picture)
            .collect();
        TagFields {
            title: self.string("Title"),
            performers: self.strings("Artist"),
            album_artists,
            album: self.string("Album"),
            track: self.uint("Track", 0),
            track_count: self.uint("Track", 1),
            disc: self.uint("Disc", 0),
            disc_count: self.uint("Disc", 1),
            year,
            publisher: None,
            genres: self.strings("Genre"),
            picture_sizes,
            mb_release_country: self.string("RELEASECOUNTRY"),
            mb_release_status: self.string("MUSICBRAINZ_ALBUMSTATUS"),
            mb_release_type: self.string("MUSICBRAINZ_ALBUMTYPE"),
            mb_release_id: self.string("MUSICBRAINZ_ALBUMID"),
            mb_artist_id: self.string("MUSICBRAINZ_ARTISTID"),
            mb_release_artist_id: self.string("MUSICBRAINZ_ALBUMARTISTID"),
            mb_release_group_id: self.string("MUSICBRAINZ_RELEASEGROUPID"),
            mb_track_id: self.string("MUSICBRAINZ_TRACKID"),
        }
    }

    /// `AudioTag.Read`'s APE branch.
    pub fn extras(&self) -> Extras {
        Extras {
            media: self.string("Media"),
            date: self.string("Year").as_deref().and_then(try_parse_date),
            original_date: self.string("Original Date").as_deref().and_then(try_parse_date),
            publisher: Some(self.string("Label")),
            album_comment: self.string("MUSICBRAINZ_ALBUMCOMMENT"),
            release_track_id: self.string("MUSICBRAINZ_RELEASETRACKID"),
            release_status: None,
            release_type: None,
        }
    }
}
