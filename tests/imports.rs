//! Moving an install of ryvr-php into this one.

use app::domains::embedding;
use app::domains::identity::{Role, User, keys, two_factor};
use app::domains::installation::{self, import};
use hmac::{Hmac, Mac};
use laravel::config::database::ConnectionConfig;
use laravel::db::sqlx::AssertSqlSafe;
use laravel::db::{self, AnyConnection, DatabaseManager};
use laravel::testing::prelude::*;
use sha2::Sha256;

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
