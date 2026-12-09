//! `HttpLoader` — a blocking HTTP(S) GET behind the `ResourceLoader` trait.
//!
//! Holds one configured `ureq::Agent` (rustls TLS, timeout policy, our
//! User-Agent) and one cookie jar so the document fetch and every linked
//! CSS/image reuse one client. Never panics — every failure is a `LoadError`
//! value.

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use cookie_store::{CookieStore, RawCookie};
use ureq::RequestBuilder;
use url::Url;

use crate::loader::{LoadError, Resource, ResourceLoader};

/// User-Agent advertised on every request.
const USER_AGENT: &str = concat!("starfish-rs/", env!("CARGO_PKG_VERSION"));

/// Redirect chain cap (handles `http→https`/canonical-host without looping).
const MAX_REDIRECTS: u32 = 10;

/// Hard cap on response body bytes read into memory (anti-OOM).
const MAX_BODY_BYTES: usize = 10 * 1024 * 1024; // 10 MiB

/// Default overall connect/read timeout.
const DEFAULT_TIMEOUT: Duration = Duration::from_secs(30);

/// Blocking HTTP(S) loader. A clone shares the agent and the cookie jar.
#[derive(Clone)]
pub struct HttpLoader {
    agent: ureq::Agent,
    /// The session's cookies (RFC 6265 domain/path/Secure matching).
    jar: Arc<Mutex<CookieStore>>,
    /// Hard cap on response body bytes read into memory.
    max_body_bytes: usize,
}

impl HttpLoader {
    /// Build with defaults: 10 MiB body cap, 30 s timeout, ≤10 redirects.
    pub fn new() -> Self {
        Self::with_timeout(DEFAULT_TIMEOUT)
    }

    /// Build with a caller-chosen overall timeout (CLI `--timeout`).
    pub fn with_timeout(timeout: Duration) -> Self {
        HttpLoader {
            agent: build_agent(timeout),
            jar: Arc::default(),
            max_body_bytes: MAX_BODY_BYTES,
        }
    }

    /// E97-M1: like `with_timeout`, but WPT's test hosts (`web-platform.test`,
    /// `not-web-platform.test` and their subdomains) resolve to 127.0.0.1, so
    /// `wpt serve` works without `/etc/hosts` entries.
    pub fn for_wpt(timeout: Duration) -> Self {
        let agent = ureq::Agent::with_parts(
            agent_config(timeout),
            ureq::unversioned::transport::DefaultConnector::default(),
            WptHosts::default(),
        );
        HttpLoader {
            agent,
            jar: Arc::default(),
            max_body_bytes: MAX_BODY_BYTES,
        }
    }

    /// Build with a custom body cap (test-only knob for the body-cap path).
    #[cfg(test)]
    fn with_max_body(max_body_bytes: usize) -> Self {
        HttpLoader {
            agent: build_agent(DEFAULT_TIMEOUT),
            jar: Arc::default(),
            max_body_bytes,
        }
    }
}

impl Default for HttpLoader {
    fn default() -> Self {
        Self::new()
    }
}

/// Construct the configured agent. 4xx/5xx come back as `Ok(resp)`
/// (`http_status_as_error(false)`); we map status ourselves in `fetch`.
/// Redirects come back too: `request` follows them, so each hop's cookies are
/// sent and stored.
fn build_agent(timeout: Duration) -> ureq::Agent {
    agent_config(timeout).into()
}

fn agent_config(timeout: Duration) -> ureq::config::Config {
    ureq::Agent::config_builder()
        .timeout_connect(Some(timeout))
        .timeout_recv_response(Some(timeout))
        .timeout_recv_body(Some(timeout))
        .user_agent(USER_AGENT)
        .max_redirects(0)
        .http_status_as_error(false)
        .build()
}

/// Whether `host` is one of WPT's test hosts (E97-M1).
pub fn is_wpt_host(host: &str) -> bool {
    ["web-platform.test", "not-web-platform.test"]
        .iter()
        .any(|h| host == *h || host.strip_suffix(h).is_some_and(|s| s.ends_with('.')))
}

/// E97-M1: the default resolver, except WPT's test hosts → 127.0.0.1.
#[derive(Debug, Default)]
struct WptHosts(ureq::unversioned::resolver::DefaultResolver);

