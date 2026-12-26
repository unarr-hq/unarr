//! Port of Lidarr's `DownloadDecisionMaker` and
//! `DownloadDecisionPriorizationService`: every release parsed, mapped to
//! an artist and albums, run through the specifications, and the decisions
//! ranked best first within each artist.

use std::cmp::Ordering;
use std::collections::HashMap;
use std::sync::Arc;

use crate::sql::Connection;
use chrono::{DateTime, Utc};

use crate::decision::lookup::{Catalog, ProperDownloadTypes};
use crate::decision::ReleaseSource;
use crate::indexers::rss::ReleaseInfo;
use crate::model::{Protocol, ProviderKind};
use crate::music::decision::mapping::{get_albums, get_artist, match_date, year_of, SearchContext};
use crate::music::decision::specs::{Context, SPECIFICATIONS};
use crate::music::decision::{
    MusicDecision, MusicLookup, MusicRejection, MusicSearch, QueuedAlbum, RemoteAlbum,
};
use crate::music::parser::{parse_album_title, parse_quality, SearchCriteriaPattern};
use crate::store;

/// One protocol of Lidarr's delay profile (`DelayProfileProtocolItem`).
#[derive(Debug, Clone, PartialEq)]
pub struct ProtocolItem {
    pub protocol: Protocol,
    pub allowed: bool,
    pub delay: i64,
}

/// Lidarr's `DelayProfile`: its protocols in order of preference.
#[derive(Debug, Clone, PartialEq)]
pub struct MusicDelayProfile {
    pub tags: Vec<i64>,
    pub order: i64,
    pub items: Vec<ProtocolItem>,
    pub bypass_if_highest_quality: bool,
    pub bypass_if_above_custom_format_score: bool,
    pub minimum_custom_format_score: i64,
}

impl Default for MusicDelayProfile {
    fn default() -> Self {
        MusicDelayProfile {
            tags: Vec::new(),
            order: i64::MAX,
            items: vec![
                ProtocolItem {
                    protocol: Protocol::Usenet,
                    allowed: true,
                    delay: 0,
                },
                ProtocolItem {
                    protocol: Protocol::Torrent,
                    allowed: true,
                    delay: 0,
                },
            ],
            bypass_if_highest_quality: false,
            bypass_if_above_custom_format_score: false,
            minimum_custom_format_score: 0,
        }
    }
}

impl MusicDelayProfile {
    pub fn is_allowed(&self, p: Protocol) -> bool {
        self.items.iter().any(|i| i.protocol == p && i.allowed)
    }

    pub fn delay(&self, p: Protocol) -> i64 {
        self.items
            .iter()
            .find(|i| i.protocol == p)
            .map(|i| i.delay)
            .unwrap_or(0)
    }

    /// The first allowed protocol is the preferred one.
    pub fn is_preferred(&self, p: Protocol) -> bool {
        self.items
            .iter()
            .find(|i| i.allowed)
            .is_some_and(|i| i.protocol == p)
    }

    /// The position of a protocol among the items, -1 when it has none.
    pub fn index_of(&self, p: Protocol) -> i64 {
        self.items
            .iter()
            .position(|i| i.protocol == p)
            .map(|i| i as i64)
            .unwrap_or(-1)
    }
}

/// The delay profiles as Lidarr stores them (`items`, migration 078 on).
pub fn delay_profiles(conn: &Connection) -> anyhow::Result<Vec<MusicDelayProfile>> {
    let mut stmt = conn.prepare(
        "SELECT tags, sort_order, items, bypass_if_highest_quality, bypass_if_above_custom_format_score,
                minimum_custom_format_score FROM delay_profiles ORDER BY sort_order",
    )?;
    let rows = stmt.query_map([], |r| {
        Ok((
            r.get::<_, String>(0)?,
            r.get::<_, i64>(1)?,
            r.get::<_, String>(2)?,
            r.get::<_, bool>(3)?,
            r.get::<_, bool>(4)?,
            r.get::<_, i64>(5)?,
        ))
    })?;
    let mut out = Vec::new();
    for row in rows {
        let (tags, order, items, highest, above, minimum) = row?;
        let items: serde_json::Value = serde_json::from_str(&items).unwrap_or_default();
        out.push(MusicDelayProfile {
            tags: serde_json::from_str(&tags).unwrap_or_default(),
            order,
            items: items
                .as_array()
                .into_iter()
                .flatten()
                .map(|i| ProtocolItem {
                    protocol: crate::music::decision::parse_protocol(i["protocol"].as_str().unwrap_or("")),
                    allowed: i["allowed"].as_bool().unwrap_or(false),
                    delay: i["delay"].as_i64().unwrap_or(0),
                })
                .collect(),
            bypass_if_highest_quality: highest,
            bypass_if_above_custom_format_score: above,
            minimum_custom_format_score: minimum,
        });
    }
    Ok(out)
}

