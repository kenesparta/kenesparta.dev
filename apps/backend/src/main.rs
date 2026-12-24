//! Server entry point.
//!
//! The only place in the workspace that knows about the runtime, the HTTP
//! server and Postgres. Everything mounted lives in `composition.rs` and the
//! router in `http.rs`; here we only assemble them and start listening.

use backend::http::{ServerState, build_app};
use backend::{composition, configuration};
use leptos::prelude::get_configuration;

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    backend::telemetry::init();

    let config = configuration::Configuration::from_env()?;
    // Fails closed: on Lambda, no ORIGIN_SECRET stops the server here rather
    // than serving an origin anyone can reach around CloudFront (SEC-025).
    let origin_gate = backend::origin_gate::OriginGate::from_env()?;
    let database = composition::connect(&config.database).await?;
    let container = composition::wire(database.pool);

    // Leptos config, from the LEPTOS_* variables: `make dev/run` sets them
    // locally, the Dockerfile in the image.
    let conf = get_configuration(None)?;
    let leptos_options = conf.leptos_options;
    let addr = leptos_options.site_addr;

    let app = build_app(ServerState {
        leptos_options,
        container,
        origin_gate,
        db_refresh: database.refresher,
    });

    let listener = tokio::net::TcpListener::bind(&addr).await?;
    tracing::info!(addr = %addr, "kenesparta.dev listening");
    axum::serve(listener, app.into_make_service()).await?;

    Ok(())
}
