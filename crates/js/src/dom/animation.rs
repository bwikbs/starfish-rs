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
use std::rc::Rc;

use boa_engine::object::builtins::JsArray;
use boa_engine::object::ObjectInitializer;
use boa_engine::property::Attribute;
use boa_engine::{
    js_string, Context, Finalize, JsData, JsObject, JsResult, JsString, JsValue, NativeFunction,
    Source, Trace,
};
use serde_json::Value;
use starfish_css::Stylesheet;
use starfish_dom::{Document, NodeId};
use starfish_style::{
    composite_of, compute, css_frames, sample, AnimDirection, AnimFillMode, Animation,
    AnimationOverrides, Changed, Composite, Easing, Frame, JumpTerm, Phase, Playing, PseudoElement,
    StyleWatch, Target, Timing,
};

use super::{type_err, wrap_node, DomState, NodeHandle};

const SHIM: &str = include_str!("animation.js");
/// State changes kept per animation (the render-clock history).
// shortcut: older changes are dropped, so a render far before them sees the
// oldest kept state; keep more if a page re-times an animation that often.
const MAX_HISTORY: usize = 64;
/// Frames that look for style changes for one host event.
const MAX_ROUNDS: u32 = 1000;
/// Animations kept; the oldest go first.
// shortcut: a finished animation stays until then; drop finished, unfilled
// ones early if pages that start thousands of animations show up.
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
    let shim = ctx.eval(Source::from_bytes(SHIM))?;
    let shim = shim
        .as_callable()
        .ok_or_else(|| type_err("animation shim is not a function"))?;
    let native = ObjectInitializer::new(ctx)
        .function(NativeFunction::from_fn_ptr(now), js_string!("now"), 0)
        .function(NativeFunction::from_fn_ptr(easing), js_string!("easing"), 1)
        .function(NativeFunction::from_fn_ptr(valid), js_string!("valid"), 2)
        .function(NativeFunction::from_fn_ptr(timing), js_string!("timing"), 3)
        .function(NativeFunction::from_fn_ptr(sync), js_string!("sync"), 4)
        .function(NativeFunction::from_fn_ptr(hook), js_string!("hook"), 1)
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
        .function(NativeFunction::from_fn_ptr(commit), js_string!("commit"), 5)
        .function(NativeFunction::from_fn_ptr(known), js_string!("known"), 1)
        .function(
            NativeFunction::from_fn_ptr(listens),
            js_string!("listens"),
            1,
        )
        .build();
    shim.call(&JsValue::undefined(), &[native.into()], ctx)?;
    Ok(())
}

