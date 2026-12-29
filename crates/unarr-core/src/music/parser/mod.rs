//! Port of Lidarr's `Parser`: what a release title says about an artist and
//! an album. Artist and album, discographies with their years, the release
//! year and how sure it is, release group and hash, with Lidarr's quality
//! parser. The patterns are the original's on the .NET-flavoured regex
//! layer the other parsers use; its test cases (`tests/vectors/lidarr/parser`)
//! are the specification.

pub mod quality;

use chrono::Datelike;

use crate::net_regex;
use crate::parser::netregex::{Lazy, NetCaptures, NetRegex};
use crate::parser::title::{remove_accent, MAX_TITLE_LEN};

pub use quality::{parse_quality, ParsedAudioQuality};

/// `YearMatchConfidence`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum YearConfidence {
    #[default]
    None,
    Low,
    Medium,
    High,
}

/// `ParsedAlbumInfo`.
#[derive(Debug, Clone, PartialEq)]
pub struct ParsedAlbumInfo {
    pub release_title: String,
    pub album_title: String,
    pub artist_name: String,
    pub quality: ParsedAudioQuality,
    /// The year as text, empty when there is none.
    pub release_date: String,
    pub release_year: Option<i64>,
    pub year_confidence: YearConfidence,
    pub discography: bool,
    pub discography_start: i64,
    pub discography_end: i64,
    pub release_group: Option<String>,
    pub release_hash: String,
    pub release_version: String,
}

/// `ReportAlbumTitleRegex`, in the original's order.
static REPORT_ALBUM_TITLE: [Lazy; 21] = [
    // ruTracker - (Genre) [Source]? Artist - Discography
    net_regex!(
        r"^(?:\(.+?\))(?:\W*(?:\[(?<source>.+?)\]))?\W*(?<artist>.+?)(?: - )(?<discography>Discography|Discografia).+?(?<startyear>\d{4}).+?(?<endyear>\d{4})"
    ),
    // Artist - Discography with two years
    net_regex!(
        r"^(?<artist>.+?)(?: - )(?:.+?)?(?<discography>Discography|Discografia).+?(?<startyear>\d{4}).+?(?<endyear>\d{4})"
    ),
    // Artist - Discography with end year
    net_regex!(r"^(?<artist>.+?)(?: - )(?:.+?)?(?<discography>Discography|Discografia).+?(?<endyear>\d{4})"),
    // Artist Discography with two years
    net_regex!(
        r"^(?<artist>.+?)\W*(?<discography>Discography|Discografia).+?(?<startyear>\d{4}).+?(?<endyear>\d{4})"
    ),
    // Artist Discography with end year
    net_regex!(r"^(?<artist>.+?)\W*(?<discography>Discography|Discografia).+?(?<endyear>\d{4})"),
    // Artist Discography
    net_regex!(r"^(?<artist>.+?)\W*(?<discography>Discography|Discografia)"),
    // ruTracker - (Genre) [Source]? Artist - Album - Year
    net_regex!(
        r"^(?:\(.+?\))(?:\W*(?:\[(?<source>.+?)\]))?\W*(?<artist>.+?)(?: - )(?<album>.+?)(?: - )(?<releaseyear>\d{4})"
    ),
    // Artist-Album-Version-Source-Year
    net_regex!(
        r"^(?<artist>.+?)[-](?<album>.+?)[-](?:[\(|\[]?)(?<version>.+?(?:Edition)?)(?:[\)|\]]?)[-](?<source>\d?CD|WEB).+?(?<releaseyear>\d{4})"
    ),
    // Artist-Album-Source-Year
    net_regex!(r"^(?<artist>.+?)[-](?<album>.+?)[-](?<source>\d?CD|WEB).+?(?<releaseyear>\d{4})"),
    // Artist - Album (Year) Strict
    net_regex!(r"^(?:(?<artist>.+?)(?: - )+)(?<album>.+?)\W*\([^\[\]]*?(?<releaseyear>\d{4})"),
    // Artist - Album (Year)
    net_regex!(r"^(?:(?<artist>.+?)(?: - )+)(?<album>.+?)\W*\((?<releaseyear>\d{4})"),
    // Artist - Album - Year [something]
    net_regex!(r"^(?:(?<artist>.+?)(?: - )+)(?<album>.+?)\W*(?: - )(?<releaseyear>\d{4})\W*(?:\(|\[)"),
    // Artist - Album [something] or Artist - Album (something)
    net_regex!(r"^(?:(?<artist>.+?)(?: - )+)(?<album>.+?)\W*(?:\(|\[)"),
    // Artist - Album Year
    net_regex!(r"^(?:(?<artist>.+?)(?: - )+)(?<album>.+?)\W*(?<releaseyear>\d{4})"),
    // Artist-Album (Year) Strict
    net_regex!(r"^(?:(?<artist>.+?)(?:-)+)(?<album>.+?)\W*\([^\[\]]*?(?<releaseyear>\d{4})"),
    // Artist-Album (Year)
    net_regex!(r"^(?:(?<artist>.+?)(?:-)+)(?<album>.+?)\W*\((?<releaseyear>\d{4})"),
    // Artist-Album [something] or Artist-Album (something)
    net_regex!(r"^(?:(?<artist>.+?)(?:-)+)(?<album>.+?)\W*(?:\(|\[)"),
    // Artist-Album-something-Year
    net_regex!(r"^(?:(?<artist>.+?)(?:-)+)(?<album>.+?)(?:-.+?)(?<releaseyear>\d{4})"),
    // Artist-Album Year
    net_regex!(r"^(?:(?<artist>.+?)(?:-)+)(?:(?<album>.+?)(?:-)+)(?<releaseyear>\d{4})"),
    // Artist - Year - Album
    net_regex!(r"^(?:(?<artist>.+?)(?:-))(?<releaseyear>\d{4})(?:-)(?<album>[^-]+)"),
    // Hyphen with spaces between artist - year - album
    net_regex!(r"^(?:(?<artist>.+?)(?:\s?-\s?))(?<releaseyear>\d{4})(?:\s?-\s?)(?<album>[^-]+)"),
];

