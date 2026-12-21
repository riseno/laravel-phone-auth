//! `twilio-verify`: Twilio Verify makes, texts and checks the codes, so none reaches our database.
//! Our number checks and send limits still come first. Twilio's answers become the package's
//! refusals, and only its HTTP status and error code are logged: its messages can hold the number.

use laravel::config::{Config, Section};
use laravel::http::client::{self, Response};
use laravel::time::ToSpan;
use serde::Deserialize;

use crate::{Error, Phone, PhoneAuthConfig};

const SERVICES: &str = "https://verify.twilio.com/v2/Services";

/// Twilio Verify's settings, read from the environment when the application starts:
///
/// | Variable | What it sets |
/// | --- | --- |
/// | `TWILIO_VERIFY_SERVICE_SID` | The Verify service, `VA..`, whose code length, lifetime and tries apply |
/// | `TWILIO_ACCOUNT_SID`, `TWILIO_AUTH_TOKEN` | The account's credentials |
/// | `TWILIO_API_KEY`, `TWILIO_API_SECRET` | An API key, `SK..`, used instead of the account's credentials when set |
///
/// Booting fails in production without the service and one pair. It has no `Debug`, which would
/// show the secrets.
///
/// ```no_run
/// use laravel::Application;
/// use laravel_phone_auth::TwilioVerifyConfig;
///
/// let app = Application::configure().with_config(|config, _| {
///     config.section_mut::<TwilioVerifyConfig>().service_sid = Some("VA0123".to_owned());
/// });
/// # let _ = app;
/// ```
#[derive(Clone, Section)]
#[non_exhaustive]
pub struct TwilioVerifyConfig {
    /// The Verify service's SID, `VA..`.
    #[env("TWILIO_VERIFY_SERVICE_SID")]
    pub service_sid: Option<String>,
    /// The account's SID, `AC..`.
    #[env("TWILIO_ACCOUNT_SID")]
    pub account_sid: Option<String>,
    /// The account's auth token.
    #[env("TWILIO_AUTH_TOKEN")]
    pub auth_token: Option<String>,
    /// An API key's SID, `SK..`, used with `api_secret` instead of the account's credentials.
    #[env("TWILIO_API_KEY")]
    pub api_key: Option<String>,
    /// The API key's secret.
    #[env("TWILIO_API_SECRET")]
    pub api_secret: Option<String>,
}

/// The service and the basic-auth pair a request goes with.
struct Credentials {
    service: String,
    user: String,
    password: String,
}

/// The credentials in `config`, or the error that names the setting to give.
fn credentials(config: &Config) -> Result<Credentials, Error> {
    let twilio = config.section::<TwilioVerifyConfig>();
    let set = |value: &Option<String>| value.clone().filter(|value| !value.is_empty());
    let Some(service) = set(&twilio.service_sid) else {
        return Err(Error::config(
            "TWILIO_VERIFY_SERVICE_SID",
            "isn't set: give the SID of the Verify service, VA.., from Twilio's console",
        ));
    };
    let (user, password) = match (set(&twilio.api_key), set(&twilio.api_secret)) {
        (Some(key), Some(secret)) => (key, secret),
        _ => match (set(&twilio.account_sid), set(&twilio.auth_token)) {
            (Some(account), Some(token)) => (account, token),
            _ => {
                return Err(Error::config(
                    "TWILIO_AUTH_TOKEN",
                    "or TWILIO_API_SECRET isn't set: give TWILIO_ACCOUNT_SID and TWILIO_AUTH_TOKEN, or TWILIO_API_KEY and TWILIO_API_SECRET",
                ));
            }
        },
    };
    Ok(Credentials {
        service,
        user,
        password,
    })
}

/// The error for a production that can't send: no service or credentials.
pub(crate) fn check(config: &Config) -> Result<(), Error> {
    credentials(config).map(|_| ())
}

/// Twilio's error body, of which only the code is read.
#[derive(Deserialize)]
struct Failure {
    code: Option<u32>,
}

