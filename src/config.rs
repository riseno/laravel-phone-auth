use laravel::config::Section;

use crate::Error;
use crate::phones::NO_COUNTRY;

/// The package's settings, read from the environment when the application starts:
///
/// | Variable | Default | What it sets |
/// | --- | --- | --- |
/// | `PHONE_AUTH_DRIVER` | `log` | Who sends the codes: `log`, `twilio-verify` or `sms` |
/// | `PHONE_AUTH_COUNTRIES` | every country, outside production | The countries codes may go to, as ISO 3166 codes such as `GB,US`, or `*` for every one; numbers of no country, such as satellite phones, only with `001` listed too |
/// | `PHONE_AUTH_CODE_LENGTH` | `6` | Digits in a code the package makes, 6 to 10 |
/// | `PHONE_AUTH_CODE_MINUTES` | `10` | How long a code works |
/// | `PHONE_AUTH_MAX_ATTEMPTS` | `5` | Wrong tries a code allows |
/// | `PHONE_AUTH_RESEND_SECONDS` | `60` | Seconds between codes to one number |
/// | `PHONE_AUTH_SENDS_PER_HOUR` | `3` | Codes to one number an hour |
/// | `PHONE_AUTH_SENDS_PER_DAY` | `6` | Codes to one number a day |
/// | `PHONE_AUTH_IP_SENDS_PER_HOUR` | `10` | Codes an hour from one IP address; an IPv6 /64 counts as one |
/// | `PHONE_AUTH_DEVICE_SENDS_PER_HOUR` | `10` | Codes an hour from one device |
///
/// Or set them in code:
///
/// ```no_run
/// use laravel::Application;
/// use laravel_phone_auth::PhoneAuthConfig;
///
/// let app = Application::configure().with_config(|config, _| {
///     let phone_auth = config.section_mut::<PhoneAuthConfig>();
///     phone_auth.countries = vec!["GB".to_owned(), "IE".to_owned()];
///     phone_auth.sends_per_hour = 5;
/// });
/// # let _ = app;
/// ```
#[derive(Clone, Debug, Section)]
#[non_exhaustive]
pub struct PhoneAuthConfig {
    /// Who sends the codes: `log`, `twilio-verify` or `sms`, each behind the Cargo
    /// feature of that name.
    #[env("PHONE_AUTH_DRIVER", default = "log")]
    pub driver: String,
    /// The ISO 3166 codes of the countries codes may go to, or `["*"]` for every one. Empty means
    /// every country outside production, and doesn't boot in production. Numbers of no country,
    /// `"001"`, such as satellite phones', only go where `"001"` is listed, `*` or not.
    #[env("PHONE_AUTH_COUNTRIES", separator = ",")]
    pub countries: Vec<String>,
    /// How many digits are in a code the package makes.
    #[env("PHONE_AUTH_CODE_LENGTH", default = 6)]
    pub code_length: i64,
    /// How many minutes a code works.
    #[env("PHONE_AUTH_CODE_MINUTES", default = 10)]
    pub code_minutes: i64,
    /// How many wrong tries a code allows.
    #[env("PHONE_AUTH_MAX_ATTEMPTS", default = 5)]
    pub max_attempts: i64,
    /// How many seconds must pass between codes to one number.
    #[env("PHONE_AUTH_RESEND_SECONDS", default = 60)]
    pub resend_seconds: i64,
    /// How many codes one number may get an hour.
    #[env("PHONE_AUTH_SENDS_PER_HOUR", default = 3)]
    pub sends_per_hour: i64,
    /// How many codes one number may get a day.
    #[env("PHONE_AUTH_SENDS_PER_DAY", default = 6)]
    pub sends_per_day: i64,
    /// How many codes one IP address may ask for an hour.
    #[env("PHONE_AUTH_IP_SENDS_PER_HOUR", default = 10)]
    pub ip_sends_per_hour: i64,
    /// How many codes one device may ask for an hour.
    #[env("PHONE_AUTH_DEVICE_SENDS_PER_HOUR", default = 10)]
    pub device_sends_per_hour: i64,
}

impl PhoneAuthConfig {
    pub(crate) fn current() -> Self {
        laravel::config().section::<Self>().clone()
    }

    /// Whether codes may go to numbers in `country`. Numbers of no country (`"001"`: satellite
    /// phones and international networks, among the dearest texts there are) go only where
    /// `"001"` is listed.
    pub(crate) fn allows(&self, country: &str) -> bool {
        let every = country != NO_COUNTRY;
        (every && self.countries.is_empty())
            || self.countries.iter().any(|allowed| {
                let allowed = allowed.trim();
                allowed == country || (every && allowed == "*")
            })
    }

