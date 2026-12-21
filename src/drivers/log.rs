//! `log`: writes our own code to the log, for development. Booting refuses it in production.

use crate::{Phone, PhoneAuthConfig};

/// Write `code` for `phone` to the log at `info`, with the number masked.
pub(crate) fn deliver(phone: &Phone, code: &str, config: &PhoneAuthConfig) {
    tracing::info!(
        phone = %phone.masked(),
        minutes = config.code_minutes,
        "Sign-in code {code} (PHONE_AUTH_DRIVER=log)",
    );
}
