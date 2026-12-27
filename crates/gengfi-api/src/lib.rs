//! # gengfi-api
//!
//! The daemon's local HTTP API (REST + Server-Sent Events) on `tiny_http`,
//! implementing the route table of [`gengfi_model::api`] on top of a
//! [`gengfi_plugin::Host`], plus the bundled `/overlay` and `/remote` pages.
//!
//! Security model: loopback bind by default, a bearer token on every route
//! except `GET /api/v1/health`, `Host` header validation against DNS rebinding,
//! no CORS headers, bounded request bodies.
//!
//! ```no_run,standalone_crate
//! # // Link workaround for the windows-gnu toolchain (see build.rs).
//! # #[cfg(all(windows, target_env = "gnu"))] #[link(name = "kernel32")] unsafe extern "system" {}
//! # fn demo(host: std::sync::Arc<dyn gengfi_plugin::Host>) -> gengfi_model::Result<()> {
//! let server = gengfi_api::ApiServer::start(gengfi_api::ApiConfig::default(), host, "a-long-random-token".into())?;
//! println!("listening on {}", server.base_url());
//! server.shutdown();
//! # Ok(()) }
//! ```

pub mod config;
pub mod http;
mod registry;
mod routes;
pub mod security;
pub mod server;
pub mod sse;

pub use config::ApiConfig;
pub use server::{ApiServer, ApiServerHandle, OVERLAY_HTML, REMOTE_HTML};
