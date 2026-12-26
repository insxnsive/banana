use super::Permalink;
use crate::ApiError;
use banana_core::track::PlainText;
use serde::Deserialize;
use std::{io::Read, time::Duration};
use ureq::Agent;
use url::Url;

const MAX_RESPONSE_BYTES: u64 = 64 * 1024;
const TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Metadata {
    pub title: PlainText,
    pub author: PlainText,
    pub thumbnail_url: Option<String>,
}

/// Even test fetchers receive only a constructed, canonical endpoint URL.
pub trait OEmbedFetcher {
    fn fetch(&self, url: &Url) -> Result<Vec<u8>, ApiError>;
}

#[derive(Debug)]
pub struct HttpOEmbed(Agent);

impl HttpOEmbed {
    pub fn new() -> Self {
        Self(
            Agent::config_builder()
                .timeout_global(Some(TIMEOUT))
                .https_only(true)
                .tls_config(crate::windows_roots())
                .proxy(crate::system_proxy())
                .max_redirects(0)
                .max_response_header_size(16 * 1024)
                .input_buffer_size(crate::HTTP_INPUT_BUFFER)
                .output_buffer_size(crate::HTTP_OUTPUT_BUFFER)
                .http_status_as_error(false)
                .build()
                .new_agent(),
        )
    }
}

impl Default for HttpOEmbed {
    fn default() -> Self {
        Self::new()
    }
}

impl OEmbedFetcher for HttpOEmbed {
    fn fetch(&self, url: &Url) -> Result<Vec<u8>, ApiError> {
        if url.scheme() != "https"
            || url.host_str() != Some("soundcloud.com")
            || url.path() != "/oembed"
            || url.port().is_some()
            || url.fragment().is_some()
            || !url.username().is_empty()
            || url.password().is_some()
        {
            return Err(ApiError::Decode);
        }
        let response = self
            .0
            .get(url.as_str())
            .call()
            .map_err(|_| ApiError::Offline)?;
        match response.status().as_u16() {
            200 => {}
            401 => return Err(ApiError::Unauthorized),
            403 => return Err(ApiError::Forbidden),
            404 => return Err(ApiError::NotFound),
            429 => {
                return Err(ApiError::RateLimited {
                    retry_after_ms: None,
                });
            }
            status @ 500..=599 => return Err(ApiError::Server { status }),
            _ => return Err(ApiError::Decode),
        }
        if response
            .body()
            .content_length()
            .is_some_and(|len| len > MAX_RESPONSE_BYTES)
        {
            return Err(ApiError::Decode);
        }
        let mut bytes = Vec::new();
        response
            .into_body()
            .into_reader()
            .take(MAX_RESPONSE_BYTES + 1)
            .read_to_end(&mut bytes)
            .map_err(|_| ApiError::Offline)?;
        Ok(bytes)
    }
}

/// The largest artwork image the host downloads for the art route.
pub const MAX_ARTWORK_BYTES: u64 = 512 * 1024;

/// The image types the art route can serve.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ArtworkKind {
    Jpeg,
    Png,
    /// Only a Spotify page's wide picture comes as one.
    Webp,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Artwork {
    pub kind: ArtworkKind,
    pub bytes: Vec<u8>,
}

/// Fetches one artwork image. Test fetchers receive only a validated artwork URL.
pub trait ArtworkFetcher {
    fn fetch_artwork(&self, url: &Url) -> Result<Vec<u8>, ApiError>;
}

impl ArtworkFetcher for HttpOEmbed {
    fn fetch_artwork(&self, url: &Url) -> Result<Vec<u8>, ApiError> {
        if thumbnail_url(url.as_str()).is_none() {
            return Err(ApiError::Decode);
        }
        self.download(url)
    }
}

