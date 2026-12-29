//! The Gazelle family (`Definitions/Gazelle`): `GazelleBase` and its
//! request generator and parser, and the sites built on them: AlphaRatio,
//! BrokenStones, DesiGaane, DICMusic, GreatPosterWall and Secret Cinema.
//! Their API is the Gazelle tracker's `ajax.php?action=browse`; the login
//! a form on `login.php`, or a cookie for the sites that take one.

use std::time::Duration;

use serde_json::Value;

use super::util::{self, add_query_param, combine_path, html_decode, Nvc, ACCEPT_JSON};
use super::{map_all, params, std_cat, Chain, Login, LoginState, ParseError, Side, Site, Spec};
use crate::prowlarr::caps::Capabilities;
use crate::prowlarr::cardigann::http::{cookie_header_to_pairs, Method, Request, Response};
use crate::prowlarr::release::{Protocol, Release, Torrent};
use crate::prowlarr::search::{Criteria, Kind};

/// `GazelleFreeleechTokenAction`.
const TOKEN_PREFERRED: i64 = 1;
const TOKEN_REQUIRED: i64 = 2;

/// Which site of the family.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Variant {
    AlphaRatio,
    BrokenStones,
    DesiGaane,
    DicMusic,
    GreatPosterWall,
    SecretCinema,
}

static ALPHA_RATIO: Spec = Spec {
    rate_limit: Duration::from_secs(3),
    page_size: 50,
    supports_pagination: true,
    ..Spec::torrent("AlphaRatio", &["https://alpharatio.cc/"])
};
static BROKEN_STONES: Spec = Spec {
    page_size: 50,
    ..Spec::torrent("BrokenStones", &["https://brokenstones.is/"])
};
static DESI_GAANE: Spec = Spec {
    page_size: 50,
    ..Spec::torrent("DesiGaane", &["https://desigaane.rocks/"])
};
static DIC_MUSIC: Spec = Spec {
    page_size: 50,
    legacy_urls: &["https://dicmusic.club/"],
    ..Spec::torrent("DICMusic", &["https://dicmusic.com/"])
};
static GREAT_POSTER_WALL: Spec = Spec {
    page_size: 50,
    ..Spec::torrent("GreatPosterWall", &["https://greatposterwall.com/"])
};
static SECRET_CINEMA: Spec = Spec {
    page_size: 50,
    ..Spec::torrent("SecretCinema", &["https://secret-cinema.pw/"])
};

/// A Gazelle site with its settings (`GazelleSettings` and the sites'
/// own).
pub struct Gazelle {
    variant: Variant,
    spec: &'static Spec,
    base_url: String,
    username: String,
    password: String,
    /// `GazelleUserPassOrCookieSettings.Cookie` (DICMusic, GreatPosterWall).
    cookie: Option<String>,
    use_token: i64,
    freeleech_only: bool,
    exclude_scene: bool,
}

pub fn site(implementation: &str, settings: &Value) -> Option<Box<dyn Site>> {
    let (variant, spec) = match implementation {
        "AlphaRatio" => (Variant::AlphaRatio, &ALPHA_RATIO),
        "BrokenStones" => (Variant::BrokenStones, &BROKEN_STONES),
        "DesiGaane" => (Variant::DesiGaane, &DESI_GAANE),
        "DICMusic" => (Variant::DicMusic, &DIC_MUSIC),
        "GreatPosterWall" => (Variant::GreatPosterWall, &GREAT_POSTER_WALL),
        "SecretCinema" => (Variant::SecretCinema, &SECRET_CINEMA),
        _ => return None,
    };
    let s = |k: &str| settings[k].as_str().unwrap_or("").to_string();
    let cookie = matches!(variant, Variant::DicMusic | Variant::GreatPosterWall)
        .then(|| s("cookie"))
        .filter(|c| !c.trim().is_empty());
    Some(Box::new(Gazelle {
        variant,
        spec,
        base_url: super::base_url_of(spec, settings),
        username: s("username"),
        password: s("password"),
        cookie,
        use_token: settings["useFreeleechToken"].as_i64().unwrap_or(0),
        freeleech_only: settings["freeleechOnly"].as_bool().unwrap_or(false),
        exclude_scene: settings["excludeScene"].as_bool().unwrap_or(false),
    }))
}

