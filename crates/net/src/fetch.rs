//! E145-M1: the one place that decides what a page may ask of the network and
//! what it learns from the answer (Fetch §4). `fetch`, `XMLHttpRequest`,
//! `sendBeacon`, `EventSource`, scripts, style sheets and images of a document or
//! a worker all come through here; the script side only shapes objects.
//!
//! [`fetch`] runs a whole request. [`Flow`] holds the rules of each hop of a
//! redirect chain, for it and for the `EventSource` thread (`sse`). [`load`] is
//! for what an element asks for.
// shortcut: `range` is never safelisted; add it when a page needs it.

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::mpsc::{channel, Receiver};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use url::Url;

use crate::blob_store::of_file;
use crate::csp::{integrity_matches, Csp};
use crate::flight::Ticket;
use crate::loader::{redirect_refused, CorsCache, Preflight, HOP};
use crate::loader::{LoadError, NetRequest, NetResponse, Redirect, Resource, ResourceLoader};
use crate::watch::{kind_of, load_as};

/// The document or worker that asks.
#[derive(Debug, Clone)]
pub struct Client {
    /// A URL of its origin; `about:blank` when that is opaque (sandboxed).
    pub origin: Url,
    /// Its own URL.
    pub url: Url,
    /// It, or a page it is in, came over https.
    pub secure: bool,
}

impl Client {
    /// The client a document at `url` that enforces `csp` is, in a page that came
    /// over https if `in_secure`.
    pub fn of(url: &Url, csp: &Csp, in_secure: bool) -> Client {
        let opaque = csp.sandboxed("allow-same-origin");
        let blank = || Url::parse("about:blank").expect("a valid URL");
        let origin = if opaque { blank() } else { url.clone() };
        Client { origin, url: url.clone(), secure: in_secure || url.scheme() == "https" }
    }

    /// Its origin, serialized (`null` when opaque).
    pub fn serialized(&self) -> String {
        self.origin.origin().ascii_serialization()
    }

    /// Whether what `url` gives is its own (or, as `data:`, nobody else's).
    pub fn same_origin(&self, url: &Url) -> bool {
        let own = self.origin.origin();
        match url.scheme() {
            "data" | "about" => true,
            "file" => self.origin.scheme() == "file",
            "blob" if url.origin().is_tuple() || own.is_tuple() => url.origin() == own,
            // Another opaque one's, or a file's (`file:` pages count as one origin).
            "blob" => of_file(url) == (self.origin.scheme() == "file"),
            _ => url.origin() == own,
        }
    }

    /// Mixed Content §4: a page that came over https loads nothing over http.
    pub fn mixed(&self, url: &Url) -> bool {
        let loopback = match url.host() {
            Some(url::Host::Domain(d)) => d == "localhost" || d.ends_with(".localhost"),
            Some(url::Host::Ipv4(ip)) => ip.is_loopback(),
            Some(url::Host::Ipv6(ip)) => ip.is_loopback(),
            None => true,
        };
        self.secure && !loopback && matches!(url.scheme(), "http" | "ws")
    }

