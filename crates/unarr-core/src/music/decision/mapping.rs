//! Lidarr's `ParsingService.Map` with what it leans on: `ArtistService`'s
//! and `AlbumService`'s exact and inexact lookups (a Levenshtein fuzz and
//! a Bitap search), and the `AlbumYearMatcher`.

use chrono::Datelike;

use crate::music::decision::{LibraryAlbum, MusicLookup};
use crate::music::parser::{
    clean_artist_name, remove_after_dash, remove_brackets_and_contents, ParsedAlbumInfo,
};
use crate::music::store::Artist;

// `AlbumYearMatchingOptions`.
const EXACT_MATCH_YEAR_TOLERANCE: i64 = 1;
pub const FUZZY_MATCH_MAX_YEAR_DIFF: i64 = 3;
const HARD_REJECT_YEAR_DIFF: i64 = 5;
const EXACT_YEAR_BONUS: f64 = 0.20;
const CLOSE_YEAR_BONUS: f64 = 0.10;
const YEAR_PENALTY_PER_YEAR: f64 = 0.05;
const TITLE_MIN_THRESHOLD_WITH_YEAR: f64 = 0.55;
const TITLE_FUZZ_THRESHOLD: f64 = 0.70;
const TITLE_FUZZ_GAP: f64 = 0.40;

/// `AlbumYearMatchResult`.
#[derive(Debug, Clone, PartialEq)]
pub struct YearMatch {
    pub is_match: bool,
    pub year_difference: Option<i64>,
    pub score_adjustment: f64,
    pub rejection_reason: Option<String>,
}

impl YearMatch {
    fn no_year() -> YearMatch {
        YearMatch {
            is_match: true,
            year_difference: None,
            score_adjustment: 0.0,
            rejection_reason: None,
        }
    }

    fn matched(diff: i64, score: f64) -> YearMatch {
        YearMatch {
            is_match: true,
            year_difference: Some(diff),
            score_adjustment: score,
            rejection_reason: None,
        }
    }
}

/// The year of a stored date (`2009-01-21 00:00:00Z` and the like).
pub fn year_of(date: Option<&str>) -> Option<i64> {
    date.and_then(|d| d.get(..4)).and_then(|y| y.parse().ok())
}

/// `AlbumYearMatcher.Match(DateTime?, int?)`.
pub fn match_date(release_year: Option<i64>, parsed_year: Option<i64>) -> YearMatch {
    let Some(parsed) = parsed_year else {
        return YearMatch::no_year();
    };
    let Some(year) = release_year else {
        return YearMatch::matched(0, 0.0);
    };
    let diff = (year - parsed).abs();
    if diff == 0 {
        return YearMatch::matched(0, EXACT_YEAR_BONUS);
    }
    if diff <= EXACT_MATCH_YEAR_TOLERANCE {
        return YearMatch::matched(diff, CLOSE_YEAR_BONUS);
    }
    if diff <= HARD_REJECT_YEAR_DIFF {
        return YearMatch::matched(
            diff,
            -YEAR_PENALTY_PER_YEAR * (diff - EXACT_MATCH_YEAR_TOLERANCE) as f64,
        );
    }
    YearMatch {
        is_match: false,
        year_difference: Some(diff),
        score_adjustment: -YEAR_PENALTY_PER_YEAR * HARD_REJECT_YEAR_DIFF as f64,
        rejection_reason: Some(format!(
            "Release year {parsed} does not match album year {year} {diff}"
        )),
    }
}

/// `AlbumYearMatcher.Match(Album, int?)`: the album's date, then its
/// releases' (a remaster), more leniently for compilations and live albums.
pub fn match_album(album: &LibraryAlbum, parsed_year: Option<i64>) -> YearMatch {
    if parsed_year.is_none() {
        return YearMatch::no_year();
    }
    let primary = match_date(year_of(album.album.release_date.as_deref()), parsed_year);
    let close = |m: &YearMatch| m.is_match && m.year_difference.unwrap_or(0) <= EXACT_MATCH_YEAR_TOLERANCE;
    if close(&primary) {
        return primary;
    }
    for release in album
        .releases
        .iter()
        .filter(|r| r.monitored || album.album.any_release_ok)
    {
        let m = match_date(year_of(release.release_date.as_deref()), parsed_year);
        if close(&m) {
            return m;
        }
    }
    let lenient = album.album.secondary_types.as_array().is_some_and(|types| {
        types
            .iter()
            .any(|t| t["name"] == "Compilation" || t["name"] == "Live")
    });
    if lenient && primary.year_difference.unwrap_or(0) <= HARD_REJECT_YEAR_DIFF {
        return YearMatch::matched(primary.year_difference.unwrap_or(0), -YEAR_PENALTY_PER_YEAR);
    }
    primary
}

