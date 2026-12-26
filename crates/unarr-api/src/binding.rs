//! What MVC refuses before an action runs, whatever the resource: an id in
//! the path that no action takes, a body that is not of the action's type,
//! and an integer its field cannot hold.

use axum::body::{to_bytes, Body, Bytes};
use axum::extract::{Request, State};
use axum::http::{header, Method, StatusCode, Uri};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use serde_json::{json, Value};
use unarr_core::Personality;

use crate::error::ApiError;
use crate::http::without_trailing_slash;
use crate::query::{Binder, Params};
use crate::state::AppState;

/// The actions that read a list. Every other `[FromBody]` is an object.
const LISTS: [(Method, &str); 9] = [
    (Method::PUT, "/qualitydefinition/update"),
    (Method::PUT, "/episodefile/bulk"),
    (Method::PUT, "/moviefile/bulk"),
    (Method::POST, "/manualimport"),
    (Method::POST, "/series/import"),
    (Method::POST, "/movie/import"),
    (Method::POST, "/importlist/movie"),
    (Method::POST, "/exclusions/bulk"),
    (Method::POST, "/search/bulk"),
];

/// The members of the originals' resources that are an `int`, a list of
/// them included, in lower case. The originals pass over a member they do
/// not know, however large its number, so only these are looked at: one
/// that is missing here is accepted.
const INTS: [&str; 135] = [
    "absoluteepisodenumber",
    "absoluteepisodenumbers",
    "absolutetracknumber",
    "albumcount",
    "albumid",
    "albumids",
    "albumreleaseid",
    "applicationids",
    "appprofileid",
    "artistid",
    "artistids",
    "artistmetadataid",
    "autotagids",
    "availabilitydelay",
    "backupinterval",
    "backupretention",
    "categories",
    "checkforfinisheddownloadinterval",
    "collectionids",
    "colonreplacementformat",
    "customformatscore",
    "cutoff",
    "cutoffformatscore",
    "defaultmetadataprofileid",
    "defaultqualityprofileid",
    "defaulttags",
    "delay",
    "delayprofileids",
    "disccount",
    "discnumber",
    "discogsid",
    "downloadclientid",
    "downloadclientids",
    "duration",
    "episodecount",
    "episodefilecount",
    "episodefileid",
    "episodefileids",
    "episodeid",
    "episodeids",
    "episodenumber",
    "episodenumbers",
    "firstdayofweek",
    "format",
    "historycleanupdays",
    "id",
    "ids",
    "imdbid",
    "importlistids",
    "indexerflags",
    "indexerid",
    "indexerids",
    "indexerproxyids",
    "languageweight",
    "listorder",
    "listsynctag",
    "logrotate",
    "logsizelimit",
    "mappedabsoluteepisodenumbers",
    "mappedepisodenumbers",
    "mappedmovieid",
    "mappedseasonnumber",
    "mappedseriesid",
    "maximumsize",
    "mediumnumber",
    "metadataprofileid",
    "minformatscore",
    "minimumage",
    "minimumcustomformatscore",
    "minimumfreespacewhenimporting",
    "minimumseeders",
    "minupgradeformatscore",
    "moviefilecount",
    "moviefileid",
    "moviefileids",
    "movieid",
    "movieids",
    "movieinfolanguage",
    "moviemetadataid",
    "movieyear",
    "multiepisodestyle",
    "notificationids",
    "order",
    "packseedtime",
    "port",
    "priority",
    "profileid",
    "proxyport",
    "qualityprofileid",
    "qualityweight",
    "real",
    "recyclebincleanupdays",
    "releaseprofileids",
    "resolution",
    "restrictionids",
    "retention",
    "rsssyncinterval",
    "runtime",
    "sceneabsoluteepisodenumber",
    "sceneepisodenumber",
    "sceneseasonnumber",
    "score",
    "seasoncount",
    "seasonnumber",
    "seasonsearchmaximumsingleepisodeage",
    "secondaryyear",
    "secondaryyearsourceid",
    "seedtime",
    "seriesid",
    "seriesids",
    "sslport",
    "tadbid",
    "tags",
    "tmdbid",
    "torrentdelay",
    "totalcount",
    "totalepisodecount",
    "totaltrackcount",
    "trackcount",
    "trackfilecount",
    "trackfileid",
    "trackfileids",
    "trackhasfilecount",
    "trackid",
    "trackids",
    "tracknumbers",
    "tvdbid",
    "tvmazeid",
    "tvrageid",
    "uilanguage",
    "usenetdelay",
    "version",
    "votes",
    "weight",
    "year",
];

