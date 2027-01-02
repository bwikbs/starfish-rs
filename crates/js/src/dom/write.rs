//! E105-M3b: `document.open()` / `write()` / `writeln()` / `close()` (HTML
//! §8.4). Scripts run on a parsed document here, not inside the parser, so
//! what a script writes while the document loads is put right after the
//! `<script>` element; written later, it replaces the document.
// shortcut: text that leaves an element open does not take in what follows the
// script in the source (`document.write('<div>')` … `write('</div>')` from two
// scripts); feed the parser when a page is found that wraps markup this way.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, VecDeque};

use boa_engine::{Context, JsObject, JsResult, JsValue, NativeFunction};
use starfish_dom::{Document, NodeId, NodeKind};
use starfish_html::tokenizer::{Token, Tokenizer};

use super::{script, type_err, wrap_node, DomState, NodeHandle};
use crate::HostRequest;

/// What is written so far (in `DomState`). Plain data.
#[derive(Default)]
pub(crate) struct WriteState {
    /// Being written after a running script: one for each that runs (a written
    /// script runs inside the `write()` call).
    inline: RefCell<Vec<Writer>>,
    /// The document itself, between `open()` and `close()`.
    whole: RefCell<Option<Writer>>,
    /// The document's scripts run: writing does not replace it.
    loading: Cell<bool>,
    /// E170-M2: the written scripts not started yet, in order, and the scripts that wrote
    /// them. They wait for this external one.
    queue: RefCell<VecDeque<(NodeId, Option<NodeId>)>>,
    blocked: Cell<Option<NodeId>>,
    /// `close()` was called while some waited.
    closed: Cell<bool>,
    /// E210-M2: the parser's script an event tells of: what is written then goes after it.
    told: Cell<Option<NodeId>>,
    /// E210-M1: nothing is to be taken out any more.
    parsed: Cell<bool>,
    /// E210-M1: what comes after the script that runs, out of the tree until the parser
    /// would get there: nodes to append to a parent, those of the innermost one last.
    ahead: RefCell<Vec<(NodeId, VecDeque<NodeId>)>>,
}

/// Take what follows `at` in its tree out of it. `out`: as `WriteState::ahead`.
fn cut(doc: &mut Document, at: NodeId, out: &mut Vec<(NodeId, VecDeque<NodeId>)>) {
    let mut levels = Vec::new();
    let mut node = at;
    while let Some(parent) = doc.parent(node) {
        let after: VecDeque<NodeId> = std::iter::successors(doc.next_sibling(node), |&n| doc.next_sibling(n)).collect();
        after.iter().for_each(|&n| doc.detach(n));
        levels.push((parent, after));
        node = parent;
    }
    out.extend(levels.into_iter().rev().filter(|l| !l.1.is_empty()));
}

/// E210-M1: the document is parsed as far as the script `id`, which is about to run. Was it
/// not parsed to its end?
pub(crate) fn stop_at(ctx: &mut Context, id: NodeId) -> bool {
    let shared = ctx.realm().host_defined().get::<DomState>().map(|s| s.doc.clone());
    let Some(shared) = shared.filter(|_| with(ctx, |w| w.parsed.get()) == Some(false)) else { return false };
    let top = |n| std::iter::successors(Some(n), |&n| shared.borrow().parent(n)).last();
    let root = top(id);
    if root == Some(shared.borrow().root()) {
        with(ctx, |w| {
            let mut ahead = w.ahead.borrow_mut();
            if ahead.is_empty() {
                cut(&mut shared.borrow_mut(), id, &mut ahead); // the first one
            }
        });
        super::observer::forget(ctx);
        return true;
    }
    let waits = |w: &WriteState| w.ahead.borrow().iter().any(|l| l.1.iter().any(|&n| Some(n) == root));
    if with(ctx, waits) == Some(true) {
        advance_to(ctx, &shared, root.map(|root| (root, id)));
    }
    true
}

/// All of the document is parsed.
pub(crate) fn parse_rest(ctx: &mut Context) {
    let shared = ctx.realm().host_defined().get::<DomState>().map(|s| s.doc.clone());
    if let Some(shared) = shared {
        advance_to(ctx, &shared, None);
        with(ctx, |w| w.parsed.set(true));
    }
}

