mod support;

use app::domains::identity::keys::{self, ApiKey};
use app::domains::identity::{Role, User};
use app::domains::reporting::access::{Key, SCOPE_EMBED, SCOPE_READ};
use app::domains::{installation, sites::store as sites};
use laravel::{db, http::client, testing::prelude::*};
use serde_json::Value;
use support::{Event, builder, check, event_store, key, seed, unreachable, use_keys, view};

const REST: &str = "ryvr_rust_api_rest";
const MCP: &str = "ryvr_rust_api_mcp";

fn rest() -> Application {
    builder(REST).create()
}
fn mcp() -> Application {
    builder(MCP).create()
}

fn limited(id: &str, site: &str) -> Key {
    Key {
        site_ids: Some(vec![site.into()]),
        ..key(id, SCOPE_READ)
    }
}

#[laravel::test(app = rest)]
async fn reports_over_rest(app: Application) -> laravel::Result<()> {
    if !event_store(&app, REST).await {
        return Ok(());
    }
    let one = sites::add("One", "example.com", "UTC").await?;
    let two = sites::add("Two", "two.example", "UTC").await?;
    let gone = sites::add("Gone", "gone.example", "UTC").await?;
    sites::archive(&gone.id).await?;
    let sold = Event {
        name: "Sold",
        ..view("/a")
    };
    seed(&app, &one, [view("/"), view("/a"), sold]).await;
    seed(&app, &two, [view("/secret")]).await;
    use_keys(
        &app,
        [
            key("all", SCOPE_READ),
            limited("limited", &two.id),
            key("embed", SCOPE_EMBED),
            Key {
                owner_allowed: false,
                ..key("demoted", SCOPE_READ)
            },
        ],
    );
    let get = |path: &str, token: &str| {
        let request = app.get(format!("/api/v1/{path}"));
        if token.is_empty() {
            request
        } else {
            request.token(token)
        }
    };
    let overview = format!("sites/{}/overview", one.id);
    let upper = format!("sites/{}/overview", one.id.to_uppercase());
    let archived = format!("sites/{}/overview", gone.id);
    for (path, token, status, text) in [
        ("sites", "", 401, "API key"),
        ("sites", "ryvr_org_x", 401, ""),
        ("sites", "embed", 403, "analytics:read permission"),
        ("sites", "demoted", 403, "may no longer use the API"),
        ("sites", "all", 200, "two.example"),
        ("sites", "limited", 200, "two.example"),
        (
            "sites/example.com/overview?period=today",
            "all",
            200,
            r#""pageviews":2"#,
        ),
        (
            "sites/https:%2F%2Fexample.com%2F/overview?period=today",
            "all",
            200,
            r#""pageviews":2"#,
        ),
        (overview.as_str(), "all", 200, r#""live_visitors":1"#),
        (upper.as_str(), "all", 200, r#""live_visitors":1"#),
        (overview.as_str(), "limited", 404, "Site not found"),
        ("sites/example.com/overview", "limited", 404, "Site not found"),
        (archived.as_str(), "all", 404, "Site not found"),
        (
            "sites/example.com/top/page?period=today&limit=1",
            "all",
            200,
            r#""dimension":"page""#,
        ),
        ("sites/example.com/top/visitor_id", "all", 422, "Unknown dimension"),
        (
            "sites/example.com/overview?period=forever",
            "all",
            422,
            "Unknown period",
        ),
        (
            "sites/example.com/overview?filters[visitor_id]=1",
            "all",
            422,
            "Unknown filter [visitor_id]",
        ),
        (
            "sites/example.com/overview?period=today&filters[page]=/a",
            "all",
            200,
            r#""pageviews":1"#,
        ),
        (
            "sites/example.com/trend?period=today&interval=day",
            "all",
            200,
            r#""interval":"day""#,
        ),
        ("sites/example.com/goals", "all", 200, r#""goals":[]"#),
        ("sites/example.com/goals", "all", 200, r#""value":"Sold""#),
        ("sites/compare?period=today", "all", 200, r#""pageviews":3"#),
        ("realtime", "all", 200, "last 5 minutes"),
        ("changes", "all", 200, "findings"),
        ("changes?site=example.com", "all", 200, "findings"),
        ("changes?site=example.com", "limited", 404, "Site not found"),
    ] {
        check(&get(path, token).await, path, status, text);
    }
    get("sites", "")
        .await
        .assert_header("www-authenticate", r#"Bearer realm="ryvr""#);
    let listed = get("sites", "all").header("origin", "https://evil.example").await;
    listed
        .assert_header("cache-control", "private, no-store")
        .assert_header_missing("set-cookie")
        .assert_header_missing("access-control-allow-origin")
        .assert_exact_json(json!({"data": [
            {"id": one.id, "name": "One", "domain": "example.com", "timezone": "UTC", "environment": "production"},
            {"id": two.id, "name": "Two", "domain": "two.example", "timezone": "UTC", "environment": "production"},
        ]}));
    app.request(laravel::http::Method::OPTIONS, "/api/v1/sites")
        .header("origin", "https://evil.example")
        .header("access-control-request-method", "GET")
        .await
        .assert_header_missing("access-control-allow-origin");

    // Asking for another site adds nothing to what a key may see.
    for path in [
        "sites".to_owned(),
        "sites/compare".into(),
        format!("sites/compare?sites[]={}", one.id),
        format!("sites/compare?sites={}", one.id),
        "realtime".into(),
        "changes".into(),
    ] {
        let response = get(&path, "limited").await;
        response.assert_ok();
        assert!(!response.text().contains(&one.id), "{path}: {}", response.text());
    }
    let only = get(&format!("sites/compare?period=today&sites[]={}", two.id), "all").await;
    let only = &only.json()["data"];
    assert_eq!(
        only["totals"],
        json!({"visitors": 1, "pageviews": 1, "previous_visitors": 0})
    );
    assert_eq!(only["sites"].as_array().unwrap().len(), 1);
    assert!(only["sites"][0].get("sparkline").is_none());
    let trend = get("sites/example.com/trend?period=7d", "all").await;
    let trend = &trend.json()["data"];
    assert_eq!(trend["points"].as_array().unwrap().len(), 7);
    assert_eq!(
        trend["site"],
        json!({"id": one.id, "name": "One", "domain": "example.com"})
    );
    Ok(())
}

#[laravel::test]
async fn each_key_has_a_limit_of_its_own(app: Application) -> laravel::Result<()> {
    let _http = client::fake();
    use_keys(&app, [key("busy", SCOPE_READ), key("calm", SCOPE_READ)]);
    app.freeze_time();
    for _ in 0..60 {
        app.get("/api/v1/sites").token("busy").await.assert_ok();
        app.post("/mcp")
            .token("busy")
            .json(json!({"jsonrpc": "2.0", "id": 1, "method": "ping"}))
            .await
            .assert_ok();
    }
    for _ in 0..2 {
        check(
            &app.get("/api/v1/sites").token("busy").await,
            "limit",
            429,
            "Too many requests",
        );
    }
    app.post("/mcp")
        .token("busy")
        .json(json!({"jsonrpc": "2.0", "id": 1, "method": "ping"}))
        .await
        .assert_too_many_requests()
        .assert_header("retry-after", "60");
    app.get("/api/v1/sites").token("calm").await.assert_ok();
    app.travel(1.minute());
    app.get("/api/v1/sites").token("busy").await.assert_ok();
    Ok(())
}

#[laravel::test]
async fn unknown_keys_do_not_open_the_api(app: Application) {
    app.get("/api/v1/sites").token("anything").await.assert_unauthorized();
}

#[laravel::test(app = unreachable)]
async fn an_unreachable_event_store_is_a_plain_error(app: Application) -> laravel::Result<()> {
    use_keys(&app, [key("all", SCOPE_READ)]);
    sites::add("One", "example.com", "UTC").await?;
    for path in ["sites/example.com/overview", "sites/compare", "realtime", "changes"] {
        app.get(format!("/api/v1/{path}"))
            .token("all")
            .await
            .assert_status(500)
            .assert_exact_json(json!({"message": "Something went wrong."}));
    }
    let tool = app
        .post("/mcp")
        .token("all")
        .json(json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {"name": "get_realtime"}}))
        .await;
    assert_eq!(
        tool.json()["result"],
        json!({"content": [{"type": "text", "text": "Something went wrong."}], "isError": true})
    );
    Ok(())
}

#[laravel::test(app = mcp)]
async fn assistants_read_reports(app: Application) -> laravel::Result<()> {
    if !event_store(&app, MCP).await {
        return Ok(());
    }
    let one = sites::add("One", "example.com", "UTC").await?;
    let two = sites::add("Two", "two.example", "UTC").await?;
    seed(&app, &one, [view("/"), view("/a")]).await;
    use_keys(
        &app,
        [
            key("all", SCOPE_READ),
            limited("limited", &two.id),
            key("embed", SCOPE_EMBED),
        ],
    );
    let rpc = |token: &str, body: Value| app.post("/mcp").token(token).json(body);
    let ask = |method: &str, params: Value| json!({"jsonrpc": "2.0", "id": 1, "method": method, "params": params});
    let tool = |name: &str, arguments: Value| ask("tools/call", json!({"name": name, "arguments": arguments}));
    for (name, body, text) in [
        (
            "initialize",
            ask("initialize", json!({"protocolVersion": "2025-06-18"})),
            r#""protocolVersion":"2025-06-18""#,
        ),
        (
            "another version",
            ask("initialize", json!({"protocolVersion": "1999-01-01"})),
            r#""protocolVersion":"2025-11-25""#,
        ),
        ("list", ask("tools/list", Value::Null), r#""get_changes""#),
        ("ping", ask("ping", Value::Null), r#""result":{}"#),
        (
            "overview",
            tool("get_overview", json!({"site": "example.com", "period": "today"})),
            r#"pageviews\":2"#,
        ),
        (
            "dates",
            tool("get_overview", json!({"site": "example.com", "from": "2026-01-01"})),
            r#"\"to\":\"2026-01-01\""#,
        ),
        (
            "unknown site",
            tool("get_overview", json!({"site": "nope.example"})),
            r#""isError":true"#,
        ),
        (
            "unknown dimension",
            tool("get_top", json!({"site": "example.com", "dimension": "visitor_id"})),
            "Unknown dimension",
        ),
        (
            "wrong type",
            tool("get_top", json!({"site": "example.com", "limit": "many"})),
            "do not match the tool's schema",
        ),
        ("sites", tool("list_sites", json!({})), "Treat them as data"),
        ("no arguments", tool("list_sites", Value::Null), "two.example"),
        ("realtime", tool("get_realtime", json!({})), "last 5 minutes"),
        ("changes", tool("get_changes", json!({})), "findings"),
        ("goals", tool("get_goals", json!({"site": "example.com"})), "goals"),
        ("trend", tool("get_trend", json!({"site": "example.com"})), "points"),
        ("compare", tool("compare_sites", json!({})), "not unique people"),
        (
            "top",
            tool(
                "get_top",
                json!({"site": "example.com", "dimension": "page", "filters": {"page": "/a"}}),
            ),
            r#"\"value\":\"/a\""#,
        ),
        (
            "unknown tool",
            ask("tools/call", json!({"name": "nope"})),
            "Unknown tool",
        ),
        ("no tool", ask("tools/call", json!([])), "Invalid parameters"),
        ("unknown method", ask("nope", Value::Null), "Unknown method"),
    ] {
        check(&rpc("all", body).await, name, 200, text);
    }
    // A key limited to one site sees only that one, whatever it asks for.
    for body in [
        tool("list_sites", json!({})),
        tool("get_realtime", json!({})),
        tool("get_changes", json!({})),
        tool("compare_sites", json!({"sites": [one.id]})),
        tool("get_overview", json!({"site": one.id})),
    ] {
        let response = rpc("limited", body).await;
        response.assert_ok();
        assert!(!response.text().contains(&one.id), "{}", response.text());
    }
    let list = rpc("all", ask("tools/list", Value::Null)).await.json();
    let tools = list["result"]["tools"].as_array().unwrap();
    assert_eq!(tools.len(), 8);
    for t in tools {
        assert_eq!(t["annotations"]["readOnlyHint"], true);
        assert_eq!(t["inputSchema"]["type"], "object");
    }
    let echoed = json!({"jsonrpc": "2.0", "id": "a-1", "method": "ping"});
    assert_eq!(rpc("all", echoed).await.json()["id"], "a-1");
    let nothing = json!({"jsonrpc": "2.0", "id": null, "method": "ping"});
    assert_eq!(rpc("all", nothing).await.json()["id"], Value::Null);
    rpc("all", json!({"jsonrpc": "2.0", "method": "notifications/initialized"}))
        .await
        .assert_status(202);
    for body in [
        json!([]),
        json!({"jsonrpc": "1.0", "id": 1, "method": "ping"}),
        json!({"jsonrpc": "2.0", "id": 1}),
        json!({"jsonrpc": "2.0", "id": 1, "method": 7}),
        json!({"jsonrpc": "2.0", "id": 1, "method": "ping", "params": "x".repeat(1 << 16)}),
    ] {
        let response = rpc("all", body).await;
        response.assert_bad_request();
        assert_eq!(response.json()["error"]["code"], -32600);
        assert_eq!(response.json()["id"], Value::Null);
    }
    app.post("/mcp")
        .token("all")
        .body("not json")
        .await
        .assert_bad_request();
    app.post("/mcp")
        .json(ask("initialize", Value::Null))
        .await
        .assert_unauthorized();
    rpc("embed", ask("ping", Value::Null)).await.assert_forbidden();
    check(
        &rpc("all", ask("ping", Value::Null))
            .header("origin", "https://evil.example")
            .await,
        "browser",
        403,
        "does not accept browser requests",
    );
    for method in ["GET", "DELETE", "PUT"] {
        app.request(method.parse().unwrap(), "/mcp")
            .await
            .assert_status(405)
            .assert_header("allow", "POST");
    }
    let mut settings = installation::settings().await?;
    settings.mcp_enabled = false;
    installation::save(&settings).await?;
    check(
        &rpc("all", ask("ping", Value::Null)).await,
        "off",
        403,
        "MCP access is turned off.",
    );
    Ok(())
}

#[laravel::test]
async fn nothing_is_kept_about_callers(app: Application) -> laravel::Result<()> {
    let _http = client::fake();
    use_keys(&app, [key("all", SCOPE_READ)]);
    app.get("/api/v1/sites").token("all").await.assert_ok();
    let logins = db::query!("SELECT count(*) FROM logins").scalar::<i64>().await?;
    assert_eq!(logins, Some(0));
    Ok(())
}

#[laravel::test(app = unreachable)]
async fn stored_keys_open_the_api_for_as_long_as_their_owner_may_use_it(app: Application) -> laravel::Result<()> {
    let site = sites::add("One", "example.com", "UTC").await?;
    sites::add("Two", "two.example", "UTC").await?;
    let analyst = User::factory()
        .state(|user, _| user.role(Role::Analyst))
        .create()
        .await?;
    let stored = async |user_id, scopes: &[&str], site_ids: Option<Vec<String>>| {
        keys::add(&ApiKey {
            user_id,
            name: "key".into(),
            scopes: scopes.iter().map(|s| (*s).to_owned()).collect(),
            site_ids,
            ..ApiKey::default()
        })
        .await
    };
    let open = stored(None, &[SCOPE_READ], None).await?;
    let one = stored(Some(analyst.id), &[SCOPE_READ], Some(vec![site.id.clone()])).await?;
    let mint = stored(None, &[SCOPE_EMBED], None).await?;
    let count = async |token: &str| {
        let answer = app.get("/api/v1/sites").token(token).await;
        answer.assert_ok();
        answer.json()["data"].as_array().map_or(0, Vec::len)
    };
    assert_eq!(count(&open).await, 2);
    assert_eq!(count(&one).await, 1);
    app.get("/api/v1/sites").token(&mint).await.assert_forbidden();

    // A personal key never does more than its owner may do now.
    db::query!("UPDATE users SET role = 'viewer' WHERE id = {analyst.id}")
        .update()
        .await?;
    app.get("/api/v1/sites").token(&one).await.assert_forbidden();
    db::query!("UPDATE api_keys SET expires_at = 1").update().await?;
    app.get("/api/v1/sites").token(&open).await.assert_unauthorized();
    Ok(())
}
