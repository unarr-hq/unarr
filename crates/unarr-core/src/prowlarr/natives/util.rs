//! What the native classes share from `NzbDrone.Common`: `HttpUri`'s
//! path and query building, a `NameValueCollection`, the search terms as
//! `SearchCriteriaBase` sanitises them, and typed reads of JSON answers
//! as Newtonsoft (`Json.Deserialize`) and System.Text.Json (`STJson`)
//! fill the classes' models.

use chrono::{DateTime, FixedOffset, NaiveDate, NaiveDateTime, TimeZone, Utc};
use serde_json::Value;

use crate::prowlarr::cardigann::budget;
use crate::prowlarr::cardigann::http::{self, Method, Request};
use crate::prowlarr::natives::ParseError;
use crate::prowlarr::release::Release;
use crate::prowlarr::search::Criteria;

pub use crate::indexers::request::escape_data_string;
pub use crate::prowlarr::cardigann::engine::html_decode;

/// `HttpAccept`.
pub const ACCEPT_JSON: &str = "application/json";
pub const ACCEPT_RSS: &str = "application/rss+xml, text/rss+xml, application/xml, text/xml";
pub const ACCEPT_HTML: &str = "text/html";

/// `new IndexerRequest(url, accept)`: a `GET` that follows redirects (a
/// production build's `HttpRequest`).
pub fn indexer_request(url: &str, accept: Option<&str>) -> Request {
    let mut r = Request::new(Method::Get, url);
    r.allow_auto_redirect = true;
    if let Some(a) = accept {
        r.set_header("Accept", Some(a));
    }
    r
}

/// `new HttpRequestBuilder(url).Build()` with a method: no redirect.
pub fn built_request(method: Method, url: &str) -> Request {
    Request::new(method, url)
}

// --- the releases of an answer

/// Most the releases read from one answer may hold in memory: the classes
/// that write a group's texts in each of its releases can make far more of
/// an answer than its size. A thousand releases take one or two MiB.
const MAX_RELEASES_BYTES: usize = 128 * 1024 * 1024;

/// The releases read from an answer, up to [`MAX_RELEASES_BYTES`] and to
/// the step's deadline.
#[derive(Default)]
pub struct Releases {
    pub list: Vec<Release>,
    bytes: usize,
}

impl Releases {
    pub fn push(&mut self, release: Release) -> Result<(), ParseError> {
        if budget::passed() {
            return Err(ParseError::Other(budget::EXPIRED.into()));
        }
        self.bytes += release.memory();
        if self.bytes > MAX_RELEASES_BYTES {
            return Err(ParseError::Other(budget::TOO_LARGE.into()));
        }
        self.list.push(release);
        Ok(())
    }
}

// --- HttpUri

/// `HttpUri`'s parts, as its pattern splits a link.
struct Parts<'a> {
    scheme: &'a str,
    host: &'a str,
    port: Option<&'a str>,
    path: &'a str,
    query: &'a str,
    fragment: &'a str,
}

fn split(uri: &str) -> Parts<'_> {
    let (rest, fragment) = uri.split_once('#').unwrap_or((uri, ""));
    let (rest, query) = rest.split_once('?').unwrap_or((rest, ""));
    let (scheme, rest) = match rest.find("://") {
        Some(i) => (&rest[..i], &rest[i + 1..]),
        None => ("", rest),
    };
    let (host, port, path) = match rest.strip_prefix("//") {
        Some(after) => {
            let end = after.find('/').unwrap_or(after.len());
            let authority = &after[..end];
            let (host, port) = match authority.rsplit_once(':') {
                Some((h, p)) if !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()) => (h, Some(p)),
                _ => (authority, None),
            };
            (host, port, &after[end..])
        }
        None => ("", None, rest),
    };
    Parts {
        scheme,
        host,
        port,
        path,
        query,
        fragment,
    }
}

fn build(p: &Parts<'_>, path: &str, query: &str) -> String {
    let mut out = String::new();
    if !p.scheme.trim().is_empty() {
        out.push_str(p.scheme);
        out.push(':');
    }
    if !p.host.trim().is_empty() {
        out.push_str("//");
        out.push_str(p.host);
        if let Some(port) = p.port {
            out.push(':');
            // `int.Parse` of the port, written back.
            let digits = port.trim_start_matches('0');
            out.push_str(if digits.is_empty() { "0" } else { digits });
        }
    }
    if !path.trim().is_empty() {
        if !p.host.trim().is_empty() || path.starts_with('/') {
            out.push('/');
        }
        out.push_str(path.trim_start_matches('/'));
    }
    if !query.trim().is_empty() {
        out.push('?');
        out.push_str(query);
    }
    if !p.fragment.trim().is_empty() {
        out.push('#');
        out.push_str(p.fragment);
    }
    out
}

