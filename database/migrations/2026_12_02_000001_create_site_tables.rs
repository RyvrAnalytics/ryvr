use laravel::db::AnyTransaction;

pub async fn migrate(tx: &mut AnyTransaction<'_>) -> laravel::Result<()> {
    for statement in [
        "CREATE TABLE sites (
            id TEXT PRIMARY KEY, name TEXT NOT NULL, domain TEXT NOT NULL, ingest_key TEXT NOT NULL UNIQUE,
            allowed_hostnames TEXT NOT NULL DEFAULT '[]', hash_routing INTEGER NOT NULL DEFAULT 0,
            timezone TEXT NOT NULL DEFAULT 'UTC', environment TEXT NOT NULL DEFAULT 'production',
            created_at INTEGER NOT NULL, archived_at INTEGER
        )",
        "CREATE TABLE goals (
            id INTEGER PRIMARY KEY, site_id TEXT NOT NULL REFERENCES sites(id) ON DELETE CASCADE,
            name TEXT NOT NULL, type TEXT NOT NULL, value TEXT NOT NULL
        )",
        // A deleted site whose events are still being erased.
        "CREATE TABLE erasures (site_id TEXT PRIMARY KEY, deleted_at INTEGER NOT NULL)",
        // Without a site, the rule is for every site.
        "CREATE TABLE exclusion_rules (
            id INTEGER PRIMARY KEY, site_id TEXT REFERENCES sites(id) ON DELETE CASCADE, field TEXT NOT NULL,
            operator TEXT NOT NULL, value TEXT NOT NULL, note TEXT NOT NULL DEFAULT '', enabled INTEGER NOT NULL DEFAULT 1
        )",
        "CREATE TABLE settings (name TEXT PRIMARY KEY, value TEXT NOT NULL)",
    ] {
        tx.query(statement).statement().await?;
    }
    Ok(())
}