impl HttpOEmbed {
    /// One picture of at most [`MAX_ARTWORK_BYTES`]. The caller has checked the host.
    pub(crate) fn download(&self, url: &Url) -> Result<Vec<u8>, ApiError> {
        let response = self
            .0
            .get(url.as_str())
            .call()
            .map_err(|_| ApiError::Offline)?;
        if response.status().as_u16() != 200 {
            return Err(ApiError::NotFound);
        }
        if response
            .body()
            .content_length()
            .is_some_and(|len| len > MAX_ARTWORK_BYTES)
        {
            return Err(ApiError::Decode);
        }
        let mut bytes = Vec::new();
        response
            .into_body()
            .into_reader()
            .take(MAX_ARTWORK_BYTES + 1)
            .read_to_end(&mut bytes)
            .map_err(|_| ApiError::Offline)?;
        Ok(bytes)
    }
}

/// Downloads the artwork for a validated thumbnail URL from [`metadata`]. The
/// type comes from the image signature, never from a header or the URL.
pub fn artwork(fetcher: &impl ArtworkFetcher, thumbnail: &str) -> Result<Artwork, ApiError> {
    let url = thumbnail_url(thumbnail)
        .and_then(|valid| Url::parse(&valid).ok())
        .ok_or(ApiError::Decode)?;
    typed_artwork(fetcher.fetch_artwork(&url)?)
}

/// Downloaded bytes as an image, by their signature.
pub(crate) fn typed_artwork(bytes: Vec<u8>) -> Result<Artwork, ApiError> {
    if bytes.is_empty() || bytes.len() as u64 > MAX_ARTWORK_BYTES {
        return Err(ApiError::Decode);
    }
    let kind = if bytes.starts_with(&[0xff, 0xd8, 0xff]) {
        ArtworkKind::Jpeg
    } else if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        ArtworkKind::Png
    } else {
        return Err(ApiError::Decode);
    };
    Ok(Artwork { kind, bytes })
}

pub fn metadata(fetcher: &impl OEmbedFetcher, permalink: &Permalink) -> Result<Metadata, ApiError> {
    let mut url = Url::parse("https://soundcloud.com/oembed").expect("static oEmbed URL");
    url.query_pairs_mut()
        .append_pair("format", "json")
        .append_pair("url", permalink.as_str());
    let bytes = fetcher.fetch(&url)?;
    if bytes.len() as u64 > MAX_RESPONSE_BYTES {
        return Err(ApiError::Decode);
    }
    // Keep literal credit text and validate the optional artwork URL.
    #[derive(Deserialize)]
    struct Response {
        title: PlainText,
        author_name: PlainText,
        thumbnail_url: Option<String>,
    }
    let response: Response = serde_json::from_slice(&bytes).map_err(|_| ApiError::Decode)?;
    if response.title.as_str().is_empty() || response.author_name.as_str().is_empty() {
        return Err(ApiError::Decode);
    }
    let title = strip_author_suffix(&response.title, response.author_name.as_str());
    Ok(Metadata {
        title,
        author: response.author_name,
        thumbnail_url: response.thumbnail_url.as_deref().and_then(thumbnail_url),
    })
}

/// The same artwork check for a picture the official widget names for a playlist song: only a public `i<n>.sndcdn.com`
/// address passes, so nothing else is ever fetched.
pub fn public_thumbnail(value: &str) -> Option<String> {
    thumbnail_url(value)
}

/// SoundCloud oEmbed often returns `"<title> by <author_name>"` while also returning
/// `author_name` separately. Strip that exact trailing suffix when something remains.
fn strip_author_suffix(title: &PlainText, author: &str) -> PlainText {
    let suffix = format!(" by {author}");
    if let Some(prefix) = title.as_str().strip_suffix(&suffix) {
        let trimmed = prefix.trim_end();
        if !trimmed.is_empty() {
            return PlainText::sanitize(trimmed);
        }
    }
    title.clone()
}

// Only a public SoundCloud artwork URL is kept. The host fetches it with
// [`artwork`] for the local art route; the page never sees a remote URL, and no
// embed markup is forwarded.
fn thumbnail_url(value: &str) -> Option<String> {
    if value.len() > 512 {
        return None;
    }
    let url = Url::parse(value).ok()?;
    let domain = url.host_str()?.strip_suffix(".sndcdn.com")?;
    let edge = domain.strip_prefix('i')?;
    (url.scheme() == "https"
        && !edge.is_empty()
        && edge.bytes().all(|b| b.is_ascii_digit())
        && url.port().is_none()
        && url.username().is_empty()
        && url.password().is_none()
        && url.query().is_none()
        && url.fragment().is_none())
    .then(|| url.to_string())
}

