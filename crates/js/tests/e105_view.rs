//! E105-M3b: the window as scripts see it, while a host moves and resizes it.

use std::rc::Rc;

use starfish_js::{HostRequest, ScriptSession};
use starfish_net::{LocalLoader, Url};
use starfish_style::{ColorScheme, MediaPrefs, Viewport};

fn window(width: f32, height: f32) -> Viewport {
    Viewport::new(width, MediaPrefs { height: Some(height), ..MediaPrefs::default() })
}

/// A live page in a window of 400 × 300, and what its scripts logged.
fn start(html: &str) -> (ScriptSession, Vec<String>) {
    let base = Url::parse("file:///x/index.html").unwrap();
    let doc = starfish_html::parse(&format!("<!DOCTYPE html><body style='margin:0'>{html}"));
    let sheets = Rc::new(Vec::new());
    let (session, out) =
        ScriptSession::start_realtime(doc, &base, Rc::new(LocalLoader), sheets, window(400.0, 300.0));
    assert!(out.errors.is_empty(), "{:?}", out.errors);
    (session, out.console.into_iter().map(|m| m.text).collect())
}

/// The host's next frame.
fn frame(s: &mut ScriptSession, vp: Viewport, scroll: f32, page: f32) -> Vec<String> {
    let mut out = s.set_view(vp, (0.0, scroll), Some(page));
    let next = s.advance(16.0);
    out.console.extend(next.console);
    out.errors.extend(next.errors);
    assert!(out.errors.is_empty(), "{:?}", out.errors);
    out.console.into_iter().map(|m| m.text).collect()
}

#[test]
fn the_window_has_a_size_and_tells_when_it_changes() {
    let (mut s, log) = start(
        "<div id=d style='height:50vh'></div><script>\
         const show = (why) => console.log(why, innerWidth, innerHeight, d.offsetHeight,\
           document.documentElement.clientHeight, visualViewport.width, screen.height);\
         show('load');\
         addEventListener('resize', () => show('resize'));\
         const wide = matchMedia('(min-width: 500px)');\
         wide.onchange = (e) => console.log(e.media, e.matches, wide.matches);\
         matchMedia('(prefers-color-scheme: dark)').addListener((e) => console.log('dark', e.matches));\
         </script>",
    );
    assert_eq!(log, ["load 400 300 150 300 400 300"]);
    let vp = window(600.0, 200.0);
    let log = frame(&mut s, vp, 0.0, 200.0);
    assert_eq!(log, ["resize 600 200 100 200 600 200", "(min-width: 500px) true true"]);
    assert!(frame(&mut s, vp, 0.0, 200.0).is_empty(), "nothing changed");
    let dark = MediaPrefs { color_scheme: ColorScheme::Dark, ..vp.prefs };
    assert_eq!(frame(&mut s, Viewport::new(600.0, dark), 0.0, 200.0), ["dark true"]);
}

#[test]
fn the_window_scrolls_for_the_user_and_for_scripts() {
    let (mut s, log) = start(
        "<div style='height:1000px'></div><div id=d style='height:40px'></div><script>\
         const show = (why) => console.log(why, scrollY, d.getBoundingClientRect().top);\
         show('load');\
         addEventListener('scroll', (e) => show(e.target === document ? 'scroll' : 'other'));\
         </script>",
    );
    assert_eq!(log, ["load 0 1000"]);
    let vp = window(400.0, 300.0);
    assert!(frame(&mut s, vp, 0.0, 1040.0).is_empty());
    assert_eq!(frame(&mut s, vp, 100.0, 1040.0), ["scroll 100 900"], "the user");

    let run = |s: &mut ScriptSession, code: &str| {
        let (_, out) = s.evaluate(code, Default::default());
        let asked = s.take_requests();
        assert!(frame(s, vp, s_scroll(&asked), 1040.0).is_empty(), "told already");
        (asked, out.console.into_iter().map(|m| m.text).collect::<Vec<_>>())
    };
    fn s_scroll(asked: &[HostRequest]) -> f32 {
        match asked {
            [HostRequest::Scroll(_, y)] => *y,
            _ => panic!("{asked:?}"),
        }
    }
    let to = |y| vec![HostRequest::Scroll(0.0, y)];
    assert_eq!(run(&mut s, "scrollTo(0, 50)"), (to(50.0), vec!["scroll 50 950".into()]));
    assert_eq!(run(&mut s, "scrollBy({ top: 10 })"), (to(60.0), vec!["scroll 60 940".into()]));
    assert_eq!(run(&mut s, "scrollTo(0, 1e6)"), (to(740.0), vec!["scroll 740 260".into()]));
    let code = "document.documentElement.scrollTop = 0; d.scrollIntoView({ block: 'center' })";
    s.evaluate(code, Default::default());
    assert_eq!(s.take_requests(), [HostRequest::Scroll(0.0, 0.0), HostRequest::Scroll(0.0, 740.0)]);
    frame(&mut s, vp, 740.0, 1040.0);

    // The host does not know of the scroll yet: the script's stands.
    s.evaluate("scrollTo(0, 5)", Default::default());
    assert!(frame(&mut s, vp, 740.0, 1040.0).is_empty());
    assert_eq!(s.take_requests(), [HostRequest::Scroll(0.0, 5.0)]);
}

