//! What a torrent is known by: the SHA-1 of its bencoded `info` dictionary,
//! read from a `.torrent` file or a magnet link, after the originals'
//! `TorrentFileInfoReader` (MonoTorrent) and `MagnetLink.Parse`.

use ring::digest::{digest, SHA1_FOR_LEGACY_USE_ONLY};

/// The info hash of a `.torrent` file, upper-case hex, or `None` when the
/// bytes are not a bencoded dictionary with an `info` entry.
pub fn info_hash(torrent: &[u8]) -> Option<String> {
    let (start, end) = info_span(torrent)?;
    Some(hex_upper(
        digest(&SHA1_FOR_LEGACY_USE_ONLY, &torrent[start..end]).as_ref(),
    ))
}

/// The torrent's name and total length, for mocks and messages.
pub fn summary(torrent: &[u8]) -> Option<(String, i64)> {
    let (info, _) = info_span(torrent)?;
    let (name, _) = bytes_at(torrent, find(torrent, info, b"name")?.0)?;
    let length = |dict: usize| Some(int_at(torrent, find(torrent, dict, b"length")?.0)?.0);
    let files = || {
        let (mut i, _) = find(torrent, info, b"files")?;
        if torrent[i] != b'l' {
            return None;
        }
        i += 1;
        let mut sum = 0;
        while *torrent.get(i)? != b'e' {
            sum += length(i).unwrap_or(0);
            i = skip(torrent, i, 0)?;
        }
        Some(sum)
    };
    Some((
        String::from_utf8_lossy(name).into_owned(),
        length(info).or_else(files).unwrap_or(0),
    ))
}

/// The info hash a magnet link names (`xt=urn:btih:`), upper-case hex; a
/// base32 hash is converted. `None` when the link carries none.
pub fn magnet_info_hash(magnet: &str) -> Option<String> {
    let query = magnet.strip_prefix("magnet:?")?;
    for pair in query.split('&') {
        let Some(xt) = pair.strip_prefix("xt=") else {
            continue;
        };
        let Some(hash) = xt.strip_prefix("urn:btih:") else {
            continue;
        };
        if hash.len() == 40 && hash.chars().all(|c| c.is_ascii_hexdigit()) {
            return Some(hash.to_ascii_uppercase());
        }
        if hash.len() == 32 {
            if let Some(bytes) = base32_decode(hash) {
                return Some(hex_upper(&bytes));
            }
        }
    }
    None
}

/// The `dn` (display name) of a magnet link, when it carries one.
pub fn magnet_display_name(magnet: &str) -> Option<String> {
    let query = magnet.strip_prefix("magnet:?")?;
    query
        .split('&')
        .find_map(|pair| pair.strip_prefix("dn="))
        .map(|dn| percent_decode(dn).replace('+', " "))
}

fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let Ok(v) = u8::from_str_radix(&s[i + 1..i + 3], 16) {
                out.push(v);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn hex_upper(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02X}")).collect()
}

fn base32_decode(s: &str) -> Option<Vec<u8>> {
    const ALPHABET: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ234567";
    let mut bits: u64 = 0;
    let mut count = 0;
    let mut out = Vec::new();
    for c in s.bytes() {
        let v = ALPHABET.iter().position(|a| *a == c.to_ascii_uppercase())? as u64;
        bits = (bits << 5) | v;
        count += 5;
        if count >= 8 {
            out.push((bits >> (count - 8)) as u8);
            count -= 8;
            bits &= (1 << count) - 1;
        }
    }
    Some(out)
}

/// Where the top-level `info` value starts and ends.
fn info_span(data: &[u8]) -> Option<(usize, usize)> {
    find(data, 0, b"info")
}

/// Where the value of `key` starts and ends in the dictionary at `i`.
fn find(data: &[u8], i: usize, key: &[u8]) -> Option<(usize, usize)> {
    if data.get(i) != Some(&b'd') {
        return None;
    }
    let mut i = i + 1;
    while *data.get(i)? != b'e' {
        let (name, start) = bytes_at(data, i)?;
        let end = skip(data, start, 0)?;
        if name == key {
            return Some((start, end));
        }
        i = end;
    }
    None
}

/// The integer at `i`, and where it ends.
fn int_at(data: &[u8], i: usize) -> Option<(i64, usize)> {
    if data.get(i) != Some(&b'i') {
        return None;
    }
    let end = i + data[i..].iter().position(|b| *b == b'e')?;
    let n = std::str::from_utf8(&data[i + 1..end]).ok()?.parse().ok()?;
    Some((n, end + 1))
}

