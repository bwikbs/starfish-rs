//! `starfish open` — show the rendered page in a real window (E75-M1).
//!
//! The page is rendered once per window width into a full-height `Pixmap`; the
//! window shows the slice at the current scroll offset.

use minifb::{Key, KeyRepeat, Window, WindowOptions};
use starfish_paint::Pixmap;
use std::time::Instant;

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

/// Overlay scrollbar thumb `(x, y, w, h)` in window pixels; `None` when the
/// page fits the window.
pub fn thumb_rect(
    scroll: f32,
    page_h: u32,
    win_w: usize,
    win_h: usize,
) -> Option<(usize, usize, usize, usize)> {
    let page_h = page_h as usize;
    if page_h <= win_h {
        return None;
    }
    let w = win_w.min(8);
    let h = (win_h * win_h / page_h).max(24).min(win_h);
    let t = (scroll / (page_h - win_h) as f32).clamp(0.0, 1.0);
    let y = (t * (win_h - h) as f32).round() as usize;
    Some((win_w - w, y, w, h))
}

/// One rendered page.
pub struct Frame {
    pub pixmap: Pixmap,
    /// page has CSS animations/transitions → re-render as time advances
    pub animated: bool,
}

/// Open a window and show the page until it is closed (or Esc is pressed).
/// `render` produces the full page for a given viewport width at a given
/// number of seconds since the window opened.
pub fn run(
    title: &str,
    width: usize,
    height: usize,
    mut render: impl FnMut(f32, f32) -> Frame,
) -> Result<(), String> {
    let opts = WindowOptions {
        resize: true,
        ..WindowOptions::default()
    };
    let mut window =
        Window::new(title, width, height, opts).map_err(|e| format!("opening window: {e}"))?;
    window.set_target_fps(60);

    let mut rendered_w = width;
    let start = Instant::now();
    let mut frame = render(width as f32, 0.0);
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
        // shortcut: an animated page re-runs the full pipeline every frame;
        // upgrade to re-sampling styles only when animations stutter.
        if w != rendered_w || frame.animated {
            frame = render(w as f32, start.elapsed().as_secs_f32());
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
        scroll = clamp_scroll(scroll, frame.pixmap.height(), h);

        blit(&frame.pixmap, scroll as usize, w, h, &mut buf);
        if let Some((tx, ty, tw, th)) = thumb_rect(scroll, frame.pixmap.height(), w, h) {
            for row in ty..ty + th {
                for p in &mut buf[row * w + tx..][..tw] {
                    // 50% of 0x404040 over the pixel.
                    *p = ((*p >> 1) & 0x007F_7F7F) + 0x0020_2020;
                }
            }
        }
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
    fn thumb_geometry() {
        // Page fits → no thumb.
        assert_eq!(thumb_rect(0.0, 600, 800, 600), None);
        // 8px wide at the right edge, proportional height, top at scroll 0.
        assert_eq!(thumb_rect(0.0, 1200, 800, 600), Some((792, 0, 8, 300)));
        // Max scroll → flush with the bottom.
        let (_, y, _, h) = thumb_rect(600.0, 1200, 800, 600).unwrap();
        assert_eq!(y + h, 600);
        // Huge page → minimum height.
        assert_eq!(thumb_rect(0.0, 1_000_000, 800, 600).unwrap().3, 24);
        // Tiny windows don't overflow.
        assert_eq!(thumb_rect(50.0, 100, 3, 10), Some((0, 0, 3, 10)));
        assert_eq!(thumb_rect(0.0, 100, 0, 0), Some((0, 0, 0, 0)));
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
