//! E177-M2: `touch-action` (Pointer Events §8): what a finger may do with the page.

/// The ways the page may be scrolled, and the rest, as bits.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TouchAction(u8);

impl TouchAction {
    pub const NONE: TouchAction = TouchAction(0);
    pub const LEFT: TouchAction = TouchAction(1);
    pub const RIGHT: TouchAction = TouchAction(2);
    pub const UP: TouchAction = TouchAction(4);
    pub const DOWN: TouchAction = TouchAction(8);
    pub const PINCH: TouchAction = TouchAction(16);
    const MANIPULATION: TouchAction = TouchAction(31);
    pub const PAN_X: TouchAction = TouchAction(3);
    pub const PAN_Y: TouchAction = TouchAction(12);
    pub const AUTO: TouchAction = TouchAction(63);

    pub fn parse(value: &str) -> Option<TouchAction> {
        let value = value.trim().to_ascii_lowercase();
        match value.as_str() {
            "auto" => return Some(TouchAction::AUTO),
            "none" => return Some(TouchAction::NONE),
            "manipulation" => return Some(TouchAction::MANIPULATION),
            _ => {}
        }
        // One of each kind, in any order.
        let (mut all, mut seen) = (0, 0);
        for word in value.split_ascii_whitespace() {
            let (bits, kind) = match word {
                "pan-x" => (3, 3),
                "pan-left" => (1, 3),
                "pan-right" => (2, 3),
                "pan-y" => (12, 12),
                "pan-up" => (4, 12),
                "pan-down" => (8, 12),
                "pinch-zoom" => (16, 16),
                _ => return None,
            };
            if seen & kind != 0 {
                return None;
            }
            (all, seen) = (all | bits, seen | kind);
        }
        (seen != 0).then_some(TouchAction(all))
    }

    pub fn allows(self, way: TouchAction) -> bool {
        self.0 & way.0 == way.0
    }

    /// What both allow.
    pub fn and(self, other: TouchAction) -> TouchAction {
        TouchAction(self.0 & other.0)
    }
}

impl std::fmt::Display for TouchAction {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match *self {
            TouchAction::AUTO => return f.write_str("auto"),
            TouchAction::NONE => return f.write_str("none"),
            TouchAction::MANIPULATION => return f.write_str("manipulation"),
            _ => {}
        }
        let x = ["", "pan-left", "pan-right", "pan-x"][usize::from(self.0 & 3)];
        let y = ["", "pan-up", "pan-down", "pan-y"][usize::from(self.0 >> 2 & 3)];
        let pinch = if self.allows(TouchAction::PINCH) { "pinch-zoom" } else { "" };
        let words: Vec<&str> = [x, y, pinch].into_iter().filter(|w| !w.is_empty()).collect();
        f.write_str(&words.join(" "))
    }
}

#[cfg(test)]
mod tests {
    use super::TouchAction;

    #[test]
    fn touch_action_values() {
        let round = |v: &str| TouchAction::parse(v).map(|t| t.to_string());
        for v in ["auto", "none", "manipulation", "pan-x", "pan-left pan-y", "pinch-zoom"] {
            assert_eq!(round(v).as_deref(), Some(v));
        }
        assert_eq!(round("PINCH-ZOOM pan-up pan-right").as_deref(), Some("pan-right pan-up pinch-zoom"));
        assert_eq!(round("pan-x pan-y pinch-zoom").as_deref(), Some("manipulation"));
        for v in ["", "pan-x pan-left", "auto pan-x", "pan-z", "pan-y pan-y"] {
            assert_eq!(round(v), None, "{v}");
        }
    }
}
