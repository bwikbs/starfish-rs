//! A tab, what happens in it as events, and the `Page`, `Input`, `Emulation` and
//! `Network` domains.

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use base64::{engine::general_purpose::STANDARD as BASE64, Engine};
use serde_json::{json, Value as Json};
use starfish::{ColorScheme, ConsoleLevel, Event, Key, Pixmap, Setup, TouchPhase, WebView};

use crate::browser::{BAD_PARAMS, failed, number, text, Answer, Browser, Peer, Session};

pub(crate) struct Tab {
    pub id: String,
    pub view: WebView,
    pub context: Option<String>,
    /// How many documents `report` has told about; part of their loader ids
    /// and of their execution contexts' ids.
    pub document: u64,
    /// The names of the isolated worlds clients made.
    // shortcut: a world is another name for the page's own context, so a page
    // can see and break what a client puts in one; give it a realm of its own
    // when a page does.
    pub worlds: Vec<String>,
    /// E177-M5: the fingers on the screen: id, x, y.
    pub fingers: Vec<(u32, f32, f32)>,
    /// `Page.addScriptToEvaluateOnNewDocument`: (identifier, source).
    preludes: Vec<(String, String)>,
    /// `Runtime.addBinding`: (name, world).
    pub bindings: Vec<(String, Option<String>)>,
    /// E186-M2: `setUserAgentOverride`.
    agent: Json,
    /// What happened and no client was told yet.
    pending: Vec<Event>,
}

impl Tab {
    pub fn new(id: String, view: WebView, context: Option<String>) -> Tab {
        let (worlds, preludes, bindings, pending) = Default::default();
        let (agent, fingers) = (Json::Null, Vec::new());
        Tab { id, view, context, document: 1, worlds, preludes, bindings, agent, pending, fingers }
    }

    pub fn title(&self) -> &str {
        self.view.title().unwrap_or_default()
    }

    fn loader(&self, document: u64) -> String {
        format!("{}.{document}", self.id)
    }

    /// The execution context of the page (`None`) or of a world in it.
    pub fn context_id(&self, world: Option<&str>) -> u64 {
        let world = world.and_then(|w| self.worlds.iter().position(|x| x == w));
        self.document * 1000 + world.map_or(0, |w| w as u64 + 1)
    }

    fn frame(&self) -> Json {
        let mut url = self.view.url().clone();
        let fragment = url.fragment().map(|f| format!("#{f}"));
        url.set_fragment(None);
        let mut frame = json!({
            "id": self.id, "loaderId": self.loader(self.document), "url": url.as_str(),
            "domainAndRegistry": "", "securityOrigin": url.origin().ascii_serialization(),
            "mimeType": "text/html", "secureContextType": "Secure",
            "crossOriginIsolatedContextType": "NotIsolated", "gatedAPIFeatures": [],
        });
        if let Some(fragment) = fragment {
            frame["urlFragment"] = fragment.into();
        }
        frame
    }

    /// What the scripts of the next documents find in place.
    pub fn update_setup(&mut self) {
        let bindings = self.bindings.iter().map(|(name, _)| name.clone()).collect();
        let preludes = self.preludes.iter().map(|(_, source)| source.clone()).collect();
        let own = |name: &str| self.agent[name].as_str().filter(|s| !s.is_empty());
        let languages = own("acceptLanguage").unwrap_or_default().split(',');
        let languages = languages.map(|l| l.split(';').next().unwrap_or_default().trim().to_string());
        let (user_agent, platform) = (own("userAgent").map(String::from), own("platform").map(String::from));
        let languages = languages.filter(|l| !l.is_empty()).collect();
        self.view.set_setup(Setup { bindings, preludes, user_agent, platform, languages });
    }

    /// E186-M2: the parameters of `setUserAgentOverride`, or null.
    pub fn set_agent(&mut self, params: &Json) {
        self.agent = params.clone();
        self.update_setup();
    }

