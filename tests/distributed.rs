//! Ten servers on one database and one cache store, as production runs them, all at once: a code
//! passes on one server once, its tries are counted across all ten, and the send limits hold
//! between them, under the fake and through each driver.

mod common;

use common::{Cluster, TAYLOR, application, cluster_with};
use laravel_phone_auth::testing::PhoneAuthFake;
use laravel_phone_auth::{Error, PhoneAuth, testing};

/// Ten servers, each with one connection, so this file's tests at once stay within PostgreSQL's
/// 100, and each with the fake on.
async fn servers() -> (Cluster, Vec<PhoneAuthFake>) {
    let cluster = cluster_with(10, |url, _| {
        application(url).with_env("DB_MAX_CONNECTIONS", "1")
    })
    .await;
    let mut fakes = Vec::new();
    for i in 0..10 {
        fakes.push(cluster.on(i, async || testing::fake()).await);
    }
    (cluster, fakes)
}

/// The refusals of `results`, one for each that failed.
fn refusals<T>(results: Vec<laravel::Result<T>>) -> (usize, Vec<Error>) {
    let mut passed = 0;
    let mut refused = Vec::new();
    for result in results {
        match result {
            Ok(_) => passed += 1,
            Err(error) => refused.push(common::error(&error)),
        }
    }
    (passed, refused)
}