static REJECT_HASHED_RELEASES: [Lazy; 8] = [
    net_regex!(r"^[0-9a-zA-Z]{32}", case_sensitive),
    net_regex!(r"^[a-z0-9]{24}$", case_sensitive),
    net_regex!(r"^[A-Z]{11}\d{3}$", case_sensitive),
    net_regex!(r"^[a-z]{12}\d{3}$", case_sensitive),
    net_regex!(r"^Backup_\d{5,}S\d{2}-\d{2}$", case_sensitive),
    net_regex!(r"^123$", case_sensitive),
    net_regex!(r"^abc$"),
    net_regex!(r"^b00bs$"),
];

static NORMALIZE_RE: Lazy = net_regex!(r"((?:\b|_)(?<!^)([aà](?!$)|an|the|and|or|of)(?!$)(?:\b|_))|\W|_");
static FILE_EXTENSION_RE: Lazy = net_regex!(r"\.[a-z0-9]{2,4}$");
static SIMPLE_TITLE_RE: Lazy = net_regex!(
    r"(?:(480|720|1080|2160|320)[ip]|[xh][\W_]?26[45]|DD\W?5\W1|[<>*|]|848x480|1280x720|1920x1080|3840x2160|4096x2160|(8|10)b(it)?)\s*"
);
static WEBSITE_PREFIX_RE: Lazy = net_regex!(
    r"^(?:\[\s*)?(?:www\.)?[-a-z0-9-]{1,256}\.(?:[a-z]{2,6}\.[a-z]{2,6}|xn--[a-z0-9-]{4,}|[a-z]{2,})\b(?:\s*\]|[ -]{2,})[ -]*"
);
static WEBSITE_POSTFIX_RE: Lazy =
    net_regex!(r"(?:\[\s*)?(?:www\.)?[-a-z0-9-]{1,256}\.(?:xn--[a-z0-9-]{4,}|[a-z]{2,6})\b(?:\s*\])$");
