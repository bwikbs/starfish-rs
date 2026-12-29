//! The browser: its tabs, the clients' sessions with them, the `Browser` and
//! `Target` domains, and the way of a message to the method it names.

use std::collections::HashMap;
use std::hash::{BuildHasher, Hasher};
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use serde_json::{json, Value as Json};
use starfish::{RouterLoader, Settings, WebView};

use crate::page::Tab;
use crate::runtime::Waiting;
use crate::socket::{Incoming, Outgoing};
use crate::traffic::Traffic;

/// What a method answers: a result, or an error's code and message.
pub(crate) type Answer = Result<Json, (i64, String)>;

/// "The request is fine but it did not work."
pub(crate) const FAILED: i64 = -32000;
pub(crate) const BAD_PARAMS: i64 = -32602;
const NO_METHOD: i64 = -32601;
const NO_SESSION: i64 = -32001;

pub(crate) fn failed<T>(why: impl Into<String>) -> Result<T, (i64, String)> {
    Err((FAILED, why.into()))
}

/// A parameter that has to be there.
pub(crate) fn text<'a>(params: &'a Json, name: &str) -> Result<&'a str, (i64, String)> {
    params[name].as_str().ok_or_else(|| (BAD_PARAMS, format!("string parameter '{name}' missing")))
}

pub(crate) fn number(params: &Json, name: &str) -> Result<f64, (i64, String)> {
    params[name].as_f64().ok_or_else(|| (BAD_PARAMS, format!("number parameter '{name}' missing")))
}

/// 32 hex digits. They only have to differ; `RandomState` is seeded by the
/// system, so nobody guesses them either.
pub(crate) fn random_id() -> String {
    let half = || std::collections::hash_map::RandomState::new().build_hasher().finish();
    format!("{:016X}{:016X}", half(), half())
}

/// What a session talks to.
#[derive(Clone, PartialEq)]
pub(crate) enum Peer {
    Browser,
    /// The container of a page that Chrome calls a tab; Puppeteer attaches to
    /// it and asks it for the page. Our tabs hold one page.
    Container(String),
    Page(String),
}

pub(crate) struct Session {
    connection: u64,
    /// `None`: what a connection says without a `sessionId`.
    id: Option<String>,
    pub peer: Peer,
    /// The session that is told when this one ends.
    parent: Option<String>,
    /// The enabled domains.
    pub page: bool,
    pub runtime: bool,
    pub network: bool,
    pub lifecycle: bool,
    /// `Target.setDiscoverTargets` / `setAutoAttach`, with their filters.
    discover: Option<Json>,
    attach: Option<Json>,
}

pub(crate) struct Browser {
    settings: Settings,
    address: SocketAddr,
    id: String,
    pub tabs: Vec<Tab>,
    connections: HashMap<u64, Box<Outgoing>>,
    /// By `sessionId`; the own session of connection 7 is "#7".
    pub sessions: HashMap<String, Session>,
    /// The evaluations that wait for a promise.
    pub waiting: Vec<Waiting>,
    /// `Target.createBrowserContext`: each has its own cookies.
    contexts: HashMap<String, RouterLoader>,
    pub closed: bool,
    pub traffic: Arc<Traffic>, // E184
}

/// Whether a target of type `kind` passes a `TargetFilter`: the first entry
/// that names it, or names nothing, decides.
fn passes(filter: &Json, kind: &str) -> bool {
    let default = json!([{ "type": "browser", "exclude": true }, { "type": "tab", "exclude": true }, {}]);
    let entries = filter.as_array().or(default.as_array()).expect("an array");
    let entry = entries.iter().find(|e| e["type"].as_str().is_none_or(|t| t == kind));
    entry.is_some_and(|e| e["exclude"] != true)
}

