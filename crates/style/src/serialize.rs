//! E108-M3: computed values as `getComputedStyle` gives them, in Chrome's form.
//!
//! [`PROPERTIES`] is Chrome's list of longhands, each with its value for an
//! element nobody styled; a property the engine does not compute answers that.
//! The sizes, margins and paddings of a box that layout made are its used
//! values ([`Used`]).

use crate::counters::ContentPart;
use crate::computed::*;
use crate::{LineName, ListPart, NamedLine};
use starfish_css::Rgba;
use std::fmt::Write;

/// What layout made of an element, for the values answered in used px.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Used {
    /// The content box.
    pub width: f32,
    pub height: f32,
    /// Top, right, bottom, left.
    pub margin: [f32; 4],
    /// E220-M2: which of them the `margin-trim` of a box around it took off.
    pub trimmed: [bool; 4],
    pub padding: [f32; 4],
    pub border: [f32; 4],
    /// `min-width: auto` stays `auto` (a flex or grid item, a box with an
    /// `aspect-ratio`).
    pub auto_min: bool,
    /// E148-M4: a part of lines, which has no box to be transformed.
    pub inline: bool,
    /// E227-M2: its insets, where it is absolutely positioned.
    pub inset: Option<[f32; 4]>,
}

impl Used {
    fn border_box(&self) -> (f32, f32) {
        let [t, r, b, l] = self.padding;
        let [bt, br, bb, bl] = self.border;
        (self.width + l + r + bl + br, self.height + t + b + bt + bb)
    }
}

/// The value of property `name` (a longhand or a shorthand) of an element
/// whose style is `c`; `None` for a name that is not a property.
pub fn value(c: &ComputedStyle, used: Option<&Used>, name: &str) -> Option<String> {
    if name.starts_with("--") {
        // One still with `var()` is in a cycle or names none: guaranteed-invalid.
        let v = c.custom_props.get(name).map_or_else(String::new, |v| components(v));
        return Some(if v.contains("var(") { String::new() } else { v });
    }
    if let Some(v) = longhand(c, used, name) {
        return Some(v);
    }
    shorthand(name, &|n| longhand(c, used, n).unwrap_or_default())
}

/// E228-M2: the custom properties with a value.
pub fn custom_names(c: &ComputedStyle) -> Vec<&str> {
    c.custom_props.names().filter(|n| value(c, None, n).is_some_and(|v| !v.is_empty())).collect()
}

/// A longhand's value: what the engine computes, or Chrome's initial one.
fn longhand(c: &ComputedStyle, used: Option<&Used>, name: &str) -> Option<String> {
    // E140-M8: a legacy name alias (CSS Text 3 §5.5); E200-M2: and CSS Box Alignment 3 §8.4.
    let of = match name {
        "word-wrap" => Some("overflow-wrap"),
        "grid-row-gap" => Some("row-gap"),
        "grid-column-gap" => Some("column-gap"),
        _ => None,
    };
    if let Some(of) = of {
        return longhand(c, used, of);
    }
    if let Some(physical) = physical(c, name) {
        return longhand(c, used, &physical);
    }
    // E200-M1: what the engine takes for another value that lays out the same.
    if let Some(v) = c.kept(name).filter(|_| crate::kept::is_own(name)) {
        return Some(v.into());
    }
    if let Some(v) = computed(c, used, name) {
        return Some(v);
    }
    // E139-M3: what the element declares; the inheriting is the painter's.
    if let Some(v) = c.svg_text(name).filter(|v| !matches!(v.as_str(), "inherit" | "initial")) {
        return Some(v);
    }
    // E200-M1
    if let Some(v) = c.kept(name) {
        return Some(v.into());
    }
    // Chrome lists these among the longhands; they are written from theirs.
    if name == "text-decoration" {
        // E216-M2: (`currentcolor` goes without saying.)
        let color = c.text_decoration_color.is_none().then_some("currentcolor");
        let of = |n: &str| match color {
            Some(c) if n == "text-decoration-color" => c.into(),
            _ => longhand(c, used, n).unwrap_or_default(),
        };
        return shorthand(name, &of);
    }
    if matches!(name, "font-variant" | "contain-intrinsic-size") {
        return shorthand(name, &|n| longhand(c, used, n).unwrap_or_default());
    }
    initial(name).map(str::to_string)
}

/// Chrome's value of `name` for an element nobody styled.
pub fn initial(name: &str) -> Option<&'static str> {
    PROPERTIES.iter().find(|p| p.0 == name).map(|p| p.1)
}

/// The side a logical one is in `c`'s writing mode: `[block-start, block-end,
/// inline-start, inline-end]`.
fn sides(c: &ComputedStyle) -> [&'static str; 4] {
    let vertical = c.writing_mode.is_vertical();
    let b = match (vertical, c.writing_mode.from_right()) {
        (false, _) => ["top", "bottom"],
        (true, false) => ["left", "right"],
        (true, true) => ["right", "left"],
    };
    let mut i = if vertical { ["top", "bottom"] } else { ["left", "right"] };
    if c.starts_far() {
        i.reverse();
    }
    [b[0], b[1], i[0], i[1]]
}

/// The physical longhand a logical `name` is, if it is one.
pub fn physical(c: &ComputedStyle, name: &str) -> Option<String> {
    if !name.contains("block") && !name.contains("inline") && !name.contains("start-") && !name.contains("end-") {
        return None;
    }
    let horizontal = c.writing_mode == WritingMode::HorizontalTb;
    let [bs, be, is, ie] = sides(c);
    // Corners: `border-start-end-radius` is block-start and inline-end.
    if let Some(corner) = name.strip_prefix("border-").and_then(|n| n.strip_suffix("-radius")) {
        let (b, i) = corner.split_once('-')?;
        let b = if b == "start" { bs } else if b == "end" { be } else { return None };
        let i = if i == "start" { is } else if i == "end" { ie } else { return None };
        let (v, h) = if matches!(b, "top" | "bottom") { (b, i) } else { (i, b) };
        return Some(format!("border-{v}-{h}-radius"));
    }
    let (w, h) = if horizontal { ("width", "height") } else { ("height", "width") };
    let (x, y) = if horizontal { ("x", "y") } else { ("y", "x") };
    let n = name
        .replace("block-size", h)
        .replace("inline-size", w)
        .replace("block-start", bs)
        .replace("block-end", be)
        .replace("inline-start", is)
        .replace("inline-end", ie);
    let n = match n.as_str() {
        "overflow-block" => format!("overflow-{y}"),
        "overflow-inline" => format!("overflow-{x}"),
        "overscroll-behavior-block" => format!("overscroll-behavior-{y}"),
        "overscroll-behavior-inline" => format!("overscroll-behavior-{x}"),
        n => n.strip_prefix("inset-").unwrap_or(n).to_string(),
    };
    (n != name && !n.contains("block") && !n.contains("inline")).then_some(n)
}

/// A number as Chrome writes it: six significant digits at most.
pub fn num(n: f32) -> String {
    if !n.is_finite() {
        return if n > 0.0 { "infinity".into() } else { "-infinity".into() };
    }
    // E200-M2: 6 digits are what these have too.
    let n = if n.abs() >= 1e21 { format!("{n:.5e}").parse().unwrap_or(n) } else { n };
    let digits = if n == 0.0 { 0 } else { (5 - n.abs().log10().floor() as i32).clamp(0, 6) as usize };
    let s = format!("{n:.digits$}");
    let s = if s.contains('.') { s.trim_end_matches('0').trim_end_matches('.') } else { &s };
    if s == "-0" { "0".into() } else { s.into() }
}

/// A custom property's value as written, near enough: its parts, spaced.
pub(crate) fn components(v: &[starfish_css::Component]) -> String {
    use starfish_css::Component as C;
    let mut out = String::new();
    for c in v {
        let part = match c {
            C::Keyword(k) | C::Raw(k) => k.clone(),
            C::Number(n) => num(*n),
            C::Dimension { value, unit } => num(*value) + unit,
            C::Color(c) => color(*c),
            C::Function { name, raw_args } => format!("{name}({raw_args})"),
            C::Comma => {
                out.push(',');
                continue;
            }
            C::Str(s) => quoted(s),
        };
        if !out.is_empty() {
            out.push(' ');
        }
        out += &part;
    }
    out
}

fn px(n: f32) -> String {
    num(n) + "px"
}

pub(crate) fn color(c: Rgba) -> String {
    starfish_css::serialize_rgba(c)
}

fn seconds(s: f32) -> String {
    num(s) + "s"
}

pub(crate) fn degrees(rad: f32) -> String {
    num(rad.to_degrees()) + "deg"
}

/// `FlexStart` → `flex-start`: the keyword of a value with no data, by its name.
fn keyword(v: &impl std::fmt::Debug) -> Option<String> {
    let name = format!("{v:?}");
    if !name.chars().all(|c| c.is_ascii_alphanumeric()) {
        return None;
    }
    let mut out = String::new();
    for (i, ch) in name.chars().enumerate() {
        if ch.is_ascii_uppercase() && i > 0 {
            out.push('-');
        }
        out.push(ch.to_ascii_lowercase());
    }
    // E132-M2: `SafeEnd` is two words.
    Some(out.replacen("safe-", "safe ", 1))
}

pub(crate) fn quoted(s: &str) -> String {
    format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\""))
}

pub(crate) fn url(s: &str) -> String {
    format!("url({})", quoted(s))
}

pub fn length(l: &Length) -> String {
    match l {
        Length::Px(n) => px(*n),
        Length::Percent(n) => num(*n) + "%",
        Length::Auto => "auto".into(),
        Length::Content(ContentSize::Min) => "min-content".into(),
        Length::Content(ContentSize::Max) => "max-content".into(),
        Length::Content(ContentSize::Fit) => "fit-content".into(),
        Length::Content(ContentSize::Stretch) => "stretch".into(),
        Length::Calc { px, percent } => calc(*px, *percent),
        Length::Math(m) => m.to_css_string(),
    }
}

fn calc(px: f32, percent: f32) -> String {
    let sign = if px < 0.0 { '-' } else { '+' };
    format!("calc({}% {sign} {})", num(percent), self::px(px.abs()))
}

fn length_pct(l: &LengthPct) -> String {
    match *l {
        LengthPct::Px(n) => px(n),
        LengthPct::Percent(n) => num(n) + "%",
        LengthPct::Calc { px, percent } => calc(px, percent),
    }
}

fn list<T>(items: &[T], none: &str, f: impl Fn(&T) -> String) -> String {
    if items.is_empty() {
        return none.into();
    }
    items.iter().map(f).collect::<Vec<_>>().join(", ")
}

fn easing(e: &Easing) -> String {
    match e {
        Easing::Linear => "linear".into(),
        Easing::CubicBezier(a, b, c, d) => match [*a, *b, *c, *d] {
            [0.25, 0.1, 0.25, 1.0] => "ease".into(),
            [0.42, 0.0, 1.0, 1.0] => "ease-in".into(),
            [0.0, 0.0, 0.58, 1.0] => "ease-out".into(),
            [0.42, 0.0, 0.58, 1.0] => "ease-in-out".into(),
            p => format!("cubic-bezier({})", p.map(num).join(", ")),
        },
        Easing::Steps(n, jump) => match jump {
            JumpTerm::End => format!("steps({n})"),
            JumpTerm::Start => format!("steps({n}, start)"),
            JumpTerm::Both => format!("steps({n}, jump-both)"),
            JumpTerm::None => format!("steps({n}, jump-none)"),
        },
        Easing::LinearPoints(points) => {
            let p: Vec<_> = points.iter().map(|(at, v)| format!("{} {}%", num(*v), num(at * 100.0))).collect();
            format!("linear({})", p.join(", "))
        }
    }
}

