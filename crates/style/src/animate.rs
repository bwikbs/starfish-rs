//! E139: animation effects on styles. The timing of an effect (Web Animations
//! 1 §4), its keyframes at a moment (§5.3), the values of any property mixed
//! and added, and what a style change means for the CSS animations and
//! transitions of an element ([`StyleWatch`]). CSS animations of a page
//! without scripts, those scripts control and SMIL all end here.

use std::collections::hash_map::Entry;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use starfish_css::{KeyframesRule, PseudoElement, Rgba, Stylesheet};
use starfish_dom::{Document, NodeId};

use crate::computed::*;
use crate::properties::{self, EmContext};
use crate::SpaceFn; // E148-M1
use crate::{interpolate, serialize, shorthands, Restyled, StyledTree, Viewport};

// --- timing (Web Animations §4.5–4.8) ---

/// An effect's timing with `auto` resolved (`fill: auto` → none,
/// `duration: auto` → 0); times in ms.
#[derive(Debug, Clone)]
pub struct Timing {
    pub delay: f64,
    pub end_delay: f64,
    pub fill: AnimFillMode,
    pub iteration_start: f64,
    pub iterations: f64,
    pub duration: f64,
    pub direction: AnimDirection,
    pub easing: Easing,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Phase {
    Before,
    Active,
    After,
    /// No local time.
    Idle,
}

/// What `getComputedTiming` and the render need of an effect at a local time.
#[derive(Debug, PartialEq)]
pub struct Computed {
    pub active_duration: f64,
    pub end_time: f64,
    pub phase: Phase,
    pub active_time: Option<f64>,
    /// The transformed (eased, directed) iteration progress.
    pub progress: Option<f64>,
    pub iteration: Option<f64>,
}

/// The effect's timing at `local` time; `backwards`: the animation plays
/// backwards (negative playback rate).
pub fn compute(t: &Timing, local: Option<f64>, backwards: bool) -> Computed {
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
    let fills = |f: AnimFillMode| t.fill == f || t.fill == AnimFillMode::Both;
    c.active_time = match c.phase {
        Phase::Before => fills(AnimFillMode::Backwards).then(|| (local - t.delay).max(0.0)),
        Phase::Active => Some(local - t.delay),
        Phase::After => {
            fills(AnimFillMode::Forwards).then(|| (local - t.delay).min(active_duration).max(0.0))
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
        AnimDirection::Normal => 0.0,
        AnimDirection::Reverse => 1.0,
        AnimDirection::Alternate => iteration,
        AnimDirection::AlternateReverse => iteration + 1.0,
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
pub fn ease(e: &Easing, x: f64, before: bool) -> f64 {
    let (n, term) = match e {
        Easing::Linear => return x, // exact (f64)
        Easing::CubicBezier(x1, y1, x2, y2) if x1 == y1 && x2 == y2 => return x,
        Easing::Steps(n, term) => (n, term),
        // E139-M3: outside [0, 1] it goes on along its tangent (§2.2).
        Easing::CubicBezier(x1, y1, x2, y2) if !(0.0..=1.0).contains(&x) => {
            let [x1, y1, x2, y2] = [*x1, *y1, *x2, *y2].map(f64::from);
            let slope = |x: f64, y: f64, x_far: f64, y_far: f64| {
                if x > 0.0 {
                    y / x
                } else if y == 0.0 && x_far > 0.0 {
                    y_far / x_far
                } else {
                    0.0
                }
            };
            return if x < 0.0 {
                slope(x1, y1, x2, y2) * x
            } else {
                1.0 + slope(1.0 - x2, 1.0 - y2, 1.0 - x1, 1.0 - y1) * (x - 1.0)
            };
        }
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

// --- keyframes (§5.3) ---

/// How a keyframe's value goes onto the value under it.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub enum Composite {
    #[default]
    Replace,
    Add,
    Accumulate,
}

/// One keyframe: computed offset, easing to the next one, `(longhand, value)`.
#[derive(Debug, Clone)]
pub struct Frame {
    pub offset: f64,
    pub easing: Easing,
    /// `None`: that of the effect.
    pub composite: Option<Composite>,
    pub decls: Vec<(String, String)>,
}

impl Frame {
    /// `decls` with the shorthands taken apart (one with a `var()` stays).
    pub fn new(
        offset: f64,
        easing: Easing,
        composite: Option<Composite>,
        decls: &[(String, String)],
    ) -> Frame {
        let mut out: Vec<(String, String)> = Vec::new();
        for (name, value) in decls {
            let split = match value.contains("var(") {
                true => None,
                false if name == "background-position" => None,
                false => shorthands::expand(name, value).filter(|p| !p.is_empty()),
            };
            match split {
                Some(p) => out.extend(p.into_iter().map(|(n, v)| (n.to_string(), v))),
                None => out.push((name.clone(), value.clone())),
            }
        }
        Frame {
            offset,
            easing,
            composite,
            decls: out,
        }
    }
}

/// An animation from some moment on.
#[derive(Debug, Clone)]
pub struct Playing {
    /// Start time on the timeline (null with no active timeline).
    pub start: Option<f64>,
    pub hold: Option<f64>,
    pub rate: f64,
    pub timing: Timing,
    pub composite: Composite,
    /// `iterationComposite: accumulate`.
    pub accumulate: bool,
    pub frames: Rc<Vec<Frame>>,
}

/// One end of a property's keyframe interval; `None`: the underlying value.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct End {
    pub value: Option<String>,
    pub composite: Composite,
}

/// The effect of an animation on one property at the sampled moment. With no
/// `property` it waits for its start.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct OverrideEffect {
    pub pseudo: Option<PseudoElement>,
    pub property: String,
    /// Of a CSS transition: `!important` does not win over it.
    pub transition: bool,
    pub from: End,
    pub to: End,
    /// How far from one to the other (eased; may be outside 0..=1).
    pub progress: f32,
    /// `iterationComposite: accumulate`: the last value, so many times.
    pub repeat: Option<(String, f32)>,
}

/// `s` at timeline time `t`: one effect for each property. An animation
/// waiting in its delay leaves an empty one, so the page stays non-static.
pub fn sample(
    s: &Playing,
    t: f64,
    pseudo: &Option<PseudoElement>,
    effects: &mut Vec<OverrideEffect>,
) {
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
                pseudo: pseudo.clone(),
                ..Default::default()
            });
        }
        return;
    };
    // E139-M11: each property with its keyframes, found in one pass.
    let mut props: Vec<(&str, Vec<(f64, &Easing, End)>)> = Vec::new();
    let mut place: HashMap<&str, usize> = HashMap::new();
    for f in s.frames.iter() {
        for (name, v) in &f.decls {
            let i = *place.entry(name).or_insert_with(|| {
                props.push((name, Vec::new()));
                props.len() - 1
            });
            let end = End {
                value: Some(v.clone()),
                composite: f.composite.unwrap_or(s.composite),
            };
            let own = &mut props[i].1;
            // The last one in a keyframe counts.
            if own.last().is_some_and(|k| std::ptr::eq(k.1, &f.easing)) {
                own.pop();
            }
            own.push((f.offset, &f.easing, end));
        }
    }
    for (prop, mut frames) in props {
        // E116-M3: a missing 0% / 100% keyframe is the underlying value.
        let implicit = |at: f64| {
            let own = s.frames.iter().find(|f| f.offset == at);
            (
                at,
                own.map_or(&Easing::Linear, |f| &f.easing),
                End::default(),
            )
        };
        if frames[0].0 != 0.0 {
            frames.insert(0, implicit(0.0));
        }
        if frames[frames.len() - 1].0 != 1.0 {
            frames.push(implicit(1.0));
        }
        let several = |at: f64| frames.iter().filter(|f| f.0 == at).count() > 1;
        let last = frames.len() - 1;
        let (a, b) = if p < 0.0 && several(0.0) {
            (0, 0)
        } else if p >= 1.0 && several(1.0) {
            (last, last)
        } else {
            // The last keyframe at or before `p` (and before 1), and the next.
            let a = frames
                .iter()
                .rposition(|f| f.0 <= p && f.0 < 1.0)
                .unwrap_or(0);
            let zero = frames.iter().rposition(|f| f.0 == 0.0).unwrap_or(0);
            let a = if p < 0.0 { zero } else { a };
            (a, (a + 1).min(last))
        };
        let span = frames[b].0 - frames[a].0;
        let local = if span > 0.0 {
            (p - frames[a].0) / span
        } else {
            0.0
        };
        let repeat = c
            .iteration
            .filter(|i| s.accumulate && *i > 0.0 && i.is_finite());
        effects.push(OverrideEffect {
            pseudo: pseudo.clone(),
            property: prop.to_string(),
            transition: false,
            from: frames[a].2.clone(),
            to: frames[b].2.clone(),
            progress: ease(frames[a].1, local, false) as f32,
            repeat: repeat
                .zip(frames[last].2.value.clone())
                .map(|(i, v)| (v, i as f32)),
        });
    }
}

/// The keyframes of a `@keyframes` rule for an animation with this
/// `animation-timing-function` (CSS Animations 2 §3): in order, a property
/// only in the last one of those at an offset, and one at each end.
pub fn css_frames(kf: &KeyframesRule, timing: &Easing) -> Vec<Frame> {
    let mut frames: Vec<Frame> = Vec::new();
    for k in &kf.keyframes {
        // As written: 33.3% is no f32.
        let offset = (f64::from(k.offset) * 1e6).round() / 1e6;
        let (mut easing, mut composite) = (timing.clone(), None);
        let mut decls: Vec<(String, String)> = Vec::new();
        for d in k.declarations.iter().filter(|d| !d.important) {
            match d.name.as_str() {
                "animation-timing-function" => {
                    easing = crate::parse_easing(&d.value.raw).unwrap_or(easing);
                }
                "animation-composition" => composite = composite_of(&d.value.raw),
                n if not_animatable(n) => {}
                n => decls.push((n.to_string(), d.value.raw.clone())),
            }
        }
        let f = Frame::new(offset, easing, composite, &decls);
        let own: HashSet<&str> = f.decls.iter().map(|d| d.0.as_str()).collect();
        for o in frames.iter_mut().filter(|o| o.offset == offset) {
            o.decls.retain(|(n, _)| !own.contains(n.as_str()));
        }
        let same =
            |o: &&mut Frame| (o.offset, &o.easing, o.composite) == (offset, &f.easing, composite);
        match frames.iter_mut().find(same) {
            Some(o) => o.decls.extend(f.decls),
            None => frames.push(f),
        }
    }
    for at in [0.0, 1.0] {
        if !frames.iter().any(|f| f.offset == at) {
            frames.push(Frame {
                offset: at,
                easing: timing.clone(),
                composite: None,
                decls: Vec::new(),
            });
        }
    }
    frames.sort_by(|a, b| a.offset.total_cmp(&b.offset));
    frames
}

pub fn composite_of(v: &str) -> Option<Composite> {
    Some(match v.trim().to_ascii_lowercase().as_str() {
        "replace" => Composite::Replace,
        "add" => Composite::Add,
        "accumulate" => Composite::Accumulate,
        _ => return None,
    })
}

/// A CSS animation as it plays on a page without scripts: from time 0.
pub(crate) fn playing(anim: &Animation, kf: &KeyframesRule) -> Playing {
    let ms = |s: f32| f64::from(s) * 1000.0;
    Playing {
        start: Some(0.0),
        hold: anim.paused.then_some(0.0),
        rate: 1.0,
        timing: Timing {
            delay: ms(anim.delay_s),
            end_delay: 0.0,
            fill: anim.fill_mode,
            iteration_start: 0.0,
            iterations: f64::from(anim.iteration_count),
            duration: ms(anim.duration_s),
            direction: anim.direction,
            easing: Easing::Linear,
        },
        composite: anim.composite,
        accumulate: false,
        frames: Rc::new(css_frames(kf, &anim.timing)),
    }
}

// --- values ---

/// CSS Animations 1 §3, CSS Transitions 2 §2 and Web Animations 1 §5.4.
pub fn not_animatable(name: &str) -> bool {
    name.starts_with("animation")
        || name.starts_with("transition")
        || matches!(
            name,
            "contain"
                | "direction"
                | "text-combine-upright"
                | "text-orientation"
                | "unicode-bidi"
                | "will-change"
                | "interpolate-size" // E200-M1
                | "writing-mode"
                | "container-name"
                | "container-type"
                | "container"
        )
}

