//! E101-M5: the drop-down popup of a `<select>`, which the shell draws over
//! the page like its other overlays, and the composition (IME) event path.
//! A child module of `shell`: it works on the `Shell`'s own state.

use super::{box_of, Doc, Input, Key, Post, Shell};
use starfish_paint::{LocalLoader, MediaPrefs, NodeId, Page, Pixmap, Rect, SelectOption, Url};

/// Height of a popup row in pixels.
const ROW: usize = 20;
/// Seconds without typing after which type-ahead starts a new prefix.
const TYPE_AHEAD: f32 = 1.0;

/// Pre-edit text from the platform's input method, one step per frame.
// Only a platform layer that reports pre-edit text builds one (minifb's
// does not, see `window.rs`).
#[cfg_attr(not(test), allow(dead_code))]
#[cfg_attr(not(feature = "js"), allow(dead_code))] // E104-M5: built by gated tests only
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Composition {
    /// A composition began (no text yet).
    Start,
    /// The pre-edit text is now this.
    Update(String),
    /// The composition ended, committing this text (empty: cancelled).
    End(String),
}

/// An open popup.
pub struct Popup {
    /// The `<select>`.
    node: NodeId,
    rows: Vec<SelectOption>,
    /// The rows as the engine painted them, `ROW` pixels each; `None`: the
    /// document paints none (the rows show without text).
    list: Option<Pixmap>,
    /// The highlighted row.
    pub(super) at: usize,
    /// The first row shown.
    pub(super) top: usize,
    /// The type-ahead prefix, lowercase, and the seconds since its last key.
    typed: String,
    idle: f32,
    pub(super) was_down: bool,
    mouse: Option<(f32, f32)>,
    /// Closed, but the button that closed it is still down: its release is
    /// not the page's.
    done: bool,
}

/// The option rows as the engine paints them: a generated document, `ROW`
/// pixels a row, rendered `width` wide.
// shortcut: the popup has the default font and colours, not the control's
// (or its options') styles; pass those in when styled selects matter.
pub fn render_list(rows: &[SelectOption], width: f32) -> Pixmap {
    let mut html = String::from("<!DOCTYPE html><body style='margin:0;font:13px sans-serif'>");
    for o in rows {
        let label = o.label.replace('&', "&amp;").replace('<', "&lt;");
        let (pad, weight) = (
            6 + 12 * o.indented as usize,
            if o.header { "bold" } else { "normal" },
        );
        let color = if o.disabled && !o.header {
            "#999"
        } else {
            "#000"
        };
        html += &format!(
            "<div style='height:{ROW}px;line-height:{ROW}px;overflow:hidden;white-space:nowrap;\
             padding-left:{pad}px;font-weight:{weight};color:{color}'>{label}</div>"
        );
    }
    let base = Url::parse("about:blank").unwrap();
    Page::load(&html, &base, width, LocalLoader, MediaPrefs::default())
        .render(width, 0.0)
        .0
}

/// Where a popup of `n` rows goes for a control at window-space `anchor` in
/// a `w`×`h` window: (x, y, width, rows shown), border included. Below the
/// control when all rows fit there or there is more room than above, else
/// above; at least one row.
pub fn place(anchor: Rect, n: usize, w: usize, h: usize) -> (usize, usize, usize, usize) {
    let width = (anchor.width.ceil() as usize).max(40).min(w);
    let x = (anchor.x.max(0.0) as usize).min(w - width);
    let top = anchor.y.clamp(0.0, h as f32) as usize;
    let bottom = (anchor.y + anchor.height).clamp(0.0, h as f32).ceil() as usize;
    // 2: the border.
    let fit = |space: usize| space.saturating_sub(2) / ROW;
    let (above, below) = (fit(top), fit(h - bottom));
    if below >= n || below >= above {
        (x, bottom, width, n.min(below).max(1))
    } else {
        let shown = n.min(above);
        (x, top - shown * ROW - 2, width, shown)
    }
}

fn pickable(rows: &[SelectOption], i: usize) -> bool {
    rows.get(i).is_some_and(|o| !o.header && !o.disabled)
}

