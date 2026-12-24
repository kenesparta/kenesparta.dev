//! HTTP wiring: server state and the complete router with its middleware stack.

use axum::Router;
use axum::extract::{FromRef, Request};
use axum::handler::Handler;
use axum::http::StatusCode;
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use leptos::prelude::LeptosOptions;
use leptos_axum::{AxumRouteListing, LeptosRoutes, generate_route_list};
use percent_encoding::percent_decode_str;
use tower_http::catch_panic::CatchPanicLayer;
use tower_http::compression::CompressionLayer;
use tower_http::limit::RequestBodyLimitLayer;
use tower_http::trace::TraceLayer;

use std::any::Any;
use std::sync::{Arc, LazyLock};

use crate::app::{App, shell};
use crate::composition::Container;
use crate::dsql::Refresher;
use crate::origin_gate::OriginGate;
use crate::{dsql, markup, origin_gate, security, seo, telemetry};

/// The largest request body the site accepts. No route reads one: this is the
/// limit for the day one does (SECURITY.md SEC-042).
const MAX_BODY_BYTES: usize = 16 * 1024;

/// Router state: Leptos options, the dependency container, the origin gate
/// and — on DSQL — the token refresher.
#[derive(Clone, FromRef)]
pub struct ServerState {
    pub leptos_options: LeptosOptions,
    pub container: Container,
    pub origin_gate: OriginGate,
    pub db_refresh: Option<Arc<Refresher>>,
}

/// Turns a panic in a handler into an empty 500 (SECURITY.md SEC-043). Without
/// it the connection closes with no response and no access-log event. It needs
/// unwinding: never set `panic = "abort"` in the server's profile.
fn catch_panics() -> CatchPanicLayer<fn(Box<dyn Any + Send>) -> Response> {
    // The panic hook has already written the message and its location.
    CatchPanicLayer::custom(|_| {
        tracing::error!("a request handler panicked");
        StatusCode::INTERNAL_SERVER_ERROR.into_response()
    })
}

/// Answers 400 to a URL that the router cannot decode (SECURITY.md SEC-043).
///
/// The locked `leptos_router` decodes route parameters and query values twice
/// and unwraps the result. Both rounds are strict for the path. For the query
/// the first one replaces invalid bytes, so `?q=caf%E9` is served and only a
/// doubly encoded byte panics. Remove this once `leptos_router` 0.8.13 or later
/// resolves: it handles these URLs, and this check also refuses a harmless
/// `?q=50%25ab`.
async fn refuse_undecodable_url(request: Request, next: Next) -> Response {
    let decodes = |text: &str| percent_decode_str(text).decode_utf8().is_ok();
    let path = percent_decode_str(request.uri().path()).decode_utf8();
    let query = percent_decode_str(request.uri().query().unwrap_or_default()).decode_utf8_lossy();
    if !path.is_ok_and(|path| decodes(&path)) || !decodes(&query) {
        return StatusCode::BAD_REQUEST.into_response();
    }
    next.run(request).await
}

/// The pages' routes, listed once per process. While Leptos lists them it stops
/// every resource in the process from loading, and a page that waited for one in
/// that moment would wait forever. The server lists them before it listens; the
/// tests build the app many times, in parallel with pages that render.
static ROUTES: LazyLock<Vec<AxumRouteListing>> = LazyLock::new(|| generate_route_list(App));

/// The whole application: the routes and Leptos pages, inside every middleware.
/// `main` binds it to a socket; tests drive it directly.
pub fn build_app(state: ServerState) -> Router {
    let origin_gate = state.origin_gate.clone();
    let db_refresh = state.db_refresh.clone();

    let router = Router::new()
        // Crawler endpoints (robots.txt is a static asset in public/).
        .route("/sitemap.xml", axum::routing::get(seo::sitemap))
        .route("/feed.xml", axum::routing::get(seo::feed))
        .route("/llms.txt", axum::routing::get(seo::llms_txt))
        // Publicly `/blog/{slug}.md`; the layer below rewrites it to this
        // internal path, which the router can actually express.
        .route("/blog-md/{slug}", axum::routing::get(seo::post_markdown))
        // Leptos pages, with the container in the reactive context.
        .leptos_routes_with_context(
            &state,
            ROUTES.clone(),
            {
                let container = state.container.clone();
                move || leptos::context::provide_context(container.clone())
            },
            {
                let options = state.leptos_options.clone();
                move || shell(options.clone())
            },
        )
        .fallback(
            leptos_axum::file_and_error_handler::<ServerState, _>(shell).layer(
                // Cache lifetimes for files read from disk, and nothing else:
                // a rendered page never passes through here (caching.rs).
                axum::middleware::from_fn_with_state(
                    state.leptos_options.clone(),
                    crate::caching::static_files,
                ),
            ),
        )
        // Inside the compression and around the 404 page above: what Leptos
        // leaves for a client in the browser comes out (SEC-057).
        .layer(axum::middleware::from_fn(markup::plain_html))
        .layer(CompressionLayer::new())
        // The DSQL token is renewed before any handler can open a connection
        // with a stale one (personal-infra G52). A no-op off DSQL.
        .layer(axum::middleware::from_fn_with_state(
            db_refresh,
            dsql::refresh,
        ))
        .with_state(state);
    with_middleware(router, origin_gate)
}