/// The query parameters of the originals' actions that can fail to be read,
/// for the handlers that do not refuse them themselves: the applications
/// (by initial), the method, the path and `name:type` of each. A provider's
/// `forceSave` and `forceTest` are apart ([`query_of`]).
const QUERIES: &[(&str, Method, &str, &str)] = &[
    ("S", Method::GET, "/calendar", "unmonitored:bool includeSeries:bool includeEpisodeFile:bool includeEpisodeImages:bool"),
    ("S", Method::GET, "/config/naming/examples", "Id:int RenameEpisodes:bool ReplaceIllegalCharacters:bool ColonReplacementFormat:int MultiEpisodeStyle:int"),
    ("S", Method::GET, "/episode", "seriesId:int? seasonNumber:int? episodeIds:int[] episodeFileId:int? includeSeries:bool includeEpisodeFile:bool includeImages:bool"),
    ("S", Method::PUT, "/episode/monitor", "includeImages:bool"),
    ("S", Method::GET, "/episodefile", "seriesId:int? episodeFileIds:int[]"),
    ("S", Method::GET, "/history/series", "seriesId:int seasonNumber:int? eventType:event? includeSeries:bool includeEpisode:bool"),
    ("S", Method::GET, "/history/since", "eventType:event? includeSeries:bool includeEpisode:bool"),
    ("S", Method::GET, "/manualimport", "seriesId:int? seasonNumber:int? filterExistingFiles:bool"),
    ("S", Method::GET, "/queue/details", "seriesId:int? episodeIds:int[] includeSeries:bool includeEpisode:bool"),
    ("S", Method::GET, "/release", "seriesId:int? episodeId:int? seasonNumber:int?"),
    ("S", Method::GET, "/rename", "seriesId:int seasonNumber:int?"),
    ("S", Method::GET, "/series", "tvdbId:int? includeSeasonImages:bool"),
    ("S", Method::GET, "/series/{id}", "includeSeasonImages:bool"),
    ("S", Method::PUT, "/series/{id}", "moveFiles:bool"),
    ("S", Method::DELETE, "/series/{id}", "deleteFiles:bool addImportListExclusion:bool"),
    ("R", Method::GET, "/alttitle", "movieId:int? movieMetadataId:int?"),
    ("R", Method::GET, "/blocklist/movie", "movieId:int"),
    ("R", Method::GET, "/calendar", "unmonitored:bool"),
    ("R", Method::GET, "/collection", "tmdbId:int?"),
    ("R", Method::GET, "/config/naming/examples", "Id:int RenameMovies:bool ReplaceIllegalCharacters:bool"),
    ("R", Method::GET, "/credit", "movieId:int? movieMetadataId:int?"),
    ("R", Method::GET, "/extrafile", "movieId:int"),
    ("R", Method::GET, "/history/movie", "movieId:int eventType:event? includeMovie:bool"),
    ("R", Method::GET, "/history/since", "eventType:event? includeMovie:bool"),
    ("R", Method::GET, "/importlist/movie", "includeRecommendations:bool includeTrending:bool includePopular:bool"),
    ("R", Method::GET, "/manualimport", "movieId:int? filterExistingFiles:bool"),
    ("R", Method::GET, "/movie", "tmdbId:int? excludeLocalCovers:bool languageId:int?"),
    ("R", Method::PUT, "/movie/{id}", "moveFiles:bool"),
    ("R", Method::DELETE, "/movie/{id}", "deleteFiles:bool addImportExclusion:bool"),
    ("R", Method::GET, "/movie/lookup/tmdb", "tmdbId:int"),
    ("R", Method::GET, "/moviefile", "movieId:int[] movieFileIds:int[]"),
    ("R", Method::GET, "/queue/details", "movieId:int? includeMovie:bool"),
    ("R", Method::GET, "/release", "movieId:int?"),
    ("R", Method::GET, "/rename", "movieId:int[]"),
    ("L", Method::GET, "/history/artist", "artistId:int"),
    ("L", Method::GET, "/album", "artistId:int? albumIds:int[] includeAllArtistAlbums:bool"),
    ("L", Method::DELETE, "/album/{id}", "deleteFiles:bool addImportListExclusion:bool"),
    ("L", Method::PUT, "/artist/{id}", "moveFiles:bool"),
    ("L", Method::DELETE, "/artist/{id}", "deleteFiles:bool addImportListExclusion:bool"),
    ("L", Method::GET, "/calendar", "unmonitored:bool includeArtist:bool"),
    ("L", Method::GET, "/config/naming/examples", "Id:int RenameTracks:bool ReplaceIllegalCharacters:bool ColonReplacementFormat:int IncludeArtistName:bool IncludeAlbumTitle:bool IncludeQuality:bool ReplaceSpaces:bool"),
    ("L", Method::GET, "/manualimport", "artistId:int? filterExistingFiles:bool replaceExistingFiles:bool"),
    ("L", Method::GET, "/queue/details", "artistId:int? albumIds:int[] includeArtist:bool includeAlbum:bool"),
    ("L", Method::GET, "/release", "albumId:int? artistId:int?"),
    ("L", Method::GET, "/rename", "artistId:int albumId:int?"),
    ("L", Method::GET, "/retag", "artistId:int albumId:int?"),
    ("L", Method::PUT, "/delayprofile/reorder/{id}", "afterId:int?"),
    ("P", Method::GET, "/history/indexer", "indexerId:int eventType:event? limit:int?"),
    ("P", Method::GET, "/history/since", "eventType:event?"),
    ("P", Method::GET, "/indexerstats", "startDate:date? endDate:date?"),
    ("P", Method::GET, "/search", "IndexerIds:int[] Categories:int[] Limit:int? Offset:int?"),
    ("SR", Method::PUT, "/delayprofile/reorder/{id}", "after:int?"),
    ("SRL", Method::DELETE, "/queue/{id}", "removeFromClient:bool blocklist:bool skipRedownload:bool changeCategory:bool"),
    ("SRL", Method::DELETE, "/queue/bulk", "removeFromClient:bool blocklist:bool skipRedownload:bool changeCategory:bool"),
    ("SRLP", Method::GET, "/filesystem", "includeFiles:bool allowFoldersWithoutTrailingSlashes:bool"),
];