/// `LevenshteinDistance`, over UTF-16 units as .NET strings are.
fn levenshtein(a: &[u16], b: &[u16]) -> usize {
    if a == b {
        return 0;
    }
    if a.is_empty() {
        return b.len();
    }
    if b.is_empty() {
        return a.len();
    }
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for &ca in a {
        let mut top_left = row[0];
        row[0] += 1;
        for (j, &cb) in b.iter().enumerate() {
            let top = row[j];
            let left = row[j + 1];
            let sub = top_left + usize::from(ca != cb);
            top_left = row[j + 1];
            row[j + 1] = (top + 1).min(left + 1).min(sub);
        }
    }
    row[b.len()]
}

fn units(s: &str) -> Vec<u16> {
    s.encode_utf16().collect()
}

/// The part of a name the fuzzy matches compare, whose cost is the product
/// of the two lengths: longer than any title. Not in the original.
pub(crate) fn compared(s: &str) -> &str {
    const MAX_COMPARED: usize = 2048;
    match s.char_indices().nth(MAX_COMPARED) {
        Some((end, _)) => &s[..end],
        None => s,
    }
}

/// `LevenshteinCoefficient`.
pub(crate) fn levenshtein_coefficient(a: &str, b: &str) -> f64 {
    let (a, b) = (units(compared(a)), units(compared(b)));
    let longest = a.len().max(b.len());
    if longest == 0 {
        return 1.0;
    }
    1.0 - levenshtein(&a, &b) as f64 / longest as f64
}

fn fuzzy_match_components(a: &[&str], b: &[&str]) -> f64 {
    let weight = a.len().max(b.len()) as f64;
    let mut sum = 0.0;
    for (i, part) in a.iter().enumerate() {
        let mut high = 0.0;
        let mut index_distance = 0usize;
        for (x, other) in b.iter().enumerate() {
            let coef = levenshtein_coefficient(part, other);
            if coef > high {
                high = coef;
                index_distance = i.abs_diff(x);
            }
        }
        sum += (1.0 - index_distance as f64 / weight) * high;
    }
    sum
}

/// `FuzzyMatch`.
pub fn fuzzy_match(a: &str, b: &str) -> f64 {
    let (a, b) = (compared(a), compared(b));
    if a.trim().is_empty() || b.trim().is_empty() {
        return 0.0;
    }
    if a.contains(' ') && b.contains(' ') {
        let pa: Vec<&str> = a.split(' ').collect();
        let pb: Vec<&str> = b.split(' ').collect();
        let coef = (fuzzy_match_components(&pa, &pb) + fuzzy_match_components(&pb, &pa))
            / (pa.len() + pb.len()) as f64;
        return coef.max(levenshtein_coefficient(a, b));
    }
    levenshtein_coefficient(a, b)
}

/// `FuzzyContains`: the accuracy of the best match of `pattern` within
/// `text`, by the Bitap search of diff-match-patch with a threshold of
/// 0.25.
pub fn fuzzy_contains(text: &str, pattern: &str) -> f64 {
    let (text, pattern) = (units(compared(text)), units(compared(pattern)));
    if text.is_empty() || pattern.is_empty() {
        return 0.0;
    }
    if pattern.len() <= text.len() && text.windows(pattern.len()).any(|w| w == pattern.as_slice()) {
        return 1.0;
    }
    bitap(&text, &pattern, 0.25)
}

