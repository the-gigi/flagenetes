//! Dead simple feature flags stored in a Kubernetes ConfigMap.
//!
//! ```no_run
//! # async fn run() -> Result<(), flagenetes::Error> {
//! use flagenetes::Flagenetes;
//!
//! let flags = Flagenetes::new("the-namespace", "the-flags").await;
//!
//! let scheduler = flags
//!     .get_bool("new-scheduler")
//!     .with_env_fallback("ENABLE_NEW_SCHEDULER") // optional
//!     .with_default(true); // optional, otherwise false
//! if let Some(error) = &scheduler.error {
//!     eprintln!("using {}: {error}", scheduler.value);
//! }
//!
//! flags.set_int("max-workers", 8).await?;
//! # Ok(())
//! # }
//! ```
//!
//! A read looks in the ConfigMap, then in the environment variable you name, if
//! any, then uses the default (`false`, 0 or `""` unless you pass one). It never fails: a problem is reported in
//! [`Flag::error`] next to a value that's safe to use.

mod client;
mod error;
mod resolve;
mod store;

pub use client::Flagenetes;
pub use error::Error;
pub use resolve::{Flag, FlagType, Source, validate_key};
pub use store::ConfigMapStore;
