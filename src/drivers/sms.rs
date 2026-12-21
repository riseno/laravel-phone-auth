//! `sms`: our own codes, texted through Laravel's `laravel::sms` and its sender (Telnyx). The send
//! is made now, not queued, so a failure reaches the caller and no code waits in a job. Only the
//! provider's HTTP status and error code are logged: its messages can hold the number.

use laravel::config::sms::SenderConfig;
use laravel::config::{Config, Section};
use laravel::http::client;
use serde_json::Value;

use crate::{Error, Phone, PhoneAuthConfig};

/// The `sms` driver's settings, read from the environment when the application starts:
///
/// | Variable | Default | What it sets |
/// | --- | --- | --- |
/// | `PHONE_AUTH_SMS_MESSAGE` | `Your sign-in code is {code}. It expires in {minutes} minutes.` | The text, where `{code}` is the code and `{minutes}` its lifetime |
/// | `PHONE_AUTH_SMS_SENDER` | `SMS_SENDER`'s | The `laravel::sms` sender, such as `telnyx` |
///
/// A last line `@example.com #{code}` binds the code to your domain, for iOS and Android browsers
/// to fill it in; an Android app's 11-character hash on a line of its own lets the SMS Retriever
/// API read it. Booting fails without `{code}` in the message, for a sender that isn't defined,
/// and in production for the `log` sender or a Telnyx sender missing its key or its number.
///
/// ```no_run
/// use laravel::Application;
/// use laravel_phone_auth::SmsDriverConfig;
///
/// let app = Application::configure().with_config(|config, _| {
///     config.section_mut::<SmsDriverConfig>().message =
///         "{code} is your Housebell code.\n\n@housebell.app #{code}".to_owned();
/// });
/// # let _ = app;
/// ```
#[derive(Clone, Debug, Section)]
#[non_exhaustive]
pub struct SmsDriverConfig {
    /// The text, where `{code}` is the code and `{minutes}` how many minutes it works.
    #[env(
        "PHONE_AUTH_SMS_MESSAGE",
        default = "Your sign-in code is {code}. It expires in {minutes} minutes."
    )]
    pub message: String,
    /// The `laravel::sms` sender, or `None` for `SMS_SENDER`'s.
    #[env("PHONE_AUTH_SMS_SENDER")]
    pub sender: Option<String>,
}

/// The error for a message without its code or a sender that isn't defined, and in production for
/// a sender that can't text people.
pub(crate) fn check(config: &Config) -> Result<(), Error> {
    let settings = config.section::<SmsDriverConfig>();
    if !settings.message.contains("{code}") {
        return Err(Error::config(
            "PHONE_AUTH_SMS_MESSAGE",
            "has no {code}: give a text with {code} where the code goes, such as \"Your sign-in code is {code}.\"",
        ));
    }
    let (setting, name) = match &settings.sender {
        Some(sender) => ("PHONE_AUTH_SMS_SENDER", sender.as_str()),
        None => ("SMS_SENDER", config.sms.default.as_str()),
    };
    let Some(sender) = config.sms.senders.get(name) else {
        let names: Vec<&String> = config.sms.senders.keys().collect();
        return Err(Error::config(
            setting,
            format!("is {name:?}, which isn't a sender: give one of {names:?}"),
        ));
    };
    if !config.app.env.is_production() {
        return Ok(());
    }
    match sender {
        SenderConfig::Log => Err(Error::config(
            setting,
            "is \"log\", which writes codes to the log, in production: give \"telnyx\" or another sender",
        )),
        SenderConfig::Telnyx(telnyx) if telnyx.key.is_empty() => Err(Error::config(
            "TELNYX_KEY",
            format!("isn't set for the {name:?} sender: give the Telnyx API key"),
        )),
        SenderConfig::Telnyx(telnyx)
            if telnyx.from.is_none()
                && config.sms.from.is_none()
                && telnyx.messaging_profile_id.is_none() =>
        {
            Err(Error::config(
                "SMS_FROM",
                format!(
                    "isn't set, and the {name:?} sender has no messaging profile: give SMS_FROM or TELNYX_MESSAGING_PROFILE_ID"
                ),
            ))
        }
        _ => Ok(()),
    }
}

/// Text `phone` its `code`, or say the provider couldn't.
pub(crate) async fn deliver(
    phone: &Phone,
    code: &str,
    config: &PhoneAuthConfig,
) -> laravel::Result<Result<(), Error>> {
    let settings = laravel::config().section::<SmsDriverConfig>().clone();
    let text = settings
        .message
        .replace("{code}", code)
        .replace("{minutes}", &config.code_minutes.to_string());
    let mut pending = laravel::sms::to(phone.e164());
    if let Some(sender) = settings.sender {
        pending = pending.sender(sender);
    }
    match pending.send(text).await {
        Ok(_) => Ok(Ok(())),
        Err(error) => {
            logged(&error);
            Ok(Err(Error::SendFailed))
        }
    }
}

/// Log why a send failed, by the provider's HTTP status and error code only, never the error's
/// message, which can quote the provider's and with it the number.
fn logged(error: &laravel::Error) {
    let failed = error
        .chain()
        .find_map(|cause| cause.downcast_ref::<client::Error>());
    if let Some(response) = failed.and_then(client::Error::response) {
        let body = response.json::<Value>().ok();
        let code = body
            .as_ref()
            .and_then(|body| body["errors"][0]["code"].as_str());
        tracing::warn!(
            driver = "sms",
            status = response.status().as_u16(),
            code,
            "The SMS provider refused the code's text: see its documentation for the code"
        );
    } else if let Some(failed) = failed {
        tracing::warn!(
            driver = "sms",
            timeout = failed.is_timeout(),
            "The SMS provider didn't answer"
        );
    } else {
        tracing::warn!(
            driver = "sms",
            "laravel::sms couldn't send the code's text: check the sender's settings (TELNYX_KEY, and SMS_FROM or TELNYX_MESSAGING_PROFILE_ID)"
        );
    }
}
