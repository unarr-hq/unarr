//! Prowlarr's native indexers (`Indexers/Definitions`), ported class by
//! class: each site's settings, capabilities, request generator, parser,
//! login and download, as the original has them. What they share with
//! `HttpIndexerBase` (the pages, the relogin, the status, the download)
//! runs in `service::native`; a site here is the part that differs.
//!
//! A site is pure: it builds requests and reads answers. Its login is a
//! sequence of requests the service sends one by one (`Site::login`), each
//! step seeing the answers of the steps before.

use std::time::Duration;

use serde_json::Value;

use super::caps::Capabilities;
use super::cardigann::http::{Request, Response};
use super::categories::{self, IndexerCategory};
use super::release::{Protocol, Release};
use super::search::Criteria;

pub mod anidex;
pub mod anidub;
pub mod animebytes;
pub mod avistaz;
pub mod bakabt;
pub mod beyondhd;
pub mod bithdtv;
pub mod broadcasthenet;
pub mod filelist;
pub mod gazelle;
pub mod gazellegames;
pub mod hdbits;
pub mod hdtorrents;
pub mod headphones;
pub mod html;
pub mod immortalseed;
pub mod iptorrents;
pub mod libble;
pub mod mteamtp;
pub mod myanonamouse;
pub mod nebulance;
pub mod norbits;
pub mod nzbindex;
pub mod orpheus;
pub mod passthepopcorn;
pub mod pixelhd;
pub mod pretome;
pub mod redacted;
pub mod revolutiontt;
pub mod rutracker;
pub mod scenehd;
pub mod shazbat;
pub mod speedapp;
pub mod speedcd;
pub mod subsplease;
pub mod toloka;
pub mod torrentbytes;
pub mod torrentday;
pub mod torrentpotato;
pub mod torrentrss;
pub mod torrentscsv;
pub mod torrentsyndikat;
pub mod uniotaku;
pub mod util;
pub mod xspeeds;

/// What a class declares of itself (`Name`, `IndexerUrls`, `Privacy`,
/// `RateLimit`, `PageSize`...).
#[derive(Debug, Clone)]
pub struct Spec {
    pub implementation: &'static str,
    pub urls: &'static [&'static str],
    pub legacy_urls: &'static [&'static str],
    /// `private`, `public` or `semiPrivate`.
    pub privacy: &'static str,
    pub protocol: Protocol,
    pub rate_limit: Duration,
    pub page_size: usize,
    pub supports_pagination: bool,
    pub supports_rss: bool,
    pub supports_search: bool,
    pub encoding: &'static encoding_rs::Encoding,
}

impl Spec {
    /// The defaults of `HttpIndexerBase` and `TorrentIndexerBase`.
    pub const fn torrent(implementation: &'static str, url: &'static [&'static str]) -> Spec {
        Spec {
            implementation,
            urls: url,
            legacy_urls: &[],
            privacy: "private",
            protocol: Protocol::Torrent,
            rate_limit: Duration::from_secs(2),
            page_size: 0,
            supports_pagination: false,
            supports_rss: true,
            supports_search: true,
            encoding: encoding_rs::UTF_8,
        }
    }
}

/// `IndexerPageableRequestChain`: tiers of pageable requests, each a list
/// of pages tried in turn. A tier is tried only when the ones before found
/// nothing.
#[derive(Debug, Clone, Default)]
pub struct Chain {
    pub tiers: Vec<Vec<Vec<Request>>>,
}

impl Chain {
    /// `Add(IEnumerable<IndexerRequest>)`: one pageable request on the
    /// current tier.
    pub fn add(&mut self, pages: Vec<Request>) {
        if self.tiers.is_empty() {
            self.tiers.push(Vec::new());
        }
        if let Some(t) = self.tiers.last_mut() {
            t.push(pages);
        }
    }

    /// `AddTier()`: a new tier, unless the current one is still empty.
    pub fn add_tier(&mut self) {
        if self.tiers.last().is_some_and(|t| !t.is_empty()) {
            self.tiers.push(Vec::new());
        }
    }

    pub fn single(request: Request) -> Chain {
        let mut c = Chain::default();
        c.add(vec![request]);
        c
    }

