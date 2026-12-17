//! Float context (§3.1): per-BFC tracking of placed floats in absolute page
//! coordinates, plus the band queries inline + block layout use to flow around
//! them.

use crate::dimensions::Rect;
use starfish_style::{ClipRadius, ClipShape, LengthPct};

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
    /// `shape-outside` basic shape (E65-M1), resolved against `rect`. Only
    /// `Circle` narrows the exclusion band this milestone; other shapes / `None`
    /// fall back to the rect edge.
    shape: Option<ClipShape>,
    /// `shape-margin` (E65-M3) in px: inflates the shape's exclusion outward.
    /// No effect without a `shape` (per spec). 0 by default → no change.
    shape_margin: f32,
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

/// Resolve a `<length-percentage>` against `basis` (matches the paint crate's
/// `resolve_lp`).
fn resolve_lp(v: LengthPct, basis: f32) -> f32 {
    match v {
        LengthPct::Px(p) => p,
        LengthPct::Percent(p) => p / 100.0 * basis,
    }
}

/// Resolve a circle radius in a `w`×`h` reference box with center `(cx, cy)`
/// (matches the paint crate's `resolve_circle_radius`; percentage radius uses
/// the CSS Shapes formula `p · sqrt(w²+h²)/√2`).
fn resolve_circle_radius(r: ClipRadius, w: f32, h: f32, cx: f32, cy: f32) -> f32 {
    match r {
        ClipRadius::Length(LengthPct::Px(v)) => v,
        ClipRadius::Length(LengthPct::Percent(p)) => {
            p / 100.0 * (w * w + h * h).sqrt() / std::f32::consts::SQRT_2
        }
        ClipRadius::ClosestSide => cx.min(w - cx).min(cy).min(h - cy).max(0.0),
        ClipRadius::FarthestSide => cx.max(w - cx).max(cy).max(h - cy),
    }
}

/// The circle's horizontal extent at band `[y, y+height)`, resolved in the
/// float's margin box `rect`. Returns `Some((left_edge, right_edge))` in
/// absolute coords when the band overlaps the circle's vertical span, else
/// `None` (the circle excludes nothing for that band).
fn circle_extent_at(rect: &Rect, r: ClipRadius, cx: LengthPct, cy: LengthPct, y: f32, height: f32) -> Option<(f32, f32)> {
    let clx = resolve_lp(cx, rect.width);
    let cly = resolve_lp(cy, rect.height);
    let rad = resolve_circle_radius(r, rect.width, rect.height, clx, cly);
    let cx_abs = rect.x + clx;
    let cy_abs = rect.y + cly;
    let (top, bottom) = (cy_abs - rad, cy_abs + rad);
    let band_bottom = if height <= 0.0 { y } else { y + height };
    // No vertical overlap with the circle's span → no exclusion.
    if band_bottom < top || y > bottom {
        return None;
    }
    // Evaluate the half-width at the band y nearest the circle center (the
    // widest extent over the band = most conservative exclusion).
    let y_eval = cy_abs.clamp(y, band_bottom);
    let dy = y_eval - cy_abs;
    let dx = (rad * rad - dy * dy).max(0.0).sqrt();
    Some((cx_abs - dx, cx_abs + dx))
}

/// Resolve an ellipse axis radius (`rx`/`ry`) against a single dimension `dim`
/// with axis center `c` (`ClosestSide`/`FarthestSide` measure along that axis
/// only, unlike the diagonal circle formula).
fn resolve_ellipse_radius(r: ClipRadius, dim: f32, c: f32) -> f32 {
    match r {
        ClipRadius::Length(lp) => resolve_lp(lp, dim),
        ClipRadius::ClosestSide => c.min(dim - c).max(0.0),
        ClipRadius::FarthestSide => c.max(dim - c),
    }
}

/// The ellipse's horizontal extent at band `[y, y+height)`, resolved in the
/// float's margin box `rect`. `rx` resolves against width, `ry` against height.
/// Returns `Some((left_edge, right_edge))` in absolute coords when the band
/// overlaps the ellipse's vertical span, else `None`.
fn ellipse_extent_at(rect: &Rect, rx: ClipRadius, ry: ClipRadius, cx: LengthPct, cy: LengthPct, y: f32, height: f32) -> Option<(f32, f32)> {
    let clx = resolve_lp(cx, rect.width);
    let cly = resolve_lp(cy, rect.height);
    let radx = resolve_ellipse_radius(rx, rect.width, clx);
    let rady = resolve_ellipse_radius(ry, rect.height, cly);
    let cx_abs = rect.x + clx;
    let cy_abs = rect.y + cly;
    let (top, bottom) = (cy_abs - rady, cy_abs + rady);
    let band_bottom = if height <= 0.0 { y } else { y + height };
    if band_bottom < top || y > bottom {
        return None;
    }
    // Widest extent over the band = center y clamped into the band.
    let y_eval = cy_abs.clamp(y, band_bottom);
    let dx = if rady > 0.0 {
        let t = (y_eval - cy_abs) / rady;
        radx * (1.0 - t * t).max(0.0).sqrt()
    } else {
        0.0
    };
    Some((cx_abs - dx, cx_abs + dx))
}

