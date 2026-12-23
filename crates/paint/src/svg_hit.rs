//! E156-M3: which of the shapes in an `<svg>` is at a point. The walk that paints
//! them (`display::walk_svg`) collects their areas here in place of painting.

use std::cell::RefCell;

use starfish_dom::{Document, NodeId};
use starfish_layout::{BoxKind, Rect};
use starfish_style::{PointerEvents, StyledTree, Visibility};
use tiny_skia::{FillRule, Mask, Path, Transform};

use crate::display::{self, ClipGeom, SvgFillRule, SvgGeom};
use crate::{frames, image_store::ImageStore, order, raster, FontDb, Page};

thread_local! {
    static AREAS: RefCell<Option<Vec<Area>>> = const { RefCell::new(None) };
}

/// Where a shape is hit, in the space of its `<svg>` box.
#[derive(Clone)]
pub(crate) struct Area {
    node: NodeId,
    path: Path,
    to: Transform,
    fill: Option<SvgFillRule>,
    stroke: Option<tiny_skia::Stroke>,
    /// The stroke is as wide as it is whatever the scale.
    fixed: bool,
    clips: Vec<Vec<ClipGeom>>,
}

/// What of a shape is hit: (its fill, its stroke).
pub(crate) type Parts = (Option<SvgFillRule>, Option<(tiny_skia::Stroke, bool)>);

pub(crate) fn collecting() -> bool {
    AREAS.with_borrow(Option::is_some)
}

/// Run `f`, which measures by painting, as if nothing was collected.
pub(crate) fn aside<R>(f: impl FnOnce() -> R) -> R {
    let was = AREAS.take();
    let out = f();
    AREAS.set(was);
    out
}

/// What the property lets be hit of a shape that has a fill and a stroke as `painted`
/// says (SVG 2 §16.5).
pub(crate) fn takes(styled: &StyledTree, node: NodeId, painted: (bool, bool)) -> (bool, bool) {
    use PointerEvents::*;
    let Some(s) = styled.get(node) else { return painted };
    let shown = s.visibility == Visibility::Visible;
    match s.pointer_events {
        None => (false, false),
        Auto | Visiblepainted => (shown && painted.0, shown && painted.1),
        Visiblefill => (shown, false),
        Visiblestroke => (false, shown),
        Visible => (shown, shown),
        Painted => painted,
        Fill => (true, false),
        Stroke => (false, true),
        All => (true, true),
        // shortcut: the shape, not the box around it; make it that when a page asks.
        BoundingBox => (true, false),
    }
}

pub(crate) fn add(node: NodeId, geom: &SvgGeom, to: [f32; 6], (fill, stroke): Parts) {
    let Some(path) = raster::svg_path(geom) else { return };
    if fill.is_none() && stroke.is_none() {
        return;
    }
    let fixed = stroke.as_ref().is_some_and(|s| s.1);
    let stroke = stroke.map(|s| s.0);
    let to = display::to_transform(to);
    let area = Area { node, path, to, fill, stroke, fixed, clips: Vec::new() };
    AREAS.with_borrow_mut(|a| a.iter_mut().for_each(|a| a.push(area.clone())));
}

/// Run `walk` and change the areas it added.
pub(crate) fn within(walk: impl FnOnce(), change: impl Fn(&mut Area)) {
    let count = || AREAS.with_borrow(|a| a.as_ref().map_or(0, Vec::len));
    let from = count();
    walk();
    AREAS.with_borrow_mut(|a| a.iter_mut().flat_map(|a| &mut a[from..]).for_each(change));
}

impl Area {
    pub(crate) fn clip(&mut self, by: &[ClipGeom]) {
        self.clips.push(by.to_vec());
    }

    /// SVG 2 §5.6.3: an event at what a `<use>` shows is one at the `<use>`.
    pub(crate) fn of(&mut self, node: NodeId) {
        self.node = node;
    }

    fn has(&self, at: (f32, f32)) -> bool {
        let clipped = |c: &Vec<ClipGeom>| {
            c.iter().any(|(geom, m, rule)| {
                let path = raster::svg_path(geom);
                path.is_some_and(|p| inside(&p, display::to_transform(*m), *rule, at))
            })
        };
        let stroked = || {
            let line = self.stroke.as_ref()?;
            let (path, to) = if self.fixed {
                (self.path.clone().transform(self.to)?, Transform::identity())
            } else {
                (self.path.clone(), self.to)
            };
            let path = match &line.dash {
                Some(d) => path.dash(d, 1.0)?,
                None => path,
            };
            Some(inside(&path.stroke(line, 1.0)?, to, SvgFillRule::NonZero, at))
        };
        (self.fill.is_some_and(|rule| inside(&self.path, self.to, rule, at)) || stroked() == Some(true))
            && self.clips.iter().all(clipped)
    }
}

/// Whether `at` is in `path`: painted on one pixel around it.
fn inside(path: &Path, to: Transform, rule: SvgFillRule, at: (f32, f32)) -> bool {
    let Some(path) = path.clone().transform(to) else { return false };
    let b = path.bounds();
    if at.0 < b.left() || at.0 > b.right() || at.1 < b.top() || at.1 > b.bottom() {
        return false;
    }
    let Some(mut pixel) = Mask::new(1, 1) else { return false };
    let rule = match rule {
        SvgFillRule::NonZero => FillRule::Winding,
        SvgFillRule::EvenOdd => FillRule::EvenOdd,
    };
    pixel.fill_path(&path, rule, false, Transform::from_translate(0.5 - at.0, 0.5 - at.1));
    pixel.data()[0] != 0
}

/// The shapes at the point `at` of the `<svg>` `svg`, whose content box is `content`,
/// the topmost last.
pub(crate) fn shapes_at(
    doc: &Document,
    styled: &StyledTree,
    fonts: &FontDb,
    svg: NodeId,
    content: Rect,
    at: (f32, f32),
) -> Vec<NodeId> {
    /// Ends the collecting also when the walk panics, which a page survives.
    struct End;
    impl Drop for End {
        fn drop(&mut self) {
            AREAS.take();
        }
    }
    let _end = End;
    AREAS.set(Some(Vec::new()));
    let images = ImageStore::new(starfish_net::Url::parse("about:blank").expect("a URL"), &starfish_net::LocalLoader);
    let unit = [1.0, 0.0, 0.0, 1.0, 0.0, 0.0];
    display::paint_svg(doc, styled, fonts, &images, svg, content, unit, &mut Vec::new());
    let areas = AREAS.take().unwrap_or_default();
    areas.into_iter().filter(|a| a.has(at)).map(|a| a.node).collect()
}

impl Page<'_> {
    /// The shape of the `<svg>` `svg` at a point of the page as last rendered.
    pub fn shape_at(&self, svg: NodeId, at: (f32, f32)) -> Option<NodeId> {
        if let Some(found) = frames::peek_node(self, svg, |p, n| {
            p.shape_at(n, frames::page_point(self, svg, at))
        }) {
            return found; // E99-M5
        }
        let (geometry, frame) = (self.geometry.borrow(), self.frame.borrow());
        let (root, styled) = (geometry.as_ref()?.root(), &frame.as_ref()?.styled);
        let mut found = None;
        order::each(root, styled, &self.doc, &mut |b, sp| {
            if b.kind() == BoxKind::Svg && b.style.node() == svg {
                found = sp.back(at).map(|at| (b.dimensions().content, at));
            }
            found.is_none()
        });
        let (content, at) = found?;
        shapes_at(&self.doc, styled, &self.fonts, svg, content, at).pop()
    }
}
