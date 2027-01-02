//! E99-M3: child frames on the script side. Every `<iframe>` of a page that
//! has a script context runs in that page's Boa `Context`, in a realm of its
//! own: its own global object, `Document`, [`DomState`], listeners. Objects
//! cross freely between realms (a native function runs in the realm it was
//! made in, so it always sees its own document), which is what
//! `iframe.contentWindow.foo` and `parent.document` need.
//!
//! Each realm carries a [`FrameState`]: its parent realm and its child
//! frames. The children are re-derived from the document ([`sync`]) when its
//! mutation version changed — an inserted `<iframe>` or a changed `src` /
//! `srcdoc` queues a load, a removed one drops its frame. Loads run as
//! tasks of the page's event loop ([`run_loads`], called from `lib.rs`):
//! fetch, parse, a new realm, the document's scripts, `DOMContentLoaded` /
//! `load` in the frame, then `load` at the `<iframe>` element. A frame read
//! before its load ran gets an empty `about:blank` realm at once.
//!
//! `frames.js` builds the script-visible members over the natives here.
//!
//! Realms and Boa 0.21: `Context::enter_realm` switches the realm and the
//! global environment, a native call switches the realm only, and
//! `Context::eval` runs a script on top of whatever scopes the calling
//! script has on the environment stack (its own scope indices are then
//! off). So everything here that enters a realm or sets one up runs either
//! from the event loop (no script on the stack) or from a native that
//! `frames.js` calls through [`CLEAN`]: a function of the same realm with
//! an empty environment stack.
// shortcut: a frame's window object is its realm's global, so a navigation
// (a new realm) changes `contentWindow`'s identity and a window reference
// kept across it is stale; put a `WindowProxy` in front when a page keeps
// one.
// shortcut: `otherWindow.eval(…)` / `new otherWindow.Function(…)` called
// from another realm's script compile in the callee's realm but run with
// the caller's global lexical environment (the builtins are natives, see
// above): `var` / function globals and property lookups are the callee's,
// but a name of a top-level `let` / `const` / `class` of the callee's
// scripts reads the caller's slot (or panics in Boa when it has fewer).
// Scripts and handlers this crate evaluates go through `eval` below and
// are not affected. Revisit after a Boa upgrade.

use std::cell::{Cell, RefCell};
use std::collections::hash_map::{DefaultHasher, HashMap};
use std::collections::VecDeque;
use std::hash::{Hash, Hasher};
use std::rc::Rc;

use boa_engine::object::ObjectInitializer;
use boa_engine::realm::Realm;
use boa_engine::{
    Context, Finalize, JsData, JsObject, JsResult, JsString, JsValue, NativeFunction, Trace,
};
use starfish_dom::{Document, NodeId};
use starfish_net::csp::{sandbox_policies, Asker, Csp};
use starfish_net::{LoadError, Ticket, Url};

use crate::dom::joint::{Entry, How, Joint, Nav};
use crate::dom::{self, DomState, NodeHandle};
use crate::tasks::{self, Task};
use crate::{FrameSnapshot, HostRequest, ScriptError};

const SHIM: &str = include_str!("frames.js");
/// `clean(f, a, b)`: a function made at the top level of a script (so it
/// captured no scope) that needs no scope of its own — while it runs, the
/// environment stack is empty and the global environment is its realm's.
const CLEAN: &str = "(function (f, a, b) { 'use strict'; return f(a, b); })";

/// A frame nested deeper than this stays empty.
const MAX_DEPTH: u32 = 8;
/// Frame loads between two budget resets (an `onload` that sets `src` again
/// must not hang the load-time drain).
const MAX_LOADS: u32 = 1000;
/// E143-M11: a frame whose scripts, as they load, load it again (move it, set its
/// `src`, go elsewhere) has the same document so often in such a row.
const MAX_AGAIN: u32 = 20;

/// What a queued load fetches.
#[derive(Clone)]
pub(crate) enum Load {
    /// What the element's `srcdoc` / `src` attributes say.
    Attrs,
    /// `location.href = …` / `location.reload()` in the frame; E99-M5: or
    /// the user followed a link / submitted a form there (with the POST
    /// body, as (content type, bytes)). E143-M9: and the document that asked.
    Url(Url, Option<(String, Vec<u8>)>, Option<Box<Asker>>),
    /// E233-M1: back to a document of a `srcdoc`.
    Srcdoc(String),
}

/// E143-M9: a browsing context of the page: a frame, by its embedding realm and
/// `<iframe>` element, or the window.
type Target = Option<(Realm, NodeId)>;

/// One `<iframe>` of a realm's document.
#[derive(Trace, Finalize)]
struct Child {
    #[unsafe_ignore_trace]
    element: NodeId,
    /// The `src` and `srcdoc` attributes the queued / last load is for.
    #[unsafe_ignore_trace]
    key: (Option<String>, Option<String>),
    /// `window.name` in it: the `name` attribute the frame was made with, or what a script
    /// there `renamed` it to.
    #[unsafe_ignore_trace]
    name: String,
    #[unsafe_ignore_trace]
    renamed: bool,
    /// The `name` attribute.
    #[unsafe_ignore_trace]
    named: Option<String>,
    /// `None` until the frame is loaded or first read.
    realm: Option<Realm>,
    /// `realm` is the initial `about:blank` document.
    #[unsafe_ignore_trace]
    initial: bool,
    #[unsafe_ignore_trace]
    pending: Option<Load>,
    /// E233-M1: what `pending` does to the history, which window of it this is, and
    /// whether no other document than the initial one was in it yet.
    #[unsafe_ignore_trace]
    how: How,
    /// E233-M3: the document there had its `beforeunload` for `pending`.
    #[unsafe_ignore_trace]
    asked: bool,
    #[unsafe_ignore_trace]
    nav: Nav,
    #[unsafe_ignore_trace]
    blank: bool,
    /// E162-M3: what `pending` waits for.
    #[unsafe_ignore_trace]
    ticket: Option<Ticket>,
    /// E162-M3: the frame shows its document, but its `load` event is still to come;
    /// see [`again`] for what it loaded, and whether the document is a new one.
    #[unsafe_ignore_trace]
    loading: Option<(u64, bool)>,
    /// E167-M1: what scripts have of the frame's window, whatever document it shows.
    window: Option<JsObject>,
}

impl Child {
    /// What `window[name]` and `target` find it by.
    fn called(&self) -> &str {
        if self.renamed { &self.name } else { self.named.as_deref().unwrap_or("") }
    }
}

/// Realm host-defined state next to [`DomState`]: where the realm sits in
/// the page's frame tree.
#[derive(Trace, Finalize, JsData)]
pub(crate) struct FrameState {
    /// The realm's global object (its window).
    global: JsObject,
    /// The embedding realm; `None` for the page's top window.
    parent: Option<Realm>,
    /// The `<iframe>` element in the parent's document.
    #[unsafe_ignore_trace]
    element: Option<NodeId>,
    #[unsafe_ignore_trace]
    depth: u32,
    /// The origin, serialized; two realms are same-origin when equal.
    #[unsafe_ignore_trace]
    origin: String,
    children: boa_gc::GcRefCell<Vec<Child>>,
    /// The document's mutation version `children` was derived at.
    #[unsafe_ignore_trace]
    scanned: Cell<Option<u64>>,
    /// E144-M14: how many nodes of the document [`sync`] looked at for an
    /// `<iframe>`, and whether one was among them.
    #[unsafe_ignore_trace]
    iframes: Cell<(u32, bool)>,
    /// E144-M8: in the top realm: the realms custom elements of other realms
    /// moved to. Such an element outlives a frame that is removed.
    kept: boa_gc::GcRefCell<Vec<Realm>>,
    /// Loads run since the last [`reset_budget`] (counted in the top realm).
    #[unsafe_ignore_trace]
    loads: Cell<u32>,
    /// E231-M5: the parent's document and viewport [`fit`] last saw.
    #[unsafe_ignore_trace]
    fitted: Cell<Option<(u64, u32, u32)>>,
    /// E143-M11: the loads (a hash) of each child frame that is in such a row, and
    /// how often each was made.
    #[unsafe_ignore_trace]
    again: RefCell<HashMap<NodeId, HashMap<u64, u32>>>,
    /// The realm's [`CLEAN`] function and the native [`eval`] runs through
    /// it (set by [`install`]).
    clean: boa_gc::GcRefCell<Option<(JsObject, JsObject)>>,
    /// E166-M1: the proxies `frames.js` has for the windows of other origins, by window.
    /// The realms of an origin share them: each window is one object to its scripts.
    /// And the function that makes one for this realm.
    views: boa_gc::GcRefCell<Option<(JsObject, JsObject)>>,
    /// The script [`eval`] hands to that native.
    #[unsafe_ignore_trace]
    code: RefCell<Option<(String, Option<Url>)>>,
    /// E195-M1: until when (ms of the page's clock) what the user last did counts; `None`:
    /// they did nothing here yet.
    #[unsafe_ignore_trace]
    active: Cell<Option<u64>>,
    /// E233-M4: in the top realm: `window.name`.
    #[unsafe_ignore_trace]
    name: RefCell<String>,
    /// E233-M1: in the top realm: the history of the page.
    #[unsafe_ignore_trace]
    joint: RefCell<Option<Joint>>,
    /// The document's window and document in it.
    #[unsafe_ignore_trace]
    spot: Cell<(Nav, u32)>,
    /// The frames the document had when it was left, for the ones it makes now.
    #[unsafe_ignore_trace]
    nested: RefCell<VecDeque<Nav>>,
    /// Whether it is completely loaded, its `load` event over.
    #[unsafe_ignore_trace]
    done: Cell<bool>,
    /// E233-M3: `pageshow` came and `pagehide` did not yet; its `beforeunload` runs.
    #[unsafe_ignore_trace]
    showing: Cell<bool>,
    #[unsafe_ignore_trace]
    asking: Cell<bool>,
    /// In the top realm: `beforeunload` came, for where a script sends the page.
    #[unsafe_ignore_trace]
    asked: Cell<bool>,
}

/// E145-M9: what a global object is made with (`dom::csp::Hooks`): its realm, for as
/// long as anyone has the window, in the page or not. Scripts cannot reach it.
#[derive(Default, Trace, Finalize, JsData)]
pub(crate) struct Window(boa_gc::GcRefCell<Option<Realm>>);

/// Give the current realm its place, and its window the way back to it.
fn place(ctx: &Context, state: FrameState) {
    let realm = ctx.realm().clone();
    if let Some(window) = state.global.downcast_ref::<Window>() {
        *window.0.borrow_mut() = Some(realm.clone());
    }
    realm.host_defined_mut().insert(state);
}

fn host<R>(realm: &Realm, f: impl FnOnce(&FrameState, &DomState) -> R) -> Option<R> {
    let host = realm.host_defined();
    Some(f(host.get::<FrameState>()?, host.get::<DomState>()?))
}

/// E154-M1: `f` with what the document `doc` of a frame of the page has.
pub(crate) fn with_owner<R>(
    ctx: &Context,
    doc: &Rc<RefCell<Document>>,
    f: impl FnOnce(&DomState) -> R,
) -> Option<R> {
    let owns = |r: &Realm| host(r, |_, ds| Rc::ptr_eq(&ds.doc, doc)) == Some(true);
    let here = ctx.realm();
    if owns(here) {
        return host(here, |_, ds| f(ds)); // the common case
    }
    let owner = subtree(&top_of(here)).into_iter().find(owns)?;
    host(&owner, |_, ds| f(ds))
}

/// `url`'s origin as a comparison key. An opaque origin is unique.
// shortcut: every `file:` document is one origin (so local pages can script
// their frames); tighten when `file:` pages need isolating.
fn origin_of(url: &Url) -> String {
    thread_local!(static OPAQUE: Cell<u64> = const { Cell::new(0) });
    if url.scheme() == "file" {
        return "file://".into();
    }
    let origin = url.origin();
    if origin.is_tuple() {
        return origin.ascii_serialization();
    }
    format!("null#{}", OPAQUE.with(|n| n.replace(n.get() + 1)))
}

/// E143-M9: the origin of a document at `url` in a context of its own (an opaque
/// one is another at each call).
pub(crate) fn window_origin(url: &Url, doc: &Document) -> String {
    let opaque = Csp::of(doc.csp()).sandboxed("allow-same-origin");
    if opaque { origin_of(&blank_url()) } else { origin_of(url) }
}

thread_local! {
    /// E143-M9: what `window_origin` said of the document whose context is made
    /// next, when it was asked before that.
    pub(crate) static KNOWN_ORIGIN: RefCell<Option<String>> = const { RefCell::new(None) };
}

/// E143-M9: the document of `realm`, as one that asks for a navigation.
pub(crate) fn asker(realm: &Realm) -> Option<Asker> {
    host(realm, |fs, ds| Asker {
        origin: fs.origin.clone(),
        csp: ds.doc.borrow().csp().cloned(),
    })
}

/// E143-M9: whether the document of `realm` may run a `javascript:` URL that
/// `asker` asked for.
pub(crate) fn may_run(realm: &Realm, asker: Option<&Asker>) -> bool {
    let may = |a: &Asker| host(realm, |fs, ds| a.may_run(&fs.origin, ds.doc.borrow().csp()));
    asker.and_then(may) == Some(true)
}

/// E143-M10: the realm of the page whose document is `doc`.
pub(crate) fn realm_with(ctx: &Context, doc: &Rc<RefCell<Document>>) -> Option<Realm> {
    let has = |r: &Realm| host(r, |_, ds| Rc::ptr_eq(&ds.doc, doc)) == Some(true);
    let own = Some(ctx.realm().clone()).filter(has);
    own.or_else(|| subtree(&top_of(ctx.realm())).into_iter().find(has))
}

fn place_of(realm: &Realm) -> Target {
    host(realm, |fs, _| fs.parent.clone().zip(fs.element)).flatten()
}