/// The longhands of a property, or itself.
fn parts<'a>(name: &'a &'a str) -> &'a [&'a str] {
    // This one has a value of its own.
    let short = shorthands::longhands(name).filter(|_| *name != "background-position");
    short.unwrap_or(std::slice::from_ref(name))
}

/// Properties whose numbers do not turn into each other.
fn discrete(name: &str) -> bool {
    name.starts_with("--") // (One with a type is not looked up here: `apply_typed`.)
        || name.starts_with("counter-")
        || name.starts_with("grid-auto")
        || name == "aspect-ratio" // has a way of its own
        || name.starts_with("grid-row")
        || name.starts_with("grid-column")
        || matches!(
            name,
            "content" | "quotes" | "font-feature-settings" | "font-family" | "grid-template-areas"
                | "background-image" | "mask-image" | "border-image-source" | "list-style-image"
                | "cursor" | "image-orientation" | "list-style-type"
        )
}

/// `value` of `prop` set on `style`, whose parent has the style `parent`.
fn set(
    style: &mut ComputedStyle,
    parent: &ComputedStyle,
    prop: &str,
    value: &str,
    ctx: EmContext<'_>,
) {
    let sheet = starfish_css::parse_stylesheet(&format!("*{{{prop}:{value}"));
    for decl in sheet.rules.iter().flat_map(|r| &r.declarations) {
        let kw = properties::css_wide_keyword(decl)
            .or_else(|| properties::var_wide_keyword(decl, &style.custom_props));
        let base = match kw {
            // E139-M11: no other hold on the map, or each of these copies it.
            None if decl.name.starts_with("--") => {
                let own = &decl.value.components;
                let v = match properties::has_var(own) {
                    true => properties::substitute_vars(own, &style.custom_props, &mut vec![decl.name.clone()]),
                    false => Some(own.clone()),
                };
                // E228-M4
                let v = match style.custom_props.syntax(&decl.name) {
                    Some(syntax) => v.map(|v| serialize::components(&v)).and_then(|v| syntax.compute(&v, style, ctx.of_font(style, None))),
                    None => {
                        Rc::make_mut(&mut style.custom_props).animate(&decl.name, v.as_deref());
                        continue;
                    }
                };
                let inherited = || parent.custom_props.get(&decl.name).filter(|_| style.custom_props.inherits(&decl.name));
                let v = v.map(|v| starfish_css::parse_custom_value(&v)).or_else(|| inherited().map(|v| v.to_vec()));
                Rc::make_mut(&mut style.custom_props).animate(&decl.name, v.as_deref());
                continue;
            }
            None => {
                let ctx = EmContext {
                    parent_font_size: parent.font_size,
                    ..ctx
                };
                // A value the engine does not know is as if it were not
                // declared, `larger` is so than the parent.
                properties::copy_property(style, &parent.inherit_from(), &decl.name);
                let custom = style.custom_props.clone();
                properties::apply_declaration(style, decl, ctx, &custom);
                let w = parent.font_weight.0;
                match (
                    decl.name.as_str(),
                    decl.value.raw.to_ascii_lowercase().as_str(),
                ) {
                    ("font-weight", "bolder") => {
                        style.font_weight.0 = if w < 350 {
                            400
                        } else if w < 550 {
                            700
                        } else {
                            w.max(900)
                        };
                    }
                    ("font-weight", "lighter") => {
                        style.font_weight.0 = if w < 550 {
                            w.min(100)
                        } else if w < 750 {
                            400
                        } else {
                            700
                        };
                    }
                    // Not clamped before it is added to another.
                    ("opacity", v) => {
                        let percent = v
                            .strip_suffix('%')
                            .and_then(|v| v.parse::<f32>().ok())
                            .map(|v| v / 100.0);
                        style.opacity = percent.or(v.parse().ok()).unwrap_or(style.opacity);
                    }
                    _ => {}
                }
                continue;
            }
            Some("inherit") => parent.clone(),
            Some("initial") => ComputedStyle::initial(),
            Some("unset") => parent.inherit_from(),
            // shortcut: the element's own value; that of the origin under the
            // author's needs a cascade, when a page animates to `revert`.
            Some(_) => continue,
        };
        copy(style, &base, &decl.name, ctx);
    }
}

/// The computed value of `prop`, where that of `getComputedStyle` is another.
pub fn computed_text(s: &ComputedStyle, prop: &str) -> Option<String> {
    let length = |l: &LengthPct| match (l, l.parts()) {
        (LengthPct::Px(v), _) => serialize::num(*v) + "px",
        (LengthPct::Percent(v), _) => serialize::num(*v) + "%",
        (_, (px, percent)) => format!(
            "calc({}% + {}px)",
            serialize::num(percent),
            serialize::num(px)
        ),
    };
    let deg = |v: f32| serialize::num(v.to_degrees()) + "deg";
    Some(match (prop, &s.line_height) {
        ("min-width", _) if s.min_width == Length::Auto => "auto".into(),
        ("min-height", _) if s.min_height == Length::Auto => "auto".into(),
        ("line-height", LineHeight::Number(n)) => serialize::num(*n),
        ("transform", _) if !s.transform.is_empty() => {
            let one = |f: &TransformFn| match f {
                TransformFn::Translate(x, y) => format!("translate({}, {})", length(x), length(y)),
                TransformFn::Scale(x, y) => {
                    format!("scale({}, {})", serialize::num(*x), serialize::num(*y))
                }
                TransformFn::Rotate(a) => format!("rotate({})", deg(*a)),
                TransformFn::Skew(x, y) => format!("skew({}, {})", deg(*x), deg(*y)),
                TransformFn::Matrix(m) => format!("matrix({})", m.map(serialize::num).join(", ")),
                // E148-M1
                TransformFn::Space(f) => match f {
                    SpaceFn::Translate(x, y, z) => {
                        let z = serialize::num(*z);
                        format!("translate3d({}, {}, {z}px)", length(x), length(y))
                    }
                    SpaceFn::Scale(x, y, z) => {
                        format!("scale3d({})", [*x, *y, *z].map(serialize::num).join(", "))
                    }
                    SpaceFn::Rotate(v, a) => {
                        let v = v.map(serialize::num).join(", ");
                        format!("rotate3d({v}, {})", deg(*a))
                    }
                    SpaceFn::Perspective(d) if d.is_infinite() => "perspective(none)".into(),
                    SpaceFn::Perspective(d) => format!("perspective({}px)", serialize::num(*d)),
                    SpaceFn::Matrix(m) => {
                        format!("matrix3d({})", m.map(serialize::num).join(", "))
                    }
                },
            };
            s.transform.iter().map(one).collect::<Vec<_>>().join(" ")
        }
        _ => return serialize::value(s, None, prop),
    })
}

/// `prop` of `style` is what it is in `src`.
fn copy(style: &mut ComputedStyle, src: &ComputedStyle, prop: &str, ctx: EmContext<'_>) {
    if !properties::copy_property(style, src, prop) {
        if let Some(v) = computed_text(src, prop) {
            let parent = ComputedStyle::initial();
            set(style, &parent, prop, &v, ctx);
        }
    }
}

/// Put `e` on `style`, over what the effects under it made of it.
fn apply(
    style: &mut ComputedStyle,
    parent: &ComputedStyle,
    e: &OverrideEffect,
    ctx: EmContext<'_>,
) {
    // E139-M11: without a copy of the style, which has all the others.
    if e.property.starts_with("--") {
        if let Some(syntax) = style.custom_props.syntax(&e.property).cloned() {
            return apply_typed(style, parent, e, &syntax, ctx);
        }
        let end = if e.progress < 0.5 { &e.from } else { &e.to };
        if let Some(v) = &end.value {
            set(style, parent, &e.property, v, ctx);
        }
        return;
    }
    let physical = serialize::physical(style, &e.property);
    let own = physical.as_deref().unwrap_or(&e.property);
    let end = |end: &End| {
        let mut s = style.clone();
        let Some(v) = &end.value else { return s };
        set(&mut s, parent, own, v, ctx);
        for prop in parts(&own) {
            if let Some((last, n)) = &e.repeat {
                let mut l = style.clone();
                set(&mut l, parent, prop, last, ctx);
                for _ in 0..(*n as usize).min(1000) {
                    add(&mut s, &l, prop, Composite::Accumulate, ctx);
                }
            }
            if end.composite != Composite::Replace {
                add(&mut s, style, prop, end.composite, ctx);
            }
        }
        s
    };
    let (a, b) = (end(&e.from), end(&e.to));
    for prop in parts(&own) {
        mix(style, prop, &a, &b, e.progress, ctx);
    }
}

/// E228-M4: `apply` for a custom property with a type.
fn apply_typed(style: &mut ComputedStyle, parent: &ComputedStyle, e: &OverrideEffect, syntax: &crate::registered::Syntax, ctx: EmContext<'_>) {
    let text = |s: &ComputedStyle| computed_text(s, &e.property).unwrap_or_default();
    let under = text(style);
    let end = |end: &End| {
        let Some(v) = &end.value else { return under.clone() };
        let value = |v: &str| {
            let mut s = style.clone();
            set(&mut s, parent, &e.property, v, ctx);
            text(&s)
        };
        let add = |a: &str, b: String, sum| syntax.add(a, &b, sum, style, ctx).unwrap_or(b);
        let v = value(v);
        match end.composite {
            Composite::Replace => v,
            how => add(&under, v, how == Composite::Accumulate),
        }
    };
    let (a, b) = (end(&e.from), end(&e.to));
    let t = e.progress;
    let near = || if t < 0.5 { a.clone() } else { b.clone() };
    let mut now = syntax.mix(&a, &b, (1.0 - t, t), style, ctx).unwrap_or_else(near);
    // (Added last: a colour between the ends may be one where the sums are not.)
    if let Some((last, n)) = e.repeat.as_ref().filter(|_| e.from.value.is_some() && e.to.value.is_some()) {
        let mut s = style.clone();
        set(&mut s, parent, &e.property, last, ctx);
        for _ in 0..(*n as usize).min(1000) {
            now = syntax.add(&text(&s), &now, true, style, ctx).unwrap_or(now);
        }
    }
    let now = Some(starfish_css::parse_custom_value(&now)).filter(|v| !v.is_empty());
    Rc::make_mut(&mut style.custom_props).animate(&e.property, now.as_deref());
}

/// E228-M4: two lists of transforms that are not of the same functions.
pub(crate) fn mix_transforms(a: &str, b: &str, (wa, wb): (f32, f32), style: &ComputedStyle, ctx: EmContext<'_>) -> Option<String> {
    let of = |v: &str| {
        let mut s = style.clone();
        set(&mut s, &ComputedStyle::initial(), "transform", v, ctx);
        s
    };
    let (a, b) = (of(a), of(b));
    if !interpolate::mixes(&a.transform, &b.transform) {
        return None;
    }
    let mut out = a.clone();
    if wa + wb == 2.0 {
        out.transform = interpolate::add_transform(&a.transform, &b.transform)?;
    } else {
        mix(&mut out, "transform", &a, &b, wb, ctx);
    }
    computed_text(&out, "transform")
}

