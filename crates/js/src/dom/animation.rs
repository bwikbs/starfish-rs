//! E100-M4: Web Animations — `element.animate()`, `Animation`,
//! `KeyframeEffect`, `document.timeline`, `getAnimations()`. `animation.js`
//! builds the interfaces and runs the animation state machine (play / pause /
//! finish …, the ready / finished promises, the events). The natives here
//! parse easings, do the timing math (one implementation for
//! `getComputedTiming` and the render) and keep a plain-data [`Registry`] of
//! every animation's state that [`overrides`] samples at the render clock for
//! `ScriptSession::animation_overrides`.
//!
//! The clock: the document timeline is the virtual script clock (ms, the one
//! `performance.now()` and the timers run on), and the render clock
//! (`--at`, the window's elapsed time) is that clock in seconds. Each state
//! change is recorded with the time it happened, so a render at an earlier
//! `--at` than the end of the load-time timer drain still sees the state the
//! animation had then.
//!
//! E139: CSS animations and transitions are such animations as well. `flush`
//! finds what the styles start, change and cancel (`StyleWatch`) and brings
//! the styles scripts read to the clock.

use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::rc::Rc;

use boa_engine::object::builtins::JsArray;
use boa_engine::object::{FunctionObjectBuilder, ObjectInitializer};
use boa_engine::property::Attribute;
use boa_engine::{
    js_string, Context, Finalize, JsData, JsObject, JsResult, JsString, JsValue, NativeFunction,
    Trace,
};
use serde_json::Value;
use starfish_css::Stylesheet;
use starfish_dom::{Document, NodeId};
use starfish_style::{
    composite_of, compute, css_frames, sample, AnimDirection, AnimFillMode, Animation,
    AnimationOverrides, Changed, Composite, ComputedStyle, Easing, Frame, JumpTerm, OverrideEffect,
    Phase, Playing, PseudoElement, StyleWatch, Target, Timing,
};

use super::timer::{clock, RAF_FRAME_MS};
use super::transition::{effects, Stage, Step, Transitions};
use super::{type_err, wrap_node, DomState, NodeHandle, WINDOW_KEY};

const SHIM: &str = include_str!("animation.js");
/// State changes kept per animation (the render-clock history).
// shortcut: older changes are dropped, so a render far before them sees the
// oldest kept state; keep more if a page re-times an animation that often.
const MAX_HISTORY: usize = 64;
/// For one host event, so often the styles are looked at whenever the clock
/// moves; after that, once a frame (`RAF_FRAME_MS`).
const MAX_ROUNDS: u32 = 1000;
/// With more animations than this, those that are over go.
// shortcut: a render that looks back misses them; keep them if one has to.
const MAX_RECORDS: usize = 1 << 14;

/// Evaluate `animation.js` with its natives. Runs after the interface
/// objects (it extends `EventTarget`, `Element`, `Document`) and the timers.
pub(crate) fn install(ctx: &mut Context) {
    if let Err(e) = try_install(ctx) {
        debug_assert!(false, "animation shim failed: {e}");
    }
}

fn try_install(ctx: &mut Context) -> JsResult<()> {
    ctx.realm().host_defined_mut().insert(Registry::default());
    let shim = ctx.eval_shared(SHIM)?;
    let shim = shim
        .as_callable()
        .ok_or_else(|| type_err("animation shim is not a function"))?;
    let native = ObjectInitializer::new(ctx)
        .function(NativeFunction::from_fn_ptr(now), js_string!("now"), 0)
        .function(NativeFunction::from_fn_ptr(easing), js_string!("easing"), 1)
        .function(NativeFunction::from_fn_ptr(valid), js_string!("valid"), 2)
        .function(
            NativeFunction::from_fn_ptr(timing),
            js_string!("timing"),
            10,
        )
        .function(NativeFunction::from_fn_ptr(sync), js_string!("sync"), 19)
        .function(NativeFunction::from_fn_ptr(hook), js_string!("hook"), 2)
        .function(NativeFunction::from_fn_ptr(at), js_string!("at"), 2)
        .function(NativeFunction::from_fn_ptr(soon), js_string!("soon"), 0)
        .function(NativeFunction::from_fn_ptr(due), js_string!("due"), 0)
        .function(NativeFunction::from_fn_ptr(id), js_string!("id"), 0)
        .function(NativeFunction::from_fn_ptr(events), js_string!("events"), 0)
        .function(
            NativeFunction::from_fn_ptr(take_over),
            js_string!("take"),
            2,
        )
        .function(NativeFunction::from_fn_ptr(order), js_string!("order"), 1)
        .function(
            NativeFunction::from_fn_ptr(flush_now),
            js_string!("flush"),
            0,
        )
        .function(
            NativeFunction::from_fn_ptr(style_change),
            js_string!("styleChange"),
            0,
        )
        .function(
            NativeFunction::from_fn_ptr(keyframes),
            js_string!("keyframes"),
            2,
        )
        .function(
            NativeFunction::from_fn_ptr(transition),
            js_string!("transition"),
            3,
        )
        .function(
            NativeFunction::from_fn_ptr(current),
            js_string!("current"),
            4,
        )
        .function(NativeFunction::from_fn_ptr(base), js_string!("base"), 3)
        .function(
            NativeFunction::from_fn_ptr(longhands),
            js_string!("longhands"),
            1,
        )
        .function(
            NativeFunction::from_fn_ptr(commit),
            js_string!("commit"),
            20,
        )
        .function(NativeFunction::from_fn_ptr(known), js_string!("known"), 1)
        .function(NativeFunction::from_fn_ptr(hears), js_string!("hears"), 2)
        .build();
    shim.call(&JsValue::undefined(), &[native.into()], ctx)?;
    Ok(())
}

/// An easing as Web Animations accepts it: the CSS grammar plus the range
/// checks the style crate's lenient parse skips.
fn parse_easing(s: &str) -> Option<Easing> {
    // E139-M9: most are.
    match s {
        "linear" => return Some(Easing::Linear),
        "ease" => return Some(Easing::CubicBezier(0.25, 0.1, 0.25, 1.0)),
        _ => {}
    }
    let lower = s.trim().to_ascii_lowercase();
    if lower.contains("var(") {
        return None;
    }
    let e = starfish_style::parse_easing(s)?;
    match &e {
        Easing::CubicBezier(x1, _, x2, _)
            if !(0.0..=1.0).contains(x1) || !(0.0..=1.0).contains(x2) =>
        {
            None
        }
        Easing::Steps(..) if lower.starts_with("steps(") => {
            let args = lower.strip_prefix("steps(")?.strip_suffix(')')?;
            let mut parts = args.split(',').map(str::trim);
            let n: u32 = parts.next()?.parse().ok()?;
            let term = parts.next().unwrap_or("end");
            let min = if term == "jump-none" { 2 } else { 1 };
            let terms = [
                "start",
                "end",
                "jump-start",
                "jump-end",
                "jump-both",
                "jump-none",
            ];
            (n >= min && terms.contains(&term) && parts.next().is_none()).then_some(e)
        }
        _ => Some(e),
    }
}

/// The serialization `getTiming().easing` reports.
fn serialize_easing(e: &Easing) -> String {
    match e {
        Easing::Linear => "linear".into(),
        Easing::CubicBezier(a, b, c, d) => match (*a, *b, *c, *d) {
            (0.25, 0.1, 0.25, 1.0) => "ease".into(),
            (0.42, 0.0, 1.0, 1.0) => "ease-in".into(),
            (0.0, 0.0, 0.58, 1.0) => "ease-out".into(),
            (0.42, 0.0, 0.58, 1.0) => "ease-in-out".into(),
            _ => format!("cubic-bezier({a}, {b}, {c}, {d})"),
        },
        Easing::Steps(n, JumpTerm::End) => format!("steps({n})"),
        Easing::Steps(n, JumpTerm::Start) => format!("steps({n}, start)"),
        Easing::Steps(n, JumpTerm::Both) => format!("steps({n}, jump-both)"),
        Easing::Steps(n, JumpTerm::None) => format!("steps({n}, jump-none)"),
        Easing::LinearPoints(pts) => {
            let pts: Vec<String> = pts
                .iter()
                .map(|(i, o)| format!("{o} {}%", i * 100.0))
                .collect();
            format!("linear({})", pts.join(", "))
        }
    }
}

/// The timing animation.js gives as arguments (`timingArgs`), from `args[i]` on.
fn timing_arg(args: &[JsValue], i: usize, ctx: &mut Context) -> JsResult<Timing> {
    let mut n = |k: usize| args.get(i + k).map_or(Ok(0.0), |v| v.to_number(ctx));
    let (delay, end_delay) = (n(0)?, n(1)?);
    let (iteration_start, iterations, duration) = (n(3)?, n(4)?, n(5)?);
    Ok(Timing {
        delay,
        end_delay,
        fill: match str_arg(args, i + 2, ctx)?.as_str() {
            "forwards" => AnimFillMode::Forwards,
            "backwards" => AnimFillMode::Backwards,
            "both" => AnimFillMode::Both,
            _ => AnimFillMode::None,
        },
        iteration_start,
        iterations,
        duration,
        direction: match str_arg(args, i + 6, ctx)?.as_str() {
            "reverse" => AnimDirection::Reverse,
            "alternate" => AnimDirection::Alternate,
            "alternate-reverse" => AnimDirection::AlternateReverse,
            _ => AnimDirection::Normal,
        },
        easing: parse_easing(&str_arg(args, i + 7, ctx)?).unwrap_or(Easing::Linear),
    })
}

// --- the render-side mirror ---

/// An animation's state from some moment on.
#[derive(Debug, Clone)]
pub(super) struct Snapshot {
    pub target: Target,
    /// Its place in the composite order: transitions, CSS animations (by
    /// their place in `animation-name`), then those of scripts.
    pub level: (u32, u32),
    pub state: Playing,
}

/// An animation's states over the document timeline: `(since ms, state)`,
/// `None` while it has no effect (idle, no target).
#[derive(Debug)]
pub(super) struct Record {
    history: Vec<(f64, Option<Snapshot>)>,
}

impl Record {
    pub fn last(&self) -> Option<&Snapshot> {
        self.history.last()?.1.as_ref()
    }