/// E143-M9: may the document of `source` navigate `target`? Itself and the
/// frames in it always, the window unless a sandbox forbids it; of the others
/// one that is, or is in, a document of its own origin, and none when it is
/// sandboxed (HTML §7.4.2.4, and "familiar with").
fn may_navigate(source: &Realm, target: &Target) -> bool {
    let sandboxed = |allow: &str| {
        host(source, |_, ds| Csp::of(ds.doc.borrow().csp()).sandboxed(allow)) != Some(false)
    };
    let own = place_of(source);
    let Some((parent, element)) = target else {
        return own.is_none() || !sandboxed("allow-top-navigation");
    };
    if own.is_some_and(|(p, e)| p == *parent && e == *element) {
        return true;
    }
    let up = |r: &Realm| host(r, |fs, _| fs.parent.clone()).flatten();
    let above: Vec<Realm> = std::iter::successors(Some(parent.clone()), up).collect();
    if above.contains(source) {
        return true;
    }
    let origin = |r: &Realm| host(r, |fs, _| fs.origin.clone());
    let own = origin(source);
    let shown = with_child(parent, *element, |c| c.realm.clone()).flatten();
    !sandboxed("") && shown.iter().chain(&above).any(|r| origin(r) == own)
}

/// The current realm's document.
fn host_doc<R>(ctx: &Context, f: impl FnOnce(&Document) -> R) -> Option<R> {
    let host = ctx.realm().host_defined();
    let doc = host.get::<DomState>()?.doc.try_borrow().ok()?;
    Some(f(&doc))
}

fn blank_url() -> Url {
    Url::parse("about:blank").expect("a valid URL")
}

/// E99-M6: enter `realm` to run its scripts, telling `message.rs` whose
/// window that is (the sender of a `postMessage` made meanwhile).
pub(crate) fn enter(ctx: &mut Context, realm: Realm) -> (Realm, Option<JsObject>) {
    let old = ctx.enter_realm(realm);
    (old, dom::message::enter_window(Some(ctx.global_object())))
}

pub(crate) fn leave(ctx: &mut Context, (realm, window): (Realm, Option<JsObject>)) {
    ctx.enter_realm(realm);
    dom::message::enter_window(window);
}

/// E145-M10: the realm of the window whose script is running (HTML's "incumbent"). It is
/// of the origin of the current one, always: only scripts of that get here, so another
/// one that was entered is not who asks.
pub(crate) fn entered(ctx: &Context) -> Realm {
    let entry = match dom::message::entry_window() {
        Some(w) => realm_of(ctx, Some(&w.into())),
        None => Some(top_of(ctx.realm())),
    };
    let origin = |r: &Realm| host(r, |fs, _| fs.origin.clone());
    let own = entry.filter(|r| r == ctx.realm() || origin(r) == origin(ctx.realm()));
    own.unwrap_or_else(|| ctx.realm().clone())
}

/// Has this thread made a frame?
pub(crate) fn any() -> bool {
    FRAMES.get()
}

/// E145-M10: the window to run a callback as that is registered now (a job's, a timer's,
/// a listener's). `None` in a page without frames: there is one.
pub(crate) fn registrant(ctx: &Context) -> Option<JsObject> {
    if !any() {
        return None; // the common case
    }
    host(&entered(ctx), |fs, _| fs.global.clone()) // the realm's, not the frame's
}

/// E232-M1: the realm a callback is of: that of a function, or that of the `Object` an
/// object comes from.
// shortcut: of a revoked `Proxy` the current one; the engine does not keep who made it.
pub(crate) fn home(callback: &JsObject, ctx: &mut Context) -> Realm {
    if !any() {
        return ctx.realm().clone(); // the common case
    }
    let mut of = callback.clone();
    if !callback.is_callable() {
        while let Some(proto) = of.prototype() {
            of = proto;
        }
        let made = of.borrow().properties().get(&boa_engine::js_string!("constructor").into());
        match made.and_then(|d| d.value().and_then(JsValue::as_object)) {
            Some(c) => of = c,
            None => return ctx.realm().clone(),
        }
    }
    of.get_function_realm(ctx).unwrap_or_else(|_| ctx.realm().clone())
}

/// Run a job of the engine for the current realm, as the window of that.
pub(crate) fn run_own<R>(ctx: &mut Context, f: impl FnOnce(&mut Context) -> R) -> R {
    let own = any().then(|| ctx.global_object());
    run_as(own.as_ref(), ctx, f)
}

/// Run `f`, a callback that the window `who` registered, as that.
pub(crate) fn run_as<R>(
    who: Option<&JsObject>,
    ctx: &mut Context,
    f: impl FnOnce(&mut Context) -> R,
) -> R {
    let Some(who) = who else { return f(ctx) };
    let old = dom::message::enter_window(Some(who.clone()));
    let result = f(ctx);
    dom::message::enter_window(old);
    result
}

/// E108-M1: the base URL of the document whose script is running (HTML's
/// "entry settings object").
pub(crate) fn entry_base(ctx: &Context) -> Option<Url> {
    host(&entered(ctx), |_, ds| ds.document_base())
}

pub(crate) fn top_of(realm: &Realm) -> Realm {
    let mut top = realm.clone();
    while let Some(parent) = host(&top, |fs, _| fs.parent.clone()).flatten() {
        top = parent;
    }
    top
}

/// Whether `realm` is still in the page: its `<iframe>` and every one
/// above it are in their documents. A discarded frame has no children.
pub(crate) fn attached(realm: &Realm) -> bool {
    let mut realm = realm.clone();
    while let Some(parent) = host(&realm, |fs, _| fs.parent.clone()).flatten() {
        sync(&parent);
        let held = host(&parent, |fs, _| {
            let children = fs.children.borrow();
            children.iter().any(|c| c.realm.as_ref() == Some(&realm))
        });
        if held != Some(true) {
            return false;
        }
        realm = parent;
    }
    true
}

thread_local! {
    /// Whether a frame was made on this thread.
    static FRAMES: Cell<bool> = const { Cell::new(false) };
}

/// E144-M8: the realm whose document `node` is in, when that is another than
/// the current one. A node of a document that is gone is refused: its id means
/// nothing here.
pub(crate) fn elsewhere(node: &JsValue, ctx: &Context) -> JsResult<Option<Realm>> {
    if !FRAMES.get() {
        return Ok(None); // the common case
    }
    let Some(object) = node.as_object() else { return Ok(None) };
    let Some(h) = object.downcast_ref::<NodeHandle>() else { return Ok(None) };
    let has = |r: &Realm| {
        r.host_defined().get::<DomState>().is_none_or(|ds| Rc::ptr_eq(&ds.doc, &h.shared))
    };
    if has(ctx.realm()) {
        return Ok(None);
    }
    let top = top_of(ctx.realm());
    let kept = host(&top, |fs, _| fs.kept.borrow().clone()).unwrap_or_default();
    match subtree(&top).into_iter().chain(kept).find(has) {
        Some(realm) => Ok(Some(realm)),
        None => Err(dom::type_err("The document of the node is gone")),
    }
}

/// `root` and every loaded frame below it, parents first.
fn subtree(root: &Realm) -> Vec<Realm> {
    let mut out = vec![root.clone()];
    let mut i = 0;
    while i < out.len() {
        let children = host(&out[i], |fs, _| {
            let children = fs.children.borrow();
            children
                .iter()
                .filter_map(|c| c.realm.clone())
                .collect::<Vec<_>>()
        });
        out.extend(children.unwrap_or_default());
        i += 1;
    }
    out
}

/// How long what the user did lets a script do more (ms), as in Chrome.
const ACTIVE_MS: u64 = 5000;

/// E195-M1: the user did something in the current realm's document: it counts there, in
/// the documents around it and in those of its origin below it (HTML §6.4.2).
pub(crate) fn activate(ctx: &Context) {
    let here = ctx.realm();
    let until = Some(dom::timer::clock(ctx) + ACTIVE_MS);
    let origin = origin_in(here.clone());
    let above = std::iter::successors(Some(here.clone()), |r| host(r, |fs, _| fs.parent.clone()).flatten());
    let below = subtree(here).into_iter().skip(1).filter(|r| origin_in(r.clone()) == origin);
    for realm in above.chain(below) {
        host(&realm, |fs, _| fs.active.set(until));
    }
}

/// E195-M1: `activation(use)`: 0: the user did nothing in this document yet, 1: they did,
/// 2: just now. `use`: that is spent then, in the whole page.
pub(crate) fn activation(_t: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let state = match host(ctx.realm(), |fs, _| fs.active.get()).flatten() {
        None => 0,
        Some(until) => 1 + i32::from(until > dom::timer::clock(ctx)),
    };
    if state == 2 && args.first().is_some_and(JsValue::to_boolean) {
        for realm in subtree(&top_of(ctx.realm())) {
            host(&realm, |fs, _| fs.active.set(fs.active.get().and(Some(0))));
        }
    }
    Ok(state.into())
}

/// E195-M2: `likeTop()`: whether the document has the origin of the page around it.
pub(crate) fn like_top(_t: &JsValue, _a: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    Ok((own_origin(ctx) == origin_in(top_of(ctx.realm()))).into())
}

/// Whether the current document has frames.
pub(crate) fn any_in(ctx: &Context) -> bool {
    host(ctx.realm(), |fs, _| !fs.children.borrow().is_empty()).unwrap_or(false)
}

/// Run `f` in every loaded frame's realm (not in the current one).
pub(crate) fn in_frames(ctx: &mut Context, mut f: impl FnMut(&mut Context)) {
    if !any_in(ctx) {
        return; // the common case: a page without frames
    }
    let root = ctx.realm().clone();
    for realm in subtree(&root).into_iter().skip(1) {
        let old = enter(ctx, realm);
        f(ctx);
        leave(ctx, old);
    }
}

/// E108-M4: tell the frame `realm` of `element` the size its box in
/// `parent`'s document has now.
fn resize(ctx: &mut Context, parent: &Realm, element: NodeId, realm: &Realm) {
    let old = enter(ctx, parent.clone());
    let rect = dom::geometry::client_box(ctx, element, "content");
    leave(ctx, old);
    // E207-M4: one that is not rendered has a window without a size.
    let Ok(rect) = rect.map(Option::unwrap_or_default) else { return };
    let Some((vp, scroll)) = host(realm, |_, ds| (ds.viewport.get(), ds.view.scroll.get())) else {
        return;
    };
    if (rect.width, rect.height) == (vp.width, vp.height) {
        let old = enter(ctx, realm.clone());
        dom::view::tell_fitted(ctx);
        leave(ctx, old);
        return;
    }
    let prefs = starfish_style::MediaPrefs { height: Some(rect.height), ..vp.prefs };
    let old = enter(ctx, realm.clone());
    dom::view::set(ctx, starfish_style::Viewport::new(rect.width, prefs), scroll, None);
    if ctx.stack_trace().next().is_none() {
        checkpoint(ctx);
    }
    leave(ctx, old);
}

/// E207-M4: a script asks for sizes in this document: if it is a frame without one, that
/// may be shown by now. E231-M5: and another has the size it has when its parent changed.
/// (Scripts hear of it before the next frame, see [`resize`].)
pub(crate) fn fit(ctx: &mut Context) {
    let Some((parent, _)) = embedder(ctx) else { return };
    let old = enter(ctx, parent);
    fit(ctx);
    let now = host(ctx.realm(), |_, ds| {
        let vp = ds.viewport.get();
        (ds.doc.borrow().mutation_version(), vp.width.to_bits(), vp.height.to_bits())
    });
    leave(ctx, old);
    let seen = host(ctx.realm(), |fs, _| fs.fitted.replace(now)).flatten();
    if seen == now && !dom::view::is_sizeless(ctx) {
        return; // the common case
    }
    let Some((parent, element)) = embedder(ctx) else { return };
    let old = enter(ctx, parent);
    let rect = dom::geometry::client_box(ctx, element, "content");
    leave(ctx, old);
    let vp = host(ctx.realm(), |_, ds| ds.viewport.get());
    if let (Ok(Some(rect)), Some(vp)) = (rect.map(|r| r.filter(|r| r.width + r.height > 0.0)), vp) {
        let prefs = starfish_style::MediaPrefs { height: Some(rect.height), ..vp.prefs };
        dom::view::fit(ctx, starfish_style::Viewport::new(rect.width, prefs));
    }
}

/// E108-M4: [`resize`] every loaded frame, outer ones first.
pub(crate) fn resize_all(ctx: &mut Context) {
    let root = ctx.realm().clone();
    for parent in subtree(&root) {
        let children = host(&parent, |fs, _| {
            let children = fs.children.borrow();
            children.iter().filter_map(|c| Some((c.element, c.realm.clone()?))).collect::<Vec<_>>()
        });
        for (element, realm) in children.unwrap_or_default() {
            resize(ctx, &parent, element, &realm);
        }
    }
}

