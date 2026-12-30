//! Prowlarr's applications: Sonarr, Radarr and Lidarr fed with
//! Prowlarr's indexers through their own APIs, as the original's
//! `ApplicationService`, `Sonarr`, `Radarr`, `Lidarr` and their `V3`/`V1`
//! proxies do (milestone 5e).
//!
//! The three classes are one here: they differ by the API's route, the
//! search a remote indexer needs (TV, movie or music), the fields synced
//! and kept, Sonarr's anime categories, and the version their test asks.
//! An application is reached over HTTP, Unarr's own Sonarr and Radarr in
//! the same process included (decision 2), with Prowlarr's client (its
//! user agent, proxy and certificates).

use std::collections::HashMap;
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration as StdDuration, Instant};

use anyhow::Context;
use chrono::{DateTime, Duration, Utc};
use serde_json::{json, Map, Value};

use super::caps::Capabilities;
use super::release::Protocol;
use super::service::{IndexerEngine, NabIndexer, Service};
use crate::db::Db;
use crate::indexers::status::{self as status_rules, Policy};
use crate::model::{Provider, ProviderKind};
use crate::store;
use crate::store::prowlarr::{AppSyncProfile, IndexerMapping};
use crate::sync::Recover;
use crate::validation::ValidationFailure;

/// The remote indexer schema is kept a week (`_schemaCache`).
const SCHEMA_TTL: StdDuration = StdDuration::from_secs(7 * 24 * 3600);

/// `ApplicationBase.AppIndexerRegex`: the indexer id at the end of a
/// remote indexer's base URL.
fn indexer_id_of_url(url: &str) -> Option<i64> {
    static RE: std::sync::OnceLock<fancy_regex::Regex> = std::sync::OnceLock::new();
    let re = RE.get_or_init(|| {
        fancy_regex::Regex::new(r"(?i)/(?P<indexer>\d{1,3})(?:/(?:api)?/?)?$").expect("regex")
    });
    re.captures(url).ok()??.name("indexer")?.as_str().parse().ok()
}

/// The applications Unarr syncs: the three the maintainer runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AppKind {
    Sonarr,
    Radarr,
    Lidarr,
}

impl AppKind {
    pub fn from_implementation(name: &str) -> Option<AppKind> {
        match name {
            "Sonarr" => Some(AppKind::Sonarr),
            "Radarr" => Some(AppKind::Radarr),
            "Lidarr" => Some(AppKind::Lidarr),
            _ => None,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            AppKind::Sonarr => "Sonarr",
            AppKind::Radarr => "Radarr",
            AppKind::Lidarr => "Lidarr",
        }
    }

    fn api_route(self) -> &'static str {
        match self {
            AppKind::Lidarr => "/api/v1",
            _ => "/api/v3",
        }
    }

    /// `BuildXIndexer`'s `syncFields`, with those of a first sync.
    fn sync_fields(self, first: bool) -> Vec<&'static str> {
        let mut fields = match self {
            AppKind::Sonarr => vec![
                "baseUrl",
                "apiPath",
                "apiKey",
                "categories",
                "animeCategories",
                "animeStandardFormatSearch",
                "minimumSeeders",
                "seedCriteria.seedRatio",
                "seedCriteria.seedTime",
                "seedCriteria.seasonPackSeedTime",
                "rejectBlocklistedTorrentHashesWhileGrabbing",
            ],
            AppKind::Radarr => vec![
                "baseUrl",
                "apiPath",
                "apiKey",
                "categories",
                "minimumSeeders",
                "seedCriteria.seedRatio",
                "seedCriteria.seedTime",
                "rejectBlocklistedTorrentHashesWhileGrabbing",
            ],
            AppKind::Lidarr => vec![
                "baseUrl",
                "apiPath",
                "apiKey",
                "categories",
                "minimumSeeders",
                "seedCriteria.seedRatio",
                "seedCriteria.seedTime",
                "seedCriteria.discographySeedTime",
                "rejectBlocklistedTorrentHashesWhileGrabbing",
            ],
        };
        if first {
            fields.extend(match self {
                AppKind::Sonarr => &["additionalParameters"][..],
                AppKind::Radarr => &[
                    "multiLanguages",
                    "removeYear",
                    "requiredFlags",
                    "additionalParameters",
                ][..],
                AppKind::Lidarr => &["earlyReleaseLimit", "additionalParameters"][..],
            });
        }
        fields
    }

    /// The search a remote indexer needs, besides the basic one.
    fn search_available(self, caps: &Capabilities) -> bool {
        caps.search_available()
            || match self {
                AppKind::Sonarr => caps.tv_available(),
                AppKind::Radarr => caps.movie_available(),
                AppKind::Lidarr => caps.music_available(),
            }
    }
}

/// The fields of the application's resource Prowlarr serializes
/// (`SonarrField` and its twins, alike for the three).
const FIELD_KEYS: [&str; 6] = ["name", "value", "type", "advanced", "section", "hidden"];

/// `ApplicationSyncLevel`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SyncLevel {
    Disabled,
    AddOnly,
    FullSync,
}

impl SyncLevel {
    pub fn parse(value: &Value) -> SyncLevel {
        match value {
            Value::String(s) => match s.to_ascii_lowercase().as_str() {
                "addonly" => SyncLevel::AddOnly,
                "fullsync" => SyncLevel::FullSync,
                _ => SyncLevel::Disabled,
            },
            Value::Number(n) => match n.as_i64() {
                Some(1) => SyncLevel::AddOnly,
                Some(2) => SyncLevel::FullSync,
                _ => SyncLevel::Disabled,
            },
            _ => SyncLevel::Disabled,
        }
    }

    pub fn number(self) -> i64 {
        match self {
            SyncLevel::Disabled => 0,
            SyncLevel::AddOnly => 1,
            SyncLevel::FullSync => 2,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            SyncLevel::Disabled => "disabled",
            SyncLevel::AddOnly => "addOnly",
            SyncLevel::FullSync => "fullSync",
        }
    }

    /// `ApplicationDefinition.Enable`.
    pub fn enabled(self) -> bool {
        self != SyncLevel::Disabled
    }
}

/// `SonarrSettings`, `RadarrSettings`, `LidarrSettings`.
#[derive(Debug, Clone, PartialEq)]
pub struct AppSettings {
    pub prowlarr_url: String,
    pub base_url: String,
    pub api_key: String,
    pub auth_username: Option<String>,
    pub auth_password: Option<String>,
    pub sync_categories: Vec<i32>,
    pub anime_sync_categories: Vec<i32>,
    pub sync_anime_standard_format_search: bool,
    pub sync_reject_blocklisted: bool,
}

fn ints(v: &Value) -> Option<Vec<i32>> {
    v.as_array()
        .map(|a| a.iter().filter_map(|x| x.as_i64()).map(|x| x as i32).collect())
}

