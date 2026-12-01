use app::platform::clickhouse::{Client, Params, is_bad_data};
use laravel::testing::prelude::*;
use serde::Deserialize;

#[derive(Deserialize)]
struct Echo {
    value: String,
}

/// The requests the server really makes, against a real event store.
#[laravel::test]
async fn the_server_talks_to_the_event_store(_app: Application) -> laravel::Result<()> {
    let Ok(url) = std::env::var("RYVR_TEST_CLICKHOUSE_URL") else {
        return Ok(());
    };
    let user = std::env::var("RYVR_TEST_CLICKHOUSE_USER").unwrap_or_default();
    let password = std::env::var("RYVR_TEST_CLICKHOUSE_PASSWORD").unwrap_or_default();
    let admin = Client::new(&url, "default", &user, &password);
    for sql in [
        "DROP DATABASE IF EXISTS ryvr_rust_client_test",
        "CREATE DATABASE ryvr_rust_client_test",
    ] {
        admin.exec(sql, &Params::new()).await.unwrap();
    }
    let store = Client::new(&url, "ryvr_rust_client_test", &user, &password);
    assert_eq!(store.migrate().await.unwrap().len(), 5);
    assert!(store.migrate().await.unwrap().is_empty());

    for value in [
        "{p}",
        r"a'b\c",
        "tab	here
line",
        "'); DROP TABLE events; --",
        "é☃",
    ] {
        let rows: Vec<Echo> = store
            .select(
                "SELECT {v:String} AS value",
                &Params::from([("v".into(), value.into())]),
            )
            .await
            .unwrap();
        assert_eq!(rows[0].value, value);
    }
    assert!(
        store
            .select::<Echo>("INSERT INTO ryvr_migrations (name) VALUES ('x')", &Params::new())
            .await
            .is_err(),
        "a report may not write"
    );
    let bad = store
        .insert("events", &[r#"{"project_id":"not a uuid"}"#.into()], "t")
        .await
        .unwrap_err();
    assert!(is_bad_data(Some(&bad)), "{bad}");
    let wrong = Client::new(&url, "default", &user, "wrong");
    let error = wrong.ping().await.unwrap_err().to_string();
    assert!(!error.contains("wrong\"") && !error.contains(&password), "{error}");

    Ok(())
}
