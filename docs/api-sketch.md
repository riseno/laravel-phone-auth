# API sketch

**This is the design from before the code, kept as the record of why the API looks as it does. It is
not the API as shipped.** The README and `docs/api.md` describe what's built, and they win wherever
they differ. The "step N" and ✓ marks below are the build plan's, not releases.

What changed after the sketch:

- `Error::CountryPaused { country, retry_after }` carries the seconds left in the paused hour, and is
  sent as `Retry-After`. The event `CountryPaused` has `country`, `sent` and `baseline` (verified
  codes an hour, not sends); `CountryResumed` has `country` only.
- The breaker's average counts verified codes, and numbers that verified recently still get codes
  while a country is paused (`phone_auth_numbers`).
- `Error::CheckFailed` (503) was added, and `PhoneAuthError` works on `Error` as well as
  `laravel::Error`.
- With the `testing` feature, `testing::verified(phone)` and each event's `fake(..)` were added.
- The `aws-notify` driver and feature aren't in 0.1.0: `PHONE_AUTH_DRIVER=aws-notify` says so at
  boot.

## The whole package in one screen

```rust,ignore
use laravel_phone_auth::prelude::*;

// Setup: src/app.rs and .env
providers.add(PhoneAuthServiceProvider);
// PHONE_AUTH_DRIVER=log (twilio-verify, aws-notify, sms)   PHONE_AUTH_COUNTRIES=GB,US,IE
// CACHE_STORE=database (or redis): the throttles are shared by every server

// Sending: POST /auth/code {phone}
let sent = PhoneAuth::send_code("+447700900123").await?;           // per-number limits only
let sent = PhoneAuth::send_code(&input.phone)
    .ip(request.ip())                                             // 10 an hour per IP address
    .device(&input.device_id)                                     // 10 an hour per device
    .await?;
sent.resend_after;  sent.expires_in;                              // seconds; Json(sent) as the 202 body

// Verifying: POST /auth/token {phone, code, device_id}
let verified = PhoneAuth::verify("+447700900123", "123456").await?;   // VerifiedPhone, only this makes one
verified.phone.e164();  verified.phone.country();  verified.verified_at;
// The app finds or creates the user by verified.phone. Then, with the `sanctum` feature (step 6):
let token = verified.create_token(&user, &input.device_id).await?;    // one per device: replaces its last
token.plain_text_token;

// Numbers
let phone = Phone::parse("+44 7700 900123")?;                     // E.164 and a real number, or InvalidNumber
phone.e164();  phone.country();  phone.is_mobile();  phone.masked();   // "+447700900123", "GB", true, "+44********23"
phone.is_fictional();                                             // Ofcom's drama mobiles, NANP 555-01xx: refused in production

// Refusals, with a JSON body for API clients: {"message": .., "error": "too_many_sends", "retry_after": 42}
Err(error) if error.is_invalid_code() => ..                       // PhoneAuthError checks, one per variant

// Events: CodeSent, SendRefused, CodeVerified, VerificationFailed, CountryPaused, CountryResumed

// Tests
let sms = laravel_phone_auth::testing::fake();                     // never in production
app.post("/auth/code").json(json!({ "phone": "+447700900123" })).await.assert_status(202);
let code = sms.code_for("+447700900123");
sms.assert_sent_to("+447700900123");  sms.assert_nothing_sent();
```

## Concepts, and only these

| Concept | What it is |
| --- | --- |
| `PhoneAuth` | The two calls: `send_code` and `verify` |
| `PendingCode` | A send not yet awaited: `.ip(..)` and `.device(..)` add the client's limits |
| `SentCode` | What a send returns: `resend_after` and `expires_in`, in seconds |
| `VerifiedPhone` | Proof that the person holds the number: only `verify` makes one; with `sanctum`, it issues the device's token |
| `Phone` | A checked number in E.164, its country and whether it's a mobile |
| `Error`, `PhoneAuthError` | Why a number, a send or a code was refused, with a plain message and a JSON body |
| Events | `CodeSent`, `SendRefused`, `CodeVerified`, `VerificationFailed` and the breaker's `CountryPaused`, `CountryResumed` |
| Drivers | Who delivers the text, chosen by `PHONE_AUTH_DRIVER`, one Cargo feature each |
| `PhoneAuthConfig` | The settings, from `PHONE_AUTH_*` |
| `testing::fake()` | Records codes instead of texting them, for the app's tests |

Left out, on purpose:

- **Users.** The package proves the person holds the number. Finding or creating the user is the
  app's, so the package works with any user model. Tokens are the optional `sanctum` feature's, and
  without it the app issues its own (see "Tokens").