impl AppSettings {
    pub fn from_value(kind: AppKind, v: &Value) -> AppSettings {
        let text = |k: &str| v[k].as_str().map(str::to_string);
        let (base, cats, anime): (&str, &[i32], &[i32]) = match kind {
            AppKind::Sonarr => (
                "http://localhost:8989",
                &[5000, 5010, 5020, 5030, 5040, 5045, 5050, 5090],
                &[5070],
            ),
            AppKind::Radarr => (
                "http://localhost:7878",
                &[2000, 2010, 2020, 2030, 2040, 2045, 2050, 2060, 2070, 2080, 2090],
                &[],
            ),
            AppKind::Lidarr => (
                "http://localhost:8686",
                &[3000, 3010, 3030, 3040, 3050, 3060],
                &[],
            ),
        };
        AppSettings {
            prowlarr_url: text("prowlarrUrl").unwrap_or_else(|| "http://localhost:9696".into()),
            base_url: text("baseUrl").unwrap_or_else(|| base.into()),
            api_key: text("apiKey").unwrap_or_default(),
            auth_username: text("authUsername"),
            auth_password: text("authPassword"),
            sync_categories: ints(&v["syncCategories"]).unwrap_or_else(|| cats.to_vec()),
            anime_sync_categories: ints(&v["animeSyncCategories"]).unwrap_or_else(|| anime.to_vec()),
            sync_anime_standard_format_search: v["syncAnimeStandardFormatSearch"].as_bool().unwrap_or(true),
            sync_reject_blocklisted: v["syncRejectBlocklistedTorrentHashesWhileGrabbing"]
                .as_bool()
                .unwrap_or(false),
        }
    }

    /// The settings' validator: both URLs valid, an API key, and in
    /// Radarr's a category to sync.
    pub fn validate(&self, kind: AppKind) -> Vec<ValidationFailure> {
        let mut failures = Vec::new();
        for (property, url) in [("BaseUrl", &self.base_url), ("ProwlarrUrl", &self.prowlarr_url)] {
            failures.extend(crate::notifications::valid_url(property, url));
        }
        if self.api_key.trim().is_empty() {
            failures.push(ValidationFailure::setting_not_empty(
                "ApiKey",
                json!(self.api_key),
            ));
        }
        if kind == AppKind::Radarr && self.sync_categories.is_empty() {
            failures.push(ValidationFailure::setting_not_empty("SyncCategories", json!([])));
        }
        failures
    }
}

/// An application as the sync reads it.
#[derive(Debug, Clone)]
pub struct Application {
    pub id: i64,
    pub name: String,
    pub kind: AppKind,
    pub settings: AppSettings,
    pub sync_level: SyncLevel,
    pub tags: Vec<i64>,
}

impl Application {
    /// A stored application whose kind Unarr syncs; `None` for the others
    /// (Readarr, Whisparr...), which are kept and shown.
    pub fn from_provider(p: &Provider) -> Option<Application> {
        let kind = AppKind::from_implementation(&p.implementation)?;
        Some(Application {
            id: p.id,
            name: p.name.clone(),
            kind,
            settings: AppSettings::from_value(kind, &p.settings),
            sync_level: SyncLevel::parse(&p.attributes["syncLevel"]),
            tags: p.tags.clone(),
        })
    }

    /// `ApplicationFactory.Active`: a sync level, and valid settings.
    pub(crate) fn is_active(&self) -> bool {
        self.sync_level.enabled()
            && crate::validation::is_active(
                "Prowlarr",
                ProviderKind::Application,
                self.id,
                &self.name,
                &self.settings.validate(self.kind),
            )
    }
}

/// Why a mapping is removed from an application.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Stale {
    NoLongerDefined,
    NoLongerHandled,
}

/// The mappings the sync removes (`SyncIndexers`' last loop): an indexer
/// Prowlarr no longer has, or, at full sync, one it no longer hands that
/// application. Existence is read from every stored indexer, as
/// `IndexerFactory.All()` keeps one Unarr cannot run (a class the original
/// marks obsolete, a definition gone): such an indexer stays in the
/// application, unhandled.
fn stale_mappings(
    mappings: &[store::prowlarr::IndexerMapping],
    known: &[i64],
    indexers: &[SyncIndexer],
    full_sync: bool,
    handles: impl Fn(&SyncIndexer) -> bool,
) -> Vec<(i64, Stale)> {
    mappings
        .iter()
        .filter_map(|m| {
            if !known.contains(&m.indexer_id) {
                return Some((m.indexer_id, Stale::NoLongerDefined));
            }
            match indexers.iter().find(|i| i.id == m.indexer_id) {
                Some(i) if full_sync && !handles(i) => Some((m.indexer_id, Stale::NoLongerHandled)),
                _ => None,
            }
        })
        .collect()
}

/// An indexer as the sync reads it.
#[derive(Debug, Clone)]
pub struct SyncIndexer {
    pub id: i64,
    pub name: String,
    pub enable: bool,
    pub priority: i64,
    pub protocol: Protocol,
    pub tags: Vec<i64>,
    pub app_profile: AppSyncProfile,
    /// `TorrentBaseSettings`: the seeders asked, the ratio and times.
    pub torrent: Value,
    /// `indexer.Settings.Validate().IsValid`.
    pub settings_valid: bool,
    /// What runs it, for its capabilities.
    pub nab: Option<NabIndexer>,
    /// `IndexerDefinition.Capabilities`, the fallback.
    pub stored_caps: Value,
}

/// A failed request to an application, as the original's exceptions.
#[derive(Debug, Clone)]
pub enum AppError {
    /// `WebException`: no answer; `connect` for a name or connection
    /// failure (`RecordConnectionFailure`).
    Transport { connect: bool, message: String },
    /// `HttpException` (and `TooManyRequestsException` for a 429).
    Status {
        status: u16,
        method: String,
        url: String,
        body: String,
        retry_after: Option<Duration>,
    },
    /// `JsonReaderException`.
    Json(String),
    /// A Cardigann indexer whose definition cannot be read: the original
    /// fails on its missing capabilities (`NullReferenceException`).
    NoDefinition(String),
}

impl AppError {
    /// The exception's message.
    pub fn message(&self) -> String {
        match self {
            AppError::Transport { message, .. } => message.clone(),
            AppError::Status {
                status, method, url, ..
            } => format!(
                "HTTP request failed: [{status}:{}] [{method}] at [{}]",
                status_name(*status),
                crate::http::redact(url)
            ),
            AppError::Json(m) | AppError::NoDefinition(m) => m.clone(),
        }
    }

    fn status(&self) -> Option<u16> {
        match self {
            AppError::Status { status, .. } => Some(*status),
            _ => None,
        }
    }
}

/// .NET's `HttpStatusCode` names, for the exception messages.
pub(crate) fn status_name(status: u16) -> &'static str {
    match status {
        301 => "MovedPermanently",
        302 => "Redirect",
        303 => "RedirectMethod",
        307 => "RedirectKeepVerb",
        308 => "PermanentRedirect",
        400 => "BadRequest",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "NotFound",
        405 => "MethodNotAllowed",
        409 => "Conflict",
        429 => "TooManyRequests",
        500 => "InternalServerError",
        502 => "BadGateway",
        503 => "ServiceUnavailable",
        504 => "GatewayTimeout",
        _ => "Unknown",
    }
}

/// A successful answer (an error status is an `AppError`).
struct Answer {
    version: Option<String>,
    body: String,
}

/// An application's indexer schema and when it was read.
type CachedSchema = (Arc<Vec<Value>>, Instant);

/// The applications' sync.
pub struct Applications {
    db: Db,
    http: RwLock<reqwest::Client>,
    indexers: Arc<Service>,
    /// Prowlarr's API key, which every remote indexer carries.
    api_key: RwLock<String>,
    /// Where the tests' mock answers for the applications' hosts.
    upstream: RwLock<Option<String>>,
    schemas: Mutex<HashMap<(AppKind, String), CachedSchema>>,
    /// One sync at a time: the original's handlers run on a pool, where
    /// two at once could both add an indexer; here they wait their turn.
    turn: tokio::sync::Mutex<()>,
    /// The syncs an event started that have not ended (`HandleAsync`).
    running: std::sync::atomic::AtomicUsize,
    ended: tokio::sync::Notify,
}

