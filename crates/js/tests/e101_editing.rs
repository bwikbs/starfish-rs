//! E101-M4: `contentEditable` / `isContentEditable` / `designMode` and
//! `document.execCommand` — the script side of `contenteditable`.

use std::rc::Rc;

use starfish_dom::{DocSelection, Document, NodeId, Position};
use starfish_js::ScriptSession;
use starfish_net::{LoadError, Resource, ResourceLoader, Url};

struct NoFiles;

impl ResourceLoader for NoFiles {
    fn fetch(&self, url: &Url) -> Result<Resource, LoadError> {
        Err(LoadError::NotFound(url.clone()))
    }
}

/// Run a page whose script reports into `data-*` attributes of `<body>`.
fn run(html: &str) -> ScriptSession {
    let base = Url::parse("http://h/index.html").unwrap();
    let doc = starfish_html::parse(html);
    let (session, out) =
        ScriptSession::start(doc, &base, Rc::new(NoFiles), Rc::new(Vec::new()), 800.0);
    assert!(out.errors.is_empty(), "{:?}", out.errors);
    session
}

fn by_id(doc: &Document, id: &str) -> NodeId {
    let mut ids = (0..doc.node_count()).map(NodeId::from_index);
    ids.find(|n| doc.get_attribute(*n, "id") == Some(id))
        .unwrap()
}

fn body_attr(session: &ScriptSession, name: &str) -> String {
    let doc = session.document();
    let mut ids = (0..doc.node_count()).map(NodeId::from_index);
    let body = ids.find(|n| doc.tag_name(*n) == Some("body")).unwrap();
    doc.get_attribute(body, name)
        .unwrap_or("(none)")
        .to_string()
}

#[test]
fn content_editable_reflects_the_attribute_and_inherits() {
    let session = run(
        "<body><div id=h contenteditable><p id=p>x</p><p id=n contenteditable=FALSE><b id=b>y</b></p></div>\
         <i id=i></i><script>var $ = function (id) { return document.getElementById(id) };\
         var out = ['h', 'p', 'n', 'b', 'i'].map(function (id) {\
           return $(id).contentEditable + '/' + $(id).isContentEditable });\
         $('i').contentEditable = 'plaintext-only'; out.push($('i').getAttribute('contenteditable'));\
         $('i').contentEditable = 'inherit'; out.push($('i').hasAttribute('contenteditable'));\
         try { $('i').contentEditable = 'maybe' } catch (e) { out.push(e.name) }\
         out.push(document.designMode); document.designMode = 'ON';\
         out.push(document.designMode + '/' + $('b').isContentEditable);\
         document.body.setAttribute('data-out', out.join(' '))</script>",
    );
    let want = "true/true inherit/true false/false inherit/false inherit/false \
                plaintext-only false SyntaxError off on/true";
    assert_eq!(body_attr(&session, "data-out"), want);
}

const EDITOR: &str = "<body><div id=h contenteditable>abcdef</div><p id=o>out</p><script>\
    var h = document.getElementById('h'), log = [];\
    h.addEventListener('beforeinput', function () { log.push('beforeinput') });\
    document.addEventListener('input', function (e) {\
      log.push(e.type + ':' + e.inputType + ':' + e.data + ':' + (e.target === h)) });\
    function run(name, value) {\
      var ok = document.execCommand(name, false, value);\
      document.body.setAttribute('data-out', ok + ' ' + h.innerHTML + ' ' + log.join());\
      log = [] }\
    document.body.onclick = function (e) { run.apply(null, e.target.title.split('=')) }\
    </script>";

/// Select `from..to` of the first text node of `#h` and run the command
/// `title` (`name=value`) from a click handler. Returns `data-out`.
fn exec(session: &mut ScriptSession, range: Option<(u32, u32)>, title: &str) -> String {
    let h = by_id(&session.document(), "h");
    {
        let mut doc = session.document_mut();
        let node = doc.first_child(h).unwrap();
        let at = |offset| Position { node, offset };
        doc.set_selection(range.map(|(a, f)| DocSelection {
            anchor: at(a),
            focus: at(f),
        }));
        doc.set_attribute(h, "title", title);
    }
    let out = session.dispatch_event(h, "click");
    assert!(out.errors.is_empty(), "{:?}", out.errors);
    body_attr(session, "data-out")
}

