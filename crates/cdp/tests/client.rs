//! A client against a running server: discovery, what is refused, and a
//! session that drives a page.

use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::thread::{spawn, JoinHandle};

use serde_json::{json, Value as Json};
use starfish::Settings;
use starfish_cdp::Server;
use tungstenite::{client::client, Message, WebSocket};

fn start() -> (JoinHandle<()>, SocketAddr, String) {
    let server = Server::bind(0).unwrap();
    let endpoint = server.endpoint();
    let address = endpoint["ws://".len()..].split('/').next().unwrap().parse().unwrap();
    let settings = || Settings { width: 200, height: 100, ..Settings::default() };
    (spawn(move || server.run(settings(), "about:blank")), address, endpoint)
}

/// Send a request as it is and read the answer until the server closes.
fn http(at: SocketAddr, request: &str) -> String {
    let mut stream = TcpStream::connect(at).unwrap();
    stream.write_all(request.as_bytes()).unwrap();
    let mut answer = String::new();
    stream.read_to_string(&mut answer).unwrap();
    answer
}

struct Client {
    socket: WebSocket<TcpStream>,
    session: Option<String>,
    next: u64,
    events: Vec<Json>,
}

impl Client {
    fn new(at: SocketAddr, endpoint: &str) -> Client {
        let stream = TcpStream::connect(at).unwrap();
        let (socket, _) = client(endpoint, stream).unwrap();
        Client { socket, session: None, next: 1, events: Vec::new() }
    }

    fn read(&mut self) -> Json {
        loop {
            if let Message::Text(text) = self.socket.read().unwrap() {
                return serde_json::from_str(&text).unwrap();
            }
        }
    }

    /// The whole answer to a method.
    fn ask(&mut self, method: &str, params: Json) -> Json {
        let id = self.next;
        self.next += 1;
        let mut message = json!({ "id": id, "method": method, "params": params });
        if let Some(session) = &self.session {
            message["sessionId"] = session.as_str().into();
        }
        self.socket.send(Message::text(message.to_string())).unwrap();
        loop {
            let answer = self.read();
            if answer["id"] == id {
                assert_eq!(answer["sessionId"].as_str(), self.session.as_deref());
                return answer;
            }
            self.events.push(answer);
        }
    }

    fn call(&mut self, method: &str, params: Json) -> Json {
        let mut answer = self.ask(method, params);
        assert!(answer["error"].is_null(), "{method}: {answer}");
        answer["result"].take()
    }

    fn event(&mut self, method: &str) -> Json {
        loop {
            if let Some(i) = self.events.iter().position(|e| e["method"] == method) {
                return self.events.remove(i)["params"].take();
            }
            let event = self.read();
            self.events.push(event);
        }
    }

    fn evaluate(&mut self, code: &str) -> Json {
        let params = json!({ "expression": code, "returnByValue": true, "awaitPromise": true });
        self.call("Runtime.evaluate", params)["result"]["value"].take()
    }
}

#[test]
fn discovery_is_for_local_programs_only() {
    let (server, at, endpoint) = start();
    let get = |path: &str, headers: &str| http(at, &format!("GET {path} HTTP/1.1\r\n{headers}\r\n"));
    let local = format!("Host: {at}\r\n");
    let version = get("/json/version", &local);
    assert!(version.starts_with("HTTP/1.1 200") && version.contains(&endpoint), "{version}");
    let list = get("/json/list", "Host: localhost:1\r\n");
    assert!(list.contains("\"url\":\"about:blank\"") && list.contains("/devtools/page/"), "{list}");
    assert!(get("/other", &local).starts_with("HTTP/1.1 404"));
    // A page whose name resolves to 127.0.0.1, and one that opens a WebSocket.
    assert!(get("/json/list", "Host: evil.example\r\n").starts_with("HTTP/1.1 403"));
    let path = &endpoint[endpoint.find("/devtools").unwrap()..];
    let upgrade = "Upgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Version: 13\r\n\
                   Sec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\n";
    let from_page = format!("{local}{upgrade}Origin: https://evil.example\r\n");
    assert!(get(path, &from_page).starts_with("HTTP/1.1 403"));
    assert!(get("/devtools/browser/guess", &format!("{local}{upgrade}")).starts_with("HTTP/1.1 404"));

    Client::new(at, &endpoint).call("Browser.close", json!({}));
    server.join().unwrap();
}

