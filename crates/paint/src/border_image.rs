//! `border-image` (E68-M1, CSS Backgrounds 3 §5): the image cut into nine, the
//! middle of each side repeated as `border-image-repeat` says.

use starfish_layout::{BoxKind, BoxStyleRef, LayoutBox, Rect};
use starfish_style::{BgImage, BgSize, BlendMode, BorderImageRepeat, BorderImageWidth, ComputedStyle};

use crate::background::{is_smooth, tile_size, Sources};
use crate::display::{emit_svg_at, PaintCmd};

/// Draw the border image of `b`, which its border isn't drawn with then. False:
/// there is none, or not yet.
pub(crate) fn emit(b: &LayoutBox, style: &ComputedStyle, src: Sources<'_>, out: &mut Vec<PaintCmd>) -> bool {
    let Some((bi, image)) = style.border_image.as_deref().and_then(|bi| Some((bi, bi.source.as_ref()?))) else {
        return false;
    };
    // Those have the style of the box around them.
    if matches!(b.style, BoxStyleRef::Anonymous(_)) || matches!(b.kind(), BoxKind::LineBox | BoxKind::AnonymousBlock) {
        return false;
    }
    let d = b.painted_dimensions();
    let (bb, e) = (d.border_box(), d.border);
    let widths = [e.top, e.right, e.bottom, e.left];
    // E68-M3
    let out_by: [f32; 4] = std::array::from_fn(|i| match bi.outset[i] {
        BorderImageWidth::Number(n) => n * widths[i],
        BorderImageWidth::Length(l) => l,
        _ => 0.0,
    });
    let x = (bb.x - out_by[3]).round();
    let y = (bb.y - out_by[0]).round();
    let area = Rect {
        x,
        y,
        width: (bb.x + bb.width + out_by[1]).round() - x,
        height: (bb.y + bb.height + out_by[2]).round() - y,
    };
    let natural = match image {
        BgImage::Url(url) => match (src.images.peek(url), src.images.peek_svg(url)) {
            (Some(img), _) => (img.width as f32, img.height as f32),
            (None, Some(svg)) => tile_size(BgSize::Auto, svg.natural, (area.width, area.height)),
            (None, None) => return false,
        },
        // shortcut: no `cross-fade()`; draw it in two layers when a page has one.
        BgImage::CrossFade { .. } => return false,
        _ => (area.width, area.height),
    };
    let side = |i: usize, (w, h): (f32, f32)| if i == 0 || i == 2 { h } else { w };
    let s = &bi.slice;
    let slices = [s.top, s.right, s.bottom, s.left];
    let slices: [f32; 4] = std::array::from_fn(|i| {
        let len = side(i, natural);
        (if s.percent[i] { slices[i] * len } else { slices[i] }).clamp(0.0, len)
    });
    let mut to: [f32; 4] = std::array::from_fn(|i| match bi.width[i] {
        BorderImageWidth::Number(n) => n * widths[i],
        BorderImageWidth::Length(l) => l,
        BorderImageWidth::Percent(p) => p * side(i, (area.width, area.height)),
        BorderImageWidth::Calc(px, p) => (px + p * side(i, (area.width, area.height))).max(0.0),
        BorderImageWidth::Auto if matches!(image, BgImage::Url(_)) => slices[i],
        BorderImageWidth::Auto => widths[i],
    });
    let fit = (area.width / (to[1] + to[3])).min(area.height / (to[0] + to[2]));
    if fit < 1.0 {
        to = to.map(|v| v * fit);
    }
    // The three parts along one axis: where from, where to, and how repeated.
    // `near`, `far`: the sides at its ends, `by`: the scale of what repeats.
    let parts = |at: f32, len: f32, size: f32, near: usize, far: usize, by: f32, mode| {
        let (from, across) = (size - slices[near] - slices[far], len - to[near] - to[far]);
        let middle = pieces(mode, across, from * by).into_iter().map(|(start, n)| {
            // A tile cut off by the end of the side shows a part of its slice.
            let (a, b) = (start.max(0.0), (start + n).min(across));
            let unit = from / n;
            ((slices[near] + (a - start) * unit, (b - a) * unit), (at + to[near] + a, b - a))
        });
        [
            vec![((0.0, slices[near]), (at, to[near]))],
            middle.collect(),
            vec![((size - slices[far], slices[far]), (at + len - to[far], to[far]))],
        ]
    };
    // A side keeps the proportions of its slice; the middle those of the sides.
    let scale = |i: usize, k: usize| match (slices[i] > 0.0, slices[k] > 0.0) {
        (true, _) if to[i] > 0.0 => to[i] / slices[i],
        (_, true) if to[k] > 0.0 => to[k] / slices[k],
        _ => 1.0,
    };
    let columns = |by| parts(area.x, area.width, natural.0, 3, 1, by, bi.repeat[0]);
    let rows = |by| parts(area.y, area.height, natural.1, 0, 2, by, bi.repeat[1]);
    for (i, k) in (0..9).map(|n| (n % 3, n / 3)).filter(|at| *at != (1, 1) || s.fill) {
        // The scales of the side itself, if it is one.
        let xs = &columns(match k {
            0 if slices[0] > 0.0 => to[0] / slices[0],
            2 if slices[2] > 0.0 => to[2] / slices[2],
            _ => scale(0, 2),
        })[i];
        let ys = &rows(match i {
            0 if slices[3] > 0.0 => to[3] / slices[3],
            2 if slices[1] > 0.0 => to[1] / slices[1],
            _ => scale(3, 1),
        })[k];
        for &((cy, ch), (dy, h)) in ys {
            for &((cx, cw), (dx, w)) in xs {
                if cw > 0.0 && ch > 0.0 && w > 0.0 && h > 0.0 {
                    let crop = Rect { x: cx, y: cy, width: cw, height: ch };
                    piece(image, natural, crop, Rect { x: dx, y: dy, width: w, height: h }, style, src, out);
                }
            }
        }
    }
    true
}