#[test]
fn exec_command_edits_at_the_selection_and_fires_input_only() {
    let mut session = run(EDITOR);
    let out = exec(&mut session, Some((2, 2)), "insertText=XY");
    assert_eq!(out, "true abXYcdef input:insertText:XY:true");
    let caret = session.document().selection().unwrap();
    assert_eq!((caret.anchor, caret.focus.offset), (caret.focus, 4));
    // The caret the command left is where the next one acts.
    let h = by_id(&session.document(), "h");
    session.document_mut().set_attribute(h, "title", "delete");
    session.dispatch_event(h, "click");
    assert_eq!(
        body_attr(&session, "data-out"),
        "true abXcdef input:deleteContentBackward:null:true"
    );
    assert_eq!(
        exec(&mut session, Some((1, 3)), "forwardDelete"),
        "true acdef input:deleteContentForward:null:true"
    );
    assert_eq!(
        exec(&mut session, Some((1, 3)), "bold"),
        "true a<b>cd</b>ef input:formatBold:null:true"
    );
    assert_eq!(session.document().selected_text(), "cd");
    assert_eq!(
        exec(&mut session, Some((1, 1)), "insertParagraph"),
        "true <div>a</div><div><b>cd</b>ef</div> input:insertParagraph:null:true"
    );
    // Unknown commands, and commands with nothing editable selected.
    assert!(exec(&mut session, Some((0, 0)), "fontName=serif").starts_with("false "));
    assert!(exec(&mut session, None, "insertText=z").starts_with("false "));
}

#[test]
fn query_commands_and_select_all() {
    let session = run("<body><div id=h contenteditable>ab<b>cd</b></div><script>\
         var h = document.getElementById('h'), q = function (f, c) { return document[f](c) };\
         var out = [q('queryCommandSupported', 'BOLD'), q('queryCommandSupported', 'fontName'),\
           q('queryCommandEnabled', 'bold'), q('queryCommandState', 'bold')];\
         h.focus();\
         out.push(q('queryCommandEnabled', 'bold'), document.execCommand('insertText', false, 'x'),\
           h.innerHTML, document.execCommand('selectAll'));\
         document.body.setAttribute('data-out', out.join(' '))</script>");
    assert_eq!(
        body_attr(&session, "data-out"),
        "true false false false true true xab<b>cd</b> true"
    );
    let (doc, h) = (session.document(), by_id(&session.document(), "h"));
    let sel = doc.selection().unwrap();
    // (E157-M7: from the first to the last place of the caret.)
    let (first, bold) = (doc.children(h)[0], doc.children(h)[1]);
    let last = doc.children(bold)[0];
    let want = (Position { node: first, offset: 0 }, Position { node: last, offset: 2 });
    assert_eq!((sel.anchor, sel.focus), want);
}

// E101-M6
#[test]
fn select_value_and_selected_index_follow_the_selected_option() {
    let session = run(
        "<body><select id=s><option value=a>A<option>B<option value=c selected>C</select>\
         <select id=e></select><select id=n><option>x<option>y</select>\
         <script>const s = document.getElementById('s'), o = s.options, r = [];\
         r.push(s.value, s.selectedIndex, s.length, o[2].selected, o[0].selected);\
         s.selectedIndex = 1; r.push(s.value, o[2].selected);\
         s.value = 'a'; r.push(s.selectedIndex, s.selectedOptions.length);\
         o[2].selected = true; r.push(s.value);\
         /* E114-M2: no match selects none */ s.value = 'zz'; r.push(s.selectedIndex, s.value === '');\
         const e = document.getElementById('e'), n = document.getElementById('n');\
         r.push(e.value === '', e.selectedIndex, n.value, n.selectedIndex);\
         document.body.setAttribute('data-r', r.join(','));</script>",
    );
    assert_eq!(
        body_attr(&session, "data-r"),
        "c,2,3,true,false,B,false,0,1,c,-1,true,true,-1,x,0"
    );
}
