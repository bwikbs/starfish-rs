//! E100-M3: SMIL animation — `<animate>`, `<set>`, `<animateTransform>` and
//! `<animateMotion>` sampled at a document time.
//!
//! [`sample`] finds the document's animation elements, resolves each one's
//! timing (`begin` / `dur` / `end` / `repeatCount` / `repeatDur` / `min` /
//! `max` / `restart` / `fill`) at time `t`, interpolates its values
//! (`values` / `from` / `to` / `by`, `keyTimes`, `keySplines`, `calcMode`,
//! `additive`, `accumulate`) and composes the animations of one attribute in
//! priority order over the attribute's base value. The result is a list of
//! attribute values; [`apply`] writes them into the copy of the document a
//! frame renders (`Page::smil`, `lib.rs`): attributes as attributes, CSS
//! properties into the inline `style` (the SVG painter reads both straight
//! from the DOM).

use std::collections::HashMap;

use starfish_style::StyledTree;
use starfish_dom::{Document, NodeId};

use crate::svg_path::{parse_path_data, PathOp};

/// One sampled value at the frame's time.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Sampled {
    pub target: NodeId,
    /// The attribute or CSS property name.
    pub name: String,
    pub value: String,
    /// A CSS property (written into the inline `style`), else an attribute.
    pub css: bool,
}

/// Presentation attributes that are CSS properties (`attributeType="auto"`).
const CSS_PROPS: &[&str] = &[
    "fill",
    "fill-opacity",
    "fill-rule",
    "stroke",
    "stroke-width",
    "stroke-opacity",
    "stroke-dasharray",
    "stroke-dashoffset",
    "stroke-linecap",
    "stroke-linejoin",
    "stroke-miterlimit",
    "opacity",
    "visibility",
    "display",
    "color",
    "stop-color",
    "stop-opacity",
    "flood-color",
    "flood-opacity",
    "lighting-color",
    "font-size",
    "font-family",
    "font-weight",
    "font-style",
    "letter-spacing",
    "word-spacing",
    "text-anchor",
    "text-decoration",
    "clip-path",
    "clip-rule",
    "mask",
    "filter",
    "marker-start",
    "marker-mid",
    "marker-end",
    "paint-order",
    "vector-effect",
    "overflow",
    "pointer-events",
    "cursor",
];

/// Syncbase (`id.begin`) resolution depth: deeper chains — and cycles — stay
/// unresolved.
const MAX_DEPTH: usize = 8;

#[derive(Debug, Clone, Copy, PartialEq)]
enum Kind {
    Animate,
    Set,
    Transform,
    Motion,
}

fn anim_kind(tag: &str) -> Option<Kind> {
    let is = |t: &str| tag.eq_ignore_ascii_case(t);
    Some(if is("animate") {
        Kind::Animate
    } else if is("set") {
        Kind::Set
    } else if is("animateTransform") {
        Kind::Transform
    } else if is("animateMotion") {
        Kind::Motion
    } else {
        return None;
    })
}

/// `name`, or its lower-case spelling (the HTML parser keeps the case of SVG
/// attributes as written, so `repeatcount` stays `repeatcount`).
fn attr<'a>(doc: &'a Document, id: NodeId, name: &str) -> Option<&'a str> {
    doc.get_attribute(id, name).or_else(|| {
        let lower = name.to_ascii_lowercase();
        (lower != name)
            .then(|| doc.get_attribute(id, &lower))
            .flatten()
    })
}

/// The connected elements' `id`s (first wins) and the animation elements, in
/// document order.
fn walk(doc: &Document) -> (HashMap<&str, NodeId>, Vec<NodeId>) {
    let (mut ids, mut anims) = (HashMap::new(), Vec::new());
    let mut stack = vec![doc.root()];
    while let Some(n) = stack.pop() {
        if let Some(tag) = doc.tag_name(n) {
            if let Some(id) = doc.get_attribute(n, "id") {
                ids.entry(id).or_insert(n);
            }
            if anim_kind(tag).is_some() {
                anims.push(n);
            }
        }
        let mut c = doc.last_child(n);
        while let Some(k) = c {
            stack.push(k);
            c = doc.prev_sibling(k);
        }
    }
    (ids, anims)
}

// --- clock values ---

/// A SMIL clock value in seconds: `hh:mm:ss(.f)`, `mm:ss(.f)` or a timecount
/// (`2.5`, `2.5s`, `500ms`, `1.5min`, `1h`).
pub(crate) fn parse_clock(s: &str) -> Option<f64> {
    let s = s.trim();
    let decimal = |p: &str| -> Option<f64> {
        let (int, frac) = p.split_once('.').unwrap_or((p, "0"));
        let digits = |d: &str| !d.is_empty() && d.bytes().all(|b| b.is_ascii_digit());
        (digits(int) && digits(frac))
            .then(|| p.parse().ok())
            .flatten()
    };
    let two = |p: &str| -> Option<f64> {
        (p.len() == 2)
            .then(|| decimal(p))
            .flatten()
            .filter(|v| *v < 60.0)
    };
    if s.contains(':') {
        let parts: Vec<&str> = s.split(':').collect();
        let sec = |p: &str| {
            let int = p.split('.').next().unwrap_or("");
            two(int).and_then(|_| decimal(p))
        };
        return match parts.as_slice() {
            [h, m, ss] => Some(decimal(h)? * 3600.0 + two(m)? * 60.0 + sec(ss)?),
            [m, ss] => Some(two(m)? * 60.0 + sec(ss)?),
            _ => None,
        };
    }
    for (unit, scale) in [("ms", 0.001), ("min", 60.0), ("h", 3600.0), ("s", 1.0)] {
        if let Some(n) = s.strip_suffix(unit) {
            return decimal(n).map(|v| v * scale);
        }
    }
    decimal(s)
}

/// `[+-]? clock-value`.
fn parse_offset(s: &str) -> Option<f64> {
    let s = s.trim();
    match s.strip_prefix('-') {
        Some(r) => parse_clock(r).map(|v| -v),
        None => parse_clock(s.strip_prefix('+').unwrap_or(s)),
    }
}

/// `id.begin[±offset]` / `id.end[±offset]` → (id, is `end`, offset); `\.`
/// escapes a dot in the id.
fn parse_syncbase(v: &str) -> Option<(String, bool, f64)> {
    for (kw, end) in [(".begin", false), (".end", true)] {
        let mut from = 0;
        while let Some(i) = v[from..].find(kw).map(|i| i + from) {
            let rest = &v[i + kw.len()..];
            let escaped = v[..i].ends_with('\\');
            if !escaped && i > 0 && (rest.is_empty() || rest.starts_with([' ', '+', '-'])) {
                let rest = rest.trim();
                let off = if rest.is_empty() {
                    0.0
                } else {
                    parse_offset(rest)?
                };
                return Some((v[..i].replace('\\', ""), end, off));
            }
            from = i + 1;
        }
    }
    None
}

// --- timing ---

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum Restart {
    Always,
    WhenNotActive,
    Never,
}

/// An animation element's resolved timing.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Timing {
    /// Resolved begin instance times, sorted.
    pub begins: Vec<f64>,
    /// Resolved end instance times, sorted.
    pub ends: Vec<f64>,
    /// No `end`, or one with an unresolved value (`indefinite`, an event):
    /// an interval without an end instance after its begin is still valid.
    pub end_open: bool,
    /// Simple duration; `None` = indefinite.
    pub dur: Option<f64>,
    /// `repeatCount` (`INFINITY` = indefinite); `None` = unspecified.
    pub repeat_count: Option<f64>,
    /// `repeatDur` (`INFINITY` = indefinite); `None` = unspecified.
    pub repeat_dur: Option<f64>,
    pub min: f64,
    pub max: f64,
    pub restart: Restart,
    pub freeze: bool,
}

impl Default for Timing {
    fn default() -> Self {
        Timing {
            begins: vec![0.0],
            ends: vec![],
            end_open: true,
            dur: None,
            repeat_count: None,
            repeat_dur: None,
            min: 0.0,
            max: f64::INFINITY,
            restart: Restart::Always,
            freeze: false,
        }
    }
}

impl Timing {
    /// The active duration of an interval beginning at `b` (SMIL "Computing
    /// the active duration"), `None` if no end instance allows one.
    fn active_dur(&self, b: f64) -> Option<f64> {
        let inf = f64::INFINITY;
        let iad = match (self.repeat_count, self.repeat_dur) {
            (None, None) => self.dur.unwrap_or(inf),
            (rc, rd) => {
                let by_count = rc.map_or(inf, |n| self.dur.map_or(inf, |d| n * d));
                by_count.min(rd.unwrap_or(inf))
            }
        };
        let to_end = match self.ends.iter().find(|&&e| e >= b) {
            Some(&e) => e - b,
            None if self.end_open => inf,
            None => return None,
        };
        let pad = iad.min(to_end);
        Some(if self.min <= self.max {
            pad.clamp(self.min, self.max)
        } else {
            pad
        })
    }