/// Put the nodes back up to a script, given with the node it is under.
fn advance_to(ctx: &mut Context, shared: &std::rc::Rc<RefCell<Document>>, to: Option<(NodeId, NodeId)>) {
    loop {
        let step = with(ctx, |w| {
            let mut ahead = w.ahead.borrow_mut();
            let (parent, nodes) = ahead.last_mut()?;
            let parent = *parent;
            let mut doc = shared.borrow_mut();
            let mut added = Vec::new();
            let mut there = false;
            let mut inner = Vec::new();
            while let Some(n) = nodes.pop_front() {
                if let Some((_, script)) = to.filter(|t| t.0 == n) {
                    cut(&mut doc, script, &mut inner);
                    there = true;
                }
                doc.append_child(parent, n);
                added.push(n);
                if there {
                    break;
                }
            }
            if nodes.is_empty() {
                ahead.pop();
            }
            ahead.extend(inner);
            Some((parent, added, there))
        });
        let Some((parent, added, there)) = step.flatten() else { return };
        super::observer::parsed(ctx, parent, added);
        if there {
            return;
        }
    }
}

/// E210-M2: `load` or `error` at the script `id` of the parser.
pub(crate) fn tell(ctx: &mut Context, id: NodeId, ty: &str) {
    with(ctx, |w| w.told.set(Some(id)));
    script::fire(ctx, id, ty);
    with(ctx, |w| w.told.take());
}

/// E210-M1: `node` goes to another document, with all that the parser has for it.
// shortcut: the scripts in that do not run; follow the node if a page waits for one.
pub(crate) fn leaves(s: &DomState, node: NodeId) {
    let mut ahead = s.write.ahead.borrow_mut();
    let mut doc = s.doc.borrow_mut();
    let within = |doc: &Document, n| std::iter::successors(Some(n), |&n| doc.parent(n)).any(|n| n == node);
    let (inside, rest) = ahead.drain(..).partition::<Vec<_>, _>(|l| within(&doc, l.0));
    *ahead = rest;
    for (parent, nodes) in inside.into_iter().rev() {
        nodes.into_iter().for_each(|n| doc.append_child(parent, n));
    }
}

/// E210-M1: the `<body>` if the parser did not get to it, without what is in it: written text
/// that cannot be in the `<head>` starts it.
fn start_body(ctx: &mut Context, h: &NodeHandle) -> Option<NodeId> {
    let (html, body) = with(ctx, |w| {
        let mut ahead = w.ahead.borrow_mut();
        let mut doc = h.shared.borrow_mut();
        let i = ahead.iter().position(|l| l.1.iter().any(|&n| doc.tag_name(n) == Some("body")))?;
        let html = ahead[i].0;
        while let Some(n) = ahead[i].1.pop_front() {
            if doc.tag_name(n) != Some("body") {
                doc.append_child(html, n);
                continue;
            }
            let inside: VecDeque<NodeId> = doc.children(n).into();
            inside.iter().for_each(|&c| doc.detach(c));
            doc.append_child(html, n);
            ahead.insert(i + 1, (n, inside));
            ahead.retain(|l| !l.1.is_empty());
            return Some((html, n));
        }
        None
    })
    .flatten()?;
    super::observer::parsed(ctx, html, vec![body]);
    Some(body)
}

/// Markup written in pieces: what a piece means depends on those before it, so
/// all of it is parsed each time. E170-M2: what is there already stays as it is, whatever
/// scripts did to it since.
struct Writer {
    html: String,
    /// The script running, and the node the nodes go after.
    script: Option<NodeId>,
    after: Option<NodeId>,
    /// What `html` was parsed to last, its roots, and the nodes made for its nodes.
    parsed: (Document, Vec<NodeId>),
    made: HashMap<NodeId, NodeId>,
    /// How many of the scripts in `html` were started.
    started: usize,
}

impl Writer {
    fn new(script: Option<NodeId>) -> Writer {
        Writer {
            html: String::new(),
            script,
            after: script,
            parsed: (Document::new(), Vec::new()),
            made: HashMap::new(),
            started: 0,
        }
    }
}

fn with<R>(ctx: &Context, f: impl FnOnce(&WriteState) -> R) -> Option<R> {
    ctx.realm().host_defined().get::<DomState>().map(|s| f(&s.write))
}

/// The document's own scripts run from now on (or no longer).
pub(crate) fn set_loading(ctx: &Context, on: bool) {
    with(ctx, |w| w.loading.set(on));
}

/// E147-M7: do they run?
pub(crate) fn loading(ctx: &Context) -> bool {
    with(ctx, |w| w.loading.get()) == Some(true)
}

