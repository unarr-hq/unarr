//! Libble (`Libble.cs`): a Gazelle music site read as HTML, its groups
//! and their torrents in `#torrent_table`, a login form with a 2FA code,
//! and a page without `logout.php` read as logged out.

use std::time::Duration;

use serde_json::Value;

use super::html::Page;
use super::util::{self, Nvc, ACCEPT_HTML};
use super::{map_all, params, std_cat, Chain, Login, LoginState, ParseError, Side, Site, Spec};
use crate::prowlarr::caps::Capabilities;
use crate::prowlarr::cardigann::http::Response;
use crate::prowlarr::cardigann::parseutil;
use crate::prowlarr::release::{Protocol, Release, Torrent};
use crate::prowlarr::search::{Criteria, Kind};

static LIBBLE: Spec = Spec {
    page_size: 50,
    supports_pagination: true,
    rate_limit: Duration::from_secs(2),
    ..Spec::torrent("Libble", &["https://libble.me/"])
};

pub struct Libble {
    base_url: String,
    username: String,
    password: String,
    code: String,
}

pub fn site(implementation: &str, settings: &Value) -> Option<Box<dyn Site>> {
    if implementation != "Libble" {
        return None;
    }
    let (username, password) = util::user_pass(settings);
    Some(Box::new(Libble {
        base_url: super::base_url_of(&LIBBLE, settings),
        username,
        password,
        code: settings["twoFactorAuthCode"].as_str().unwrap_or("").to_string(),
    }))
}

fn null() -> ParseError {
    ParseError::Other("Object reference not set to an instance of an object.".into())
}

impl Libble {
    /// `GetPagedRequests`.
    fn paged(&self, c: &Criteria, caps: &Capabilities, mut p: Nvc) -> Chain {
        let term = util::sanitized(c.search_term.as_deref()).trim().to_string();
        p.set("action", "advanced");
        p.set("order_by", "time");
        p.set("order_way", "desc");
        if !term.trim().is_empty() {
            p.set("searchstr", term);
        }
        for cat in caps.categories.map_to_trackers(&c.categories) {
            p.set(&format!("filter_cat[{cat}]"), "1");
        }
        if let (Some(limit), Some(offset)) = (c.limit.filter(|l| *l > 0), c.offset.filter(|o| *o > 0)) {
            p.set("page", (offset / limit + 1).to_string());
        }
        let url = format!(
            "{}/torrents.php?{}",
            self.base_url.trim_end_matches('/'),
            p.query_string()
        );
        Chain::single(util::indexer_request(&url, Some(ACCEPT_HTML)))
    }

    /// `ParseCategories`.
    fn categories(
        page: &Page,
        group: super::html::NodeId,
    ) -> Result<Vec<crate::prowlarr::categories::IndexerCategory>, ParseError> {
        static CATS: util::Re = util::Re::new(|| util::regex(r"\bcats_(.*?)\b"));
        let mut cat = page
            .q_attr(group, "td.cats_col div.cat_icon", "class")
            .map(|c| c.trim().to_string())
            .ok_or_else(|| ParseError::Other("Value cannot be null. (Parameter 'input')".into()))?;
        if let Some(found) = util::group(&CATS, &cat, 1) {
            cat = found.trim().to_string();
        }
        Ok(vec![std_cat(match cat.as_str() {
            "music" | "libblemixtapes" => "Audio",
            "musicvideos" => "AudioVideo",
            _ => "Other",
        })])
    }
}

impl Site for Libble {
    fn spec(&self) -> &Spec {
        &LIBBLE
    }

    fn base_url(&self) -> &str {
        &self.base_url
    }

    fn capabilities(&self) -> Capabilities {
        let mut caps = Capabilities {
            music: params(&["q", "artist", "album", "label", "year", "genre"]),
            ..Capabilities::default()
        };
        map_all(&mut caps, CATEGORIES);
        caps
    }

