//! Prowlarr's indexer resources against the goldens recorded from the
//! original on the fixture (`tests/fixtures/prowlarr`), with the indexer
//! definitions it read (`scripts/prowlarr-fixture.sh definitions`).

use std::path::{Path, PathBuf};

use serde_json::Value;
use unarr_core::prowlarr::definitions::Definitions;
use unarr_core::prowlarr::indexers::{self, IndexerRow};

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn definitions_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("definitions/prowlarr")
}

/// The definitions, or `None` (with a message) when the copy is missing.
fn definitions() -> Option<Definitions> {
    let dir = definitions_dir();
    if !dir.join("COMMIT").is_file() {
        eprintln!(
            "skipping: Prowlarr's definitions are missing from {} (run scripts/prowlarr-fixture.sh definitions)",
            dir.display()
        );
        return None;
    }
    Some(Definitions::from_dir(dir))
}

fn golden(name: &str) -> Value {
    let path = root().join("tests/fixtures/prowlarr/golden").join(name);
    let text = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    serde_json::from_str::<Value>(&text).unwrap()["body"].clone()
}

fn rows() -> Vec<IndexerRow> {
    let db = rusqlite::Connection::open_with_flags(
        root().join("tests/fixtures/prowlarr/prowlarr.db"),
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
    )
    .unwrap();
    let mut stmt = db
        .prepare(
            "SELECT Id, Name, Implementation, Settings, ConfigContract, Enable, Priority, Added, Redirect, \
             AppProfileId, Tags, DownloadClientId FROM Indexers ORDER BY Id",
        )
        .unwrap();
    stmt.query_map([], |r| {
        let settings: Option<String> = r.get(3)?;
        let tags: Option<String> = r.get(10)?;
        let added: String = r.get(7)?;
        Ok(IndexerRow {
            id: r.get(0)?,
            name: r.get(1)?,
            implementation: r.get(2)?,
            settings: settings
                .and_then(|s| serde_json::from_str(&s).ok())
                .unwrap_or(Value::Null),
            config_contract: r.get::<_, Option<String>>(4)?.unwrap_or_default(),
            enable: r.get::<_, Option<bool>>(5)?.unwrap_or(false),
            priority: r.get(6)?,
            added: unarr_core::time::parse_utc(&added).unwrap(),
            redirect: r.get(8)?,
            app_profile_id: r.get(9)?,
            tags: tags
                .and_then(|t| serde_json::from_str(&t).ok())
                .unwrap_or_default(),
            download_client_id: r.get(11)?,
        })
    })
    .unwrap()
    .collect::<Result<_, _>>()
    .unwrap()
}

/// A readable account of where two JSON values differ.
fn diff(path: &str, a: &Value, b: &Value, out: &mut Vec<String>) {
    if out.len() > 20 {
        return;
    }
    match (a, b) {
        (Value::Object(x), Value::Object(y)) => {
            for k in x.keys().chain(y.keys().filter(|k| !x.contains_key(*k))) {
                match (x.get(k), y.get(k)) {
                    (Some(p), Some(q)) => diff(&format!("{path}.{k}"), p, q, out),
                    (p, q) => out.push(format!("{path}.{k}: {p:?} != {q:?}")),
                }
            }
        }
        (Value::Array(x), Value::Array(y)) if x.len() == y.len() => {
            for (i, (p, q)) in x.iter().zip(y).enumerate() {
                diff(&format!("{path}[{i}]"), p, q, out);
            }
        }
        _ if a != b => out.push(format!("{path}: {a} != {b}")),
        _ => {}
    }
}

fn assert_same(what: &str, ours: &Value, theirs: &Value) {
    if ours != theirs {
        let mut out = Vec::new();
        diff(what, ours, theirs, &mut out);
        panic!(
            "{what} differs from the golden (ours != original):\n{}",
            out.join("\n")
        );
    }
}

fn key(entry: &Value) -> (String, String, String) {
    let s = |k: &str| entry[k].as_str().unwrap_or("").to_string();
    (s("implementation"), s("definitionName"), s("name"))
}

