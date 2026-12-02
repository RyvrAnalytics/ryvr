//! What surrounds every page: shared data, the language and security headers.

use laravel::http::{Method, Next, middleware};
use laravel::inertia::{self, Props, props};
use laravel::prelude::*;
use laravel::view;
use serde_json::{Map, Value, json};

use crate::domains::identity::User;
use crate::domains::{installation, reporting::Analytics, sites};
use crate::platform::lang;

/// Shows a message on the next page. The caller translates it.
pub(crate) fn toast(message: &str) -> laravel::Result<()> {
    inertia::flash("toast", json!({"type": "success", "message": message}))
}

pub(crate) fn once(session: &Session, key: &str, value: String) {
    session.put(&format!("once.{key}"), value);
}

async fn rail() -> laravel::Result<Vec<Value>> {
    let sites = sites::store::active().await?;
    let ids: Vec<_> = sites.iter().map(|s| s.id.clone()).collect();
    let analytics = laravel::resolve::<Analytics>().await?;
    let live = analytics.realtime(&ids).await.unwrap_or_default();
    Ok(sites
        .into_iter()
        .map(|s| {
            json!({
                "id": s.id, "name": s.name, "domain": s.domain, "live": live.get(&s.id).copied().unwrap_or(0)
            })
        })
        .collect())
}

/// Finish reading a submitted form before resolving its session and permissions.
#[middleware]
pub async fn read_form(mut request: Request, next: Next) -> laravel::Result<Response> {
    if !matches!(*request.method(), Method::GET | Method::HEAD) {
        request.load_input().await?;
    }
    Ok(next.run(request).await)
}

/// Chooses the language: the person's own choice, then what the browser asks for, then the
/// install's default.
#[middleware]
pub async fn localize(request: Request, next: Next) -> laravel::Result<Response> {
    let user: Option<User> = request.user().await?;
    let locale = user
        .and_then(|user| user.locale)
        .and_then(|chosen| lang::supported(&chosen))
        .or_else(|| request.header("accept-language").and_then(lang::negotiate))
        .unwrap_or_else(lang::fallback);
    lang::set(locale);
    Ok(next.run(request).await)
}

pub struct HandleInertiaRequests;

impl inertia::Middleware for HandleInertiaRequests {
    async fn share(&self, request: &Request) -> laravel::Result<Props> {
        let user: Option<User> = request.user().await?;
        let workspace = user.as_ref().map(|u| u.role);
        let user = user.map(|u| json!({ "id": u.id, "name": u.name, "email": u.email, "locale": u.locale }));
        let session = request.session()?.clone();

        let locale = lang::current();
        Ok(props! {
            name => "RYVR",
            locale,
            // Large and the same on every page, so the browser keeps them until the language changes.
            strings => inertia::once(async move || lang::strings(locale)).once_as(format!("strings.{locale}")),
            auth => serde_json::json!({ "user": user }),
            workspace => inertia::lazy(async move || -> laravel::Result<Value> {
                let Some(role) = workspace else { return Ok(Value::Null) };
                let settings = installation::settings().await?;
                Ok(json!({"name": settings.name, "timezone": settings.timezone, "role": role, "can": role.abilities()}))
            }),
            rail => inertia::lazy(async move || -> laravel::Result<Vec<Value>> {
                if workspace.is_some() { rail().await } else { Ok(Vec::new()) }
            }),
            once => inertia::lazy(async move || session.pull::<Map<String, Value>>("once").unwrap_or_default()),
        })
    }
}

/// Only this server's own scripts run, and no other site may frame a page.
#[middleware]
pub async fn content_security_policy(request: Request, next: Next) -> Response {
    let nonce = laravel::str::random(32);
    view::use_csp_nonce(&nonce);

    next.run(request)
        .await
        .with_header(
            "content-security-policy",
            format!(
                "default-src 'self'; script-src 'self' 'nonce-{nonce}'; style-src 'self' 'unsafe-inline'; \
                 style-src-elem 'self' 'nonce-{nonce}'; style-src-attr 'unsafe-inline'; img-src 'self' data: https:; \
                 font-src 'self'; connect-src 'self'; frame-ancestors 'none'; base-uri 'self'; form-action 'self'; object-src 'none'"
            ),
        )
        .with_header("x-frame-options", "DENY")
        .with_header("referrer-policy", "strict-origin-when-cross-origin")
        .with_header("cross-origin-opener-policy", "same-origin")
        .with_header("permissions-policy", "camera=(), microphone=(), geolocation=(), interest-cohort=()")
}
