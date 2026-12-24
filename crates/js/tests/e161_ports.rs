//! E161: ports, transfer lists and channels between the threads of a page.
#![cfg(feature = "workers")]

use std::rc::Rc;

use starfish_net::{LoadError, Resource, ResourceLoader, RouterLoader, Url};

struct Files;

impl ResourceLoader for Files {
    fn fetch(&self, url: &Url) -> Result<Resource, LoadError> {
        RouterLoader::new().fetch(url)
    }
}

/// The console of a page whose script has `worker(js)`, sorted.
fn lines(js: &str) -> Vec<String> {
    lines_at("http://page.test/index.html", js)
}

fn lines_at(url: &str, js: &str) -> Vec<String> {
    let html = format!(
        "<script>const L = console.log, name = (f) => {{ try {{ f(); return 'ok' }} catch (e) {{ return e.name }} }};\
         const worker = (js) => new Worker(URL.createObjectURL(new Blob([js])));{js}</script>"
    );
    let mut doc = starfish_html::parse(&html);
    let base = Url::parse(url).unwrap();
    let out = starfish_js::run_scripts(&mut doc, &base, &Files, Rc::new(Vec::new()), 800.0);
    assert!(out.errors.is_empty(), "{:?}", out.errors);
    let mut lines: Vec<_> = out.console.into_iter().map(|m| m.text).collect();
    lines.sort();
    lines
}

const ECHO: &str = "onmessage = (e) => { const p = e.ports[0]; p.onmessage = (m) => p.postMessage('echo ' + m.data) };";

#[test]
fn a_port_goes_to_a_worker() {
    // What waited in both directions arrives, in order.
    let js = format!(
        "const w = worker(`{ECHO}`), c = new MessageChannel(); c.port1.postMessage(1);\
         w.postMessage({{ p: c.port2 }}, [c.port2]); c.port1.postMessage(2);\
         const got = []; c.port1.onmessage = (e) => {{ got.push(e.data); if (got.length < 3) c.port1.postMessage(3);\
           else if (got.length === 4) {{ L(got.join()); w.terminate() }} }};"
    );
    assert_eq!(lines(&js), ["echo 1,echo 2,echo 3,echo 3"]);
}

#[test]
fn a_port_comes_from_a_worker_and_goes_between_two() {
    let js = "const a = worker(`const c = new MessageChannel(); c.port1.onmessage = (e) => c.port1.postMessage(e.data + '!');\
           postMessage(c.port2, { transfer: [c.port2] })`);\
         const b = worker(`onmessage = (e) => { e.data.onmessage = (m) => { postMessage(m.data); close() }; e.data.postMessage('b to a') }`);\
         a.onmessage = (e) => { L(e.data === e.ports[0], e.data instanceof MessagePort); b.postMessage(e.data, e.ports) };\
         b.onmessage = (e) => { L(e.data); a.terminate() };";
    assert_eq!(lines(js), ["b to a!", "true true"]);
}

#[test]
fn a_port_that_comes_back_still_works() {
    let js = "const w = worker('onmessage = (e) => { postMessage(0, e.ports); close() }');\
         const c = new MessageChannel(); w.postMessage(0, [c.port2]);\
         c.port1.postMessage('waited'); c.port1.onmessage = (e) => L(e.data);\
         w.onmessage = ({ ports: [p] }) => { L(name(() => c.port1.postMessage(p, [p])));\
           const d = new MessageChannel(); d.port1.onmessage = (e) => L(e.data); w.postMessage(1);\
           c.port1.postMessage(d.port2, [d.port2]); };\
         const old = c.port2; L(name(() => structuredClone(old, { transfer: [old] })));";
    // (The message with the other end goes nowhere, and that end with it.)
    assert_eq!(lines(js), ["DataCloneError", "ok"]);
}