impl Applications {
    pub fn new(db: Db, http: reqwest::Client, indexers: Arc<Service>, api_key: String) -> Applications {
        Applications {
            db,
            http: RwLock::new(http),
            indexers,
            api_key: RwLock::new(api_key),
            upstream: RwLock::new(None),
            schemas: Mutex::new(HashMap::new()),
            turn: tokio::sync::Mutex::new(()),
            running: std::sync::atomic::AtomicUsize::new(0),
            ended: tokio::sync::Notify::new(),
        }
    }

    /// Run an event's sync in the background, as the original's
    /// `HandleAsync`: the write that raised it answers first. A sync that
    /// stopped is logged.
    pub fn spawn<F>(self: &Arc<Self>, work: impl FnOnce(Arc<Self>) -> F + Send + 'static)
    where
        F: std::future::Future<Output = anyhow::Result<()>> + Send + 'static,
    {
        use std::sync::atomic::Ordering;
        self.running.fetch_add(1, Ordering::SeqCst);
        let this = self.clone();
        tokio::spawn(async move {
            let done = this.clone();
            if let Ok(Err(e)) = crate::panics::catch(work(this)).await {
                tracing::error!("The sync of the applications stopped: {e:#}");
            }
            done.running.fetch_sub(1, Ordering::SeqCst);
            done.ended.notify_waiters();
        });
    }

    /// Until no event's sync is running.
    pub async fn wait_idle(&self) {
        use std::sync::atomic::Ordering;
        loop {
            let ended = self.ended.notified();
            if self.running.load(Ordering::SeqCst) == 0 {
                return;
            }
            ended.await;
        }
    }

    /// Prowlarr's API key changed.
    pub fn set_api_key(&self, key: String) {
        *self.api_key.write().recover() = key;
    }

    /// The tests' mock answers for every application host
    /// (`http://<mock>/<host>:<port>/<path>`); the loopback is left alone.
    pub fn set_upstream(&self, base: Option<String>) {
        *self.upstream.write().recover() = base.map(|b| b.trim_end_matches('/').to_string());
    }

    fn target(&self, url: &str) -> String {
        let Some(base) = self.upstream.read().recover().clone() else {
            return url.to_string();
        };
        let Ok(parsed) = reqwest::Url::parse(url) else {
            return url.to_string();
        };
        let host = parsed.host_str().unwrap_or("");
        if host == "127.0.0.1" || host == "localhost" || host == "::1" || host.ends_with(".invalid") {
            return url.to_string();
        }
        let rest = url
            .strip_prefix("https://")
            .or_else(|| url.strip_prefix("http://"))
            .unwrap_or(url);
        let rest = match rest.split_once('/') {
            Some((authority, tail)) => format!("{}/{tail}", authority.split(':').next().unwrap_or(authority)),
            None => rest.split(':').next().unwrap_or(rest).to_string(),
        };
        format!("{base}/{rest}")
    }

    // --- requests

    /// `BuildRequest` and `Execute`: one request with the application's
    /// key, a status of 300 or more an error.
    async fn request(
        &self,
        app: &Application,
        method: reqwest::Method,
        resource: &str,
        query: &str,
        body: Option<&Value>,
    ) -> Result<Answer, AppError> {
        let base = app.settings.base_url.trim_end_matches('/');
        let url = format!("{base}{resource}{query}");
        let client = self.http.read().recover().clone();
        let mut request = client
            .request(method.clone(), self.target(&url))
            .header(reqwest::header::ACCEPT, "application/json")
            .header(reqwest::header::CONTENT_TYPE, "application/json")
            .header("X-Api-Key", &app.settings.api_key);
        let user = app.settings.auth_username.as_deref().unwrap_or("");
        let password = app.settings.auth_password.as_deref().unwrap_or("");
        if !user.trim().is_empty() || !password.trim().is_empty() {
            request = request.basic_auth(user, Some(password));
        }
        if let Some(body) = body {
            request = request.body(serde_json::to_string_pretty(body).unwrap_or_default());
        }
        let response = request.send().await.map_err(|e| AppError::Transport {
            connect: e.is_connect() || e.is_builder(),
            message: crate::indexers::IndexerError::from_reqwest(&e, &url).exception_message(),
        })?;
        let status = response.status().as_u16();
        let header = |name: &str| {
            response
                .headers()
                .get(name)
                .and_then(|v| v.to_str().ok())
                .map(str::to_string)
        };
        let version = header("X-Application-Version");
        let retry_after = crate::http::retry_after(response.headers(), Utc::now());
        let body = crate::http::read_text(response, crate::http::MAX_RESPONSE_BYTES)
            .await
            .map_err(|e| AppError::Transport {
                connect: false,
                message: e.to_string(),
            })?;
        if status >= 300 {
            return Err(AppError::Status {
                status,
                method: method.to_string(),
                url,
                body,
                retry_after,
            });
        }
        Ok(Answer { version, body })
    }

    async fn json(
        &self,
        app: &Application,
        method: reqwest::Method,
        resource: &str,
        query: &str,
        body: Option<&Value>,
    ) -> Result<Value, AppError> {
        let answer = self.request(app, method, resource, query, body).await?;
        serde_json::from_str(&answer.body).map_err(|e| AppError::Json(e.to_string()))
    }

    fn indexer_route(app: &Application) -> String {
        format!("{}/indexer", app.kind.api_route())
    }

    async fn remote_indexers(&self, app: &Application) -> Result<Vec<Value>, AppError> {
        let v = self
            .json(app, reqwest::Method::GET, &Self::indexer_route(app), "", None)
            .await?;
        Ok(v.as_array().cloned().unwrap_or_default())
    }

    /// `GetIndexer`: `None` on a 404.
    async fn remote_indexer(&self, app: &Application, id: i64) -> Result<Option<Value>, AppError> {
        let route = format!("{}/{id}", Self::indexer_route(app));
        match self.json(app, reqwest::Method::GET, &route, "", None).await {
            Ok(v) => Ok(Some(v)),
            Err(AppError::Status { status: 404, .. }) => Ok(None),
            Err(e) => Err(e),
        }
    }

    async fn schema(&self, app: &Application) -> Result<Arc<Vec<Value>>, AppError> {
        let key = (app.kind, app.settings.base_url.clone());
        if let Some((schema, at)) = self.schemas.lock().recover().get(&key) {
            if at.elapsed() < SCHEMA_TTL {
                return Ok(schema.clone());
            }
        }
        let route = format!("{}/schema", Self::indexer_route(app));
        let v = self.json(app, reqwest::Method::GET, &route, "", None).await?;
        let schema = Arc::new(v.as_array().cloned().unwrap_or_default());
        self.schemas
            .lock()
            .recover()
            .insert(key, (schema.clone(), Instant::now()));
        Ok(schema)
    }

    /// `AddIndexer` and `UpdateIndexer` of the proxy: a 400 is sent again
    /// with `forceSave=true`.
    async fn save_remote(&self, app: &Application, indexer: &Value, update: bool) -> Result<Value, AppError> {
        let (method, route) = if update {
            (
                reqwest::Method::PUT,
                format!(
                    "{}/{}",
                    Self::indexer_route(app),
                    indexer["id"].as_i64().unwrap_or(0)
                ),
            )
        } else {
            (reqwest::Method::POST, Self::indexer_route(app))
        };
        match self.json(app, method.clone(), &route, "", Some(indexer)).await {
            Err(AppError::Status { status: 400, .. }) => {
                tracing::debug!(
                    "Retrying to {} indexer forcefully",
                    if update { "update" } else { "add" }
                );
                self.json(app, method, &route, "?forceSave=true", Some(indexer))
                    .await
                    .inspect_err(log_indexer_error)
            }
            other => other.inspect_err(log_indexer_error),
        }
    }

    async fn delete_remote(&self, app: &Application, id: i64) -> Result<(), AppError> {
        let route = format!("{}/{id}", Self::indexer_route(app));
        self.request(app, reqwest::Method::DELETE, &route, "", None)
            .await
            .map(|_| ())
    }

    // --- the indexers

    /// `GetIndexerCapabilities`: the indexer's own, else those stored.
    async fn capabilities(&self, indexer: &SyncIndexer) -> Result<Arc<Capabilities>, AppError> {
        if let Some(nab) = &indexer.nab {
            match self.indexers.capabilities(nab).await {
                Ok(caps) => return Ok(caps),
                Err(_) if matches!(nab.engine, IndexerEngine::Cardigann { .. }) => {
                    return Err(AppError::NoDefinition(format!(
                        "The definition of indexer {} [{}] cannot be read, it is left as it is",
                        indexer.name, indexer.id
                    )))
                }
                Err(_) => {}
            }
        }
        Ok(Arc::new(Capabilities::from_stored(&indexer.stored_caps)))
    }

    /// `BuildXIndexer`: the remote indexer for one of Prowlarr's, from the
    /// application's schema.
    fn build(
        &self,
        app: &Application,
        schema: &[Value],
        indexer: &SyncIndexer,
        caps: &Capabilities,
        id: i64,
    ) -> Result<Value, AppError> {
        let implementation = if indexer.protocol == Protocol::Usenet {
            "Newznab"
        } else {
            "Torznab"
        };
        let template = schema
            .iter()
            .find(|s| s["implementation"] == implementation)
            .ok_or_else(|| AppError::Json("Sequence contains no matching element".into()))?;
        let wanted = app.kind.sync_fields(id == 0);
        let mut fields: Vec<Map<String, Value>> = template["fields"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|f| f["name"].as_str().is_some_and(|n| wanted.contains(&n)))
            .map(field_of)
            .collect();
        let s = &app.settings;
        let set = |fields: &mut Vec<Map<String, Value>>, name: &str, value: Value| {
            if let Some(f) = fields.iter_mut().find(|f| f["name"] == name) {
                if value.is_null() {
                    f.remove("value");
                } else {
                    f.insert("value".into(), value);
                }
            }
        };
        let api_key = self.api_key.read().recover().clone();
        set(
            &mut fields,
            "baseUrl",
            json!(format!(
                "{}/{}/",
                s.prowlarr_url.trim_end_matches('/'),
                indexer.id
            )),
        );
        set(&mut fields, "apiPath", json!("/api"));
        set(&mut fields, "apiKey", json!(api_key));
        set(
            &mut fields,
            "categories",
            json!(caps.categories.supported(&s.sync_categories)),
        );
        if app.kind == AppKind::Sonarr {
            set(
                &mut fields,
                "animeCategories",
                json!(caps.categories.supported(&s.anime_sync_categories)),
            );
            set(
                &mut fields,
                "animeStandardFormatSearch",
                json!(s.sync_anime_standard_format_search),
            );
        }
        if indexer.protocol == Protocol::Torrent {
            let t = &indexer.torrent;
            let seeders = t["appMinimumSeeders"]
                .as_i64()
                .unwrap_or(indexer.app_profile.minimum_seeders);
            set(&mut fields, "minimumSeeders", json!(seeders));
            set(&mut fields, "seedCriteria.seedRatio", t["seedRatio"].clone());
            set(&mut fields, "seedCriteria.seedTime", t["seedTime"].clone());
            let pack = if t["packSeedTime"].is_null() {
                t["seedTime"].clone()
            } else {
                t["packSeedTime"].clone()
            };
            match app.kind {
                AppKind::Sonarr => set(&mut fields, "seedCriteria.seasonPackSeedTime", pack),
                AppKind::Lidarr => set(&mut fields, "seedCriteria.discographySeedTime", pack),
                AppKind::Radarr => {}
            }
            set(
                &mut fields,
                "rejectBlocklistedTorrentHashesWhileGrabbing",
                json!(s.sync_reject_blocklisted),
            );
        }
        let profile = &indexer.app_profile;
        let mut out = Map::new();
        out.insert("id".into(), json!(id));
        out.insert("enableRss".into(), json!(indexer.enable && profile.enable_rss));
        out.insert(
            "enableAutomaticSearch".into(),
            json!(indexer.enable && profile.enable_automatic_search),
        );
        out.insert(
            "enableInteractiveSearch".into(),
            json!(indexer.enable && profile.enable_interactive_search),
        );
        out.insert("priority".into(), json!(indexer.priority));
        out.insert("name".into(), json!(format!("{} (Prowlarr)", indexer.name)));
        out.insert("implementation".into(), json!(implementation));
        out.insert("configContract".into(), template["configContract"].clone());
        out.insert("tags".into(), json!([]));
        out.insert(
            "fields".into(),
            Value::Array(fields.into_iter().map(Value::Object).collect()),
        );
        Ok(Value::Object(out))
    }

    /// The categories the indexer serves of those the application syncs.
    fn syncable(app: &Application, caps: &Capabilities) -> bool {
        app.kind.search_available(caps)
            && (!caps
                .categories
                .supported(&app.settings.sync_categories)
                .is_empty()
                || (app.kind == AppKind::Sonarr
                    && !caps
                        .categories
                        .supported(&app.settings.anime_sync_categories)
                        .is_empty()))
    }

    /// `AddIndexer`.
    async fn add_indexer(&self, app: &Application, indexer: &SyncIndexer) -> Result<(), AppError> {
        let caps = self.capabilities(indexer).await?;
        if !app.kind.search_available(&caps) {
            tracing::debug!(
                "Skipping add for indexer {} [{}] due to missing search support by the indexer",
                indexer.name,
                indexer.id
            );
            return Ok(());
        }
        if !Self::syncable(app, &caps) {
            tracing::debug!(
                "Skipping add for indexer {} [{}] due to no app Sync Categories supported by the indexer",
                indexer.name,
                indexer.id
            );
            return Ok(());
        }
        tracing::trace!("Adding indexer {} [{}]", indexer.name, indexer.id);
        let schema = self.schema(app).await?;
        let body = self.build(app, &schema, indexer, &caps, 0)?;
        let remote = self.save_remote(app, &body, false).await?;
        self.insert_mapping(app.id, indexer.id, remote["id"].as_i64().unwrap_or(0), None)
            .await;
        Ok(())
    }

    /// `RemoveIndexer`: the remote one deleted, then the mapping.
    async fn remove_indexer(
        &self,
        app: &Application,
        indexer_id: i64,
        now: DateTime<Utc>,
    ) -> anyhow::Result<()> {
        if let Some(m) = self.mapping(app.id, indexer_id).await? {
            let removed = self.delete_remote(app, m.remote_indexer_id).await;
            if self.record(app, removed, now).await.is_some() {
                self.delete_mapping(m.id).await;
            }
        }
        Ok(())
    }

    /// `UpdateIndexer`.
    async fn update_indexer(
        &self,
        app: &Application,
        indexer: &SyncIndexer,
        mapping: IndexerMapping,
        force: bool,
    ) -> Result<(), AppError> {
        tracing::debug!("Updating indexer {} [{}]", indexer.name, indexer.id);
        let caps = self.capabilities(indexer).await;
        let schema = self.schema(app).await?;
        let caps = caps?;
        let mut local = self.build(app, &schema, indexer, &caps, mapping.remote_indexer_id)?;
        match self.remote_indexer(app, mapping.remote_indexer_id).await? {
            Some(remote) => {
                tracing::debug!(
                    "Remote indexer {} [{}] found",
                    remote["name"].as_str().unwrap_or(""),
                    remote["id"]
                );
                if !equals(app.kind, &local, &remote) || force {
                    tracing::debug!("Syncing remote indexer with current settings");
                    if Self::syncable(app, &caps) {
                        retain_remote(app.kind, &mut local, &remote);
                        self.save_remote(app, &local, true).await?;
                    } else if caps.categories.tree().is_empty() {
                        // Not what the original does, which removes it.
                        tracing::warn!(
                            "The categories of indexer {} [{}] cannot be read, it is left as it is in {}",
                            indexer.name,
                            indexer.id,
                            app.name
                        );
                    } else {
                        self.delete_remote(app, remote["id"].as_i64().unwrap_or(0))
                            .await?;
                        self.delete_mapping(mapping.id).await;
                    }
                }
            }
            None => {
                self.delete_mapping(mapping.id).await;
                if Self::syncable(app, &caps) {
                    tracing::debug!(
                        "Remote indexer not found, re-adding {} [{}] to {}",
                        indexer.name,
                        indexer.id,
                        app.kind.name()
                    );
                    local["id"] = json!(0);
                    let remote = self.save_remote(app, &local, false).await?;
                    self.insert_mapping(app.id, indexer.id, remote["id"].as_i64().unwrap_or(0), None)
                        .await;
                } else {
                    tracing::debug!(
                        "Remote indexer not found for {} [{}], skipping re-add to {} due to indexer capabilities",
                        indexer.name,
                        indexer.id,
                        app.kind.name()
                    );
                }
            }
        }
        Ok(())
    }

    /// `GetIndexerMappings`: the application's Newznab and Torznab
    /// indexers that point at this Prowlarr, by their URL or its key.
    async fn remote_mappings(&self, app: &Application) -> Result<Vec<IndexerMapping>, AppError> {
        let api_key = self.api_key.read().recover().clone();
        let prowlarr = app.settings.prowlarr_url.trim_end_matches('/').to_string();
        let mut out = Vec::new();
        for remote in self.remote_indexers(app).await? {
            if !matches!(remote["implementation"].as_str(), Some("Newznab" | "Torznab")) {
                continue;
            }
            let field = |name: &str| {
                remote["fields"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .find(|f| f["name"] == name)
                    .and_then(|f| f["value"].as_str())
                    .map(str::to_string)
            };
            let base_url = field("baseUrl").unwrap_or_default();
            if !base_url.starts_with(&prowlarr) && field("apiKey").as_deref() != Some(api_key.as_str()) {
                continue;
            }
            if let Some(indexer_id) = indexer_id_of_url(&base_url) {
                out.push(IndexerMapping {
                    id: 0,
                    indexer_id,
                    app_id: app.id,
                    remote_indexer_id: remote["id"].as_i64().unwrap_or(0),
                    remote_indexer_name: None,
                });
            }
        }
        Ok(out)
    }

    /// `Test`: an indexer of every category sent to the application's
    /// test, its version checked.
    pub async fn test(&self, app: &Application) -> Vec<ValidationFailure> {
        let mut caps = Capabilities::default();
        for cat in super::categories::all() {
            caps.categories.add_mapping("1", &cat, None);
        }
        let indexer = SyncIndexer {
            id: 0,
            name: "Test".into(),
            enable: false,
            priority: 25,
            protocol: Protocol::Usenet,
            tags: Vec::new(),
            app_profile: AppSyncProfile {
                id: 0,
                name: String::new(),
                enable_rss: false,
                enable_interactive_search: false,
                enable_automatic_search: false,
                minimum_seeders: 0,
            },
            torrent: Value::Null,
            settings_valid: true,
            nab: None,
            stored_caps: Value::Null,
        };
        let name = app.kind.name();
        let outcome = async {
            let schema = self.schema(app).await?;
            let body = self.build(app, &schema, &indexer, &caps, 0)?;
            let route = format!("{}/test", Self::indexer_route(app));
            let answer = self
                .request(app, reqwest::Method::POST, &route, "", Some(&body))
                .await?;
            Ok::<_, AppError>(answer.version)
        }
        .await;
        match outcome {
            Ok(version) => version_failure(app.kind, version.as_deref())
                .into_iter()
                .collect(),
            Err(e) => {
                tracing::warn!("Unable to complete application test: {}", e.message());
                vec![test_failure(name, &e)]
            }
        }
    }

    // --- the mapping table

    /// The application's mappings. A failed read is an error, never an empty
    /// list: the sync adds again what is not in it.
    async fn mappings(&self, app_id: i64) -> anyhow::Result<Vec<IndexerMapping>> {
        self.db
            .call(move |c| store::prowlarr::indexer_mappings_of_app(c, app_id))
            .await
            .context("the applications' indexers cannot be read")
    }

    async fn mapping(&self, app_id: i64, indexer_id: i64) -> anyhow::Result<Option<IndexerMapping>> {
        let mappings = self.mappings(app_id).await?;
        Ok(mappings.into_iter().find(|m| m.indexer_id == indexer_id))
    }

    async fn insert_mapping(&self, app_id: i64, indexer_id: i64, remote: i64, name: Option<String>) {
        let _ = self
            .db
            .call(move |c| {
                store::prowlarr::add_indexer_mapping(c, app_id, indexer_id, remote, name.as_deref())
            })
            .await;
    }

    async fn delete_mapping(&self, id: i64) {
        let _ = self
            .db
            .call(move |c| store::prowlarr::delete_indexer_mapping(c, id))
            .await;
    }

    // --- status

    /// `ExecuteAction`: the outcome recorded in the application's status.
    async fn record<T>(
        &self,
        app: &Application,
        result: Result<T, AppError>,
        now: DateTime<Utc>,
    ) -> Option<T> {
        match result {
            Ok(v) => {
                status_rules::update(
                    &self.db,
                    ProviderKind::Application,
                    app.id,
                    status_rules::record_success,
                )
                .await;
                Some(v)
            }
            Err(e) => {
                let (minimum, escalate) = match &e {
                    AppError::Transport { connect: true, .. } => (Duration::zero(), false),
                    AppError::Status {
                        status: 429,
                        retry_after,
                        ..
                    } => (retry_after.unwrap_or(Duration::hours(1)), true),
                    _ => (Duration::zero(), true),
                };
                if e.status() == Some(429) {
                    tracing::warn!("API Request Limit reached for {}", app.kind.name());
                } else {
                    tracing::warn!("{} {}", app.kind.name(), e.message());
                }
                let policy = Policy::download_client(Some(crate::time::process_start()));
                status_rules::update(&self.db, ProviderKind::Application, app.id, move |s| {
                    status_rules::record_failure_with(s, now, minimum, escalate, &policy);
                    true
                })
                .await;
                None
            }
        }
    }

    /// `_providerFactory.Test`'s status: a passed test of a saved
    /// application is a success, a failed one a failure.
    pub async fn record_test(&self, id: i64, passed: bool, now: DateTime<Utc>) {
        if id == 0 {
            return;
        }
        if passed {
            status_rules::update(
                &self.db,
                ProviderKind::Application,
                id,
                status_rules::record_success,
            )
            .await;
        } else {
            let policy = Policy::download_client(Some(crate::time::process_start()));
            status_rules::update(&self.db, ProviderKind::Application, id, move |s| {
                status_rules::record_failure_with(s, now, Duration::zero(), true, &policy);
                true
            })
            .await;
        }
    }

    // --- what is synced

    /// The stored applications Unarr syncs.
    pub async fn applications(&self) -> anyhow::Result<Vec<Application>> {
        Ok(self
            .db
            .call(|c| store::providers::list_providers(c, ProviderKind::Application))
            .await
            .context("the applications cannot be read")?
            .iter()
            .filter_map(Application::from_provider)
            .collect())
    }

    /// `SyncEnabled`: those with a sync level and valid settings, not in
    /// their back-off.
    async fn sync_enabled(&self, now: DateTime<Utc>) -> anyhow::Result<Vec<Application>> {
        let statuses: HashMap<i64, store::provider_status::ProviderStatus> = self
            .db
            .call(|c| store::provider_status::provider_statuses(c, ProviderKind::Application))
            .await
            .unwrap_or_default()
            .into_iter()
            .collect();
        Ok(self
            .applications()
            .await?
            .into_iter()
            .filter(Application::is_active)
            .filter(|a| {
                let blocked = statuses.get(&a.id).is_some_and(|s| s.is_disabled(now));
                if blocked {
                    tracing::debug!(
                        "Temporarily ignoring application {} due to recent failures.",
                        a.name
                    );
                }
                !blocked
            })
            .collect())
    }

    /// Prowlarr's indexers as the sync reads them. Profiles that cannot be
    /// read are an error: without them everything would be turned off in
    /// the applications.
    async fn sync_indexers_of(&self, providers: &[Provider]) -> anyhow::Result<Vec<SyncIndexer>> {
        let profiles: HashMap<i64, AppSyncProfile> = self
            .db
            .call(|c| store::prowlarr::list_app_sync_profiles(c))
            .await
            .context("the sync profiles cannot be read")?
            .into_iter()
            .map(|p| (p.id, p))
            .collect();
        Ok(providers
            .iter()
            .filter_map(|p| {
                let nab = NabIndexer::from_provider(p);
                let protocol = super::service::protocol_of(p).or_else(|| nab.as_ref().map(|n| n.protocol))?;
                let profile_id = p.attributes["appProfileId"].as_i64().unwrap_or(1);
                let app_profile = profiles.get(&profile_id).cloned().unwrap_or(AppSyncProfile {
                    id: profile_id,
                    name: String::new(),
                    enable_rss: false,
                    enable_interactive_search: false,
                    enable_automatic_search: false,
                    minimum_seeders: 0,
                });
                Some(SyncIndexer {
                    id: p.id,
                    name: p.name.clone(),
                    enable: p.attributes["enable"].as_bool().unwrap_or(false),
                    priority: p.attributes["priority"].as_i64().unwrap_or(25),
                    protocol,
                    tags: p.tags.clone(),
                    app_profile,
                    torrent: p.settings["torrentBaseSettings"].clone(),
                    settings_valid: super::validators::settings_valid(p),
                    nab,
                    stored_caps: p.settings.clone(),
                })
            })
            .collect())
    }

    /// Every stored indexer. A failed read is an error, never an empty
    /// list: the sync removes from the applications what is not in it.
    async fn all_indexers(&self) -> anyhow::Result<Vec<Provider>> {
        self.indexers
            .indexers()
            .await
            .context("the indexers cannot be read")
    }

    /// `ShouldHandleIndexer`.
    fn should_handle(app: &Application, indexer: &SyncIndexer) -> bool {
        if !indexer.settings_valid {
            tracing::debug!("Indexer {} [{}] has invalid settings.", indexer.name, indexer.id);
            return false;
        }
        app.tags.is_empty() || app.tags.iter().any(|t| indexer.tags.contains(t))
    }

    /// `SyncIndexers`.
    async fn sync(
        &self,
        apps: &[Application],
        indexers: Vec<SyncIndexer>,
        remove_remote: bool,
        force: bool,
        now: DateTime<Utc>,
    ) -> anyhow::Result<()> {
        let mut sorted = indexers;
        // `StringComparer.OrdinalIgnoreCase`: by the upper-case letters.
        sorted.sort_by_key(|i| i.name.to_uppercase());
        for app in apps {
            let mut mappings = self.mappings(app.id).await?;
            let Some(remote) = self.record(app, self.remote_mappings(app).await, now).await else {
                continue;
            };
            for m in remote {
                let known = mappings.iter().any(|x| {
                    (x.remote_indexer_id > 0 && x.remote_indexer_id == m.remote_indexer_id)
                        || x.remote_indexer_name.as_deref().is_some_and(|n| {
                            !n.trim().is_empty() && Some(n) == m.remote_indexer_name.as_deref()
                        })
                });
                if !known {
                    self.insert_mapping(app.id, m.indexer_id, m.remote_indexer_id, None)
                        .await;
                    mappings.push(m);
                }
            }
            for indexer in &sorted {
                if mappings.iter().any(|m| m.indexer_id == indexer.id) {
                    if app.sync_level == SyncLevel::FullSync && Self::should_handle(app, indexer) {
                        if let Some(mapping) = self.mapping(app.id, indexer.id).await? {
                            let r = self.update_indexer(app, indexer, mapping, force).await;
                            self.record(app, r, now).await;
                        }
                    }
                } else if indexer.enable && Self::should_handle(app, indexer) {
                    let r = self.add_indexer(app, indexer).await;
                    self.record(app, r, now).await;
                }
            }
            if remove_remote {
                let providers = self.all_indexers().await?;
                let known: Vec<i64> = providers.iter().map(|p| p.id).collect();
                let all = self.sync_indexers_of(&providers).await?;
                let full = app.sync_level == SyncLevel::FullSync;
                for (indexer_id, stale) in
                    stale_mappings(&mappings, &known, &all, full, |i| Self::should_handle(app, i))
                {
                    match stale {
                        Stale::NoLongerDefined => tracing::warn!(
                            "Indexer with the ID {} was found within {} but is no longer defined within Prowlarr, this is being removed.",
                            indexer_id,
                            app.name
                        ),
                        Stale::NoLongerHandled => tracing::warn!(
                            "Indexer with the ID {} was found within {} but is no longer handled by Prowlarr, this is being removed.",
                            indexer_id,
                            app.name
                        ),
                    }
                    self.remove_indexer(app, indexer_id, now).await?;
                }
            }
        }
        Ok(())
    }

    /// `IndexerFactory.Enabled()`: the enabled indexers out of their
    /// back-off.
    async fn enabled_indexers(&self, now: DateTime<Utc>) -> anyhow::Result<Vec<SyncIndexer>> {
        let mut out = Vec::new();
        for p in self.all_indexers().await? {
            if !p.attributes["enable"].as_bool().unwrap_or(false) {
                continue;
            }
            if self.indexers.blocked_until(p.id, now).await.is_some() {
                continue;
            }
            out.push(p);
        }
        self.sync_indexers_of(&out).await
    }

    // --- the events

    /// `Execute(ApplicationIndexerSyncCommand)`.
    pub async fn run_sync(&self, force: bool, now: DateTime<Utc>) -> anyhow::Result<()> {
        let _turn = self.turn.lock().await;
        let apps = self.sync_enabled(now).await?;
        let indexers = self.sync_indexers_of(&self.all_indexers().await?).await?;
        self.sync(&apps, indexers, true, force, now).await
    }

    /// `HandleAsync(ApiKeyChangedEvent)`.
    pub async fn api_key_changed(&self, key: String, now: DateTime<Utc>) -> anyhow::Result<()> {
        self.set_api_key(key);
        self.run_sync(true, now).await
    }

    /// `HandleAsync(ProviderAddedEvent<IApplication>)` and its update: an
    /// enabled application gets the enabled indexers.
    pub async fn application_saved(&self, id: i64, now: DateTime<Utc>) -> anyhow::Result<()> {
        let _turn = self.turn.lock().await;
        let Some(app) = self.applications().await?.into_iter().find(|a| a.id == id) else {
            return Ok(());
        };
        if !app.sync_level.enabled() {
            return Ok(());
        }
        let indexers = self.enabled_indexers(now).await?;
        self.sync(&[app], indexers, false, false, now).await
    }

    /// `HandleAsync(ProviderAddedEvent<IIndexer>)`.
    pub async fn indexer_added(&self, id: i64, now: DateTime<Utc>) -> anyhow::Result<()> {
        let _turn = self.turn.lock().await;
        let Some(p) = self.all_indexers().await?.into_iter().find(|p| p.id == id) else {
            return Ok(());
        };
        let Some(indexer) = self.sync_indexers_of(&[p]).await?.pop() else {
            return Ok(());
        };
        for app in self.sync_enabled(now).await? {
            if Self::should_handle(&app, &indexer) {
                let r = self.add_indexer(&app, &indexer).await;
                self.record(&app, r, now).await;
            }
        }
        Ok(())
    }

    /// `HandleAsync(ProviderUpdatedEvent<IIndexer>)`: the applications at
    /// full sync.
    pub async fn indexer_updated(&self, id: i64, now: DateTime<Utc>) -> anyhow::Result<()> {
        let _turn = self.turn.lock().await;
        let Some(p) = self.all_indexers().await?.into_iter().find(|p| p.id == id) else {
            return Ok(());
        };
        let indexers = self.sync_indexers_of(&[p]).await?;
        let apps: Vec<Application> = self
            .sync_enabled(now)
            .await?
            .into_iter()
            .filter(|a| a.sync_level == SyncLevel::FullSync)
            .collect();
        self.sync(&apps, indexers, false, false, now).await
    }

    /// `HandleAsync(ProviderBulkUpdatedEvent<IIndexer>)`.
    pub async fn indexers_bulk_updated(&self, ids: &[i64], now: DateTime<Utc>) -> anyhow::Result<()> {
        let _turn = self.turn.lock().await;
        let providers: Vec<Provider> = self
            .all_indexers()
            .await?
            .into_iter()
            .filter(|p| ids.contains(&p.id))
            .collect();
        let indexers = self.sync_indexers_of(&providers).await?;
        let apps = self.sync_enabled(now).await?;
        self.sync(&apps, indexers, false, false, now).await
    }

    /// `HandleAsync(ProviderDeletedEvent<IIndexer>)`.
    pub async fn indexer_deleted(&self, id: i64, now: DateTime<Utc>) -> anyhow::Result<()> {
        let _turn = self.turn.lock().await;
        for app in self.sync_enabled(now).await? {
            self.remove_indexer(&app, id, now).await?;
        }
        Ok(())
    }
}

/// A field of the application's schema as Prowlarr reads and sends it:
/// the six properties of `SonarrField`, those without a value left out.
fn field_of(f: &Value) -> Map<String, Value> {
    let mut out = Map::new();
    for key in &FIELD_KEYS {
        match f.get(*key) {
            Some(Value::Null) | None if *key == "advanced" => {
                out.insert("advanced".into(), json!(false));
            }
            Some(Value::Null) | None => {}
            Some(v) => {
                out.insert((*key).to_string(), v.clone());
            }
        }
    }
    out
}

/// `UpdateIndexer`'s merge: the remote's own fields, tags and settings
/// that Prowlarr does not sync are kept.
fn retain_remote(kind: AppKind, local: &mut Value, remote: &Value) {
    let names: Vec<String> = local["fields"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|f| f["name"].as_str().map(str::to_string))
        .collect();
    let extra: Vec<Value> = remote["fields"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|f| f["name"].as_str().is_some_and(|n| !names.iter().any(|x| x == n)))
        .map(|f| Value::Object(field_of(f)))
        .collect();
    if let Some(fields) = local["fields"].as_array_mut() {
        fields.extend(extra);
    }
    let mut tags: Vec<Value> = local["tags"].as_array().cloned().unwrap_or_default();
    for t in remote["tags"].as_array().into_iter().flatten() {
        if !tags.contains(t) {
            tags.push(t.clone());
        }
    }
    local["tags"] = Value::Array(tags);
    if let Some(obj) = local.as_object_mut() {
        match &remote["downloadClientId"] {
            Value::Null => {
                obj.remove("downloadClientId");
            }
            v => {
                obj.insert("downloadClientId".into(), v.clone());
            }
        }
        if kind == AppKind::Sonarr {
            match &remote["seasonSearchMaximumSingleEpisodeAge"] {
                Value::Null => {
                    obj.remove("seasonSearchMaximumSingleEpisodeAge");
                }
                v => {
                    obj.insert("seasonSearchMaximumSingleEpisodeAge".into(), v.clone());
                }
            }
        }
    }
}

fn field_value<'a>(indexer: &'a Value, name: &str) -> Option<&'a Value> {
    indexer["fields"]
        .as_array()?
        .iter()
        .find(|f| f["name"] == name)
        .map(|f| &f["value"])
        .filter(|v| !v.is_null())
}

