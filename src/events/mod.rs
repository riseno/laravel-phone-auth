//! What the package dispatches. Each goes once its change is made, and a listener's error is
//! reported, not returned, so a failing listener never fails a sign-in. `Debug` masks the
//! numbers.

use std::net::IpAddr;

use laravel::event::Event;

use crate::{Error, Phone};

/// A code went to `phone`, through `driver` (`"fake"` under `testing::fake()`).
///
/// ```no_run
/// use laravel::event::{Event, listener};
/// use laravel_phone_auth::CodeSent;
///
/// #[listener]
/// pub async fn audit(event: Event<CodeSent>) -> laravel::Result<()> {
///     println!("a code went to {:?} in {}", event.phone, event.phone.country());
///     Ok(())
/// }
/// ```
#[derive(Clone, Debug, Event)]
#[non_exhaustive]
pub struct CodeSent {
    pub phone: Phone,
    pub driver: &'static str,
    /// What `.ip(..)` gave, if anything.
    pub ip: Option<IpAddr>,
    /// What `.device(..)` gave, if anything.
    pub device: Option<String>,
}

/// A send was refused, and nothing went out: the number, its country, a limit or the provider
/// ([`Error::SendFailed`] when it failed). `phone` is `None` when the number wasn't one
/// ([`Error::InvalidNumber`]). Many of these from one IP address, or to one country, are what SMS
/// pumping looks like.
///
/// ```no_run
/// use laravel::event::{Event, listener};
/// use laravel_phone_auth::SendRefused;
///
/// #[listener]
/// pub async fn watch(event: Event<SendRefused>) -> laravel::Result<()> {
///     println!("refused {} from {:?}", event.error.code(), event.ip);
///     Ok(())
/// }
/// ```
#[derive(Clone, Debug, Event)]
#[non_exhaustive]
pub struct SendRefused {
    pub phone: Option<Phone>,
    pub error: Error,
    pub ip: Option<IpAddr>,
    pub device: Option<String>,
}

/// The person holds `phone`: their code checked out.
///
/// ```no_run
/// use laravel::event::{Event, listener};
/// use laravel_phone_auth::CodeVerified;
///
/// #[listener]
/// pub async fn audit(event: Event<CodeVerified>) -> laravel::Result<()> {
///     println!("{:?} signed in", event.phone);
///     Ok(())
/// }
/// ```
#[derive(Clone, Debug, Event)]
#[non_exhaustive]
pub struct CodeVerified {
    pub phone: Phone,
}

/// A code for `phone` was refused: wrong, expired or out of tries, as `error` says.
///
/// ```no_run
/// use laravel::event::{Event, listener};
/// use laravel_phone_auth::VerificationFailed;
///
/// #[listener]
/// pub async fn audit(event: Event<VerificationFailed>) -> laravel::Result<()> {
///     println!("{:?}: {}", event.phone, event.error.code());
///     Ok(())
/// }
/// ```
#[derive(Clone, Debug, Event)]
#[non_exhaustive]
pub struct VerificationFailed {
    pub phone: Phone,
    pub error: Error,
}

/// Dispatch `event`, reporting a listener's error instead of returning it.
pub(crate) async fn dispatch<E: Send + Sync + 'static>(event: E) {
    if let Err(error) = laravel::event::dispatch(event).await {
        laravel::report(error);
    }
}