/// What the engine reads once per batch.
#[derive(Debug, Clone, Default)]
pub struct MusicCatalog {
    pub base: Catalog,
    pub delay_profiles: Vec<MusicDelayProfile>,
    /// `EarlyReleaseLimit` of the indexers that set one, by id.
    pub early_release_limits: HashMap<i64, i64>,
    pub auto_unmonitor_previously_downloaded_tracks: bool,
    pub queue: Vec<QueuedAlbum>,
}

impl MusicCatalog {
    pub fn load(conn: &Connection, now: DateTime<Utc>) -> anyhow::Result<MusicCatalog> {
        let early_release_limits = store::providers::list_providers(conn, ProviderKind::Indexer)?
            .iter()
            .filter_map(|p| p.settings["earlyReleaseLimit"].as_i64().map(|l| (p.id, l)))
            .collect();
        Ok(MusicCatalog {
            base: Catalog::load(conn, now)?,
            delay_profiles: delay_profiles(conn)?,
            early_release_limits,
            auto_unmonitor_previously_downloaded_tracks: store::config::config(
                conn,
                "AutoUnmonitorPreviouslyDownloadedTracks",
            )?
            .is_some_and(|v| v.eq_ignore_ascii_case("true")),
            queue: Vec::new(),
        })
    }

    pub fn with_queue(mut self, queue: Vec<QueuedAlbum>) -> MusicCatalog {
        self.queue = queue;
        self
    }

    /// `DelayProfileService.BestForTags`: the first by order whose tags
    /// meet the artist's, the default (no tags) otherwise.
    pub fn delay_profile_for(&self, tags: &[i64]) -> MusicDelayProfile {
        self.delay_profiles
            .iter()
            .find(|p| !p.tags.is_empty() && p.tags.iter().any(|t| tags.contains(t)))
            .or_else(|| self.delay_profiles.iter().find(|p| p.tags.is_empty()))
            .cloned()
            .unwrap_or_default()
    }
}

/// `GetReleaseSource`. Lidarr's push decides as RSS does and keeps its
/// source (`releaseSource` is `Rss` in the grab's history): `pushed` only
/// changes which specifications run.
fn release_source(_pushed: bool, search: Option<&MusicSearch>) -> ReleaseSource {
    match search {
        None => ReleaseSource::Rss,
        Some(s) if s.interactive => ReleaseSource::InteractiveSearch,
        Some(s) if s.user_invoked => ReleaseSource::UserInvokedSearch,
        Some(_) => ReleaseSource::Search,
    }
}

/// `ParsingService.Map(parsedAlbumInfo, searchCriteria)`.
fn map(
    lookup: &dyn MusicLookup,
    parsed: crate::music::parser::ParsedAlbumInfo,
    release: &ReleaseInfo,
    search: Option<&MusicSearch>,
    artists: &mut HashMap<i64, Arc<crate::music::store::Artist>>,
) -> anyhow::Result<RemoteAlbum> {
    let context = search.map(|s| SearchContext {
        artist: &s.artist,
        albums: &s.albums,
    });
    let mut remote = RemoteAlbum::new(release.clone());
    if let Some(artist) = get_artist(lookup, &parsed, context.as_ref())? {
        remote.albums = get_albums(lookup, &parsed, &artist, context.as_ref())?.into();
        let shared = artists
            .entry(artist.id)
            .or_insert_with(|| Arc::new(artist))
            .clone();
        remote.artist = Some(shared);
    }
    remote.parsed = Some(parsed);
    Ok(remote)
}

/// A search and the pattern its releases are parsed again with when they
/// do not parse, or do not map, by themselves; compiled at the first
/// such release, once for the batch.
struct Searched<'s> {
    search: &'s MusicSearch,
    pattern: std::cell::OnceCell<SearchCriteriaPattern>,
}