/// Re-derive `realm`'s child frames from its document when it changed: a
/// new `<iframe>` or changed `src` / `srcdoc` queues a load, an iframe no
/// longer in the document loses its frame.
// shortcut: found by walking the whole document whenever its mutation
// version changed (no insertion / attribute hooks), and an iframe moved or
// given the same `src` again is not reloaded; hook the DOM mutations when a
// large page shows the walk in a profile.
fn sync(realm: &Realm) {
    host(realm, |fs, ds| {
        let Ok(doc) = ds.doc.try_borrow() else {
            return;
        };
        let version = doc.mutation_version();
        if fs.scanned.replace(Some(version)) == Some(version) {
            return;
        }
        let (mut seen, mut any) = fs.iframes.get();
        while !any && seen < doc.node_count() {
            any = doc.tag_name(NodeId::from_index(seen)) == Some("iframe");
            seen += 1;
        }
        fs.iframes.set((seen, any));
        if !any {
            return; // nothing to walk the document for
        }
        let mut old = std::mem::take(&mut *fs.children.borrow_mut());
        let mut children = Vec::new();
        let mut stack = vec![doc.root()];
        while let Some(id) = stack.pop() {
            stack.extend(doc.children(id).into_iter().rev());
            if doc.tag_name(id) != Some("iframe") {
                continue;
            }
            let attr = |n: &str| doc.get_attribute(id, n).map(str::to_string);
            let key = (attr("src"), attr("srcdoc"));
            let mut child = match old.iter().position(|c| c.element == id) {
                Some(i) => old.swap_remove(i),
                None => {
                    let (nav, back) = born(realm, fs);
                    Child {
                        element: id,
                        key: key.clone(),
                        name: String::new(),
                        renamed: false,
                        named: None,
                        realm: None,
                        initial: false,
                        how: back.as_ref().map_or(How::Auto, |b| How::Step(b.1)),
                        pending: Some(back.map_or(Load::Attrs, |b| b.0)),
                        nav,
                        asked: false,
                        blank: true,
                        ticket: None,
                        loading: None,
                        window: None,
                    }
                }
            };
            if child.key != key {
                child.key = key;
                child.pending = Some(Load::Attrs);
                let done = child.realm.as_ref().is_none_or(|r| r != realm && is_done(r));
                child.how = if done { How::Auto } else { How::Replace };
                child.ticket = None;
            }
            let name = attr("name");
            if child.named != name {
                if child.realm.is_none() {
                    child.name = name.clone().unwrap_or_default();
                }
                child.renamed = false;
                child.named = name;
            }
            children.push(child);
        }
        *fs.children.borrow_mut() = children;
        for gone in old {
            joint(realm, |j| j.remove(gone.nav));
        }
    });
}

/// E233-M1: `f` with the joint session history of the page of `realm`.
pub(crate) fn joint<R>(realm: &Realm, f: impl FnOnce(&mut Joint) -> R) -> Option<R> {
    host(&top_of(realm), |fs, _| fs.joint.borrow_mut().as_mut().map(f)).flatten()
}

/// The window of the document `realm`, and which document of it that is.
pub(crate) fn spot(realm: &Realm) -> (Nav, u32) {
    host(realm, |fs, _| fs.spot.get()).unwrap_or_default()
}

/// A new frame of the document `realm`: its window, and what it shows when it is one the
/// document had before.
fn born(realm: &Realm, fs: &FrameState) -> (Nav, Option<(Load, u32)>) {
    let before = fs.nested.borrow_mut().pop_front();
    let (parent, doc) = fs.spot.get();
    joint(realm, |j| match before {
        Some(nav) => {
            let entry = j.target(nav, j.at).map(|e| (e.load.clone(), e.step));
            if let Some((_, step)) = entry {
                j.show(nav, step);
            }
            (nav, entry.filter(|(load, _)| !matches!(load, Load::Attrs)))
        }
        None => (j.child(parent, doc, blank_url()), None),
    })
    .unwrap_or_default()
}

/// E143-M6: `added` came into the current realm's document: an `<iframe>` in
/// them that has a frame was moved, and loads again.
pub(crate) fn inserted(ctx: &Context, added: &[NodeId]) {
    host(ctx.realm(), |fs, ds| {
        let mut children = fs.children.borrow_mut();
        if children.is_empty() {
            return; // the common case
        }
        let doc = ds.doc.borrow();
        for child in children.iter_mut() {
            let mut up = std::iter::successors(Some(child.element), |&n| doc.parent(n));
            if up.any(|n| added.contains(&n)) {
                (child.realm, child.initial) = (None, false);
                child.pending = Some(Load::Attrs);
                child.ticket = None;
                joint(ctx.realm(), |j| j.remove(child.nav)); // E233-M1
                (child.nav, _) = born(ctx.realm(), fs);
                (child.how, child.blank) = (How::Auto, true);
            }
        }
    });
}

fn with_child<R>(parent: &Realm, element: NodeId, f: impl FnOnce(&mut Child) -> R) -> Option<R> {
    host(parent, |fs, _| {
        let mut children = fs.children.borrow_mut();
        children.iter_mut().find(|c| c.element == element).map(f)
    })
    .flatten()
}

/// The policies a fetched frame document enforces: its
/// `Content-Security-Policy` headers and `<meta http-equiv>`s (as the paint
/// crate's `apply_csp`).
// shortcut: `style=""` attributes a policy blocks are kept (scripts never
// apply them; the render side decides for its own copy).
fn apply_csp(doc: &mut Document, url: &Url, headers: &[(String, String)]) {
    let named = headers
        .iter()
        .filter(|(n, _)| n.eq_ignore_ascii_case("content-security-policy"));
    let mut policies: Vec<String> = named
        .flat_map(|(_, v)| v.split(','))
        .map(str::to_string)
        .collect();
    let mut stack = vec![doc.root()];
    while let Some(id) = stack.pop() {
        let csp = doc.get_attribute(id, "http-equiv");
        if doc.tag_name(id) == Some("meta")
            && csp.is_some_and(|v| v.trim().eq_ignore_ascii_case("content-security-policy"))
        {
            policies.extend(doc.get_attribute(id, "content").map(str::to_string));
        }
        stack.extend(doc.children(id).into_iter().rev());
    }
    doc.set_csp(url.to_string(), policies);
}

/// E143-M9: `doc`, which has no response of its own, has the policies of the
/// document of `from` (HTML "policy container"), and those of its `<meta>`s.
fn inherit_csp(doc: &mut Document, from: &Realm) {
    apply_csp(doc, &blank_url(), &[]);
    let own = doc.csp().map(|(_, own)| own.clone()).unwrap_or_default();
    let inherited = host(from, |_, ds| {
        let doc = ds.doc.borrow();
        // E145-M7: of the document that made that one, if one did.
        let own = doc.own_url().map(str::to_string);
        let url = || (own.unwrap_or_else(|| ds.current_url.borrow().to_string()), Vec::new());
        doc.csp().cloned().unwrap_or_else(url)
    });
    if let Some((url, policies)) = inherited {
        doc.set_csp(url, policies.into_iter().chain(own).collect());
    }
}

thread_local! {
    /// E167-M1: the global `this` of the realm that is made next (`dom::csp::Hooks`).
    pub(crate) static WINDOW: Cell<Option<JsObject>> = const { Cell::new(None) };
}

/// E167-M1: what the current realm sees of the frame's `window`: the global object of the
/// document it shows, or for another origin the proxy of `frames.js`.
fn seen(window: &JsObject, ctx: &mut Context) -> JsResult<JsObject> {
    let global = window.stands_for().ok_or_else(|| dom::type_err("no window"))?;
    let other = global.downcast_ref::<Window>().and_then(|w| w.0.borrow().clone());
    let same = other.is_some_and(|other| {
        host(&other, |theirs, _| {
            host(ctx.realm(), |own, _| own.origin == theirs.origin) == Some(true)
        }) == Some(true)
    });
    if same {
        return Ok(global);
    }
    let make = host(ctx.realm(), |fs, _| fs.views.borrow().as_ref().map(|v| v.1.clone()));
    let make = make.flatten().ok_or_else(|| dom::type_err("no view of the window"))?;
    let made = make.call(&JsValue::undefined(), &[window.clone().into()], ctx)?;
    made.as_object().ok_or_else(|| dom::type_err("no view of the window"))
}

/// E190-M4: the window of the page this realm is a frame of.
pub(crate) fn parent_window(ctx: &Context) -> Option<JsObject> {
    // No `DomState` yet: this is asked as the realm is made.
    let parent = ctx.realm().host_defined().get::<FrameState>()?.parent.clone()?;
    let window = parent.host_defined().get::<FrameState>()?.global.clone();
    Some(window)
}

/// A new realm for the frame of `element` (in `parent`'s document) showing
/// `doc`: globals, DOM bindings and `frames.js`, nothing run yet. `origin`
/// `None` inherits the parent's (`about:blank`, `srcdoc`).
fn create(
    ctx: &mut Context,
    parent: &Realm,
    element: NodeId,
    mut doc: Document,
    url: &Url,
    mut origin: Option<String>,
) -> Option<Realm> {
    if origin.is_none() {
        inherit_csp(&mut doc, parent); // E143-M9
    }
    let secure = host(parent, |fs, ds| client_in(fs, ds).secure) == Some(true);
    doc.set_in_secure(secure); // E145-M7
    let (depth, inherited, viewport, sandbox) = host(parent, |fs, ds| {
        let doc = ds.doc.borrow();
        let size = |name| doc.get_attribute(element, name)?.trim().parse::<f32>().ok();
        let height = Some(size("height").unwrap_or(150.0));
        let prefs = starfish_style::MediaPrefs { height, ..ds.viewport.get().prefs };
        // E108-M4: until `resize` measures it, right below.
        let viewport = starfish_style::Viewport::new(size("width").unwrap_or(300.0), prefs);
        // E99-M5: the element's `sandbox` and the embedder's own.
        let sandbox = sandbox_policies(doc.csp(), doc.get_attribute(element, "sandbox"));
        (
            fs.depth + 1,
            fs.origin.clone(),
            viewport,
            sandbox,
        )
    })?;
    // E99-M5: a sandbox is a policy of the frame document (`Csp::sandboxed`:
    // no scripts without `allow-scripts`), and without `allow-same-origin`
    // its origin is opaque — `contentDocument` is null, its window is the
    // cross-origin proxy.
    // shortcut: a sandboxed frame's `about:blank` / `srcdoc` children share
    // its opaque origin (HTML gives each its own); tighten when a page isolates
    // sandboxed frames from each other.
    if !sandbox.is_empty() {
        let (own, mut policies) = doc.csp().cloned().unwrap_or((url.to_string(), Vec::new()));
        policies.extend(sandbox);
        doc.set_csp(own, policies);
        if Csp::of(doc.csp()).sandboxed("allow-same-origin") {
            origin = Some(origin_of(&blank_url()));
        }
    }
    // The page's loader, through the parent's `DomState` (valid whenever
    // script runs, see `DomState::loader`).
    let old = ctx.enter_realm(parent.clone());
    let loader = dom::loader_and_base(ctx).map(|(loader, _)| loader);
    ctx.enter_realm(old);
    let loader = loader?;
    let window = with_child(parent, element, |c| c.window.clone()).flatten();
    let window = window.unwrap_or_else(|| JsObject::stand_in(seen));
    let nav = with_child(parent, element, |c| c.nav).unwrap_or_default();
    let doc_id = joint(parent, |j| j.shown(nav).map(|e| e.doc)).flatten().unwrap_or_default();
    WINDOW.set(Some(window.clone()));
    let realm = ctx.create_realm();
    WINDOW.take();
    let realm = realm.ok()?;
    FRAMES.set(true);
    let shared = Rc::new(RefCell::new(doc));
    let old = ctx.enter_realm(realm.clone());
    place(ctx, FrameState {
        global: ctx.global_object(),
        parent: Some(parent.clone()),
        element: Some(element),
        depth,
        origin: origin.unwrap_or(inherited),
        children: boa_gc::GcRefCell::new(Vec::new()),
        scanned: Cell::new(None),
        kept: Default::default(),
        iframes: Default::default(),
        loads: Cell::new(0),
        fitted: Cell::default(),
        again: Default::default(),
        clean: Default::default(),
        views: Default::default(),
        code: RefCell::new(None),
        active: Default::default(),
        name: Default::default(),
        joint: Default::default(),
        spot: Cell::new((nav, doc_id)),
        nested: Default::default(),
        done: Cell::new(false),
        showing: Cell::new(false),
        asking: Cell::new(false),
        asked: Cell::new(false),
    });
    window.stand_for(ctx.global_object());
    with_child(parent, element, |c| c.window = Some(window));
    crate::console::install_frame(ctx, &top_of(parent)); // E144-M10
    crate::globals::install(ctx, &shared, url, loader, None, viewport);
    // E143-M6: an `about:blank` / `srcdoc` document resolves against its
    // creator's base URL as it is now (HTML "fallback base URL").
    let base = host(parent, |_, ds| ds.document_base()).filter(|_| url.scheme() == "about");
    host(&realm, |_, ds| {
        *ds.fallback_base.borrow_mut() = base;
        // E152-M3: it has fonts of its own.
        let fonts = ds.measurer.borrow().web_fonts().map(|w| w.fresh());
        fonts.into_iter().for_each(|f| _ = ds.measurer.replace(f));
    });
    ctx.enter_realm(old);
    resize(ctx, parent, element, &realm);
    Some(realm)
}

/// The window (global object) of the child of `parent` that `pick` chooses
/// by (index, child), creating its initial `about:blank` realm when the
/// frame was not loaded yet; `null` without such a child.
fn child_window(
    ctx: &mut Context,
    parent: &Realm,
    pick: impl Fn(usize, &Child) -> bool,
) -> JsValue {
    if !attached(parent) {
        return JsValue::null();
    }
    sync(parent);
    let found = host(parent, |fs, _| {
        let children = fs.children.borrow();
        let mut indexed = children.iter().enumerate();
        indexed
            .find(|(i, c)| pick(*i, c))
            .map(|(_, c)| (c.element, c.realm.clone()))
    });
    let Some((element, realm)) = found.flatten() else {
        return JsValue::null();
    };
    let realm = match realm {
        Some(realm) => realm,
        None => {
            let doc = starfish_html::parse("");
            let Some(realm) = create(ctx, parent, element, doc, &blank_url(), None) else {
                return JsValue::null();
            };
            with_child(parent, element, |c| {
                c.realm = Some(realm.clone());
                c.initial = true;
            });
            let old = enter(ctx, realm.clone());
            dom::script::set_ready(ctx, "complete"); // E233-M4
            leave(ctx, old);
            realm
        }
    };
    window_of(&realm)
}

pub(crate) fn window_of(realm: &Realm) -> JsValue {
    host(realm, |_, _| realm.global_this().clone().into()).unwrap_or(JsValue::null())
}

/// The realm whose window is `win`, also when it left the page.
pub(crate) fn realm_of(ctx: &Context, win: Option<&JsValue>) -> Option<Realm> {
    let win = win?.as_object()?;
    if win == ctx.global_object() || win == *ctx.realm().global_this() {
        return Some(ctx.realm().clone());
    }
    let win = win.stands_for().unwrap_or(win);
    let window = win.downcast_ref::<Window>()?;
    let realm = window.0.borrow().clone();
    realm
}

