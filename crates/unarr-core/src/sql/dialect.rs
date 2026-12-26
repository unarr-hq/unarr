//! PostgreSQL spellings for the SQL used by Unarr's stores. These are
//! translations of the queries in this tree, not a general SQL parser.
//! Parameters remain in their original order for the binder.

use std::collections::HashMap;

use rusqlite::{Error, Result};

/// Keep quoted text intact, including doubled quotes. In particular a
/// download ID in a history filter may itself look like part of a query.
pub(super) fn tokens(mut sql: &str) -> Result<Vec<&str>> {
    let mut out = Vec::new();
    while !sql.is_empty() {
        sql = sql.trim_start();
        let Some(first) = sql.as_bytes().first().copied() else {
            break;
        };
        if sql.starts_with("--") {
            sql = sql.split_once('\n').map_or("", |(_, rest)| rest);
            continue;
        }
        if sql.starts_with("/*") {
            sql = sql.split_once("*/").ok_or(Error::InvalidQuery)?.1;
            continue;
        }
        let n = match first {
            b'\'' | b'"' => {
                let mut end = 1;
                loop {
                    end += sql[end..].find(first as char).ok_or(Error::InvalidQuery)? + 1;
                    if sql.as_bytes().get(end) != Some(&first) {
                        break end;
                    }
                    end += 1;
                }
            }
            _ if sql.starts_with("#>>") => 3,
            _ if matches!(
                sql.as_bytes().get(..2),
                Some(b"<=" | b">=" | b"<>" | b"!=" | b"||" | b"::")
            ) =>
            {
                2
            }
            _ if first.is_ascii_alphanumeric() || matches!(first, b'_' | b'?' | b':' | b'$') => {
                1 + sql[1..]
                    .bytes()
                    .take_while(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'.'))
                    .count()
            }
            _ => sql.chars().next().ok_or(Error::InvalidQuery)?.len_utf8(),
        };
        out.push(&sql[..n]);
        sql = &sql[n..];
    }
    Ok(out)
}

/// Find the closing parenthesis, and distinguish a scalar max(a,b) from
/// the aggregate max(a). Nested calls may have commas of their own.
fn group(t: &[&str], start: usize) -> Result<(usize, bool)> {
    let mut depth = 0;
    let mut comma = false;
    for (i, &token) in t.iter().enumerate().skip(start + 1) {
        match token {
            "(" => depth += 1,
            ")" if depth == 0 => return Ok((i, comma)),
            ")" => depth -= 1,
            "," if depth == 0 => comma = true,
            _ => {}
        }
    }
    Err(Error::InvalidQuery)
}

/// The stores replace complete rows by their primary key. Updating in
/// place also avoids a delete cascading to referencing rows.
fn conflict(t: &[&str], keys: &HashMap<String, Vec<String>>) -> Result<String> {
    let ["INSERT", "OR", mode, "INTO", table, "(", ..] = t else {
        return Err(Error::InvalidQuery);
    };
    if *mode == "IGNORE" {
        return Ok("ON CONFLICT DO NOTHING".into());
    }
    let key = keys
        .get(*table)
        .filter(|k| !k.is_empty())
        .ok_or(Error::InvalidQuery)?;
    let (end, _) = group(t, 5)?;
    let updates: Vec<_> = t[6..end]
        .iter()
        .copied()
        .filter(|&name| name != "," && !key.iter().any(|k| k == name))
        .map(|name| format!("{name} = excluded.{name}"))
        .collect();
    let action = if updates.is_empty() {
        "NOTHING".to_string()
    } else {
        format!("UPDATE SET {}", updates.join(", "))
    };
    Ok(format!("ON CONFLICT ({}) DO {action}", key.join(", ")))
}

