//! Moving an install of ryvr-php or of the Go version into this one.

use std::path::{Path, PathBuf};

use app::domains::identity::{Role, User, invitations, keys, two_factor};
use app::domains::installation::{self, import};
use app::domains::{embedding, exclusions};
use hmac::{Hmac, Mac};
use laravel::config::database::ConnectionConfig;
use laravel::db::sqlx::AssertSqlSafe;
use laravel::db::{self, AnyConnection, DatabaseManager};
use laravel::testing::prelude::*;
use sha2::{Digest, Sha256};
use uuid::Uuid;

/// The APP_KEY of the old install, and the key the test values were encrypted with.
const PHP_KEY: &str = "base64:AAECAwQFBgcICQoLDA0ODxAREhMUFRYXGBkaGxwdHh8=";
const ORG: &str = "01900000-0000-7000-8000-000000000001";
const OTHER: &str = "01900000-0000-7000-8000-000000000002";
const CLASH: &str = "01900000-0000-7000-8000-000000000009";
const SITE: &str = "01900000-0000-7000-8000-000000000003";
const THEIRS: &str = "01900000-0000-7000-8000-000000000004";
const OLD_API_TOKEN: &str = "ryvr_org_0123456789abcdefghijABCDEFGHIJ0123456789";
const OLD_SECRET_KEY: &str = "ryvr_sk_0123456789abcdef0123456789abcdef01234567";
const LIVE_EMBED: &str = "ek_whole000000000000000";
const BRIEF_EMBED: &str = "ek_brief000000000000000";

/// Made with Laravel's `encrypt()` and the key above.
const PHP_SECRET: &str = "eyJpdiI6Im1aUGY2NGRhWUVTRlh4c2owSFN0M0E9PSIsInZhbHVlIjoidHNnbWN1SFVPbHdrK2pQZURhUUlrSE1TVmlWNW9jR3U2Ty9iT1p3N1Joaz0iLCJtYWMiOiIwZjg4YzI0NjM3MjU1YjhiYjFlMTRlNGJmNGJhNjNiZTJlNzg1YWY0YTJlYWI0ZGVlMGZiODMyZTRlZTQzZmYwIiwidGFnIjoiIn0=";
const PHP_CODES: &str = "eyJpdiI6ImpYUmJPM3M2T041UzdXT2kzV24rQ2c9PSIsInZhbHVlIjoidGdrejNERW9Na3lHQzhBV2pCMVl6YzYvSGtQRU1ybk5RQ2ZlcXo4ckJsS2tkMTQrSmtlakZjeXJFVGVqWi9XOCIsIm1hYyI6IjFjNjY2NWQ0NWMwNzA3ZGFhNTFmZjgyMDk0Y2M1MjA1OGU1YzZiMjdjYTdjM2ZmYTUyMThkNDBjZmM5ZjQzOTIiLCJ0YWciOiIifQ==";
const PHP_EMBED: &str = "eyJpdiI6InZ6VmVLeGRUTzNWVnJKSXRNRXh2dUE9PSIsInZhbHVlIjoiOURISnJNK3llaFQ2bHNPN0lqRHdMYmRwbGNUckx2eGhyNEUxcXBPOGZZcz0iLCJtYWMiOiI2YmJhM2Y1NjBjOTQ4MmYyNjhjMTYwNWU0YWEyMjBjZGIwNmIwZThlZjIxMTA0MjdhYzYzNWUwOTBmOWU5ZDhkIiwidGFnIjoiIn0=";

