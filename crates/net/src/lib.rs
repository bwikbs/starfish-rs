//! starfish-net (E3-M1) — URL model + `ResourceLoader` abstraction.
//!
//! A leaf utility crate: it owns the document/resource URL model (over the
//! `url` crate) and a bytes-in/bytes-out loader trait. No dependency on
//! dom/style/paint, so the render pipeline can depend on it without cycles.
//!
//! M1 ships only `LocalLoader` (`file://`). The trait is shaped so an
//! `HttpLoader` (E3-M2) and a scheme-routing composite slot in without any
//! trait change — every consumer takes `&dyn ResourceLoader`.

pub use url::{quirks, Url}; // E147-M6: `quirks`

mod blob_store; // E98-M4
mod cache;
pub mod csp; // E102-M5
mod data;
mod encoding; // E98-M1
pub mod fetch; // E145-M1
mod form; // E143-M3
mod flight; // E162-M1
pub mod framing; // E99-M3
mod http;
mod jar; // E186-M1
mod loader;
mod resolve;
mod router;
pub mod sse; // E102-M3
pub mod watch; // E184-M1
#[cfg(feature = "websocket")] // E104-M5
pub mod websocket; // E102-M2

pub use blob_store::{register_blob_url, revoke_blob_url};
pub use cache::CachingLoader;
pub use data::DataLoader;
/// E143-M6: `s` with its percent escapes decoded, as UTF-8.
pub fn percent_decode(s: &str) -> String {
    String::from_utf8_lossy(&data::percent_decode_bytes(s)).into_owned()
}
pub use flight::{Flights, Ticket}; // E162-M1
pub use form::submission; // E143-M3
pub use encoding::{decode_html, decode_subresource, document_type, is_xml};
pub use http::{is_wpt_host, HttpLoader, USER_AGENT};
pub use jar::Cookie;
pub use loader::{is_javascript, mime_essence}; // E147-M2
pub use loader::{LoadError, LocalLoader, Resource, ResourceLoader};
pub use loader::{NetRequest, NetResponse, Redirect}; // E98-M5
pub use loader::{CorsCache, Job, MayFollow}; // E145-M3
pub use resolve::{base_url_from_input, file_url_from_path};
pub use router::RouterLoader;