/// Did the script that just ran write? It writes no more.
pub(crate) fn wrote(ctx: &Context) -> bool {
    with(ctx, |w| !w.inline.take().is_empty()).unwrap_or(false)
}

/// Is every element in `html` closed, so that more text cannot change it?
fn complete(html: &str) -> bool {
    const VOID: [&str; 13] = [
        "area", "base", "br", "col", "embed", "hr", "img", "input", "link", "meta", "source", "track",
        "wbr",
    ];
    if html.rfind('<') > html.rfind('>') {
        return false;
    }
    let mut tokens = Tokenizer::new(html);
    let mut open: Vec<String> = Vec::new();
    loop {
        match tokens.next_token() {
            Token::StartTag { name, self_closing: false, .. } if !VOID.contains(&&*name) => {
                open.push(name);
            }
            // `</ul>` closes the `<li>`s as well.
            Token::EndTag { name, .. } => {
                open.truncate(open.iter().rposition(|o| *o == name).unwrap_or(open.len()));
            }
            Token::Eof => return open.is_empty(),
            _ => {}
        }
    }
}

/// The document `this`, when it is the one shown.
fn own_document(this: &JsValue, ctx: &mut Context) -> JsResult<NodeHandle> {
    let h = NodeHandle::from_this(this)?;
    let xml = with_doc(ctx, |d| starfish_net::is_xml(d.content_type())) == Some(true);
    if xml {
        return Err(super::interfaces::dom_err(ctx, "InvalidStateError", "This is an XML document.")); // E210-M2
    }
    let root = with_doc(ctx, Document::root);
    if Some(h.id) == root {
        return Ok(h);
    }
    Err(type_err("InvalidStateError: the document is not shown in a window"))
}

fn with_doc<R>(ctx: &Context, f: impl FnOnce(&Document) -> R) -> Option<R> {
    ctx.realm().host_defined().get::<DomState>().map(|s| f(&s.doc.borrow()))
}

/// `document.open()`.
pub(crate) fn open(this: &JsValue, _args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let h = own_document(this, ctx)?;
    // A script of the document being loaded cannot open it again.
    if with(ctx, |w| w.loading.get()) != Some(true) {
        begin(ctx, &h);
    }
    Ok(this.clone())
}

fn begin(ctx: &mut Context, h: &NodeHandle) {
    let mut nodes = std::collections::HashSet::new();
    let mut stack = vec![h.id];
    while let Some(n) = stack.pop() {
        nodes.insert(n.index());
        let doc = h.shared.borrow();
        stack.extend(doc.children(n).into_iter().chain(doc.shadow_root(n)));
    }
    super::event::forget(ctx, &nodes);
    with(ctx, |w| {
        w.whole.replace(Some(Writer::new(None)));
        w.inline.take();
        w.queue.take();
        w.blocked.take();
        w.closed.take();
    });
    let removed = {
        let mut doc = h.shared.borrow_mut();
        let old = doc.children(h.id);
        old.iter().for_each(|&c| doc.detach(c));
        old
    };
    super::observer::record_childlist(ctx, h.id, Vec::new(), removed);
    script::set_ready(ctx, "loading");
}

pub(crate) fn write(this: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    put(this, args, "", ctx)
}

pub(crate) fn writeln(this: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    put(this, args, "\n", ctx)
}

fn put(this: &JsValue, args: &[JsValue], end: &str, ctx: &mut Context) -> JsResult<JsValue> {
    let h = own_document(this, ctx)?;
    let mut text = String::new();
    for a in args {
        text += &a.to_string(ctx)?.to_std_string_escaped();
    }
    text += end;
    let (open, loading, closed) =
        with(ctx, |w| (w.whole.borrow().is_some(), w.loading.get(), w.closed.get())).unwrap_or_default();
    let running = script::running(ctx).or_else(|| with(ctx, |w| w.told.get()).flatten());
    if running.is_some() && (open || loading) {
        return inline(ctx, &h, running, &text);
    }
    if running.is_some() || loading {
        return Ok(JsValue::undefined()); // an inserted script may not replace the document
    }
    if !open || closed {
        begin(ctx, &h);
    }
    whole(ctx, &h, &text)
}

