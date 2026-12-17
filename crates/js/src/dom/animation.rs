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

use std::cell::RefCell;

use boa_engine::object::builtins::JsArray;
use boa_engine::object::ObjectInitializer;
use boa_engine::property::Attribute;
use boa_engine::{
    js_string, Context, Finalize, JsData, JsResult, JsString, JsValue, NativeFunction, Source,
    Trace,
};
use serde_json::Value;
use starfish_dom::NodeId;
use starfish_style::{AnimationOverrides, Easing, JumpTerm, OverrideEffect};

use super::{type_err, wrap_node, DomState, NodeHandle};

const SHIM: &str = include_str!("animation.js");
/// State changes kept per animation (the render-clock history).
// shortcut: older changes are dropped, so a render far before them sees the
// oldest kept state; keep more if a page re-times an animation that often.
const MAX_HISTORY: usize = 64;
/// Animations kept; the oldest go first.
// shortcut: a finished animation stays until then; drop finished, unfilled
// ones early if pages that start thousands of animations show up.
const MAX_RECORDS: usize = 1024;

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
        .function(NativeFunction::from_fn_ptr(sync), js_string!("sync"), 3)
        .function(
            NativeFunction::from_fn_ptr(css_anims),
            js_string!("cssAnims"),
            0,
        )
        .build();
    shim.call(&JsValue::undefined(), &[native.into()], ctx)?;
    Ok(())
}

// --- timing (Web Animations §4.5–4.8) ---