    /// The whole page or a part of it (in page coordinates), or the view.
    fn screenshot(&self, params: &Json) -> Answer {
        let format = params["format"].as_str().unwrap_or("png");
        if format != "png" {
            return failed(format!("screenshots are png, not {format}"));
        }
        let clip = &params["clip"];
        let whole = params["captureBeyondViewport"] == true;
        let shot = if clip.is_object() {
            if clip["scale"].as_f64().is_some_and(|s| s != 1.0) {
                return failed("a clip is not scaled");
            }
            let at = |name| number(clip, name).map(f64::round);
            let (x, y, w, h) = (at("x")?, at("y")?, at("width")?, at("height")?);
            let shot = crop(&self.view.screenshot_page(), x as i64, y as i64, w as u32, h as u32);
            shot.map_or_else(|| failed("an empty or too large clip"), Ok)?
        } else if whole {
            self.view.screenshot_page()
        } else {
            self.view.screenshot()
        };
        match shot.encode_png() {
            Ok(png) => Ok(json!({ "data": BASE64.encode(png) })),
            Err(e) => failed(e.to_string()),
        }
    }
}

/// `w`×`h` pixels from (`x`, `y`) on, white where `page` ends.
fn crop(page: &Pixmap, x: i64, y: i64, w: u32, h: u32) -> Option<Pixmap> {
    let mut out = Pixmap::new(w, h).filter(|_| u64::from(w) * u64::from(h) <= 1 << 28)?;
    out.data_mut().fill(255);
    for row in 0..h {
        for column in 0..w {
            let (px, py) = (u32::try_from(x + i64::from(column)), u32::try_from(y + i64::from(row)));
            let from = px.ok().zip(py.ok()).and_then(|(x, y)| page.pixel(x, y));
            if let Some(color) = from {
                out.pixels_mut()[(row * w + column) as usize] = color;
            }
        }
    }
    Some(out)
}

pub(crate) fn now() -> f64 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or(Duration::ZERO).as_secs_f64()
}

const IDLE: [&str; 2] = ["networkAlmostIdle", "networkIdle"];

/// The `key` of `Input.dispatchKeyEvent` the engine handles as a key; the rest
/// only type their `text`.
fn key(name: &str) -> Option<Key> {
    Some(match name {
        "Tab" => Key::Tab,
        "Enter" => Key::Enter,
        "Backspace" => Key::Backspace,
        "Delete" => Key::Delete,
        " " => Key::Space,
        "ArrowLeft" => Key::Left,
        "ArrowRight" => Key::Right,
        "ArrowUp" => Key::Up,
        "ArrowDown" => Key::Down,
        "PageUp" => Key::PageUp,
        "PageDown" => Key::PageDown,
        "Home" => Key::Home,
        "End" => Key::End,
        "F5" => Key::F5,
        "Escape" => Key::Escape,
        "a" | "A" => Key::A,
        "c" | "C" => Key::C,
        "x" | "X" => Key::X,
        "v" | "V" => Key::V,
        _ => return None,
    })
}

impl Browser {
    /// Tell the clients what happened in the tabs.
    pub fn report(&mut self) {
        for tab in 0..self.tabs.len() {
            let t = &mut self.tabs[tab];
            let mut events = std::mem::take(&mut t.pending);
            events.extend(t.view.take_events());
            let mut loading = false;
            for event in events {
                if matches!(event, Event::Loaded(_)) && std::mem::replace(&mut loading, true) {
                    self.loaded(tab);
                }
                self.happened(tab, event);
            }
            if loading {
                self.loaded(tab);
            }
        }
    }

    fn on(&self, tab: usize, enabled: impl Fn(&Session) -> bool) -> Vec<String> {
        let peer = Peer::Page(self.tabs[tab].id.clone());
        self.sessions_where(|s| s.peer == peer && enabled(s))
    }

    fn emit(&mut self, tab: usize, enabled: impl Fn(&Session) -> bool, event: &str, params: Json) {
        for key in self.on(tab, enabled) {
            self.send(&key, event, params.clone());
        }
    }

    fn lifecycle(&mut self, tab: usize, name: &str) {
        let t = &self.tabs[tab];
        let params = json!({
            "frameId": t.id, "loaderId": t.loader(t.document), "name": name, "timestamp": now(),
        });
        self.emit(tab, |s| s.lifecycle, "Page.lifecycleEvent", params);
    }