#[test]
fn a_client_drives_a_page() {
    let (server, at, endpoint) = start();
    let mut c = Client::new(at, &endpoint);
    assert_eq!(c.ask("Nope.nope", json!({}))["error"]["code"], -32601);
    assert_eq!(c.ask("Page.enable", json!({}))["error"]["code"], -32601, "not of the browser");

    // A target, and a session with it.
    c.call("Target.setDiscoverTargets", json!({ "discover": true }));
    c.event("Target.targetCreated"); // the first tab
    let target = c.call("Target.createTarget", json!({ "url": "about:blank" }))["targetId"].take();
    assert_eq!(c.event("Target.targetCreated")["targetInfo"]["targetId"], target);
    let params = json!({ "targetId": target, "flatten": true });
    let session = c.call("Target.attachToTarget", params)["sessionId"].take();
    assert_eq!(c.event("Target.attachedToTarget")["sessionId"], session);
    c.session = session.as_str().map(String::from);
    for domain in ["Page", "Runtime", "Network"] {
        c.call(&format!("{domain}.enable"), json!({}));
    }
    c.call("Page.setLifecycleEventsEnabled", json!({ "enabled": true }));
    let before = c.event("Runtime.executionContextCreated")["context"]["id"].take();
    c.call("Page.addScriptToEvaluateOnNewDocument", json!({ "source": "window.early = 'yes'" }));
    c.call("Runtime.addBinding", json!({ "name": "tell" }));
    c.events.clear();

    // Navigation: the answer, then the events.
    let html = "<title>T</title><body style='margin:0'>\
                <input id=i style='display:block;height:20px'>\
                <button id=b style='height:30px' onclick='tell(i.value)'>b</button>\
                <div style='height:350px'></div><div id=d style='width:50px;height:10px;background:red'></div>\
                <script>console.log(early)</script>";
    let gone = c.call("Runtime.evaluate", json!({ "expression": "({})" }))["result"]["objectId"].take();
    let url = format!("data:text/html,{html}");
    let went = c.call("Page.navigate", json!({ "url": url }));
    assert_eq!((&went["frameId"], went["errorText"].is_null()), (&target, true));
    assert_eq!(c.event("Network.responseReceived")["response"]["status"], 200);
    assert_eq!(c.event("Page.frameNavigated")["frame"]["loaderId"], went["loaderId"]);
    let context = c.event("Runtime.executionContextCreated")["context"]["id"].take();
    assert_ne!(context, before);
    assert_eq!(c.event("Runtime.consoleAPICalled")["args"][0]["value"], "yes");
    c.event("Page.loadEventFired");
    while c.event("Page.lifecycleEvent")["name"] != "networkIdle" {}
    let old = c.ask("Runtime.evaluate", json!({ "expression": "1", "contextId": before }));
    assert_eq!(old["error"]["message"], "Cannot find context with specified id");
    assert!(c.ask("Runtime.getProperties", json!({ "objectId": gone }))["error"].is_object());
    let failed = c.call("Page.navigate", json!({ "url": "file:///nonexistent" }));
    assert!(failed["errorText"].as_str().unwrap().starts_with("net::ERR_FAILED"));

    // Values, errors, promises, objects.
    assert_eq!(c.evaluate("document.title + 1"), "T1");
    assert_eq!(c.evaluate("new Promise(r => setTimeout(r, 40, [1]))"), json!([1]));
    let thrown = c.call("Runtime.evaluate", json!({ "expression": "throw new TypeError('x')" }));
    assert_eq!(thrown["exceptionDetails"]["exception"]["className"], "TypeError");
    let list = c.call("Runtime.evaluate", json!({ "expression": "({ a: 1 })" }));
    let params = json!({ "objectId": list["result"]["objectId"], "ownProperties": true });
    let list = c.call("Runtime.getProperties", params);
    assert_eq!((&list["result"][0]["name"], &list["result"][0]["value"]["value"]), (&json!("a"), &json!(1)));

    // The DOM, and input where it says the nodes are.
    let root = c.call("DOM.getDocument", json!({}))["root"]["nodeId"].take();
    let find = |c: &mut Client, selector: &str| {
        c.call("DOM.querySelector", json!({ "nodeId": root, "selector": selector }))["nodeId"].take()
    };
    let (input, button, div) = (find(&mut c, "#i"), find(&mut c, "#b"), find(&mut c, "#d"));
    assert_eq!(find(&mut c, "#nothing"), 0);
    let node = c.call("DOM.describeNode", json!({ "nodeId": button }))["node"].take();
    assert_eq!((&node["localName"], &node["attributes"][1]), (&json!("button"), &json!("b")));
    let ax = c.call("Accessibility.getFullAXTree", json!({}))["nodes"].take();
    let found = ax.as_array().unwrap().iter().find(|n| n["backendDOMNodeId"] == button).unwrap();
    assert_eq!((&ax[0]["role"]["value"], &found["role"]["value"]), (&json!("RootWebArea"), &json!("button")));
    let by_name = json!({ "nodeId": root, "role": "button", "accessibleName": found["name"]["value"] });
    let by_name = c.call("Accessibility.queryAXTree", by_name)["nodes"].take();
    assert_eq!(by_name[0]["backendDOMNodeId"], button);
    c.call("DOM.focus", json!({ "nodeId": input }));
    for key in ["H", "i"] {
        c.call("Input.dispatchKeyEvent", json!({ "type": "keyDown", "key": key, "text": key }));
        c.call("Input.dispatchKeyEvent", json!({ "type": "keyUp", "key": key }));
    }
    c.call("Input.insertText", json!({ "text": " 한글" }));
    let quad = c.call("DOM.getContentQuads", json!({ "nodeId": button }))["quads"][0].take();
    let (x, y) = (quad[0].as_f64().unwrap() + 5.0, quad[1].as_f64().unwrap() + 5.0);
    for kind in ["mouseMoved", "mousePressed", "mouseReleased"] {
        let button = if kind == "mouseMoved" { "none" } else { "left" };
        c.call("Input.dispatchMouseEvent", json!({ "type": kind, "x": x, "y": y, "button": button }));
    }
    let told = c.event("Runtime.bindingCalled");
    assert_eq!((&told["name"], &told["payload"]), (&json!("tell"), &json!("Hi 한글")));

    // E177-M5: fingers and the right button.
    c.call("Emulation.setTouchEmulationEnabled", json!({ "enabled": true, "maxTouchPoints": 5 }));
    let log = "window.saw = []; for (const t of ['touchstart', 'touchend', 'contextmenu']) \
               addEventListener(t, (e) => saw.push(t, e.touches ? e.touches.length : e.button)); matchMedia('(pointer: coarse)').matches";
    let coarse = c.call("Runtime.evaluate", json!({ "expression": log }));
    assert_eq!(coarse["result"]["value"], true);
    let at = json!([{ "x": 1, "y": 1 }]);
    c.call("Input.dispatchTouchEvent", json!({ "type": "touchStart", "touchPoints": at }));
    c.call("Input.dispatchTouchEvent", json!({ "type": "touchEnd", "touchPoints": [] }));
    for kind in ["mousePressed", "mouseReleased"] {
        c.call("Input.dispatchMouseEvent", json!({ "type": kind, "x": 1, "y": 1, "button": "right" }));
    }
    let saw = c.call("Runtime.evaluate", json!({ "expression": "saw.join()" }));
    assert_eq!(saw["result"]["value"], "touchstart,1,touchend,0,contextmenu,2");

    // Scrolling and pixels.
    c.call("DOM.scrollIntoViewIfNeeded", json!({ "nodeId": div }));
    let quad = c.call("DOM.getContentQuads", json!({ "nodeId": div }))["quads"][0].take();
    assert!((0.0..=90.0).contains(&quad[1].as_f64().unwrap()), "{quad}");
    c.call("Emulation.setDeviceMetricsOverride", json!({ "width": 60, "height": 50, "deviceScaleFactor": 1, "mobile": false }));
    let shot = c.call("Page.captureScreenshot", json!({}))["data"].take();
    // A PNG whose header says 60 × 50.
    use base64::{engine::general_purpose::STANDARD, Engine};
    let shot = STANDARD.decode(shot.as_str().unwrap()).unwrap();
    assert_eq!((&shot[1..4], shot[19], shot[23]), (&b"PNG"[..], 60, 50));
    assert!(c.ask("Page.captureScreenshot", json!({ "format": "jpeg" }))["error"].is_object());

    // History, and a promise whose page goes away.
    let history = c.call("Page.getNavigationHistory", json!({}));
    assert_eq!((history["entries"].as_array().unwrap().len(), &history["currentIndex"]), (2, &json!(1)));
    let params = json!({ "expression": "location.href = 'about:blank'; new Promise(() => {})", "awaitPromise": true });
    let lost = c.ask("Runtime.evaluate", params);
    assert_eq!(lost["error"]["message"], "Execution context was destroyed.");

    c.session = None;
    assert_eq!(c.call("Target.closeTarget", json!({ "targetId": target }))["success"], true);
    assert_eq!(c.event("Target.detachedFromTarget")["sessionId"], session);
    assert_eq!(c.event("Target.targetDestroyed")["targetId"], target);
    c.call("Browser.close", json!({}));
    server.join().unwrap();
}

