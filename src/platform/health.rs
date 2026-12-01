//! Reports whether RYVR and its stores work, and which proxies it believes.

use std::collections::BTreeMap;
use std::net::IpAddr;
use std::time::Duration;

use ipnet::IpNet;
use laravel::config::Section;
use laravel::prelude::*;
use serde_json::json;
use sha2::{Digest, Sha256};

const TIME_LIMIT: Duration = Duration::from_secs(3);

#[derive(Clone, Section)]
pub struct Health {
    /// Shows the individual checks to whoever sends it.
    #[env("RYVR_HEALTH_TOKEN")]
    pub token: Option<String>,
}

#[derive(Clone, Section)]
pub struct Proxies {
    /// Addresses or networks of proxies that say in X-Forwarded-For who the visitor is.
    #[env("RYVR_TRUSTED_PROXIES", separator = ",")]
    pub trusted: Vec<String>,
}

impl Proxies {
    fn trust(&self, ip: IpAddr) -> bool {
        self.trusted
            .iter()
            .map(|p| p.trim())
            .any(|p| p == "*" || p.parse() == Ok(ip) || p.parse::<IpNet>().is_ok_and(|network| network.contains(&ip)))
    }
}

/// Answers GET /health. Anyone gets ok or error; the individual checks are shown to local callers and
/// to holders of the health token.
pub async fn respond(request: &Request, checks: BTreeMap<&'static str, bool>) -> Response {
    let config = laravel::config();
    let ok = checks.values().all(|up| *up);
    let details = local(request, config.section::<Proxies>())
        || holds_token(request.bearer_token(), config.section::<Health>().token.as_deref());
    let status = match (ok, details) {
        (true, _) => "ok",
        (false, true) => "degraded",
        (false, false) => "error",
    };
    let mut body = json!({"status": status});
    if details {
        body["checks"] = json!(checks);
    }
    Json(body)
        .with_status(if ok { 200 } else { 503 })
        .with_header("cache-control", "no-store")
}

/// Whether a check passes in time.
pub async fn passes<E>(check: impl Future<Output = std::result::Result<bool, E>>) -> bool {
    matches!(tokio::time::timeout(TIME_LIMIT, check).await, Ok(Ok(true)))
}

/// A reverse proxy on the same machine makes every visitor look local, so a forwarded request never
/// counts as local. Forwarding headers of peers that are not trusted are removed before anything here
/// runs, so only a trusted peer can show that nobody forwarded a request.
fn local(request: &Request, proxies: &Proxies) -> bool {
    request.ip().is_loopback()
        && proxies.trust(request.ip())
        && !["x-forwarded-for", "forwarded"]
            .iter()
            .any(|header| request.headers().contains_key(*header))
}

fn holds_token(given: Option<&str>, token: Option<&str>) -> bool {
    // Digests take the same time to compare, however much of the token is right.
    given
        .zip(token.filter(|t| !t.is_empty()))
        .is_some_and(|(given, token)| {
            let differing = Sha256::digest(given)
                .iter()
                .zip(Sha256::digest(token))
                .fold(0, |sum, (a, b)| sum | (a ^ b));
            differing == 0
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_empty_token_never_matches() {
        assert!(holds_token(Some("secret"), Some("secret")));
        for (given, token) in [
            (Some("nope"), Some("secret")),
            (Some("secre"), Some("secret")),
            (None, Some("secret")),
            (Some(""), Some("")),
            (Some(""), None),
            (Some("x"), None),
        ] {
            assert!(!holds_token(given, token));
        }
    }

    #[test]
    fn trusted_proxies_are_addresses_or_networks() {
        for (trusted, ip, want) in [
            (&[][..], "127.0.0.1", false),
            (&["10.0.0.0/8"], "127.0.0.1", false),
            (&["127.0.0.1"], "127.0.0.1", true),
            (&["127.0.0.1"], "::1", false),
            (&["127.0.0.0/8", " ::1/128"], "::1", true),
            (&["*"], "127.0.0.1", true),
            (&["nonsense"], "127.0.0.1", false),
        ] {
            let proxies = Proxies {
                trusted: trusted.iter().map(|p| (*p).to_owned()).collect(),
            };
            assert_eq!(proxies.trust(ip.parse().unwrap()), want, "{trusted:?} {ip}");
        }
    }
}
