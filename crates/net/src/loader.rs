//! The `ResourceLoader` trait, its `LoadError` value type, and `LocalLoader`
//! (`file://` only in M1). Implementations never panic — every failure is a
//! `LoadError` value.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use url::Url;

/// A resource-load failure, carried as a value (callers decide whether to skip
/// or surface it). No variant ever results from a panic.
#[derive(Debug)]
pub enum LoadError {
    /// The resource does not exist (e.g. a `file://` path not found).
    NotFound(Url),
    /// An I/O error while reading (permissions, mid-read failure, cwd lookup).
    Io(std::io::Error),
    /// A scheme no loader handles yet (`http`/`https` in M1, `data:` in M1/M2).
    UnsupportedScheme(String),
    /// A `file://` URL that doesn't map to a local path (a host is present, …).
    BadPath(PathBuf),
    /// A relative `href` that failed to resolve against the base.
    BadUrl(url::ParseError),
    /// A non-2xx HTTP final status (after redirects).
    Http { status: u16, url: Url },
    /// The request exceeded the connect/read timeout.
    Timeout(Url),
    /// A transport-level failure (DNS, connect refused, TLS, redirect loop,
    /// over-size body) — the message carries the cause.
    Network(String),
    /// A malformed `data:` URL — no comma, bad base64, or over the size cap.
    BadDataUrl(Url),
}

impl std::fmt::Display for LoadError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            LoadError::NotFound(u) => write!(f, "resource not found: {u}"),
            LoadError::Io(e) => write!(f, "i/o error: {e}"),
            LoadError::UnsupportedScheme(s) => {
                write!(f, "{s}:// URLs are not supported yet")
            }
            LoadError::BadPath(p) => write!(f, "not a local path: {}", p.display()),
            LoadError::BadUrl(e) => write!(f, "bad URL: {e}"),
            LoadError::Http { status, url } => write!(f, "HTTP {status} for {url}"),
            LoadError::Timeout(u) => write!(f, "request timed out: {u}"),
            LoadError::Network(m) => write!(f, "network error: {m}"),
            LoadError::BadDataUrl(u) => write!(f, "malformed data: URL: {u}"),
        }
    }
}

/// E93-M6: so a cached outcome (`CachingLoader`) keeps its error kind.
// shortcut: an `Io` error is rebuilt from its kind and message (the inner
// `std::io::Error` is not `Clone`); share it via `Arc` if a caller needs it.
impl Clone for LoadError {
    fn clone(&self) -> Self {
        match self {
            LoadError::NotFound(u) => LoadError::NotFound(u.clone()),
            LoadError::Io(e) => LoadError::Io(std::io::Error::new(e.kind(), e.to_string())),
            LoadError::UnsupportedScheme(s) => LoadError::UnsupportedScheme(s.clone()),
            LoadError::BadPath(p) => LoadError::BadPath(p.clone()),
            LoadError::BadUrl(e) => LoadError::BadUrl(*e),
            LoadError::Http { status, url } => LoadError::Http {
                status: *status,
                url: url.clone(),
            },
            LoadError::Timeout(u) => LoadError::Timeout(u.clone()),
            LoadError::Network(m) => LoadError::Network(m.clone()),
            LoadError::BadDataUrl(u) => LoadError::BadDataUrl(u.clone()),
        }
    }
}

impl std::error::Error for LoadError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            LoadError::Io(e) => Some(e),
            LoadError::BadUrl(e) => Some(e),
            _ => None,
        }
    }
}

/// A fetched resource: the raw bytes plus an optional content type. M1 fills
/// `content_type` only when a loader knows it cheaply (`LocalLoader` leaves it
/// `None`). The field is carried now so M2's `HttpLoader` can populate it from
/// the `Content-Type` header without changing the trait.
///
/// `final_url` is the resource's location *after* any HTTP redirects (the
/// `HttpLoader` sets it from the final response URI; `LocalLoader` sets the
/// requested file URL). Callers use it as the base for resolving the document's
/// relative sub-resources, so a 302 from `/` → `/sub/page` resolves a relative
/// `theme.css` against `/sub/` rather than the original input URL.
///
/// `Clone` is derived (all fields are `Clone`) so the `CachingLoader` can hand
/// an owned copy of a memoized resource back on every cache hit.
#[derive(Debug, Clone)]
pub struct Resource {
    pub bytes: Vec<u8>,
    pub content_type: Option<String>,
    pub final_url: Option<Url>,
    /// E102-M5: the response headers (lowercase names) when the loader has
    /// them (`HttpLoader`); empty otherwise. E145-M3: with a [`HOP`] for each
    /// redirect it followed.
    pub headers: Vec<(String, String)>,
}

