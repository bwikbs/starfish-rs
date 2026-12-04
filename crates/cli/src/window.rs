//! `starfish open` — show the rendered page in a real window (E75-M1).
//!
//! The page is rendered once per window width into a full-height `Pixmap`; the
//! window shows the slice at the current scroll offset.

use minifb::{CursorStyle, Key, KeyRepeat, MouseButton, MouseMode, Window, WindowOptions};
use starfish_paint::{PageInfo, Pixmap, Rect, Url};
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

/// The link under page-space point (`x`, `y`), if any.
pub fn link_at(links: &[(Rect, Url)], x: f32, y: f32) -> Option<&Url> {
    links
        .iter()
        .find(|(r, _)| x >= r.x && x < r.x + r.width && y >= r.y && y < r.y + r.height)
        .map(|(_, u)| u)
}

/// Open a window on `start` and browse until it is closed (or Esc is pressed).
/// `load` fetches a document; `render` paints it for a viewport width at a
/// number of seconds since it was loaded. Clicking a link navigates, F5
/// reloads, Alt+Left goes back.
pub fn run<D>(
    start: Url,
    width: usize,
    height: usize,
    mut load: impl FnMut(&Url) -> Result<D, String>,
    mut render: impl FnMut(&D, f32, f32) -> (Pixmap, PageInfo),
) -> Result<(), String> {
    let mut doc = load(&start)?;
    let opts = WindowOptions {
        resize: true,
        ..WindowOptions::default()
    };
    let mut window =
        Window::new("starfish", width, height, opts).map_err(|e| format!("opening window: {e}"))?;
    window.set_target_fps(60);

    let mut history = vec![start];
    // 0 forces the first loop iteration to render (and set the title).
    let mut rendered_w = 0;
    let mut loaded = Instant::now();
    let (mut page, mut info) = (Pixmap::new(1, 1).unwrap(), PageInfo::default());
    let mut scroll = 0.0f32;
    let mut was_down = false;
    let mut buf = Vec::new();

    while window.is_open() && !window.is_key_down(Key::Escape) {
        let (w, h) = window.get_size();
        if w == 0 || h == 0 {
            window.update();
            continue;
        }

        let hover = window
            .get_mouse_pos(MouseMode::Discard)
            .and_then(|(x, y)| link_at(&info.links, x, y + scroll));
        window.set_cursor_style(if hover.is_some() {
            CursorStyle::ClosedHand
        } else {
            CursorStyle::Arrow
        });
        let down = window.get_mouse_down(MouseButton::Left);
        let clicked = down && !was_down;
        was_down = down;
        let alt = window.is_key_down(Key::LeftAlt) || window.is_key_down(Key::RightAlt);
        let back = alt && window.is_key_pressed(Key::Left, KeyRepeat::No) && history.len() > 1;
        let target = if back {
            Some(history[history.len() - 2].clone())
        } else if window.is_key_pressed(Key::F5, KeyRepeat::No) {
            history.last().cloned()
        } else if clicked {
            hover.cloned()
        } else {
            None
        };
        if let Some(url) = target {
            // shortcut: a `#fragment` link reloads the page at the top instead
            // of scrolling to the target; handle same-document navigation when
            // anchor links matter.
            match load(&url) {
                Ok(d) => {
                    if back {
                        history.pop();
                    } else if history.last() != Some(&url) {
                        history.push(url);
                    }
                    doc = d;
                    loaded = Instant::now();
                    scroll = 0.0;
                    rendered_w = 0;
                }
                // A broken link keeps the current page.
                Err(e) => eprintln!("starfish: {e}"),
            }
        }

        // shortcut: a width change re-runs the whole pipeline (scripts included)
        // synchronously; upgrade to relayout-only + debounce when resize lags.
        // shortcut: an animated page re-runs the full pipeline every frame;
        // upgrade to re-sampling styles only when animations stutter.
        if w != rendered_w || info.animated {
            (page, info) = render(&doc, w as f32, loaded.elapsed().as_secs_f32());
            if rendered_w == 0 {
                let url = history.last().unwrap().as_str();
                window.set_title(&format!(
                    "{} — starfish",
                    info.title.as_deref().unwrap_or(url)
                ));
            }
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
        if let Some((tx, ty, tw, th)) = thumb_rect(scroll, page.height(), w, h) {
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
    fn link_hit_test() {
        let url = |s| Url::parse(s).unwrap();
        let rect = |x, y| Rect {
            x,
            y,
            width: 50.0,
            height: 20.0,
        };
        let links = [
            (rect(10.0, 10.0), url("http://a.test/")),
            (rect(10.0, 900.0), url("http://b.test/")),
        ];
        assert_eq!(link_at(&links, 10.0, 10.0), Some(&links[0].1));
        // Right/bottom edges are exclusive.
        assert_eq!(link_at(&links, 60.0, 10.0), None);
        assert_eq!(link_at(&links, 5.0, 15.0), None);
        // Page-space y: a click at window y=5 scrolled by 900 hits the 2nd link.
        assert_eq!(link_at(&links, 20.0, 5.0 + 900.0), Some(&links[1].1));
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
