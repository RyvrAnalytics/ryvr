use laravel::config::database::{ConnectionConfig, Database};
use laravel::config::{self, Env};

/// SQLite has one writer, so one connection avoids waiting for locks and failing on them. The
/// write-ahead log lets a commit be one append.
const SQLITE: &str = "PRAGMA journal_mode = WAL; PRAGMA synchronous = NORMAL; PRAGMA busy_timeout = 5000; \
    PRAGMA foreign_keys = ON";

#[config::section]
fn database(env: &Env) -> Database {
    let mut database = Database::from_env(env);

    database
        .add_connection(
            "sqlite",
            ConnectionConfig::new("sqlite://storage/app/ryvr.db?mode=rwc")
                .max_connections(1)
                .initialize(SQLITE),
        )
        .apply_env(env);

    database
}
