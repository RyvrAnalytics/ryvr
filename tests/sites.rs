use std::collections::BTreeSet;

use app::domains::{
    exclusions,
    gate::Capability,
    identity::{Role, User},
    ingestion, installation,
    sites::{goals, store},
};
use chrono::{Duration, Utc};
use laravel::{
    db,
    http::{Method, client},
    testing::{TestRequest, TestResponse, prelude::*},
};
use serde_json::Value;

fn visit(app: &Application, path: &str) -> TestRequest {
    app.get(path)
}

/// What the page received.
fn page_of(response: &TestResponse) -> Value {
    serde_json::to_value(response.assert_inertia().page()).unwrap()
}

async fn member(role: Role) -> laravel::Result<User> {
    User::factory().state(move |user, _| user.role(role)).create().await
}

fn keys(value: &Value) -> BTreeSet<&str> {
    value.as_object().unwrap().keys().map(String::as_str).collect()
}

fn check_key(key: &str) {
    let suffix = key.strip_prefix("ryvr_ingest_").unwrap();
    assert_eq!(suffix.len(), 24);
    assert!(suffix.bytes().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit()));
}

#[laravel::test]
fn capabilities_match_every_role() {
    let viewer = ["analytics.view", "analytics.export"];
    let analyst = ["api.use", "goals.manage"];
    let admin = [
        "projects.manage",
        "exclusions.manage",
        "members.manage",
        "api_keys.manage",
        "embeds.manage",
    ];
    let owner = ["organization.manage", "owners.manage"];
    let mut allowed = BTreeSet::new();
    for (role, extra) in [
        (Role::Viewer, viewer.as_slice()),
        (Role::Analyst, &analyst[..]),
        (Role::Admin, &admin[..]),
        (Role::Owner, &owner[..]),
    ] {
        allowed.extend(extra.iter().copied());
        let abilities = role.abilities();
        assert_eq!(abilities.len(), 11);
        assert_eq!(
            abilities
                .iter()
                .filter_map(|(&key, &v)| v.then_some(key))
                .collect::<BTreeSet<_>>(),
            allowed
        );
        for &(cap, key) in Capability::ALL {
            assert_eq!(role.can(cap), allowed.contains(key));
        }
    }
}

#[laravel::test]
async fn every_route_checks_the_session_capability_and_active_site(app: Application) -> laravel::Result<()> {
    let _http = client::fake();
    let owner = member(Role::Owner).await?;
    let viewer = member(Role::Viewer).await?;
    let site = store::add("Archived", "example.com", "UTC").await?;
    store::archive(&site.id).await?;
    for (method, path, viewer_allowed) in [
        ("GET", "/sites/new", false),
        ("POST", "/sites", false),
        ("GET", "/start", false),
        ("POST", "/start", false),
        ("GET", "/workspace", true),
        ("PUT", "/workspace", false),
        ("POST", "/workspace/sites/unknown/restore", false),
        ("GET", "/workspace/exclusions", true),
        ("POST", "/workspace/exclusions", false),
        ("PATCH", "/workspace/exclusions/1", false),
        ("DELETE", "/workspace/exclusions/1", false),
        ("GET", "/dashboard", true),
        ("GET", "/sites", true),
        ("GET", "/sites/{site}/settings", true),
        ("PUT", "/sites/{site}/settings", false),
        ("DELETE", "/sites/{site}", false),
        ("POST", "/sites/{site}/archive", false),
        ("POST", "/sites/{site}/rotate-key", false),
        ("POST", "/sites/{site}/secret-keys", false),
        ("POST", "/sites/{site}/secret-keys/1/rotate", false),
        ("DELETE", "/sites/{site}/secret-keys/1", false),
        ("POST", "/sites/{site}/goals", false),
        ("DELETE", "/sites/{site}/goals/1", false),
        ("POST", "/sites/{site}/exclusions", false),
        ("PATCH", "/sites/{site}/exclusions/1", false),
        ("DELETE", "/sites/{site}/exclusions/1", false),
    ] {
        let method: Method = method.parse().unwrap();
        let uri = path.replace("{site}", &site.id);
        let send = || app.request(method.clone(), &uri);
        send().await.assert_redirect_to("/login");
        if !viewer_allowed {
            send().acting_as(&viewer).await.assert_forbidden();
        }
        if path.contains("{site}") {
            send().acting_as(&owner).await.assert_not_found();
            app.request(method, path.replace("{site}", "unknown"))
                .acting_as(&owner)
                .await
                .assert_not_found();
        }
    }
    app.post("/workspace/sites/unknown/restore")
        .acting_as(&owner)
        .await
        .assert_not_found();
    Ok(())
}