/// `match_bitap`, with arbitrary-length masks as the original's
/// `BigInteger`s: a pattern longer than 128 units is cut there, past what
/// any album title reaches.
fn bitap(text: &[u16], pattern: &[u16], threshold: f64) -> f64 {
    let pattern = &pattern[..pattern.len().min(128)];
    let m = pattern.len();
    let score = |e: usize| 1.0 - e as f64 / m as f64;
    let mut alphabet: std::collections::HashMap<u16, u128> = std::collections::HashMap::new();
    for (i, c) in pattern.iter().enumerate() {
        *alphabet.entry(*c).or_insert(0) |= 1u128 << (m - i - 1);
    }
    let match_mask = 1u128 << (m - 1);
    let mut score_threshold = threshold;
    let mut last_rd: Vec<u128> = Vec::new();
    for d in 0..m {
        let finish = text.len() + m;
        let mut rd = vec![0u128; finish + 2];
        rd[finish + 1] = (1u128 << d).wrapping_sub(1);
        for j in (1..=finish).rev() {
            let char_match = if text.len() < j {
                0
            } else {
                alphabet.get(&text[j - 1]).copied().unwrap_or(0)
            };
            rd[j] = if d == 0 {
                ((rd[j + 1] << 1) | 1) & char_match
            } else {
                (((rd[j + 1] << 1) | 1) & char_match)
                    | (((last_rd[j + 1] | last_rd[j]) << 1) | 1)
                    | last_rd[j + 1]
            };
            if rd[j] & match_mask != 0 {
                let s = score(d);
                if s >= score_threshold {
                    score_threshold = s;
                }
            }
        }
        if score(d + 1) < score_threshold {
            break;
        }
        last_rd = rd;
    }
    score_threshold
}

/// One of the scores a name is matched by.
type Scorer<'a, T> = Box<dyn Fn(&T) -> f64 + 'a>;

/// `FindByStringInexact`: the candidates by descending score, kept while
/// close to the one before and over the threshold.
pub(crate) fn inexact<T>(items: &[T], score: impl Fn(&T) -> f64, threshold: f64, gap: f64) -> Vec<&T> {
    let mut scored: Vec<(f64, &T)> = items.iter().map(|i| (score(i), i)).collect();
    // `OrderByDescending` is stable.
    scored.sort_by(|a, b| b.0.partial_cmp(&a.0).unwrap_or(std::cmp::Ordering::Equal));
    let mut out = Vec::new();
    for (i, (s, item)) in scored.iter().enumerate() {
        if i > 0 && scored[i - 1].0 - s >= gap {
            break;
        }
        if !(*s > threshold || (i > 0 && scored[i - 1].0 > threshold)) {
            break;
        }
        out.push(*item);
    }
    out
}

/// `ArtistService.FindByName`: the artist whose clean name is the title's.
pub fn find_artist_by_name<'a>(artists: &'a [Artist], title: &str) -> Option<&'a Artist> {
    let clean = clean_artist_name(title).to_lowercase();
    let mut found = artists.iter().filter(|a| a.clean_name == clean);
    let first = found.next()?;
    // `ReturnSingleArtistOrThrow` throws for two: none is taken here.
    found.next().is_none().then_some(first)
}

/// `ArtistService.FindByNameInexact`.
pub fn find_artist_inexact<'a>(
    artists: &'a [Artist],
    aliases: &dyn Fn(&Artist) -> Vec<String>,
    title: &str,
) -> Option<&'a Artist> {
    let clean = clean_artist_name(title);
    // By `get`: a title's fourth byte may fall inside a character.
    let starts_with_the = title.get(..4).is_some_and(|p| p.eq_ignore_ascii_case("the "));
    let the_title = if starts_with_the {
        clean_artist_name(title.get(4..).unwrap_or_default())
    } else {
        format!("the{clean}")
    };
    let functions: Vec<Scorer<'_, Artist>> = vec![
        Box::new(|a: &Artist| fuzzy_match(&a.clean_name, &clean)),
        Box::new(|a: &Artist| fuzzy_match(&a.metadata.name, title)),
        Box::new(|a: &Artist| {
            aliases(a)
                .iter()
                .chain(std::iter::once(&a.metadata.name))
                .map(|x| fuzzy_match(&clean_artist_name(x), &clean))
                .fold(f64::MIN, f64::max)
        }),
        Box::new(|a: &Artist| fuzzy_match(&a.clean_name, &the_title)),
    ];
    for f in functions {
        let found = inexact(artists, f, 0.8, 0.2);
        if found.len() == 1 {
            return Some(found[0]);
        }
    }
    None
}