/// `prop` of `style` becomes what it is in `under` and its own together.
fn add(
    style: &mut ComputedStyle,
    under: &ComputedStyle,
    prop: &str,
    how: Composite,
    ctx: EmContext<'_>,
) {
    fn join<T: Clone>(under: &[T], own: &[T]) -> Vec<T> {
        under.iter().chain(own).cloned().collect()
    }
    let sum = how == Composite::Accumulate;
    match prop {
        "transform" => {
            style.transform = match interpolate::add_transform(&under.transform, &style.transform) {
                Some(t) if sum => t,
                _ => join(&under.transform, &style.transform),
            }
        }
        "filter" if !sum => style.filter = join(&under.filter, &style.filter),
        "backdrop-filter" if !sum => {
            style.backdrop_filter = join(&under.backdrop_filter, &style.backdrop_filter);
        }
        "box-shadow" if !sum => style.box_shadow = join(&under.box_shadow, &style.box_shadow),
        "text-shadow" if !sum => style.text_shadow = join(&under.text_shadow, &style.text_shadow),
        "text-shadow" => {
            style.text_shadow =
                interpolate::mix_text_shadow(&under.text_shadow, &style.text_shadow, 1.0, 1.0);
        }
        "filter" => {
            style.filter = interpolate::add_filter(&under.filter, &style.filter)
                .unwrap_or(style.filter.clone());
        }
        "backdrop-filter" => {
            let sum = interpolate::add_filter(&under.backdrop_filter, &style.backdrop_filter);
            style.backdrop_filter = sum.unwrap_or(style.backdrop_filter.clone());
        }
        "opacity" => style.opacity += under.opacity, // clamped in the end
        // CSS Transforms 2 §5: one on the other, or what each adds to 1.
        "scale" => {
            let of = |s: &ComputedStyle| s.individual_transform.as_ref().and_then(|t| t.scale);
            if let (Some((x, y)), own) = (of(under), of(style)) {
                let (ox, oy) = own.unwrap_or((1.0, 1.0));
                let both = if sum {
                    (x + ox - 1.0, y + oy - 1.0)
                } else {
                    (x * ox, y * oy)
                };
                style
                    .individual_transform
                    .get_or_insert_with(Default::default)
                    .scale = Some(both);
            }
        }
        "stroke-dasharray" => {}
        _ if discrete(prop) => {}
        _ => {
            let v = |s| computed_text(s, prop).unwrap_or_default();
            if let Some(v) = mix_text(prop, &v(under), &v(style), (1.0, 1.0)) {
                set(style, &ComputedStyle::initial(), prop, &v, ctx);
            }
        }
    }
}

/// `prop` of `style` is `t` of the way from what it is in `a` to `b`'s.
fn mix(
    style: &mut ComputedStyle,
    prop: &str,
    a: &ComputedStyle,
    b: &ComputedStyle,
    t: f32,
    ctx: EmContext<'_>,
) {
    use interpolate::{lerp_f32, lerp_length, lerp_rgba};
    macro_rules! length {
        ($f:ident) => {
            style.$f = lerp_length(&a.$f, &b.$f, t)
        };
    }
    // Shown between the ends if it is at one of them.
    let between = t > 0.0 && t < 1.0;
    let near = if t < 0.5 { a } else { b };
    match prop {
        // Not clamped before the effects over it are added (`clamp`).
        "opacity" => style.opacity = lerp_f32(a.opacity, b.opacity, t),
        "line-height" => {
            style.line_height = match (&a.line_height, &b.line_height) {
                (LineHeight::Number(a), LineHeight::Number(b)) => {
                    LineHeight::Number(lerp_f32(*a, *b, t).max(0.0))
                }
                (LineHeight::Px(a), LineHeight::Px(b)) => {
                    LineHeight::Px(lerp_f32(*a, *b, t).max(0.0))
                }
                _ => near.line_height,
            };
        }
        "color" => {
            style.color = lerp_rgba(a.color, b.color, t);
            // E139-M8
            for i in (0..4).filter(|&i| style.border_current[i]) {
                style.border_color[i] = style.color;
            }
        }
        "background-color" => {
            style.background_color = lerp_rgba(a.background_color, b.background_color, t);
        }
        "width" => length!(width),
        "height" => length!(height),
        "margin-top" => length!(margin_top),
        "margin-right" => length!(margin_right),
        "margin-bottom" => length!(margin_bottom),
        "margin-left" => length!(margin_left),
        "padding-top" => length!(padding_top),
        "padding-right" => length!(padding_right),
        "padding-bottom" => length!(padding_bottom),
        "padding-left" => length!(padding_left),
        "top" => length!(top),
        "right" => length!(right),
        "bottom" => length!(bottom),
        "left" => length!(left),
        "border-top-left-radius"
        | "border-top-right-radius"
        | "border-bottom-right-radius"
        | "border-bottom-left-radius" => {
            let i = (prop.contains("bottom") as usize) * 2
                + (prop.contains("left") == prop.contains("bottom")) as usize;
            let radii = |s: &ComputedStyle| {
                let h = [s.border_radius, s.border_radius_pct];
                (h, s.border_radius_v.as_deref().copied().unwrap_or(h))
            };
            let ((ah, av), (bh, bv)) = (radii(a), radii(b));
            let at = |a: [[f32; 4]; 2], b: [[f32; 4]; 2], k: usize| {
                lerp_f32(a[k][i], b[k][i], t).max(0.0)
            };
            if style.border_radius_v.is_some()
                || a.border_radius_v.is_some()
                || b.border_radius_v.is_some()
            {
                let own = [style.border_radius, style.border_radius_pct];
                let v = style.border_radius_v.get_or_insert(Box::new(own));
                (v[0][i], v[1][i]) = (at(av, bv, 0), at(av, bv, 1));
            }
            style.border_radius[i] = at(ah, bh, 0);
            style.border_radius_pct[i] = at(ah, bh, 1);
        }
        "transform" => style.transform = interpolate::lerp_transform(&a.transform, &b.transform, t),
        "text-shadow" => {
            style.text_shadow =
                interpolate::mix_text_shadow(&a.text_shadow, &b.text_shadow, 1.0 - t, t);
        }
        "box-shadow" => {
            style.box_shadow = interpolate::lerp_box_shadow(&a.box_shadow, &b.box_shadow, t)
        }
        // E108-M6
        "filter" => style.filter = interpolate::lerp_filter(&a.filter, &b.filter, t),
        "backdrop-filter" => {
            style.backdrop_filter =
                interpolate::lerp_filter(&a.backdrop_filter, &b.backdrop_filter, t);
        }
        "clip-path" => {
            style.clip_geometry_box = near.clip_geometry_box;
            let mixed = (a.clip_geometry_box == b.clip_geometry_box)
                .then(|| interpolate::mix_shapes(&a.clip_path, &b.clip_path, t));
            style.clip_path = mixed.flatten().or_else(|| near.clip_path.clone());
        }
        // E215-M2
        "object-view-box" => {
            let mixed = a.object_view_box.as_deref().zip(b.object_view_box.as_deref());
            let mixed = mixed.and_then(|(a, b)| interpolate::between(a, b, t)).map(Box::new);
            style.object_view_box = mixed.or_else(|| near.object_view_box.clone());
        }
        // CSS Sizing 4 §5.1: the logarithms of the ratios.
        "aspect-ratio" => {
            style.aspect_ratio = match (a.aspect_ratio, b.aspect_ratio) {
                (Some(x), Some(y)) if ratios(a, b) => Some(lerp_f32(x.ln(), y.ln(), t).exp()),
                _ => near.aspect_ratio,
            };
            style.aspect_ratio_auto = near.aspect_ratio_auto;
        }
        "content-visibility" => {
            let hidden = |s: &&ComputedStyle| s.content_visibility == ContentVisibility::Hidden;
            let on = [a, b].into_iter().find(|s| !hidden(s));
            let one = hidden(&a) != hidden(&b);
            style.content_visibility = on
                .filter(|_| one && between)
                .unwrap_or(near)
                .content_visibility;
        }
        "visibility" => {
            let shown = |s: &&ComputedStyle| s.visibility == Visibility::Visible;
            let on = [a, b].into_iter().find(shown).filter(|_| between);
            style.visibility = on.unwrap_or(near).visibility;
        }
        "display" => {
            let on = [a, b].into_iter().find(|s| s.display != Display::None);
            let one = (a.display == Display::None) != (b.display == Display::None);
            copy(
                style,
                on.filter(|_| one && between).unwrap_or(near),
                prop,
                ctx,
            );
        }
        _ => {
            let v = |s| computed_text(s, prop).unwrap_or_default();
            let (va, vb) = (v(a), v(b));
            let mixed =
                (va != vb && !discrete(prop)).then(|| mix_text(prop, &va, &vb, (1.0 - t, t)));
            match mixed.flatten() {
                Some(v) => set(style, &ComputedStyle::initial(), prop, &v, ctx),
                None => copy(style, near, prop, ctx),
            }
        }
    }
}

/// Whether there is a ratio between those of `a` and `b`.
fn ratios(a: &ComputedStyle, b: &ComputedStyle) -> bool {
    let real = |s: &ComputedStyle| s.aspect_ratio.is_some_and(|r| r > 0.0 && r.is_finite());
    !a.aspect_ratio_auto && !b.aspect_ratio_auto && real(a) && real(b)
}

/// Whether `prop` has values between those of `a` and `b` (else a transition
/// needs `transition-behavior: allow-discrete`).
fn interpolable(prop: &str, a: &ComputedStyle, b: &ComputedStyle) -> bool {
    use std::mem::discriminant;
    let kinds = |a: &[FilterFn], b: &[FilterFn]| {
        let url = |f: &FilterFn| matches!(f, FilterFn::Url(_));
        !a.iter().chain(b).any(url)
            && a.iter()
                .zip(b)
                .all(|(a, b)| discriminant(a) == discriminant(b))
    };
    match prop {
        "text-shadow" => true,
        // E139-M15: one radius is two that are the same.
        p if p.starts_with("border-") && p.ends_with("-radius") => true,
        "transform" => interpolate::mixes(&a.transform, &b.transform),
        "visibility" => [a, b].iter().any(|s| s.visibility == Visibility::Visible),
        "aspect-ratio" => ratios(a, b),
        "box-shadow" => a
            .box_shadow
            .iter()
            .zip(&b.box_shadow)
            .all(|(a, b)| a.inset == b.inset),
        "filter" => kinds(&a.filter, &b.filter),
        "backdrop-filter" => kinds(&a.backdrop_filter, &b.backdrop_filter),
        "clip-path" => {
            a.clip_geometry_box == b.clip_geometry_box
                && interpolate::mix_shapes(&a.clip_path, &b.clip_path, 0.5).is_some()
        }
        "object-view-box" => a.object_view_box.is_some() && b.object_view_box.is_some(),
        "display" => false,
        p if p.starts_with("--") => {
            let v = |s| computed_text(s, prop).unwrap_or_default();
            let none = crate::CounterStyles::default();
            let ctx = EmContext { parent_font_size: 16.0, root_font_size: 16.0, viewport: Viewport::default(), counter_styles: &none };
            b.custom_props.syntax(p).is_some_and(|x| x.mix(&v(a), &v(b), (0.5, 0.5), b, ctx).is_some())
        }
        _ => {
            let v = |s| computed_text(s, prop).unwrap_or_default();
            !discrete(prop) && mix_text(prop, &v(a), &v(b), (0.5, 0.5)).is_some()
        }
    }
}

/// A part of a computed value as text.
#[derive(Debug, PartialEq)]
enum Token {
    Number(f32, String),
    /// A length and a percentage, added.
    Calc(f32, f32),
    Color(Rgba),
    Text(String),
}

fn tokens(v: &str) -> Vec<Token> {
    let mut out = Vec::new();
    let mut rest = v;
    let ident = |c: char| c.is_ascii_alphanumeric() || matches!(c, '-' | '_') || !c.is_ascii();
    // To the `)` that ends a function.
    let closed = |s: &str| {
        let mut depth = 0;
        s.char_indices().find_map(|(i, c)| {
            depth += (c == '(') as i32 - (c == ')') as i32;
            (c == ')' && depth == 0).then_some(i + 1)
        })
    };
    while let Some(c) = rest.chars().next() {
        let number = {
            let digits = rest.trim_start_matches(['-', '+']);
            digits.starts_with(|c: char| c.is_ascii_digit())
                || digits.starts_with('.') && digits.len() > 1
        };
        let len = if number {
            let signed = rest.len() - rest.trim_start_matches(['-', '+']).len();
            let end = rest[signed..]
                .find(|c: char| !c.is_ascii_digit() && c != '.')
                .map_or(rest.len(), |i| i + signed);
            let unit = rest[end..]
                .find(|c: char| !(c.is_ascii_alphabetic() || c == '%'))
                .map_or(rest.len(), |i| i + end);
            out.push(match rest[..end].parse() {
                Ok(n) => Token::Number(n, rest[end..unit].to_string()),
                Err(_) => Token::Text(rest[..unit].to_string()),
            });
            unit
        } else if c == '"' {
            let len = rest[1..].find('"').map_or(rest.len(), |i| i + 2);
            out.push(Token::Text(rest[..len].to_string()));
            len
        } else if ident(c) {
            let name = rest.find(|c| !ident(c)).unwrap_or(rest.len());
            let call = closed(&rest[name..]).filter(|_| rest[name..].starts_with('('));
            let whole = call.map(|n| &rest[..name + n]);
            let special = whole.and_then(|w| match &rest[..name] {
                "rgb" | "rgba" => starfish_css::parse_color(w).map(Token::Color),
                "calc" => calc(&w[5..w.len() - 1]),
                "url" => Some(Token::Text(w.to_string())),
                _ => None,
            });
            match (special, whole) {
                (Some(t), Some(w)) => {
                    out.push(t);
                    w.len()
                }
                _ => {
                    out.push(Token::Text(rest[..name].to_string()));
                    name
                }
            }
        } else {
            out.push(Token::Text(c.to_string()));
            c.len_utf8()
        };
        rest = &rest[len..];
    }
    out
}

