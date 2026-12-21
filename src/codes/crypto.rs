//! Our own codes: drawn from the operating system's randomness, kept as their HMAC under the app
//! key, and compared in constant time.

use hmac::{Hmac, KeyInit, Mac};
use laravel::crypt::Encrypter;
use sha2::Sha256;

use crate::Phone;

/// `length` digits, each as likely, from the operating system's randomness.
pub(crate) fn random_code(length: usize) -> laravel::Result<String> {
    let mut code = String::with_capacity(length);
    let mut byte = [0];
    while code.len() < length {
        getrandom::fill(&mut byte)?;
        // Bytes from 250 up are dropped, so `% 10` favours no digit.
        if byte[0] < 250 {
            code.push(char::from(b'0' + byte[0] % 10));
        }
    }
    Ok(code)
}

/// The HMAC-SHA256 of `code` for `phone` under the app key, in hex: what's stored, so the
/// database alone can't give a code back, and one number's code is no other's.
pub(crate) fn digest(phone: &Phone, code: &str) -> laravel::Result<String> {
    let encrypter = Encrypter::from_config(&laravel::config().app)?;
    Ok(hex::encode(
        mac(encrypter.key(), phone, code).finalize().into_bytes(),
    ))
}

/// Whether `code` for `phone` has the stored `digest`, under the app key or one of
/// `APP_PREVIOUS_KEYS`, so a code sent just before a key rotation still works. Each comparison
/// takes the same time wherever the digests differ.
pub(crate) fn matches(phone: &Phone, code: &str, digest: &str) -> laravel::Result<bool> {
    let Ok(stored) = hex::decode(digest) else {
        return Ok(false);
    };
    let encrypter = Encrypter::from_config(&laravel::config().app)?;
    Ok(encrypter
        .keys()
        .any(|key| mac(key, phone, code).verify_slice(&stored).is_ok()))
}

/// `phone` hashed under a key derived from the app key, then under one derived from each of
/// `APP_PREVIOUS_KEYS`: what the limits' keys and the breaker's verified numbers hold instead of
/// the number. A plain hash wouldn't hide it, as every number in a country hashes in seconds.
pub(crate) fn number_hashes(phone: &Phone) -> laravel::Result<Vec<String>> {
    let encrypter = Encrypter::from_config(&laravel::config().app)?;
    Ok(encrypter
        .keys()
        .map(|key| {
            let mut derive = hmac(key);
            derive.update(b"laravel-phone-auth:numbers");
            let mut number = hmac(&derive.finalize().into_bytes());
            number.update(phone.e164().as_bytes());
            hex::encode(number.finalize().into_bytes())
        })
        .collect())
}

fn mac(key: &[u8], phone: &Phone, code: &str) -> Hmac<Sha256> {
    let mut mac = hmac(key);
    mac.update(b"laravel-phone-auth:");
    mac.update(phone.e164().as_bytes());
    mac.update(b":");
    mac.update(code.as_bytes());
    mac
}

fn hmac(key: &[u8]) -> Hmac<Sha256> {
    Hmac::<Sha256>::new_from_slice(key).expect("HMAC takes a key of any length")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codes_are_digits_and_digests_are_keyed_per_number() {
        let code = random_code(6).unwrap();
        assert_eq!(code.len(), 6);
        assert!(code.bytes().all(|byte| byte.is_ascii_digit()));

        let (gb, ie) = (
            Phone::parse("+447700900123").unwrap(),
            Phone::parse("+353851234567").unwrap(),
        );
        let digest =
            |key: &[u8], phone| hex::encode(mac(key, phone, "123456").finalize().into_bytes());
        assert_eq!(digest(b"key", &gb), digest(b"key", &gb));
        assert_ne!(digest(b"key", &gb), digest(b"other", &gb));
        assert_ne!(digest(b"key", &gb), digest(b"key", &ie));
        assert_eq!(digest(b"key", &gb).len(), 64);
    }
}
