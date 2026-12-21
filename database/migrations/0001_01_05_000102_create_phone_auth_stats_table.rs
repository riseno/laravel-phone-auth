use laravel::db::Transaction;

pub async fn migrate(tx: &mut Transaction<'_>) -> laravel::Result<()> {
    // Sends and verifications per country and hour, for the breaker and `phone-auth:conversion`.
    // `sent` is counted by an `UPDATE .. WHERE sent < most AND NOT paused`, so the breaker trips
    // at the same count on every server; `paused` is set once, by the send that found it over.
    tx.schema()
        .create("phone_auth_stats", |table| {
            table.id();
            table.string("country").length(3);
            table.timestamp("hour");
            table.big_integer("sent").default(0);
            table.big_integer("verified").default(0);
            table.boolean("paused").default(false);
            table.unique(["country", "hour"]);
        })
        .await?;
    Ok(())
}