/// `NewznabRequest`'s numbers.
pub(crate) const NEWZNAB: &str = "tmdbid:int? limit:int? offset:int? minage:int? maxage:int? minsize:long? maxsize:long? rid:int? tvmazeid:int? traktid:int? tvdbid:int? doubanid:int? season:int? year:int?";

const PROVIDERS: [&str; 7] = [
    "applications",
    "downloadclient",
    "importlist",
    "indexer",
    "indexerproxy",
    "metadata",
    "notification",
];

/// The parameters to check for a request, if any.
fn query_of(personality: Personality, method: &Method, path: &str) -> Option<&'static str> {
    let app = match personality {
        Personality::Sonarr => 'S',
        Personality::Radarr => 'R',
        Personality::Lidarr => 'L',
        Personality::Prowlarr => 'P',
    };
    let path = match path.rsplit_once('/') {
        Some((head, last)) if last.bytes().all(|b| b.is_ascii_digit()) => format!("{head}/{{id}}"),
        _ => path.to_string(),
    };
    let row = QUERIES
        .iter()
        .find(|(apps, m, p, _)| apps.contains(app) && m == method && *p == path);
    if let Some((.., parameters)) = row {
        return Some(parameters);
    }
    let (provider, action) = path[1..].split_once('/').unwrap_or((&path[1..], ""));
    match (method, action) {
        _ if !PROVIDERS.contains(&provider) => None,
        (&Method::POST, "") | (&Method::PUT, "{id}") => Some("forceSave:bool"),
        (&Method::POST, "test") => Some("forceTest:bool"),
        _ => None,
    }
}

