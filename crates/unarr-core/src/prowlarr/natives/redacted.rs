//! Redacted (`Definitions/Redacted.cs`) and Orpheus (`Orpheus.cs`), the
//! two music trackers whose Gazelle API takes an API key in the
//! `Authorization` header: one browse request, the torrents of each group
//! as releases, a download that carries the key. Orpheus is Redacted's
//! twin but for its key's `token ` prefix, its request built without
//! redirects, and the freeload option it lacks.

use std::time::Duration;

use serde_json::Value;

use super::gazelle::{by_date_desc, status_name};
use super::util::{self, add_query_param, combine_path, html_decode, Nvc, ACCEPT_JSON};
use super::{map_all, params, Chain, ParseError, Side, Site, Spec};
use crate::prowlarr::caps::Capabilities;
use crate::prowlarr::cardigann::http::{Method, Request, Response};
use crate::prowlarr::categories::IndexerCategory;
use crate::prowlarr::release::{Protocol, Release, Torrent};
use crate::prowlarr::search::{Criteria, Kind};

/// `RedactedFreeleechTokenAction`, `OrpheusFreeleechTokenAction`.
const TOKEN_PREFERRED: i64 = 1;
const TOKEN_REQUIRED: i64 = 2;

static REDACTED: Spec = Spec {
    rate_limit: Duration::from_secs(3),
    legacy_urls: &["https://redacted.ch/"],
    ..Spec::torrent("Redacted", &["https://redacted.sh/"])
};
static ORPHEUS: Spec = Spec {
    rate_limit: Duration::from_secs(3),
    ..Spec::torrent("Orpheus", &["https://orpheus.network/"])
};

/// Redacted or Orpheus with its settings.
pub struct Redacted {
    orpheus: bool,
    spec: &'static Spec,
    base_url: String,
    apikey: String,
    use_token: i64,
    freeload_only: bool,
}

pub fn site(implementation: &str, settings: &Value) -> Option<Box<dyn Site>> {
    let orpheus = match implementation {
        "Redacted" => false,
        "Orpheus" => true,
        _ => return None,
    };
    let spec = if orpheus { &ORPHEUS } else { &REDACTED };
    Some(Box::new(Redacted {
        orpheus,
        spec,
        base_url: super::base_url_of(spec, settings),
        apikey: settings["apikey"].as_str().unwrap_or("").to_string(),
        use_token: settings["useFreeleechToken"].as_i64().unwrap_or(0),
        freeload_only: !orpheus && settings["freeloadOnly"].as_bool().unwrap_or(false),
    }))
}

impl Redacted {
    fn authorization(&self) -> String {
        if self.orpheus {
            format!("token {}", self.apikey)
        } else {
            self.apikey.clone()
        }
    }

    /// `GetPagedRequests`.
    fn request(&self, c: &Criteria, caps: &Capabilities, mut p: Nvc) -> Request {
        let term = util::sanitized(c.search_term.as_deref()).trim().to_string();
        p.set("action", "browse");
        p.set("order_by", "time");
        p.set("order_way", "desc");
        if !term.trim().is_empty() {
            p.set("searchstr", term);
        }
        for cat in caps.categories.map_to_trackers(&c.categories) {
            p.set(&format!("filter_cat[{cat}]"), "1");
        }
        if self.freeload_only {
            p.set("freetorrent", "4");
        }
        let url = format!(
            "{}/ajax.php?{}",
            self.base_url.trim_end_matches('/'),
            p.query_string()
        );
        let mut r = util::indexer_request(&url, Some(ACCEPT_JSON));
        if self.orpheus {
            // `HttpRequestBuilder.Build()`: no redirect.
            r.allow_auto_redirect = false;
        }
        r.set_header("Authorization", Some(&self.authorization()));
        r
    }

    fn info_url(&self, group: &str, torrent: i64) -> String {
        let u = combine_path(&self.base_url, "/torrents.php");
        add_query_param(
            &add_query_param(&u, "id", group),
            "torrentid",
            &torrent.to_string(),
        )
    }

    fn download_url(&self, torrent: i64, can_use_token: bool) -> String {
        let u = combine_path(&self.base_url, "/ajax.php");
        let mut u = add_query_param(
            &add_query_param(&u, "action", "download"),
            "id",
            &torrent.to_string(),
        );
        if matches!(self.use_token, TOKEN_PREFERRED | TOKEN_REQUIRED) && can_use_token {
            u = add_query_param(&u, "usetoken", "1");
        }
        u
    }

