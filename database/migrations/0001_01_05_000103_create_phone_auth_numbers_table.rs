use laravel::db::Transaction;

pub async fn migrate(tx: &mut Transaction<'_>) -> laravel::Result<()> {
    // Each number that verified, as its HMAC under a key derived from APP_KEY, never the number:
    // while the breaker pauses its country it still gets codes. `phone-auth:prune` deletes those
    // not verified in PHONE_AUTH_BREAKER_REMEMBER_DAYS.
    tx.schema()
        .create("phone_auth_numbers", |table| {
            table.id();
            table.string("phone_hash").length(64).unique();
            table.timestamp("verified_at").index();
        })
        .await?;
    Ok(())
}
