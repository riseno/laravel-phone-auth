# API reference

Every public item of `laravel-phone-auth`, its settings, refusals, events, drivers, table and
command. The [README](../README.md) shows each task; this is the reference. An `aws-notify`
driver, through AWS End User Messaging Notify, comes in a later release; until then
`PHONE_AUTH_DRIVER=aws-notify` doesn't boot and says so.

- [Setup](#setup)
- [Settings](#settings)
- [PhoneAuth](#phoneauth)
- [Phone](#phone)
- [Errors](#errors)
- [Events](#events)
- [Drivers](#drivers)
- [Testing](#testing)
- [Database and commands](#database-and-commands)
- [The breaker](#the-breaker)
- [Features](#features)

## Setup

| Item | What it does |
| --- | --- |
| `PhoneAuthServiceProvider` | `providers.add(PhoneAuthServiceProvider)`: registers the migration, the refusals' JSON rendering, the testing fake's slot and `phone-auth:prune` (hourly), and runs the boot checks below |
| `prelude` | `use laravel_phone_auth::prelude::*;`: `PhoneAuth`, `Phone`, `SentCode`, `VerifiedPhone`, `Error`, `PhoneAuthError`, `PhoneAuthServiceProvider` |

Boot fails, naming the setting, when:

| Check | Where |
| --- | --- |
| A setting below is out of its range | always |
| `PHONE_AUTH_COUNTRIES` has a code that isn't an ISO 3166 region or `001`, or `*` beside codes other than `001` | always |
| `PHONE_AUTH_DRIVER` is unknown, or its feature is off in this build | always |
| `PHONE_AUTH_BREAKER_MULTIPLE`, `PHONE_AUTH_BREAKER_MINIMUM` or `PHONE_AUTH_BREAKER_REMEMBER_DAYS` is out of its range | always |
| `PHONE_AUTH_DRIVER` is `log` | production |
| `PHONE_AUTH_DRIVER` is `twilio-verify` without `TWILIO_VERIFY_SERVICE_SID`, and `TWILIO_ACCOUNT_SID` with `TWILIO_AUTH_TOKEN` or `TWILIO_API_KEY` with `TWILIO_API_SECRET` | production |
| `PHONE_AUTH_DRIVER` is `sms` and `PHONE_AUTH_SMS_MESSAGE` has no `{code}`, or the sender isn't defined | always |
| `PHONE_AUTH_DRIVER` is `sms` and the sender is `log`, or Telnyx without `TELNYX_KEY`, or without `SMS_FROM` (or the sender's `from`) and `TELNYX_MESSAGING_PROFILE_ID` | production |
| The default cache store is `memory` or `discard`, or a `failover` store that uses `memory` first or falls back to `discard` | production |
| `PHONE_AUTH_COUNTRIES` is empty | production |

## Settings

`PhoneAuthConfig`, read from the environment, or set in `with_config` with
`config.section_mut::<PhoneAuthConfig>()`.

| Variable | Field | Default | Range | What it sets |
| --- | --- | --- | --- | --- |
| `PHONE_AUTH_DRIVER` | `driver` | `log` | a built driver | Who sends the codes |
| `PHONE_AUTH_COUNTRIES` | `countries` | empty: every country outside production | ISO 3166 codes, comma-separated, or `*`; and `001` | Where codes may go. Numbers of no country (`001`: satellite phones, international networks) only where `001` is listed, `*` or not |
| `PHONE_AUTH_CODE_LENGTH` | `code_length` | `6` | 6 to 10 | Digits in our own codes |
| `PHONE_AUTH_CODE_MINUTES` | `code_minutes` | `10` | 1 to 60 | How long a code works |
| `PHONE_AUTH_MAX_ATTEMPTS` | `max_attempts` | `5` | 1 to 10 | Tries a code allows, the right one included |
| `PHONE_AUTH_RESEND_SECONDS` | `resend_seconds` | `60` | 1 to 3600 | Seconds between codes to one number |
| `PHONE_AUTH_SENDS_PER_HOUR` | `sends_per_hour` | `3` | 1 to 100 | Codes to one number an hour |
| `PHONE_AUTH_SENDS_PER_DAY` | `sends_per_day` | `6` | 1 to 1000 | Codes to one number a day |
| `PHONE_AUTH_IP_SENDS_PER_HOUR` | `ip_sends_per_hour` | `10` | 1 to 100000 | Codes an hour from one IPv4 address or IPv6 /64 |
| `PHONE_AUTH_DEVICE_SENDS_PER_HOUR` | `device_sends_per_hour` | `10` | 1 to 100000 | Codes an hour from one device ID |

The limits are Laravel's rate limiter (`laravel::rate_limit`), token buckets in the default cache
store: a limit of n a span allows a burst of n, then one more each span / n. Their keys are
`phone-auth:device:{id}`, `phone-auth:ip:{address or /64}` and
`phone-auth:number:{hash}:{resend,hour,day}`, where `hash` is the number's HMAC-SHA256 under a key
derived from `APP_KEY`, so the keys the cache stores and logs don't give the number away. An IPv4
address written as IPv6 (`::ffff:203.0.113.7`) counts as the IPv4 address.

## PhoneAuth

| Call | Returns | Refusals |
| --- | --- | --- |
| `PhoneAuth::send_code(phone: impl AsRef<str>)` | `PendingCode`; awaited, `laravel::Result<SentCode>` | `InvalidNumber`, `NotMobile`, `CountryNotAllowed`, `TooManySends`, `CountryPaused`, `SendFailed`, `InTransaction`, `Config` |
| `.ip(ip: IpAddr)` | `PendingCode` | counts `PHONE_AUTH_IP_SENDS_PER_HOUR` |
| `.device(id: impl Into<String>)` | `PendingCode` | counts `PHONE_AUTH_DEVICE_SENDS_PER_HOUR`; empty counts against no device |
| `PhoneAuth::verify(phone: impl AsRef<str>, code: impl AsRef<str>)` | `laravel::Result<VerifiedPhone>` | `InvalidNumber`, `NotMobile`, `CountryNotAllowed`, `InvalidCode`, `ExpiredCode`, `TooManyAttempts`, `CheckFailed`, `InTransaction`, `Config` |

`send_code`, in order: refuses inside a transaction; checks the number (and, in production, refuses
a fictional one); counts the device's, the IP's, then the number's resend, hour and day limits;
counts the send against its country's breaker (a number that verified before goes through while it's paused); makes the code and keeps its HMAC (replacing the number's last); has the driver send it; dispatches
`CodeSent`, or `SendRefused` for a refusal, the driver's included (a send the driver couldn't make
is taken off the breaker's count). With `twilio-verify`, Twilio makes and texts the code instead.

`verify`, in order: refuses inside a transaction; checks the number as `send_code` does; reads the
number's unexpired code; compares the HMAC in constant time; spends a match (`DELETE`), or counts a
miss as a try (`UPDATE`), on that code while it has tries left; counts the verification for the
breaker and remembers the number (its keyed hash) in `phone_auth_numbers`; dispatches
`CodeVerified` or `VerificationFailed`. A try whose `DELETE` or `UPDATE` found no row lost a race,
and answers as the code now stands, whatever was typed: `ExpiredCode` once it's spent, as a used
code does, `TooManyAttempts` while it's out of tries, and `InvalidCode` once a newer one replaced
it. Spaces and dashes in the code are ignored. With `twilio-verify`, Twilio counts, compares and
spends the code instead.

| Type | Fields |
| --- | --- |
| `SentCode` | `resend_after: u64`, seconds until the number's limits allow its next code; `expires_in: u64`, seconds the code works. `Serialize`s as `{"resend_after", "expires_in"}`. |
| `VerifiedPhone` | `phone: Phone`; `verified_at: Timestamp`. Only `verify` makes one, and in tests `testing::verified` (the `testing` feature). |
| `VerifiedPhone::create_token<U: HasApiTokens<Token = PersonalAccessToken> + Sync>(&self, user: &U, device: impl Into<String>)` | With `sanctum`: `PendingDeviceToken`; awaited, `laravel::Result<laravel_sanctum::NewAccessToken>`. Under a lock in the cache store on `phone-auth:token:{morph}:{key}` (held up to 10 seconds, waited for up to 5, then a `423` `LockTimeout`), deletes the user's tokens named `device`, then creates one |
| `.abilities(abilities: impl IntoIterator<Item = impl Into<String>>)` | `PendingDeviceToken`; default `["*"]` |
| `.expires_in(span: Span)` | `PendingDeviceToken`; `expires_at` is now plus `span`; default `None`, never |
| `.attributes(attributes: db::Values)` | `PendingDeviceToken`; columns the app added to `personal_access_tokens`, in the token's insert, through laravel-sanctum's `PendingToken::attributes`; Sanctum's columns keep its values; default none |

## Phone

| Item | Gives |
| --- | --- |
| `Phone::parse(input: &str)` | `Result<Phone, Error>`: `+`, country code and number, with spaces, dashes, dots or brackets, at most 32 characters, a real number (or a drama number), else `InvalidNumber` |
| `phone.e164()` | `&str`, such as `"+447700900123"`; also `Display`, `AsRef<str>`, `Serialize` |
| `phone.country()` | `&str`, the ISO 3166 region, such as `"GB"`, `"JE"`; `"001"` for no country, which `PHONE_AUTH_COUNTRIES` must list |
| `phone.is_mobile()` | `Mobile`, or `FixedLineOrMobile` (US, Canada) in libphonenumber's metadata |
| `phone.is_fictional()` | Ofcom's `+44 7700 900000`–`900999` or North America's `555-0100`–`555-0199` |
| `phone.masked()` | `"+44********23"`: the country code and last two digits; also `Debug` |
| `Deserialize` | from an E.164 string, through `parse` |

## Errors

`Error` is `#[non_exhaustive]`, returned inside a `laravel::Error`. `error.code()` is the JSON
`error`, `error.message()` the user's text, `Display` the developer's, naming what to do next.
`Error::from_laravel(&error)` gets it back; `PhoneAuthError` adds `is_<code>()` to `laravel::Error`
and to `Error` itself, as `Phone::parse` returns it.

| Variant | Status | `message()` | JSON fields |
| --- | --- | --- | --- |
| `InvalidNumber` | 422 | Enter your phone number with its country code. | |
| `NotMobile` | 422 | Enter a mobile number. | |
| `CountryNotAllowed { country }` | 422 | We can't send codes to numbers in that country. | `country` |
| `TooManySends { retry_after }` | 429 | Too many codes requested. Try again in 42 seconds. (minutes past 90 seconds) | `retry_after`, and the `Retry-After` header |
| `CountryPaused { country, retry_after }` | 503 | We can't send codes to that country right now. Try again in 45 minutes. (minutes past 90 seconds) | `country`, `retry_after` (seconds to the hour's end), and the `Retry-After` header |
| `SendFailed` | 503 | We couldn't send the code. Try again in a minute. | |
| `CheckFailed` | 503 | We couldn't check the code. Try again in a minute. | |
| `InvalidCode` | 422 | That code isn't right. Try again. | |
| `ExpiredCode` | 422 | That code has expired. Request a new one. | |
| `TooManyAttempts` | 429 | Too many wrong tries. Request a new code. | |
| `InTransaction` | 500 | Sign-in by phone isn't set up right yet. | |
| `Config { setting, message }` | 500 | Sign-in by phone isn't set up right yet. | |

A request that expects JSON gets `{"message", "error", ..fields}`. The 500s are left to the
framework, which reports them and answers its own 500. The developer's message of every refusal
goes to the log at `debug`.

## Events

Each is `#[non_exhaustive]`, `Clone` and `Debug` (numbers masked), dispatched after its change; a
listener's error is reported, not returned. With the `testing` feature, each has a `fake` to test a
listener with `app.listener(..)` (see [Testing](#testing)).

| Event | Fields | When |
| --- | --- | --- |
| `CodeSent` | `phone: Phone`, `driver: &'static str` (`"fake"` under the fake), `ip: Option<IpAddr>`, `device: Option<String>` | A code went out |
| `SendRefused` | `phone: Option<Phone>` (`None` for `InvalidNumber`), `error: Error`, `ip`, `device` | A send was refused, by the package or the provider, and nothing went out |
| `CodeVerified` | `phone: Phone` | A code checked out |
| `VerificationFailed` | `phone: Phone`, `error: Error` | A code was refused |
| `CountryPaused` | `country: String`, `sent: u64` (the hour's most), `baseline: f64` (verified codes an hour) | The breaker paused the country for the rest of the hour, once |
| `CountryResumed` | `country: String` | The first send to the country after an hour it paused |

## Drivers

| `PHONE_AUTH_DRIVER` | Feature | Codes | Settings |
| --- | --- | --- | --- |
| `log` | `log` (default) | ours, logged at `info`: `Sign-in code 123456 (PHONE_AUTH_DRIVER=log)` with `phone` masked and `minutes` | none; refused in production |
| `twilio-verify` | `twilio-verify` | Twilio's, made, texted and checked by Twilio Verify; none kept | `TwilioVerifyConfig`, below; required in production |
| `sms` | `sms` | ours, in the app's text, through `laravel::sms` | `SmsDriverConfig`, below, and `laravel::sms`'s own (`SMS_SENDER`, `SMS_FROM`, `TELNYX_KEY`, `TELNYX_MESSAGING_PROFILE_ID`) |

### Twilio Verify

`TwilioVerifyConfig`, read from the environment, or set with
`config.section_mut::<TwilioVerifyConfig>()`. It has no `Debug`, which would show the secrets.

| Variable | Field | What it sets |
| --- | --- | --- |
| `TWILIO_VERIFY_SERVICE_SID` | `service_sid` | The Verify service, `VA..`, whose code length, lifetime and tries apply |
| `TWILIO_ACCOUNT_SID`, `TWILIO_AUTH_TOKEN` | `account_sid`, `auth_token` | The account's credentials |
| `TWILIO_API_KEY`, `TWILIO_API_SECRET` | `api_key`, `api_secret` | An API key, `SK..`, used instead when both are set |

It posts `To` and `Channel=sms` to `https://verify.twilio.com/v2/Services/{service}/Verifications`,
and `To` and `Code` to `.../VerificationCheck`, with basic auth and a 10-second timeout, through
`laravel::http::client`, so `client::fake()` fakes it (README "Twilio Verify" has the answers). The number is
in the body, never the URL. Twilio's answers become these refusals; any other is logged at `warn`
by HTTP status and Twilio's error code only, as its messages can hold the number.

| Call | Twilio's answer | Refusal |
| --- | --- | --- |
| send | 201 | none: `CodeSent` |
| send | error 60200 (invalid parameter) | `InvalidNumber` |
| send | error 60205 (landline) | `NotMobile` |
| send | error 60605 (geo permissions) | `CountryNotAllowed { country }` |
| send | error 60203 (too many sends) | `TooManySends`, waiting `PHONE_AUTH_CODE_MINUTES` |
| send | error 60212 (concurrent requests) | `TooManySends`, waiting 1 second |
| send | Fraud Guard (60410), any other, or no answer | `SendFailed` |
| check | `approved` | none: `VerifiedPhone` |
| check | `pending` | `InvalidCode` |
| check | `max_attempts_reached`, or error 60202 | `TooManyAttempts` |
| check | `canceled`, `expired`, or 404 (approved, expired or out of tries already) | `ExpiredCode` |
| check | error 60200 (a code that isn't 4 to 10 characters) | `InvalidCode` |
| check | any other, or no answer | `CheckFailed`, not counted as a try |

### Laravel's SMS

`SmsDriverConfig`, read from the environment, or set with `config.section_mut::<SmsDriverConfig>()`.

| Variable | Field | Default | What it sets |
| --- | --- | --- | --- |
| `PHONE_AUTH_SMS_MESSAGE` | `message` | `Your sign-in code is {code}. It expires in {minutes} minutes.` | The text: `{code}` is the code, `{minutes}` its lifetime |
| `PHONE_AUTH_SMS_SENDER` | `sender` | `SMS_SENDER`'s | The `laravel::sms` sender |

It makes and keeps our own code, then sends with `laravel::sms::to(e164).sender(..).send(text)`,
which waits for the provider, rather than `queue`, which would keep the code in a job. Any failure
is `SendFailed`, logged at `warn` by the provider's HTTP status and error code only (Telnyx's
messages can hold the number), or as "didn't answer", or as a setup problem with the settings to
check. The code's row stays, and the next send replaces it.

| Autofill | What the text needs |
| --- | --- |
| Safari and Chrome (WebOTP), and iOS apps with associated domains | A last line `@your.domain #{code}`; the code fills in only on that domain |
| iOS Messages | The word "code" near the code |
| Android apps, SMS Retriever API | The app's 11-character hash on a line of its own, at most 140 bytes in all; before the domain line when both are there |

## Testing

| Item | What it does |
| --- | --- |
| `testing::fake()` | `PhoneAuthFake`: from now on the application records codes instead of sending them, whatever the driver; panics outside an application with the provider, and in production |
| `fake.code_for(phone)` | The newest code sent to `phone`; panics if none |
| `fake.assert_sent_to(phone)`, `fake.assert_not_sent_to(phone)` | A code was, or wasn't, sent to `phone` |
| `fake.assert_nothing_sent()` | No code was sent |
| `fake.sent()` | `Vec<Phone>`, oldest first, once per code |
| `fake.fail_sends()` | From now on every send fails as `SendFailed`, after the number checks and limits, dispatching `SendRefused` and recording nothing |
| `testing::verified(phone: &str)` | With the `testing` feature (for `[dev-dependencies]` only): a `VerifiedPhone` verified now, without a code, for unit tests; panics for a number that isn't one, and in production. Outside an application its `verified_at` is the system clock |
| `CodeSent::fake(phone: &str)` | With `testing`: driver `"fake"`, no `ip` or `device`. Each `fake` panics for a number that isn't one, and its fields are public to change |
| `SendRefused::fake(phone: &str, error: Error)` | With `testing`: `phone` set, no `ip` or `device` |
| `CodeVerified::fake(phone: &str)`, `VerificationFailed::fake(phone: &str, error: Error)` | With `testing` |
| `CountryPaused::fake(country: &str)` | With `testing`: `sent` 20, `baseline` 0 |
| `CountryResumed::fake(country: &str)` | With `testing` |

## Database and commands

| Table | Columns |
| --- | --- |
| `phone_auth_codes` | `id`; `phone` varchar(16) unique; `code_hash` varchar(64), the HMAC-SHA256 hex; `attempts` integer, default 0; `expires_at` timestamp, indexed; `created_at` timestamp |

| `phone_auth_stats` | `id`; `country` varchar(3); `hour` timestamp, the hour's start in UTC; `sent` and `verified` bigint, default 0; `paused` boolean, default false; unique (`country`, `hour`) |

| `phone_auth_numbers` | `id`; `phone_hash` varchar(64) unique, the number's HMAC-SHA256 hex under a key derived from `APP_KEY`, never the number; `verified_at` timestamp, indexed, when it last verified |

Migrations `0001_01_05_000101_create_phone_auth_codes_table`,
`0001_01_05_000102_create_phone_auth_stats_table` and
`0001_01_05_000103_create_phone_auth_numbers_table`. The stats are a row a country an hour, never
pruned (they hold no number). The numbers are a row a number that verified, pruned once it hasn't
verified in `PHONE_AUTH_BREAKER_REMEMBER_DAYS`.

| Command | Schedule | What it does |
| --- | --- | --- |
| `phone-auth:prune` | hourly | Deletes expired codes, with their numbers, and the numbers in `phone_auth_numbers` not verified in `PHONE_AUTH_BREAKER_REMEMBER_DAYS` |
| `phone-auth:conversion [--days 7]` | | Prints each country's codes sent, verified, and verified %, most sent first |

## The breaker

`BreakerConfig`, read from the environment, or set with `config.section_mut::<BreakerConfig>()`.

| Variable | Field | Default | Range | What it sets |
| --- | --- | --- | --- | --- |
| `PHONE_AUTH_BREAKER_MULTIPLE` | `multiple` | `5` | 2 to 100 | Times its hourly average of verified codes a country may get in an hour |
| `PHONE_AUTH_BREAKER_MINIMUM` | `minimum` | `20` | 1 to 1,000,000 | Codes a country may always get in an hour |
| `PHONE_AUTH_BREAKER_REMEMBER_DAYS` | `remember_days` | `180` | 1 to 3,650 | Days a number that verified still gets codes while its country is paused |

A country's most this hour is `max(ceil(multiple × average), minimum)`. The average is the verified
codes of its unpaused hours in the 7 days before this hour, over the hours since the first of
them, so sends nobody verifies don't raise it. A send is counted by
`UPDATE .. SET sent = sent + 1 WHERE country AND hour AND NOT paused AND sent < most`; when that
changes no row, `UPDATE .. SET paused = true WHERE .. AND NOT paused` pauses the country, and the
one send that changed it dispatches `CountryPaused`. Then a number in `phone_auth_numbers` that
verified in the last `PHONE_AUTH_BREAKER_REMEMBER_DAYS`, under the app key or one of
`APP_PREVIOUS_KEYS`, is counted and sent all the same; any other is `CountryPaused`. The first send of an hour makes its
row (`insert_or_ignore`), and the one that made it dispatches `CountryResumed` if the country's last
hour before was paused.

| Call | Returns |
| --- | --- |
| `PhoneAuth::conversion()` | `PendingConversion`; awaited, `laravel::Result<Vec<Conversion>>`, most sent first, over the last 7 days and this hour |
| `.since(span: Span)` | `PendingConversion`, counting from `span` before this hour |
| `Conversion` | `country: String`, `sent: u64`, `verified: u64`; `Serialize` |

## Features

| Feature | Default | What it adds |
| --- | --- | --- |
| `log` | yes | The `log` driver |
| `twilio-verify` | no | The `twilio-verify` driver and `TwilioVerifyConfig` |
| `sms` | no | The `sms` driver and `SmsDriverConfig` |
| `testing` | no | `testing::verified` and each event's `fake`; for `[dev-dependencies]` only |
| `sanctum` | no | `VerifiedPhone::create_token` and `PendingDeviceToken`, with laravel-sanctum 0.7 |

Models and the code store need a database driver: build with one of `laravel/database-sqlite`,
`laravel/database-postgres` or `laravel/database-mysql`, as an app does.
