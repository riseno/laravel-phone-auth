# laravel-phone-auth

Sign in with a mobile number and a one-time SMS code for Laravel Rust apps, with fraud limits built in.

- **Two calls.** `PhoneAuth::send_code(phone)` texts a code, and `PhoneAuth::verify(phone, code)` gives a `VerifiedPhone`. Finding the user and issuing their token stay yours.
- **SMS pumping is expensive, so the limits come first.** Only mobiles, only the countries you list, and send limits per number, IP address and device, shared by every server.
- **Safe on any number of servers.** Codes are kept as their HMAC, checked in constant time, and each try and spend is one statement the database runs alone.

> An AWS End User Messaging Notify driver, `aws-notify`, comes in a later release.

## Requirements

Rust 1.99, Laravel Rust 0.7 (`laravel-rust =0.7.0`), and PostgreSQL, MySQL or SQLite.

## Install

```toml
[dependencies]
laravel-phone-auth = "0.3"
```

The previous minor is for laravel-rust 0.5: use laravel-phone-auth 0.2. On laravel-rust 0.4, use 0.1. The `log` driver is on by default. Add the features you use, such as `features = ["twilio-verify", "sanctum"]`.

## At a glance

```rust,no_run
use laravel::http::{Json, StatusCode};
use laravel::prelude::*;
use laravel::validation::ValidRequest;
use laravel_phone_auth::prelude::*;

#[laravel::input]
#[validate(anyone)]
pub struct SendCode {
    #[validate(required, max_length(32))]
    phone: String,
}

#[laravel::input]
#[validate(anyone)]
pub struct SignIn {
    #[validate(required, max_length(32))]
    phone: String,
    #[validate(required, max_length(16))]
    code: String,
}

// POST /auth/code
pub async fn send(request: ValidRequest<SendCode>) -> laravel::Result<(StatusCode, Json<SentCode>)> {
    let sent = PhoneAuth::send_code(&request.phone).ip(request.request().ip()).await?;
    Ok((StatusCode::ACCEPTED, Json(sent)))   // {"resend_after": 60, "expires_in": 600}
}

// POST /auth/token
pub async fn token(Valid(input): Valid<SignIn>) -> laravel::Result<Json<serde_json::Value>> {
    let verified = PhoneAuth::verify(&input.phone, &input.code).await?;   // 422 or 429 with a JSON body
    // Find or create the user whose phone is verified.phone, and issue their token.
    Ok(Json(serde_json::json!({ "phone": verified.phone })))
}
```

## Contents

