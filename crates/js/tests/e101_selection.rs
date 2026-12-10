//! E101-M2: the Selection API over `Document::selection`, `Range` mid-text
//! offsets and `selectionchange`.

use std::rc::Rc;

use starfish_dom::{DocSelection, Document, NodeId, Position};
use starfish_js::{ScriptOutcome, ScriptSession};
use starfish_net::{LoadError, Resource, ResourceLoader, Url};

struct NoFiles;

impl ResourceLoader for NoFiles {
    fn fetch(&self, url: &Url) -> Result<Resource, LoadError> {
        Err(LoadError::NotFound(url.clone()))
    }
}

const PAGE: &str = "<!doctype html><body><p id=p>hello <b id=b>big</b> world</p><p id=q>next</p>";

/// Run `script` on `PAGE` (`p`, `b`, `q`, `sel` and the text nodes `t1` `t2`
/// `t3` are in scope).
fn start(script: &str) -> (ScriptSession, ScriptOutcome) {
    let html = format!(
        "{PAGE}<script>var p = document.getElementById('p'), b = document.getElementById('b'),\
         q = document.getElementById('q'), sel = getSelection(),\
         t1 = p.firstChild, t2 = b.firstChild, t3 = p.lastChild;\n{script}</script>"
    );
    let base = Url::parse("http://h/index.html").unwrap();
    let doc = starfish_html::parse(&html);
    let (session, out) =
        ScriptSession::start(doc, &base, Rc::new(NoFiles), Rc::new(Vec::new()), 800.0);
    assert!(out.errors.is_empty(), "script errors: {:?}", out.errors);
    (session, out)
}

fn lines(script: &str) -> Vec<String> {
    start(script).1.console.into_iter().map(|m| m.text).collect()
}

fn by_id(doc: &Document, id: &str) -> NodeId {
    let mut ids = (0..doc.node_count()).map(NodeId::from_index);
    ids.find(|n| doc.get_attribute(*n, "id") == Some(id)).unwrap()
}

#[test]
fn an_empty_selection() {
    let out = lines(
        "console.log(sel === document.getSelection(), sel instanceof Selection, String(sel));\
         console.log(sel.anchorNode, sel.anchorOffset, sel.focusNode, sel.focusOffset,\
           sel.isCollapsed, sel.rangeCount, sel.type, sel.direction, '[' + sel + ']');\
         try { sel.getRangeAt(0) } catch (e) { console.log(e.name) }\
         try { sel.collapseToStart() } catch (e) { console.log(e.name) }\
         try { sel.extend(p, 0) } catch (e) { console.log(e.name) }",
    );
    assert_eq!(
        out,
        [
            "true true ",
            "null 0 null 0 true 0 None none []",
            "IndexSizeError",
            "InvalidStateError",
            "InvalidStateError"
        ]
    );
}

#[test]
fn collapse_extend_and_direction() {
    let out = lines(
        "sel.collapse(t1, 2);\
         console.log(sel.anchorNode === t1, sel.anchorOffset, sel.type, sel.rangeCount);\
         sel.extend(t3, 3);\
         console.log(sel.type, sel.direction, sel.toString(), sel.focusNode === t3, sel.focusOffset);\
         sel.extend(t1, 0);\
         console.log(sel.direction, sel.toString(), sel.anchorOffset, sel.focusOffset);\
         var r = sel.getRangeAt(0);\
         console.log(r.startContainer === t1, r.startOffset, r.endOffset, r === sel.getRangeAt(0));\
         sel.collapseToEnd();\
         console.log(sel.isCollapsed, sel.anchorNode === t1, sel.anchorOffset);\
         sel.setPosition(null); console.log(sel.type);\
         try { sel.collapse(t1, 99) } catch (e) { console.log(e.name) }\
         try { sel.collapse(document.doctype, 0) } catch (e) { console.log(e.name) }\
         sel.collapse(document.createElement('i'), 0); console.log(sel.rangeCount);",
    );
    assert_eq!(
        out,
        [
            "true 2 Caret 1",
            "Range forward llo big wo true 3",
            "backward he 2 0",
            "true 0 2 true",
            "true true 2",
            "None",
            "IndexSizeError",
            "InvalidNodeTypeError",
            "0",
        ]
    );
}

#[test]
fn set_base_and_extent_select_all_children_contains_node() {
    let out = lines(
        "sel.setBaseAndExtent(t3, 2, t1, 4);\
         console.log(sel.toString(), sel.direction, sel.anchorNode === t3, sel.focusOffset);\
         console.log(sel.containsNode(b), sel.containsNode(t2), sel.containsNode(t1),\
           sel.containsNode(t1, true), sel.containsNode(q, true));\
         sel.selectAllChildren(p);\
         console.log(sel.toString(), sel.anchorNode === p, sel.anchorOffset, sel.focusOffset);\
         try { sel.setBaseAndExtent(t1, 0, t1, 99) } catch (e) { console.log(e.name) }\
         try { sel.setBaseAndExtent(t1, 0) } catch (e) { console.log(e.name) }",
    );
    assert_eq!(
        out,
        [
            "o big w backward true 4",
            "true true false true false",
            "hello big world true 0 3",
            "IndexSizeError",
            "TypeError"
        ]
    );
}