#[test]
fn transfer_lists_of_a_worker() {
    let js = "const w = worker(`onmessage = async ({ data }) => { const b = data.b; postMessage(b, [b.buffer]);\
             let s = ''; for await (const x of data.s) s += x; postMessage([b.length, s]); close() }`);\
         const b = new Uint8Array([1, 2]), s = new ReadableStream({ start(c) { c.enqueue('x'); c.enqueue('y'); c.close() } });\
         w.postMessage({ b, s }, [b.buffer, s]); L('here ' + b.length + s.locked);\
         w.onmessage = (e) => L(String(e.data));\
         const c = new MessageChannel(), v = worker('');\
         L('bad ' + [() => v.postMessage(1, [null]), () => v.postMessage(1, [{}]), () => v.postMessage(c.port1),\
           () => v.postMessage(1, 5), () => v.postMessage(1, null), () => v.postMessage(1, [c.port1, c.port1])].map(name)); v.terminate();";
    let want = ["0,xy", "1,2", "bad TypeError,DataCloneError,DataCloneError,TypeError,ok,DataCloneError", "here 0true"];
    assert_eq!(lines(js), want);
}

#[cfg(feature = "canvas")]
#[test]
fn image_data_is_cloned_as_such() {
    let js = "const i = new ImageData(new Uint8ClampedArray([1, 2, 3, 4, 5, 6, 7, 8]), 2), o = structuredClone([i, i.data, i]);\
         L(o[0] instanceof ImageData, o[0] !== i, o[0] === o[2], o[0].data === o[1], o[0].width, o[0].height, o[1].join(''));";
    assert_eq!(lines(js), ["true true true true 2 1 12345678"]);
}

/// Timers of a worker take their time, and its clock goes on while a script runs.
#[test]
fn a_worker_has_a_real_clock() {
    let js = "const w = worker(`const t0 = performance.now(); setTimeout(() => postMessage('timeout ' + (performance.now() - t0 > 95)), 100);\
           let n = 0; const i = setInterval(() => { if (++n === 3) { clearInterval(i); postMessage('three ' + (performance.now() - t0 > 28)) } }, 10);\
           while (performance.now() - t0 < 5); postMessage('busy')`); w.onmessage = (e) => { L(e.data); if (/out/.test(e.data)) w.terminate() };";
    assert_eq!(lines(js), ["busy", "three true", "timeout true"]);
}

/// A handler is called where it was set, among the listeners.
#[test]
fn a_handler_keeps_its_place() {
    let js = "const c = new MessageChannel(), got = [], on = (n) => c.port1.addEventListener('message', () => got.push(n));\
         on(1); c.port1.onmessage = () => got.push('h'); on(2); on(3); c.port2.postMessage(0);\
         setTimeout(() => L(got.join('')), 20);";
    assert_eq!(lines(js), ["1h23"]);
}

/// Neither a dead worker's port nor ports in ports in ports … do harm.
#[test]
fn ports_nobody_reads() {
    let js = "const w = worker('onmessage = () => close()'), c = new MessageChannel(); w.postMessage(0, [c.port2]);\
         let p = c.port1; w.postMessage(1); \
         for (let i = 0; i < 50; i++) { const d = new MessageChannel(); if (!i) w.postMessage(0, [d.port1]); \
           const e = new MessageChannel(); e.port1.postMessage(0, [p]); p = e.port2 }\
         const x = worker('onmessage = () => close()'); x.postMessage(0, [p]); L('on');";
    assert_eq!(lines(js), ["on"]);
}

#[test]
fn a_channel_reaches_workers() {
    let js = "const b = new BroadcastChannel('n'), other = new BroadcastChannel('m'); other.onmessage = () => L('other');\
         const code = `const c = new BroadcastChannel('n'); c.onmessage = (e) => { c.postMessage('got ' + e.data + e.origin); c.close(); close() }; postMessage(0)`;\
         const w = worker(code); w.onmessage = () => b.postMessage('hi '); b.onmessage = (e) => L(e.data);";
    assert_eq!(lines(js), ["got hi http://page.test"]);
    assert_eq!(lines_at("file:///x/index.html", js), ["got hi null"]);
}

/// Two channels of a page hear the messages of a worker in the order they were sent.
#[test]
fn channels_hear_in_order() {
    let js = "const got = []; for (const i of [0, 1]) new BroadcastChannel('o').onmessage = (e) => got.push(e.data);\
         worker(`const c = new BroadcastChannel('o'); for (const m of [1, 2, 3]) c.postMessage(m); postMessage('')`)\
         .onmessage = () => setTimeout(() => L(got.join('')), 50);";
    assert_eq!(lines(js), ["112233"]);
}