/// The byte string at `i`, and where it ends.
fn bytes_at(data: &[u8], i: usize) -> Option<(&[u8], usize)> {
    if !data.get(i)?.is_ascii_digit() {
        return None;
    }
    let colon = i + data[i..].iter().position(|b| *b == b':')?;
    let len: usize = std::str::from_utf8(&data[i..colon]).ok()?.parse().ok()?;
    let start = colon + 1;
    let end = start.checked_add(len)?;
    Some((data.get(start..end)?, end))
}

/// Nesting a torrent file never needs; deeper input is hostile and would
/// overflow the stack of a recursive parser.
const MAX_DEPTH: usize = 128;

/// Where the value at `i` ends, `None` when it is not a whole one. Nothing
/// of it is kept: a file of tiny values would take many times its size.
fn skip(data: &[u8], i: usize, depth: usize) -> Option<usize> {
    if depth > MAX_DEPTH {
        return None;
    }
    match *data.get(i)? {
        b'i' => Some(int_at(data, i)?.1),
        kind @ (b'l' | b'd') => {
            let mut j = i + 1;
            while *data.get(j)? != b'e' {
                if kind == b'd' {
                    j = bytes_at(data, j)?.1;
                }
                j = skip(data, j, depth + 1)?;
            }
            Some(j + 1)
        }
        _ => Some(bytes_at(data, i)?.1),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hashes_the_info_dictionary() {
        let torrent = b"d8:announce3:url4:infod6:lengthi7e4:name5:a.mkv12:piece lengthi1e6:pieces0:ee";
        let (start, end) = info_span(torrent).unwrap();
        assert_eq!(
            &torrent[start..end],
            b"d6:lengthi7e4:name5:a.mkv12:piece lengthi1e6:pieces0:e".as_slice()
        );
        let hash = info_hash(torrent).unwrap();
        assert_eq!(hash.len(), 40);
        assert_eq!(hash, hash.to_ascii_uppercase());
        assert_eq!(summary(torrent), Some(("a.mkv".into(), 7)));
        assert_eq!(info_hash(b"not a torrent"), None);
        assert_eq!(info_hash(b"d8:announce3:urle"), None);
    }

    /// A list nested twenty thousand deep is not a torrent; a recursive
    /// parser would overflow the stack on it, and nothing catches that.
    #[test]
    fn refuses_hostile_nesting() {
        let mut data = b"d4:info".to_vec();
        data.extend(std::iter::repeat_n(b'l', 20_000));
        assert_eq!(info_hash(&data), None);
        assert!(skip(&data, 7, 0).is_none());
        // Reasonable nesting still parses.
        let shallow = b"llllllllllllllllllllllllllllllllleeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeee";
        assert_eq!(skip(shallow, 0, 0), Some(shallow.len()));
    }

    /// A torrent of a million tiny values has its hash, and a value cut
    /// short or out of place makes the file none.
    #[test]
    fn many_values_are_passed_over() {
        let mut info = b"d5:filesl".to_vec();
        for _ in 0..500_000 {
            info.extend_from_slice(b"0:le");
        }
        info.extend_from_slice(b"d6:lengthi3eed6:lengthi4eee4:name1:xe");
        let torrent = [b"d1:al0:e4:info".as_slice(), &info, b"e"].concat();
        let expected = hex_upper(digest(&SHA1_FOR_LEGACY_USE_ONLY, &info).as_ref());
        assert_eq!(info_hash(&torrent), Some(expected));
        assert_eq!(summary(&torrent), Some(("x".into(), 7)));
        for bad in [
            b"d4:infod1:a".as_slice(),
            b"d4:infodi1e1:aee",
            b"d4:infoi1.5ee",
            b"d4:info9:abce",
            b"d4:infoxe",
        ] {
            assert_eq!(info_hash(bad), None, "{}", String::from_utf8_lossy(bad));
        }
    }

    #[test]
    fn reads_magnet_hashes() {
        assert_eq!(
            magnet_info_hash("magnet:?xt=urn:btih:0123456789abcdef0123456789abcdef01234567&dn=X"),
            Some("0123456789ABCDEF0123456789ABCDEF01234567".into())
        );
        // Base32 of the same twenty bytes.
        assert_eq!(
            magnet_info_hash("magnet:?xt=urn:btih:AERUKZ4JVPG66AJDIVTYTK6N54ASGRLH"),
            Some("0123456789ABCDEF0123456789ABCDEF01234567".into())
        );
        assert_eq!(magnet_info_hash("magnet:?dn=X"), None);
        assert_eq!(
            magnet_display_name("magnet:?xt=urn:btih:x&dn=The%20Pitt+S01E01"),
            Some("The Pitt S01E01".into())
        );
    }
}