impl Browser {
    pub fn new(settings: Settings, address: SocketAddr, id: String, traffic: Arc<Traffic>) -> Browser {
        Browser {
            settings,
            address,
            id,
            tabs: Vec::new(),
            connections: HashMap::new(),
            sessions: HashMap::new(),
            waiting: Vec::new(),
            contexts: HashMap::new(),
            closed: false,
            traffic,
        }
    }

    pub fn idle(&self) -> bool {
        self.connections.is_empty()
    }

    // --- Messages ---

    pub fn receive(&mut self, message: Incoming) {
        match message {
            Incoming::Get(path, answer) => {
                let _ = answer.send(self.document(&path));
            }
            Incoming::Open(id, path, out, answer) => {
                let peer = self.peer_at(&path);
                let _ = answer.send(peer.is_some());
                if let Some(peer) = peer {
                    self.connections.insert(id, out);
                    self.add_session(id, None, peer, None);
                }
            }
            Incoming::Text(id, text) => self.request(id, &text),
            Incoming::Closed(id) => {
                self.connections.remove(&id);
                self.sessions.retain(|_, s| s.connection != id);
                self.traffic.left(id, None, true);
            }
        }
    }

    /// Let time pass on every page.
    pub fn advance(&mut self, time: Duration) {
        for i in 0..self.tabs.len() {
            self.tabs[i].view.advance(time);
        }
        self.report(); // navigations: what waited in an old document is off
        self.settle_waiting();
        self.report();
    }

    /// The discovery documents.
    fn document(&self, path: &str) -> Option<String> {
        let at = |kind: &str, id: &str| format!("ws://{}/devtools/{kind}/{id}", self.address);
        let answer = match path.split('?').next()?.trim_end_matches('/') {
            "/json/version" => {
                let mut about = self.version();
                about["Browser"] = about["product"].take();
                about["Protocol-Version"] = about["protocolVersion"].take();
                about["User-Agent"] = about["userAgent"].take();
                about["webSocketDebuggerUrl"] = at("browser", &self.id).into();
                let about = about.as_object_mut()?;
                about.retain(|_, v| !v.is_null());
                json!(about)
            }
            "/json" | "/json/list" => self
                .tabs
                .iter()
                .map(|t| {
                    json!({
                        "id": t.id, "type": "page", "title": t.title(), "url": t.view.url().as_str(),
                        "description": "", "webSocketDebuggerUrl": at("page", &t.id),
                    })
                })
                .collect(),
            _ => return None,
        };
        Some(answer.to_string())
    }

    fn peer_at(&self, path: &str) -> Option<Peer> {
        if path.strip_prefix("/devtools/browser/") == Some(&self.id) {
            return Some(Peer::Browser);
        }
        let id = path.strip_prefix("/devtools/page/")?;
        self.tab(id).map(|_| Peer::Page(id.into()))
    }

    fn request(&mut self, connection: u64, text: &str) {
        let Ok(message) = serde_json::from_str::<Json>(text) else {
            let error = json!({ "error": { "code": -32700, "message": "the message is not JSON" } });
            return self.write(connection, error);
        };
        let (id, method) = (message["id"].clone(), message["method"].as_str().unwrap_or_default());
        let session = message["sessionId"].as_str().map(String::from);
        let key = session.clone().unwrap_or_else(|| format!("#{connection}"));
        let known = self.sessions.get(&key).is_some_and(|s| s.connection == connection);
        let answer = if !known {
            Err((NO_SESSION, "Session with given id not found.".into()))
        } else {
            match self.call(&key, &id, method, &message["params"]) {
                Some(answer) => answer,
                None => return, // it answers later
            }
        };
        self.answer(connection, session.as_deref(), &id, answer);
        // What the method did to the pages, after its answer.
        self.report();
    }

    pub fn answer(&mut self, connection: u64, session: Option<&str>, id: &Json, answer: Answer) {
        if let Some(out) = self.connections.get_mut(&connection) {
            out.answer(session, id, answer);
        }
    }