    fn happened(&mut self, tab: usize, event: Event) {
        let t = &mut self.tabs[tab];
        let id = t.id.clone();
        let runtime = |s: &Session| s.runtime;
        match event {
            Event::Loaded(url) => {
                t.document += 1;
                self.traffic.shows(&id, t.document);
                self.forget_waiting(tab);
                self.committed(tab, url.as_str());
                self.target_changed(tab);
            }
            Event::Written => self.loaded(tab),
            Event::UrlChanged(url) => {
                let params = json!({
                    "frameId": id, "url": url.as_str(), "navigationType": "other",
                });
                self.emit(tab, |s| s.page, "Page.navigatedWithinDocument", params);
                self.target_changed(tab);
            }
            Event::Title(_) => self.target_changed(tab),
            Event::Console(level, line) => {
                let kind = match level {
                    ConsoleLevel::Log => "log",
                    ConsoleLevel::Info => "info",
                    ConsoleLevel::Warn => "warning",
                    ConsoleLevel::Error => "error",
                    ConsoleLevel::Debug => "debug",
                };
                // shortcut: the line as one string instead of the values; keep
                // them in `starfish_js::ConsoleMessage` when a client wants them.
                let params = json!({
                    "type": kind, "args": [{ "type": "string", "value": line }],
                    "executionContextId": t.context_id(None), "timestamp": now() * 1000.0,
                });
                self.emit(tab, runtime, "Runtime.consoleAPICalled", params);
            }
            Event::ScriptError(message) => {
                let params = json!({
                    "timestamp": now() * 1000.0,
                    "exceptionDetails": {
                        "exceptionId": 0, "text": "Uncaught", "lineNumber": 0, "columnNumber": 0,
                        "executionContextId": t.context_id(None),
                        "exception": {
                            "type": "object", "subtype": "error", "className": "Error",
                            "description": message,
                        },
                    },
                });
                self.emit(tab, runtime, "Runtime.exceptionThrown", params);
            }
            Event::Message(name, payload) => {
                let world = t.bindings.iter().find(|(n, _)| *n == name).and_then(|(_, w)| w.clone());
                let params = json!({
                    "name": name, "payload": payload,
                    "executionContextId": t.context_id(world.as_deref()),
                });
                self.emit(tab, runtime, "Runtime.bindingCalled", params);
            }
            // A navigation of the client's own has the reason in its answer.
            _ => {}
        }
    }

    /// The events of a new document, up to its scripts.
    fn committed(&mut self, tab: usize, url: &str) {
        let t = &self.tabs[tab];
        let (id, loader, time) = (t.id.clone(), t.loader(t.document), now());
        // E184: what comes over HTTP was told as it came.
        if !url.starts_with("about:") && !url.starts_with("http") {
            let headers: serde_json::Map<_, _> =
                t.view.headers().iter().map(|(n, v)| (n.clone(), v.as_str().into())).collect();
            let network = |s: &Session| s.network;
            let sent = json!({
                "requestId": loader, "loaderId": loader, "documentURL": url, "frameId": id,
                "request": {
                    "url": url, "method": "GET", "headers": {},
                    "initialPriority": "VeryHigh", "referrerPolicy": "strict-origin-when-cross-origin",
                },
                "timestamp": time, "wallTime": time, "initiator": { "type": "other" },
                "redirectHasExtraInfo": false, "type": "Document", "hasUserGesture": false,
            });
            self.emit(tab, network, "Network.requestWillBeSent", sent);
            let received = json!({
                "requestId": loader, "loaderId": loader, "frameId": id, "timestamp": time,
                "type": "Document", "hasExtraInfo": false,
                "response": {
                    "url": url, "status": 200, "statusText": "OK", "headers": headers,
                    "mimeType": "text/html", "charset": "", "connectionReused": false,
                    "connectionId": 0, "encodedDataLength": 0,
                    "securityState": if url.starts_with("https:") { "secure" } else { "neutral" },
                },
            });
            self.emit(tab, network, "Network.responseReceived", received);
            let finished = json!({ "requestId": loader, "timestamp": time, "encodedDataLength": 0 });
            self.emit(tab, network, "Network.loadingFinished", finished);
        }
        self.emit(tab, |s| s.page, "Page.frameStartedLoading", json!({ "frameId": id }));
        self.lifecycle(tab, "init");
        self.emit(tab, |s| s.runtime, "Runtime.executionContextsCleared", json!({}));
        let navigated = json!({ "frame": self.tabs[tab].frame(), "type": "Navigation" });
        self.emit(tab, |s| s.page, "Page.frameNavigated", navigated);
        for key in self.on(tab, |s| s.runtime) {
            self.tell_contexts(&key, tab);
        }
        self.lifecycle(tab, "commit");
    }

