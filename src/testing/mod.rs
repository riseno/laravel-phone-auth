//! Helpers for the application's tests: [`fake`], which records codes instead of texting them,
//! with its assertions, and, with the `testing` feature, [`verified`], a `VerifiedPhone` for unit
//! tests.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use laravel::context::Context;
use laravel_core::context::Internals as _;

use crate::Phone;

/// What [`fake`] turned on in an application: a container instance the provider registers, so
/// other applications in the same test process aren't faked.
#[derive(Default)]
pub(crate) struct Fakes(Mutex<Option<PhoneAuthFake>>);

/// Fake the texts in this application: `PhoneAuth::send_code` makes and keeps its code as it
/// always does, whatever `PHONE_AUTH_DRIVER` is, and the fake records it instead of sending it,
/// for [`code_for`](PhoneAuthFake::code_for) to give back. The number checks, the limits, the code
/// checks and the events are the real ones.
///
/// Every request and scope in the application shares the fake, but other applications don't. A
/// second `fake()` starts a new record. A `#[laravel::test]` that takes an `Application` runs
/// inside it, so it calls `fake()` as it is:
///
/// ```rust,ignore
/// use laravel::testing::prelude::*;
/// use laravel_phone_auth::testing;
///
/// #[laravel::test]
/// async fn the_code_from_the_text_signs_in(app: Application) {
///     let sms = testing::fake();
///
///     app.post("/auth/code").json(json!({ "phone": "+447700900123" })).await.assert_accepted();
///     let code = sms.code_for("+447700900123");
///     app.post("/auth/token")
///         .json(json!({ "phone": "+447700900123", "code": code }))
///         .await
///         .assert_ok();
/// }
/// ```
///
/// # Panics
///
/// Outside an application that registers the `PhoneAuthServiceProvider`, and in production,
/// where it would stop every code from being sent.
#[track_caller]
pub fn fake() -> PhoneAuthFake {
    let fakes = Context::current()
        .and_then(|context| context.services().built::<Fakes>())
        .expect("`laravel_phone_auth::testing::fake()` needs an application that registers the PhoneAuthServiceProvider, as in its scope");
    assert!(
        !laravel::config().app.env.is_production(),
        "`laravel_phone_auth::testing::fake()` stops every code from being sent, so it refuses to run where APP_ENV is production",
    );
    let fake = PhoneAuthFake::default();
    *fakes.0.lock().unwrap_or_else(PoisonError::into_inner) = Some(fake.clone());
    fake
}

/// The fake [`fake`] turned on, and the codes it recorded.
#[derive(Clone, Default)]
pub struct PhoneAuthFake {
    sent: Arc<Mutex<Vec<(Phone, String)>>>,
    failing: Arc<AtomicBool>,
}

impl PhoneAuthFake {
    /// Fail every send from now on, as a provider that's down would: `send_code` refuses with
    /// `SendFailed` after the number checks and the limits, dispatches `SendRefused`, and records
    /// nothing. For testing what the app shows when texts can't go out.
    ///
    /// ```no_run
    /// # async fn example() -> laravel::Result<()> {
    /// use laravel_phone_auth::{PhoneAuth, PhoneAuthError, testing};
    ///
    /// let sms = testing::fake();
    /// sms.fail_sends();
    /// let refused = PhoneAuth::send_code("+447700900123").await.unwrap_err();
    /// assert!(refused.is_send_failed());
    /// # Ok(()) }
    /// ```
    pub fn fail_sends(&self) {
        self.failing.store(true, Ordering::Relaxed);
    }

    pub(crate) fn fails(&self) -> bool {
        self.failing.load(Ordering::Relaxed)
    }