/// E184: a server that answers with what it was asked: `METHOD path x-test body`, but for
/// `/`, `/to` and `/slow.css`.
fn site() -> SocketAddr {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let at = listener.local_addr().unwrap();
    spawn(move || {
        for mut stream in listener.incoming().flatten() {
            spawn(move || {
                let mut head = Vec::new();
                while !head.ends_with(b"\r\n\r\n") {
                    let mut byte = [0];
                    if stream.read(&mut byte).unwrap_or(0) == 0 {
                        return;
                    }
                    head.push(byte[0]);
                }
                let head = String::from_utf8_lossy(&head).to_string();
                let field = |name: &str| {
                    let line = head.lines().find(|l| l.to_ascii_lowercase().starts_with(name));
                    line.and_then(|l| l.split_once(": ")).map_or("", |l| l.1).to_string()
                };
                let mut body = vec![0; field("content-length").parse().unwrap_or(0)];
                stream.read_exact(&mut body).unwrap();
                let asked = head.split(" HTTP").next().unwrap();
                let (status, more, body) = match asked {
                    "GET /" => ("200 OK", "Content-Type: text/html\r\n", "<title>T</title><link rel=stylesheet href=a.css>\
                        <img src=i.png><script src=a.js></script>".to_string()),
                    "GET /agent" => ("200 OK", "Set-Cookie: sid=1; HttpOnly\r\n", field("user-agent") + "|" + &field("accept-language")),
                    "GET /to" => ("302 Found", "Location: /there\r\n", String::new()),
                    _ => ("200 OK", "Content-Type: text/plain\r\n", format!("{asked} {} {}", field("x-test") + &field("cookie"), String::from_utf8_lossy(&body))),
                };
                let length = body.len();
                let _ = write!(stream, "HTTP/1.1 {status}\r\n{more}Content-Length: {length}\r\nConnection: close\r\n\r\n{body}");
            });
        }
    });
    at
}