    /// E145-M7: only a document or worker that is a file itself, or was made by one,
    /// loads files.
    pub fn is_file(&self) -> bool {
        self.origin.scheme() == "file" || self.url.scheme() == "file"
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    SameOrigin,
    NoCors,
    Cors,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Credentials {
    Omit,
    SameOrigin,
    Include,
}

impl Credentials {
    /// By the name scripts use.
    pub fn of(name: &str) -> Credentials {
        match name {
            "omit" => Credentials::Omit,
            "include" => Credentials::Include,
            _ => Credentials::SameOrigin,
        }
    }
}

/// What a script asks for, as it said it: nothing in it is trusted.
#[derive(Debug, Clone)]
pub struct FetchRequest {
    pub method: String,
    pub url: Url,
    pub headers: Vec<(String, String)>,
    pub body: Option<Vec<u8>>,
    /// E144-M12: the body was a stream: it asks first and is sent once.
    pub streamed: bool,
    pub mode: Mode,
    pub credentials: Credentials,
    pub redirect: Redirect,
    /// `None`: the client's own URL; `about:blank`: none.
    pub referrer: Option<Url>,
    /// A referrer policy, or empty.
    pub policy: String,
    pub integrity: String,
}

/// What the page gets to see (Fetch §2.2.6, the filtered responses).
#[derive(Debug, Clone)]
pub struct FetchResponse {
    /// `basic`, `cors`, `opaque` or `opaqueredirect`.
    pub kind: &'static str,
    pub status: u16,
    pub status_text: String,
    pub headers: Vec<(String, String)>,
    pub body: Option<Vec<u8>>,
    pub url: String,
    pub redirected: bool,
    /// E147-M8: the referrer policy it sets, for what a module imports; it is not told
    /// to the page.
    pub policy: Option<String>,
}

/// Whether CSP lets the request go to this URL, which a redirect gave when `true`.
pub type May<'a> = &'a mut dyn FnMut(&Url, bool) -> bool;

fn refused(why: &str, url: &Url) -> LoadError {
    LoadError::Network(format!("{why}: {url}"))
}

fn values<'a>(headers: &'a [(String, String)], name: &'a str) -> impl Iterator<Item = &'a str> {
    let named = headers.iter().filter(move |(n, _)| n.eq_ignore_ascii_case(name));
    named.map(|(_, v)| v.as_str())
}

/// The items of the list header `name`.
fn items<'a>(headers: &'a [(String, String)], name: &'a str) -> impl Iterator<Item = &'a str> {
    values(headers, name).flat_map(|v| v.split(',')).map(str::trim).filter(|v| !v.is_empty())
}

/// Where a request is in its chain of redirects.
#[derive(Debug, Clone)]
pub struct Flow {
    client: Client,
    mode: Mode,
    credentials: Credentials,
    /// The URL to ask next.
    pub url: Url,
    /// It has been at another origin: its answer needs CORS, or is opaque.
    cross: bool,
    /// Another origin sent it on to a third one: its own origin is not told.
    tainted: bool,
    /// Where redirects led.
    hops: Vec<Url>,
}

impl Flow {
    pub fn new(client: &Client, mode: Mode, credentials: Credentials, url: &Url) -> Flow {
        let (client, url) = (client.clone(), url.clone());
        Flow { client, mode, credentials, url, cross: false, tainted: false, hops: Vec::new() }
    }

    /// Before anything is sent to `self.url`.
    pub fn enter(&mut self, may: May) -> Result<(), LoadError> {
        if !may(&self.url, !self.hops.is_empty()) {
            return Err(refused("blocked by Content-Security-Policy", &self.url));
        }
        if self.client.mixed(&self.url) {
            return Err(refused("mixed content", &self.url));
        }
        if self.url.port().is_some_and(bad_port) {
            return Err(refused("bad port", &self.url));
        }
        self.cross |= !self.client.same_origin(&self.url);
        if self.cross && self.mode == Mode::SameOrigin {
            return Err(refused("cross-origin in same-origin mode", &self.url));
        }
        Ok(())
    }

    /// Does the request to `self.url` carry (and store) cookies?
    pub fn cookies(&self) -> bool {
        match self.credentials {
            Credentials::Omit => false,
            Credentials::SameOrigin => !self.cross,
            Credentials::Include => true,
        }
    }

    /// The `Origin` header CORS needs.
    pub fn origin(&self) -> Option<String> {
        (self.cross && self.mode == Mode::Cors).then(|| self.serialized())
    }

    fn serialized(&self) -> String {
        if self.tainted { "null".into() } else { self.client.serialized() }
    }

    /// The CORS check (Fetch §4.10) of an answer from `self.url`.
    pub fn check(&self, headers: &[(String, String)]) -> Result<(), LoadError> {
        if self.mode != Mode::Cors || !self.cross {
            return Ok(());
        }
        let credentials = self.credentials == Credentials::Include;
        let mut allow = values(headers, "access-control-allow-origin");
        let ok = match (allow.next(), allow.next()) {
            (Some("*"), None) => !credentials,
            (Some(o), None) if o == self.serialized() => {
                !credentials
                    || values(headers, "access-control-allow-credentials").eq(["true"])
            }
            _ => false,
        };
        ok.then_some(()).ok_or_else(|| refused("CORS check failed", &self.url))
    }

    /// Go on to `location` (Fetch §4.4). `false`: it is no redirect.
    pub fn follow(&mut self, headers: &[(String, String)]) -> Result<bool, LoadError> {
        let Some(location) = values(headers, "location").next() else {
            return Ok(false);
        };
        // The bytes of a header are UTF-8 here (Fetch §2.2.6 "location URL").
        let bytes: Vec<u8> = location.chars().map(|c| c as u8).collect();
        let to = self.url.join(&String::from_utf8_lossy(&bytes));
        let mut to = to.map_err(|_| refused("bad redirect", &self.url))?;
        to.set_fragment(None);
        self.hops.push(to.clone());
        if !matches!(to.scheme(), "http" | "https") || self.hops.len() > 20 {
            return Err(refused("redirect not followed", &to));
        }
        let secret = !to.username().is_empty() || to.password().is_some();
        if secret && self.mode == Mode::Cors && (self.cross || !self.client.same_origin(&to)) {
            return Err(refused("cross-origin redirect with credentials", &to));
        }
        let left = to.origin() != self.url.origin();
        self.tainted |= left && !self.client.same_origin(&self.url);
        self.url = to;
        Ok(true)
    }
}

/// Fetch §2.2.2 "forbidden request-header".
fn forbidden_header(name: &str, value: &str) -> bool {
    let n = name.to_ascii_lowercase();
    match n.as_str() {
        "accept-charset" | "accept-encoding" | "access-control-request-headers"
        | "access-control-request-method" | "access-control-request-private-network"
        | "connection" | "content-length" | "cookie" | "cookie2" | "date" | "dnt" | "expect"
        | "host" | "keep-alive" | "origin" | "referer" | "set-cookie" | "te" | "trailer"
        | "transfer-encoding" | "upgrade" | "via" => true,
        "x-http-method" | "x-http-method-override" | "x-method-override" => {
            // Fetch §2.2.2 "get, decode, and split": not at a comma inside quotes.
            let mut quoted = false;
            let mut items = value.split(|c| {
                quoted ^= c == '"';
                c == ',' && !quoted
            });
            items.any(|m| forbidden_method(m.trim()))
        }
        _ => n.starts_with("proxy-") || n.starts_with("sec-"),
    }
}

fn forbidden_method(m: &str) -> bool {
    ["CONNECT", "TRACE", "TRACK"].iter().any(|f| m.eq_ignore_ascii_case(f))
}

fn simple_method(m: &str) -> bool {
    matches!(m, "GET" | "HEAD" | "POST")
}

/// Fetch §2.2.2 "CORS-safelisted request-header".
fn safelisted(name: &str, value: &str) -> bool {
    let plain = |c: char| {
        (c >= ' ' || c == '\t') && c != '\x7f' && !"\"():<>?@[\\]{}".contains(c)
    };
    let language = |c: char| c.is_ascii_alphanumeric() || " *,-.;=".contains(c);
    let form = || {
        let essence = value.split(';').next().unwrap_or_default().trim().to_ascii_lowercase();
        let forms = ["application/x-www-form-urlencoded", "multipart/form-data", "text/plain"];
        forms.contains(&essence.as_str())
    };
    value.len() <= 128
        && match name.to_ascii_lowercase().as_str() {
            "accept" => value.chars().all(plain),
            "accept-language" | "content-language" => value.chars().all(language),
            "content-type" => value.chars().all(plain) && form(),
            _ => false,
        }
}

/// The names of `headers` a server has to allow, sorted (Fetch §2.2.2).
fn unsafe_names(headers: &[(String, String)]) -> Vec<String> {
    let safe = |(n, v): &&(String, String)| safelisted(n, v);
    let size: usize = headers.iter().filter(safe).map(|(_, v)| v.len()).sum();
    let names = headers.iter().filter(|h| size > 1024 || !safe(h));
    let mut names: Vec<String> = names.map(|(n, _)| n.to_ascii_lowercase()).collect();
    names.sort();
    names.dedup();
    names
}

/// Fetch §2.9 "port blocking".
fn bad_port(port: u16) -> bool {
    const BAD: [u16; 83] = [
        0, 1, 7, 9, 11, 13, 15, 17, 19, 20, 21, 22, 23, 25, 37, 42, 43, 53, 69, 77, 79, 87, 95,
        101, 102, 103, 104, 109, 110, 111, 113, 115, 117, 119, 123, 135, 137, 139, 143, 161, 179,
        389, 427, 465, 512, 513, 514, 515, 526, 530, 531, 532, 540, 548, 554, 556, 563, 587, 601,
        636, 989, 990, 993, 995, 1719, 1720, 1723, 2049, 3659, 4045, 4190, 5060, 5061, 6000, 6566,
        6665, 6666, 6667, 6668, 6669, 6679, 6697,
        10080,
    ];
    BAD.contains(&port)
}

/// The `Referer` for a request to `to` (Referrer Policy §8.3).
fn referrer(client: &Client, req: &FetchRequest, to: &Url) -> Option<String> {
    // Only a URL of its own: a page cannot send another one's.
    let given = req.referrer.as_ref().filter(|r| client.same_origin(r));
    let mut from = given.unwrap_or(&client.url).clone();
    let opaque = client.origin.scheme() == "about";
    if opaque || !matches!(from.scheme(), "http" | "https") {
        return None;
    }
    let same = from.origin() == to.origin();
    let down = from.scheme() == "https" && to.scheme() != "https";
    let origin = Some(format!("{}/", from.origin().ascii_serialization()));
    let whole = match req.policy.as_str() {
        "no-referrer" => return None,
        "no-referrer-when-downgrade" if down => return None,
        "same-origin" if !same => return None,
        "strict-origin" if down => return None,
        "origin" | "strict-origin" => false,
        "origin-when-cross-origin" => same,
        "no-referrer-when-downgrade" | "same-origin" | "unsafe-url" => true,
        _ if same => true,
        _ if down => return None,
        _ => false,
    };
    if !whole {
        return origin;
    }
    let _ = from.set_username("").and_then(|()| from.set_password(None));
    from.set_fragment(None);
    let text = from.to_string();
    if text.len() > 4096 { origin } else { Some(text) }
}

/// The last referrer policy a `Referrer-Policy` header names.
pub fn header_policy(headers: &[(String, String)]) -> Option<String> {
    let known = |p: &&str| {
        matches!(
            *p,
            "no-referrer" | "no-referrer-when-downgrade" | "same-origin" | "origin"
                | "strict-origin" | "origin-when-cross-origin"
                | "strict-origin-when-cross-origin" | "unsafe-url"
        )
    };
    items(headers, "referrer-policy").filter(known).last().map(str::to_string)
}

/// The `Origin` header of a request that is not a CORS one (Fetch §3.2).
fn plain_origin(flow: &Flow, req: &FetchRequest) -> Option<String> {
    if matches!(req.method.as_str(), "GET" | "HEAD") {
        return None;
    }
    let down = flow.client.origin.scheme() == "https" && flow.url.scheme() != "https";
    let hidden = req.mode != Mode::Cors
        && match req.policy.as_str() {
            "no-referrer" => true,
            "same-origin" => !flow.client.same_origin(&flow.url),
            "" | "no-referrer-when-downgrade" | "strict-origin"
            | "strict-origin-when-cross-origin" => down,
            _ => false,
        };
    Some(if hidden { "null".into() } else { flow.serialized() })
}

/// Ask the server at `flow.url` whether it takes `req` (Fetch §4.8).
fn preflight(
    loader: &dyn ResourceLoader,
    flow: &Flow,
    req: &FetchRequest,
    extra: &[(String, String)],
    names: &[String],
) -> Result<(), LoadError> {
    let include = flow.credentials == Credentials::Include;
    let key = (flow.serialized(), include, flow.url.clone());
    let kept = loader.cors_cache();
    let star = |v: &str| v == "*" && !include;
    let agrees = |p: &Preflight| {
        let named = |n: &String| {
            let mut all = p.headers.iter();
            all.any(|a| a.eq_ignore_ascii_case(n) || star(a) && n != "authorization")
        };
        let mut methods = p.methods.iter();
        let method = simple_method(&req.method) || methods.any(|m| star(m) || *m == req.method);
        method && names.iter().all(named)
    };
    let known = |c: &CorsCache| {
        c.preflights().get(&key).is_some_and(|p| p.until > Instant::now() && agrees(p))
    };
    if kept.is_some_and(known) {
        return Ok(());
    }
    let header = |n: &str, v: &str| (n.to_string(), v.to_string());
    let mut headers = vec![
        header("Accept", "*/*"),
        header("Access-Control-Request-Method", &req.method),
    ];
    headers.extend_from_slice(extra);
    if !names.is_empty() {
        headers.push(header("Access-Control-Request-Headers", &names.join(",")));
    }
    let res = loader.request(&NetRequest {
        method: "OPTIONS".into(),
        url: flow.url.clone(),
        headers,
        body: None,
        credentials: false,
        redirect: Redirect::Error,
        site: Some(flow.client.origin.clone()),
    })?;
    flow.check(&res.headers)?;
    let token = |v: &String| {
        v.chars().all(|c| c.is_ascii_alphanumeric() || "!#$%&'*+-.^_`|~".contains(c))
    };
    let list = |n| items(&res.headers, n).map(str::to_string).collect::<Vec<_>>();
    // Fetch §4.9: 5 seconds when the server does not say; as browsers, two hours at most.
    let age = values(&res.headers, "access-control-max-age").next();
    let age = age.and_then(|v| v.trim().parse().ok()).unwrap_or(5).min(7200);
    let said = Preflight {
        until: Instant::now() + Duration::from_secs(age),
        methods: list("access-control-allow-methods"),
        headers: list("access-control-allow-headers"),
    };
    let ok = (200..300).contains(&res.status)
        && said.methods.iter().chain(&said.headers).all(token)
        && agrees(&said);
    if !ok {
        return Err(refused("CORS preflight failed", &flow.url));
    }
    if let Some(kept) = kept {
        kept.preflights().insert(key, said);
    }
    Ok(())
}

/// Run `req` for `client`: what of the answer the page may see, or an error.
/// `may` asks the policy of the page before each hop.
pub fn fetch(
    loader: &dyn ResourceLoader,
    client: &Client,
    mut req: FetchRequest,
    may: May,
) -> Result<FetchResponse, LoadError> {
    let (flow, res) = run(loader, client, &mut req, may)?;
    match res {
        Some(res) => filter(&flow, &req, res),
        None => Ok(FetchResponse { url: flow.url.to_string(), ..hidden("opaqueredirect") }),
    }
}

/// The whole answer, and where it came from; none for a redirect not to follow.
fn run(
    loader: &dyn ResourceLoader,
    client: &Client,
    req: &mut FetchRequest,
    may: May,
) -> Result<(Flow, Option<NetResponse>), LoadError> {
    if forbidden_method(&req.method) {
        return Err(refused("forbidden method", &req.url));
    }
    let known = ["DELETE", "GET", "HEAD", "OPTIONS", "POST", "PUT"];
    if let Some(m) = known.iter().find(|m| m.eq_ignore_ascii_case(&req.method)) {
        req.method = m.to_string();
    }
    req.headers.retain(|(n, v)| !forbidden_header(n, v));
    if req.mode == Mode::NoCors {
        if !simple_method(&req.method) {
            return Err(refused("not a no-cors method", &req.url));
        }
        let all = req.headers.clone();
        let joined = |n: &str| values(&all, n).collect::<Vec<_>>().join(", ");
        req.headers.retain(|(n, _)| safelisted(n, &joined(n)));
    }
    req.url.set_fragment(None);
    let mut flow = Flow::new(client, req.mode, req.credentials, &req.url);
    if !matches!(req.url.scheme(), "http" | "https") {
        let res = local(loader, &mut flow, req, may)?;
        return Ok((flow, Some(res)));
    }
    for (name, value) in [("Accept", "*/*"), ("Accept-Language", "en-US,en")] {
        if values(&req.headers, name).next().is_none() {
            req.headers.push((name.into(), value.into()));
        }
    }
    loop {
        flow.enter(may)?;
        if flow.cross && req.mode == Mode::NoCors && req.redirect != Redirect::Follow {
            return Err(refused("no-cors follows redirects", &flow.url));
        }
        let mut extra = Vec::new();
        let from = referrer(client, req, &flow.url);
        // The next hop is not told more than this one.
        req.referrer = Url::parse(from.as_deref().unwrap_or("about:blank")).ok();
        extra.extend(from.map(|r| ("Referer".to_string(), r)));
        let origin = flow.origin().or_else(|| plain_origin(&flow, req));
        extra.extend(origin.map(|o| ("Origin".to_string(), o)));
        if flow.origin().is_some() {
            let names = unsafe_names(&req.headers);
            if req.streamed || !simple_method(&req.method) || !names.is_empty() {
                preflight(loader, &flow, req, &extra, &names)?;
            }
        }
        let sent = loader.request(&NetRequest {
            method: req.method.clone(),
            url: flow.url.clone(),
            headers: [&req.headers[..], &extra].concat(),
            body: req.body.clone(),
            credentials: flow.cookies(),
            redirect: Redirect::Manual,
            site: Some(client.origin.clone()),
        });
        let judged = sent.and_then(|res| {
            // A loader that followed redirects itself hides whom the rules are about.
            if res.url.origin() != flow.url.origin() {
                return Err(redirect_refused(&res.url));
            }
            flow.check(&res.headers).map(|()| res)
        });
        if let (Err(_), Some(cache)) = (&judged, loader.cors_cache()) {
            // What the server agreed to before does not hold any more.
            cache.preflights().retain(|(_, _, url), _| *url != flow.url);
        }
        let res = judged?;
        if !matches!(res.status, 301..=303 | 307 | 308) {
            return Ok((flow, Some(res)));
        }
        match req.redirect {
            Redirect::Error => return Err(refused("redirect not allowed", &flow.url)),
            Redirect::Manual => return Ok((flow, None)),
            Redirect::Follow => {}
        }
        let from = flow.url.origin();
        if !flow.follow(&res.headers)? {
            return Ok((flow, Some(res)));
        }
        if req.streamed && res.status != 303 {
            return Err(refused("a streamed body is not sent again", &flow.url));
        }
        let head = req.method == "HEAD";
        if res.status == 303 && !head && req.method != "GET" || res.status <= 302 && req.method == "POST" {
            req.method = "GET".into();
            (req.body, req.streamed) = (None, false);
            req.headers.retain(|(n, _)| !n.to_ascii_lowercase().starts_with("content-"));
        }
        if flow.url.origin() != from {
            req.headers.retain(|(n, _)| !n.eq_ignore_ascii_case("authorization"));
        }
        if let Some(policy) = header_policy(&res.headers) {
            req.policy = policy;
        }
    }
}

/// `data:`, `blob:` and, for a page that is a file itself, `file:`.
fn local(
    loader: &dyn ResourceLoader,
    flow: &mut Flow,
    req: &FetchRequest,
    may: May,
) -> Result<NetResponse, LoadError> {
    flow.enter(may)?;
    let known = matches!(req.url.scheme(), "data" | "blob" | "file" | "about");
    if !known || flow.cross || req.url.scheme() == "blob" && req.method != "GET" {
        return Err(refused("not allowed to load", &req.url));
    }
    let mut res = loader.request(&NetRequest {
        method: req.method.clone(),
        url: req.url.clone(),
        headers: req.headers.clone(),
        body: req.body.clone(),
        credentials: false,
        redirect: Redirect::Error,
        site: Some(flow.client.origin.clone()),
    })?;
    if req.url.scheme() == "blob" {
        // Fetch §4.3 "scheme fetch": a blob always tells its size and type.
        let ct = values(&res.headers, "content-type").next().unwrap_or_default().to_string();
        let size = res.body.len().to_string();
        res.headers = vec![("content-length".into(), size), ("content-type".into(), ct)];
    }
    Ok(res)
}

/// A response that tells nothing.
fn hidden(kind: &'static str) -> FetchResponse {
    FetchResponse {
        kind,
        status: 0,
        status_text: String::new(),
        headers: Vec::new(),
        body: None,
        url: String::new(),
        redirected: false,
        policy: None,
    }
}

/// The filtered response (Fetch §2.2.6) of the last hop.
fn filter(flow: &Flow, req: &FetchRequest, res: NetResponse) -> Result<FetchResponse, LoadError> {
    let opaque = flow.cross && req.mode == Mode::NoCors;
    if !req.integrity.is_empty() && (opaque || !integrity_matches(&req.integrity, &res.body)) {
        return Err(refused("integrity mismatch", &flow.url));
    }
    if opaque {
        return Ok(hidden("opaque"));
    }
    let NetResponse { status, status_text, mut headers, body, .. } = res;
    let policy = header_policy(&headers);
    let is = |n: &str, list: &[&str]| list.iter().any(|l| n.eq_ignore_ascii_case(l));
    if flow.cross {
        let safe = [
            "cache-control", "content-language", "content-length", "content-type", "expires",
            "last-modified", "pragma",
        ];
        let all = headers.clone();
        let exposed: Vec<&str> = items(&all, "access-control-expose-headers").collect();
        let star = exposed.contains(&"*") && flow.credentials != Credentials::Include;
        headers.retain(|(n, _)| star || is(n, &safe) || is(n, &exposed));
    }
    headers.retain(|(n, _)| !is(n, &["set-cookie", "set-cookie2"]));
    Ok(FetchResponse {
        kind: if flow.cross { "cors" } else { "basic" },
        status,
        status_text,
        headers,
        body: Some(body),
        url: flow.url.to_string(),
        redirected: !flow.hops.is_empty(),
        policy,
    })
}

/// E145-M3: what a script, a style sheet or an image of a document asks for.
pub struct Load<'a> {
    pub client: &'a Client,
    pub csp: &'a Csp,
    /// The CSP directive it falls under (`script-src`, …).
    pub directive: &'a str,
    pub url: &'a Url,
    /// The attributes of the element.
    pub nonce: Option<&'a str>,
    pub crossorigin: Option<&'a str>,
    pub integrity: Option<&'a str>,
    /// E147-M7: of a script: the parser made it (`Csp::allows_script`).
    pub parser: bool,
    /// Set when the policy did not let it go on.
    pub blocked: AtomicBool,
}

impl Load<'_> {
    /// May it go to `to`, a redirect of its URL?
    pub fn may(&self, to: &Url, redirected: bool) -> bool {
        // Mixed Content §5.2: images are shown still.
        let mixed = self.directive != "img-src" && self.client.mixed(to);
        // HTML §4.8.11.11.3: a text track without `crossorigin` is of the own origin.
        let own = self.directive == "media-src" && self.crossorigin.is_none();
        let hop = (to, redirected);
        let allowed = self.csp.allows_script(self.directive, hop, self.nonce, self.parser);
        self.blocked.store(!allowed, Relaxed);
        allowed
            && !mixed
            && (to.scheme() != "file" || self.client.is_file())
            && (!own || self.client.same_origin(to))
    }