impl ureq::unversioned::resolver::Resolver for WptHosts {
    fn resolve(
        &self,
        uri: &ureq::http::Uri,
        config: &ureq::config::Config,
        timeout: ureq::unversioned::transport::NextTimeout,
    ) -> Result<ureq::unversioned::resolver::ResolvedSocketAddrs, ureq::Error> {
        if !uri.host().is_some_and(is_wpt_host) {
            return self.0.resolve(uri, config, timeout);
        }
        let https = uri.scheme_str() == Some("https");
        let port = uri.port_u16().unwrap_or(if https { 443 } else { 80 });
        let mut addrs = self.empty();
        addrs.push(std::net::SocketAddr::from(([127, 0, 0, 1], port)));
        Ok(addrs)
    }
}

impl ResourceLoader for HttpLoader {
    fn fetch(&self, url: &Url) -> Result<Resource, LoadError> {
        self.request(url, None)
    }

    fn post(&self, url: &Url, content_type: &str, body: &[u8]) -> Result<Resource, LoadError> {
        self.request(url, Some((content_type, body)))
    }

    fn cookies(&self, url: &Url) -> String {
        self.cookie_string(url, false)
    }

    fn set_cookie(&self, url: &Url, cookie: &str) {
        // A control character would make every later request's Cookie header
        // invalid.
        if cookie.contains(|c: char| c.is_ascii_control() && c != '\t') {
            return;
        }
        let Ok(cookie) = cookie_store::Cookie::parse(cookie, url) else {
            return;
        };
        // A script can neither create an HttpOnly cookie nor replace one.
        let mut jar = self.jar();
        let old = jar.get(&String::from(&cookie.domain), &cookie.path, cookie.name());
        if cookie.http_only() == Some(true) || old.is_some_and(|c| c.http_only() == Some(true)) {
            return;
        }
        let _ = jar.insert(cookie.into_owned(), url);
    }
}

impl HttpLoader {
    /// GET `url` (or POST `post`'s body to it), following redirects: 307/308
    /// repeat the request at the new location, 301/302/303 fetch it with GET.
    /// Every hop carries the jar's cookies for it and stores its `Set-Cookie`s.
    fn request(&self, url: &Url, mut post: Option<(&str, &[u8])>) -> Result<Resource, LoadError> {
        let mut target = url.clone();
        for _ in 0..=MAX_REDIRECTS {
            let resp = match post {
                None => self
                    .with_cookies(self.agent.get(target.as_str()), &target)
                    .call(),
                Some((content_type, body)) => self
                    .with_cookies(self.agent.post(target.as_str()), &target)
                    .header("Content-Type", content_type)
                    .send(body),
            };
            if let Ok(r) = &resp {
                let set = r.headers().get_all("set-cookie").iter();
                let set = set.filter_map(|v| RawCookie::parse(v.to_str().ok()?.to_owned()).ok());
                self.jar().store_response_cookies(set, &target);
            }
            let status = resp.as_ref().map_or(0, |r| r.status().as_u16());
            let location = resp.as_ref().ok().and_then(|r| {
                let to = r.headers().get("location")?.to_str().ok()?;
                target.join(to).ok()
            });
            match (status, location) {
                (307 | 308, Some(to)) => target = to,
                (301..=303, Some(to)) => (target, post) = (to, None),
                _ => return self.resource(resp, &target),
            }
        }
        Err(LoadError::Network(format!("too many redirects: {url}")))
    }

    /// Add the `Cookie` header a request to `url` carries (none when empty).
    fn with_cookies<B>(&self, request: RequestBuilder<B>, url: &Url) -> RequestBuilder<B> {
        match self.cookie_string(url, true) {
            cookies if cookies.is_empty() => request,
            cookies => request.header("Cookie", cookies),
        }
    }

    /// `a=1; b=2`: the cookies a request to `url` carries (by `cookie_store`'s
    /// matching: Secure ones only over https or to localhost), HttpOnly ones
    /// only `with_http_only` (the `Cookie` header, not `document.cookie`).
    fn cookie_string(&self, url: &Url, with_http_only: bool) -> String {
        let jar = self.jar();
        let cookies = jar.matches(url).into_iter();
        let cookies = cookies.filter(|c| with_http_only || c.http_only() != Some(true));
        let pairs: Vec<String> = cookies
            .map(|c| format!("{}={}", c.name(), c.value()))
            .collect();
        pairs.join("; ")
    }

