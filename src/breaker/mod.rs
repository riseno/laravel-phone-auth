//! The per-country breaker: sends and verifications counted per country and hour in
//! `phone_auth_stats`, and sending to a country paused for the rest of the hour once its sends
//! pass a multiple of its usual, as SMS pumping makes them.

mod conversion;

use laravel::config::Section;
use laravel::db::{self, FromRow, col, values};
use laravel::event::Event;
use laravel::time::{Dates, Timestamp, ToSpan};

use crate::{Error, Phone, events};

pub use conversion::{Conversion, PendingConversion};

const STATS: &str = "phone_auth_stats";

/// The breaker's settings, read from the environment when the application starts:
///
/// | Variable | Default | What it sets |
/// | --- | --- | --- |
/// | `PHONE_AUTH_BREAKER_MULTIPLE` | `5` | How many times its hourly average over the last 7 days a country may get in an hour, 2 to 100 |
/// | `PHONE_AUTH_BREAKER_MINIMUM` | `20` | Codes a country may always get in an hour, whatever its average, 1 to 1,000,000 |
///
/// The average counts from the country's first hour of sends in the 7 days, and leaves paused
/// hours out, so a new app isn't held to its first quiet hours and an attack doesn't raise it.
///
/// ```no_run
/// use laravel::Application;
/// use laravel_phone_auth::BreakerConfig;
///
/// let app = Application::configure().with_config(|config, _| {
///     config.section_mut::<BreakerConfig>().minimum = 100;
/// });
/// # let _ = app;
/// ```
#[derive(Clone, Debug, Section)]
#[non_exhaustive]
pub struct BreakerConfig {
    /// How many times its hourly average a country may get in an hour.
    #[env("PHONE_AUTH_BREAKER_MULTIPLE", default = 5)]
    pub multiple: i64,
    /// How many codes a country may always get in an hour.
    #[env("PHONE_AUTH_BREAKER_MINIMUM", default = 20)]
    pub minimum: i64,
}

impl BreakerConfig {
    /// The error for a setting out of its range.
    pub(crate) fn check(&self) -> Result<(), Error> {
        crate::config::within(
            "PHONE_AUTH_BREAKER_MULTIPLE",
            self.multiple,
            2,
            100,
            "times the average",
        )?;
        crate::config::within(
            "PHONE_AUTH_BREAKER_MINIMUM",
            self.minimum,
            1,
            1_000_000,
            "codes",
        )
    }
}

/// The breaker paused sending to `country` for the rest of the hour: `sent` codes went there this
/// hour, against `baseline` an hour over the last 7 days. Sends there are `CountryPaused` until the
/// hour ends. Alert on it: it's what SMS pumping looks like.
///
/// ```no_run
/// use laravel::event::{Event, listener};
/// use laravel_phone_auth::CountryPaused;
///
/// #[listener]
/// pub async fn alert(event: Event<CountryPaused>) -> laravel::Result<()> {
///     tracing::error!(country = event.country, sent = event.sent, baseline = event.baseline, "codes paused");
///     Ok(())
/// }
/// ```
#[derive(Clone, Debug, Event)]
#[non_exhaustive]
pub struct CountryPaused {
    pub country: String,
    pub sent: u64,
    pub baseline: f64,
}

/// Sending to `country` goes on: the first send to it after an hour the breaker paused.
///
/// ```no_run
/// use laravel::event::{Event, listener};
/// use laravel_phone_auth::CountryResumed;
///
/// #[listener]
/// pub async fn resolve(event: Event<CountryResumed>) -> laravel::Result<()> {
///     tracing::info!(country = event.country, "codes resumed");
///     Ok(())
/// }
/// ```
#[derive(Clone, Debug, Event)]
#[non_exhaustive]
pub struct CountryResumed {
    pub country: String,
}

