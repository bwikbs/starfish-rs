//! E4-M2 DOM bindings: `document` / `Node` / `Element` host objects backed by
//! the real `starfish-dom` arena. A DOM node is a Boa `JsObject` carrying a
//! [`NodeHandle`] (the shared arena + a `NodeId`) as native data, with the
//! registered `Node` class prototype supplying the methods. Methods downcast
//! `this`, borrow the arena, read/mutate it, and return wrappers (minted via the
//! [`DomState`] identity cache so the same node always yields the same object).
//!
//! Scope is the pragmatic subset from `docs/design/E4-M2.md`: read + mutate the
//! tree, attributes, classList, textContent, `style` (inline), querySelector*.
//! Deferred: innerHTML write, live NodeLists, events, MutationObserver.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use boa_engine::class::{Class, ClassBuilder};
use boa_engine::{
    js_string, Context, Finalize, JsData, JsError, JsNativeError, JsObject, JsResult, JsValue,
    NativeFunction, Trace,
};
use starfish_dom::{Document, NodeId};
use starfish_net::{ResourceLoader, Url};

pub(crate) mod animation; // E100-M4
pub(crate) mod blob; // E98-M1
#[cfg(feature = "canvas")] // E104-M5
pub(crate) mod canvas;
pub(crate) mod clipboard; // E101-M3
pub(crate) mod compression; // E154-M4
pub(crate) mod computed;
pub(crate) mod cssom; // E52-M1
pub(crate) mod csp; // E102-M5
pub(crate) mod custom_elements; // E33-M3
mod document;
pub(crate) mod encoding; // E98-M3
pub(crate) mod event;
pub(crate) mod eventsource; // E102-M3
pub(crate) mod fetch;
pub(crate) mod fonts; // E152-M4
pub(crate) mod formdata; // E58-M2
pub(crate) mod geometry;
pub(crate) mod handler; // E108-M2
pub(crate) mod report;
pub(crate) mod html;
pub(crate) mod interfaces; // E107-M4
pub(crate) mod message; // E99-M4
pub(crate) mod media; // E143-M2
mod members; // E107-M4
pub(crate) mod live; // E146-M8
mod options; // E114-M1
mod svg; // E117-M1
pub use svg::{set_smil_sampler, SmilSampler}; // E117-M3
pub use svg::{set_smil_timeline, set_svg_geometry, SmilTimeline, SvgGeometry}; // E117-M4
pub(crate) mod navigation;
pub(crate) mod node;
pub(crate) mod port; // E161-M1
pub(crate) mod observer;
pub(crate) mod parser; // E52-M3
mod editing; // E101-M4
pub(crate) mod range; // E57-M3
pub(crate) mod resource; // E108-M1
pub(crate) mod module; // E147-M2
pub(crate) mod script; // E95-M6
pub(crate) mod selection; // E101-M2
mod select;
pub(crate) mod sheets; // E108-M3
mod sheet_scan; // E171-M2
pub(crate) mod shown; // E108-M4
pub(crate) mod storage;
mod style;
pub(crate) mod timer;
mod transition; // E139-M9
pub(crate) mod traversal; // E52-M2
pub(crate) mod url;
pub(crate) mod util; // E43-M3
pub(crate) mod view; // E105-M3b
pub(crate) mod window; // E108-M2
pub(crate) mod write; // E105-M3b
#[cfg(feature = "websocket")] // E104-M5
pub(crate) mod websocket; // E102-M2
pub(crate) mod xhr;
mod xml; // E198-M4
mod xpath; // E157-M2

pub(crate) type SharedDoc = Rc<RefCell<Document>>;

/// Reserved listener-registry key for `window` (no real `NodeId` reaches
/// `u32::MAX`; the arena is far smaller). `document` keys under the arena root
/// (index 0). Keeps `window.addEventListener('load', …)` distinct from
/// `document.addEventListener('DOMContentLoaded', …)`.
pub(crate) const WINDOW_KEY: u32 = u32::MAX;

/// Native data carried by every DOM wrapper object: the shared arena + which
/// node it represents. `NodeId` is a `Copy` u32 index; the `Rc` clone is cheap.
/// Holds no Boa `Gc` pointers, so every field is `unsafe_ignore_trace`d.
#[derive(Trace, Finalize, JsData, Clone)]
pub(crate) struct NodeHandle {
    #[unsafe_ignore_trace]
    pub shared: SharedDoc,
    #[unsafe_ignore_trace]
    pub id: NodeId,
}

/// Realm host-defined state: the shared arena + the `NodeId -> wrapper` identity
/// cache. The cache holds `JsObject`s (GC pointers) and is therefore *traced*
/// (NOT ignored) so the cached wrappers stay rooted while the script runs.
#[derive(Trace, Finalize, JsData)]
pub(crate) struct DomState {
    #[unsafe_ignore_trace]
    pub doc: SharedDoc,
    /// `NodeId.index() -> wrapper`. Keyed by the raw `u32` (which is `Trace`)
    /// so the `HashMap` can be GC-traced, rooting the cached wrappers.
    pub cache: boa_gc::GcRefCell<HashMap<u32, JsObject>>,