    /// The jar, locked (a panic while it was held leaves it usable).
    fn jar(&self) -> MutexGuard<'_, CookieStore> {
        self.jar.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Turn the agent's answer to a request for `url` into a `Resource`.
    fn resource(
        &self,
        resp: Result<ureq::http::Response<ureq::Body>, ureq::Error>,
        url: &Url,
    ) -> Result<Resource, LoadError> {
        // `url` is the final (post-redirect) URL: `request` followed them.
        // 4xx/5xx are Ok(resp) (mapped below). Transport failures are Err.
        let mut resp = match resp {
            Ok(resp) => resp,
            Err(e) => return Err(map_transport_error(e, url)),
        };

        // Status gate: non-2xx → LoadError::Http.
        let status = resp.status().as_u16();
        if !(200..300).contains(&status) {
            return Err(LoadError::Http {
                status,
                url: url.clone(),
            });
        }

        // Content-Type header → Resource.content_type (raw value; absent → None).
        let content_type = resp
            .headers()
            .get("content-type")
            .and_then(|v| v.to_str().ok())
            .map(|s| s.to_string());

        // Read the body with a hard byte cap (anti-OOM).
        let bytes = resp
            .body_mut()
            .with_config()
            .limit(self.max_body_bytes as u64)
            .read_to_vec()
            .map_err(|e| map_body_error(e, url))?;

        Ok(Resource {
            bytes,
            content_type,
            final_url: Some(url.clone()),
        })
    }
}

/// Map a ureq transport error to a `LoadError`. Timeouts → `Timeout`;
/// everything else (DNS, connect refused, TLS, I/O) →
/// `Network` with the cause.
fn map_transport_error(e: ureq::Error, url: &Url) -> LoadError {
    match e {
        ureq::Error::Timeout(_) => LoadError::Timeout(url.clone()),
        other => LoadError::Network(format!("{other}")),
    }
}