#[laravel::test]
async fn an_existing_session_loses_rights_on_demotion_and_removal(app: Application) -> laravel::Result<()> {
    let owner = member(Role::Owner).await?;
    let login = app
        .post("/login")
        .form([("email", owner.email.as_str()), ("password", "a long enough password")])
        .await;
    login.assert_redirect_to("/sites");
    app.get("/sites")
        .with_cookies_from(&login)
        .await
        .assert_redirect_to("/start");
    let save = |name: &str| {
        app.put("/workspace")
            .with_cookies_from(&login)
            .form([("name", name), ("timezone", "UTC")])
    };
    save("Ours").await.assert_status(303);
    let pending = save("Other");
    db::query!("UPDATE users SET role = 'viewer' WHERE id = {owner.id}")
        .update()
        .await?;
    pending.await.assert_forbidden();
    assert_eq!(installation::settings().await?.name, "Ours");
    let workspace = visit(&app, "/workspace").with_cookies_from(&login).await;
    workspace.assert_ok();
    assert_eq!(
        page_of(&workspace)["props"]["workspace"]["can"]["organization.manage"],
        false
    );
    db::query!("DELETE FROM users WHERE id = {owner.id}").delete().await?;
    app.get("/workspace")
        .with_cookies_from(&login)
        .await
        .assert_redirect_to("/login");
    Ok(())
}

#[laravel::test]
async fn signin_returns_to_the_intended_settings_page(app: Application) -> laravel::Result<()> {
    let owner = member(Role::Owner).await?;
    let guest = app.get("/sites/new").await;
    guest.assert_redirect_to("/login");
    app.post("/login")
        .with_cookies_from(&guest)
        .form([("email", owner.email.as_str()), ("password", "a long enough password")])
        .await
        .assert_redirect_to("/sites/new");
    Ok(())
}

#[laravel::test]
async fn first_run_and_workspace_save_and_restore(app: Application) -> laravel::Result<()> {
    let _http = client::fake();
    let owner = member(Role::Owner).await?;
    let admin = member(Role::Admin).await?;
    let start = page_of(&visit(&app, "/start").acting_as(&owner).await);
    assert_eq!(start["component"], "onboarding/Start");
    assert!(
        start["props"]["timezones"]
            .as_array()
            .unwrap()
            .contains(&json!("America/Edmonton"))
    );
    let first = |zone: &str, name: &str, domain: &str| {
        app.post("/start").acting_as(&owner).form([
            ("workspace", "Example"),
            ("timezone", zone),
            ("site_name", name),
            ("domain", domain),
        ])
    };
    first("Mars/Base", "", "not a domain")
        .await
        .assert_invalid(&["timezone", "site_name", "domain"]);
    app.assert_database_empty("sites").await;
    app.assert_database_empty("settings").await;
    let response = first("America/Edmonton", "Main", "https://Example.com/").await;
    let site = store::active().await?.remove(0);
    response.assert_redirect_to(format!("/sites/{}", site.id));
    assert_eq!((&*site.domain, &*site.timezone), ("example.com", "America/Edmonton"));
    let general = page_of(&visit(&app, "/workspace").acting_as(&admin).await);
    assert_eq!(general["component"], "workspace/General");
    assert_eq!(
        general["props"]["settings"],
        json!({"name":"Example", "timezone":"America/Edmonton","mcp_enabled":true})
    );
    assert_eq!(general["props"]["canManage"], false);
    assert_eq!(general["props"]["canManageSites"], true);
    let save = || {
        app.put("/workspace")
            .form([("name", "New"), ("timezone", "Asia/Kathmandu")])
    };
    save().acting_as(&admin).await.assert_forbidden();
    save().acting_as(&owner).await.assert_status(303);
    assert!(!installation::settings().await?.mcp_enabled);
    app.post(format!("/sites/{}/archive", site.id))
        .acting_as(&admin)
        .await
        .assert_redirect_to("/sites");
    let archived = page_of(&visit(&app, "/workspace").acting_as(&owner).await);
    assert_eq!(archived["props"]["archived"][0]["id"], site.id);
    assert!(archived["props"]["archived"][0]["archived_at"].is_string());
    assert_eq!(archived["props"]["rail"], json!([]));
    app.post(format!("/workspace/sites/{}/restore", site.id))
        .acting_as(&admin)
        .await
        .assert_status(303);
    assert!(store::by_key(&site.ingest_key).await?.is_some());
    assert!(store::archived().await?.is_empty());
    Ok(())
}

