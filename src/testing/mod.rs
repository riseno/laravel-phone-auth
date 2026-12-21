//! Helpers for the application's tests: [`fake`], which records codes instead of texting them,
//! with its assertions.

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
/// second `fake()` starts a new record.
///
/// ```no_run
/// use laravel::testing::prelude::*;
/// use serde_json::json;
///
/// # async fn example(app: laravel::Application) {
/// let sms = app.scope(async || laravel_phone_auth::testing::fake()).await;
///
/// app.post("/auth/code").json(json!({ "phone": "+447700900123" })).await.assert_status(202);
/// let code = sms.code_for("+447700900123");
/// app.post("/auth/token")
///     .json(json!({ "phone": "+447700900123", "code": code }))
///     .await
///     .assert_ok();
/// # }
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
}

impl PhoneAuthFake {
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