    /// Did the policy stop it?
    pub fn was_blocked(&self) -> bool {
        self.blocked.load(Relaxed)
    }

    /// Does it need CORS (HTML §2.5.4)?
    fn cors(&self) -> bool {
        self.crossorigin.is_some() && !self.client.same_origin(self.url)
    }

    /// What its answer is kept by, if it asks with CORS.
    fn key(&self) -> (String, bool, Url) {
        let include = self.crossorigin.is_some_and(|c| c.eq_ignore_ascii_case("use-credentials"));
        (self.client.serialized(), include, self.url.clone())
    }
}

/// Load it: the answer, and whether scripts of the page may read it. A load that
/// needs no CORS comes from the loader's cache if it is there.
pub fn load(loader: &dyn ResourceLoader, ask: &Load) -> Result<(Resource, bool), LoadError> {
    if !ask.may(ask.url, false) {
        return Err(refused("not allowed to load", ask.url));
    }
    load_as(kind_of(ask.directive), || load_allowed(loader, ask))
}

fn load_allowed(loader: &dyn ResourceLoader, ask: &Load) -> Result<(Resource, bool), LoadError> {
    if !ask.cors() {
        let res = loader.fetch_if(ask.url, &|to| ask.may(to, true))?;
        let own = |u: &Url| ask.client.same_origin(u);
        let readable = own(ask.url) && res.hops().all(|u| own(&u));
        if readable || ask.crossorigin.is_none() {
            return whole(ask, res, readable);
        }
    }
    let key = ask.key();
    let cache = loader.cors_cache();
    // E162-M1: or it is on its way.
    let flight = (Some((key.0.clone(), key.1)), key.2.clone());
    let landed = loader.flights().and_then(|f| f.land(&flight));
    if let (Some(cache), Some(res)) = (cache, landed) {
        cache.answers().insert(key.clone(), res);
    }
    let kept = cache.and_then(|c| c.answers().get(&key).cloned());
    let res = kept.unwrap_or_else(|| {
        let res = with_cors(loader, ask);
        if let Some(cache) = cache.filter(|_| !ask.was_blocked()) {
            cache.answers().insert(key, res.clone());
        }
        res
    })?;
    // It may have been kept for a document that may load more.
    if let Some(to) = res.hops().find(|to| to != ask.url && !ask.may(to, true)) {
        return Err(redirect_refused(&to));
    }
    whole(ask, res, true)
}

