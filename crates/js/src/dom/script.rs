//! E95-M6: scripts inserted by scripts (HTML §4.12.1 "prepare the script
//! element", simplified). A `<script>` made by `document.createElement` runs
//! when a DOM insertion API connects it: inline at once (nested in the
//! inserting script), external (`src`) fetched through the page's loader and
//! run later — from the timer queue, or before `DOMContentLoaded` / `load`
//! when inserted during loading — then `load` (or `error`, without running)
//! fires at it. Each element runs at most once.
//!
//! Only `createElement`-made scripts can run, those in the content of the
//! document's `<template>`s, and the clones of both (E154-M1): other parser-made
//! ones ran (or not) at load, and `innerHTML` / `insertAdjacentHTML` / `DOMParser`
//! scripts are "already started" per spec.
// shortcut: a clone `Range.cloneContents()` makes never runs; add when a site needs it.
//! E162-M2: it runs when it is there, but one with `async = false` after those before it.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet, VecDeque};
use std::rc::Rc;

use boa_engine::{Context, JsError, JsObject, JsResult, JsValue, NativeFunction};
use starfish_dom::{Document, NodeId};
use starfish_net::{Ticket, Url};

use super::{wrap_node, wrap_opt, DomState, NodeHandle};
use crate::collect::{kind, Kind};

/// Inline scripts nested deeper than this (a script inserting a script that
/// inserts …) are not run, so the native stack stays bounded.
const MAX_DEPTH: u32 = 32;
/// External scripts one [`run_pending`] call runs at most (a chain where each
/// script inserts the next); the rest are left to the timer queue's budget.
const MAX_PENDING_RUN: usize = 1000;

/// The end of the name of a script the page may not read.
pub(crate) const MUTED: &str = "#starfish-muted";

/// A started external script awaiting its fetch and run.
struct Pending {
    id: NodeId,
    /// `None`: an empty or unresolvable `src`, which fires `error`.
    url: Option<Url>,
    /// E145-M3: what the element asked for then.
    asks: super::csp::Asks,
    /// E162-M2: what it waits for; [`poll`] runs it then. `None`: a timer does.
    ticket: Option<Ticket>,
    in_order: bool,
}

/// Per-context dynamic-script state (in `DomState`). Plain data.
#[derive(Default)]
pub(crate) struct ScriptState {
    /// `createElement`-made `<script>`s not yet started (by `NodeId` index).
    fresh: RefCell<HashSet<u32>>,
    /// Started external scripts, in insertion order.
    pending: RefCell<VecDeque<Pending>>,
    /// E162-M2: those whose `async` was set: it is no longer on by itself.
    set_async: RefCell<HashSet<u32>>,
    /// `document.currentScript`.
    current: Cell<Option<NodeId>>,
    /// E105-M3b: `document.readyState` (`None`: "loading").
    ready: Cell<Option<&'static str>>,
    /// Inline-script nesting depth.
    depth: Cell<u32>,
    /// E147-M3: the scripts a script made, and where external ones came from.
    made: RefCell<HashSet<u32>>,
    bases: RefCell<HashMap<u32, Url>>,
    /// E147-M7: the modules `document.write()` made while the document loads: they run
    /// with the `defer` scripts.
    written: RefCell<Vec<NodeId>>,
    /// What the script handed to `frames::eval` keeps.
    pub origin: RefCell<Option<super::module::Origin>>,
    /// E145-M4: where an external script about to run came from, and whether the
    /// page may read it.
    from: RefCell<HashMap<u32, (Url, bool)>>,
    /// The URLs of the scripts it may not read, as their errors name them.
    pub muted: RefCell<HashSet<String>>,
    /// The exception given back last is of such a script, if it names none, or
    /// the promise that is rejected next.
    pub mute: Cell<bool>,
    /// Throws and load failures of dynamic scripts, drained by `lib.rs`.
    pub errors: RefCell<Vec<String>>,
}

fn with<R>(ctx: &Context, f: impl FnOnce(&ScriptState) -> R) -> Option<R> {
    ctx.realm()
        .host_defined()
        .get::<DomState>()
        .map(|s| f(&s.scripts))
}

pub(crate) fn record(ctx: &Context, msg: String) {
    with(ctx, |s| s.errors.borrow_mut().push(msg));
}