/// `10% + 5px` as a computed value has it.
fn calc(v: &str) -> Option<Token> {
    let (mut px, mut percent, mut sign) = (0.0, 0.0, 1.0);
    for t in v.split_ascii_whitespace() {
        match t {
            "+" => sign = 1.0,
            "-" => sign = -1.0,
            _ => match (t.strip_suffix("px"), t.strip_suffix('%')) {
                (Some(n), _) => px += sign * n.parse::<f32>().ok()?,
                (_, Some(n)) => percent += sign * n.parse::<f32>().ok()?,
                _ => return None,
            },
        }
    }
    Some(Token::Calc(px, percent))
}

/// Computed values `a` and `b` of `prop`, so much of each, added: their
/// numbers and colours, when all else in them is the same.
fn mix_text(prop: &str, a: &str, b: &str, (wa, wb): (f32, f32)) -> Option<String> {
    // E214-M1
    let list = |v: &str| shorthands::commas(v).len() > 1 || v.starts_with("repeat(");
    if matches!(prop, "row-rule-width" | "column-rule-width" | "row-rule-color" | "column-rule-color") && (list(a) || list(b)) {
        return crate::gap_rules::mix(a, b, &|a, b| mix_text(prop, a, b, (wa, wb)));
    }
    // The values that stand for a neutral one, and lists as long as each other.
    let neutral = |v: &str, other: &str| -> String {
        let pad = |fill: &str, n: usize| vec![fill; n].join(" ");
        let words = |v: &str| starfish_css::split_ws_top(v).len();
        match (prop, v) {
            ("letter-spacing" | "word-spacing", "normal") => "0px".into(),
            ("vertical-align", "baseline") if other.ends_with(['x', '%', ')']) => "0px".into(),
            ("translate", "none") => pad("0px", words(other)),
            // E139-M24: `transform-origin` has a third value where that is not 0.
            ("translate" | "transform-origin", _) if words(v) < words(other) => {
                format!("{v} {}", pad("0px", words(other) - words(v)))
            }
            ("scale", "none") => pad("1", words(other)),
            ("scale", _) if words(v) == 1 && words(other) > 1 => {
                let z = if words(other) > 2 { " 1" } else { "" };
                format!("{v} {v}{z}")
            }
            ("scale", _) if words(v) < words(other) => format!("{v} 1"),
            ("rotate", "none") if other != "none" => {
                let axis = other
                    .rsplit_once(' ')
                    .map_or(String::new(), |(axis, _)| format!("{axis} "));
                format!("{axis}0deg")
            }
            _ => v.to_string(),
        }
    };
    let (mut a, mut b) = (neutral(a, b), neutral(b, a));
    if a == "none" && b == "none" {
        return Some(a);
    }
    // E200-M2: four sides of each.
    if matches!(prop, "border-image-slice" | "border-image-width" | "border-image-outset") {
        let sides = |v: &str| {
            let (v, fill) = v.strip_suffix(" fill").map_or((v, ""), |v| (v, " fill"));
            let w = starfish_css::split_ws_top(v);
            let at = |i: usize| w.get(i).or(w.get(i % 2)).unwrap_or(&w[0]).to_string();
            [0, 1, 2, 3].map(at).join(" ") + fill
        };
        (a, b) = (sides(&a), sides(&b));
    }
    if prop.starts_with("background-") || prop.starts_with("mask-") {
        let (x, y) = (shorthands::commas(&a), shorthands::commas(&b));
        if x.len() != y.len() && a != "none" && b != "none" {
            let n = (1..)
                .map(|k| k * x.len())
                .find(|n| n % y.len() == 0)
                .filter(|n| *n < 100)?;
            let cycled = |l: &[&str]| {
                l.iter()
                    .cycle()
                    .take(n)
                    .copied()
                    .collect::<Vec<_>>()
                    .join(", ")
            };
            (a, b) = (cycled(&x), cycled(&y));
        }
    }
    if prop == "stroke-dasharray" && a != "none" && b != "none" {
        let list = |v: &str| {
            v.replace(',', " ")
                .split_ascii_whitespace()
                .map(str::to_string)
                .collect()
        };
        let (x, y): (Vec<String>, Vec<String>) = (list(&a), list(&b));
        let n = (1..)
            .map(|k| k * x.len())
            .find(|n| n % y.len() == 0)
            .filter(|n| *n < 100)?;
        let cycled = |l: &[String]| {
            l.iter()
                .cycle()
                .take(n)
                .cloned()
                .collect::<Vec<_>>()
                .join(" ")
        };
        (a, b) = (cycled(&x), cycled(&y));
    }
    let (a, b) = (tokens(&a), tokens(&b));
    if a.len() != b.len() {
        return None;
    }
    let whole = matches!(
        prop,
        "z-index" | "order" | "column-count" | "orphans" | "widows"
    );
    let num = |v: f32| {
        let v = if signed(prop) { v } else { v.max(0.0) };
        let v = if prop.ends_with("opacity") || prop == "shape-image-threshold" {
            v.min(1.0)
        } else {
            v
        };
        let v = if whole { (v + 0.5).floor() } else { v };
        serialize::num(if whole && !signed(prop) {
            v.max(1.0)
        } else {
            v
        })
    };
    let mut out = String::new();
    for (a, b) in a.iter().zip(&b) {
        let parts = |t: &Token| match t {
            Token::Number(n, u) if u == "px" => Some((*n, 0.0)),
            Token::Number(n, u) if u == "%" => Some((0.0, *n)),
            Token::Calc(px, percent) => Some((*px, *percent)),
            _ => None,
        };
        match (a, b) {
            (Token::Number(x, u), Token::Number(y, v)) if u == v => {
                // (Wide, as one of the two may be too big for an f32.)
                let v = f64::from(*x) * f64::from(wa) + f64::from(*y) * f64::from(wb);
                out += &(num(v.clamp(f32::MIN.into(), f32::MAX.into()) as f32) + u)
            }
            (Token::Color(x), Token::Color(y)) => {
                let c = interpolate::mix_rgba(*x, *y, wa, wb);
                out += &starfish_css::serialize_rgba(c);
            }
            (Token::Text(x), Token::Text(y)) if x == y => out += x,
            // E200-M2: nothing of the other: `0%`, not `0px`.
            (Token::Number(x, u), Token::Number(..)) if wb == 0.0 && parts(b).is_some() => {
                out += &(num(x * wa) + u)
            }
            (Token::Number(..), Token::Number(y, u)) if wa == 0.0 && parts(a).is_some() => {
                out += &(num(y * wb) + u)
            }
            _ => {
                let ((ap, aq), (bp, bq)) = (parts(a)?, parts(b)?);
                let (px, percent) = (ap * wa + bp * wb, aq * wa + bq * wb);
                out += &format!(
                    "calc({}% + {}px)",
                    serialize::num(percent),
                    serialize::num(px)
                );
            }
        }
    }
    Some(out)
}

/// E228-M4: `a` times one weight and `b` times the other, of a registered custom property.
pub(crate) fn mix_registered(a: &str, b: &str, w: (f32, f32)) -> Option<String> {
    mix_text("--", a, b, w)
}

/// Whether `prop` has values below 0.
fn signed(prop: &str) -> bool {
    const SIGNED: &[&str] = &[
        "--",
        "margin",
        "top",
        "right",
        "bottom",
        "left",
        "letter-spacing",
        "word-spacing",
        "text-indent",
        "z-index",
        "order",
        "outline-offset",
        "background-position",
        "object-position",
        "object-view-box",
        "transform",
        "translate",
        "rotate",
        "scale",
        "text-shadow",
        "box-shadow",
        "vertical-align",
        "offset-",
        "stroke-dashoffset",
        "perspective-origin",
        "mask-position",
        "row-rule-inset",
        "column-rule-inset",
        "clip",
        "scroll-margin",
        "font-variation-settings",
        "text-underline-offset",
        "baseline-shift",
        "x",
        "y",
        "cx",
        "cy",
        "d",
    ];
    // Not a `z-index` by its first letter.
    SIGNED.iter().any(|s| {
        if s.len() > 2 {
            prop.starts_with(s)
        } else {
            prop == *s
        }
    })
}

// --- the styled tree ---

/// E100-M1: the effects of the animations on each element, as their owner
/// (scripts, SMIL) has them at the sampled moment.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct AnimationOverrides {
    /// Per element, its effects in composite order (a later one is on top).
    pub effects: HashMap<NodeId, Vec<OverrideEffect>>,
    /// E139-M1: with those of the CSS animations and transitions, which
    /// `apply_animations` and `apply_transitions` then must not add.
    pub css: bool,
}

/// E139-M10: what `apply_overrides` put on a tree, so that the next one, and a
/// restyle, start from the styles without it.
#[derive(Debug, Clone, Default)]
pub(crate) struct Sampling {
    overrides: AnimationOverrides,
    /// The animated elements: their style and that of their parent without
    /// it, and what became of the first.
    own: HashMap<NodeId, [Rc<ComputedStyle>; 3]>,
    /// What it replaced; `None`: it cannot be put back.
    log: Option<Vec<Restyled>>,
}

impl Sampling {
    /// It is on the tree now.
    fn on(&self) -> bool {
        self.log.as_ref().is_none_or(|l| !l.is_empty())
    }
}

/// E139-M10: the elements whose styles changed, each as it was at first.
#[derive(Debug, Clone, Default)]
pub struct Changes(HashMap<NodeId, Restyled>);

impl Changes {
    pub fn extend(&mut self, later: impl IntoIterator<Item = Restyled>) {
        for r in later {
            match self.0.entry(r.node) {
                Entry::Vacant(e) => drop(e.insert(r)),
                Entry::Occupied(mut e) => {
                    let own = &mut e.get_mut().pseudos;
                    let new = |s: &PseudoElement| !own.iter().any(|(o, _)| o == s);
                    let more: Vec<_> = r.pseudos.into_iter().filter(|p| new(&p.0)).collect();
                    own.extend(more);
                }
            }
        }
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn iter(&self) -> impl Iterator<Item = &Restyled> {
        self.0.values()
    }

    /// What it takes to go from there to `tree`, as `damage_since` lists it.
    pub fn damage(&self, tree: &StyledTree) -> Vec<(NodeId, RestyleDamage)> {
        // Most go from one shared style to another: each pair is compared once.
        let mut seen = HashMap::new();
        let damage = |r: &Restyled| {
            let pseudos = r.pseudos.iter().map(|(side, old)| {
                crate::pseudo_damage(old.as_deref(), tree.pseudo(r.node, side.clone()))
            });
            let (old, now) = (&r.style, tree.styles.get(&r.node)?);
            let pair = (Rc::as_ptr(old), Rc::as_ptr(now));
            let own = *seen.entry(pair).or_insert_with(|| now.damage(old));
            let worst = pseudos.fold(own, RestyleDamage::max);
            (worst != RestyleDamage::None).then_some((r.node, worst))
        };
        let mut out: Vec<_> = self.0.values().filter_map(damage).collect();
        out.sort_unstable_by_key(|d| d.0.index());
        out
    }
}

impl StyledTree {
    /// E139-M10: the styles without what `apply_overrides` put on them. Returns
    /// what they were with it; `None`: they have to be made anew.
    pub fn take_off(&mut self) -> Option<Vec<Restyled>> {
        let Some(s) = self.sampling.as_mut() else {
            return Some(Vec::new());
        };
        let log = s.log.replace(Vec::new());
        self.unsampled.clear();
        let mut was = Vec::new();
        for mut r in log?.into_iter().rev() {
            for (side, old) in &mut r.pseudos {
                let map = self.pseudo_map(side);
                let now = match old.take() {
                    Some(p) => map.insert(r.node, p),
                    None => map.remove(&r.node),
                };
                *old = now;
            }
            if let Some(style) = self.styles.get_mut(&r.node) {
                std::mem::swap(style, &mut r.style);
            }
            was.push(r);
        }
        Some(was)
    }

