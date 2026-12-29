//! Lidarr's `FingerprintingService` and `FpcalcCheck` (docs/phase-6-lidarr.md,
//! decisions 1, 2 and 6): `fpcalc` run on each file, external as ffprobe is
//! (`--fpcalc`/`UNARR_FPCALC`, else `fpcalc` on the `PATH`, as the original
//! looks for it on Linux), then one batched lookup at AcoustID, whose
//! recording ids join the identification's candidates and distance.

use std::collections::HashMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use serde::Deserialize;

use crate::mediafiles::mediainfo::probe_output;
use crate::metadata::Upstreams;
use crate::sync::Recover;

/// `FingerprintingService._acoustIdUrl`.
pub const ACOUSTID_URL: &str = "https://api.acoustid.org/v2/lookup";
/// Lidarr's own client key, sent as the original sends it (decision 6, A,
/// until the user agents are settled).
pub const ACOUSTID_CLIENT: &str = "QANd68ji1L";
/// `_fingerprintingTimeout`.
const FPCALC_TIMEOUT: Duration = Duration::from_secs(10);
/// The fingerprints are kept half an hour, by path.
const CACHE_TTL: Duration = Duration::from_secs(30 * 60);
/// The lookup's own timeout, five seconds as the original's.
const LOOKUP_TIMEOUT: Duration = Duration::from_secs(5);
/// Against a mock, a minute: a replay on a loaded machine can wait longer
/// than five seconds for its answer, and a lookup that times out imports
/// the files without their fingerprints.
const MOCK_LOOKUP_TIMEOUT: Duration = Duration::from_secs(60);
/// `WithRateLimit(0.334)`: a third of a second between lookups.
const RATE_LIMIT: Duration = Duration::from_millis(334);
/// `FpcalcCheck`'s floor.
pub const MIN_VERSION: (u32, u32, u32) = (1, 4, 3);

/// `AllowFingerprinting`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AllowFingerprinting {
    Never,
    NewFiles,
    AllFiles,
}

impl AllowFingerprinting {
    /// The `Config` value, the original's default when unset.
    pub fn parse(value: Option<&str>) -> AllowFingerprinting {
        match value.map(|v| v.trim().to_ascii_lowercase()).as_deref() {
            Some("never" | "0") => AllowFingerprinting::Never,
            Some("allfiles" | "2") => AllowFingerprinting::AllFiles,
            _ => AllowFingerprinting::NewFiles,
        }
    }

    /// The setting as the database holds it.
    pub fn load(conn: &rusqlite::Connection) -> anyhow::Result<AllowFingerprinting> {
        Ok(Self::parse(
            crate::store::config::config(conn, "AllowFingerprinting")?.as_deref(),
        ))
    }
}

/// `AcoustId`: what `fpcalc` gives for a file.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct AcoustId {
    pub duration: f64,
    pub fingerprint: String,
}

static OVERRIDE: Mutex<Option<PathBuf>> = Mutex::new(None);

/// Point fingerprinting at `path` (the daemon's `--fpcalc`, the tests).
pub fn set_fpcalc_path(path: Option<PathBuf>) {
    *OVERRIDE.lock().recover() = path;
}

/// The `fpcalc` binary: the override, `UNARR_FPCALC`, else the `PATH`'s.
pub fn fpcalc_path() -> PathBuf {
    if let Some(p) = OVERRIDE.lock().recover().clone() {
        return p;
    }
    std::env::var_os("UNARR_FPCALC")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("fpcalc"))
}

/// `fpcalc` as found: its path, version and arguments.
#[derive(Debug, Clone, PartialEq)]
pub struct Fpcalc {
    pub path: PathBuf,
    /// `None` when `-version` failed or named no `x.y.z`.
    pub version: Option<(u32, u32, u32)>,
    pub args: Vec<&'static str>,
}

/// The first `\d\.\d\.\d` of `-version`'s output.
pub fn parse_version(output: &str) -> Option<(u32, u32, u32)> {
    let b = output.as_bytes();
    (0..b.len().saturating_sub(4)).find_map(|i| {
        let w = &b[i..i + 5];
        (w[0].is_ascii_digit()
            && w[1] == b'.'
            && w[2].is_ascii_digit()
            && w[3] == b'.'
            && w[4].is_ascii_digit())
        .then(|| ((w[0] - b'0') as u32, (w[2] - b'0') as u32, (w[4] - b'0') as u32))
    })
}

