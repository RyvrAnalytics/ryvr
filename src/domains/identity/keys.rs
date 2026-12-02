//! Keys that read reports. A key without a user belongs to the install.

use chrono::{DateTime, SecondsFormat};
use laravel::db;
use laravel::http::{Next, middleware};
use laravel::inertia::{self, Page, props};
use laravel::prelude::*;
use serde_json::{Value, json};

use super::form::Form;
use super::limits::Limiter;
use super::{User, digest, now};
use crate::domains::gate::Capability::{ManageApiKeys, ManageEmbeds, UseApi};
use crate::domains::{legacy, sites};
use crate::shell::{once, toast};

pub const SCOPE_READ: &str = "analytics:read";
pub const SCOPE_EMBED: &str = "embed:mint";
pub const SCOPES: &[&str] = &[SCOPE_READ, SCOPE_EMBED];

#[derive(Clone, Default)]
pub struct ApiKey {
    pub id: i64,
    pub user_id: Option<i64>,
    pub owner: String,
    pub name: String,
    pub last_four: String,
    pub scopes: Vec<String>,
    /// Without a list, the key covers every site.
    pub site_ids: Option<Vec<String>>,
    pub created_at: i64,
    pub last_used_at: Option<i64>,
    pub expires_at: Option<i64>,
}

impl db::FromRow for ApiKey {
    fn from_row(row: &db::AnyRow) -> laravel::Result<Self> {
        let scopes: String = row.try_get("scopes")?;
        let sites: Option<String> = row.try_get("site_ids")?;
        Ok(Self {
            id: row.try_get("id")?,
            user_id: row.try_get("user_id")?,
            owner: row.try_get("owner")?,
            name: row.try_get("name")?,
            last_four: row.try_get("last_four")?,
            scopes: serde_json::from_str(&scopes)?,
            site_ids: sites.map(|sites| serde_json::from_str(&sites)).transpose()?,
            created_at: row.try_get("created_at")?,
            last_used_at: row.try_get("last_used_at")?,
            expires_at: row.try_get("expires_at")?,
        })
    }
}

impl ApiKey {
    pub fn has(&self, scope: &str) -> bool {
        self.scopes.iter().any(|own| own == scope)
    }

    /// Says whether the key may read a site.
    pub fn covers(&self, site: &str) -> bool {
        self.site_ids.as_ref().is_none_or(|ids| ids.iter().any(|id| id == site))
    }

    fn kind(&self) -> &'static str {
        if self.user_id.is_some() { "pat" } else { "org" }
    }

    fn shown(&self, viewer: &User) -> Value {
        let mine = self.user_id == Some(viewer.id);
        json!({
            "id": self.id.to_string(), "name": self.name, "type": self.kind(), "owner": self.owner,
            "preview": format!("ryvr_{}_…{}", self.kind(), self.last_four), "scopes": self.scopes, "projects": self.site_ids,
            "last_used_at": self.last_used_at.and_then(time), "expires_at": self.expires_at.and_then(time),
            "created_at": time(self.created_at), "mine": mine, "revocable": may_revoke(viewer, self),
        })
    }
}

fn time(at: i64) -> Option<String> {
    DateTime::from_timestamp(at, 0).map(|at| at.to_rfc3339_opts(SecondsFormat::Secs, true))
}

/// Returns the plain token, which is not stored.
pub async fn add(key: &ApiKey) -> laravel::Result<String> {
    let token = format!("ryvr_{}_{}", key.kind(), laravel::str::random(40));
    let (hash, last_four, created) = (digest(&token), &token[token.len() - 4..], now());
    let scopes = serde_json::to_string(&key.scopes)?;
    let sites = key.site_ids.as_ref().map(serde_json::to_string).transpose()?;
    db::query!(
        "INSERT INTO api_keys (user_id, name, token_hash, last_four, scopes, site_ids, created_at, expires_at)
        VALUES ({key.user_id}, {key.name}, {hash}, {last_four}, {scopes}, {sites}, {created}, {key.expires_at})"
    )
    .insert()
    .await?;
    Ok(token)
}

/// Finds an unexpired key and notes that it was used, at most once a minute.
pub async fn find(token: &str) -> laravel::Result<Option<ApiKey>> {
    let secret = token
        .strip_prefix("ryvr_pat_")
        .or_else(|| token.strip_prefix("ryvr_org_"));
    if !secret.is_some_and(|secret| secret.len() == 40 && secret.bytes().all(|c| c.is_ascii_alphanumeric())) {
        return Ok(None);
    }
    let (hash, now) = (digest(token), now());
    let legacy = legacy::digest(token).await?.unwrap_or_else(|| hash.clone());
    let key: Option<ApiKey> = db::query!(
        "SELECT k.*, ifnull(u.name, '') AS owner FROM api_keys k LEFT JOIN users u ON u.id = k.user_id
        WHERE k.token_hash IN ({hash}, {legacy}) AND (k.expires_at IS NULL OR k.expires_at > {now})"
    )
    .select_one_as()
    .await?;
    if let Some(key) = &key
        && key.last_used_at.is_none_or(|used| now - used > 60)
    {
        db::query!("UPDATE api_keys SET last_used_at = {now} WHERE id = {key.id}")
            .update()
            .await?;
    }
    Ok(key)
}