    /// It is over at `t` (ms), and leaves nothing.
    fn over(&self, t: f64) -> bool {
        let done = |s: &Snapshot| {
            let mut effects = Vec::new();
            let ended = s.state.hold.is_some() || s.state.start.is_some();
            sample(&s.state, t, &None, &mut effects);
            ended && effects.is_empty()
        };
        self.last().is_none_or(done)
    }
}

/// The animations by their ids, which are in creation order.
pub(super) type Records = BTreeMap<u64, Record>;

/// E139-M9: what the animations wait for: one timer (`timer::wake`) for all.
#[derive(Default)]
struct Waits {
    /// When each has to be looked at (ms), in order and by id.
    due: BTreeSet<(u64, u64)>,
    of: HashMap<u64, u64>,
    /// animation.js has something to do.
    script: bool,
    /// Iterations have a listener now, which may have had none.
    heard: bool,
    /// A frame that was left out.
    frame: Option<u64>,
    /// What the timer is set to.
    set: Option<u64>,
}

/// Realm host-defined: the animations the render samples, in creation order.
#[derive(Default, Trace, Finalize, JsData)]
pub(crate) struct Registry {
    /// Plain data.
    #[unsafe_ignore_trace]
    records: RefCell<Records>,
    /// E139-M9: those that have an effect, by their element.
    #[unsafe_ignore_trace]
    on: RefCell<HashMap<NodeId, Vec<u64>>>,
    #[unsafe_ignore_trace]
    last_id: Cell<u64>,
    /// The transitions animation.js does not know of, and the number of the last
    /// style change.
    #[unsafe_ignore_trace]
    transitions: RefCell<Transitions>,
    #[unsafe_ignore_trace]
    generation: Cell<u64>,
    /// The keyframes last given, which many animations share.
    #[unsafe_ignore_trace]
    frames: RefCell<Option<(JsString, Rc<Vec<Frame>>)>>,
    /// The number of records at which those that are over go.
    #[unsafe_ignore_trace]
    limit: Cell<usize>,
    /// E139-M1: what animation.js runs at a style change, E139-M9: and when the
    /// timer runs out, which calls the third.
    hook: boa_gc::GcRefCell<Option<[JsObject; 3]>>,
    #[unsafe_ignore_trace]
    waits: RefCell<Waits>,
    /// The styles of the last style change, and what they were made of: the
    /// version of the document, its sheets, whether these have animations.
    #[unsafe_ignore_trace]
    watch: RefCell<StyleWatch>,
    #[unsafe_ignore_trace]
    seen: RefCell<Seen>,
    /// What the last style change means for animations and transitions.
    #[unsafe_ignore_trace]
    found: RefCell<Found>,
    /// Counts the changes to `records`.
    #[unsafe_ignore_trace]
    changes: Cell<u64>,
    #[unsafe_ignore_trace]
    rounds: Cell<u32>,
    /// When the last of them was (ms).
    #[unsafe_ignore_trace]
    framed: Cell<u64>,
    /// E139-M12: the version of the document, since when it is that (ms), and
    /// `changes` then.
    #[unsafe_ignore_trace]
    settled: Cell<(u64, u64, u64)>,
    /// `note_wait`: the page waits, and when it stopped to.
    #[unsafe_ignore_trace]
    shown: Cell<(bool, u64)>,
    /// The clock runs with the time: no render looks back.
    #[unsafe_ignore_trace]
    live: Cell<bool>,
}

/// A style, the effects on it, a property, a value for it, and what
/// `StyleWatch::current` makes of these.
type Way = (
    Rc<ComputedStyle>,
    Vec<OverrideEffect>,
    String,
    String,
    Option<(String, bool)>,
);

/// `styleChange()`: what of it animation.js has to look at.
type Found = (Vec<(Target, Vec<Animation>)>, Vec<Changed>, Vec<Target>);

#[derive(Default)]
struct Seen {
    version: u64,
    sheets: Option<Rc<Vec<Stylesheet>>>,
    animates: bool,
    /// `watch` has the styles of that version.
    watched: bool,
    /// (Clock, changes) of `DomState::effects`.
    sampled: (u64, u64),
}

impl Registry {
    fn push(&self, id: u64, since: f64, snap: Option<Snapshot>) {
        self.changes.set(self.changes.get() + 1);
        let mut recs = self.records.borrow_mut();
        let last = recs.get(&id).and_then(Record::last);
        let (was, now) = (last.map(|s| s.target.0), snap.as_ref().map(|s| s.target.0));
        if was != now {
            let mut on = self.on.borrow_mut();
            if let Some(own) = was.and_then(|n| on.get_mut(&n)) {
                own.retain(|i| *i != id);
            }
            if let Some(n) = now {
                on.entry(n).or_default().push(id);
            }
        }
        if snap.is_none() && self.live.get() {
            recs.remove(&id);
            return;
        }
        if snap.is_none() && !recs.contains_key(&id) {
            return;
        }
        let new = || Record {
            history: Vec::new(),
        };
        let history = &mut recs.entry(id).or_insert_with(new).history;
        // Several changes at one moment: the last one is the state from then.
        if history.last().is_some_and(|(s, _)| *s >= since) {
            history.pop();
        }
        history.push((since, snap));
        if history.len() > MAX_HISTORY {
            history.remove(0);
        }
        if recs.len() > self.limit.get().max(MAX_RECORDS) {
            recs.retain(|_, r| !r.over(since));
            self.limit.set(recs.len() * 2);
        }
    }

    /// E139-M12: the page is as it is since `now`, if it is another than when
    /// this was asked before: no picture shows what was earlier.
    fn settle(&self, version: u64, now: u64) {
        let (seen, _, changes) = self.settled.get();
        if seen == version || self.live.get() {
            return;
        }
        self.settled.set((version, now, self.changes.get()));
        if changes != self.changes.get() {
            self.records.borrow_mut().retain(|_, r| {
                r.history.drain(..r.history.len().saturating_sub(1));
                r.last().is_some()
            });
        }
    }
}

/// The animation effects at `at_seconds` of the render clock (the document
/// timeline in seconds), per target in composite order.
pub(crate) fn overrides(ctx: &Context, at_seconds: f32) -> AnimationOverrides {
    let host = ctx.realm().host_defined();
    match host.get::<Registry>() {
        Some(reg) => {
            let at = (f64::from(at_seconds) * 1000.0).max(reg.settled.get().1 as f64);
            overrides_of(reg.records.borrow().values(), at, true)
        }
        None => AnimationOverrides::default(),
    }
}

/// E139-M24: how many changes there were to the animations.
pub(crate) fn changes(ctx: &Context) -> u64 {
    let host = ctx.realm().host_defined();
    host.get::<Registry>().map_or(0, |r| r.changes.get())
}

/// E139-M24: the elements whose animations as they are now have another effect
/// at `to` than at `from` (seconds), and whether on their `display`.
pub(crate) fn moving(ctx: &Context, from: f32, to: f32) -> Vec<(NodeId, bool)> {
    let host = ctx.realm().host_defined();
    let Some(reg) = host.get::<Registry>() else {
        return Vec::new();
    };
    let records = reg.records.borrow();
    let moves = |s: &&Snapshot| {
        let p = &s.state;
        let phase = |t: f32| {
            let local = p.start.map(|s| (f64::from(t) * 1000.0 - s) * p.rate);
            compute(&p.timing, local, p.rate < 0.0).phase
        };
        let (a, b) = (phase(from), phase(to));
        p.hold.is_none() && (a != b || a == Phase::Active)
    };
    let shows = |s: &Snapshot| {
        let mut decls = s.state.frames.iter().flat_map(|f| &f.decls);
        decls.any(|d| d.0 == "display")
    };
    let moved = records.values().filter_map(Record::last).filter(moves);
    moved.map(|s| (s.target.0, shows(s))).collect()
}

/// The page's script animations, kept past its script context: a page
/// `run_scripts` loaded renders after the context is gone.
#[derive(Debug, Default)]
pub struct ScriptAnimations {
    records: Records,
    /// E139-M1: a script context had the page's CSS animations.
    css: bool,
    shown_ms: u64,
    /// E139-M12: since when the document is as it is.
    settled_ms: u64,
}

impl ScriptAnimations {
    /// E139-M1: when a test page asked for its picture (`note_wait`), seconds.
    pub fn shown_at(&self) -> f32 {
        self.shown_ms as f32 / 1000.0
    }

    /// E139-M1: with the CSS animations and transitions.
    pub fn css(&self) -> bool {
        self.css
    }

    /// The effects at `at_seconds` of the render clock (see [`overrides`]).
    /// E139-M12: at the earliest when the document became what it is, since the
    /// picture is of both: a loader a script took away is not in it.
    pub fn overrides(&self, at_seconds: f32) -> AnimationOverrides {
        let at = (f64::from(at_seconds) * 1000.0).max(self.settled_ms as f64);
        overrides_of(self.records.values(), at, self.css)
    }
}

/// Move the animations out of the context (before it is dropped).
pub(crate) fn take(ctx: &Context) -> ScriptAnimations {
    let host = ctx.realm().host_defined();
    let Some(reg) = host.get::<Registry>() else {
        return Default::default();
    };
    ScriptAnimations {
        css: true,
        records: reg.records.take(),
        shown_ms: reg.shown.get().1,
        settled_ms: reg.settled.get().1,
    }
}

fn overrides_of<'a>(
    records: impl Iterator<Item = &'a Record>,
    t: f64,
    css: bool,
) -> AnimationOverrides {
    let mut out = AnimationOverrides {
        css,
        ..Default::default()
    };
    fn at(rec: &Record, t: f64) -> Option<&Snapshot> {
        rec.history
            .iter()
            .rev()
            .find(|(since, _)| *since <= t)?
            .1
            .as_ref()
    }
    let mut playing: Vec<&Snapshot> = records.filter_map(|r| at(r, t)).collect();
    playing.sort_by_key(|s| s.level); // E139-M1: stable, so then by age
    for s in playing {
        let (id, pseudo) = &s.target;
        let effects = out.effects.entry(*id).or_default();
        let from = effects.len();
        sample(&s.state, t, pseudo, effects);
        effects[from..]
            .iter_mut()
            .for_each(|e| e.transition = s.level.0 == 0);
    }
    out.effects.retain(|_, e| !e.is_empty());
    out
}

