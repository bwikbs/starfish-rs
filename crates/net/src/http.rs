//! `HttpLoader` — a blocking HTTP(S) GET behind the `ResourceLoader` trait.
//!
//! Holds one configured `ureq::Agent` (rustls TLS, timeout policy, our
//! User-Agent) and one cookie jar so the document fetch and every linked
//! CSS/image reuse one client. Never panics — every failure is a `LoadError`
//! value.

use std::borrow::Cow;
use std::io::Read;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use cookie_store::{CookieStore, RawCookie};
use ureq::http::request::Builder as RequestBuilder;
use url::Url;

use crate::loader::{redirect_refused, HOP};
use crate::loader::{LoadError, NetRequest, NetResponse, Redirect, Resource, ResourceLoader};
use crate::watch::{self, Sent, Verdict, Watch};

/// User-Agent advertised on every request.
pub const USER_AGENT: &str = concat!("starfish-rs/", env!("CARGO_PKG_VERSION"));

/// Redirect chain cap (handles `http→https`/canonical-host without looping).
const MAX_REDIRECTS: u32 = 10;

/// Hard cap on response body bytes read into memory (anti-OOM).
/// E165-M4: a WebAssembly module of 50 MB is not rare.
const MAX_BODY_BYTES: usize = 128 * 1024 * 1024;

/// E152-M6: and how many times that a compressed one may unpack to.
const MAX_UNPACKED: usize = 2;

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
    /// E184-M1: who is told of the requests.
    pub(crate) watch: Option<Arc<dyn Watch>>,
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
            watch: None,
        }
    }

    /// E97-M1: like `with_timeout`, but WPT's test hosts (`web-platform.test`,
    /// `not-web-platform.test` and their subdomains) resolve to 127.0.0.1, so
    /// `wpt serve` works without `/etc/hosts` entries.
    pub fn for_wpt(timeout: Duration) -> Self {
        let agent = ureq::Agent::with_parts(
            agent_config(timeout, wpt_tls()), // E102-M5: the test CA
            ureq::unversioned::transport::DefaultConnector::default(),
            WptHosts::default(),
        );
        HttpLoader {
            agent,
            jar: Arc::default(),
            max_body_bytes: MAX_BODY_BYTES,
            watch: None,
        }
    }

    /// Build with a custom body cap (test-only knob for the body-cap path).
    #[cfg(test)]
    fn with_max_body(max_body_bytes: usize) -> Self {
        HttpLoader {
            agent: build_agent(DEFAULT_TIMEOUT),
            jar: Arc::default(),
            max_body_bytes,
            watch: None,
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
    agent_config(timeout, None).into()
}

/// The agent's settings; `tls` replaces the default TLS roots (E102-M5).
fn agent_config(timeout: Duration, tls: Option<ureq::tls::TlsConfig>) -> ureq::config::Config {
    let builder = ureq::Agent::config_builder();
    let builder = match tls {
        Some(tls) => builder.tls_config(tls),
        None => builder,
    };
    builder
        .timeout_connect(Some(timeout))
        .timeout_recv_response(Some(timeout))
        .timeout_recv_body(Some(timeout))
        .user_agent(USER_AGENT)
        .max_redirects(0)
        .http_status_as_error(false)
        .allow_non_standard_methods(true) // E98-M5: `fetch` / XHR send any token
        .build()
}

/// E102-M5: `wpt serve`'s test CA (the WPT runner names its PEM file in
/// `STARFISH_WPT_CA`) as the only trusted root, so its https:// hosts load.
fn wpt_tls() -> Option<ureq::tls::TlsConfig> {
    let pem = wpt_ca()?;
    let ca = ureq::tls::Certificate::from_pem(&pem).ok()?;
    let roots = ureq::tls::RootCerts::new_with_certs(&[ca]);
    Some(ureq::tls::TlsConfig::builder().root_certs(roots).build())
}

/// The PEM file `STARFISH_WPT_CA` names.
pub(crate) fn wpt_ca() -> Option<Vec<u8>> {
    std::fs::read(std::env::var_os("STARFISH_WPT_CA")?).ok()
}

/// Whether `host` is one of WPT's test hosts (E97-M1).
pub fn is_wpt_host(host: &str) -> bool {
    ["web-platform.test", "not-web-platform.test"]
        .iter()
        .any(|h| host == *h || host.strip_suffix(h).is_some_and(|s| s.ends_with('.')))
}

/// E97-M1: the default resolver, except WPT's test hosts → 127.0.0.1.
// E102-M3: `pub(crate)` for the `sse` stream agent.
#[derive(Debug, Default)]
pub(crate) struct WptHosts(ureq::unversioned::resolver::DefaultResolver);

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
        self.load(url, None, false, &|_| true)
    }

    fn fetch_if(&self, url: &Url, may: &dyn Fn(&Url) -> bool) -> Result<Resource, LoadError> {
        self.load(url, None, false, may)
    }

    fn document(&self, url: &Url, may: &dyn Fn(&Url) -> bool) -> Result<Resource, LoadError> {
        self.load(url, None, true, may)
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
        self.load(url, Some((content_type, body)), true, may)
    }

    fn request(&self, req: &NetRequest) -> Result<NetResponse, LoadError> {
        // E184-M1: what a script asks for is no element's.
        // shortcut: an XMLHttpRequest is a "Fetch", too; tell them apart when a client does.
        let asks = |name: &str| req.headers.iter().any(|(n, _)| n.eq_ignore_ascii_case(name));
        let own = if asks("access-control-request-method") { "Preflight" } else { "Fetch" };
        self.send(req, watch::kind().unwrap_or(own), &|_| true).map(|(res, _)| res)
    }

    fn cookies(&self, url: &Url) -> String {
        self.cookie_string(url, false, None)
    }

    fn cookies_from(&self, url: &Url, site: &Url) -> String {
        self.cookie_string(url, true, Some(site))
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
        if cookie.secure() == Some(true) && !secure_origin(url) {
            return; // E102-M5
        }
        let _ = jar.insert(cookie.into_owned(), url);
    }
}

