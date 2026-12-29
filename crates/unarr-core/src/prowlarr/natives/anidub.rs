//! Anidub (`Definitions/Anidub.cs`): a Russian anime tracker whose front
//! page and search list releases, each read from its own page, which the
//! parser fetches; logged in by its form.

use chrono::{Duration, NaiveDateTime, TimeZone, Utc};
use serde_json::Value;

use super::html::{NodeId, Page};
use super::util::{self, Nvc, ACCEPT_HTML};
use super::{map_all, params, Chain, Login, LoginState, ParseError, Side, Site, Spec};
use crate::prowlarr::caps::Capabilities;
use crate::prowlarr::cardigann::http::{Method, Request, Response};
use crate::prowlarr::cardigann::parseutil;
use crate::prowlarr::release::{Protocol, Release, Torrent};
use crate::prowlarr::search::{Criteria, Kind};

static SPEC: Spec = Spec {
    privacy: "semiPrivate",
    ..Spec::torrent("Anidub", &["https://tr.anidub.com/"])
};

/// `AnidubParser.CategoriesMap`, in its order: the first prefix of the
/// release page's path wins.
const CATEGORIES_MAP: &[(&str, &str)] = &[
    ("/anime_tv/full", "14"),
    ("/anime_tv/anime_ongoing", "10"),
    ("/anime_tv/shonen", "11"),
    ("/anime_tv", "2"),
    ("/xxx", "13"),
    ("/manga", "15"),
    ("/ost", "16"),
    ("/podcast", "17"),
    ("/anime_movie", "3"),
    ("/anime_ova/anime_ona", "5"),
    ("/anime_ova", "4"),
    ("/dorama/japan_dorama", "6"),
    ("/dorama/korea_dorama", "7"),
    ("/dorama/china_dorama", "8"),
    ("/dorama", "9"),
    ("/anons_ongoing", "12"),
];

pub struct Anidub {
    base_url: String,
    username: String,
    password: String,
}

pub fn site(implementation: &str, settings: &Value) -> Option<Box<dyn Site>> {
    if implementation != "Anidub" {
        return None;
    }
    let s = |k: &str| settings[k].as_str().unwrap_or("").to_string();
    Some(Box::new(Anidub {
        base_url: super::base_url_of(&SPEC, settings),
        username: s("username"),
        password: s("password"),
    }))
}

/// `GetQuality`: a release block's id, named.
fn quality(page: &Page, node: NodeId) -> Option<String> {
    let id = page.attr(node, "id").filter(|i| !i.trim().is_empty())?;
    let id = id.trim();
    Some(match id.to_lowercase().as_str() {
        "tv720" => "HDTV 720p".into(),
        "tv1080" => "HDTV 1080p".into(),
        "bd720" => "BDRip 720p".into(),
        "bd1080" => "BDRip 1080p".into(),
        "hwp" => "SDTV".into(),
        _ => id.to_uppercase(),
    })
}

/// `int.TryParse` of a counter, 0 when it is not a number.
fn counter(page: &Page, tab: NodeId, selector: &str) -> Result<i32, ParseError> {
    let text = page.q_text(tab, selector).ok_or_else(null)?;
    Ok(text.parse().unwrap_or(0))
}

fn null() -> ParseError {
    ParseError::Other("Object reference not set to an instance of an object.".into())
}

impl Anidub {
    /// `GetDateFromShowPage`: Moscow's time, "Сегодня" and "Вчера" read
    /// against the clock.
    fn date(page: &Page) -> chrono::DateTime<Utc> {
        let text = page
            .q(page.root(), ".story_inf > li:nth-child(2)")
            .and_then(|li| page.doc.children(li).last().copied())
            .filter(|&n| page.doc.is_text(n))
            .map(|n| page.doc.text_content(n).trim().to_string())
            .unwrap_or_default();
        let now_local = Utc::now() + Duration::hours(3);
        let text = text
            .replace(
                "Вчера",
                &(now_local - Duration::days(1)).format("%-d-%m-%Y").to_string(),
            )
            .replace("Сегодня", &now_local.format("%-d-%m-%Y").to_string());
        match NaiveDateTime::parse_from_str(&text, "%d-%m-%Y, %H:%M") {
            Ok(d) => Utc.from_utc_datetime(&d) - Duration::hours(3),
            Err(_) => Utc::now(),
        }
    }

