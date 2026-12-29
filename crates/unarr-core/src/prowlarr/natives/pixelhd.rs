//! PiXELHD (`Definitions/PixelHD.cs`): a ratioless private tracker of HD
//! movies, read from its `torrents.php` page with the browser's cookie and
//! user agent.

use serde_json::Value;

use super::gazelle::status_name;
use super::html::Page;
use super::util::{self, Nvc, ACCEPT_HTML};
use super::{map_all, params, std_cat, Chain, ParseError, Side, Site, Spec};
use crate::prowlarr::caps::Capabilities;
use crate::prowlarr::cardigann::http::{cookie_header_to_pairs, Response};
use crate::prowlarr::release::{Protocol, Release, Torrent};
use crate::prowlarr::search::{imdb_number, Criteria, Kind};

static SPEC: Spec = Spec::torrent("PixelHD", &["https://pixelhd.me/"]);

pub struct PixelHd {
    base_url: String,
    cookie: String,
    user_agent: String,
}

pub fn site(implementation: &str, settings: &Value) -> Option<Box<dyn Site>> {
    if implementation != "PixelHD" {
        return None;
    }
    let s = |k: &str| settings[k].as_str().unwrap_or("").to_string();
    Some(Box::new(PixelHd {
        base_url: super::base_url_of(&SPEC, settings),
        cookie: s("cookie"),
        user_agent: s("userAgent"),
    }))
}

impl PixelHd {
    /// `GetPagedRequests`.
    fn request(&self, term: &str, imdb: Option<&str>) -> Chain {
        let mut p = Nvc::of(&[("order_by", "time"), ("order_way", "desc")]);
        if let Some(imdb) = imdb.filter(|i| !i.trim().is_empty()) {
            p.set("imdbid", imdb);
        }
        if !term.trim().is_empty() {
            p.set("groupname", term);
        }
        let mut r = util::indexer_request(
            &format!("{}torrents.php?{}", self.base_url, p.query_string()),
            Some(ACCEPT_HTML),
        );
        if !self.user_agent.trim().is_empty() {
            r.set_header("User-Agent", Some(&self.user_agent));
        }
        Chain::single(r)
    }
}

impl Site for PixelHd {
    fn spec(&self) -> &Spec {
        &SPEC
    }

    fn base_url(&self) -> &str {
        &self.base_url
    }

    fn capabilities(&self) -> Capabilities {
        let mut caps = Capabilities {
            movie: params(&["q", "imdbId"]),
            ..Capabilities::default()
        };
        map_all(&mut caps, &[("1", "MoviesHD", "")]);
        caps
    }

    fn requests(&self, c: &Criteria, _caps: &Capabilities) -> Chain {
        let term = util::sanitized(c.search_term.as_deref());
        match c.kind {
            Kind::Movie => self.request(&term, c.full_imdb_id().as_deref()),
            Kind::Basic => self.request(&term, None),
            _ => Chain::default(),
        }
    }

    fn parse(
        &self,
        r: &Response,
        _caps: &Capabilities,
        _side: &mut Side,
    ) -> Result<Vec<Release>, ParseError> {
        if r.status != 200 {
            return Err(ParseError::Indexer(format!(
                "Search returned unexpected result. Expected 200 OK but got {}.",
                status_name(r.status)
            )));
        }
        let page = Page::parse(&r.content());
        let mut out = util::Releases::default();
        for group in page.qa(page.root(), "div.browsePoster") {
            let group_name = page
                .q_text(group, "strong:has(a[title=\"View Torrent\"])")
                .map(|t| t.replace(" ]", "]"));
            let imdb = page
                .q_attr(group, "a[href*=\"imdb.com/title/tt\"]", "href")
                .and_then(|h| imdb_number(h.trim_end_matches('/').split('/').next_back()))
                .unwrap_or(0);
            for row in page.qa(group, "tr.group_torrent:has(a[href^=\"torrents.php?id=\"])") {
                let attr = |sel: &str| page.q_attr(row, sel, "href").unwrap_or_default();
                let download = format!(
                    "{}{}",
                    self.base_url,
                    attr("a[href^=\"torrents.php?action=download\"]")
                );
                let info = format!("{}{}", self.base_url, attr("a[href^=\"torrents.php?id=\"]"));
                let title = page
                    .q_text(row, "a[href^=\"torrents.php?id=\"]")
                    .map(|t| t.trim().to_string())
                    .unwrap_or_default();
                let text = |sel: &str| page.q_text(row, sel).unwrap_or_default();
                let seeders = util::coerce_int(&text("td:nth-child(7)"))?;
                let leechers = util::coerce_int(text("td:nth-child(8)").trim())?;
                let mut release = Release::new(Protocol::Torrent);
                release.guid = Some(info.clone());
                release.info_url = Some(info);
                release.download_url = Some(download);
                release.title = Some(
                    format!("{} {title}", group_name.clone().unwrap_or_default())
                        .trim()
                        .to_string(),
                );
                release.categories = vec![std_cat("Movies"), std_cat("MoviesHD")];
                release.size = Some(util::get_bytes(text("td:nth-child(4)").trim())?);
                release.grabs = Some(util::coerce_int(&text("td:nth-child(6)"))?);
                release.imdb_id = imdb as i64;
                let stamp = page
                    .q_attr(row, "td:nth-child(3) span[class=\"time\"]", "title")
                    .map(|t| t.trim().to_string())
                    .unwrap_or_default();
                release.publish_date = Some(match util::parse_exact(&stamp, "MMM dd yyyy, HH:mm") {
                    Ok(d) => d,
                    Err(_) => util::time_ago(text("td:nth-child(3)").trim())?,
                });
                release.torrent = Some(Torrent {
                    seeders: Some(seeders),
                    peers: Some(seeders + leechers),
                    download_volume_factor: Some(0.0),
                    upload_volume_factor: Some(1.0),
                    minimum_ratio: Some(1.0),
                    minimum_seed_time: Some(259200),
                    ..Torrent::default()
                });
                out.push(release)?;
            }
        }
        Ok(out.list)
    }

    fn login_needed(&self, _r: &Response) -> bool {
        false
    }

    fn cookies(&self, _stored: Option<Vec<(String, String)>>) -> Option<Vec<(String, String)>> {
        Some(cookie_header_to_pairs(&self.cookie))
    }
}