    // --- E4-M3 ---
    /// `(NodeId.index() | WINDOW_KEY, event type) -> ordered listeners`. The
    /// `JsObject`s are callables; GC-traced (NOT ignored) so they stay rooted
    /// across the run-to-quiescence loop (a listener registered in a script must
    /// survive until `load` fires).
    pub listeners: boa_gc::GcRefCell<HashMap<(u32, String), Vec<event::Listener>>>,
    /// E108-M2: what the `on<type>` handlers call, under the same keys.
    pub handlers: boa_gc::GcRefCell<HashMap<(u32, String), handler::Slot>>,
    /// E108-M2: this is the realm of a window, not a worker's.
    #[unsafe_ignore_trace]
    pub window: std::cell::Cell<bool>,
    /// E108-M2: `window.event`.
    pub event: boa_gc::GcRefCell<Option<JsObject>>,
    /// E108-M5: what html.js runs when a `<details>` opens or closes (E143-M2:
    /// or media.js for a media element, a `<source>` or a `<track>`).
    pub toggle_hook: boa_gc::GcRefCell<Option<JsObject>>,
    /// E153-M9: html.js's part of what the user does (`html::on_user`).
    pub user_hook: boa_gc::GcRefCell<Option<JsObject>>,
    /// E108-M2: rejected promises, and whether an exception is being reported.
    pub rejections: boa_gc::GcRefCell<Vec<report::Rejection>>,
    #[unsafe_ignore_trace]
    pub reporting: std::cell::Cell<bool>,
    /// The bounded virtual-time timer queue (§3). Holds callable `JsObject`s →
    /// traced, so a `setTimeout`'d closure isn't collected before it runs.
    pub timers: boa_gc::GcRefCell<timer::TimerQueue>,

    /// E8-M1: author stylesheets collected BEFORE scripts, for the on-demand
    /// `getComputedStyle` cascade. Plain data → ignored by the GC trace.
    #[unsafe_ignore_trace]
    author_sheets: RefCell<Rc<Vec<starfish_css::Stylesheet>>>,
    /// E108-M3: (the document version, what the collector read of it) when
    /// `author_sheets` was made.
    #[unsafe_ignore_trace]
    sheets_of: std::cell::Cell<(u64, Option<u64>)>,
    /// E139-M10: where `Document::written` was then, and the CSSOM.
    #[unsafe_ignore_trace]
    sheets_seen: RefCell<(u64, usize, starfish_dom::Cssom)>,