/// The names of the event of a history row, by number (`event?`).
fn event_names(personality: Personality) -> &'static [&'static str] {
    match personality {
        Personality::Sonarr => &[
            "unknown",
            "grabbed",
            "seriesFolderImported",
            "downloadFolderImported",
            "downloadFailed",
            "episodeFileDeleted",
            "episodeFileRenamed",
            "downloadIgnored",
        ],
        // Two numbers are no longer used.
        Personality::Radarr => &[
            "unknown",
            "grabbed",
            "2",
            "downloadFolderImported",
            "downloadFailed",
            "5",
            "movieFileDeleted",
            "movieFolderImported",
            "movieFileRenamed",
            "downloadIgnored",
        ],
        Personality::Lidarr => crate::routes::lidarr::activity::EVENT_TYPES,
        Personality::Prowlarr => crate::routes::prowlarr::activity::EVENT_TYPES,
    }
}

/// The actions that say they produce `application/json`, refusals included;
/// the others answer `application/problem+json`.
fn plain_json(personality: Personality, method: &Method, path: &str) -> bool {
    let resource = path[1..].split('/').next().unwrap_or_default();
    PROVIDERS.contains(&resource)
        || match personality {
            Personality::Sonarr => ["command", "series"].contains(&resource),
            Personality::Radarr => {
                ["command", "movie", "qualitydefinition"].contains(&resource)
                    || path.starts_with("/config/host")
                    || (resource == "remotepathmapping" && *method == Method::PUT)
            }
            Personality::Lidarr => ["command", "artist"].contains(&resource),
            Personality::Prowlarr => true,
        }
}

fn refused_query(personality: Personality, method: &Method, path: &str, uri: &Uri) -> Option<Response> {
    uri.query()?;
    let parameters = query_of(personality, method, path)?;
    let params = Params::from_uri(uri);
    let mut binder = Binder::new(&params, personality);
    let naming = path == "/config/naming/examples";
    binder.check(parameters, event_names(personality), naming || path == "/search");
    let read = if naming {
        binder.finish_as("application/problem+json; charset=utf-8")
    } else {
        binder.finish()
    };
    read.err().map(IntoResponse::into_response)
}

/// Whether the action reads no body, so that none is looked at.
fn bodiless(method: &Method, path: &str) -> bool {
    match *method {
        Method::POST | Method::PUT => {
            path.ends_with("/testall")
                || path.starts_with("/system/")
                || (path.starts_with("/queue/grab/") && path != "/queue/grab/bulk")
        }
        Method::DELETE => !path.ends_with("/bulk"),
        _ => true,
    }
}

pub(crate) async fn refuse_unreadable(
    State(state): State<AppState>,
    request: Request,
    next: Next,
) -> Response {
    let personality = state.personality();
    let method = request.method().clone();
    let path = request.uri().path();
    let path = without_trailing_slash(path.trim_start_matches(personality.api_prefix())).to_ascii_lowercase();
    let refused =
        refused_id(&method, &path).or_else(|| refused_query(personality, &method, &path, request.uri()));
    if let Some(answer) = refused {
        return answer;
    }
    let json = request
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.to_ascii_lowercase().contains("json"));
    if !json || bodiless(&method, &path) {
        return next.run(request).await;
    }
    let (parts, body) = request.into_parts();
    let bytes = match to_bytes(body, crate::API_BODY_LIMIT).await {
        Ok(bytes) => bytes,
        Err(_) => return StatusCode::PAYLOAD_TOO_LARGE.into_response(),
    };
    let list = LISTS.iter().any(|(m, p)| *m == method && *p == path);
    // What names several items (`ids`) has no `id` of its own.
    let single = !list && !path.ends_with("/bulk") && !path.ends_with("/editor");
    let refused = unreadable(&bytes, list).or_else(|| single.then(|| unreadable_id(&bytes)).flatten());
    if let Some((field, message)) = refused {
        let document = match personality {
            Personality::Sonarr => crate::error::BAD_REQUEST_TYPE_RFC7231,
            _ => crate::error::BAD_REQUEST_TYPE_RFC9110,
        };
        let content_type = if plain_json(personality, &method, &path) {
            "application/json; charset=utf-8"
        } else {
            "application/problem+json; charset=utf-8"
        };
        return crate::error::validation_problem(document, content_type, json!({ field: [message] }));
    }
    next.run(Request::from_parts(parts, Body::from(bytes))).await
}

