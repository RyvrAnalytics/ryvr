use chrono::{DateTime, Days, Utc};
use hmac::{Hmac, Mac};
use laravel::{OrAbort, Result, db};
use serde::Serialize;
use sha2::{Digest, Sha256};
use uuid::Uuid;

use super::source::Source;
use crate::config::Ryvr;
use crate::domains::legacy;
use crate::domains::sites::Site;

pub const QUEUE_LENGTH: &str = "SELECT ifnull((SELECT max(id) FROM queue) - (SELECT min(id) FROM queue) + 1, 0)";

pub async fn queue_length() -> Result<i64> {
    db::default_connection()?
        .query(QUEUE_LENGTH)
        .scalar()
        .await?
        .or_abort(500)
}

pub async fn holds(site_id: &str) -> Result<bool> {
    db::query!("SELECT EXISTS(SELECT 1 FROM queue WHERE instr(data, {site_id}))")
        .scalar()
        .await?
        .or_abort(500)
}

pub async fn forget(site_id: &str) -> Result<()> {
    db::transaction(async |tx| {
        db::query!(tx, "DELETE FROM rejected_events WHERE instr(data, {site_id})")
            .delete()
            .await?;
        db::query!(tx, "DELETE FROM visits WHERE site_id = {site_id}")
            .delete()
            .await?;
        Ok(())
    })
    .await
}

#[derive(Debug, Serialize)]
pub struct SecretKey {
    pub id: String,
    pub last_four: String,
}

pub async fn secret_keys(site_id: &str) -> Result<Vec<SecretKey>> {
    db::query!(
        "SELECT CAST(id AS TEXT) AS id, last_four FROM secret_keys WHERE site_id = {site_id} ORDER BY secret_keys.id"
    )
    .select()
    .await?
    .iter()
    .map(|r| {
        Ok(SecretKey {
            id: r.try_get("id")?,
            last_four: r.try_get("last_four")?,
        })
    })
    .collect()
}

fn secret_digest(key: &str) -> Result<String> {
    let config = laravel::config();
    let pepper = config
        .section::<Ryvr>()
        .ingest_key_pepper
        .as_deref()
        .unwrap_or_default();
    if pepper.is_empty() {
        return Ok(hex::encode(Sha256::digest(key)));
    }
    let mut mac = Hmac::<Sha256>::new_from_slice(pepper.as_bytes())?;
    mac.update(key.as_bytes());
    Ok(hex::encode(mac.finalize().into_bytes()))
}

pub async fn add_secret_key(site_id: &str, replace: &str) -> Result<String> {
    let token = format!("ryvr_sk_{}", hex::encode(rand::random::<[u8; 20]>()));
    let hash = secret_digest(&token)?;
    let last = &token[token.len() - 4..];
    db::transaction(async |tx| {
        if !replace.is_empty() {
            let removed = db::query!(
                tx,
                "DELETE FROM secret_keys WHERE site_id = {site_id} AND id = {replace}"
            )
            .delete()
            .await?;
            laravel::abort_if(removed == 0, 404)?;
        }
        db::query!(
            tx,
            "INSERT INTO secret_keys(site_id,token_hash,last_four) VALUES ({site_id},{hash},{last})"
        )
        .insert()
        .await?;
        Ok(())
    })
    .await?;
    Ok(token)
}

pub async fn delete_secret_key(site_id: &str, id: &str) -> Result<()> {
    let n = db::query!("DELETE FROM secret_keys WHERE site_id = {site_id} AND id = {id}")
        .delete()
        .await?;
    laravel::abort_if(n == 0, 404)
}

fn site(row: db::AnyRow) -> Result<Site> {
    Ok(Site {
        id: row.try_get("id")?,
        domain: row.try_get("domain")?,
        hash_routing: row.try_get("hash_routing")?,
        allowed_hostnames: serde_json::from_str(&row.try_get::<String>("allowed_hostnames")?)?,
        ..Site::default()
    })
}

pub(super) async fn site_by_key(key: &str) -> Result<Option<Site>> {
    db::query!(
        "SELECT id, domain, allowed_hostnames, hash_routing FROM sites WHERE ingest_key = {key} AND archived_at IS NULL"
    )
    .select_one()
    .await?
    .map(site)
    .transpose()
}

pub(super) async fn site_for_secret(key: &str) -> Result<Option<Site>> {
    let current = secret_digest(key)?;
    let plain = hex::encode(Sha256::digest(key));
    let moved = legacy::digest(key).await?.unwrap_or_else(|| plain.clone());
    db::query!(
        "SELECT s.id, domain, allowed_hostnames, hash_routing FROM sites s JOIN secret_keys k ON k.site_id = s.id
                WHERE token_hash IN ({current}, {plain}, {moved}) AND archived_at IS NULL LIMIT 1"
    )
    .select_one()
    .await?
    .map(site)
    .transpose()
}

pub(super) async fn organization() -> Result<String> {
    let id = Uuid::new_v4().to_string();
    db::query!("INSERT OR IGNORE INTO settings(name,value) VALUES ('organization_id',{id})")
        .insert()
        .await?;
    db::query!("SELECT value FROM settings WHERE name='organization_id'")
        .scalar()
        .await?
        .or_abort(500)
}

pub(super) async fn salt(day: &str) -> Result<String> {
    let random = hex::encode(rand::random::<[u8; 32]>());
    db::query!("INSERT OR IGNORE INTO daily_salts(day,salt) VALUES ({day},{random})")
        .insert()
        .await?;
    db::query!("SELECT salt FROM daily_salts WHERE day={day}")
        .scalar()
        .await?
        .or_abort(500)
}

pub(super) async fn session(
    tx: &mut db::AnyTransaction<'_>,
    site: &str,
    visitor: &str,
    source: &Source,
    now: i64,
    expires: i64,
) -> Result<(u64, Source)> {
    let id = rand::random_range(1..(1_u64 << 60)).to_string();
    let source = serde_json::to_string(source)?;
    let row = db::query!(tx, "INSERT INTO visits(site_id,visitor_id,session_id,source,expires_at) VALUES ({site},{visitor},{id},{source},{expires})
        ON CONFLICT(site_id,visitor_id) DO UPDATE SET
        session_id = CASE WHEN expires_at > {now} THEN session_id ELSE excluded.session_id END,
        source = CASE WHEN expires_at > {now} THEN source ELSE excluded.source END, expires_at=excluded.expires_at
        RETURNING session_id,source").insert_returning().await?.or_abort(500)?;
    Ok((
        row.try_get::<String>("session_id")?.parse()?,
        serde_json::from_str(&row.try_get::<String>("source")?)?,
    ))
}

pub(super) async fn purge(now: DateTime<Utc>) -> Result<()> {
    let yesterday = now
        .date_naive()
        .checked_sub_days(Days::new(1))
        .or_abort(500)?
        .to_string();
    let cutoff = now.timestamp() - 30 * 86400;
    let now = now.timestamp();
    db::transaction(async |tx| {
        db::query!(tx, "DELETE FROM daily_salts WHERE day < {yesterday}")
            .delete()
            .await?;
        db::query!(tx, "DELETE FROM visits WHERE expires_at <= {now}")
            .delete()
            .await?;
        db::query!(tx, "DELETE FROM seen_events WHERE expires_at <= {now}")
            .delete()
            .await?;
        db::query!(tx, "DELETE FROM rejected_events WHERE created_at <= {cutoff}")
            .delete()
            .await?;
        Ok(())
    })
    .await
}