/// SQLite's json_each produces differently typed "value" rows. The stores
/// use numeric IDs, except for the text filters and condition objects below.
fn json_each(t: &[&str], i: usize, arg: &str) -> String {
    let column = t[..i]
        .strip_suffix(&["IN", "(", "SELECT", "value", "FROM"])
        .and_then(|before| before.last())
        .and_then(|name| name.rsplit('.').next());
    let text = matches!(
        column,
        Some(
            "event_type"
                | "clean_title"
                | "clean_original_title"
                | "foreign_album_id"
                | "foreign_track_id"
                | "foreign_release_id"
        )
    ) || arg.ends_with(".specifications");
    let value = if text { "entry" } else { "CAST(entry AS bigint)" };
    // The tag lists reference the table on their left, and the languages
    // query and the tag specifications already supply their own aliases.
    let alias = match t.get(i + 4) {
        Some(&"AS" | &"l") => "",
        _ => " AS elements",
    };
    format!(
        "LATERAL (SELECT {value} AS value FROM json_array_elements_text(\
         CAST(CAST({arg} AS text) AS json)) AS items(entry)){alias}"
    )
}

fn json_extract(arg: &str, path: &str) -> Result<String> {
    let field = match path {
        "'$.type'" => "type",
        "'$.cached'" => "cached",
        "'$.quality'" => "quality",
        "'$.body.value'" => "body,value",
        _ => return Err(Error::InvalidQuery),
    };
    let expr = format!("(CAST({arg} AS json) #>> '{{{field}}}')");
    Ok(match path {
        "'$.quality'" => format!("CAST({expr} AS bigint)"),
        // An auto-tagging condition can hold an arbitrary string. Only
        // numeric tag IDs enter the UNION with the other lists of IDs.
        "'$.body.value'" => format!("CASE WHEN {expr} ~ '^[0-9]+$' THEN CAST({expr} AS bigint) END"),
        _ => expr,
    })
}

