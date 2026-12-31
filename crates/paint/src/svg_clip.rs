//! E212-M5: `clip-path` in SVG (CSS Masking 1 §5): a basic shape on an SVG element, and
//! what is in a `<clipPath>`: shapes, text and `<use>`, which may be clipped themselves.

use starfish_dom::{Document, NodeId};
use starfish_layout::shape::{shape_path_data, shape_perimeter};
use starfish_layout::Rect;
use starfish_style::{ClipGeometryBox, ClipShape, Display, Rgba, StyledTree, Visibility};
use tiny_skia::Transform;

use crate::display::{
    attr_f, build_geom, emit_svg_text, geom_bbox, percent, rect_geom, svg_box, svg_cmds_bounds, svg_find_by_id, svg_prop, svg_space,
    svg_text_box, to_transform, walk_svg_unclipped, ClipGeom, GradientRegistry, PaintCmd, SvgCtx, SvgFillRule,
    SvgGeom, SvgLineCap, SvgLineJoin, SvgPaint, SVG_USE_DEPTH_CAP, UNIT,
};
use crate::font::FontDb;
use crate::image_store::ImageStore;
use crate::svg_path::{parse_path_data, points_to_ops};

/// What the clips of an element are made from.
pub(crate) struct Clipper<'a> {
    pub doc: &'a Document,
    pub styled: &'a StyledTree,
    pub fonts: &'a FontDb,
    pub images: &'a ImageStore<'a>,
    pub ctx: &'a SvgCtx,
    pub grads: &'a GradientRegistry,
    pub depth: usize,
    /// The `<clipPath>`s it is in: none is part of itself.
    pub open: Vec<NodeId>,
}

/// One thing in a `<clipPath>`: what clips it, and what it covers, in white.
type Part = (Vec<PaintCmd>, Vec<PaintCmd>);

pub(crate) const WHITE: Rgba = Rgba { r: 255, g: 255, b: 255, a: 255 };

/// The shapes a clip is made of.
// shortcut: for what the pointer hits, text clips nothing and shapes clipped themselves
// count whole; test the clips within when a page has such a target.
pub(crate) fn geoms(clip: &PaintCmd) -> Vec<ClipGeom> {
    match clip {
        PaintCmd::PushSvgClip { geoms } => geoms.clone(),
        PaintCmd::PushSvgMask { mask_cmds } => shapes(mask_cmds).collect(),
        _ => Vec::new(),
    }
}

fn shapes(cmds: &[PaintCmd]) -> impl Iterator<Item = ClipGeom> + '_ {
    cmds.iter().filter_map(|c| match c {
        PaintCmd::SvgShape { geom, transform, fill_rule, .. } => Some((geom.clone(), *transform, *fill_rule)),
        _ => None,
    })
}

fn then(m: [f32; 6], t: Transform) -> [f32; 6] {
    let t = to_transform(m).pre_concat(t);
    [t.sx, t.ky, t.kx, t.sy, t.tx, t.ty]
}

