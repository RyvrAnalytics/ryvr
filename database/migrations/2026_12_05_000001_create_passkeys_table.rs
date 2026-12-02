use laravel::db::AnyTransaction;

pub async fn migrate(tx: &mut AnyTransaction<'_>) -> laravel::Result<()> {
    // The credential holds the public key and the counter, which is not secret.
    tx.query(
        "CREATE TABLE passkeys (
            id INTEGER PRIMARY KEY, user_id INTEGER NOT NULL REFERENCES users(id) ON DELETE CASCADE,
            name TEXT NOT NULL, credential_id TEXT NOT NULL UNIQUE, credential TEXT NOT NULL,
            created_at INTEGER NOT NULL, last_used_at INTEGER
        )",
    )
    .statement()
    .await?;
    tx.query("CREATE INDEX passkeys_user ON passkeys (user_id)")
        .statement()
        .await?;
    Ok(())
}
