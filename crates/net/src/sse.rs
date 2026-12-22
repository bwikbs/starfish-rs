//! E102-M3: server-sent events — the `text/event-stream` parser (HTML
//! §9.2.6 "Interpreting an event stream") and the streaming connection an
//! `EventSource` runs on a background thread: GET with
//! `Accept: text/event-stream`, the status / MIME / CORS checks, the body
//! read as it arrives, and reconnection after `retry` ms with
//! `Last-Event-ID`.

use std::io::Read;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Sender;
use std::sync::Arc;
use std::time::Duration;

use cookie_store::{CookieStore, RawCookie};
use url::Url;

use crate::csp::Csp;
use crate::fetch::{Client, Credentials, Flow, Mode};

/// The longest line of a stream, in bytes.
const MAX_LINE: usize = 10 << 20;

/// The reconnection time before a `retry` field sets one (as browsers).
pub const DEFAULT_RETRY_MS: u64 = 3_000;

/// One dispatched event: its type, data and the last event ID.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Event {
    pub kind: String,
    pub data: String,
    pub id: String,
}

/// The event-stream parser. Feed it the body bytes as they arrive; call
/// [`Parser::end_stream`] when a connection ends. The last event ID and the
/// reconnection time persist across connections.
#[derive(Debug, Default)]
pub struct Parser {
    /// The bytes of the line being read.
    line: Vec<u8>,
    /// Some line was read on this connection (so no more BOM to strip).
    started: bool,
    /// The previous byte was CR (a following LF ends nothing).
    cr: bool,
    event: String,
    data: String,
    id_buffer: String,
    /// The last event ID string (sent as `Last-Event-ID` on reconnection).
    pub last_event_id: String,
    /// The reconnection time a `retry` field set, in ms.
    pub retry: Option<u64>,
}

impl Parser {
    /// Parse `bytes`; the events whose blank line arrived, in order.
    pub fn feed(&mut self, bytes: &[u8]) -> Vec<Event> {
        let mut out = Vec::new();
        for &b in bytes {
            let cr = std::mem::replace(&mut self.cr, b == b'\r');
            match b {
                b'\n' if cr => {}
                b'\r' | b'\n' => out.extend(self.end_line()),
                // E145-M7: what a line has beyond this is dropped.
                _ if self.line.len() < MAX_LINE => self.line.push(b),
                _ => {}
            }
        }
        out
    }

    /// The connection ended: an incomplete line or event is dropped.
    pub fn end_stream(&mut self) {
        self.line.clear();
        self.started = false;
        self.cr = false;
        self.event.clear();
        self.data.clear();
        // The incomplete event's `id` goes with it (as browsers and WPT
        // `format-data-before-final-empty-line` do).
        self.id_buffer.clone_from(&self.last_event_id);
    }

    fn end_line(&mut self) -> Option<Event> {
        // CR and LF never occur inside a UTF-8 sequence, so decoding line by
        // line is the stream decode.
        let mut line = String::from_utf8_lossy(&self.line).into_owned();
        self.line.clear();
        if !std::mem::replace(&mut self.started, true) && line.starts_with('\u{feff}') {
            line.remove(0);
        }
        if line.is_empty() {
            return self.dispatch();
        }
        let (field, value) = match line.split_once(':') {
            Some((f, v)) => (f, v.strip_prefix(' ').unwrap_or(v)),
            None => (line.as_str(), ""),
        };
        match field {
            "event" => self.event = value.to_string(),
            "data" if self.data.len() < MAX_LINE => {
                self.data.push_str(value);
                self.data.push('\n');
            }
            "id" if !value.contains('\0') => self.id_buffer = value.to_string(),
            "retry" if !value.is_empty() && value.bytes().all(|b| b.is_ascii_digit()) => {
                self.retry = value.parse().ok().or(self.retry);
            }
            _ => {}
        }
        None
    }

