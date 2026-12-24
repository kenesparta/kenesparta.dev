//! Backend of kenesparta.dev.
//!
//! The UI (`app/`, rendered to HTML on the server), every adapter (PostgreSQL
//! persistence, HTTP) and the wiring of the Bounded Contexts. Two binaries use
//! it: the server (`main.rs`) and the `ingest` CLI.

pub mod app;
pub mod caching;
pub mod composition;
pub mod configuration;
pub mod dsql;
pub mod http;
pub mod markup;
pub mod migrations;
pub mod origin_gate;
pub mod persistence;
pub mod security;
pub mod seo;
pub mod telemetry;
