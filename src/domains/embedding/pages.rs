//! Managing embed keys.

use std::collections::BTreeMap;

use chrono::{DateTime, SecondsFormat};
use laravel::inertia::{self, Page, props};
use laravel::prelude::*;
use serde_json::{Value, json};

use super::origins;
use super::store::{self, Key, Limits, SECRET_PREFIX};
use super::token::{MAX_ORIGINS, WIDGETS, unique};
use crate::domains::gate::{Capability::ManageEmbeds, require};
use crate::domains::identity::User;
use crate::domains::sites::forms::Form;
use crate::domains::sites::store as sites;
use crate::platform::lang::{t, tr};
use crate::shell::toast;

const MAX_KEYS: usize = 20;
const TTL_CHOICES: &[i64] = &[300, 600, 900, 1800, 3600];

pub fn routes(route: &mut Router) {
    route
        .prefix("/workspace/embedding")
        .middleware(require(ManageEmbeds))
        .group(|route| {
            route.get("/", index);
            route.post("/", create);
            route.patch("/{id}", update);
            route.post("/{id}/rotate", rotate);
            route.delete("/{id}", remove);
        });
}

async fn index(request: Request) -> laravel::Result<Page> {
    let time = |at: i64| DateTime::from_timestamp(at, 0).map(|t| t.to_rfc3339_opts(SecondsFormat::Secs, true));
    let keys: Vec<_> = store::keys()
        .await?
        .into_iter()
        .map(|k| {
            json!({"id": k.id, "public_id": k.public_id, "name": k.limits.name,
                "preview": format!("{SECRET_PREFIX}…{}", k.last_four), "allowed_origins": k.limits.origins,
                "projects": k.limits.site_ids, "widgets": k.limits.widgets, "max_ttl_seconds": k.limits.max_ttl,
                "creator": k.creator, "last_used_at": k.last_used_at.and_then(time), "created_at": time(k.created_at),
                "manageable": true})
        })
        .collect();
    let projects: Vec<_> = sites::active()
        .await?
        .into_iter()
        .map(|s| json!({"id": s.id, "name": s.name}))
        .collect();
    let base = request.origin();
    Ok(inertia::render(
        "workspace/Embedding",
        props! { keys, projects, canCreateUnlimited => true, widgets => WIDGETS, ttlChoices => TTL_CHOICES,
        embedUrl => format!("{base}/embed/v1"), mintUrl => format!("{base}/api/v1/embed/tokens"),
        scriptUrl => format!("{base}/embed.js") },
    ))
}

async fn read(request: &Request) -> laravel::Result<Limits> {
    let fields: BTreeMap<String, Value> = request.parse()?;
    let list = |key: &str| -> Vec<String> {
        let items = fields.get(key).and_then(Value::as_array);
        items
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .map(|s| s.trim().to_owned())
            .collect()
    };
    let mut form = Form::read(request)?;
    let name = form.required("name", 100);
    let max_ttl = form.text("max_ttl_seconds").parse().unwrap_or_default();
    if !TTL_CHOICES.contains(&max_ttl) {
        form.fail("max_ttl_seconds", t("Choose how long tokens may live."));
    }
    let mut allowed = Vec::new();
    for origin in list("allowed_origins") {
        match origins::normalize(&origin) {
            Some(origin) => allowed.push(origin),
            None => form.fail(
                "allowed_origins",
                tr(
                    ":origin is not an allowed origin. Use https://host, https://*.host, or http://localhost:port for development.",
                    &[("origin", &format!("{origin:?}"))],
                ),
            ),
        }
    }
    let allowed = unique(allowed);
    if allowed.is_empty() || allowed.len() > MAX_ORIGINS {
        let most = MAX_ORIGINS.to_string();
        form.fail(
            "allowed_origins",
            tr("Add between 1 and :most origins.", &[("most", &most)]),
        );
    }
    let chosen = unique(list("widgets"));
    let widgets: Vec<_> = WIDGETS
        .iter()
        .map(|w| (*w).to_owned())
        .filter(|w| chosen.contains(w))
        .collect();
    if widgets.is_empty() || widgets.len() != chosen.len() {
        form.fail("widgets", t("Choose at least one widget."));
    }
    // Without a choice, the key covers every site, also those added later.
    let mut ids = unique(list("project_ids"));
    ids.sort_unstable();
    if !ids.is_empty() {
        let known = sites::active().await?;
        if ids.iter().any(|id| !known.iter().any(|s| s.id == *id)) {
            form.fail("project_ids", t("One of the chosen sites does not exist."));
        }
    }
    form.finish()?;
    Ok(Limits {
        name,
        origins: allowed,
        site_ids: (!ids.is_empty()).then_some(ids),
        widgets,
        max_ttl,
    })
}

async fn create(Authenticated(user): Authenticated<User>, request: Request) -> laravel::Result<Redirect> {
    let limits = read(&request).await?;
    if store::keys().await?.len() >= MAX_KEYS {
        laravel::validation::invalid!(name => t("There are too many embed keys. Revoke one first."));
    }
    issue(
        &request,
        &limits,
        &user,
        &t("Embed key created. Copy the secret now: it is shown only once."),
    )
    .await
}

async fn issue(request: &Request, limits: &Limits, user: &User, message: &str) -> laravel::Result<Redirect> {
    let key = store::add(limits, &user.name).await?;
    request
        .session()?
        .put("once.newEmbedKey", json!({"id": key.public_id, "secret": key.secret}));
    toast(message)?;
    Ok(Redirect::back().status(303))
}

async fn find(request: &Request) -> laravel::Result<Key> {
    store::key(request.route("id").or_abort(404)?).await?.or_abort(404)
}

async fn update(request: Request) -> laravel::Result<Redirect> {
    let key = find(&request).await?;
    store::update(&key.id, &read(&request).await?).await?;
    toast(&t("Embed key updated."))?;
    Ok(Redirect::back().status(303))
}

/// Makes a copy with a new secret. The old key works until it is revoked, so servers can switch over
/// without downtime.
async fn rotate(Authenticated(user): Authenticated<User>, request: Request) -> laravel::Result<Redirect> {
    let key = find(&request).await?;
    let message = t("New key created. Deploy it, then revoke the old one.");
    issue(&request, &key.limits, &user, &message).await
}

async fn remove(request: Request) -> laravel::Result<Redirect> {
    let key = find(&request).await?;
    store::delete(&key.id).await?;
    toast(&t("Embed key revoked. Its tokens stop working now."))?;
    Ok(Redirect::back().status(303))
}