static RELEASE_TOKEN_PREFIX_RE: Lazy = net_regex!(r"^(\[(TR24|OF)\])*\s*");
static AIR_DATE_RE: Lazy = net_regex!(
    r"^(.*?)(?<!\d)((?<airyear>\d{4})[_.-](?<airmonth>[0-1][0-9])[_.-](?<airday>[0-3][0-9])|(?<airmonth>[0-1][0-9])[_.-](?<airday>[0-3][0-9])[_.-](?<airyear>\d{4}))(?!\d)"
);
static SIX_DIGIT_AIR_DATE_RE: Lazy = net_regex!(
    r"(?<=[_.-])(?<airdate>(?<!\d)(?<airyear>[1-9]\d{1})(?<airmonth>[0-1][0-9])(?<airday>[0-3][0-9]))(?=[_.-])"
);
static CLEAN_RELEASE_GROUP_RE: Lazy = net_regex!(
    r"^(.*?[-._ ])|(-(RP|1|NZBGeek|Obfuscated|Scrambled|sample|Pre|postbot|xpost|Rakuv[a-z0-9]*|WhiteRev|BUYMORE|AsRequested|AlternativeToRequested|GEROV|Z0iDS3N|Chamele0n|4P|4Planet|AlteZachen|RePACKPOST))+$"
);
static CLEAN_TORRENT_SUFFIX_RE: Lazy = net_regex!(r"\[(?:ettv|rartv|rarbg|cttv)\]$");
// `ReleaseGroupRegex`, its first alternative: the original's look-behind
// `(?<!.*?MP3|ALAC|FLAC|WEB)` has an alternative of unbounded width, which
// [`parse_release_group`] checks on the match instead (no `MP3` anywhere
// before the group's end); the three of fixed width stay.
static RELEASE_GROUP_RE: Lazy = net_regex!(
    r"-(?<releasegroup>[a-z0-9]+(?!.+?(?:MP3|ALAC|FLAC|WEB)))(?<!ALAC)(?<!FLAC)(?<!WEB)(?:\b|[-._ ]|$)"
);
// Its second alternative, which has no look-behind.
static RELEASE_GROUP_BRACKET_RE: Lazy = net_regex!(r"[-._ ]\[(?<releasegroup>[a-z0-9]+)\]$");
static ANIME_RELEASE_GROUP_RE: Lazy = net_regex!(r"^(?:\[(?<subgroup>(?!\s).+?(?<!\s))\](?:_|-|\s|\.)?)");
static EXCEPTION_RELEASE_GROUP_EXACT_RE: Lazy =
    net_regex!(r"(?<releasegroup>(?:D\-Z0N3|Fight-BB|VARYG|E\.N\.D)\b)");
static EXCEPTION_RELEASE_GROUP_RE: Lazy = net_regex!(
    r"(?<=[._ \[])(?<releasegroup>(Silence|afm72|Panda|Ghost|MONOLITH|Tigole|Joy|ImE|UTR|t3nzin|Anime Time|Project Angel|Hakata Ramen|HONE|Vyndros|SEV|Garshasp|Kappa|Natty|RCVR|SAMPA|YOGI|r00t|EDGE2020|RZeroX)(?=\]|\)))"
);
static WORD_DELIMITER_RE: Lazy = net_regex!(r"(\s|\.|,|_|-|=|\|)+", case_sensitive);
static PUNCTUATION_RE: Lazy = net_regex!(r"[^\w\s]", case_sensitive);
static COMMON_WORD_RE: Lazy = net_regex!(r"\b(a|an|the|and|or|of)\b\s?");
static SPECIAL_EPISODE_WORD_RE: Lazy = net_regex!(r"\b(part|special|edition|christmas)\b\s?");
static DUPLICATE_SPACES_RE: Lazy = net_regex!(r"\s{2,}", case_sensitive);
static REQUEST_INFO_RE: Lazy = net_regex!(r"\[.+?\]", case_sensitive);
static COMMON_TAG_RE: [Lazy; 2] = [
    net_regex!(r"(\[|\()*\b((featuring|feat.|feat|ft|ft.|produced by)\s{1}){1}\s*.*(\]|\))*"),
    net_regex!(
        r"(?:\(|\[)(?:[^\(\[]*)(?:version|limited|deluxe|single|clean|album|special|bonus|promo|remaster(ed)?)(?:[^\)\]]*)(?:\)|\])"
    ),
];
static BRACKET_RE: [Lazy; 2] = [
    net_regex!(r"\(.*\)", case_sensitive),
    net_regex!(r"\[.*\]", case_sensitive),
];
static AFTER_DASH_RE: Lazy = net_regex!(r"[-:].*", case_sensitive);
static TRACK_TITLE_RE: Lazy = net_regex!(r"(?<trackNumber>\d*)[-| .]{0,1}(?<trackName>[a-zA-Z0-9, ().&_]+)");

