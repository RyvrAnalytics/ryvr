//! Favicons of sites and referrers. RYVR fetches them itself, so visitors' referrers are not told to a
//! third-party service.

use std::collections::HashMap;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::sync::{LazyLock, Mutex, MutexGuard};

use chrono::{DateTime, Duration, Utc};
use ipnet::{Ipv4Net, Ipv6Net};
use laravel::http::client::reqwest::dns::{Addrs, Name, Resolve, Resolving};
use laravel::http::client::{self, reqwest};
use laravel::prelude::*;
use laravel::stream::TryStreamExt;
use regex::Regex;

use crate::domains::gate::{Capability::ViewAnalytics, require};
use crate::domains::reporting::now;
use crate::shell::content_security_policy;

const MAX_BYTES: usize = 100_000;
const MAX_KEPT: usize = 2000;
const KEEP_FOR: Duration = Duration::days(7);
const TIME_LIMIT: std::time::Duration = std::time::Duration::from_secs(3);

static HOST: LazyLock<Regex> =
    LazyLock::new(|| Regex::new("^([a-z0-9-]{1,63}[.])+[a-z][a-z0-9-]{1,62}$").expect("constant host pattern"));

pub fn routes(route: &mut Router) {
    // An icon has a policy of its own, stricter than that of pages.
    route
        .get("/icons/{domain}", serve)
        .middleware(require(ViewAnalytics))
        .without_middleware::<content_security_policy>();
}

#[derive(Clone)]
struct Icon {
    body: Vec<u8>,
    kind: &'static str,
}

struct Kept {
    /// Nothing when the host has no icon, which is remembered too.
    icon: Option<Icon>,
    until: DateTime<Utc>,
}

pub struct Icons {
    client: client::Client,
    kept: Mutex<HashMap<String, Kept>>,
}

impl Default for Icons {
    fn default() -> Self {
        let client = client::Client::new()
            .timeout(3.seconds())
            .connect_timeout(2.seconds())
            .user_agent("RYVR favicon fetcher")
            .configure_transport(|transport| {
                transport
                    .dns_resolver(PublicOnly)
                    .redirect(reqwest::redirect::Policy::none())
                    .https_only(true)
                    .no_proxy()
                    .pool_max_idle_per_host(0)
            });
        Self {
            client,
            kept: Mutex::default(),
        }
    }
}

/// Resolves names to public addresses only. The connection is made to an address from here, so a
/// visitor-chosen referrer cannot make RYVR reach an internal service.
struct PublicOnly;

impl Resolve for PublicOnly {
    fn resolve(&self, name: Name) -> Resolving {
        Box::pin(async move {
            let found: Vec<SocketAddr> = tokio::net::lookup_host((name.as_str(), 443))
                .await?
                .filter(|address| is_public(address.ip()))
                .collect();
            if found.is_empty() {
                return Err("not a public address".into());
            }
            Ok(Box::new(found.into_iter()) as Addrs)
        })
    }
}

fn is_public(ip: IpAddr) -> bool {
    match ip.to_canonical() {
        IpAddr::V4(ip) => {
            const RESERVED: [Ipv4Net; 8] = [
                Ipv4Net::new_assert(Ipv4Addr::new(0, 0, 0, 0), 8),
                Ipv4Net::new_assert(Ipv4Addr::new(100, 64, 0, 0), 10),
                Ipv4Net::new_assert(Ipv4Addr::new(192, 0, 0, 0), 24),
                Ipv4Net::new_assert(Ipv4Addr::new(192, 0, 2, 0), 24),
                Ipv4Net::new_assert(Ipv4Addr::new(198, 18, 0, 0), 15),
                Ipv4Net::new_assert(Ipv4Addr::new(198, 51, 100, 0), 24),
                Ipv4Net::new_assert(Ipv4Addr::new(203, 0, 113, 0), 24),
                Ipv4Net::new_assert(Ipv4Addr::new(240, 0, 0, 0), 4),
            ];
            !(ip.is_private()
                || ip.is_loopback()
                || ip.is_link_local()
                || ip.is_multicast()
                || RESERVED.iter().any(|net| net.contains(&ip)))
        }
        IpAddr::V6(ip) => {
            const RESERVED: [Ipv6Net; 4] = [
                // Addresses that stand for IPv4 ones.
                Ipv6Net::new_assert(Ipv6Addr::new(0x64, 0xff9b, 0, 0, 0, 0, 0, 0), 96),
                Ipv6Net::new_assert(Ipv6Addr::new(0x2002, 0, 0, 0, 0, 0, 0, 0), 16),
                Ipv6Net::new_assert(Ipv6Addr::UNSPECIFIED, 96),
                Ipv6Net::new_assert(Ipv6Addr::new(0x2001, 0xdb8, 0, 0, 0, 0, 0, 0), 32),
            ];
            !(ip.is_unique_local()
                || ip.is_unicast_link_local()
                || ip.is_multicast()
                || RESERVED.iter().any(|net| net.contains(&ip)))
        }
    }
}

