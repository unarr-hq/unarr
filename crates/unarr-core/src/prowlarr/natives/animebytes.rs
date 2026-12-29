//! AnimeBytes (`Definitions/AnimeBytes.cs`): the `scrape.php` JSON API,
//! keyed by the user name and passkey; release names are built from the
//! group's titles and the torrent's properties, with season and episode
//! numbers for Sonarr when the settings ask for them.

use std::time::Duration;

use chrono::{NaiveDateTime, Utc};
use serde_json::Value;

use super::gazelle::{by_date_desc, status_name};
use super::util::{self, Nvc, ACCEPT_JSON};
use super::{map_all, params, std_cat, Chain, ParseError, Side, Site, Spec};
use crate::prowlarr::caps::Capabilities;
use crate::prowlarr::cardigann::budget;
use crate::prowlarr::cardigann::http::Response;
use crate::prowlarr::categories::IndexerCategory;
use crate::prowlarr::release::{Protocol, Release, Torrent};
use crate::prowlarr::search::{Criteria, Kind};

static SPEC: Spec = Spec {
    rate_limit: Duration::from_secs(4),
    ..Spec::torrent("AnimeBytes", &["https://animebytes.tv/"])
};

const REMUX_RESOLUTIONS: &[&str] = &["1080i", "1080p", "2160p", "4K"];
const COMMON_RELEASE_GROUP_PROPERTIES: &[&str] = &["Softsubs", "Hardsubs", "RAW", "Translated"];
const EXCLUDED_EXTENSIONS: &[&str] = &[
    ".mka", ".mds", ".md5", ".nfo", ".sfv", ".ass", ".mks", ".srt", ".ssa", ".sup", ".jpeg", ".jpg", ".png",
    ".otf", ".ttf",
];

/// AnimeBytes with its settings (`AnimeBytesSettings`).
pub struct AnimeBytes {
    base_url: String,
    username: String,
    passkey: String,
    freeleech_only: bool,
    exclude_raw: bool,
    exclude_hentai: bool,
    search_by_year: bool,
    sonarr: bool,
    filenames: bool,
    japanese: bool,
    romaji: bool,
    alternative: bool,
}

pub fn site(implementation: &str, settings: &Value) -> Option<Box<dyn Site>> {
    if implementation != "AnimeBytes" {
        return None;
    }
    let b = |k: &str, default: bool| settings[k].as_bool().unwrap_or(default);
    Some(Box::new(AnimeBytes {
        base_url: super::base_url_of(&SPEC, settings),
        username: settings["username"].as_str().unwrap_or("").to_string(),
        passkey: settings["passkey"].as_str().unwrap_or("").to_string(),
        freeleech_only: b("freeleechOnly", false),
        exclude_raw: b("excludeRaw", false),
        exclude_hentai: b("excludeHentai", false),
        search_by_year: b("searchByYear", false),
        sonarr: b("enableSonarrCompatibility", true),
        filenames: b("useFilenameForSingleEpisodes", true),
        japanese: b("addJapaneseTitle", true),
        romaji: b("addRomajiTitle", true),
        alternative: b("addAlternativeTitle", true),
    }))
}

/// `CleanSearchTerm`: the episode number stripped, which the tracker cannot
/// search.
fn clean_search_term(term: &str) -> String {
    static A: util::Re = util::Re::new(|| util::regex(r"\W(\dx)?\d?\d$"));
    static B: util::Re = util::Re::new(|| util::regex(r"\W(S\d\d?E)?\d?\d$"));
    static C: util::Re = util::Re::new(|| util::regex(r"\W\d+$"));
    static D: util::Re = util::Re::new(|| util::regex(r"(?i)\bThe Movie$"));
    let t = util::replace_all(&A, term, "");
    let t = util::replace_all(&B, &t, "");
    let t = util::replace_all(&C, &t, "");
    util::replace_all(&D, t.trim(), "").trim().to_string()
}

/// `ParseYearFromSearchTerm`.
fn year_of(term: &str) -> Option<i32> {
    static YEAR: util::Re = util::Re::new(|| util::regex(r"\b((?:19|20)\d{2})$"));
    if term.trim().is_empty() {
        return None;
    }
    util::group(&YEAR, term, 1).and_then(|y| y.parse().ok())
}

