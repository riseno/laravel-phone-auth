//! Who sends the codes, as `PHONE_AUTH_DRIVER` names it, each behind the Cargo feature of that
//! name. A driver either delivers our own code (`codes`), or has the provider make and check its
//! own; the flow in `auth` only calls `send` and `check`.

#[cfg(feature = "log")]
mod log;

use crate::testing::PhoneAuthFake;
use crate::{Error, Phone, PhoneAuthConfig, codes};

/// Every driver `PHONE_AUTH_DRIVER` can name, built or not.
const NAMES: [&str; 4] = ["log", "twilio-verify", "sms", "aws-notify"];

/// The driver a send or a check goes through.
pub(crate) enum Driver {
    #[cfg(feature = "log")]
    Log,
    /// The app's tests turned on `testing::fake()`: our own codes, recorded, never sent.
    Fake(PhoneAuthFake),
}

impl Driver {
    /// The driver for now: the fake if a test turned it on, or else `PHONE_AUTH_DRIVER`'s.
    pub(crate) fn current(config: &PhoneAuthConfig) -> Result<Self, Error> {
        match crate::testing::current() {
            Some(fake) => Ok(Self::Fake(fake)),
            None => Self::named(&config.driver),
        }
    }

    /// The driver `name` names, or the error that says why this build has none by that name.
    fn named(name: &str) -> Result<Self, Error> {
        match name {
            #[cfg(feature = "log")]
            "log" => Ok(Self::Log),
            _ if NAMES.contains(&name) => Err(Error::config(
                "PHONE_AUTH_DRIVER",
                format!(
                    "is {name:?}, which this build doesn't have: turn on laravel-phone-auth's {name:?} feature"
                ),
            )),
            _ => Err(Error::config(
                "PHONE_AUTH_DRIVER",
                format!("is {name:?}: give one of {NAMES:?}"),
            )),
        }
    }

    /// The driver's name, as `PHONE_AUTH_DRIVER` gives it and `CodeSent` carries it.
    pub(crate) fn name(&self) -> &'static str {
        match self {
            #[cfg(feature = "log")]
            Self::Log => "log",
            Self::Fake(_) => "fake",
        }
    }

    /// Send `phone` a code.
    pub(crate) async fn send(
        &self,
        phone: &Phone,
        config: &PhoneAuthConfig,
    ) -> laravel::Result<()> {
        let code = codes::issue(phone, config).await?;
        match self {
            #[cfg(feature = "log")]
            Self::Log => log::deliver(phone, &code, config),
            Self::Fake(fake) => fake.record(phone, code),
        }
        Ok(())
    }

    /// Check `code` against the one `phone` was sent last.
    pub(crate) async fn check(
        &self,
        phone: &Phone,
        code: &str,
        config: &PhoneAuthConfig,
    ) -> laravel::Result<Result<(), Error>> {
        codes::check(phone, code, config).await
    }
}

/// The error for a driver that `PHONE_AUTH_DRIVER` can't name in this build or environment.
pub(crate) fn check(config: &PhoneAuthConfig, production: bool) -> Result<(), Error> {
    Driver::named(&config.driver)?;
    if production && config.driver == "log" {
        return Err(Error::config(
            "PHONE_AUTH_DRIVER",
            "is \"log\", which writes codes to the log, in production: give \"twilio-verify\", \"sms\" or \"aws-notify\"",
        ));
    }
    Ok(())
}