// --- style changes (E139-M1) ---

/// A style change event: let animation.js start, change and cancel the CSS
/// animations and transitions the styles of now ask for, and bring what the
/// styles scripts see are animated by (`DomState::effects`) to the clock.
/// Before anything reads a style or a box.
pub(crate) fn flush(ctx: &mut Context) {
    style_change_event(ctx);
    let now = clock(ctx);
    let host = ctx.realm().host_defined();
    let (Some(state), Some(reg)) = (host.get::<DomState>(), host.get::<Registry>()) else {
        return;
    };
    let key = (now, reg.changes.get());
    if reg.seen.borrow().sampled != key {
        reg.seen.borrow_mut().sampled = key;
        let overrides = overrides_of(reg.records.borrow().values(), now as f64, true);
        state.effects.replace(overrides);
    }
}

fn style_change_event(ctx: &mut Context) {
    let (hook, new) = {
        let host = ctx.realm().host_defined();
        let (Some(state), Some(reg)) = (host.get::<DomState>(), host.get::<Registry>()) else {
            return;
        };
        if !reg.style_changed(state) {
            return;
        }
        let new = reg.watch_styles(state, clock(ctx) as f64);
        let (anims, changed, turned) = &*reg.found.borrow();
        let due = !anims.is_empty() || !changed.is_empty() || !turned.is_empty();
        let hook = reg.hook.borrow().as_ref().map(|h| h[0].clone());
        (hook.filter(|_| due), new)
    };
    if let Some(hook) = hook {
        if let Err(e) = hook.call(&JsValue::undefined(), &[], ctx) {
            debug_assert!(false, "animation shim failed: {e}");
        }
    }
    // After the animations, one of which may hide the change.
    if let Some(reg) = ctx.realm().host_defined().get::<Registry>() {
        reg.start_transitions(new, clock(ctx) as f64);
        reg.arm(ctx);
    }
}

/// A style change event at the end of a frame. A page drained in virtual time
/// must not style itself thousands of times: E139-M13: past `MAX_ROUNDS` some
/// wait for the next frame, but none is left out.
pub(crate) fn frame(ctx: &mut Context) {
    let (now, end) = (clock(ctx), super::timer::end(ctx));
    {
        let host = ctx.realm().host_defined();
        let (Some(state), Some(reg)) = (host.get::<DomState>(), host.get::<Registry>()) else {
            return;
        };
        let version = state.doc.borrow().mutation_version();
        reg.settle(version, now);
        let seen = reg.seen.borrow();
        if seen.version == version && seen.sheets.is_some() {
            return;
        }
        drop(seen);
        let next = (reg.framed.get() + RAF_FRAME_MS).min(end);
        if reg.rounds.get() >= MAX_ROUNDS && now < next {
            reg.waits.borrow_mut().frame = Some(next);
            reg.arm(ctx);
            return;
        }
        reg.waits.borrow_mut().frame = None;
        reg.framed.set(now);
        reg.rounds.set(reg.rounds.get() + 1);
    }
    style_change_event(ctx);
}

/// E139-M1: a test page that `waits` with its picture is shown as it is when
/// it stops to, not at the start of its clock.
pub(crate) fn note_wait(ctx: &Context, waits: impl Fn(&Document) -> bool) {
    let host = ctx.realm().host_defined();
    let (Some(state), Some(reg)) = (host.get::<DomState>(), host.get::<Registry>()) else {
        return;
    };
    let now = waits(&state.doc.borrow());
    match (reg.shown.get().0, now) {
        (false, true) => reg.shown.set((true, 0)),
        (true, false) => reg.shown.set((false, clock(ctx))),
        _ => {}
    }
}

/// A new host event.
pub(crate) fn reset_budget(ctx: &Context) {
    if let Some(reg) = ctx.realm().host_defined().get::<Registry>() {
        reg.rounds.set(0);
    }
}

/// Whether this document has CSS animations or transitions.
pub(crate) fn watches(ctx: &Context) -> bool {
    let host = ctx.realm().host_defined();
    let watches = host
        .get::<Registry>()
        .is_some_and(|r| !r.watch.borrow().is_empty());
    watches
}

/// The window's clock drives this realm's from now on.
pub(crate) fn set_live(ctx: &Context) {
    if let Some(reg) = ctx.realm().host_defined().get::<Registry>() {
        reg.live.set(true);
    }
}

impl Registry {
    /// Look at the styles again. Returns the changes that may start a
    /// transition; `found` has what animation.js has to do.
    fn watch_styles(&self, state: &DomState, now: f64) -> Vec<Changed> {
        let mut watch = self.watch.borrow_mut();
        let mut seen = self.seen.borrow_mut();
        if !seen.watched {
            // Nobody looked until now: what a script read last is before it.
            *watch = StyleWatch::default();
            if let Some(s) = state.shown.borrow_mut().as_mut() {
                watch.update(&s.doc, &s.styled, false, None);
                s.dirty = Some(Default::default());
            }
        }
        let tree = state.styled();
        let doc = state.doc.borrow();
        let sheets = state.sheets();
        let again = !seen.sheets.as_ref().is_some_and(|s| Rc::ptr_eq(s, &sheets));
        (seen.version, seen.sheets, seen.watched) = (doc.mutation_version(), Some(sheets), true);
        let dirty = state.shown.borrow().as_ref().and_then(|s| s.dirty.clone());
        let (anims, mut changed) = watch.update(&doc, &tree, again, dirty.as_ref());
        drop(tree);
        if let Some(s) = state.shown.borrow_mut().as_mut() {
            s.dirty = Some(Default::default());
        }
        let generation = self.generation.get() + 1;
        self.generation.set(generation);
        let mut all = self.transitions.borrow_mut();
        let mut turned: Vec<Target> = watch.changed().filter(|t| all.on(t)).collect();
        turned.sort_by_key(|t| t.0.index());
        // One that has a transition already goes on from there.
        changed.retain(|c| {
            !all.has(&c.target, &c.property) && (c.interpolable || c.transition.discrete)
        });
        let mut twin = None;
        for target in &turned {
            let steps = {
                let (records, on) = (self.records.borrow(), self.on.borrow());
                let ids = on.get(&target.0).map_or(&[][..], |ids| ids);
                let effects = effects(&records, ids, target, now);
                // One after the other often goes the same way: worked out once.
                let mut current = |prop: &str, to: &str| {
                    let style = watch.before(target)?;
                    let same = |(s, e, p, t, _): &&Way| {
                        Rc::ptr_eq(s, style) && *e == effects && p == prop && t == to
                    };
                    if twin.as_ref().filter(same).is_none() {
                        let way = watch.current(target, &effects, prop, to);
                        let (p, t) = (prop.to_string(), to.to_string());
                        twin = Some((style.clone(), effects.clone(), p, t, way));
                    }
                    twin.as_ref().and_then(|t: &Way| t.4.clone())
                };
                all.change(target, &watch, &mut current, (now, generation), || {
                    self.new_id()
                })
            };
            self.apply(steps, now);
        }
        turned.retain(|t| all.taken(t));
        let (own, new) = changed.into_iter().partition(|c| all.taken(&c.target));
        self.found.replace((anims, own, turned));
        new
    }

    fn new_id(&self) -> u64 {
        self.last_id.set(self.last_id.get() + 1);
        self.last_id.get()
    }

    /// Start a transition for each of `new` that no animation of the property
    /// hides.
    fn start_transitions(&self, new: Vec<Changed>, now: f64) {
        for c in new {
            let hidden = {
                let (records, on) = (self.records.borrow(), self.on.borrow());
                let own = on.get(&c.target.0).into_iter().flatten();
                let own = own.filter_map(|id| records.get(id)?.last());
                let mut effects = Vec::new();
                for s in own.filter(|s| s.target == c.target && s.level.0 > 0) {
                    #[cfg(test)]
                    WORK.set(WORK.get() + 1);
                    sample(&s.state, now, &None, &mut effects);
                }
                effects.iter().any(|e| e.property == c.property)
            };
            if !hidden {
                let id = self.new_id();
                let step = self
                    .transitions
                    .borrow_mut()
                    .begin(id, c, self.generation.get());
                self.apply(vec![step], now);
            }
        }
    }

    /// Note what became of transitions.
    fn apply(&self, steps: Vec<Step>, now: f64) {
        for (id, state, next) in steps {
            #[cfg(test)]
            WORK.set(WORK.get() + 1);
            self.at(id, next.map(|t| t.ceil() as u64));
            if state.is_some() || next.is_none() {
                self.push(id, now, state);
            }
        }
    }

    /// `due` has `id` at so many ms, or not at all.
    fn at(&self, id: u64, due: Option<u64>) {
        let mut w = self.waits.borrow_mut();
        let was = match due {
            Some(due) => w.of.insert(id, due),
            None => w.of.remove(&id),
        };
        if was != due {
            if let Some(was) = was {
                w.due.remove(&(was, id));
            }
            w.due.extend(due.map(|due| (due, id)));
        }
    }

    /// Whether the styles may be others than at the last style change, in a
    /// document that has CSS animations or transitions.
    fn style_changed(&self, state: &DomState) -> bool {
        let version = state.doc.borrow().mutation_version();
        let mut seen = self.seen.borrow_mut();
        if seen.sheets.is_some() && seen.version == version {
            return false;
        }
        let sheets = state.sheets();
        if !seen.sheets.as_ref().is_some_and(|s| Rc::ptr_eq(s, &sheets)) {
            seen.animates = starfish_style::animates(&sheets);
        }
        let doc = state.doc.borrow();
        let animates = seen.animates
            || !self.records.borrow().is_empty()
            || inline_animates(&doc)
            || shadow_animates(&doc);
        if !animates {
            (seen.version, seen.sheets, seen.watched) = (version, Some(sheets), false);
        }
        animates
    }

    /// E139-M9: set the timer of this realm to the next moment anything waits for.
    fn arm(&self, ctx: &Context) {
        let mut w = self.waits.borrow_mut();
        let next = match w.script || self.transitions.borrow().due() {
            true => Some(clock(ctx)),
            false => {
                let first = w.due.first().map(|d| d.0);
                first.into_iter().chain(w.frame).min()
            }
        };
        if w.set != next {
            w.set = next;
            if let Some([.., run]) = &*self.hook.borrow() {
                super::timer::wake(ctx, run, next);
            }
        }
    }
}