/// Paint `p` at `place`'s `(x, y, width, shown)` into the `w`×`h` window.
fn draw(buf: &mut [u32], w: usize, h: usize, p: &Popup, at: (usize, usize, usize, usize)) {
    let (x, y, width, shown) = at;
    let (height, n) = (shown * ROW + 2, p.rows.len());
    let top = p.top.min(n.saturating_sub(shown));
    // The scroll thumb, when not every row shows: (first row, rows) of the
    // inner height.
    let thumb = (n > shown).then(|| {
        let th = (shown * ROW * shown / n).max(8);
        (top * (shown * ROW - th) / (n - shown), th)
    });
    for py in 0..height.min(h.saturating_sub(y)) {
        for px in 0..width.min(w.saturating_sub(x)) {
            let out = &mut buf[(y + py) * w + x + px];
            if px == 0 || py == 0 || px == width - 1 || py == height - 1 {
                *out = 0x0076_7676;
                continue;
            }
            let (lx, ly) = (px - 1, py - 1);
            let row = top + ly / ROW;
            let src = p.list.as_ref().and_then(|l| {
                let (lw, sy) = (l.width() as usize, top * ROW + ly);
                (lx < lw && sy < l.height() as usize).then(|| l.pixels()[sy * lw + lx])
            });
            // Premultiplied source over white, as `blit`.
            *out = src.map_or(0x00FF_FFFF, |s| {
                let inv = 255 - s.alpha() as u32;
                (s.red() as u32 + inv) << 16
                    | (s.green() as u32 + inv) << 8
                    | (s.blue() as u32 + inv)
            });
            if row == p.at {
                // 50% of 0x3399FF over the pixel.
                *out = ((*out >> 1) & 0x007F_7F7F) + 0x0019_4C7F;
            }
            if thumb.is_some_and(|(ty, th)| px + 6 >= width && ly >= ty && ly < ty + th) {
                // 50% of 0x404040 over the pixel, as the page's thumb.
                *out = ((*out >> 1) & 0x007F_7F7F) + 0x0020_2020;
            }
        }
    }
}

impl<D: Doc, L: FnMut(&Url, Option<&Post>) -> Result<D, String>> Shell<D, L> {
    /// Whether a `<select>` popup is open: Esc then closes it, not the
    /// window.
    pub fn popup_open(&self) -> bool {
        self.popup.as_ref().is_some_and(|p| !p.done)
    }

    /// Where the open popup goes in a `w`×`h` window (`place`); `None` when
    /// its control has no box in the last render.
    fn popup_place(&self, p: &Popup, w: usize, h: usize) -> Option<(usize, usize, usize, usize)> {
        let mut anchor = box_of(&self.info.hit, p.node)?;
        anchor.y -= self.scroll.floor();
        Some(place(anchor, p.rows.len(), w, h))
    }

    /// Open the popup of `node` when it is an enabled drop-down `<select>`
    /// with options.
    pub(super) fn open_popup(&mut self, node: NodeId) {
        let rows = self.doc.select_options(node).filter(|r| !r.is_empty());
        let (Some(rows), Some(r)) = (rows, box_of(&self.info.hit, node)) else {
            return;
        };
        let at = rows.iter().position(|o| o.selected).unwrap_or(0);
        self.popup = Some(Popup {
            node,
            list: self.doc.option_list(&rows, r.width.ceil().max(40.0) - 2.0),
            rows,
            at,
            top: at,
            typed: String::new(),
            idle: 0.0,
            // A pointer opens it on release.
            was_down: false,
            mouse: None,
            done: false,
        });
    }

