//! The provider: its boot checks, the JSON a refusal answers with, and `phone-auth:prune`.

mod common;

use common::{APP_KEY, JORDAN, TAYLOR, application, cluster, cluster_with};
use laravel::db::{self, col};
use laravel::testing::prelude::*;
use laravel::time::Timestamp;
use laravel_phone_auth::{PhoneAuth, PhoneAuthServiceProvider, testing};
use serde_json::json;

/// Whether an application with `envs` boots, and the error that stops it.
async fn boot(envs: &[(&str, &str)]) -> Result<(), String> {
    Application::configure()
        .for_testing(env!("CARGO_MANIFEST_DIR"))
        .with_env("APP_KEY", APP_KEY)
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
async fn boot_names_the_setting_to_fix() {
    assert_eq!(boot(&[]).await, Ok(()));
    let refused = async |envs: &[(&str, &str)], expected: &str| {
        let error = boot(envs).await.expect_err("boot refuses it");
        assert!(error.contains(expected), "{error}");
    };
    refused(
        &[("PHONE_AUTH_MAX_ATTEMPTS", "0")],
        "PHONE_AUTH_MAX_ATTEMPTS is 0: give a number of tries from 1 to 10",
    )
    .await;
    refused(
        &[("PHONE_AUTH_BREAKER_MULTIPLE", "1")],
        "PHONE_AUTH_BREAKER_MULTIPLE is 1: give a number of times the average from 2 to 100",
    )
    .await;
    refused(
        &[("PHONE_AUTH_BREAKER_REMEMBER_DAYS", "0")],
        "PHONE_AUTH_BREAKER_REMEMBER_DAYS is 0: give a number of days from 1 to 3650",
    )
    .await;
    refused(
        &[("PHONE_AUTH_DRIVER", "pigeon")],
        "PHONE_AUTH_DRIVER is \"pigeon\": give one of [\"log\", \"twilio-verify\", \"sms\"]",
    )
    .await;
    refused(
        &[("PHONE_AUTH_DRIVER", "aws-notify")],
        "PHONE_AUTH_DRIVER is \"aws-notify\", which comes after laravel-phone-auth's first release",
    )
    .await;
    if !cfg!(feature = "sms") {
        refused(
            &[("PHONE_AUTH_DRIVER", "sms")],
            "PHONE_AUTH_DRIVER is \"sms\", which this build doesn't have: turn on laravel-phone-auth's \"sms\" feature",
        )
        .await;
    }
    refused(
        &[("PHONE_AUTH_COUNTRIES", "GB,UK")],
        "\"UK\", which isn't a country",
    )
    .await;
    let production = [("APP_ENV", "production"), ("CACHE_STORE", "database")];
    refused(
        &production,
        "PHONE_AUTH_DRIVER is \"log\", which writes codes to the log, in production",
    )
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_json_client_gets_the_plain_message_the_code_and_the_wait() {
    let cluster = cluster(1).await;
    let app = cluster.app();
    let sms = app.scope(async || testing::fake()).await;

    let sent = app
        .post("/api/auth/code")
        .json(json!({ "phone": TAYLOR }))
        .await;
    sent.assert_status(202)
        .assert_json(json!({ "resend_after": 60, "expires_in": 600 }));
    app.post("/api/auth/code")
        .json(json!({ "phone": TAYLOR }))
        .await
        .assert_status(429)
        .assert_header("retry-after", "60")
        .assert_json(json!({
            "message": "Too many codes requested. Try again in 60 seconds.",
            "error": "too_many_sends",
            "retry_after": 60,
        }));
    app.post("/api/auth/code")
        .json(json!({ "phone": "07700 900123" }))
        .await
        .assert_status(422)
        .assert_json(json!({
            "message": "Enter your phone number with its country code.",
            "error": "invalid_number",
        }));
    app.post("/api/auth/token")
        .json(json!({ "phone": TAYLOR, "code": "12345x" }))
        .await
        .assert_status(422)
        .assert_json(
            json!({ "message": "That code isn't right. Try again.", "error": "invalid_code" }),
        );
    app.post("/api/auth/token")
        .json(json!({ "phone": TAYLOR, "code": sms.code_for(TAYLOR) }))
        .await
        .assert_ok()
        .assert_json(json!({ "phone": TAYLOR }));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn prune_deletes_the_expired_codes_with_their_numbers() {
    let cluster = cluster(1).await;
    cluster.travel_to("2026-12-21T09:00:00Z");
    cluster
        .on(0, async || {
            testing::fake();
            PhoneAuth::send_code(TAYLOR).await.unwrap();
        })
        .await;
    cluster.travel_to("2026-12-21T09:15:00Z");
    cluster
        .on(0, async || {
            PhoneAuth::send_code("+447700900456").await.unwrap()
        })
        .await;
    cluster
        .app()
        .command("phone-auth:prune")
        .await
        .assert_successful();
    let left: Vec<String> = cluster
        .on(0, async || {
            db::table("phone_auth_codes")
                .filter(col("id").gt(0))
                .pluck("phone")
                .await
                .unwrap()
        })
        .await;
    assert_eq!(left, ["+447700900456"]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn prune_forgets_the_numbers_not_verified_for_the_remembered_days() {
    let cluster = cluster_with(1, |url, _| {
        application(url).with_env("PHONE_AUTH_BREAKER_REMEMBER_DAYS", "30")
    })
    .await;
    for (at, phone) in [
        ("2026-11-20T09:00:00Z", JORDAN),
        ("2026-11-22T09:00:00Z", TAYLOR),
    ] {
        cluster.travel_to(at);
        cluster
            .on(0, async || {
                let sms = testing::fake();
                PhoneAuth::send_code(phone).await.unwrap();
                PhoneAuth::verify(phone, sms.code_for(phone)).await.unwrap();
            })
            .await;
    }
    cluster.travel_to("2026-12-21T09:00:00Z");
    cluster
        .app()
        .command("phone-auth:prune")
        .await
        .assert_successful()
        .assert_error_output_contains("Forgot 1 number not verified in 30 days.");
    let left: Vec<Timestamp> = cluster
        .on(0, async || {
            db::table("phone_auth_numbers")
                .pluck("verified_at")
                .await
                .unwrap()
        })
        .await;
    assert_eq!(left, ["2026-11-22T09:00:00Z".parse::<Timestamp>().unwrap()]);
}