    /// The `(begin, end)` intervals, honouring `restart`.
    pub(crate) fn intervals(&self) -> Vec<(f64, f64)> {
        let mut out: Vec<(f64, f64)> = Vec::new();
        for &b in &self.begins {
            if let Some(last) = out.last_mut() {
                if self.restart == Restart::Never {
                    break;
                }
                if b < last.1 {
                    if self.restart == Restart::WhenNotActive || b == last.0 {
                        continue;
                    }
                    last.1 = b; // restart="always" cuts the running interval short
                }
            }
            if let Some(ad) = self.active_dur(b) {
                out.push((b, b + ad));
            }
        }
        out
    }

    /// At document time `t`: (the current interval's begin, the repeat
    /// iteration, the simple progress in 0..=1), or `None` when the
    /// animation has no effect (not begun, or ended with `fill="remove"`).
    pub(crate) fn at(&self, t: f64) -> Option<(f64, u32, f64)> {
        let (b, e) = *self.intervals().iter().rev().find(|iv| iv.0 <= t)?;
        let frozen = t >= e;
        if frozen && !self.freeze {
            return None;
        }
        let ta = if frozen { e - b } else { t - b };
        let Some(d) = self.dur.filter(|d| d.is_finite()) else {
            return Some((b, 0, 0.0)); // an indefinite simple duration samples its start
        };
        let n = (ta / d).floor();
        let (mut iter, mut p) = (n, ta / d - n);
        if frozen && p < 1e-9 && ta > 0.0 {
            // Ended on an iteration boundary: hold that iteration's end value.
            (iter, p) = (n - 1.0, 1.0);
        }
        Some((b, iter.max(0.0) as u32, p.clamp(0.0, 1.0)))
    }
}

/// Instance times of a `begin` / `end` list and whether a value stayed
/// unresolved (`indefinite`, an event, an unknown or too-deep syncbase).
// shortcut: event-based (`click`, `id.beginEvent`), `accessKey` and
// `wallclock` values never resolve (a render has no events), nor does
// `indefinite` + `beginElement()`; add them with a script-side hook.
fn instance_times(
    doc: &Document,
    ids: &HashMap<&str, NodeId>,
    list: &str,
    depth: usize,
) -> (Vec<f64>, bool) {
    let (mut out, mut unresolved) = (Vec::new(), false);
    for v in list.split(';').map(str::trim).filter(|v| !v.is_empty()) {
        if let Some(t) = parse_offset(v) {
            out.push(t);
            continue;
        }
        let base = parse_syncbase(v).and_then(|(id, end, off)| {
            let el = *ids.get(id.as_str())?;
            doc.tag_name(el).and_then(anim_kind)?;
            (depth < MAX_DEPTH).then(|| (timing(doc, ids, el, depth + 1), end, off))
        });
        match base {
            Some((tm, end, off)) => out.extend(
                tm.intervals()
                    .into_iter()
                    .map(|(b, e)| if end { e } else { b } + off)
                    .filter(|t| t.is_finite()),
            ),
            None => unresolved = true,
        }
    }
    (out, unresolved)
}

/// The timing attributes of the animation element `el`.
fn timing(doc: &Document, ids: &HashMap<&str, NodeId>, el: NodeId, depth: usize) -> Timing {
    let a = |n: &str| attr(doc, el, n).map(str::trim);
    let indefinite_or = |v: &str| {
        if v == "indefinite" {
            Some(f64::INFINITY)
        } else {
            parse_clock(v)
        }
    };
    let mut begins = match a("begin") {
        Some(v) => instance_times(doc, ids, v, depth).0,
        None => vec![0.0],
    };
    begins.extend(doc.smil_instances(el, false)); // E117-M4
    begins.sort_by(f64::total_cmp);
    begins.dedup();
    let (mut ends, end_open) = match a("end") {
        Some(v) => instance_times(doc, ids, v, depth),
        None => (Vec::new(), true),
    };
    ends.extend(doc.smil_instances(el, true));
    ends.sort_by(f64::total_cmp);
    Timing {
        begins,
        ends,
        end_open,
        dur: a("dur").and_then(parse_clock).filter(|d| *d > 0.0),
        repeat_count: a("repeatCount").and_then(|v| match v {
            "indefinite" => Some(f64::INFINITY),
            _ => v.parse::<f64>().ok().filter(|n| n.is_finite() && *n > 0.0),
        }),
        repeat_dur: a("repeatDur").and_then(indefinite_or).filter(|d| *d > 0.0),
        min: a("min").and_then(parse_clock).unwrap_or(0.0),
        max: a("max")
            .and_then(parse_clock)
            .filter(|m| *m > 0.0)
            .unwrap_or(f64::INFINITY),
        restart: match a("restart") {
            Some("whenNotActive") => Restart::WhenNotActive,
            Some("never") => Restart::Never,
            _ => Restart::Always,
        },
        freeze: a("fill") == Some("freeze"),
    }
}

/// E117-M4: the intervals and simple duration of the animation element
/// `el`, for `getStartTime` / `getSimpleDuration`.
#[cfg(feature = "js")]
pub(crate) fn intervals(doc: &Document, el: NodeId) -> Option<(Vec<(f64, f64)>, Option<f64>)> {
    doc.tag_name(el).and_then(anim_kind)?;
    let (ids, _) = walk(doc);
    let tm = timing(doc, &ids, el, 0);
    Some((tm.intervals(), tm.dur))
}

/// E117-M4: the times an animation element begins (0), ends (1) or repeats
/// (2, with the iteration) after `t0` up to `t1`, in time order; and the
/// first such time after `t1`.
#[cfg(feature = "js")]
pub(crate) fn events(
    doc: &Document,
    t0: f64,
    t1: f64,
) -> (Vec<(f64, NodeId, u8, u32)>, Option<f64>) {
    let (ids, anims) = walk(doc);
    let (mut out, mut next) = (Vec::new(), None::<f64>);
    let mut at = |t: f64, el: NodeId, kind: u8, iter: u32, out: &mut Vec<_>| {
        if t > t0 && t <= t1 {
            out.push((t, el, kind, iter));
        } else if t > t1 && t.is_finite() {
            next = Some(next.map_or(t, |n| n.min(t)));
        }
    };
    for el in anims {
        let tm = timing(doc, &ids, el, 0);
        for (b, e) in tm.intervals() {
            at(b, el, 0, 0, &mut out);
            if let Some(d) = tm.dur.filter(|d| d.is_finite() && *d > 0.0) {
                // The repeats in (t0, t1], and the first after.
                let first = (((t0 - b) / d).floor() + 1.0).max(1.0);
                let mut k = first;
                while b + k * d < e && k < first + 1000.0 {
                    at(b + k * d, el, 2, k as u32, &mut out);
                    if b + k * d > t1 {
                        break;
                    }
                    k += 1.0;
                }
            }
            at(e, el, 1, 0, &mut out);
        }
    }
    out.sort_by(|a, b| a.0.total_cmp(&b.0));
    (out, next)
}

// --- values ---

/// An animated value.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Val {
    /// `[r, g, b]` in 0..=255 and alpha in 0..=1.
    Color([f64; 4]),
    /// Numbers with the text around them: `text[i]` precedes `nums[i]`, the
    /// last one trails. Absolute lengths are in user units (px) and angles
    /// in degrees (E117-M3), so number
    /// lists (`points`, `viewBox`), lengths and path data with the same
    /// command structure all interpolate number by number.
    Nums(Vec<f64>, Vec<String>),
    /// Not interpolable (`url(#…)`, `currentColor`): discrete.
    Str(String),
}

const UNITS: [(&str, f64); 10] = [
    ("px", 1.0),
    ("in", 96.0),
    ("cm", 96.0 / 2.54),
    ("mm", 96.0 / 25.4),
    ("pt", 4.0 / 3.0),
    ("pc", 16.0),
    ("deg", 1.0), // E117-M3
    ("grad", 0.9),
    ("rad", 180.0 / std::f64::consts::PI),
    ("turn", 360.0),
];

/// The SVG number at byte `i`: (value, length).
fn number_at(b: &[u8], i: usize) -> Option<(f64, usize)> {
    let digits = |mut j: usize| {
        while j < b.len() && b[j].is_ascii_digit() {
            j += 1;
        }
        j
    };
    let mut j = i;
    if matches!(b.get(j), Some(b'+' | b'-')) {
        j += 1;
    }
    let int_end = digits(j);
    let mut end = int_end;
    if b.get(end) == Some(&b'.') && b.get(end + 1).is_some_and(u8::is_ascii_digit) {
        end = digits(end + 1);
    } else if int_end == j {
        return None;
    }
    if matches!(b.get(end), Some(b'e' | b'E')) {
        let k = end + 1 + usize::from(matches!(b.get(end + 1), Some(b'+' | b'-')));
        if b.get(k).is_some_and(u8::is_ascii_digit) {
            end = digits(k);
        }
    }
    let v: f64 = std::str::from_utf8(&b[i..end]).ok()?.parse().ok()?;
    Some((v, end - i))
}