    /// `GetAllTiers().FirstOrDefault()?.FirstOrDefault()`: the test's request.
    pub fn first(&self) -> Option<&Request> {
        self.tiers.iter().flatten().flatten().next()
    }
}

/// Why an answer could not be read, as the original's exceptions.
#[derive(Debug, Clone, PartialEq)]
pub enum ParseError {
    /// `IndexerException`: the answer is kept in the history.
    Indexer(String),
    /// `IndexerAuthException`.
    Auth(String),
    /// `RequestLimitReachedException`.
    RequestLimit(String),
    /// `UnsupportedFeedException`.
    Unsupported(String),
    /// `TooManyRequestsException`.
    TooManyRequests,
    /// Any other exception: nothing kept.
    Other(String),
}

impl ParseError {
    pub fn message(&self) -> String {
        match self {
            ParseError::Indexer(m)
            | ParseError::Auth(m)
            | ParseError::RequestLimit(m)
            | ParseError::Unsupported(m)
            | ParseError::Other(m) => m.clone(),
            ParseError::TooManyRequests => "Too many requests".into(),
        }
    }
}

/// What a parser does besides reading: `CookiesUpdater(null, null)` forgets
/// the indexer's cookies, `CookiesUpdater(cookies, expiry)` keeps others.
#[derive(Debug, Clone, Default)]
pub struct Side {
    pub forget_cookies: bool,
    pub set_cookies: Option<(Vec<(String, String)>, chrono::Duration)>,
}

/// A step of a login.
#[derive(Debug, Clone)]
pub enum Login {
    /// Send this request; `auth` sends it through `ExecuteAuth` (15
    /// seconds, an auth event in the history), else as is.
    Send { request: Request, auth: bool },
    /// The login is over: these cookies kept for 30 days (`None` keeps
    /// what is stored).
    Done(Option<Vec<(String, String)>>),
    /// Keep these settings in the indexer's stored ones
    /// (`_indexerRepository.UpdateSettings`: a token the login got), then
    /// go on with the next step.
    Save(serde_json::Map<String, Value>),
}

/// What a login step sees.
pub struct LoginState<'a> {
    /// The answers of the steps before, in order.
    pub answers: &'a [Response],
}

/// A native indexer class with its settings.
pub trait Site: Send + Sync {
    fn spec(&self) -> &Spec;

    /// The settings' `BaseUrl`, or the class's first link
    /// (`GetDefaultBaseUrl`).
    fn base_url(&self) -> &str;

    fn capabilities(&self) -> Capabilities;

    fn requests(&self, criteria: &Criteria, caps: &Capabilities) -> Chain;

    fn parse(
        &self,
        response: &Response,
        caps: &Capabilities,
        side: &mut Side,
    ) -> Result<Vec<Release>, ParseError>;

    /// `CheckIfLoginNeeded`.
    fn login_needed(&self, response: &Response) -> bool {
        response.status == 401
    }

    /// `CheckIfLoginNeeded` of a class whose check throws (IPTorrents'
    /// refused cookie): the error ends the search before any login.
    fn check_login(&self, response: &Response) -> Result<bool, ParseError> {
        Ok(self.login_needed(response))
    }

    /// The requests the parser sends while it reads an answer (a page per
    /// release or show found, Anidub's and Shazbat's), one after the other;
    /// an error status of theirs fails the search.
    fn follow_ups(&self, _response: &Response) -> Result<Vec<Request>, ParseError> {
        Ok(Vec::new())
    }

    /// `parse` with the answers of `follow_ups` and of `lookup`.
    fn parse_followed(
        &self,
        response: &Response,
        caps: &Capabilities,
        side: &mut Side,
        looked_up: Option<&Response>,
        _followed: &[Response],
    ) -> Result<Vec<Release>, ParseError> {
        self.parse_with(response, caps, side, looked_up)
    }

    /// `DoLogin`, one step at a time; the default logs in to nothing.
    fn login(&self, _state: &LoginState<'_>) -> Result<Login, ParseError> {
        Ok(Login::Done(None))
    }

    /// `GetCookies`: the stored cookies, or the settings' own.
    fn cookies(&self, stored: Option<Vec<(String, String)>>) -> Option<Vec<(String, String)>> {
        stored
    }

    /// `GetDownloadRequest`.
    fn download_request(
        &self,
        link: &str,
        cookies: Option<&[(String, String)]>,
    ) -> Result<Request, ParseError> {
        let mut r = Request::new(super::cardigann::http::Method::Get, link);
        if let Some(c) = cookies {
            r.set_cookies(c);
        }
        Ok(r)
    }

    /// `Download` that first asks the site for the file's link (M-Team's
    /// token): the request whose answer names it.
    fn download_lookup(&self, _link: &str, _cookies: Option<&[(String, String)]>) -> Option<Request> {
        None
    }

    /// The link the answer of `download_lookup` names.
    fn download_link(&self, link: &str, _answer: &Response) -> Result<String, ParseError> {
        Ok(link.to_string())
    }

    /// A request the parser needs the answer of before it reads an answer
    /// (MyAnonamouse's user class), `None` when it needs none.
    fn lookup(&self, _response: &Response) -> Option<Request> {
        None
    }

