//! Reading one organization from the PostgreSQL database of ryvr-php. It only reads, in one
//! read-only snapshot, so nothing changes half way.

use laravel::crypt::{Cipher, DecryptError, Encrypter};
use laravel::db::{self, AnyConnection, AnyTransaction};
use serde_json::Value;

use super::{Account, ApiKey, EmbedKey, Goal, Moved, Salt, SecretKey, Site, list, now, role, seal, strings};
use crate::domains::embedding::store::is_public_id;
use crate::domains::legacy;

/// The days in the longest period a widget can show here.
const LONGEST_PERIOD: i64 = 366;
/// The requests a minute every embed key may make here.
const EMBED_RATE: i64 = 600;

/// Reads the organization named by its slug, or the only one.
pub async fn read(old: &AnyConnection, app_key: &str, slug: Option<&str>) -> laravel::Result<Moved> {
    let key = Encrypter::new(app_key, Cipher::Aes256Cbc)
        .map_err(|_| laravel::Error::msg("The app key must be ryvr-php's APP_KEY: base64: and 32 bytes."))?;
    let mut moved = old
        .transaction(async |tx| {
            db::query!(tx, "SET TRANSACTION ISOLATION LEVEL REPEATABLE READ, READ ONLY")
                .statement()
                .await?;
            let mut moved = Moved::default();
            let org = organization(tx, &mut moved, slug).await?;
            members(tx, &mut moved, &key, &org).await?;
            sites(tx, &mut moved, &org).await?;
            goals(tx, &mut moved, &org).await?;
            rules(tx, &mut moved, &org).await?;
            api_keys(tx, &mut moved, &org).await?;
            secret_keys(tx, &mut moved, &org).await?;
            embed_keys(tx, &mut moved, &key, &org).await?;
            salts(tx, &mut moved).await?;
            Ok(moved)
        })
        .await?;
    // Old keys were stored with the app key mixed in.
    moved.setting(legacy::SETTING, seal(app_key)?);
    Ok(moved)
}

#[derive(db::FromRow)]
struct Organization {
    id: String,
    slug: String,
    name: String,
    timezone: String,
    mcp: bool,
}

async fn organization(tx: &mut AnyTransaction<'_>, moved: &mut Moved, slug: Option<&str>) -> laravel::Result<String> {
    let all: Vec<Organization> = db::query!(
        tx,
        "SELECT id::text AS id, slug, coalesce(name, '') AS name, coalesce(timezone, 'UTC') AS timezone,
        coalesce(mcp_enabled, true) AS mcp FROM organizations ORDER BY slug"
    )
    .select_as()
    .await?;
    let chosen = match slug {
        Some(slug) => all.iter().find(|org| org.slug == slug),
        None if all.len() == 1 => all.first(),
        None => None,
    };
    let Some(org) = chosen else {
        let slugs: Vec<&str> = all.iter().map(|org| org.slug.as_str()).collect();
        return Err(laravel::Error::msg(format!(
            "Name the organization to import: {}.",
            slugs.join(", ")
        )));
    };
    moved.say(format!("Organization: {}", org.name));
    // Events carry the organization's id, so it stays the same.
    moved.setting("organization_id", org.id.clone());
    moved.setting("name", org.name.clone());
    moved.setting("timezone", org.timezone.clone());
    moved.setting("mcp", if org.mcp { "on" } else { "off" });
    Ok(org.id.clone())
}

#[derive(db::FromRow)]
struct Member {
    id: i64,
    name: String,
    email: String,
    password: String,
    role: String,
    access: String,
    secret: Option<String>,
    codes: Option<String>,
    confirmed: bool,
}