/// The inset rectangle's horizontal extent at band `[y, y+height)`, resolved in
/// the float's margin box `rect`. The extent is constant over the band (the
/// inset rect edges); corner rounding (`inset(... round ...)`) is ignored
/// (documented MVP). Returns `None` when the band does not overlap the inset
/// rect's vertical span (so the margin above/below the inset excludes nothing).
fn inset_extent_at(rect: &Rect, top: LengthPct, right: LengthPct, bottom: LengthPct, left: LengthPct, y: f32, height: f32) -> Option<(f32, f32)> {
    let inset_left_x = rect.x + resolve_lp(left, rect.width);
    let inset_right_x = rect.x + rect.width - resolve_lp(right, rect.width);
    let inset_top_y = rect.y + resolve_lp(top, rect.height);
    let inset_bottom_y = rect.y + rect.height - resolve_lp(bottom, rect.height);
    let band_bottom = if height <= 0.0 { y } else { y + height };
    if band_bottom < inset_top_y || y > inset_bottom_y {
        return None;
    }
    Some((inset_left_x, inset_right_x))
}

/// The polygon's conservative horizontal extent at band `[y, y+height)`,
/// resolved in the float's margin box `rect`. Each vertex `(lx, ly)` resolves
/// to absolute `(rect.x + resolve_lp(lx, width), rect.y + resolve_lp(ly,
/// height))`. The extent is the polygon's min/max x over every edge crossing
/// (or vertex inside) the horizontal strip — the conservative bound so inline
/// text never overlaps the polygon. Returns `None` when no edge/vertex touches
/// the strip (the polygon covers nothing for that band).
fn polygon_extent_at(verts: &[(LengthPct, LengthPct)], rect: &Rect, y: f32, height: f32) -> Option<(f32, f32)> {
    if verts.len() < 2 {
        return None;
    }
    let pts: Vec<(f32, f32)> = verts
        .iter()
        .map(|(lx, ly)| (rect.x + resolve_lp(*lx, rect.width), rect.y + resolve_lp(*ly, rect.height)))
        .collect();
    let band_bottom = if height <= 0.0 { y } else { y + height };
    let mut min_x = f32::INFINITY;
    let mut max_x = f32::NEG_INFINITY;
    // Each vertex inside the strip contributes its x.
    for &(vx, vy) in &pts {
        if vy >= y && vy <= band_bottom {
            min_x = min_x.min(vx);
            max_x = max_x.max(vx);
        }
    }
    // Each edge whose y-range overlaps the strip contributes the x's at its
    // clipped y-endpoints.
    let n = pts.len();
    for i in 0..n {
        let (x0, y0) = pts[i];
        let (x1, y1) = pts[(i + 1) % n];
        let (e_top, e_bottom) = (y0.min(y1), y0.max(y1));
        if e_bottom < y || e_top > band_bottom {
            continue;
        }
        if (y1 - y0).abs() < f32::EPSILON {
            // Horizontal edge inside the strip: both endpoints count.
            min_x = min_x.min(x0).min(x1);
            max_x = max_x.max(x0).max(x1);
            continue;
        }
        let yc_top = e_top.max(y);
        let yc_bottom = e_bottom.min(band_bottom);
        for &yc in &[yc_top, yc_bottom] {
            let xc = x0 + (x1 - x0) * (yc - y0) / (y1 - y0);
            min_x = min_x.min(xc);
            max_x = max_x.max(xc);
        }
    }
    if min_x > max_x {
        return None;
    }
    Some((min_x, max_x))
}