    /// `parse` with the answer of `lookup`, when there was one.
    fn parse_with(
        &self,
        response: &Response,
        caps: &Capabilities,
        side: &mut Side,
        _looked_up: Option<&Response>,
    ) -> Result<Vec<Release>, ParseError> {
        self.parse(response, caps, side)
    }

    /// Whether `Test` forgets the stored cookies first (`UpdateCookies(null, null)`).
    fn clears_cookies_on_test(&self) -> bool {
        false
    }

    /// The search type the history keeps when the class's generator changes
    /// the criteria's (Headphones' `SearchType = "search"`); `None` keeps it.
    fn search_type(&self, _criteria: &Criteria, _caps: &Capabilities) -> Option<String> {
        None
    }

    /// Whether a download refused with 401 logs in and downloads once more
    /// (AnimeZ's `Download`).
    fn relogin_on_unauthorized_download(&self) -> bool {
        false
    }

    /// `CleanupReleases` past the base's.
    fn cleanup(&self, releases: Vec<Release>, _criteria: &Criteria) -> Vec<Release> {
        releases
    }

    /// `SuppressHttpErrorStatusCodes` of the class's requests: error
    /// statuses left to its parser rather than thrown before it.
    fn suppressed_statuses(&self) -> &[u16] {
        &[]
    }

    /// `ModifyRequest` after a relogin: the request's cookies are the
    /// login's.
    fn modify_request(&self, request: &mut Request, cookies: Option<&[(String, String)]>) {
        request.cookies.clear();
        if let Some(c) = cookies {
            request.set_cookies(c);
        }
    }
}

/// A module's `site`: its class for an implementation's name, or none.
type Builder = fn(&str, &Value) -> Option<Box<dyn Site>>;

/// The class of an implementation's name, with the indexer's settings.
pub fn site(implementation: &str, settings: &Value) -> Option<Box<dyn Site>> {
    let builders: [Builder; 43] = [
        gazelle::site,
        avistaz::site,
        speedapp::site,
        filelist::site,
        hdbits::site,
        broadcasthenet::site,
        redacted::site,
        orpheus::site,
        gazellegames::site,
        passthepopcorn::site,
        nebulance::site,
        torrentsyndikat::site,
        animebytes::site,
        myanonamouse::site,
        beyondhd::site,
        mteamtp::site,
        nzbindex::site,
        torrentscsv::site,
        subsplease::site,
        torrentday::site,
        scenehd::site,
        torrentpotato::site,
        headphones::site,
        torrentrss::site,
        rutracker::site,
        toloka::site,
        iptorrents::site,
        anidub::site,
        bakabt::site,
        anidex::site,
        shazbat::site,
        speedcd::site,
        xspeeds::site,
        libble::site,
        norbits::site,
        immortalseed::site,
        uniotaku::site,
        hdtorrents::site,
        pretome::site,
        revolutiontt::site,
        torrentbytes::site,
        bithdtv::site,
        pixelhd::site,
    ];
    builders.iter().find_map(|b| b(implementation, settings))
}

/// `GetDefaultBaseUrl`: the settings' link, the class's first when none or
/// a legacy one.
pub fn base_url_of(spec: &Spec, settings: &Value) -> String {
    let stored = settings["baseUrl"].as_str().unwrap_or("");
    let first = spec.urls.first().copied().unwrap_or("");
    if stored.trim().is_empty() && !first.trim().is_empty() {
        return first.to_string();
    }
    if !stored.trim().is_empty() && spec.legacy_urls.contains(&stored) {
        return first.to_string();
    }
    stored.to_string()
}