pub(super) fn translate(sql: &str, keys: &HashMap<String, Vec<String>>) -> Result<String> {
    let t = tokens(sql)?;
    let mut out = String::with_capacity(sql.len());
    let mut close = HashMap::new();
    let mut suffix = None;
    let mut i = 0;
    while i < t.len() {
        if !out.is_empty() {
            out.push(' ');
        }
        let (n, text) = match &t[i..] {
            ["INSERT", "OR", "REPLACE" | "IGNORE", ..] => {
                suffix = Some(conflict(&t[i..], keys)?);
                (3, "INSERT".to_owned())
            }
            [";", ..] if suffix.is_some() && i + 1 == t.len() => break,
            ["max" | "MAX", "(", "value", ",", "excluded.value", ")", ..] => {
                (6, "greatest(sequences.value, excluded.value)".into())
            }
            ["ELSE", "solver_user_agents", "END", ..] => {
                (3, "ELSE provider_status.solver_user_agents END".into())
            }
            ["max" | "MAX" | "min" | "MIN", "(", ..] if group(&t, i + 1)?.1 => (
                1,
                if t[i].eq_ignore_ascii_case("max") {
                    "greatest"
                } else {
                    "least"
                }
                .into(),
            ),
            ["sum" | "SUM", "(", "t.track_file_id", ">", "0", ")", ..] => {
                (6, "count(*) FILTER (WHERE t.track_file_id > 0)".into())
            }
            ["sum" | "SUM", "(", ..] => {
                // PostgreSQL sums bigint into numeric. Size/count fields
                // in Unarr are signed 64-bit integers.
                close.insert(group(&t, i + 1)?.0, ") AS bigint)");
                (2, "CAST(sum(".into())
            }
            ["GROUP_CONCAT" | "group_concat", "(", ..] => (1, "string_agg".into()),
            ["ifnull" | "IFNULL", "(", ..] => (1, "coalesce".into()),
            ["instr" | "INSTR", "(", ..] => (1, "strpos".into()),
            ["datetime", "(", arg, ",", "'+'", "||", minutes, "||", "' minutes'", ")", ..] => (
                10,
                format!(
                    "(date_trunc('second', CAST({arg} AS timestamptz)) + {minutes} * interval '1 minute')"
                ),
            ),
            ["datetime", "(", arg, ")", ..] => (
                4,
                format!("date_trunc('second', CAST(CAST({arg} AS text) AS timestamptz))"),
            ),
            ["json_each", "(", arg, ")", ..] => (4, json_each(&t, i, arg)),
            ["json_extract", "(", arg, ",", path, ")", ..] => (6, json_extract(arg, path)?),
            // Every occurrence gets a separate PostgreSQL placeholder.
            // The null guard alone gives PostgreSQL no type to infer.
            [param, "IS", "NULL", ..] if param.starts_with(['?', ':']) => {
                (3, format!("CAST({param} AS text) IS NULL"))
            }
            [param, "IS", "NOT", "NULL", ..] if param.starts_with(['?', ':']) => {
                (4, format!("CAST({param} AS text) IS NOT NULL"))
            }
            ["IS", param, ..] if param.starts_with(['?', ':']) => (1, "IS NOT DISTINCT FROM".into()),
            ["IS", "NOT", param, ..] if param.starts_with(['?', ':']) => (2, "IS DISTINCT FROM".into()),
            ["LIKE", param, ..] if param.starts_with(['?', ':']) => (2, format!("ILIKE {param} ESCAPE ''")),
            ["monitored", "=", "(", "id", "=", param, ")", ..] => {
                (7, format!("monitored = CASE WHEN id = {param} THEN 1 ELSE 0 END"))
            }
            ["(", "e.monitored", "=", "1", "AND", "s.monitored", "=", "1", ")", "=", ..] => (
                10,
                "CAST((e.monitored = 1 AND s.monitored = 1) AS integer) =".into(),
            ),
            ["sqlite_master", ..] => (
                1,
                "(SELECT tablename AS name, 'table' AS type \
                FROM pg_catalog.pg_tables WHERE schemaname = current_schema()) AS catalogue"
                    .into(),
            ),
            ["CROSS", "JOIN", _, _, "ON", ..] => (2, "JOIN".into()),
            // PostgreSQL before 16 requires a name on every derived table.
            ["FROM", "(", "SELECT", ..] => {
                let (end, _) = group(&t, i + 1)?;
                if matches!(t.get(end + 1), Some(&"ORDER" | &"GROUP") | None) {
                    close.insert(end, ") AS ordered_rows");
                }
                (1, "FROM".into())
            }
            [")", ..] => (1, close.remove(&i).unwrap_or(")").into()),
            // SQLite treats every negative limit as unlimited and negative
            // offsets as zero. Keep each anonymous placeholder exactly once.
            ["LIMIT", value, ..] if value.starts_with(['?', ':']) => (
                2,
                format!("LIMIT nullif(greatest(CAST({value} AS bigint), -1), -1)"),
            ),
            ["OFFSET", value, ..] if value.starts_with(['?', ':']) => {
                (2, format!("OFFSET greatest(CAST({value} AS bigint), 0)"))
            }
            // Radarr's history and blocklist format the two integers inline.
            ["LIMIT", "-", n, ..] if n.parse::<u64>().is_ok_and(|n| n > 0) => (3, "LIMIT ALL".into()),
            ["OFFSET", "-", n, ..] if n.parse::<u64>().is_ok() => (3, "OFFSET 0".into()),
            [_, "IN", "(", ")", ..] => (4, "false".into()),
            [_, "NOT", "IN", "(", ")", ..] => (5, "true".into()),
            ["ASC", ..] => (1, "ASC NULLS FIRST".into()),
            ["DESC", ..] => (1, "DESC NULLS LAST".into()),
            _ => {
                out.push_str(t[i]);
                i += 1;
                continue;
            }
        };
        out.push_str(&text);
        i += n;
    }
    if let Some(action) = suffix {
        out.push(' ');
        out.push_str(&action);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pg(query: &str) -> String {
        translate(query, &HashMap::new()).unwrap()
    }

    #[test]
    fn literals_and_comments_do_not_change_query_shape() {
        let value = "'download''s ?3, :foo (max(x,y)) IS ?1 --'";
        let sql = pg(&format!("SELECT {value} /* , min(a, b) */ WHERE title IS ?1"));
        assert_eq!(sql, format!("SELECT {value} WHERE title IS NOT DISTINCT FROM ?1"));
        assert!(translate("SELECT 'unfinished", &HashMap::new()).is_err());
    }

    #[test]
    fn replace_and_ignore_use_table_keys() {
        let keys = HashMap::from([("providers".to_owned(), vec!["kind".to_owned(), "id".to_owned()])]);
        let write = "INSERT OR REPLACE INTO providers (kind, id, name) VALUES (:kind, :id, :name)";
        assert!(translate(write, &keys)
            .unwrap()
            .ends_with("ON CONFLICT (kind, id) DO UPDATE SET name = excluded.name"));
        assert!(translate(write, &HashMap::new()).is_err());
        assert!(
            pg("INSERT OR IGNORE INTO series_tags (series_id, tag_id) VALUES (?1, ?2);")
                .ends_with("ON CONFLICT DO NOTHING")
        );
    }

    #[test]
    fn scalar_and_aggregate_functions_are_distinct() {
        let query = pg(
            "SELECT max(?1, coalesce((SELECT max(id) FROM history), 0)), sum(coalesce(size, 0)) FROM movies",
        );
        assert!(query.starts_with("SELECT greatest ( ?1 , coalesce ( ( SELECT max ( id )"));
        assert!(query.contains("CAST(sum( coalesce ( size , 0 ) ) AS bigint)"));
        assert!(pg("SELECT min(coalesce(title, '')) FROM movies").starts_with("SELECT min ("));
        assert!(pg("UPDATE sequences SET value = max(value, excluded.value)")
            .contains("greatest(sequences.value, excluded.value)"));
    }

    #[test]
    fn json_arrays_keep_numeric_and_text_comparisons_separate() {
        let filter = pg(
            "SELECT h.id FROM history h WHERE h.event_type IN (SELECT value FROM json_each(?1))
             AND h.movie_id IN (SELECT value FROM json_each(?2))",
        );
        assert_eq!(filter.matches("SELECT entry AS value").count(), 1);
        assert_eq!(filter.matches("SELECT CAST(entry AS bigint) AS value").count(), 1);
        let language =
            pg("SELECT 1 FROM json_each(h.languages) l WHERE l.value IN (SELECT value FROM json_each(?1))");
        assert!(language.contains(") l WHERE l.value"));
        assert_eq!(language.matches("CAST(entry AS bigint)").count(), 2);
        let tag = pg("SELECT json_extract(spec.value, '$.body.value')
             FROM auto_tagging, json_each(auto_tagging.specifications) AS spec");
        assert!(tag.contains("SELECT entry AS value"));
        assert!(tag.contains("#>> '{body,value}'"));
    }

    #[test]
    fn optional_filters_and_unlimited_pages() {
        let query = pg(
            "SELECT * FROM history WHERE indexer_id = ?1 AND (?2 IS NULL OR event_type = ?2)
             ORDER BY date DESC, id ASC LIMIT ?3 OFFSET ?4",
        );
        assert!(query.contains("CAST(?2 AS text) IS NULL OR event_type = ?2"));
        assert!(query.contains("date DESC NULLS LAST , id ASC NULLS FIRST"));
        assert!(query.ends_with(
            "LIMIT nullif(greatest(CAST(?3 AS bigint), -1), -1) OFFSET greatest(CAST(?4 AS bigint), 0)"
        ));
        assert_eq!(pg("SELECT 1 LIMIT -2 OFFSET -2"), "SELECT 1 LIMIT ALL OFFSET 0");
    }

    #[test]
    fn wanted_episodes_compare_end_times_to_second_precision() {
        let query = pg("SELECT e.id FROM episodes e JOIN series s ON e.series_id=s.id
             WHERE datetime(e.air_date_utc, '+' || s.runtime || ' minutes') <= datetime(?1)");
        assert!(query.contains("CAST(e.air_date_utc AS timestamptz)"));
        assert!(query.contains("s.runtime * interval '1 minute'"));
        assert_eq!(query.matches("date_trunc('second'").count(), 2);
    }
}
