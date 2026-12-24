//! Security response headers (SECURITY.md SEC-004).
//!
//! Nothing upstream adds them — Caddy only gates on `X-Origin-Verify` and the
//! CloudFront distribution has no response-headers policy — so the app, which
//! owns the markup, sets them on every response.
//!
//! There are two Content-Security-Policies and neither allows a script, because
//! the site has none (SECURITY.md SEC-057). A page may load its stylesheet, its
//! images and its fonts. Everything else — assets, redirects and the crawler
//! endpoints — is not a document and may load nothing.

use axum::extract::Request;
use axum::http::{HeaderName, HeaderValue, header};
use axum::middleware::Next;
use axum::response::Response;

use crate::markup::is_page;

/// Enforced. To observe without blocking, switch to
/// `content-security-policy-report-only`: violations then only show in the
/// browser console, and pages behave as if there were no policy.
pub const CSP_HEADER: HeaderName = HeaderName::from_static("content-security-policy");

/// What a rendered page gets.
///
/// - No `script-src`, so `default-src 'none'` refuses every script, inline ones
///   included. The JSON-LD `<script type="application/ld+json">` blocks are
///   data: a browser never runs them, and no policy applies to them.
/// - The stylesheet comes from this server, the fonts from the CDN, and the
///   images from either.
/// - `frame-ancestors 'none'` is `X-Frame-Options: DENY` for browsers that
///   understand CSP 2. `base-uri` and `form-action` do not fall back to
///   `default-src`; the site has neither `<base>` nor forms.
const PAGE_CSP: HeaderValue = HeaderValue::from_static(
    "default-src 'none'; \
     style-src 'self'; \
     img-src 'self' https://cdn.kenesparta.dev; \
     font-src https://cdn.kenesparta.dev; \
     base-uri 'none'; \
     form-action 'none'; \
     frame-ancestors 'none'",
);

/// What every other response gets: nothing at all.
const FALLBACK_CSP: HeaderValue =
    HeaderValue::from_static("default-src 'none'; frame-ancestors 'none'");

/// Set on every response. HSTS is belt-and-braces — `.dev` is on the browser
/// preload list, so plaintext is refused anyway — and is ignored over plain
/// HTTP, which is what local dev uses.
const STATIC_HEADERS: [(HeaderName, HeaderValue); 6] = [
    (
        header::STRICT_TRANSPORT_SECURITY,
        HeaderValue::from_static("max-age=63072000; includeSubDomains; preload"),
    ),
    (
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    ),
    (header::X_FRAME_OPTIONS, HeaderValue::from_static("DENY")),
    (
        header::REFERRER_POLICY,
        HeaderValue::from_static("strict-origin-when-cross-origin"),
    ),
    (
        HeaderName::from_static("permissions-policy"),
        HeaderValue::from_static("camera=(), microphone=(), geolocation=(), payment=()"),
    ),
    (
        HeaderName::from_static("cross-origin-opener-policy"),
        HeaderValue::from_static("same-origin"),
    ),
];

/// Middleware: the static headers and a policy on every response. Mount it
/// outside the redirect and rewrite middlewares so their responses get the
/// headers too.
pub async fn headers(request: Request, next: Next) -> Response {
    let mut response = next.run(request).await;
    let headers = response.headers_mut();
    for (name, value) in STATIC_HEADERS {
        headers.insert(name, value);
    }
    let policy = if is_page(headers) {
        PAGE_CSP
    } else {
        FALLBACK_CSP
    };
    headers.insert(CSP_HEADER, policy);
    response
}

#[cfg(test)]
mod tests {
    use super::PAGE_CSP;
    use crate::app::constants::BUCKET_URL;

    #[test]
    fn the_page_policy_allows_no_script_and_nothing_inline() {
        let policy = PAGE_CSP;
        let directives: Vec<&str> = policy.to_str().expect("ascii").split("; ").collect();
        assert_eq!(
            directives,
            [
                "default-src 'none'",
                "style-src 'self'",
                &format!("img-src 'self' {BUCKET_URL}"),
                &format!("font-src {BUCKET_URL}"),
                "base-uri 'none'",
                "form-action 'none'",
                "frame-ancestors 'none'",
            ]
        );
    }
}