fn track(t: &TrackSize) -> String {
    let min_max = |m: &MinMaxSize| match *m {
        MinMaxSize::Px(n) => px(n),
        MinMaxSize::Percent(n) => num(n) + "%",
        MinMaxSize::Calc { px, percent } => calc(px, percent),
        MinMaxSize::Fr(n) => num(n) + "fr",
        MinMaxSize::Auto => "auto".into(),
        MinMaxSize::MinContent => "min-content".into(),
        MinMaxSize::MaxContent => "max-content".into(),
    };
    match t {
        TrackSize::Px(n) => px(*n),
        TrackSize::Percent(n) => num(*n) + "%",
        TrackSize::Calc { px, percent } => calc(*px, *percent),
        TrackSize::Fr(n) => num(*n) + "fr",
        TrackSize::Auto => "auto".into(),
        TrackSize::MinMax(a, b) => format!("minmax({}, {})", min_max(a), min_max(b)),
        TrackSize::FitContent(m) => format!("fit-content({})", min_max(m)), // E151-M4
        other => keyword(other).unwrap_or_else(|| "auto".into()),
    }
}

pub(crate) fn areas(rows: &[Vec<String>]) -> String {
    rows.iter().map(|row| quoted(&row.join(" "))).collect::<Vec<_>>().join(" ")
}

fn spaced(tracks: &[TrackSize], none: &str) -> String {
    if tracks.is_empty() {
        return none.into();
    }
    tracks.iter().map(track).collect::<Vec<_>>().join(" ")
}

/// `sizes` with the `names` at the line before each and after the last.
fn with_names(sizes: Vec<String>, names: &[(LineName, usize)]) -> String {
    let mut out = Vec::new();
    for i in 0..=sizes.len() {
        let here: Vec<_> = names.iter().filter(|n| n.1 == i).map(|n| n.0.name()).collect();
        if !here.is_empty() {
            out.push(format!("[{}]", here.join(" ")));
        }
        out.extend(sizes.get(i).cloned());
    }
    out.join(" ")
}

/// E201-M1: the tracks of a grid as they were laid out (CSS Grid 2 §7.2.6).
pub fn used_tracks(sizes: &[f32], names: &[(LineName, usize)], subgrid: bool) -> String {
    if subgrid {
        return format!("subgrid {}", line_sets(sizes.len() + 1, names).join(" "));
    }
    if sizes.is_empty() {
        return "none".into();
    }
    with_names(sizes.iter().map(|v| px(*v)).collect(), names)
}

/// The names at each of `n` lines, as after `subgrid`.
fn line_sets(n: usize, names: &[(LineName, usize)]) -> Vec<String> {
    let at = |i: usize| names.iter().filter(|n| n.1 == i).map(|n| n.0.name()).collect::<Vec<_>>().join(" ");
    (0..n).map(|i| format!("[{}]", at(i))).collect()
}

/// E201-M1: a track list as computed.
fn template(sizes: &[TrackSize], names: &[NamedLine], repeat: &Option<GridAutoRepeat>, subgrid: Option<&SubgridLines>) -> String {
    let of = |part: ListPart| names.iter().filter(|n| n.part == part).map(|n| (n.name, n.line)).collect::<Vec<_>>();
    let (before, after) = (of(ListPart::Before), of(ListPart::After));
    if let Some(lines) = subgrid {
        let Some((at, len)) = lines.repeat else {
            return ["subgrid".into()].into_iter().chain(line_sets(lines.sets, &before)).collect::<Vec<_>>().join(" ");
        };
        let shifted: Vec<_> = after.iter().map(|&(n, l)| (n, l - at)).collect();
        let repeated = format!("repeat(auto-fill, {})", line_sets(len, &of(ListPart::Repeat)).join(" "));
        let all = ["subgrid".into()].into_iter().chain(line_sets(at, &before)).chain([repeated]);
        return all.chain(line_sets(lines.sets - at, &shifted)).collect::<Vec<_>>().join(" ");
    }
    let texts = |t: &[TrackSize]| t.iter().map(track).collect::<Vec<_>>();
    let Some(r) = repeat else {
        return if sizes.is_empty() { "none".into() } else { with_names(texts(sizes), &before) };
    };
    let kind = if r.kind == AutoRepeatKind::AutoFit { "auto-fit" } else { "auto-fill" };
    let shifted: Vec<_> = after.iter().map(|&(n, l)| (n, l - r.at)).collect();
    let parts = [
        with_names(texts(&sizes[..r.at]), &before),
        format!("repeat({kind}, {})", with_names(texts(&r.tracks), &of(ListPart::Repeat))),
        with_names(texts(&sizes[r.at..]), &shifted),
    ];
    parts.into_iter().filter(|p| !p.is_empty()).collect::<Vec<_>>().join(" ")
}

pub(crate) fn placement(p: &GridPlacement) -> String {
    match p {
        GridPlacement::Auto => "auto".into(),
        GridPlacement::Line(n) => n.to_string(),
        GridPlacement::Span(n) => format!("span {n}"),
        GridPlacement::Named { name, nth, span } => {
            let mut s = if *span { "span ".to_string() } else { String::new() };
            if *nth != 0 {
                let _ = write!(s, "{nth} ");
            }
            s + &name.name()
        }
    }
}

fn filters(list_: &[FilterFn]) -> String {
    list(list_, "none", |f| match f {
        FilterFn::Blur(n) => format!("blur({})", px(*n)),
        FilterFn::Brightness(n) => format!("brightness({})", num(*n)),
        FilterFn::Contrast(n) => format!("contrast({})", num(*n)),
        FilterFn::Grayscale(n) => format!("grayscale({})", num(*n)),
        FilterFn::Sepia(n) => format!("sepia({})", num(*n)),
        FilterFn::Invert(n) => format!("invert({})", num(*n)),
        FilterFn::Saturate(n) => format!("saturate({})", num(*n)),
        FilterFn::HueRotate(n) => format!("hue-rotate({})", degrees(*n)),
        FilterFn::Opacity(n) => format!("opacity({})", num(*n)),
        FilterFn::DropShadow { dx, dy, blur, color: c } => {
            format!("drop-shadow({} {} {} {})", color(*c), px(*dx), px(*dy), px(*blur))
        }
        FilterFn::Url(u) => url(u),
    })
    .replace(", ", " ")
}

/// The transform as one `matrix()`, percentages of the border box `size`.
fn matrix(fns: &[TransformFn], size: (f32, f32)) -> String {
    if fns.is_empty() {
        return "none".into();
    }
    // E148-M1: in space.
    if fns.iter().any(|f| matches!(f, TransformFn::Space(_))) {
        let m = crate::matrix4(fns, size);
        return match crate::to_2d(&m) {
            Some(m) => format!("matrix({})", m.map(num).join(", ")),
            None => format!("matrix3d({})", m.map(|v| num(v as f32)).join(", ")),
        };
    }
    let mul = |a: [f32; 6], b: [f32; 6]| {
        [
            a[0] * b[0] + a[2] * b[1],
            a[1] * b[0] + a[3] * b[1],
            a[0] * b[2] + a[2] * b[3],
            a[1] * b[2] + a[3] * b[3],
            a[0] * b[4] + a[2] * b[5] + a[4],
            a[1] * b[4] + a[3] * b[5] + a[5],
        ]
    };
    const IDENTITY: [f32; 6] = [1.0, 0.0, 0.0, 1.0, 0.0, 0.0];
    let m = fns.iter().fold(IDENTITY, |m, f| {
        let n = match *f {
            TransformFn::Translate(x, y) => [1.0, 0.0, 0.0, 1.0, x.resolve(size.0), y.resolve(size.1)],
            TransformFn::Scale(x, y) => [x, 0.0, 0.0, y, 0.0, 0.0],
            TransformFn::Rotate(a) => [a.cos(), a.sin(), -a.sin(), a.cos(), 0.0, 0.0],
            TransformFn::Skew(x, y) => [1.0, y.tan(), x.tan(), 1.0, 0.0, 0.0],
            TransformFn::Matrix(m) => m,
            TransformFn::Space(_) => IDENTITY, // not here (above)
        };
        mul(m, n)
    });
    format!("matrix({})", m.map(num).join(", "))
}

fn bg_size(s: &BgSize) -> String {
    let axis = |a: &BgSizeAxis| match a {
        BgSizeAxis::Auto => "auto".to_string(),
        BgSizeAxis::Length(l) => length_pct(l),
    };
    match s {
        BgSize::Explicit(BgSizeAxis::Auto, BgSizeAxis::Auto) => "auto".into(),
        BgSize::Explicit(a, b) => format!("{} {}", axis(a), axis(b)),
        s => keyword(s).unwrap_or_default(),
    }
}

fn shadows(s: &[BoxShadow]) -> String {
    list(s, "none", |s| {
        let inset = if s.inset { " inset" } else { "" };
        format!("{} {} {} {} {}{inset}", color(s.color), px(s.offset_x), px(s.offset_y), px(s.blur), px(s.spread))
    })
}