impl Resource {
    fn empty() -> Self {
        Resource {
            bytes: Vec::new(),
            content_type: None,
            final_url: None,
            headers: Vec::new(),
        }
    }

    /// E102-M5: every value of header `name`, comma-joined lists split.
    pub fn header_values<'a>(&'a self, name: &'a str) -> impl Iterator<Item = &'a str> + 'a {
        let named = self
            .headers
            .iter()
            .filter(move |(n, _)| n.eq_ignore_ascii_case(name));
        // Trimmed of HTTP whitespace only (a vertical tab stays part of it).
        let http_ws = |c: char| c == ' ' || c == '\t';
        named.flat_map(|(_, v)| v.split(',')).map(move |v| v.trim_matches(http_ws))
    }

    /// E145-M3: the URLs redirects led to, and the final one.
    pub fn hops(&self) -> impl Iterator<Item = Url> + '_ {
        let hops = self.headers.iter().filter(|(n, _)| n == HOP);
        hops.filter_map(|(_, u)| Url::parse(u).ok()).chain(self.final_url.clone())
    }

    /// E102-M5: Fetch §2.10 "should response to request be blocked due to
    /// nosniff?": with `X-Content-Type-Options: nosniff`, a script (`script`)
    /// needs a JavaScript MIME type and a stylesheet `text/css`.
    pub fn blocked_by_nosniff(&self, script: bool) -> bool {
        let nosniff = self.header_values("x-content-type-options").next();
        if !nosniff.is_some_and(|v| v.eq_ignore_ascii_case("nosniff")) {
            return false;
        }
        let ct = self.content_type.as_deref().unwrap_or_default();
        if !script {
            return mime_essence(ct) != "text/css";
        }
        !is_javascript(ct)
    }
}

impl Resource {
    /// E231-M8: whether what `url` gave is no style sheet, by its type. `quirks`: the URL of
    /// a document in quirks mode, where one of its own origin may have any.
    pub fn refused_as_sheet(&self, url: &Url, quirks: Option<&Url>) -> bool {
        let own = |d: &Url| std::iter::once(url.clone()).chain(self.hops()).all(|u| u.origin() == d.origin());
        let other = self.content_type.as_deref().map(mime_essence).is_some_and(|t| t.contains('/') && t != "text/css");
        self.blocked_by_nosniff(false) || other && !quirks.is_some_and(own)
    }
}

/// `text/html` of `text/HTML; charset=utf-8`.
pub fn mime_essence(content_type: &str) -> String {
    content_type.split(';').next().unwrap_or_default().trim().to_ascii_lowercase()
}

/// MIME Sniffing §4.6 "JavaScript MIME type".
pub fn is_javascript(content_type: &str) -> bool {
    let js = [
        "application/ecmascript",
        "application/javascript",
        "application/x-ecmascript",
        "application/x-javascript",
        "text/ecmascript",
        "text/javascript",
        "text/javascript1.0",
        "text/javascript1.1",
        "text/javascript1.2",
        "text/javascript1.3",
        "text/javascript1.4",
        "text/javascript1.5",
        "text/jscript",
        "text/livescript",
        "text/x-ecmascript",
        "text/x-javascript",
    ];
    js.contains(&mime_essence(content_type).as_str())
}
/// E145-M3: the name `Resource::headers` files the URL of each followed redirect
/// under. No header a server sends has a `:` in its name.
pub(crate) const HOP: &str = ":hop";

/// E145-M3: what [`crate::fetch::load`] got with CORS, by who asked for what: the
/// origin, whether with cookies, and the URL.
pub(crate) type CorsKey = (String, bool, Url);

/// (E162-M1: a clone is the same cache, for a load on a thread.)
#[derive(Default, Clone)]
pub struct CorsCache {
    answers: Arc<Mutex<Answers>>,
    preflights: Arc<Mutex<Preflights>>,
}

type Answers = HashMap<CorsKey, Result<Resource, LoadError>>;
/// What servers agreed to when they were asked first, for the time they said.
type Preflights = HashMap<CorsKey, Preflight>;