/// E108-M2: unless the page handles it.
pub(crate) fn record_throw(ctx: &mut Context, e: &boa_engine::JsError) {
    if let Some(msg) = super::report::exception(ctx, e) {
        record(ctx, msg);
    }
}

/// `document.createElement` made `id`: a `<script>` is not started yet.
pub(crate) fn created(ctx: &Context, doc: &Document, id: NodeId) {
    if doc.tag_name(id) == Some("script") {
        with(ctx, |s| s.fresh.borrow_mut().insert(id.index()));
        with(ctx, |s| s.made.borrow_mut().insert(id.index())); // E147-M3
    }
}

/// E143-M5: the document was parsed: its scripts of a type that does not run are
/// not started, so one that gets another type later still can.
pub(crate) fn scan(ctx: &mut Context) {
    let host = ctx.realm().host_defined();
    let Some(state) = host.get::<DomState>() else {
        return;
    };
    let doc = state.doc.borrow();
    let mut stack = vec![(doc.root(), false)];
    while let Some((n, inert)) = stack.pop() {
        // E210-M2: nor is an empty one, which may get text.
        let empty = || crate::collect::script_src(&doc, n).is_none() && crate::collect::inline_text(&doc, n).is_empty();
        let idle = || inert || kind(&doc, n) == Kind::Other || empty();
        if doc.tag_name(n) == Some("script") && idle() {
            state.scripts.fresh.borrow_mut().insert(n.index());
            state.scripts.made.borrow_mut().insert(n.index()); // no parser runs it
        }
        // E154-M1: what a template holds was not started either.
        let content = doc.template_content_of(n);
        stack.extend(content.into_iter().flat_map(|c| doc.children(c)).map(|c| (c, true)));
        stack.extend(doc.children(n).into_iter().map(|c| (c, inert)));
    }
}

/// E154-M1: the subtree `new` is a clone of `old`, a node of `from` (the document of the
/// current realm or of another frame): the scripts not started yet can run there, too.
pub(crate) fn cloned(ctx: &Context, from: &Rc<RefCell<Document>>, old: NodeId, new: NodeId) {
    let here = ctx.realm().host_defined().get::<DomState>().map(|s| s.doc.clone());
    let Some(to) = here else { return };
    // E198-M5: a CDATA section stays one.
    if Rc::ptr_eq(from, &to) && super::is_cdata(ctx, from, old) {
        if let Some(s) = ctx.realm().host_defined().get::<DomState>() {
            s.cdata.borrow_mut().insert(new.index());
        }
    }
    let mut fresh = Vec::new();
    let find = |s: &DomState| {
        let started = s.scripts.fresh.borrow();
        if started.is_empty() {
            return; // the common case
        }
        let (from, to) = (from.borrow(), to.borrow());
        let mut stack = vec![(old, new)];
        while let Some((old, new)) = stack.pop() {
            if started.contains(&old.index()) {
                fresh.push(new.index());
            }
            stack.extend(from.children(old).into_iter().zip(to.children(new)));
            if let Some(contents) = from.template_content_of(old).zip(to.template_content_of(new)) {
                stack.push(contents);
            }
        }
    };
    crate::frames::with_owner(ctx, from, find);
    with(ctx, |s| {
        s.fresh.borrow_mut().extend(&fresh);
        s.made.borrow_mut().extend(&fresh);
    });
}

/// E99-M3: node `old` of another frame's document (`from`) was adopted as
/// `new` into the current realm's: a not-yet-started script stays one.
pub(crate) fn adopted(ctx: &Context, from: &DomState, old: NodeId, new: NodeId) {
    if from.scripts.fresh.borrow_mut().remove(&old.index()) {
        with(ctx, |s| s.fresh.borrow_mut().insert(new.index()));
    }
    if from.scripts.made.borrow_mut().remove(&old.index()) {
        with(ctx, |s| s.made.borrow_mut().insert(new.index())); // E147-M3
    }
}

