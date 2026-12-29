//! SubsPlease (`Definitions/SubsPlease.cs`): a public anime release group
//! with a JSON API whose answers are magnets.

use serde::de::{Deserializer, MapAccess, Visitor};
use serde_json::Value;

use super::gazelle::status_name;
use super::util::{self, ACCEPT_JSON};
use super::{map_all, params, std_cat, Chain, ParseError, Side, Site, Spec};
use crate::prowlarr::caps::Capabilities;
use crate::prowlarr::cardigann::http::Response;
use crate::prowlarr::release::{Protocol, Release, Torrent};
use crate::prowlarr::search::{Criteria, Kind};

static SPEC: Spec = Spec {
    privacy: "public",
    legacy_urls: &["https://subsplease.nocensor.space/"],
    ..Spec::torrent(
        "SubsPlease",
        &[
            "https://subsplease.org/",
            "https://subsplease.mrunblock.bond/",
            "https://subsplease.nocensor.click/",
        ],
    )
};

static RESOLUTION: util::Re = util::Re::new(|| util::regex(r"(?i)\d{3,4}p"));
static SUBSPLEASE: util::Re = util::Re::new(|| util::regex(r"(?i)\[?SubsPlease\]?\s*"));
static SIZE: util::Re = util::Re::new(|| util::regex(r"(?i)\&xl=(?<size>\d+)"));

pub struct SubsPlease {
    base_url: String,
}

pub fn site(implementation: &str, settings: &Value) -> Option<Box<dyn Site>> {
    if implementation != "SubsPlease" {
        return None;
    }
    Some(Box::new(SubsPlease {
        base_url: super::base_url_of(&SPEC, settings),
    }))
}

/// A JSON object's properties in their order (`Dictionary<string, T>`
/// keeps the order they were read in).
struct Ordered(Vec<(String, Value)>);

impl<'de> serde::Deserialize<'de> for Ordered {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct V;
        impl<'de> Visitor<'de> for V {
            type Value = Ordered;
            fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                f.write_str("an object")
            }
            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Ordered, A::Error> {
                let mut out: Vec<(String, Value)> = Vec::new();
                while let Some((k, v)) = map.next_entry::<String, Value>()? {
                    match out.iter_mut().find(|(n, _)| *n == k) {
                        Some(slot) => slot.1 = v,
                        None => out.push((k, v)),
                    }
                }
                Ok(Ordered(out))
            }
        }
        d.deserialize_map(V)
    }
}

impl SubsPlease {
    fn request(&self, term: &str, c: &Criteria) -> crate::prowlarr::cardigann::http::Request {
        let mut q = util::Nvc::of(&[("tz", "UTC")]);
        if c.is_rss() {
            q.set("f", "latest");
        } else {
            let mut term = util::replace_all(&SUBSPLEASE, term, "").trim().to_string();
            if let Some(res) = util::group(&RESOLUTION, &term, 0) {
                term = term.replacen(&res, "", usize::MAX).trim().to_string();
            }
            q.set("f", "search");
            q.set("s", term);
        }
        let url = format!(
            "{}/api/?{}",
            self.base_url.trim_end_matches('/'),
            q.query_string()
        );
        util::indexer_request(&url, Some(ACCEPT_JSON))
    }
}

/// `GetReleaseSize`: the magnet's `xl`, else a guess by resolution.
fn release_size(magnet: Option<&str>, resolution: &str) -> i64 {
    if let Some(size) = magnet
        .and_then(|m| util::group(&SIZE, m, 1))
        .and_then(|s| s.parse::<i64>().ok())
        .filter(|s| *s > 0)
    {
        return size;
    }
    match resolution {
        "1080" => (1.3f64 * 1024.0 * 1024.0 * 1024.0).round() as i64,
        "720" => 700 * 1024 * 1024,
        "480" => 350 * 1024 * 1024,
        _ => 1024 * 1024 * 1024,
    }
}

impl Site for SubsPlease {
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
            ..Capabilities::default()
        };
        map_all(&mut caps, &[("1", "TVAnime", ""), ("2", "MoviesOther", "")]);
        caps
    }

    fn requests(&self, c: &Criteria, _caps: &Capabilities) -> Chain {
        match c.kind {
            Kind::Music | Kind::Book => Chain::default(),
            Kind::Tv => {
                let mut term = util::sanitized(c.search_term.as_deref()).trim().to_string();
                if let Some(season) = c.season.filter(|s| *s > 1) {
                    term.push_str(&format!(" S{season}"));
                }
                if let Some(ep) = c
                    .episode
                    .as_deref()
                    .and_then(|e| e.trim().parse::<i32>().ok())
                    .filter(|e| *e > 0)
                {
                    term.push_str(&format!(" {ep:02}"));
                }
                Chain::single(self.request(&term, c))
            }
            _ => Chain::single(self.request(&util::sanitized(c.search_term.as_deref()), c)),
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
                "Unexpected response status {} code from indexer request",
                status_name(r.status)
            )));
        }
        let content = r.content();
        let mut out = util::Releases::default();
        if content.trim().is_empty() || content == "[]" {
            return Ok(Vec::new());
        }
        let shows: Ordered = serde_json::from_str(content.trim_start_matches('\u{feff}'))
            .map_err(|e| ParseError::Other(e.to_string()))?;
        for (_, value) in &shows.0 {
            let episode = util::text(value, "episode").unwrap_or_default();
            let show = util::text(value, "show").unwrap_or_default();
            let published = util::text(value, "release_date").and_then(|d| util::utc_of_text(&d));
            for d in util::items(value, "downloads") {
                let resolution = util::text(d, "res").unwrap_or_default();
                let magnet = util::text(d, "magnet");
                let mut rel = Release::new(Protocol::Torrent);
                rel.info_url = Some(format!(
                    "{}shows/{}/",
                    self.base_url,
                    util::text(value, "page").unwrap_or_default()
                ));
                rel.publish_date = published;
                rel.files = Some(1);
                rel.categories = vec![std_cat("TVAnime")];
                if let Some(image) = util::text(value, "image_url").filter(|i| !i.trim().is_empty()) {
                    rel.poster_url = Some(format!("{}{}", self.base_url, image.trim_start_matches('/')));
                }
                if episode.to_lowercase() == "movie" {
                    rel.categories.push(std_cat("MoviesOther"));
                }
                rel.title = Some(format!("[SubsPlease] {show} - {episode} ({resolution}p)"));
                rel.guid = magnet.clone();
                rel.size = Some(release_size(magnet.as_deref(), &resolution));
                rel.torrent = Some(Torrent {
                    magnet_url: magnet,
                    seeders: Some(1),
                    peers: Some(2),
                    minimum_ratio: Some(1.0),
                    minimum_seed_time: Some(172800),
                    download_volume_factor: Some(0.0),
                    upload_volume_factor: Some(1.0),
                    ..Torrent::default()
                });
                out.push(rel)?;
            }
        }
        Ok(out.list)
    }
}