/// The tables of ryvr-php, as far as the import reads them.
const PHP_SCHEMA: &str = "
CREATE TABLE organizations (id uuid PRIMARY KEY, name varchar(255), slug varchar(255), timezone varchar(255), mcp_enabled boolean);
CREATE TABLE users (id bigserial PRIMARY KEY, name varchar(255), email varchar(255), password varchar(255), two_factor_secret text, two_factor_recovery_codes text, two_factor_confirmed_at timestamp);
CREATE TABLE organization_user (organization_id uuid, user_id bigint, role varchar(20), project_access varchar(20));
CREATE TABLE projects (id uuid PRIMARY KEY, organization_id uuid, name varchar(255), domain varchar(255), allowed_hostnames json, timezone varchar(255), environment varchar(20), ingest_key varchar(64), settings json, archived_at timestamp, created_at timestamp);
CREATE TABLE goals (organization_id uuid, project_id uuid, name varchar(255), type varchar(20), value varchar(500), created_at timestamp);
CREATE TABLE exclusion_rules (organization_id uuid, project_id uuid, field varchar(20), operator varchar(20), value varchar(500), note varchar(255), enabled boolean, created_at timestamp);
CREATE TABLE api_keys (organization_id uuid, user_id bigint, name varchar(255), type varchar(10), token_hash varchar(64), last_four varchar(4), scopes json, project_ids json, last_used_at timestamp, expires_at timestamp, revoked_at timestamp, created_at timestamp);
CREATE TABLE secret_ingest_keys (project_id uuid, token_hash varchar(64), last_four varchar(4), revoked_at timestamp);
CREATE TABLE embed_keys (organization_id uuid, public_id varchar(40), name varchar(255), secret text, last_four varchar(4), allowed_origins json, project_ids json, widgets json, max_ttl_seconds int, max_period_days int, rate_limit_per_minute int, revoked_at timestamp, created_at timestamp);
CREATE TABLE daily_salts (day date PRIMARY KEY, salt varchar(64));
";

/// The test's PostgreSQL, in a schema of its own.
fn postgres() -> Option<String> {
    let base = std::env::var("RYVR_TEST_POSTGRES_URL")
        .ok()
        .filter(|url| !url.is_empty())?;
    let join = if base.contains('?') { '&' } else { '?' };
    Some(format!("{base}{join}options[search_path]=ryvr_import_test"))
}

fn from_php() -> Application {
    let builder = app::testing::configure().with_env("CLICKHOUSE_URL", "http://127.0.0.1:1");
    match postgres() {
        Some(url) => builder
            .with_envs([
                ("RYVR_IMPORT_DATABASE", url),
                ("RYVR_IMPORT_APP_KEY", PHP_KEY.to_owned()),
            ])
            .create(),
        None => builder.create(),
    }
}

async fn connect(app: &Application, config: ConnectionConfig) -> laravel::Result<AnyConnection> {
    app.resolve::<DatabaseManager>().await.connect(config)
}

fn hmac(key: &str, token: &str) -> String {
    let mut mac = Hmac::<Sha256>::new_from_slice(key.as_bytes()).unwrap();
    mac.update(token.as_bytes());
    hex::encode(mac.finalize().into_bytes())
}

fn sha256(token: &str) -> String {
    hex::encode(Sha256::digest(token))
}

async fn count(table: &str) -> i64 {
    db::default_connection()
        .unwrap()
        .query(AssertSqlSafe(format!("SELECT count(*) FROM {table}")))
        .scalar()
        .await
        .unwrap()
        .unwrap()
}

/// Nothing was written: no settings, and only the accounts that were there.
async fn untouched(users: i64) {
    assert_eq!(count("users").await, users);
    assert_eq!(
        count("settings WHERE name IN ('name', 'timezone', 'mcp', 'legacy_tokens', 'organization_id')").await,
        0
    );
    assert_eq!(count("sites").await, 0);
}

async fn old_password() -> String {
    laravel::hash::make("an old password")
        .await
        .unwrap()
        .as_str()
        .to_owned()
}