/// `new HttpUri(base).CombinePath(path).FullUri`.
pub fn combine_path(base: &str, path: &str) -> String {
    let p = split(base);
    let joined = if path.trim().is_empty() {
        p.path.to_string()
    } else if p.path.trim().is_empty() {
        path.to_string()
    } else {
        format!(
            "{}/{}",
            p.path.trim_end_matches('/'),
            path.trim_start_matches('/')
        )
    };
    build(&p, &joined, p.query)
}

/// `HttpUri.AddQueryParam`: `key=value`, both escaped as
/// `Uri.EscapeDataString`.
pub fn add_query_param(url: &str, key: &str, value: &str) -> String {
    let p = split(url);
    let pair = format!("{}={}", escape_data_string(key), escape_data_string(value));
    let query = if p.query.trim().is_empty() {
        pair
    } else {
        format!("{}&{pair}", p.query)
    };
    build(&p, p.path, &query)
}

/// `HttpUri.AddQueryParams`.
pub fn add_query_params(url: &str, pairs: &[(String, String)]) -> String {
    let p = split(url);
    let mut query = p.query.to_string();
    for (k, v) in pairs {
        if !query.is_empty() {
            query.push('&');
        }
        query.push_str(&escape_data_string(k));
        query.push('=');
        query.push_str(&escape_data_string(v));
    }
    build(&p, p.path, &query)
}

// --- NameValueCollection

/// A `NameValueCollection`: `Set` replaces, `Add` joins with a comma.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Nvc(pub Vec<(String, String)>);

impl Nvc {
    pub fn new() -> Nvc {
        Nvc(Vec::new())
    }

    pub fn of(pairs: &[(&str, &str)]) -> Nvc {
        let mut n = Nvc::new();
        for (k, v) in pairs {
            n.add(k, *v);
        }
        n
    }

    pub fn set(&mut self, key: &str, value: impl Into<String>) {
        let value = value.into();
        match self.0.iter_mut().find(|(k, _)| k.eq_ignore_ascii_case(key)) {
            Some(slot) => slot.1 = value,
            None => self.0.push((key.to_string(), value)),
        }
    }

    pub fn add(&mut self, key: &str, value: impl Into<String>) {
        let value = value.into();
        match self.0.iter_mut().find(|(k, _)| k.eq_ignore_ascii_case(key)) {
            Some(slot) => {
                slot.1.push(',');
                slot.1.push_str(&value);
            }
            None => self.0.push((key.to_string(), value)),
        }
    }

    pub fn get(&self, key: &str) -> Option<&str> {
        self.0
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(key))
            .map(|(_, v)| v.as_str())
    }

    /// `GetQueryString()`: `key=UrlEncode(value)` (UTF-8).
    pub fn query_string(&self) -> String {
        http::query_string(&self.0, encoding_rs::UTF_8, "&")
    }

    /// `GetQueryString(duplicateKeysIfMulti: true)`: a joined value as one
    /// pair per part.
    pub fn query_string_multi(&self) -> String {
        let mut pairs = Vec::new();
        for (k, v) in &self.0 {
            for part in v.split(',') {
                pairs.push((k.clone(), part.to_string()));
            }
        }
        http::query_string(&pairs, encoding_rs::UTF_8, "&")
    }
}

// --- .NET regular expressions

/// A pattern compiled once (`[GeneratedRegex]`), with .NET's syntax.
pub type Re = std::sync::LazyLock<fancy_regex::Regex>;

pub fn regex(pattern: &str) -> fancy_regex::Regex {
    fancy_regex::Regex::new(pattern).expect("a valid pattern")
}

/// `Regex.IsMatch`.
pub fn is_match(re: &fancy_regex::Regex, text: &str) -> bool {
    re.is_match(text).unwrap_or(false)
}

/// `Regex.Replace`.
pub fn replace_all(re: &fancy_regex::Regex, text: &str, with: &str) -> String {
    re.replace_all(text, with).into_owned()
}

