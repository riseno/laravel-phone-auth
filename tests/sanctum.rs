//! The `sanctum` feature: one laravel-sanctum token per device for a verified number's user, its
//! expiry, abilities and the app's own columns, and one token left when a device signs in on ten
//! servers at once.

#![cfg(feature = "sanctum")]

mod common;

use common::{JORDAN, TAYLOR, application, cluster_with};
use laravel::db;
use laravel::foundation::ApplicationBuilder;
use laravel::model::model;
use laravel::time::{Dates, Timestamp, ToSpan};
use laravel_phone_auth::{PhoneAuth, VerifiedPhone, testing};
use laravel_sanctum::{HasApiTokens, PersonalAccessToken, SanctumServiceProvider};

#[model]
pub struct User {
    pub id: i64,
    pub phone: String,
    pub created_at: Option<Timestamp>,
    pub updated_at: Option<Timestamp>,
}

impl HasApiTokens for User {
    type Token = PersonalAccessToken;
}

/// The token table with the columns an app added, as the app's own model reads them.
#[model(table = "personal_access_tokens")]
pub struct DeviceToken {
    pub id: i64,
    pub device_name: Option<String>,
    pub device_model: Option<String>,
    pub created_at: Option<Timestamp>,
    pub updated_at: Option<Timestamp>,
}

/// An instance on `url` with laravel-sanctum's provider, for its `personal_access_tokens` table.
fn sanctum(url: &str) -> ApplicationBuilder {
    application(url).with_providers(|providers| {
        providers.add(SanctumServiceProvider::new());
    })
}

/// `phone`'s user, made after its code checks out, as the app's sign-in would.
async fn sign_in(phone: &str) -> (VerifiedPhone, User) {
    let sms = testing::fake();
    PhoneAuth::send_code(phone).await.unwrap();
    let verified = PhoneAuth::verify(phone, sms.code_for(phone)).await.unwrap();
    let user = User::create().phone(verified.phone.e164()).await.unwrap();
    (verified, user)
}

/// Whether `token` still signs someone in.
async fn works(token: &str) -> bool {
    PersonalAccessToken::find_token(token)
        .await
        .unwrap()
        .is_some()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_device_has_one_token_and_signing_in_again_replaces_only_its_own() {
    let cluster = cluster_with(1, |url, _| sanctum(url)).await;
    cluster
        .on(0, async || {
            let (verified, taylor) = sign_in(TAYLOR).await;
            let (jordans, jordan) = sign_in(JORDAN).await;
            let phone = verified.create_token(&taylor, "phone").await.unwrap();
            let tablet = verified.create_token(&taylor, "tablet").await.unwrap();
            let theirs = jordans.create_token(&jordan, "phone").await.unwrap();
            assert_eq!(phone.access_token.name, "phone");
            assert!(works(&phone.plain_text_token).await);

            let again = verified.create_token(&taylor, "phone").await.unwrap();
            assert!(
                !works(&phone.plain_text_token).await,
                "the device's last token is revoked"
            );
            assert!(works(&again.plain_text_token).await);
            assert!(
                works(&tablet.plain_text_token).await,
                "another device keeps its token"
            );
            assert!(
                works(&theirs.plain_text_token).await,
                "another user keeps theirs"
            );
            assert_eq!(taylor.tokens().count().await.unwrap(), 2);
        })
        .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_token_has_every_ability_and_no_expiry_unless_given() {
    let cluster = cluster_with(1, |url, _| sanctum(url)).await;
    cluster.travel_to("2026-12-21T09:00:00Z");
    cluster
        .on(0, async || {
            let (verified, taylor) = sign_in(TAYLOR).await;
            let open = verified.create_token(&taylor, "phone").await.unwrap();
            assert_eq!(open.access_token.ability_list(), ["*"]);
            assert_eq!(open.access_token.expires_at, None);

            let narrow = verified
                .create_token(&taylor, "watch")
                .abilities(["lists:read"])
                .expires_in(180.days())
                .await
                .unwrap();
            assert_eq!(narrow.access_token.ability_list(), ["lists:read"]);
            let now: Timestamp = "2026-12-21T09:00:00Z".parse().unwrap();
            assert_eq!(narrow.access_token.expires_at, Some(now.plus(180.days())));
        })
        .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_token_stores_the_apps_own_columns() {
    let cluster = cluster_with(1, |url, _| sanctum(url)).await;
    cluster
        .on(0, async || {
            db::default_connection()
                .unwrap()
                .schema()
                .alter("personal_access_tokens", |table| {
                    table.string("device_name").nullable();
                    table.string("device_model").nullable();
                })
                .await
                .unwrap();
            let (verified, taylor) = sign_in(TAYLOR).await;
            let token = verified
                .create_token(&taylor, "phone")
                .attributes(db::values! {
                    device_name: "Taylor's iPhone",
                    device_model: "iPhone16,2",
                    name: "tablet",
                })
                .await
                .unwrap();
            assert_eq!(
                token.access_token.name, "phone",
                "the device ID stays the name"
            );
            let device = token
                .access_token
                .find_as::<DeviceToken>()
                .await
                .unwrap()
                .unwrap();
            assert_eq!(device.device_name.as_deref(), Some("Taylor's iPhone"));
            assert_eq!(device.device_model.as_deref(), Some("iPhone16,2"));
            assert!(works(&token.plain_text_token).await);
        })
        .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_device_signing_in_on_ten_servers_at_once_keeps_one_token() {
    let cluster = cluster_with(10, |url, _| {
        sanctum(url).with_env("DB_MAX_CONNECTIONS", "2")
    })
    .await;
    let (verified, taylor) = cluster.on(0, async || sign_in(TAYLOR).await).await;
    let tokens = cluster
        .race(10, |_| {
            let (verified, taylor) = (verified.clone(), taylor.clone());
            Box::pin(async move {
                verified
                    .create_token(&taylor, "phone")
                    .await
                    .unwrap()
                    .plain_text_token
            })
        })
        .await;
    cluster
        .on(0, async || {
            assert_eq!(taylor.tokens().count().await.unwrap(), 1);
            let mut working = 0;
            for token in &tokens {
                working += usize::from(works(token).await);
            }
            assert_eq!(working, 1, "the last sign-in's token is the one left");
        })
        .await;
}