    /// `ParseRelease`: one release per quality block of a release page.
    fn release_page(
        &self,
        caps: &Capabilities,
        r: &Response,
        out: &mut util::Releases,
    ) -> Result<(), ParseError> {
        let page = Page::parse(&r.content());
        let url = r.request.url.clone();
        let path = reqwest::Url::parse(&url)
            .map(|u| u.path().to_string())
            .unwrap_or_default();
        let categories = CATEGORIES_MAP
            .iter()
            .find(|(prefix, _)| path.starts_with(prefix))
            .map(|(_, id)| caps.categories.map_tracker_to_newznab(id))
            .unwrap_or_default();
        let base_title = page
            .q_text(page.root(), "#news-title")
            .ok_or_else(null)?
            .trim()
            .to_string();
        let published = Self::date(&page);
        for tab in page.qa(page.root(), "#tabs .torrent_c > div") {
            let title = match page.parent(tab).and_then(|p| quality(&page, p)) {
                Some(q) => format!("{base_title} [{q}]"),
                None => base_title.clone(),
            };
            let id = page.attr(tab, "id").unwrap_or_default();
            let torrent_id = id.replace("torrent_", "").replace("_info", "");
            let seeders = counter(&page, tab, ".list.down > .li_distribute_m")?;
            let leechers = counter(&page, tab, ".list.down > .li_swing_m")?;
            let size = page.q_text(tab, ".list.down > .red").ok_or_else(null)?;
            let mut release = Release::new(Protocol::Torrent);
            release.title = Some(title);
            release.info_url = Some(url.clone());
            release.guid = Some(format!("{url}{id}"));
            release.grabs = Some(counter(&page, tab, ".list.down > .li_download_m")?);
            release.categories = categories.clone();
            release.publish_date = Some(published);
            release.download_url = Some(format!("{}engine/download.php?id={torrent_id}", self.base_url));
            release.size = Some(parseutil::get_bytes(&size).map_err(ParseError::Other)?);
            release.torrent = Some(Torrent {
                seeders: Some(seeders),
                peers: Some(seeders + leechers),
                download_volume_factor: Some(0.0),
                upload_volume_factor: Some(1.0),
                ..Torrent::default()
            });
            out.push(release)?;
        }
        Ok(())
    }

    fn request(&self, term: &str) -> Chain {
        static TRAILING_NUMBERS: util::Re = util::Re::new(|| util::regex(r"(?:[SsEe]?\d{1,4}){1,2}$"));
        if term.trim().is_empty() {
            return Chain::single(util::indexer_request(&self.base_url, Some(ACCEPT_HTML)));
        }
        let url = format!("{}/index.php?do=search", self.base_url.trim_end_matches('/'));
        let mut r = util::indexer_request(&url, Some(ACCEPT_HTML));
        r.method = Method::Post;
        let story = util::replace_all(&TRAILING_NUMBERS, term, "")
            .trim_end()
            .to_string();
        let mut form = Nvc::new();
        for (k, v) in [
            ("do", "search"),
            ("subaction", "search"),
            ("search_start", "1"),
            ("full_search", "1"),
            ("result_from", "1"),
            ("story", story.as_str()),
            ("titleonly", "3"),
            ("searchuser", ""),
            ("replyless", "0"),
            ("replylimit", "0"),
            ("searchdate", "0"),
            ("beforeafter", "after"),
            ("sortby", ""),
            ("resorder", "desc"),
            ("showposts", "1"),
            ("catlist[]", "0"),
        ] {
            form.add(k, v);
        }
        r.body = Some((
            "application/x-www-form-urlencoded".into(),
            form.query_string().into_bytes(),
        ));
        Chain::single(r)
    }
}