    /// E139-M24: whether `id` has a box as far as `display` says, that of what is
    /// above it included. `shows`: an animation changes its own.
    pub fn rendered(&self, doc: &Document, id: NodeId, shows: bool) -> bool {
        let mut up = std::iter::successors(Some(id), |&n| doc.parent(n));
        let on = |s: Option<&Rc<ComputedStyle>>| s.is_some_and(|s| s.display != Display::None);
        up.all(|n| {
            // With its animations, or without.
            let on = on(self.styles.get(&n)) || on(self.unsampled.get(&n));
            on || doc.tag_name(n).is_none() || n == id && shows
        })
    }

    /// E139-M10: `take_off` cannot make of it what it was.
    pub fn fixed(&self) -> bool {
        self.sampling.as_ref().is_some_and(|s| s.log.is_none())
    }

    /// E139-M10: how many elements `apply_overrides` animated, if that is on.
    pub fn sampled(&self) -> usize {
        self.sampling
            .as_ref()
            .filter(|s| s.on())
            .map_or(0, |s| s.own.len())
    }
}

/// E100-M1: sample `overrides` onto `tree`, the styles of `doc` with `sheets`.
/// E139-M10: in place of those of an earlier call. Returns what changed;
/// `None`, with nothing done, if these cannot be taken off (`StyledTree::fixed`).
pub fn apply_overrides(
    doc: &Document,
    sheets: &[Stylesheet],
    tree: &mut StyledTree,
    overrides: &AnimationOverrides,
    vp: Viewport,
) -> Option<Vec<Restyled>> {
    tree.scripted |= overrides.css;
    let same = |s: &Sampling| s.on() && s.overrides == *overrides;
    let none = overrides.effects.is_empty() && tree.sampling.is_none();
    if none || tree.sampling.as_deref().is_some_and(same) {
        return Some(Vec::new());
    }
    if tree.fixed() {
        return None;
    }
    // A tree with other samplings (SMIL on a page without scripts), or with
    // first lines, which are derived from the whole, keeps no way back.
    let back = tree.unsampled.is_empty() || tree.sampling.is_some();
    let back = back && tree.first_line.is_empty();
    let mut changes = tree.take_off().unwrap_or_default();
    let was = tree.sampling.take().unwrap_or_default();
    if overrides.effects.is_empty() {
        return Some(changes);
    }
    let mut log = Vec::new();
    let mut own_styles = HashMap::new();
    let (root_font_size, vp) = (root_font_size(doc, tree), crate::in_root(vp, root_style(doc, tree)));
    let no_counter_styles = crate::CounterStyles::default();
    let ctx = |parent: &ComputedStyle, viewport: Viewport| EmContext {
        parent_font_size: parent.font_size,
        root_font_size,
        viewport,
        counter_styles: &no_counter_styles,
    };
    let initial = Rc::new(ComputedStyle::initial());
    let mut animated: Vec<(NodeId, Rc<ComputedStyle>)> = Vec::new();
    type Pair = (*const ComputedStyle, *const ComputedStyle);
    let mut twins: HashMap<Pair, (&Vec<OverrideEffect>, Rc<ComputedStyle>)> = HashMap::new();
    for (&id, effects) in &overrides.effects {
        let Some(style) = tree.styles.get(&id).cloned() else {
            continue;
        };
        let parent = doc
            .parent(id)
            .and_then(|p| tree.unsampled.get(&p).or(tree.styles.get(&p)));
        let parent = parent.unwrap_or(&initial).clone();
        let mut own: Vec<&OverrideEffect> = effects
            .iter()
            .filter(|e| e.pseudo.is_none() && !e.property.is_empty())
            .collect();
        // What the others may be in terms of.
        own.sort_by_key(|e| {
            // E228-M4: one with a type may be in units of the font, or in terms of another.
            let var = || [&e.from, &e.to].iter().any(|v| v.value.as_ref().is_some_and(|v| v.contains("var(")));
            match &*e.property {
                p if style.custom_props.typed(p) => 2 + u8::from(var()),
                p if p.starts_with("--") => 0,
                "font-size" => 1,
                _ => 4,
            }
        });
        let from = doc.flat_parent(id);
        let around = crate::container::Around { doc, tree, from, rem: root_font_size, vp };
        let own_vp = around.viewport(); // E204-M3
        let old = was.own.get(&id).filter(|[s, p, _]| {
            was.overrides.effects.get(&id) == Some(effects)
                && Rc::ptr_eq(s, &style)
                && (Rc::ptr_eq(p, &parent) || p == &parent)
        });
        own_styles.insert(id, [style.clone(), parent.clone(), style.clone()]);
        if !own.is_empty() {
            log.push(Restyled {
                node: id,
                style: style.clone(),
                pseudos: Vec::new(),
            });
        }
        // Elements that share a style mostly share their animations as well.
        let pair = (Rc::as_ptr(&style), Rc::as_ptr(&parent));
        let twin = twins.get(&pair).filter(|t| t.0 == effects).map(|t| &t.1);
        if let Some(t) = old.map(|o| &o[2]).or(twin) {
            tree.styles.insert(id, t.clone());
            animated.push((id, style.clone()));
        } else if !own.is_empty() {
            let to = Rc::make_mut(tree.styles.get_mut(&id).expect("checked above"));
            for e in own {
                apply(to, &parent, e, ctx(&parent, own_vp));
                crate::anchor::hold(to, &e.property); // E227-M4
            }
            to.opacity = to.opacity.clamp(0.0, 1.0);
            #[cfg(test)]
            tests::SAMPLED.with(|n| n.set(n.get() + 1));
            twins.insert(pair, (effects, tree.styles[&id].clone()));
            animated.push((id, style.clone()));
        }
        tree.unsampled.entry(id).or_insert(style);
    }
    for (id, _) in &animated {
        let own = own_styles.get_mut(id).expect("inserted above");
        own[2] = tree.styles[id].clone();
    }
    log.extend(cascade_animated(
        doc, sheets, tree, overrides, &animated, vp,
    ));
    for (id, effects) in &overrides.effects {
        for e in effects.iter().filter(|e| !e.property.is_empty()) {
            let (Some(side), Some(own)) = (&e.pseudo, tree.styles.get(id).cloned()) else {
                continue;
            };
            if *side == PseudoElement::Marker && !of_marker(&e.property) {
                continue;
            }
            let around = crate::container::Around { doc, tree, from: Some(*id), rem: root_font_size, vp };
            let own_vp = around.viewport();
            // E236-M4: a list item without a rule for its marker has one all the same.
            if *side == PseudoElement::Marker && own.list_item && tree.pseudo(*id, side.clone()).is_none() {
                log.push(Restyled { node: *id, style: own.clone(), pseudos: vec![(side.clone(), None)] });
                tree.marker.insert(*id, Box::new((own.marker_base(), String::new())));
            }
            if let Some(entry) = tree.pseudo_mut(*id, side) {
                log.push(Restyled {
                    node: *id,
                    style: own.clone(),
                    pseudos: vec![(side.clone(), Some(Box::new(entry.clone())))],
                });
                apply(&mut entry.0, &own, e, ctx(&own, own_vp));
                entry.0.opacity = entry.0.opacity.clamp(0.0, 1.0);
            }
        }
    }
    changes.extend(log.iter().cloned());
    tree.sampling = Some(Box::new(Sampling {
        overrides: overrides.clone(),
        own: own_styles,
        log: back.then_some(log),
    }));
    Some(changes)
}

/// The properties a `::marker` takes (CSS Lists 3 §3.1.1).
pub(crate) fn of_marker(prop: &str) -> bool {
    const PREFIXES: [&str; 10] = [
        "counter-",
        "animation",
        "transition",
        "font",
        "text-",
        "white-space",
        "word-",
        "letter-",
        "line-",
        "--",
    ];
    matches!(
        prop,
        "all" | "direction" | "unicode-bidi" | "color" | "-webkit-text-fill-color" | "content" | "cursor" | "hyphens" | "overflow-wrap" | "tab-size" | "quotes"
    ) || PREFIXES.iter().any(|p| prop.starts_with(p))
}

/// E139-M5: the animated elements (each with its style from before) cascaded
/// again with the values the animations have now, where these are not the last
/// word: an `!important` declaration wins over an animation, and the size of
/// the font, a custom property and what is inherited have others depend on them.
fn cascade_animated(
    doc: &Document,
    sheets: &[Stylesheet],
    tree: &mut StyledTree,
    overrides: &AnimationOverrides,
    animated: &[(NodeId, Rc<ComputedStyle>)],
    vp: Viewport,
) -> Vec<Restyled> {
    let mut important = HashSet::new();
    each_rule(sheets, &mut |r| {
        important.extend(
            r.declarations
                .iter()
                .filter(|d| d.important)
                .map(|d| d.name.as_str()),
        );
        false
    });
    let mut decls = crate::cascade::Animated::new();
    // The values of the animated properties, as declarations.
    let own = |id: &NodeId, tree: &StyledTree| {
        let mut own: Vec<(crate::cascade::Origin, starfish_css::Declaration)> = Vec::new();
        let effects = overrides.effects[id].iter();
        for e in effects.filter(|e| e.pseudo.is_none() && !e.property.is_empty()) {
            for prop in parts(&e.property.as_str()) {
                let origin = match e.transition {
                    true => crate::cascade::Origin::Transition,
                    false => crate::cascade::Origin::Animation,
                };
                let v = computed_text(&tree.styles[id], prop).unwrap_or_default();
                let sheet = starfish_css::parse_stylesheet(&format!("*{{{prop}:{v}"));
                let parsed = sheet.rules.into_iter().flat_map(|r| r.declarations);
                own.extend(parsed.map(|d| (origin, d)));
            }
        }
        own
    };
    let mut rest = Vec::new();
    let mut inherits = HashMap::new();
    for (id, base) in animated {
        let now = &tree.styles[id];
        let pair = (Rc::as_ptr(now), Rc::as_ptr(base));
        let differ = || now.inherit_from() != base.inherit_from();
        let deps = *inherits.entry(pair).or_insert_with(differ);
        let inline = doc
            .get_attribute(*id, "style")
            .unwrap_or("")
            .contains("!important");
        let mut needed = false;
        for e in overrides.effects[id]
            .iter()
            .filter(|e| e.pseudo.is_none() && !e.property.is_empty())
        {
            needed |= inline
                || !e.transition && {
                    let set = |n: &str| important.contains(n);
                    set("all")
                        || set(&e.property)
                        || shorthands::of(&e.property).iter().any(|s| set(s))
                };
        }
        // A child that animates the same does not take them from here.
        let child = |n: &NodeId| {
            let own = overrides.effects.get(n);
            let has = |e: &OverrideEffect| {
                let same = |o: &OverrideEffect| o.pseudo.is_none() && o.property == e.property;
                e.pseudo.is_some() || own.is_some_and(|own| own.iter().any(same))
            };
            doc.tag_name(*n).is_some() && !overrides.effects[id].iter().all(has)
        };
        // E228-M4: (Its own declarations may be in terms of one that is not inherited.)
        needed |= now.custom_props != base.custom_props
            || deps
            && (now.font_size != base.font_size
                || doc.composed_children(*id).iter().any(child)
                // E139-M21: or a pseudo-element of its own.
                || SIDES[1..].iter().flatten().any(|s| tree.pseudo(*id, s.clone()).is_some()));
        if needed {
            decls.insert(*id, own(id, tree));
        } else {
            rest.push(*id);
        }
    }
    if decls.is_empty() {
        return Vec::new();
    }
    // And those that get other styles with them.
    for id in rest {
        let mut up = std::iter::successors(doc.parent(id), |&n| doc.parent(n));
        if up.any(|n| decls.contains_key(&n)) {
            decls.insert(id, own(&id, tree));
        }
    }
    let ua = crate::ua::ua_stylesheet(doc.mode() == starfish_dom::DocumentMode::Quirks);
    let active = crate::active_sheets(&ua, sheets, vp);
    let dirty = decls.keys().copied().collect();
    // shortcut: where one element cannot be cascaded alone (counters, in shadow
    // trees) the values stay on the animated elements; cascade all of the page
    // when one shows up.
    let forced = Default::default();
    let run = crate::restyle_marked(doc, sheets, &active, vp, tree, dirty, forced, None, None, decls);
    let changed = run.map(|r| r.1).unwrap_or_default();
    for (id, base) in animated {
        tree.unsampled.insert(*id, base.clone());
    }
    changed
}

/// Sample `anims` onto one style (element or pseudo-element) of a page
/// without scripts at `at_seconds`.
pub(crate) fn sample_css(
    style: &mut ComputedStyle,
    parent: &ComputedStyle,
    anims: &[Animation],
    keyframes: &crate::Keyframes,
    at_seconds: f32,
    ctx: EmContext<'_>,
) {
    for anim in anims {
        let Some(kf) = keyframes.get(&anim.name, anim.tree) else {
            continue;
        };
        let mut effects = Vec::new();
        sample(
            &playing(anim, kf),
            f64::from(at_seconds) * 1000.0,
            &None,
            &mut effects,
        );
        for e in effects.iter().filter(|e| !e.property.is_empty()) {
            apply(style, parent, e, ctx);
        }
    }
    style.opacity = style.opacity.clamp(0.0, 1.0);
}

pub(crate) fn root_style<'t>(doc: &Document, tree: &'t StyledTree) -> Option<&'t Rc<ComputedStyle>> {
    // E139-M10: not a look at every element.
    let mut top = doc.children(doc.root()).into_iter();
    let html = top.find(|&n| doc.tag_name(n) == Some("html"));
    html.and_then(|n| tree.styles.get(&n))
}

