use laravel::config::cache::StoreConfig;
use laravel::config::{Config, Env};
use laravel::container::{Container, Registrar};
use laravel::foundation::ServiceProvider;
use laravel::http::{IntoResponse, Json, header};

use crate::{BreakerConfig, Error, PhoneAuthConfig, console, drivers, testing};

laravel::db::migrations!(pub(crate) fn migrations = "database/migrations");

/// Registers sign-in by phone: the `phone_auth_codes` migration, the JSON body of each refusal,
/// the testing fake, and `phone-auth:prune` hourly. Booting fails, with an error that names what
/// to fix, for a setting out of range or a driver this build doesn't have, and in production for
/// the `log` driver, the `memory` cache store, or no `PHONE_AUTH_COUNTRIES`.
///
/// ```no_run
/// use laravel::Application;
/// use laravel_phone_auth::PhoneAuthServiceProvider;
///
/// let app = Application::configure().with_providers(|providers| {
///     providers.add(PhoneAuthServiceProvider);
/// });
/// # let _ = app;
/// ```
#[derive(Debug, Clone, Copy, Default)]
pub struct PhoneAuthServiceProvider;

impl ServiceProvider for PhoneAuthServiceProvider {
    fn config(&self, config: &mut Config, env: &Env) {
        config.discover(env!("CARGO_CRATE_NAME"), env);
    }

    fn register(&self, app: &mut Registrar) {
        app.migrations().add(migrations());
        app.instance(testing::Fakes::default());
        // A client is told what the refusal is in plain words, with a 429's wait in
        // `Retry-After`, and the developer's message, which names the calls to make, goes to the
        // log. A setup mistake is the framework's 500, reported.
        app.errors().render(|refusal: &Error, request, status| {
            tracing::debug!(error = refusal.code(), "{refusal}");
            if status.as_u16() == 500 || !request.expects_json() {
                return None;
            }
            let mut response = (status, Json(refusal.body())).into_response();
            if let Error::TooManySends { retry_after } = refusal {
                response
                    .headers_mut()
                    .insert(header::RETRY_AFTER, (*retry_after).into());
            }
            Some(response)
        });
        console::register(app);
    }

    async fn boot(&self, app: &Container) -> laravel::Result<()> {
        let config = app.config();
        let phone_auth = config.section::<PhoneAuthConfig>();
        phone_auth.check()?;
        config.section::<BreakerConfig>().check()?;
        drivers::check(config)?;
        if config.app.env.is_production() {
            production_ready(config, phone_auth)?;
        }
        Ok(())
    }
}

/// The error for a setting production can't run with: the `memory` cache store, which each
/// server keeps to itself, so the limits would hold only per server, or no countries.
fn production_ready(config: &Config, phone_auth: &PhoneAuthConfig) -> Result<(), Error> {
    let store = &config.cache.default;
    if matches!(config.cache.stores.get(store), Some(StoreConfig::Memory)) {
        return Err(Error::config(
            "CACHE_STORE",
            format!(
                "is {store:?}, a store each server keeps to itself, so the send limits would hold per server: give a store the servers share, such as \"redis\" or \"database\""
            ),
        ));
    }
    if phone_auth.countries.is_empty() {
        return Err(Error::config(
            "PHONE_AUTH_COUNTRIES",
            "is empty in production: list the countries to send codes to, such as GB,US, or give * for every country",
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn production_needs_a_shared_cache_store_and_its_countries() {
        let mut config = Config::default();
        let mut phone_auth = PhoneAuthConfig::default();
        assert_eq!(config.cache.default, "memory");
        let error = production_ready(&config, &phone_auth)
            .unwrap_err()
            .to_string();
        assert!(error.starts_with("CACHE_STORE is \"memory\""), "{error}");

        config.cache.default = "database".into();
        let error = production_ready(&config, &phone_auth)
            .unwrap_err()
            .to_string();
        assert!(
            error.starts_with("PHONE_AUTH_COUNTRIES is empty"),
            "{error}"
        );

        phone_auth.countries = vec!["*".to_owned()];
        assert_eq!(production_ready(&config, &phone_auth), Ok(()));
    }
}
