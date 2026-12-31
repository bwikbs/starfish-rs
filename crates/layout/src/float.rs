//! Float context (§3.1): per-BFC tracking of placed floats in absolute page
//! coordinates, plus the band queries inline + block layout use to flow around
//! them.

use std::rc::Rc;

use crate::dimensions::Rect;
use crate::shape::{Outline, TOUCH};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum FloatSide {
    Left,
    Right,
}

/// Which float side(s) a `clear` (or a float drop-down) considers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ClearSides {
    Left,
    Right,
    Both,
}

#[derive(Debug, Clone)]
pub(crate) struct PlacedFloat {
    side: FloatSide,
    /// The float's margin-box rect in absolute page space.
    rect: Rect,
    /// What `shape-outside` leaves of it for lines (E212-M1).
    outline: Option<Rc<Outline>>,
}

#[derive(Debug, Default)]
pub(crate) struct FloatContext {
    floats: Vec<PlacedFloat>,
}

/// True iff float rect `r` overlaps the vertical band `[y, y+height)`. A
/// zero-height band uses a single-point overlap test (`r.y <= y < r.bottom`).
fn overlaps(r: &Rect, y: f32, height: f32) -> bool {
    let r_bottom = r.y + r.height;
    if height <= 0.0 {
        r.y <= y && r_bottom > y
    } else {
        r.y < y + height && r_bottom > y
    }
}

/// The float's inner edge beside the band `[y, y+height)`: for `lines` that of its
/// `shape-outside`, within its margin box. `None` where it keeps nothing out.
fn edge_at(f: &PlacedFloat, y: f32, height: f32, lines: bool) -> Option<f32> {
    let (left, right) = (f.rect.x, f.rect.x + f.rect.width);
    let (l, r) = match &f.outline {
        Some(o) if lines => o.extent(y, y + height)?,
        _ => (left, right),
    };
    let (lo, hi) = (left.min(right), left.max(right));
    Some(if f.side == FloatSide::Left { r } else { l }.clamp(lo, hi))
}

impl FloatContext {
    /// How far in the floats of a side reach beside the band `[y, y+height)`.
    fn offset(&self, side: FloatSide, (y, height): (f32, f32), cb_edge: f32, lines: bool) -> f32 {
        let beside = self.floats.iter().filter(|f| f.side == side && overlaps(&f.rect, y, height));
        let edges = beside.filter_map(|f| edge_at(f, y, height, lines));
        edges.map(|e| if side == FloatSide::Left { e - cb_edge } else { cb_edge - e }).fold(0.0, f32::max)
    }

    /// Left inset at band `[y, y+height)`: how far in from `cb_left` content must
    /// start because of left floats overlapping that band.
    pub(crate) fn left_offset(&self, y: f32, height: f32, cb_left: f32) -> f32 {
        self.offset(FloatSide::Left, (y, height), cb_left, false)
    }

    /// Right inset at band `[y, y+height)`: how far in from `cb_right` content
    /// must stop because of right floats overlapping that band.
    pub(crate) fn right_offset(&self, y: f32, height: f32, cb_right: f32) -> f32 {
        self.offset(FloatSide::Right, (y, height), cb_right, false)
    }

    /// E212-M1: both insets for a line of text: only these go by `shape-outside`.
    pub(crate) fn line_offsets(&self, y: f32, height: f32, cb_left: f32, cb_right: f32) -> (f32, f32) {
        let of = |side, edge| self.offset(side, (y, height), edge, true);
        (of(FloatSide::Left, cb_left), of(FloatSide::Right, cb_right))
    }

    /// E212-M1: the first place below `y` that may have more room for a line `width` wide:
    /// beside a shape there can be some before the float ends.
    pub(crate) fn next_line(&self, y: f32, height: f32, (left, right): (f32, f32), width: f32) -> Option<f32> {
        let end = self.next_bottom(y)?;
        let shaped = |f: &&PlacedFloat| f.outline.is_some() && overlaps(&f.rect, y, height);
        let Some(tall) = self.floats.iter().filter(shaped).map(|f| f.rect.height).reduce(f32::max) else {
            return Some(end);
        };
        // (Coarser beside a very high float, so that this ends soon.)
        let step = (tall / 1000.0).max(1.0);
        let fits = |y: &f32| {
            let (l, r) = self.line_offsets(*y, height, left, right);
            width <= right - left - l - r + TOUCH
        };
        let steps = (1..).map(|i| y + i as f32 * step).take_while(|y| *y < end);
        Some(steps.into_iter().find(fits).unwrap_or(end))
    }