/// The picture to show for a search result, from the artwork address SoundCloud lists on the track: the same host rule as
/// [`metadata`], and 300 px instead of the 100 px the listed `-large` form holds, which is too small for a result card.
pub fn cover_url(listed: &str) -> Option<String> {
    sized_url(listed, "t300x300")
}

/// [`cover_url`] at 500 px, for the large pictures of an artist or release page.
pub fn large_cover_url(listed: &str) -> Option<String> {
    sized_url(listed, "t500x500")
}

/// The banner across a profile, 2480 by 520 px. The `-original` form SoundCloud lists is as large as it was uploaded.
pub fn banner_url(listed: &str) -> Option<String> {
    let url = thumbnail_url(listed)?;
    Url::parse(&url).ok()?.path().strip_prefix("/visuals-")?;
    let sized = ["jpg", "png"].into_iter().find_map(|extension| {
        let name = url.strip_suffix(&format!("-original.{extension}"))?;
        Some(format!("{name}-t2480x520.{extension}"))
    });
    Some(sized.unwrap_or(url))
}

fn sized_url(listed: &str, size: &str) -> Option<String> {
    let url = thumbnail_url(listed)?;
    let larger = ["jpg", "png"].into_iter().find_map(|extension| {
        let name = url.strip_suffix(&format!("-large.{extension}"))?;
        Some(format!("{name}-{size}.{extension}"))
    });
    Some(larger.unwrap_or(url))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_search_cover_is_the_300_px_picture_from_sndcdn_only() {
        for (listed, cover) in [
            (
                "https://i1.sndcdn.com/artworks-Bj0-u2GPCg-large.jpg",
                "https://i1.sndcdn.com/artworks-Bj0-u2GPCg-t300x300.jpg",
            ),
            (
                "https://i1.sndcdn.com/artworks-Xas-TGmd2A-large.png",
                "https://i1.sndcdn.com/artworks-Xas-TGmd2A-t300x300.png",
            ),
            (
                "https://i1.sndcdn.com/artworks-mix-t500x500.jpg",
                "https://i1.sndcdn.com/artworks-mix-t500x500.jpg",
            ),
        ] {
            assert_eq!(cover_url(listed).as_deref(), Some(cover));
        }
        for refused in [
            "http://i1.sndcdn.com/artworks-a-large.jpg",
            "https://evil.test/artworks-a-large.jpg",
            "https://i1.sndcdn.com.evil.test/artworks-a-large.jpg",
            "https://cf-media.sndcdn.com/a-large.jpg",
            "https://i1.sndcdn.com/artworks-a-large.jpg?next=1",
            "https://user@i1.sndcdn.com/artworks-a-large.jpg",
            "https://soundcloud.com/images/fb_placeholder.png",
            "",
        ] {
            assert_eq!(cover_url(refused), None, "{refused}");
            assert_eq!(large_cover_url(refused), None, "{refused}");
        }
        assert_eq!(
            large_cover_url("https://i1.sndcdn.com/avatars-a-large.jpg").as_deref(),
            Some("https://i1.sndcdn.com/avatars-a-t500x500.jpg")
        );
    }

    struct Response(Vec<u8>);
    impl OEmbedFetcher for Response {
        fn fetch(&self, url: &Url) -> Result<Vec<u8>, ApiError> {
            assert_eq!(
                url.as_str(),
                "https://soundcloud.com/oembed?format=json&url=https%3A%2F%2Fsoundcloud.com%2Fartist%2Fsets%2Flist"
            );
            Ok(self.0.clone())
        }
    }

    #[test]
    fn maps_literal_metadata_and_discards_default_embed_markup() {
        let permalink = Permalink::parse("https://www.soundcloud.com/artist/sets/list").unwrap();
        let response = Response(br#"{"title":" <mix> ","author_name":"A\u0000B","html":"<iframe src='https://example.test/'>","thumbnail_url":"file:///secret"}"#.to_vec());
        let result = metadata(&response, &permalink).unwrap();
        assert_eq!(result.title.as_str(), "<mix>");
        assert_eq!(result.author.as_str(), "AB");
        assert_eq!(result.thumbnail_url, None);
        let with_art = Response(br#"{"title":"Mix","author_name":"Artist","thumbnail_url":"https://i1.sndcdn.com/artworks-mix.jpg"}"#.to_vec());
        assert_eq!(
            metadata(&with_art, &permalink)
                .unwrap()
                .thumbnail_url
                .as_deref(),
            Some("https://i1.sndcdn.com/artworks-mix.jpg")
        );
    }

    #[test]
    fn strips_trailing_by_author_suffix_only_on_exact_author_match() {
        let permalink = Permalink::parse("https://soundcloud.com/artist/sets/list").unwrap();
        let repeated =
            Response(br#"{"title":"Screaming by inoqx","author_name":"inoqx"}"#.to_vec());
        assert_eq!(
            metadata(&repeated, &permalink).unwrap().title.as_str(),
            "Screaming"
        );

        let trailing_space =
            Response(br#"{"title":"Screaming   by inoqx","author_name":"inoqx"}"#.to_vec());
        assert_eq!(
            metadata(&trailing_space, &permalink)
                .unwrap()
                .title
                .as_str(),
            "Screaming"
        );

        let different_name =
            Response(br#"{"title":"Screaming by someone else","author_name":"inoqx"}"#.to_vec());
        assert_eq!(
            metadata(&different_name, &permalink)
                .unwrap()
                .title
                .as_str(),
            "Screaming by someone else"
        );

        let only_by_author = Response(br#"{"title":"by inoqx","author_name":"inoqx"}"#.to_vec());
        assert_eq!(
            metadata(&only_by_author, &permalink)
                .unwrap()
                .title
                .as_str(),
            "by inoqx"
        );
    }

    struct Image(Vec<u8>);
    impl ArtworkFetcher for Image {
        fn fetch_artwork(&self, url: &Url) -> Result<Vec<u8>, ApiError> {
            assert_eq!(url.as_str(), "https://i1.sndcdn.com/artworks-mix.jpg");
            Ok(self.0.clone())
        }
    }

    #[test]
    fn artwork_takes_its_type_from_the_signature_and_only_from_sndcdn() {
        let jpeg = [&[0xff, 0xd8, 0xff, 0xe0][..], b"rest"].concat();
        let png = [&b"\x89PNG\r\n\x1a\n"[..], b"rest"].concat();
        let url = "https://i1.sndcdn.com/artworks-mix.jpg";
        assert_eq!(
            artwork(&Image(jpeg.clone()), url).unwrap(),
            Artwork {
                kind: ArtworkKind::Jpeg,
                bytes: jpeg
            }
        );
        assert_eq!(artwork(&Image(png), url).unwrap().kind, ArtworkKind::Png);
        for bad in [
            Vec::new(),
            b"<svg onload=alert(1)>".to_vec(),
            b"GIF89a".to_vec(),
            [&[0xff, 0xd8, 0xff][..], &vec![0; 512 * 1024]].concat(),
        ] {
            assert_eq!(artwork(&Image(bad), url), Err(ApiError::Decode));
        }
        for remote in [
            "https://example.test/artworks-mix.jpg",
            "http://i1.sndcdn.com/artworks-mix.jpg",
            "https://i1.sndcdn.com/artworks-mix.jpg?x=1",
            "file:///secret",
        ] {
            assert_eq!(
                artwork(&Image(b"never fetched".to_vec()), remote),
                Err(ApiError::Decode)
            );
        }
    }

    #[test]
    fn rejects_oversize_and_missing_or_empty_credits() {
        let permalink = Permalink::parse("https://soundcloud.com/artist/sets/list").unwrap();
        for invalid in [
            vec![b' '; 64 * 1024 + 1],
            br#"{"title":"Track"}"#.to_vec(),
            br#"{"title":" ","author_name":"Artist"}"#.to_vec(),
        ] {
            assert_eq!(
                metadata(&Response(invalid), &permalink),
                Err(ApiError::Decode)
            );
        }
    }
}
