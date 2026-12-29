//! `starfish open` — show the rendered page in a real window (E75-M1): the
//! minifb side of [`Shell`].

use starfish::shell::{self, Doc, Input, Shell};
use minifb::{
    CursorStyle, InputCallback, Key, KeyRepeat, MouseButton, MouseMode, Window, WindowOptions,
};
use starfish_paint::Url;
use std::cell::RefCell;
use std::rc::Rc;
use std::time::Instant;

/// The keys the shell reads, and whether holding one repeats it.
const KEYS: [(Key, KeyRepeat, shell::Key); 20] = [
    (Key::Tab, KeyRepeat::Yes, shell::Key::Tab),
    (Key::Enter, KeyRepeat::No, shell::Key::Enter),
    (Key::NumPadEnter, KeyRepeat::No, shell::Key::Enter),
    (Key::Backspace, KeyRepeat::Yes, shell::Key::Backspace),
    (Key::Delete, KeyRepeat::Yes, shell::Key::Delete),
    (Key::Space, KeyRepeat::Yes, shell::Key::Space),
    // Not with Alt: see `run`.
    (Key::Left, KeyRepeat::Yes, shell::Key::Left),
    (Key::Right, KeyRepeat::Yes, shell::Key::Right),
    (Key::Up, KeyRepeat::Yes, shell::Key::Up),
    (Key::Down, KeyRepeat::Yes, shell::Key::Down),
    (Key::PageUp, KeyRepeat::Yes, shell::Key::PageUp),
    (Key::PageDown, KeyRepeat::Yes, shell::Key::PageDown),
    (Key::Home, KeyRepeat::Yes, shell::Key::Home),
    (Key::End, KeyRepeat::Yes, shell::Key::End),
    (Key::F5, KeyRepeat::No, shell::Key::F5),
    (Key::Escape, KeyRepeat::No, shell::Key::Escape), // E101-M5
    // E101-M3: read with Ctrl held (`Input::ctrl`).
    (Key::A, KeyRepeat::No, shell::Key::A),
    (Key::C, KeyRepeat::No, shell::Key::C),
    (Key::X, KeyRepeat::No, shell::Key::X),
    (Key::V, KeyRepeat::Yes, shell::Key::V),
];

/// The text typed by the code points minifb reported: control characters
/// (Enter, Backspace, Tab, Esc, Delete — handled as keys) and invalid code
/// points are dropped.
pub fn typed_text(chars: &[u32]) -> String {
    chars
        .iter()
        .filter_map(|&c| char::from_u32(c))
        .filter(|c| !c.is_control())
        .collect()
}

/// Collects the characters minifb reports between frames.
struct Typed(Rc<RefCell<Vec<u32>>>);

impl InputCallback for Typed {
    fn add_char(&mut self, uni_char: u32) {
        self.0.borrow_mut().push(uni_char);
    }
}

/// Open a window on `start` and browse until it is closed (or Esc is pressed).
/// `load` fetches a document; see [`Shell`] for what the window does.
pub fn run<D: Doc>(
    start: Url,
    width: usize,
    height: usize,
    load: impl FnMut(&Url, Option<&shell::Post>) -> Result<D, String>,
    clipboard: Rc<dyn starfish::clipboard::Clipboard>, // E101-M3
) -> Result<(), String> {
    let mut shell = Shell::new(start, load)?;
    shell.clipboard = clipboard; // E101-M3
    let opts = WindowOptions {
        resize: true,
        ..WindowOptions::default()
    };
    let mut window =
        Window::new("starfish", width, height, opts).map_err(|e| format!("opening window: {e}"))?;
    window.set_target_fps(60);
    let chars = Rc::new(RefCell::new(Vec::new()));
    window.set_input_callback(Box::new(Typed(chars.clone())));
    // When the shell last got a frame.
    let mut last = Instant::now();

    // E101-M5: Esc closes an open `<select>` popup (the shell gets the key),
    // else the window.
    while window.is_open()
        && (!window.is_key_pressed(Key::Escape, KeyRepeat::No) || shell.popup_open())
    {
        let (w, h) = window.get_size();
        if w == 0 || h == 0 {
            window.update();
            continue;
        }
        let now = Instant::now();
        let alt = window.is_key_down(Key::LeftAlt) || window.is_key_down(Key::RightAlt);
        // Holding Alt+Left / Alt+Right must not walk the whole history.
        let repeat = |k, repeat| match k {
            Key::Left | Key::Right if alt => KeyRepeat::No,
            _ => repeat,
        };
        let shift = window.is_key_down(Key::LeftShift) || window.is_key_down(Key::RightShift);
        // E197-M1: with Shift, a wheel that turns one way only scrolls sideways.
        let wheel = match window.get_scroll_wheel().unwrap_or_default() {
            (0.0, dy) if shift => (dy, 0.0),
            wheel => wheel,
        };
        let input = Input {
            size: (w, h),
            mouse: window.get_mouse_pos(MouseMode::Discard),
            mouse_clamped: window.get_mouse_pos(MouseMode::Clamp),
            left_down: window.get_mouse_down(MouseButton::Left),
            // E177-M4
            other_buttons: u16::from(window.get_mouse_down(MouseButton::Right)) * 2
                + u16::from(window.get_mouse_down(MouseButton::Middle)) * 4,
            // shortcut: minifb knows no touch screen and no pen; fill these from a
            // platform layer that does.
            pen: false,
            touches: Vec::new(),
            wheel_x: wheel.0,
            wheel_y: wheel.1,
            keys: KEYS
                .iter()
                .filter(|(k, r, _)| window.is_key_pressed(*k, repeat(*k, *r)))
                .map(|&(_, _, k)| k)
                .collect(),
            alt,
            shift,
            // The characters are drained even when nothing takes them.
            text: typed_text(&std::mem::take(&mut *chars.borrow_mut())),
            dt: (now - last).as_secs_f32(),
            // E101-M5
            // shortcut: minifb reports committed characters only (they arrive
            // as `text`), so no composition events fire in this window; fill
            // this from a platform layer that reports pre-edit text (IME).
            composition: None,
            // E101-M3
            ctrl: window.is_key_down(Key::LeftCtrl) || window.is_key_down(Key::RightCtrl),
        };
        last = now;
        let out = shell.frame(&input);
        if let Some(title) = &out.title {
            window.set_title(title);
        }
        window.set_cursor_style(if out.hand_cursor {
            CursorStyle::ClosedHand
        } else {
            CursorStyle::Arrow
        });
        window
            .update_with_buffer(out.frame, w, h)
            .map_err(|e| format!("presenting frame: {e}"))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn typed_text_drops_control_characters() {
        // Enter, Backspace, Tab, Esc, Delete, a C1 control and an invalid
        // code point are dropped; a space is text.
        let chars = [0x61, 0x0D, 0x08, 0x09, 0x1B, 0x7F, 0x85, 0xD800, 0x20, 0x62];
        assert_eq!(typed_text(&chars), "a b");
        // Hangul and non-BMP characters are kept.
        assert_eq!(typed_text(&[0xD55C, 0xAE00, 0x1F600]), "한글😀");
        // Nothing typed (or only control keys) → nothing to insert.
        assert!(typed_text(&[]).is_empty());
        assert!(typed_text(&[0x0D, 0x08]).is_empty());
    }
}
