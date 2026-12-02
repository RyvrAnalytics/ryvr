use std::collections::HashMap;
use std::net::{IpAddr, Ipv6Addr};
use std::sync::Mutex;

use laravel::http::Request;
use sha2::{Digest, Sha256};

use super::now;
use crate::platform::lang::t;

/// Bounds the memory of the limiter.
const MAX_KEYS: usize = 200_000;

#[derive(Default)]
struct Window {
    minute: i64,
    hits: HashMap<[u8; 32], u32>,
}

/// Counts attempts per key in windows of one minute.
#[derive(Default)]
pub struct Limiter(Mutex<Window>);

impl Limiter {
    /// Records an attempt and says whether it is within the limit.
    pub fn allow(&self, key: &str, limit: u32) -> bool {
        let minute = now() / 60;
        let mut window = self.0.lock().unwrap_or_else(|e| e.into_inner());
        if window.minute != minute {
            window.minute = minute;
            window.hits.clear();
        }
        if window.hits.len() >= MAX_KEYS {
            window.hits.clear();
        }
        // Digests, because a visitor chooses how long an address is.
        let hits = window.hits.entry(Sha256::digest(key).into()).or_default();
        *hits = hits.saturating_add(1);
        *hits <= limit
    }

    /// Forgets a key, after a successful sign-in.
    pub fn reset(&self, key: &str) {
        let mut window = self.0.lock().unwrap_or_else(|e| e.into_inner());
        window.hits.remove(&<[u8; 32]>::from(Sha256::digest(key)));
    }

    /// Limits a form that anyone can send.
    pub(super) fn check(&self, request: &Request, what: &str, limit: u32) -> laravel::Result<()> {
        if self.allow(&format!("{what}|{}", network(request.ip())), limit) {
            Ok(())
        } else {
            Err(laravel::abort_with(429, t("Too many requests. Try again in a minute.")))
        }
    }
}

/// The address itself, or the /64 around an IPv6 address: one person usually has all of it.
pub fn network(ip: IpAddr) -> String {
    match ip.to_canonical() {
        IpAddr::V6(v6) => format!("{}/64", Ipv6Addr::from(u128::from(v6) & (u128::MAX << 64))),
        v4 => v4.to_string(),
    }
}