    fn dispatch(&mut self) -> Option<Event> {
        self.last_event_id = self.id_buffer.clone();
        let mut data = std::mem::take(&mut self.data);
        let kind = std::mem::take(&mut self.event);
        if data.is_empty() {
            return None;
        }
        data.pop();
        Some(Event {
            kind: if kind.is_empty() {
                "message".into()
            } else {
                kind
            },
            data,
            id: self.last_event_id.clone(),
        })
    }
}

/// What the connection thread reports, in order.
#[derive(Debug, PartialEq, Eq)]
pub enum Msg {
    /// Connected (status 200, `text/event-stream`); the final URL's origin.
    Open(String),
    Event(Event),
    /// The connection was lost; reconnecting after the reconnection time.
    Lost,
    /// Failed for good (bad status / MIME / scheme, CORS): no reconnection.
    Fail,
}

/// An `EventSource` request.
pub struct Request {
    pub url: Url,
    /// E145-M2: the document or worker that asks, and its policies.
    pub client: Client,
    pub csp: Csp,
    /// Cookies same-origin, or always (`withCredentials`).
    pub credentials: Credentials,
    /// The page's cookies for `url` (`a=1; b=2`) to start with.
    pub cookies: String,
}

/// Start the connection thread. It stops when `closed` is set or `tx`'s
/// receiver is gone (checked between reads).
// shortcut: a blocked read is not interrupted by `close()`, so a silent
// server keeps the thread and socket until it sends or hangs up; use a
// non-blocking transport if pages open many idle streams.
pub fn spawn(req: Request, closed: Arc<AtomicBool>, tx: Sender<Msg>) {
    std::thread::spawn(move || run(req, &closed, &tx));
}

fn run(req: Request, closed: &AtomicBool, tx: &Sender<Msg>) {
    if !matches!(req.url.scheme(), "http" | "https") {
        // shortcut: `data:` / `blob:` streams fail like other schemes; read
        // them through the loader if a page needs one.
        let _ = tx.send(Msg::Fail);
        return;
    }
    let agent = agent();
    let mut jar = CookieStore::default();
    let seed = req.cookies.split("; ").filter_map(|c| c.split_once('='));
    let seed = seed.map(|(n, v)| RawCookie::new(n.to_string(), v.to_string()));
    jar.store_response_cookies(seed, &req.url);
    let mut parser = Parser::default();
    while !closed.load(Ordering::Relaxed) {
        match connect(&agent, &req, &parser.last_event_id, &mut jar) {
            Some(Ok((origin, mut body))) => {
                if tx.send(Msg::Open(origin)).is_err() {
                    return;
                }
                let mut buf = [0u8; 4096];
                while let Ok(n @ 1..) = body.read(&mut buf) {
                    if closed.load(Ordering::Relaxed) {
                        return;
                    }
                    for ev in parser.feed(&buf[..n]) {
                        if tx.send(Msg::Event(ev)).is_err() {
                            return;
                        }
                    }
                }
                parser.end_stream();
            }
            Some(Err(())) => {
                let _ = tx.send(Msg::Fail);
                return;
            }
            None => {}
        }
        if closed.load(Ordering::Relaxed) || tx.send(Msg::Lost).is_err() {
            return;
        }
        let ms = parser.retry.unwrap_or(DEFAULT_RETRY_MS);
        std::thread::sleep(Duration::from_millis(ms));
    }
}

/// Our agent: redirects given back, no body timeout, WPT hosts → 127.0.0.1.
fn agent() -> ureq::Agent {
    let timeout = Some(Duration::from_secs(30));
    let config = ureq::Agent::config_builder()
        .timeout_connect(timeout)
        .timeout_recv_response(timeout)
        .user_agent(concat!("starfish-rs/", env!("CARGO_PKG_VERSION")))
        .http_status_as_error(false)
        .max_redirects(0) // E145-M2: `connect` follows them
        // Nor is a connection used again that the server may just be closing.
        .max_idle_connections_per_host(0)
        .build();
    ureq::Agent::with_parts(
        config,
        ureq::unversioned::transport::DefaultConnector::default(),
        crate::http::WptHosts::default(),
    )
}

