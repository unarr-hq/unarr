//! PassThePopcorn (`Definitions/PassThePopcorn`): `torrents.php` as JSON
//! with the `ApiUser` and `ApiKey` headers, pages of 50, a 429 read by the
//! parser (the request suppresses it), the Golden Popcorn and approved
//! flags.

use std::time::Duration;

use serde_json::Value;

use super::util::{self, add_query_param, combine_path, Nvc, ACCEPT_JSON};
use super::{map_all, params, Chain, ParseError, Side, Site, Spec};
use crate::prowlarr::caps::Capabilities;
use crate::prowlarr::cardigann::http::{Method, Request, Response};
use crate::prowlarr::release::{Flag, Protocol, Release, Torrent};
use crate::prowlarr::search::{Criteria, Kind};

static PTP: Spec = Spec {
    rate_limit: Duration::from_secs(4),
    page_size: 50,
    supports_pagination: true,
    ..Spec::torrent("PassThePopcorn", &["https://passthepopcorn.me"])
};

/// `PassThePopcornFlag`.
pub const GOLDEN: Flag = Flag("golden", "Release follows Golden Popcorn quality rules");
pub const APPROVED: Flag = Flag("approved", "Release approved by PTP staff");

/// PassThePopcorn with its settings.
pub struct PassThePopcorn {
    base_url: String,
    api_user: String,
    api_key: String,
    freeleech_only: bool,
    golden_only: bool,
}

pub fn site(implementation: &str, settings: &Value) -> Option<Box<dyn Site>> {
    if implementation != "PassThePopcorn" {
        return None;
    }
    let s = |k: &str| settings[k].as_str().unwrap_or("").to_string();
    Some(Box::new(PassThePopcorn {
        base_url: super::base_url_of(&PTP, settings),
        api_user: s("aPIUser"),
        api_key: s("aPIKey"),
        freeleech_only: settings["freeleechOnly"].as_bool().unwrap_or(false),
        golden_only: settings["goldenPopcornOnly"].as_bool().unwrap_or(false),
    }))
}

impl PassThePopcorn {
    /// `GetRequest`.
    fn request(&self, term: &str, c: &Criteria, caps: &Capabilities) -> Request {
        let mut p = Nvc::of(&[
            ("action", "advanced"),
            ("json", "noredirect"),
            ("grouping", "0"),
            ("order_by", "time"),
            ("order_way", "desc"),
        ]);
        p.add("searchstr", term);
        if self.freeleech_only {
            p.set("freetorrent", "1");
        }
        if self.golden_only {
            p.set("scene", "2");
        }
        let mut cats: Vec<i64> = Vec::new();
        for cat in caps.categories.map_to_trackers(&c.categories) {
            if let Ok(n) = cat.parse::<i64>() {
                if !cats.contains(&n) {
                    cats.push(n);
                }
            }
        }
        if c.is_rss() {
            for cat in cats {
                p.set(&format!("filter_cat[{cat}]"), "1");
            }
        }
        if let (Some(limit), Some(offset)) = (c.limit.filter(|l| *l > 0), c.offset.filter(|o| *o > 0)) {
            p.set("page", (offset / limit + 1).to_string());
        }
        let url = format!(
            "{}/torrents.php?{}",
            self.base_url.trim().trim_end_matches('/'),
            p.query_string()
        );
        let mut r = util::indexer_request(&url, Some(ACCEPT_JSON));
        r.set_header("ApiUser", Some(&self.api_user));
        r.set_header("ApiKey", Some(&self.api_key));
        r
    }
}

impl Site for PassThePopcorn {
    fn spec(&self) -> &Spec {
        &PTP
    }

    fn base_url(&self) -> &str {
        &self.base_url
    }