/// `ParseSeasonFromTitles`.
fn season_of(titles: &[String]) -> Option<i32> {
    static ADVANCED: util::Re =
        util::Re::new(|| util::regex(r"(?i)\b(?:(\d+)(?:st|nd|rd|th) Season|Season (\d+))\b"));
    static CHARACTERS: util::Re = util::Re::new(|| util::regex(r"(I{2,})$"));
    static NUMBER: util::Re =
        util::Re::new(|| util::regex(r"\b(?<!Part[- ._])(?<!No\.[- ._])(?<!\d[/])(?<!\#)(?:S)?([2-9])$"));
    for title in titles {
        if let Ok(Some(c)) = ADVANCED.captures(title) {
            let n = c.get(2).or_else(|| c.get(1)).map(|m| m.as_str()).unwrap_or("");
            return n.parse().ok();
        }
        if let Some(i) = util::group(&CHARACTERS, title, 1) {
            return Some(i.len() as i32);
        }
        if let Some(n) = util::group(&NUMBER, title, 1) {
            return n.parse().ok();
        }
    }
    None
}

/// `string.Split(new[] { " | ", " / " }, TrimEntries | RemoveEmptyEntries)`.
fn split_properties(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut rest = text;
    loop {
        let next = [" | ", " / "]
            .iter()
            .filter_map(|s| rest.find(s).map(|i| (i, s.len())))
            .min_by_key(|(i, _)| *i);
        match next {
            Some((i, len)) => {
                out.push(rest[..i].trim().to_string());
                rest = &rest[i + len..];
            }
            None => {
                out.push(rest.trim().to_string());
                break;
            }
        }
    }
    out.retain(|p| !p.is_empty());
    out
}

/// `Path.GetExtension`.
fn extension(name: &str) -> &str {
    let file = name.rsplit(['/', '\\']).next().unwrap_or(name);
    match file.rfind('.') {
        Some(i) if i + 1 < file.len() => &file[i..],
        _ => "",
    }
}

fn push_unique(list: &mut Vec<String>, value: String, ignore_case: bool) {
    if budget::passed() {
        return;
    }
    let present = list.iter().any(|v| {
        if ignore_case {
            v.to_lowercase() == value.to_lowercase()
        } else {
            *v == value
        }
    });
    if !present {
        list.push(value);
    }
}

/// `HashUtil.CalculateMd5`: MD5 of the text's ASCII bytes (`?` for the
/// others), in upper-case hexadecimal.
pub fn md5_hex(text: &str) -> String {
    let bytes: Vec<u8> = text
        .chars()
        .map(|c| if c.is_ascii() { c as u8 } else { b'?' })
        .collect();
    md5(&bytes).iter().map(|b| format!("{b:02X}")).collect()
}

fn md5(input: &[u8]) -> [u8; 16] {
    const S: [u32; 64] = [
        7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22, 5, 9, 14, 20, 5, 9, 14, 20, 5, 9, 14, 20,
        5, 9, 14, 20, 4, 11, 16, 23, 4, 11, 16, 23, 4, 11, 16, 23, 4, 11, 16, 23, 6, 10, 15, 21, 6, 10, 15,
        21, 6, 10, 15, 21, 6, 10, 15, 21,
    ];
    let k: Vec<u32> = (0..64)
        .map(|i| ((i as f64 + 1.0).sin().abs() * 4294967296.0) as u32)
        .collect();
    let (mut a0, mut b0, mut c0, mut d0) = (0x67452301u32, 0xefcdab89u32, 0x98badcfeu32, 0x10325476u32);
    let mut msg = input.to_vec();
    let bit_len = (input.len() as u64).wrapping_mul(8);
    msg.push(0x80);
    while msg.len() % 64 != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&bit_len.to_le_bytes());
    for chunk in msg.chunks(64) {
        let m: Vec<u32> = chunk
            .chunks(4)
            .map(|w| u32::from_le_bytes([w[0], w[1], w[2], w[3]]))
            .collect();
        let (mut a, mut b, mut c, mut d) = (a0, b0, c0, d0);
        for i in 0..64 {
            let (f, g) = match i / 16 {
                0 => ((b & c) | (!b & d), i),
                1 => ((d & b) | (!d & c), (5 * i + 1) % 16),
                2 => (b ^ c ^ d, (3 * i + 5) % 16),
                _ => (c ^ (b | !d), (7 * i) % 16),
            };
            let f = f.wrapping_add(a).wrapping_add(k[i]).wrapping_add(m[g]);
            a = d;
            d = c;
            c = b;
            b = b.wrapping_add(f.rotate_left(S[i]));
        }
        a0 = a0.wrapping_add(a);
        b0 = b0.wrapping_add(b);
        c0 = c0.wrapping_add(c);
        d0 = d0.wrapping_add(d);
    }
    let mut out = [0u8; 16];
    for (i, v) in [a0, b0, c0, d0].iter().enumerate() {
        out[i * 4..i * 4 + 4].copy_from_slice(&v.to_le_bytes());
    }
    out
}

