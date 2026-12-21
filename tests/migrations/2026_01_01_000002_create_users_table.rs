use laravel::db::Transaction;

/// The app's users, for the `sanctum` feature's tests: laravel-sanctum needs an `i64` key.
pub async fn migrate(tx: &mut Transaction<'_>) -> laravel::Result<()> {
    tx.schema()
        .create("users", |table| {
            table.id();
            table.string("phone").length(16).unique();
            table.timestamps();
        })
        .await
}
