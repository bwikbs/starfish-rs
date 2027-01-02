//! starfish-js (E4-M1) — integrate the Boa pure-Rust JS engine so a page's
//! `<script>`s (inline + external via the existing `ResourceLoader`) execute in
//! document order against one shared `Context`; `console.{log,info,warn,error,
//! debug}` are captured; minimal `window`/`navigator`/`location`/`document`
//! globals exist so common scripts don't `ReferenceError`. Script errors are
//! NON-FATAL — captured as values, never propagated. See `docs/design/E4-M1.md`.
//!
//! NO DOM bindings in M1 beyond a read-only `document.{title,URL}` probe; events
//! and timers are deferred (M2/M3). The `&mut Document` signature + the internal
//! `Rc<RefCell<Document>>` seam are wired now so M2 slots in without re-plumbing
//! style/layout/paint.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use boa_engine::{Context, JsValue};
use starfish_dom::{Document, Fires, NodeId, Pointer, TouchPoint};
use starfish_net::csp::Asker; // E143-M9
use starfish_net::{ResourceLoader, Url};
use starfish_style::Viewport;

mod collect;
mod console;
mod dom;
mod frames; // E99-M3
mod importmap; // E147-M4
mod globals;
#[cfg(feature = "idb")]
mod idb; // E106-M2
#[cfg(feature = "webcrypto")]
mod crypto; // E106-M3
mod inspect; // E105-M2
#[cfg(not(feature = "intl"))]
mod intl; // E154-M2
mod memory; // E104-M2
pub mod tasks; // E102-M1
pub use dom::animation::ScriptAnimations; // E100-M4
pub use globals::USER_AGENT; // E105-M3
pub use inspect::{with_setup, Argument, EvalOptions, Evaluated, Json, Property, RemoteValue, Setup}; // E105-M2
#[cfg(feature = "wasm")]
mod wasm; // E165
#[cfg(feature = "workers")] // E104-M5
mod worker; // E102-M4
// E104-M5: without workers, only the structured clone `postMessage` uses.
#[cfg(not(feature = "workers"))]
mod worker {
    #[path = "clone.rs"]
    pub(crate) mod clone;
    pub(crate) enum ToWorker {
        Wake,
    }
}
#[cfg(feature = "canvas")] // E104-M5
pub use dom::canvas::{set_canvas_rasterizer, CanvasRasterizer, WorkerFonts}; // E100-M5
pub use dom::clipboard::{Clipboard, MemoryClipboard}; // E101-M3
pub use dom::geometry::{set_painting, set_text_measurer, Painting}; // E105-M3c, E156-M2
pub use dom::resource::{set_image_sizer, ImageSizer}; // E108-M1
pub use dom::{set_sheet_collector, SheetCollector}; // E108-M3
pub use dom::{set_smil_sampler, SmilSampler}; // E117-M3
pub use dom::{set_smil_timeline, set_svg_geometry, SmilTimeline, SvgGeometry}; // E117-M4

/// One captured `console` call.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConsoleMessage {
    pub level: ConsoleLevel,
    /// Already-stringified, space-joined arguments.
    pub text: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConsoleLevel {
    Log,
    Info,
    Warn,
    Error,
    Debug,
}

/// One uncaught script error (a thrown value or a load failure), captured —
/// never propagated. `message` is the engine's display of the thrown value or a
/// "failed to load …" message; `src` carries the offending source URL when
/// known (a load failure). Execution continues with the next script.
#[derive(Debug, Clone)]
pub struct ScriptError {
    pub message: String,
    pub src: Option<String>,
}

/// Something a script asked the embedder (a window shell) to do (E81-M1).
#[derive(Debug, Clone, PartialEq)]
pub enum HostRequest {
    /// `location.href = …` / `location.assign()` / `location.replace()`: load
    /// this (already resolved) URL. E143-M9: and the document that asked,
    /// without which a `javascript:` URL does not run.
    /// E233-M1: whether in the place of the entry that is shown.
    Navigate(Url, Option<Asker>, bool),
    /// `location.reload()`.
    Reload,
    /// `history.back()` (-1) / `history.forward()` (1) / `history.go(n)`.
    HistoryGo(i32),
    /// `element.focus()` (`Some`) / `element.blur()` on the focused element
    /// (`None`).
    Focus(Option<NodeId>),
    /// E108-M5: `element.focus()` / `blur()` moved the focus (`None`: to no
    /// element) and fired its events already.
    Focused(Option<NodeId>),
    /// E195-M2: `select.showPicker()`.
    Picker(NodeId),
    /// E108-M1: `form.submit()` (the `<form>`) / `form.requestSubmit(button)`.
    Submit(NodeId),
    /// `history.pushState()` / `replaceState()` (and a `location.hash`
    /// assignment): add (or replace) a session-history entry for `url`
    /// WITHOUT loading it. `id` names the entry's state object, kept by the
    /// session; the shell hands it back through `ScriptSession::traverse`
    /// when the user returns to the entry (E85).
    /// E180-M2: `jump`: the window goes to the fragment (`location.hash = …`).
    PushState { url: Url, replace: bool, id: u32, jump: bool },
    /// E180-M1: `history.scrollRestoration = …`: whether the page itself scrolls back to
    /// where the user was (`manual`).
    ManualScroll(bool),
    /// E105-M3b: `scrollTo()` and its like: scroll the window to this `y`.
    Scroll(f32, f32),
    /// E105-M3b: `document.close()` ended a document scripts wrote, and its
    /// `load` event fired.
    Written,
}

/// What [`run_scripts`] produces. Purely observational in M1.
#[derive(Debug, Default)]
pub struct ScriptOutcome {
    /// Captured console calls in global call order.
    pub console: Vec<ConsoleMessage>,
    /// Captured errors in script-encounter order.
    pub errors: Vec<ScriptError>,
    /// Number of `<script>` elements actually executed (skipped modules / failed
    /// loads not counted).
    pub executed: usize,
    /// E100-M4: the `element.animate()` animations, for the render to sample
    /// (filled by [`run_scripts`], whose context is gone by then).
    pub animations: ScriptAnimations,
    /// E99-M1: the child frames scripts loaded (filled by [`run_scripts`],
    /// like `animations`); a live page asks [`ScriptSession::frames`].
    pub frames: Vec<FrameSnapshot>,
    /// E108-M6: how far to the right and down scripts scrolled the window (filled by
    /// [`run_scripts`]); a live page's come as [`HostRequest::Scroll`].
    pub scroll: (f32, f32),
}

impl std::fmt::Debug for FrameSnapshot {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "FrameSnapshot({})", self.url)
    }
}

/// E99-M1: the document of one `<iframe>` as the script side holds it — a
/// frame's scripts run in the parent's context (their own realm), so the
/// render gets the result from here instead of loading the frame again.
#[derive(Clone)]
pub struct FrameSnapshot {
    /// The `<iframe>` element in the parent document.
    pub element: NodeId,
    /// The frame document's URL (`about:blank`, `about:srcdoc`, …).
    pub url: Url,
    /// The frame's DOM after its scripts ran.
    pub doc: Document,
    /// Its own child frames.
    pub frames: Vec<FrameSnapshot>,
    /// E143-M9: the document, as one that asks for a navigation.
    pub asker: Option<Asker>,
    /// E99-M5: the document itself, as the frame's realm holds it — what the
    /// embedder's default actions (typing, a checkbox toggle, a scroll
    /// offset, the interaction state) write to, and its identity. `None`
    /// while the frame has not loaded.
    pub live: Option<Rc<RefCell<Document>>>,
    /// E152-M3: what its scripts measure text with: its own fonts.
    pub fonts: Option<Rc<dyn starfish_layout::TextMeasurer>>,
}

/// Execute every `<script>` in `doc` in document order against a single shared
/// Boa context, fetching external scripts (`<script src>`) against `base`
/// through `loader`.
///
/// NEVER panics, NEVER returns `Err`: a script that throws or a `src` that fails
/// to load is captured into the returned [`ScriptOutcome`] and execution
/// proceeds with the next script.
///
/// `viewport` is the render viewport width (px); E19-M2 lays out on demand
/// against it to answer `getBoundingClientRect`/`offsetWidth`/etc.
///
/// Ownership seam (M2): the `Document` is moved into an internal
/// `Rc<RefCell<Document>>` for the duration of scripting and reclaimed
/// afterwards. M1 does not mutate the DOM (no host object holds a clone), but the
/// seam is built + torn down here so M2 can hand Boa host objects a
/// `Rc::clone(&shared)` without re-plumbing this function or `render_document`.
pub fn run_scripts(
    doc: &mut Document,
    base: &Url,
    loader: &dyn ResourceLoader,
    sheets: Rc<Vec<starfish_css::Stylesheet>>,
    viewport: impl Into<Viewport>,
) -> ScriptOutcome {
    // 1. Collect script sources up front (immutable walk), so document order is
    //    fixed before any script could mutate the tree (M2).
    let (scripts, load_errors) = collect::collect_scripts(doc, base, &client_of(doc, base), loader);
    if scripts.is_empty() && load_errors.is_empty() && !has_inline_handler(doc, false) {
        // Zero overhead for the common script-free, handler-free page: no Context
        // built. A page with only an inline `on*` handler (e.g. `<body onload>`)
        // still needs the load sequence, so it falls through.
        return ScriptOutcome::default();
    }

    // The session borrows `loader` through a raw pointer; it is finished (pointer
    // nulled, context dropped) right here, inside the borrow. `mem::take` leaves
    // `*doc` a valid empty Document while JS runs.
    let (mut session, mut outcome) = ScriptSession::begin(
        std::mem::take(doc),
        (scripts, load_errors),
        base,
        loader,
        sheets,
        viewport.into(),
        false,
    );
    if let Some(ctx) = &session.ctx {
        outcome.animations = dom::animation::take(ctx); // E100-M4
    }
    outcome.frames = session.frames(); // E99-M3
    let mut scrolls = session.take_requests().into_iter().filter_map(|r| match r {
        HostRequest::Scroll(x, y) => Some((x, y)),
        _ => None,
    });
    outcome.scroll = scrolls.next_back().unwrap_or_default(); // E108-M6
    *doc = session.finish();
    outcome
}

/// Result of dispatching one host event.
#[derive(Debug, Default)]
pub struct EventOutcome {
    /// A listener called `preventDefault()` on the (cancelable) event.
    pub default_prevented: bool,
    /// Console calls made during this dispatch only.
    pub console: Vec<ConsoleMessage>,
    /// Errors thrown during this dispatch only.
    pub errors: Vec<ScriptError>,
}

impl EventOutcome {
    /// And then `next` happened.
    fn and(&mut self, next: EventOutcome) {
        self.default_prevented = next.default_prevented;
        self.console.extend(next.console);
        self.errors.extend(next.errors);
    }
}

/// Extra fields for a host-dispatched event.
#[derive(Debug, Clone, Copy, Default)]
pub struct EventInit<'a> {
    /// String own-properties (`key`, `data`, …).
    pub strings: &'a [(&'a str, &'a str)],
    /// Numeric own-properties (`clientX`, `button`, …).
    pub numbers: &'a [(&'a str, f64)],
    /// `false`: run listeners / inline handlers on the target only (`mouseenter`, `mouseleave`, `focus`, `blur`).
    pub no_bubble: bool,
    /// E105-M4: the Ctrl, Shift and Alt keys held, for a mouse or key event.
    /// A session fills them in ([`ScriptSession::set_modifiers`]).
    pub modifiers: [bool; 3],
    /// E157-M7: `relatedTarget`, in the document of the target; filled in as well
    /// ([`ScriptSession::set_related`]).
    pub related: Option<NodeId>,
    /// E177-M3: the fingers of a touch event, and whether it can be cancelled.
    pub touches: &'a [TouchPoint],
    pub uncancelable: bool,
    /// E179-M1: the `dataTransfer` of an event of a drag.
    pub data: Option<&'a boa_engine::JsObject>,
}

/// A script context that outlives loading: page listeners stay registered, so
/// the host can fire events at the document later ([`Self::dispatch_event`]).
pub struct ScriptSession {
    /// E105-M2: the values the host holds; made on first use. Before `ctx`:
    /// they are values of it.
    inspector: Option<inspect::Inspector>,
    /// E105-M2: what scripts sent through `Setup::bindings`.
    messages: inspect::Messages,
    modifiers: [bool; 3], // E105-M4
    related: Option<NodeId>, // E157-M7
    drag: Option<dom::clipboard::Drag>, // E179-M1
    /// The main button is down.
    /// The buttons of the mouse or the pen that are down (`MouseEvent.buttons`).
    buttons: u16,
    /// `pointerdown` was cancelled: no mouse events until `pointerup`.
    pointer_only: bool,
    pointer: Pointer, // E177-M1
    /// The finger `pointer` stands for left the screen.
    lifted: bool,
    /// Where each pointer last moved to, for `movementX`.
    last_at: HashMap<u32, (f64, f64)>,
    // Field order is load-bearing: `ctx` (whose `DomState` holds a raw pointer
    // to the loader) drops before `_loader`.
    /// `None` for a script-free, handler-free page (no context is ever built).
    ctx: Option<Context>,
    shared: Rc<RefCell<Document>>,
    console: Rc<RefCell<Vec<ConsoleMessage>>>,
    /// Keeps the loader `DomState` points at alive (`None`: no context, or the
    /// borrowed-loader session `run_scripts` finishes before returning).
    _loader: Option<Rc<dyn ResourceLoader>>,
    /// E99-M3: `frames::stamp` when the frames were last looked at.
    frame_stamp: std::cell::Cell<u64>,
    /// E105-M2: what a page without scripts needs to get a context after all.
    late: Option<Box<Late>>,
}

/// E105-M2: the arguments `ScriptSession::begin` was not called with.
struct Late {
    base: Url,
    loader: Rc<dyn ResourceLoader>,
    sheets: Rc<Vec<starfish_css::Stylesheet>>,
    viewport: Viewport,
    realtime: bool,
    /// E143-M9: the document's (`frames::window_origin`).
    origin: String,
}

/// E190-M3: the "mouse event" that is `pointerrawupdate` only, before a `mousemove`.
pub const RAW: &str = "mouserawupdate";

impl ScriptSession {
    /// Exactly what [`run_scripts`] does up to and including run-to-quiescence,
    /// but the context is kept. A page with no script and no inline `on*`
    /// handler builds no context at all.
    ///
    /// The loader is an `Rc` because `DomState` keeps a raw pointer to it for
    /// `fetch`/XHR: the session holds this `Rc` for as long as its context
    /// lives, and the pointee of an `Rc` never moves, so the pointer is valid
    /// whenever JS can run (only inside `start` / `dispatch_event`).
    pub fn start(
        doc: Document,
        base: &Url,
        loader: Rc<dyn ResourceLoader>,
        sheets: Rc<Vec<starfish_css::Stylesheet>>,
        viewport: impl Into<Viewport>,
    ) -> (ScriptSession, ScriptOutcome) {
        Self::start_with(doc, base, loader, sheets, viewport.into(), false)
    }

    /// Like [`Self::start`], but in real-time mode: scripts, microtasks and
    /// DOMContentLoaded / load run as usual, but only timers due at virtual time
    /// 0 (delay-0 chains, within the usual budgets) run; later timers stay
    /// queued for [`Self::advance`]. `dispatch_event*` on a real-time session
    /// likewise runs only what is due "now".
    pub fn start_realtime(
        doc: Document,
        base: &Url,
        loader: Rc<dyn ResourceLoader>,
        sheets: Rc<Vec<starfish_css::Stylesheet>>,
        viewport: impl Into<Viewport>,
    ) -> (ScriptSession, ScriptOutcome) {
        Self::start_with(doc, base, loader, sheets, viewport.into(), true)
    }

    fn start_with(
        doc: Document,
        base: &Url,
        loader: Rc<dyn ResourceLoader>,
        sheets: Rc<Vec<starfish_css::Stylesheet>>,
        viewport: Viewport,
        realtime: bool,
    ) -> (ScriptSession, ScriptOutcome) {
        let client = client_of(&doc, base);
        let (scripts, load_errors) = collect::collect_scripts(&doc, base, &client, &*loader);
        let idle = scripts.is_empty() && load_errors.is_empty() && !inspect::has_setup(); // E105-M2
        if idle && !has_inline_handler(&doc, true) {
            let base = base.clone();
            let origin = frames::window_origin(&base, &doc);
            let session = ScriptSession {
                inspector: None,
                messages: Default::default(),
                late: Some(Box::new(Late { base, loader, sheets, viewport, realtime, origin })),
                ctx: None,
                modifiers: [false; 3],
                related: None,
                drag: None,
                buttons: 0,
                pointer_only: false,
                pointer: Pointer::default(),
                lifted: false,
                last_at: HashMap::new(),
                shared: Rc::new(RefCell::new(doc)),
                console: Rc::default(),
                _loader: None,
                frame_stamp: Default::default(),
            };
            return (session, ScriptOutcome::default());
        }
        let (mut session, outcome) = Self::begin(
            doc,
            (scripts, load_errors),
            base,
            &*loader,
            sheets,
            viewport,
            realtime,
        );
        session._loader = Some(loader);
        (session, outcome)
    }

    /// E105-M2: give a page without scripts its context.
    fn ensure_context(&mut self) {
        let Some(late) = self.late.take() else {
            return;
        };
        let Late { base, loader, sheets, viewport, realtime, origin } = *late;
        frames::KNOWN_ORIGIN.set(Some(origin));
        let doc = self.shared.take();
        let none = (Vec::new(), Vec::new());
        let (mut session, _) =
            Self::begin(doc, none, &base, &*loader, sheets, viewport, realtime);
        session._loader = Some(loader);
        *self = session;
    }

    /// Build the context and run the load sequence. The returned session's
    /// `DomState` points at `loader` WITHOUT keeping it alive: the caller must
    /// either store an owner of it in `_loader` or `finish` the session before
    /// the borrow ends.
    fn begin(
        doc: Document,
        (scripts, load_errors): (Vec<collect::ScriptSource>, Vec<String>),
        base: &Url,
        loader: &dyn ResourceLoader,
        sheets: Rc<Vec<starfish_css::Stylesheet>>,
        viewport: Viewport,
        realtime: bool,
    ) -> (ScriptSession, ScriptOutcome) {
        // 2. Move the Document into a shared cell for the duration of scripting.
        let shared: Rc<RefCell<Document>> = Rc::new(RefCell::new(doc));

        // 3. Build the Boa context, register the capturing console + globals
        //    (globals reads `shared` for the document.title probe; M2 stores a clone).
        // E102-M5: the host hooks gate `eval` on CSP.
        let hooks = Rc::new(dom::csp::Hooks);
        let mut ctx = Context::builder()
            .host_hooks(hooks)
            .module_loader(Rc::new(dom::module::Loader)) // E147-M2
            .build()
            .unwrap_or_default();
        let console_sink = console::install(&mut ctx);
        globals::install(&mut ctx, &shared, base, loader, Some(sheets), viewport);
        if realtime {
            dom::timer::set_realtime(&mut ctx);
            dom::animation::set_live(&ctx); // E139-M1
        }

        let messages = inspect::Messages::default(); // E105-M2

        // 4. Execute each script in order in the SHARED context. A throw is captured,
        //    not propagated; the next script still runs.
        let mut errors: Vec<ScriptError> = load_errors
            .into_iter()
            .map(|m| ScriptError {
                message: m,
                src: None,
            })
            .collect();
        inspect::install(&mut ctx, &messages, &mut errors); // E105-M2
        let executed = run_collected(&mut ctx, scripts, &mut errors);

        // 4b. Run to quiescence (E4-M3): drain microtasks, fire DOMContentLoaded +
        //     load, then drain the bounded timer queue (microtasks after each step).
        //     Every callback mutates the same `shared` arena; all throws are caught.
        run_to_quiescence(&mut ctx, &shared, &mut errors);

        // E104-M4: what the load's `getComputedStyle` / geometry calls left
        // behind is a second styled tree and box tree of the page, held while
        // it is rendered; a later call builds them again.
        // shortcut: kept after a call made by an event or a timer, so that a
        // handler reading on every event stays fast; drop those too (after
        // some idle time) if a long-lived page is found holding them unused.
        // E139-M2: but for a page with transitions, whose styles the next
        // change is compared with.
        if let Some(state) = ctx.realm().host_defined().get::<dom::DomState>() {
            let mut shown = state.shown.borrow_mut();
            match shown.as_mut().filter(|_| realtime && dom::animation::watches(&ctx)) {
                Some(s) => s.root = None,
                None => *shown = None,
            }
        }

        let outcome = ScriptOutcome {
            console: console_sink.take(),
            errors,
            executed,
            animations: Default::default(),
            frames: Vec::new(),
            scroll: (0.0, 0.0),
        };
        let frame_stamp = frames::stamp(&ctx).into(); // E99-M3
        let session = ScriptSession {
            inspector: None,
            messages,
            late: None,
            ctx: Some(ctx),
            modifiers: [false; 3],
            related: None,
            drag: None,
            buttons: 0,
            pointer_only: false,
            pointer: Pointer::default(),
            lifted: false,
            last_at: HashMap::new(),
            shared,
            console: console_sink,
            _loader: None,
            frame_stamp,
        };
        (session, outcome)
    }

    /// Shared view of the live document (post-script DOM, further mutated by
    /// later events).
    pub fn document(&self) -> std::cell::Ref<'_, Document> {
        self.shared.borrow()
    }

    pub fn document_mut(&self) -> std::cell::RefMut<'_, Document> {
        self.shared.borrow_mut()
    }

    /// Fire a bubbling, cancelable event of `event_type` (e.g. "click") at
    /// element `target`, as if the user did it: `addEventListener` listeners and
    /// inline `on<type>` attribute handlers run along the bubble path, then
    /// microtasks and the bounded timer queue drain like at load. Never panics;
    /// listener / handler throws are captured into `errors`.
    pub fn dispatch_event(&mut self, target: NodeId, event_type: &str) -> EventOutcome {
        self.dispatch_event_with(target, event_type, &[])
    }

    /// [`Self::dispatch_event`] with extra own data properties (string values)
    /// copied onto the event object before dispatch, e.g. `[("key", "a")]` for
    /// `keydown`, `[("data", "a"), ("inputType", "insertText")]` for `input`.
    pub fn dispatch_event_with(
        &mut self,
        target: NodeId,
        event_type: &str,
        init: &[(&str, &str)],
    ) -> EventOutcome {
        let init = EventInit {
            strings: init,
            ..Default::default()
        };
        self.dispatch_event_init(target, event_type, init)
    }

    /// [`Self::dispatch_event`] with extra string / numeric own data properties
    /// copied onto the event object before dispatch; `init.no_bubble` keeps the
    /// event on `target` (`event.bubbles === false`).
    pub fn dispatch_event_init(
        &mut self,
        target: NodeId,
        event_type: &str,
        init: EventInit<'_>,
    ) -> EventOutcome {
        self.dispatch_event_in_frame(&[], target, event_type, init)
    }

    /// E99-M5: [`Self::dispatch_event_init`] at `target` in the document of
    /// the frame reached through the `<iframe>` elements `path` (outermost
    /// first; empty: the page's own document), in that frame's realm. The
    /// event does not leave the frame's window.
    pub fn dispatch_event_in_frame(
        &mut self,
        path: &[NodeId],
        target: NodeId,
        event_type: &str,
        mut init: EventInit<'_>,
    ) -> EventOutcome {
        init.modifiers = self.modifiers;
        init.related = self.related;
        let Some(ctx) = self.ctx.as_mut() else {
            return EventOutcome::default();
        };
        if path.is_empty() && target.index() >= self.shared.borrow().node_count() {
            return EventOutcome::default();
        }
        let (default_prevented, thrown) = match path {
            [] => dom::event::dispatch_from_host(target, event_type, init, ctx),
            _ => frames::dispatch(ctx, path, target, event_type, init),
        };
        let mut errors: Vec<ScriptError> = thrown
            .into_iter()
            .map(|message| ScriptError { message, src: None })
            .collect();
        run_microtasks(ctx, &mut errors);
        dom::timer::reset_budget(ctx);
        frames::reset_budget(ctx); // E99-M3
        drain_timers(ctx, &mut errors);
        self.note_frames();
        EventOutcome {
            default_prevented,
            console: self.console.take(),
            errors,
        }
    }

    /// E157-M7: the user moved the focus from `old` to `new`: the events of it, with
    /// nothing in focus at `blur`.
    pub fn move_focus(&mut self, old: Option<NodeId>, new: Option<NodeId>) -> EventOutcome {
        let count = self.shared.borrow().node_count();
        let known = |n: Option<NodeId>| n.filter(|n| n.index() < count);
        let Some(ctx) = self.ctx.as_mut() else {
            return EventOutcome::default();
        };
        let seen = self.shared.borrow().interaction();
        let before = starfish_dom::Interaction { focus: known(old), ..seen };
        self.shared.borrow_mut().set_interaction(before);
        let mut thrown = Vec::new();
        dom::node::change_focus(ctx, &self.shared, known(new), Some(&mut thrown));
        let error = |message| ScriptError { message, src: None };
        let mut errors: Vec<ScriptError> = thrown.into_iter().map(error).collect();
        run_microtasks(ctx, &mut errors);
        dom::timer::reset_budget(ctx);
        frames::reset_budget(ctx);
        drain_timers(ctx, &mut errors);
        self.note_frames();
        EventOutcome { default_prevented: false, console: self.console.take(), errors }
    }

    /// Fire a mouse event with the standard coordinate/button fields.
    // shortcut: no `offsetX`/`offsetY` (needs layout), add when a page reads them.
    #[allow(clippy::too_many_arguments)]
    pub fn dispatch_mouse_event(
        &mut self,
        target: NodeId,
        event_type: &str,
        client: (f64, f64),
        page: (f64, f64),
        button: i16,
        buttons: u16,
        detail: i32,
    ) -> EventOutcome {
        let at = (client, page);
        self.dispatch_mouse_event_in_frame(&[], target, event_type, at, button, buttons, detail)
    }

    /// E99-M5: [`Self::dispatch_mouse_event`] in the frame at `path` (see
    /// [`Self::dispatch_event_in_frame`]); the coordinates are the frame's.
    #[allow(clippy::too_many_arguments)]
    pub fn dispatch_mouse_event_in_frame(
        &mut self,
        path: &[NodeId],
        target: NodeId,
        event_type: &str,
        (client, page): ((f64, f64), (f64, f64)),
        button: i16,
        buttons: u16,
        detail: i32,
    ) -> EventOutcome {
        // E190-M3: nearly no page listens for it.
        if event_type == RAW && !self.hears_raw(path, target) {
            return EventOutcome::default();
        }
        // E105-M4: a drag keeps the button down.
        let bit = [1, 4, 2, 8, 16].get(button as usize).copied().unwrap_or(0);
        let before = self.buttons;
        let Pointer { kind, id, primary, fires } = self.pointer;
        // E177-M2: a finger has no buttons, but counts as one that is down.
        let finger = fires == Fires::Pointer;
        match event_type {
            "mousedown" if !finger => self.buttons |= bit,
            "mouseup" if !finger => self.buttons &= !bit,
            "mouseup" | "mousecancel" if finger => self.lifted = true,
            "mousecancel" => self.buttons = 0, // E179-M2: a drag took them
            _ => {}
        }
        let buttons = if finger { u16::from(!self.lifted) } else { buttons | self.buttons };
        // E157-M7: the button this is about, or that is down as the mouse moves.
        let presses = matches!(event_type, "mousedown" | "mouseup" | "click" | "dblclick" | "auxclick" | "contextmenu");
        let which = if presses { button + 1 } else { i16::from(buttons & 1 != 0) };
        let mut moved = (0.0, 0.0);
        if event_type == "mousedown" {
            self.last_at.insert(id, client);
        } else if event_type == "mousemove" {
            // shortcut: in the frame's own coordinates, so wrong for the first move in another
            // frame; keep the window's when something needs that one.
            let was = self.last_at.insert(id, client).unwrap_or(client);
            moved = (client.0 - was.0, client.1 - was.1);
        } else if event_type == RAW {
            moved = self.last_at.get(&id).map_or(moved, |was| (client.0 - was.0, client.1 - was.1));
        }
        let numbers = [
            ("clientX", client.0),
            ("clientY", client.1),
            ("pageX", page.0),
            ("pageY", page.1),
            ("screenX", client.0),
            ("screenY", client.1),
            ("x", client.0),
            ("y", client.1),
            ("button", f64::from(button)),
            ("buttons", f64::from(buttons)),
            ("which", f64::from(which)),
            ("detail", f64::from(detail)),
            ("movementX", moved.0),
            ("movementY", moved.1),
        ];
        // Only a pointer event knows parts of a pixel (as Chrome).
        let whole = numbers.map(|(k, v)| (k, v.floor()));
        let clicks = matches!(event_type, "click" | "auxclick" | "contextmenu");
        let whole: Vec<_> = whole.into_iter().chain(clicks.then_some(("pointerId", f64::from(id)))).collect();
        let click: &[_] = if clicks { &[("pointerType", kind.name())] } else { &[] };
        let init = EventInit { strings: click, numbers: &whole, ..Default::default() };
        // E108-M5: a disabled form control gets no clicks (HTML §4.10.18.5).
        if matches!(event_type, "click" | "dblclick" | "auxclick") && path.is_empty() {
            let doc = self.document();
            let control = std::iter::successors(Some(target), |&n| doc.parent(n))
                .find(|&n| matches!(doc.tag_name(n), Some("button" | "input" | "select" | "textarea")));
            if control.is_some_and(|c| doc.form_disabled(c)) {
                return EventOutcome::default();
            }
        }
        // E105-M4: the pointer event, then the mouse event that goes with it.
        let Some(what) = event_type.strip_prefix("mouse") else {
            return self.dispatch_event_in_frame(path, target, event_type, init);
        };
        if fires == Fires::Mouse {
            return match self.pointer_only {
                true => EventOutcome::default(),
                false => self.dispatch_event_in_frame(path, target, event_type, init),
            };
        }
        let (at_once, crosses) = (matches!(what, "down" | "up" | "cancel"), matches!(what, "over" | "out" | "enter" | "leave"));
        let mut out = EventOutcome::default();
        let mut target = target;
        self.in_frame(path, &mut out, |ctx| {
            dom::view::arrive(ctx, Pointer { kind, id, primary, fires }, buttons != 0);
            // Where the pointer went is for the caller to say (`captor`).
            if !crosses {
                target = dom::view::settle(ctx, id, false).unwrap_or(target);
            }
            // A finger is captured by what it touches (Pointer Events §4.1.3.3).
            if finger && what == "down" {
                dom::view::set_capture(ctx, id, Some(target));
            }
        });
        // One of many buttons is not a press or a release of the pointer (§4.1.1.2).
        let what_happened = match what {
            "down" if before != 0 => "move",
            "up" if buttons != 0 => "move",
            _ => what,
        };
        let pointer: Vec<(&str, f64)> = numbers
            .into_iter()
            .filter(|(k, _)| *k != "detail")
            .chain([
                ("pointerId", f64::from(id)),
                // Nothing changed about the buttons.
                ("button", if at_once || finger && crosses { f64::from(button) } else { -1.0 }),
                ("pressure", if buttons != 0 { 0.5 } else { 0.0 }),
            ])
            .collect();
        let strings = [("pointerType", kind.name()), ("isPrimary", if primary { "true" } else { "" })];
        let first = EventInit { strings: &strings, numbers: &pointer, ..init };
        // The mouse event goes to what is left of the way there.
        let way: Vec<NodeId> = match path {
            [] => {
                let doc = self.document();
                std::iter::successors(Some(target), |&n| doc.composed_parent(n)).collect()
            }
            _ => Vec::new(),
        };
        // E190-M3
        if event_type == RAW || what_happened == "move" && at_once && self.hears_raw(path, target) {
            out.and(self.dispatch_event_in_frame(path, target, "pointerrawupdate", first));
            if event_type == RAW {
                out.default_prevented = true; // heard
                return out;
            }
            self.in_frame(path, &mut out, |ctx| target = dom::view::settle(ctx, id, false).unwrap_or(target));
        }
        out.and(self.dispatch_event_in_frame(path, target, &format!("pointer{what_happened}"), first));
        if what_happened == "down" {
            self.pointer_only = out.default_prevented;
        }
        out.default_prevented &= finger;
        let suppressed = self.pointer_only && (at_once || what == "move");
        if fires == Fires::Both && !suppressed && what != "cancel" {
            let left = way.iter().find(|&&n| self.document().is_connected(n));
            let target = left.copied().unwrap_or(target);
            out.and(self.dispatch_event_in_frame(path, target, event_type, init));
        }
        if matches!(what_happened, "up" | "cancel") {
            self.pointer_only &= finger; // a tap asks for it
            self.in_frame(path, &mut out, |ctx| {
                dom::view::set_capture(ctx, id, None);
                dom::view::settle(ctx, id, false);
            });
        }
        out
    }

    /// E190-M3: whether the frame at `path` listens for `pointerrawupdate` at `target`.
    fn hears_raw(&mut self, path: &[NodeId], target: NodeId) -> bool {
        let Some(ctx) = self.ctx.as_mut() else { return false };
        let mut hears = false;
        frames::within(ctx, path, |ctx| {
            hears = dom::event::heard(target, "pointerrawupdate", ctx) && dom::handler::secure(&ctx.global_object(), ctx);
        });
        hears && self.pointer.fires != Fires::Mouse
    }

    /// E177-M1: `f` in the realm of the frame at `path`; `out` gets what its scripts say.
    fn in_frame(&mut self, path: &[NodeId], out: &mut EventOutcome, f: impl FnOnce(&mut Context)) {
        let Some(ctx) = self.ctx.as_mut() else { return };
        frames::within(ctx, path, f);
        out.console.extend(self.console.take());
    }

    /// E177-M1: the events from now on are those of `pointer`. `pointer_only`: its
    /// `pointerdown` was cancelled, so it makes no mouse events.
    pub fn set_pointer(&mut self, pointer: Pointer, pointer_only: bool) {
        if pointer != self.pointer {
            (self.pointer, self.pointer_only, self.lifted) = (pointer, pointer_only, false);
        }
    }

    /// E177-M1: the element of the frame at `path` that has the pointer. `settle`: an event
    /// of it is about to be fired, so a capture that waits for that ends now; one that begins
    /// has its `gotpointercapture` with the event.
    pub fn captor(&mut self, path: &[NodeId], settle: bool) -> (Option<NodeId>, EventOutcome) {
        let (id, mut out, mut found) = (self.pointer.id, EventOutcome::default(), None);
        self.in_frame(path, &mut out, |ctx| {
            found = if settle { dom::view::settle(ctx, id, true) } else { dom::view::captured(ctx, id) };
        });
        (found, out)
    }

    /// E177-M1: the pointer is no more: a finger that left the screen.
    pub fn drop_pointer(&mut self, path: &[NodeId]) {
        let id = self.pointer.id;
        self.last_at.remove(&id);
        self.in_frame(path, &mut EventOutcome::default(), |ctx| dom::view::gone(ctx, id));
    }

    /// E177-M3: a `touchstart`, `touchmove`, … at `target`, where the finger it is about
    /// went down, in the frame at `path` with the `touches`.
    pub fn dispatch_touch_event_in_frame(
        &mut self,
        path: &[NodeId],
        target: NodeId,
        event_type: &str,
        touches: &[TouchPoint],
        uncancelable: bool,
    ) -> EventOutcome {
        let init = EventInit { touches, uncancelable, ..Default::default() };
        self.dispatch_event_in_frame(path, target, event_type, init)
    }

    /// E108-M5: the wheel turned by `delta` px over `target`: a `wheel` event.
    pub fn dispatch_wheel_event_in_frame(
        &mut self,
        path: &[NodeId],
        target: NodeId,
        (client, page): ((f64, f64), (f64, f64)),
        delta: (f64, f64),
    ) -> EventOutcome {
        let numbers = [
            ("clientX", client.0),
            ("clientY", client.1),
            ("pageX", page.0),
            ("pageY", page.1),
            ("screenX", client.0),
            ("screenY", client.1),
            ("x", client.0),
            ("y", client.1),
            ("deltaX", delta.0),
            ("deltaY", delta.1),
        ];
        let init = EventInit { numbers: &numbers, ..Default::default() };
        self.dispatch_event_in_frame(path, target, "wheel", init)
    }

    /// E99-M5: the user followed a link or submitted a form (`post`: its
    /// body as (content type, bytes)) inside the frame at `path` (not
    /// empty): load `url` there — a new realm, its scripts, `load` at the
    /// `<iframe>` — like `location.href = …` in the frame.
    pub fn navigate_frame(
        &mut self,
        path: &[NodeId],
        url: &Url,
        post: Option<(String, Vec<u8>)>,
        asker: Option<&Asker>,
    ) -> EventOutcome {
        let Some(ctx) = self.ctx.as_mut() else {
            return EventOutcome::default();
        };
        frames::navigate_to(ctx, path, url.clone(), post, asker.cloned());
        let mut errors = Vec::new();
        dom::timer::reset_budget(ctx);
        frames::reset_budget(ctx);
        drain_timers(ctx, &mut errors); // runs the queued load
        self.note_frames();
        EventOutcome {
            default_prevented: false,
            console: self.console.take(),
            errors,
        }
    }

    /// E143-M9: the page's document, as one that asks for a navigation.
    pub fn asker(&self) -> Option<Asker> {
        if let Some(ctx) = &self.ctx {
            return frames::asker(ctx.realm());
        }
        let origin = self.late.as_ref()?.origin.clone();
        Some(Asker { origin, csp: self.shared.borrow().csp().cloned() })
    }

    /// E143-M6: the user followed a `javascript:` URL: run it in the page.
    /// E143-M9: if the document that has the link, `asker`, may.
    // shortcut: a string it gives does not replace the document; add it when a
    // page is made that way.
    pub fn run_url(&mut self, url: &Url, asker: Option<&Asker>) -> EventOutcome {
        self.ensure_context();
        let Some(ctx) = self.ctx.as_mut() else {
            return EventOutcome::default();
        };
        if !frames::may_run(ctx.realm(), asker) {
            return EventOutcome::default();
        }
        let mut errors = Vec::new();
        if let Err(e) = dom::script::eval_as(ctx, None, &frames::url_code(url)) {
            thrown(ctx, &e, &mut errors);
        }
        run_microtasks(ctx, &mut errors);
        dom::timer::reset_budget(ctx);
        frames::reset_budget(ctx);
        drain_timers(ctx, &mut errors);
        self.note_frames();
        EventOutcome { default_prevented: false, console: self.console.take(), errors }
    }

    /// Let `ms` milliseconds of virtual time pass on a real-time session
    /// ([`Self::start_realtime`]): run every timer / interval tick that falls due
    /// within it, in due-time order (microtasks after each callback, as at load),
    /// then leave the clock at now+ms. Animation-frame callbacks pending when the
    /// call begins run once, at the end of the window (one call = one frame).
    /// Bounded per call by the timer callback budget. A no-op on a session that
    /// is not real-time or has no context. `default_prevented` is always false.
    pub fn advance(&mut self, ms: f64) -> EventOutcome {
        let Some(ctx) = self.ctx.as_mut() else {
            return EventOutcome::default();
        };
        if !dom::timer::begin_advance(ctx, ms) {
            return EventOutcome::default();
        }
        let mut errors = Vec::new();
        frames::reset_budget(ctx); // E99-M3
        dom::view::reset_budget(ctx); // E105-M3b
        dom::animation::reset_budget(ctx); // E139-M1
        drain_timers(ctx, &mut errors);
        converse(ctx, &mut errors); // E102-M1
        deliver_observers(ctx, &mut errors); // E105-M3b
        dom::timer::end_advance(ctx);
        self.note_frames();
        EventOutcome {
            default_prevented: false,
            console: self.console.take(),
            errors,
        }
    }

    /// E105-M4: the Ctrl, Shift and Alt keys are held, or not, from now on.
    pub fn set_modifiers(&mut self, held: [bool; 3]) {
        self.modifiers = held;
    }

    /// E157-M7: the events from now on are of a move from or to `other`.
    pub fn set_related(&mut self, other: Option<NodeId>) {
        self.related = other;
    }

    /// E105-M3c: measure text with `m` from now on (the page's fonts changed).
    pub fn set_text_measurer(&mut self, m: std::rc::Rc<dyn starfish_layout::TextMeasurer>) {
        let Some(ctx) = &self.ctx else { return };
        let host = ctx.realm().host_defined();
        let Some(state) = host.get::<dom::DomState>() else { return };
        if !std::rc::Rc::ptr_eq(&state.measurer.borrow(), &m) {
            state.measurer.replace(m);
            state.shown.replace(None); // E108-M4: `ch` is another length
        }
    }

    /// E105-M3b: the window shows the page in this viewport, scrolled by
    /// `scroll`; the page is `page_height` high (`None`: not painted yet).
    /// Fires `resize`, `scroll` and `matchMedia` changes; what follows from
    /// them (timers, observers) runs in the next [`Self::advance`].
    pub fn set_view(
        &mut self,
        viewport: Viewport,
        scroll: (f32, f32),
        page_height: Option<f32>,
    ) -> EventOutcome {
        let Some(ctx) = self.ctx.as_mut() else {
            if let Some(late) = &mut self.late {
                late.viewport = viewport;
            }
            return EventOutcome::default();
        };
        let mut errors = Vec::new();
        dom::view::set(ctx, viewport, scroll, page_height);
        run_microtasks(ctx, &mut errors);
        EventOutcome { default_prevented: false, console: self.console.take(), errors }
    }

    /// E185: the visual viewport shows the window `scale` times as large, from `at` on.
    pub fn set_zoom(&mut self, scale: f32, at: (f32, f32)) -> EventOutcome {
        let Some(ctx) = self.ctx.as_mut() else { return EventOutcome::default() };
        let mut errors = Vec::new();
        dom::view::set_zoom(ctx, [scale, at.0, at.1]);
        run_microtasks(ctx, &mut errors);
        EventOutcome { default_prevented: false, console: self.console.take(), errors }
    }

    /// E233-M3: the page is left for another: `beforeunload`, `pagehide` and `unload` come, in
    /// its frames too.
    // shortcut: the shells do not ask the user, and go; ask when one can show a dialog.
    pub fn leave(&mut self) -> EventOutcome {
        let Some(ctx) = self.ctx.as_mut() else { return EventOutcome::default() };
        let mut errors = Vec::new();
        if !frames::take_asked(ctx) {
            frames::before_unload(ctx);
        }
        frames::unload(ctx, &mut errors);
        EventOutcome { default_prevented: false, console: self.console.take(), errors }
    }

    /// The user traversed session history to a same-document entry: set the
    /// current URL to `url`, `history.state` to the state stored under `id`
    /// (`None` → null), then fire `popstate` (with `event.state`) and, when
    /// the fragment differs from the previous URL's, `hashchange` (with
    /// `oldURL` / `newURL`) at the window.
    /// E153-M4: `new`: it made the entry, by a link to a fragment.
    pub fn traverse(&mut self, url: &Url, id: Option<u32>, new: bool) -> EventOutcome {
        let Some(ctx) = self.ctx.as_mut() else {
            return EventOutcome::default();
        };
        let mut errors: Vec<ScriptError> = dom::navigation::traverse(ctx, url, id, new)
            .into_iter()
            .map(|message| ScriptError { message, src: None })
            .collect();
        run_microtasks(ctx, &mut errors);
        dom::timer::reset_budget(ctx);
        frames::reset_budget(ctx); // E99-M3
        drain_timers(ctx, &mut errors);
        self.note_frames();
        EventOutcome {
            default_prevented: false,
            console: self.console.take(),
            errors,
        }
    }

    /// E100-M1: the page's script animation effects (`element.animate()`)
    /// sampled at `at_seconds` of the render clock, for
    /// `starfish_style::apply_overrides`. E100-M4: the render clock is the
    /// document timeline (the virtual script clock) in seconds.
    pub fn animation_overrides(&self, at_seconds: f32) -> starfish_style::AnimationOverrides {
        match &self.ctx {
            Some(ctx) => dom::animation::overrides(ctx, at_seconds),
            None => starfish_style::AnimationOverrides::default(),
        }
    }

    /// E139-M24: how many changes there were to them.
    pub fn animation_changes(&self) -> u64 {
        self.ctx.as_ref().map_or(0, dom::animation::changes)
    }

    /// E139-M24: the elements for which they differ at two times, with nothing
    /// changed between these, and whether in `display`.
    pub fn animations_moving(&self, from: f32, to: f32) -> Vec<(starfish_dom::NodeId, bool)> {
        let ctx = self.ctx.as_ref();
        ctx.map_or(Vec::new(), |ctx| dom::animation::moving(ctx, from, to))
    }

    /// E139-M2: a style change event: the host changed what the styles
    /// depend on (the interaction state) without running a script.
    pub fn style_change(&mut self) {
        if let Some(ctx) = self.ctx.as_mut() {
            dom::animation::frame(ctx);
        }
    }

    /// E139-M1: the CSS animations and transitions are among
    /// [`Self::animation_overrides`]: this page has a script context.
    pub fn has_animations(&self) -> bool {
        self.ctx.is_some()
    }

    /// E99-M1: the child frames this context holds, each with a copy of its
    /// document as it is now. E99-M3: one per `<iframe>` in the document
    /// (an empty document until its load ran). Empty for a page without a
    /// script context (no script, no `on*` handler): the render loads those
    /// frames itself, each in a context of its own.
    // shortcut: a script-free page's frames cannot reach their parent
    // (`parent === window` in them) — nothing in the parent could answer;
    // build a context for a script-free page with frames when one needs it.
    pub fn frames(&self) -> Vec<FrameSnapshot> {
        match &self.ctx {
            Some(ctx) => {
                // E99-M5: the embedder has now seen what it wrote to the
                // frames' documents itself (`FrameSnapshot::live`).
                self.frame_stamp.set(frames::stamp(ctx));
                frames::snapshots(ctx)
            }
            None => Vec::new(),
        }
    }

    /// E108-M3: `frames`, unless they are as they were when this returned
    /// `seen` (0: never); the number to pass next time with them.
    pub fn frames_since(&self, seen: u64) -> Option<(u64, Vec<FrameSnapshot>)> {
        let stamp = self.ctx.as_ref().map_or(0, frames::state);
        self.frame_stamp.set(self.ctx.as_ref().map_or(0, frames::stamp));
        (stamp != seen).then(|| (stamp, self.frames()))
    }

    /// E99-M3: a change in a frame's document is a change of the page. The
    /// embedder compares the main document's `mutation_version` around a
    /// call to decide whether to re-sync (`starfish_paint::Page::dispatch`
    /// / `advance`), so bump it when only a frame changed.
    fn note_frames(&self) {
        let Some(ctx) = &self.ctx else {
            return;
        };
        let stamp = frames::stamp(ctx);
        if self.frame_stamp.replace(stamp) != stamp {
            let mut doc = self.shared.borrow_mut();
            let same = doc.interaction();
            doc.set_interaction(same); // bumps `mutation_version`, nothing else
        }
    }

    /// E226-M3: the user is done scrolling `id` (`None`: the window) in the frame at `path`;
    /// `onward`: by keys.
    pub fn scroll_ended(&mut self, path: &[NodeId], id: Option<NodeId>, onward: bool) -> EventOutcome {
        let (mut out, mut errors) = (EventOutcome::default(), Vec::new());
        self.in_frame(path, &mut out, |ctx| {
            dom::view::scroll_ended(ctx, id, onward);
            run_microtasks(ctx, &mut errors);
        });
        out.errors = errors;
        out
    }

    /// E226-M3: a finger scrolls the window, until `scroll_ended`.
    pub fn hold_page(&mut self) -> EventOutcome {
        let Some(ctx) = self.ctx.as_mut() else { return EventOutcome::default() };
        dom::view::hold_page(ctx);
        EventOutcome { default_prevented: false, console: self.console.take(), errors: Vec::new() }
    }

    /// E225-M2: how far the window is scrolled for the scripts.
    pub fn window_scroll(&self) -> Option<(f32, f32)> {
        let host = self.ctx.as_ref()?.realm().host_defined();
        host.get::<dom::DomState>().map(|s| s.view.scroll.get())
    }

    /// Drain what scripts asked the embedder to do since the last call, in
    /// request order (E81).
    pub fn take_requests(&mut self) -> Vec<HostRequest> {
        let Some(ctx) = self.ctx.as_ref() else {
            return Vec::new();
        };
        match ctx.realm().host_defined().get::<dom::DomState>() {
            Some(state) => state.requests.take(),
            None => Vec::new(),
        }
    }

    /// Tear down: clear the loader pointer, drop the context, return the final
    /// Document.
    pub fn finish(self) -> Document {
        let ScriptSession { ctx, shared, inspector, .. } = self;
        drop(inspector); // E105-M2: values of `ctx`
        // 5. Reclaim the Document. Drop the context first so most/all GC objects
        //    holding a clone of `shared` (the DOM host objects + wrapper cache) are
        //    released. The fast path (sole owner) moves the arena out; if Boa's GC
        //    left a live clone (deferred sweep / cycle), the robust path deep-copies
        //    the post-script arena out. Either way `*doc` ends with every mutation,
        //    and we NEVER panic.
        // E8-M2: null the raw `&dyn ResourceLoader` pointer in `DomState` BEFORE
        // dropping the context, so no later code (and no later `run_scripts` call)
        // can ever observe a stale pointer. The `loader` borrow is still alive here;
        // after this line it is unreachable from any host state. (drop(ctx) then
        // tears down the realm + DomState entirely, making this doubly safe.)
        if let Some(mut ctx) = ctx {
            frames::clear_loaders(&mut ctx); // E99-M3
            dom::clear_loader(&mut ctx);
        }
        match Rc::try_unwrap(shared) {
            Ok(cell) => cell.into_inner(),
            Err(rc) => rc.borrow().clone(),
        }
    }
}

/// Does the doc have any element bearing an `on*` attribute the load sequence
/// fires (currently only `onload`)? Cheap DFS — keeps the script-free,
/// handler-free page at zero overhead while honoring `<body onload>`. With
/// `any`, every `on*` attribute counts (a session may fire any event later).
fn has_inline_handler(doc: &Document, any: bool) -> bool {
    use starfish_dom::{Element, NodeKind};
    let mut stack = vec![doc.root()];
    while let Some(id) = stack.pop() {
        if let NodeKind::Element(Element { attrs, .. }) = doc.kind(id) {
            if attrs
                .iter()
                .any(|a| a.name == "onload" || (any && a.name.starts_with("on")))
            {
                return true;
            }
        }
        for c in doc.children(id) {
            stack.push(c);
        }
    }
    false
}

/// E145-M3: who the document at `url` is for the network.
fn client_of(doc: &Document, url: &Url) -> starfish_net::fetch::Client {
    let own = doc.own_url().and_then(|u| Url::parse(u).ok());
    let csp = starfish_net::csp::Csp::of(doc.csp());
    starfish_net::fetch::Client::of(own.as_ref().unwrap_or(url), &csp, doc.in_secure())
}

/// E150-M8: the microtasks, and `report` for each that throws: the others run all the
/// same.
// shortcut: 10,000 errors at a time, the jobs behind those wait for the next time; end
// the script when a page is found that throws without end.
pub(crate) fn run_jobs(
    ctx: &mut Context,
    mut report: impl FnMut(&mut Context, &boa_engine::JsError),
) {
    if DRAINING.replace(true) {
        return; // HTML "performing a microtask checkpoint"
    }
    for _ in 0..10_000 {
        match ctx.run_jobs() {
            Ok(()) => break,
            Err(e) => {
                // E145-M10: it is an error of the window that made the job.
                let whose = dom::message::threw().map(JsValue::from);
                let whose = whose.and_then(|w| frames::realm_of(ctx, Some(&w)));
                let old = whose.map(|realm| frames::enter(ctx, realm));
                report(ctx, &e);
                if let Some(old) = old {
                    frames::leave(ctx, old);
                }
            }
        }
    }
    DRAINING.set(false);
}

thread_local! {
    static DRAINING: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// E145-M10: the microtasks after a callback, if no script waits for it (HTML "clean up
/// after running script").
pub(crate) fn after_callback(ctx: &mut Context) {
    if ctx.stack_trace().next().is_none() {
        run_jobs(ctx, dom::script::record_throw);
    }
}

/// What scripts and listeners threw at events of scripts and of the load, or gave to
/// `reportError`, since the last call.
fn take_thrown(ctx: &Context, errors: &mut Vec<ScriptError>) {
    if let Some(state) = ctx.realm().host_defined().get::<dom::DomState>() {
        // E150-M6: those of listeners are kept apart for `dispatch_from_host`.
        let all = state.scripts.errors.take().into_iter().chain(state.event_errors.take());
        errors.extend(all.map(|message| ScriptError { message, src: None }));
    }
}

/// E108-M2: an exception nothing caught is an error unless the page handles it.
fn thrown(ctx: &mut Context, e: &boa_engine::JsError, errors: &mut Vec<ScriptError>) {
    take_thrown(ctx, errors); // E150-M8: what came before it
    let left = dom::report::exception(ctx, e);
    errors.extend(left.map(|message| ScriptError { message, src: None }));
}

/// Drain Boa's promise-reaction microtask queue; a throwing job is captured.
/// E95-M6: also collects what scripts inserted by scripts threw (or failed to
/// load) since the last call.
fn run_microtasks(ctx: &mut Context, errors: &mut Vec<ScriptError>) {
    // E108-M2: listeners for what was not caught make more of them.
    for _ in 0..10 {
        run_jobs(ctx, |ctx, e| thrown(ctx, e, errors));
        let mut told = false;
        in_realms(ctx, |ctx| {
            let left = dom::report::rejections(ctx);
            told |= left.is_some();
            let left = left.into_iter().flatten();
            errors.extend(left.map(|message| ScriptError { message, src: None }));
        });
        if !told {
            break;
        }
    }
    // E106-M2: what waits for the microtasks, and the microtasks it queues.
    for _ in 0..10 {
        let mut any = false;
        in_realms(ctx, |ctx| {
            let realm = ctx.realm().clone();
            let take = |s: &dom::DomState| std::mem::take(&mut *s.after_microtasks.borrow_mut());
            let due = realm.host_defined().get::<dom::DomState>().map(take);
            for f in due.unwrap_or_default() {
                any = true;
                if let Err(e) = f.call(&JsValue::undefined(), &[], ctx) {
                    thrown(ctx, &e, errors);
                }
            }
        });
        if !any {
            break;
        }
        run_jobs(ctx, |ctx, e| thrown(ctx, e, errors));
    }
    take_thrown(ctx, errors);
    // E99-M3: and what scripts in the page's frames threw.
    let thrown = frames::take_errors(ctx).into_iter();
    errors.extend(thrown.map(|message| ScriptError { message, src: None }));
}

/// `f` in the current realm and in those of the frames in it, each as its window.
fn in_realms(ctx: &mut Context, mut f: impl FnMut(&mut Context)) {
    f(ctx);
    frames::in_frames(ctx, f);
}

/// E99-M3: run a document's collected scripts in order in the current
/// realm (the page's, or a frame's); returns how many ran. A throw is
/// captured, not propagated; the next script still runs.
fn run_collected(
    ctx: &mut Context,
    scripts: Vec<collect::ScriptSource>,
    errors: &mut Vec<ScriptError>,
) -> usize {
    let mut executed = 0;
    dom::write::set_loading(ctx, true); // E105-M3b
    dom::script::scan(ctx); // E143-M5
    let mut scripts = scripts.into_iter().peekable();
    let mut ended = false;
    while let Some(src) = scripts.next() {
        if ended {
            dom::script::run_written(ctx, Some(src.id)); // E147-M7
        }
        // E147-M3: what is not a classic script. The graphs the parser would start to
        // load one after another are loaded together.
        use collect::What;
        match src.what {
            What::Classic => {}
            What::Load | What::Preload => {
                dom::write::stop_at(ctx, src.id);
                let (mut links, mut modules) = (Vec::new(), Vec::new());
                let mut next = Some(src);
                while let Some(src) = next {
                    let list = if src.what == What::Load { &mut modules } else { &mut links };
                    list.push(src.id);
                    next = scripts.next_if(|s| matches!(s.what, What::Load | What::Preload));
                }
                dom::module::start(ctx, &links, &modules, true);
                continue;
            }
            What::Parsed => {
                dom::write::parse_rest(ctx);
                continue;
            }
            What::ImportMap => {
                dom::write::stop_at(ctx, src.id);
                dom::module::import_map(ctx, src.id);
                continue;
            }
            What::Async => {
                dom::script::queue_parsed(ctx, src.id);
                continue;
            }
            What::Module => {
                dom::module::run(ctx, src.id);
                executed += 1;
                run_jobs(ctx, |ctx, e| thrown(ctx, e, errors));
                continue;
            }
            What::End => {
                dom::write::parse_rest(ctx);
                ended = true;
                dom::write::become_ready(ctx, "interactive");
                continue;
            }
        }
        // E210-M1: one the parser meets in what was taken out of the document does not run.
        if dom::write::stop_at(ctx, src.id) {
            run_jobs(ctx, |ctx, e| thrown(ctx, e, errors));
            if !dom::script::in_document(ctx, src.id) {
                continue;
            }
        }
        dom::script::came_from(ctx, src.id, src.from); // E145-M4
        dom::script::based_at(ctx, src.id, src.base);
        // E95-M6: `document.currentScript` is the element while it runs.
        let ran = src.code.as_ref().map(|code| dom::script::eval_as(ctx, Some(src.id), code));
        match ran {
            Some(Ok(_)) => executed += 1,
            Some(Err(e)) => thrown(ctx, &e, errors),
            None => {}
        }
        // E143-M5: a microtask checkpoint after each script and its event; what
        // stays rejected is told of after the last one.
        dom::script::checkpoint(ctx, src.id, |ctx, e| thrown(ctx, e, errors));
        if src.external {
            let ended = if src.code.is_some() { "load" } else { "error" };
            dom::write::tell(ctx, src.id, ended);
        }
        run_jobs(ctx, |ctx, e| thrown(ctx, e, errors));
        // E105-M3b: the parser waits for scripts `document.write()` made.
        if dom::write::wrote(ctx) {
            dom::script::run_pending(ctx, true);
        }
    }
    dom::write::parse_rest(ctx);
    dom::script::run_written(ctx, None); // E147-M7
    dom::write::set_loading(ctx, false);
    executed
}

/// The run-to-quiescence sequence (design §4.4): microtasks → DOMContentLoaded
/// (document) → microtasks → load (window) → microtasks → bounded timer drain
/// (microtasks after each callback). Never panics; never hangs.
fn run_to_quiescence(
    ctx: &mut Context,
    shared: &Rc<RefCell<Document>>,
    errors: &mut Vec<ScriptError>,
) {
    load_events(ctx, shared, errors);
    settle_frames(ctx, errors);
    // E129-M1: the WPT harness's `TestRendered` (wptrunner `test-wait.js`), at
    // the root of a page still waiting once it has settled; then what its
    // handlers queue runs too.
    if TEST_RENDERED.get() {
        let waiting = waiting_root(&shared.borrow());
        if let Some(root) = waiting {
            let init = EventInit::default();
            let (_, thrown) = dom::event::dispatch_from_host(root, "TestRendered", init, ctx);
            errors.extend(thrown.into_iter().map(|message| ScriptError { message, src: None }));
            run_microtasks(ctx, errors);
            dom::timer::reset_budget(ctx);
            frames::reset_budget(ctx);
            settle_frames(ctx, errors);
        }
    }
}

/// The root element of a page that waits with the picture of it.
fn waiting_root(doc: &Document) -> Option<NodeId> {
    let root = doc.children(doc.root()).into_iter().find(|&n| doc.tag_name(n).is_some());
    root.filter(|&r| {
        doc.get_attribute(r, "class").is_some_and(|c| {
            c.split_ascii_whitespace().any(|k| k == "reftest-wait" || k == "test-wait")
        })
    })
}

thread_local! {
    static TEST_RENDERED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static WAITED: std::cell::Cell<(bool, bool)> = const { std::cell::Cell::new((false, false)) };
}

/// E234-M5: whether the page waited with its picture, and does not any more.
pub(crate) fn pictured() -> bool {
    WAITED.get() == (true, true)
}

/// E129-M1: pages loaded from now on (per thread) get the WPT harness's
/// `TestRendered` event when they settle with `reftest-wait` / `test-wait`.
pub fn set_test_rendered(on: bool) {
    TEST_RENDERED.set(on);
    WAITED.set((false, false));
}

/// The timer drain and observer rounds of [`run_to_quiescence`].
fn settle_frames(ctx: &mut Context, errors: &mut Vec<ScriptError>) {
    let start = std::time::Instant::now();
    // (e) E43: the observers, after layout has settled; E105-M3b: and again
    //     while their callbacks change what they look at.
    for _ in 0..10 {
        // (d) bounded timer drain in virtual-time order; microtasks after each.
        //     E102-M1: with tasks from external sources (sockets, workers);
        //     while one is live, timers run by real time instead.
        if dom::timer::load_clock(ctx).is_some() {
            settle(ctx, errors, start, false);
        } else {
            drain_timers(ctx, errors);
            run_external(ctx, errors);
        }
        if !deliver_observers(ctx, errors) {
            break;
        }
    }
}

/// Steps (a)–(c) of [`run_to_quiescence`] for the current realm's document
/// (E99-M3: the page's, or a frame's): microtasks, `DOMContentLoaded`, the
/// document's frames, `load`.
fn load_events(
    ctx: &mut Context,
    shared: &Rc<RefCell<Document>>,
    errors: &mut Vec<ScriptError>,
) {
    before_load(ctx, shared, errors);
    if frames::loading(ctx.realm()) {
        settle(ctx, errors, std::time::Instant::now(), true);
    }
    after_load(ctx, errors);
}

/// What comes before the `load` event. What that waits for may be on its way still
/// (E162-M3: `frames::loading`).
fn before_load(
    ctx: &mut Context,
    shared: &Rc<RefCell<Document>>,
    errors: &mut Vec<ScriptError>,
) {
    use dom::event;

    // (a) microtasks from the initial scripts; E95-M6: then the external
    //     scripts they inserted (async scripts delay `load`).
    run_microtasks(ctx, errors);
    dom::script::run_pending(ctx, false);
    run_microtasks(ctx, errors);

    // E232-M1: `:target` is there for scripts from here on.
    if let Some(name) = dom::navigation::current_url(ctx).fragment() {
        dom::navigation::target_of(&mut shared.borrow_mut(), name);
    }

    dom::write::become_ready(ctx, "interactive"); // E105-M3b

    // (b) DOMContentLoaded on document (the arena root, index 0).
    let root = shared.borrow().root();
    if let Ok(doc_val) = dom::wrap_node(root, ctx).map(JsValue::from) {
        // E107-M4: dispatched like any event (it bubbles to `window`).
        let ev = event::build_event("DOMContentLoaded", true, ctx);
        let h = dom::NodeHandle {
            shared: shared.clone(),
            id: root,
        };
        event::dispatch(&doc_val, root.index(), Some(h), &ev, ctx);
    }
    run_microtasks(ctx, errors);
    dom::script::run_pending(ctx, false); // E95-M6
    run_microtasks(ctx, errors);

    // E99-M3: the `load` event waits for the document's frames; E108-M1: and
    // its images and style sheets, whose handlers may insert scripts.
    frames::run_loads(ctx, errors);
    dom::resource::scan(ctx);
    dom::resource::run_pending(ctx);
    dom::script::run_pending(ctx, false);
    run_microtasks(ctx, errors);
}

/// The `load` event.
fn after_load(ctx: &mut Context, errors: &mut Vec<ScriptError>) {
    use dom::event;

    dom::write::become_ready(ctx, "complete"); // E105-M3b

    // E139-M14: by now a page was shown: what a `load` handler changes may start
    // a transition, what the scripts before it did not.
    dom::animation::frame(ctx);
    dom::navigation::place_loaded(ctx); // E233-M2
    run_microtasks(ctx, errors);

    // (c) load on window. `<body onload>` maps here (HTML spec).
    event::fire_at_window("load", &[], ctx);
    run_microtasks(ctx, errors);
    frames::set_showing(ctx); // E233-M3
    event::fire_at_window("pageshow", &[("persisted", false.into())], ctx);
    run_microtasks(ctx, errors);
    frames::set_done(ctx); // E233-M1
}

/// E105-M3b: the end of a frame, in every realm: the `ResizeObserver`s and
/// `IntersectionObserver`s, if what they look at changed. Returns whether
/// callbacks may have run.
fn deliver_observers(ctx: &mut Context, errors: &mut Vec<ScriptError>) -> bool {
    frames::resize_all(ctx); // E108-M4
    let mut ran = false;
    in_realms(ctx, |ctx| {
        remember_anchors(ctx);
        if dom::view::update(ctx, false) {
            ran = true;
            run_microtasks(ctx, errors);
        }
    });
    ran
}

/// E227-M5: see [`dom::DomState::remember_anchors`].
fn remember_anchors(ctx: &mut Context) {
    if let Some(state) = ctx.realm().host_defined().get::<dom::DomState>() {
        state.remember_anchors();
    }
}

/// One timer or animation-frame callback and its microtasks; after a frame,
/// the observers (E105-M3b).
fn run_step(ctx: &mut Context, step: &dom::timer::TimerStep, errors: &mut Vec<ScriptError>) {
    // E144-M10: a frame's timer is a task of its window (`message.rs`: who sends).
    // One of a frame that is gone does not run.
    let frame = step.realm != *ctx.realm();
    if frame && !frames::attached(&step.realm) {
        return;
    }
    if step.is_raf && frames::any_in(ctx) && dom::view::may_fit_frames(ctx, frames::stamp(ctx)) {
        frames::resize_all(ctx); // E207-M4
    }
    let old = frame.then(|| frames::enter(ctx, step.realm.clone()));
    let call = |ctx: &mut Context| step.callback.call(&JsValue::undefined(), &step.args, ctx);
    if let Err(e) = frames::run_as(step.by.as_ref(), ctx, call) {
        thrown(ctx, &e, errors);
    }
    run_microtasks(ctx, errors);
    if let Some(old) = old {
        frames::leave(ctx, old);
    }
    if step.is_raf && dom::view::update(ctx, true) {
        run_microtasks(ctx, errors);
    }
}

/// Bounded timer drain in virtual-time order; microtasks after each callback.
/// E99-M3: around each task, the frame loads queued so far (each a task)
/// and the tasks in the frames' own queues.
fn drain_timers(ctx: &mut Context, errors: &mut Vec<ScriptError>) {
    frames::run_tasks(ctx, errors);
    loop {
        animation_frame(ctx, errors);
        let Some(step) = dom::timer::next_due_timer(ctx) else { return };
        run_step(ctx, &step, errors);
        frames::run_tasks(ctx, errors);
    }
}

/// E139-M1: before the clock moves on, the page is shown: a style change
/// event for the CSS animations and transitions of every realm.
fn animation_frame(ctx: &mut Context, errors: &mut Vec<ScriptError>) {
    if dom::timer::quiet(ctx) {
        if TEST_RENDERED.get() {
            dom::animation::note_wait(ctx, |doc| {
                let (waits, waited) = (waiting_root(doc).is_some(), WAITED.get().0);
                WAITED.set((waits || waited, waited && !waits));
                waits
            });
        }
        in_realms(ctx, |ctx| {
            dom::animation::frame(ctx);
            dom::view_transition::frame(ctx); // E234-M5
            dom::view::snap_again(ctx);
            remember_anchors(ctx);
            run_microtasks(ctx, errors);
        });
    }
}

/// E102-M1: run the tasks external sources deliver ([`tasks`]) until none
/// is ready, without waiting; microtasks after each task, then the timers
/// that became due. Real time: once per [`ScriptSession::advance`].
/// Returns (whether a task ran, whether a source is still live).
fn run_external(ctx: &mut Context, errors: &mut Vec<ScriptError>) -> (bool, bool) {
    let mut ran = false;
    // (Two ports of this thread can keep each other busy for ever.)
    for _ in 0..1000 {
        ran |= frames::run_tasks(ctx, errors); // E99-M3
        let (ready, live) = frames::poll_tasks(ctx); // E99-M3: every realm's
        if ready.is_empty() {
            return (ran, live);
        }
        for task in ready {
            task(ctx);
            run_microtasks(ctx, errors);
        }
        drain_timers(ctx, errors);
        ran = true;
    }
    (ran, true)
}

/// E161-M4: as [`run_external`], and what the others answer at once: a page that calls
/// its worker again and again does not wait for a frame each time.
fn converse(ctx: &mut Context, errors: &mut Vec<ScriptError>) {
    use std::time::{Duration, Instant};
    const WHOLE: Duration = Duration::from_millis(8); // of a frame
    const ANSWER: Duration = Duration::from_millis(1);
    let start = Instant::now();
    let mut last = start;
    let mut talks = false;
    loop {
        let (ran, live) = run_external(ctx, errors);
        talks |= ran;
        if ran {
            last = Instant::now();
        }
        if !live || !talks || start.elapsed() >= WHOLE || last.elapsed() >= ANSWER {
            return;
        }
        std::thread::sleep(Duration::from_micros(50));
    }
}

/// E102-M1: the load-time drain with external sources. Without a live
/// source, timers run in virtual-time order (as `drain_timers`). While one
/// is live, timers run when they are due by real time, so a test's give-up
/// timer doesn't beat the socket; that waiting ends when no source is live,
/// no task came for [`tasks::IDLE_MS`], or after [`tasks::TOTAL_MS`] —
/// then the rest drains in virtual time.
/// (E162-M3: `start`: when the waiting began. With `loading`, only until nothing is left
/// that the `load` event waits for, or that takes too long. The time in which frames load
/// or timers run in virtual time is no waiting; both have limits of their own.)
fn settle(
    ctx: &mut Context,
    errors: &mut Vec<ScriptError>,
    mut start: std::time::Instant,
    loading: bool,
) {
    use std::time::{Duration, Instant};
    let mut last = Instant::now();
    let (idle_ms, total_ms) = match loading {
        true => (tasks::LOAD_IDLE_MS, tasks::LOAD_TOTAL_MS),
        false => (tasks::IDLE_MS, tasks::TOTAL_MS),
    };
    // (A page in a window has a clock that goes on by itself.)
    let virtual_time = dom::timer::load_clock(ctx).is_some();
    // `Some((when, clock))`: the last look, and the virtual clock then. E162-M3: it goes
    // on by one frame at most, as a browser drops the frames it has no time for: catching
    // up with frames that take longer than they last would never end.
    let mut paced: Option<(Instant, Duration)> = None;
    let mut gave_up = false;
    loop {
        // Paced before the sources run: a task already waiting must not let
        // its timer drain run the later timers in virtual time.
        if !gave_up && virtual_time {
            let now = Instant::now();
            let clock = || Duration::from_millis(dom::timer::load_clock(ctx).unwrap_or(0));
            let (when, clock) = paced.unwrap_or_else(|| (now, clock()));
            let clock = clock + (now - when).min(Duration::from_millis(dom::timer::RAF_FRAME_MS));
            paced = Some((now, clock));
            dom::timer::pace(ctx, Some(clock.as_millis() as u64));
        }
        let (at, loads) = (Instant::now(), frames::loads(ctx));
        let (ran, live) = run_external(ctx, errors);
        if ran {
            last = Instant::now();
        }
        if frames::loads(ctx) != loads {
            start += at.elapsed();
        }
        let idle = last.elapsed() >= Duration::from_millis(idle_ms);
        let over = start.elapsed() >= Duration::from_millis(total_ms);
        gave_up |= idle || over;
        if live && !gave_up && (!loading || frames::loading(ctx.realm())) {
            drain_timers(ctx, errors);
            std::thread::sleep(Duration::from_millis(2));
            continue;
        }
        if paced.take().is_some() {
            dom::timer::pace(ctx, None);
        }
        if loading {
            return;
        }
        // One virtual-time timer, then look at the sources again.
        let at = Instant::now();
        animation_frame(ctx, errors);
        let Some(step) = dom::timer::next_due_timer(ctx) else {
            return;
        };
        run_step(ctx, &step, errors);
        frames::run_tasks(ctx, errors); // E99-M3
        last = Instant::now();
        start += at.elapsed();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use starfish_net::{file_url_from_path, LocalLoader, RouterLoader};
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicU32, Ordering};

    fn run(html: &str) -> (Document, ScriptOutcome) {
        let mut doc = starfish_html::parse(html);
        let base = Url::parse("file:///x/index.html").unwrap();
        let outcome = run_scripts(&mut doc, &base, &LocalLoader, Rc::new(Vec::new()), 800.0);
        (doc, outcome)
    }

    /// Run with a caller-chosen loader + base (E8-M2 fetch/XHR determinism). A
    /// `RouterLoader` handles `data:`/`file://` so `fetch("data:...")` resolves.
    fn run_with_loader(
        html: &str,
        base: &Url,
        loader: &dyn ResourceLoader,
    ) -> (Document, ScriptOutcome) {
        let mut doc = starfish_html::parse(html);
        let outcome = run_scripts(&mut doc, base, loader, Rc::new(Vec::new()), 800.0);
        (doc, outcome)
    }

    /// Run a fetch/XHR page through a `RouterLoader` (data:/file:/http) and
    /// return the console lines, asserting no script errors.
    fn net_lines(html: &str) -> Vec<String> {
        let base = Url::parse("file:///x/index.html").unwrap();
        let (_doc, out) = run_with_loader(html, &base, &RouterLoader::new());
        assert!(out.errors.is_empty(), "script errors: {:?}", out.errors);
        out.console.iter().map(|m| m.text.clone()).collect()
    }

    /// Like `run`, but with author CSS available to `getComputedStyle`.
    fn run_with_css(html: &str, css: &str) -> (Document, ScriptOutcome) {
        let mut doc = starfish_html::parse(html);
        let base = Url::parse("file:///x/index.html").unwrap();
        let sheets = Rc::new(vec![starfish_css::parse_stylesheet(css)]);
        let outcome = run_scripts(&mut doc, &base, &LocalLoader, sheets, 800.0);
        (doc, outcome)
    }

    fn temp_dir() -> PathBuf {
        static N: AtomicU32 = AtomicU32::new(0);
        let n = N.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("starfish-e4m1-{}-{n}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn base_in(dir: &Path) -> Url {
        file_url_from_path(&dir.join("index.html")).unwrap()
    }

    #[test]
    fn inline_console_log_captured() {
        let (_doc, out) = run("<script>console.log('hi')</script>");
        assert_eq!(
            out.console,
            vec![ConsoleMessage {
                level: ConsoleLevel::Log,
                text: "hi".into()
            }]
        );
        assert_eq!(out.executed, 1);
        assert!(out.errors.is_empty());
    }

    #[test]
    fn console_levels_mapped() {
        let (_doc, out) =
            run("<script>console.warn('w'); console.error('e'); console.info('i')</script>");
        let levels: Vec<_> = out.console.iter().map(|m| m.level).collect();
        assert_eq!(
            levels,
            vec![ConsoleLevel::Warn, ConsoleLevel::Error, ConsoleLevel::Info]
        );
        let texts: Vec<_> = out.console.iter().map(|m| m.text.as_str()).collect();
        assert_eq!(texts, vec!["w", "e", "i"]);
    }

    #[test]
    fn multi_arg_stringify_space_joined() {
        let (_doc, out) = run("<script>console.log('x', 1, true)</script>");
        assert_eq!(out.console[0].text, "x 1 true");
    }

    #[test]
    fn two_scripts_share_global_state() {
        // First declares `var a` + a window global; second reads both.
        let (_doc, out) =
            run("<script>var a = 41; window.b = 1;</script><script>console.log(a + b)</script>");
        assert_eq!(out.console.len(), 1);
        assert_eq!(out.console[0].text, "42");
        assert_eq!(out.executed, 2);
    }

    #[test]
    fn external_script_runs() {
        let dir = temp_dir();
        std::fs::write(dir.join("app.js"), "console.log('ext')").unwrap();
        let mut doc = starfish_html::parse("<script src='app.js'></script>");
        let out = run_scripts(
            &mut doc,
            &base_in(&dir),
            &LocalLoader,
            Rc::new(Vec::new()),
            800.0,
        );
        assert_eq!(out.console[0].text, "ext");
        assert_eq!(out.executed, 1);
        assert!(out.errors.is_empty());
    }

    #[test]
    fn failed_external_load_is_non_fatal() {
        let dir = temp_dir();
        let mut doc = starfish_html::parse(
            "<script src='missing.js'></script><script>console.log('after')</script>",
        );
        let out = run_scripts(
            &mut doc,
            &base_in(&dir),
            &LocalLoader,
            Rc::new(Vec::new()),
            800.0,
        );
        // Missing one skipped (recorded as an error), `after` still runs.
        assert_eq!(
            out.console,
            vec![ConsoleMessage {
                level: ConsoleLevel::Log,
                text: "after".into()
            }]
        );
        assert_eq!(out.executed, 1);
        assert_eq!(out.errors.len(), 1);
        assert!(out.errors[0].message.contains("missing.js"));
    }

    #[test]
    fn throwing_script_is_non_fatal_later_runs() {
        let (_doc, out) =
            run("<script>throw new Error('boom')</script><script>console.log('later')</script>");
        assert_eq!(out.errors.len(), 1);
        assert!(out.errors[0].message.contains("boom"));
        assert_eq!(
            out.console,
            vec![ConsoleMessage {
                level: ConsoleLevel::Log,
                text: "later".into()
            }]
        );
        assert_eq!(out.executed, 1);
    }

    #[test]
    fn globals_no_reference_error() {
        let (_doc, out) = run(
            "<script>console.log(typeof window, typeof globalThis, navigator.userAgent, location.href, document.URL)</script>",
        );
        assert!(out.errors.is_empty(), "errors: {:?}", out.errors);
        let line = &out.console[0].text;
        assert!(line.contains("object object"), "typeofs: {line}");
        assert!(line.contains("starfish-rs"), "UA present: {line}");
        assert!(
            line.contains("file:///x/index.html"),
            "href present: {line}"
        );
    }

    #[test]
    fn window_is_global_this() {
        let (_doc, out) = run("<script>console.log(window === globalThis)</script>");
        assert!(out.errors.is_empty());
        assert_eq!(out.console[0].text, "true");
    }

    // --- E33-M1: Shadow DOM attach + accessor ---

    #[test]
    fn attach_shadow_open_exposes_root_closed_hides() {
        let (_doc, out) = run(
            "<body><div id=o></div><div id=c></div></body><script>\
const o = document.getElementById('o');\
o.attachShadow({mode:'open'});\
const c = document.getElementById('c');\
c.attachShadow({mode:'closed'});\
console.log(o.shadowRoot !== null, o.shadowRoot.nodeType, c.shadowRoot === null);\
</script>",
        );
        assert!(out.errors.is_empty(), "errors: {:?}", out.errors);
        // open → shadowRoot non-null, nodeType 11 (DocumentFragment); closed → null.
        assert_eq!(out.console[0].text, "true 11 true");
    }

    // E63-M1: <template>.content is a proxy over the template element's
    // children: children/querySelector/firstChild see the parsed content.
    #[test]
    fn template_content_sees_parsed_children() {
        let (_doc, out) = run(
            "<body><template><p>x</p><span>y</span></template></body><script>\
const t = document.querySelector('template');\
const c = t.content;\
console.log(\
  c.querySelector('p').textContent,\
  c.children.length,\
  c.firstChild.nodeName,\
  document.createElement('div').content === undefined || document.createElement('div').content === null\
);\
</script>",
        );
        assert!(out.errors.is_empty(), "errors: {:?}", out.errors);
        // <p> found; 2 element children; firstChild is the <p>; non-template
        // .content is null/undefined.
        assert_eq!(out.console[0].text, "x 2 P true");
    }

    // E63-M2: createDocumentFragment yields a nodeType-11 fragment that can
    // hold children before being attached.
    #[test]
    fn document_fragment_create_and_fill() {
        let (_doc, out) = run(
            "<body></body><script>\
const f = document.createDocumentFragment();\
f.appendChild(document.createElement('span'));\
f.appendChild(document.createElement('b'));\
console.log(f.nodeType, f.nodeName, f.children.length, f.parentNode === null);\
</script>",
        );
        assert!(out.errors.is_empty(), "errors: {:?}", out.errors);
        assert_eq!(out.console[0].text, "11 #document-fragment 2 true");
    }

    // E63-M2: appendChild(fragment) MOVES the fragment's children into the
    // host and leaves the fragment empty; the children's parent is the host.
    #[test]
    fn document_fragment_append_moves_children() {
        let (_doc, out) = run(
            "<body><div id=host></div></body><script>\
const f = document.createDocumentFragment();\
const s = document.createElement('span');\
f.appendChild(s);\
f.appendChild(document.createElement('b'));\
const host = document.getElementById('host');\
host.appendChild(f);\
console.log(host.children.length, f.children.length, s.parentNode === host);\
</script>",
        );
        assert!(out.errors.is_empty(), "errors: {:?}", out.errors);
        // host gains both children; fragment emptied; child's parent is host.
        assert_eq!(out.console[0].text, "2 0 true");
    }

    // E63-M2: insertBefore(fragment, ref) moves the fragment's children before
    // the reference (in order) and empties the fragment.
    #[test]
    fn document_fragment_insert_before_moves_children() {
        let (_doc, out) = run(
            "<body><div id=host><i id=ref></i></div></body><script>\
const f = document.createDocumentFragment();\
f.appendChild(document.createElement('span'));\
f.appendChild(document.createElement('b'));\
const host = document.getElementById('host');\
const ref = document.getElementById('ref');\
host.insertBefore(f, ref);\
const names = Array.prototype.map.call(host.children, e => e.nodeName).join(',');\
console.log(host.children.length, f.children.length, names);\
</script>",
        );
        assert!(out.errors.is_empty(), "errors: {:?}", out.errors);
        // span, b inserted before the ref <i>; fragment emptied.
        assert_eq!(out.console[0].text, "3 0 SPAN,B,I");
    }

    // E36-M3: showPopover/hidePopover/togglePopover toggle the internal open
    // flag, reflected by :popover-open and observable at the DOM level.
    #[test]
    fn popover_show_hide_toggle() {
        let (doc, out) = run(
            "<body><div id=p popover>x</div></body><script>\
const p = document.getElementById('p');\
let log = [];\
p.showPopover(); log.push(p.matches(':popover-open'));\
p.hidePopover(); log.push(p.matches(':popover-open'));\
p.togglePopover(); log.push(p.matches(':popover-open'));\
p.togglePopover(); log.push(p.matches(':popover-open'));\
console.log(log.join(' '));\
</script>",
        );
        assert!(out.errors.is_empty(), "errors: {:?}", out.errors);
        // show → true, hide → false, toggle → true, toggle → false.
        assert_eq!(out.console[0].text, "true false true false");
        // DOM-level: ended on a toggle-off, so the flag is clear.
        let p = find_id_by_tag(&doc, "div");
        assert!(!doc.is_popover_open(p));
    }

    /// E154-M4: the stack, the events, the buttons.
    #[test]
    fn popovers_and_their_buttons() {
        let (_, out) = run(
            "<body><p id=no></p><div id=a popover><button id=b popovertarget=c></button></div><div id=c popover=hint></div>\
             <div id=d popover></div><div id=m popover=manual></div><dialog id=g></dialog><button id=k commandfor=g command=show-modal></button><script>\
             const at = (i) => document.getElementById(i), open = () => [...document.querySelectorAll('div')].filter((e) => e.matches(':popover-open')).map((e) => e.id).join('');\
             try { at('no').showPopover(); } catch (e) { console.log(e.name, at('no').popover, at('c').popover); }\
             at('d').addEventListener('beforetoggle', (e) => console.log(e.oldState, e.newState, e.source === null));\
             at('m').showPopover(); at('a').showPopover(); at('b').click(); console.log(open());\
             at('d').showPopover(); console.log(open()); at('d').remove(); console.log(open(), at('m').togglePopover(true), at('m').togglePopover());\
             at('g').addEventListener('command', (e) => console.log(e.command, e.source.id)); at('k').click(); console.log(at('g').open, at('g').matches(':modal'));</script>",
        );
        assert!(out.errors.is_empty(), "errors: {:?}", out.errors);
        let lines: Vec<_> = out.console.iter().map(|c| c.text.as_str()).collect();
        let want = ["NotSupportedError null hint", "acm", "closed open true", "dm", "m true false", "show-modal k", "true true"];
        assert_eq!(lines, want);
    }

    /// E154-M4: found on sites.
    #[test]
    fn scripts_that_sites_have() {
        let (_, out) = run(
            "<body><iframe id=f></iframe><script id=s>\
             Promise.resolve().then(() => console.log(document.currentScript.id));\
             const d = document.getElementById('f').contentDocument; d.open(); d.close(); console.log(!!d.head, !!d.body);\
             const e = document.createElement('script'); e.innerHTML = 'if (1<b) \"<p>\"'; console.log(e.textContent, e.children.length);\
             const o = {}; Error.captureStackTrace(o); console.log(typeof o.stack);\
             console.log(document.getElementById('f').sandbox.supports('allow-scripts'));</script>\
             <script>console.log(document.currentScript.id === ''); (async () => { const z = new Blob(['hello']).stream().pipeThrough(new CompressionStream('gzip'));\
             console.log(await new Response(z.pipeThrough(new DecompressionStream('gzip'))).text()); })()</script>",
        );
        assert!(out.errors.is_empty(), "errors: {:?}", out.errors);
        let lines: Vec<_> = out.console.iter().map(|c| c.text.as_str()).collect();
        assert_eq!(lines, ["true true", "if (1<b) \"<p>\" 0", "string", "true", "s", "true", "hello"]);
    }

    // --- E33-M2: <slot> distribution accessors ---

    #[test]
    fn slot_assigned_nodes_and_assigned_slot() {
        let (_doc, out) = run(
            "<body><div id=h><span id=c>L</span></div></body><script>\
const h = document.getElementById('h');\
const sr = h.attachShadow({mode:'open'});\
sr.innerHTML = '<slot></slot>';\
const slot = sr.firstChild;\
const c = document.getElementById('c');\
console.log(slot.assignedNodes().length, slot.assignedNodes()[0] === c, c.assignedSlot === slot);\
</script>",
        );
        assert!(out.errors.is_empty(), "errors: {:?}", out.errors);
        // one assigned node (the light <span>), it is `c`, and c.assignedSlot is the slot.
        assert_eq!(out.console[0].text, "1 true true");
    }

    #[test]
    fn document_title_probe() {
        let (_doc, out) = run("<title>Hello</title><script>console.log(document.title)</script>");
        assert_eq!(out.console[0].text, "Hello");
    }

    #[test]
    fn data_types_skipped() {
        let (_doc, out) = run("<script type='module'>console.log('m')</script>\
             <script type='application/json'>{}</script>\
             <script type='text/coffeescript'>console.log('c')</script>\
             <script type='text/javascript'>console.log('classic')</script>");
        assert_eq!(out.executed, 2, "the classic script and the module run");
        let lines: Vec<&str> = out.console.iter().map(|m| m.text.as_str()).collect();
        assert_eq!(lines, ["classic", "m"]); // E147-M3: a module runs after the parser
    }

    #[test]
    fn test_rendered_reaches_a_waiting_page_once_it_settles() {
        // E129-M1: after `load` and the timers; not without the class.
        let last = |class: &str| {
            let (_doc, out) = run(&format!(
                "<html class='{class}'><script>let n = [];
                addEventListener('load', () => setTimeout(() => n.push('t')));
                document.addEventListener('TestRendered', e => {{
                    n.push(e.target === document.documentElement);
                    setTimeout(() => console.log(n.join()));
                }});
                setTimeout(() => console.log(n.join()), 50);
                </script>"
            ));
            out.console.last().map(|m| m.text.clone())
        };
        set_test_rendered(true);
        let (waiting, plain) = (last("reftest-wait"), last(""));
        set_test_rendered(false);
        assert_eq!(waiting.as_deref(), Some("t,true"));
        assert_eq!(plain.as_deref(), Some("t"));
    }

    #[test]
    fn no_scripts_empty_outcome() {
        let (_doc, out) = run("<p>hi</p>");
        assert!(out.console.is_empty());
        assert!(out.errors.is_empty());
        assert_eq!(out.executed, 0);
    }

    // --- E4-M2 DOM bindings ---

    /// Run a page whose single inline script logs a value; return that log line.
    fn log_of(html: &str) -> String {
        let (_doc, out) = run(html);
        assert!(out.errors.is_empty(), "script errors: {:?}", out.errors);
        assert!(!out.console.is_empty(), "no console output");
        out.console[0].text.clone()
    }

    #[test]
    fn dom_get_element_by_id_and_tag_name() {
        let line = log_of(
            "<div id='x'>hi</div>\
             <script>var e=document.getElementById('x');\
             console.log(e.tagName, e.nodeName, e.textContent)</script>",
        );
        assert_eq!(line, "DIV DIV hi");
    }

    #[test]
    fn dom_get_element_by_id_miss_null() {
        assert_eq!(
            log_of("<script>console.log(document.getElementById('nope')===null)</script>"),
            "true"
        );
    }

    #[test]
    fn dom_text_content_nested() {
        assert_eq!(
            log_of("<p id='p'>a<span>b</span></p><script>console.log(document.getElementById('p').textContent)</script>"),
            "ab"
        );
    }

    #[test]
    fn dom_identity_cache() {
        // el === el.parentNode.firstChild (same wrapper from the cache).
        let line = log_of(
            "<div id='d'><span id='s'>x</span></div>\
             <script>var s=document.getElementById('s');\
             console.log(s===s.parentNode.firstChild)</script>",
        );
        assert_eq!(line, "true");
    }

    #[test]
    fn dom_set_attribute_reflects() {
        let (doc, out) = run("<div id='x'>hi</div>\
             <script>document.getElementById('x').setAttribute('data-y','7')</script>");
        assert!(out.errors.is_empty(), "{:?}", out.errors);
        let x = find_id(&doc, "x");
        assert_eq!(doc.get_attribute(x, "data-y"), Some("7"));
    }

    #[test]
    fn dom_create_and_append() {
        let (doc, out) = run("<div id='x'></div>\
             <script>var c=document.createElement('b');\
             c.textContent='hey';\
             document.getElementById('x').appendChild(c)</script>");
        assert!(out.errors.is_empty(), "{:?}", out.errors);
        let x = find_id(&doc, "x");
        let kids = doc.children(x);
        assert_eq!(kids.len(), 1);
        assert_eq!(doc.tag_name(kids[0]), Some("b"));
        assert_eq!(doc.serialize(kids[0]).trim(), "(element b\n  \"hey\")");
    }

    #[test]
    fn dom_remove_child() {
        let (doc, out) = run("<div id='x'><i id='i'>z</i></div>\
             <script>var x=document.getElementById('x');\
             x.removeChild(document.getElementById('i'))</script>");
        assert!(out.errors.is_empty(), "{:?}", out.errors);
        assert_eq!(doc.children(find_id(&doc, "x")).len(), 0);
    }

    #[test]
    fn dom_text_content_set_replaces() {
        let (doc, out) = run("<p id='p'>old<span>x</span></p>\
             <script>document.getElementById('p').textContent='new'</script>");
        assert!(out.errors.is_empty(), "{:?}", out.errors);
        let p = find_id(&doc, "p");
        let kids = doc.children(p);
        assert_eq!(kids.len(), 1);
        match doc.kind(kids[0]) {
            starfish_dom::NodeKind::Text(t) => assert_eq!(t, "new"),
            _ => panic!("expected single text child"),
        }
    }

    #[test]
    fn dom_query_selector_variants() {
        let html = "<div id='wrap'><p class='cls'>x</p><span><p>deep</p></span></div>\
            <script>\
            console.log(\
              document.querySelector('#wrap').tagName,\
              document.querySelector('.cls').textContent,\
              document.querySelector('div p').textContent,\
              document.querySelector('div>p').textContent,\
              document.querySelectorAll('p').length,\
              document.querySelector(':hover')===null\
            )</script>";
        assert_eq!(log_of(html), "DIV x x x 2 true");
    }

    #[test]
    fn dom_query_selector_e7m1_selectors() {
        // E7-M1 selectors via querySelector(All): nth-child, attr, sibling, :not.
        let html = "<ul id='u'>\
              <li>1</li><li>2</li><li>3</li><li>4</li>\
            </ul>\
            <input id='in' type='text'>\
            <h1>t</h1><p id='adj'>a</p><p class='muted'>m</p>\
            <script>\
            console.log(\
              document.querySelectorAll('li:nth-child(even)').length,\
              document.querySelectorAll('[type=text]').length,\
              document.querySelector('h1 + p').textContent,\
              document.querySelectorAll('p:not(.muted)').length,\
              document.querySelector('li:first-child').textContent\
            )</script>";
        assert_eq!(log_of(html), "2 1 a 1 1");
    }

    /// E108-M7: text written from a script in the head goes to the body from
    /// the first piece that cannot be in the head; a parsed document is one.
    #[test]
    fn written_from_the_head_and_parsed_documents() {
        let js = log_of(
            "<!DOCTYPE html><head><script>document.write('<meta name=a><p>one'); document.write(' two</p><i>x</i>');\
             const body = document.body.innerHTML;\
             const d = new DOMParser().parseFromString('<p>a', 'text/html');\
             const x = new DOMParser().parseFromString('<r><Q/></r>', 'text/xml');\
             console.log(document.head.children.length, body, d.nodeType, d.documentElement.tagName, d.body.innerHTML, x.documentElement.localName)</script></head><body><b></b>",
        );
        assert_eq!(js, "2 <p>one two</p><i>x</i> 9 HTML <p>a</p> r");
    }

    /// E210-M1: a script sees the document as far as the parser is, and an observer what comes.
    #[test]
    fn a_script_sees_what_is_before_it() {
        let js = lines_of(
            "<!DOCTYPE html><head><script>const seen = () => [...document.querySelectorAll('[id]')].map((e) => e.id).join('');\
             console.log(document.body, seen());\
             new MutationObserver((l) => l.forEach((r) => r.addedNodes.forEach((n) => n.id && console.log('+' + n.id))))\
               .observe(document, { childList: true, subtree: true });</script></head>\
             <body id=a><div id=b><p id=c></p><script>console.log(seen()); document.write('<i id=w></i>')</script><p id=d></p></div>\
             <p id=e></p><script>console.log(seen()); a.append(b)</script><p id=f></p>\
             <script>addEventListener('load', () => console.log(seen()))</script><p id=g></p>",
        );
        let want = ["null ", "+a", "+b", "+c", "abc", "+w", "+d", "+e", "abcwde", "+b", "+f", "+g", "aebcwdfg"];
        assert_eq!(js, want);
    }

    /// E210-M1: what a script took out of the document goes on being filled there.
    #[test]
    fn the_parser_goes_on_in_an_element_a_script_moved() {
        let js = lines_of(
            "<body><div id=b><script>window.kept = b; b.remove()</script><p id=c></p>\
             <script>console.log('never')</script></div><p id=d></p>\
             <script>console.log(kept.children.length, document.getElementById('c'), d.id)</script>",
        );
        assert_eq!(js, ["3 null d"]);
    }

    /// E108-M4: a query is about what is below its element, which is `:scope`.
    #[test]
    fn dom_query_is_about_descendants() {
        let js = log_of(
            "<div id='a' class='x y'><p><i></i></p><p><b class='y x'></b></p></div>\
             <script>const a = document.getElementById('a'), n = (s) => a.querySelectorAll(s).length;\
             console.log(n('*'), n('.x'), n('div b'), n(':scope > p'), n(':scope'), a.querySelector('div'),\
              document.getElementsByClassName('y x').length, a.getElementsByClassName('x').length,\
              a.matches(':scope'), a.querySelector('i').closest(':scope').tagName)</script>",
        );
        assert_eq!(js, "4 1 1 2 0 null 2 1 true I");
    }

    #[test]
    fn dom_query_selector_cascade_parity() {
        // Run querySelectorAll(sel) in JS (which uses the shared matcher), then
        // independently match `sel` against the cascade matcher over the same
        // DOM, and assert the matched-element COUNT agrees for each selector.
        let body = "<ul><li>1</li><li>2</li><li>3</li><li>4</li></ul>\
            <input type='text'><a data-x>L</a>\
            <h1>t</h1><p>a</p><p class='muted'>m</p>";
        for selector in [
            "li:nth-child(even)",
            "[data-x]",
            "[type=text]",
            "h1 + p",
            "p:not(.muted)",
            "li:last-child",
        ] {
            // JS path: querySelectorAll length.
            let js = log_of(&format!(
                "{body}<script>console.log(document.querySelectorAll('{selector}').length)</script>"
            ));
            // Cascade path: count matches via starfish_style::matches.
            let doc = starfish_html::parse(body);
            let sels = starfish_css::parse_stylesheet(&format!("{selector}{{}}"))
                .rules
                .into_iter()
                .next()
                .unwrap()
                .selectors;
            let mut count = 0;
            let mut stack = vec![doc.root()];
            while let Some(n) = stack.pop() {
                if doc.tag_name(n).is_some()
                    && sels.iter().any(|s| starfish_style::matches(&doc, n, s))
                {
                    count += 1;
                }
                for c in doc.children(n).into_iter().rev() {
                    stack.push(c);
                }
            }
            assert!(count > 0, "{selector} matched nothing in cascade");
            assert_eq!(js, count.to_string(), "parity mismatch for {selector}");
        }
    }

    #[test]
    fn dom_class_list_ops() {
        let line = log_of(
            "<div id='x' class='a'>hi</div>\
             <script>var c=document.getElementById('x').classList;\
             c.add('b'); c.add('a');\
             var r1=c.contains('b');\
             c.remove('a');\
             var r2=c.contains('a');\
             var r3=c.toggle('z');\
             console.log(r1,r2,r3,document.getElementById('x').className)</script>",
        );
        assert_eq!(line, "true false true b z");
    }

    #[test]
    fn dom_class_list_replace_item_length() {
        // replace: hit → true and token swapped in place; miss → false, no change.
        let line = log_of(
            "<div id='x' class='a b c'>hi</div>\
             <script>var c=document.getElementById('x').classList;\
             var r1=c.replace('b','z');\
             var r2=c.replace('q','w');\
             console.log(r1,r2,c.length,c.item(0),c.item(1),c.item(2),c.item(9)===null,\
               document.getElementById('x').className)</script>",
        );
        assert_eq!(line, "true false 3 a z c true a z c");
    }

    #[test]
    fn dom_class_list_replace_dedups_new() {
        // Replacing 'a' with 'c' (already present) keeps a single 'c' at a's slot.
        let line = log_of(
            "<div id='x' class='a b c'>hi</div>\
             <script>var c=document.getElementById('x').classList;\
             c.replace('a','c');\
             console.log(c.length,document.getElementById('x').className)</script>",
        );
        assert_eq!(line, "2 c b");
    }

    #[test]
    fn dom_matches_and_closest() {
        // matches over tag/id/class; closest walks ancestors; non-element/invalid.
        let line = log_of(
            "<section id='sec'><div id='d' class='card'><span id='s'>x</span></div></section>\
             <script>\
             var s=document.getElementById('s');\
             var d=document.getElementById('d');\
             console.log(\
               d.matches('.card'),\
               d.matches('span'),\
               s.matches('#s'),\
               s.closest('.card')===d,\
               s.closest('#sec').tagName,\
               s.closest('p')===null,\
               (function(){try{d.matches(':::bogus');return 'no throw'}catch(e){return e.name}})()\
             )</script>",
        );
        // E96-M2: an invalid selector throws a SyntaxError (was `false`).
        assert_eq!(line, "true false true true SECTION true SyntaxError");
    }

    #[test]
    fn dom_append_prepend_node_and_string() {
        // append a node then a string; prepend a string then a node.
        let (doc, out) = run("<div id='x'><i id='i'>mid</i></div>\
             <script>var x=document.getElementById('x');\
             var b=document.createElement('b'); b.textContent='B';\
             x.append(b,'tail');\
             var u=document.createElement('u'); u.textContent='U';\
             x.prepend('head',u);</script>");
        assert!(out.errors.is_empty(), "{:?}", out.errors);
        let x = find_id(&doc, "x");
        let kids = doc.children(x);
        // order: 'head', U, i, B, 'tail'
        assert_eq!(kids.len(), 5);
        assert_eq!(text_of(&doc, kids[0]), "head");
        assert_eq!(doc.tag_name(kids[1]), Some("u"));
        assert_eq!(doc.tag_name(kids[2]), Some("i"));
        assert_eq!(doc.tag_name(kids[3]), Some("b"));
        assert_eq!(text_of(&doc, kids[4]), "tail");
    }

    #[test]
    fn dom_before_after_replace_with_ordering() {
        let (doc, out) = run("<div id='p'><span id='t'>T</span></div>\
             <script>var t=document.getElementById('t');\
             t.before('A');\
             t.after('B');</script>");
        assert!(out.errors.is_empty(), "{:?}", out.errors);
        let p = find_id(&doc, "p");
        let kids = doc.children(p);
        // order: 'A', span#t, 'B'
        assert_eq!(kids.len(), 3);
        assert_eq!(text_of(&doc, kids[0]), "A");
        assert_eq!(doc.tag_name(kids[1]), Some("span"));
        assert_eq!(text_of(&doc, kids[2]), "B");

        let (doc2, out2) = run("<div id='p'><span id='t'>T</span><em>after</em></div>\
             <script>var t=document.getElementById('t');\
             var r=document.createElement('r');\
             t.replaceWith(r,'X');</script>");
        assert!(out2.errors.is_empty(), "{:?}", out2.errors);
        let p2 = find_id(&doc2, "p");
        let kids2 = doc2.children(p2);
        // order: r, 'X', em (t gone)
        assert_eq!(kids2.len(), 3);
        assert_eq!(doc2.tag_name(kids2[0]), Some("r"));
        assert_eq!(text_of(&doc2, kids2[1]), "X");
        assert_eq!(doc2.tag_name(kids2[2]), Some("em"));
    }

    #[test]
    fn dom_insertion_skips_ancestor_cycle() {
        // Appending an ancestor into a descendant must not create a cycle, so
        // serialize/layout can't infinite-loop. E107-M4: per DOM it throws
        // HierarchyRequestError and inserts nothing.
        let (doc, out) = run("<div id='gp'><div id='ch'></div></div>\
             <script>var gp=document.getElementById('gp');\
             var ch=document.getElementById('ch');\
             try { ch.append(gp, 'ok'); } catch (e) { console.log(e.name); }</script>");
        assert!(out.errors.is_empty(), "{:?}", out.errors);
        assert_eq!(out.console[0].text, "HierarchyRequestError");
        // The serialize below would hang if a cycle were created.
        let _ = doc.serialize(doc.root());
        let ch = find_id(&doc, "ch");
        assert!(doc.children(ch).is_empty());
    }

    #[test]
    fn dom_get_attribute_names_and_toggle() {
        let line = log_of(
            "<div id='x' class='c' data-y='1'>hi</div>\
             <script>var x=document.getElementById('x');\
             var n=x.getAttributeNames();\
             var r1=x.toggleAttribute('hidden');\
             var r2=x.toggleAttribute('hidden');\
             var r3=x.toggleAttribute('disabled',true);\
             var r4=x.toggleAttribute('disabled',true);\
             console.log(n.join(','),r1,r2,r3,r4,\
               x.hasAttribute('hidden'),x.hasAttribute('disabled'))</script>",
        );
        assert_eq!(line, "id,class,data-y true false true true false true");
    }

    #[test]
    fn dom_readonly_no_bump_mutation_bumps() {
        // A read-only call (matches/getAttributeNames) must not bump the version;
        // a mutation (append/toggleAttribute) must.
        let base = Url::parse("file:///x/index.html").unwrap();

        let mut d_read = starfish_html::parse(
            "<div id='x' class='c'>hi</div>\
             <script>var x=document.getElementById('x');x.matches('.c');x.getAttributeNames();</script>",
        );
        let before = d_read.mutation_version();
        let _ = run_scripts(&mut d_read, &base, &LocalLoader, Rc::new(Vec::new()), 800.0);
        assert_eq!(
            d_read.mutation_version(),
            before,
            "read-only calls must not bump"
        );

        let mut d_mut = starfish_html::parse(
            "<div id='x'>hi</div>\
             <script>document.getElementById('x').toggleAttribute('hidden');</script>",
        );
        let before_mut = d_mut.mutation_version();
        let _ = run_scripts(&mut d_mut, &base, &LocalLoader, Rc::new(Vec::new()), 800.0);
        assert!(
            d_mut.mutation_version() > before_mut,
            "mutation must bump version"
        );
    }

    /// Text payload of a Text node (panics if not Text).
    fn text_of(doc: &Document, id: starfish_dom::NodeId) -> String {
        match doc.kind(id) {
            starfish_dom::NodeKind::Text(t) => t.clone(),
            other => panic!("expected text node, got {other:?}"),
        }
    }

    #[test]
    fn dom_style_writes_attribute() {
        let (doc, out) = run("<div id='x'>hi</div>\
             <script>document.getElementById('x').style.background='#00ff00'</script>");
        assert!(out.errors.is_empty(), "{:?}", out.errors);
        let x = find_id(&doc, "x");
        let style = doc.get_attribute(x, "style").unwrap_or("");
        assert!(style.contains("background"), "style was {style:?}");
        assert!(style.contains("rgb(0, 255, 0)"), "style was {style:?}"); // E108-M3: as Chrome keeps it
    }

    #[test]
    fn dom_remove_child_nonchild_throws_nonfatal() {
        let (doc, out) = run(
            "<div id='a'>x</div><div id='b'>y</div>\
             <script>document.getElementById('a').removeChild(document.getElementById('b'))</script>\
             <script>console.log('after')</script>",
        );
        assert_eq!(out.errors.len(), 1, "expected one thrown error");
        // the page still renders / second script runs.
        assert_eq!(out.console.last().unwrap().text, "after");
        // arena well-formed.
        assert!(doc.serialize(doc.root()).contains("(document"));
    }

    #[test]
    fn dom_cycle_append_throws() {
        let (_doc, out) = run(
            "<div id='a'><div id='b'>x</div></div>\
             <script>document.getElementById('b').appendChild(document.getElementById('a'))</script>",
        );
        assert_eq!(out.errors.len(), 1, "cycle must throw");
    }

    #[test]
    fn dom_clone_out_with_leaked_handle() {
        // A script stashes a global reference to a node so a wrapper survives;
        // the clone-out fallback must still recover the (mutated) arena.
        let (doc, out) = run("<body id='b'><p>hi</p></body>\
             <script>window.keep=document.getElementById('b');\
             window.keep.setAttribute('data-z','héllo🌟')</script>");
        assert!(out.errors.is_empty(), "{:?}", out.errors);
        let b = find_id(&doc, "b");
        assert_eq!(doc.get_attribute(b, "data-z"), Some("héllo🌟"));
        assert!(doc.serialize(doc.root()).contains("(document"));
    }

    fn find_id(doc: &Document, id: &str) -> starfish_dom::NodeId {
        let mut stack = vec![doc.root()];
        while let Some(n) = stack.pop() {
            if doc.get_attribute(n, "id") == Some(id) {
                return n;
            }
            for c in doc.children(n) {
                stack.push(c);
            }
        }
        panic!("no element with id={id}");
    }

    // --- E4-M3 events + timers + load sequence ---

    /// All console lines (in order) of a page that must run without errors.
    fn lines_of(html: &str) -> Vec<String> {
        let (_doc, out) = run(html);
        assert!(out.errors.is_empty(), "script errors: {:?}", out.errors);
        out.console.iter().map(|m| m.text.clone()).collect()
    }

    #[test]
    fn add_and_dispatch_fires_listener() {
        let lines = lines_of(
            "<div id='x'></div>\
             <script>var e=document.getElementById('x');\
             e.addEventListener('go', function(){ console.log('fired'); });\
             e.dispatchEvent(new Event('go'));</script>",
        );
        assert_eq!(lines, vec!["fired"]);
    }

    #[test]
    fn dispatch_sets_target_and_type() {
        let lines = lines_of(
            "<div id='x'></div>\
             <script>var e=document.getElementById('x');\
             e.addEventListener('go', function(ev){ console.log(ev.type, ev.target===e, this===e); });\
             e.dispatchEvent(new Event('go'));</script>",
        );
        assert_eq!(lines, vec!["go true true"]);
    }

    #[test]
    fn dedupe_same_listener() {
        let lines = lines_of(
            "<div id='x'></div>\
             <script>var e=document.getElementById('x');\
             var f=function(){ console.log('once'); };\
             e.addEventListener('go', f); e.addEventListener('go', f);\
             e.dispatchEvent(new Event('go'));</script>",
        );
        assert_eq!(lines, vec!["once"]);
    }

    #[test]
    fn remove_event_listener_stops_it() {
        let lines = lines_of(
            "<div id='x'></div>\
             <script>var e=document.getElementById('x');\
             var f=function(){ console.log('no'); };\
             e.addEventListener('go', f); e.removeEventListener('go', f);\
             e.dispatchEvent(new Event('go'));\
             console.log('done');</script>",
        );
        assert_eq!(lines, vec!["done"]);
    }

    #[test]
    fn remove_during_dispatch_is_safe() {
        // Removing a not-yet-fired listener during dispatch must not panic; the
        // snapshot semantics mean it still runs this dispatch (documented).
        let lines = lines_of(
            "<div id='x'></div>\
             <script>var e=document.getElementById('x');\
             var b=function(){ console.log('b'); };\
             var a=function(){ console.log('a'); e.removeEventListener('go', b); };\
             e.addEventListener('go', a); e.addEventListener('go', b);\
             e.dispatchEvent(new Event('go'));\
             e.dispatchEvent(new Event('go'));</script>",
        );
        // E107-M4: a listener removed mid-dispatch does not run (DOM §2.9).
        assert_eq!(lines, vec!["a", "a"]);
    }

    #[test]
    fn bubble_and_stop_propagation() {
        let lines = lines_of(
            "<div id='p'><span id='c'></span></div>\
             <script>var p=document.getElementById('p'), c=document.getElementById('c');\
             p.addEventListener('go', function(ev){ console.log('p', ev.currentTarget===p, ev.target===c); });\
             c.dispatchEvent(new Event('go', {bubbles: true}));</script>",
        );
        assert_eq!(lines, vec!["p true true"]);

        let stopped = lines_of(
            "<div id='p'><span id='c'></span></div>\
             <script>var p=document.getElementById('p'), c=document.getElementById('c');\
             p.addEventListener('go', function(){ console.log('p'); });\
             c.addEventListener('go', function(ev){ ev.stopPropagation(); });\
             c.dispatchEvent(new Event('go', {bubbles: true}));\
             console.log('end');</script>",
        );
        assert_eq!(stopped, vec!["end"]);
    }

    #[test]
    fn prevent_default_sets_flag() {
        let lines = lines_of(
            "<div id='x'></div>\
             <script>var e=document.getElementById('x'), ev=new Event('go', {cancelable: true});\
             e.addEventListener('go', function(ev){ ev.preventDefault(); });\
             var r=e.dispatchEvent(ev);\
             console.log(ev.defaultPrevented, r);</script>",
        );
        assert_eq!(lines, vec!["true false"]);
    }

    #[test]
    fn throwing_listener_is_non_fatal() {
        let (_doc, out) = run("<div id='x'></div>\
             <script>var e=document.getElementById('x');\
             e.addEventListener('go', function(){ throw new Error('boom'); });\
             e.addEventListener('go', function(){ console.log('after'); });\
             e.dispatchEvent(new Event('go'));</script>");
        assert_eq!(out.console.last().unwrap().text, "after");
    }

    /// E108-M3: what a script makes of the sheets is what the page is
    /// styled with (`Document::cssom`, read by the paint crate's collector).
    #[test]
    fn cssom_changes_reach_the_document() {
        let (doc, out) = run(
            "<style id=s>p { color: red }</style><script>\
             var s = document.getElementById('s').sheet;\
             s.insertRule('#p { color: rgb(1, 2, 3) }', 1);\
             s.cssRules[0].style.color = 'green';\
             var c = new CSSStyleSheet(); c.replaceSync('p { width: 33px }');\
             document.adoptedStyleSheets = [c];\
             console.log(s.cssRules.length, s.cssRules[1].cssText);\
             </script>",
        );
        assert!(out.errors.is_empty(), "{:?}", out.errors);
        assert_eq!(out.console[0].text, "2 #p { color: rgb(1, 2, 3); }");
        let style = find_id_by_tag(&doc, "style");
        let rewritten = doc.cssom().rewritten.get(&style).map(|(_, css)| &**css);
        assert_eq!(rewritten, Some("p { color: green; }\n#p { color: rgb(1, 2, 3); }"));
        assert_eq!(doc.cssom().adopted.get(&doc.root()), Some(&vec!["p { width: 33px; }".to_string()]));
    }

    /// E171-M1: rules go in and out one by one, also below others.
    #[test]
    fn cssom_changes_one_rule_at_a_time() {
        let (doc, out) = run(
            "<style id=s>a {} b {}</style><script>\
             const s = document.getElementById('s').sheet, text = () => [...s.cssRules].map((r) => r.cssText).join(' ');\
             s.insertRule('@media print { i { top: 0 } }', 1); const m = s.cssRules[1];\
             s.insertRule('c>d{ left:1px }', 3); s.deleteRule(0);\
             m.insertRule('u { top: 1px }', 1); m.deleteRule(0); m.cssRules[0].style.top = '2px';\
             s.cssRules[2].selectorText = 'e'; console.log(text());\
             const t = document.createElement('style'); t.textContent = 'x{}'; document.head.append(t);\
             console.log(document.styleSheets.length, t.sheet.cssRules.length); t.textContent = 'x{} y{}';\
             console.log(t.sheet.cssRules.length); t.sheet.insertRule('z{}', 2); t.textContent = 'w{}';\
             t.sheet.insertRule('v{}', 0); t.remove(); console.log(document.styleSheets.length);\
             document.head.append(t);</script>",
        );
        assert!(out.errors.is_empty(), "{:?}", out.errors);
        let log: Vec<_> = out.console.iter().map(|m| m.text.as_str()).collect();
        assert_eq!(log[0], "@media print {\n  u { top: 2px; }\n} b { } e { left: 1px; }");
        assert_eq!(log[1..], ["2 1", "2", "1"]);
        let mut now: Vec<_> = doc.cssom().rewritten.values().map(|(_, css)| &**css).collect();
        now.sort();
        assert_eq!(now, ["@media print {\n  u { top: 2px; }\n}\nb { }\ne { left: 1px; }", "v { }\nw { }"]);
    }

    #[test]
    fn dom_content_loaded_fires_after_scripts() {
        let (doc, out) = run("<body><p id='p'>hi</p></body>\
             <script>document.addEventListener('DOMContentLoaded', function(){\
               document.getElementById('p').style.background='#00ff00'; });</script>");
        assert!(out.errors.is_empty(), "{:?}", out.errors);
        let p = find_id(&doc, "p");
        let style = doc.get_attribute(p, "style").unwrap_or("");
        assert!(style.contains("rgb(0, 255, 0)"), "style was {style:?}"); // E108-M3: as Chrome keeps it
    }

    #[test]
    fn load_fires_on_window() {
        let lines = lines_of(
            "<script>window.addEventListener('load', function(){ console.log('loaded'); });</script>",
        );
        assert_eq!(lines, vec!["loaded"]);
    }

    #[test]
    fn inline_body_onload_runs_without_script() {
        // No <script> at all — only an inline handler. The early-return guard
        // must still build the context and fire load.
        let (doc, out) =
            run("<body onload=\"document.body.setAttribute('data-x','1')\"><p>hi</p></body>");
        assert!(out.errors.is_empty(), "{:?}", out.errors);
        let body = find_id_by_tag(&doc, "body");
        assert_eq!(doc.get_attribute(body, "data-x"), Some("1"));
    }

    #[test]
    fn set_timeout_zero_mutates_dom() {
        let (doc, out) = run(
            "<div id='b'>hi</div>\
             <script>setTimeout(function(){ document.getElementById('b').setAttribute('data-t','1'); }, 0);</script>",
        );
        assert!(out.errors.is_empty(), "{:?}", out.errors);
        let b = find_id(&doc, "b");
        assert_eq!(doc.get_attribute(b, "data-t"), Some("1"));
    }

    #[test]
    fn set_interval_bounded_no_hang() {
        let lines = lines_of(
            "<script>var n=0; var id=setInterval(function(){ n++; if(n>=1000000) clearInterval(id); }, 0);\
             window.addEventListener('load', function(){ /* runs before timers */ });</script>\
             <script>window.addEventListener('load', function(){});</script>",
        );
        let _ = lines;
        // If we got here the drain terminated (bounded). Assert n <= cap via a probe.
        let probe = lines_of(
            "<script>var n=0; var id=setInterval(function(){ n++; if(n>=1000000) clearInterval(id); }, 0);\
             setTimeout(function(){ console.log(n<=10000); }, 50);</script>",
        );
        assert_eq!(probe.last().unwrap(), "true");
    }

    #[test]
    fn clear_timeout_cancels() {
        let lines = lines_of(
            "<script>var id=setTimeout(function(){ console.log('no'); }, 5); clearTimeout(id);\
             clearTimeout(99999);\
             setTimeout(function(){ console.log('yes'); }, 0);</script>",
        );
        assert_eq!(lines, vec!["yes"]);
    }

    #[test]
    fn nodes_are_imported_and_adopted_across_frames() {
        let lines = lines_of(
            "<p id=p>a<b>c</b></p><iframe id=f></iframe><iframe id=g></iframe>\
             <script>var p = document.getElementById('p'), d = f.contentDocument, e = g.contentDocument; g.remove();\
             var deep = d.importNode(p, true), flat = e.importNode(p);\
             console.log(deep.outerHTML, deep.ownerDocument === d, flat.outerHTML, p.isConnected);\
             var q = d.adoptNode(p); console.log(q === p, p.isConnected, p.outerHTML);\
             d.body.appendChild(p); console.log(p.ownerDocument === d, p.parentNode === d.body);</script>",
        );
        assert_eq!(lines, [
            "<p id=\"p\">a<b>c</b></p> true <p id=\"p\"></p> true",
            "true false <p id=\"p\">a<b>c</b></p>",
            "true true",
        ]);
    }

    // E105-M2
    #[test]
    fn timers_pass_their_extra_arguments() {
        let lines = lines_of(
            "<script>setTimeout(function(a, b){ console.log(a, b, arguments.length); }, 1, 'x', 2);\
             setTimeout(function(){ console.log(arguments.length); }, 2);\
             var id = setInterval(function(a){ console.log(a); clearInterval(id); }, 3, 'i');</script>",
        );
        assert_eq!(lines, vec!["x 2 2", "0", "i"]);
    }

    #[test]
    fn nested_set_timeout_drains() {
        let lines = lines_of(
            "<script>setTimeout(function(){ setTimeout(function(){ console.log('inner'); }, 0); }, 0);</script>",
        );
        assert_eq!(lines, vec!["inner"]);
    }

    #[test]
    fn virtual_time_ordering() {
        let lines = lines_of(
            "<script>setTimeout(function(){ console.log('a'); }, 50);\
             setTimeout(function(){ console.log('b'); }, 10);</script>",
        );
        assert_eq!(lines, vec!["b", "a"]);
    }

    #[test]
    fn throwing_timer_is_non_fatal() {
        let (_doc, out) = run(
            "<script>setTimeout(function(){ throw new Error('x'); }, 0);\
             setTimeout(function(){ console.log('ok'); }, 0);</script>",
        );
        assert_eq!(out.console.last().unwrap().text, "ok");
    }

    #[test]
    fn promise_microtask_runs() {
        let lines = lines_of(
            "<script>Promise.resolve().then(function(){ console.log('micro'); });</script>",
        );
        assert_eq!(lines, vec!["micro"]);
    }

    #[test]
    fn microtask_before_next_timer() {
        // A setTimeout whose callback resolves a promise whose .then logs → the
        // .then runs before the next timer.
        let lines = lines_of(
            "<script>\
             setTimeout(function(){ console.log('t1'); Promise.resolve().then(function(){ console.log('p'); }); }, 0);\
             setTimeout(function(){ console.log('t2'); }, 1);</script>",
        );
        assert_eq!(lines, vec!["t1", "p", "t2"]);
    }

    fn find_id_by_tag(doc: &Document, tag: &str) -> NodeId {
        let mut stack = vec![doc.root()];
        while let Some(n) = stack.pop() {
            if doc.tag_name(n) == Some(tag) {
                return n;
            }
            for c in doc.children(n) {
                stack.push(c);
            }
        }
        panic!("no <{tag}>");
    }

    #[test]
    fn document_survives_round_trip() {
        let html = "<html><head><title>t</title></head><body><p>hi</p>\
                    <script>var x = 1;</script></body></html>";
        let mut doc = starfish_html::parse(html);
        let before = doc.serialize(doc.root());
        let base = Url::parse("file:///x/index.html").unwrap();
        let _ = run_scripts(&mut doc, &base, &LocalLoader, Rc::new(Vec::new()), 800.0);
        let after = doc.serialize(doc.root());
        // M1 does not mutate the DOM: the arena is reclaimed losslessly.
        assert_eq!(before, after);
    }

    // --- E8-M1: innerHTML / outerHTML / cloneNode / insertAdjacentHTML /
    //     navigation / getComputedStyle ---

    #[test]
    fn inner_html_read_serializes_children() {
        assert_eq!(
            log_of(
                "<div id='d'><span>x</span></div>\
                 <script>console.log(document.getElementById('d').innerHTML)</script>"
            ),
            "<span>x</span>"
        );
    }

    #[test]
    fn inner_html_read_escapes_text() {
        // `<p id='p'>a&b<c</p>`: the parser keeps `a&b` then `<c` opens an element.
        // We assert the `&` is escaped and the raw `<`/`>` do not leak as markup.
        let line = log_of(
            "<p id='p'>a&amp;b</p>\
             <script>console.log(document.getElementById('p').innerHTML)</script>",
        );
        assert_eq!(line, "a&amp;b");
    }

    #[test]
    fn outer_html_read_with_attr_escape() {
        let line = log_of(
            "<a id='a' title='x&amp;&quot;y'>L</a>\
             <script>console.log(document.getElementById('a').outerHTML)</script>",
        );
        assert!(line.contains("title=\"x&amp;&quot;y\""), "got {line}");
        assert!(line.starts_with("<a "), "got {line}");
    }

    // NOTE: the E4-M1 HTML parser has no `<script>` rawtext mode, so a literal
    // `<` inside an inline script body truncates the source. Tests that need
    // markup in a JS string use `\x3c`/`\x3e` escapes (the `<`/`>` chars).

    #[test]
    fn inner_html_write_rebuilds_children() {
        let (doc, out) = run("<div id='d'>old</div>\
             <script>document.getElementById('d').innerHTML='\\x3cb\\x3ehi\\x3c/b\\x3e'</script>");
        assert!(out.errors.is_empty(), "{:?}", out.errors);
        let d = find_id(&doc, "d");
        let kids = doc.children(d);
        assert_eq!(kids.len(), 1);
        assert_eq!(doc.tag_name(kids[0]), Some("b"));
        assert_eq!(doc.inner_html(kids[0]), "hi");
    }

    #[test]
    fn inner_html_write_multiple_and_empty() {
        let (doc, out) = run(
            "<div id='d'>old</div>\
             <script>document.getElementById('d').innerHTML='\\x3cp\\x3ea\\x3c/p\\x3e\\x3cp\\x3eb\\x3c/p\\x3e'</script>",
        );
        assert!(out.errors.is_empty(), "{:?}", out.errors);
        let d = find_id(&doc, "d");
        let kids: Vec<_> = doc
            .children(d)
            .into_iter()
            .filter(|&c| doc.tag_name(c).is_some())
            .collect();
        assert_eq!(kids.len(), 2);
        assert_eq!(doc.inner_html(kids[0]), "a");
        assert_eq!(doc.inner_html(kids[1]), "b");

        // emptying.
        let empty = log_of(
            "<div id='d'><span>x</span></div>\
             <script>var d=document.getElementById('d'); d.innerHTML='';\
             console.log(d.childElementCount)</script>",
        );
        assert_eq!(empty, "0");
    }

    #[test]
    fn inner_html_write_malformed_is_lenient() {
        let (doc, out) = run("<div id='d'></div>\
             <script>document.getElementById('d').innerHTML='\\x3cb\\x3eoops'</script>");
        assert!(out.errors.is_empty(), "{:?}", out.errors);
        let d = find_id(&doc, "d");
        let kids = doc.children(d);
        assert_eq!(kids.len(), 1);
        assert_eq!(doc.tag_name(kids[0]), Some("b"));
    }

    #[test]
    fn inner_html_inserted_script_inert() {
        let line = log_of(
            "<div id='d'></div>\
             <script>document.getElementById('d').innerHTML='\\x3cscript\\x3ewindow.X=1\\x3c/script\\x3e';\
             console.log(typeof window.X)</script>",
        );
        assert_eq!(line, "undefined");
    }

    #[test]
    fn insert_adjacent_html_positions() {
        let (doc, out) = run("<div id='d'><i id='mid'>m</i></div>\
             <script>var d=document.getElementById('d'), mid=document.getElementById('mid');\
             d.insertAdjacentHTML('afterbegin','\\x3ca\\x3eA\\x3c/a\\x3e');\
             d.insertAdjacentHTML('beforeend','\\x3cz\\x3eZ\\x3c/z\\x3e');\
             mid.insertAdjacentHTML('beforebegin','\\x3cbb\\x3eBB\\x3c/bb\\x3e');\
             mid.insertAdjacentHTML('afterend','\\x3cae\\x3eAE\\x3c/ae\\x3e');</script>");
        assert!(out.errors.is_empty(), "{:?}", out.errors);
        let d = find_id(&doc, "d");
        let tags: Vec<&str> = doc
            .children(d)
            .into_iter()
            .filter_map(|c| doc.tag_name(c))
            .collect();
        assert_eq!(tags, vec!["a", "bb", "i", "ae", "z"]);
    }

    /// E88-M6: a leading `<style>` survives fragment parsing (example.com
    /// inserts its stylesheet with `afterbegin`), and `document.head` exists.
    #[test]
    fn fragment_keeps_a_leading_style_and_document_head() {
        let line = log_of(
            "<div id='d'></div><script>var d=document.getElementById('d');\
             d.insertAdjacentHTML('afterbegin','\\x3cstyle\\x3ep{}\\x3c/style\\x3e\\x3cb\\x3eB\\x3c/b\\x3e');\
             d.innerHTML += '\\x3cmeta name=x\\x3e';\
             console.log(d.firstChild.tagName, d.childNodes.length, document.head.tagName)</script>",
        );
        assert_eq!(line, "STYLE 3 HEAD");
    }

    // --- E57-M2: node relations + adjacent insert ---

    #[test]
    fn node_contains_descendant_and_self() {
        let line = log_of(
            "<div id='a'><span id='b'></span></div>\
             <script>var a=document.getElementById('a'), b=document.getElementById('b');\
             console.log(a.contains(b), b.contains(a), a.contains(a))</script>",
        );
        assert_eq!(line, "true false true");
    }

    #[test]
    fn compare_document_position_contains_contained() {
        // a.compareDocumentPosition(b) has CONTAINED_BY (16);
        // b.compareDocumentPosition(a) has CONTAINS (8).
        let line = log_of(
            "<div id='a'><span id='b'></span></div>\
             <script>var a=document.getElementById('a'), b=document.getElementById('b');\
             console.log(!!(a.compareDocumentPosition(b) & 16), !!(b.compareDocumentPosition(a) & 8))</script>",
        );
        assert_eq!(line, "true true");
    }

    #[test]
    fn compare_document_position_order_and_disconnected() {
        // Siblings: first PRECEDING(2) the second; a detached element DISCONNECTED(1).
        let line = log_of(
            "<div id='p'><i id='x'></i><b id='y'></b></div>\
             <script>var x=document.getElementById('x'), y=document.getElementById('y');\
             var d=document.createElement('z');\
             console.log(!!(x.compareDocumentPosition(y) & 4), !!(y.compareDocumentPosition(x) & 2), !!(x.compareDocumentPosition(d) & 1))</script>",
        );
        assert_eq!(line, "true true true");
    }

    #[test]
    fn is_connected_attached_and_detached() {
        let line = log_of(
            "<div id='b'></div>\
             <script>var b=document.getElementById('b');\
             var d=document.createElement('x');\
             console.log(b.isConnected, d.isConnected)</script>",
        );
        assert_eq!(line, "true false");
    }

    #[test]
    fn get_elements_by_name_matches() {
        let line = log_of(
            "<form><input name='q'><input name='other'></form>\
             <script>console.log(document.getElementsByName('q').length)</script>",
        );
        assert_eq!(line, "1");
    }

    #[test]
    fn insert_adjacent_element_positions() {
        let (doc, out) = run("<div id='d'><i id='mid'>m</i></div>\
             <script>var d=document.getElementById('d'), mid=document.getElementById('mid');\
             var ab=document.createElement('ab'); d.insertAdjacentElement('afterbegin', ab);\
             var be=document.createElement('be'); d.insertAdjacentElement('beforeend', be);\
             var bb=document.createElement('bb'); mid.insertAdjacentElement('beforebegin', bb);\
             var ae=document.createElement('ae'); mid.insertAdjacentElement('afterend', ae);</script>");
        assert!(out.errors.is_empty(), "{:?}", out.errors);
        let d = find_id(&doc, "d");
        let tags: Vec<&str> = doc
            .children(d)
            .into_iter()
            .filter_map(|c| doc.tag_name(c))
            .collect();
        assert_eq!(tags, vec!["ab", "bb", "i", "ae", "be"]);
    }

    #[test]
    fn insert_adjacent_element_returns_inserted() {
        let line = log_of(
            "<div id='d'></div>\
             <script>var d=document.getElementById('d'), x=document.createElement('x');\
             var r=d.insertAdjacentElement('beforeend', x);\
             console.log(r===x, x.parentNode===d)</script>",
        );
        assert_eq!(line, "true true");
    }

    #[test]
    fn insert_adjacent_text_places_text() {
        let line = log_of(
            "<div id='d'><span>m</span></div>\
             <script>var d=document.getElementById('d');\
             d.insertAdjacentText('beforeend','hi');\
             console.log(d.textContent)</script>",
        );
        assert_eq!(line, "mhi");
    }

    #[test]
    fn clone_node_deep_and_shallow_detached() {
        let line = log_of(
            "<div id='d'><span>x</span></div>\
             <script>var d=document.getElementById('d');\
             var deep=d.cloneNode(true), shallow=d.cloneNode(false);\
             console.log(deep.parentNode===null, deep.innerHTML, shallow.childElementCount)</script>",
        );
        assert_eq!(line, "true <span>x</span> 0");
    }

    #[test]
    fn clone_node_distinct_ids() {
        // mutating the clone must not affect the original (independent NodeIds).
        // The clone is NOT attached (and its cloned id='d' would otherwise alias
        // the original under getElementById) so we read the original directly.
        let line = log_of(
            "<div id='d'><span>x</span></div>\
             <script>var d=document.getElementById('d');\
             var c=d.cloneNode(true); c.firstElementChild.textContent='changed';\
             console.log(d.innerHTML, c.innerHTML)</script>",
        );
        assert_eq!(line, "<span>x</span> <span>changed</span>");
    }

    #[test]
    fn remove_detaches_self() {
        let (doc, out) = run("<ul id='u'><li id='a'>a</li><li id='b'>b</li></ul>\
             <script>document.getElementById('a').remove()</script>");
        assert!(out.errors.is_empty(), "{:?}", out.errors);
        let u = find_id(&doc, "u");
        let kids: Vec<&str> = doc
            .children(u)
            .into_iter()
            .filter_map(|c| doc.tag_name(c))
            .collect();
        assert_eq!(kids, vec!["li"]);
        assert_eq!(doc.children(u).len(), 1);
    }

    #[test]
    fn element_navigation() {
        let line = log_of(
            "<ul id='u'>t<li id='a'>a</li><!--c--><li id='b'>b</li>t</ul>\
             <script>var u=document.getElementById('u');\
             var a=document.getElementById('a'), b=document.getElementById('b');\
             console.log(u.firstElementChild===a, u.lastElementChild===b,\
               a.nextElementSibling===b, b.previousElementSibling===a, u.childElementCount)</script>",
        );
        assert_eq!(line, "true true true true 2");
    }

    #[test]
    fn get_computed_style_cascaded_color_and_font_size() {
        let (_doc, out) = run_with_css(
            "<span id='b'>x</span>\
             <script>var s=getComputedStyle(document.getElementById('b'));\
             console.log(s.color, s.fontSize)</script>",
            "#b{color:red;font-size:20px}",
        );
        assert!(out.errors.is_empty(), "{:?}", out.errors);
        assert_eq!(out.console[0].text, "rgb(255, 0, 0) 20px");
    }

    #[test]
    fn get_computed_style_ua_defaults() {
        let (_doc, out) = run_with_css(
            "<p id='p'>x</p>\
             <script>var s=getComputedStyle(document.getElementById('p'));\
             console.log(s.fontSize, s.display, s.color)</script>",
            "",
        );
        assert!(out.errors.is_empty(), "{:?}", out.errors);
        assert_eq!(out.console[0].text, "16px block rgb(0, 0, 0)");
    }

    #[test]
    fn get_computed_style_get_property_value() {
        let (_doc, out) = run_with_css(
            "<span id='b'>x</span>\
             <script>var s=getComputedStyle(document.getElementById('b'));\
             console.log(s.getPropertyValue('color'), s.getPropertyValue('font-size'),\
               s.getPropertyValue('bogus')==='')</script>",
            "#b{color:#00ff00;font-size:18px}",
        );
        assert!(out.errors.is_empty(), "{:?}", out.errors);
        assert_eq!(out.console[0].text, "rgb(0, 255, 0) 18px true");
    }

    #[test]
    fn get_computed_style_inline_style_honored() {
        let (_doc, out) = run_with_css(
            "<div id='d'>x</div>\
             <script>var d=document.getElementById('d'); d.style.color='#00ff00';\
             console.log(getComputedStyle(d).color)</script>",
            "",
        );
        assert!(out.errors.is_empty(), "{:?}", out.errors);
        assert_eq!(out.console[0].text, "rgb(0, 255, 0)");
    }

    // --- E11-M3: getComputedStyle styled-tree memoization ---

    #[test]
    fn gcs_caches_styled_tree_without_mutation() {
        use crate::dom::computed::STYLE_TREE_REBUILDS;
        STYLE_TREE_REBUILDS.with(|c| c.set(0));
        let (_doc, out) = run_with_css(
            "<span id='b'>x</span>\
             <script>var e=document.getElementById('b');\
             [1,2,3,4,5].forEach(function(){getComputedStyle(e).color})</script>",
            "#b{color:red}",
        );
        assert!(out.errors.is_empty(), "{:?}", out.errors);
        // 5 calls, no mutation between → exactly one full rebuild.
        assert_eq!(STYLE_TREE_REBUILDS.with(|c| c.get()), 1);
    }

    #[test]
    fn gcs_rebuilds_after_mutation_and_reflects_it() {
        use crate::dom::computed::STYLE_TREE_REBUILDS;
        STYLE_TREE_REBUILDS.with(|c| c.set(0));
        let (_doc, out) = run_with_css(
            "<div id='d'>x</div>\
             <script>var d=document.getElementById('d');\
             console.log(getComputedStyle(d).color);\
             d.style.color='#00ff00';\
             console.log(getComputedStyle(d).color)</script>",
            "#d{color:red}",
        );
        assert!(out.errors.is_empty(), "{:?}", out.errors);
        // Pre-mutation rebuild + post-mutation rebuild = 2.
        assert_eq!(STYLE_TREE_REBUILDS.with(|c| c.get()), 2);
        assert_eq!(out.console[0].text, "rgb(255, 0, 0)");
        assert_eq!(out.console[1].text, "rgb(0, 255, 0)");
    }

    #[test]
    fn gcs_rebuilds_after_set_attribute() {
        use crate::dom::computed::STYLE_TREE_REBUILDS;
        STYLE_TREE_REBUILDS.with(|c| c.set(0));
        let (_doc, out) = run_with_css(
            "<div id='d'>x</div>\
             <script>var d=document.getElementById('d');\
             console.log(getComputedStyle(d).color);\
             d.setAttribute('class','hi');\
             console.log(getComputedStyle(d).color)</script>",
            ".hi{color:#0000ff}",
        );
        assert!(out.errors.is_empty(), "{:?}", out.errors);
        assert_eq!(STYLE_TREE_REBUILDS.with(|c| c.get()), 2);
        // Before: UA default black; after: the new class' blue.
        assert_eq!(out.console[0].text, "rgb(0, 0, 0)");
        assert_eq!(out.console[1].text, "rgb(0, 0, 255)");
    }

    #[test]
    fn gcs_rebuilds_after_structural_mutation() {
        // A structural mutation (appendChild) bumps the DOM version, so the cache
        // is invalidated and the appended element's style is correctly resolved.
        use crate::dom::computed::STYLE_TREE_REBUILDS;
        STYLE_TREE_REBUILDS.with(|c| c.set(0));
        let (_doc, out) = run_with_css(
            "<div id='d'></div>\
             <script>var d=document.getElementById('d');\
             getComputedStyle(d).color;\
             var p=document.createElement('p');\
             d.appendChild(p);\
             console.log(getComputedStyle(p).color)</script>",
            "p{color:#00ff00}",
        );
        assert!(out.errors.is_empty(), "{:?}", out.errors);
        // First gCS builds; appendChild bumps the version; second gCS rebuilds.
        assert_eq!(STYLE_TREE_REBUILDS.with(|c| c.get()), 2);
        assert_eq!(out.console[0].text, "rgb(0, 255, 0)");
    }

    #[test]
    fn get_computed_style_detached_is_empty() {
        let line = log_of(
            "<script>console.log(getComputedStyle(document.createElement('div')).display)</script>",
        );
        assert_eq!(line, ""); // E182-M2, as Chrome
    }

    // --- E8-M2: fetch() + synchronous XMLHttpRequest ---

    #[test]
    fn fetch_text_resolves_and_then_chain_drains() {
        // The .then chain drains through run_jobs before quiescence ends; the
        // final .then logs the fetched body.
        let lines = net_lines(
            "<script>fetch('data:text/plain,hello').then(r=>r.text())\
             .then(t=>{ console.log(t); });</script>",
        );
        assert_eq!(lines, vec!["hello"]);
    }

    #[test]
    fn fetch_ok_and_status_on_success() {
        let lines = net_lines(
            "<script>fetch('data:text/plain,hi').then(r=>{ console.log(r.ok, r.status); });</script>",
        );
        assert_eq!(lines, vec!["true 200"]);
    }

    #[test]
    fn fetch_json_parses_body() {
        // {"a":1} percent-encoded.
        let lines = net_lines(
            "<script>fetch('data:application/json,%7B%22a%22%3A1%7D').then(r=>r.json())\
             .then(j=>{ console.log(j.a); });</script>",
        );
        assert_eq!(lines, vec!["1"]);
    }

    #[test]
    fn fetch_json_malformed_rejects() {
        let lines = net_lines(
            "<script>fetch('data:application/json,not-json').then(r=>r.json())\
             .then(()=>{ console.log('no'); })\
             .catch(()=>{ console.log('caught'); });</script>",
        );
        assert_eq!(lines, vec!["caught"]);
    }

    #[test]
    fn fetch_missing_file_resolves_not_found() {
        // A missing file:// resolves (per spec, an HTTP-status-like error) with
        // ok=false / status 404, NOT a reject.
        let dir = temp_dir();
        let base = base_in(&dir);
        let missing = file_url_from_path(&dir.join("nope.txt")).unwrap();
        let html = format!(
            "<script>fetch('{}').then(r=>{{ console.log(r.ok, r.status); }})\
             .catch(()=>{{ console.log('rejected'); }});</script>",
            missing.as_str()
        );
        let (_doc, out) = run_with_loader(&html, &base, &RouterLoader::new());
        assert!(out.errors.is_empty(), "{:?}", out.errors);
        assert_eq!(out.console[0].text, "false 404");
    }

    #[test]
    fn fetch_unsupported_scheme_rejects() {
        // ftp:// → LoadError::UnsupportedScheme → the promise rejects (network
        // error per spec), a .catch runs.
        let lines = net_lines(
            "<script>fetch('ftp://x/y').then(()=>{ console.log('no'); })\
             .catch(()=>{ console.log('caught'); });</script>",
        );
        assert_eq!(lines, vec!["caught"]);
    }

    #[test]
    fn fetch_chain_mutates_dom() {
        // fetched HTML text sets innerHTML → the DOM reflects it before render.
        let base = Url::parse("file:///x/index.html").unwrap();
        let (doc, out) = run_with_loader(
            "<div id='out'></div>\
             <script>fetch('data:text/html,%3Cb%3Ehi%3C/b%3E').then(r=>r.text())\
             .then(t=>{ document.getElementById('out').innerHTML = t; });</script>",
            &base,
            &RouterLoader::new(),
        );
        assert!(out.errors.is_empty(), "{:?}", out.errors);
        let out_div = find_id(&doc, "out");
        let kids = doc.children(out_div);
        assert_eq!(kids.len(), 1);
        assert_eq!(doc.tag_name(kids[0]), Some("b"));
        assert_eq!(doc.inner_html(kids[0]), "hi");
    }

    #[test]
    fn fetch_headers_get_content_type() {
        let lines = net_lines(
            "<script>fetch('data:text/css,p%7B%7D').then(r=>{\
             console.log(r.headers.get('content-type'), r.headers.get('x-bogus')===null); });</script>",
        );
        assert_eq!(lines, vec!["text/css true"]);
    }

    #[test]
    fn xhr_sync_get_data_url() {
        let lines = net_lines(
            "<script>var x=new XMLHttpRequest(); x.open('GET','data:text/plain,xhrbody',false); x.send();\
             console.log(x.responseText, x.status, x.readyState);</script>",
        );
        assert_eq!(lines, vec!["xhrbody 200 4"]);
    }

    #[test]
    fn xhr_get_response_header() {
        let lines = net_lines(
            "<script>var x=new XMLHttpRequest(); x.open('GET','data:text/plain,z',false); x.send();\
             console.log(x.getResponseHeader('content-type'), x.getResponseHeader('x-bogus')===null);</script>",
        );
        assert_eq!(lines, vec!["text/plain true"]);
    }

    #[test]
    fn xhr_missing_file_is_lenient() {
        // A failed sync load → status 404, readyState 4, responseText "", NO
        // throw (the next line runs).
        let dir = temp_dir();
        let base = base_in(&dir);
        let missing = file_url_from_path(&dir.join("nope.txt")).unwrap();
        let html = format!(
            "<script>var x=new XMLHttpRequest(); x.open('GET','{}',false); x.send();\
             console.log(x.status, x.readyState, x.responseText==='');</script>",
            missing.as_str()
        );
        let (_doc, out) = run_with_loader(&html, &base, &RouterLoader::new());
        assert!(out.errors.is_empty(), "{:?}", out.errors);
        assert_eq!(out.console[0].text, "404 4 true");
    }

    #[test]
    fn no_fetch_page_round_trips_identically() {
        // Regression: a script-free page is reclaimed losslessly (the new
        // DomState fields + the loader pointer set/cleared do not perturb it).
        let html = "<html><head><title>t</title></head><body><p>hi</p></body></html>";
        let mut doc = starfish_html::parse(html);
        let before = doc.serialize(doc.root());
        let base = Url::parse("file:///x/index.html").unwrap();
        let _ = run_scripts(
            &mut doc,
            &base,
            &RouterLoader::new(),
            Rc::new(Vec::new()),
            800.0,
        );
        let after = doc.serialize(doc.root());
        assert_eq!(before, after);
    }

    #[test]
    fn loader_pointer_cleared_after_run() {
        // After run_scripts returns, a fresh run with a DIFFERENT loader must
        // observe its own loader (no stale pointer leaks across calls). Run a
        // data: fetch first (RouterLoader), then a second run with LocalLoader
        // where a data: fetch must FAIL (LocalLoader can't do data:) — proving
        // the second run sees its own loader, not the first's RouterLoader.
        let base = Url::parse("file:///x/index.html").unwrap();
        let first = run_with_loader(
            "<script>fetch('data:text/plain,a').then(r=>r.text()).then(t=>{console.log(t);});</script>",
            &base,
            &RouterLoader::new(),
        );
        assert_eq!(first.1.console[0].text, "a");
        // Second run: LocalLoader rejects data: (UnsupportedScheme) → .catch.
        let second = run_with_loader(
            "<script>fetch('data:text/plain,b').then(()=>{console.log('no');}).catch(()=>{console.log('caught');});</script>",
            &base,
            &LocalLoader,
        );
        assert_eq!(second.1.console[0].text, "caught");
    }

    // --- E8-M3: localStorage / sessionStorage ---

    #[test]
    fn storage_named_properties_and_quota() {
        // E124-M1: a key is a property unless the prototype has it; setItem
        // past 5 MiB throws a QuotaExceededError.
        assert_eq!(
            log_of(
                "<script>var s=localStorage;s.a='1';s.getItem='x';delete s.a;\
                 var big='x'.repeat(1<<20),e;try{for(var i=0;i<6;i++)s.setItem('b'+i,big)}catch(x){e=x}\
                 console.log(s instanceof Storage,typeof s.getItem,s.getItem('getItem'),'a' in s,\
                 Object.keys(s).length,e.name,e.code,e instanceof QuotaExceededError)</script>"
            ),
            "true function x false 5 QuotaExceededError 22 true"
        );
    }

    #[test]
    fn storage_set_get_roundtrip() {
        assert_eq!(
            log_of(
                "<script>localStorage.setItem('k','v'); console.log(localStorage.getItem('k'))</script>"
            ),
            "v"
        );
    }

    #[test]
    fn storage_missing_key_is_null() {
        assert_eq!(
            log_of("<script>console.log(localStorage.getItem('missing')===null)</script>"),
            "true"
        );
    }

    #[test]
    fn storage_length_and_key_ordering() {
        assert_eq!(
            log_of(
                "<script>localStorage.setItem('a','1'); localStorage.setItem('b','2');\
                 console.log(localStorage.length, localStorage.key(0), localStorage.key(1),\
                   localStorage.key(5)===null)</script>"
            ),
            "2 a b true"
        );
    }

    #[test]
    fn storage_remove_item() {
        assert_eq!(
            log_of(
                "<script>localStorage.setItem('k','v'); localStorage.removeItem('k');\
                 console.log(localStorage.getItem('k')===null, localStorage.length)</script>"
            ),
            "true 0"
        );
    }

    #[test]
    fn storage_clear() {
        assert_eq!(
            log_of(
                "<script>localStorage.setItem('a','1'); localStorage.setItem('b','2');\
                 localStorage.clear(); console.log(localStorage.length)</script>"
            ),
            "0"
        );
    }

    #[test]
    fn storage_setitem_coerces_non_strings() {
        assert_eq!(
            log_of(
                "<script>localStorage.setItem(1, true); console.log(localStorage.getItem('1'))</script>"
            ),
            "true"
        );
    }

    #[test]
    fn storage_session_independent_from_local() {
        assert_eq!(
            log_of(
                "<script>localStorage.setItem('k','L'); sessionStorage.setItem('k','S');\
                 console.log(localStorage.getItem('k'), sessionStorage.getItem('k'),\
                   sessionStorage.length, localStorage.length)</script>"
            ),
            "L S 1 1"
        );
    }

    #[test]
    fn storage_resets_per_render() {
        // A first run seeds the store; a SECOND run (fresh Context/DomState) must
        // see an empty store — no persistence across run_scripts calls.
        let _ = run("<script>localStorage.setItem('k','v')</script>");
        assert_eq!(
            log_of("<script>console.log(localStorage.length, localStorage.getItem('k')===null)</script>"),
            "0 true"
        );
    }

    // --- E33-M3: custom elements (define + connectedCallback upgrade) ---

    #[test]
    fn custom_elements_define_and_get() {
        // get returns the registered ctor (a function/object); unknown -> undefined.
        assert_eq!(
            log_of(
                "<script>customElements.define('x-a', class{});\
                 console.log(typeof customElements.get('x-a'),\
                   customElements.get('x-undef')===undefined)</script>"
            ),
            "function true"
        );
    }

    #[test]
    fn custom_elements_invalid_name_ignored() {
        // No dash -> not a valid custom element name -> refused, not registered.
        // E108-M2: and `whenDefined` returns a promise.
        assert_eq!(
            log_of(
                "<script>var e; try { customElements.define('nodash', class{}) } catch (x) { e = x.name }\
                 console.log(e, customElements.get('nodash')===undefined,\
                   customElements.whenDefined('x-y') instanceof Promise)</script>"
            ),
            "SyntaxError true true"
        );
    }

    #[test]
    fn custom_elements_upgrade_runs_connected_callback() {
        // An EXISTING <x-b> is upgraded at define time; its connectedCallback sets
        // an attribute, observable on the element after the run.
        let (doc, out) = run(
            "<body><x-b></x-b></body><script>\
customElements.define('x-b', class extends HTMLElement {\
  connectedCallback(){ this.setAttribute('data-up','1'); }\
});\
console.log(document.querySelector('x-b').getAttribute('data-up'));\
</script>",
        );
        assert!(out.errors.is_empty(), "errors: {:?}", out.errors);
        assert_eq!(out.console[0].text, "1");
        // DOM-level confirmation too.
        let xb = find_id_by_tag(&doc, "x-b");
        assert_eq!(doc.get_attribute(xb, "data-up"), Some("1"));
    }

    #[test]
    fn custom_elements_upgrade_attaches_shadow_paragraph() {
        // The roadmap example: <my-box> upgraded, connectedCallback attaches an
        // open shadow root and sets its innerHTML to a green <p>upgraded</p>.
        // Render-level option chosen: DOM-level assertion that after the script,
        // my-box has a shadow root whose subtree serializes the <p>upgraded</p>
        // (a full paint snapshot would be heavy; the shadow subtree is the
        // load-bearing render input).
        let (doc, out) = run(
            "<body><my-box></my-box></body><script>\
customElements.define('my-box', class extends HTMLElement {\
  connectedCallback(){ const r=this.attachShadow({mode:'open'});\
    r.innerHTML='<p style=\"color:green\">upgraded</p>'; }\
});\
</script>",
        );
        assert!(out.errors.is_empty(), "errors: {:?}", out.errors);
        let host = find_id_by_tag(&doc, "my-box");
        let sr = doc.shadow_root(host).expect("my-box has a shadow root");
        let html = doc.inner_html(sr);
        assert!(html.contains("upgraded"), "shadow html: {html}");
        assert!(html.contains("color:green"), "shadow html: {html}");
        // and the subtree actually contains a <p> element.
        let mut stack = vec![sr];
        let mut found_p = false;
        while let Some(n) = stack.pop() {
            if doc.tag_name(n) == Some("p") {
                found_p = true;
            }
            for c in doc.children(n) {
                stack.push(c);
            }
        }
        assert!(found_p, "shadow subtree has a <p>");
    }

    // --- E57-M1: custom-element reactions (observedAttributes / lifecycle) ---

    #[test]
    fn custom_elements_observed_attribute_on_upgrade() {
        // On upgrade, attributeChangedCallback('x', null, '1') fires for the
        // present observed attr, BEFORE connectedCallback.
        let lines = lines_of(
            "<body><my-el x=\"1\"></my-el></body><script>\
customElements.define('my-el', class extends HTMLElement {\
  static get observedAttributes(){ return ['x']; }\
  attributeChangedCallback(n,o,v){ console.log('ac', n, o, v); }\
  connectedCallback(){ console.log('connected'); }\
});\
</script>",
        );
        assert_eq!(lines, vec!["ac x null 1", "connected"]);
    }

    #[test]
    fn custom_elements_attribute_changed_on_set_attribute() {
        // After upgrade, setAttribute on an observed attr fires
        // attributeChangedCallback(old, new); a non-observed attr does not.
        let lines = lines_of(
            "<body><my-el x=\"1\"></my-el></body><script>\
customElements.define('my-el', class extends HTMLElement {\
  static get observedAttributes(){ return ['x']; }\
  attributeChangedCallback(n,o,v){ console.log('ac', n, o, v); }\
});\
var el=document.querySelector('my-el');\
el.setAttribute('x','2');\
el.setAttribute('y','9');\
el.removeAttribute('x');\
</script>",
        );
        assert_eq!(
            lines,
            vec!["ac x null 1", "ac x 1 2", "ac x 2 null"]
        );
    }

    #[test]
    fn custom_elements_disconnected_callback_on_remove() {
        // Removing an upgraded element fires disconnectedCallback.
        let lines = lines_of(
            "<body><my-el></my-el></body><script>\
customElements.define('my-el', class extends HTMLElement {\
  disconnectedCallback(){ console.log('disconnected'); }\
});\
var el=document.querySelector('my-el');\
el.remove();\
</script>",
        );
        assert_eq!(lines, vec!["disconnected"]);
    }

    #[test]
    fn upgrade_order_queue_and_moves() {
        // Connected by innerHTML: constructed first; a move is disconnected +
        // connected; a removed tree tells the elements inside.
        assert_eq!(
            lines_of(
                "<body><div id=a></div><div id=b></div><script>\
                 class X extends HTMLElement { constructor(){ super(); console.log('new'); }\
                   static get observedAttributes(){ return ['x']; }\
                   connectedCallback(){ console.log('in', this.parentNode.id); }\
                   disconnectedCallback(){ console.log('out'); }\
                   attributeChangedCallback(...a){ console.log(a.join()); } }\
                 customElements.define('x-a', X);\
                 a.innerHTML='<p><x-a x=1></x-a></p>'; var e=a.querySelector('x-a');\
                 console.log(e instanceof X); b.append(e); b.innerHTML='';\
                 e.cloneNode();</script>"
            ),
            vec!["new", "x,,1,", "in", "true", "out", "in b", "out", "new", "x,,1,"]
        );
    }

    #[test]
    fn customized_built_ins_and_errors() {
        assert_eq!(
            log_of(
                "<body><button is=x-b></button><script>\
                 class B extends HTMLButtonElement {}\
                 customElements.define('x-b', B, {extends:'button'});\
                 var c=document.createElement('button',{is:'x-b'}), r=[c instanceof B,\
                   document.querySelector('button') instanceof B, new B().localName];\
                 class Bad extends HTMLButtonElement {} customElements.define('x-c', Bad);\
                 for (const f of [()=>new Bad(), ()=>customElements.define('x-b', class{}),\
                   ()=>customElements.define('x-d', B),\
                   ()=>customElements.define('x-e', class{}, {extends:'x-b'})])\
                   try { f(); r.push('no error'); } catch (e) { r.push(e.name); }\
                 console.log(r.join())</script>"
            ),
            "true,true,button,TypeError,NotSupportedError,NotSupportedError,NotSupportedError"
        );
    }

    // E144-M3: attribute nodes are live, one for each attribute.
    #[test]
    fn attribute_nodes_and_named_node_map() {
        assert_eq!(
            log_of(
                "<body><p id=p title=a></p><script>\
                 var m=p.attributes, t=m.getNamedItem('title');\
                 var r=[m===p.attributes, t===m.title, m.length];\
                 t.value='b'; r.push(p.title); p.title='c'; r.push(t.value, m[1].ownerElement===p);\
                 var n=document.createAttribute('LANG'); n.value='en'; p.setAttributeNode(n);\
                 r.push(p.lang, p.removeAttributeNode(t)===t, t.ownerElement, t.value);\
                 r.push(Object.keys(m).join('+'));\
                 try { document.createElement('i').setAttributeNode(n); }\
                 catch (e) { r.push(e.name); }\
                 console.log(r.join())</script>"
            ),
            "true,true,2,b,c,true,en,true,,c,0+1,InUseAttributeError"
        );
    }

    /// Milliseconds `js` takes in a page with `body`; the best of three.
    fn best_ms(body: &str, js: &str) -> f64 {
        let page = format!(
            "{body}<script>var best=1e9; for (let k=0; k<3; k++) {{ const t=Date.now(); {js};\
             best=Math.min(best, Date.now()-t); }} console.log(best)</script>"
        );
        log_of(&page).parse().unwrap()
    }

    // E144-M9: `map[i]` takes the same time whatever the number of attributes is.
    #[test]
    fn a_loop_over_attributes_is_linear() {
        let page = |n: usize| {
            let attrs: String = (0..n).map(|i| format!(" a{i}=v")).collect();
            format!("<p id=p{attrs}></p>")
        };
        let js = "const m=document.getElementById('p').attributes; let s=0;\
                  for (let k=0; k<8000; k++) s+=m[k%m.length].value.length";
        let (few, many) = (best_ms(&page(8), js), best_ms(&page(800), js));
        assert!(many <= 8.0 * few.max(5.0), "8 attributes: {few} ms, 800: {many} ms");
    }

    // E144-M9: the map follows each way to change an attribute.
    #[test]
    fn the_map_held_by_a_script_is_live() {
        assert_eq!(
            log_of(
                "<p id=p a=1 b=2 c=3></p><script>\
                 var p=document.getElementById('p'), m=p.attributes, r=[], b=m.b;\
                 var show=()=>r.push(Object.keys(m).map(i=>m[i].name+m[i].value).join('+'));\
                 p.removeAttribute('b'); r.push(m[2].name, b.ownerElement, 'b' in m);\
                 p.className='x'; p.dataset.q='7'; p.style.color='red';\
                 p.setAttribute('a','9'); show();\
                 var n=document.createAttribute('c'); n.value='4'; p.setAttributeNode(n);\
                 r.push(m.c===n, m[2]===n, m.a.value);\
                 p.toggleAttribute('hidden'); m.removeNamedItem('a');\
                 r.push(m.length, m.hidden.name, m[1]===n, Object.getOwnPropertyNames(m).length);\
                 console.log(r.join())</script>"
            ),
            "c,,false,idp+a9+c3+classx+data-q7+stylecolor: red;,true,true,9,6,hidden,true,12"
        );
    }

    // E144-M11: a script that appends to an element by its id as a global.
    #[test]
    fn a_global_name_is_not_looked_up_in_the_whole_document_again() {
        let js = "for (let i=0; i<200; i++) { here.append('x'); window.missing; }";
        let small = best_ms("<div id=here></div>", js);
        let large = best_ms(&format!("<div id=here></div>{}", "<i></i>".repeat(30_000)), js);
        assert!(large <= 20.0 * small.max(5.0), "small: {small} ms, large: {large} ms");
    }

    // E144-M11: names come and go.
    #[test]
    fn global_names_follow_the_document() {
        assert_eq!(
            log_of(
                "<body><i id=one></i><script>var r=[], has=(k)=>r.push(k in window);\
                 var e=document.createElement('i');\
                 has('two'); e.id='two'; has('two'); document.body.append(e); r.push(two===e);\
                 e.id='three'; has('two'); r.push(three===e); one.id='three'; r.push(three.length);\
                 e.remove(); r.push(three.id);\
                 document.body.insertAdjacentHTML('beforeend','<img name=pic>');\
                 r.push(pic.localName); document.querySelector('img').removeAttribute('name');\
                 has('pic');\
                 console.log(r.join())</script>"
            ),
            "false,false,true,false,true,2,three,img,false"
        );
    }

    // E144-M13: going back and forth for ever lets the timers run.
    #[test]
    fn traversals_do_not_starve_the_timers() {
        assert_eq!(
            log_of(
                "<script>var n=0; onpopstate=()=>{ n++%2 ? history.back() : history.forward(); };\
                 history.pushState(1,'','#1'); history.pushState(2,'','#2'); history.back();\
                 setTimeout(()=>{ onpopstate=null; console.log('timer', n > 5); }, 30);</script>"
            ),
            "timer true"
        );
    }

    // E144-M4: a stream through a transform into a sink, and a body as a stream.
    #[test]
    fn streams_pipe_and_response_bodies() {
        assert_eq!(
            lines_of(
                "<script>(async()=>{\
                 var seen=[], src=new ReadableStream({\
                   start(c){ [1,2,3].forEach(n=>c.enqueue(n)); c.close(); }});\
                 await src.pipeThrough(new TransformStream({transform(n,c){ c.enqueue(n*2); }}))\
                   .pipeTo(new WritableStream({write(n){ seen.push(n); }}));\
                 console.log(seen.join());\
                 var r=new Response('h\\u00e9'), t='';\
                 for await (const s of r.clone().body.pipeThrough(new TextDecoderStream())) t+=s;\
                 console.log(t, r.bodyUsed, await r.text(), r.bodyUsed);\
                 var own=new Response(new ReadableStream({\
                   start(c){ c.enqueue(new Uint8Array([79,75])); c.close(); }}));\
                 console.log(await own.text());\
                 var m=new MessageChannel(), s=ReadableStream.from(['x']);\
                 m.port1.onmessage=async(e)=>console.log((await e.data.getReader().read()).value);\
                 m.port2.postMessage(s,[s]); console.log(s.locked);\
                 })()</script>"
            ),
            vec!["2,4,6", "h\u{e9} false h\u{e9} true", "OK", "true", "x"]
        );
    }

    // E144-M5: files and the submitter in a FormData, and in its body.
    #[test]
    fn form_data_with_files_and_a_submitter() {
        assert_eq!(
            lines_of(
                "<form id=f><input name=a value=1><fieldset disabled><input name=no></fieldset>\
                 <button id=b name=go value=yes></button><input type=file name=up></form>\
                 <script>(async()=>{\
                 var show=([k,v])=>k+'='+(v.name===undefined?v:'file '+v.size);\
                 console.log([...new FormData(f, b)].map(show).join());\
                 var d=new FormData(), bytes=new Uint8Array([0,255,10]);\
                 d.append('x', new Blob([bytes],{type:'t/y'}), 'n.bin'); d.set('y', 2);\
                 var e=await new Response(d).formData(), g=e.get('x');\
                 var got=new Uint8Array(await g.arrayBuffer());\
                 console.log(g instanceof File, g.name, g.type, got.join(), e.get('y'));\
                 try { structuredClone(d); } catch (x) { console.log(x.name, FormData.length); }\
                 })()</script>"
            ),
            vec!["a=1,go=yes,up=file 0", "true n.bin t/y 0,255,10 2", "DataCloneError 0"]
        );
    }

    // E144-M3: `dataset` takes new names; `outerHTML` can be set.
    #[test]
    fn dataset_is_live_and_outer_html_replaces() {
        assert_eq!(
            log_of(
                "<body><p id=p data-a-b=1></p><script>\
                 var d=p.dataset; d.newKey='x'; delete d.aB; p.setAttribute('data-z','q');\
                 var r=[p.getAttribute('data-new-key'), p.hasAttribute('data-a-b')];\
                 r.push(Object.keys(d).join('+'), 'z' in d);\
                 try { d['a-b']=1; } catch (e) { r.push(e.name); }\
                 var o=p; p.outerHTML='<b id=q>1</b>2'; r.push(o.isConnected, q.nextSibling.data);\
                 console.log(r.join())</script>"
            ),
            "x,false,newKey+z,true,SyntaxError,false,2"
        );
    }

    // E144-M6: `window[name]` finds images and forms by name, too.
    #[test]
    fn named_window_properties() {
        assert_eq!(
            log_of(
                "<body><img name=pic><i id=two></i><form name=two></form><script>\
                 var o=Object.getPrototypeOf(Window.prototype);\
                 var d=Object.getOwnPropertyDescriptor(o,'pic');\
                 console.log(window.pic===document.images[0], two.length, 'nope' in window,\
                   d.value===pic, d.enumerable)</script>"
            ),
            "true 2 false true false"
        );
    }

    // E144-M7: without an embedder the page goes back and forward by itself.
    #[test]
    fn history_back_in_a_page_that_runs_to_its_end() {
        assert_eq!(
            lines_of(
                "<script>var e=[], to=(s,u)=>{\
                   try { history.pushState(s,'',u); } catch (x) { e.push(x.name); } };\
                 to(1,'http://other.test/'); to(()=>1); console.log(e.join());\
                 onpopstate=(e)=>{ console.log(e.state, location.hash, history.length);\
                   if (e.state===1) history.forward(); };\
                 to(1,'#a'); to(2,'#b'); history.back();</script>"
            ),
            vec!["SecurityError,DataCloneError", "1 #a 3", "2 #b 3"]
        );
    }

    // --- E52-M1: document.styleSheets + CSSStyleSheet.cssRules (read-only) ---

    /// Run a script with author CSS available, asserting no errors and returning
    /// the joined console output (one string).
    fn css_log(css: &str, script: &str) -> String {
        // E108-M3: the sheets scripts see are the document's.
        let (_doc, out) = run(&format!("<style>{css}</style><script>{script}</script>"));
        assert!(out.errors.is_empty(), "script errors: {:?}", out.errors);
        assert!(!out.console.is_empty(), "no console output");
        out.console
            .iter()
            .map(|m| m.text.clone())
            .collect::<Vec<_>>()
            .join("|")
    }

    #[test]
    fn cssom_style_sheets_and_rules_shape() {
        // One author sheet with two rules; styleSheets is a non-empty array-like,
        // and the sheet's cssRules has both rules.
        let out = css_log(
            "p{color:red} .x{font-size:12px}",
            "console.log(document.styleSheets.length>=1, \
             document.styleSheets[0].cssRules.length)",
        );
        assert_eq!(out, "true 2");
    }

    #[test]
    fn cssom_selector_text() {
        // selectorText reconstructs the common tag/class forms.
        let out = css_log(
            "p{color:red} .x{font-size:12px}",
            "var r=document.styleSheets[0].cssRules;\
             console.log(r[0].selectorText, r[1].selectorText)",
        );
        assert_eq!(out, "p .x");
    }

    #[test]
    fn cssom_style_css_text() {
        // style.cssText serializes the declaration block (name: value).
        let out = css_log(
            "p{color:red} .x{font-size:12px}",
            "var s=document.styleSheets[0].cssRules[0].style.cssText;\
             console.log(s.indexOf('color')>=0, s.indexOf('red')>=0)",
        );
        assert_eq!(out, "true true");
    }

    #[test]
    fn cssom_rule_css_text() {
        // cssText contains the selector + declaration.
        let out = css_log(
            "p{color:red} .x{font-size:12px}",
            "var t=document.styleSheets[0].cssRules[0].cssText;\
             console.log(t.indexOf('p')>=0, t.indexOf('color')>=0, t.indexOf('red')>=0)",
        );
        assert_eq!(out, "true true true");
    }

    #[test]
    fn cssom_rules_alias() {
        // `.rules` is an alias of `.cssRules`.
        let out = css_log(
            "p{color:red}",
            "console.log(document.styleSheets[0].rules.length)",
        );
        assert_eq!(out, "1");
    }

    #[test]
    fn cssom_empty_when_no_author_css() {
        // No author sheets -> empty styleSheets array (additive, inert).
        assert_eq!(
            log_of("<script>console.log(document.styleSheets.length)</script>"),
            "0"
        );
    }

    // --- E52-M2: NodeIterator / TreeWalker ---

    #[test]
    fn traversal_node_filter_constants() {
        // The exposed SHOW_*/FILTER_* constants have the spec bit values.
        assert_eq!(
            log_of(
                "<script>console.log(NodeFilter.SHOW_ELEMENT, NodeFilter.SHOW_TEXT, \
                 NodeFilter.SHOW_COMMENT, NodeFilter.FILTER_SKIP)</script>"
            ),
            "1 4 128 3"
        );
    }

    // The traversal subject lives in a dedicated `<div id=t>` so the inline
    // `<script>` (which the HTML parser places in `<body>`) is outside the walk.

    #[test]
    fn tree_walker_show_element_skips_text() {
        // SHOW_ELEMENT walks only the element children (P, SPAN), not the text.
        assert_eq!(
            log_of(
                "<div id=t><p>a</p><span>b</span>text</div>\
                 <script>var w=document.createTreeWalker(document.getElementById('t'),\
                 NodeFilter.SHOW_ELEMENT);\
                 var names=[];var n;while(n=w.nextNode())names.push(n.nodeName);\
                 console.log(names.join(','))</script>"
            ),
            "P,SPAN"
        );
    }

    #[test]
    fn tree_walker_reject_prunes_and_collections_are_live() {
        // E123-M2: a rejected node's subtree is not walked (a skipped one's is);
        // E123-M1: `getElementsByClassName` sees a class added later.
        assert_eq!(
            log_of(
                "<div id=t><p class=r><b>x</b></p><i><u>y</u></i></div>\
                 <script>var w=document.createTreeWalker(document.getElementById('t'),\
                 NodeFilter.SHOW_ELEMENT,function(n){return n.className=='r'?2:n.localName=='i'?3:1});\
                 var names=[];var n;while(n=w.nextNode())names.push(n.nodeName);\
                 var c=document.getElementsByClassName('k'),before=c.length;\
                 document.querySelector('b').className='k';\
                 console.log(names.join(','),before,c.length,c instanceof HTMLCollection,w.root.id)</script>"
            ),
            "U 0 1 true t"
        );
    }

    #[test]
    fn node_iterator_show_text_only_text_nodes() {
        // SHOW_TEXT yields only the text nodes, in document order.
        assert_eq!(
            log_of(
                "<div id=t><p>a</p><span>b</span>text</div>\
                 <script>var it=document.createNodeIterator(document.getElementById('t'),\
                 NodeFilter.SHOW_TEXT);\
                 var out=[];var n;while(n=it.nextNode())out.push(n.textContent);\
                 console.log(out.join(','))</script>"
            ),
            "a,b,text"
        );
    }

    #[test]
    fn tree_walker_filter_function_skip() {
        // A filter function returning FILTER_SKIP for <span> excludes it.
        assert_eq!(
            log_of(
                "<div id=t><p>a</p><span>b</span><i>c</i></div>\
                 <script>var w=document.createTreeWalker(document.getElementById('t'),\
                 NodeFilter.SHOW_ELEMENT,\
                 function(n){return n.nodeName==='SPAN'?NodeFilter.FILTER_SKIP:NodeFilter.FILTER_ACCEPT;});\
                 var names=[];var n;while(n=w.nextNode())names.push(n.nodeName);\
                 console.log(names.join(','))</script>"
            ),
            "P,I"
        );
    }

    #[test]
    fn node_iterator_accept_node_object_filter() {
        // An object filter with acceptNode is honored like a function filter.
        assert_eq!(
            log_of(
                "<div id=t><p>a</p><span>b</span></div>\
                 <script>var f={acceptNode:function(n){return n.nodeName==='P'?\
                 NodeFilter.FILTER_ACCEPT:NodeFilter.FILTER_SKIP;}};\
                 var it=document.createNodeIterator(document.getElementById('t'),\
                 NodeFilter.SHOW_ELEMENT,f);\
                 var names=[];var n;while(n=it.nextNode())names.push(n.nodeName);\
                 console.log(names.join(','))</script>"
            ),
            "P"
        );
    }

    #[test]
    fn node_iterator_previous_node_round_trips() {
        // After walking forward, previousNode steps back through the same order.
        assert_eq!(
            log_of(
                "<div id=t><p>a</p><span>b</span></div>\
                 <script>var it=document.createNodeIterator(document.getElementById('t'),\
                 NodeFilter.SHOW_ELEMENT);\
                 it.nextNode();it.nextNode();\
                 console.log(it.previousNode().nodeName)</script>"
            ),
            "P"
        );
    }

    #[test]
    fn tree_walker_navigation_methods() {
        // firstChild/nextSibling/parentNode move currentNode within the filtered view.
        assert_eq!(
            log_of(
                "<div id=t><p>a</p><span>b</span></div>\
                 <script>var w=document.createTreeWalker(document.getElementById('t'),\
                 NodeFilter.SHOW_ELEMENT);\
                 var a=w.firstChild().nodeName;\
                 var b=w.nextSibling().nodeName;\
                 var c=w.parentNode().nodeName;\
                 console.log(a,b,c,w.currentNode.nodeName)</script>"
            ),
            "P SPAN DIV DIV"
        );
    }

    #[test]
    fn tree_walker_show_all_walks_every_node() {
        // SHOW_ALL (default whatToShow) descends into elements and text.
        assert_eq!(
            log_of(
                "<div id=t><p>a</p></div>\
                 <script>var w=document.createTreeWalker(document.getElementById('t'));\
                 var t=[];var n;while(n=w.nextNode())t.push(n.nodeName);\
                 console.log(t.join(','))</script>"
            ),
            "P,#text"
        );
    }

    // --- E57-M3: Range ---

    #[test]
    fn range_select_node_contents_to_string() {
        // selectNodeContents over <div id=d>a<span>b</span>c</div> → "abc",
        // not collapsed, common ancestor is d.
        assert_eq!(
            log_of(
                "<div id=d>a<span>b</span>c</div>\
                 <script>var d=document.getElementById('d');\
                 var r=document.createRange();r.selectNodeContents(d);\
                 console.log(r.toString(),r.collapsed,r.commonAncestorContainer===d)</script>"
            ),
            "abc false true"
        );
    }

    #[test]
    fn range_delete_contents_empties_container() {
        // deleteContents over d's contents removes the ranged children.
        assert_eq!(
            log_of(
                "<div id=d>a<span>b</span>c</div>\
                 <script>var d=document.getElementById('d');\
                 var r=document.createRange();r.selectNodeContents(d);r.deleteContents();\
                 console.log(d.childNodes.length, d.textContent)</script>"
            ),
            "0 "
        );
    }

    #[test]
    fn range_clone_contents_leaves_source_intact() {
        // cloneContents returns a fragment whose text is "abc"; d is unchanged.
        assert_eq!(
            log_of(
                "<div id=d>a<span>b</span>c</div>\
                 <script>var d=document.getElementById('d');\
                 var r=document.createRange();r.selectNodeContents(d);\
                 var f=r.cloneContents();\
                 console.log(f.textContent, d.textContent)</script>"
            ),
            "abc abc"
        );
    }

    #[test]
    fn range_extract_contents_returns_and_empties() {
        // extractContents returns the content AND empties d.
        assert_eq!(
            log_of(
                "<div id=d>a<span>b</span>c</div>\
                 <script>var d=document.getElementById('d');\
                 var r=document.createRange();r.selectNodeContents(d);\
                 var f=r.extractContents();\
                 console.log(f.textContent, d.textContent, d.childNodes.length)</script>"
            ),
            "abc  0"
        );
    }

    #[test]
    fn range_select_node_brackets_node() {
        // selectNode(span) → start/end in span's parent (d) bracketing span;
        // toString is the span's text, commonAncestor is d.
        assert_eq!(
            log_of(
                "<div id=d>a<span>b</span>c</div>\
                 <script>var d=document.getElementById('d');\
                 var s=d.querySelector('span');\
                 var r=document.createRange();r.selectNode(s);\
                 console.log(r.toString(),r.startContainer===d,r.startOffset,r.endOffset)</script>"
            ),
            "b true 1 2"
        );
    }

    #[test]
    fn range_collapse_makes_collapsed() {
        // collapse(true) collapses onto the start; collapsed becomes true.
        assert_eq!(
            log_of(
                "<div id=d>a<span>b</span>c</div>\
                 <script>var d=document.getElementById('d');\
                 var r=document.createRange();r.selectNodeContents(d);\
                 r.collapse(true);\
                 console.log(r.collapsed, r.endOffset)</script>"
            ),
            "true 0"
        );
    }

    #[test]
    fn range_set_start_end_partial() {
        // setStart/setEnd at child indices select a sub-slice; toString covers it.
        assert_eq!(
            log_of(
                "<div id=d>a<span>b</span>c</div>\
                 <script>var d=document.getElementById('d');\
                 var r=document.createRange();r.setStart(d,1);r.setEnd(d,2);\
                 console.log(r.toString())</script>"
            ),
            "b"
        );
    }

    // --- E52-M3: DOMParser / XMLSerializer ---

    #[test]
    fn dom_parser_query_selector() {
        // parseFromString builds a queryable tree: querySelector finds the <p>.
        assert_eq!(
            log_of(
                "<script>var d=new DOMParser().parseFromString(\
                 '<body><p id=x>hi</p></body>','text/html');\
                 var p=d.querySelector('p');\
                 console.log(p.id, p.textContent)</script>"
            ),
            "x hi"
        );
    }

    #[test]
    fn dom_parser_get_element_by_id() {
        // getElementById scopes to the parsed subtree.
        assert_eq!(
            log_of(
                "<script>var d=new DOMParser().parseFromString(\
                 '<body><p id=x>hi</p></body>','text/html');\
                 console.log(d.getElementById('x').textContent)</script>"
            ),
            "hi"
        );
    }

    #[test]
    fn dom_parser_body_accessor() {
        // The returned root is the imported <html>, so `.body` finds the body.
        assert_eq!(
            log_of(
                "<script>var d=new DOMParser().parseFromString(\
                 '<body><p id=x>hi</p></body>','text/html');\
                 console.log(d.body.nodeName, d.querySelectorAll('p').length)</script>"
            ),
            "BODY 1"
        );
    }

    #[test]
    fn dom_parser_does_not_affect_main_render() {
        // The parsed subtree is detached: it must not be reachable from the
        // rendered tree (walking from the arena root reaches only attached nodes;
        // string-matching the serialization would falsely match the script source).
        let (doc, out) = run(
            "<div id=keep>real</div>\
             <script>new DOMParser().parseFromString(\
             '<body><p id=ghost>boo</p></body>','text/html')</script>",
        );
        assert!(out.errors.is_empty(), "script errors: {:?}", out.errors);
        // No element carrying id="ghost" is reachable from the document root.
        let mut stack = vec![doc.root()];
        let mut leaked = false;
        while let Some(id) = stack.pop() {
            if doc.get_attribute(id, "id") == Some("ghost") {
                leaked = true;
            }
            for c in doc.children(id) {
                stack.push(c);
            }
        }
        assert!(!leaked, "parsed subtree leaked into the rendered tree");
    }

    #[test]
    fn xml_serializer_round_trips_element() {
        // serializeToString reuses outerHTML to emit an element's markup.
        let line = log_of(
            "<div id=t><p id=x>hi</p></div>\
             <script>var p=document.getElementById('x');\
             console.log(new XMLSerializer().serializeToString(p))</script>",
        );
        assert!(line.contains("<p"), "missing open tag: {line}");
        assert!(line.contains("id=\"x\""), "missing id attr: {line}");
        assert!(line.contains("hi"), "missing text: {line}");
    }

    #[test]
    fn xml_serializer_serializes_parsed_node() {
        // Serialize a node obtained from DOMParser (round-trip through both APIs).
        let line = log_of(
            "<script>var d=new DOMParser().parseFromString(\
             '<body><p id=x>hi</p></body>','text/html');\
             console.log(new XMLSerializer().serializeToString(d.querySelector('p')))</script>",
        );
        assert!(line.contains("<p"), "missing open tag: {line}");
        assert!(line.contains("id=\"x\""), "missing id attr: {line}");
        assert!(line.contains("hi"), "missing text: {line}");
    }

    // --- E8-M3: JSON (Boa built-in, confirm only) ---

    #[test]
    fn json_stringify_object_and_array() {
        assert_eq!(
            log_of("<script>console.log(JSON.stringify({a:1,b:[2,3]}))</script>"),
            r#"{"a":1,"b":[2,3]}"#
        );
    }

    #[test]
    fn json_parse_roundtrip() {
        assert_eq!(
            log_of(
                "<script>var o={x:[1,2],y:'s'};\
                 console.log(JSON.stringify(JSON.parse(JSON.stringify(o))))</script>"
            ),
            r#"{"x":[1,2],"y":"s"}"#
        );
    }

    // --- E8-M3: dataset ---

    #[test]
    fn dataset_read_camel_case() {
        assert_eq!(
            log_of(
                "<div id='d' data-foo-bar='hello' data-x='1'></div>\
                 <script>var d=document.getElementById('d');\
                 console.log(d.dataset.fooBar, d.dataset.x)</script>"
            ),
            "hello 1"
        );
    }

    #[test]
    fn dataset_write_existing_key() {
        let (doc, out) = run("<div id='d' data-foo-bar='x'></div>\
             <script>document.getElementById('d').dataset.fooBar='changed'</script>");
        assert!(out.errors.is_empty(), "{:?}", out.errors);
        let d = find_id(&doc, "d");
        assert_eq!(doc.get_attribute(d, "data-foo-bar"), Some("changed"));
    }

    #[test]
    fn dataset_adds_a_key() {
        let (doc, out) = run("<div id='d'></div>\
             <script>document.getElementById('d').dataset.newKey='y'</script>");
        assert!(out.errors.is_empty(), "{:?}", out.errors);
        let d = find_id(&doc, "d");
        assert_eq!(doc.get_attribute(d, "data-new-key"), Some("y"));
    }

    #[test]
    fn dataset_only_data_attrs_surface() {
        assert_eq!(
            log_of(
                "<div id='d' class='c' data-z='9'></div>\
                 <script>var d=document.getElementById('d');\
                 console.log(d.dataset.z, typeof d.dataset.class)</script>"
            ),
            "9 undefined"
        );
    }

    // --- E8-M3: URL ---

    #[test]
    fn url_component_accessors() {
        assert_eq!(
            log_of(
                "<script>var u=new URL('https://a.com:8080/p/q?x=1&y=2#h');\
                 console.log(u.protocol, u.hostname, u.port, u.pathname, u.search, u.hash)</script>"
            ),
            "https: a.com 8080 /p/q ?x=1&y=2 #h"
        );
    }

    #[test]
    fn url_host_origin_href() {
        assert_eq!(
            log_of(
                "<script>var u=new URL('https://a.com:8080/p/q?x=1&y=2#h');\
                 console.log(u.host, u.origin, u.href)</script>"
            ),
            "a.com:8080 https://a.com:8080 https://a.com:8080/p/q?x=1&y=2#h"
        );
    }

    #[test]
    fn url_base_join() {
        assert_eq!(
            log_of("<script>console.log(new URL('/rel', 'https://a.com/base/').href)</script>"),
            "https://a.com/rel"
        );
    }

    #[test]
    fn url_invalid_throws() {
        assert_eq!(
            log_of(
                "<script>try { new URL('not a url'); } catch(e){ console.log('caught') }</script>"
            ),
            "caught"
        );
    }

    #[test]
    fn url_search_params_from_url() {
        assert_eq!(
            log_of(
                "<script>var u=new URL('https://a.com/?x=1&y=2');\
                 console.log(u.searchParams.get('x'), u.searchParams.get('y'))</script>"
            ),
            "1 2"
        );
    }

    // --- E8-M3: URLSearchParams ---

    #[test]
    fn usp_get_has() {
        assert_eq!(
            log_of(
                "<script>var p=new URLSearchParams('a=1&b=2&a=3');\
                 console.log(p.get('a'), p.has('b'), p.has('z'))</script>"
            ),
            "1 true false"
        );
    }

    #[test]
    fn usp_get_all() {
        assert_eq!(
            log_of(
                "<script>console.log(new URLSearchParams('a=1&b=2&a=3').getAll('a').join(','))</script>"
            ),
            "1,3"
        );
    }

    #[test]
    fn usp_set_append_delete_to_string() {
        let line = log_of(
            "<script>var p=new URLSearchParams('a=1&b=2');\
             p.append('c','4'); p.set('a','9'); p.delete('b');\
             console.log(p.toString())</script>",
        );
        assert!(line.contains("a=9"), "got {line}");
        assert!(line.contains("c=4"), "got {line}");
        assert!(!line.contains("b=2"), "got {line}");
    }

    #[test]
    fn usp_encoding_decodes() {
        assert_eq!(
            log_of("<script>console.log(new URLSearchParams('q=hello%20world').get('q'))</script>"),
            "hello world"
        );
    }

    #[test]
    fn usp_for_each() {
        assert_eq!(
            log_of(
                "<script>var out='';\
                 new URLSearchParams('a=1&b=2').forEach(function(v,k){out+=k+'='+v+';'});\
                 console.log(out)</script>"
            ),
            "a=1;b=2;"
        );
    }

    // --- E58-M2: FormData + form.elements ---

    #[test]
    fn formdata_collects_named_controls() {
        assert_eq!(
            log_of(
                "<form id=f><input name=q value=hi><input name=q value=two>\
                 <input name=x value=1><input name=d disabled value=z></form>\
                 <script>var fd=new FormData(document.getElementById('f'));\
                 console.log(fd.get('q'), fd.getAll('q').join(','), fd.has('x'), fd.get('d'))</script>"
            ),
            "hi hi,two true null"
        );
    }

    #[test]
    fn formdata_append_set_delete() {
        assert_eq!(
            log_of(
                "<form id=f><input name=q value=hi><input name=x value=1></form>\
                 <script>var fd=new FormData(document.getElementById('f'));\
                 fd.append('y','9'); fd.set('x','5'); fd.delete('q');\
                 console.log(fd.get('y'), fd.get('x'), fd.has('q'))</script>"
            ),
            "9 5 false"
        );
    }

    #[test]
    fn formdata_checkbox_unchecked_excluded() {
        assert_eq!(
            log_of(
                "<form id=f><input type=checkbox name=c value=v></form>\
                 <script>console.log(new FormData(document.getElementById('f')).get('c'))</script>"
            ),
            "null"
        );
    }

    #[test]
    fn formdata_checkbox_checked_value() {
        assert_eq!(
            log_of(
                "<form id=f><input type=checkbox name=c value=v checked></form>\
                 <script>console.log(new FormData(document.getElementById('f')).get('c'))</script>"
            ),
            "v"
        );
    }

    #[test]
    fn formdata_select_and_textarea() {
        assert_eq!(
            log_of(
                "<form id=f>\
                 <select name=s><option value=a>A<option value=b selected>B</select>\
                 <textarea name=t>hello</textarea></form>\
                 <script>var fd=new FormData(document.getElementById('f'));\
                 console.log(fd.get('s'), fd.get('t'))</script>"
            ),
            "b hello"
        );
    }

    #[test]
    fn formdata_entries_keys_values() {
        assert_eq!(
            log_of(
                "<form id=f><input name=a value=1><input name=b value=2></form>\
                 <script>var fd=new FormData(document.getElementById('f'));\
                 console.log([...fd.keys()].join(','), [...fd.values()].join(','),\
                 [...fd.entries()].map(function(e){return e[0]+'='+e[1]}).join(';'))</script>"
            ),
            "a,b 1,2 a=1;b=2"
        );
    }

    #[test]
    fn form_elements_length() {
        assert_eq!(
            log_of(
                "<form id=f><input name=a><select name=s></select>\
                 <textarea name=t></textarea><button>x</button></form>\
                 <script>console.log(document.getElementById('f').elements.length)</script>"
            ),
            "4"
        );
    }

    // --- E8-M3: console additions ---

    #[test]
    fn console_dir_and_table_log() {
        let (_doc, out) = run("<script>console.dir({a:1}); console.table([1,2])</script>");
        assert!(out.errors.is_empty(), "{:?}", out.errors);
        assert_eq!(out.console.len(), 2);
        assert!(out.console.iter().all(|m| m.level == ConsoleLevel::Log));
    }

    #[test]
    fn console_assert_falsy_logs_error() {
        let (_doc, out) =
            run("<script>console.assert(false, 'boom'); console.assert(true, 'no')</script>");
        assert!(out.errors.is_empty(), "{:?}", out.errors);
        assert_eq!(out.console.len(), 1, "only the falsy assert logs");
        assert_eq!(out.console[0].level, ConsoleLevel::Error);
        assert_eq!(out.console[0].text, "Assertion failed: boom");
    }

    // --- E8-M3: integration (localStorage + JSON + DOM) ---

    #[test]
    fn integration_storage_json_drives_dom() {
        let (doc, out) = run("<div id='out'></div>\
             <script>localStorage.setItem('state', JSON.stringify({title:'Hi'}));\
             var s = JSON.parse(localStorage.getItem('state'));\
             document.getElementById('out').textContent = s.title;</script>");
        assert!(out.errors.is_empty(), "{:?}", out.errors);
        let out_div = find_id(&doc, "out");
        let kids = doc.children(out_div);
        assert_eq!(kids.len(), 1);
        match doc.kind(kids[0]) {
            starfish_dom::NodeKind::Text(t) => assert_eq!(t, "Hi"),
            _ => panic!("expected single text child"),
        }
    }

    #[test]
    fn e8m3_no_storage_page_round_trips_identically() {
        // Regression: a script-free page is reclaimed losslessly (the new
        // storage fields + URL classes do not perturb it).
        let html = "<html><head><title>t</title></head><body><p>hi</p></body></html>";
        let mut doc = starfish_html::parse(html);
        let before = doc.serialize(doc.root());
        let base = Url::parse("file:///x/index.html").unwrap();
        let _ = run_scripts(&mut doc, &base, &LocalLoader, Rc::new(Vec::new()), 800.0);
        let after = doc.serialize(doc.root());
        assert_eq!(before, after);
    }

    // --- E19-M2: layout-geometry APIs ------------------------------------

    /// Lines logged with no script errors (CSS-aware).
    fn css_lines(html: &str, css: &str) -> Vec<String> {
        let (_doc, out) = run_with_css(html, css);
        assert!(out.errors.is_empty(), "script errors: {:?}", out.errors);
        out.console.iter().map(|m| m.text.clone()).collect()
    }

    #[test]
    fn offset_width_height_reflect_explicit_size() {
        let lines = css_lines(
            "<div id='d' style='width:200px;height:50px'></div>\
             <script>var d=document.getElementById('d');\
             console.log(d.offsetWidth);\
             console.log(d.offsetHeight);\
             console.log(d.getBoundingClientRect().width)</script>",
            "",
        );
        assert_eq!(lines, vec!["200", "50", "200"]);
    }

    #[test]
    fn offset_top_reflects_prior_block_height() {
        // Two stacked block divs: the second's offsetTop == the first's height
        // (exact: y-stacking is measurer-independent).
        let lines = css_lines(
            "<div style='height:40px'></div>\
             <div id='b' style='height:10px'></div>\
             <script>console.log(document.getElementById('b').offsetTop)</script>",
            "body{margin:0}div{display:block}",
        );
        assert_eq!(lines, vec!["40"]);
    }

    #[test]
    fn bounding_client_rect_props_consistent() {
        let lines = css_lines(
            "<div id='d' style='width:200px;height:50px'></div>\
             <script>var r=document.getElementById('d').getBoundingClientRect();\
             console.log(r.x, r.y, r.width, r.height);\
             console.log(r.left, r.top, r.right, r.bottom);\
             console.log(r.right === r.x + r.width);\
             console.log(r.bottom === r.y + r.height)</script>",
            "body{margin:0}",
        );
        // x/y default 0 (body margin zeroed); width 200, height 50.
        assert_eq!(lines[0], "0 0 200 50");
        assert_eq!(lines[1], "0 0 200 50");
        assert_eq!(lines[2], "true");
        assert_eq!(lines[3], "true");
    }

    // E117-M4: an atomic inline's rectangle is its border box, not its
    // margin box.
    #[test]
    fn an_atomic_inline_rect_leaves_out_its_margin() {
        let lines = css_lines(
            "<canvas id=c width=50 height=20 style='margin-left:8px'></canvas>\
             <script>var r=document.getElementById('c').getBoundingClientRect();\
             console.log(r.left, r.width)</script>",
            "body{margin:0}",
        );
        assert_eq!(lines, vec!["8 50"]);
    }

    #[test]
    fn display_none_has_no_box() {
        let lines = css_lines(
            "<div id='d' style='width:200px;height:50px;display:none'></div>\
             <script>var d=document.getElementById('d');\
             var r=d.getBoundingClientRect();\
             console.log(d.offsetWidth, d.offsetHeight);\
             console.log(r.x, r.y, r.width, r.height);\
             console.log(d.offsetParent)</script>",
            "",
        );
        assert_eq!(lines[0], "0 0");
        assert_eq!(lines[1], "0 0 0 0");
        assert_eq!(lines[2], "null");
    }

    #[test]
    fn detached_node_has_no_box() {
        let lines = css_lines(
            "<div id='d'></div>\
             <script>var d=document.createElement('div');\
             d.style.width='100px';d.style.height='100px';\
             console.log(d.offsetWidth, d.offsetHeight);\
             console.log(d.getBoundingClientRect().width)</script>",
            "",
        );
        assert_eq!(lines[0], "0 0");
        assert_eq!(lines[1], "0");
    }

    #[test]
    fn client_box_is_padding_box_no_border() {
        // width 100 + padding 10 each side + border 5 each side:
        // offsetWidth = border box = 100 + 20 + 10 = 130.
        // clientWidth = padding box = 100 + 20 = 120.
        // getBoundingClientRect().width = border box = 130.
        let lines = css_lines(
            "<div id='d' style='width:100px;padding:10px;border:5px solid black'></div>\
             <script>var d=document.getElementById('d');\
             console.log(d.offsetWidth);\
             console.log(d.clientWidth);\
             console.log(d.getBoundingClientRect().width)</script>",
            "",
        );
        assert_eq!(lines, vec!["130", "120", "130"]);
    }

    #[test]
    fn scroll_box_matches_client_box_mvp() {
        let lines = css_lines(
            "<div id='d' style='width:100px;height:30px;padding:10px'></div>\
             <script>var d=document.getElementById('d');\
             console.log(d.scrollWidth, d.clientWidth);\
             console.log(d.scrollHeight, d.clientHeight)</script>",
            "",
        );
        assert_eq!(lines[0], "120 120");
        assert_eq!(lines[1], "50 50");
    }

    // E37-M2: scrollTop/scrollLeft store a per-element scroll offset, clamped
    // to what there is to scroll (E105-M3b).
    #[test]
    fn scroll_top_left_round_trip() {
        let lines = css_lines(
            "<div id='d' style='width:100px;height:50px;overflow:scroll'>\
             <div style='width:120px;height:100px'></div></div>\
             <script>var d=document.getElementById('d');\
             console.log(d.scrollTop, d.scrollLeft);\
             d.scrollTop = 40; d.scrollLeft = 15;\
             console.log(d.scrollTop, d.scrollLeft);\
             d.scrollTop = -5; d.scrollLeft = 999;\
             console.log(d.scrollTop, d.scrollLeft, d.scrollWidth, d.scrollHeight)</script>",
            "",
        );
        assert_eq!(lines, ["0 0", "40 15", "0 20 120 100"]);
    }

    #[test]
    fn offset_parent_is_body() {
        let lines = css_lines(
            "<body><div id='d' style='width:10px;height:10px'></div></body>\
             <script>var d=document.getElementById('d');\
             console.log(d.offsetParent === document.body);\
             console.log(document.body.offsetParent)</script>",
            "",
        );
        assert_eq!(lines[0], "true");
        // body's own offsetParent is null (MVP).
        assert_eq!(lines[1], "null");
    }

    #[test]
    fn geometry_caches_layout_without_mutation() {
        use crate::dom::geometry::LAYOUT_REBUILDS;
        LAYOUT_REBUILDS.with(|c| c.set(0));
        let (_doc, out) = run_with_css(
            "<div id='d' style='width:50px;height:50px'></div>\
             <script>var d=document.getElementById('d');\
             [1,2,3,4,5].forEach(function(){d.offsetWidth;d.getBoundingClientRect()})</script>",
            "",
        );
        assert!(out.errors.is_empty(), "{:?}", out.errors);
        // Many calls, no mutation between → exactly one layout rebuild.
        assert_eq!(LAYOUT_REBUILDS.with(|c| c.get()), 1);
    }

    #[test]
    fn geometry_rebuilds_after_mutation() {
        use crate::dom::geometry::LAYOUT_REBUILDS;
        LAYOUT_REBUILDS.with(|c| c.set(0));
        let (_doc, out) = run_with_css(
            "<div id='d' style='width:50px;height:50px'></div>\
             <script>var d=document.getElementById('d');\
             d.offsetWidth;\
             d.setAttribute('style','width:80px;height:50px');\
             console.log(d.offsetWidth)</script>",
            "",
        );
        assert!(out.errors.is_empty(), "{:?}", out.errors);
        // Pre-mutation rebuild + post-mutation rebuild = 2.
        assert_eq!(LAYOUT_REBUILDS.with(|c| c.get()), 2);
        assert_eq!(out.console[0].text, "80");
    }

    /// E204-M1, -M5
    /// E205-M3: a sheet that a script changes keeps what is in its `@scope`s.
    #[test]
    fn scripts_see_scopes() {
        let css = "@scope (.a>.b) to (> p){ top:1px; left:2px; > i{top:3px} color:red } @scope (::before){ i{top:0} }";
        let html = format!(
            "<style>{css}</style><script>const s = document.styleSheets[0], r = s.cssRules;\
             console.log(r.length, r[0].start, '|', r[0].end, r[0].cssRules.length);\
             s.insertRule('@scope {{ }}'); console.log(r[0].start, r[0].end, r[1].cssText.replace(/\\s+/g, ' '))</script>"
        );
        let (_doc, out) = run_with_css(&html, css);
        assert!(out.errors.is_empty(), "{:?}", out.errors);
        let lines: Vec<_> = out.console.iter().map(|l| l.text.as_str()).collect();
        let text = "@scope (.a > .b) to (> p) { top: 1px; left: 2px; > i { top: 3px; } color: red; }";
        assert_eq!(lines, ["1 .a > .b | > p 3".to_string(), format!("null null {text}")]);
    }

    #[test]
    fn scripts_see_container_queries() {
        let css = "#a{width:200px;container:N/inline-size} #b{width:50%;container-type:inline-size} p{width:50cqw;margin:0}\
             @container (width >= 150px) { p { top: 1px } } @container   N ( WIDTH>=150px ){ #b { width: 100% } } @container odd(  x ){ p { top: 9px } }";
        // (The styles come from the second argument, the rules from the first.)
        let html = format!(
            "<style>{css}</style>\
             <div id=a><div id=b><p id=c></p></div></div>\
             <script>const show = () => console.log(getComputedStyle(c).top, c.offsetWidth);\
             show(); a.style.width = '300px'; show(); b.style.containerType = 'normal'; show();\
             const r = document.styleSheets[0].cssRules, last = r[r.length - 2];\
             console.log(last.conditionText, last.containerName, last.conditions[0].query, r[r.length - 1].conditionText)</script>"
        );
        let (_doc, out) = run_with_css(&html, css);
        assert!(out.errors.is_empty(), "{:?}", out.errors);
        let lines: Vec<_> = out.console.iter().map(|l| l.text.as_str()).collect();
        assert_eq!(lines, ["1px 100", "1px 150", "1px 150", "N (width >= 150px) N (width >= 150px) odd(  x )"]);
    }

    /// E225: what a container is asked about its scrolling is answered at once.
    #[test]
    fn scripts_see_scroll_state_queries() {
        let css = "#s{overflow:auto;width:100px;height:100px;container-type:scroll-state}\
             #t{position:sticky;top:0;height:10px;container-type:scroll-state size} #f{height:500px}\
             @container scroll-state(scrollable: bottom) { #f { left: 1px } }\
             @container scroll-state(scrollable: block-start) { #f { top: 2px } }\
             @container scroll-state(scrolled: y) { #f { right: 3px } }\
             @container scroll-state(stuck: top) { #i { left: 4px } }\
             @container scroll-state(stuck: none) { #i { left: 5px } }";
        let html = format!(
            "<style>{css}</style><div id=s><div id=t><i id=i></i></div><div id=f></div></div>\
             <script>const of = getComputedStyle;\
             const show = () => console.log(of(f).left, of(f).top, of(f).right, of(i).left);\
             show(); s.scrollTop = 50; show(); s.scrollBy(0, 1000); show(); s.scrollTo(0, 0); show();\
             console.log(of(t).containerType, of(s).containerType)</script>"
        );
        let (_doc, out) = run_with_css(&html, css);
        assert!(out.errors.is_empty(), "{:?}", out.errors);
        let lines: Vec<_> = out.console.iter().map(|l| l.text.as_str()).collect();
        let want = ["1px auto auto 5px", "1px 2px auto 4px", "auto 2px 3px 4px", "1px auto 3px 5px", "size scroll-state scroll-state"];
        assert_eq!(lines, want);
    }

    #[test]
    fn geometry_query_renders_byte_identically() {
        // A script that queries geometry must leave the DOM byte-identical to the
        // same page whose script does NOT query (all geometry queries are
        // read-only — they build a throwaway layout, never a Document mutator).
        // The two pages share an identical <script> body so the serialized trees
        // differ ONLY if a geometry query perturbed the DOM (it must not).
        let base = Url::parse("file:///x/index.html").unwrap();

        // Querying page: the script reads offsetWidth + getBoundingClientRect.
        let html_query = "<html><body><div id='d' style='width:200px;height:50px'>x</div>\
             <script>var d=document.getElementById('d');\
             d.getBoundingClientRect();d.offsetWidth;</script></body></html>";
        // Control page: identical, but the script never queries geometry.
        let html_control = "<html><body><div id='d' style='width:200px;height:50px'>x</div>\
             <script>var d=document.getElementById('d');</script></body></html>";

        let mut d1 = starfish_html::parse(html_query);
        let _ = run_scripts(&mut d1, &base, &LocalLoader, Rc::new(Vec::new()), 800.0);
        let body1 = find_id(&d1, "d");
        let sub1 = d1.serialize(body1);

        let mut d2 = starfish_html::parse(html_control);
        let _ = run_scripts(&mut d2, &base, &LocalLoader, Rc::new(Vec::new()), 800.0);
        let body2 = find_id(&d2, "d");
        let sub2 = d2.serialize(body2);

        assert_eq!(sub1, sub2);
    }

    // --- E19-M3: rAF / MutationObserver / history+location / matchMedia ---

    #[test]
    fn raf_fires_with_numeric_timestamp() {
        let lines = lines_of(
            "<script>requestAnimationFrame(function(ts){\
               console.log('raf', typeof ts==='number');});</script>",
        );
        assert_eq!(lines, vec!["raf true"]);
    }

    #[test]
    fn raf_can_mutate_dom() {
        let (doc, out) = run("<div id='x'></div>\
             <script>requestAnimationFrame(function(){\
               document.getElementById('x').setAttribute('data-done','1');});</script>");
        assert!(out.errors.is_empty(), "errors: {:?}", out.errors);
        let x = find_id(&doc, "x");
        assert_eq!(doc.get_attribute(x, "data-done"), Some("1"));
    }

    #[test]
    fn cancel_animation_frame_prevents_callback() {
        let lines = lines_of(
            "<script>var id=requestAnimationFrame(function(){console.log('ran');});\
             cancelAnimationFrame(id);console.log('cancelled');</script>",
        );
        assert_eq!(lines, vec!["cancelled"]);
    }

    #[test]
    fn self_rescheduling_raf_terminates() {
        // A rAF that re-schedules itself must terminate (bounded by the timer cap).
        let lines = lines_of(
            "<script>var n=0;function f(){n++;if(n<5){requestAnimationFrame(f);}\
               else{console.log('done',n);}}requestAnimationFrame(f);</script>",
        );
        assert_eq!(lines, vec!["done 5"]);
    }

    #[test]
    fn mutation_observer_childlist_added() {
        let lines = lines_of(
            "<div id='p'></div>\
             <script>var p=document.getElementById('p');\
               var mo=new MutationObserver(function(recs){\
                 console.log(recs[0].type, recs[0].addedNodes.length);});\
               mo.observe(p,{childList:true});\
               p.appendChild(document.createElement('span'));</script>",
        );
        assert_eq!(lines, vec!["childList 1"]);
    }

    #[test]
    fn mutation_observer_attributes() {
        let lines = lines_of(
            "<div id='x'></div>\
             <script>var x=document.getElementById('x');\
               var mo=new MutationObserver(function(recs){\
                 console.log(recs[0].type, recs[0].attributeName);});\
               mo.observe(x,{attributes:true});\
               x.setAttribute('data-k','v');</script>",
        );
        assert_eq!(lines, vec!["attributes data-k"]);
    }

    #[test]
    fn mutation_observer_subtree_childlist() {
        let lines = lines_of(
            "<div id='root'><div id='inner'></div></div>\
             <script>var root=document.getElementById('root');\
               var inner=document.getElementById('inner');\
               var mo=new MutationObserver(function(recs){\
                 console.log(recs[0].type, recs.length);});\
               mo.observe(root,{childList:true,subtree:true});\
               inner.appendChild(document.createElement('span'));</script>",
        );
        // The append on the (subtree) descendant `inner` is delivered to `root`.
        assert_eq!(lines, vec!["childList 1"]);
    }

    #[test]
    fn mutation_observer_take_records_drains() {
        let lines = lines_of(
            "<div id='x'></div>\
             <script>var x=document.getElementById('x');\
               var mo=new MutationObserver(function(){});\
               mo.observe(x,{attributes:true});\
               x.setAttribute('a','1');\
               var recs=mo.takeRecords();\
               console.log(recs.length, recs[0].attributeName);</script>",
        );
        assert_eq!(lines, vec!["1 a"]);
    }

    #[test]
    fn mutation_observer_disconnect_stops_delivery() {
        let lines = lines_of(
            "<div id='x'></div>\
             <script>var x=document.getElementById('x');\
               var mo=new MutationObserver(function(){console.log('called');});\
               mo.observe(x,{attributes:true});\
               mo.disconnect();\
               x.setAttribute('a','1');\
               console.log('end');</script>",
        );
        assert_eq!(lines, vec!["end"]);
    }

    // --- E43-M1: ResizeObserver ------------------------------------------
    #[test]
    fn resize_observer_reports_content_width() {
        // 200px width, 4px padding, 1px border each side → content width 190.
        let lines = css_lines(
            "<div id='d' style='width:200px;height:50px;padding:4px;border:1px solid'></div>\
             <script>var d=document.getElementById('d');\
               new ResizeObserver(function(es){\
                 console.log(es[0].contentRect.width);\
                 console.log(es[0].contentBoxSize[0].inlineSize);\
               }).observe(d);</script>",
            "div{box-sizing:border-box}",
        );
        assert_eq!(lines, vec!["190", "190"]);
    }

    #[test]
    fn resize_observer_disconnect_before_quiescence_does_not_fire() {
        let lines = css_lines(
            "<div id='d' style='width:200px;height:50px'></div>\
             <script>var d=document.getElementById('d');\
               var ro=new ResizeObserver(function(){console.log('fired');});\
               ro.observe(d);\
               ro.disconnect();\
               console.log('end');</script>",
            "",
        );
        assert_eq!(lines, vec!["end"]);
    }

    // --- E43-M2: IntersectionObserver -----------------------------------
    #[test]
    fn intersection_observer_onscreen_is_intersecting() {
        // Element at the top of an 800×600 (viewport_width*0.75) viewport.
        let lines = css_lines(
            "<div id='d' style='width:100px;height:50px'></div>\
             <script>var d=document.getElementById('d');\
               new IntersectionObserver(function(es){\
                 console.log(es[0].isIntersecting);\
                 console.log(es[0].intersectionRatio>0);\
                 console.log(es[0].rootBounds.height);\
               }).observe(d);</script>",
            "",
        );
        assert_eq!(lines, vec!["true", "true", "600"]);
    }

    #[test]
    fn intersection_observer_offscreen_not_intersecting() {
        // A 700px spacer pushes #d to y=700 > viewport height 600 → disjoint.
        let lines = css_lines(
            "<div style='height:700px'></div>\
             <div id='d' style='width:100px;height:50px'></div>\
             <script>var d=document.getElementById('d');\
               new IntersectionObserver(function(es){\
                 console.log(es[0].isIntersecting);\
                 console.log(es[0].intersectionRatio);\
               }).observe(d);</script>",
            "",
        );
        assert_eq!(lines, vec!["false", "0"]);
    }

    #[test]
    fn intersection_observer_disconnect_before_quiescence_does_not_fire() {
        let lines = css_lines(
            "<div id='d' style='width:100px;height:50px'></div>\
             <script>var d=document.getElementById('d');\
               var io=new IntersectionObserver(function(){console.log('fired');});\
               io.observe(d);\
               io.disconnect();\
               console.log('end');</script>",
            "",
        );
        assert_eq!(lines, vec!["end"]);
    }

    #[test]
    fn intersection_observer_take_records_empty() {
        let lines = css_lines(
            "<div id='d' style='width:100px;height:50px'></div>\
             <script>var d=document.getElementById('d');\
               var io=new IntersectionObserver(function(){});\
               io.observe(d);\
               console.log(io.takeRecords().length);</script>",
            "",
        );
        assert_eq!(lines, vec!["0"]);
    }

    // --- E43-M3: structuredClone / queueMicrotask / AbortController ------

    #[test]
    fn structured_clone_deep_copies_nested() {
        // Mutating the clone's nested array must not affect the original.
        let lines = lines_of(
            "<script>var o={a:[1,2],b:{c:3}};\
               var c=structuredClone(o);\
               c.a.push(99);\
               c.b.c=42;\
               console.log(o.a.length, c.a.length);\
               console.log(o.b.c, c.b.c);\
               console.log(c.a[0], c.a[1]);</script>",
        );
        assert_eq!(lines, vec!["2 3", "3 42", "1 2"]);
    }

    #[test]
    fn structured_clone_map_set_date() {
        let lines = lines_of(
            "<script>var m=new Map([['k',1]]);\
               var s=new Set([7,8]);\
               var d=new Date(1000);\
               var cm=structuredClone(m);\
               var cs=structuredClone(s);\
               var cd=structuredClone(d);\
               cm.set('k',2);\
               console.log(m.get('k'), cm.get('k'));\
               console.log(cs.has(7), cs.has(8));\
               console.log(cd.getTime()===1000, cd instanceof Date);</script>",
        );
        assert_eq!(lines, vec!["1 2", "true true", "true true"]);
    }

    #[test]
    fn queue_microtask_runs_after_sync() {
        let lines = lines_of(
            "<script>queueMicrotask(function(){console.log('mt');});\
               console.log('sync');</script>",
        );
        assert_eq!(lines, vec!["sync", "mt"]);
    }

    #[test]
    fn abort_controller_aborts_and_fires() {
        let lines = lines_of(
            "<script>var c=new AbortController();\
               console.log(c.signal.aborted);\
               c.signal.addEventListener('abort',function(){console.log('aborted');});\
               c.abort('stop');\
               console.log(c.signal.aborted);\
               console.log(c.signal.reason);</script>",
        );
        assert_eq!(lines, vec!["false", "aborted", "true", "stop"]);
    }

    #[test]
    fn abort_twice_fires_once() {
        // Aborting an already-aborted controller is a no-op (listener once).
        let lines = lines_of(
            "<script>var c=new AbortController();\
               c.signal.addEventListener('abort',function(){console.log('a');});\
               c.abort();\
               c.abort();\
               console.log('end');</script>",
        );
        assert_eq!(lines, vec!["a", "end"]);
    }

    #[test]
    fn location_reads_url_parts() {
        let lines = lines_of(
            "<script>console.log(location.protocol);\
               console.log(location.pathname);</script>",
        );
        assert_eq!(lines, vec!["file:", "/x/index.html"]);
    }

    #[test]
    fn location_hash_setter_updates_href() {
        let lines = lines_of(
            "<script>location.hash='sec';\
               console.log(location.hash);\
               console.log(location.href.indexOf('#sec')>=0);</script>",
        );
        assert_eq!(lines, vec!["#sec", "true"]);
    }

    #[test]
    fn history_push_state_updates_path_and_length() {
        let lines = lines_of(
            "<script>console.log(history.length);\
               history.pushState({a:1},'','/new');\
               console.log(location.pathname);\
               console.log(history.length);\
               console.log(history.state.a);</script>",
        );
        assert_eq!(lines, vec!["1", "/new", "2", "1"]);
    }

    #[test]
    fn history_replace_state_no_length_bump() {
        let lines = lines_of(
            "<script>history.replaceState({},'','/r');\
               console.log(location.pathname, history.length);</script>",
        );
        assert_eq!(lines, vec!["/r 1"]);
    }

    #[test]
    fn match_media_min_width_matches() {
        // Viewport width is 800 → (min-width:700px) matches, (max-width:600px) not.
        let lines = lines_of(
            "<script>console.log(matchMedia('(min-width:700px)').matches);\
               console.log(matchMedia('(max-width:600px)').matches);\
               console.log(matchMedia('(min-width:700px)').media);</script>",
        );
        assert_eq!(lines, vec!["true", "false", "(min-width:700px)"]);
    }

    #[test]
    fn observer_navigation_render_byte_identical() {
        // A page that registers an observer + reads location/history but never
        // mutates the DOM must serialize identically to one without the script.
        let base = Url::parse("file:///x/index.html").unwrap();
        let html_q = "<html><body><div id='d'>x</div>\
             <script>var d=document.getElementById('d');\
               new MutationObserver(function(){}).observe(d,{childList:true});\
               location.href;history.length;matchMedia('(min-width:1px)').matches;\
             </script></body></html>";
        let html_c = "<html><body><div id='d'>x</div>\
             <script>var d=document.getElementById('d');</script></body></html>";

        let mut d1 = starfish_html::parse(html_q);
        let _ = run_scripts(&mut d1, &base, &LocalLoader, Rc::new(Vec::new()), 800.0);
        let s1 = d1.serialize(find_id(&d1, "d"));

        let mut d2 = starfish_html::parse(html_c);
        let _ = run_scripts(&mut d2, &base, &LocalLoader, Rc::new(Vec::new()), 800.0);
        let s2 = d2.serialize(find_id(&d2, "d"));

        assert_eq!(s1, s2);
    }

    // E104-M5: what a build has not looks unsupported to a script.
    #[test]
    fn gated_apis_are_absent_without_their_feature() {
        let line = log_of(
            "<canvas id='c'></canvas><script>console.log(typeof Worker, typeof WebSocket, \
             document.getElementById('c').getContext('2d') === null, typeof WebAssembly)</script>",
        );
        let ty = |on| if on { "function" } else { "undefined" };
        let want = format!(
            "{} {} {} {}",
            ty(cfg!(feature = "workers")),
            ty(cfg!(feature = "websocket")),
            cfg!(not(feature = "canvas")),
            if cfg!(feature = "wasm") { "object" } else { "undefined" }
        );
        assert_eq!(line, want);
    }

    // --- E20-M1: <canvas> 2D context op recording ---

    #[cfg(feature = "canvas")] // E104-M5
    #[test]
    fn canvas_records_ops_in_order() {
        use starfish_dom::{CanvasColor, CanvasOp};
        let (doc, out) = run("<canvas id='c' width='100' height='80'></canvas>\
             <script>\
               var ctx = document.getElementById('c').getContext('2d');\
               ctx.fillStyle = '#f00';\
               ctx.fillRect(10, 10, 30, 30);\
               ctx.beginPath();\
               ctx.arc(50, 40, 20, 0, 3, false);\
               ctx.fill();\
             </script>");
        assert!(out.errors.is_empty(), "script errors: {:?}", out.errors);
        let id = find_id_by_tag(&doc, "canvas");
        let ops = doc.canvas_ops(id).expect("canvas ops recorded");
        let red = CanvasColor {
            r: 255,
            g: 0,
            b: 0,
            a: 255,
        };
        assert_eq!(
            ops,
            &[
                CanvasOp::SetFillStyle(red),
                CanvasOp::FillRect(10.0, 10.0, 30.0, 30.0),
                CanvasOp::BeginPath,
                CanvasOp::Arc(50.0, 40.0, 20.0, 0.0, 3.0, false),
                CanvasOp::Fill,
            ]
        );
    }

    #[test]
    fn canvas_getcontext_non2d_is_null() {
        let (_doc, out) = run(
            "<canvas id='c'></canvas>\
             <script>console.log(document.getElementById('c').getContext('webgl') === null)</script>",
        );
        assert!(out.errors.is_empty(), "script errors: {:?}", out.errors);
        assert_eq!(out.console[0].text, "true");
    }

    #[cfg(feature = "canvas")] // E104-M5
    #[test]
    fn canvas_getcontext_twice_accumulates() {
        let (doc, out) = run("<canvas id='c'></canvas>\
             <script>\
               document.getElementById('c').getContext('2d').fillRect(0,0,1,1);\
               document.getElementById('c').getContext('2d').fillRect(2,2,3,3);\
             </script>");
        assert!(out.errors.is_empty(), "script errors: {:?}", out.errors);
        let id = find_id_by_tag(&doc, "canvas");
        // The second getContext must NOT wipe the first call's ops.
        assert_eq!(doc.canvas_ops(id).unwrap().len(), 2);
    }

    #[cfg(feature = "canvas")] // E104-M5
    #[test]
    fn canvas_invalid_fillstyle_ignored() {
        let (doc, out) = run("<canvas id='c'></canvas>\
             <script>\
               var ctx = document.getElementById('c').getContext('2d');\
               ctx.fillStyle = 'not-a-color';\
               console.log(ctx.fillStyle);\
             </script>");
        assert!(out.errors.is_empty(), "script errors: {:?}", out.errors);
        // Invalid color: no op recorded, getter unchanged (default black).
        let id = find_id_by_tag(&doc, "canvas");
        assert!(doc.canvas_ops(id).unwrap().is_empty());
        assert_eq!(out.console[0].text, "#000000");
    }

    #[cfg(feature = "canvas")] // E104-M5
    #[test]
    fn canvas_width_setter_resets_ops() {
        let (doc, out) = run("<canvas id='c'></canvas>\
             <script>\
               var c = document.getElementById('c');\
               var ctx = c.getContext('2d');\
               ctx.fillRect(0,0,1,1);\
               c.width = 200;\
               console.log(c.width);\
             </script>");
        assert!(out.errors.is_empty(), "script errors: {:?}", out.errors);
        let id = find_id_by_tag(&doc, "canvas");
        // Setting width clears the bitmap (op list reset to empty).
        assert!(doc.canvas_ops(id).unwrap().is_empty());
        assert_eq!(out.console[0].text, "200");
    }

    // --- E20-M2: state / transforms / gradients / dash / curves / clip ---

    #[cfg(feature = "canvas")] // E104-M5
    #[test]
    fn canvas_gradient_records_kind_and_stops() {
        use starfish_dom::{CanvasColor, CanvasGradient, CanvasGradientKind, CanvasOp};
        let (doc, out) = run("<canvas id='c' width='100' height='80'></canvas>\
             <script>\
               var ctx = document.getElementById('c').getContext('2d');\
               var g = ctx.createLinearGradient(0, 0, 100, 0);\
               g.addColorStop(0, '#ff0000');\
               g.addColorStop(1, '#0000ff');\
               ctx.fillStyle = g;\
               ctx.fillRect(0, 0, 100, 80);\
             </script>");
        assert!(out.errors.is_empty(), "script errors: {:?}", out.errors);
        let id = find_id_by_tag(&doc, "canvas");
        let ops = doc.canvas_ops(id).unwrap();
        let red = CanvasColor {
            r: 255,
            g: 0,
            b: 0,
            a: 255,
        };
        let blue = CanvasColor {
            r: 0,
            g: 0,
            b: 255,
            a: 255,
        };
        assert_eq!(
            ops[0],
            CanvasOp::SetFillStyleGradient(CanvasGradient {
                kind: CanvasGradientKind::Linear {
                    x0: 0.0,
                    y0: 0.0,
                    x1: 100.0,
                    y1: 0.0
                },
                stops: vec![(0.0, red), (1.0, blue)],
            })
        );
        assert_eq!(ops.last(), Some(&CanvasOp::FillRect(0.0, 0.0, 100.0, 80.0)));
    }

    #[cfg(feature = "canvas")] // E104-M5
    #[test]
    fn canvas_radial_gradient_records_geometry() {
        use starfish_dom::{CanvasGradientKind, CanvasOp};
        let (doc, out) = run("<canvas id='c' width='100' height='80'></canvas>\
             <script>\
               var ctx = document.getElementById('c').getContext('2d');\
               var g = ctx.createRadialGradient(1, 2, 3, 4, 5, 6);\
               ctx.strokeStyle = g;\
             </script>");
        assert!(out.errors.is_empty(), "script errors: {:?}", out.errors);
        let id = find_id_by_tag(&doc, "canvas");
        let ops = doc.canvas_ops(id).unwrap();
        match &ops[0] {
            CanvasOp::SetStrokeStyleGradient(g) => assert_eq!(
                g.kind,
                CanvasGradientKind::Radial {
                    x0: 1.0,
                    y0: 2.0,
                    r0: 3.0,
                    x1: 4.0,
                    y1: 5.0,
                    r1: 6.0
                }
            ),
            other => panic!("expected SetStrokeStyleGradient, got {other:?}"),
        }
    }

    #[cfg(feature = "canvas")] // E104-M5
    #[test]
    fn canvas_m2_state_ops_in_order() {
        use starfish_dom::{CanvasLineCap, CanvasLineJoin, CanvasOp};
        let (doc, out) = run("<canvas id='c' width='100' height='80'></canvas>\
             <script>\
               var ctx = document.getElementById('c').getContext('2d');\
               ctx.save();\
               ctx.translate(10, 20);\
               ctx.scale(2, 3);\
               ctx.rotate(0);\
               ctx.transform(1, 0, 0, 1, 5, 5);\
               ctx.setTransform(1, 0, 0, 1, 0, 0);\
               ctx.globalAlpha = 0.5;\
               ctx.lineCap = 'round';\
               ctx.lineJoin = 'bevel';\
               ctx.setLineDash([4, 2]);\
               ctx.beginPath();\
               ctx.moveTo(0, 0);\
               ctx.quadraticCurveTo(1, 2, 3, 4);\
               ctx.bezierCurveTo(5, 6, 7, 8, 9, 10);\
               ctx.clip();\
               ctx.restore();\
             </script>");
        assert!(out.errors.is_empty(), "script errors: {:?}", out.errors);
        let id = find_id_by_tag(&doc, "canvas");
        let ops = doc.canvas_ops(id).unwrap();
        assert_eq!(
            ops,
            &[
                CanvasOp::Save,
                CanvasOp::Transform(1.0, 0.0, 0.0, 1.0, 10.0, 20.0),
                CanvasOp::Transform(2.0, 0.0, 0.0, 3.0, 0.0, 0.0),
                CanvasOp::Transform(1.0, 0.0, 0.0, 1.0, 0.0, 0.0), // rotate(0)
                CanvasOp::Transform(1.0, 0.0, 0.0, 1.0, 5.0, 5.0),
                CanvasOp::SetTransform(1.0, 0.0, 0.0, 1.0, 0.0, 0.0),
                CanvasOp::SetGlobalAlpha(0.5),
                CanvasOp::SetLineCap(CanvasLineCap::Round),
                CanvasOp::SetLineJoin(CanvasLineJoin::Bevel),
                CanvasOp::SetLineDash(vec![4.0, 2.0]),
                CanvasOp::BeginPath,
                CanvasOp::MoveTo(0.0, 0.0),
                CanvasOp::QuadTo(1.0, 2.0, 3.0, 4.0),
                CanvasOp::BezierTo(5.0, 6.0, 7.0, 8.0, 9.0, 10.0),
                CanvasOp::Clip,
                CanvasOp::Restore,
            ]
        );
    }

    #[cfg(feature = "canvas")] // E104-M5
    #[test]
    fn canvas_invalid_dash_and_keywords_ignored() {
        use starfish_dom::CanvasOp;
        let (doc, out) = run("<canvas id='c' width='10' height='10'></canvas>\
             <script>\
               var ctx = document.getElementById('c').getContext('2d');\
               ctx.setLineDash([4, -2]);\
               ctx.lineCap = 'bogus';\
               ctx.globalAlpha = 2;\
               ctx.fillRect(0, 0, 1, 1);\
             </script>");
        assert!(out.errors.is_empty(), "script errors: {:?}", out.errors);
        let id = find_id_by_tag(&doc, "canvas");
        // Negative dash entry, invalid cap keyword, and out-of-range alpha are all
        // ignored: only the fillRect op is recorded.
        let ops = doc.canvas_ops(id).unwrap();
        assert_eq!(ops, &[CanvasOp::FillRect(0.0, 0.0, 1.0, 1.0)]);
    }

    // --- E20-M3: text + image ---

    #[cfg(feature = "canvas")] // E104-M5
    #[test]
    fn canvas_font_text_accessors_push_ops() {
        use starfish_dom::{CanvasOp, CanvasTextAlign, CanvasTextBaseline};
        let (doc, out) = run("<canvas id='c' width='100' height='80'></canvas>\
             <script>\
               var ctx = document.getElementById('c').getContext('2d');\
               ctx.font = 'bold italic 16px Arial, sans-serif';\
               ctx.textAlign = 'center';\
               ctx.textBaseline = 'top';\
               ctx.font = 'bogus'; ctx.fillText('a', 0, 0);\
             </script>");
        assert!(out.errors.is_empty(), "script errors: {:?}", out.errors);
        let id = find_id_by_tag(&doc, "canvas");
        let ops = doc.canvas_ops(id).unwrap();
        // (The font is recorded with the text.)
        assert_eq!(
            ops[..3],
            [
                CanvasOp::SetTextAlign(CanvasTextAlign::Center),
                CanvasOp::SetTextBaseline(CanvasTextBaseline::Top),
                CanvasOp::SetFont {
                    size_px: 16.0,
                    family: vec!["Arial".to_string(), "sans-serif".to_string()],
                    weight: 700,
                    italic: true,
                },
            ],
            "invalid font shorthand is ignored"
        );
    }

    /// E152-M3: a keyword only; the text is drawn and measured in that width.
    #[cfg(feature = "canvas")]
    #[test]
    fn canvas_font_stretch_pushes_an_op() {
        let (doc, out) = run("<canvas id='c'></canvas><script>\
               var ctx = document.getElementById('c').getContext('2d');\
               ctx.fontStretch = 'condensed'; ctx.fontStretch = '75%'; ctx.fillText('a', 0, 0);\
               console.log(ctx.fontStretch);</script>");
        assert!(out.errors.is_empty(), "script errors: {:?}", out.errors);
        assert_eq!(out.console[0].text, "condensed");
        let ops = doc.canvas_ops(find_id_by_tag(&doc, "canvas")).unwrap();
        assert!(ops.contains(&starfish_dom::CanvasOp::SetFontStretch(75.0)), "{ops:?}");
    }

    #[cfg(feature = "canvas")] // E104-M5
    #[test]
    fn canvas_fill_stroke_text_push_ops() {
        use starfish_dom::CanvasOp;
        let (doc, out) = run("<canvas id='c' width='100' height='80'></canvas>\
             <script>\
               var ctx = document.getElementById('c').getContext('2d');\
               ctx.fillText('Hi', 10, 20);\
               ctx.strokeText('Bye', 5, 6, 40);\
             </script>");
        assert!(out.errors.is_empty(), "script errors: {:?}", out.errors);
        let id = find_id_by_tag(&doc, "canvas");
        let ops = doc.canvas_ops(id).unwrap();
        // (After what the text is set with.)
        assert_eq!(
            ops[3..],
            [
                CanvasOp::FillText {
                    text: "Hi".to_string(),
                    x: 10.0,
                    y: 20.0,
                    max_width: None,
                },
                CanvasOp::StrokeText {
                    text: "Bye".to_string(),
                    x: 5.0,
                    y: 6.0,
                    max_width: Some(40.0),
                },
            ]
        );
    }

    #[cfg(feature = "canvas")] // E104-M5
    #[test]
    fn canvas_measure_text_width_is_half_size_times_len() {
        let (_doc, out) = run("<canvas id='c'></canvas>\
             <script>\
               var ctx = document.getElementById('c').getContext('2d');\
               ctx.font = '20px sans-serif';\
               console.log(ctx.measureText('hello').width);\
             </script>");
        assert!(out.errors.is_empty(), "script errors: {:?}", out.errors);
        // 5 chars * 0.5 * 20px = 50.
        assert_eq!(out.console[0].text, "50");
    }

    #[cfg(feature = "canvas")] // E104-M5
    #[test]
    fn canvas_draw_image_img_and_canvas_arg_forms() {
        use starfish_dom::{CanvasImageSrc, CanvasOp};
        let (doc, out) = run("<img id='i' src='pic.png'>\
             <canvas id='src'></canvas>\
             <canvas id='c'></canvas>\
             <script>\
               var ctx = document.getElementById('c').getContext('2d');\
               var img = document.getElementById('i');\
               var sc = document.getElementById('src');\
               sc.getContext('2d');\
               ctx.drawImage(img, 1, 2);\
               ctx.drawImage(sc, 1, 2);\
               ctx.drawImage(sc, 1, 2, 3, 4);\
               ctx.drawImage(sc, 5, 6, 7, 8, 9, 10, 11, 12);\
             </script>");
        assert!(out.errors.is_empty(), "script errors: {:?}", out.errors);
        let id = find_id_by_tag(&doc, "canvas");
        let ops = doc.canvas_ops(id).unwrap();
        // (An image that is not there yet draws nothing.)
        assert_eq!(ops.len(), 3);
        let CanvasOp::DrawImage { source: image @ CanvasImageSrc::Pixels(_), .. } = &ops[0] else {
            panic!("no image: {:?}", ops[0]);
        };
        // 3 arguments: no crop, dst (dx,dy,None,None).
        assert_eq!(
            ops[0],
            CanvasOp::DrawImage {
                source: image.clone(),
                src_rect: None,
                dst: (1.0, 2.0, None, None),
            }
        );
        // 5 arguments: no crop, dst with dw/dh.
        let whole = (1.0, 2.0, Some(3.0), Some(4.0));
        assert!(matches!(&ops[1], CanvasOp::DrawImage { src_rect: None, dst, .. } if *dst == whole), "{:?}", ops[1]);
        // 9-arg canvas: its pixels, src crop, full dst.
        match &ops[2] {
            CanvasOp::DrawImage {
                source: CanvasImageSrc::Pixels(_),
                src_rect: Some((5.0, 6.0, 7.0, 8.0)),
                dst: (9.0, 10.0, Some(11.0), Some(12.0)),
            } => {}
            other => panic!("unexpected 9-arg drawImage op: {other:?}"),
        }
    }

    #[cfg(feature = "canvas")] // E104-M5
    #[test]
    fn canvas_draw_image_non_image_element_ignored() {
        let (doc, out) = run("<div id='d'></div>\
             <canvas id='c'></canvas>\
             <script>\
               var ctx = document.getElementById('c').getContext('2d');\
               try { ctx.drawImage(document.getElementById('d'), 0, 0); } catch (e) { console.log(e instanceof TypeError); }\
             </script>");
        assert!(out.errors.is_empty(), "script errors: {:?}", out.errors);
        let id = find_id_by_tag(&doc, "canvas");
        // A <div> is neither <img> nor <canvas>: E100-M5 throws a TypeError (spec), no op.
        assert_eq!(out.console[0].text, "true");
        assert!(doc.canvas_ops(id).unwrap().is_empty());
    }

    // --- E58-M3: Constraint Validation API ---

    #[test]
    fn validity_required_empty_then_filled() {
        assert_eq!(
            log_of(
                "<input id='a' required>\
                 <script>var a=document.getElementById('a');\
                   console.log(a.validity.valueMissing, a.validity.valid, a.checkValidity())</script>"
            ),
            "true false false"
        );
        // With a value, the requirement is satisfied → valid.
        assert_eq!(
            log_of(
                "<input id='a' required value='x'>\
                 <script>var a=document.getElementById('a');\
                   console.log(a.validity.valueMissing, a.validity.valid, a.checkValidity())</script>"
            ),
            "false true true"
        );
    }

    #[test]
    fn validity_range_overflow() {
        assert_eq!(
            log_of(
                "<input id='n' type='number' min='1' max='10' value='20'>\
                 <script>var n=document.getElementById('n');\
                   console.log(n.validity.rangeOverflow, n.validity.valid)</script>"
            ),
            "true false"
        );
    }

    #[test]
    fn validity_email_type_mismatch() {
        assert_eq!(
            log_of(
                "<input id='e' type='email' value='bad'>\
                 <script>var e=document.getElementById('e');\
                   console.log(e.validity.typeMismatch, e.validity.valid)</script>"
            ),
            "true false"
        );
    }

    #[test]
    fn validity_set_custom_validity_set_and_clear() {
        assert_eq!(
            log_of(
                "<input id='a'>\
                 <script>var a=document.getElementById('a');\
                   a.setCustomValidity('boom');\
                   console.log(a.validity.customError, a.validationMessage, a.checkValidity())</script>"
            ),
            "true boom false"
        );
        // Empty string clears the custom error → valid again.
        assert_eq!(
            log_of(
                "<input id='a'>\
                 <script>var a=document.getElementById('a');\
                   a.setCustomValidity('boom'); a.setCustomValidity('');\
                   console.log(a.validity.customError, a.validationMessage, a.checkValidity())</script>"
            ),
            "false  true"
        );
    }

    #[test]
    fn validity_non_candidate_is_valid_and_wont_validate() {
        assert_eq!(
            log_of(
                "<output id='d'>x</output>\
                 <script>var d=document.getElementById('d');\
                   console.log(d.validity.valid, d.willValidate, d.checkValidity())</script>"
            ),
            "true false true"
        );
    }

    #[test]
    fn validity_will_validate_false_when_disabled() {
        assert_eq!(
            log_of(
                "<input id='a' required disabled>\
                 <script>var a=document.getElementById('a');\
                   console.log(a.willValidate)</script>"
            ),
            "false"
        );
    }

    // --- E78-M1: ScriptSession ---

    fn session(html: &str) -> (ScriptSession, ScriptOutcome) {
        let base = Url::parse("file:///x/index.html").unwrap();
        let doc = starfish_html::parse(html);
        ScriptSession::start(doc, &base, Rc::new(LocalLoader), Rc::new(Vec::new()), 800.0)
    }

    fn by_id(doc: &Document, id: &str) -> NodeId {
        (0..doc.node_count())
            .map(NodeId::from_index)
            .find(|&n| {
                matches!(doc.kind(n), starfish_dom::NodeKind::Element(_))
                    && doc.get_attribute(n, "id") == Some(id)
            })
            .unwrap()
    }

    fn texts(console: &[ConsoleMessage]) -> Vec<&str> {
        console.iter().map(|m| m.text.as_str()).collect()
    }

    #[test]
    fn session_click_listener_runs_on_dispatch_not_at_load() {
        let (mut s, load) = session(
            "<button id=b>x</button><script>var b=document.getElementById('b');\
             b.addEventListener('click', function(){ b.setAttribute('data-n', 'hit'); \
             console.log('clicked'); });</script>",
        );
        assert!(load.console.is_empty() && load.errors.is_empty());
        let b = by_id(&s.document(), "b");
        assert_eq!(s.document().get_attribute(b, "data-n"), None);
        let out = s.dispatch_event(b, "click");
        assert_eq!(texts(&out.console), ["clicked"]);
        assert!(out.errors.is_empty() && !out.default_prevented);
        assert_eq!(s.document().get_attribute(b, "data-n"), Some("hit"));
        let doc = s.finish();
        assert_eq!(doc.get_attribute(b, "data-n"), Some("hit"));
    }

    #[test]
    fn session_click_bubbles_to_ancestor() {
        let (mut s, _) = session(
            "<div id=p><span id=c>x</span></div><script>\
             document.getElementById('p').addEventListener('click', function(ev){ \
             console.log(ev.target.id, ev.currentTarget.id); });</script>",
        );
        let c = by_id(&s.document(), "c");
        assert_eq!(texts(&s.dispatch_event(c, "click").console), ["c p"]);
    }

    #[test]
    fn session_prevent_default_is_reported() {
        let (mut s, _) = session(
            "<a id=a>x</a><a id=b>y</a><a id=c onclick='return false'>z</a><script>\
             document.getElementById('a').addEventListener('click', function(ev){ \
             ev.preventDefault(); });</script>",
        );
        let (a, b, c) = {
            let d = s.document();
            (by_id(&d, "a"), by_id(&d, "b"), by_id(&d, "c"))
        };
        assert!(s.dispatch_event(a, "click").default_prevented);
        assert!(!s.dispatch_event(b, "click").default_prevented);
        assert!(s.dispatch_event(c, "click").default_prevented);
    }

    #[test]
    fn session_inline_onclick_runs_without_any_script() {
        let (mut s, load) = session(
            "<div onclick=\"console.log('div', event.target.id)\">\
             <button id=b onclick=\"this.setAttribute('data-n', event.type)\">x</button></div>",
        );
        assert_eq!(load.executed, 0);
        let b = by_id(&s.document(), "b");
        let out = s.dispatch_event(b, "click");
        assert_eq!(texts(&out.console), ["div b"]);
        assert_eq!(s.document().get_attribute(b, "data-n"), Some("click"));
    }

    #[test]
    fn session_handler_throw_is_captured_and_session_survives() {
        let (mut s, _) = session(
            "<button id=b onclick=\"console.log('inline')\">x</button><script>\
             document.getElementById('b').addEventListener('click', function(){ \
             throw new Error('boom'); });</script>",
        );
        let b = by_id(&s.document(), "b");
        for _ in 0..2 {
            let out = s.dispatch_event(b, "click");
            assert_eq!(out.errors.len(), 1, "{:?}", out.errors);
            assert!(out.errors[0].message.contains("boom"));
            assert_eq!(texts(&out.console), ["inline"]);
        }
        // A stale / out-of-range target is a no-op, not a panic.
        let bogus = NodeId::from_index(s.document().node_count());
        assert!(s.dispatch_event(bogus, "click").console.is_empty());
    }

    #[test]
    fn session_dispatch_drains_timers_and_microtasks() {
        // The interval exhausts the load-time timer budget; the handler's own
        // timers must still run.
        let (mut s, _) = session(
            "<button id=b>x</button><script>setInterval(function(){}, 1);\
             document.getElementById('b').addEventListener('click', function(){ \
             setTimeout(function(){ console.log('timer'); }, 0);\
             Promise.resolve().then(function(){ console.log('micro'); });\
             console.log('sync'); });</script>",
        );
        let b = by_id(&s.document(), "b");
        let out = s.dispatch_event(b, "click");
        assert_eq!(texts(&out.console), ["sync", "micro", "timer"]);
    }

    #[test]
    fn session_script_free_page_is_a_noop() {
        let html = "<p id=p>hi</p>";
        let before = starfish_html::parse(html);
        let (mut s, load) = session(html);
        assert!(s.ctx.is_none());
        assert_eq!(load.executed, 0);
        let p = by_id(&s.document(), "p");
        let out = s.dispatch_event(p, "click");
        assert!(!out.default_prevented && out.console.is_empty() && out.errors.is_empty());
        let after = s.finish();
        assert_eq!(
            after.serialize(after.root()),
            before.serialize(before.root())
        );
    }

    #[test]
    fn session_start_finish_matches_run_scripts() {
        let html = "<body onload=\"console.log('load')\"><p id=p>a</p><script>\
             document.getElementById('p').textContent='b'; console.log('s');\
             setTimeout(function(){ document.body.setAttribute('data-t', '1'); }, 5);\
             undefinedFn();</script>";
        let (doc, a) = run(html);
        let (s, b) = session(html);
        let doc2 = s.finish();
        assert_eq!(doc.serialize(doc.root()), doc2.serialize(doc2.root()));
        assert_eq!(a.console, b.console);
        assert_eq!(a.executed, b.executed);
        assert_eq!(a.errors.len(), b.errors.len());
        // An `onclick`-only page keeps `run_scripts`' context-free fast path.
        let (_d, out) = run("<button onclick=\"console.log(1)\">x</button>");
        assert!(out.console.is_empty() && out.executed == 0);
    }

    // --- E79-M3: real-time clock + dispatch_event_with ---

    fn rt_session(html: &str) -> (ScriptSession, ScriptOutcome) {
        let base = Url::parse("file:///x/index.html").unwrap();
        let doc = starfish_html::parse(html);
        ScriptSession::start_realtime(doc, &base, Rc::new(LocalLoader), Rc::new(Vec::new()), 800.0)
    }

    /// `data-n` of `#e` (the counter the test pages keep there).
    fn data_n(s: &ScriptSession) -> Option<String> {
        let d = s.document();
        d.get_attribute(by_id(&d, "e"), "data-n")
            .map(str::to_string)
    }

    const COUNTER: &str = "<p id=e></p><script>var n=0, el=document.getElementById('e');\
         function bump(){ n++; el.setAttribute('data-n', n); }";

    #[test]
    fn realtime_interval_ticks_with_advance() {
        let (mut s, _) = rt_session(&format!("{COUNTER} setInterval(bump, 100);</script>"));
        assert_eq!(data_n(&s), None);
        s.advance(250.0);
        assert_eq!(data_n(&s).as_deref(), Some("2"));
        s.advance(100.0); // clock 350: the tick due at 300 runs
        assert_eq!(data_n(&s).as_deref(), Some("3"));
        s.advance(0.0);
        assert_eq!(data_n(&s).as_deref(), Some("3"));
        // Sub-millisecond steps accumulate: 350 + 100 * 0.5 = 400.
        for _ in 0..100 {
            s.advance(0.5);
        }
        assert_eq!(data_n(&s).as_deref(), Some("4"));
    }

    #[test]
    fn realtime_start_runs_only_zero_delay_timers() {
        let (mut s, load) = rt_session(
            "<script>setTimeout(function(){ console.log('zero'); \
             setTimeout(function(){ console.log('chained'); }, 0); }, 0);\
             setTimeout(function(){ console.log('fifty'); }, 50);</script>",
        );
        assert_eq!(texts(&load.console), ["zero", "chained"]);
        assert!(s.advance(49.0).console.is_empty());
        assert_eq!(texts(&s.advance(1.0).console), ["fifty"]);
        assert!(s.advance(1000.0).console.is_empty());
    }

    #[test]
    fn realtime_advance_orders_timers_and_runs_nested_ones_in_window() {
        let (mut s, _) = rt_session(
            "<script>setTimeout(function(){ console.log('c30'); }, 30);\
             setTimeout(function(){ console.log('a10');\
               setTimeout(function(){ console.log('b25'); }, 15);\
               setTimeout(function(){ console.log('late'); }, 95); }, 10);\
             setTimeout(function(){ console.log('d100'); }, 100);</script>",
        );
        let out = s.advance(100.0);
        assert_eq!(texts(&out.console), ["a10", "b25", "c30", "d100"]);
        assert!(out.errors.is_empty() && !out.default_prevented);
        assert_eq!(texts(&s.advance(5.0).console), ["late"]); // due at 105
    }

    #[test]
    fn realtime_clear_interval_inside_callback_stops_it() {
        let (mut s, _) = rt_session(&format!(
            "{COUNTER} var id=setInterval(function(){{ bump(); if(n==2) clearInterval(id); }}, 10);\
             </script>"
        ));
        s.advance(1000.0);
        assert_eq!(data_n(&s).as_deref(), Some("2"));
        s.advance(1000.0);
        assert_eq!(data_n(&s).as_deref(), Some("2"));
    }

    #[test]
    fn realtime_raf_loop_runs_once_per_advance() {
        let (mut s, _) = rt_session(&format!(
            "{COUNTER} function f(ts){{ bump(); console.log(ts); requestAnimationFrame(f); }}\
             requestAnimationFrame(f);</script>"
        ));
        assert_eq!(data_n(&s), None);
        assert_eq!(texts(&s.advance(16.0).console), ["16"]);
        assert_eq!(texts(&s.advance(1000.0).console), ["1016"]);
        s.advance(0.0);
        assert_eq!(data_n(&s).as_deref(), Some("3"));
    }

    #[test]
    fn realtime_zero_interval_is_bounded() {
        let (mut s, _) = rt_session(&format!("{COUNTER} setInterval(bump, 0);</script>"));
        s.advance(10.0);
        let n: u32 = data_n(&s).unwrap().parse().unwrap();
        assert!((1..=dom::timer::MAX_TIMER_CALLBACKS).contains(&n), "{n}");
    }

    #[test]
    fn dispatch_event_with_carries_init_fields() {
        let (mut s, _) = session(
            "<input id=i><script>var i=document.getElementById('i');\
             i.addEventListener('keydown', function(e){ console.log(e.type, e.key, e.target.id); });\
             i.addEventListener('input', function(e){ console.log(e.data, e.inputType); });\
             </script>",
        );
        let i = by_id(&s.document(), "i");
        let out = s.dispatch_event_with(i, "keydown", &[("key", "a")]);
        assert_eq!(texts(&out.console), ["keydown a i"]);
        let out = s.dispatch_event_with(i, "input", &[("data", "a"), ("inputType", "insertText")]);
        assert_eq!(texts(&out.console), ["a insertText"]);
        assert_eq!(
            texts(&s.dispatch_event(i, "keydown").console),
            ["keydown  i"] // E107-M4: a KeyboardEvent's `key` defaults to
        );
    }

    #[test]
    fn advance_is_a_noop_outside_realtime_mode() {
        let (mut s, _) = session(&format!("{COUNTER} setInterval(bump, 100);</script>"));
        let before = s.document().serialize(s.document().root());
        let out = s.advance(1000.0);
        assert!(out.console.is_empty() && out.errors.is_empty());
        assert_eq!(s.document().serialize(s.document().root()), before);
        // Nor on a context-free session.
        let (mut s, _) = rt_session("<p>hi</p>");
        assert!(s.ctx.is_none() && s.advance(1000.0).console.is_empty());
    }

    #[test]
    fn realtime_dispatch_leaves_later_timers_for_advance() {
        let (mut s, _) = rt_session(
            "<button id=b>x</button><script>\
             document.getElementById('b').addEventListener('click', function(){ \
             setTimeout(function(){ console.log('g'); }, 500);\
             setTimeout(function(){ console.log('now'); }, 0);\
             Promise.resolve().then(function(){ console.log('micro'); }); });</script>",
        );
        s.advance(40.0);
        let b = by_id(&s.document(), "b");
        assert_eq!(
            texts(&s.dispatch_event(b, "click").console),
            ["micro", "now"]
        );
        assert!(s.advance(499.0).console.is_empty());
        assert_eq!(texts(&s.advance(1.0).console), ["g"]);
    }

    // --- E80-M1: form IDL properties + performance.now() ---

    #[test]
    fn form_idl_defaults_and_round_trips() {
        let (doc, out) = run(
            "<input id=i><textarea id=t></textarea><button id=b>x</button><p id=p></p>\
             <select id=s><option id=o>One</option></select>\
             <script>var g=function(x){return document.getElementById(x);};\
             var i=g('i'), t=g('t'), b=g('b'), p=g('p');\
             console.log([i.value, i.checked, i.disabled, i.readOnly, i.type, i.name, \
               i.placeholder].join('|'));\
             console.log([t.value, t.checked, t.disabled, t.readOnly, t.type, t.name, \
               t.placeholder].join('|'));\
             console.log([b.value, b.type, b.disabled, g('o').value, g('s').value].join('|'));\
             i.value='v'; i.checked=true; i.disabled=true; i.readOnly=true; i.type='CheckBox';\
             i.name='n'; i.placeholder='ph';\
             console.log([i.value, i.checked, i.disabled, i.readOnly, i.type, i.name, \
               i.placeholder].join('|'));\
             i.checked=false; i.disabled=false; i.readOnly=false; i.value=null;\
             console.log([i.value, i.checked, i.disabled, i.readOnly].join('|'));\
             t.disabled=true; t.readOnly=true; t.name='tn'; t.placeholder='tp';\
             console.log([t.disabled, t.readOnly, t.name, t.placeholder].join('|'));\
             console.log([p.value, p.checked, p.type, p.name].join('|'));\
             p.value=5; p.name='x'; console.log(p.value + '|' + p.name + '|' + \
               p.hasAttribute('value') + p.hasAttribute('name'));</script>",
        );
        assert!(out.errors.is_empty(), "{:?}", out.errors);
        assert_eq!(
            texts(&out.console),
            [
                "|false|false|false|text||",
                "||false|false|textarea||",
                "|submit|false|One|One", // E101-M6: a select's value is its option's
                // E114-M3: a type change out of the value mode "value"
                // writes the dirty value to the attribute.
                "v|true|true|true|checkbox|n|ph",
                "|false|false|false",
                "true|true|tn|tp",
                "|||",
                "5|x|falsefalse",
            ]
        );
        let i = by_id(&doc, "i");
        assert_eq!(doc.get_attribute(i, "value"), Some(""));
        assert_eq!(doc.get_attribute(i, "type"), Some("CheckBox"));
        for a in ["checked", "disabled", "readonly"] {
            assert_eq!(doc.get_attribute(i, a), None, "{a}");
        }
        assert_eq!(doc.get_attribute(by_id(&doc, "t"), "readonly"), Some(""));
    }

    #[test]
    fn option_constructor_splits_default_and_selectedness() {
        // E114-M5: `new Option(text, value, defaultSelected, selected)`.
        let (_, out) = run(
            "<script>var a = new Option('a', 'x', true, false), b = new Option('b', 'y', false, true);\
             console.log(a.defaultSelected, a.selected, b.defaultSelected, b.selected);</script>",
        );
        assert_eq!(texts(&out.console), ["true false false true"]);
    }

    #[test]
    fn checked_is_apart_from_the_attribute() {
        // E114-M1: `checked` sets the dirty checkedness; the attribute is
        // `defaultChecked` and no longer moves it.
        let (doc, out) = run(
            "<input id=c type=checkbox><script>var c=document.getElementById('c');\
             c.checked=true; console.log(c.hasAttribute('checked'), c.checked);\
             c.checked=false; console.log(c.hasAttribute('checked'), c.checked);\
             c.setAttribute('checked', ''); console.log(c.checked, c.defaultChecked);</script>",
        );
        assert_eq!(texts(&out.console), ["false true", "false false", "false true"]);
        let c = by_id(&doc, "c");
        assert_eq!(doc.get_attribute(c, "checked"), Some(""));
        assert!(!doc.checkedness(c));
    }

    #[test]
    fn textarea_value_is_apart_from_its_text() {
        // E114-M1: the text is the default value; `value` sets the dirty one.
        let (doc, out) = run(
            "<textarea id=t>old</textarea><script>var t=document.getElementById('t');\
             console.log(t.value); t.value='a\\nb';\
             console.log(t.value === 'a\\nb', t.textContent, t.childNodes.length, \
               t.hasAttribute('value'));\
             t.value=''; console.log(t.value === '', t.defaultValue);\
             t.value='x\\ny'; console.log(t.value === 'x\\ny');</script>",
        );
        assert_eq!(texts(&out.console), ["old", "true old 1 false", "true old", "true"]);
        let t = by_id(&doc, "t");
        let kids = doc.children(t);
        assert_eq!(kids.len(), 1);
        assert!(matches!(doc.kind(kids[0]), starfish_dom::NodeKind::Text(s) if &**s == "old"));
        assert_eq!(doc.control_value(t), "x\ny");
    }

    #[test]
    fn input_listener_sees_the_value_the_host_set() {
        let (mut s, _) = session(
            "<input id=i><script>document.getElementById('i').addEventListener('input', \
             function(e){ console.log(e.target.value); e.target.value += '!'; });</script>",
        );
        let i = by_id(&s.document(), "i");
        s.document_mut().set_control_value(i, "typed"); // E114-M1: what typing sets
        let before = s.document().mutation_version();
        assert_eq!(texts(&s.dispatch_event(i, "input").console), ["typed"]);
        assert_eq!(s.document().control_value(i), "typed!");
        assert_eq!(s.document().get_attribute(i, "value"), None);
        assert!(s.document().mutation_version() > before);
    }

    #[test]
    fn performance_now_is_the_virtual_clock() {
        let (mut s, load) = rt_session(
            "<button id=b>x</button><script>console.log(typeof performance.now(), \
             performance.now());\
             document.getElementById('b').addEventListener('click', function(){ \
             console.log(performance.now()); });\
             requestAnimationFrame(function(ts){ console.log(ts === performance.now()); });\
             </script>",
        );
        assert_eq!(texts(&load.console), ["number 0"]);
        let b = by_id(&s.document(), "b");
        assert_eq!(texts(&s.dispatch_event(b, "click").console), ["0"]);
        assert_eq!(texts(&s.advance(250.0).console), ["true"]);
        assert_eq!(texts(&s.dispatch_event(b, "click").console), ["250"]);
        s.advance(16.0);
        assert_eq!(texts(&s.dispatch_event(b, "click").console), ["266"]);
    }

    #[test]
    fn a_script_that_waits_for_the_clock_goes_on() {
        let (mut s, load) = rt_session(
            "<button id=b>x</button><script>let last = 0; const wait = (ms) => { const t = performance.now(); console.log(t >= last);\
             while (performance.now() < t + ms); last = performance.now(); console.log(last - t < ms + 5) };\
             wait(50); setTimeout(() => console.log('timer'), 20); b.onclick = () => wait(100)</script>",
        );
        assert_eq!(texts(&load.console), ["true", "true"]);
        let b = by_id(&s.document(), "b");
        assert_eq!(texts(&s.dispatch_event(b, "click").console), ["true", "true", "timer"]);
        s.advance(16.0);
        assert_eq!(texts(&s.dispatch_event(b, "click").console), ["true", "true"]);
    }

    // --- E81-M2: script -> shell requests ---

/// E108-M2: `on<type>` handlers keep their place among the listeners, follow
    /// their attribute, and `<body>` has the window's.
    #[test]
    fn event_handlers_are_listeners_with_a_place() {
        let (_, out) = session(
            "<body onload=\"console.log('load', this === window)\"><form><input id=i onclick=\"console.log(typeof elements)\"></form><script>\
             var o = [], d = document.createElement('div');\
             d.addEventListener('click', function () { o.push('a') });\
             d.onclick = function () { o.push('h') };\
             d.addEventListener('click', function () { o.push('b') });\
             d.click(); d.onclick = function () { o.push('h2') }; d.click();\
             d.onclick = null; d.click(); d.setAttribute('onclick', 'o.push(\\'attr\\')'); d.click();\
             console.log(o.join(), document.body.onload === onload, 'onclick' in d, 'ontouchstart' in d);\
             document.getElementById('i').click();</script>",
        );
        assert_eq!(texts(&out.console), ["a,h,b,a,h2,b,a,b,a,b,attr true true false", "object", "load true"]);
    }

    /// E150-M6: a throw of a listener that no handler takes is an error of the page,
    /// also when a script or the load fires the event.
    #[test]
    fn uncaught_errors_of_listeners_are_reported() {
        let (_, out) = run(
            "<body onload='noFunction()'><p id=p></p><script>\
             const p = document.getElementById('p'), t = (s) => () => { throw new Error(s) };\
             p.addEventListener('x', t('listener')); p.dispatchEvent(new Event('x'));\
             setTimeout(() => p.dispatchEvent(new Event('x')));\
             document.addEventListener('DOMContentLoaded', t('dcl')); reportError(new Error('own'));\
             new MutationObserver(t('observer')).observe(p, { attributes: true }); p.title = 1;\
             const a = new AbortController(); a.signal.onabort = t('abort'); a.abort();\
             </script>",
        );
        let said = out.errors.iter().map(|e| e.message.split(" (").next().unwrap());
        let said: Vec<&str> = said.collect();
        let want = "Error: listener|Error: own|Error: abort|Error: observer|Error: dcl\
                    |ReferenceError: noFunction is not defined|Error: listener";
        assert_eq!(said.join("|"), want);
        let (_, out) = run(
            "<p id=p></p><script>onerror = () => true; const p = document.getElementById('p');\
             p.onclick = () => { throw 1 }; p.click()</script>",
        );
        assert!(out.errors.is_empty(), "taken by the handler: {:?}", out.errors);
    }

    /// E150-M8: a microtask that throws does not take the others away, and errors are
    /// told in their order.
    #[test]
    fn microtasks_run_after_one_that_throws() {
        let (_, out) = run(
            "<p id=p></p><script>const p = document.getElementById('p');\
             const say = (s) => () => console.log(s);\
             p.onclick = () => { throw 'listener' }; p.click();\
             new MutationObserver(say('observer')).observe(p, { attributes: true });\
             queueMicrotask(() => { queueMicrotask(say('late')); throw 'one' });\
             queueMicrotask(() => { throw 'two' }); Promise.resolve().then(say('then'));\
             p.title = 1; throw 'script'</script>",
        );
        assert_eq!(texts(&out.console), ["then", "observer", "late"]);
        let said = out.errors.iter().map(|e| e.message.lines().next().unwrap());
        assert_eq!(said.collect::<Vec<_>>(), ["\"listener\"", "\"script\"", "\"one\"", "\"two\""]);
    }

    /// E108-M2: what nothing caught goes to `onerror` and `unhandledrejection`
    /// first; what they cancel is no error of the page.
    #[test]
    fn uncaught_errors_reach_the_window_first() {
        let (_, out) = session(
            "<script>onerror = function (m, s, l, c, e) { console.log(arguments.length, m, e.message); return true };\
             addEventListener('unhandledrejection', function (e) { console.log('unhandled', e.reason); e.preventDefault() });\
             setTimeout(function () { throw new Error('boom') }, 1);\
             Promise.reject('r1'); Promise.reject('r2').catch(function () {});\
             performance.mark('a', { startTime: 1 }); performance.measure('m', 'a');\
             console.log(performance.getEntriesByType('measure')[0].startTime);</script>\
             <script>throw new TypeError('late')</script>",
        );
        assert_eq!(
            texts(&out.console),
            ["1", "5 Uncaught TypeError: late late", "unhandled r1", "5 Uncaught Error: boom boom"]
        );
        assert!(out.errors.is_empty(), "{:?}", out.errors);
        let (_, out) = session("<script>Promise.reject(new Error('lost'))</script>");
        assert_eq!(out.errors.len(), 1, "{:?}", out.errors);
        assert!(out.errors[0].message.starts_with("Uncaught (in promise) Error: lost"));
    }

    fn http_session(html: &str) -> (ScriptSession, ScriptOutcome) {
        let base = Url::parse("http://example.com/dir/a.html").unwrap();
        let doc = starfish_html::parse(html);
        ScriptSession::start(doc, &base, Rc::new(LocalLoader), Rc::new(Vec::new()), 800.0)
    }

    fn nav(url: &str) -> HostRequest {
        let asker = Asker { origin: "http://example.com".into(), csp: None };
        HostRequest::Navigate(Url::parse(url).unwrap(), Some(asker), false)
    }

    /// E233-M1: as it loads.
    fn nav_early(url: &str) -> HostRequest {
        match nav(url) {
            HostRequest::Navigate(url, asker, _) => HostRequest::Navigate(url, asker, true),
            other => other,
        }
    }

    #[test]
    fn requests_location_navigation_resolves_against_base() {
        let (mut s, load) = http_session(
            "<script>location.href = 'b.html'; location.assign('/c'); \
             location.replace('http://o.test/d'); location.reload(); \
             console.log(location.href);</script>",
        );
        assert!(load.errors.is_empty(), "{:?}", load.errors);
        // Nothing is acted on here: the getter still reports the old URL.
        assert_eq!(texts(&load.console), ["http://example.com/dir/a.html"]);
        assert_eq!(
            s.take_requests(),
            [
                nav_early("http://example.com/dir/b.html"),
                nav_early("http://example.com/c"),
                nav_early("http://o.test/d"),
                HostRequest::Reload,
            ]
        );
        assert!(s.take_requests().is_empty()); // drained
    }

    #[test]
    fn requests_location_assignment_and_hash() {
        let (mut s, load) = http_session(
            "<script>location = 'l'; window.location = 'w'; document.location = 'd'; \
             location.hash = '#x'; \
             console.log(typeof location.assign, document.location === location);</script>",
        );
        assert!(load.errors.is_empty(), "{:?}", load.errors);
        assert_eq!(texts(&load.console), ["function true"]);
        assert_eq!(
            s.take_requests(),
            [
                nav_early("http://example.com/dir/l"),
                nav_early("http://example.com/dir/w"),
                nav_early("http://example.com/dir/d"),
                // E85-M3: a fragment assignment is a same-document entry.
                HostRequest::PushState {
                    url: Url::parse("http://example.com/dir/a.html#x").unwrap(),
                    replace: true, // E233-M1: it did not load yet
                    id: 0,
                    jump: true,
                },
            ]
        );
    }

    #[test]
    fn requests_invalid_url_throws_and_queues_nothing() {
        let (mut s, load) = http_session(
            "<script>try { location.href = 'http://['; } catch (e) { \
             console.log(e.name); } location.assign('http://[');</script>",
        );
        assert_eq!(texts(&load.console), ["SyntaxError"]);
        assert_eq!(load.errors.len(), 1);
        assert!(s.take_requests().is_empty());
    }

    #[test]
    fn requests_history() {
        let (mut s, load) = http_session(
            "<script>history.back(); history.forward(); history.go(-2); \
             history.go(0); history.go();</script>",
        );
        assert!(load.errors.is_empty(), "{:?}", load.errors);
        assert_eq!(
            s.take_requests(),
            [
                HostRequest::HistoryGo(-1),
                HostRequest::HistoryGo(1),
                HostRequest::HistoryGo(-2),
                HostRequest::Reload,
                HostRequest::Reload,
            ]
        );
    }

    #[test]
    fn requests_focus_blur_and_active_element() {
        let (mut s, load) = http_session(
            "<body><input id=a><input id=b><script>\
             var a = document.getElementById('a'), b = document.getElementById('b');\
             console.log(document.activeElement === document.body, document.hasFocus());\
             a.blur(); a.focus();\
             console.log(document.activeElement === document.body);\
             b.addEventListener('click', function(){ \
             console.log(document.activeElement === a); b.blur(); a.blur(); });</script>",
        );
        assert!(load.errors.is_empty(), "{:?}", load.errors);
        // blur() on a non-focused element queues nothing; E108-M5: focus()
        // moves the focus at once and tells the embedder.
        assert_eq!(texts(&load.console), ["true true", "false"]);
        let (a, b) = (by_id(&s.document(), "a"), by_id(&s.document(), "b"));
        assert_eq!(s.take_requests(), [HostRequest::Focused(Some(a))]);
        assert_eq!(texts(&s.dispatch_event(b, "click").console), ["true"]);
        assert_eq!(s.take_requests(), [HostRequest::Focused(None)]);
    }

    #[test]
    fn requests_from_a_click_handler_show_up_after_dispatch() {
        let (mut s, _) =
            http_session("<button id=b onclick=\"location.href='next.html'\">x</button>");
        assert!(s.take_requests().is_empty());
        let b = by_id(&s.document(), "b");
        s.dispatch_event(b, "click");
        assert_eq!(s.take_requests(), [nav("http://example.com/dir/next.html")]);
        assert!(s.take_requests().is_empty());
    }

    #[test]
    fn requests_script_free_session_and_one_shot_run() {
        let (mut s, _) = http_session("<p>hi</p>");
        assert!(s.ctx.is_none() && s.take_requests().is_empty());
        // One-shot: the requests are dropped, the document is what it was.
        let html = "<p id=p>a</p><script>location.href='x'; history.back(); \
             document.getElementById('p').focus();</script>";
        let before = starfish_html::parse(html);
        let (doc, out) = run(html);
        assert!(out.errors.is_empty(), "{:?}", out.errors);
        assert_eq!(doc.serialize(doc.root()), before.serialize(before.root()));
    }

    // --- E85-M3: History API ---

    fn pushed(url: &str, replace: bool, id: u32) -> HostRequest {
        let url = Url::parse(url).unwrap();
        HostRequest::PushState { url, replace, id, jump: false }
    }

    #[test]
    fn history_push_and_replace_state() {
        let (mut s, load) = http_session(
            "<script>console.log(history.state, history.length);\
             history.pushState({n: 1}, '', '/b?x=1#h');\
             console.log(location.pathname, location.search, location.hash, location.href);\
             console.log(document.URL, history.state.n, history.length);\
             history.replaceState({n: 2}, '', 'c');\
             console.log(location.href, history.state.n, history.length);\
             history.pushState(null, '');\
             console.log(location.href, history.state, history.length);</script>",
        );
        assert!(load.errors.is_empty(), "{:?}", load.errors);
        assert_eq!(
            texts(&load.console),
            [
                "null 1",
                "/b ?x=1 #h http://example.com/b?x=1#h",
                "http://example.com/b?x=1#h 1 2",
                // relative to the CURRENT (pushed) URL, not the document base
                "http://example.com/c 2 2",
                "http://example.com/c null 3",
            ]
        );
        assert_eq!(
            s.take_requests(),
            [
                pushed("http://example.com/b?x=1#h", false, 1),
                pushed("http://example.com/c", true, 1),
                pushed("http://example.com/c", false, 2),
            ]
        );
    }

    #[test]
    fn history_push_state_cross_origin_throws() {
        let (mut s, load) = http_session(
            "<script>['http://o.test/x', 'https://example.com/x', 'http://example.com:81/x']\
             .forEach(function(u){ try { history.pushState({}, '', u); } catch (e) { \
             console.log(e.name, location.href, history.state, history.length); } });</script>",
        );
        assert!(load.errors.is_empty(), "{:?}", load.errors);
        let line = "SecurityError http://example.com/dir/a.html null 1";
        assert_eq!(texts(&load.console), [line, line, line]);
        assert!(s.take_requests().is_empty());
    }

    #[test]
    fn history_traverse_fires_popstate_with_the_stored_state() {
        let (mut s, load) = http_session(
            "<script>var a = {n: 1};\
             history.pushState(a, '', '/a'); history.pushState({n: 2}, '', '/b');\
             window.addEventListener('popstate', function(e){ console.log('listener', \
               e.type, e.state === a, e.state === history.state, e.target === window, \
               location.href, document.URL); });\
             window.onpopstate = function(e){ e.preventDefault(); console.log('on', e.state); };\
             window.addEventListener('hashchange', function(){ console.log('hash'); });</script>",
        );
        assert!(load.errors.is_empty(), "{:?}", load.errors);
        let url_a = Url::parse("http://example.com/a").unwrap();
        let out = s.traverse(&url_a, Some(1), false);
        assert!(out.errors.is_empty() && !out.default_prevented);
        assert_eq!(
            texts(&out.console),
            [
                // E144-M7: the state is a structured clone.
                "listener popstate false true true http://example.com/a http://example.com/a",
                "on [object Object]",
            ]
        );
        // No state / an id the session never issued: null, no panic.
        let base = Url::parse("http://example.com/dir/a.html").unwrap();
        for id in [None, Some(99)] {
            let out = s.traverse(&base, id, false);
            assert_eq!(
                texts(&out.console),
                [
                    "listener popstate false true true http://example.com/dir/a.html \
                     http://example.com/dir/a.html",
                    "on null",
                ]
            );
        }
        assert_eq!(s.take_requests().len(), 2); // only the two pushes
    }

    #[test]
    fn history_traverse_fires_hashchange_after_popstate() {
        let (mut s, _) = http_session(
            "<script>window.onpopstate = function(){ console.log('pop'); };\
             window.onhashchange = function(e){ console.log('on', e.oldURL, e.newURL); };\
             addEventListener('hashchange', function(e){ console.log(e.type, location.hash); });\
             addEventListener('popstate', function(){ throw new Error('boom'); });</script>",
        );
        let x = Url::parse("http://example.com/dir/a.html#x").unwrap();
        let out = s.traverse(&x, Some(1), true);
        assert_eq!(
            texts(&out.console),
            [
                "pop",
                "on http://example.com/dir/a.html http://example.com/dir/a.html#x",
                "hashchange #x",
            ]
        );
        assert_eq!(out.errors.len(), 1, "{:?}", out.errors);
        // Same fragment (other path): popstate only.
        let y = Url::parse("http://example.com/y#x").unwrap();
        assert_eq!(texts(&s.traverse(&y, Some(2), true).console), ["pop"]);
    }

    #[test]
    fn history_location_hash_setter() {
        let (mut s, load) = http_session(
            "<script>history.replaceState({n: 1}, '');\
             addEventListener('hashchange', function(e){ \
               console.log(e.oldURL, e.newURL, history.state); });\
             location.hash = 'x'; location.hash = '#x'; location.hash = 'x';\
             console.log(location.hash, history.length);</script>",
        );
        assert!(load.errors.is_empty(), "{:?}", load.errors);
        assert_eq!(
            texts(&load.console),
            [
                // E233-M1: as it loads, in the place of its entry; the event comes later.
                "#x 1",
                "http://example.com/dir/a.html http://example.com/dir/a.html#x null",
            ]
        );
        assert_eq!(
            s.take_requests(),
            [
                pushed("http://example.com/dir/a.html", true, 0),
                HostRequest::PushState {
                    url: Url::parse("http://example.com/dir/a.html#x").unwrap(),
                    replace: true,
                    id: 0,
                    jump: true,
                },
            ]
        );
    }

    #[test]
    fn history_traverse_on_a_script_free_session_is_a_noop() {
        let (mut s, _) = http_session("<p>hi</p>");
        let out = s.traverse(&Url::parse("http://example.com/z").unwrap(), Some(3), false);
        assert!(s.ctx.is_none() && out.console.is_empty() && out.errors.is_empty());
    }

    // --- E82-M2: host mouse events ---

    #[test]
    fn mouse_event_carries_numeric_fields() {
        let (mut s, _) = session(
            "<a id=a>x</a><script>\
             document.getElementById('a').addEventListener('mousedown', function(e){ \
             console.log(e.clientX === 12, e.clientY === 34, e.pageX === 12, e.pageY === 134,\
               e.screenX === 12, e.y === 34, e.button === 0, e.buttons === 1, e.detail === 2,\
               typeof e.clientX, typeof e.button, e.type, e instanceof Event);\
             e.preventDefault(); });</script>",
        );
        let a = by_id(&s.document(), "a");
        let out = s.dispatch_mouse_event(a, "mousedown", (12.0, 34.5), (12.0, 134.5), 0, 1, 2);
        assert!(out.errors.is_empty(), "{:?}", out.errors);
        assert_eq!(
            texts(&out.console),
            ["true true true true true true true true true number number mousedown true"]
        );
        assert!(out.default_prevented && out.errors.is_empty());
        let out = s.dispatch_mouse_event(a, "mouseup", (0.0, 0.0), (0.0, 0.0), 0, 0, 1);
        assert!(!out.default_prevented);
    }

    #[test]
    fn mousemove_bubbles_but_mouseenter_stays_on_target() {
        let (mut s, _) = session(
            "<div id=p onmouseenter=\"console.log('p inline')\">\
             <span id=c onmouseenter=\"console.log('c inline', event.bubbles)\">x</span></div>\
             <script>var p=document.getElementById('p'), c=document.getElementById('c');\
             p.addEventListener('mousemove', function(e){ \
               console.log(e.target.id, e.currentTarget.id, e.bubbles, e.clientX); });\
             p.addEventListener('mouseenter', function(){ console.log('p listener'); });\
             c.addEventListener('mouseenter', function(e){ \
               console.log('c listener', e.bubbles, e.target.id); });</script>",
        );
        let c = by_id(&s.document(), "c");
        let at = (3.0, 4.0);
        let out = s.dispatch_mouse_event(c, "mousemove", at, at, 0, 0, 0);
        assert_eq!(texts(&out.console), ["c p true 3"]);
        let out = s.dispatch_mouse_event(c, "mouseenter", at, at, 0, 0, 0);
        assert_eq!(
            texts(&out.console),
            ["c inline false", "c listener false c"]
        );
    }

    #[test]
    fn mouse_event_on_script_free_session_is_a_noop() {
        let (mut s, _) = session("<p id=p>hi</p>");
        let p = by_id(&s.document(), "p");
        let out = s.dispatch_mouse_event(p, "mousedown", (1.0, 2.0), (1.0, 2.0), 0, 1, 1);
        assert!(s.ctx.is_none() && !out.default_prevented);
        assert!(out.console.is_empty() && out.errors.is_empty());
    }

    // --- E86-M3: globals HTTPS sites use ---

    /// Keeps `document.cookie` writes as (document URL, cookie); `cookies(url)`
    /// joins the `name=value` parts written for that URL.
    #[derive(Default)]
    struct CookieLoader(RefCell<Vec<(Url, String)>>);

    impl ResourceLoader for CookieLoader {
        fn fetch(&self, url: &Url) -> Result<starfish_net::Resource, starfish_net::LoadError> {
            Err(starfish_net::LoadError::UnsupportedScheme(
                url.scheme().to_string(),
            ))
        }
        fn cookies(&self, url: &Url) -> String {
            let jar = self.0.borrow();
            let pairs: Vec<&str> = jar
                .iter()
                .filter(|(u, _)| u == url)
                .filter_map(|(_, c)| c.split(';').next())
                .collect();
            pairs.join("; ")
        }
        fn set_cookie(&self, url: &Url, cookie: &str) {
            self.0.borrow_mut().push((url.clone(), cookie.to_string()));
        }
    }

    /// Console lines of `html` run at `base` through `loader` (no errors).
    fn lines_at(html: &str, base: &str, loader: &dyn ResourceLoader) -> Vec<String> {
        let (_doc, out) = run_with_loader(html, &Url::parse(base).unwrap(), loader);
        assert!(out.errors.is_empty(), "script errors: {:?}", out.errors);
        out.console.iter().map(|m| m.text.clone()).collect()
    }

    #[test]
    fn document_cookie_reads_and_writes_through_the_loader() {
        let loader = CookieLoader::default();
        let lines = lines_at(
            "<script>document.cookie = 'a=1; path=/'; document.cookie = 'b=2';\
             console.log(document.cookie)</script>",
            "https://example.com/p",
            &loader,
        );
        assert_eq!(lines, ["a=1; b=2"]);
        let url = Url::parse("https://example.com/p").unwrap();
        assert_eq!(loader.0.borrow()[0], (url, "a=1; path=/".to_string()));
    }

    #[test]
    fn document_cookie_without_a_jar_is_empty() {
        assert_eq!(
            log_of("<script>document.cookie = 'a=1'; console.log(JSON.stringify(document.cookie))</script>"),
            "\"\""
        );
    }

    #[test]
    fn document_cookie_reaches_the_loader_from_a_session_handler() {
        let loader = Rc::new(CookieLoader::default());
        let doc = starfish_html::parse(
            "<button id=b>x</button><script>document.getElementById('b')\
             .addEventListener('click', function(){ document.cookie = 'k=v';\
             console.log(document.cookie); });</script>",
        );
        let base = Url::parse("https://example.com/").unwrap();
        let (mut s, _) =
            ScriptSession::start(doc, &base, loader.clone(), Rc::new(Vec::new()), 800.0);
        let b = by_id(&s.document(), "b");
        let out = s.dispatch_event(b, "click");
        assert!(out.errors.is_empty(), "{:?}", out.errors);
        assert_eq!(texts(&out.console), ["k=v"]);
        assert_eq!(loader.0.borrow().len(), 1);
    }

    #[test]
    fn an_event_that_a_page_sends_again_is_its_own() {
        let doc = starfish_html::parse(
            "<p id=a></p><p id=b></p><script>let e; a.onclick = (x) => { e = x; console.log(e.isTrusted) };\
             b.onclick = () => console.log(e.isTrusted, e.target.id); a.onkeydown = () => b.dispatchEvent(e)</script>",
        );
        let base = Url::parse("https://example.com/").unwrap();
        let (mut s, _) = ScriptSession::start(doc, &base, Rc::new(starfish_net::DataLoader), Rc::new(Vec::new()), 800.0);
        let a = by_id(&s.document(), "a");
        assert_eq!(texts(&s.dispatch_event(a, "click").console), ["true"]);
        assert_eq!(texts(&s.dispatch_event(a, "keydown").console), ["false b"]);
    }

    #[test]
    fn a_frame_is_as_secure_as_its_page() {
        let html = "<iframe srcdoc=''></iframe><script>onload = () => {\
                    const f = frames[0]; console.log(f.isSecureContext, 'onpointerrawupdate' in f, 'getCoalescedEvents' in f.PointerEvent.prototype) }</script>";
        for (url, says) in [("https://example.com/", "true true true"), ("http://example.com/", "false false false")] {
            let (_, out) = ScriptSession::start(
                starfish_html::parse(html),
                &Url::parse(url).unwrap(),
                Rc::new(starfish_net::DataLoader),
                Rc::new(Vec::new()),
                800.0,
            );
            assert_eq!(texts(&out.console), [says], "{url}");
        }
    }

    #[test]
    fn is_secure_context_follows_the_document_url() {
        let check = |base| {
            lines_at(
                "<script>console.log(isSecureContext, window.isSecureContext)</script>",
                base,
                &LocalLoader,
            )
        };
        assert_eq!(check("https://example.com/"), ["true true"]);
        assert_eq!(check("http://example.com/"), ["false false"]);
        assert_eq!(check("http://localhost:8000/"), ["true true"]);
        assert_eq!(check("http://127.0.0.1/"), ["true true"]);
        assert_eq!(check("http://[::1]/"), ["true true"]);
        assert_eq!(check("file:///x/index.html"), ["true true"]);
    }

    #[test]
    fn get_random_values_fills_and_returns_the_array() {
        let lines = lines_of(
            "<script>var a = new Uint32Array(8); var r = crypto.getRandomValues(a);\
             console.log(r === a, a.some(function(x){ return x !== 0; }));\
             var b = new Uint8Array(8); crypto.getRandomValues(b.subarray(4));\
             console.log(b[0] + b[1] + b[2] + b[3]);\
             crypto.getRandomValues(new Uint8Array(65536));\
             try { crypto.getRandomValues(new Uint8Array(65537)); console.log('no'); }\
             catch (e) { console.log(e instanceof RangeError, e.message.indexOf('QuotaExceededError') === 0); }\
             try { crypto.getRandomValues(new Float64Array(2)); console.log('no'); }\
             catch (e) { console.log(e instanceof DOMException, e.name); }</script>",
        );
        assert_eq!(lines, ["true true", "0", "true true", "true TypeMismatchError"]);
    }

    /// E106-M4: Boa's ICU4X `Intl`, with the Korean locale.
    #[cfg(feature = "intl")]
    #[test]
    fn intl_formats_in_korean() {
        let lines = lines_of(
            "<script>console.log(new Intl.DateTimeFormat('ko-KR', { timeZone: 'UTC', dateStyle: 'long' }).format(new Date(0)));\
             console.log(new Intl.NumberFormat('ko-KR').format(1234567.5), new Date(0).toLocaleTimeString('ko-KR', { timeZone: 'UTC' }));\
             console.log(['나', '가', '다'].sort(new Intl.Collator('ko').compare).join(''), new Intl.PluralRules('en').select(1));</script>",
        );
        assert_eq!(lines, ["1970년 1월 1일", "1,234,567.5 오전 12:00:00", "가나다 one"]);
    }

    /// E154-M2: the own `Intl`; what Chrome gives for the same calls.
    #[cfg(not(feature = "intl"))]
    #[test]
    fn intl_formats_numbers_dates_and_lists() {
        let lines = lines_of(
            "<script>const n = (l, v, o) => new Intl.NumberFormat(l, o).format(v), T = { timeZone: 'UTC' }, d = new Date(Date.UTC(2023, 8, 3, 15, 7, 8));\
             console.log((1234567.891).toLocaleString(), n('de', 1234.5, { style: 'currency', currency: 'EUR' }), n('ko', 12345678, { notation: 'compact' }), n('en', 0.256, { style: 'percent' }), 10n.toLocaleString());\
             console.log(n('en', 1.005, { maximumFractionDigits: 2 }), n('en', 2.5, { maximumFractionDigits: 0, roundingMode: 'halfEven' }), n('en', 999999, { notation: 'compact' }), n('en', -5, { style: 'currency', currency: 'USD', currencySign: 'accounting' }));\
             console.log(d.toLocaleDateString('ko', T), '|', d.toLocaleString('en-US', T), '|', d.toLocaleTimeString('de', T), '|', d.toLocaleDateString('ja', { ...T, dateStyle: 'full' }));\
             console.log(d.toLocaleString('en', { timeZone: 'America/New_York', timeZoneName: 'short' }), new Date(NaN).toLocaleString());\
             console.log(new Intl.RelativeTimeFormat('ko', { numeric: 'auto' }).format(-1, 'day'), new Intl.RelativeTimeFormat('en').format(3, 'weeks'), new Intl.ListFormat('en').format(['a', 'b', 'c']));\
             console.log(new Intl.PluralRules('en', { type: 'ordinal' }).select(22), new Intl.DisplayNames('ko', { type: 'region' }).of('US'), String(new Intl.Locale('zh-tw').maximize()));\
             console.log(['b', 'a', 'B', 'ä', 'A', '10', '9'].sort(new Intl.Collator('en', { numeric: true }).compare).join(''), ['z', 'é', 'e'].sort((a, b) => a.localeCompare(b)).join(''));\
             console.log([...new Intl.Segmenter('en', { granularity: 'word' }).segment('Hi, you')].filter(s => s.isWordLike).map(s => s.segment).join('|'), new Intl.NumberFormat('is').resolvedOptions().locale);\
             for (const f of [() => n('en', 1, { style: 'currency' }), () => new Intl.DateTimeFormat('en', { timeZone: '../../etc/passwd' }), () => n('x', 1), () => d.toLocaleString.call(1)]) try { f(); console.log('no'); } catch (e) { console.log(e.name); }\
             console.log(typeof Intl, String(Intl), Intl === window.Intl, Object.keys(window).includes('Intl'), Intl.NumberFormat('en') instanceof Intl.NumberFormat);</script>",
        );
        assert_eq!(
            lines,
            [
                "1,234,567.891 1.234,50\u{a0}€ 1235만 26% 10",
                "1.01 2 1M ($5.00)",
                "2023. 9. 3. | 9/3/2023, 3:07:08 PM | 15:07:08 | 2023年9月3日日曜日",
                "9/3/2023, 11:07:08 AM EDT Invalid Date",
                "어제 in 3 weeks a, b, and c",
                "two 미국 zh-Hant-TW",
                "910aAäbB eéz",
                "Hi|you en-US",
                "TypeError",
                "RangeError",
                "RangeError",
                "TypeError",
                "object [object Intl] true false true",
            ]
        );
    }

    /// E172-M1: forty languages; what Chrome gives for the same calls.
    #[cfg(not(feature = "intl"))]
    #[test]
    fn intl_formats_in_forty_languages() {
        let lines = lines_of(
            "<script>\
             const say = (...a) => console.log(a.join(' '));\
             const n = (l, v, o) => new Intl.NumberFormat(l, o).format(v), d = new Date(Date.UTC(2026, 11, 25, 9, 5)), D = (l, o) => new Intl.DateTimeFormat(l, { timeZone: 'UTC', ...o }).format(d);\
             const num = { year: 'numeric', month: '2-digit', day: '2-digit' };\
             say(D('en-CA', num), D('sv', num), D('pt-BR'), D('th'), D('ar-EG'), D('th-u-ca-gregory'));\
             say(D('ru', { month: 'long' }), D('ru', { month: 'long', day: 'numeric' }), D('fr', { hour: 'numeric', minute: '2-digit' }), D('es-MX', { timeStyle: 'short' }));\
             say([1, 2, 5, 1.5].map((v) => n('ru', v, { style: 'unit', unit: 'day', unitDisplay: 'long' })), n('en-IN', 1234567.5), n('ar-EG', -12), n('pt-PT', 1234.5), n('de-CH', 1234.5));\
             say(new Intl.RelativeTimeFormat('pl').format(-3, 'day'), new Intl.RelativeTimeFormat('ar').format(2, 'day'), new Intl.PluralRules('cs').select(3));\
             say(['z', 'ö', 'å', 'a', 'ä'].sort(new Intl.Collator('sv').compare).join(''), ['ch', 'i', 'cz', 'h'].sort(new Intl.Collator('cs').compare), ['ж', 'ё', 'е', 'a'].sort(new Intl.Collator('ru').compare).join(''));\
             say(new Intl.NumberFormat('ar-EG').resolvedOptions().numberingSystem, new Intl.DateTimeFormat('th').resolvedOptions().calendar, Intl.NumberFormat.supportedLocalesOf(['no', 'xx', 'pt-AO']));\
             say(/ GMT[+-]\\d{4} \\(.+\\)$/.test(new Date()));\
             </script>",
        );
        assert_eq!(
            lines,
            [
                "2026-12-25 2026-12-25 25/12/2026 25/12/2569 ٢٥\u{200f}/١٢\u{200f}/٢٠٢٦ 25/12/2026",
                "декабрь 25 декабря 9:05 9:05 a.m.",
                "1 день,2 дня,5 дней,1,5 дня 12,34,567.5 \u{61c}-١٢ 1234,5 1'234.5",
                "3 dni temu خلال يومين few",
                "azåäö cz,h,ch,i еёжa",
                "arab buddhist no,pt-AO",
                "true",
            ]
        );
    }

    /// E154-M3: a custom element that belongs to a form.
    #[test]
    fn element_internals_make_a_control_of_a_custom_element() {
        let lines = lines_of(
            "<form id=f><label id=l>L <x-a name=n id=a></x-a></label><fieldset id=s><x-a id=b name=m></x-a></fieldset><input required id=i></form><x-b id=c></x-b>\
             <script>const $ = (id) => document.getElementById(id), log = [];\
             console.log(document.querySelectorAll(':defined').length === document.querySelectorAll('*').length - 3);\
             class A extends HTMLElement { static formAssociated = true;\
               constructor() { super(); this.i = this.attachInternals(); this.attachShadow({ mode: 'closed' }); }\
               formAssociatedCallback(f) { log.push(this.id + ':' + (f && f.id)); }\
               formDisabledCallback(d) { log.push(this.id + ':' + d); }\
               formResetCallback() { log.push(this.id + ':reset'); } }\
             customElements.define('x-a', A); const a = $('a'), b = $('b'), f = $('f');\
             console.log(log.splice(0).join(), a.matches(':defined'), $('c').matches(':defined'), a.i.shadowRoot.mode, a.i.form === f, a.i.labels[0] === $('l'), $('l').control === a);\
             a.i.states.add('on'); console.log(a.matches(':state(on)'), a.i.states.delete('on'), a.matches(':state(on)'), a.i.states.size);\
             a.i.setFormValue('v'); const d = new FormData(); d.append('p', '1'); d.append('q', new File(['z'], 'z.txt')); b.i.setFormValue(d);\
             console.log([...new FormData(f)].map(([k, v]) => k + '=' + (v.name || v)).join('&'), [...f.elements].map((e) => e.id).join());\
             $('s').disabled = true; console.log(log.splice(0).join(), b.matches(':disabled'), a.matches(':enabled'), b.i.willValidate, [...new FormData(f)].length); $('s').disabled = false;\
             a.addEventListener('invalid', () => log.push('invalid')); a.i.setValidity({ customError: true }, 'no', a.i.shadowRoot.appendChild(document.createElement('p')));\
             console.log(a.matches(':invalid'), a.i.validity.customError, a.i.validity.valid, a.i.validationMessage, a.i.checkValidity(), f.checkValidity(), log.splice(0).join());\
             a.i.setValidity({}); $('i').value = 'x'; console.log(a.matches(':valid'), f.checkValidity());\
             f.reset(); console.log(log.splice(0).join()); a.remove(); console.log(log.splice(0).join(), a.i.form);\
             class B extends HTMLElement {} customElements.define('x-b', B);\
             for (const t of [() => a.attachInternals(), () => document.body.attachInternals(), () => $('c').attachInternals().form, () => a.i.setValidity({ badInput: true }), () => new ElementInternals()]) try { t(); console.log('no'); } catch (e) { console.log(e.name); }</script>",
        );
        assert_eq!(
            lines,
            [
                "true",
                "a:f,b:f true false closed true true true",
                "true true false 0",
                "n=v&p=1&q=z.txt a,s,b,i",
                "b:true true true false 1",
                "true true false no false false b:false,invalid,invalid",
                "true true",
                "a:reset,b:reset",
                "a:null null",
                "NotSupportedError",
                "NotSupportedError",
                "NotSupportedError",
                "TypeError",
                "TypeError",
            ]
        );
    }

    /// E109-M1: `innerText` follows `white-space`, `display` and
    /// `text-transform`, and trims collapsible spaces at line ends.
    #[test]
    fn inner_text_follows_the_styles() {
        let lines = lines_of(
            "<div id=a> abc <br> def\t\tghi </div><pre id=b> x  y\n</pre>\
             <div id=c>a<span style='display:block'> b </span>c<p>p</p>d</div>\
             <div id=d style='white-space:pre-line'>  one  \n  two</div><div id=e style='text-transform:uppercase'>up<span hidden>no</span></div>\
             <script>for (const id of 'abcde') console.log(JSON.stringify(document.getElementById(id).innerText));</script>",
        );
        assert_eq!(lines, [r#""abc\ndef ghi""#, r#"" x  y\n""#, r#""a\nb\nc\n\np\n\nd""#, r#""one\ntwo""#, r#""UP""#]);
    }

    /// E109-M2: old values, siblings, a move's removal record, the checks of
    /// `observe()`.
    #[test]
    fn contextual_fragments_parse_in_context_and_run_scripts_when_inserted() {
        let lines = lines_of(
            "<div id=d>x</div><table><tr id=r></tr></table><script>const r = new Range(); r.selectNodeContents(document.getElementById('d'));\
             const f = r.createContextualFragment('<b>a</b><script>console.log(\"ran\")<\\/script>');\
             console.log(f.nodeType, f.childNodes.length); document.body.append(f);\
             r.selectNodeContents(document.getElementById('r')); console.log(r.createContextualFragment('<td>c</td>').firstChild.nodeName);</script>",
        );
        assert_eq!(lines, ["11 2", "ran", "TD"]);
    }

    #[test]
    fn a_covered_finished_animation_is_removed() {
        let lines = lines_of(
            "<div id=d></div><script>const d = document.getElementById('d');\
             const o = { duration: 1000, fill: 'forwards' };\
             const a = d.animate({ opacity: 1 }, o), b = d.animate({ opacity: 1, width: '1px' }, o), c = d.animate({ width: '2px' }, o);\
             a.onremove = () => console.log('removed', a.replaceState, b.replaceState, c.replaceState, d.getAnimations().length);\
             a.finish(); b.finish(); c.finish(); console.log(a.replaceState);</script>",
        );
        assert_eq!(lines, ["active", "removed removed active active 2"]);
    }

    #[test]
    fn slots_assign_flatten_and_signal_slotchange() {
        let lines = lines_of(
            "<div id=h><b id=x></b><i id=y slot=s></i></div><script>\
             const h = document.getElementById('h'), x = document.getElementById('x'), y = document.getElementById('y');\
             const r = h.attachShadow({ mode: 'closed' });\
             r.innerHTML = '<slot name=s><p>fallback</p></slot><slot id=d></slot>';\
             const [s, d] = r.querySelectorAll('slot');\
             const ids = (l) => l.map((n) => n.id || n.localName).join(',');\
             r.addEventListener('slotchange', (e) => console.log('change', e.target === s ? 's' : 'd', ids(e.target.assignedNodes())));\
             console.log(ids(s.assignedNodes()), ids(d.assignedNodes({ flatten: true })), x.assignedSlot);\
             y.remove();\
             Promise.resolve().then(() => console.log(ids(s.assignedNodes({ flatten: true }))));\
             const m = document.createElement('div').attachShadow({ mode: 'open', slotAssignment: 'manual' });\
             console.log(m.slotAssignment);</script>",
        );
        assert_eq!(lines, ["y x null", "manual", "change s ", "change d x", "p"]);
    }

    #[test]
    fn template_content_is_a_fragment_out_of_the_tree() {
        let lines = lines_of(
            "<template id=t><b id=in>x</b></template><script>const t = document.getElementById('t');\
             console.log(t.content.nodeType, t.childNodes.length, document.getElementById('in'), t.innerHTML);\
             t.innerHTML = '<i></i>';\
             console.log(t.content.firstChild.localName, t.cloneNode(true).content.childNodes.length, document.importNode(t, true).localName);</script>",
        );
        assert_eq!(lines, ["11 0 null <b id=\"in\">x</b>", "i 1 template"]);
    }

    #[test]
    fn document_all_is_indexed_named_and_callable() {
        let lines = lines_of(
            "<a name=x></a><a name=x></a><p id=p></p><script>const all = document.all;\
             console.log(all instanceof HTMLAllCollection, all === document.all, all.length, all[0].localName, all.p.id, all('p').id, all.x.length, all.namedItem('none'), all[99], all.item());</script>",
        );
        assert_eq!(lines, ["true true 7 html p p 2 null undefined null"]);
    }

    #[test]
    fn style_values_are_typed_and_ordered() {
        let lines = lines_of(
            "<div id=d></div><script>const s = document.getElementById('d').style;\
             s.boxShadow = 'inset 1px 2px red, 3px 0 blue'; s.clipPath = 'auto'; s.transitionDelay = 'min(0px)';\
             s.borderLeftWidth = 'min(1px, 2px)';\
             console.log([s.boxShadow, s.clipPath, s.transitionDelay, s.borderLeftWidth].join(' | '));</script>",
        );
        assert_eq!(lines, ["red 1px 2px inset, blue 3px 0px |  |  | calc(1px)"]);
    }

    #[test]
    fn transferred_buffers_are_detached() {
        let lines = lines_of(
            "<script>const b = new ArrayBuffer(8), v = new Uint8Array(b);\
             const c = structuredClone(b, { transfer: [b] });\
             new MessageChannel().port1.postMessage(c, [c]);\
             console.log(b.byteLength, c.byteLength, new TextEncoder().encodeInto('ab', v).written);\
             try { structuredClone(b, { transfer: [b] }); } catch (e) { console.log(e.name); }</script>",
        );
        assert_eq!(lines, ["0 0 0", "DataCloneError"]);
    }

    #[test]
    fn processing_instructions_are_character_data() {
        let lines = lines_of(
            "<div id=d>a</div><script>const d = document.getElementById('d'), pi = document.createProcessingInstruction('x', ' y ');\
             d.append(pi); pi.appendData('z');\
             console.log(pi instanceof ProcessingInstruction, pi instanceof CharacterData, pi.nodeType, pi.nodeName, pi.target, pi.data, pi.textContent, d.textContent, d.innerHTML, pi.isEqualNode(pi.cloneNode()));\
             try { document.createProcessingInstruction('x', '?>'); } catch (e) { console.log(e.name); }</script>",
        );
        assert_eq!(lines, ["true true 7 x x  y z  y z a a<?x  y z> true", "InvalidCharacterError"]);
    }

    #[test]
    fn mutation_records_carry_old_values_and_siblings() {
        let lines = lines_of(
            "<div id=a class=x><b></b><i></i></div><p id=p></p>\
             <script>const a = document.getElementById('a'), p = document.getElementById('p'), t = document.createTextNode('one');\
             p.append(t);\
             const mo = new MutationObserver((rs, o) => { console.log(o === mo, rs.map((r) => [r.type, r.target.id || r.target.nodeName, r.oldValue, r.previousSibling && r.previousSibling.nodeName, r.nextSibling && r.nextSibling.nodeName, r.addedNodes.length, r.removedNodes.length].join()).join(' | ')); });\
             mo.observe(a, { attributeOldValue: true, childList: true });\
             mo.observe(p, { childList: true, characterDataOldValue: true, subtree: true });\
             a.className = 'y'; a.removeAttribute('missing'); t.data = 'two'; p.append(a.firstChild);\
             try { mo.observe(a, {}); } catch (e) { console.log(e.name); }</script>",
        );
        assert_eq!(
            lines,
            [
                "TypeError",
                "true attributes,a,x,,,0,0 | characterData,#text,one,,,0,0 | childList,a,,,I,0,1 | childList,p,,#text,,1,0",
            ]
        );
    }

    #[test]
    fn random_uuid_is_a_lowercase_v4() {
        let lines = lines_of(
            "<script>var u = crypto.randomUUID();\
             console.log(/^[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/.test(u),\
               u !== crypto.randomUUID())</script>",
        );
        assert_eq!(lines, ["true true"]);
    }

    #[test]
    fn navigator_languages_and_cookie_enabled() {
        // example.com: `navigator.languages.some(l => …)`.
        assert_eq!(
            log_of(
                "<script>console.log(navigator.language, navigator.languages.join(','),\
                 navigator.cookieEnabled, navigator.languages.some(l => l.startsWith('en')))</script>"
            ),
            "en-US en-US,en true true"
        );
    }

    #[test]
    fn element_globals_name_the_node_class() {
        // wikipedia.org's matches / closest polyfill, then a use of it.
        let lines = lines_of(
            "<html><body><p id=p>x</p><script>\
             console.log(document.body instanceof HTMLElement, document.body instanceof Element,\
               document instanceof Document, typeof Element.prototype,\
               document.createTextNode('x') instanceof Text);\
             Element.prototype.matches||(Element.prototype.matches=Element.prototype.msMatchesSelector||Element.prototype.webkitMatchesSelector),Element.prototype.closest||(Element.prototype.closest=function(e){var t=this;do{if(Element.prototype.matches.call(t,e))return t}while(null!==(t=t.parentElement||t.parentNode)&&1===t.nodeType);return null});\
             console.log(document.body.closest('html') === document.documentElement,\
               document.getElementById('p').closest('body') === document.body);\
             </script></body></html>",
        );
        assert_eq!(lines, ["true true true object true", "true true"]);
    }

}

#[cfg(test)]
mod e91_tests {
    use super::*;
    use starfish_net::RouterLoader;

    /// Console lines of `html` run at `url` (no script errors).
    fn lines_at(html: &str, url: &Url) -> Vec<String> {
        let mut doc = starfish_html::parse(html);
        let out = run_scripts(
            &mut doc,
            url,
            &RouterLoader::new(),
            Rc::new(Vec::new()),
            800.0,
        );
        assert!(out.errors.is_empty(), "script errors: {:?}", out.errors);
        out.console.iter().map(|m| m.text.clone()).collect()
    }

    fn lines(html: &str) -> Vec<String> {
        lines_at(html, &Url::parse("file:///x/index.html").unwrap())
    }

    /// E91-M5: `compatMode` follows the document mode.
    #[test]
    fn compat_mode() {
        let js = "<script>console.log(document.compatMode)</script>";
        assert_eq!(lines(js), ["BackCompat"], "no doctype");
        assert_eq!(lines(&format!("<!DOCTYPE html>{js}")), ["CSS1Compat"]);
        let limited = r#"<!DOCTYPE html PUBLIC "-//W3C//DTD XHTML 1.0 Transitional//EN" "x">"#;
        assert_eq!(
            lines(&format!("{limited}{js}")),
            ["CSS1Compat"],
            "limited quirks"
        );
    }

    /// E91-M5: `document.doctype` carries the tokenizer's identifiers.
    #[test]
    fn doctype_identifiers() {
        let js = "<script>var d=document.doctype;\
                  console.log(d.nodeType, d.name, JSON.stringify(d.publicId), JSON.stringify(d.systemId))</script>";
        let t401 = r#"<!DOCTYPE HTML PUBLIC "-//W3C//DTD HTML 4.01 Transitional//EN" "http://www.w3.org/TR/html4/loose.dtd">"#;
        assert_eq!(
            lines(&format!("{t401}{js}")),
            [
                r#"10 html "-//W3C//DTD HTML 4.01 Transitional//EN" "http://www.w3.org/TR/html4/loose.dtd""#
            ]
        );
        assert_eq!(lines(&format!("<!DOCTYPE html>{js}")), [r#"10 html "" """#]);
        assert_eq!(
            lines("<script>console.log(document.doctype)</script>"),
            ["null"]
        );
    }

    /// E91-M5: `innerHTML` / `insertAdjacentHTML` parse in the owner
    /// document's mode: no-quirks `<p><table>` closes the p, quirks keeps it.
    #[test]
    fn fragment_parsing_follows_document_mode() {
        let js = "<div id=d></div><div id=e></div><script>\
                  var d=document.getElementById('d'); d.innerHTML='<p>a<table></table>';\
                  console.log(d.children.length, d.querySelector('table').parentNode.tagName);\
                  var e=document.getElementById('e'); e.insertAdjacentHTML('beforeend','<p>a<table></table>');\
                  console.log(e.children.length)</script>";
        assert_eq!(lines(&format!("<!DOCTYPE html>{js}")), ["2 DIV", "2"]);
        assert_eq!(lines(js), ["1 P", "1"], "quirks");
    }

    /// E91-M5: `<script src>`, `fetch` and XHR resolve against `<base href>`;
    /// `location` / `document.URL` stay the document URL.
    #[test]
    fn base_href_resolves_script_side_urls() {
        let dir = std::env::temp_dir().join(format!("starfish-e91m5-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("sub")).unwrap();
        std::fs::write(dir.join("sub/a.js"), "console.log('a.js');").unwrap();
        std::fs::write(dir.join("sub/d.txt"), "data").unwrap();
        let url = starfish_net::file_url_from_path(&dir.join("index.html")).unwrap();
        let html = "<base href='sub/'><script src='a.js'></script><script>\
                    var x=new XMLHttpRequest(); x.open('GET','d.txt',false); x.send(); console.log('xhr', x.responseText);\
                    console.log(location.href.endsWith('/index.html'), document.URL.endsWith('/index.html'));\
                    fetch('d.txt').then(r=>r.text()).then(t=>console.log('fetch', t));</script>";
        let got = lines_at(html, &url);
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!(got, ["a.js", "xhr data", "true true", "fetch data"]);
    }
}

#[cfg(test)]
mod e92_tests {
    use super::*;
    use starfish_net::RouterLoader;

    /// Console lines of `html` run at `file:///x/index.html` (no script errors).
    fn lines(html: &str) -> Vec<String> {
        let mut doc = starfish_html::parse(html);
        let url = Url::parse("file:///x/index.html").unwrap();
        let out = run_scripts(
            &mut doc,
            &url,
            &RouterLoader::new(),
            Rc::new(Vec::new()),
            800.0,
        );
        assert!(out.errors.is_empty(), "script errors: {:?}", out.errors);
        out.console.iter().map(|m| m.text.clone()).collect()
    }

    /// E92-M5: `src` / `href` / `action` resolve against `<base href>`; an
    /// absent attribute is ""; the setter writes the attribute.
    #[test]
    fn url_idl_attributes_resolve_against_base() {
        let got = lines(
            "<base href='http://x/y/'><img id=i src=a.png><a id=a href='../b?q#f'>l</a>\
             <link id=l href=s.css><script id=s type=x src=j.js></script><form id=f action=go></form>\
             <a id=n>none</a><img id=e><div id=d></div><script>\
             var $=function(i){return document.getElementById(i)};\
             console.log($('i').src, $('a').href, $('l').href, $('s').src, $('f').action);\
             console.log(JSON.stringify([$('n').href, $('e').src]), $('d').src);\
             $('e').src='c.png'; console.log($('e').getAttribute('src'), $('e').src);\
             </script>",
        );
        assert_eq!(
            got,
            [
                "http://x/y/a.png http://x/b?q#f http://x/y/s.css http://x/y/j.js http://x/y/go",
                r#"["",""] undefined"#,
                "c.png http://x/y/c.png",
            ]
        );
    }

    /// E92-M5: with no `<base>`, the document URL; an unparsable value is raw.
    #[test]
    fn url_idl_attributes_document_url_and_raw() {
        let got = lines(
            "<a id=a href=p.html></a><a id=b href='http://[bad'></a><script>\
             console.log(document.getElementById('a').href, document.getElementById('b').href)</script>",
        );
        assert_eq!(got, ["file:///x/p.html http://[bad"]);
    }
}

#[cfg(test)]
mod e93_tests {
    use super::*;
    use starfish_net::{LoadError, Resource};

    /// Records every fetched URL; every fetch fails.
    #[derive(Default)]
    struct Log(RefCell<Vec<String>>);

    impl ResourceLoader for Log {
        fn fetch(&self, url: &Url) -> Result<Resource, LoadError> {
            self.0.borrow_mut().push(url.to_string());
            Err(LoadError::NotFound(url.clone()))
        }
    }

    /// Console lines of `html` run at `http://h/d/index.html` (no script errors).
    fn lines_with(html: &str, loader: &Log) -> Vec<String> {
        let mut doc = starfish_html::parse(html);
        let url = Url::parse("http://h/d/index.html").unwrap();
        let out = run_scripts(&mut doc, &url, loader, Rc::new(Vec::new()), 800.0);
        assert!(out.errors.is_empty(), "script errors: {:?}", out.errors);
        out.console.iter().map(|m| m.text.clone()).collect()
    }

    fn lines(html: &str) -> Vec<String> {
        lines_with(html, &Log::default())
    }

    /// E93-M6: a row into a `<tbody>`, a cell into a `<tr>`, an option into a
    /// `<select>` keep their structure (`innerHTML` / `insertAdjacentHTML`).
    #[test]
    fn fragment_parsing_uses_the_context_element() {
        let got = lines(
            "<!DOCTYPE html><table><tbody id=b></tbody><tr id=r></tr></table><select id=s></select><script>\
             var $=function(i){return document.getElementById(i)};\
             $('b').innerHTML='<tr><td>a'; $('b').insertAdjacentHTML('beforeend','<tr><td>b');\
             $('r').innerHTML='<td>a'; $('s').innerHTML='<option>a';\
             console.log($('b').innerHTML); console.log($('r').innerHTML); console.log($('s').innerHTML);\
             </script>",
        );
        assert_eq!(
            got,
            [
                "<tr><td>a</td></tr><tr><td>b</td></tr>",
                "<td>a</td>",
                "<option>a</option>"
            ]
        );
    }

    /// E93-M6: a `<base>` a script appends applies to a later `fetch` / XHR /
    /// URL IDL getter.
    #[test]
    fn script_inserted_base_applies() {
        let log = Log::default();
        let got = lines_with(
            "<a id=a href=p></a><script>\
             var b=document.createElement('base'); b.setAttribute('href','sub/');\
             document.head.appendChild(b);\
             fetch('x'); var r=new XMLHttpRequest(); r.open('GET','y'); r.send();\
             console.log(document.getElementById('a').href);\
             b.href='o/'; console.log(document.getElementById('a').href)</script>",
            &log,
        );
        assert_eq!(got, ["http://h/d/sub/p", "http://h/d/o/p"]);
        assert_eq!(*log.0.borrow(), ["http://h/d/sub/x", "http://h/d/sub/y"]);
    }

    /// E93-M6: `form.action` with no (or an empty) attribute is the document
    /// URL; `base.href` resolves against the document URL, not the base.
    #[test]
    fn form_action_default_and_base_href() {
        let got = lines(
            "<base id=b href='sub/'><base id=c><form id=f></form><form id=g action=''></form><script>\
             var $=function(i){return document.getElementById(i)};\
             console.log($('f').action, $('g').action, $('b').href, $('c').href)</script>",
        );
        assert_eq!(
            got,
            ["http://h/d/index.html http://h/d/index.html http://h/d/sub/ http://h/d/index.html"]
        );
    }
}

#[cfg(test)]
mod e96_tests {
    use super::*;
    use starfish_net::RouterLoader;

    /// Console lines of `html` (no script errors).
    fn lines(html: &str) -> Vec<String> {
        let mut doc = starfish_html::parse(html);
        let url = Url::parse("file:///x/index.html").unwrap();
        let out = run_scripts(
            &mut doc,
            &url,
            &RouterLoader::new(),
            Rc::new(Vec::new()),
            800.0,
        );
        assert!(out.errors.is_empty(), "script errors: {:?}", out.errors);
        out.console.iter().map(|m| m.text.clone()).collect()
    }

    /// E96-M2: jQuery's load-time feature test, and the created document's shape.
    #[test]
    fn create_html_document() {
        let got = lines(
            "<body><p></p><script>\
             var d=document.implementation.createHTMLDocument('');\
             d.body.innerHTML='<form></form><form></form>';\
             console.log(d.body.childNodes.length, d.nodeType, d.nodeName, d.documentElement.outerHTML);\
             var t=document.implementation.createHTMLDocument('T');\
             console.log(t.title, d.title === '', !!t.doctype, document.implementation.createHTMLDocument().head.innerHTML);\
             var b=d.createElement('base'); d.head.appendChild(b);\
             console.log(d.body.isConnected, document.body.children.length, d.querySelectorAll('form').length,\
               document.querySelectorAll('form').length, document.implementation.hasFeature());\
             </script>",
        );
        assert_eq!(
            got,
            [
                "2 9 #document <html><head><title></title></head><body><form></form><form></form></body></html>",
                "T true true ",
                "true 2 2 0 true",
            ]
        );
    }

    /// E96-M2: `createDocument` / `createDocumentType`.
    #[test]
    fn create_document_and_doctype() {
        let got = lines(
            "<script>var dt=document.implementation.createDocumentType('html','','');\
             var d=document.implementation.createDocument(null,'root',dt);\
             console.log(dt.nodeType, d.nodeType, d.childNodes.length, d.firstChild===dt, d.lastChild.nodeName.toLowerCase(),\
               document.implementation.createDocument(null,'').childNodes.length)</script>",
        );
        assert_eq!(got, ["10 9 2 true root 0"]);
    }

    /// E96-M2: `ownerDocument` (the tree's document, else the main one) and
    /// `defaultView`.
    #[test]
    fn owner_document_and_default_view() {
        let got = lines(
            "<p id=p></p><script>var p=document.getElementById('p');\
             var d=document.implementation.createHTMLDocument('');\
             console.log(p.ownerDocument===document, document.ownerDocument, d.body.ownerDocument===d,\
               document.createElement('i').ownerDocument===document, document.defaultView===window, d.defaultView)</script>",
        );
        assert_eq!(got, ["true null true true true null"]);
    }

    /// E96-M2: a non-CSS pseudo-class (jQuery's `:first`, `:visible`) or an
    /// unparsable selector throws a SyntaxError; standard ones, and colons in
    /// strings / attributes / escapes, do not.
    #[test]
    fn invalid_selector_throws() {
        let got = lines(
            "<ul><li a='x:y'>1</li></ul><script>\
             function t(f){try{return f()}catch(e){return e.name}}\
             console.log(t(()=>document.querySelectorAll('li:first').length), t(()=>document.querySelector('li:eq(0)')),\
               t(()=>document.body.matches(':visible')), t(()=>document.body.closest('[[')),\
               t(()=>document.querySelectorAll('li:first-child, a:visited').length),\
               t(()=>document.querySelectorAll('[a=\"x:y\"]').length), t(()=>document.querySelectorAll('#a\\\\:b').length),\
               t(()=>document.querySelectorAll('li:not(:empty)').length))</script>",
        );
        assert_eq!(
            got,
            ["SyntaxError SyntaxError SyntaxError SyntaxError 1 1 0 1"]
        );
    }

    /// E96-M2: XHR handler properties run after `send()` (in a microtask);
    /// `setRequestHeader` / `getAllResponseHeaders` exist.
    #[test]
    fn xhr_handlers_and_header_methods() {
        let got = lines(
            "<script>var x=new XMLHttpRequest(); x.open('GET','data:text/plain,hi');\
             x.setRequestHeader('X-A','1'); x.overrideMimeType('text/plain');\
             x.onreadystatechange=function(){console.log('rsc', this.readyState)};\
             x.send(); x.onload=function(){console.log('load', x.responseText, JSON.stringify(x.getAllResponseHeaders()))};\
             console.log('sent');\
             var y=new XMLHttpRequest(); y.open('GET','bogus://nowhere'); y.onerror=function(){console.log('error', y.status)};\
             y.onload=function(){console.log('wrong')}; y.send();</script>",
        );
        assert_eq!(
            got,
            [
                "sent",
                "rsc 2", // E98-M5: async XHR reports every state
                "rsc 3",
                "rsc 4",
                r#"load hi "content-type: text/plain\r\n""#,
                "error 0"
            ]
        );
    }

    /// E151-M13: where scripts run a `<noscript>` holds text, in the head too, and
    /// `innerHTML` gives the text of a `<script>` as it is written.
    #[test]
    fn noscript_and_script_hold_text() {
        let got = lines(
            "<!DOCTYPE html><head><noscript><style>p{color:red}</style></noscript>\
             <title>t</title></head>\
             <body><noscript><img src=x><b>y</b></noscript>\
             <script type=text/template id=t><b>a & b</b></script><script>\
             const [a, b] = document.querySelectorAll('noscript');\
             console.log(a.parentNode.localName, a.innerHTML, b.children.length,\
               document.images.length);\
             console.log(document.querySelector('title').parentNode.localName, t.innerHTML,\
               b.outerHTML)</script>",
        );
        let noscript = "<noscript><img src=x><b>y</b></noscript>";
        assert_eq!(got[0], "head <style>p{color:red}</style> 0 0");
        assert_eq!(got[1], format!("head <b>a & b</b> {noscript}"));
    }

    #[test]
    fn css_supports_takes_conditions() {
        let got = lines(
            "<script>const on = ['(color: red)', '(color: red) and (top: 1px)', 'not (color: nonsense)',\
               'selector(:focus-visible)', 'selector(a:has(> b))'];\
             const off = ['(color: nonsense)', 'selector(:nonsense)', '(color: red) and (top: x)', ''];\
             console.log(on.map((c) => CSS.supports(c)).join(), off.map((c) => CSS.supports(c)).join())</script>",
        );
        assert_eq!(got[0], "true,true,true,true,true false,false,false,false");
    }

    /// E96-M2: `getClientRects()` (empty without a box), window scroll offsets,
    /// `nodeValue`, `attributes`, `navigator.platform`, Annex B `substr`.
    #[test]
    fn small_dom_gaps() {
        let got = lines(
            "<div id=a data-x=1 title=t>txt<!--c--></div><div id=n style='display:none'></div><script>\
             var a=document.getElementById('a');\
             console.log(a.getClientRects().length, document.getElementById('n').getClientRects().length,\
               a.getClientRects()[0].width, pageXOffset, pageYOffset, scrollX, scrollY);\
             console.log(a.firstChild.nodeValue, a.lastChild.nodeValue, a.nodeValue,\
               JSON.stringify(Array.from(a.attributes, x=>[x.name, x.value])), a.attributes.length);\
             console.log(JSON.stringify(navigator.platform), 'abcd'.substr(1, 2))</script>",
        );
        assert_eq!(
            got,
            [
                "1 0 784 0 0 0 0",
                r#"txt c null [["id","a"],["data-x","1"],["title","t"]] 3"#,
                r#""" bc"#,
            ]
        );
    }
}

#[cfg(test)]
mod e102_tests {
    use super::*;
    use boa_engine::Source;
    use std::sync::mpsc;
    use std::time::Duration;

    /// A thread-fed source: each string received becomes a task that appends
    /// it to the global `log`; live until the sender hangs up.
    struct Chan(mpsc::Receiver<String>, bool);

    impl tasks::TaskSource for Chan {
        fn poll(&mut self) -> Vec<tasks::Task> {
            let mut out: Vec<tasks::Task> = Vec::new();
            loop {
                match self.0.try_recv() {
                    Ok(m) => out.push(Box::new(move |ctx: &mut Context| {
                        let src = format!(
                            "log.push({m:?}); Promise.resolve().then(() => log.push('micro'));"
                        );
                        ctx.eval(Source::from_bytes(&src)).unwrap();
                    })),
                    Err(mpsc::TryRecvError::Empty) => break,
                    Err(mpsc::TryRecvError::Disconnected) => {
                        self.1 = false;
                        break;
                    }
                }
            }
            out
        }
        fn is_live(&self) -> bool {
            self.1
        }
    }

    fn log(ctx: &mut Context) -> String {
        let v = ctx.eval(Source::from_bytes("log.join()")).unwrap();
        v.to_string(ctx).unwrap().to_std_string_escaped()
    }

    #[test]
    fn render_waits_for_live_sources_and_runs_microtasks() {
        let mut ctx = Context::default();
        ctx.eval(Source::from_bytes("var log = [];")).unwrap();
        let (tx, rx) = mpsc::channel();
        tasks::register(&mut ctx, Box::new(Chan(rx, true)));
        std::thread::spawn(move || {
            for m in ["a", "b"] {
                std::thread::sleep(Duration::from_millis(30));
                tx.send(m.to_string()).unwrap();
            }
        });
        let mut errors = Vec::new();
        settle(&mut ctx, &mut errors, std::time::Instant::now(), false);
        assert_eq!(log(&mut ctx), "a,micro,b,micro");
        assert!(errors.is_empty());
        // The source hung up, so it was dropped: nothing is live any more.
        assert!(!tasks::poll_all(&ctx).1);
    }

    /// While a source is live, a later timer (a test's give-up timer) waits
    /// for real time instead of firing before the source's events.
    #[test]
    fn timers_wait_for_real_time_while_a_source_is_live() {
        let shared = Rc::new(RefCell::new(starfish_html::parse("<p>")));
        let base = Url::parse("file:///x/index.html").unwrap();
        let mut ctx = Context::default();
        let loader = starfish_net::LocalLoader;
        globals::install(&mut ctx, &shared, &base, &loader, None, 800.0.into());
        let src = "var log = []; setTimeout(() => log.push('give-up'), 5000);\
                   setTimeout(() => log.push('early'), 0);";
        ctx.eval(Source::from_bytes(src)).unwrap();
        let (tx, rx) = mpsc::channel();
        tasks::register(&mut ctx, Box::new(Chan(rx, true)));
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(50));
            tx.send("a".to_string()).unwrap();
        });
        let t = std::time::Instant::now();
        settle(&mut ctx, &mut Vec::new(), std::time::Instant::now(), false);
        assert_eq!(log(&mut ctx), "early,a,micro,give-up");
        // The source hung up after its message: the give-up timer then ran
        // in virtual time, without waiting 5 s.
        assert!(t.elapsed() < Duration::from_millis(1_000));
        // Clear the loader pointer before `loader` goes out of scope.
        drop(ctx);
    }

    /// A task already waiting when `settle` starts doesn't let the timers
    /// after it run in virtual time (found by E102-M4).
    #[test]
    fn a_task_ready_at_start_is_paced_too() {
        let shared = Rc::new(RefCell::new(starfish_html::parse("<p>")));
        let base = Url::parse("file:///x/index.html").unwrap();
        let mut ctx = Context::default();
        let loader = starfish_net::LocalLoader;
        globals::install(&mut ctx, &shared, &base, &loader, None, 800.0.into());
        let src = "var log = []; setTimeout(() => log.push('give-up'), 5000);";
        ctx.eval(Source::from_bytes(src)).unwrap();
        let (tx, rx) = mpsc::channel();
        tasks::register(&mut ctx, Box::new(Chan(rx, true)));
        tx.send("ready".to_string()).unwrap();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(50));
            tx.send("later".to_string()).unwrap();
        });
        settle(&mut ctx, &mut Vec::new(), std::time::Instant::now(), false);
        assert_eq!(log(&mut ctx), "ready,micro,later,micro,give-up");
        drop(ctx);
    }

    #[test]
    fn realtime_poll_does_not_wait() {
        let mut ctx = Context::default();
        ctx.eval(Source::from_bytes("var log = [];")).unwrap();
        let (tx, rx) = mpsc::channel::<String>();
        tasks::register(&mut ctx, Box::new(Chan(rx, true)));
        let t = std::time::Instant::now();
        run_external(&mut ctx, &mut Vec::new());
        assert!(t.elapsed() < Duration::from_millis(500));
        tx.send("x".into()).unwrap();
        run_external(&mut ctx, &mut Vec::new());
        assert_eq!(log(&mut ctx), "x,micro");
    }
}
