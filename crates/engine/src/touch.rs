//! E177-M2: fingers on the screen. Each is a pointer of its own: its pointer
//! and touch events go to the page as they come. One that moves far enough
//! scrolls what is under it, if `touch-action` and the page let it; a short one
//! that stays is a tap, which `Shell::frame` plays as a press and a release of
//! the mouse.
// shortcut: no pinch zoom, and the page's own scroll goes up and
// down only; add them when a device with a touch screen needs them. With a `<select>` popup
// open a finger still acts on the page under it, too.

use starfish_paint::{Fires, NodeId, Pointer, PointerType, TouchAction, TouchPoint, Url};

use super::{clamp_scroll, over, Doc, Input, Post, Shell};

/// How far a finger goes before it is no tap (CSS px, as Chrome).
const SLOP: f32 = 15.0;
/// How long a finger stays before it is a long press.
const LONG: f32 = 0.5;
/// E183: a fling is as fast as the finger was in its last moments (seconds), unless it
/// rested before it went up; slower than `SLOW` (px/s) there is none, or it is over.
const LATELY: f32 = 0.1;
const REST: f32 = 0.05;
const SLOW: f32 = 50.0;
const FAST: f32 = 8000.0;
/// It gets slower by e in this time (seconds).
const DECAY: f32 = 0.325;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TouchPhase {
    Down,
    Move,
    Up,
    /// The platform took the finger for itself.
    Cancel,
}

/// What a finger did. `id` is the platform's, its own until it is up.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Touch {
    pub id: u32,
    pub phase: TouchPhase,
    /// In the window.
    pub at: (f32, f32),
}

#[derive(Clone, Copy, PartialEq)]
enum Pan {
    /// It may still become one.
    Open,
    /// The finger is the page's.
    Never,
    /// Of this scroller, or of the page.
    Scroller(NodeId),
    Page,
}

pub(super) struct Contact {
    id: u32,
    /// `Touch.identifier`.
    slot: u32,
    pointer: Pointer,
    /// Where it went down: all its touch events go there.
    target: NodeId,
    /// What it is over, from the inside out, as the page was told.
    over: Vec<NodeId>,
    start: (f32, f32),
    at: (f32, f32),
    allowed: TouchAction,
    pan: Pan,
    moved: bool,
    /// Where it was lately, and when (`Shell::elapsed`).
    trail: Vec<(f32, (f32, f32))>,
    held: f32,
    long: bool,
    /// The page cancelled `pointerdown`: a tap has no mouse events.
    pointer_only: bool,
    /// It cancelled `touchstart`: there is no tap and no scrolling.
    prevented: bool,
    /// E178-M1: the slider it moves, and the value of that before.
    slider: Option<(NodeId, String)>,
    /// The pointer events are over (`pointercancel`).
    cancelled: bool,
}

/// E183: what goes on scrolling after the finger is up, and how fast (px/s).
pub(super) struct Fling {
    of: Pan,
    speed: (f32, f32),
}

/// A tap, to be played as the mouse.
pub(super) struct Tap {
    pub at: (f32, f32),
    pub pointer: Pointer,
    pub pointer_only: bool,
    /// What the page let capture it: the click is there.
    pub captor: Option<NodeId>,
}

impl<D: Doc, L: FnMut(&Url, Option<&Post>) -> Result<D, String>> Shell<D, L> {
    /// The fingers' share of a frame, before the mouse's. Returns the taps.
    pub(super) fn touch_input(&mut self, input: &Input) -> Vec<Tap> {
        self.doc.set_modifiers([input.ctrl, input.shift, input.alt]);
        let mut taps = Vec::new();
        self.fling(input);
        if let [c] = &mut self.contacts[..] {
            c.held += input.dt;
            if c.held >= LONG && !(c.long || c.moved || c.prevented || c.cancelled) {
                c.long = true;
                let (node, at, pointer) = (c.target, c.at, c.pointer);
                self.doc.set_pointer(pointer, false);
                self.dirty |= self.doc.mouse(node, "contextmenu", at, self.scroll).1;
            }
        }
        for t in &input.touches {
            let found = self.contacts.iter().position(|c| c.id == t.id);
            match (t.phase, found) {
                (TouchPhase::Down, None) => self.finger_down(t),
                (TouchPhase::Move, Some(i)) if self.contacts[i].at != t.at => self.finger_moved(i, t.at),
                (TouchPhase::Up, Some(i)) => taps.extend(self.finger_up(i, t.at)),
                (TouchPhase::Cancel, Some(i)) => {
                    self.cancel_pointer(i);
                    self.touch_event("touchcancel", i, false);
                    self.finger_gone(i);
                }
                _ => {}
            }
        }
        taps
    }