/// `NewznabStandardCategory.<name>`.
pub fn std_cat(name: &str) -> IndexerCategory {
    let id = match name {
        "Console" => 1000,
        "ConsoleNDS" => 1010,
        "ConsolePSP" => 1020,
        "ConsoleWii" => 1030,
        "ConsoleXBox" => 1040,
        "ConsoleXBox360" => 1050,
        "ConsoleWiiware" => 1060,
        "ConsoleXBox360DLC" => 1070,
        "ConsolePS3" => 1080,
        "ConsoleOther" => 1090,
        "Console3DS" => 1110,
        "ConsolePSVita" => 1120,
        "ConsoleWiiU" => 1130,
        "ConsoleXBoxOne" => 1140,
        "ConsolePS4" => 1180,
        "Movies" => 2000,
        "MoviesForeign" => 2010,
        "MoviesOther" => 2020,
        "MoviesSD" => 2030,
        "MoviesHD" => 2040,
        "MoviesUHD" => 2045,
        "MoviesBluRay" => 2050,
        "Movies3D" => 2060,
        "MoviesDVD" => 2070,
        "MoviesWEBDL" => 2080,
        "Moviesx265" => 2090,
        "Audio" => 3000,
        "AudioMP3" => 3010,
        "AudioVideo" => 3020,
        "AudioAudiobook" => 3030,
        "AudioLossless" => 3040,
        "AudioOther" => 3050,
        "AudioForeign" => 3060,
        "PC" => 4000,
        "PC0day" => 4010,
        "PCISO" => 4020,
        "PCMac" => 4030,
        "PCMobileOther" => 4040,
        "PCGames" => 4050,
        "PCMobileiOS" => 4060,
        "PCMobileAndroid" => 4070,
        "TV" => 5000,
        "TVWEBDL" => 5010,
        "TVForeign" => 5020,
        "TVSD" => 5030,
        "TVHD" => 5040,
        "TVUHD" => 5045,
        "TVOther" => 5050,
        "TVSport" => 5060,
        "TVAnime" => 5070,
        "TVDocumentary" => 5080,
        "TVx265" => 5090,
        "XXX" => 6000,
        "XXXDVD" => 6010,
        "XXXWMV" => 6020,
        "XXXXviD" => 6030,
        "XXXx264" => 6040,
        "XXXUHD" => 6045,
        "XXXPack" => 6050,
        "XXXImageSet" => 6060,
        "XXXOther" => 6070,
        "XXXSD" => 6080,
        "XXXWEBDL" => 6090,
        "Books" => 7000,
        "BooksMags" => 7010,
        "BooksEBook" => 7020,
        "BooksComics" => 7030,
        "BooksTechnical" => 7040,
        "BooksOther" => 7050,
        "BooksForeign" => 7060,
        "Other" => 8000,
        "OtherMisc" => 8010,
        "OtherHashed" => 8020,
        other => panic!("no Newznab standard category {other}"),
    };
    // A parent as the standard tree has it, with its subcategories.
    categories::standard_tree()
        .into_iter()
        .find(|c| c.id == id)
        .or_else(|| categories::by_id(id))
        .unwrap_or_else(|| IndexerCategory::new(id, name))
}

/// `AddCategoryMapping` for a list of `(tracker id, standard name, text)`.
pub fn map_all(caps: &mut Capabilities, list: &[(&str, &str, &str)]) {
    for (tracker, name, desc) in list {
        let desc = (!desc.is_empty()).then_some(*desc);
        caps.categories.add_mapping(tracker, &std_cat(name), desc);
    }
}

/// The search parameters of a mode, as their names.
pub fn params(names: &[&str]) -> Vec<String> {
    names.iter().map(|s| s.to_string()).collect()
}

/// What the ports of the original's indexer tests share: an answer read
/// from `tests/fixtures/prowlarr/natives/unit`, parsed by the class and
/// kept as `FetchReleases` and `CleanupReleases` keep it.
#[cfg(test)]
pub(crate) mod testing {
    use super::*;

    pub fn unit_file(name: &str) -> Vec<u8> {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../tests/fixtures/prowlarr/natives/unit")
            .join(name);
        std::fs::read(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
    }

    /// An answer of 200 with that content type and body, to `url`.
    pub fn response(url: &str, content_type: &str, body: Vec<u8>) -> Response {
        let mut request = Request::new(super::super::cardigann::http::Method::Get, url);
        request.allow_auto_redirect = true;
        Response {
            request,
            status: 200,
            headers: vec![("Content-Type".into(), content_type.into())],
            cookies: Vec::new(),
            data: body,
            elapsed_ms: 0,
        }
    }

    /// The releases of the file as `Fetch` returns them, the indexer named
    /// after the class.
    pub fn fetch(site: &dyn Site, file: &str, content_type: &str, criteria: &Criteria) -> Vec<Release> {
        let caps = site.capabilities();
        let chain = site.requests(criteria, &caps);
        let url = chain.first().map(|r| r.url.clone()).unwrap_or_default();
        let answer = response(&url, content_type, unit_file(file));
        let mut side = Side::default();
        let releases = site.parse(&answer, &caps, &mut side).expect("the answer parses");
        let mut seen = std::collections::HashSet::new();
        let mut kept: Vec<Release> = releases
            .into_iter()
            .filter(|r| r.title.as_deref().is_some_and(|t| !t.trim().is_empty()))
            .filter(|r| criteria.interactive || (r.size.is_some() && !r.categories.is_empty()))
            .collect();
        let name = site.spec().implementation;
        for r in &mut kept {
            r.complete(0, name, site.spec().privacy, 25);
        }
        kept.retain(|r| seen.insert(r.guid.clone()));
        site.cleanup(kept, criteria)
    }
}
