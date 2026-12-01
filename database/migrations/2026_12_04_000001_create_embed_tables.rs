use laravel::db::AnyTransaction;

pub async fn migrate(tx: &mut AnyTransaction<'_>) -> laravel::Result<()> {
    for statement in [
        // Without a list of sites, the key covers every site.
        "CREATE TABLE embed_keys (
            id INTEGER PRIMARY KEY, public_id TEXT NOT NULL UNIQUE, name TEXT NOT NULL, secret TEXT NOT NULL,
            last_four TEXT NOT NULL, origins TEXT NOT NULL, site_ids TEXT, widgets TEXT NOT NULL,
            max_ttl INTEGER NOT NULL, creator TEXT NOT NULL, created_at INTEGER NOT NULL, last_used_at INTEGER
        )",
        "CREATE TABLE revoked_tokens (jti TEXT PRIMARY KEY, expires_at INTEGER NOT NULL) WITHOUT ROWID",
    ] {
        tx.query(statement).statement().await?;
    }
    Ok(())
}
