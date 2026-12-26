//! Compare a direct PostgreSQL-to-PostgreSQL import to the established
//! importer on the same, anonymised library. Only the test oracle uses
//! SQLite. Run with `python3 scripts/test-postgres.py --fixtures`.
#![cfg(feature = "postgres")]

use std::path::Path;

use anyhow::{ensure, Context, Result};
use rusqlite::types::Value;
use unarr_core::{pg_connect, store::config, time, Db, Personality};
use unarr_import::{lidarr, postgres, prowlarr, radarr, sonarr};

struct Table {
    name: String,
    columns: Vec<String>,
    query: String,
}

// Compare every persisted field in primary key order. Get the shape from
// the reference schema rather than maintaining a second list of columns.
fn tables(reference: &Db) -> Result<Vec<Table>> {
    reference.call_blocking(|conn| {
        let conn = conn.as_sqlite_mut().unwrap();
        let mut tables = conn.prepare(
            "SELECT name FROM sqlite_master WHERE type='table' AND name NOT LIKE 'sqlite_%' ORDER BY name",
        )?;
        let mut result = Vec::new();
        for table in tables.query_map([], |row| row.get::<_, String>(0))? {
            let name = table?;
            let mut columns = Vec::new();
            let mut keys = Vec::new();
            let mut stmt = conn.prepare("SELECT name, pk FROM pragma_table_info(?1) ORDER BY cid")?;
            let mut rows = stmt.query([&name])?;
            while let Some(row) = rows.next()? {
                let column: String = row.get(0)?;
                if row.get::<_, i64>(1)? != 0 {
                    keys.push(column.clone());
                }
                columns.push(column);
            }
            // The source and time differ by construction. PostgreSQL has
            // no sequence row when nextval has never been called.
            let filter = match name.as_str() {
                "meta" => {
                    "WHERE key NOT IN ('source.path', 'imported_at')
                           AND NOT (key LIKE 'sequence.%' AND value = '0')"
                }
                "sequences" => "WHERE value <> 0",
                _ => "",
            };
            let query = format!(
                "SELECT {} FROM {name} {filter} ORDER BY {}",
                columns.join(","),
                keys.join(",")
            );
            result.push(Table { name, columns, query });
        }
        Ok(result)
    })
}

fn rows(db: &Db, table: &Table) -> Result<Vec<Vec<Value>>> {
    let sql = table.query.clone();
    let width = table.columns.len();
    db.call_blocking(move |conn| {
        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt.query_map([], |row| (0..width).map(|col| row.get(col)).collect())?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    })
}

fn equal(a: &Value, b: &Value) -> bool {
    if a == b {
        return true;
    }
    if let (Value::Text(a), Value::Text(b)) = (a, b) {
        // .NET writes seven fractional digits. PostgreSQL stores six.
        if let (Some(a), Some(b)) = (time::parse_utc_precise(a), time::parse_utc_precise(b)) {
            return a.timestamp_micros() == b.timestamp_micros();
        }
        // The two media-info migrations can order JSON object keys differently.
        if let (Ok(a), Ok(b)) = (
            serde_json::from_str::<serde_json::Value>(a),
            serde_json::from_str::<serde_json::Value>(b),
        ) {
            return a == b;
        }
    }
    false
}

fn compare(p: Personality, reference: &Db, imported: &Db) -> Result<()> {
    for table in tables(reference)? {
        let expected = rows(reference, &table)?;
        let actual = rows(imported, &table).with_context(|| format!("reading {}", table.name))?;
        assert_eq!(expected.len(), actual.len(), "{p:?} {}", table.name);
        for (i, (a, b)) in expected.iter().zip(&actual).enumerate() {
            for ((a, b), column) in a.iter().zip(b).zip(&table.columns) {
                // Sonarr stamps extra files at import time.
                if p == Personality::Sonarr && table.name == "extra_files" && column == "last_updated" {
                    continue;
                }
                ensure!(
                    equal(a, b),
                    "{p:?} {} row {i} column {column} differs",
                    table.name
                );
            }
        }
    }
    Ok(())
}

fn fresh_target(destination: &str, p: Personality) -> Result<Db> {
    let mut check = pg_connect::connect(destination)?;
    let schema = format!("unarr_{}", p.app_name().to_ascii_lowercase());
    ensure!(
        !check
            .query_one(
                "SELECT EXISTS (SELECT FROM pg_namespace WHERE nspname = $1)",
                &[&schema]
            )?
            .get::<_, bool>(0),
        "use scripts/test-postgres.py --fixtures with an empty target"
    );
    Db::open_postgres(destination, p)
}