    /// Lowest bottom edge among floats of the given side(s), or `y_floor` if
    /// none — used for `clear` and float drop-down.
    pub(crate) fn clearance_y(&self, sides: ClearSides, y_floor: f32) -> f32 {
        let mut floor = y_floor;
        for f in &self.floats {
            let considered = match sides {
                ClearSides::Left => f.side == FloatSide::Left,
                ClearSides::Right => f.side == FloatSide::Right,
                ClearSides::Both => true,
            };
            if considered {
                floor = floor.max(f.rect.y + f.rect.height);
            }
        }
        floor
    }

    /// The lowest top edge of a float, at least `y`.
    pub(crate) fn lowest_top(&self, y: f32) -> f32 {
        self.floats.iter().fold(y, |y, f| y.max(f.rect.y))
    }

    /// The nearest bottom edge of a float below `y`.
    pub(crate) fn next_bottom(&self, y: f32) -> Option<f32> {
        let bottoms = self.floats.iter().map(|f| f.rect.y + f.rect.height);
        bottoms.filter(|b| *b > y).min_by(f32::total_cmp)
    }

    /// Record a placed float (margin-box rect in absolute coords).
    pub(crate) fn add(&mut self, side: FloatSide, rect: Rect, outline: Option<Outline>) {
        self.floats.push(PlacedFloat { side, rect, outline: outline.map(Rc::new) });
    }

    /// E108-M7: take the floats after the first `n` away again.
    pub(crate) fn truncate(&mut self, n: usize) {
        self.floats.truncate(n);
    }

    /// E103-M4: how many floats were placed.
    pub(crate) fn len(&self) -> usize {
        self.floats.len()
    }

    /// E103-M4: the floats placed after the first `n`.
    pub(crate) fn since(&self, n: usize) -> Box<[PlacedFloat]> {
        self.floats[n..].into()
    }