async fn fill_php(pg: &AnyConnection) -> laravel::Result<()> {
    db::query!(pg, "DROP SCHEMA IF EXISTS ryvr_import_test CASCADE")
        .statement()
        .await?;
    db::query!(pg, "CREATE SCHEMA ryvr_import_test").statement().await?;
    pg.query(PHP_SCHEMA).unprepared().await?;
    let old = old_password().await;
    let (secret, codes, embed) = (PHP_SECRET, PHP_CODES, PHP_EMBED);
    db::query!(
        pg,
        "INSERT INTO organizations VALUES (CAST({ORG} AS uuid), 'Example', 'example', 'Europe/Paris', true),
        (CAST({OTHER} AS uuid), 'Other', 'other', 'UTC', true), (CAST({CLASH} AS uuid), 'Clash', 'clash', 'UTC', true)"
    )
    .insert()
    .await?;
    db::query!(
        pg,
        "INSERT INTO users VALUES (1, 'Ada', 'Ada@Example.com', {old}, {secret}, {codes}, now()),
        (2, 'Limited', 'limited@example.com', {old}, NULL, NULL, NULL),
        (3, 'Biller', 'biller@example.com', {old}, NULL, NULL, NULL),
        (4, 'Stranger', 'stranger@example.com', {old}, NULL, NULL, NULL),
        (5, 'Codeless', 'codeless@example.com', {old}, {secret}, NULL, now()),
        (6, 'Twin', 'twin@example.com', {old}, NULL, NULL, NULL),
        (7, 'Twin', 'TWIN@example.com', {old}, NULL, NULL, NULL),
        (8, 'Unsure', 'unsure@example.com', {old}, {secret}, {codes}, NULL)"
    )
    .insert()
    .await?;
    db::query!(
        pg,
        "INSERT INTO organization_user VALUES (CAST({ORG} AS uuid), 1, 'owner', 'all'),
        (CAST({ORG} AS uuid), 2, 'viewer', 'granted_only'), (CAST({ORG} AS uuid), 3, 'billing', 'all'),
        (CAST({ORG} AS uuid), 5, 'viewer', 'all'), (CAST({ORG} AS uuid), 8, 'analyst', 'all'),
        (CAST({OTHER} AS uuid), 4, 'owner', 'all'),
        (CAST({CLASH} AS uuid), 6, 'owner', 'all'), (CAST({CLASH} AS uuid), 7, 'viewer', 'all')"
    )
    .insert()
    .await?;
    let (hosts, settings, empty) = (r#"["*.example.com"]"#, r#"{"hash_routing":true}"#, "[]");
    db::query!(
        pg,
        "INSERT INTO projects VALUES
        (CAST({SITE} AS uuid), CAST({ORG} AS uuid), 'Site', 'example.com', CAST({hosts} AS json), 'UTC', 'production',
            'ryvr_ingest_x', CAST({settings} AS json), NULL, now()),
        (CAST({THEIRS} AS uuid), CAST({OTHER} AS uuid), 'Theirs', 'other.com', NULL, 'UTC', 'production',
            'ryvr_ingest_y', CAST({empty} AS json), NULL, now())"
    )
    .insert()
    .await?;
    db::query!(
        pg,
        "INSERT INTO goals VALUES (CAST({ORG} AS uuid), CAST({SITE} AS uuid), 'Signup', 'event', 'Signup', now())"
    )
    .insert()
    .await?;
    db::query!(
        pg,
        "INSERT INTO exclusion_rules VALUES (CAST({ORG} AS uuid), NULL, 'path', 'regex', '^/(?=x)', NULL, true, now()),
        (CAST({ORG} AS uuid), CAST({SITE} AS uuid), 'path', 'starts_with', '/admin', 'ours', true, now())"
    )
    .insert()
    .await?;
    let (legacy, read, unknown) = (
        hmac(PHP_KEY, OLD_API_TOKEN),
        r#"["analytics:read"]"#,
        r#"["analytics:read","no:such"]"#,
    );
    let nothing = r#"["no:such"]"#;
    db::query!(
        pg,
        "INSERT INTO api_keys (organization_id, user_id, name, type, token_hash, last_four, scopes, created_at, revoked_at) VALUES
        (CAST({ORG} AS uuid), NULL, 'live', 'org', {legacy}, '6789', CAST({unknown} AS json), now(), NULL),
        (CAST({ORG} AS uuid), 2, 'personal', 'pat', 'h2', 'abcd', CAST({read} AS json), now(), NULL),
        (CAST({ORG} AS uuid), NULL, 'odd', 'org', 'h3', 'abcd', CAST({nothing} AS json), now(), NULL),
        (CAST({ORG} AS uuid), NULL, 'revoked', 'org', 'h4', 'abcd', CAST({read} AS json), now(), now())"
    )
    .insert()
    .await?;
    let secret_hash = hmac(PHP_KEY, OLD_SECRET_KEY);
    db::query!(
        pg,
        "INSERT INTO secret_ingest_keys VALUES (CAST({SITE} AS uuid), {secret_hash}, '4567', NULL),
        (CAST({SITE} AS uuid), 's2', 'abcd', now())"
    )
    .insert()
    .await?;
    let (origins, widgets) = (r#"["https://app.example"]"#, r#"["kpi"]"#);
    for (id, name, days, rate) in [(LIVE_EMBED, "whole", 400, 60), (BRIEF_EMBED, "brief", 30, 600)] {
        db::query!(
            pg,
            "INSERT INTO embed_keys VALUES (CAST({ORG} AS uuid), {id}, {name}, {embed}, 'abcd', CAST({origins} AS json), NULL,
            CAST({widgets} AS json), 600, {days}, {rate}, NULL, now())"
        )
        .insert()
        .await?;
    }
    db::query!(pg, "INSERT INTO daily_salts VALUES (current_date, 'salty')")
        .insert()
        .await?;
    Ok(())
}

#[laravel::test(app = from_php)]
async fn an_organization_moves_from_php(app: Application) -> laravel::Result<()> {
    let Some(url) = postgres() else {
        eprintln!("RYVR_TEST_POSTGRES_URL is not set");
        return Ok(());
    };
    let pg = connect(&app, ConnectionConfig::new(url)).await?;
    fill_php(&pg).await?;

    app.command("ryvr:import-php")
        .await
        .assert_exit_code(1)
        .assert_error_output_contains("clash, example, other");
    let wrong = "base64:AQECAwQFBgcICQoLDA0ODxAREhMUFRYXGBkaGxwdHh8=";
    let refused = import::php::read(&pg, wrong, Some("example")).await.err().unwrap();
    assert!(refused.to_string().contains("does not match"), "{refused}");
    assert!(!refused.to_string().contains("GEZDGNBVGY3TQOJQ"));
    // Two people who differ only by case cannot both move, so nobody does.
    app.command("ryvr:import-php clash")
        .await
        .assert_exit_code(1)
        .assert_error_output_contains("Nothing was imported");
    untouched(0).await;

    // Someone claims the install while the import is reading. The account has an id that no
    // imported one has, so only the check itself can stop the import.
    let moved = import::php::read(&pg, PHP_KEY, Some("example")).await?;
    let eve = User::factory().create().await?;
    db::query!("UPDATE users SET id = 99 WHERE id = {eve.id}")
        .update()
        .await?;
    assert!(import::write(&moved).await.is_err());
    untouched(1).await;
    db::query!("DELETE FROM users").delete().await?;

    let done = app.command("ryvr:import-php example").await;
    done.assert_successful()
        .assert_output_missing("GEZDGNBVGY3TQOJQ")
        .assert_output_missing("one-two")
        .assert_output_missing(PHP_KEY);
    let out = done.output();
    for reported in [
        "limited@example.com",
        "biller@example.com",
        "\"personal\"",
        "\"odd\"",
        "\"brief\"",
        "(?=x)",
        "\"whole\" was limited to 60",
    ] {
        assert!(out.contains(reported), "{reported} is not reported:\n{out}");
    }
    for (table, want) in [
        ("users", 3),
        ("sites", 1),
        (
            "sites WHERE hash_routing = 1 AND allowed_hostnames = '[\"*.example.com\"]'",
            1,
        ),
        ("goals", 1),
        ("exclusion_rules", 2),
        ("exclusion_rules WHERE enabled = 1", 1),
        ("api_keys", 1),
        ("api_keys WHERE scopes = '[\"analytics:read\"]' AND user_id IS NULL", 1),
        ("secret_keys", 1),
        ("embed_keys", 1),
        ("daily_salts WHERE salt = 'salty'", 1),
    ] {
        assert_eq!(count(table).await, want, "{table}");
    }

    let ada = User::by_email("ada@example.com").await?.unwrap();
    assert_eq!((ada.id, ada.role), (1, Role::Owner));
    assert!(laravel::hash::check("an old password", &ada.password).await);
    let two = two_factor::find(ada.id).await?.unwrap();
    assert!(two.confirmed && two.secret == "GEZDGNBVGY3TQOJQ");
    assert!(two_factor::use_recovery_code(ada.id, "one-two").await?);
    let codeless = two_factor::find(5).await?.unwrap();
    assert!(codeless.confirmed && codeless.secret == "GEZDGNBVGY3TQOJQ" && codeless.codes.is_empty());
    // A second factor that was never confirmed was never in use.
    let unsure = two_factor::find(8).await?.unwrap();
    assert!(!unsure.confirmed && unsure.secret.is_empty());
    // Nothing secret is stored in the clear.
    assert_eq!(count("users WHERE totp_secret LIKE '%GEZDGNBV%'").await, 0);

    let settings = installation::settings().await?;
    assert_eq!(
        (settings.name.as_str(), settings.timezone.as_str()),
        ("Example", "Europe/Paris")
    );
    let org: Option<String> = db::query!("SELECT value FROM settings WHERE name = 'organization_id'")
        .scalar()
        .await?;
    assert_eq!(org.as_deref(), Some(ORG));
    let embed = embedding::store::by_public_id(LIVE_EMBED).await?.unwrap();
    assert_eq!(embed.secret()?, "ryvr_embed_plain");

    // Old keys keep working.
    assert!(keys::find(OLD_API_TOKEN).await?.is_some());
    assert!(
        keys::find("ryvr_org_0123456789abcdefghijABCDEFGHIJ0123456780")
            .await?
            .is_none()
    );
    app.post("/v1/batch")
        .token(OLD_SECRET_KEY)
        .body("[]")
        .await
        .assert_status(202);
    app.post("/v1/batch")
        .token("ryvr_sk_0123456789abcdef0123456789abcdef01234560")
        .body("[]")
        .await
        .assert_status(401);

    app.command("ryvr:import-php example")
        .await
        .assert_exit_code(1)
        .assert_error_output_contains("already has accounts");
    assert_eq!(count("users").await, 3);
    Ok(())
}

#[laravel::test]
async fn the_php_import_needs_its_settings(app: Application) {
    app.command("ryvr:import-php")
        .await
        .assert_exit_code(1)
        .assert_error_output_contains("RYVR_IMPORT_DATABASE");
}

/// The key of the Go install: bytes 32 to 63.
fn go_key() -> Vec<u8> {
    (32..64).collect()
}

/// Sealed by the Go version with the key above.
const GO_SECRET: &str = "pc1LjUtrG/SVsHl5sfnAAIJ25ky7/pI57fyxT0ox2tNPP9Gss9pZgGft/5s=";
const GO_CODES: &str = "GCPCpni6rgCc3C5s+78eP9cYkzklmayo31Sk+TQJXpZb+tOkpKKJw+HgyzB+POSslKpxdA==";
const GO_EMBED: &str = "NG/RVeRhLfNppmPUXHtaF19gwN9KS6GsmIdp6hHJis7QR9Cbq6vH4wNH5b8=";
/// The app key of ryvr-php, which the Go install kept after its own import.
const GO_LEGACY: &str =
    "sCWQOPiTVVo1k3kd+AUZPgQ9Rl5duCoAeChWmVNL0I0pwO6idtFLv2TlRjNjM3/785Ga65hmB3rM6glCNahMKItNOo+RlHVMOkCdKtwqUg==";

/// The tables of the last Go version, as far as the import reads them.
const GO_SCHEMA: [&str; 16] = [
    "CREATE TABLE schema_versions (domain TEXT PRIMARY KEY, version INTEGER NOT NULL)",
    "CREATE TABLE meta (key TEXT PRIMARY KEY, value TEXT NOT NULL)",
    "CREATE TABLE users (id INTEGER PRIMARY KEY AUTOINCREMENT, name TEXT NOT NULL, email TEXT NOT NULL UNIQUE COLLATE NOCASE,
        password TEXT NOT NULL, role TEXT NOT NULL, totp_secret TEXT NOT NULL DEFAULT '', totp_confirmed INTEGER NOT NULL DEFAULT 0,
        totp_last INTEGER NOT NULL DEFAULT 0, recovery_codes TEXT NOT NULL DEFAULT '', created_at INTEGER NOT NULL,
        totp_failures INTEGER NOT NULL DEFAULT 0, totp_locked_until INTEGER NOT NULL DEFAULT 0)",
    "CREATE TABLE invitations (id INTEGER PRIMARY KEY, email TEXT NOT NULL COLLATE NOCASE, role TEXT NOT NULL,
        token_hash TEXT NOT NULL UNIQUE, inviter TEXT NOT NULL, expires_at INTEGER NOT NULL, inviter_id INTEGER)",
    "CREATE TABLE passkeys (id INTEGER PRIMARY KEY, user_id INTEGER NOT NULL, credential_id TEXT NOT NULL UNIQUE,
        name TEXT NOT NULL, credential TEXT NOT NULL, created_at INTEGER NOT NULL, last_used_at INTEGER)",
    "CREATE TABLE api_keys (id INTEGER PRIMARY KEY, user_id INTEGER, name TEXT NOT NULL, token_hash TEXT NOT NULL UNIQUE,
        last_four TEXT NOT NULL, scopes TEXT NOT NULL, site_ids TEXT, created_at INTEGER NOT NULL, last_used_at INTEGER,
        expires_at INTEGER)",
    "CREATE TABLE sites (id TEXT PRIMARY KEY, name TEXT NOT NULL, domain TEXT NOT NULL, ingest_key TEXT NOT NULL UNIQUE,
        allowed_hostnames TEXT NOT NULL DEFAULT '[]', hash_routing INTEGER NOT NULL DEFAULT 0,
        timezone TEXT NOT NULL DEFAULT 'UTC', environment TEXT NOT NULL DEFAULT 'production',
        created_at INTEGER NOT NULL, archived_at INTEGER)",
    "CREATE TABLE goals (id INTEGER PRIMARY KEY, site_id TEXT NOT NULL, name TEXT NOT NULL, type TEXT NOT NULL,
        value TEXT NOT NULL)",
    "CREATE TABLE erasures (site_id TEXT PRIMARY KEY, deleted_at INTEGER NOT NULL)",
    "CREATE TABLE exclusion_rules (id INTEGER PRIMARY KEY, site_id TEXT, field TEXT NOT NULL, operator TEXT NOT NULL,
        value TEXT NOT NULL, note TEXT NOT NULL DEFAULT '', enabled INTEGER NOT NULL DEFAULT 1)",
    "CREATE TABLE embed_keys (id INTEGER PRIMARY KEY, public_id TEXT NOT NULL UNIQUE, name TEXT NOT NULL, secret TEXT NOT NULL,
        last_four TEXT NOT NULL, origins TEXT NOT NULL, site_ids TEXT, widgets TEXT NOT NULL, max_ttl INTEGER NOT NULL,
        creator TEXT NOT NULL, created_at INTEGER NOT NULL, last_used_at INTEGER)",
    "CREATE TABLE revoked_tokens (jti TEXT PRIMARY KEY, expires_at INTEGER NOT NULL)",
    "CREATE TABLE secret_keys (id INTEGER PRIMARY KEY, site_id TEXT NOT NULL, token_hash TEXT NOT NULL UNIQUE,
        last_four TEXT NOT NULL)",
    "CREATE TABLE daily_salts (day TEXT PRIMARY KEY, salt TEXT NOT NULL)",
    "CREATE TABLE queue (id INTEGER PRIMARY KEY AUTOINCREMENT, kind TEXT NOT NULL, data TEXT NOT NULL)",
    "CREATE TABLE logins (id TEXT PRIMARY KEY, user_id INTEGER, data TEXT NOT NULL, expires_at INTEGER NOT NULL)",
];

