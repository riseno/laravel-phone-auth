//! `PhoneAuth::conversion()`: each country's codes sent against codes verified.

use std::collections::BTreeMap;
use std::future::{Future, IntoFuture};
use std::pin::Pin;

use laravel::db::{self, FromRow, col};
use laravel::time::{Dates, Span, ToSpan};
use serde::Serialize;

use super::{STATS, this_hour};
use crate::PhoneAuth;

impl PhoneAuth {
    /// Each country's codes sent and verified over the last 7 days, or the span
    /// [`since`](PendingConversion::since) gives, most sent first, once awaited. SMS pumping shows
    /// as sends nobody verifies; `phone-auth:conversion` prints the same.
    ///
    /// ```no_run
    /// use laravel_phone_auth::PhoneAuth;
    ///
    /// # async fn example() -> laravel::Result<()> {
    /// for country in PhoneAuth::conversion().await? {
    ///     println!("{}: {} sent, {} verified", country.country, country.sent, country.verified);
    /// }
    /// # Ok(()) }
    /// ```
    pub fn conversion() -> PendingConversion {
        PendingConversion { since: 7.days() }
    }
}

/// The question [`PhoneAuth::conversion`] asks: awaiting it gives a [`Conversion`] for each
/// country with codes in the span.
#[must_use = "the counts are read only when this is awaited"]
pub struct PendingConversion {
    since: Span,
}

impl PendingConversion {
    /// Count the hours from `span` ago, such as `30.days()`, instead of 7 days. The hour it is
    /// counts too.
    ///
    /// ```no_run
    /// use laravel::time::ToSpan;
    ///
    /// # async fn example() -> laravel::Result<()> {
    /// let today = laravel_phone_auth::PhoneAuth::conversion().since(24.hours()).await?;
    /// # Ok(()) }
    /// ```
    pub fn since(mut self, span: Span) -> Self {
        self.since = span;
        self
    }
}

impl IntoFuture for PendingConversion {
    type Output = laravel::Result<Vec<Conversion>>;
    type IntoFuture = Pin<Box<dyn Future<Output = Self::Output> + Send>>;

    fn into_future(self) -> Self::IntoFuture {
        Box::pin(async move {
            #[derive(FromRow)]
            struct Counted {
                country: String,
                sent: i64,
                verified: i64,
            }
            let counted: Vec<Counted> = db::table(STATS)
                .select(["country", "sent", "verified"])
                .filter(col("hour").ge(this_hour()?.minus(self.since)))
                .get()
                .await?;
            let mut countries = BTreeMap::<String, (u64, u64)>::new();
            for counted in counted {
                let totals = countries.entry(counted.country).or_default();
                totals.0 += u64::try_from(counted.sent)?;
                totals.1 += u64::try_from(counted.verified)?;
            }
            let mut conversion: Vec<Conversion> = countries
                .into_iter()
                .map(|(country, (sent, verified))| Conversion {
                    country,
                    sent,
                    verified,
                })
                .collect();
            conversion.sort_by_key(|country| std::cmp::Reverse(country.sent));
            Ok(conversion)
        })
    }
}

/// A country's codes over a span, from [`PhoneAuth::conversion`]: how many went out, and how many
/// were verified. It serializes as `{"country", "sent", "verified"}`.
///
/// ```no_run
/// # async fn example() -> laravel::Result<()> {
/// let countries = laravel_phone_auth::PhoneAuth::conversion().await?;
/// let unverified = countries.iter().filter(|country| country.verified * 2 < country.sent);
/// # Ok(()) }
/// ```
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[non_exhaustive]
pub struct Conversion {
    /// The ISO 3166 region, such as `"GB"`.
    pub country: String,
    /// Codes that went out.
    pub sent: u64,
    /// Codes that were verified.
    pub verified: u64,
}