/// Write `text` into the document that was opened.
fn whole(ctx: &mut Context, h: &NodeHandle, text: &str) -> JsResult<JsValue> {
    let Some(mut w) = with(ctx, |w| w.whole.borrow_mut().take()).flatten() else {
        return Ok(JsValue::undefined());
    };
    w.html += text;
    let parsed = starfish_html::parse(&w.html);
    let roots = parsed.children(parsed.root());
    let changes = {
        let mut doc = h.shared.borrow_mut();
        doc.set_mode(parsed.mode());
        let end = |_: &Document, _: Option<NodeId>, _: usize| Some((h.id, None));
        grow(&mut doc, &mut w, (parsed, roots), end)
    };
    let fresh = fresh_scripts(&mut w);
    with(ctx, |s| s.whole.replace(Some(w)));
    changes.record(ctx);
    start(ctx, fresh, None);
    Ok(JsValue::undefined())
}

/// What `grow` did: for each parent the nodes that came and went, and the texts that
/// changed.
#[derive(Default)]
struct Changes {
    lists: Vec<(NodeId, Vec<NodeId>, Vec<NodeId>)>,
    texts: Vec<NodeId>,
}

impl Changes {
    fn record(self, ctx: &mut Context) {
        for (parent, added, removed) in self.lists {
            super::observer::record_childlist(ctx, parent, added, removed);
        }
        for text in self.texts {
            super::observer::record_character_data(ctx, text);
        }
    }
}

/// E170-M2: put what `parsed` (of all that `w` wrote) has more than the last time into `doc`.
/// `place`: where the root with this number goes, after the node of the one before it.
fn grow(
    doc: &mut Document,
    w: &mut Writer,
    parsed: (Document, Vec<NodeId>),
    place: impl Fn(&Document, Option<NodeId>, usize) -> Option<(NodeId, Option<NodeId>)>,
) -> Changes {
    let old = std::mem::replace(&mut w.parsed, parsed);
    let known = std::mem::take(&mut w.made);
    let (new, roots) = &w.parsed;
    let mut changes = Changes::default();
    // Children lists to compare, and the node of their parent (none: the roots).
    let mut levels = vec![(old.1, roots.clone(), None)];
    while let Some((olds, news, parent)) = levels.pop() {
        let same = olds.iter().zip(&news).take_while(|&(&a, &b)| alike(&old.0, a, new, b)).count();
        for (&a, &b) in olds.iter().zip(&news).take(same) {
            let Some(&node) = known.get(&a) else { continue };
            w.made.insert(b, node);
            match (old.0.kind(a), new.kind(b)) {
                (NodeKind::Text(a), NodeKind::Text(b)) if a != b => {
                    match b.strip_prefix(a.as_str()) {
                        // (E223-M1: a range in it stays where it is.)
                        Some(more) => doc.replace_data(node, a.encode_utf16().count() as u32, 0, &more.encode_utf16().collect::<Vec<_>>()),
                        None => doc.set_character_data(node, b),
                    }
                    changes.texts.push(node);
                }
                (NodeKind::Element(a), NodeKind::Element(b)) => {
                    for attr in b.attrs.iter().filter(|attr| !a.attrs.contains(attr)) {
                        doc.set_attribute(node, &attr.name, &attr.value);
                    }
                }
                _ => {}
            }
            levels.push((old.0.children(a), new.children(b), Some(node)));
            // E230-M1: its shadow tree grows as well.
            if let Some(root) = new.shadow_root(b) {
                let to = match doc.shadow_root(node) {
                    Some(to) => to,
                    None => doc.attach_shadow_like(node, Some(new), root),
                };
                let was = old.0.shadow_root(a).map(|r| old.0.children(r)).unwrap_or_default();
                levels.push((was, new.children(root), Some(to)));
            }
        }
        let mut lists: Vec<(NodeId, Vec<NodeId>, Vec<NodeId>)> = Vec::new();
        for gone in olds[same..].iter().filter_map(|n| known.get(n).copied()) {
            let Some(from) = doc.parent(gone) else { continue };
            doc.detach(gone);
            lists.push((from, Vec::new(), vec![gone]));
        }
        for (i, &n) in news.iter().enumerate().skip(same) {
            let before = i.checked_sub(1).and_then(|i| w.made.get(&news[i]).copied());
            let at = parent.map_or_else(|| place(doc, before, i), |p| Some((p, None)));
            let Some((to, next)) = at else { continue };
            let node = doc.import_subtree(new, n);
            let _ = doc.insert_before(to, node, next);
            let mut pairs = vec![(n, node)];
            while let Some((a, b)) = pairs.pop() {
                w.made.insert(a, b);
                pairs.extend(new.children(a).into_iter().zip(doc.children(b)));
                pairs.extend(new.shadow_root(a).zip(doc.shadow_root(b)));
            }
            match lists.last_mut() {
                Some((p, added, _)) if *p == to && next.is_none_or(|n| doc.prev_sibling(n) == Some(node)) => {
                    added.push(node);
                }
                _ => lists.push((to, vec![node], Vec::new())),
            }
        }
        changes.lists.extend(lists);
    }
    changes
}