/// `Convert.ToInt32` of a JSON value, for the comparison.
fn as_int(v: &Value) -> Option<i64> {
    match v {
        Value::Number(n) => n
            .as_i64()
            .or_else(|| n.as_f64().map(|f| f.round_ties_even() as i64)),
        Value::String(s) => s.trim().parse().ok(),
        Value::Bool(b) => Some(*b as i64),
        _ => None,
    }
}

fn as_float(v: &Value) -> Option<f64> {
    match v {
        Value::Number(n) => n.as_f64(),
        Value::String(s) => s.trim().parse().ok(),
        Value::Bool(b) => Some(*b as i64 as f64),
        _ => None,
    }
}

fn as_bool(v: &Value) -> Option<bool> {
    match v {
        Value::Bool(b) => Some(*b),
        Value::Number(n) => n.as_f64().map(|f| f != 0.0),
        Value::String(s) => match s.trim().to_ascii_lowercase().as_str() {
            "true" => Some(true),
            "false" => Some(false),
            _ => None,
        },
        _ => None,
    }
}

/// `SonarrIndexer.Equals` and its twins: what the sync compares before it
/// sends an update.
fn equals(kind: AppKind, local: &Value, remote: &Value) -> bool {
    let text = |i: &Value, n: &str| field_value(i, n).and_then(Value::as_str).map(str::to_string);
    let base_url = text(local, "baseUrl") == text(remote, "baseUrl");
    let array = |i: &Value, n: &str| field_value(i, n).cloned().unwrap_or(Value::Null);
    let cats = array(local, "categories") == array(remote, "categories");
    let anime =
        kind != AppKind::Sonarr || array(local, "animeCategories") == array(remote, "animeCategories");
    let other_key = text(remote, "apiKey");
    let api_key = text(local, "apiKey") == other_key || other_key.as_deref() == Some("********");
    let api_path = field_value(local, "apiPath") == field_value(remote, "apiPath");
    let ints = |n: &str| field_value(local, n).and_then(as_int) == field_value(remote, n).and_then(as_int);
    let floats =
        |n: &str| field_value(local, n).and_then(as_float) == field_value(remote, n).and_then(as_float);
    let bools = |n: &str| field_value(local, n).and_then(as_bool) == field_value(remote, n).and_then(as_bool);
    let own = match kind {
        AppKind::Sonarr => bools("animeStandardFormatSearch") && ints("seedCriteria.seasonPackSeedTime"),
        AppKind::Radarr => true,
        AppKind::Lidarr => ints("seedCriteria.discographySeedTime"),
    };
    let same = |k: &str| local[k] == remote[k];
    same("enableRss")
        && same("enableAutomaticSearch")
        && same("enableInteractiveSearch")
        && same("name")
        && same("implementation")
        && same("priority")
        && same("id")
        && api_key
        && api_path
        && base_url
        && cats
        && anime
        && own
        && ints("minimumSeeders")
        && floats("seedCriteria.seedRatio")
        && ints("seedCriteria.seedTime")
        && bools("rejectBlocklistedTorrentHashesWhileGrabbing")
}

