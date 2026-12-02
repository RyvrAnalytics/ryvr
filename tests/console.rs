//! The maintenance commands.

mod support;

use app::domains::identity::{Role, two_factor};
use app::domains::sites::store;
use app::platform::clickhouse::{Client, Params};
use chrono::{Duration, Utc};
use laravel::testing::prelude::*;
use serde_json::json;
use support::{member, page_of};

const DATABASE: &str = "ryvr_console_test";

fn with_address() -> Application {
    app::testing::configure()
        .with_env("APP_URL", "https://analytics.example.com")
        .create()
}

fn keeping_two_months() -> Application {
    support::builder(DATABASE)
        .with_env("RYVR_RETENTION_MONTHS", "2")
        .create()
}

#[laravel::test]
async fn a_site_is_added_and_its_key_printed(app: Application) -> laravel::Result<()> {
    let added = app.command("ryvr:site-add https://Shop.Example.org/").await;
    added.assert_successful();
    let sites = store::active().await?;
    assert_eq!(sites.len(), 1);
    assert_eq!(sites[0].domain, "shop.example.org");
    assert_eq!(sites[0].name, "shop.example.org");
    assert_eq!(sites[0].timezone, "UTC");
    assert_eq!(added.output().trim(), sites[0].ingest_key);

    for bad in ["'not a domain'", "javascript:alert(1)"] {
        app.command(&format!("ryvr:site-add {bad}"))
            .await
            .assert_exit_code(1)
            .assert_output_missing("ryvr_");
    }
    assert_eq!(store::active().await?.len(), 1);
    Ok(())
}

#[laravel::test(app = with_address)]
async fn a_reset_link_is_printed_for_an_hour(app: Application) -> laravel::Result<()> {
    member(Role::Viewer).await?;
    let ada = app::domains::identity::User::factory()
        .state(|user, _| user.email("ada@example.com".to_owned()))
        .create()
        .await?;
    let printed = app.command("ryvr:reset-password ADA@example.com").await;
    printed.assert_successful();
    let link = printed.output().trim().to_owned();
    let token = link
        .strip_prefix("https://analytics.example.com/reset-password/")
        .unwrap_or_default();
    assert_eq!(token.len(), 40, "{link}");

    let page = page_of(&app.get(format!("/reset-password/{token}")).await);
    assert_eq!(page["component"], "auth/ResetPassword");
    assert_eq!(page["props"]["email"], ada.email);
    app.travel(61.minutes());
    app.get(format!("/reset-password/{token}"))
        .await
        .assert_redirect_to("/login?expired=1");

    app.command("ryvr:reset-password nobody@example.com")
        .await
        .assert_exit_code(1)
        .assert_output_missing("reset-password")
        .assert_error_output_missing("nobody");
    Ok(())
}

#[laravel::test]
async fn two_factor_is_turned_off(app: Application) -> laravel::Result<()> {
    let ada = member(Role::Owner).await?;
    two_factor::enable(ada.id).await?;
    let two = two_factor::find(ada.id).await?.unwrap();
    assert!(two_factor::confirm(ada.id, &two).await?);

    app.command(&format!("ryvr:disable-2fa {}", ada.email))
        .await
        .assert_successful();
    let two = two_factor::find(ada.id).await?.unwrap();
    assert!(!two.confirmed && two.secret.is_empty() && two.codes.is_empty());
    app.command("ryvr:disable-2fa nobody@example.com")
        .await
        .assert_exit_code(1)
        .assert_error_output_missing("nobody");
    Ok(())
}

#[laravel::test]
async fn without_a_retention_period_everything_is_kept(app: Application) -> laravel::Result<()> {
    store::add("Main", "example.org", "UTC").await?;
    // Nothing is asked of the event store, which is not there.
    app.command("ryvr:prune")
        .await
        .assert_successful()
        .assert_output_missing("Deleted");
    Ok(())
}

#[laravel::test(app = keeping_two_months)]
async fn old_events_are_pruned_by_whole_months(app: Application) -> laravel::Result<()> {
    let active = store::add("Main", "example.org", "UTC").await?;
    let archived = store::add("Old", "old.example.org", "UTC").await?;
    store::archive(&archived.id).await?;
    if !support::event_store(&app, DATABASE).await {
        let failed = app.command("ryvr:prune").await;
        failed.assert_exit_code(1).assert_error_output_missing("127.0.0.1");
        assert!(app.tick("events.prune").await.is_err());
        return Ok(());
    }
    let events = app.resolve::<Client>().await;
    let now = Utc::now();
    // Two whole months before this one start at most 92 days ago, and at least 59.
    let (old, recent) = (now - Duration::days(100), now - Duration::days(20));
    for site in [&active.id, &archived.id] {
        let rows: Vec<_> = [old, recent]
            .iter()
            .map(|at| {
                json!({"project_id": site, "ts": at.to_rfc3339(), "name": "pageview", "pathname": "/"}).to_string()
            })
            .collect();
        events.insert("events", &rows, &format!("events {site}")).await.unwrap();
        let drops: Vec<_> = [old, now]
            .iter()
            .map(|at| {
                json!({"project_id": site, "day": at.format("%Y-%m-%d").to_string(), "reason": "rule", "hits": 1})
                    .to_string()
            })
            .collect();
        events
            .insert("ingest_drops", &drops, &format!("drops {site}"))
            .await
            .unwrap();
    }

    app.command("ryvr:prune")
        .await
        .assert_successful()
        .assert_output_contains("Deleted the events before");
    for site in [&active.id, &archived.id] {
        let params = Params::from([("site".into(), site.as_str().into())]);
        let kept = events
            .exec("SELECT count() FROM events WHERE project_id = {site:UUID}", &params)
            .await
            .unwrap();
        assert_eq!(kept, "1\n", "events of {site}");
        let drops = events
            .exec(
                "SELECT sum(hits) FROM ingest_drops WHERE project_id = {site:UUID}",
                &params,
            )
            .await
            .unwrap();
        assert_eq!(drops, "1\n", "drops of {site}");
    }

    // The daily prune does the same.
    let rows =
        [json!({"project_id": active.id, "ts": old.to_rfc3339(), "name": "pageview", "pathname": "/"}).to_string()];
    events.insert("events", &rows, "late").await.unwrap();
    app.tick("events.prune").await?;
    let params = Params::from([("site".into(), active.id.as_str().into())]);
    let kept = events
        .exec("SELECT count() FROM events WHERE project_id = {site:UUID}", &params)
        .await
        .unwrap();
    assert_eq!(kept, "1\n");
    Ok(())
}