/// The first group of the first match, `Groups[n].Value`.
pub fn group(re: &fancy_regex::Regex, text: &str, n: usize) -> Option<String> {
    re.captures(text)
        .ok()
        .flatten()
        .and_then(|c| c.get(n).map(|m| m.as_str().to_string()))
}

// --- JSON bodies

/// `ToJson()` of a model or a dictionary: Newtonsoft's indented text, the
/// properties in the order given (two spaces of indent).
pub fn indented_json(properties: &[(&str, Value)]) -> String {
    if properties.is_empty() {
        return "{}".into();
    }
    let mut out = String::from("{\n");
    for (i, (k, v)) in properties.iter().enumerate() {
        let value = serde_json::to_string_pretty(v)
            .unwrap_or_default()
            .replace('\n', "\n  ");
        out.push_str(&format!("  {}: {value}", Value::String(k.to_string())));
        out.push_str(if i + 1 < properties.len() { ",\n" } else { "\n" });
    }
    out.push('}');
    out
}

/// A JSON object's string properties in the order written (the models'
/// `Dictionary<string, string>`, which keeps it); `None` when the text is
/// not an object.
pub fn ordered_strings(text: &str) -> Option<Vec<(String, String)>> {
    struct Pairs(Vec<(String, String)>);
    impl<'de> serde::Deserialize<'de> for Pairs {
        fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
            struct V;
            impl<'de> serde::de::Visitor<'de> for V {
                type Value = Pairs;
                fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                    f.write_str("an object")
                }
                fn visit_map<A: serde::de::MapAccess<'de>>(self, mut map: A) -> Result<Pairs, A::Error> {
                    let mut out = Vec::new();
                    while let Some((k, v)) = map.next_entry::<String, Value>()? {
                        let v = match v {
                            Value::String(s) => s,
                            Value::Null => String::new(),
                            other => other.to_string(),
                        };
                        out.push((k, v));
                    }
                    Ok(Pairs(out))
                }
            }
            d.deserialize_map(V)
        }
    }
    serde_json::from_str::<Pairs>(text).ok().map(|p| p.0)
}

// --- search terms

/// `SearchCriteriaBase.SanitizedSearchTerm`: dashes made one `-`, quotes
/// one `'`, then only letters, digits, spaces and a few signs kept.
pub fn sanitized(term: Option<&str>) -> String {
    let mut out = String::new();
    let mut in_dashes = false;
    for c in term.unwrap_or("").chars() {
        if is_dash(c) {
            if !in_dashes {
                out.push('-');
            }
            in_dashes = true;
            continue;
        }
        in_dashes = false;
        let c = if matches!(c, '\u{60}' | '\u{b4}' | '\u{2018}' | '\u{2019}') {
            '\''
        } else {
            c
        };
        if c.is_alphanumeric()
            || c.is_whitespace()
            || matches!(
                c,
                '.' | '_' | '(' | ')' | '@' | '/' | '\'' | '[' | ']' | '+' | '%' | '-'
            )
        {
            out.push(c);
        }
    }
    out
}

/// `\p{Pd}`.
pub fn is_dash(c: char) -> bool {
    matches!(
        c,
        '\u{2d}' | '\u{58a}' | '\u{5be}' | '\u{1400}' | '\u{1806}' | '\u{2010}'
            ..='\u{2015}'
                | '\u{2e17}'
                | '\u{2e1a}'
                | '\u{2e3a}'
                | '\u{2e3b}'
                | '\u{2e40}'
                | '\u{2e5d}'
                | '\u{301c}'
                | '\u{3030}'
                | '\u{30a0}'
                | '\u{fe31}'
                | '\u{fe32}'
                | '\u{fe58}'
                | '\u{fe63}'
                | '\u{ff0d}'
                | '\u{10ead}'
    )
}

/// `TvSearchCriteria.SanitizedTvSearchString`.
pub fn sanitized_tv(c: &Criteria) -> String {
    format!("{} {}", sanitized(c.search_term.as_deref()), episode_string(c))
        .trim()
        .to_string()
}

/// `DateTime.TryParseExact($"{Season} {Episode}", "yyyy MM/dd")`: the
/// date of a daily episode.
pub fn daily_date(c: &Criteria) -> Option<chrono::NaiveDate> {
    let season = c.season?;
    let episode = c.episode.as_deref()?;
    let year = season.to_string();
    let (m, d) = episode.split_once('/')?;
    if year.len() != 4
        || m.len() != 2
        || d.len() != 2
        || !(m.bytes().chain(d.bytes()).all(|b| b.is_ascii_digit()))
    {
        return None;
    }
    chrono::NaiveDate::from_ymd_opt(season, m.parse().ok()?, d.parse().ok()?)
}