impl CorsCache {
    pub(crate) fn answers(&self) -> MutexGuard<'_, Answers> {
        self.answers.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(crate) fn preflights(&self) -> MutexGuard<'_, Preflights> {
        self.preflights.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// The methods and headers of one such answer.
pub(crate) struct Preflight {
    pub until: std::time::Instant,
    pub methods: Vec<String>,
    pub headers: Vec<String>,
}

/// E145-M3: may a load of the first URL follow a redirect to the second?
pub type MayFollow<'a> = dyn Fn(&Url, &Url) -> bool + Sync + 'a;

/// E145-M7: one of the jobs of [`ResourceLoader::parallel`].
pub type Job<'a> = dyn Fn(&dyn ResourceLoader, usize) + Sync + 'a;

/// E98-M5: what `fetch` / `XMLHttpRequest` send: any method, request
/// headers (values are byte strings: one `char` ≤ U+00FF per byte), a body.
#[derive(Debug, Clone)]
pub struct NetRequest {
    pub method: String,
    pub url: Url,
    pub headers: Vec<(String, String)>,
    pub body: Option<Vec<u8>>,
    /// Send the jar's cookies and store `Set-Cookie`s (credentials mode).
    pub credentials: bool,
    pub redirect: Redirect,
    /// E102-M5: the URL of the document that sent it (the site for cookies:
    /// a cross-site request leaves out SameSite=Strict / Lax cookies); `None`
    /// for a navigation or a document's own subresource loads.
    // shortcut: `ResourceLoader::fetch` (sheets, images, scripts) carries no
    // site, so SameSite holds for `fetch` / XHR only; pass it if a page needs it.
    pub site: Option<Url>,
}

/// E98-M5: a request's redirect mode (Fetch §2.2.5).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Redirect {
    Follow,
    /// A redirect is a network error.
    Error,
    /// The redirect response itself is returned.
    Manual,
}

/// E98-M5: a response of any status with its headers in order (values are
/// byte strings, as in [`NetRequest`]).
#[derive(Debug, Clone)]
pub struct NetResponse {
    pub status: u16,
    pub status_text: String,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
    /// The final URL, after redirects.
    pub url: Url,
    pub redirected: bool,
}

/// Fetches the bytes of a resource named by an absolute `Url`. Implementations
/// MUST NOT panic — every failure is a `LoadError`. The `&self` receiver lets a
/// loader hold config/cache and be shared as `&dyn ResourceLoader`, so an
/// `HttpLoader` (M2) and a scheme-routing composite are drop-in additions.
pub trait ResourceLoader {
    fn fetch(&self, url: &Url) -> Result<Resource, LoadError>;

    /// E145-M3: as `fetch`, but a redirect is followed only where `may` allows.
    /// The default asks once the redirects have been followed.
    fn fetch_if(&self, url: &Url, may: &dyn Fn(&Url) -> bool) -> Result<Resource, LoadError> {
        let res = self.fetch(url)?;
        let to = res.hops().find(|to| to != url && !may(to));
        to.map_or(Ok(res), |to| Err(redirect_refused(&to)))
    }

    /// E170-M1: `fetch_if` for a document to show: the server is told so, and a page that
    /// comes with an error status is one as well.
    fn document(&self, url: &Url, may: &dyn Fn(&Url) -> bool) -> Result<Resource, LoadError> {
        self.fetch_if(url, may)
    }

    /// Send `body` with a POST request. The default refuses: only loaders
    /// that talk to a server can post.
    fn post(&self, url: &Url, _content_type: &str, _body: &[u8]) -> Result<Resource, LoadError> {
        Err(LoadError::UnsupportedScheme(url.scheme().to_string()))
    }

    /// E98-M5: send `req` and return the response whatever its status (a
    /// network error is `Err`). The default maps GET / HEAD to `fetch` and
    /// POST to `post` (other methods only off HTTP), so the only response
    /// header it knows is `Content-Type`.
    fn request(&self, req: &NetRequest) -> Result<NetResponse, LoadError> {
        request_by_fetch(self, req)
    }

    /// E145-M7: `post` that follows only the redirects `may` allows.
    fn post_if(
        &self,
        url: &Url,
        content_type: &str,
        body: &[u8],
        may: &dyn Fn(&Url) -> bool,
    ) -> Result<Resource, LoadError> {
        let res = self.post(url, content_type, body)?;
        let to = res.hops().find(|to| to != url && !may(to));
        to.map_or(Ok(res), |to| Err(redirect_refused(&to)))
    }

