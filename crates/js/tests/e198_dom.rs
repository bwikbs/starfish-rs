//! E198: small differences from the DOM and XHR standards.

use starfish_net::{LocalLoader, Url};

/// The console lines of `js` in a page of `html`.
fn run(html: &str, js: &str) -> Vec<String> {
    let mut doc = starfish_html::parse(&format!("{html}<script>{js}</script>"));
    let base = Url::parse("file:///x/").unwrap();
    let out = starfish_js::run_scripts(&mut doc, &base, &LocalLoader, Default::default(), 800.0);
    assert!(out.errors.is_empty(), "{:?}", out.errors);
    out.console.iter().map(|m| m.text.clone()).collect()
}

#[test]
fn a_node_knows_the_document_it_belongs_to() {
    let js = "const d = document.implementation.createHTMLDocument(''), a = d.createElement('a'), b = document.createElement('b');\
        const o = (n) => n.ownerDocument === d ? 'made' : n.ownerDocument === document ? 'page' : '?';\
        const out = [o(a), o(b), o(a.cloneNode())];\
        document.body.append(a); out.push(o(a)); a.remove(); out.push(o(a));\
        d.adoptNode(b); out.push(o(b)); b.append(a); out.push(o(a)); a.remove(); out.push(o(a), o(document.importNode(b)));\
        out.push(d.URL, d.documentURI, d.charset, d.location, d.title === '' && d.querySelector('title').childNodes.length);\
        out.push(document.URL, document.implementation instanceof DOMImplementation, document.implementation === document.implementation);\
        console.log(out.join());";
    let expected = "made,page,made,page,page,made,made,made,page,about:blank,about:blank,UTF-8,,1,file:///x/,true,true";
    assert_eq!(run("<!DOCTYPE html><body>", js), [expected]);
}

#[test]
fn records_of_moves_within_a_parent() {
    let js = "const p = document.querySelector('p'), [a, b] = p.children, seen = new MutationObserver(() => {});\
        seen.observe(p, { childList: true });\
        const n = (l) => [...l].map((x) => x.data || x.id).join('+');\
        const say = () => console.log(seen.takeRecords().map((r) => '-' + n(r.removedNodes) + ' +' + n(r.addedNodes)).join());\
        p.replaceChild(b, a); say(); p.replaceChild(b, b); say();\
        p.append('1', '2', '3'); say(); p.normalize(); say();\
        try { p.removeChild(document.head); } catch (e) { console.log(e.name); }";
    let expected = ["-b +,-a +b", "-b +,- +b", "- +1+2+3", "-2 +,-3 +", "NotFoundError"];
    assert_eq!(run("<!DOCTYPE html><p><i id=a></i><i id=b></i></p>", js), expected);
}

#[test]
fn what_cannot_be_done_throws() {
    let js = "const why = (f) => { try { f(); return 'ok'; } catch (e) { return e.name; } };\
        const lone = document.createElement('i'), html = document.documentElement;\
        console.log([() => lone.insertAdjacentHTML('bar', ''), () => lone.insertAdjacentHTML('afterend', ''),\
          () => html.insertAdjacentHTML('beforebegin', 'x'), () => lone.insertAdjacentHTML('beforeend', '<b>'),\
          () => document.addEventListener('x', null, { signal: null }), () => ProgressEvent.prototype.loaded].map(why).join());\
        lone.innerHTML = null; console.log(lone.innerHTML === '');";
    let expected = ["SyntaxError,NoModificationAllowedError,NoModificationAllowedError,ok,TypeError,TypeError", "true"];
    assert_eq!(run("<!DOCTYPE html><body>", js), expected);
}

#[test]
fn json_has_lone_surrogates() {
    let js = r#"const code = (s) => [...JSON.parse(s)].map((c) => c.codePointAt(0).toString(16)).join('+');
        console.log(code('"\\ud83c"'), code('"a\\uDF20\\ud83c\\udf20"'), code('"\\\\ud83c"').length, code('"' + String.fromCharCode(0xd83c) + '"'));
        console.log(['"\\ud83"', '\\ud83c', '"\\x"'].map((s) => { try { return code(s); } catch (e) { return e.name; } }).join());"#;
    assert_eq!(run("<body>", js), ["d83c 61+df20+1f320 17 d83c", "SyntaxError,SyntaxError,SyntaxError"]);
}

#[test]
fn a_document_of_xml_has_its_own_markup_and_cdata() {
    let js = "const why = (f) => { try { return f(); } catch (e) { return e.name; } };\
        const d = new DOMParser().parseFromString('<r xmlns:p=\"u\"><a/></r>', 'text/xml'), a = d.querySelector('a');\
        a.innerHTML = '<p:b/>t<c/>'; console.log(a.innerHTML, a.firstChild.namespaceURI);\
        console.log(why(() => { a.innerHTML = '<b>'; }), why(() => { a.innerHTML = '</x><x>'; }), a.childNodes.length);\
        const c = d.createCDATASection('<&'); a.replaceChildren('', c, 'x', 'y'); a.normalize();\
        console.log(c.nodeType, c.nodeName, c instanceof CDATASection, a.childNodes.length, a.cloneNode(true).textContent, c.cloneNode().nodeType, a.outerHTML);\
        const lone = d.createElement('A'); lone.innerHTML = '<B/>'; console.log(lone.tagName, lone.innerHTML);\
        console.log(why(() => d.createCDATASection(']]>')), why(() => document.createCDATASection('')));";
    let expected = [
        "<p:b xmlns:p=\"u\"/>t<c/> u",
        "SyntaxError SyntaxError 3",
        "4 #cdata-section true 2 <&xy 4 <a><![CDATA[<&]]>xy</a>",
        "A <B/>",
        "InvalidCharacterError NotSupportedError",
    ];
    assert_eq!(run("<body>", js), expected);
}
