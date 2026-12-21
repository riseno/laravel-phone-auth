//! Phone numbers, checked with the `phonenumber` crate (libphonenumber's metadata).

use std::fmt;

use phonenumber::Type;
use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::Error;

/// The longest input [`Phone::parse`] reads: E.164's 15 digits leave room for spaces and brackets.
const LONGEST: usize = 32;

/// The region of a number of no country, such as +881's satellite phones.
pub(crate) const NO_COUNTRY: &str = "001";

/// A real phone number in E.164, with its country and whether it's a mobile.
///
/// `Display`, `AsRef<str>` and `Serialize` give the E.164 form, `"+447700900123"`, to store and
/// look up. `Debug` gives [`masked`](Self::masked), so a number in a logged struct or event shows
/// only its country code and last two digits.
///
/// ```
/// use laravel_phone_auth::Phone;
///
/// let phone = Phone::parse("+44 7700 900123")?;
/// assert_eq!(phone.e164(), "+447700900123");
/// assert_eq!(phone.country(), "GB");
/// assert!(phone.is_mobile());
/// assert_eq!(format!("{phone:?}"), "+44********23");
/// # Ok::<(), laravel_phone_auth::Error>(())
/// ```
#[derive(Clone, PartialEq, Eq, Hash)]
pub struct Phone {
    e164: String,
    country: String,
    calling_code: u16,
    mobile: bool,
}

impl Phone {
    /// Check `input` and give the number: a `+` and the country code, then the number, with
    /// spaces, dashes, dots or brackets allowed between digits. Anything else, a national number
    /// without its country code, or a number no country has, is [`Error::InvalidNumber`].
    ///
    /// Mobile and country checks aren't made here: `PhoneAuth::send_code` makes them.
    ///
    /// ```
    /// use laravel_phone_auth::{Error, Phone};
    ///
    /// assert_eq!(Phone::parse("+1 (201) 555-0123")?.e164(), "+12015550123");
    /// assert_eq!(Phone::parse("07700 900123"), Err(Error::InvalidNumber));
    /// # Ok::<(), Error>(())
    /// ```
    ///
    /// # Errors
    ///
    /// [`Error::InvalidNumber`], as above.
    pub fn parse(input: &str) -> Result<Self, Error> {
        let input = input.trim();
        // Only the plain international form reaches the parser: none of RFC 3966's `tel:` forms,
        // letters or extensions, which past versions of the parser panicked on.
        let plain = input.len() <= LONGEST
            && input.strip_prefix('+').is_some_and(|rest| {
                rest.starts_with(|c: char| c.is_ascii_digit())
                    && rest
                        .chars()
                        .all(|c| c.is_ascii_digit() || " -.()".contains(c))
            });
        if !plain {
            return Err(Error::InvalidNumber);
        }
        let number = phonenumber::parse(None, input).map_err(|_| Error::InvalidNumber)?;
        let e164 = number.format().mode(phonenumber::Mode::E164).to_string();
        let (country, mobile) = if drama(&e164) {
            // libphonenumber has no drama numbers, so they're the UK mobiles they're made to
            // look like.
            ("GB".to_owned(), true)
        } else if phonenumber::is_valid(&number) {
            (
                number
                    .country()
                    .id()
                    .map_or_else(|| NO_COUNTRY.to_owned(), |id| id.as_ref().to_owned()),
                matches!(
                    number.number_type(&phonenumber::metadata::DATABASE),
                    Type::Mobile | Type::FixedLineOrMobile
                ),
            )
        } else {
            return Err(Error::InvalidNumber);
        };
        Ok(Self {
            e164,
            country,
            calling_code: number.code().value(),
            mobile,
        })
    }

    /// Whether the number is one set aside for films, books and examples, which no phone has:
    /// Ofcom's drama mobiles, `+44 7700 900000` to `900999`, and North America's `555-0100` to
    /// `555-0199`. Examples and tests use them; `PhoneAuth::send_code` refuses them in production
    /// as [`Error::InvalidNumber`].
    ///
    /// ```
    /// # use laravel_phone_auth::Phone;
    /// assert!(Phone::parse("+447700900123")?.is_fictional());
    /// assert!(Phone::parse("+1 201 555 0123")?.is_fictional());
    /// assert!(!Phone::parse("+1 201 555 0200")?.is_fictional());
    /// # Ok::<(), laravel_phone_auth::Error>(())
    /// ```
    #[must_use]
    pub fn is_fictional(&self) -> bool {
        let north_america =
            self.calling_code == 1 && self.e164.len() == 12 && &self.e164[5..10] == "55501";
        drama(&self.e164) || north_america
    }

    /// The number in E.164, such as `"+447700900123"`.
    ///
    /// ```
    /// # let phone = laravel_phone_auth::Phone::parse("+447700900123")?;
    /// assert_eq!(phone.e164(), "+447700900123");
    /// # Ok::<(), laravel_phone_auth::Error>(())
    /// ```
    #[must_use]
    pub fn e164(&self) -> &str {
        &self.e164
    }

