//! E185: the visual viewport (CSSOM View §3): the part of the window's page that two
//! fingers made larger. The page is laid out, and gets its events, as without it.

/// As far as Chrome goes.
const MOST: f32 = 4.0;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Zoom {
    pub scale: f32,
    /// Its corner in the window as it is without it (CSS px).
    pub at: (f32, f32),
}

impl Zoom {
    pub const NONE: Zoom = Zoom { scale: 1.0, at: (0.0, 0.0) };

    /// The point of the unzoomed window that is shown at `p`.
    pub fn point(&self, p: (f32, f32)) -> (f32, f32) {
        (self.at.0 + p.0 / self.scale, self.at.1 + p.1 / self.scale)
    }

    /// Its corner moves to `to`, if the window reaches so far. Returns by how much it does not.
    pub fn move_to(&mut self, to: (f32, f32), size: (usize, usize)) -> (f32, f32) {
        let room = |size: usize| size as f32 * (1.0 - 1.0 / self.scale);
        self.at = (to.0.clamp(0.0, room(size.0)), to.1.clamp(0.0, room(size.1)));
        (to.0 - self.at.0, to.1 - self.at.1)
    }

    /// `by` times as large, with what was shown at `from` at `to`. Returns what `move_to` does.
    pub fn pinch(&mut self, by: f32, from: (f32, f32), to: (f32, f32), size: (usize, usize)) -> (f32, f32) {
        let held = self.point(from);
        self.scale = (self.scale * by).clamp(1.0, MOST);
        self.move_to((held.0 - to.0 / self.scale, held.1 - to.1 / self.scale), size)
    }

    /// The window `from`, `w` px wide, as it is shown.
    // shortcut: the pixels are made larger, so text gets soft; paint the page at the scale
    // once the rasteriser can.
    pub fn show(&self, from: &[u32], w: usize, to: &mut Vec<u32>) {
        let h = from.len() / w;
        // For each pixel the two it is between, and how near the second is (of 256).
        let between = |n: usize, at: f32| -> Vec<(usize, usize, u32)> {
            let place = |i: usize| (at + (i as f32 + 0.5) / self.scale - 0.5).clamp(0.0, (n - 1) as f32);
            let split = |p: f32| (p as usize, (p as usize + 1).min(n - 1), (p.fract() * 256.0) as u32);
            (0..n).map(|i| split(place(i))).collect()
        };
        // Two of the channels at a time.
        let mix = |a: u32, b: u32, t: u32| {
            let two = |a: u32, b: u32| (a * (256 - t) + b * t) >> 8 & 0x00FF_00FF;
            two(a & 0x00FF_00FF, b & 0x00FF_00FF) | two(a >> 8 & 0x00FF_00FF, b >> 8 & 0x00FF_00FF) << 8
        };
        let columns = between(w, self.at.0);
        to.clear();
        to.reserve(from.len());
        for (y0, y1, ty) in between(h, self.at.1) {
            let (a, b) = (&from[y0 * w..][..w], &from[y1 * w..][..w]);
            to.extend(columns.iter().map(|&(x0, x1, tx)| mix(mix(a[x0], a[x1], tx), mix(b[x0], b[x1], tx), ty)));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pinch_keeps_what_is_between_the_fingers() {
        let (mut z, size) = (Zoom::NONE, (200, 100));
        assert_eq!(z.pinch(2.0, (50.0, 40.0), (60.0, 40.0), size), (0.0, 0.0));
        assert_eq!((z.point((60.0, 40.0)), z.at), ((50.0, 40.0), (20.0, 20.0)));
        assert_eq!(z.move_to((130.0, -5.0), size), (30.0, -5.0));
        z.pinch(9.0, (0.0, 0.0), (0.0, 0.0), size);
        assert_eq!(z.scale, MOST);
        z.pinch(0.01, (9.0, 9.0), (9.0, 9.0), size);
        assert_eq!(z, Zoom::NONE);
    }

    #[test]
    fn pixels_between_others_are_mixed() {
        let (z, mut out) = (Zoom { scale: 2.0, at: (0.0, 0.0) }, Vec::new());
        z.show(&[0, 0x00FF_FFFF, 0, 0x00FF_FFFF], 2, &mut out);
        assert_eq!(out, [0, 0x003F_3F3F, 0, 0x003F_3F3F]);
        Zoom::NONE.show(&[1, 2, 3, 4], 2, &mut out);
        assert_eq!(out, [1, 2, 3, 4]);
    }
}