    fn finger_down(&mut self, t: &Touch) {
        self.redirects = 0;
        let stops = self.stop_fling();
        let Some(target) = over(&self.doc, &self.info, t.at.0, t.at.1 + self.scroll) else { return };
        let slot = (0..).find(|s| self.contacts.iter().all(|c| c.slot != *s)).unwrap_or(0);
        let primary = self.contacts.is_empty();
        let pointer = Pointer { kind: PointerType::Touch, id: self.new_pointer(), primary, fires: Fires::Pointer };
        // What the page does about the touch is too late to change that.
        let allowed = self.doc.touch_action(target);
        let over = self.doc.chain(target);
        self.doc.set_pointer(pointer, false);
        self.dirty |= self.doc.pointer_moved(&[], &over, t.at, self.scroll);
        let (pointer_only, changed) = self.doc.mouse(target, "mousedown", t.at, self.scroll);
        self.dirty |= changed;
        self.contacts.push(Contact {
            id: t.id,
            slot,
            pointer,
            target,
            over,
            start: t.at,
            at: t.at,
            allowed,
            pan: Pan::Open,
            moved: false,
            trail: vec![(self.elapsed, t.at)],
            held: 0.0,
            long: stops, // the touch that stops a fling is no tap
            pointer_only,
            prevented: false,
            slider: None,
            cancelled: false,
        });
        let i = self.contacts.len() - 1;
        let prevented = self.touch_event("touchstart", i, true);
        self.contacts[i].prevented = prevented;
        if !prevented {
            self.contacts[i].slider = self.doc.slider(target).map(|v| (target, v));
        }
    }

    fn finger_moved(&mut self, i: usize, at: (f32, f32)) {
        let now = self.elapsed;
        let c = &mut self.contacts[i];
        c.trail.retain(|p| now - p.0 <= LATELY);
        c.trail.push((now, at));
        let was = std::mem::replace(&mut c.at, at);
        let (dx, dy) = (at.0 - c.start.0, at.1 - c.start.1);
        c.moved |= dx.hypot(dy) > SLOP;
        if let Some(n) = self.point(i) {
            self.dirty |= self.doc.mouse(n, "mousemove", at, self.scroll).1;
        }
        let prevented = self.touch_event("touchmove", i, true);
        let c = &mut self.contacts[i];
        if c.pan == Pan::Open && c.moved && !c.prevented && !prevented {
            // The page goes the other way than the finger.
            let way = match (dx.abs() > dy.abs(), dx < 0.0, dy < 0.0) {
                (true, true, _) => TouchAction::RIGHT,
                (true, false, _) => TouchAction::LEFT,
                (false, _, true) => TouchAction::DOWN,
                (false, _, false) => TouchAction::UP,
            };
            c.pan = Pan::Never;
            if c.allowed.allows(way) {
                c.pan = Pan::Page;
                for j in 0..self.contacts.len() {
                    self.cancel_pointer(j);
                }
                let by = self.allowed(i, (was.0 - at.0, was.1 - at.1));
                self.contacts[i].pan = self.first_pan(i, by);
                return;
            }
        }
        let c = &self.contacts[i];
        if let (Pan::Never, Some((n, _)), false) = (c.pan, &c.slider, prevented) {
            self.slide(*n, at, false);
        }
        let by = self.allowed(i, (was.0 - at.0, was.1 - at.1));
        match self.contacts[i].pan {
            Pan::Scroller(n) => self.dirty |= self.doc.scroll_by(n, by.0, by.1),
            Pan::Page => self.pan_page(by.1),
            Pan::Open | Pan::Never => {}
        }
    }