/// `TvSearchCriteria.EpisodeSearchString`.
pub fn episode_string(c: &Criteria) -> String {
    crate::prowlarr::cardigann::engine::episode_search_string(c)
}

/// The sanitised term of a search, by its kind: the TV string for a TV
/// search, the term otherwise.
pub fn sanitized_of(c: &Criteria) -> String {
    match c.kind {
        crate::prowlarr::search::Kind::Tv => sanitized_tv(c),
        _ => sanitized(c.search_term.as_deref()),
    }
}

/// `IndexerBase.FilterReleasesByQuery`: for a search with a term, the
/// releases whose title or description holds a term of it (two when it
/// has more than one), short and common words left out.
pub fn filter_by_query(
    releases: Vec<crate::prowlarr::release::Release>,
    criteria: &Criteria,
) -> Vec<crate::prowlarr::release::Release> {
    if criteria.is_rss() || criteria.is_id_search() {
        return releases;
    }
    const COMMON: [&str; 4] = ["and", "the", "an", "of"];
    static SPLIT: Re = Re::new(|| regex(r"[^\w]+"));
    let term = criteria.search_term.clone().unwrap_or_default();
    let terms: Vec<String> = SPLIT
        .split(&term)
        .filter_map(Result::ok)
        .filter(|t| {
            !t.trim().is_empty() && t.chars().count() > 1 && !COMMON.iter().any(|c| c.eq_ignore_ascii_case(t))
        })
        .map(str::to_lowercase)
        .collect();
    releases
        .into_iter()
        .filter(|r| {
            let hits = terms
                .iter()
                .filter(|t| {
                    r.title
                        .as_deref()
                        .is_some_and(|x| x.to_lowercase().contains(t.as_str()))
                        || r.description
                            .as_deref()
                            .is_some_and(|x| x.to_lowercase().contains(t.as_str()))
                })
                .count();
            if terms.len() > 1 {
                hits > 1
            } else {
                hits > 0
            }
        })
        .collect()
}

fn nonblank(s: &Option<String>) -> Option<&str> {
    s.as_deref().filter(|v| !v.trim().is_empty())
}

/// `string.IsNotNullOrWhiteSpace` of an optional text.
pub fn is_set(s: &Option<String>) -> bool {
    nonblank(s).is_some()
}

// --- JSON as the models read it

/// An answer's JSON, a byte order mark skipped as the serializers skip it.
pub fn json_of(data: &[u8]) -> Result<Value, String> {
    let data = data.strip_prefix(b"\xef\xbb\xbf").unwrap_or(data);
    serde_json::from_slice(data).map_err(|e| e.to_string())
}

/// A property, by its exact name, else ignoring case (both serializers).
pub fn prop<'a>(v: &'a Value, name: &str) -> Option<&'a Value> {
    let obj = v.as_object()?;
    obj.get(name)
        .or_else(|| {
            obj.iter()
                .find(|(k, _)| k.eq_ignore_ascii_case(name))
                .map(|(_, v)| v)
        })
        .filter(|v| !v.is_null())
}

/// A `string` property: a number's text as it was written.
pub fn text(v: &Value, name: &str) -> Option<String> {
    match prop(v, name)? {
        Value::String(s) => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        Value::Bool(b) => Some(if *b { "True" } else { "False" }.into()),
        _ => None,
    }
}

/// An `int` or `long` property, `0` when missing; a numeric string read.
pub fn int(v: &Value, name: &str) -> i64 {
    opt_int(v, name).unwrap_or(0)
}

/// An `int?` or `long?` property.
pub fn opt_int(v: &Value, name: &str) -> Option<i64> {
    match prop(v, name)? {
        Value::Number(n) => n.as_i64().or_else(|| n.as_f64().map(|f| f.round() as i64)),
        Value::String(s) => s.trim().parse().ok(),
        Value::Bool(b) => Some(*b as i64),
        _ => None,
    }
}

/// A `double` property.
pub fn float(v: &Value, name: &str) -> Option<f64> {
    match prop(v, name)? {
        Value::Number(n) => n.as_f64(),
        Value::String(s) => s.trim().parse().ok(),
        _ => None,
    }
}

