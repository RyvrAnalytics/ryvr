use laravel::http::{Next, middleware};
use laravel::prelude::*;
use laravel::view::Html;

use super::{EmbedLimits, network, private, refuse, store};
use crate::domains::reporting::server_error;

const PAGES_PER_MINUTE: u32 = 120;

/// The widget script, as the packages/embed build writes it.
const SCRIPT: &str = include_str!("../../../public/embed.js");

/// Marks a response that the sites in its own policy may show in a frame.
#[derive(Clone)]
struct Framed;

pub(super) fn routes(route: &mut Router) {
    route.get("/embed.js", script);
    route.get("/embed/v1/{key}/dashboard", page);
}

async fn script() -> Response {
    SCRIPT.with_headers([
        ("content-type", "text/javascript; charset=utf-8"),
        ("cache-control", "public, max-age=3600"),
        ("access-control-allow-origin", "*"),
        ("cross-origin-resource-policy", "cross-origin"),
        ("x-content-type-options", "nosniff"),
    ])
}

/// Takes the general refusal to be framed off pages that say themselves who may frame them.
#[middleware]
pub async fn allow_framing(request: Request, next: Next) -> Response {
    let mut response = next.run(request).await;
    if response.extensions_mut().remove::<Framed>().is_some() {
        response.headers_mut().remove("x-frame-options");
    }
    response
}

/// The iframe. The token arrives in the address fragment or by message, never in the path or query,
/// so it is not logged. The key is in the path so frame-ancestors can be sent.
async fn page(request: Request) -> Response {
    private(find(&request).await.unwrap_or_else(server_error))
}

async fn find(request: &Request) -> laravel::Result<Response> {
    let limits = laravel::resolve::<EmbedLimits>().await?;
    if !limits
        .0
        .allow(format!("page|{}", network(request.ip())), PAGES_PER_MINUTE)
    {
        return Ok(refuse(429, "rate_limited", "Too many requests."));
    }
    let Some(key) = store::by_public_id(request.route("key").unwrap_or_default()).await? else {
        return Ok("Not found.\n"
            .with_status(404)
            .with_header("content-security-policy", "default-src 'none'; frame-ancestors 'none'"));
    };
    let nonce = laravel::str::random(32);
    let policy = format!(
        "frame-ancestors {}; default-src 'none'; script-src 'self' 'nonce-{nonce}'; style-src 'self' 'unsafe-inline'; \
         connect-src 'self'; img-src 'self' data:; base-uri 'none'; form-action 'none'",
        key.limits.origins.join(" ")
    );
    let mut response =
        Html::raw(document(&nonce, &key.public_id, &request.origin())).with_header("content-security-policy", policy);
    response.extensions_mut().insert(Framed);
    Ok(response)
}

fn document(nonce: &str, key: &str, host: &str) -> String {
    let host = host
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&#34;")
        .replace('\'', "&#39;");
    format!(
        r#"<!DOCTYPE html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<meta name="robots" content="noindex, nofollow">
<meta name="referrer" content="no-referrer">
<title>Analytics</title>
<style nonce="{nonce}">html,body{{margin:0;padding:0;background:transparent}}</style>
</head>
<body><div id="ryvr-embed" data-kid="{key}" data-host="{host}"></div>
<script src="/embed.js" nonce="{nonce}"></script>
<script nonce="{nonce}">window.RyvrEmbed && window.RyvrEmbed.frame(document.getElementById('ryvr-embed'));</script>
</body>
</html>
"#
    )
}
