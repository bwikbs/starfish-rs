//! E184: what the pages ask servers for. The `Network` events come from the thread that
//! loads; a request that a client has paused (`Fetch`) keeps that thread waiting, which may
//! be the one all methods run on. So what goes on with it is taken from the clients where
//! their messages are read.
// shortcut: until the client says what becomes of the request, a page that waits for it
// answers nothing else (Chrome does); give each tab a thread when a client needs that.

use std::collections::{HashMap, VecDeque};
use std::sync::mpsc::{channel, Sender};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use base64::{engine::general_purpose::STANDARD as BASE64, Engine};
use serde_json::{json, Value as Json};
use starfish::watch::{Changes, Sent, Verdict, Watch, MAIN};
use starfish::{LoadError, NetResponse, Url};

use crate::browser::{failed, random_id, text, Answer, BAD_PARAMS};
use crate::page::now;
use crate::socket::Outgoing;

/// What `Network.getResponseBody` can still give, all tabs together.
const KEPT: usize = 64 << 20;

/// A session that enabled `Network` or `Fetch`.
struct Listener {
    connection: u64,
    session: Option<String>,
    tab: String,
    out: Outgoing,
    network: bool,
    /// `Fetch.enable`: (glob, resource type) of what is paused.
    patterns: Vec<(String, Option<String>)>,
    /// E186-M2: what its tab's requests have: of `setUserAgentOverride`, and the others.
    own: [Vec<(String, String)>; 2],
}

impl Listener {
    fn is(&self, connection: u64, session: Option<&str>) -> bool {
        self.connection == connection && self.session.as_deref() == session
    }

    fn tell(&mut self, method: &str, params: &Json) {
        let mut event = json!({ "method": method, "params": params });
        if let Some(id) = &self.session {
            event["sessionId"] = id.as_str().into();
        }
        self.out.send(event.to_string());
    }

    fn pauses(&self, url: &str, kind: &str) -> bool {
        let fits = |p: &(String, Option<String>)| p.1.as_deref().is_none_or(|k| k == kind) && glob(&p.0, url);
        self.patterns.iter().any(fits)
    }
}

struct Paused {
    connection: u64,
    session: Option<String>,
    tab: String,
    go: Sender<Verdict>,
}

#[derive(Default)]
struct State {
    listeners: Vec<Listener>,
    paused: HashMap<String, Paused>,
    /// How many documents each tab has shown.
    documents: HashMap<String, u64>,
    /// The `requestId` of the documents on their way.
    main: HashMap<u64, String>,
    /// (tab, `requestId`, body), the oldest first.
    bodies: VecDeque<(String, String, Vec<u8>)>,
    size: usize,
}

#[derive(Default)]
pub(crate) struct Traffic(Mutex<State>);

/// What a tab's loader reports to.
struct Watcher {
    traffic: Arc<Traffic>,
    tab: String,
}