    fn requests(&self, c: &Criteria, caps: &Capabilities) -> Chain {
        static YEAR_END: util::Re = util::Re::new(|| util::regex(r"(.+)\b\d{4}$"));
        match c.kind {
            Kind::Music => {
                let mut p = Nvc::new();
                if let Some(a) = c.artist.as_deref().filter(|a| !a.trim().is_empty() && *a != "VA") {
                    p.set("artistname", a);
                }
                if let Some(album) = c.album.as_deref().filter(|a| !a.trim().is_empty()) {
                    p.set("groupname", util::replace_all(&YEAR_END, album, "$1").trim());
                }
                if let Some(l) = c.label.as_deref().filter(|a| !a.trim().is_empty()) {
                    p.set("recordlabel", l);
                }
                if let Some(y) = c.year {
                    p.set("year", y.to_string());
                }
                if let Some(g) = c.genre.as_deref().filter(|a| !a.trim().is_empty()) {
                    p.set("taglist", g);
                    p.set("tags_type", "0");
                }
                self.paged(c, caps, p)
            }
            Kind::Basic => self.paged(c, caps, Nvc::new()),
            _ => Chain::default(),
        }
    }

    fn parse(
        &self,
        r: &Response,
        _caps: &Capabilities,
        _side: &mut Side,
    ) -> Result<Vec<Release>, ParseError> {
        static YEAR: util::Re = util::Re::new(|| util::regex(r"\[(\d{4})\]$"));
        let page = Page::parse(&r.content());
        let root = page.root();
        let mut out = util::Releases::default();
        for group in page.qa(
            root,
            "table#torrent_table > tbody > tr.group:has(strong > a[href*=\"torrents.php?id=\"])",
        ) {
            let album_href = page
                .q_attr(group, "strong > a[href*=\"torrents.php?id=\"]", "href")
                .ok_or_else(null)?;
            let group_id =
                parseutil::get_argument_from_query_string(&album_href, "id").map_err(ParseError::Other)?;
            let artists: Vec<String> = page
                .qa(group, "strong > a[href*=\"artist.php?id=\"]")
                .into_iter()
                .map(|a| page.text(a).trim().to_string())
                .collect();
            let artist = if artists.is_empty() {
                "Various Artists".to_string()
            } else {
                artists.join(", ")
            };
            let album = page
                .q_text(group, "strong > a[href*=\"torrents.php?id=\"]")
                .map(|t| t.trim().to_string())
                .unwrap_or_default();
            let full = page
                .q_text(group, "td:nth-child(4) > strong")
                .map(|t| t.trim().to_string())
                .ok_or_else(|| ParseError::Other("Value cannot be null. (Parameter 'input')".into()))?;
            let year = util::group(&YEAR, &full, 0).unwrap_or_default();
            let description = page.q_text(group, "div.tags").map(|t| t.trim().to_string());
            let poster = page
                .q_attr(group, ".thumbnail", "title")
                .map(|t| t.trim().to_string());
            let genres: Vec<String> = description
                .as_deref()
                .filter(|d| !d.is_empty())
                .map(|d| {
                    d.split(',')
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(str::to_string)
                        .collect()
                })
                .unwrap_or_default();
            let categories = Self::categories(&page, group)?;
            let selector = format!(
                "table#torrent_table > tbody > tr.group_torrent.groupid_{group_id}:has(a[href*=\"torrents.php?id=\"])"
            );
            for row in page.qa(root, &selector) {
                let details = page.q(row, "a[href^=\"torrents.php?id=\"]").ok_or_else(null)?;
                let info = format!(
                    "{}{}",
                    self.base_url,
                    page.attr(details, "href").ok_or_else(null)?.trim()
                );
                let download = format!(
                    "{}{}",
                    self.base_url,
                    page.q_attr(row, "a[href^=\"torrents.php?action=download&id=\"]", "href")
                        .ok_or_else(null)?
                        .trim()
                );
                let tags = page
                    .doc
                    .children(details)
                    .first()
                    .map(|n| page.text(*n).trim_matches(|c| c == ' ' || c == '/').to_string())
                    .unwrap_or_default();
                let cell = |n: u32| page.q_text(row, &format!("td:nth-child({n})"));
                let seeders = util::int_of(cell(6))?;
                let mut rel = Release::new(Protocol::Torrent);
                rel.guid = Some(info.clone());
                rel.info_url = Some(info);
                rel.download_url = Some(download);
                rel.title = Some(
                    format!("{artist} - {album} {year} {tags}")
                        .trim_matches(|c| c == ' ' || c == '-')
                        .to_string(),
                );
                rel.artist = Some(artist.clone());
                rel.album = Some(album.clone());
                rel.categories = categories.clone();
                rel.description = description.clone();
                rel.size = Some(util::bytes_of(cell(4).map(|t| t.trim().to_string()))?);
                rel.files = Some(util::int_of(cell(2))?);
                rel.grabs = Some(util::int_of(cell(5))?);
                rel.genres = genres.clone();
                rel.poster_url = poster.clone();
                let mut down = 1.0;
                let mut up = 1.0;
                match page
                    .q_text(row, "a[href^=\"torrents.php?id=\"] strong")
                    .map(|t| {
                        t.to_lowercase()
                            .trim_matches(|c| c == ' ' || c == '!')
                            .to_string()
                    })
                    .as_deref()
                {
                    Some("neutral") => {
                        down = 0.0;
                        up = 0.0;
                    }
                    Some("freeleech") => {
                        down = 0.0;
                        up = 1.0;
                    }
                    _ => {}
                }
                rel.torrent = Some(Torrent {
                    seeders: Some(seeders),
                    peers: Some(seeders + util::int_of(cell(7))?),
                    download_volume_factor: Some(down),
                    upload_volume_factor: Some(up),
                    minimum_ratio: Some(1.0),
                    minimum_seed_time: Some(259200),
                    ..Torrent::default()
                });
                let exact = page
                    .q_attr(row, "td:nth-child(3) > span[title]", "title")
                    .ok_or(())
                    .and_then(|t| util::parse_exact(t.trim(), "MMM dd yyyy, HH:mm").map_err(|_| ()));
                rel.publish_date = match exact {
                    Ok(d) => Some(d),
                    Err(()) => {
                        let ago = cell(3).map(|t| t.trim().to_string()).unwrap_or_default();
                        let now = crate::prowlarr::cardigann::dates_now();
                        let d = crate::prowlarr::cardigann::dates::from_time_ago(&ago, now)
                            .map_err(|e| ParseError::Other(e.to_string()))?;
                        Some(chrono::TimeZone::from_utc_datetime(
                            &chrono::Utc,
                            &d.to_universal_time().naive(),
                        ))
                    }
                };
                out.push(rel)?;
            }
        }
        Ok(out.list)
    }

