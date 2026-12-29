//! What Lidarr writes into a database it starts with nothing: the audio
//! quality definitions, the three quality profiles, the two metadata
//! profiles, the default delay profile and the three metadata writers.
//! Recorded from the pinned original's first start (`lidarr-blank.json`)
//! rather than ported from its seeding code: the rows are the data.
//! Each table is filled only when it is empty, so an imported database
//! keeps its own.

use rusqlite::{params, Connection};
use serde_json::Value;

const BLANK: &str = include_str!("lidarr-blank.json");

fn rows(blank: &Value, key: &str) -> Vec<Value> {
    blank[key].as_array().cloned().unwrap_or_default()
}

fn empty(conn: &Connection, sql: &str) -> anyhow::Result<bool> {
    Ok(conn.query_row(sql, [], |r| r.get::<_, i64>(0))? == 0)
}

/// A default quality definition, as the blank start records it.
pub struct DefaultDefinition {
    pub quality_id: i64,
    pub title: String,
    pub min_size: Option<f64>,
    pub max_size: Option<f64>,
    pub preferred_size: Option<f64>,
}

/// The audio qualities' default definitions: what
/// `ResetQualityDefinitions` puts back.
pub fn quality_definitions() -> anyhow::Result<Vec<DefaultDefinition>> {
    let blank: Value = serde_json::from_str(BLANK)?;
    Ok(rows(&blank, "qualityDefinitions")
        .iter()
        .map(|d| DefaultDefinition {
            quality_id: d["Quality"].as_i64().unwrap_or(0),
            title: d["Title"].as_str().unwrap_or("").to_string(),
            min_size: d["MinSize"].as_f64(),
            max_size: d["MaxSize"].as_f64(),
            preferred_size: d["PreferredSize"].as_f64(),
        })
        .collect())
}

/// Fill what a blank start fills, where nothing is: all of it or nothing,
/// since a table half filled is not empty at the next start.
pub fn ensure(conn: &Connection) -> anyhow::Result<()> {
    let tx = conn.unchecked_transaction()?;
    let conn = &tx;
    let blank: Value = serde_json::from_str(BLANK)?;
    let text = |v: &Value| v.as_str().map(str::to_string);
    if empty(conn, "SELECT count(*) FROM quality_definitions")? {
        for d in rows(&blank, "qualityDefinitions") {
            conn.execute(
                "INSERT INTO quality_definitions (id, quality_id, title, min_size, max_size, preferred_size)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                params![
                    d["Id"].as_i64(),
                    d["Quality"].as_i64(),
                    text(&d["Title"]),
                    d["MinSize"].as_f64(),
                    d["MaxSize"].as_f64(),
                    d["PreferredSize"].as_f64()
                ],
            )?;
        }
    }
    if empty(conn, "SELECT count(*) FROM quality_profiles")? {
        for p in rows(&blank, "qualityProfiles") {
            conn.execute(
                "INSERT INTO quality_profiles (id, name, cutoff, upgrade_allowed, items, format_items,
                    min_format_score, cutoff_format_score) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                params![
                    p["Id"].as_i64(),
                    text(&p["Name"]),
                    p["Cutoff"].as_i64(),
                    p["UpgradeAllowed"].as_i64().unwrap_or(0) != 0,
                    p["Items"].to_string(),
                    p["FormatItems"].to_string(),
                    p["MinFormatScore"].as_i64().unwrap_or(0),
                    p["CutoffFormatScore"].as_i64().unwrap_or(0)
                ],
            )?;
        }
    }
    if empty(conn, "SELECT count(*) FROM metadata_profiles")? {
        for p in rows(&blank, "metadataProfiles") {
            conn.execute(
                "INSERT INTO metadata_profiles (id, name, primary_album_types, secondary_album_types, release_statuses)
                 VALUES (?1, ?2, ?3, ?4, ?5)",
                params![
                    p["Id"].as_i64(),
                    text(&p["Name"]),
                    p["PrimaryAlbumTypes"].to_string(),
                    p["SecondaryAlbumTypes"].to_string(),
                    p["ReleaseStatuses"].to_string()
                ],
            )?;
        }
    }
    if empty(conn, "SELECT count(*) FROM delay_profiles")? {
        for d in rows(&blank, "delayProfiles") {
            conn.execute(
                "INSERT INTO delay_profiles (id, sort_order, tags, name, items, bypass_if_highest_quality,
                    bypass_if_above_custom_format_score, minimum_custom_format_score)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                params![
                    d["Id"].as_i64(),
                    d["Order"].as_i64(),
                    d["Tags"].to_string(),
                    text(&d["Name"]),
                    d["Items"].to_string(),
                    d["BypassIfHighestQuality"].as_i64().unwrap_or(0) != 0,
                    d["BypassIfAboveCustomFormatScore"].as_i64().unwrap_or(0) != 0,
                    d["MinimumCustomFormatScore"].as_i64().unwrap_or(0)
                ],
            )?;
        }
    }
    if empty(conn, "SELECT count(*) FROM providers WHERE kind = 'metadata'")? {
        for m in rows(&blank, "metadata") {
            let implementation = text(&m["Implementation"]).unwrap_or_default();
            conn.execute(
                "INSERT INTO providers (kind, id, name, implementation, config_contract, settings, tags, attributes)
                 VALUES ('metadata', ?1, ?2, ?3, ?4, ?5, '[]', ?6)",
                params![
                    m["Id"].as_i64(),
                    text(&m["Name"]),
                    implementation,
                    text(&m["ConfigContract"]),
                    m["Settings"].to_string(),
                    serde_json::json!({ "enable": m["Enable"].as_i64().unwrap_or(0) != 0 }).to_string()
                ],
            )?;
        }
    }
    tx.commit()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_blank_database_gets_the_originals_rows_once() {
        let db = crate::Db::open_in_memory_for(crate::Personality::Lidarr).unwrap();
        let counts = db
            .call_blocking(|c| {
                ensure(c)?;
                ensure(c)?;
                let n =
                    |t: &str| c.query_row(&format!("SELECT count(*) FROM {t}"), [], |r| r.get::<_, i64>(0));
                Ok((
                    n("quality_definitions")?,
                    n("quality_profiles")?,
                    n("metadata_profiles")?,
                    n("delay_profiles")?,
                    n("providers")?,
                ))
            })
            .unwrap();
        assert_eq!(counts, (38, 3, 2, 1, 3));
    }
}
