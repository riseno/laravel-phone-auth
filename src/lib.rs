#![doc = include_str!("../README.md")]

mod auth;
mod breaker;
mod codes;
mod config;
mod console;
mod drivers;
mod error;
mod events;
mod integrations;
mod phones;
mod service_provider;
pub mod testing;

pub use auth::{PendingCode, PhoneAuth, SentCode, VerifiedPhone};
pub use breaker::{BreakerConfig, Conversion, CountryPaused, CountryResumed, PendingConversion};
pub use config::PhoneAuthConfig;
#[cfg(feature = "sms")]
pub use drivers::SmsDriverConfig;
#[cfg(feature = "twilio-verify")]
pub use drivers::TwilioVerifyConfig;
pub use error::{Error, PhoneAuthError};
pub use events::{CodeSent, CodeVerified, SendRefused, VerificationFailed};
#[cfg(feature = "sanctum")]
pub use integrations::PendingDeviceToken;
pub use phones::Phone;
pub use service_provider::PhoneAuthServiceProvider;

/// What most code needs: `use laravel_phone_auth::prelude::*;`.
pub mod prelude {
    pub use crate::{
        Error, Phone, PhoneAuth, PhoneAuthError, PhoneAuthServiceProvider, SentCode, VerifiedPhone,
    };
}
