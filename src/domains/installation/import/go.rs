//! Reading the data file of the Go version, with the key file beside it that sealed its secrets.
//! The file is opened as immutable, so nothing is ever written to it or beside it.

use std::collections::HashMap;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use laravel::crypt::{Cipher, Encrypter};
use laravel::db::{self, AnyConnection, AnyTransaction};
use serde_json::json;

use super::{
    Account, ApiKey, EmbedKey, Erasure, Goal, Invitation, Moved, Revoked, Salt, SecretKey, Site, list, now, role, seal,
    strings,
};
use crate::domains::embedding::store::is_public_id;
use crate::domains::legacy;

/// The schema of the last Go version, by domain.
const VERSIONS: [(&str, i64); 5] = [
    ("identity", 3),
    ("sites", 2),
    ("exclusions", 1),
    ("embedding", 1),
    ("ingestion", 2),
];
const NONCE: usize = 12;
const TAG: usize = 16;

/// The key that sealed the Go version's secrets.
pub struct Key(Encrypter);

impl Key {
    pub fn new(bytes: &[u8]) -> laravel::Result<Self> {
        if bytes.len() != 32 {
            return Err(laravel::Error::msg("The key file must hold 32 bytes."));
        }
        let key = format!("base64:{}", STANDARD.encode(bytes));
        Ok(Self(Encrypter::new(key, Cipher::Aes256Gcm)?))
    }

    /// The Go version sealed with AES-256-GCM, the nonce in front and the tag behind, in base64.
    /// That is the cipher Laravel's payload carries in separate fields.
    pub fn unseal(&self, sealed: &str) -> laravel::Result<String> {
        if sealed.is_empty() {
            return Ok(String::new());
        }
        let damaged = || laravel::Error::msg("A sealed value in the data file is damaged.");
        let raw = STANDARD.decode(sealed).map_err(|_| damaged())?;
        if raw.len() < NONCE + TAG {
            return Err(damaged());
        }
        let (nonce, rest) = raw.split_at(NONCE);
        let (value, tag) = rest.split_at(rest.len() - TAG);
        let payload = json!({
            "iv": STANDARD.encode(nonce), "value": STANDARD.encode(value), "mac": "", "tag": STANDARD.encode(tag),
        });
        self.0
            .decrypt_string(&STANDARD.encode(payload.to_string()))
            .map_err(|_| laravel::Error::msg("The key file does not belong to this data file."))
    }
}

/// Reads the whole install. It is refused while hits are still queued: they must reach the event
/// store first, or they would be lost.
pub async fn read(old: &AnyConnection, key: &Key) -> laravel::Result<Moved> {
    // One transaction, so everything is read from the same state.
    old.transaction(async |tx| {
        check_version(tx).await?;
        let queued: i64 = db::query!(tx, "SELECT count(*) FROM queue")
            .scalar()
            .await?
            .unwrap_or(0);
        if queued > 0 {
            return Err(laravel::Error::msg(format!(
                "The old queue still holds {queued} entries. Start the Go version until they are written to \
                ClickHouse, stop it, and try again."
            )));
        }
        let mut moved = Moved::default();
        settings(tx, &mut moved, key).await?;
        users(tx, &mut moved, key).await?;
        passkeys(tx, &mut moved).await?;
        sites(tx, &mut moved).await?;
        goals(tx, &mut moved).await?;
        rules(tx, &mut moved).await?;
        api_keys(tx, &mut moved).await?;
        secret_keys(tx, &mut moved).await?;
        embed_keys(tx, &mut moved, key).await?;
        salts(tx, &mut moved).await?;
        invitations(tx, &mut moved).await?;
        Ok(moved)
    })
    .await
}

async fn check_version(tx: &mut AnyTransaction<'_>) -> laravel::Result<()> {
    let wrong = || {
        laravel::Error::msg(
            "This is not a data file of the last Go version. Upgrade the Go install to the go-final tag first.",
        )
    };
    let found: HashMap<String, i64> = db::query!(tx, "SELECT domain, version FROM schema_versions")
        .select_as::<(String, i64)>()
        .await
        .map_err(|_| wrong())?
        .into_iter()
        .collect();
    if VERSIONS
        .iter()
        .any(|(domain, version)| found.get(*domain) != Some(version))
    {
        return Err(wrong());
    }
    Ok(())
}

async fn settings(tx: &mut AnyTransaction<'_>, moved: &mut Moved, key: &Key) -> laravel::Result<()> {
    let meta: Vec<(String, String)> = db::query!(
        tx,
        "SELECT key, value FROM meta WHERE key IN ('organization_id', 'setting.name', 'setting.timezone', 'setting.mcp',
        'setting.legacy_tokens') ORDER BY key"
    )
    .select_as()
    .await?;
    for (name, value) in meta {
        match name.as_str() {
            // Events carry the organization's id, so it stays the same.
            "organization_id" => moved.setting("organization_id", value),
            "setting.name" => moved.setting("name", value),
            "setting.timezone" => moved.setting("timezone", value),
            "setting.mcp" => moved.setting("mcp", if value == "off" { "off" } else { "on" }),
            // The Go install came from ryvr-php itself, and its old keys keep working.
            "setting.legacy_tokens" => {
                let plain = key.unseal(&value)?;
                if !plain.is_empty() {
                    moved.setting(legacy::SETTING, seal(&plain)?);
                }
            }
            _ => {}
        }
    }
    Ok(())
}

