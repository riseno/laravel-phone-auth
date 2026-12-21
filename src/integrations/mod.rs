//! What the package adds to other crates' types, each behind the feature of that crate's name.

#[cfg(feature = "sanctum")]
mod sanctum;

#[cfg(feature = "sanctum")]
pub use sanctum::PendingDeviceToken;