type Body = ureq::BodyReader<'static>;

/// One fetch: `Some(Ok)` connected, `Some(Err)` fail for good, `None` a
/// network error (reconnect). E145-M2: every hop by the rules of [`Flow`].
// shortcut: cookies live in a jar of this connection only (seeded from the
// page's, not written back); share the loader's jar when a page reads a
// cookie the stream set.
fn connect(
    agent: &ureq::Agent,
    req: &Request,
    last_id: &str,
    jar: &mut CookieStore,
) -> Option<Result<(String, Body), ()>> {
    let mut flow = Flow::new(&req.client, Mode::Cors, req.credentials, &req.url);
    let mut may = |to: &Url, r| req.csp.allows_hop("connect-src", to, None, r);
    let resp = loop {
        if flow.enter(&mut may).is_err() {
            return Some(Err(()));
        }
        let resp = hop(agent, &flow, last_id, jar)?;
        let headers = resp.headers().iter().map(|(n, v)| {
            let v = v.as_bytes().iter().map(|&b| b as char).collect();
            (n.as_str().to_string(), v)
        });
        let headers: Vec<(String, String)> = headers.collect();
        if flow.check(&headers).is_err() {
            return Some(Err(()));
        }
        if !matches!(resp.status().as_u16(), 301..=303 | 307 | 308) {
            break resp;
        }
        match flow.follow(&headers) {
            Ok(true) => {}
            Ok(false) => break resp,
            Err(_) => return Some(Err(())),
        }
    };
    let mime = resp.headers().get("content-type").and_then(|v| v.to_str().ok());
    let essence = mime.unwrap_or("").split(';').next().unwrap_or("").trim();
    if resp.status() != 200 || !essence.eq_ignore_ascii_case("text/event-stream") {
        return Some(Err(()));
    }
    let origin = flow.url.origin().ascii_serialization();
    Some(Ok((origin, resp.into_body().into_reader())))
}

/// Ask the server at `flow.url`.
fn hop(
    agent: &ureq::Agent,
    flow: &Flow,
    last_id: &str,
    jar: &mut CookieStore,
) -> Option<ureq::http::Response<ureq::Body>> {
    // Cache mode "no-store" goes on the wire as `no-cache` (Fetch §4.5).
    let mut b = ureq::http::Request::get(flow.url.as_str())
        .header("Accept", "text/event-stream")
        .header("Cache-Control", "no-cache")
        .header("Pragma", "no-cache");
    if !last_id.is_empty() {
        b = b.header("Last-Event-ID", last_id.as_bytes());
    }
    if let Some(origin) = flow.origin() {
        b = b.header("Origin", origin);
    }
    let cookies = jar
        .matches(&flow.url)
        .into_iter()
        .map(|c| format!("{}={}", c.name(), c.value()));
    let cookies: Vec<String> = cookies.collect();
    if flow.cookies() && !cookies.is_empty() {
        b = b.header("Cookie", cookies.join("; "));
    }
    let resp = agent.run(b.body(()).ok()?).ok()?;
    if flow.cookies() {
        let set = resp.headers().get_all("set-cookie").iter();
        let set = set.filter_map(|v| RawCookie::parse(v.to_str().ok()?.to_owned()).ok());
        jar.store_response_cookies(set, &flow.url);
    }
    Some(resp)
}

#[cfg(test)]
mod e102_tests {
    use super::*;

    fn parse(chunks: &[&[u8]]) -> (Vec<Event>, Parser) {
        let mut p = Parser::default();
        let evs = chunks.iter().flat_map(|c| p.feed(c)).collect();
        (evs, p)
    }

    fn ev(kind: &str, data: &str, id: &str) -> Event {
        Event {
            kind: kind.into(),
            data: data.into(),
            id: id.into(),
        }
    }