/// An easing as Web Animations accepts it: the CSS grammar plus the range
/// checks the style crate's lenient parse skips.
fn parse_easing(s: &str) -> Option<Easing> {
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

/// A JSON number, or `"Infinity"` / `"-Infinity"` (JSON has no infinities).
fn num(v: &Value) -> Option<f64> {
    v.as_f64().or_else(|| v.as_str()?.parse().ok())
}

fn timing_from_json(v: &Value) -> Option<Timing> {
    let n = |k: &str| num(&v[k]);
    Some(Timing {
        delay: n("delay")?,
        end_delay: n("endDelay")?,
        fill: match v["fill"].as_str()? {
            "forwards" => AnimFillMode::Forwards,
            "backwards" => AnimFillMode::Backwards,
            "both" => AnimFillMode::Both,
            _ => AnimFillMode::None,
        },
        iteration_start: n("iterationStart")?,
        iterations: n("iterations")?,
        duration: n("duration")?,
        direction: match v["direction"].as_str()? {
            "reverse" => AnimDirection::Reverse,
            "alternate" => AnimDirection::Alternate,
            "alternate-reverse" => AnimDirection::AlternateReverse,
            _ => AnimDirection::Normal,
        },
        easing: parse_easing(v["easing"].as_str()?).unwrap_or(Easing::Linear),
    })
}

// --- the render-side mirror ---

/// An animation's state from some moment on.
#[derive(Debug, Clone)]
struct Snapshot {
    target: Target,
    /// Its place in the composite order: transitions, CSS animations (by
    /// their place in `animation-name`), then those of scripts.
    level: (u32, u32),
    state: Playing,
}

/// An animation's states over the document timeline: `(since ms, state)`,
/// `None` while it has no effect (idle, no target).
#[derive(Debug)]
struct Record {
    id: u64,
    history: Vec<(f64, Option<Snapshot>)>,
}

/// Realm host-defined: the animations the render samples, in creation order.
#[derive(Default, Trace, Finalize, JsData)]
pub(crate) struct Registry {
    /// Plain data.
    #[unsafe_ignore_trace]
    records: RefCell<Vec<Record>>,
    /// E139-M1: what animation.js runs at a style change.
    hook: boa_gc::GcRefCell<Option<JsObject>>,
    /// The styles of the last style change, and what they were made of: the
    /// version of the document, its sheets, whether these have animations.
    #[unsafe_ignore_trace]
    watch: RefCell<StyleWatch>,
    #[unsafe_ignore_trace]
    seen: RefCell<Seen>,
    /// What the last style change means for animations and transitions.
    #[unsafe_ignore_trace]
    found: RefCell<(Vec<(Target, Vec<Animation>)>, Vec<Changed>)>,
    /// Counts the changes to `records`.
    #[unsafe_ignore_trace]
    changes: Cell<u64>,
    #[unsafe_ignore_trace]
    rounds: Cell<u32>,
    /// `note_wait`: the page waits, and when it stopped to.
    #[unsafe_ignore_trace]
    shown: Cell<(bool, u64)>,
    /// The clock runs with the time: no render looks back.
    #[unsafe_ignore_trace]
    live: Cell<bool>,
}

#[derive(Default)]
struct Seen {
    version: u64,
    sheets: Option<Rc<Vec<Stylesheet>>>,
    animates: bool,
    /// `watch` has the styles of that version.
    watched: bool,
    /// (Version, clock, changes) of `DomState::sampled`.
    sampled: (u64, u64, u64),
}

impl Registry {
    fn push(&self, id: u64, since: f64, snap: Option<Snapshot>) {
        self.changes.set(self.changes.get() + 1);
        let mut recs = self.records.borrow_mut();
        if snap.is_none() && self.live.get() {
            recs.retain(|r| r.id != id);
            return;
        }
        let i = match recs.binary_search_by_key(&id, |r| r.id) {
            Ok(i) => i,
            Err(_) if snap.is_none() => return,
            Err(i) => {
                recs.insert(
                    i,
                    Record {
                        id,
                        history: Vec::new(),
                    },
                );
                i
            }
        };
        let history = &mut recs[i].history;
        // Several changes at one moment: the last one is the state from then.
        if history.last().is_some_and(|(s, _)| *s >= since) {
            history.pop();
        }
        history.push((since, snap));
        if history.len() > MAX_HISTORY {
            history.remove(0);
        }
        if recs.len() > MAX_RECORDS {
            recs.remove(0);
        }
    }
}

/// The animation effects at `at_seconds` of the render clock (the document
/// timeline in seconds), per target in composite order.
pub(crate) fn overrides(ctx: &Context, at_seconds: f32) -> AnimationOverrides {
    let host = ctx.realm().host_defined();
    match host.get::<Registry>() {
        Some(reg) => overrides_of(&reg.records.borrow(), f64::from(at_seconds) * 1000.0, true),
        None => AnimationOverrides::default(),
    }
}

/// The page's script animations, kept past its script context: a page
/// `run_scripts` loaded renders after the context is gone.
#[derive(Debug, Default)]
pub struct ScriptAnimations {
    records: Vec<Record>,
    /// E139-M1: a script context had the page's CSS animations.
    css: bool,
    shown_ms: u64,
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
    pub fn overrides(&self, at_seconds: f32) -> AnimationOverrides {
        overrides_of(&self.records, f64::from(at_seconds) * 1000.0, self.css)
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
    }
}

fn overrides_of(records: &[Record], t: f64, css: bool) -> AnimationOverrides {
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
    let mut playing: Vec<&Snapshot> = records.iter().filter_map(|r| at(r, t)).collect();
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
/// animations and transitions the styles of now ask for, and bring the
/// animated styles scripts see (`DomState::sampled`) to the clock. Before
/// anything reads a style or a box, and at the end of a frame.
pub(crate) fn flush(ctx: &mut Context) {
    style_change_event(ctx, true);
}

/// `read`: a script reads the styles, which may be where a transition that is
/// not declared yet starts from.
fn style_change_event(ctx: &mut Context, read: bool) {
    let hook = {
        let host = ctx.realm().host_defined();
        let (Some(state), Some(reg)) = (host.get::<DomState>(), host.get::<Registry>()) else {
            return;
        };
        let due = reg.style_changed(state, read);
        let hook = reg.hook.borrow().clone();
        hook.filter(|_| due && reg.watch_styles(state))
    };
    if let Some(hook) = hook {
        if let Err(e) = hook.call(&JsValue::undefined(), &[], ctx) {
            debug_assert!(false, "animation shim failed: {e}");
        }
    }
    let host = ctx.realm().host_defined();
    let (Some(state), Some(reg)) = (host.get::<DomState>(), host.get::<Registry>()) else {
        return;
    };
    let now = state.timers.borrow().now_ms;
    let none = reg.records.borrow().is_empty();
    let overrides = match none {
        true => AnimationOverrides::default(),
        false => overrides_of(&reg.records.borrow(), now as f64, true),
    };
    if overrides.effects.is_empty() {
        state.sampled.take();
        return;
    }
    let key = (
        state.doc.borrow().mutation_version(),
        now,
        reg.changes.get(),
    );
    if state.sampled.borrow().is_none() || reg.seen.borrow().sampled != key {
        reg.seen.borrow_mut().sampled = key;
        state.sample(overrides);
    }
}

/// `flush` at the end of a frame, so many times for one host event: a page
/// drained in virtual time must not style itself thousands of times.
pub(crate) fn frame(ctx: &mut Context) {
    let rounds = |f: &dyn Fn(u32) -> u32| {
        let host = ctx.realm().host_defined();
        host.get::<Registry>()
            .map_or(MAX_ROUNDS, |r| r.rounds.replace(f(r.rounds.get())))
    };
    if rounds(&|n| n + 1) < MAX_ROUNDS {
        style_change_event(ctx, false);
    }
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
        (true, false) => reg.shown.set((false, state.timers.borrow().now_ms)),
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
    /// Look at the styles again. Returns whether an animation or a transition
    /// starts, changes or ends with them; `style_change` has which.
    fn watch_styles(&self, state: &DomState) -> bool {
        let tree = state.styled();
        let doc = state.doc.borrow();
        let sheets = state.sheets();
        let mut seen = self.seen.borrow_mut();
        let again = !seen.sheets.as_ref().is_some_and(|s| Rc::ptr_eq(s, &sheets));
        (seen.version, seen.sheets, seen.watched) = (doc.mutation_version(), Some(sheets), true);
        let mut watch = self.watch.borrow_mut();
        let found = watch.update(&doc, &tree, again);
        let transition = |r: &Record| {
            let last = r.history.last().and_then(|(_, s)| s.as_ref());
            last.is_some_and(|s| s.level.0 == 0 && watch.touched(&s.target))
        };
        let any = !found.0.is_empty()
            || !found.1.is_empty()
            || self.records.borrow().iter().any(transition);
        self.found.replace(found);
        any
    }

    /// Whether the styles may be others than at the last style change, in a
    /// document that has CSS animations or transitions.
    fn style_changed(&self, state: &DomState, read: bool) -> bool {
        let version = state.doc.borrow().mutation_version();
        let mut seen = self.seen.borrow_mut();
        if seen.sheets.is_some() && seen.version == version && (seen.watched || !read) {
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
            || !doc.shadow_hosts().is_empty();
        if !animates {
            (seen.version, seen.sheets, seen.watched) = (version, Some(sheets), read);
            if read {
                self.watch.borrow_mut().update(&doc, &state.styled(), false);
            }
            return false;
        }
        true
    }
}

/// Whether a `style` attribute has an animation or a transition.
fn inline_animates(doc: &Document) -> bool {
    (0..doc.node_count()).map(NodeId::from_index).any(|id| {
        let style = doc.get_attribute(id, "style");
        style.is_some_and(|s| s.contains("transition") || s.contains("animation"))
    })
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
            _ => return None,
        }),
    };
    Rc::ptr_eq(&h.shared, &state.doc).then_some((h.id, pseudo))
}