    /// The popup's share of a frame, before the page's. Space, Enter or
    /// Alt+Down on a focused drop-down opens it; while it is open the
    /// pointer, keys and wheel are its own: the page gets the returned empty
    /// input instead (`None`: the frame's own). The flag says a pick changed
    /// the document.
    // shortcut: the key that opens the popup fires no `keydown` / `keyup` /
    // `click` at the control, and a press outside closes without reaching
    // what is under it; send them when a page listens for them on a select.
    pub(super) fn popup_input(&mut self, input: &Input) -> (Option<Input>, bool) {
        let (size, dt) = (input.size, input.dt);
        let masked = || {
            Some(Input {
                size,
                dt,
                ..Input::default()
            })
        };
        let pressed = |k| input.keys.contains(&k);
        let Some(mut p) = self.popup.take() else {
            let open = pressed(Key::Enter)
                || (input.alt && pressed(Key::Down))
                || (!input.alt && input.text.contains(' '));
            if let Some(f) = self.state.focus.filter(|_| open) {
                self.open_popup(f);
            }
            // A click in the popup must begin after it opened.
            let Some(p) = &mut self.popup else {
                return (None, false);
            };
            p.was_down = input.left_down;
            return (masked(), false);
        };
        if p.done {
            if !input.left_down {
                return (None, false);
            }
            self.popup = Some(p);
            return (masked(), false);
        }
        // The control went away (or is not rendered), was disabled, or its
        // options changed: the popup is about something else now.
        let place = self.popup_place(&p, size.0, size.1);
        let rows = self.doc.select_options(p.node);
        let (Some((x, y, width, shown)), true) = (place, rows.as_ref() == Some(&p.rows)) else {
            return (None, false);
        };
        let n = p.rows.len();
        p.top = p.top.min(n - shown);
        let was = p.at;
        let can = |i: &usize| pickable(&p.rows, *i);
        if pressed(Key::Down) {
            p.at = (p.at + 1..n).find(can).unwrap_or(p.at);
        }
        if pressed(Key::Up) {
            p.at = (0..p.at).rev().find(can).unwrap_or(p.at);
        }
        if pressed(Key::Home) {
            p.at = (0..n).find(can).unwrap_or(p.at);
        }
        if pressed(Key::End) {
            p.at = (0..n).rev().find(can).unwrap_or(p.at);
        }
        // Type-ahead: one letter steps to the next option starting with it,
        // more letters typed in a row narrow the match from the current one.
        p.idle += dt;
        if !input.alt && !input.text.is_empty() {
            if p.idle > TYPE_AHEAD {
                p.typed.clear();
            }
            p.idle = 0.0;
            p.typed += &input.text.to_lowercase();
            let from = p.at + (p.typed.chars().count() == 1) as usize;
            let starts = |i: &usize| p.rows[*i].label.to_lowercase().starts_with(&p.typed);
            let found = (0..n).map(|i| (from + i) % n).find(|i| can(i) && starts(i));
            p.at = found.unwrap_or(p.at);
        }
        // The keys bring the highlight into view; the wheel scrolls freely.
        if p.at != was {
            p.top = p.top.clamp((p.at + 1).saturating_sub(shown), p.at);
        }
        let notches = (-input.wheel_y / 10.0).round() as isize;
        p.top = p.top.saturating_add_signed(notches).min(n - shown);

        let inside = input.mouse.filter(|&(mx, my)| {
            let (dx, dy) = (mx - x as f32, my - y as f32);
            dx >= 0.0 && dx < width as f32 && dy >= 0.0 && dy < (shown * ROW + 2) as f32
        });
        let row = inside
            .map(|(_, my)| p.top + ((my - y as f32 - 1.0).max(0.0) as usize / ROW).min(shown - 1))
            .filter(|i| pickable(&p.rows, *i));
        // Only a pointer that moved takes the highlight from the keys.
        if input.mouse != p.mouse {
            p.at = row.unwrap_or(p.at);
        }
        p.mouse = input.mouse;
        let clicked = input.left_down && !p.was_down;
        p.was_down = input.left_down;
        // A press on an option picks it, outside the popup closes it, on a
        // header or a disabled option does nothing.
        let mut pick = row.filter(|_| clicked);
        let mut close = pressed(Key::Escape) || (clicked && inside.is_none());
        if pressed(Key::Enter) && pickable(&p.rows, p.at) {
            pick = Some(p.at);
        }
        let mut changed = false;
        if let Some(row) = pick {
            close = true;
            if self.doc.choose_option(p.node, row) {
                changed = true;
                self.doc.event(p.node, "input");
                self.doc.event(p.node, "change");
            }
        }
        p.done = close;
        if !close || input.left_down {
            self.popup = Some(p);
        }
        (masked(), changed)
    }

    /// Draw the open popup over the frame in `self.buf`.
    pub(super) fn draw_popup(&mut self, w: usize, h: usize) {
        let Some(p) = self.popup.as_ref().filter(|p| !p.done) else {
            return;
        };
        if let Some(at) = self.popup_place(p, w, h) {
            draw(&mut self.buf, w, h, p, at);
        }
    }

