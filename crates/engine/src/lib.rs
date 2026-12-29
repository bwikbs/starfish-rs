//! The starfish web engine as a library.
//!
//! A [`WebView`] is one browser tab without a window: it loads documents, runs
//! their scripts, takes input and gives back pixels and events.
//!
//! ```no_run
//! use starfish::{Settings, WebView};
//!
//! let mut view = WebView::new(Settings::default());
//! view.load_url("https://example.com/")?;
//! view.screenshot().save_png("example.png")?;
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```
//!
//! A view is single-threaded (it is not `Send`) and does nothing on its own:
//! time passes for the page, and its timers and animations run, when the
//! embedder calls [`WebView::advance`] or [`WebView::frame`].
//!
//! Below it are [`shell::Shell`] — the browsing state machine, generic over the
//! document, which `starfish open` feeds from a real window — and
//! [`Page`], one loaded document.

pub mod a11y; // E105-M5
pub mod clipboard; // E101-M3
pub mod doc;
mod select; // E101-M2
pub mod shell;
mod webview;

pub use shell::{Input, Key, Output, Touch, TouchPhase, Zoom};
pub use starfish_net::{watch, NetResponse}; // E184-M1
pub use starfish_net::{Cookie, USER_AGENT as SENT_USER_AGENT}; // E186
pub use starfish_net::{LoadError, RouterLoader};
#[cfg(feature = "js")] // E105-M2
pub use starfish_paint::{Argument, EvalOptions, Evaluated, Json, Property, RemoteValue, Setup};
pub use starfish_paint::{
    ColorScheme, ConsoleLevel, Document, MediaPrefs, NodeId, NodeKind, Page, PageInfo, Pixmap, PointerKind, Rect, Url,
};
#[cfg(feature = "js")]
pub use starfish_paint::USER_AGENT;
pub use webview::{Event, Settings, WebView};