impl AnimeBytes {
    fn request(
        &self,
        c: &Criteria,
        caps: &Capabilities,
        search_type: &str,
    ) -> crate::prowlarr::cardigann::http::Request {
        let term = util::sanitized(c.search_term.as_deref()).trim().to_string();
        let search = clean_search_term(&term);
        let mut p = Nvc::new();
        p.add("username", self.username.clone());
        p.add("torrent_pass", self.passkey.clone());
        p.add("sort", "grouptime");
        p.add("way", "desc");
        p.add("type", search_type);
        p.add("searchstr", search.clone());
        p.add("limit", if search.trim().is_empty() { "20" } else { "50" });
        if self.search_by_year && search_type == "anime" {
            if let Some(y) = year_of(&term).filter(|y| *y > 0) {
                p.set("year", y.to_string());
            }
        }
        if search_type == "music" && c.kind == Kind::Music {
            if let Some(a) = c.artist.as_deref().filter(|a| !a.trim().is_empty() && *a != "VA") {
                p.set("artistnames", a);
            }
            if let Some(a) = c.album.as_deref().filter(|a| !a.trim().is_empty()) {
                p.set("groupname", a);
            }
            if let Some(y) = c.year.filter(|y| *y > 0) {
                p.set("year", y.to_string());
            }
        }
        let mut cats: Vec<String> = Vec::new();
        for cat in caps.categories.map_to_trackers(&c.categories) {
            if !cats.contains(&cat) {
                cats.push(cat);
            }
        }
        if !cats.is_empty() && c.kind == Kind::Tv && c.season.is_some_and(|s| s > 0) {
            cats.retain(|cat| {
                !matches!(
                    cat.as_str(),
                    "anime[tv_special]" | "anime[ova]" | "anime[dvd_special]" | "anime[bd_special]"
                )
            });
        }
        for cat in &cats {
            p.set(cat, "1");
        }
        if self.freeleech_only {
            p.set("freeleech", "1");
        }
        if self.exclude_hentai && search_type == "anime" {
            p.set("hentai", "0");
        }
        let url = format!(
            "{}/scrape.php?{}",
            self.base_url.trim_end_matches('/'),
            p.query_string()
        );
        util::indexer_request(&url, Some(ACCEPT_JSON))
    }

    #[allow(clippy::too_many_arguments)]
    fn release(
        &self,
        title: String,
        guid: String,
        details: &str,
        torrent: &Value,
        year: Option<i64>,
        categories: &Option<Vec<IndexerCategory>>,
        description: &Option<String>,
        published: Option<chrono::DateTime<Utc>>,
        minimum_seed_time: i64,
    ) -> Release {
        let seeders = util::int(torrent, "Seeders");
        let mut r = Release::new(Protocol::Torrent);
        r.title = Some(title);
        r.year = year.unwrap_or(0);
        r.info_url = Some(details.to_string());
        r.guid = Some(guid);
        r.download_url = util::text(torrent, "Link");
        r.publish_date = published;
        r.categories = categories.clone().unwrap_or_default();
        r.description = description.clone();
        r.size = Some(util::int(torrent, "Size"));
        r.grabs = Some(util::int(torrent, "Snatched") as i32);
        r.files = Some(util::int(torrent, "FileCount") as i32);
        r.torrent = Some(Torrent {
            seeders: Some(seeders as i32),
            peers: Some((seeders + util::int(torrent, "Leechers")) as i32),
            download_volume_factor: Some(util::float(torrent, "RawDownMultiplier").unwrap_or(0.0)),
            upload_volume_factor: Some(util::float(torrent, "RawUpMultiplier").unwrap_or(0.0)),
            minimum_ratio: Some(1.0),
            minimum_seed_time: Some(minimum_seed_time),
            ..Torrent::default()
        });
        r
    }
}