    /// The frame's composition step, at the focused element:
    /// `compositionstart` (once per composition), then for new pre-edit text
    /// `compositionupdate` and — in a text control — `beforeinput`, the text
    /// replacing the previous pre-edit text, `input` (`inputType:
    /// insertCompositionText`, `isComposing: true`), then `compositionend`
    /// with the committed text. Returns whether the document may have
    /// changed.
    // shortcut: the pre-edit text is found again as the characters before
    // the caret, so it must not have been cut by `maxlength` nor the caret
    // moved meanwhile (keys during a composition are not handled), a focus
    // change mid-composition leaves it in the old control with no
    // `compositionend`, and with nothing focused no event fires; track the
    // composition range in the control when a platform layer reports
    // pre-edit text.
    // shortcut: an editing host gets the composition events but no text;
    // route the edit through E101-M4's host branch when IME input reaches
    // `contenteditable`.
    pub(super) fn compose(&mut self, input: &Input) -> bool {
        let (Some(step), Some(f)) = (&input.composition, self.state.focus) else {
            return false;
        };
        let composing = self.preedit.take().filter(|(n, _)| *n == f);
        let mut changed = false;
        if composing.is_none() {
            changed |= self
                .doc
                .event_with(f, "compositionstart", &[("data", "")])
                .1;
        }
        let mut pre = composing.map_or(String::new(), |(_, text)| text);
        let (text, end) = match step {
            Composition::Start => (None, false),
            Composition::Update(text) => (Some(text), false),
            // Committing the pre-edit text as it stands is no new text.
            Composition::End(text) => (Some(text).filter(|t| **t != pre), true),
        };
        if let Some(text) = text {
            changed |= self
                .doc
                .event_with(f, "compositionupdate", &[("data", text.as_str())])
                .1;
            if self.doc.text_control(f).is_some() {
                let init = [
                    ("data", text.as_str()),
                    ("inputType", "insertCompositionText"),
                    ("isComposing", "true"),
                ];
                // Not cancelable while composing (Input Events).
                self.doc.event_with(f, "beforeinput", &init);
                for _ in pre.chars() {
                    self.doc.delete_backward(f);
                }
                self.doc.insert_text(f, text);
                self.doc.event_with(f, "input", &init);
                changed = true;
            }
            pre = text.clone();
        }
        if end {
            changed |= self
                .doc
                .event_with(f, "compositionend", &[("data", pre.as_str())])
                .1;
        } else {
            self.preedit = Some((f, pre));
        }
        changed
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn anchor(y: f32) -> Rect {
        Rect {
            x: 10.0,
            y,
            width: 100.0,
            height: 20.0,
        }
    }

    #[test]
    fn popup_goes_below_or_above_and_scrolls_when_short_of_room() {
        // All rows fit below.
        assert_eq!(place(anchor(30.0), 3, 400, 300), (10, 50, 100, 3));
        // No room below, room above: above, ending at the control's top.
        assert_eq!(place(anchor(270.0), 3, 400, 300), (10, 270 - 62, 100, 3));
        // More rows than fit either way: the larger side, as many as fit.
        assert_eq!(place(anchor(100.0), 50, 400, 300), (10, 120, 100, 8));
        assert_eq!(place(anchor(200.0), 50, 400, 300), (10, 18, 100, 9));
        // A narrow control gets a usable width; the window's edge clamps.
        let narrow = Rect {
            x: 390.0,
            y: 0.0,
            width: 5.0,
            height: 20.0,
        };
        assert_eq!(place(narrow, 1, 400, 300), (360, 20, 40, 1));
        // No room at all: one row, clipped when drawn.
        assert_eq!(place(anchor(0.0), 4, 400, 20), (10, 20, 100, 1));
    }

    #[test]
    fn list_is_a_row_per_option() {
        let row = |label: &str, header| SelectOption {
            label: label.into(),
            header,
            ..SelectOption::default()
        };
        let list = render_list(
            &[row("G", true), row("a < b & c", false), row("", false)],
            98.0,
        );
        assert_eq!((list.width(), list.height()), (98, 3 * ROW as u32));
        // The first two rows have text, the empty one has none.
        let inked = |r: usize| {
            let px = &list.pixels()[r * ROW * 98..(r + 1) * ROW * 98];
            px.iter().any(|p| p.alpha() != 0 && p.red() < 128)
        };
        assert_eq!([inked(0), inked(1), inked(2)], [true, true, false]);
    }
}
