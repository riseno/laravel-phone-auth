use laravel::errors::Status;
use serde::Serialize;
use serde_json::{Value, json};

/// Why a number, a send or a code was refused, or why the package can't run. Its `Display` is for
/// the developer, and says what to do next in code; [`message`](Self::message) is for the user, in
/// plain words, and [`code`](Self::code) names it for a client.
///
/// `PhoneAuth::send_code` and `PhoneAuth::verify` return a `laravel::Error` that carries it.
/// Returned from a handler with `?`, a refusal answers `422`, `429` or `503`, and a setup mistake
/// `500`. A request that expects JSON gets `{"message": .., "error": .., ..}`: the plain message,
/// the code, and the refusal's fields, such as `retry_after`, which a `429` also sends as
/// `Retry-After`. [`PhoneAuthError`] checks which it is, and [`Error::from_laravel`] gets it back
/// to match on its fields:
///
/// ```no_run
/// use laravel_phone_auth::prelude::*;
///
/// # async fn example(phone: &str, code: &str) -> laravel::Result<()> {
/// match PhoneAuth::verify(phone, code).await {
///     Ok(verified) => { /* find or create the user, and issue their token */ }
///     Err(error) if error.is_invalid_code() => { /* ask for the code again, with error.message() */ }
///     Err(error) => return Err(error),
/// }
/// # Ok(()) }
/// ```
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error, Status, Serialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum Error {
    /// The number isn't a real number in international form, such as `+447700900123`.
    #[error(
        "The phone number isn't a real number in international form: ask for it with its country code, such as +447700900123, or catch error.is_invalid_number()"
    )]
    #[status(422)]
    InvalidNumber,

    /// The number is real but not a mobile, so it can't get a text: a landline, a toll-free or
    /// premium-rate number, a pager or a VoIP number.
    #[error(
        "The phone number isn't a mobile number, so it can't get a text: ask for a mobile, or catch error.is_not_mobile()"
    )]
    #[status(422)]
    NotMobile,

    /// The number's country isn't in `PHONE_AUTH_COUNTRIES`. `country` is its ISO 3166 code, such
    /// as `"FR"`.
    #[error(
        "{country} isn't in PHONE_AUTH_COUNTRIES: add it there to send codes to numbers in it, or catch error.is_country_not_allowed()"
    )]
    #[status(422)]
    CountryNotAllowed { country: String },

    /// The number, the IP address or the device had all the codes its limits allow for now.
    /// `retry_after` is how many seconds until the next one may go; the user's message gives it in
    /// minutes past 90 seconds.
    #[error(
        "Too many codes for this number, IP address or device: wait {retry_after} seconds, or raise PHONE_AUTH_SENDS_PER_HOUR and the other limits if honest users trip them"
    )]
    #[status(429)]
    TooManySends { retry_after: u64 },

    /// Sending to the number's country is paused for the rest of the hour, as its sends this hour
    /// are far above its usual. `retry_after` is how many seconds until the hour ends; the user's
    /// message gives it in minutes past 90 seconds.
    #[error(
        "Sending to {country} is paused for {retry_after} more seconds, as its sends this hour are far above its usual: watch for SMS pumping, or catch error.is_country_paused()"
    )]
    #[status(503)]
    CountryPaused { country: String, retry_after: u64 },

    /// The driver couldn't send the code. The cause is in the log, without the number or the code.
    #[error(
        "The PHONE_AUTH_DRIVER couldn't send the code: the cause is in the log at warn; check the driver's settings and the provider's status"
    )]
    #[status(503)]
    SendFailed,

    /// The driver couldn't check the code, as its provider didn't answer. It doesn't count as a
    /// try. The cause is in the log, without the number or the code.
    #[error(
        "The PHONE_AUTH_DRIVER couldn't check the code: the cause is in the log at warn; check the provider's status, or catch error.is_check_failed()"
    )]
    #[status(503)]
    CheckFailed,

    /// The code is wrong, or isn't the newest one sent. It counts as a try.
    #[error(
        "The code is wrong, or not the newest one sent: ask for it again with error.message(), or catch error.is_invalid_code()"
    )]
    #[status(422)]
    InvalidCode,

    /// No code is waiting for the number: it expired, was used (by another request at once
    /// too), or none was sent.
    #[error(
        "No code is waiting for this number, as it expired, was used, or none was sent: send a new one with PhoneAuth::send_code(), or catch error.is_expired_code()"
    )]
    #[status(422)]
    ExpiredCode,

    /// The code had `PHONE_AUTH_MAX_ATTEMPTS` wrong tries, so it doesn't work any more.
    #[error(
        "The code had PHONE_AUTH_MAX_ATTEMPTS wrong tries, so it doesn't work any more: send a new one with PhoneAuth::send_code()"
    )]
    #[status(429)]
    TooManyAttempts,

    /// `send_code` or `verify` was called inside a database transaction, whose rollback would
    /// undo the tries and sends it counts.
    #[error(
        "PhoneAuth::send_code and PhoneAuth::verify count tries and sends in the database, which a rollback would undo: call them outside db::transaction"
    )]
    #[status(500)]
    InTransaction,

    /// A setting isn't one the package can work with, as `message` says.
    #[error("{setting} {message}")]
    #[status(500)]
    Config { setting: String, message: String },
}

