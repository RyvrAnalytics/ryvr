use std::collections::BTreeMap;
use std::net::IpAddr;
use std::sync::{Arc, Mutex};

use app::domains::ingestion::{self, Collector, Writer};
use app::platform::clickhouse::{self, Client, Transport};
use laravel::{db, http::Method, testing::prelude::*};
use serde_json::Value;
use uuid::Uuid;

const SITE: &str = "01960000-0000-7000-8000-000000000001";
const KEY: &str = "ryvr_ingest_test";
const UA: &str =
    "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36";

// Checkpoints must commit outside the rollback transaction used by refresh_database.
fn builder() -> laravel::foundation::ApplicationBuilder {
    app::configure()
        .for_testing(env!("CARGO_MANIFEST_DIR"))
        .with_envs([
            ("APP_ENV", "testing"),
            ("APP_KEY", "base64:AAECAwQFBgcICQoLDA0ODxAREhMUFRYXGBkaGxwdHh8="),
            ("CACHE_STORE", "memory"),
            ("SESSION_DRIVER", "memory"),
            ("OTEL_SDK_DISABLED", "true"),
            ("DB_CONNECTION", "sqlite"),
            ("RYVR_TRUST_CDN_COUNTRY", "true"),
            ("INERTIA_SSR", "false"),
        ])
        .with_env(
            "DATABASE_URL",
            format!(
                "sqlite://{}?mode=rwc",
                std::env::temp_dir()
                    .join(format!("ingestion-{}.db", Uuid::new_v4()))
                    .display()
            ),
        )
}

fn fresh() -> Application {
    builder().create()
}
fn off() -> Application {
    builder().with_env("RYVR_COLLECTOR_ENABLED", "false").create()
}
fn limited() -> Application {
    builder()
        .with_envs([("RYVR_INGEST_RATE_LIMIT", "2"), ("RYVR_INGEST_MAX_BUFFERED", "3")])
        .create()
}
fn disk_limited() -> Application {
    builder().with_env("RYVR_MAX_DATA_MB", "1").create()
}
fn peppered() -> Application {
    builder().with_env("RYVR_INGEST_KEY_PEPPER", "test pepper").create()
}

async fn seed(app: &Application) -> laravel::Result<()> {
    app.command("migrate --force").await.assert_successful();
    db::query!(
        "INSERT INTO sites(id,name,domain,ingest_key,created_at) VALUES ({SITE},'Example','example.com',{KEY},0)"
    )
    .insert()
    .await?;
    app.travel_to("2026-11-30T12:00:00Z".parse::<laravel::time::Timestamp>()?);
    Ok(())
}

fn hit(app: &Application, body: Value) -> laravel::testing::TestRequest {
    app.post("/e")
        .with_ip([192, 0, 2, 1])
        .header("user-agent", UA)
        .header("cf-ipcountry", "ca")
        .header("accept-language", "en-CA,en;q=0.9")
        .header("content-type", "text/plain")
        .body(body.to_string())
}

fn page() -> Value {
    json!({"k":KEY,"u":"https://example.com/"})
}

async fn entries() -> laravel::Result<Vec<Value>> {
    db::query!("SELECT data FROM queue ORDER BY id")
        .select()
        .await?
        .iter()
        .map(|r| Ok(serde_json::from_str(&r.try_get::<String>("data")?)?))
        .collect()
}

