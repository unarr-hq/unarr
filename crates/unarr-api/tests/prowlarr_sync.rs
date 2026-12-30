//! The applications' sync (milestone 5e), replayed against the original's.
//!
//! `make golden-prowlarr-sync` recorded the original Prowlarr syncing its
//! indexers into the real Sonarr and Radarr (each on a copy of its own
//! fixture) and into the mock's Lidarr, every exchange kept
//! (`tests/fixtures/prowlarr/sync/golden`). Here Unarr's Prowlarr runs the
//! same list on the same fixture, its applications answered by a stand-in
//! that plays back what the real ones answered, in order; what Unarr asks
//! them must be what the original asked, request by request and body by
//! body, and its answers, its mapping table and the commands' must be the
//! original's.

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use axum::body::Body;
use axum::extract::State;
use axum::http::{Request, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use http_body_util::BodyExt;
use serde_json::{json, Value};
use tower::ServiceExt;
use unarr_api::{AppState, LogBuffer, RuntimeInfo, Settings};
use unarr_core::{Db, Personality};

mod common;
use common::*;

const API_KEY: &str = "0123456789abcdef0123456789abcdef";

fn fixture_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/prowlarr")
}

fn sync_dir() -> PathBuf {
    fixture_dir().join("sync/golden")
}

/// What an application answers with, as the real ones did: the pinned
/// releases the recording ran.
fn version_of(app: &str) -> &'static str {
    match app {
        "sonarr.test" => unarr_core::pin::SONARR.version,
        "radarr.test" => unarr_core::pin::RADARR.version,
        _ => "2.14.5.4836",
    }
}

/// One exchange of Prowlarr with an application.
#[derive(Debug, Clone)]
struct Exchange {
    app: String,
    method: String,
    path: String,
    body: Value,
    status: u16,
    response: Value,
}

impl Exchange {
    fn from_recorded(v: &Value) -> Exchange {
        Exchange {
            app: v["app"].as_str().unwrap_or("").to_string(),
            method: v["method"].as_str().unwrap_or("").to_string(),
            path: v["path"].as_str().unwrap_or("").to_string(),
            body: v["body"].clone(),
            status: v["status"].as_u64().unwrap_or(0) as u16,
            response: v["response"].clone(),
        }
    }
}

/// The stand-in for the applications: the exchanges expected next, and
/// what was asked.
#[derive(Default)]
struct Stand {
    expected: Mutex<VecDeque<Exchange>>,
    asked: Mutex<Vec<Exchange>>,
}

