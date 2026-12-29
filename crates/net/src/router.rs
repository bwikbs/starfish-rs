//! `RouterLoader` — dispatch a fetch by URL scheme to the right concrete loader.
//!
//! Holds one `HttpLoader` (pooled agent) and one `LocalLoader`, so a single
//! `&dyn ResourceLoader` passed to `render_document` transparently handles a
//! page mixing `http(s)://` and `file://` resources. Routing is per-resolved
//! URL, so a remote page's relative CSS/images naturally route back through HTTP.

use std::collections::{HashMap, VecDeque};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use url::Url;

use crate::jar::Cookie;
use crate::data::DataLoader;
use crate::http::HttpLoader;
use crate::loader::{Job, MayFollow};
use crate::loader::{LoadError, LocalLoader, NetRequest, NetResponse, Resource, ResourceLoader};

/// Scheme-dispatching composite loader. A clone shares the HTTP agent (and
/// so its cookies) with the original.
#[derive(Clone)]
pub struct RouterLoader {
    local: LocalLoader,
    http: HttpLoader,
    data: DataLoader,
    pool: Arc<Mutex<Pool>>,
}

/// E162-M1: a load to run on a thread.
type Work = Box<dyn FnOnce(&RouterLoader) + Send>;

/// E162-M1: what waits for a thread, each with its host.
#[derive(Default)]
struct Pool {
    waiting: VecDeque<(String, Work)>,
    /// How many run, by host.
    running: HashMap<String, usize>,
    threads: usize,
}

impl Pool {
    /// The next one whose host is not busy.
    fn next(&mut self) -> Option<(String, Work)> {
        let free = |(host, _): &(String, Work)| {
            self.running.get(host).is_none_or(|n| *n < FETCH_THREADS)
        };
        let at = self.waiting.iter().position(free)?;
        let next = self.waiting.remove(at)?;
        *self.running.entry(next.0.clone()).or_default() += 1;
        Some(next)
    }
}

impl RouterLoader {
    /// E162-M1: run `work`, which asks `host`, on a thread, when one is free.
    pub(crate) fn spawn(&self, host: &str, work: Work) {
        let mut pool = self.pool();
        // E184-M1: with this loader, not with that of whoever started the thread.
        let own = self.clone();
        pool.waiting.push_back((host.to_string(), Box::new(move |_| work(&own))));
        if pool.threads == MAX_THREADS {
            return;
        }
        pool.threads += 1;
        drop(pool);
        let net = self.clone();
        let thread = std::thread::Builder::new().name("load".into());
        if thread.spawn(move || net.work()).is_err() {
            self.work(); // no thread to have: here
        }
    }

    fn pool(&self) -> std::sync::MutexGuard<'_, Pool> {
        self.pool.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Run what waits. What is left then waits for a host whose threads look again.
    fn work(&self) {
        loop {
            let mut pool = self.pool();
            let Some((host, work)) = pool.next() else {
                pool.threads -= 1;
                return;
            };
            drop(pool);
            let _ = catch_unwind(AssertUnwindSafe(|| work(self))); // loaders never panic
            let mut pool = self.pool();
            if let Some(n) = pool.running.get_mut(&host) {
                *n -= 1;
            }
        }
    }

    /// E184-M1: this loader (its connections, its cookies) with somebody who is told of
    /// the HTTP requests made with it.
    pub fn watched(mut self, watch: Arc<dyn crate::watch::Watch>) -> Self {
        self.http.watch = Some(watch);
        self
    }

    /// E186-M1: every cookie there is.
    pub fn all_cookies(&self) -> Vec<Cookie> {
        self.http.all_cookies()
    }

    /// E186-M1: `now`: seconds since 1970. Returns whether it is one that can be.
    pub fn put_cookie(&self, cookie: &Cookie, now: f64) -> bool {
        self.http.put_cookie(cookie, now)
    }

    /// E186-M1: forget those cookies.
    pub fn drop_cookies(&self, which: impl Fn(&Cookie) -> bool) {
        self.http.drop_cookies(which);
    }

    /// Default HTTP timeout (30 s).
    pub fn new() -> Self {
        RouterLoader {
            local: LocalLoader,
            http: HttpLoader::new(),
            data: DataLoader,
            pool: Arc::default(),
        }
    }

    /// With a custom HTTP timeout (CLI `--timeout`).
    pub fn with_timeout(timeout: Duration) -> Self {
        RouterLoader {
            local: LocalLoader,
            http: HttpLoader::with_timeout(timeout),
            data: DataLoader,
            pool: Arc::default(),
        }
    }
}

impl RouterLoader {
    /// E97-M1: for WPT runs — WPT's test hosts resolve to 127.0.0.1
    /// (`HttpLoader::for_wpt`).
    pub fn for_wpt(timeout: Duration) -> Self {
        RouterLoader {
            local: LocalLoader,
            http: HttpLoader::for_wpt(timeout),
            data: DataLoader,
            pool: Arc::default(),
        }
    }
}

