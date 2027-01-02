//! E146: nodes that move between documents, and what the shortcuts of large
//! pages (the index of ids, the kept child lists, the styles after a change of
//! the focus) must still answer.

use std::rc::Rc;

use starfish_js::run_scripts;
use starfish_net::{RouterLoader, Url};

/// The console lines of `js` run after `body`.
fn run(body: &str, js: &str) -> Vec<String> {
    let html = format!("<!DOCTYPE html><body>{body}<script>{js}</script>");
    let mut doc = starfish_html::parse(&html);
    let base = Url::parse("http://page.test/index.html").unwrap();
    let css = starfish_css::parse_stylesheet(
        "input:focus { color: red } .big { height: 90px } \
         #u { counter-reset: k } #u li { float: left } \
         #u li::before { counter-increment: k 1000; content: counter(k) }",
    );
    let out = run_scripts(&mut doc, &base, &RouterLoader::new(), Rc::new(vec![css]), 800.0);
    assert!(out.errors.is_empty(), "{:?}", out.errors);
    out.console.into_iter().map(|m| m.text).collect()
}

const TRY: &str = "const t = (f) => { try { return String(f()); } catch (e) { return e.name; } };";

/// E146-M1: a parent and then its child into the document of a frame; then the
/// frame goes, and what is left of it is refused, not read in another document.
#[test]
fn nodes_of_a_frame_that_is_gone_are_refused() {
    let js = format!(
        "{TRY} onload = () => {{\
           const f = document.querySelector('iframe'), d = f.contentDocument, b = d.body;\
           for (let i = 0; i < 300; i++) b.append(d.createElement('i'));\
           const p = document.createElement('p'), c = p.appendChild(document.createElement('b'));\
           b.append(p); b.append(c);\
           console.log(p.isConnected, c.parentNode === b, p.childNodes.length);\
           const last = b.appendChild(d.createElement('u'));\
           const w = d.createNodeIterator(b);\
           const it = document.createNodeIterator(b);\
           console.log(it.nextNode() === b, it.nextNode().localName, last.isEqualNode(c));\
           console.log(document.createElement('u').isEqualNode(last));\
           f.remove(); setTimeout(() => {{\
           const m = document.body, r = m.firstChild;\
           console.log(t(() => m.append(last)), t(() => m.insertBefore(last, r)),\
             t(() => r.replaceWith(last)), t(() => m.replaceChild(last, r)), \
               t(() => document.adoptNode(last)));\
           console.log(m.firstChild === r, last.parentNode === b); }}, 9);\
         }};"
    );
    assert_eq!(
        run("<p>one</p><iframe></iframe>", &js),
        [
            "true true 0",
            "true i false",
            "true",
            "TypeError TypeError TypeError TypeError TypeError",
            "true true",
        ]
    );
}

/// E146-M1: an argument's `toString` moves the node given before it.
#[test]
fn strings_are_made_before_nodes_are_taken() {
    let js = "onload = () => {\
        const d = document.querySelector('iframe').contentDocument, \
          n = document.createElement('b');\
        const a = document.querySelector('p');\
        a.append(n, { toString() { d.body.append(n); return 'x'; } }, 'y');\
        console.log(a.innerHTML, d.body.childNodes.length); };";
    assert_eq!(run("<p></p><iframe></iframe>", js), ["<b></b>xy 0"]);
}

/// E146-M2
#[test]
fn ids_are_found_as_they_are_now() {
    let js = "const g = (i) => { const e = document.getElementById(i); return e && e.localName; };\
        const q = (s) => [...document.querySelectorAll(s)].map((e) => e.localName).join();\
        console.log(g('a'), g('b'), g(''), q('#a'));\
        const i = document.createElement('i'); i.id = 'a'; console.log(g('a'));\
        document.body.prepend(i); console.log(g('a'), q('#a'));\
        i.id = 'c'; console.log(g('a'), g('c')); i.removeAttribute('id'); console.log(g('c'));\
        i.setAttribute('id', 'b'); console.log(g('b'), document.querySelector('#b') === i);\
        i.remove(); console.log(g('b'), i.matches('#b'));\
        i.innerHTML = '<s id=z></s>'; console.log(g('z')); document.body.append(i); \
          console.log(g('z'));\
        const f = document.createDocumentFragment(); f.append(document.createElement('u'));\
        f.firstChild.id = 'z'; console.log(f.getElementById('z').localName, g('z'), \
          f.querySelector('#z').localName);\
        const r = document.querySelector('p').attachShadow({ mode: 'open' }); \
          r.innerHTML = '<q id=h></q>';\
        console.log(g('h'), r.getElementById('h').localName);\
        document.querySelector('p').name = 'a'; console.log(q('#a'));";
    assert_eq!(
        run("<p id=a></p><div><b id=a></b><em name=b></em></div>", js),
        [
            "p null null p,b", "p", "i i,p,b", "p i", "null", "i true", "null true", "null", "s",
            "u s u", "null q", "p,b",
        ]
    );
}