    /// The number's country as an ISO 3166 code, such as `"GB"`, or `"001"` for a number of no
    /// country. Numbers that share a calling code have their own: `+44 7797` is Jersey's, `"JE"`.
    ///
    /// ```
    /// # use laravel_phone_auth::Phone;
    /// assert_eq!(Phone::parse("+353 85 123 4567")?.country(), "IE");
    /// # Ok::<(), laravel_phone_auth::Error>(())
    /// ```
    #[must_use]
    pub fn country(&self) -> &str {
        &self.country
    }

    /// Whether the number gets texts: a mobile, or a number where mobiles and landlines can't be
    /// told apart, as in the US and Canada.
    ///
    /// ```
    /// # use laravel_phone_auth::Phone;
    /// assert!(Phone::parse("+447700900123")?.is_mobile());
    /// assert!(!Phone::parse("+442079460000")?.is_mobile(), "a London landline");
    /// # Ok::<(), laravel_phone_auth::Error>(())
    /// ```
    #[must_use]
    pub fn is_mobile(&self) -> bool {
        self.mobile
    }

    /// The number with all but its country code and last two digits starred, such as
    /// `"+44********23"`: what the package's own log lines show.
    ///
    /// ```
    /// # use laravel_phone_auth::Phone;
    /// assert_eq!(Phone::parse("+12015550123")?.masked(), "+1********23");
    /// # Ok::<(), laravel_phone_auth::Error>(())
    /// ```
    #[must_use]
    pub fn masked(&self) -> String {
        let code = self.calling_code.to_string();
        let national = &self.e164[1 + code.len()..];
        let shown = national.len().saturating_sub(2);
        format!("+{code}{}{}", "*".repeat(shown), &national[shown..])
    }
}

/// Whether `e164` is one of Ofcom's drama mobiles.
fn drama(e164: &str) -> bool {
    e164.len() == 13 && e164.starts_with("+447700900")
}

impl fmt::Display for Phone {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.e164)
    }
}

impl fmt::Debug for Phone {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.masked())
    }
}

impl AsRef<str> for Phone {
    fn as_ref(&self) -> &str {
        &self.e164
    }
}

impl Serialize for Phone {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.e164)
    }
}

impl<'de> Deserialize<'de> for Phone {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let e164 = String::deserialize(deserializer)?;
        Self::parse(&e164).map_err(serde::de::Error::custom)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_numbers_in_international_form() {
        let phone = Phone::parse(" +44 7400-123.456 ").unwrap();
        assert_eq!(
            (phone.e164(), phone.country(), phone.is_mobile()),
            ("+447400123456", "GB", true)
        );
        assert!(!phone.is_fictional());
        let drama = Phone::parse("+44 7700 900123").unwrap();
        assert_eq!(
            (drama.country(), drama.is_mobile()),
            ("GB", true),
            "a drama number is a UK mobile"
        );
        assert!(drama.is_fictional());
        assert_eq!(
            Phone::parse("+447700901123"),
            Err(Error::InvalidNumber),
            "past the drama range"
        );
        let us = Phone::parse("+1 201 555 0123").unwrap();
        assert_eq!((us.country(), us.is_mobile()), ("US", true));
        assert_eq!(Phone::parse("+1 416 555 0123").unwrap().country(), "CA");
        assert_eq!(Phone::parse("+44 7797 712345").unwrap().country(), "JE");
    }

    #[test]
    fn refuses_anything_but_a_real_number_with_its_country_code() {
        for input in [
            "",
            "+",
            "07700900123",
            "447700900123",
            "+44 7700 900123 ext 4",
            "tel:+447700900123",
            "+44 7700 9OO123",
            "+447700900123;phone-context=+44",
            ".;phone-context=",
            "+dwPAA;phone-context=AA",
            "+٤٤٧٧٠٠٩٠٠١٢٣",
            "+44 7700 900123 0000000000000000000",
            "+44 1",
            "+999 1234567",
        ] {
            assert_eq!(Phone::parse(input), Err(Error::InvalidNumber), "{input:?}");
        }
    }

    #[test]
    fn tells_mobiles_from_numbers_that_cant_get_a_text() {
        let mobile = |input| Phone::parse(input).unwrap().is_mobile();
        assert!(mobile("+447700900123"));
        assert!(mobile("+61 412 345 678"), "an Australian mobile");
        assert!(!mobile("+44 20 7946 0000"), "a London landline");
        assert!(!mobile("+44 800 123 4567"), "a UK freephone number");
        assert!(!mobile("+44 909 879 0000"), "a UK premium-rate number");
        assert!(!mobile("+44 70 1234 5678"), "a UK personal number");
    }

    #[test]
    fn masks_all_but_the_country_code_and_last_two_digits() {
        let phone = Phone::parse("+447700900123").unwrap();
        assert_eq!(phone.masked(), "+44********23");
        assert_eq!(format!("{phone:?}"), "+44********23");
        assert_eq!(phone.to_string(), "+447700900123");
        assert_eq!(serde_json::to_value(&phone).unwrap(), "+447700900123");
        let back: Phone = serde_json::from_value(serde_json::json!("+447700900123")).unwrap();
        assert_eq!(back, phone);
    }
}
