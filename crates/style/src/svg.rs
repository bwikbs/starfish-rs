//! E137-M1: the SVG properties an element declares (SVG 2 §6.6): the geometry
//! properties and those of its painting, as the cascade leaves them. The
//! painter looks here before it takes the presentation attribute, and does the
//! inheriting itself (the content of a `<use>` inherits from the `<use>`).

use std::rc::Rc;

use starfish_css::Component;
use starfish_dom::{Attr, Document, NodeId, NodeKind};

use crate::{ComputedStyle, Length};

/// The declared value of one SVG property.
#[derive(Debug, Clone, PartialEq)]
pub enum SvgValue {
    /// Of a geometry property (`cx`, `r` …).
    Length(Length),
    /// Of the others, as an attribute has it; `inherit` / `initial` of any.
    Text(String),
}

pub(crate) type SvgProps = Option<Rc<Vec<(&'static str, SvgValue)>>>;

enum Kind {
    /// `<length-percentage>`, and whether it can be `auto` or negative.
    Geometry { auto: bool, negative: bool },
    Paint,
    Color,
    Number,
    Length,
    /// A list of those.
    Lengths,
    Words(&'static [&'static str]),
    /// `none` or `path("…")`, kept as the path data.
    PathData,
    /// Not checked.
    Any,
}

const POSITION: Kind = Kind::Geometry { auto: false, negative: true };

/// (name, inherited, value).
// shortcut: `width` / `height` are `ComputedStyle`'s own; the filter and
// text properties the painter does not take from here stay unknown.
const PROPS: &[(&str, bool, Kind)] = &[
    ("x", false, POSITION),
    ("y", false, POSITION),
    ("cx", false, POSITION),
    ("cy", false, POSITION),
    ("r", false, Kind::Geometry { auto: false, negative: false }),
    ("rx", false, Kind::Geometry { auto: true, negative: false }),
    ("ry", false, Kind::Geometry { auto: true, negative: false }),
    ("d", false, Kind::PathData),
    ("path-length", false, Kind::Number), // E137-M2
    ("fill", true, Kind::Paint),
    ("fill-opacity", true, Kind::Number),
    ("fill-rule", true, Kind::Words(&["nonzero", "evenodd"])),
    ("stroke", true, Kind::Paint),
    ("stroke-opacity", true, Kind::Number),
    ("stroke-width", true, Kind::Length),
    ("stroke-linecap", true, Kind::Words(&["butt", "round", "square"])),
    ("stroke-linejoin", true, Kind::Words(&["miter", "round", "bevel", "arcs", "miter-clip"])),
    ("stroke-miterlimit", true, Kind::Number),
    ("stroke-dasharray", true, Kind::Lengths),
    ("stroke-dashoffset", true, Kind::Length),
    ("paint-order", true, Kind::Any),
    ("vector-effect", false, Kind::Any),
    ("text-anchor", true, Kind::Words(&["start", "middle", "end"])),
    ("dominant-baseline", true, Kind::Any), // E160-M3
    ("alignment-baseline", false, Kind::Any),
    ("baseline-shift", false, Kind::Any),
    ("marker-start", true, Kind::Any),
    ("marker-mid", true, Kind::Any),
    ("marker-end", true, Kind::Any),
    ("stop-color", false, Kind::Color),
    ("stop-opacity", false, Kind::Number),
];

const FONT: [&str; 9] = [
    "font-family", "font-size", "font-stretch", "font-style", "font-variant", "font-weight", "letter-spacing",
    "word-spacing", "direction",
];

/// What `marker` sets.
const MARKERS: [&str; 3] = ["marker-start", "marker-mid", "marker-end"];

fn property(name: &str) -> Option<&'static (&'static str, bool, Kind)> {
    PROPS.iter().find(|p| p.0 == name)
}

/// Whether `name` is one of these properties.
pub(crate) fn is_property(name: &str) -> bool {
    name == "marker" || property(name).is_some()
}

/// Set `name` to a CSS-wide keyword.
pub(crate) fn set_wide(style: &mut ComputedStyle, name: &str, kw: &str, parent: &ComputedStyle) {
    if name == "marker" {
        return MARKERS.iter().for_each(|m| set_wide(style, m, kw, parent));
    }
    let Some(&(name, inherited, _)) = property(name) else { return };
    let inherit = kw == "inherit" || (kw != "initial" && inherited);
    let of_parent = || parent.svg_property(name).cloned();
    let value = match inherit {
        true if inherited => SvgValue::Text("inherit".into()),
        true => of_parent().unwrap_or(SvgValue::Text("initial".into())),
        false => SvgValue::Text("initial".into()),
    };
    set(style, name, value);
}

fn set(style: &mut ComputedStyle, name: &'static str, value: SvgValue) {
    let props = Rc::make_mut(style.svg.get_or_insert_with(Default::default));
    props.retain(|p| p.0 != name);
    props.push((name, value));
}