#[test]
fn schema_matches_the_original() {
    let Some(defs) = definitions() else { return };
    let ours = indexers::schema(&defs);
    let theirs = golden("indexer-schema.json");
    let theirs = theirs.as_array().unwrap();
    let missing: Vec<_> = theirs
        .iter()
        .map(key)
        .filter(|k| !ours.iter().any(|o| key(o) == *k))
        .collect();
    let extra: Vec<_> = ours
        .iter()
        .map(key)
        .filter(|k| !theirs.iter().any(|o| key(o) == *k))
        .collect();
    assert!(
        missing.is_empty() && extra.is_empty(),
        "missing {missing:?}, extra {extra:?}"
    );
    assert_eq!(ours.len(), theirs.len(), "number of schema entries");

    // The original lists the Cardigann entries in its folder's order:
    // compare them as a set, and the others in order.
    let natives = |v: &[Value]| -> Vec<Value> {
        v.iter()
            .map(|e| {
                if e["implementation"] == "Cardigann" {
                    Value::String("Cardigann".into())
                } else {
                    e.clone()
                }
            })
            .collect()
    };
    assert_eq!(natives(&ours), natives(theirs), "order of the implementations");

    let mut ours_sorted: Vec<&Value> = ours.iter().collect();
    let mut theirs_sorted: Vec<&Value> = theirs.iter().collect();
    ours_sorted.sort_by_key(|e| key(e));
    theirs_sorted.sort_by_key(|e| key(e));
    let mut failures = Vec::new();
    for (o, t) in ours_sorted.iter().zip(&theirs_sorted) {
        if o != t {
            let mut out = Vec::new();
            diff(&format!("{:?}", key(t)), o, t, &mut out);
            failures.extend(out.into_iter().take(5));
        }
    }
    assert!(
        failures.is_empty(),
        "{} differences, first:\n{}",
        failures.len(),
        failures.iter().take(40).cloned().collect::<Vec<_>>().join("\n")
    );
}

#[test]
fn the_list_matches_the_original() {
    let Some(defs) = definitions() else { return };
    let ours = Value::Array(indexers::resources(&defs, &rows()));
    assert_same("indexer", &ours, &golden("indexer.json"));
}

#[test]
fn each_indexer_matches_the_original() {
    let Some(defs) = definitions() else { return };
    let rows = rows();
    for id in [1, 9, 11, 13, 20, 22, 23, 28, 32] {
        let row = rows.iter().find(|r| r.id == id).unwrap();
        let ours = indexers::resource(&defs, row).unwrap_or_else(|| panic!("indexer {id} not built"));
        assert_same(
            &format!("indexer-{id}"),
            &ours,
            &golden(&format!("indexer-{id}.json")),
        );
    }
}

#[test]
fn a_missing_definition_is_listed_unmapped_and_not_found_by_id() {
    let Some(defs) = definitions() else { return };
    let mut row = rows().into_iter().find(|r| r.id == 11).unwrap();
    row.settings["definitionFile"] = Value::String("no-such-definition".into());

    assert_eq!(indexers::resource(&defs, &row), None);

    let listed = indexers::resources(&defs, std::slice::from_ref(&row));
    assert_eq!(listed.len(), 1);
    let entry = &listed[0];
    assert_eq!(entry["id"], 11);
    assert_eq!(entry["definitionName"], "no-such-definition");
    assert_eq!(entry["privacy"], "public");
    for absent in [
        "capabilities",
        "indexerUrls",
        "legacyUrls",
        "description",
        "language",
        "encoding",
    ] {
        assert!(entry.get(absent).is_none(), "{absent} should be left out");
    }
    // Only the fields of CardigannSettings: the definition's are unknown.
    assert_eq!(entry["fields"].as_array().unwrap().len(), 11);
}

#[test]
fn every_definition_names_an_encoding_dotnet_knows() {
    let Some(defs) = definitions() else { return };
    let mut unknown = Vec::new();
    defs.all(|def| {
        let encoding = def.encoding.clone().unwrap_or_else(|| "UTF-8".into());
        if indexers::encoding_name(&encoding).is_none() {
            unknown.push(format!("{}: {encoding}", def.file));
        }
    });
    assert!(unknown.is_empty(), "unknown encodings: {unknown:?}");
}

#[test]
fn embedded_definitions_are_the_folders() {
    if definitions().is_none() {
        return;
    }
    let embedded = Definitions::embedded();
    let dir = Definitions::from_dir(definitions_dir());
    assert_eq!(embedded.files(), dir.files());
    assert_eq!(
        embedded.read("thepiratebay").unwrap(),
        dir.read("thepiratebay").unwrap()
    );
}

/// A `Definitions` folder that lacks files (an import interrupted while it
/// copied them, a folder the original never filled): what it lacks comes
/// from the built-in copy, so no indexer loses its definition.
#[test]
fn a_folder_that_lacks_a_definition_falls_back_to_the_built_in_copy() {
    if definitions().is_none() {
        return;
    }
    let dir = std::env::temp_dir().join(format!("unarr-prowlarr-partial-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::copy(
        definitions_dir().join("limetorrents.yml"),
        dir.join("limetorrents.yml"),
    )
    .unwrap();
    let partial = Definitions::from_dir(&dir);
    let builtin = Definitions::embedded();
    assert_eq!(partial.files(), builtin.files());
    assert!(partial.load("thepiratebay").is_ok());
    assert!(partial.load("limetorrents").is_ok());
    assert!(partial.load("no-such-definition").is_err());
    std::fs::remove_dir_all(&dir).unwrap();
}