    /// Answer a method that could not answer at once.
    pub fn answer_later(&mut self, key: &str, id: &Json, answer: Answer) {
        if let Some((connection, session)) = self.sessions.get(key).map(|s| (s.connection, s.id.clone())) {
            self.answer(connection, session.as_deref(), id, answer);
        }
    }

    fn write(&mut self, connection: u64, message: Json) {
        if let Some(out) = self.connections.get_mut(&connection) {
            out.send(message.to_string());
        }
    }

    /// Send an event to the session `key`.
    pub fn send(&mut self, key: &str, method: &str, params: Json) {
        let Some(session) = self.sessions.get(key) else {
            return;
        };
        let mut event = json!({ "method": method, "params": params });
        if let Some(id) = &session.id {
            event["sessionId"] = id.as_str().into();
        }
        self.write(session.connection, event);
    }

    /// The sessions that pass `wanted`.
    pub fn sessions_where(&self, wanted: impl Fn(&Session) -> bool) -> Vec<String> {
        let mut keys: Vec<_> =
            self.sessions.iter().filter(|(_, s)| wanted(s)).map(|(k, _)| k.clone()).collect();
        keys.sort(); // the same order every time
        keys
    }

    /// Run a method; `None`: the answer comes later.
    fn call(&mut self, key: &str, id: &Json, method: &str, params: &Json) -> Option<Answer> {
        let peer = self.sessions[key].peer.clone();
        let (domain, _) = method.split_once('.').unwrap_or_default();
        if domain == "Target" {
            return Some(self.target_method(key, &peer, method, params));
        }
        match method {
            "Browser.getVersion" => return Some(Ok(self.version())),
            "Browser.close" => {
                self.closed = true;
                return Some(Ok(json!({})));
            }
            // E105-M3b: there are no downloads.
            "Browser.setDownloadBehavior" => return Some(Ok(json!({}))),
            _ => {}
        }
        // E186-M1
        let tab = if let Peer::Page(id) = &peer { self.tab(id) } else { None };
        if domain == "Storage" || domain == "Network" && tab.is_some() {
            let own = tab.and_then(|t| self.tabs[t].context.as_deref());
            let Some(loader) = self.loader(params["browserContextId"].as_str().or(own)) else {
                return Some(failed("Failed to find browser context"));
            };
            let page = tab.map(|t| self.tabs[t].view.url());
            if let Some(answer) = crate::cookies::method(loader, page, method, params) {
                return Some(answer);
            }
        }
        let unknown = || Some(Err((NO_METHOD, format!("'{method}' wasn't found"))));
        let Peer::Page(target) = peer else {
            // The debugger never holds a target back.
            let runs = method == "Runtime.runIfWaitingForDebugger";
            return if runs { Some(Ok(json!({}))) } else { unknown() };
        };
        let tab = self.tab(&target)?;
        let answer = match domain {
            "Runtime" => self.runtime_method(key, tab, id, method, params),
            "DOM" | "Accessibility" => self.tabs[tab].dom_method(method, params).map(Some),
            _ => self.page_method(key, tab, method, params).map(Some),
        };
        answer.unwrap_or_else(unknown)
    }

    /// That of a browser context, or of what is in none.
    fn loader(&self, context: Option<&str>) -> Option<&RouterLoader> {
        match context {
            None | Some(DEFAULT_CONTEXT) => Some(&self.settings.loader),
            Some(id) => self.contexts.get(id),
        }
    }

    pub fn tab(&self, target: &str) -> Option<usize> {
        self.tabs.iter().position(|t| t.id == target)
    }

    fn version(&self) -> Json {
        json!({
            "protocolVersion": "1.3",
            "product": concat!("starfish-rs/", env!("CARGO_PKG_VERSION")),
            "revision": "",
            "userAgent": starfish::USER_AGENT,
            "jsVersion": "",
        })
    }

    // --- Targets ---