#[derive(db::FromRow)]
struct OldUser {
    id: i64,
    name: String,
    email: String,
    password: String,
    role: String,
    totp_secret: String,
    totp_confirmed: i64,
    totp_last: i64,
    recovery_codes: String,
    created_at: i64,
}

async fn users(tx: &mut AnyTransaction<'_>, moved: &mut Moved, key: &Key) -> laravel::Result<()> {
    let users: Vec<OldUser> = db::query!(
        tx,
        "SELECT id, name, email, password, role, totp_secret, totp_confirmed, totp_last, recovery_codes, created_at
        FROM users ORDER BY id"
    )
    .select_as()
    .await?;
    for user in users {
        let Some(role) = role(&user.role) else {
            moved.say(format!(
                "Left out {}: the role {} does not exist here",
                user.email, user.role
            ));
            continue;
        };
        let codes = key.unseal(&user.recovery_codes)?;
        // Checked, so that a damaged list is noticed now rather than at sign-in.
        if !codes.is_empty() && strings(&codes).is_err() {
            return Err(laravel::Error::msg(format!(
                "The recovery codes of {} are damaged.",
                user.email
            )));
        }
        moved.users.push(Account {
            id: user.id,
            name: user.name,
            email: user.email.trim().to_lowercase(),
            password: user.password,
            role,
            totp_secret: seal(&key.unseal(&user.totp_secret)?)?,
            recovery_codes: seal(&codes)?,
            totp_confirmed: user.totp_confirmed != 0,
            totp_last: user.totp_last,
            created_at: user.created_at,
        });
    }
    moved.check_owner()?;
    let n = moved.users.len();
    moved.count("Members", n);
    Ok(())
}

/// The Go version named the account in a passkey by its number in decimal, which the passkey keeps.
/// This version reads that name as a UUID, so such a passkey cannot sign anyone in here.
async fn passkeys(tx: &mut AnyTransaction<'_>, moved: &mut Moved) -> laravel::Result<()> {
    let n: i64 = db::query!(tx, "SELECT count(*) FROM passkeys")
        .scalar()
        .await?
        .unwrap_or(0);
    if n > 0 {
        moved.say(format!(
            "Left out {n} passkeys: this version cannot read how they name their account. Add them again after signing in."
        ));
    }
    Ok(())
}

#[derive(db::FromRow)]
struct OldSite {
    id: String,
    name: String,
    domain: String,
    ingest_key: String,
    allowed_hostnames: String,
    hash_routing: i64,
    timezone: String,
    environment: String,
    created_at: i64,
    archived_at: Option<i64>,
}

async fn sites(tx: &mut AnyTransaction<'_>, moved: &mut Moved) -> laravel::Result<()> {
    let sites: Vec<OldSite> = db::query!(
        tx,
        "SELECT id, name, domain, ingest_key, allowed_hostnames, hash_routing, timezone, environment, created_at,
        archived_at FROM sites ORDER BY created_at, id"
    )
    .select_as()
    .await?;
    for site in sites {
        moved.sites.push(Site {
            id: site.id,
            name: site.name,
            domain: site.domain,
            ingest_key: site.ingest_key,
            allowed_hostnames: list(Some(&site.allowed_hostnames))?.unwrap_or_default(),
            hash_routing: site.hash_routing != 0,
            timezone: site.timezone,
            environment: site.environment,
            created_at: site.created_at,
            archived_at: site.archived_at,
        });
    }
    // Deleted sites whose events are not erased yet: this version finishes the work.
    let erasures: Vec<(String, i64)> = db::query!(tx, "SELECT site_id, deleted_at FROM erasures")
        .select_as()
        .await?;
    moved.erasures.extend(
        erasures
            .into_iter()
            .map(|(site_id, deleted_at)| Erasure { site_id, deleted_at }),
    );
    let n = moved.sites.len();
    moved.count("Sites", n);
    Ok(())
}

async fn goals(tx: &mut AnyTransaction<'_>, moved: &mut Moved) -> laravel::Result<()> {
    let goals: Vec<(String, String, String, String)> =
        db::query!(tx, "SELECT site_id, name, type, value FROM goals ORDER BY id")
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
    enabled: i64,
}