impl Gazelle {
    fn login_url(&self) -> String {
        format!("{}login.php", self.base_url)
    }

    /// `GazelleRequestGenerator.GetBasicSearchParameters`, with the sites'
    /// additions.
    fn basic_parameters(&self, c: &Criteria, caps: &Capabilities, term: &str) -> Nvc {
        let mut p = Nvc::of(&[("action", "browse"), ("order_by", "time"), ("order_way", "desc")]);
        if !term.trim().is_empty() {
            p.set("searchstr", term.replace('.', " "));
        }
        if !c.categories.is_empty() {
            for cat in caps.categories.map_to_trackers(&c.categories) {
                p.set(&format!("filter_cat[{cat}]"), "1");
            }
        }
        match self.variant {
            Variant::AlphaRatio => {
                if self.freeleech_only {
                    p.set("freetorrent", "1");
                }
                if self.exclude_scene {
                    p.set("scene", "0");
                }
                if let (Some(limit), Some(offset)) = (c.limit.filter(|l| *l > 0), c.offset.filter(|o| *o > 0))
                {
                    p.set("page", (offset / limit + 1).to_string());
                }
            }
            Variant::GreatPosterWall if self.freeleech_only => p.set("freetorrent", "1"),
            _ => {}
        }
        p
    }

    fn request(&self, p: &Nvc) -> Request {
        let mut r = util::indexer_request(
            &format!("{}ajax.php?{}", self.base_url, p.query_string()),
            Some(ACCEPT_JSON),
        );
        r.allow_auto_redirect = false;
        r
    }

    /// `GetInfoUrl`.
    fn info_url(&self, group: &str, torrent: i64) -> String {
        let u = combine_path(&self.base_url, "/torrents.php");
        add_query_param(
            &add_query_param(&u, "id", group),
            "torrentid",
            &torrent.to_string(),
        )
    }

    /// `GetDownloadUrl`.
    fn download_url(&self, torrent: i64, can_use_token: bool) -> String {
        let u = combine_path(&self.base_url, "/torrents.php");
        let mut u = add_query_param(
            &add_query_param(&u, "action", "download"),
            "id",
            &torrent.to_string(),
        );
        if self.variant == Variant::SecretCinema {
            if matches!(self.use_token, TOKEN_PREFERRED | TOKEN_REQUIRED) {
                u = add_query_param(&u, "useToken", "1");
            }
        } else if matches!(self.use_token, TOKEN_PREFERRED | TOKEN_REQUIRED) && can_use_token {
            u = add_query_param(&u, "usetoken", "1");
        }
        u
    }

    /// `GetPosterUrl`.
    fn poster_url(&self, cover: Option<String>) -> Option<String> {
        let cover = cover.filter(|c| !c.is_empty())?;
        Some(if cover.starts_with("http") {
            cover
        } else {
            combine_path(&self.base_url, &cover)
        })
    }

    /// The checks every parser of the family starts with.
    fn check(&self, r: &Response, side: &mut Side) -> Result<Value, ParseError> {
        if r.status != 200 {
            if self.variant == Variant::GreatPosterWall && r.has_redirect() {
                let to = r.redirect_url();
                if to.to_lowercase().contains("/login.php") {
                    side.forget_cookies = true;
                    return Err(ParseError::Indexer("We are being redirected to the login page. Most likely your session expired or was killed. Recheck your cookie or credentials and try testing the indexer.".into()));
                }
                return Err(ParseError::Indexer(format!(
                    "Redirected to {to} from indexer request"
                )));
            }
            if self.variant != Variant::GreatPosterWall {
                side.forget_cookies = true;
            }
            let error = util::json_of(&r.data).ok().and_then(|v| util::text(&v, "error"));
            return Err(ParseError::Indexer(format!(
                "Unexpected response status {} code from indexer request: {}",
                status_name(r.status),
                error.as_deref().unwrap_or("Check the logs for more information.")
            )));
        }
        let content_type = r.content_type().unwrap_or("");
        if !content_type.contains(ACCEPT_JSON) {
            if self.variant != Variant::GreatPosterWall {
                side.forget_cookies = true;
            }
            return Err(ParseError::Indexer(format!(
                "Unexpected response header {content_type} from indexer request, expected {ACCEPT_JSON}"
            )));
        }
        util::json_of(&r.data).map_err(ParseError::Other)
    }

