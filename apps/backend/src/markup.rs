//! Makes a rendered page plain HTML.
//!
//! Leptos writes its pages for a client that takes them over in the browser. It
//! leaves an empty comment wherever a component renders nothing, and it appends
//! scripts after `</html>` with the server's data. This site ships no client
//! (SECURITY.md SEC-057), and Leptos has no switch for either, so [`plain_html`]
//! takes both out of the finished page.

use axum::body::{Body, to_bytes};
use axum::extract::Request;
use axum::http::header::{CONTENT_ENCODING, CONTENT_LENGTH, CONTENT_TYPE};
use axum::http::{HeaderMap, StatusCode};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};

/// What Leptos writes where a component renders nothing. Only these exact texts
/// go: any other comment belongs to the author of a post. Text and attributes
/// never hold them, because Leptos escapes `<` there.
const PLACEHOLDERS: [&str; 2] = ["<!>", "<!--<() />-->"];

/// Whether a response is a page. Nothing but the rendered pages is HTML here.
pub fn is_page(headers: &HeaderMap) -> bool {
    headers
        .get(CONTENT_TYPE)
        .is_some_and(|value| value.as_bytes().starts_with(b"text/html"))
}

/// Middleware: cleans every page and leaves the other responses alone. Mount it
/// inside the compression, which has to see the finished page. The page is read
/// whole, so it goes out with its length, and a failure halfway is a 500.
pub async fn plain_html(request: Request, next: Next) -> Response {
    let response = next.run(request).await;
    if !is_page(response.headers()) || response.headers().contains_key(CONTENT_ENCODING) {
        return response;
    }

    let (mut parts, body) = response.into_parts();
    let page = match to_bytes(body, usize::MAX).await {
        Ok(page) => page,
        Err(error) => {
            tracing::error!(error = %error, "rendering a page failed");
            return StatusCode::INTERNAL_SERVER_ERROR.into_response();
        }
    };
    let body = match std::str::from_utf8(&page) {
        Ok(html) => Body::from(clean(html)),
        Err(_) => Body::from(page),
    };
    // The length of the page as Leptos wrote it, if anything declared one.
    parts.headers.remove(CONTENT_LENGTH);
    Response::from_parts(parts, body)
}

/// The page up to its last `</html>`, without the placeholders. The last one is
/// the page's own, even when a post holds another: Leptos escapes every `<` in
/// the scripts that it appends.
fn clean(html: &str) -> String {
    const END: &str = "</html>";
    let end = html.rfind(END).map_or(html.len(), |at| at + END.len());
    PLACEHOLDERS
        .iter()
        .fold(html[..end].to_owned(), |page, placeholder| {
            page.replace(placeholder, "")
        })
}

#[cfg(test)]
mod tests {
    use super::clean;

    #[test]
    fn the_placeholders_and_the_trailing_scripts_go() {
        assert_eq!(
            clean("<html><body><!><p>a</p><!--<() />--></body></html><script>x=[];</script>"),
            "<html><body><p>a</p></body></html>"
        );
    }

    #[test]
    fn what_an_author_wrote_stays() {
        let page = "<html><!-- note --><!----><p>&lt;!&gt; </html> b</p></html>";
        assert_eq!(clean(page), page);
        assert_eq!(clean("no document"), "no document");
    }
}