/// A DOM insertion API put `added` under `parent` (not HTML fragment parsing,
/// whose scripts never run): prepare every not-yet-started `<script>` that is
/// now connected — `parent` itself (text added to an empty script) and those in
/// the `added` subtrees, in tree order.
pub(crate) fn inserted(ctx: &mut Context, parent: NodeId, added: &[NodeId]) {
    let found: Vec<NodeId> = {
        let hd = ctx.realm().host_defined();
        let Some(state) = hd.get::<DomState>() else {
            return;
        };
        let fresh = state.scripts.fresh.borrow();
        if fresh.is_empty() {
            return; // the common case: no `createElement('script')` waiting
        }
        let doc = state.doc.borrow();
        if !connected(&doc, parent) {
            return;
        }
        let mut found: Vec<NodeId> = Some(parent)
            .into_iter()
            .filter(|p| fresh.contains(&p.index()))
            .collect();
        for &a in added {
            let mut stack = vec![a];
            while let Some(n) = stack.pop() {
                if fresh.contains(&n.index()) {
                    found.push(n);
                }
                stack.extend(doc.children(n).into_iter().rev());
            }
        }
        found
    };
    for id in found {
        // (E232-M1: one before it may have run it already.)
        if with(ctx, |s| s.fresh.borrow().contains(&id.index())) == Some(true) {
            prepare(ctx, id);
        }
    }
}

/// E108-M1: `id` got a `src`: an inserted script that had none starts.
pub(crate) fn src_set(ctx: &mut Context, id: NodeId) {
    inserted(ctx, id, &[]);
}

/// E105-M3b: scripts `document.write()` made start as inserted ones do.
pub(crate) fn start(ctx: &mut Context, scripts: Vec<NodeId>) {
    for &id in &scripts {
        with(ctx, |s| s.fresh.borrow_mut().insert(id.index()));
    }
    for id in scripts {
        prepare(ctx, id);
    }
}

/// The script element running now.
pub(crate) fn running(ctx: &Context) -> Option<NodeId> {
    with(ctx, |s| s.current.get()).flatten()
}

pub(crate) fn ready_state(ctx: &Context) -> &'static str {
    with(ctx, |s| s.ready.get()).flatten().unwrap_or("loading")
}