// --- the natives of `frames.js` ---

/// `frame(iframe)`: the element's window, `null` when it is not an iframe
/// in this realm's document.
fn frame(_t: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let realm = ctx.realm().clone();
    let handle = args.first().and_then(JsValue::as_object);
    let handle = handle.and_then(|o| o.downcast_ref::<NodeHandle>().map(|h| h.clone()));
    let Some(h) = handle else {
        return Ok(JsValue::null());
    };
    if !host(&realm, |_, ds| Rc::ptr_eq(&ds.doc, &h.shared)).unwrap_or(false) {
        return Ok(JsValue::null());
    }
    Ok(child_window(ctx, &realm, |_, c| c.element == h.id))
}

/// E124-M2: `navigate(iframe)`: its `src` was set, so it loads again, also
/// when the value is the same.
fn src_set(_t: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let realm = ctx.realm().clone();
    let handle = args.first().and_then(JsValue::as_object);
    if let Some(h) = handle.and_then(|o| o.downcast_ref::<NodeHandle>().map(|h| h.clone())) {
        sync(&realm);
        with_child(&realm, h.id, |c| (c.pending, c.ticket) = (Some(Load::Attrs), None));
    }
    Ok(JsValue::undefined())
}

/// `named(key)`: this window's child frame at index `key`, else the first
/// whose `name` is `key` (a name may be a number past the last index);
/// `null` without one.
fn named(_t: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let realm = ctx.realm().clone();
    sync(&realm);
    if host(&realm, |fs, _| fs.children.borrow().is_empty()).unwrap_or(true) {
        return Ok(JsValue::null()); // the common case: no frames
    }
    let Some(key) = args.first().and_then(JsValue::as_string) else {
        return Ok(JsValue::null());
    };
    let key = key.to_std_string_escaped();
    let count = host(&realm, |fs, _| fs.children.borrow().len()).unwrap_or(0);
    let index = key.parse::<usize>().ok();
    let index = index.filter(|i| *i < count && i.to_string() == key);
    let origin = |r: &Realm| host(r, |fs, _| fs.origin.clone());
    let own = origin(&realm);
    Ok(child_window(ctx, &realm, |i, c| match index {
        Some(index) => i == index,
        // (Under a name of its own only for who may look into it.)
        None => !key.is_empty() && c.called() == key && !(c.renamed && c.realm.as_ref().is_some_and(|r| origin(r) != own)),
    }))
}

/// `count(window)`: how many child frames it has.
fn count(_t: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let Some(realm) = realm_of(ctx, args.first()).filter(attached) else {
        return Ok(JsValue::from(0));
    };
    sync(&realm);
    let n = host(&realm, |fs, _| fs.children.borrow().len()).unwrap_or(0);
    Ok(JsValue::from(n as u32))
}

/// `childAt(window, i)`: its `i`th child frame's window, or `null`.
fn child_at(_t: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let Some(realm) = realm_of(ctx, args.first()) else {
        return Ok(JsValue::null());
    };
    let index = args.get(1).and_then(JsValue::as_number).unwrap_or(-1.0);
    Ok(child_window(ctx, &realm, |i, _| i as f64 == index))
}

/// `parentOf(window)`: the embedding window, `null` for the top one.
fn parent_of(_t: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let parent = realm_of(ctx, args.first()).and_then(|r| host(&r, |fs, _| fs.parent.clone())?);
    Ok(parent.map_or(JsValue::null(), |p| window_of(&p)))
}

/// `top()`: the page's top window.
fn top(_t: &JsValue, _a: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    Ok(window_of(&top_of(ctx.realm())))
}

/// `cross(window)`: whether it is cross-origin to this realm. E145-M9: by the origins
/// the two were made with, wherever the window is now; one without a realm is.
fn cross(_t: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let origin = |r: &Realm| host(r, |fs, _| fs.origin.clone());
    let other = realm_of(ctx, args.first()).and_then(|r| origin(&r));
    Ok(JsValue::from(other.is_none() || other != origin(ctx.realm())))
}

/// E166-M1: `proxies(map, make)`: the map of a realm of this origin that is in the page,
/// or else `map`, for those to come.
fn proxies(_t: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let own = asker(ctx.realm()).map(|a| a.origin);
    let of = |r: &Realm| {
        host(r, |fs, _| {
            let views = fs.views.borrow();
            views.as_ref().filter(|_| Some(&fs.origin) == own.as_ref()).map(|v| v.0.clone())
        })?
    };
    let found = subtree(&top_of(ctx.realm())).iter().find_map(of);
    let map = found.or_else(|| args.first()?.as_object());
    let views = map.clone().zip(args.get(1).and_then(JsValue::as_object));
    host(ctx.realm(), |fs, _| *fs.views.borrow_mut() = views);
    Ok(map.map_or(JsValue::undefined(), Into::into))
}

/// E166-M1: `f` in the realm of the window whose script is running: who made a shared
/// proxy does not matter, and may be gone.
fn as_entered<R>(ctx: &mut Context, f: impl FnOnce(&mut Context) -> R) -> R {
    let old = ctx.enter_realm(entered(ctx));
    let result = f(ctx);
    ctx.enter_realm(old);
    result
}

/// `deny()`: the error for a member that other origins do not get.
fn deny(_t: &JsValue, _a: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let message = "Blocked a frame from accessing a cross-origin frame.";
    Err(as_entered(ctx, |ctx| dom::interfaces::dom_err(ctx, "SecurityError", message)))
}

/// `stable(window)`: is it a frame's, which looks at who asks by itself?
fn stable(_t: &JsValue, args: &[JsValue], _ctx: &mut Context) -> JsResult<JsValue> {
    Ok(args.first().and_then(JsValue::as_object).is_some_and(|w| w.is_stand_in()).into())
}

/// `asking()`: the window whose script is running.
fn asking(_t: &JsValue, _a: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    Ok(window_of(&entered(ctx)))
}

/// E144-M10: `navigate(window, url)`: `window.location = url` for a window of
/// another origin; what goes wrong is an error of this realm, and (E143-M9) this
/// realm's document is the one that asks.
fn navigate_window(_t: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    as_entered(ctx, |ctx| navigate_as_own(args, ctx))
}

fn navigate_as_own(args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let url = args.get(1).cloned().unwrap_or_default().to_string(ctx)?;
    let url = url.to_std_string_escaped();
    let base = host(ctx.realm(), |_, ds| ds.document_base());
    let url = base.and_then(|b| b.join(&url).ok());
    let bad = |ctx: &mut Context| dom::interfaces::dom_err(ctx, "SyntaxError", "Invalid URL");
    let Some(url) = url else { return Err(bad(ctx)) };
    if let Some(realm) = realm_of(ctx, args.first()).filter(attached) {
        let replace = args.get(2).is_some_and(JsValue::to_boolean) || !is_done(&realm);
        go(ctx, place_of(&realm), url, None, replace);
    }
    Ok(JsValue::undefined())
}

/// E207-M3: [`embedder`], if it is of the same origin.
pub(crate) fn embedder_of_origin(ctx: &Context) -> Option<(Realm, NodeId)> {
    embedder(ctx).filter(|(realm, _)| origin_in(realm.clone()) == own_origin(ctx))
}

/// E231-M5: whether `realm` is of a frame in a `display: none`.
pub(crate) fn unrendered(realm: &Realm) -> bool {
    let Some((parent, element)) = place_of(realm) else { return false };
    let hidden = host(&parent, |_, ds| {
        let (styled, doc) = (ds.animated(), ds.doc.borrow());
        std::iter::successors(Some(element), |&n| doc.flat_parent(n))
            .any(|n| styled.get(n).is_some_and(|s| s.display == starfish_style::Display::None))
    });
    hidden == Some(true) || unrendered(&parent)
}

/// This frame's parent realm and `<iframe>` element.
fn embedder(ctx: &Context) -> Option<(Realm, NodeId)> {
    host(ctx.realm(), |fs, _| fs.parent.clone().zip(fs.element)).flatten()
}

/// `element()`: this frame's `<iframe>` element (the parent's wrapper), or
/// `null` in the top window.
fn element(_t: &JsValue, _a: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let Some((parent, element)) = embedder(ctx) else {
        return Ok(JsValue::null());
    };
    let old = ctx.enter_realm(parent);
    let wrapper = dom::wrap_node(element, ctx);
    ctx.enter_realm(old);
    Ok(wrapper?.into())
}

/// `name()`: the initial `window.name` — the `<iframe>`'s `name` attribute.
/// E233-M4: `name(new)` sets it: a frame keeps it, whatever document it shows.
// shortcut: that of the page goes with its document; the shell has to keep it when a page
// passes something on that way.
fn name(_t: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let new = args.first().map(|v| v.to_string(ctx)).transpose()?.map(|s| s.to_std_string_lossy());
    let name = match embedder(ctx) {
        Some(_) if !attached(ctx.realm()) => None,
        Some((parent, element)) => with_child(&parent, element, |c| {
            if let Some(new) = new {
                (c.name, c.renamed) = (new, true);
            }
            c.name.clone()
        }),
        None => host(ctx.realm(), |fs, _| {
            if let Some(new) = new.filter(|_| fs.parent.is_none()) {
                fs.name.replace(new);
            }
            fs.name.borrow().clone()
        }),
    };
    Ok(JsString::from(name.unwrap_or_default()).into())
}

/// E233-M4: `open(url, target)`: load `url` ("": nothing) in the window `target` names:
/// that window, or `null`.
pub(crate) fn open(_t: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let text = |i: usize| args.get(i).and_then(JsValue::as_string).map(|s| s.to_std_string_lossy());
    let (url, target) = (text(0).unwrap_or_default(), text(1).unwrap_or_default());
    let Some(found) = window_named(ctx, &target) else { return Ok(JsValue::null()) };
    let window = match &found {
        Some((parent, element)) => child_window(ctx, parent, |_, c| c.element == *element),
        None => window_of(&top_of(ctx.realm())),
    };
    if let Ok(url) = Url::parse(&url) {
        go(ctx, found, url, None, false);
    }
    Ok(window)
}

/// `referrer()`: `document.referrer` — the embedding document's URL.
// shortcut: "" for the top document (the shell does not pass the page that
// linked here) and no referrer policy; add both when a page reads them.
fn referrer(_t: &JsValue, _a: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let url = embedder(ctx).and_then(|(parent, _)| {
        host(&parent, |_, ds| {
            JsString::from(ds.current_url.borrow().as_str())
        })
    });
    Ok(url.unwrap_or_default().into())
}

/// E99-M5: `origin()`: `window.origin` — the document's origin serialized:
/// `"null"` for an opaque one (a sandboxed frame without
/// `allow-same-origin`, whatever its URL), its creator's for an `about:`
/// document.
fn origin(_t: &JsValue, _a: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    Ok(JsString::from(own_origin(ctx)).into())
}

/// `originOf(window)`: that of its document.
pub(crate) fn origin_of_window(
    _t: &JsValue,
    args: &[JsValue],
    ctx: &mut Context,
) -> JsResult<JsValue> {
    let origin = realm_of(ctx, args.first()).map_or_else(|| "null".into(), origin_in);
    Ok(JsString::from(origin).into())
}

fn own_origin(ctx: &Context) -> String {
    origin_in(ctx.realm().clone())
}

fn origin_in(realm: Realm) -> String {
    let mut realm = Some(realm);
    let mut origin = "null".to_string();
    while let Some(r) = realm {
        let found = host(&r, |fs, ds| {
            let url = ds.current_url.borrow();
            let opaque = fs.origin.starts_with("null");
            let inherits = !opaque && url.scheme() == "about";
            let own = (!opaque).then(|| url.origin().ascii_serialization());
            (own, fs.parent.clone().filter(|_| inherits))
        });
        let (own, parent) = found.unwrap_or((None, None));
        origin = own.unwrap_or(origin);
        realm = parent;
    }
    origin
}

/// E145-M1: who the current realm is for the network. Its origin was fixed when it
/// was made; without a place in the tree it is opaque.
pub(crate) fn client(ctx: &Context) -> starfish_net::fetch::Client {
    let found = host(ctx.realm(), |fs, ds| (client_in(fs, ds), fs.parent.is_none()));
    let Some((mut client, top)) = found else {
        let (origin, url) = (blank_url(), blank_url());
        return starfish_net::fetch::Client { origin, url, secure: false };
    };
    // E145-M7: the render made this context for an `about:` frame of a page.
    if top && client.origin.scheme() == "about" && client.url.scheme() == "about" {
        let own = host_doc(ctx, |doc| {
            let own = !Csp::of(doc.csp()).sandboxed("allow-same-origin");
            doc.own_url().filter(|_| own).and_then(|u| Url::parse(u).ok())
        });
        client.origin = own.flatten().unwrap_or(client.origin);
    }
    client
}

fn client_in(fs: &FrameState, ds: &DomState) -> starfish_net::fetch::Client {
    let origin = Some(&fs.origin).filter(|o| !o.starts_with("null"));
    let origin = origin.and_then(|o| Url::parse(o).ok()).unwrap_or_else(blank_url);
    let url = ds.current_url.borrow().clone();
    let https = [&origin, &url].iter().any(|u| u.scheme() == "https");
    let secure = https || ds.doc.borrow().in_secure();
    starfish_net::fetch::Client { origin, url, secure }
}