impl Error {
    /// The error of a setting that's wrong, as `message` says.
    pub(crate) fn config(setting: &str, message: impl Into<String>) -> Self {
        Self::Config {
            setting: setting.to_owned(),
            message: message.into(),
        }
    }

    /// What to tell the user, in plain words: no code, unlike the developer's `Display`. It's the
    /// `message` a JSON client gets.
    ///
    /// ```
    /// use laravel_phone_auth::Error;
    ///
    /// let wrong = Error::InvalidCode;
    /// assert_eq!(wrong.message(), "That code isn't right. Try again.");
    /// assert!(wrong.to_string().contains("error.is_invalid_code()"));
    /// ```
    #[must_use]
    pub fn message(&self) -> String {
        match self {
            Self::InvalidNumber => "Enter your phone number with its country code.".to_owned(),
            Self::NotMobile => "Enter a mobile number.".to_owned(),
            Self::CountryNotAllowed { .. } => {
                "We can't send codes to numbers in that country.".to_owned()
            }
            Self::TooManySends { retry_after } => {
                format!(
                    "Too many codes requested. Try again in {}.",
                    wait(*retry_after)
                )
            }
            Self::CountryPaused { retry_after, .. } => format!(
                "We can't send codes to that country right now. Try again in {}.",
                wait(*retry_after)
            ),
            Self::SendFailed => "We couldn't send the code. Try again in a minute.".to_owned(),
            Self::CheckFailed => "We couldn't check the code. Try again in a minute.".to_owned(),
            Self::InvalidCode => "That code isn't right. Try again.".to_owned(),
            Self::ExpiredCode => "That code has expired. Request a new one.".to_owned(),
            Self::TooManyAttempts => "Too many wrong tries. Request a new code.".to_owned(),
            Self::InTransaction | Self::Config { .. } => {
                "Sign-in by phone isn't set up right yet.".to_owned()
            }
        }
    }

    /// The body a JSON client gets: the plain [`message`](Self::message), the
    /// [`code`](Self::code) as `error`, and the refusal's fields but a `message` of its own,
    /// which the plain message says.
    pub(crate) fn body(&self) -> Value {
        let mut body = json!({ "message": self.message(), "error": self.code() });
        if let Ok(Value::Object(tagged)) = serde_json::to_value(self)
            && let Some((_, Value::Object(fields))) = tagged.into_iter().next()
        {
            for (field, value) in fields {
                if field != "message" {
                    body[field] = value;
                }
            }
        }
        body
    }

    /// The package's error inside a `laravel::Error`, as the async calls return it.
    ///
    /// ```
    /// use laravel_phone_auth::Error;
    ///
    /// let error: laravel::Error = Error::TooManySends { retry_after: 42 }.into();
    ///
    /// assert!(matches!(Error::from_laravel(&error), Some(Error::TooManySends { retry_after: 42 })));
    /// ```
    #[must_use]
    pub fn from_laravel(error: &laravel::Error) -> Option<&Self> {
        error.downcast_ref::<Self>()
    }
}

/// `seconds` in words, as the user's messages give a wait: in minutes, rounded up, past 90.
fn wait(seconds: u64) -> String {
    match seconds {
        0 | 1 => "1 second".to_owned(),
        ..=90 => format!("{seconds} seconds"),
        _ => format!("{} minutes", seconds.div_ceil(60)),
    }
}