/// Map a body-read error. A body over the cap surfaces as `Error::BodyExceedsLimit`
/// from ureq; report it (and any other read error) as `Network`.
fn map_body_error(e: ureq::Error, url: &Url) -> LoadError {
    match e {
        ureq::Error::Timeout(_) => LoadError::Timeout(url.clone()),
        ureq::Error::BodyExceedsLimit(cap) => {
            LoadError::Network(format!("response body exceeds {cap}-byte cap"))
        }
        other => LoadError::Network(format!("{other}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cache::CachingLoader;
    use crate::data::DataLoader;
    use crate::loader::LocalLoader;
    use crate::router::RouterLoader;
    use std::rc::Rc;
    use std::sync::atomic::{AtomicU32, Ordering};
    use std::sync::Arc;
    use std::thread;

    /// A canned response a fixture route returns.
    enum Canned {
        /// (status, content_type, body bytes)
        Ok(u16, &'static str, Vec<u8>),
        /// 302 to the given path.
        Redirect(&'static str),
        /// Sleep this long before replying 200 (timeout testing).
        Slow(Duration),
    }

    /// Guard that unblocks the fixture server's `recv` loop and joins its thread
    /// on drop.
    struct ServerGuard {
        server: Arc<tiny_http::Server>,
        handle: Option<thread::JoinHandle<()>>,
    }

    impl Drop for ServerGuard {
        fn drop(&mut self) {
            self.server.unblock(); // make the blocking recv() return → thread exits
            if let Some(h) = self.handle.take() {
                let _ = h.join();
            }
        }
    }

    /// Spawn a tiny_http server on an ephemeral loopback port. `routes` maps a
    /// request path to a `Canned` response. Returns `(base_url, guard)`.
    fn serve(routes: impl Fn(&str) -> Canned + Send + 'static) -> (String, ServerGuard) {
        let server = Arc::new(tiny_http::Server::http("127.0.0.1:0").unwrap());
        let port = server.server_addr().to_ip().unwrap().port();
        let base = format!("http://127.0.0.1:{port}");

        let srv = server.clone();
        let handle = thread::spawn(move || {
            // Blocking accept loop; `ServerGuard::drop` calls `unblock()` to end it.
            while let Ok(request) = srv.recv() {
                let path = request.url().to_string();
                match routes(&path) {
                    Canned::Ok(status, ct, body) => {
                        let resp = tiny_http::Response::from_data(body)
                            .with_status_code(status)
                            .with_header(
                                tiny_http::Header::from_bytes(&b"Content-Type"[..], ct.as_bytes())
                                    .unwrap(),
                            );
                        let _ = request.respond(resp);
                    }
                    Canned::Redirect(loc) => {
                        let resp = tiny_http::Response::empty(302).with_header(
                            tiny_http::Header::from_bytes(&b"Location"[..], loc.as_bytes())
                                .unwrap(),
                        );
                        let _ = request.respond(resp);
                    }
                    Canned::Slow(d) => {
                        thread::sleep(d);
                        let _ = request.respond(tiny_http::Response::from_string("late"));
                    }
                }
            }
        });

        (
            base,
            ServerGuard {
                server,
                handle: Some(handle),
            },
        )
    }

    fn url(base: &str, path: &str) -> Url {
        Url::parse(&format!("{base}{path}")).unwrap()
    }

    #[test]
    fn get_200_text_css_captures_bytes_and_content_type() {
        let (base, _g) =
            serve(|_path| Canned::Ok(200, "text/css; charset=utf-8", b"p{color:red}".to_vec()));
        let res = HttpLoader::new().fetch(&url(&base, "/style.css")).unwrap();
        assert_eq!(res.bytes, b"p{color:red}");
        assert_eq!(res.content_type.as_deref(), Some("text/css; charset=utf-8"));
    }

    #[test]
    fn get_binary_body_round_trips() {
        // Bytes that are NOT valid UTF-8 (PNG magic + a 0xFF run): proves the
        // loader carries arbitrary binary without mangling.
        let bin: Vec<u8> = vec![
            0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 0xFF, 0xFE, 0x00,
        ];
        let bin2 = bin.clone();
        let (base, _g) = serve(move |_path| Canned::Ok(200, "image/png", bin2.clone()));
        let res = HttpLoader::new().fetch(&url(&base, "/px.png")).unwrap();
        assert_eq!(res.bytes, bin);
        assert_eq!(res.content_type.as_deref(), Some("image/png"));
    }

    #[test]
    fn redirect_302_is_followed() {
        let (base, _g) = serve(|path| match path {
            "/a" => Canned::Redirect("/b"),
            _ => Canned::Ok(200, "text/plain", b"ok".to_vec()),
        });
        let res = HttpLoader::new().fetch(&url(&base, "/a")).unwrap();
        assert_eq!(res.bytes, b"ok");
    }

    #[test]
    fn redirect_final_url_resolves_relative_subresource() {
        // `/` 302-redirects to `/sub/page.html`; the page links a RELATIVE
        // `theme.css` served at `/sub/theme.css`. The fetched document's
        // final_url must be `/sub/page.html`, and resolving `theme.css` against
        // it must give `/sub/theme.css` (not the original-root `/theme.css`).
        let (base, _g) = serve(|path| match path {
            "/" => Canned::Redirect("/sub/page.html"),
            "/sub/page.html" => Canned::Ok(
                200,
                "text/html",
                b"<link rel='stylesheet' href='theme.css'>".to_vec(),
            ),
            _ => Canned::Ok(404, "text/plain", b"nope".to_vec()),
        });
        let res = HttpLoader::new().fetch(&url(&base, "/")).unwrap();

        let final_url = res.final_url.expect("http loader sets final_url");
        assert_eq!(final_url, url(&base, "/sub/page.html"));

        // Relative href resolves against the post-redirect base, not the input.
        let css = final_url.join("theme.css").unwrap();
        assert_eq!(css, url(&base, "/sub/theme.css"));
    }

    #[test]
    fn status_404_is_http_error() {
        let (base, _g) = serve(|_| Canned::Ok(404, "text/plain", b"nope".to_vec()));
        match HttpLoader::new().fetch(&url(&base, "/missing")) {
            Err(LoadError::Http { status, .. }) => assert_eq!(status, 404),
            other => panic!("expected Http 404, got {other:?}"),
        }
    }

    #[test]
    fn status_500_is_http_error() {
        let (base, _g) = serve(|_| Canned::Ok(500, "text/plain", b"boom".to_vec()));
        match HttpLoader::new().fetch(&url(&base, "/err")) {
            Err(LoadError::Http { status, .. }) => assert_eq!(status, 500),
            other => panic!("expected Http 500, got {other:?}"),
        }
    }

    #[test]
    fn body_over_cap_is_network_error_no_oom() {
        // Serve 4 KiB; cap at 1 KiB → over-cap → Network error, no OOM.
        let (base, _g) = serve(|_| Canned::Ok(200, "application/octet-stream", vec![b'x'; 4096]));
        match HttpLoader::with_max_body(1024).fetch(&url(&base, "/big")) {
            Err(LoadError::Network(m)) => assert!(m.contains("cap"), "msg: {m}"),
            other => panic!("expected Network over-cap, got {other:?}"),
        }
    }

    #[test]
    fn timeout_is_timeout_error() {
        let (base, _g) = serve(|_| Canned::Slow(Duration::from_secs(2)));
        let loader = HttpLoader::with_timeout(Duration::from_millis(100));
        match loader.fetch(&url(&base, "/slow")) {
            Err(LoadError::Timeout(_)) => {}
            other => panic!("expected Timeout, got {other:?}"),
        }
    }

    // --- E85-M4: POST ---

    /// A server that answers `METHOD|content-type|body`; `/r<code>` redirects
    /// to `/landed` with that status. Also returns its request count.
    fn serve_echo() -> (String, ServerGuard, Arc<AtomicU32>) {
        let server = Arc::new(tiny_http::Server::http("127.0.0.1:0").unwrap());
        let port = server.server_addr().to_ip().unwrap().port();
        let hits = Arc::new(AtomicU32::new(0));
        let (srv, count) = (server.clone(), hits.clone());
        let handle = thread::spawn(move || {
            while let Ok(mut request) = srv.recv() {
                count.fetch_add(1, Ordering::Relaxed);
                let path = request.url().to_string();
                if let Some(code) = path.strip_prefix("/r") {
                    let resp = tiny_http::Response::empty(code.parse::<u16>().unwrap())
                        .with_header(
                            tiny_http::Header::from_bytes(&b"Location"[..], &b"/landed"[..])
                                .unwrap(),
                        );
                    let _ = request.respond(resp);
                    continue;
                }
                let ct = request
                    .headers()
                    .iter()
                    .find(|h| h.field.equiv("Content-Type"))
                    .map(|h| h.value.to_string())
                    .unwrap_or_default();
                let mut body = format!("{}|{ct}|", request.method()).into_bytes();
                let _ = request.as_reader().read_to_end(&mut body);
                let _ = request.respond(tiny_http::Response::from_data(body));
            }
        });
        let guard = ServerGuard {
            server,
            handle: Some(handle),
        };
        (format!("http://127.0.0.1:{port}"), guard, hits)
    }

    const FORM: &str = "application/x-www-form-urlencoded";

    #[test]
    fn post_sends_method_content_type_and_body() {
        let (base, _g, _) = serve_echo();
        let target = url(&base, "/submit?keep=1");
        let res = HttpLoader::new().post(&target, FORM, b"a=1&b=x+y").unwrap();
        assert_eq!(res.bytes, format!("POST|{FORM}|a=1&b=x+y").into_bytes());
        assert_eq!(res.final_url, Some(target.clone()));
        // An empty body, and a shared loader, post too.
        let res = Rc::new(HttpLoader::new()).post(&target, FORM, b"").unwrap();
        assert_eq!(res.bytes, format!("POST|{FORM}|").into_bytes());
    }

    #[test]
    fn post_redirects_are_followed() {
        let (base, _g, _) = serve_echo();
        // 301 / 302 / 303: the redirected page is fetched with GET, no body.
        for code in ["/r301", "/r302", "/r303"] {
            let res = HttpLoader::new()
                .post(&url(&base, code), FORM, b"a=1")
                .unwrap();
            assert_eq!(res.bytes, b"GET||", "{code}");
            assert_eq!(res.final_url, Some(url(&base, "/landed")), "{code}");
        }
        // 307 / 308: the POST is repeated at the new location.
        for code in ["/r307", "/r308"] {
            let res = HttpLoader::new()
                .post(&url(&base, code), FORM, b"a=1")
                .unwrap();
            assert_eq!(res.bytes, format!("POST|{FORM}|a=1").into_bytes(), "{code}");
            assert_eq!(res.final_url, Some(url(&base, "/landed")), "{code}");
        }
    }

    #[test]
    fn caching_loader_never_caches_posts() {
        let (base, _g, hits) = serve_echo();
        let cache = CachingLoader::new(HttpLoader::new());
        let target = url(&base, "/submit");
        let posted = format!("POST|{FORM}|a=1").into_bytes();
        assert_eq!(cache.post(&target, FORM, b"a=1").unwrap().bytes, posted);
        assert_eq!(cache.post(&target, FORM, b"a=1").unwrap().bytes, posted);
        assert_eq!(
            hits.load(Ordering::Relaxed),
            2,
            "every post reaches the server"
        );
        // A GET of the same URL is not answered from a post response…
        assert_eq!(cache.fetch(&target).unwrap().bytes, b"GET||");
        // …and is itself cached as before.
        cache.fetch(&target).unwrap();
        assert_eq!(hits.load(Ordering::Relaxed), 3);
    }

    #[test]
    fn post_is_refused_by_loaders_without_a_server() {
        let unsupported = |r: Result<Resource, LoadError>, scheme: &str| match r {
            Err(LoadError::UnsupportedScheme(s)) => assert_eq!(s, scheme),
            other => panic!("expected UnsupportedScheme, got {other:?}"),
        };
        let file = Url::parse("file:///tmp/x").unwrap();
        let data = Url::parse("data:,hi").unwrap();
        unsupported(LocalLoader.post(&file, FORM, b"a=1"), "file");
        unsupported(DataLoader.post(&data, FORM, b"a=1"), "data");
        unsupported(RouterLoader::new().post(&file, FORM, b"a=1"), "file");
        unsupported(Rc::new(LocalLoader).post(&file, FORM, b"a=1"), "file");
        // The router sends http posts to its HTTP loader.
        let (base, _g, _) = serve_echo();
        let res = RouterLoader::new()
            .post(&url(&base, "/s"), FORM, b"a=1")
            .unwrap();
        assert_eq!(res.bytes, format!("POST|{FORM}|a=1").into_bytes());
    }

    // --- E86-M2: cookies ---

    /// A server that answers with the `Cookie` header it got. `/login` also
    /// sets `sid=1; HttpOnly` and `theme=dark`; `/hop` sets `hop=1` and
    /// 302-redirects to `/echo`.
    fn serve_cookies() -> (String, ServerGuard) {
        let server = Arc::new(tiny_http::Server::http("127.0.0.1:0").unwrap());
        let port = server.server_addr().to_ip().unwrap().port();
        let srv = server.clone();
        let handle = thread::spawn(move || {
            let header = |name: &str, value: &str| {
                tiny_http::Header::from_bytes(name.as_bytes(), value.as_bytes()).unwrap()
            };
            while let Ok(request) = srv.recv() {
                let got = request
                    .headers()
                    .iter()
                    .find(|h| h.field.equiv("Cookie"))
                    .map(|h| h.value.to_string())
                    .unwrap_or_default();
                let mut resp = tiny_http::Response::from_string(got);
                match request.url() {
                    "/login" => {
                        resp.add_header(header("Set-Cookie", "sid=1; HttpOnly"));
                        resp.add_header(header("Set-Cookie", "theme=dark"));
                    }
                    "/hop" => {
                        resp = resp.with_status_code(302);
                        resp.add_header(header("Location", "/echo"));
                        resp.add_header(header("Set-Cookie", "hop=1"));
                    }
                    _ => {}
                }
                let _ = request.respond(resp);
            }
        });
        let guard = ServerGuard {
            server,
            handle: Some(handle),
        };
        (format!("http://127.0.0.1:{port}"), guard)
    }

    #[test]
    fn a_cookie_set_by_a_response_is_sent_with_the_next_request() {
        let (base, _g) = serve_cookies();
        let loader = HttpLoader::new();
        let echo = url(&base, "/echo");
        assert_eq!(loader.fetch(&echo).unwrap().bytes, b"");
        loader.fetch(&url(&base, "/login")).unwrap();
        // The HttpOnly cookie goes to the server, not to scripts.
        assert_eq!(loader.fetch(&echo).unwrap().bytes, b"sid=1; theme=dark");
        assert_eq!(loader.cookies(&echo), "theme=dark");
        // A clone shares the jar; a post carries the cookies too.
        let clone = loader.clone();
        assert_eq!(clone.cookies(&echo), "theme=dark");
        let res = clone.post(&echo, FORM, b"a=1").unwrap();
        assert_eq!(res.bytes, b"sid=1; theme=dark");
    }

    #[test]
    fn a_cookie_set_on_a_redirect_hop_reaches_the_target() {
        let (base, _g) = serve_cookies();
        let res = HttpLoader::new().fetch(&url(&base, "/hop")).unwrap();
        assert_eq!(res.bytes, b"hop=1");
        assert_eq!(res.final_url, Some(url(&base, "/echo")));
        // A posted form's redirect too.
        let res = HttpLoader::new()
            .post(&url(&base, "/hop"), FORM, b"a=1")
            .unwrap();
        assert_eq!(res.bytes, b"hop=1");
    }

    #[test]
    fn script_set_cookies_are_sent_but_never_http_only() {
        let (base, _g) = serve_cookies();
        let loader = HttpLoader::new();
        let echo = url(&base, "/echo");
        loader.fetch(&url(&base, "/login")).unwrap();
        loader.set_cookie(&echo, "js=2");
        loader.set_cookie(&echo, "theme=light; Max-Age=3600");
        // Ignored: HttpOnly, replacing an HttpOnly cookie, unparseable, a
        // control character.
        loader.set_cookie(&echo, "x=1; HttpOnly");
        loader.set_cookie(&echo, "sid=evil");
        loader.set_cookie(&echo, "no-pair");
        loader.set_cookie(&echo, "y=\u{1}");
        assert_eq!(loader.cookies(&echo), "theme=light; js=2");
        let res = loader.fetch(&echo).unwrap();
        assert_eq!(res.bytes, b"sid=1; theme=light; js=2");
    }

    #[test]
    fn secure_cookies_stay_off_plain_http() {
        let loader = HttpLoader::new();
        let https = Url::parse("https://example.com/").unwrap();
        loader.set_cookie(&https, "s=1; Secure");
        loader.set_cookie(&https, "p=2");
        assert_eq!(loader.cookies(&https), "s=1; p=2");
        let http = Url::parse("http://example.com/").unwrap();
        assert_eq!(loader.cookies(&http), "p=2");
        let other = Url::parse("https://example.org/").unwrap();
        assert_eq!(loader.cookies(&other), "");
    }

    #[test]
    fn redirect_loop_is_network_error() {
        let (base, _g) = serve(|_| Canned::Redirect("/again"));
        match HttpLoader::new().fetch(&url(&base, "/again")) {
            Err(LoadError::Network(m)) => assert!(m.contains("too many redirects"), "msg: {m}"),
            other => panic!("expected Network, got {other:?}"),
        }
    }

    #[test]
    fn connection_refused_is_network_error_no_panic() {
        // Nothing listens on port 1 of loopback.
        let u = Url::parse("http://127.0.0.1:1/x").unwrap();
        match HttpLoader::new().fetch(&u) {
            Err(LoadError::Network(_)) => {}
            other => panic!("expected Network, got {other:?}"),
        }
    }

    // E97-M1: WPT's test hosts resolve to the loopback server (a host no
    // `/etc/hosts` lists, so the resolver itself is what is tested).
    #[test]
    fn wpt_hosts_resolve_to_loopback() {
        assert!(is_wpt_host("web-platform.test"));
        assert!(is_wpt_host("www1.web-platform.test"));
        assert!(is_wpt_host("not-web-platform.test"));
        assert!(!is_wpt_host("xweb-platform.test"));
        assert!(!is_wpt_host("example.com"));
        let (base, _g) = serve(|_path| Canned::Ok(200, "text/plain", b"hi".to_vec()));
        let port = Url::parse(&base).unwrap().port().unwrap();
        let wpt = Url::parse(&format!("http://zz9.not-web-platform.test:{port}/a")).unwrap();
        let loader = HttpLoader::for_wpt(DEFAULT_TIMEOUT);
        assert_eq!(loader.fetch(&wpt).unwrap().bytes, b"hi");
        // Other hosts still go through the system resolver.
        assert_eq!(loader.fetch(&url(&base, "/b")).unwrap().bytes, b"hi");
    }
}