    fn categories(
        caps: &Capabilities,
        category: Option<String>,
    ) -> Vec<crate::prowlarr::categories::IndexerCategory> {
        match category {
            Some(c) if !c.contains("Select Category") => caps.categories.map_tracker_desc_to_newznab(&c),
            _ => caps.categories.map_tracker_to_newznab("1"),
        }
    }

    /// `GazelleParser.ParseResponse`.
    fn parse_gazelle(&self, json: &Value, caps: &Capabilities) -> Result<Vec<Release>, ParseError> {
        let mut out = util::Releases::default();
        let Some(results) = success_results(json) else {
            return Ok(Vec::new());
        };
        for result in results {
            let poster = self.poster_url(util::text(result, "cover"));
            let group = util::text(result, "groupId").unwrap_or_default();
            if let Some(torrents) = util::prop(result, "torrents").and_then(Value::as_array) {
                for t in torrents {
                    let free = util::flag(t, "isFreeLeech")
                        || util::flag(t, "isNeutralLeech")
                        || util::flag(t, "isPersonalFreeLeech");
                    let can_token = util::flag(t, "canUseToken");
                    if self.use_token == TOKEN_REQUIRED && !can_token && !free {
                        continue;
                    }
                    let id = util::int(t, "torrentId");
                    let mut title = format!(
                        "{} - {} ({}) [{} {}] [{}]",
                        util::text(result, "artist").unwrap_or_default(),
                        util::text(result, "groupName").unwrap_or_default(),
                        util::text(result, "groupYear").unwrap_or_default(),
                        util::text(t, "format").unwrap_or_default(),
                        util::text(t, "encoding").unwrap_or_default(),
                        util::text(t, "media").unwrap_or_default(),
                    );
                    if util::flag(t, "hasCue") {
                        title.push_str(" [Cue]");
                    }
                    let info = self.info_url(&group, id);
                    let seeders = util::parse_long(util::text(t, "seeders").as_deref())?;
                    let leechers = util::parse_long(util::text(t, "leechers").as_deref())?;
                    let mut r = Release::new(Protocol::Torrent);
                    r.guid = Some(info.clone());
                    r.info_url = Some(info);
                    r.download_url = Some(self.download_url(id, can_token && !free));
                    r.title = Some(html_decode(&title));
                    r.files = Some(util::int(t, "fileCount") as i32);
                    r.grabs = util::opt_int(t, "snatches").map(|n| n as i32);
                    r.size = Some(util::parse_long(util::text(t, "size").as_deref())?);
                    r.publish_date = util::json_date(t, "time");
                    r.poster_url = poster.clone();
                    r.categories = Self::categories(caps, util::text(t, "category"));
                    r.torrent = Some(Torrent {
                        seeders: Some(seeders as i32),
                        peers: Some((leechers + seeders) as i32),
                        scene: Some(util::flag(t, "scene")),
                        download_volume_factor: Some(if free { 0.0 } else { 1.0 }),
                        upload_volume_factor: Some(if util::flag(t, "isNeutralLeech") { 0.0 } else { 1.0 }),
                        ..Torrent::default()
                    });
                    out.push(r)?;
                }
            } else {
                let free = util::flag(result, "isFreeLeech")
                    || util::flag(result, "isNeutralLeech")
                    || util::flag(result, "isPersonalFreeLeech");
                let can_token = util::flag(result, "canUseToken");
                if self.use_token == TOKEN_REQUIRED && !can_token && !free {
                    continue;
                }
                let id = util::int(result, "torrentId");
                let info = self.info_url(&group, id);
                let seeders = util::parse_long(util::text(result, "seeders").as_deref())?;
                let leechers = util::parse_long(util::text(result, "leechers").as_deref())?;
                let mut r = Release::new(Protocol::Torrent);
                r.guid = Some(info.clone());
                r.info_url = Some(info);
                r.download_url = Some(self.download_url(id, can_token && !free));
                r.title = util::text(result, "groupName").map(|g| html_decode(&g));
                r.size = Some(util::parse_long(util::text(result, "size").as_deref())?);
                r.files = Some(util::int(result, "fileCount") as i32);
                r.grabs = util::opt_int(result, "snatches").map(|n| n as i32);
                let time = util::text(result, "groupTime").unwrap_or_default();
                r.publish_date = match time.trim().parse::<i64>() {
                    Ok(n) => util::from_unix(n),
                    Err(_) => fuzzy(&time),
                };
                r.poster_url = poster.clone();
                r.categories = Self::categories(caps, util::text(result, "category"));
                r.torrent = Some(Torrent {
                    seeders: Some(seeders as i32),
                    peers: Some((leechers + seeders) as i32),
                    download_volume_factor: Some(if free { 0.0 } else { 1.0 }),
                    upload_volume_factor: Some(if util::flag(result, "isNeutralLeech") {
                        0.0
                    } else {
                        1.0
                    }),
                    ..Torrent::default()
                });
                out.push(r)?;
            }
        }
        Ok(by_date_desc(out.list))
    }