pub(crate) fn root_font_size(doc: &Document, tree: &StyledTree) -> f32 {
    root_style(doc, tree).map_or_else(|| ComputedStyle::initial().font_size, |s| s.font_size)
}

// --- style changes (CSS Animations 2 §2, CSS Transitions 1 §3) ---

/// What can be animated: an element, or a pseudo-element of it.
pub type Target = (NodeId, Option<PseudoElement>);

/// A property that changed on a target with a transition for it.
#[derive(Debug, Clone, PartialEq)]
pub struct Changed {
    pub target: Target,
    pub property: String,
    pub from: String,
    pub to: String,
    pub transition: Transition,
    pub interpolable: bool,
}

struct Seen {
    style: Rc<ComputedStyle>,
    round: u32,
    /// An element in another place starts anew.
    parent: Option<NodeId>,
}

/// The computed styles of the rendered elements as of the last style change
/// event, without animations.
#[derive(Default)]
pub struct StyleWatch {
    seen: HashMap<(NodeId, u8), Seen>,
    /// The number of the event, which `seen` has for what it saw then.
    round: u32,
    /// Those the last event changed or took away, as they were before.
    touched: HashMap<(NodeId, u8), Option<Rc<ComputedStyle>>>,
}

const SIDES: [Option<PseudoElement>; 4] = [
    None,
    Some(PseudoElement::Before),
    Some(PseudoElement::After),
    Some(PseudoElement::Marker),
];

fn side_index(p: &Option<PseudoElement>) -> u8 {
    SIDES.iter().position(|s| s == p).unwrap_or(0) as u8
}

impl StyleWatch {
    /// A style change event: the targets whose list of animations is another
    /// (or, with `again`, that have one), and the properties to transition.
    /// `only`: the nodes whose styles or place may be others (not all).
    pub fn update(
        &mut self,
        doc: &Document,
        tree: &StyledTree,
        again: bool,
        only: Option<&HashSet<NodeId>>,
    ) -> (Vec<(Target, Vec<Animation>)>, Vec<Changed>) {
        let mut found = Found {
            again,
            anims: Vec::new(),
            changed: Vec::new(),
            same: HashMap::new(),
            gone: Vec::new(),
        };
        // E163-M5: all it compares is held to its end, by `touched` or by `found.gone`.
        let _once = crate::custom::CompareOnce::new();
        self.touched.clear();
        self.round += 1;
        let marks = only
            .filter(|_| !again && !self.seen.is_empty())
            .map(|only| {
                // Where the walk goes: to them, past their ancestors.
                let mut marks: HashMap<NodeId, Vec<NodeId>> = HashMap::new();
                for &n in only {
                    let mut below = None;
                    let new = |&n: &NodeId| {
                        let known = marks.contains_key(&n);
                        marks.entry(n).or_default().extend(below.replace(n));
                        !known
                    };
                    let up = std::iter::successors(Some(n), |&n| doc.parent(n));
                    let last = up.take_while(new).last();
                    if last.is_some_and(|n| n != doc.root() && doc.parent(n).is_none()) {
                        self.leave(doc, n, &mut found);
                    }
                }
                marks
            });
        // The rendered elements in tree order.
        let mut stack = vec![(doc.root(), marks.is_none())];
        while let Some((id, all)) = stack.pop() {
            #[cfg(test)]
            tests::WATCHED.with(|n| n.set(n.get() + 1));
            let all = match doc.tag_name(id) {
                None => all,
                // One that comes, comes with all in it.
                Some(_) => {
                    all | match self.look(doc, tree, id, &mut found) {
                        Some(new) => new,
                        None => {
                            if marks.is_some() {
                                self.leave(doc, id, &mut found);
                            }
                            continue;
                        }
                    }
                }
            };
            let from = stack.len();
            let next = match marks.as_ref().and_then(|m| m.get(&id)) {
                Some(one) if !all && one.len() < 2 => one.clone(),
                some => {
                    let mut next = doc.composed_children(id);
                    if !all {
                        let on: HashSet<_> = some.into_iter().flatten().collect();
                        next.retain(|n| on.contains(n));
                    }
                    next
                }
            };
            stack.extend(next.into_iter().map(|n| (n, all)));
            stack[from..].reverse();
        }
        // What is not rendered any more has no animation.
        if marks.is_none() {
            let round = self.round;
            let gone = |(key, s): (&(NodeId, u8), &Seen)| (s.round != round).then_some(*key);
            let gone: Vec<_> = self.seen.iter().filter_map(gone).collect();
            for key in gone {
                self.forget(key, &mut found);
            }
        }
        (found.anims, found.changed)
    }

    /// E232-M2: `id` was moved and keeps its state: it is not new where it is now.
    pub fn moved(&mut self, doc: &Document, id: NodeId) {
        for i in 0..SIDES.len() {
            if let Some(s) = self.seen.get_mut(&(id, i as u8)) {
                s.parent = doc.parent(id);
            }
        }
    }

    /// `key` is not rendered any more.
    fn forget(&mut self, key: (NodeId, u8), found: &mut Found) {
        if let Some(old) = self.seen.remove(&key) {
            self.touched.insert(key, None);
            if !old.style.animation.is_empty() {
                let target = (key.0, SIDES[key.1 as usize].clone());
                found.anims.push((target, Vec::new()));
            }
            found.gone.push(old.style);
        }
    }

    /// Nothing in `id` is rendered any more.
    fn leave(&mut self, doc: &Document, id: NodeId, found: &mut Found) {
        if doc.tag_name(id).is_some() && !self.seen.contains_key(&(id, 0)) {
            return;
        }
        let mut stack = vec![id];
        while let Some(n) = stack.pop() {
            for i in 0..SIDES.len() {
                self.forget((n, i as u8), found);
            }
            stack.extend(doc.composed_children(n));
        }
    }

    /// Compare the element `id` with what it was. `None`: it is not rendered,
    /// else whether it was not before, or somewhere else.
    fn look(
        &mut self,
        doc: &Document,
        tree: &StyledTree,
        id: NodeId,
        found: &mut Found,
    ) -> Option<bool> {
        let round = self.round;
        // One that goes stays while its `display` has a transition.
        // shortcut: and after its end; tell the two apart when a page is
        // found to run animations in there.
        let shown = |s: &&Rc<ComputedStyle>| {
            let leaves = || {
                let on = |t: &Transition| t.discrete && t.duration_s > 0.0;
                s.transitions.iter().any(on)
            };
            let display = || watched(s).iter().any(|(p, t)| p == "display" && t.discrete);
            s.display != Display::None || self.seen.contains_key(&(id, 0)) && leaves() && display()
        };
        let style = tree.styles.get(&id).filter(shown)?;
        let parent = doc.parent(id);
        let mut new = false;
        for (i, side) in SIDES.iter().enumerate() {
            let key = (id, i as u8);
            let pseudo = match side {
                None => None,
                Some(side) => match tree.pseudo_style(id, side.clone()) {
                    None => {
                        self.forget(key, found);
                        continue;
                    }
                    some => some,
                },
            };
            let old = self.seen.get_mut(&key);
            let same = old.as_ref().is_some_and(|o| match pseudo {
                _ if o.parent != parent => false,
                None => Rc::ptr_eq(&o.style, style) || o.style == *style,
                Some(s) => *o.style == *s,
            });
            if let Some(o) = old.filter(|_| same) {
                o.round = round;
                if found.again && !o.style.animation.is_empty() {
                    let target = (id, side.clone());
                    found.anims.push((target, o.style.animation.clone()));
                }
                continue;
            }
            let style = pseudo.map_or_else(|| style.clone(), |s| Rc::new(s.clone()));
            let now = Seen {
                style: style.clone(),
                round,
                parent,
            };
            let mut old = self.seen.insert(key, now);
            if let Some(o) = old.take_if(|o| o.parent != parent) {
                if !o.style.animation.is_empty() {
                    found.anims.push(((id, side.clone()), Vec::new()));
                }
                found.gone.push(o.style);
            }
            new |= i == 0 && old.is_none();
            let old = old.map(|o| o.style);
            self.touched.insert(key, old.clone());
            let was = old.as_deref().map_or(&[][..], |o| &o.animation);
            if was != &style.animation[..] || found.again && !was.is_empty() {
                let target = (id, side.clone());
                found.anims.push((target, style.animation.clone()));
            }
            if let Some(old) = old.filter(|_| !style.transitions.is_empty()) {
                found.differ((id, side.clone()), old, style);
            }
        }
        Some(new)
    }

    pub fn is_empty(&self) -> bool {
        self.seen.is_empty()
    }

    /// The style of a rendered target.
    pub fn style(&self, (id, side): &Target) -> Option<&ComputedStyle> {
        self.seen.get(&(*id, side_index(side))).map(|s| &*s.style)
    }

    /// Whether the last style change event changed the style of the target.
    pub fn touched(&self, (id, side): &Target) -> bool {
        self.touched.contains_key(&(*id, side_index(side)))
    }

    /// The targets it changed.
    pub fn changed(&self) -> impl Iterator<Item = Target> + '_ {
        let target = |(id, i): &(NodeId, u8)| (*id, SIDES[*i as usize].clone());
        self.touched.keys().map(target)
    }

    /// The style of a target before the last style change event, if that changed
    /// it.
    pub fn before(&self, (id, side): &Target) -> Option<&Rc<ComputedStyle>> {
        self.touched.get(&(*id, side_index(side)))?.as_ref()
    }

    /// The value of `prop` and the transition for it, if it has one and was
    /// there before.
    pub fn transition(&self, target: &Target, prop: &str) -> Option<(String, Transition)> {
        let was = self.touched.get(&(target.0, side_index(&target.1)));
        let style = self.style(target).filter(|_| !matches!(was, Some(None)))?;
        let t = match style.transitions.is_empty() {
            true => properties::default_transition(),
            false => for_property(style, prop)?.clone(),
        };
        Some((computed_text(style, prop)?, t))
    }

    /// What `effects` make of `prop` on the target as it was before the last
    /// style change event, and whether there is anything between that and `to`.
    pub fn current(
        &self,
        target: &Target,
        effects: &[OverrideEffect],
        prop: &str,
        to: &str,
    ) -> Option<(String, bool)> {
        let mut style = (**self
            .touched
            .get(&(target.0, side_index(&target.1)))?
            .as_ref()?)
        .clone();
        let no_counter_styles = crate::CounterStyles::default();
        let ctx = EmContext {
            parent_font_size: style.font_size,
            root_font_size: style.font_size,
            viewport: Viewport::from_width(800.0),
            counter_styles: &no_counter_styles,
        };
        let parent = ComputedStyle::initial();
        for e in effects.iter().filter(|e| !e.property.is_empty()) {
            apply(&mut style, &parent, e, ctx);
        }
        let mut end = style.clone();
        set(&mut end, &parent, prop, to, ctx);
        Some((
            computed_text(&style, prop)?,
            interpolable(prop, &style, &end),
        ))
    }
}