/// E146-M2, M8: the lists are live, and the same objects.
#[test]
fn child_lists_follow_the_tree() {
    let js = "const d = document.querySelector('div');\
        for (let i = 0; i < 20; i++) d.append(i % 2 ? 'x' : document.createElement('b'));\
        const n = d.childNodes, c = d.children;\
        console.log(n === d.childNodes, c === d.children, n === c, n.length, c.length);\
        d.children[1].className = 'k'; console.log(c === d.children);\
        d.append(document.createElement('i')); console.log(d.childNodes.length, d.children.length);\
        d.lastChild.remove(); console.log(d.children.length, d.lastElementChild.localName);\
        d.insertBefore(d.lastElementChild, d.firstChild);\
        console.log(d.children[0] === d.firstElementChild, d.children.length);\
        d.innerHTML = ''; console.log(d.childNodes.length, d.firstElementChild);\
        const l = document.getElementsByTagName('b'), k = document.getElementsByClassName('k');\
        d.innerHTML = '<b></b><b></b>'; console.log(l.length, k.length);\
        l[1].className = 'k'; console.log(l.length, k.length, k[0] === l[1]);\
        l[0].remove(); console.log(l.length);\
        d.innerHTML = '<svg><g></g></svg>'; console.log(d.childNodes[0].localName);";
    assert_eq!(
        run("<div></div>", js),
        [
            "true true false 20 10", "true", "21 11", "10 b", "true 10", "0 null", "2 0",
            "2 1 true", "1", "svg",
        ]
    );
}

/// E146-M8: what `children`, `childNodes`, `querySelectorAll()` and the others are
/// (as Chrome 159 answers the same questions).
#[test]
fn lists_are_collections_and_not_arrays() {
    let js = format!(
        "'use strict'; {TRY} const r = document.querySelector('div'), c = r.children, \
        k = r.childNodes, q = r.querySelectorAll('p'), f = document.forms[0], \
        s = document.querySelector('select'), L = (e) => e && (e.id || e.localName);\
        console.log([c, k, q, s.options].some(Array.isArray), [c, k, f.elements, f.elements.rr]\
          .map((l) => Object.prototype.toString.call(l).slice(8, -1)).join());\
        const u = document.createElement('u'); r.append(u);\
        console.log(c.length, k.length, q.length, c[3] === u, c[4], c.item(9), 3 in c, 4 in c);\
        u.remove(); console.log(c.length, k.length, Object.getOwnPropertyNames(c).join(), \
          Object.keys(c).join());\
        console.log(L(c.x), L(c.nm), L(c.namedItem('x')), k.x, 'x' in c, typeof k.namedItem);\
        c.foo = 1; k.foo = 2; console.log(c.foo, k.foo, delete c.foo, c.foo);\
        console.log(t(() => c[0] = 1), t(() => c.x = 1), t(() => c.length = 0), \
          t(() => delete c[0]),\
          t(() => Object.freeze(c)), t(() => Array.prototype.sort.call(c, () => 1)), \
          t(() => HTMLCollection.prototype.item.call({{}}, 0)), t(() => c.item()));\
        const d = document.createElement('div'), seen = [];\
        d.innerHTML = '<a></a><b></b><i></i><u></u>';\
        for (const e of d.children) {{ seen.push(L(e)); e.remove(); }}\
        console.log(seen.join(), d.children.length, d.childNodes === d.childNodes);\
        k.forEach(function (e, i, l) {{ seen.push(i + this.z + (l === k)); }}, {{ z: '-' }});\
        console.log(seen.slice(2).join(), [...k.entries()].map((e) => e[0]).join(), [...q].length);\
        const a = Array.isArray(c) ? c : Array.from(c); a.sort(() => -1); console.log(a.length);\
        console.log(f.elements.rr.value, f.elements.rr.length, f.rr === f.elements.rr);\
        s.options.length = 3; s.options[1] = new Option('new'); console.log(s.options.length, \
          s.options[1].text, L(HTMLCollection.prototype.item.call(s.options, 0)));\
        const at = s.selectedOptions; s.selectedIndex = -1; console.log(at.length);\
        onload = () => {{ const o = document.querySelector('iframe').contentDocument; \
          r.append('end'); o.body.append(r); \
          console.log(r.children === c, c.length, L(c[1]), k.length);\
          r.append(o.createElement('hr')); console.log(c.length, L(c[3]));\
          document.querySelector('iframe').remove(); setTimeout(() => {{ r.firstChild.remove(); \
            console.log(r.children === c, c.length, L(c[0]), k.length); }}, 9); }};"
    );
    let body = "<div><p>1</p><p id=x>2</p><p name=nm>3</p>t</div><form><input name=rr type=radio \
        value=a><input name=rr type=radio value=b checked></form><select><option>1</select>\
        <iframe></iframe>";
    let error = "TypeError";
    assert_eq!(
        run(body, &js),
        [
            "false HTMLCollection,NodeList,HTMLFormControlsCollection,RadioNodeList",
            "4 5 3 true undefined null true false",
            "3 4 0,1,2,x,nm 0,1,2",
            "x p x undefined true undefined",
            "1 2 true undefined",
            &[error; 8].join(" "),
            "a,i 2 true",
            "0-true,1-true,2-true,3-true 0,1,2,3 3",
            "3",
            "b 2 true",
            "3 new option",
            "0",
            "true 3 x 5",
            "4 hr",
            "true 3 x 5",
        ]
    );
}

