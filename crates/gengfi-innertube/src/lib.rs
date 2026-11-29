//! # gengfi-innertube
//!
//! The YouTube Music InnerTube *protocol* as pure functions, with no networking:
//!
//! * [`request`] builds [`RequestSpec`]s (endpoint + JSON body **without** `context` +
//!   extra query parameters). The transport (`gengfi-ytm`) injects the `context`
//!   object, headers and authentication, sends it and hands the JSON back.
//! * [`parse`] turns InnerTube JSON responses into `gengfi-model` types.
//!
//! Keeping this layer pure makes it fully testable against the recorded fixtures in
//! `tests/fixtures/` and lets the transport evolve (clients, auth) independently.
//! Parsers are defensive: unknown renderers are skipped, missing optional fields
//! become `None`, and only a structurally unusable response yields an error.
//! Item classification never relies on localized labels (see docs/research/FINDINGS.md).

pub mod nav;
pub mod parse;
pub mod request;

pub use request::{ApiHost, RequestSpec};

/// Next page of a "watch next" (radio / up next) list, plus the related tabs.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct NextPage {
    pub tracks: Vec<gengfi_model::Track>,
    pub continuation: Option<String>,
    /// Browse id of the lyrics tab (`MPLYt…`), when present.
    pub lyrics_browse_id: Option<String>,
    /// Browse id of the "Related" tab, when present.
    pub related_browse_id: Option<String>,
}

/// Values scraped from the `ytcfg.set({...})` blob of the music.youtube.com HTML page.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct YtCfg {
    pub client_version: Option<String>,
    pub visitor_data: Option<String>,
    pub api_key: Option<String>,
    pub gl: Option<String>,
    pub hl: Option<String>,
}
