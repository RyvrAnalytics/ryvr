use chrono::{DateTime, TimeDelta, Utc};
use laravel::axum::{body::to_bytes, extract::Request as RawRequest};
use laravel::prelude::*;
use serde::Deserialize;
use serde_json::{Map, Value, json};
use std::net::IpAddr;
use uuid::Uuid;

use super::collector::{BODY_LIMIT, Collector, Hit, Outcome, code, event_id, now};
use super::{request_parts, store};

#[derive(Deserialize)]
struct BatchEvent {
    name: String,
    url: String,
    referrer: Option<String>,
    props: Option<Map<String, Value>>,
    revenue: Option<f64>,
    currency: Option<String>,
    event_id: Option<String>,
    ip: Option<String>,
    user_agent: Option<String>,
    ts: Option<Value>,
}

impl BatchEvent {
    fn valid(&self) -> bool {
        !self.name.is_empty()
            && self.name.chars().count() <= 120
            && self.url.len() <= 2048
            && url::Url::parse(&self.url).is_ok_and(|u| matches!(u.scheme(), "http" | "https") && u.has_host())
            && self.referrer.as_ref().is_none_or(|s| s.len() <= 2048)
            && self.event_id.as_ref().is_none_or(|s| s.len() <= 255)
            && self.user_agent.as_ref().is_none_or(|s| s.len() <= 512)
            && self.revenue.is_none_or(|v| (0.0..=1e12).contains(&v))
            && self
                .currency
                .as_ref()
                .is_none_or(|s| s.is_empty() || code(&s.to_ascii_uppercase(), 3))
    }
}

fn event_time(ts: Option<&Value>, now: DateTime<Utc>) -> Option<DateTime<Utc>> {
    let earliest = now - TimeDelta::hours(72);
    let latest = now + TimeDelta::minutes(5);
    let at = match ts {
        None => now,
        Some(Value::String(s)) => DateTime::parse_from_rfc3339(s).ok()?.to_utc(),
        Some(Value::Number(n)) => {
            let ms = (n.as_f64()? * 1000.0) as i64;
            DateTime::from_timestamp_millis(ms.clamp(earliest.timestamp_millis(), latest.timestamp_millis()))?
        }
        _ => return None,
    };
    Some(at.clamp(earliest, latest))
}

fn failure(status: u16, message: &str) -> Response {
    Json(json!({"message":message})).with_status(status)
}

pub(super) async fn batch(raw: RawRequest) -> Response {
    receive(raw)
        .await
        .unwrap_or_else(|_| failure(500, "Something went wrong."))
        .with_header("cache-control", "no-store")
}

async fn receive(raw: RawRequest) -> laravel::Result<Response> {
    let (request, body) = request_parts(raw);
    let site = match request.bearer_token() {
        Some(token) => store::site_for_secret(token).await?,
        None => None,
    };
    let Some(site) = site else {
        return Ok(failure(401, "A valid secret ingest key is required.")
            .with_header("www-authenticate", r#"Bearer realm="ryvr""#));
    };
    let collector = laravel::resolve::<Collector>().await?;
    if !collector.allow(None, &site.id, 120) {
        return Ok(failure(429, "Too many requests.").with_header("retry-after", "60"));
    }
    let Ok(raw) = to_bytes(body, 500 * BODY_LIMIT).await else {
        return Ok(failure(413, "Batch is too large."));
    };
    let events = match serde_json::from_slice::<Option<Vec<&serde_json::value::RawValue>>>(&raw) {
        Ok(None) => Vec::new(),
        Ok(Some(v)) if v.len() <= 500 => v,
        _ => return Ok(failure(422, "Send a JSON array of up to 500 events.")),
    };
    let count = events.len();
    let mut accepted = 0;
    for raw in events {
        let Ok(e) = serde_json::from_str::<BatchEvent>(raw.get()) else {
            continue;
        };
        if !e.valid() {
            continue;
        }
        let now = now();
        let Some(at) = event_time(e.ts.as_ref(), now) else {
            continue;
        };
        let ip = match e.ip.as_deref().filter(|s| !s.is_empty()) {
            None => request.ip(),
            Some(s) => match s.parse::<IpAddr>() {
                // Dual-stack servers pass IPv4 visitors on as ::ffff:203.0.113.9.
                Ok(ip) => ip.to_canonical(),
                Err(_) => continue,
            },
        };
        let ua = e
            .user_agent
            .as_deref()
            .filter(|s| !s.is_empty())
            .or_else(|| request.header("user-agent"))
            .unwrap_or_default();
        let supplied = e.event_id.as_deref().filter(|s| !s.is_empty());
        let id = supplied.map_or_else(
            || event_id(now),
            |s| {
                Uuid::parse_str(s)
                    .unwrap_or_else(|_| Uuid::new_v5(&Uuid::NAMESPACE_URL, format!("{}:{s}", site.id).as_bytes()))
            },
        );
        let payload = json!({"n":e.name, "u":e.url, "p":e.props, "r":e.referrer, "$":e.revenue, "cur":e.currency});
        if collector
            .record(Hit {
                payload,
                site: &site,
                ip,
                ua,
                language: "",
                country: "",
                at,
                id,
                claim: supplied.is_some(),
            })
            .await?
            == Outcome::Accepted
        {
            accepted += 1;
        }
    }
    Ok(Json(json!({"accepted":accepted,"rejected":count-accepted})).with_status(202))
}
