//! E105-M3b: `document.open()` / `write()` / `writeln()` / `close()` (HTML
//! §8.4). Scripts run on a parsed document here, not inside the parser, so
//! what a script writes while the document loads is put right after the
//! `<script>` element; written later, it replaces the document.
// shortcut: text that leaves an element open does not take in what follows the
// script in the source (`document.write('<div>')` … `write('</div>')` from two
// scripts); feed the parser when a page is found that wraps markup this way.

use std::cell::{Cell, RefCell};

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
}

/// Markup written in pieces: what a piece means depends on those before it, so
/// the nodes are made anew from all of it each time.
#[derive(Clone)]
struct Writer {
    html: String,
    /// The script running, and the node the nodes go after.
    script: Option<NodeId>,
    after: Option<NodeId>,
    nodes: Vec<NodeId>,
    /// How many of the scripts in `html` were started.
    started: usize,
}

impl Writer {
    fn new(script: Option<NodeId>) -> Writer {
        Writer { html: String::new(), script, after: script, nodes: Vec::new(), started: 0 }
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
fn own_document(this: &JsValue, ctx: &Context) -> JsResult<NodeHandle> {
    let h = NodeHandle::from_this(this)?;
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
    with(ctx, |w| w.whole.replace(Some(Writer::new(None))));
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
    let (open, loading) =
        with(ctx, |w| (w.whole.borrow().is_some(), w.loading.get())).unwrap_or_default();
    let running = script::running(ctx);
    if running.is_some() && (open || loading) {
        return inline(ctx, &h, running, &text);
    }
    if running.is_some() || loading {
        return Ok(JsValue::undefined()); // an inserted script may not replace the document
    }
    if !open {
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
    let added = {
        let mut doc = h.shared.borrow_mut();
        doc.children(h.id).into_iter().for_each(|c| doc.detach(c));
        doc.set_mode(parsed.mode());
        let new = parsed.children(parsed.root()).into_iter();
        let new: Vec<NodeId> = new.map(|n| doc.import_subtree(&parsed, n)).collect();
        new.iter().for_each(|&n| doc.append_child(h.id, n));
        new
    };
    w.nodes = added.clone();
    let fresh = fresh_scripts(ctx, &mut w);
    with(ctx, |s| s.whole.replace(Some(w)));
    super::observer::record_childlist(ctx, h.id, added, Vec::new());
    script::start(ctx, fresh);
    Ok(JsValue::undefined())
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
    let ((parsed, mut roots), body) = {
        let doc = h.shared.borrow();
        let parent = w.after.and_then(|a| doc.parent(a));
        let head = parent.filter(|&p| doc.tag_name(p) == Some("head"));
        let body = head.and_then(|h| doc.next_sibling(h));
        let parsed = super::node::parse_fragment(&w.html, &doc, parent.unwrap_or(doc.root()));
        (parsed, body.filter(|&b| doc.tag_name(b) == Some("body")))
    };
    // E108-M7: the first text that cannot be in the head starts the body.
    let in_head = |n: NodeId| match parsed.kind(n) {
        NodeKind::Element(e) => {
            let tags = ["script", "style", "link", "meta", "title", "base", "template", "noscript"];
            tags.contains(&&*e.name)
        }
        NodeKind::Text(t) => t.trim().is_empty(),
        _ => !w.html.to_ascii_lowercase().contains("<body"),
    };
    let for_body = match body {
        Some(_) => roots.split_off(roots.iter().position(|&n| !in_head(n)).unwrap_or(roots.len())),
        None => Vec::new(),
    };
    let (parent, added, removed) = {
        let mut doc = h.shared.borrow_mut();
        let Some((after, parent)) = w.after.and_then(|a| Some((a, doc.parent(a)?))) else {
            return Ok(JsValue::undefined()); // the script removed itself
        };
        let removed = std::mem::take(&mut w.nodes);
        removed.iter().for_each(|&n| doc.detach(n));
        let next = doc.next_sibling(after);
        for r in roots {
            let new = doc.import_subtree(&parsed, r);
            let _ = doc.insert_before(parent, new, next);
            w.nodes.push(new);
        }
        if let Some(body) = body {
            let first = doc.first_child(body);
            for r in for_body {
                let new = doc.import_subtree(&parsed, r);
                let _ = doc.insert_before(body, new, first);
                w.nodes.push(new);
            }
        }
        (parent, w.nodes.clone(), removed)
    };
    let fresh = fresh_scripts(ctx, &mut w);
    if complete(&w.html) {
        // Done with these: the next text goes after them.
        let after = w.nodes.last().copied().or(w.after);
        w = Writer { after, ..Writer::new(running) };
    }
    with(ctx, |s| s.inline.borrow_mut().push(w));
    super::observer::record_childlist(ctx, parent, added, removed);
    script::start(ctx, fresh);
    Ok(JsValue::undefined())
}

/// The scripts in the writer's nodes not started yet whose end tag is there.
fn fresh_scripts(ctx: &Context, w: &mut Writer) -> Vec<NodeId> {
    let closed = w.html.to_ascii_lowercase().matches("</script").count();
    let mut found = Vec::new();
    with_doc(ctx, |doc| {
        let mut stack: Vec<NodeId> = w.nodes.iter().rev().copied().collect();
        while let Some(n) = stack.pop() {
            if doc.tag_name(n) == Some("script") {
                found.push(n);
            }
            stack.extend(doc.children(n).into_iter().rev());
        }
    });
    found.truncate(closed);
    let new = found.split_off(w.started.min(found.len()));
    w.started += new.len();
    new
}

/// `document.close()`: the document is complete; its `load` is a task.
pub(crate) fn close(this: &JsValue, _args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let h = own_document(this, ctx)?;
    // E154-M4: an empty document has its `<html>`, `<head>` and `<body>` as well.
    if with(ctx, |w| w.whole.borrow().as_ref().is_some_and(|w| w.nodes.is_empty())) == Some(true) {
        whole(ctx, &h, "")?;
    }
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
    Ok(JsValue::undefined())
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