/// E162-M1: send the load `ask` on a thread; [`load`] has the answer then. `None`: it
/// need not or cannot be waited for ([`load`] does it all).
pub fn start(loader: &dyn ResourceLoader, ask: &Load) -> Option<Ticket> {
    let (net, flights) = (loader.background()?, loader.flights()?);
    if !matches!(ask.url.scheme(), "http" | "https") || !ask.may(ask.url, false) {
        return None;
    }
    let key = ask.key();
    let flight = (ask.cors().then(|| (key.0.clone(), key.1)), key.2.clone());
    if let Some(ticket) = flights.ticket(&flight) {
        return Some(ticket).filter(|t| !t.is_done());
    }
    let known = match ask.cors() {
        true => loader.cors_cache()?.answers().contains_key(&key),
        false => loader.has(ask.url),
    };
    if known {
        return None;
    }
    let cors = loader.cors_cache().cloned().unwrap_or_default();
    let (client, csp, url) = (ask.client.clone(), ask.csp.clone(), ask.url.clone());
    let own = |s: Option<&str>| s.map(str::to_string);
    let (nonce, crossorigin) = (own(ask.nonce), own(ask.crossorigin));
    let (directive, parser) = (ask.directive.to_string(), ask.parser);
    let (sender, answer) = channel();
    let (work, ticket) = Ticket::new();
    let job = move |net: &crate::RouterLoader| {
        let ask = Load {
            nonce: nonce.as_deref(),
            crossorigin: crossorigin.as_deref(),
            parser,
            ..Load::plain(&client, &csp, &directive, &url)
        };
        let refused = AtomicBool::new(false);
        let res = load_as(kind_of(ask.directive), || match ask.cors() {
            true => with_cors(&Sharing(net, cors), &ask),
            false => {
                let may = |to: &Url| {
                    let ok = ask.may(to, true);
                    refused.fetch_or(!ok, Relaxed);
                    ok
                };
                match ask.directive {
                    "frame-src" => net.document(&url, &may), // E170-M1
                    _ => net.fetch_if(&url, &may),
                }
            }
        });
        // What was refused is about who asked: nobody else gets that answer.
        if !refused.load(Relaxed) && !ask.was_blocked() {
            let _ = sender.send(res);
        }
        drop((sender, work)); // in this order
    };
    net.spawn(ask.url.host_str().unwrap_or_default(), Box::new(job));
    flights.add(flight, ticket.clone(), answer);
    Some(ticket)
}

