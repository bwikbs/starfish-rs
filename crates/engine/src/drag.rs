//! E179-M2: the user drags an element with the mouse (HTML §6.11.5). From `dragstart` to
//! `dragend` the mouse is the drag's: the page gets no pointer or mouse events.
// shortcut: within the page only, with no scrolling at the edges, no other cursor, no image of
// selected text and no caret where it would go; add those when a page needs them.

use starfish_paint::NodeId;

use super::{over, Doc, Input, Key, Post, Shell, Url};

/// How often `drag` and `dragover` come while the pointer stays (seconds, as Chrome).
const AGAIN: f32 = 0.05;

/// A press that may become a drag, or the drag.
pub(super) struct Drag {
    source: NodeId,
    /// Where the press was, and how far from there the drag starts.
    start: (f32, f32),
    slop: f32,
    /// E181-M1: what is dragged is selected text.
    pub(super) text: bool,
    active: bool,
    /// Where the pointer is, and the element there.
    at: (f32, f32),
    over: Option<NodeId>,
    /// A drop would be taken there.
    takes: bool,
    still: f32,
    image: Option<Image>,
}

/// What the source looked like in the window, and where it was from the pointer.
struct Image {
    pixels: Vec<u32>,
    width: usize,
    from: (f32, f32),
}

impl Drag {
    pub(super) fn new((source, slop, text): (NodeId, f32, bool), start: (f32, f32)) -> Drag {
        Drag { source, start, slop, text, active: false, at: start, over: None, takes: false, still: 0.0, image: None }
    }
}

impl<D: Doc, L: FnMut(&Url, Option<&Post>) -> Result<D, String>> Shell<D, L> {
    /// The frame's share of a drag. The input that is left when there is one.
    pub(super) fn drag_input(&mut self, input: &Input) -> Option<Input> {
        let mut d = self.dragging.take_if(|d| d.active)?;
        d.still += input.dt;
        let escaped = input.keys.contains(&Key::Escape);
        if !escaped && (input.mouse.is_none() || input.mouse != Some(d.at) || d.still >= AGAIN) {
            self.drag_moved(&mut d, input.mouse);
        }
        if !escaped && input.left_down && d.active {
            self.dragging = Some(d);
        } else {
            self.drag_ends(d, !escaped);
        }
        Some(Input { mouse: None, mouse_clamped: None, keys: Vec::new(), text: String::new(), ..input.clone() })
    }

    /// The pointer moved to `at` with the button down: a drag starts if it went far enough.
    pub(super) fn drag_starts(&mut self, at: (f32, f32)) {
        let far = |d: &Drag| (at.0 - d.start.0).abs().max((at.1 - d.start.1).abs()) > d.slop;
        let Some(mut d) = self.dragging.take_if(|d| !d.active && far(d)) else { return };
        if !self.doc.connected(d.source) {
            return;
        }
        let (prevented, shown) = self.drag_event(&d, d.source, "dragstart", None);
        if prevented {
            return;
        }
        d.active = true;
        d.image = if shown { self.image_of(d.source, d.start) } else { None };
        // The pointer is no longer the page's.
        if let Some(&n) = self.last_over.first() {
            self.dirty |= self.doc.mouse(n, "mousecancel", (0.0, 0.0), 0.0).1;
        }
        let left = std::mem::take(&mut self.last_over);
        self.dirty |= self.doc.pointer_moved(&left, &[], at, self.scroll);
        (self.press, self.state.hover, self.state.active) = (None, None, None);
        self.drag_moved(&mut d, Some(at));
        match d.active {
            true => self.dragging = Some(d),
            false => self.drag_ends(d, false),
        }
    }