async fn members(tx: &mut AnyTransaction<'_>, moved: &mut Moved, key: &Encrypter, org: &str) -> laravel::Result<()> {
    let members: Vec<Member> = db::query!(
        tx,
        "SELECT CAST(u.id AS bigint) AS id, coalesce(u.name, '') AS name, u.email, coalesce(u.password, '') AS password,
        o.role, coalesce(o.project_access, 'all') AS access, u.two_factor_secret AS secret,
        u.two_factor_recovery_codes AS codes, u.two_factor_confirmed_at IS NOT NULL AS confirmed
        FROM organization_user o JOIN users u ON u.id = o.user_id WHERE o.organization_id::text = {org} ORDER BY u.id"
    )
    .select_as()
    .await?;
    for member in members {
        // Here everyone sees every site, so someone with limited access must not come along.
        if member.access != "all" {
            moved.say(format!(
                "Left out {}: they could only see some sites, and this version has no such limit",
                member.email
            ));
            continue;
        }
        let Some(role) = role(&member.role) else {
            moved.say(format!(
                "Left out {}: the role {} does not exist here",
                member.email, member.role
            ));
            continue;
        };
        let mut account = Account {
            id: member.id,
            name: member.name,
            email: member.email.trim().to_lowercase(),
            password: member.password,
            role,
            totp_secret: String::new(),
            recovery_codes: String::new(),
            totp_confirmed: false,
            totp_last: 0,
            created_at: now(),
        };
        // A second factor that was never confirmed was never in use.
        if let (true, Some(secret)) = (member.confirmed, &member.secret) {
            let secret = decrypt(key, secret)
                .map_err(|error| laravel::Error::msg(format!("The two-factor secret of {}: {error}", account.email)))?;
            account.totp_secret = seal(&secret)?;
            account.totp_confirmed = true;
            if let Some(codes) = &member.codes {
                let codes = decrypt(key, codes)
                    .and_then(|plain| serde_json::from_str::<Vec<String>>(&plain).map_err(|_| "it is not a list"))
                    .map_err(|error| {
                        laravel::Error::msg(format!("The recovery codes of {}: {error}", account.email))
                    })?;
                account.recovery_codes = seal(&serde_json::to_string(&codes)?)?;
            }
        }
        moved.users.push(account);
    }
    moved.check_owner()?;
    let n = moved.users.len();
    moved.say(format!("Members: {n} (passkeys have to be added again)"));
    Ok(())
}

#[derive(db::FromRow)]
struct OldSite {
    id: String,
    name: String,
    domain: String,
    hosts: Option<String>,
    timezone: String,
    environment: String,
    ingest_key: String,
    settings: Option<String>,
    created_at: Option<i64>,
    archived_at: Option<i64>,
}

async fn sites(tx: &mut AnyTransaction<'_>, moved: &mut Moved, org: &str) -> laravel::Result<()> {
    // Laravel writes times in UTC without saying so; extract reads them as such.
    let sites: Vec<OldSite> = db::query!(
        tx,
        "SELECT id::text AS id, name, domain, allowed_hostnames::text AS hosts, coalesce(timezone, 'UTC') AS timezone,
        coalesce(environment, 'production') AS environment, ingest_key, settings::text AS settings,
        CAST(floor(extract(epoch FROM created_at)) AS bigint) AS created_at,
        CAST(floor(extract(epoch FROM archived_at)) AS bigint) AS archived_at
        FROM projects WHERE organization_id::text = {org} ORDER BY created_at, id"
    )
    .select_as()
    .await?;
    for site in sites {
        let settings: Value = match site.settings.as_deref() {
            Some(text) => serde_json::from_str(text)?,
            None => Value::Null,
        };
        moved.sites.push(Site {
            id: site.id,
            name: site.name,
            domain: site.domain,
            ingest_key: site.ingest_key,
            allowed_hostnames: list(site.hosts.as_deref().filter(|hosts| *hosts != "null"))?
                .unwrap_or_else(|| "[]".into()),
            hash_routing: settings.get("hash_routing").and_then(Value::as_bool).unwrap_or(false),
            timezone: site.timezone,
            environment: site.environment,
            created_at: site.created_at.unwrap_or_else(now),
            archived_at: site.archived_at,
        });
    }
    let n = moved.sites.len();
    moved.count("Sites", n);
    Ok(())
}