impl Traffic {
    fn state(&self) -> MutexGuard<'_, State> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn watcher(self: &Arc<Self>, tab: &str) -> Arc<dyn Watch> {
        Arc::new(Watcher { traffic: self.clone(), tab: tab.into() })
    }

    /// The tab shows its `number`th document.
    pub fn shows(&self, tab: &str, number: u64) {
        self.state().documents.insert(tab.into(), number);
    }

    pub fn closed(&self, tab: &str) {
        let mut s = self.state();
        s.documents.remove(tab);
        s.bodies.retain(|b| b.0 != tab);
        s.size = s.bodies.iter().map(|b| b.2.len()).sum();
    }

    fn listen(&self, connection: u64, session: Option<&str>, tab: &str, out: Outgoing, change: impl FnOnce(&mut Listener)) {
        let mut s = self.state();
        if !s.listeners.iter().any(|l| l.is(connection, session)) {
            let (session, tab) = (session.map(String::from), tab.into());
            s.listeners.push(Listener { connection, session, tab, out, network: false, patterns: Vec::new(), own: Default::default() });
        }
        change(s.listeners.iter_mut().find(|l| l.is(connection, session)).expect("there now"));
    }

    pub fn network(&self, connection: u64, session: Option<&str>, tab: &str, out: Outgoing, on: bool) {
        self.listen(connection, session, tab, out, |l| l.network = on);
    }

    /// E186-M2
    pub fn own_headers(
        &self,
        connection: u64,
        session: Option<&str>,
        tab: &str,
        out: Outgoing,
        agent: bool,
        headers: Vec<(String, String)>,
    ) {
        self.listen(connection, session, tab, out, |l| l.own[usize::from(!agent)] = headers);
    }

    /// `Fetch.enable`.
    pub fn pause(&self, connection: u64, session: Option<&str>, tab: &str, out: Outgoing, params: &Json) -> Answer {
        let every = json!([{}]);
        let mut patterns = Vec::new();
        for p in params["patterns"].as_array().or(every.as_array()).expect("an array") {
            // shortcut: nor `authRequired`, whatever `handleAuthRequests` says: the engine
            // asks no one for passwords.
            if p["requestStage"] == "Response" {
                return failed("requests are paused before they are sent, not at their response");
            }
            let kind = p["resourceType"].as_str().map(String::from);
            patterns.push((p["urlPattern"].as_str().unwrap_or("*").to_string(), kind));
        }
        self.listen(connection, session, tab, out, |l| l.patterns = patterns);
        Ok(json!({}))
    }

    /// Pause nothing more for the listeners that `which` names by connection, session and
    /// tab, and let go what is.
    fn stop(&self, which: impl Fn(u64, Option<&str>, &str) -> bool) {
        let mut s = self.state();
        for l in &mut s.listeners {
            if which(l.connection, l.session.as_deref(), &l.tab) {
                l.patterns.clear();
            }
        }
        // (Without a sender the loader goes on.)
        s.paused.retain(|_, p| !which(p.connection, p.session.as_deref(), &p.tab));
    }

    pub fn disable(&self, connection: u64, session: Option<&str>) {
        self.stop(|c, s, _| c == connection && s == session);
    }

    /// The session is over; with `every`, all of its connection.
    pub fn left(&self, connection: u64, session: Option<&str>, every: bool) {
        let gone = |c: u64, s: Option<&str>| c == connection && (every || s == session);
        self.stop(|c, s, _| gone(c, s));
        self.state().listeners.retain(|l| !gone(l.connection, l.session.as_deref()));
    }

    /// `Network.getResponseBody`.
    pub fn body(&self, tab: &str, params: &Json) -> Answer {
        let id = text(params, "requestId")?;
        let s = self.state();
        let Some((_, _, body)) = s.bodies.iter().rev().find(|b| b.0 == tab && b.1 == id) else {
            return failed("No resource with given identifier found");
        };
        Ok(match std::str::from_utf8(body) {
            Ok(text) => json!({ "body": text, "base64Encoded": false }),
            Err(_) => json!({ "body": BASE64.encode(body), "base64Encoded": true }),
        })
    }

    /// A message as it is read, on the thread of its connection. Returns whether that was
    /// all; else the browser has to do something, too.
    pub fn heard(&self, connection: u64, message: &str, out: &mut Outgoing) -> bool {
        const LETS_GO: [&str; 5] =
            ["Fetch.disable", "Target.detachFromTarget", "Target.closeTarget", "Page.close", "Browser.close"];
        if !message.contains("Fetch.") && !LETS_GO.iter().any(|m| message.contains(m)) {
            return false;
        }
        let Ok(message) = serde_json::from_str::<Json>(message) else { return false };
        let (method, params) = (message["method"].as_str().unwrap_or_default(), &message["params"]);
        let session = message["sessionId"].as_str();
        let answer = match method {
            "Fetch.continueRequest" => self.go(connection, session, params, changes),
            "Fetch.fulfillRequest" => self.go(connection, session, params, fulfilled),
            "Fetch.failRequest" => self.go(connection, session, params, |p| {
                Ok(Verdict::Fail(error_text(text(p, "errorReason")?)))
            }),
            _ => {
                // What the browser does about these must not wait for the client.
                match method {
                    "Fetch.disable" | "Page.close" => self.disable(connection, session),
                    "Target.detachFromTarget" => self.disable(connection, params["sessionId"].as_str()),
                    "Target.closeTarget" => self.stop(|_, _, tab| params["targetId"] == tab),
                    "Browser.close" => self.stop(|_, _, _| true),
                    _ => {}
                }
                return false;
            }
        };
        out.answer(session, &message["id"], answer);
        true
    }

    fn go(
        &self,
        connection: u64,
        session: Option<&str>,
        params: &Json,
        verdict: impl FnOnce(&Json) -> Result<Verdict, (i64, String)>,
    ) -> Answer {
        let id = text(params, "requestId")?;
        let mut s = self.state();
        let mine = |p: &Paused| p.connection == connection && p.session.as_deref() == session;
        if !s.paused.get(id).is_some_and(mine) {
            return Err((BAD_PARAMS, "Invalid InterceptionId.".into()));
        }
        let verdict = verdict(params)?; // else it stays paused
        if let Some(p) = s.paused.remove(id) {
            let _ = p.go.send(verdict);
        }
        Ok(json!({}))
    }
}