    fn categories(caps: &Capabilities, category: Option<String>) -> Vec<IndexerCategory> {
        match category {
            Some(c) if !c.contains("Select Category") => caps.categories.map_tracker_desc_to_newznab(&c),
            _ => caps.categories.map_tracker_to_newznab("1"),
        }
    }

    /// `GetTitle`.
    fn title(result: &Value, t: &Value) -> String {
        let s = |v: &Value, k: &str| util::text(v, k).unwrap_or_default();
        let mut title = format!(
            "{} - {} ({})",
            s(result, "artist"),
            s(result, "groupName"),
            s(result, "groupYear")
        );
        if let Some(kind) =
            util::text(result, "releaseType").filter(|k| !k.trim().is_empty() && k != "Unknown")
        {
            title.push_str(&format!(" [{kind}]"));
        }
        if util::text(t, "remasterTitle").is_some_and(|r| !r.trim().is_empty()) {
            title.push_str(&format!(
                " [{}]",
                format!("{} {}", s(t, "remasterTitle"), s(t, "remasterYear")).trim()
            ));
        }
        let mut flags = vec![format!("{} {}", s(t, "format"), s(t, "encoding")), s(t, "media")];
        if util::flag(t, "hasLog") {
            flags.push(format!("Log ({}%)", util::int(t, "logScore")));
        }
        if util::flag(t, "hasCue") {
            flags.push("Cue".into());
        }
        format!("{title} [{}]", flags.join(" / "))
    }
}

impl Site for Redacted {
    fn spec(&self) -> &Spec {
        self.spec
    }

    fn base_url(&self) -> &str {
        &self.base_url
    }

    fn capabilities(&self) -> Capabilities {
        let mut caps = Capabilities {
            limits_default: Some(50),
            limits_max: Some(50),
            music: params(&["q", "artist", "album", "year"]),
            book: params(&["q"]),
            ..Capabilities::default()
        };
        map_all(
            &mut caps,
            &[
                ("1", "Audio", "Music"),
                ("2", "PC", "Applications"),
                ("3", "BooksEBook", "E-Books"),
                ("4", "AudioAudiobook", "Audiobooks"),
                ("5", "Other", "E-Learning Videos"),
                ("6", "Other", "Comedy"),
                ("7", "BooksComics", "Comics"),
            ],
        );
        caps
    }

    fn requests(&self, c: &Criteria, caps: &Capabilities) -> Chain {
        let mut p = Nvc::new();
        match c.kind {
            Kind::Movie | Kind::Tv => return Chain::default(),
            Kind::Music => {
                if let Some(a) = c.artist.as_deref().filter(|a| !a.trim().is_empty() && *a != "VA") {
                    p.set("artistname", a);
                }
                if let Some(a) = c.album.as_deref().filter(|a| !a.trim().is_empty()) {
                    p.set("groupname", a);
                }
                if let Some(y) = c.year {
                    p.set("year", y.to_string());
                }
            }
            _ => {}
        }
        Chain::single(self.request(c, caps, p))
    }

