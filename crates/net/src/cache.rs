//! `CachingLoader<L>` — an in-memory, per-render fetch cache wrapping any
//! `ResourceLoader`.
//!
//! The first `fetch` of a URL hits the inner loader; the outcome (success OR
//! error) is memoized and returned to every later `fetch` of the same URL, so a
//! repeated document/CSS/image URL is fetched once per render.
//!
//! Scope & thread-safety: built fresh per render and dropped after (no
//! cross-render or on-disk cache). It stays on the thread of the page (`RefCell`, `Rc`);
//! what loads on other threads (E162-M1) hands its answer over through [`Flights`].

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Mutex;

use url::Url;

use crate::flight::Flights;
use crate::loader::{redirect_refused, CorsCache, Job, MayFollow};
use crate::loader::{LoadError, NetRequest, NetResponse, Resource, ResourceLoader};

/// Wraps any `ResourceLoader` and dedupes `fetch` by URL.
pub struct CachingLoader<L: ResourceLoader> {
    inner: L,
    cache: RefCell<HashMap<Url, Rc<Result<Resource, LoadError>>>>,
    cors: CorsCache,
    flights: Flights,
}

impl<L: ResourceLoader> CachingLoader<L> {
    pub fn new(inner: L) -> Self {
        CachingLoader {
            inner,
            cache: RefCell::new(HashMap::new()),
            cors: CorsCache::default(),
            flights: Flights::default(),
        }
    }
}

impl<L: ResourceLoader> CachingLoader<L> {
    /// The answer kept for `url`, else what `load` gets.
    fn kept(
        &self,
        url: &Url,
        may: &dyn Fn(&Url) -> bool,
        load: impl Fn(&dyn Fn(&Url) -> bool) -> Result<Resource, LoadError>,
    ) -> Result<Resource, LoadError> {
        // E98-M4: a `blob:` URL can be revoked, so it is never memoized.
        if url.scheme() == "blob" {
            return load(may);
        }
        if let Some(result) = self.flights.land(&(None, url.clone())) {
            self.cache.borrow_mut().insert(url.clone(), Rc::new(result)); // E162-M1
        }
        if let Some(slot) = self.cache.borrow().get(url).cloned() {
            // Hit (a repeat or prefetched fetch): a copy of the memoized outcome,
            // error kind included (E93-M6).
            // E145-M3: whoever asked first may have been allowed more.
            let refused = |r: &Resource| r.hops().find(|u| u != url && !may(u));
            let to = slot.as_ref().as_ref().ok().and_then(refused);
            return to.map_or_else(|| (*slot).clone(), |to| Err(redirect_refused(&to)));
        }
        // Miss: fetch once, memoize a copy, return the original.
        // (E145-M3: but not a refusal, which is about who asks.)
        let refused = Cell::new(false);
        let result = load(&|to| {
            let ok = may(to);
            refused.set(!ok);
            ok
        });
        if !refused.get() {
            self.cache
                .borrow_mut()
                .insert(url.clone(), Rc::new(result.clone()));
        }
        result
    }
}

impl<L: ResourceLoader> ResourceLoader for CachingLoader<L> {
    fn fetch(&self, url: &Url) -> Result<Resource, LoadError> {
        self.fetch_if(url, &|_| true)
    }

    fn fetch_if(&self, url: &Url, may: &dyn Fn(&Url) -> bool) -> Result<Resource, LoadError> {
        self.kept(url, may, |may| self.inner.fetch_if(url, may))
    }

    // shortcut: a page and a file from one URL share the answer, also a page with an error
    // status; put the kind in the key when a site asks for one URL both ways.
    fn document(&self, url: &Url, may: &dyn Fn(&Url) -> bool) -> Result<Resource, LoadError> {
        self.kept(url, may, |may| self.inner.document(url, may))
    }

    fn cors_cache(&self) -> Option<&CorsCache> {
        Some(&self.cors)
    }