    /// `by` without the ways that `touch-action` forbids.
    fn allowed(&self, i: usize, (dx, dy): (f32, f32)) -> (f32, f32) {
        let allowed = self.contacts[i].allowed;
        let x = allowed.allows(if dx < 0.0 { TouchAction::LEFT } else { TouchAction::RIGHT });
        let y = allowed.allows(if dy < 0.0 { TouchAction::UP } else { TouchAction::DOWN });
        (if x { dx } else { 0.0 }, if y { dy } else { 0.0 })
    }

    /// The finger starts to scroll: the innermost scroller under it that can go that way
    /// is the one until it is up.
    fn first_pan(&mut self, i: usize, by: (f32, f32)) -> Pan {
        let (x, y) = self.contacts[i].start;
        let y = y + self.scroll;
        let under: Vec<NodeId> = self.info.scrollers.iter().rev().filter(|(r, _)| super::holds(r, x, y)).map(|s| s.1).collect();
        if let Some(n) = under.into_iter().find(|&n| self.doc.scroll_by(n, by.0, by.1)) {
            self.dirty = true;
            return Pan::Scroller(n);
        }
        self.pan_page(by.1);
        Pan::Page
    }

    fn pan_page(&mut self, dy: f32) {
        self.scroll = clamp_scroll(self.scroll + dy, self.page.height(), self.size.1);
    }

    fn finger_up(&mut self, i: usize, at: (f32, f32)) -> Option<Tap> {
        self.contacts[i].at = at;
        let last = self.point(i);
        if let Some(n) = last {
            self.dirty |= self.doc.mouse(n, "mouseup", at, self.scroll).1;
            self.leave(i);
        }
        let prevented = self.touch_event("touchend", i, true);
        let fling = self.fling_of(i);
        if fling.is_some() {
            self.contacts[i].pan = Pan::Page; // the scroller has not ended
        }
        let c = self.finger_gone(i);
        self.fling = fling;
        let tap = !(prevented || c.prevented || c.moved || c.long || c.cancelled) && self.contacts.is_empty() && c.pointer.primary;
        let pointer = Pointer { fires: Fires::Mouse, ..c.pointer };
        let captor = last.filter(|&n| n != c.target);
        tap.then_some(Tap { at, pointer, pointer_only: c.pointer_only, captor })
    }

    /// What the last finger leaves moving.
    fn fling_of(&self, i: usize) -> Option<Fling> {
        let c = &self.contacts[i];
        if self.contacts.len() > 1 || !matches!(c.pan, Pan::Page | Pan::Scroller(_)) {
            return None;
        }
        let first = c.trail.iter().find(|p| self.elapsed - p.0 <= LATELY)?;
        let last = c.trail.last()?;
        let time = last.0 - first.0;
        if time <= 0.0 || self.elapsed - last.0 > REST {
            return None;
        }
        let speed = |a: f32, b: f32| ((a - b) / time).clamp(-FAST, FAST);
        let speed = self.allowed(i, (speed(first.1 .0, last.1 .0), speed(first.1 .1, last.1 .1)));
        (speed.0.hypot(speed.1) > SLOW).then_some(Fling { of: c.pan, speed })
    }