/// `{id:int}` matches no larger number, and `[RestDeleteById]` refuses an
/// id that no row has. The blocklist's and the backups' controllers are not
/// `RestController`s: they do not check it.
fn refused_id(method: &Method, path: &str) -> Option<Response> {
    let (_, last) = path.rsplit_once('/')?;
    let digits = last.strip_prefix('-').unwrap_or(last);
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let Ok(id) = last.parse::<i32>() else {
        return Some(StatusCode::NOT_FOUND.into_response());
    };
    let checked =
        *method == Method::DELETE && !path.starts_with("/blocklist/") && !path.starts_with("/system/backup/");
    (checked && id <= 0).then(|| ApiError::BadRequest(format!("{id} is not a valid ID")).into_response())
}

/// The field model binding stops at and what it says, for a body that is
/// JSON but not what the action reads. What is not JSON is left to the
/// action, which refuses it.
fn unreadable(bytes: &Bytes, list: bool) -> Option<(String, String)> {
    let text = bytes.trim_ascii();
    if text == b"null" {
        return Some((String::new(), "A non-empty request body is required.".into()));
    }
    let opening = if list { b'[' } else { b'{' };
    // The value is parsed only when it can hold a number out of range.
    let long_number = text
        .split(|b| !b.is_ascii_digit())
        .any(|digits| digits.len() >= 10);
    if text.is_empty() || (text[0] == opening && !long_number) {
        return None;
    }
    let value: Value = serde_json::from_slice(text).ok()?;
    if text[0] != opening {
        let wanted = if list { "a list" } else { "an object" };
        return Some((
            "$".into(),
            format!(
                "The JSON value could not be converted to {wanted}. Path: $ | LineNumber: 0 | BytePositionInLine: 1."
            ),
        ));
    }
    let path = too_large(&value, "$".into())?;
    let message = format!("The JSON value could not be converted to System.Int32. Path: {path}.");
    Some((path, message))
}

/// The `id` every resource has: an `int`, which neither null nor a text that
/// is no number can be. One in quotes is read.
fn unreadable_id(bytes: &Bytes) -> Option<(String, String)> {
    #[derive(serde::Deserialize)]
    struct Resource {
        id: Value,
    }
    let read = match serde_json::from_slice::<Resource>(bytes).ok()?.id {
        Value::Number(n) => n.as_i64().is_some(),
        Value::String(s) => s.parse::<i32>().is_ok(),
        _ => false,
    };
    (!read).then(|| {
        (
            "$.id".into(),
            "The JSON value could not be converted to System.Int32. Path: $.id.".into(),
        )
    })
}

/// `RestController`: the id of a resource that is saved is the one its body
/// carries, and the path's when that is missing or 0.
pub(crate) fn resource_id(body: &Value, route_id: i64) -> i64 {
    match body["id"].as_i64() {
        Some(id) if id != 0 => id,
        _ => route_id,
    }
}

/// The path of the first number an `int` member cannot hold. The tags of a
/// track file have a year that is a `uint`: they are passed over.
fn too_large(value: &Value, path: String) -> Option<String> {
    match value {
        Value::Array(items) => items
            .iter()
            .enumerate()
            .find_map(|(i, v)| too_large(v, format!("{path}[{i}]"))),
        Value::Object(members) => members.iter().find_map(|(name, v)| {
            let path = format!("{path}.{name}");
            let name = name.to_ascii_lowercase();
            if name == "audiotags" {
                return None;
            }
            let int = INTS.binary_search(&name.as_str()).is_ok();
            match v {
                Value::Number(_) => (int && past_an_int(v)).then_some(path),
                Value::Array(items) if int => {
                    items.iter().position(past_an_int).map(|i| format!("{path}[{i}]"))
                }
                _ => too_large(v, path),
            }
        }),
        _ => None,
    }
}

