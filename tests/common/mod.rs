//! A cluster of application instances in one process, sharing one database and one cache store
//! the way separate servers do: each `Application` has its own connection pool, container and
//! clock, and the database (holding the cache's rows too) is the only thing they share. Every
//! test gets a database of its own, migrated for real.
//!
//! The database is SQLite in a file, or the server `TEST_DATABASE_URL` names, as CI's PostgreSQL
//! and MySQL jobs do: each test creates its own database there.

#![allow(dead_code, reason = "each test file uses some of these")]

use std::future::Future;
use std::net::IpAddr;
use std::pin::Pin;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use laravel::db;
use laravel::foundation::ApplicationBuilder;
use laravel::http::{Json, StatusCode};
use laravel::testing::prelude::*;
use laravel::time::Timestamp;
use laravel_phone_auth::prelude::*;
use serde_json::{Value, json};

laravel::db::migrations!(fn migrations = "tests/migrations");

/// A drama number, which libphonenumber doesn't know and the package takes as a UK mobile.
pub const TAYLOR: &str = "+447700900123";
/// Another drama number.
pub const JORDAN: &str = "+447700900456";

/// Several instances of one application on one database.
pub struct Cluster {
    pub apps: Vec<Application>,
    database: Database,
}

/// Where a test's database lives, to delete it afterwards.
enum Database {
    File(String),
    /// The server's URL and the database's name.
    Server(String, String),
}

impl Cluster {
    /// The first instance, for work that any instance could do.
    pub fn app(&self) -> &Application {
        &self.apps[0]
    }

    /// Run `work` on instance `i`, as a request to that server would.
    pub async fn on<T>(&self, i: usize, work: impl AsyncFnOnce() -> T) -> T {
        self.apps[i % self.apps.len()].scope(work).await
    }

    /// Move every instance's clock to `time`, where it stands still.
    pub fn travel_to(&self, time: &str) {
        let at: Timestamp = time
            .parse()
            .expect("a timestamp such as 2026-12-21T09:00:00Z");
        for app in &self.apps {
            app.travel_to(at);
        }
    }

    /// Every result of `work`, run once for each of `n` requests, spread over the servers, all
    /// at once.
    pub async fn race<T: Send + 'static>(
        &self,
        n: usize,
        work: impl Fn(usize) -> Pin<Box<dyn Future<Output = T> + Send>>,
    ) -> Vec<T> {
        let tasks: Vec<_> = (0..n)
            .map(|i| {
                let app = self.apps[i % self.apps.len()].clone();
                let job = work(i);
                tokio::spawn(async move { app.scope(async || job.await).await })
            })
            .collect();
        let mut results = Vec::with_capacity(n);
        for task in tasks {
            results.push(task.await.expect("a request panicked"));
        }
        results
    }
}

impl Drop for Cluster {
    fn drop(&mut self) {
        match &self.database {
            Database::File(file) => {
                for suffix in ["", "-wal", "-shm"] {
                    let _ = std::fs::remove_file(format!("{file}{suffix}"));
                }
            }
            // A runtime of its own, as `Drop` can't await, connected to the server's own
            // database, as a database can't be dropped from inside it.
            Database::Server(server, name) => {
                let (server, name) = (server.clone(), name.clone());
                let dropped = std::thread::spawn(move || {
                    let (maintenance, sql) = if server.starts_with("postgres") {
                        (
                            "postgres",
                            format!("DROP DATABASE IF EXISTS \"{name}\" WITH (FORCE)"),
                        )
                    } else {
                        ("mysql", format!("DROP DATABASE IF EXISTS `{name}`"))
                    };
                    let app = Application::configure()
                        .for_testing(env!("CARGO_MANIFEST_DIR"))
                        .with_env("DATABASE_URL", format!("{server}/{maintenance}"))
                        .create();
                    let runtime = tokio::runtime::Builder::new_current_thread()
                        .enable_all()
                        .build()
                        .expect("a runtime to drop the database");
                    runtime.block_on(app.scope(async || {
                        db::default_connection()?
                            .query(db::AssertSqlSafe(sql))
                            .statement()
                            .await
                    }))
                });
                if let Ok(Err(error)) = dropped.join() {
                    eprintln!("couldn't drop the test database: {error}");
                }
            }
        }
    }
}

static DATABASES: AtomicU64 = AtomicU64::new(0);