/// May `b`, of more markup, be what `a` was?
fn alike(old: &Document, a: NodeId, new: &Document, b: NodeId) -> bool {
    match (old.kind(a), new.kind(b)) {
        (NodeKind::Element(x), NodeKind::Element(y)) => {
            // These are there before their tags are.
            let implied = matches!(&*x.name, "html" | "head" | "body");
            let content = |doc: &Document, n| doc.template_content_of(n).map(|_| doc.outer_html(n));
            x.name == y.name && (implied || x.attrs == y.attrs) && content(old, a) == content(new, b)
        }
        (NodeKind::Text(_), NodeKind::Text(_)) | (NodeKind::Doctype(_), NodeKind::Doctype(_)) => true,
        (NodeKind::Comment(x), NodeKind::Comment(y)) => x == y,
        _ => false,
    }
}

/// E170-M2: the written `scripts` start, each when those before it have run. `by`: the
/// script that wrote them, before what follows it.
fn start(ctx: &mut Context, scripts: Vec<NodeId>, by: Option<NodeId>) {
    with(ctx, |w| {
        let mut queue = w.queue.borrow_mut();
        let own = queue.iter().rposition(|q| q.1 == by).map(|i| i + 1);
        let at = own.unwrap_or(if by.is_some() { 0 } else { queue.len() });
        scripts.into_iter().rev().for_each(|id| queue.insert(at, (id, by)));
    });
    advance(ctx);
}

fn advance(ctx: &mut Context) {
    loop {
        let next = with(ctx, |w| match w.blocked.get() {
            Some(_) => None,
            None => w.queue.borrow_mut().pop_front(),
        });
        let Some((id, _)) = next.flatten() else { break };
        script::start(ctx, vec![id]);
        if script::holds(ctx, id) {
            with(ctx, |w| w.blocked.set(Some(id)));
        }
    }
    let done = |w: &WriteState| w.blocked.get().is_none() && w.closed.get();
    if with(ctx, done) == Some(true) {
        finish(ctx);
    }
}

/// The external script `id` ran, or could not be loaded.
pub(crate) fn ran(ctx: &mut Context, id: NodeId) {
    if with(ctx, |w| w.blocked.get()).flatten() == Some(id) {
        with(ctx, |w| w.blocked.take());
        advance(ctx);
    }
}

/// Write `text` after the running script.
fn inline(
    ctx: &mut Context,
    h: &NodeHandle,
    running: Option<NodeId>,
    text: &str,
) -> JsResult<JsValue> {
    let old = with(ctx, |w| {
        let mut all = w.inline.borrow_mut();
        let i = all.iter().position(|w| w.script == running)?;
        all.truncate(i + 1);
        all.pop()
    });
    let mut w = old.flatten().unwrap_or_else(|| Writer::new(running));
    w.html += text;
    let (parsed, body) = {
        let doc = h.shared.borrow();
        let parent = w.after.and_then(|a| doc.parent(a));
        let head = parent.filter(|&p| doc.tag_name(p) == Some("head"));
        let body = head.and_then(|h| doc.next_sibling(h));
        let parsed = super::node::parse_fragment(&w.html, &doc, parent.unwrap_or(doc.root()), true);
        ((parsed, head), body.filter(|&b| doc.tag_name(b) == Some("body")))
    };
    let ((parsed, roots), head) = parsed;
    // E108-M7: the first text that cannot be in the head starts the body.
    let in_head = |n: NodeId| match parsed.kind(n) {
        NodeKind::Element(e) => {
            let tags = ["script", "style", "link", "meta", "title", "base", "template", "noscript"];
            tags.contains(&&*e.name)
        }
        NodeKind::Text(t) => t.trim().is_empty(),
        _ => !w.html.to_ascii_lowercase().contains("<body"),
    };
    let in_body = head.and_then(|_| roots.iter().position(|&n| !in_head(n)));
    let body = body.or_else(|| in_body.and_then(|_| start_body(ctx, h)));
    let after = w.after;
    let changes = {
        let mut doc = h.shared.borrow_mut();
        if after.is_none_or(|a| doc.parent(a).is_none()) {
            return Ok(JsValue::undefined()); // the script removed itself
        }
        let place = |doc: &Document, before: Option<NodeId>, i: usize| match body {
            Some(body) if in_body == Some(i) => Some((body, doc.first_child(body))),
            _ => {
                let before = before.filter(|&b| doc.parent(b).is_some()).or(after)?;
                Some((doc.parent(before)?, doc.next_sibling(before)))
            }
        };
        grow(&mut doc, &mut w, (parsed, roots), place)
    };
    let fresh = fresh_scripts(&mut w);
    if complete(&w.html) {
        // Done with these: the next text goes after them.
        let last = w.parsed.1.last().and_then(|n| w.made.get(n).copied());
        w = Writer { after: last.or(w.after), ..Writer::new(running) };
    }
    with(ctx, |s| s.inline.borrow_mut().push(w));
    changes.record(ctx);
    start(ctx, fresh, running);
    Ok(JsValue::undefined())
}