/// Authenticates API requests with a bearer key and a scope. The handler takes the key as an
/// extension, and must ask it which sites it covers.
#[middleware]
pub async fn with_key(
    limits: Inject<Limiter>,
    mut request: Request,
    next: Next,
    scope: &'static str,
    per_minute: u32,
) -> laravel::Result<Response> {
    let key = match request.bearer_token() {
        Some(token) => find(token).await,
        None => Ok(None),
    };
    let key = match key {
        Ok(Some(key)) => key,
        Ok(None) => {
            return Ok(deny(
                401,
                "A valid API key is required. Send it as \"Authorization: Bearer <key>\".",
            )
            .with_header("www-authenticate", "Bearer realm=\"ryvr\""));
        }
        Err(error) => return Ok(failed(error)),
    };
    if !key.has(scope) {
        return Ok(deny(403, &format!("This key is missing the {scope} permission.")));
    }
    match owner_may(&key).await {
        Ok(true) => {}
        Ok(false) => return Ok(deny(403, "The owner of this key may no longer use the API.")),
        Err(error) => return Ok(failed(error)),
    }
    if !limits.allow(&format!("key|{scope}|{}", key.id), per_minute) {
        return Ok(deny(429, "Too many requests. Slow down and retry in a minute.").with_header("retry-after", "60"));
    }
    request.extensions_mut().insert(key);
    Ok(next.run(request).await)
}

fn deny(status: u16, message: &str) -> Response {
    Json(json!({"message": message})).with_status(status)
}

/// Tells the caller nothing about the cause.
fn failed(error: laravel::Error) -> Response {
    laravel::report(error);
    deny(500, "Something went wrong.")
}

/// A personal key never does more than its owner may do now.
pub async fn owner_may(key: &ApiKey) -> laravel::Result<bool> {
    let Some(id) = key.user_id else { return Ok(true) };
    let owner = User::find(id).await?;
    Ok(owner.is_some_and(|u| u.role.can(UseApi) && (!key.has(SCOPE_EMBED) || u.role.can(ManageEmbeds))))
}

fn may_revoke(user: &User, key: &ApiKey) -> bool {
    key.user_id == Some(user.id) || user.role.can(ManageApiKeys)
}

fn scopes_for(user: &User) -> &'static [&'static str] {
    if user.role.can(ManageEmbeds) {
        SCOPES
    } else {
        &SCOPES[..1]
    }
}

pub async fn index(Authenticated(user): Authenticated<User>, request: Request) -> laravel::Result<Page> {
    let keys: Vec<ApiKey> = db::query!(
        "SELECT k.*, ifnull(u.name, '') AS owner FROM api_keys k LEFT JOIN users u ON u.id = k.user_id ORDER BY k.id DESC"
    )
    .select_as()
    .await?;
    // People see their own keys; admins see every key.
    let keys: Vec<Value> = keys
        .iter()
        .filter(|key| may_revoke(&user, key))
        .map(|key| key.shown(&user))
        .collect();
    let projects: Vec<Value> = sites::store::active()
        .await?
        .into_iter()
        .map(|site| json!({"id": site.id, "name": site.name}))
        .collect();
    let origin = request.origin();
    Ok(inertia::render(
        "workspace/ApiKeys",
        props! {
            keys, projects, scopes => scopes_for(&user), canUseApi => true, canManage => user.role.can(ManageApiKeys),
            canCreateOrgWide => true, mcpUrl => format!("{origin}/mcp"), apiUrl => format!("{origin}/api/v1"),
        },
    ))
}

pub async fn store(Authenticated(user): Authenticated<User>, request: Request) -> laravel::Result<Redirect> {
    let mut form = Form::read(&request)?;
    let mut key = ApiKey {
        name: form.required("name", 100),
        user_id: Some(user.id),
        scopes: form.list("scopes"),
        ..ApiKey::default()
    };
    if form.one_of("type", &["pat", "org"]) == "org" {
        laravel::abort_unless(user.role.can(ManageApiKeys), 403)?;
        key.user_id = None;
    }
    let allowed = scopes_for(&user);
    if key.scopes.is_empty() || key.scopes.iter().any(|scope| !allowed.contains(&scope.as_str())) {
        form.fail("scopes", "Choose at least one permission.");
    }
    key.site_ids = site_limit(&mut form).await?;
    match form.text("expires_in_days").as_str() {
        "" => {}
        days @ ("30" | "90" | "365") => key.expires_at = days.parse::<i64>().ok().map(|days| now() + days * 24 * 3600),
        _ => form.fail("expires_in_days", "Choose when the key expires."),
    }
    form.finish()?;
    once(request.session()?, "newToken", add(&key).await?);
    toast("Key created. Copy it now: it is shown only once.")?;
    Ok(Redirect::back().status(303))
}

/// Reads an optional list of sites; none means every site.
async fn site_limit(form: &mut Form) -> laravel::Result<Option<Vec<String>>> {
    let mut ids = form.list("project_ids");
    if ids.is_empty() {
        return Ok(None);
    }
    ids.sort();
    ids.dedup();
    let known = sites::store::active().await?;
    if ids.iter().any(|id| !known.iter().any(|site| site.id == *id)) {
        form.fail("project_ids", "One of the chosen sites does not exist.");
    }
    Ok(Some(ids))
}

pub async fn destroy(Authenticated(user): Authenticated<User>, request: Request) -> laravel::Result<Redirect> {
    let id: i64 = request.route("id").and_then(|id| id.parse().ok()).or_abort(404)?;
    let key: Option<ApiKey> = db::query!(
        "SELECT k.*, ifnull(u.name, '') AS owner FROM api_keys k LEFT JOIN users u ON u.id = k.user_id WHERE k.id = {id}"
    )
    .select_one_as()
    .await?;
    let key = key.filter(|key| may_revoke(&user, key)).or_abort(404)?;
    db::query!("DELETE FROM api_keys WHERE id = {key.id}").delete().await?;
    toast("Key revoked. Requests using it now fail.")?;
    Ok(Redirect::back().status(303))
}
