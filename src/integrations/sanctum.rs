//! The `sanctum` feature: a laravel-sanctum token for the user a verified number signs in, one per
//! device.

use std::future::{Future, IntoFuture};
use std::pin::Pin;

use laravel::time::{Dates, Span, ToSpan};
use laravel::{cache, db};
use laravel_sanctum::{HasApiTokens, NewAccessToken, PersonalAccessToken};

use crate::VerifiedPhone;

impl VerifiedPhone {
    /// Issue `user` a laravel-sanctum token named `device`, once the [`PendingDeviceToken`] is
    /// awaited. The user's other tokens named `device` are deleted first, so each device has one
    /// token, and signing in again on a device revokes its last token and no other. Taking the
    /// `VerifiedPhone` means a token is never issued for a number that was only typed in.
    ///
    /// `device` is an ID the app keeps on the device, such as the `X-Device-Id` header that
    /// [`device`](crate::PendingCode::device) counts sends by, at most 255 characters. Sign-ins
    /// on one device at once, on any server, take turns through a lock in the cache store, so the
    /// device is left with one token; call it outside a database transaction for that to hold, as
    /// the lock is released before the transaction commits.
    ///
    /// ```no_run
    /// use laravel::time::ToSpan;
    /// use laravel_phone_auth::PhoneAuth;
    /// use laravel_sanctum::{HasApiTokens, PersonalAccessToken};
    ///
    /// # async fn example<U: HasApiTokens<Token = PersonalAccessToken> + Sync>(user: U) -> laravel::Result<()> {
    /// let verified = PhoneAuth::verify("+447700900123", "123456").await?;
    /// // Find or create the user whose phone is verified.phone.
    /// let token = verified
    ///     .create_token(&user, "8c2f7a1e")
    ///     .expires_in(180.days())
    ///     .await?;
    /// println!("{}", token.plain_text_token.len());
    /// # Ok(()) }
    /// ```
    pub fn create_token<'a, U: HasApiTokens<Token = PersonalAccessToken> + Sync>(
        &self,
        user: &'a U,
        device: impl Into<String>,
    ) -> PendingDeviceToken<'a, U> {
        PendingDeviceToken {
            user,
            device: device.into(),
            abilities: vec!["*".to_owned()],
            expires_in: None,
            attributes: None,
        }
    }
}

/// A device's token, from [`VerifiedPhone::create_token`]: awaiting it replaces the device's last
/// token and gives laravel-sanctum's `NewAccessToken`, whose `plain_text_token` is the client's,
/// shown once.
///
/// ```no_run
/// use laravel::time::ToSpan;
/// use laravel_sanctum::{HasApiTokens, PersonalAccessToken};
///
/// # async fn example<U: HasApiTokens<Token = PersonalAccessToken> + Sync>(verified: laravel_phone_auth::VerifiedPhone, user: U) -> laravel::Result<()> {
/// let token = verified
///     .create_token(&user, "8c2f7a1e")
///     .abilities(["lists:read", "lists:write"])
///     .expires_in(30.days())
///     .await?;
/// # Ok(()) }
/// ```
#[must_use = "the token is created only when this is awaited"]
pub struct PendingDeviceToken<'a, U> {
    user: &'a U,
    device: String,
    abilities: Vec<String>,
    expires_in: Option<Span>,
    attributes: Option<db::Values>,
}

