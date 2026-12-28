//! The public Discord server's membership bot. `docs/architecture.md` explains how it fits
//! together and how to add a feature.

pub mod app;
pub mod clock;
pub mod config;
pub mod dashboard;
pub mod discord;
pub mod error;
pub mod features;
pub mod health;
pub mod officer_channel;
pub mod old_bot;
pub mod outbound;
pub mod privacy_check;
pub mod services;
pub mod settings;
pub mod store;
#[cfg(feature = "testing")]
pub mod testing;

/// The future that this crate's object-safe traits return.
pub type Boxed<'a, T> = std::pin::Pin<Box<dyn Future<Output = T> + Send + 'a>>;
