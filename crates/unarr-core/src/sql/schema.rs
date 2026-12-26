//! PostgreSQL DDL for Unarr's own tables. Each personality gets a schema
//! and a dedicated, session-locked writer. No tables in public are used.

use std::collections::HashMap;

use anyhow::{ensure, Context};
use postgres::Client;

use super::pg_error;
use crate::{db, Personality};

/// The caller keeps this connection until the database thread stops. The
/// lock is session-scoped: committing a migration must not let a second
/// writer start while the first still has the library in its caches.
pub(crate) fn migrate(pg: &mut Client, personality: Personality) -> anyhow::Result<()> {
    let schema = format!("unarr_{}", personality.app_name().to_ascii_lowercase());
    let steps = db::migrations(personality);
    let mut tx = pg.transaction().map_err(pg_error)?;
    // Do not search user-controlled schemas from the DSN. pg_catalog stays
    // implicitly first; pg_temp is explicitly last so it cannot shadow tables.
    tx.batch_execute(
        "SET search_path = pg_catalog; SET TIME ZONE 'UTC'; SET standard_conforming_strings = on",
    )
    .map_err(pg_error)?;
    // A rapid restart can race the server cleaning up the previous session
    // after the client has closed its socket. Allow a brief handover.
    tx.batch_execute("SET LOCAL lock_timeout = '500ms'")
        .map_err(pg_error)?;
    if let Err(error) = tx.query_one(
        "SELECT pg_advisory_lock($1, $2)",
        &[&0x554e4152_i32, &i32::from(personality.default_port())],
    ) {
        if error.code() == Some(&postgres::error::SqlState::LOCK_NOT_AVAILABLE) {
            anyhow::bail!("another instance is already using PostgreSQL schema {schema}");
        }
        return Err(pg_error(error).into());
    }
    tx.batch_execute("SET LOCAL lock_timeout = DEFAULT")
        .map_err(pg_error)?;

    // A pre-created schema allows a dedicated role without database CREATE.
    // Do not run migrations against objects under a different role's control.
    if let Some(existing) = tx
        .query_opt(
            "SELECT pg_get_userbyid(nspowner) = current_user FROM pg_namespace WHERE nspname = $1",
            &[&schema],
        )
        .map_err(pg_error)?
    {
        ensure!(
            existing.get::<_, bool>(0),
            "PostgreSQL schema {schema} must belong to the connected role"
        );
    } else {
        tx.batch_execute(&format!("CREATE SCHEMA {schema}"))
            .map_err(pg_error)?;
    }
    tx.batch_execute(&format!(
        "SET search_path = {schema}, pg_temp;
         CREATE TABLE IF NOT EXISTS unarr_schema (
             singleton boolean PRIMARY KEY DEFAULT true CHECK (singleton),
             version bigint NOT NULL CHECK (version >= 0)
         );
         INSERT INTO unarr_schema (version) VALUES (0) ON CONFLICT DO NOTHING"
    ))
    .map_err(pg_error)?;
    let current: i64 = tx
        .query_one("SELECT version FROM unarr_schema", &[])
        .map_err(pg_error)?
        .get(0);
    let current = usize::try_from(current)?;
    ensure!(
        current <= steps.len(),
        "PostgreSQL schema version {current} is newer than this build ({})",
        steps.len()
    );
    for (index, step) in steps.iter().enumerate().skip(current) {
        let version = index + 1;
        tracing::info!(version, %schema, "applying PostgreSQL schema migration");
        if *step == db::RADARR_MEDIA_INFO_STREAMS {
            tx.batch_execute(RADARR_MEDIA_INFO_STREAMS).map_err(pg_error)?;
        } else {
            tx.batch_execute(&ddl(step))
                .map_err(pg_error)
                .with_context(|| format!("applying PostgreSQL migration {version} to {schema}"))?;
        }
        if index == 0 {
            // Most stores supply their own IDs. These tables also accept
            // inserts without one, including after inserts with explicit
            // IDs. An identity alone would start over at 1 in those cases.
            for table in implicit_ids(personality) {
                tx.batch_execute(&format!(
                    "CREATE FUNCTION next_{table}_id() RETURNS bigint LANGUAGE sql
                     AS 'SELECT coalesce(max(id), 0) + 1 FROM {schema}.{table}';
                     ALTER TABLE {table} ALTER COLUMN id SET DEFAULT next_{table}_id()"
                ))
                .map_err(pg_error)?;
            }
        }
        tx.execute("UPDATE unarr_schema SET version = $1", &[&(version as i64)])
            .map_err(pg_error)?;
    }
    tx.commit().map_err(pg_error)?;
    Ok(())
}