impl Default for RouterLoader {
    fn default() -> Self {
        Self::new()
    }
}

impl ResourceLoader for RouterLoader {
    fn fetch(&self, url: &Url) -> Result<Resource, LoadError> {
        self.fetch_if(url, &|_| true)
    }

    fn fetch_if(&self, url: &Url, may: &dyn Fn(&Url) -> bool) -> Result<Resource, LoadError> {
        match url.scheme() {
            "file" => self.local.fetch(url),
            "http" | "https" => self.http.fetch_if(url, may),
            "data" => self.data.fetch(url),
            "blob" => crate::blob_store::fetch(url), // E98-M4
            other => Err(LoadError::UnsupportedScheme(other.to_string())),
        }
    }

    fn document(&self, url: &Url, may: &dyn Fn(&Url) -> bool) -> Result<Resource, LoadError> {
        match url.scheme() {
            "http" | "https" => self.http.document(url, may),
            _ => self.fetch_if(url, may),
        }
    }

    fn background(&self) -> Option<&RouterLoader> {
        Some(self)
    }

    fn post(&self, url: &Url, content_type: &str, body: &[u8]) -> Result<Resource, LoadError> {
        self.post_if(url, content_type, body, &|_| true)
    }

    fn post_if(
        &self,
        url: &Url,
        content_type: &str,
        body: &[u8],
        may: &dyn Fn(&Url) -> bool,
    ) -> Result<Resource, LoadError> {
        match url.scheme() {
            "http" | "https" => self.http.post_if(url, content_type, body, may),
            other => Err(LoadError::UnsupportedScheme(other.to_string())),
        }
    }

    /// E98-M5: `fetch` / XHR requests: http(s) to the HTTP loader (any
    /// method, headers, status), the rest over `fetch`.
    fn request(&self, req: &NetRequest) -> Result<NetResponse, LoadError> {
        match req.url.scheme() {
            "http" | "https" => self.http.request(req),
            _ => crate::loader::request_by_fetch(self, req),
        }
    }

    /// Only http(s) pages have cookies.
    fn cookies(&self, url: &Url) -> String {
        match url.scheme() {
            "http" | "https" => self.http.cookies(url),
            _ => String::new(),
        }
    }

    fn cookies_from(&self, url: &Url, site: &Url) -> String {
        match url.scheme() {
            "http" | "https" => self.http.cookies_from(url, site),
            _ => String::new(),
        }
    }

    fn set_cookie(&self, url: &Url, cookie: &str) {
        if matches!(url.scheme(), "http" | "https") {
            self.http.set_cookie(url, cookie)
        }
    }

    /// E90-M7: with any http(s) URL in the list, the fetches overlap on up to
    /// `FETCH_THREADS` scoped threads, each taking the next URL in turn; a
    /// purely local list is fetched in order here.
    fn fetch_many(&self, urls: &[Url]) -> Vec<Result<Resource, LoadError>> {
        self.fetch_many_if(urls, &|_, _| true)
    }

    fn fetch_many_if(&self, urls: &[Url], may: &MayFollow) -> Vec<Result<Resource, LoadError>> {
        if !urls.iter().any(|u| matches!(u.scheme(), "http" | "https")) {
            return urls.iter().map(|u| self.fetch(u)).collect();
        }
        let out: Mutex<Vec<_>> = Mutex::new(urls.iter().map(|_| None).collect());
        self.parallel(urls.len(), &|net, i| {
            let res = net.fetch_if(&urls[i], &|to| may(&urls[i], to));
            out.lock().unwrap_or_else(PoisonError::into_inner)[i] = Some(res);
        });
        let out = out.into_inner().unwrap_or_else(PoisonError::into_inner);
        // Loaders never panic; a lost result still comes back as an error.
        let lost = |u: &Url| Err(LoadError::Network(format!("fetch thread failed: {u}")));
        out.into_iter()
            .zip(urls)
            .map(|(r, u)| r.unwrap_or_else(|| lost(u)))
            .collect()
    }

    /// On up to `FETCH_THREADS` scoped threads, each taking the next job in turn.
    fn parallel(&self, n: usize, job: &Job) {
        let next = AtomicUsize::new(0);
        let take = || loop {
            match next.fetch_add(1, Ordering::Relaxed) {
                i if i < n => job(self, i),
                _ => break,
            }
        };
        std::thread::scope(|s| {
            let workers: Vec<_> = (0..FETCH_THREADS.min(n)).map(|_| s.spawn(take)).collect();
            for w in workers {
                let _ = w.join(); // loaders never panic
            }
        });
    }
}