impl HttpLoader {
    /// GET `url` (or POST `post`'s body to it); a non-2xx final status is
    /// `LoadError::Http`, unless it comes with a `page` to show (E170-M1).
    fn load(
        &self,
        url: &Url,
        post: Option<(&str, &[u8])>,
        page: bool,
        may: &dyn Fn(&Url) -> bool,
    ) -> Result<Resource, LoadError> {
        let content_type = post.map(|(ct, _)| ("Content-Type".to_string(), ct.to_string()));
        // (Fetch §4.1, and what browsers send.)
        let accept = page.then(|| {
            let html = "text/html,application/xhtml+xml,application/xml;q=0.9,*/*;q=0.8";
            ("Accept".to_string(), html.to_string())
        });
        let req = NetRequest {
            method: if post.is_some() { "POST" } else { "GET" }.to_string(),
            url: url.clone(),
            headers: content_type.into_iter().chain(accept).collect(),
            body: post.map(|(_, b)| b.to_vec()),
            credentials: true,
            redirect: Redirect::Follow,
            site: None,
        };
        // (E184-M1: a page without a kind is a frame's.)
        let kind = watch::kind().unwrap_or(if page { "Document" } else { "Other" });
        let (mut res, hops) = self.send(&req, kind, may)?;
        res.headers.extend(hops.iter().map(|u| (HOP.to_string(), u.to_string())));
        // E233-M4: nor is a document what says there is none.
        let none = page && matches!(res.status, 204 | 205);
        if none || !(200..300).contains(&res.status) && (!page || res.body.is_empty()) {
            return Err(LoadError::Http {
                status: res.status,
                url: res.url,
            });
        }
        let content_type = res.headers.iter().find(|(n, _)| n == "content-type");
        Ok(Resource {
            bytes: res.body,
            content_type: content_type.map(|(_, v)| v.clone()),
            final_url: Some(res.url),
            headers: res.headers,
        })
    }

    /// Send `req`, following redirects in `Redirect::Follow` mode: 307/308
    /// repeat the request at the new location, 303 (and 301/302 after a
    /// POST) fetch it with GET and no body. With `credentials`, every hop
    /// carries the jar's cookies for it and stores its `Set-Cookie`s.
    /// E145-M3: `may` allows each redirect; the ones followed are told.
    // E98-M5: generalised from the GET / POST loop.
    fn send(
        &self,
        req: &NetRequest,
        kind: &'static str,
        may: &dyn Fn(&Url) -> bool,
    ) -> Result<(NetResponse, Vec<Url>), LoadError> {
        let Some(watch) = &self.watch else { return self.go(req, None, may) };
        let id = watch::new_id();
        let res = self.go(req, Some((&**watch, id, kind)), may);
        watch.done(id, kind, res.as_ref().map(|r| &r.0));
        res
    }