/// E162-M1: [`fetch`] on a thread: what gives the answer. `Err`: here it cannot, or need
/// not. `may` as there.
#[allow(clippy::type_complexity)]
pub fn fetch_later(
    loader: &dyn ResourceLoader,
    client: &Client,
    req: FetchRequest,
    mut may: impl FnMut(&Url, bool) -> bool + Send + 'static,
) -> Result<Receiver<Result<FetchResponse, LoadError>>, Box<FetchRequest>> {
    let http = matches!(req.url.scheme(), "http" | "https");
    let Some(net) = loader.background().filter(|_| http) else {
        return Err(Box::new(req));
    };
    let cors = loader.cors_cache().cloned().unwrap_or_default();
    let (client, host) = (client.clone(), req.url.host_str().unwrap_or_default().to_string());
    let (sender, answer) = channel();
    let job = move |net: &crate::RouterLoader| {
        let _ = sender.send(fetch(&Sharing(net, cors), &client, req, &mut may));
    };
    net.spawn(&host, Box::new(job));
    Ok(answer)
}

/// E162-M1: the loader of a thread, with what the page's knows of CORS.
struct Sharing<'a>(&'a crate::RouterLoader, CorsCache);

impl ResourceLoader for Sharing<'_> {
    fn fetch(&self, url: &Url) -> Result<Resource, LoadError> {
        self.0.fetch(url)
    }
    fn request(&self, req: &NetRequest) -> Result<NetResponse, LoadError> {
        self.0.request(req)
    }
    fn cors_cache(&self) -> Option<&CorsCache> {
        Some(&self.1)
    }
}