fn remote_tracker() -> Application {
    app::testing::configure()
        .with_env("RYVR_TRACKER_URL", "https://in.example.net")
        .create()
}

#[laravel::test(app = remote_tracker)]
async fn site_settings_match_the_vue_contract_and_manager_visibility(app: Application) -> laravel::Result<()> {
    let _http = client::fake();
    let manager = member(Role::Admin).await?;
    let viewer = member(Role::Viewer).await?;
    let create = page_of(&visit(&app, "/sites/new").acting_as(&manager).await);
    assert_eq!(create["component"], "sites/Create");
    assert_eq!(create["props"]["timezone"], "UTC");
    let saved = app
        .post("/sites")
        .acting_as(&manager)
        .form([
            ("name", "Main"),
            ("domain", "https://EXAMPLE.org:443/"),
            ("timezone", "UTC"),
        ])
        .await;
    let site = store::active().await?.remove(0);
    check_key(&site.ingest_key);
    assert_eq!(uuid::Uuid::parse_str(&site.id)?.get_version_num(), 7);
    saved.assert_redirect_to(format!("/sites/{}", site.id));
    let path = format!("/sites/{}/settings", site.id);
    let edited = json!({"name":"Store","domain":"shop.example.org","timezone":"Pacific/Chatham","hash_routing":true,
        "environment":"staging","allowed_hostnames":[" *.EXAMPLE.org ","shop.org"]});
    app.put(&path)
        .acting_as(&manager)
        .json(&edited)
        .await
        .assert_status(303);
    let page = page_of(&visit(&app, &path).acting_as(&manager).with_ip([203, 0, 113, 9]).await);
    assert_eq!(page["component"], "sites/Settings");
    let props = &page["props"];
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
    let settings: BTreeSet<_> = keys(props).into_iter().filter(|s| !shared.contains(s)).collect();
    assert_eq!(
        settings,
        BTreeSet::from([
            "site",
            "snippet",
            "timezones",
            "rules",
            "orgRules",
            "goals",
            "fields",
            "canManage",
            "canManageGoals",
            "canManageExclusions",
            "clientIp",
            "secretKeys"
        ])
    );
    assert_eq!(
        props["site"],
        json!({"id":site.id,"name":"Store","domain":"shop.example.org","timezone":"Pacific/Chatham",
        "hash_routing":true,"environment":"staging","allowed_hostnames":["*.example.org","shop.org"],"ingest_key":site.ingest_key})
    );
    assert_eq!(
        props["snippet"],
        format!(
            r#"<script defer src="https://in.example.net/r.js" data-key="{}" data-hash></script>"#,
            site.ingest_key
        )
    );
    assert_eq!(props["clientIp"], "203.0.113.9");
    assert_eq!(props["secretKeys"], json!([]));
    assert_eq!(props["fields"], json!(exclusions::field_options()));
    let read = page_of(&visit(&app, &path).acting_as(&viewer).await);
    assert_eq!(read["props"]["site"]["ingest_key"], Value::Null);
    assert_eq!(read["props"]["snippet"], Value::Null);
    for flag in ["canManage", "canManageGoals", "canManageExclusions"] {
        assert_eq!(props[flag], true);
        assert_eq!(read["props"][flag], false);
    }
    app.post(format!("/sites/{}/rotate-key", site.id))
        .acting_as(&manager)
        .await
        .assert_status(303);
    let rotated = store::find(&site.id).await?;
    check_key(&rotated.ingest_key);
    assert_ne!(rotated.ingest_key, site.ingest_key);
    assert!(store::by_key(&site.ingest_key).await?.is_none());
    assert!(store::by_key(&rotated.ingest_key).await?.is_some());
    Ok(())
}