/// `RemoveFileExtension`: an audio extension, `.par2` or `.nzb` at the end.
pub fn remove_file_extension(title: &str) -> String {
    FILE_EXTENSION_RE.replace_all_with(title, |c| {
        let ext = c.whole().to_lowercase();
        if quality::is_audio_extension(&ext) || ext == ".par2" || ext == ".nzb" {
            String::new()
        } else {
            c.whole().to_string()
        }
    })
}

/// `ValidateBeforeParsing`, with the length Sonarr's and Radarr's parsers
/// here take. Not in the original.
fn validate_before_parsing(title: &str) -> bool {
    if title.chars().count() > MAX_TITLE_LEN {
        tracing::debug!("A title of over {MAX_TITLE_LEN} characters is not parsed");
        return false;
    }
    let lower = title.to_lowercase();
    if lower.contains("password") && lower.contains("yenc") {
        return false;
    }
    if !title.chars().any(char::is_alphanumeric) {
        return false;
    }
    let without = remove_file_extension(title);
    !REJECT_HASHED_RELEASES.iter().any(|re| re.is_match(&without))
}

/// The title as the album patterns read it: resolutions and codecs of
/// video, website prefixes and torrent suffixes taken out, dates rewritten.
fn simple_title(release_title: &str, rewrite_dates: bool) -> String {
    let mut simple = SIMPLE_TITLE_RE.replace_all(release_title, "");
    simple = WEBSITE_PREFIX_RE.replace_all(&simple, "");
    simple = WEBSITE_POSTFIX_RE.replace_all(&simple, "");
    simple = CLEAN_TORRENT_SUFFIX_RE.replace_all(&simple, "");
    if !rewrite_dates {
        return simple;
    }
    if let Some(m) = AIR_DATE_RE.captures(&simple) {
        simple = format!(
            "{}{}.{}.{}",
            m.numbered(1).unwrap_or(""),
            m.value("airyear").unwrap_or(""),
            m.value("airmonth").unwrap_or(""),
            m.value("airday").unwrap_or("")
        );
    }
    if let Some(m) = SIX_DIGIT_AIR_DATE_RE.captures(&simple) {
        let (year, month, day) = (
            m.value("airyear").unwrap_or("").to_string(),
            m.value("airmonth").unwrap_or("").to_string(),
            m.value("airday").unwrap_or("").to_string(),
        );
        if month != "00" || day != "00" {
            let airdate = m.value("airdate").unwrap_or("").to_string();
            simple = simple.replace(&airdate, &format!("20{year}.{month}.{day}"));
        }
    }
    simple
}

/// `ParseAlbumTitle`.
pub fn parse_album_title(title: &str) -> Option<ParsedAlbumInfo> {
    if !validate_before_parsing(title) {
        return None;
    }
    let release_title = remove_file_extension(title);
    let simple = simple_title(&release_title, true);
    for re in &REPORT_ALBUM_TITLE {
        if let Some(m) = re.captures(&simple) {
            return Some(finish(album_match(&m, &release_title), title, &release_title, &m));
        }
    }
    None
}