impl Site for AnimeBytes {
    fn spec(&self) -> &Spec {
        &SPEC
    }

    fn base_url(&self) -> &str {
        &self.base_url
    }

    fn capabilities(&self) -> Capabilities {
        let mut caps = Capabilities {
            tv: params(&["q", "season", "ep"]),
            movie: params(&["q"]),
            music: params(&["q", "artist", "album", "year"]),
            book: params(&["q"]),
            ..Capabilities::default()
        };
        map_all(
            &mut caps,
            &[
                ("anime[tv_series]", "TVAnime", "TV Series"),
                ("anime[tv_special]", "TVAnime", "TV Special"),
                ("anime[ova]", "TVAnime", "OVA"),
                ("anime[ona]", "TVAnime", "ONA"),
                ("anime[dvd_special]", "TVAnime", "DVD Special"),
                ("anime[bd_special]", "TVAnime", "BD Special"),
                ("anime[movie]", "Movies", "Movie"),
                ("audio", "Audio", "Music"),
                ("gamec[game]", "Console", "Game"),
                ("gamec[game]", "PCGames", "Game"),
                ("gamec[visual_novel]", "Console", "Game Visual Novel"),
                ("gamec[visual_novel]", "PCGames", "Game Visual Novel"),
                ("printedtype[manga]", "BooksComics", "Manga"),
                ("printedtype[oneshot]", "BooksComics", "Oneshot"),
                ("printedtype[anthology]", "BooksComics", "Anthology"),
                ("printedtype[manhwa]", "BooksComics", "Manhwa"),
                ("printedtype[light_novel]", "BooksComics", "Light Novel"),
                ("printedtype[artbook]", "BooksComics", "Artbook"),
            ],
        );
        caps
    }

    fn requests(&self, c: &Criteria, caps: &Capabilities) -> Chain {
        let kind = if c.kind == Kind::Music { "music" } else { "anime" };
        Chain::single(self.request(c, caps, kind))
    }

    fn login_needed(&self, _response: &Response) -> bool {
        false
    }