/// The timer ran out: animation.js does the next thing, an event at most, for
/// what its listeners promise to run before the one after it.
fn wake(_t: &JsValue, _a: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let now = clock(ctx);
    let run = {
        let host = ctx.realm().host_defined();
        let (Some(state), Some(reg)) = (host.get::<DomState>(), host.get::<Registry>()) else {
            return Ok(JsValue::undefined());
        };
        let mut all = reg.transitions.borrow_mut();
        let script = {
            let mut w = reg.waits.borrow_mut();
            (w.set, w.frame) = (None, None);
            let come: Vec<_> = w.due.iter().take_while(|d| d.0 <= now).copied().collect();
            let mut script = std::mem::take(&mut w.script);
            for d in come {
                if all.wake(d.1) {
                    w.due.remove(&d);
                    w.of.remove(&d.1);
                } else {
                    script = true;
                }
            }
            script
        };
        let steps = all.advance(now as f64);
        reg.apply(steps, now as f64);
        let heard = all.sent.iter().any(|s| heard(state, s.target.0, s.kind));
        if !heard {
            all.quiet();
        }
        let run = reg.hook.borrow().as_ref().map(|h| h[1].clone());
        run.filter(|_| script || heard)
    };
    let more = run.map(|f| f.call(&JsValue::undefined(), &[], ctx));
    let host = ctx.realm().host_defined();
    if let Some(reg) = host.get::<Registry>() {
        let more = more.transpose()?.is_some_and(|v| v.to_boolean());
        let mut w = reg.waits.borrow_mut();
        w.script |= more || w.heard; // which only `due` asks for
        drop(w);
        reg.arm(ctx);
    }
    Ok(JsValue::undefined())
}

/// `id()`: that of a new animation.
fn id(_t: &JsValue, _a: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let host = ctx.realm().host_defined();
    let id = host.get::<Registry>().map_or(0, |r| r.new_id());
    Ok(JsValue::from(id as f64))
}

/// `events()`: `[id, element, pseudo, property, type, elapsed, when,
/// generation]` of each event the transitions that are not animation.js's have
/// to send and that may be heard.
fn events(_t: &JsValue, _a: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let mut sent = {
        let host = ctx.realm().host_defined();
        let reg = host.get::<Registry>();
        reg.map_or(Vec::new(), |r| r.transitions.borrow_mut().events())
    };
    if let Some(state) = ctx.realm().host_defined().get::<DomState>() {
        sent.retain(|s| heard(state, s.target.0, s.kind));
    }
    let mut rows = Vec::new();
    for s in sent {
        let [el, pseudo] = target_row(&s.target, ctx)?;
        let row = [
            JsValue::from(s.id as f64),
            el,
            pseudo,
            text(&s.prop),
            text(s.kind),
            JsValue::from(s.elapsed),
            JsValue::from(s.when),
            JsValue::from(s.generation as f64),
        ];
        rows.push(JsArray::from_iter(row, ctx).into());
    }
    Ok(JsArray::from_iter(rows, ctx).into())
}

/// `take(element, id)`: animation.js has the transitions of the element, the
/// one with the id or, with neither, all from now on: `[id, element, pseudo,
/// property, from, to, start, factor, duration, delay, easing, generation,
/// since, stage]`.
fn take_over(_t: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let one = args.get(1).and_then(JsValue::as_number).map(|n| n as u64);
    let taken = {
        let host = ctx.realm().host_defined();
        let (Some(state), Some(reg)) = (host.get::<DomState>(), host.get::<Registry>()) else {
            return Ok(JsValue::null());
        };
        let el = target_arg(&args[..args.len().min(1)], state).map(|t| t.0);
        let taken = reg.transitions.borrow_mut().take(el, one);
        for (id, _) in &taken {
            reg.at(*id, None);
        }
        taken
    };
    let mut rows = Vec::new();
    for (id, t) in taken {
        let stage = match t.stage {
            Stage::New => "idle",
            Stage::Before => "before",
            Stage::Active => "active",
            Stage::After => "after",
        };
        let [el, pseudo] = target_row(&t.target, ctx)?;
        let row = [
            JsValue::from(id as f64),
            el,
            pseudo,
            text(&t.prop),
            text(&t.from),
            text(&t.to),
            text(&t.start),
            JsValue::from(t.factor),
            JsValue::from(t.duration),
            JsValue::from(t.delay),
            text(&serialize_easing(&t.easing)),
            JsValue::from(t.generation as f64),
            opt_num(t.since),
            text(stage),
        ];
        rows.push(JsArray::from_iter(row, ctx).into());
    }
    Ok(JsArray::from_iter(rows, ctx).into())
}

/// `at(id, ms)`: `due` has animation `id` in so many ms; with null not at all.
fn at(_t: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let id = args.first().map_or(Ok(0.0), |v| v.to_number(ctx))? as u64;
    let due = match args.get(1).filter(|v| !v.is_null_or_undefined()) {
        Some(v) => Some(clock(ctx).saturating_add(v.to_number(ctx)?.max(1.0).ceil() as u64)),
        None => None,
    };
    let host = ctx.realm().host_defined();
    let Some(reg) = host.get::<Registry>() else {
        return Ok(JsValue::undefined());
    };
    reg.at(id, due);
    reg.arm(ctx);
    Ok(JsValue::undefined())
}

/// `soon()`: the timer runs out as soon as this task is over.
fn soon(_t: &JsValue, _a: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    if let Some(reg) = ctx.realm().host_defined().get::<Registry>() {
        reg.waits.borrow_mut().script = true;
        reg.arm(ctx);
    }
    Ok(JsValue::undefined())
}

/// E232-M2: `id` was moved by `moveBefore()`.
pub(super) fn moved(ctx: &Context, id: starfish_dom::NodeId) {
    let host = ctx.realm().host_defined();
    if let (Some(state), Some(reg)) = (host.get::<DomState>(), host.get::<Registry>()) {
        reg.watch.borrow_mut().moved(&state.doc.borrow(), id);
    }
}

/// A script listens to events of `kind`: when `animationiteration`s are to come
/// is worked out only for those somebody hears.
pub(super) fn note_listener(ctx: &Context, kind: &str) {
    let host = ctx.realm().host_defined();
    if let Some(reg) = host
        .get::<Registry>()
        .filter(|_| kind == "animationiteration")
    {
        let any = !reg.records.borrow().is_empty();
        let mut w = reg.waits.borrow_mut();
        (w.heard, w.script) = (w.heard || any, w.script || any);
        drop(w);
        reg.arm(ctx);
    }
}

/// `due()`: `[again, id…]`: the animations whose time has come, once, and whether
/// all others have to say again (`at`) when theirs is.
fn due(_t: &JsValue, _a: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let now = clock(ctx);
    let mut out = Vec::new();
    if let Some(reg) = ctx.realm().host_defined().get::<Registry>() {
        let mut w = reg.waits.borrow_mut();
        out.push(std::mem::take(&mut w.heard).into());
        // Not those of the transitions: `wake` saw to these.
        while let Some(&(due, id)) = w.due.first().filter(|d| d.0 <= now) {
            w.due.remove(&(due, id));
            w.of.remove(&id);
            out.push(JsValue::from(id as f64));
        }
    }
    Ok(JsArray::from_iter(out, ctx).into())
}

/// `order([element…])`: the place of each in the document, that of one that is
/// not in it after them all.
fn order(_t: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let list = args.first().and_then(JsValue::as_object);
    let n = match &list {
        Some(l) => l.get(js_string!("length"), ctx)?.to_number(ctx)? as usize,
        None => 0,
    };
    let mut els = Vec::new();
    for i in 0..n {
        let el = list.as_ref().map(|l| l.get(i, ctx)).transpose()?;
        let el = el.as_ref().and_then(JsValue::as_object);
        els.push(el.and_then(|e| e.downcast_ref::<NodeHandle>().map(|h| h.clone())));
    }
    let host = ctx.realm().host_defined();
    let Some(state) = host.get::<DomState>() else {
        return Ok(JsValue::null());
    };
    let doc = state.doc.borrow();
    let mut place: HashMap<NodeId, usize> = els
        .iter()
        .flatten()
        .filter(|h| Rc::ptr_eq(&h.shared, &state.doc))
        .map(|h| (h.id, usize::MAX))
        .collect();
    let (mut left, mut next, mut stack) = (place.len(), 0, vec![doc.root()]);
    while let Some(id) = stack.pop().filter(|_| left > 0) {
        if let Some(p) = place.get_mut(&id) {
            *p = next;
            left -= 1;
        }
        next += 1;
        stack.extend(doc.children(id).into_iter().rev());
        stack.extend(doc.shadow_root(id));
    }
    let of = |h: &Option<NodeHandle>| {
        let own = h.as_ref().filter(|h| Rc::ptr_eq(&h.shared, &state.doc));
        let p = own.and_then(|h| place.get(&h.id)).copied();
        JsValue::from(p.unwrap_or(usize::MAX).min(doc.node_count() as usize) as f64)
    };
    let out: Vec<JsValue> = els.iter().map(of).collect();
    drop(doc);
    drop(host);
    Ok(JsArray::from_iter(out, ctx).into())
}

// The records looked at for transitions, and what was done about them.
#[cfg(test)]
thread_local! {
    pub(super) static WORK: Cell<usize> = const { Cell::new(0) };
}

/// E139-M20: whether a style sheet in a shadow tree may have one, of which
/// `DomState::sheets` does not tell.
fn shadow_animates(doc: &Document) -> bool {
    let named = |s: &str| s.contains("transition") || s.contains("animation");
    let sheet = |id: NodeId| {
        let text = |&c: &NodeId| match doc.kind(c) {
            starfish_dom::NodeKind::Text(t) => named(t),
            _ => false,
        };
        doc.tag_name(id) == Some("style") && doc.children(id).iter().any(text)
    };
    let cssom = doc.cssom();
    !doc.shadow_hosts().is_empty()
        && (cssom.rewritten.values().any(|(_, css)| named(css))
            || cssom.adopted.values().flatten().any(|css| named(css))
            || (0..doc.node_count()).map(NodeId::from_index).any(sheet))
}