impl Searched<'_> {
    /// `ParseAlbumTitleWithSearchCriteria(title, artist, albums)`.
    fn parse(&self, title: &str) -> Option<crate::music::parser::ParsedAlbumInfo> {
        self.pattern
            .get_or_init(|| {
                let titles: Vec<String> = self.search.albums.iter().map(|a| a.album.title.clone()).collect();
                SearchCriteriaPattern::new(&self.search.artist.metadata.name, &titles)
            })
            .parse(title)
    }
}

/// `GetAlbumDecisions`: one decision per release that parses.
pub fn decide(
    catalog: &MusicCatalog,
    lookup: &dyn MusicLookup,
    releases: &[ReleaseInfo],
    search: Option<&MusicSearch>,
    pushed: bool,
) -> Vec<MusicDecision> {
    let mut artists = HashMap::new();
    let searched = search.map(|search| Searched {
        search,
        pattern: std::cell::OnceCell::new(),
    });
    let mut out = Vec::new();
    for release in releases {
        let decision = match decide_one(catalog, lookup, release, searched.as_ref(), &mut artists) {
            Ok(d) => d,
            Err(e) => {
                tracing::error!(title = %release.title, error = %format!("{e:#}"), "Couldn't process release.");
                Some(MusicDecision {
                    remote: RemoteAlbum::new(release.clone()),
                    rejections: vec![MusicRejection::permanent("Unexpected error processing release")],
                })
            }
        };
        if let Some(mut decision) = decision {
            decision.remote.release_source = release_source(pushed, search);
            out.push(decision);
        }
    }
    out
}

fn decide_one(
    catalog: &MusicCatalog,
    lookup: &dyn MusicLookup,
    release: &ReleaseInfo,
    searched: Option<&Searched>,
    artists: &mut HashMap<i64, Arc<crate::music::store::Artist>>,
) -> anyhow::Result<Option<MusicDecision>> {
    let search = searched.map(|s| s.search);
    let mut parsed = parse_album_title(&release.title);
    if parsed.is_none() {
        if let Some(s) = searched {
            parsed = s.parse(&release.title);
        }
    }
    let mut decision = None;
    if let Some(p) = parsed.clone().filter(|p| !p.artist_name.trim().is_empty()) {
        let mut remote = map(lookup, p, release, search, artists)?;
        // Parsed but mapped to nothing: read again with the search's names.
        let unmapped = remote.artist.is_none() || remote.albums.is_empty();
        if let Some(s) = searched.filter(|_| unmapped) {
            if let Some(again) = s
                .parse(&release.title)
                .filter(|p| !p.artist_name.trim().is_empty())
            {
                remote = map(lookup, again, release, search, artists)?;
            }
        }
        decision = Some(if remote.artist.is_none() {
            let rejection = MusicRejection::permanent("Unknown Artist");
            // The searched artist goes in, for a grab forced from the
            // interactive search.
            if let Some(s) = search {
                remote.artist = Some(s.artist.clone());
                remote.albums = s.albums.clone();
            }
            MusicDecision {
                remote,
                rejections: vec![rejection],
            }
        } else if remote.albums.is_empty() {
            if let Some(s) = search {
                remote.albums = s.albums.clone();
            }
            MusicDecision {
                remote,
                rejections: vec![MusicRejection::permanent(
                    "Unable to parse albums from release name",
                )],
            }
        } else {
            remote.download_allowed = true;
            evaluate(catalog, lookup, remote, search)?
        });
    }
    if search.is_some() {
        let parsed = parsed.unwrap_or_else(|| crate::music::parser::ParsedAlbumInfo {
            release_title: String::new(),
            album_title: String::new(),
            artist_name: String::new(),
            quality: parse_quality(&release.title, None, 0, 0),
            release_date: String::new(),
            release_year: None,
            year_confidence: Default::default(),
            discography: false,
            discography_start: 0,
            discography_end: 0,
            release_group: None,
            release_hash: String::new(),
            release_version: String::new(),
        });
        if parsed.artist_name.trim().is_empty() {
            let mut remote = RemoteAlbum::new(release.clone());
            remote.parsed = Some(parsed);
            decision = Some(MusicDecision {
                remote,
                rejections: vec![MusicRejection::permanent("Unable to parse release")],
            });
        }
    }
    Ok(decision)
}

