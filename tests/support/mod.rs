//! What the tests of pages, the API and embeds share.
#![allow(dead_code)]

use std::collections::HashMap;
use std::sync::Arc;

use app::domains::identity::{Role, User};
use app::domains::reporting::access::{ApiKeys, Key, MemoryKeys};
use app::domains::sites::Site;
use app::platform::clickhouse::{Client, Params};
use chrono::Utc;
use laravel::foundation::ApplicationBuilder;
use laravel::testing::{TestResponse, prelude::*};
use serde_json::{Map, Value};
use uuid::Uuid;

fn setting(name: &str) -> String {
    std::env::var(name).unwrap_or_default()
}

/// An application on an event store database of its own, or on an address where nothing answers.
pub fn builder(database: &str) -> ApplicationBuilder {
    let builder = app::testing::configure().with_env("CLICKHOUSE_URL", "http://127.0.0.1:1");
    let url = setting("RYVR_TEST_CLICKHOUSE_URL");
    if url.is_empty() {
        return builder;
    }
    builder.with_envs([
        ("CLICKHOUSE_URL", url),
        ("CLICKHOUSE_DATABASE", database.to_owned()),
        ("CLICKHOUSE_USERNAME", setting("RYVR_TEST_CLICKHOUSE_USER")),
        ("CLICKHOUSE_PASSWORD", setting("RYVR_TEST_CLICKHOUSE_PASSWORD")),
    ])
}

pub fn unreachable() -> Application {
    app::testing::configure()
        .with_env("CLICKHOUSE_URL", "http://127.0.0.1:1")
        .create()
}

/// Empties the database. Without an event store, the test ends here.
pub async fn recreate(database: &str) -> bool {
    let url = setting("RYVR_TEST_CLICKHOUSE_URL");
    if url.is_empty() {
        return false;
    }
    let admin = Client::new(
        &url,
        "default",
        &setting("RYVR_TEST_CLICKHOUSE_USER"),
        &setting("RYVR_TEST_CLICKHOUSE_PASSWORD"),
    );
    for sql in [
        format!("DROP DATABASE IF EXISTS {database}"),
        format!("CREATE DATABASE {database}"),
    ] {
        admin.exec(&sql, &Params::new()).await.unwrap();
    }
    true
}

pub async fn event_store(app: &Application, database: &str) -> bool {
    let there = recreate(database).await;
    if there {
        app.resolve::<Client>().await.migrate().await.unwrap();
    }
    there
}

pub struct Event {
    pub path: &'static str,
    pub name: &'static str,
    pub visitor: u64,
    pub more: Value,
}

pub fn view(path: &'static str) -> Event {
    Event {
        path,
        name: "pageview",
        visitor: 7,
        more: json!({}),
    }
}

pub async fn seed(app: &Application, site: &Site, events: impl IntoIterator<Item = Event>) {
    let rows: Vec<_> = events
        .into_iter()
        .map(|e| {
            let mut row = Map::from_iter([
                ("project_id".to_owned(), json!(site.id)),
                ("organization_id".into(), json!(Uuid::nil())),
                (
                    "ts".into(),
                    json!(Utc::now().format("%Y-%m-%d %H:%M:%S%.3f").to_string()),
                ),
                ("event_id".into(), json!(Uuid::new_v4())),
                ("name".into(), json!(e.name)),
                ("visitor_id".into(), json!(e.visitor)),
                ("session_id".into(), json!(e.visitor)),
                ("hostname".into(), json!(site.domain)),
                ("pathname".into(), json!(e.path)),
                ("channel".into(), json!("Direct")),
                ("country".into(), json!("CA")),
            ]);
            row.extend(e.more.as_object().unwrap().clone());
            Value::Object(row).to_string()
        })
        .collect();
    let client = app.resolve::<Client>().await;
    client
        .insert("events", &rows, &Uuid::new_v4().to_string())
        .await
        .unwrap();
}

pub async fn member(role: Role) -> laravel::Result<User> {
    User::factory().state(move |user, _| user.role(role)).create().await
}

/// What the page received.
pub fn page_of(response: &TestResponse) -> Value {
    serde_json::to_value(response.assert_inertia().page()).unwrap()
}

pub fn key(id: &str, scope: &str) -> Key {
    Key {
        id: id.into(),
        scopes: vec![scope.into()],
        site_ids: None,
        owner_allowed: true,
    }
}

/// Each key opens with its own id as the token.
pub fn use_keys(app: &Application, keys: impl IntoIterator<Item = Key>) {
    let keys: HashMap<_, _> = keys.into_iter().map(|k| (k.id.clone(), k)).collect();
    app.swap_as(Arc::new(MemoryKeys(keys)) as Arc<dyn ApiKeys>);
}

pub fn check(response: &TestResponse, name: &str, status: u16, text: &str) {
    let body = response.text();
    assert_eq!(response.status().as_u16(), status, "{name}: {body}");
    assert!(body.contains(text), "{name}: {body}");
}