    /// The newest code sent to `phone` while the fake was on, to give back to
    /// `PhoneAuth::verify` as the person would.
    ///
    /// ```no_run
    /// # fn example(sms: laravel_phone_auth::testing::PhoneAuthFake) {
    /// let code = sms.code_for("+447700900123");
    /// assert_eq!(code.len(), 6);
    /// # }
    /// ```
    ///
    /// # Panics
    ///
    /// When `phone` isn't a number, or no code was sent to it.
    #[track_caller]
    #[must_use]
    pub fn code_for(&self, phone: &str) -> String {
        let phone = number(phone);
        self.records()
            .iter()
            .rev()
            .find(|(sent, _)| *sent == phone)
            .map(|(_, code)| code.clone())
            .unwrap_or_else(|| panic!("no code was sent to {phone} while the fake was on"))
    }

    /// Assert that a code was sent to `phone` while the fake was on.
    ///
    /// ```no_run
    /// # fn example(sms: laravel_phone_auth::testing::PhoneAuthFake) {
    /// sms.assert_sent_to("+447700900123");
    /// # }
    /// ```
    ///
    /// # Panics
    ///
    /// When `phone` isn't a number, or no code was sent to it.
    #[track_caller]
    pub fn assert_sent_to(&self, phone: &str) {
        let phone = number(phone);
        assert!(self.was_sent(&phone), "no code was sent to {phone}");
    }

    /// Assert that no code was sent to `phone` while the fake was on.
    ///
    /// ```no_run
    /// # fn example(sms: laravel_phone_auth::testing::PhoneAuthFake) {
    /// sms.assert_not_sent_to("+15555550123");
    /// # }
    /// ```
    ///
    /// # Panics
    ///
    /// When `phone` isn't a number, or a code was sent to it.
    #[track_caller]
    pub fn assert_not_sent_to(&self, phone: &str) {
        let phone = number(phone);
        assert!(!self.was_sent(&phone), "a code was sent to {phone}");
    }

    /// Assert that no code was sent at all while the fake was on.
    ///
    /// ```no_run
    /// # fn example(sms: laravel_phone_auth::testing::PhoneAuthFake) {
    /// sms.assert_nothing_sent();
    /// # }
    /// ```
    ///
    /// # Panics
    ///
    /// When a code was sent.
    #[track_caller]
    pub fn assert_nothing_sent(&self) {
        let sent = self.sent();
        assert!(sent.is_empty(), "codes were sent to {sent:?}");
    }

    /// Every number a code was sent to while the fake was on, oldest first, once for each code.
    ///
    /// ```no_run
    /// # fn example(sms: laravel_phone_auth::testing::PhoneAuthFake) {
    /// assert_eq!(sms.sent().len(), 1);
    /// # }
    /// ```
    #[must_use]
    pub fn sent(&self) -> Vec<Phone> {
        self.records()
            .iter()
            .map(|(phone, _)| phone.clone())
            .collect()
    }

    fn was_sent(&self, phone: &Phone) -> bool {
        self.records().iter().any(|(sent, _)| sent == phone)
    }

    pub(crate) fn record(&self, phone: &Phone, code: String) {
        self.records().push((phone.clone(), code));
    }

    fn records(&self) -> MutexGuard<'_, Vec<(Phone, String)>> {
        self.sent.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// A `VerifiedPhone` for `phone`, verified now, for unit tests of the code that signs a person in,
/// without sending and checking a code first. Only with the `testing` feature, which belongs in
/// `[dev-dependencies]` alone: outside tests, only `PhoneAuth::verify` makes a `VerifiedPhone`.
/// Give it the same `git`, and `rev` or `tag` if you pinned one, as in `[dependencies]`.
///
/// ```toml
/// [dev-dependencies]
/// laravel-phone-auth = { git = "https://github.com/riseno/laravel-phone-auth", features = ["testing"] }
/// ```
///
/// ```
/// use laravel_phone_auth::testing;
///
/// let verified = testing::verified("+447700900123");
/// assert_eq!(verified.phone.country(), "GB");
/// ```
///
/// # Panics
///
/// When `phone` isn't a number in international form, and in an application where `APP_ENV` is
/// production.
#[cfg(feature = "testing")]
#[track_caller]
#[must_use]
pub fn verified(phone: &str) -> crate::VerifiedPhone {
    let verified_at = match Context::current() {
        Some(_) => {
            assert!(
                !laravel::config().app.env.is_production(),
                "`laravel_phone_auth::testing::verified()` makes a VerifiedPhone without a code, so it refuses to run where APP_ENV is production",
            );
            laravel::now().timestamp()
        }
        None => laravel::time::Timestamp::now(),
    };
    crate::VerifiedPhone {
        phone: number(phone),
        verified_at,
    }
}

// Each event's `fake`, for an app's tests of its listeners.
#[cfg(feature = "testing")]
mod events {
    use super::number;
    use crate::{
        CodeSent, CodeVerified, CountryPaused, CountryResumed, Error, SendRefused,
        VerificationFailed,
    };