    pub fn open_tab(&mut self, url: &str, context: Option<String>) -> String {
        let loader = context.as_ref().and_then(|c| self.contexts.get(c));
        let loader = loader.unwrap_or(&self.settings.loader).clone();
        let id = random_id();
        let loader = loader.watched(self.traffic.watcher(&id)); // E184
        let view = WebView::new(Settings { loader, ..self.settings.clone() });
        let tab = Tab::new(id.clone(), view, context);
        self.tabs.push(tab);
        for kind in ["tab", "page"] {
            self.discovered("Target.targetCreated", self.tabs.len() - 1, kind);
        }
        for key in self.sessions_where(|s| s.peer == Peer::Browser && s.attach.is_some()) {
            self.attach_to_tab(&key, self.tabs.len() - 1);
        }
        if url != "about:blank" {
            let _ = self.navigate(self.tabs.len() - 1, url);
        }
        id
    }

    fn close_tab(&mut self, tab: usize) {
        let gone = self.tabs.remove(tab);
        self.traffic.closed(&gone.id);
        let of = |s: &Session| match &s.peer {
            Peer::Page(id) => *id == gone.id,
            Peer::Container(id) => *id == container(&gone.id),
            Peer::Browser => false,
        };
        for key in self.sessions_where(of) {
            self.detach(&key);
        }
        for target in [gone.id.clone(), container(&gone.id)] {
            for key in self.sessions_where(|s| s.discover.is_some()) {
                self.send(&key, "Target.targetDestroyed", json!({ "targetId": target }));
            }
        }
    }

    fn info(&self, tab: usize, kind: &str) -> Json {
        let t = &self.tabs[tab];
        let id = if kind == "tab" { container(&t.id) } else { t.id.clone() };
        let mine = |p: &Peer| matches!(p, Peer::Page(i) | Peer::Container(i) if *i == id);
        let mut info = json!({
            "targetId": id, "type": kind, "title": t.title(), "url": t.view.url().as_str(),
            "attached": self.sessions.values().any(|s| mine(&s.peer)), "canAccessOpener": false,
        });
        info["browserContextId"] = t.context.as_deref().unwrap_or(DEFAULT_CONTEXT).into();
        info
    }

    /// Tell the sessions that discover targets about one.
    fn discovered(&mut self, event: &str, tab: usize, kind: &str) {
        let info = self.info(tab, kind);
        let wants = |s: &Session| s.discover.as_ref().is_some_and(|f| passes(f, kind));
        for key in self.sessions_where(wants) {
            self.send(&key, event, json!({ "targetInfo": info }));
        }
    }

    pub fn target_changed(&mut self, tab: usize) {
        for kind in ["tab", "page"] {
            self.discovered("Target.targetInfoChanged", tab, kind);
        }
    }

    fn add_session(&mut self, connection: u64, id: Option<String>, peer: Peer, parent: Option<String>) -> String {
        let key = id.clone().unwrap_or_else(|| format!("#{connection}"));
        let session = Session {
            connection,
            id,
            peer,
            parent,
            page: false,
            runtime: false,
            network: false,
            lifecycle: false,
            discover: None,
            attach: None,
        };
        self.sessions.insert(key.clone(), session);
        key
    }

    /// Start a session with a target and tell `parent`.
    fn attach(&mut self, parent: &str, tab: usize, kind: &str) -> String {
        let id = self.tabs[tab].id.clone();
        let peer = if kind == "tab" { Peer::Container(container(&id)) } else { Peer::Page(id) };
        let connection = self.sessions[parent].connection;
        let session = self.add_session(connection, Some(random_id()), peer, Some(parent.into()));
        let event = json!({
            "sessionId": session, "targetInfo": self.info(tab, kind), "waitingForDebugger": false,
        });
        self.send(parent, "Target.attachedToTarget", event);
        session
    }

