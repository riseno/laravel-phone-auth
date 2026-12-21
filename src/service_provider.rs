use laravel::config::cache::{Cache, StoreConfig};
use laravel::config::{Config, Env};
use laravel::container::{Container, Registrar};
use laravel::foundation::ServiceProvider;
use laravel::http::{IntoResponse, Json, header};

use crate::{BreakerConfig, Error, PhoneAuthConfig, console, drivers, testing};

laravel::db::migrations!(pub(crate) fn migrations = "database/migrations");

/// Registers sign-in by phone: the migrations, the JSON body of each refusal, the testing fake,
/// and `phone-auth:prune` hourly. Booting fails, with an error that names what to fix, for a
/// setting out of range or a driver this build doesn't have, and in production for the `log`
/// driver, the `memory` or `discard` cache store, or no `PHONE_AUTH_COUNTRIES`.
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
        // A client is told what the refusal is in plain words, with the wait of a 429 or a paused
        // country in `Retry-After`, and the developer's message, which names the calls to make,
        // goes to the log. A setup mistake is the framework's 500, reported.
        app.errors().render(|refusal: &Error, request, status| {
            tracing::debug!(error = refusal.code(), "{refusal}");
            if status.as_u16() == 500 || !request.expects_json() {
                return None;
            }
            let mut response = (status, Json(refusal.body())).into_response();
            if let Error::TooManySends { retry_after } | Error::CountryPaused { retry_after, .. } =
                refusal
            {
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

/// The error for a setting production can't run with: a cache store the limits can't hold in
/// (see [`unshared`]), or no countries.
fn production_ready(config: &Config, phone_auth: &PhoneAuthConfig) -> Result<(), Error> {
    let store = &config.cache.default;
    if let Some((member, first, why)) = unshared(&config.cache, store, true) {
        let via = match (member == store, first) {
            (true, _) => String::new(),
            (false, true) => format!(", which uses {member:?}"),
            (false, false) => format!(", which falls back to {member:?}"),
        };
        return Err(Error::config(
            "CACHE_STORE",
            format!(
                "is {store:?}{via}, {why}: give a store the servers share, such as \"redis\" or \"database\""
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

/// The store in `name`'s chain that the limits can't hold in, whether every failover on the way
/// to it uses it first, and why: `memory`, which each server keeps to itself, where it's used
/// while every store works, and `discard`, which keeps nothing, anywhere in the chain.
fn unshared<'a>(
    cache: &'a Cache,
    name: &'a str,
    first: bool,
) -> Option<(&'a str, bool, &'static str)> {
    match cache.stores.get(name)? {
        StoreConfig::Memory if first => Some((
            name,
            first,
            "a store each server keeps to itself, so the send limits would hold per server",
        )),
        StoreConfig::Discard => Some((
            name,
            first,
            "which keeps nothing, so the send limits would never hold",
        )),
        StoreConfig::Failover(failover) => failover
            .stores
            .iter()
            .enumerate()
            .find_map(|(i, member)| unshared(cache, member, first && i == 0)),
        _ => None,
    }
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

    #[test]
    fn production_refuses_a_cache_store_that_keeps_nothing_even_to_fail_over_to() {
        let mut config = Config::default();
        let phone_auth = PhoneAuthConfig {
            countries: vec!["GB".to_owned()],
            ..PhoneAuthConfig::default()
        };
        let refused = |config: &Config| {
            production_ready(config, &phone_auth)
                .unwrap_err()
                .to_string()
        };

        config.cache.default = "discard".into();
        let error = refused(&config);
        assert!(
            error.starts_with("CACHE_STORE is \"discard\", which keeps nothing"),
            "{error}"
        );

        config
            .cache
            .add_store("resilient", StoreConfig::failover(["redis", "discard"]));
        config.cache.default = "resilient".into();
        let error = refused(&config);
        assert!(
            error.contains("falls back to \"discard\", which keeps nothing"),
            "{error}"
        );

        config
            .cache
            .add_store("local", StoreConfig::failover(["memory", "database"]));
        config.cache.default = "local".into();
        let error = refused(&config);
        assert!(
            error.contains("uses \"memory\", a store each server keeps"),
            "{error}"
        );

        config.cache.default = "failover".into();
        assert_eq!(
            production_ready(&config, &phone_auth),
            Ok(()),
            "the database, and memory only while it's down"
        );
    }
}
