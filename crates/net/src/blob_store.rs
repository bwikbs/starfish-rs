//! E98-M4: the `blob:` URL store (File API §8). `URL.createObjectURL` (in
//! `starfish-js`) registers a blob's bytes and type under its URL here;
//! `RouterLoader` serves `blob:` fetches from it, so images, scripts, sheets,
//! `fetch` and XHR all see the same entries.
//!
//! Process-global behind a `Mutex` (not thread-local): `fetch_many` may load a
//! `blob:` URL on one of its worker threads.
// shortcut: an entry lives until `revokeObjectURL` or process exit (no
// per-document cleanup on unload); drop a document's URLs when it goes away
// once long-lived sessions navigate between many blob-heavy pages.

use std::collections::HashMap;
use std::sync::{LazyLock, Mutex, MutexGuard};

use url::Url;

use crate::loader::{LoadError, Resource};

/// URL (without fragment) → (bytes, MIME type, whether a `file:` page made it).
type Store = HashMap<String, (Vec<u8>, String, bool)>;

static STORE: LazyLock<Mutex<Store>> = LazyLock::new(Default::default);

fn store() -> MutexGuard<'static, Store> {
    // A panic while holding the lock cannot leave the map half-updated.
    STORE.lock().unwrap_or_else(|e| e.into_inner())
}

/// The store key: the URL's text up to any `#fragment` (File API §8.3.3).
fn key(url: &str) -> &str {
    url.split('#').next().unwrap_or_default()
}

/// Register `bytes` (served as `mime`, empty = none) under the blob URL `url`.
/// `file`: a `file:` page made it (E145-M7: its URL does not say so).
pub fn register_blob_url(url: &str, bytes: &[u8], mime: &str, file: bool) {
    store().insert(key(url).to_string(), (bytes.to_vec(), mime.to_string(), file));
}

/// E145-M7: whether a `file:` page made `url`.
pub(crate) fn of_file(url: &Url) -> bool {
    store().get(key(url.as_str())).is_some_and(|(_, _, file)| *file)
}

/// Forget `url` (an exact match: `url#frag` revokes nothing); later fetches
/// of it fail.
pub fn revoke_blob_url(url: &str) {
    store().remove(url);
}

/// A `blob:` fetch: the registered bytes, or a network error for an unknown
/// or revoked URL (Fetch §4.2 "scheme fetch").
pub(crate) fn fetch(url: &Url) -> Result<Resource, LoadError> {
    let store = store();
    let (bytes, mime, _) = store
        .get(key(url.as_str()))
        .ok_or_else(|| LoadError::Network(format!("unknown or revoked blob URL: {url}")))?;
    Ok(Resource {
        bytes: bytes.clone(),
        content_type: (!mime.is_empty()).then(|| mime.clone()),
        final_url: Some(url.clone()),
        headers: Vec::new(),
    })
}

#[cfg(test)]
mod e98_tests {
    use super::*;

    #[test]
    fn register_fetch_revoke() {
        let u = "blob:null/7d6f0e4e-0000-4000-8000-000000000001";
        register_blob_url(u, b"<svg/>", "image/svg+xml", false);
        let res = fetch(&Url::parse(&format!("{u}#frag")).unwrap()).unwrap();
        assert_eq!(res.bytes, b"<svg/>");
        assert_eq!(res.content_type.as_deref(), Some("image/svg+xml"));
        revoke_blob_url(&format!("{u}#frag"));
        assert!(
            fetch(&Url::parse(u).unwrap()).is_ok(),
            "only exact matches revoke"
        );
        revoke_blob_url(u);
        assert!(matches!(
            fetch(&Url::parse(u).unwrap()),
            Err(LoadError::Network(_))
        ));
    }
}