/// `AlbumRepository.FindByTitle` and the year check of
/// `FindByTitleAndYear`.
fn find_album_by_title_and_year<'a>(
    albums: &'a [LibraryAlbum],
    title: &str,
    year: Option<i64>,
) -> Option<&'a LibraryAlbum> {
    let mut clean = clean_artist_name(title);
    if clean.is_empty() {
        clean = title.to_string();
    }
    let mut found = albums
        .iter()
        .filter(|a| a.clean_title == clean || a.album.title == title);
    let album = found.next()?;
    // `ExclusiveOrDefault`: two are none.
    if found.next().is_some() {
        return None;
    }
    match_album(album, year).is_match.then_some(album)
}

/// `AlbumService.FindByTitleAndYearInexact`.
fn find_album_inexact<'a>(
    albums: &'a [LibraryAlbum],
    title: &str,
    year: Option<i64>,
) -> Option<&'a LibraryAlbum> {
    let clean = clean_artist_name(title);
    let no_brackets = clean_artist_name(&remove_brackets_and_contents(title));
    let no_dash = clean_artist_name(&remove_after_dash(title));
    let neither = clean_artist_name(&remove_after_dash(&remove_brackets_and_contents(title)));
    let functions: Vec<Scorer<'_, LibraryAlbum>> = vec![
        Box::new(|a: &LibraryAlbum| fuzzy_match(&a.clean_title, &clean)),
        Box::new(|a: &LibraryAlbum| fuzzy_match(&a.album.title, title)),
        Box::new(|a: &LibraryAlbum| fuzzy_match(&a.clean_title, &no_brackets)),
        Box::new(|a: &LibraryAlbum| fuzzy_match(&a.clean_title, &no_dash)),
        Box::new(|a: &LibraryAlbum| fuzzy_match(&a.clean_title, &neither)),
        Box::new(|a: &LibraryAlbum| fuzzy_contains(&clean, &a.clean_title)),
        Box::new(|a: &LibraryAlbum| fuzzy_contains(title, &a.album.title)),
    ];
    for f in functions {
        let found = by_string_and_year(albums, &f, year);
        if found.len() == 1 {
            return Some(found[0]);
        }
    }
    None
}

/// `FindByStringAndYearInexact`.
fn by_string_and_year<'a>(
    albums: &'a [LibraryAlbum],
    score: &dyn Fn(&LibraryAlbum) -> f64,
    year: Option<i64>,
) -> Vec<&'a LibraryAlbum> {
    if year.is_none() {
        return inexact(albums, score, TITLE_FUZZ_THRESHOLD, TITLE_FUZZ_GAP);
    }
    struct Scored<'a> {
        title: f64,
        year: f64,
        total: f64,
        album: &'a LibraryAlbum,
    }
    let mut scored: Vec<Scored> = albums
        .iter()
        .map(|album| {
            let title = score(album);
            let year = match_date(year_of(album.album.release_date.as_deref()), year).score_adjustment;
            Scored {
                title,
                year,
                total: title + year,
                album,
            }
        })
        .filter(|s| s.title >= TITLE_MIN_THRESHOLD_WITH_YEAR)
        .collect();
    if scored.is_empty() {
        return Vec::new();
    }
    scored.sort_by(|a, b| b.total.partial_cmp(&a.total).unwrap_or(std::cmp::Ordering::Equal));
    let top = &scored[0];
    if scored.len() > 1 {
        let second = &scored[1];
        if top.year > 0.0 && second.year <= 0.0 {
            return vec![top.album];
        }
        if top.year > second.year && top.title >= second.title * 0.9 {
            return vec![top.album];
        }
    } else if top.title >= TITLE_FUZZ_THRESHOLD {
        return vec![top.album];
    }
    let kept: Vec<&Scored> = scored
        .iter()
        .filter(|s| s.title >= TITLE_FUZZ_THRESHOLD)
        .collect();
    let mut out = Vec::new();
    for (i, s) in kept.iter().enumerate() {
        // The original's `TakeWhile` indexes the whole sorted list with the
        // index in the filtered sequence: `sortedAlbums[i - 1]`.
        if i > 0 && scored[i - 1].total - s.total >= TITLE_FUZZ_GAP {
            break;
        }
        out.push(s.album);
    }
    out
}