/// What the engine computes for longhand `name`, or `None`.
fn computed(c: &ComputedStyle, used: Option<&Used>, name: &str) -> Option<String> {
    let side = |n: &str| ["top", "right", "bottom", "left"].iter().position(|s| *s == n);
    // E227-M1
    if let Some(v) = crate::anchor::text(c.anchor.as_deref(), name) {
        return Some(v);
    }
    if let Some(v) = used.and_then(|u| u.inset).zip(side(name)).map(|(inset, i)| inset[i]) {
        return Some(px(v));
    }
    // `border-top-width` and the like.
    if let Some(rest) = name.strip_prefix("border-") {
        if let Some((s, what)) = rest.split_once('-').and_then(|(s, w)| Some((side(s)?, w))) {
            let style = c.border_style[s];
            let width = [c.border_top_width, c.border_right_width, c.border_bottom_width, c.border_left_width][s];
            match what {
                "width" if matches!(style, BorderStyle::None | BorderStyle::Hidden) => return Some("0px".into()),
                "width" => return Some(px(used.map_or(width, |u| u.border[s]))),
                "style" => return keyword(&style),
                "color" => return Some(color(c.border_color[s])),
                _ => {}
            }
        }
    }
    let corner = ["border-top-left-radius", "border-top-right-radius", "border-bottom-right-radius", "border-bottom-left-radius"];
    if let Some(i) = corner.iter().position(|n| *n == name) {
        let one = |px_: f32, pct: f32| if pct != 0.0 && px_ != 0.0 { calc(px_, pct) } else if pct != 0.0 { num(pct) + "%" } else { px(px_) };
        let h = one(c.border_radius[i], c.border_radius_pct[i]);
        return Some(match &c.border_radius_v {
            Some(v) if one(v[0][i], v[1][i]) != h => format!("{h} {}", one(v[0][i], v[1][i])),
            _ => h,
        });
    }
    let box_side = |prefix: &str| name.strip_prefix(prefix).and_then(side);
    if let Some(s) = box_side("margin-") {
        let m = [&c.margin_top, &c.margin_right, &c.margin_bottom, &c.margin_left][s];
        // A length as it is (Chrome): not what an over-constrained box gives it.
        return Some(match (m, used) {
            (_, Some(u)) if u.trimmed[s] => px(0.0), // E220-M2
            (Length::Px(v), _) => px(*v),
            (_, Some(u)) => px(u.margin[s]),
            _ => length(m),
        });
    }
    if let Some(s) = box_side("padding-") {
        let p = [&c.padding_top, &c.padding_right, &c.padding_bottom, &c.padding_left][s];
        // shortcut: E122-M3 clamps a negative `calc(% - px)` padding here, not
        // in layout; clamp it where layout resolves it when one is drawn.
        return Some(used.map_or_else(|| length(p), |u| px(u.padding[s].max(0.0))));
    }
    let kw = |v: &dyn std::fmt::Debug| keyword(&v);
    // An inline box is not transformed: its origin is at 0 0, as Chrome says.
    let (w, h) = used.filter(|u| !u.inline).map_or((0.0, 0.0), Used::border_box);
    let origin = |o: &(LengthPct, LengthPct)| match used {
        Some(_) => format!("{} {}", px(o.0.resolve(w)), px(o.1.resolve(h))),
        None => format!("{} {}", length_pct(&o.0), length_pct(&o.1)),
    };
    let ws = c.white_space;
    let it = c.individual_transform.as_deref();
    // E139-M3: the lists declared without an image, too.
    let bare = match name.starts_with("background-") && c.background_layers.is_empty() {
        true => crate::properties::bare_background_layers(c),
        false => Vec::new(),
    };
    let layers = if bare.is_empty() { &c.background_layers } else { &bare };
    let layer = |f: &dyn Fn(&BackgroundLayer) -> String| -> Option<String> {
        (!layers.is_empty()).then(|| layers.iter().map(f).collect::<Vec<_>>().join(", "))
    };
    let mask = |f: &dyn Fn(&MaskLists) -> String| f(c.mask_lists.as_deref().unwrap_or(&MaskLists::default()));
    let border_image = c.border_image.as_deref();
    Some(match name {
        "display" if c.list_item && c.display == Display::Block => "list-item".into(),
        "display" if c.list_item && c.display == Display::FlowRoot => "flow-root list-item".into(),
        "display" if c.list_item && c.display == Display::Inline => "inline list-item".into(),
        "display" if c.list_item && c.display == Display::InlineBlock => "inline flow-root list-item".into(),
        // E125-M1: the legacy box, whichever display it lays out as.
        // (E218-M1: one that clamps its lines is none.)
        "display" if c.webkit_box && !matches!(c.display, Display::FlowRoot | Display::InlineBlock) => {
            let inline = c.display == Display::InlineFlex;
            (if inline { "-webkit-inline-box" } else { "-webkit-box" }).into()
        }
        "display" if c.grid_lanes && c.display == Display::InlineGrid => "inline-grid-lanes".into(),
        "display" if c.grid_lanes => "grid-lanes".into(),
        // E217-M1
        "display" if c.ruby.is_some() => {
            let name = RubyPart::NAMES.iter().find(|n| Some(n.2) == c.ruby)?;
            (if name.0 == "ruby" && c.display == Display::Block { "block ruby" } else { name.0 }).into()
        }
        "display" => kw(&c.display)?,
        "fit-tolerance" | "flow-tolerance" => match &c.fit_tolerance {
            FitTolerance::Normal => "normal".into(),
            FitTolerance::Infinite => "infinite".into(),
            FitTolerance::Within(l) => length_pct(l),
        },
        "grid-lanes-direction" => {
            let d = c.grid_lanes_direction;
            let mut out = String::from(d.rows.map_or("normal", |rows| if rows { "row" } else { "column" }));
            out += if d.fill_reverse { " fill-reverse" } else { "" };
            out += if d.track_reverse { " track-reverse" } else { "" };
            out
        }
        "grid-lanes-pack" => if c.grid_lanes_dense { "dense" } else { "normal" }.into(),
        "position" => kw(&c.position)?,
        "float" => kw(&c.float)?,
        "clear" => kw(&c.clear)?,
        "box-sizing" => kw(&c.box_sizing)?,
        "visibility" => kw(&c.visibility)?,
        "direction" => kw(&c.direction)?,
        "unicode-bidi" => kw(&c.unicode_bidi)?,
        "writing-mode" => kw(&c.writing_mode)?,
        "text-orientation" => kw(&c.text_orientation)?,
        "isolation" => kw(&c.isolation)?,
        "mix-blend-mode" => kw(&c.mix_blend_mode)?,
        "background-blend-mode" => list(&c.background_blend_mode, "normal", |m| keyword(m).unwrap_or_default()),
        "object-fit" if c.object_fit == ObjectFit::CoverScaleDown => "cover scale-down".into(),
        "object-fit" => kw(&c.object_fit)?,
        "object-position" => format!("{} {}", length_pct(&c.object_position.0), length_pct(&c.object_position.1)),
        "image-rendering" => kw(&c.image_rendering)?,
        "image-orientation" => if c.image_orientation_none { "none" } else { "from-image" }.into(),
        // E149-M2
        "font-style" => match c.font_extra(FONT_SLANT) {
            Some(deg) if deg != 14.0 => format!("oblique {}deg", num(deg)),
            _ => kw(&c.font_style)?,
        },
        "font-stretch" => format!("{}%", num(c.font_extra(FONT_STRETCH).unwrap_or(100.0))),
        "font-size-adjust" => match c.font_extra(SIZE_ADJUST) {
            Some(v) if v < 0.0 => "from-font".into(),
            Some(v) => num(v),
            None => "none".into(),
        },
        "font-optical-sizing" if c.font_extra(NO_OPTICAL_SIZE).is_some() => "none".into(),
        "font-synthesis-style" if c.font_extra(NO_OBLIQUE).is_some() => "none".into(),
        "font-synthesis-weight" if c.font_extra(NO_BOLD).is_some() => "none".into(),
        "font-synthesis-small-caps" if c.font_extra(NO_SMALL_CAPS).is_some() => "none".into(),
        "font-kerning" => kw(&c.font_kerning)?,
        "font-variant-caps" => kw(&c.font_variant_caps)?,
        "font-variant-ligatures" => match kw(&c.font_variant_ligatures)? {
            k if k == "normal" || k == "none" => k,
            k => k + "-ligatures",
        },
        "font-variant-numeric" => match kw(&c.font_variant_numeric)? {
            k if matches!(k.as_str(), "tabular" | "proportional" | "oldstyle" | "lining") => k + "-nums",
            k => k,
        },
        "font-variant-east-asian" if c.font_variant_east_asian == 0 => "normal".into(),
        "font-variant-east-asian" => {
            let on = |(i, e): (usize, &(&'static str, _))| {
                (c.font_variant_east_asian & 1 << i != 0).then_some(e.0)
            };
            let on = crate::computed::EAST_ASIAN.iter().enumerate().filter_map(on);
            on.collect::<Vec<_>>().join(" ")
        }
        "font-size" => px(c.font_size),
        "font-weight" => c.font_weight.0.to_string(),
        "font-family" if c.font_family.is_empty() => "\"Times New Roman\"".into(),
        "font-family" => c
            .font_family
            .iter()
            .map(|f| {
                let word = |c: char| c.is_ascii_alphanumeric() || c == '-' || c == '_' || !c.is_ascii();
                if f.chars().all(word) { f.clone() } else { quoted(f) }
            })
            .collect::<Vec<_>>()
            .join(", "),
        "line-height" => match c.line_height {
            LineHeight::Normal => "normal".into(),
            LineHeight::Number(n) => px(n * c.font_size),
            LineHeight::Px(n) => px(n),
        },
        "text-align" => kw(&c.text_align)?,
        "text-align-last" => match &c.text_align_last {
            Some(last) => kw(last)?,
            None => "auto".into(),
        },
        "text-justify" => kw(&c.text_justify)?,
        "text-transform" => {
            let case = Some(kw(&c.text_transform)?).filter(|v| v != "none" || c.text_forms == [false; 2]);
            let forms = ["full-width", "full-size-kana"].iter().zip(c.text_forms).filter(|f| f.1).map(|f| f.0.to_string());
            case.into_iter().chain(forms).collect::<Vec<_>>().join(" ")
        }
        "hanging-punctuation" => {
            let h = &c.hanging_punctuation;
            let end = h.end.map(|force| if force { "force-end" } else { "allow-end" });
            let v = [h.first.then_some("first"), end, h.last.then_some("last")];
            let v: Vec<_> = v.into_iter().flatten().collect();
            if v.is_empty() { "none".into() } else { v.join(" ") }
        }
        "text-indent" => {
            let (hanging, each_line) = c.text_indent_on;
            let on = |on, word| if on { word } else { "" };
            length_pct(&c.text_indent) + on(hanging, " hanging") + on(each_line, " each-line")
        }
        "text-overflow" => kw(&c.text_overflow)?,
        "letter-spacing" if c.letter_spacing == 0.0 => "normal".into(),
        "letter-spacing" => px(c.letter_spacing),
        "word-spacing" => px(c.word_spacing),
        "word-break" => kw(&c.word_break)?,
        "line-break" => kw(&c.line_break)?,
        "text-spacing-trim" => kw(&c.text_spacing_trim)?,
        "overflow-wrap" => kw(&c.overflow_wrap)?,
        "hyphens" => kw(&c.hyphens)?,
        "hyphenate-character" => c.hyphenate_character.as_deref().map_or("auto".into(), quoted),
        "tab-size" => match c.tab_size {
            TabSize::Number(n) => num(n),
            TabSize::Px(n) => px(n),
        },
        "white-space-collapse" => match ws {
            WhiteSpace::Normal | WhiteSpace::Nowrap => "collapse",
            WhiteSpace::PreLine => "preserve-breaks",
            WhiteSpace::BreakSpaces => "break-spaces",
            WhiteSpace::Pre | WhiteSpace::PreWrap => "preserve",
        }
        .into(),
        "text-wrap-mode" if matches!(ws, WhiteSpace::Nowrap | WhiteSpace::Pre) || c.text_wrap == TextWrap::Nowrap => "nowrap".into(),
        "text-wrap-mode" => "wrap".into(),
        "text-wrap-style" => match c.text_wrap {
            TextWrap::Balance => "balance",
            TextWrap::Pretty => "pretty",
            _ => "auto",
        }
        .into(),
        "text-decoration-line" => {
            let l = c.text_decoration_line;
            let names = [(TextDecorationLine::UNDERLINE, "underline"), (TextDecorationLine::OVERLINE, "overline"), (TextDecorationLine::LINE_THROUGH, "line-through")];
            let on: Vec<_> = names.iter().filter(|(f, _)| l.contains(*f)).map(|(_, n)| *n).collect();
            match on.join(" ").as_str() {
                "" => "none".into(),
                "size layout style paint" => "strict".into(),
                "layout style paint" => "content".into(),
                all => all.into(),
            }
        }
        "text-decoration-color" => color(c.text_decoration_color.unwrap_or(c.color)),
        "text-decoration-style" => kw(&c.text_decoration_style)?,
        "text-decoration-thickness" => c.text_decoration_thickness.map_or("auto".into(), px),
        "text-underline-offset" => c.text_underline_offset.map_or("auto".into(), px),
        "text-underline-position" => kw(&c.text_underline_position)?,
        "text-decoration-skip-ink" => if c.text_decoration_skip_ink { "auto" } else { "none" }.into(),
        // E216-M2: a circle, in vertical text a sesame.
        "text-emphasis-style" => match c.kept(name)? {
            "filled" | "open" => {
                let shape = if c.writing_mode.is_vertical() { "sesame" } else { "circle" };
                if c.kept(name) == Some("open") { format!("open {shape}") } else { shape.into() }
            }
            v => v.into(),
        },
        "text-emphasis-color" => color(c.text_emphasis_color.unwrap_or(c.color)),
        "text-shadow" => list(&c.text_shadow, "none", |s| {
            format!("{} {} {} {}", color(s.color), px(s.offset_x), px(s.offset_y), px(s.blur))
        }),
        "box-shadow" => shadows(&c.box_shadow),
        "color" => color(c.color),
        "background-color" => color(c.background_color),
        "background-image" => layer(&|l| match &l.image {
            BgImage::Url(u) => url(u),
            // shortcut: gradients are not written back; write them when a page reads one.
            _ => "none".into(),
        })?,
        "background-position" => layer(&|l| format!("{} {}", length_pct(&l.position.0), length_pct(&l.position.1)))?,
        "background-position-x" => layer(&|l| length_pct(&l.position.0)).unwrap_or("0%".into()),
        "background-position-y" => layer(&|l| length_pct(&l.position.1)).unwrap_or("0%".into()),
        "background-size" => layer(&|l| bg_size(&l.size))?,
        "background-repeat" => layer(&|l| keyword(&l.repeat).unwrap_or_default())?,
        "background-origin" => layer(&|l| keyword(&l.origin).unwrap_or_default())?,
        "background-clip" => layer(&|l| keyword(&l.clip).unwrap_or_default())?,
        "background-attachment" => layer(&|l| keyword(&l.attachment).unwrap_or_default())?,
        // E200-M1
        "mask-size" => mask(&|l| list(&l.layer.size, "auto", bg_size)),
        "mask-position" => mask(&|l| {
            list(&l.layer.position, "0% 0%", |p| format!("{} {}", length_pct(&p.0), length_pct(&p.1)))
        }),
        "mask-repeat" => mask(&|l| list(&l.layer.repeat, "repeat", |v| keyword(v).unwrap_or_default())),
        "mask-origin" => mask(&|l| list(&l.layer.origin, "border-box", |v| keyword(v).unwrap_or_default())),
        "mask-clip" => mask(&|l| list(&l.layer.clip, "border-box", |v| keyword(v).unwrap_or_default())),
        "mask-composite" => mask(&|l| list(&l.composite, "add", |v| keyword(v).unwrap_or_default())),
        "border-image-slice" if border_image.is_some() => {
            let s = &border_image?.slice;
            let sides = [s.top, s.right, s.bottom, s.left];
            let one = |i: usize| if s.percent[i] { num(sides[i] * 100.0) + "%" } else { num(sides[i]) };
            four(std::array::from_fn(one)) + if s.fill { " fill" } else { "" }
        }
        "border-image-width" | "border-image-outset" if border_image.is_some() => {
            let b = border_image?;
            let of = if name == "border-image-width" { &b.width } else { &b.outset };
            four(of.map(|v| match v {
                BorderImageWidth::Auto => "auto".into(),
                BorderImageWidth::Number(n) => num(n),
                BorderImageWidth::Length(v) => px(v),
                BorderImageWidth::Percent(p) => num(p * 100.0) + "%",
                BorderImageWidth::Calc(px, p) => length_pct(&LengthPct::Calc { px, percent: p * 100.0 }),
            }))
        }
        "border-image-repeat" if border_image.is_some() => {
            let [h, v] = border_image?.repeat.map(|r| keyword(&r).unwrap_or_default());
            two(h, v)
        }
        "clip" => c.clip.as_ref().map_or("auto".into(), |r| {
            format!("rect({})", r.map(|v| v.map_or("auto".into(), px)).join(", "))
        }),
        "font-variation-settings" => {
            let axes = c.font_variations().iter().copied().filter(|v| v.0[0] != 0);
            let axes: Vec<_> = axes.collect::<std::collections::BTreeMap<_, _>>().into_iter().collect();
            list(&axes, "normal", |(tag, v)| format!("{} {}", quoted(&String::from_utf8_lossy(tag)), num(*v)))
        }
        "font-feature-settings" => {
            // The last value of a tag is the one it has.
            let on: std::collections::BTreeMap<_, _> = c.font_feature_settings.iter().flat_map(|f| f.iter().copied()).collect();
            let on: Vec<_> = on.into_iter().collect();
            list(&on, "normal", |(tag, v)| {
                let tag = quoted(&String::from_utf8_lossy(tag));
                if *v == 1 { tag } else { format!("{tag} {v}") }
            })
        }
        "opacity" => num(c.opacity),
        "z-index" => c.z_index.map_or("auto".into(), |z| z.to_string()),
        "width" | "height" => {
            let i = (name == "height") as usize;
            let l = [&c.width, &c.height][i];
            match used {
                // (E235-M1: an inline canvas or image has a size, too.)
                Some(u) if c.display != Display::Inline || !u.inline => {
                    let size = [u.width, u.height][i];
                    let border_box = c.box_sizing == BoxSizing::BorderBox;
                    let extra = if border_box {
                        let (a, b) = if i == 0 { (1, 3) } else { (0, 2) };
                        u.padding[a] + u.padding[b] + u.border[a] + u.border[b]
                    } else {
                        0.0
                    };
                    px(size + extra)
                }
                _ => length(l),
            }
        }
        "min-width" | "min-height" => match [&c.min_width, &c.min_height][(name == "min-height") as usize] {
            Length::Auto if used.is_some_and(|u| u.auto_min) => "auto".into(),
            Length::Auto => "0px".into(),
            l => length(l),
        },
        "max-width" | "max-height" => match [&c.max_width, &c.max_height][(name == "max-height") as usize] {
            Length::Auto => "none".into(),
            l => length(l),
        },
        // shortcut: the computed insets, not where layout put a positioned box;
        // resolve them from the box when a page reads `top` of one.
        "top" => length(&c.top),
        "right" => length(&c.right),
        "bottom" => length(&c.bottom),
        "left" => length(&c.left),
        "vertical-align" => match &c.vertical_align {
            VerticalAlign::Length(l) => length(l),
            v => keyword(v)?,
        },
        "aspect-ratio" => c.aspect_ratio.map_or("auto".into(), |r| {
            let auto = if c.aspect_ratio_auto { "auto " } else { "" };
            format!("{auto}{} / 1", num(r))
        }),
        "overflow-x" => kw(&c.overflow.x)?,
        "overflow-y" => kw(&c.overflow.y)?,
        "cursor" => CURSOR_KEYWORDS[c.cursor as usize].into(),
        "user-select" => USER_SELECT_KEYWORDS[c.user_select as usize].into(),
        "pointer-events" => kw(&c.pointer_events)?,
        "touch-action" => c.touch_action.to_string(), // E177-M2
        "clip-path" => clip_path(c)?, // E139-M15
        "object-view-box" => c.object_view_box.as_deref().map_or("none".into(), inset), // E215-M2
        "scrollbar-width" => kw(&c.scrollbar_width)?,
        "scrollbar-gutter" => match c.scrollbar_gutter {
            ScrollbarGutter::StableBothEdges => "stable both-edges".into(),
            g => keyword(&g)?,
        },
        "scrollbar-color" => c.scrollbar_color.map_or("auto".into(), |(a, b)| format!("{} {}", color(a), color(b))),
        "caret-color" => color(c.caret_color.unwrap_or(c.color)),
        "accent-color" => c.accent_color.map_or("auto".into(), color),
        "appearance" if c.appearance_none => "none".into(),
        "appearance" if c.appearance_textfield => "textfield".into(), // E116-M3
        "outline-color" => color(c.outline.color),
        "outline-style" if c.outline.auto => "auto".into(), // E116-M3
        "outline-style" => keyword(&c.outline.style)?,
        // As Chrome: the width of an outline that is not drawn is `medium`.
        "outline-width" if c.outline.style == BorderStyle::None && c.outline.width == 0.0 => "3px".into(),
        "outline-width" => px(c.outline.width),
        "outline-offset" => px(c.outline.offset),
        "overflow-clip-margin" => match c.overflow_clip_margin {
            (BgGeometryBox::PaddingBox, by) => px(by),
            (edge, 0.0) => kw(&edge)?,
            (edge, by) => format!("{} {}", kw(&edge)?, px(by)),
        },
        n if n.contains("rule-") && crate::gap_rules::is(n) => return crate::gap_rules::text(c, n), // E214-M1
        "column-count" => c.column_count.map_or("auto".into(), |n| n.to_string()),
        "column-width" => c.column_width.as_ref().map_or("auto".into(), length),
        "column-height" => c.column_height.as_ref().map_or("auto".into(), length),
        "column-wrap" => kw(&c.column_wrap)?,
        "column-span" => kw(&c.column_span)?,
        "column-fill" => kw(&c.column_fill)?,
        "break-before" => kw(&c.breaks.0)?,
        "break-after" => kw(&c.breaks.1)?,
        "break-inside" => kw(&c.breaks.2)?,
        "orphans" => c.orphans.to_string(),
        "widows" => c.widows.to_string(),
        "row-gap" | "column-gap" => match [&c.row_gap, &c.column_gap][(name == "column-gap") as usize] {
            Length::Auto => "normal".into(),
            l => length(l),
        },
        "transform" => matrix(&c.transform, (w, h)),
        "transform-origin" => {
            let z = c.space.as_ref().map_or(0.0, |s| s.origin_z);
            let xy = origin(&c.transform_origin);
            if z == 0.0 { xy } else { format!("{xy} {}", px(z)) }
        }
        "perspective" => c.perspective().map_or("none".into(), px),
        "perspective-origin" => {
            origin(&c.space.as_deref().copied().unwrap_or_default().perspective_origin)
        }
        "transform-box" => kw(&c.space.as_deref().copied().unwrap_or_default().transform_box)?,
        "transform-style" => if c.transform_style_preserve3d { "preserve-3d" } else { "flat" }.into(),
        "backface-visibility" => if c.backface_visibility_hidden { "hidden" } else { "visible" }.into(),
        "translate" => match it.and_then(|t| t.translate) {
            None => "none".into(),
            Some((x, y)) if it.is_some_and(|t| t.translate_z.is_some()) => {
                let z = it.and_then(|t| t.translate_z).unwrap_or(0.0);
                format!("{} {} {}", length_pct(&x), length_pct(&y), px(z))
            }
            Some((x, LengthPct::Px(0.0))) => length_pct(&x),
            Some((x, y)) => format!("{} {}", length_pct(&x), length_pct(&y)),
        },
        "rotate" => match it.and_then(|t| t.rotate.map(|a| (degrees(a), t.rotate_axis))) {
            None => "none".into(),
            Some((a, None)) => a,
            Some((a, Some([x, 0.0, 0.0]))) if x > 0.0 => format!("x {a}"),
            Some((a, Some([0.0, y, 0.0]))) if y > 0.0 => format!("y {a}"),
            Some((a, Some(v))) => format!("{} {a}", v.map(num).join(" ")),
        },
        "scale" => match it.and_then(|t| t.scale) {
            None => "none".into(),
            Some((x, y)) if it.is_some_and(|t| t.scale_z.is_some()) => {
                let z = it.and_then(|t| t.scale_z).unwrap_or(1.0);
                format!("{} {} {}", num(x), num(y), num(z))
            }
            Some((x, y)) if x == y => num(x),
            Some((x, y)) => format!("{} {}", num(x), num(y)),
        },
        "filter" => filters(&c.filter),
        "backdrop-filter" => filters(&c.backdrop_filter),
        "flex-direction" => kw(&c.flex_direction)?,
        "flex-wrap" => kw(&c.flex_wrap)?,
        "flex-grow" => num(c.flex_grow),
        "flex-shrink" => num(c.flex_shrink),
        "flex-basis" => length(&c.flex_basis),
        "order" => c.order.to_string(),
        "justify-content" => kw(&c.justify_content)?,
        "align-content" => kw(&c.align_content)?,
        "align-items" => kw(&c.align_items)?,
        "align-self" => kw(&c.align_self)?,
        "justify-items" => kw(&c.justify_items)?,
        "justify-self" => kw(&c.justify_self)?,
        // (Those of a grid with a box: `used_tracks`.)
        "grid-template-columns" => {
            let subgrid = c.subgrid_columns.as_ref();
            template(&c.grid_template_columns, &c.grid_column_names, &c.grid_template_columns_autorepeat, subgrid)
        }
        "grid-template-rows" => {
            let subgrid = c.subgrid_rows.as_ref();
            template(&c.grid_template_rows, &c.grid_row_names, &c.grid_template_rows_autorepeat, subgrid)
        }
        "grid-auto-columns" => spaced(&c.grid_auto_columns, "auto"),
        "grid-auto-rows" => spaced(&c.grid_auto_rows, "auto"),
        "grid-auto-flow" => {
            match (c.grid_auto_flow_column, c.grid_auto_flow_dense) {
                (true, true) => "column dense",
                (true, false) => "column",
                (false, true) => "dense",
                (false, false) => "row",
            }
            .into()
        }
        "grid-row-start" => placement(&c.grid_row.start),
        "grid-row-end" => placement(&c.grid_row.end),
        "grid-column-start" => placement(&c.grid_column.start),
        "grid-column-end" => placement(&c.grid_column.end),
        "grid-template-areas" if c.grid_template_areas.is_empty() => "none".into(),
        "grid-template-areas" => areas(&c.grid_template_areas),
        "content" => {
            let css = |parts: &[ContentPart]| parts.iter().map(ContentPart::css).collect::<Vec<_>>().join(" ");
            let v = match (&c.content, &c.content_parts) {
                (Content::Url(u), _) => url(u),
                (_, Some(parts)) => css(&parts.shown),
                (Content::Text(t), _) => quoted(t),
                (k, _) => keyword(k)?,
            };
            match c.content_parts.as_ref().and_then(|p| p.alt.as_ref()) {
                Some(alt) => format!("{v} / {}", css(alt)),
                None => v,
            }
        }
        "counter-reset" => crate::counters::resets_css(&c.counter_reset),
        "counter-increment" => crate::counters::counters_css(&c.counter_increment),
        "counter-set" => crate::counters::counters_css(&c.counter_set),
        "quotes" => match &c.quotes {
            None => "auto".into(),
            Some(q) if q.is_empty() => "none".into(),
            Some(q) => q.iter().map(|(a, b)| format!("{} {}", quoted(a), quoted(b))).collect::<Vec<_>>().join(" "),
        },
        "list-style-type" => match &c.list_style_type {
            ListStyleType::None => "none".into(),
            ListStyleType::Text(t) => quoted(t),
            ListStyleType::Style(s) if s.name.starts_with("symbols(") => s.name.to_string(),
            ListStyleType::Style(s) => starfish_css::escape_ident(&s.name),
        },
        "list-style-position" => kw(&c.list_style_position)?,
        "list-style-image" => c.list_style_image.as_deref().map_or("none".into(), url),
        "border-collapse" => kw(&c.border_collapse)?,
        "table-layout" => kw(&c.table_layout)?,
        "caption-side" => kw(&c.caption_side)?,
        "empty-cells" => if c.hide_empty_cells { "hide" } else { "show" }.into(),
        "-webkit-border-horizontal-spacing" => px(c.border_spacing.0),
        "-webkit-border-vertical-spacing" => px(c.border_spacing.1),
        "content-visibility" => kw(&c.content_visibility)?,
        "contain" => {
            let on = [
                (c.contain_size, "size"),
                (c.contain_inline_size, "inline-size"),
                (c.contain_layout, "layout"),
                (c.contain_style, "style"),
                (c.contain_paint, "paint"),
            ];
            let on: Vec<_> = on
                .iter()
                .filter(|p| p.0)
                .map(|p| p.1)
                .collect();
            if on.is_empty() { "none".into() } else { on.join(" ") }
        }
        "container-type" => {
            let size = kw(&c.container_type)?;
            let on = [(size != "normal", &*size), (c.container_scroll, "scroll-state"), (c.container_anchored, "anchored")];
            let on: Vec<_> = on.iter().filter(|w| w.0).map(|w| w.1).collect();
            if on.is_empty() { size } else { on.join(" ") }
        }
        "container-name" => c.container_name.clone().unwrap_or_else(|| "none".into()),
        "shape-margin" => length_pct(&c.shape_margin),
        "initial-letter" => c.initial_letter.map_or("normal".into(), num),
        "margin-trim" => c.margin_trim.text(), // E220-M1
        // E219-M1
        "text-box" | "text-box-trim" | "text-box-edge" => crate::text_box::text(name, (c.text_box_trim, c.text_box_edge)),
        // E218-M1
        "max-lines" | "block-ellipsis" | "continue" => c.line_clamp.get(name),
        "line-clamp" | "-webkit-line-clamp" => crate::clamp::shorthand(name, &|n| c.line_clamp.get(n)),
        "-webkit-box-orient" => {
            (if c.box_orient_vertical { "vertical" } else { "horizontal" }).into()
        }
        "transition-property" => list(&c.transitions, "all", |t| match &t.property {
            TransitionProp::All => "all".into(),
            TransitionProp::Name(n) => n.clone(),
        }),
        "transition-duration" => list(&c.transitions, "0s", |t| seconds(t.duration_s)),
        "transition-delay" => list(&c.transitions, "0s", |t| seconds(t.delay_s)),
        "transition-behavior" => {
            let of = |discrete| if discrete { "allow-discrete" } else { "normal" };
            list(&c.transitions, "normal", |t| of(t.discrete).into())
        }
        "transition-timing-function" => list(&c.transitions, "ease", |t| easing(&t.timing)),
        "animation-name" => list(&c.animation, "none", |a| if a.name.is_empty() { "none".into() } else { a.name.clone() }),
        "animation-duration" => list(&c.animation, "0s", |a| seconds(a.duration_s)),
        "animation-delay" => list(&c.animation, "0s", |a| seconds(a.delay_s)),
        "animation-timing-function" => list(&c.animation, "ease", |a| easing(&a.timing)),
        "animation-iteration-count" => list(&c.animation, "1", |a| match a.iteration_count {
            n if n.is_infinite() => "infinite".into(),
            n => num(n),
        }),
        "animation-direction" => list(&c.animation, "normal", |a| keyword(&a.direction).unwrap_or_default()),
        "animation-fill-mode" => list(&c.animation, "none", |a| keyword(&a.fill_mode).unwrap_or_default()),
        // E139-M1
        "animation-play-state" => {
            list(&c.animation, "running", |a| if a.paused { "paused" } else { "running" }.into())
        }
        "animation-composition" => {
            list(&c.animation, "replace", |a| keyword(&a.composite).unwrap_or_default())
        }
        _ => return None,
    })
}

/// The other names Chrome takes in a declaration block: shorthands, aliases
/// and at-rule descriptors.
const OTHER_NAMES: &[&str] = &[
    "-webkit-align-content", "-webkit-align-items", "-webkit-align-self", "-webkit-animation",
    "-webkit-animation-delay", "-webkit-animation-direction", "-webkit-animation-duration",
    "-webkit-animation-fill-mode", "-webkit-animation-iteration-count", "-webkit-animation-name",
    "-webkit-animation-play-state", "-webkit-animation-timing-function", "-webkit-app-region", "-webkit-appearance",
    "-webkit-backface-visibility", "-webkit-background-clip", "-webkit-background-origin",
    "-webkit-background-size", "-webkit-border-after", "-webkit-border-after-color", "-webkit-border-after-style",
    "-webkit-border-after-width", "-webkit-border-before", "-webkit-border-before-color",
    "-webkit-border-before-style", "-webkit-border-before-width", "-webkit-border-bottom-left-radius",
    "-webkit-border-bottom-right-radius", "-webkit-border-end", "-webkit-border-end-color",
    "-webkit-border-end-style", "-webkit-border-end-width", "-webkit-border-radius", "-webkit-border-start",
    "-webkit-border-start-color", "-webkit-border-start-style", "-webkit-border-start-width",
    "-webkit-border-top-left-radius", "-webkit-border-top-right-radius", "-webkit-box-shadow", "-webkit-box-sizing",
    "-webkit-clip-path", "-webkit-column-break-after", "-webkit-column-break-before", "-webkit-column-break-inside",
    "-webkit-column-count", "-webkit-column-gap", "-webkit-column-rule", "-webkit-column-rule-color",
    "-webkit-column-rule-style", "-webkit-column-rule-width", "-webkit-column-span", "-webkit-column-width",
    "-webkit-columns", "-webkit-filter", "-webkit-flex", "-webkit-flex-basis", "-webkit-flex-direction",
    "-webkit-flex-flow", "-webkit-flex-grow", "-webkit-flex-shrink", "-webkit-flex-wrap",
    "-webkit-font-feature-settings", "-webkit-hyphenate-character", "-webkit-justify-content",
    "-webkit-line-clamp", "-webkit-logical-height", "-webkit-logical-width", "-webkit-margin-after", "-webkit-margin-before",
    "-webkit-margin-end", "-webkit-margin-start", "-webkit-mask", "-webkit-mask-clip", "-webkit-mask-composite",
    "-webkit-mask-image", "-webkit-mask-origin", "-webkit-mask-position", "-webkit-mask-repeat",
    "-webkit-mask-size", "-webkit-max-logical-height", "-webkit-max-logical-width", "-webkit-min-logical-height",
    "-webkit-min-logical-width", "-webkit-opacity", "-webkit-order", "-webkit-padding-after",
    "-webkit-padding-before", "-webkit-padding-end", "-webkit-padding-start", "-webkit-perspective",
    "-webkit-perspective-origin", "-webkit-perspective-origin-x", "-webkit-perspective-origin-y",
    "-webkit-print-color-adjust", "-webkit-shape-image-threshold", "-webkit-shape-margin", "-webkit-shape-outside",
    "-webkit-text-emphasis", "-webkit-text-emphasis-color", "-webkit-text-emphasis-position",
    "-webkit-text-emphasis-style", "-webkit-text-size-adjust", "-webkit-text-stroke", "-webkit-transform",
    "-webkit-transform-origin", "-webkit-transform-origin-x", "-webkit-transform-origin-y",
    "-webkit-transform-origin-z", "-webkit-transform-style", "-webkit-transition", "-webkit-transition-delay",
    "-webkit-transition-duration", "-webkit-transition-property", "-webkit-transition-timing-function",
    "-webkit-user-select", "additive-symbols", "all", "animation", "animation-range", "ascent-override",
    "background", "background-position-x", "background-position-y", "base-palette", "border", "border-block",
    "border-block-color", "border-block-end", "border-block-start", "border-block-style", "border-block-width",
    "border-bottom", "border-color", "border-image", "border-inline", "border-inline-color", "border-inline-end",
    "border-inline-start", "border-inline-style", "border-inline-width", "border-left", "border-radius",
    "border-right", "border-spacing", "border-style", "border-top", "border-width", "column-rule",
    "column-rule-inset", "column-rule-inset-cap", "column-rule-inset-end", "column-rule-inset-junction",
    "column-rule-inset-start", "columns", "container", "corner-block-end-shape", "corner-block-start-shape",
    "corner-bottom-shape", "corner-inline-end-shape", "corner-inline-start-shape", "corner-left-shape",
    "corner-right-shape", "corner-shape", "corner-top-shape", "descent-override", "fallback", "flex", "flex-flow",
    "font", "font-display", "font-synthesis", "gap", "grid", "grid-area", "grid-column", "grid-column-gap",
    "grid-gap", "grid-row", "grid-row-gap", "grid-template", "inherits", "initial-value", "inset", "inset-block",
    "inset-inline", "interest-delay", "line-clamp", "line-gap-override", "list-style", "margin", "margin-block", "margin-inline",
    "marker", "mask", "navigation", "negative", "offset", "outline", "overflow", "override-colors",
    "overscroll-behavior", "pad", "padding", "padding-block", "padding-inline", "page", "page-break-after",
    "page-break-before", "page-break-inside", "page-margin-safety", "page-orientation", "place-content",
    "place-items", "place-self", "position-try", "prefix", "range", "result", "row-rule", "row-rule-inset",
    "row-rule-inset-cap", "row-rule-inset-end", "row-rule-inset-junction", "row-rule-inset-start", "rule",
    "rule-break", "rule-color", "rule-inset", "rule-inset-cap", "rule-inset-end", "rule-inset-junction",
    "rule-inset-start", "rule-style", "rule-visibility-items", "rule-width", "scroll-margin", "scroll-margin-block",
    "scroll-margin-inline", "scroll-padding", "scroll-padding-block", "scroll-padding-inline", "scroll-timeline",
    "size", "size-adjust", "speak-as", "src", "suffix", "symbols", "syntax", "system", "text-box", "text-emphasis",
    "text-spacing",
    "text-wrap", "timeline-trigger", "timeline-trigger-activation-range", "timeline-trigger-active-range",
    "transition", "types", "unicode-range", "view-timeline", "white-space", "word-wrap",
];

/// Whether `name` is a property (or descriptor) a declaration block keeps.
pub fn known(name: &str) -> bool {
    name.starts_with("--") || OTHER_NAMES.binary_search(&name).is_ok() || PROPERTIES.iter().any(|p| p.0 == name)
}

fn px_percent(px_: f32, percent: f32) -> String {
    match (px_, percent) {
        (_, 0.0) => px(px_),
        (0.0, _) => num(percent) + "%",
        _ => calc(px_, percent),
    }
}

/// An `inset()` shape.
fn inset(shape: &ClipShape) -> String {
    let ClipShape::Inset { top, right, bottom, left, round } = shape else { return "none".into() };
    let round = round.as_ref().map_or(String::new(), |r| {
        let of = |[px, pct]: [[f32; 4]; 2]| four(std::array::from_fn(|i| px_percent(px[i], pct[i])));
        let (h, v) = (of([r.px, r.pct]), r.v.as_deref().map(|v| of(*v)));
        let v = v.filter(|v| *v != h).map_or(String::new(), |v| format!(" / {v}"));
        if h == "0px" && v.is_empty() { v } else { format!(" round {h}{v}") }
    });
    let side = |l: &LengthPct| px_percent(l.parts().0, l.parts().1);
    format!("inset({}{round})", four([top, right, bottom, left].map(side)))
}

/// Four sides as one value: `1px` for four equal ones, and so on.
/// E139-M15: `clip-path`.
// shortcut: `none` where it is a `path()` or a `shape()`, so it has no transition
// from one to another; write their commands when a page has one.
fn clip_path(c: &ComputedStyle) -> Option<String> {
    let len = |l: &LengthPct| {
        let (px, percent) = l.parts();
        px_percent(px, percent)
    };
    let at = |r: String, x: &LengthPct, y: &LengthPct| match r.as_str() {
        "closest-side" | "closest-side closest-side" => format!("at {} {}", len(x), len(y)),
        _ => format!("{r} at {} {}", len(x), len(y)),
    };
    let radius = |r: &ClipRadius| match r {
        ClipRadius::Length(l) => len(l),
        r => keyword(r).unwrap_or_default(),
    };
    let area = c.clip_geometry_box.as_ref().and_then(keyword);
    let Some(shape) = &c.clip_path else {
        return Some(area.unwrap_or_else(|| "none".into()));
    };
    let (rule, shape) = match shape {
        ClipShape::EvenOdd(s) => ("evenodd, ", &**s),
        s => ("", s),
    };
    let mixed;
    let shape = match shape {
        ClipShape::Mix(m) => {
            mixed = crate::interpolate::between(&m.0, &m.1, m.2)?;
            &mixed
        }
        s => s,
    };
    let text = match shape {
        shape @ ClipShape::Inset { .. } => inset(shape),
        ClipShape::Circle { r, cx, cy } => format!("circle({})", at(radius(r), cx, cy)),
        ClipShape::Ellipse { rx, ry, cx, cy } => {
            format!("ellipse({})", at(format!("{} {}", radius(rx), radius(ry)), cx, cy))
        }
        ClipShape::Polygon(p) => {
            format!("polygon({rule}{})", list(p, "", |(x, y)| format!("{} {}", len(x), len(y))))
        }
        ClipShape::Url(u) => format!("url(\"{u}\")"),
        _ => return None,
    };
    Some(match area.filter(|a| a != "border-box") {
        Some(area) => format!("{text} {area}"),
        None => text,
    })
}

pub(crate) fn four(v: [String; 4]) -> String {
    let [t, r, b, l] = v;
    if r == l {
        if t == b {
            if t == r { t } else { format!("{t} {r}") }
        } else {
            format!("{t} {r} {b}")
        }
    } else {
        format!("{t} {r} {b} {l}")
    }
}

fn two(a: String, b: String) -> String {
    if a == b { a } else { format!("{a} {b}") }
}

/// A shorthand's value from its longhands' (`get`); `None` for a name that is
/// not one of the shorthands written here.
pub fn shorthand(name: &str, get: &dyn Fn(&str) -> String) -> Option<String> {
    let sides = |pattern: &str| ["top", "right", "bottom", "left"].map(|s| get(&pattern.replace('*', s)));
    let logical = |pattern: &str| two(get(&pattern.replace('*', "start")), get(&pattern.replace('*', "end")));
    let border = |side: &str| {
        let [w, s, c] = ["width", "style", "color"].map(|p| get(&format!("border-{side}-{p}")));
        format!("{w} {s} {c}")
    };
    Some(match name {
        "margin" | "padding" | "scroll-margin" | "scroll-padding" => four(sides(&format!("{name}-*"))),
        "inset" => four(sides("*")),
        "border-width" | "border-style" | "border-color" => {
            let what = &name[7..];
            four(sides(&format!("border-*-{what}")))
        }
        "border-radius" => four(["top-left", "top-right", "bottom-right", "bottom-left"].map(|s| get(&format!("border-{s}-radius")))),
        "border-top" | "border-right" | "border-bottom" | "border-left" => border(&name[7..]),
        "border-block-start" | "border-block-end" | "border-inline-start" | "border-inline-end" => border(&name[7..]),
        "border" => {
            let all = ["top", "right", "bottom", "left"].map(border);
            if all.iter().all(|b| *b == all[0]) { all[0].clone() } else { String::new() }
        }
        "border-block" | "border-inline" => {
            let (a, b) = (border(&format!("{}-start", &name[7..])), border(&format!("{}-end", &name[7..])));
            if a == b { a } else { String::new() }
        }
        "border-block-width" | "border-block-style" | "border-block-color" | "border-inline-width" | "border-inline-style"
        | "border-inline-color" => {
            let (axis, what) = name[7..].split_once('-')?;
            logical(&format!("border-{axis}-*-{what}"))
        }
        "margin-block" | "margin-inline" | "padding-block" | "padding-inline" | "inset-block" | "inset-inline"
        | "scroll-margin-block" | "scroll-margin-inline" | "scroll-padding-block" | "scroll-padding-inline" => logical(&format!("{name}-*")),
        "border-spacing" => two(get("-webkit-border-horizontal-spacing"), get("-webkit-border-vertical-spacing")),
        "outline" => format!("{} {} {}", get("outline-color"), get("outline-style"), get("outline-width")),
        // E214-M1
        n if crate::gap_rules::is(n) => crate::gap_rules::shorthand(n, get, &|[w, s, c]| match s {
            "none" => format!("{w} {c}"),
            _ => format!("{w} {s} {c}"),
        }),
        "columns" => crate::shorthands::columns(get),
        "overflow" => two(get("overflow-x"), get("overflow-y")),
        "overscroll-behavior" => two(get("overscroll-behavior-x"), get("overscroll-behavior-y")),
        "flex" => format!("{} {} {}", get("flex-grow"), get("flex-shrink"), get("flex-basis")),
        "position-try" => crate::anchor::shorthand(&get("position-try-order"), &get("position-try-fallbacks")),
        "flex-flow" => format!("{} {}", get("flex-direction"), get("flex-wrap")),
        "gap" | "grid-gap" => two(get("row-gap"), get("column-gap")),
        "place-content" => two(get("align-content"), get("justify-content")),
        "place-items" => two(get("align-items"), get("justify-items")),
        "place-self" => two(get("align-self"), get("justify-self")),
        // E201-M3: without what the other lines make of a missing one.
        "grid-row" | "grid-column" | "grid-area" | "grid-template" | "grid" => return crate::shorthands::specified(name, &|l| get(l)),
        "font" => {
            let mut parts = Vec::new();
            for (p, normal) in [("font-style", "normal"), ("font-variant-caps", "normal"), ("font-weight", "400"), ("font-stretch", "100%")] {
                let v = get(p);
                if v != normal {
                    parts.push(if p == "font-variant-caps" && v != "small-caps" { return Some(String::new()) } else { v });
                }
            }
            let lh = get("line-height");
            let size = if lh == "normal" { get("font-size") } else { format!("{} / {lh}", get("font-size")) };
            parts.push(size);
            parts.push(get("font-family"));
            parts.join(" ")
        }
        "font-variant" => {
            let on: Vec<_> = ["font-variant-ligatures", "font-variant-caps", "font-variant-numeric", "font-variant-east-asian", "font-variant-position", "font-variant-alternates", "font-variant-emoji"]
                .map(get)
                .into_iter()
                .filter(|v| v != "normal")
                .collect();
            if on.is_empty() { "normal".into() } else { on.join(" ") }
        }
        "list-style" => {
            let all = [("list-style-position", "outside"), ("list-style-image", "none"), ("list-style-type", "disc")];
            let set: Vec<String> = all.iter().map(|(n, d)| (get(n), *d)).filter(|(v, d)| v != d).map(|v| v.0).collect();
            if set.is_empty() { "outside".into() } else { set.join(" ") }
        }
        "text-decoration" => {
            let parts = [("line", "none"), ("thickness", "auto"), ("style", "solid"), ("color", "currentcolor")];
            let v = parts.map(|(p, initial)| Some(get(&format!("text-decoration-{p}"))).filter(|v| v != initial));
            let v: Vec<_> = v.into_iter().flatten().collect();
            if v.is_empty() { "none".into() } else { v.join(" ") }
        }
        "text-emphasis" => format!("{} {}", get("text-emphasis-style"), get("text-emphasis-color")),
        "white-space" => crate::text_lines::white_space(&get("white-space-collapse"), &get("text-wrap-mode")),
        // E237-M1
        "text-spacing" => match (&*get("text-autospace"), &*get("text-spacing-trim")) {
            ("no-autospace", "space-all") => "none".into(),
            ("auto", "auto") => "auto".into(),
            ("normal", trim) => trim.into(),
            (space, "normal") => space.into(),
            (space, trim) => format!("{trim} {space}"),
        },
        "text-wrap" => match (get("text-wrap-mode"), get("text-wrap-style")) {
            (m, s) if s == "auto" => m,
            (m, s) if m == "wrap" => s,
            (m, s) => format!("{m} {s}"),
        },
        "background" => {
            let props = ["background-image", "background-repeat", "background-attachment", "background-position", "background-size", "background-origin", "background-clip"];
            let values = props.map(|p| crate::shorthands::commas(&get(p)).into_iter().map(str::to_string).collect::<Vec<_>>());
            let n = values[0].len();
            let at = |i: usize, l: usize| values[i].get(l).or(values[i].last()).cloned().unwrap_or_default();
            let layers: Vec<_> = (0..n)
                .map(|l| {
                    let s = format!("{} {} {} {} / {} {} {}", at(0, l), at(1, l), at(2, l), at(3, l), at(4, l), at(5, l), at(6, l));
                    if l + 1 == n { format!("{} {s}", get("background-color")) } else { s }
                })
                .collect();
            layers.join(", ")
        }
        "transition" => {
            let p = ["transition-property", "transition-duration", "transition-timing-function", "transition-delay"]
                .map(|p| crate::shorthands::commas(&get(p)).into_iter().map(str::to_string).collect::<Vec<_>>());
            (0..p[0].len())
                .map(|i| {
                    let at = |k: usize| p[k].get(i).or(p[k].last()).cloned().unwrap_or_default();
                    let mut v = vec![at(0)];
                    if at(1) != "0s" || at(3) != "0s" {
                        v.push(at(1));
                    }
                    if at(2) != "ease" {
                        v.push(at(2));
                    }
                    if at(3) != "0s" {
                        v.push(at(3));
                    }
                    v.join(" ")
                })
                .collect::<Vec<_>>()
                .join(", ")
        }
        "animation" => {
            let props = ["animation-duration", "animation-timing-function", "animation-delay", "animation-iteration-count", "animation-direction", "animation-fill-mode", "animation-play-state", "animation-name"];
            let p = props.map(|p| crate::shorthands::commas(&get(p)).into_iter().map(str::to_string).collect::<Vec<_>>());
            if p[7] == ["none"] {
                return Some("none".into());
            }
            // The values that are not the initial ones, as Chrome writes it.
            let initial = ["0s", "ease", "0s", "1", "normal", "none", "running", ""];
            (0..p[7].len())
                .map(|i| {
                    let at = |k: usize| p[k].get(i).or(p[k].last()).cloned().unwrap_or_default();
                    let delay = at(2) != "0s";
                    (0..8)
                        .filter(|&k| at(k) != initial[k] || k == 0 && delay)
                        .map(at)
                        .collect::<Vec<_>>()
                        .join(" ")
                })
                .collect::<Vec<_>>()
                .join(", ")
        }
        "container" => match (get("container-name"), get("container-type")) {
            (n, t) if t == "normal" => n,
            (n, t) => format!("{n} / {t}"),
        },
        "contain-intrinsic-size" => two(get("contain-intrinsic-width"), get("contain-intrinsic-height")),
        "marker" => {
            let m = ["marker-start", "marker-mid", "marker-end"].map(get);
            if m.iter().all(|v| *v == m[0]) { m[0].clone() } else { String::new() }
        }
        "mask" => match get("mask-image") {
            i if i == "none" => i,
            _ => String::new(),
        },
        "offset" => format!("{} {} {}", get("offset-path"), get("offset-distance"), get("offset-rotate")),
        "-webkit-text-stroke" => format!("{} {}", get("-webkit-text-stroke-width"), get("-webkit-text-stroke-color")),
        _ => return None,
    })
}

/// Chrome's longhands, in its order, and their values for an element nobody
/// styled (a `display: inline` one, `auto` sized).
pub const PROPERTIES: &[(&str, &str)] = &[
    ("accent-color", "auto"),
    ("align-content", "normal"),
    ("align-items", "normal"),
    ("align-self", "auto"),
    ("alignment-baseline", "auto"),
    ("anchor-name", "none"),
    ("anchor-scope", "none"),
    ("animation-composition", "replace"),
    ("animation-delay", "0s"),
    ("animation-direction", "normal"),
    ("animation-duration", "0s"),
    ("animation-fill-mode", "none"),
    ("animation-iteration-count", "1"),
    ("animation-name", "none"),
    ("animation-play-state", "running"),
    ("animation-range-end", "normal"),
    ("animation-range-start", "normal"),
    ("animation-timeline", "auto"),
    ("animation-timing-function", "ease"),
    ("animation-trigger", "none"),
    ("app-region", "none"),
    ("appearance", "none"),
    ("aspect-ratio", "auto"),
    ("backdrop-filter", "none"),
    ("backface-visibility", "visible"),
    ("background-attachment", "scroll"),
    ("background-blend-mode", "normal"),
    ("background-clip", "border-box"),
    ("background-color", "rgba(0, 0, 0, 0)"),
    ("background-image", "none"),
    ("background-origin", "padding-box"),
    ("background-position", "0% 0%"),
    ("background-repeat", "repeat"),
    ("background-size", "auto"),
    ("baseline-shift", "0px"),
    ("baseline-source", "auto"),
    ("block-ellipsis", "no-ellipsis"),
    ("block-size", "auto"),
    ("border-block-end-color", "rgb(0, 0, 0)"),
    ("border-block-end-style", "none"),
    ("border-block-end-width", "0px"),
    ("border-block-start-color", "rgb(0, 0, 0)"),
    ("border-block-start-style", "none"),
    ("border-block-start-width", "0px"),
    ("border-bottom-color", "rgb(0, 0, 0)"),
    ("border-bottom-left-radius", "0px"),
    ("border-bottom-right-radius", "0px"),
    ("border-bottom-style", "none"),
    ("border-bottom-width", "0px"),
    ("border-collapse", "separate"),
    ("border-end-end-radius", "0px"),
    ("border-end-start-radius", "0px"),
    ("border-image-outset", "0"),
    ("border-image-repeat", "stretch"),
    ("border-image-slice", "100%"),
    ("border-image-source", "none"),
    ("border-image-width", "1"),
    ("border-inline-end-color", "rgb(0, 0, 0)"),
    ("border-inline-end-style", "none"),
    ("border-inline-end-width", "0px"),
    ("border-inline-start-color", "rgb(0, 0, 0)"),
    ("border-inline-start-style", "none"),
    ("border-inline-start-width", "0px"),
    ("border-left-color", "rgb(0, 0, 0)"),
    ("border-left-style", "none"),
    ("border-left-width", "0px"),
    ("border-right-color", "rgb(0, 0, 0)"),
    ("border-right-style", "none"),
    ("border-right-width", "0px"),
    ("border-shape", "none"),
    ("border-start-end-radius", "0px"),
    ("border-start-start-radius", "0px"),
    ("border-top-color", "rgb(0, 0, 0)"),
    ("border-top-left-radius", "0px"),
    ("border-top-right-radius", "0px"),
    ("border-top-style", "none"),
    ("border-top-width", "0px"),
    ("bottom", "auto"),
    ("box-decoration-break", "slice"),
    ("box-shadow", "none"),
    ("box-sizing", "content-box"),
    ("break-after", "auto"),
    ("break-before", "auto"),
    ("break-inside", "auto"),
    ("buffered-rendering", "auto"),
    ("caption-side", "top"),
    ("caret-animation", "auto"),
    ("caret-color", "rgb(0, 0, 0)"),
    ("caret-shape", "auto"),
    ("clear", "none"),
    ("clip", "auto"),
    ("clip-path", "none"),
    ("clip-rule", "nonzero"),
    ("color", "rgb(0, 0, 0)"),
    ("color-interpolation", "srgb"),
    ("color-interpolation-filters", "linearrgb"),
    ("color-rendering", "auto"),
    ("color-scheme", "normal"),
    ("column-count", "auto"),
    ("column-fill", "balance"),
    ("column-gap", "normal"),
    ("column-height", "auto"),
    ("column-rule-break", "normal"),
    ("column-rule-color", "rgb(0, 0, 0)"),
    ("column-rule-inset-cap-end", "0px"),
    ("column-rule-inset-cap-start", "0px"),
    ("column-rule-inset-junction-end", "0px"),
    ("column-rule-inset-junction-start", "0px"),
    ("column-rule-style", "none"),
    ("column-rule-visibility-items", "normal"),
    ("column-rule-width", "3px"),
    ("column-span", "none"),
    ("column-width", "auto"),
    ("column-wrap", "auto"),
    ("contain", "none"),
    ("contain-intrinsic-block-size", "none"),
    ("contain-intrinsic-height", "none"),
    ("contain-intrinsic-inline-size", "none"),
    ("contain-intrinsic-size", "none"),
    ("contain-intrinsic-width", "none"),
    ("container-name", "none"),
    ("container-type", "normal"),
    ("content", "normal"),
    ("content-visibility", "visible"),
    ("continue", "normal"),
    ("corner-bottom-left-shape", "superellipse(1)"),
    ("corner-bottom-right-shape", "superellipse(1)"),
    ("corner-end-end-shape", "superellipse(1)"),
    ("corner-end-start-shape", "superellipse(1)"),
    ("corner-start-end-shape", "superellipse(1)"),
    ("corner-start-start-shape", "superellipse(1)"),
    ("corner-top-left-shape", "superellipse(1)"),
    ("corner-top-right-shape", "superellipse(1)"),
    ("counter-increment", "none"),
    ("counter-reset", "none"),
    ("counter-set", "none"),
    ("cursor", "auto"),
    ("cx", "0px"),
    ("cy", "0px"),
    ("d", "none"),
    ("direction", "ltr"),
    ("display", "inline"),
    ("dominant-baseline", "auto"),
    ("dynamic-range-limit", "no-limit"),
    ("empty-cells", "show"),
    ("field-sizing", "fixed"),
    ("fill", "rgb(0, 0, 0)"),
    ("fill-opacity", "1"),
    ("fill-rule", "nonzero"),
    ("filter", "none"),
    ("fit-tolerance", "normal"),
    ("flex-basis", "auto"),
    ("flex-direction", "row"),
    ("flex-grow", "0"),
    ("flex-line-count", "1"),
    ("flex-shrink", "1"),
    ("flex-wrap", "nowrap"),
    ("float", "none"),
    ("flood-color", "rgb(0, 0, 0)"),
    ("flood-opacity", "1"),
    ("flow-tolerance", "normal"),
    ("font-family", "\"Times New Roman\""),
    ("font-feature-settings", "normal"),
    ("font-kerning", "auto"),
    ("font-language-override", "normal"),
    ("font-optical-sizing", "auto"),
    ("font-palette", "normal"),
    ("font-size", "16px"),
    ("font-size-adjust", "none"),
    ("font-stretch", "100%"),
    ("font-style", "normal"),
    ("font-synthesis-small-caps", "auto"),
    ("font-synthesis-style", "auto"),
    ("font-synthesis-weight", "auto"),
    ("font-variant", "normal"),
    ("font-variant-alternates", "normal"),
    ("font-variant-caps", "normal"),
    ("font-variant-east-asian", "normal"),
    ("font-variant-emoji", "normal"),
    ("font-variant-ligatures", "normal"),
    ("font-variant-numeric", "normal"),
    ("font-variant-position", "normal"),
    ("font-variation-settings", "normal"),
    ("font-weight", "400"),
    ("forced-color-adjust", "auto"),
    ("frame-sizing", "auto"),
    ("grid-auto-columns", "auto"),
    ("grid-auto-flow", "row"),
    ("grid-auto-rows", "auto"),
    ("grid-column-end", "auto"),
    ("grid-column-start", "auto"),
    ("grid-lanes-direction", "normal"),
    ("grid-lanes-pack", "normal"),
    ("grid-row-end", "auto"),
    ("grid-row-start", "auto"),
    ("grid-template-areas", "none"),
    ("grid-template-columns", "none"),
    ("grid-template-rows", "none"),
    ("hanging-punctuation", "none"),
    ("height", "auto"),
    ("hyphenate-character", "auto"),
    ("hyphenate-limit-chars", "auto"),
    ("hyphens", "manual"),
    ("image-orientation", "from-image"),
    ("image-rendering", "auto"),
    ("initial-letter", "normal"),
    ("inline-size", "auto"),
    ("inset-block-end", "auto"),
    ("inset-block-start", "auto"),
    ("inset-inline-end", "auto"),
    ("inset-inline-start", "auto"),
    ("interactivity", "auto"),
    ("interest-delay-end", "normal"),
    ("interest-delay-start", "normal"),
    ("interpolate-size", "numeric-only"),
    ("isolation", "auto"),
    ("justify-content", "normal"),
    ("justify-items", "normal"),
    ("justify-self", "auto"),
    ("left", "auto"),
    ("letter-spacing", "normal"),
    ("lighting-color", "rgb(255, 255, 255)"),
    ("line-break", "auto"),
    ("line-height", "normal"),
    ("list-style-image", "none"),
    ("list-style-position", "outside"),
    ("list-style-type", "disc"),
    ("margin-block-end", "0px"),
    ("margin-block-start", "0px"),
    ("margin-bottom", "0px"),
    ("margin-inline-end", "0px"),
    ("margin-inline-start", "0px"),
    ("margin-left", "0px"),
    ("margin-right", "0px"),
    ("margin-top", "0px"),
    ("margin-trim", "none"),
    ("marker-end", "none"),
    ("marker-mid", "none"),
    ("marker-start", "none"),
    ("mask-clip", "border-box"),
    ("mask-composite", "add"),
    ("mask-image", "none"),
    ("mask-mode", "match-source"),
    ("mask-origin", "border-box"),
    ("mask-position", "0% 0%"),
    ("mask-repeat", "repeat"),
    ("mask-size", "auto"),
    ("mask-type", "luminance"),
    ("math-depth", "0"),
    ("math-shift", "normal"),
    ("math-style", "normal"),
    ("max-block-size", "none"),
    ("max-height", "none"),
    ("max-inline-size", "none"),
    ("max-lines", "auto"),
    ("max-width", "none"),
    ("min-block-size", "0px"),
    ("min-height", "0px"),
    ("min-inline-size", "0px"),
    ("min-width", "0px"),
    ("mix-blend-mode", "normal"),
    ("object-fit", "fill"),
    ("object-position", "50% 50%"),
    ("object-view-box", "none"),
    ("offset-anchor", "auto"),
    ("offset-distance", "0px"),
    ("offset-path", "none"),
    ("offset-position", "normal"),
    ("offset-rotate", "auto 0deg"),
    ("opacity", "1"),
    ("order", "0"),
    ("orphans", "2"),
    ("outline-color", "rgb(0, 0, 0)"),
    ("outline-offset", "0px"),
    ("outline-style", "none"),
    ("outline-width", "3px"),
    ("overflow-anchor", "auto"),
    ("overflow-block", "visible"),
    ("overflow-clip-margin", "0px"),
    ("overflow-inline", "visible"),
    ("overflow-wrap", "normal"),
    ("overflow-x", "visible"),
    ("overflow-y", "visible"),
    ("overlay", "none"),
    ("overscroll-behavior-block", "auto"),
    ("overscroll-behavior-inline", "auto"),
    ("overscroll-behavior-x", "auto"),
    ("overscroll-behavior-y", "auto"),
    ("padding-block-end", "0px"),
    ("padding-block-start", "0px"),
    ("padding-bottom", "0px"),
    ("padding-inline-end", "0px"),
    ("padding-inline-start", "0px"),
    ("padding-left", "0px"),
    ("padding-right", "0px"),
    ("padding-top", "0px"),
    ("paint-order", "normal"),
    ("perspective", "none"),
    ("perspective-origin", "50% 50%"),
    ("pointer-events", "auto"),
    ("position", "static"),
    ("position-anchor", "normal"),
    ("position-area", "none"),
    ("position-try-fallbacks", "none"),
    ("position-try-order", "normal"),
    ("position-visibility", "anchors-visible"),
    ("print-color-adjust", "economy"),
    ("quotes", "auto"),
    ("r", "0px"),
    ("reading-flow", "normal"),
    ("reading-order", "0"),
    ("resize", "none"),
    ("right", "auto"),
    ("rotate", "none"),
    ("row-gap", "normal"),
    ("row-rule-break", "normal"),
    ("row-rule-color", "rgb(0, 0, 0)"),
    ("row-rule-inset-cap-end", "0px"),
    ("row-rule-inset-cap-start", "0px"),
    ("row-rule-inset-junction-end", "0px"),
    ("row-rule-inset-junction-start", "0px"),
    ("row-rule-style", "none"),
    ("row-rule-visibility-items", "normal"),
    ("row-rule-width", "3px"),
    ("ruby-align", "space-around"),
    ("ruby-overhang", "auto"),
    ("ruby-position", "over"),
    ("rule-overlap", "row-over-column"),
    ("rx", "auto"),
    ("ry", "auto"),
    ("scale", "none"),
    ("scroll-axis-lock", "auto"),
    ("scroll-behavior", "auto"),
    ("scroll-initial-target", "none"),
    ("scroll-margin-block-end", "0px"),
    ("scroll-margin-block-start", "0px"),
    ("scroll-margin-bottom", "0px"),
    ("scroll-margin-inline-end", "0px"),
    ("scroll-margin-inline-start", "0px"),
    ("scroll-margin-left", "0px"),
    ("scroll-margin-right", "0px"),
    ("scroll-margin-top", "0px"),
    ("scroll-marker-group", "none"),
    ("scroll-padding-block-end", "auto"),
    ("scroll-padding-block-start", "auto"),
    ("scroll-padding-bottom", "auto"),
    ("scroll-padding-inline-end", "auto"),
    ("scroll-padding-inline-start", "auto"),
    ("scroll-padding-left", "auto"),
    ("scroll-padding-right", "auto"),
    ("scroll-padding-top", "auto"),
    ("scroll-snap-align", "none"),
    ("scroll-snap-stop", "normal"),
    ("scroll-snap-type", "none"),
    ("scroll-target-group", "none"),
    ("scroll-timeline-axis", "block"),
    ("scroll-timeline-name", "none"),
    ("scrollbar-color", "auto"),
    ("scrollbar-gutter", "auto"),
    ("scrollbar-width", "auto"),
    ("shape-image-threshold", "0"),
    ("shape-margin", "0px"),
    ("shape-outside", "none"),
    ("shape-rendering", "auto"),
    ("speak", "normal"),
    ("stop-color", "rgb(0, 0, 0)"),
    ("stop-opacity", "1"),
    ("stroke", "none"),
    ("stroke-dasharray", "none"),
    ("stroke-dashoffset", "0px"),
    ("stroke-linecap", "butt"),
    ("stroke-linejoin", "miter"),
    ("stroke-miterlimit", "4"),
    ("stroke-opacity", "1"),
    ("stroke-width", "1px"),
    ("tab-size", "8"),
    ("table-layout", "auto"),
    ("text-align", "start"),
    ("text-align-last", "auto"),
    ("text-anchor", "start"),
    ("text-autospace", "no-autospace"),
    ("text-box-edge", "auto"),
    ("text-box-trim", "none"),
    ("text-combine-upright", "none"),
    ("text-decoration", "none"),
    ("text-decoration-color", "rgb(0, 0, 0)"),
    ("text-decoration-inset", "0px"),
    ("text-decoration-line", "none"),
    ("text-decoration-skip-ink", "auto"),
    ("text-decoration-skip-spaces", "none"),
    ("text-decoration-style", "solid"),
    ("text-decoration-thickness", "auto"),
    ("text-emphasis-color", "rgb(0, 0, 0)"),
    ("text-emphasis-position", "auto"),
    ("text-emphasis-style", "none"),
    ("text-fit", "none"),
    ("text-group-align", "none"),
    ("text-indent", "0px"),
    ("text-justify", "auto"),
    ("text-orientation", "mixed"),
    ("text-overflow", "clip"),
    ("text-rendering", "auto"),
    ("text-shadow", "none"),
    ("text-size-adjust", "auto"),
    ("text-spacing-trim", "normal"),
    ("text-transform", "none"),
    ("text-underline-offset", "auto"),
    ("text-underline-position", "auto"),
    ("text-wrap-mode", "wrap"),
    ("text-wrap-style", "auto"),
    ("timeline-scope", "none"),
    ("timeline-trigger-activation-range-end", "normal"),
    ("timeline-trigger-activation-range-start", "normal"),
    ("timeline-trigger-active-range-end", "auto"),
    ("timeline-trigger-active-range-start", "auto"),
    ("timeline-trigger-name", "none"),
    ("timeline-trigger-source", "auto"),
    ("top", "auto"),
    ("touch-action", "auto"),
    ("transform", "none"),
    ("transform-box", "view-box"),
    ("transform-origin", "50% 50%"),
    ("transform-style", "flat"),
    ("transition-behavior", "normal"),
    ("transition-delay", "0s"),
    ("transition-duration", "0s"),
    ("transition-property", "all"),
    ("transition-timing-function", "ease"),
    ("translate", "none"),
    ("trigger-scope", "none"),
    ("unicode-bidi", "isolate"),
    ("user-select", "auto"),
    ("vector-effect", "none"),
    ("vertical-align", "baseline"),
    ("view-timeline-axis", "block"),
    ("view-timeline-inset", "auto"),
    ("view-timeline-name", "none"),
    ("view-transition-class", "none"),
    ("view-transition-group", "normal"),
    ("view-transition-name", "none"),
    ("view-transition-scope", "none"),
    ("visibility", "visible"),
    ("white-space-collapse", "collapse"),
    ("widows", "2"),
    ("width", "auto"),
    ("will-change", "auto"),
    ("window-drag", "none"),
    ("word-break", "normal"),
    ("word-space-transform", "none"),
    ("word-spacing", "0px"),
    ("writing-mode", "horizontal-tb"),
    ("x", "0px"),
    ("y", "0px"),
    ("z-index", "auto"),
    ("zoom", "1"),
    ("-webkit-border-horizontal-spacing", "0px"),
    ("-webkit-border-image", "none"),
    ("-webkit-border-vertical-spacing", "0px"),
    ("-webkit-box-align", "stretch"),
    ("-webkit-box-decoration-break", "slice"),
    ("-webkit-box-direction", "normal"),
    ("-webkit-box-flex", "0"),
    ("-webkit-box-ordinal-group", "1"),
    ("-webkit-box-orient", "horizontal"),
    ("-webkit-box-pack", "start"),
    ("-webkit-box-reflect", "none"),
    ("-webkit-font-smoothing", "auto"),
    ("-webkit-line-break", "auto"),
    ("-webkit-locale", "auto"),
    ("-webkit-mask-box-image", "none"),
    ("-webkit-mask-box-image-outset", "0"),
    ("-webkit-mask-box-image-repeat", "stretch"),
    ("-webkit-mask-box-image-slice", "0 fill"),
    ("-webkit-mask-box-image-source", "none"),
    ("-webkit-mask-box-image-width", "auto"),
    ("-webkit-mask-position-x", "0%"),
    ("-webkit-mask-position-y", "0%"),
    ("-webkit-rtl-ordering", "logical"),
    ("-webkit-ruby-position", "before"),
    ("-webkit-tap-highlight-color", "rgba(0, 0, 0, 0.18)"),
    ("-webkit-text-combine", "none"),
    ("-webkit-text-decorations-in-effect", "none"),
    ("-webkit-text-fill-color", "rgb(0, 0, 0)"),
    ("-webkit-text-orientation", "vertical-right"),
    ("-webkit-text-security", "none"),
    ("-webkit-text-stroke-color", "rgb(0, 0, 0)"),
    ("-webkit-text-stroke-width", "0px"),
    ("-webkit-user-drag", "auto"),
    ("-webkit-writing-mode", "horizontal-tb"),
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_and_keywords_as_chrome() {
        assert_eq!([num(16.0), num(0.5), num(33.333332), num(-0.0), num(1e-9)], ["16", "0.5", "33.3333", "0", "0"]);
        assert_eq!(keyword(&JustifyContent::SpaceBetween).as_deref(), Some("space-between"));
        let c = ComputedStyle::initial();
        let v = |n| value(&c, None, n).unwrap();
        assert_eq!([v("display"), v("margin"), v("border"), v("font"), v("flex"), v("background")], [
            "inline",
            "0px",
            "0px none rgb(0, 0, 0)",
            "16px \"Times New Roman\"",
            "0 1 auto",
            "rgba(0, 0, 0, 0) none repeat scroll 0% 0% / auto padding-box border-box",
        ]);
        assert_eq!([v("margin-inline-start"), v("border-start-end-radius"), v("zoom")], ["0px", "0px", "1"]);
        assert_eq!(value(&c, None, "no-such-property"), None);
        let used = Used { width: 50.0, height: 18.0, ..Used::default() };
        let mut b = ComputedStyle::initial();
        b.display = Display::Block;
        b.transform = vec![TransformFn::Translate(LengthPct::Percent(50.0), LengthPct::Px(2.0)), TransformFn::Rotate(std::f32::consts::FRAC_PI_2)];
        let v = |n| value(&b, Some(&used), n).unwrap();
        assert_eq!([v("width"), v("block-size"), v("transform-origin"), v("transform")], ["50px", "18px", "25px 9px", "matrix(0, 1, -1, 0, 25, 2)"]);
    }
}
