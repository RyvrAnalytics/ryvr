mod support;

use std::collections::BTreeSet;

use app::domains::identity::Role;
use app::domains::ingestion;
use app::domains::sites::{goals, store as sites};
use app::platform::clickhouse::{Client, Params};
use laravel::{db, http::client, testing::prelude::*};
use serde_json::Value;
use support::{Event, builder, check, event_store, member, page_of, recreate, seed, unreachable, view};

const DASHBOARD: &str = "ryvr_test_pages_dashboard";
const OVERVIEW: &str = "ryvr_test_pages_overview";
const EXPORT: &str = "ryvr_test_pages_export";
const DEMO: &str = "ryvr_test_pages_demo";
const MIGRATE: &str = "ryvr_test_pages_migrate";
const HEALTH: &str = "ryvr_test_pages_health";

fn dashboard() -> Application {
    builder(DASHBOARD).create()
}
fn overview() -> Application {
    builder(OVERVIEW).create()
}
fn exporting() -> Application {
    builder(EXPORT).create()
}
fn demo() -> Application {
    builder(DEMO).create()
}
fn migrating() -> Application {
    builder(MIGRATE).create()
}

fn props(page: &Value) -> BTreeSet<&str> {
    let shared = [
        "name",
        "locale",
        "strings",
        "auth",
        "workspace",
        "rail",
        "once",
        "errors",
        "head",
    ];
    let all = page["props"].as_object().unwrap().keys().map(String::as_str);
    all.filter(|name| !shared.contains(name)).collect()
}