async fn serve(Params(domain): Params<String>, icons: Inject<Icons>) -> Response {
    let lower = domain.trim_matches('.').to_lowercase();
    let found = if lower.len() <= 253 && HOST.is_match(&lower) {
        icons.get(lower).await
    } else {
        None
    };
    match found {
        None => ""
            .with_status(404)
            .with_header("cache-control", "private, max-age=86400"),
        Some(icon) => icon.body.with_headers([
            ("content-type", icon.kind),
            ("cache-control", "private, max-age=604800"),
        ]),
    }
    .with_header("content-security-policy", "default-src 'none'")
}

impl Icons {
    fn kept(&self) -> MutexGuard<'_, HashMap<String, Kept>> {
        self.kept.lock().unwrap_or_else(|e| e.into_inner())
    }

    async fn get(&self, domain: String) -> Option<Icon> {
        let now = now();
        if let Some(kept) = self.kept().get(&domain).filter(|kept| now < kept.until) {
            return kept.icon.clone();
        }
        let mut icon = self.fetch(&domain).await;
        if icon.is_none() && !domain.starts_with("www.") {
            icon = self.fetch(&format!("www.{domain}")).await;
        }
        let mut kept = self.kept();
        if kept.len() >= MAX_KEPT {
            kept.clear();
        }
        let until = now + KEEP_FOR;
        kept.insert(
            domain,
            Kept {
                icon: icon.clone(),
                until,
            },
        );
        icon
    }

    async fn fetch(&self, host: &str) -> Option<Icon> {
        // One limit for everything, so a server that answers slowly cannot hold the request.
        tokio::time::timeout(TIME_LIMIT, self.read(host)).await.ok()?
    }

    async fn read(&self, host: &str) -> Option<Icon> {
        let response = self
            .client
            .get(format!("https://{host}/favicon.ico"))
            .stream()
            .await
            .ok()?;
        if response.status() != 200 {
            return None;
        }
        let mut chunks = response.chunks();
        let mut body = Vec::new();
        while let Some(chunk) = chunks.try_next().await.ok()? {
            if body.len() + chunk.len() > MAX_BYTES {
                return None;
            }
            body.extend_from_slice(&chunk);
        }
        let kind = sniff(&body)?;
        Some(Icon { body, kind })
    }
}

/// Trusts the bytes, not the server's content type: only real images are served.
fn sniff(b: &[u8]) -> Option<&'static str> {
    if b.starts_with(b"\x00\x00\x01\x00") {
        Some("image/x-icon")
    } else if b.starts_with(b"\x89PNG") {
        Some("image/png")
    } else if b.starts_with(b"GIF8") {
        Some("image/gif")
    } else if b.starts_with(b"\xff\xd8\xff") {
        Some("image/jpeg")
    } else if b.starts_with(b"RIFF") && b.get(8..12) == Some(b"WEBP") && b.len() > 12 {
        Some("image/webp")
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_public_addresses_are_reached() {
        for ip in [
            "127.0.0.1",
            "10.1.2.3",
            "172.16.0.1",
            "192.168.1.1",
            "169.254.169.254",
            "100.64.0.1",
            "0.0.0.0",
            "192.0.0.8",
            "192.0.2.1",
            "198.18.0.1",
            "198.51.100.1",
            "203.0.113.1",
            "224.0.0.1",
            "255.255.255.255",
            "240.0.0.1",
            "::",
            "::1",
            "::7f00:1",
            "::ffff:127.0.0.1",
            "::ffff:10.0.0.1",
            "64:ff9b::7f00:1",
            "2002:7f00:1::",
            "2001:db8::1",
            "fe80::1",
            "fc00::1",
            "fd12::1",
            "ff02::1",
        ] {
            assert!(!is_public(ip.parse().unwrap()), "{ip}");
        }
        for ip in [
            "93.184.216.34",
            "1.1.1.1",
            "172.32.0.1",
            "2606:2800:220:1::1",
            "::ffff:1.1.1.1",
        ] {
            assert!(is_public(ip.parse().unwrap()), "{ip}");
        }
    }

    #[tokio::test]
    async fn names_of_internal_services_lead_nowhere() {
        let name = "localhost".parse().unwrap();
        assert!(PublicOnly.resolve(name).await.is_err());
    }

    #[test]
    fn only_images_are_served() {
        for (bytes, want) in [
            (&b"\x00\x00\x01\x00rest"[..], Some("image/x-icon")),
            (b"\x89PNG\r\n", Some("image/png")),
            (b"GIF89a", Some("image/gif")),
            (b"\xff\xd8\xff\xe0", Some("image/jpeg")),
            (b"RIFF\x00\x00\x00\x00WEBPVP8 ", Some("image/webp")),
            (b"RIFF", None),
            (b"<svg onload=alert(1)>", None),
            (b"<!doctype html>", None),
            (b"", None),
        ] {
            assert_eq!(sniff(bytes), want);
        }
    }

    #[test]
    fn hosts_are_names() {
        for host in ["example.com", "a.b.example.co", "xn--bcher-kva.example"] {
            assert!(HOST.is_match(host), "{host}");
        }
        for host in [
            "localhost",
            "127.0.0.1",
            "[::1]",
            "example.com:8080",
            "a@example.com",
            "example.com/x",
            "example.com?x",
            "example.com\n",
            "",
        ] {
            assert!(!HOST.is_match(host), "{host}");
        }
    }
}
