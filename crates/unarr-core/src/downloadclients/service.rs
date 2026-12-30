//! The stored download clients as a service, after the originals'
//! `DownloadClientFactory`, `DownloadClientProvider` and
//! `DownloadClientStatusService`: which client takes a release, which are
//! healthy, and the back-off a failing one earns.

use crate::sync::Recover;
use std::collections::{HashMap, HashSet};
use std::fmt;
use std::sync::Mutex;

use chrono::{DateTime, Duration, Utc};

use super::{App, Client, ClientContext, DownloadClientDefinition, SONARR};
use crate::db::Db;
use crate::indexers::{status, IndexerDefinition};
use crate::model::{Protocol, ProviderKind};
use crate::store;
use crate::validation::{is_active, ValidationFailure};

const KIND: ProviderKind = ProviderKind::DownloadClient;

/// `DownloadClientUnavailableException`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DownloadClientUnavailable(pub String);

impl fmt::Display for DownloadClientUnavailable {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for DownloadClientUnavailable {}

pub struct DownloadClientService {
    db: Db,
    http: reqwest::Client,
    /// The twin of `http` that follows no redirect.
    no_redirect: reqwest::Client,
    /// The application the clients work for.
    app: App,
    /// `_lastUsedDownloadClient`: round-robin position per protocol.
    last_used: Mutex<HashMap<Protocol, i64>>,
}

impl DownloadClientService {
    /// Sonarr's service, on the process-wide HTTP client.
    pub fn new(db: Db) -> DownloadClientService {
        Self::with_client(db, crate::http::shared().clone(), SONARR)
    }

    /// A service for an application, on that personality's HTTP client.
    pub fn with_client(db: Db, http: reqwest::Client, app: App) -> DownloadClientService {
        DownloadClientService {
            db,
            http,
            no_redirect: crate::http::no_redirect().clone(),
            app,
            last_used: Mutex::new(HashMap::new()),
        }
    }

    /// Fetch torrent files through this client instead of the process-wide
    /// one: a personality's own, so that its proxy is the one they go
    /// through.
    pub fn with_no_redirect(mut self, client: reqwest::Client) -> DownloadClientService {
        self.no_redirect = client;
        self
    }

    pub fn app(&self) -> App {
        self.app
    }

    pub fn db(&self) -> &Db {
        &self.db
    }

    /// Every stored client this phase can drive, enabled or not.
    pub async fn definitions(&self) -> anyhow::Result<Vec<DownloadClientDefinition>> {
        Ok(self
            .db
            .call(|conn| store::providers::list_providers(conn, KIND))
            .await?
            .iter()
            .filter_map(|p| DownloadClientDefinition::from_provider(self.app, p))
            .collect())
    }

    /// `GetAvailableProviders`: the enabled ones with valid settings.
    pub async fn enabled(&self) -> anyhow::Result<Vec<DownloadClientDefinition>> {
        Ok(self
            .definitions()
            .await?
            .into_iter()
            .filter(|d| d.enable && is_active(self.app.name, KIND, d.id, &d.name, &d.settings.validate()))
            .collect())
    }

    /// `DownloadClientProvider.Get`: the client, when it is among the
    /// [`enabled`](Self::enabled) ones.
    pub async fn available(&self, id: i64) -> anyhow::Result<Option<DownloadClientDefinition>> {
        Ok(self.enabled().await?.into_iter().find(|d| d.id == id))
    }

    pub async fn find(&self, id: i64) -> anyhow::Result<Option<DownloadClientDefinition>> {
        Ok(self
            .db
            .call(move |conn| store::providers::get_provider(conn, KIND, id))
            .await?
            .as_ref()
            .and_then(|p| DownloadClientDefinition::from_provider(self.app, p)))
    }

    /// The context clients run with: the HTTP client, the remote path
    /// mappings and the history limit as configured.
    pub async fn context(&self, now: DateTime<Utc>) -> anyhow::Result<ClientContext> {
        let (mappings, limit, root_folders) = self
            .db
            .call(|conn| {
                let mappings = store::providers::list_remote_path_mappings(conn)?;
                let limit = store::config::config(conn, "DownloadClientHistoryLimit")?
                    .and_then(|v| v.trim().parse::<usize>().ok())
                    .unwrap_or(60);
                let roots = store::catalog::list_root_folders(conn)?
                    .into_iter()
                    .map(|r| r.path)
                    .collect();
                Ok((mappings, limit, roots))
            })
            .await?;
        Ok(ClientContext {
            http: self.http.clone(),
            no_redirect: self.no_redirect.clone(),
            mappings,
            history_limit: limit,
            root_folders,
            now,
        })
    }

