//! Who sends the codes, as `PHONE_AUTH_DRIVER` names it, each behind the Cargo feature of that
//! name. A driver either delivers our own code (`codes`), or has the provider make and check its
//! own; the flow in `auth` only calls `send` and `check`.

#[cfg(feature = "log")]
mod log;
#[cfg(feature = "sms")]
mod sms;
#[cfg(feature = "twilio-verify")]
mod twilio_verify;

use laravel::config::Config;

use crate::testing::PhoneAuthFake;
use crate::{Error, Phone, PhoneAuthConfig, codes};

#[cfg(feature = "sms")]
pub use sms::SmsDriverConfig;
#[cfg(feature = "twilio-verify")]
pub use twilio_verify::TwilioVerifyConfig;

/// Every driver `PHONE_AUTH_DRIVER` can name, whether this build has its feature or not.
const NAMES: [&str; 3] = ["log", "twilio-verify", "sms"];

/// The driver a send or a check goes through.
pub(crate) enum Driver {
    #[cfg(feature = "log")]
    Log,
    #[cfg(feature = "twilio-verify")]
    TwilioVerify,
    #[cfg(feature = "sms")]
    Sms,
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
            #[cfg(feature = "twilio-verify")]
            "twilio-verify" => Ok(Self::TwilioVerify),
            #[cfg(feature = "sms")]
            "sms" => Ok(Self::Sms),
            "aws-notify" => Err(Error::config(
                "PHONE_AUTH_DRIVER",
                "is \"aws-notify\", which comes after laravel-phone-auth's first release: give \"twilio-verify\" or \"sms\"",
            )),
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
            #[cfg(feature = "twilio-verify")]
            Self::TwilioVerify => "twilio-verify",
            #[cfg(feature = "sms")]
            Self::Sms => "sms",
            Self::Fake(_) => "fake",
        }
    }

    /// Send `phone` a code, or say why the provider refused to.
    pub(crate) async fn send(
        &self,
        phone: &Phone,
        config: &PhoneAuthConfig,
    ) -> laravel::Result<Result<(), Error>> {
        match self {
            #[cfg(feature = "log")]
            Self::Log => log::deliver(phone, &codes::issue(phone, config).await?, config),
            #[cfg(feature = "twilio-verify")]
            Self::TwilioVerify => return twilio_verify::start(phone, config).await,
            #[cfg(feature = "sms")]
            Self::Sms => {
                return sms::deliver(phone, &codes::issue(phone, config).await?, config).await;
            }
            Self::Fake(fake) if fake.fails() => return Ok(Err(Error::SendFailed)),
            Self::Fake(fake) => fake.record(phone, codes::issue(phone, config).await?),
        }
        Ok(Ok(()))
    }

    /// Check `code` against the one `phone` was sent last.
    pub(crate) async fn check(
        &self,
        phone: &Phone,
        code: &str,
        config: &PhoneAuthConfig,
    ) -> laravel::Result<Result<(), Error>> {
        match self {
            #[cfg(feature = "twilio-verify")]
            Self::TwilioVerify => twilio_verify::check_code(phone, code).await,
            _ => codes::check(phone, code, config).await,
        }
    }
}

/// The error for a driver that `PHONE_AUTH_DRIVER` can't name in this build, or that can't run
/// as it's set up, in production or at all.
pub(crate) fn check(config: &Config) -> Result<(), Error> {
    match Driver::named(&config.section::<PhoneAuthConfig>().driver)? {
        #[cfg(feature = "log")]
        Driver::Log if config.app.env.is_production() => Err(Error::config(
            "PHONE_AUTH_DRIVER",
            "is \"log\", which writes codes to the log, in production: give \"twilio-verify\" or \"sms\"",
        )),
        #[cfg(feature = "twilio-verify")]
        Driver::TwilioVerify if config.app.env.is_production() => twilio_verify::check(config),
        #[cfg(feature = "sms")]
        Driver::Sms => sms::check(config),
        _ => Ok(()),
    }
}