fn bytes(of: &Json) -> Result<Option<Vec<u8>>, (i64, String)> {
    let bad = |_| (BAD_PARAMS, "not base64".to_string());
    of.as_str().map(|s| BASE64.decode(s)).transpose().map_err(bad)
}

/// `[{ name, value }]`.
fn entries(of: &Json) -> Option<Vec<(String, String)>> {
    let entry = |h: &Json| Some((h["name"].as_str()?.to_ascii_lowercase(), h["value"].as_str()?.to_string()));
    of.as_array().map(|all| all.iter().filter_map(entry).collect())
}

fn changes(params: &Json) -> Result<Verdict, (i64, String)> {
    let url = params["url"].as_str().map(Url::parse).transpose();
    let url = url.ok().filter(|u| u.as_ref().is_none_or(|u| matches!(u.scheme(), "http" | "https")));
    let Some(url) = url else { return Err((BAD_PARAMS, "not an http(s) URL".into())) };
    let mut headers = entries(&params["headers"]);
    if let Some(headers) = &mut headers {
        headers.retain(|(n, _)| n != "content-length"); // that of the body there is
    }
    let method = params["method"].as_str().map(String::from);
    Ok(Verdict::Go(Changes { url, method, headers, body: bytes(&params["postData"])? }))
}

// shortcut: a `set-cookie` of these headers sets none; keep it when a client needs that.
fn fulfilled(params: &Json) -> Result<Verdict, (i64, String)> {
    let status = params["responseCode"].as_u64().and_then(|c| u16::try_from(c).ok());
    let status = status.filter(|c| (200..=599).contains(c));
    let Some(status) = status else { return Err((BAD_PARAMS, "Invalid http status code".into())) };
    let mut headers = entries(&params["responseHeaders"]).unwrap_or_default();
    for pair in bytes(&params["binaryResponseHeaders"])?.unwrap_or_default().split(|b| *b == 0) {
        if let Some((name, value)) = String::from_utf8_lossy(pair).split_once(':') {
            headers.push((name.trim().to_ascii_lowercase(), value.trim().to_string()));
        }
    }
    Ok(Verdict::Answer(NetResponse {
        status,
        status_text: params["responsePhrase"].as_str().unwrap_or_default().into(),
        headers,
        body: bytes(&params["body"])?.unwrap_or_default(),
        url: Url::parse("about:blank").expect("a URL"),
        redirected: false,
    }))
}

/// `BlockedByClient` → `net::ERR_BLOCKED_BY_CLIENT`.
fn error_text(reason: &str) -> String {
    let mut out = String::from("net::ERR");
    for c in reason.chars().filter(char::is_ascii_alphanumeric) {
        if c.is_ascii_uppercase() {
            out.push('_');
        }
        out.push(c.to_ascii_uppercase());
    }
    out
}

