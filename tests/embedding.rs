mod support;

use app::domains::embedding::store::{self, Limits, NewKey};
use app::domains::identity::Role;
use app::domains::reporting::access::{Key, SCOPE_EMBED, SCOPE_READ};
use app::domains::sites::store as sites;
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use chrono::{DateTime, Utc};
use hmac::{Hmac, KeyInit, Mac};
use laravel::http::{Method, client};
use laravel::testing::{TestRequest, TestResponse, prelude::*};
use laravel::{db, http};
use serde_json::Value;
use sha2::Sha256;
use support::{builder, check, event_store, key, member, page_of, seed, unreachable, use_keys, view};

const EMBEDS: &str = "ryvr_test_embed_widgets";
const REALTIME: &str = "ryvr_test_embed_realtime";
const ORIGIN: &str = "https://app.customer.example";

fn embeds() -> Application {
    builder(EMBEDS).create()
}
fn realtime() -> Application {
    builder(REALTIME).create()
}

fn limits() -> Limits {
    Limits {
        name: "k".into(),
        origins: vec!["https://*.customer.example".into()],
        site_ids: None,
        widgets: ["kpi", "trend", "top_pages", "top_sources", "realtime"]
            .map(String::from)
            .to_vec(),
        max_ttl: 600,
    }
}

fn raw_token(secret: &str, head: &str, body: &str) -> String {
    let input = format!("{}.{}", URL_SAFE_NO_PAD.encode(head), URL_SAFE_NO_PAD.encode(body));
    let mut mac = Hmac::<Sha256>::new_from_slice(secret.as_bytes()).unwrap();
    mac.update(input.as_bytes());
    format!("{input}.{}", URL_SAFE_NO_PAD.encode(mac.finalize().into_bytes()))
}

fn token(k: &NewKey, body: &Value) -> String {
    let head = json!({"alg": "HS256", "typ": "JWT", "kid": k.public_id});
    raw_token(&k.secret, &head.to_string(), &body.to_string())
}

fn now() -> i64 {
    Utc::now().timestamp()
}

fn claims(k: &NewKey, site: &str) -> Value {
    json!({"iss": k.public_id, "aud": "ryvr:embed", "iat": now(), "exp": now() + 300, "jti": "abcdefgh",
        "ryvr": {"sites": [site], "widgets": ["kpi"], "origins": [ORIGIN]}})
}

fn data(app: &Application, kid: &str, path: &str, token: &str) -> TestRequest {
    let request = app.get(format!("/embed/v1/{kid}/{path}")).header("origin", ORIGIN);
    if token.is_empty() {
        request
    } else {
        request.token(token)
    }
}

fn code(response: &TestResponse) -> String {
    response.json()["error"]["code"].as_str().unwrap_or_default().to_owned()
}

