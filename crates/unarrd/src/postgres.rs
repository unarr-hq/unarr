//! Per-personality database settings. Keep credentials out of HostConfig,
//! which the application can serve, save and include in diagnostic output.

use std::collections::HashMap;
use std::ffi::OsString;
use std::fs;
use std::path::Path;

use anyhow::{anyhow, ensure, Context};
use unarr_core::Personality;

/// None selects SQLite. A PostgreSQL configuration error must never select
/// a different database, including on binaries built without the driver.
pub(super) fn settings(personality: Personality, own_dir: &Path) -> anyhow::Result<Option<String>> {
    let xml = match fs::read_to_string(own_dir.join("config.xml")) {
        Ok(text) => Some(text),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => return Err(e).context("reading config.xml for PostgreSQL settings"),
    };
    resolve(
        personality,
        xml.as_deref(),
        std::env::vars_os(),
        cfg!(feature = "postgres"),
    )
}

// libpq's keyword syntax quotes with a single quote and escapes both
// quotes and backslashes with a backslash. Values never supply keywords.
fn quote(value: &str) -> String {
    format!("'{}'", value.replace('\\', "\\\\").replace('\'', "\\'"))
}

fn resolve(
    personality: Personality,
    xml: Option<&str>,
    vars: impl IntoIterator<Item = (OsString, OsString)>,
    enabled: bool,
) -> anyhow::Result<Option<String>> {
    let app = personality.app_name();
    let prefix = format!("{}__POSTGRES__", app.to_ascii_uppercase());
    let mut env = HashMap::new();
    for (name, value) in vars {
        let Some(name) = name.to_str() else { continue };
        if let Some(key) = name.to_ascii_uppercase().strip_prefix(&prefix) {
            let value = value
                .into_string()
                .map_err(|_| anyhow!("{app} PostgreSQL settings must be UTF-8"))?;
            ensure!(
                env.insert(key.to_owned(), value).is_none(),
                "duplicate {app} PostgreSQL environment setting"
            );
        }
    }
    let doc = xml
        .map(roxmltree::Document::parse)
        .transpose()
        .map_err(|_| anyhow!("invalid config.xml while reading PostgreSQL settings"))?;
    let get = |field: &str| {
        let name = format!("Postgres{field}");
        env.get(&field.to_ascii_uppercase())
            .map(String::as_str)
            .or_else(|| {
                doc.as_ref()?
                    .root_element()
                    .children()
                    .find(|n| n.is_element() && n.has_tag_name(name.as_str()))
                    .and_then(|n| n.text())
            })
            .unwrap_or_default()
    };
    // Npgsql's connection-string grammar differs from the Rust driver's.
    ensure!(
        get("MainDbConnectionString").trim().is_empty() && get("LogDbConnectionString").trim().is_empty(),
        "Npgsql connection strings are unsupported. Configure {prefix}HOST and the individual database settings"
    );
    let host = get("Host").trim();
    if host.is_empty() {
        ensure!(
            env.values().all(|v| v.trim().is_empty())
                && ["User", "Password", "MainDb", "Port", "SslMode", "LogDb"]
                    .iter()
                    .all(|field| get(field).trim().is_empty()),
            "incomplete PostgreSQL settings. Set {prefix}HOST or <PostgresHost>"
        );
        return Ok(None);
    }
    ensure!(enabled, "{app} requires a build with the postgres feature");
    ensure!(
        !host.contains(','),
        "{prefix}HOST must name a single host or Unix socket directory"
    );
    let port = match get("Port").trim() {
        "" => 5432,
        s => s
            .parse::<u16>()
            .ok()
            .filter(|&port| port != 0)
            .ok_or_else(|| anyhow!("{prefix}PORT must be between 1 and 65535"))?,
    };
    let db = match get("MainDb").trim() {
        "" => format!("{}-main", app.to_ascii_lowercase()),
        s => s.to_owned(),
    };
    let user = get("User").trim();
    let mut dsn = format!("host={} port={port} dbname={}", quote(host), quote(&db));
    if !user.is_empty() {
        dsn.push_str(&format!(" user={}", quote(user)));
    }
    let password = if let Some(file) = env.get("PASSWORD_FILE") {
        ensure!(
            !env.contains_key("PASSWORD"),
            "set only one of {prefix}PASSWORD and {prefix}PASSWORD_FILE"
        );
        let contents =
            fs::read_to_string(file).map_err(|_| anyhow!("unable to read {prefix}PASSWORD_FILE"))?;
        let secret = contents.trim_end_matches(['\r', '\n']);
        ensure!(!secret.is_empty(), "{prefix}PASSWORD_FILE is empty");
        secret.to_owned()
    } else {
        get("Password").to_owned()
    };
    if !password.is_empty() {
        dsn.push_str(&format!(" password={}", quote(&password)));
    }
    ensure!(
        !dsn.contains('\0'),
        "invalid NUL byte in {app} PostgreSQL settings"
    );
    match get("SslMode").trim().to_ascii_lowercase().as_str() {
        "" => {}
        "require" | "verify-full" => dsn.push_str(" sslmode=require"),
        "disable" => dsn.push_str(" sslmode=disable"),
        _ => anyhow::bail!("{prefix}SSLMODE must be require, verify-full or disable"),
    }
    Ok(Some(dsn))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn vars<const N: usize>(pairs: [(&str, &str); N]) -> [(OsString, OsString); N] {
        pairs.map(|(k, v)| (k.into(), v.into()))
    }

    #[test]
    fn selects_only_the_configured_personality() {
        for app in [
            Personality::Sonarr,
            Personality::Radarr,
            Personality::Prowlarr,
            Personality::Lidarr,
        ] {
            let key = format!("{}__Postgres__Host", app.app_name());
            let db = format!("{}-main", app.app_name().to_ascii_lowercase());
            assert_eq!(
                resolve(app, None, vars([(&key, "database")]), true).unwrap(),
                Some(format!("host='database' port=5432 dbname='{db}'"))
            );
            assert!(resolve(app, None, vars([(&key, "database")]), false).is_err());
        }
        let xml = "<Config><PostgresHost></PostgresHost></Config>";
        let env = vars([("RADARR__POSTGRES__HOST", "database")]);
        assert!(resolve(Personality::Sonarr, Some(xml), env, false)
            .unwrap()
            .is_none());
        assert!(resolve(Personality::Radarr, None, [], true).unwrap().is_none());
    }

    #[test]
    fn environment_overrides_xml_without_interpreting_credential_text() {
        let xml = r#"<Config>
            <PostgresHost>old</PostgresHost><PostgresPort>5433</PostgresPort>
            <PostgresUser>a &amp; b</PostgresUser><PostgresPassword>old</PostgresPassword>
            <PostgresMainDb>custom</PostgresMainDb><PostgresLogDb>ignored</PostgresLogDb>
            <PostgresSslMode>disable</PostgresSslMode>
        </Config>"#;
        let env = vars([
            ("SONARR__POSTGRES__HOST", "new"),
            ("sonarr__postgres__password", r#"a'b\c host=evil"#),
            ("SONARR__POSTGRES__SSLMODE", "verify-full"),
        ]);
        assert_eq!(
            resolve(Personality::Sonarr, Some(xml), env, true)
                .unwrap()
                .unwrap(),
            r#"host='new' port=5433 dbname='custom' user='a & b' password='a\'b\\c host=evil' sslmode=require"#
        );
    }

    #[test]
    fn password_file_supersedes_xml_and_preserves_spaces() {
        let file = std::env::temp_dir().join(format!("unarr-password-{}", std::process::id()));
        let mut writer = std::fs::File::create_new(&file).unwrap();
        std::io::Write::write_all(&mut writer, b" spaced \r\n").unwrap();
        drop(writer);
        let xml =
            "<Config><PostgresHost>/tmp</PostgresHost><PostgresPassword>old</PostgresPassword></Config>";
        let env = vars([("LIDARR__POSTGRES__PASSWORD_FILE", file.to_str().unwrap())]);
        let result = resolve(Personality::Lidarr, Some(xml), env, true);
        fs::remove_file(file).unwrap();
        assert_eq!(
            result.unwrap().unwrap(),
            "host='/tmp' port=5432 dbname='lidarr-main' password=' spaced '"
        );
    }

    #[test]
    fn invalid_configuration_neither_falls_back_nor_prints_secrets() {
        for field in ["PORT", "SSLMODE", "MAINDBCONNECTIONSTRING", "PASSWORD_FILE"] {
            let env = vars([
                ("RADARR__POSTGRES__HOST", "database"),
                ("RADARR__POSTGRES__PASSWORD", "sensitive"),
                (&format!("RADARR__POSTGRES__{field}"), "sensitive"),
            ]);
            let error = resolve(Personality::Radarr, None, env, true).unwrap_err();
            assert!(!format!("{error:#}").contains("sensitive"));
        }
        let env = vars([("RADARR__POSTGRES__USER", "sensitive")]);
        assert!(resolve(Personality::Radarr, None, env, true).is_err());
    }
}
