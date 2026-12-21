//! The `twilio-verify` driver against a faked Twilio: what it sends, how Twilio's answers become
//! the package's refusals, its settings at boot, and the production checks it makes possible.

#![cfg(feature = "twilio-verify")]

mod common;

use std::sync::{Arc, Mutex};

use common::{APP_KEY, JORDAN, TAYLOR, application, cluster_with, refusal};
use laravel::db;
use laravel::event;
use laravel::foundation::ApplicationBuilder;
use laravel::http::client::{self, FakeHandler};
use laravel::testing::prelude::*;
use laravel_phone_auth::{
    CodeSent, Error, PhoneAuth, PhoneAuthServiceProvider, SendRefused, testing,
};
use serde_json::json;

const VERIFICATIONS: &str = "https://verify.twilio.com/v2/Services/VAtest/Verifications";
const CHECK: &str = "https://verify.twilio.com/v2/Services/VAtest/VerificationCheck";
/// A number phones can have, which production sends to.
const REAL: &str = "+447400123456";

const TWILIO: [(&str, &str); 4] = [
    ("PHONE_AUTH_DRIVER", "twilio-verify"),
    ("TWILIO_VERIFY_SERVICE_SID", "VAtest"),
    ("TWILIO_ACCOUNT_SID", "ACtest"),
    ("TWILIO_AUTH_TOKEN", "auth-token"),
];

/// An instance on `url` that sends through Twilio.
fn twilio(url: &str) -> ApplicationBuilder {
    application(url).with_envs(TWILIO)
}

/// The same, in production.
fn production(url: &str) -> ApplicationBuilder {
    twilio(url).with_envs([("APP_ENV", "production"), ("PHONE_AUTH_COUNTRIES", "GB")])
}

/// Twilio's error body for `code`, whose message holds the number as Twilio's can.
fn twilio_error(status: u16, code: u32) -> client::FakeResponse {
    client::response().status(status).json(json!({
        "code": code,
        "message": format!("Twilio's message about {TAYLOR}"),
        "more_info": format!("https://www.twilio.com/docs/errors/{code}"),
        "status": status,
    }))
}

