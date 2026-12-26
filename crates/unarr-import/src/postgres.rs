//! Read an original PostgreSQL installation directly into Unarr's own
//! PostgreSQL schema. The two connections may point to the same database.
//! The original's tables are only ever read, in one consistent snapshot.

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};

use anyhow::{anyhow, ensure, Context};
use postgres::fallible_iterator::FallibleIterator;
use postgres::types::{ToSql, Type};
use postgres::{Client, Row};
use rusqlite::types::Value;
use unarr_core::sql::Transaction;
use unarr_core::{pg_connect, Db, Personality};

use crate::legacy::{Legacy, Source};
use crate::{lidarr, prowlarr, radarr, sonarr, ImportReport};

/// Import one application's public tables into an empty PostgreSQL target.
/// The original should be stopped. The DSN is never saved or logged.
pub fn import(personality: Personality, dsn: &str, db: &Db) -> anyhow::Result<ImportReport> {
    ensure!(
        db.postgres_version().is_some(),
        "PostgreSQL import needs a PostgreSQL target"
    );
    // Like Db::open_postgres, keep the blocking driver off a Tokio runtime.
    std::thread::scope(|scope| {
        scope
            .spawn(|| {
                let expected = format!("unarr_{}", personality.app_name().to_ascii_lowercase());
                db.call_blocking(move |conn| {
                    let schema: String = conn.query_row("SELECT current_schema()::text", [], |r| r.get(0))?;
                    ensure!(
                        schema == expected,
                        "PostgreSQL target belongs to a different personality"
                    );
                    Ok(())
                })?;
                let source = open(personality, dsn)?;
                let mapped = match personality {
                    Personality::Sonarr => sonarr::import_from(source, db),
                    Personality::Radarr => radarr::import_from(source, db),
                    Personality::Prowlarr => prowlarr::import_from(source, db),
                    Personality::Lidarr => lidarr::import_from(source, db),
                };
                // The file importers include legacy field values in some error
                // contexts. Only forward the messages constructed here.
                mapped.map_err(|error| match error.downcast::<ImportError>() {
                    Ok(safe) => anyhow!(safe),
                    Err(_) => anyhow!(
                        "{} PostgreSQL import failed. Check the source data and use an empty target schema",
                        personality.app_name()
                    ),
                })
            })
            .join()
            .map_err(|_| anyhow!("PostgreSQL import worker failed"))?
    })
}

#[derive(Debug)]
pub(crate) enum ImportError {
    Source(&'static str),
    MissingColumn(&'static str, String),
    UnreadableLibrary(&'static str, usize),
    Occupied,
}

// A missing required column comes from the importer's own field lookup.
// A parse or driver error can contain original values, so discard its chain.
pub(crate) fn source_error(table: &'static str, error: anyhow::Error) -> anyhow::Error {
    match error.downcast::<rusqlite::Error>() {
        Ok(rusqlite::Error::InvalidColumnName(name)) => anyhow!(ImportError::MissingColumn(table, name)),
        _ => anyhow!(ImportError::Source(table)),
    }
}

impl std::fmt::Display for ImportError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Source(table) => write!(f, "could not import PostgreSQL table public.\"{table}\""),
            Self::MissingColumn(table, name) => write!(f, "PostgreSQL source is missing {table}.{name}"),
            Self::UnreadableLibrary(table, count) => {
                write!(f, "none of the {count} rows of {table} can be read")
            }
            Self::Occupied => {
                f.write_str("PostgreSQL target already holds data. Import into an empty schema")
            }
        }
    }
}

impl std::error::Error for ImportError {}