    impl CodeSent {
        /// A code sent to `phone` by the `"fake"` driver, with no IP address or device, to test
        /// a listener with `app.listener(..)`. Only with the `testing` feature, as each event's
        /// `fake` is. The fields are public to change after:
        ///
        /// ```
        /// use laravel_phone_auth::{CodeSent, Error, SendRefused};
        ///
        /// let mut sent = CodeSent::fake("+447700900123");
        /// sent.device = Some("iphone-1".to_owned());
        /// let refused = SendRefused::fake("+447700900123", Error::SendFailed);
        /// assert_eq!(refused.error.code(), "send_failed");
        /// ```
        ///
        /// # Panics
        ///
        /// When `phone` isn't a number in international form.
        #[track_caller]
        #[must_use]
        pub fn fake(phone: &str) -> Self {
            Self {
                phone: number(phone),
                driver: "fake",
                ip: None,
                device: None,
            }
        }
    }

    impl SendRefused {
        /// A send to `phone` refused with `error`, with no IP address or device.
        ///
        /// # Panics
        ///
        /// When `phone` isn't a number in international form.
        #[track_caller]
        #[must_use]
        pub fn fake(phone: &str, error: Error) -> Self {
            Self {
                phone: Some(number(phone)),
                error,
                ip: None,
                device: None,
            }
        }
    }

    impl CodeVerified {
        /// A code for `phone` that checked out.
        ///
        /// # Panics
        ///
        /// When `phone` isn't a number in international form.
        #[track_caller]
        #[must_use]
        pub fn fake(phone: &str) -> Self {
            Self {
                phone: number(phone),
            }
        }
    }

    impl VerificationFailed {
        /// A code for `phone` refused with `error`.
        ///
        /// # Panics
        ///
        /// When `phone` isn't a number in international form.
        #[track_caller]
        #[must_use]
        pub fn fake(phone: &str, error: Error) -> Self {
            Self {
                phone: number(phone),
                error,
            }
        }
    }

    impl CountryPaused {
        /// `country` paused at `PHONE_AUTH_BREAKER_MINIMUM`'s default 20 sends, against no
        /// verified codes.
        #[must_use]
        pub fn fake(country: &str) -> Self {
            Self {
                country: country.to_owned(),
                sent: 20,
                baseline: 0.0,
            }
        }
    }

    impl CountryResumed {
        /// `country` sending again.
        #[must_use]
        pub fn fake(country: &str) -> Self {
            Self {
                country: country.to_owned(),
            }
        }
    }
}

/// `phone` as a number, or a panic that says it isn't one.
#[track_caller]
fn number(phone: &str) -> Phone {
    Phone::parse(phone)
        .unwrap_or_else(|_| panic!("{phone:?} isn't a phone number in international form"))
}

/// The application's fake, if a test turned it on.
pub(crate) fn current() -> Option<PhoneAuthFake> {
    let fakes = Context::current()?.services().built::<Fakes>()?;
    fakes
        .0
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .clone()
}
