//! Ten servers on one database and one cache store, as production runs them, all at once: a code
//! passes on one server once, its tries are counted across all ten, and the send limits hold
//! between them.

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
    let (passed, refused) = refusals(results);
    assert_eq!(passed, 1, "{refused:?}");
    // Each try counts, so past the code's 5 the rest are out of tries.
    assert!(
        refused.iter().all(|error| matches!(
            error,
            Error::InvalidCode | Error::ExpiredCode | Error::TooManyAttempts
        )),
        "{refused:?}"
    );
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
