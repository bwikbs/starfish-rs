//! E234-M4: the pictures of a view transition (CSS View Transitions 1 §7.2). They are kept as
//! display lists: one that is shown larger is as sharp as the page.

use starfish_dom::{Document, NodeId};
use starfish_layout::{BoxKind, BoxStyleRef, LayoutBox, Rect};
use starfish_style::{BlendMode, Visibility};

use crate::display::{self, PaintCmd, Painter};
use crate::image_store::ImageStore;

/// What an element looked like, and the corner of its border box there.
struct Picture {
    cmds: Vec<PaintCmd>,
    origin: (f32, f32),
}

/// The box of the pseudo-element `::view-transition`.
pub(crate) fn root_box<'a>(b: &'a LayoutBox, doc: &Document) -> Option<&'a LayoutBox> {
    let root = doc.transition()?.root?;
    b.children().iter().rev().find_map(|c| match c.style {
        BoxStyleRef::Node(n) if n == root => Some(c),
        // (What is beside the blocks is in an anonymous one.)
        BoxStyleRef::Anonymous(_) => root_box(c, doc),
        _ => None,
    })
}

/// Whether `b` is painted in a picture, or on its own after the page.
pub(crate) fn elsewhere(b: &LayoutBox, doc: &Document) -> bool {
    let (Some(t), &BoxStyleRef::Node(n)) = (doc.transition(), &b.style) else { return false };
    t.root == Some(n) || t.takes(n)
}

/// The boxes of the element `n`: one for each line an inline one is on.
fn boxes<'a>(b: &'a LayoutBox, n: NodeId, out: &mut Vec<&'a LayoutBox>) {
    let own = b.style == BoxStyleRef::Node(n) && !matches!(b.kind(), BoxKind::LineBox | BoxKind::TextRun);
    if own {
        return out.push(b);
    }
    b.children().iter().for_each(|c| boxes(c, n, out));
}

impl Painter<'_, '_> {
    fn picture(&self, element: NodeId) -> Option<Picture> {
        let mut cmds = Vec::new();
        let mut inner = Painter { out: &mut cmds, ends: Vec::new(), picture: Some(element), ..*self };
        if element == self.page.style.node() {
            let (x, y) = self.doc.window_scroll.get();
            display::emit_page(&mut inner);
            let rect = Rect { x, y, width: self.window.0, height: self.window.1 };
            if !self.doc.see_through.get() {
                let dark = self.styled.get(element).is_some_and(|s| s.dark);
                let base = starfish_css::dark_system_color("canvas").filter(|_| dark).unwrap_or(crate::svg_clip::WHITE);
                cmds.insert(0, PaintCmd::FillRect { rect, color: base, radius: [0.0; 4].into(), blend: BlendMode::Normal });
            }
            cmds.insert(0, PaintCmd::PushClip { rect, radius: [0.0; 4].into() });
            cmds.push(PaintCmd::PopClip);
            return Some(Picture { cmds, origin: (x, y) });
        }
        let mut all = Vec::new();
        boxes(self.page, element, &mut all);
        let at = all.first()?.dimensions().border_box();
        for b in all {
            crate::order::walk_one(b, self.styled, self.doc, &mut inner);
        }
        Some(Picture { cmds, origin: (at.x, at.y) })
    }