#[laravel::test]
async fn times_and_claims_are_checked(app: Application) -> laravel::Result<()> {
    let _http = client::fake();
    let site = sites::add("Site", "example.com", "UTC").await?;
    let other = sites::add("Other", "other.example", "UTC").await?;
    let archived = sites::add("Archived", "archived.example", "UTC").await?;
    sites::archive(&archived.id).await?;
    let k = store::add(
        &Limits {
            max_ttl: 300,
            site_ids: Some(vec![site.id.clone(), archived.id.clone()]),
            widgets: vec!["kpi".into()],
            ..limits()
        },
        "Ada",
    )
    .await?;
    let n = now();
    let with = |path: &str, value: Value| {
        let mut body = claims(&k, &site.id);
        *body.pointer_mut(path).unwrap_or(&mut Value::Null) = value.clone();
        if body.pointer(path).is_none() {
            let (parent, name) = path.rsplit_once('/').unwrap();
            body.pointer_mut(parent).unwrap()[name] = value;
        }
        body
    };
    let times = |iat: i64, exp: i64| {
        let mut body = claims(&k, &site.id);
        body["iat"] = json!(iat);
        body["exp"] = json!(exp);
        body
    };
    let missing = |name: &str| {
        let mut body = claims(&k, &site.id);
        body.as_object_mut().unwrap().remove(name);
        body
    };
    for (name, body, want) in [
        ("fine", times(n, n + 300), ""),
        ("a minute of skew", times(n - 340, n - 40), ""),
        ("too long", times(n, n + 301), "token_lifetime_too_long"),
        ("expired", times(n - 400, n - 100), "token_expired"),
        ("future", times(n + 120, n + 200), "token_not_yet_valid"),
        ("backwards", times(n, n - 1), "invalid_claims"),
        ("overflow", times(i64::MIN, 4_102_444_800), "token_expired"),
        ("overflow at the top", times(n, i64::MAX), "token_lifetime_too_long"),
        ("both extremes", times(i64::MIN, i64::MAX), "token_expired"),
        ("far future", times(i64::MAX, i64::MAX), "token_not_yet_valid"),
        ("not before", with("/nbf", json!(n + 120)), "token_not_yet_valid"),
        (
            "extreme not before",
            with("/nbf", json!(i64::MAX)),
            "token_not_yet_valid",
        ),
        ("fraction", with("/iat", json!(1.5)), "invalid_claims"),
        ("text time", with("/exp", json!("soon")), "invalid_claims"),
        ("no iat", missing("iat"), "invalid_claims"),
        ("no exp", missing("exp"), "invalid_claims"),
        ("no iss", missing("iss"), "invalid_claims"),
        ("iss", with("/iss", json!("other")), "invalid_claims"),
        ("no aud", missing("aud"), "invalid_claims"),
        ("aud", with("/aud", json!("ryvr:api")), "invalid_claims"),
        ("no jti", missing("jti"), "invalid_claims"),
        ("jti", with("/jti", json!("short")), "invalid_claims"),
        ("jti text", with("/jti", json!("abcdefgh\n")), "invalid_claims"),
        ("sub", with("/sub", json!("x".repeat(129))), "invalid_claims"),
        ("fine sub", with("/sub", json!("é".repeat(128))), ""),
        ("other claims", with("/custom", json!({"a": 1})), ""),
        ("no scope", missing("ryvr"), "invalid_claims"),
        ("scope", with("/ryvr", json!({"admin": true})), "invalid_claims"),
        ("unknown field", with("/ryvr/admin", json!(true)), "invalid_claims"),
        (
            "scope as a list",
            with("/ryvr", json!([[site.id], ["kpi"], [ORIGIN]])),
            "invalid_claims",
        ),
        (
            "period as a list",
            with("/ryvr/period", json!(["7d", ["7d"]])),
            "invalid_claims",
        ),
        (
            "filters as a list",
            with("/ryvr/filters", json!([{"page": "/"}])),
            "invalid_claims",
        ),
        ("no sites", with("/ryvr/sites", json!([])), "invalid_claims"),
        ("no site id", with("/ryvr/sites", json!(["nope"])), "invalid_claims"),
        (
            "another site",
            with("/ryvr/sites", json!([other.id])),
            "site_not_allowed",
        ),
        ("archived site", with("/ryvr/sites", json!([archived.id])), "no_sites"),
        (
            "many sites",
            with("/ryvr/sites", json!(vec![&site.id; 51])),
            "invalid_claims",
        ),
        ("no widgets", with("/ryvr/widgets", json!([])), "invalid_claims"),
        (
            "unknown widget",
            with("/ryvr/widgets", json!(["admin"])),
            "invalid_claims",
        ),
        (
            "another widget",
            with("/ryvr/widgets", json!(["trend"])),
            "widget_not_allowed",
        ),
        ("no origins", with("/ryvr/origins", json!([])), "invalid_claims"),
        (
            "path",
            with("/ryvr/origins", json!(["https://a.customer.example/"])),
            "invalid_claims",
        ),
        (
            "broad",
            with("/ryvr/origins", json!(["https://*.other.example"])),
            "origin_not_allowed",
        ),
        (
            "foreign",
            with("/ryvr/origins", json!(["https://evil.example"])),
            "origin_not_allowed",
        ),
        (
            "no period",
            with("/ryvr/period", json!({"allowed": []})),
            "invalid_claims",
        ),
        (
            "period",
            with("/ryvr/period", json!({"allowed": ["custom"]})),
            "invalid_claims",
        ),
        (
            "default period",
            with("/ryvr/period", json!({"allowed": ["7d"], "default": "30d"})),
            "invalid_claims",
        ),
        (
            "fine period",
            with("/ryvr/period", json!({"allowed": ["7d", "30d"], "default": "7d"})),
            "",
        ),
        (
            "city",
            with("/ryvr/filters", json!({"locked": {"city": "x"}})),
            "filter_not_allowed",
        ),
        (
            "visitor",
            with("/ryvr/filters", json!({"locked": {"visitor_id": "1"}})),
            "filter_not_allowed",
        ),
        (
            "adjustable city",
            with("/ryvr/filters", json!({"adjustable": ["city"]})),
            "filter_not_allowed",
        ),
        (
            "empty lock",
            with("/ryvr/filters", json!({"locked": {"page": ""}})),
            "invalid_claims",
        ),
        (
            "long lock",
            with("/ryvr/filters", json!({"locked": {"page": "x".repeat(501)}})),
            "invalid_claims",
        ),
        (
            "both",
            with(
                "/ryvr/filters",
                json!({"locked": {"page": "/"}, "adjustable": ["page"]}),
            ),
            "invalid_claims",
        ),
        ("zone", with("/ryvr/timezone", json!("Mars/Base")), "invalid_claims"),
        ("local zone", with("/ryvr/timezone", json!("Local")), "invalid_claims"),
        ("fine zone", with("/ryvr/timezone", json!("Europe/London")), ""),
        ("theme", with("/ryvr/theme", json!("pink")), "invalid_claims"),
    ] {
        let body_token = token(&k, &body);
        let response = data(&app, &k.public_id, "summary", &body_token)
            .with_ip(std::net::Ipv4Addr::from(rand::random::<u32>()))
            .await;
        assert_eq!(code(&response), want, "{name}: {}", response.text());
        if want.is_empty() {
            response.assert_ok();
        }
    }

    let good = claims(&k, &site.id).to_string();
    let head = json!({"alg": "HS256", "typ": "JWT", "kid": k.public_id}).to_string();
    let fine = raw_token(&k.secret, &head, &good);
    let parts: Vec<_> = fine.split('.').collect();
    let header = |head: Value| raw_token(&k.secret, &head.to_string(), &good);
    let twin = store::add(&limits(), "Ada").await?;
    for (name, token, want) in [
        ("none", String::new(), "token_missing"),
        ("long", "x".repeat(4097), "token_too_large"),
        ("text", "nonsense".into(), "token_malformed"),
        ("two parts", format!("{}.{}", parts[0], parts[1]), "token_malformed"),
        ("four parts", format!("{fine}.x"), "token_malformed"),
        ("empty part", format!("{}..{}", parts[0], parts[2]), "token_malformed"),
        ("padding", format!("{fine}="), "token_malformed"),
        (
            "alg none",
            header(json!({"alg": "none", "typ": "JWT", "kid": k.public_id})),
            "invalid_header",
        ),
        (
            "alg",
            header(json!({"alg": "HS512", "typ": "JWT", "kid": k.public_id})),
            "invalid_header",
        ),
        (
            "more",
            header(json!({"alg": "HS256", "typ": "JWT", "kid": k.public_id, "jku": "x"})),
            "invalid_header",
        ),
        ("list", header(json!(["HS256", "JWT", k.public_id])), "invalid_header"),
        (
            "no type",
            header(json!({"alg": "HS256", "kid": k.public_id})),
            "invalid_header",
        ),
        (
            "bad kid",
            header(json!({"alg": "HS256", "typ": "JWT", "kid": "ek_'; --"})),
            "invalid_header",
        ),
        (
            "other kid",
            header(json!({"alg": "HS256", "typ": "JWT", "kid": twin.public_id})),
            "key_mismatch",
        ),
        (
            "unsigned",
            format!("{}.{}.AAAA", parts[0], parts[1]),
            "signature_invalid",
        ),
        (
            "other secret",
            raw_token(&twin.secret, &head, &good),
            "signature_invalid",
        ),
        (
            "other body",
            format!("{}.{}.{}", parts[0], URL_SAFE_NO_PAD.encode("{}"), parts[2]),
            "signature_invalid",
        ),
    ] {
        let response = data(&app, &k.public_id, "summary", &token)
            .with_ip(std::net::Ipv4Addr::from(rand::random::<u32>()))
            .await;
        response
            .assert_unauthorized()
            .assert_header("www-authenticate", r#"Bearer realm="ryvr-embed""#);
        assert_eq!(code(&response), want, "{name}");
    }
    // A token in the address is not read.
    app.get(format!("/embed/v1/{}/summary?token={fine}", k.public_id))
        .await
        .assert_unauthorized();
    let unknown = format!("ek_{}", "a".repeat(20));
    let stray = raw_token(
        &k.secret,
        &json!({"alg": "HS256", "typ": "JWT", "kid": unknown}).to_string(),
        &good,
    );
    assert_eq!(code(&data(&app, &unknown, "summary", &stray).await), "key_not_found");
    data(&app, &k.public_id, "summary", &fine).await.assert_ok();
    let stored = store::by_public_id(&k.public_id).await?.unwrap();
    assert!(stored.last_used_at.is_some());
    store::delete(&stored.id).await?;
    assert_eq!(code(&data(&app, &k.public_id, "summary", &fine).await), "key_not_found");
    Ok(())
}

#[laravel::test(app = embeds)]
async fn widgets_show_only_what_a_token_allows(app: Application) -> laravel::Result<()> {
    if !event_store(&app, EMBEDS).await {
        return Ok(());
    }
    let site = sites::add("Site", "example.com", "UTC").await?;
    let second = sites::add("Second", "second.example", "UTC").await?;
    let hidden = sites::add("Hidden", "hidden.example", "UTC").await?;
    seed(&app, &site, [view("/"), view("/pricing")]).await;
    seed(&app, &hidden, [view("/hidden")]).await;
    let k = store::add(
        &Limits {
            widgets: ["kpi", "top_pages"].map(String::from).to_vec(),
            ..limits()
        },
        "Ada",
    )
    .await?;
    let kid = k.public_id.as_str();
    use_keys(
        &app,
        [
            key("mint", SCOPE_EMBED),
            key("read", SCOPE_READ),
            Key {
                site_ids: Some(vec![site.id.clone()]),
                ..key("one", SCOPE_EMBED)
            },
        ],
    );
    let mint = |with: &str, body: Value| app.post("/api/v1/embed/tokens").token(with).json(body);
    let locked = json!({"key_id": kid, "sites": [site.id], "filters": {"locked": {"page": "/pricing"}}});
    let minted = mint("mint", locked).await;
    minted
        .assert_ok()
        .assert_header("cache-control", "no-store")
        .assert_json_path("key_id", kid);
    let (token, jti) = (
        minted.json()["token"].as_str().unwrap().to_owned(),
        minted.json()["jti"].as_str().unwrap().to_owned(),
    );
    let expires: DateTime<Utc> = minted.json()["expires_at"].as_str().unwrap().parse().unwrap();
    assert!((598..=601).contains(&(expires.timestamp() - now())));
    for (name, with, body, status, text) in [
        (
            "unknown key",
            "mint",
            json!({"key_id": format!("ek_{}", "a".repeat(20))}),
            404,
            "key_not_found",
        ),
        ("no key", "mint", json!({}), 404, "key_not_found"),
        (
            "widget",
            "mint",
            json!({"key_id": kid, "widgets": ["realtime"]}),
            403,
            "widget_not_allowed",
        ),
        (
            "origin",
            "mint",
            json!({"key_id": kid, "origins": ["https://evil.example"]}),
            403,
            "origin_not_allowed",
        ),
        (
            "broad origin",
            "mint",
            json!({"key_id": kid, "origins": ["https://*.other.example"]}),
            403,
            "origin_not_allowed",
        ),
        (
            "ttl",
            "mint",
            json!({"key_id": kid, "ttl": 3600}),
            422,
            "token_lifetime_too_long",
        ),
        (
            "short ttl",
            "mint",
            json!({"key_id": kid, "ttl": 29}),
            422,
            "token_lifetime_too_long",
        ),
        (
            "extreme ttl",
            "mint",
            json!({"key_id": kid, "ttl": i64::MAX}),
            422,
            "token_lifetime_too_long",
        ),
        (
            "field",
            "mint",
            json!({"key_id": kid, "admin": true}),
            422,
            "invalid_parameter",
        ),
        (
            "type",
            "mint",
            json!({"key_id": kid, "ttl": "long"}),
            422,
            "invalid_parameter",
        ),
        ("list", "mint", json!([]), 422, "invalid_parameter"),
        (
            "city",
            "mint",
            json!({"key_id": kid, "filters": {"locked": {"city": "x"}}}),
            403,
            "filter_not_allowed",
        ),
        (
            "theme",
            "mint",
            json!({"key_id": kid, "theme": "pink"}),
            422,
            "invalid_claims",
        ),
        (
            "no sites",
            "mint",
            json!({"key_id": kid, "sites": []}),
            422,
            "invalid_claims",
        ),
        (
            "foreign site",
            "one",
            json!({"key_id": kid, "sites": [hidden.id]}),
            403,
            "site_not_allowed",
        ),
        ("scope", "read", json!({"key_id": kid}), 403, "embed:mint permission"),
        ("no api key", "x", json!({"key_id": kid}), 401, "API key"),
    ] {
        check(&mint(with, body).await, name, status, text);
    }
    check(
        &mint("mint", json!({"key_id": kid})).header("origin", ORIGIN).await,
        "browser",
        400,
        "browser_not_allowed",
    );
    check(
        &app.post("/api/v1/embed/tokens")
            .token("mint")
            .body(format!(r#"{{"key_id":"{kid}"}} {{}}"#))
            .await,
        "trailing",
        422,
        "invalid_parameter",
    );
    // Without a list, a token covers what both keys cover.
    let one = mint("one", json!({"key_id": kid})).await.json()["token"]
        .as_str()
        .unwrap()
        .to_owned();
    let meta = data(&app, kid, "meta", &one).await.json();
    assert_eq!(meta["data"]["sites"].as_array().unwrap().len(), 1);
    assert_eq!(meta["data"]["sites"][0]["id"], site.id);

    let from = |origin: &'static str, path: &str, token: &str| {
        let request = app.get(format!("/embed/v1/{kid}/{path}")).header("origin", origin);
        if token.is_empty() {
            request
        } else {
            request.token(token)
        }
    };
    let tampered = format!("{}AAA", &token[..token.len() - 3]);
    for (path, token, origin, status, text) in [
        ("summary", token.as_str(), ORIGIN, 200, r#""pageviews":1"#),
        ("top/pages?limit=5", &token, ORIGIN, 200, r#""/pricing""#),
        ("meta", &token, ORIGIN, 200, r#""locked":["page"]"#),
        ("summary?period=7d", &token, ORIGIN, 200, r#""period":"7d""#),
        ("summary", "", ORIGIN, 401, "token_missing"),
        ("summary", &token, "https://evil.example", 403, "origin_not_allowed"),
        ("summary", &token, "https://customer.example", 403, "origin_not_allowed"),
        ("realtime", &token, ORIGIN, 403, "widget_not_allowed"),
        ("trend", &token, ORIGIN, 403, "widget_not_allowed"),
        ("top/sources", &token, ORIGIN, 403, "widget_not_allowed"),
        ("summary?filters[page]=/", &token, ORIGIN, 400, "not allowed"),
        ("summary?filters=page", &token, ORIGIN, 400, "Unknown parameter"),
        (
            "summary?site=01960000-0000-7000-8000-000000000000",
            &token,
            ORIGIN,
            400,
            "not part of",
        ),
        ("summary?period=12mo", &token, ORIGIN, 400, "not allowed"),
        ("summary?sites[]=x", &token, ORIGIN, 400, "Unknown parameter"),
        ("summary?limit=5", &token, ORIGIN, 400, "Unknown parameter"),
        ("summary?period=7d&period=30d", &token, ORIGIN, 400, "Unknown parameter"),
        ("top/pages?limit=0", &token, ORIGIN, 400, "between 1 and 50"),
        ("top/pages?limit=51", &token, ORIGIN, 400, "between 1 and 50"),
        ("meta?x=1", &token, ORIGIN, 400, "Unknown parameter"),
        ("summary", tampered.as_str(), ORIGIN, 401, "signature_invalid"),
    ] {
        let name = format!("{path} from {origin}");
        check(&from(origin, path, token).await, &name, status, text);
    }
    let response = from(ORIGIN, "summary", &token).await;
    response
        .assert_header("access-control-allow-origin", ORIGIN)
        .assert_header("cache-control", "private, no-store, max-age=0")
        .assert_header("vary", "Origin, Authorization")
        .assert_header("x-frame-options", "DENY")
        .assert_header_missing("access-control-allow-credentials")
        .assert_header_missing("set-cookie");
    from("https://evil.example", "summary", &token)
        .await
        .assert_header_missing("access-control-allow-origin");
    // The frame's own requests carry this server's origin, or none.
    app.get(format!("/embed/v1/{kid}/summary"))
        .token(&token)
        .await
        .assert_ok();
    app.get(format!("/embed/v1/{kid}/summary"))
        .token(&token)
        .header("origin", "http://localhost")
        .await
        .assert_ok();

    // A viewer may adjust what the token opens, but never replace what it locks.
    let adjustable = json!({"key_id": kid, "sites": [site.id, second.id], "period": {"allowed": ["today"]},
        "filters": {"locked": {"hostname": "example.com"}, "adjustable": ["page"]}, "timezone": "Asia/Tokyo", "ttl": 60});
    let wide = mint("mint", adjustable).await.json()["token"]
        .as_str()
        .unwrap()
        .to_owned();
    let all = data(&app, kid, "summary", &wide).await.json();
    assert_eq!(all["data"]["current"]["pageviews"], 2);
    assert_eq!(all["data"]["range"]["timezone"], "Asia/Tokyo");
    assert_eq!(all["data"]["range"]["period"], "today");
    let page = data(&app, kid, "summary?filters[page]=/pricing", &wide).await.json();
    assert_eq!(page["data"]["current"]["pageviews"], 1);
    let path = format!("summary?site={}", second.id);
    assert_eq!(
        data(&app, kid, &path, &wide).await.json()["data"]["current"]["pageviews"],
        0
    );
    check(
        &data(&app, kid, "summary?filters[hostname]=second.example", &wide).await,
        "locked",
        400,
        "not allowed",
    );
    let path = format!("summary?site={}", hidden.id);
    check(&data(&app, kid, &path, &wide).await, "hidden", 400, "not part of");

    let preflight = |origin: &str| {
        app.request(Method::OPTIONS, format!("/embed/v1/{kid}/top/pages"))
            .header("origin", origin)
            .header("access-control-request-method", "GET")
    };
    preflight(ORIGIN)
        .await
        .assert_status(204)
        .assert_header("access-control-allow-origin", ORIGIN)
        .assert_header("access-control-allow-headers", "Authorization, Content-Type");
    preflight("https://evil.example")
        .await
        .assert_forbidden()
        .assert_header_missing("access-control-allow-origin");

    let revoke = |with: &str, jti: &str| app.post(format!("/api/v1/embed/tokens/{jti}/revoke")).token(with);
    check(&revoke("mint", "short").await, "id", 400, "not a token id");
    revoke("read", &jti).await.assert_forbidden();
    data(&app, kid, "summary", &token).await.assert_ok();
    revoke("mint", &jti)
        .await
        .assert_exact_json(json!({"revoked": true, "jti": jti}));
    check(
        &data(&app, kid, "summary", &token).await,
        "revoked",
        401,
        "token_revoked",
    );
    let kept = db::query!("SELECT jti FROM revoked_tokens").scalar::<String>().await?;
    assert_ne!(kept.as_deref(), Some(jti.as_str()));
    store::purge(Utc::now()).await?;
    app.assert_database_count("revoked_tokens", 1).await;
    store::purge(Utc::now() + chrono::Duration::hours(2)).await?;
    app.assert_database_empty("revoked_tokens").await;
    // An archived site drops out of tokens that still name it.
    sites::archive(&site.id).await?;
    check(&data(&app, kid, "meta", &one).await, "archived", 403, "no_sites");
    Ok(())
}

#[laravel::test(app = realtime)]
async fn realtime_keeps_locked_filters(app: Application) -> laravel::Result<()> {
    if !event_store(&app, REALTIME).await {
        return Ok(());
    }
    let site = sites::add("Site", "example.com", "UTC").await?;
    seed(&app, &site, [view("/"), view("/pricing")]).await;
    let k = store::add(&limits(), "Ada").await?;
    for (hostname, visitors) in [("example.com", 1), ("tenant-b.example.com", 0)] {
        let mut body = claims(&k, &site.id);
        body["ryvr"]["widgets"] = json!(["realtime"]);
        body["ryvr"]["filters"] = json!({"locked": {"hostname": hostname}});
        let token = token(&k, &body);
        data(&app, &k.public_id, "realtime", &token)
            .await
            .assert_ok()
            .assert_exact_json(json!({"data": {"window": "last 5 minutes", "visitors": visitors}}));
        check(
            &data(&app, &k.public_id, "realtime?period=today", &token).await,
            "period",
            400,
            "Unknown parameter",
        );
    }
    Ok(())
}

#[laravel::test]
async fn the_frame_says_who_may_show_it(app: Application) -> laravel::Result<()> {
    let k = store::add(
        &Limits {
            origins: vec!["https://*.customer.example".into(), "http://localhost:3000".into()],
            ..limits()
        },
        "Ada",
    )
    .await?;
    let path = format!("/embed/v1/{}/dashboard", k.public_id);
    let frame = app.get(&path).with_ip([203, 0, 113, 1]).await;
    frame
        .assert_ok()
        .assert_header_contains("content-type", "text/html")
        .assert_header_contains(
            "content-security-policy",
            "frame-ancestors https://*.customer.example http://localhost:3000; default-src 'none';",
        )
        .assert_header_missing("x-frame-options")
        .assert_header("x-content-type-options", "nosniff")
        .assert_header("referrer-policy", "no-referrer")
        .assert_header_missing("set-cookie")
        .assert_see_html(&format!(r#"data-kid="{}""#, k.public_id));
    let policy = frame.header("content-security-policy").unwrap().to_owned();
    let nonce = policy.split_once("'nonce-").unwrap().1.split_once('\'').unwrap().0;
    frame.assert_see_html(&format!(r#"<script src="/embed.js" nonce="{nonce}">"#));
    assert!(!policy.contains("unsafe-eval") && !frame.text().contains(&k.secret));
    let again = app.get(&path).with_ip([203, 0, 113, 1]).await;
    assert_ne!(again.header("content-security-policy"), Some(policy.as_str()));
    for unknown in [format!("ek_{}", "a".repeat(20)), "nope".into()] {
        app.get(format!("/embed/v1/{unknown}/dashboard"))
            .await
            .assert_not_found()
            .assert_header("content-security-policy", "default-src 'none'; frame-ancestors 'none'")
            .assert_header_present("x-frame-options");
    }
    app.get("/login").await.assert_header("x-frame-options", "DENY");
    app.get("/embed.js")
        .await
        .assert_ok()
        .assert_header("access-control-allow-origin", "*")
        .assert_header("cross-origin-resource-policy", "cross-origin")
        .assert_header_contains("content-type", "text/javascript");
    app.freeze_time();
    app.travel(1.minute());
    for _ in 0..120 {
        app.get(&path).with_ip([203, 0, 113, 2]).await.assert_ok();
    }
    app.get(&path)
        .with_ip([203, 0, 113, 2])
        .await
        .assert_too_many_requests()
        .assert_header("retry-after", "60");
    app.get(&path).with_ip([203, 0, 113, 3]).await.assert_ok();
    Ok(())
}

#[laravel::test]
async fn limits_are_counted_by_network_token_and_key(app: Application) -> laravel::Result<()> {
    let _http = client::fake();
    let site = sites::add("Site", "example.com", "UTC").await?;
    let k = store::add(&limits(), "Ada").await?;
    app.freeze_time();
    let ip = |host: u16| std::net::Ipv6Addr::new(0x2001, 0xdb8, 1, 2, 0, 0, 0, host);
    for host in 0..30 {
        data(&app, &k.public_id, "summary", "nonsense")
            .with_ip(ip(host))
            .await
            .assert_unauthorized();
    }
    let good = token(&k, &claims(&k, &site.id));
    data(&app, &k.public_id, "summary", &good)
        .with_ip(ip(99))
        .await
        .assert_too_many_requests()
        .assert_header("retry-after", "60");
    let elsewhere = std::net::Ipv6Addr::new(0x2001, 0xdb8, 1, 3, 0, 0, 0, 1);
    for _ in 0..120 {
        data(&app, &k.public_id, "summary", &good)
            .with_ip(elsewhere)
            .await
            .assert_ok();
    }
    check(
        &data(&app, &k.public_id, "summary", &good).with_ip(elsewhere).await,
        "token",
        429,
        "rate_limited",
    );
    for n in 0..5 {
        let mut body = claims(&k, &site.id);
        body["jti"] = json!(format!("token-{n:04}"));
        let token = token(&k, &body);
        for i in 0..120 {
            let response = data(&app, &k.public_id, "summary", &token).with_ip(elsewhere).await;
            // The refused request above counted for its token only.
            let left = 600 - 120 - n * 120;
            assert_eq!(response.status() == 200, i < left, "{n} {i}");
        }
    }
    app.travel(1.minute());
    data(&app, &k.public_id, "summary", &good)
        .with_ip(elsewhere)
        .await
        .assert_ok();

    use_keys(&app, [key("mint", SCOPE_EMBED)]);
    for _ in 0..120 {
        app.post("/api/v1/embed/tokens")
            .token("mint")
            .json(json!({}))
            .await
            .assert_not_found();
    }
    app.post("/api/v1/embed/tokens")
        .token("mint")
        .json(json!({}))
        .await
        .assert_too_many_requests()
        .assert_header("retry-after", "60");
    Ok(())
}

#[laravel::test(app = unreachable)]
async fn an_unreachable_event_store_is_a_plain_error(app: Application) -> laravel::Result<()> {
    let site = sites::add("Site", "example.com", "UTC").await?;
    let k = store::add(&limits(), "Ada").await?;
    data(&app, &k.public_id, "summary", &token(&k, &claims(&k, &site.id)))
        .await
        .assert_status(500)
        .assert_header("access-control-allow-origin", ORIGIN)
        .assert_exact_json(json!({"message": "Something went wrong."}));
    Ok(())
}

#[laravel::test]
async fn a_query_over_its_limit_says_so(app: Application) -> laravel::Result<()> {
    let _http = client::fake().with(
        "*",
        http::client::response()
            .status(500)
            .body("Code: 158. DB::Exception: Limit for rows to read exceeded"),
    );
    let site = sites::add("Site", "example.com", "UTC").await?;
    let k = store::add(&limits(), "Ada").await?;
    check(
        &data(&app, &k.public_id, "summary", &token(&k, &claims(&k, &site.id))).await,
        "limit",
        503,
        "query_limit_exceeded",
    );
    _http.assert_sent(|request| {
        let url = request.url().to_string();
        url.contains("max_rows_to_read=200000000") && url.contains("max_execution_time=5")
    });
    Ok(())
}

#[laravel::test]
async fn keys_are_managed_by_admins(app: Application) -> laravel::Result<()> {
    let _http = client::fake();
    let admin = member(Role::Admin).await?;
    let analyst = member(Role::Analyst).await?;
    let site = sites::add("Site", "example.com", "UTC").await?;
    let path = "/workspace/embedding";
    for (method, path) in [
        ("GET", "/workspace/embedding"),
        ("POST", "/workspace/embedding"),
        ("PATCH", "/workspace/embedding/1"),
        ("POST", "/workspace/embedding/1/rotate"),
        ("DELETE", "/workspace/embedding/1"),
    ] {
        let send = || app.request(method.parse::<Method>().unwrap(), path);
        send().await.assert_redirect_to("/login");
        send().acting_as(&analyst).await.assert_forbidden();
        if path.ends_with('1') || path.ends_with("rotate") {
            send().acting_as(&admin).await.assert_not_found();
        }
    }
    let post = |body: Value| app.post(path).acting_as(&admin).from(path).json(body);
    let body = |origins: Value, widgets: Value, ttl: i64| json!({"name": "k", "allowed_origins": origins, "widgets": widgets, "max_ttl_seconds": ttl});
    let fine = json!(["https://*.Customer.example/", "https://*.customer.example"]);
    let kpi = json!(["kpi", "kpi"]);
    for (name, body, fields) in [
        (
            "origins",
            body(json!(["http://plain.example", "*"]), kpi.clone(), 600),
            ["allowed_origins"],
        ),
        ("no origins", body(json!([]), kpi.clone(), 600), ["allowed_origins"]),
        (
            "many origins",
            body(
                (0..21).map(|n| json!(format!("https://a{n}.example"))).collect(),
                kpi.clone(),
                600,
            ),
            ["allowed_origins"],
        ),
        ("widgets", body(fine.clone(), json!(["kpi", "admin"]), 600), ["widgets"]),
        ("no widgets", body(fine.clone(), json!([]), 600), ["widgets"]),
        ("ttl", body(fine.clone(), kpi.clone(), 601), ["max_ttl_seconds"]),
    ] {
        let response = post(body).await;
        assert_eq!(response.status().as_u16(), 422, "{name}");
        response.assert_invalid(&fields);
    }
    let mut unnamed = body(fine.clone(), kpi.clone(), 600);
    unnamed["name"] = json!(" ");
    post(unnamed).await.assert_invalid(&["name"]);
    let mut foreign = body(fine.clone(), kpi.clone(), 600);
    foreign["project_ids"] = json!(["01960000-0000-7000-8000-000000000000"]);
    post(foreign).await.assert_invalid(&["project_ids"]);
    app.assert_database_empty("embed_keys").await;

    let mut limited = body(fine.clone(), kpi.clone(), 600);
    limited["project_ids"] = json!([site.id, site.id]);
    let created = post(limited).await;
    created.assert_status(303);
    let page = page_of(&app.get(path).acting_as(&admin).with_cookies_from(&created).await);
    assert_eq!(page["component"], "workspace/Embedding");
    let p = &page["props"];
    let (id, secret) = (
        p["once"]["newEmbedKey"]["id"].as_str().unwrap(),
        p["once"]["newEmbedKey"]["secret"].as_str().unwrap(),
    );
    assert!(secret.starts_with("ryvr_embed_") && secret.len() > 50);
    assert_eq!(p["keys"].as_array().unwrap().len(), 1);
    let shown = &p["keys"][0];
    assert_eq!(shown["public_id"], id);
    assert_eq!(shown["allowed_origins"], json!(["https://*.customer.example"]));
    assert_eq!(shown["projects"], json!([site.id]));
    assert_eq!(shown["widgets"], json!(["kpi"]));
    assert_eq!(shown["max_ttl_seconds"], 600);
    assert_eq!(shown["creator"], admin.name);
    assert_eq!(shown["last_used_at"], Value::Null);
    assert_eq!(shown["preview"], format!("ryvr_embed_…{}", &secret[secret.len() - 4..]));
    assert!(shown["created_at"].as_str().unwrap().parse::<DateTime<Utc>>().is_ok());
    assert_eq!(p["projects"], json!([{"id": site.id, "name": "Site"}]));
    assert_eq!(
        p["widgets"],
        json!(["kpi", "trend", "top_pages", "top_sources", "realtime"])
    );
    assert_eq!(p["ttlChoices"], json!([300, 600, 900, 1800, 3600]));
    for (prop, end) in [
        ("embedUrl", "/embed/v1"),
        ("mintUrl", "/api/v1/embed/tokens"),
        ("scriptUrl", "/embed.js"),
    ] {
        assert!(p[prop].as_str().unwrap().ends_with(end), "{prop}");
    }
    let keys = page["props"]["keys"].to_string();
    assert!(!keys.contains(secret));
    let again = page_of(&app.get(path).acting_as(&admin).await);
    assert!(!again.to_string().contains(secret), "the secret is shown twice");
    let sealed = db::query!("SELECT secret FROM embed_keys")
        .scalar::<String>()
        .await?
        .unwrap();
    assert!(!sealed.contains(secret));
    let stored = store::by_public_id(id).await?.unwrap();
    assert_eq!(stored.secret()?, secret);
    assert_eq!(laravel::crypt::decrypt_string(&sealed)?, secret);

    let change = app
        .patch(format!("{path}/{}", stored.id))
        .acting_as(&admin)
        .json(json!({"name": "Renamed", "allowed_origins": ["https://a.example"], "widgets": ["trend", "kpi"], "max_ttl_seconds": 300}))
        .await;
    change.assert_status(303);
    let changed = store::key(&stored.id).await?.unwrap();
    assert_eq!(changed.limits.name, "Renamed");
    assert_eq!(changed.limits.site_ids, None);
    assert_eq!(changed.limits.widgets, ["kpi", "trend"]);
    assert_eq!(changed.secret()?, secret);
    app.post(format!("{path}/{}/rotate", stored.id))
        .acting_as(&admin)
        .await
        .assert_status(303);
    let keys = store::keys().await?;
    assert_eq!(keys.len(), 2);
    assert_ne!(keys[0].secret()?, secret);
    assert_eq!(keys[0].limits.origins, ["https://a.example"]);
    assert_ne!(keys[0].public_id, keys[1].public_id);
    app.delete(format!("{path}/{}", stored.id))
        .acting_as(&admin)
        .await
        .assert_status(303);
    assert!(store::by_public_id(id).await?.is_none());
    for _ in 0..19 {
        store::add(&limits(), "Ada").await?;
    }
    let full = post(body(fine, kpi, 600)).await;
    full.assert_invalid_messages(&[("name", "too many embed keys")]);
    app.assert_database_count("embed_keys", 20).await;
    Ok(())
}