/// Declare `name: comps`; an invalid value changes nothing. `length` reads a
/// length, `text` gives the CSS text.
pub(crate) fn apply(
    style: &mut ComputedStyle,
    name: &str,
    comps: &[Component],
    length: impl Fn(&[Component]) -> Option<Length>,
    text: impl Fn(&[Component]) -> String,
) {
    if name == "marker" {
        let value = SvgValue::Text(text(comps));
        return MARKERS.iter().for_each(|m| set(style, m, value.clone()));
    }
    let Some((name, _, kind)) = property(name) else { return };
    let word = |c: &Component, of: &[&str]| {
        matches!(c, Component::Keyword(k) if of.iter().any(|w| k.eq_ignore_ascii_case(w)))
    };
    let value = match (kind, comps) {
        (_, []) => None,
        (Kind::Geometry { auto, negative }, _) => length(comps)
            .filter(|l| match l {
                Length::Auto => *auto,
                Length::Px(v) | Length::Percent(v) => *negative || *v >= 0.0,
                _ => true,
            })
            .map(SvgValue::Length),
        (Kind::Lengths, [Component::Keyword(k)]) if k.eq_ignore_ascii_case("none") => {
            Some(SvgValue::Text("none".into()))
        }
        (Kind::Length, [_]) | (Kind::Lengths, _) => {
            let one = |c: &Component| match (c, length(std::slice::from_ref(c))) {
                (Component::Comma, _) => Some(",".into()),
                (Component::Number(n), _) => Some(n.to_string()),
                (_, Some(Length::Px(v))) => Some(format!("{v}px")),
                (_, Some(Length::Percent(v))) => Some(format!("{v}%")),
                _ => None, // shortcut: no `calc()` of both; a `Length` when a page has one
            };
            let list: Option<Vec<String>> = comps.iter().map(one).collect();
            list.map(|l| SvgValue::Text(l.join(" ")))
        }
        (Kind::Length, _) => None,
        (Kind::Number, [Component::Dimension { value, unit }]) if unit == "%" => {
            Some(SvgValue::Text((value / 100.0).to_string()))
        }
        (Kind::PathData, [Component::Keyword(k)]) if k.eq_ignore_ascii_case("none") => {
            Some(SvgValue::Text(String::new()))
        }
        (Kind::PathData, [Component::Function { name, raw_args }]) if name == "path" => {
            match &starfish_css::parse_component_values(raw_args)[..] {
                [Component::Str(d)] => Some(SvgValue::Text(d.clone())),
                _ => None, // shortcut: no `<fill-rule>` in front, nor the other shapes
            }
        }
        (Kind::PathData, _) => None,
        (kind, [first, rest @ ..]) => {
            let ok = match kind {
                Kind::Paint => match first {
                    Component::Function { name, .. } => name == "url",
                    Component::Color(_) => rest.is_empty(),
                    c => rest.is_empty() && word(c, &["none", "context-fill", "context-stroke"]),
                },
                Kind::Color => rest.is_empty() && matches!(first, Component::Color(_)),
                Kind::Number => rest.is_empty() && matches!(first, Component::Number(_)),
                Kind::Words(words) => rest.is_empty() && word(first, words),
                _ => true,
            };
            let mut value = text(comps);
            if matches!(kind, Kind::Words(_)) {
                value.make_ascii_lowercase();
            }
            ok.then_some(SvgValue::Text(value))
        }
    };
    if let Some(value) = value {
        set(style, name, value);
    }
}

impl ComputedStyle {
    /// E139-M3: the same as CSS text.
    pub fn svg_text(&self, name: &str) -> Option<String> {
        Some(match self.svg_property(name)? {
            SvgValue::Length(l) => crate::serialize::length(l),
            SvgValue::Text(t) if name == "d" => match t.as_str() {
                "" | "none" => "none".into(),
                "inherit" | "initial" => t.clone(),
                d => format!("path(\"{d}\")"),
            },
            SvgValue::Text(t) => t.clone(),
        })
    }

    /// The value `name` is declared with, if any.
    pub fn svg_property(&self, name: &str) -> Option<&SvgValue> {
        self.svg.as_ref()?.iter().find(|p| p.0 == name).map(|p| &p.1)
    }
}

