//! Logging: structured JSON events on stdout.
//!
//! Both bins (server and ingest) call [`init`] before anything else. In
//! production `docker logs` ships to CloudWatch (personal-infra AD-11), so
//! lines are JSON — one object per line, event fields flattened to the top
//! level — and Logs Insights discovers the fields without any parser config.
//!
//! [`access_log`] is the per-request half: one INFO event per page request
//! with the viewer's IP and geolocation. Those come from CloudFront
//! (personal-infra AD-12): a viewer-request CloudFront Function injects
//! `true-client-ip`, and the distribution's cache policy forwards the
//! `CloudFront-Viewer-*` geo headers. Locally none of them exist and the
//! fields are omitted.

use std::time::Instant;

use axum::extract::Request;
use axum::http::HeaderMap;
use axum::middleware::Next;
use axum::response::Response;
use tracing_subscriber::filter::{EnvFilter, LevelFilter, Targets};
use tracing_subscriber::prelude::*;

/// The AWS SDK's crates, capped at `warn` whatever `RUST_LOG` says: at `info`
/// `aws-config` logs the credentials it loaded — access key id and account id
/// (SECURITY.md SEC-025). Credentials never belong in a log, debugging included.
/// `Targets` matches by prefix, so a crate the SDK adds later is capped too.
const AWS_SDK_TARGETS: &str = "aws_";

/// Install the global JSON subscriber. `RUST_LOG` filters; `info` when unset.
pub fn init() {
    let filter = EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info"));
    let ceiling = Targets::new()
        .with_default(LevelFilter::TRACE)
        .with_target(AWS_SDK_TARGETS, LevelFilter::WARN);
    tracing_subscriber::registry()
        .with(filter)
        .with(ceiling)
        .with(tracing_subscriber::fmt::layer().json().flatten_event(true))
        .init();
}

/// The most of one client-controlled value that a log event keeps, in bytes.
/// CloudWatch bills by volume, and JSON writes a control character as six bytes
/// (SECURITY.md SEC-042).
const MAX_FIELD_BYTES: usize = 512;

/// `value` cut to [`MAX_FIELD_BYTES`] on a character boundary.
fn clip(value: &str) -> &str {
    &value[..value.floor_char_boundary(MAX_FIELD_BYTES)]
}

/// Access log: one INFO event per request, after the response is produced.
///
/// Mounted outermost, before [`crate::seo::rewrite_markdown_suffix`], so
/// `path` is the public URI (`/blog/<slug>.md`), not the internal rewrite.
pub async fn access_log(request: Request, next: Next) -> Response {
    let path = request.uri().path().to_string();
    // Asset fetches (css/js/wasm accompany every page view) would triple the
    // volume for zero information about who is reading what.
    if path.starts_with("/pkg/") || path == "/favicon.ico" {
        return next.run(request).await;
    }

    let method = request.method().to_string();
    let headers = request.headers();
    let client_ip = header(headers, "true-client-ip");
    let country = header(headers, "cloudfront-viewer-country");
    let region = header(headers, "cloudfront-viewer-country-region-name");
    let city = header(headers, "cloudfront-viewer-city");
    let user_agent = header(headers, "user-agent");
    let referer = headers
        .get("referer")
        .and_then(|value| value.to_str().ok())
        .and_then(|raw| url::Url::parse(raw).ok())
        .filter(|url| matches!(url.scheme(), "http" | "https"))
        .map(|url| url.origin().ascii_serialization());

    let started = Instant::now();
    let response = next.run(request).await;

    let verified = crate::origin_gate::verified(&response);
    tracing::info!(
        client_ip = verified.then_some(client_ip.as_str()),
        country = verified.then_some(country.as_str()),
        region = verified.then_some(region.as_str()),
        city = verified.then_some(city.as_str()),
        method = clip(&method),
        path = clip(&path),
        status = response.status().as_u16(),
        latency_ms = started.elapsed().as_millis() as u64,
        user_agent = %user_agent,
        referer = clip(referer.as_deref().unwrap_or("-")),
        "request"
    );

    response
}

/// Header value or `"-"`, percent-decoded: CloudFront encodes non-ASCII
/// header values per RFC 3986 ("S%C3%A3o%20Paulo"), which would otherwise
/// land verbatim in the logs. Clipped after decoding, so the limit applies to
/// what is written.
fn header(headers: &HeaderMap, name: &str) -> String {
    headers
        .get(name)
        .and_then(|v| v.to_str().ok())
        .map(|raw| clip(&percent_decode(raw)).to_owned())
        .unwrap_or_else(|| "-".to_string())
}

fn percent_decode(raw: &str) -> String {
    let mut bytes = Vec::with_capacity(raw.len());
    let mut rest = raw.bytes();
    while let Some(byte) = rest.next() {
        if byte != b'%' {
            bytes.push(byte);
            continue;
        }
        // A '%' not followed by two hex digits is kept verbatim: header
        // values are not guaranteed to be well-formed encodings.
        let pair = [rest.next(), rest.next()];
        match pair {
            [Some(hi), Some(lo)] => {
                match (char::from(hi).to_digit(16), char::from(lo).to_digit(16)) {
                    (Some(hi), Some(lo)) => bytes.push((hi * 16 + lo) as u8),
                    _ => bytes.extend([b'%', hi, lo]),
                }
            }
            [Some(hi), None] => bytes.extend([b'%', hi]),
            _ => bytes.push(b'%'),
        }
    }
    String::from_utf8_lossy(&bytes).into_owned()
}

#[cfg(test)]
mod tests {
    use super::{clip, percent_decode};

    #[test]
    fn clips_on_a_character_boundary() {
        assert_eq!(clip("short"), "short");
        assert_eq!(clip(&"a".repeat(600)).len(), 512);
        assert_eq!(clip(&format!("{}é", "a".repeat(511))).len(), 511);
    }

    #[test]
    fn decodes_cloudfront_encoded_values() {
        assert_eq!(percent_decode("S%C3%A3o%20Paulo"), "São Paulo");
        assert_eq!(percent_decode("Lima"), "Lima");
        assert_eq!(percent_decode("50%"), "50%");
        assert_eq!(percent_decode("bad%2"), "bad%2");
    }
}