/// Called inside the target transaction, before writing even the shared
/// tables. A previous blank start can already hold users or settings.
/// Lock out other writers until the entire import and its marker commit.
pub(crate) fn require_empty(tx: &Transaction) -> anyhow::Result<()> {
    tx.execute_batch("SET LOCAL row_security = off")?;
    let mut stmt = tx.prepare(
        "SELECT tablename::text FROM pg_catalog.pg_tables
         WHERE schemaname = current_schema() AND tablename <> 'unarr_schema' ORDER BY tablename",
    )?;
    let tables = stmt
        .query_map([], |r| r.get::<_, String>(0))?
        .collect::<Result<Vec<_>, _>>()?;
    ensure!(!tables.is_empty(), "missing Unarr PostgreSQL schema");
    let names: Vec<_> = tables.iter().map(|t| quoted(t)).collect();
    tx.execute_batch(&format!(
        "LOCK TABLE {} IN SHARE ROW EXCLUSIVE MODE",
        names.join(", ")
    ))?;
    let exists: Vec<_> = names
        .iter()
        .map(|name| format!("EXISTS (SELECT 1 FROM {name})"))
        .collect();
    let occupied: bool = tx.query_row(&format!("SELECT {}", exists.join(" OR ")), [], |r| r.get(0))?;
    ensure!(!occupied, ImportError::Occupied);
    Ok(())
}

// Server diagnostics can include field values or private connection details.
fn redact(error: postgres::Error) -> anyhow::Error {
    match error.code() {
        Some(code) => anyhow!("PostgreSQL read failed (SQLSTATE {})", code.code()),
        None => anyhow!("PostgreSQL read failed"),
    }
}