    /// E145-M2: the cookies a request to `url` from a page at `site` carries.
    fn cookies_from(&self, url: &Url, _site: &Url) -> String {
        self.cookies(url)
    }

    /// What `document.cookie` reads on a page at `url` (`a=1; b=2`): the
    /// cookies a request to `url` would carry, without the HttpOnly ones. The
    /// default keeps no cookies.
    fn cookies(&self, _url: &Url) -> String {
        String::new()
    }

    /// `document.cookie = cookie` on a page at `url` (one `Set-Cookie` value;
    /// it cannot set HttpOnly). The default drops it.
    fn set_cookie(&self, _url: &Url, _cookie: &str) {}

    /// E145-M3: where answers to CORS requests of elements are kept, if they are.
    fn cors_cache(&self) -> Option<&CorsCache> {
        None
    }

    /// E162-M1: what loads on threads, if this one can.
    fn background(&self) -> Option<&crate::RouterLoader> {
        None
    }

    /// E162-M1: the loads on their way, if it keeps answers.
    fn flights(&self) -> Option<&crate::Flights> {
        None
    }

    /// E162-M1: `fetch` has the answer already.
    fn has(&self, _url: &Url) -> bool {
        false
    }

    /// E90-M7: a hint that `urls` will be fetched soon, so a caching loader
    /// can fetch them together (concurrently) ahead of the sequential `fetch`
    /// calls. The default does nothing.
    fn prefetch(&self, _urls: &[Url]) {}

    /// E145-M3: `prefetch` that follows only the redirects `may` allows.
    fn prefetch_if(&self, urls: &[Url], _may: &MayFollow) {
        self.prefetch(urls);
    }

    /// E145-M3: `fetch_many` that follows only the redirects `may` allows.
    fn fetch_many_if(&self, urls: &[Url], may: &MayFollow) -> Vec<Result<Resource, LoadError>> {
        urls.iter().map(|u| self.fetch_if(u, &|to| may(u, to))).collect()
    }

    /// E145-M7: run `job` for each number below `n`, several at once, with a loader
    /// that does not cache. A hint as `prefetch`: the default does nothing.
    fn parallel(&self, _n: usize, _job: &Job) {}

    /// E90-M7: fetch every URL, results in `urls` order. The default fetches
    /// them one by one; a network loader may overlap them.
    fn fetch_many(&self, urls: &[Url]) -> Vec<Result<Resource, LoadError>> {
        urls.iter().map(|u| self.fetch(u)).collect()
    }
}

pub(crate) fn redirect_refused(to: &Url) -> LoadError {
    LoadError::Network(format!("redirect refused: {to}"))
}

/// E98-M5: [`ResourceLoader::request`] over `fetch` / `post` (the trait's
/// default, also for loaders that route only some schemes elsewhere).
pub(crate) fn request_by_fetch<L: ResourceLoader + ?Sized>(
    loader: &L,
    req: &NetRequest,
) -> Result<NetResponse, LoadError> {
    let http = matches!(req.url.scheme(), "http" | "https");
    let res = match req.method.as_str() {
        "POST" if http => {
            let mut ct = req.headers.iter();
            let ct = ct.find(|(n, _)| n.eq_ignore_ascii_case("content-type"));
            let body = req.body.as_deref().unwrap_or_default();
            loader.post(&req.url, ct.map_or("", |(_, v)| v.as_str()), body)
        }
        "GET" | "HEAD" => loader.fetch(&req.url),
        _ if !http => loader.fetch(&req.url),
        m => return Err(LoadError::Network(format!("{m} is not supported"))),
    };
    let (status, res) = match res {
        Ok(r) => (200, r),
        Err(LoadError::Http { status, .. }) => (status, Resource::empty()),
        // A missing local file reads as a 404 (as `fetch` always did).
        Err(LoadError::NotFound(_)) => (404, Resource::empty()),
        Err(e) => return Err(e),
    };
    let content_type = res.content_type.map(|ct| ("content-type".to_string(), ct));
    Ok(NetResponse {
        status,
        status_text: if status == 200 { "OK" } else { "" }.to_string(),
        headers: content_type.into_iter().collect(),
        body: if req.method == "HEAD" {
            Vec::new()
        } else {
            res.bytes
        },
        url: res.final_url.unwrap_or_else(|| req.url.clone()),
        redirected: false,
    })
}

