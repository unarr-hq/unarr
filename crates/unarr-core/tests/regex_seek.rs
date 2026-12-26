//! The seek pre-filter of `fancy-regex`, which the parser's patterns and
//! the custom formats' conditions are built with, is marked experimental
//! upstream: it must never change a match. Every condition of the two
//! fixture libraries' custom formats is matched against every release name
//! of their history, raw and as the movie parser simplifies it, with and
//! without seek. The parser itself is covered by the parser vectors.
//!
//! The same for what `parser::dotnet` makes of a pattern: no condition of the
//! libraries nor of the TRaSH guides (as Recyclarr sends them) may match
//! otherwise than as it is written.

use std::collections::BTreeSet;
use std::path::Path;

fn fixtures() -> std::path::PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures")
}

fn read(db: &Path, sql: &str) -> Vec<String> {
    let conn = rusqlite::Connection::open_with_flags(db, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
    let mut stmt = conn.prepare(sql).unwrap();
    let rows = stmt
        .query_map([], |r| r.get::<_, Option<String>>(0))
        .unwrap()
        .filter_map(|r| r.unwrap())
        .collect();
    rows
}

/// The patterns of the guides, in what Recyclarr sent to the originals.
fn guide_patterns(value: &serde_json::Value, out: &mut BTreeSet<String>) {
    let implementation = value["implementation"].as_str().unwrap_or("");
    if ["ReleaseTitle", "ReleaseGroup", "Edition"]
        .iter()
        .any(|kind| implementation == format!("{kind}Specification"))
    {
        let fields = value["fields"].as_array().into_iter().flatten();
        out.extend(fields.filter_map(|f| f["value"].as_str().map(str::to_string)));
    }
    match value {
        serde_json::Value::Array(items) => items.iter().for_each(|v| guide_patterns(v, out)),
        serde_json::Value::Object(items) => items.values().for_each(|v| guide_patterns(v, out)),
        _ => {}
    }
}

#[test]
fn seek_changes_no_custom_format_match() {
    let mut patterns = BTreeSet::new();
    let mut names = BTreeSet::new();
    for app in ["sonarr", "radarr"] {
        let db = fixtures().join(app).join(format!("{app}.db"));
        for specs in read(&db, "SELECT Specifications FROM CustomFormats") {
            let specs: serde_json::Value = serde_json::from_str(&specs).unwrap();
            for spec in specs.as_array().unwrap() {
                if let Some(value) = spec["body"]["value"].as_str() {
                    if !value.trim().is_empty() {
                        patterns.insert(value.to_string());
                    }
                }
            }
        }
        names.extend(read(&db, "SELECT DISTINCT SourceTitle FROM History"));
    }
    for app in ["sonarr", "radarr"] {
        let file = fixtures().join(format!("recyclarr/{app}-exchange.json"));
        let exchange = serde_json::from_str(&std::fs::read_to_string(file).unwrap()).unwrap();
        guide_patterns(&exchange, &mut patterns);
    }
    let mut inputs: Vec<String> = Vec::new();
    for name in &names {
        inputs.push(name.clone());
        if let Some(parsed) = unarr_core::movies::parser::parse_movie_title(name, false) {
            inputs.push(parsed.simple_release_title);
            inputs.extend(parsed.release_group);
        }
    }
    assert!(
        patterns.len() > 300 && inputs.len() > 1000,
        "{} patterns, {} inputs",
        patterns.len(),
        inputs.len()
    );
    let mut differences = Vec::new();
    for pattern in &patterns {
        // As `customformat::compiled` builds them, with and without seek.
        let build = |seek| {
            fancy_regex::RegexBuilder::new(pattern)
                .case_insensitive(true)
                .seek(seek)
                .build()
        };
        let (Ok(plain), Ok(seeking)) = (build(false), build(true)) else {
            assert!(
                build(false).is_err() && build(true).is_err(),
                "{pattern}: built one way only"
            );
            continue;
        };
        let translated = unarr_core::customformat::compile(pattern).unwrap();
        for input in &inputs {
            let span = |re: &fancy_regex::Regex| re.find(input).ok().flatten().map(|m| m.range());
            if span(&plain) != span(&seeking) || span(&plain) != span(&translated) {
                differences.push(format!("{pattern:?} on {input:?}"));
            }
        }
    }
    assert!(
        differences.is_empty(),
        "{} differences: {:#?}",
        differences.len(),
        &differences[..differences.len().min(10)]
    );
}