fn parity(p: Personality) -> Result<()> {
    let app = p.app_name();
    let source = std::env::var(format!("UNARR_TEST_{}_POSTGRES", app.to_ascii_uppercase()))?;
    let destination = std::env::var("UNARR_TEST_POSTGRES_BACKEND")?;
    let mut reader = pg_connect::connect(&source)?;
    assert_eq!(
        reader
            .query_one("SHOW transaction_read_only", &[])?
            .get::<_, &str>(0),
        "on"
    );
    let imported = fresh_target(&destination, p)?;
    if p == Personality::Sonarr {
        assert!(postgres::import(Personality::Radarr, &source, &imported).is_err());
        assert!(postgres::import(p, &source, &Db::open_in_memory()?).is_err());
        for bad in ["UNARR_TEST_RADARR_POSTGRES", "UNARR_TEST_FUTURE_POSTGRES"] {
            let bad = std::env::var(bad)?;
            let failure = postgres::import(p, &bad, &imported).unwrap_err();
            assert!(!format!("{failure:#}").contains(&bad));
            imported.call_blocking(|c| {
                assert!(config::meta(c, "source.app")?.is_none());
                assert!(unarr_core::store::catalog::list_tags(c)?.is_empty());
                Ok(())
            })?;
        }
    }
    let actual = postgres::import(p, &source, &imported).context("importing a PostgreSQL original")?;
    imported.close();
    let reopened = Db::open_postgres(&destination, p)?;
    reopened.call_blocking(move |c| {
        assert!(c.is_postgres());
        assert_eq!(config::meta(c, "source.app")?.as_deref(), Some(app));
        assert_eq!(config::meta(c, "source.path")?.as_deref(), Some("PostgreSQL"));
        Ok(())
    })?;
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/fixtures")
        .join(app.to_ascii_lowercase())
        .join(p.legacy_db_file());
    let reference = Db::open_in_memory_for(p)?;
    let expected = match p {
        Personality::Sonarr => sonarr::import(&path, &reference),
        Personality::Radarr => radarr::import(&path, &reference),
        Personality::Lidarr => lidarr::import(&path, &reference),
        Personality::Prowlarr => prowlarr::import(&path, &reference),
    }
    .context("importing the reference fixture")?;
    assert_eq!(expected.migration_version, actual.migration_version);
    assert_eq!(expected.counts, actual.counts);
    assert_eq!(expected.skipped, actual.skipped);
    assert!(postgres::import(p, &source, &reopened).is_err());
    compare(p, &reference, &reopened)
}

#[test]
#[ignore = "requires scripts/test-postgres.py --fixtures"]
fn sonarr() -> Result<()> {
    parity(Personality::Sonarr)
}

#[test]
#[ignore = "requires scripts/test-postgres.py --fixtures"]
fn sonarr_distinguishes_bad_rows_from_an_unreadable_library() -> Result<()> {
    use unarr_core::store::{catalog, episodes, series};

    let p = Personality::Sonarr;
    let db = fresh_target(&std::env::var("UNARR_TEST_BAD_ROWS_POSTGRES_BACKEND")?, p)?;
    let missing = std::env::var("UNARR_TEST_MISSING_COLUMN_POSTGRES")?;
    let err = postgres::import(p, &missing, &db).unwrap_err();
    assert!(format!("{err:#}").contains("Added"), "{err:#}");
    let unreadable = std::env::var("UNARR_TEST_UNREADABLE_POSTGRES")?;
    assert!(postgres::import(p, &unreadable, &db).is_err());
    db.call_blocking(|c| {
        assert!(config::meta(c, "source.app")?.is_none());
        assert_eq!(series::count(c)?, 0);
        Ok(())
    })?;

    // Retry on the same target. A duplicate tag label violates a unique
    // constraint, but its savepoint must leave the transaction usable.
    let source = std::env::var("UNARR_TEST_BAD_ROWS_POSTGRES")?;
    let report = postgres::import(p, &source, &db)?;
    assert_eq!(report.counts["EpisodeFiles"], 345);
    db.call_blocking(|c| {
        assert_eq!(catalog::list_tags(c)?.len(), 2);
        assert_eq!(series::count(c)?, 38);
        let first = series::get(c, 1)?.unwrap();
        assert_eq!(time::format_utc(first.added), "0001-01-01T00:00:00Z");
        assert_eq!(first.actors, serde_json::json!([]));
        assert_eq!(first.tags, [1, 999]);
        assert!(episodes::get_file(c, 361)?.is_none());
        assert!(episodes::get_file(c, 362)?.is_some());
        Ok(())
    })
}

#[test]
#[ignore = "requires scripts/test-postgres.py --fixtures"]
fn radarr() -> Result<()> {
    parity(Personality::Radarr)
}

#[test]
#[ignore = "requires scripts/test-postgres.py --fixtures"]
fn prowlarr() -> Result<()> {
    parity(Personality::Prowlarr)
}

#[test]
#[ignore = "requires scripts/test-postgres.py --fixtures"]
fn lidarr() -> Result<()> {
    parity(Personality::Lidarr)
}
