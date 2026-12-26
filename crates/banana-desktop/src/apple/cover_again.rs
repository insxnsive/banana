//! Gets one of Apple's covers again after its bytes left memory ([`crate::art::MemoryArt::rest`]). The address is checked as it
//! was the first time, and the size limits are those of the downloader.

use crate::art::ArtKind;
use crate::art_again::Download;
use banana_apple::{
    art::{self, ArtFetcher, HttpFetcher, MAX_ART_BYTES, MAX_HIRES_ART_BYTES, sniff},
    protocol::ArtworkUrl,
};

/// Asks Apple's picture servers and no other address.
pub(super) fn connect() -> Download {
    let mut fetcher = None;
    Box::new(move |rested| {
        let url = ArtworkUrl::parse(&rested.address)?;
        let fetcher = fetcher.get_or_insert_with(HttpFetcher::new);
        let (bytes, limit) = if rested.large {
            (fetcher.fetch_hires(&url), MAX_HIRES_ART_BYTES)
        } else {
            (fetcher.fetch(&url), MAX_ART_BYTES)
        };
        let bytes = bytes.ok().filter(|bytes| bytes.len() as u64 <= limit)?;
        let kind = match sniff(&bytes)? {
            art::ArtKind::Jpeg => ArtKind::Jpeg,
            art::ArtKind::Png => ArtKind::Png,
        };
        Some((kind, bytes))
    })
}

#[cfg(test)]
mod tests {
    use crate::art::Rested;

    #[test]
    fn only_apples_picture_servers_are_asked() {
        for address in [
            "https://evil.test/a.jpg",
            "https://mzstatic.com.evil.test/a.jpg",
            "https://user@is1-ssl.mzstatic.com/a.jpg",
            "http://is1-ssl.mzstatic.com/a.jpg",
        ] {
            let rested = Rested {
                address: address.to_owned(),
                apple: true,
                large: false,
            };
            assert_eq!(super::connect()(&rested), None, "{address}");
        }
    }
}
