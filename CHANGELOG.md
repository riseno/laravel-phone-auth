# Changelog

The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and the version
[Semantic Versioning](https://semver.org/).

## Unreleased

Pass 1 is being built. For Laravel Rust 0.4 (`laravel-rust =0.4.0`).

### Added

- `PhoneAuth::send_code(phone)`, with `.ip(..)` and `.device(..)`, and `PhoneAuth::verify(phone, code)`, giving `SentCode` and `VerifiedPhone`.
- `Phone`: E.164 parsing with the `phonenumber` crate, the country, mobile and fictional checks, and a masked `Debug`.
- Our own codes: six digits by default, kept as their HMAC-SHA256 under `APP_KEY`, newest only, ten minutes, five tries, compared in constant time, and race-free across servers.
- Send limits per number (one a minute, 3 an hour, 6 a day), per IP address and per device (10 an hour), in the shared cache store.
- A country allowlist, `PHONE_AUTH_COUNTRIES`, required in production.
- The `log` driver, and the `twilio-verify`, `sms` and `aws-notify` features, which say at boot that they're being built.
- `Error` with plain messages, JSON bodies and `PhoneAuthError` checks; the events `CodeSent`, `SendRefused`, `CodeVerified` and `VerificationFailed`; `testing::fake()`; `phone-auth:prune`, hourly.