/// The presentation attributes of the SVG element `el` as declarations: those
/// with a `var()` (the painter takes the others from the document) and, E137-M5,
/// `color`, `display`, `visibility`, `pointer-events` and `cursor`, and, E160-M3, those
/// of the font, and E221-M1 `transform-origin`.
// shortcut: a number a `var()` gives (`r="var(--r)"`, `--r: 48`) is no length,
// as in browsers but for a document in quirks mode.
pub(crate) fn attributes(doc: &Document, el: NodeId) -> Vec<(&str, Option<String>)> {
    let NodeKind::Element(e) = doc.kind(el) else { return Vec::new() };
    const TAGS: [&str; 20] = [
        "rect", "circle", "ellipse", "line", "path", "polyline", "polygon", "g", "use", "image",
        "text", "tspan", "textPath", "stop", "marker", "svg", "symbol", "a",
        "clipPath", "switch",
    ];
    if !TAGS.contains(&e.name.as_str()) {
        return Vec::new();
    }
    let box_ = matches!(&*e.name, "rect" | "image");
    let takes = |n: &str| is_property(n) || (box_ && matches!(n, "width" | "height"));
    // Raw text spliced into CSS: refuse what could end the declaration.
    let safe = |v: &str| !v.contains([';', '{', '}', '!']);
    let takes = |a: &&Attr| match a.name.as_str() {
        // (E156-M3: the others say what the pointer finds.)
        "color" | "display" | "visibility" | "pointer-events" | "cursor" | "clip-path" | "transform-origin" => safe(&a.value),
        n if FONT.contains(&n) => safe(&a.value),
        n => a.value.contains("var(") && safe(&a.value) && takes(n),
    };
    let attrs = e.attrs.iter().filter(takes);
    // A length without a unit is in pixels.
    let value = |a: &Attr| match a.value.trim().parse::<f32>() {
        Ok(n) if matches!(&*a.name, "font-size" | "letter-spacing" | "word-spacing") => format!("{n}px"),
        _ if a.name == "transform-origin" => {
            let px = |w: &str| w.parse::<f32>().map_or_else(|_| w.to_string(), |n| format!("{n}px"));
            a.value.split_whitespace().map(px).collect::<Vec<_>>().join(" ")
        }
        _ => a.value.clone(),
    };
    // `hidden` is of HTML elements only: undo the UA sheet's `[hidden]`.
    let hidden = doc.get_attribute(el, "hidden").map(|_| ("display", Some("inline".into())));
    let attrs = attrs.map(|a| (&*a.name, value(a))).filter(|(n, v)| *n != "transform-origin" || v.contains("var(") || crate::declaration_valid(n, v) != Some(false));
    hidden.into_iter().chain(attrs.map(|(n, v)| (n, Some(v)))).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What `css` and the attributes make of the `<rect>` of a document.
    fn rect(css: &str, attrs: &str) -> Rc<ComputedStyle> {
        let doc = starfish_html::parse(&format!("<g id=g><svg><rect {attrs}/></svg></g>"));
        let styled = crate::style_tree(&doc, &[starfish_css::parse_stylesheet(css)]);
        let mut at = vec![doc.root()];
        while let Some(n) = at.pop() {
            if doc.tag_name(n) == Some("rect") {
                return Rc::new(styled.get(n).unwrap().clone());
            }
            at.extend(doc.children(n));
        }
        panic!("no rect");
    }

    #[test]
    fn declared_svg_properties() {
        let px = |v| Some(SvgValue::Length(Length::Px(v)));
        let text = |v: &str| Some(SvgValue::Text(v.into()));
        let css = "rect { x: 3px; rx: 2em; rx: -1px; cx: 5; y: 10%; fill: BLUE; fill: 4px }";
        let s = rect(css, "");
        let get = |n| s.svg_property(n).cloned();
        assert_eq!((get("x"), get("rx"), get("cx")), (px(3.0), px(32.0), None));
        assert_eq!(get("y"), Some(SvgValue::Length(Length::Percent(10.0))));
        assert_eq!(get("fill"), text("rgb(0, 0, 255)"));
        // The style attribute wins; a keyword and a `var()` that fails unset.
        let css = "rect { stroke: red; fill: unset; r: var(--no); stroke-linecap: round;\
                   marker: url(#m) }";
        let s = rect(css, "style='stroke: url(#a)'");
        let get = |n| s.svg_property(n).cloned();
        assert_eq!((get("stroke"), get("fill")), (text("url(#a)"), text("inherit")));
        assert_eq!(get("r"), text("initial"));
        assert_eq!((get("stroke-linecap"), get("marker-mid")), (text("round"), text("url(#m)")));
        // Attributes: just with a `var()`, below every rule.
        let attrs = "rx='var(--l)' ry='var(--l)' r='4' width='var(--l)'";
        let s = rect("* { --l: 7px; ry: 1px }", attrs);
        let get = |n| s.svg_property(n).cloned();
        assert_eq!((get("rx"), get("ry"), get("r")), (px(7.0), px(1.0), None));
        assert_eq!(s.width, Length::Px(7.0));
        assert_eq!(rect("", "hidden").display, crate::Display::Inline);
        assert_eq!(rect("", "hidden display='none'").display, crate::Display::None);
        let s = rect("rect { stroke-dasharray: calc(2 * 3px), 1em 5; stroke-width: 5% }", "");
        let get = |n| s.svg_property(n).cloned();
        assert_eq!(get("stroke-dasharray"), text("6px , 16px 5"));
        assert_eq!(get("stroke-width"), text("5%"));
        let d = |css: &str| rect(css, "").svg_property("d").cloned();
        assert_eq!(d("rect { d: path('M 0 0') }"), text("M 0 0"));
        assert_eq!(d("rect { d: none }"), text(""));
    }
}