/// `urlPattern`: `*` is any text, `?` one character, `\` escapes.
fn glob(pattern: &str, text: &str) -> bool {
    let mut parts = Vec::new(); // `None`: any text; `Some(None)`: any character
    let mut chars = pattern.chars();
    while let Some(c) = chars.next() {
        parts.push(match c {
            '*' => None,
            '?' => Some(None),
            '\\' => Some(Some(chars.next().unwrap_or('\\'))),
            c => Some(Some(c)),
        });
    }
    let text: Vec<char> = text.chars().collect();
    let (mut p, mut t, mut back) = (0, 0, None);
    while t < text.len() {
        match parts.get(p) {
            Some(None) => {
                back = Some((p, t));
                p += 1;
            }
            Some(Some(c)) if c.is_none_or(|c| c == text[t]) => (p, t) = (p + 1, t + 1),
            // The last `*` takes one more.
            _ => match &mut back {
                Some((star, from)) => {
                    *from += 1;
                    (p, t) = (*star + 1, *from);
                }
                None => return false,
            },
        }
    }
    parts[p..].iter().all(Option::is_none)
}

fn object(headers: &[(String, String)]) -> Json {
    let mut out = serde_json::Map::new();
    for (name, value) in headers {
        match out.get_mut(name) {
            Some(Json::String(all)) => {
                all.push('\n');
                all.push_str(value);
            }
            _ => {
                out.insert(name.clone(), value.as_str().into());
            }
        }
    }
    out.into()
}

fn response(url: &Url, status: u16, phrase: &str, headers: &[(String, String)], size: usize) -> Json {
    let mime = headers.iter().find(|(n, _)| n.eq_ignore_ascii_case("content-type"));
    let mime = mime.map_or("", |(_, v)| v.split(';').next().unwrap_or_default().trim());
    json!({
        "url": url.as_str(), "status": status, "statusText": phrase, "headers": object(headers),
        "mimeType": mime, "charset": "", "connectionReused": false, "connectionId": 0,
        "encodedDataLength": size,
        "securityState": if url.scheme() == "https" { "secure" } else { "neutral" },
    })
}

impl Watcher {
    /// (`requestId`, `loaderId`, `Network.ResourceType`)
    fn names(&self, s: &mut State, id: u64, kind: &'static str) -> (String, String, &'static str) {
        let shown = s.documents.get(&self.tab).copied().unwrap_or(1);
        if kind != MAIN {
            return (format!("R{id}"), format!("{}.{shown}", self.tab), kind);
        }
        // The id of the document it will be.
        let own = s.main.entry(id).or_insert_with(|| format!("{}.{}", self.tab, shown + 1));
        (own.clone(), own.clone(), "Document")
    }
}

impl Watch for Watcher {
    fn sent(&self, sent: &Sent) -> Verdict {
        let mut state = self.traffic.state();
        let s = &mut *state;
        let (id, loader, kind) = self.names(s, sent.id, sent.kind);
        let mut url = sent.url.clone();
        url.set_fragment(None);
        let mut headers: Vec<_> = sent.headers.to_vec();
        // E186-M2: the last to be set is the one that is sent.
        let own = s.listeners.iter().filter(|l| l.tab == self.tab).flat_map(|l| l.own.iter().flatten());
        for own in own {
            headers.retain(|(n, _)| !n.eq_ignore_ascii_case(&own.0));
            headers.push(own.clone());
        }
        let sends = (headers != sent.headers).then(|| headers.clone());
        if !headers.iter().any(|(n, _)| n.eq_ignore_ascii_case("user-agent")) {
            headers.push(("User-Agent".into(), starfish::SENT_USER_AGENT.into()));
        }
        let mut request = json!({
            "url": url.as_str(), "method": sent.method, "headers": object(&headers),
            "initialPriority": if kind == "Document" { "VeryHigh" } else { "Medium" },
            "referrerPolicy": "strict-origin-when-cross-origin",
        });
        if let Some(fragment) = sent.url.fragment() {
            request["urlFragment"] = format!("#{fragment}").into();
        }
        if let Some(body) = sent.body {
            request["hasPostData"] = true.into();
            request["postData"] = String::from_utf8_lossy(body).into();
        }
        let time = now();
        let mut event = json!({
            "requestId": id, "loaderId": loader, "documentURL": url.as_str(), "frameId": self.tab,
            "request": request, "timestamp": time, "wallTime": time, "initiator": { "type": "other" },
            "redirectHasExtraInfo": false, "type": kind, "hasUserGesture": false,
        });
        if let Some((from, status, headers)) = sent.redirect {
            event["redirectResponse"] = response(from, *status, "", headers, 0);
        }
        let of_tab = |l: &&mut Listener| l.tab == self.tab;
        for l in s.listeners.iter_mut().filter(of_tab).filter(|l| l.network) {
            l.tell("Network.requestWillBeSent", &event);
        }
        // shortcut: one session decides, the first that wants to; ask the others too when
        // two clients pause the requests of one page.
        let Some(l) = s.listeners.iter_mut().filter(of_tab).find(|l| l.pauses(url.as_str(), kind)) else {
            return Verdict::Go(Changes { headers: sends, ..Changes::default() });
        };
        let (key, (go, wait)) = (format!("interception-{}", random_id()), channel());
        let (connection, session, tab) = (l.connection, l.session.clone(), self.tab.clone());
        s.paused.insert(key.clone(), Paused { connection, session, tab, go });
        l.tell("Fetch.requestPaused", &json!({
            "requestId": key, "request": event["request"], "frameId": self.tab,
            "resourceType": kind, "networkId": id,
        }));
        drop(state);
        match wait.recv().unwrap_or(Verdict::Go(Changes::default())) {
            Verdict::Go(new) => Verdict::Go(Changes { headers: new.headers.or(sends), ..new }),
            other => other,
        }
    }