/// What one style change event finds.
struct Found {
    again: bool,
    anims: Vec<(Target, Vec<Animation>)>,
    changed: Vec<Changed>,
    /// E139-M9: what is another between two styles, which many elements share.
    same: HashMap<(*const ComputedStyle, *const ComputedStyle), Pair>,
    /// The styles let go of.
    gone: Vec<Rc<ComputedStyle>>,
}

/// Two styles, kept so that their addresses stay theirs, and the transitions
/// from one to the other.
struct Pair(#[allow(dead_code)] [Rc<ComputedStyle>; 2], Vec<Changed>);

impl Found {
    /// The transitions of `target`, which goes from `old` to `style`.
    fn differ(&mut self, target: Target, old: Rc<ComputedStyle>, style: Rc<ComputedStyle>) {
        let key = (Rc::as_ptr(&old), Rc::as_ptr(&style));
        let pair = self.same.entry(key).or_insert_with(|| {
            let mut out = Vec::new();
            for (property, transition) in moved(&old, &style).unwrap_or_else(|| watched(&style)) {
                let v = |s| computed_text(s, &property).unwrap_or_default();
                let (from, to) = (v(&old), v(&style));
                // E228-M4: nor is it another value because of a registration.
                let registered = property.starts_with("--") && old.custom_props.typed(&property) != style.custom_props.typed(&property);
                if registered || from == to || current(&old, &property) && current(&style, &property) {
                    continue;
                }
                out.push(Changed {
                    target: target.clone(),
                    interpolable: interpolable(&property, &old, &style),
                    property,
                    from,
                    to,
                    transition,
                });
            }
            Pair([old, style], out)
        });
        self.changed.extend(pair.1.iter().map(|c| Changed {
            target: target.clone(),
            ..c.clone()
        }));
    }
}

/// E139-M8: whether `prop` is `currentcolor`: `color` takes it along.
fn current(s: &ComputedStyle, prop: &str) -> bool {
    match prop {
        "caret-color" => s.caret_color.is_none(),
        "text-decoration-color" => s.text_decoration_color.is_none(),
        "text-emphasis-color" => s.text_emphasis_color.is_none(),
        "row-rule-color" => s.plain_rules(0), // E214-M1
        "column-rule-color" => s.plain_rules(1),
        _ => {
            let sides = ["top", "right", "bottom", "left"];
            let side = prop
                .strip_prefix("border-")
                .and_then(|p| p.strip_suffix("-color"));
            let i = side.and_then(|side| sides.iter().position(|s| *s == side));
            i.is_some_and(|i| s.border_current[i])
        }
    }
}

/// The longhands `transition-property` names on `style`, each with the last
/// transition for it.
fn named(style: &ComputedStyle) -> HashMap<String, Transition> {
    let mut out: HashMap<String, Transition> = HashMap::new();
    for t in &style.transitions {
        let mut add = |name: &str| {
            let name = serialize::physical(style, name).unwrap_or_else(|| name.to_string());
            if !not_animatable(&name) {
                out.insert(name, t.clone());
            }
        };
        match &t.property {
            TransitionProp::All => {
                let own = serialize::PROPERTIES.iter().map(|p| p.0);
                own.filter(|n| serialize::physical(style, n).is_none())
                    .for_each(&mut add);
                // E228-M4
                let moves = |n: &&str| t.discrete || style.custom_props.typed(n);
                style.custom_props.names().filter(moves).for_each(add);
            }
            TransitionProp::Name(n) => parts(&n.as_str()).iter().for_each(|n| add(n)),
        }
    }
    out
}

/// The transitions of what most scripts and rules animate, when nothing else
/// is another in `style` than in `old`.
fn moved(old: &ComputedStyle, style: &ComputedStyle) -> Option<Vec<(String, Transition)>> {
    const NAMES: [&str; 8] = [
        "background-color",
        "color",
        "height",
        "left",
        "opacity",
        "top",
        "transform",
        "width",
    ];
    let mut now = old.clone();
    for name in NAMES {
        properties::copy_property(&mut now, style, name);
    }
    for i in (0..4).filter(|&i| old.border_current[i]) {
        now.border_color[i] = now.color;
    }
    let of = |name: &&str| {
        let t = for_property(style, name).filter(|t| takes_time(t))?;
        Some((name.to_string(), t.clone()))
    };
    (now == *style).then(|| NAMES.iter().filter_map(of).collect())
}

/// The transition for `name`, a longhand that is not a logical one.
fn for_property<'a>(style: &'a ComputedStyle, name: &str) -> Option<&'a Transition> {
    let named = |t: &&Transition| match &t.property {
        TransitionProp::All if name.starts_with("--") => t.discrete || style.custom_props.typed(name),
        TransitionProp::All => !not_animatable(name),
        TransitionProp::Name(n) => parts(&n.as_str()).iter().any(|n| {
            let physical = serialize::physical(style, n);
            physical.as_deref().unwrap_or(n) == name
        }),
    };
    style.transitions.iter().rev().find(named)
}

fn takes_time(t: &Transition) -> bool {
    t.duration_s.max(0.0) + t.delay_s > 0.0
}

/// Those that take any time.
fn watched(style: &ComputedStyle) -> Vec<(String, Transition)> {
    let mut out: Vec<_> = named(style).into_iter().collect();
    out.retain(|(_, t)| takes_time(t));
    out.sort_by(|a, b| a.0.cmp(&b.0));
    out
}

/// Whether a style sheet has anything that animates.
pub fn animates(sheets: &[Stylesheet]) -> bool {
    each_rule(sheets, &mut |r| {
        let named = |n: &str| n.starts_with("transition") || n.starts_with("animation");
        r.declarations.iter().any(|d| named(&d.name))
    })
}

