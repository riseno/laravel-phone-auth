//! The send limits: per number one a minute, 3 an hour and 6 a day; per IP address and per device
//! 10 an hour; each counted in the shared cache store and given back as it refills.

mod common;

use std::net::IpAddr;

use common::{TAYLOR, application, cluster, cluster_with, refusal};
use laravel::db;
use laravel_phone_auth::{Error, PhoneAuth, testing};

/// The `i`th of a run of drama numbers, none of them `TAYLOR`.
fn number(i: usize) -> String {
    format!("+447700900{:03}", 200 + i)
}

fn ip(text: &str) -> IpAddr {
    text.parse().unwrap()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_number_gets_one_code_a_minute_three_an_hour_and_six_a_day() {
    let cluster = cluster(1).await;
    cluster.travel_to("2026-12-21T09:00:00Z");
    let send = async || {
        cluster
            .on(0, async || PhoneAuth::send_code(TAYLOR).await)
            .await
    };
    let sms = cluster.on(0, async || testing::fake()).await;

    assert_eq!(send().await.unwrap().resend_after, 60);
    assert_eq!(
        refusal(send().await),
        Error::TooManySends { retry_after: 60 }
    );
    cluster.travel_to("2026-12-21T09:01:00Z");
    send().await.unwrap();
    cluster.travel_to("2026-12-21T09:02:00Z");
    let third = send().await.unwrap();
    assert_eq!(
        third.resend_after,
        20 * 60 - 120,
        "the hour's 3 are gone, and one comes back each 20 minutes"
    );
    cluster.travel_to("2026-12-21T09:03:00Z");
    assert_eq!(
        refusal(send().await),
        Error::TooManySends {
            retry_after: 17 * 60
        }
    );

    for time in ["09:20", "09:40", "10:00"] {
        cluster.travel_to(&format!("2026-12-21T{time}:00Z"));
        send().await.unwrap();
    }
    assert_eq!(sms.sent().len(), 6);
    cluster.travel_to("2026-12-21T10:20:00Z");
    let error = refusal(send().await);
    assert!(
        matches!(error, Error::TooManySends { retry_after } if retry_after > 60 * 60),
        "the day's 6 are gone, and one comes back each 4 hours: {error:?}"
    );
    cluster.travel_to("2026-12-21T13:00:00Z");
    send().await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_ip_address_gets_ten_codes_an_hour_and_an_ipv6_network_counts_as_one() {
    let cluster = cluster(1).await;
    cluster
        .on(0, async || {
            let sms = testing::fake();
            for i in 0..10 {
                let from = ip(&format!("2001:db8:1:2::{i:x}"));
                PhoneAuth::send_code(number(i)).ip(from).await.unwrap();
            }
            let refused = PhoneAuth::send_code(number(10)).ip(ip("2001:db8:1:2:ffff::1"));
            assert!(matches!(refusal(refused.await), Error::TooManySends { .. }));
            sms.assert_not_sent_to(&number(10));
            PhoneAuth::send_code(number(10))
                .ip(ip("2001:db8:1:3::1"))
                .await
                .unwrap();
            PhoneAuth::send_code(number(11))
                .ip(ip("203.0.113.7"))
                .await
                .unwrap();
        })
        .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_device_gets_ten_codes_an_hour_and_an_empty_one_is_none() {
    let cluster = cluster(1).await;
    cluster
        .on(0, async || {
            let sms = testing::fake();
            for i in 0..10 {
                PhoneAuth::send_code(number(i))
                    .device("8c2f7a1e")
                    .await
                    .unwrap();
            }
            let refused = PhoneAuth::send_code(number(10)).device("8c2f7a1e");
            assert!(matches!(refusal(refused.await), Error::TooManySends { .. }));
            for i in 10..21 {
                PhoneAuth::send_code(number(i)).device("").await.unwrap();
            }
            assert_eq!(sms.sent().len(), 21);
        })
        .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_refused_send_uses_up_no_one_elses_limit() {
    let cluster = cluster(1).await;
    cluster
        .on(0, async || {
            let sms = testing::fake();
            let busy = ip("198.51.100.1");
            for i in 0..10 {
                PhoneAuth::send_code(number(i)).ip(busy).await.unwrap();
            }
            // Over its own limit, the client can't use up TAYLOR's.
            for _ in 0..5 {
                let refused = PhoneAuth::send_code(TAYLOR).ip(busy);
                assert!(matches!(refusal(refused.await), Error::TooManySends { .. }));
            }
            PhoneAuth::send_code(TAYLOR)
                .ip(ip("203.0.113.7"))
                .await
                .unwrap();
            sms.assert_sent_to(TAYLOR);
        })
        .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_limits_are_settings() {
    let cluster = cluster_with(1, |url, _| {
        application(url).with_envs([
            ("PHONE_AUTH_RESEND_SECONDS", "1"),
            ("PHONE_AUTH_SENDS_PER_HOUR", "10"),
            ("PHONE_AUTH_SENDS_PER_DAY", "10"),
            ("PHONE_AUTH_IP_SENDS_PER_HOUR", "2"),
        ])
    })
    .await;
    cluster.travel_to("2026-12-21T09:00:00Z");
    let send = async |from| {
        cluster
            .on(0, async || PhoneAuth::send_code(TAYLOR).ip(ip(from)).await)
            .await
    };
    let sms = cluster.on(0, async || testing::fake()).await;
    assert_eq!(send("203.0.113.1").await.unwrap().resend_after, 1);
    cluster.travel_to("2026-12-21T09:00:01Z");
    send("203.0.113.1").await.unwrap();
    cluster.travel_to("2026-12-21T09:00:02Z");
    assert!(matches!(
        refusal(send("203.0.113.1").await),
        Error::TooManySends { .. }
    ));
    send("203.0.113.2").await.unwrap();
    assert_eq!(sms.sent().len(), 3);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_limits_keys_dont_give_the_number_away() {
    use sha2::{Digest, Sha256};

    let cluster = cluster(1).await;
    let keys: Vec<String> = cluster
        .on(0, async || {
            let _sms = testing::fake();
            PhoneAuth::send_code(TAYLOR).await.unwrap();
            db::table("cache").pluck("key").await.unwrap()
        })
        .await;
    // The rate limiter keeps a limit under its plain hash of our key, which the cache also logs:
    // were the number in ours, hashing every number in the country would find it.
    let kept_under = |key: String| hex::encode(&Sha256::digest(key.as_bytes())[..16]);
    assert_eq!(keys.len(), 3, "the number's three limits: {keys:?}");
    for limit in ["resend", "hour", "day"] {
        let key = kept_under(format!("phone-auth:number:{TAYLOR}:{limit}"));
        assert!(keys.iter().all(|kept| !kept.contains(&key)), "{keys:?}");
    }
}