#[laravel::test(app = dashboard)]
async fn a_site_starts_with_its_snippet_and_then_shows_its_numbers(app: Application) -> laravel::Result<()> {
    if !event_store(&app, DASHBOARD).await {
        return Ok(());
    }
    let owner = member(Role::Owner).await?;
    let viewer = member(Role::Viewer).await?;
    let site = sites::add("Site", "example.com", "America/Edmonton").await?;
    goals::add_goal(&goals::Goal {
        id: String::new(),
        site: site.id.clone(),
        name: "Saw pricing".into(),
        kind: "pageview".into(),
        value: "/pricing".into(),
    })
    .await?;
    let other = sites::add("Other", "other.example", "UTC").await?;
    let path = format!("/sites/{}", site.id);
    let first = page_of(&app.get(&path).acting_as(&owner).await);
    assert_eq!(first["component"], "sites/Show");
    let snippet = first["props"]["setup"]["snippet"].as_str().unwrap();
    assert!(
        snippet.contains("/r.js\"") && snippet.contains(&site.ingest_key),
        "{snippet}"
    );
    assert_eq!(first["props"]["summary"]["visits"], 0);
    assert_eq!(first["props"]["series"].as_array().unwrap().len(), 30);
    let seen = page_of(&app.get(&path).acting_as(&viewer).await);
    assert_eq!(seen["props"]["setup"], json!({"snippet": null}));
    let live = format!("{path}/realtime");
    app.get(format!("/sites/{}/realtime", other.id))
        .acting_as(&viewer)
        .await
        .assert_ok()
        .assert_exact_json(json!({"live": 0, "hasData": false}));

    let signup = Event {
        name: "Signup",
        more: json!({"props": {"plan": "pro"}}),
        ..view("/pricing")
    };
    seed(&app, &site, [view("/"), view("/pricing"), view("/pricing"), signup]).await;
    let page = page_of(&app.get(format!("{path}?period=today")).acting_as(&owner).await);
    let p = &page["props"];
    assert_eq!(
        props(&page),
        BTreeSet::from([
            "site",
            "query",
            "summary",
            "previous",
            "series",
            "channels",
            "panels",
            "panelTabs",
            "events",
            "goals",
            "drops",
            "live",
            "currents",
            "flows",
            "setup"
        ])
    );
    assert_eq!(p["setup"], Value::Null);
    assert_eq!(p["summary"]["pageviews"], 3);
    assert_eq!(p["summary"]["visitors"], 1);
    assert_eq!(p["previous"]["pageviews"], 0);
    assert_eq!(p["live"], 1);
    assert_eq!(
        p["site"],
        json!({"id": site.id, "name": "Site", "domain": "example.com", "timezone": "America/Edmonton",
            "canManage": true, "canExport": true, "canManageGoals": true})
    );
    assert_eq!(p["query"]["period"], "today");
    assert_eq!(p["query"]["interval"], "hour");
    assert_eq!(p["query"]["timezone"], "America/Edmonton");
    assert_eq!(p["query"]["filters"], json!({}));
    assert!(
        p["series"]
            .as_array()
            .unwrap()
            .iter()
            .all(|point| point["previous"]["bucket"].is_string())
    );
    assert_eq!(p["panels"]["pages"][0]["value"], "/pricing");
    assert_eq!(p["panelTabs"]["pages"], json!(["page", "entry_page", "exit_page"]));
    assert_eq!(p["goals"][0]["visitors"], 1);
    assert_eq!(p["events"][0]["value"], "Signup");
    assert_eq!(p["flows"]["nodes"]["pages"][0]["name"], "/");
    let partial = app.get(format!("{path}?period=today")).acting_as(&owner).await;
    let partial = partial.assert_inertia().reload_only(&["summary"]).await;
    let partial = serde_json::to_value(partial.page())?;
    assert_eq!(partial["props"]["summary"]["pageviews"], 3);
    assert!(partial["props"].get("series").is_none());

    // Filters come from the address; unknown ones are ignored.
    let filtered = format!("{path}?period=today&f[page]=/pricing&f[visitor_id]=1&f[country]=");
    let filtered = page_of(&app.get(&filtered).acting_as(&owner).await);
    assert_eq!(filtered["props"]["query"]["filters"], json!({"page": "/pricing"}));
    assert_eq!(filtered["props"]["summary"]["pageviews"], 2);
    let strange = page_of(&app.get(format!("{path}?period=forever")).acting_as(&owner).await);
    assert_eq!(strange["props"]["query"]["period"], "30d");
    let custom = format!("{path}?period=custom&from=2026-01-05&to=2026-01-09");
    let custom = page_of(&app.get(&custom).acting_as(&owner).await);
    assert_eq!(custom["props"]["query"]["from"], "2026-01-05");
    assert_eq!(custom["props"]["query"]["to"], "2026-01-09");
    assert_eq!(custom["props"]["series"].as_array().unwrap().len(), 5);
    app.get(format!("{path}?f[page]=%FF"))
        .acting_as(&owner)
        .await
        .assert_bad_request();

    let breakdown = |query: &str| {
        app.get(format!("{path}/breakdown?period=today&{query}"))
            .acting_as(&viewer)
            .header("accept", "application/json")
    };
    breakdown("dimension=page&limit=1")
        .await
        .assert_json_count_at("rows", 1)
        .assert_json_path("rows.0.value", "/pricing");
    let values: BTreeSet<String> = breakdown("dimension=page").await.json()["rows"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| row["value"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(values, BTreeSet::from(["/".to_owned(), "/pricing".to_owned()]));
    breakdown("event=Signup&property=nope")
        .await
        .assert_exact_json(json!({"keys": ["plan"], "property": "plan",
            "rows": [{"value": "pro", "visitors": 1, "events": 1}]}));
    breakdown("event=Nothing")
        .await
        .assert_exact_json(json!({"keys": [], "property": "", "rows": []}));
    check(
        &breakdown("dimension=visitor_id").await,
        "dimension",
        422,
        "Unknown dimension.",
    );
    app.get(&live)
        .acting_as(&viewer)
        .await
        .assert_exact_json(json!({"live": 1, "hasData": true}));

    let now = format!("{path}/now");
    let page = page_of(&app.get(&now).acting_as(&viewer).await);
    assert_eq!(page["component"], "sites/Now");
    assert_eq!(props(&page), BTreeSet::from(["site", "now"]));
    assert_eq!(page["props"]["now"]["online"], 1);
    assert_eq!(page["props"]["now"]["minutes"].as_array().unwrap().len(), 30);
    let data = app
        .get(&now)
        .acting_as(&viewer)
        .header("accept", "application/json")
        .await;
    assert_eq!(data.json()["pages"].as_array().unwrap().len(), 2);

    for unknown in ["01960000-0000-7000-8000-000000000000", "nope"] {
        for page in ["", "/now", "/realtime", "/breakdown", "/export"] {
            app.get(format!("/sites/{unknown}{page}"))
                .acting_as(&owner)
                .await
                .assert_not_found();
        }
    }
    sites::archive(&site.id).await?;
    for page in ["", "/now", "/realtime", "/breakdown?dimension=page", "/export"] {
        app.get(format!("{path}{page}"))
            .acting_as(&owner)
            .await
            .assert_not_found();
    }
    Ok(())
}

#[laravel::test(app = overview)]
async fn every_site_is_listed_with_its_numbers(app: Application) -> laravel::Result<()> {
    if !event_store(&app, OVERVIEW).await {
        return Ok(());
    }
    let owner = member(Role::Owner).await?;
    let viewer = member(Role::Viewer).await?;
    app.get("/sites").acting_as(&owner).await.assert_redirect_to("/start");
    let empty = page_of(&app.get("/sites").acting_as(&viewer).await);
    assert_eq!(empty["component"], "sites/Index");
    assert_eq!(empty["props"]["sites"], json!([]));
    assert_eq!(empty["props"]["canCreate"], false);

    let one = sites::add("One", "one.example", "UTC").await?;
    let two = sites::add("Two", "two.example", "UTC").await?;
    let gone = sites::add("Gone", "gone.example", "UTC").await?;
    sites::archive(&gone.id).await?;
    seed(&app, &one, [view("/"), view("/a")]).await;
    seed(&app, &gone, [view("/")]).await;
    let page = page_of(&app.get("/sites?period=7d").acting_as(&owner).await);
    assert_eq!(
        props(&page),
        BTreeSet::from(["query", "sites", "canCreate", "currents", "days"])
    );
    let p = &page["props"];
    assert_eq!(p["days"].as_array().unwrap().len(), 7);
    assert_eq!(p["canCreate"], true);
    assert_eq!(p["sites"].as_array().unwrap().len(), 2);
    assert_eq!(p["sites"][0]["id"], one.id);
    assert_eq!(p["sites"][0]["environment"], "production");
    assert_eq!(p["sites"][0]["pageviews"], 2);
    assert_eq!(p["sites"][0]["live"], 1);
    assert_eq!(p["sites"][0]["previous_visitors"], 0);
    assert_eq!(p["sites"][0]["sparkline"].as_array().unwrap().len(), 7);
    assert_eq!(p["sites"][1]["id"], two.id);
    assert_eq!(p["sites"][1]["visitors"], 0);
    assert!(!page.to_string().contains(&gone.id));
    let refreshed = app.get("/sites?period=7d").acting_as(&owner).await;
    let refreshed = refreshed.assert_inertia().reload_only(&["sites", "rail"]).await;
    let refreshed = serde_json::to_value(refreshed.page())?;
    assert_eq!(refreshed["props"]["rail"].as_array().unwrap().len(), 2);
    assert!(refreshed["props"].get("currents").is_none());
    Ok(())
}

#[laravel::test]
async fn the_dashboard_needs_an_account(app: Application) -> laravel::Result<()> {
    let _http = client::fake();
    let viewer = member(Role::Viewer).await?;
    let site = sites::add("Site", "example.com", "UTC").await?;
    for page in ["", "/now", "/realtime", "/breakdown?dimension=page", "/export"] {
        let path = format!("/sites/{}{page}", site.id);
        app.get(&path).await.assert_redirect_to("/login");
        app.get(&path).acting_as(&viewer).await.assert_ok();
    }
    app.get("/icons/example.com").await.assert_redirect_to("/login");
    Ok(())
}

#[laravel::test(app = unreachable)]
async fn an_unreachable_event_store_gives_an_error_page(app: Application) -> laravel::Result<()> {
    let owner = member(Role::Owner).await?;
    let site = sites::add("Site", "example.com", "UTC").await?;
    for page in ["", "/now", "/realtime", "/breakdown?dimension=page", "/export"] {
        let response = app
            .get(format!("/sites/{}{page}", site.id))
            .acting_as(&owner)
            .header("accept", "application/json")
            .await;
        response.assert_internal_server_error();
        assert!(!response.text().contains("127.0.0.1:1"), "{}", response.text());
        let error = format!("{:#}", response.error().unwrap());
        assert!(error.contains("event store") && !error.contains("127.0.0.1"), "{error}");
    }
    app.get("/sites").acting_as(&owner).await.assert_internal_server_error();
    // Settings stay reachable.
    app.get(format!("/sites/{}/settings", site.id))
        .acting_as(&owner)
        .await
        .assert_ok();
    Ok(())
}

#[laravel::test(app = exporting)]
async fn exports_are_safe_to_open(app: Application) -> laravel::Result<()> {
    if !event_store(&app, EXPORT).await {
        return Ok(());
    }
    let viewer = member(Role::Viewer).await?;
    let other = member(Role::Viewer).await?;
    let site = sites::add("Harbor  Coffee!", "example.com", "UTC").await?;
    let formula = Event {
        name: "=HYPERLINK(1)",
        visitor: 987_654_321,
        more: json!({"referrer_domain": "@evil", "props": {"a": "b, \"c\""}}),
        ..view("/x")
    };
    seed(&app, &site, [view("/"), view("/pricing"), formula]).await;
    let path = format!("/sites/{}/export?period=custom&from=2026-01-01&to=2030-01-01", site.id);
    let response = app.get(&path).acting_as(&viewer).await;
    response
        .assert_ok()
        .assert_header("content-type", "text/csv; charset=utf-8")
        .assert_header_contains(
            "content-disposition",
            r#"attachment; filename="harbor-coffee-2026-01-01-to-2030-01-01.csv""#,
        );
    let csv = response.text();
    assert_eq!(csv.lines().count(), 4, "{csv}");
    assert_eq!(
        csv.lines().next().unwrap(),
        "time,name,hostname,pathname,referrer_domain,channel,utm_source,utm_medium,utm_campaign,country,region,city,\
        browser,os,device,language,props,revenue,currency"
    );
    assert!(
        csv.contains(",'=HYPERLINK(1),") && csv.contains(",'@evil,") && csv.contains(r#","{""a"":"#),
        "{csv}"
    );
    assert!(!csv.contains("987654321"), "{csv}");
    let filtered = app.get(format!("{path}&f[page]=/pricing")).acting_as(&viewer).await;
    assert_eq!(filtered.text().lines().count(), 2);
    for _ in 0..8 {
        app.get(&path).acting_as(&viewer).await.assert_ok();
    }
    app.get(&path)
        .acting_as(&viewer)
        .await
        .assert_too_many_requests()
        .assert_header("retry-after", "60");
    app.get(&path).acting_as(&other).await.assert_ok();
    Ok(())
}

#[laravel::test(app = demo)]
async fn the_demo_only_fills_an_empty_install(app: Application) -> laravel::Result<()> {
    if !recreate(DEMO).await {
        return Ok(());
    }
    app.command("ryvr:demo")
        .await
        .assert_successful()
        .assert_output_contains("Harbor Coffee")
        .assert_output_contains("alex@northwind.test");
    app.command("ryvr:demo")
        .await
        .assert_failed()
        .assert_error_output_contains("already has accounts");
    app.assert_database_count("users", 4).await;
    let signed_in = app
        .post("/login")
        .form([("email", "alex@northwind.test"), ("password", "northwind-demo")])
        .await;
    signed_in.assert_redirect_to("/sites");
    let page = page_of(&app.get("/sites").with_cookies_from(&signed_in).await);
    let listed = page["props"]["sites"].as_array().unwrap().clone();
    assert_eq!(listed.len(), 4);
    for site in &listed {
        assert!(site["visitors"].as_i64().unwrap() > 100, "{site}");
        assert!(site["live"].as_i64().unwrap() > 0, "{site}");
    }
    let main = sites::active()
        .await?
        .into_iter()
        .find(|s| s.name == "Northwind")
        .unwrap();
    let show = page_of(
        &app.get(format!("/sites/{}", main.id))
            .with_cookies_from(&signed_in)
            .await,
    );
    let p = &show["props"];
    assert_eq!(p["goals"].as_array().unwrap().len(), 2);
    assert!(p["drops"]["bot"].as_i64().unwrap() > 0);
    assert!(p["channels"].as_array().unwrap().len() > 4, "{}", p["channels"]);
    assert_eq!(p["events"].as_array().unwrap().len(), 2);
    assert!(p["previous"]["visitors"].as_i64().unwrap() > 1000);
    Ok(())
}

#[laravel::test(app = migrating)]
async fn a_command_updates_the_event_store(app: Application) -> laravel::Result<()> {
    if !recreate(MIGRATE).await {
        return Ok(());
    }
    app.command("ryvr:migrate")
        .await
        .assert_successful()
        .assert_output_contains("applied 0001_create_events");
    app.command("ryvr:migrate")
        .await
        .assert_successful()
        .assert_output_contains("up to date");
    let events = app.resolve::<Client>().await;
    assert_eq!(
        events
            .exec("SELECT count() FROM events", &Params::new())
            .await
            .unwrap()
            .trim(),
        "0"
    );
    Ok(())
}

#[laravel::test(app = unreachable)]
async fn the_server_does_not_start_without_its_event_store(app: Application) {
    for command in ["ryvr:migrate", "serve --port 1"] {
        let output = app.command(command).await;
        output
            .assert_failed()
            .assert_error_output_contains("The event store did not answer")
            .assert_error_output_missing("127.0.0.1:1");
    }
}

fn watched() -> Application {
    builder(HEALTH)
        .with_envs([("RYVR_HEALTH_TOKEN", "secret"), ("RYVR_TRUSTED_PROXIES", "127.0.0.1")])
        .create()
}

#[laravel::test(app = watched)]
async fn health_shows_details_to_few(app: Application) -> laravel::Result<()> {
    let up = recreate(HEALTH).await;
    let (code, public, full) = if up {
        (200, "ok", "ok")
    } else {
        (503, "error", "degraded")
    };
    for (name, ip, token, forwarded, details) in [
        ("public", [203, 0, 113, 5], "", "", false),
        ("loopback", [127, 0, 0, 1], "", "", true),
        ("proxied loopback", [127, 0, 0, 1], "", "203.0.113.5", false),
        ("proxied as loopback", [127, 0, 0, 1], "", "127.0.0.1", false),
        ("untrusted loopback", [127, 0, 0, 2], "", "", false),
        ("claims loopback", [203, 0, 113, 5], "", "127.0.0.1", false),
        ("token", [203, 0, 113, 5], "secret", "", true),
        ("token over a proxy", [127, 0, 0, 1], "secret", "203.0.113.5", true),
        ("wrong token", [203, 0, 113, 5], "nope", "", false),
    ] {
        let mut request = app.get("/health").with_ip(ip);
        if !token.is_empty() {
            request = request.token(token);
        }
        if !forwarded.is_empty() {
            request = request.header("x-forwarded-for", forwarded);
        }
        let response = request.await;
        let status = if details { full } else { public };
        assert_eq!(response.status().as_u16(), code, "{name}");
        response
            .assert_header("cache-control", "no-store")
            .assert_header_missing("set-cookie");
        let body = response.json();
        assert_eq!(body["status"], status, "{name}");
        if details {
            assert_eq!(
                body["checks"],
                json!({"clickhouse": up, "database": true, "ingest_writer": true}),
                "{name}"
            );
        } else {
            assert!(body.get("checks").is_none(), "{name}");
        }
    }
    let forwarded = app
        .get("/health")
        .with_ip([127, 0, 0, 1])
        .header("forwarded", "for=x")
        .await;
    assert!(forwarded.json().get("checks").is_none());
    // The length comes from the ends of the queue, so a long one costs no more to check.
    for id in [1, 50_000] {
        db::query!("INSERT INTO queue (id, kind, data) VALUES ({id}, 'event', '{{}}')")
            .insert()
            .await?;
    }
    assert_eq!(ingestion::queue_length().await?, 50_000);
    let behind = app.get("/health").token("secret").await;
    behind.assert_status(503);
    assert_eq!(behind.json()["checks"]["ingest_writer"], false);
    Ok(())
}

#[laravel::test(app = unreachable)]
async fn health_without_the_event_store(app: Application) {
    app.get("/health")
        .with_ip([203, 0, 113, 5])
        .await
        .assert_status(503)
        .assert_exact_json(json!({"status": "error"}));
    // Nobody is local while forwarding headers cannot be seen.
    app.get("/health")
        .with_ip([127, 0, 0, 1])
        .await
        .assert_status(503)
        .assert_exact_json(json!({"status": "error"}));
}

#[laravel::test]
async fn icons_are_fetched_once_and_only_images_are_served(app: Application) -> laravel::Result<()> {
    let viewer = member(Role::Viewer).await?;
    let big = vec![b'x'; 100_001];
    let http = client::fake()
        .with(
            "https://png.example/favicon.ico",
            client::response().body(b"\x89PNG\r\n\x1a\n".to_vec()),
        )
        .with(
            "https://www.bare.example/favicon.ico",
            client::response().body(b"GIF89a".to_vec()),
        )
        .with(
            "https://html.example/favicon.ico",
            client::response()
                .header("content-type", "image/png")
                .body(b"<script>alert(1)</script>".to_vec()),
        )
        .with(
            "https://big.example/favicon.ico",
            client::response().body([b"\x89PNG".to_vec(), big].concat()),
        )
        .with(
            "https://moved.example/favicon.ico",
            client::response()
                .status(302)
                .header("location", "http://169.254.169.254/")
                .body(b"\x89PNG".to_vec()),
        )
        .with("*", 404);
    let icon = |host: &str| app.get(format!("/icons/{host}")).acting_as(&viewer);
    for _ in 0..2 {
        icon("PNG.example.")
            .await
            .assert_ok()
            .assert_header("content-type", "image/png")
            .assert_header("cache-control", "private, max-age=604800")
            .assert_header("content-security-policy", "default-src 'none'");
    }
    http.assert_sent_count(1);
    icon("bare.example")
        .await
        .assert_ok()
        .assert_header("content-type", "image/gif");
    for host in ["html.example", "big.example", "moved.example", "none.example"] {
        let before = http.recorded().len();
        icon(host)
            .await
            .assert_not_found()
            .assert_header("cache-control", "private, max-age=86400");
        assert_eq!(http.recorded().len(), before + 2, "{host}");
    }
    let before = http.recorded().len();
    for host in [
        "localhost",
        "127.0.0.1",
        "169.254.169.254",
        "[::1]",
        "a.example:8080",
        "user@a.example",
    ] {
        icon(host).await.assert_not_found();
    }
    assert_eq!(http.recorded().len(), before, "a name that is not a host was fetched");
    Ok(())
}