/// `GetDecisionForReport`: the specifications group by group, stopping
/// at the first group that rejects.
fn evaluate(
    catalog: &MusicCatalog,
    lookup: &dyn MusicLookup,
    remote: RemoteAlbum,
    search: Option<&MusicSearch>,
) -> anyhow::Result<MusicDecision> {
    let artist = remote.artist.clone().expect("mapped");
    let Some(profile) = catalog.base.profile(artist.quality_profile_id).cloned() else {
        anyhow::bail!(
            "the artist's quality profile {} does not exist",
            artist.quality_profile_id
        );
    };
    let cx = Context {
        catalog,
        lookup,
        remote: &remote,
        search,
        profile: &profile,
    };
    let mut rejections = Vec::new();
    for priority in [0u8, 1] {
        for (p, spec) in SPECIFICATIONS {
            if *p != priority {
                continue;
            }
            match spec(&cx) {
                Ok(Some(r)) => rejections.push(r),
                Ok(None) => {}
                Err(e) => rejections.push(MusicRejection::permanent(format!("{e}"))),
            }
        }
        if !rejections.is_empty() {
            break;
        }
    }
    Ok(MusicDecision { remote, rejections })
}

/// `DownloadDecisionComparer.Compare`: greater is better.
fn compare(catalog: &MusicCatalog, x: &MusicDecision, y: &MusicDecision) -> Ordering {
    let (a, b) = (&x.remote, &y.remote);
    let profile_of = |r: &RemoteAlbum| {
        r.artist
            .as_ref()
            .and_then(|artist| catalog.base.profile(artist.quality_profile_id))
    };
    let quality_index = |r: &RemoteAlbum| {
        profile_of(r)
            .map(|p| crate::profile::index_of(p, r.quality().quality_id))
            .unwrap_or(0)
    };
    let quality = {
        let by_index = quality_index(a).cmp(&quality_index(b));
        if catalog.base.config.download_propers_and_repacks == ProperDownloadTypes::DoNotPrefer {
            by_index
        } else {
            let (qa, qb) = (a.quality(), b.quality());
            by_index
                .then(qa.real.cmp(&qb.real))
                .then(qa.version.cmp(&qb.version))
        }
    };
    let year_score = |r: &RemoteAlbum| -> f64 {
        let Some(year) = r.parsed.as_ref().and_then(|p| p.release_year) else {
            return 0.0;
        };
        if r.albums.is_empty() {
            return 0.0;
        }
        r.albums
            .iter()
            .map(|al| match_date(year_of(al.album.release_date.as_deref()), Some(year)).score_adjustment)
            .sum::<f64>()
            / r.albums.len() as f64
    };
    let protocol = |r: &RemoteAlbum| {
        let tags = r.artist.as_ref().map(|a| a.tags.clone()).unwrap_or_default();
        -catalog.delay_profile_for(&tags).index_of(r.release.protocol)
    };
    let log10_round = |n: Option<i64>| -> f64 {
        match n {
            Some(n) if n > 0 => (n as f64).log10().round(),
            _ => 0.0,
        }
    };
    let peers = || -> Ordering {
        if a.release.protocol != Protocol::Torrent || b.release.protocol != Protocol::Torrent {
            return Ordering::Equal;
        }
        log10_round(a.release.seeders)
            .partial_cmp(&log10_round(b.release.seeders))
            .unwrap_or(Ordering::Equal)
            .then(
                log10_round(a.release.peers)
                    .partial_cmp(&log10_round(b.release.peers))
                    .unwrap_or(Ordering::Equal),
            )
    };
    let album_count = || {
        let discography = |r: &RemoteAlbum| r.parsed.as_ref().is_some_and(|p| p.discography);
        discography(a)
            .cmp(&discography(b))
            .then(b.albums.len().cmp(&a.albums.len()))
    };
    let now = catalog.base.now;
    let age = |r: &RemoteAlbum| -> f64 {
        let hours = (now - r.release.publish_date).num_milliseconds() as f64 / 3_600_000.0;
        let days = (now - r.release.publish_date).num_days();
        if hours < 1.0 {
            1000.0
        } else if hours <= 24.0 {
            100.0
        } else if days <= 7 {
            10.0
        } else {
            -(days as f64).log10().round()
        }
    };
    let usenet_age = || {
        if a.release.protocol != Protocol::Usenet || b.release.protocol != Protocol::Usenet {
            return Ordering::Equal;
        }
        age(a).partial_cmp(&age(b)).unwrap_or(Ordering::Equal)
    };
    let size = |r: &RemoteAlbum| -> i64 {
        let level = crate::decision::megabytes(100);
        let round = |n: i64| n.div_euclid(level) * level;
        let preferred = catalog.base.definition(r.quality().quality_id).preferred_size;
        let duration: i64 = r.albums.iter().map(|al| al.max_duration()).sum::<i64>() / 1000;
        match preferred {
            Some(p) if duration > 0 => {
                let preferred_size = duration * (p * 128.0).round() as i64;
                -round(r.release.size - preferred_size).abs()
            }
            _ => round(r.release.size),
        }
    };
    quality
        .then(a.custom_format_score.cmp(&b.custom_format_score))
        .then(
            year_score(a)
                .partial_cmp(&year_score(b))
                .unwrap_or(Ordering::Equal),
        )
        .then(protocol(a).cmp(&protocol(b)))
        .then(b.release.indexer_priority.cmp(&a.release.indexer_priority))
        .then_with(|| {
            crate::decision::prioritize::compare_protocols_still_tied(a.release.protocol, b.release.protocol)
        })
        .then_with(peers)
        .then_with(album_count)
        .then_with(usenet_age)
        .then_with(|| size(a).cmp(&size(b)))
}