#[laravel::test]
async fn invalid_timezones_and_hosts_do_not_change_sites_or_settings(app: Application) -> laravel::Result<()> {
    let user = member(Role::Owner).await?;
    let site = store::add("Main", "example.org", "UTC").await?;
    for zone in ["Local", "", "+03:00", "Mars/Base"] {
        app.post("/sites")
            .acting_as(&user)
            .form([("timezone", zone), ("name", "New"), ("domain", "example.net")])
            .await
            .assert_invalid_messages(&[("timezone", "Choose a timezone.")]);
        app.put("/workspace")
            .acting_as(&user)
            .form([("timezone", zone), ("name", "New")])
            .await
            .assert_invalid(&["timezone"]);
    }
    let path = format!("/sites/{}/settings", site.id);
    app.put(&path)
        .acting_as(&user)
        .json(
            json!({"name":"New","domain":"bad/path","timezone":"Local","environment":"bad",
        "allowed_hostnames":["not a host"]}),
        )
        .await
        .assert_invalid(&["domain", "timezone", "environment", "allowed_hostnames"]);
    app.put(&path)
        .acting_as(&user)
        .json(
            json!({"name":"New","domain":"example.net","timezone":"UTC","environment":"production",
        "allowed_hostnames":vec!["ok.example";51]}),
        )
        .await
        .assert_invalid_messages(&[("allowed_hostnames", "Add at most 50 hostnames.")]);
    assert_eq!(store::find(&site.id).await?, site);
    assert_eq!(store::active().await?.len(), 1);
    assert_eq!(installation::settings().await?.name, "RYVR");
    Ok(())
}

#[laravel::test]
async fn analysts_manage_site_scoped_goals(app: Application) -> laravel::Result<()> {
    let _http = client::fake();
    let analyst = member(Role::Analyst).await?;
    let one = store::add("One", "one.test", "UTC").await?;
    let two = store::add("Two", "two.test", "UTC").await?;
    let base = format!("/sites/{}/goals", one.id);
    app.post(&base)
        .acting_as(&analyst)
        .form([("name", "G"), ("type", "pageview"), ("value", "no slash")])
        .await
        .assert_invalid_messages(&[("value", "Start the path with a slash.")]);
    app.post(&base)
        .acting_as(&analyst)
        .form([("name", "G"), ("type", "event"), ("value", "Signup")])
        .await
        .assert_status(303);
    let goal = goals::goals(&one.id).await?.remove(0);
    let page = page_of(
        &visit(&app, &format!("/sites/{}/settings", one.id))
            .acting_as(&analyst)
            .await,
    );
    assert_eq!(
        page["props"]["goals"],
        json!([{"id":goal.id,"name":"G","type":"event","value":"Signup"}])
    );
    assert_eq!(page["props"]["canManageGoals"], true);
    assert_eq!(page["props"]["canManage"], false);
    app.delete(format!("/sites/{}/goals/{}", two.id, goal.id))
        .acting_as(&analyst)
        .await
        .assert_not_found();
    app.delete(format!("{base}/{}", goal.id))
        .acting_as(&analyst)
        .await
        .assert_status(303);
    assert!(goals::goals(&one.id).await?.is_empty());
    Ok(())
}