impl Client {
    fn send(&mut self, method: &str, params: Json) -> u64 {
        let id = self.next;
        self.next += 1;
        let session = self.session.as_deref();
        let message = json!({ "id": id, "method": method, "params": params, "sessionId": session });
        self.socket.send(Message::text(message.to_string())).unwrap();
        id
    }

    /// The answer to a method that makes requests, each going on as `decide` says: a
    /// method and its parameters.
    fn deciding(&mut self, method: &str, params: Json, decide: impl Fn(&Json) -> (&'static str, Json)) -> Json {
        let id = self.send(method, params);
        loop {
            let mut message = self.read();
            if message["id"] == id {
                return message["result"].take();
            }
            if message["method"] == "Fetch.requestPaused" {
                let (method, mut params) = decide(&message["params"]);
                params["requestId"] = message["params"]["requestId"].clone();
                self.send(method, params);
            }
            self.events.push(message);
        }
    }

    /// `type url` of the requests told of since the last call, sorted.
    fn requests(&mut self) -> Vec<String> {
        let wanted = |e: &Json| e["method"] == "Network.requestWillBeSent";
        let (told, rest) = std::mem::take(&mut self.events).into_iter().partition(wanted);
        self.events = rest;
        let path = |u: &Json| Some(u.as_str()?.splitn(4, '/').nth(3)?.to_string());
        let line = |e: Json| format!("{} /{}", e["params"]["type"].as_str().unwrap(), path(&e["params"]["request"]["url"]).unwrap());
        let mut told: Vec<String> = told.into_iter().map(line).collect();
        told.sort();
        told
    }
}

#[test]
fn a_client_sees_and_changes_requests() {
    let ((server, at, endpoint), site) = (start(), site());
    let mut c = Client::new(at, &endpoint);
    let target = c.call("Target.createTarget", json!({ "url": "about:blank" }))["targetId"].take();
    let session = c.call("Target.attachToTarget", json!({ "targetId": target, "flatten": true }));
    c.session = session["sessionId"].as_str().map(String::from);
    c.call("Network.enable", json!({}));
    let url = |path: &str| format!("http://{site}/{path}");

    // What a page asks for, and what came.
    let shown = c.call("Page.navigate", json!({ "url": url("") }));
    c.evaluate("0");
    let main = c.events.iter().find(|e| e["method"] == "Network.requestWillBeSent").unwrap()["params"].clone();
    assert_eq!((&main["requestId"], &main["loaderId"]), (&shown["loaderId"], &shown["loaderId"]));
    assert_eq!(c.requests(), ["Document /", "Image /i.png", "Script /a.js", "Stylesheet /a.css"]);
    let body = c.call("Network.getResponseBody", json!({ "requestId": main["requestId"] }));
    assert!(body["body"].as_str().unwrap().starts_with("<title>T"), "{body}");
    c.events.clear();
    let get = "(async (u, o) => { const r = await fetch(u, o); return [r.status, r.url, await r.text()].join() })";
    let post = c.evaluate(&format!("{get}('/p', {{ method: 'POST', body: 'b' }})"));
    assert_eq!(post, format!("200,{},POST /p  b", url("p")));
    assert_eq!(c.event("Network.requestWillBeSent")["request"]["postData"], "b");
    assert_eq!(c.event("Network.responseReceived")["response"]["mimeType"], "text/plain");
    // A redirect is one request, told of twice.
    c.evaluate(&format!("{get}('/to')"));
    let (first, then) = (c.event("Network.requestWillBeSent"), c.event("Network.requestWillBeSent"));
    assert_eq!(then["request"]["url"], url("there"));
    assert!(first["redirectResponse"].is_null());

    // Each goes on as the client says, also while the page waits for it.
    c.call("Fetch.enable", json!({ "patterns": [{ "urlPattern": "http://*" }] }));
    let shown = c.deciding("Page.navigate", json!({ "url": url("") }), |p| match p["resourceType"].as_str().unwrap() {
        "Script" => ("Fetch.fulfillRequest", json!({
            "responseCode": 200, "responseHeaders": [{ "name": "Content-Type", "value": "text/javascript" }],
            "body": "ZG9jdW1lbnQudGl0bGUgPSAnbWluZSc=", // document.title = 'mine'
        })),
        "Image" => ("Fetch.failRequest", json!({ "errorReason": "BlockedByClient" })),
        _ => ("Fetch.continueRequest", json!({})),
    });
    assert!(shown["errorText"].is_null() && shown["loaderId"].is_string(), "{shown}");
    assert_eq!(c.event("Network.loadingFailed")["errorText"], "net::ERR_BLOCKED_BY_CLIENT");
    let fetched = |code: &str| json!({ "expression": code, "returnByValue": true, "awaitPromise": true });
    let changed = c.deciding("Runtime.evaluate", fetched(&format!("document.title + {get}.name, {get}('/q')")), |_| {
        ("Fetch.continueRequest", json!({
            "url": url("other"), "method": "POST", "postData": "eA==", "headers": [{ "name": "X-Test", "value": "t" }],
        }))
    });
    assert_eq!(changed["result"]["value"], format!("200,{},POST /other t x", url("q")));
    let title = c.deciding("Runtime.evaluate", fetched("document.title"), |_| ("Fetch.continueRequest", json!({})));
    assert_eq!(title["result"]["value"], "mine");
    let refused = c.deciding("Page.navigate", json!({ "url": url("") }), |_| {
        ("Fetch.failRequest", json!({ "errorReason": "Aborted" }))
    });
    assert!(refused["errorText"].as_str().unwrap().contains("ERR_ABORTED"), "{refused}");

    // One that is not the client's to answer, and what it cannot ask for.
    let answer = c.ask("Fetch.continueRequest", json!({ "requestId": "x" }));
    assert_eq!(answer["error"]["message"], "Invalid InterceptionId.");
    let late = json!({ "patterns": [{ "requestStage": "Response" }] });
    assert!(c.ask("Fetch.enable", late)["error"].is_object());

    // To stop lets go what waits, and so does a client that leaves.
    c.call("Fetch.enable", json!({}));
    c.events.clear();
    let id = c.send("Page.navigate", json!({ "url": url("") }));
    c.event("Fetch.requestPaused");
    c.call("Fetch.disable", json!({}));
    assert!(c.events.iter().any(|e| e["id"] == id));
    c.call("Fetch.enable", json!({}));
    c.send("Page.navigate", json!({ "url": url("") }));
    c.event("Fetch.requestPaused");
    drop(c);
    Client::new(at, &endpoint).call("Browser.close", json!({}));
    server.join().unwrap();
}

/// E186: the cookies of a context, and what a client has a tab send.
#[test]
fn a_client_sets_cookies_and_headers() {
    let ((server, at, endpoint), site) = (start(), site());
    let mut c = Client::new(at, &endpoint);
    let context = c.call("Target.createBrowserContext", json!({}))["browserContextId"].take();
    let target = c.call("Target.createTarget", json!({ "url": "about:blank", "browserContextId": context }))["targetId"].take();
    let session = c.call("Target.attachToTarget", json!({ "targetId": target, "flatten": true }));
    let session = session["sessionId"].as_str().map(String::from);
    c.session = session.clone();
    let url = |path: &str| format!("http://{site}/{path}");
    c.call("Page.navigate", json!({ "url": url("") }));
    let get = |path: &str| format!("fetch('{path}').then((r) => r.text())");

    // Set, seen by the server and by scripts, and read again.
    let host = site.ip().to_string();
    let cookies = json!([
        { "name": "a", "value": "1", "url": url("") },
        { "name": "h", "value": "2", "domain": host, "httpOnly": true, "sameSite": "Strict", "expires": 4e9 },
    ]);
    c.call("Network.setCookies", json!({ "cookies": cookies }));
    assert_eq!(c.evaluate(&get("/c")), "GET /c a=1; h=2 ");
    assert_eq!(c.evaluate("document.cookie"), "a=1");
    c.evaluate(&get("/agent"));
    c.session = None;
    let all = c.call("Storage.getCookies", json!({ "browserContextId": context }));
    let names = |all: &Json| all["cookies"].as_array().unwrap().iter().map(|c| c["name"].as_str().unwrap().to_string()).collect::<Vec<_>>();
    assert_eq!(names(&all), ["a", "h", "sid"]);
    let h = &all["cookies"][1];
    assert_eq!((&h["sameSite"], &h["httpOnly"], &h["session"]), (&json!("Strict"), &json!(true), &json!(false)));
    // Another context has none.
    assert!(names(&c.call("Storage.getCookies", json!({}))).is_empty());
    let bad = json!({ "browserContextId": context, "cookies": [{ "name": "x", "value": "1; Path=/", "url": url("") }] });
    assert!(c.ask("Storage.setCookies", bad)["error"].is_object());
    c.session = session.clone();
    c.call("Network.deleteCookies", json!({ "name": "a", "url": url("") }));
    assert_eq!(names(&c.call("Network.getCookies", json!({}))), ["h", "sid"]);
    assert!(names(&c.call("Network.getCookies", json!({ "urls": ["http://other.test/"] }))).is_empty());
    c.call("Network.clearBrowserCookies", json!({}));

    // Headers of its own, also with what a request has and while it is paused.
    c.call("Network.setExtraHTTPHeaders", json!({ "headers": { "X-Test": "mine" } }));
    c.call("Network.setUserAgentOverride", json!({ "userAgent": "Me/1", "acceptLanguage": "ko-KR,ko;q=0.9", "platform": "P" }));
    c.call("Page.navigate", json!({ "url": url("") }));
    assert_eq!(c.evaluate("[navigator.userAgent, navigator.language, navigator.languages.length, navigator.platform].join()"), "Me/1,ko-KR,2,P");
    assert_eq!(c.evaluate(&get("/agent")), "Me/1|ko-KR,ko;q=0.9");
    c.call("Network.clearBrowserCookies", json!({}));
    c.call("Fetch.enable", json!({}));
    let asked = json!({ "expression": get("/x"), "awaitPromise": true });
    let sent = c.deciding("Runtime.evaluate", asked, |p| {
        assert_eq!(p["request"]["headers"]["x-test"], "mine");
        ("Fetch.continueRequest", json!({}))
    });
    assert_eq!(sent["result"]["value"], "GET /x mine ");
    c.call("Fetch.disable", json!({}));
    for bad in [json!({ "a b": "1" }), json!({ "a": "1\r\nb: 2" })] {
        assert!(c.ask("Network.setExtraHTTPHeaders", json!({ "headers": bad }))["error"].is_object());
    }

    // They end with the session.
    c.session = None;
    c.call("Target.detachFromTarget", json!({ "sessionId": session }));
    let session = c.call("Target.attachToTarget", json!({ "targetId": target, "flatten": true }));
    c.session = session["sessionId"].as_str().map(String::from);
    c.call("Page.navigate", json!({ "url": url("") }));
    assert!(c.evaluate(&get("/agent")).as_str().unwrap().starts_with("starfish-rs/"));
    assert!(c.evaluate("navigator.userAgent").as_str().unwrap().contains("Mozilla"));
    c.session = None;
    c.call("Browser.close", json!({}));
    server.join().unwrap();
}
