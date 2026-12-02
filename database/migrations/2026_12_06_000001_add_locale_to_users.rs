use laravel::db::AnyTransaction;

pub async fn migrate(tx: &mut AnyTransaction<'_>) -> laravel::Result<()> {
    // Without a choice, the browser's language is used.
    tx.query("ALTER TABLE users ADD COLUMN locale TEXT")
        .statement()
        .await?;
    Ok(())
}