/// A shared loader is a loader (a live `Page` shares it with its scripts).
impl<T: ResourceLoader + ?Sized> ResourceLoader for std::rc::Rc<T> {
    fn fetch(&self, url: &Url) -> Result<Resource, LoadError> {
        (**self).fetch(url)
    }
    fn post(&self, url: &Url, content_type: &str, body: &[u8]) -> Result<Resource, LoadError> {
        (**self).post(url, content_type, body)
    }
    fn request(&self, req: &NetRequest) -> Result<NetResponse, LoadError> {
        (**self).request(req)
    }
    fn cookies(&self, url: &Url) -> String {
        (**self).cookies(url)
    }
    fn set_cookie(&self, url: &Url, cookie: &str) {
        (**self).set_cookie(url, cookie)
    }
    fn prefetch(&self, urls: &[Url]) {
        (**self).prefetch(urls)
    }
    fn parallel(&self, n: usize, job: &Job) {
        (**self).parallel(n, job)
    }
    fn post_if(
        &self,
        url: &Url,
        content_type: &str,
        body: &[u8],
        may: &dyn Fn(&Url) -> bool,
    ) -> Result<Resource, LoadError> {
        (**self).post_if(url, content_type, body, may)
    }
    fn fetch_many(&self, urls: &[Url]) -> Vec<Result<Resource, LoadError>> {
        (**self).fetch_many(urls)
    }
    fn fetch_if(&self, url: &Url, may: &dyn Fn(&Url) -> bool) -> Result<Resource, LoadError> {
        (**self).fetch_if(url, may)
    }
    fn document(&self, url: &Url, may: &dyn Fn(&Url) -> bool) -> Result<Resource, LoadError> {
        (**self).document(url, may)
    }
    fn cookies_from(&self, url: &Url, site: &Url) -> String {
        (**self).cookies_from(url, site)
    }
    fn cors_cache(&self) -> Option<&CorsCache> {
        (**self).cors_cache()
    }
    fn background(&self) -> Option<&crate::RouterLoader> {
        (**self).background()
    }
    fn flights(&self) -> Option<&crate::Flights> {
        (**self).flights()
    }
    fn has(&self, url: &Url) -> bool {
        (**self).has(url)
    }
    fn prefetch_if(&self, urls: &[Url], may: &MayFollow) {
        (**self).prefetch_if(urls, may)
    }
    fn fetch_many_if(&self, urls: &[Url], may: &MayFollow) -> Vec<Result<Resource, LoadError>> {
        (**self).fetch_many_if(urls, may)
    }
}

/// A borrowed loader is a loader, so owners (`Page`) can take either.
impl<T: ResourceLoader + ?Sized> ResourceLoader for &T {
    fn fetch(&self, url: &Url) -> Result<Resource, LoadError> {
        (**self).fetch(url)
    }
    fn post(&self, url: &Url, content_type: &str, body: &[u8]) -> Result<Resource, LoadError> {
        (**self).post(url, content_type, body)
    }
    fn request(&self, req: &NetRequest) -> Result<NetResponse, LoadError> {
        (**self).request(req)
    }
    fn cookies(&self, url: &Url) -> String {
        (**self).cookies(url)
    }
    fn set_cookie(&self, url: &Url, cookie: &str) {
        (**self).set_cookie(url, cookie)
    }
    fn prefetch(&self, urls: &[Url]) {
        (**self).prefetch(urls)
    }
    fn parallel(&self, n: usize, job: &Job) {
        (**self).parallel(n, job)
    }
    fn post_if(
        &self,
        url: &Url,
        content_type: &str,
        body: &[u8],
        may: &dyn Fn(&Url) -> bool,
    ) -> Result<Resource, LoadError> {
        (**self).post_if(url, content_type, body, may)
    }
    fn fetch_many(&self, urls: &[Url]) -> Vec<Result<Resource, LoadError>> {
        (**self).fetch_many(urls)
    }
    fn fetch_if(&self, url: &Url, may: &dyn Fn(&Url) -> bool) -> Result<Resource, LoadError> {
        (**self).fetch_if(url, may)
    }
    fn document(&self, url: &Url, may: &dyn Fn(&Url) -> bool) -> Result<Resource, LoadError> {
        (**self).document(url, may)
    }
    fn cookies_from(&self, url: &Url, site: &Url) -> String {
        (**self).cookies_from(url, site)
    }
    fn cors_cache(&self) -> Option<&CorsCache> {
        (**self).cors_cache()
    }
    fn background(&self) -> Option<&crate::RouterLoader> {
        (**self).background()
    }
    fn flights(&self) -> Option<&crate::Flights> {
        (**self).flights()
    }
    fn has(&self, url: &Url) -> bool {
        (**self).has(url)
    }
    fn prefetch_if(&self, urls: &[Url], may: &MayFollow) {
        (**self).prefetch_if(urls, may)
    }
    fn fetch_many_if(&self, urls: &[Url], may: &MayFollow) -> Vec<Result<Resource, LoadError>> {
        (**self).fetch_many_if(urls, may)
    }
}