async fn goals(tx: &mut AnyTransaction<'_>, moved: &mut Moved, org: &str) -> laravel::Result<()> {
    let goals: Vec<(String, String, String, String)> = db::query!(
        tx,
        "SELECT project_id::text, name, type, value FROM goals WHERE organization_id::text = {org} ORDER BY created_at"
    )
    .select_as()
    .await?;
    for (site_id, name, kind, value) in goals {
        moved.goals.push(Goal {
            site_id,
            name,
            kind,
            value,
        });
    }
    let n = moved.goals.len();
    moved.count("Goals", n);
    Ok(())
}

#[derive(db::FromRow)]
struct OldRule {
    site_id: Option<String>,
    field: String,
    operator: String,
    value: String,
    note: String,
    enabled: bool,
}

async fn rules(tx: &mut AnyTransaction<'_>, moved: &mut Moved, org: &str) -> laravel::Result<()> {
    let rules: Vec<OldRule> = db::query!(
        tx,
        "SELECT project_id::text AS site_id, field, operator, value, coalesce(note, '') AS note,
        coalesce(enabled, true) AS enabled FROM exclusion_rules WHERE organization_id::text = {org} ORDER BY created_at"
    )
    .select_as()
    .await?;
    for rule in rules {
        moved.rule(
            rule.site_id,
            rule.field,
            rule.operator,
            rule.value,
            rule.note,
            rule.enabled,
        );
    }
    let n = moved.rules.len();
    moved.count("Exclusion rules", n);
    Ok(())
}

#[derive(db::FromRow)]
struct OldApiKey {
    user_id: Option<i64>,
    name: String,
    kind: String,
    token_hash: String,
    last_four: String,
    scopes: String,
    site_ids: Option<String>,
    created_at: Option<i64>,
    last_used_at: Option<i64>,
    expires_at: Option<i64>,
}

async fn api_keys(tx: &mut AnyTransaction<'_>, moved: &mut Moved, org: &str) -> laravel::Result<()> {
    let keys: Vec<OldApiKey> = db::query!(
        tx,
        "SELECT CAST(user_id AS bigint) AS user_id, name, type AS kind, token_hash, last_four, scopes::text AS scopes,
        project_ids::text AS site_ids,
        CAST(floor(extract(epoch FROM created_at)) AS bigint) AS created_at,
        CAST(floor(extract(epoch FROM last_used_at)) AS bigint) AS last_used_at,
        CAST(floor(extract(epoch FROM expires_at)) AS bigint) AS expires_at
        FROM api_keys WHERE organization_id::text = {org} AND revoked_at IS NULL ORDER BY created_at"
    )
    .select_as()
    .await?;
    for key in keys {
        // A personal key comes along only with its owner.
        let owner = match key.kind.as_str() {
            "pat" => match key.user_id.filter(|id| moved.has_user(*id)) {
                Some(id) => Some(id),
                None => {
                    moved.say(format!("Left out the API key {:?}: its owner was not moved", key.name));
                    continue;
                }
            },
            _ => None,
        };
        let scopes = strings(&key.scopes)?;
        let key = ApiKey {
            user_id: owner,
            name: key.name,
            token_hash: key.token_hash,
            last_four: key.last_four,
            scopes: String::new(),
            site_ids: list(key.site_ids.as_deref().filter(|ids| *ids != "null"))?,
            created_at: key.created_at.unwrap_or_else(now),
            last_used_at: key.last_used_at,
            expires_at: key.expires_at,
        };
        moved.api_key(key, scopes)?;
    }
    let n = moved.api_keys.len();
    moved.count("API keys", n);
    Ok(())
}

async fn secret_keys(tx: &mut AnyTransaction<'_>, moved: &mut Moved, org: &str) -> laravel::Result<()> {
    let keys: Vec<(String, String, String)> = db::query!(
        tx,
        "SELECT k.project_id::text, k.token_hash, k.last_four FROM secret_ingest_keys k JOIN projects p ON p.id = k.project_id
        WHERE p.organization_id::text = {org} AND k.revoked_at IS NULL"
    )
    .select_as()
    .await?;
    for (site_id, token_hash, last_four) in keys {
        moved.secret_keys.push(SecretKey {
            site_id,
            token_hash,
            last_four,
        });
    }
    let n = moved.secret_keys.len();
    moved.count("Secret ingest keys", n);
    Ok(())
}

