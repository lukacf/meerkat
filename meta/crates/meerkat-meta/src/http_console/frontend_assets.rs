//! Only the two immutable application files have another representation.
//! The HTML can be rewritten by a host. It and all live data stay untouched.
use axum::http::{HeaderMap, HeaderValue, header};
use axum::response::{IntoResponse, Response};

// Build both encodings from the same input. Even a gateway's first page
// can use gzip without a blocking task or a process-wide heap cache.
const JS: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/console-app.js.gz"));
const CSS: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/console-app.css.gz"));

fn serve(headers: &HeaderMap, mut response: Response, gzip: &'static [u8]) -> Response {
    response
        .headers_mut()
        .append(header::VARY, HeaderValue::from_static("Accept-Encoding"));
    match select_encoding(headers) {
        Encoding::Gzip => {
            *response.body_mut() = gzip.into();
            response
                .headers_mut()
                .insert(header::CONTENT_ENCODING, HeaderValue::from_static("gzip"));
        }
        Encoding::Identity => {}
        Encoding::NotAcceptable => {
            *response.status_mut() = axum::http::StatusCode::NOT_ACCEPTABLE;
            *response.body_mut() = axum::body::Body::empty();
            response.headers_mut().remove(header::CONTENT_TYPE);
        }
    }
    response
}

#[derive(Debug, PartialEq, Eq)]
enum Encoding {
    Gzip,
    Identity,
    NotAcceptable,
}

// RFC 9110 quality values are in [0, 1] with at most three fractional digits.
// Keep them in thousandths so exclusions and ties are exact.
fn quality(parameter: &str) -> Option<u16> {
    let (name, value) = parameter.split_once('=')?;
    if !name.trim().eq_ignore_ascii_case("q") {
        return None;
    }
    let value = value.trim();
    let (whole, fraction) = value.split_once('.').unwrap_or((value, ""));
    if fraction.len() > 3 || !fraction.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    match whole {
        "1" if fraction.bytes().all(|byte| byte == b'0') => Some(1000),
        "0" => Some(
            fraction
                .bytes()
                .zip([100, 10, 1])
                .map(|(digit, place)| u16::from(digit - b'0') * place)
                .sum(),
        ),
        _ => None,
    }
}

fn select_encoding(headers: &HeaderMap) -> Encoding {
    let mut gzip = None;
    let mut identity = None;
    let mut wildcard = None;
    let mut single_gzip = false;
    for value in headers.get_all(header::ACCEPT_ENCODING) {
        let Ok(list) = value.to_str() else {
            continue;
        };
        for part in list.split(',') {
            let (coding, weight) = match part.split_once(';') {
                Some((coding, parameter)) => {
                    let Some(weight) = quality(parameter) else {
                        continue;
                    };
                    (coding.trim(), weight)
                }
                None => (part.trim(), 1000),
            };
            let target = if coding.eq_ignore_ascii_case("gzip") {
                single_gzip = gzip.is_none();
                &mut gzip
            } else if coding.eq_ignore_ascii_case("identity") {
                &mut identity
            } else if coding == "*" {
                &mut wildcard
            } else {
                continue;
            };
            // A repeated token must never undo an explicit exclusion.
            *target = Some(weight.min(target.unwrap_or(1000)));
        }
    }
    // Identity is acceptable by default unless excluded by identity or
    // an unmatched *;q=0. Keep the explicit single gzip preference on ties.
    let identity = identity.unwrap_or(if wildcard == Some(0) { 0 } else { 1000 });
    let gzip = gzip.or(wildcard).unwrap_or(0);
    if gzip == 0 && identity == 0 {
        Encoding::NotAcceptable
    } else if gzip > identity || (gzip == identity && single_gzip) {
        Encoding::Gzip
    } else {
        Encoding::Identity
    }
}

pub(super) async fn js(headers: HeaderMap) -> Response {
    serve(
        &headers,
        super::console_frontend_app_js_handler()
            .await
            .into_response(),
        JS,
    )
}

pub(super) async fn css(headers: HeaderMap) -> Response {
    serve(
        &headers,
        super::console_frontend_app_css_handler()
            .await
            .into_response(),
        CSS,
    )
}

#[cfg(test)]
#[cfg(any(not(feature = "unit-split"), feature = "unit-part-1"))]
#[allow(clippy::expect_used)]
mod tests {
    use super::super::{CONSOLE_FRONTEND_APP_CSS, CONSOLE_FRONTEND_APP_JS};
    use super::*;
    use axum::body::{Body, to_bytes};
    use axum::http::{Request, StatusCode};
    use flate2::read::GzDecoder;
    use std::io::Read;
    use tower::ServiceExt;

