//! The per-country breaker: the most a country gets in an hour, the pause and the resume, the
//! counts on ten servers at once, and `PhoneAuth::conversion()`.

mod common;

use common::{application, cluster_with, refusal};
use laravel::db::{self, col, values};
use laravel::event;
use laravel::foundation::ApplicationBuilder;
use laravel::testing::prelude::*;
use laravel::time::Timestamp;
use laravel_phone_auth::{CountryPaused, CountryResumed, Error, PhoneAuth, SendRefused, testing};

const NOW: &str = "2026-12-21T09:00:00Z";
const US: &str = "+12015550123";

/// A drama number of its own for each `i`, so the number's limits stay out of the way.
fn number(i: usize) -> String {
    format!("+447700900{:03}", 300 + i)
}

/// An instance on `url` whose breaker lets a country have `minimum` codes an hour, or
/// `multiple` times its average.
fn breaker(url: &str, multiple: &str, minimum: &str) -> ApplicationBuilder {
    application(url).with_envs([
        ("PHONE_AUTH_BREAKER_MULTIPLE", multiple),
        ("PHONE_AUTH_BREAKER_MINIMUM", minimum),
    ])
}

fn paused(country: &str) -> Error {
    Error::CountryPaused {
        country: country.to_owned(),
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_country_pauses_for_the_rest_of_the_hour_and_resumes_after() {
    let cluster = cluster_with(1, |url, _| breaker(url, "5", "3")).await;
    cluster.travel_to(NOW);
    cluster
        .on(0, async || {
            let sms = testing::fake();
            let events = event::fake();
            for i in 0..3 {
                PhoneAuth::send_code(number(i)).await.unwrap();
            }
            assert_eq!(refusal(PhoneAuth::send_code(number(3)).await), paused("GB"));
            assert_eq!(refusal(PhoneAuth::send_code(number(4)).await), paused("GB"));
            events.assert_dispatched_times::<CountryPaused>(1);
            events.assert_dispatched_where::<CountryPaused>(|event| {
                event.country == "GB" && event.sent == 3 && event.baseline == 0.0
            });
            events.assert_dispatched_where::<SendRefused>(|refused| refused.error == paused("GB"));
            PhoneAuth::send_code(US).await.unwrap();
            PhoneAuth::verify(number(0), sms.code_for(&number(0)))
                .await
                .expect("a code sent before the pause still checks out");
            events.assert_not_dispatched::<CountryResumed>();
        })
        .await;

    cluster.travel_to("2026-12-21T10:00:00Z");
    cluster
        .on(0, async || {
            let _sms = testing::fake();
            let events = event::fake();
            PhoneAuth::send_code(number(5)).await.unwrap();
            PhoneAuth::send_code(number(6)).await.unwrap();
            events.assert_dispatched_times::<CountryResumed>(1);
            events.assert_dispatched_where::<CountryResumed>(|event| event.country == "GB");
        })
        .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_most_is_a_multiple_of_the_last_weeks_average_leaving_paused_hours_out() {
    let cluster = cluster_with(1, |url, _| breaker(url, "2", "1")).await;
    cluster.travel_to(NOW);
    cluster
        .on(0, async || {
            let history: [(&str, i64, bool); 4] = [
                // A week and an hour ago: too old to count.
                ("2026-12-14T08:00:00Z", 1_000, false),
                // Paused: an attack doesn't raise the average.
                ("2026-12-21T06:00:00Z", 1_000, true),
                // The first hour that counts: 8 sends in the 2 hours since, 4 an hour.
                ("2026-12-21T07:00:00Z", 2, false),
                ("2026-12-21T08:00:00Z", 6, false),
            ];
            for (at, sent, paused) in history {
                db::table("phone_auth_stats")
                    .insert(values! {
                        country: "GB",
                        hour: at.parse::<Timestamp>().unwrap(),
                        sent: sent,
                        verified: 0_i64,
                        paused: paused,
                    })
                    .await
                    .unwrap();
            }
            let _sms = testing::fake();
            for i in 0..8 {
                PhoneAuth::send_code(number(i)).await.unwrap();
            }
            assert_eq!(refusal(PhoneAuth::send_code(number(8)).await), paused("GB"));
        })
        .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn ten_servers_at_once_stop_at_the_same_count_and_count_every_verification() {
    let cluster = cluster_with(10, |url, _| breaker(url, "5", "5")).await;
    cluster.travel_to(NOW);
    let mut fakes = Vec::new();
    for server in 0..10 {
        fakes.push(cluster.on(server, async || testing::fake()).await);
    }
    let sent = cluster
        .race(30, |i| {
            Box::pin(async move { PhoneAuth::send_code(number(i)).await.map(|_| i) })
        })
        .await;
    let (went, refused): (Vec<_>, Vec<_>) = sent.into_iter().partition(Result::is_ok);
    assert_eq!(went.len(), 5, "the most, on every server");
    for error in refused {
        assert_eq!(common::error(&error.unwrap_err()), paused("GB"));
    }
    let codes: Vec<(String, String)> = went
        .into_iter()
        .map(|sent| {
            let i = sent.unwrap();
            // The server that sent it, as the race spreads them.
            let code = fakes[i % 10].code_for(&number(i));
            (number(i), code)
        })
        .collect();
    cluster
        .race(5, move |i| {
            let (phone, code) = codes[i].clone();
            Box::pin(async move { PhoneAuth::verify(phone, code).await.unwrap() })
        })
        .await;
    cluster
        .on(0, async || {
            let gb = db::table("phone_auth_stats").filter(col("country").eq("GB"));
            assert_eq!(gb.clone().value::<i64>("sent").await.unwrap(), Some(5));
            assert_eq!(gb.clone().value::<i64>("verified").await.unwrap(), Some(5));
            assert_eq!(gb.value::<bool>("paused").await.unwrap(), Some(true));
        })
        .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn conversion_counts_codes_sent_against_codes_verified_by_country() {
    let cluster = cluster_with(1, |url, _| breaker(url, "5", "100")).await;
    cluster.travel_to(NOW);
    cluster
        .on(0, async || {
            let sms = testing::fake();
            for i in 0..3 {
                PhoneAuth::send_code(number(i)).await.unwrap();
            }
            PhoneAuth::send_code(US).await.unwrap();
            for i in 0..2 {
                PhoneAuth::verify(number(i), sms.code_for(&number(i)))
                    .await
                    .unwrap();
            }
            let countries = PhoneAuth::conversion().await.unwrap();
            let counts: Vec<_> = countries
                .iter()
                .map(|country| (country.country.as_str(), country.sent, country.verified))
                .collect();
            assert_eq!(counts, [("GB", 3, 2), ("US", 1, 0)]);
        })
        .await;
    cluster
        .app()
        .command("phone-auth:conversion --days 1")
        .await
        .assert_successful()
        .assert_output_contains("GB")
        .assert_output_contains("66");
}

#[cfg(feature = "twilio-verify")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_send_the_driver_couldnt_make_isnt_counted() {
    use laravel::http::client;

    let cluster = cluster_with(1, |url, _| {
        breaker(url, "5", "1").with_envs([
            ("PHONE_AUTH_DRIVER", "twilio-verify"),
            ("TWILIO_VERIFY_SERVICE_SID", "VAtest"),
            ("TWILIO_ACCOUNT_SID", "ACtest"),
            ("TWILIO_AUTH_TOKEN", "auth-token"),
        ])
    })
    .await;
    cluster.travel_to(NOW);
    cluster
        .on(0, async || {
            let failing = client::fake().with("/Verifications", client::failed_connection());
            assert_eq!(
                refusal(PhoneAuth::send_code(number(0)).await),
                Error::SendFailed
            );
            drop(failing);
            let _twilio = client::fake().with("/Verifications", 201);
            PhoneAuth::send_code(number(1))
                .await
                .expect("the failed send left the country its one code");
        })
        .await;
}