/// Whether a `style` attribute has an animation or a transition.
fn inline_animates(doc: &Document) -> bool {
    (0..doc.node_count()).map(NodeId::from_index).any(|id| {
        let style = doc.get_attribute(id, "style");
        style.is_some_and(|s| s.contains("transition") || s.contains("animation"))
    })
}

/// The element and the pseudo-element as animation.js has them.
fn target_row((id, pseudo): &Target, ctx: &mut Context) -> JsResult<[JsValue; 2]> {
    // E234-M6: the nodes of a view transition are pseudo-elements of the root element.
    let shared = super::doc_state_shared(ctx)?;
    let (own, root) = {
        let doc = shared.borrow();
        (super::view_transition::name_of_node(&doc, *id), doc.document_element())
    };
    match (own, root) {
        (Some(name), Some(root)) => Ok([wrap_node(root, ctx)?.into(), text(&name)]),
        _ => Ok([wrap_node(*id, ctx)?.into(), pseudo_name(pseudo)]),
    }
}

fn pseudo_name(p: &Option<PseudoElement>) -> JsValue {
    match p {
        Some(PseudoElement::Before) => js_string!("::before").into(),
        Some(PseudoElement::After) => js_string!("::after").into(),
        Some(PseudoElement::Marker) => js_string!("::marker").into(),
        _ => JsValue::null(),
    }
}

/// `(element, pseudo)` arguments; only elements of this document render.
fn target_arg(args: &[JsValue], state: &DomState) -> Option<Target> {
    let el = args.first().and_then(JsValue::as_object)?;
    let h = el.downcast_ref::<NodeHandle>()?.clone();
    let pseudo = match args
        .get(1)
        .and_then(JsValue::as_string)
        .map(|s| s.to_std_string_escaped())
    {
        None => None,
        Some(s) => Some(match s.as_str() {
            "::before" => PseudoElement::Before,
            "::after" => PseudoElement::After,
            "::marker" => PseudoElement::Marker,
            s => {
                let p = super::view_transition::pseudo_of(s)?; // E234-M6
                let node = super::view_transition::node_of(&state.doc.borrow(), h.id, &p);
                return Some((node.filter(|_| Rc::ptr_eq(&h.shared, &state.doc))?, None));
            }
        }),
    };
    Rc::ptr_eq(&h.shared, &state.doc).then_some((h.id, pseudo))
}

/// `hook(f, g)`: what a style change event runs, and what `wake` does.
fn hook(_t: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let run = NativeFunction::from_fn_ptr(wake);
    let run = FunctionObjectBuilder::new(ctx.realm(), run).build().into();
    let own = |i: usize| args.get(i).and_then(JsValue::as_object);
    if let Some(reg) = ctx.realm().host_defined().get::<Registry>() {
        *reg.hook.borrow_mut() = own(0).zip(own(1)).map(|(f, g)| [f, g, run]);
    }
    Ok(JsValue::undefined())
}

fn flush_now(_t: &JsValue, _a: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    style_change_event(ctx);
    Ok(JsValue::undefined())
}

/// As written: 0.3s is 300 ms, not that of the f32.
pub(super) fn milliseconds(s: f32) -> f64 {
    (f64::from(s) * 1e6).round() / 1e3
}

fn ms(s: f32) -> JsValue {
    JsValue::from(milliseconds(s))
}

fn text(s: &str) -> JsValue {
    JsString::from(s).into()
}

/// `styleChange()`: `[animations, properties, targets, number]`: `[element, pseudo, [[name,
/// duration, delay, iterations, direction, fill, easing, composite, paused, tree]…]]`
/// where the list of animations is another, and `[element, pseudo, property,
/// from, to, duration, delay, easing, startable]` where a transition may start,
/// and `[element, pseudo]` where the style is another and one runs.
fn style_change(_t: &JsValue, _a: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let (mut anims, changed, turned) = {
        let host = ctx.realm().host_defined();
        let found = host.get::<Registry>().map(|r| r.found.take());
        found.unwrap_or_default()
    };
    // E234-M6: what was in a view transition goes before what has its name in the next.
    let shared = super::doc_state_shared(ctx)?;
    let gone = |t: &Target| super::view_transition::name_of_node(&shared.borrow(), t.0).is_some();
    anims.sort_by_key(|(t, list)| !(list.is_empty() && gone(t)));
    let mut rows = Vec::new();
    for (target, list) in anims {
        let mut items: Vec<JsValue> = Vec::new();
        for a in list {
            let direction = match a.direction {
                AnimDirection::Normal => "normal",
                AnimDirection::Reverse => "reverse",
                AnimDirection::Alternate => "alternate",
                AnimDirection::AlternateReverse => "alternate-reverse",
            };
            let fill = match a.fill_mode {
                AnimFillMode::None => "none",
                AnimFillMode::Forwards => "forwards",
                AnimFillMode::Backwards => "backwards",
                AnimFillMode::Both => "both",
            };
            let item = [
                text(&a.name),
                ms(a.duration_s),
                ms(a.delay_s),
                JsValue::from(f64::from(a.iteration_count)),
                text(direction),
                text(fill),
                text(&serialize_easing(&a.timing)),
                text(composite_name(a.composite)),
                JsValue::from(a.paused),
                a.tree.map_or(JsValue::null(), |t| JsValue::from(t.index())), // E229-M3
            ];
            items.push(JsArray::from_iter(item, ctx).into());
        }
        let list = JsArray::from_iter(items, ctx).into();
        let [el, pseudo] = target_row(&target, ctx)?;
        let row = [el, pseudo, list];
        rows.push(JsArray::from_iter(row, ctx).into());
    }
    let anims: JsValue = JsArray::from_iter(rows, ctx).into();
    let mut rows = Vec::new();
    for c in changed {
        let [el, pseudo] = target_row(&c.target, ctx)?;
        let row = [
            el,
            pseudo,
            text(&c.property),
            text(&c.from),
            text(&c.to),
            ms(c.transition.duration_s),
            ms(c.transition.delay_s),
            text(&serialize_easing(&c.transition.timing)),
            JsValue::from(c.interpolable || c.transition.discrete),
        ];
        rows.push(JsArray::from_iter(row, ctx).into());
    }
    let changed: JsValue = JsArray::from_iter(rows, ctx).into();
    let mut rows = Vec::new();
    for target in turned {
        let row = target_row(&target, ctx)?;
        rows.push(JsArray::from_iter(row, ctx).into());
    }
    let turned: JsValue = JsArray::from_iter(rows, ctx).into();
    let host = ctx.realm().host_defined();
    let number = host.get::<Registry>().map_or(0, |r| r.generation.get());
    drop(host);
    let number = JsValue::from(number as f64);
    Ok(JsArray::from_iter([anims, changed, turned, number], ctx).into())
}

fn composite_name(c: Composite) -> &'static str {
    match c {
        Composite::Replace => "replace",
        Composite::Add => "add",
        Composite::Accumulate => "accumulate",
    }
}

/// `keyframes(name, easing, tree)`: the JSON `[[offset, easing, composite, [[name,
/// value]…]]…]` of the `@keyframes` rule, null without one.
fn keyframes(_t: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let (name, easing) = (str_arg(args, 0, ctx)?, str_arg(args, 1, ctx)?);
    let host = ctx.realm().host_defined();
    let Some(state) = host.get::<DomState>() else {
        return Ok(JsValue::null());
    };
    let sheets = state.sheets();
    let easing = parse_easing(&easing).unwrap_or(Easing::Linear);
    let tree = args.get(2).and_then(JsValue::as_number).map(|n| NodeId::from_index(n as u32));
    let json = starfish_style::with_keyframes(&state.doc.borrow(), &sheets, tree, &name, |r| {
        let row = |f: &Frame| {
            let of = f.composite.map(composite_name);
            serde_json::json!([f.offset, serialize_easing(&f.easing), of, f.decls])
        };
        Value::from(css_frames(r, &easing).iter().map(row).collect::<Vec<_>>())
    });
    Ok(json.map_or(JsValue::null(), |j| text(&j.to_string())))
}

/// `transition(element, pseudo, property)`: `[value, duration, delay, easing,
/// discrete]` as the styles have them now, null when it has no transition,
/// undefined when the last style change left the element as it was.
fn transition(_t: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let prop = str_arg(args, 2, ctx)?;
    let found = {
        let host = ctx.realm().host_defined();
        let (state, reg) = (host.get::<DomState>(), host.get::<Registry>());
        let target = state.and_then(|s| target_arg(args, s));
        if target
            .as_ref()
            .zip(reg)
            .is_some_and(|(t, reg)| !reg.watch.borrow().touched(t))
        {
            return Ok(JsValue::undefined());
        }
        target
            .zip(reg)
            .and_then(|(t, reg)| reg.watch.borrow().transition(&t, &prop))
    };
    let Some((value, t)) = found else {
        return Ok(JsValue::null());
    };
    let row = [
        text(&value),
        ms(t.duration_s),
        ms(t.delay_s),
        text(&serialize_easing(&t.timing)),
        JsValue::from(t.discrete),
    ];
    Ok(JsArray::from_iter(row, ctx).into())
}

/// `current(element, pseudo, property, to)`: `[value, turns]`: what it is with
/// the running transitions, as before the last style change, and whether that
/// turns into `to`.
fn current(_t: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let (prop, to) = (str_arg(args, 2, ctx)?, str_arg(args, 3, ctx)?);
    let found = {
        let host = ctx.realm().host_defined();
        let (Some(state), Some(reg)) = (host.get::<DomState>(), host.get::<Registry>()) else {
            return Ok(JsValue::null());
        };
        let Some(target) = target_arg(args, state) else {
            return Ok(JsValue::null());
        };
        let now = clock(ctx) as f64;
        let on = reg.on.borrow();
        let ids = on.get(&target.0).map_or(&[][..], |ids| ids);
        let effects = effects(&reg.records.borrow(), ids, &target, now);
        let watch = reg.watch.borrow();
        watch.current(&target, &effects, &prop, &to)
    };
    let Some((value, turns)) = found else {
        return Ok(JsValue::null());
    };
    Ok(JsArray::from_iter([text(&value), turns.into()], ctx).into())
}