/// Concurrent fetches per `fetch_many` (browsers open six per host).
const FETCH_THREADS: usize = 6;
/// E162-M1: and with all hosts together.
const MAX_THREADS: usize = 32;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unsupported_scheme_is_rejected() {
        let r = RouterLoader::new();
        match r.fetch(&Url::parse("ftp://h/x").unwrap()) {
            Err(LoadError::UnsupportedScheme(s)) => assert_eq!(s, "ftp"),
            other => panic!("expected UnsupportedScheme, got {other:?}"),
        }
    }

    #[test]
    fn file_scheme_routes_to_local() {
        let dir = std::env::temp_dir().join(format!("starfish-router-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("r.txt");
        std::fs::write(&path, b"local-bytes").unwrap();
        let url = Url::from_file_path(&path).unwrap();
        let res = RouterLoader::new().fetch(&url).unwrap();
        assert_eq!(res.bytes, b"local-bytes");
    }

    #[test]
    fn data_scheme_routes_to_data() {
        let res = RouterLoader::new()
            .fetch(&Url::parse("data:,hi").unwrap())
            .unwrap();
        assert_eq!(res.bytes, b"hi");
    }

    #[test]
    fn http_scheme_routes_to_http() {
        // A loopback fixture proves http URLs reach the HttpLoader.
        let server = tiny_http::Server::http("127.0.0.1:0").unwrap();
        let port = server.server_addr().to_ip().unwrap().port();
        let handle = std::thread::spawn(move || {
            if let Ok(req) = server.recv() {
                let resp = tiny_http::Response::from_data(b"http-bytes".to_vec());
                let _ = req.respond(resp);
            }
        });
        let url = Url::parse(&format!("http://127.0.0.1:{port}/x")).unwrap();
        let res = RouterLoader::new().fetch(&url).unwrap();
        assert_eq!(res.bytes, b"http-bytes");
        let _ = handle.join();
    }
}

#[cfg(test)]
mod e90_tests {
    use super::*;
    use crate::cache::CachingLoader;
    use crate::csp::Csp;
    use crate::fetch::{self, Client, Load};
    use std::collections::HashMap;
    use std::sync::{Arc, Mutex};

    /// `CachingLoader::prefetch` over a `RouterLoader`: a loopback server that
    /// answers each request after 100 ms on its own thread sees the requests
    /// overlap, each URL once, and the later `fetch`es are served from cache.
    #[test]
    fn prefetch_fetches_concurrently_each_url_once() {
        let server = Arc::new(tiny_http::Server::http("127.0.0.1:0").unwrap());
        let port = server.server_addr().to_ip().unwrap().port();
        let hits = Arc::new(Mutex::new(HashMap::<String, u32>::new()));
        let (live, peak) = (Arc::new(AtomicUsize::new(0)), Arc::new(AtomicUsize::new(0)));
        let (srv, h, l, p) = (server.clone(), hits.clone(), live.clone(), peak.clone());
        std::thread::spawn(move || {
            for req in srv.incoming_requests() {
                let (h, l, p) = (h.clone(), l.clone(), p.clone());
                std::thread::spawn(move || {
                    p.fetch_max(l.fetch_add(1, Ordering::SeqCst) + 1, Ordering::SeqCst);
                    *h.lock().unwrap().entry(req.url().to_string()).or_default() += 1;
                    std::thread::sleep(Duration::from_millis(100));
                    l.fetch_sub(1, Ordering::SeqCst);
                    let body = req.url().as_bytes().to_vec();
                    let any = "Access-Control-Allow-Origin: *".parse::<tiny_http::Header>();
                    let resp = tiny_http::Response::from_data(body);
                    let _ = req.respond(resp.with_header(any.unwrap()));
                });
            }
        });
        let url = |p: &str| Url::parse(&format!("http://127.0.0.1:{port}{p}")).unwrap();
        let urls = ["/a.css", "/b.js", "/c.png", "/d.png", "/a.css"].map(url);

        let loader = CachingLoader::new(RouterLoader::new());
        loader.prefetch(&urls);
        for u in &urls {
            assert_eq!(loader.fetch(u).unwrap().bytes, u.path().as_bytes());
        }
        // E145-M7: so do requests with CORS, from another origin.
        assert!(peak.swap(0, Ordering::SeqCst) > 1, "requests overlapped");
        let page = Url::parse("http://page.test/").unwrap();
        let (client, csp) = (Client::of(&page, &Csp::default(), false), Csp::default());
        let urls = ["/1.js", "/2.js", "/3.js", "/1.js"].map(url);
        let asks = urls.iter().map(|url| Load {
            crossorigin: Some(""),
            ..Load::plain(&client, &csp, "script-src", url)
        });
        let asks: Vec<Load> = asks.collect();
        fetch::prefetch(&loader, &asks);
        assert!(asks.iter().all(|ask| fetch::load(&loader, ask).is_ok_and(|(_, own)| own)));
        server.unblock();

        assert!(peak.load(Ordering::SeqCst) > 1, "requests overlapped");
        let hits = hits.lock().unwrap();
        assert_eq!(hits.len(), 7, "{hits:?}");
        assert!(
            hits.values().all(|&n| n == 1),
            "each URL fetched once: {hits:?}"
        );
    }
}