    /// `GetBlockedProviders`: ids disabled by their back-off right now.
    pub async fn blocked(&self, now: DateTime<Utc>) -> HashSet<i64> {
        self.db
            .call(move |conn| store::provider_status::provider_statuses(conn, KIND))
            .await
            .map(|all| {
                all.into_iter()
                    .filter(|(_, s)| s.is_disabled(now))
                    .map(|(id, _)| id)
                    .collect()
            })
            .unwrap_or_default()
    }

    /// `DownloadHandlingEnabled`: the enabled clients, minus the blocked
    /// ones when `filter_blocked`.
    pub async fn download_handling_enabled(
        &self,
        filter_blocked: bool,
        now: DateTime<Utc>,
    ) -> anyhow::Result<Vec<DownloadClientDefinition>> {
        let enabled = self.enabled().await?;
        if !filter_blocked {
            return Ok(enabled);
        }
        let blocked = self.blocked(now).await;
        Ok(enabled.into_iter().filter(|d| !blocked.contains(&d.id)).collect())
    }

    /// `DownloadClientProvider.GetDownloadClient`: the client for a release
    /// of `protocol` from `indexer_id` (0 for none), honouring the indexer's
    /// pinned client, the series tags, the clients' priorities and a
    /// round-robin among equals. `None` when no client serves the protocol.
    pub async fn get_download_client(
        &self,
        protocol: Protocol,
        indexer_id: i64,
        filter_blocked: bool,
        tags: &[i64],
        now: DateTime<Utc>,
    ) -> anyhow::Result<Result<Option<DownloadClientDefinition>, DownloadClientUnavailable>> {
        let blocked = self.blocked(now).await;
        let mut available: Vec<DownloadClientDefinition> = self
            .enabled()
            .await?
            .into_iter()
            .filter(|d| d.protocol() == protocol)
            .collect();
        if available.is_empty() {
            return Ok(Ok(None));
        }
        // Clients with tags are picked only for series sharing one; untagged
        // clients take everything else.
        let matching: Vec<DownloadClientDefinition> = available
            .iter()
            .filter(|d| d.tags.iter().any(|t| tags.contains(t)))
            .cloned()
            .collect();
        available = if matching.is_empty() {
            available.into_iter().filter(|d| d.tags.is_empty()).collect()
        } else {
            matching
        };
        if available.is_empty() {
            let tagged = if self.app().name == "Radarr" {
                "movie"
            } else {
                "series"
            };
            return Ok(Err(DownloadClientUnavailable(format!(
                "No download client was found without tags or a matching {tagged} tag. Please check your settings."
            ))));
        }
        if indexer_id > 0 {
            let indexer = self
                .db
                .call(move |conn| store::providers::get_provider(conn, ProviderKind::Indexer, indexer_id))
                .await?
                .as_ref()
                .and_then(IndexerDefinition::from_provider);
            if let Some(indexer) = indexer.filter(|i| i.download_client_id > 0) {
                let Some(client) = available
                    .iter()
                    .find(|d| d.id == indexer.download_client_id)
                    .cloned()
                else {
                    return Ok(Err(DownloadClientUnavailable(format!(
                        "Indexer specified download client does not exist for {}",
                        indexer.name
                    ))));
                };
                if filter_blocked && blocked.contains(&client.id) {
                    return Ok(Err(DownloadClientUnavailable(format!(
                        "Indexer specified download client is not available due to recent failures for {}",
                        indexer.name
                    ))));
                }
                return Ok(Ok(Some(client)));
            }
        }
        if !blocked.is_empty() {
            let healthy: Vec<DownloadClientDefinition> = available
                .iter()
                .filter(|d| !blocked.contains(&d.id))
                .cloned()
                .collect();
            if !healthy.is_empty() {
                available = healthy;
            } else if filter_blocked {
                return Ok(Err(DownloadClientUnavailable(format!(
                    "All download clients for {} are not available",
                    protocol_name(protocol)
                ))));
            } else {
                tracing::trace!("all download clients are blocked, using any");
            }
        }
        // The lowest priority group first, by id within it.
        let best = available.iter().map(|d| d.priority).min().unwrap_or(1);
        let mut group: Vec<DownloadClientDefinition> =
            available.into_iter().filter(|d| d.priority == best).collect();
        group.sort_by_key(|d| d.id);
        let last = self
            .last_used
            .lock()
            .recover()
            .get(&protocol)
            .copied()
            .unwrap_or(0);
        let chosen = group
            .iter()
            .find(|d| d.id > last)
            .or_else(|| group.first())
            .cloned()
            .expect("a non-empty group");
        self.last_used.lock().recover().insert(protocol, chosen.id);
        Ok(Ok(Some(chosen)))
    }

