//! Desktop-side setup for the Apple Music helper.

/// Which cover belongs to which Apple item.
pub(crate) mod art_registry;
/// Apple's look for Spotify and SoundCloud artist pages. Runs without the helper and without an account.
pub(crate) mod artist_look;
/// Catalog reads through the helper.
pub mod catalog;
mod cover_again;
pub(crate) mod engine;
pub(crate) mod locate;
/// The developer token store. Public for the `banana-musickit-token` importer binary.
pub mod token;
pub(crate) mod wiring;
pub(crate) mod worker;

#[cfg(test)]
mod catalog_tests;
#[cfg(test)]
mod token_tests;
