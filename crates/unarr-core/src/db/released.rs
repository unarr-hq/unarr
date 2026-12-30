//! The databases released versions wrote, and the migrations that made them.
//! `docs/releasing.md` says what to add with a new migration.

use super::*;

/// Of every personality: the schema level of the first release, and the
/// start of the SHA-256 of each migration, in order.
const LEVELS: [(Personality, usize, &[&str]); 4] = [
    (
        Personality::Sonarr,
        11,
        &[
            "942a63f835a598af",
            "b93e9a6426eed26c",
            "59a165564cfe61a8",
            "5118b5e54580c21c",
            "c36f0c0ca45001c6",
            "4a4353af7a9e8ccd",
            "e8e61988db473aad",
            "39f19ee3c86755c2",
            "d65e50bf0ae918bd",
            "cb0951a45a15ea30",
            "300d2671f45e88f4",
            "5621ec919d7c9d12",
        ],
    ),
    (
        Personality::Radarr,
        3,
        &["0571c830b1c8d1c3", "cb0951a45a15ea30", "9991404836d5a310"],
    ),
    (Personality::Lidarr, 2, &["f228f50caf271387", "bd48eafb6a7a2adc"]),
    (
        Personality::Prowlarr,
        2,
        &["86b572af7c2adb09", "5afc78e529c1967f"],
    ),
];

/// Fill an empty database from `tests/fixtures/databases/<name>.sql`.
pub(crate) fn load(conn: &Connection, name: &str) {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/fixtures/databases")
        .join(format!("{name}.sql"));
    let sql = std::fs::read_to_string(&path).unwrap_or_else(|e| {
        panic!(
            "{}: {e}. Every schema level has a database: docs/releasing.md",
            path.display()
        )
    });
    conn.execute_batch(&sql).unwrap();
}

fn schema(conn: &Connection) -> Vec<(String, String, Option<String>)> {
    conn.prepare("SELECT type, name, sql FROM sqlite_master ORDER BY type, name")
        .unwrap()
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap()
}

/// The columns of a table, quoted.
fn columns(conn: &Connection, table: &str) -> Vec<String> {
    conn.prepare("SELECT '\"' || name || '\"' FROM pragma_table_info(?1)")
        .unwrap()
        .query_map([table], |r| r.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap()
}

/// The rows of every table, in the columns given.
fn rows(
    conn: &Connection,
    tables: &[(String, Vec<String>)],
) -> Vec<(String, Vec<Vec<rusqlite::types::Value>>)> {
    tables
        .iter()
        .map(|(table, columns)| {
            let columns = columns.join(", ");
            let mut stmt = conn
                .prepare(&format!("SELECT {columns} FROM \"{table}\" ORDER BY {columns}"))
                .unwrap();
            let width = stmt.column_count();
            let rows = stmt
                .query_map([], |r| (0..width).map(|i| r.get(i)).collect())
                .unwrap()
                .collect::<Result<_, _>>()
                .unwrap();
            (table.clone(), rows)
        })
        .collect()
}

#[test]
fn a_database_of_every_release_migrates_with_its_rows() {
    for (personality, first, _) in LEVELS {
        let mut new = Connection::open_in_memory().unwrap();
        migrate(&mut new, personality).unwrap();
        for level in first..=migrations(personality).len() {
            let name = format!("{}-{level}", personality.app_name().to_lowercase());
            let mut conn = Connection::open_in_memory().unwrap();
            load(&conn, &name);
            let version: i64 = conn
                .pragma_query_value(None, "user_version", |r| r.get(0))
                .unwrap();
            assert_eq!(version, level as i64, "{name}");
            conn.pragma_update(None, "foreign_keys", "ON").unwrap();
            let tables: Vec<_> = schema(&conn)
                .into_iter()
                .filter(|(kind, table, _)| kind == "table" && !table.starts_with("sqlite_"))
                .map(|(_, table, _)| (columns(&conn, &table), table))
                .map(|(columns, table)| (table, columns))
                .collect();
            let before = rows(&conn, &tables);

            migrate(&mut conn, personality).unwrap();
            assert_eq!(schema(&conn), schema(&new), "{name}");
            // A migration that rewrites rows on purpose says so here.
            assert_eq!(rows(&conn, &tables), before, "{name}");
        }
    }
}

#[test]
fn a_released_migration_is_never_edited() {
    for (personality, _, known) in LEVELS {
        let found: Vec<String> = migrations(personality)
            .iter()
            .map(|sql| {
                let digest = ring::digest::digest(&ring::digest::SHA256, sql.as_bytes());
                digest.as_ref()[..8].iter().map(|b| format!("{b:02x}")).collect()
            })
            .collect();
        assert_eq!(
            found, known,
            "{personality:?}: databases in use went through the released migrations, so a change \
             is a new one (docs/releasing.md)"
        );
    }
}