/// Whether `f` holds for a rule of the sheets, in whatever block.
fn each_rule<'a>(
    sheets: &'a [Stylesheet],
    f: &mut impl FnMut(&'a starfish_css::Rule) -> bool,
) -> bool {
    sheets.iter().any(|s| {
        s.rules.iter().any(&mut *f)
            || s.media_blocks.iter().any(|b| b.rules.iter().any(&mut *f))
            || s.supports_blocks
                .iter()
                .any(|b| b.rules.iter().any(&mut *f))
            || s.layer_blocks.iter().any(|b| b.rules.iter().any(&mut *f))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    thread_local! {
        /// The elements `StyleWatch` looked at, and those sampled anew.
        pub(super) static WATCHED: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
        pub(super) static SAMPLED: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
    }

    fn timing(duration: f64) -> Timing {
        Timing {
            delay: 0.0,
            end_delay: 0.0,
            fill: AnimFillMode::None,
            iteration_start: 0.0,
            iterations: 1.0,
            duration,
            direction: AnimDirection::Normal,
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
        t.fill = AnimFillMode::Forwards;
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
        t.direction = AnimDirection::Alternate;
        t.iterations = f64::INFINITY;
        let c = compute(&t, Some(130.0), false);
        assert_eq!(c.iteration, Some(1.0));
        assert!((c.progress.unwrap() - 0.7).abs() < 1e-9);
        assert_eq!(c.active_duration, f64::INFINITY);
        // iterationStart shifts the iteration; zero duration jumps to the end.
        let mut t = timing(0.0);
        t.iteration_start = 0.5;
        t.fill = AnimFillMode::Both;
        assert_eq!(compute(&t, Some(0.0), false).progress, Some(0.5));
        t.iterations = 2.0;
        let c = compute(&t, Some(1.0), false);
        assert_eq!((c.progress, c.iteration), (Some(0.5), Some(2.0)));
    }

    #[test]
    fn the_before_flag_holds_a_step() {
        let s = Easing::Steps(2, JumpTerm::Start);
        assert_eq!((ease(&s, 0.0, false), ease(&s, 0.0, true)), (0.5, 0.0));
    }

    #[test]
    fn sample_uses_segment_easing() {
        let frame = |offset, easing, v: &str| Frame {
            offset,
            easing,
            composite: None,
            decls: vec![("opacity".into(), v.into())],
        };
        let snap = Playing {
            start: Some(0.0),
            hold: None,
            rate: 1.0,
            timing: timing(1000.0),
            composite: Composite::Replace,
            accumulate: false,
            frames: Rc::new(vec![
                frame(0.0, Easing::Linear, "0"),
                frame(0.5, Easing::Steps(1, JumpTerm::End), "0.5"),
                frame(1.0, Easing::Linear, "1"),
            ]),
        };
        let mut out = Vec::new();
        sample(&snap, 250.0, &None, &mut out);
        assert_eq!(out[0].progress, 0.5);
        assert_eq!(out[0].to.value.as_deref(), Some("0.5"));
        out.clear();
        sample(&snap, 900.0, &None, &mut out); // `steps(1)` holds the 0.5 keyframe
        assert_eq!(
            (out[0].progress, out[0].from.value.as_deref()),
            (0.0, Some("0.5"))
        );
        out.clear();
        sample(&snap, 1500.0, &None, &mut out); // after, no fill: nothing (and done)
        assert!(out.is_empty());
    }

    /// `prop` of `a` turned into `b` at `t`.
    fn mixed(prop: &str, a: &str, b: &str, t: f32) -> String {
        let end = |v: &str| End {
            value: Some(v.into()),
            composite: Composite::Replace,
        };
        put(
            OverrideEffect {
                property: prop.into(),
                from: end(a),
                to: end(b),
                progress: t,
                ..Default::default()
            },
            prop,
        )
    }

    fn put(e: OverrideEffect, prop: &str) -> String {
        let no_counter_styles = crate::CounterStyles::default();
        let ctx = EmContext {
            parent_font_size: 16.0,
            root_font_size: 16.0,
            viewport: Viewport::from_width(800.0),
            counter_styles: &no_counter_styles,
        };
        let mut s = ComputedStyle::initial();
        s.letter_spacing = 4.0;
        apply(&mut s, &ComputedStyle::initial(), &e, ctx);
        serialize::value(&s, None, prop).unwrap()
    }

    // E139-M3: any property goes from one value to the other.
    #[test]
    fn values_of_every_property_mix() {
        assert_eq!(mixed("letter-spacing", "2px", "1em", 0.5), "9px");
        assert_eq!(mixed("z-index", "1", "4", 0.5), "3");
        assert_eq!(
            mixed("background-position", "0% 10px", "100% 20px", 0.25),
            "25% 12.5px"
        );
        assert_eq!(mixed("border-image-slice", "10 fill", "20 30 40 fill", 0.5), "15 20 25 fill");
        assert_eq!(mixed("border-image-width", "10%", "20px", 0.5), "calc(5% + 10px)");
        assert_eq!(mixed("border-image-width", "calc(13% + -6px)", "0px", 0.0), "calc(13% - 6px)");
        assert_eq!(mixed("mask-position", "0% 0%", "20px 20px", 0.0), "0% 0%");
        assert_eq!(
            mixed("font-variation-settings", "'aaaa' 30, 'bbbb' 20", "'aaaa' 20, 'bbbb' 30", 3.40282e38),
            "\"aaaa\" -340282001837565597733306976381245063168, \"bbbb\" 340282001837565597733306976381245063168"
        );
        assert_eq!(
            mixed("text-shadow", "none", "rgb(0, 0, 0) 4px 2px 8px", 0.5),
            "rgba(0, 0, 0, 0.5) 2px 1px 4px"
        );
        assert_eq!(
            mixed("border-top-left-radius", "10px", "50%", 0.5),
            "calc(25% + 5px)"
        );
        assert_eq!(
            mixed("fill", "rgb(0, 0, 0)", "rgb(0, 100, 200)", 0.5),
            "rgb(0, 50, 100)"
        );
        // Neither end has anything between: the nearer one.
        assert_eq!(mixed("flex-direction", "row", "column", 0.4), "row");
        assert_eq!(mixed("flex-direction", "row", "column", 0.6), "column");
        // Turned by half, not flattened (CSS Transforms 1 §12.3).
        let half = mixed(
            "transform",
            "matrix(1, 0, 0, 1, 0, 0)",
            "rotate(90deg)",
            0.5,
        );
        assert!(half.starts_with("matrix(0.707107, 0.707107,"), "{half}");
        // Onto the value under it.
        let add = End {
            value: Some("3px".into()),
            composite: Composite::Add,
        };
        let e = OverrideEffect {
            property: "letter-spacing".into(),
            from: add.clone(),
            to: add,
            ..Default::default()
        };
        assert_eq!(put(e, "letter-spacing"), "7px");
    }

    // E139-M5: `!important` wins over an animation; what depends on it follows.
    #[test]
    fn animated_values_go_through_the_cascade() {
        let doc = starfish_html::parse("<div id=a><p>x</p></div>");
        let css = "div { margin-left: 2em; opacity: 0.5 !important } p { width: 1em }";
        let sheets = [starfish_css::parse_stylesheet(css)];
        let vp = Viewport::from_width(800.0);
        let mut tree = crate::style_tree_vp(&doc, &sheets, vp);
        let find = |tag| {
            (0..doc.node_count())
                .map(NodeId::from_index)
                .find(|&n| doc.tag_name(n) == Some(tag))
                .unwrap()
        };
        let (div, p) = (find("div"), find("p"));
        let one = |property: &str, v: &str| OverrideEffect {
            property: property.into(),
            from: End {
                value: Some(v.into()),
                ..Default::default()
            },
            ..Default::default()
        };
        let mut overrides = AnimationOverrides::default();
        overrides.effects.insert(
            div,
            vec![
                one("font-size", "30px"),
                one("opacity", "1"),
                one("color", "red"),
            ],
        );
        apply_overrides(&doc, &sheets, &mut tree, &overrides, vp);
        let (a, b) = (tree.computed(div), tree.computed(p));
        assert_eq!((a.margin_left.clone(), a.opacity), (Length::Px(60.0), 0.5));
        assert_eq!((b.width.clone(), b.color.r), (Length::Px(30.0), 255));
        assert!(!tree.is_static());
    }

    // E139-M2
    #[test]
    fn a_style_change_names_what_to_transition() {
        let doc = starfish_html::parse("<div>x</div>");
        let tree = |css: &str| crate::style_tree(&doc, &[starfish_css::parse_stylesheet(css)]);
        let mut watch = StyleWatch::default();
        let first = watch.update(&doc, &tree("div { left: 0px; color: red }"), false, None);
        assert!(first.0.is_empty() && first.1.is_empty());
        let to = "div { left: 9px; color: blue; float: left;
            transition: left 1s, float 1s, top 1s, color 0s }";
        let (_, changed) = watch.update(&doc, &tree(to), false, None);
        let found: Vec<_> = changed
            .iter()
            .map(|c| (&*c.property, &*c.from, &*c.to, c.interpolable))
            .collect();
        assert_eq!(
            found,
            [
                ("float", "none", "left", false),
                ("left", "0px", "9px", true)
            ]
        );
        // Not rendered: no animation any more.
        assert_eq!(
            watch
                .update(&doc, &tree("div { animation: k 1s }"), false, None)
                .0[0]
                .1
                .len(),
            1
        );
        assert_eq!(
            watch
                .update(
                    &doc,
                    &tree("div { display: none; animation: k 1s }"),
                    false,
                    None
                )
                .0[0]
                .1
                .len(),
            0
        );
    }

    /// `from` of `prop` and what is half way to `to`, which has values between.
    fn half(prop: &str, from: &str, to: &str) -> String {
        let ctx = EmContext {
            parent_font_size: 16.0,
            root_font_size: 16.0,
            viewport: Viewport::from_width(800.0),
            counter_styles: &crate::CounterStyles::default(),
        };
        let base = ComputedStyle::initial();
        let of = |v| {
            let mut s = base.clone();
            set(&mut s, &base, prop, v, ctx);
            s
        };
        let (a, b, mut s) = (of(from), of(to), base.clone());
        assert!(interpolable(prop, &a, &b));
        mix(&mut s, prop, &a, &b, 0.5, ctx);
        [&a, &s].map(|s| computed_text(s, prop).unwrap()).join("; ")
    }

    // E139-M15
    #[test]
    fn shapes_and_corners_turn_into_each_other() {
        let corner = "border-top-left-radius";
        assert_eq!(half(corner, "10px", "20px 5px"), "10px; 15px 7.5px");
        let round = "inset(10px 20% round 4px / 2px)";
        let want = format!("{round}; inset(5px 20% round 2px / 1px)");
        assert_eq!(half("clip-path", round, "inset(0px 20%)"), want);
        let want = "circle(4px at 50% 50%); circle(calc(10% + 2px) at 25% 25%)";
        let to = "circle(20% at 0% 0%)";
        assert_eq!(half("clip-path", "circle(4px at 50% 50%)", to), want);
        let near = Some(ClipShape::Circle {
            r: ClipRadius::ClosestSide,
            cx: LengthPct::Px(0.0),
            cy: LengthPct::Px(0.0),
        });
        assert_eq!(interpolate::mix_shapes(&near, &near, 0.5), None);
        let corners = |n| {
            Some(ClipShape::Polygon(vec![
                (
                    LengthPct::Px(0.0),
                    LengthPct::Px(0.0)
                );
                n
            ]))
        };
        assert_eq!(interpolate::mix_shapes(&corners(3), &corners(4), 0.5), None);
        let want = "polygon(evenodd, 0px 0px, 100% 0px); polygon(evenodd, 0px 5px, 50% 0px)";
        let to = "polygon(evenodd, 0px 10px, 0% 0px)";
        assert_eq!(
            half("clip-path", "polygon(evenodd, 0px 0px, 100% 0px)", to),
            want
        );
    }

    // E139-M22
    #[test]
    fn transforms_in_space_turn_into_each_other() {
        let half = |from, to| half("transform", from, to);
        assert_eq!(
            half("none", "rotateY(180deg)"),
            "none; rotate3d(0, 1, 0, 90deg)"
        );
        let (from, to) = ("translate3d(2px, 0px, 4px)", "translate3d(4px, 0px, 0px)");
        assert_eq!(
            half(from, to),
            format!("{from}; translate3d(3px, 0px, 2px)")
        );
        assert_eq!(
            half("perspective(100px)", "none"),
            "perspective(100px); perspective(200px)"
        );
        // The hint is no more than nothing.
        assert_eq!(
            half("translateZ(0)", "translateZ(0)"),
            "translate(0px, 0px); translate(0px, 0px)"
        );
        // E139-M24: a third value that is 0 is not written.
        let want = "0px 0px; calc(50% + 1px) 50% 40px";
        let to = "calc(100% + 2px) 100% 80px";
        assert_eq!(super::tests::half("transform-origin", "0px 0px", to), want);
        let turn = [TransformFn::Space(SpaceFn::Rotate([0.0, 1.0, 0.0], 1.0))];
        let twice = [TransformFn::Space(SpaceFn::Rotate([0.0, 1.0, 0.0], 2.0))];
        assert_eq!(
            interpolate::add_transform(&turn, &turn),
            Some(twice.to_vec())
        );
        let near = [TransformFn::Space(SpaceFn::Perspective(10.0))];
        assert_eq!(interpolate::add_transform(&turn, &near), None);
    }

    // E139-M18: a row more is one element to cascade, not all of them.
    #[test]
    fn a_new_child_leaves_its_siblings() {
        let restyled = |css: &str| {
            let html = "<li>x</li>".repeat(200);
            let mut doc = starfish_html::parse(&format!("<ul>{html}</ul>"));
            let sheets = [starfish_css::parse_stylesheet(css)];
            let vp = Viewport::from_width(800.0);
            let mut tree = crate::style_tree_vp(&doc, &sheets, vp);
            let old = doc.clone();
            let all = (0..doc.node_count()).map(NodeId::from_index);
            let ul = all
                .clone()
                .find(|&n| doc.tag_name(n) == Some("ul"))
                .unwrap();
            let li = doc.create_element("li");
            doc.append_child(ul, li);
            let was = |n: NodeId| (n != li).then(|| old.node(n).clone());
            let changed = doc
                .changed_since(&old)
                .into_iter()
                .map(|n| (n, was(n)))
                .collect();
            let calls = crate::cascade::CASCADE_CALLS.get();
            crate::restyle_mutation(&doc, &sheets, vp, &mut tree, &changed, None, None).unwrap();
            crate::cascade::CASCADE_CALLS.get() - calls
        };
        assert!(restyled("li { color: red }") < 5);
        // E139-M23: but for those whose place says something else now.
        for css in [
            "li:last-child { color: red }",
            "li:nth-child(2n) { color: red }",
            "li + li { color: red }",
            "li ~ li { color: red }",
            "li:has(b) { color: red }",
            "li:not(:last-child)::after { content: ',' }",
        ] {
            assert!(restyled(css) < 7, "{css}: {}", restyled(css));
        }
        assert!(restyled("li:nth-last-child(2n) { color: red }") > 200);
    }

    // E139-M9, M10: a change of one element is not a look at all of them, and
    // sampling is one at what animates, which can be taken off again.
    #[test]
    fn work_is_where_something_changes() {
        let html = "<div></div>".repeat(300);
        let mut doc = starfish_html::parse(&format!("<main>{html}</main>"));
        let sheets = [starfish_css::parse_stylesheet(
            "div { opacity: 1 } .a { opacity: 0 }",
        )];
        let vp = Viewport::from_width(800.0);
        let mut tree = crate::style_tree_vp(&doc, &sheets, vp);
        let mut watch = StyleWatch::default();
        watch.update(&doc, &tree, false, None);
        let all = (0..doc.node_count()).map(NodeId::from_index);
        let divs: Vec<_> = all.filter(|&n| doc.tag_name(n) == Some("div")).collect();
        doc.set_attribute(divs[7], "class", "a");
        tree.styles
            .insert(divs[7], Rc::new(ComputedStyle::initial()));
        let before = WATCHED.get();
        watch.update(&doc, &tree, false, Some(&[divs[7]].into()));
        assert!(watch.touched(&(divs[7], None)));
        assert_eq!(WATCHED.get() - before, 5); // document, html, body, main, div

        let plain = tree.clone();
        let mut overrides = AnimationOverrides {
            css: true,
            ..Default::default()
        };
        let effect = |v: &str| OverrideEffect {
            property: "opacity".into(),
            from: End {
                value: Some(v.into()),
                ..Default::default()
            },
            ..Default::default()
        };
        for (i, v) in ["0.5", "0.6", "0.6"].iter().enumerate() {
            let before = SAMPLED.get();
            overrides.effects.insert(divs[3], vec![effect(v)]);
            let was = apply_overrides(&doc, &sheets, &mut tree, &overrides, vp).unwrap();
            assert_eq!(SAMPLED.get() - before, (i < 2) as u32);
            assert_eq!(was.is_empty(), i == 2);
            assert_eq!(tree.computed(divs[3]).opacity, v.parse::<f32>().unwrap());
        }
        assert_eq!(tree.take_off().unwrap().len(), 1);
        assert!(tree == plain && tree.unsampled.is_empty());
    }

    // E139-M1: each interval of `@keyframes` has the easing, not the whole.
    #[test]
    fn css_keyframes_ease_one_by_one() {
        let doc = starfish_html::parse("<div>x</div>");
        let css = "div { animation: k 4s steps(2, end) } @keyframes k {
            from { left: 0px } 50% { left: 100px; animation-timing-function: linear }
            to { left: 200px } }";
        let sheets = [starfish_css::parse_stylesheet(css)];
        let vp = Viewport::from_width(800.0);
        let left = |t: f32| {
            let mut tree = crate::style_tree_vp(&doc, &sheets, vp);
            crate::apply_animations(&doc, &sheets, &mut tree, t, vp);
            let div = (0..doc.node_count())
                .map(NodeId::from_index)
                .find(|&n| doc.tag_name(n) == Some("div"));
            tree.computed(div.unwrap()).left.clone()
        };
        assert_eq!(
            (left(0.9), left(1.5), left(3.0)),
            (Length::Px(0.0), Length::Px(50.0), Length::Px(150.0))
        );
    }
}
