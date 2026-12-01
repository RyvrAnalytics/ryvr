//! The tracker endpoint, filtering, the queue and the writer.

pub mod bots;
pub mod hit_url;
pub mod source;
pub mod useragent;
pub mod visitor;

use laravel::prelude::*;

/// The tracker, as the packages/tracker build writes it.
const TRACKER: &str = include_str!("r.js");

pub fn routes(route: &mut Router) {
    route.get("/r.js", tracker);
}

async fn tracker() -> Response {
    TRACKER
        .into_response()
        .with_header("content-type", "text/javascript; charset=utf-8")
        .with_header("cache-control", "public, max-age=3600")
        .with_header("access-control-allow-origin", "*")
        .with_header("cross-origin-resource-policy", "cross-origin")
}