    /// `GreatPosterWallParser.ParseResponse`.
    fn parse_gpw(&self, json: &Value) -> Result<Vec<Release>, ParseError> {
        let mut out = util::Releases::default();
        let Some(results) = success_results(json) else {
            return Ok(Vec::new());
        };
        for result in results {
            for t in util::items(result, "torrents") {
                let free = util::flag(t, "isFreeleech")
                    || util::flag(t, "isNeutralLeech")
                    || util::flag(t, "isPersonalFreeleech");
                let can_token = util::flag(t, "canUseToken");
                if self.use_token == TOKEN_REQUIRED && !can_token && !free {
                    continue;
                }
                let id = util::int(t, "torrentId");
                let info = self.info_url(&util::int(result, "groupId").to_string(), id);
                let seeders = util::int(t, "seeders");
                let mut down = if free { 0.0 } else { 1.0 };
                let mut up = if util::flag(t, "isNeutralLeech") { 0.0 } else { 1.0 };
                match util::text(t, "freeType").as_deref() {
                    Some("11") => down = 0.75,
                    Some("12") => down = 0.5,
                    Some("13") => down = 0.25,
                    Some("1") => down = 0.0,
                    Some("2") => {
                        down = 0.0;
                        up = 0.0;
                    }
                    _ => {}
                }
                let resolution = util::text(t, "resolution").unwrap_or_default();
                let second = match resolution.as_str() {
                    "1080p" | "1080i" | "720p" => "MoviesHD",
                    "2160p" => "MoviesUHD",
                    _ => "MoviesSD",
                };
                let mut r = Release::new(Protocol::Torrent);
                r.guid = Some(info.clone());
                r.info_url = Some(info);
                r.download_url = Some(self.download_url(id, can_token && !free));
                r.title = Some(
                    html_decode(&util::text(t, "fileName").unwrap_or_default())
                        .trim()
                        .to_string(),
                );
                r.poster_url = self.poster_url(util::text(result, "cover"));
                r.publish_date = util::json_date(t, "time").and_then(|d| util::at_offset(d, 8));
                r.categories = vec![std_cat("Movies"), std_cat(second)];
                r.size = Some(util::int(t, "size"));
                r.grabs = Some(util::int(t, "snatches") as i32);
                r.files = Some(util::int(t, "fileCount") as i32);
                if let Some(imdb) =
                    crate::prowlarr::search::imdb_number(util::text(result, "imdbId").as_deref())
                {
                    r.imdb_id = imdb as i64;
                }
                r.torrent = Some(Torrent {
                    seeders: Some(seeders as i32),
                    peers: Some((seeders + util::int(t, "leechers")) as i32),
                    scene: Some(util::flag(t, "scene")),
                    download_volume_factor: Some(down),
                    upload_volume_factor: Some(up),
                    minimum_ratio: Some(1.0),
                    minimum_seed_time: Some(172800),
                    ..Torrent::default()
                });
                out.push(r)?;
            }
        }
        Ok(by_date_desc(out.list))
    }

