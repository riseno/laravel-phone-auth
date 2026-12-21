//! The helpers for an app's own tests: a fake whose sends fail, and, with the `testing` feature,
//! a `VerifiedPhone` without a code and each event's `fake` for testing a listener.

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

#[cfg(feature = "testing")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_listener_is_tested_with_its_events_fake() {
    use laravel::event::Event;
    use laravel_phone_auth::{CodeVerified, CountryPaused, CountryResumed, VerificationFailed};

    async fn audit(event: Event<CodeSent>) -> laravel::Result<()> {
        assert_eq!(format!("{:?}", event.phone), "+44********23");
        assert_eq!(event.driver, "fake");
        assert_eq!(
            (event.ip, event.device.as_deref()),
            (None, Some("iphone-1"))
        );
        Ok(())
    }
    let cluster = cluster(1).await;
    let mut sent = CodeSent::fake(TAYLOR);
    sent.device = Some("iphone-1".to_owned());
    cluster.app().listener(audit, sent).await.unwrap();

    let refused = SendRefused::fake(TAYLOR, Error::SendFailed);
    assert_eq!(
        (refused.phone.unwrap().e164(), refused.error),
        (TAYLOR, Error::SendFailed)
    );
    assert_eq!(CodeVerified::fake(TAYLOR).phone.e164(), TAYLOR);
    let failed = VerificationFailed::fake(TAYLOR, Error::InvalidCode);
    assert_eq!(
        (failed.phone.e164(), failed.error),
        (TAYLOR, Error::InvalidCode)
    );
    let paused = CountryPaused::fake("GB");
    assert_eq!(
        (paused.country.as_str(), paused.sent, paused.baseline),
        ("GB", 20, 0.0)
    );
    assert_eq!(CountryResumed::fake("GB").country, "GB");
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
