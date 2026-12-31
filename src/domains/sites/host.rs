use chrono::{DateTime, FixedOffset};

use crate::domains::lowercase;

pub const INGEST_PREFIX: &str = "ryvr_ingest_";

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Site {
    pub id: String,
    pub name: String,
    pub domain: String,
    pub ingest_key: String,
    pub allowed_hostnames: Vec<String>,
    pub hash_routing: bool,
    pub timezone: String,
    pub environment: String,
    pub archived_at: Option<DateTime<FixedOffset>>,
}

impl Site {
    pub fn hostnames(&self) -> Vec<String> {
        let domain = normalize_host(&self.domain);
        let twin = domain
            .strip_prefix("www.")
            .map_or_else(|| format!("www.{domain}"), str::to_owned);
        let mut hosts = vec![domain, twin];
        hosts.extend(
            self.allowed_hostnames
                .iter()
                .map(|h| normalize_host(h))
                .filter(|h| !h.is_empty()),
        );
        hosts
    }

    pub fn accepts(&self, host: &str) -> bool {
        !host.is_empty() && self.hostnames().iter().any(|allowed| host_matches(allowed, host))
    }
}

/// Whether a hostname is the allowed one, or belongs to an allowed `*.example.com`.
pub fn host_matches(allowed: &str, host: &str) -> bool {
    allowed == host || (allowed.starts_with("*.") && host.ends_with(&allowed[1..]))
}

pub fn normalize_host(value: &str) -> String {
    let lower = lowercase(value.trim());
    let mut host = lower.as_str();
    if let Some((scheme, rest)) = host.split_once("://")
        && scheme.starts_with(|c: char| c.is_ascii_lowercase())
        && scheme
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b"+.-".contains(&b))
    {
        host = rest;
    }
    host.split(['/', ':'])
        .next()
        .unwrap_or_default()
        .trim_end_matches('.')
        .to_owned()
}