/// Returns the state before.
pub(crate) fn set_ready(ctx: &Context, state: &'static str) -> &'static str {
    let old = with(ctx, |s| s.ready.replace(Some(state))).flatten();
    old.unwrap_or("loading")
}

pub(crate) fn in_document(ctx: &Context, id: NodeId) -> bool {
    ctx.realm().host_defined().get::<DomState>().is_some_and(|s| connected(&s.doc.borrow(), id))
}

pub(crate) fn connected(doc: &Document, mut id: NodeId) -> bool {
    while let Some(p) = doc.parent(id) {
        id = p;
    }
    id == doc.root()
}

/// "Prepare the script element": inline runs now; external is queued.
fn prepare(ctx: &mut Context, id: NodeId) {
    let Ok(shared) = super::doc_state_shared(ctx) else {
        return;
    };
    let (kind, (src, code)) = {
        let doc = shared.borrow();
        let kind = kind(&doc, id);
        // An earlier script of the same insertion may have moved it out.
        if !connected(&doc, id) || kind == Kind::Other {
            return;
        }
        let of = match crate::collect::script_src(&doc, id) {
            Some(src) => (Some(src.trim().to_string()), String::new()),
            None => (None, crate::collect::inline_text(&doc, id)),
        };
        (kind, of)
    };
    if src.is_none() && code.is_empty() {
        return; // not started: text added later runs it
    }
    with(ctx, |s| s.fresh.borrow_mut().remove(&id.index())); // "already started"
    // E147-M3: a module has its graph now and runs as an external script does.
    match kind {
        Kind::ImportMap => return super::module::import_map(ctx, id),
        Kind::Module => {
            let parser = !by_script(ctx, id);
            if !super::module::start(ctx, &[], &[id], parser) {
                return; // E154-M1: refused
            }
            let waits = parser && super::write::loading(ctx) && {
                shared.borrow().get_attribute(id, "async").is_none()
            };
            if waits {
                with(ctx, |s| s.written.borrow_mut().push(id));
                return;
            }
            return queue(ctx, id, None, Default::default());
        }
        _ => {}
    }
    let Some(src) = src else {
        if super::csp::allows_inline(ctx, "script-src", Some(id), Some(&code)) {
            execute(ctx, id, &code); // E102-M5: else blocked, as if run
        }
        return;
    };
    fetch(ctx, id, &shared, &src);
}

/// E162-M2: the external `async` script `id` of the parser.
pub(crate) fn queue_parsed(ctx: &mut Context, id: NodeId) {
    let Ok(shared) = super::doc_state_shared(ctx) else { return };
    let src = crate::collect::script_src(&shared.borrow(), id).map(|s| s.trim().to_string());
    fetch(ctx, id, &shared, &src.unwrap_or_default());
}

fn fetch(ctx: &mut Context, id: NodeId, shared: &Rc<RefCell<Document>>, src: &str) {
    let url = match ctx.realm().host_defined().get::<DomState>() {
        Some(s) if !src.is_empty() => s.document_base().join(src).ok(),
        _ => None,
    };
    let asks = super::csp::asks(&shared.borrow(), id);
    queue(ctx, id, url, asks);
}

/// E147-M3: whether a script made `id`, not the parser.
pub(crate) fn by_script(ctx: &Context, id: NodeId) -> bool {
    with(ctx, |s| s.made.borrow().contains(&id.index())) == Some(true)
}

/// E162-M2: `isAsync(script, set)`: whether `async` is on by itself: a script made it
/// and nobody set it. With `set`, it is not from now on.
pub(crate) fn is_async(_t: &JsValue, a: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let id = NodeHandle::from_this(a.first().unwrap_or(&JsValue::undefined()))?.id;
    if a.get(1).is_some_and(JsValue::to_boolean) {
        with(ctx, |s| s.set_async.borrow_mut().insert(id.index()));
    }
    Ok(async_by_itself(ctx, id).into())
}

fn async_by_itself(ctx: &Context, id: NodeId) -> bool {
    by_script(ctx, id) && with(ctx, |s| s.set_async.borrow().contains(&id.index())) == Some(false)
}

/// The external script `id` runs in a task.
fn queue(ctx: &mut Context, id: NodeId, url: Option<Url>, asks: super::csp::Asks) {
    let marked = super::doc_state_shared(ctx).is_ok_and(|d| {
        d.borrow().get_attribute(id, "async").is_some()
    });
    let in_order = !marked && !async_by_itself(ctx, id);
    let own = url.as_ref().and_then(|u| super::csp::start(ctx, Some(id), &asks, ("script-src", u)));
    let before = with(ctx, |s| {
        let pending = s.pending.borrow();
        let last = pending.iter().rev().find(|p| p.in_order && in_order);
        last.and_then(|p| p.ticket.clone())
    });
    let ticket = own.or(before.flatten());
    let waits = ticket.is_some();
    let new = Pending { id, url, asks, ticket, in_order };
    with(ctx, |s| s.pending.borrow_mut().push_back(new));
    if waits {
        return;
    }
    // One zero-delay task per script; each runs the oldest pending one of these, so a
    // script already run by `run_pending` leaves its task a no-op.
    let task = NativeFunction::from_fn_ptr(|_, _, ctx| {
        run_next(ctx, Some(false));
        Ok(JsValue::undefined())
    })
    .to_js_function(ctx.realm());
    super::timer::enqueue(ctx, JsObject::from(task), 0, None, false, &[]);
}

/// E145-M4: the script of `id` came from this URL, and the page may read it (or not).
pub(crate) fn came_from(ctx: &Context, id: NodeId, from: Option<(Url, bool)>) {
    let Some((mut url, readable)) = from else { return };
    with(ctx, |s| {
        if !readable {
            // Another name than the same file has when the page may read it.
            url.set_fragment(Some(&MUTED[1..]));
            s.muted.borrow_mut().insert(url.to_string());
        }
        s.from.borrow_mut().insert(id.index(), (url, readable));
    });
}

/// Evaluate `code` with `document.currentScript` = `id`.
pub(crate) fn eval_as(ctx: &mut Context, id: Option<NodeId>, code: &str) -> JsResult<JsValue> {
    let prev = with(ctx, |s| s.current.replace(id)).flatten();
    // E147-M3: for what it `import()`s.
    if let (Some(id), Ok(doc)) = (id, super::doc_state_shared(ctx)) {
        let base = with(ctx, |s| s.bases.borrow_mut().remove(&id.index())).flatten();
        let own = || ctx.realm().host_defined().get::<DomState>().map(|s| s.document_base());
        // (To find that goes through the document, which each inserted script changed.)
        // shortcut: code that puts the word together for `eval` gets the later base.
        let base = base.or_else(|| code.contains("import").then(own).flatten());
        let parser = !by_script(ctx, id);
        let origin = super::module::Origin::of(&doc.borrow(), id, base, parser);
        with(ctx, |s| s.origin.replace(Some(origin)));
    }
    // E99-M3: on an empty environment stack, in this realm.
    let from = |s: &ScriptState| s.from.borrow_mut().remove(&id?.index());
    let (url, readable) = with(ctx, from).flatten().unzip();
    let r = crate::frames::eval_from(ctx, code, url);
    with(ctx, |s| s.mute.set(r.is_err() && readable == Some(false)));
    with(ctx, |s| s.current.set(prev));
    r
}

/// E147-M7: run the modules `document.write()` made that come before `next` in the
/// document, or all.
pub(crate) fn run_written(ctx: &mut Context, next: Option<NodeId>) {
    if with(ctx, |s| s.written.borrow().is_empty()) != Some(false) {
        return; // the common case
    }
    let due = with(ctx, |s| std::mem::take(&mut *s.written.borrow_mut())).unwrap_or_default();
    let Ok(shared) = super::doc_state_shared(ctx) else {
        return;
    };
    let before: HashSet<NodeId> = {
        let doc = shared.borrow();
        let mut stack = vec![doc.root()];
        let walk = std::iter::from_fn(|| {
            let n = stack.pop()?;
            stack.extend(doc.children(n).into_iter().rev());
            Some(n).filter(|&n| Some(n) != next)
        });
        walk.collect()
    };
    let (due, rest): (Vec<_>, Vec<_>) =
        due.into_iter().partition(|id| next.is_none() || before.contains(id));
    with(ctx, |s| s.written.borrow_mut().extend(rest));
    for id in due {
        super::module::run(ctx, id);
    }
}

/// E147-M3: what the external script `id` `import()`s is relative to `base`.
pub(crate) fn based_at(ctx: &Context, id: NodeId, base: Option<Url>) {
    let base = base.map(|base| (id.index(), base));
    with(ctx, |s| s.bases.borrow_mut().extend(base));
}

/// E147-M3: `f` with no script element running: a module.
pub(crate) fn outside<R>(ctx: &mut Context, f: impl FnOnce(&mut Context) -> R) -> R {
    let prev = with(ctx, |s| s.current.take()).flatten();
    let r = f(ctx);
    with(ctx, |s| s.current.set(prev));
    r
}

/// E154-M4: the microtask checkpoint after script `id` ran: it is still
/// `document.currentScript` there (HTML "execute the script element").
pub(crate) fn checkpoint(ctx: &mut Context, id: NodeId, f: impl FnMut(&mut Context, &JsError)) {
    let prev = with(ctx, |s| s.current.replace(Some(id))).flatten();
    crate::run_jobs(ctx, f);
    with(ctx, |s| s.current.set(prev));
}

fn execute(ctx: &mut Context, id: NodeId, code: &str) {
    let depth = with(ctx, |s| s.depth.get()).unwrap_or(0);
    if depth >= MAX_DEPTH {
        record(ctx, "inserted scripts nested too deeply".into());
        return;
    }
    with(ctx, |s| s.depth.set(depth + 1));
    if let Err(e) = eval_as(ctx, Some(id), code) {
        record_throw(ctx, &e);
    }
    with(ctx, |s| s.depth.set(depth));
}

/// Fetch and run the oldest pending external script, then fire `load` at it
/// (or `error`, without running). `false`: nothing pending.
/// (E162-M2: the oldest that is there. `waited`: of those that had to be waited for, or
/// of the others: a timer that ran one of the first would leave its own to nobody.)
fn run_next(ctx: &mut Context, waited: Option<bool>) -> bool {
    let next = with(ctx, |s| {
        let mut pending = s.pending.borrow_mut();
        let mine = |&i: &usize| waited.is_none_or(|w| pending[i].ticket.is_some() == w);
        let at = ready(&pending).find(mine)?;
        pending.remove(at)
    });
    run_one(ctx, next.flatten())
}

/// The places of those that can run now.
fn ready(pending: &VecDeque<Pending>) -> impl Iterator<Item = usize> + '_ {
    let mut held = false;
    let can = move |(_, p): &(usize, &Pending)| {
        let can = p.ticket.as_ref().is_none_or(Ticket::is_done) && !(p.in_order && held);
        held |= p.in_order;
        can
    };
    pending.iter().enumerate().filter(can).map(|(i, _)| i)
}