/// `FindAlbumInSearchCriteria`.
fn find_in_search<'a>(
    albums: &'a [LibraryAlbum],
    title: &str,
    year: Option<i64>,
) -> Option<&'a LibraryAlbum> {
    let matching: Vec<&LibraryAlbum> = albums.iter().filter(|a| a.album.title == title).collect();
    match matching.len() {
        0 => None,
        1 => {
            let album = matching[0];
            (year.is_none() || match_album(album, year).is_match).then_some(album)
        }
        _ => {
            year?;
            matching
                .into_iter()
                .map(|a| (a, match_album(a, year)))
                .filter(|(_, m)| m.is_match)
                .max_by(|a, b| {
                    // `OrderByDescending(..).FirstOrDefault()`: the first of
                    // the best.
                    a.1.score_adjustment
                        .partial_cmp(&b.1.score_adjustment)
                        .unwrap_or(std::cmp::Ordering::Equal)
                        .then(std::cmp::Ordering::Greater)
                })
                .map(|(a, _)| a)
        }
    }
}

/// What a search criteria gives the mapping: the artist searched and the
/// albums asked for.
pub struct SearchContext<'a> {
    pub artist: &'a Artist,
    pub albums: &'a [LibraryAlbum],
}

/// `ParsingService.GetArtist(parsedAlbumInfo, searchCriteria)`.
pub fn get_artist(
    lookup: &dyn MusicLookup,
    parsed: &ParsedAlbumInfo,
    search: Option<&SearchContext>,
) -> anyhow::Result<Option<Artist>> {
    if let Some(search) = search {
        if search.artist.clean_name == clean_artist_name(&parsed.artist_name) {
            return Ok(Some(search.artist.clone()));
        }
    }
    let artists = lookup.artists()?;
    if let Some(a) = find_artist_by_name(&artists, &parsed.artist_name) {
        return Ok(Some(a.clone()));
    }
    let aliases = |a: &Artist| lookup.aliases(a.metadata.id);
    Ok(find_artist_inexact(&artists, &aliases, &parsed.artist_name).cloned())
}

/// `ParsingService.GetArtist(title)`: by the artist name the title
/// parses to, else the title itself, exactly then inexactly.
pub fn get_artist_by_title(lookup: &dyn MusicLookup, title: &str) -> anyhow::Result<Option<Artist>> {
    let name = crate::music::parser::parse_album_title(title)
        .map(|p| p.artist_name)
        .filter(|n| !n.trim().is_empty())
        .unwrap_or_else(|| title.to_string());
    let artists = lookup.artists()?;
    if let Some(a) = find_artist_by_name(&artists, &name) {
        return Ok(Some(a.clone()));
    }
    let aliases = |a: &Artist| lookup.aliases(a.metadata.id);
    Ok(find_artist_inexact(&artists, &aliases, &name).cloned())
}

/// `ParsingService.GetAlbums`.
pub fn get_albums(
    lookup: &dyn MusicLookup,
    parsed: &ParsedAlbumInfo,
    artist: &Artist,
    search: Option<&SearchContext>,
) -> anyhow::Result<Vec<LibraryAlbum>> {
    if parsed.discography {
        let albums = lookup.albums_of(artist)?;
        if parsed.discography_start > 0 || parsed.discography_end > 0 {
            // `ArtistAlbumsBetweenDates(..., includeUnmonitored: false)`.
            let start = if parsed.discography_start > 0 {
                parsed.discography_start
            } else {
                1800
            };
            let end = parsed.discography_end;
            return Ok(albums
                .iter()
                .filter(|a| {
                    artist.monitored
                        && a.album.monitored
                        && year_of(a.album.release_date.as_deref()).is_some_and(|y| y >= start && y <= end)
                })
                .cloned()
                .collect());
        }
        return Ok(albums.to_vec());
    }
    let year = parsed.release_year;
    if let Some(search) = search {
        if let Some(a) = find_in_search(search.albums, &parsed.album_title, year) {
            return Ok(vec![a.clone()]);
        }
    }
    let albums = lookup.albums_of(artist)?;
    if let Some(a) = find_album_by_title_and_year(&albums, &parsed.album_title, year) {
        return Ok(vec![a.clone()]);
    }
    Ok(find_album_inexact(&albums, &parsed.album_title, year)
        .cloned()
        .into_iter()
        .collect())
}