#[derive(db::FromRow)]
struct OldEmbedKey {
    public_id: String,
    name: String,
    secret: String,
    last_four: String,
    origins: String,
    site_ids: Option<String>,
    widgets: String,
    max_ttl: i64,
    days: i64,
    rate: i64,
    created_at: Option<i64>,
}

async fn embed_keys(tx: &mut AnyTransaction<'_>, moved: &mut Moved, key: &Encrypter, org: &str) -> laravel::Result<()> {
    let keys: Vec<OldEmbedKey> = db::query!(
        tx,
        "SELECT public_id, name, secret, last_four, allowed_origins::text AS origins, project_ids::text AS site_ids,
        widgets::text AS widgets, CAST(max_ttl_seconds AS bigint) AS max_ttl, CAST(max_period_days AS bigint) AS days,
        CAST(rate_limit_per_minute AS bigint) AS rate, CAST(floor(extract(epoch FROM created_at)) AS bigint) AS created_at
        FROM embed_keys WHERE organization_id::text = {org} AND revoked_at IS NULL ORDER BY created_at"
    )
    .select_as()
    .await?;
    for old in keys {
        // Embeds here may show every period, so a key limited to short ones must not come along.
        if old.days < LONGEST_PERIOD {
            moved.say(format!(
                "Left out the embed key {:?}: it could only show {} days, and this version has no such limit",
                old.name, old.days
            ));
            continue;
        }
        if !is_public_id(&old.public_id) {
            moved.say(format!(
                "Left out the embed key {:?}: its id does not fit this version",
                old.name
            ));
            continue;
        }
        if old.rate < EMBED_RATE {
            moved.say(format!(
                "The embed key {:?} was limited to {} requests a minute; here every key may make {EMBED_RATE}",
                old.name, old.rate
            ));
        }
        let secret = decrypt(key, &old.secret)
            .map_err(|error| laravel::Error::msg(format!("The embed key {:?}: {error}", old.name)))?;
        moved.embed_keys.push(EmbedKey {
            public_id: old.public_id,
            name: old.name,
            secret: seal(&secret)?,
            last_four: old.last_four,
            origins: list(Some(&old.origins))?.unwrap_or_default(),
            site_ids: list(old.site_ids.as_deref().filter(|ids| *ids != "null"))?,
            widgets: list(Some(&old.widgets))?.unwrap_or_default(),
            max_ttl: old.max_ttl,
            creator: String::new(),
            created_at: old.created_at.unwrap_or_else(now),
            last_used_at: None,
        });
    }
    let n = moved.embed_keys.len();
    moved.count("Embed keys", n);
    Ok(())
}

async fn salts(tx: &mut AnyTransaction<'_>, moved: &mut Moved) -> laravel::Result<()> {
    let salts: Vec<(String, String)> = db::query!(tx, "SELECT day::text, salt FROM daily_salts")
        .select_as()
        .await?;
    moved
        .salts
        .extend(salts.into_iter().map(|(day, salt)| Salt { day, salt }));
    Ok(())
}

/// Reads a value that Laravel's `encrypt()` wrote. The reason for a failure never holds the value.
pub fn decrypt(key: &Encrypter, payload: &str) -> Result<String, &'static str> {
    let plain = key.decrypt_string(payload).map_err(|error| match error {
        DecryptError::InvalidMac => "the app key does not match this data",
        DecryptError::InvalidPayload => "it is not an encrypted value",
        _ => "the encrypted value is damaged",
    })?;
    unserialize(&plain)
}