pub(crate) fn parse_val(s: &str) -> Val {
    let t = s.trim();
    if t.eq_ignore_ascii_case("currentcolor") || t.contains("url(") {
        return Val::Str(t.to_string());
    }
    if t.starts_with(|c: char| c.is_ascii_alphabetic() || c == '#') {
        if let Some(c) = starfish_css::parse_color(t) {
            let ch = |v: u8| v as f64;
            return Val::Color([ch(c.r), ch(c.g), ch(c.b), ch(c.a) / 255.0]);
        }
    }
    if t.contains('#') {
        return Val::Str(t.to_string());
    }
    let b = t.as_bytes();
    let (mut nums, mut text, mut start, mut i) = (Vec::new(), Vec::new(), 0, 0);
    while i < b.len() {
        let Some((mut v, len)) = number_at(b, i) else {
            i += 1;
            continue;
        };
        text.push(t[start..i].to_string());
        i += len;
        for (unit, scale) in UNITS {
            let after = b.get(i + unit.len()).is_some_and(u8::is_ascii_alphabetic);
            if t[i..].starts_with(unit) && !after {
                v *= scale;
                i += unit.len();
                break;
            }
        }
        nums.push(v);
        start = i;
    }
    text.push(t[start..].to_string());
    Val::Nums(nums, text)
}

impl Val {
    /// The empty string: a missing base value, read as zeros of the shape of
    /// the value it meets.
    fn blank(&self) -> bool {
        matches!(self, Val::Nums(n, t) if n.is_empty() && t.iter().all(|s| s.trim().is_empty()))
    }

    fn zero_like(&self) -> Val {
        match self {
            Val::Nums(n, t) => Val::Nums(vec![0.0; n.len()], t.clone()),
            Val::Color(_) => Val::Color([0.0; 4]),
            v => v.clone(),
        }
    }
}

/// Text without separators: two number templates match when these do.
fn shape(text: &[String]) -> Vec<String> {
    text.iter()
        .map(|s| {
            s.chars()
                .filter(|c| !c.is_whitespace() && *c != ',')
                .collect()
        })
        .collect()
}

pub(crate) fn interpolable(a: &Val, b: &Val) -> bool {
    match (a, b) {
        (Val::Color(_), Val::Color(_)) => true,
        (Val::Nums(x, tx), Val::Nums(y, ty)) => {
            a.blank() || b.blank() || (x.len() == y.len() && shape(tx) == shape(ty))
        }
        _ => false,
    }
}

pub(crate) fn lerp(a: &Val, b: &Val, t: f64) -> Val {
    match (a, b) {
        _ if a.blank() && !b.blank() && interpolable(a, b) => lerp(&b.zero_like(), b, t),
        _ if b.blank() && !a.blank() && interpolable(a, b) => lerp(a, &a.zero_like(), t),
        (Val::Color(x), Val::Color(y)) => {
            Val::Color(std::array::from_fn(|i| x[i] + (y[i] - x[i]) * t))
        }
        (Val::Nums(x, tx), Val::Nums(y, _)) if interpolable(a, b) => Val::Nums(
            x.iter().zip(y).map(|(p, q)| p + (q - p) * t).collect(),
            tx.clone(),
        ),
        _ if t < 0.5 => a.clone(),
        _ => b.clone(),
    }
}

/// `a + b` (additive / accumulated animation); `b` where they don't add.
pub(crate) fn add(a: &Val, b: &Val) -> Val {
    match (a, b) {
        _ if a.blank() => b.clone(),
        (Val::Color(x), Val::Color(y)) => Val::Color(std::array::from_fn(|i| {
            let max = if i == 3 { 1.0 } else { 255.0 };
            (x[i] + y[i]).clamp(0.0, max)
        })),
        (Val::Nums(x, tx), Val::Nums(y, _)) if interpolable(a, b) && !b.blank() => {
            Val::Nums(x.iter().zip(y).map(|(p, q)| p + q).collect(), tx.clone())
        }
        _ if b.blank() => a.clone(),
        _ => b.clone(),
    }
}

fn scale(v: &Val, k: f64) -> Val {
    match v {
        Val::Color(c) => Val::Color([c[0] * k, c[1] * k, c[2] * k, c[3]]),
        Val::Nums(n, t) => Val::Nums(n.iter().map(|x| x * k).collect(), t.clone()),
        Val::Str(_) => v.clone(),
    }
}

/// The distance `calcMode="paced"` spaces values by.
fn dist(a: &Val, b: &Val) -> Option<f64> {
    match (a, b) {
        (Val::Color(x), Val::Color(y)) => {
            Some((0..3).map(|i| (y[i] - x[i]).powi(2)).sum::<f64>().sqrt())
        }
        (Val::Nums(x, _), Val::Nums(y, _)) if interpolable(a, b) && x.len() == y.len() => Some(
            x.iter()
                .zip(y)
                .map(|(p, q)| (q - p).powi(2))
                .sum::<f64>()
                .sqrt(),
        ),
        _ => None,
    }
}

fn fmt(v: f64) -> String {
    let r = (v * 1e4).round() / 1e4;
    format!("{}", if r == 0.0 { 0.0 } else { r })
}

impl std::fmt::Display for Val {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Val::Color(c) => {
                let ch = |v: f64| v.round().clamp(0.0, 255.0);
                let (r, g, b, a) = (ch(c[0]), ch(c[1]), ch(c[2]), c[3].clamp(0.0, 1.0));
                if a >= 1.0 {
                    write!(f, "rgb({r}, {g}, {b})")
                } else {
                    write!(f, "rgba({r}, {g}, {b}, {})", fmt(a))
                }
            }
            Val::Nums(n, t) => {
                for (i, x) in n.iter().enumerate() {
                    write!(f, "{}{}", t[i], fmt(*x))?;
                }
                write!(f, "{}", t.last().map_or("", String::as_str))
            }
            Val::Str(s) => write!(f, "{s}"),
        }
    }
}

// --- interpolation ---

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum CalcMode {
    Discrete,
    Linear,
    Paced,
    Spline,
}

/// The cubic Bézier timing curve `(0,0) (x1,y1) (x2,y2) (1,1)` at `x`.
pub(crate) fn bezier([x1, y1, x2, y2]: [f64; 4], x: f64) -> f64 {
    let c = |a: f64, b: f64, s: f64| {
        let r = 1.0 - s;
        3.0 * a * s * r * r + 3.0 * b * s * s * r + s * s * s
    };
    let (mut lo, mut hi) = (0.0, 1.0);
    for _ in 0..60 {
        let m = (lo + hi) / 2.0;
        if c(x1, x2, m) < x {
            lo = m;
        } else {
            hi = m;
        }
    }
    c(y1, y2, (lo + hi) / 2.0)
}

/// At simple progress `p`: the index of the value and the fraction towards
/// the next one. `dists` (between consecutive values) space `paced`.
pub(crate) fn segment(
    calc: CalcMode,
    n: usize,
    key_times: Option<&[f64]>,
    splines: &[[f64; 4]],
    dists: Option<&[f64]>,
    p: f64,
) -> (usize, f64) {
    if calc == CalcMode::Discrete {
        let i = match key_times {
            Some(kt) => kt.iter().rposition(|&k| k <= p).unwrap_or(0),
            None => (p * n as f64).floor() as usize,
        };
        return (i.min(n - 1), 0.0);
    }
    if n < 2 {
        return (0, 0.0);
    }
    let even = || {
        (0..n)
            .map(|i| i as f64 / (n - 1) as f64)
            .collect::<Vec<_>>()
    };
    let times = match (calc, dists, key_times) {
        (CalcMode::Paced, Some(d), _) if d.iter().sum::<f64>() > 0.0 => {
            let total: f64 = d.iter().sum();
            let mut acc = 0.0;
            std::iter::once(0.0)
                .chain(d.iter().map(|x| {
                    acc += x;
                    acc / total
                }))
                .collect()
        }
        (CalcMode::Paced, ..) => even(),
        (_, _, Some(kt)) => kt.to_vec(),
        _ => even(),
    };
    let i = (0..n - 1).rfind(|&i| times[i] <= p).unwrap_or(0);
    let span = times[i + 1] - times[i];
    let f = if span > 0.0 {
        ((p - times[i]) / span).clamp(0.0, 1.0)
    } else {
        1.0
    };
    match (calc, splines.get(i)) {
        (CalcMode::Spline, Some(s)) => (i, bezier(*s, f)),
        _ => (i, f),
    }
}

