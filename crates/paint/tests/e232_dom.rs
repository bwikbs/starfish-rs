//! E232: moving nodes with their state, documents that scripts parse, and corners of the DOM.
#![cfg(feature = "js")]

use starfish_paint::{DataLoader, PageMessage, Url};

fn run(html: &str, url: &str) -> Vec<String> {
    let base = Url::parse(url).unwrap();
    let load = || drop(starfish_paint::Page::load(html, &base, 800.0, DataLoader, Default::default()));
    let text = |m| match m {
        PageMessage::Console(_, text) | PageMessage::Error(text) => text,
    };
    starfish_paint::capture_console(load).1.into_iter().map(text).collect()
}

fn js(script: &str) -> Vec<String> {
    run(&format!("<!doctype html><body><script>{script}</script>"), "file:///x/a.html")
}

#[test]
fn a_moved_node_keeps_its_state() {
    let out = js("const log = [], tried = (f) => { try { f(); } catch (e) { log.push(e.name); } };
        document.body.insertAdjacentHTML('beforeend', '<div id=a><p id=m><input id=i></p></div><div id=b></div>');
        class Two extends HTMLElement { connectedCallback() { log.push('in'); } disconnectedCallback() { log.push('out'); } }
        customElements.define('x-two', Two);
        customElements.define('x-one', class extends Two { connectedMoveCallback() { log.push('moved'); } });
        m.append(document.createElement('x-one'), document.createElement('x-two'));
        i.focus(); i.onblur = () => log.push('blur'); b.moveBefore(m, null);
        log.push(document.activeElement === i, m.parentNode === b);
        tried(() => b.moveBefore(document.createElement('p'), null)); tried(() => m.moveBefore(b, null));
        tried(() => b.moveBefore(m, a)); tried(() => b.moveBefore(m)); b.append(m); log.push(document.activeElement === i);
        console.log(log.join());");
    let errors = "HierarchyRequestError,HierarchyRequestError,NotFoundError,TypeError";
    assert_eq!(out, [format!("in,in,moved,out,in,true,true,{errors},out,out,in,in,false").replace("out,out,in,in", "out,in,out,in")]);
}

#[test]
fn a_parsed_document_is_one_of_its_own() {
    let out = js("const of = (t, k) => new DOMParser().parseFromString(t, 'text/' + k), S = (n) => new XMLSerializer().serializeToString(n);
        const d = of('<base href=/b/><noscript><i></i></noscript><style>p{}</style>', 'html');
        console.log(d.URL, d.baseURI, d.compatMode, !!d.querySelector('noscript i'), d.styleSheets.length, d.body.isConnected);
        console.log(S(of('<!DOCTYPE r [<!ENTITY x \"<b>y</b>\">]><r>&x;</r>', 'xml').documentElement),
            ['xmlns:=\"u\"', 'xmlns:xmlns=\"u\"', 'z:a=\"u\"'].map((a) => of('<r ' + a + '/>', 'xml').querySelectorAll('parsererror').length));");
    assert_eq!(out, ["file:///x/a.html file:///b/ BackCompat true 1 true", "<r><b>y</b></r> 1,1,1"]);
}

#[test]
fn corners_of_the_dom() {
    let out = run(
        "<!doctype html><svg viewBox='0 0 1 1'></svg><p id=t></p><script>
        const a = document.createElement('a'), D = document.implementation, name = (f) => { try { return f(); } catch (e) { return e.name; } };
        const at = a.compareDocumentPosition(t), back = t.compareDocumentPosition(a);
        console.log(at + back, document.createElement('f:o').localName, D.createDocumentType('Qa', '', '').name,
            name(() => D.createDocumentType('a b', '', '')), name(() => a.append(document.createAttribute('x'))));
        console.log(document.querySelectorAll('[viewBox]').length, document.querySelector('p[id=t').id, name(() => a.matches('[')),
            addEventListener === EventTarget.prototype.addEventListener, Object.keys(window).includes('Node'), Object.getOwnPropertyDescriptor(window, 'dispatchEvent').writable);
        onload = () => console.log(document.querySelector(':target').id);
        const ran = [], [one, two] = ['1', '2'].map(() => document.createElement('script')), f = new DocumentFragment;
        one.text = 'two.text = \"ran.push(2)\"; ran.push(1)'; f.append(one, two); document.head.append(f); console.log(ran.join());
        </script>",
        "file:///x/a.html#t",
    );
    assert_eq!(out, ["72 f:o Qa InvalidCharacterError HierarchyRequestError", "1 t SyntaxError true false true", "2,1", "t"]);
}