/// The shape's `(left_edge, right_edge)` over band `[y, y+height)`, with
/// `shape-margin` applied: the band is grown by `shape_margin` on each vertical
/// side (so the strip just above/below the shape is also excluded) and the
/// resulting horizontal edges are pushed outward by `shape_margin`. Returns
/// `None` when the float has no shape, or the shape excludes nothing for the
/// (margin-grown) band.
fn shape_extent_at(f: &PlacedFloat, y: f32, height: f32) -> Option<(f32, f32)> {
    let m = if f.shape.is_some() { f.shape_margin } else { 0.0 };
    // Grow the band by shape_margin vertically so the margin band above/below
    // the shape is excluded too.
    let gy = y - m;
    let gh = height + 2.0 * m;
    let extent = match &f.shape {
        Some(ClipShape::Circle { r, cx, cy }) => circle_extent_at(&f.rect, *r, *cx, *cy, gy, gh),
        Some(ClipShape::Ellipse { rx, ry, cx, cy }) => ellipse_extent_at(&f.rect, *rx, *ry, *cx, *cy, gy, gh),
        Some(ClipShape::Inset { top, right, bottom, left }) => {
            inset_extent_at(&f.rect, *top, *right, *bottom, *left, gy, gh)
        }
        Some(ClipShape::Polygon(verts)) => polygon_extent_at(verts, &f.rect, gy, gh),
        _ => return None,
    }?;
    // Inflate the horizontal edges outward by shape_margin.
    Some((extent.0 - m, extent.1 + m))
}

/// The float's effective right edge (its inner edge for a left float) at band
/// `[y, y+height)`: the shape edge (+ `shape-margin`) for a shaped float, else
/// the rect edge. Returns `None` when the float excludes nothing for that band.
fn left_edge_at(f: &PlacedFloat, y: f32, height: f32) -> Option<f32> {
    match f.shape {
        Some(_) => shape_extent_at(f, y, height).map(|(_, right)| right),
        None => Some(f.rect.x + f.rect.width),
    }
}

/// The float's effective left edge (its inner edge for a right float) at band
/// `[y, y+height)`: the shape edge (− `shape-margin`) for a shaped float, else
/// the rect edge. Returns `None` when the float excludes nothing for that band.
fn right_edge_at(f: &PlacedFloat, y: f32, height: f32) -> Option<f32> {
    match f.shape {
        Some(_) => shape_extent_at(f, y, height).map(|(left, _)| left),
        None => Some(f.rect.x),
    }
}

impl FloatContext {
    /// Left inset at band `[y, y+height)`: how far in from `cb_left` content must
    /// start because of left floats overlapping that band.
    pub(crate) fn left_offset(&self, y: f32, height: f32, cb_left: f32) -> f32 {
        let mut inset = 0.0f32;
        for f in &self.floats {
            if f.side == FloatSide::Left && overlaps(&f.rect, y, height) {
                if let Some(edge) = left_edge_at(f, y, height) {
                    inset = inset.max(edge - cb_left);
                }
            }
        }
        inset.max(0.0)
    }