/// E162-M3: does one hold up the `load` event of the document?
pub(crate) fn loads(s: &DomState) -> bool {
    !s.scripts.pending.borrow().is_empty()
}

/// E162-M2: a task for each script that has come, and whether any is waited for.
pub(crate) fn poll(ctx: &Context) -> (Vec<crate::tasks::Task>, bool) {
    let (n, live) = with(ctx, |s| {
        let pending = s.pending.borrow();
        let waits = |p: &Pending| p.ticket.is_some();
        let come = ready(&pending).filter(|&i| waits(&pending[i])).count();
        (come, pending.iter().any(waits))
    })
    .unwrap_or_default();
    let run = |ctx: &mut Context| {
        run_next(ctx, Some(true));
    };
    ((0..n).map(|_| Box::new(run) as crate::tasks::Task).collect(), live)
}

fn run_one(ctx: &mut Context, next: Option<Pending>) -> bool {
    let id = next.as_ref().map(|p| p.id);
    let ran = run_pending_one(ctx, next);
    if let Some(id) = id {
        super::write::ran(ctx, id); // E170-M2
    }
    ran
}

/// E170-M2: does `id`, which a parser started, keep it from going on: an external script
/// without `async` or `defer` that has not run?
pub(crate) fn holds(ctx: &mut Context, id: NodeId) -> bool {
    let Ok(shared) = super::doc_state_shared(ctx) else { return false };
    let doc = shared.borrow();
    let free = |a| doc.get_attribute(id, a).is_some();
    kind(&doc, id) == Kind::Classic
        && !free("async")
        && !free("defer")
        && with(ctx, |s| s.pending.borrow().iter().any(|p| p.id == id)) == Some(true)
}