/// What every successful parse adds to the match: quality, release group
/// (the sub group when there is one) and hash.
fn finish(mut result: ParsedAlbumInfo, title: &str, release_title: &str, m: &NetCaptures) -> ParsedAlbumInfo {
    result.quality = parse_quality(title, None, 0, 0);
    result.release_group = parse_release_group(release_title);
    if let Some(sub) = m.value("subgroup").filter(|s| !s.trim().is_empty()) {
        result.release_group = Some(sub.to_string());
    }
    result.release_hash = m
        .value("hash")
        .map(|h| h.trim_matches(['[', ']']).to_string())
        .filter(|h| h != "1280x720")
        .unwrap_or_default();
    result
}

/// What an artist name and album titles become in the pattern
/// `ParseAlbumTitleWithSearchCriteria` builds: `Regex.Escape`, then each
/// escaped space any separator.
fn escape_for_search(text: &str) -> String {
    let mut out = String::new();
    for c in remove_accent(text).chars() {
        match c {
            '\\' | '*' | '+' | '?' | '|' | '{' | '[' | '(' | ')' | '^' | '$' | '.' | '#' => {
                out.push('\\');
                out.push(c);
            }
            ' ' => out.push_str(r"[\W_]"),
            '\t' => out.push_str(r"\t"),
            '\n' => out.push_str(r"\n"),
            '\r' => out.push_str(r"\r"),
            '\u{c}' => out.push_str(r"\f"),
            _ => out.push(c),
        }
    }
    out
}

/// `ParseAlbumTitleWithSearchCriteria`: the title read against the artist
/// and albums a search was for.
pub fn parse_album_title_with_search_criteria(
    title: &str,
    artist_name: &str,
    album_titles: &[String],
) -> Option<ParsedAlbumInfo> {
    if !validate_before_parsing(title) {
        return None;
    }
    SearchCriteriaPattern::new(artist_name, album_titles).parse(title)
}

/// The pattern `ParseAlbumTitleWithSearchCriteria` builds of a search's
/// artist and albums, compiled once for all the releases of the search:
/// compiling it costs milliseconds, more with an artist's every album,
/// and the original builds the same pattern for each release.
pub struct SearchCriteriaPattern {
    /// `None` when the pattern does not compile: no title then parses.
    re: Option<NetRegex>,
}

impl SearchCriteriaPattern {
    pub fn new(artist_name: &str, album_titles: &[String]) -> SearchCriteriaPattern {
        let artist = if artist_name == "Various Artists" {
            "VA".to_string()
        } else {
            remove_accent(artist_name)
        };
        let albums = album_titles
            .iter()
            .map(|a| escape_for_search(a))
            .collect::<Vec<_>>()
            .join("|");
        let pattern = format!(
            r"^(\W*|\b)(?<artist>{})(\W*|\b).*(\W*|\b)(?<album>{albums})(\W*|\b)",
            escape_for_search(&artist)
        );
        SearchCriteriaPattern {
            re: NetRegex::once(&pattern, true).ok(),
        }
    }

    /// `ParseAlbumTitleWithSearchCriteria(title, artist, albums)`.
    pub fn parse(&self, title: &str) -> Option<ParsedAlbumInfo> {
        if !validate_before_parsing(title) {
            return None;
        }
        let re = self.re.as_ref()?;
        let release_title = remove_file_extension(title);
        let simple = simple_title(&release_title, false);
        let m = re.captures(&simple)?;
        Some(finish(album_match(&m, &release_title), title, &release_title, &m))
    }
}

/// `ParseAlbumMatchCollection`.
fn album_match(m: &NetCaptures, release_title: &str) -> ParsedAlbumInfo {
    let clean = |group: &str| {
        let v = m.value(group).unwrap_or("").replace(['.', '_'], " ");
        REQUEST_INFO_RE.replace_all(&v, "").trim_matches(' ').to_string()
    };
    let (release_year, year_confidence) = extract_year(m.value("releaseyear"));
    let mut result = ParsedAlbumInfo {
        release_title: release_title.to_string(),
        artist_name: clean("artist"),
        album_title: clean("album"),
        quality: ParsedAudioQuality::default(),
        release_date: release_year.map(|y| y.to_string()).unwrap_or_default(),
        release_year,
        year_confidence,
        discography: false,
        discography_start: 0,
        discography_end: 0,
        release_group: None,
        release_hash: String::new(),
        release_version: clean("version"),
    };
    if m.success("discography") {
        let start: i64 = m.value("startyear").and_then(|v| v.parse().ok()).unwrap_or(0);
        let end: i64 = m.value("endyear").and_then(|v| v.parse().ok()).unwrap_or(0);
        result.discography = true;
        if start > 0 && end > 0 {
            result.discography_start = start;
            result.discography_end = end;
        } else if end > 0 {
            result.discography_end = end;
        }
        result.album_title = "Discography".into();
    }
    result
}