- **Routes.** The send route is one line, and the verify route needs the app's user and token code
  anyway, so routes would save little and hide the limits. The README shows both handlers.
- **Custom drivers.** The four drivers cover the providers in scope. A public driver trait can come
  later, when an app needs a fifth.
- **A code in the result.** `send_code` never returns the code, so a handler can't leak it in a
  response. Tests read it from the fake.
- **Voice calls, WhatsApp, email fallback.** Text messages only.
- **Changing a user's number.** That's a send and a verify on the new number, then the app's own
  update.

## Setup ✓

```rust,ignore
Application::configure().with_providers(|providers| {
    providers.add(PhoneAuthServiceProvider);
});
```

The provider registers the `phone_auth_codes` migration, the error renderer, the testing fake's
slot, and `phone-auth:prune` (hourly). Booting fails, naming the setting to fix, when:

- a setting is out of range;
- `PHONE_AUTH_DRIVER` is unknown, or its Cargo feature is off;
- in production: the driver is `log`, the cache store is `memory` (each server would count
  alone) or `discard` (nothing counts), or `PHONE_AUTH_COUNTRIES` is empty (`*` allows every
  country, on purpose, but numbers of no country, `001`, only when listed).

## Settings ✓

| Variable | Default | What it sets |
| --- | --- | --- |
| `PHONE_AUTH_DRIVER` | `log` | `log`, `twilio-verify` ✓, `sms` ✓, `aws-notify` (after the first release) |
| `PHONE_AUTH_COUNTRIES` | every country, outside production | ISO 3166 codes, such as `GB,US,IE`, or `*` |
| `PHONE_AUTH_CODE_LENGTH` | `6` | Digits in our own codes, 6 to 10 |
| `PHONE_AUTH_CODE_MINUTES` | `10` | How long a code works, 1 to 60 |
| `PHONE_AUTH_MAX_ATTEMPTS` | `5` | Wrong tries a code allows, 1 to 10 |
| `PHONE_AUTH_RESEND_SECONDS` | `60` | Seconds between codes to one number |
| `PHONE_AUTH_SENDS_PER_HOUR` | `3` | Codes to one number an hour |
| `PHONE_AUTH_SENDS_PER_DAY` | `6` | Codes to one number a day |
| `PHONE_AUTH_IP_SENDS_PER_HOUR` | `10` | Codes an hour from one IP address (an IPv6 /64 counts as one) |
| `PHONE_AUTH_DEVICE_SENDS_PER_HOUR` | `10` | Codes an hour from one device |

Each driver's own settings are in its section below. The throttles are the framework's rate
limiter (token buckets in the cache store): "3 an hour" is a burst of 3, then one more every 20
minutes.

## Sending ✓

```rust,ignore
pub async fn send(request: ValidRequest<SendCode>) -> laravel::Result<(StatusCode, Json<SentCode>)> {
    let sent = PhoneAuth::send_code(&request.phone)
        .ip(request.request().ip())
        .device(request.request().header("x-device-id").unwrap_or_default())
        .await?;
    Ok((StatusCode::ACCEPTED, Json(sent)))
}
```

`send_code(phone)` returns a `PendingCode`; awaiting it:

1. refuses inside a database transaction (`InTransaction`), as a rollback would undo the counts;
2. checks the number: `InvalidNumber` (not E.164, or not a real number), `NotMobile` (only
   `Mobile` and, as in the US, `FixedLineOrMobile` pass), `CountryNotAllowed { country }`;
3. counts the send against the device's and the IP's hourly limits, then the number's resend, hour
   and day limits, in that order: `TooManySends { retry_after }`. A refused send takes nothing from
   the limits after the one that refused it;