    fn parse(&self, r: &Response, caps: &Capabilities, _side: &mut Side) -> Result<Vec<Release>, ParseError> {
        if r.status != 200 {
            let error = util::json_of(&r.data).ok().and_then(|v| util::text(&v, "error"));
            return Err(ParseError::Indexer(format!(
                "Unexpected response status {} code from indexer request: {}",
                status_name(r.status),
                error.as_deref().unwrap_or("Check the logs for more information.")
            )));
        }
        let content_type = r.content_type().unwrap_or("");
        if !content_type.contains(ACCEPT_JSON) {
            return Err(ParseError::Indexer(format!(
                "Unexpected response header {content_type} from indexer request, expected {ACCEPT_JSON}"
            )));
        }
        let json = util::json_of(&r.data).map_err(ParseError::Other)?;
        let mut out = util::Releases::default();
        let status = util::text(&json, "status").unwrap_or_default();
        let Some(response) = util::prop(&json, "response").filter(|_| status == "success") else {
            return Ok(Vec::new());
        };
        for result in util::items(response, "results") {
            let group = util::text(result, "groupId").unwrap_or_default();
            if let Some(torrents) = util::prop(result, "torrents").and_then(Value::as_array) {
                for t in torrents {
                    let can_token = util::flag(t, "canUseToken");
                    if self.use_token == TOKEN_REQUIRED && !can_token {
                        continue;
                    }
                    let freeload = !self.orpheus && util::flag(t, "isFreeload");
                    if self.freeload_only && !freeload {
                        continue;
                    }
                    let id = util::int(t, "torrentId");
                    let info = self.info_url(&group, id);
                    let free = util::flag(t, "isFreeLeech")
                        || util::flag(t, "isNeutralLeech")
                        || freeload
                        || util::flag(t, "isPersonalFreeLeech");
                    let seeders = util::parse_long(util::text(t, "seeders").as_deref())?;
                    let leechers = util::parse_long(util::text(t, "leechers").as_deref())?;
                    let mut rel = Release::new(Protocol::Torrent);
                    rel.guid = Some(info.clone());
                    rel.info_url = Some(info);
                    rel.download_url = Some(self.download_url(id, can_token && !free));
                    rel.title = Some(html_decode(&Self::title(result, t)));
                    rel.artist = Some(html_decode(&util::text(result, "artist").unwrap_or_default()));
                    rel.album = Some(html_decode(&util::text(result, "groupName").unwrap_or_default()));
                    rel.year = util::parse_long(util::text(result, "groupYear").as_deref())?;
                    rel.size = Some(util::parse_long(util::text(t, "size").as_deref())?);
                    rel.publish_date = util::json_date(t, "time");
                    rel.files = Some(util::int(t, "fileCount") as i32);
                    rel.grabs = util::opt_int(t, "snatches").map(|n| n as i32);
                    rel.categories = Self::categories(caps, util::text(t, "category"));
                    rel.torrent = Some(Torrent {
                        seeders: Some(seeders as i32),
                        peers: Some((leechers + seeders) as i32),
                        scene: Some(util::flag(t, "scene")),
                        download_volume_factor: Some(if free { 0.0 } else { 1.0 }),
                        upload_volume_factor: Some(if util::flag(t, "isNeutralLeech") || freeload {
                            0.0
                        } else {
                            1.0
                        }),
                        ..Torrent::default()
                    });
                    out.push(rel)?;
                }
            } else {
                let can_token = util::flag(result, "canUseToken");
                if self.use_token == TOKEN_REQUIRED && !can_token {
                    continue;
                }
                let freeload = !self.orpheus && util::flag(result, "isFreeload");
                if self.freeload_only && !freeload {
                    continue;
                }
                let id = util::int(result, "torrentId");
                let info = self.info_url(&group, id);
                let free = util::flag(result, "isFreeLeech")
                    || util::flag(result, "isNeutralLeech")
                    || freeload
                    || util::flag(result, "isPersonalFreeLeech");
                let seeders = util::parse_long(util::text(result, "seeders").as_deref())?;
                let leechers = util::parse_long(util::text(result, "leechers").as_deref())?;
                let time = util::text(result, "groupTime").unwrap_or_default();
                let mut rel = Release::new(Protocol::Torrent);
                rel.guid = Some(info.clone());
                rel.info_url = Some(info);
                rel.download_url = Some(self.download_url(id, can_token && !free));
                rel.title = util::text(result, "groupName").map(|g| html_decode(&g));
                rel.size = Some(util::parse_long(util::text(result, "size").as_deref())?);
                rel.publish_date = if self.orpheus {
                    match time.trim().parse::<i64>() {
                        Ok(n) => util::from_unix(n),
                        Err(_) => {
                            let now = crate::prowlarr::cardigann::dates_now();
                            crate::prowlarr::cardigann::dates::from_fuzzy_time(&time, None, now)
                                .ok()
                                .map(|d| chrono::TimeZone::from_utc_datetime(&chrono::Utc, &d.naive()))
                        }
                    }
                } else {
                    let n = crate::prowlarr::cardigann::parseutil::coerce_long(&time)
                        .map_err(ParseError::Other)?;
                    util::from_unix(n)
                };
                rel.files = Some(util::int(result, "fileCount") as i32);
                rel.grabs = util::opt_int(result, "snatches").map(|n| n as i32);
                rel.categories = Self::categories(caps, util::text(result, "category"));
                rel.torrent = Some(Torrent {
                    seeders: Some(seeders as i32),
                    peers: Some((leechers + seeders) as i32),
                    download_volume_factor: Some(if free { 0.0 } else { 1.0 }),
                    upload_volume_factor: Some(if util::flag(result, "isNeutralLeech") || freeload {
                        0.0
                    } else {
                        1.0
                    }),
                    ..Torrent::default()
                });
                out.push(rel)?;
            }
        }
        Ok(by_date_desc(out.list))
    }