/// A new database's URL: a file for SQLite, or a database on `TEST_DATABASE_URL`'s server.
fn new_database() -> (String, Database) {
    let name = format!(
        "phone_auth_{}_{}",
        std::process::id(),
        DATABASES.fetch_add(1, Ordering::Relaxed)
    );
    match std::env::var("TEST_DATABASE_URL") {
        Ok(url) => {
            let (server, _) = url
                .rsplit_once('/')
                .expect("TEST_DATABASE_URL names a database");
            (
                format!("{server}/{name}"),
                Database::Server(server.to_owned(), name),
            )
        }
        Err(_) => {
            let file = std::env::temp_dir().join(format!("{name}.sqlite"));
            let file = file.to_string_lossy().into_owned();
            (
                format!("sqlite://{file}?mode=rwc&journal_mode=wal&busy_timeout=20000"),
                Database::File(file),
            )
        }
    }
}

/// The key every instance encrypts with, as servers behind one load balancer share theirs.
pub const APP_KEY: &str = "base64:YWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWE=";

/// An instance on `url`: the provider, the cache in the database, and the two routes an app
/// would have, `POST /api/auth/code` and `POST /api/auth/token`.
pub fn application(url: &str) -> ApplicationBuilder {
    Application::configure()
        .for_testing(env!("CARGO_MANIFEST_DIR"))
        .with_envs([
            ("DATABASE_URL", url),
            ("DB_MAX_CONNECTIONS", "4"),
            ("APP_KEY", APP_KEY),
            ("CACHE_STORE", "database"),
            // Out of the way of the tests that aren't the breaker's.
            ("PHONE_AUTH_BREAKER_MINIMUM", "1000000"),
        ])
        .with_migrations(migrations())
        .with_providers(|providers| {
            providers.add(PhoneAuthServiceProvider);
        })
        .with_routing(|routing, _| {
            routing.api(|route| {
                route.post("/auth/code", send);
                route.post("/auth/token", token);
            });
        })
}

/// `n` instances on a new, migrated database.
pub async fn cluster(n: usize) -> Cluster {
    cluster_with(n, |url, _| application(url)).await
}

/// `n` instances on a new, migrated database, each made by `make` from the database's URL and
/// the instance's number.
pub async fn cluster_with(n: usize, make: impl Fn(&str, usize) -> ApplicationBuilder) -> Cluster {
    let (url, database) = new_database();
    let apps: Vec<Application> = (0..n).map(|i| make(&url, i).create()).collect();
    apps[0]
        .command("migrate:fresh --force")
        .await
        .assert_successful();
    Cluster { apps, database }
}

#[laravel::input]
struct SendCode {
    phone: String,
    ip: Option<String>,
    device: Option<String>,
}

/// `POST /api/auth/code`, as an app would write it, with the client's address in the body so a test
/// can be many clients.
async fn send(Json(input): Json<SendCode>) -> laravel::Result<(StatusCode, Json<SentCode>)> {
    let mut pending = PhoneAuth::send_code(&input.phone);
    if let Some(ip) = input.ip {
        pending = pending.ip(ip.parse::<IpAddr>()?);
    }
    let sent = pending.device(input.device.unwrap_or_default()).await?;
    Ok((StatusCode::ACCEPTED, Json(sent)))
}

#[laravel::input]
struct SignIn {
    phone: String,
    code: String,
}

/// `POST /api/auth/token`: the verified number, where an app would issue its token.
async fn token(Json(input): Json<SignIn>) -> laravel::Result<Json<Value>> {
    let verified = PhoneAuth::verify(&input.phone, &input.code).await?;
    Ok(Json(json!({ "phone": verified.phone })))
}

/// The package's error inside a `laravel::Error`, or a panic naming the error that isn't one.
pub fn error(error: &laravel::Error) -> Error {
    Error::from_laravel(error)
        .cloned()
        .unwrap_or_else(|| panic!("not the package's error: {error}"))
}

/// The refusal of `result`, or a panic if it passed.
pub fn refusal<T: std::fmt::Debug>(result: laravel::Result<T>) -> Error {
    error(&result.expect_err("refused"))
}

/// What's logged on this thread, at every level, from `capture` until `text`.
pub struct Logs {
    guard: tracing::subscriber::DefaultGuard,
    written: Arc<Mutex<Vec<u8>>>,
}

impl Logs {
    pub fn capture() -> Self {
        struct Writer(Arc<Mutex<Vec<u8>>>);
        impl std::io::Write for Writer {
            fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
                self.0.lock().unwrap().extend_from_slice(bytes);
                Ok(bytes.len())
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }
        let written = Arc::new(Mutex::new(Vec::new()));
        let writer = written.clone();
        let subscriber = tracing_subscriber::fmt()
            .with_max_level(tracing::Level::TRACE)
            .with_ansi(false)
            .with_writer(move || Writer(writer.clone()))
            .finish();
        Self {
            guard: tracing::subscriber::set_default(subscriber),
            written,
        }
    }

    /// Stop capturing, and give what was logged.
    pub fn text(self) -> String {
        drop(self.guard);
        String::from_utf8(self.written.lock().unwrap().clone()).unwrap()
    }
}