#[derive(Debug, Clone, Copy, PartialEq)]
enum Fill {
    None,
    Forwards,
    Backwards,
    Both,
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Dir {
    Normal,
    Reverse,
    Alternate,
    AlternateReverse,
}

/// An effect's timing with `auto` resolved (`fill: auto` → none,
/// `duration: auto` → 0); times in ms.
#[derive(Debug, Clone)]
struct Timing {
    delay: f64,
    end_delay: f64,
    fill: Fill,
    iteration_start: f64,
    iterations: f64,
    duration: f64,
    direction: Dir,
    easing: Easing,
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Phase {
    Before,
    Active,
    After,
    /// No local time.
    Idle,
}

/// What `getComputedTiming` and the render need of an effect at a local time.
#[derive(Debug, PartialEq)]
struct Computed {
    active_duration: f64,
    end_time: f64,
    phase: Phase,
    active_time: Option<f64>,
    /// The transformed (eased, directed) iteration progress.
    progress: Option<f64>,
    iteration: Option<f64>,
}

/// The effect's timing at `local` time; `backwards`: the animation plays
/// backwards (negative playback rate).
fn compute(t: &Timing, local: Option<f64>, backwards: bool) -> Computed {
    let active_duration = if t.duration == 0.0 || t.iterations == 0.0 {
        0.0
    } else {
        t.duration * t.iterations
    };
    let end_time = (t.delay + active_duration + t.end_delay).max(0.0);
    let mut c = Computed {
        active_duration,
        end_time,
        phase: Phase::Idle,
        active_time: None,
        progress: None,
        iteration: None,
    };
    let Some(local) = local else { return c };
    let before_active = t.delay.min(end_time).max(0.0);
    let active_after = (t.delay + active_duration).min(end_time).max(0.0);
    c.phase = if local < before_active || (backwards && local == before_active) {
        Phase::Before
    } else if local > active_after || (!backwards && local == active_after) {
        Phase::After
    } else {
        Phase::Active
    };
    let fills = |f: Fill| t.fill == f || t.fill == Fill::Both;
    c.active_time = match c.phase {
        Phase::Before => fills(Fill::Backwards).then(|| (local - t.delay).max(0.0)),
        Phase::Active => Some(local - t.delay),
        Phase::After => {
            fills(Fill::Forwards).then(|| (local - t.delay).min(active_duration).max(0.0))
        }
        Phase::Idle => None,
    };
    let Some(active) = c.active_time else {
        return c;
    };
    let overall = if t.duration == 0.0 {
        if c.phase == Phase::Before {
            t.iteration_start
        } else {
            t.iteration_start + t.iterations
        }
    } else {
        active / t.duration + t.iteration_start
    };
    let mut simple = if overall.is_infinite() {
        t.iteration_start % 1.0
    } else {
        overall % 1.0
    };
    if simple == 0.0
        && matches!(c.phase, Phase::Active | Phase::After)
        && active == active_duration
        && t.iterations != 0.0
    {
        simple = 1.0;
    }
    let iteration = if c.phase == Phase::After && t.iterations.is_infinite() {
        f64::INFINITY
    } else if simple == 1.0 {
        overall.floor() - 1.0
    } else {
        overall.floor()
    };
    let d = match t.direction {
        Dir::Normal => 0.0,
        Dir::Reverse => 1.0,
        Dir::Alternate => iteration,
        Dir::AlternateReverse => iteration + 1.0,
    };
    let forwards = d.is_infinite() || d % 2.0 == 0.0;
    let directed = if forwards { simple } else { 1.0 - simple };
    let before_flag =
        (c.phase == Phase::Before && forwards) || (c.phase == Phase::After && !forwards);
    c.progress = Some(ease(&t.easing, directed, before_flag));
    c.iteration = Some(iteration);
    c
}

/// `e` at input `x`; `steps()` take the before flag (CSS Easing §2.3).
// shortcut: `cubic-bezier()` holds 0 / 1 outside [0, 1] instead of
// extrapolating (as `Easing::eval` does); extrapolate if a test needs it.
fn ease(e: &Easing, x: f64, before: bool) -> f64 {
    let (n, term) = match e {
        Easing::Linear => return x, // exact (f64)
        Easing::Steps(n, term) => (n, term),
        _ => return f64::from(e.eval(x as f32)),
    };
    let n = f64::from((*n).max(1));
    let mut step = (x * n).floor();
    if matches!(term, JumpTerm::Start | JumpTerm::Both) {
        step += 1.0;
    }
    if before && (x * n) % 1.0 == 0.0 {
        step -= 1.0;
    }
    if x >= 0.0 && step < 0.0 {
        step = 0.0;
    }
    let jumps = match term {
        JumpTerm::Start | JumpTerm::End => n,
        JumpTerm::Both => n + 1.0,
        JumpTerm::None => (n - 1.0).max(1.0),
    };
    if x <= 1.0 && step > jumps {
        step = jumps;
    }
    step / jumps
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
            "forwards" => Fill::Forwards,
            "backwards" => Fill::Backwards,
            "both" => Fill::Both,
            _ => Fill::None,
        },
        iteration_start: n("iterationStart")?,
        iterations: n("iterations")?,
        duration: n("duration")?,
        direction: match v["direction"].as_str()? {
            "reverse" => Dir::Reverse,
            "alternate" => Dir::Alternate,
            "alternate-reverse" => Dir::AlternateReverse,
            _ => Dir::Normal,
        },
        easing: parse_easing(v["easing"].as_str()?).unwrap_or(Easing::Linear),
    })
}

// --- the render-side mirror ---

/// One keyframe: computed offset, easing to the next one, `(property,
/// value)` in CSS names.
#[derive(Debug, Clone)]
struct Frame {
    offset: f64,
    easing: Easing,
    decls: Vec<(String, String)>,
}

/// An animation's state from some moment on.
#[derive(Debug, Clone)]
struct Snapshot {
    target: NodeId,
    /// Start time on the document timeline (null with no active timeline).
    start: Option<f64>,
    hold: Option<f64>,
    rate: f64,
    timing: Timing,
    frames: Vec<Frame>,
}

/// An animation's states over the document timeline: `(since ms, state)`,
/// `None` while it has no effect (idle, no target).
#[derive(Debug)]
struct Record {
    id: u64,
    history: Vec<(f64, Option<Snapshot>)>,
}

/// Realm host-defined: the animations the render samples, in composite
/// (creation) order. Plain data.
#[derive(Default, Trace, Finalize, JsData)]
pub(crate) struct Registry {
    #[unsafe_ignore_trace]
    records: RefCell<Vec<Record>>,
}

impl Registry {
    fn push(&self, id: u64, since: f64, snap: Option<Snapshot>) {
        let mut recs = self.records.borrow_mut();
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
        Some(reg) => overrides_of(&reg.records.borrow(), at_seconds),
        None => AnimationOverrides::default(),
    }
}

