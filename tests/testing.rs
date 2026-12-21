//! The helpers for an app's own tests: a fake whose sends fail, and, with the `testing` feature,
//! a `VerifiedPhone` without a code.

mod common;

use common::{TAYLOR, cluster, refusal};
use laravel::event;
use laravel_phone_auth::{CodeSent, Error, PhoneAuth, SendRefused, testing};

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_failing_fake_refuses_sends_as_the_provider_would() {
    let cluster = cluster(1).await;
    cluster
        .on(0, async || {
            let events = event::fake();
            let sms = testing::fake();
            sms.fail_sends();
            assert_eq!(
                refusal(PhoneAuth::send_code(TAYLOR).await),
                Error::SendFailed
            );
            sms.assert_nothing_sent();
            events.assert_dispatched_where::<SendRefused>(|refused| {
                refused.error == Error::SendFailed
            });
            events.assert_not_dispatched::<CodeSent>();

            let sms = testing::fake();
            PhoneAuth::send_code(common::JORDAN).await.unwrap();
            sms.assert_sent_to(common::JORDAN);
        })
        .await;
}

#[cfg(feature = "testing")]
#[test]
fn a_verified_phone_for_unit_tests_needs_no_application() {
    let verified = testing::verified("+44 7700 900123");
    assert_eq!(verified.phone.e164(), TAYLOR);
    assert_eq!(verified.phone.country(), "GB");
}

#[cfg(feature = "testing")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_verified_phone_for_unit_tests_uses_the_applications_clock() {
    let cluster = cluster(1).await;
    cluster.travel_to("2026-12-21T09:00:00Z");
    let verified = cluster.on(0, async || testing::verified(TAYLOR)).await;
    assert_eq!(verified.verified_at.to_string(), "2026-12-21T09:00:00Z");
}

#[cfg(all(feature = "testing", feature = "twilio-verify"))]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[should_panic(expected = "refuses to run where APP_ENV is production")]
async fn a_verified_phone_without_a_code_refuses_production() {
    let cluster = common::cluster_with(1, |url, _| {
        common::application(url).with_envs([
            ("APP_ENV", "production"),
            ("PHONE_AUTH_COUNTRIES", "GB"),
            ("PHONE_AUTH_DRIVER", "twilio-verify"),
            ("TWILIO_VERIFY_SERVICE_SID", "VAtest"),
            ("TWILIO_ACCOUNT_SID", "ACtest"),
            ("TWILIO_AUTH_TOKEN", "auth-token"),
        ])
    })
    .await;
    cluster
        .on(0, async || drop(testing::verified(TAYLOR)))
        .await;
}