    fn login_needed(&self, r: &Response) -> bool {
        !r.content().contains("logout.php")
    }

    fn login(&self, state: &LoginState<'_>) -> Result<Login, ParseError> {
        let url = format!("{}login.php", self.base_url);
        match state.answers {
            [] => {
                let mut r = util::form_post(
                    &url,
                    &[
                        ("username", &self.username),
                        ("password", &self.password),
                        ("code", &self.code),
                        ("keeplogged", "1"),
                        ("login", "Login"),
                    ],
                );
                r.set_header("Referer", Some(&url));
                Ok(Login::Send {
                    request: r,
                    auth: true,
                })
            }
            [.., last] => {
                if self.login_needed(last) {
                    let page = Page::parse(&last.content());
                    let message = page
                        .q_text(page.root(), "#loginform > .warning")
                        .map(|t| t.trim().to_string())
                        .unwrap_or_else(|| "Unknown error message, please report.".into());
                    return Err(ParseError::Auth(message));
                }
                Ok(Login::Done(Some(last.cookies.clone())))
            }
        }
    }
}

const CATEGORIES: &[(&str, &str, &str)] = &[
    ("1", "Audio", "Music"),
    ("2", "Audio", "Libble Mixtapes"),
    ("7", "AudioVideo", "Music Videos"),
];