/// Whether `keyTimes` / `keySplines` fit `n` values (else the animation is
/// in error and has no effect).
fn lists_valid(calc: CalcMode, n: usize, kt: Option<&[f64]>, ks: &[[f64; 4]]) -> bool {
    if let Some(kt) = kt.filter(|_| calc != CalcMode::Paced) {
        let ends_ok = calc == CalcMode::Discrete || kt.last() == Some(&1.0);
        if kt.len() != n
            || kt.first() != Some(&0.0)
            || !ends_ok
            || kt.windows(2).any(|w| w[1] < w[0])
            || kt.iter().any(|k| !(0.0..=1.0).contains(k))
        {
            return false;
        }
    }
    calc != CalcMode::Spline
        || (ks.len() + 1 == n && ks.iter().flatten().all(|v| (0.0..=1.0).contains(v)))
}

/// A `;`-separated list (a trailing `;` is allowed).
fn split_list(v: &str) -> Vec<&str> {
    let mut items: Vec<&str> = v.split(';').map(str::trim).collect();
    if items.len() > 1 && items.last() == Some(&"") {
        items.pop();
    }
    items
}

fn parse_numbers(v: &str) -> Option<Vec<f64>> {
    v.split(|c: char| c.is_whitespace() || c == ',')
        .filter(|s| !s.is_empty())
        .map(|s| s.parse().ok().filter(|x: &f64| x.is_finite()))
        .collect()
}

// --- motion paths ---

/// A motion path flattened to line pieces, with its vertices and their
/// distance along the path.
#[derive(Debug, Clone, Default)]
pub(crate) struct MotionPath {
    segs: Vec<([f64; 2], [f64; 2])>,
    vertices: Vec<([f64; 2], f64)>,
}

impl MotionPath {
    pub(crate) fn new(ops: &[PathOp]) -> MotionPath {
        let mut mp = MotionPath::default();
        let (mut cur, mut start, mut len) = ([0.0; 2], [0.0; 2], 0.0);
        let p = |x: f32, y: f32| [x as f64, y as f64];
        let line = |mp: &mut MotionPath, a: [f64; 2], b: [f64; 2], len: &mut f64| {
            *len += ((b[0] - a[0]).powi(2) + (b[1] - a[1]).powi(2)).sqrt();
            mp.segs.push((a, b));
        };
        for op in ops {
            let end = match *op {
                PathOp::MoveTo(x, y) => {
                    start = p(x, y);
                    start
                }
                PathOp::LineTo(x, y) => {
                    line(&mut mp, cur, p(x, y), &mut len);
                    p(x, y)
                }
                PathOp::Close => {
                    line(&mut mp, cur, start, &mut len);
                    start
                }
                PathOp::QuadTo(..) | PathOp::CubicTo(..) => {
                    let (c1, c2, e) = match *op {
                        PathOp::QuadTo(cx, cy, x, y) => {
                            let (q, e) = (p(cx, cy), p(x, y));
                            let c1 = [
                                cur[0] + 2.0 / 3.0 * (q[0] - cur[0]),
                                cur[1] + 2.0 / 3.0 * (q[1] - cur[1]),
                            ];
                            let c2 = [
                                e[0] + 2.0 / 3.0 * (q[0] - e[0]),
                                e[1] + 2.0 / 3.0 * (q[1] - e[1]),
                            ];
                            (c1, c2, e)
                        }
                        PathOp::CubicTo(a, b, c, d, x, y) => (p(a, b), p(c, d), p(x, y)),
                        _ => unreachable!(),
                    };
                    let mut prev = cur;
                    for k in 1..=16 {
                        let s = k as f64 / 16.0;
                        let r = 1.0 - s;
                        let pt: [f64; 2] = std::array::from_fn(|i| {
                            r * r * r * cur[i]
                                + 3.0 * r * r * s * c1[i]
                                + 3.0 * r * s * s * c2[i]
                                + s * s * s * e[i]
                        });
                        line(&mut mp, prev, pt, &mut len);
                        prev = pt;
                    }
                    e
                }
            };
            mp.vertices.push((end, len));
            cur = end;
        }
        mp
    }

    pub(crate) fn length(&self) -> f64 {
        self.vertices.last().map_or(0.0, |v| v.1)
    }

    /// The point at `frac` of the length and the tangent angle (degrees).
    pub(crate) fn at(&self, frac: f64) -> ([f64; 2], f64) {
        let mut left = frac.clamp(0.0, 1.0) * self.length();
        let angle = |a: [f64; 2], b: [f64; 2]| (b[1] - a[1]).atan2(b[0] - a[0]).to_degrees();
        let mut last = None;
        for &(a, b) in &self.segs {
            let l = ((b[0] - a[0]).powi(2) + (b[1] - a[1]).powi(2)).sqrt();
            if l == 0.0 {
                continue;
            }
            if left <= l {
                let f = left / l;
                return (
                    [a[0] + (b[0] - a[0]) * f, a[1] + (b[1] - a[1]) * f],
                    angle(a, b),
                );
            }
            left -= l;
            last = Some((b, angle(a, b)));
        }
        last.unwrap_or_else(|| (self.vertices.first().map_or([0.0; 2], |v| v.0), 0.0))
    }
}

/// E160-M2: a length of a shape in user units: of its style, if there is one, which
/// has the attributes too.
fn number(doc: &Document, styled: Option<&StyledTree>, el: NodeId, name: &str) -> Option<f64> {
    match styled {
        Some(styled) => crate::display::attr_opt_f(doc, styled, el, name).map(f64::from),
        None => parse_numbers(attr(doc, el, name)?.trim_end_matches("px"))?.first().copied(),
    }
}

/// The outline of a basic shape (`<mpath>` may point at any of them) as path
/// data.
fn shape_path(doc: &Document, styled: Option<&StyledTree>, el: NodeId) -> Option<String> {
    let n = |name: &str| number(doc, styled, el, name).unwrap_or(0.0);
    Some(match doc.tag_name(el)? {
        "path" => match styled {
            Some(styled) => crate::display::path_data(doc, styled, el).to_string(),
            None => attr(doc, el, "d")?.to_string(),
        },
        "line" => format!("M{} {} L{} {}", n("x1"), n("y1"), n("x2"), n("y2")),
        "rect" => format!(
            "M{} {} h{} v{} h{} z",
            n("x"),
            n("y"),
            n("width"),
            n("height"),
            -n("width")
        ),
        "circle" | "ellipse" => {
            let (cx, cy) = (n("cx"), n("cy"));
            let (rx, ry) = if doc.tag_name(el) == Some("circle") {
                (n("r"), n("r"))
            } else {
                let of = |name| number(doc, styled, el, name);
                (of("rx").or(of("ry")).unwrap_or(0.0), of("ry").or(of("rx")).unwrap_or(0.0))
            };
            format!(
                "M{} {cy} A{rx} {ry} 0 1 1 {} {cy} A{rx} {ry} 0 1 1 {} {cy} z",
                cx + rx,
                cx - rx,
                cx + rx
            )
        }
        tag @ ("polyline" | "polygon") => {
            let pts = attr(doc, el, "points")?;
            format!("M{pts}{}", if tag == "polygon" { " z" } else { "" })
        }
        _ => return None,
    })
}

/// E117-M4: the path of a basic shape or `<path>`, as `getTotalLength` /
/// `getPointAtLength` measure it.
#[cfg(feature = "js")]
pub(crate) fn outline(doc: &Document, styled: &StyledTree, el: NodeId) -> Option<MotionPath> {
    let ops = parse_path_data(&shape_path(doc, Some(styled), el)?);
    Some(MotionPath::new(&ops))
}

/// E117-M4: the user-space bounding box `[x, y, width, height]` of a basic
/// shape or `<path>` (curves by their extremes), as `getBBox` gives it.
#[cfg(feature = "js")]
pub(crate) fn shape_bbox(doc: &Document, styled: &StyledTree, el: NodeId) -> Option<[f64; 4]> {
    let n = |name: &str| number(doc, Some(styled), el, name).unwrap_or(0.0);
    match doc.tag_name(el)? {
        "rect" => return Some([n("x"), n("y"), n("width").max(0.0), n("height").max(0.0)]),
        "circle" => {
            let r = n("r").max(0.0);
            return Some([n("cx") - r, n("cy") - r, 2.0 * r, 2.0 * r]);
        }
        "ellipse" => {
            let of = |name| number(doc, Some(styled), el, name);
            let rx = of("rx").or(of("ry")).unwrap_or(0.0).max(0.0);
            let ry = of("ry").or(of("rx")).unwrap_or(0.0).max(0.0);
            return Some([n("cx") - rx, n("cy") - ry, 2.0 * rx, 2.0 * ry]);
        }
        _ => {}
    }
    let ops = parse_path_data(&shape_path(doc, Some(styled), el)?);
    let (mut lo, mut hi) = ([f64::INFINITY; 2], [f64::NEG_INFINITY; 2]);
    let mut acc = |p: [f64; 2]| {
        for i in 0..2 {
            lo[i] = lo[i].min(p[i]);
            hi[i] = hi[i].max(p[i]);
        }
    };
    let mut cur = [0.0; 2];
    let p = |x: f32, y: f32| [x as f64, y as f64];
    for op in &ops {
        cur = match *op {
            PathOp::MoveTo(x, y) | PathOp::LineTo(x, y) => p(x, y),
            PathOp::Close => cur,
            PathOp::QuadTo(cx, cy, x, y) => {
                let (q, e) = (p(cx, cy), p(x, y));
                let c1 = std::array::from_fn(|i| cur[i] + 2.0 / 3.0 * (q[i] - cur[i]));
                let c2 = std::array::from_fn(|i| e[i] + 2.0 / 3.0 * (q[i] - e[i]));
                cubic_extremes(cur, c1, c2, e, &mut acc);
                e
            }
            PathOp::CubicTo(a, b, c, d, x, y) => {
                let e = p(x, y);
                cubic_extremes(cur, p(a, b), p(c, d), e, &mut acc);
                e
            }
        };
        acc(cur);
    }
    (lo[0] <= hi[0]).then(|| [lo[0], lo[1], hi[0] - lo[0], hi[1] - lo[1]])
}