async fn answer(State(stand): State<Arc<Stand>>, uri: Uri, request: Request<Body>) -> Response {
    let method = request.method().to_string();
    let bytes = request.into_body().collect().await.unwrap().to_bytes();
    let body: Value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    let full = uri.path_and_query().map(|p| p.as_str()).unwrap_or("/");
    let (app, path) = full[1..].split_once('/').unwrap_or((full, ""));
    let path = format!("/{path}");
    let next = stand.expected.lock().unwrap().pop_front();
    let asked = Exchange {
        app: app.to_string(),
        method: method.clone(),
        path: path.clone(),
        body,
        status: 0,
        response: Value::Null,
    };
    stand.asked.lock().unwrap().push(asked);
    match next {
        Some(e) if e.app == app && e.method == method && e.path == path => {
            let status = StatusCode::from_u16(e.status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
            let body = serde_json::to_vec(&e.response).unwrap();
            (
                status,
                [
                    ("content-type", "application/json"),
                    ("x-application-version", version_of(app)),
                ],
                body,
            )
                .into_response()
        }
        Some(e) => {
            // Put it back: the next request may be the expected one.
            stand.expected.lock().unwrap().push_front(e);
            (StatusCode::IM_A_TEAPOT, "not the exchange the original had next").into_response()
        }
        None => (StatusCode::IM_A_TEAPOT, "no more exchanges").into_response(),
    }
}

/// What the original sent that a comparison can see: the API key and the
/// URLs it builds are the fixture's on both sides.
fn comparable(e: &Exchange) -> Value {
    json!({ "app": e.app, "method": e.method, "path": e.path, "body": sorted(&e.body) })
}

/// A value with its objects' keys in order and each field list by name,
/// so that a key order the serializer picks does not count.
fn sorted(v: &Value) -> Value {
    match v {
        Value::Object(m) => {
            let mut out = serde_json::Map::new();
            let mut keys: Vec<&String> = m.keys().collect();
            keys.sort();
            for k in keys {
                out.insert(k.clone(), sorted(&m[k]));
            }
            Value::Object(out)
        }
        Value::Array(a) => Value::Array(a.iter().map(sorted).collect()),
        Value::Number(n) => match n.as_f64() {
            // `1.0` and `1` are the same number to the applications.
            Some(f) if f.fract() == 0.0 && n.is_f64() => json!(f as i64),
            _ => v.clone(),
        },
        other => other.clone(),
    }
}

fn build_state(root: &Path) -> AppState {
    let dir = fixture_dir();
    let db = Db::open_in_memory_for(Personality::Prowlarr).expect("in-memory db");
    std::fs::create_dir_all(root).expect("test folder");
    let copy = root.join("prowlarr.db");
    std::fs::copy(dir.join("prowlarr.db"), &copy).expect("fixture copy");
    let conn = rusqlite::Connection::open(&copy).expect("the copy");
    conn.execute_batch(&std::fs::read_to_string(dir.join("golden/setup.sql")).unwrap())
        .expect("setup.sql");
    // `sync/setup.sh`: the applications at the recording's hosts.
    for (id, url) in [
        (1, "http://radarr.test:7878"),
        (2, "http://sonarr.test:8989"),
        (3, "http://lidarr.test:8686"),
    ] {
        conn.execute(
            "UPDATE Applications SET Settings = json_set(Settings, '$.baseUrl', ?1, '$.prowlarrUrl', ?2, '$.apiKey', ?3) WHERE Id = ?4",
            rusqlite::params![url, "http://prowlarr.test:9696", API_KEY, id],
        )
        .expect("the applications at the recording's hosts");
    }
    drop(conn);
    unarr_import::prowlarr::import(&copy, &db).expect("import fixture");
    let host = unarr_import::config_xml::read(&dir.join("config.xml"), Personality::Prowlarr.default_port())
        .expect("config.xml");
    let settings = Settings::from_host_config(host, Personality::Prowlarr);
    let app_data = root.join("appdata");
    std::fs::create_dir_all(app_data.join("logs")).expect("app data");
    std::fs::write(app_data.join("logs/prowlarr.txt"), "").expect("log file");
    AppState::new(
        Personality::Prowlarr,
        db,
        settings,
        RuntimeInfo::detect(app_data),
        LogBuffer::new(),
    )
}

async fn send(app: &axum::Router, method: &str, path: &str, body: Option<String>) -> (StatusCode, Value) {
    let mut req = Request::builder()
        .method(method)
        .uri(path)
        .header("host", "127.0.0.1:9696")
        .header("user-agent", "Python-urllib/3.12")
        .header("X-Api-Key", API_KEY)
        .extension(axum::extract::ConnectInfo(std::net::SocketAddr::from((
            [127, 0, 0, 1],
            40000,
        ))));
    let body = match body {
        Some(b) => {
            req = req.header("content-type", "application/json");
            Body::from(b)
        }
        None => Body::empty(),
    };
    let response = app.clone().oneshot(req.body(body).unwrap()).await.unwrap();
    let status = response.status();
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    let body = serde_json::from_slice(&bytes)
        .unwrap_or_else(|_| Value::String(String::from_utf8_lossy(&bytes).into()));
    (status, body)
}

fn golden(name: &str) -> Value {
    let text = std::fs::read_to_string(sync_dir().join(format!("{name}.json")))
        .unwrap_or_else(|e| panic!("no golden {name}: {e}"));
    serde_json::from_str(&text).unwrap()
}

/// How an answer is compared.
fn mode(name: &str) -> Mode {
    match name {
        n if n.starts_with("sync") => Mode::Exact(&[
            "id",
            "queued",
            "started",
            "ended",
            "duration",
            "stateChangeTime",
            "status",
            "lastExecutionTime",
            "lastStartTime",
        ]),
        "appprofile-delete-in-use" => Mode::Exact(&["description"]),
        // The original keeps the results in a hash table.
        n if n.starts_with("health") => Mode::Multiset(&[]),
        // A connection refused is worded by each runtime.
        "app-test-unreachable" => Mode::Exact(&["errorMessage"]),
        _ => Mode::Exact(&[]),
    }
}

/// What Unarr's own Sonarr and Radarr in this process stand for: the
/// recorded state of the real ones is compared by `prowlarr_sync_into_unarr`.
fn replayed(name: &str) -> bool {
    !(name.starts_with("sonarr-indexers") || name.starts_with("radarr-indexers"))
}

async fn idle(state: &AppState) {
    tokio::time::timeout(std::time::Duration::from_secs(120), async {
        state.applications().wait_idle().await;
        state.commands().expect("the runtime").wait_idle().await;
        state.applications().wait_idle().await;
    })
    .await
    .expect("the syncs end within two minutes");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn prowlarr_sync_matches_the_original() {
    let root = std::env::temp_dir().join(format!("unarr-prowlarr-sync-{}", std::process::id()));
    let state = build_state(&root);
    let list = std::fs::read_to_string(sync_dir().join("requests.txt")).expect("requests.txt");
    let lines: Vec<&str> = list
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .collect();
    // Freeze the scheduled tasks at the recording's start, as its script does.
    let start = golden("applications")["recordedAt"]
        .as_str()
        .and_then(|s| chrono::DateTime::parse_from_rfc3339(s).ok())
        .map(|t| t.with_timezone(&chrono::Utc))
        .expect("the recording's start");
    state.set_now(Some(start));
    state
        .db()
        .call(move |conn| {
            let ids: Vec<i64> = conn
                .prepare("SELECT id FROM scheduled_tasks")?
                .query_map([], |r| r.get(0))?
                .collect::<Result<_, _>>()?;
            for id in ids {
                unarr_core::store::providers::set_scheduled_task_execution(conn, id, start, start)?;
            }
            Ok(())
        })
        .await
        .expect("freeze the scheduled tasks");
    state.start_runtime().await.expect("the runtime");
    let mock = unarr_mock::Mock::start(unarr_mock::fixtures_dir(), 0)
        .await
        .expect("the mock indexers");
    state.prowlarr().set_upstream(Some(mock.url()));
    state.prowlarr().set_rate_limit(std::time::Duration::ZERO);
    // Mularr's host: the recording's mock, the original's proxy for plain
    // HTTP, answered its capabilities.
    state.prowlarr().route_invalid_host("torznab.invalid");
    let stand = Arc::new(Stand::default());
    let apps = axum::Router::new().fallback(answer).with_state(stand.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let stand_url = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, apps).await.unwrap() });
    state.applications().set_upstream(Some(stand_url));
    let app = unarr_api::router(state.clone());

    let mut failures = Vec::new();
    let mut ids: std::collections::HashMap<String, i64> = std::collections::HashMap::new();
    let only: Vec<String> = std::env::var("UNARR_SYNC_ONLY")
        .map(|v| v.split(',').map(str::to_string).collect())
        .unwrap_or_default();
    for (i, line) in lines.iter().enumerate() {
        let parts: Vec<&str> = line.split_whitespace().collect();
        match parts[0] {
            "sleep" | "wait" => {
                idle(&state).await;
                continue;
            }
            "sql" => {
                let name = parts[1];
                let want = golden(name)["body"].clone();
                let got = state
                    .db()
                    .call(|c| {
                        let mut stmt = c.prepare(
                            "SELECT app_id, indexer_id, remote_indexer_id, remote_indexer_name
                             FROM application_indexer_mapping ORDER BY app_id, indexer_id",
                        )?;
                        let rows = stmt
                            .query_map([], |r| {
                                Ok(json!({
                                    "AppId": r.get::<_, i64>(0)?,
                                    "IndexerId": r.get::<_, i64>(1)?,
                                    "RemoteIndexerId": r.get::<_, i64>(2)?,
                                    "RemoteIndexerName": r.get::<_, Option<String>>(3)?,
                                }))
                            })?
                            .collect::<Result<Vec<_>, _>>()?;
                        Ok(rows)
                    })
                    .await
                    .unwrap();
                let problems = compare(Mode::Exact(&[]), &want, &Value::Array(got));
                if !problems.is_empty() {
                    failures.push(format!("{name}:\n    {}", problems.join("\n    ")));
                }
                continue;
            }
            "mock" => {
                let (name, method, path) = (parts[1], parts[2], parts[3]);
                if path == "/mock/exchanges/clear" {
                    // What the original asked next, up to the next read.
                    let next = lines[i + 1..].iter().find_map(|l| {
                        let p: Vec<&str> = l.split_whitespace().collect();
                        (p.len() > 3 && p[0] == "mock" && p[3] == "/mock/exchanges").then(|| p[1].to_string())
                    });
                    let expected: VecDeque<Exchange> = next
                        .map(|n| golden(&n)["body"].as_array().cloned().unwrap_or_default())
                        .unwrap_or_default()
                        .iter()
                        .map(Exchange::from_recorded)
                        .collect();
                    *stand.expected.lock().unwrap() = expected;
                    stand.asked.lock().unwrap().clear();
                    continue;
                }
                if path == "/mock/exchanges" {
                    idle(&state).await;
                    if !only.is_empty() && !only.iter().any(|p| name.starts_with(p.as_str())) {
                        continue;
                    }
                    let want: Vec<Value> = golden(name)["body"]
                        .as_array()
                        .cloned()
                        .unwrap_or_default()
                        .iter()
                        .map(|e| comparable(&Exchange::from_recorded(e)))
                        .collect();
                    let got: Vec<Value> = stand.asked.lock().unwrap().iter().map(comparable).collect();
                    let mut problems = Vec::new();
                    let line = |e: &Value| {
                        let url = e["body"]["fields"]
                            .as_array()
                            .and_then(|f| f.iter().find(|f| f["name"] == "baseUrl"))
                            .and_then(|f| f["value"].as_str())
                            .unwrap_or("");
                        format!(
                            "{} {} {} {url}",
                            e["app"].as_str().unwrap_or(""),
                            e["method"].as_str().unwrap_or(""),
                            e["path"].as_str().unwrap_or("")
                        )
                    };
                    let (wl, gl): (Vec<String>, Vec<String>) =
                        (want.iter().map(line).collect(), got.iter().map(line).collect());
                    if wl != gl {
                        let first = wl
                            .iter()
                            .zip(&gl)
                            .position(|(a, b)| a != b)
                            .unwrap_or(wl.len().min(gl.len()));
                        let from = first.saturating_sub(3);
                        problems.push(format!(
                            "the requests differ from #{first}:\n      original: {}\n      unarr:    {}",
                            wl[from..wl.len().min(first + 6)].join("\n                "),
                            gl[from..gl.len().min(first + 6)].join("\n                ")
                        ));
                    } else {
                        diff("", &Value::Array(want), &Value::Array(got), &mut problems);
                    }
                    if !problems.is_empty() {
                        failures.push(format!(
                            "{name} ({method} {path}):\n    {}",
                            problems.join("\n    ")
                        ));
                    }
                    continue;
                }
                // The state of the mock's Lidarr: what Unarr's sync left
                // there, as the stand-in's answers built it, is not kept.
                let _ = replayed(name);
                continue;
            }
            _ => {}
        }
        let (name, method, path) = (parts[0], parts[1], parts[2]);
        let body = parts.get(3).map(|f| {
            let text = std::fs::read_to_string(sync_dir().join(f)).expect("body file");
            let derived = derive_body(&text, &sync_dir());
            ids.iter().fold(derived, |b, (n, id)| {
                b.replace(&format!("\"{{id:{n}}}\""), &id.to_string())
            })
        });
        let path = substitute_ids(path, &ids);
        let g = golden(name);
        if let Some(t) = g["recordedAt"]
            .as_str()
            .and_then(|s| chrono::DateTime::parse_from_rfc3339(s).ok())
        {
            state.set_now(Some(t.with_timezone(&chrono::Utc)));
        }
        let (status, got) = send(&app, method, &path, body).await;
        if let Some(id) = got.get("id").and_then(Value::as_i64) {
            ids.insert(name.to_string(), id);
        }
        if !only.is_empty() && !only.iter().any(|p| name.starts_with(p.as_str())) {
            continue;
        }
        if status.as_u16() as u64 != g["status"].as_u64().unwrap_or(0) {
            failures.push(format!(
                "{name}: status {} expected, {status} got: {}",
                g["status"],
                short(&got)
            ));
            continue;
        }
        let problems = compare(mode(name), &g["body"], &got);
        if !problems.is_empty() {
            failures.push(format!(
                "{name} ({method} {path}):\n    {}",
                problems.join("\n    ")
            ));
        }
    }
    drop(mock);
    let _ = std::fs::remove_dir_all(&root);
    assert!(
        failures.is_empty(),
        "{} differences:\n{}",
        failures.len(),
        failures.join("\n")
    );
}