const GO_INVITATION: &str = "AbCdEfGhIjKlMnOpQrStUvWxYz0123456789AbCd";
const GO_API_TOKEN: &str = "ryvr_pat_AbCdEfGhIjKlMnOpQrStUvWxYz0123456789AbCd";
const GO_EMBED_ID: &str = "ek_go000000000000000000";

/// Files that the test removes when it ends.
struct Files(Vec<PathBuf>);

impl Drop for Files {
    fn drop(&mut self) {
        for file in &self.0 {
            let _ = std::fs::remove_file(file);
        }
    }
}

async fn fill_go(go: &AnyConnection) -> laravel::Result<()> {
    for statement in GO_SCHEMA {
        go.query(statement).statement().await?;
    }
    let (now, old) = (
        laravel::now().timestamp().as_second(),
        old_password().await.replacen("$2y$", "$2a$", 1),
    );
    let (later, earlier) = (now + 3600, now - 3600);
    for (domain, version) in [
        ("identity", 3),
        ("sites", 2),
        ("exclusions", 1),
        ("embedding", 1),
        ("ingestion", 2),
    ] {
        db::query!(go, "INSERT INTO schema_versions VALUES ({domain}, {version})")
            .insert()
            .await?;
    }
    for (key, value) in [
        ("organization_id", ORG),
        ("install_id", THEIRS),
        ("setting.name", "Go install"),
        ("setting.timezone", "Europe/Paris"),
        ("setting.mcp", "off"),
        ("setting.legacy_tokens", GO_LEGACY),
    ] {
        db::query!(go, "INSERT INTO meta VALUES ({key}, {value})")
            .insert()
            .await?;
    }
    let (secret, codes) = (GO_SECRET, GO_CODES);
    db::query!(
        go,
        "INSERT INTO users (id, name, email, password, role, totp_secret, totp_confirmed, totp_last, recovery_codes, created_at)
        VALUES (1, 'Ada', 'Ada@Example.com', {old}, 'owner', {secret}, 1, 12345, {codes}, 1700000000),
        (2, 'Bob', 'bob@example.com', {old}, 'viewer', '', 0, 0, '', 1700000000)"
    )
    .insert()
    .await?;
    db::query!(
        go,
        "INSERT INTO passkeys VALUES (1, 1, 'cred', 'Laptop', 'x', 1700000000, NULL)"
    )
    .insert()
    .await?;
    db::query!(
        go,
        "INSERT INTO sites VALUES ({SITE}, 'Site', 'example.com', 'ryvr_ingest_x', '[\"*.example.com\"]', 1, 'UTC',
        'production', 1700000000, NULL), ({THEIRS}, 'Old', 'old.example.com', 'ryvr_ingest_y', '[]', 0, 'UTC', 'staging',
        1700000000, 1710000000)"
    )
    .insert()
    .await?;
    db::query!(
        go,
        "INSERT INTO erasures VALUES ('01900000-0000-7000-8000-00000000000a', 1720000000)"
    )
    .insert()
    .await?;
    db::query!(go, "INSERT INTO goals VALUES (1, {SITE}, 'Signup', 'event', 'Signup')")
        .insert()
        .await?;
    db::query!(
        go,
        "INSERT INTO exclusion_rules VALUES (1, NULL, 'path', 'regex', '^/(?=x)', '', 1),
        (2, {SITE}, 'path', 'starts_with', '/admin', 'ours', 1)"
    )
    .insert()
    .await?;
    let (mine, theirs, read, both, sites) = (
        sha256(GO_API_TOKEN),
        hmac(PHP_KEY, OLD_API_TOKEN),
        r#"["analytics:read"]"#,
        r#"["analytics:read","embed:mint"]"#,
        format!("[\"{SITE}\"]"),
    );
    db::query!(
        go,
        "INSERT INTO api_keys (user_id, name, token_hash, last_four, scopes, site_ids, created_at, expires_at) VALUES
        (2, 'mine', {mine}, 'AbCd', {both}, {sites}, 1700000000, NULL),
        (NULL, 'from php', {theirs}, '6789', {read}, NULL, 1700000000, {later})"
    )
    .insert()
    .await?;
    let digest = sha256(OLD_SECRET_KEY);
    db::query!(go, "INSERT INTO secret_keys VALUES (1, {SITE}, {digest}, '4567')")
        .insert()
        .await?;
    let embed = GO_EMBED;
    db::query!(
        go,
        "INSERT INTO embed_keys VALUES (1, {GO_EMBED_ID}, 'wall', {embed}, 'lain', '[\"https://app.example\"]', NULL,
        '[\"kpi\"]', 600, 'Ada', 1700000000, NULL)"
    )
    .insert()
    .await?;
    let (gone, kept) = (sha256("gone"), sha256("kept"));
    db::query!(
        go,
        "INSERT INTO revoked_tokens VALUES ({gone}, {earlier}), ({kept}, {later})"
    )
    .insert()
    .await?;
    db::query!(go, "INSERT INTO daily_salts VALUES ('2026-12-01', 'salty')")
        .insert()
        .await?;
    let token = sha256(GO_INVITATION);
    db::query!(
        go,
        "INSERT INTO invitations (email, role, token_hash, inviter, expires_at, inviter_id) VALUES
        ('New@Example.com', 'analyst', {token}, 'Ada', {later}, 1), ('late@example.com', 'viewer', 'x', 'Ada', {earlier}, 1)"
    )
    .insert()
    .await?;
    db::query!(go, "INSERT INTO queue (kind, data) VALUES ('hit', 'x')")
        .insert()
        .await?;
    db::query!(go, "INSERT INTO logins VALUES ('a', 1, 'x', {later})")
        .insert()
        .await?;
    Ok(())
}