/// A verification check's answer.
#[derive(Deserialize)]
struct Checked {
    status: String,
}

/// Have Twilio text `phone` a code.
pub(crate) async fn start(
    phone: &Phone,
    config: &PhoneAuthConfig,
) -> laravel::Result<Result<(), Error>> {
    let response = post("Verifications", &[("To", phone.e164()), ("Channel", "sms")]).await?;
    let Some(response) = response else {
        return Ok(Err(Error::SendFailed));
    };
    if response.successful() {
        return Ok(Ok(()));
    }
    let code = failure(&response);
    Ok(Err(match code {
        Some(60200) => Error::InvalidNumber,
        Some(60205) => Error::NotMobile,
        Some(60605) => Error::CountryNotAllowed {
            country: phone.country().to_owned(),
        },
        Some(60203) => Error::TooManySends {
            retry_after: u64::try_from(config.code_minutes * 60).unwrap_or(600),
        },
        Some(60212) => Error::TooManySends { retry_after: 1 },
        _ => {
            logged(&response, code, "send");
            Error::SendFailed
        }
    }))
}

/// Ask Twilio whether `code` is the one it texted `phone`.
pub(crate) async fn check_code(phone: &Phone, code: &str) -> laravel::Result<Result<(), Error>> {
    let code = crate::codes::typed(code);
    let response = post(
        "VerificationCheck",
        &[("To", phone.e164()), ("Code", &code)],
    )
    .await?;
    let Some(response) = response else {
        return Ok(Err(Error::CheckFailed));
    };
    if response.successful() {
        let checked = response.json::<Checked>();
        return Ok(
            match checked.as_ref().map(|checked| checked.status.as_str()) {
                Ok("approved") => Ok(()),
                Ok("pending") => Err(Error::InvalidCode),
                Ok("max_attempts_reached") => Err(Error::TooManyAttempts),
                // `canceled` or `expired`.
                Ok(_) => Err(Error::ExpiredCode),
                Err(_) => {
                    logged(&response, None, "check");
                    Err(Error::CheckFailed)
                }
            },
        );
    }
    let failed = failure(&response);
    Ok(Err(match (response.status().as_u16(), failed) {
        // Twilio deletes a verification once it's approved, expired or out of tries.
        (404, _) => Error::ExpiredCode,
        (_, Some(60202)) => Error::TooManyAttempts,
        // A code that isn't 4 to 10 characters.
        (_, Some(60200)) => Error::InvalidCode,
        _ => {
            logged(&response, failed, "check");
            Error::CheckFailed
        }
    }))
}

/// Post `form` to the service's `resource`, or `None` when no answer came, which is logged.
async fn post(resource: &str, form: &[(&str, &str)]) -> laravel::Result<Option<Response>> {
    let twilio = credentials(&laravel::config())?;
    let sent = client::post(format!("{SERVICES}/{}/{resource}", twilio.service))
        .basic_auth(&twilio.user, &twilio.password)
        .form(form)
        .timeout(10.seconds())
        .await;
    match sent {
        Ok(response) => Ok(Some(response)),
        // The error names the URL, which holds no number, and no body.
        Err(error) => {
            tracing::warn!(
                driver = "twilio-verify",
                "Twilio Verify didn't answer the {resource}: {error}"
            );
            Ok(None)
        }
    }
}

/// Twilio's error code in `response`, if it has one.
fn failure(response: &Response) -> Option<u32> {
    response
        .json::<Failure>()
        .ok()
        .and_then(|failure| failure.code)
}

/// Log an answer of Twilio's that the package has no refusal for, by status and code only.
fn logged(response: &Response, code: Option<u32>, call: &str) {
    tracing::warn!(
        driver = "twilio-verify",
        status = response.status().as_u16(),
        code,
        "Twilio Verify refused the {call}: see https://www.twilio.com/docs/api/errors for the code"
    );
}