/// The scripts of the writer not started yet whose end tag is there.
fn fresh_scripts(w: &mut Writer) -> Vec<NodeId> {
    let closed = w.html.to_ascii_lowercase().matches("</script").count();
    let (doc, roots) = &w.parsed;
    let mut found = Vec::new();
    let mut stack: Vec<NodeId> = roots.iter().rev().copied().collect();
    while let Some(n) = stack.pop() {
        if doc.tag_name(n) == Some("script") {
            found.extend(w.made.get(&n));
        }
        stack.extend(doc.children(n).into_iter().rev());
        stack.extend(doc.shadow_root(n));
    }
    found.truncate(closed);
    let new = found.split_off(w.started.min(found.len()));
    w.started += new.len();
    new
}

/// `document.close()`: the document is complete; its `load` is a task.
pub(crate) fn close(this: &JsValue, _args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let h = own_document(this, ctx)?;
    // E154-M4: an empty document has its `<html>`, `<head>` and `<body>` as well.
    if with(ctx, |w| w.whole.borrow().as_ref().is_some_and(|w| w.made.is_empty())) == Some(true) {
        whole(ctx, &h, "")?;
    }
    let waits = with(ctx, |w| {
        w.closed.set(w.whole.borrow().is_some() && w.blocked.get().is_some());
        w.closed.get()
    });
    if waits != Some(true) {
        finish(ctx);
    }
    Ok(JsValue::undefined())
}

/// The document that was written is complete.
fn finish(ctx: &mut Context) {
    with(ctx, |w| w.closed.take());
    if with(ctx, |w| w.whole.borrow_mut().take()).flatten().is_some() {
        let task = NativeFunction::from_fn_ptr(|_, _, ctx| {
            let shared = super::doc_state_shared(ctx)?;
            let mut errors = Vec::new();
            crate::load_events(ctx, &shared, &mut errors);
            errors.into_iter().for_each(|e| script::record(ctx, e.message));
            if let Some(s) = ctx.realm().host_defined().get::<DomState>() {
                s.requests.borrow_mut().push(HostRequest::Written);
            }
            Ok(JsValue::undefined())
        })
        .to_js_function(ctx.realm());
        super::timer::enqueue(ctx, JsObject::from(task), 0, None, false, &[]);
    }
}

/// `document.readyState`.
pub(crate) fn ready_state(this: &JsValue, _a: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let own = own_document(this, ctx).is_ok();
    let state = if own { script::ready_state(ctx) } else { "complete" };
    Ok(boa_engine::JsString::from(state).into())
}

/// Set `document.readyState` and fire `readystatechange`.
pub(crate) fn become_ready(ctx: &mut Context, state: &'static str) {
    if script::set_ready(ctx, state) == state {
        return;
    }
    let Some(root) = with_doc(ctx, Document::root) else {
        return;
    };
    let (Ok(doc), Ok(shared)) = (wrap_node(root, ctx), super::doc_state_shared(ctx)) else {
        return;
    };
    let ev = super::event::build_event("readystatechange", false, ctx);
    let h = NodeHandle { shared, id: root };
    super::event::dispatch(&doc.into(), root.index(), Some(h), &ev, ctx);
}