/// Assert that one of `results` passed, and that each of the others heard what a used code gets,
/// never that the right code is wrong or out of tries, however many lost the race.
fn assert_passed_once<T>(results: Vec<laravel::Result<T>>) {
    let (passed, refused) = refusals(results);
    assert_eq!(passed, 1, "{refused:?}");
    assert!(
        refused.iter().all(|error| *error == Error::ExpiredCode),
        "{refused:?}"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_code_passes_once_across_ten_servers() {
    let (cluster, fakes) = servers().await;
    cluster
        .on(3, async || PhoneAuth::send_code(TAYLOR).await.unwrap())
        .await;
    let code = fakes[3].code_for(TAYLOR);

    let results = cluster
        .race(10, |_| {
            let code = code.clone();
            Box::pin(async move { PhoneAuth::verify(TAYLOR, &code).await })
        })
        .await;
    assert_passed_once(results);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn ten_servers_share_a_codes_tries() {
    let (cluster, fakes) = servers().await;
    cluster
        .on(0, async || PhoneAuth::send_code(TAYLOR).await.unwrap())
        .await;
    let code = fakes[0].code_for(TAYLOR);
    let wrong = if code == "000000" { "111111" } else { "000000" };

    let results = cluster
        .race(20, |_| {
            Box::pin(async move { PhoneAuth::verify(TAYLOR, wrong).await })
        })
        .await;
    let (passed, refused) = refusals(results);
    assert_eq!(passed, 0);
    let wrong_tries = refused
        .iter()
        .filter(|error| **error == Error::InvalidCode)
        .count();
    assert_eq!(wrong_tries, 5, "{refused:?}");
    assert!(
        refused
            .iter()
            .all(|error| matches!(error, Error::InvalidCode | Error::TooManyAttempts))
    );
    let after = cluster.on(7, async || PhoneAuth::verify(TAYLOR, &code).await);
    assert_eq!(common::refusal(after.await), Error::TooManyAttempts);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn ten_servers_send_a_number_one_code() {
    let (cluster, fakes) = servers().await;
    let results = cluster
        .race(10, |_| {
            Box::pin(async { PhoneAuth::send_code(TAYLOR).await })
        })
        .await;
    let (passed, refused) = refusals(results);
    assert_eq!(passed, 1, "{refused:?}");
    assert!(
        refused
            .iter()
            .all(|error| matches!(error, Error::TooManySends { .. })),
        "{refused:?}"
    );
    let sent: usize = fakes.iter().map(|fake| fake.sent().len()).sum();
    assert_eq!(sent, 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn ten_servers_hold_an_ip_address_to_ten_codes_an_hour() {
    let (cluster, fakes) = servers().await;
    let results = cluster
        .race(25, |i| {
            Box::pin(async move {
                PhoneAuth::send_code(format!("+447700900{:03}", 300 + i))
                    .ip("203.0.113.7".parse().unwrap())
                    .await
            })
        })
        .await;
    let (passed, refused) = refusals(results);
    assert_eq!(passed, 10, "{refused:?}");
    let sent: usize = fakes.iter().map(|fake| fake.sent().len()).sum();
    assert_eq!(sent, 10);
}

/// Ten servers with `envs`, each with one connection, and no fake.
#[cfg(any(feature = "log", feature = "sms", feature = "twilio-verify"))]
async fn servers_with(envs: &'static [(&'static str, &'static str)]) -> Cluster {
    cluster_with(10, |url, _| {
        application(url)
            .with_env("DB_MAX_CONNECTIONS", "1")
            .with_envs(envs.iter().copied())
    })
    .await
}

#[cfg(feature = "log")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn through_the_log_driver_a_code_from_one_server_passes_once_on_ten() {
    let cluster = servers_with(&[]).await;
    let logs = common::Logs::capture();
    cluster
        .on(3, async || PhoneAuth::send_code(TAYLOR).await.unwrap())
        .await;
    let logged = logs.text();
    let code = logged
        .split("Sign-in code ")
        .nth(1)
        .map(|rest| rest[..6].to_owned())
        .expect("the log driver's line");

    let results = cluster
        .race(10, |_| {
            let code = code.clone();
            Box::pin(async move { PhoneAuth::verify(TAYLOR, &code).await })
        })
        .await;
    assert_passed_once(results);
}

#[cfg(feature = "sms")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn through_the_sms_driver_ten_servers_text_a_number_once_and_its_code_passes_once() {
    let cluster = servers_with(&[("PHONE_AUTH_DRIVER", "sms")]).await;
    let mut texts = Vec::new();
    for i in 0..10 {
        texts.push(cluster.on(i, async || laravel::sms::fake()).await);
    }
    let results = cluster
        .race(10, |_| {
            Box::pin(async { PhoneAuth::send_code(TAYLOR).await })
        })
        .await;
    let (passed, refused) = refusals(results);
    assert_eq!(passed, 1, "{refused:?}");
    let sent: Vec<_> = texts.iter().flat_map(|texts| texts.sent()).collect();
    assert_eq!(sent.len(), 1);
    let code: String = sent[0]
        .text()
        .chars()
        .filter(char::is_ascii_digit)
        .take(6)
        .collect();

    let results = cluster
        .race(10, |_| {
            let code = code.clone();
            Box::pin(async move { PhoneAuth::verify(TAYLOR, &code).await })
        })
        .await;
    assert_passed_once(results);
}

#[cfg(feature = "twilio-verify")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn through_twilio_verify_ten_servers_ask_twilio_once_for_a_number() {
    use laravel::http::client;

    let cluster = servers_with(&[
        ("PHONE_AUTH_DRIVER", "twilio-verify"),
        ("TWILIO_VERIFY_SERVICE_SID", "VAtest"),
        ("TWILIO_ACCOUNT_SID", "ACtest"),
        ("TWILIO_AUTH_TOKEN", "auth-token"),
    ])
    .await;
    let mut twilio = Vec::new();
    for i in 0..10 {
        twilio.push(
            cluster
                .on(i, async || {
                    client::fake()
                        .with("/Verifications", 201)
                        .prevent_stray_requests()
                })
                .await,
        );
    }
    let results = cluster
        .race(10, |_| {
            Box::pin(async { PhoneAuth::send_code(TAYLOR).await })
        })
        .await;
    let (passed, refused) = refusals(results);
    assert_eq!(passed, 1, "{refused:?}");
    assert!(
        refused
            .iter()
            .all(|error| matches!(error, Error::TooManySends { .. })),
        "{refused:?}"
    );
    let asked: usize = twilio.iter().map(|twilio| twilio.sent().len()).sum();
    assert_eq!(asked, 1, "the limits hold across servers before Twilio");
}