fn run_pending_one(ctx: &mut Context, next: Option<Pending>) -> bool {
    let Some(Pending { id, url, asks, .. }) = next else {
        return false;
    };
    if super::module::run(ctx, id) {
        return true; // E147-M3
    }
    // E98-M2: `<script charset>`, else the document's encoding.
    let fallback = super::doc_state_shared(ctx).ok().map(|d| {
        let d = d.borrow();
        d.get_attribute(id, "charset")
            .map_or(d.encoding().to_string(), str::to_string)
    });
    let fallback = fallback.as_deref().unwrap_or("UTF-8");
    // E102-M5: a URL CSP blocks, or a `nosniff` non-script, is a failed load.
    // E145-M3: also what else its element asks for in vain.
    let mut from = None;
    let loaded = match &url {
        Some(url) => match super::csp::load(ctx, Some(id), &asks, ("script-src", url), true) {
            Ok((r, _)) if r.blocked_by_nosniff(true) => Err(format!(
                "failed to load script {url}: nosniff and not JavaScript"
            )),
            Ok((r, readable)) => {
                from = Some((url.clone(), readable));
                based_at(ctx, id, Some(crate::collect::base_of(&r, url, readable)));
                let ct = r.content_type.as_deref();
                Ok(starfish_net::decode_subresource(&r.bytes, ct, fallback))
            }
            Err(e) => Err(format!("failed to load script {url}: {e}")),
        },
        None => Err("failed to load script: bad src".to_string()),
    };
    match loaded {
        Ok(code) => {
            came_from(ctx, id, from);
            execute(ctx, id, &code);
            checkpoint(ctx, id, record_throw);
            fire(ctx, id, "load");
        }
        Err(msg) => {
            record(ctx, msg);
            fire(ctx, id, "error");
        }
    }
    true
}

/// Run every pending external script (bounded), with a microtask checkpoint
/// after each — called before `DOMContentLoaded` and `load`, as async
/// scripts inserted during loading delay the `load` event.
/// E162-M2: with `wait`, also those that are on their way still.
pub(crate) fn run_pending(ctx: &mut Context, wait: bool) {
    for _ in 0..MAX_PENDING_RUN {
        let ran = if wait {
            let next = with(ctx, |s| s.pending.borrow_mut().pop_front());
            run_one(ctx, next.flatten())
        } else {
            run_next(ctx, None)
        };
        if !ran {
            break;
        }
        crate::run_jobs(ctx, record_throw); // E150-M8
    }
}