/// `ExtractYear`: the year, and how likely it is to be the album's.
fn extract_year(group: Option<&str>) -> (Option<i64>, YearConfidence) {
    let Some(year) = group.and_then(|g| g.parse::<i64>().ok()) else {
        return (None, YearConfidence::None);
    };
    let current = i64::from(chrono::Utc::now().year());
    if !(1900..=current + 1).contains(&year) {
        return (None, YearConfidence::Low);
    }
    if (1950..=current).contains(&year) {
        return (Some(year), YearConfidence::High);
    }
    (Some(year), YearConfidence::Medium)
}

/// `ParseArtistName`: the artist of a release title, or the title cleaned.
pub fn parse_artist_name(title: &str) -> String {
    match parse_album_title(title) {
        Some(parsed) => parsed.artist_name,
        None => clean_artist_name(title),
    }
}

/// `PercentRegex` (`(?<=\b\d+)%`): a percent sign right after a number
/// that starts a word, which the engine's look-behinds cannot say.
fn replace_percent(name: &str) -> String {
    let chars: Vec<char> = name.chars().collect();
    let mut out = String::new();
    for (i, &c) in chars.iter().enumerate() {
        if c == '%' {
            let mut j = i;
            while j > 0 && chars[j - 1].is_ascii_digit() {
                j -= 1;
            }
            let word = |c: char| c.is_alphanumeric() || c == '_';
            if j < i && (j == 0 || !word(chars[j - 1])) {
                out.push_str("percent");
                continue;
            }
        }
        out.push(c);
    }
    out
}

/// `CleanArtistName`.
pub fn clean_artist_name(name: &str) -> String {
    if name.parse::<i64>().is_ok() {
        return name.to_string();
    }
    let name = replace_percent(name);
    remove_accent(&NORMALIZE_RE.replace_all(&name, "").to_lowercase())
}

/// `NormalizeTrackTitle`.
pub fn normalize_track_title(title: &str) -> String {
    let title = SPECIAL_EPISODE_WORD_RE.replace_all(title, "");
    let title = PUNCTUATION_RE.replace_all(&title, " ");
    let title = DUPLICATE_SPACES_RE.replace_all(&title, " ");
    title.trim().to_lowercase()
}

/// `NormalizeTitle`.
pub fn normalize_title(title: &str) -> String {
    let title = WORD_DELIMITER_RE.replace_all(title, " ");
    let title = PUNCTUATION_RE.replace_all(&title, "");
    let title = COMMON_WORD_RE.replace_all(&title, "");
    let title = DUPLICATE_SPACES_RE.replace_all(&title, " ");
    title.trim().to_lowercase()
}

/// `ParseReleaseGroup`.
pub fn parse_release_group(title: &str) -> Option<String> {
    let title = remove_file_extension(title.trim());
    let title = WEBSITE_PREFIX_RE.replace_all(&title, "");
    let title = RELEASE_TOKEN_PREFIX_RE.replace_all(&title, "");
    if let Some(anime) = ANIME_RELEASE_GROUP_RE.captures(&title) {
        return anime.value("subgroup").map(str::to_string);
    }
    let title = CLEAN_RELEASE_GROUP_RE.replace_all(&title, "");
    if let Some(last) = EXCEPTION_RELEASE_GROUP_RE.captures_iter(&title).last() {
        return last.value("releasegroup").map(str::to_string);
    }
    if let Some(last) = EXCEPTION_RELEASE_GROUP_EXACT_RE.captures_iter(&title).last() {
        return last.value("releasegroup").map(str::to_string);
    }
    let group = match RELEASE_GROUP_BRACKET_RE.captures(&title) {
        Some(m) => m.value("releasegroup").map(str::to_string),
        None => {
            RELEASE_GROUP_RE
                .captures_iter(&title)
                .into_iter()
                .rev()
                .find(|m| {
                    let end = m.end_of("releasegroup").unwrap_or(0);
                    // The offset is the title's: lowercasing may change
                    // its length ("ẞ").
                    !title[..end].to_lowercase().contains("mp3")
                })
                .and_then(|m| m.value("releasegroup").map(str::to_string))
        }
    }?;
    if group.parse::<i64>().is_ok() {
        return None;
    }
    Some(group)
}

