//! E230: declarative shadow roots, their markup, and the sheets of shadow trees.
#![cfg(feature = "js")]

use starfish_paint::{DataLoader, PageMessage, Url};

fn run(html: &str) -> Vec<String> {
    let base = Url::parse("file:///x/").unwrap();
    let load = || drop(starfish_paint::Page::load(html, &base, 800.0, DataLoader, Default::default()));
    let text = |m| match m {
        PageMessage::Console(_, text) | PageMessage::Error(text) => text,
    };
    starfish_paint::capture_console(load).1.into_iter().map(text).collect()
}

const ROOT: &str = "<template shadowrootmode=open shadowrootserializable shadowrootclonable><b>x</b></template>";

#[test]
fn only_some_markup_has_declarative_roots() {
    let js = "const d = document.createElement('div'), m = k.textContent, has = (n) => !!n.querySelector('p').shadowRoot;
        d.innerHTML = m; console.log(has(d)); d.setHTMLUnsafe(m); console.log(has(d));
        console.log(has(new DOMParser().parseFromString(m, 'text/html')), has(Document.parseHTMLUnsafe(m)));";
    let page = format!("<p id=h>{ROOT}</p><script type=x id=k><p>{ROOT}</p></script><script>console.log(has0 = !!h.shadowRoot); {js}</script>");
    assert_eq!(run(&page), ["true", "false", "true", "false true"]);
}

#[test]
fn roots_go_to_markup_and_clones() {
    let js = "const c = h.cloneNode(true), plain = document.createElement('div'); plain.attachShadow({ mode: 'open' });
        console.log(c.shadowRoot.innerHTML, c.innerHTML, c.getHTML({ serializableShadowRoots: true }));
        console.log(plain.cloneNode().shadowRoot, '[' + plain.getHTML({ serializableShadowRoots: true }) + ']', plain.getHTML({ shadowRoots: [plain.shadowRoot] }));
        const was = h.shadowRoot; console.log(h.attachShadow({ mode: 'open' }) === was, was.childNodes.length);
        try { h.attachShadow({ mode: 'open' }); } catch (e) { console.log(e.name); }";
    let all = "<template shadowrootmode=\"open\" shadowrootserializable=\"\" shadowrootclonable=\"\"><b>x</b></template>t";
    assert_eq!(
        run(&format!("<p id=h>{ROOT}t</p><script>{js}</script>")),
        [&format!("<b>x</b> t {all}"), "null [] <template shadowrootmode=\"open\"></template>", "true 0", "NotSupportedError"]
    );
}

#[test]
fn links_and_imports_are_of_their_tree() {
    let link = "<link rel=stylesheet href='data:text/css,i{color:lime}' onload=\"console.log('load', this.sheet.cssRules.length)\">";
    let import = "<style>@import 'data:text/css,i{font-size:30px;color:red}' layer(a); i { opacity: .5 }</style>";
    let js = "addEventListener('load', () => { const c = (e) => { const s = getComputedStyle(e); return s.color + s.fontSize + s.opacity; };
        console.log(c(h.shadowRoot.querySelector('i')), c(o)); });";
    let page = |head: &str| run(&format!("{head}<div id=h><template shadowrootmode=open>{link}{import}<i>t</i></template></div><i id=o>o</i><script>{js}</script>"));
    assert_eq!(page(""), ["load 1", "rgb(0, 255, 0)30px0.5 rgb(0, 0, 0)16px1"]);
    let none = page("<meta http-equiv=content-security-policy content=\"style-src 'none'\">");
    assert_eq!(none.last().unwrap(), "rgb(0, 0, 0)16px1 rgb(0, 0, 0)16px1");
}

#[test]
fn what_scripts_see_of_a_tree() {
    let html = "<div id=h style='position:relative'><template shadowrootmode=open><div id=r style='position:relative'><slot></slot></div>\
        <input type=radio name=a checked></template><i id=s>t</i></div><input type=radio name=a id=q>";
    let js = "const r = h.shadowRoot; q.checked = true; console.log(r.querySelector('input').checked, s.offsetParent === h);
        const b = (n) => { const g = document.createRange(); g.selectNodeContents(n); return g.getBoundingClientRect().width > 0; }; console.log(b(s));";
    assert_eq!(run(&format!("{html}<script>{js}</script>")), ["true true", "true"]);
}

#[test]
fn a_node_iterator_follows_removals() {
    let js = "const it = document.createNodeIterator(a, 4, (n) => n.data.trim() ? 2 : 1); let n = 0, x;
        while (x = it.nextNode()) { n++; x.remove(); } console.log(n, a.innerHTML, it.referenceNode.data, it.pointerBeforeReferenceNode);
        const at = document.createNodeIterator(a); at.nextNode(); at.nextNode(); at.previousNode(); a.firstChild.remove();
        console.log(at.referenceNode.data ?? at.referenceNode.localName);
        // Also once it is in another document.
        document.implementation.createHTMLDocument('').adoptNode(a); let m = 0; while (at.nextNode()) m++; console.log(m);";
    assert_eq!(run(&format!("<div id=a> <b>1</b> <b>2</b> </div><script>{js}</script>")), ["3 <b>1</b><b>2</b> 2 false", "b", "2"]);
}