    /// `setAutoAttach` of the browser: attach to a tab's container, to its
    /// page, or to neither, as the filter wants, unless it is already.
    fn attach_to_tab(&mut self, key: &str, tab: usize) {
        let Some(filter) = self.sessions[key].attach.clone() else {
            return;
        };
        let id = self.tabs[tab].id.clone();
        for (kind, peer) in [("tab", Peer::Container(container(&id))), ("page", Peer::Page(id))] {
            let there = |s: &Session| s.parent.as_deref() == Some(key) && s.peer == peer;
            if passes(&filter, kind) && !self.sessions.values().any(there) {
                self.attach(key, tab, kind);
            }
        }
    }

    fn detach(&mut self, key: &str) {
        let Some(session) = self.sessions.remove(key) else {
            return;
        };
        self.waiting.retain(|w| w.session != key);
        self.traffic.left(session.connection, session.id.as_deref(), false);
        if let Some(tab) = self.tabs.iter_mut().find(|t| session.peer == Peer::Page(t.id.clone())) {
            tab.set_agent(&Json::Null); // E186-M2
        }
        if let (Some(id), Some(parent)) = (session.id, session.parent) {
            let (Peer::Page(target) | Peer::Container(target)) = session.peer else {
                return;
            };
            let event = json!({ "sessionId": id, "targetId": target });
            self.send(&parent, "Target.detachedFromTarget", event);
        }
    }

    /// The tab a `targetId` parameter names, and whether as "tab" or "page".
    fn named(&self, params: &Json) -> Result<(usize, &'static str), (i64, String)> {
        let id = text(params, "targetId")?;
        let found = self.tabs.iter().position(|t| t.id == id).map(|i| (i, "page"));
        let found = found.or_else(|| {
            self.tabs.iter().position(|t| container(&t.id) == id).map(|i| (i, "tab"))
        });
        found.map_or_else(|| failed("No target with given id found"), Ok)
    }