/// Reads `file://` URLs from the local filesystem. The only loader in M1.
#[derive(Clone)]
pub struct LocalLoader;

impl ResourceLoader for LocalLoader {
    fn fetch(&self, url: &Url) -> Result<Resource, LoadError> {
        match url.scheme() {
            "file" => {
                let path = file_path_of(url)
                    .ok_or_else(|| LoadError::BadPath(PathBuf::from(url.path())))?;
                match std::fs::read(&path) {
                    Ok(bytes) => Ok(Resource {
                        bytes,
                        content_type: None,
                        final_url: Some(url.clone()),
                        headers: Vec::new(),
                    }),
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                        Err(LoadError::NotFound(url.clone()))
                    }
                    Err(e) => Err(LoadError::Io(e)),
                }
            }
            other => Err(LoadError::UnsupportedScheme(other.to_string())),
        }
    }
}

/// The filesystem path a `file://` URL refers to, or `None` if `url` is not a
/// `file:` URL (or has a host / is otherwise not a local path). `to_file_path`
/// strips the scheme, percent-decodes, and rejects a non-empty host on Unix.
pub(crate) fn file_path_of(url: &Url) -> Option<PathBuf> {
    if url.scheme() != "file" {
        return None;
    }
    url.to_file_path().ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU32, Ordering};

    fn temp_dir() -> PathBuf {
        static N: AtomicU32 = AtomicU32::new(0);
        let n = N.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("starfish-net-{}-{n}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn local_loader_reads_temp_file() {
        let dir = temp_dir();
        let path = dir.join("hello.txt");
        std::fs::write(&path, b"hi there").unwrap();
        let url = Url::from_file_path(&path).unwrap();

        let res = LocalLoader.fetch(&url).expect("read ok");
        assert_eq!(res.bytes, b"hi there");
        assert_eq!(res.content_type, None);
        // final_url is the requested file URL (no redirects for file://).
        assert_eq!(res.final_url.as_ref(), Some(&url));
    }

    #[test]
    fn local_loader_missing_file_is_not_found() {
        let dir = temp_dir();
        let url = Url::from_file_path(dir.join("nope.txt")).unwrap();
        match LocalLoader.fetch(&url) {
            Err(LoadError::NotFound(_)) => {}
            other => panic!("expected NotFound, got {other:?}"),
        }
    }

    #[test]
    fn local_loader_http_is_unsupported_scheme() {
        let url = Url::parse("http://example.com/x.css").unwrap();
        match LocalLoader.fetch(&url) {
            Err(LoadError::UnsupportedScheme(s)) => assert_eq!(s, "http"),
            other => panic!("expected UnsupportedScheme, got {other:?}"),
        }
    }
}

#[cfg(test)]
mod e102_tests {
    use super::*;

    fn res(ct: &str, xcto: &str) -> Resource {
        Resource {
            bytes: Vec::new(),
            content_type: Some(ct.to_string()),
            final_url: None,
            headers: vec![("X-Content-Type-Options".to_string(), xcto.to_string())],
        }
    }

    #[test]
    fn nosniff_needs_javascript_or_css() {
        assert!(res("text/plain", "nosniff").blocked_by_nosniff(true));
        assert!(!res("text/JavaScript; charset=utf-8", "NoSniff").blocked_by_nosniff(true));
        assert!(!res("text/plain", "no").blocked_by_nosniff(true));
        assert!(res("text/javascript", " nosniff ,x").blocked_by_nosniff(false));
        assert!(!res("text/css", "nosniff").blocked_by_nosniff(false));
        // Only the first value counts, trimmed of spaces and tabs only.
        assert!(!res("x/x", "x, nosniff").blocked_by_nosniff(true));
        assert!(!res("x/x", "nosniff\u{b}").blocked_by_nosniff(true));
    }
}