fn log_indexer_error(e: &AppError) {
    match e.status() {
        Some(401) => tracing::warn!("API Key is invalid"),
        Some(400) => {
            if let AppError::Status { body, .. } = e {
                if body.to_lowercase().contains(
                    "query successful, but no results in the configured categories were returned from your indexer.",
                ) {
                    tracing::warn!("No Results in configured categories. See FAQ Entry: Prowlarr will not sync X Indexer to App");
                    return;
                }
            }
            tracing::error!("Invalid Request")
        }
        Some(303 | 307) => tracing::warn!("App returned redirect and is invalid. Check App URL"),
        Some(404) => tracing::warn!("Remote indexer not found"),
        Some(s) => tracing::error!("Unexpected response status code: {s}"),
        None => tracing::error!("Unable to add or update indexer: {}", e.message()),
    }
}

/// `TestConnection`'s version check.
fn version_failure(kind: AppKind, version: Option<&str>) -> Option<ValidationFailure> {
    let name = kind.name();
    let Some(version) = version else {
        return Some(ValidationFailure::error(
            "",
            &format!("Failed to fetch {name} version"),
        ));
    };
    let parts: Vec<i64> = version.split('.').map(|p| p.parse().unwrap_or(0)).collect();
    let at_least = |min: &[i64]| {
        let mut v = parts.clone();
        v.resize(4, 0);
        v.as_slice() >= min
    };
    let minimum: &[i64] = match kind {
        AppKind::Sonarr => &[3, 0, 5, 0],
        AppKind::Lidarr => &[1, 0, 2, 0],
        AppKind::Radarr if parts.first() == Some(&3) => &[3, 1, 1, 0],
        AppKind::Radarr => &[4, 0, 4, 0],
    };
    if at_least(minimum) {
        return None;
    }
    let mut f = ValidationFailure::error(
        "",
        &format!(
            "{name} version should be at least {}.{}.{}. Version reported is {version}",
            minimum[0], minimum[1], minimum[2]
        ),
    );
    f.attempted_value = Some(json!(version));
    Some(f)
}

