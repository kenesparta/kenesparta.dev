use crate::app::api::get_post_by_slug;
use crate::app::components::{Article, GoBack};
use leptos::prelude::*;
use leptos_meta::Title;
use leptos_router::hooks::use_params_map;

#[component]
pub fn BlogPost() -> impl IntoView {
    let slug = use_params_map()
        .read_untracked()
        .get("slug")
        .unwrap_or_default();

    view! {
        <div class="blog-post-container">
            // <Suspense> is not here for its fallback, which never shows. It
            // keeps the context of the request for the awaited part: without
            // it the tags of the head are lost (concurrent_pages_keep_their_own_head).
            <Suspense>
                {Suspend::new(async move {
                    match get_post_by_slug(slug).await {
                        Ok(Some(post)) => {
                            view! { <Article post=post/> }.into_any()
                        }

                        Ok(None) => {
                            // A real 404: without it every made-up slug is a
                            // "soft 404" that crawlers index as a page.
                            crate::app::set_response_status(axum::http::StatusCode::NOT_FOUND);
                            view! {
                                <Title text="Post not found"/>
                                <div class="not-found">
                                    <h1>"Post Not Found"</h1>
                                    <p>"The blog post you're looking for doesn't exist."</p>
                                    <GoBack go_to="blog" text="Back to Blog"/>
                                </div>
                            }
                                .into_any()
                        }

                        // The error is logged in api.rs and its text is never
                        // shown: it could describe the database.
                        Err(_) => {
                            crate::app::set_response_status(
                                axum::http::StatusCode::INTERNAL_SERVER_ERROR,
                            );
                            view! {
                                <Title text="Error"/>
                                <div class="error">
                                    <h1>"Error"</h1>
                                    <p>"This post could not be loaded right now. Please try again later."</p>
                                    <GoBack go_to="blog" text="Back to Blog"/>
                                </div>
                            }
                                .into_any()
                        }
                    }
                })}
            </Suspense>
        </div>
    }
}