#[laravel::test(app = fresh)]
async fn accepted_hit(app: Application) -> laravel::Result<()> {
    seed(&app).await?;
    let body = json!({"k":KEY,"u":"https://www.example.com/a%20b/?utm_source=news&utm_medium=email","w":1920,
        "p":{"plan":"<pro>&","n":3,"ok":true,"x":[1]},"$":19.999951,"cur":"cad"});
    hit(&app, body)
        .await
        .assert_status(202)
        .assert_header("access-control-allow-origin", "*")
        .assert_header_missing("set-cookie");
    let data = db::query!("SELECT data FROM queue WHERE kind='event'")
        .scalar::<String>()
        .await?
        .unwrap();
    assert!(!data.contains("192.0.2.1"));
    assert!(data.contains("<pro>&"));
    assert!(data.contains(r#""revenue":20.0000"#));
    let event: Value = serde_json::from_str(&data)?;
    for (name, want) in [
        ("pathname", "/a b"),
        ("hostname", "www.example.com"),
        ("channel", "Email"),
        ("country", "CA"),
        ("language", "en-ca"),
        ("browser", "Chrome"),
        ("device", "desktop"),
        ("currency", "CAD"),
        ("name", "pageview"),
        ("ts", "2026-11-30 12:00:00.000"),
    ] {
        assert_eq!(event[name], want, "{name}");
    }
    assert_eq!(event["props"], json!({"plan":"<pro>&","n":"3","ok":"true"}));
    Ok(())
}

#[laravel::test(app = fresh)]
async fn a_visitor_who_declined_leaves_nothing_behind(app: Application) -> laravel::Result<()> {
    seed(&app).await?;
    let mut body = page();
    body["c"] = json!("denied");
    hit(&app, body).await.assert_status(202);
    assert!(entries().await?.is_empty());
    let visits = db::query!("SELECT count(*) FROM visits").scalar::<i64>().await?;
    assert_eq!(visits, Some(0));
    Ok(())
}

#[laravel::test(app = fresh)]
async fn raw_body_and_preflight(app: Application) -> laravel::Result<()> {
    seed(&app).await?;
    let mut body = page().to_string();
    body.push_str(&" ".repeat(8192 - body.len()));
    for content_type in [
        "text/plain",
        "application/octet-stream",
        "multipart/form-data",
        "application/json",
        "application/x-www-form-urlencoded",
    ] {
        app.post("/e")
            .header("content-type", content_type)
            .header("user-agent", UA)
            .body(body.clone())
            .await
            .assert_status(202)
            .assert_header_missing("set-cookie");
    }
    app.post("/e")
        .body(body + " ")
        .await
        .assert_status(400)
        .assert_header("access-control-allow-origin", "*");
    app.request(Method::OPTIONS, "/e")
        .header("origin", "https://elsewhere.test")
        .header("access-control-request-method", "POST")
        .await
        .assert_status(204)
        .assert_header("access-control-allow-methods", "POST, OPTIONS")
        .assert_header("access-control-allow-headers", "Content-Type")
        .assert_header("access-control-max-age", "86400")
        .assert_header_missing("set-cookie");
    Ok(())
}

#[laravel::test(app = off)]
async fn disabled_routes(app: Application) {
    app.post("/e").await.assert_not_found();
    app.request(Method::OPTIONS, "/e")
        .header("access-control-request-method", "POST")
        .await
        .assert_not_found();
    app.post("/v1/batch").await.assert_not_found();
    app.get("/r.js").await.assert_ok();
}

#[laravel::test(app = fresh)]
async fn drops_and_rejections(app: Application) -> laravel::Result<()> {
    seed(&app).await?;
    db::query!(
        "INSERT INTO exclusion_rules(site_id,field,operator,value) VALUES ({SITE},'path','starts_with','/admin'),
        (NULL,'path','regex','^/hidden')"
    )
    .insert()
    .await?;
    for (payload, agent) in [
        (page(), "curl/8"),
        (json!({"k":KEY,"u":"https://example.com/","wd":1}), UA),
        (json!({"k":KEY,"u":"https://evil.test/"}), UA),
        (json!({"k":KEY,"u":"https://example.com/admin/x"}), UA),
        (
            json!({"k":KEY,"u":"https://example.com/","r":"https://semalt.com/"}),
            UA,
        ),
        (json!({"k":KEY,"u":"https://example.com/HIDDEN"}), UA),
    ] {
        hit(&app, payload).header("user-agent", agent).await.assert_status(202);
    }
    for raw in [
        "not json",
        "null",
        "[]",
        r#"{"k":"ryvr_ingest_nope","u":"https://example.com/"}"#,
        r#"{"k":"ryvr_ingest_test","u":"javascript:alert(1)"}"#,
        r#"{"k":"ryvr_ingest_test","u":"ftp://example.com/"}"#,
    ] {
        app.post("/e").body(raw).await.assert_status(400);
    }
    let e = entries().await?;
    assert_eq!(
        e.iter().map(|v| v["reason"].as_str().unwrap()).collect::<Vec<_>>(),
        ["automation", "automation", "hostname", "rule", "referrer_spam", "rule"]
    );
    Ok(())
}

#[laravel::test(app = fresh)]
async fn sessions_salts_and_purge(app: Application) -> laravel::Result<()> {
    seed(&app).await?;
    hit(
        &app,
        json!({"k":KEY,"u":"https://example.com/","r":"https://www.google.com/"}),
    )
    .await
    .assert_status(202);
    app.travel(29.minutes());
    hit(&app, page()).await.assert_status(202);
    app.travel(31.minutes());
    hit(&app, page()).await.assert_status(202);
    app.travel(24.hours());
    hit(&app, page()).await.assert_status(202);
    let es = entries().await?;
    assert_eq!(es[0]["session_id"], es[1]["session_id"]);
    assert_eq!(es[1]["channel"], "Search");
    assert_ne!(es[1]["session_id"], es[2]["session_id"]);
    assert_eq!(es[2]["channel"], "Direct");
    assert_eq!(es[0]["visitor_id"], es[2]["visitor_id"]);
    assert_ne!(es[2]["visitor_id"], es[3]["visitor_id"]);
    app.assert_database_count("daily_salts", 2).await;
    assert_eq!(
        db::query!("SELECT count(DISTINCT salt) FROM daily_salts")
            .scalar::<i64>()
            .await?,
        Some(2)
    );
    app.travel(1.days());
    app.tick("ingestion.purge").await?;
    app.assert_database_count("visits", 0).await;
    assert_eq!(
        db::query!("SELECT day FROM daily_salts")
            .scalar::<String>()
            .await?
            .as_deref(),
        Some("2026-12-01")
    );
    Ok(())
}

#[laravel::test(app = limited)]
async fn rate_limit_and_shedding(app: Application) -> laravel::Result<()> {
    seed(&app).await?;
    for i in 0..4 {
        hit(
            &app,
            json!({"k":format!("ryvr_ingest_missing{i}"),"u":"https://example.com/"}),
        )
        .await
        .assert_status(400);
    }
    for suffix in [1, 2, 3] {
        hit(&app, page())
            .with_ip(format!("2001:db8:1:2::{suffix}").parse::<IpAddr>()?)
            .header("x-forwarded-for", format!("192.0.2.{suffix}"))
            .await
            .assert_status(202);
    }
    assert_eq!(ingestion::queue_length().await?, 2);
    hit(&app, page())
        .with_ip("2001:db8:1:3::1".parse::<IpAddr>()?)
        .await
        .assert_status(202);
    hit(&app, page()).await.assert_status(202);
    assert_eq!(ingestion::queue_length().await?, 3);
    let store = Recorder::default();
    let c = laravel::resolve::<Collector>().await?;
    store.writer().flush(&c).await?;
    assert_eq!(
        store.calls()[0].body,
        r#"{"project_id":"01960000-0000-7000-8000-000000000001","day":"2026-11-30","reason":"shed","hits":1}"#
    );
    // The writer freed space. The sampled backlog changes on the five-second boundary.
    app.travel(4.seconds());
    hit(&app, page()).await.assert_status(202);
    assert_eq!(ingestion::queue_length().await?, 0);
    app.travel(1.seconds());
    hit(&app, page()).with_ip([192, 0, 2, 2]).await.assert_status(202);
    assert_eq!(ingestion::queue_length().await?, 1);
    Ok(())
}

#[laravel::test(app = disk_limited)]
async fn used_pages_shed_then_reuse_free_pages(app: Application) -> laravel::Result<()> {
    seed(&app).await?;
    db::query!("INSERT INTO settings(name,value) VALUES ('padding',zeroblob(1200000))")
        .insert()
        .await?;
    hit(&app, page()).await.assert_status(202);
    assert_eq!(ingestion::queue_length().await?, 0);
    db::query!("DELETE FROM settings WHERE name='padding'").delete().await?;
    app.travel(5.seconds());
    hit(&app, page()).await.assert_status(202);
    assert_eq!(ingestion::queue_length().await?, 1);
    Ok(())
}

#[derive(Clone, Default)]
struct Recorder(Arc<Mutex<Recording>>);

#[derive(Default)]
struct Recording {
    calls: Vec<Call>,
    fail_drops: bool,
}

#[derive(Clone, Debug)]
struct Call {
    token: String,
    table: String,
    body: String,
}

impl Recorder {
    fn writer(&self) -> Writer<Self> {
        Writer::new(Client::with_transport("local", "test", "", "", self.clone()))
    }
    fn calls(&self) -> Vec<Call> {
        self.0.lock().unwrap().calls.clone()
    }
}

impl Transport for Recorder {
    async fn post(
        &self,
        _url: &str,
        query: &BTreeMap<String, String>,
        _headers: [(&str, &str); 2],
        body: String,
    ) -> clickhouse::Result<(u16, String)> {
        let table = query["query"].split_whitespace().nth(2).unwrap().to_owned();
        let mut s = self.0.lock().unwrap();
        let response = if table == "ingest_drops" && s.fail_drops {
            (503, "store unavailable")
        } else if body.contains("unreadable") {
            (400, "Code: 376. DB::Exception: Invalid UUID (at row 1)")
        } else {
            (200, "")
        };
        s.calls.push(Call {
            table,
            token: query["insert_deduplication_token"].clone(),
            body,
        });
        Ok((response.0, response.1.to_string()))
    }
}

fn batch(app: &Application, token: &str, body: Value) -> laravel::testing::TestRequest {
    app.post("/v1/batch")
        .token(token)
        .header("user-agent", "my-server/1.0")
        .body(body.to_string())
}

#[laravel::test(app = peppered)]
async fn batch_claims_and_key_rotation(app: Application) -> laravel::Result<()> {
    use hmac::{Hmac, KeyInit, Mac};
    use sha2::{Digest, Sha256};
    seed(&app).await?;
    let key = ingestion::add_secret_key(SITE, "").await?;
    let mut mac = Hmac::<Sha256>::new_from_slice(b"test pepper").unwrap();
    mac.update(key.as_bytes());
    assert_eq!(
        db::query!("SELECT token_hash FROM secret_keys")
            .scalar::<String>()
            .await?,
        Some(hex::encode(mac.finalize().into_bytes()))
    );
    let id = ingestion::secret_keys(SITE).await?.remove(0);
    assert!(key.ends_with(&id.last_four));
    for token in ["", "ryvr_sk_nope"] {
        batch(&app, token, json!([]))
            .await
            .assert_status(401)
            .assert_header("www-authenticate", r#"Bearer realm="ryvr""#);
    }
    app.post("/v1/batch")
        .header("authorization", key.as_str())
        .body("[]")
        .await
        .assert_status(401);
    batch(&app, &key, json!({})).await.assert_status(422);
    batch(&app, &key, json!(vec![0; 501])).await.assert_status(422);
    app.post("/v1/batch")
        .token(&key)
        .body(" ".repeat(500 * 8192 + 1))
        .await
        .assert_status(413);
    let event = json!({"name":"Paid","url":"https://example.com/x","user_agent":UA,"ip":"203.0.113.9","event_id":"order-1",
        "ts":"2026-11-29T10:00:00Z","revenue":5,"currency":"cad"});
    assert_eq!(
        batch(&app, &key, json!([event])).await.json(),
        json!({"accepted":1,"rejected":0})
    );
    assert_eq!(batch(&app, &key, json!([event])).await.json()["accepted"], 0);
    assert_eq!(
        batch(
            &app,
            &key,
            json!([{"name":"x","url":"ftp://example.com"},{"name":"x","url":"https://example.com","ts":"yesterday"},
        7,{"url":"https://example.com"}])
        )
        .await
        .json()["rejected"],
        4
    );
    let mut again = json!({"name":"x","url":"https://example.com","event_id":"again"});
    assert_eq!(batch(&app, &key, json!([again])).await.json()["rejected"], 1);
    again["user_agent"] = json!(UA);
    assert_eq!(batch(&app, &key, json!([again])).await.json()["accepted"], 1);
    let es = entries().await?;
    assert_eq!(es[0]["ts"], "2026-11-29 10:00:00.000");
    assert_eq!(es[0]["currency"], "CAD");
    assert_eq!(es[0]["revenue"].to_string(), "5.0000");
    assert!(!es[0].to_string().contains("203.0.113.9"));
    assert_eq!(
        es[0]["event_id"],
        Uuid::new_v5(&Uuid::NAMESPACE_URL, format!("{SITE}:order-1").as_bytes()).to_string()
    );
    let uuid = Uuid::new_v4();
    for (i, spelling) in [
        uuid.braced().to_string(),
        uuid.simple().to_string(),
        uuid.urn().to_string(),
        uuid.to_string().to_uppercase(),
    ]
    .into_iter()
    .enumerate()
    {
        again["event_id"] = json!(spelling);
        assert_eq!(
            batch(&app, &key, json!([again])).await.json()["accepted"],
            usize::from(i == 0)
        );
    }
    assert_eq!(entries().await?.last().unwrap()["event_id"], uuid.to_string());
    let rotated = ingestion::add_secret_key(SITE, &id.id).await?;
    batch(&app, &key, json!([])).await.assert_status(401);
    assert_eq!(batch(&app, &rotated, json!([event])).await.json()["accepted"], 0);
    let unpeppered = hex::encode(Sha256::digest(&rotated));
    db::query!("UPDATE secret_keys SET token_hash={unpeppered}")
        .update()
        .await?;
    batch(&app, &rotated, json!([])).await.assert_status(202);
    assert!(ingestion::add_secret_key(SITE, "999").await.is_err());
    let id = ingestion::secret_keys(SITE).await?.remove(0).id;
    assert!(ingestion::delete_secret_key("other", &id).await.is_err());
    ingestion::delete_secret_key(SITE, &id).await?;
    batch(&app, &rotated, json!([])).await.assert_status(401);
    Ok(())
}

#[laravel::test(app = fresh)]
async fn a_mapped_ipv4_address_is_the_same_visitor(app: Application) -> laravel::Result<()> {
    seed(&app).await?;
    let key = ingestion::add_secret_key(SITE, "").await?;
    let event = |ip: &str| json!({"name":"pageview","url":"https://example.com/","user_agent":UA,"ip":ip});
    let events = json!([event("203.0.113.9"), event("::ffff:203.0.113.9")]);
    assert_eq!(batch(&app, &key, events).await.json()["accepted"], 2);
    let rows = entries().await?;
    assert_eq!(rows[0]["visitor_id"], rows[1]["visitor_id"]);
    Ok(())
}

#[laravel::test(app = fresh)]
async fn queue_length_plan_and_forgetting(app: Application) -> laravel::Result<()> {
    seed(&app).await?;
    let sql = db::sqlx::AssertSqlSafe(format!("EXPLAIN QUERY PLAN {}", ingestion::QUEUE_LENGTH));
    let plan = db::default_connection()?
        .query(sql)
        .select()
        .await?
        .iter()
        .map(|r| r.try_get::<String>("detail"))
        .collect::<laravel::Result<Vec<_>>>()?
        .join(" ");
    assert!(plan.contains("SEARCH queue") && !plan.contains("SCAN queue"), "{plan}");
    hit(&app, page()).await.assert_status(202);
    assert!(ingestion::holds(SITE).await?);
    db::query!("INSERT INTO rejected_events(data,reason,created_at) VALUES ({SITE},'test',0),('other','test',0)")
        .insert()
        .await?;
    ingestion::forget(SITE).await?;
    app.assert_database_count("visits", 0).await;
    app.assert_database_count("rejected_events", 1).await;
    assert!(ingestion::holds(SITE).await?);
    Ok(())
}

#[laravel::test(app = fresh)]
async fn retry_keeps_exact_batch_and_token(app: Application) -> laravel::Result<()> {
    seed(&app).await?;
    for _ in 0..3 {
        hit(
            &app,
            json!({"k":KEY,"u":"https://example.com/é","p":{"a":"b"},"$":1.5,"cur":"USD"}),
        )
        .await
        .assert_status(202);
    }
    for _ in 0..2 {
        hit(&app, page())
            .header("user-agent", "curl/8")
            .await
            .assert_status(202);
    }
    let sink = Recorder::default();
    sink.0.lock().unwrap().fail_drops = true;
    let c = laravel::resolve::<Collector>().await?;
    assert!(sink.writer().flush(&c).await.is_err());
    let stamp = db::query!("SELECT value FROM settings WHERE name='batch_end'")
        .scalar::<String>()
        .await?
        .unwrap();
    assert_eq!(stamp.split_once('|').unwrap().0, "5");
    assert!(Uuid::parse_str(stamp.split_once('|').unwrap().1).is_ok());
    hit(&app, page()).await.assert_status(202);
    sink.0.lock().unwrap().fail_drops = false;
    let writer = sink.writer();
    assert_eq!(writer.flush(&c).await?, 5);
    assert_eq!(writer.flush(&c).await?, 1);
    assert_eq!(writer.flush(&c).await?, 0);
    let calls = sink.calls();
    assert_eq!(calls[0].table, "events");
    assert_eq!(calls[0].body, calls[2].body);
    assert_eq!(calls[0].token, calls[2].token);
    assert_eq!(calls[1].body, calls[3].body);
    let drops: Value = serde_json::from_str(&calls[3].body)?;
    assert_eq!(drops["hits"], 2);
    assert_eq!(drops["reason"], "automation");
    assert_ne!(calls[0].token, calls[4].token);
    let rows = calls[0]
        .body
        .lines()
        .map(serde_json::from_str::<Value>)
        .collect::<Result<Vec<_>, _>>()?;
    assert_eq!(rows.len(), 3);
    for e in rows {
        assert_eq!(e["pathname"], "/é");
        assert_eq!(e["props"]["a"], "b");
        assert_eq!(e["revenue"].as_f64(), Some(1.5));
    }
    assert!(!ingestion::holds(SITE).await?);
    Ok(())
}

#[laravel::test(app = fresh)]
async fn splits_bad_rows_and_bounds_quarantine(app: Application) -> laravel::Result<()> {
    seed(&app).await?;
    let c = laravel::resolve::<Collector>().await?;
    let sink = Recorder::default();
    let writer = sink.writer();
    db::query!("INSERT INTO queue(kind,data) VALUES ('event','good1'),('event','unreadable'),('event','good2')")
        .insert()
        .await?;
    assert_eq!(writer.flush(&c).await?, 3);
    let calls = sink.calls();
    let root = &calls[0].token;
    for (i, tail) in ["", "<", ">", "><", ">>"].iter().enumerate() {
        assert_eq!(calls[i].token, format!("{root}{tail}"));
    }
    assert_eq!(
        db::query!("SELECT data FROM rejected_events")
            .scalar::<String>()
            .await?
            .as_deref(),
        Some("unreadable")
    );
    db::query!(
        "WITH RECURSIVE n(i) AS (VALUES(1) UNION ALL SELECT i+1 FROM n WHERE i<20)
        INSERT INTO queue(kind,data) SELECT 'event','unreadable' FROM n"
    )
    .statement()
    .await?;
    assert!(writer.flush(&c).await.is_err());
    assert_eq!(ingestion::queue_length().await?, 20);
    app.assert_database_count("rejected_events", 1).await;
    db::query!("UPDATE queue SET data='ok' WHERE id=(SELECT min(id) FROM queue)")
        .update()
        .await?;
    db::query!(
        "WITH RECURSIVE n(i) AS (VALUES(1) UNION ALL SELECT i+1 FROM n WHERE i<9998)
        INSERT INTO rejected_events(data,reason,created_at) SELECT '', '', 0 FROM n"
    )
    .statement()
    .await?;
    assert_eq!(writer.flush(&c).await?, 20);
    app.assert_database_count("rejected_events", 10000).await;
    app.tick("ingestion.purge").await?;
    app.assert_database_count("rejected_events", 2).await;
    app.travel(30.days());
    app.tick("ingestion.purge").await?;
    app.assert_database_count("rejected_events", 0).await;
    Ok(())
}

#[laravel::test(app = fresh)]
async fn byte_and_row_limits_and_concurrent_flush(app: Application) -> laravel::Result<()> {
    seed(&app).await?;
    let c = laravel::resolve::<Collector>().await?;
    let sink = Recorder::default();
    let writer = sink.writer();
    let data = "é".repeat(2 << 20);
    for _ in 0..3 {
        db::query!("INSERT INTO queue(kind,data) VALUES ('event',{data})")
            .insert()
            .await?;
    }
    let (a, b) = tokio::join!(writer.flush(&c), writer.flush(&c));
    assert_eq!((a?, b?), (2, 1));
    assert_eq!(sink.calls().len(), 2);
    db::query!(
        "WITH RECURSIVE n(i) AS (VALUES(1) UNION ALL SELECT i+1 FROM n WHERE i<5001)
        INSERT INTO queue(kind,data) SELECT 'event','ok' FROM n"
    )
    .statement()
    .await?;
    assert_eq!(writer.flush(&c).await?, 5000);
    assert_eq!(writer.flush(&c).await?, 1);
    Ok(())
}

/// The free location database: downloads, the monthly update and the command.
mod locations {
    use std::io::Write;
    use std::path::{Path, PathBuf};

    use app::domains::ingestion::geo::{self, Geo, Place};
    use chrono::{DateTime, Utc};
    use flate2::{Compression, write::GzEncoder};
    use laravel::http::client;
    use laravel::testing::prelude::*;

    fn text(value: &str) -> Vec<u8> {
        [vec![0x40 | value.len() as u8], value.as_bytes().to_vec()].concat()
    }

    fn map(entries: &[(&str, Vec<u8>)]) -> Vec<u8> {
        let mut out = vec![0xe0 | entries.len() as u8];
        for (key, value) in entries {
            out.extend(text(key));
            out.extend(value);
        }
        out
    }

    /// A city database in MaxMind's format whose only entry covers 0.0.0.0/1.
    fn city_database() -> Vec<u8> {
        // One node of two 24-bit records: the first points at the data, the second is empty.
        let mut db = vec![0, 0, 17, 0, 0, 1];
        db.extend([0; 16]);
        db.extend(map(&[
            ("country", map(&[("iso_code", text("CA"))])),
            ("city", map(&[("names", map(&[("en", text("Toronto"))]))])),
        ]));
        db.extend(b"\xab\xcd\xefMaxMind.com");
        db.extend(map(&[
            ("binary_format_major_version", vec![0xa1, 2]),
            ("binary_format_minor_version", vec![0xa0]),
            ("build_epoch", vec![0x00, 0x02]),
            ("database_type", text("DBIP-City-Lite")),
            ("description", map(&[("en", text("A test"))])),
            ("ip_version", vec![0xa1, 4]),
            ("languages", [vec![0x01, 0x04], text("en")].concat()),
            ("node_count", vec![0xc1, 1]),
            ("record_size", vec![0xa1, 24]),
        ]));
        db
    }

    fn packed(bytes: &[u8]) -> Vec<u8> {
        let mut gz = GzEncoder::new(Vec::new(), Compression::fast());
        gz.write_all(bytes).unwrap();
        gz.finish().unwrap()
    }

    /// A folder of its own, emptied first.
    fn folder(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(name);
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn leftovers(dir: &Path) -> Vec<String> {
        std::fs::read_dir(dir)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .filter(|name| name != "city.mmdb")
            .collect()
    }

    async fn place(path: &Path) -> Place {
        let geo = Geo::new(Some(path.to_owned()));
        geo.reload().await.unwrap();
        geo.locate("1.2.3.4".parse().unwrap())
    }

    fn january() -> DateTime<Utc> {
        DateTime::parse_from_rfc3339("2026-01-31T12:00:00Z").unwrap().to_utc()
    }

    #[laravel::test]
    async fn last_months_file_is_used_until_this_months_is_out(_app: Application) -> laravel::Result<()> {
        let http = client::fake().with("dbip-city-lite-2026-01.mmdb.gz", 404).with(
            "https://download.db-ip.com/free/dbip-city-lite-2025-12.mmdb.gz",
            client::response().body(packed(&city_database())),
        );
        let dir = folder("ryvr-geo-fallback");
        let path = dir.join("city.mmdb");
        assert_eq!(geo::update(&path, january()).await?, "dbip-city-lite-2025-12");
        http.assert_sent_count(2);
        let found = place(&path).await;
        assert_eq!((found.country.as_str(), found.city.as_str()), ("CA", "Toronto"));
        assert!(leftovers(&dir).is_empty(), "{:?}", leftovers(&dir));
        Ok(())
    }

    #[laravel::test]
    async fn a_broken_download_keeps_the_working_file(_app: Application) -> laravel::Result<()> {
        let dir = folder("ryvr-geo-broken");
        let path = dir.join("city.mmdb");
        std::fs::write(&path, "the working file").unwrap();
        for answer in [
            client::response().body("not a database"),
            client::response().body(packed(b"not a database either")),
            client::response().status(500),
            client::response().status(404),
        ] {
            let _http = client::fake().with("download.db-ip.com/*", answer);
            assert!(geo::update(&path, january()).await.is_err());
            assert_eq!(std::fs::read_to_string(&path).unwrap(), "the working file");
            assert!(leftovers(&dir).is_empty(), "{:?}", leftovers(&dir));
        }
        let _http = client::fake().with("download.db-ip.com/*", client::failed_connection());
        assert!(geo::update(&path, january()).await.is_err());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "the working file");
        // A missing file is not an error: there is no location until one is downloaded.
        assert_eq!(place(&dir.join("missing.mmdb")).await, Place::default());
        Ok(())
    }

    fn updating() -> Application {
        let path = std::env::temp_dir().join("ryvr-geo-monthly").join("city.mmdb");
        app::testing::configure()
            .with_envs([
                ("RYVR_GEOIP_AUTO_UPDATE", "true".to_owned()),
                ("RYVR_GEOIP_DATABASE", path.display().to_string()),
            ])
            .create()
    }

    #[laravel::test(app = updating)]
    async fn the_database_is_kept_fresh_each_month(app: Application) -> laravel::Result<()> {
        let dir = folder("ryvr-geo-monthly");
        let path = dir.join("city.mmdb");
        let http = client::fake().with(
            "download.db-ip.com/*",
            client::response().body(packed(&city_database())),
        );
        app.tick("ingestion.locations").await?;
        http.assert_sent_count(1);
        assert_eq!(place(&path).await.country, "CA");
        app.tick("ingestion.locations").await?;
        http.assert_sent_count(1);

        // Over a month old.
        let old = std::time::SystemTime::now() - std::time::Duration::from_secs(32 * 24 * 3600);
        std::fs::File::options().write(true).open(&path)?.set_modified(old)?;
        app.tick("ingestion.locations").await?;
        http.assert_sent_count(2);
        drop(http);

        let _http = client::fake().with(
            "download.db-ip.com/*",
            client::response().body(packed(&city_database())),
        );
        app.command("ryvr:geoip-update")
            .await
            .assert_successful()
            .assert_output_contains("Installed dbip-city-lite-");
        assert_eq!(place(&path).await.city, "Toronto");
        Ok(())
    }

    #[laravel::test]
    async fn without_the_setting_nothing_is_downloaded(app: Application) -> laravel::Result<()> {
        let http = client::fake();
        app.tick("ingestion.locations").await?;
        http.assert_nothing_sent();
        app.command("ryvr:geoip-update")
            .await
            .assert_exit_code(1)
            .assert_error_output_contains("RYVR_GEOIP_DATABASE");
        http.assert_nothing_sent();
        Ok(())
    }
}