    fn background(&self) -> Option<&crate::RouterLoader> {
        self.inner.background()
    }

    fn flights(&self) -> Option<&Flights> {
        Some(&self.flights)
    }

    fn has(&self, url: &Url) -> bool {
        self.cache.borrow().contains_key(url)
    }

    /// A POST is never cached: it goes straight to the inner loader.
    fn post(&self, url: &Url, content_type: &str, body: &[u8]) -> Result<Resource, LoadError> {
        self.inner.post(url, content_type, body)
    }

    /// E98-M5: nor is a `fetch` / XHR request.
    fn request(&self, req: &NetRequest) -> Result<NetResponse, LoadError> {
        self.inner.request(req)
    }

    fn cookies(&self, url: &Url) -> String {
        self.inner.cookies(url)
    }

    fn cookies_from(&self, url: &Url, site: &Url) -> String {
        self.inner.cookies_from(url, site)
    }

    fn set_cookie(&self, url: &Url, cookie: &str) {
        self.inner.set_cookie(url, cookie)
    }

    fn parallel(&self, n: usize, job: &Job) {
        self.inner.parallel(n, job);
    }

    fn post_if(
        &self,
        url: &Url,
        content_type: &str,
        body: &[u8],
        may: &dyn Fn(&Url) -> bool,
    ) -> Result<Resource, LoadError> {
        self.inner.post_if(url, content_type, body, may)
    }

    /// E90-M7: fetch the uncached `urls` in one `fetch_many` (concurrent for
    /// a `RouterLoader`) and memoize them, so the later `fetch`es are hits.
    fn prefetch(&self, urls: &[Url]) {
        self.prefetch_if(urls, &|_, _| true);
    }

