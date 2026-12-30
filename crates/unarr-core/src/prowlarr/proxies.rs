//! Prowlarr's indexer proxies (`IndexerProxies/`): FlareSolverr, HTTP,
//! SOCKS4 and SOCKS5, applied to an indexer's requests by tag
//! (`IndexerHttpClient.GetProxies`). Their settings' validators, the
//! address an HTTP or SOCKS proxy is reached at, and the test.

use serde_json::{json, Value};

use crate::model::Provider;
use crate::validation::ValidationFailure;

/// The kinds the original offers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProxyKind {
    FlareSolverr,
    Http,
    Socks4,
    Socks5,
}

impl ProxyKind {
    pub fn of(implementation: &str) -> Option<ProxyKind> {
        match implementation {
            "FlareSolverr" => Some(ProxyKind::FlareSolverr),
            "Http" => Some(ProxyKind::Http),
            "Socks4" => Some(ProxyKind::Socks4),
            "Socks5" => Some(ProxyKind::Socks5),
            _ => None,
        }
    }
}

/// `'{name}' must not be empty.` of a settings rule.
fn not_empty(property: &str, value: &Value) -> ValidationFailure {
    ValidationFailure::setting_not_empty(property, value.clone())
}

/// FlareSolverr's address: one left out is the default.
pub fn solver_host(settings: &Value) -> &str {
    settings
        .get("host")
        .map_or("http://localhost:8191/", |h| h.as_str().unwrap_or(""))
}

/// `IndexerProxyFactory.Active()`, for a proxy whose tags are in use.
pub(crate) fn is_active(p: &Provider) -> bool {
    crate::validation::is_active("Prowlarr", p.kind, p.id, &p.name, &validate(p))
}

/// The settings' validators: `FlareSolverrSettingsValidator`,
/// `HttpSettingsValidator`, `Socks4SettingsValidator`,
/// `Socks5SettingsValidator`.
pub fn validate(p: &Provider) -> Vec<ValidationFailure> {
    let s = &p.settings;
    let mut failures = Vec::new();
    let host_empty = |host: Option<&str>| host.is_none_or(|h| h.trim().is_empty());
    match ProxyKind::of(&p.implementation) {
        Some(ProxyKind::FlareSolverr) => {
            if host_empty(Some(solver_host(s))) {
                failures.push(not_empty("Host", &s["host"]));
            }
            // One left out has the default.
            let timeout = s.get("requestTimeout").map_or(60, |t| t.as_i64().unwrap_or(0));
            if !(1..=180).contains(&timeout) {
                failures.push(ValidationFailure::setting(
                    "RequestTimeout",
                    &format!("'Request Timeout' must be between 1 and 180. You entered {timeout}."),
                    json!(timeout),
                ));
            }
        }
        Some(_) => {
            if host_empty(s["host"].as_str()) {
                failures.push(not_empty("Host", &s["host"]));
            }
            if s["port"].as_i64().unwrap_or(0) == 0 {
                failures.push(not_empty("Port", &json!(s["port"].as_i64().unwrap_or(0))));
            }
        }
        None => {}
    }
    failures
}

/// An HTTP or SOCKS proxy as a request goes through it: the address with
/// the credentials (`HttpProxySettings`), which also keys its clients.
pub fn address(p: &Provider) -> Option<String> {
    let kind = ProxyKind::of(&p.implementation)?;
    let scheme = match kind {
        ProxyKind::FlareSolverr => return None,
        ProxyKind::Http => "http",
        ProxyKind::Socks4 => "socks4",
        // The proxy resolves the tracker's name, as .NET's SOCKS5 client
        // asks it to (a domain address); `socks5` would resolve it here.
        ProxyKind::Socks5 => "socks5h",
    };
    let s = &p.settings;
    let host = s["host"].as_str().unwrap_or("").trim();
    let port = s["port"].as_i64().unwrap_or(0);
    if host.is_empty() {
        return None;
    }
    let user = s["username"].as_str().unwrap_or("");
    let password = s["password"].as_str().unwrap_or("");
    let enc = |v: &str| {
        v.bytes()
            .map(|b| {
                if b.is_ascii_alphanumeric() || b"-._~".contains(&b) {
                    (b as char).to_string()
                } else {
                    format!("%{b:02X}")
                }
            })
            .collect::<String>()
    };
    let credentials = if kind != ProxyKind::Socks4 && !user.is_empty() {
        format!("{}:{}@", enc(user), enc(password))
    } else {
        String::new()
    };
    Some(format!("{scheme}://{credentials}{host}:{port}"))
}

/// The Servarr service the test asks through the proxy
/// (`ProwlarrCloudRequestBuilder.Services`, `/ping`).
pub const PING_URL: &str = "https://prowlarr.servarr.com/v1/ping";

/// `ProxyValidationBadRequest`.
pub fn bad_request(status: u16) -> ValidationFailure {
    ValidationFailure::error(
        "Host",
        &format!(
            "Failed to test proxy. Status code: {}",
            crate::indexers::reason_phrase(status).replace(' ', "")
        ),
    )
}

/// `ProxyValidationUnableToConnect`.
pub fn unable_to_connect(message: &str) -> ValidationFailure {
    ValidationFailure::error(
        "Host",
        &format!("Unable to connect to proxy: {message}. Check the log surrounding this error for details"),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::ProviderKind;

    fn proxy(implementation: &str, settings: Value) -> Provider {
        Provider {
            kind: ProviderKind::IndexerProxy,
            id: 1,
            name: "p".into(),
            implementation: implementation.into(),
            config_contract: format!("{implementation}Settings"),
            settings,
            tags: vec![1],
            attributes: json!({}),
        }
    }

    #[test]
    fn the_address_carries_the_credentials_but_socks4_has_none() {
        let p = proxy(
            "Socks5",
            json!({"host": "proxy.lan", "port": 1080, "username": "u", "password": "p w"}),
        );
        assert_eq!(address(&p).as_deref(), Some("socks5h://u:p%20w@proxy.lan:1080"));
        let p = proxy(
            "Socks4",
            json!({"host": "proxy.lan", "port": 1080, "username": "u"}),
        );
        assert_eq!(address(&p).as_deref(), Some("socks4://proxy.lan:1080"));
        let p = proxy("Http", json!({"host": "proxy.lan", "port": 3128, "username": ""}));
        assert_eq!(address(&p).as_deref(), Some("http://proxy.lan:3128"));
        assert_eq!(address(&proxy("FlareSolverr", json!({"host": "http://x"}))), None);
    }

    #[test]
    fn empty_hosts_and_ports_fail_validation() {
        let failures = validate(&proxy("Http", json!({"host": "", "port": 0})));
        assert_eq!(
            failures
                .iter()
                .map(|f| f.property_name.as_str())
                .collect::<Vec<_>>(),
            ["Host", "Port"]
        );
        let failures = validate(&proxy(
            "FlareSolverr",
            json!({"host": "http://x", "requestTimeout": 181}),
        ));
        assert_eq!(
            failures[0].error_message,
            "'Request Timeout' must be between 1 and 180. You entered 181."
        );
        // What is left out has its default; what is sent as nothing has not.
        assert!(validate(&proxy("FlareSolverr", json!({}))).is_empty());
        let sent = json!({"host": null, "requestTimeout": null});
        assert_eq!(validate(&proxy("FlareSolverr", sent)).len(), 2);
    }
}