/// The page's script animations, kept past its script context: a page
/// `run_scripts` loaded renders after the context is gone.
#[derive(Debug, Default)]
pub struct ScriptAnimations(Vec<Record>);

impl ScriptAnimations {
    /// The effects at `at_seconds` of the render clock (see [`overrides`]).
    pub fn overrides(&self, at_seconds: f32) -> AnimationOverrides {
        overrides_of(&self.0, at_seconds)
    }
}

/// Move the animations out of the context (before it is dropped).
pub(crate) fn take(ctx: &Context) -> ScriptAnimations {
    let host = ctx.realm().host_defined();
    ScriptAnimations(
        host.get::<Registry>()
            .map_or_else(Vec::new, |r| r.records.take()),
    )
}

fn overrides_of(records: &[Record], at_seconds: f32) -> AnimationOverrides {
    let mut out = AnimationOverrides::default();
    let t = f64::from(at_seconds) * 1000.0;
    for rec in records {
        let state = rec.history.iter().rev().find(|(since, _)| *since <= t);
        if let Some((_, Some(s))) = state {
            sample(s, t, out.effects.entry(s.target).or_default());
        }
    }
    out.effects.retain(|_, e| !e.is_empty());
    out
}

/// `s`'s effect at timeline time `t`: one two-keyframe effect per property
/// (its surrounding keyframes at 0 / 1, progress eased by the start
/// keyframe's easing — exact for per-keyframe easing). An effect waiting in
/// its delay leaves an empty one, so the page stays non-static.
// shortcut: no implicit 0% / 100% keyframes from the underlying value (a
// property with one keyframe holds it), as `@keyframes` sampling; `composite`
// add / accumulate act as replace. Add both with additive interpolation.
fn sample(s: &Snapshot, t: f64, effects: &mut Vec<OverrideEffect>) {
    let current = s.hold.or_else(|| s.start.map(|st| (t - st) * s.rate));
    let c = compute(&s.timing, current, s.rate < 0.0);
    let Some(p) = c.progress else {
        let running = s.hold.is_none() && s.start.is_some() && s.rate != 0.0;
        let pending = match c.phase {
            Phase::Before => s.rate > 0.0,
            Phase::After => s.rate < 0.0,
            _ => false,
        };
        if running && pending {
            effects.push(OverrideEffect {
                keyframes: Vec::new(),
                progress: 0.0,
            });
        }
        return;
    };
    let mut props: Vec<&str> = Vec::new();
    for f in &s.frames {
        for (name, _) in &f.decls {
            if !props.contains(&name.as_str()) {
                props.push(name);
            }
        }
    }
    for prop in props {
        let frames: Vec<(&Frame, &str)> = s
            .frames
            .iter()
            .filter_map(|f| {
                let v = f.decls.iter().rev().find(|(n, _)| n == prop)?;
                Some((f, v.1.as_str()))
            })
            .collect();
        // The interval: the last keyframe at or before `p` (and before 1),
        // else the last one at 0, else the first; and the next one.
        let start = frames
            .iter()
            .rposition(|(f, _)| f.offset <= p && f.offset < 1.0)
            .or_else(|| frames.iter().rposition(|(f, _)| f.offset == 0.0))
            .unwrap_or(0);
        let decl = |v: &str| vec![(prop.to_string(), v.to_string())];
        let (a, va) = frames[start];
        let effect = match frames.get(start + 1) {
            Some(&(b, vb)) if b.offset > a.offset => {
                let local = (p - a.offset) / (b.offset - a.offset);
                OverrideEffect {
                    keyframes: vec![(0.0, decl(va)), (1.0, decl(vb))],
                    progress: ease(&a.easing, local, false) as f32,
                }
            }
            _ => OverrideEffect {
                keyframes: vec![(0.0, decl(va))],
                progress: 0.0,
            },
        };
        effects.push(effect);
    }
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

/// `sync(id, target, stateJSON)`: record animation `id`'s state from now on
/// (`target` / `stateJSON` null: no effect).
fn sync(_t: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let id = args.first().map_or(Ok(0.0), |v| v.to_number(ctx))? as u64;
    let json = match args.get(2) {
        Some(v) if !v.is_null_or_undefined() => Some(str_arg(args, 2, ctx)?),
        _ => None,
    };
    let host = ctx.realm().host_defined();
    let Some(state) = host.get::<DomState>() else {
        return Ok(JsValue::undefined());
    };
    // Only elements of this document render.
    let target = args
        .get(1)
        .and_then(JsValue::as_object)
        .and_then(|o| o.downcast_ref::<NodeHandle>().map(|h| h.clone()))
        .filter(|h| std::rc::Rc::ptr_eq(&h.shared, &state.doc))
        .map(|h| h.id);
    let snap = target.zip(json).and_then(|(target, json)| {
        let v: Value = serde_json::from_str(&json).ok()?;
        let frames = v["frames"]
            .as_array()?
            .iter()
            .filter_map(|f| {
                let decls = f[2].as_array()?;
                Some(Frame {
                    offset: num(&f[0])?,
                    easing: parse_easing(f[1].as_str()?).unwrap_or(Easing::Linear),
                    decls: decls
                        .iter()
                        .filter_map(|d| Some((d[0].as_str()?.into(), d[1].as_str()?.into())))
                        .collect(),
                })
            })
            .collect();
        Some(Snapshot {
            target,
            start: num(&v["start"]),
            hold: num(&v["hold"]),
            rate: num(&v["rate"])?,
            timing: timing_from_json(&v["timing"])?,
            frames,
        })
    });
    let since = state.timers.borrow().now_ms as f64;
    if let Some(reg) = host.get::<Registry>() {
        reg.push(id, since, snap);
    }
    Ok(JsValue::undefined())
}

/// `cssAnims()`: `[element, name, duration, delay, iterations, direction,
/// fill, easing]` for each CSS animation whose `@keyframes` exists, in
/// node order (the styled tree `getComputedStyle` caches).
// shortcut: node (creation) order, not tree order; no CSS transitions (the
// style crate only knows those at render) — list them when a page needs them.
fn css_anims(_t: &JsValue, _a: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let mut found = Vec::new();
    {
        let host = ctx.realm().host_defined();
        if let Some(state) = host.get::<DomState>() {
            let doc = state.doc.borrow();
            let version = doc.mutation_version();
            let mut cache = state.styled_cache.borrow_mut();
            if !matches!(&*cache, Some((v, _)) if *v == version) {
                *cache = Some((
                    version,
                    starfish_style::style_tree_vp(&doc, &state.sheets(), state.viewport.get()),
                ));
            }
            let (_, tree) = cache.as_ref().expect("filled above");
            let sheets = state.sheets();
            let names: Vec<&str> = sheets
                .iter()
                .flat_map(|s| s.keyframes.iter().map(|k| k.name.as_str()))
                .collect();
            for id in (0..doc.node_count()).map(NodeId::from_index) {
                for a in tree.get(id).map_or(&[][..], |s| &s.animation[..]) {
                    if names.contains(&a.name.as_str()) {
                        found.push((id, a.clone()));
                    }
                }
            }
        }
    }
    let mut rows = Vec::new();
    for (id, a) in found {
        let direction = match a.direction {
            starfish_style::AnimDirection::Normal => "normal",
            starfish_style::AnimDirection::Reverse => "reverse",
            starfish_style::AnimDirection::Alternate => "alternate",
            starfish_style::AnimDirection::AlternateReverse => "alternate-reverse",
        };
        let fill = match a.fill_mode {
            starfish_style::AnimFillMode::None => "none",
            starfish_style::AnimFillMode::Forwards => "forwards",
            starfish_style::AnimFillMode::Backwards => "backwards",
            starfish_style::AnimFillMode::Both => "both",
        };
        let row: [JsValue; 8] = [
            wrap_node(id, ctx)?.into(),
            JsString::from(a.name.as_str()).into(),
            JsValue::from(f64::from(a.duration_s) * 1000.0),
            JsValue::from(f64::from(a.delay_s) * 1000.0),
            JsValue::from(f64::from(a.iteration_count)),
            JsString::from(direction).into(),
            JsString::from(fill).into(),
            JsString::from(serialize_easing(&a.timing).as_str()).into(),
        ];
        rows.push(JsArray::from_iter(row, ctx).into());
    }
    Ok(JsArray::from_iter(rows, ctx).into())
}

#[cfg(test)]
mod e100_tests {
    use super::*;

    fn timing(duration: f64) -> Timing {
        Timing {
            delay: 0.0,
            end_delay: 0.0,
            fill: Fill::None,
            iteration_start: 0.0,
            iterations: 1.0,
            duration,
            direction: Dir::Normal,
            easing: Easing::Linear,
        }
    }

    #[test]
    fn computed_timing_phases_and_progress() {
        let mut t = timing(1000.0);
        t.delay = 500.0;
        t.end_delay = 200.0;
        t.iterations = 2.0;
        let c = compute(&t, Some(250.0), false);
        assert_eq!((c.active_duration, c.end_time), (2000.0, 2700.0));
        assert_eq!((c.phase, c.progress), (Phase::Before, None));
        let c = compute(&t, Some(1750.0), false);
        assert_eq!(c.phase, Phase::Active);
        assert_eq!((c.progress, c.iteration), (Some(0.25), Some(1.0)));
        // The end of the active interval: progress 1 of the last iteration
        // with `fill: forwards`, nothing without it.
        assert_eq!(compute(&t, Some(2500.0), false).progress, None);
        t.fill = Fill::Forwards;
        let c = compute(&t, Some(2600.0), false);
        assert_eq!(
            (c.phase, c.progress, c.iteration),
            (Phase::After, Some(1.0), Some(1.0))
        );
        // No local time: idle, but the durations are known.
        let c = compute(&t, None, false);
        assert_eq!((c.phase, c.end_time), (Phase::Idle, 2700.0));
    }

    #[test]
    fn computed_timing_direction_start_and_infinity() {
        let mut t = timing(100.0);
        t.direction = Dir::Alternate;
        t.iterations = f64::INFINITY;
        let c = compute(&t, Some(130.0), false);
        assert_eq!(c.iteration, Some(1.0));
        assert!((c.progress.unwrap() - 0.7).abs() < 1e-9);
        assert_eq!(c.active_duration, f64::INFINITY);
        // iterationStart shifts the iteration; zero duration jumps to the end.
        let mut t = timing(0.0);
        t.iteration_start = 0.5;
        t.fill = Fill::Both;
        assert_eq!(compute(&t, Some(0.0), false).progress, Some(0.5));
        t.iterations = 2.0;
        let c = compute(&t, Some(1.0), false);
        assert_eq!((c.progress, c.iteration), (Some(0.5), Some(2.0)));
    }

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
        // The before flag holds a start step at the boundary.
        let s = Easing::Steps(2, JumpTerm::Start);
        assert_eq!((ease(&s, 0.0, false), ease(&s, 0.0, true)), (0.5, 0.0));
    }

    #[test]
    fn sample_uses_segment_easing() {
        let frame = |offset, easing, v: &str| Frame {
            offset,
            easing,
            decls: vec![("opacity".into(), v.into())],
        };
        let snap = Snapshot {
            target: NodeId::from_index(1),
            start: Some(0.0),
            hold: None,
            rate: 1.0,
            timing: timing(1000.0),
            frames: vec![
                frame(0.0, Easing::Linear, "0"),
                frame(0.5, Easing::Steps(1, JumpTerm::End), "0.5"),
                frame(1.0, Easing::Linear, "1"),
            ],
        };
        let mut out = Vec::new();
        sample(&snap, 250.0, &mut out);
        assert_eq!(out[0].progress, 0.5);
        assert_eq!(out[0].keyframes[1].1[0].1, "0.5");
        out.clear();
        sample(&snap, 900.0, &mut out); // `steps(1)` holds the 0.5 keyframe
        assert_eq!(
            (out[0].progress, out[0].keyframes[0].1[0].1.as_str()),
            (0.0, "0.5")
        );
        out.clear();
        sample(&snap, 1500.0, &mut out); // after, no fill: nothing (and done)
        assert!(out.is_empty());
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
}