fn command(data: &Path, key: &Path) -> String {
    format!("ryvr:import-go {} {}", data.display(), key.display())
}

#[laravel::test]
async fn an_install_moves_from_go(app: Application) -> laravel::Result<()> {
    let dir = std::env::temp_dir();
    let name = Uuid::new_v4();
    let (data, key, short, wrong) = (
        dir.join(format!("go-{name}.db")),
        dir.join(format!("go-{name}.db.key")),
        dir.join(format!("go-{name}.short")),
        dir.join(format!("go-{name}.wrong")),
    );
    let _files = Files(vec![data.clone(), key.clone(), short.clone(), wrong.clone()]);
    std::fs::write(&key, go_key())?;
    std::fs::write(&short, [1; 16])?;
    std::fs::write(&wrong, [1; 32])?;
    let go = connect(
        &app,
        ConnectionConfig::new(format!("sqlite://{}?mode=rwc", data.display())),
    )
    .await?;
    fill_go(&go).await?;

    // Hits that are still queued must reach the event store first.
    app.command(&command(&data, &key))
        .await
        .assert_exit_code(1)
        .assert_error_output_contains("queue");
    db::query!(go, "DELETE FROM queue").delete().await?;
    // An older Go version lacks columns the import reads.
    db::query!(go, "UPDATE schema_versions SET version = 2 WHERE domain = 'identity'")
        .update()
        .await?;
    app.command(&command(&data, &key))
        .await
        .assert_exit_code(1)
        .assert_error_output_contains("last Go version");
    db::query!(go, "UPDATE schema_versions SET version = 3 WHERE domain = 'identity'")
        .update()
        .await?;
    for (file, problem) in [(&short, "32 bytes"), (&wrong, "does not belong")] {
        app.command(&command(&data, file))
            .await
            .assert_exit_code(1)
            .assert_error_output_contains(problem);
    }
    app.command(&command(&dir.join("missing.db"), &key))
        .await
        .assert_exit_code(1)
        .assert_error_output_contains("no data file");
    untouched(0).await;

    let done = app.command(&command(&data, &key)).await;
    done.assert_successful()
        .assert_output_missing("GEZDGNBVGY3TQOJQ")
        .assert_output_missing("ryvr_embed_plain");
    let out = done.output();
    for reported in ["Left out 1 passkeys", "(?=x)", "Members: 2", "Invitations: 1"] {
        assert!(out.contains(reported), "{reported} is not reported:\n{out}");
    }
    for (table, want) in [
        ("users", 2),
        ("passkeys", 0),
        ("logins", 0),
        ("sites", 2),
        ("sites WHERE archived_at = 1710000000", 1),
        ("sites WHERE hash_routing = 1", 1),
        ("erasures", 1),
        ("goals", 1),
        ("exclusion_rules WHERE enabled = 1", 1),
        ("exclusion_rules WHERE enabled = 0 AND value = '^/(?=x)'", 1),
        ("api_keys", 2),
        ("secret_keys", 1),
        ("embed_keys", 1),
        ("revoked_tokens", 1),
        ("daily_salts WHERE salt = 'salty'", 1),
        ("invitations", 1),
        ("queue", 0),
    ] {
        assert_eq!(count(table).await, want, "{table}");
    }

    let ada = User::by_email("ada@example.com").await?.unwrap();
    assert_eq!((ada.id, ada.role), (1, Role::Owner));
    assert!(laravel::hash::check("an old password", &ada.password).await);
    let two = two_factor::find(ada.id).await?.unwrap();
    assert!(two.confirmed && two.secret == "GEZDGNBVGY3TQOJQ");
    assert!(two_factor::use_recovery_code(ada.id, "three-four").await?);
    assert_eq!(count("users WHERE totp_last = 12345").await, 1);

    let settings = installation::settings().await?;
    assert_eq!(
        (settings.name.as_str(), settings.timezone.as_str(), settings.mcp_enabled),
        ("Go install", "Europe/Paris", false)
    );
    let org: Option<String> = db::query!("SELECT value FROM settings WHERE name = 'organization_id'")
        .scalar()
        .await?;
    assert_eq!(org.as_deref(), Some(ORG));
    let rules = exclusions::store::own(SITE).await?;
    assert_eq!(rules.len(), 1);

    let embed = embedding::store::by_public_id(GO_EMBED_ID).await?.unwrap();
    assert_eq!(embed.secret()?, "ryvr_embed_plain");
    assert!(embedding::store::revoked("kept").await?);
    let mine = keys::find(GO_API_TOKEN).await?.unwrap();
    assert_eq!((mine.user_id, mine.site_ids), (Some(2), Some(vec![SITE.to_owned()])));
    assert_eq!(mine.scopes, ["analytics:read", "embed:mint"]);
    // The Go install had come from ryvr-php, and its keys still work.
    assert!(keys::find(OLD_API_TOKEN).await?.is_some());
    app.post("/v1/batch")
        .token(OLD_SECRET_KEY)
        .body("[]")
        .await
        .assert_status(202);
    let invited = invitations::find(GO_INVITATION).await?.unwrap();
    assert_eq!(
        (invited.email.as_str(), invited.role),
        ("new@example.com", Role::Analyst)
    );

    app.command(&command(&data, &key))
        .await
        .assert_exit_code(1)
        .assert_error_output_contains("already has accounts");
    Ok(())
}