/// `GetFpcalcArgs`: JSON from 1.4.0, errors ignored from 1.4.3.
fn args_for(version: Option<(u32, u32, u32)>) -> Vec<&'static str> {
    let mut args = Vec::new();
    if let Some(v) = version {
        if v >= (1, 4, 0) {
            args.push("-json");
        }
        if v >= MIN_VERSION {
            args.push("-ignore-errors");
        }
    }
    args
}

impl Fpcalc {
    /// `GetFpcalcPath` and `GetFpcalcVersion`: `None` when the binary does
    /// not start.
    pub fn detect() -> Option<Fpcalc> {
        let path = fpcalc_path();
        let child = Command::new(&path)
            .arg("-version")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .ok()?;
        let version = match probe_output(child, "fpcalc", Instant::now() + FPCALC_TIMEOUT) {
            Ok(Some(output)) if output.status.success() => {
                parse_version(&String::from_utf8_lossy(&output.stdout))
            }
            _ => {
                tracing::warn!("Could not get fpcalc version (may be known issue with fpcalc v1.4)");
                None
            }
        };
        Some(Fpcalc {
            path,
            args: args_for(version),
            version,
        })
    }

    /// `ParseFpcalcOutput`.
    pub fn parse_output(&self, output: &str) -> Option<AcoustId> {
        if output.trim().is_empty() {
            return None;
        }
        if self.args.contains(&"-json") {
            return serde_json::from_str(output.trim()).ok();
        }
        // `DURATION=…` and `FINGERPRINT=…` lines.
        let mut duration = None;
        let mut fingerprint = None;
        for line in output.lines() {
            if let Some(d) = line.strip_prefix("DURATION=") {
                duration = d.trim().parse::<f64>().ok();
            } else if let Some(f) = line.strip_prefix("FINGERPRINT=") {
                fingerprint = Some(f.split_whitespace().next().unwrap_or("").to_string());
            }
        }
        Some(AcoustId {
            duration: duration?,
            fingerprint: fingerprint.filter(|f| !f.is_empty())?,
        })
    }

    /// `GetFingerprintUncached`: `fpcalc` on the file, ten seconds at most.
    pub fn fingerprint_uncached(&self, file: &Path) -> Option<AcoustId> {
        if !file.exists() {
            return None;
        }
        let child = Command::new(&self.path)
            .args(&self.args)
            .arg(file)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .ok()?;
        let output = match probe_output(child, "fpcalc", Instant::now() + FPCALC_TIMEOUT) {
            Ok(Some(output)) => output,
            Ok(None) => {
                tracing::warn!("fpcalc timed out.");
                return None;
            }
            Err(e) => {
                tracing::warn!("fpcalc error: {e}");
                return None;
            }
        };
        if !output.status.success() {
            tracing::warn!("fpcalc error: {}", String::from_utf8_lossy(&output.stderr));
            return None;
        }
        self.parse_output(&String::from_utf8_lossy(&output.stdout))
    }
}

static DETECTED: Mutex<Option<(PathBuf, Option<Fpcalc>)>> = Mutex::new(None);

/// `fpcalc` as the service found it: detected once per path, as the
/// original detects it once at start.
pub fn detected() -> Option<Fpcalc> {
    let path = fpcalc_path();
    let mut d = DETECTED.lock().recover();
    if let Some((p, found)) = d.as_ref() {
        if *p == path {
            return found.clone();
        }
    }
    let found = Fpcalc::detect();
    *d = Some((path, found.clone()));
    found
}

type CacheMap = HashMap<PathBuf, (Instant, Option<AcoustId>)>;
static CACHE: Mutex<Option<CacheMap>> = Mutex::new(None);