    /// … and the ones after them: loading a document ends with its `load`.
    fn loaded(&mut self, tab: usize) {
        let id = self.tabs[tab].id.clone();
        for (name, event) in
            [("DOMContentLoaded", "Page.domContentEventFired"), ("load", "Page.loadEventFired")]
        {
            self.emit(tab, |s| s.page, event, json!({ "timestamp": now() }));
            self.lifecycle(tab, name);
        }
        self.emit(tab, |s| s.page, "Page.frameStoppedLoading", json!({ "frameId": id }));
        for name in IDLE {
            self.lifecycle(tab, name);
        }
    }

    pub fn navigate(&mut self, tab: usize, url: &str) -> Answer {
        let t = &mut self.tabs[tab];
        let result = t.view.load_url(url);
        t.pending.extend(t.view.take_events());
        let mut answer = json!({ "frameId": t.id });
        match result {
            Ok(()) => {
                let new = t.pending.iter().filter(|e| matches!(e, Event::Loaded(_))).count() as u64;
                if new > 0 {
                    answer["loaderId"] = t.loader(t.document + new).into();
                }
            }
            Err(e) => answer["errorText"] = format!("net::ERR_FAILED ({e})").into(),
        }
        Ok(answer)
    }

    /// E186-M2: the requests of the session's tab have these headers: those of
    /// `setUserAgentOverride` (`agent`), or the others.
    fn send_own(&self, key: &str, tab: usize, agent: bool, headers: Vec<(String, String)>) -> Answer {
        let ok = |n: &str| !n.is_empty() && n.bytes().all(|b| b.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&b));
        // (A value is a byte string.)
        let fits = |v: &str| v.chars().all(|c| c == '\t' || !c.is_control() && c <= '\u{FF}');
        if let Some((name, _)) = headers.iter().find(|(n, v)| !ok(n) || !fits(v)) {
            return Err((BAD_PARAMS, format!("Invalid header: {name}")));
        }
        if let Some((connection, session, out)) = self.line(key) {
            self.traffic.own_headers(connection, session, &self.tabs[tab].id, out, agent, headers);
        }
        Ok(json!({}))
    }

    /// Every domain of a page but `Runtime` and `DOM`; `None`: no such method.
    pub fn page_method(
        &mut self,
        key: &str,
        tab: usize,
        method: &str,
        params: &Json,
    ) -> Option<Answer> {
        let answer = match method {
            "Page.enable" => {
                self.session(key).page = true;
                Ok(json!({}))
            }
            "Page.disable" => {
                self.session(key).page = false;
                Ok(json!({}))
            }
            "Network.enable" | "Network.disable" => {
                let on = method == "Network.enable";
                self.session(key).network = on;
                if let Some((connection, session, out)) = self.line(key) {
                    self.traffic.network(connection, session, &self.tabs[tab].id, out, on);
                }
                Ok(json!({}))
            }
            // E186-M2
            "Network.setExtraHTTPHeaders" => {
                let given = params["headers"].as_object().into_iter().flatten();
                let headers = given.map(|(n, v)| (n.to_ascii_lowercase(), v.as_str().unwrap_or_default().to_string()));
                self.send_own(key, tab, false, headers.collect())
            }
            "Network.setUserAgentOverride" | "Emulation.setUserAgentOverride" => {
                if let Err(e) = text(params, "userAgent") {
                    return Some(Err(e));
                }
                let header = |name: &str, field: &str| {
                    let value = params[field].as_str().filter(|v| !v.is_empty())?;
                    Some((name.to_string(), value.to_string()))
                };
                let headers = [header("user-agent", "userAgent"), header("accept-language", "acceptLanguage")];
                let answer = self.send_own(key, tab, true, headers.into_iter().flatten().collect());
                if answer.is_ok() {
                    self.tabs[tab].set_agent(params);
                }
                answer
            }
            "Network.getResponseBody" => self.traffic.body(&self.tabs[tab].id, params),
            "Fetch.enable" => match self.line(key) {
                Some((connection, session, out)) => {
                    self.traffic.pause(connection, session, &self.tabs[tab].id, out, params)
                }
                None => failed("the client is gone"),
            },
            "Fetch.disable" => {
                if let Some((connection, session, _)) = self.line(key) {
                    self.traffic.disable(connection, session);
                }
                Ok(json!({}))
            }
            // There is nothing to report, ever.
            "Audits.enable" | "Performance.enable" | "Log.enable" | "Security.enable" | "Inspector.enable"
            | "Page.bringToFront" => Ok(json!({})),
            // Nothing is cached beyond a document, and there are no service workers.
            "Network.setCacheDisabled" | "Network.setBypassServiceWorker" => Ok(json!({})),
            "Page.setLifecycleEventsEnabled" => {
                let enabled = params["enabled"] == true;
                self.session(key).lifecycle = enabled;
                if enabled {
                    let t = &self.tabs[tab];
                    let (frame, loader) = (t.id.clone(), t.loader(t.document));
                    for name in ["commit", "DOMContentLoaded", "load"].into_iter().chain(IDLE) {
                        let params = json!({
                            "frameId": frame, "loaderId": loader, "name": name, "timestamp": now(),
                        });
                        self.send(key, "Page.lifecycleEvent", params);
                    }
                }
                Ok(json!({}))
            }
            "Page.navigate" => match text(params, "url") {
                Ok(url) => self.navigate(tab, url),
                Err(e) => Err(e),
            },
            "Page.close" => {
                self.close_page(tab);
                Ok(json!({}))
            }
            "Page.createIsolatedWorld" => self.create_world(key, tab, params),
            _ => return self.tabs[tab].method(method, params),
        };
        Some(answer)
    }

    fn create_world(&mut self, key: &str, tab: usize, params: &Json) -> Answer {
        let name = params["worldName"].as_str().unwrap_or_default().to_string();
        let t = &mut self.tabs[tab];
        if params["frameId"] != t.id.as_str() {
            return failed("No frame for given id found");
        }
        if !t.worlds.contains(&name) {
            t.worlds.push(name.clone());
            if self.sessions[key].runtime {
                self.tell_context(key, tab, Some(&name));
            }
        }
        Ok(json!({ "executionContextId": self.tabs[tab].context_id(Some(&name)) }))
    }
}