/// Fire a non-bubbling `ty` event at script `id`. E99-M3: also an
/// `<iframe>`'s `load`.
pub(crate) fn fire(ctx: &mut Context, id: NodeId, ty: &str) {
    let (Ok(el), Ok(shared)) = (wrap_node(id, ctx), super::doc_state_shared(ctx)) else {
        return;
    };
    let target = JsValue::from(el);
    let ev = super::event::build_event(ty, false, ctx);
    super::event::set_hidden(&ev, "trusted", true, ctx); // E143-M5
    super::event::set_target(&ev, target.clone(), ctx); // E107-M4
    super::event::fire_at(&NodeHandle { shared, id }, ty, &ev, &target, ctx);
}

/// `document.currentScript`: the script element running now, else null.
pub(crate) fn current(_this: &JsValue, _a: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let id = with(ctx, |s| s.current.get()).flatten();
    // E230-M3: none for one in a shadow tree.
    let shared = super::doc_state_shared(ctx)?;
    let id = id.filter(|&id| shared.borrow().enclosing_shadow_root(id).is_none());
    wrap_opt(id, ctx)
}

#[cfg(test)]
mod e95_tests {
    use std::cell::RefCell;
    use std::rc::Rc;

    use starfish_net::{LoadError, Resource, ResourceLoader, Url};

    use crate::{run_scripts, ScriptOutcome, ScriptSession};

    /// Serves `files` (by URL path) and logs every fetched path; others 404.
    struct Files(
        &'static [(&'static str, &'static str)],
        RefCell<Vec<String>>,
    );

    impl ResourceLoader for Files {
        fn fetch(&self, url: &Url) -> Result<Resource, LoadError> {
            self.1.borrow_mut().push(url.path().to_string());
            match self.0.iter().find(|(p, _)| *p == url.path()) {
                Some((_, code)) => Ok(Resource {
                    bytes: code.as_bytes().to_vec(),
                    content_type: None,
                    final_url: None,
                    headers: Vec::new(),
                }),
                None => Err(LoadError::NotFound(url.clone())),
            }
        }
    }

    fn base() -> Url {
        Url::parse("http://h/d/index.html").unwrap()
    }

    fn run(html: &str, files: &Files) -> ScriptOutcome {
        let mut doc = starfish_html::parse(html);
        run_scripts(&mut doc, &base(), files, Rc::new(Vec::new()), 800.0)
    }

    fn lines(out: &ScriptOutcome) -> Vec<&str> {
        out.console.iter().map(|m| m.text.as_str()).collect()
    }

    #[test]
    fn created_external_script_runs_then_onload() {
        let files = Files(
            &[(
                "/d/a.js",
                "window.A = 1; console.log('a.js', document.currentScript.src)",
            )],
            RefCell::default(),
        );
        let out = run(
            "<script>var s = document.createElement('script'); s.src = 'a.js';\
             s.onload = function (e) { console.log('onload', window.A, e.type, e.target === s) };\
             document.head.appendChild(s); console.log('appended', typeof window.A);\
             document.addEventListener('DOMContentLoaded', function () { console.log('dcl') });</script>",
            &files,
        );
        assert!(out.errors.is_empty(), "{:?}", out.errors);
        assert_eq!(
            lines(&out),
            [
                "appended undefined",
                "a.js http://h/d/a.js",
                "onload 1 load true",
                "dcl"
            ]
        );
    }

    #[test]
    fn inserted_inline_script_runs_at_insertion() {
        let files = Files(&[], RefCell::default());
        let out = run(
            "<body><script id=outer>console.log(document.currentScript.id);\
             var s = document.createElement('script'); s.id = 'in';\
             s.text = 'window.B = document.currentScript.id';\
             var d = document.createElement('div'); d.appendChild(s);\
             console.log(typeof window.B);\
             document.body.appendChild(d); console.log(window.B, document.currentScript.id);\
             var t = document.createElement('script'); t.type = 'text/plain'; t.text = 'window.C = 1';\
             document.body.append(t); console.log(typeof window.C);</script>",
            &files,
        );
        assert!(out.errors.is_empty(), "{:?}", out.errors);
        assert_eq!(lines(&out), ["outer", "undefined", "in outer", "undefined"]);
    }