#[test]
fn observers_follow_the_page() {
    let (mut s, log) = start(
        "<div style='height:290px'></div><div id=d style='width:100px;height:20px'></div>\
         <div style='height:1000px'></div><script>\
         const io = new IntersectionObserver((es, o) => {\
           for (const e of es) console.log('io', e.isIntersecting, e.intersectionRatio, o === io);\
         }, { threshold: [0, 1] });\
         io.observe(d);\
         new ResizeObserver((es) => console.log('ro', es[0].contentRect.width)).observe(d);\
         setTimeout(() => { d.style.width = '60px'; }, 100);\
         </script>",
    );
    assert_eq!(log, ["ro 100", "io true 0.5 true"]);
    let vp = window(400.0, 300.0);
    let mut at = |scroll| frame(&mut s, vp, scroll, 1310.0);
    assert!(at(0.0).is_empty());
    assert_eq!(at(10.0), ["io true 1 true"]);
    assert_eq!(at(400.0), ["io false 0 true"]);
    let later: Vec<String> = (0..6).flat_map(|_| at(400.0)).collect();
    assert_eq!(later, ["ro 60"]);
}

#[test]
fn a_scroller_cuts_off_what_it_scrolls_away() {
    let (_, log) = start(
        "<div id=s style='height:100px;width:100px;overflow:hidden'><div style='height:150px'></div>\
         <p id=d style='margin:0;height:50px'></p></div><script>\
         const log = () => { const r = d.getBoundingClientRect(); console.log(s.scrollTop, r.y,\
           document.elementFromPoint(5, 60).id, document.elementFromPoint(5, 120).tagName); };\
         new IntersectionObserver((es) => console.log(es[0].isIntersecting)).observe(d);\
         log(); d.scrollIntoView(); log();\
         s.onscroll = () => console.log('scroll');</script>",
    );
    assert_eq!(log, ["0 150  HTML", "100 50 d HTML", "scroll", "true"]);
}

#[test]
fn a_timer_that_throws_is_reported() {
    let base = Url::parse("file:///x/index.html").unwrap();
    let doc = starfish_html::parse("<script>setTimeout(() => { throw new Error('late') })</script>");
    let (_, out) = ScriptSession::start(doc, &base, Rc::new(LocalLoader), Default::default(), 800.0);
    assert!(out.errors[0].message.contains("late"), "{:?}", out.errors);
}

fn logged(html: &str) -> (starfish_dom::Document, Vec<String>) {
    let base = Url::parse("file:///x/index.html").unwrap();
    let mut doc = starfish_html::parse(html);
    let out =
        starfish_js::run_scripts(&mut doc, &base, &LocalLoader, Default::default(), 800.0);
    assert!(out.errors.is_empty(), "{:?}", out.errors);
    (doc, out.console.into_iter().map(|m| m.text).collect())
}