/// E146-M2
#[test]
fn positions_are_compared_along_the_tree() {
    let js = "const all = [...document.querySelectorAll('main, main *')], bits = [];\
        for (const a of all) for (const b of all) bits.push(a.compareDocumentPosition(b));\
        const want = all.flatMap((a, i) => all.map((b, j) => i === j ? 0 : a.contains(b) ? 20\
          : b.contains(a) ? 10 : j < i ? 2 : 4));\
        console.log(String(bits) === String(want), bits.length);\
        const h = document.querySelector('p'), r = h.attachShadow({ mode: 'open' });\
        r.innerHTML = '<a></a><b></b>';\
        console.log(r.firstChild.compareDocumentPosition(r.lastChild), \
          r.firstChild.compareDocumentPosition(all[3]), h.compareDocumentPosition(r), \
          r.compareDocumentPosition(all[7]), all[7].compareDocumentPosition(r));";
    let body = "<main><p>a<b></b><i><u></u></i></p><div><s></s>x<em></em></div></main>";
    assert_eq!(run(body, js), ["true 64", "4 35 37 35 37"]);
}

/// E146-M3: with the node changes of the same moment.
#[test]
fn the_focus_restyles_what_it_reaches() {
    let js = "const [a, b] = document.querySelectorAll('input'), \
      c = (e) => getComputedStyle(e).color;\
        const r = 'rgb(255, 0, 0)'; const s = () => [a, b].map((e) => c(e) === r).join();\
        console.log(s()); a.focus(); console.log(s());\
        b.focus(); b.className = 'big'; console.log(s(), b.offsetHeight > 80, a.offsetHeight > 80);\
        document.body.prepend(b); console.log(s()); b.focus(); b.remove(); console.log(s());";
    let got = run("<input><p>x</p><input>", js);
    assert_eq!(got[..3], ["false,false", "true,false", "false,true true false"]);
    assert_eq!(got.len(), 5);
}

