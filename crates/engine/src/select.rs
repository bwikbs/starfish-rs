//! E101-M2: selecting document text with the pointer. A press puts a caret
//! at the text position under the pointer (Shift+press extends the selection
//! there instead), a second / third press in a row selects the word / the
//! block, and moving with the button held drags the focus along. `Shell`
//! calls in from `frame`; the selection itself is the document's
//! (`Doc::select`).
// shortcut: a drag past the window edge does not scroll the page, and after
// a double / triple click the drag does not extend by words / blocks; add
// both when selecting long passages matters.

use starfish_paint::{DocSelection, NodeId, Position};

use crate::shell::{Doc, Input};

/// The pointer's part of the selection, kept between frames.
#[derive(Default)]
pub struct Select {
    /// Where the selection being dragged out started; `None` when the
    /// button is up or the press did not start one.
    anchor: Option<Position>,
    /// Presses in a row at about one place: how many (1–3), the seconds
    /// since the last and where it was.
    presses: u32,
    since: f32,
    at: (f32, f32),
}

/// The text position under the pointer while the button is down — asked
/// before the frame's events, which may change the page under it.
pub fn pointed<D: Doc>(doc: &D, input: &Input, scroll: f32) -> Option<Position> {
    let (x, y) = input.mouse.or(input.mouse_clamped).filter(|_| input.left_down)?;
    doc.position_at((x, y + scroll))
}

impl Select {
    /// The button went down on `over` (its `mousedown` was not cancelled)
    /// with the pointer at text position `at` (`None`: the press is not on
    /// the document's text — a text control, or a page without text — which
    /// clears the selection). Returns whether the document changed.
    pub fn press<D: Doc>(
        &mut self,
        doc: &mut D,
        over: Option<NodeId>,
        at: Option<Position>,
        input: &Input,
    ) -> bool {
        let point = input.mouse.unwrap_or_default();
        self.presses = if !self.first(point) { self.presses % 3 + 1 } else { 1 };
        (self.since, self.at, self.anchor) = (0.0, point, None);
        if over.is_some_and(|n| doc.keeps_selection(n)) {
            return false;
        }
        let Some(at) = at else {
            return doc.select(None);
        };
        // A cancelled `selectstart` leaves the selection alone.
        let (prevented, changed) = over.map_or((false, false), |n| doc.event(n, "selectstart"));
        if prevented {
            return changed;
        }
        let unit = match self.presses {
            2 => doc.word_at(at),
            3 => doc.block_at(at),
            _ => None,
        };
        let selection = unit.unwrap_or_else(|| {
            let extended = doc.selection().filter(|_| input.shift && self.presses == 1);
            let anchor = extended.map_or(at, |s| s.anchor);
            self.anchor = Some(anchor);
            DocSelection { anchor, focus: at }
        });
        doc.select(Some(selection)) | changed
    }

    /// E181-M1: whether a press at `at` is one by itself, not the next of a double click.
    pub fn first(&self, at: (f32, f32)) -> bool {
        let near = (at.0 - self.at.0).abs() <= 4.0 && (at.1 - self.at.1).abs() <= 4.0;
        self.presses == 0 || self.since > 0.5 || !near
    }

    /// E179-M2: the pointer drags something else, so no text gets selected.
    pub fn stay(&mut self) {
        self.anchor = None;
    }

    /// Every frame: the focus follows the pointer (at text position `at`)
    /// while the button is held. Returns whether the document changed.
    pub fn drag<D: Doc>(&mut self, doc: &mut D, at: Option<Position>, input: &Input) -> bool {
        self.since += input.dt;
        if !input.left_down {
            self.anchor = None;
        }
        match (self.anchor, at) {
            (Some(anchor), Some(focus)) => doc.select(Some(DocSelection { anchor, focus })),
            _ => false,
        }
    }
}