fn implicit_ids(personality: Personality) -> &'static [&'static str] {
    match personality {
        Personality::Sonarr | Personality::Lidarr => &["tags"],
        Personality::Radarr => &["tags", "extra_files"],
        Personality::Prowlarr => &[
            "tags",
            "history",
            "app_sync_profiles",
            "application_indexer_mapping",
        ],
    }
}

/// Only the shared, checked-in DDL goes through here. Keep the order,
/// indexes and foreign keys of each migration. SQLite integers and reals
/// have 64 bits. C collation gives binary comparison of UTC strings.
fn ddl(sql: &str) -> String {
    sql.replace(
        "INTEGER PRIMARY KEY AUTOINCREMENT",
        "BIGINT GENERATED BY DEFAULT AS IDENTITY PRIMARY KEY",
    )
    .replace("INTEGER", "BIGINT")
    .replace("REAL", "DOUBLE PRECISION")
    .replace("TEXT", "TEXT COLLATE pg_catalog.\"C\"")
}

/// Ordered keys, including composite keys (providers, seasons, etc.).
pub(crate) fn primary_keys(pg: &mut Client) -> anyhow::Result<HashMap<String, Vec<String>>> {
    let rows = pg
        .query(
            "SELECT c.relname::text, a.attname::text
             FROM pg_catalog.pg_constraint AS k
             JOIN pg_catalog.pg_class AS c ON c.oid = k.conrelid
             JOIN pg_catalog.pg_namespace AS n ON n.oid = c.relnamespace
             CROSS JOIN LATERAL unnest(k.conkey) WITH ORDINALITY AS col(num, ord)
             JOIN pg_catalog.pg_attribute AS a ON a.attrelid = c.oid AND a.attnum = col.num
             WHERE k.contype = 'p' AND n.nspname = current_schema()
             ORDER BY c.relname, col.ord",
            &[],
        )
        .map_err(pg_error)?;
    let mut keys = HashMap::<String, Vec<String>>::new();
    for row in rows {
        keys.entry(row.get(0)).or_default().push(row.get(1));
    }
    Ok(keys)
}

/// Native equivalent of Radarr's migration 243. A malformed document
/// invalidates only that file's cached metadata. Leave already converted
/// documents alone.
pub(super) const RADARR_MEDIA_INFO_STREAMS: &str = r#"
DO $unarr$
DECLARE
    file record;
    doc jsonb;
    audio jsonb;
    subtitles jsonb;
BEGIN
    FOR file IN SELECT id, media_info FROM movie_files WHERE trim(media_info) <> '' LOOP
        BEGIN
            doc := file.media_info::jsonb;
        EXCEPTION WHEN data_exception THEN
            UPDATE movie_files SET media_info = NULL WHERE id = file.id;
            CONTINUE;
        END;
        IF jsonb_typeof(doc->'audioStreams') = 'array' AND jsonb_typeof(doc->'subtitleStreams') = 'array' THEN
            CONTINUE;
        END IF;
        IF coalesce(jsonb_typeof(doc->'audioLanguages'), 'null') = 'null'
           AND coalesce(jsonb_typeof(doc->'subtitles'), 'null') = 'null' THEN
            CONTINUE;
        END IF;
        IF jsonb_typeof(doc->'audioLanguages') IS DISTINCT FROM 'array'
           OR jsonb_typeof(doc->'subtitles') IS DISTINCT FROM 'array' THEN
            UPDATE movie_files SET media_info = NULL WHERE id = file.id;
            CONTINUE;
        END IF;
        SELECT jsonb_agg(jsonb_build_object('language', lang) ||
            CASE WHEN pos = 1 THEN jsonb_build_object(
                'format', doc->'audioFormat', 'codecId', doc->'audioCodecID',
                'profile', doc->'audioProfile', 'bitrate', doc->'audioBitrate',
                'channels', doc->'audioChannels', 'channelPositions', doc->'audioChannelPositions')
            ELSE '{}'::jsonb END ORDER BY pos)
        INTO audio
        FROM jsonb_array_elements(CASE WHEN doc->'audioLanguages' = '[]'::jsonb
            THEN '["und"]'::jsonb ELSE doc->'audioLanguages' END) WITH ORDINALITY AS a(lang, pos);
        SELECT jsonb_agg(jsonb_build_object('language', lang) ORDER BY pos)
        INTO subtitles
        FROM jsonb_array_elements(doc->'subtitles') WITH ORDINALITY AS s(lang, pos);
        doc := doc - ARRAY['audioLanguages', 'audioFormat', 'audioCodecID', 'audioProfile',
                           'audioBitrate', 'audioChannels', 'audioChannelPositions', 'subtitles'];
        UPDATE movie_files SET media_info = (doc || jsonb_build_object(
            'audioStreams', audio, 'subtitleStreams', coalesce(subtitles, '[]'::jsonb)))::text
        WHERE id = file.id;
    END LOOP;
    UPDATE movie_metadata SET last_info_sync = '2026-01-01T00:00:00Z';