/// E145-M7: load `asks` ahead, several at once, each as [`load`] will ask for it:
/// what needs CORS too, by the same rules. A caching loader keeps the answers.
/// (E162-M1: it does not wait for them if they can go on their own.)
pub fn prefetch(loader: &dyn ResourceLoader, asks: &[Load]) {
    if loader.background().is_some() && loader.flights().is_some() {
        for ask in asks {
            start(loader, ask);
        }
        return;
    }
    let asks = asks.iter().filter(|a| a.may(a.url, false));
    let (cors, plain): (Vec<&Load>, Vec<&Load>) = asks.partition(|a| a.cors());
    // A redirect every element that asks for the URL may follow.
    let mut by: HashMap<&Url, Vec<&Load>> = HashMap::new();
    let mut urls = Vec::new();
    for ask in plain {
        let all = by.entry(ask.url).or_default();
        if all.is_empty() {
            urls.push(ask.url.clone());
        }
        all.push(ask);
    }
    let may = |url: &Url, to: &Url| by.get(url).is_some_and(|b| b.iter().all(|a| a.may(to, true)));
    loader.prefetch_if(&urls, &may);
    let Some(cache) = loader.cors_cache() else { return };
    let mut jobs = Vec::new();
    let mut seen = HashSet::new();
    for ask in cors {
        let key = ask.key();
        if !cache.answers().contains_key(&key) && seen.insert(key.clone()) {
            jobs.push((key, ask));
        }
    }
    let got = Mutex::new(Vec::new());
    loader.parallel(jobs.len(), &|net, i| {
        let (key, ask) = &jobs[i];
        let res = with_cors(net, ask);
        if !ask.was_blocked() {
            got.lock().unwrap_or_else(PoisonError::into_inner).push((key.clone(), res));
        }
    });
    cache.answers().extend(got.into_inner().unwrap_or_else(PoisonError::into_inner));
}

/// E152-M3: the files at `urls` as fonts of a document (CSS Fonts 4 §4.8.2): always asked
/// for with CORS, several at once; `None` for what does not come.
pub fn fonts(
    loader: &dyn ResourceLoader,
    client: &Client,
    csp: &Csp,
    urls: &[String],
) -> Vec<Option<Vec<u8>>> {
    let urls: Vec<_> = urls.iter().map(|u| Url::parse(u).ok()).collect();
    let ask = |url| Load {
        crossorigin: Some("anonymous"),
        ..Load::plain(client, csp, "font-src", url)
    };
    let asks: Vec<Load> = urls.iter().flatten().map(ask).collect();
    prefetch(loader, &asks);
    let mut files = asks.iter().map(|ask| load(loader, ask).ok().map(|f| f.0.bytes));
    urls.iter().map(|url| url.as_ref().and_then(|_| files.next()?)).collect()
}

fn with_cors(loader: &dyn ResourceLoader, ask: &Load) -> Result<Resource, LoadError> {
    let (_, include, _) = ask.key();
    let mut req = FetchRequest {
        method: "GET".into(),
        url: ask.url.clone(),
        headers: Vec::new(),
        body: None,
        streamed: false,
        mode: Mode::Cors,
        credentials: if include { Credentials::Include } else { Credentials::SameOrigin },
        redirect: Redirect::Follow,
        referrer: None,
        policy: String::new(),
        integrity: String::new(),
    };
    let (flow, res) = run(loader, ask.client, &mut req, &mut |to, r| ask.may(to, r))?;
    let res = res.ok_or_else(|| refused("redirect not followed", ask.url))?;
    if !(200..300).contains(&res.status) {
        return Err(LoadError::Http { status: res.status, url: flow.url });
    }
    let content_type = values(&res.headers, "content-type").next().map(str::to_string);
    let hops = flow.hops.iter().map(|u| (HOP.to_string(), u.to_string()));
    Ok(Resource {
        content_type,
        bytes: res.body,
        headers: res.headers.into_iter().chain(hops).collect(),
        final_url: Some(flow.url),
    })
}

impl<'a> Load<'a> {
    /// What no element with attributes asks for.
    pub fn plain(client: &'a Client, csp: &'a Csp, directive: &'a str, url: &'a Url) -> Load<'a> {
        let (nonce, crossorigin, integrity) = (None, None, None);
        let blocked = AtomicBool::new(false);
        let parser = true;
        Load { client, csp, directive, url, nonce, crossorigin, integrity, parser, blocked }
    }
}

/// SRI §3.3.5: with an `integrity`, only what may be read and matches it.
fn whole(ask: &Load, res: Resource, readable: bool) -> Result<(Resource, bool), LoadError> {
    let meta = ask.integrity.unwrap_or_default().trim();
    if meta.is_empty() || readable && integrity_matches(meta, &res.bytes) {
        return Ok((res, readable));
    }
    Err(refused("integrity mismatch", ask.url))
}

#[cfg(test)]
mod e145_tests {
    use super::*;

    type Answer = (u16, Vec<(&'static str, &'static str)>);

