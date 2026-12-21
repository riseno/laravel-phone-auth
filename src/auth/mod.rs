//! The two calls, `PhoneAuth::send_code` and `PhoneAuth::verify`, and what they return.

mod throttle;

use std::future::{Future, IntoFuture};
use std::net::IpAddr;
use std::pin::Pin;

use laravel::db;
use laravel::time::Timestamp;
use serde::Serialize;

use crate::breaker;
use crate::drivers::Driver;
use crate::events::{self, CodeSent, CodeVerified, SendRefused, VerificationFailed};
use crate::{Error, Phone, PhoneAuthConfig};

/// Sign-in by mobile number: [`send_code`](Self::send_code) texts a one-time code, and
/// [`verify`](Self::verify) checks it and gives a [`VerifiedPhone`]. Finding or creating the user
/// and issuing their token are the app's.
///
/// ```no_run
/// use laravel_phone_auth::PhoneAuth;
///
/// # async fn example() -> laravel::Result<()> {
/// PhoneAuth::send_code("+447700900123").await?;
/// // then, with the code from the text:
/// let verified = PhoneAuth::verify("+447700900123", "123456").await?;
/// println!("{} holds the number", verified.phone);
/// # Ok(()) }
/// ```
#[derive(Debug, Clone, Copy)]
pub struct PhoneAuth;

impl PhoneAuth {
    /// Text `phone` a sign-in code, once the [`PendingCode`] is awaited. Give it the client's IP
    /// address and device, as a request has them, so their limits count too.
    ///
    /// It fails with `InvalidNumber`, `NotMobile` or `CountryNotAllowed` for a number codes can't
    /// go to, `TooManySends` past a limit, `CountryPaused` while the breaker holds the number's
    /// country, `SendFailed` when the driver couldn't send, and
    /// `InTransaction` inside a database transaction. A refusal, the provider's included,
    /// dispatches `SendRefused`, and a code sent `CodeSent`.
    ///
    /// ```no_run
    /// use laravel::http::{Json, StatusCode};
    /// use laravel::validation::ValidRequest;
    /// use laravel_phone_auth::{PhoneAuth, SentCode};
    ///
    /// #[laravel::input]
    /// #[validate(anyone)]
    /// pub struct SendCode {
    ///     #[validate(required, max_length(32))]
    ///     phone: String,
    /// }
    ///
    /// pub async fn send(request: ValidRequest<SendCode>) -> laravel::Result<(StatusCode, Json<SentCode>)> {
    ///     let sent = PhoneAuth::send_code(&request.phone)
    ///         .ip(request.request().ip())
    ///         .device(request.request().header("x-device-id").unwrap_or_default())
    ///         .await?;
    ///     Ok((StatusCode::ACCEPTED, Json(sent)))
    /// }
    /// ```
    pub fn send_code(phone: impl AsRef<str>) -> PendingCode {
        PendingCode {
            phone: phone.as_ref().to_owned(),
            ip: None,
            device: None,
        }
    }

    /// Check the `code` the person typed against the newest one sent to `phone`, and spend it, so
    /// it passes once.
    ///
    /// It fails with `InvalidCode` for a wrong code, `ExpiredCode` when no code is waiting (a
    /// request that loses a race for the right code included, as for a used code),
    /// `TooManyAttempts` once the code had `PHONE_AUTH_MAX_ATTEMPTS` wrong tries, the number's
    /// refusals as [`send_code`](Self::send_code) has them, and `InTransaction` inside a database
    /// transaction. It dispatches `CodeVerified`, or `VerificationFailed` with the refusal.
    ///
    /// ```no_run
    /// use laravel::http::Json;
    /// use laravel::prelude::*;
    /// use laravel_phone_auth::PhoneAuth;
    ///
    /// #[laravel::input]
    /// #[validate(anyone)]
    /// pub struct SignIn {
    ///     #[validate(required, max_length(32))]
    ///     phone: String,
    ///     #[validate(required, max_length(16))]
    ///     code: String,
    /// }
    ///
    /// pub async fn token(Valid(input): Valid<SignIn>) -> laravel::Result<Json<serde_json::Value>> {
    ///     let verified = PhoneAuth::verify(&input.phone, &input.code).await?;
    ///     // Find or create the user by verified.phone, and issue their token.
    ///     Ok(Json(serde_json::json!({ "phone": verified.phone })))
    /// }
    /// ```
    pub fn verify(
        phone: impl AsRef<str>,
        code: impl AsRef<str>,
    ) -> impl Future<Output = laravel::Result<VerifiedPhone>> + Send {
        let (phone, code) = (phone.as_ref().to_owned(), code.as_ref().to_owned());
        async move {
            outside_transaction()?;
            let config = PhoneAuthConfig::current();
            let phone = Phone::parse(&phone)?;
            allowed(&phone, &config)?;
            let driver = Driver::current(&config)?;
            match driver.check(&phone, &code, &config).await? {
                Ok(()) => {
                    // The code is spent: a failed count mustn't fail the sign-in too.
                    if let Err(uncounted) = breaker::verified(&phone).await {
                        laravel::report(uncounted);
                    }
                    events::dispatch(CodeVerified {
                        phone: phone.clone(),
                    })
                    .await;
                    Ok(VerifiedPhone {
                        phone,
                        verified_at: laravel::now().timestamp(),
                    })
                }
                Err(error) => {
                    events::dispatch(VerificationFailed {
                        phone,
                        error: error.clone(),
                    })
                    .await;
                    Err(error.into())
                }
            }
        }
    }
}

/// A code to send, from [`PhoneAuth::send_code`]: awaiting it sends the code. It has no `Debug`,
/// which would show the whole number.
#[must_use = "the code is sent only when this is awaited"]
pub struct PendingCode {
    phone: String,
    ip: Option<IpAddr>,
    device: Option<String>,
}