    fn capabilities(&self) -> Capabilities {
        let mut caps = Capabilities {
            limits_default: Some(50),
            limits_max: Some(50),
            movie: params(&["q", "imdbId"]),
            flags: vec![crate::prowlarr::release::FREELEECH, GOLDEN, APPROVED],
            ..Capabilities::default()
        };
        map_all(
            &mut caps,
            &[
                ("1", "Movies", "Feature Film"),
                ("2", "Movies", "Short Film"),
                ("3", "Movies", "Miniseries"),
                ("4", "Movies", "Stand-up Comedy"),
                ("5", "Movies", "Live Performance"),
                ("6", "Movies", "Movie Collection"),
            ],
        );
        caps
    }

    fn requests(&self, c: &Criteria, caps: &Capabilities) -> Chain {
        let term = match c.kind {
            Kind::Music | Kind::Book => return Chain::default(),
            Kind::Movie | Kind::Tv if util::is_set(&c.imdb_id) => c.full_imdb_id().unwrap_or_default(),
            Kind::Tv => util::sanitized_tv(c),
            _ => util::sanitized(c.search_term.as_deref()),
        };
        Chain::single(self.request(&term, c, caps))
    }

    fn suppressed_statuses(&self) -> &[u16] {
        &[429]
    }

    fn parse(&self, r: &Response, caps: &Capabilities, _side: &mut Side) -> Result<Vec<Release>, ParseError> {
        if r.status != 200 {
            if r.status == 403 {
                return Err(ParseError::RequestLimit(
                    "PTP Query Limit Reached. Please try again later.".into(),
                ));
            }
            if r.status == 429 && r.content().contains("We are not a TV indexer") {
                return Err(ParseError::Indexer(
                    "Invalid indexer request: We are not a TV indexer".into(),
                ));
            }
            if r.status == 429 {
                return Err(ParseError::RequestLimit(
                    "PTP Request Limit Reached. Please try again later.".into(),
                ));
            }
            return Err(ParseError::Indexer(format!(
                "Unexpected response status {} code from indexer request",
                super::gazelle::status_name(r.status)
            )));
        }
        let content_type = r.content_type().unwrap_or("");
        if content_type != ACCEPT_JSON {
            return Err(ParseError::Indexer(format!(
                "Unexpected response header {content_type} from indexer request, expected {ACCEPT_JSON}"
            )));
        }
        let json = util::json_of(&r.data).map_err(ParseError::Other)?;
        let mut out = util::Releases::default();
        let total = util::text(&json, "totalResults").unwrap_or_default();
        let Some(movies) = util::prop(&json, "movies").and_then(Value::as_array) else {
            return Ok(Vec::new());
        };
        if total == "0" || total.trim().is_empty() {
            return Ok(Vec::new());
        }
        for movie in movies {
            for t in util::items(movie, "torrents") {
                let kind = util::text(t, "freeleechType").map(|k| k.to_uppercase());
                let down = match kind.as_deref() {
                    Some("FREELEECH") | Some("NEUTRAL LEECH") => 0.0,
                    Some("HALF LEECH") => 0.5,
                    _ => 1.0,
                };
                if self.freeleech_only && down != 0.0 {
                    continue;
                }
                let up = if kind.as_deref() == Some("NEUTRAL LEECH") {
                    0.0
                } else {
                    1.0
                };
                let id = util::int(t, "id");
                let seeders = util::parse_long(util::text(t, "seeders").as_deref())?;
                let leechers = util::parse_long(util::text(t, "leechers").as_deref())?;
                let mut rel = Release::new(Protocol::Torrent);
                if util::flag(t, "goldenPopcorn") {
                    rel.flags.push(GOLDEN);
                }
                if util::flag(t, "checked") {
                    rel.flags.push(APPROVED);
                }
                let group = util::text(movie, "groupId").unwrap_or_default();
                let info = combine_path(&self.base_url, "/torrents.php");
                rel.guid = Some(format!("PassThePopcorn-{id}"));
                rel.title = util::text(t, "releaseName");
                rel.year = util::parse_long(util::text(movie, "year").as_deref())?;
                rel.info_url = Some(add_query_param(
                    &add_query_param(&info, "id", &group),
                    "torrentid",
                    &id.to_string(),
                ));
                rel.download_url = Some(add_query_param(
                    &add_query_param(&info, "action", "download"),
                    "id",
                    &id.to_string(),
                ));
                rel.categories = caps
                    .categories
                    .map_tracker_to_newznab(&util::text(movie, "categoryId").unwrap_or_default());
                rel.size = Some(util::parse_long(util::text(t, "size").as_deref())?);
                rel.grabs = Some(util::parse_long(util::text(t, "snatched").as_deref())? as i32);
                rel.publish_date = util::utc_of_text(&format!(
                    "{} +00:00",
                    util::text(t, "uploadTime").unwrap_or_default()
                ));
                rel.imdb_id = match util::text(movie, "imdbId").filter(|i| !i.trim().is_empty()) {
                    Some(i) => util::parse_long(Some(&i))?,
                    None => 0,
                };
                rel.genres = util::texts(movie, "tags");
                rel.poster_url = util::text(movie, "cover")
                    .filter(|c| {
                        !c.trim().is_empty()
                            && reqwest::Url::parse(c).is_ok_and(|u| matches!(u.scheme(), "http" | "https"))
                    })
                    .and_then(|c| reqwest::Url::parse(&c).ok().map(|u| u.to_string()));
                rel.torrent = Some(Torrent {
                    seeders: Some(seeders as i32),
                    peers: Some((leechers + seeders) as i32),
                    scene: Some(util::flag(t, "scene")),
                    download_volume_factor: Some(down),
                    upload_volume_factor: Some(up),
                    minimum_ratio: Some(1.0),
                    minimum_seed_time: Some(345600),
                    ..Torrent::default()
                });
                out.push(rel)?;
            }
        }
        Ok(out.list)
    }

