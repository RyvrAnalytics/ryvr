//! Moving an earlier install into an empty one. A reader fills a [`Moved`] from the old data,
//! with every secret sealed again with this install's key; [`write`] adds it all in one
//! transaction, and only while the install still has no account.

pub mod go;
pub mod php;

use laravel::time::Timestamp;
use laravel::{crypt, db};

use crate::domains::exclusions::Rule;
use crate::domains::identity::Role;
use crate::domains::identity::keys::SCOPES;

/// Everything that comes along, ready to be written.
#[derive(Default)]
pub struct Moved {
    settings: Vec<Setting>,
    users: Vec<Account>,
    sites: Vec<Site>,
    erasures: Vec<Erasure>,
    goals: Vec<Goal>,
    rules: Vec<ExclusionRule>,
    api_keys: Vec<ApiKey>,
    secret_keys: Vec<SecretKey>,
    embed_keys: Vec<EmbedKey>,
    revoked_tokens: Vec<Revoked>,
    salts: Vec<Salt>,
    invitations: Vec<Invitation>,
    /// What was moved, left out or changed, for the person who runs the import.
    pub report: Vec<String>,
}

struct Setting {
    name: String,
    value: String,
}

struct Account {
    id: i64,
    name: String,
    email: String,
    password: String,
    role: Role,
    /// Sealed, or empty.
    totp_secret: String,
    /// Sealed, or empty.
    recovery_codes: String,
    totp_confirmed: bool,
    /// The last time step used, so a code cannot be used again after the move.
    totp_last: i64,
    created_at: i64,
}

struct Site {
    id: String,
    name: String,
    domain: String,
    ingest_key: String,
    allowed_hostnames: String,
    hash_routing: bool,
    timezone: String,
    environment: String,
    created_at: i64,
    archived_at: Option<i64>,
}

struct Erasure {
    site_id: String,
    deleted_at: i64,
}

struct Goal {
    site_id: String,
    name: String,
    kind: String,
    value: String,
}

struct ExclusionRule {
    site_id: Option<String>,
    field: String,
    operator: String,
    value: String,
    note: String,
    enabled: bool,
}

struct ApiKey {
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

struct SecretKey {
    site_id: String,
    token_hash: String,
    last_four: String,
}

struct EmbedKey {
    public_id: String,
    name: String,
    /// Sealed.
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

struct Revoked {
    jti: String,
    expires_at: i64,
}

struct Salt {
    day: String,
    salt: String,
}

struct Invitation {
    email: String,
    role: Role,
    token_hash: String,
    inviter: String,
    inviter_id: i64,
    expires_at: i64,
}

impl Moved {
    fn say(&mut self, line: impl Into<String>) {
        self.report.push(line.into());
    }

    fn setting(&mut self, name: &str, value: impl Into<String>) {
        self.settings.push(Setting {
            name: name.to_owned(),
            value: value.into(),
        });
    }

    fn has_user(&self, id: i64) -> bool {
        self.users.iter().any(|user| user.id == id)
    }

    /// Someone must be able to manage the install afterwards.
    fn check_owner(&self) -> laravel::Result<()> {
        if self.users.iter().any(|user| user.role == Role::Owner) {
            return Ok(());
        }
        Err(laravel::Error::msg("No owner who can see every site would come along."))
    }

    /// A rule this version would refuse comes along paused, so it is not lost and changes nothing.
    fn rule(
        &mut self,
        site_id: Option<String>,
        field: String,
        operator: String,
        value: String,
        note: String,
        enabled: bool,
    ) {
        let mut rule = Rule {
            field,
            operator,
            value,
            note,
            enabled,
            ..Rule::default()
        };
        let original = rule.clone();
        let valid = rule.validate().is_ok();
        if !valid {
            rule = original;
            if rule.enabled {
                self.say(format!(
                    "Paused a rule on {}: {:?} is not valid in this version",
                    rule.field, rule.value
                ));
            }
        }
        self.rules.push(ExclusionRule {
            site_id,
            field: rule.field,
            operator: rule.operator,
            value: rule.value,
            note: rule.note,
            enabled: rule.enabled && valid,
        });
    }

    /// Only permissions this version knows; a key left with none is left out.
    fn api_key(&mut self, mut key: ApiKey, scopes: Vec<String>) -> laravel::Result<()> {
        let known: Vec<String> = scopes
            .into_iter()
            .filter(|scope| SCOPES.contains(&scope.as_str()))
            .collect();
        if known.is_empty() {
            self.say(format!(
                "Left out the API key {:?}: its permissions do not exist here",
                key.name
            ));
            return Ok(());
        }
        key.scopes = serde_json::to_string(&known)?;
        self.api_keys.push(key);
        Ok(())
    }