#[test]
fn a_loading_document_is_written_after_the_script() {
    let (doc, log) = logged(
        "<body><p>a</p><script>document.write('<b id=b>', 1, '</b>');\
         console.log(document.readyState, b.textContent);\
         document.write('<ul>'); for (const x of 'xy') document.write('<li>' + x);\
         document.write('</ul><script>console.log(\"in\");document.write(\"<i>2</i>\")</scr' + 'ipt><u>3</u>');\
         document.writeln('<s></s>');\
         </script><p>z</p><script>console.log(document.body.children.length);\
         document.onreadystatechange = () => console.log(document.readyState);</script>",
    );
    assert_eq!(log, ["loading 1", "in", "10", "interactive", "complete"]);
    let html = doc.inner_html(doc.root()).replace('\n', "");
    let html = html[html.find("<b id=\"b\"").unwrap()..].split("<script>").collect::<Vec<_>>();
    assert_eq!(html[0], "<b id=\"b\">1</b><ul><li>x</li><li>y</li></ul>");
    assert!(html[1].ends_with("</script><i>2</i><u>3</u><s></s><p>z</p>"), "{html:?}");
}

#[test]
fn a_loaded_document_is_replaced() {
    let (doc, log) = logged(
        "<p>old</p><script>onload = () => {\
         document.open(); onload = () => console.log(document.readyState, document.title, n);\
         document.write('<!DOCTYPE html><title>new</title><script>n = 1;</scr');\
         document.write('ipt><p id=p>x'); console.log(document.readyState, p.textContent);\
         document.write('y'); document.close(); };</script>",
    );
    assert_eq!(log, ["loading x", "complete new 1"]);
    let html = doc.inner_html(doc.root());
    assert!(html.ends_with("<body><p id=\"p\">xy</p></body></html>") && !html.contains("old"), "{html}");
}

// E105-M4
fn id(s: &ScriptSession, id: &str) -> starfish_dom::NodeId {
    let doc = s.document();
    (0..doc.node_count())
        .map(starfish_dom::NodeId::from_index)
        .find(|&n| doc.get_attribute(n, "id") == Some(id))
        .unwrap()
}

fn eval(s: &mut ScriptSession, code: &str) {
    s.evaluate(code, Default::default());
}

#[test]
fn the_mouse_is_a_pointer() {
    let (mut s, _) = start(
        "<div id=a>a</div><div id=b>b</div><script>\
         const log = (e) => console.log(e.type, e.currentTarget.id, e.pointerType, e.button, e.buttons, e.shiftKey);\
         for (const t of ['pointerdown', 'mousedown', 'pointermove', 'mousemove', 'gotpointercapture', \
                          'lostpointercapture', 'pointerup', 'mouseup']) {\
           a.addEventListener(t, log); b.addEventListener(t, log);\
         }</script>",
    );
    let (a, b) = (id(&s, "a"), id(&s, "b"));
    let mouse = |s: &mut ScriptSession, n, ty: &str| {
        let out = s.dispatch_mouse_event(n, ty, (1.0, 1.0), (1.0, 1.0), 0, 0, 1);
        (out.console.into_iter().map(|c| c.text).collect::<Vec<_>>(), out.default_prevented)
    };
    s.set_modifiers([false, true, false]);
    assert_eq!(
        mouse(&mut s, a, "mousedown"),
        (vec!["pointerdown a mouse 0 1 true".into(), "mousedown a undefined 0 1 true".into()], false)
    );
    s.set_modifiers([false; 3]);
    assert_eq!(
        mouse(&mut s, b, "mousemove").0,
        ["pointermove b mouse -1 1 false", "mousemove b undefined 0 1 false"]
    );
    eval(&mut s, "a.setPointerCapture(1)");
    // E177-M1: captured with the next event of the pointer.
    assert_eq!(
        mouse(&mut s, b, "mousemove").0[..2],
        ["gotpointercapture a mouse 0 0 false", "pointermove a mouse -1 1 false"]
    );
    assert_eq!(
        mouse(&mut s, b, "mouseup").0,
        [
            "pointerup a mouse 0 0 false",
            "mouseup a undefined 0 0 false",
            "lostpointercapture a mouse 0 0 false"
        ]
    );
    assert_eq!(mouse(&mut s, b, "mousemove").0[0], "pointermove b mouse -1 0 false");
    // A cancelled `pointerdown` has no mouse events, and cancels no focus.
    eval(&mut s, "b.addEventListener('pointerdown', (e) => e.preventDefault())");
    assert_eq!(mouse(&mut s, b, "mousedown"), (vec!["pointerdown b mouse 0 1 false".into()], false));
    assert_eq!(mouse(&mut s, b, "mouseup").0, ["pointerup b mouse 0 0 false"]);
}

