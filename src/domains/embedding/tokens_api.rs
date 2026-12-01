//! Signing tokens for servers without a library for it.

use chrono::{DateTime, SecondsFormat};
use laravel::axum::body::{Body, to_bytes};
use laravel::axum::extract::Request as RawRequest;
use laravel::prelude::*;
use serde::Deserialize;
use serde_json::json;
use uuid::Uuid;

use super::token::{
    self, AUDIENCE, CLOCK_SKEW, Claims, DEFAULT_TTL, Failure, FilterScope, HARD_TTL, PeriodScope, Scope,
};
use super::{EmbedLimits, refuse, store};
use crate::domains::reporting::access::{Key, SCOPE_EMBED, authorize};
use crate::domains::reporting::{now, server_error};
use crate::domains::sites::store as sites;

const MINTS_PER_MINUTE: u32 = 120;
const BODY_LIMIT: usize = 1 << 16;

pub(super) fn routes(route: &mut Router) {
    route.prefix("/api/v1/embed/tokens").group(|route| {
        route.post("/", mint);
        route.post("/{jti}/revoke", revoke);
    });
}

async fn allowed(request: &Request) -> Result<Key, Response> {
    let limits = laravel::resolve::<EmbedLimits>().await.map_err(server_error)?;
    authorize(request, SCOPE_EMBED, &limits.0, MINTS_PER_MINUTE)
        .await
        .map_err(|refused| *refused)
}

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct Asked {
    key_id: Option<String>,
    ttl: Option<i64>,
    sub: Option<String>,
    sites: Option<Vec<String>>,
    widgets: Option<Vec<String>>,
    origins: Option<Vec<String>>,
    #[serde(deserialize_with = "token::object")]
    period: Option<PeriodScope>,
    #[serde(deserialize_with = "token::object")]
    filters: Option<FilterScope>,
    timezone: Option<String>,
    theme: Option<String>,
}

async fn mint(raw: RawRequest) -> Response {
    let (parts, body) = raw.into_parts();
    let request = Request::from_http(RawRequest::from_parts(parts, Body::empty()));
    let key = match allowed(&request).await {
        Ok(key) => key,
        Err(refused) => return refused,
    };
    if request.headers().contains_key("origin") {
        let message = "Mint embed tokens on your server. This endpoint does not accept browser requests.";
        return refuse(400, "browser_not_allowed", message);
    }
    let asked = to_bytes(body, BODY_LIMIT)
        .await
        .ok()
        .and_then(|bytes| token::read_object::<Asked>(&bytes));
    let Some(asked) = asked else {
        return refuse(422, "invalid_parameter", "The request could not be read.");
    };
    sign(&key, asked).await.unwrap_or_else(server_error)
}

/// The token is verified before it is returned, so the same limits apply as when it is used.
async fn sign(key: &Key, asked: Asked) -> laravel::Result<Response> {
    let Some(k) = store::by_public_id(asked.key_id.as_deref().unwrap_or_default()).await? else {
        return Ok(refuse(404, "key_not_found", "Embed key not found."));
    };
    let ids = match asked.sites {
        Some(ids) => ids,
        None => sites::active()
            .await?
            .into_iter()
            .map(|s| s.id)
            .filter(|id| key.covers(id) && k.limits.site_ids.as_ref().is_none_or(|ids| ids.contains(id)))
            .collect(),
    };
    // An API key never mints access to sites it cannot read itself.
    if ids.iter().any(|id| !key.covers(id)) {
        let message = "The API key cannot read one of these sites.";
        return Ok(refuse(403, "site_not_allowed", message));
    }
    let longest = k.limits.max_ttl.min(HARD_TTL);
    let ttl = match asked.ttl.unwrap_or_default() {
        0 => DEFAULT_TTL.min(k.limits.max_ttl),
        ttl => ttl,
    };
    if !(30..=longest).contains(&ttl) {
        let message = format!("ttl must be between 30 and {longest} seconds for this embed key.");
        return Ok(refuse(422, "token_lifetime_too_long", &message));
    }
    let scope = Scope {
        sites: Some(ids),
        widgets: Some(asked.widgets.unwrap_or_else(|| k.limits.widgets.clone())),
        origins: Some(asked.origins.unwrap_or_else(|| k.limits.origins.clone())),
        period: asked.period,
        filters: asked.filters,
        timezone: asked.timezone,
        theme: asked.theme,
    };
    let iat = now().timestamp();
    let exp = iat + ttl;
    let jti = Uuid::new_v4().to_string();
    let signed = token::encode(
        &k,
        &Claims {
            iss: Some(k.public_id.clone()),
            aud: Some(AUDIENCE.into()),
            sub: asked.sub,
            iat: Some(iat),
            exp: Some(exp),
            nbf: None,
            jti: Some(jti.clone()),
            ryvr: Some(serde_json::to_value(scope)?),
        },
    )?;
    match token::verify(&signed, &k.public_id).await {
        Ok(_) => {}
        Err(Failure::Server(error)) => return Err(error),
        Err(Failure::Refused(no)) => {
            let status = if no.status == 403 { 403 } else { 422 };
            return Ok(refuse(status, no.code, &no.reason));
        }
    }
    let expires = DateTime::from_timestamp(exp, 0).map(|t| t.to_rfc3339_opts(SecondsFormat::Secs, true));
    Ok(
        Json(json!({"token": signed, "key_id": k.public_id, "jti": jti, "expires_at": expires}))
            .with_header("cache-control", "no-store"),
    )
}

/// Refuses one token until it would have expired anyway.
async fn revoke(request: Request) -> Response {
    if let Err(refused) = allowed(&request).await {
        return refused;
    }
    let jti = request.route("jti").unwrap_or_default();
    if !token::is_token_id(jti) {
        return refuse(400, "invalid_parameter", "That is not a token id.");
    }
    match store::revoke(jti, now().timestamp() + HARD_TTL + 2 * CLOCK_SKEW).await {
        Ok(()) => Json(json!({"revoked": true, "jti": jti})).with_header("cache-control", "no-store"),
        Err(error) => server_error(error),
    }
}