    #[test]
    fn encoding_preferences_span_headers_and_respect_exclusions() {
        use Encoding::{Gzip, Identity, NotAcceptable};
        for (values, accept) in [
            (&[][..], Identity),
            (&["*"], Identity),
            (&["identity, br, x-gzip"], Identity),
            (&["gzip;q=0"], Identity),
            (&["gzip", "br, gzip;q=0"], Identity),
            (&["gzip, gzip"], Identity),
            (&["gzip;q=0.3, identity;q=1.0"], Identity),
            (&["gzip"], Gzip),
            (&["deflate", "  GZip , br"], Gzip),
            (&["gzip;q=0.001", "identity;q=0"], Gzip),
            (&["identity;q=0, GZIP; Q=1.000"], Gzip),
            (&["identity;q=0", "*;q=0.8"], Gzip),
            (&["*;q=0, identity;q=0.001"], Identity),
            (&["gzip;q=0", "identity;q=0", "*"], NotAcceptable),
            (&["gzip;q=0.1", "gzip;q=0", "identity;q=0"], NotAcceptable),
            (&["gzip;q=1.1"], Identity),
            (&["gzip;q=0.0001"], Identity),
            (&["gzip;q=bogus"], Identity),
            (&["identity;q=bogus"], Identity),
            (&["gzip;q=0.2, identity;q=0.2"], Gzip),
            (&["gzip;q=0.2, gzip;q=1, identity;q=0.8"], Identity),
            (&["gzip, gzip, identity;q=0"], Gzip),
            (&["gzip;q=0, *;q=0.8, identity;q=0"], NotAcceptable),
        ] {
            let mut headers = HeaderMap::new();
            for value in values {
                headers.append(header::ACCEPT_ENCODING, HeaderValue::from_static(value));
            }
            assert_eq!(select_encoding(&headers), accept, "{values:?}");
        }
    }

    async fn get(path: &str, offer: &str) -> Response {
        super::super::console_frontend_router()
            .oneshot(
                Request::get(path)
                    .header(header::ACCEPT_ENCODING, offer)
                    .body(Body::empty())
                    .expect("valid request"),
            )
            .await
            .expect("static asset route")
    }

    #[tokio::test]
    async fn excluded_representations_return_no_asset() {
        for path in [
            "/console/assets/console-app.js",
            "/console/assets/console-app.css",
        ] {
            for offer in [
                "gzip;q=0, identity;q=0",
                "*;q=0",
                "br, identity;q=0",
                "gzip;q=0, *;q=0",
            ] {
                let response = get(path, offer).await;
                assert_eq!(response.status(), StatusCode::NOT_ACCEPTABLE, "{offer}");
                assert_eq!(response.headers()[header::VARY], "Accept-Encoding");
                assert_eq!(response.headers()[header::CACHE_CONTROL], "no-store");
                assert!(!response.headers().contains_key(header::CONTENT_ENCODING));
                assert!(
                    to_bytes(response.into_body(), 0)
                        .await
                        .expect("empty error body")
                        .is_empty()
                );
            }
        }
    }

    #[tokio::test]
    async fn encoded_assets_preserve_bytes_headers_and_identity_fallback() {
        for (asset, path, mime) in [
            (
                CONSOLE_FRONTEND_APP_JS,
                "/console/assets/console-app.js?v=1",
                "application/javascript",
            ),
            (
                CONSOLE_FRONTEND_APP_CSS,
                "/console/assets/console-app.css?v=1",
                "text/css",
            ),
        ] {
            for (offer, compressed) in [
                ("gzip, deflate, br", true),
                ("identity", false),
                ("gzip;q=0", false),
                ("gzip, identity;q=0", true),
                ("gzip;q=0.3, identity;q=0.2", true),
                ("gzip;q=0.3, identity;q=0.8", false),
                ("gzip;q=0.2, *;q=0", true),
                ("gzip;q=0, *;q=1", false),
                ("identity;q=0, *;q=0.4", true),
            ] {
                let response = get(path, offer).await;
                assert_eq!(response.status(), StatusCode::OK);
                let headers = response.headers();
                assert_eq!(headers[header::CACHE_CONTROL], "no-store");
                assert_eq!(headers[header::VARY], "Accept-Encoding");
                assert_eq!(
                    headers[header::CONTENT_TYPE],
                    format!("{mime}; charset=utf-8")
                );
                let length = headers[header::CONTENT_LENGTH]
                    .to_str()
                    .expect("ASCII length")
                    .parse::<usize>()
                    .expect("length");
                let coding = headers.get(header::CONTENT_ENCODING).cloned();
                let bytes = to_bytes(response.into_body(), asset.len())
                    .await
                    .expect("bounded asset");
                assert_eq!(bytes.len(), length);
                if compressed {
                    assert_eq!(coding, Some(HeaderValue::from_static("gzip")));
                    assert!(bytes.len() < asset.len());
                    let mut decoded = Vec::new();
                    GzDecoder::new(bytes.as_ref())
                        .read_to_end(&mut decoded)
                        .expect("valid gzip");
                    assert!(
                        decoded == asset.as_bytes(),
                        "decoded gzip mismatch for {path}"
                    );
                } else {
                    assert_eq!(coding, None);
                    assert!(
                        bytes.as_ref() == asset.as_bytes(),
                        "identity mismatch for {path}"
                    );
                }
            }
        }
        let page = get("/console", "gzip").await;
        assert!(!page.headers().contains_key(header::CONTENT_ENCODING));
        assert_eq!(
            page.headers()[header::CONTENT_SECURITY_POLICY],
            "frame-ancestors 'self'"
        );
    }
}