impl Fpcalc {
    /// `GetFingerprint`: cached half an hour by path.
    pub fn fingerprint(&self, file: &Path) -> Option<AcoustId> {
        if let Some(map) = CACHE.lock().recover().as_ref() {
            if let Some((at, id)) = map.get(file) {
                if at.elapsed() < CACHE_TTL {
                    return id.clone();
                }
            }
        }
        let id = self.fingerprint_uncached(file);
        CACHE
            .lock()
            .recover()
            .get_or_insert_with(HashMap::new)
            .insert(file.to_path_buf(), (Instant::now(), id.clone()));
        id
    }
}

/// `FpcalcCheck`: what the health page says of fingerprinting.
pub fn health_message(
    setting: AllowFingerprinting,
    fpcalc: Option<&Fpcalc>,
) -> Option<(&'static str, &'static str)> {
    if setting == AllowFingerprinting::Never {
        return None;
    }
    let Some(fpcalc) = fpcalc else {
        return Some((
            "fpcalc could not be found. Audio fingerprinting disabled.",
            "#fpcalc-missing",
        ));
    };
    match fpcalc.version {
        Some(v) if v >= MIN_VERSION => None,
        _ => Some((
            "You have an old version of fpcalc. Please upgrade to 1.4.3 or newer.",
            "#fpcalc-upgrade",
        )),
    }
}

/// `GenerateRequest`'s form, before it is compressed.
pub fn request_form(fingerprints: &[&AcoustId]) -> String {
    let mut s = format!("client={ACOUSTID_CLIENT}&format=json&meta=recordingids&batch=1");
    for (i, id) in fingerprints.iter().enumerate() {
        // `{Duration:F0}`: rounded half away from zero.
        s.push_str(&format!(
            "&duration.{i}={:.0}&fingerprint.{i}={}",
            id.duration.round(),
            id.fingerprint
        ));
    }
    s
}