END $unarr$;
"#;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "requires a disposable PostgreSQL database; see scripts/test-postgres.py"]
    fn postgres_schema() -> anyhow::Result<()> {
        let dsn = std::env::var("UNARR_TEST_POSTGRES_BACKEND")?;
        let connect = || crate::pg_connect::connect(&dsn);
        let mut pg = connect()?;
        // This test intentionally changes version numbers. Refuse to run
        // against a database with Unarr schemas already in it.
        ensure!(
            !pg.query_one(
                "SELECT EXISTS(SELECT FROM pg_namespace WHERE nspname LIKE 'unarr%')",
                &[]
            )?
            .get::<_, bool>(0),
            "run with scripts/test-postgres.py in a fresh database"
        );
        pg.batch_execute("CREATE TEMP TABLE tags (unexpected text)")?;
        for p in [
            Personality::Sonarr,
            Personality::Radarr,
            Personality::Prowlarr,
            Personality::Lidarr,
        ] {
            migrate(&mut pg, p)?;
            assert_eq!(
                pg.query_one("SELECT version FROM unarr_schema", &[])?
                    .get::<_, i64>(0),
                db::migrations(p).len() as i64
            );
            let keys = primary_keys(&mut pg)?;
            assert_eq!(keys["providers"], ["kind", "id"]);
            // Each schema has its own tags. A temporary table with the
            // same name cannot shadow it. Comparison stays case-sensitive.
            pg.batch_execute("INSERT INTO tags(id, label) VALUES (17,'Tag')")?;
            assert_eq!(
                pg.query_one("INSERT INTO tags(label) VALUES ('tag') RETURNING id", &[])?
                    .get::<_, i64>(0),
                18
            );
            assert!(migrate(&mut connect()?, p)
                .unwrap_err()
                .to_string()
                .contains("another instance"));
        }
        pg.batch_execute(
            r#"UPDATE unarr_sonarr.unarr_schema SET version = 999;
            UPDATE unarr_radarr.unarr_schema SET version = 2;
            INSERT INTO unarr_radarr.movie_files(id, movie_id, relative_path, date_added, media_info) VALUES
                (1,1,'','', '{"audioLanguages":["ita","eng"],"subtitles":["deu"],"audioCodecID":"abc"}'),
                (2,2,'','', '{"audioLanguages":[],"subtitles":[]}'),
                (3,3,'','', 'malformed'),
                (4,4,'','', '{"audioStreams":[],"subtitleStreams":[]}');"#,
        )?;
        pg.close()?;
        let mut reopened = connect()?;
        assert!(migrate(&mut reopened, Personality::Sonarr)
            .unwrap_err()
            .to_string()
            .contains("newer"));
        migrate(&mut reopened, Personality::Radarr)?;
        let info = reopened.query("SELECT media_info FROM movie_files ORDER BY id", &[])?;
        let first: serde_json::Value = serde_json::from_str(info[0].get(0))?;
        assert_eq!(first["audioStreams"][0]["codecId"], "abc");
        assert_eq!(first["audioStreams"][1]["language"], "eng");
        assert_eq!(first["subtitleStreams"][0]["language"], "deu");
        assert!(first.get("audioLanguages").is_none());
        let second: serde_json::Value = serde_json::from_str(info[1].get(0))?;
        assert_eq!(second["audioStreams"][0]["language"], "und");
        assert!(info[2].get::<_, Option<String>>(0).is_none());
        assert_eq!(
            info[3].get::<_, &str>(0),
            r#"{"audioStreams":[],"subtitleStreams":[]}"#
        );
        Ok(())
    }
}