/// Unarr's Sonarr or Radarr on its fixture, served on a free port.
async fn arr(personality: Personality, root: &Path) -> (AppState, std::net::SocketAddr) {
    let name = personality.app_name().to_lowercase();
    let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/fixtures")
        .join(&name);
    let db = Db::open_in_memory_for(personality).expect("in-memory db");
    match personality {
        Personality::Radarr => unarr_import::radarr::import(&dir.join("radarr.db"), &db).expect("import"),
        _ => unarr_import::sonarr::import(&dir.join("sonarr.db"), &db).expect("import"),
    };
    let host = unarr_import::config_xml::read(&dir.join("config.xml"), personality.default_port())
        .expect("config.xml");
    let settings = Settings::from_host_config(host, personality);
    let app_data = root.join(&name);
    std::fs::create_dir_all(app_data.join("logs")).expect("app data");
    let state = AppState::new(
        personality,
        db,
        settings,
        RuntimeInfo::detect(app_data),
        LogBuffer::new(),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("a free port");
    let address = listener.local_addr().unwrap();
    let app = unarr_api::router(state.clone());
    tokio::spawn(async move {
        axum::serve(
            listener,
            app.into_make_service_with_connect_info::<std::net::SocketAddr>(),
        )
        .await
        .expect("serve")
    });
    (state, address)
}

/// The exit's other half: Unarr's Prowlarr syncs into Unarr's own Sonarr
/// and Radarr, over HTTP as into the originals, and they end up holding
/// what the real Sonarr and Radarr held after the original's sync.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn prowlarr_sync_into_unarr_matches_the_originals() {
    let root = std::env::temp_dir().join(format!("unarr-prowlarr-sync-own-{}", std::process::id()));
    let mock = unarr_mock::Mock::start(unarr_mock::fixtures_dir(), 0)
        .await
        .expect("the mock indexers");
    let (sonarr, sonarr_at) = arr(Personality::Sonarr, &root).await;
    let (radarr, radarr_at) = arr(Personality::Radarr, &root).await;
    let state = build_state(&root.join("prowlarr"));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("a free port");
    let prowlarr_at = listener.local_addr().unwrap();
    let prowlarr_url = format!("http://{prowlarr_at}");
    state
        .db()
        .call(move |c| {
            for (id, url, level) in [
                (1, format!("http://{radarr_at}"), "fullSync"),
                (2, format!("http://{sonarr_at}"), "fullSync"),
                (3, "http://lidarr.invalid:8686".to_string(), "disabled"),
            ] {
                let mut p = unarr_core::store::providers::get_provider(
                    c,
                    unarr_core::model::ProviderKind::Application,
                    id,
                )?
                .expect("the fixture's application");
                p.settings["baseUrl"] = json!(url);
                p.settings["prowlarrUrl"] = json!(prowlarr_url);
                p.attributes["syncLevel"] = json!(level);
                p.attributes["enable"] = json!(level != "disabled");
                unarr_core::store::providers::update_provider(c, &p)?;
            }
            Ok(())
        })
        .await
        .expect("the applications at Unarr's own");
    state.prowlarr().set_upstream(Some(mock.url()));
    state.prowlarr().set_rate_limit(std::time::Duration::ZERO);
    state.prowlarr().route_invalid_host("torznab.invalid");
    let app = unarr_api::router(state.clone());
    tokio::spawn(async move {
        axum::serve(
            listener,
            app.into_make_service_with_connect_info::<std::net::SocketAddr>(),
        )
        .await
        .expect("serve")
    });
    state
        .applications()
        .run_sync(false, chrono::Utc::now())
        .await
        .expect("the sync");

    let mut failures = Vec::new();
    for (name, arr_state) in [("sonarr", &sonarr), ("radarr", &radarr)] {
        let (_, got) = send(
            &unarr_api::router(arr_state.clone()),
            "GET",
            "/api/v3/indexer",
            None,
        )
        .await;
        let want = golden(&format!("{name}-indexers-sync"))["body"].clone();
        let want: Value = serde_json::from_str(
            &want
                .to_string()
                .replace("http://prowlarr.test:9696", &format!("http://{prowlarr_at}")),
        )
        .unwrap();
        // The sync added to what the fixture held: the comparison is of
        // the whole list.
        assert!(
            want.as_array().is_some_and(|w| w
                .iter()
                .filter(|i| i["name"].as_str().is_some_and(|n| n.ends_with("(Prowlarr)")))
                .count()
                >= 10),
            "{name}: the recording holds the synced indexers"
        );
        let problems = compare(Mode::Multiset(&[]), &want, &got);
        if !problems.is_empty() {
            failures.push(format!(
                "{name}'s indexers after the sync:\n    {}",
                problems.join("\n    ")
            ));
        }
    }
    drop(mock);
    let _ = std::fs::remove_dir_all(&root);
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// An application saved with another server's address forgets the indexer
/// ids it knew on the old one, which on the new server may be the user's
/// own indexers (DESIGN.md section 27); saved at the same address, with
/// only the case or a trailing slash changed, it keeps them.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_application_moved_to_another_server_forgets_its_mappings() {
    let root = std::env::temp_dir().join(format!("unarr-prowlarr-moved-{}", std::process::id()));
    let state = build_state(&root);
    let app = unarr_api::router(state.clone());
    let mappings = |id: i64| {
        let state = state.clone();
        async move {
            state
                .db()
                .call(move |c| unarr_core::store::prowlarr::indexer_mappings_of_app(c, id))
                .await
                .unwrap()
                .len()
        }
    };
    assert!(
        mappings(1).await > 0 && mappings(2).await > 0,
        "the fixture maps both"
    );
    // Saved with sync off: no test of the application, no sync.
    for (id, url) in [(1, "HTTP://RADARR.TEST:7878/"), (2, "http://sonarr2.test:8989")] {
        let (_, mut body) = send(&app, "GET", &format!("/api/v1/applications/{id}"), None).await;
        body["syncLevel"] = Value::from("disabled");
        for field in body["fields"].as_array_mut().unwrap() {
            if field["name"] == "baseUrl" {
                field["value"] = Value::from(url);
            }
        }
        let (status, answer) = send(
            &app,
            "PUT",
            &format!("/api/v1/applications/{id}"),
            Some(body.to_string()),
        )
        .await;
        assert_eq!(status, StatusCode::ACCEPTED, "{answer}");
    }
    state.applications().wait_idle().await;
    assert!(mappings(1).await > 0, "the same server keeps its mappings");
    assert_eq!(mappings(2).await, 0, "another server's are forgotten");
    let _ = std::fs::remove_dir_all(&root);
}

