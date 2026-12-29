//! BakaBT (`Definitions/BakaBT.cs`): a private anime tracker scraped from
//! its `browse.php`, logged in by its form (with the page's `loginKey`);
//! a download goes through the release's page, which names the file.

use chrono::{TimeZone, Utc};
use serde_json::Value;

use super::html::Page;
use super::util;
use super::{map_all, params, std_cat, Chain, Login, LoginState, ParseError, Side, Site, Spec};
use crate::prowlarr::caps::Capabilities;
use crate::prowlarr::cardigann::http::{web_url_encode, Method, Request, Response};
use crate::prowlarr::cardigann::parseutil;
use crate::prowlarr::categories::IndexerCategory;
use crate::prowlarr::release::{Protocol, Release, Torrent};
use crate::prowlarr::search::Criteria;

static SPEC: Spec = Spec::torrent("BakaBT", &["https://bakabt.me/"]);

pub struct BakaBt {
    base_url: String,
    username: String,
    password: String,
    freeleech_only: bool,
    add_romaji_title: bool,
    append_season: bool,
    adult_content: bool,
}

pub fn site(implementation: &str, settings: &Value) -> Option<Box<dyn Site>> {
    if implementation != "BakaBT" {
        return None;
    }
    let s = |k: &str| settings[k].as_str().unwrap_or("").to_string();
    let b = |k: &str| settings[k].as_bool().unwrap_or(false);
    Some(Box::new(BakaBt {
        base_url: super::base_url_of(&SPEC, settings),
        username: s("username"),
        password: s("password"),
        freeleech_only: b("freeleechOnly"),
        add_romaji_title: b("addRomajiTitle"),
        append_season: b("appendSeason"),
        adult_content: b("adultContent"),
    }))
}

fn null() -> ParseError {
    ParseError::Other("Object reference not set to an instance of an object.".into())
}

/// The index of the first `(` or `[`, the text's length without either.
fn split_point(text: &str) -> usize {
    let a = text.find('(').unwrap_or(text.len());
    let b = text.find('[').unwrap_or(text.len());
    a.min(b)
}

/// `int.Parse` of a page's number.
fn int(text: &str) -> Result<i32, ParseError> {
    text.trim()
        .parse()
        .map_err(|_| ParseError::Other(format!("The input string '{text}' was not in a correct format.")))
}

impl BakaBt {
    fn login_url(&self) -> String {
        format!("{}login.php", self.base_url)
    }

    /// `BakaBTParser.GetNextCategory`.
    fn next_category(
        &self,
        page: &Page,
        row: super::html::NodeId,
        caps: &Capabilities,
        current: Vec<IndexerCategory>,
    ) -> Vec<IndexerCategory> {
        let name = page
            .q(row, "td.category span")
            .and_then(|n| page.attr(n, "title"))
            .filter(|t| !t.trim().is_empty());
        match name {
            Some(name) => {
                let mapped = caps.categories.map_tracker_desc_to_newznab(&name);
                if mapped.is_empty() {
                    vec![std_cat("TVAnime")]
                } else {
                    mapped
                }
            }
            None => current,
        }
    }
}

