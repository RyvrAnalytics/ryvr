use chrono::{DateTime, Utc};
use laravel::{OrAbort, db};
use rand::Rng;
use uuid::Builder;

use super::{Site, host::INGEST_PREFIX};

impl db::FromRow for Site {
    fn from_row(row: &db::AnyRow) -> laravel::Result<Self> {
        let raw: Option<String> = row.try_get("allowed_hostnames")?;
        let hosts: Option<Vec<String>> = match raw.as_deref() {
            Some(text) if !text.is_empty() => serde_json::from_str(text)?,
            _ => None,
        };
        let archived: Option<i64> = row.try_get("archived_at")?;
        Ok(Self {
            id: row.try_get("id")?,
            name: row.try_get("name")?,
            domain: row.try_get("domain")?,
            ingest_key: row.try_get("ingest_key")?,
            allowed_hostnames: hosts.unwrap_or_default(),
            hash_routing: row.try_get::<i64>("hash_routing")? != 0,
            timezone: row.try_get("timezone")?,
            environment: row.try_get("environment")?,
            archived_at: archived
                .map(|at| {
                    DateTime::from_timestamp(at, 0)
                        .map(|dt| dt.fixed_offset())
                        .or_abort(500)
                })
                .transpose()?,
        })
    }
}

impl Site {
    pub fn zone(&self) -> chrono_tz::Tz {
        self.timezone.parse().unwrap_or(chrono_tz::UTC)
    }
}

fn new_ingest_key() -> String {
    const ALPHABET: &[u8] = b"abcdefghijklmnopqrstuvwxyz0123456789";
    let mut rng = rand::rng();
    let mut key = String::from(INGEST_PREFIX);
    key.extend((0..24).map(|_| char::from(ALPHABET[rng.random_range(0..ALPHABET.len())])));
    key
}

pub async fn add(name: &str, domain: &str, timezone: &str) -> laravel::Result<Site> {
    let now = Utc::now();
    let millis = now.timestamp_millis().try_into()?;
    let id = Builder::from_unix_timestamp_millis(millis, &rand::random())
        .into_uuid()
        .to_string();
    let key = new_ingest_key();
    let created_at = now.timestamp();
    db::query!("INSERT INTO sites (id, name, domain, ingest_key, timezone, created_at) VALUES ({id}, {name}, {domain}, {key}, {timezone}, {created_at})")
        .insert().await?;
    Ok(Site {
        id,
        name: name.into(),
        domain: domain.into(),
        ingest_key: key,
        timezone: timezone.into(),
        environment: "production".into(),
        ..Site::default()
    })
}

pub async fn active() -> laravel::Result<Vec<Site>> {
    db::query!("SELECT * FROM sites WHERE archived_at IS NULL ORDER BY name COLLATE NOCASE, id")
        .select_as()
        .await
}

pub async fn archived() -> laravel::Result<Vec<Site>> {
    db::query!("SELECT * FROM sites WHERE archived_at IS NOT NULL ORDER BY name COLLATE NOCASE, id")
        .select_as()
        .await
}

pub async fn find(id: &str) -> laravel::Result<Site> {
    db::query!("SELECT * FROM sites WHERE id = {id} AND archived_at IS NULL")
        .select_one_as()
        .await?
        .or_abort(404)
}

pub async fn by_key(key: &str) -> laravel::Result<Option<Site>> {
    db::query!("SELECT * FROM sites WHERE ingest_key = {key} AND archived_at IS NULL")
        .select_one_as()
        .await
}

pub async fn update(site: &Site) -> laravel::Result<()> {
    let changed = db::query!(
        "UPDATE sites SET name = {site.name}, domain = {site.domain}, allowed_hostnames = {site.allowed_hostnames},
        hash_routing = {site.hash_routing}, timezone = {site.timezone}, environment = {site.environment}
        WHERE id = {site.id} AND archived_at IS NULL"
    )
    .update()
    .await?;
    laravel::abort_if(changed == 0, 404)
}

pub async fn rotate_key(id: &str) -> laravel::Result<()> {
    let key = new_ingest_key();
    let changed = db::query!("UPDATE sites SET ingest_key = {key} WHERE id = {id} AND archived_at IS NULL")
        .update()
        .await?;
    laravel::abort_if(changed == 0, 404)
}

pub async fn archive(id: &str) -> laravel::Result<()> {
    let at = Utc::now().timestamp();
    let changed = db::query!("UPDATE sites SET archived_at = {at} WHERE id = {id} AND archived_at IS NULL")
        .update()
        .await?;
    laravel::abort_if(changed == 0, 404)
}

pub async fn restore(id: &str) -> laravel::Result<()> {
    let changed = db::query!("UPDATE sites SET archived_at = NULL WHERE id = {id}")
        .update()
        .await?;
    laravel::abort_if(changed == 0, 404)
}

pub async fn delete(id: &str) -> laravel::Result<()> {
    db::transaction(async |tx| {
        let changed = db::query!(tx, "DELETE FROM sites WHERE id = {id} AND archived_at IS NULL")
            .delete()
            .await?;
        laravel::abort_if(changed == 0, 404)?;
        let at = Utc::now().timestamp();
        db::query!(
            tx,
            "INSERT OR REPLACE INTO erasures (site_id, deleted_at) VALUES ({id}, {at})"
        )
        .insert()
        .await?;
        Ok(())
    })
    .await
}

/// Keep the marker until queued hits drain and cleanup succeeds. A failed site does not hold up the others.
pub async fn erase(
    now: DateTime<Utc>,
    holds: impl AsyncFn(&str) -> laravel::Result<bool>,
    cleanup: impl AsyncFn(&str) -> laravel::Result<()>,
) -> laravel::Result<()> {
    let cutoff = now.timestamp() - 300;
    let due = db::query!("SELECT site_id FROM erasures WHERE deleted_at <= {cutoff} ORDER BY site_id")
        .select_as::<String>()
        .await?;
    let mut first_error = None;
    for id in due {
        let result = async {
            if !holds(&id).await? {
                cleanup(&id).await?;
                db::query!("DELETE FROM erasures WHERE site_id = {id} AND deleted_at <= {cutoff}")
                    .delete()
                    .await?;
            }
            Ok(())
        }
        .await;
        if let Err(err) = result {
            first_error.get_or_insert(err);
        }
    }
    first_error.map_or(Ok(()), Err)
}