    /// One round of events, the pointer being at `at` (`None`: out of the window).
    fn drag_moved(&mut self, d: &mut Drag, at: Option<(f32, f32)>) {
        d.at = at.unwrap_or(d.at);
        d.still = 0.0;
        if self.doc.connected(d.source) && self.drag_event(d, d.source, "drag", None).0 {
            (d.active, d.takes) = (false, false);
            return;
        }
        let now = at.and_then(|(x, y)| over(&self.doc, &self.info, x, y + self.scroll));
        if now != d.over {
            let old = std::mem::replace(&mut d.over, now).filter(|&n| self.doc.connected(n));
            if let Some(n) = now {
                self.drag_event(d, n, "dragenter", old);
            }
            if let Some(n) = old {
                self.drag_event(d, n, "dragleave", now);
            }
        }
        d.takes = match now.filter(|&n| self.doc.connected(n)) {
            Some(n) => self.drag_event(d, n, "dragover", None).1,
            None => false,
        };
    }

    /// The button is up, or (`drop` is false) the drag was given up.
    fn drag_ends(&mut self, d: Drag, drop: bool) {
        if let Some(n) = d.over.filter(|&n| self.doc.connected(n)) {
            let drop = drop && d.takes;
            let (prevented, _) = self.drag_event(&d, n, if drop { "drop" } else { "dragleave" }, None);
            if drop && !prevented && self.doc.connected(n) && self.doc.takes_text(n) {
                // E181-M2: its caret is known once it is rendered with the focus.
                let to = self.doc.focusable_ancestor(n);
                self.pointer_focus(to);
                self.dirty = true;
                self.dropped = Some((d, n));
                return;
            }
        }
        self.drag_over(d);
    }

    /// E181-M2: after the frame's render, the text goes where it was dropped.
    pub(super) fn drop_text(&mut self) {
        let Some((d, n)) = self.dropped.take() else { return };
        self.dirty |= self.doc.drop_text(n, (d.at.0, d.at.1 + self.scroll));
        self.drag_over(d);
    }

    fn drag_over(&mut self, d: Drag) {
        if self.doc.connected(d.source) {
            self.drag_event(&d, d.source, "dragend", None);
        }
        self.composed = None;
    }

    /// Returns whether the page cancelled it, and what `Page::drag_event` says.
    fn drag_event(&mut self, d: &Drag, node: NodeId, ty: &str, other: Option<NodeId>) -> (bool, bool) {
        let at = if ty == "dragstart" { d.start } else { d.at };
        let (prevented, changed, says) = self.doc.drag_event(node, ty, other, at, self.scroll);
        self.dirty |= changed;
        (prevented, says)
    }

    /// The part of the last frame that shows `node`.
    fn image_of(&self, node: NodeId, press: (f32, f32)) -> Option<Image> {
        let r = super::box_of(&self.info.hit, node)?;
        let (w, h) = self.composed.as_ref()?.size;
        let (x, y) = (r.x, r.y - self.scroll);
        let clip = |v: f32, max: usize| (v.max(0.0) as usize).min(max);
        let (x0, x1, y0, y1) = (clip(x, w), clip(x + r.width, w), clip(y, h), clip(y + r.height, h));
        let pixels: Vec<u32> = (y0..y1).flat_map(|row| self.buf[row * w + x0..row * w + x1].iter().copied()).collect();
        let from = (x0 as f32 - press.0, y0 as f32 - press.1);
        (!pixels.is_empty()).then_some(Image { pixels, width: x1 - x0, from })
    }

    /// Where the image of what is dragged is in the window.
    pub(super) fn image_place(&self) -> Option<(f32, f32)> {
        let d = self.dragging.as_ref()?;
        let from = d.image.as_ref()?.from;
        Some((d.at.0 + from.0, d.at.1 + from.1))
    }

    pub(super) fn draw_image(&mut self, w: usize, h: usize) {
        let Some((x, y)) = self.image_place() else { return };
        let Some(image) = self.dragging.as_ref().and_then(|d| d.image.as_ref()) else { return };
        for (i, &p) in image.pixels.iter().enumerate() {
            let (px, py) = (x as isize + (i % image.width) as isize, y as isize + (i / image.width) as isize);
            if (0..w as isize).contains(&px) && (0..h as isize).contains(&py) {
                let under = &mut self.buf[py as usize * w + px as usize];
                // Half of each.
                *under = ((*under >> 1) & 0x007F_7F7F) + ((p >> 1) & 0x007F_7F7F);
            }
        }
    }
}