    fn download_request(
        &self,
        link: &str,
        _cookies: Option<&[(String, String)]>,
    ) -> Result<Request, ParseError> {
        let mut r = Request::new(Method::Get, link);
        r.set_header("ApiUser", Some(&self.api_user));
        r.set_header("ApiKey", Some(&self.api_key));
        Ok(r)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::prowlarr::natives::testing;

    /// `PTPFixture.should_parse_feed_from_PTP`.
    #[test]
    fn ptp_parses_an_imdb_search() {
        let settings = serde_json::json!({"aPIUser": "asdf", "aPIKey": "sad"});
        let site = site("PassThePopcorn", &settings).expect("the class");
        let criteria = Criteria {
            kind: Kind::Movie,
            ..Criteria::default()
        };
        let torrents = testing::fetch(
            site.as_ref(),
            "PTP/imdbsearch.json",
            "application/json",
            &criteria,
        );
        assert_eq!(torrents.len(), 293);
        let first = &torrents[0];
        assert_eq!(first.guid.as_deref(), Some("PassThePopcorn-452135"));
        assert_eq!(
            first.title.as_deref(),
            Some("The.Night.Of.S01.BluRay.AAC2.0.x264-DEPTH")
        );
        assert_eq!(first.protocol, Protocol::Torrent);
        assert_eq!(
            first.download_url.as_deref(),
            Some("https://passthepopcorn.me/torrents.php?action=download&id=452135")
        );
        assert_eq!(
            first.info_url.as_deref(),
            Some("https://passthepopcorn.me/torrents.php?id=148131&torrentid=452135")
        );
        assert_eq!(first.size, Some(2466170624));
        let t = first.torrent.as_ref().expect("a torrent");
        assert!(t.info_hash.is_none() && t.magnet_url.is_none());
        assert_eq!((t.peers, t.seeders), (Some(28), Some(26)));
        assert!(torrents.iter().any(|r| r.flags.iter().any(|f| f.0 == "scene")));
    }
}
