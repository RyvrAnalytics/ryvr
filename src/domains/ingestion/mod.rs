//! The tracker endpoint, filtering, the queue and the writer.

mod batch;
pub mod bots;
mod collector;
pub mod geo;
pub mod hit_url;
mod limits;
mod queue;
mod rules;
pub mod source;
pub mod spam;
mod store;
pub mod useragent;
pub mod visitor;
mod writer;

use std::path::Path;

use crate::config::Ryvr;
use crate::platform::clickhouse::Client;
pub use collector::Collector;
pub use store::{QUEUE_LENGTH, SecretKey, add_secret_key, delete_secret_key, forget, holds, queue_length, secret_keys};
pub use writer::{Writer, tick};

use crate::domains::sites::host::INGEST_PREFIX;
use collector::{BODY_LIMIT, Hit, Outcome};
use laravel::axum::{
    body::{Body, to_bytes},
    extract::Request as RawRequest,
};
use laravel::config::Section;
use laravel::prelude::*;
use serde_json::Value;

/// The tracker, as the packages/tracker build writes it.
const TRACKER: &str = include_str!("r.js");

pub fn services(app: &mut laravel::container::Registrar) {
    app.singleton(async |app| Collector::new(app.config().section::<Ryvr>().clone()).await);
    app.singleton(async |app| Ok(Writer::new((*app.resolve::<Client>().await?).clone())));
}

pub fn ticks(ticks: &mut laravel::task::Ticks) {
    ticks
        .every(1.seconds(), tick)
        .name("ingestion.write")
        .when(|host| host.is_server())
        .run_on_shutdown();
    ticks
        .every(1.seconds(), refresh)
        .name("ingestion.refresh")
        .when(|host| host.is_server());
    ticks
        .every(1.days(), locations)
        .immediately()
        .name("ingestion.locations")
        .when(|host| host.is_server());
    ticks
        .every(1.days(), referrer_spam)
        .immediately()
        .name("ingestion.referrer_spam")
        .when(|host| host.is_server());
    ticks
        .every(1.hours(), purge)
        .immediately()
        .name("ingestion.purge")
        .when(|host| host.is_server());
}

async fn refresh(c: Inject<Collector>) -> laravel::Result<()> {
    c.refresh().await
}
/// The free location database is kept up to date when the install asks for it.
async fn locations(config: Section<Ryvr>) -> laravel::Result<()> {
    match config.geoip_database.as_deref().filter(|path| !path.is_empty()) {
        Some(path) if config.geoip_auto_update => geo::keep_fresh(Path::new(path), collector::now()).await,
        _ => Ok(()),
    }
}

/// The install's own referrer spam list is downloaded again when the install names where from.
async fn referrer_spam(config: Section<Ryvr>) -> laravel::Result<()> {
    let url = config.referrer_spam_url.as_deref().filter(|url| !url.is_empty());
    let path = config.referrer_spam_file.as_deref().filter(|path| !path.is_empty());
    match (url, path) {
        (Some(url), Some(path)) => spam::keep_fresh(url, Path::new(path), collector::now()).await,
        (Some(_), None) => Err(laravel::Error::msg(
            "RYVR_REFERRER_SPAM_URL needs RYVR_REFERRER_SPAM_FILE to say where to keep the list.",
        )),
        _ => Ok(()),
    }
}

async fn purge() -> laravel::Result<()> {
    store::purge(collector::now()).await
}

pub fn routes(route: &mut Router) {
    route.post("/e", collect);
    route.options("/e", preflight);
    route.post("/v1/batch", batch::batch);
}

pub fn tracker_routes(route: &mut Router) {
    route.get("/r.js", tracker);
}

fn request_parts(raw: RawRequest) -> (Request, Body) {
    let (parts, body) = raw.into_parts();
    (Request::from_http(RawRequest::from_parts(parts, Body::empty())), body)
}

fn cors(status: u16) -> Response {
    "".with_status(status).with_headers([
        ("access-control-allow-origin", "*"),
        ("access-control-allow-methods", "POST, OPTIONS"),
        ("access-control-allow-headers", "Content-Type"),
        ("access-control-max-age", "86400"),
        ("cache-control", "no-store"),
    ])
}

async fn preflight() -> Response {
    cors(204)
}

async fn collect(raw: RawRequest) -> Response {
    let (request, body) = request_parts(raw);
    let Ok(bytes) = to_bytes(body, BODY_LIMIT).await else {
        return cors(400);
    };
    let Ok(payload @ Value::Object(_)) = serde_json::from_slice(&bytes) else {
        return cors(400);
    };
    match collect_hit(&request, payload).await {
        Ok(Outcome::Invalid) => cors(400),
        Ok(_) => cors(202),
        Err(_) => cors(503),
    }
}

async fn collect_hit(request: &Request, payload: Value) -> laravel::Result<Outcome> {
    let key = collector::text(&payload["k"]);
    if key.len() > 64 || !key.starts_with(INGEST_PREFIX) {
        return Ok(Outcome::Invalid);
    }
    let Some(site) = store::site_by_key(&key).await? else {
        return Ok(Outcome::Invalid);
    };
    let c = laravel::resolve::<Collector>().await?;
    let ip = request.ip();
    if !c.allow(Some(ip), &key, c.config.rate_limit) {
        return Ok(Outcome::Dropped);
    }
    // Older copies of the tracker still send hits after a visitor declined. Nothing about them is kept.
    if payload["c"] == "denied" {
        return Ok(Outcome::Dropped);
    }
    let country = request
        .header("cf-ipcountry")
        .filter(|s| !s.is_empty())
        .or_else(|| request.header("x-country-code"))
        .unwrap_or_default()
        .to_ascii_uppercase();
    let country = if c.config.trust_cdn_country && collector::code(&country, 2) && country != "XX" {
        &country
    } else {
        ""
    };
    let at = collector::now();
    c.record(Hit {
        payload,
        site: &site,
        ip,
        ua: request.header("user-agent").unwrap_or_default(),
        language: &collector::language(request.header("accept-language").unwrap_or_default()),
        country,
        at,
        id: collector::event_id(at),
        claim: false,
    })
    .await
}

async fn tracker() -> Response {
    TRACKER
        .into_response()
        .with_header("content-type", "text/javascript; charset=utf-8")
        .with_header("cache-control", "public, max-age=3600")
        .with_header("access-control-allow-origin", "*")
        .with_header("cross-origin-resource-policy", "cross-origin")
        .with_header("x-content-type-options", "nosniff")
}