/// E146-M7: what a change means to boxes and styles that no box or selector tells.
#[test]
fn boxes_and_styles_follow_what_is_read_behind_them() {
    let js = "const g = (i) => document.getElementById(i), s = g('s'), w = () => s.offsetWidth;\
        const a = w(); s.add(new Option('a much longer option')); const b = w();\
        s.remove(1); const c = w(); s.options[0].text = 'a much longer option'; const d = w();\
        s.textContent = ''; console.log(a < b, a === c, b === d, w() < a);\
        const t = g('t');\
        const c1 = g('c').offsetWidth; g('c').colSpan = 2; console.log(g('c').offsetWidth > c1);\
        const kind = () => [...g('d').children].map((e) => getComputedStyle(e).display).join();\
        console.log(kind()); g('d').append(g('d').firstChild); console.log(kind());\
        const u = g('u'), first = () => u.firstChild.offsetWidth; const one = first();\
        u.append(u.firstChild); console.log(first() === one, u.lastChild.offsetWidth > one);\
        const r = document.documentElement, e = g('e'), at = e.offsetHeight;\
        r.style.display = 'none'; e.offsetHeight; e.lastChild.remove();\
        console.log(at > 0, e.offsetHeight < at);";
    let body = "<select id=s><option>x</select><table id=t><tr><td>aa<td>bb<tr><td id=c>c</table>\
        <details id=d><summary>1</summary><summary>2</summary></details>\
        <ul id=u><li>a</li><li>b</li><li>c</li><li>d</li><li>e</li><li>f</li><li>g</li>\
        <li>h</li><li>i</li><li>j</li></ul><div id=e><p>1</p><p>2</p></div>";
    assert_eq!(
        run(body, js),
        [
            "true true true true", "true", "list-item,block", "list-item,block", "true true",
            "true true",
        ]
    );
}

/// E146-M4: the state of an event is not to be seen, its members are.
#[test]
fn an_event_has_its_state_and_token_lists_their_words() {
    let js = "const e = new CustomEvent('x', { bubbles: true, detail: 3 });\
        console.log(Object.keys(e), e instanceof CustomEvent, e.type, e.bubbles, e.cancelable, \
          e.detail,\
          e.isTrusted, e.eventPhase, e.target, e.composedPath().length);\
        class E extends Event {} console.log(new E('y') instanceof E, new E('y').type);\
        const p = document.querySelector('p'); p.className = ' a b\\ta  c '; const l = p.classList;\
        console.log([...l].join('+'), l.length, l.contains('b')); l.toggle('b'); l.add('d', 'a');\
        console.log(p.className);\
        const t = document.createElement('table'); for (let i = 0; i < 3; \
          i++) t.insertRow().insertCell();\
        console.log(t.rows.length, t.innerHTML.length, t.tBodies.length, t.rows[1].cells.length);\
        console.log(t.rows['01'], t.rows[-1], t.rows['1'].rowIndex, '2' in t.rows, '3' in t.rows);";
    assert_eq!(
        run("<p></p>", js),
        [
            "isTrusted true x true false 3 false 0 null 0",
            "true y",
            "a+b+c 3 true",
            "a c d",
            "3 69 1 1",
            "undefined undefined 1 true false",
        ]
    );
}

/// E153-M1: the names of a list are read once, no script sees what is behind a list, one in
/// a circle of prototypes is an error, and one a page wrote to is kept.
#[test]
fn lists_know_their_names_and_keep_to_themselves() {
    let js = "const T = (f) => { try { return f(); } catch (e) { return e.name; } };\
        const d = document.querySelector('div'), c = d.children;\
        const names = () => Object.getOwnPropertyNames(c).join();\
        console.log(names(), 'q' in c, c.item2);\
        c[1].id = 'q'; console.log(names(), c.q === c[1], c.b);\
        c[0].remove(); console.log(names(), c.q === c[0]);\
        const seen = []; for (const k in c) seen.push(k); console.log(seen.slice(0, 4).join());\
        const p = new Proxy({}, { get(t, k) { seen.push(typeof k); } });\
        seen.length = 0; console.log(T(() => HTMLCollection.prototype.item.call(p, 0)), seen.length,\
          T(() => HTMLCollection.prototype.item.call(new Proxy(c, {}), 0)));\
        Object.prototype.isExtensible = (t) => { seen.push(t); return true; };\
        Object.isExtensible(c); delete Object.prototype.isExtensible; console.log(seen.length);\
        const l = document.createElement('p').childNodes; Object.setPrototypeOf(l, l);\
        console.log(T(() => l.foo), T(() => 'foo' in l), l.length);\
        d.childNodes.mine = 1; for (let i = 0; i < 3000; i++) document.createElement('i').children;\
        console.log(d.childNodes.mine, d.children === c);";
    let body = "<div><b id=a name=b></b><b name=item2></b><b id=a></b></div>";
    assert_eq!(
        run(body, js),
        [
            "0,1,2,a,b,item2 false [object HTMLElement]",
            "0,1,2,a,b,q,item2 true [object HTMLElement]",
            "0,1,q,item2,a true",
            "0,1,item,namedItem",
            "TypeError 0 TypeError",
            "0",
            "RangeError RangeError 0",
            "1 true",
        ]
    );
}