    fn target_method(&mut self, key: &str, peer: &Peer, method: &str, params: &Json) -> Answer {
        let on = |name: &str| (params[name] == true).then(|| params["filter"].clone());
        match method {
            "Target.setDiscoverTargets" => {
                let filter = on("discover");
                self.session(key).discover = filter;
                for tab in 0..self.tabs.len() {
                    for kind in ["tab", "page"] {
                        let wants = self.sessions[key].discover.as_ref();
                        if wants.is_some_and(|f| passes(f, kind)) {
                            let event = json!({ "targetInfo": self.info(tab, kind) });
                            self.send(key, "Target.targetCreated", event);
                        }
                    }
                }
            }
            "Target.setAutoAttach" => {
                let filter = on("autoAttach");
                self.session(key).attach = filter;
                match peer {
                    Peer::Browser => {
                        for tab in 0..self.tabs.len() {
                            self.attach_to_tab(key, tab);
                        }
                    }
                    Peer::Container(id) => {
                        let tab = self.tabs.iter().position(|t| container(&t.id) == *id);
                        let there = self.sessions.values().any(|s| s.parent.as_deref() == Some(key));
                        if let Some(tab) = tab.filter(|_| !there && params["autoAttach"] == true) {
                            self.attach(key, tab, "page");
                        }
                    }
                    Peer::Page(_) => {} // frames and workers are not targets here
                }
            }
            "Target.createTarget" => {
                let context = params["browserContextId"].as_str().map(String::from);
                let context = context.filter(|c| c != DEFAULT_CONTEXT);
                if context.as_ref().is_some_and(|c| !self.contexts.contains_key(c)) {
                    return failed("Failed to find browser context");
                }
                let id = self.open_tab(text(params, "url")?, context);
                return Ok(json!({ "targetId": id }));
            }
            "Target.closeTarget" => {
                let (tab, _) = self.named(params)?;
                self.close_tab(tab);
                return Ok(json!({ "success": true }));
            }
            "Target.activateTarget" => {
                self.named(params)?; // every tab is as active as the next
            }
            "Target.attachToTarget" => {
                if params["flatten"] != true {
                    return failed("only flat sessions: set 'flatten'");
                }
                let (tab, kind) = self.named(params)?;
                return Ok(json!({ "sessionId": self.attach(key, tab, kind) }));
            }
            "Target.attachToBrowserTarget" => {
                let connection = self.sessions[key].connection;
                let parent = Some(key.to_string());
                let id = self.add_session(connection, Some(random_id()), Peer::Browser, parent);
                return Ok(json!({ "sessionId": id }));
            }
            "Target.detachFromTarget" => {
                let session = text(params, "sessionId")?;
                if self.sessions.get(session).is_none_or(|s| s.parent.is_none()) {
                    return failed("No session with given id");
                }
                self.detach(session);
            }
            "Target.getTargets" => {
                let filter = &params["filter"];
                let mut infos = Vec::new();
                for tab in 0..self.tabs.len() {
                    let kinds = ["tab", "page"].into_iter().filter(|k| passes(filter, k));
                    infos.extend(kinds.map(|kind| self.info(tab, kind)));
                }
                return Ok(json!({ "targetInfos": infos }));
            }
            "Target.getTargetInfo" => {
                let (tab, kind) = match peer {
                    Peer::Page(id) if params["targetId"].is_null() => (self.tab(id), "page"),
                    Peer::Browser if params["targetId"].is_null() => {
                        let info = json!({
                            "targetId": self.id, "type": "browser", "title": "", "url": "",
                            "attached": true, "canAccessOpener": false,
                        });
                        return Ok(json!({ "targetInfo": info }));
                    }
                    _ => self.named(params).map(|(tab, kind)| (Some(tab), kind))?,
                };
                let tab = tab.ok_or((FAILED, "the target is gone".to_string()))?;
                return Ok(json!({ "targetInfo": self.info(tab, kind) }));
            }
            "Target.createBrowserContext" => {
                let id = random_id();
                self.contexts.insert(id.clone(), RouterLoader::new());
                return Ok(json!({ "browserContextId": id }));
            }
            "Target.getBrowserContexts" => {
                let ids: Vec<_> = self.contexts.keys().collect();
                return Ok(json!({ "browserContextIds": ids }));
            }
            "Target.disposeBrowserContext" => {
                let id = text(params, "browserContextId")?;
                if self.contexts.remove(id).is_none() {
                    return failed("Failed to find browser context");
                }
                while let Some(i) = self.tabs.iter().position(|t| t.context.as_deref() == Some(id)) {
                    self.close_tab(i);
                }
            }
            _ => return Err((NO_METHOD, format!("'{method}' wasn't found"))),
        }
        Ok(json!({}))
    }

    pub fn session(&mut self, key: &str) -> &mut Session {
        self.sessions.get_mut(key).expect("checked by `request`")
    }

    /// E184: the session's connection, its id and a way to it from other threads.
    pub fn line(&self, key: &str) -> Option<(u64, Option<&str>, Outgoing)> {
        let s = self.sessions.get(key)?;
        Some((s.connection, s.id.as_deref(), self.connections.get(&s.connection)?.another()))
    }

    pub fn close_page(&mut self, tab: usize) {
        self.close_tab(tab);
    }
}

const DEFAULT_CONTEXT: &str = "DEFAULT";

/// The id of a page's container.
fn container(page: &str) -> String {
    format!("{page}-TAB")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_first_filter_entry_that_fits_decides() {
        assert!(passes(&Json::Null, "page") && !passes(&Json::Null, "tab"));
        let puppeteer = json!([{ "type": "page", "exclude": true }, {}]);
        assert!(!passes(&puppeteer, "page") && passes(&puppeteer, "tab"));
        assert!(!passes(&json!([{ "type": "page" }]), "tab") && !passes(&json!([]), "page"));
    }
}
