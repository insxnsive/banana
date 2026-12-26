//! banana-api: Apple catalog and library client traits, MockAppleCatalog, library loader.

pub mod covers;
mod editorial;
mod loader;
pub mod lrclib;
mod mock;
mod proxy;
mod storefront;

pub mod apple_json;

/// How many library songs, in API order, the account fingerprint covers.
pub const FINGERPRINT_SONGS: usize = 25;

/// The account fingerprint of a library: a digest of its first [`FINGERPRINT_SONGS`] song keys in API order, as lowercase
/// hex. Stable only within one process (queue state never outlives the process). `None` for an empty library.
pub fn library_fingerprint_of<'a>(keys: impl IntoIterator<Item = &'a str>) -> Option<String> {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    let mut any = false;
    for key in keys.into_iter().take(FINGERPRINT_SONGS) {
        any = true;
        for byte in key.bytes().chain(std::iter::once(b'\n')) {
            hash ^= u64::from(byte);
            hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
        }
    }
    any.then(|| format!("{hash:016x}"))
}
#[cfg(test)]
mod apple_json_tests;
pub mod soundcloud;
#[cfg(test)]
mod tests;

pub use editorial::editorial_to_plain;
pub use loader::{LibraryLoader, LoaderAction, LoaderState};
pub use mock::MockAppleCatalog;
pub use proxy::{AddonProxy, addon_proxy, system_proxy};
pub use storefront::{StorefrontChange, StorefrontTracker};

/// The TLS settings of every download Banana makes itself. It trusts what Windows trusts, as the browser does: a virus
/// scanner or a company network that reads HTTPS uses a certificate of its own, which no built-in list has.
pub fn windows_roots() -> ureq::tls::TlsConfig {
    ureq::tls::TlsConfig::builder()
        .root_certs(ureq::tls::RootCerts::PlatformVerifier)
        .build()
}

/// The buffers of one connection, for every download Banana makes itself. ureq takes 128 KiB for each direction and a
/// connection keeps both while it waits in the pool, so a few services came to megabytes. Every client allows at most
/// 32 KiB of response headers, which have to fit; a body comes in pieces of at most 16 KiB, as TLS cuts it.
pub const HTTP_INPUT_BUFFER: usize = 40 * 1024;
/// A request's address and headers have to fit in this at once: the longest hold a token of a few KiB.
pub const HTTP_OUTPUT_BUFFER: usize = 16 * 1024;

use banana_core::ids::StorefrontId;
use banana_core::track::{SourceRef, TrackMeta};

/// Maximum byte length of an opaque page cursor path.
pub const MAX_CURSOR_BYTES: usize = 512;
/// Required prefix of every opaque page cursor path.
pub const CURSOR_PREFIX: &str = "/v1/";

/// Opaque Apple `next` path. Must start with `/v1/` and be at most 512 bytes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PageCursor(String);

impl PageCursor {
    pub fn new(path: &str) -> Result<Self, ApiError> {
        if !path.starts_with(CURSOR_PREFIX) || path.len() > MAX_CURSOR_BYTES {
            return Err(ApiError::Decode);
        }
        if path.chars().any(|c| c.is_control() || c.is_whitespace()) {
            return Err(ApiError::Decode);
        }
        Ok(Self(path.to_owned()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// One page of results and the cursor for the next page, if any.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Page<T> {
    pub items: Vec<T>,
    pub next: Option<PageCursor>,
}

/// Boundary errors. Display strings carry no payload values.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum ApiError {
    #[error("rate limited")]
    RateLimited { retry_after_ms: Option<u64> },
    #[error("server error")]
    Server { status: u16 },
    #[error("not authorized")]
    Unauthorized,
    #[error("forbidden")]
    Forbidden,
    #[error("not found")]
    NotFound,
    #[error("item has neither catalog nor library id")]
    MissingIdentity,
    #[error("response could not be decoded")]
    Decode,
    #[error("offline")]
    Offline,
    #[error("cancelled")]
    Cancelled,
}

/// Catalog side of the Apple Music API.
pub trait AppleCatalog {
    fn storefront(&self) -> Result<StorefrontId, ApiError>;
    fn search_songs(
        &self,
        storefront: &StorefrontId,
        term: &str,
        limit: u8,
        offset: u32,
    ) -> Result<Page<TrackMeta>, ApiError>;
    fn collection_tracks(
        &self,
        storefront: &StorefrontId,
        source: &SourceRef,
        cursor: Option<&PageCursor>,
    ) -> Result<Page<TrackMeta>, ApiError>;
}

/// Library side of the Apple Music API.
pub trait AppleLibrary {
    fn library_songs(
        &self,
        cursor: Option<&PageCursor>,
        limit: u16,
    ) -> Result<Page<TrackMeta>, ApiError>;
    /// Digest of the first 25 library song IDs in API order. Stable only within
    /// one process (queue state never outlives the process). None if empty.
    fn library_fingerprint(&self) -> Result<Option<String>, ApiError>;
}