/// `CleanAlbumTitle`: the edition tags in brackets taken out.
pub fn clean_album_title(album: &str) -> String {
    COMMON_TAG_RE[1].replace_all(album, "").trim().to_string()
}

/// `RemoveBracketsAndContents`.
pub fn remove_brackets_and_contents(album: &str) -> String {
    let mut intermediate = album.to_string();
    for re in &BRACKET_RE {
        intermediate = re.replace_all(&intermediate, "").trim().to_string();
    }
    intermediate
}

/// `RemoveAfterDash`.
pub fn remove_after_dash(text: &str) -> String {
    AFTER_DASH_RE.replace_all(text, "").trim().to_string()
}

/// `CleanTrackTitle`: features and edition tags taken out.
pub fn clean_track_title(title: &str) -> String {
    let mut intermediate = title.to_string();
    for re in &COMMON_TAG_RE {
        intermediate = re.replace_all(&intermediate, "").trim().to_string();
    }
    intermediate
}

/// What `ParseMusicTitle` and `ParseMusicPath` give: the quality of a file
/// name. Their artist patterns match about any text; what Lidarr reads of
/// the result at this milestone is the quality.
#[derive(Debug, Clone, PartialEq)]
pub struct ParsedTrackInfo {
    pub quality: ParsedAudioQuality,
}

/// `ParseMusicTitle`.
pub fn parse_music_title(title: &str) -> Option<ParsedTrackInfo> {
    if !validate_before_parsing(title) {
        return None;
    }
    let release_title = remove_file_extension(title).replace('【', "[").replace('】', "]");
    let simple = simple_title(&release_title, true);
    TRACK_TITLE_RE.captures(&simple)?;
    Some(ParsedTrackInfo {
        quality: parse_quality(title, None, 0, 0),
    })
}

/// `ParseMusicPath`: the folder and file name together, else the folder
/// with the file's extension.
pub fn parse_music_path(path: &str) -> Option<ParsedTrackInfo> {
    let p = std::path::Path::new(path);
    let file = p.file_name().and_then(|f| f.to_str()).unwrap_or("");
    let dir = p
        .parent()
        .and_then(|d| d.file_name())
        .and_then(|d| d.to_str())
        .unwrap_or("");
    parse_music_title(&format!("{dir} {file}")).or_else(|| {
        let ext = p
            .extension()
            .and_then(|e| e.to_str())
            .map(|e| format!(".{e}"))
            .unwrap_or_default();
        parse_music_title(&format!("{dir}{ext}"))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_title_over_the_limit_is_not_parsed() {
        let title = |n: usize| format!("Artist - {} (2020) [FLAC]", "é".repeat(n));
        assert!(parse_album_title(&title(400)).is_some());
        assert!(parse_album_title(&title(600)).is_none());
        assert!(parse_music_title(&title(600)).is_none());
        let search = SearchCriteriaPattern::new("Artist", &["é".into()]);
        assert!(search.parse(&title(600)).is_none());
    }

    /// The release group's offset is the title's: lowercasing "ẞ" (three
    /// bytes) gives "ß" (two), and must not shift the slice.
    #[test]
    fn a_release_group_after_a_letter_that_shrinks_lowercased() {
        assert_eq!(
            parse_release_group("Artist - Album - GROẞ-GRP"),
            Some("GRP".into())
        );
    }
}
