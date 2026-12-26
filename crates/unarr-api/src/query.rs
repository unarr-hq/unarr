//! Query string access that tolerates the originals' conventions: repeated
//! parameters (`episodeIds=1&episodeIds=2`), case-insensitive names, booleans
//! spelled `true`/`false`.

use std::collections::BTreeMap;

use axum::http::Uri;
use chrono::{DateTime, Utc};
use unarr_core::store::paging::Paging;
use unarr_core::Personality;

use crate::auth::percent_decode;
use crate::error::ApiError;

#[derive(Debug, Default, Clone)]
pub struct Params(Vec<(String, String)>);

impl Params {
    pub fn from_uri(uri: &Uri) -> Params {
        let mut out = Vec::new();
        if let Some(q) = uri.query() {
            for pair in q.split('&').filter(|p| !p.is_empty()) {
                let (k, v) = pair.split_once('=').unwrap_or((pair, ""));
                out.push((percent_decode(k), percent_decode(v)));
            }
        }
        Params(out)
    }

    /// Every pair, in the order sent.
    pub fn pairs(&self) -> &[(String, String)] {
        &self.0
    }

    pub fn get(&self, name: &str) -> Option<&str> {
        self.0
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }

    pub fn all(&self, name: &str) -> Vec<&str> {
        self.0
            .iter()
            .filter(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
            .collect()
    }

    pub fn bool(&self, name: &str, default: bool) -> bool {
        match self.get(name) {
            Some(v) => v.trim().eq_ignore_ascii_case("true"),
            None => default,
        }
    }

    pub fn i64(&self, name: &str) -> Option<i64> {
        self.get(name).and_then(|v| int32(v).ok()).map(i64::from)
    }

    /// Repeated or comma-separated integers.
    pub fn ints(&self, name: &str) -> Vec<i64> {
        self.all(name)
            .iter()
            .flat_map(|v| v.split(','))
            .filter_map(|v| int32(v).ok().map(i64::from))
            .collect()
    }

    /// A timestamp, accepting a bare date (`2026-11-06`) as midnight UTC.
    pub fn time(&self, name: &str) -> Option<DateTime<Utc>> {
        self.get(name).and_then(date_time)
    }

    /// `sortDirection`: `ascending`/`descending`, else None.
    pub fn descending(&self) -> Option<bool> {
        self.get("sortDirection")
            .and_then(|v| match v.to_ascii_lowercase().as_str() {
                "descending" => Some(true),
                "ascending" => Some(false),
                _ => None,
            })
    }
}

/// A query bound as the originals' framework (ASP.NET Core's model binding)
/// binds an action's parameters, and refused as it refuses them: a value it
/// cannot read is a 400 in plain JSON naming the key, before the action runs
/// (issues #64, #66; measured against Sonarr 4.0.20 and Radarr 7.0.3).
///
/// Each method reads one parameter of the action, by the name the original
/// gives it; [`Binder::finish`] answers every refusal at once.
pub struct Binder<'a> {
    p: &'a Params,
    personality: Personality,
    errors: BTreeMap<String, Vec<String>>,
}

/// Why a value did not convert, in the framework's words.
enum Unread {
    /// It does not parse: "is not valid".
    NotValid,
    /// A hex prefix and nothing after it, an error the converter has no
    /// words for.
    Input,
}

/// An `int`, as .NET's `Int32Converter` reads one: trimmed, a sign, or hex
/// after `#`, `0x` or `&h`.
fn int32(value: &str) -> Result<i32, Unread> {
    let t = value.trim();
    let hex = t.strip_prefix('#').or_else(|| {
        t.get(..2)
            .filter(|p| p.eq_ignore_ascii_case("0x") || p.eq_ignore_ascii_case("&h"))
            .map(|_| &t[2..])
    });
    match hex {
        Some("") => Err(Unread::Input),
        Some(digits) if digits.bytes().all(|b| b.is_ascii_hexdigit()) => u32::from_str_radix(digits, 16)
            .map(|n| n as i32)
            .map_err(|_| Unread::NotValid),
        Some(_) => Err(Unread::NotValid),
        None => t.parse().map_err(|_| Unread::NotValid),
    }
}

