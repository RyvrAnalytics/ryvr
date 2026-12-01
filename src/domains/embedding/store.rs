use std::sync::LazyLock;

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use chrono::{DateTime, Utc};
use laravel::{Result, crypt, db};
use rand::Rng;
use regex::Regex;
use sha2::{Digest, Sha256};

use crate::domains::reporting::now;

pub const SECRET_PREFIX: &str = "ryvr_embed_";

static PUBLIC_ID: LazyLock<Regex> = LazyLock::new(|| Regex::new("^ek_[a-z0-9]{20}$").expect("constant key id pattern"));

/// The limits of a key are ceilings: a token can only narrow them.
#[derive(Clone)]
pub struct Limits {
    pub name: String,
    pub origins: Vec<String>,
    /// Without a list, the key covers every site.
    pub site_ids: Option<Vec<String>>,
    pub widgets: Vec<String>,
    pub max_ttl: i64,
}

/// A key signs tokens.
#[derive(Clone)]
pub struct Key {
    pub id: String,
    pub public_id: String,
    pub limits: Limits,
    pub last_four: String,
    pub creator: String,
    pub created_at: i64,
    pub last_used_at: Option<i64>,
    sealed: String,
}

impl Key {
    pub fn secret(&self) -> Result<String> {
        Ok(crypt::decrypt_string(&self.sealed)?)
    }
}

impl db::FromRow for Key {
    fn from_row(row: &db::AnyRow) -> Result<Self> {
        let list = |text: String| serde_json::from_str::<Vec<String>>(&text);
        Ok(Self {
            id: row.try_get::<i64>("id")?.to_string(),
            public_id: row.try_get("public_id")?,
            limits: Limits {
                name: row.try_get("name")?,
                origins: list(row.try_get("origins")?)?,
                site_ids: row.try_get::<Option<String>>("site_ids")?.map(list).transpose()?,
                widgets: list(row.try_get("widgets")?)?,
                max_ttl: row.try_get("max_ttl")?,
            },
            last_four: row.try_get("last_four")?,
            creator: row.try_get("creator")?,
            created_at: row.try_get("created_at")?,
            last_used_at: row.try_get("last_used_at")?,
            sealed: row.try_get("secret")?,
        })
    }
}

pub fn is_public_id(id: &str) -> bool {
    PUBLIC_ID.is_match(id)
}

pub async fn keys() -> Result<Vec<Key>> {
    db::query!("SELECT * FROM embed_keys ORDER BY id DESC")
        .select_as()
        .await
}

pub async fn key(id: &str) -> Result<Option<Key>> {
    db::query!("SELECT * FROM embed_keys WHERE id = {id}")
        .select_one_as()
        .await
}

pub async fn by_public_id(id: &str) -> Result<Option<Key>> {
    if !is_public_id(id) {
        return Ok(None);
    }
    db::query!("SELECT * FROM embed_keys WHERE public_id = {id}")
        .select_one_as()
        .await
}

/// What its maker gets to see of a new key, once.
pub struct NewKey {
    pub public_id: String,
    pub secret: String,
}

/// The secret is sealed, because signatures are computed with it again.
pub async fn add(limits: &Limits, creator: &str) -> Result<NewKey> {
    const ALPHABET: &[u8] = b"abcdefghijklmnopqrstuvwxyz0123456789";
    let secret = format!("{SECRET_PREFIX}{}", URL_SAFE_NO_PAD.encode(rand::random::<[u8; 32]>()));
    let mut public_id = String::from("ek_");
    {
        let mut rng = rand::rng();
        public_id.extend((0..20).map(|_| char::from(ALPHABET[rng.random_range(0..ALPHABET.len())])));
    }
    let sealed = crypt::encrypt_string(&secret)?;
    let last_four = &secret[secret.len() - 4..];
    let (origins, sites, widgets) = lists(limits)?;
    let at = now().timestamp();
    db::query!(
        "INSERT INTO embed_keys (public_id, name, secret, last_four, origins, site_ids, widgets, max_ttl, creator, created_at)
        VALUES ({public_id}, {limits.name}, {sealed}, {last_four}, {origins}, {sites}, {widgets}, {limits.max_ttl}, {creator}, {at})"
    )
    .insert()
    .await?;
    Ok(NewKey { public_id, secret })
}

fn lists(limits: &Limits) -> Result<(String, Option<String>, String)> {
    Ok((
        serde_json::to_string(&limits.origins)?,
        limits.site_ids.as_ref().map(serde_json::to_string).transpose()?,
        serde_json::to_string(&limits.widgets)?,
    ))
}

pub async fn update(id: &str, limits: &Limits) -> Result<()> {
    let (origins, sites, widgets) = lists(limits)?;
    let changed = db::query!(
        "UPDATE embed_keys SET name = {limits.name}, origins = {origins}, site_ids = {sites}, widgets = {widgets},
        max_ttl = {limits.max_ttl} WHERE id = {id}"
    )
    .update()
    .await?;
    laravel::abort_if(changed == 0, 404)
}

/// Notes that a key was used, at most once a minute.
pub async fn touch(key: &Key) -> Result<()> {
    let now = now().timestamp();
    if key.last_used_at.is_some_and(|at| now.saturating_sub(at) < 60) {
        return Ok(());
    }
    db::query!("UPDATE embed_keys SET last_used_at = {now} WHERE id = {key.id}")
        .update()
        .await?;
    Ok(())
}

pub async fn delete(id: &str) -> Result<()> {
    let count = db::query!("DELETE FROM embed_keys WHERE id = {id}").delete().await?;
    laravel::abort_if(count == 0, 404)
}

fn digest(jti: &str) -> String {
    hex::encode(Sha256::digest(jti))
}

pub async fn revoke(jti: &str, until: i64) -> Result<()> {
    let jti = digest(jti);
    db::query!("INSERT OR REPLACE INTO revoked_tokens (jti, expires_at) VALUES ({jti}, {until})")
        .insert()
        .await?;
    Ok(())
}

pub async fn revoked(jti: &str) -> Result<bool> {
    let jti = digest(jti);
    Ok(
        db::query!("SELECT EXISTS (SELECT 1 FROM revoked_tokens WHERE jti = {jti})")
            .scalar()
            .await?
            .unwrap_or(true),
    )
}

/// Forgets revocations of tokens that have expired anyway.
pub async fn purge(now: DateTime<Utc>) -> Result<()> {
    let now = now.timestamp();
    db::query!("DELETE FROM revoked_tokens WHERE expires_at <= {now}")
        .delete()
        .await?;
    Ok(())
}