/// Every middleware that sees a request before it is routed, in order. Apart
/// from the routes so that a test can put a handler that panics inside it.
fn with_middleware(router: Router, origin_gate: OriginGate) -> Router {
    // The Markdown-variant rewrite has to run BEFORE routing, and
    // `Router::layer` runs after it (it wraps each matched route's service), by
    // which point `/blog/{slug}.md` has already matched the Leptos page route
    // and 404s. Wrapping the whole router as an outer fallback puts the rewrite
    // in front of the matcher.
    Router::new()
        .fallback_service(router)
        .layer(axum::middleware::from_fn(seo::rewrite_markdown_suffix))
        // Collapse trailing slashes before routing (outside the rewrite, so it
        // sees the public URI). `/blog/` would otherwise reach the context-less
        // error handler and, before this, panicked the worker inside the page's
        // query — a crafted URL must not take a thread down.
        .layer(axum::middleware::from_fn(seo::redirect_trailing_slash))
        // Before the redirect too, which would otherwise repeat a refused URL.
        .layer(axum::middleware::from_fn(refuse_undecodable_url))
        // Outside everything that can panic and inside the headers and the
        // logs, so the 500 carries the first and reaches the second.
        .layer(catch_panics())
        // Out here rather than on the router, so it covers every route that
        // anything adds.
        .layer(RequestBodyLimitLayer::new(MAX_BODY_BYTES))
        // Only requests that came through CloudFront get past here (SEC-025).
        // Outside the rewrites, so a refused request does no work; inside the
        // headers and the access log, so it is still logged and still carries
        // the security headers.
        .layer(axum::middleware::from_fn_with_state(
            origin_gate,
            origin_gate::check,
        ))
        // Security headers on every response, the redirects above included.
        .layer(axum::middleware::from_fn(security::headers))
        // Both outside the rewrite (added after it) so they see the public
        // URI, not the internal one. TraceLayer's per-request events are
        // DEBUG — quiet under the prod `info` filter, visible in dev — except
        // failures (5xx) at ERROR; it records no headers, so the CloudFront
        // origin-verify secret can never land in the logs. The access log is
        // outermost: one INFO event per page request with viewer IP + geo.
        .layer(TraceLayer::new_for_http().make_span_with(|request: &Request| {
            tracing::debug_span!("request", method = %request.method(), path = request.uri().path())
        }))
        .layer(axum::middleware::from_fn(telemetry::access_log))
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::time::Duration;

    use async_trait::async_trait;
    use axum::Router;
    use axum::body::{Body, Bytes};
    use axum::http::{HeaderMap, Request, StatusCode};
    use bc_blog::domain::model::{BlogPost, PostStatus};
    use bc_blog::domain::repository::{BlogRepository, RepositoryError};
    use leptos::prelude::LeptosOptions;
    use sqlx::postgres::PgPoolOptions;
    use tower::ServiceExt;

    use super::{ServerState, build_app, with_middleware};
    use crate::caching;
    use crate::composition::{Container, wire, wire_repository};
    use crate::origin_gate::OriginGate;
    use crate::security::CSP_HEADER;

    /// The real app over a pool that never connects: pages without data
    /// render normally, data routes fail fast with a 500.
    fn app() -> axum::Router {
        app_with_gate(OriginGate::disabled())
    }

    fn app_with_gate(origin_gate: OriginGate) -> axum::Router {
        app_with(origin_gate, "target/no-site")
    }

    fn app_with(origin_gate: OriginGate, site_root: &str) -> axum::Router {
        let pool = PgPoolOptions::new()
            .acquire_timeout(Duration::from_secs(1))
            .connect_lazy("postgres://nobody@127.0.0.1:1/none")
            .expect("lazy pool only parses the url");
        app_of(options(site_root), wire(pool), origin_gate)
    }

    /// What the LEPTOS_* variables of the image say, without the hashed name.
    fn options(site_root: &str) -> LeptosOptions {
        LeptosOptions::builder()
            .output_name("kenespartadev")
            .site_root(site_root)
            .site_pkg_dir("assets")
            .build()
    }

    fn app_of(
        leptos_options: LeptosOptions,
        container: Container,
        origin_gate: OriginGate,
    ) -> axum::Router {
        build_app(ServerState {
            leptos_options,
            container,
            origin_gate,
            db_refresh: None,
        })
    }

    // Run in a fresh process so the global dispatcher and callsite caches have the
    // same lifetime as the server. Parallel router tests exercise the same callsites.
    #[tokio::test(flavor = "current_thread")]
    #[ignore = "invoked at INFO and DEBUG by telemetry_respects_privacy_and_origin_verification"]
    async fn emit_telemetry_fixture() {
        use crate::origin_gate::{HEADER, OriginGate};

        crate::telemetry::init();
        tracing::info!(target: "aws_config::fixture", "sdk-info");
        tracing::debug!(target: "aws_config::fixture", "sdk-debug");
        tracing::warn!(target: "aws_config::fixture", "sdk-warn");
        tracing::info!(target: "aws_runtime::fixture", "sdk-info");
        tracing::debug!("application-debug");

        let gate = OriginGate::from_values(Some("fixture".into()), None, true).expect("gate");
        for (gate, credential, expected) in [
            (gate.clone(), None, StatusCode::FORBIDDEN),
            (gate, Some("fixture"), StatusCode::PERMANENT_REDIRECT),
            (OriginGate::disabled(), None, StatusCode::PERMANENT_REDIRECT),
        ] {
            let mut request = Request::get("/about/?private-request")
                    .header("referer", "https://private-user:private-password@ref.example:8443/private-path?private-query#private-fragment")
                    .header("true-client-ip", "192.0.2.9")
                    .header("cloudfront-viewer-country", "XX")
                    .header("cloudfront-viewer-country-region-name", "Test%20Region")
                    .header("cloudfront-viewer-city", "Test%20City");
            if let Some(value) = credential {
                request = request.header(HEADER, value);
            }
            let response = app_with_gate(gate)
                .oneshot(request.body(Body::empty()).expect("request"))
                .await
                .expect("router");
            assert_eq!(response.status(), expected);
        }
    }

    /// The stdout of one ignored fixture above, run in a fresh process.
    fn logs_of(fixture: &str, rust_log: &str) -> String {
        let child = std::process::Command::new(std::env::current_exe().expect("test binary"))
            .args([
                "--exact",
                &format!("http::tests::{fixture}"),
                "--ignored",
                "--nocapture",
            ])
            .env("RUST_LOG", rust_log)
            .output()
            .expect("run logging fixture");
        assert!(
            child.status.success(),
            "{}",
            String::from_utf8_lossy(&child.stderr)
        );
        String::from_utf8(child.stdout).expect("UTF-8 logs")
    }

    fn json_events(output: &str) -> Vec<serde_json::Value> {
        output
            .lines()
            // A single-threaded libtest may prefix the first event with its test name.
            .filter_map(|line| line.find('{').map(|start| &line[start..]))
            .map(|line| serde_json::from_str(line).expect("JSON event"))
            .collect()
    }

    /// Requests that try to write more than they should into the log.
    #[tokio::test(flavor = "current_thread")]
    #[ignore = "run by the_client_cannot_inflate_the_access_log"]
    async fn emit_oversized_fixture() {
        use crate::origin_gate::{HEADER, OriginGate};

        crate::telemetry::init();
        let gate = OriginGate::from_values(Some("fixture".into()), None, true).expect("gate");
        let app = app_with_gate(gate);
        let path = format!("/{}", "p".repeat(9_000));
        for credential in ["wrong", "fixture"] {
            let request = Request::builder()
                .method("M".repeat(9_000).as_str())
                .uri(&path)
                .header("user-agent", "%01".repeat(9_000))
                .header("referer", format!("https://{}.example/", "r".repeat(9_000)))
                .header("cloudfront-viewer-city", "%01".repeat(9_000))
                .header(HEADER, credential)
                .body(Body::empty())
                .expect("request");
            app.clone().oneshot(request).await.expect("router");
        }
        for slug in ["%00".to_owned() + &"%01".repeat(5_000), "UPPER".to_owned()] {
            for suffix in ["", ".md"] {
                let request = Request::get(format!("/blog/{slug}{suffix}"))
                    .header(HEADER, "fixture")
                    .body(Body::empty())
                    .expect("request");
                let response = app.clone().oneshot(request).await.expect("router");
                assert_eq!(response.status(), StatusCode::NOT_FOUND);
            }
        }
    }

    /// Requests for asset paths: two refused, one served, one missing, one broken.
    #[tokio::test(flavor = "current_thread")]
    #[ignore = "run by asset_requests_are_logged_only_when_refused_or_broken"]
    async fn emit_asset_fixture() {
        use crate::origin_gate::{HEADER, OriginGate};

        let site_root = std::env::temp_dir().join(format!("kdevsite-{}", std::process::id()));
        std::fs::create_dir_all(site_root.join("assets")).expect("site root");
        std::fs::write(site_root.join("assets/app.css"), "served").expect("asset");

        crate::telemetry::init();
        let gate = OriginGate::from_values(Some("fixture".into()), None, true).expect("gate");
        let app = app_with(gate.clone(), site_root.to_str().expect("UTF-8 path"));
        let broken = Router::new().route("/assets/broken", axum::routing::get(panicking));
        let broken = with_middleware(broken, gate);
        for (app, path, credential, expected) in [
            (&app, "/assets/app.css", "wrong", StatusCode::FORBIDDEN),
            (&app, "/favicon.ico", "wrong", StatusCode::FORBIDDEN),
            (&app, "/assets/app.css", "fixture", StatusCode::OK),
            (&app, "/favicon.ico", "fixture", StatusCode::NOT_FOUND),
            (
                &broken,
                "/assets/broken",
                "fixture",
                StatusCode::INTERNAL_SERVER_ERROR,
            ),
        ] {
            let request = Request::get(path)
                .header(HEADER, credential)
                .body(Body::empty())
                .expect("request");
            let response = app.clone().oneshot(request).await.expect("router");
            assert_eq!(response.status(), expected, "{path}");
        }
        std::fs::remove_dir_all(site_root).expect("clean up");
    }

    // SEC-044: the asset paths are quiet, but not for a caller that went
    // around CloudFront or for a response that failed.
    #[test]
    fn asset_requests_are_logged_only_when_refused_or_broken() {
        let logged: Vec<_> = json_events(&logs_of("emit_asset_fixture", "info"))
            .iter()
            .filter(|event| event["message"] == "request")
            .map(|event| {
                format!(
                    "{} {}",
                    event["path"].as_str().unwrap_or("?"),
                    event["status"]
                )
            })
            .collect();
        assert_eq!(
            logged,
            [
                "/assets/app.css 403",
                "/favicon.ico 403",
                "/assets/broken 500"
            ]
        );
    }

    // SEC-043: the locked leptos_router panics on the first list and serves the
    // second. It decodes twice, and a query value strictly only the second time.
    #[tokio::test]
    async fn a_url_that_the_router_cannot_decode_is_a_bad_request() {
        for path in [
            "/blog/%FF",
            "/blog/%25FF",
            "/blog/%25%FF",
            "/blog/caf%E9",
            "/blog/%FF/",
            "/blog/%FF.md",
            "/?x=%25FF",
            "/about?a=1&q=%25E9",
            "/no-such-page?x=%25FF",
        ] {
            let (status, headers, body) = get(path).await;
            assert_eq!(status, StatusCode::BAD_REQUEST, "{path}");
            assert_static_headers(&headers);
            assert!(body.is_empty(), "{path}");
        }
        for path in [
            "/about?q=caf%C3%A9",
            "/about?q=100%25",
            "/about?q=5%2",
            "/about?a=1&q=caf%E9",
            "/?x=%FF",
        ] {
            assert_eq!(get(path).await.0, StatusCode::OK, "{path}");
        }
        assert_eq!(get("/blog/%2525FF").await.0, StatusCode::NOT_FOUND);
    }

    #[tokio::test]
    async fn a_panicking_handler_answers_an_empty_500() {
        let router = Router::new().route("/", axum::routing::get(panicking));
        let app = with_middleware(router, OriginGate::disabled());
        let request = Request::get("/").body(Body::empty()).expect("request");
        let response = app.oneshot(request).await.expect("router");
        assert_eq!(response.status(), StatusCode::INTERNAL_SERVER_ERROR);
        assert_static_headers(response.headers());
        let body = axum::body::to_bytes(response.into_body(), 1024).await;
        assert!(body.expect("body").is_empty());
    }

    async fn panicking() {
        panic!("a handler panicked, as this test asks");
    }

    // SEC-042: JSON writes a control character as six bytes, so an unbounded
    // field costs six times what the client sent.
    #[test]
    fn the_client_cannot_inflate_the_access_log() {
        let output = logs_of("emit_oversized_fixture", "info");
        let requests = json_events(&output)
            .iter()
            .filter(|event| event["message"] == "request")
            .count();
        assert_eq!(requests, 6, "{} bytes logged", output.len());
        for line in output.lines() {
            assert!(line.len() < 16_384, "one event wrote {} bytes", line.len());
        }
    }

    // SEC-042: the pool in `app()` is dead, so a slug that reaches the
    // repository answers 500 and one that the rule refuses answers 404.
    #[tokio::test]
    async fn an_invalid_slug_is_not_found_without_a_query() {
        for path in ["/blog/%00", "/blog/%00.md", "/blog/UPPER", "/blog/UPPER.md"] {
            assert_eq!(get(path).await.0, StatusCode::NOT_FOUND, "{path}");
        }
        assert_eq!(
            get("/blog/a-valid-slug.md").await.0,
            StatusCode::INTERNAL_SERVER_ERROR
        );
    }

    #[tokio::test]
    async fn request_bodies_are_limited_on_every_route() {
        for path in ["/about", "/blog/a-post", "/api/none"] {
            let body = format!("slug={}", "a".repeat(17 * 1024));
            let request = Request::post(path)
                .header("content-type", "application/x-www-form-urlencoded")
                .header("content-length", body.len())
                .body(Body::from(body))
                .expect("request");
            let response = app().oneshot(request).await.expect("router");
            assert_eq!(response.status(), StatusCode::PAYLOAD_TOO_LARGE, "{path}");
            assert_static_headers(response.headers());
        }
        // Without a declared length the limit applies while a body is read. No
        // route of the site reads one, so this handler does.
        let reader = Router::new().route("/", axum::routing::post(|_: Bytes| async {}));
        let app = with_middleware(reader, OriginGate::disabled());
        for (length, expected) in [
            (16 * 1024, StatusCode::OK),
            (17 * 1024, StatusCode::PAYLOAD_TOO_LARGE),
        ] {
            let request = Request::post("/")
                .body(Body::from("a".repeat(length)))
                .expect("request");
            let response = app.clone().oneshot(request).await.expect("router");
            assert_eq!(response.status(), expected, "{length}");
        }
    }

    #[test]
    fn telemetry_respects_privacy_and_origin_verification() {
        for level in ["info", "debug"] {
            let output = logs_of(
                "emit_telemetry_fixture",
                &format!("{level},aws_config::fixture=trace,aws_runtime::fixture=trace"),
            );
            assert!(
                !output.contains("private-"),
                "private URL component in {level} logs"
            );
            let events = json_events(&output);
            let messages: Vec<_> = events
                .iter()
                .filter_map(|event| event["message"].as_str())
                .collect();
            assert!(messages.contains(&"sdk-warn"));
            assert!(!messages.contains(&"sdk-info"));
            assert!(!messages.contains(&"sdk-debug"));
            assert_eq!(messages.contains(&"application-debug"), level == "debug");
            assert_eq!(
                events
                    .iter()
                    .any(|event| event["span"]["path"] == "/about/"),
                level == "debug"
            );

            let requests: Vec<_> = events
                .iter()
                .filter(|event| event["message"] == "request")
                .collect();
            assert_eq!(requests.len(), 3, "{level} events: {output}");
            for record in &requests {
                assert_eq!(record["method"], "GET");
                assert_eq!(record["path"], "/about/");
                assert_eq!(record["referer"], "https://ref.example:8443");
                assert!(record["latency_ms"].is_number());
            }
            assert_eq!(requests[0]["status"], 403);
            assert_eq!(requests[1]["status"], 308);
            assert_eq!(requests[2]["status"], 308);
            for (field, value) in [
                ("client_ip", "192.0.2.9"),
                ("country", "XX"),
                ("region", "Test Region"),
                ("city", "Test City"),
            ] {
                assert!(requests[0].get(field).is_none());
                assert_eq!(requests[1][field], value);
                assert!(requests[2].get(field).is_none());
            }
        }
    }

    async fn get(path: &str) -> (StatusCode, HeaderMap, String) {
        send(app(), "GET", path, "").await
    }

    async fn send(
        app: Router,
        method: &str,
        path: &str,
        encoding: &str,
    ) -> (StatusCode, HeaderMap, String) {
        let request = Request::builder()
            .method(method)
            .uri(path)
            .header("accept-encoding", encoding)
            .body(Body::empty())
            .expect("request");
        let response = app.oneshot(request).await.expect("router never fails");
        let status = response.status();
        let headers = response.headers().clone();
        let body = axum::body::to_bytes(response.into_body(), 1 << 20)
            .await
            .expect("body");
        (status, headers, String::from_utf8_lossy(&body).into_owned())
    }

    fn header<'a>(headers: &'a HeaderMap, name: &str) -> &'a str {
        headers
            .get(name)
            .unwrap_or_else(|| panic!("missing header {name}"))
            .to_str()
            .expect("ascii header")
    }

    fn assert_static_headers(headers: &HeaderMap) {
        assert_eq!(header(headers, "x-content-type-options"), "nosniff");
        assert_eq!(header(headers, "x-frame-options"), "DENY");
        assert_eq!(
            header(headers, "referrer-policy"),
            "strict-origin-when-cross-origin"
        );
        assert_eq!(header(headers, "cross-origin-opener-policy"), "same-origin");
        assert!(header(headers, "strict-transport-security").starts_with("max-age=63072000"));
        assert!(header(headers, "permissions-policy").contains("camera=()"));
    }

    /// Every kind of page, with its status over [`Posts`].
    const PAGES: [(&str, StatusCode); 9] = [
        ("/", StatusCode::OK),
        ("/about", StatusCode::OK),
        ("/experience", StatusCode::OK),
        ("/projects", StatusCode::OK),
        ("/blog", StatusCode::OK),
        ("/blog/a-post", StatusCode::OK),
        ("/blog/a-draft", StatusCode::NOT_FOUND),
        ("/no-such-page", StatusCode::NOT_FOUND),
        // Where the server functions were: a browser that still has the old
        // client gets the 404 page.
        ("/api/get_published_posts", StatusCode::NOT_FOUND),
    ];

    const TITLE: &str = "The <!> tag & </html> </title> \"quoted\"";
    const CONTENT: &str = "<p>one</p><!-- a note --></html>\
        <pre><code>&lt;!&gt; &lt;/html&gt;</code></pre><p>end</p>";

    /// One published post, whose fields hold what the clean-up looks for, and
    /// one draft. Every answer takes a moment, as a database does: Leptos takes
    /// another path when the data is there at once.
    struct Posts;

    impl Posts {
        async fn answer<T>(&self, value: T) -> Result<T, RepositoryError> {
            tokio::time::sleep(Duration::from_millis(5)).await;
            Ok(value)
        }
    }

    fn post(slug: &str, status: PostStatus) -> BlogPost {
        let mut post = BlogPost::new(
            TITLE.to_owned(),
            slug.to_owned(),
            CONTENT.to_owned(),
            "source <!> </html>".to_owned(),
            "a <!> summary".to_owned(),
            "an <!> author".to_owned(),
            vec!["<!>".to_owned()],
        );
        post.published_at = (status == PostStatus::Published).then_some(1_700_000_000);
        post.status = status;
        post
    }

    #[async_trait]
    impl BlogRepository for Posts {
        async fn list_published(&self, _: i32) -> Result<Vec<BlogPost>, RepositoryError> {
            self.answer(vec![post("a-post", PostStatus::Published)])
                .await
        }
        async fn find_by_slug(&self, slug: &str) -> Result<Option<BlogPost>, RepositoryError> {
            self.answer(match slug {
                "a-post" | "b-post" => Some(post(slug, PostStatus::Published)),
                "a-draft" => Some(post(slug, PostStatus::Draft)),
                _ => None,
            })
            .await
        }
        async fn find_by_id(&self, _: &str) -> Result<Option<BlogPost>, RepositoryError> {
            unreachable!("no page looks a post up by id")
        }
        async fn upsert(&self, _: &BlogPost) -> Result<(), RepositoryError> {
            unreachable!("the server never writes")
        }
        async fn delete_not_in(&self, _: &[String]) -> Result<Vec<String>, RepositoryError> {
            unreachable!("the server never writes")
        }
    }

    fn app_with_posts() -> Router {
        app_of(
            options("target/no-site"),
            wire_repository(Arc::new(Posts)),
            OriginGate::disabled(),
        )
    }

    /// The contents of the page's `<script>` elements, each of which must be
    /// data that no browser runs.
    fn json_ld(path: &str, page: &str) -> Vec<serde_json::Value> {
        page.split("<script")
            .skip(1)
            .map(|script| {
                let data = script
                    .strip_prefix(" type=\"application/ld+json\">")
                    .and_then(|rest| rest.split_once("</script>"))
                    .unwrap_or_else(|| panic!("{path} has a script that runs: {script:.80}"));
                serde_json::from_str(data.0).expect("valid JSON-LD")
            })
            .collect()
    }

    // SEC-057. A Leptos upgrade that adds a marker of its own fails here.
    #[tokio::test]
    async fn pages_are_plain_html_without_a_client() {
        let healthy = PAGES.map(|(path, status)| (app_with_posts(), path, status));
        // The pool in `app()` is dead, so the data pages answer with their error.
        let failing =
            ["/blog", "/blog/a-post"].map(|path| (app(), path, StatusCode::INTERNAL_SERVER_ERROR));
        for (app, path, expected) in healthy.into_iter().chain(failing) {
            let (status, headers, page) = send(app, "GET", path, "").await;
            assert_eq!(status, expected, "{path}");
            assert_static_headers(&headers);
            assert_eq!(header(&headers, "content-type"), "text/html; charset=utf-8");

            assert!(page.starts_with("<!DOCTYPE html><html"), "{path}");
            assert!(page.contains("<title>"), "{path} has no title");
            assert!(page.ends_with("</body></html>"), "{path}");
            let page = page.replace("<!-- a note -->", "");
            for marker in [
                "<!>",
                "<!--",
                "id=\"leptos\"",
                "/pkg/",
                "nonce",
                "modulepreload",
                "<template",
                "__RESOLVED_RESOURCES",
                "__INCOMPLETE_CHUNKS",
            ] {
                assert!(!page.contains(marker), "{path} contains {marker}");
            }
            json_ld(path, &page);
        }
    }

    #[tokio::test]
    async fn a_post_keeps_everything_its_author_wrote() {
        let (_, _, page) = send(app_with_posts(), "GET", "/blog/a-post", "").await;
        let title = "The &lt;!> tag &amp; &lt;/html> &lt;/title> \"quoted\"";
        for expected in [
            &format!("<div class=\"post-content\">{CONTENT}</div>"),
            &format!("<title>{title} - Ken Esparta</title>"),
            "<h1 class=\"post-title\">The &lt;!&gt; tag &amp; &lt;/html&gt; &lt;/title&gt;",
            "<meta name=\"description\" content=\"a &lt;!&gt; summary\">",
            "<meta property=\"og:type\" content=\"article\">",
            "<link href=\"https://kenesparta.dev/blog/a-post\" rel=\"canonical\">",
            "<span class=\"post-author\">an &lt;!&gt; author</span>",
            "<span class=\"tag\">&lt;!&gt;</span>",
        ] {
            assert!(page.contains(expected), "{expected} is not in {page}");
        }
        let data = json_ld("/blog/a-post", &page);
        assert_eq!(data.len(), 1);
        assert_eq!(data[0]["@type"], "BlogPosting");
        assert_eq!(data[0]["headline"], TITLE);
        assert_eq!(data[0]["description"], "a <!> summary");

        let (_, _, home) = send(app_with_posts(), "GET", "/", "").await;
        assert_eq!(json_ld("/", &home)[0]["@type"], "Person");

        // The Markdown variant and the feeds are not pages: nothing is cleaned.
        let (status, headers, source) = send(app_with_posts(), "GET", "/blog/a-post.md", "").await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(
            header(&headers, "content-type"),
            "text/markdown; charset=utf-8"
        );
        assert_eq!(source, format!("# {TITLE}\n\nsource <!> </html>"));
        let (_, _, llms) = send(app_with_posts(), "GET", "/llms.txt", "").await;
        assert!(llms.contains(TITLE), "{llms}");
        assert!(llms.contains("a <!> summary"), "{llms}");
    }

    /// The tags in the head come from inside the awaited part of the page. They
    /// must find the context of their own request on whatever thread the query
    /// ends, so this runs like the server does: several threads and requests.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn concurrent_pages_keep_their_own_head() {
        let requests = (0..200).map(|n| {
            tokio::spawn(async move {
                let slug = ["a-post", "b-post", "none-such"][n % 3];
                let path = format!("/blog/{slug}");
                (slug, send(app_with_posts(), "GET", &path, "").await.2)
            })
        });
        for request in requests.collect::<Vec<_>>() {
            let (slug, page) = request.await.expect("request");
            let canonicals: Vec<&str> = page
                .split("<link ")
                .filter(|tag| tag.contains("rel=\"canonical\""))
                .collect();
            if slug == "none-such" {
                assert!(page.contains("<title>Post not found"), "{page}");
                assert!(canonicals.is_empty(), "{canonicals:?}");
            } else {
                assert!(page.contains("<title>The &lt;!> tag"), "{slug}: {page}");
                assert_eq!(canonicals.len(), 1, "{slug}: {page}");
                assert!(
                    canonicals[0].contains(&format!("/blog/{slug}\"")),
                    "{canonicals:?}"
                );
            }
        }
    }

    #[tokio::test]
    async fn head_answers_like_get_without_the_page() {
        for (path, expected) in PAGES {
            for encoding in ["", "gzip"] {
                let (status, get, page) = send(app_with_posts(), "GET", path, encoding).await;
                let (head_status, head, nothing) =
                    send(app_with_posts(), "HEAD", path, encoding).await;
                assert_eq!((status, head_status), (expected, expected), "{path}");
                assert_eq!(get, head, "{path} {encoding}");
                assert!(nothing.is_empty(), "{path} {encoding}");
                if encoding.is_empty() {
                    assert_eq!(header(&get, "content-length"), page.len().to_string());
                } else {
                    assert_eq!(header(&get, "content-encoding"), encoding, "{path}");
                }
            }
        }
    }

    // SEC-057: the policy of a page allows no script, whatever the page is.
    #[tokio::test]
    async fn every_page_gets_the_policy_without_scripts() {
        for (path, _) in PAGES {
            let (_, headers, _) = send(app_with_posts(), "GET", path, "").await;
            let policy = header(&headers, CSP_HEADER.as_str());
            assert!(policy.starts_with("default-src 'none'; style-src 'self';"));
            for word in ["script-src", "unsafe", "nonce", "connect-src"] {
                assert!(!policy.contains(word), "{path}: {policy}");
            }
        }
    }

    // The three parts that have to agree on the name: the Dockerfile's hash.txt,
    // the link in the page and the lifetime that the file gets.
    #[tokio::test]
    async fn the_page_links_a_stylesheet_that_is_kept_for_a_year() {
        let site_root = std::env::temp_dir().join(format!("kdevsite-css-{}", std::process::id()));
        std::fs::create_dir_all(site_root.join("assets")).expect("site root");
        std::fs::write(site_root.join("assets/kenespartadev.0a1b.css"), "p{}").expect("asset");
        std::fs::write(site_root.join("hash.txt"), "css: 0a1b\n").expect("hash");
        let mut options = options(site_root.to_str().expect("UTF-8 path"));
        options.hash_files = true;
        options.hash_file = site_root
            .join("hash.txt")
            .to_str()
            .expect("UTF-8 path")
            .into();
        let app = app_of(
            options,
            wire_repository(Arc::new(Posts)),
            OriginGate::disabled(),
        );

        let (_, _, page) = send(app.clone(), "GET", "/", "").await;
        let link = "<link rel=\"stylesheet\" href=\"/assets/kenespartadev.0a1b.css\">";
        assert!(page.contains(link), "{page}");
        let (status, headers, css) =
            send(app.clone(), "GET", "/assets/kenespartadev.0a1b.css", "").await;
        assert_eq!((status, css.as_str()), (StatusCode::OK, "p{}"));
        assert_eq!(header(&headers, "content-type"), "text/css");
        assert_eq!(header(&headers, "cache-control"), caching::FINGERPRINTED);

        // A name from another release is a 404 that nothing may keep.
        let (status, headers, _) = send(app, "GET", "/assets/kenespartadev.old.css", "").await;
        assert_eq!(status, StatusCode::NOT_FOUND);
        assert!(headers.get("cache-control").is_none());
        std::fs::remove_dir_all(site_root).expect("clean up");
    }

    #[tokio::test]
    async fn non_page_responses_get_the_fallback_policy() {
        // A redirect produced before routing …
        let (status, headers, _) = get("/blog/").await;
        assert_eq!(status, StatusCode::PERMANENT_REDIRECT);
        assert_static_headers(&headers);
        assert_eq!(
            header(&headers, CSP_HEADER.as_str()),
            "default-src 'none'; frame-ancestors 'none'"
        );
        // … and a crawler endpoint, here failing on the dead pool.
        let (status, headers, body) = get("/sitemap.xml").await;
        assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR);
        assert_static_headers(&headers);
        assert_eq!(
            header(&headers, CSP_HEADER.as_str()),
            "default-src 'none'; frame-ancestors 'none'"
        );
        assert!(body.is_empty(), "a failing endpoint says nothing about why");
    }
}