    fn count(&mut self, what: &str, n: usize) {
        self.say(format!("{what}: {n}"));
    }
}

fn role(name: &str) -> Option<Role> {
    Role::ALL.into_iter().find(|role| role.name() == name)
}

/// A JSON list of strings, written again the way this version writes it.
fn list(text: Option<&str>) -> laravel::Result<Option<String>> {
    let Some(text) = text else { return Ok(None) };
    let list: Vec<String> = serde_json::from_str(text)?;
    Ok(Some(serde_json::to_string(&list)?))
}

fn strings(text: &str) -> laravel::Result<Vec<String>> {
    Ok(serde_json::from_str(text)?)
}

/// Seals a secret with this install's key, as the domains that read it expect.
fn seal(plain: &str) -> laravel::Result<String> {
    if plain.is_empty() {
        return Ok(String::new());
    }
    crypt::encrypt_string(plain)
}

fn not_empty() -> laravel::Error {
    laravel::Error::msg("This install already has accounts. Import into an empty one.")
}

/// Refuses early, before the old data is read.
pub async fn ensure_empty() -> laravel::Result<()> {
    let used: Option<bool> = db::query!("SELECT EXISTS (SELECT 1 FROM users)").scalar().await?;
    if used == Some(false) { Ok(()) } else { Err(not_empty()) }
}

/// Adds everything, or nothing. The install is checked again inside the transaction, so nobody can
/// claim it between the reading and the writing.
pub async fn write(moved: &Moved) -> laravel::Result<()> {
    db::transaction(async |tx| {
        let used: Option<bool> = db::query!(tx, "SELECT EXISTS (SELECT 1 FROM users)").scalar().await?;
        if used != Some(false) {
            return Err(not_empty());
        }
        for Setting { name, value } in &moved.settings {
            db::query!(
                tx,
                "INSERT INTO settings (name, value) VALUES ({name}, {value}) ON CONFLICT(name) DO UPDATE SET value = excluded.value"
            )
            .insert()
            .await?;
        }
        for user in &moved.users {
            let at = Timestamp::from_second(user.created_at)?;
            db::query!(
                tx,
                "INSERT INTO users (id, name, email, role, password, created_at, updated_at, totp_secret, recovery_codes,
                totp_confirmed, totp_last) VALUES ({user.id}, {user.name}, {user.email}, {user.role}, {user.password}, {at}, {at},
                {user.totp_secret}, {user.recovery_codes}, {user.totp_confirmed}, {user.totp_last})"
            )
            .insert()
            .await?;
        }
        for site in &moved.sites {
            db::query!(
                tx,
                "INSERT INTO sites (id, name, domain, ingest_key, allowed_hostnames, hash_routing, timezone, environment,
                created_at, archived_at) VALUES ({site.id}, {site.name}, {site.domain}, {site.ingest_key}, {site.allowed_hostnames},
                {site.hash_routing}, {site.timezone}, {site.environment}, {site.created_at}, {site.archived_at})"
            )
            .insert()
            .await?;
        }
        for erasure in &moved.erasures {
            db::query!(
                tx,
                "INSERT OR REPLACE INTO erasures (site_id, deleted_at) VALUES ({erasure.site_id}, {erasure.deleted_at})"
            )
            .insert()
            .await?;
        }
        for goal in &moved.goals {
            db::query!(
                tx,
                "INSERT INTO goals (site_id, name, type, value) VALUES ({goal.site_id}, {goal.name}, {goal.kind}, {goal.value})"
            )
            .insert()
            .await?;
        }
        for rule in &moved.rules {
            db::query!(
                tx,
                "INSERT INTO exclusion_rules (site_id, field, operator, value, note, enabled)
                VALUES ({rule.site_id}, {rule.field}, {rule.operator}, {rule.value}, {rule.note}, {rule.enabled})"
            )
            .insert()
            .await?;
        }
        for key in &moved.api_keys {
            db::query!(
                tx,
                "INSERT INTO api_keys (user_id, name, token_hash, last_four, scopes, site_ids, created_at, last_used_at, expires_at)
                VALUES ({key.user_id}, {key.name}, {key.token_hash}, {key.last_four}, {key.scopes}, {key.site_ids},
                {key.created_at}, {key.last_used_at}, {key.expires_at})"
            )
            .insert()
            .await?;
        }
        for key in &moved.secret_keys {
            db::query!(
                tx,
                "INSERT INTO secret_keys (site_id, token_hash, last_four) VALUES ({key.site_id}, {key.token_hash}, {key.last_four})"
            )
            .insert()
            .await?;
        }
        for key in &moved.embed_keys {
            db::query!(
                tx,
                "INSERT INTO embed_keys (public_id, name, secret, last_four, origins, site_ids, widgets, max_ttl, creator,
                created_at, last_used_at) VALUES ({key.public_id}, {key.name}, {key.secret}, {key.last_four}, {key.origins},
                {key.site_ids}, {key.widgets}, {key.max_ttl}, {key.creator}, {key.created_at}, {key.last_used_at})"
            )
            .insert()
            .await?;
        }
        for token in &moved.revoked_tokens {
            db::query!(
                tx,
                "INSERT OR REPLACE INTO revoked_tokens (jti, expires_at) VALUES ({token.jti}, {token.expires_at})"
            )
            .insert()
            .await?;
        }
        // The old salts keep today's visitors from being counted twice.
        for Salt { day, salt } in &moved.salts {
            db::query!(tx, "INSERT OR REPLACE INTO daily_salts (day, salt) VALUES ({day}, {salt})")
                .insert()
                .await?;
        }
        for invitation in &moved.invitations {
            db::query!(
                tx,
                "INSERT INTO invitations (email, role, token_hash, inviter, inviter_id, expires_at)
                VALUES ({invitation.email}, {invitation.role}, {invitation.token_hash}, {invitation.inviter},
                {invitation.inviter_id}, {invitation.expires_at})"
            )
            .insert()
            .await?;
        }
        Ok(())
    })
    .await
}

fn now() -> i64 {
    laravel::now().timestamp().as_second()
}
