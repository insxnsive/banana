//! Puts the answers of `config` and `art` to the page's requests into wry's response type. Only builds for Windows and
//! macOS have wry, so only they have this module.

use crate::{art, config};
use std::borrow::Cow;

pub fn ui_response(
    (status, headers, body): (u16, config::UiHeaders, Cow<'static, [u8]>),
) -> wry::http::Response<Cow<'static, [u8]>> {
    let mut response = wry::http::Response::builder().status(status);
    for &(name, value) in headers {
        response = response.header(name, value);
    }
    response.body(body).expect("static UI response is valid")
}

/// A motion clip, or a part of it. One that is not held gets the ordinary 404.
pub fn clip_response(clip: Option<art::ClipBody>) -> wry::http::Response<Cow<'static, [u8]>> {
    let Some(clip) = clip else {
        return ui_response(art::response_parts("GET", art::MEDIA_PREFIX, None));
    };
    let mut response = wry::http::Response::builder()
        .status(clip.status)
        .header("Content-Type", "video/mp4")
        .header("X-Content-Type-Options", "nosniff")
        .header("Cache-Control", "no-store")
        .header("Accept-Ranges", "bytes");
    if let Some(range) = &clip.range {
        response = response.header("Content-Range", range);
    }
    response
        .body(Cow::Owned(clip.bytes))
        .expect("clip response is valid")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The response's headers as the web view gets them, in alphabetical order.
    fn sent(response: &wry::http::Response<Cow<'static, [u8]>>) -> Vec<(String, String)> {
        let mut sent: Vec<_> = response
            .headers()
            .iter()
            .map(|(name, value)| (name.to_string(), value.to_str().unwrap().to_owned()))
            .collect();
        sent.sort();
        sent
    }

    fn expected(headers: &[(&str, &str)]) -> Vec<(String, String)> {
        let mut expected: Vec<_> = headers
            .iter()
            .map(|(name, value)| (name.to_lowercase(), (*value).to_owned()))
            .collect();
        expected.sort();
        expected
    }

    #[test]
    fn a_ui_response_carries_the_status_the_headers_and_the_body_it_was_given() {
        let (status, headers, body) = config::serve_ui_asset("GET", config::INITIAL_URL);
        assert_eq!(status, 200);
        let page = ui_response((status, headers, Cow::Borrowed(body)));
        assert_eq!(page.status(), 200);
        assert_eq!(sent(&page), expected(headers));
        // The page's one policy travels only as a header.
        assert_eq!(
            page.headers()["Content-Security-Policy"],
            config::CSP_HEADER
        );
        assert_eq!(&page.body()[..], body);

        let missing = ui_response((404, &[("Cache-Control", "no-store")], Cow::Borrowed(b"")));
        assert_eq!(missing.status(), 404);
        assert_eq!(sent(&missing), expected(&[("Cache-Control", "no-store")]));
        assert!(missing.body().is_empty());
    }

    #[test]
    fn a_clip_response_is_a_seekable_video_and_a_missing_clip_is_the_ordinary_404() {
        const VIDEO: [(&str, &str); 4] = [
            ("Content-Type", "video/mp4"),
            ("X-Content-Type-Options", "nosniff"),
            ("Cache-Control", "no-store"),
            ("Accept-Ranges", "bytes"),
        ];
        let whole = clip_response(Some(art::serve_clip(b"0123456789", None)));
        assert_eq!(whole.status(), 200);
        assert_eq!(sent(&whole), expected(&VIDEO));
        assert_eq!(&whole.body()[..], b"0123456789");

        let part = clip_response(Some(art::serve_clip(b"0123456789", Some("bytes=2-4"))));
        assert_eq!(part.status(), 206);
        let mut headers = VIDEO.to_vec();
        headers.push(("Content-Range", "bytes 2-4/10"));
        assert_eq!(sent(&part), expected(&headers));
        assert_eq!(&part.body()[..], b"234");

        let (status, headers, body) = config::serve_ui_asset("GET", art::MEDIA_PREFIX);
        let missing = clip_response(None);
        assert_eq!((missing.status().as_u16(), status), (404, 404));
        assert_eq!(sent(&missing), expected(headers));
        assert_eq!(&missing.body()[..], body);
    }
}