    fn parse(
        &self,
        r: &Response,
        _caps: &Capabilities,
        _side: &mut Side,
    ) -> Result<Vec<Release>, ParseError> {
        if r.status != 200 {
            return Err(ParseError::Indexer(format!(
                "Unexpected response status {} code from indexer request",
                status_name(r.status)
            )));
        }
        let content_type = r.content_type().unwrap_or("");
        if !content_type.contains(ACCEPT_JSON) {
            return Err(ParseError::Indexer(format!(
                "Unexpected response header {content_type} from indexer request, expected {ACCEPT_JSON}"
            )));
        }
        let json = util::json_of(&r.data).map_err(ParseError::Other)?;
        if let Some(e) = util::text(&json, "Error").filter(|e| !e.trim().is_empty()) {
            return Err(ParseError::Indexer(format!(
                "Unexpected response from indexer request: {e}"
            )));
        }
        let mut out = util::Releases::default();
        if util::int(&json, "Matches") == 0 {
            return Ok(Vec::new());
        }
        static SEASON: util::Re = util::Re::new(|| util::regex(r"\bSeason (\d+)\b"));
        static EPISODE: util::Re = util::Re::new(|| util::regex(r"\bEpisode (\d+)\b"));
        static H265: util::Re = util::Re::new(|| util::regex(r"(?i)\b(H\.?265)\b"));
        static H264: util::Re = util::Re::new(|| util::regex(r"(?i)\b(H\.?264)\b"));
        for group in util::items(&json, "Groups") {
            let category_name = util::text(group, "CategoryName").unwrap_or_default();
            let description = util::text(group, "Description");
            let year = util::opt_int(group, "Year");
            let group_name = util::text(group, "GroupName").unwrap_or_default();
            let mut main_title = util::html_decode(&util::text(group, "FullName").unwrap_or_default());
            if let Some(series) = util::text(group, "SeriesName").filter(|s| !s.trim().is_empty()) {
                main_title = series;
            }
            let mut synonyms: Vec<String> = vec![main_title];
            if let Some(syn) =
                util::prop(group, "SynonymnsV2").filter(|s| s.as_object().is_some_and(|o| !o.is_empty()))
            {
                let get = |k: &str| {
                    syn.get(k)
                        .and_then(Value::as_str)
                        .filter(|v| !v.trim().is_empty())
                };
                if self.japanese {
                    if let Some(j) = get("Japanese") {
                        push_unique(&mut synonyms, j.trim().to_string(), true);
                    }
                }
                if self.romaji {
                    if let Some(j) = get("Romaji") {
                        push_unique(&mut synonyms, j.trim().to_string(), true);
                    }
                }
                if self.alternative {
                    if let Some(alt) = get("Alternative") {
                        for a in alt.split(',').map(str::trim).filter(|a| !a.is_empty()) {
                            push_unique(&mut synonyms, a.to_string(), true);
                        }
                    }
                }
            }
            let mut categories: Option<Vec<IndexerCategory>> = None;
            for torrent in util::items(group, "Torrents") {
                if budget::passed() {
                    return Err(ParseError::Other(budget::EXPIRED.into()));
                }
                if self.freeleech_only && util::float(torrent, "RawDownMultiplier").unwrap_or(0.0) != 0.0 {
                    continue;
                }
                let id = util::int(torrent, "ID");
                let upload = util::text(torrent, "UploadTime").unwrap_or_default();
                let published = NaiveDateTime::parse_from_str(&upload, "%Y-%m-%d %H:%M:%S")
                    .map_err(|_| {
                        ParseError::Other(format!(
                            "String '{upload}' was not recognized as a valid DateTime."
                        ))
                    })?
                    .and_utc();
                let details = format!("{}torrent/{id}/group", self.base_url);
                let size = util::int(torrent, "Size");
                let minimum_seed_time = 259200 + ((size / 1_073_741_824) * 18000) as i32 as i64;
                let files: Vec<String> = util::items(torrent, "FileList")
                    .iter()
                    .map(|f| util::text(f, "filename").unwrap_or_default())
                    .collect();
                let mut properties: Vec<String> = Vec::new();
                for p in split_properties(&util::html_decode(
                    &util::text(torrent, "Property").unwrap_or_default(),
                )) {
                    if p.to_lowercase().contains("freeleech") {
                        continue;
                    }
                    push_unique(&mut properties, p, false);
                }
                if properties.iter().any(|p| p.starts_with("M2TS")) {
                    push_unique(&mut properties, "BR-DISK".into(), false);
                }
                let blu_ray = properties
                    .iter()
                    .any(|p| p == "RAW" || p.starts_with("M2TS") || p.starts_with("ISO"));
                if self.exclude_raw && blu_ray {
                    continue;
                }
                let remux = files.iter().any(|f| f.to_lowercase().contains("remux"));
                let mut mapped: Vec<String> = Vec::new();
                for p in properties {
                    let mut p = p;
                    if blu_ray {
                        p = util::replace_all(&H265, &p, "HEVC");
                        p = util::replace_all(&H264, &p, "AVC");
                    }
                    if remux && REMUX_RESOLUTIONS.iter().any(|r| r.eq_ignore_ascii_case(&p)) {
                        p.push_str(" Remux");
                    }
                    push_unique(&mut mapped, p, false);
                }
                let properties = mapped;
                let mut season: Option<i32> = None;
                let mut episode: Option<i32> = None;
                let mut release_info = if self.sonarr && category_name == "Anime" {
                    "S01".to_string()
                } else {
                    String::new()
                };
                let edition = util::prop(torrent, "EditionData")
                    .and_then(|e| util::text(e, "EditionTitle"))
                    .filter(|e| !e.trim().is_empty());
                if let Some(edition) = edition {
                    release_info = util::html_decode(&edition);
                    if self.sonarr {
                        if let Some(s) = util::group(&SEASON, &release_info, 1) {
                            season = Some(
                                crate::prowlarr::cardigann::parseutil::coerce_int(&s)
                                    .map_err(ParseError::Other)?,
                            );
                        }
                    }
                    if let Some(e) = util::group(&EPISODE, &release_info, 1) {
                        episode = Some(
                            crate::prowlarr::cardigann::parseutil::coerce_int(&e)
                                .map_err(ParseError::Other)?,
                        );
                    }
                }
                if self.sonarr && category_name == "Anime" && season.is_none() {
                    season = season_of(&synonyms);
                }
                if episode.is_some_and(|e| e > 0) && season.is_none() {
                    release_info = format!(" - {:02}", episode.unwrap_or(0));
                } else if self.sonarr && season.is_some_and(|s| s > 0) {
                    release_info = format!("S{:02}", season.unwrap_or(0));
                    if let Some(e) = episode.filter(|e| *e > 0) {
                        release_info.push_str(&format!("E{e:02} - {e:02}"));
                    }
                }
                let release_info = release_info.trim().to_string();
                if matches!(group_name.as_str(), "TV Special" | "DVD Special" | "BD Special") {
                    continue;
                }
                let has = |p: &str| properties.iter().any(|x| x == p);
                let cats = |names: &[&str]| Some(names.iter().map(|n| std_cat(n)).collect::<Vec<_>>());
                if matches!(group_name.as_str(), "TV Series" | "OVA" | "ONA") {
                    categories = cats(&["TVAnime"]);
                }
                if matches!(group_name.as_str(), "Movie" | "Live Action Movie") {
                    categories = cats(&["Movies"]);
                }
                if matches!(
                    category_name.as_str(),
                    "Manga"
                        | "Oneshot"
                        | "Anthology"
                        | "Manhwa"
                        | "Manhua"
                        | "Light Novel"
                        | "Novel"
                        | "Artbook"
                ) {
                    categories = cats(&["BooksComics"]);
                }
                if matches!(category_name.as_str(), "Game" | "Visual Novel") {
                    if has("PSP") {
                        categories = cats(&["Console", "ConsolePSP"]);
                    }
                    if has("PS3") {
                        categories = cats(&["Console", "ConsolePS3"]);
                    }
                    if has("PS Vita") {
                        categories = cats(&["Console", "ConsolePSVita"]);
                    }
                    if has("3DS") {
                        categories = cats(&["Console", "Console3DS"]);
                    }
                    if has("NDS") {
                        categories = cats(&["Console", "ConsoleNDS"]);
                    }
                    if ["PSX", "PS2", "SNES", "NES", "GBA", "Switch", "N64"]
                        .iter()
                        .any(|p| has(p))
                    {
                        categories = cats(&["Console", "ConsoleOther"]);
                    }
                    if has("PC") {
                        categories = cats(&["PCGames"]);
                    }
                }
                if matches!(
                    category_name.as_str(),
                    "Single"
                        | "EP"
                        | "Album"
                        | "Compilation"
                        | "Soundtrack"
                        | "Remix CD"
                        | "PV"
                        | "Live Album"
                        | "Image CD"
                        | "Drama CD"
                        | "Vocal CD"
                ) {
                    categories = if properties.iter().any(|p| p.contains("Lossless")) {
                        cats(&["Audio", "AudioLossless"])
                    } else if properties.iter().any(|p| p.contains("MP3")) {
                        cats(&["Audio", "AudioMP3"])
                    } else {
                        cats(&["Audio", "AudioOther"])
                    };
                }
                let release_group = properties
                    .iter()
                    .rev()
                    .find(|p| {
                        COMMON_RELEASE_GROUP_PROPERTIES
                            .iter()
                            .any(|c| p.to_lowercase().starts_with(&c.to_lowercase()))
                            && p.contains('(')
                            && p.contains(')')
                    })
                    .and_then(|p| {
                        let start = p.find('(')?;
                        let end = p.find(')')?;
                        p.get(start + 1..end).map(|g| format!("[{g}] "))
                    })
                    .unwrap_or_default();
                let info_string: String = properties.iter().map(|p| format!("[{p}]")).collect();
                if self.filenames {
                    let mut single = files.clone();
                    if single.len() > 1 {
                        single.retain(|f| {
                            let ext = extension(f);
                            !EXCLUDED_EXTENSIONS.iter().any(|x| x.eq_ignore_ascii_case(ext))
                        });
                    }
                    if single.len() == 1 {
                        let file = single[0].clone();
                        let guid = format!("{details}?nh={}", md5_hex(&file));
                        out.push(self.release(
                            file,
                            guid,
                            &details,
                            torrent,
                            year,
                            &categories,
                            &description,
                            Some(published),
                            minimum_seed_time,
                        ))?;
                    }
                }
                let year_text = year.map(|y| y.to_string()).unwrap_or_default();
                let use_year = year.is_some_and(|y| y > 0) && files.iter().any(|f| f.contains(&year_text));
                for title in &synonyms {
                    let name = if matches!(group_name.as_str(), "Movie" | "Live Action Movie") {
                        format!("{release_group}{title} {year_text} {info_string}")
                    } else {
                        format!(
                            "{release_group}{title}{} {release_info} {info_string}",
                            if use_year {
                                format!(" {year_text}")
                            } else {
                                String::new()
                            }
                        )
                    };
                    let guid = format!("{details}?nh={}", md5_hex(title));
                    out.push(self.release(
                        name.trim().to_string(),
                        guid,
                        &details,
                        torrent,
                        year,
                        &categories,
                        &description,
                        Some(published),
                        minimum_seed_time,
                    ))?;
                }
            }
        }
        Ok(by_date_desc(out.list))
    }