4. ✓ (step 5) counts the send against the country's breaker: `CountryPaused { country,
   retry_after }`, the seconds to the hour's end; a send
   the driver couldn't make is taken off the count;
5. sends: our own code (drawn from the OS's randomness, kept as its HMAC under `APP_KEY`, newest
   only, `PHONE_AUTH_CODE_MINUTES`, `PHONE_AUTH_MAX_ATTEMPTS` tries) through `log`, `sms` or
   `aws-notify`; or Twilio's, which Twilio makes and checks. A provider failure is `SendFailed`;
   a provider's refusal of the number or its own limits is the matching refusal above;
6. dispatches `CodeSent`; a refusal in 2 to 5 dispatches `SendRefused` instead.

It returns `SentCode { resend_after, expires_in }`: when the number's limits allow the next code,
and how long this one works.

## Verifying ✓

```rust,ignore
pub async fn token(Valid(input): Valid<SignIn>) -> laravel::Result<Json<Value>> {
    let verified = PhoneAuth::verify(&input.phone, &input.code).await?;
    let user = User::for_phone(&verified).await?;              // the app's: find or create
    // ...issue the device token (see "Tokens")
}
```

`verify(phone, code)`:

1. refuses inside a transaction, and checks the number as `send_code` does;
2. with our own codes: reads the newest code and compares the HMAC in constant time; spends a
   match with one `DELETE`, and counts a miss with one `UPDATE`, each `WHERE attempts < max`, so
   tries on every server share the count and a code passes once on one server; a try whose
   statement found no row answers as the code now stands. Refusals: `InvalidCode` (wrong, or not
   the newest), `ExpiredCode` (none waiting: expired, spent, by a request at once too, or never
   sent), `TooManyAttempts` (this code's tries are used up);
3. with Twilio Verify ✓: Twilio's verdict, mapped to the same refusals, and `CheckFailed` (503,
   not a try) when Twilio doesn't answer;
4. dispatches `CodeVerified`, or `VerificationFailed` with the refusal;
5. returns `VerifiedPhone { phone, verified_at }`.

## Numbers ✓

`Phone::parse(input)` takes a `+`, digits, and spaces, dashes, dots or brackets, at most 32
characters, and gives `InvalidNumber` for anything else before the parser sees it. It parses with the
`phonenumber` crate (libphonenumber's metadata) and keeps only real numbers.

| Method | Gives |
| --- | --- |
| `e164()` | `"+447700900123"`, as `Display`, `AsRef<str>` and `Serialize` do |
| `country()` | The ISO 3166 region, such as `"GB"`; `"001"` for a number of no country |
| `is_mobile()` | Mobile, or fixed-line-or-mobile where the two can't be told apart |
| `masked()` | `"+44********23"`, as `Debug` does, so a logged value shows no number |
| `is_fictional()` | Ofcom's drama mobiles (`+44 7700 900000` to `900999`) and North America's `555-0100` to `555-0199`, set aside for examples |

libphonenumber has no drama numbers, so `parse` takes them as the UK mobiles they're made to look
like: the README's examples and the tests use them. `send_code` and `verify` refuse every fictional
number in production as `InvalidNumber`.

## Refusals ✓

`Error`, returned inside a `laravel::Error`. `Display` is the developer's, naming what to do next;
`message()` is the user's; `code()` is the JSON `error`. A JSON request gets
`{"message", "error", ..fields}` with its status, and a 429 also gets `Retry-After`.

| Variant | Status | User's message | Fields |
| --- | --- | --- | --- |
| `InvalidNumber` | 422 | Enter your phone number with its country code. | |
| `NotMobile` | 422 | Enter a mobile number. | |
| `CountryNotAllowed` | 422 | We can't send codes to numbers in that country. | `country` |
| `TooManySends` | 429 | Too many codes requested. Try again in 42 seconds. | `retry_after` |
| `CountryPaused` | 503 | We can't send codes to that country right now. Try again in 45 minutes. | `country`, `retry_after` |
| `SendFailed` | 503 | We couldn't send the code. Try again in a minute. | |
| `CheckFailed` ✓ (step 2) | 503 | We couldn't check the code. Try again in a minute. | |
| `InvalidCode` | 422 | That code isn't right. Try again. | |
| `ExpiredCode` | 422 | That code has expired. Request a new one. | |
| `TooManyAttempts` | 429 | Too many wrong tries. Request a new code. | |
| `InTransaction` | 500 | Sign-in by phone isn't set up right yet. | |
| `Config` | 500 | Sign-in by phone isn't set up right yet. | `setting` |

`PhoneAuthError` adds `error.is_invalid_code()` and the rest to `laravel::Error` and `Error`, and
`Error::from_laravel(&error)` gets the variant back.

## Events ✓

Each is dispatched after the change, and a listener's error is reported, not returned: a failing
listener never fails a sign-in. `Debug` masks the number. With the `testing` feature, each has a
`fake(..)` to test a listener with.

| Event | Fields |
| --- | --- |
| `CodeSent` | `phone`, `driver`, `ip`, `device` |
| `SendRefused` | `phone` (none for `InvalidNumber`), `error`, `ip`, `device` |
| `CodeVerified` | `phone` |
| `VerificationFailed` | `phone`, `error` |
| `CountryPaused` ✓ (step 5) | `country`, `sent`, `baseline` |
| `CountryResumed` ✓ (step 5) | `country` |

## Drivers

| `PHONE_AUTH_DRIVER` | Feature | Codes | Step |
| --- | --- | --- | --- |
| `log` | `log` (default) | ours, written to the log at `info` with the number masked; refused in production | ✓ |
| `twilio-verify` | `twilio-verify` | Twilio's: `TWILIO_VERIFY_SERVICE_SID`, and `TWILIO_ACCOUNT_SID` with `TWILIO_AUTH_TOKEN` or `TWILIO_API_KEY` with `TWILIO_API_SECRET`; Fraud Guard is Twilio's | ✓ |
| `sms` | `sms` | ours, through `laravel::sms` (Telnyx), sent now, not queued: `PHONE_AUTH_SMS_MESSAGE` (`{code}`, `{minutes}`; a last line `@domain #{code}` for autofill), `PHONE_AUTH_SMS_SENDER`; refuses the `log` sender and a Telnyx sender without its key or number in production | ✓ |
| `aws-notify` | `aws-notify` | ours, through AWS End User Messaging Notify with laravel-aws (needs its new service feature first); template and configuration settings to confirm | after the first release |