#[test]
fn keys_have_codes() {
    let (mut s, _) = start(
        "<input id=i><script>i.onkeydown = (e) => console.log(e.key, e.code, e.keyCode, e.which)</script>",
    );
    let i = id(&s, "i");
    let mut key = |key: &str| {
        let out = s.dispatch_event_with(i, "keydown", &[("key", key)]);
        out.console.into_iter().map(|c| c.text).next().unwrap()
    };
    assert_eq!(key("a"), "a KeyA 65 65");
    assert_eq!(key("?"), "? Slash 191 191");
    assert_eq!(key("Enter"), "Enter Enter 13 13");
    assert_eq!(key("Shift"), "Shift ShiftLeft 16 16");
}

// E148-M3
#[test]
fn boxes_in_space_are_where_they_are_seen() {
    let (_, log) = start(
        "<div style='width:100px;height:100px;perspective:100px'>\
         <div id=c style='height:100px;transform-style:preserve-3d;transform:rotateY(180deg)'>\
         <div id=f style='position:absolute;width:100px;height:100px;\
         backface-visibility:hidden'></div>\
         <div id=b style='position:absolute;width:100px;height:100px;\
         backface-visibility:hidden;transform:rotateY(180deg)'></div></div></div>\
         <div style='perspective:100px;width:100px;height:100px'>\
         <div id=far style='height:100px;transform:translateZ(-100px)'></div></div>\
         <div id=box style='overflow:auto;width:100px;height:50px;perspective:100px'>\
         <div style='height:50px;transform:translateZ(50px)'></div></div>\
         <script>\
         const all = (x, y) => document.elementsFromPoint(x, y).map((e) => e.id);\
         const at = (x, y) => all(x, y).filter(Boolean).join();\
         const r = far.getBoundingClientRect();\
         console.log(at(50, 50), r.left, r.top, r.width, at(20, 120), at(30, 130));\
         console.log(box.scrollWidth, box.scrollHeight);\
         </script>",
    );
    // The front of the card is turned away; twice as far is half as large.
    assert_eq!(log, ["b,c 25 125 50  far", "150 75"]);
}

// E148-M7
#[test]
fn a_plane_past_the_eye_does_not_blow_up_the_page() {
    let (_, log) = start(
        "<div id=box style='position:relative;width:400px;height:300px;overflow:auto'>\
         <div style='position:absolute;left:-200px;top:100px;width:800px;height:300px;\
         transform:perspective(100px) rotateX(75deg)'></div></div>\
         <script>console.log(box.scrollWidth, box.scrollHeight);</script>",
    );
    assert_eq!(log, ["1091 300"]);
}

#[test]
fn a_box_between_ends_the_space_of_its_containing_block() {
    let (_, log) = start(
        "<div style='position:absolute;left:20px;top:20px;width:120px;height:80px;\
         perspective:400px'><div id=card style='width:120px;height:80px;position:relative;\
         transform-style:preserve-3d;transform:rotateY(50deg)'><div><div id=btn style='\
         position:absolute;left:40px;top:20px;width:60px;height:30px;transform:translateZ(90px)'>\
         </div></div></div></div>\
         <script>\
         const r = btn.getBoundingClientRect(), hit = [];\
         for (let x = 0; x < 200; x++) if (document.elementFromPoint(x, 55) === btn) hit.push(x);\
         console.log(r.left.toFixed(), r.right.toFixed(), hit[0], hit.at(-1));\
         </script>",
    );
    assert_eq!(log, ["67 104 67 103"]);
}

// E148-M8
#[test]
fn what_is_cut_away_or_on_a_hidden_side_is_not_hit() {
    let side = "position:absolute;width:100px;height:80px;backface-visibility:hidden;\
         transform-style:preserve-3d";
    let (_, log) = start(&format!(
        "<div style='position:relative;width:100px;height:80px;overflow:hidden'>\
         <div style='width:100px;height:80px;transform-style:preserve-3d'>\
         <div id=cut style='width:200px;height:80px;transform:translateZ(1px)'></div></div></div>\
         <div id=k style='height:80px;width:100px;transform-style:preserve-3d;\
         transform:rotateY(180deg)'><div id=b style='{side};transform:rotateY(180deg)'>\
         <p id=back style='margin:0;height:40px'>Back</p></div><div id=f style='{side}'>\
         <p id=front style='margin:0;height:40px'>Front</p>\
         <div id=out style='height:20px;transform:translateZ(5px)'></div></div></div>\
         <script>\
         const all = (x, y) => document.elementsFromPoint(x, y).map((e) => e.id);\
         const at = (x, y) => all(x, y).filter(Boolean).join();\
         console.log(at(50, 40), at(150, 40) || 'none', at(50, 100), at(50, 130));\
         </script>",
    ));
    // (What is turned on its own is seen from behind, too.)
    assert_eq!(log, ["cut none back,b,k b,k,out"]);
}