    fn prefetch_if(&self, urls: &[Url], may: &MayFollow) {
        let mut todo: Vec<Url> = Vec::new();
        for u in urls {
            if !self.cache.borrow().contains_key(u) && !todo.contains(u) {
                todo.push(u.clone());
            }
        }
        if todo.is_empty() {
            return;
        }
        let refused = Mutex::new(Vec::new());
        let results = self.inner.fetch_many_if(&todo, &|url, to| {
            let ok = may(url, to);
            if !ok {
                refused.lock().unwrap_or_else(|e| e.into_inner()).push(url.clone());
            }
            ok
        });
        let refused = refused.into_inner().unwrap_or_else(|e| e.into_inner());
        let mut cache = self.cache.borrow_mut();
        for (u, r) in todo.into_iter().zip(results) {
            if !refused.contains(&u) {
                cache.insert(u, Rc::new(r)); // E93-M6: errors keep their kind
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A loader that counts its calls and returns a canned outcome.
    struct Counting {
        hits: Cell<u32>,
        ok: bool,
    }

    impl ResourceLoader for Counting {
        fn fetch(&self, url: &Url) -> Result<Resource, LoadError> {
            self.hits.set(self.hits.get() + 1);
            if self.ok {
                Ok(Resource {
                    bytes: b"body".to_vec(),
                    content_type: None,
                    final_url: Some(url.clone()),
                    headers: Vec::new(),
                })
            } else {
                Err(LoadError::Http {
                    status: 404,
                    url: url.clone(),
                })
            }
        }
    }

    fn u(s: &str) -> Url {
        Url::parse(s).unwrap()
    }

    #[test]
    fn success_is_fetched_once_per_url() {
        let cache = CachingLoader::new(Counting {
            hits: Cell::new(0),
            ok: true,
        });
        let a = u("http://h/a");
        let r1 = cache.fetch(&a).unwrap();
        let r2 = cache.fetch(&a).unwrap();
        assert_eq!(r1.bytes, b"body");
        assert_eq!(r2.bytes, b"body"); // owned copy on the hit
        assert_eq!(cache.inner.hits.get(), 1, "same URL fetched once");

        // A different URL bumps the inner loader.
        cache.fetch(&u("http://h/b")).unwrap();
        assert_eq!(cache.inner.hits.get(), 2);
    }

    #[test]
    fn error_is_cached_and_not_refetched() {
        let cache = CachingLoader::new(Counting {
            hits: Cell::new(0),
            ok: false,
        });
        let a = u("http://h/missing");
        assert!(cache.fetch(&a).is_err());
        assert!(cache.fetch(&a).is_err());
        assert_eq!(
            cache.inner.hits.get(),
            1,
            "failed URL fetched once (error cached)"
        );
    }

    /// A loader that counts its calls and always fails with a specific,
    /// non-`Network` error variant.
    struct CountingUnsupported {
        hits: Cell<u32>,
    }

    impl ResourceLoader for CountingUnsupported {
        fn fetch(&self, _url: &Url) -> Result<Resource, LoadError> {
            self.hits.set(self.hits.get() + 1);
            Err(LoadError::UnsupportedScheme("blob".to_string()))
        }
    }

    #[test]
    fn miss_and_hit_preserve_original_error_variant() {
        let cache = CachingLoader::new(CountingUnsupported { hits: Cell::new(0) });
        let a = u("http://h/x");

        // First fetch (cache miss) and second (hit, E93-M6): the inner
        // loader's ORIGINAL variant.
        for _ in 0..2 {
            match cache.fetch(&a) {
                Err(LoadError::UnsupportedScheme(s)) => assert_eq!(s, "blob"),
                other => panic!("expected original UnsupportedScheme, got {other:?}"),
            }
        }

        assert_eq!(
            cache.inner.hits.get(),
            1,
            "inner loader hit once (error cached)"
        );
    }

    #[test]
    fn cached_ok_returns_independent_owned_bytes() {
        let cache = CachingLoader::new(Counting {
            hits: Cell::new(0),
            ok: true,
        });
        let a = u("http://h/a");
        let mut r1 = cache.fetch(&a).unwrap();
        r1.bytes.clear(); // mutate the first caller's copy
        let r2 = cache.fetch(&a).unwrap();
        assert_eq!(
            r2.bytes, b"body",
            "cached copy unaffected by the caller's mutation"
        );
    }
}

#[cfg(test)]
mod e90_tests {
    use super::*;
    use std::cell::RefCell;

    /// Records the URLs its `fetch` sees (a `RefCell`: not `Sync`).
    #[derive(Default)]
    struct Log(RefCell<Vec<String>>);

    impl ResourceLoader for Log {
        fn fetch(&self, url: &Url) -> Result<Resource, LoadError> {
            self.0.borrow_mut().push(url.path().to_string());
            Err(LoadError::NotFound(url.clone()))
        }
    }

    #[test]
    fn prefetch_skips_cached_and_repeated_urls() {
        let u = |p: &str| Url::parse(&format!("http://h{p}")).unwrap();
        let cache = CachingLoader::new(Log::default());
        cache.fetch(&u("/a")).unwrap_err();
        cache.prefetch(&[u("/a"), u("/b"), u("/c"), u("/b")]);
        for p in ["/a", "/b", "/c"] {
            cache.fetch(&u(p)).unwrap_err();
        }
        assert_eq!(*cache.inner.0.borrow(), ["/a", "/b", "/c"]);
    }
}

#[cfg(test)]
mod e93_tests {
    use super::*;

    /// Every fetch is a 404.
    struct Missing;

    impl ResourceLoader for Missing {
        fn fetch(&self, url: &Url) -> Result<Resource, LoadError> {
            Err(LoadError::NotFound(url.clone()))
        }
    }

    /// E93-M6: a prefetched 404 is still `NotFound` when fetched.
    #[test]
    fn prefetched_error_keeps_its_kind() {
        let url = Url::parse("http://h/a.css").unwrap();
        let cache = CachingLoader::new(Missing);
        cache.prefetch(std::slice::from_ref(&url));
        assert!(matches!(cache.fetch(&url), Err(LoadError::NotFound(u)) if u == url));
    }
}
