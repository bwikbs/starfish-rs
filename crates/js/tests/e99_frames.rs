//! E99-M3: `<iframe>` script wiring — a realm per frame in the page's
//! context (`starfish_js`'s `frames.rs`), seen through the public API.

use std::rc::Rc;

use starfish_dom::{Document, NodeId, NodeKind};
use starfish_js::{run_scripts, FrameSnapshot, ScriptOutcome, ScriptSession};
use starfish_net::{LoadError, Resource, ResourceLoader, Url};

type File = (
    &'static str,
    &'static str,
    &'static [(&'static str, &'static str)],
);

/// Serves `(URL, body, response headers)`; anything else is a 404.
struct Files(&'static [File]);

impl ResourceLoader for Files {
    fn fetch(&self, url: &Url) -> Result<Resource, LoadError> {
        let mut bare = url.clone();
        bare.set_fragment(None);
        match self.0.iter().find(|(u, _, _)| *u == bare.as_str()) {
            Some((_, body, headers)) => Ok(Resource {
                bytes: body.as_bytes().to_vec(),
                content_type: None,
                final_url: None,
                headers: headers
                    .iter()
                    .map(|(n, v)| (n.to_string(), v.to_string()))
                    .collect(),
            }),
            None => Err(LoadError::NotFound(url.clone())),
        }
    }
}

fn base() -> Url {
    Url::parse("http://h/d/index.html").unwrap()
}

fn run(html: &str, files: &Files) -> ScriptOutcome {
    let mut doc = starfish_html::parse(html);
    let out = run_scripts(&mut doc, &base(), files, Rc::new(Vec::new()), 800.0);
    assert!(out.errors.is_empty(), "{:?}", out.errors);
    out
}

fn lines(out: &ScriptOutcome) -> Vec<&str> {
    out.console.iter().map(|m| m.text.as_str()).collect()
}

/// The document's text, in tree order.
fn text(doc: &Document) -> String {
    let mut out = String::new();
    let mut stack = vec![doc.root()];
    while let Some(id) = stack.pop() {
        if let NodeKind::Text(t) = doc.kind(id) {
            out.push_str(t);
        }
        stack.extend(doc.children(id).into_iter().rev());
    }
    out
}

fn by_id(doc: &Document, id: &str) -> NodeId {
    let mut ids = (0..doc.node_count()).map(NodeId::from_index);
    ids.find(|n| doc.get_attribute(*n, "id") == Some(id))
        .unwrap()
}

const CHILD: File = ("http://h/d/child.html", "<body><p id=p>child</p>", &[]);

#[test]
fn parent_changes_the_child_and_the_snapshot_shows_it() {
    let files = Files(&[CHILD]);
    let out = run(
        "<body><iframe id=f src=child.html></iframe><script>\
         var f = document.getElementById('f');\
         f.onload = function () {\
           console.log(f.contentDocument.getElementById('p').textContent);\
           f.contentDocument.body.textContent = 'x' };</script>",
        &files,
    );
    assert_eq!(lines(&out), ["child"]);
    let [FrameSnapshot {
        url, doc, frames, ..
    }] = &out.frames[..]
    else {
        panic!("one frame expected: {:?}", out.frames);
    };
    assert_eq!(url.as_str(), "http://h/d/child.html");
    assert_eq!(text(doc), "x");
    assert!(frames.is_empty());
}

#[test]
fn child_reaches_the_parent() {
    let files = Files(&[(
        "http://h/d/child.html",
        "<script>parent.document.title = 'from ' + location.pathname;\
         parent.seen = [parent !== window, top === parent, self === window,\
           document.referrer, window.name, frameElement.id, document.defaultView === window];\
         </script>",
        &[],
    )]);
    let out = run(
        "<title>t</title><body><iframe id=f name=kid src=child.html></iframe>\
         <script>onload = function () { console.log(document.title, seen.join()) }</script>",
        &files,
    );
    assert_eq!(
        lines(&out),
        ["from /d/child.html true,true,true,http://h/d/index.html,kid,f,true"]
    );
}

#[test]
fn load_fires_for_src_and_about_blank_in_order() {
    let files = Files(&[CHILD]);
    let out = run(
        "<body><iframe id=a src=child.html onload=\"console.log('a attr')\"></iframe>\
         <iframe id=b></iframe><script>\
         document.getElementById('a').addEventListener('load', function (e) {\
           console.log('a', e.type, e.target.id) });\
         document.getElementById('b').onload = function () {\
           console.log('b', this.contentWindow.location.href) };\
         addEventListener('load', function () { console.log('window') });</script>",
        &files,
    );
    assert_eq!(
        lines(&out),
        ["a attr", "a load a", "b about:blank", "window"]
    );
}

#[test]
fn script_inserted_iframe_loads_and_src_change_reloads() {
    let files = Files(&[CHILD, ("http://h/d/two.html", "<body>two", &[])]);
    let out = run(
        "<body><script>var f = document.createElement('iframe'); var n = 0;\
         f.src = 'child.html';\
         console.log(f.contentWindow, f.src);\
         document.body.appendChild(f);\
         console.log(f.contentDocument.URL, f.contentDocument.body.childNodes.length);\
         f.onload = function () {\
           console.log(++n, f.contentWindow.location.href, f.contentDocument.body.textContent);\
           if (n === 1) f.src = 'two.html';\
           if (n === 2) { var w = f.contentWindow; f.remove();\
             console.log(f.contentWindow, length, w.length) } };</script>",
        &files,
    );
    assert_eq!(
        lines(&out),
        [
            "null http://h/d/child.html",
            "about:blank 0",
            "1 http://h/d/child.html child",
            "2 http://h/d/two.html two",
            "null 0 0"
        ]
    );
    assert!(out.frames.is_empty());
}

#[test]
fn window_length_frames_and_names() {
    let files = Files(&[CHILD]);
    let out = run(
        "<body><iframe id=a name=first src=child.html></iframe><iframe id=b srcdoc='<p>s'></iframe>\
         <script>onload = function () {\
         var a = document.getElementById('a'), b = document.getElementById('b');\
         b.name = '7';\
         console.log(length, frames === window, frames[0] === a.contentWindow,\
           window[1] === b.contentWindow, first === a.contentWindow, window[2],\
           window[7] === b.contentWindow,\
           a.contentWindow === a.contentWindow, a.contentWindow.frameElement === a,\
           frameElement, parent === window, top === window,\
           b.contentWindow.location.href, b.contentDocument.body.textContent,\
           a.contentWindow.length, a.name, b.srcdoc,\
           a.contentDocument instanceof Document,\
           a.contentDocument instanceof a.contentWindow.Document) }</script>",
        &files,
    );
    assert_eq!(
        lines(&out),
        ["2 true true true true undefined true true true null true true about:srcdoc s 0 first <p>s false true"]
    );
}

#[test]
fn timers_events_and_fetch_run_in_a_frame() {
    let files = Files(&[
        (
            "http://h/d/child.html",
            "<body><button id=k></button><script>\
             setTimeout(function () { parent.console.log('timer', document.URL) }, 20);\
             setTimeout(\"console.log('string', typeof k)\", 30);\
             document.addEventListener('click', function (e) { console.log('click', e.target.id) });\
             window.addEventListener('click', function () { console.log('window click') });\
             new MutationObserver(function (r) { console.log('observed', r.length) })\
               .observe(document.body, { childList: true });\
             fetch('data.txt').then(function (r) { return r.text() })\
               .then(function (t) { console.log('fetched', t) });</script>",
            &[],
        ),
        ("http://h/d/data.txt", "data", &[]),
    ]);
    let out = run(
        "<body><iframe id=f src=child.html></iframe><script>\
         document.addEventListener('click', function () { console.log('leaked') });\
         setTimeout(function () { console.log('parent timer') }, 25);\
         document.getElementById('f').onload = function () {\
           this.contentDocument.getElementById('k').click();\
           this.contentDocument.body.appendChild(this.contentDocument.createElement('p')) };\
         </script>",
        &files,
    );
    assert_eq!(
        lines(&out),
        [
            "fetched data",
            "click k",
            "window click",
            "observed 1",
            "timer http://h/d/child.html",
            "parent timer",
            "string object"
        ]
    );
}

#[test]
fn cross_origin_frame_is_closed() {
    let files = Files(&[
        (
            "http://other/x.html",
            "<script>var secret = 1; var seen = [];\
             try { parent.document } catch (e) { seen.push(e.name) }\
             seen.push(frameElement, parent === top, parent.length);\
             try { top.secret } catch (e) { seen.push(e instanceof DOMException) }\
             console.log(seen.join())</script>",
            &[],
        ),
        (
            "http://h/d/denied.html",
            "<body>denied",
            &[("x-frame-options", "DENY")],
        ),
    ]);
    let out = run(
        "<body><iframe id=f src=http://other/x.html></iframe><iframe id=d src=denied.html></iframe>\
         <script>onload = function () {\
         var f = document.getElementById('f'), w = f.contentWindow, got = [];\
         got.push(f.contentDocument, f.getSVGDocument(), w === frames[0], w.length, w.closed,\
           w.parent === window, w.top === window, w.self === w, typeof w.focus);\
         for (var k of ['document', 'secret', 'name']) {\
           try { w[k]; got.push('read') } catch (e) { got.push(e.name) } }\
         try { w.secret = 2; got.push('written') } catch (e) { got.push(e.name) }\
         try { w.location.href; got.push('read') } catch (e) { got.push(e.name) }\
         var d = document.getElementById('d');\
         got.push(d.contentDocument, d.contentWindow.length);\
         console.log(got.join()) };\
         document.getElementById('d').onload = function () { console.log('denied loaded') };</script>",
        &files,
    );
    assert_eq!(
        lines(&out),
        [
            "SecurityError,,true,2,true",
            "denied loaded",
            ",,true,0,false,true,true,true,function,SecurityError,SecurityError,SecurityError,\
             SecurityError,SecurityError,,0"
        ]
    );
    // The refused frame is an empty document.
    assert_eq!(text(&out.frames[1].doc), "");
}

/// E166-M1: a window of another origin is one object to all frames of an origin, also
/// when the frame that saw it first is gone; the errors are those of the frame that asks.
#[test]
fn a_window_of_another_origin_is_one_object() {
    let files = Files(&[
        ("http://other/mid.html", "<iframe src=leaf.html></iframe>", &[]),
        (
            "http://other/leaf.html",
            "<script>const up = parent.parent, m = new Map([[top, 1]]);\
             const error = () => { try { up.document } catch (e) { return e instanceof DOMException } };\
             onmessage = (e) => top.postMessage([e.data, error(), e.source === top].join(), '*');\
             up.postMessage([up === top, parent.top === top, m.has(up), error()].join(), '*')</script>",
            &[],
        ),
        ("http://other/first.html", "<script>top.length</script>", &[]),
    ]);
    let out = run(
        "<iframe id=a src=http://other/first.html></iframe><iframe src=http://other/mid.html></iframe>\
         <script>let mid; onmessage = (e) => { const told = mid; mid ??= frames[1];\
         console.log(e.data, e.source === mid.frames[0]);\
         if (told) return; document.getElementById('a').remove(); e.source.postMessage('again', '*') }</script>",
        &files,
    );
    assert_eq!(lines(&out), ["true,true,true,true true", "again,true,true true"]);
}

/// E167-M1: what a script took of a frame before it showed a document is its window after
/// that, and a message to it arrives. It is closed as soon as the document is another's.
#[test]
fn a_window_that_was_kept_is_that_of_the_next_document() {
    let says = "<script>var inner = 5; onmessage = (e) =>\
        parent.postMessage([e.data, e.source === parent, window === self, this === window].join(), '*')</script>";
    let files = Box::leak(Box::new([
        ("http://h/d/own.html", says, &[][..]),
        ("http://other/x.html", says, &[][..]),
    ]));
    let out = run(
        "<body><script>for (const u of ['own.html', 'http://other/x.html']) {\
           const f = document.createElement('iframe'); document.body.append(f);\
           const w = f.contentWindow; w.mark = 1;\
           const at = (f) => { try { return String(f()) } catch (e) { return e.name } };\
           f.onload = () => { console.log([w === f.contentWindow, at(() => w.mark), at(() => w.inner),\
             at(() => w.document === f.contentDocument), at(() => Object.keys(w).includes('inner')),\
             w.parent === window].join()); w.postMessage(u, '*') };\
           addEventListener('message', (e) => { if (e.source === w) console.log(e.data) });\
           f.src = u }</script>",
        &Files(files),
    );
    let mut said = lines(&out);
    said.sort_unstable();
    assert_eq!(
        said,
        [
            "http://other/x.html,true,true,true",
            "own.html,true,true,true",
            "true,SecurityError,SecurityError,SecurityError,false,true",
            "true,undefined,5,true,true,true",
        ]
    );
}

#[test]
fn nested_frames_and_refused_loops() {
    let files = Files(&[
        (
            "http://h/d/mid.html",
            "<body><iframe src=leaf.html></iframe><iframe id=loop src=mid.html></iframe>\
             <iframe src='index.html#x'></iframe><iframe src=''></iframe>",
            &[],
        ),
        (
            "http://h/d/leaf.html",
            "<script>top.console.log(top === parent.parent, top !== parent, top.document.title,\
             parent.frames[0] === window, top.frames[0].frames[0] === window)</script>leaf",
            &[],
        ),
    ]);
    let out = run(
        "<title>top</title><body><iframe src=mid.html></iframe>\
         <script>onload = function () { console.log('loaded', frames[0].length) }</script>",
        &files,
    );
    assert_eq!(lines(&out), ["true true top true true", "loaded 4"]);
    let mid = &out.frames[0];
    assert_eq!(mid.frames.len(), 4);
    assert!(text(&mid.frames[0].doc).ends_with("leaf"));
    // A frame whose URL is an ancestor's stays empty.
    assert_eq!(text(&mid.frames[1].doc), "");
    assert_eq!(text(&mid.frames[2].doc), "");
    // An empty `src` is `about:blank`.
    assert_eq!(mid.frames[3].url.as_str(), "about:blank");
    assert!(mid.frames[1].frames.is_empty());
}

#[test]
fn frame_location_navigates_the_frame_only() {
    let files = Files(&[
        (
            "http://h/d/child.html",
            "<script>if (!parent.went) { parent.went = 1; location.href = 'two.html' }</script>one",
            &[],
        ),
        ("http://h/d/two.html", "<body>two", &[]),
    ]);
    let html = "<body><iframe id=f src=child.html></iframe><script>var n = 0;\
         document.getElementById('f').onload = function () {\
           console.log(++n, this.contentWindow.location.pathname, this.src) }</script>";
    let doc = starfish_html::parse(html);
    let (mut session, out) =
        ScriptSession::start(doc, &base(), Rc::new(files), Rc::new(Vec::new()), 800.0);
    assert_eq!(
        lines(&out),
        [
            "1 /d/child.html http://h/d/child.html",
            "2 /d/two.html http://h/d/child.html"
        ]
    );
    assert!(session.take_requests().is_empty());
    assert_eq!(text(&session.frames()[0].doc), "two");
}

/// A host event whose handler changes only the frame's document still
/// moves the page's `mutation_version` (what the shell re-syncs on).
#[test]
fn a_frame_only_change_counts_as_a_page_change() {
    let files = Rc::new(Files(&[CHILD]));
    let doc = starfish_html::parse(
        "<body><button id=k></button><button id=n></button><iframe id=f src=child.html></iframe>\
         <script>document.getElementById('k').onclick = function () {\
           document.getElementById('f').contentDocument.body.textContent = 'clicked' }</script>",
    );
    let (mut session, _) = ScriptSession::start(doc, &base(), files, Rc::new(Vec::new()), 800.0);
    let (k, n) = {
        let doc = session.document();
        (by_id(&doc, "k"), by_id(&doc, "n"))
    };
    assert_eq!(text(&session.frames()[0].doc), "child");
    let before = session.document().mutation_version();
    session.dispatch_event(n, "click");
    assert_eq!(session.document().mutation_version(), before);
    session.dispatch_event(k, "click");
    assert_ne!(session.document().mutation_version(), before);
    assert_eq!(text(&session.frames()[0].doc), "clicked");
}

/// The parent inserting a script into the frame's document — from inside
/// nested functions with scopes of their own — runs it in the frame, with
/// the frame's global scope, and leaves the caller's scopes alone.
#[test]
fn script_inserted_into_a_frame_runs_in_the_frame() {
    let files = Files(&[(
        "http://h/d/child.html",
        "<body onclick='let c = kept; console.log(\"onclick\", c)'><script>let kept = 5;</script>",
        &[],
    )]);
    let out = run(
        "<body><iframe id=f src=child.html></iframe><script>let outer = 1;\
         document.getElementById('f').onload = function () { let local = 2; var me = this;\
           (function () { let inner = 3;\
           var d = me.contentDocument, s = d.createElement('script');\
           s.text = '{ let a = 1; var made = (function () { let b = a;\
             return function () { return document.URL + b + kept } })()() }\
             let scoped = made; class K { m() { return scoped } }\
             parent.console.log(new K().m())';\
           d.body.appendChild(s);\
           d.body.click();\
           console.log(me.contentWindow.made, typeof made, outer + local + inner) })() }</script>",
        &files,
    );
    assert_eq!(
        lines(&out),
        [
            "http://h/d/child.html15",
            "onclick 5",
            "http://h/d/child.html15 undefined 6"
        ]
    );
}

/// A node made in the parent's document and inserted into the frame's is
/// adopted: the wrapper follows it, its listeners too, a script runs in the
/// frame, an iframe becomes the frame's child. Nodes of another frame's
/// document are refused elsewhere.
#[test]
fn nodes_move_between_frame_documents() {
    let files = Files(&[CHILD]);
    let out = run(
        "<body><iframe id=f></iframe><div id=own></div><script>onload = function () {\
         var f = document.getElementById('f'), d = f.contentDocument, w = f.contentWindow;\
         var div = document.createElement('div'), b = document.createElement('b');\
         div.id = 'moved'; div.appendChild(b); div.expando = 1;\
         b.addEventListener('click', function (e) { console.log('click', e.target === b) });\
         d.addEventListener('click', function (e) { console.log('frame saw', e.target.localName) });\
         document.addEventListener('click', function () { console.log('leaked') });\
         d.body.appendChild(div);\
         console.log(div.parentNode === d.body, d.getElementById('moved') === div, div.expando,\
           div.firstChild === b, div.ownerDocument === d, document.getElementById('moved'),\
           div instanceof w.HTMLDivElement);\
         b.click();\
         var s = document.createElement('script'); s.text = 'parent.console.log(\"in\", document.URL, top === parent)';\
         d.body.append(s, 'text');\
         var inner = document.createElement('iframe'); inner.src = 'child.html';\
         inner.onload = function () { console.log('inner', w.length, w[0] === inner.contentWindow,\
           inner.contentWindow.parent === w, inner.contentDocument.body.textContent) };\
         d.body.insertBefore(inner, div);\
         var own = document.getElementById('own'), got = [d.body.contains(own), own.contains(div)];\
         for (var f2 of [function () { d.body.removeChild(own) }, function () { own.compareDocumentPosition(div) },\
             function () { document.createRange().setStart(div, 0) }]) {\
           try { f2(); got.push('ok') } catch (e) { got.push(e.name) } }\
         console.log(got.join()) }</script>",
        &files,
    );
    assert_eq!(
        lines(&out),
        [
            "true true 1 true true null true",
            "click true",
            "frame saw b",
            "in about:blank true",
            "false,false,WrongDocumentError,WrongDocumentError,WrongDocumentError",
            "inner 1 true true child"
        ]
    );
    assert!(text(&out.frames[0].doc).ends_with("text"));
}

/// E144-M8: a custom element keeps its class when it moves to a frame's
/// document, and its members work on that document, also once the frame is gone.
#[test]
fn a_custom_element_moves_to_a_frame() {
    let out = run(
        "<body><iframe id=f></iframe><script>\
         class X extends HTMLElement { go() { return super.closest('body'); } }\
         customElements.define('x-a', X);\
         onerror = function (m, u, l, c, e) { console.log(m, l, c, e && e.stack) };\
         onload = function () {\
         var d = document.getElementById('f').contentDocument, e = document.createElement('x-a');\
         for (var i = 0; i < 50; i++) document.createElement('i');\
         d.body.append(e, 'end'); e.innerHTML = '<b>1</b>'; e.append(d.createElement('i'));\
         console.log(e.outerHTML, e instanceof X, e.parentNode === d.body, e.ownerDocument === d,\
           e.nextSibling === d.body.lastChild, e.go() === d.body,\
           e.firstChild === d.querySelector('b'));\
         e.title = 't'; e.dataset.k = 'v';\
         console.log(d.querySelector('[title=t]') === e, e.attributes.title.value,\
           e.getAttribute('data-k'));\
         document.getElementById('f').remove(); e.innerHTML = '<u></u>';\
         console.log(e.firstChild.localName); e.remove(); document.body.append(e);\
         console.log(e.ownerDocument === document, e.go() === document.body) }</script>",
        &Files(&[]),
    );
    assert_eq!(
        lines(&out),
        [
            "<x-a><b>1</b><i></i></x-a> true true true true true true",
            "true t v",
            "u",
            "true true"
        ]
    );
}

/// E144-M13: a frame that goes back and forth for ever lets the page's timers run.
#[test]
fn traversals_of_a_frame_do_not_starve_the_page() {
    let files = Files(&[(
        "http://h/d/back.html",
        "<script>var n = 0;\
         onpopstate = function () { n++ % 2 ? history.back() : history.forward() };\
         history.pushState(1, '', '#1'); history.pushState(2, '', '#2'); history.back()</script>",
        &[],
    )]);
    let out = run(
        "<iframe id=f src=back.html></iframe><script>setTimeout(function () {\
         var f = document.getElementById('f');\
         console.log(f.contentWindow.n > 5); f.remove() }, 40)\
         </script>",
        &files,
    );
    assert_eq!(lines(&out), ["true"]);
}

/// E143-M6: the window of `<iframe src="javascript:''">` is the one a script got
/// before that ran, and the element is told of a load.
#[test]
fn an_empty_javascript_url_keeps_the_window() {
    let page = "<iframe id=f src=\"javascript:''\" onload=\"console.log('load')\"></iframe>\
        <script>var w = window[0];\
        w.onmessage = function (e) { console.log(e.data, w === window[0]) };\
        w.postMessage('got', '*')</script>";
    let out = run(page, &Files(&[]));
    let mut out = lines(&out);
    out.sort_unstable();
    assert_eq!(out, ["got true", "load"]);
}

/// E144-M10: the pages of two origins send each other messages, ports and
/// streams, and get objects and errors of their own realm only.
#[test]
fn messages_between_origins_carry_no_object_of_the_other() {
    // `own(v)`: every function behind `v` is of this realm.
    const OWN: &str = "function own(v) {\
        if (v === null || typeof v !== 'object' && typeof v !== 'function') return true;\
        for (var o = v; o; o = Object.getPrototypeOf(o)) {\
          var c = Object.getOwnPropertyDescriptor(o, 'constructor');\
          c = c && c.value && c.value.constructor;\
          if (c && c !== Function) return false; }\
        return typeof v !== 'function' || v instanceof Function; }\
        var seen = {}; function say(k, v) { console.log(who, k, own(v)) }\
        var names = ['push', 'map', 'filter', 'concat', 'forEach', 'slice', 'includes'];\
        for (var name of names) (function (f, name) {\
          Array.prototype[name] = function () {\
            for (var i = 0; i < this.length; i++)\
              if (!own(this[i])) console.log(who, name, 'this');\
            for (var i = 0; i < arguments.length; i++)\
              if (!own(arguments[i])) console.log(who, name, 'args');\
            return f.apply(this, arguments) } })(Array.prototype[name], name);";
    static CHILD: std::sync::LazyLock<String> = std::sync::LazyLock::new(|| {
        format!(
            "<script>var who = 'child'; {OWN}\
             for (var k of ['console', 'performance', 'clearTimeout', 'requestAnimationFrame'])\
               say(k, self[k]);\
             onmessage = function (e) {{ say('data', e.data); say('event', e);\
               var p = e.ports[0]; say('handler', p.onmessage === null || p.onmessage);\
               p.onmessage = function (e) {{ say('queued', e.data) }};\
               p.postMessage({{}});\
               var read = e.data.s.getReader().read();\
               read.then(function (r) {{ say('chunk', r.value) }}) }}\
             </script>"
        )
    });
    static FILES: std::sync::LazyLock<Files> = std::sync::LazyLock::new(|| {
        Files(Box::leak(Box::new([("http://other/c.html", &**CHILD, &[][..])])))
    });
    let out = run(
        &format!(
            "<iframe id=f src=http://other/c.html></iframe><script>var who = 'parent'; {OWN}\
             onload = function () {{ var w = document.getElementById('f').contentWindow;\
             var c = new MessageChannel();\
             var calls = {{ origin: function () {{ w.postMessage(1, 'bad origin') }},\
               clone: function () {{ w.postMessage(function () {{}}, '*') }},\
               none: function () {{ w.postMessage() }},\
               list: function () {{ w.postMessage(1, '*', 5) }},\
               url: function () {{ w.location.replace('http://a b/') }},\
               href: function () {{ w.location = 'http://a b/' }} }};\
             for (var k in calls) try {{ calls[k](); }} catch (e) {{ say(k + ' ' + e.name, e) }}\
             c.port2.postMessage({{}}); c.port1.onmessage = function () {{}};\
             var s = new ReadableStream({{ start: function (k) {{ k.enqueue({{}}) }} }});\
             w.postMessage({{ s: s }}, '*', [c.port1, s]);\
             c.port2.onmessage = function (e) {{ say('reply', e.data) }};\
             for (var o of [c.port1, c.port2, s])\
               for (var k of Reflect.ownKeys(o)) say('property', o[k]);\
             }}</script>"
        ),
        &FILES,
    );
    let mut lines = lines(&out);
    assert!(lines.iter().all(|l| l.ends_with(" true")), "{lines:#?}");
    lines.sort_unstable();
    lines.dedup();
    assert_eq!(
        lines,
        [
            "child chunk true",
            "child clearTimeout true",
            "child console true",
            "child data true",
            "child event true",
            "child handler true",
            "child performance true",
            "child queued true",
            "child requestAnimationFrame true",
            "parent clone DataCloneError true",
            "parent href SyntaxError true",
            "parent list TypeError true",
            "parent none TypeError true",
            "parent origin SyntaxError true",
            "parent property true",
            "parent reply true",
            "parent url SyntaxError true"
        ]
    );
}

/// A page without a script context reports no frames (the render loads
/// them itself).
#[test]
fn script_free_page_leaves_its_frames_to_the_render() {
    let files = Rc::new(Files(&[CHILD]));
    let doc = starfish_html::parse("<body><iframe src=child.html></iframe>");
    let (session, _) = ScriptSession::start(doc, &base(), files, Rc::new(Vec::new()), 800.0);
    assert!(session.frames().is_empty());
}

/// E99-M6: `postMessage` between frames — the sender is the window whose
/// script made the call (`event.source`, `event.origin`), same origin and
/// cross origin, and a wrong target origin drops the message.
#[test]
fn post_message_round_trip_between_frames() {
    const CHILD: &str = "<script>
        onmessage = (e) => {
            console.log('child got ' + e.data + ' from ' + e.origin + ' ' + (e.source === parent));
            e.source.postMessage(e.data + '!', e.origin);
            e.source.postMessage('dropped', 'http://nobody');
        };
    </script>";
    static FILES: Files = Files(&[
        ("http://h/d/c.html", CHILD, &[]),
        ("http://other/c.html", CHILD, &[]),
    ]);
    let html = "<iframe id=a src=c.html></iframe><iframe id=b src=http://other/c.html></iframe>
        <script>
        onmessage = (e) => console.log('parent got ' + e.data + ' from ' + e.origin + ' '
            + (e.source === document.getElementById(e.data[0]).contentWindow));
        onload = () => {
            a.contentWindow.postMessage('a', '*');
            b.contentWindow.postMessage('b', 'http://other');
        };
        </script>";
    let out = run(html, &FILES);
    assert_eq!(
        lines(&out),
        [
            "child got a from http://h true",
            "child got b from http://h true",
            "parent got a! from http://h true",
            "parent got b! from http://other true",
        ]
    );
}

/// E108-M3: the frames are reported again only after one of them changed.
#[test]
fn frames_since_reports_changes_only() {
    let files: Rc<Files> = Rc::new(Files(&[]));
    let doc = starfish_html::parse(
        "<iframe srcdoc='<p>a'></iframe><iframe></iframe>\
         <button onclick=\"frames[0].document.body.textContent='b'\">",
    );
    let (mut session, _) =
        ScriptSession::start_realtime(doc, &base(), files, Rc::new(Vec::new()), 800.0);
    let (seen, frames) = session.frames_since(0).expect("never seen");
    assert_eq!(frames.len(), 2);
    assert!(session.frames_since(seen).is_none());
    let button = (0..session.document().node_count())
        .map(NodeId::from_index)
        .find(|n| session.document().tag_name(*n) == Some("button"))
        .unwrap();
    session.dispatch_event(button, "click");
    let (now, frames) = session.frames_since(seen).expect("a frame changed");
    assert_ne!(now, seen);
    assert_eq!(text(&frames[0].doc), "b");
}

/// E139-M9: the animations of a frame in a frame run by the clock of the page,
/// where their timer is as well.
#[test]
fn animations_end_in_a_nested_frame() {
    let html = "<body><script>
        const add = (d) => new Promise((r) => {
          const f = d.createElement('iframe'); f.onload = () => r(f.contentDocument);
          d.body.append(f);
        });
        (async () => {
          const d = await add(await add(document)), i = d.createElement('i');
          d.body.append(i);
          const how = { duration: 50, fill: 'forwards' };
          const [a, b] = [1, 2].map(() => i.animate({ opacity: 1 }, how));
          await a.finished; await b.finished;
          console.log(a.replaceState, b.replaceState, a.currentTime);
        })();</script>";
    let out = run(html, &Files(&[]));
    assert_eq!(lines(&out), ["removed active 50"]);
}

/// E145-M10: what is left of a frame that was removed is freed, if no script has it.
#[test]
fn a_removed_frame_is_collected() {
    let html = "<body><script>
        const refs = [], kept = [];
        const add = (keep) => new Promise((r) => {
          const f = document.createElement('iframe'); refs.push(new WeakRef(f.contentWindow || {}));
          f.srcdoc = '<p id=p>x</p><script>addEventListener(`message`, () => 1);' +
            'const o = new ResizeObserver(() => 1); o.observe(p); localStorage.a = 1;' +
            'parent.addEventListener(`x`, () => 1, { once: true });' +
            'setTimeout(() => 1);<\\/script>';
          f.onload = () => { refs.push(new WeakRef(f.contentWindow));
            if (keep) kept.push(f.contentWindow); f.remove(); r(); };
          document.body.append(f);
        });
        (async () => { for (let i = 0; i < 12; i++) await add(i === 2);
          dispatchEvent(new Event('x')); })();
        setInterval(() => { const live = refs.filter((r) => r.deref()).length;
          console.log(live, kept[0].document.querySelector('p').textContent); }, 1000);
        </script>";
    let files: Rc<Files> = Rc::new(Files(&[]));
    let doc = starfish_html::parse(html);
    let (mut session, _) =
        ScriptSession::start_realtime(doc, &base(), files, Rc::new(Vec::new()), 800.0);
    for _ in 0..19 {
        session.advance(50.0);
    }
    boa_gc::force_collect();
    let out = session.advance(200.0);
    // The one that was kept, and two the page's storage knows of: the first and the last.
    let said = out.console.last().map(|m| m.text.clone()).unwrap_or_default();
    assert!(["1 x", "2 x", "3 x"].contains(&said.as_str()), "{said}");
}