/// `base(element, pseudo, property)`: its value in the styles without animations.
fn base(_t: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let prop = str_arg(args, 2, ctx)?;
    let host = ctx.realm().host_defined();
    let (Some(state), Some(reg)) = (host.get::<DomState>(), host.get::<Registry>()) else {
        return Ok(text(""));
    };
    let watch = reg.watch.borrow();
    let style = target_arg(args, state).and_then(|t| Some(watch.style(&t)?.clone()));
    let value = style.and_then(|s| starfish_style::serialize::value(&s, None, &prop));
    Ok(text(&value.unwrap_or_default()))
}

/// `longhands(property[, element])`: those it sets, or itself; as physical
/// ones for an element.
fn longhands(_t: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let name = str_arg(args, 0, ctx)?;
    let host = ctx.realm().host_defined();
    let watch = host.get::<Registry>().map(|r| r.watch.borrow());
    let target = host
        .get::<DomState>()
        .and_then(|s| target_arg(args.get(1..).unwrap_or_default(), s));
    let style = watch.as_ref().zip(target).and_then(|(w, t)| w.style(&t));
    let one = |n: &&str| {
        style
            .and_then(|s| starfish_style::serialize::physical(s, n))
            .unwrap_or(n.to_string())
    };
    let own = [name.as_str()];
    let all = starfish_style::shorthands::longhands(&name).unwrap_or(&own);
    Ok(text(&all.iter().map(one).collect::<Vec<_>>().join(" ")))
}

/// `commit(properties, id, element, …)`: the values the effects on the element
/// up to and with animation `id`, in the state `sync` takes, make of the
/// properties; null when it is not rendered.
fn commit(_t: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let props = str_arg(args, 0, ctx)?;
    let args = args.get(1..).unwrap_or_default();
    let id = args.first().map_or(Ok(0.0), |v| v.to_number(ctx))? as u64;
    let own = snapshot(id, args, ctx)?;
    let now = clock(ctx) as f64;
    let values = {
        let host = ctx.realm().host_defined();
        let (Some(state), Some(reg)) = (host.get::<DomState>(), host.get::<Registry>()) else {
            return Ok(JsValue::null());
        };
        let Some(target) = target_arg(args.get(1..).unwrap_or_default(), state) else {
            return Ok(JsValue::null());
        };
        // E139-M19: by the styles, which `watch` has not of a page that has no
        // animation in CSS.
        let rendered = {
            let (tree, doc) = (state.styled(), state.doc.borrow());
            let mut up = std::iter::successors(Some(target.0), |&n| doc.parent(n));
            let mut up = up.by_ref().filter(|&n| doc.tag_name(n).is_some());
            let none = starfish_style::Display::None;
            up.all(|n| tree.get(n).is_some_and(|s| s.display != none))
        };
        if !rendered {
            return Ok(JsValue::null());
        }
        let level = own.as_ref().map(|s| s.level);
        let below = |(i, r): &(&u64, &Record)| {
            let on = |s: &&Snapshot| s.target == target && (Some(s.level), **i) < (level, id);
            r.last().is_some_and(|s| on(&s))
        };
        let own = Record {
            history: vec![(0.0, own)],
        };
        let last = |r: &Record| Record {
            history: vec![(0.0, r.last().cloned())],
        };
        let records = reg.records.borrow();
        let below = records.iter().filter(below).map(|r| last(r.1));
        let all: Vec<Record> = below.chain([own]).collect();
        let overrides = overrides_of(all.iter(), now, true);
        let mut tree = state.styled().clone();
        let (doc, vp) = (state.doc.borrow(), state.viewport.get());
        starfish_style::apply_overrides(&doc, &state.sheets(), &mut tree, &overrides, vp);
        let style = tree.get(target.0).cloned();
        let value = |p: &str| starfish_style::computed_text(style.as_ref()?, p);
        props
            .split(' ')
            .map(|p| value(p).unwrap_or_default())
            .collect::<Vec<_>>()
    };
    Ok(JsArray::from_iter(values.iter().map(|v| text(v)), ctx).into())
}

/// `known(property)`: whether CSS has it.
fn known(_t: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    Ok(starfish_style::serialize::initial(&str_arg(args, 0, ctx)?)
        .is_some()
        .into())
}

/// `hears(element, type)`: whether anything on the way of such an event from
/// the element listens to it.
fn hears(_t: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let kind = str_arg(args, 1, ctx)?;
    let el = args.first().and_then(JsValue::as_object);
    let host = ctx.realm().host_defined();
    let own = el.and_then(|e| e.downcast_ref::<NodeHandle>().map(|h| h.clone()));
    let Some((state, el)) = host.get::<DomState>().zip(own) else {
        return Ok(false.into());
    };
    let own = Rc::ptr_eq(&el.shared, &state.doc);
    Ok((!own || heard(state, el.id, &kind)).into())
}

fn heard(state: &DomState, id: NodeId, kind: &str) -> bool {
    let (doc, listeners) = (state.doc.borrow(), state.listeners.borrow());
    // E232-M1: and by its old name.
    let kinds = Some(kind).into_iter().chain(super::event::legacy_type(kind));
    let mut names: Vec<_> = kinds.map(|k| (format!("on{}", k.to_ascii_lowercase()), (WINDOW_KEY, k.to_string()))).collect();
    let mut listens = |k: u32, n: Option<NodeId>| {
        names.iter_mut().any(|(attribute, key)| {
            key.0 = k;
            listeners.get(key).is_some_and(|l| !l.is_empty())
                || n.is_some_and(|n| doc.get_attribute(n, attribute).is_some())
        })
    };
    let up = |n: &NodeId| doc.assigned_slot(*n).or_else(|| doc.parent(*n));
    listens(WINDOW_KEY, None)
        || std::iter::successors(Some(id), up).any(|n| listens(n.index(), Some(n)))
}

// --- natives ---

fn str_arg(args: &[JsValue], i: usize, ctx: &mut Context) -> JsResult<String> {
    let v = args.get(i).cloned().unwrap_or_default();
    Ok(v.to_string(ctx)?.to_std_string_escaped())
}

fn opt_num(v: Option<f64>) -> JsValue {
    v.map_or(JsValue::null(), JsValue::from)
}

/// `now()`: the document timeline (the virtual script clock), ms.
fn now(_t: &JsValue, _a: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    Ok(JsValue::from(clock(ctx) as f64))
}

/// `easing(text)`: its serialization, or null when it is not an easing.
fn easing(_t: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let s = str_arg(args, 0, ctx)?;
    Ok(parse_easing(&s).map_or(JsValue::null(), |e| {
        JsString::from(serialize_easing(&e).as_str()).into()
    }))
}

/// `valid(property, value)`: false when the style crate rejects the value.
fn valid(_t: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let (prop, value) = (str_arg(args, 0, ctx)?, str_arg(args, 1, ctx)?);
    Ok((starfish_style::declaration_valid(&prop, &value) != Some(false)).into())
}

/// `timing(…timingArgs, localTime, backwards)`: the computed timing.
fn timing(_t: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let t = timing_arg(args, 0, ctx)?;
    let local = match args.get(8) {
        Some(v) if !v.is_null_or_undefined() => Some(v.to_number(ctx)?),
        _ => None,
    };
    let c = compute(&t, local, args.get(9).is_some_and(JsValue::to_boolean));
    let phase = match c.phase {
        Phase::Before => "before",
        Phase::Active => "active",
        Phase::After => "after",
        Phase::Idle => "idle",
    };
    let all = Attribute::all();
    let obj = ObjectInitializer::new(ctx)
        .property(js_string!("activeDuration"), c.active_duration, all)
        .property(js_string!("endTime"), c.end_time, all)
        .property(js_string!("phase"), JsString::from(phase), all)
        .property(js_string!("activeTime"), opt_num(c.active_time), all)
        .property(js_string!("progress"), opt_num(c.progress), all)
        .property(js_string!("currentIteration"), opt_num(c.iteration), all)
        .build();
    Ok(obj.into())
}

/// `sync(id, element, pseudo, start, hold, rate, level, order, composite,
/// accumulate, …timingArgs, framesJSON)`: record animation `id`'s state from now
/// on (`element` null: no effect; no `framesJSON`: those it has).
fn sync(_t: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let id = args.first().map_or(Ok(0.0), |v| v.to_number(ctx))? as u64;
    let snap = snapshot(id, args, ctx)?;
    let since = clock(ctx) as f64;
    if let Some(reg) = ctx.realm().host_defined().get::<Registry>() {
        reg.push(id, since, snap);
    }
    Ok(JsValue::undefined())
}

/// What the arguments of `sync` say.
fn snapshot(id: u64, args: &[JsValue], ctx: &mut Context) -> JsResult<Option<Snapshot>> {
    if !args.get(1).is_some_and(JsValue::is_object) {
        return Ok(None);
    }
    let timing = timing_arg(args, 10, ctx)?;
    let composite = composite_of(&str_arg(args, 8, ctx)?).unwrap_or_default();
    let host = ctx.realm().host_defined();
    let (Some(state), Some(reg)) = (host.get::<DomState>(), host.get::<Registry>()) else {
        return Ok(None);
    };
    let Some(target) = target_arg(args.get(1..).unwrap_or_default(), state) else {
        return Ok(None);
    };
    let time = |i: usize| args.get(i).and_then(JsValue::as_number);
    let frames = match args.get(18).and_then(JsValue::as_string) {
        None => {
            let records = reg.records.borrow();
            let last = records.get(&id).and_then(Record::last);
            last.map(|s| s.state.frames.clone()).unwrap_or_default()
        }
        Some(json) => {
            let mut kept = reg.frames.borrow_mut();
            match kept.as_ref().filter(|k| k.0 == json) {
                Some((_, frames)) => frames.clone(),
                None => {
                    let frames = Rc::new(frames_of(&json.to_std_string_escaped()));
                    *kept = Some((json, frames.clone()));
                    frames
                }
            }
        }
    };
    Ok(Some(Snapshot {
        target,
        level: (time(6).unwrap_or(0.0) as u32, time(7).unwrap_or(0.0) as u32),
        state: Playing {
            start: time(3),
            hold: time(4),
            rate: time(5).unwrap_or(1.0),
            timing,
            composite,
            accumulate: args.get(9).is_some_and(JsValue::to_boolean),
            frames,
        },
    }))
}