/// Everything logged on this thread, at any level, until the guard drops.
fn capture_logs() -> (tracing::subscriber::DefaultGuard, Arc<Mutex<Vec<u8>>>) {
    struct Log(Arc<Mutex<Vec<u8>>>);
    impl std::io::Write for Log {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            self.0.lock().unwrap().extend_from_slice(bytes);
            Ok(bytes.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    let logs = Arc::new(Mutex::new(Vec::new()));
    let writer = logs.clone();
    let subscriber = tracing_subscriber::fmt()
        .with_max_level(tracing::Level::TRACE)
        .with_ansi(false)
        .with_writer(move || Log(writer.clone()))
        .finish();
    (tracing::subscriber::set_default(subscriber), logs)
}

/// A check's answer with `status`.
fn checked(status: &str) -> serde_json::Value {
    json!({ "status": status, "valid": status == "approved" })
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn twilio_texts_and_checks_the_code_and_none_is_kept() {
    let cluster = cluster_with(1, |url, _| twilio(url)).await;
    cluster
        .on(0, async || {
            let http = client::fake()
                .with(
                    "/Verifications",
                    client::response()
                        .status(201)
                        .json(json!({ "status": "pending" })),
                )
                .with("/VerificationCheck", checked("approved"))
                .prevent_stray_requests();
            let events = event::fake();

            let sent = PhoneAuth::send_code(TAYLOR).await.unwrap();
            assert_eq!((sent.resend_after, sent.expires_in), (60, 600));
            events.assert_dispatched_where::<CodeSent>(|sent| sent.driver == "twilio-verify");
            let verified = PhoneAuth::verify(TAYLOR, "123 456").await.unwrap();
            assert_eq!(verified.phone.e164(), TAYLOR);

            http.assert_sent(|request| {
                request.url() == VERIFICATIONS
                    && request.has_header("authorization", "Basic QUN0ZXN0OmF1dGgtdG9rZW4=")
                    && request.data() == json!({ "To": TAYLOR, "Channel": "sms" })
            });
            http.assert_sent(|request| {
                request.url() == CHECK
                    && request.data() == json!({ "To": TAYLOR, "Code": "123456" })
            });
            assert!(
                !db::table("phone_auth_codes").exists().await.unwrap(),
                "Twilio keeps the code"
            );
        })
        .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_api_key_is_used_over_the_accounts_token() {
    let cluster = cluster_with(1, |url, _| {
        twilio(url).with_envs([
            ("TWILIO_API_KEY", "SKtest"),
            ("TWILIO_API_SECRET", "key-secret"),
        ])
    })
    .await;
    cluster
        .on(0, async || {
            let http = client::fake().with("/Verifications", 201);
            PhoneAuth::send_code(TAYLOR).await.unwrap();
            http.assert_sent(|request| {
                request.has_header("authorization", "Basic U0t0ZXN0OmtleS1zZWNyZXQ=")
            });
        })
        .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn twilios_refusals_to_send_become_the_packages() {
    let cluster = cluster_with(1, |url, _| twilio(url)).await;
    let gb = || "GB".to_owned();
    let cases: [(FakeHandler, Error); 7] = [
        (twilio_error(400, 60200).into(), Error::InvalidNumber),
        (twilio_error(400, 60205).into(), Error::NotMobile),
        (
            twilio_error(403, 60605).into(),
            Error::CountryNotAllowed { country: gb() },
        ),
        (
            twilio_error(429, 60203).into(),
            Error::TooManySends { retry_after: 600 },
        ),
        (
            twilio_error(429, 60212).into(),
            Error::TooManySends { retry_after: 1 },
        ),
        (twilio_error(403, 60410).into(), Error::SendFailed),
        (client::failed_connection(), Error::SendFailed),
    ];
    let (guard, logs) = capture_logs();
    cluster
        .on(0, async || {
            let events = event::fake();
            for (i, (answer, expected)) in cases.into_iter().enumerate() {
                // A number each, as each send counts against the number's limits.
                let phone = format!("+4477009001{i:02}");
                let _http = client::fake().with("/Verifications", answer);
                assert_eq!(
                    refusal(PhoneAuth::send_code(&phone).await),
                    expected,
                    "{phone}"
                );
                events.assert_dispatched_where::<SendRefused>(|refused| {
                    refused.error == expected
                        && refused
                            .phone
                            .as_ref()
                            .is_some_and(|refused| refused.e164() == phone)
                });
            }
            events.assert_not_dispatched::<CodeSent>();
        })
        .await;
    drop(guard);
    let logs = String::from_utf8(logs.lock().unwrap().clone()).unwrap();
    assert!(logs.contains("Twilio Verify refused the send"), "{logs}");
    assert!(
        logs.contains("Twilio Verify didn't answer the Verifications"),
        "{logs}"
    );
    assert!(!logs.contains("7700900"), "no number in the log: {logs}");
    assert!(!logs.contains("Twilio's message"), "{logs}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn twilios_answers_to_a_check_become_the_packages() {
    let cluster = cluster_with(1, |url, _| twilio(url)).await;
    let cases: [(FakeHandler, Error); 7] = [
        (checked("pending").into(), Error::InvalidCode),
        (
            checked("max_attempts_reached").into(),
            Error::TooManyAttempts,
        ),
        (checked("canceled").into(), Error::ExpiredCode),
        (twilio_error(404, 20404).into(), Error::ExpiredCode),
        (twilio_error(429, 60202).into(), Error::TooManyAttempts),
        (twilio_error(500, 20500).into(), Error::CheckFailed),
        (client::failed_connection(), Error::CheckFailed),
    ];
    let (guard, logs) = capture_logs();
    cluster
        .on(0, async || {
            for (answer, expected) in cases {
                let _http = client::fake().with("/VerificationCheck", answer);
                assert_eq!(refusal(PhoneAuth::verify(TAYLOR, "123456").await), expected);
            }
        })
        .await;
    drop(guard);
    let logs = String::from_utf8(logs.lock().unwrap().clone()).unwrap();
    assert!(logs.contains("Twilio Verify refused the check"), "{logs}");
    for secret in ["7700900", "123456", "Twilio's message"] {
        assert!(!logs.contains(secret), "{secret:?} in the log: {logs}");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_number_checks_and_limits_come_before_twilio() {
    let cluster = cluster_with(1, |url, _| twilio(url)).await;
    cluster
        .on(0, async || {
            let http = client::fake().with("/Verifications", 201);
            assert_eq!(
                refusal(PhoneAuth::send_code("+44 20 7946 0000").await),
                Error::NotMobile
            );
            PhoneAuth::send_code(TAYLOR).await.unwrap();
            assert_eq!(
                refusal(PhoneAuth::send_code(TAYLOR).await),
                Error::TooManySends { retry_after: 60 }
            );
            http.assert_sent_count(1);
        })
        .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn under_the_fake_nothing_reaches_twilio() {
    let cluster = cluster_with(1, |url, _| twilio(url)).await;
    cluster
        .on(0, async || {
            let http = client::fake().prevent_stray_requests();
            let sms = testing::fake();
            PhoneAuth::send_code(JORDAN).await.unwrap();
            PhoneAuth::verify(JORDAN, &sms.code_for(JORDAN))
                .await
                .unwrap();
            http.assert_nothing_sent();
        })
        .await;
}

/// Whether an application with `envs` boots, and the error that stops it.
async fn boot(envs: &[(&str, &str)]) -> Result<(), String> {
    Application::configure()
        .for_testing(env!("CARGO_MANIFEST_DIR"))
        .with_envs([
            ("APP_KEY", APP_KEY),
            ("APP_ENV", "production"),
            ("CACHE_STORE", "database"),
            ("PHONE_AUTH_COUNTRIES", "GB"),
            ("PHONE_AUTH_DRIVER", "twilio-verify"),
        ])
        .with_envs(envs.iter().copied())
        .with_providers(|providers| {
            providers.add(PhoneAuthServiceProvider);
        })
        .create()
        .boot()
        .await
        .map(|_| ())
        .map_err(|error| error.to_string())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn production_boots_only_with_a_service_and_credentials() {
    let refused = async |envs: &[(&str, &str)], expected: &str| {
        let error = boot(envs).await.expect_err("boot refuses it");
        assert!(error.contains(expected), "{error}");
    };
    refused(&[], "TWILIO_VERIFY_SERVICE_SID isn't set").await;
    refused(
        &[
            ("TWILIO_VERIFY_SERVICE_SID", "VAtest"),
            ("TWILIO_ACCOUNT_SID", "ACtest"),
        ],
        "TWILIO_AUTH_TOKEN or TWILIO_API_SECRET isn't set",
    )
    .await;
    refused(
        &[
            ("TWILIO_VERIFY_SERVICE_SID", "VAtest"),
            ("TWILIO_API_KEY", "SKtest"),
        ],
        "TWILIO_AUTH_TOKEN or TWILIO_API_SECRET isn't set",
    )
    .await;
    assert_eq!(boot(&TWILIO).await, Ok(()));
    assert_eq!(
        boot(&[
            ("TWILIO_VERIFY_SERVICE_SID", "VAtest"),
            ("TWILIO_API_KEY", "SKtest"),
            ("TWILIO_API_SECRET", "key-secret"),
        ])
        .await,
        Ok(())
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn production_refuses_fictional_numbers_before_twilio() {
    let cluster = cluster_with(1, |url, _| production(url)).await;
    cluster
        .on(0, async || {
            let http = client::fake()
                .with("/Verifications", 201)
                .with("/VerificationCheck", checked("approved"));
            assert_eq!(
                refusal(PhoneAuth::send_code(TAYLOR).await),
                Error::InvalidNumber
            );
            assert_eq!(
                refusal(PhoneAuth::send_code("+1 201 555 0123").await),
                Error::InvalidNumber
            );
            assert_eq!(
                refusal(PhoneAuth::verify(TAYLOR, "123456").await),
                Error::InvalidNumber
            );
            http.assert_nothing_sent();

            PhoneAuth::send_code(REAL).await.unwrap();
            PhoneAuth::verify(REAL, "123456").await.unwrap();
            http.assert_sent_count(2);
        })
        .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[should_panic(expected = "refuses to run where APP_ENV is production")]
async fn the_fake_refuses_to_run_in_production() {
    let cluster = cluster_with(1, |url, _| production(url)).await;
    cluster.on(0, async || drop(testing::fake())).await;
}