impl Site for BakaBt {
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
            music: params(&["q"]),
            book: params(&["q"]),
            ..Capabilities::default()
        };
        map_all(
            &mut caps,
            &[
                ("1", "TVAnime", "Anime Series"),
                ("2", "TVAnime", "OVA"),
                ("3", "AudioOther", "Soundtrack"),
                ("4", "BooksComics", "Manga"),
                ("5", "Movies", "Anime Movie"),
                ("6", "TVOther", "Live Action"),
                ("7", "BooksOther", "Artbook"),
                ("8", "AudioVideo", "Music Video"),
                ("9", "BooksEBook", "Light Novel"),
            ],
        );
        caps
    }

    /// `BakaBTRequestGenerator.GetPagedRequests`, with the sanitised term
    /// for every kind of search.
    fn requests(&self, c: &Criteria, _caps: &Capabilities) -> Chain {
        static EPISODE: util::Re = util::Re::new(|| util::regex(r".*(?=\s(?:[Ee]\d+|\d+)$)"));
        let term = util::sanitized(c.search_term.as_deref());
        let search = util::group(&EPISODE, &term, 0).unwrap_or(term);
        let base = if self.adult_content {
            "browse.php?only=0&hentai=1&incomplete=1&lossless=1&hd=1&multiaudio=1&bonus=1&reorder=1&q="
        } else {
            "browse.php?only=0&incomplete=1&lossless=1&hd=1&multiaudio=1&bonus=1&reorder=1&q="
        };
        let url = format!("{}{base}{}", self.base_url, web_url_encode(&search));
        Chain::single(util::indexer_request(&url, None))
    }

    fn parse(&self, r: &Response, caps: &Capabilities, _side: &mut Side) -> Result<Vec<Release>, ParseError> {
        let page = Page::parse(&r.content());
        let mut out = util::Releases::default();
        let mut current = vec![std_cat("TVAnime")];
        for row in page.qa(page.root(), ".torrents tr.torrent, .torrents tr.torrent_alt") {
            let down = if page.q(row, "span.freeleech").is_some() {
                0.0
            } else {
                1.0
            };
            if self.freeleech_only && down != 0.0 {
                continue;
            }
            let Some(title_link) = page.q(row, "a.title, a.alt_title") else {
                continue;
            };
            let title = page.text(title_link).trim().to_string();
            let split = split_point(&title);
            let (series, info) = title.split_at(split);
            current = self.next_category(&page, row, caps, current);
            let mut titles: Vec<&str> = series.split(" | ").filter(|t| !t.is_empty()).collect();
            if titles.len() > 1 && !self.add_romaji_title {
                titles.remove(0);
            }
            for name in titles {
                let mut full = format!("{name}{info}").trim().to_string();
                if !full.contains("Season") && self.append_season {
                    let at = split_point(&full);
                    full = format!("{} Season 1 {}", &full[..at], &full[at..]);
                }
                let guid = format!(
                    "{}{}",
                    self.base_url,
                    page.attr(title_link, "href").unwrap_or_default()
                );
                let peers_link = page.q(row, ".peers a").ok_or_else(null)?;
                let peers = page.qa(row, ".peers");
                let first = peers.first().ok_or_else(null)?;
                let text_node = page.doc.children(*first).first().copied().ok_or_else(null)?;
                let grabs = page
                    .doc
                    .text_content(text_node)
                    .trim_end()
                    .trim_end_matches('/')
                    .trim_end()
                    .replace('k', "000");
                let links = page.qa(row, ".peers a");
                let seeders = int(&page.text(*links.first().ok_or_else(null)?))?;
                let leechers = int(&page.text(*links.get(1).ok_or_else(null)?))?;
                let size = page.q_text(row, ".size").ok_or_else(null)?;
                let mut date = page.q_text(row, ".added").ok_or_else(null)?.replace('\'', "");
                if date.split(' ').next().is_some_and(|d| d.chars().count() == 1) {
                    date = format!("0{date}");
                }
                let now = crate::prowlarr::cardigann::dates_now().naive_local();
                let published = if date.eq_ignore_ascii_case("yesterday") {
                    now - chrono::Duration::days(1)
                } else if date.eq_ignore_ascii_case("today") {
                    now
                } else {
                    util::parse_exact(&date, "dd MMM yy")?.naive_utc()
                };
                let mut release = Release::new(Protocol::Torrent);
                release.title = Some(full);
                release.categories = current.clone();
                release.description = page.q_text(row, "span.tags");
                release.guid = Some(guid.clone());
                release.info_url = Some(guid);
                release.download_url = Some(format!(
                    "{}{}",
                    self.base_url,
                    page.attr(peers_link, "href").unwrap_or_default()
                ));
                release.grabs = Some(int(&grabs)?);
                release.size = Some(parseutil::get_bytes(&size).map_err(ParseError::Other)?);
                release.publish_date = Some(Utc.from_utc_datetime(&published));
                release.torrent = Some(Torrent {
                    seeders: Some(seeders),
                    peers: Some(seeders + leechers),
                    minimum_ratio: Some(1.0),
                    minimum_seed_time: Some(172800),
                    download_volume_factor: Some(down),
                    upload_volume_factor: Some(1.0),
                    ..Torrent::default()
                });
                out.push(release)?;
            }
        }
        Ok(out.list)
    }

    fn login_needed(&self, r: &Response) -> bool {
        r.content().contains("loginForm")
    }

    /// `DoLogin`: the login page for its `loginKey` and cookies, then the
    /// form.
    fn login(&self, state: &LoginState<'_>) -> Result<Login, ParseError> {
        match state.answers {
            [] => {
                let mut r = Request::new(Method::Get, self.login_url());
                r.allow_auto_redirect = true;
                Ok(Login::Send {
                    request: r,
                    auth: true,
                })
            }
            [page] => {
                let dom = Page::parse(&page.content());
                let mut form = Vec::new();
                if let Some(key) = dom.q(dom.root(), "input[name=\"loginKey\"]") {
                    form.push(("loginKey".to_string(), dom.attr(key, "value").unwrap_or_default()));
                }
                form.push(("username".into(), self.username.clone()));
                form.push(("password".into(), self.password.clone()));
                form.push(("returnto".into(), "/index.php".into()));
                let pairs: Vec<(&str, &str)> = form.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
                let mut r = util::form_post(&self.login_url(), &pairs);
                r.set_cookies(&page.cookies);
                Ok(Login::Send {
                    request: r,
                    auth: true,
                })
            }
            [_, answer, ..] => {
                if self.login_needed(answer) {
                    let dom = Page::parse(&answer.content());
                    let message = dom
                        .q_text(dom.root(), "#loginError, .error")
                        .map(|m| m.trim().to_string())
                        .unwrap_or_else(|| "Unknown error message, please report.".into());
                    return Err(ParseError::Auth(message));
                }
                Ok(Login::Done(Some(answer.cookies.clone())))
            }
        }
    }

    /// `Download`: the release's page first, whose `.download_link` names
    /// the file.
    fn download_lookup(&self, link: &str, cookies: Option<&[(String, String)]>) -> Option<Request> {
        let mut r = Request::new(Method::Get, link);
        r.set_cookies(cookies.unwrap_or(&[]));
        Some(r)
    }

    fn download_link(&self, _link: &str, answer: &Response) -> Result<String, ParseError> {
        let dom = Page::parse(&answer.content());
        dom.q_attr(dom.root(), ".download_link", "href")
            .filter(|h| !h.trim().is_empty())
            .map(|h| format!("{}{h}", self.base_url))
            .ok_or_else(|| ParseError::Other("Unable to find download link.".into()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_episode_number_is_left_out_of_the_term() {
        let site = site("BakaBT", &serde_json::json!({})).expect("the class");
        let caps = site.capabilities();
        let c = Criteria {
            search_term: Some("Frieren 28".into()),
            ..Criteria::default()
        };
        assert!(site
            .requests(&c, &caps)
            .first()
            .expect("a request")
            .url
            .ends_with("&q=Frieren"));
    }
}