Every driver keeps the number and code out of the log and out of error messages (provider errors
are logged by status and error code only), and the HTTP calls carry the number in the body, never
the URL.

## The breaker and conversion ✓ (step 5)

```rust,ignore
// PHONE_AUTH_BREAKER_MULTIPLE=5  PHONE_AUTH_BREAKER_MINIMUM=20
let rates = PhoneAuth::conversion().since(7.days()).await?;      // Vec<Conversion { country, sent, verified }>
```

Sends and verifications are counted per country and hour (`phone_auth_stats`, its own migration).
When a country's sends this hour pass `PHONE_AUTH_BREAKER_MULTIPLE` times its hourly average over
the last 7 days, and at least `PHONE_AUTH_BREAKER_MINIMUM`, sending there pauses for the rest of the
hour (`CountryPaused`, an event for the app's Sentry alert). `phone-auth:conversion` prints sent
against verified per country: pumping shows as sends without verifications.

Built as: the average is of verified codes, not sends (the security review found an attacker
could ratchet an average of sends by staying under the most), counts from the country's first
hour in the window and leaves paused hours out; while a country is paused, numbers that verified
in the last `PHONE_AUTH_BREAKER_REMEMBER_DAYS` still get codes (`phone_auth_numbers`, a keyed
hash each), so a deliberate trip keeps only new numbers out; the count and the check are one
gated `UPDATE`; `CountryResumed { country }` goes with
the first send after a paused hour; a send the driver couldn't make is given back.

## Testing ✓

```rust,ignore
let sms = laravel_phone_auth::testing::fake();
// ...a request that sends a code
let code = sms.code_for("+447700900123");                        // the newest, or a panic naming the number
sms.assert_sent_to("+447700900123");
sms.assert_not_sent_to("+15555550123");
sms.assert_nothing_sent();
sms.sent();                                                      // every number, in order
```

Under the fake, codes are ours whatever the driver, the limits, checks and events are real, and
nothing reaches a provider. It panics in production. Built in step 7: `sms.fail_sends()`, and, with
the `testing` feature, `testing::verified(phone)`, a `VerifiedPhone` for unit tests.

## Tokens: the `sanctum` feature ✓ (step 6)

The owner chose laravel-sanctum, pinned at `=0.4.1`, on 2026-12-21. Without the feature, `verify`
stops at `VerifiedPhone` and the app issues whatever token it likes; that stays the default. With
`features = ["sanctum"]`:

```rust,ignore
let verified = PhoneAuth::verify(&input.phone, &input.code).await?;
let user = User::for_phone(&verified).await?;                         // the app's: find or create
let token = verified
    .create_token(&user, &input.device_id)                            // the token's name is the device ID
    .expires_in(180.days())                                            // default: no expiry, as Sanctum's
    .abilities(["*"])
    .await?;
Json(json!({ "token": token.plain_text_token }))
```

- `create_token<U: HasApiTokens>(&self, user: &U, device: &str) -> PendingDeviceToken`, in
  `src/integrations/sanctum.rs`, the feature's only file. It deletes the user's tokens named
  `device`, then creates one: one token per device, and signing in again on a device revokes its
  last token, not the others. Taking `&VerifiedPhone` means a token is never issued for a number
  that was only typed in.
- Two sign-ins at once on one device could each leave a token, so the delete and create run under a
  lock in the cache store, one per user (`phone-auth:token:{morph}:{key}`, as the device ID is the
  client's), shared by every server as the limits are. No app migration. Inside the app's own
  transaction the lock is released before the commit, so it's documented as outside one.
- Laravel-sanctum needs `i64` user keys (`HasApiTokens: Model<Key = i64>`); its PR #6 would add
  `type Token` to `impl HasApiTokens`, a breaking change to watch at each upgrade.
- Sign-out, device lists, idle expiry and throttled `last_used_at` stay the app's, as the token
  evaluation describes.