impl<U> PendingDeviceToken<'_, U> {
    /// What the token may do, as laravel-sanctum's `HasApiTokens::token_can` checks. The default is `["*"]`,
    /// everything.
    ///
    /// ```no_run
    /// # async fn example<U: laravel_sanctum::HasApiTokens<Token = laravel_sanctum::PersonalAccessToken> + Sync>(verified: laravel_phone_auth::VerifiedPhone, user: U) -> laravel::Result<()> {
    /// verified.create_token(&user, "8c2f7a1e").abilities(["lists:read"]).await?;
    /// # Ok(()) }
    /// ```
    pub fn abilities<I, S>(mut self, abilities: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        self.abilities = abilities.into_iter().map(Into::into).collect();
        self
    }

    /// How long the token works from now, such as `180.days()`. The default is for ever, as
    /// laravel-sanctum's is.
    ///
    /// ```no_run
    /// use laravel::time::ToSpan;
    ///
    /// # async fn example<U: laravel_sanctum::HasApiTokens<Token = laravel_sanctum::PersonalAccessToken> + Sync>(verified: laravel_phone_auth::VerifiedPhone, user: U) -> laravel::Result<()> {
    /// verified.create_token(&user, "8c2f7a1e").expires_in(180.days()).await?;
    /// # Ok(()) }
    /// ```
    pub fn expires_in(mut self, span: Span) -> Self {
        self.expires_in = Some(span);
        self
    }

    /// Columns the app added to `personal_access_tokens`, such as the device's name and model,
    /// stored in the token's own insert, as laravel-sanctum's `attributes` does. Sanctum's columns
    /// keep the values Sanctum gives them, so `name` stays the device ID.
    ///
    /// ```no_run
    /// use laravel::db;
    ///
    /// # async fn example<U: laravel_sanctum::HasApiTokens<Token = laravel_sanctum::PersonalAccessToken> + Sync>(verified: laravel_phone_auth::VerifiedPhone, user: U) -> laravel::Result<()> {
    /// verified
    ///     .create_token(&user, "8c2f7a1e")
    ///     .attributes(db::values! { device_name: "Taylor's iPhone", device_model: "iPhone16,2" })
    ///     .await?;
    /// # Ok(()) }
    /// ```
    pub fn attributes(mut self, attributes: db::Values) -> Self {
        self.attributes = Some(attributes);
        self
    }
}

impl<U: HasApiTokens<Token = PersonalAccessToken> + Sync> PendingDeviceToken<'_, U> {
    /// Replace the device's token under the user's lock.
    async fn replace(&self) -> laravel::Result<NewAccessToken> {
        // One lock for the user's sign-ins, as the device ID is the client's to choose.
        let lock = format!(
            "phone-auth:token:{}:{}",
            U::META.morph,
            U::META.key.get(self.user)
        );
        cache::lock(&lock, 10.seconds())?
            .block(5.seconds())
            .get(|| async {
                self.user
                    .tokens()
                    .filter(PersonalAccessToken::name.eq(self.device.as_str()))
                    .delete()
                    .await?;
                let token = self
                    .user
                    .create_token(self.device.as_str())
                    .abilities(self.abilities.iter().map(String::as_str))
                    .expires_at(
                        self.expires_in
                            .map(|span| laravel::now().timestamp().plus(span)),
                    );
                match &self.attributes {
                    Some(attributes) => token.attributes(attributes.clone()).await,
                    None => token.await,
                }
            })
            .await
    }
}

impl<'a, U: HasApiTokens<Token = PersonalAccessToken> + Sync> IntoFuture
    for PendingDeviceToken<'a, U>
{
    type Output = laravel::Result<NewAccessToken>;
    type IntoFuture = Pin<Box<dyn Future<Output = Self::Output> + Send + 'a>>;

    fn into_future(self) -> Self::IntoFuture {
        Box::pin(async move {
            // On MySQL, sign-ins racing for the lock can have a lock statement ended as a
            // deadlock (laravel-rust 0.7.0's database cache store doesn't retry all of
            // its lock statements), so try again: a second replace still leaves the device one
            // token.
            let mut tries = 1;
            loop {
                match self.replace().await {
                    Err(error) if tries < 3 && deadlocked(&error) => tries += 1,
                    replaced => return replaced,
                }
            }
        })
    }
}

/// Whether the database ended a statement of `error`'s as a deadlock, which trying again settles.
fn deadlocked(error: &laravel::Error) -> bool {
    error
        .downcast_ref::<db::DatabaseError>()
        .and_then(db::DatabaseError::as_server_error)
        .is_some_and(|server| server.kind == db::ErrorKind::Deadlock)
}