    fn done(&self, id: u64, kind: &'static str, answer: Result<&NetResponse, &LoadError>) {
        let mut state = self.traffic.state();
        let s = &mut *state;
        let (id, loader, kind) = (self.names(s, id, kind), s.main.remove(&id)).0;
        let time = now();
        let events = match answer {
            Ok(r) => {
                if id == loader {
                    // What it asks for is of it.
                    *s.documents.entry(self.tab.clone()).or_insert(1) += 1;
                }
                let received = json!({
                    "requestId": id, "loaderId": loader, "frameId": self.tab, "timestamp": time,
                    "type": kind, "hasExtraInfo": false,
                    "response": response(&r.url, r.status, &r.status_text, &r.headers, r.body.len()),
                });
                let finished = json!({ "requestId": id, "timestamp": time, "encodedDataLength": r.body.len() });
                if s.listeners.iter().any(|l| l.network && l.tab == self.tab) {
                    s.size += r.body.len();
                    s.bodies.push_back((self.tab.clone(), id, r.body.clone()));
                    while s.size > KEPT {
                        s.size -= s.bodies.pop_front().map_or(0, |b| b.2.len());
                    }
                }
                vec![("Network.responseReceived", received), ("Network.loadingFinished", finished)]
            }
            Err(e) => {
                let why = match e {
                    LoadError::Network(why) if why.starts_with("net::") => why,
                    LoadError::Timeout(_) => "net::ERR_TIMED_OUT",
                    _ => "net::ERR_FAILED",
                };
                let failed = json!({
                    "requestId": id, "timestamp": time, "type": kind, "errorText": why, "canceled": false,
                });
                vec![("Network.loadingFailed", failed)]
            }
        };
        for l in s.listeners.iter_mut().filter(|l| l.network && l.tab == self.tab) {
            for (method, params) in &events {
                l.tell(method, params);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn patterns_and_reasons() {
        let fits = |p, t| glob(p, t);
        assert!(fits("*", "") && fits("*", "http://a/b") && fits("http://*/b?c", "http://a/x/b1c"));
        assert!(fits("*.png", "a.png.png") && !fits("*.png", "a.png?1") && !fits("", "a"));
        assert!(fits("a\\*", "a*") && !fits("a\\*", "ab") && !fits("a?", "a") && fits("a**b*", "ab"));
        assert_eq!(error_text("BlockedByClient"), "net::ERR_BLOCKED_BY_CLIENT");
        assert_eq!(error_text("Failed"), "net::ERR_FAILED");
    }
}