    /// Answers by URL, and keeps `METHOD url header=value…` of each request.
    use std::cell::RefCell;
    struct Net(Vec<(&'static str, Answer)>, RefCell<Vec<String>>);

    impl ResourceLoader for Net {
        fn fetch(&self, url: &Url) -> Result<Resource, LoadError> {
            Err(LoadError::NotFound(url.clone()))
        }

        fn request(&self, req: &NetRequest) -> Result<NetResponse, LoadError> {
            assert!(req.redirect != Redirect::Follow, "each hop is looked at");
            let mut line = format!("{} {}", req.method, req.url);
            for (n, v) in &req.headers {
                if !n.starts_with("Accept") && n != "Referer" {
                    line += &format!(" {}={v}", n.to_ascii_lowercase());
                }
            }
            line += if req.credentials { " cookies" } else { "" };
            self.1.borrow_mut().push(line);
            let (_, answer) = self.0.iter().find(|(u, _)| *u == req.url.as_str()).unwrap();
            let headers = answer.1.iter().map(|(n, v)| (n.to_string(), v.to_string()));
            Ok(NetResponse {
                status: answer.0,
                status_text: String::new(),
                headers: headers.collect(),
                body: b"body".to_vec(),
                url: req.url.clone(),
                redirected: false,
            })
        }
    }

    fn url(s: &str) -> Url {
        Url::parse(s).unwrap()
    }

    fn request(method: &str, to: &str, headers: &[(&str, &str)]) -> FetchRequest {
        FetchRequest {
            method: method.into(),
            url: url(to),
            headers: headers.iter().map(|(n, v)| (n.to_string(), v.to_string())).collect(),
            body: None,
            streamed: false,
            mode: Mode::Cors,
            credentials: Credentials::SameOrigin,
            redirect: Redirect::Follow,
            referrer: None,
            policy: String::new(),
            integrity: String::new(),
        }
    }

    /// What `req` gives a page at `page`, and what was sent for it.
    fn run(
        page: &str,
        req: FetchRequest,
        net: Vec<(&'static str, Answer)>,
    ) -> (Option<FetchResponse>, Vec<String>) {
        let net = Net(net, RefCell::default());
        let client = Client::of(&url(page), &Csp::default(), false);
        let res = fetch(&net, &client, req, &mut |_, _| true);
        (res.ok(), net.1.into_inner())
    }

    const PAGE: &str = "http://a.test/p";
    const ANY: (&str, &str) = ("access-control-allow-origin", "*");

    #[test]
    fn what_a_page_may_not_send_is_left_out_or_asked_for() {
        let own = vec![("http://a.test/x", (200, vec![]))];
        let headers =
            [("Cookie", "a"), ("host", "b"), ("Sec-X", "c"), ("X-HTTP-Method", "a, track")];
        let (_, sent) = run(PAGE, request("get", "http://a.test/x", &headers), own.clone());
        assert_eq!(sent, ["GET http://a.test/x cookies"]);
        let (res, sent) = run(PAGE, request("TRACE", "http://a.test/x", &[]), own);
        assert!(res.is_none() && sent.is_empty());
        // Another origin that does not agree gets no more than the question.
        let headers = [("content-type", "application/json"), ("X-B", "1")];
        let other = |h| vec![("http://b.test/x", (200, h))];
        let (res, sent) = run(PAGE, request("POST", "http://b.test/x", &headers), other(vec![ANY]));
        let asked = "OPTIONS http://b.test/x access-control-request-method=POST \
                     origin=http://a.test access-control-request-headers=content-type,x-b";
        assert!(res.is_none());
        assert_eq!(sent, [asked]);
        let agreed = vec![ANY, ("access-control-allow-headers", "x-b, Content-Type")];
        let (res, sent) = run(PAGE, request("POST", "http://b.test/x", &headers), other(agreed));
        assert_eq!((res.unwrap().kind, sent.len()), ("cors", 2));
    }

    #[test]
    fn a_quoted_comma_separates_no_methods() {
        assert!(!forbidden_header("x-http-method", "\",TRACE\","));
        assert!(forbidden_header("X-Method-Override", "\"a,b\" , trace"));
    }

    #[test]
    fn every_hop_is_checked() {
        let to = |u| (302, vec![("location", u)]);
        let cors = |u| (302, vec![("location", u), ANY]);
        // The first answer of another origin does not allow it.
        let net = vec![
            ("http://a.test/1", to("http://b.test/2")),
            ("http://b.test/2", to("http://b.test/3")),
            ("http://b.test/3", (200, vec![ANY])),
        ];
        let secret = [("Authorization", "s")];
        let (res, sent) = run(PAGE, request("GET", "http://a.test/1", &[]), net);
        assert!(res.is_none());
        assert_eq!(sent.len(), 2);
        // From one other origin to a third: no one is told whose request it is.
        let ok = vec![("access-control-allow-origin", "null"), ("set-cookie", "c"), ("x", "y")];
        let net = vec![
            ("http://b.test/2", cors("http://a.test/3")),
            ("http://a.test/3", (200, ok)),
        ];
        let (res, sent) = run(PAGE, request("GET", "http://b.test/2", &[]), net);
        assert_eq!(sent[1], "GET http://a.test/3 origin=null");
        let res = res.unwrap();
        assert_eq!((res.kind, res.redirected, res.headers.len()), ("cors", true, 0));
        // `Authorization` stays with the origin it was for; a body is asked for again.
        let net = vec![
            ("http://a.test/1", (307, vec![("location", "http://b.test/3")])),
            ("http://b.test/3", (200, vec![ANY])),
        ];
        let (_, sent) = run(PAGE, request("PUT", "http://a.test/1", &secret), net);
        assert_eq!(sent.len(), 2, "{sent:?}");
        assert!(sent[1].starts_with("OPTIONS") && !sent[1].contains("authorization"));
        // A user name and password, another scheme, no end.
        for bad in ["http://u:p@b.test/3", "data:,x", "file:///x", "http://a.test/1"] {
            let net = vec![("http://a.test/1", to(bad))];
            assert!(run(PAGE, request("GET", "http://a.test/1", &[]), net).0.is_none(), "{bad}");
        }
    }

    #[test]
    fn a_response_shows_what_its_kind_allows() {
        let headers = vec![("set-cookie", "a=1"), ("x-a", "1"), ("content-type", "t/t")];
        let net = || vec![("http://b.test/x", (201, headers.clone()))];
        let (res, _) = run("http://b.test/", request("GET", "http://b.test/x", &[]), net());
        let res = res.unwrap();
        assert_eq!((res.kind, res.headers.len()), ("basic", 2));
        let mut req = request("GET", "http://b.test/x", &[]);
        req.mode = Mode::NoCors;
        let (res, _) = run(PAGE, req.clone(), net());
        let res = res.unwrap();
        assert_eq!((res.kind, res.status, res.url.as_str()), ("opaque", 0, ""));
        assert!(res.headers.is_empty() && res.body.is_none());
        req.integrity = "sha256-x".into();
        assert!(run(PAGE, req, net()).0.is_none());
        let mut req = request("GET", "http://b.test/x", &[]);
        req.credentials = Credentials::Include;
        let star = vec![("http://b.test/x", (200, vec![ANY]))];
        assert!(run(PAGE, req, star).0.is_none(), "`*` is not for cookies");
    }

    #[test]
    fn a_secure_page_an_opaque_one_and_local_files() {
        let any = || vec![("http://b.test/x", (200, vec![ANY]))];
        let get = |u| request("GET", u, &[]);
        assert!(run("https://a.test/", get("http://b.test/x"), any()).1.is_empty());
        let mut client = Client::of(&url("http://b.test/"), &Csp::default(), false);
        assert!(client.same_origin(&url("http://b.test/x")));
        let sandbox = Csp::new("http://b.test/", &["sandbox allow-scripts".into()]);
        client = Client::of(&url("http://b.test/"), &sandbox, false);
        assert!(!client.same_origin(&url("http://b.test/x")));
        assert_eq!(client.serialized(), "null");
        assert!(run(PAGE, get("file:///etc/hosts"), any()).0.is_none());
        assert!(run(PAGE, get("http://b.test:25/"), any()).1.is_empty());
        assert!(run(PAGE, get("blob:http://b.test/1"), any()).1.is_empty());
    }

    #[test]
    fn an_agreement_is_kept_as_long_as_the_server_says() {
        let agreed = |age: &'static str| {
            let named = ("access-control-allow-headers", "x-a");
            let headers = vec![ANY, named, ("access-control-max-age", age)];
            vec![("http://b.test/x", (200, headers.clone())), ("http://b.test/y", (200, headers))]
        };
        let sent = |age, then: (&str, &str, &str, Credentials)| {
            let net = Net(agreed(age), RefCell::default());
            let cache = crate::CachingLoader::new(&net);
            let ask = |(page, to, name, credentials): (&str, &str, &str, Credentials)| {
                let client = Client::of(&url(page), &Csp::default(), false);
                let req = FetchRequest { credentials, ..request("GET", to, &[(name, "1")]) };
                let _ = fetch(&cache, &client, req, &mut |_, _| true);
            };
            ask((PAGE, "http://b.test/x", "X-A", Credentials::SameOrigin));
            ask(then);
            let asked = net.1.borrow().iter().filter(|l| l.starts_with("OPTIONS")).count();
            asked
        };
        let (x, same) = ("http://b.test/x", Credentials::SameOrigin);
        assert_eq!(sent("60", (PAGE, x, "X-A", same)), 1);
        assert_eq!(sent("no", (PAGE, x, "X-A", same)), 1); // 5 seconds
        assert_eq!(sent("0", (PAGE, x, "X-A", same)), 2);
        // Not for another header, URL, origin, or with cookies.
        assert_eq!(sent("60", (PAGE, x, "X-B", same)), 2);
        assert_eq!(sent("60", (PAGE, "http://b.test/y", "X-A", same)), 2);
        assert_eq!(sent("60", ("http://c.test/", x, "X-A", same)), 2);
        assert_eq!(sent("60", (PAGE, x, "X-A", Credentials::Include)), 2);
    }

    #[test]
    fn a_cors_load_is_kept_for_its_origin() {
        let to = ("location", "http://d.test/y");
        let net = Net(
            vec![
                ("http://b.test/x", (302, vec![to, ANY])),
                ("http://d.test/y", (200, vec![ANY])),
            ],
            RefCell::default(),
        );
        let cache = crate::CachingLoader::new(&net);
        let x = url("http://b.test/x");
        let get = |page: &str, csp: &str| {
            let csp = Csp::new(page, &[csp.to_string()]);
            let client = Client::of(&url(page), &csp, false);
            let ask = Load::plain(&client, &csp, "script-src", &x);
            let res = load(&cache, &Load { crossorigin: Some(""), ..ask });
            (res.is_ok_and(|(_, readable)| readable), net.1.borrow().len())
        };
        assert_eq!(get(PAGE, "img-src *"), (true, 2));
        assert_eq!(get(PAGE, "script-src http://b.test/"), (false, 2));
        assert_eq!(get("http://c.test/", "img-src *"), (true, 4));
        assert_eq!(get(PAGE, "script-src 'none'"), (false, 4));
    }

    #[test]
    fn who_may_load_files_and_what_is_mixed_content() {
        let none = Csp::default();
        let sandbox = Csp::new("file:///p", &["sandbox allow-scripts".into()]);
        for (page, csp, file) in [
            ("file:///d/p.html", &none, true),
            ("file:///d/p.html", &sandbox, true),
            ("data:text/html,x", &none, false),
            ("about:srcdoc", &none, false),
            ("http://a.test/", &none, false),
        ] {
            let client = Client::of(&url(page), csp, false);
            let to = url("file:///d/a.png");
            let ask = Load::plain(&client, &none, "img-src", &to);
            assert_eq!(ask.may(&to, false), file, "{page}");
        }
        let inside = Client::of(&url("data:text/html,x"), &none, true);
        assert!(inside.mixed(&url("http://b.test/")) && !inside.mixed(&url("https://b.test/")));
    }

    #[test]
    fn a_text_track_is_its_own_or_asks_for_cors() {
        let x = url("http://b.test/x");
        let get = |page: &str, crossorigin| {
            let net = Net(vec![("http://b.test/x", (200, vec![ANY]))], RefCell::default());
            let (client, csp) = (Client::of(&url(page), &Csp::default(), false), Csp::default());
            let ask = Load::plain(&client, &csp, "media-src", &x);
            let ok = load(&net, &Load { crossorigin, ..ask }).is_ok();
            (ok, net.1.into_inner().len())
        };
        assert_eq!(get(PAGE, None), (false, 0), "not even asked");
        assert_eq!(get(PAGE, Some("")), (true, 1));
        assert_eq!(get(PAGE, Some("use-credentials")), (false, 1), "`*` is not for cookies");
    }

    #[test]
    fn integrity_takes_the_strongest_digest() {
        let good = "sha256-Iw2DWNyOiJC0xYskyvNIHixFg7Y2Y7dRNXOwVZ7l5kU="; // not of "x"
        let x = "sha256-LXEWQrcmsEQBYnyp+6wy9chTD7GQPMTbAiWHF5IaSIE=";
        assert!(integrity_matches(x, b"x") && integrity_matches(&format!("{good} {x}"), b"x"));
        assert!(!integrity_matches(good, b"x"));
        assert!(!integrity_matches(&format!("{x} sha384-AAAA"), b"x"));
        assert!(integrity_matches("md5-1 nonsense sha256-!", b"x"));
    }
}