#[test]
fn ranges_of_the_selection() {
    let out = lines(
        "var r = new Range(); r.setStart(t1, 1); r.setEnd(t2, 2);\
         sel.addRange(r);\
         console.log(sel.getRangeAt(0) === r, sel.toString(), sel.anchorOffset, sel.focusOffset);\
         r.setEnd(t3, 1);\
         console.log(sel.toString(), sel.focusNode === t3);\
         var other = document.createRange(); other.selectNode(q); sel.addRange(other);\
         console.log(sel.rangeCount, sel.getRangeAt(0) === r);\
         try { sel.removeRange(other) } catch (e) { console.log(e.name) }\
         sel.removeRange(r); console.log(sel.rangeCount);\
         r.setEnd(t3, 2); console.log(sel.rangeCount);\
         sel.addRange(r); sel.removeAllRanges(); console.log(sel.type);\
         sel.addRange(r); sel.empty(); console.log(sel.type);",
    );
    assert_eq!(
        out,
        ["true ello bi 1 2", "ello big  true", "1 true", "NotFoundError", "0", "0", "None", "None"]
    );
}

#[test]
fn delete_from_document_cuts_the_text_nodes() {
    let out = lines(
        "sel.setBaseAndExtent(t1, 3, t3, 3);\
         sel.deleteFromDocument();\
         console.log(p.innerHTML, sel.isCollapsed, sel.anchorNode === p, sel.anchorOffset);\
         sel.setBaseAndExtent(q.firstChild, 1, q.firstChild, 3); sel.deleteFromDocument();\
         console.log(q.textContent, sel.type);",
    );
    assert_eq!(out, ["helrld true true 1", "nt Caret"]);
}

#[test]
fn range_text_offsets() {
    let out = lines(
        "var r = document.createRange(); r.setStart(t1, 4); r.setEnd(t1, 6);\
         console.log('[' + r.toString() + ']', r.startOffset, r.endOffset, r.collapsed);\
         r.setEnd(t3, 2); console.log('[' + r + ']');\
         r.setStart(t3, 4); console.log(r.collapsed, r.endContainer === t3, r.endOffset);\
         var c = r.cloneRange(); c.setStart(p, 0);\
         console.log('[' + c + ']', r.startOffset, c !== r);\
         try { r.setStart(t1, 7) } catch (e) { console.log(e.name) }\
         try { r.setEnd(document.doctype, 0) } catch (e) { console.log(e.name) }\
         var e = document.createTextNode('a😀b'); q.appendChild(e);\
         r.setStart(e, 1); r.setEnd(e, 3); console.log(r.toString() === '😀');",
    );
    assert_eq!(
        out,
        [
            "[o ] 4 6 false",
            "[o big w]",
            "true true 4",
            "[hello big wor] 4 true",
            "IndexSizeError",
            "InvalidNodeTypeError",
            "true"
        ]
    );
}

#[test]
fn selectionchange_is_queued_once_per_task() {
    let out = lines(
        "var n = 0; document.addEventListener('selectionchange', function (e) {\
           console.log('change', ++n, e.target === document, sel.toString()) });\
         document.onselectionchange = function () { console.log('handler') };\
         sel.collapse(t1, 0); sel.extend(t1, 5); sel.extend(t1, 5);\
         console.log('sync', n);\
         setTimeout(function () { sel.extend(t1, 5); sel.removeAllRanges(); }, 10);",
    );
    assert_eq!(out, ["sync 0", "change 1 true hello", "handler", "change 2 true ", "handler"]);
}

#[test]
fn the_host_and_scripts_share_the_selection() {
    let (session, _) = start("sel.setBaseAndExtent(t3, 3, t2, 1);");
    let (b, p) = {
        let doc = session.document();
        (by_id(&doc, "b"), by_id(&doc, "p"))
    };
    let (t2, t3) = {
        let doc = session.document();
        (doc.first_child(b).unwrap(), doc.last_child(p).unwrap())
    };
    let at = |node, offset| Position { node, offset };
    assert_eq!(
        session.document().selection(),
        Some(DocSelection { anchor: at(t3, 3), focus: at(t2, 1) })
    );
    assert_eq!(session.document().selected_text(), "ig wo");
    // The host moves it (a drag): scripts read the new one, through the same
    // Range object.
    let (mut session, _) = start(
        "sel.collapse(t1, 0); var r = sel.getRangeAt(0);\
         document.addEventListener('click', function () {\
           console.log(sel.toString(), sel.direction, r === sel.getRangeAt(0), r.endOffset) });",
    );
    let (p, t1) = {
        let doc = session.document();
        let p = by_id(&doc, "p");
        (p, doc.first_child(p).unwrap())
    };
    session
        .document_mut()
        .set_selection(Some(DocSelection { anchor: at(t1, 5), focus: at(t1, 1) }));
    let out = session.dispatch_event(p, "click");
    assert_eq!(out.console[0].text, "ello backward true 5");
}
