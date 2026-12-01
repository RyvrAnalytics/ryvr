//! What surrounds every page: shared data and security headers.

use laravel::http::{Next, middleware};
use laravel::inertia::{self, Props, props};
use laravel::prelude::*;
use laravel::view;

use crate::domains::identity::User;

pub struct HandleInertiaRequests;

impl inertia::Middleware for HandleInertiaRequests {
    async fn share(&self, request: &Request) -> laravel::Result<Props> {
        let user: Option<User> = request.user().await?;
        let user = user.map(|user| serde_json::json!({ "id": user.id, "name": user.name, "email": user.email }));

        Ok(props! {
            name => "RYVR",
            auth => serde_json::json!({ "user": user }),
            workspace => inertia::null(),
            rail => Vec::<String>::new(),
            once => serde_json::json!({}),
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