#[laravel::test]
async fn exclusions_validate_compile_limits_and_scope_every_change(app: Application) -> laravel::Result<()> {
    let _http = client::fake();
    let admin = member(Role::Admin).await?;
    let site = store::add("Main", "example.com", "UTC").await?;
    let local = format!("/sites/{}/exclusions", site.id);
    let global = "/workspace/exclusions";
    for pattern in ["[", r"(\w{1000}){1000}", r"(a)\1"] {
        app.post(global)
            .acting_as(&admin)
            .form([("field", "path"), ("operator", "regex"), ("value", pattern)])
            .await
            .assert_invalid(&["value"]);
    }
    app.post(&local)
        .acting_as(&admin)
        .form([("field", "ip"), ("operator", "regex"), ("value", ".*")])
        .await
        .assert_invalid(&["operator"]);
    app.assert_database_empty("exclusion_rules").await;
    app.post(global)
        .acting_as(&admin)
        .form([("field", "country"), ("operator", "equals"), ("value", "ca")])
        .await
        .assert_status(303);
    app.post(&local)
        .acting_as(&admin)
        .form([
            ("field", "path"),
            ("operator", "regex"),
            ("value", "^/private"),
            ("note", "Internal"),
        ])
        .await
        .assert_status(303);
    let own = exclusions::store::own(&site.id).await?.remove(0);
    let org = exclusions::store::own("").await?.remove(0);
    let page = page_of(
        &visit(&app, &format!("/sites/{}/settings", site.id))
            .acting_as(&admin)
            .await,
    );
    assert_eq!(page["props"]["orgRules"][0]["value"], "CA");
    assert_eq!(
        page["props"]["rules"][0],
        json!({"id":own.id,"field":"path","field_label":"Page path","operator":"regex",
        "operator_label":"matches regex","value":"^/private","note":"Internal","enabled":true})
    );
    let workspace = page_of(&visit(&app, global).acting_as(&admin).await);
    assert_eq!(workspace["component"], "workspace/Exclusions");
    assert_eq!(workspace["props"]["rules"], page["props"]["orgRules"]);
    assert_eq!(exclusions::store::applying(&site.id).await?.len(), 2);
    app.patch(format!("{local}/{}", org.id))
        .acting_as(&admin)
        .await
        .assert_not_found();
    app.delete(format!("{global}/{}", own.id))
        .acting_as(&admin)
        .await
        .assert_not_found();
    app.patch(format!("{local}/{}", own.id))
        .acting_as(&admin)
        .json(json!({"enabled":false}))
        .await
        .assert_status(303);
    assert_eq!(exclusions::store::applying(&site.id).await?, vec![org]);
    app.delete(format!("{local}/{}", own.id))
        .acting_as(&admin)
        .await
        .assert_status(303);
    assert!(exclusions::store::own(&site.id).await?.is_empty());
    Ok(())
}

#[laravel::test]
async fn deleting_a_site_is_noted_until_its_events_are_erased(app: Application) -> laravel::Result<()> {
    let owner = member(Role::Owner).await?;
    let site = store::add("Main", "example.org", "UTC").await?;
    app.delete(format!("/sites/{}", site.id))
        .acting_as(&owner)
        .form([("confirm", "wrong.org")])
        .await
        .assert_invalid(&["confirm"]);
    assert!(store::find(&site.id).await.is_ok());

    // The event store is not there, so the site goes and the erasure stays.
    app.delete(format!("/sites/{}", site.id))
        .acting_as(&owner)
        .form([("confirm", "example.org")])
        .await
        .assert_redirect_to("/sites");
    assert!(store::find(&site.id).await.is_err());
    assert!(
        store::due_erasures(Utc::now()).await?.is_empty(),
        "it waits for hits on their way"
    );
    let later = Utc::now() + Duration::minutes(6);
    assert_eq!(store::due_erasures(later).await?, vec![site.id.clone()]);

    let queued = format!("{{\"project_id\":\"{}\"}}", site.id);
    db::query!("INSERT INTO queue(kind,data) VALUES ('event',{queued})")
        .insert()
        .await?;
    assert!(ingestion::holds(&site.id).await?);
    db::query!("UPDATE erasures SET deleted_at = 0").update().await?;
    app.tick("sites.erase").await?;
    assert_eq!(store::due_erasures(later).await?.len(), 1, "a queued hit holds it back");
    db::query!("DELETE FROM queue").delete().await?;
    assert!(app.tick("sites.erase").await.is_err(), "the event store is down");
    assert_eq!(store::due_erasures(later).await?.len(), 1);
    Ok(())
}

#[laravel::test]
async fn a_new_secret_key_is_shown_once(app: Application) -> laravel::Result<()> {
    let owner = member(Role::Owner).await?;
    let site = store::add("Main", "example.org", "UTC").await?;
    let path = format!("/sites/{}/settings", site.id);
    let added = app
        .post(format!("/sites/{}/secret-keys", site.id))
        .acting_as(&owner)
        .await;
    added.assert_status(303);
    let first = visit(&app, &path).acting_as(&owner).with_cookies_from(&added).await;
    let page = page_of(&first);
    let key = page["props"]["once"]["newIngestKey"]
        .as_str()
        .unwrap_or_default()
        .to_owned();
    assert!(key.starts_with("ryvr_sk_"), "{page}");
    let again = page_of(&visit(&app, &path).acting_as(&owner).with_cookies_from(&first).await);
    assert!(again["props"]["once"]["newIngestKey"].is_null());
    let preview = again["props"]["secretKeys"][0]["preview"].as_str().unwrap_or_default();
    assert!(
        preview.ends_with(&key[key.len() - 4..]) && !preview.contains(&key[8..20]),
        "{preview}"
    );
    Ok(())
}
