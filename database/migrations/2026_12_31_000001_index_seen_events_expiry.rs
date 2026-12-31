use laravel::db::AnyTransaction;

pub async fn migrate(tx: &mut AnyTransaction<'_>) -> laravel::Result<()> {
    tx.query("CREATE INDEX seen_events_expiry ON seen_events (expires_at)")
        .statement()
        .await?;
    Ok(())
}