/// `hook(f)`: what `flush` runs.
fn hook(_t: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    if let Some(reg) = ctx.realm().host_defined().get::<Registry>() {
        *reg.hook.borrow_mut() = args.first().and_then(JsValue::as_object);
    }
    Ok(JsValue::undefined())
}

fn flush_now(_t: &JsValue, _a: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    flush(ctx);
    Ok(JsValue::undefined())
}

fn ms(s: f32) -> JsValue {
    // As written: 0.3s is 300 ms, not that of the f32.
    JsValue::from((f64::from(s) * 1e6).round() / 1e3)
}

fn text(s: &str) -> JsValue {
    JsString::from(s).into()
}

/// `styleChange()`: `[animations, properties]`: `[element, pseudo, [[name,
/// duration, delay, iterations, direction, fill, easing, composite, paused]…]]`
/// where the list of animations is another, and `[element, pseudo, property,
/// from, to, duration, delay, easing, startable]` where a transition may start.
fn style_change(_t: &JsValue, _a: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let (anims, changed) = {
        let host = ctx.realm().host_defined();
        let found = host.get::<Registry>().map(|r| r.found.take());
        found.unwrap_or_default()
    };
    let mut rows = Vec::new();
    for ((id, pseudo), list) in anims {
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
            ];
            items.push(JsArray::from_iter(item, ctx).into());
        }
        let list = JsArray::from_iter(items, ctx).into();
        let row = [wrap_node(id, ctx)?.into(), pseudo_name(&pseudo), list];
        rows.push(JsArray::from_iter(row, ctx).into());
    }
    let anims: JsValue = JsArray::from_iter(rows, ctx).into();
    let mut rows = Vec::new();
    for c in changed {
        let row = [
            wrap_node(c.target.0, ctx)?.into(),
            pseudo_name(&c.target.1),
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
    Ok(JsArray::from_iter([anims, changed], ctx).into())
}

fn composite_name(c: Composite) -> &'static str {
    match c {
        Composite::Replace => "replace",
        Composite::Add => "add",
        Composite::Accumulate => "accumulate",
    }
}