    fn cleanup(&self, releases: Vec<Release>, c: &Criteria) -> Vec<Release> {
        if !c.is_rss() {
            return releases;
        }
        let day_ago = Utc::now() - chrono::Duration::days(1);
        releases
            .into_iter()
            .enumerate()
            .filter(|(i, r)| r.publish_date.is_some_and(|d| d > day_ago) || *i < 20)
            .map(|(_, r)| r)
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::prowlarr::natives::testing;

    #[test]
    fn md5_is_the_original_hash() {
        assert_eq!(md5_hex(""), "D41D8CD98F00B204E9800998ECF8427E");
        assert_eq!(md5_hex("abc"), "900150983CD24FB0D6963F7D28E17F72");
    }

    #[allow(clippy::too_many_arguments)]
    fn check(
        r: &Release,
        title: &str,
        id: i64,
        nh: &str,
        date: &str,
        size: i64,
        leechers: i32,
        seeders: i32,
        files: i32,
        mst: i64,
    ) {
        assert_eq!(r.title.as_deref(), Some(title));
        assert_eq!(r.protocol, Protocol::Torrent);
        assert_eq!(
            r.download_url.as_deref(),
            Some(format!("https://animebytes.tv/torrent/{id}/download/somepass").as_str())
        );
        assert_eq!(
            r.info_url.as_deref(),
            Some(format!("https://animebytes.tv/torrent/{id}/group").as_str())
        );
        assert_eq!(
            r.guid.as_deref(),
            Some(format!("https://animebytes.tv/torrent/{id}/group?nh={nh}").as_str())
        );
        assert_eq!(r.comment_url, None);
        assert_eq!(r.indexer, "AnimeBytes");
        assert_eq!(
            r.publish_date
                .map(|d| d.format("%Y-%m-%d %H:%M:%S").to_string())
                .as_deref(),
            Some(date)
        );
        assert_eq!(r.size, Some(size));
        let t = r.torrent.as_ref().expect("a torrent");
        assert_eq!((t.info_hash.as_deref(), t.magnet_url.as_deref()), (None, None));
        assert_eq!(t.peers, Some(leechers + seeders));
        assert_eq!(t.seeders, Some(seeders));
        assert_eq!(r.files, Some(files));
        assert_eq!(t.minimum_seed_time, Some(mst));
    }

    /// `AnimeBytesFixture.should_parse_recent_feed_from_animebytes`.
    #[test]
    fn animebytes_parses_its_recent_feed() {
        let settings = serde_json::json!({"baseUrl": "https://animebytes.tv/", "username": "someuser", "passkey": "somepass"});
        let site = site("AnimeBytes", &settings).expect("the class");
        let criteria = Criteria {
            search_term: Some("test".into()),
            categories: vec![2000, 5000],
            ..Criteria::default()
        };
        let releases = testing::fetch(
            site.as_ref(),
            "AnimeBytes/recentfeed.json",
            "application/json",
            &criteria,
        );
        assert_eq!(releases.len(), 39);
        check(&releases[3], "[SubsPlease] One Piece: The Great Gold Pirate - 1059 [Web][MKV][h264][720p][AAC 2.0][Softsubs (SubsPlease)][Episode 1059]", 1043925, "0F6BB43603CC07F4C804B9A29139F852", "2023-04-23 02:06:08", 743629489, 1, 114, 1, 259200);
        check(
            &releases[20],
            "[GHOST] BLEACH S03 [Blu-ray][MKV][h265 10-bit][1080p][AC3 2.0][Dual Audio][Softsubs (GHOST)]",
            1031203,
            "F7C73EF631FE269D3A7F10BD12EC99A1",
            "2023-04-03 03:14:35",
            24498538059,
            2,
            12,
            22,
            655200,
        );
        check(&releases[23], "[Polarwindz] Cowboy Bebop: Tengoku no Tobira 2001 [Blu-ray][MKV][h265 10-bit][1080p][Opus 5.1][Softsubs (Polarwindz)]", 959397, "D63895DA87A25239C11F9823F46000E1", "2023-04-02 05:00:43", 13090646841, 1, 5, 1, 475200);
        check(&releases[5], "[SubsPlease] Dr. STONE: NEW WORLD S03E03 - 03 [Web][MKV][h264][720p][AAC 2.0][Softsubs (SubsPlease)][Episode 3]", 1041495, "8B78B0DD3BCC6068BFCD927E4AC674F6", "2023-04-20 14:32:29", 748209543, 3, 137, 1, 259200);
        check(&releases[28], "[-ZR-] Dr. STONE: STONE WARS 2021 S02 [Web][MKV][h264][1080p][AAC 2.0][Dual Audio][Softsubs (-ZR-)]", 944509, "FDCAA1EAB36D7C802F1E4B13DAE5EED7", "2021-06-03 20:30:00", 16611719364, 1, 31, 11, 529200);
        check(
            &releases[37],
            "[HorribleSubs] Dr. STONE S01 [Web][MKV][h264][720p][AAC 2.0][Softsubs (HorribleSubs)]",
            430074,
            "32279E138015D8718B2B4B49AEF64574",
            "2019-12-13 17:02:48",
            16366224176,
            1,
            33,
            24,
            529200,
        );
    }

    /// Each release has its group's description: the releases of an answer
    /// are bounded by the memory they take, whatever their number.
    #[test]
    fn the_releases_of_an_answer_are_bounded() {
        let settings = serde_json::json!({"baseUrl": "https://animebytes.tv/", "username": "someuser", "passkey": "somepass"});
        let site = site("AnimeBytes", &settings).expect("the class");
        let parse = |description: usize| {
            let torrents: Vec<Value> = (0..20)
                .map(|id| serde_json::json!({"ID": id, "UploadTime": "2026-12-01 10:00:00", "Size": 1}))
                .collect();
            let synonyms: Vec<String> = (0..19).map(|i| format!("Name {i}x")).collect();
            let body = serde_json::json!({"Matches": 1, "Groups": [{
                "CategoryName": "Anime",
                "GroupName": "TV Series",
                "FullName": "A Name",
                "Description": "d".repeat(description),
                "SynonymnsV2": {"Alternative": synonyms.join(",")},
                "Torrents": torrents,
            }]});
            let answer = testing::response(
                "https://animebytes.tv/scrape.php",
                "application/json",
                body.to_string().into_bytes(),
            );
            site.parse(&answer, &site.capabilities(), &mut Side::default())
        };
        assert_eq!(parse(1000).expect("read").len(), 400);
        assert_eq!(
            parse(1024 * 1024).unwrap_err(),
            ParseError::Other(budget::TOO_LARGE.into())
        );
    }
}
