//! Connection policy for the PostgreSQL store.

use std::time::Duration;

use anyhow::anyhow;
use postgres::config::{Host, SslMode};
use postgres::{Client, Config, NoTls};
use rustls_platform_verifier::BuilderVerifierExt;
use tokio_postgres_rustls::MakeRustlsConnect;

fn config(dsn: &str) -> anyhow::Result<Config> {
    // Parse errors can include unrecognised keywords and values from the DSN.
    let mut config: Config = dsn
        .trim()
        .parse()
        .map_err(|_| anyhow!("invalid PostgreSQL connection string"))?;
    // The driver's default, Prefer, allows a TCP server to refuse TLS.
    // Permit plaintext only on Unix sockets or by explicit request.
    if config.get_ssl_mode() == SslMode::Prefer {
        let sockets_only = !config.get_hosts().is_empty()
            && config
                .get_hosts()
                .iter()
                .all(|host| matches!(host, Host::Unix(_)))
            && config.get_hostaddrs().is_empty();
        config.ssl_mode(if sockets_only {
            SslMode::Disable
        } else {
            SslMode::Require
        });
    }
    if config.get_connect_timeout().is_none() {
        config.connect_timeout(Duration::from_secs(10));
    }
    // Default logging may include data in server notices.
    config.notice_callback(|_| {});
    Ok(config)
}

/// Open a blocking client on an ordinary thread, outside a Tokio runtime.
/// The web client's optional certificate exceptions never apply to the database.
pub fn connect(dsn: &str) -> anyhow::Result<Client> {
    let config = config(dsn)?;
    let tls = config.get_ssl_mode() == SslMode::Require;
    let result = if tls {
        let client =
            rustls::ClientConfig::builder_with_provider(rustls::crypto::ring::default_provider().into())
                .with_safe_default_protocol_versions()?
                .with_platform_verifier()?
                .with_no_client_auth();
        config.connect(MakeRustlsConnect::new(client))
    } else {
        config.connect(NoTls)
    };
    // The server's diagnostic text can contain sensitive details.
    result.map_err(|error| {
        if let Some(code) = error.code() {
            anyhow!("PostgreSQL connection failed (SQLSTATE {})", code.code())
        } else if tls {
            anyhow!("PostgreSQL connection failed. Check the host, port and server certificate. TCP requires verified TLS by default")
        } else {
            anyhow!("PostgreSQL connection failed. Check the host, port and credentials")
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_implicit_plaintext_tcp() {
        for dsn in [
            "host=localhost",
            "hostaddr=127.0.0.1",
            "host=/tmp,localhost",
            "host=/tmp hostaddr=127.0.0.1",
            "host=localhost sslmode=prefer",
            "host=/tmp sslmode=require",
            "postgresql://user:secret@localhost/db?sslmode=require",
        ] {
            assert_eq!(config(dsn).unwrap().get_ssl_mode(), SslMode::Require);
        }
        for dsn in ["host=/tmp", "postgresql://localhost/db?sslmode=disable"] {
            assert_eq!(config(dsn).unwrap().get_ssl_mode(), SslMode::Disable);
        }
    }

    #[test]
    fn malformed_connections_do_not_disclose_credentials() {
        for dsn in [
            "password=secret secret=unknown",
            "postgresql://secret@localhost:bad",
        ] {
            let err = config(dsn).unwrap_err();
            assert!(!format!("{err:#}").contains("secret"));
        }
    }
}
