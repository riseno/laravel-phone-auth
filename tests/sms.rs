//! The `sms` driver: our own codes in the app's text, through `laravel::sms` (faked, or a faked
//! Telnyx), its settings at boot, and what it logs when the provider fails.

#![cfg(feature = "sms")]

mod common;

use common::{APP_KEY, JORDAN, Logs, TAYLOR, application, cluster_with, refusal};
use laravel::event;
use laravel::foundation::ApplicationBuilder;
use laravel::http::client::{self, FakeHandler};
use laravel::sms;
use laravel::testing::prelude::*;
use laravel_phone_auth::{
    CodeSent, Error, PhoneAuth, PhoneAuthServiceProvider, SendRefused, testing,
};
use serde_json::json;

/// A text with the code, its lifetime, and the domain-bound last line browsers fill codes from.
const MESSAGE: &str =
    "{code} is your Housebell code. It expires in {minutes} minutes.\n\n@housebell.app #{code}";

/// An instance on `url` that texts through `laravel::sms`.
fn texting(url: &str) -> ApplicationBuilder {
    application(url).with_envs([
        ("PHONE_AUTH_DRIVER", "sms"),
        ("PHONE_AUTH_SMS_MESSAGE", MESSAGE),
    ])
}

/// The same, through Telnyx.
fn telnyx(url: &str) -> ApplicationBuilder {
    texting(url).with_envs([
        ("SMS_SENDER", "telnyx"),
        ("TELNYX_KEY", "telnyx-key"),
        ("SMS_FROM", "+15555550150"),
    ])
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_code_goes_out_in_the_apps_text_and_passes() {
    let cluster = cluster_with(1, |url, _| texting(url)).await;
    cluster
        .on(0, async || {
            let texts = sms::fake();
            let events = event::fake();
            let sent = PhoneAuth::send_code(TAYLOR).await.unwrap();
            assert_eq!(sent.expires_in, 600);
            events.assert_dispatched_where::<CodeSent>(|sent| sent.driver == "sms");

            let text = texts.sent()[0].clone();
            assert_eq!(text.to(), TAYLOR);
            let code = &text.text()[..6];
            assert!(code.bytes().all(|byte| byte.is_ascii_digit()));
            assert_eq!(
                text.text(),
                format!("{code} is your Housebell code. It expires in 10 minutes.\n\n@housebell.app #{code}")
            );
            PhoneAuth::verify(TAYLOR, code).await.unwrap();
        })
        .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn it_texts_through_the_sender_it_names() {
    let cluster = cluster_with(1, |url, _| {
        texting(url).with_envs([
            ("PHONE_AUTH_SMS_SENDER", "telnyx"),
            ("TELNYX_KEY", "telnyx-key"),
            ("SMS_FROM", "+15555550150"),
        ])
    })
    .await;
    cluster
        .on(0, async || {
            let http =
                client::fake().with("api.telnyx.com/*", json!({ "data": { "id": "40317f8e" } }));
            PhoneAuth::send_code(JORDAN).await.unwrap();
            http.assert_sent(|request| {
                request.url() == "https://api.telnyx.com/v2/messages"
                    && request.has_header("authorization", "Bearer telnyx-key")
                    && request.data()["to"] == JORDAN
            });
        })
        .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_provider_failure_is_send_failed_and_logs_no_number_or_code() {
    let cluster = cluster_with(1, |url, _| telnyx(url)).await;
    let refused = client::response().status(422).json(json!({
        "errors": [{ "code": "40310", "title": "Invalid 'to' address", "detail": format!("{TAYLOR} can't get texts") }],
    }));
    let cases: [FakeHandler; 3] = [refused.into(), 503.into(), client::failed_connection()];
    let logs = Logs::capture();
    let codes = cluster
        .on(0, async || {
            let events = event::fake();
            let mut codes = Vec::new();
            for (i, answer) in cases.into_iter().enumerate() {
                let phone = format!("+4477009002{i:02}");
                let http = client::fake().with("api.telnyx.com/*", answer);
                assert_eq!(
                    refusal(PhoneAuth::send_code(&phone).await),
                    Error::SendFailed
                );
                let sent = http.sent();
                let text = sent[0].data()["text"].as_str().unwrap().to_owned();
                codes.push(text[..6].to_owned());
            }
            events.assert_dispatched_times::<SendRefused>(3);
            events.assert_not_dispatched::<CodeSent>();
            codes
        })
        .await;
    let logs = logs.text();
    assert!(
        logs.contains("The SMS provider refused the code's text"),
        "{logs}"
    );
    assert!(logs.contains("40310"), "{logs}");
    assert!(logs.contains("The SMS provider didn't answer"), "{logs}");
    assert!(!logs.contains("7700900"), "no number in the log: {logs}");
    for code in codes {
        assert!(!logs.contains(&code), "{code} in the log: {logs}");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn under_the_fake_nothing_is_texted() {
    let cluster = cluster_with(1, |url, _| telnyx(url)).await;
    cluster
        .on(0, async || {
            let http = client::fake().prevent_stray_requests();
            let texts = sms::fake();
            let fake = testing::fake();
            PhoneAuth::send_code(TAYLOR).await.unwrap();
            PhoneAuth::verify(TAYLOR, &fake.code_for(TAYLOR))
                .await
                .unwrap();
            texts.assert_nothing_sent();
            http.assert_nothing_sent();
        })
        .await;
}

/// Whether an application with the `sms` driver and `envs` boots, and the error that stops it.
async fn boot(envs: &[(&str, &str)]) -> Result<(), String> {
    Application::configure()
        .for_testing(env!("CARGO_MANIFEST_DIR"))
        .with_envs([
            ("APP_KEY", APP_KEY),
            ("CACHE_STORE", "database"),
            ("PHONE_AUTH_COUNTRIES", "GB"),
            ("PHONE_AUTH_DRIVER", "sms"),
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
async fn boot_needs_the_code_in_the_message_and_a_sender_that_can_text() {
    let refused = async |envs: &[(&str, &str)], expected: &str| {
        let error = boot(envs).await.expect_err("boot refuses it");
        assert!(error.contains(expected), "{error}");
    };
    assert_eq!(
        boot(&[]).await,
        Ok(()),
        "the log sender, outside production"
    );
    refused(
        &[("PHONE_AUTH_SMS_MESSAGE", "Your sign-in code is ready.")],
        "PHONE_AUTH_SMS_MESSAGE has no {code}",
    )
    .await;
    refused(
        &[("PHONE_AUTH_SMS_SENDER", "pigeon")],
        "PHONE_AUTH_SMS_SENDER is \"pigeon\", which isn't a sender: give one of [\"log\", \"telnyx\"]",
    )
    .await;

    let production = ("APP_ENV", "production");
    refused(
        &[production],
        "SMS_SENDER is \"log\", which writes codes to the log, in production",
    )
    .await;
    refused(
        &[
            production,
            ("SMS_SENDER", "telnyx"),
            ("PHONE_AUTH_SMS_SENDER", "log"),
        ],
        "PHONE_AUTH_SMS_SENDER is \"log\"",
    )
    .await;
    refused(
        &[production, ("SMS_SENDER", "telnyx")],
        "TELNYX_KEY isn't set for the \"telnyx\" sender",
    )
    .await;
    refused(
        &[
            production,
            ("SMS_SENDER", "telnyx"),
            ("TELNYX_KEY", "telnyx-key"),
        ],
        "SMS_FROM isn't set, and the \"telnyx\" sender has no messaging profile",
    )
    .await;
    let telnyx = [
        production,
        ("SMS_SENDER", "telnyx"),
        ("TELNYX_KEY", "telnyx-key"),
    ];
    assert_eq!(
        boot(&[telnyx.as_slice(), &[("SMS_FROM", "+15555550150")]].concat()).await,
        Ok(())
    );
    assert_eq!(
        boot(
            &[
                telnyx.as_slice(),
                &[("TELNYX_MESSAGING_PROFILE_ID", "40017f8e")]
            ]
            .concat()
        )
        .await,
        Ok(())
    );
}