async fn rules(tx: &mut AnyTransaction<'_>, moved: &mut Moved) -> laravel::Result<()> {
    let rules: Vec<OldRule> = db::query!(
        tx,
        "SELECT site_id, field, operator, value, note, enabled FROM exclusion_rules ORDER BY id"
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
            rule.enabled != 0,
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
    token_hash: String,
    last_four: String,
    scopes: String,
    site_ids: Option<String>,
    created_at: i64,
    last_used_at: Option<i64>,
    expires_at: Option<i64>,
}

async fn api_keys(tx: &mut AnyTransaction<'_>, moved: &mut Moved) -> laravel::Result<()> {
    let keys: Vec<OldApiKey> = db::query!(
        tx,
        "SELECT user_id, name, token_hash, last_four, scopes, site_ids, created_at, last_used_at, expires_at
        FROM api_keys ORDER BY id"
    )
    .select_as()
    .await?;
    for key in keys {
        if key.user_id.is_some_and(|id| !moved.has_user(id)) {
            moved.say(format!("Left out the API key {:?}: its owner was not moved", key.name));
            continue;
        }
        let scopes = strings(&key.scopes)?;
        let key = ApiKey {
            user_id: key.user_id,
            name: key.name,
            token_hash: key.token_hash,
            last_four: key.last_four,
            scopes: String::new(),
            site_ids: list(key.site_ids.as_deref())?,
            created_at: key.created_at,
            last_used_at: key.last_used_at,
            expires_at: key.expires_at,
        };
        moved.api_key(key, scopes)?;
    }
    let n = moved.api_keys.len();
    moved.count("API keys", n);
    Ok(())
}

async fn secret_keys(tx: &mut AnyTransaction<'_>, moved: &mut Moved) -> laravel::Result<()> {
    let keys: Vec<(String, String, String)> =
        db::query!(tx, "SELECT site_id, token_hash, last_four FROM secret_keys ORDER BY id")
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
    creator: String,
    created_at: i64,
    last_used_at: Option<i64>,
}

async fn embed_keys(tx: &mut AnyTransaction<'_>, moved: &mut Moved, key: &Key) -> laravel::Result<()> {
    let keys: Vec<OldEmbedKey> = db::query!(
        tx,
        "SELECT public_id, name, secret, last_four, origins, site_ids, widgets, max_ttl, creator, created_at, last_used_at
        FROM embed_keys ORDER BY id"
    )
    .select_as()
    .await?;
    for old in keys {
        if !is_public_id(&old.public_id) {
            moved.say(format!(
                "Left out the embed key {:?}: its id does not fit this version",
                old.name
            ));
            continue;
        }
        moved.embed_keys.push(EmbedKey {
            public_id: old.public_id,
            name: old.name,
            secret: seal(&key.unseal(&old.secret)?)?,
            last_four: old.last_four,
            origins: list(Some(&old.origins))?.unwrap_or_default(),
            site_ids: list(old.site_ids.as_deref())?,
            widgets: list(Some(&old.widgets))?.unwrap_or_default(),
            max_ttl: old.max_ttl,
            creator: old.creator,
            created_at: old.created_at,
            last_used_at: old.last_used_at,
        });
    }
    // Tokens revoked there stay revoked until they expire.
    let now = now();
    let revoked: Vec<(String, i64)> = db::query!(
        tx,
        "SELECT jti, expires_at FROM revoked_tokens WHERE expires_at > {now}"
    )
    .select_as()
    .await?;
    moved
        .revoked_tokens
        .extend(revoked.into_iter().map(|(jti, expires_at)| Revoked { jti, expires_at }));
    let n = moved.embed_keys.len();
    moved.count("Embed keys", n);
    Ok(())
}

async fn salts(tx: &mut AnyTransaction<'_>, moved: &mut Moved) -> laravel::Result<()> {
    let salts: Vec<(String, String)> = db::query!(tx, "SELECT day, salt FROM daily_salts").select_as().await?;
    moved
        .salts
        .extend(salts.into_iter().map(|(day, salt)| Salt { day, salt }));
    Ok(())
}

#[derive(db::FromRow)]
struct OldInvitation {
    email: String,
    role: String,
    token_hash: String,
    inviter: String,
    inviter_id: Option<i64>,
    expires_at: i64,
}

async fn invitations(tx: &mut AnyTransaction<'_>, moved: &mut Moved) -> laravel::Result<()> {
    let now = now();
    let pending: Vec<OldInvitation> = db::query!(
        tx,
        "SELECT email, role, token_hash, inviter, inviter_id, expires_at FROM invitations WHERE expires_at > {now} ORDER BY id"
    )
    .select_as()
    .await?;
    for old in pending {
        let (Some(role), Some(inviter_id)) = (role(&old.role), old.inviter_id.filter(|id| moved.has_user(*id))) else {
            moved.say(format!(
                "Left out the invitation of {}: its role or its inviter did not come along",
                old.email
            ));
            continue;
        };
        moved.invitations.push(Invitation {
            email: old.email.trim().to_lowercase(),
            role,
            token_hash: old.token_hash,
            inviter: old.inviter,
            inviter_id,
            expires_at: old.expires_at,
        });
    }
    let n = moved.invitations.len();
    moved.count("Invitations", n);
    Ok(())
}