/// `PrioritizeDecisions`: the decisions that may be downloaded grouped by
/// artist, each group best first, then the others in their order.
pub fn prioritize(catalog: &MusicCatalog, decisions: Vec<MusicDecision>) -> Vec<MusicDecision> {
    crate::decision::prioritize::by_group(
        decisions,
        |d| {
            d.remote
                .download_allowed
                .then(|| d.remote.artist.as_ref().map(|a| a.id))
                .flatten()
        },
        |x, y| compare(catalog, x, y),
    )
}

/// Ported from Lidarr's `PrioritizeDownloadDecisionFixture`: the order of
/// `PrioritizeDecisions`, each test named as the original's.
#[cfg(test)]
mod prioritize_tests {
    use super::*;
    use crate::model::QualityDefinition;
    use crate::music::decision::specs::vectors::{album, catalog, model, profile, quality_id, remote, today};

    fn q(member: &str) -> i64 {
        quality_id(&serde_json::json!({ "member": member }))
    }

    /// `GivenAlbum`: an hour long.
    fn given_album(id: i64) -> crate::music::decision::LibraryAlbum {
        album(id, None, 3_600_000)
    }

    /// `GivenRemoteAlbum`: usenet, published now, allowed.
    fn given(albums: &[i64], quality: &str) -> RemoteAlbum {
        let mut r = remote(
            "Artist - Album",
            albums.iter().map(|id| given_album(*id)).collect(),
            model(q(quality), 1),
        );
        r.release.publish_date = today();
        r.release.protocol = Protocol::Usenet;
        r.release.indexer_priority = 25;
        r.parsed.as_mut().unwrap().release_year = None;
        r.download_allowed = true;
        r
    }

    fn base() -> MusicCatalog {
        let mut c = catalog();
        c.base.profiles = vec![profile(&[], q("FLAC"))];
        c
    }

    fn first(catalog: &MusicCatalog, remotes: Vec<RemoteAlbum>) -> RemoteAlbum {
        let decisions = remotes
            .into_iter()
            .map(|remote| MusicDecision {
                remote,
                rejections: Vec::new(),
            })
            .collect();
        prioritize(catalog, decisions).remove(0).remote
    }

    fn with_preferred_size(size: f64) -> MusicCatalog {
        let mut c = base();
        c.base.definitions = vec![QualityDefinition {
            id: 1,
            quality_id: q("MP3_256"),
            title: "MP3-256".into(),
            min_size: None,
            max_size: None,
            preferred_size: Some(size),
        }];
        c
    }

    fn sized(mb: i64) -> RemoteAlbum {
        let mut r = given(&[1], "MP3_256");
        r.release.size = mb * 1024 * 1024;
        r.release.publish_date = today() - chrono::Duration::days(1);
        r
    }