impl Tab {
    /// The methods that concern nobody but the page.
    fn method(&mut self, method: &str, params: &Json) -> Option<Answer> {
        let result = match method {
            "Page.getFrameTree" => Ok(json!({ "frameTree": { "frame": self.frame() } })),
            "Page.reload" => self.reload(),
            "Page.getNavigationHistory" => {
                let (urls, at) = self.view.history();
                let title = self.title();
                let entry = |(i, url): (usize, &&starfish::Url)| {
                    json!({
                        "id": i, "url": url.as_str(), "userTypedURL": url.as_str(),
                        "title": if i == at { title } else { "" }, "transitionType": "typed",
                    })
                };
                let entries: Vec<_> = urls.iter().enumerate().map(entry).collect();
                Ok(json!({ "currentIndex": at, "entries": entries }))
            }
            "Page.navigateToHistoryEntry" => self.go_to(params),
            "Page.addScriptToEvaluateOnNewDocument" => self.add_prelude(params),
            "Page.removeScriptToEvaluateOnNewDocument" => {
                self.preludes.retain(|(id, _)| params["identifier"] != id.as_str());
                self.update_setup();
                Ok(json!({}))
            }
            "Page.getLayoutMetrics" => Ok(self.metrics()),
            "Page.captureScreenshot" => self.screenshot(params),
            "Input.dispatchMouseEvent" | "Input.dispatchKeyEvent" | "Input.insertText" | "Input.dispatchTouchEvent" => {
                // First what scripts asked for since the last frame: the focus.
                self.view.advance(Duration::ZERO);
                match method {
                    "Input.dispatchMouseEvent" => self.mouse(params),
                    "Input.dispatchKeyEvent" => self.key(params),
                    "Input.dispatchTouchEvent" => self.touch(params), // E177-M5
                    _ => text(params, "text").map(|text| {
                        self.view.type_text(text);
                        json!({})
                    }),
                }
            }
            "Emulation.setDeviceMetricsOverride" => self.set_metrics(params),
            "Emulation.setEmulatedMedia" => self.set_media(params),
            // A page always has the focus.
            "Emulation.setFocusEmulationEnabled" => Ok(json!({})),
            "Emulation.setTouchEmulationEnabled" => {
                self.view.set_touch_screen(params["enabled"] == true); // E177-M5
                Ok(json!({}))
            }
            _ => return None,
        };
        Some(result)
    }

