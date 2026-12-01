use laravel::db::AnyTransaction;

pub async fn migrate(tx: &mut AnyTransaction<'_>) -> laravel::Result<()> {
    for statement in [
        "CREATE TABLE secret_keys (
            id INTEGER PRIMARY KEY, site_id TEXT NOT NULL REFERENCES sites(id) ON DELETE CASCADE,
            token_hash TEXT NOT NULL UNIQUE, last_four TEXT NOT NULL
        )",
        "CREATE TABLE daily_salts (day TEXT PRIMARY KEY, salt TEXT NOT NULL)",
        "CREATE TABLE visits (
            site_id TEXT NOT NULL, visitor_id TEXT NOT NULL, session_id TEXT NOT NULL, source TEXT NOT NULL,
            expires_at INTEGER NOT NULL, PRIMARY KEY (site_id, visitor_id)
        ) WITHOUT ROWID",
        "CREATE INDEX visits_expiry ON visits (expires_at)",
        "CREATE TABLE queue (id INTEGER PRIMARY KEY AUTOINCREMENT, kind TEXT NOT NULL, data TEXT NOT NULL)",
        "CREATE TABLE seen_events (id TEXT PRIMARY KEY, expires_at INTEGER NOT NULL) WITHOUT ROWID",
        // Events the event store could not read, kept for a month.
        "CREATE TABLE rejected_events (
            id INTEGER PRIMARY KEY, data TEXT NOT NULL, reason TEXT NOT NULL, created_at INTEGER NOT NULL
        )",
    ] {
        tx.query(statement).statement().await?;
    }
    Ok(())
}