/// The points of a cubic where x or y turns (`acc` gets each).
#[cfg(feature = "js")]
fn cubic_extremes(
    p0: [f64; 2],
    p1: [f64; 2],
    p2: [f64; 2],
    p3: [f64; 2],
    acc: &mut impl FnMut([f64; 2]),
) {
    let at = |t: f64| -> [f64; 2] {
        let r = 1.0 - t;
        std::array::from_fn(|i| {
            r * r * r * p0[i] + 3.0 * r * r * t * p1[i] + 3.0 * r * t * t * p2[i] + t * t * t * p3[i]
        })
    };
    for i in 0..2 {
        // The derivative over 3: a t² + b t + c.
        let a = -p0[i] + 3.0 * p1[i] - 3.0 * p2[i] + p3[i];
        let b = 2.0 * (p0[i] - 2.0 * p1[i] + p2[i]);
        let c = p1[i] - p0[i];
        let roots = if a.abs() < 1e-12 {
            if b.abs() < 1e-12 { vec![] } else { vec![-c / b] }
        } else {
            let disc = b * b - 4.0 * a * c;
            if disc < 0.0 {
                vec![]
            } else {
                let s = disc.sqrt();
                vec![(-b + s) / (2.0 * a), (-b - s) / (2.0 * a)]
            }
        };
        for t in roots.into_iter().filter(|t| *t > 0.0 && *t < 1.0) {
            acc(at(t));
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Rotate {
    Angle(f64),
    Auto,
    AutoReverse,
}

/// What `<animateMotion>` moves along.
#[derive(Debug, Clone)]
enum MotionSrc {
    Path(MotionPath, Option<Vec<f64>>),
    /// `values` / `from` / `to` / `by` points, interpolated as values.
    Points,
}

// --- animations ---

/// One parsed animation element.
#[derive(Debug, Clone)]
struct Anim {
    kind: Kind,
    target: NodeId,
    name: String,
    css: bool,
    timing: Timing,
    /// The value list; `None` is the underlying value (`to` animation).
    values: Vec<Option<Val>>,
    /// `<set to>`, verbatim.
    set_to: String,
    calc: CalcMode,
    key_times: Option<Vec<f64>>,
    key_splines: Vec<[f64; 4]>,
    additive: bool,
    accumulate: bool,
    /// `animateTransform type`.
    ttype: String,
    motion: Option<(MotionSrc, Rotate)>,
}

/// `animateTransform` arguments of `type`, defaults filled in.
fn transform_args(ttype: &str, v: &str) -> Option<Val> {
    let n = parse_numbers(v)?;
    let a = |i: usize, d: f64| n.get(i).copied().unwrap_or(d);
    let args = match ttype {
        "translate" => vec![*n.first()?, a(1, 0.0)],
        "scale" => vec![*n.first()?, a(1, *n.first()?)],
        "rotate" => vec![*n.first()?, a(1, 0.0), a(2, 0.0)],
        "skewX" | "skewY" => vec![*n.first()?],
        _ => return None,
    };
    let mut text = vec![String::new()];
    text.extend((1..args.len()).map(|_| " ".to_string()));
    text.push(String::new());
    Some(Val::Nums(args, text))
}

fn identity_args(ttype: &str) -> Val {
    transform_args(ttype, if ttype == "scale" { "1" } else { "0" })
        .unwrap_or(Val::Str(String::new()))
}

fn parse_anim(doc: &Document, ids: &HashMap<&str, NodeId>, el: NodeId) -> Option<Anim> {
    let kind = anim_kind(doc.tag_name(el)?)?;
    let a = |n: &str| attr(doc, el, n).map(str::trim);
    let target = match a("href").or_else(|| a("xlink:href")) {
        Some(h) => *ids.get(h.strip_prefix('#')?)?,
        None => doc.parent(el).filter(|&p| doc.tag_name(p).is_some())?,
    };
    let name = match kind {
        Kind::Motion => "transform",
        Kind::Transform => a("attributeName").unwrap_or("transform"),
        _ => a("attributeName").filter(|n| !n.is_empty())?,
    }
    .to_string();
    let css = kind != Kind::Transform
        && kind != Kind::Motion
        && a("attributeType") != Some("XML")
        && CSS_PROPS.contains(&name.as_str());
    let calc = match (kind, a("calcMode")) {
        (Kind::Set, _) => CalcMode::Discrete,
        (_, Some("discrete")) => CalcMode::Discrete,
        (_, Some("paced")) => CalcMode::Paced,
        (_, Some("spline")) => CalcMode::Spline,
        (_, Some("linear")) => CalcMode::Linear,
        (Kind::Motion, _) => CalcMode::Paced,
        _ => CalcMode::Linear,
    };
    let key_times = match a("keyTimes") {
        Some(v) => Some(
            split_list(v)
                .into_iter()
                .map(|k| k.parse().ok())
                .collect::<Option<Vec<f64>>>()?,
        ),
        None => None,
    };
    let key_splines = match a("keySplines") {
        Some(v) if calc == CalcMode::Spline => split_list(v)
            .into_iter()
            .map(|s| parse_numbers(s)?.try_into().ok())
            .collect::<Option<Vec<[f64; 4]>>>()?,
        _ => Vec::new(),
    };
    let ttype = a("type").unwrap_or("translate").to_string();
    let parse = |v: &str| match kind {
        Kind::Transform => transform_args(&ttype, v),
        _ => Some(parse_val(v)),
    };
    let zero = |by: &Val| match kind {
        Kind::Transform => identity_args(&ttype),
        _ => by.zero_like(),
    };
    let mut additive = a("additive") == Some("sum");
    let mut accumulate = a("accumulate") == Some("sum");
    let mut values = Vec::new();
    let (from, to, by) = (a("from"), a("to"), a("by"));
    if kind == Kind::Set {
        to?;
    } else if let Some(v) = a("values") {
        values = split_list(v)
            .into_iter()
            .map(|v| parse(v).map(Some))
            .collect::<Option<_>>()?;
    } else {
        match (from, to, by) {
            (Some(f), Some(t), _) => values = vec![Some(parse(f)?), Some(parse(t)?)],
            (Some(f), None, Some(b)) => {
                let f = parse(f)?;
                let sum = add(&f, &parse(b)?);
                values = vec![Some(f), Some(sum)];
            }
            (None, Some(t), _) => {
                values = vec![None, Some(parse(t)?)];
                (additive, accumulate) = (false, false);
            }
            (None, None, Some(b)) => {
                let b = parse(b)?;
                values = vec![Some(zero(&b)), Some(b)];
                additive = true;
            }
            _ if kind != Kind::Motion => return None,
            _ => {}
        }
    }
    let motion = (kind == Kind::Motion).then(|| {
        let rotate = match a("rotate") {
            Some("auto") => Rotate::Auto,
            Some("auto-reverse") => Rotate::AutoReverse,
            Some(v) => Rotate::Angle(v.trim_end_matches("deg").trim().parse().unwrap_or(0.0)),
            None => Rotate::Angle(0.0),
        };
        let mpath = doc
            .children(el)
            .into_iter()
            .find(|&c| {
                doc.tag_name(c)
                    .is_some_and(|t| t.eq_ignore_ascii_case("mpath"))
            })
            .and_then(|m| attr(doc, m, "href").or_else(|| attr(doc, m, "xlink:href")))
            .and_then(|h| ids.get(h.trim().strip_prefix('#')?))
            .and_then(|&p| shape_path(doc, None, p));
        let d = mpath.or_else(|| a("path").map(str::to_string));
        let src = match d {
            Some(d) => {
                let key_points = a("keyPoints").map(|v| {
                    split_list(v)
                        .into_iter()
                        .map(|k| k.parse().ok())
                        .collect::<Option<Vec<f64>>>()
                });
                MotionSrc::Path(MotionPath::new(&parse_path_data(&d)), key_points.flatten())
            }
            None => MotionSrc::Points,
        };
        (src, rotate)
    });
    if matches!(motion, Some((MotionSrc::Points, _))) && values.is_empty() {
        return None;
    }
    // The number of values the timing lists must fit.
    let n = match &motion {
        Some((MotionSrc::Path(_, Some(kp)), _)) => {
            if kp.iter().any(|k| !(0.0..=1.0).contains(k)) {
                return None;
            }
            kp.len()
        }
        Some((MotionSrc::Path(mp, None), _)) if calc == CalcMode::Discrete => mp.vertices.len(),
        Some((MotionSrc::Path(..), _)) => key_times.as_ref().map_or(2, Vec::len),
        _ if kind == Kind::Set => 1,
        _ => values.len(),
    };
    if n == 0 || !lists_valid(calc, n, key_times.as_deref(), &key_splines) {
        return None;
    }
    Some(Anim {
        kind,
        target,
        name,
        css,
        timing: timing(doc, ids, el, 0),
        values,
        set_to: to.unwrap_or("").to_string(),
        calc,
        key_times,
        key_splines,
        additive,
        accumulate,
        ttype,
        motion,
    })
}

impl Anim {
    /// The value-list function at (iteration, simple progress) over `under`,
    /// and the segment it fell in.
    fn value(&self, under: &Val, iter: u32, p: f64, additive: bool) -> (Val, usize) {
        let vals: Vec<Val> = self
            .values
            .iter()
            .map(|v| v.clone().unwrap_or_else(|| under.clone()))
            .collect();
        let n = vals.len();
        let mut calc = self.calc;
        if vals.windows(2).any(|w| !interpolable(&w[0], &w[1])) {
            calc = CalcMode::Discrete;
        }
        let dists = (calc == CalcMode::Paced)
            .then(|| {
                vals.windows(2)
                    .map(|w| dist(&w[0], &w[1]))
                    .collect::<Option<Vec<_>>>()
            })
            .flatten();
        let kt = self.key_times.as_deref();
        let (i, f) = segment(calc, n, kt, &self.key_splines, dists.as_deref(), p);
        let mut v = match vals.get(i + 1) {
            Some(next) => lerp(&vals[i], next, f),
            None => vals[i].clone(),
        };
        if self.accumulate && iter > 0 {
            v = add(&scale(&vals[n - 1], iter as f64), &v);
        }
        if additive {
            v = add(under, &v);
        }
        (v, i)
    }

    /// This animation's value over the `under` value.
    fn apply(&self, under: &str, iter: u32, p: f64) -> String {
        match self.kind {
            Kind::Set => self.set_to.clone(),
            Kind::Animate => self
                .value(&parse_val(under), iter, p, self.additive)
                .0
                .to_string(),
            Kind::Transform => {
                // `additive="sum"` post-multiplies the underlying transform.
                let (v, _) = self.value(&identity_args(&self.ttype), iter, p, false);
                let f = format!("{}({v})", self.ttype);
                match under.trim() {
                    u if self.additive && !u.is_empty() => format!("{u} {f}"),
                    _ => f,
                }
            }
            Kind::Motion => self.motion_transform(iter, p),
        }
    }

    /// `<animateMotion>`: the supplemental transform at (iteration, progress).
    fn motion_transform(&self, iter: u32, p: f64) -> String {
        let Some((src, rotate)) = &self.motion else {
            return String::new();
        };
        let kt = self.key_times.as_deref();
        let ks = &self.key_splines;
        let ((mut x, mut y), tangent) = match src {
            MotionSrc::Path(mp, kp) => {
                let ((pt, ang), end) = match kp {
                    Some(kp) => {
                        let calc = if self.calc == CalcMode::Paced {
                            CalcMode::Linear
                        } else {
                            self.calc
                        };
                        let (i, f) = segment(calc, kp.len(), kt, ks, None, p);
                        let frac = kp[i] + kp.get(i + 1).map_or(0.0, |n| (n - kp[i]) * f);
                        (mp.at(frac), mp.at(1.0).0)
                    }
                    None if self.calc == CalcMode::Discrete => {
                        let (i, _) = segment(self.calc, mp.vertices.len(), kt, ks, None, p);
                        let (v, d) = mp.vertices[i];
                        let len = mp.length();
                        (
                            (v, mp.at(if len > 0.0 { d / len } else { 0.0 }).1),
                            mp.at(1.0).0,
                        )
                    }
                    // shortcut: without keyPoints, `linear` moves by length like
                    // `paced` and keyTimes are ignored; time each path segment
                    // if a page relies on it.
                    None => {
                        let (_, f) = segment(self.calc, 2, None, ks, None, p);
                        (mp.at(f), mp.at(1.0).0)
                    }
                };
                let k = if self.accumulate { iter as f64 } else { 0.0 };
                ((pt[0] + k * end[0], pt[1] + k * end[1]), ang)
            }
            MotionSrc::Points => {
                let zero = parse_val("0 0");
                let (v, i) = self.value(&zero, iter, p, self.additive);
                let point = |v: &Val| match v {
                    Val::Nums(n, _) if n.len() >= 2 => (n[0], n[1]),
                    _ => (0.0, 0.0),
                };
                let vals: Vec<(f64, f64)> = self
                    .values
                    .iter()
                    .map(|v| point(v.as_ref().unwrap_or(&zero)))
                    .collect();
                let (a, b) = match (vals.get(i), vals.get(i + 1)) {
                    (Some(a), Some(b)) => (*a, *b),
                    _ if vals.len() >= 2 => (vals[vals.len() - 2], vals[vals.len() - 1]),
                    _ => ((0.0, 0.0), (0.0, 0.0)),
                };
                (point(&v), (b.1 - a.1).atan2(b.0 - a.0).to_degrees())
            }
        };
        let angle = match rotate {
            Rotate::Angle(a) => *a,
            Rotate::Auto => tangent,
            Rotate::AutoReverse => tangent + 180.0,
        };
        (x, y) = (
            if x == 0.0 { 0.0 } else { x },
            if y == 0.0 { 0.0 } else { y },
        );
        match angle {
            0.0 => format!("translate({}, {})", fmt(x), fmt(y)),
            a => format!("translate({}, {}) rotate({})", fmt(x), fmt(y), fmt(a)),
        }
    }
}

/// The base (unanimated) value: the inline style's for a CSS property, else
/// the attribute's.
// shortcut: the base value is the DOM's (inline style / attribute), not the
// cascaded one, so a `to` / additive animation over a stylesheet `fill`
// starts from the attribute (or the initial value); read the computed style
// if pages rely on it.
fn base_value(doc: &Document, target: NodeId, name: &str, css: bool) -> String {
    let inline = css
        .then(|| style_prop(doc.get_attribute(target, "style")?, name))
        .flatten();
    inline
        .or_else(|| attr(doc, target, name).map(str::to_string))
        .unwrap_or_else(|| {
            let one = [
                "opacity",
                "fill-opacity",
                "stroke-opacity",
                "stop-opacity",
                "flood-opacity",
                "stroke-width",
            ];
            match name {
                "display" => "inline", // E137-M5
                _ if one.contains(&name) => "1",
                _ => "",
            }
            .to_string()
        })
}

/// The last `name: value` declaration of an inline style.
fn style_prop(style: &str, name: &str) -> Option<String> {
    style
        .split(';')
        .filter_map(|d| d.split_once(':'))
        .rfind(|(k, _)| k.trim().eq_ignore_ascii_case(name))
        .map(|(_, v)| v.trim().to_string())
}

/// Every animated value at document time `t` (seconds), in the order to
/// apply them; `None` when the document has no animation element.
pub(crate) fn sample(doc: &Document, t: f32) -> Option<Vec<Sampled>> {
    let (ids, els) = walk(doc);
    if els.is_empty() {
        return None;
    }
    let t = t as f64;
    // Per (target, attribute): the active animations as (begin, document
    // order, animation, iteration, progress).
    type Active = Vec<(f64, usize, Anim, u32, f64)>;
    let mut groups: Vec<((NodeId, String), Active)> = Vec::new();
    for (order, &el) in els.iter().enumerate() {
        let Some(anim) = parse_anim(doc, &ids, el) else {
            continue;
        };
        let Some((b, iter, p)) = anim.timing.at(t) else {
            continue;
        };
        let key = (
            anim.target,
            if anim.kind == Kind::Motion {
                "\0motion".into()
            } else {
                anim.name.clone()
            },
        );
        match groups.iter_mut().find(|g| g.0 == key) {
            Some(g) => g.1.push((b, order, anim, iter, p)),
            None => groups.push((key, vec![(b, order, anim, iter, p)])),
        }
    }
    let mut out: Vec<Sampled> = Vec::new();
    let mut motions = Vec::new();
    for ((target, name), mut active) in groups {
        // Sandwich order: a later begin, then a later element, has priority.
        active.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
        if name == "\0motion" {
            // shortcut: the highest-priority motion wins; `additive="sum"`
            // between several animateMotions is not summed.
            let (_, _, anim, iter, p) = active.last().expect("a group is never empty");
            motions.push((target, anim.motion_transform(*iter, *p)));
            continue;
        }
        let css = active[0].2.css;
        let mut value = base_value(doc, target, &name, css);
        for (_, _, anim, iter, p) in &active {
            value = anim.apply(&value, *iter, *p);
        }
        if !value.trim().is_empty() {
            out.push(Sampled {
                target,
                name,
                value,
                css,
            });
        }
    }
    // The motion transform applies on top of the (animated) `transform`.
    for (target, motion) in motions {
        let transform = out
            .iter_mut()
            .find(|s| s.target == target && s.name == "transform" && !s.css);
        match transform {
            Some(s) => s.value = format!("{motion} {}", s.value),
            None => {
                let base = attr(doc, target, "transform").unwrap_or("").trim();
                let value = if base.is_empty() {
                    motion
                } else {
                    format!("{motion} {base}")
                };
                out.push(Sampled {
                    target,
                    name: "transform".into(),
                    value,
                    css: false,
                });
            }
        }
    }
    Some(out)
}

/// Write `values` into `doc`: attributes as attributes, CSS properties as the
/// last declaration of the inline `style`.
pub(crate) fn apply(doc: &mut Document, values: &[Sampled]) {
    for s in values {
        if s.css {
            let style = doc.get_attribute(s.target, "style").unwrap_or("");
            let mut decls: Vec<String> = style
                .split(';')
                .map(str::trim)
                .filter(|d| !d.is_empty())
                .map(str::to_string)
                .collect();
            decls.push(format!("{}:{}", s.name, s.value));
            doc.set_attribute_raw(s.target, "style", &decls.join(";"));
        } else {
            doc.set_attribute_raw(s.target, &s.name, &s.value);
        }
    }
}

#[cfg(test)]
mod e100_tests {
    use super::*;

    fn close(a: f64, b: f64) -> bool {
        (a - b).abs() < 1e-6
    }

    /// E137-M5: `display` is `inline` before a `to` animation's half.
    #[test]
    fn display_animates_from_inline() {
        let doc = starfish_html::parse(
            "<svg><rect><animate attributeName=display to=none dur=4s /></rect></svg>",
        );
        let at = |t| sample(&doc, t).unwrap()[0].value.clone();
        assert_eq!((at(1.0), at(3.0)), ("inline".into(), "none".into()));
    }

    #[test]
    fn clock_values() {
        assert_eq!(parse_clock("2s"), Some(2.0));
        assert_eq!(parse_clock(" 2.5 "), Some(2.5));
        assert_eq!(parse_clock("500ms"), Some(0.5));
        assert_eq!(parse_clock("1.5min"), Some(90.0));
        assert_eq!(parse_clock("1h"), Some(3600.0));
        assert_eq!(parse_clock("01:02:03.5"), Some(3723.5));
        assert_eq!(parse_clock("02:30"), Some(150.0));
        assert_eq!(parse_clock("2:30"), None);
        assert_eq!(parse_clock("1e3"), None);
        assert_eq!(parse_clock("s"), None);
        assert_eq!(parse_offset("-1s"), Some(-1.0));
        assert_eq!(parse_offset("+ 1s"), Some(1.0));
        assert_eq!(parse_syncbase("a.begin"), Some(("a".into(), false, 0.0)));
        assert_eq!(
            parse_syncbase("x-1.end + 2s"),
            Some(("x-1".into(), true, 2.0))
        );
        assert_eq!(
            parse_syncbase("a\\.b.begin-1s"),
            Some(("a.b".into(), false, -1.0))
        );
        assert_eq!(parse_syncbase("a.click"), None);
    }

    fn tm(f: impl FnOnce(&mut Timing)) -> Timing {
        let mut t = Timing {
            dur: Some(2.0),
            ..Timing::default()
        };
        f(&mut t);
        t
    }

    #[test]
    fn timing_begin_dur_fill() {
        let t = tm(|t| t.begins = vec![1.0]);
        assert_eq!(t.at(0.5), None); // not begun
        assert_eq!(t.at(2.0), Some((1.0, 0, 0.5)));
        assert_eq!(t.at(3.0), None); // fill="remove" after the end
        let t = tm(|t| (t.begins, t.freeze) = (vec![1.0], true));
        assert_eq!(t.at(10.0), Some((1.0, 0, 1.0))); // frozen at the end
    }

    #[test]
    fn timing_repeat() {
        let t = tm(|t| (t.repeat_count, t.freeze) = (Some(2.5), true));
        assert_eq!(t.at(3.0), Some((0.0, 1, 0.5)));
        assert_eq!(t.at(9.0), Some((0.0, 2, 0.5))); // frozen mid-iteration
        let t = tm(|t| (t.repeat_count, t.freeze) = (Some(2.0), true));
        assert_eq!(t.at(9.0), Some((0.0, 1, 1.0))); // frozen on a boundary
        let t = tm(|t| t.repeat_count = Some(f64::INFINITY));
        assert_eq!(t.at(101.0), Some((0.0, 50, 0.5)));
        let t = tm(|t| t.repeat_dur = Some(3.0));
        assert_eq!(t.at(2.5).map(|s| s.1), Some(1));
        assert_eq!(t.at(3.5), None);
    }

    #[test]
    fn timing_end_min_max_restart() {
        let t = tm(|t| (t.ends, t.end_open) = (vec![1.0], false));
        assert!(t.at(0.5).is_some());
        assert_eq!(t.at(1.5), None);
        // An `end` without dur ends an indefinite simple duration.
        let t = tm(|t| (t.dur, t.ends, t.end_open) = (None, vec![3.0], false));
        assert_eq!(t.at(2.0), Some((0.0, 0, 0.0)));
        assert_eq!(t.at(3.0), None);
        let t = tm(|t| t.max = 1.0);
        assert_eq!(t.at(1.5), None);
        let t = tm(|t| t.min = 3.0);
        assert_eq!(t.at(2.5).map(|s| s.1), Some(1));
        // Several begins: `always` restarts, `whenNotActive` / `never` don't.
        let t = tm(|t| t.begins = vec![0.0, 1.0]);
        assert_eq!(t.at(1.5), Some((1.0, 0, 0.25)));
        let t = tm(|t| (t.begins, t.restart) = (vec![0.0, 1.0], Restart::WhenNotActive));
        assert_eq!(t.at(1.5), Some((0.0, 0, 0.75)));
        let t = tm(|t| (t.begins, t.restart) = (vec![0.0, 3.0], Restart::Never));
        assert_eq!(t.at(3.5), None);
        // A negative begin starts in the past.
        let t = tm(|t| t.begins = vec![-1.0]);
        assert_eq!(t.at(0.0), Some((-1.0, 0, 0.5)));
    }

    #[test]
    fn calc_modes_and_key_times() {
        // discrete: equal parts, or keyTimes.
        assert_eq!(
            segment(CalcMode::Discrete, 3, None, &[], None, 0.5),
            (1, 0.0)
        );
        assert_eq!(
            segment(CalcMode::Discrete, 3, None, &[], None, 1.0),
            (2, 0.0)
        );
        let kt = [0.0, 0.8, 0.9];
        assert_eq!(
            segment(CalcMode::Discrete, 3, Some(&kt), &[], None, 0.85),
            (1, 0.0)
        );
        // linear: evenly spaced, or keyTimes.
        assert_eq!(
            segment(CalcMode::Linear, 3, None, &[], None, 0.75),
            (1, 0.5)
        );
        let kt = [0.0, 0.2, 1.0];
        assert_eq!(
            segment(CalcMode::Linear, 3, Some(&kt), &[], None, 0.1),
            (0, 0.5)
        );
        assert_eq!(segment(CalcMode::Linear, 3, None, &[], None, 1.0), (1, 1.0));
        // paced: by distance (10 then 30).
        let (i, f) = segment(CalcMode::Paced, 3, None, &[], Some(&[10.0, 30.0]), 0.5);
        assert_eq!(i, 1);
        assert!(close(f, 1.0 / 3.0));
        // spline: ease-in-out is symmetric and slow at the ends.
        let s = [[0.42, 0.0, 0.58, 1.0]];
        let (_, f) = segment(CalcMode::Spline, 2, None, &s, None, 0.5);
        assert!(close(f, 0.5));
        let (_, f) = segment(CalcMode::Spline, 2, None, &s, None, 0.1);
        assert!(f < 0.05, "{f}");
        assert!(close(bezier([0.0, 0.0, 1.0, 1.0], 0.3), 0.3));
        // Invalid lists put the animation in error.
        assert!(!lists_valid(CalcMode::Linear, 3, Some(&[0.0, 0.5]), &[]));
        assert!(!lists_valid(CalcMode::Linear, 2, Some(&[0.0, 0.5]), &[]));
        assert!(lists_valid(CalcMode::Discrete, 2, Some(&[0.0, 0.5]), &[]));
        assert!(!lists_valid(
            CalcMode::Spline,
            3,
            None,
            &[[0.0, 0.0, 1.0, 1.0]]
        ));
        assert!(!lists_valid(
            CalcMode::Spline,
            2,
            None,
            &[[0.0, 0.0, 1.5, 1.0]]
        ));
    }

    #[test]
    fn value_interpolation() {
        let s = |a: &str, b: &str, t: f64| lerp(&parse_val(a), &parse_val(b), t).to_string();
        assert_eq!(s("0", "100", 0.25), "25");
        assert_eq!(s("1in", "48px", 0.5), "72");
        assert_eq!(s("10%", "20%", 0.5), "15%");
        assert_eq!(s("10%", "20px", 0.4), "10%"); // different units: discrete
        assert_eq!(s("red", "blue", 0.5), "rgb(128, 0, 128)");
        assert_eq!(s("0,0 10,0 10,10", "0,0 20,0 20,20", 0.5), "0,0 15,0 15,15");
        assert_eq!(s("0 0 100 100", "0 0 50 50", 0.5), "0 0 75 75");
        // Path data with the same command structure, whatever the separators.
        assert_eq!(s("M0 0 L10 10", "M 10,10 L 30,30", 0.5), "M5 5 L20 20");
        assert_eq!(
            s("M0 0 L10 10", "M0 0 C1 1 2 2 3 3", 0.6),
            "M0 0 C1 1 2 2 3 3"
        );
        assert_eq!(s("M0-5", "M10-15", 0.5), "M5-10");
        assert_eq!(s("inline", "none", 0.49), "inline");
        assert_eq!(s("url(#a1)", "url(#a2)", 0.4), "url(#a1)");
        // A missing base is zero.
        assert_eq!(s("", "10", 0.5), "5");
        assert_eq!(add(&parse_val("10"), &parse_val("5")).to_string(), "15");
        assert_eq!(
            add(&parse_val("red"), &parse_val("rgb(0,128,0)")).to_string(),
            "rgb(255, 128, 0)"
        );
    }

    fn page(svg: &str) -> Document {
        starfish_html::parse(&format!("<svg>{svg}</svg>"))
    }

    fn at(doc: &Document, t: f32) -> Vec<(String, String)> {
        sample(doc, t)
            .unwrap()
            .into_iter()
            .map(|s| (s.name, s.value))
            .collect()
    }

    fn one(doc: &Document, t: f32) -> String {
        at(doc, t)
            .into_iter()
            .next()
            .map(|s| s.1)
            .unwrap_or_default()
    }

    #[test]
    fn animate_attribute_from_to() {
        let doc = page(
            r#"<rect x="0"><animate attributeName="x" from="0" to="100" dur="2s" fill="freeze"/></rect>"#,
        );
        assert_eq!(one(&doc, 0.0), "0");
        assert_eq!(one(&doc, 1.0), "50");
        assert_eq!(one(&doc, 5.0), "100");
        assert_eq!(sample(&page("<rect/>"), 1.0), None);
    }

    #[test]
    fn values_key_times_calc_modes() {
        let v = r#"values="0;10;100" dur="1s""#;
        let doc = page(&format!(
            r#"<rect><animate attributeName="x" {v} keyTimes="0;0.5;1"/></rect>"#
        ));
        assert_eq!(one(&doc, 0.75), "55");
        let doc = page(&format!(
            r#"<rect><animate attributeName="x" {v} calcMode="discrete"/></rect>"#
        ));
        assert_eq!(one(&doc, 0.5), "10");
        let doc = page(&format!(
            r#"<rect><animate attributeName="x" {v} calcMode="paced"/></rect>"#
        ));
        assert_eq!(one(&doc, 0.5), "50");
        let doc = page(
            r#"<rect><animate attributeName="x" from="0" to="100" dur="1s" calcMode="spline" keySplines="0 0 1 1"/></rect>"#,
        );
        assert_eq!(one(&doc, 0.3), "30");
        // A keyTimes list that doesn't fit is an error: no effect.
        let doc = page(&format!(
            r#"<rect><animate attributeName="x" {v} keyTimes="0;1"/></rect>"#
        ));
        assert!(at(&doc, 0.5).is_empty());
    }

    #[test]
    fn additive_accumulate_by_to() {
        let doc = page(
            r#"<rect width="10"><animate attributeName="width" by="20" dur="1s" repeatCount="2" accumulate="sum"/></rect>"#,
        );
        assert_eq!(one(&doc, 0.5), "20"); // 10 + 10
        assert_eq!(one(&doc, 1.5), "40"); // 10 + 20 + 10
        let doc =
            page(r#"<rect width="10"><animate attributeName="width" to="30" dur="1s"/></rect>"#);
        assert_eq!(one(&doc, 0.5), "20");
        let doc = page(
            r#"<rect width="10"><animate attributeName="width" from="0" to="10" dur="1s" additive="sum"/></rect>"#,
        );
        assert_eq!(one(&doc, 0.5), "15");
        // Two animations of one attribute: the later begin wins.
        let doc = page(
            r#"<rect><animate attributeName="x" to="10" dur="1s" begin="0.5s" fill="freeze"/><animate attributeName="x" to="50" dur="1s" fill="freeze"/></rect>"#,
        );
        assert_eq!(one(&doc, 3.0), "10");
    }

    #[test]
    fn set_css_property_and_syncbase() {
        let doc = page(
            r#"<rect fill="red" style="stroke:blue"><set id="a" attributeName="fill" to="green" begin="1s" dur="1s"/><set attributeName="stroke" to="lime" begin="a.end"/></rect>"#,
        );
        assert!(at(&doc, 0.5).is_empty());
        assert_eq!(at(&doc, 1.5), vec![("fill".into(), "green".into())]);
        assert_eq!(at(&doc, 2.5), vec![("stroke".into(), "lime".into())]);
        let s = sample(&doc, 2.5).unwrap();
        assert!(s[0].css);
        let mut d = doc.clone();
        apply(&mut d, &s);
        let rect = d.parent(walk(&d).1[0]).unwrap();
        assert_eq!(
            d.get_attribute(rect, "style"),
            Some("stroke:blue;stroke:lime")
        );
        // A cycle stays unresolved.
        let doc = page(
            r#"<rect><set id="a" attributeName="x" to="1" begin="b.end"/><set id="b" attributeName="y" to="1" begin="a.end"/></rect>"#,
        );
        assert!(at(&doc, 1.0).is_empty());
    }

    #[test]
    fn animate_transform() {
        let doc = page(
            r#"<rect transform="scale(2)"><animateTransform attributeName="transform" type="rotate" from="0 5 5" to="90 5 5" dur="1s" additive="sum"/></rect>"#,
        );
        assert_eq!(one(&doc, 0.5), "scale(2) rotate(45 5 5)");
        let doc = page(
            r#"<rect transform="scale(2)"><animateTransform attributeName="transform" type="translate" values="0;10,20" dur="1s"/></rect>"#,
        );
        assert_eq!(one(&doc, 0.5), "translate(5 10)");
        let doc = page(
            r#"<rect><animateTransform attributeName="transform" type="scale" from="1" to="3" dur="1s"/></rect>"#,
        );
        assert_eq!(one(&doc, 0.5), "scale(2 2)");
    }

    #[test]
    fn animate_motion() {
        let doc = page(
            r#"<rect><animateMotion path="M0 0 L100 0 L100 100" dur="2s" rotate="auto"/></rect>"#,
        );
        assert_eq!(one(&doc, 0.5), "translate(50, 0)");
        assert_eq!(one(&doc, 1.5), "translate(100, 50) rotate(90)");
        let doc = page(
            r##"<path id="p" d="M0 0 H 100"/><rect transform="scale(2)"><animateMotion dur="1s" keyPoints="1;0" keyTimes="0;1" calcMode="linear"><mpath href="#p"/></animateMotion></rect>"##,
        );
        assert_eq!(one(&doc, 0.25), "translate(75, 0) scale(2)");
        let doc = page(r#"<rect><animateMotion values="0,0;30,40;30,0" dur="1s"/></rect>"#);
        assert_eq!(one(&doc, 0.5), "translate(27, 36)"); // paced: 45 of 50 + 40
        let doc = page(
            r##"<line id="l" x2="100"/><rect><animateMotion dur="4s"><mpath href="#l"/></animateMotion></rect>"##,
        );
        assert_eq!(one(&doc, 2.0), "translate(50, 0)");
    }
}
