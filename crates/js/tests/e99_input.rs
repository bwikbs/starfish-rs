//! E99-M5: the embedder's input to a frame of the page's script context
//! (`ScriptSession::dispatch_*_in_frame`, `navigate_frame`) and `sandbox`.

use std::rc::Rc;

use starfish_dom::{Document, NodeId};
use starfish_js::{EventInit, ScriptOutcome, ScriptSession};
use starfish_net::{LoadError, Resource, ResourceLoader, Url};

/// Serves `(URL, body)`; anything else is a 404.
struct Files(&'static [(&'static str, &'static str)]);

impl ResourceLoader for Files {
    fn fetch(&self, url: &Url) -> Result<Resource, LoadError> {
        match self.0.iter().find(|(u, _)| *u == url.as_str()) {
            Some((_, body)) => Ok(Resource {
                bytes: body.as_bytes().to_vec(),
                content_type: None,
                final_url: None,
                headers: Vec::new(),
            }),
            None => Err(LoadError::NotFound(url.clone())),
        }
    }
}

fn start(
    html: &str,
    files: &'static [(&'static str, &'static str)],
) -> (ScriptSession, ScriptOutcome) {
    let base = Url::parse("http://h/d/index.html").unwrap();
    let doc = starfish_html::parse(html);
    ScriptSession::start(
        doc,
        &base,
        Rc::new(Files(files)),
        Rc::new(Vec::new()),
        800.0,
    )
}

fn lines(console: &[starfish_js::ConsoleMessage]) -> Vec<&str> {
    console.iter().map(|m| m.text.as_str()).collect()
}

fn by_id(doc: &Document, id: &str) -> NodeId {
    let mut ids = (0..doc.node_count()).map(NodeId::from_index);
    ids.find(|n| doc.get_attribute(*n, "id") == Some(id))
        .unwrap()
}

const BUTTON: &str = "<body><button id=b>x</button><script>\
    document.getElementById('b').addEventListener('click', function (e) {\
      document.body.setAttribute('data-hit', e.clientX + ':' + e.target.id);\
      parent.postMessage('hi', '*') })</script>";

#[test]
fn an_event_is_dispatched_in_the_frames_realm_and_stays_there() {
    let (mut session, out) = start(
        "<body><iframe id=f src=child.html></iframe><script>var leaks = 0;\
         document.addEventListener('click', function () { leaks++ });\
         onmessage = function (e) { console.log(e.data, e.source === frames[0], leaks) }</script>",
        &[("http://h/d/child.html", BUTTON)],
    );
    assert!(out.errors.is_empty(), "{:?}", out.errors);
    let f = by_id(&session.document(), "f");
    let frame = session.frames().remove(0);
    let b = by_id(&frame.doc, "b");
    let at = ((7.0, 8.0), (7.0, 8.0));
    let out = session.dispatch_mouse_event_in_frame(&[f], b, "click", at, 0, 0, 1);
    assert!(out.errors.is_empty(), "{:?}", out.errors);
    // The listener ran on the frame's document, as the frame (the message's
    // sender), and the parent's own listener saw nothing.
    assert_eq!(lines(&out.console), ["hi true 0"]);
    let frame = session.frames().remove(0);
    let body = frame.doc.parent(by_id(&frame.doc, "b")).unwrap();
    assert_eq!(frame.doc.get_attribute(body, "data-hit"), Some("7:b"));
    // The live document is the one the snapshot copies.
    let live = frame.live.expect("a loaded frame");
    assert_eq!(live.borrow().get_attribute(body, "data-hit"), Some("7:b"));
    // No such frame, no such node: nothing happens.
    let none = EventInit::default();
    assert!(
        !session
            .dispatch_event_in_frame(&[b], b, "click", none)
            .default_prevented
    );
    let far = NodeId::from_index(100_000);
    let out = session.dispatch_event_in_frame(&[f], far, "click", none);
    assert!(out.console.is_empty() && out.errors.is_empty());
}

#[test]
fn the_embedder_navigates_a_frame() {
    let (mut session, _) = start(
        "<body><iframe id=f src=child.html onload=\"console.log('load')\"></iframe>\
         <script>var kept = 1</script>",
        &[
            ("http://h/d/child.html", "<body>one"),
            (
                "http://h/d/two.html",
                "<body><p id=two>two</p><script>console.log(location.pathname)</script>",
            ),
        ],
    );
    let f = by_id(&session.document(), "f");
    let before = session.frames().remove(0);
    let url = Url::parse("http://h/d/two.html").unwrap();
    let out = session.navigate_frame(&[f], &url, None, None);
    assert_eq!(lines(&out.console), ["/d/two.html", "load"]);
    let after = session.frames().remove(0);
    assert_eq!(after.url, url);
    by_id(&after.doc, "two");
    // Another document, and the page's own is untouched.
    assert!(!Rc::ptr_eq(&before.live.unwrap(), &after.live.unwrap()));
    assert_eq!(
        session.document().get_attribute(f, "src"),
        Some("child.html")
    );
}

const SAYS: &str = "<body><script>document.body.id = 'ran';\
    parent.postMessage(self.origin, '*')</script>";

/// What the parent logs about its frame once it loaded and (if its scripts
/// run) posted: `contentDocument === null`, then the message's data and
/// origin.
fn framed(attrs: &str) -> (Vec<String>, bool) {
    let html = format!(
        "<body><iframe id=f {attrs}></iframe><script>\
         var f = document.getElementById('f');\
         f.onload = function () {{ console.log(f.contentDocument === null) }};\
         onmessage = function (e) {{ console.log(e.data + ' ' + e.origin) }}</script>"
    );
    let (session, out) = start(&html, &[("http://h/d/child.html", SAYS)]);
    let doc = session.frames().remove(0).doc;
    let ran = doc.get_attribute(by_id_or_root(&doc), "id") == Some("ran");
    let lines = out.console.iter().map(|m| m.text.clone()).collect();
    (lines, ran)
}

/// `<body>` when it has an id, else the root (an attribute lookup that
/// finds nothing).
fn by_id_or_root(doc: &Document) -> NodeId {
    let mut ids = (0..doc.node_count()).map(NodeId::from_index);
    ids.find(|n| doc.get_attribute(*n, "id").is_some())
        .unwrap_or(doc.root())
}

#[test]
fn sandbox_blocks_scripts_and_makes_the_origin_opaque() {
    // Not sandboxed: same origin, scripts run.
    assert_eq!(
        framed("src=child.html"),
        (vec!["false".into(), "http://h http://h".into()], true)
    );
    // `sandbox`: no script runs, and the document is out of reach.
    assert_eq!(
        framed("sandbox src=child.html"),
        (vec!["true".into()], false)
    );
    // Scripts, but an opaque origin: `"null"` to itself and to the receiver.
    let (lines, ran) = framed("sandbox='allow-scripts allow-popups' src=child.html");
    assert_eq!(
        (lines, ran),
        (vec!["true".into(), "null null".into()], true)
    );
    // Both tokens: as if not sandboxed.
    let (lines, ran) = framed("sandbox='allow-same-origin allow-scripts' src=child.html");
    assert_eq!(
        (lines, ran),
        (vec!["false".into(), "http://h http://h".into()], true)
    );
    // Same origin without scripts: the parent reaches the document.
    assert_eq!(
        framed("sandbox=allow-same-origin src=child.html"),
        (vec!["false".into()], false)
    );
    // A `srcdoc` frame has its parent's origin — unless sandboxed.
    let srcdoc = "srcdoc=\"<script>parent.postMessage(self.origin, '*')</script>\"";
    assert_eq!(framed(srcdoc).0, ["false", "http://h http://h"]);
    assert_eq!(
        framed(&format!("sandbox=allow-scripts {srcdoc}")).0,
        ["true", "null null"]
    );
}

#[test]
fn a_sandboxed_frames_handlers_and_nested_frames_do_not_run_scripts() {
    let (mut session, _) = start(
        "<body><iframe id=f sandbox=allow-same-origin src=child.html></iframe>\
         <script>var seen = 0</script>",
        &[
            (
                "http://h/d/child.html",
                "<body><button id=b onclick=\"document.body.id = 'ran'\">x</button>\
                 <iframe id=g src=inner.html></iframe>",
            ),
            (
                "http://h/d/inner.html",
                "<body><script>document.body.id = 'ran'</script>",
            ),
        ],
    );
    let f = by_id(&session.document(), "f");
    let frame = session.frames().remove(0);
    let b = by_id(&frame.doc, "b");
    session.dispatch_event_in_frame(&[f], b, "click", EventInit::default());
    let frame = session.frames().remove(0);
    assert_eq!(
        by_id_or_root(&frame.doc),
        b,
        "the inline handler did not run"
    );
    // The nested frame inherits the sandbox.
    let inner = &frame.frames[0].doc;
    assert_eq!(by_id_or_root(inner), inner.root());
}
