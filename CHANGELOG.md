# Changelog

The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and the version
[Semantic Versioning](https://semver.org/).

## 0.1.1

Released on 2026-12-21. No migrations and no new errors.

### Added

- `PendingDeviceToken::attributes(values)`, with the `sanctum` feature: columns the app added to `personal_access_tokens`, such as the device's name and model, stored in the token's own insert, through laravel-sanctum's `PendingToken::attributes`.

### Fixed

- The README's install section names the crates.io release, `laravel-phone-auth = "0.1"`, not the git repository.

## 0.1.0

Released on 2026-12-21, for Laravel Rust 0.4 (`laravel-rust =0.4.0`).

Sign in with a mobile number and a one-time SMS code: send and verify through Twilio Verify, Laravel's
SMS or the log, with number checks, a country allowlist, send limits and a per-country breaker that hold
on any number of servers, and an optional laravel-sanctum token for each device.

### Added

- `PhoneAuth::send_code(phone)`, with `.ip(..)` and `.device(..)`, and `PhoneAuth::verify(phone, code)`, giving `SentCode` and `VerifiedPhone`.
- `Phone`: E.164 parsing with the `phonenumber` crate, the country, mobile and fictional checks, and a masked `Debug`.
- Our own codes: six digits by default, kept as their HMAC-SHA256 under `APP_KEY`, newest only, ten minutes, five tries, compared in constant time, and race-free across servers: a code passes once, and a request that loses a race for the right code gets `ExpiredCode`, as a used code does.
- Send limits per number (one a minute, 3 an hour, 6 a day), per IP address and per device (10 an hour), in the shared cache store, keyed by the number's keyed hash; boot refuses the `memory` and `discard` stores in production.
- A country allowlist, `PHONE_AUTH_COUNTRIES`, required in production; numbers of no country (`001`, such as satellite phones) only when it lists `001`.
- The `log` driver. `PHONE_AUTH_DRIVER=aws-notify` says at boot that it comes after the first release.
- The `twilio-verify` driver: Twilio Verify makes, texts and checks the codes, after the package's number checks and limits, with Twilio's answers mapped to the package's refusals, `TwilioVerifyConfig` (an account's token or an API key), and boot refusing it in production without them.
- `Error::CheckFailed` (503), for a check the provider didn't answer.
- The per-country breaker: `PHONE_AUTH_BREAKER_MULTIPLE` times a country's hourly average of verified codes, at least `PHONE_AUTH_BREAKER_MINIMUM`, then `CountryPaused` for the rest of the hour for numbers that never verified, with the seconds left in `retry_after` and `Retry-After`, with the `CountryPaused` and `CountryResumed` events, counted race-free in `phone_auth_stats`; the numbers that verified in the last `PHONE_AUTH_BREAKER_REMEMBER_DAYS` (180) as a keyed hash in `phone_auth_numbers`; `PhoneAuth::conversion()` and `phone-auth:conversion`.
- The `sanctum` feature: `VerifiedPhone::create_token(&user, device)`, a laravel-sanctum `=0.4.1` token, one per device, with `.abilities(..)` and `.expires_in(..)`, under a lock shared by every server.
- The `sms` driver: our own codes in the app's text (`PHONE_AUTH_SMS_MESSAGE`, with `{code}` and `{minutes}`), sent now through `laravel::sms` and `PHONE_AUTH_SMS_SENDER`'s sender, `SmsDriverConfig`, and boot refusing the `log` sender or an incomplete Telnyx sender in production.
- `Error` with plain messages, JSON bodies and `PhoneAuthError` checks, on `laravel::Error` and on `Error` itself, as `Phone::parse` returns it; the events `CodeSent`, `SendRefused`, `CodeVerified` and `VerificationFailed`; `testing::fake()`; `phone-auth:prune`, hourly.
- Testing helpers: `fake.fail_sends()`; and with the `testing` feature, `testing::verified(phone)`, a `VerifiedPhone` for unit tests, and each event's `fake(..)`, such as `CodeSent::fake(phone)`, to test a listener with `app.listener(..)`.
