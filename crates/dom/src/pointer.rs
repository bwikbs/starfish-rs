//! E177: what points at the page: the mouse, a pen, or one finger of many.

use crate::NodeId;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PointerType {
    #[default]
    Mouse,
    Pen,
    Touch,
}

impl PointerType {
    /// `PointerEvent.pointerType`.
    pub fn name(self) -> &'static str {
        match self {
            PointerType::Mouse => "mouse",
            PointerType::Pen => "pen",
            PointerType::Touch => "touch",
        }
    }
}

/// Which events an input gives.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Fires {
    /// Pointer events, each with the mouse event that goes with it.
    #[default]
    Both,
    /// A finger on the screen: pointer events alone.
    Pointer,
    /// What a tap makes once it is over: mouse events alone.
    Mouse,
}

/// Whose events the next ones are.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Pointer {
    pub kind: PointerType,
    /// `pointerId`; the mouse is 1.
    pub id: u32,
    pub primary: bool,
    pub fires: Fires,
}

impl Default for Pointer {
    fn default() -> Self {
        Pointer { kind: PointerType::Mouse, id: 1, primary: true, fires: Fires::Both }
    }
}

/// A finger on the screen as a `TouchEvent` lists it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TouchPoint {
    /// `Touch.identifier`.
    pub id: u32,
    /// Where it went down.
    pub target: NodeId,
    pub client: (f32, f32),
    pub page: (f32, f32),
    /// Is the event about this one?
    pub changed: bool,
    /// Is it (still) on the screen?
    pub down: bool,
}
