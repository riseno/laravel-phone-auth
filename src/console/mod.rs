//! `phone-auth:prune`, scheduled hourly.

use laravel::console::{Console, clap};
use laravel::container::Registrar;

use crate::codes;

/// Delete the codes that expired, with the numbers they were for: a number that never signed in
/// is kept no longer than its code works, and an hour.
#[derive(clap::Parser)]
#[command(name = "phone-auth:prune")]
pub(crate) struct Prune;

#[laravel::console::command]
impl Prune {
    async fn handle(self, console: &mut Console) -> laravel::Result<()> {
        let pruned = codes::prune().await?;
        console.info(format!("Pruned {pruned} expired codes."));
        Ok(())
    }
}

/// Register the command and its schedule.
pub(crate) fn register(app: &mut Registrar) {
    app.commands().add::<Prune>();
    app.schedule().command("phone-auth:prune").hourly();
}