/// A `bool` property: `false` when missing; a number other than zero, or
/// the text `true`, is true.
pub fn flag(v: &Value, name: &str) -> bool {
    match prop(v, name) {
        Some(Value::Bool(b)) => *b,
        Some(Value::Number(n)) => n.as_f64().is_some_and(|f| f != 0.0),
        Some(Value::String(s)) => {
            s.trim().eq_ignore_ascii_case("true") || s.trim().parse::<f64>().is_ok_and(|f| f != 0.0)
        }
        _ => false,
    }
}

/// An array property's items.
pub fn items<'a>(v: &'a Value, name: &str) -> &'a [Value] {
    prop(v, name)
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or(&[])
}

/// A `List<string>` property.
pub fn texts(v: &Value, name: &str) -> Vec<String> {
    items(v, name)
        .iter()
        .filter_map(|i| match i {
            Value::String(s) => Some(s.clone()),
            Value::Number(n) => Some(n.to_string()),
            _ => None,
        })
        .collect()
}

/// `DateTime.Parse` of the forms the sites write: an ISO 8601 date and
/// time (`T` or a space between them), a date alone, or US
/// `MM/dd/yyyy HH:mm:ss`; the wall clock, and the offset when one is
/// written.
pub fn parse_date_text(s: &str) -> Option<(NaiveDateTime, Option<FixedOffset>)> {
    let s = s.trim();
    if let Ok(dt) = DateTime::parse_from_rfc3339(s) {
        return Some((dt.naive_local(), Some(*dt.offset())));
    }
    // One `Z`, or one offset after a space-separated time
    // (`2023-01-01 10:00:00 +02:00`), then the wall clock: no more than
    // one suffix is taken off, whatever the text repeats.
    if let Some(head) = s.strip_suffix('Z').or_else(|| s.strip_suffix('z')) {
        if let Some(naive) = wall_clock(head) {
            return Some((naive, Some(FixedOffset::east_opt(0)?)));
        }
    }
    let b = s.as_bytes();
    if b.len() > 6 && matches!(b[b.len() - 6], b'+' | b'-') && b[b.len() - 3] == b':' {
        let sign = if b[b.len() - 6] == b'-' { -1 } else { 1 };
        let h: Option<i32> = s.get(b.len() - 5..b.len() - 3).and_then(|t| t.parse().ok());
        let m: Option<i32> = s.get(b.len() - 2..).and_then(|t| t.parse().ok());
        if let (Some(h), Some(m), Some(head)) = (h, m, s.get(..b.len() - 6)) {
            if let (Some(off), Some(naive)) = (
                FixedOffset::east_opt(sign * (h * 3600 + m * 60)),
                wall_clock(head.trim()),
            ) {
                return Some((naive, Some(off)));
            }
        }
    }
    wall_clock(s).map(|n| (n, None))
}

/// The date and time of a text written without a zone.
fn wall_clock(s: &str) -> Option<NaiveDateTime> {
    for f in [
        "%Y-%m-%dT%H:%M:%S%.f",
        "%Y-%m-%d %H:%M:%S%.f",
        "%Y-%m-%dT%H:%M",
        "%Y-%m-%d %H:%M",
        "%m/%d/%Y %H:%M:%S",
        "%m/%d/%Y %I:%M:%S %p",
    ] {
        if let Ok(n) = NaiveDateTime::parse_from_str(s, f) {
            return Some(n);
        }
    }
    for f in ["%Y-%m-%d", "%m/%d/%Y"] {
        if let Ok(d) = NaiveDate::parse_from_str(s, f) {
            return d.and_hms_opt(0, 0, 0);
        }
    }
    None
}

/// A `DateTime` property as Newtonsoft fills it with
/// `DateTimeZoneHandling.Utc`: a written offset converted to UTC, none
/// read as UTC.
pub fn json_date(v: &Value, name: &str) -> Option<DateTime<Utc>> {
    let s = text(v, name)?;
    utc_of_text(&s)
}

/// The text of a date read as Newtonsoft reads it into a UTC `DateTime`.
pub fn utc_of_text(s: &str) -> Option<DateTime<Utc>> {
    let (naive, offset) = parse_date_text(s)?;
    Some(match offset {
        Some(o) => o.from_local_datetime(&naive).single()?.with_timezone(&Utc),
        None => Utc.from_utc_datetime(&naive),
    })
}