    fn go(
        &self,
        req: &NetRequest,
        watch: Option<(&dyn Watch, u64, &'static str)>,
        may: &dyn Fn(&Url) -> bool,
    ) -> Result<(NetResponse, Vec<Url>), LoadError> {
        let mut hops = Vec::new();
        let mut target = req.url.clone();
        let (mut method, mut body) = (req.method.clone(), req.body.as_deref().map(Cow::Borrowed));
        let mut redirect = None;
        let mut headers = req.headers.clone();
        for hop in 0..=MAX_REDIRECTS {
            // E184: where it goes, which the page is not told.
            let mut to = target.clone();
            if let Some((watch, id, kind)) = watch {
                let (method_, headers_, body_) = (method.as_str(), &headers[..], body.as_deref());
                let sent = Sent { id, kind, method: method_, url: &target, headers: headers_, body: body_, redirect: redirect.as_ref() };
                match watch.sent(&sent) {
                    Verdict::Go(new) => {
                        to = new.url.unwrap_or(to);
                        method = new.method.unwrap_or(method);
                        headers = new.headers.unwrap_or(headers);
                        body = new.body.map(Cow::Owned).or(body);
                    }
                    Verdict::Answer(res) => {
                        return Ok((NetResponse { url: target, redirected: hop > 0, ..res }, hops));
                    }
                    Verdict::Fail(why) => return Err(LoadError::Network(why)),
                }
            }
            let run = || {
                let mut b = ureq::http::Request::builder()
                    .method(method.as_str())
                    .uri(to.as_str());
                for (n, v) in &headers {
                    // Header values are byte strings (one char per byte).
                    b = b.header(n.as_str(), v.chars().map(|c| c as u8).collect::<Vec<u8>>());
                }
                if req.credentials {
                    b = self.with_cookies(b, &to, req.site.as_ref());
                }
                let bad = |e: ureq::http::Error| LoadError::Network(format!("bad request: {e}"));
                // A POST / PUT / PATCH without a body still sends `Content-Length: 0`.
                let empty = matches!(method.as_str(), "POST" | "PUT" | "PATCH").then_some(&[][..]);
                Ok(match body.as_deref().or(empty) {
                    Some(bytes) => self.agent.run(b.body(bytes).map_err(bad)?),
                    None => self.agent.run(b.body(ureq::SendBody::none()).map_err(bad)?),
                })
            };
            let mut resp = run()?;
            // E108-M4: a kept-alive connection may be closed by the server just
            // as it is used again. Such a request, if it is safe to repeat
            // (RFC 9112 §9.3.1), is sent again: once for each connection the
            // agent may have kept, and on a new one.
            let repeat = matches!(method.as_str(), "GET" | "HEAD" | "OPTIONS" | "PUT" | "DELETE");
            let mut kept = self.agent.config().max_idle_connections_per_host();
            while repeat && kept > 0 && resp.as_ref().is_err_and(connection_lost) {
                kept -= 1;
                resp = run()?;
            }
            if let (Ok(r), true) = (&resp, req.credentials) {
                let set = r.headers().get_all("set-cookie").iter();
                let set = set.filter_map(|v| RawCookie::parse(v.to_str().ok()?.to_owned()).ok());
                // E102-M5: no Secure cookie from an insecure origin, no
                // SameSite=Strict / Lax one from a cross-site response.
                let cross = req.site.as_ref().is_some_and(|s| !same_site(s, &to));
                let set = set.filter(|c| c.secure() != Some(true) || secure_origin(&to));
                let set = set.filter(|c| !cross || c.same_site().is_none_or(|s| s.is_none()));
                self.jar().store_response_cookies(set, &to);
            }
            let status = resp.as_ref().map_or(0, |r| r.status().as_u16());
            let location = resp.as_ref().ok().and_then(|r| {
                let to = r.headers().get("location")?.to_str().ok()?;
                target.join(to).ok()
            });
            let Some(to) = location.filter(|_| matches!(status, 301..=303 | 307 | 308)) else {
                return Ok((self.response(resp, &target, (hop > 0, method == "HEAD"))?, hops));
            };
            match req.redirect {
                Redirect::Error => {
                    return Err(LoadError::Network(format!(
                        "redirect not allowed: {target}"
                    )))
                }
                Redirect::Manual => {
                    return Ok((self.response(resp, &target, (hop > 0, method == "HEAD"))?, hops));
                }
                Redirect::Follow if !may(&to) => return Err(redirect_refused(&to)),
                Redirect::Follow => {
                    if let (Some(_), Ok(r)) = (watch, &resp) {
                        redirect = Some((target, status, header_list(r.headers())));
                    }
                    target = to;
                }
            }
            hops.push(target.clone());
            if (status == 303 && !matches!(method.as_str(), "GET" | "HEAD")) || (status <= 302 && method == "POST") {
                method = "GET".to_string();
                body = None;
                headers.retain(|(n, _)| !n.to_ascii_lowercase().starts_with("content-"));
            }
        }
        Err(LoadError::Network(format!(
            "too many redirects: {}",
            req.url
        )))
    }

    /// Add the `Cookie` header a request to `url` carries (none when empty).
    fn with_cookies(
        &self,
        request: RequestBuilder,
        url: &Url,
        site: Option<&Url>,
    ) -> RequestBuilder {
        match self.cookie_string(url, true, site) {
            cookies if cookies.is_empty() => request,
            cookies => request.header("Cookie", cookies),
        }
    }

    /// `a=1; b=2`: the cookies a request to `url` carries (by `cookie_store`'s
    /// matching: Secure ones only over https or to localhost), HttpOnly ones
    /// only `with_http_only` (the `Cookie` header, not `document.cookie`).
    /// E102-M5: a request from a document at `site` on another site leaves
    /// out SameSite=Strict / Lax cookies.
    fn cookie_string(&self, url: &Url, with_http_only: bool, site: Option<&Url>) -> String {
        let jar = self.jar();
        let cookies = jar.matches(url).into_iter();
        let cookies = cookies.filter(|c| with_http_only || c.http_only() != Some(true));
        let cross = site.is_some_and(|s| !same_site(s, url));
        let cookies = cookies.filter(|c| !cross || c.same_site().is_none_or(|s| s.is_none()));
        let pairs: Vec<String> = cookies
            .map(|c| format!("{}={}", c.name(), c.value()))
            .collect();
        pairs.join("; ")
    }

    /// The jar, locked (a panic while it was held leaves it usable).
    pub(crate) fn jar(&self) -> MutexGuard<'_, CookieStore> {
        self.jar.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Turn the agent's answer to a request for `url` (the final,
    /// post-redirect URL) into a `NetResponse`; a transport failure is `Err`.
    fn response(
        &self,
        resp: Result<ureq::http::Response<ureq::Body>, ureq::Error>,
        url: &Url,
        (redirected, head): (bool, bool),
    ) -> Result<NetResponse, LoadError> {
        let mut resp = resp.map_err(|e| map_transport_error(e, url))?;
        let status = resp.status();
        let headers = header_list(resp.headers());
        // Read the body with a hard byte cap (anti-OOM).
        let body = resp.body_mut().with_config().limit(self.max_body_bytes as u64).reader();
        let most = self.max_body_bytes * MAX_UNPACKED;
        let (mut unpacked, mut body) = (Vec::new(), body.take(most as u64 + 1));
        // E170-M4: nothing comes, whatever `Content-Encoding` says of it.
        let none = head || matches!(status.as_u16(), 204 | 304);
        let read = if none { Ok(0) } else { body.read_to_end(&mut unpacked) };
        let read = read.map_err(ureq::Error::from);
        let body = read.map(|_| unpacked).and_then(|b| match b.len() > most {
            true => Err(ureq::Error::BodyExceedsLimit(most as u64)),
            false => Ok(b),
        });
        let body = body.map_err(|e| map_body_error(e, url))?;
        // shortcut: the canonical reason phrase, not the one the server sent
        // (ureq drops it); keep the raw line if a page depends on it.
        let status_text = status.canonical_reason().unwrap_or_default().to_string();
        Ok(NetResponse {
            status: status.as_u16(),
            status_text,
            headers,
            body,
            url: url.clone(),
            redirected,
        })
    }
}

/// The headers in order, their values as byte strings.
fn header_list(headers: &ureq::http::HeaderMap) -> Vec<(String, String)> {
    let text = |v: &ureq::http::HeaderValue| v.as_bytes().iter().map(|&b| b as char).collect();
    headers.iter().map(|(n, v)| (n.as_str().to_string(), text(v))).collect()
}

/// E102-M5: may `url` set a Secure cookie (https, or a loopback host, as
/// `cookie_store` sends them)?
pub(crate) fn secure_origin(url: &Url) -> bool {
    url.scheme() == "https"
        || match url.host() {
            Some(url::Host::Domain(d)) => d == "localhost",
            Some(url::Host::Ipv4(ip)) => ip.is_loopback(),
            Some(url::Host::Ipv6(ip)) => ip.is_loopback(),
            None => false,
        }
}

/// E102-M5: RFC 6265bis "same-site": same secure-ness and registrable domain.
// shortcut: the registrable domain is the host's last two labels (no public
// suffix list: `a.co.uk` and `b.co.uk` are one site); add the list if a site
// needs it.
fn same_site(a: &Url, b: &Url) -> bool {
    let reg = |u: &Url| match u.host() {
        Some(url::Host::Domain(d)) => d.rsplit('.').take(2).collect::<Vec<_>>().join("."),
        _ => u.host_str().unwrap_or_default().to_string(),
    };
    let secure = |u: &Url| matches!(u.scheme(), "https" | "wss");
    secure(a) == secure(b) && reg(a) == reg(b)
}

/// E108-M4: whether the server hung up instead of answering. E145-M1: or what came
/// is no answer: the rest of an earlier one that had a body it must not have.
fn connection_lost(e: &ureq::Error) -> bool {
    use std::io::ErrorKind::{BrokenPipe, ConnectionAborted, ConnectionReset, UnexpectedEof};
    let ureq::Error::Io(e) = e else { return matches!(e, ureq::Error::Protocol(_)) };
    matches!(e.kind(), BrokenPipe | ConnectionAborted | ConnectionReset | UnexpectedEof)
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

    /// E108-M4: a server that hangs up when a kept-alive connection is used
    /// again: a GET is sent on a new connection, a POST is an error.
    #[test]
    fn a_lost_kept_alive_connection_is_replaced() {
        use std::io::{BufRead, BufReader, Write};
        let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = Url::parse(&format!("http://{}/", server.local_addr().unwrap())).unwrap();
        thread::spawn(move || {
            for (n, stream) in server.incoming().enumerate() {
                let mut stream = BufReader::new(stream.unwrap());
                let mut request = |answer: bool| {
                    let mut line = String::new();
                    while stream.read_line(&mut line).unwrap() > 2 {
                        line.clear();
                    }
                    if answer {
                        write!(stream.get_mut(), "HTTP/1.1 200 OK\r\nContent-Length: 1\r\n\r\n{n}").unwrap();
                    }
                };
                request(true);
                request(false);
            }
        });
        let loader = HttpLoader::new();
        let body = |r: Result<Resource, LoadError>| r.map(|r| r.bytes);
        assert_eq!(body(loader.fetch(&url)).unwrap(), b"0");
        assert_eq!(body(loader.fetch(&url)).unwrap(), b"1");
        assert!(matches!(loader.post(&url, "text/plain", b""), Err(LoadError::Network(_))));
    }

    /// E145-M1: a 204 with a body: that is not the answer to the next request.
    #[test]
    fn the_rest_of_an_answer_is_not_the_next_one() {
        use std::io::{BufRead, BufReader, Write};
        let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = Url::parse(&format!("http://{}/", server.local_addr().unwrap())).unwrap();
        thread::spawn(move || {
            let ok = "200 OK\r\nContent-Length: 2\r\n\r\nok";
            let answers = ["204 No Content\r\n\r\nrest\r\n", ok];
            let mut kept = Vec::new();
            for (stream, answer) in server.incoming().zip(answers) {
                let mut stream = BufReader::new(stream.unwrap());
                let mut line = String::new();
                while stream.read_line(&mut line).unwrap() > 2 {
                    line.clear();
                }
                write!(stream.get_mut(), "HTTP/1.1 {answer}").unwrap();
                kept.push(stream);
            }
            thread::sleep(Duration::from_secs(5));
        });
        let loader = HttpLoader::new();
        assert_eq!(loader.fetch(&url).unwrap().bytes, b"");
        assert_eq!(loader.fetch(&url).unwrap().bytes, b"ok");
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

    /// E152-M6: `Content-Encoding: br`, asked for, and not to fill the memory with.
    #[cfg(feature = "brotli")]
    #[test]
    fn brotli_is_unpacked_up_to_a_size() {
        let server = Arc::new(tiny_http::Server::http("127.0.0.1:0").unwrap());
        let base = format!("http://{}", server.server_addr());
        let srv = server.clone();
        let handle = thread::spawn(move || {
            while let Ok(request) = srv.recv() {
                let accept = request.headers().iter().find(|h| h.field.equiv("Accept-Encoding"));
                assert!(accept.unwrap().value.as_str().contains("br"));
                let body: &[u8] = match request.url() {
                    // "hello hello hello", and a million times "x".
                    "/a" => b"\x1b\x10\0\xf8\x8d\x94n\xdeDU\x86\x96l o\x01O\x1c`\x1c",
                    _ => b"[?B\x8f_\x02/\x1e\x0b\x04\xf2s\x1e\0",
                };
                let br = tiny_http::Header::from_bytes("Content-Encoding", "br").unwrap();
                let _ = request.respond(tiny_http::Response::from_data(body).with_header(br));
            }
        });
        let _g = ServerGuard { server, handle: Some(handle) };
        let load = |path| HttpLoader::with_max_body(1024).fetch(&url(&base, path));
        assert_eq!(load("/a").unwrap().bytes, b"hello hello hello");
        assert!(matches!(load("/bomb"), Err(LoadError::Network(m)) if m.contains("cap")));
    }

    /// E170: a page is asked for as one, and shown whatever its status; no body of a `HEAD`
    /// request is unpacked.
    #[test]
    fn pages_and_answers_without_a_body() {
        let server = Arc::new(tiny_http::Server::http("127.0.0.1:0").unwrap());
        let base = format!("http://{}", server.server_addr());
        let srv = server.clone();
        let handle = thread::spawn(move || {
            while let Ok(request) = srv.recv() {
                let accept = request.headers().iter().find(|h| h.field.equiv("Accept"));
                let accept = accept.map_or(String::new(), |a| a.value.to_string());
                let gzip = tiny_http::Header::from_bytes("Content-Encoding", "gzip").unwrap();
                let _ = match (request.method(), request.url()) {
                    (tiny_http::Method::Head, _) | (_, "/204") => {
                        request.respond(tiny_http::Response::empty(204).with_header(gzip))
                    }
                    (_, "/empty") => request.respond(tiny_http::Response::empty(404)),
                    _ => request.respond(tiny_http::Response::from_string(accept).with_status_code(404)),
                };
            }
        });
        let _g = ServerGuard { server, handle: Some(handle) };
        let loader = HttpLoader::new();
        let page = loader.document(&url(&base, "/"), &|_| true).unwrap();
        assert!(page.bytes.starts_with(b"text/html,"));
        assert!(matches!(loader.document(&url(&base, "/empty"), &|_| true), Err(LoadError::Http { status: 404, .. })));
        assert!(matches!(loader.fetch(&url(&base, "/")), Err(LoadError::Http { status: 404, .. })));
        for (method, path) in [("HEAD", "/"), ("GET", "/204")] {
            let res = loader.request(&NetRequest {
                method: method.to_string(),
                url: url(&base, path),
                headers: Vec::new(),
                body: None,
                credentials: false,
                redirect: Redirect::Follow,
                site: None,
            });
            assert_eq!(res.map(|r| (r.status, r.body.len())).unwrap(), (204, 0), "{method}");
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

#[cfg(test)]
mod e98_tests {
    use super::*;

    /// A loopback server answering every request: `/r` redirects to `/t`,
    /// anything else echoes the method, the `X-A` header and the body, with
    /// status 404 and an `X-B` header.
    fn serve() -> (String, std::sync::Arc<tiny_http::Server>) {
        let server = std::sync::Arc::new(tiny_http::Server::http("127.0.0.1:0").unwrap());
        let base = format!(
            "http://127.0.0.1:{}",
            server.server_addr().to_ip().unwrap().port()
        );
        let srv = server.clone();
        std::thread::spawn(move || {
            for mut req in srv.incoming_requests() {
                let h = |n: &str, v: &str| tiny_http::Header::from_bytes(n, v).unwrap();
                if req.url() == "/r" {
                    let _ = req
                        .respond(tiny_http::Response::empty(302).with_header(h("Location", "/t")));
                    continue;
                }
                let mut body = String::new();
                let _ = req.as_reader().read_to_string(&mut body);
                let a = req.headers().iter().find(|x| x.field.equiv("x-a"));
                let a = a.map_or(String::new(), |x| x.value.to_string());
                let text = format!("{} {a} {body}", req.method());
                let resp = tiny_http::Response::from_string(text).with_status_code(404);
                let _ = req.respond(resp.with_header(h("X-B", "b")));
            }
        });
        (base, server)
    }

    fn req(url: &str, method: &str, redirect: Redirect) -> NetRequest {
        NetRequest {
            method: method.to_string(),
            url: Url::parse(url).unwrap(),
            headers: vec![("X-A".to_string(), "a1".to_string())],
            body: (method != "GET").then(|| b"hi".to_vec()),
            credentials: false,
            redirect,
            site: None,
        }
    }

    #[test]
    fn request_any_method_status_headers_and_redirect_modes() {
        let (base, server) = serve();
        let http = HttpLoader::new();
        let res = http
            .request(&req(&format!("{base}/x"), "PUT", Redirect::Follow))
            .unwrap();
        assert_eq!(res.status, 404);
        assert_eq!(res.status_text, "Not Found");
        assert_eq!(String::from_utf8_lossy(&res.body), "PUT a1 hi");
        assert!(res.headers.iter().any(|(n, v)| n == "x-b" && v == "b"));
        assert!(!res.redirected);

        let r = format!("{base}/r");
        let res = http.request(&req(&r, "GET", Redirect::Follow)).unwrap();
        assert!(res.redirected);
        assert_eq!(res.url.path(), "/t");
        let res = http.request(&req(&r, "GET", Redirect::Manual)).unwrap();
        assert_eq!((res.status, res.url.path()), (302, "/r"));
        assert!(http.request(&req(&r, "GET", Redirect::Error)).is_err());
        // A 302 after a POST is fetched with GET and no body.
        let res = http.request(&req(&r, "POST", Redirect::Follow)).unwrap();
        assert_eq!(String::from_utf8_lossy(&res.body), "GET a1 ");
        // E145-M3: what may not be followed is not asked for, and what was is told.
        let from = Url::parse(&r).unwrap();
        assert!(http.fetch_if(&from, &|to| to.path() != "/t").is_err());
        server.unblock();
    }
}

#[cfg(test)]
mod e102_tests {
    use super::*;

    #[test]
    fn secure_cookies_need_a_secure_origin() {
        let http = HttpLoader::new();
        let plain = Url::parse("http://example.test/").unwrap();
        http.set_cookie(&plain, "a=1; Secure");
        http.set_cookie(&plain, "b=2");
        assert_eq!(http.cookies(&plain), "b=2");
        let tls = Url::parse("https://example.test/").unwrap();
        http.set_cookie(&tls, "a=1; Secure");
        assert_eq!(http.cookies(&tls), "b=2; a=1");
        let local = Url::parse("http://localhost:8000/").unwrap();
        http.set_cookie(&local, "c=3; Secure");
        assert_eq!(http.cookies(&local), "c=3");
    }

    #[test]
    fn same_site_cookies_stay_off_cross_site_requests() {
        let http = HttpLoader::new();
        let url = Url::parse("http://www.a.test/").unwrap();
        for c in [
            "s=1; SameSite=Strict",
            "l=2; SameSite=Lax",
            "n=3; SameSite=None",
            "d=4",
        ] {
            http.set_cookie(&url, c);
        }
        let same = Url::parse("http://sub.a.test/page").unwrap();
        let cross = Url::parse("http://b.test/page").unwrap();
        assert_eq!(http.cookie_string(&url, true, None), "s=1; l=2; n=3; d=4");
        assert_eq!(
            http.cookie_string(&url, true, Some(&same)),
            "s=1; l=2; n=3; d=4"
        );
        assert_eq!(http.cookie_string(&url, true, Some(&cross)), "n=3; d=4");
        assert!(!same_site(&url, &Url::parse("https://a.test/").unwrap()));
    }
}