/// Give the current realm its place in the frame tree (the top window,
/// unless [`create`] already did) and its `frames.js` members. Called at the
/// end of `globals::install`.
pub(crate) fn install(ctx: &mut Context) {
    let realm = ctx.realm().clone();
    let top = realm.host_defined().get::<FrameState>().is_none();
    if top {
        // E99-M5: opaque for a sandboxed document in a context of its own (a
        // frame the render loaded, a `sandbox` CSP directive).
        let url = dom::navigation::current_url(ctx);
        let origin = KNOWN_ORIGIN.take(); // E143-M9
        let origin = origin.or_else(|| host_doc(ctx, |doc| window_origin(&url, doc)));
        let origin = origin.unwrap_or_else(|| origin_of(&url));
        let page = Joint::new(url);
        place(ctx, FrameState {
            global: ctx.global_object(),
            parent: None,
            element: None,
            depth: 0,
            origin,
            children: boa_gc::GcRefCell::new(Vec::new()),
            scanned: Cell::new(None),
            kept: Default::default(),
            iframes: Default::default(),
            loads: Cell::new(0),
            fitted: Cell::default(),
            again: Default::default(),
            clean: Default::default(),
            views: Default::default(),
            code: RefCell::new(None),
            active: Default::default(),
            name: Default::default(),
            joint: RefCell::new(Some(page)),
            spot: Default::default(),
            nested: Default::default(),
            done: Cell::new(false),
            showing: Cell::new(false),
            asking: Cell::new(false),
            asked: Cell::new(false),
        });
    }
    // A shim failure must not take the page's other globals down.
    if let Err(e) = try_install(ctx) {
        debug_assert!(false, "frames shim failed: {e}");
    }
}

fn try_install(ctx: &mut Context) -> JsResult<()> {
    let natives: [(&str, dom::NativeFn, usize); 17] = [
        ("frame", frame, 1),
        ("named", named, 1),
        ("count", count, 1),
        ("childAt", child_at, 2),
        ("parentOf", parent_of, 1),
        ("top", top, 0),
        ("cross", cross, 1),
        ("element", element, 0),
        ("name", name, 1),
        ("referrer", referrer, 0),
        ("origin", origin, 0),
        ("srcSet", src_set, 1), // E124-M2
        ("navigate", navigate_window, 2),
        ("proxies", proxies, 2), // E166-M1
        ("deny", deny, 0),
        ("asking", asking, 0),
        ("stable", stable, 1), // E167-M1
    ];
    let private = dom::private(ctx)?;
    let mut init = ObjectInitializer::new(ctx);
    for (name, f, len) in natives {
        init.function(NativeFunction::from_fn_ptr(f), JsString::from(name), len);
    }
    init.property(boa_engine::js_string!("private"), private, Default::default());
    let native: JsValue = init.build().into();
    let clean = ctx.eval_shared(CLEAN)?;
    if let Some(function) = clean.as_object() {
        let run = NativeFunction::from_fn_ptr(run_code).to_js_function(ctx.realm());
        if let Some(fs) = ctx.realm().host_defined().get::<FrameState>() {
            *fs.clean.borrow_mut() = Some((function, run.into()));
        }
    }
    let shim = ctx.eval_shared(SHIM)?;
    let shim = shim
        .as_callable()
        .ok_or_else(|| dom::type_err("frames shim is not a function"))?;
    shim.call(&JsValue::undefined(), &[native, clean], ctx)?;
    Ok(())
}

/// Evaluate `code` as a script of the current realm on an empty
/// environment stack with the realm's global environment (through
/// [`CLEAN`]). `Context::eval` alone runs it on top of the scopes of the
/// script that is calling — an inserted `<script>` or an `on*` attribute
/// compiled from inside a function, or from another realm's script, then
/// reads and writes the wrong bindings.
pub(crate) fn eval(ctx: &mut Context, code: &str) -> JsResult<JsValue> {
    eval_from(ctx, code, None)
}

/// E145-M4: [`eval`] of the script at `url`, which its errors name.
pub(crate) fn eval_from(ctx: &mut Context, code: &str, url: Option<Url>) -> JsResult<JsValue> {
    let clean = match ctx.realm().host_defined().get::<FrameState>() {
        Some(fs) => {
            *fs.code.borrow_mut() = Some((code.to_string(), url.clone()));
            fs.clean.borrow().clone()
        }
        None => None,
    };
    match clean {
        Some((clean, run)) => clean.call(&JsValue::undefined(), &[run.into()], ctx),
        None => run_source(ctx, code, url), // a worker
    }
}

/// E147-M3: with what it keeps for its `import()`s; `url`: what its errors name.
fn run_source(ctx: &mut Context, code: &str, url: Option<Url>) -> JsResult<JsValue> {
    let origin = host_origin(ctx);
    dom::module::run_classic(ctx, code, url.as_ref(), origin)
}

fn host_origin(ctx: &Context) -> Option<dom::module::Origin> {
    ctx.realm().host_defined().get::<DomState>()?.scripts.origin.take()
}

/// The native [`eval`] calls through [`CLEAN`]: evaluate the stored script.
fn run_code(_t: &JsValue, _a: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let code = match ctx.realm().host_defined().get::<FrameState>() {
        Some(fs) => fs.code.take(),
        None => None,
    };
    match code {
        Some((code, url)) => run_source(ctx, &code, url),
        None => Ok(JsValue::undefined()),
    }
}

// --- nodes crossing documents ---
//
// Each frame document is its own arena, and a `NodeId` only means something
// in its own. A native works on the arena of the realm it was made in, so a
// node of another frame's document has to be moved in ([`adopt`]) or
// refused ([`own`]) before its id is used.
// shortcut: only the DOM insertion methods adopt and only the tree methods
// and `Range` refuse; other natives given another frame's node
// (`getComputedStyle`, `new FormData(form)`, `drawImage`, a method borrowed
// with `.call`) read the node with that index in their own document. Cover
// them when a page does that.

/// Make the node `value` a node of the current realm's document, for a DOM
/// insertion. A node of another document of the page is adopted: its
/// subtree is copied into this arena and detached there, and the wrappers
/// scripts hold (with their listeners) are re-pointed at the copies.
// shortcut: an adopted wrapper also takes this realm's interface prototype
// (the DOM keeps the old one), and a `<template>`'s content, shadow trees,
// observers and custom-element state do not follow; refine when a page
// moves such nodes between frames.
pub(crate) fn adopt(ctx: &mut Context, value: Option<&JsValue>) -> JsResult<()> {
    let handle = |o: &JsObject| o.downcast_ref::<NodeHandle>().map(|h| h.clone());
    let Some(node) = value.and_then(JsValue::as_object).and_then(|o| handle(&o)) else {
        return Ok(());
    };
    let here = ctx.realm().clone();
    let Some(target) = host(&here, |_, ds| ds.doc.clone()) else {
        return Ok(());
    };
    if Rc::ptr_eq(&target, &node.shared) {
        return Ok(()); // the common case: already this document's
    }
    // E198-M1: a document goes nowhere (every caller but `adoptNode`, which asked, inserts).
    if matches!(node.shared.borrow().kind(node.id), starfish_dom::NodeKind::Document) {
        let message = "A document cannot be in another node.";
        return Err(dom::interfaces::dom_err(ctx, "HierarchyRequestError", message));
    }
    let is_from = |r: &Realm| host(r, |_, ds| Rc::ptr_eq(&ds.doc, &node.shared)) == Some(true);
    let Some(from) = subtree(&top_of(&here)).into_iter().find(is_from) else {
        return Err(dom::type_err("The document of the node is gone")); // E146-M1
    };
    host(&from, |_, ds| dom::write::leaves(ds, node.id)); // E210-M1
    // (old id, new id) of every node of the subtree.
    let mut pairs = Vec::new();
    {
        let source = node.shared.borrow();
        let mut target = target.borrow_mut();
        let root = target.import_subtree(&source, node.id);
        let mut stack = vec![(node.id, root)];
        while let Some((old, new)) = stack.pop() {
            pairs.push((old, new));
            stack.extend(source.children(old).into_iter().zip(target.children(new)));
            stack.extend(source.shadow_root(old).zip(target.shadow_root(new))); // E230-M1
        }
    }
    node.shared.borrow_mut().detach(node.id);
    for (old, new) in pairs {
        let moved = host(&from, |_, ds| {
            dom::script::adopted(ctx, ds, old, new);
            let ns = ds.element_ns.borrow_mut().remove(&old.index());
            let mut listeners = ds.listeners.borrow_mut();
            let keys = listeners.keys().filter(|k| k.0 == old.index());
            let keys: Vec<_> = keys.cloned().collect();
            let listeners: Vec<_> = keys
                .into_iter()
                .filter_map(|k| Some((k.1.clone(), listeners.remove(&k)?)))
                .collect();
            // E108-M2: and the `on<type>` handlers.
            let mut handlers = ds.handlers.borrow_mut();
            let keys: Vec<_> = handlers.keys().filter(|k| k.0 == old.index()).cloned().collect();
            let handlers: Vec<_> = keys.into_iter().filter_map(|k| Some((k.1.clone(), handlers.remove(&k)?))).collect();
            let custom = dom::custom_elements::adopted(ctx, ds, old, new); // E144-M2
            if ds.attr_maps.borrow_mut().0.remove(&old.index()) {
                host(&here, |_, ds| ds.attr_maps.borrow_mut().0.insert(new.index()));
            }
            (ds.cache.borrow_mut().remove(&old.index()), ns, listeners, handlers, custom)
        });
        dom::live::adopted(&from, old, new, ctx); // E146-M8
        let Some((wrapper, ns, listeners, handlers, custom)) = moved else {
            continue;
        };
        host(&here, |_, ds| {
            if let Some(ns) = ns {
                ds.element_ns.borrow_mut().insert(new.index(), ns);
            }
            let mut all = ds.listeners.borrow_mut();
            for (ty, list) in listeners {
                all.insert((new.index(), ty), list);
            }
            let mut all = ds.handlers.borrow_mut();
            for (ty, slot) in handlers {
                all.insert((new.index(), ty), slot);
            }
        });
        let Some(wrapper) = wrapper else {
            continue;
        };
        if let Some(mut h) = wrapper.downcast_mut::<NodeHandle>() {
            *h = NodeHandle {
                shared: target.clone(),
                id: new,
            };
        }
        // E144-M8: a custom element keeps its class (`dom::on_this`).
        if custom {
            host(&top_of(&here), |fs, _| {
                let mut kept = fs.kept.borrow_mut();
                if !kept.contains(&here) {
                    kept.push(here.clone());
                }
            });
        } else {
            dom::interfaces::set_proto(&wrapper, new, ctx);
        }
        host(&here, |_, ds| {
            ds.cache.borrow_mut().insert(new.index(), wrapper)
        });
    }
    Ok(())
}

/// `node` if it is a node of the current realm's document; one of another
/// frame's is refused with a `WrongDocumentError`.
pub(crate) fn own(ctx: &mut Context, node: NodeHandle) -> JsResult<NodeHandle> {
    let own = host(ctx.realm(), |_, ds| Rc::ptr_eq(&ds.doc, &node.shared));
    if own == Some(false) {
        let message = "The node belongs to another frame's document.";
        return Err(dom::interfaces::dom_err(ctx, "WrongDocumentError", message));
    }
    Ok(node)
}

// --- loading ---

/// The next queued load at or below `root`: (parent realm, element, load, whether it was
/// not sent yet).
fn next_pending(root: &Realm) -> Option<(Realm, NodeId, Load, bool)> {
    let top = top_of(root);
    if host(&top, |fs, _| fs.loads.get() >= MAX_LOADS).unwrap_or(true) {
        return None;
    }
    let mut realms = vec![root.clone()];
    let mut i = 0;
    while i < realms.len() {
        let realm = realms[i].clone();
        sync(&realm);
        let found = host(&realm, |fs, _| {
            let mut children = fs.children.borrow_mut();
            realms.extend(children.iter().filter_map(|c| c.realm.clone()));
            let come = |c: &Child| c.ticket.as_ref().is_none_or(Ticket::is_done);
            let mut pending = children.iter_mut().filter(|c| c.pending.is_some() && come(c));
            let next = pending.next()?;
            let first = next.ticket.take().is_none();
            Some((next.element, next.pending.take()?, first))
        });
        if let Some((element, load, first)) = found.flatten() {
            host(&top, |fs, _| fs.loads.set(fs.loads.get() + 1));
            return Some((realm, element, load, first));
        }
        i += 1;
    }
    None
}

/// Run every queued frame load at or below the current realm, each as a
/// task (microtask checkpoint after it). Called by the event loop after
/// each task, and by a document's load sequence before its `load` event
/// (which waits for its frames).
/// E162-M3: those that are there: whether any was.
pub(crate) fn run_loads(ctx: &mut Context, errors: &mut Vec<ScriptError>) -> bool {
    let root = ctx.realm().clone();
    let mut any = false;
    loop {
        let (parent, element, load) = match next_pending(&root) {
            Some((parent, element, load, first)) => (parent, element, Some((load, first))),
            None => match next_loaded(&root) {
                Some((parent, element)) => (parent, element, None),
                None => return any,
            },
        };
        any = true;
        let old = enter(ctx, parent.clone());
        match load {
            Some((load, first)) => load_frame(ctx, &parent, element, load, first, errors),
            None => finish(ctx, &parent, element, errors),
        }
        crate::run_microtasks(ctx, errors);
        leave(ctx, old);
    }
}

/// E162-M3: does the `load` event of the document of `realm` wait for something: a
/// script or an image on its way, or a frame?
pub(crate) fn loading(realm: &Realm) -> bool {
    let frame = |c: &Child| c.pending.is_some() && c.ticket.is_some() || c.loading.is_some();
    host(realm, |fs, ds| {
        dom::script::loads(ds) || dom::resource::loads(ds) || fs.children.borrow().iter().any(frame)
    }) == Some(true)
}

/// E162-M3: a frame at or below `root` whose `load` event can come now.
fn next_loaded(root: &Realm) -> Option<(Realm, NodeId)> {
    let mut realms = vec![root.clone()];
    while let Some(realm) = realms.pop() {
        let found = host(&realm, |fs, _| {
            let children = fs.children.borrow();
            realms.extend(children.iter().filter_map(|c| c.realm.clone()));
            // E233-M1: one that goes elsewhere before its `load` has none.
            let over = |c: &&Child| {
                c.loading.is_some() && c.pending.is_none() && !c.realm.as_ref().is_some_and(loading)
            };
            children.iter().find(over).map(|c| c.element)
        });
        if let Some(element) = found.flatten() {
            return Some((realm, element));
        }
    }
    None
}