fn open(personality: Personality, dsn: &str) -> anyhow::Result<Legacy> {
    let mut client = pg_connect::connect(dsn)?;
    // This connection is dedicated to the import. Dropping it releases
    // the snapshot on success, error or unwind. RLS must fail the import
    // instead of silently returning a partial library.
    client
        .batch_execute(
            "BEGIN ISOLATION LEVEL REPEATABLE READ READ ONLY;
         SET LOCAL search_path = pg_catalog;
         SET LOCAL row_security = off;
         SET LOCAL TIME ZONE 'UTC';",
        )
        .map_err(redact)?;
    let tables: BTreeSet<String> = client
        .query(
            "SELECT relname::text FROM pg_class
         WHERE relnamespace = 'public'::regnamespace AND relkind IN ('r', 'p')",
            &[],
        )
        .map_err(redact)?
        .into_iter()
        .map(|row| row.try_get(0))
        .collect::<Result<_, _>>()
        .map_err(redact)?;
    let (known, required, min, max): (_, &[&str], _, _) = match personality {
        Personality::Sonarr => (
            sonarr::HANDLED_TABLES,
            &["Series", "Episodes", "EpisodeFiles"],
            sonarr::MIN_MIGRATION,
            sonarr::MAX_KNOWN_MIGRATION,
        ),
        Personality::Radarr => (
            radarr::HANDLED_TABLES,
            &["Movies", "MovieMetadata", "MovieFiles"],
            radarr::MIN_MIGRATION,
            radarr::MAX_KNOWN_MIGRATION,
        ),
        Personality::Prowlarr => (
            prowlarr::HANDLED_TABLES,
            &["Applications", "IndexerProxies"],
            prowlarr::MIN_MIGRATION,
            prowlarr::MAX_KNOWN_MIGRATION,
        ),
        Personality::Lidarr => (
            lidarr::HANDLED_TABLES,
            &[
                "ArtistMetadata",
                "Artists",
                "Albums",
                "AlbumReleases",
                "Tracks",
                "TrackFiles",
            ],
            lidarr::MIN_MIGRATION,
            lidarr::MAX_KNOWN_MIGRATION,
        ),
    };
    for &table in required
        .iter()
        .chain(&[
            "VersionInfo",
            "Users",
            "Config",
            "Indexers",
            "History",
            "Tags",
            "DownloadClients",
            "Notifications",
        ])
        .chain(
            ["RootFolders", "QualityDefinitions", "QualityProfiles"]
                .iter()
                .filter(|_| personality != Personality::Prowlarr),
        )
    {
        ensure!(
            tables.contains(table),
            "{} PostgreSQL source is missing public.\"{table}\". Check the selected application and database",
            personality.app_name()
        );
    }
    let version: i64 = client
        .query_one(r#"SELECT max("Version")::bigint FROM public."VersionInfo""#, &[])
        .and_then(|row| row.try_get(0))
        .map_err(redact)
        .context("reading PostgreSQL VersionInfo")?;
    ensure!(
        (min..=max).contains(&version),
        "{} PostgreSQL migration {version} is outside the supported range {min}..={max}",
        personality.app_name()
    );
    // Do not read unrelated tables from the public schema.
    let tables = tables
        .into_iter()
        .filter(|t| {
            known.contains(&t.as_str())
                || matches!(t.as_str(), "Commands" | "NotificationStatus" | "MetadataFiles")
        })
        .collect::<BTreeSet<_>>();
    let sequences = sequences(&mut client, &tables)?;
    Ok(Legacy {
        source: Source::Postgres(Box::new(Reader(RefCell::new(client)))),
        version,
        tables,
        sequences,
    })
}

// Serial and identity sequences can run ahead of max(Id) after deletion.
// Their current values are independent of MVCC, so stop the originals first.
fn sequences(client: &mut Client, tables: &BTreeSet<String>) -> anyhow::Result<BTreeMap<String, i64>> {
    let mut result = BTreeMap::new();
    let names: Vec<&str> = tables.iter().map(String::as_str).collect();
    let rows = client
        .query(
            "SELECT c.relname::text, pg_sequence_last_value(s.oid)
         FROM pg_class c
         JOIN pg_attribute a ON a.attrelid = c.oid AND a.attname = 'Id'
         JOIN pg_depend d ON d.refobjid = c.oid AND d.refobjsubid = a.attnum
             AND d.classid = 'pg_class'::regclass AND d.refclassid = 'pg_class'::regclass
             AND d.deptype IN ('a', 'i')
         JOIN pg_class s ON s.oid = d.objid AND s.relkind = 'S'
         WHERE c.relnamespace = 'public'::regnamespace AND c.relname::text = ANY($1::text[])",
            &[&names],
        )
        .map_err(redact)
        .context("reading original PostgreSQL id sequences (grant SELECT on the sequences)")?;
    for row in rows {
        if let Some(value) = row.try_get::<_, Option<i64>>(1).map_err(redact)? {
            result.insert(row.try_get(0).map_err(redact)?, value);
        }
    }
    Ok(result)
}

pub(crate) struct Reader(RefCell<Client>);

impl Reader {
    pub(crate) fn count(&self, table: &str) -> anyhow::Result<i64> {
        self.0
            .borrow_mut()
            .query_one(&format!("SELECT count(*) FROM public.{}", quoted(table)), &[])
            .and_then(|row| row.try_get(0))
            .map_err(redact)
    }

    // Project each column into the scalar types the shared mapping already
    // consumes. Process a row at a time, including Lidarr's music data.
    pub(crate) fn rows(
        &self,
        table: &str,
        fields: &str,
        mut visit: impl FnMut(&[String], &[Value]) -> anyhow::Result<()>,
    ) -> anyhow::Result<()> {
        let mut client = self.0.borrow_mut();
        let relation = format!("public.{}", quoted(table));
        let schema = client
            .prepare(&format!("SELECT * FROM {relation}"))
            .map_err(redact)?;
        let projection = schema
            .columns()
            .iter()
            .map(|column| {
                let name = quoted(column.name());
                let expr = project(&name, column.type_())?;
                Ok(format!("{expr} AS {name}"))
            })
            .collect::<anyhow::Result<Vec<_>>>()?
            .join(", ");
        let sql = format!(
            r#"SELECT {fields} FROM (SELECT {projection} FROM {relation}) AS original ORDER BY "Id""#
        );
        let select = client.prepare(&sql).map_err(redact)?;
        let names: Vec<String> = select.columns().iter().map(|c| c.name().to_owned()).collect();
        let mut rows = client
            .query_raw(&select, std::iter::empty::<&(dyn ToSql + Sync)>())
            .map_err(redact)?;
        let mut values = Vec::with_capacity(names.len());
        while let Some(row) = rows.next().map_err(redact)? {
            values.clear();
            for (i, column) in select.columns().iter().enumerate() {
                values.push(decode(&row, i, column.type_())?);
            }
            visit(&names, &values)?;
        }
        Ok(())
    }
}

fn quoted(name: &str) -> String {
    format!("\"{}\"", name.replace('"', "\"\""))
}

fn project(name: &str, ty: &Type) -> anyhow::Result<String> {
    Ok(match *ty {
        Type::INT2 | Type::INT4 | Type::INT8 => format!("{name}::bigint"),
        Type::BOOL => format!("{name}::integer::bigint"),
        Type::FLOAT4 | Type::FLOAT8 | Type::NUMERIC if name == "\"Interval\"" => format!("{name}::bigint"),
        Type::FLOAT4 | Type::FLOAT8 | Type::NUMERIC => format!("{name}::double precision"),
        Type::BYTEA => name.to_string(),
        Type::TEXT | Type::VARCHAR | Type::BPCHAR | Type::UUID | Type::JSON | Type::JSONB => {
            format!("{name}::text")
        }
        Type::DATE | Type::TIMESTAMP | Type::TIMESTAMPTZ => {
            // Npgsql can map .NET's minimum/maximum to infinity. Timestamp
            // without time zone is UTC in the originals, timestamptz uses
            // our transaction's UTC time zone. Keep microseconds for Lidarr.
            let (lo, hi, output) = if *ty == Type::DATE {
                (
                    "0001-01-01",
                    "9999-12-31",
                    format!("to_char({name}, 'YYYY-MM-DD')"),
                )
            } else {
                (
                    "0001-01-01T00:00:00Z",
                    "9999-12-31T23:59:59.999999Z",
                    format!(
                        r#"rtrim(rtrim(to_char({name}, 'YYYY-MM-DD"T"HH24:MI:SS.US'), '0'), '.') || 'Z'"#
                    ),
                )
            };
            format!("CASE {name} WHEN '-infinity' THEN '{lo}' WHEN 'infinity' THEN '{hi}' ELSE {output} END")
        }
        _ => anyhow::bail!("unsupported column type in PostgreSQL source"),
    })
}

fn decode(row: &Row, index: usize, ty: &Type) -> anyhow::Result<Value> {
    let value = match *ty {
        Type::INT8 => row
            .try_get::<_, Option<i64>>(index)
            .map_err(redact)?
            .map(Value::Integer),
        Type::FLOAT8 => row
            .try_get::<_, Option<f64>>(index)
            .map_err(redact)?
            .map(Value::Real),
        Type::TEXT => row
            .try_get::<_, Option<String>>(index)
            .map_err(redact)?
            .map(Value::Text),
        Type::BYTEA => row
            .try_get::<_, Option<Vec<u8>>>(index)
            .map_err(redact)?
            .map(Value::Blob),
        _ => anyhow::bail!("unexpected PostgreSQL result type"),
    };
    Ok(value.unwrap_or(Value::Null))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quoted_identifiers_and_unsupported_types() {
        assert_eq!(quoted("Test\"Quote"), "\"Test\"\"Quote\"");
        assert!(project("\"Unknown\"", &Type::POINT).is_err());
    }

    #[test]
    #[ignore = "requires scripts/test-postgres.py --fixtures"]
    fn native_rows_and_snapshot() -> anyhow::Result<()> {
        let dsn = std::env::var("UNARR_TEST_SONARR_POSTGRES")?;
        let legacy = open(Personality::Sonarr, &dsn)?;
        let Source::Postgres(reader) = &legacy.source else {
            unreachable!()
        };
        let settings = reader.0.borrow_mut().query_one(
            "SELECT current_setting('transaction_read_only'), current_setting('transaction_isolation')",
            &[],
        )?;
        assert_eq!(settings.get::<_, &str>(0), "on");
        assert_eq!(settings.get::<_, &str>(1), "repeatable read");
        let mut found = false;
        legacy.rows("Tags", "*", |row| {
            if row.req::<i64>("Id")? == 1 {
                found = true;
                assert_eq!(row.req::<String>("TestTimestamp")?, "2026-04-05T11:14:15.123456Z");
                assert_eq!(row.req::<Vec<u8>>("TestBytes")?, [0, 1, 255]);
                assert_eq!(row.json_opt("TestJson")?, Some(serde_json::json!({"a": 1})));
                assert_eq!(row.req::<f64>("TestNumber")?, 123.125);
                assert_eq!(row.opt::<String>("TestNull")?, None);
                assert_eq!(
                    row.req::<String>("TestUuid")?,
                    "d876089a-6e91-4c5e-a716-6ab49aa363d4"
                );
                assert_eq!(row.req::<i64>("TestBoolean")?, 1);
                assert_eq!(row.req::<String>("Test\"Quote")?, "quoted value");
            }
            Ok(())
        })?;
        assert!(found);
        Ok(())
    }

    // Only ever initialise a new test schema on the harness's disposable server.
    fn fresh_target(app: Personality) -> anyhow::Result<Db> {
        let target = std::env::var("UNARR_TEST_POSTGRES_BACKEND")?;
        let schema = format!("unarr_{}", app.app_name().to_ascii_lowercase());
        let mut check = pg_connect::connect(&target)?;
        ensure!(
            !check
                .query_one(
                    "SELECT EXISTS (SELECT FROM pg_namespace WHERE nspname = $1)",
                    &[&schema]
                )?
                .get::<_, bool>(0),
            "requires an empty test database"
        );
        Db::open_postgres(&target, app)
    }

    #[test]
    #[ignore = "requires scripts/test-postgres.py --fixtures"]
    fn settings_alone_block_import() -> anyhow::Result<()> {
        use unarr_core::store::{catalog, config};
        let dsn = std::env::var("UNARR_TEST_SONARR_POSTGRES")?;
        let target = fresh_target(Personality::Sonarr)?;
        target.call_blocking(|conn| config::set_config(conn, "sentinel", "existing"))?;
        let err = import(Personality::Sonarr, &dsn, &target).unwrap_err();
        assert!(matches!(
            err.downcast_ref::<ImportError>(),
            Some(ImportError::Occupied)
        ));
        target.call_blocking(|conn| {
            assert_eq!(config::config(conn, "sentinel")?.as_deref(), Some("existing"));
            assert!(config::meta(conn, "source.app")?.is_none());
            assert!(catalog::list_tags(conn)?.is_empty());
            Ok(())
        })
    }

    #[test]
    #[ignore = "requires scripts/test-postgres.py --fixtures"]
    fn marker_failure_rolls_back_the_entire_import() -> anyhow::Result<()> {
        use unarr_core::{movies::store as movies, store::config};
        let dsn = std::env::var("UNARR_TEST_RADARR_POSTGRES")?;
        let target = fresh_target(Personality::Radarr)?;
        target.call_blocking(|conn| {
            conn.execute_batch("ALTER TABLE meta ADD CONSTRAINT reject_marker CHECK (key <> 'source.app')")?;
            Ok(())
        })?;
        let err = import(Personality::Radarr, &dsn, &target).unwrap_err();
        assert!(!format!("{err:#}").contains(&dsn));
        target.call_blocking(|conn| {
            assert_eq!(movies::count_movies(conn)?, 0);
            assert!(config::meta(conn, "source.app")?.is_none());
            assert!(config::all_config(conn)?.is_empty());
            conn.execute_batch("ALTER TABLE meta DROP CONSTRAINT reject_marker")?;
            Ok(())
        })?;
        let report = import(Personality::Radarr, &dsn, &target)?;
        assert!(report.counts["Movies"] > 0);
        Ok(())
    }
}
