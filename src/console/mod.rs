//! `phone-auth:prune`, scheduled hourly, and `phone-auth:conversion`.

use laravel::console::{Console, clap};
use laravel::container::Registrar;
use laravel::time::ToSpan;

use crate::{BreakerConfig, PhoneAuth, breaker, codes};

/// Delete the codes that expired, with the numbers they were for: a number that never signed in
/// is kept no longer than its code works, and an hour. Forget, too, the numbers the breaker
/// remembers that haven't verified in `PHONE_AUTH_BREAKER_REMEMBER_DAYS`.
#[derive(clap::Parser)]
#[command(name = "phone-auth:prune")]
pub(crate) struct Prune;

#[laravel::console::command]
impl Prune {
    async fn handle(self, console: &mut Console) -> laravel::Result<()> {
        let pruned = codes::prune().await?;
        console.info(format!("Pruned {pruned} expired codes."));
        let days = laravel::config().section::<BreakerConfig>().remember_days;
        let forgotten = breaker::forget(days).await?;
        let numbers = if forgotten == 1 { "number" } else { "numbers" };
        console.info(format!(
            "Forgot {forgotten} {numbers} not verified in {days} days."
        ));
        Ok(())
    }
}

/// Print each country's codes sent and verified, most sent first: SMS pumping shows as sends
/// nobody verifies.
#[derive(clap::Parser)]
#[command(name = "phone-auth:conversion")]
pub(crate) struct ShowConversion {
    /// How many days back to count.
    #[arg(long, default_value_t = 7)]
    days: u16,
}

#[laravel::console::command]
impl ShowConversion {
    async fn handle(self, console: &mut Console) -> laravel::Result<()> {
        let countries = PhoneAuth::conversion()
            .since(i64::from(self.days).days())
            .await?;
        console.table(
            ["Country", "Sent", "Verified", "Verified %"],
            countries.iter().map(|country| {
                let rate = match country.sent {
                    0 => "-".to_owned(),
                    sent => (country.verified * 100 / sent).to_string(),
                };
                [
                    country.country.clone(),
                    country.sent.to_string(),
                    country.verified.to_string(),
                    rate,
                ]
            }),
        );
        Ok(())
    }
}

/// Register the commands and the schedule.
pub(crate) fn register(app: &mut Registrar) {
    app.commands().add::<Prune>();
    app.commands().add::<ShowConversion>();
    app.schedule().command("phone-auth:prune").hourly();
}