    #[test]
    fn inner_html_scripts_never_run() {
        let files = Files(&[], RefCell::default());
        let out = run(
            "<div id=d></div><script>var d = document.getElementById('d');\
             d.innerHTML = '\\x3cscript\\x3ewindow.X = 1\\x3c/script\\x3e';\
             d.insertAdjacentHTML('beforeend', '\\x3cscript src=x.js\\x3e\\x3c/script\\x3e');\
             document.body.appendChild(d.firstChild); console.log(typeof window.X);</script>",
            &files,
        );
        assert_eq!(lines(&out), ["undefined"]);
        assert!(files.1.borrow().is_empty());
    }

    #[test]
    fn missing_script_fires_error_and_does_not_run() {
        let files = Files(&[], RefCell::default());
        let out = run(
            "<script>var s = document.createElement('script'); s.src = 'missing.js';\
             s.onload = function () { console.log('load') };\
             s.addEventListener('error', function () { console.log('listener') });\
             s.onerror = function () { console.log('error') };\
             document.head.appendChild(s);</script>",
            &files,
        );
        assert_eq!(lines(&out), ["listener", "error"]);
        assert_eq!(out.errors.len(), 1);
        assert!(out.errors[0].message.contains("missing.js"));
    }

    #[test]
    fn a_script_runs_once() {
        let files = Files(&[("/d/a.js", "console.log('a')")], RefCell::default());
        let out = run(
            "<body><script>var s = document.createElement('script'); s.text = 'console.log(\"i\")';\
             document.body.appendChild(s); s.remove(); document.body.appendChild(s);\
             var e = document.createElement('script'); e.src = 'a.js';\
             document.head.appendChild(e); document.body.appendChild(e);</script>",
            &files,
        );
        assert!(out.errors.is_empty(), "{:?}", out.errors);
        assert_eq!(lines(&out), ["i", "a"]);
        assert_eq!(*files.1.borrow(), ["/d/a.js"]);
    }

    /// E210-M2: an empty script runs when it gets text, and what its events write has a place.
    #[test]
    fn empty_scripts_wait_and_load_handlers_write() {
        let files = Files(&[("/d/a.js", "0")], RefCell::default());
        let out = run(
            "<body><script id=a></script><script id=b> </script><script for=window event=onclick>console.log(1)</script>\
             <script language=vbscript>console.log(2)</script>\
             <script>a.text = 'console.log(3)'; b.text = 'console.log(4)'; a.append('x', document.createElement('i'));\
             console.log(a.text)</script>\
             <script src='a.js' onload=\"document.write('<i id=w></i>')\"></script><p id=p></p>\
             <script>console.log(w.nextSibling.id)</script>",
            &files,
        );
        assert!(out.errors.is_empty(), "{:?}", out.errors);
        assert_eq!(lines(&out), ["3", "console.log(3)x", "p"]);
    }

    /// After load: a timer or a host-dispatched click inserting scripts runs
    /// them from the timer queue, in insertion order.
    #[test]
    fn scripts_inserted_after_load_run() {
        let files = Rc::new(Files(
            &[
                ("/d/a.js", "console.log('a')"),
                ("/d/b.js", "console.log('b')"),
            ],
            RefCell::default(),
        ));
        let doc = starfish_html::parse(
            "<button id=k></button><script>function add(src) {\
             var s = document.createElement('script'); s.src = src; document.head.appendChild(s) }\
             setTimeout(function () { add('a.js') }, 5);\
             document.getElementById('k').addEventListener('click', function () {\
             add('b.js'); add('a.js') });</script>",
        );
        let (mut session, out) =
            ScriptSession::start(doc, &base(), files, Rc::new(Vec::new()), 800.0);
        assert_eq!(lines(&out), ["a"]);
        let k = {
            let doc = session.document();
            let mut stack = vec![doc.root()];
            let mut k = None;
            while let Some(n) = stack.pop() {
                if doc.get_attribute(n, "id") == Some("k") {
                    k = Some(n);
                }
                stack.extend(doc.children(n));
            }
            k.unwrap()
        };
        let ev = session.dispatch_event(k, "click");
        let got: Vec<&str> = ev.console.iter().map(|m| m.text.as_str()).collect();
        assert_eq!(got, ["b", "a"]);
    }
}