/// Unwraps a serialized PHP string. A value that is not one is returned as it is, as `encryptString`
/// writes them.
pub fn unserialize(value: &str) -> Result<String, &'static str> {
    let Some(rest) = value.strip_prefix("s:") else {
        return Ok(value.to_owned());
    };
    let damaged = "the encrypted value is not a string";
    let (size, rest) = rest.split_once(":\"").ok_or(damaged)?;
    let size: usize = size.parse().map_err(|_| damaged)?;
    let text = rest.strip_suffix("\";").ok_or(damaged)?;
    if text.len() != size {
        return Err(damaged);
    }
    Ok(text.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Values made with Laravel's Encrypter and this key.
    const KEY: &str = "base64:AAECAwQFBgcICQoLDA0ODxAREhMUFRYXGBkaGxwdHh8=";
    const VECTORS: [(&str, &str); 3] = [
        (
            "GEZDGNBVGY3TQOJQ",
            "eyJpdiI6Im1aUGY2NGRhWUVTRlh4c2owSFN0M0E9PSIsInZhbHVlIjoidHNnbWN1SFVPbHdrK2pQZURhUUlrSE1TVmlWNW9jR3U2Ty9iT1p3N1Joaz0iLCJtYWMiOiIwZjg4YzI0NjM3MjU1YjhiYjFlMTRlNGJmNGJhNjNiZTJlNzg1YWY0YTJlYWI0ZGVlMGZiODMyZTRlZTQzZmYwIiwidGFnIjoiIn0=",
        ),
        (
            r#"["one-two","three-four"]"#,
            "eyJpdiI6ImpYUmJPM3M2T041UzdXT2kzV24rQ2c9PSIsInZhbHVlIjoidGdrejNERW9Na3lHQzhBV2pCMVl6YzYvSGtQRU1ybk5RQ2ZlcXo4ckJsS2tkMTQrSmtlakZjeXJFVGVqWi9XOCIsIm1hYyI6IjFjNjY2NWQ0NWMwNzA3ZGFhNTFmZjgyMDk0Y2M1MjA1OGU1YzZiMjdjYTdjM2ZmYTUyMThkNDBjZmM5ZjQzOTIiLCJ0YWciOiIifQ==",
        ),
        (
            "ryvr_embed_plain",
            "eyJpdiI6InZ6VmVLeGRUTzNWVnJKSXRNRXh2dUE9PSIsInZhbHVlIjoiOURISnJNK3llaFQ2bHNPN0lqRHdMYmRwbGNUckx2eGhyNEUxcXBPOGZZcz0iLCJtYWMiOiI2YmJhM2Y1NjBjOTQ4MmYyNjhjMTYwNWU0YWEyMjBjZGIwNmIwZThlZjIxMTA0MjdhYzYzNWUwOTBmOWU5ZDhkIiwidGFnIjoiIn0=",
        ),
    ];

    fn encrypter(key: &str) -> Encrypter {
        Encrypter::new(key, Cipher::Aes256Cbc).unwrap()
    }

    #[test]
    fn values_that_laravel_encrypted_are_read() {
        let key = encrypter(KEY);
        for (plain, payload) in VECTORS {
            assert_eq!(decrypt(&key, payload), Ok(plain.to_owned()));
        }
        let wrong = encrypter("base64:AQECAwQFBgcICQoLDA0ODxAREhMUFRYXGBkaGxwdHh8=");
        for (_, payload) in VECTORS {
            assert_eq!(decrypt(&wrong, payload), Err("the app key does not match this data"));
        }
        for bad in ["", "x", "e30=", "eyJpdiI6IiIsInZhbHVlIjoiIiwibWFjIjoiIn0="] {
            assert!(decrypt(&key, bad).is_err(), "{bad}");
        }
        for bad in ["", "secret", "base64:AA=="] {
            assert!(Encrypter::new(bad, Cipher::Aes256Cbc).is_err(), "{bad}");
        }
    }

    #[test]
    fn php_strings_are_unwrapped() {
        assert_eq!(unserialize(r#"s:3:"abc";"#), Ok("abc".into()));
        assert_eq!(unserialize("plain"), Ok("plain".into()));
        assert_eq!(unserialize(r#"s:4:"a"b;";"#), Ok(r#"a"b;"#.into()));
        assert_eq!(unserialize("s:4:\"é\";"), Err("the encrypted value is not a string"));
        assert_eq!(unserialize("s:2:\"é\";"), Ok("é".into()));
        for bad in [r#"s:9:"abc";"#, "s:x:\"\";", "s:3:abc", "s:1:\"a\""] {
            assert!(unserialize(bad).is_err(), "{bad}");
        }
    }
}