/// E162-M3: the frame of `element` shows what it was to show: its `load` event comes, at
/// once or when nothing is left it waits for.
fn complete(
    ctx: &mut Context,
    parent: &Realm,
    element: NodeId,
    loading: (u64, bool),
    errors: &mut Vec<ScriptError>,
) {
    sync(parent);
    let realm = with_child(parent, element, |c| {
        c.loading = Some(loading);
        c.realm.clone()
    });
    if with_child(parent, element, |c| c.pending.is_some()) == Some(true) {
        return again(parent, element, loading.0); // E233-M1
    }
    if !realm.flatten().is_some_and(|r| self::loading(&r)) {
        finish(ctx, parent, element, errors);
    }
}

/// The `load` events of the document in the frame of `element` and at that (the current
/// realm is `parent`'s).
fn finish(ctx: &mut Context, parent: &Realm, element: NodeId, errors: &mut Vec<ScriptError>) {
    let child = with_child(parent, element, |c| (c.loading.take(), c.realm.clone()));
    let Some((Some((what, new)), realm)) = child else {
        return;
    };
    if let Some(realm) = realm.filter(|_| new) {
        let old = enter(ctx, realm);
        crate::after_load(ctx, errors);
        leave(ctx, old);
    }
    // A script of the frame may have removed its own element.
    sync(parent);
    again(parent, element, what);
    if with_child(parent, element, |_| ()).is_some() {
        dom::script::fire(ctx, element, "load");
    }
}

/// What the event loop runs for the frames around each of its tasks: the
/// queued loads, then the tasks in the frames' own queues.
/// (Whether a load ran.)
pub(crate) fn run_tasks(ctx: &mut Context, errors: &mut Vec<ScriptError>) -> bool {
    let ran = run_loads(ctx, errors);
    drain_timers(ctx, errors);
    ran
}

/// E162-M3: how many loads ran since then, at most [`MAX_LOADS`].
pub(crate) fn loads(ctx: &Context) -> u32 {
    host(ctx.realm(), |fs, _| fs.loads.get()).unwrap_or(0)
}

/// A fresh budget of frame loads for the next host event.
pub(crate) fn reset_budget(ctx: &Context) {
    host(ctx.realm(), |fs, _| fs.loads.set(0));
}

/// What a frame shows: a document, its URL, and its origin (`None`: the
/// parent's).
type Loaded = (Document, Url, Option<String>);

/// E233-M4: for a response without a document (204, 205) the frame stays as it is.
type Fetched = Result<Option<Loaded>, Ticket>;

/// An empty document for a frame that may not show what it fetched (a
/// failed load, a response that forbids framing): its origin is opaque, so
/// `contentDocument` is null.
fn refused() -> Loaded {
    let url = blank_url();
    let origin = origin_of(&url);
    (starfish_html::parse(""), url, Some(origin))
}

/// Fetch and parse the frame document at `url` (the current realm is the
/// parent's). E162-M3: `Err`: it is on its way (asked for only with `first`).
fn fetch(
    ctx: &mut Context,
    parent: &Realm,
    url: Url,
    (post, first): (Option<(String, Vec<u8>)>, bool),
    parse: fn(&str) -> Document,
    errors: &mut Vec<ScriptError>,
) -> Fetched {
    // The embedding documents, nearest first.
    let mut ancestors = Vec::new();
    let mut up = Some(parent.clone());
    while let Some(realm) = up {
        ancestors.extend(host(&realm, |_, ds| ds.current_url.borrow().clone()));
        up = host(&realm, |fs, _| fs.parent.clone()).flatten();
    }
    let bare = |u: &Url| {
        let mut u = u.clone();
        u.set_fragment(None);
        u
    };
    let same_document = |a: &Url| bare(a) == bare(&url);
    // Too deep, or a document inside itself: not navigated (`about:blank`).
    if ancestors.len() as u32 > MAX_DEPTH || ancestors.iter().any(same_document) {
        return Ok(Some((starfish_html::parse(""), blank_url(), None)));
    }
    let Some((loader, _)) = dom::loader_and_base(ctx) else {
        return Ok(Some(refused()));
    };
    // E145-M2: `frame-src`, also of a redirect; the `<iframe>` loads all the same.
    let (me, csp) = (client(ctx), dom::csp::policies(ctx));
    let ask = starfish_net::fetch::Load::plain(&me, &csp, "frame-src", &url);
    // shortcut: the answer to a form is waited for; send it on a thread when a page is
    // held up by one.
    if post.is_none() && first {
        if let Some(ticket) = starfish_net::fetch::start(loader, &ask) {
            return Err(ticket);
        }
    }
    let res = match &post {
        _ if !ask.may(&url, false) => Err(LoadError::Network("not allowed".into())),
        Some((content_type, body)) => {
            loader.post_if(&url, content_type, body, &|to| ask.may(to, true)) // E99-M5
        }
        None => loader.document(&url, &|to| ask.may(to, true)),
    };
    if ask.was_blocked() {
        dom::csp::violation(ctx, None, "frame-src", url.as_str());
    }
    let res = match res {
        Ok(res) => res,
        Err(LoadError::Http { status: 204 | 205, .. }) => return Ok(None),
        Err(e) => {
            let message = format!("failed to load frame {url}: {e}");
            errors.push(ScriptError { message, src: None });
            return Ok(Some(refused()));
        }
    };
    let url = res.final_url.clone().unwrap_or(url);
    if starfish_net::framing::refuses_framing(&res.headers, &url, &ancestors) {
        return Ok(Some(refused()));
    }
    // E143-M6: an image is a document with the image in it.
    // E233-M4: so is a video or a sound.
    let ty = res.content_type.as_deref().unwrap_or("");
    let media = match ty.split('/').next() {
        Some("image") if !ty.starts_with("image/svg") => Some("<!DOCTYPE html><body><img>"),
        Some("video" | "audio") => Some("<!DOCTYPE html><body><video controls autoplay></video>"),
        _ => None,
    };
    if let Some(media) = media {
        let mut doc = starfish_html::parse(media);
        let img = doc.children(doc.root()).pop().and_then(|html| doc.last_child(html));
        if let Some(img) = img.and_then(|body| doc.first_child(body)) {
            doc.set_attribute(img, "src", url.as_str());
        }
        doc.set_content_type(starfish_net::document_type(res.content_type.as_deref(), &url));
        let origin = origin_of(&url);
        return Ok(Some((doc, url, Some(origin))));
    }
    let (text, encoding) = starfish_net::decode_html(&res.bytes, res.content_type.as_deref());
    // E198-M2: as `Page::load_with` chooses.
    let ty = starfish_net::document_type(res.content_type.as_deref(), &url);
    let mut doc = starfish_html::parse_as(&ty, &text, parse);
    doc.set_referrer_policy(starfish_net::fetch::header_policy(&res.headers).unwrap_or_default());
    doc.set_encoding(encoding);
    match url.scheme() {
        "blob" | "data" => inherit_csp(&mut doc, parent), // E145-M2: it came over no network
        _ => apply_csp(&mut doc, &url, &res.headers),
    }
    // E145-M7: a blob is of the document that made it, `data:` of nobody.
    if url.scheme() == "blob" && me.same_origin(&url) {
        return Ok(Some((doc, url, None)));
    }
    if url.scheme() == "data" {
        doc.set_own_url(url.to_string());
    }
    let origin = origin_of(&url);
    Ok(Some((doc, url, Some(origin))))
}

/// Load the frame of `element` (the current realm is `parent`'s): choose
/// the document, give it a new realm, run its scripts and its load
/// sequence, then fire `load` at the element.
// shortcut: every load is a task, also the first `about:blank` one (HTML
// fires that `load` during the insertion); make the initial one synchronous
// when a page counts `load` events.
fn load_frame(
    ctx: &mut Context,
    parent: &Realm,
    element: NodeId,
    load: Load,
    first: bool,
    errors: &mut Vec<ScriptError>,
) {
    let Some(((src, mut srcdoc), blank, shown, mut how)) =
        with_child(parent, element, |c| (c.key.clone(), c.blank, c.realm.clone(), c.how))
    else {
        return;
    };
    // E233-M1: it is about to go back or forward, which is what counts.
    let nav = with_child(parent, element, |c| c.nav).unwrap_or(0);
    if !matches!(how, How::Step(_)) && joint(parent, |j| j.leaves(nav)) == Some(true) {
        return;
    }
    let base = host(parent, |_, ds| ds.document_base());
    let what = what(&load, &(src.clone(), srcdoc.clone()));
    let later = load.clone();
    let (url, post, asker) = match load {
        Load::Url(url, post, asker) => (Some(url), post, asker.map(|a| *a)),
        Load::Attrs => (None, None, asker(parent)),
        Load::Srcdoc(text) => {
            srcdoc = Some(text);
            (None, None, asker(parent))
        }
    };
    let url = match url {
        Some(url) => Some(url),
        None if srcdoc.is_some() => None,
        // An empty `src` is `about:blank`, not the document itself.
        None => {
            let src = src.filter(|s| !s.trim().is_empty());
            src.zip(base).and_then(|(s, b)| b.join(s.trim()).ok())
        }
    };
    if let Some(url) = url.as_ref().filter(|u| u.scheme() == "javascript") {
        return run_url(ctx, parent, element, url, asker, errors); // E143-M6
    }
    // E233-M1: to a fragment of the document that is shown nothing is loaded.
    let at = shown.as_ref().and_then(|r| host(r, |fs, ds| (ds.current_url.borrow().clone(), fs.origin.clone())));
    if let (How::Auto | How::Replace, Some(realm), Some(url), Some((old, _)), None) = (how, &shown, &url, &at, &post) {
        if url.fragment().is_some() && !(blank && first) && dom::navigation::same_page(url, old) {
            let old = enter(ctx, realm.clone());
            dom::navigation::to_fragment(ctx, url.clone(), blank || how == How::Replace);
            leave(ctx, old);
            // One of another origin has a `load`, which does not tell what was there.
            if host(parent, |fs, _| fs.origin.clone()).as_ref() != at.as_ref().map(|a| &a.1) {
                dom::script::fire(ctx, element, "load");
            }
            return again(parent, element, what);
        }
    }
    if how == How::Auto {
        let same = at.is_some_and(|(at, origin)| {
            let to = url.as_ref().map_or(if srcdoc.is_some() { "about:srcdoc" } else { "about:blank" }, Url::as_str);
            to == at.as_str() && asker.as_ref().is_some_and(|a| a.origin == origin)
        });
        if blank || same {
            how = How::Replace;
        }
    }
    // E233-M3
    let asked = with_child(parent, element, |c| std::mem::take(&mut c.asked)) == Some(true);
    if let (Some(realm), false, true) = (&shown, asked, first) {
        let old = enter(ctx, realm.clone());
        before_unload(ctx);
        leave(ctx, old);
        with_child(parent, element, |c| c.asked = false);
    }
    let empty = url.clone().filter(|u| u.scheme() == "about" && u.path() == "blank").unwrap_or_else(blank_url);
    let url = url.filter(|u| u.scheme() != "about");
    // E151-M13: where a sandbox lets no script run, `<noscript>` holds elements.
    let sandboxed = host(parent, |_, ds| {
        let doc = ds.doc.borrow();
        let sandbox = sandbox_policies(doc.csp(), doc.get_attribute(element, "sandbox"));
        Csp::of(Some(&(String::new(), sandbox))).sandboxed("allow-scripts")
    });
    let parse = match sandboxed {
        Some(true) => starfish_html::parse_without_scripts,
        _ => starfish_html::parse,
    };
    let source = match (&url, &srcdoc) {
        (Some(url), _) => Load::Url(url.clone(), post.clone(), asker.clone().map(Box::new)),
        (None, Some(text)) => Load::Srcdoc(text.clone()),
        (None, None) => Load::Url(empty.clone(), None, None),
    };
    let loaded = match (url, srcdoc) {
        (Some(url), _) => match fetch(ctx, parent, url, (post, first), parse, errors) {
            Ok(Some(loaded)) => Some(loaded),
            Ok(None) => {
                child_window(ctx, parent, |_, c| c.element == element); // makes the first one
                return again(parent, element, what);
            }
            Err(ticket) => {
                with_child(parent, element, |c| {
                    (c.pending, c.ticket) = (Some(later), Some(ticket));
                });
                return;
            }
        },
        (None, Some(srcdoc)) => {
            let url = Url::parse("about:srcdoc").expect("a valid URL");
            Some((parse(&srcdoc), url, None))
        }
        // No navigation: the initial `about:blank` document stays.
        (None, None) if blank && matches!(later, Load::Attrs) => {
            child_window(ctx, parent, |_, c| c.element == element); // makes it
            let realm = with_child(parent, element, |c| {
                c.initial = false; // (its `load` comes now)
                c.realm.clone()
            });
            if let Some(realm) = realm.flatten() {
                host(&realm, |_, ds| *ds.current_url.borrow_mut() = empty);
            }
            None
        }
        (None, None) => Some((starfish_html::parse(""), empty, None)),
    };
    let new = loaded.is_some();
    if let Some(loaded) = loaded {
        if !show(ctx, parent, element, loaded, (how, source), errors) {
            return;
        }
    }
    complete(ctx, parent, element, (what, new), errors);
}

/// What `again` takes for all documents without an address: a frame that makes
/// another one of itself, as it loads, gets nowhere.
const NO_ADDRESS: u64 = 0;

/// E143-M11: what `load` loads, for an element with these `src` and `srcdoc`.
fn what(load: &Load, attrs: &(Option<String>, Option<String>)) -> u64 {
    let mut hasher = DefaultHasher::new();
    match load {
        Load::Url(url, post, _) => (url, post).hash(&mut hasher),
        Load::Attrs if attrs.1.is_some() => return NO_ADDRESS,
        Load::Attrs => attrs.0.hash(&mut hasher),
        Load::Srcdoc(_) => return NO_ADDRESS,
    }
    hasher.finish()
}