/// E151-M3: `getClientRects()` and `getBoundingClientRect()` of a Range: the parts of
/// its text and the elements in it, also in a scrolled and a transformed box.
#[test]
fn a_range_has_rects() {
    // (Without fonts a character is half its font size wide.)
    let (_, log) = start(
        "<div style='font-size:10px;line-height:20px'>\
         <p id=p style='margin:0;width:70px'>one two <b>three</b> four</p>\
         <div id=s style='height:20px;overflow:auto'><p id=q style='margin:0'>x<br>yy</p></div>\
         <p id=t style='margin:0;transform:translate(5px,3px)'>ab</p>\
         <a id=a><img style='display:block' width=9 height=8></a>\
         <div id=f style='display:flex'><img width=7 height=8></div></div>\
         <script>const box = (r) => [r.x, r.width].join('+'), of = (n, i, m, j) => {\
           const r = document.createRange(); r.setStart(n, i); r.setEnd(m, j); return r; };\
         const log = (n, r) => console.log(n, [...r.getClientRects()].map(box).join(' '),\
           box(r.getBoundingClientRect()));\
         const [text, b] = p.childNodes;\
         log('word', of(text, 4, text, 7)); log('space', of(text, 3, text, 4));\
         log('caret', of(text, 4, text, 4)); log('across', of(text, 4, b.firstChild, 2));\
         log('all', of(p, 0, p, 3)); log('none', of(p, 1, p, 1));\
         const y = of(q.lastChild, 0, q.lastChild, 1), at = y.getBoundingClientRect().y;\
         s.scrollTop = 20; console.log(at - y.getBoundingClientRect().y);\
         log('moved', of(t.firstChild, 1, t.firstChild, 2)); log('new', new Range());\
         log('gone', of(document.createElement('p'), 0, document.createElement('p'), 0));\
         console.log(box(a.getBoundingClientRect()),\
           box(f.firstChild.getBoundingClientRect()))</script>",
    );
    let want = [
        "word 20+15 20+15",
        "space 15+5 15+5",
        "caret 20+0 20+0",
        "across 20+20 40+10 20+30",
        "all 0+40 40+25 40+25 0+20 0+65",
        "none  0+0",
        "20",
        "moved 10+5 10+5",
        "new  0+0",
        "gone  0+0",
        "0+400 0+7",
    ];
    assert_eq!(log, want);
}

/// E157-M8: preserved spaces are where they are, around the elements between them.
#[test]
fn a_range_in_preserved_spaces() {
    let (_, log) = start(
        "<pre id=p style='margin:0;font-size:10px'>  <b>if</b> <i>(</i>x\n <b>y</b></pre>\
         <script>const w = document.createTreeWalker(p, 4), out = []; let n;\
         while (n = w.nextNode()) for (let i = 0; i < n.length; i++) {\
           const r = new Range(); r.setStart(n, i); r.setEnd(n, i + 1);\
           if (n.data[i] !== '\\n') out.push(r.getBoundingClientRect().x) }\
         console.log(out.join())</script>",
    );
    assert_eq!(log, ["0,5,10,15,20,25,30,0,5"]);
}