    fn download_request(
        &self,
        link: &str,
        _cookies: Option<&[(String, String)]>,
    ) -> Result<Request, ParseError> {
        let mut r = Request::new(Method::Get, link);
        r.set_header("Authorization", Some(&self.authorization()));
        Ok(r)
    }

    fn cleanup(&self, releases: Vec<Release>, c: &Criteria) -> Vec<Release> {
        if c.is_rss() {
            return releases.into_iter().take(50).collect();
        }
        releases
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::prowlarr::natives::testing;

    fn first_of(implementation: &str, file: &str) -> Vec<Release> {
        let settings = serde_json::json!({"apikey": "somekey"});
        let site = site(implementation, &settings).expect("the class");
        let criteria = Criteria {
            categories: vec![3000],
            ..Criteria::default()
        };
        testing::fetch(site.as_ref(), file, "application/json", &criteria)
    }

    /// `RedactedFixture.should_parse_recent_feed_from_Redacted`.
    #[test]
    fn redacted_parses_its_recent_feed() {
        let releases = first_of("Redacted", "Redacted/recentfeed.json");
        assert_eq!(releases.len(), 39);
        let r = &releases[0];
        assert_eq!(
            r.title.as_deref(),
            Some("Red Hot Chili Peppers - Californication (1999) [Album] [US / Reissue 2020] [FLAC 24bit Lossless / Vinyl]")
        );
        assert_eq!(r.protocol, Protocol::Torrent);
        assert_eq!(
            r.download_url.as_deref(),
            Some("https://redacted.sh/ajax.php?action=download&id=3892313")
        );
        assert_eq!(
            r.info_url.as_deref(),
            Some("https://redacted.sh/torrents.php?id=16720&torrentid=3892313")
        );
        assert_eq!(r.comment_url, None);
        assert_eq!(r.indexer, "Redacted");
        assert_eq!(
            r.publish_date.map(|d| d.to_rfc3339()).as_deref(),
            Some("2022-12-17T08:02:35+00:00")
        );
        assert_eq!(r.size, Some(1247137236));
        let t = r.torrent.as_ref().expect("a torrent");
        assert_eq!((t.info_hash.as_deref(), t.magnet_url.as_deref()), (None, None));
        assert_eq!((t.peers, t.seeders, r.files), (Some(4), Some(4), Some(23)));
        assert_eq!((r.imdb_id, r.tmdb_id, r.tvdb_id), (0, 0, 0));
        assert!(r.languages.is_empty() && r.subs.is_empty());
        assert_eq!(
            (t.download_volume_factor, t.upload_volume_factor),
            (Some(1.0), Some(1.0))
        );
    }

    /// `OrpheusFixture.should_parse_recent_feed_from_Orpheus`.
    #[test]
    fn orpheus_parses_its_recent_feed() {
        let releases = first_of("Orpheus", "Orpheus/recentfeed.json");
        assert_eq!(releases.len(), 50);
        let r = &releases[0];
        assert_eq!(
            r.title.as_deref(),
            Some("The Beatles - Abbey Road (1969) [Album] [2.0 Mix 2019] [MP3 V2 (VBR) / BD]")
        );
        assert_eq!(
            r.download_url.as_deref(),
            Some("https://orpheus.network/ajax.php?action=download&id=1902448")
        );
        assert_eq!(
            r.info_url.as_deref(),
            Some("https://orpheus.network/torrents.php?id=466&torrentid=1902448")
        );
        assert_eq!(r.indexer, "Orpheus");
        assert_eq!(
            r.publish_date.map(|d| d.to_rfc3339()).as_deref(),
            Some("2022-08-08T02:07:39+00:00")
        );
        assert_eq!(r.size, Some(68296866));
        let t = r.torrent.as_ref().expect("a torrent");
        assert_eq!((t.peers, t.seeders, r.files), (Some(0), Some(0), Some(18)));
        assert_eq!(
            (t.download_volume_factor, t.upload_volume_factor),
            (Some(1.0), Some(1.0))
        );
    }
}