    /// E103-M4: place again the floats a reused box placed.
    pub(crate) fn extend(&mut self, placed: &[PlacedFloat]) {
        self.floats.extend_from_slice(placed);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use starfish_style::{ClipRadius, ClipShape, LengthPct};

    /// The shape in the box of all floats here with one.
    fn outline(shape: ClipShape, margin: f32) -> Option<Outline> {
        Some(Outline::in_box(&shape, rect(0.0, 0.0, 100.0, 100.0), margin))
    }

    fn shaped(fc: &FloatContext, y: f32, height: f32, cb_left: f32) -> f32 {
        fc.line_offsets(y, height, cb_left, 300.0).0
    }

    fn rect(x: f32, y: f32, w: f32, h: f32) -> Rect {
        Rect { x, y, width: w, height: h }
    }

    /// A circle filling the float's 100×100 margin box (center 50,50; r=50).
    fn circle_full() -> ClipShape {
        ClipShape::Circle {
            r: ClipRadius::ClosestSide,
            cx: LengthPct::Percent(50.0),
            cy: LengthPct::Percent(50.0),
        }
    }

    // (1) A circular left float excludes the full rect width at its vertical
    // center, but less near the top/bottom of the curve.
    #[test]
    fn circle_left_narrows_away_from_center() {
        let mut fc = FloatContext::default();
        fc.add(FloatSide::Left, rect(0.0, 0.0, 100.0, 100.0), outline(circle_full(), 0.0));
        // Band through the center → full rect edge (right edge = 100).
        let center = shaped(&fc, 50.0, 0.0, 0.0);
        assert!((center - 100.0).abs() < 0.01, "center inset = {center}");
        // Band near the top → narrower exclusion (< full width).
        let near_top = shaped(&fc, 10.0, 0.0, 0.0);
        assert!(near_top < center, "near_top {near_top} should be < center {center}");
        assert!(near_top > 0.0);
        // Symmetric near the bottom.
        let near_bottom = shaped(&fc, 90.0, 0.0, 0.0);
        assert!((near_top - near_bottom).abs() < 0.1);
    }

    // (2) A band inside the rect but entirely outside the circle's vertical
    // span excludes nothing. With cy=10,r=5 the circle spans y∈[5,15]; a band
    // at y=50 (inside the 100-tall rect) is outside it.
    #[test]
    fn circle_band_outside_vertical_span_excludes_nothing() {
        let mut fc = FloatContext::default();
        let shape = ClipShape::Circle {
            r: ClipRadius::Length(LengthPct::Px(5.0)),
            cx: LengthPct::Percent(50.0),
            cy: LengthPct::Px(10.0),
        };
        fc.add(FloatSide::Left, rect(0.0, 0.0, 100.0, 100.0), outline(shape, 0.0));
        assert_eq!(shaped(&fc, 50.0, 0.0, 0.0), 0.0);
        // But a band through the circle still excludes.
        assert!(shaped(&fc, 10.0, 0.0, 0.0) > 0.0);
    }

    // (4) A shapeless float is unchanged: rect edges.
    #[test]
    fn shapeless_float_uses_rect_edge() {
        let mut fc = FloatContext::default();
        fc.add(FloatSide::Left, rect(0.0, 0.0, 80.0, 100.0), None);
        assert_eq!(shaped(&fc, 0.0, 100.0, 0.0), 80.0);

        let mut rc = FloatContext::default();
        rc.add(FloatSide::Right, rect(200.0, 0.0, 80.0, 100.0), None);
        // cb_right=300, float left edge=200 → exclusion 100.
        assert_eq!(rc.right_offset(0.0, 100.0, 300.0), 100.0);
    }

    // E65-M2 (1): A tall left-float ellipse (rx<ry) excludes the full rx at its
    // vertical center, narrows away from it, and excludes nothing past its span.
    #[test]
    fn ellipse_left_narrows_away_from_center() {
        let mut fc = FloatContext::default();
        // 100×100 rect; center (50,50); rx=30 (width), ry=50 (height) → tall.
        let shape = ClipShape::Ellipse {
            rx: ClipRadius::Length(LengthPct::Px(30.0)),
            ry: ClipRadius::Length(LengthPct::Px(50.0)),
            cx: LengthPct::Percent(50.0),
            cy: LengthPct::Percent(50.0),
        };
        fc.add(FloatSide::Left, rect(0.0, 0.0, 100.0, 100.0), outline(shape, 0.0));
        // cx_abs=50, full rx → right edge 80; cb_left=0.
        let center = shaped(&fc, 50.0, 0.0, 0.0);
        assert!((center - 80.0).abs() < 0.01, "center inset = {center}");
        // Near top/bottom of the ellipse → narrower than full rx.
        let near_top = shaped(&fc, 10.0, 0.0, 0.0);
        assert!(near_top < center && near_top > 0.0, "near_top = {near_top}");
        let near_bottom = shaped(&fc, 90.0, 0.0, 0.0);
        assert!((near_top - near_bottom).abs() < 0.1);
        // ry=50 → span y∈[0,100]; a zero-height band just past it excludes nothing.
        // Make a shorter ellipse to test the outside-span case cleanly.
        let mut fc2 = FloatContext::default();
        let short = ClipShape::Ellipse {
            rx: ClipRadius::Length(LengthPct::Px(30.0)),
            ry: ClipRadius::Length(LengthPct::Px(10.0)),
            cx: LengthPct::Percent(50.0),
            cy: LengthPct::Px(20.0),
        };
        fc2.add(FloatSide::Left, rect(0.0, 0.0, 100.0, 100.0), outline(short, 0.0));
        // span y∈[10,30]; band at y=60 outside → 0.
        assert_eq!(shaped(&fc2, 60.0, 0.0, 0.0), 0.0);
    }

    // E65-M2 (2): inset(20px) on a 100×100 left float at origin. Within the
    // inset vertical span the right edge is the inset rect edge (80); above the
    // inset top (band in [0,20)) nothing is excluded.
    #[test]
    fn inset_left_uses_inset_rect_edge() {
        let mut fc = FloatContext::default();
        let shape = ClipShape::Inset {
            top: LengthPct::Px(20.0),
            right: LengthPct::Px(20.0),
            bottom: LengthPct::Px(20.0),
            left: LengthPct::Px(20.0),
            round: None,
        };
        fc.add(FloatSide::Left, rect(0.0, 0.0, 100.0, 100.0), outline(shape, 0.0));
        // Band within [20,80]: right edge = 0 + 100 - 20 = 80; cb_left=0.
        let inside = shaped(&fc, 50.0, 0.0, 0.0);
        assert!((inside - 80.0).abs() < 0.01, "inside inset = {inside}");
        // Band above the inset top (y=10, in [0,20)) → no exclusion.
        assert_eq!(shaped(&fc, 10.0, 0.0, 0.0), 0.0);
    }

    // Right-side circle mirrors the left behavior.
    #[test]
    fn circle_right_narrows_away_from_center() {
        let mut fc = FloatContext::default();
        // Float at x∈[0,100], cb_right=100, circle center (50,50) r=50.
        fc.add(FloatSide::Right, rect(0.0, 0.0, 100.0, 100.0), outline(circle_full(), 0.0));
        let center = fc.line_offsets(50.0, 0.0, 0.0, 100.0).1;
        assert!((center - 100.0).abs() < 0.01, "center inset = {center}");
        let near_top = fc.line_offsets(10.0, 0.0, 0.0, 100.0).1;
        // E212-M1: other floats go by the margin box.
        assert_eq!(fc.right_offset(10.0, 0.0, 100.0), 100.0);
        assert!(near_top < center && near_top > 0.0);
    }

    // E65-M3 (1): a triangular left float `polygon(0 0, 100% 0, 0 100%)` on a
    // 100×100 rect. Near the top the polygon spans nearly the full width
    // (right edge ≈ 100); near the bottom only near x=0. So the left_offset
    // steps inward as we descend the hypotenuse.
    #[test]
    fn polygon_left_steps_in_down_the_hypotenuse() {
        let mut fc = FloatContext::default();
        let tri = ClipShape::Polygon(vec![
            (LengthPct::Percent(0.0), LengthPct::Percent(0.0)),
            (LengthPct::Percent(100.0), LengthPct::Percent(0.0)),
            (LengthPct::Percent(0.0), LengthPct::Percent(100.0)),
        ]);
        fc.add(FloatSide::Left, rect(0.0, 0.0, 100.0, 100.0), outline(tri, 0.0));
        // Band near the top covers y∈[0,10): top edge runs to x=100.
        let near_top = shaped(&fc, 0.0, 10.0, 0.0);
        // Band near the bottom covers y∈[90,100): hypotenuse x is ~0..10.
        let near_bottom = shaped(&fc, 90.0, 10.0, 0.0);
        assert!((near_top - 100.0).abs() < 0.01, "near_top = {near_top}");
        assert!(near_bottom < 15.0, "near_bottom = {near_bottom}");
        assert!(near_top > near_bottom, "top {near_top} should exceed bottom {near_bottom}");
    }

    // E65-M3 (2): shape-margin inflates the exclusion by its px within the
    // shape's vertical span. inset(20px) left float at origin → right edge 80;
    // with shape-margin 10 → right edge 90 (10px larger).
    #[test]
    fn shape_margin_inflates_exclusion() {
        let inset = || ClipShape::Inset {
            top: LengthPct::Px(20.0),
            right: LengthPct::Px(20.0),
            bottom: LengthPct::Px(20.0),
            left: LengthPct::Px(20.0),
            round: None,
        };
        let mut fc0 = FloatContext::default();
        fc0.add(FloatSide::Left, rect(0.0, 0.0, 100.0, 100.0), outline(inset(), 0.0));
        let base = shaped(&fc0, 50.0, 0.0, 0.0);

        let mut fc1 = FloatContext::default();
        fc1.add(FloatSide::Left, rect(0.0, 0.0, 100.0, 100.0), outline(inset(), 10.0));
        let inflated = shaped(&fc1, 50.0, 0.0, 0.0);

        assert!((base - 80.0).abs() < 0.01, "base = {base}");
        assert!((inflated - base - 10.0).abs() < 0.01, "inflated {inflated} vs base {base}");
    }
}