/// `keyframes(name, easing)`: the JSON `[[offset, easing, composite, [[name,
/// value]…]]…]` of the `@keyframes` rule, null without one.
fn keyframes(_t: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let (name, easing) = (str_arg(args, 0, ctx)?, str_arg(args, 1, ctx)?);
    let host = ctx.realm().host_defined();
    let Some(state) = host.get::<DomState>() else {
        return Ok(JsValue::null());
    };
    let sheets = state.sheets();
    let rule = sheets
        .iter()
        .rev()
        .find_map(|s| s.keyframes.iter().rev().find(|k| k.name == name));
    let easing = parse_easing(&easing).unwrap_or(Easing::Linear);
    let json = rule.map(|r| {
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
        let now = state.timers.borrow().now_ms as f64;
        let mut effects = Vec::new();
        for r in reg.records.borrow().iter() {
            let last = r.history.last().and_then(|(_, s)| s.as_ref());
            if let Some(s) = last.filter(|s| s.level.0 == 0 && s.target == target) {
                sample(&s.state, now, &None, &mut effects);
            }
        }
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

/// `commit(id, element, pseudo, state, properties)`: the values the effects on
/// the element up to and with animation `id`, in this state, make of the
/// properties; null when it is not rendered.
fn commit(_t: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let id = args.first().map_or(Ok(0.0), |v| v.to_number(ctx))? as u64;
    let (json, props) = (str_arg(args, 3, ctx)?, str_arg(args, 4, ctx)?);
    let values = {
        let host = ctx.realm().host_defined();
        let (Some(state), Some(reg)) = (host.get::<DomState>(), host.get::<Registry>()) else {
            return Ok(JsValue::null());
        };
        let Some(target) = target_arg(args.get(1..).unwrap_or_default(), state) else {
            return Ok(JsValue::null());
        };
        if reg.watch.borrow().style(&target).is_none() {
            return Ok(JsValue::null());
        }
        let own = snapshot(target.clone(), &json);
        let level = own.as_ref().map(|s| s.level);
        let below = |r: &&Record| {
            let last = r.history.last().and_then(|(_, s)| s.as_ref());
            last.is_some_and(|s| s.target == target && (Some(s.level), r.id) < (level, id))
        };
        let last = |r: &Record| Some((0.0, r.history.last()?.1.clone()));
        let mut records: Vec<Record> = reg
            .records
            .borrow()
            .iter()
            .filter(below)
            .map(|r| Record {
                id: r.id,
                history: last(r).into_iter().collect(),
            })
            .collect();
        records.push(Record {
            id,
            history: vec![(0.0, own)],
        });
        let overrides = overrides_of(&records, state.timers.borrow().now_ms as f64, true);
        let mut tree = state.styled().clone();
        let (doc, vp) = (state.doc.borrow(), state.viewport.get());
        starfish_style::apply_overrides(&doc, &state.sheets(), &mut tree, &overrides, None, vp);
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

/// `listens(type)`: whether anything may hear such an event.
fn listens(_t: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let kind = str_arg(args, 0, ctx)?;
    let host = ctx.realm().host_defined();
    let Some(state) = host.get::<DomState>() else {
        return Ok(false.into());
    };
    let heard = state
        .listeners
        .borrow()
        .iter()
        .any(|(k, l)| k.1 == kind && !l.is_empty())
        || state.handlers.borrow().keys().any(|k| k.1 == kind);
    Ok(heard.into())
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
    let host = ctx.realm().host_defined();
    let ms = host
        .get::<DomState>()
        .map_or(0, |s| s.timers.borrow().now_ms);
    Ok(JsValue::from(ms as f64))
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

/// `timing(timingJSON, localTime, backwards)`: the computed timing.
fn timing(_t: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let json: Value = serde_json::from_str(&str_arg(args, 0, ctx)?).unwrap_or_default();
    let t = timing_from_json(&json).ok_or_else(|| type_err("bad timing"))?;
    let local = match args.get(1) {
        Some(v) if !v.is_null_or_undefined() => Some(v.to_number(ctx)?),
        _ => None,
    };
    let c = compute(&t, local, args.get(2).is_some_and(JsValue::to_boolean));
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

/// `sync(id, element, pseudo, stateJSON)`: record animation `id`'s state from
/// now on (`element` / `stateJSON` null: no effect).
fn sync(_t: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let id = args.first().map_or(Ok(0.0), |v| v.to_number(ctx))? as u64;
    let json = match args.get(3) {
        Some(v) if !v.is_null_or_undefined() => Some(str_arg(args, 3, ctx)?),
        _ => None,
    };
    let host = ctx.realm().host_defined();
    let Some(state) = host.get::<DomState>() else {
        return Ok(JsValue::undefined());
    };
    let target = target_arg(args.get(1..).unwrap_or_default(), state);
    let snap = target
        .zip(json)
        .and_then(|(target, json)| snapshot(target, &json));
    let since = state.timers.borrow().now_ms as f64;
    if let Some(reg) = host.get::<Registry>() {
        reg.push(id, since, snap);
    }
    Ok(JsValue::undefined())
}

/// What the state animation.js gives says.
fn snapshot(target: Target, json: &str) -> Option<Snapshot> {
    let v: Value = serde_json::from_str(json).ok()?;
    let frames = v["frames"].as_array()?.iter().filter_map(|f| {
        let pair = |d: &Value| Some((d[0].as_str()?.to_string(), d[1].as_str()?.to_string()));
        let decls: Vec<_> = f[3].as_array()?.iter().filter_map(pair).collect();
        let easing = parse_easing(f[1].as_str()?).unwrap_or(Easing::Linear);
        Some(Frame::new(
            num(&f[0])?,
            easing,
            f[2].as_str().and_then(composite_of),
            &decls,
        ))
    });
    let n = |k: &str| v[k].as_u64().unwrap_or(0) as u32;
    Some(Snapshot {
        target,
        level: (n("level"), n("order")),
        state: Playing {
            start: num(&v["start"]),
            hold: num(&v["hold"]),
            rate: num(&v["rate"])?,
            timing: timing_from_json(&v["timing"])?,
            composite: v["composite"]
                .as_str()
                .and_then(composite_of)
                .unwrap_or_default(),
            accumulate: v["accumulate"].as_bool().unwrap_or(false),
            frames: frames.collect(),
        },
    })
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
}
