//! E108-M9: the viewports of SVG: what percentages are of, and how a `viewBox`
//! is fitted into one (SVG 2 §8).

use std::cell::Cell;

use starfish_dom::{Document, NodeId};
use starfish_layout::{parse_view_box, NaturalSize, Rect, ViewBox};
use starfish_style::Length;

thread_local! {
    /// The size of the viewport the painter is in, in its user units.
    static SIZE: Cell<Option<(f32, f32)>> = const { Cell::new(None) };
}

/// In a viewport until it is dropped.
pub(crate) struct Inside(Option<(f32, f32)>);

impl Inside {
    /// E212-M6: in the viewport of a page, `size` large.
    pub(crate) fn of(size: (f32, f32)) -> Inside {
        Inside(SIZE.replace(Some(size)))
    }
}

impl Drop for Inside {
    fn drop(&mut self) {
        SIZE.set(self.0);
    }
}

/// The matrix from inside a viewport at `dest` with `el`'s `viewBox` to outside
/// of it. Percentages are of it as long as the `Inside` lives. `None` if nothing
/// is drawn in it: it or its `viewBox` has no area.
pub(crate) fn enter(doc: &Document, el: NodeId, dest: Rect) -> Option<([f32; 6], Inside)> {
    let text = doc.get_attribute(el, "viewBox");
    let vb = parse_view_box(text);
    if dest.width <= 0.0 || dest.height <= 0.0 || (vb.is_none() && empty(text)) {
        return None;
    }
    let size = vb.map_or((dest.width, dest.height), |v| (v.w, v.h));
    let matrix = fit(dest, vb, doc.get_attribute(el, "preserveAspectRatio"));
    Some((matrix, Inside(SIZE.replace(Some(size)))))
}

/// A valid `viewBox` with no width or no height.
fn empty(view_box: Option<&str>) -> bool {
    let of = |t: &str| t.parse::<f32>().ok().filter(|v| v.is_finite());
    let separator = |c: char| c == ',' || c.is_ascii_whitespace();
    let n: Option<Vec<f32>> = view_box.map(|v| v.split(separator).filter(|t| !t.is_empty()).map(of).collect()).unwrap_or_default();
    n.is_some_and(|n| n.len() == 4 && n[2] >= 0.0 && n[3] >= 0.0 && (n[2] == 0.0 || n[3] == 0.0))
}

/// `viewBox` `vb` over `dest` as `preserveAspectRatio` says. Without one, user
/// units are px from the top left of `dest`.
pub(crate) fn fit(dest: Rect, vb: Option<ViewBox>, par: Option<&str>) -> [f32; 6] {
    let Some(vb) = vb else {
        return [1.0, 0.0, 0.0, 1.0, dest.x, dest.y];
    };
    let mut words = par.unwrap_or("").split_ascii_whitespace();
    let align = words.next().unwrap_or("");
    let (w, h) = (dest.width / vb.w, dest.height / vb.h);
    let (sx, sy) = match words.next() {
        _ if align == "none" => (w, h),
        Some("slice") => (w.max(h), w.max(h)),
        _ => (w.min(h), w.min(h)),
    };
    let at = |min: &str, max: &str, room: f32| match () {
        _ if align.contains(min) => 0.0,
        _ if align.contains(max) => room,
        _ => room / 2.0,
    };
    let x = dest.x + at("xMin", "xMax", dest.width - vb.w * sx) - vb.x * sx;
    let y = dest.y + at("YMin", "YMax", dest.height - vb.h * sy) - vb.y * sy;
    [sx, 0.0, 0.0, sy, x, y]
}

/// What a percentage of `name` of `el` is of.
fn basis(doc: &Document, el: NodeId, name: &str) -> f32 {
    let (w, h) = SIZE.get().unwrap_or_else(|| crate::svg_filter::viewport(doc, el));
    match name {
        "x" | "x1" | "x2" | "cx" | "rx" | "width" => w,
        "y" | "y1" | "y2" | "cy" | "ry" | "height" => h,
        _ => ((w * w + h * h) / 2.0).sqrt(),
    }
}

/// E137-M1: the length `v` of property `name` of `el` in user units; `None`: `auto`.
pub(crate) fn resolve(doc: &Document, el: NodeId, name: &str, v: &Length) -> Option<f32> {
    match v {
        Length::Px(v) => Some(*v),
        Length::Percent(p) => Some(p * basis(doc, el, name) / 100.0),
        Length::Calc { px, percent } => Some(px + percent * basis(doc, el, name) / 100.0),
        Length::Math(m) => Some(m.resolve(basis(doc, el, name))),
        Length::Auto | Length::Content(_) => None,
    }
}

/// The length `v` of attribute `name` of `el` in user units.
// shortcut: `em` is 16 units; the element's font size when a page needs it.
pub(crate) fn length(doc: &Document, el: NodeId, name: &str, v: &str) -> Option<f32> {
    let v = v.trim();
    let digits = v.trim_end_matches(|c: char| c == '%' || c.is_ascii_alphabetic());
    let number = digits.trim().parse::<f32>().ok().filter(|n| n.is_finite())?;
    let unit = match &v[digits.len()..] {
        "" | "px" => 1.0,
        "%" => basis(doc, el, name) / 100.0,
        "in" => 96.0,
        "cm" => 96.0 / 2.54,
        "mm" => 9.6 / 2.54,
        "pt" => 96.0 / 72.0,
        "pc" => 16.0,
        "em" | "rem" => 16.0,
        _ => return None,
    };
    Some(number * unit)
}

/// The natural width, height and ratio of the document `svg`, as an image (CSS
/// Images 3 §5.1): a percentage is no width.
pub(crate) fn natural(doc: &Document, svg: NodeId) -> NaturalSize {
    let side = |name| {
        let v = doc.get_attribute(svg, name).filter(|v| !v.contains('%'))?;
        length(doc, svg, name, v).filter(|v| *v >= 0.0)
    };
    let (width, height) = (side("width"), side("height"));
    let ratio = match (width, height) {
        (Some(w), Some(h)) if w > 0.0 && h > 0.0 => Some(w / h),
        _ => parse_view_box(doc.get_attribute(svg, "viewBox")).map(|v| v.w / v.h),
    };
    NaturalSize { width, height, ratio }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn view_boxes_fit() {
        let dest = Rect { x: 10.0, y: 0.0, width: 200.0, height: 100.0 };
        let vb = Some(ViewBox { x: 0.0, y: 0.0, w: 10.0, h: 10.0 });
        let f = |par| fit(dest, vb, par);
        assert_eq!(f(None), [10.0, 0.0, 0.0, 10.0, 60.0, 0.0]);
        assert_eq!(f(Some("xMinYMin")), [10.0, 0.0, 0.0, 10.0, 10.0, 0.0]);
        assert_eq!(f(Some("xMaxYMid meet")), [10.0, 0.0, 0.0, 10.0, 110.0, 0.0]);
        assert_eq!(f(Some("xMidYMax slice")), [20.0, 0.0, 0.0, 20.0, 10.0, -100.0]);
        assert_eq!(f(Some("none")), [20.0, 0.0, 0.0, 10.0, 10.0, 0.0]);
        assert!(empty(Some("0 0 10 0")) && empty(Some("0,0,0,5")));
        assert!(!empty(None) && !empty(Some("0 0 -1 0")) && !empty(Some("0 0 0")));
    }
}