impl PendingCode {
    /// Count the send against the IP address's limit, `PHONE_AUTH_IP_SENDS_PER_HOUR`: pass
    /// `request.ip()`, which is the client's behind a trusted proxy. An IPv6 address counts with
    /// the rest of its /64.
    ///
    /// ```no_run
    /// # async fn example(request: laravel::http::Request) -> laravel::Result<()> {
    /// laravel_phone_auth::PhoneAuth::send_code("+447700900123").ip(request.ip()).await?;
    /// # Ok(()) }
    /// ```
    pub fn ip(mut self, ip: IpAddr) -> Self {
        self.ip = Some(ip);
        self
    }

    /// Count the send against the device's limit, `PHONE_AUTH_DEVICE_SENDS_PER_HOUR`: an ID the
    /// app keeps on the device, such as an `X-Device-Id` header. An empty ID counts against no
    /// device.
    ///
    /// ```no_run
    /// # async fn example() -> laravel::Result<()> {
    /// laravel_phone_auth::PhoneAuth::send_code("+447700900123").device("8c2f7a1e").await?;
    /// # Ok(()) }
    /// ```
    pub fn device(mut self, device: impl Into<String>) -> Self {
        self.device = Some(device.into()).filter(|device| !device.is_empty());
        self
    }

    async fn send(self) -> laravel::Result<SentCode> {
        outside_transaction()?;
        let config = PhoneAuthConfig::current();
        let driver = Driver::current(&config)?;
        let phone = match Phone::parse(&self.phone) {
            Ok(phone) => phone,
            Err(error) => return self.refuse(None, error).await,
        };
        if let Err(error) = allowed(&phone, &config) {
            return self.refuse(Some(phone), error).await;
        }
        if let Err(error) =
            throttle::count(&phone, self.ip, self.device.as_deref(), &config).await?
        {
            return self.refuse(Some(phone), error).await;
        }
        if let Err(error) = breaker::count(&phone).await? {
            return self.refuse(Some(phone), error).await;
        }
        if let Err(error) = driver.send(&phone, &config).await? {
            if let Err(uncounted) = breaker::give_back(&phone).await {
                laravel::report(uncounted);
            }
            return self.refuse(Some(phone), error).await;
        }
        let resend_after = throttle::resend_after(&phone, &config).await?;
        events::dispatch(CodeSent {
            phone,
            driver: driver.name(),
            ip: self.ip,
            device: self.device,
        })
        .await;
        Ok(SentCode {
            resend_after,
            expires_in: u64::try_from(config.code_minutes * 60)?,
        })
    }

    /// Tell the listeners the send was refused, and give the refusal.
    async fn refuse(self, phone: Option<Phone>, error: Error) -> laravel::Result<SentCode> {
        events::dispatch(SendRefused {
            phone,
            error: error.clone(),
            ip: self.ip,
            device: self.device,
        })
        .await;
        Err(error.into())
    }
}

impl IntoFuture for PendingCode {
    type Output = laravel::Result<SentCode>;
    type IntoFuture = Pin<Box<dyn Future<Output = Self::Output> + Send>>;

    fn into_future(self) -> Self::IntoFuture {
        Box::pin(self.send())
    }
}

/// What a sent code gives back, in seconds: when the number may have its next code, and how long
/// this one works. It serializes as the JSON a client needs for its countdown.
///
/// ```no_run
/// # async fn example() -> laravel::Result<()> {
/// let sent = laravel_phone_auth::PhoneAuth::send_code("+447700900123").await?;
/// assert_eq!(serde_json::to_value(sent)?, serde_json::json!({ "resend_after": 60, "expires_in": 600 }));
/// # Ok(()) }
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[non_exhaustive]
pub struct SentCode {
    /// Seconds until the number's limits allow another code.
    pub resend_after: u64,
    /// Seconds the code works for.
    pub expires_in: u64,
}

/// Proof that the person holds `phone`: their code checked out at `verified_at`. Outside tests,
/// only [`PhoneAuth::verify`] makes one (in tests, `testing::verified` with the `testing`
/// feature), so a function that signs a person in can take a `&VerifiedPhone` and never be called
/// with a number that was only typed in.
///
/// ```no_run
/// use laravel_phone_auth::{PhoneAuth, VerifiedPhone};
///
/// async fn sign_in(verified: &VerifiedPhone) -> laravel::Result<()> {
///     // Find the user whose phone is verified.phone.e164(), or create them.
///     Ok(())
/// }
///
/// # async fn example() -> laravel::Result<()> {
/// sign_in(&PhoneAuth::verify("+447700900123", "123456").await?).await?;
/// # Ok(()) }
/// ```
#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct VerifiedPhone {
    /// The number, in E.164.
    pub phone: Phone,
    /// When its code checked out.
    pub verified_at: Timestamp,
}

/// Whether codes may go to `phone`: a mobile, in a country `PHONE_AUTH_COUNTRIES` allows, and in
/// production one a phone can have.
fn allowed(phone: &Phone, config: &PhoneAuthConfig) -> Result<(), Error> {
    if phone.is_fictional() && laravel::config().app.env.is_production() {
        return Err(Error::InvalidNumber);
    }
    if !phone.is_mobile() {
        return Err(Error::NotMobile);
    }
    if !config.allows(phone.country()) {
        return Err(Error::CountryNotAllowed {
            country: phone.country().to_owned(),
        });
    }
    Ok(())
}

/// The error for a call inside a transaction, whose rollback would undo what it counts.
fn outside_transaction() -> laravel::Result<()> {
    if db::in_transaction()? {
        return Err(Error::InTransaction.into());
    }
    Ok(())
}