/// E143-M11: the frame of `element` was loaded with `what`: when it is to load
/// again already, count that, and stop it when that was `MAX_AGAIN` times the same.
/// (A row of other documents gets somewhere: `MAX_LOADS` is its limit.)
fn again(parent: &Realm, element: NodeId, what: u64) {
    let pending = with_child(parent, element, |c| c.pending.is_some()) == Some(true);
    let often = host(parent, |fs, _| {
        let mut rows = fs.again.borrow_mut();
        if !pending {
            rows.remove(&element);
            return false;
        }
        let count = rows.entry(element).or_default().entry(what).or_default();
        *count += 1;
        *count >= MAX_AGAIN
    });
    if often == Some(true) {
        with_child(parent, element, |c| c.pending = None);
    }
}

/// The code of a `javascript:` URL (HTML §7.4.2.3.2).
pub(crate) fn url_code(url: &Url) -> String {
    starfish_net::percent_decode(url.as_str().split_once(':').map_or("", |(_, code)| code))
}

/// E143-M6: run the `javascript:` URL of the frame of `element` in the document
/// it shows, if `asker` may (E143-M9). A string it gives is the markup of its
/// next document; only that, or the frame's first load, fires `load`.
fn run_url(
    ctx: &mut Context,
    parent: &Realm,
    element: NodeId,
    url: &Url,
    asker: Option<Asker>,
    errors: &mut Vec<ScriptError>,
) {
    let code = url_code(url);
    child_window(ctx, parent, |_, c| c.element == element); // makes the first realm
    let Some((Some(realm), first)) =
        with_child(parent, element, |c| (c.realm.clone(), std::mem::take(&mut c.initial)))
    else {
        return;
    };
    // The parent's own request tells it of a block (`securitypolicyviolation`).
    let own = asker == self::asker(parent);
    let told = !own || dom::csp::allows_inline(ctx, "script-src", None, None);
    let mut markup = None;
    if told && may_run(&realm, asker.as_ref()) {
        let old = enter(ctx, realm.clone());
        match eval(ctx, &code) {
            Ok(v) => markup = v.as_string().map(|s| s.to_std_string_escaped()),
            Err(e) => {
                let thrown = dom::report::exception(ctx, &e);
                errors.extend(thrown.map(|message| ScriptError { message, src: None }));
            }
        }
        crate::run_microtasks(ctx, errors);
        leave(ctx, old);
    }
    // `src="javascript:''"` asks for the empty document that is there already; what
    // a script did to its window since stays (HTML "reuse the window").
    let markup = markup.filter(|html| !(first && html.is_empty()));
    let new = markup.is_some();
    if let Some(html) = &markup {
        let shown = host(&realm, |_, ds| ds.current_url.borrow().clone());
        let url = shown.unwrap_or_else(blank_url);
        let mut doc = starfish_html::parse(html);
        inherit_csp(&mut doc, &realm); // E143-M9
        let origin = host(&realm, |fs, _| fs.origin.clone());
        let source = Load::Url(url.clone(), None, None);
        let loaded = (doc, url, origin);
        if !show(ctx, parent, element, loaded, (How::Replace, source), errors) {
            return;
        }
    }
    if first || new {
        return complete(ctx, parent, element, (NO_ADDRESS, new), errors);
    }
    sync(parent);
    again(parent, element, NO_ADDRESS); // E143-M11
}

/// Give the frame of `element` a new realm with the document `loaded` and run
/// its scripts, up to its `load` event. `false`: no realm could be made.
fn show(
    ctx: &mut Context,
    parent: &Realm,
    element: NodeId,
    (mut doc, url, origin): Loaded,
    (how, source): (How, Load),
    errors: &mut Vec<ScriptError>,
) -> bool {
    {
        // E130-M1: the `<iframe>`'s margins, for the body's.
        host(parent, |_, ds| doc.set_frame_margins(&ds.doc.borrow(), element));
        // E233-M3: what was there is left.
        let before = with_child(parent, element, |c| c.realm.clone()).flatten();
        if let Some(before) = before {
            leave_entry(&before);
            let old = enter(ctx, before);
            unload(ctx, errors);
            leave(ctx, old);
            sync(parent);
            if with_child(parent, element, |_| ()).is_none() {
                return false; // its scripts took the frame out
            }
        }
        let Some(realm) = create(ctx, parent, element, doc, &url, origin) else {
            return false;
        };
        let before = with_child(parent, element, |c| {
            (c.initial, c.blank) = (false, false);
            c.loading = None;
            c.realm.replace(realm.clone())
        });
        commit(ctx, &realm, how, &url, source); // E233-M1
        // E195-M1: that the user was here once stays with the origin.
        // shortcut: in frames only; the shell has to say it for the page when it matters.
        if let Some(before) = before.flatten().filter(|b| origin_in(b.clone()) == origin_in(realm.clone())) {
            let was = host(&before, |fs, _| fs.active.get()).flatten();
            host(&realm, |fs, _| fs.active.set(was.and(Some(0))));
        }
        let old = enter(ctx, realm);
        if let (Ok(shared), Some((loader, _))) =
            (dom::doc_state_shared(ctx), dom::loader_and_base(ctx))
        {
            let me = client(ctx); // E145-M3
            let base = host(ctx.realm(), |_, ds| ds.fallback_base.borrow().clone()).flatten();
            let base = base.as_ref().unwrap_or(&url);
            let (scripts, failed) =
                crate::collect::collect_scripts(&shared.borrow(), base, &me, loader);
            let failed = failed.into_iter();
            errors.extend(failed.map(|message| ScriptError { message, src: None }));
            crate::run_collected(ctx, scripts, errors);
            crate::before_load(ctx, &shared, errors);
        }
        leave(ctx, old);
    }
    true
}

/// E233-M1: the document `realm` is the one its frame shows now: that in the history, and
/// what the history has for it.
fn commit(ctx: &mut Context, realm: &Realm, how: How, url: &Url, source: Load) {
    let (nav, _) = spot(realm);
    let Some((doc, state, nested, pushed)) = joint(realm, |j| {
        let again = match how {
            How::Step(step) => j.target(nav, step).filter(|e| e.step == step).cloned(),
            _ => None,
        };
        let mut nested = Vec::new();
        let (mut doc, mut state, mut load) = (None, None, source);
        if let Some(entry) = again {
            if j.shown(nav).is_some_and(|e| e.step == entry.step) {
                j.forget(entry.doc); // a reload
            } else {
                nested = j.nested(entry.doc);
            }
            // (A redirect may lead to another site than the one whose state it is.)
            let own = entry.url == *url || entry.url.origin() == url.origin();
            (doc, state, load) = (Some(entry.doc), entry.state.filter(|_| own), entry.load);
        }
        let pushed = j.commit(nav, how, url.clone(), state.clone(), doc, load).then_some(j.at);
        (j.shown(nav).map_or(0, |e| e.doc), state, nested, pushed)
    }) else {
        return;
    };
    let old = ctx.enter_realm(realm.clone());
    let state = state.and_then(|s| crate::worker::clone::read(&s, ctx).ok());
    ctx.enter_realm(old);
    host(realm, |fs, ds| {
        fs.spot.set((nav, doc));
        *fs.nested.borrow_mut() = nested.into();
        *ds.history_state.borrow_mut() = state.unwrap_or(JsValue::null());
    });
    tell(realm, pushed);
}

/// E233-M1: a frame of the page made the step `pushed`: the embedder has it, too.
pub(crate) fn tell(realm: &Realm, pushed: Option<u32>) {
    let Some(id) = pushed else { return };
    host(&top_of(realm), |_, ds| {
        let url = ds.current_url.borrow().clone();
        ds.requests.borrow_mut().push(HostRequest::PushState { url, replace: false, id, jump: false });
    });
}

/// Whether the document `realm` is completely loaded.
pub(crate) fn is_done(realm: &Realm) -> bool {
    host(realm, |fs, _| fs.done.get()) == Some(true)
}

/// E233-M2: how far the window of `realm` is scrolled is kept with the entry it shows.
pub(crate) fn leave_entry(realm: &Realm) {
    let (nav, _) = spot(realm);
    let at = host(realm, |_, ds| ds.view.scroll.get());
    joint(realm, |j| {
        if let Some(entry) = j.shown_mut(nav) {
            entry.scroll = at;
        }
    });
}

/// E233-M3: the document of the current realm is shown from now on.
pub(crate) fn set_showing(ctx: &Context) {
    host(ctx.realm(), |fs, _| fs.showing.set(true));
}

/// E233-M3: `beforeunload` in the current document and those below it: whether all let it
/// go. (Nobody is asked: it goes all the same.) `false` while that runs already.
pub(crate) fn before_unload(ctx: &mut Context) -> bool {
    let root = ctx.realm().clone();
    if host(&root, |fs, _| fs.asking.replace(true)) != Some(false) {
        return false;
    }
    for realm in subtree(&root) {
        let old = enter(ctx, realm);
        dom::event::fire_at_window("beforeunload", &[], ctx);
        checkpoint(ctx);
        leave(ctx, old);
    }
    host(&root, |fs, _| {
        fs.asking.set(false);
        fs.asked.set(fs.parent.is_none());
    });
    if let Some((parent, element)) = place_of(&root) {
        with_child(&parent, element, |c| c.asked = true);
    }
    true
}

/// E233-M3: whether that came already for the page, which is left now.
pub(crate) fn take_asked(ctx: &Context) -> bool {
    host(ctx.realm(), |fs, _| fs.asked.take()) == Some(true)
}

/// E233-M3: the current document and those below it, these first, are left: `pagehide` and
/// `unload`.
pub(crate) fn unload(ctx: &mut Context, errors: &mut Vec<ScriptError>) {
    let root = ctx.realm().clone();
    for realm in subtree(&root).into_iter().rev() {
        host(&realm, |fs, _| fs.asking.set(true)); // (from now on it goes nowhere else)
        let old = enter(ctx, realm);
        if host(ctx.realm(), |fs, _| fs.showing.replace(false)) == Some(true) {
            dom::event::fire_at_window("pagehide", &[("persisted", false.into())], ctx);
            crate::run_microtasks(ctx, errors);
        }
        dom::event::fire_at_window("unload", &[], ctx);
        crate::run_microtasks(ctx, errors);
        leave(ctx, old);
    }
}

/// E233-M4: `stop()`: what the window of the current realm and its frames go to is not
/// loaded, but where a traversal brings them.
pub(crate) fn stop(_t: &JsValue, _a: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let here = ctx.realm().clone();
    let stop = |c: &mut Child| {
        if !matches!(c.how, How::Step(_)) {
            (c.pending, c.ticket) = (None, None);
        }
    };
    if let Some((parent, element)) = place_of(&here) {
        with_child(&parent, element, stop);
    }
    for realm in subtree(&here) {
        host(&realm, |fs, _| fs.children.borrow_mut().iter_mut().for_each(stop));
    }
    Ok(JsValue::undefined())
}

/// That it is.
pub(crate) fn set_done(ctx: &Context) {
    host(ctx.realm(), |fs, _| fs.done.set(true));
}

/// E233-M1: whether what a script of the current document does goes in the place of the
/// entry that is shown: as it loads, unless the user did something, and in the first
/// document of a frame.
pub(crate) fn replaces(ctx: &Context) -> bool {
    let active = host(ctx.realm(), |fs, _| fs.active.get()).flatten();
    let active = active.is_some_and(|until| until > dom::timer::clock(ctx));
    is_first(ctx) || !is_done(ctx.realm()) && !active
}

/// Whether the current document is the one its frame was made with.
pub(crate) fn is_first(ctx: &Context) -> bool {
    embedder(ctx).is_some_and(|(p, e)| with_child(&p, e, |c| c.blank) == Some(true))
}

/// E233-M1: may the script that runs bring the page to `step`? One in a sandbox only when
/// it may navigate all that changes (`None`: what the page was before).
pub(crate) fn may_step(ctx: &Context, step: Option<u32>) -> bool {
    let source = entered(ctx);
    if host(&source, |_, ds| Csp::of(ds.doc.borrow().csp()).sandboxed("")) != Some(true) {
        return true;
    }
    let Some(step) = step else { return false };
    subtree(&top_of(&source)).iter().all(|realm| {
        let nav = spot(realm).0;
        let stays = joint(realm, |j| j.target(nav, step).map(|e| e.step) == j.shown(nav).map(|e| e.step));
        stays == Some(true) || may_navigate(&source, &place_of(realm))
    })
}

/// E233-M1: may the script that runs navigate the current window?
pub(crate) fn may_go(ctx: &Context) -> bool {
    may_navigate(&entered(ctx), &place_of(ctx.realm()))
}

/// E233-M1: bring every window of the page to the entry it has at `step`: in its document
/// (`in_document`, in its realm), or by a load.
pub(crate) fn go_to(ctx: &mut Context, step: u32, in_document: impl Fn(&mut Context, &Entry)) {
    let top = top_of(ctx.realm());
    joint(&top, |j| j.at = step);
    let mut leaves: Vec<Realm> = Vec::new();
    for realm in subtree(&top) {
        let up = |r: &Realm| host(r, |fs, _| fs.parent.clone()).flatten();
        let mut above = std::iter::successors(up(&realm), up);
        if above.any(|r| leaves.contains(&r)) || !attached(&realm) {
            continue;
        }
        let nav = spot(&realm).0;
        let both = joint(&top, |j| j.target(nav, step).cloned().zip(j.shown(nav).cloned())).flatten();
        let Some((to, from)) = both else { continue };
        let place = place_of(&realm);
        let stop = |always: bool| {
            let (parent, element) = place.as_ref()?;
            with_child(parent, *element, |c| {
                if always || matches!(c.how, How::Step(_)) {
                    (c.pending, c.ticket) = (None, None);
                }
            })
        };
        if to.step == from.step {
            stop(false); // it was on its way elsewhere
        } else if to.doc == from.doc {
            stop(true);
            leave_entry(&realm);
            joint(&top, |j| j.show(nav, to.step));
            let old = enter(ctx, realm);
            in_document(ctx, &to);
            checkpoint(ctx);
            leave(ctx, old);
        } else if let Some((parent, element)) = &place {
            with_child(parent, *element, |c| {
                (c.pending, c.how, c.ticket) = (Some(to.load.clone()), How::Step(to.step), None);
            });
            leaves.push(realm);
        }
    }
}