/// E207-M2: a smooth scroll takes frames, and its promise is fulfilled at the end; another
/// one interrupts it.
#[test]
fn smooth_scrolling_takes_time_and_tells_when_it_ends() {
    let (mut s, log) = start(
        "<div id=s style='overflow:scroll;height:100px;width:100px'><div style='height:900px'></div></div>\
         <script>s.scrollTo({ top: 400, behavior: 'smooth' }).then((r) => console.log('first', r.interrupted));\
         console.log(s.scrollTop);\
         s.onscrollend = () => console.log('end', s.scrollTop);\
         let between = false;\
         const see = () => { if (s.scrollTop > 0 && s.scrollTop < 300) between = true; requestAnimationFrame(see); };\
         see();\
         const again = () => s.scrollTo({ top: 300, behavior: 'smooth' })\
           .then((r) => console.log('second', r.interrupted, s.scrollTop, between));</script>\
         <script>requestAnimationFrame(() => requestAnimationFrame(again));</script>",
    );
    assert_eq!(log, ["0"]);
    let vp = window(400.0, 300.0);
    let log: Vec<String> = (0..200).flat_map(|_| frame(&mut s, vp, 0.0, 300.0)).collect();
    assert_eq!(log, ["first true", "second false 300 true", "end 300"]);
}

/// E207-M3: `scrollIntoView` keeps the scroll margin and padding, scrolls every scroll
/// container around, and the nearest one alone when asked to.
#[test]
fn scroll_into_view_has_margins_and_a_container() {
    let (_, log) = start(
        "<div id=o style='overflow:hidden;height:100px'><div style='height:500px'></div>\
         <div id=i style='overflow:hidden;height:100px;scroll-padding-top:5px'><div style='height:400px'></div>\
         <div id=t style='height:20px;scroll-margin-top:10px'></div><div style='height:400px'></div></div>\
         <div style='height:500px'></div></div>\
         <script>t.scrollIntoView({ container: 'nearest' });\
         console.log(i.scrollTop, o.scrollTop);\
         i.scrollTop = 0; t.scrollIntoView();\
         console.log(i.scrollTop, o.scrollTop > 0, t.scrollParent() === i);\
         t.scrollIntoView({ block: 'middle' }).catch((e) => console.log(e.name));</script>",
    );
    assert_eq!(log, ["385 0", "385 true true", "TypeError"]);
}

/// E207-M4: empty inline elements and line breaks have a place; what a fixed box and the
/// body are offset from.
#[test]
fn boxes_without_content_have_a_place() {
    let (_, log) = start(
        "<div style='position:relative;left:7px;font:20px/20px serif'>\
         <span style='display:inline-block;width:30px;height:20px'></span><i id=e></i><br id=b>\
         <p id=f style='position:fixed'></p></div>\
         <script>const r = e.getBoundingClientRect();\
         console.log(r.left, r.width, r.height > 0, e.offsetLeft);\
         console.log(b.getBoundingClientRect().left, b.getClientRects().length);\
         console.log(f.offsetParent, document.body.offsetParent);</script>",
    );
    assert_eq!(log, ["37 0 true 30", "37 1", "null null"]);
}

/// E207-M4: a line break is after the text before it, also beside another text of its
/// parent, and the caret does not go past it on that line.
#[test]
fn a_line_break_is_at_the_end_of_its_line() {
    let (_, log) = start(
        "<p id=p>Prefix: <span id=s contenteditable>Edit<br>able</span></p>\
         <script>const [first, br, last] = s.childNodes, r = new Range();\
         r.setStart(first, 4);\
         const a = r.getBoundingClientRect(), b = br.getBoundingClientRect();\
         console.log(a.x === b.x, a.y === b.y);\
         getSelection().collapse(last, 4);\
         getSelection().modify('move', 'backward', 'lineboundary');\
         console.log(getSelection().focusNode === last, getSelection().focusOffset);</script>",
    );
    assert_eq!(log, ["true true", "true 0"]);
}

/// E207-M2: the same smooth scroll asked for again and again goes on.
#[test]
fn a_smooth_scroll_is_not_started_again() {
    let (mut s, _) = start(
        "<div id=s style='overflow:scroll;height:100px'><div style='height:900px'></div></div>\
         <script>const go = () => { s.scrollTo({ top: 400, behavior: 'smooth' })\
           .then((r) => { if (!done) console.log(r.interrupted, s.scrollTop); done = true; });\
           if (!done) requestAnimationFrame(go); };\
         let done = false; go();</script>",
    );
    let vp = window(400.0, 300.0);
    let log: Vec<String> = (0..100).flat_map(|_| frame(&mut s, vp, 0.0, 300.0)).collect();
    assert_eq!(log, ["false 400"]);
}