/// `new DateTimeOffset(DateTime.SpecifyKind(t, Unspecified), offset).UtcDateTime`:
/// the wall clock read at a fixed offset.
pub fn at_offset(t: DateTime<Utc>, hours: i32) -> Option<DateTime<Utc>> {
    let off = FixedOffset::east_opt(hours * 3600)?;
    Some(
        off.from_local_datetime(&t.naive_utc())
            .single()?
            .with_timezone(&Utc),
    )
}

/// `DateTime.Parse(text)` then `ToUniversalTime()`: a written offset
/// converted, none read in the machine's zone.
pub fn local_to_utc(s: &str) -> Option<DateTime<Utc>> {
    let (naive, offset) = parse_date_text(s)?;
    let off = match offset {
        Some(o) => o,
        None => *crate::prowlarr::cardigann::dates_now().offset(),
    };
    Some(off.from_local_datetime(&naive).single()?.with_timezone(&Utc))
}

/// `DateTimeOffset.FromUnixTimeSeconds(n).UtcDateTime`.
pub fn from_unix(seconds: i64) -> Option<DateTime<Utc>> {
    Utc.timestamp_opt(seconds, 0).single()
}

/// `long.Parse` and `int.Parse` of a model's text: the whole page fails
/// on a text that is not a number, as the original's exception.
pub fn parse_long(s: Option<&str>) -> Result<i64, crate::prowlarr::natives::ParseError> {
    let s = s.ok_or_else(|| {
        crate::prowlarr::natives::ParseError::Other("Value cannot be null. (Parameter 's')".into())
    })?;
    s.trim().parse::<i64>().map_err(|_| {
        crate::prowlarr::natives::ParseError::Other(format!(
            "The input string '{s}' was not in a correct format."
        ))
    })
}

// --- what the scrapers share

/// `DateTime.ParseExact(text, format, InvariantCulture)` with .NET's
/// format: the wall clock, read as UTC (the machine's zone where the
/// original runs, a fixed offset); the exception's message otherwise.
pub fn parse_exact(text: &str, format: &str) -> Result<DateTime<Utc>, ParseError> {
    use crate::prowlarr::cardigann::{dates, dates_now};
    dates::parse_exact(text, format, dates_now())
        .map(|d| Utc.from_utc_datetime(&d.naive()))
        .map_err(|e| ParseError::Other(e.to_string()))
}

/// A wall clock of kind `Local` (`SpecifyKind(.., Local)`), in UTC.
pub fn local_wall(t: DateTime<Utc>) -> DateTime<Utc> {
    let offset = *crate::prowlarr::cardigann::dates_now().offset();
    offset
        .from_local_datetime(&t.naive_utc())
        .single()
        .map(|d| d.with_timezone(&Utc))
        .unwrap_or(t)
}

/// `DateTimeUtil.FromTimeAgo(text)`, in UTC.
pub fn time_ago(text: &str) -> Result<DateTime<Utc>, ParseError> {
    use crate::prowlarr::cardigann::{dates, dates_now};
    let d = dates::from_time_ago(text, dates_now()).map_err(|e| ParseError::Other(e.to_string()))?;
    Ok(Utc.from_utc_datetime(&d.to_universal_time().naive()))
}

/// `ParseUtil.CoerceInt`.
pub fn coerce_int(text: &str) -> Result<i32, ParseError> {
    crate::prowlarr::cardigann::parseutil::coerce_int(text).map_err(ParseError::Other)
}

/// `ParseUtil.GetBytes`.
pub fn get_bytes(text: &str) -> Result<i64, ParseError> {
    crate::prowlarr::cardigann::parseutil::get_bytes(text).map_err(ParseError::Other)
}

/// A text the original reads with no null check: missing, its exception.
pub fn present(text: Option<String>) -> Result<String, ParseError> {
    text.ok_or_else(|| ParseError::Other("Value cannot be null. (Parameter 's')".into()))
}

/// [`coerce_int`] of a text the original reads with no null check.
pub fn int_of(text: Option<String>) -> Result<i32, ParseError> {
    coerce_int(&present(text)?)
}

/// [`get_bytes`] of a text the original reads with no null check.
pub fn bytes_of(text: Option<String>) -> Result<i64, ParseError> {
    get_bytes(&present(text)?)
}