    #[test]
    fn should_put_higher_quality_before_lower() {
        let top = first(&base(), vec![given(&[1], "MP3_192"), given(&[1], "MP3_256")]);
        assert_eq!(top.quality().quality_id, q("MP3_256"));
    }

    #[test]
    fn should_order_by_closest_to_preferred_size_if_both_under() {
        let top = first(&with_preferred_size(1000.0), vec![sized(120), sized(400)]);
        assert_eq!(top.release.size, 400 * 1024 * 1024);
    }

    #[test]
    fn should_order_by_closest_to_preferred_size_if_preferred_is_in_between() {
        let top = first(
            &with_preferred_size(700.0),
            vec![sized(100), sized(200), sized(300), sized(500)],
        );
        assert_eq!(top.release.size, 300 * 1024 * 1024);
    }

    #[test]
    fn should_put_usenet_above_torrent_when_usenet_is_preferred() {
        let mut torrent = given(&[1], "MP3_256");
        torrent.release.protocol = Protocol::Torrent;
        let top = first(&base(), vec![torrent, given(&[1], "MP3_256")]);
        assert_eq!(top.release.protocol, Protocol::Usenet);
    }

    #[test]
    fn should_put_torrent_above_usenet_when_torrent_is_preferred() {
        let mut c = base();
        let mut profile = MusicDelayProfile::default();
        profile.items.reverse();
        c.delay_profiles = vec![profile];
        let mut torrent = given(&[1], "MP3_256");
        torrent.release.protocol = Protocol::Torrent;
        let top = first(&c, vec![torrent, given(&[1], "MP3_256")]);
        assert_eq!(top.release.protocol, Protocol::Torrent);
    }

    #[test]
    fn should_prefer_discography_pack_above_single_album() {
        let mut pack = given(&[1, 2], "FLAC");
        pack.parsed.as_mut().unwrap().discography = true;
        let top = first(&base(), vec![pack, given(&[1], "FLAC")]);
        assert!(top.parsed.unwrap().discography);
    }

    #[test]
    fn should_prefer_quality_over_discography_pack() {
        let mut pack = given(&[1, 2], "MP3_320");
        pack.parsed.as_mut().unwrap().discography = true;
        let top = first(&base(), vec![pack, given(&[1], "FLAC")]);
        assert!(!top.parsed.unwrap().discography);
    }

    #[test]
    fn should_prefer_single_album_over_multi_album() {
        let top = first(&base(), vec![given(&[1, 2], "MP3_256"), given(&[1], "MP3_256")]);
        assert_eq!(top.albums.len(), 1);
    }

    #[test]
    fn should_prefer_releases_with_more_seeders() {
        let torrent = |seeders| {
            let mut r = given(&[1], "MP3_256");
            r.release.protocol = Protocol::Torrent;
            r.release.seeders = Some(seeders);
            r
        };
        let top = first(&base(), vec![torrent(10), torrent(100)]);
        assert_eq!(top.release.seeders, Some(100));
    }

    #[test]
    fn sort_download_decisions_based_on_indexer_priority() {
        let with_priority = |p| {
            let mut r = given(&[1], "MP3_256");
            r.release.indexer_priority = p;
            r
        };
        let top = first(
            &base(),
            vec![with_priority(25), with_priority(10), with_priority(1)],
        );
        assert_eq!(top.release.indexer_priority, 1);
    }

    #[test]
    fn should_prefer_release_with_matching_year() {
        let dated = |year| {
            let mut r = given(&[], "FLAC");
            let mut a = given_album(1);
            a.album.release_date = Some("2020-06-15T00:00:00Z".into());
            r.albums = vec![a].into();
            r.parsed.as_mut().unwrap().release_year = Some(year);
            r
        };
        let top = first(&base(), vec![dated(2015), dated(2020)]);
        assert_eq!(top.parsed.unwrap().release_year, Some(2020));
    }

    #[test]
    fn should_prefer_quality_over_year_match() {
        let dated = |year, quality| {
            let mut r = given(&[], quality);
            let mut a = given_album(1);
            a.album.release_date = Some("2020-06-15T00:00:00Z".into());
            r.albums = vec![a].into();
            r.parsed.as_mut().unwrap().release_year = Some(year);
            r
        };
        let top = first(&base(), vec![dated(2015, "FLAC"), dated(2020, "MP3_256")]);
        assert_eq!(top.quality().quality_id, q("FLAC"));
    }
}
