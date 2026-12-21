//! Our own codes, for the drivers that deliver a code rather than make one: one row a number in
//! `phone_auth_codes`, holding the newest code's HMAC, when it expires and how many tries it had.
//! Every step is one statement the database runs alone, so the count and the spending hold on any
//! number of servers.

pub(crate) mod crypto;

use laravel::db::{self, col, values};
use laravel::time::ToSpan;

use crate::{Error, Phone, PhoneAuthConfig};

/// Make a code for `phone`, replacing any it had, and give it back to deliver. Only its HMAC is
/// kept.
pub(crate) async fn issue(phone: &Phone, config: &PhoneAuthConfig) -> laravel::Result<String> {
    let code = crypto::random_code(usize::try_from(config.code_length)?)?;
    let now = laravel::now();
    db::table("phone_auth_codes")
        .upsert(
            values! {
                phone: phone.e164(),
                code_hash: crypto::digest(phone, &code)?,
                attempts: 0,
                expires_at: now.checked_add(config.code_minutes.minutes())?.timestamp(),
                created_at: now.timestamp(),
            },
            ["phone"],
            ["code_hash", "attempts", "expires_at", "created_at"],
        )
        .await?;
    Ok(code)
}

/// Check `code` against `phone`'s newest code, and spend it if it matches, so it passes once.
///
/// The code is read, then compared, then a match is spent by the one `DELETE`, and a miss
/// counted by the one `UPDATE`, that finds that code unexpired with tries left. So tries at once
/// on several servers can't pass `PHONE_AUTH_MAX_ATTEMPTS` between them, and a try is only ever
/// compared with the code it's spent or counted on, not a newer one sent meanwhile. A try that
/// finds no such row lost a race, and answers as the code now stands, whatever was typed: the
/// losers of a race for the right code hear what a used code gets.
pub(crate) async fn check(
    phone: &Phone,
    code: &str,
    config: &PhoneAuthConfig,
) -> laravel::Result<Result<(), Error>> {
    let now = laravel::now().timestamp();
    let waiting = db::table("phone_auth_codes")
        .filter(col("phone").eq(phone.e164()) & col("expires_at").gt(now));
    let Some(code_hash) = waiting.clone().value::<String>("code_hash").await? else {
        return Ok(Err(Error::ExpiredCode));
    };
    // By `phone`, as every statement here is: on MySQL, finding the row by its primary key
    // instead would lock the two indexes in the other order, and deadlock with a try at once.
    let this = waiting
        .clone()
        .filter(col("code_hash").eq(&code_hash) & col("attempts").lt(config.max_attempts));
    let right = crypto::matches(phone, &typed(code), &code_hash)?;
    let changed = if right {
        this.delete().await?
    } else {
        this.increment("attempts", 1).await?
    };
    if changed == 1 {
        return Ok(if right {
            Ok(())
        } else {
            Err(Error::InvalidCode)
        });
    }
    Ok(Err(match waiting.value::<String>("code_hash").await? {
        // Spent on another server.
        None => Error::ExpiredCode,
        Some(newest) if newest == code_hash => Error::TooManyAttempts,
        // Replaced by a newer code.
        Some(_) => Error::InvalidCode,
    }))
}

/// `code` as the person typed it, without the spaces and dashes people put between the digits
/// of a code from a text.
pub(crate) fn typed(code: &str) -> String {
    code.chars()
        .filter(|c| !c.is_whitespace() && *c != '-')
        .collect()
}

/// Delete the codes that expired, with the numbers they were for, and say how many.
pub(crate) async fn prune() -> laravel::Result<u64> {
    db::table("phone_auth_codes")
        .filter(col("expires_at").le(laravel::now().timestamp()))
        .delete()
        .await
}