    /// Right inset at band `[y, y+height)`: how far in from `cb_right` content
    /// must stop because of right floats overlapping that band.
    pub(crate) fn right_offset(&self, y: f32, height: f32, cb_right: f32) -> f32 {
        let mut inset = 0.0f32;
        for f in &self.floats {
            if f.side == FloatSide::Right && overlaps(&f.rect, y, height) {
                if let Some(edge) = right_edge_at(f, y, height) {
                    inset = inset.max(cb_right - edge);
                }
            }
        }
        inset.max(0.0)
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

    /// Record a placed float (margin-box rect in absolute coords) with an
    /// optional `shape-outside` shape resolved against that rect and a
    /// `shape-margin` (px) that inflates the shape's exclusion outward.
    pub(crate) fn add(&mut self, side: FloatSide, rect: Rect, shape: Option<ClipShape>, shape_margin: f32) {
        self.floats.push(PlacedFloat { side, rect, shape, shape_margin });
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
        fc.add(FloatSide::Left, rect(0.0, 0.0, 100.0, 100.0), Some(circle_full()), 0.0);
        // Band through the center → full rect edge (right edge = 100).
        let center = fc.left_offset(50.0, 0.0, 0.0);
        assert!((center - 100.0).abs() < 0.01, "center inset = {center}");
        // Band near the top → narrower exclusion (< full width).
        let near_top = fc.left_offset(10.0, 0.0, 0.0);
        assert!(near_top < center, "near_top {near_top} should be < center {center}");
        assert!(near_top > 0.0);
        // Symmetric near the bottom.
        let near_bottom = fc.left_offset(90.0, 0.0, 0.0);
        assert!((near_top - near_bottom).abs() < 0.01);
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
        fc.add(FloatSide::Left, rect(0.0, 0.0, 100.0, 100.0), Some(shape), 0.0);
        assert_eq!(fc.left_offset(50.0, 0.0, 0.0), 0.0);
        // But a band through the circle still excludes.
        assert!(fc.left_offset(10.0, 0.0, 0.0) > 0.0);
    }

    // (4) A shapeless float is unchanged: rect edges.
    #[test]
    fn shapeless_float_uses_rect_edge() {
        let mut fc = FloatContext::default();
        fc.add(FloatSide::Left, rect(0.0, 0.0, 80.0, 100.0), None, 0.0);
        assert_eq!(fc.left_offset(0.0, 100.0, 0.0), 80.0);

        let mut rc = FloatContext::default();
        rc.add(FloatSide::Right, rect(200.0, 0.0, 80.0, 100.0), None, 0.0);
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
        fc.add(FloatSide::Left, rect(0.0, 0.0, 100.0, 100.0), Some(shape), 0.0);
        // cx_abs=50, full rx → right edge 80; cb_left=0.
        let center = fc.left_offset(50.0, 0.0, 0.0);
        assert!((center - 80.0).abs() < 0.01, "center inset = {center}");
        // Near top/bottom of the ellipse → narrower than full rx.
        let near_top = fc.left_offset(10.0, 0.0, 0.0);
        assert!(near_top < center && near_top > 0.0, "near_top = {near_top}");
        let near_bottom = fc.left_offset(90.0, 0.0, 0.0);
        assert!((near_top - near_bottom).abs() < 0.01);
        // ry=50 → span y∈[0,100]; a zero-height band just past it excludes nothing.
        // Make a shorter ellipse to test the outside-span case cleanly.
        let mut fc2 = FloatContext::default();
        let short = ClipShape::Ellipse {
            rx: ClipRadius::Length(LengthPct::Px(30.0)),
            ry: ClipRadius::Length(LengthPct::Px(10.0)),
            cx: LengthPct::Percent(50.0),
            cy: LengthPct::Px(20.0),
        };
        fc2.add(FloatSide::Left, rect(0.0, 0.0, 100.0, 100.0), Some(short), 0.0);
        // span y∈[10,30]; band at y=60 outside → 0.
        assert_eq!(fc2.left_offset(60.0, 0.0, 0.0), 0.0);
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
        };
        fc.add(FloatSide::Left, rect(0.0, 0.0, 100.0, 100.0), Some(shape), 0.0);
        // Band within [20,80]: right edge = 0 + 100 - 20 = 80; cb_left=0.
        let inside = fc.left_offset(50.0, 0.0, 0.0);
        assert!((inside - 80.0).abs() < 0.01, "inside inset = {inside}");
        // Band above the inset top (y=10, in [0,20)) → no exclusion.
        assert_eq!(fc.left_offset(10.0, 0.0, 0.0), 0.0);
    }

    // Right-side circle mirrors the left behavior.
    #[test]
    fn circle_right_narrows_away_from_center() {
        let mut fc = FloatContext::default();
        // Float at x∈[200,300], cb_right=300, circle center (250,50) r=50.
        fc.add(FloatSide::Right, rect(200.0, 0.0, 100.0, 100.0), Some(circle_full()), 0.0);
        let center = fc.right_offset(50.0, 0.0, 300.0);
        assert!((center - 100.0).abs() < 0.01, "center inset = {center}");
        let near_top = fc.right_offset(10.0, 0.0, 300.0);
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
        fc.add(FloatSide::Left, rect(0.0, 0.0, 100.0, 100.0), Some(tri), 0.0);
        // Band near the top covers y∈[0,10): top edge runs to x=100.
        let near_top = fc.left_offset(0.0, 10.0, 0.0);
        // Band near the bottom covers y∈[90,100): hypotenuse x is ~0..10.
        let near_bottom = fc.left_offset(90.0, 10.0, 0.0);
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
        };
        let mut fc0 = FloatContext::default();
        fc0.add(FloatSide::Left, rect(0.0, 0.0, 100.0, 100.0), Some(inset()), 0.0);
        let base = fc0.left_offset(50.0, 0.0, 0.0);

        let mut fc1 = FloatContext::default();
        fc1.add(FloatSide::Left, rect(0.0, 0.0, 100.0, 100.0), Some(inset()), 10.0);
        let inflated = fc1.left_offset(50.0, 0.0, 0.0);

        assert!((base - 80.0).abs() < 0.01, "base = {base}");
        assert!((inflated - base - 10.0).abs() < 0.01, "inflated {inflated} vs base {base}");
    }
}