impl Clipper<'_> {
    /// The clips of the SVG element `id`, whose user space is `eff`: each begins with a
    /// command of these and ends with a `PopClip`.
    pub(crate) fn of(&mut self, id: NodeId, eff: [f32; 6]) -> Vec<PaintCmd> {
        let (doc, styled) = (self.doc, self.styled);
        self.clips(id, id, eff, &|c, stroked| {
            match doc.tag_name(id) {
                Some("text") if !stroked => svg_text_box(doc, styled, c.fonts, id, id, c.ctx).unwrap_or_default(),
                Some(tag) if stroked && c.depth < SVG_USE_DEPTH_CAP => crate::svg_hit::aside(|| {
                    let (ctx, mut cmds) = (c.ctx, Vec::new());
                    walk_svg_unclipped(doc, styled, c.fonts, c.images, id, tag, UNIT, ctx, c.grads, c.depth + 1, &mut cmds);
                    for c in &mut cmds {
                        if let PaintCmd::SvgShape { bbox: b, stroke: Some(_), stroke_width: w, .. } = c {
                            // shortcut: not how far a corner or an end of a line reaches.
                            *b = Rect { x: b.x - *w / 2.0, y: b.y - *w / 2.0, width: b.width + *w, height: b.height + *w };
                        }
                    }
                    svg_cmds_bounds(&cmds).unwrap_or_default()
                }),
                _ => svg_box(doc, styled, c.fonts, c.images, id, c.ctx, c.grads, c.depth),
            }
        })
    }

    /// The same for the `url()` of a box; `rect`: its reference box.
    pub(crate) fn of_box(&mut self, url: &str, rect: Rect) -> Vec<PaintCmd> {
        let Some(cp) = self.named(url) else { return Vec::new() };
        self.path(cp, [1.0, 0.0, 0.0, 1.0, rect.x, rect.y], &|_, _| Rect { x: 0.0, y: 0.0, ..rect })
    }

    /// The `<clipPath>` a `url()` names, if it can be used here.
    fn named(&self, url: &str) -> Option<NodeId> {
        let cp = svg_find_by_id(self.doc, url.strip_prefix('#')?)?;
        let usable = self.doc.tag_name(cp) == Some("clipPath") && !self.open.contains(&cp);
        (usable && self.open.len() < SVG_USE_DEPTH_CAP).then_some(cp)
    }

    /// The clips `by` has, of something in the user space `eff` with the box `bbox`.
    fn clips(&mut self, by: NodeId, of: NodeId, eff: [f32; 6], bbox: &dyn Fn(&Self, bool) -> Rect) -> Vec<PaintCmd> {
        let style = self.styled.get(by).filter(|s| s.clip_path.is_some() || s.clip_geometry_box.is_some());
        let value = match style {
            Some(s) => Some((s.clip_path.clone(), s.clip_geometry_box)),
            None if self.styled.get(by).is_some() => None,
            None => svg_prop(self.doc, self.styled, by, "clip-path")
                .and_then(|v| starfish_style::clip_path_attribute(&v)),
        };
        let Some((shape, area)) = value else { return Vec::new() };
        if let Some(ClipShape::Url(url)) = &shape {
            return self.named(url).map_or(Vec::new(), |cp| self.path(cp, eff, bbox));
        }
        let r = match area.unwrap_or(ClipGeometryBox::BorderBox) {
            ClipGeometryBox::ViewBox => {
                let side = |name| percent(self.doc, of, name, "100%");
                Rect { x: 0.0, y: 0.0, width: side("width"), height: side("height") }
            }
            ClipGeometryBox::FillBox | ClipGeometryBox::ContentBox | ClipGeometryBox::PaddingBox => bbox(self, false),
            _ => bbox(self, true),
        };
        let (shape, rule) = match shape {
            Some(ClipShape::EvenOdd(s)) => (Some(*s), SvgFillRule::EvenOdd),
            s => (s, SvgFillRule::NonZero),
        };
        let own = Rect { x: 0.0, y: 0.0, ..r };
        let geom = match &shape {
            None => rect_geom(own),
            Some(ClipShape::Circle { r, cx, cy }) => {
                let (cx, cy) = (cx.resolve(own.width), cy.resolve(own.height));
                let r = r.circle((own.width, own.height), (cx, cy));
                SvgGeom::Ellipse { cx, cy, rx: r, ry: r }
            }
            Some(ClipShape::Ellipse { rx, ry, cx, cy }) => {
                let (cx, cy) = (cx.resolve(own.width), cy.resolve(own.height));
                SvgGeom::Ellipse { cx, cy, rx: rx.axis(own.width, cx), ry: ry.axis(own.height, cy) }
            }
            Some(ClipShape::Path(d)) => SvgGeom::Path(parse_path_data(d)),
            Some(ClipShape::Shape(c)) => SvgGeom::Path(parse_path_data(&shape_path_data(c, (own.width, own.height)))),
            // shortcut: not clipped while it changes from one shape to another; mix them as
            // `raster::mix_paths` does when a page animates one in SVG.
            Some(ClipShape::Mix(_)) => return Vec::new(),
            Some(s) => SvgGeom::Path(points_to_ops(&shape_perimeter(s, &own), true)),
        };
        vec![PaintCmd::PushSvgClip { geoms: vec![(geom, then(eff, Transform::from_translate(r.x, r.y)), rule)] }]
    }

    /// The clips the `<clipPath>` `cp` makes.
    fn path(&mut self, cp: NodeId, eff: [f32; 6], bbox: &dyn Fn(&Self, bool) -> Rect) -> Vec<PaintCmd> {
        self.open.push(cp);
        let mut out = self.clips(cp, cp, eff, bbox);
        let mut space = eff;
        if self.doc.get_attribute(cp, "clipPathUnits") == Some("objectBoundingBox") {
            let b = bbox(self, false);
            space = then(eff, Transform::from_row(b.width, 0.0, 0.0, b.height, b.x, b.y));
        }
        let space = svg_space(self.doc, self.styled, cp, space, Rect::default);
        let parts: Vec<Part> = self.doc.children(cp).into_iter().filter_map(|c| self.part(c, space, cp, true)).collect();
        out.push(if parts.iter().all(|p| p.0.is_empty() && matches!(p.1[..], [PaintCmd::SvgShape { .. }])) {
            PaintCmd::PushSvgClip { geoms: parts.iter().flat_map(|p| shapes(&p.1)).collect() }
        } else {
            let mut mask_cmds = Vec::new();
            for (clips, shown) in parts {
                let ends = clips.len();
                mask_cmds.extend(clips);
                mask_cmds.extend(shown);
                mask_cmds.extend(vec![PaintCmd::PopClip; ends]);
            }
            PaintCmd::PushSvgMask { mask_cmds }
        });
        self.open.pop();
        out
    }

    /// What `id`, in the space `parent`, adds to the clip; `within`: where it has a
    /// `clip-rule` from. Containers add nothing, nor does a `<use>` of one.
    fn part(&mut self, id: NodeId, parent: [f32; 6], within: NodeId, uses: bool) -> Option<Part> {
        let (doc, styled) = (self.doc, self.styled);
        let hidden = |s: &starfish_style::ComputedStyle| s.display == Display::None || s.visibility != Visibility::Visible;
        if styled.get(id).is_some_and(hidden) {
            return None;
        }
        match doc.tag_name(id)? {
            "use" if uses => {
                let href = doc.get_attribute(id, "href").or_else(|| doc.get_attribute(id, "xlink:href"))?;
                let target = svg_find_by_id(doc, href.strip_prefix('#')?)?;
                let own = svg_space(doc, styled, id, parent, Rect::default);
                let at = |name| attr_f(doc, styled, id, name);
                let moved = then(own, Transform::from_translate(at("x"), at("y")));
                let (mut clips, shown) = self.part(target, moved, id, false)?;
                clips.splice(0..0, self.of(id, own));
                Some((clips, shown))
            }
            "text" => {
                let bbox = || svg_text_box(doc, styled, self.fonts, id, id, self.ctx).unwrap_or_default();
                let space = svg_space(doc, styled, id, parent, bbox);
                let mut shown = Vec::new();
                let mut ctx = SvgCtx::root();
                ctx.cut = true;
                emit_svg_text(doc, styled, self.fonts, id, space, &ctx, self.grads, &mut shown);
                Some((self.of(id, space), shown))
            }
            _ => {
                let geom = build_geom(doc, styled, id)?;
                let bbox = geom_bbox(&geom);
                let transform = svg_space(doc, styled, id, parent, || bbox);
                let rule = [id, within].into_iter().find_map(|n| svg_prop(doc, styled, n, "clip-rule"));
                let even = rule.is_some_and(|r| r.trim().eq_ignore_ascii_case("evenodd"));
                let shape = PaintCmd::SvgShape {
                    geom,
                    transform,
                    fill: Some(SvgPaint::Color(WHITE)),
                    fill_rule: if even { SvgFillRule::EvenOdd } else { SvgFillRule::NonZero },
                    stroke: None,
                    stroke_width: 0.0,
                    stroke_cap: SvgLineCap::Butt,
                    stroke_join: SvgLineJoin::Miter,
                    stroke_style: Default::default(),
                    bbox,
                };
                Some((self.of(id, transform), vec![shape]))
            }
        }
    }
}