/// A number above 64 bits is read as a float.
fn past_an_int(v: &Value) -> bool {
    v.as_f64()
        .is_some_and(|n| n > f64::from(i32::MAX) || n < f64::from(i32::MIN))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_id_that_is_no_number_is_refused() {
        for (body, refused) in [
            (r#"{"id":null}"#, true),
            (r#"{"id":"abc"}"#, true),
            (r#"{"id":1.5}"#, true),
            (r#"{"id":[1]}"#, true),
            (r#"{"id":"5"}"#, false),
            (r#"{"id":5,"seasons":[{"id":null}]}"#, false),
            (r#"{"label":"x"}"#, false),
        ] {
            let field = unreadable_id(&Bytes::from_static(body.as_bytes())).map(|(field, _)| field);
            assert_eq!(field.as_deref(), refused.then_some("$.id"), "{body}");
        }
    }

    #[test]
    fn a_resource_without_an_id_takes_the_paths() {
        assert_eq!(resource_id(&json!({}), 7), 7);
        assert_eq!(resource_id(&json!({"id": 0}), 7), 7);
        assert_eq!(resource_id(&json!({"id": 3}), 7), 3);
    }

    #[test]
    fn an_id_no_action_takes_is_refused() {
        for (method, path, status) in [
            (Method::DELETE, "/tag/0", Some(400)),
            (Method::DELETE, "/tag/-1", Some(400)),
            (Method::DELETE, "/tag/2147483648", Some(404)),
            (Method::DELETE, "/tag/99999999999999999999999", Some(404)),
            (Method::DELETE, "/tag/2147483647", None),
            (Method::DELETE, "/tag/bulk", None),
            (Method::DELETE, "/blocklist/0", None),
            (Method::DELETE, "/system/backup/0", None),
            (Method::GET, "/tag/0", None),
            (Method::GET, "/tag/2147483648", Some(404)),
        ] {
            let answer = refused_id(&method, path).map(|r| r.status().as_u16());
            assert_eq!(answer, status, "{method} {path}");
        }
    }

    #[test]
    fn the_int_members_are_in_order() {
        assert!(INTS.windows(2).all(|w| w[0] < w[1]));
    }

    #[test]
    fn a_body_of_another_type_is_refused() {
        for (body, list, field) in [
            ("null", false, Some("")),
            ("null", true, Some("")),
            ("[]", false, Some("$")),
            ("\"text\"", false, Some("$")),
            ("1", false, Some("$")),
            ("{}", true, Some("$")),
            ("{}", false, None),
            (" [ ] ", true, None),
            // Not JSON, or nothing: the action's to refuse.
            ("", false, None),
            ("[", false, None),
            (r#"{"id": 2147483647}"#, false, None),
            (r#"{"id": 2147483648}"#, false, Some("$.id")),
            (r#"{"id": -2147483649}"#, false, Some("$.id")),
            (r#"[{"tags": [1, 3000000000]}]"#, true, Some("$[0].tags[1]")),
            (r#"{"id": 99999999999999999999999}"#, false, Some("$.id")),
            (r#"{"Priority": 3000000000}"#, false, Some("$.Priority")),
            (
                r#"{"cutoff": 1, "items": [{"id": 3000000000}]}"#,
                false,
                Some("$.items[0].id"),
            ),
            // A member the originals do not have is passed over.
            (
                r#"{"savedAt": 1735000000000, "mine": [1735000000000]}"#,
                false,
                None,
            ),
            // A `long`, a `double`, an `object`, a text.
            (
                r#"{"sizeOnDisk": 3000000000, "minSize": 3000000000}"#,
                false,
                None,
            ),
            (r#"{"fields": [{"value": 3000000000}]}"#, false, None),
            (
                r#"{"audioTags": {"year": 3000000000}, "mediumCount": 3000000000}"#,
                false,
                None,
            ),
            (r#"{"path": "/tv/3000000000"}"#, false, None),
        ] {
            let found = unreadable(&Bytes::from_static(body.as_bytes()), list).map(|(field, _)| field);
            assert_eq!(found.as_deref(), field, "{body}");
        }
    }
}
