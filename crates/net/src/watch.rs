//! E184-M1: who wants to know what is asked for over HTTP, and to have a say in it: the
//! DevTools server.

use std::cell::Cell;
use std::sync::atomic::{AtomicU64, Ordering};

use url::Url;

use crate::loader::{LoadError, NetResponse};

type Headers = Vec<(String, String)>;

/// A request that is about to be sent.
pub struct Sent<'a> {
    /// The same for what it is redirected to, and in [`Watch::done`].
    pub id: u64,
    /// What it is for, as the DevTools Protocol calls that (`Network.ResourceType`), or
    /// [`MAIN`].
    pub kind: &'static str,
    pub method: &'a str,
    pub url: &'a Url,
    pub headers: &'a [(String, String)],
    pub body: Option<&'a [u8]>,
    /// The answer that redirected it here: its URL, status and headers.
    pub redirect: Option<&'a (Url, u16, Headers)>,
}

/// What becomes of it.
pub enum Verdict {
    Go(Changes),
    /// This is the answer; nothing is sent. `url` and `redirected` are not looked at.
    Answer(NetResponse),
    Fail(String),
}

/// What to send in place of what was to be; the page does not learn of it.
#[derive(Default)]
pub struct Changes {
    pub url: Option<Url>,
    pub method: Option<String>,
    pub headers: Option<Headers>,
    pub body: Option<Vec<u8>>,
}

/// Asked on whatever thread loads, which waits.
pub trait Watch: Send + Sync {
    fn sent(&self, request: &Sent) -> Verdict;
    fn done(&self, id: u64, kind: &'static str, answer: Result<&NetResponse, &LoadError>);
}

/// The kind of the document a window shows (not a frame's, which is a "Document").
pub const MAIN: &str = "Main";

thread_local! {
    static KIND: Cell<Option<&'static str>> = const { Cell::new(None) };
}

/// What `load` asks for on this thread is of this kind.
pub fn load_as<R>(kind: &'static str, load: impl FnOnce() -> R) -> R {
    struct Back(Option<&'static str>);
    impl Drop for Back {
        fn drop(&mut self) {
            KIND.set(self.0);
        }
    }
    let _back = Back(KIND.replace(Some(kind)));
    load()
}

pub(crate) fn kind() -> Option<&'static str> {
    KIND.get()
}

/// By the CSP directive that allows it.
pub(crate) fn kind_of(directive: &str) -> &'static str {
    match directive.trim_end_matches("-elem") {
        "script-src" | "worker-src" => "Script",
        "style-src" => "Stylesheet",
        "img-src" => "Image",
        "font-src" => "Font",
        "media-src" => "Media",
        "frame-src" => "Document",
        _ => "Other",
    }
}

pub(crate) fn new_id() -> u64 {
    static LAST: AtomicU64 = AtomicU64::new(0);
    LAST.fetch_add(1, Ordering::Relaxed) + 1
}