/// `location.href = …` / `reload()` and the other embedder requests, made
/// in the current realm: the top window's go to the embedder (returned); a
/// frame navigates itself.
// shortcut: `focus()` inside a frame is not passed on; E99-M5 routes focus.
pub(crate) fn navigate(ctx: &Context, request: HostRequest) -> Option<HostRequest> {
    if let HostRequest::Submit(node) = request {
        return submit(ctx, node); // E143-M3
    }
    // E143-M9: a script of another frame of this origin asks, too.
    use HostRequest::{Navigate, Reload};
    let asking = host(ctx.realm(), |fs, _| fs.asking.get()) == Some(true); // E233-M3
    if matches!(request, Navigate(..) | Reload) && (asking || is_leaving(ctx.realm()) || !may_go(ctx)) {
        return None;
    }
    let Some((parent, element)) = embedder(ctx) else {
        return Some(request);
    };
    let (load, how) = match request {
        HostRequest::Navigate(url, asker, replace) => {
            (Load::Url(url, None, asker.map(Box::new)), if replace { How::Replace } else { How::Auto })
        }
        HostRequest::Reload => {
            let url = host(ctx.realm(), |_, ds| ds.current_url.borrow().clone())?;
            let (step, load) = joint(ctx.realm(), |j| {
                j.shown(spot(ctx.realm()).0).map(|e| (e.step, e.load.clone()))
            })
            .flatten()?;
            let load = match url.scheme() {
                "about" => load,
                _ => Load::Url(url, None, asker(ctx.realm()).map(Box::new)),
            };
            (load, How::Step(step))
        }
        _ => return None,
    };
    with_child(&parent, element, |c| {
        (c.pending, c.how) = (Some(load), how);
        c.ticket = None;
    });
    None
}

/// E143-M3: a script submitted the form at `node` of the current realm's
/// document: load what it asks for in the frame its `target` names. The
/// window's own submission is the embedder's.
fn submit(ctx: &Context, node: NodeId) -> Option<HostRequest> {
    let (asked, base) = host(ctx.realm(), |_, ds| {
        let doc = ds.doc.borrow();
        if doc.csp().is_some() && Csp::of(doc.csp()).sandboxed("allow-forms") {
            return None;
        }
        Some((starfish_layout::form_request(&doc, node)?, ds.document_base()))
    })??;
    let action = match asked.action.trim() {
        "" => host(ctx.realm(), |_, ds| ds.current_url.borrow().clone())?,
        action => base.join(action).ok()?,
    };
    let (url, post) =
        starfish_net::submission(action, asked.post, asked.enctype, &asked.entries);
    if embedder(ctx).is_none() && matches!(asked.target.as_str(), "" | "_self") {
        return Some(HostRequest::Submit(node));
    }
    let own = embedder(ctx).is_none();
    let replace = !is_done(ctx.realm()); // E233-M1
    (!open_in(ctx, &asked.target, url, post, replace) && own).then_some(HostRequest::Submit(node))
}

/// E143-M9: the document of the current realm navigates `target` to `url`, if
/// it may. `replace`: in the place of its entry.
fn go(ctx: &Context, target: Target, url: Url, post: Option<(String, Vec<u8>)>, replace: bool) {
    if !may_navigate(ctx.realm(), &target) {
        return;
    }
    let asker = asker(ctx.realm());
    match target {
        Some((parent, element)) => {
            with_child(&parent, element, |c| {
                c.pending = Some(Load::Url(url, post, asker.map(Box::new)));
                c.how = if replace { How::Replace } else { How::Auto };
                c.ticket = None;
            });
        }
        None => {
            let ask = HostRequest::Navigate(url, asker, replace);
            host(&top_of(ctx.realm()), |_, ds| ds.requests.borrow_mut().push(ask));
        }
    }
}

/// E233-M1: whether the window of `realm` goes back or forward to another document, or is
/// about to: that is not stopped by where a script sends it.
fn is_leaving(realm: &Realm) -> bool {
    let goes = place_of(realm).and_then(|(parent, element)| {
        with_child(&parent, element, |c| (c.pending.is_some(), c.how))
    });
    let shown = joint(realm, |j| (j.leaves(spot(realm).0), j.shown(spot(realm).0).map(|e| e.step)));
    let Some((soon, shown)) = shown else { return false };
    soon || matches!(goes, Some((true, How::Step(to))) if Some(to) != shown)
}

/// E143-M3: load `url` in the browsing context `target` names as seen from the
/// current realm. `false`: there is no such frame.
// shortcut: a POST from a frame into the top window goes as a GET, and no new
// window opens; both need the embedder.
pub(crate) fn open_in(
    ctx: &Context,
    target: &str,
    url: Url,
    post: Option<(String, Vec<u8>)>,
    replace: bool,
) -> bool {
    let Some(found) = window_named(ctx, target) else { return false };
    let replace = replace && found == place_of(ctx.realm());
    go(ctx, found, url, post, replace);
    true
}

/// The window `target` names as seen from the current realm.
fn window_named(ctx: &Context, target: &str) -> Option<Target> {
    Some(match target.to_ascii_lowercase().as_str() {
        "" | "_self" => embedder(ctx),
        "_parent" => embedder(ctx).and_then(|(parent, _)| place_of(&parent)),
        "_top" => None,
        "_blank" => return None,
        _ => {
            let named = |parent: Realm| {
                sync(&parent);
                let element = host(&parent, |fs, _| {
                    let children = fs.children.borrow();
                    children.iter().find(|c| c.called() == target).map(|c| c.element)
                })??;
                Some((parent, element))
            };
            match subtree(&top_of(ctx.realm())).into_iter().find_map(named) {
                Some(found) => Some(found),
                None => return None,
            }
        }
    })
}

/// E143-M9: the microtasks at the end of a task of the entered frame: its
/// scripts, so they run as that ([`navigate`] asks whose script it is).
pub(crate) fn checkpoint(ctx: &mut Context) {
    let mut errors = Vec::new();
    crate::run_microtasks(ctx, &mut errors);
    let errors = errors.into_iter().map(|e| e.message);
    host(ctx.realm(), |_, ds| ds.scripts.errors.borrow_mut().extend(errors)); // `take_errors`
}

// --- E99-M5: the embedder's input, per frame ---

/// The realm of the frame reached from the current realm through the
/// `<iframe>` elements `path` (outermost first; empty: the current realm).
fn realm_at(ctx: &Context, path: &[NodeId]) -> Option<Realm> {
    let mut realm = ctx.realm().clone();
    for &element in path {
        sync(&realm);
        realm = with_child(&realm, element, |c| c.realm.clone())??;
    }
    Some(realm)
}

/// E177-M1: `f` in the realm of the frame at `path`; `None` when there is none.
pub(crate) fn within<R>(ctx: &mut Context, path: &[NodeId], f: impl FnOnce(&mut Context) -> R) -> Option<R> {
    if path.is_empty() {
        return Some(f(ctx));
    }
    let realm = realm_at(ctx, path)?;
    let old = enter(ctx, realm);
    let out = f(ctx);
    checkpoint(ctx);
    leave(ctx, old);
    Some(out)
}

/// `dom::event::dispatch_from_host` at `target` in the document of the
/// frame at `path`, in that frame's realm (which also names it the sender
/// of a `postMessage` its listeners make). Nothing happens when there is no
/// such frame or node any more (the frame navigated since the last render).
pub(crate) fn dispatch(
    ctx: &mut Context,
    path: &[NodeId],
    target: NodeId,
    ty: &str,
    init: crate::EventInit<'_>,
) -> (bool, Vec<String>) {
    let Some(realm) = realm_at(ctx, path) else {
        return (false, Vec::new());
    };
    if host(&realm, |_, ds| {
        target.index() < ds.doc.borrow().node_count()
    }) != Some(true)
    {
        return (false, Vec::new());
    }
    let old = enter(ctx, realm);
    let out = dom::event::dispatch_from_host(target, ty, init, ctx);
    checkpoint(ctx);
    leave(ctx, old);
    out
}

/// The user followed a link or submitted a form (`post`: its body) in the
/// frame at `path`: queue that frame's load of `url`, as [`navigate`] does
/// for `location.href = …`.
pub(crate) fn navigate_to(
    ctx: &Context,
    path: &[NodeId],
    url: Url,
    post: Option<(String, Vec<u8>)>,
    asker: Option<Asker>,
) {
    let Some((element, parents)) = path.split_last() else {
        return;
    };
    let Some(parent) = realm_at(ctx, parents) else {
        return;
    };
    sync(&parent);
    with_child(&parent, *element, |c| {
        c.how = How::Auto;
        c.pending = Some(Load::Url(url, post, asker.map(Box::new)));
        c.ticket = None;
    });
}

// --- the event loop over every realm ---

/// What scripts in frames threw (inserted scripts, listeners) since the
/// last call.
pub(crate) fn take_errors(ctx: &mut Context) -> Vec<String> {
    let mut out = Vec::new();
    in_frames(ctx, |ctx| {
        if let Some(state) = ctx.realm().host_defined().get::<DomState>() {
            out.extend(state.scripts.errors.take());
            out.extend(state.event_errors.take());
        }
    });
    out
}

/// The tasks the frames' own queues hold: a frame's `setTimeout` goes to
/// the top window's queue (`timer.rs`), but tasks queued natively in a
/// frame (an inserted script's fetch) are in its realm's.
// shortcut: these run right after the top window's due timers, in virtual
// time even on a real-time session; give the frames the page clock when a
// framed page's animation timing matters.
fn drain_timers(ctx: &mut Context, errors: &mut Vec<ScriptError>) {
    in_frames(ctx, |ctx| {
        while let Some(step) = dom::timer::next_due_timer(ctx) {
            crate::run_step(ctx, &step, errors);
        }
    });
}

/// `tasks::poll_all` over every realm of the page; a frame's task runs in
/// its realm.
pub(crate) fn poll_tasks(ctx: &mut Context) -> (Vec<Task>, bool) {
    let (mut ready, mut live) = tasks::poll_all(ctx);
    live |= loading(ctx.realm()); // E162-M3
    in_frames(ctx, |ctx| {
        live |= loading(ctx.realm());
        let (tasks, frame_live) = tasks::poll_all(ctx);
        live |= frame_live;
        for task in tasks {
            let realm = ctx.realm().clone();
            ready.push(Box::new(move |ctx: &mut Context| {
                let old = enter(ctx, realm);
                task(ctx);
                checkpoint(ctx);
                leave(ctx, old);
            }));
        }
    });
    (ready, live)
}

/// Null the loader pointer of every frame's `DomState` (see
/// `dom::clear_loader`).
pub(crate) fn clear_loaders(ctx: &mut Context) {
    in_frames(ctx, dom::clear_loader);
}

// --- reporting ---

fn snapshots_of(realm: &Realm) -> Vec<FrameSnapshot> {
    sync(realm);
    let children = host(realm, |fs, _| {
        let children = fs.children.borrow();
        let pairs = children.iter().map(|c| (c.element, c.realm.clone()));
        pairs.collect::<Vec<_>>()
    });
    let snapshot = |(element, realm): (NodeId, Option<Realm>)| {
        let loaded = realm.as_ref().and_then(|r| {
            host(r, |_, ds| {
                let live = Some(ds.doc.clone()); // E99-M5
                (
                    ds.current_url.borrow().clone(),
                    ds.doc.borrow().clone(),
                    live,
                    Some(ds.measurer.borrow().clone()),
                )
            })
        });
        // Not loaded yet: empty, so the render does not load it by itself.
        let (url, doc, live, fonts) =
            loaded.unwrap_or_else(|| (blank_url(), starfish_html::parse(""), None, None));
        FrameSnapshot {
            element,
            url,
            doc,
            live,
            fonts,
            asker: realm.as_ref().and_then(asker), // E143-M9
            frames: realm.as_ref().map(snapshots_of).unwrap_or_default(),
        }
    };
    children
        .unwrap_or_default()
        .into_iter()
        .map(snapshot)
        .collect()
}

/// The page's frames, each with a copy of its document as it is now.
pub(crate) fn snapshots(ctx: &Context) -> Vec<FrameSnapshot> {
    snapshots_of(ctx.realm())
}

/// A value that changes when any frame document of the page changed or was
/// replaced (0 without frames).
pub(crate) fn stamp(ctx: &Context) -> u64 {
    let realms = subtree(ctx.realm());
    if realms.len() == 1 {
        return 0;
    }
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    for realm in &realms[1..] {
        host(realm, |fs, ds| {
            let identity = (fs.element.map(NodeId::index), Rc::as_ptr(&ds.doc) as usize);
            (identity, ds.doc.borrow().mutation_version()).hash(&mut hasher);
        });
    }
    hasher.finish()
}

/// E108-M3: `stamp`, and which frames there are and what they show: all that
/// `snapshots` reads (0: no frames).
pub(crate) fn state(ctx: &Context) -> u64 {
    let mut realms = vec![ctx.realm().clone()];
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    let mut i = 0;
    while let Some(realm) = realms.get(i).cloned() {
        sync(&realm);
        host(&realm, |fs, ds| {
            if i > 0 {
                let doc = Rc::as_ptr(&ds.doc) as usize;
                (doc, ds.doc.borrow().mutation_version()).hash(&mut hasher);
                ds.current_url.borrow().hash(&mut hasher);
            }
            for c in fs.children.borrow().iter() {
                (i, c.element.index(), c.realm.is_some()).hash(&mut hasher);
                realms.extend(c.realm.clone());
            }
        });
        i += 1;
    }
    let none = host(ctx.realm(), |fs, _| fs.children.borrow().is_empty());
    if none.unwrap_or(true) { 0 } else { hasher.finish() }
}
