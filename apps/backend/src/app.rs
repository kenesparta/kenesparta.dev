pub mod api;
pub mod components;
pub mod constants;
pub mod pages;

use crate::app::components::StickyNavBar;
use crate::app::constants::{BUCKET_URL, GLOBAL_FONTS, ICON_URL};
use crate::app::pages::{About, BlogList, BlogPost, Experience, HomePage, Projects};
use leptos::prelude::*;
use leptos_meta::*;
use leptos_router::hooks::use_location;
use leptos_router::{
    SsrMode, StaticSegment,
    components::{Route, Router, Routes},
    path,
};

#[component]
pub fn App() -> impl IntoView {
    provide_meta_context();

    view! {
        <Link rel="icon" type_="image/x-icon" href={ICON_URL}/>

        <Link rel="dns-prefetch" href={BUCKET_URL}/>
        <Link rel="preconnect" href={BUCKET_URL} crossorigin="anonymous"/>

        <FontsPrefetch fonts=GLOBAL_FONTS/>

        // Titles, descriptions, canonicals and Open Graph are per page
        // (<PageMeta>, mounted by every routed page); only route-independent
        // tags live here. The snippet/preview caps are lifted so search and
        // AI answers may quote full passages.
        <Meta name="robots" content="index, follow, max-snippet:-1, max-image-preview:large"/>
        <Link rel="alternate" type_="application/rss+xml" title="Ken Esparta - Blog" href="/feed.xml"/>

        <Router>
            <div class="app">
                <main>
                    <ConditionalNavBar/>
                    <Routes fallback=|| view! { <NotFound/> }>
                        <Route path=StaticSegment("") view=HomePage/>
                        <Route path=StaticSegment("/about") view=About/>
                        // Async SSR for the database-driven pages: the finished
                        // HTML is rendered in place. The default out-of-order
                        // streaming sends the content in an inert <template>
                        // that a script swaps in, and no script runs here.
                        <Route path=StaticSegment("/blog") view=BlogList ssr=SsrMode::Async/>
                        <Route path=path!("/blog/:slug") view=BlogPost ssr=SsrMode::Async/>
                        <Route path=StaticSegment("/experience") view=Experience/>
                        <Route path=StaticSegment("/projects") view=Projects/>
                    </Routes>
                </main>
            </div>
        </Router>
    }
}

/// Set the status of the response being built.
/// Callable only where the answer cannot have been streamed yet — which is
/// why the data-driven routes run `SsrMode::Async`.
pub(crate) fn set_response_status(status: axum::http::StatusCode) {
    if let Some(response) = use_context::<leptos_axum::ResponseOptions>() {
        response.set_status(status);
    }
}

/// Fallback for unmatched routes, with a real 404 status: a 200 here would
/// have crawlers indexing every mistyped URL as its own page ("soft 404").
#[component]
fn NotFound() -> impl IntoView {
    set_response_status(axum::http::StatusCode::NOT_FOUND);

    view! {
        <Title text="Page not found"/>
        "Page not found."
    }
}

#[component]
fn FontsPrefetch(fonts: &'static [&'static str]) -> impl IntoView {
    view! {
        {fonts.iter().map(|font_file| {
            view! {
                <Link rel="preload"
                href=format!("{}/fonts/{}", BUCKET_URL, font_file) as_="font"
                type_="font/woff2"
                crossorigin="anonymous"/>
            }
        }).collect_view()}
    }
}

#[component]
fn ConditionalNavBar() -> impl IntoView {
    let location = use_location();
    let is_home = move || location.pathname.get() == "/";

    view! {
        <Show when=move || !is_home()>
            <StickyNavBar/>
        </Show>
    }
}

/// The document around every page. It has no <HydrationScripts>: the pages are
/// plain HTML and the site ships no client (SECURITY.md SEC-057).
pub fn shell(options: LeptosOptions) -> impl IntoView {
    provide_meta_context();

    view! {
        <!DOCTYPE html>
        <html lang="en">
            <head>
                <meta charset="utf-8"/>
                <meta name="viewport" content="width=device-width, initial-scale=1"/>
                // By its hashed name in the image (LEPTOS_HASH_FILES, read
                // from hash.txt beside the binary) and by the plain one in
                // development. It stands first, so the parser finds it at once.
                <HashedStylesheet options/>
                // The tags that the pages register go before </head>. Without
                // <MetaTags/> here, they leave no marker behind.
            </head>
            <body>
                <App/>
            </body>
        </html>
    }
}