/// Applications that hold any indexer they are asked for: every request
/// they got, as `<method> <host><path>`.
async fn holding_apps(state: &AppState) -> Arc<Mutex<Vec<String>>> {
    let asked = Arc::new(Mutex::new(Vec::new()));
    let log = asked.clone();
    let apps = axum::Router::new().fallback(move |request: Request<Body>| async move {
        let path = request.uri().path().to_string();
        log.lock().unwrap().push(format!("{} {path}", request.method()));
        let last = path.rsplit('/').next().unwrap_or("");
        axum::Json(match last {
            "indexer" => json!([]),
            "schema" => json!([
                { "implementation": "Newznab", "configContract": "NewznabSettings", "fields": [] },
                { "implementation": "Torznab", "configContract": "TorznabSettings", "fields": [] },
            ]),
            id => json!({ "id": id.parse::<i64>().unwrap_or(0), "name": "held", "fields": [] }),
        })
    });
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, apps).await.unwrap() });
    state.applications().set_upstream(Some(url));
    asked
}

/// A sync that cannot read `what`, broken by `sql`, fails and asks the
/// applications nothing.
async fn unreadable_stops_the_sync(what: &str, sql: &'static str) {
    let root = std::env::temp_dir().join(format!("unarr-prowlarr-unreadable-{what}-{}", std::process::id()));
    let state = build_state(&root);
    let asked = holding_apps(&state).await;
    let broken = state.db().call(move |c| Ok(c.execute(sql, [])?)).await.unwrap();
    assert_eq!(broken, 1, "one row is broken");
    let outcome = state.applications().run_sync(false, chrono::Utc::now()).await;
    assert_eq!(*asked.lock().unwrap(), Vec::<String>::new());
    assert!(outcome.is_err(), "the failed read is reported");
    let _ = std::fs::remove_dir_all(&root);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_unreadable_indexer_row_leaves_the_applications_untouched() {
    unreadable_stops_the_sync(
        "indexer",
        "UPDATE providers SET settings = '{' WHERE kind = 'indexer' AND id = 9",
    )
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_unreadable_sync_profile_leaves_the_applications_untouched() {
    unreadable_stops_the_sync(
        "profile",
        "UPDATE app_sync_profiles SET minimum_seeders = 'x' WHERE id = 1",
    )
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_unreadable_application_row_stops_the_sync_with_an_error() {
    unreadable_stops_the_sync(
        "application",
        "UPDATE providers SET settings = '{' WHERE kind = 'application' AND id = 1",
    )
    .await;
}

/// Without its mappings the sync would add every indexer a second time.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_unreadable_mapping_adds_no_indexer_twice() {
    unreadable_stops_the_sync(
        "mapping",
        "UPDATE application_indexer_mapping SET remote_indexer_id = 'x'
         WHERE id = (SELECT MIN(id) FROM application_indexer_mapping)",
    )
    .await;
}

/// `ApplicationFactory.SyncEnabled()`: an application whose settings are not
/// valid is asked nothing and keeps its indexers; the others are synced.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_application_with_invalid_settings_is_not_synced() {
    let root = std::env::temp_dir().join(format!("unarr-prowlarr-invalid-app-{}", std::process::id()));
    let state = build_state(&root);
    let asked = holding_apps(&state).await;
    let mapped = || {
        state.db().call(|c| {
            Ok(c.query_row(
                "SELECT COUNT(*) FROM application_indexer_mapping m JOIN providers p ON p.id = m.app_id
                 WHERE p.kind = 'application' AND p.implementation = 'Radarr'",
                [],
                |r| r.get::<_, i64>(0),
            )?)
        })
    };
    let before = mapped().await.unwrap();
    assert!(before > 0);
    let broken = state
        .db()
        .call(|c| {
            Ok(c.execute(
                "UPDATE providers SET settings = json_set(settings, '$.syncCategories', json('[]'))
                 WHERE kind = 'application' AND implementation = 'Radarr'",
                [],
            )?)
        })
        .await
        .unwrap();
    assert_eq!(broken, 1);
    state
        .applications()
        .run_sync(true, chrono::Utc::now())
        .await
        .expect("the sync");
    let asked = asked.lock().unwrap().clone();
    let of = |app: &str| asked.iter().filter(|a| a.contains(app)).count();
    assert_eq!(of("radarr"), 0, "{asked:?}");
    assert!(of("sonarr") > 0 && of("lidarr") > 0, "{asked:?}");
    assert_eq!(mapped().await.unwrap(), before);
    let _ = std::fs::remove_dir_all(&root);
}

/// The indexer `id` alone, changed by `sql`, synced by force at full sync:
/// it stays in its three applications. Answers with what they were asked.
async fn stays_in_the_applications(id: i64, sql: &str) -> Vec<String> {
    let root = std::env::temp_dir().join(format!("unarr-prowlarr-stays-{id}-{}", std::process::id()));
    let state = build_state(&root);
    let asked = holding_apps(&state).await;
    // Nothing listens there: no indexer answers its capabilities.
    state
        .prowlarr()
        .set_upstream(Some("http://127.0.0.1:1".to_string()));
    let mapped = || {
        state.db().call(move |c| {
            Ok(c.query_row(
                "SELECT COUNT(*) FROM application_indexer_mapping WHERE indexer_id = ?1",
                [id],
                |r| r.get::<_, i64>(0),
            )?)
        })
    };
    let sql = format!(
        "DELETE FROM providers WHERE kind = 'indexer' AND id <> {id};
         DELETE FROM application_indexer_mapping WHERE indexer_id <> {id};
         UPDATE providers SET settings = {sql} WHERE kind = 'indexer' AND id = {id};"
    );
    state
        .db()
        .call(move |c| Ok(c.execute_batch(&sql)?))
        .await
        .unwrap();
    assert_eq!(mapped().await.unwrap(), 3, "in the three applications");
    state
        .applications()
        .run_sync(true, chrono::Utc::now())
        .await
        .expect("the sync");
    let asked = asked.lock().unwrap().clone();
    assert!(asked.iter().all(|a| a.starts_with("GET ")), "{asked:?}");
    assert_eq!(mapped().await.unwrap(), 3);
    let _ = std::fs::remove_dir_all(&root);
    asked
}

/// How many of `asked` read one indexer, and how many the schema.
fn read_of(asked: &[String]) -> (usize, usize) {
    let last = |a: &&String| a.rsplit('/').next().unwrap_or("").to_string();
    (
        asked.iter().filter(|a| last(a).parse::<i64>().is_ok()).count(),
        asked.iter().filter(|a| last(a) == "schema").count(),
    )
}

/// The definition cannot be read: as the original, each application is
/// asked for its schema, then the sync of that indexer fails.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_indexer_without_a_readable_definition_stays_in_the_applications() {
    let asked = stays_in_the_applications(9, "json_set(settings, '$.definitionFile', 'gone')").await;
    assert_eq!(read_of(&asked), (0, 3), "{asked:?}");
}

/// A Newznab server that does not answer, with no capabilities stored, has
/// no known categories: the original removes it, Unarr does not.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_indexer_without_known_categories_stays_in_the_applications() {
    let asked = stays_in_the_applications(1, "json_remove(settings, '$.capabilities')").await;
    assert_eq!(
        read_of(&asked),
        (3, 3),
        "each application was asked for it: {asked:?}"
    );
}