impl Site for Anidub {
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
            book: params(&["q"]),
            music: params(&["q"]),
            ..Capabilities::default()
        };
        map_all(
            &mut caps,
            &[
                ("2", "TVAnime", "Аниме TV"),
                ("3", "Movies", "Аниме Фильмы"),
                ("4", "TVAnime", "Аниме OVA"),
                ("5", "TVAnime", "Аниме OVA |- Аниме ONA"),
                ("6", "TV", "Дорамы / Японские Сериалы и Фильмы"),
                ("7", "TV", "Дорамы / Корейские Сериалы и Фильмы"),
                ("8", "TV", "Дорамы / Китайские Сериалы и Фильмы"),
                ("9", "TV", "Дорамы"),
                ("10", "TVAnime", "Аниме TV / Аниме Ongoing"),
                ("11", "TVAnime", "Аниме TV / Многосерийный сёнэн"),
                ("12", "Other", "Аниме Ongoing Анонсы"),
                ("13", "XXX", "18+"),
                ("14", "TVAnime", "Аниме TV / Законченные сериалы"),
                ("15", "BooksComics", "Манга"),
                ("16", "Audio", "OST"),
                ("17", "Audio", "Подкасты"),
            ],
        );
        caps
    }

    fn requests(&self, c: &Criteria, _caps: &Capabilities) -> Chain {
        match c.kind {
            Kind::Tv => self.request(&util::sanitized_tv(c)),
            _ => self.request(&util::sanitized(c.search_term.as_deref())),
        }
    }

    /// The release pages the front page or the search lists, each fetched
    /// with the site as `Referer` and without the indexer's cookies.
    fn follow_ups(&self, r: &Response) -> Result<Vec<Request>, ParseError> {
        let page = Page::parse(&r.content());
        Ok(page
            .qa(
                page.root(),
                ".searchitem > h3 > a[href], #dle-content > .story > .story_h > .lcol > h2 > a[href]",
            )
            .into_iter()
            .map(|link| {
                let mut request = Request::new(Method::Get, page.attr(link, "href").unwrap_or_default());
                request.set_header("Referer", Some(&self.base_url));
                request.set_header("Accept", Some(ACCEPT_HTML));
                request
            })
            .collect())
    }

    fn parse(&self, r: &Response, caps: &Capabilities, side: &mut Side) -> Result<Vec<Release>, ParseError> {
        self.parse_followed(r, caps, side, None, &[])
    }

    fn parse_followed(
        &self,
        _r: &Response,
        caps: &Capabilities,
        _side: &mut Side,
        _looked_up: Option<&Response>,
        followed: &[Response],
    ) -> Result<Vec<Release>, ParseError> {
        let mut out = util::Releases::default();
        for answer in followed {
            self.release_page(caps, answer, &mut out)?;
        }
        Ok(out.list)
    }

    fn login_needed(&self, r: &Response) -> bool {
        !r.content().contains("index.php?action=logout")
    }

    /// `DoLogin`: the front page for its cookies, then the form.
    fn login(&self, state: &LoginState<'_>) -> Result<Login, ParseError> {
        match state.answers {
            [] => {
                let mut r = Request::new(Method::Get, self.base_url.clone());
                r.allow_auto_redirect = true;
                Ok(Login::Send {
                    request: r,
                    auth: true,
                })
            }
            [main] => {
                let mut r = Request::new(Method::Post, format!("{}index.php", self.base_url));
                r.allow_auto_redirect = true;
                r.set_cookies(&main.cookies);
                r.set_form(&[
                    ("login_name".into(), self.username.clone()),
                    ("login_password".into(), self.password.clone()),
                    ("login".into(), "submit".into()),
                ]);
                Ok(Login::Send {
                    request: r,
                    auth: true,
                })
            }
            [_, answer, ..] => {
                if self.login_needed(answer) {
                    let dom = Page::parse(&answer.content());
                    let message = dom
                        .q_text(dom.root(), "#content .berror .berror_c")
                        .map(|m| m.trim().to_string())
                        .unwrap_or_else(|| "Unknown error message, please report.".into());
                    return Err(ParseError::Auth(message));
                }
                Ok(Login::Done(Some(answer.cookies.clone())))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_story_drops_the_episode_numbers() {
        let site = site("Anidub", &serde_json::json!({})).expect("the class");
        let caps = site.capabilities();
        let c = Criteria {
            kind: Kind::Tv,
            search_term: Some("Frieren".into()),
            season: Some(1),
            episode: Some("28".into()),
            ..Criteria::default()
        };
        let chain = site.requests(&c, &caps);
        let r = chain.first().expect("a request");
        assert_eq!(r.url, "https://tr.anidub.com/index.php?do=search");
        let body = String::from_utf8(r.body.clone().expect("a form").1).expect("text");
        assert!(body.contains("&story=Frieren&"), "{body}");
    }
}