    #[test]
    fn fields_and_named_events() {
        let (evs, _) = parse(&[b"data: a\n\nevent: ping\ndata:b\nfoo: x\nbar\n\n"]);
        assert_eq!(evs, [ev("message", "a", ""), ev("ping", "b", "")]);
        // An empty `event` resets to `message`; only one leading space goes.
        let (evs, _) = parse(&[b"event:\ndata:  two\n\n"]);
        assert_eq!(evs, [ev("message", " two", "")]);
        // A field without a colon has an empty value.
        let (evs, _) = parse(&[b"data\ndata\n\n"]);
        assert_eq!(evs, [ev("message", "\n", "")]);
    }

    #[test]
    fn a_line_and_an_event_have_a_limit() {
        let (_, mut p) = parse(&[]);
        for _ in 0..3 {
            p.feed(&vec![b'x'; MAX_LINE]);
        }
        assert_eq!(p.line.len(), MAX_LINE);
        p.end_stream();
        let mut line = vec![b'x'; MAX_LINE / 2];
        line.splice(0..0, *b"data:");
        line.push(b'\n');
        for _ in 0..5 {
            p.feed(&line);
        }
        assert!(p.data.len() < 2 * MAX_LINE);
    }

    #[test]
    fn line_endings_and_split_chunks() {
        let (evs, _) = parse(&[b"data:test\r\ndata\ndata:test\r\n\r"]);
        assert_eq!(evs, [ev("message", "test\n\ntest", "")]);
        // A CRLF split across chunks is one line end.
        let (evs, _) = parse(&[b"data:a\r", b"\ndata:b\r", b"\n\r", b"\n"]);
        assert_eq!(evs, [ev("message", "a\nb", "")]);
        // A UTF-8 character split across chunks.
        let (evs, _) = parse(&[b"data:\xe2\x80", b"\xa6\n\n"]);
        assert_eq!(evs, [ev("message", "\u{2026}", "")]);
    }

    #[test]
    fn multi_line_data_and_unfinished_event() {
        let (evs, mut p) = parse(&[b"data:1\ndata:2\n\ndata:3"]);
        assert_eq!(evs, [ev("message", "1\n2", "")]);
        p.end_stream();
        assert!(p.feed(b"\n\n").is_empty());
        // An unfinished event's id is dropped with it.
        let (_, mut p) = parse(&[b"id: 1\ndata:a\n\nid: 2\ndata:b"]);
        p.end_stream();
        assert_eq!(p.feed(b"data:c\n\n"), [ev("message", "c", "1")]);
    }

    #[test]
    fn ids_persist_and_ignore_nul() {
        let (evs, p) = parse(&[b"id: 1\ndata:a\n\ndata:b\n\nid\ndata:c\n\nid:x\0\ndata:d\n\n"]);
        let want = [
            ev("message", "a", "1"),
            ev("message", "b", "1"),
            ev("message", "c", ""),
            ev("message", "d", ""),
        ];
        assert_eq!(evs, want);
        assert_eq!(p.last_event_id, "");
        // An id without data still sets the last event ID.
        let (evs, p) = parse(&[b"id: 7\n\n"]);
        assert!(evs.is_empty());
        assert_eq!(p.last_event_id, "7");
    }

    #[test]
    fn retry_digits_only() {
        let (_, p) = parse(&[b"retry: 200\n"]);
        assert_eq!(p.retry, Some(200));
        let (_, p) = parse(&[b"retry: 200\nretry: 1x\nretry\nretry: -1\n"]);
        assert_eq!(p.retry, Some(200));
    }

    #[test]
    fn bom_and_comments() {
        let (evs, _) = parse(&[b"\xef\xbb\xbfdata:1\n\n\xef\xbb\xbfdata:2\n\n"]);
        assert_eq!(evs, [ev("message", "1", "")]);
        let (evs, _) = parse(&[b"\xef\xbb\xbf\xef\xbb\xbfdata:1\n\ndata:2\n\n"]);
        assert_eq!(evs, [ev("message", "2", "")]);
        let (evs, _) = parse(&[b":comment\n: data:x\ndata:y\n:\n\n"]);
        assert_eq!(evs, [ev("message", "y", "")]);
    }
}
