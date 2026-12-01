//! Analytics shown inside other sites: keys, short-lived tokens and the widgets they allow.

mod frame;
mod origins;
mod pages;
pub mod store;
mod token;
mod tokens_api;
mod widgets;

use std::net::IpAddr;

use laravel::container::Registrar;
use laravel::prelude::*;
use laravel::task::Ticks;
use serde_json::json;

pub use frame::allow_framing;
pub use pages::routes;

use crate::domains::reporting::{Analytics, Limiter, now};
use crate::platform::clickhouse::{Client, Limits};

/// Viewers are not signed in, so their queries may cost less than the dashboard's.
const QUERY_LIMITS: Limits = Limits {
    seconds: 5,
    rows: 200_000_000,
};

/// Reports for viewers of embeds.
pub struct EmbedAnalytics(pub Analytics);

#[derive(Default)]
pub struct EmbedLimits(pub(crate) Limiter);

pub fn services(app: &mut Registrar) {
    app.instance(EmbedLimits::default());
    app.singleton(async |app| {
        let client = (*app.resolve::<Client>().await?).clone();
        Ok(EmbedAnalytics(Analytics::new(client.with_limits(QUERY_LIMITS))))
    });
}

pub fn ticks(ticks: &mut Ticks) {
    ticks
        .every(1.hours(), async || store::purge(now()).await)
        .immediately()
        .name("embedding.purge")
        .when(|host| host.is_server());
}

/// What viewers and other servers call. They send no cookies, and none are used.
pub fn public_routes(route: &mut Router) {
    frame::routes(route);
    widgets::routes(route);
    tokens_api::routes(route);
}

fn refuse(status: u16, code: &str, message: &str) -> Response {
    let response = Json(json!({"error": {"code": code, "message": message}})).with_status(status);
    match status {
        401 => response.with_header("www-authenticate", r#"Bearer realm="ryvr-embed""#),
        429 => response.with_header("retry-after", "60"),
        _ => response,
    }
}

/// What every answer to a viewer says: nothing is cached, indexed or passed on.
fn private(response: Response) -> Response {
    response.with_headers([
        ("x-content-type-options", "nosniff"),
        ("referrer-policy", "no-referrer"),
        ("x-robots-tag", "noindex, nofollow"),
        ("cache-control", "private, no-store, max-age=0"),
        ("vary", "Origin, Authorization"),
    ])
}

/// The address to count attempts by: one person usually has the whole /64 around an IPv6 address.
fn network(ip: IpAddr) -> String {
    match ip {
        IpAddr::V4(v4) => v4.to_string(),
        IpAddr::V6(v6) => format!("{}/64", std::net::Ipv6Addr::from(u128::from(v6) & (u128::MAX << 64))),
    }
}

#[cfg(test)]
mod tests {
    use super::network;

    #[test]
    fn limits_count_networks() {
        for (ip, want) in [
            ("2001:db8:1:2:3::4", "2001:db8:1:2::/64"),
            ("2001:db8:1:2:ffff::1", "2001:db8:1:2::/64"),
            ("203.0.113.9", "203.0.113.9"),
        ] {
            assert_eq!(network(ip.parse().unwrap()), want);
        }
    }
}