    // --- status

    pub async fn record_success(&self, id: i64) {
        status::update(&self.db, KIND, id, status::record_success).await;
    }

    pub async fn record_failure(&self, id: i64, now: DateTime<Utc>) {
        let policy = status::Policy::download_client(Some(crate::time::process_start()));
        status::update(&self.db, KIND, id, move |s| {
            status::record_failure_with(s, now, Duration::zero(), true, &policy);
            true
        })
        .await;
    }

    /// `DownloadClientFactory.Test`: the connection test, recorded as a
    /// success or failure on a stored client. Any failure, a warning
    /// included, is a failure (`ValidationResult.IsValid`).
    pub async fn test(
        &self,
        definition: &DownloadClientDefinition,
        now: DateTime<Utc>,
    ) -> anyhow::Result<Vec<ValidationFailure>> {
        let context = self.context(now).await?;
        let client = Client::new(definition, &context);
        let failures = client.test().await;
        if definition.id > 0 {
            if !failures.is_empty() {
                self.record_failure(definition.id, now).await;
            } else {
                self.record_success(definition.id).await;
            }
        }
        Ok(failures)
    }
}

/// `DownloadProtocol.ToString()`.
fn protocol_name(protocol: Protocol) -> &'static str {
    match protocol {
        Protocol::Usenet => "Usenet",
        Protocol::Torrent => "Torrent",
        Protocol::Unknown => "Unknown",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Provider;
    use serde_json::json;

    /// `ProviderFactory.Active()`, in every application: a client whose
    /// settings are not valid takes no release and is not asked for its
    /// queue; the valid one next to it is.
    #[tokio::test]
    async fn a_client_with_invalid_settings_is_not_used() {
        use crate::Personality::*;
        for personality in [Sonarr, Radarr, Lidarr, Prowlarr] {
            let db = Db::open_in_memory_for(personality).unwrap();
            db.call(|conn| {
                // The invalid one comes first by priority.
                for (id, key) in [(1, ""), (2, "k")] {
                    store::providers::insert_provider(
                        conn,
                        &Provider {
                            kind: KIND,
                            id,
                            name: format!("Client {id}"),
                            implementation: "Sabnzbd".into(),
                            config_contract: "SabnzbdSettings".into(),
                            settings: json!({"host": "sab", "apiKey": key}),
                            tags: Vec::new(),
                            attributes: json!({"enable": true, "priority": id}),
                        },
                    )?;
                }
                Ok(())
            })
            .await
            .unwrap();
            let service =
                DownloadClientService::with_client(db, crate::http::shared().clone(), App::of(personality));
            let now = Utc::now();
            let handled = service.download_handling_enabled(true, now).await.unwrap();
            assert_eq!(handled.iter().map(|d| d.id).collect::<Vec<_>>(), [2]);
            for _ in 0..2 {
                let picked = service
                    .get_download_client(Protocol::Usenet, 0, true, &[], now)
                    .await;
                assert_eq!(picked.unwrap().unwrap().map(|d| d.id), Some(2), "{personality:?}");
            }
            assert!(service.available(1).await.unwrap().is_none());
            assert!(service.available(2).await.unwrap().is_some());
            assert_eq!(service.definitions().await.unwrap().len(), 2);
        }
    }
}