/// An enum whose values are `0..names.len()`, as `EnumTypeModelBinder`
/// reads one: names in any case or numbers, a comma list read as flags,
/// and a value the enum does not define refused (`Ok(None)`).
fn enum_value(value: &str, names: &[&str]) -> Result<Option<i64>, Unread> {
    let mut flags = 0i64;
    for part in value.split(',') {
        let part = part.trim();
        flags |= match names.iter().position(|n| n.eq_ignore_ascii_case(part)) {
            Some(i) => i as i64,
            None => part.parse::<i32>().map(i64::from).map_err(|_| Unread::NotValid)?,
        };
    }
    // A number no longer used stands among the names as itself.
    let defined = usize::try_from(flags).ok().and_then(|n| names.get(n));
    Ok(defined.filter(|n| n.parse::<i32>().is_err()).map(|_| flags))
}

impl<'a> Binder<'a> {
    pub fn new(p: &'a Params, personality: Personality) -> Binder<'a> {
        Binder {
            p,
            personality,
            errors: BTreeMap::new(),
        }
    }

    fn refuse(&mut self, key: &str, message: String) {
        // Radarr's and Prowlarr's runtime writes the keys of `errors` in
        // camel case.
        let key = match self.personality {
            Personality::Radarr | Personality::Prowlarr | Personality::Lidarr => {
                let mut chars = key.chars();
                chars
                    .next()
                    .map(|c| c.to_ascii_lowercase().to_string() + chars.as_str())
                    .unwrap_or_default()
            }
            _ => key.to_string(),
        };
        self.errors.entry(key).or_default().push(message);
    }

    fn refuse_unread(&mut self, key: &str, shown: &str, why: Unread, property: Option<&str>) {
        let message = match (why, property) {
            (Unread::Input, _) => "The input was not valid.".to_string(),
            (Unread::NotValid, Some(property)) => format!("The value '{shown}' is not valid for {property}."),
            (Unread::NotValid, None) => format!("The value '{shown}' is not valid."),
        };
        self.refuse(key, message);
    }

    /// A parameter that takes one value: the first sent is read, and a
    /// refusal quotes all of them, joined by commas. `None` when absent.
    fn single(&self, name: &str) -> Option<(&'a str, String)> {
        let all = self.p.all(name);
        all.first().map(|first| (*first, all.join(",")))
    }

    /// `bool name = default`: `true` or `false` in any case; blank is
    /// refused, as is `1`.
    pub fn bool(&mut self, name: &str, default: bool) -> bool {
        let Some((value, shown)) = self.single(name) else {
            return default;
        };
        match value.trim() {
            v if v.eq_ignore_ascii_case("true") => true,
            v if v.eq_ignore_ascii_case("false") => false,
            "" => {
                self.refuse(name, format!("The value '{shown}' is invalid."));
                default
            }
            _ => {
                self.refuse_unread(name, &shown, Unread::NotValid, None);
                default
            }
        }
    }

    /// `bool? name`: `true` or `false` in any case; blank is no value,
    /// anything else refused.
    pub fn nullable_bool(&mut self, name: &str) -> Option<bool> {
        let (value, shown) = self.single(name)?;
        match value.trim() {
            "" => None,
            v if v.eq_ignore_ascii_case("true") => Some(true),
            v if v.eq_ignore_ascii_case("false") => Some(false),
            _ => {
                self.refuse_unread(name, &shown, Unread::NotValid, None);
                None
            }
        }
    }

    /// `int? name`: blank is no value.
    pub fn int(&mut self, name: &str) -> Option<i64> {
        self.nullable_int(name, name, None)
    }

    fn nullable_int(&mut self, name: &str, key: &str, property: Option<&str>) -> Option<i64> {
        let (value, shown) = self.single(name)?;
        if value.trim().is_empty() {
            return None;
        }
        match int32(value) {
            Ok(n) => Some(i64::from(n)),
            Err(why) => {
                self.refuse_unread(key, &shown, why, property);
                None
            }
        }
    }

    /// `[FromQuery] int[] name`: every value read, each one that is not an
    /// `int` refused; blank is refused in other words.
    pub fn ints(&mut self, name: &str) -> Vec<i64> {
        let mut out = Vec::new();
        for value in self.p.all(name) {
            if value.trim().is_empty() {
                self.refuse(name, format!("The value '{value}' is invalid."));
                continue;
            }
            match int32(value) {
                Ok(n) => out.push(i64::from(n)),
                Err(why) => self.refuse_unread(name, value, why, None),
            }
        }
        out
    }

    /// `Enum? name`, its values `0..names.len()`: blank is no value.
    pub fn enum_value(&mut self, name: &str, names: &[&str]) -> Option<i64> {
        self.nullable_enum(name, name, names, None)
    }

    fn nullable_enum(
        &mut self,
        name: &str,
        key: &str,
        names: &[&str],
        property: Option<&str>,
    ) -> Option<i64> {
        let (value, shown) = self.single(name)?;
        if value.trim().is_empty() {
            return None;
        }
        match enum_value(value, names) {
            Ok(Some(n)) => Some(n),
            Ok(None) => {
                self.refuse(key, format!("The value '{shown}' is invalid."));
                None
            }
            Err(why) => {
                self.refuse_unread(key, &shown, why, property);
                None
            }
        }
    }

    /// `[FromQuery] Enum[] name`, its values `0..names.len()`: every value
    /// read; blank is refused.
    pub fn enums(&mut self, name: &str, names: &[&str]) -> Vec<i64> {
        let mut out = Vec::new();
        for value in self.p.all(name) {
            if value.trim().is_empty() {
                self.refuse(name, format!("The value '{value}' is invalid."));
                continue;
            }
            match enum_value(value, names) {
                Ok(Some(n)) => out.push(n),
                Ok(None) => self.refuse(name, format!("The value '{value}' is invalid.")),
                Err(why) => self.refuse_unread(name, value, why, None),
            }
        }
        out
    }

    /// `[FromQuery] PagingRequestResource paging`: `page` and `pageSize`
    /// as `int?`, `sortKey`, `sortDirection` as `SortDirection?`
    /// (`default`, `ascending`, `descending`), refused under the
    /// property's name; then resolved as [`Paging::resolve`] does.
    pub fn paging(&mut self, allowed_keys: &[&str], default_key: &str) -> Paging {
        let page = self.nullable_int("page", "Page", Some("Page"));
        let page_size = self.nullable_int("pageSize", "PageSize", Some("PageSize"));
        let descending = match self.nullable_enum(
            "sortDirection",
            "SortDirection",
            &["default", "ascending", "descending"],
            Some("SortDirection"),
        ) {
            Some(1) => Some(false),
            Some(2) => Some(true),
            _ => None,
        };
        Paging::resolve(
            page,
            page_size,
            self.p.get("sortKey"),
            descending,
            allowed_keys,
            default_key,
        )
    }

    /// `DateTime? name = null`: blank is no value, and what is no date is
    /// refused.
    pub fn time(&mut self, name: &str) -> Option<DateTime<Utc>> {
        let (value, shown) = self.single(name)?;
        if value.trim().is_empty() {
            return None;
        }
        let read = date_time(value);
        if read.is_none() {
            self.refuse_unread(name, &shown, Unread::NotValid, None);
        }
        read
    }

    /// `DateTime name`: the first of dates when absent, blank refused.
    pub fn time_or_min(&mut self, name: &str) -> DateTime<Utc> {
        if let Some((value, shown)) = self.single(name) {
            if value.trim().is_empty() {
                self.refuse(name, format!("The value '{shown}' is invalid."));
            }
        }
        self.time(name).unwrap_or(DateTime::<Utc>::MIN_UTC)
    }

    /// Refuses what an action's parameters cannot read, for the handlers that
    /// take them from [`Params`]. `parameters` has them as `name:type`, the
    /// type as C# writes it; `event` are the names of the enum of `event?`.
    /// Those of a `model` are its properties, which the message names.
    pub fn check(&mut self, parameters: &str, event: &[&str], model: bool) {
        for parameter in parameters.split_whitespace() {
            let (name, kind) = parameter.split_once(':').unwrap_or((parameter, ""));
            if kind == "int[]" {
                self.ints(name);
                continue;
            }
            let Some((value, shown)) = self.single(name) else {
                continue;
            };
            let text = value.trim();
            let read = match kind.trim_end_matches('?') {
                _ if text.is_empty() => Ok(kind.ends_with('?')),
                "bool" if text.eq_ignore_ascii_case("true") || text.eq_ignore_ascii_case("false") => Ok(true),
                "int" => int32(value).map(|_| true),
                "long" => text.parse::<i64>().map(|_| true).map_err(|_| Unread::NotValid),
                "date" => date_time(value).map(|_| true).ok_or(Unread::NotValid),
                "event" => enum_value(value, event).map(|defined| defined.is_some()),
                _ => Err(Unread::NotValid),
            };
            match read {
                Ok(true) => {}
                Ok(false) => self.refuse(name, format!("The value '{shown}' is invalid.")),
                Err(why) => self.refuse_unread(name, &shown, why, model.then_some(name)),
            }
        }
    }

    /// A value of `name` the action's type cannot read (a `Guid`, say),
    /// refused as the framework refuses it.
    pub fn refuse_value(&mut self, name: &str, value: &str) {
        self.refuse_unread(name, value, Unread::NotValid, None);
    }

    /// What was refused so far, by key.
    #[cfg(test)]
    pub fn errors(&self) -> &BTreeMap<String, Vec<String>> {
        &self.errors
    }

    /// `Err` with the 400 when a value was refused: plain JSON, as the
    /// original answers a query it cannot bind (a body or a missing route
    /// says `problem+json`).
    pub fn finish(self) -> Result<(), ApiError> {
        self.finish_as("application/json; charset=utf-8")
    }

    /// [`Binder::finish`] with the media type of the few actions that say
    /// `problem+json`.
    pub fn finish_as(self, content_type: &'static str) -> Result<(), ApiError> {
        if self.errors.is_empty() {
            return Ok(());
        }
        let document = match self.personality {
            Personality::Radarr | Personality::Prowlarr | Personality::Lidarr => {
                crate::error::BAD_REQUEST_TYPE_RFC9110
            }
            _ => crate::error::BAD_REQUEST_TYPE_RFC7231,
        };
        Err(ApiError::Unbound(Box::new(crate::error::validation_problem(
            document,
            content_type,
            serde_json::json!(self.errors),
        ))))
    }
}

/// A date as `DateTime.Parse` reads one in the invariant culture: the usual
/// spellings, not all it knows (`Dec 2026` and `10:00` are dates to it).
fn date_time(value: &str) -> Option<DateTime<Utc>> {
    use chrono::{NaiveDate, NaiveDateTime};
    let value = value.trim();
    if let Some(read) = unarr_core::time::parse_utc(value) {
        return Some(read);
    }
    if let Ok(read) = DateTime::parse_from_rfc2822(value) {
        return Some(read.with_timezone(&Utc));
    }
    let dates = ["%Y-%m-%d", "%Y/%m/%d", "%m/%d/%Y", "%d %b %Y"];
    for date in dates {
        if let Ok(read) = NaiveDate::parse_from_str(value, date) {
            // `%Y` takes any number of digits: `2026` alone is no date, and
            // neither is a year of two.
            return (value.len() >= 8).then(|| read.and_time(Default::default()).and_utc());
        }
        for time in ["%H:%M:%S%.f", "%H:%M"] {
            for between in [" ", "T"] {
                if let Ok(read) = NaiveDateTime::parse_from_str(value, &format!("{date}{between}{time}")) {
                    return Some(read.and_utc());
                }
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What Sonarr 4.0.20 and Radarr 7.1.2 took and refused.
    #[test]
    fn dates_are_read_as_the_originals_read_them() {
        for read in [
            "2026-12-24",
            "2026-12-24 10:00",
            "2026-12-24T10:00",
            "12/24/2026",
            "12/24/2026 10:00:00",
            "Thu, 24 Dec 2026 10:00:00 GMT",
            "2026-12-24T10:00:00+02:00",
            "2026-12-24T10:00:00.123Z",
            "2026-1-5",
            "2026/12/24",
            "24 Dec 2026",
        ] {
            assert!(date_time(read).is_some(), "{read}");
        }
        for refused in ["foo", "24/12/2026", "2026", "20261224"] {
            assert!(date_time(refused).is_none(), "{refused}");
        }
    }

    #[test]
    fn parses_repeated_and_typed_parameters() {
        let uri: Uri = "/x?seriesId=2&episodeIds=1&episodeIds=2&includeImages=true&start=2002-09-01T00:00:00Z&sortDirection=descending&eventType=3,5"
            .parse()
            .unwrap();
        let p = Params::from_uri(&uri);
        assert_eq!(p.i64("seriesid"), Some(2));
        assert_eq!(p.ints("episodeIds"), vec![1, 2]);
        assert_eq!(p.ints("eventType"), vec![3, 5]);
        assert!(p.bool("includeImages", false));
        assert!(!p.bool("includeSeries", false));
        assert!(p.time("start").is_some());
        assert_eq!(p.descending(), Some(true));
    }

    fn bound<T>(
        query: &str,
        personality: Personality,
        read: impl FnOnce(&mut Binder) -> T,
    ) -> (T, BTreeMap<String, Vec<String>>) {
        let uri: Uri = format!("/x?{query}").parse().unwrap();
        let p = Params::from_uri(&uri);
        let mut b = Binder::new(&p, personality);
        let value = read(&mut b);
        (value, b.errors().clone())
    }

    fn refused(pairs: &[(&str, &[&str])]) -> BTreeMap<String, Vec<String>> {
        pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.iter().map(|m| m.to_string()).collect()))
            .collect()
    }

    /// `int[]`, as Sonarr 4.0.20 read and refused it: every value an `int`
    /// (trimmed, signed or hex), each other one named.
    #[test]
    fn ints_bind_as_the_framework_binds_them() {
        let ints = |q: &str| bound(q, Personality::Sonarr, |b| b.ints("seriesIds"));
        assert_eq!(ints("page=1"), (vec![], refused(&[])));
        assert_eq!(
            ints("SERIESIDS=1&seriesIds=%202%20&seriesIds=%2B3"),
            (vec![1, 2, 3], refused(&[]))
        );
        assert_eq!(
            ints("seriesIds=-1&seriesIds=0x10&seriesIds=%2310"),
            (vec![-1, 16, 16], refused(&[]))
        );
        assert_eq!(ints("seriesIds=0xffffffff"), (vec![-1], refused(&[])));
        assert_eq!(
            ints("seriesIds=x&seriesIds=1,2&seriesIds=4294967296&seriesIds=0x1ffffffff").1,
            refused(&[(
                "seriesIds",
                &[
                    "The value 'x' is not valid.",
                    "The value '1,2' is not valid.",
                    "The value '4294967296' is not valid.",
                    "The value '0x1ffffffff' is not valid.",
                ]
            )])
        );
        assert_eq!(
            ints("seriesIds=%20").1,
            refused(&[("seriesIds", &["The value ' ' is invalid."])])
        );
        assert_eq!(
            ints("seriesIds=0x").1,
            refused(&[("seriesIds", &["The input was not valid."])])
        );
        assert_eq!(
            ints("seriesIds=0x%201").1,
            refused(&[("seriesIds", &["The value '0x 1' is not valid."])])
        );
    }

    /// One value: the first is read, a refusal quotes them all; blank is
    /// no value where the parameter is nullable, refused where it is not.
    #[test]
    fn single_values_bind_as_the_framework_binds_them() {
        let int = |q: &str| bound(q, Personality::Sonarr, |b| b.int("episodeId"));
        assert_eq!(int("episodeId=%207%20"), (Some(7), refused(&[])));
        assert_eq!(int("episodeId="), (None, refused(&[])));
        assert_eq!(int("episodeId=1&episodeId=x"), (Some(1), refused(&[])));
        assert_eq!(
            int("episodeId=x&episodeId=1").1,
            refused(&[("episodeId", &["The value 'x,1' is not valid."])])
        );
        let flag = |q: &str| bound(q, Personality::Sonarr, |b| b.bool("monitored", true));
        assert_eq!(flag("monitored=%20FALSE%20"), (false, refused(&[])));
        assert_eq!(flag("includeSeries=x"), (true, refused(&[])));
        assert_eq!(
            flag("monitored=1").1,
            refused(&[("monitored", &["The value '1' is not valid."])])
        );
        assert_eq!(
            flag("monitored=").1,
            refused(&[("monitored", &["The value '' is invalid."])])
        );
        let status = |q: &str| {
            bound(q, Personality::Sonarr, |b| {
                b.enums("status", &["unknown", "queued", "paused", "downloading"])
            })
        };
        assert_eq!(
            status("status=%20Queued%20&status=1,2"),
            (vec![1, 3], refused(&[]))
        );
        assert_eq!(
            status("status=x&status=99&status=-1&status=").1,
            refused(&[(
                "status",
                &[
                    "The value 'x' is not valid.",
                    "The value '99' is invalid.",
                    "The value '-1' is invalid.",
                    "The value '' is invalid.",
                ]
            )])
        );
        let protocol = |q: &str| {
            bound(q, Personality::Sonarr, |b| {
                b.enum_value("protocol", &["unknown", "usenet", "torrent"])
            })
        };
        assert_eq!(protocol("protocol=torrent&protocol=x"), (Some(2), refused(&[])));
        assert_eq!(protocol("protocol="), (None, refused(&[])));
        assert_eq!(
            protocol("protocol=3").1,
            refused(&[("protocol", &["The value '3' is invalid."])])
        );
    }

    /// A handler's parameters, checked before it runs.
    #[test]
    fn a_table_of_parameters_refuses_as_the_framework_does() {
        let check = |q: &str, model| {
            bound(q, Personality::Sonarr, |b| {
                b.check(
                    "tvdbId:int? id:int full:bool from:date? ids:int[] kind:event?",
                    &["no", "yes"],
                    model,
                )
            })
            .1
        };
        assert!(check(
            "tvdbId=&id=0x10&full=TRUE&from=2026-12-24&ids=1&kind=yes&other=x",
            false
        )
        .is_empty());
        assert_eq!(
            check("tvdbId=1.5&id=&full=1&from=zz&ids=1,2&kind=7", false),
            refused(&[
                ("from", &["The value 'zz' is not valid."]),
                ("full", &["The value '1' is not valid."]),
                ("id", &["The value '' is invalid."]),
                ("ids", &["The value '1,2' is not valid."]),
                ("kind", &["The value '7' is invalid."]),
                ("tvdbId", &["The value '1.5' is not valid."]),
            ])
        );
        assert_eq!(
            check("full=x", true),
            refused(&[("full", &["The value 'x' is not valid for full."])])
        );
    }

    /// `PagingRequestResource`'s properties, refused under the property's
    /// name; Radarr writes it in camel case.
    #[test]
    fn paging_binds_as_the_framework_binds_it() {
        let paging = |q: &str, personality| bound(q, personality, |b| b.paging(&["date"], "date"));
        let (p, errors) = paging(
            "page=0x2&pageSize=%205%20&sortDirection=ASCENDING",
            Personality::Sonarr,
        );
        assert_eq!((p.page, p.page_size, p.descending), (2, 5, false));
        assert!(errors.is_empty());
        assert!(!paging("sortDirection=1", Personality::Sonarr).0.descending);
        assert!(
            paging("sortDirection=default&page=&pageSize=%20", Personality::Sonarr)
                .1
                .is_empty()
        );
        assert_eq!(
            paging(
                "page=x&page=1&pageSize=99999999999&sortDirection=5",
                Personality::Sonarr
            )
            .1,
            refused(&[
                ("Page", &["The value 'x,1' is not valid for Page."]),
                (
                    "PageSize",
                    &["The value '99999999999' is not valid for PageSize."]
                ),
                ("SortDirection", &["The value '5' is invalid."]),
            ])
        );
        assert_eq!(
            paging("page=y&sortDirection=x", Personality::Radarr).1,
            refused(&[
                ("page", &["The value 'y' is not valid for Page."]),
                (
                    "sortDirection",
                    &["The value 'x' is not valid for SortDirection."]
                ),
            ])
        );
    }
}