    /// The picture that `b` is there for, if it is of the transition.
    pub(crate) fn show_picture(&mut self, b: &LayoutBox) {
        let Some(t) = self.doc.transition().filter(|_| b.kind() == BoxKind::Canvas) else { return };
        let n = b.style.node();
        let kept = t.pictures.iter().find(|p| p.0 == n).and_then(|p| p.1.downcast_ref::<Picture>());
        let live = || self.picture(t.taken.iter().find(|p| p.1 == n)?.0);
        let now = if kept.is_none() { live() } else { None };
        let (Some(picture), Some(style)) = (kept.or(now.as_ref()), self.styled.get(n)) else { return };
        let side = |name| self.doc.get_attribute(n, name).and_then(|v| v.parse::<f32>().ok()).unwrap_or(0.0);
        let (w, h) = (side("width"), side("height"));
        let dest = b.dimensions().content;
        if style.visibility != Visibility::Visible || w <= 0.0 || h <= 0.0 || dest.width <= 0.0 || dest.height <= 0.0 {
            return;
        }
        let at = display::fitted_at(dest, starfish_layout::NaturalSize::of(w, h), style);
        let (sx, sy) = (at.width / w, at.height / h);
        let matrix = [sx, 0.0, 0.0, sy, at.x - picture.origin.0 * sx, at.y - picture.origin.1 * sy];
        // (What is clipped is no box in it, which `clip_of` goes by.)
        let edge = || (b.clip_edge(self.styled), display::Radii::from([0.0; 4]));
        let clip = display::clip_of(b, self.styled).or_else(|| (!b.overflow(self.styled).visible()).then(edge));
        self.out.extend(clip.map(|(rect, radius)| PaintCmd::PushClip { rect, radius }));
        self.out.push(PaintCmd::PushTransform { matrix });
        self.out.extend(picture.cmds.iter().cloned());
        self.out.push(PaintCmd::PopTransform);
        self.out.extend(clip.map(|_| PaintCmd::PopClip));
    }
}

/// What the page looks like (`None`), or an element of it.
#[cfg(feature = "js")]
pub(crate) fn capture(painter: &Painter, of: Option<NodeId>) -> Option<std::rc::Rc<dyn std::any::Any>> {
    let picture = match of {
        Some(n) => painter.picture(n)?,
        None => {
            let mut cmds = Vec::new();
            display::emit_all(&mut Painter { out: &mut cmds, ends: Vec::new(), ..*painter });
            Picture { cmds, origin: (0.0, 0.0) }
        }
    };
    Some(std::rc::Rc::new(picture))
}

/// What the page goes on to show while its rendering is suppressed.
pub(crate) fn held(doc: &Document) -> Option<Vec<PaintCmd>> {
    let held = doc.transition()?.held.as_ref()?;
    Some(held.downcast_ref::<Picture>()?.cmds.clone())
}

/// The images in the pictures that are kept.
// shortcut: a frame in an old picture shows what the frame is now; keep its pixels when a page
// with one is found.
pub(crate) fn decode(doc: &Document, images: &mut ImageStore) {
    fn go(cmds: &[PaintCmd], images: &mut ImageStore) {
        for c in cmds {
            match c {
                PaintCmd::ImageBlit { src, .. } if !src.starts_with(crate::frames::FRAME_SCHEME) => drop(images.get(src)),
                PaintCmd::Tiles { image, .. } => go(std::slice::from_ref(image), images),
                PaintCmd::PushLayer { mask: Some(m), .. } => m.layers.iter().for_each(|l| go(&l.cmds, images)),
                _ => {}
            }
        }
    }
    let Some(t) = doc.transition() else { return };
    for p in t.pictures.iter().map(|p| &p.1).chain(&t.held) {
        p.downcast_ref::<Picture>().into_iter().for_each(|p| go(&p.cmds, images));
    }
}

/// Without the layers that only hold things together, where nothing in them blends with what
/// is there: each one rounds the colours.
pub(crate) fn flatten(cmds: &mut Vec<PaintCmd>) {
    let blends = |c: &PaintCmd| match c {
        PaintCmd::PushLayer { blend, .. } | PaintCmd::FillRect { blend, .. } | PaintCmd::ImageBlit { blend, .. } => *blend != BlendMode::Normal,
        PaintCmd::ApplyBackdropFilter { .. } => true,
        _ => false,
    };
    let plain = |c: &PaintCmd| matches!(c, PaintCmd::PushLayer { opacity, filter, blend: BlendMode::Normal, mask: None } if *opacity == 1.0 && filter.is_empty());
    let mut open: Vec<(usize, bool)> = Vec::new();
    let mut gone = std::collections::HashSet::new();
    for (i, c) in cmds.iter().enumerate() {
        if blends(c) {
            open.iter_mut().for_each(|o| o.1 = true);
        }
        match c {
            PaintCmd::PushLayer { .. } => open.push((i, false)),
            PaintCmd::PopLayer => {
                if let Some((at, _)) = open.pop().filter(|o| !o.1 && plain(&cmds[o.0])) {
                    gone.extend([at, i]);
                }
            }
            _ => {}
        }
    }
    let mut i = 0..;
    cmds.retain(|_| !gone.contains(&i.next().unwrap()));
}