    fn reload(&mut self) -> Answer {
        self.view.reload().map(|()| json!({})).or_else(|e| failed(e.to_string()))
    }

    fn go_to(&mut self, params: &Json) -> Answer {
        let (entries, at) = self.view.history();
        let to = number(params, "entryId")? as usize;
        if to >= entries.len() {
            return failed("No entry with passed id");
        }
        let went = self.view.go_by(to as isize - at as isize);
        went.map(|_| json!({})).or_else(|e| failed(e.to_string()))
    }

    fn add_prelude(&mut self, params: &Json) -> Answer {
        let source = text(params, "source")?.to_string();
        if let Some(world) = params["worldName"].as_str().filter(|w| !w.is_empty()) {
            if !self.worlds.iter().any(|w| w == world) {
                self.worlds.push(world.to_string());
            }
        }
        let last = self.preludes.last().and_then(|(id, _)| id.parse::<u64>().ok());
        let id = (last.unwrap_or(0) + 1).to_string();
        self.preludes.push((id.clone(), source));
        self.update_setup();
        Ok(json!({ "identifier": id }))
    }

    fn metrics(&self) -> Json {
        let (w, h) = self.view.size();
        let page = self.view.page_size();
        let (x, y, zoom) = (self.view.scroll_left(), self.view.scroll(), self.view.zoom());
        let layout = json!({ "pageX": x, "pageY": y, "clientWidth": w, "clientHeight": h });
        let visual = json!({
            "offsetX": zoom.at.0, "offsetY": zoom.at.1, "pageX": x + zoom.at.0, "pageY": y + zoom.at.1,
            "clientWidth": w as f32 / zoom.scale, "clientHeight": h as f32 / zoom.scale,
            "scale": zoom.scale, "zoom": 1,
        });
        let content = json!({ "x": 0, "y": 0, "width": page.0, "height": page.1 });
        json!({
            "layoutViewport": layout, "visualViewport": visual, "contentSize": content,
            "cssLayoutViewport": layout, "cssVisualViewport": visual, "cssContentSize": content,
        })
    }

    fn hold_modifiers(&mut self, params: &Json) {
        let held = params["modifiers"].as_u64().unwrap_or(0);
        self.view.modifiers(held & 1 != 0, held & 2 != 0, held & 8 != 0);
    }

    fn mouse(&mut self, params: &Json) -> Answer {
        let to = (number(params, "x")? as f32, number(params, "y")? as f32);
        self.hold_modifiers(params);
        self.view.mouse_move(Some(to));
        let button = params["button"].as_str().unwrap_or("none");
        match text(params, "type")? {
            "mouseMoved" => {}
            "mouseWheel" => {
                let dx = params["deltaX"].as_f64().unwrap_or(0.0) as f32;
                self.view.wheel(dx, number(params, "deltaY")? as f32);
            },
            "mousePressed" if button == "left" => self.view.mouse_button(true),
            "mouseReleased" if button == "left" => self.view.mouse_button(false),
            what @ ("mousePressed" | "mouseReleased") if matches!(button, "right" | "middle") => {
                self.view.other_button(if button == "right" { 2 } else { 1 }, what == "mousePressed");
            }
            other => return failed(format!("{other} with button '{button}' is not supported")),
        }
        Ok(json!({}))
    }