/// The keyframes animation.js gives: `[[offset, easing, composite, [[name,
/// value]…]]…]`.
fn frames_of(json: &str) -> Vec<Frame> {
    let v: Value = serde_json::from_str(json).unwrap_or_default();
    let frame = |f: &Value| {
        let pair = |d: &Value| Some((d[0].as_str()?.to_string(), d[1].as_str()?.to_string()));
        let decls: Vec<_> = f[3].as_array()?.iter().filter_map(pair).collect();
        let easing = parse_easing(f[1].as_str()?).unwrap_or(Easing::Linear);
        let composite = f[2].as_str().and_then(composite_of);
        Some(Frame::new(f[0].as_f64()?, easing, composite, &decls))
    };
    v.as_array()
        .into_iter()
        .flatten()
        .filter_map(frame)
        .collect()
}

#[cfg(test)]
mod e100_tests {
    use super::*;

    #[test]
    fn easing_parse_validate_serialize() {
        let ser = |s: &str| parse_easing(s).map(|e| serialize_easing(&e));
        assert_eq!(ser("ease-in-out").as_deref(), Some("ease-in-out"));
        assert_eq!(ser("step-start").as_deref(), Some("steps(1, start)"));
        assert_eq!(ser("steps(2, end)").as_deref(), Some("steps(2)"));
        assert_eq!(
            ser("cubic-bezier(0.1, 5, 0.23, 0)").as_deref(),
            Some("cubic-bezier(0.1, 5, 0.23, 0)")
        );
        for bad in [
            "",
            "7",
            "initial",
            "var(--x)",
            "ease, ease-out",
            "cubic-bezier(1.1, 0, 1, 1)",
        ] {
            assert_eq!(ser(bad), None, "{bad}");
        }
        for bad in [
            "steps(0)",
            "steps(3, nowhere)",
            "steps(1, jump-none)",
            "steps(-1, start)",
        ] {
            assert_eq!(ser(bad), None, "{bad}");
        }
    }

    /// Console output of `js` run at load (asserting no script errors).
    fn run(js: &str) -> String {
        let html = format!(
            "<body><div id=t></div><script>const t = document.getElementById('t');{js}</script>"
        );
        let mut doc = starfish_html::parse(&html);
        let base = starfish_net::Url::parse("file:///x/index.html").unwrap();
        let loader = starfish_net::LocalLoader;
        let out = crate::run_scripts(
            &mut doc,
            &base,
            &loader,
            std::rc::Rc::new(Vec::new()),
            800.0,
        );
        assert!(out.errors.is_empty(), "script errors: {:?}", out.errors);
        let lines: Vec<String> = out.console.iter().map(|m| m.text.clone()).collect();
        lines.join("|")
    }

    #[test]
    fn keyframes_normalize_both_forms() {
        // Property-indexed: values spread evenly, merged by offset, camelCase
        // names kept, numbers stringified, non-animatable names skipped.
        let js = "const e = new KeyframeEffect(t, {opacity: [0, 0.5, 1], backgroundColor: ['red', 'blue'], \
                  float: 'left', animationName: 'x', easing: 'ease-in'});\
                  console.log(JSON.stringify(e.getKeyframes()))";
        assert_eq!(
            run(js),
            r#"[{"offset":null,"computedOffset":0,"easing":"ease-in","composite":"auto","backgroundColor":"red","opacity":"0"},{"offset":null,"computedOffset":0.5,"easing":"ease-in","composite":"auto","opacity":"0.5"},{"offset":null,"computedOffset":1,"easing":"ease-in","composite":"auto","backgroundColor":"blue","opacity":"1"}]"#
        );
        // Array form: null offsets spaced between the specified ones; cssFloat.
        let js = "const e = new KeyframeEffect(t, [{left: '0px'}, {left: '5px', offset: 0.75}, {left: '6px'}, \
                  {left: '10px', cssFloat: 'left'}]);\
                  console.log(e.getKeyframes().map(k => k.computedOffset).join(), e.getKeyframes()[3].cssFloat)";
        assert_eq!(run(js), "0,0.75,0.875,1 left");
    }

    #[test]
    fn keyframe_and_timing_errors() {
        let js = "for (const f of [() => t.animate([{offset: 0.6}, {offset: 0.4}]), () => t.animate([{offset: 2}]), \
                  () => t.animate({opacity: [0, 1], easing: 'bogus'}), () => t.animate(null, -1), \
                  () => t.animate(null, {easing: 'steps(0)'}), () => t.animate(null, {iterations: NaN})]) \
                  { try { f(); console.log('no'); } catch (e) { console.log(e.name); } }";
        assert_eq!(run(js), ["TypeError"; 6].join("|"));
    }

    #[test]
    fn animation_state_machine() {
        let js = "const a = t.animate(null, {duration: 1000, delay: 100, iterations: 2, easing: 'step-end'});\
                  console.log(a.playState, a.pending, a.startTime, a.currentTime, document.timeline.currentTime);\
                  a.pause(); a.currentTime = 600;\
                  const c = a.effect.getComputedTiming();\
                  console.log(a.playState, c.activeDuration, c.endTime, c.localTime, c.progress, c.currentIteration, a.effect.getTiming().easing);\
                  a.playbackRate = -1; a.play(); console.log(a.currentTime, a.pending);\
                  a.finish(); console.log(a.playState, a.currentTime); a.cancel(); console.log(a.playState, a.currentTime);\
                  const b = t.animate(null, 1000); b.finished.catch(e => console.log('finished', e.name)); b.cancel();\
                  console.log(Animation.length, KeyframeEffect.length, typeof document.getAnimations, document.timeline instanceof DocumentTimeline)";
        assert_eq!(
            run(js),
            "running true null 0 0|paused 2000 2100 600 0 0 steps(1)|600 true|finished 0|idle null|0 1 function true|finished AbortError"
        );
    }

    #[test]
    fn get_animations_lists_relevant_ones() {
        let js = "const a = t.animate({opacity: [0, 1]}, 1000); const b = document.body.animate({opacity: [0, 1]}, 1000);\
                  a.id = 'a';\
                  console.log(document.getAnimations().length, t.getAnimations()[0] === a, document.body.getAnimations().length,\
                  document.body.getAnimations({subtree: true}).length);\
                  b.cancel(); console.log(document.getAnimations().map(x => x.id).join())";
        assert_eq!(run(js), "2 true 1 2|a");
    }

    /// The same with a style sheet.
    fn styled(css: &str, js: &str) -> String {
        let html = format!(
            "<body><div id=t></div><script>const t = document.getElementById('t');{js}</script>"
        );
        let mut doc = starfish_html::parse(&html);
        let base = starfish_net::Url::parse("file:///x/index.html").unwrap();
        let sheets = std::rc::Rc::new(vec![starfish_css::parse_stylesheet(css)]);
        let out = crate::run_scripts(&mut doc, &base, &starfish_net::LocalLoader, sheets, 800.0);
        assert!(out.errors.is_empty(), "script errors: {:?}", out.errors);
        out.console
            .iter()
            .map(|m| m.text.clone())
            .collect::<Vec<_>>()
            .join("|")
    }

    // E139-M1: a CSS animation is an object whose state is the one styles have.
    #[test]
    fn scripts_control_css_animations() {
        let css = "@keyframes k { from { width: 100px } to { width: 200px } }
                   #t { width: 10px; animation: k 1s linear }";
        let js = "const cs = getComputedStyle(t), [a] = t.getAnimations(), log = [];
                  const said = (e) => console.log(e.type, e.elapsedTime);
                  t.onanimationstart = t.onanimationend = t.onanimationcancel = said;
                  log.push(cs.width); a.currentTime = 500; log.push(cs.width);
                  a.effect.updateTiming({ duration: 2000 }); log.push(cs.width);
                  t.style.animationPlayState = 'paused'; log.push(a.playState);
                  t.style.animationName = 'none';
                  log.push(cs.width, a.playState, t.getAnimations().length);
                  t.style.animation = ''; console.log(log.join());
                  setTimeout(() => console.log(cs.width), 250);";
        let want = "100px,150px,125px,paused,10px,idle,0|animationstart 0|125px|animationend 1";
        assert_eq!(styled(css, js), want);
    }

    // E139-M2
    #[test]
    fn style_changes_start_transitions() {
        let css = "#t { width: 0px; transition: width 1s linear } #t.on { width: 100px }";
        let js = "const cs = getComputedStyle(t), log = (...a) => console.log(...a); cs.width;
                  const said = (e) => log(e.type, e.propertyName, e.elapsedTime);
                  for (const n of ['run', 'start', 'end', 'cancel']) t['ontransition' + n] = said;
                  t.className = 'on'; log(cs.width, t.getAnimations()[0].transitionProperty);
                  setTimeout(() => { log(cs.width); t.className = '';
                    log(cs.width, t.getAnimations()[0].effect.getTiming().duration); }, 250);
                  setTimeout(() => log(cs.width, t.getAnimations().length), 600);";
        let want = "0px width|transitionrun width 0|transitionstart width 0|25px|25px 250|\
                    transitioncancel width 0.25|\
                    transitionrun width 0|transitionstart width 0|transitionend width 0.25|0px 0";
        assert_eq!(styled(css, js), want);
    }

    // E139-M4
    #[test]
    fn effects_on_pseudo_elements_and_committed_styles() {
        let css = "#t { opacity: 0.1 } #t::before { content: 'x'; width: 1px }";
        let js = "const pseudoElement = '::before', opacity = 0.4;
                  const o = { duration: 100, pseudoElement };
                  const last = { duration: 1, fill: 'forwards' };
                  const a = t.animate({ width: ['0px', '100px'] }, o);
                  a.currentTime = 50;
                  console.log(getComputedStyle(t, '::before').width, a.effect.pseudoElement);
                  console.log(t.getAnimations().length, t.getAnimations({ subtree: true }).length);
                  const b = t.animate({ opacity, composite: 'add' }, last);
                  b.finish(); b.commitStyles(); console.log(t.style.opacity);";
        assert_eq!(styled(css, js), "50px ::before|0 1|0.5");
    }

