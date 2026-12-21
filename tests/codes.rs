//! Our own codes: kept only as their HMAC, the newest one working once, until it expires or runs
//! out of tries, with the events each step dispatches.

mod common;

use common::{JORDAN, TAYLOR, application, cluster, cluster_with, refusal};
use laravel::db::{self, col};
use laravel::event;
use laravel_phone_auth::{
    CodeSent, CodeVerified, Error, PhoneAuth, SendRefused, VerificationFailed, testing,
};

const NOW: &str = "2026-12-21T09:00:00Z";

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_code_is_kept_as_its_hmac_and_passes_once() {
    let cluster = cluster(1).await;
    cluster
        .on(0, async || {
            let sms = testing::fake();
            let sent = PhoneAuth::send_code(TAYLOR).await.unwrap();
            assert_eq!((sent.resend_after, sent.expires_in), (60, 600));
            let code = sms.code_for(TAYLOR);
            assert_eq!(code.len(), 6);
            assert!(code.bytes().all(|byte| byte.is_ascii_digit()));

            let stored: String = db::table("phone_auth_codes")
                .filter(col("phone").eq(TAYLOR))
                .value("code_hash")
                .await
                .unwrap()
                .unwrap();
            assert_eq!(stored.len(), 64);
            assert!(!stored.contains(&code));

            let verified = PhoneAuth::verify(TAYLOR, &code).await.unwrap();
            assert_eq!(verified.phone.e164(), TAYLOR);
            assert_eq!(
                refusal(PhoneAuth::verify(TAYLOR, &code).await),
                Error::ExpiredCode,
                "a code passes once"
            );
        })
        .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_code_is_typed_in_groups_and_another_numbers_code_fails() {
    let cluster = cluster(1).await;
    cluster
        .on(0, async || {
            let sms = testing::fake();
            PhoneAuth::send_code(TAYLOR).await.unwrap();
            PhoneAuth::send_code(JORDAN).await.unwrap();
            let (taylors, jordans) = (sms.code_for(TAYLOR), sms.code_for(JORDAN));
            if taylors != jordans {
                assert_eq!(
                    refusal(PhoneAuth::verify(TAYLOR, &jordans).await),
                    Error::InvalidCode
                );
            }
            let grouped = format!(" {}-{} ", &taylors[..3], &taylors[3..]);
            PhoneAuth::verify("+44 7700 900123", &grouped)
                .await
                .unwrap();
        })
        .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn only_the_newest_code_works() {
    let cluster = cluster(1).await;
    cluster.travel_to(NOW);
    cluster
        .on(0, async || {
            let sms = testing::fake();
            PhoneAuth::send_code(TAYLOR).await.unwrap();
            let first = sms.code_for(TAYLOR);
            cluster.travel_to("2026-12-21T09:01:00Z");
            PhoneAuth::send_code(TAYLOR).await.unwrap();
            let second = sms.code_for(TAYLOR);
            assert_eq!(sms.sent().len(), 2);
            if first != second {
                assert_eq!(
                    refusal(PhoneAuth::verify(TAYLOR, &first).await),
                    Error::InvalidCode
                );
            }
            PhoneAuth::verify(TAYLOR, &second).await.unwrap();
        })
        .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_try_is_checked_against_the_code_it_was_counted_for() {
    // A trigger stands in for a new code landing on another server just after the try is
    // counted, which no timing in a test can hit reliably. SQLite's, as the other databases'
    // triggers can't change their own table this way.
    if std::env::var("TEST_DATABASE_URL").is_ok() {
        return;
    }
    let cluster = cluster(1).await;
    cluster.travel_to(NOW);
    cluster
        .on(0, async || {
            let sms = testing::fake();
            let hash = async || -> String {
                db::table("phone_auth_codes")
                    .filter(col("phone").eq(TAYLOR))
                    .value("code_hash")
                    .await
                    .unwrap()
                    .unwrap()
            };
            PhoneAuth::send_code(TAYLOR).await.unwrap();
            let (first, first_hash) = (sms.code_for(TAYLOR), hash().await);
            cluster.travel_to("2026-12-21T09:01:00Z");
            PhoneAuth::send_code(TAYLOR).await.unwrap();
            let second_hash = hash().await;
            if first_hash == second_hash {
                return;
            }
            db::default_connection()
                .unwrap()
                .query(db::AssertSqlSafe(format!(
                    "CREATE TRIGGER replaced_after_the_count AFTER UPDATE OF attempts ON phone_auth_codes \
                     WHEN NEW.code_hash = '{second_hash}' \
                     BEGIN UPDATE phone_auth_codes SET code_hash = '{first_hash}', attempts = 0 WHERE id = NEW.id; END"
                )))
                .statement()
                .await
                .unwrap();
            assert_eq!(
                refusal(PhoneAuth::verify(TAYLOR, &first).await),
                Error::InvalidCode,
                "the try counted against the second code, so it's checked against the second code"
            );
        })
        .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_code_expires_after_its_minutes() {
    let cluster = cluster(1).await;
    cluster.travel_to(NOW);
    let code = cluster
        .on(0, async || {
            let sms = testing::fake();
            PhoneAuth::send_code(TAYLOR).await.unwrap();
            sms.code_for(TAYLOR)
        })
        .await;
    cluster.travel_to("2026-12-21T09:10:00Z");
    let expired = cluster.on(0, async || PhoneAuth::verify(TAYLOR, &code).await);
    assert_eq!(refusal(expired.await), Error::ExpiredCode);

    // Never sent at all reads the same.
    let never = cluster.on(0, async || PhoneAuth::verify(JORDAN, "123456").await);
    assert_eq!(refusal(never.await), Error::ExpiredCode);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_code_allows_its_tries_and_no_more() {
    let cluster = cluster(1).await;
    cluster
        .on(0, async || {
            let sms = testing::fake();
            PhoneAuth::send_code(TAYLOR).await.unwrap();
            let code = sms.code_for(TAYLOR);
            let wrong = if code == "000000" { "111111" } else { "000000" };
            for _ in 0..4 {
                let result = PhoneAuth::verify(TAYLOR, wrong).await;
                assert_eq!(refusal(result), Error::InvalidCode);
            }
            // The fifth try is the last, and the right code still passes on it.
            PhoneAuth::verify(TAYLOR, &code).await.unwrap();
        })
        .await;

    let cluster = cluster_with(1, |url, _| {
        application(url).with_env("PHONE_AUTH_MAX_ATTEMPTS", "2")
    })
    .await;
    cluster
        .on(0, async || {
            let sms = testing::fake();
            PhoneAuth::send_code(TAYLOR).await.unwrap();
            let code = sms.code_for(TAYLOR);
            let wrong = if code == "000000" { "111111" } else { "000000" };
            for _ in 0..2 {
                let result = PhoneAuth::verify(TAYLOR, wrong).await;
                assert_eq!(refusal(result), Error::InvalidCode);
            }
            assert_eq!(
                refusal(PhoneAuth::verify(TAYLOR, &code).await),
                Error::TooManyAttempts,
                "out of tries, even the right code fails"
            );
        })
        .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn numbers_that_cant_get_a_text_are_refused_before_anything_is_sent() {
    let cluster = cluster_with(1, |url, _| {
        application(url).with_env("PHONE_AUTH_COUNTRIES", "GB,US")
    })
    .await;
    cluster
        .on(0, async || {
            let sms = testing::fake();
            let events = event::fake();
            let send = async |phone| refusal(PhoneAuth::send_code(phone).await);
            assert_eq!(send("07700 900123").await, Error::InvalidNumber);
            assert_eq!(send("+44 20 7946 0000").await, Error::NotMobile);
            assert_eq!(send("+44 800 123 4567").await, Error::NotMobile);
            assert_eq!(
                send("+353 85 123 4567").await,
                Error::CountryNotAllowed {
                    country: "IE".to_owned()
                }
            );
            assert_eq!(
                send("+44 7797 712345").await,
                Error::CountryNotAllowed {
                    country: "JE".to_owned()
                },
                "Jersey isn't GB"
            );
            PhoneAuth::send_code("+1 201 555 0123").await.unwrap();
            assert_eq!(sms.sent().len(), 1);
            sms.assert_not_sent_to("+353851234567");

            events.assert_dispatched_times::<SendRefused>(5);
            events.assert_dispatched_where::<SendRefused>(|refused| {
                refused.phone.is_none() && refused.error == Error::InvalidNumber
            });
            events.assert_dispatched_where::<SendRefused>(|refused| {
                refused
                    .phone
                    .as_ref()
                    .is_some_and(|phone| phone.country() == "IE")
            });
            assert_eq!(
                refusal(PhoneAuth::verify("+353851234567", "123456").await),
                Error::CountryNotAllowed {
                    country: "IE".to_owned()
                },
                "verify checks the number the same way"
            );
        })
        .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn numbers_of_no_country_need_001_listed_even_beside_every_country() {
    // An Iridium satellite phone, a mobile of no country: among the dearest texts to send.
    const IRIDIUM: &str = "+881612345678";
    for (countries, allowed) in [
        ("*", false),
        ("GB", false),
        ("*,001", true),
        ("GB,001", true),
    ] {
        let cluster = cluster_with(1, |url, _| {
            application(url).with_env("PHONE_AUTH_COUNTRIES", countries)
        })
        .await;
        let sent = cluster
            .on(0, async || {
                let _sms = testing::fake();
                PhoneAuth::send_code(IRIDIUM).await
            })
            .await;
        match allowed {
            true => assert!(sent.is_ok(), "{countries}: {sent:?}"),
            false => assert_eq!(
                refusal(sent),
                Error::CountryNotAllowed {
                    country: "001".to_owned()
                },
                "{countries}"
            ),
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn each_step_dispatches_its_event() {
    let cluster = cluster(1).await;
    cluster
        .on(0, async || {
            let sms = testing::fake();
            let events = event::fake();
            PhoneAuth::send_code(TAYLOR)
                .ip("203.0.113.7".parse().unwrap())
                .device("8c2f7a1e")
                .await
                .unwrap();
            events.assert_dispatched_where::<CodeSent>(|sent| {
                sent.phone.e164() == TAYLOR
                    && sent.driver == "fake"
                    && sent.ip == Some("203.0.113.7".parse().unwrap())
                    && sent.device.as_deref() == Some("8c2f7a1e")
            });
            let code = sms.code_for(TAYLOR);
            let wrong = if code == "000000" { "111111" } else { "000000" };
            let _ = PhoneAuth::verify(TAYLOR, wrong).await;
            events.assert_dispatched_where::<VerificationFailed>(|failed| {
                failed.phone.e164() == TAYLOR && failed.error == Error::InvalidCode
            });
            PhoneAuth::verify(TAYLOR, &code).await.unwrap();
            events.assert_dispatched_where::<CodeVerified>(|verified| {
                verified.phone.e164() == TAYLOR
            });
            let dispatched = format!("{:?}", events.dispatched::<CodeVerified>());
            assert!(
                !dispatched.contains(TAYLOR),
                "Debug masks the number: {dispatched}"
            );
        })
        .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_log_driver_keeps_our_own_code() {
    let cluster = cluster(1).await;
    cluster
        .on(0, async || {
            let events = event::fake();
            PhoneAuth::send_code(TAYLOR).await.unwrap();
            events.assert_dispatched_where::<CodeSent>(|sent| sent.driver == "log");
            let waiting = db::table("phone_auth_codes")
                .filter(col("phone").eq(TAYLOR))
                .exists()
                .await
                .unwrap();
            assert!(waiting);
        })
        .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn sending_and_verifying_refuse_to_run_inside_a_transaction() {
    let cluster = cluster(1).await;
    cluster
        .on(0, async || {
            let sms = testing::fake();
            let inside = db::transaction(async |_| {
                Ok((
                    PhoneAuth::send_code(TAYLOR).await.map(|_| ()),
                    PhoneAuth::verify(TAYLOR, "123456").await.map(|_| ()),
                ))
            })
            .await
            .unwrap();
            assert_eq!(refusal(inside.0), Error::InTransaction);
            assert_eq!(refusal(inside.1), Error::InTransaction);
            sms.assert_nothing_sent();
        })
        .await;
}
