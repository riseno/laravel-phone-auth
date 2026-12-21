use laravel::db::Transaction;

pub async fn migrate(tx: &mut Transaction<'_>) -> laravel::Result<()> {
    // The one code a number may have waiting, as its HMAC: a new one replaces it, so only the
    // newest works. `attempts` counts its tries, by an `UPDATE .. WHERE attempts < max`.
    tx.schema()
        .create("phone_auth_codes", |table| {
            table.id();
            table.string("phone").length(16).unique();
            table.string("code_hash").length(64);
            table.integer("attempts").default(0);
            table.timestamp("expires_at").index();
            table.timestamp("created_at");
        })
        .await?;
    Ok(())
}