    /// `SecretCinemaParser.ParseResponse`.
    fn parse_secret_cinema(&self, json: &Value, caps: &Capabilities) -> Result<Vec<Release>, ParseError> {
        static YEAR: util::Re = util::Re::new(|| util::regex(r"(\b|[-._ ])((?:19|20)\d{2})(\b|[-._ ])"));
        static BDMV: util::Re = util::Re::new(|| util::regex(r"(?i)\bBDMV\b"));
        static SD: util::Re = util::Re::new(|| util::regex(r"(?i)\bSD\b"));
        let mut out = util::Releases::default();
        let Some(results) = success_results(json) else {
            return Ok(Vec::new());
        };
        for result in results {
            let group = util::text(result, "groupId").unwrap_or_default();
            if let Some(torrents) = util::prop(result, "torrents").and_then(Value::as_array) {
                for t in torrents {
                    let id = util::int(t, "torrentId");
                    let info = self.info_url(&group, id);
                    let artist = html_decode(&util::text(result, "artist").unwrap_or_default());
                    let title = html_decode(&util::text(result, "groupName").unwrap_or_default());
                    let seeders = util::parse_long(util::text(t, "seeders").as_deref())?;
                    let leechers = util::parse_long(util::text(t, "leechers").as_deref())?;
                    let free = util::flag(t, "isFreeLeech")
                        || util::flag(t, "isNeutralLeech")
                        || util::flag(t, "isPersonalFreeLeech");
                    let mut r = Release::new(Protocol::Torrent);
                    r.guid = Some(info.clone());
                    r.info_url = Some(info);
                    r.download_url = Some(self.download_url(id, true));
                    r.files = Some(util::int(t, "fileCount") as i32);
                    r.grabs = util::opt_int(t, "snatches").map(|n| n as i32);
                    r.size = Some(util::parse_long(util::text(t, "size").as_deref())?);
                    r.publish_date = util::json_date(t, "time").and_then(|d| util::at_offset(d, 2));
                    r.torrent = Some(Torrent {
                        seeders: Some(seeders as i32),
                        peers: Some((leechers + seeders) as i32),
                        scene: Some(util::flag(t, "scene")),
                        download_volume_factor: Some(if free { 0.0 } else { 1.0 }),
                        upload_volume_factor: Some(if util::flag(t, "isNeutralLeech") { 0.0 } else { 1.0 }),
                        ..Torrent::default()
                    });
                    r.categories = Self::categories(caps, util::text(t, "category"));
                    let movie = r.categories.iter().any(|c| (2000..3000).contains(&c.id));
                    let year = util::text(result, "groupYear").unwrap_or_default();
                    let media = util::text(t, "media").unwrap_or_default();
                    let mut full = if movie {
                        match util::text(t, "releaseName")
                            .filter(|n| !n.trim().is_empty() && util::is_match(&YEAR, n))
                        {
                            Some(name) => html_decode(&name).trim().to_string(),
                            None => {
                                let mut t2 = format!("{title} ({year}) {media}").trim().to_string();
                                if let Some(rt) =
                                    util::text(t, "remasterTitle").filter(|s| !s.trim().is_empty())
                                {
                                    t2.push_str(&format!(" / {}", html_decode(&rt).trim()));
                                }
                                let t2 = util::replace_all(&BDMV, &t2, "COMPLETE BLURAY");
                                util::replace_all(&SD, &t2, "DVDRip")
                            }
                        }
                    } else {
                        r.artist = Some(artist.clone());
                        r.album = Some(title.clone());
                        format!(
                            "{artist} - {title} ({year}) [{} {}] [{media}]",
                            util::text(t, "format").unwrap_or_default(),
                            util::text(t, "encoding").unwrap_or_default(),
                        )
                    };
                    if util::flag(t, "hasCue") {
                        full.push_str(" [Cue]");
                    }
                    r.title = Some(full);
                    out.push(r)?;
                }
            } else {
                let id = util::int(result, "torrentId");
                let info = self.info_url(&group, id);
                let seeders = util::parse_long(util::text(result, "seeders").as_deref())?;
                let leechers = util::parse_long(util::text(result, "leechers").as_deref())?;
                let free = util::flag(result, "isFreeLeech")
                    || util::flag(result, "isNeutralLeech")
                    || util::flag(result, "isPersonalFreeLeech");
                let mut r = Release::new(Protocol::Torrent);
                r.guid = Some(info.clone());
                r.info_url = Some(info);
                r.download_url = Some(self.download_url(id, true));
                r.title = util::text(result, "groupName").map(|g| html_decode(&g));
                r.size = Some(util::parse_long(util::text(result, "size").as_deref())?);
                r.files = Some(util::int(result, "fileCount") as i32);
                r.grabs = util::opt_int(result, "snatches").map(|n| n as i32);
                let time = crate::prowlarr::cardigann::parseutil::coerce_long(
                    &util::text(result, "groupTime").unwrap_or_default(),
                )
                .map_err(ParseError::Other)?;
                r.publish_date = util::from_unix(time);
                r.categories = Self::categories(caps, util::text(result, "category"));
                r.torrent = Some(Torrent {
                    seeders: Some(seeders as i32),
                    peers: Some((leechers + seeders) as i32),
                    download_volume_factor: Some(if free { 0.0 } else { 1.0 }),
                    upload_volume_factor: Some(if util::flag(result, "isNeutralLeech") {
                        0.0
                    } else {
                        1.0
                    }),
                    ..Torrent::default()
                });
                out.push(r)?;
            }
        }
        Ok(by_date_desc(out.list))
    }
}