/// The current year, for the parser's year checks.
pub fn current_year() -> i64 {
    i64::from(chrono::Utc::now().year())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fuzz_is_the_originals() {
        assert_eq!(fuzzy_match("abc", "abc"), 1.0);
        assert!((levenshtein_coefficient("kitten", "sitting") - (1.0 - 3.0 / 7.0)).abs() < 1e-9);
        assert_eq!(fuzzy_contains("tonightfranzferdinand", "franzferdinand"), 1.0);
        assert!(fuzzy_contains("tonightfranzferdinand", "franzferdinamd") >= 0.9);
        assert_eq!(fuzzy_contains("abc", "xyz"), 0.25);
        // Past the limit nothing is compared.
        let long = "é".repeat(2048);
        assert_eq!(compared(&long), long);
        assert_eq!(fuzzy_match(&format!("{long}abc"), &format!("{long}xyz")), 1.0);
    }

    #[test]
    fn years_match_as_the_original() {
        assert_eq!(match_date(Some(2009), Some(2009)).score_adjustment, 0.20);
        assert_eq!(match_date(Some(2009), Some(2010)).score_adjustment, 0.10);
        assert!(!match_date(Some(2009), Some(2018)).is_match);
        assert!(match_date(None, Some(2018)).is_match);
        assert!(match_date(Some(2009), None).is_match);
    }

    /// A title whose fourth byte falls inside a character maps, with an
    /// empty library, to nothing instead of panicking the batch.
    #[test]
    fn titles_beyond_ascii_map_without_panicking() {
        let parsed =
            crate::music::parser::parse_album_title("José González - Vestiges & Claws (2015) [FLAC]")
                .expect("parsed");
        assert_eq!(parsed.artist_name, "José González");
        for name in [parsed.artist_name.as_str(), "Café Tacvba", "坂本龍一", "The"] {
            assert!(find_artist_inexact(&[], &|_| Vec::new(), name).is_none());
        }
    }

    fn album(id: i64, year: i64) -> LibraryAlbum {
        LibraryAlbum {
            album: crate::music::store::Album {
                id,
                foreign_album_id: String::new(),
                artist_metadata_id: 1,
                artist_id: 1,
                title: format!("X{id}"),
                overview: None,
                disambiguation: None,
                images: serde_json::Value::Null,
                links: serde_json::Value::Null,
                genres: serde_json::Value::Null,
                ratings: serde_json::Value::Null,
                monitored: true,
                any_release_ok: true,
                profile_id: 1,
                album_type: "Album".into(),
                secondary_types: serde_json::Value::Null,
                release_date: Some(format!("{year}-06-15T00:00:00Z")),
                added: None,
                add_options: serde_json::Value::Null,
                last_search_time: None,
            },
            clean_title: format!("x{id}"),
            releases: Vec::new(),
        }
    }

    /// `FindByStringAndYearInexact`'s gap is measured against the item
    /// before in the whole sorted list, at the index of the filtered one:
    /// X1 (filtered out by its title) does not shield X2 from X0.
    #[test]
    fn the_year_search_keeps_the_originals_neighbour() {
        // Searched for 2000: X0 2001 (+0.1), X1 2000 (+0.2), X2 2006 (-0.25).
        let albums = vec![album(0, 2001), album(1, 2000), album(2, 2006)];
        let titles = [1.0, 0.6, 0.7];
        let score = |a: &LibraryAlbum| titles[a.album.id as usize];
        let found = by_string_and_year(&albums, &score, Some(2000));
        let ids: Vec<i64> = found.iter().map(|a| a.album.id).collect();
        assert_eq!(ids, vec![0]);
    }
}
