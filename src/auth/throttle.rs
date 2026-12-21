//! The send limits: the framework's rate limiter, whose counts live in the cache store every
//! server shares, each taken by one compare-and-swap.

use std::net::IpAddr;

use laravel::rate_limit::{self, Limit, TooManyAttempts};
use laravel::time::ToSpan;

use crate::{Error, Phone, PhoneAuthConfig};

/// Count a send against every limit it falls under, or say how long until it may go. The
/// client's limits come first, so a client over its own can't use up a number's; then the
/// number's, shortest first. A refused send takes nothing from the limits after the one that
/// refused it.
pub(crate) async fn count(
    phone: &Phone,
    ip: Option<IpAddr>,
    device: Option<&str>,
    config: &PhoneAuthConfig,
) -> laravel::Result<Result<(), Error>> {
    let mut limits = Vec::new();
    if let Some(device) = device {
        limits.push((
            format!("phone-auth:device:{device}"),
            Limit::per_hour(most(config.device_sends_per_hour)),
        ));
    }
    if let Some(ip) = ip {
        limits.push((
            format!("phone-auth:ip:{}", network(ip)),
            Limit::per_hour(most(config.ip_sends_per_hour)),
        ));
    }
    limits.extend(number(phone, config));
    for (key, limit) in limits {
        if let Err(refused) = rate_limit::attempt(&key, limit).await? {
            return Ok(Err(Error::TooManySends {
                retry_after: seconds(&refused),
            }));
        }
    }
    Ok(Ok(()))
}

/// How many seconds until `phone`'s limits allow its next code.
pub(crate) async fn resend_after(phone: &Phone, config: &PhoneAuthConfig) -> laravel::Result<u64> {
    let mut wait = 0;
    for (key, limit) in number(phone, config) {
        if let Err(refused) = rate_limit::check(&key, limit).await? {
            wait = wait.max(seconds(&refused));
        }
    }
    Ok(wait)
}

/// The number's limits, shortest first.
fn number(phone: &Phone, config: &PhoneAuthConfig) -> [(String, Limit); 3] {
    let e164 = phone.e164();
    [
        (
            format!("phone-auth:number:{e164}:resend"),
            Limit::per(1, config.resend_seconds.seconds()),
        ),
        (
            format!("phone-auth:number:{e164}:hour"),
            Limit::per_hour(most(config.sends_per_hour)),
        ),
        (
            format!("phone-auth:number:{e164}:day"),
            Limit::per_day(most(config.sends_per_day)),
        ),
    ]
}

/// A setting's limit, which boot checks is at least 1.
fn most(setting: i64) -> u32 {
    u32::try_from(setting.max(1)).unwrap_or(u32::MAX)
}

/// The wait in whole seconds, rounded up, so a client that waits that long gets through.
fn seconds(refused: &TooManyAttempts) -> u64 {
    u64::try_from(refused.retry_after().as_millis().div_ceil(1_000)).unwrap_or(u64::MAX)
}

/// What one client is, for its limit: an IPv4 address, or an IPv6 address's /64, which a single
/// home or phone is usually given whole.
fn network(ip: IpAddr) -> String {
    match ip {
        IpAddr::V4(ip) => ip.to_string(),
        IpAddr::V6(ip) => {
            let [a, b, c, d, ..] = ip.segments();
            format!("{a:x}:{b:x}:{c:x}:{d:x}::/64")
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_ipv6_network_counts_as_one_client() {
        let ip = |text: &str| network(text.parse().unwrap());
        assert_eq!(ip("203.0.113.7"), "203.0.113.7");
        assert_eq!(ip("2001:db8:1:2:aaaa::1"), "2001:db8:1:2::/64");
        assert_eq!(ip("2001:db8:1:2:aaaa::1"), ip("2001:db8:1:2:ffff::9"));
        assert_ne!(ip("2001:db8:1:2::1"), ip("2001:db8:1:3::1"));
    }
}