/// `Response.Results` of a `success` answer.
fn success_results(json: &Value) -> Option<&[Value]> {
    let status = util::text(json, "status")?;
    if status != "success" || status.trim().is_empty() {
        return None;
    }
    let response = util::prop(json, "response")?;
    Some(util::items(response, "results"))
}

/// `DateTimeUtil.FromFuzzyTime(text)`: its wall clock, kind unspecified,
/// read as UTC.
fn fuzzy(text: &str) -> Option<chrono::DateTime<chrono::Utc>> {
    let now = crate::prowlarr::cardigann::dates_now();
    let d = crate::prowlarr::cardigann::dates::from_fuzzy_time(text, None, now).ok()?;
    Some(chrono::TimeZone::from_utc_datetime(&chrono::Utc, &d.naive()))
}

/// `OrderByDescending(o => o.PublishDate)`, stable.
pub fn by_date_desc(mut releases: Vec<Release>) -> Vec<Release> {
    releases.sort_by_key(|r| std::cmp::Reverse(r.publish_date));
    releases
}

/// `HttpStatusCode`'s name, as an exception's message prints it.
pub fn status_name(status: u16) -> String {
    crate::indexers::reason_phrase(status).replace(' ', "")
}

impl Site for Gazelle {
    fn spec(&self) -> &Spec {
        self.spec
    }

    fn base_url(&self) -> &str {
        &self.base_url
    }