/// Where the tiles of `size` are along a side of `len`, and their size.
fn pieces(mode: BorderImageRepeat, len: f32, size: f32) -> Vec<(f32, f32)> {
    if len <= 0.0 || size <= 0.0 {
        return Vec::new();
    }
    // Never more than this many, for a slice of a fraction of a pixel.
    let at = |start: f32, step: f32, n: f32, size| (0..n.min(4096.0) as usize).map(move |i| (start + i as f32 * step, size));
    match mode {
        BorderImageRepeat::Stretch => vec![(0.0, len)],
        BorderImageRepeat::Repeat => {
            // One is in the middle.
            let before = ((len / size - 1.0) / 2.0).ceil().max(0.0);
            at((len - size) / 2.0 - before * size, size, 2.0 * before + 1.0, size).collect()
        }
        BorderImageRepeat::Round => {
            let n = (len / size).round().max(1.0);
            at(0.0, len / n, n, len / n).collect()
        }
        BorderImageRepeat::Space => {
            let n = (len / size).floor();
            let gap = (len - n * size) / (n + 1.0);
            at(gap, size + gap, n, size).collect()
        }
    }
}

/// The part `crop` of the image (of the size `natural`) drawn over `dest`.
fn piece(
    image: &BgImage,
    natural: (f32, f32),
    crop: Rect,
    dest: Rect,
    style: &ComputedStyle,
    src: Sources<'_>,
    out: &mut Vec<PaintCmd>,
) {
    let BgImage::Url(url) = image else {
        out.push(PaintCmd::GradientPart { rect: dest, crop, size: natural, image: image.clone() });
        return;
    };
    let Some(svg) = src.images.peek_svg(url).filter(|_| src.images.peek(url).is_none()) else {
        let (src, smooth) = (url.clone(), is_smooth(style));
        out.push(PaintCmd::ImageBlit { dest, src, src_crop: crop, smooth, blend: BlendMode::Normal });
        return;
    };
    let (sx, sy) = (dest.width / crop.width, dest.height / crop.height);
    // E138-M7: the whole image stretched, whatever its `preserveAspectRatio`.
    let all = Rect { x: 0.0, y: 0.0, width: natural.0, height: natural.1 };
    let m = [sx, 0.0, 0.0, sy, dest.x - crop.x * sx, dest.y - crop.y * sy];
    out.push(PaintCmd::PushClip { rect: dest, radius: [0.0; 4].into() });
    emit_svg_at(svg, src.fonts, src.images, all, m, out);
    out.push(PaintCmd::PopClip);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tiles_of_a_side() {
        use BorderImageRepeat::*;
        assert_eq!(pieces(Stretch, 100.0, 30.0), [(0.0, 100.0)]);
        assert_eq!(pieces(Repeat, 100.0, 40.0), [(-10.0, 40.0), (30.0, 40.0), (70.0, 40.0)]);
        assert_eq!(pieces(Round, 100.0, 40.0), [(0.0, 100.0 / 3.0), (100.0 / 3.0, 100.0 / 3.0), (200.0 / 3.0, 100.0 / 3.0)]);
        assert_eq!(pieces(Space, 100.0, 35.0), [(10.0, 35.0), (55.0, 35.0)]);
        assert_eq!(pieces(Space, 100.0, 120.0), []);
    }
}
