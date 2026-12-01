use laravel::db::AnyTransaction;

pub async fn migrate(tx: &mut AnyTransaction<'_>) -> laravel::Result<()> {
    for statement in [
        // Sealed, so a copy of the data file does not reveal them.
        "ALTER TABLE users ADD COLUMN totp_secret TEXT NOT NULL DEFAULT ''",
        "ALTER TABLE users ADD COLUMN recovery_codes TEXT NOT NULL DEFAULT ''",
        "ALTER TABLE users ADD COLUMN totp_confirmed INTEGER NOT NULL DEFAULT 0",
        "ALTER TABLE users ADD COLUMN totp_last INTEGER NOT NULL DEFAULT 0",
        "ALTER TABLE users ADD COLUMN totp_failures INTEGER NOT NULL DEFAULT 0",
        "ALTER TABLE users ADD COLUMN totp_locked_until INTEGER NOT NULL DEFAULT 0",
        // Replaced by logins, which end with their user and have a lifetime of their own.
        "DROP TABLE sessions",
        "CREATE TABLE logins (
            id TEXT PRIMARY KEY, user_id INTEGER REFERENCES users(id) ON DELETE CASCADE,
            data TEXT NOT NULL, expires_at INTEGER NOT NULL
        )",
        "CREATE INDEX logins_user ON logins (user_id)",
        "CREATE INDEX logins_expiry ON logins (expires_at)",
        "CREATE TABLE invitations (
            id INTEGER PRIMARY KEY, email TEXT NOT NULL, role TEXT NOT NULL, token_hash TEXT NOT NULL UNIQUE,
            inviter TEXT NOT NULL, inviter_id INTEGER NOT NULL REFERENCES users(id) ON DELETE CASCADE,
            expires_at INTEGER NOT NULL
        )",
        "CREATE TABLE password_resets (
            token_hash TEXT PRIMARY KEY, user_id INTEGER NOT NULL REFERENCES users(id) ON DELETE CASCADE,
            expires_at INTEGER NOT NULL
        )",
        // Without a user, the key belongs to the install.
        "CREATE TABLE api_keys (
            id INTEGER PRIMARY KEY, user_id INTEGER REFERENCES users(id) ON DELETE CASCADE, name TEXT NOT NULL,
            token_hash TEXT NOT NULL UNIQUE, last_four TEXT NOT NULL, scopes TEXT NOT NULL, site_ids TEXT,
            created_at INTEGER NOT NULL, last_used_at INTEGER, expires_at INTEGER
        )",
    ] {
        tx.query(statement).statement().await?;
    }
    Ok(())
}