- [Setting up](#setting-up)
- [Sending a code](#sending-a-code)
- [Checking the code](#checking-the-code)
- [Issuing a token](#issuing-a-token)
- [Phone numbers](#phone-numbers)
- [Limits against SMS pumping](#limits-against-sms-pumping)
- [Handling refusals](#handling-refusals)
- [Events](#events)
- [Drivers](#drivers)
- [Testing your app](#testing-your-app)
- [Security](#security)
- [Limits](#limits)
- [Testing the crate](#testing-the-crate)

## Setting up

Register the provider in `src/app.rs`, then run `laravel migrate` for its tables (`phone_auth_codes`, `phone_auth_stats` and `phone_auth_numbers`):

```rust,no_run
use laravel::Application;
use laravel_phone_auth::PhoneAuthServiceProvider;

let app = Application::configure().with_providers(|providers| {
    providers.add(PhoneAuthServiceProvider);
});
# let _ = app;
```

Then choose the driver and the countries in `.env`, and keep the cache where every server sees it:

```ini
PHONE_AUTH_DRIVER=log
PHONE_AUTH_COUNTRIES=GB,IE,US,CA
CACHE_STORE=database
```

`PHONE_AUTH_COUNTRIES` takes ISO 3166 codes, or `*` for every country. Numbers of no country, `001`, get codes only where `001` is listed too, `*` or not: they're satellite phones (Inmarsat's +870, Iridium's +881) and international networks (+882), among the dearest texts there are and a favourite of SMS pumping. Give `*,001` or `GB,001` if you really mean them.

Booting fails, naming the setting to fix, for a setting out of range or a driver this build doesn't have; and in production for the `log` driver, `twilio-verify` without its service and credentials, `sms` through the `log` sender or a Telnyx sender without its key or number, a cache store the limits can't hold in (`memory`, as each server would count alone, `discard`, which keeps nothing, or a `failover` store that uses `memory` first or falls back to `discard`), or an empty `PHONE_AUTH_COUNTRIES`. Every setting is in [docs/api.md](docs/api.md#settings).

## Sending a code

`send_code` checks the number, counts the send against its limits, makes and keeps the code, and has the driver text it. Give it the client's IP address and device, so their limits count too:

```rust,no_run
# use laravel::http::{Json, StatusCode};
# use laravel::validation::ValidRequest;
# use laravel_phone_auth::{PhoneAuth, SentCode};
# #[laravel::input] #[validate(anyone)] pub struct SendCode { #[validate(required)] phone: String }
pub async fn send(request: ValidRequest<SendCode>) -> laravel::Result<(StatusCode, Json<SentCode>)> {
    let sent = PhoneAuth::send_code(&request.phone)
        .ip(request.request().ip())
        .device(request.request().header("x-device-id").unwrap_or_default())
        .await?;
    Ok((StatusCode::ACCEPTED, Json(sent)))
}
```

`request.ip()` is the client's address once you [trust your load balancer](https://github.com/laravel/rust-framework/blob/0.x/docs/middleware.md#trusting-proxies). Trust its addresses rather than `*`, unless every request reaches the app through it: with `*`, a client that reaches the app directly picks its own address in `X-Forwarded-For`, and with it a fresh IP limit each time. The device ID is the client's to choose, so its limit catches a misbehaving app, not a pumper, who sends a new one each time; the IP and number limits and the breaker are what hold. An empty device ID counts against no device. `SentCode` says when the number may have its next code and how long this one works, in seconds, for the app's countdown. The code itself is never returned, so a handler can't leak it.

Call `send_code` and `verify` outside any database transaction of yours: a rollback would undo the sends and tries they count, so inside one they refuse with `InTransaction`.

## Checking the code

`verify` compares the code, then spends it if it's right or counts the try if not, so it passes once, on one server. A request that loses a race for the right code, such as a double tap or a retry, gets `ExpiredCode`, as a used code does:

```rust,no_run
# use laravel_phone_auth::prelude::*;
# async fn example(phone: &str, code: &str) -> laravel::Result<()> {
let verified = PhoneAuth::verify(phone, code).await?;
verified.phone.e164();       // "+447700900123"
verified.phone.country();    // "GB"
verified.verified_at;        // when the code checked out
# Ok(()) }
```

Only the newest code sent to a number works, for `PHONE_AUTH_CODE_MINUTES` (10), and for `PHONE_AUTH_MAX_ATTEMPTS` tries (5); the right code on the last try still passes. Spaces and dashes between digits are fine. Outside tests, `VerifiedPhone` is made only by `verify`, so a function that signs a person in can take a `&VerifiedPhone` and never be called with a number that was only typed in.

## Issuing a token

By default the package stops at `VerifiedPhone`. Find or create the user by `verified.phone.e164()`, then issue their token with the crate you use.

A user who has only a phone still needs what `#[derive(Authenticatable)]` asks for: make `phone` the username, give a `password` nobody knows, and keep the `remember_token`. In the users migration, put `table.string("phone").unique();` where `email` was. Then finding or creating the user is one call:

```rust,ignore
// src/models/user.rs
use laravel::auth::{Authenticatable, RememberToken};
use laravel::hash::PasswordHash;
use laravel::model::{create, model};
use laravel::time::Timestamp;
use laravel_phone_auth::VerifiedPhone;

#[model]
#[derive(Authenticatable)]
pub struct User {
    pub id: i64,
    #[auth(username)]
    pub phone: String,
    #[serde(skip)]
    pub password: PasswordHash,
    #[serde(skip)]
    pub remember_token: Option<RememberToken>,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

impl User {
    /// The user whose number just verified, created on their first sign-in.
    pub async fn for_phone(verified: &VerifiedPhone) -> laravel::Result<User> {
        User::first_or_create(
            User::phone.eq(verified.phone.e164()),
            create!(User { password: laravel::str::random(40), .. }),   // no one's password
        )
        .await
    }
}
```

With the `sanctum` feature, `create_token` issues a [laravel-sanctum](https://crates.io/crates/laravel-sanctum) 0.7 token, one per device:

```rust,ignore
let verified = PhoneAuth::verify(&input.phone, &input.code).await?;
let user = User::for_phone(&verified).await?;            // as above: find or create
let token = verified
    .create_token(&user, &input.device_id)               // named by the device's ID
    .expires_in(180.days())                              // default: never, as laravel-sanctum's
    .await?;
Ok(Json(json!({ "token": token.plain_text_token })))
```

It deletes the user's tokens named by that device ID, then creates one, so signing in again on a device revokes its last token and leaves the others. Sign-ins at once take turns through a lock in the cache store, on any number of servers, so the device keeps one token; call it outside a database transaction for that to hold. `.abilities([..])` narrows what the token may do (default `["*"]`; check it with `HasApiTokens::token_can(&user, ..)`, as `Authenticatable` has a `token_can` of its own), and `.attributes(db::values! { device_name: .., device_model: .. })` fills columns your app added to `personal_access_tokens` in the same insert (Sanctum's own columns keep its values). The user model needs `impl HasApiTokens for User { type Token = PersonalAccessToken; }` (`create_token` issues Sanctum's own token model, not a custom one) and an `i64` key, as that token model does: a new app's `User` has `pub id: u64`, so change it to `pub id: i64` in `src/models/user.rs`. Sign-out, device lists and idle expiry are laravel-sanctum's and yours.

## Phone numbers

`Phone::parse` takes a number in international form, with spaces, dashes, dots or brackets, and gives it in E.164 with its country. Mobile and country checks are `send_code`'s:

```rust
use laravel_phone_auth::Phone;

let phone = Phone::parse("+44 7700 900123")?;
assert_eq!(phone.e164(), "+447700900123");
assert_eq!(phone.country(), "GB");
assert!(phone.is_mobile());
assert_eq!(phone.masked(), "+44********23");   // as Debug shows it
# Ok::<(), laravel_phone_auth::Error>(())
```

Only mobiles get codes, and where mobiles and landlines can't be told apart, as in the US and Canada, those numbers too. Landlines, toll-free, premium-rate, personal, pager and VoIP numbers are `NotMobile`. A country is its ISO 3166 region, so `+44` numbers in Jersey (`JE`), Guernsey (`GG`) and the Isle of Man (`IM`) need those codes in `PHONE_AUTH_COUNTRIES` too.

The examples use Ofcom's drama numbers, `+44 7700 900000` to `900999`, which no phone has; North America's `555-0100` to `555-0199` are the same. `phone.is_fictional()` says so, and in production `send_code` and `verify` refuse them as `InvalidNumber`.

## Limits against SMS pumping

Every send counts against these, in the cache store all servers share, and a send over one is `TooManySends { retry_after }`:

| Who | Limit | Setting |
| --- | --- | --- |
| The number | one code each 60 seconds, 3 an hour, 6 a day | `PHONE_AUTH_RESEND_SECONDS`, `PHONE_AUTH_SENDS_PER_HOUR`, `PHONE_AUTH_SENDS_PER_DAY` |
| The IP address (an IPv6 /64 is one) | 10 an hour | `PHONE_AUTH_IP_SENDS_PER_HOUR` |
| The device | 10 an hour | `PHONE_AUTH_DEVICE_SENDS_PER_HOUR` |

The client's limits are counted first, so a client over its own can't use up someone's number. The limits are Laravel's rate limiter, a token bucket: "3 an hour" is a burst of 3, then one more every 20 minutes. Before any limit, a number must be a mobile (`NotMobile`) in a listed country (`CountryNotAllowed`).

### The per-country breaker

After the limits, each send counts against its country's hour. Once a country's sends this hour reach `PHONE_AUTH_BREAKER_MULTIPLE` (5) times its hourly average of verified codes over the last 7 days, and at least `PHONE_AUTH_BREAKER_MINIMUM` (20), the breaker trips. The average is of codes people typed in, so the sends nobody verifies, which pumping's are, never raise it, however patiently an attacker stays under the most.

**A trip pauses only that country, only for the rest of the hour, and only for new numbers.** Sends to numbers there that never verified are `CountryPaused` (503) until the hour ends, with the seconds left in `retry_after` and `Retry-After`; numbers that verified in the last `PHONE_AUTH_BREAKER_REMEMBER_DAYS` (180) still get their codes, so someone who trips the breaker on purpose keeps only new sign-ups out, not your users. Every other country keeps sending, and codes already sent still check out. The `CountryPaused` event fires once for your alerts, and `CountryResumed` with the first send after. The count and the check are one `UPDATE`, so every server stops at the same count.

**Before a launch or a campaign, raise `PHONE_AUTH_BREAKER_MINIMUM` first.** The average leaves paused hours out, so honest demand above the minimum from new numbers stays held at the minimum, hour after hour, until you raise it. Set it above the most codes one country should get in your busiest hour:

```ini
PHONE_AUTH_BREAKER_MINIMUM=500   # launch week: up to 500 codes an hour to one country
```

The average counts from the country's first hour in the week, so a new app isn't held to the empty hours before it.

To know a number verified, the breaker keeps it in `phone_auth_numbers`: not the number, but its HMAC-SHA256 under a key derived from `APP_KEY` (one under each of `APP_PREVIOUS_KEYS` still counts), with when it last verified. `phone-auth:prune` deletes those that haven't verified in `PHONE_AUTH_BREAKER_REMEMBER_DAYS`. List it in your privacy policy as "a keyed hash of your phone number and when you last signed in with it, kept for 180 days, to keep sign-in working for you during an attack on our texts". A key rotation forgets them once the old key is out of `APP_PREVIOUS_KEYS`.

`phone-auth:conversion` (or `PhoneAuth::conversion().await?`) shows each country's codes sent against codes verified over the last 7 days (`--days` for more). Pumping shows as sends nobody verifies:

```text
┌─────────┬──────┬──────────┬────────────┐
│ Country ┆ Sent ┆ Verified ┆ Verified % │
╞═════════╪══════╪══════════╪════════════╡
│ GB      ┆ 412  ┆ 371      ┆ 90         │
│ LV      ┆ 160  ┆ 2        ┆ 1          │
└─────────┴──────┴──────────┴────────────┘
```

## Handling refusals

A refusal returned with `?` answers with its status, and a request that expects JSON gets the user's message, a code to match on, and the refusal's fields; a `429`, and a paused country's `503`, send their wait as `Retry-After` too:

```json
{ "message": "Too many codes requested. Try again in 42 seconds.", "error": "too_many_sends", "retry_after": 42 }
```

In code, `PhoneAuthError` (in the prelude) checks each one, on the `laravel::Error` the calls return and on the `Error` from `Phone::parse`, and `Error::from_laravel` gets the variant back:

```rust,no_run
# use laravel_phone_auth::prelude::*;
# async fn example(phone: &str, code: &str) -> laravel::Result<()> {
match PhoneAuth::verify(phone, code).await {
    Ok(verified) => { /* sign them in */ }
    Err(error) if error.is_invalid_code() => { /* ask again */ }
    Err(error) => return Err(error),
}
# Ok(()) }
```

`error.to_string()` is for you, and names what to do next; `error.message()` is for the user. Every refusal, its status and its message are in [docs/api.md](docs/api.md#errors).

## Events

| Event | When |
| --- | --- |
| `CodeSent` | A code went out: `phone`, `driver`, `ip`, `device` |
| `SendRefused` | A send was refused, and nothing went out: the number, its country, a limit, or the provider |
| `CodeVerified` | A code checked out |
| `VerificationFailed` | A code was wrong, expired or out of tries |
| `CountryPaused` | The breaker paused a country for the rest of the hour: `country`, `sent`, `baseline` |
| `CountryResumed` | The first send to a country after an hour it was paused |

Listen as to any event; a listener's error is reported, not returned, so it never fails a sign-in. `Debug` masks the numbers, so logging an event logs no number:

```rust,no_run
use laravel::event::{Event, listener};
use laravel_phone_auth::SendRefused;

#[listener]
pub async fn watch(event: Event<SendRefused>) -> laravel::Result<()> {
    tracing::warn!(error = event.error.code(), ip = ?event.ip, phone = ?event.phone, "code refused");
    Ok(())
}
```

To test a listener on its own, give `app.listener` an event's `fake`, with the `testing` feature in `[dev-dependencies]` (see [Testing your app](#testing-your-app)). Each fills in what it isn't given, and the fields are public to change: `CodeSent::fake(phone)`, `SendRefused::fake(phone, error)`, `CodeVerified::fake(phone)`, `VerificationFailed::fake(phone, error)`, `CountryPaused::fake(country)` and `CountryResumed::fake(country)`.

```rust,ignore
use laravel::testing::prelude::*;
use laravel_phone_auth::{Error, SendRefused};

#[laravel::test]
async fn a_refusal_is_logged(app: Application) -> laravel::Result<()> {
    let mut refused = SendRefused::fake("+447700900123", Error::SendFailed);
    refused.device = Some("iphone-1".to_owned());

    app.listener(watch, refused).await
}
```

## Drivers

| `PHONE_AUTH_DRIVER` | Feature | Codes |
| --- | --- | --- |
| `log` | `log`, on by default | Ours, written to the log at `info` with the number masked. Refused in production. |
| `twilio-verify` | `twilio-verify` | Twilio's, made, texted and checked by Twilio Verify, so none reaches your database |
| `sms` | `sms` | Ours, in your text, through Laravel's `laravel::sms` (Telnyx) |

### Twilio Verify

Turn on the `twilio-verify` feature, then give the driver a [Verify service](https://console.twilio.com/us1/develop/verify/services) and the account's credentials:

```ini
PHONE_AUTH_DRIVER=twilio-verify
TWILIO_VERIFY_SERVICE_SID=VA...
TWILIO_ACCOUNT_SID=AC...
TWILIO_AUTH_TOKEN=...
```

An API key, `TWILIO_API_KEY` and `TWILIO_API_SECRET`, is used instead of the auth token when both are set. Production doesn't boot without the service and one pair.

The number checks and the send limits still run first, so Twilio is never asked to text a number they refuse. The code's length, lifetime and tries are the service's settings in Twilio's console, not `PHONE_AUTH_CODE_LENGTH` and `PHONE_AUTH_MAX_ATTEMPTS`. Set `PHONE_AUTH_CODE_MINUTES` to the service's lifetime (10 minutes unless you change it), so `expires_in` matches. Twilio's refusals become the package's: a number it can't text is `InvalidNumber`, `NotMobile` or `CountryNotAllowed` (its geo permissions), its own send limits are `TooManySends`, and Fraud Guard and outages are `SendFailed`. When Twilio doesn't answer a check, `verify` refuses with `CheckFailed` (503), which doesn't count as a try. Under `testing::fake()` nothing reaches Twilio.

To test the driver itself, fake Twilio's host with the HTTP client's fake instead. These are the answers the driver reads (the rest of the mapping is in [docs/api.md](docs/api.md#twilio-verify)):

```rust,no_run
use laravel::http::client;
use serde_json::json;

# fn example() {
let twilio = client::fake()
    .with(
        "verify.twilio.com/v2/Services/*/Verifications",
        client::response().status(201).json(json!({ "status": "pending" })),   // sent
    )
    .with(
        "verify.twilio.com/v2/Services/*/VerificationCheck",
        json!({ "status": "approved" }),   // passes; "pending" is InvalidCode
    )
    .prevent_stray_requests();
// A refusal is Twilio's error body: 400 with { "code": 60200 } is InvalidNumber.
let refused = client::response().status(400).json(json!({ "code": 60200 }));
# let _ = (twilio, refused);
# }
```

### Laravel's SMS

Turn on the `sms` feature, and the package's own codes go out through [`laravel::sms`](https://github.com/laravel/rust-framework/blob/0.x/docs/sms.md) and its sender, now rather than queued, so a failure is `SendFailed` at once and no code waits in a job:

```ini
PHONE_AUTH_DRIVER=sms
SMS_SENDER=telnyx
TELNYX_KEY=...
SMS_FROM=+15555550150
PHONE_AUTH_SMS_MESSAGE="{code} is your Housebell code. It expires in {minutes} minutes.\n\n@housebell.app #{code}"
```

`{code}` is the code and `{minutes}` its lifetime; the default is `Your sign-in code is {code}. It expires in {minutes} minutes.` Phones fill the code in for the person:

- **iOS and Android browsers** (Safari, Chrome's WebOTP) fill it into your site when the last line is `@your.domain #{code}`, and only on that domain, which also stops a phishing page from using it. iOS apps get the same from that line with associated domains, and find a code in any text that says "code".
- **Android apps** read it with the SMS Retriever API when the text holds the app's 11-character hash, on a line of its own, within 140 bytes. With the domain line too, put the hash just before it.

`PHONE_AUTH_SMS_SENDER` picks a sender other than `SMS_SENDER`'s. Booting fails for a message without `{code}` or a sender that isn't defined, and in production for the `log` sender (which logs the number and the text) or a Telnyx sender missing `TELNYX_KEY`, or both `SMS_FROM` and `TELNYX_MESSAGING_PROFILE_ID`.

## Testing your app

`laravel_phone_auth::testing::fake()` records codes instead of texting them, whatever the driver, so a test reads the code back. The number checks, the limits, the code checks and the events are the real ones:

```rust,ignore
use laravel::testing::prelude::*;
use laravel_phone_auth::testing;

#[laravel::test]
async fn the_code_from_the_text_signs_in(app: Application) {
    let sms = testing::fake();

    app.post("/auth/code").json(json!({ "phone": "+447700900123" })).await.assert_accepted();
    let code = sms.code_for("+447700900123");
    app.post("/auth/token")
        .json(json!({ "phone": "+447700900123", "code": code }))
        .await
        .assert_ok();
    sms.assert_sent_to("+447700900123");
}
```

It also has `assert_not_sent_to`, `assert_nothing_sent` and `sent()`, and `sms.fail_sends()` makes every send from then on fail as `SendFailed`, as a provider that's down would. It refuses to run in production.

To unit-test the code that signs a person in without sending a code, turn on the `testing` feature in `[dev-dependencies]` only, and make a `VerifiedPhone` with `testing::verified`.

```toml
[dev-dependencies]
laravel-phone-auth = { version = "0.3", features = ["testing"] }
```

```rust,ignore
let verified = laravel_phone_auth::testing::verified("+447700900123");
let user = User::for_phone(&verified).await?;
```

Outside tests only `PhoneAuth::verify` makes one, and `testing::verified` refuses to run in production.

## Security

- **What's kept.** One row per number that asked: the newest code's HMAC-SHA256 under `APP_KEY` (with the number, so no two numbers' digests match), its expiry and its tries. `phone-auth:prune` runs hourly and deletes expired rows, numbers and all. Codes keep working across an `APP_PREVIOUS_KEYS` rotation. With `twilio-verify` no code is kept: Twilio holds its codes. The breaker keeps counts a country an hour in `phone_auth_stats`, and the numbers that verified as a keyed hash in `phone_auth_numbers`, for `PHONE_AUTH_BREAKER_REMEMBER_DAYS`. The limits are kept in the cache under the same keyed hash, not the number, since the cache logs its keys and a plain hash of a number is found by hashing every number.
- **What's logged.** Never a code or a full number, but the `log` driver's line, which shows the code with the number masked, and which production refuses. A provider's refusal (Twilio's, or Telnyx's through `sms`) is logged by HTTP status and error code only, as their messages can hold the number. `Phone`'s `Debug` is masked.
- **Codes.** Six digits by default (6 to 10), from the operating system's randomness, compared in constant time.
- **Many servers.** A try is compared with the code it read, then a right one is spent by one `DELETE`, and a wrong one counted by one `UPDATE`, each `WHERE code_hash = .. AND attempts < max`. So tries at once on several servers share the count, a new code sent meanwhile gets no uncounted try, and a code passes once. A try whose statement found no row lost a race, and answers as the code now stands, whatever was typed. The send limits are compare-and-swaps in the shared cache.

## Limits

- **Someone who knows a number can use up its sends, and its code's tries.** The per-number limits count requests for the number, and a code's tries count wrong codes for it, whoever makes them; the client's own limits come first and slow the sends down. `verify` also tells whether a code is waiting for a number (`ExpiredCode` or `InvalidCode`), as Twilio Verify does.
- **An IPv6 network bigger than a /64 is many clients.** A host given a /48 has 65,536 /64s, each with its own IP limit; the number limits and the breaker still hold.
- **Numbers that verified before skip the breaker.** While their country is paused they still get codes, within their own limits (6 a day each), so pumping through them needs a number that once got and typed in a code.
- **Carrier-grade NAT.** Many phones on a mobile network can share one IPv4 address, and so its 10 an hour; raise `PHONE_AUTH_IP_SENDS_PER_HOUR` if honest users trip it.
- **Bursts.** The limits are token buckets, so within one hour a number can get its 3, then one more every 20 minutes.
- **A launch can trip the breaker.** Raise `PHONE_AUTH_BREAKER_MINIMUM` before one: a trip holds that country at the minimum until the hour ends, and demand above it keeps tripping it.

## Testing the crate

`cargo test --features laravel/database-sqlite` runs everything on SQLite. To run on PostgreSQL or MySQL, start one and point `TEST_DATABASE_URL` at it; each test creates and drops its own database there:

```sh
docker run -d --name lpa-pg -e POSTGRES_PASSWORD=password -p 57006:5432 postgres:16
TEST_DATABASE_URL=postgres://postgres:password@127.0.0.1:57006/phone_auth \
  cargo test --all-features --features laravel/database-postgres --lib --tests

docker run -d --name lpa-mysql -e MYSQL_ROOT_PASSWORD=password -p 34700:3306 mysql:8.4
TEST_DATABASE_URL=mysql://root:password@127.0.0.1:34700/phone_auth \
  cargo test --all-features --features laravel/database-mysql --lib --tests
```

`tests/distributed.rs` runs ten servers on one database at once, under the fake and through each driver.

## License

MIT. See the LICENSE file.
