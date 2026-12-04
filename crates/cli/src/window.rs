//! `starfish open` — show the rendered page in a real window (E75-M1).
//!
//! The page is rendered once per window width into a full-height `Pixmap`; the
//! window shows the slice at the current scroll offset.

use minifb::{Key, KeyRepeat, Window, WindowOptions};
use starfish_paint::Pixmap;

/// Pixels scrolled per arrow-key press / wheel notch.
const LINE: f32 = 40.0;

/// Clamp a scroll offset to `[0, page_h - win_h]`.
pub fn clamp_scroll(y: f32, page_h: u32, win_h: usize) -> f32 {
    y.clamp(0.0, (page_h as f32 - win_h as f32).max(0.0))
}

/// Fill `buf` (0RGB, `w`×`h`) with the slice of `page` starting at row
/// `scroll_y`, composited over white. Area outside the page stays white.
pub fn blit(page: &Pixmap, scroll_y: usize, w: usize, h: usize, buf: &mut Vec<u32>) {
    buf.clear();
    buf.resize(w * h, 0x00FF_FFFF);
    let pw = page.width() as usize;
    let rows = h.min((page.height() as usize).saturating_sub(scroll_y));
    for row in 0..rows {
        let src = &page.pixels()[(scroll_y + row) * pw..][..pw];
        for (d, s) in buf[row * w..][..w.min(pw)].iter_mut().zip(src) {
            // Premultiplied source over white: c + (255 - a).
            let inv = 255 - s.alpha() as u32;
            *d = (s.red() as u32 + inv) << 16
                | (s.green() as u32 + inv) << 8
                | (s.blue() as u32 + inv);
        }
    }
}

/// Open a window and show the page until it is closed (or Esc is pressed).
/// `render` produces the full page for a given viewport width.
pub fn run(
    title: &str,
    width: usize,
    height: usize,
    mut render: impl FnMut(f32) -> Pixmap,
) -> Result<(), String> {
    let opts = WindowOptions {
        resize: true,
        ..WindowOptions::default()
    };
    let mut window =
        Window::new(title, width, height, opts).map_err(|e| format!("opening window: {e}"))?;
    window.set_target_fps(60);

    let mut rendered_w = width;
    let mut page = render(width as f32);
    let mut scroll = 0.0f32;
    let mut buf = Vec::new();

    while window.is_open() && !window.is_key_down(Key::Escape) {
        let (w, h) = window.get_size();
        if w == 0 || h == 0 {
            window.update();
            continue;
        }
        // shortcut: a width change re-runs the whole pipeline (scripts included)
        // synchronously; upgrade to relayout-only + debounce when resize lags.
        if w != rendered_w {
            page = render(w as f32);
            rendered_w = w;
        }

        if let Some((_, dy)) = window.get_scroll_wheel() {
            // X11 reports ±10 per notch, positive = wheel up.
            scroll -= dy / 10.0 * LINE;
        }
        let pressed = |k| window.is_key_pressed(k, KeyRepeat::Yes);
        if pressed(Key::Down) {
            scroll += LINE;
        }
        if pressed(Key::Up) {
            scroll -= LINE;
        }
        if pressed(Key::PageDown) || pressed(Key::Space) {
            scroll += h as f32 * 0.9;
        }
        if pressed(Key::PageUp) {
            scroll -= h as f32 * 0.9;
        }
        if pressed(Key::Home) {
            scroll = 0.0;
        }
        if pressed(Key::End) {
            scroll = f32::MAX;
        }
        scroll = clamp_scroll(scroll, page.height(), h);

        blit(&page, scroll as usize, w, h, &mut buf);
        window
            .update_with_buffer(&buf, w, h)
            .map_err(|e| format!("presenting frame: {e}"))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scroll_clamps_to_page() {
        assert_eq!(clamp_scroll(-5.0, 1000, 600), 0.0);
        assert_eq!(clamp_scroll(250.0, 1000, 600), 250.0);
        assert_eq!(clamp_scroll(f32::MAX, 1000, 600), 400.0);
        // Page shorter than the window: nothing to scroll.
        assert_eq!(clamp_scroll(50.0, 300, 600), 0.0);
    }

    #[test]
    fn blit_slices_composites_and_pads() {
        // 2×3 page: row 0 opaque red, row 1 opaque blue, row 2 transparent.
        let mut page = Pixmap::new(2, 3).unwrap();
        page.data_mut()[..16].copy_from_slice(&[
            255, 0, 0, 255, 255, 0, 0, 255, // red
            0, 0, 255, 255, 0, 0, 255, 255, // blue
        ]);
        let mut buf = Vec::new();
        // 3×3 window scrolled by one row: blue, transparent→white, past-end→white;
        // the third column is beyond the page → white.
        blit(&page, 1, 3, 3, &mut buf);
        let (b, w) = (0x0000_00FF, 0x00FF_FFFF);
        assert_eq!(buf, [b, b, w, w, w, w, w, w, w]);
    }
}