/// The checks of [`PhoneAuthError`], one per variant, each with its doc comment and example.
macro_rules! checks {
    ($($method:ident => $variant:ident,)*) => {
        /// Checks for each refusal, so the common case needs no `match`:
        /// `error.is_invalid_code()`, on the `laravel::Error` the async calls return and on the
        /// [`Error`] that `Phone::parse` does. It's in the prelude. [`Error::from_laravel`] gets
        /// the refusal back, to match on its fields.
        ///
        /// ```no_run
        /// use laravel_phone_auth::prelude::*;
        ///
        /// # async fn example() -> laravel::Result<()> {
        /// match PhoneAuth::send_code("+447700900123").await {
        ///     Err(error) if error.is_too_many_sends() => { /* show the wait */ }
        ///     result => { result?; }
        /// }
        /// # Ok(()) }
        /// ```
        pub trait PhoneAuthError {
            $(
                #[doc = concat!("Whether this is [`Error::", stringify!($variant), "`].")]
                ///
                /// ```
                /// use laravel_phone_auth::prelude::*;
                ///
                #[doc = concat!("fn refused(error: &laravel::Error) -> bool {\n    error.", stringify!($method), "()\n}")]
                /// ```
                fn $method(&self) -> bool;
            )*
        }

        impl Error {
            /// The refusal's name for a client, as JSON's `error` gives it: its variant in snake
            /// case, as its check has it, such as `invalid_code` for
            /// [`is_invalid_code`](PhoneAuthError::is_invalid_code).
            ///
            /// ```
            /// use laravel_phone_auth::Error;
            ///
            /// assert_eq!(Error::TooManyAttempts.code(), "too_many_attempts");
            /// ```
            #[must_use]
            pub fn code(&self) -> &'static str {
                match self {
                    $(Self::$variant { .. } => &stringify!($method)[3..],)*
                }
            }
        }

        impl PhoneAuthError for Error {
            $(
                fn $method(&self) -> bool {
                    matches!(self, Error::$variant { .. })
                }
            )*
        }

        impl PhoneAuthError for laravel::Error {
            $(
                fn $method(&self) -> bool {
                    self.downcast_ref::<Error>().is_some_and(Error::$method)
                }
            )*
        }
    };
}

checks! {
    is_invalid_number => InvalidNumber,
    is_not_mobile => NotMobile,
    is_country_not_allowed => CountryNotAllowed,
    is_too_many_sends => TooManySends,
    is_country_paused => CountryPaused,
    is_send_failed => SendFailed,
    is_check_failed => CheckFailed,
    is_invalid_code => InvalidCode,
    is_expired_code => ExpiredCode,
    is_too_many_attempts => TooManyAttempts,
    is_in_transaction => InTransaction,
    is_config => Config,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gives_json_clients_a_code_a_plain_message_and_the_fields() {
        assert_eq!(
            Error::TooManySends { retry_after: 42 }.body(),
            json!({
                "message": "Too many codes requested. Try again in 42 seconds.",
                "error": "too_many_sends",
                "retry_after": 42,
            })
        );
        assert_eq!(
            Error::CountryNotAllowed {
                country: "FR".to_owned()
            }
            .body(),
            json!({
                "message": "We can't send codes to numbers in that country.",
                "error": "country_not_allowed",
                "country": "FR",
            })
        );
        assert_eq!(
            Error::InvalidCode.body(),
            json!({ "message": "That code isn't right. Try again.", "error": "invalid_code" })
        );
        assert_eq!(
            Error::CountryPaused {
                country: "GB".to_owned(),
                retry_after: 2_700
            }
            .body(),
            json!({
                "message": "We can't send codes to that country right now. Try again in 45 minutes.",
                "error": "country_paused",
                "country": "GB",
                "retry_after": 2_700,
            })
        );
        let wait = |retry_after| Error::TooManySends { retry_after }.message();
        assert_eq!(wait(1), "Too many codes requested. Try again in 1 second.");
        assert_eq!(
            wait(90),
            "Too many codes requested. Try again in 90 seconds."
        );
        assert_eq!(
            wait(91),
            "Too many codes requested. Try again in 2 minutes."
        );
        let config = Error::config("PHONE_AUTH_DRIVER", "is \"pigeon\"").body();
        assert_eq!(config["error"], "config");
        assert_eq!(
            config["message"], "Sign-in by phone isn't set up right yet.",
            "the developer's message stays in the log"
        );
    }

    #[test]
    fn the_check_a_message_names_works_on_the_error_phone_parse_gives() {
        let invalid = crate::Phone::parse("12345").unwrap_err();
        assert!(invalid.to_string().contains("error.is_invalid_number()"));
        assert!(invalid.is_invalid_number());
        assert!(!invalid.is_not_mobile());
        let wrapped: laravel::Error = invalid.into();
        assert!(wrapped.is_invalid_number());
    }
}