/// `Test`'s failure for an error.
fn test_failure(name: &str, e: &AppError) -> ValidationFailure {
    match e {
        AppError::Status { status: 401, .. } => ValidationFailure::error("ApiKey", "API Key is invalid"),
        AppError::Status { status: 400, .. } => ValidationFailure::error(
            "ProwlarrUrl",
            &format!("Prowlarr URL is invalid, {name} cannot connect to Prowlarr"),
        ),
        AppError::Status {
            status: 303 | 307, ..
        } => ValidationFailure::error(
            "BaseUrl",
            &format!("{name} URL is invalid, Prowlarr cannot connect to {name} - are you missing a URL base?"),
        ),
        AppError::Status { status: 404, .. } => ValidationFailure::error(
            "BaseUrl",
            &match name {
                "Sonarr" => format!(
                    "{name} URL is invalid, Prowlarr cannot connect to {name}. Is {name} running and accessible? {name} v2 is not supported."
                ),
                _ => format!(
                    "{name} URL is invalid, Prowlarr cannot connect to {name}. Is {name} running and accessible?"
                ),
            },
        ),
        AppError::Json(m) | AppError::NoDefinition(m) => ValidationFailure::error(
            "BaseUrl",
            &format!("Unable to parse JSON response from application. {m}"),
        ),
        other => ValidationFailure::error(
            "BaseUrl",
            &format!(
                "Unable to complete application test, cannot connect to {name}. {}",
                other.message()
            ),
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_indexer_id_is_read_from_the_end_of_the_url() {
        assert_eq!(indexer_id_of_url("http://prowlarr:9696/12/"), Some(12));
        assert_eq!(indexer_id_of_url("http://prowlarr:9696/12/api"), Some(12));
        assert_eq!(indexer_id_of_url("http://prowlarr:9696/12"), Some(12));
        assert_eq!(indexer_id_of_url("http://prowlarr:9696/1234/"), None);
        assert_eq!(indexer_id_of_url("https://api.nzbgeek.info/"), None);
    }

    #[test]
    fn versions_below_the_minimum_fail_the_test() {
        assert!(version_failure(AppKind::Sonarr, Some(crate::pin::SONARR.version)).is_none());
        assert!(version_failure(AppKind::Sonarr, Some("3.0.4.1")).is_some());
        assert!(version_failure(AppKind::Radarr, Some("3.1.0.1")).is_some());
        assert!(version_failure(AppKind::Radarr, Some("3.2.0.1")).is_none());
        assert!(version_failure(AppKind::Radarr, Some("4.0.3.1")).is_some());
        assert!(version_failure(AppKind::Radarr, Some(crate::pin::RADARR.version)).is_none());
        assert!(version_failure(AppKind::Lidarr, None).is_some());
    }

    #[test]
    fn an_indexer_unarr_cannot_run_stays_in_the_application() {
        let mapping = |indexer_id| store::prowlarr::IndexerMapping {
            id: indexer_id,
            indexer_id,
            app_id: 1,
            remote_indexer_id: indexer_id + 100,
            remote_indexer_name: None,
        };
        let runnable = SyncIndexer {
            id: 2,
            name: "NZBgeek".into(),
            enable: true,
            priority: 25,
            protocol: Protocol::Usenet,
            tags: Vec::new(),
            app_profile: store::prowlarr::AppSyncProfile {
                id: 1,
                name: "Standard".into(),
                enable_rss: true,
                enable_interactive_search: true,
                enable_automatic_search: true,
                minimum_seeders: 1,
            },
            torrent: json!({}),
            settings_valid: true,
            nab: None,
            stored_caps: json!({}),
        };
        // 1: an obsolete class, stored and not run; 2: runnable, not
        // handled; 3: deleted.
        let mappings = [mapping(1), mapping(2), mapping(3)];
        let stale = stale_mappings(&mappings, &[1, 2], std::slice::from_ref(&runnable), true, |_| {
            false
        });
        assert_eq!(stale, [(2, Stale::NoLongerHandled), (3, Stale::NoLongerDefined)]);
        let stale = stale_mappings(&mappings, &[1, 2], &[runnable], false, |_| false);
        assert_eq!(stale, [(3, Stale::NoLongerDefined)]);
    }

    #[test]
    fn a_remote_api_key_shown_masked_counts_as_equal() {
        let local = json!({"id": 1, "fields": [{"name": "apiKey", "value": "k"}, {"name": "apiPath", "value": "/api"}]});
        let mut remote = local.clone();
        remote["fields"][0]["value"] = json!("********");
        assert!(equals(AppKind::Radarr, &local, &remote));
        remote["fields"][0]["value"] = json!("other");
        assert!(!equals(AppKind::Radarr, &local, &remote));
    }
}
