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