/// `new Uri(text).AbsoluteUri`.
pub fn absolute(text: &str) -> Result<String, ParseError> {
    reqwest::Url::parse(text)
        .map(|u| u.to_string())
        .map_err(|_| ParseError::Other("Invalid URI: The format of the URI could not be determined.".into()))
}

/// The user name and password of `UserPassTorrentBaseSettings`.
pub fn user_pass(settings: &Value) -> (String, String) {
    let s = |k: &str| settings[k].as_str().unwrap_or("").to_string();
    (s("username"), s("password"))
}

/// A login form `POST` that follows redirects; the form sets its own
/// `Content-Type`.
pub fn form_post(url: &str, form: &[(&str, &str)]) -> Request {
    form_post_in(encoding_rs::UTF_8, url, form)
}

/// [`form_post`] with the form encoded in the site's encoding.
pub fn form_post_in(encoding: &'static encoding_rs::Encoding, url: &str, form: &[(&str, &str)]) -> Request {
    let mut r = Request::new(Method::Post, url);
    r.allow_auto_redirect = true;
    r.encoding = encoding;
    r.set_form(
        &form
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect::<Vec<_>>(),
    );
    r
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_and_queries_are_built_as_http_uri_builds_them() {
        assert_eq!(
            add_query_param(
                &combine_path("https://site.test/", "/torrents.php"),
                "action",
                "download"
            ),
            "https://site.test/torrents.php?action=download"
        );
        assert_eq!(
            add_query_param("https://site.test/a?x=1", "q", "a b&c"),
            "https://site.test/a?x=1&q=a%20b%26c"
        );
        assert_eq!(
            combine_path("https://site.test/sub", "api/"),
            "https://site.test/sub/api/"
        );
        assert_eq!(
            combine_path("https://site.test:8443", "x"),
            "https://site.test:8443/x"
        );
    }

    #[test]
    fn a_name_value_collection_sets_and_joins() {
        let mut n = Nvc::of(&[("action", "browse")]);
        n.set("searchstr", "a b");
        n.add("cat", "1");
        n.add("cat", "2");
        assert_eq!(
            n.query_string(),
            "action=browse&searchstr=a+b&cat=1%2c2".replace("%2c", "%2C")
        );
        assert_eq!(n.query_string_multi(), "action=browse&searchstr=a+b&cat=1&cat=2");
    }

    #[test]
    fn dates_read_as_newtonsoft_reads_them() {
        assert_eq!(
            utc_of_text("2026-11-30 18:00:00").map(|d| d.to_rfc3339()),
            Some("2026-11-30T18:00:00+00:00".into())
        );
        assert_eq!(
            utc_of_text("2026-11-30T18:00:00+02:00").map(|d| d.to_rfc3339()),
            Some("2026-11-30T16:00:00+00:00".into())
        );
        assert_eq!(
            at_offset(utc_of_text("2026-11-30 18:00:00").unwrap(), 8).map(|d| d.to_rfc3339()),
            Some("2026-11-30T10:00:00+00:00".into())
        );
    }

    #[test]
    fn hostile_dates_are_refused_without_recursion() {
        let zs = format!("2026-11-30 18:00:00{}", "Z".repeat(200_000));
        assert_eq!(utc_of_text(&zs), None);
        assert_eq!(utc_of_text("2026-11-30 18:00:00 +02:00 +02:00"), None);
        assert_eq!(utc_of_text("2026-11-30 18:00:00ZZ"), None);
        assert_eq!(utc_of_text("99999999-11-30T18:00:00Z"), None);
        assert_eq!(utc_of_text("2026-11-30 18:00:00 +9é:00"), None);
        assert_eq!(
            utc_of_text("2026-11-30 18:00:00 -02:30").map(|d| d.to_rfc3339()),
            Some("2026-11-30T20:30:00+00:00".into())
        );
        assert_eq!(
            utc_of_text("2026-11-30T18:00:00Z").map(|d| d.to_rfc3339()),
            Some("2026-11-30T18:00:00+00:00".into())
        );
    }

    #[test]
    fn json_fields_read_leniently() {
        let v: Value = serde_json::json!({"Size": "1024", "seeders": 3, "free": "true", "x": null});
        assert_eq!(text(&v, "size").as_deref(), Some("1024"));
        assert_eq!(int(&v, "Seeders"), 3);
        assert!(flag(&v, "free"));
        assert_eq!(text(&v, "x"), None);
    }
}