/// `LookupResponse`.
#[derive(Debug, Clone, Deserialize)]
pub struct LookupResponse {
    #[serde(default)]
    pub status: Option<String>,
    #[serde(default)]
    pub error: Option<LookupError>,
    #[serde(default)]
    pub fingerprints: Vec<LookupResultListItem>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct LookupError {
    #[serde(default)]
    pub message: Option<String>,
    #[serde(default)]
    pub code: i64,
}

#[derive(Debug, Clone, Deserialize)]
pub struct LookupResultListItem {
    /// A number, or a number in a string as AcoustID writes it; Json.NET
    /// reads both.
    #[serde(default, deserialize_with = "lenient_index")]
    pub index: usize,
    #[serde(default)]
    pub results: Vec<LookupResult>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct LookupResult {
    #[serde(default)]
    pub id: Option<String>,
    #[serde(default)]
    pub score: f64,
    #[serde(default)]
    pub recordings: Option<Vec<RecordingResult>>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct RecordingResult {
    pub id: String,
}

fn lenient_index<'de, D: serde::Deserializer<'de>>(d: D) -> Result<usize, D::Error> {
    use serde::de::Error;
    match serde_json::Value::deserialize(d)? {
        serde_json::Value::Number(n) => n
            .as_u64()
            .map(|v| v as usize)
            .ok_or_else(|| D::Error::custom("index")),
        serde_json::Value::String(s) => s.trim().parse().map_err(D::Error::custom),
        _ => Err(D::Error::custom("index")),
    }
}

/// `AcoustIdErrorCode.TooManyRequests`.
const TOO_MANY_REQUESTS: i64 = 14;

static LAST_LOOKUP: Mutex<Option<Instant>> = Mutex::new(None);

/// The AcoustID client.
#[derive(Clone)]
pub struct AcoustIdClient {
    pub client: reqwest::Client,
    pub upstreams: Upstreams,
}

impl AcoustIdClient {
    async fn wait_rate_limit() {
        let wait = {
            let mut last = LAST_LOOKUP.lock().recover();
            let now = Instant::now();
            let wait = last
                .map(|l| RATE_LIMIT.saturating_sub(now.duration_since(l)))
                .unwrap_or_default();
            *last = Some(now + wait);
            wait
        };
        if !wait.is_zero() {
            tokio::time::sleep(wait).await;
        }
    }

    /// `GetResponse`: the lookup, retried on AcoustID's rate limit (three
    /// times, a second apart) and on a body that is not JSON; `None` on
    /// any other failure, which the original logs and goes on from.
    pub async fn get_response(&self, form: &str) -> Option<LookupResponse> {
        let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
        gz.write_all(form.as_bytes()).ok()?;
        let body = gz.finish().ok()?;
        let mut retry = 3;
        loop {
            Self::wait_rate_limit().await;
            let sent = self
                .client
                .post(self.upstreams.url(ACOUSTID_URL))
                .header(reqwest::header::CONTENT_ENCODING, "gzip")
                .header(reqwest::header::CONTENT_TYPE, "application/x-www-form-urlencoded")
                .timeout(if self.upstreams.is_mock() {
                    MOCK_LOOKUP_TIMEOUT
                } else {
                    LOOKUP_TIMEOUT
                })
                .body(body.clone())
                .send()
                .await;
            let response = match sent {
                Ok(r) => r,
                Err(e) => {
                    tracing::warn!(error = %e, "AcoustId API lookup failed");
                    return None;
                }
            };
            let status = response.status();
            let text = crate::http::read_text(response, crate::http::MAX_RESPONSE_BYTES)
                .await
                .ok()?;
            if text.trim_start().starts_with('<') {
                tracing::warn!("AcoustId API gave invalid response");
                if retry > 0 {
                    retry -= 1;
                    continue;
                }
                return None;
            }
            let parsed: Option<LookupResponse> = serde_json::from_str(&text).ok();
            let failed =
                !status.is_success() || parsed.as_ref().is_some_and(|r| r.status.as_deref() != Some("ok"));
            if failed {
                match parsed.as_ref().and_then(|r| r.error.as_ref()) {
                    Some(e) if e.code == TOO_MANY_REQUESTS && retry > 0 => {
                        retry -= 1;
                        tokio::time::sleep(Duration::from_secs(1)).await;
                        continue;
                    }
                    Some(e) => tracing::debug!(
                        "Webservice error {}: {}",
                        e.code,
                        e.message.as_deref().unwrap_or("")
                    ),
                    None => tracing::warn!("HTTP Error - {status}"),
                }
                return None;
            }
            return parsed;
        }
    }

    /// `Lookup(files, threshold)`: the recording ids above the threshold
    /// for each fingerprinted file, by its index in `fingerprints`; a file
    /// with no fingerprint or no result is left `None`.
    pub async fn lookup(
        &self,
        fingerprints: &[Option<AcoustId>],
        threshold: f64,
    ) -> Vec<Option<Vec<String>>> {
        let mut out = vec![None; fingerprints.len()];
        let present: Vec<(usize, &AcoustId)> = fingerprints
            .iter()
            .enumerate()
            .filter_map(|(i, f)| f.as_ref().map(|f| (i, f)))
            .collect();
        if present.is_empty() {
            return out;
        }
        let form = request_form(&present.iter().map(|(_, f)| *f).collect::<Vec<_>>());
        let Some(response) = self.get_response(&form).await else {
            return out;
        };
        apply_response(
            &response,
            &present.iter().map(|(i, _)| *i).collect::<Vec<_>>(),
            threshold,
            &mut out,
        );
        tracing::debug!("Fingerprinting complete.");
        out
    }
}

/// `ParseResponse`: each answer's recordings with a score above the
/// threshold, distinct, in their order.
pub fn apply_response(
    response: &LookupResponse,
    indices: &[usize],
    threshold: f64,
    out: &mut [Option<Vec<String>>],
) {
    for file in &response.fingerprints {
        if file.results.is_empty() {
            tracing::debug!("No results for given fingerprint.");
            continue;
        }
        let mut ids: Vec<String> = Vec::new();
        for r in file.results.iter().filter(|r| r.score > threshold) {
            for rec in r.recordings.iter().flatten() {
                if !ids.contains(&rec.id) {
                    ids.push(rec.id.clone());
                }
            }
        }
        if let Some(target) = indices.get(file.index).and_then(|i| out.get_mut(*i)) {
            *target = Some(ids);
        }
    }
}

#[cfg(test)]
mod tests;