/// Count a send to `phone`'s country this hour, or refuse it once the country has had this hour's
/// most: `PHONE_AUTH_BREAKER_MULTIPLE` times its hourly average, and at least
/// `PHONE_AUTH_BREAKER_MINIMUM`. The count and the check are one `UPDATE`, so every server stops
/// at the same count, and the send that finds the most reached pauses the country, once.
pub(crate) async fn count(phone: &Phone) -> laravel::Result<Result<(), Error>> {
    let config = laravel::config().section::<BreakerConfig>().clone();
    let (country, hour) = (phone.country(), this_hour()?);
    if started(country, hour).await? && last_paused(country, hour).await? {
        events::dispatch(CountryResumed {
            country: country.to_owned(),
        })
        .await;
    }
    let baseline = baseline(country, hour).await?;
    let most = ((baseline * config.multiple as f64).ceil() as i64).max(config.minimum);
    let this = db::table(STATS).filter(col("country").eq(country) & col("hour").eq(hour));
    let counted = this
        .clone()
        .filter(col("paused").eq(false) & col("sent").lt(most))
        .increment("sent", 1)
        .await?;
    if counted == 1 {
        return Ok(Ok(()));
    }
    let paused = this
        .filter(col("paused").eq(false))
        .update(values! { paused: true })
        .await?;
    if paused == 1 {
        events::dispatch(CountryPaused {
            country: country.to_owned(),
            sent: u64::try_from(most)?,
            baseline,
        })
        .await;
    }
    Ok(Err(Error::CountryPaused {
        country: country.to_owned(),
    }))
}

/// Uncount a send the driver couldn't make, so `sent` is codes that went out.
pub(crate) async fn give_back(phone: &Phone) -> laravel::Result<()> {
    db::table(STATS)
        .filter(
            col("country").eq(phone.country()) & col("hour").eq(this_hour()?) & col("sent").gt(0),
        )
        .decrement("sent", 1)
        .await?;
    Ok(())
}

/// Count a verification for `phone`'s country this hour.
pub(crate) async fn verified(phone: &Phone) -> laravel::Result<()> {
    let (country, hour) = (phone.country(), this_hour()?);
    started(country, hour).await?;
    db::table(STATS)
        .filter(col("country").eq(country) & col("hour").eq(hour))
        .increment("verified", 1)
        .await?;
    Ok(())
}

/// Make `country`'s row for `hour`, and say whether this call made it.
async fn started(country: &str, hour: Timestamp) -> laravel::Result<bool> {
    let made = db::table(STATS)
        .insert_or_ignore(values! {
            country: country,
            hour: hour,
            sent: 0_i64,
            verified: 0_i64,
            paused: false,
        })
        .await?;
    Ok(made == 1)
}

/// Whether the breaker paused `country`'s last hour of sends before `hour`.
async fn last_paused(country: &str, hour: Timestamp) -> laravel::Result<bool> {
    let paused: Option<bool> = db::table(STATS)
        .filter(col("country").eq(country) & col("hour").lt(hour))
        .latest("hour")
        .value("paused")
        .await?;
    Ok(paused.unwrap_or(false))
}

/// `country`'s sends an hour in the 7 days before `hour`, counted from its first hour of sends in
/// them, paused hours left out.
async fn baseline(country: &str, hour: Timestamp) -> laravel::Result<f64> {
    #[derive(FromRow)]
    struct Counted {
        hour: Timestamp,
        sent: i64,
    }
    let counted: Vec<Counted> = db::table(STATS)
        .select(["hour", "sent"])
        .filter(
            col("country").eq(country)
                & col("hour").ge(hour.minus(7.days()))
                & col("hour").lt(hour)
                & col("paused").eq(false),
        )
        .get()
        .await?;
    let Some(first) = counted.iter().map(|counted| counted.hour).min() else {
        return Ok(0.0);
    };
    let hours = (hour.as_second() - first.as_second()) / 3_600;
    let sent: i64 = counted.iter().map(|counted| counted.sent).sum();
    Ok(sent as f64 / hours as f64)
}

/// The start of the hour it is.
fn this_hour() -> laravel::Result<Timestamp> {
    let now = laravel::now().timestamp().as_second();
    Ok(Timestamp::from_second(now - now.rem_euclid(3_600))?)
}