    /// E177-M5: `touchPoints` are the fingers on the screen after the event; the others
    /// are up.
    fn touch(&mut self, params: &Json) -> Answer {
        self.hold_modifiers(params);
        let kind = text(params, "type")?;
        if !matches!(kind, "touchStart" | "touchMove" | "touchEnd" | "touchCancel") {
            return failed(format!("unknown touch event type '{kind}'"));
        }
        let mut now = Vec::new();
        for (i, p) in params["touchPoints"].as_array().into_iter().flatten().enumerate() {
            let id = p["id"].as_f64().map_or(i as u32, |id| id as u32);
            now.push((id, number(p, "x")? as f32, number(p, "y")? as f32));
        }
        let gone = if kind == "touchCancel" { TouchPhase::Cancel } else { TouchPhase::Up };
        for (id, x, y) in std::mem::replace(&mut self.fingers, now.clone()) {
            match now.iter().position(|p| p.0 == id) {
                Some(i) => {
                    let (_, x, y) = now.remove(i);
                    self.view.touch(id, TouchPhase::Move, x, y);
                }
                None => self.view.touch(id, gone, x, y),
            }
        }
        for (id, x, y) in now {
            self.view.touch(id, TouchPhase::Down, x, y);
        }
        Ok(json!({}))
    }

    fn key(&mut self, params: &Json) -> Answer {
        self.hold_modifiers(params);
        let held = params["modifiers"].as_u64().unwrap_or(0);
        let typed = params["text"].as_str().unwrap_or_default();
        let key = key(params["key"].as_str().unwrap_or_default());
        // A letter is only a key with Ctrl; alone it is text.
        let letter = matches!(key, Some(Key::A | Key::C | Key::X | Key::V));
        let key = key.filter(|_| !letter || held & 2 != 0);
        match text(params, "type")? {
            "keyDown" | "rawKeyDown" => {
                let typed = typed.trim_matches(|c: char| c.is_control());
                // E153-M3: with Ctrl a letter is a key for the page.
                let name = params["key"].as_str().unwrap_or_default();
                let short = if key.is_none() && name.chars().count() == 1 { name } else { "" };
                self.view.key_with_text(key, if held & 2 != 0 { short } else { typed });
            }
            "char" => self.view.type_text(typed.trim_matches(|c: char| c.is_control())),
            // The engine makes `keyup` itself, after `keydown`.
            "keyUp" => {}
            other => return failed(format!("unknown key event type '{other}'")),
        }
        Ok(json!({}))
    }

    fn set_metrics(&mut self, params: &Json) -> Answer {
        let scale = params["deviceScaleFactor"].as_f64().unwrap_or(0.0);
        if scale != 0.0 && scale != 1.0 {
            return failed("deviceScaleFactor can only be 1");
        }
        let (now_w, now_h) = self.view.size();
        let size = |name, now: u32| match params[name].as_u64() {
            None | Some(0) => now,
            Some(n) => n.min(10_000_000) as u32,
        };
        self.view.resize(size("width", now_w), size("height", now_h));
        Ok(json!({}))
    }

    fn set_media(&mut self, params: &Json) -> Answer {
        if params["media"].as_str().is_some_and(|m| !matches!(m, "" | "screen")) {
            return failed("only the 'screen' medium");
        }
        let mut prefs = self.view.prefs();
        for feature in params["features"].as_array().into_iter().flatten() {
            let value = feature["value"].as_str().unwrap_or_default();
            match feature["name"].as_str().unwrap_or_default() {
                "prefers-color-scheme" => {
                    let dark = value == "dark";
                    prefs.color_scheme = if dark { ColorScheme::Dark } else { ColorScheme::Light };
                }
                "prefers-reduced-motion" => prefs.reduced_motion = value == "reduce",
                _ if matches!(value, "" | "none" | "no-preference") => {} // as it is
                other => return failed(format!("cannot emulate '{other}: {value}'")),
            }
        }
        self.view.set_prefs(prefs);
        Ok(json!({}))
    }
}