    /// The fling's share of a frame. Whatever else the user does stops it.
    fn fling(&mut self, input: &Input) {
        if input.wheel_y != 0.0 || input.left_down || !input.keys.is_empty() {
            self.stop_fling();
        }
        // (In no time it would go nowhere, as at an end.)
        let Some(f) = self.fling.as_mut().filter(|_| input.dt > 1e-4) else { return };
        let (of, slower) = (f.of, (-input.dt / DECAY).exp());
        let by = |v: f32| v * DECAY * (1.0 - slower);
        let (dx, dy) = (by(f.speed.0), by(f.speed.1));
        f.speed = (f.speed.0 * slower, f.speed.1 * slower);
        let slow = f.speed.0.hypot(f.speed.1) <= SLOW;
        let goes = match of {
            Pan::Scroller(n) => self.doc.connected(n) && self.doc.scroll_by(n, dx, dy),
            _ => {
                let was = self.scroll;
                self.pan_page(dy);
                self.scroll != was
            }
        };
        self.dirty |= goes && of != Pan::Page;
        if slow || !goes {
            self.stop_fling();
        }
    }

    /// Returns whether there was one.
    pub(super) fn stop_fling(&mut self) -> bool {
        let Some(f) = self.fling.take() else { return false };
        if let Pan::Scroller(n) = f.of {
            if self.doc.connected(n) {
                self.doc.scroll_ended(n);
            }
        }
        true
    }

    /// The finger is off the screen: what it scrolled or slid stays so.
    fn finger_gone(&mut self, i: usize) -> Contact {
        let mut c = self.contacts.remove(i);
        if let Some(slid) = c.slider.take() {
            self.slid(slid);
        }
        if let Pan::Scroller(n) = c.pan {
            self.doc.scroll_ended(n);
        }
        c
    }

    /// The next pointer event of the finger goes to the returned element: tell the page
    /// if that is another one than before.
    fn point(&mut self, i: usize) -> Option<NodeId> {
        let c = &self.contacts[i];
        if c.cancelled {
            return None;
        }
        let (at, target) = (c.at, c.target);
        self.doc.set_pointer(c.pointer, false);
        let captor = self.doc.captor(target, true);
        let now = captor.or_else(|| over(&self.doc, &self.info, at.0, at.1 + self.scroll));
        if now != self.contacts[i].over.first().copied() {
            let entered = now.map_or(Vec::new(), |n| self.doc.chain(n));
            let left = std::mem::replace(&mut self.contacts[i].over, entered);
            self.dirty |= self.doc.pointer_moved(&left, &self.contacts[i].over, at, self.scroll);
        }
        now
    }

    /// The finger's pointer is no more.
    fn leave(&mut self, i: usize) {
        let c = &mut self.contacts[i];
        c.cancelled |= c.pan != Pan::Open && c.pan != Pan::Never;
        let (left, at, target) = (std::mem::take(&mut c.over), c.at, c.target);
        self.dirty |= self.doc.pointer_moved(&left, &[], at, self.scroll);
        self.doc.drop_pointer(target);
    }

    fn cancel_pointer(&mut self, i: usize) {
        let c = &self.contacts[i];
        if c.cancelled {
            return;
        }
        self.doc.set_pointer(c.pointer, false);
        if let Some(&n) = c.over.first() {
            self.dirty |= self.doc.mouse(n, "mousecancel", (0.0, 0.0), 0.0).1;
        }
        self.leave(i);
        self.contacts[i].cancelled = true;
    }

    /// Fire a touch event of the contact `i`. Returns whether the page cancelled it.
    fn touch_event(&mut self, ty: &str, i: usize, cancelable: bool) -> bool {
        let lifted = matches!(ty, "touchend" | "touchcancel");
        let point = |(j, c): (usize, &Contact)| TouchPoint {
            id: c.slot,
            target: c.target,
            client: c.at,
            page: (c.at.0, c.at.1 + self.scroll),
            changed: i == j,
            down: i != j || !lifted,
        };
        let touches: Vec<TouchPoint> = self.contacts.iter().enumerate().map(point).collect();
        let c = &self.contacts[i];
        let scrolls = matches!(c.pan, Pan::Page | Pan::Scroller(_));
        let (prevented, changed) = self.doc.touch(c.target, ty, &touches, self.scroll, cancelable && !scrolls);
        self.dirty |= changed;
        prevented
    }
}
