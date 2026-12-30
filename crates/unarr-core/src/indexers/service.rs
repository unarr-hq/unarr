//! The indexers as a set: which ones take part in an RSS sync or a search,
//! fetching from all of them at once, and the failure bookkeeping around
//! each fetch (`IndexerFactory`, `FetchAndParseRssService`,
//! `ReleaseSearchService.Dispatch`, `HttpIndexerBase.FetchReleases`).

use chrono::{DateTime, Duration, Utc};
use serde_json::json;

use crate::db::Db;
use crate::indexers::client::{Fetch, IndexerClient, LastRssRelease};
use crate::indexers::request::SearchCriteria;
use crate::indexers::rss::ReleaseInfo;
use crate::indexers::{status, IndexerDefinition, IndexerError, IndexerKind};
use crate::model::ProviderKind;
use crate::store;
use crate::store::provider_status::ProviderStatus;

const KIND: ProviderKind = ProviderKind::Indexer;

/// Why indexers are being asked.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Purpose {
    Rss,
    AutomaticSearch,
    InteractiveSearch,
}

/// What one indexer is asked.
enum Query<'a> {
    Rss,
    Series(&'a SearchCriteria),
    Movie(&'a crate::movies::request::MovieSearchCriteria),
    Music(&'a crate::music::request::MusicSearchCriteria),
}

/// What a search dispatch found, and from how many indexers.
#[derive(Debug, Clone, Default)]
pub struct SearchResult {
    pub releases: Vec<ReleaseInfo>,
    pub indexers_searched: usize,
}

#[derive(Clone)]
pub struct IndexerService {
    db: Db,
    client: &'static IndexerClient,
}

/// The indexers' answers, fetched at once, put back in the indexers' order.
/// The originals concatenate them as they arrive, so two releases alike in
/// every sort key come out in the order the servers answered; here that
/// order is the configured one, and the same on every run.
async fn in_indexer_order(
    tasks: &mut tokio::task::JoinSet<(usize, Vec<ReleaseInfo>)>,
) -> anyhow::Result<Vec<ReleaseInfo>> {
    let mut answers = Vec::new();
    while let Some(result) = tasks.join_next().await {
        match result {
            Ok(answer) => answers.push(answer),
            // Reading one indexer's answer panicked: that indexer brings
            // nothing this time, as when it cannot be reached, and the
            // others' releases are still decided on. Failing the whole
            // sync would stop every grab for as long as the release that
            // cannot be read stays in that one feed.
            Err(e) if e.is_panic() => {
                tracing::error!(error = %e, "An indexer's answer could not be read; its releases are left out");
            }
            Err(e) => return Err(e.into()),
        }
    }
    answers.sort_by_key(|(position, _)| *position);
    Ok(answers.into_iter().flat_map(|(_, releases)| releases).collect())
}

impl IndexerService {
    pub fn new(db: Db) -> IndexerService {
        IndexerService {
            db,
            client: crate::indexers::client::shared(),
        }
    }

    pub fn with_client(db: Db, client: &'static IndexerClient) -> IndexerService {
        IndexerService { db, client }
    }

    /// Every stored indexer this phase can drive.
    pub async fn definitions(&self) -> anyhow::Result<Vec<IndexerDefinition>> {
        Ok(self
            .db
            .call(|conn| store::providers::list_providers(conn, KIND))
            .await?
            .iter()
            .filter_map(IndexerDefinition::from_provider)
            .collect())
    }

    /// `ProviderFactory.Active()` of an indexer that is on: its settings
    /// are valid.
    fn is_active(&self, d: &IndexerDefinition) -> bool {
        let failures = d.settings.validate(d.kind == IndexerKind::Torznab);
        crate::validation::is_active(
            self.client.personality().app_name(),
            KIND,
            d.id,
            &d.name,
            &failures,
        )
    }

    /// `GetAvailableProviders`: the indexers on for anything, with valid
    /// settings.
    pub async fn available(&self) -> anyhow::Result<Vec<IndexerDefinition>> {
        let mut all = self.definitions().await?;
        all.retain(|d| {
            (d.enable_rss || d.enable_automatic_search || d.enable_interactive_search) && self.is_active(d)
        });
        Ok(all)
    }

    /// `IndexerFactory.RssEnabled` / `AutomaticSearchEnabled` /
    /// `InteractiveSearchEnabled` with blocked indexers filtered out: the
    /// ones with valid settings to ask for `purpose` now.
    pub async fn enabled_for(
        &self,
        purpose: Purpose,
        now: DateTime<Utc>,
    ) -> anyhow::Result<Vec<IndexerDefinition>> {
        let definitions = self.definitions().await?;
        let statuses = self
            .db
            .call(|conn| store::provider_status::provider_statuses(conn, KIND))
            .await?;
        Ok(definitions
            .into_iter()
            .filter(|d| match purpose {
                Purpose::Rss => d.enable_rss,
                Purpose::AutomaticSearch => d.enable_automatic_search,
                Purpose::InteractiveSearch => d.enable_interactive_search,
            })
            .filter(|d| self.is_active(d))
            .filter(|d| {
                let blocked = statuses
                    .iter()
                    .find(|(id, _)| *id == d.id)
                    .filter(|(_, s)| s.is_disabled(now));
                if let Some((_, s)) = blocked {
                    tracing::debug!(
                        indexer = d.name,
                        till = %s.disabled_till.map(crate::time::format_utc).unwrap_or_default(),
                        "temporarily ignoring indexer due to recent failures"
                    );
                }
                blocked.is_none()
            })
            .collect())
    }

    /// `FetchAndParseRssService.Fetch`: the RSS feeds of every RSS-enabled
    /// indexer, fetched at once, newest first.
    pub async fn fetch_recent(&self, now: DateTime<Utc>) -> anyhow::Result<Vec<ReleaseInfo>> {
        let definitions = self.enabled_for(Purpose::Rss, now).await?;
        if definitions.is_empty() {
            tracing::warn!("no available indexers. check your configuration");
            return Ok(Vec::new());
        }
        tracing::debug!(count = definitions.len(), "available indexers for the RSS sync");
        let mut tasks = tokio::task::JoinSet::new();
        for (position, definition) in definitions.into_iter().enumerate() {
            let service = self.clone();
            tasks.spawn(async move { (position, service.fetch_one(&definition, None, now).await) });
        }
        let mut releases = in_indexer_order(&mut tasks).await?;
        // Sonarr lists the newest first; Radarr and Lidarr keep the feeds
        // one after the other, in the indexers' order.
        if !matches!(
            self.client.personality(),
            crate::Personality::Radarr | crate::Personality::Lidarr
        ) {
            releases.sort_by_key(|r| std::cmp::Reverse(r.publish_date));
        }
        tracing::debug!(count = releases.len(), "reports from the RSS sync");
        Ok(releases)
    }

    /// `ReleaseSearchService.Dispatch`: `criteria` sent to every indexer
    /// enabled for the search whose tags fit the series (an untagged indexer
    /// fits every series), the answers merged.
    pub async fn search(
        &self,
        criteria: &SearchCriteria,
        interactive: bool,
        series_tags: &[i64],
        now: DateTime<Utc>,
    ) -> anyhow::Result<SearchResult> {
        let purpose = if interactive {
            Purpose::InteractiveSearch
        } else {
            Purpose::AutomaticSearch
        };
        let definitions: Vec<IndexerDefinition> = self
            .enabled_for(purpose, now)
            .await?
            .into_iter()
            .filter(|d| super::tags_fit(&d.tags, series_tags))
            .collect();
        tracing::info!(count = definitions.len(), interactive, "searching indexers");
        let indexers_searched = definitions.len();
        let mut tasks = tokio::task::JoinSet::new();
        for (position, definition) in definitions.into_iter().enumerate() {
            let service = self.clone();
            let criteria = criteria.clone();
            tasks.spawn(async move {
                (
                    position,
                    service
                        .fetch_with(&definition, Query::Series(&criteria), interactive, now)
                        .await,
                )
            });
        }
        let releases = in_indexer_order(&mut tasks).await?;
        Ok(SearchResult {
            releases,
            indexers_searched,
        })
    }

    /// Radarr's `ReleaseSearchService.Dispatch`: a movie search sent to every
    /// indexer enabled for it whose tags fit the movie, the answers merged.
    pub async fn search_movie(
        &self,
        criteria: &crate::movies::request::MovieSearchCriteria,
        interactive: bool,
        movie_tags: &[i64],
        now: DateTime<Utc>,
    ) -> anyhow::Result<SearchResult> {
        let purpose = if interactive {
            Purpose::InteractiveSearch
        } else {
            Purpose::AutomaticSearch
        };
        let definitions: Vec<IndexerDefinition> = self
            .enabled_for(purpose, now)
            .await?
            .into_iter()
            .filter(|d| super::tags_fit(&d.tags, movie_tags))
            .collect();
        tracing::info!(count = definitions.len(), interactive, "searching indexers");
        let indexers_searched = definitions.len();
        let mut tasks = tokio::task::JoinSet::new();
        for (position, definition) in definitions.into_iter().enumerate() {
            let service = self.clone();
            let criteria = criteria.clone();
            tasks.spawn(async move {
                (
                    position,
                    service
                        .fetch_with(&definition, Query::Movie(&criteria), interactive, now)
                        .await,
                )
            });
        }
        let releases = in_indexer_order(&mut tasks).await?;
        Ok(SearchResult {
            releases,
            indexers_searched,
        })
    }

    /// Lidarr's `ReleaseSearchService.Dispatch`: an album or artist search
    /// sent to every indexer enabled for it whose tags fit the artist.
    pub async fn search_music(
        &self,
        criteria: &crate::music::request::MusicSearchCriteria,
        interactive: bool,
        artist_tags: &[i64],
        now: DateTime<Utc>,
    ) -> anyhow::Result<SearchResult> {
        let purpose = if interactive {
            Purpose::InteractiveSearch
        } else {
            Purpose::AutomaticSearch
        };
        let definitions: Vec<IndexerDefinition> = self
            .enabled_for(purpose, now)
            .await?
            .into_iter()
            .filter(|d| super::tags_fit(&d.tags, artist_tags))
            .collect();
        tracing::info!(count = definitions.len(), interactive, "searching indexers");
        let indexers_searched = definitions.len();
        let mut tasks = tokio::task::JoinSet::new();
        for (position, definition) in definitions.into_iter().enumerate() {
            let service = self.clone();
            let criteria = criteria.clone();
            tasks.spawn(async move {
                (
                    position,
                    service
                        .fetch_with(&definition, Query::Music(&criteria), interactive, now)
                        .await,
                )
            });
        }
        let releases = in_indexer_order(&mut tasks).await?;
        Ok(SearchResult {
            releases,
            indexers_searched,
        })
    }

    /// One indexer's RSS feed (`criteria` `None`) or search, with the status
    /// bookkeeping of `HttpIndexerBase.FetchReleases`: success steps the
    /// back-off down, a failure steps it up (a request limit by what the
    /// indexer asks for, an hour when it does not say), and the RSS sync
    /// remembers the newest release it saw.
    pub async fn fetch_one(
        &self,
        definition: &IndexerDefinition,
        criteria: Option<&SearchCriteria>,
        now: DateTime<Utc>,
    ) -> Vec<ReleaseInfo> {
        let query = match criteria {
            Some(criteria) => Query::Series(criteria),
            None => Query::Rss,
        };
        self.fetch_with(definition, query, false, now).await
    }

    /// One indexer's answer; an interactive search's requests say so
    /// ([`super::INTERACTIVE_HEADER`]).
    async fn fetch_with(
        &self,
        definition: &IndexerDefinition,
        query: Query<'_>,
        interactive: bool,
        now: DateTime<Utc>,
    ) -> Vec<ReleaseInfo> {
        let id = definition.id;
        let mut last = None;
        let rss = matches!(query, Query::Rss);
        let result = match query {
            Query::Series(criteria) => self.client.search(definition, criteria, interactive).await,
            Query::Movie(criteria) => self.client.search_movie(definition, criteria, interactive).await,
            Query::Music(criteria) => self.client.search_music(definition, criteria, interactive).await,
            Query::Rss => {
                last = self.last_rss_release(id).await;
                self.client.fetch_recent(definition, last.as_ref()).await
            }
        };
        let fetch = result.unwrap_or_else(|e| Fetch {
            failure: Some(e),
            ..Fetch::default()
        });
        let releases = fetch.releases;
        tracing::debug!(
            indexer = definition.name,
            count = releases.len(),
            "releases fetched"
        );
        match fetch.failure {
            None => {
                if let (false, Some(last), Some(oldest)) = (
                    fetch.fully_updated,
                    &last,
                    releases.iter().map(|r| r.publish_date).min(),
                ) {
                    tracing::warn!(
                        indexer = definition.name,
                        from = %crate::time::format_utc(last.publish_date),
                        to = %crate::time::format_utc(oldest),
                        "RSS sync didn't cover the period; a search may be required"
                    );
                }
                let newest = releases.iter().filter(|_| rss).max_by_key(|r| r.publish_date);
                self.record_success(id, newest).await;
            }
            Some(e) => {
                let minimum = match &e {
                    IndexerError::RequestLimit(_) => Duration::hours(1),
                    IndexerError::Http {
                        status: 429,
                        retry_after,
                        ..
                    } => retry_after.unwrap_or(Duration::hours(1)),
                    _ => Duration::zero(),
                };
                match &e {
                    IndexerError::ApiKey(_) => {
                        tracing::warn!(indexer = definition.name, "invalid API key for the indexer")
                    }
                    IndexerError::RequestLimit(_) | IndexerError::Http { status: 429, .. } => {
                        tracing::warn!(indexer = definition.name, "API request limit reached")
                    }
                    IndexerError::Http { status: 503, .. } => {
                        tracing::warn!(indexer = definition.name, "indexer unavailable")
                    }
                    _ => {
                        tracing::warn!(indexer = definition.name, error = %e.exception_message(), "indexer request failed")
                    }
                }
                self.record_failure(id, minimum, now).await;
            }
        }
        releases
    }

    /// `GetLastRssSyncReleaseInfo`.
    pub async fn last_rss_release(&self, id: i64) -> Option<LastRssRelease> {
        let status = self.status(id).await?;
        let json: serde_json::Value =
            serde_json::from_str(status.last_rss_sync_release_info.as_deref()?).ok()?;
        let publish_date = crate::time::parse_utc(json["publishDate"].as_str()?)?;
        Some(LastRssRelease {
            publish_date,
            download_url: json["downloadUrl"].as_str().map(str::to_string),
        })
    }

    async fn status(&self, id: i64) -> Option<ProviderStatus> {
        self.db
            .call(move |conn| store::provider_status::provider_status(conn, KIND, id))
            .await
            .ok()
    }

    /// `RecordSuccess`, with `UpdateRssSyncStatus` when the RSS sync saw
    /// something.
    pub async fn record_success(&self, id: i64, newest: Option<&ReleaseInfo>) {
        // The originals store the whole release; the fields the next sync
        // reads come first, under their JSON names.
        let newest = newest.map(|r| {
            json!({
                "guid": r.guid,
                "title": r.title,
                "publishDate": crate::time::format_utc(r.publish_date),
                "downloadUrl": r.download_url,
                "indexerId": r.indexer_id,
                "indexer": r.indexer,
                "size": r.size,
            })
            .to_string()
        });
        status::update(&self.db, KIND, id, move |status| {
            let changed = status::record_success(status);
            if newest.is_some() {
                status.last_rss_sync_release_info = newest;
                return true;
            }
            changed
        })
        .await;
    }

    /// `RecordFailure`, escalating; `minimum` is the back-off a request
    /// limit demands.
    pub async fn record_failure(&self, id: i64, minimum: Duration, now: DateTime<Utc>) {
        let policy = status::Policy::indexer(Some(crate::time::process_start()));
        status::update(&self.db, KIND, id, move |status| {
            status::record_failure_with(status, now, minimum, true, &policy);
            true
        })
        .await;
    }
}

#[cfg(test)]
mod tests {
    /// One indexer whose answer panics while it is read brings nothing;
    /// the others' releases come out, in the indexers' order.
    #[tokio::test]
    async fn an_indexer_whose_answer_panics_is_left_out() {
        crate::panics::install_hook();
        let release = |title: &str| super::ReleaseInfo {
            title: title.to_owned(),
            ..Default::default()
        };
        let mut tasks = tokio::task::JoinSet::new();
        let (second, first) = (release("second"), release("first"));
        tasks.spawn(async move { (2, vec![second]) });
        tasks.spawn(async {
            let nothing: Vec<super::ReleaseInfo> = Vec::new();
            (1, vec![nothing[0].clone()])
        });
        tasks.spawn(async move { (0, vec![first]) });
        let releases = super::in_indexer_order(&mut tasks).await.unwrap();
        let titles: Vec<&str> = releases.iter().map(|r| r.title.as_str()).collect();
        assert_eq!(titles, ["first", "second"]);
    }

    use super::*;
    use crate::indexers::settings::NewznabSettings;
    use crate::model::Provider;
    use chrono::TimeZone;

    fn indexer(id: i64, name: &str, port: u16, enable_rss: bool) -> Provider {
        Provider {
            kind: KIND,
            id,
            name: name.into(),
            implementation: "Newznab".into(),
            config_contract: "NewznabSettings".into(),
            settings: NewznabSettings {
                base_url: format!("http://127.0.0.1:{port}/newznab"),
                api_key: unarr_mock_key(),
                ..Default::default()
            }
            .to_value(),
            tags: vec![],
            attributes: json!({"enableRss": enable_rss, "enableAutomaticSearch": true, "enableInteractiveSearch": false, "priority": 25}),
        }
    }

    /// A request limit blocks for what the indexer asks, at least the first
    /// level's minute, and for an hour when it does not say.
    #[tokio::test]
    async fn a_request_limit_blocks_for_what_it_asks() {
        for (retry_after, minutes) in [(Some("6"), 1), (Some("240"), 5), (None, 60)] {
            let app = axum::Router::new().fallback(move || async move {
                let mut headers = axum::http::HeaderMap::new();
                if let Some(seconds) = retry_after {
                    headers.insert("retry-after", seconds.parse().unwrap());
                }
                (axum::http::StatusCode::TOO_MANY_REQUESTS, headers)
            });
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let port = listener.local_addr().unwrap().port();
            tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
            let db = Db::open_in_memory().unwrap();
            db.call(move |conn| store::providers::insert_provider(conn, &indexer(1, "A", port, true)))
                .await
                .unwrap();
            let service = IndexerService::new(db);
            let now = Utc.with_ymd_and_hms(2026, 11, 7, 12, 0, 0).unwrap();
            assert!(service.fetch_recent(now).await.unwrap().is_empty());
            assert_eq!(
                service.status(1).await.unwrap().disabled_till,
                Some(now + Duration::minutes(minutes)),
                "{retry_after:?}"
            );
        }
    }

    /// The releases an indexer gave before a request of it failed are kept,
    /// the earlier page and the earlier title, and the failure counts.
    #[tokio::test]
    async fn a_failed_request_keeps_the_releases_before_it() {
        const CAPS: &str = r#"<?xml version="1.0" encoding="UTF-8"?><caps><limits max="1" default="1"/><searching><search available="yes" supportedParams="q"/><tv-search available="yes" supportedParams="q,season,ep"/></searching><categories><category id="5000" name="TV"/></categories></caps>"#;
        const FEED: &str = r#"<?xml version="1.0" encoding="utf-8"?><rss version="2.0" xmlns:newznab="http://www.newznab.com/DTD/2010/feeds/attributes/"><channel><item><title>Doc.S02.1080p.WEB.x264-A</title><guid>1</guid><pubDate>Mon, 02 Mar 2026 17:40:06 +0000</pubDate><enclosure url="http://my.indexer.com/get/1.nzb" length="1000" type="application/x-nzb" /></item></channel></rss>"#;
        use std::time::Duration as StdDuration;
        for failing in ["offset=1&", "q=Second"] {
            let app = axum::Router::new().fallback(move |uri: axum::http::Uri| async move {
                use axum::response::IntoResponse;
                let query = format!("{}&", uri.query().unwrap_or(""));
                if query.contains("t=caps") {
                    return ([("content-type", "application/xml")], CAPS).into_response();
                }
                if query.contains(failing) {
                    return axum::http::StatusCode::INTERNAL_SERVER_ERROR.into_response();
                }
                // Past the first page of the first title, nothing.
                let feed = if query.contains("offset=0&") {
                    FEED.to_string()
                } else {
                    r#"<?xml version="1.0"?><rss version="2.0"><channel></channel></rss>"#.to_string()
                };
                ([("content-type", "application/rss+xml")], feed).into_response()
            });
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let port = listener.local_addr().unwrap().port();
            tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
            let db = Db::open_in_memory().unwrap();
            db.call(move |conn| store::providers::insert_provider(conn, &indexer(1, "A", port, true)))
                .await
                .unwrap();
            let client = IndexerClient::new(crate::http::build(StdDuration::from_secs(5)));
            client.set_rate_limit(StdDuration::ZERO);
            let service = IndexerService::with_client(db, Box::leak(Box::new(client)));
            let criteria = SearchCriteria {
                series: Default::default(),
                scene_titles: vec!["Doc".into(), "Second".into()],
                mode: crate::indexers::request::SearchMode::Default,
                kind: crate::indexers::request::SearchKind::Season { season: 2 },
            };
            let found = service.search(&criteria, false, &[], Utc::now()).await.unwrap();
            assert_eq!(found.releases.len(), 1, "{failing}");
            assert_eq!(service.status(1).await.unwrap().escalation_level, 1, "{failing}");
        }
    }

    fn unarr_mock_key() -> String {
        "0123456789abcdef0123456789abcdef".into()
    }

    /// `ProviderFactory.Active()`: an indexer whose settings are not valid
    /// is asked for nothing; the valid one next to it is.
    #[tokio::test]
    async fn an_indexer_with_invalid_settings_is_not_used() {
        for personality in [
            crate::Personality::Sonarr,
            crate::Personality::Radarr,
            crate::Personality::Lidarr,
        ] {
            let db = Db::open_in_memory_for(personality).unwrap();
            db.call(|conn| {
                for (id, name) in [(1, "Valid"), (2, "Invalid")] {
                    let mut p = indexer(id, name, 18989, true);
                    p.attributes["enableInteractiveSearch"] = json!(true);
                    if id == 2 {
                        p.settings["apiPath"] = json!("http://x.invalid/api");
                    }
                    store::providers::insert_provider(conn, &p)?;
                }
                Ok(())
            })
            .await
            .unwrap();
            let client = IndexerClient::for_personality(
                crate::http::build(std::time::Duration::from_secs(5)),
                personality,
            );
            let service = IndexerService::with_client(db, Box::leak(Box::new(client)));
            for purpose in [Purpose::Rss, Purpose::AutomaticSearch, Purpose::InteractiveSearch] {
                let used = service.enabled_for(purpose, Utc::now()).await.unwrap();
                assert_eq!(
                    used.iter().map(|d| d.id).collect::<Vec<_>>(),
                    [1],
                    "{personality:?}"
                );
            }
            assert_eq!(service.available().await.unwrap().len(), 1);
            // It is still there: its page, its tags, a grab of its release.
            assert_eq!(service.definitions().await.unwrap().len(), 2);
        }
    }

    #[test]
    fn blocked_indexers_sit_out() {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        rt.block_on(async {
            let db = Db::open_in_memory().unwrap();
            db.call(|conn| {
                store::providers::insert_provider(conn, &indexer(1, "A", 18989, true))?;
                store::providers::insert_provider(conn, &indexer(2, "B", 18989, true))?;
                store::providers::insert_provider(conn, &indexer(3, "C", 18989, false))?;
                Ok(())
            })
            .await
            .unwrap();
            let service = IndexerService::new(db.clone());
            let now = Utc.with_ymd_and_hms(2026, 11, 7, 12, 0, 0).unwrap();
            let names = |defs: Vec<IndexerDefinition>| defs.into_iter().map(|d| d.name).collect::<Vec<_>>();
            assert_eq!(
                names(service.enabled_for(Purpose::Rss, now).await.unwrap()),
                ["A", "B"]
            );
            assert_eq!(
                names(service.enabled_for(Purpose::AutomaticSearch, now).await.unwrap()),
                ["A", "B", "C"]
            );
            assert!(service
                .enabled_for(Purpose::InteractiveSearch, now)
                .await
                .unwrap()
                .is_empty());

            service.record_failure(2, Duration::zero(), Utc::now()).await;
            assert_eq!(
                names(service.enabled_for(Purpose::Rss, now).await.unwrap()),
                ["A"]
            );
            // The block lifts with time, and a success clears it.
            let later = Utc::now() + Duration::minutes(2);
            assert_eq!(
                names(service.enabled_for(Purpose::Rss, later).await.unwrap()),
                ["A", "B"]
            );
            service.record_success(2, None).await;
            assert_eq!(
                names(service.enabled_for(Purpose::Rss, now).await.unwrap()),
                ["A", "B"]
            );
            assert!(service.last_rss_release(2).await.is_none());

            // Deleting the provider drops its status.
            service.record_failure(2, Duration::hours(1), Utc::now()).await;
            let status = service.status(2).await.unwrap();
            assert_eq!(status.escalation_level, 5);
            db.call(|conn| store::providers::delete_provider(conn, KIND, 2))
                .await
                .unwrap();
            assert_eq!(service.status(2).await.unwrap(), ProviderStatus::default());
        });
    }
}