    fn capabilities(&self) -> Capabilities {
        let mut caps = Capabilities::default();
        match self.variant {
            Variant::AlphaRatio => {
                caps.limits_default = Some(50);
                caps.limits_max = Some(50);
                caps.tv = params(&["q", "season", "ep"]);
                caps.movie = params(&["q"]);
                map_all(
                    &mut caps,
                    &[
                        ("1", "TVSD", "TvSD"),
                        ("2", "TVHD", "TvHD"),
                        ("3", "TVUHD", "TvUHD"),
                        ("4", "TVSD", "TvDVDRip"),
                        ("5", "TVSD", "TvPackSD"),
                        ("6", "TVHD", "TvPackHD"),
                        ("7", "TVUHD", "TvPackUHD"),
                        ("8", "MoviesSD", "MovieSD"),
                        ("9", "MoviesHD", "MovieHD"),
                        ("10", "MoviesUHD", "MovieUHD"),
                        ("11", "MoviesSD", "MoviePackSD"),
                        ("12", "MoviesHD", "MoviePackHD"),
                        ("13", "MoviesUHD", "MoviePackUHD"),
                        ("14", "XXX", "MovieXXX"),
                        ("15", "MoviesBluRay", "Bluray"),
                        ("16", "TVAnime", "AnimeSD"),
                        ("17", "TVAnime", "AnimeHD"),
                        ("18", "PCGames", "GamesPC"),
                        ("19", "ConsoleXBox", "GamesxBox"),
                        ("20", "ConsolePS4", "GamesPS"),
                        ("21", "ConsoleWii", "GamesNin"),
                        ("22", "PC0day", "AppsWindows"),
                        ("23", "PCMac", "AppsMAC"),
                        ("24", "PC0day", "AppsLinux"),
                        ("25", "PCMobileOther", "AppsMobile"),
                        ("26", "XXX", "0dayXXX"),
                        ("27", "Books", "eBook"),
                        ("28", "AudioAudiobook", "AudioBook"),
                        ("29", "AudioOther", "Music"),
                        ("30", "Other", "Misc"),
                    ],
                );
            }
            Variant::BrokenStones => map_all(
                &mut caps,
                &[
                    ("1", "PCMac", "MacOS Apps"),
                    ("2", "PCMac", "MacOS Games"),
                    ("3", "PCMobileiOS", "iOS Apps"),
                    ("4", "PCMobileiOS", "iOS Games"),
                    ("5", "Other", "Graphics"),
                    ("6", "Audio", "Audio"),
                    ("7", "Other", "Tutorials"),
                    ("8", "Other", "Other"),
                ],
            ),
            Variant::DesiGaane => map_all(&mut caps, &[("1", "Audio", "Music")]),
            Variant::DicMusic => {
                caps.music = params(&["q", "album", "artist", "label", "year"]);
                map_all(&mut caps, &[("1", "Audio", "Music"), ("2", "PC", "Applications")]);
            }
            Variant::GreatPosterWall => {
                caps.movie = params(&["q", "imdbId"]);
                map_all(&mut caps, &[("1", "Movies", "Movies 电影")]);
            }
            Variant::SecretCinema => {
                caps.movie = params(&["q", "imdbId"]);
                caps.music = params(&["q", "artist", "album", "label", "year"]);
                map_all(&mut caps, &[("1", "Movies", "Movies"), ("2", "Audio", "Music")]);
            }
        }
        caps
    }

    fn requests(&self, c: &Criteria, caps: &Capabilities) -> Chain {
        let imdb_key = if self.variant == Variant::AlphaRatio {
            "taglist"
        } else {
            "cataloguenumber"
        };
        let p = match c.kind {
            Kind::Movie if self.variant == Variant::GreatPosterWall => {
                let mut p = self.basic_parameters(c, caps, c.search_term.as_deref().unwrap_or(""));
                if c.imdb_id.is_some() {
                    p.set("searchstr", c.full_imdb_id().unwrap_or_default());
                }
                p
            }
            Kind::Movie | Kind::Tv => {
                let mut p = self.basic_parameters(c, caps, &util::sanitized_of(c));
                if c.imdb_id.is_some() {
                    p.set(imdb_key, c.full_imdb_id().unwrap_or_default());
                }
                p
            }
            Kind::Music => {
                let mut p = self.basic_parameters(c, caps, &util::sanitized_of(c));
                if let Some(a) = c.artist.as_deref().filter(|a| !a.trim().is_empty() && *a != "VA") {
                    p.set("artistname", a);
                }
                if let Some(a) = c.album.as_deref().filter(|a| !a.trim().is_empty()) {
                    p.set("groupname", a);
                }
                if let Some(l) = c.label.as_deref().filter(|a| !a.trim().is_empty()) {
                    p.set("recordlabel", l);
                }
                p
            }
            _ => self.basic_parameters(c, caps, &util::sanitized_of(c)),
        };
        Chain::single(self.request(&p))
    }