    /// The error that names the setting that's out of range, if any.
    pub(crate) fn check(&self) -> Result<(), Error> {
        for (setting, value, least, most, unit) in [
            ("PHONE_AUTH_CODE_LENGTH", self.code_length, 6, 10, "digits"),
            (
                "PHONE_AUTH_CODE_MINUTES",
                self.code_minutes,
                1,
                60,
                "minutes",
            ),
            ("PHONE_AUTH_MAX_ATTEMPTS", self.max_attempts, 1, 10, "tries"),
            (
                "PHONE_AUTH_RESEND_SECONDS",
                self.resend_seconds,
                1,
                3_600,
                "seconds",
            ),
            (
                "PHONE_AUTH_SENDS_PER_HOUR",
                self.sends_per_hour,
                1,
                100,
                "codes",
            ),
            (
                "PHONE_AUTH_SENDS_PER_DAY",
                self.sends_per_day,
                1,
                1_000,
                "codes",
            ),
            (
                "PHONE_AUTH_IP_SENDS_PER_HOUR",
                self.ip_sends_per_hour,
                1,
                100_000,
                "codes",
            ),
            (
                "PHONE_AUTH_DEVICE_SENDS_PER_HOUR",
                self.device_sends_per_hour,
                1,
                100_000,
                "codes",
            ),
        ] {
            within(setting, value, least, most, unit)?;
        }
        let every = self.countries.iter().any(|country| country.trim() == "*");
        let a_country = |country: &str| !["*", NO_COUNTRY].contains(&country.trim());
        if every && self.countries.iter().any(|country| a_country(country)) {
            return Err(Error::config(
                "PHONE_AUTH_COUNTRIES",
                "has * beside countries: give * alone for every country (and 001 for numbers of no country), or only the countries",
            ));
        }
        for country in self.countries.iter().map(|country| country.trim()) {
            if a_country(country) && country.parse::<phonenumber::country::Id>().is_err() {
                return Err(Error::config(
                    "PHONE_AUTH_COUNTRIES",
                    format!(
                        "has {country:?}, which isn't a country: give ISO 3166 codes in capitals, such as GB,US"
                    ),
                ));
            }
        }
        Ok(())
    }
}

/// The error for a `setting` whose `value` isn't from `least` to `most` of `unit`.
pub(crate) fn within(
    setting: &str,
    value: i64,
    least: i64,
    most: i64,
    unit: &str,
) -> Result<(), Error> {
    if (least..=most).contains(&value) {
        return Ok(());
    }
    Err(Error::config(
        setting,
        format!("is {value}: give a number of {unit} from {least} to {most}"),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn check_names_the_setting_out_of_range() {
        assert_eq!(PhoneAuthConfig::default().check(), Ok(()));
        let error = PhoneAuthConfig {
            code_length: 4,
            ..PhoneAuthConfig::default()
        }
        .check()
        .unwrap_err();
        assert_eq!(
            error.to_string(),
            "PHONE_AUTH_CODE_LENGTH is 4: give a number of digits from 6 to 10"
        );
    }

    #[test]
    fn countries_are_iso_codes_or_one_star() {
        let with = |countries: &[&str]| PhoneAuthConfig {
            countries: countries
                .iter()
                .map(|&country| country.to_owned())
                .collect(),
            ..PhoneAuthConfig::default()
        };
        assert_eq!(with(&["GB", " US"]).check(), Ok(()));
        assert_eq!(with(&["*"]).check(), Ok(()));
        let error = with(&["GB", "UK"]).check().unwrap_err().to_string();
        assert!(error.contains("\"UK\", which isn't a country"), "{error}");
        let error = with(&["*", "GB"]).check().unwrap_err().to_string();
        assert!(error.contains("give * alone"), "{error}");

        assert!(with(&["GB", " US"]).allows("US"));
        assert!(
            !with(&["GB"]).allows("JE"),
            "Jersey is a country of its own"
        );
        assert!(with(&["*"]).allows("JE"));
        assert!(
            with(&[]).allows("JE"),
            "empty allows every country outside production"
        );

        assert!(
            !with(&["*"]).allows("001") && !with(&[]).allows("001"),
            "numbers of no country need 001 listed"
        );
        assert_eq!(with(&["*", "001"]).check(), Ok(()));
        assert!(with(&["*", "001"]).allows("001"));
        assert!(with(&["GB", " 001"]).allows("001"));
        let error = with(&["*", "GB", "001"]).check().unwrap_err().to_string();
        assert!(error.contains("give * alone"), "{error}");
    }
}