    // E139-M8: elements that are in no document have no order, but the list has.
    #[test]
    fn events_of_detached_elements_come_in_creation_order() {
        let css = "@keyframes k { to { opacity: 0 } } i { animation: k 1s }";
        let js = "const all = [], log = [];
                  for (let n = 0; n < 40; n++) {
                    const i = all[n * 17 % 40] = document.createElement('i');
                    i.n = n; i.onanimationcancel = () => log.push(i.n);
                  }
                  t.append(...all.slice(0, 40).sort((a, b) => a.n - b.n)); all[0].offsetTop;
                  setTimeout(() => { for (const i of all) i.remove(); }, 100);
                  setTimeout(() => console.log(log.length, log.every((n, i) => n === i)), 200);";
        assert_eq!(styled(css, js), "40 true");
    }

    // E139-M9: the animations do not use up the timers of the page.
    #[test]
    fn transitions_leave_the_page_its_timers() {
        let css = "* { transition: all .3s } .on { color: red; opacity: 0.5 }";
        let js = "let n = 0;
                  for (const e of ['run', 'start', 'end'])
                    t.addEventListener('transition' + e, () => n++);
                  for (let i = 0; i < 2000; i++) t.append(document.createElement('p'));
                  t.offsetTop;
                  for (const p of t.children) p.className = 'on';
                  setTimeout(() => console.log(n, document.getAnimations().length), 1000);";
        assert_eq!(styled(css, js), "12000 0");
    }

    // E139-M9: each transition costs the same, however many run.
    #[test]
    fn the_work_grows_with_the_transitions() {
        let css = "p { transition: opacity .3s, color .3s } .on { opacity: 0; color: red }";
        let work = |n: usize| {
            let js = format!(
                "for (let i = 0; i < {n}; i++) t.append(document.createElement('p'));
                 t.offsetTop; const all = [...t.children];
                 for (const p of all) p.className = 'on';
                 setTimeout(() => {{ for (const p of all) p.className = ''; }}, 100);
                 let k = 0; const one = () => {{ if (k < 50) all[k++].title = k; }};
                 setInterval(one, 8);"
            );
            let before = WORK.get();
            styled(css, &js);
            WORK.get() - before
        };
        let (few, many) = (work(50), work(200));
        assert!(few > 0 && many < few * 5, "{few} for 50, {many} for 200");
    }

    // E139-M9: with a listener on the root, as React has it.
    #[test]
    fn an_iteration_event_a_frame() {
        let css = "@keyframes k { to { opacity: 0 } } i { animation: k 1ms infinite }
                   b { animation: k 400ms infinite }";
        let js = "let n = 0, m = 0;
                  const heard = (e) => { e.target.localName === 'i' ? n++ : m++ };
                  document.addEventListener('animationiteration', heard);
                  t.innerHTML = '<i></i><b></b><b></b>';
                  setTimeout(() => console.log(n > 50 && n < 70, m), 1000);";
        assert_eq!(styled(css, js), "true 4");
        // One that comes late.
        let js = "t.innerHTML = '<b></b>'; const b = t.firstChild;
                  setTimeout(() => b.addEventListener('animationiteration', (e) =>
                    console.log(e.elapsedTime), { once: true }), 900);";
        assert_eq!(styled(css, js), "1.2");
        // And one that comes while an event is on its way.
        let css = format!("{css} #t {{ width: 0; transition: width .4s linear }}");
        let js = "t.innerHTML = '<b></b>'; const [b] = t.children; t.offsetTop; const log = [];
                  setTimeout(() => { t.style.width = '9px';
                    for (const e of ['transitionrun', 'transitionend', 'animationiteration'])
                      document.addEventListener(e, () => log.push(performance.now()));
                    b.getAnimations() }, 50);
                  setTimeout(() => console.log(log.join()), 900);";
        assert_eq!(styled(&css, js), "50,400,450,800");
    }

    /// The outcome of the scripts on a page with a style sheet.
    fn outcome(css: &str, body: &str) -> crate::ScriptOutcome {
        let mut doc = starfish_html::parse(body);
        let base = starfish_net::Url::parse("file:///x/index.html").unwrap();
        let sheets = std::rc::Rc::new(vec![starfish_css::parse_stylesheet(css)]);
        crate::run_scripts(&mut doc, &base, &starfish_net::LocalLoader, sheets, 800.0)
    }

    // E139-M12: the picture is of one moment: that of the document.
    #[test]
    fn what_a_script_took_away_is_not_painted() {
        let css = "@keyframes k { from { opacity: 0 } } .on, b { animation: k 1s linear infinite }";
        let page = |js: &str| {
            outcome(
                css,
                &format!("<i id=t class=on></i><b></b><script>{js}</script>"),
            )
        };
        let opacity = |out: &crate::ScriptOutcome, at: f32| {
            let mut found: Vec<f32> = out
                .animations
                .overrides(at)
                .effects
                .values()
                .map(|e| e[0].progress)
                .collect();
            found.sort_by(f32::total_cmp);
            found
        };
        let out = page("setTimeout(() => t.className = '', 500)");
        assert_eq!(opacity(&out, 0.0), [0.5]);
        assert_eq!(opacity(&out, 0.75), [0.75]);
        // Nothing changed: as it was at any time.
        let out = page("setTimeout(() => t.getAnimations()[0].pause(), 500)");
        assert_eq!(opacity(&out, 0.25), [0.25, 0.25]);
        assert_eq!(opacity(&out, 0.75), [0.5, 0.75]);
    }

    // E139-M13: however often the page changes.
    #[test]
    fn a_late_style_change_counts() {
        let css = "@keyframes k { from { opacity: 0 } } .on { animation: k 1s infinite }";
        let body = "<i id=t class=on></i><p id=p></p><script>
            let n = 0; setInterval(() => { p.textContent = ++n }, 5);
            setTimeout(() => { t.className = '' }, 8000)</script>";
        assert!(outcome(css, body)
            .animations
            .overrides(12.0)
            .effects
            .is_empty());
    }

    // E139-M14: what a script does before anything reads a style is how the
    // page begins.
    #[test]
    fn the_first_style_read_starts_no_transition() {
        let css = "#t { transition: all .5s; width: 100px; height: 0 }
                   #t.open { width: 400px; height: 100px }";
        let js = "t.className = 'open'; console.log(t.offsetWidth, t.offsetHeight);
                  onload = () => { console.log(t.offsetHeight); t.className = '';
                    console.log(t.offsetHeight); };";
        assert_eq!(styled(css, js), "400 100|100|100");
    }

    // E139-M17: a duration of 70.00000000000001 ms ends once, and then the rest.
    #[test]
    fn a_reversed_linear_transition_ends() {
        let css = "@keyframes k { to { opacity: 0 } } .go { animation: k .3s }
                   #t { width: 0; transition: width .2s linear } #t.on { width: 300px }";
        let js = "const ends = []; t.offsetTop;
                  t.ontransitionend = () => ends.push(Math.round(performance.now()));
                  for (let i = 0; i < 8; i++) {
                    setTimeout(() => { t.className = 'on' }, i * 500);
                    setTimeout(() => { t.className = '' }, i * 500 + 63 + i * 7);
                  }
                  setTimeout(() => { t.innerHTML = '<b class=go></b>' }, 4000);
                  t.onanimationend = () => console.log(ends.length, performance.now());";
        assert_eq!(styled(css, js), "8 4300");
    }

    // E139-M16: as React listens at its root, after a style was read.
    #[test]
    fn late_listeners_lose_no_end() {
        let css = "@keyframes k { to { opacity: 0 } }
                   #t { animation: k .5s } b { animation: k 1s 2 }";
        let js = "t.innerHTML = '<b></b>'; t.offsetTop; const log = [];
                  for (const e of ['start', 'iteration', 'end'])
                    addEventListener('animation' + e, () => log.push(e + performance.now()));
                  setTimeout(() => console.log(log.join()), 3000);";
        let want = "start0,start0,end500,iteration1000,end2000";
        assert_eq!(styled(css, js), want);
    }

    // E139-M21
    #[test]
    fn a_pseudo_element_inherits_what_is_animated() {
        let css = "#t { color: rgb(0,0,0) } #t::before { content: 'x' }";
        let js = "const a = t.animate({ color: ['rgb(0,0,0)', 'rgb(200,0,0)'] }, 100);
                  a.currentTime = 50; console.log(getComputedStyle(t, '::before').color);";
        assert_eq!(styled(css, js), "rgb(100, 0, 0)");
    }

    // E139-M19
    #[test]
    fn styles_are_committed_on_a_page_without_css_animations() {
        let js = "const a = t.animate({ width: '30px' }, { duration: 1, fill: 'forwards' });
                  a.finish(); a.commitStyles(); a.cancel(); console.log(t.style.width);
                  t.parentNode.style.display = 'none';
                  try { a.commitStyles() } catch (e) { console.log(e.name) }";
        assert_eq!(styled("", js), "30px|InvalidStateError");
    }

    // E139-M20: a shadow tree is no reason to style a page nobody reads.
    #[test]
    fn a_shadow_root_without_animations_costs_no_styles() {
        use super::super::computed::STYLE_TREE_REBUILDS;
        let made = |css: &str| {
            let js = format!(
                "t.attachShadow({{ mode: 'open' }}).innerHTML = '<style>{css}</style><i>x</i>';
                 setInterval(() => {{ document.title += 'x' }}, 100);"
            );
            let before = STYLE_TREE_REBUILDS.get();
            styled("", &js);
            STYLE_TREE_REBUILDS.get() - before
        };
        assert_eq!(made("i { color: red }"), 0);
        assert!(made("i { transition: color 1s }") > 50);
    }

    // E139-M10: a spinner costs nothing while nobody looks, and itself then.
    #[test]
    fn only_what_animates_is_sampled_and_when_it_is_read() {
        use super::super::computed::SAMPLED;
        let css = "@keyframes k { to { rotate: 360deg } } #t { animation: k 1s infinite }";
        let sampled = |read: &str| {
            let js = format!(
                "for (let i = 0; i < 300; i++) document.body.append(document.createElement('p'));
                 const cs = getComputedStyle(t);
                 setInterval(() => {{ document.body.lastChild.title += 'x'; {read} }}, 100);"
            );
            let before = SAMPLED.get();
            styled(css, &js);
            SAMPLED.get() - before
        };
        assert_eq!(sampled(""), 0);
        assert_eq!(sampled("cs.rotate"), 100);
    }
}