    fn parse(&self, r: &Response, caps: &Capabilities, side: &mut Side) -> Result<Vec<Release>, ParseError> {
        let json = self.check(r, side)?;
        match self.variant {
            Variant::GreatPosterWall => self.parse_gpw(&json),
            Variant::SecretCinema => self.parse_secret_cinema(&json, caps),
            _ => self.parse_gazelle(&json, caps),
        }
    }

    fn login_needed(&self, r: &Response) -> bool {
        if self.cookie.is_some() {
            return false;
        }
        let content = r.content();
        r.has_redirect()
            || ["\"bad credentials\"", "\"groupName\":\"wrong-creds\""]
                .iter()
                .any(|s| content.contains(s))
    }

    fn login(&self, state: &LoginState<'_>) -> Result<Login, ParseError> {
        match state.answers {
            [] => {
                let mut r = Request::new(Method::Post, self.login_url());
                r.set_form(&[
                    ("username".into(), self.username.clone()),
                    ("password".into(), self.password.clone()),
                    ("keeplogged".into(), "1".into()),
                ]);
                r.set_header("Referer", Some(&self.login_url()));
                r.set_header("Accept", Some(ACCEPT_JSON));
                Ok(Login::Send {
                    request: r,
                    auth: true,
                })
            }
            [.., last] => Ok(Login::Done(Some(last.cookies.clone()))),
        }
    }

    fn cookies(&self, stored: Option<Vec<(String, String)>>) -> Option<Vec<(String, String)>> {
        match &self.cookie {
            Some(c) => Some(cookie_header_to_pairs(c)),
            None => stored,
        }
    }

    fn cleanup(&self, releases: Vec<Release>, c: &Criteria) -> Vec<Release> {
        if self.variant == Variant::GreatPosterWall && c.is_rss() {
            return releases.into_iter().take(50).collect();
        }
        releases
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::prowlarr::natives::testing;

    /// `SecretCinemaFixture.should_parse_recent_feed_from_SecretCinema`.
    #[test]
    fn secret_cinema_parses_its_recent_feed() {
        let settings = serde_json::json!({"username": "somekey", "password": "somekey"});
        let site = site("SecretCinema", &settings).expect("the class");
        let criteria = Criteria {
            categories: vec![2000],
            ..Criteria::default()
        };
        let releases = testing::fetch(
            site.as_ref(),
            "SecretCinema/recentfeed.json",
            "application/json",
            &criteria,
        );
        assert_eq!(releases.len(), 3);
        let r = &releases[0];
        assert_eq!(r.title.as_deref(), Some("Singin' in the Rain (1952) 2160p"));
        assert_eq!(r.protocol, Protocol::Torrent);
        assert_eq!(
            r.download_url.as_deref(),
            Some("https://secret-cinema.pw/torrents.php?action=download&id=45068")
        );
        assert_eq!(
            r.info_url.as_deref(),
            Some("https://secret-cinema.pw/torrents.php?id=2497&torrentid=45068")
        );
        assert_eq!(r.comment_url, None);
        assert_eq!(r.indexer, "SecretCinema");
        assert_eq!(
            r.publish_date.map(|d| d.to_rfc3339()).as_deref(),
            Some("2022-12-15T17:37:29+00:00")
        );
        assert_eq!(r.size, Some(57473058680));
        let t = r.torrent.as_ref().expect("a torrent");
        assert_eq!(t.info_hash, None);
        assert_eq!(t.magnet_url, None);
        assert_eq!(t.peers, Some(8));
        assert_eq!(t.seeders, Some(8));
        assert_eq!((r.imdb_id, r.tmdb_id, r.tvdb_id), (0, 0, 0));
        assert!(r.languages.is_empty() && r.subs.is_empty());
        assert_eq!(t.download_volume_factor, Some(0.0));
        assert_eq!(t.upload_volume_factor, Some(1.0));
    }
}