    // --- E8-M2: fetch / XMLHttpRequest networking ---
    /// E93-M6: the last document base URL as `(mutation version, document
    /// URL, base)`, re-derived when either changed (see [`document_base`]), so
    /// a `<base>` a script inserts or edits applies. Plain data → ignored by
    /// the GC trace.
    #[unsafe_ignore_trace]
    pub base_cache: RefCell<Option<(u64, Url, Url)>>,
    /// E143-M6: what the base URL of a framed `about:` document is without a
    /// `<base>`.
    #[unsafe_ignore_trace]
    pub fallback_base: RefCell<Option<Url>>,
    /// A raw pointer to the `&dyn ResourceLoader` borrowed by `run_scripts`,
    /// wrapped in a `Cell` for interior-mutable clearing. VALID only for the
    /// duration of one `run_scripts` call: set at `install` time (where the
    /// borrow is in scope) and nulled before `run_scripts` returns. It is
    /// dereferenced ONLY by [`loader_and_base`] (the single `unsafe` choke
    /// point), called exclusively from the `fetch`/XHR native fns — which run
    /// only inside `eval` + `run_to_quiescence` of that same `run_scripts`, so
    /// the pointee borrow is always still alive. The pointer never escapes
    /// `DomState`, is never copied into a longer-lived value, and is null after
    /// the call. A `Cell<*const _>` is plain data → ignored by the GC trace.
    /// E78-M1: a `ScriptSession` made by `start` outlives that call; it owns an
    /// `Rc` of the loader until its context is dropped, so the same holds.
    #[unsafe_ignore_trace]
    pub loader: std::cell::Cell<*const (dyn ResourceLoader + 'static)>,

    // --- E8-M3: in-memory storage ---
    /// The per-render `localStorage` backing store (insertion-ordered
    /// string→string). Plain data (no Gc pointers) → ignored by the GC trace.
    /// Born + dropped with this `DomState` (one per `run_scripts`), so it is
    /// naturally per-render: no persistence, cleared automatically each render.
    #[unsafe_ignore_trace]
    pub local_storage: Rc<RefCell<Vec<(String, String)>>>,
    /// The `sessionStorage` backing store — an INDEPENDENT map, identical
    /// implementation (differs from `localStorage` only in identity).
    #[unsafe_ignore_trace]
    pub session_storage: Rc<RefCell<Vec<(String, String)>>>,

    /// E11-M3 / E19-M2 / E108-M4: what `styled` and `laid_out` keep. All
    /// queries are read-only → never bump the mutation version.
    #[unsafe_ignore_trace]
    pub shown: RefCell<Option<shown::Shown>>,
    /// E139-M1: what the animations make of it at the time of the script clock
    /// (`animation::flush`).
    #[unsafe_ignore_trace]
    pub effects: RefCell<starfish_style::AnimationOverrides>,

    /// E19-M2: the viewport, for the on-demand geometry layout
    /// (`getBoundingClientRect`/`offsetWidth`/etc) and `matchMedia`.
    /// E105-M3b: the host moves and resizes it. Plain data → ignored by GC.
    #[unsafe_ignore_trace]
    pub viewport: std::cell::Cell<starfish_style::Viewport>,
    /// E105-M3c: what measures text in `laid_out`.
    #[unsafe_ignore_trace]
    pub measurer: RefCell<Rc<dyn starfish_layout::TextMeasurer>>,
    /// E152-M3: which measurer has the `@font-face` rules of which sheets.
    #[unsafe_ignore_trace]
    pub font_rules: RefCell<Option<FontRules>>,

    // --- E19-M3: MutationObserver registry ---
    /// All live `MutationObserver`s. Each holds a traced callback `JsObject`, so
    /// the whole registry is GC-traced (NOT ignored) to keep callbacks rooted.
    pub observers: boa_gc::GcRefCell<observer::ObserverRegistry>,
    /// Whether a microtask to deliver queued records is already pending (so we
    /// enqueue at most one delivery job per microtask checkpoint).
    #[unsafe_ignore_trace]
    pub mutation_pending: std::cell::Cell<bool>,
    /// E112-M2: each slot's assigned nodes when last looked, and the slots
    /// signalled for `slotchange`.
    #[unsafe_ignore_trace]
    pub slots: RefCell<observer::SlotWatch>,

    /// E105-M3b: the window around the document (`view.rs`).
    pub view: view::View,
    /// E105-M3b: `document.write()`.
    #[unsafe_ignore_trace]
    pub write: write::WriteState,

    // --- E19-M3: history / location navigation state (per-render, no network) ---
    /// The current navigation `Url`; seeded from the document base. Mutated by
    /// `location.hash`/`search` setters + `history.pushState`/`replaceState`.
    #[unsafe_ignore_trace]
    pub current_url: RefCell<Url>,
    /// The current `history.state` (seeded `null`). Traced (holds a `JsValue`).
    pub history_state: boa_gc::GcRefCell<JsValue>,
    /// E85-M3: every state pushed so far; a `HostRequest::PushState` id is an
    /// index into it. Traced, so the values stay alive for `traverse`.
    pub history_states: boa_gc::GcRefCell<Vec<JsValue>>,
    /// E144-M7: the document's own entries as (URL, state id), empty until the
    /// first `pushState`, and which one is shown.
    #[unsafe_ignore_trace]
    pub history_entries: RefCell<(Vec<(Url, Option<u32>)>, usize)>,
    /// The current `history.length` (seeded 1).
    #[unsafe_ignore_trace]
    pub history_length: std::cell::Cell<u32>,

    // --- E33-M3: custom element registry ---
    pub custom: custom_elements::Registry, // E144-M2
    /// E144-M9: the elements with a `NamedNodeMap`, and `attrs.js`'s hook that
    /// brings one up to date.
    pub attr_maps: boa_gc::GcRefCell<(std::collections::HashSet<u32>, Option<JsObject>)>,
    #[unsafe_ignore_trace]
    pub named: RefCell<html::NameIndex>, // E144-M11
    /// E146-M8: the `childNodes` and `children` of the nodes, and how lists are made.
    pub child_lists: boa_gc::GcRefCell<live::ChildLists>,
    pub list_maker: boa_gc::GcRefCell<Option<live::Maker>>,

    // --- E52-M2: NodeIterator / TreeWalker registry ---
    /// All live `NodeIterator`/`TreeWalker`s. Each may hold a traced filter
    /// `JsObject`, so the registry is GC-traced (NOT ignored) to keep filters
    /// rooted across the run-to-quiescence loop.
    pub walkers: boa_gc::GcRefCell<traversal::WalkerRegistry>,

    /// All live `Range`s (E57-M3). Plain boundary data; traced for registry
    /// uniformity (no GC objects are actually held).
    pub ranges: boa_gc::GcRefCell<range::RangeRegistry>, // E57-M3
    /// E101-M2: the script side of the document's selection.
    pub selection: boa_gc::GcRefCell<selection::SelectionState>,

    /// E58-M3: per-element custom validity messages set via
    /// `setCustomValidity(msg)`, keyed by `NodeId.index()`. A non-empty message
    /// makes the control invalid (`customError`). Plain string data → ignored by
    /// the GC trace; born + dropped with this `DomState` (one per render).
    #[unsafe_ignore_trace]
    pub custom_validity: RefCell<HashMap<u32, String>>, // E58-M3

    /// E78-M1: listener / inline-handler throws, read only by the host
    /// `event::dispatch_from_host` (which clears it first).
    #[unsafe_ignore_trace]
    pub event_errors: RefCell<Vec<String>>,

    /// E106-M2: callbacks to run once the microtasks of the current task have
    /// run (IndexedDB makes its transactions inactive there).
    pub after_microtasks: boa_gc::GcRefCell<Vec<JsObject>>,

    /// E81-M2: what scripts asked the embedder to do, in call order; drained by
    /// `ScriptSession::take_requests`. Never acted on in this crate.
    #[unsafe_ignore_trace]
    pub requests: RefCell<Vec<crate::HostRequest>>,

    /// E95-M6: scripts inserted by scripts. Plain data → ignored by the GC trace.
    #[unsafe_ignore_trace]
    pub scripts: script::ScriptState,
    /// E147-M2: the module map and what waits for modules.
    pub modules: module::Modules,
    /// E108-M1: what images and links load.
    #[unsafe_ignore_trace]
    pub resources: resource::Resources,

    // --- E107-M4: interface objects + namespaces ---
    /// Interface name → `(constructor, prototype)` from `interfaces.js`.
    /// Traced: the objects must outlive any page overwrite of the globals.
    pub ifaces: boa_gc::GcRefCell<HashMap<String, (JsObject, JsObject)>>,
    /// Namespace (`""` = null) of elements made by `createElement(NS)`, by
    /// `NodeId.index()`; parsed elements infer theirs (`interfaces::element_ns`).
    #[unsafe_ignore_trace]
    pub element_ns: RefCell<HashMap<u32, String>>,
    /// E157-M3: the documents of XML scripts made, by `NodeId.index()`: their type and
    /// interface.
    #[unsafe_ignore_trace]
    pub xml_docs: RefCell<HashMap<u32, (String, &'static str)>>,
    /// E198-M1: the document scripts made that a tree outside of one belongs to, by the top
    /// of the tree; else it is the page's. `None` until there is such a document.
    #[unsafe_ignore_trace]
    pub owners: RefCell<Option<HashMap<u32, NodeId>>>,
    /// E198-M5: the text nodes that are CDATA sections, by `NodeId.index()`.
    // shortcut: those `createCDATASection` made; what a parser reads is plain text. Have
    // the parser tell them when a page asks.
    #[unsafe_ignore_trace]
    pub cdata: RefCell<std::collections::HashSet<u32>>,
    /// `(element index, qualified name) → namespace` of attributes set by
    /// `setAttributeNS` with a non-null namespace.
    #[unsafe_ignore_trace]
    pub attr_ns: RefCell<HashMap<(u32, String), String>>,
    /// The next listener-registry key for a non-node `EventTarget`.
    #[unsafe_ignore_trace]
    pub next_target_key: std::cell::Cell<u32>,
    /// E114-M4: the text control that got the focus, its value then, and
    /// whether the user edited it since (`event::user_change`).
    #[unsafe_ignore_trace]
    pub focus_value: RefCell<Option<(NodeId, String, bool)>>,
}

/// The loader + base for a synchronous `fetch`/XHR call.
///
/// # Safety
///
/// `state.loader` was set from the `&dyn ResourceLoader` borrowed by the
/// enclosing `run_scripts` call and is cleared (nulled) before that call
/// returns. Every `fetch`/XHR native fn runs *inside* that same `run_scripts`
/// (during script `eval` + `run_to_quiescence`), so the pointee borrow is still
/// alive here. The reborrowed reference does not outlive this function — the
/// caller resolves the URL, calls `loader.fetch(&url)` immediately, and never
/// stashes it. Returns `None` if the pointer was already cleared (defensive).
pub(crate) fn loader_and_base(ctx: &mut Context) -> Option<(&'static dyn ResourceLoader, Url)> {
    let host = ctx.realm().host_defined();
    let state = host.get::<DomState>()?;
    let ptr = state.loader.get();
    if ptr.is_null() {
        return None;
    }
    // SAFETY: see the function-level doc comment. `ptr` is non-null and points
    // at a borrow that is provably still alive for the duration of this call.
    let loader: &'static dyn ResourceLoader = unsafe { &*ptr };
    Some((loader, state.document_base()))
}

/// See `DomState::font_rules`.
type FontRules = (Rc<dyn starfish_layout::TextMeasurer>, Rc<Vec<starfish_css::Stylesheet>>);

/// E108-M3: how the paint crate finds a document's author sheets.
#[derive(Clone, Copy)]
pub struct SheetCollector {
    /// A hash of all `collect` reads of the document.
    pub sources: fn(&Document) -> u64,
    /// The sheets in cascade order, given the document's base URL.
    pub collect: fn(&Document, &Url, &dyn ResourceLoader) -> Vec<starfish_css::Stylesheet>,
}

thread_local! {
    static SHEETS: std::cell::Cell<Option<SheetCollector>> = const { std::cell::Cell::new(None) };
}

/// What scripts see of style sheets they add, change or remove from now on
/// (per thread). Without one they see the sheets the document started with.
pub fn set_sheet_collector(c: SheetCollector) {
    SHEETS.set(Some(c));
}

fn sheet_collector() -> Option<SheetCollector> {
    SHEETS.get()
}

/// E139-M10: whether the change of node `n` may be one of the document's style
/// sheets: of one, of its text, or of what may have come or gone with one in it.
fn may_hold_sheet(doc: &Document, n: NodeId) -> bool {
    let sheet = |n| matches!(doc.tag_name(n), Some("style" | "link"));
    let (mut stack, mut left) = (vec![n], 64);
    while let Some(n) = stack.pop() {
        if left == 0 || sheet(n) {
            return true;
        }
        left -= 1;
        let below = std::iter::successors(doc.last_child(n), |&c| doc.prev_sibling(c));
        stack.extend(below.take(left + 1));
    }
    doc.parent(n).is_some_and(sheet)
}

impl DomState {
    /// E108-M3: the document's author sheets as they are now.
    pub(crate) fn sheets(&self) -> Rc<Vec<starfish_css::Stylesheet>> {
        let doc = self.doc.borrow();
        let (version, read) = self.sheets_of.get();
        let loader = self.loader.get();
        if let Some(c) = sheet_collector().filter(|_| version != doc.mutation_version()) {
            // E139-M10
            let (list, written) = doc.written();
            let mut seen = self.sheets_seen.borrow_mut();
            let (was, from, cssom) = &*seen;
            let since = written.get(*from..).filter(|_| *was == list && cssom == doc.cssom());
            if since.is_some_and(|w| !w.iter().any(|&n| may_hold_sheet(&doc, n))) {
                seen.1 = written.len();
                self.sheets_of.set((doc.mutation_version(), read));
                return self.author_sheets.borrow().clone();
            }
            *seen = (list, written.len(), doc.cssom().clone());
            let now = Some((c.sources)(&doc));
            // SAFETY: as `loader_and_base`: non-null only while the loader lives.
            if now != read && !loader.is_null() {
                let base = self.base_of(&doc);
                let sheets = (c.collect)(&doc, &base, unsafe { &*loader });
                *self.author_sheets.borrow_mut() = Rc::new(sheets);
            }
            self.sheets_of.set((doc.mutation_version(), now));
        }
        self.author_sheets.borrow().clone()
    }

    fn base_of(&self, doc: &Document) -> Url {
        let url = self.current_url.borrow();
        let fallback = self.fallback_base.borrow();
        let about = fallback.as_ref().filter(|_| url.scheme() == "about");
        crate::collect::document_base(doc, about.unwrap_or(&url))
    }

    /// E93-M6: the document base URL (`collect::document_base` against the
    /// current document URL), cached until the DOM or the URL changes.
    pub(crate) fn document_base(&self) -> Url {
        let version = self.doc.borrow().mutation_version();
        let url = self.current_url.borrow();
        if let Some((v, u, b)) = &*self.base_cache.borrow() {
            if *v == version && *u == *url {
                return b.clone();
            }
        }
        let base = self.base_of(&self.doc.borrow());
        *self.base_cache.borrow_mut() = Some((version, url.clone(), base.clone()));
        base
    }
}

/// Null the loader pointer in `DomState` (called by `run_scripts` before it
/// returns, so no later code can ever observe a stale pointer).
pub(crate) fn clear_loader(ctx: &mut Context) {
    if let Some(state) = ctx.realm().host_defined().get::<DomState>() {
        state.loader.set(std::ptr::null::<crate::dom::NullLoader>());
    }
}

/// Zero-sized placeholder type only used to spell a typed null pointer for the
/// `*const dyn ResourceLoader` field. Never instantiated.
pub(crate) struct NullLoader;
impl ResourceLoader for NullLoader {
    fn fetch(&self, _url: &Url) -> Result<starfish_net::Resource, starfish_net::LoadError> {
        unreachable!("NullLoader is never instantiated")
    }
}

/// Build a `TypeError` `JsError` with `msg` (the Fetch spec rejects with a
/// `TypeError`).
pub(crate) fn type_err(msg: &str) -> JsError {
    JsError::from_native(JsNativeError::typ().with_message(msg.to_string()))
}

impl NodeHandle {
    /// Downcast `this` to a `NodeHandle`, throwing `TypeError` otherwise.
    pub(crate) fn from_this(this: &JsValue) -> JsResult<NodeHandle> {
        this.as_object()
            .and_then(|o| o.downcast_ref::<NodeHandle>().map(|h| h.clone()))
            .ok_or_else(|| JsNativeError::typ().with_message("not a DOM node").into())
    }
}

/// The `Node` class. One class serves all node kinds (Document / Element / Text
/// / Comment); methods that only make sense on elements check the node kind and
/// return `null`/throw as appropriate. Registering it installs the prototype
/// `wrap_node` / `from_data` attach to every wrapper.
impl Class for NodeHandle {
    const NAME: &'static str = "Node";
    const LENGTH: usize = 0;

    fn data_constructor(
        _new_target: &JsValue,
        _args: &[JsValue],
        _context: &mut Context,
    ) -> JsResult<Self> {
        // DOM nodes are not JS-constructible (`new Node()` is invalid).
        Err(JsNativeError::typ()
            .with_message("Illegal constructor")
            .into())
    }

    fn init(class: &mut ClassBuilder<'_>) -> JsResult<()> {
        node::init(class);
        document::init(class);
        Ok(())
    }
}

/// E198-M1: `id`, the top of a tree, belongs to the document `owner` from now on.
pub(crate) fn set_owner(ctx: &Context, id: NodeId, owner: NodeId) {
    if let Some(state) = ctx.realm().host_defined().get::<DomState>() {
        if let Some(owners) = &mut *state.owners.borrow_mut() {
            owners.insert(id.index(), owner);
        }
    }
}

/// E198-M5: whether the text node `id` is a CDATA section.
pub(crate) fn is_cdata(ctx: &Context, id: NodeId) -> bool {
    let host = ctx.realm().host_defined();
    host.get::<DomState>().is_some_and(|s| s.cdata.borrow().contains(&id.index()))
}

impl DomState {
    /// E198-M1: the DOM's "node document" of `id` in `doc`, this realm's.
    pub(crate) fn document_of(&self, doc: &Document, id: NodeId) -> NodeId {
        let top = std::iter::successors(Some(id), |&n| doc.parent(n)).last().unwrap_or(id);
        if matches!(doc.kind(top), starfish_dom::NodeKind::Document) {
            return top;
        }
        let owner = self.owners.borrow().as_ref().and_then(|o| o.get(&top.index()).copied());
        owner.unwrap_or(doc.root())
    }
}

/// E198-M1: [`DomState::document_of`].
pub(crate) fn node_document(ctx: &Context, doc: &Document, id: NodeId) -> NodeId {
    let host = ctx.realm().host_defined();
    host.get::<DomState>().map_or(doc.root(), |s| s.document_of(doc, id))
}

/// Look up (or mint + cache) the wrapper for `id`. Identity holds: the same
/// `NodeId` always returns the same `JsObject`. Never panics.
pub(crate) fn wrap_node(id: NodeId, ctx: &mut Context) -> JsResult<JsObject> {
    let key = id.index();
    // Cache hit? (a short borrow of host-defined, dropped before from_data).
    if let Some(state) = ctx.realm().host_defined().get::<DomState>() {
        if let Some(obj) = state.cache.borrow().get(&key) {
            return Ok(obj.clone());
        }
    }
    let shared = doc_state_shared(ctx)?;
    let obj = NodeHandle::from_data(NodeHandle { shared, id }, ctx)?;
    let name = interfaces::set_proto(&obj, id, ctx); // E107-M4
    if let Some(state) = ctx.realm().host_defined().get::<DomState>() {
        state.cache.borrow_mut().insert(key, obj.clone());
    }
    if name.is_some_and(|n| n.starts_with("SVG")) {
        svg::ensure_dom(ctx); // E117-M5
    }
    Ok(obj)
}

/// `wrap_node` returning a `JsValue` (the wrapper, or `null` for `None`).
pub(crate) fn wrap_opt(id: Option<NodeId>, ctx: &mut Context) -> JsResult<JsValue> {
    match id {
        Some(id) => Ok(wrap_node(id, ctx)?.into()),
        None => Ok(JsValue::null()),
    }
}

/// The listener-registry key for a dispatch target: a node uses its arena
/// index. (`window`'s methods hard-code `WINDOW_KEY` instead of calling this.)
pub(crate) fn event_target_index(h: &NodeHandle) -> u32 {
    h.id.index()
}

/// The shared arena from realm host-defined state.
pub(crate) fn doc_state_shared(ctx: &mut Context) -> JsResult<SharedDoc> {
    ctx.realm()
        .host_defined()
        .get::<DomState>()
        .map(|s| s.doc.clone())
        .ok_or_else(|| {
            JsNativeError::typ()
                .with_message("DOM not initialized")
                .into()
        })
}

/// Install the DOM bindings: register the `Node` class, seed the host-defined
/// `DomState` (arena + cache), and return the `document` wrapper object (the
/// `NodeKind::Document` root) for `globals::install` to expose as `document`.
pub(crate) fn install(
    ctx: &mut Context,
    shared: &SharedDoc,
    base: &Url,
    loader: &dyn ResourceLoader,
    sheets: Option<Rc<Vec<starfish_css::Stylesheet>>>,
    viewport: starfish_style::Viewport,
) -> JsResult<JsObject> {
    private(ctx)?; // before any script runs
    ctx.register_global_class::<NodeHandle>()?;
    ctx.register_global_class::<url::UrlClass>()?;
    ctx.register_global_class::<url::UrlSearchParams>()?;
    #[cfg(feature = "canvas")] // E104-M5
    ctx.register_global_class::<canvas::CanvasGradientObj>()?;
    ctx.register_global_class::<blob::Blob>()?; // E98-M1
    encoding::install(ctx)?; // E98-M3
    ctx.realm().host_defined_mut().insert(DomState {
        doc: shared.clone(),
        cache: boa_gc::GcRefCell::new(HashMap::new()),
        listeners: boa_gc::GcRefCell::new(HashMap::new()),
        handlers: Default::default(), // E108-M2
        window: Default::default(),
        event: Default::default(),
        toggle_hook: Default::default(), // E108-M5
        user_hook: Default::default(),
        rejections: Default::default(),
        reporting: Default::default(),
        timers: boa_gc::GcRefCell::new(timer::TimerQueue::default()),
        sheets_seen: RefCell::new((u64::MAX, 0, Default::default())),
        sheets_of: std::cell::Cell::new(match &sheets {
            Some(_) => {
                let doc = shared.borrow();
                let read = sheet_collector().map(|c| (c.sources)(&doc));
                (doc.mutation_version(), read)
            }
            None => (u64::MAX, None),
        }),
        author_sheets: RefCell::new(sheets.unwrap_or_default()),
        base_cache: RefCell::new(None), // E93-M6
        fallback_base: Default::default(), // E143-M6
        // The `&dyn ResourceLoader` borrow becomes a raw pointer with its borrow
        // lifetime erased to `'static`. Newer rustc forbids extending a trait-
        // object pointer's lifetime via a plain `as` cast, so we transmute the
        // (same-layout) raw pointer. Its *use* is hand-bounded to this
        // `run_scripts` call (cleared via `clear_loader` before return); see the
        // field doc + §1.4 of the design note for the full safety argument.
        // SAFETY: a `*const dyn` and a `*const (dyn + 'static)` are identical in
        // layout (a data+vtable fat pointer); only the lifetime token differs,
        // and that lifetime is enforced by hand, not by the type system.
        loader: std::cell::Cell::new(unsafe {
            std::mem::transmute::<*const dyn ResourceLoader, *const (dyn ResourceLoader + 'static)>(
                loader as *const dyn ResourceLoader,
            )
        }),
        local_storage: Rc::new(RefCell::new(Vec::new())),
        session_storage: Rc::new(RefCell::new(Vec::new())),
        shown: RefCell::new(None),
        effects: Default::default(),
        viewport: std::cell::Cell::new(viewport),
        measurer: RefCell::new(geometry::text_measurer()), // E105-M3c
        font_rules: Default::default(),
        observers: boa_gc::GcRefCell::new(observer::ObserverRegistry::default()),
        mutation_pending: std::cell::Cell::new(false),
        slots: Default::default(), // E112-M2
        view: Default::default(), // E105-M3b
        write: Default::default(),
        current_url: RefCell::new(base.clone()),
        history_state: boa_gc::GcRefCell::new(JsValue::null()),
        history_states: boa_gc::GcRefCell::new(Vec::new()), // E85-M3
        history_entries: Default::default(),
        history_length: std::cell::Cell::new(1),
        custom: Default::default(), // E33-M3
        attr_maps: Default::default(),
        named: Default::default(),
        child_lists: Default::default(),
        list_maker: Default::default(), // E146-M8
        walkers: boa_gc::GcRefCell::new(traversal::WalkerRegistry::default()), // E52-M2
        ranges: boa_gc::GcRefCell::new(range::RangeRegistry::default()), // E57-M3
        selection: Default::default(), // E101-M2
        custom_validity: RefCell::new(HashMap::new()), // E58-M3
        event_errors: RefCell::new(Vec::new()),
        after_microtasks: boa_gc::GcRefCell::new(Vec::new()), // E106-M2
        requests: RefCell::new(Vec::new()), // E81-M2
        scripts: script::ScriptState::default(),
        modules: Default::default(), // E147-M2
        resources: resource::Resources::default(),
        ifaces: boa_gc::GcRefCell::new(HashMap::new()), // E107-M4
        element_ns: RefCell::new(HashMap::new()),
        xml_docs: RefCell::new(HashMap::new()),
        owners: RefCell::new(None),
        cdata: Default::default(),
        attr_ns: RefCell::new(HashMap::new()),
        next_target_key: std::cell::Cell::new(0x8000_0000),
        focus_value: RefCell::new(None), // E114-M4
    });
    ctx.register_global_class::<observer::MutationObserver>()?;
    ctx.register_global_class::<util::AbortController>()?; // E43-M3
    ctx.register_global_class::<util::AbortSignal>()?; // E43-M3
    ctx.register_global_class::<traversal::NodeIterator>()?; // E52-M2
    ctx.register_global_class::<traversal::TreeWalker>()?; // E52-M2
    ctx.register_global_class::<range::Range>()?; // E57-M3
    ctx.register_global_class::<parser::DomParser>()?; // E52-M3
    ctx.register_global_class::<parser::XmlSerializer>()?; // E52-M3
    let root = shared.borrow().root();
    let document = wrap_node(root, ctx)?;
    // E107-M4: interface objects; a shim bug must not take the DOM down.
    if let Err(e) = interfaces::install(ctx, &document) {
        debug_assert!(false, "interfaces shim failed: {e}");
    }
    if let Err(e) = members::install_attrs(ctx, &document) {
        debug_assert!(false, "attrs shim failed: {e}"); // E144-M3
    }
    if let Err(e) = selection::install(ctx, &document) {
        debug_assert!(false, "selection shim failed: {e}"); // E101-M2
    }
    if let Err(e) = xpath::install(ctx) {
        debug_assert!(false, "xpath shim failed: {e}"); // E157-M2
    }
    let shared = html::install(ctx, &document).unwrap_or_else(|e| {
        debug_assert!(false, "html shim failed: {e}"); // E108-M1
        JsValue::undefined()
    });
    if let Err(e) = options::install(ctx, &document, shared) {
        debug_assert!(false, "options shim failed: {e}"); // E114-M1
    }
    if let Err(e) = svg::install(ctx) {
        debug_assert!(false, "svg shim failed: {e}"); // E117-M1
    }
    if let Err(e) = blob::install(ctx) {
        debug_assert!(false, "blob shim failed: {e}"); // E98-M4
    }
    #[cfg(feature = "canvas")] // E104-M5
    if let Err(e) = canvas::install(ctx, &document) {
        debug_assert!(false, "canvas shim failed: {e}"); // E100-M5
    }
    Ok(document)
}

/// The object [`private`] returns, in the top realm's host-defined state.
#[derive(Trace, Finalize, JsData)]
struct Private(JsObject);

/// E144-M10: `{ get(object), set(object, state) }`: what the shims know of an
/// object, for every realm of the page (a port or an element moves between
/// them). It is a private field of the object, which no script can read: the
/// state holds objects of other realms.
pub(crate) fn private(ctx: &mut Context) -> JsResult<JsObject> {
    let top = crate::frames::top_of(ctx.realm());
    if let Some(p) = top.host_defined().get::<Private>() {
        return Ok(p.0.clone());
    }
    let made = ctx.eval(boa_engine::Source::from_bytes(include_str!("private.js")))?;
    let made = made.as_object().ok_or_else(|| type_err("no private store"))?;
    top.host_defined_mut().insert(Private(made.clone()));
    Ok(made)
}

/// Helper: a native method bound by `ClassBuilder::method`.
pub(crate) fn method(
    class: &mut ClassBuilder<'_>,
    name: &str,
    len: usize,
    f: fn(&JsValue, &[JsValue], &mut Context) -> JsResult<JsValue>,
) {
    class.method(js_string!(name), len, on_this(f));
}

pub(crate) type NativeFn = fn(&JsValue, &[JsValue], &mut Context) -> JsResult<JsValue>;

/// E144-M8: a member of a node. A custom element keeps its prototypes when it
/// moves to the document of another frame, but a native works on the document
/// of its own realm: run the one of the realm the node is in.
pub(crate) fn on_this(f: NativeFn) -> NativeFunction {
    NativeFunction::from_copy_closure(move |this, args, ctx| run_at(f, this, this, args, ctx))
}

/// As [`on_this`], for a shim's native: the node is its first argument.
pub(crate) fn on_arg(f: NativeFn) -> NativeFunction {
    NativeFunction::from_copy_closure(move |this, args, ctx| {
        let node = args.first().cloned().unwrap_or_default();
        run_at(f, &node, this, args, ctx)
    })
}

fn run_at(
    f: NativeFn,
    node: &JsValue,
    this: &JsValue,
    args: &[JsValue],
    ctx: &mut Context,
) -> JsResult<JsValue> {
    match crate::frames::elsewhere(node, ctx)? {
        None => f(this, args, ctx),
        Some(realm) => {
            let f = NativeFunction::from_fn_ptr(f);
            let f = boa_engine::object::FunctionObjectBuilder::new(&realm, f).build();
            f.call(this, args, ctx)
        }
    }
}

/// Helper: a getter (and optional setter) accessor on the class prototype, so
/// it re-resolves against the live (possibly mutated) tree on each access.
pub(crate) fn accessor(
    class: &mut ClassBuilder<'_>,
    name: &str,
    get: NativeFn,
    set: Option<NativeFn>,
) {
    let realm = class.context().realm().clone();
    // E198-M1: named as Web IDL has it.
    let made = |f, kind, len| {
        let f = boa_engine::object::FunctionObjectBuilder::new(&realm, on_this(f));
        f.name(js_string!(format!("{kind} {name}"))).length(len).build()
    };
    let getter = made(get, "get", 0);
    let setter = set.map(|s| made(s, "set", 1));
    class.accessor(
        js_string!(name),
        Some(getter),
        setter,
        boa_engine::property::Attribute::all(),
    );
}
