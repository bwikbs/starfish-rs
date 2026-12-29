//! E159-M4: the native look of form controls: that of Chrome on Linux.

use starfish_css::Rgba;
use starfish_dom::{Document, NodeId};
use starfish_layout::Rect;
use starfish_style::{BlendMode, ComputedStyle, Direction};

use crate::display::{emit_shape, to_pixels, PaintCmd, SvgGeom};

const fn gray(v: u8, a: u8) -> Rgba {
    Rgba {
        r: v,
        g: v,
        b: v,
        a,
    }
}
/// The line around a control, that of a disabled one, and that of a bar.
const LINE: Rgba = gray(0x76, 255);
const LINE_DISABLED: Rgba = gray(0x76, 77);
const LINE_BAR: Rgba = gray(0x76, 128);
const DISABLED: Rgba = gray(0xcb, 255);
pub(crate) const TRACK: Rgba = gray(0xef, 255);
/// `accent-color: auto`.
pub(crate) const ACCENT: Rgba = Rgba {
    r: 0,
    g: 0x75,
    b: 0xff,
    a: 255,
};
/// A selected row of a listbox without the focus.
pub(crate) const SELECTED: Rgba = gray(0xce, 255);
/// Of a `<meter>`: its value in the best region, the next and the other.
pub(crate) const METER: [Rgba; 3] = [
    Rgba {
        r: 0x10,
        g: 0x7c,
        b: 0x10,
        a: 255,
    },
    Rgba {
        r: 0xff,
        g: 0xb9,
        b: 0,
        a: 255,
    },
    Rgba {
        r: 0xd8,
        g: 0x3b,
        b: 0x01,
        a: 255,
    },
];

/// How a control is painted: its accent colour, and whether it can be used.
#[derive(Clone, Copy)]
pub(crate) struct Look {
    pub accent: Rgba,
    pub field: Rgba,
    pub disabled: bool,
}

/// A rounded box with a line of 1px in it, all around.
pub(crate) fn field(r: Rect, radius: f32, fill: Rgba, line: Rgba, out: &mut Vec<PaintCmd>) {
    let r = to_pixels(r);
    let (w, h) = ((r.width - 1.0).max(0.0), (r.height - 1.0).max(0.0));
    let geom = SvgGeom::Rect {
        x: r.x + 0.5,
        y: r.y + 0.5,
        w,
        h,
        rx: radius,
        ry: radius,
    };
    emit_shape(geom, Some(fill), Some(line), 1.0, out);
}

fn round(r: Rect, radius: f32, color: Rgba, out: &mut Vec<PaintCmd>) {
    out.push(PaintCmd::FillRect {
        rect: r,
        color,
        radius: [radius; 4].into(),
        blend: BlendMode::Normal,
    });
}

/// E160-M1: the icon for a picture there is none of, 16px wide: a page with a corner
/// turned down and a hill on it.
pub(crate) fn missing_icon((x, y): (f32, f32), out: &mut Vec<PaintCmd>) {
    let (x, y) = (x.round(), y.round());
    let sky = Rgba {
        r: 0xc6,
        g: 0xdc,
        b: 0xf5,
        a: 255,
    };
    let hill = Rgba {
        r: 0x5a,
        g: 0xa6,
        b: 0x46,
        a: 255,
    };
    let mut shape = |points: &[(f32, f32)], fill, line| {
        let at: Vec<_> = points.iter().map(|p| (x + p.0, y + p.1)).collect();
        let ops = crate::svg_path::points_to_ops(&at, true);
        emit_shape(SvgGeom::Path(ops), Some(fill), line, 1.0, out);
    };
    let edge = Some(gray(0x9a, 255));
    let page = [(1.5, 1.5), (10.5, 1.5), (14.5, 5.5), (14.5, 14.5), (1.5, 14.5)];
    shape(&page, sky, edge);
    shape(&[(2.0, 14.0), (2.0, 12.0), (7.0, 8.0), (12.0, 14.0)], hill, None);
    shape(&[(10.5, 1.5), (10.5, 5.5), (14.5, 5.5)], gray(0xff, 255), edge);
}

/// An image without its picture that stands empty in the size it has.
pub(crate) fn missing_image(r: Rect, icon: bool, out: &mut Vec<PaintCmd>) {
    let r = to_pixels(r);
    // One too small for the icon shows nothing: they count visits.
    if r.width < 18.0 || r.height < 18.0 {
        return;
    }
    let (right, bottom) = (r.x + r.width - 1.0, r.y + r.height - 1.0);
    let (across, down) = (Rect { height: 1.0, ..r }, Rect { width: 1.0, ..r });
    for side in [
        across,
        Rect { y: bottom, ..across },
        down,
        Rect { x: right, ..down },
    ] {
        round(side, 0.0, gray(0xc0, 255), out);
    }
    if icon {
        out.push(PaintCmd::PushClip {
            rect: Rect {
                x: r.x + 1.0,
                y: r.y + 1.0,
                width: (r.width - 2.0).max(0.0),
                height: (r.height - 2.0).max(0.0),
            },
            radius: [0.0; 4].into(),
        });
        missing_icon((r.x + 2.0, r.y + 2.0), out);
        out.push(PaintCmd::PopClip);
    }
}

/// What shows on the accent colour: dark on a light one.
fn mark_on(c: Rgba) -> Rgba {
    let part = |v: u8| (v as f32 / 255.0).powf(2.2);
    let light = 0.2126 * part(c.r) + 0.7152 * part(c.g) + 0.0722 * part(c.b);
    // (A contrast of less than 3 with white.)
    gray(if light > 0.3 { 0x3b } else { 0xff }, 255)
}

impl Look {
    /// Of a box to choose with.
    pub fn fill(self) -> Rgba {
        Rgba {
            a: if self.disabled { 77 } else { self.field.a },
            ..self.field
        }
    }

    fn colors(self, on: bool) -> (Rgba, Rgba) {
        match (self.disabled, on) {
            (true, true) => (gray(0xd1, 255), gray(0xd1, 255)),
            (true, false) => (self.fill(), LINE_DISABLED),
            (false, true) => (self.accent, self.accent),
            (false, false) => (self.fill(), LINE),
        }
    }

    pub fn checkbox(self, r: Rect, checked: bool, out: &mut Vec<PaintCmd>) {
        let (fill, line) = self.colors(checked);
        if !checked {
            return field(r, 2.0, fill, line, out);
        }
        round(r, 2.0, fill, out);
        let at = |x: f32, y: f32| (r.x + x * r.width, r.y + y * r.height);
        let tick =
            crate::svg_path::points_to_ops(&[at(0.2, 0.5), at(0.4, 0.7), at(0.8, 0.2)], false);
        let mark = if self.disabled {
            gray(0xed, 255)
        } else {
            mark_on(self.accent)
        };
        emit_shape(SvgGeom::Path(tick), None, Some(mark), 0.16 * r.height, out);
    }

    pub fn radio(self, r: Rect, checked: bool, out: &mut Vec<PaintCmd>) {
        let (fill, line) = self.colors(checked);
        let size = r.width.min(r.height);
        let mut circle = |r_: f32, fill: Rgba, line: Option<Rgba>| {
            let geom = SvgGeom::Ellipse {
                cx: r.x + r.width / 2.0,
                cy: r.y + r.height / 2.0,
                rx: r_,
                ry: r_,
            };
            emit_shape(geom, Some(fill), line, line.map_or(0.0, |_| 1.0), out);
        };
        circle(
            size / 2.0 - 0.5,
            if checked { self.field } else { fill },
            Some(line),
        );
        if checked {
            circle(0.3 * size, fill, None);
        }
    }

    /// The bar of a `<input type=range>`, a `<progress>` or a `<meter>`: `fill` up to `to`.
    pub fn bar(self, r: Rect, filled: Rect, fill: Rgba, out: &mut Vec<PaintCmd>) {
        let radius = r.height.min(r.width) / 2.0;
        round(
            r,
            radius,
            if self.disabled {
                gray(0xfa, 255)
            } else {
                TRACK
            },
            out,
        );
        if filled.width > 0.0 && filled.height > 0.0 {
            out.push(PaintCmd::PushClip {
                rect: r,
                radius: [radius; 4].into(),
            });
            round(filled, 0.0, fill, out);
            out.push(PaintCmd::PopClip);
        }
        let (w, h) = ((r.width - 1.0).max(0.0), (r.height - 1.0).max(0.0));
        let geom = SvgGeom::Rect {
            x: r.x + 0.5,
            y: r.y + 0.5,
            w,
            h,
            rx: h.min(w) / 2.0,
            ry: h.min(w) / 2.0,
        };
        emit_shape(
            geom,
            None,
            Some(if self.disabled {
                LINE_DISABLED
            } else {
                LINE_BAR
            }),
            1.0,
            out,
        );
    }

    /// A slider in the content box `r`, its thumb `frac` of the way.
    pub fn range(self, r: Rect, way: Slider, frac: f32, out: &mut Vec<PaintCmd>) {
        let (cx, cy) = way.thumb(r, frac);
        let fill = if self.disabled { DISABLED } else { self.accent };
        let mut track = match way.vertical {
            false => Rect { y: cy - 4.0, height: 8.0, ..r },
            true => Rect { x: cx - 4.0, width: 8.0, ..r },
        };
        let whole = track;
        match way {
            Slider { vertical: false, back: false } => track.width = cx - r.x,
            Slider { vertical: true, back: false } => track.height = cy - r.y,
            Slider { vertical: false, back: true } => (track.x, track.width) = (cx, r.x + r.width - cx),
            Slider { vertical: true, back: true } => (track.y, track.height) = (cy, r.y + r.height - cy),
        }
        self.bar(whole, track, fill, out);
        emit_shape(SvgGeom::Ellipse { cx, cy, rx: 8.0, ry: 8.0 }, Some(fill), None, 0.0, out);
    }
}

/// E178-M1: which way a slider goes: down for a vertical `writing-mode`, back for
/// `direction: rtl`.
#[derive(Clone, Copy)]
pub(crate) struct Slider {
    pub vertical: bool,
    pub back: bool,
}

impl Slider {
    /// The radius of the thumb.
    pub const THUMB: f32 = 8.0;

    pub fn of(style: &ComputedStyle) -> Slider {
        Slider { vertical: style.writing_mode.is_vertical(), back: style.direction == Direction::Rtl }
    }

    /// How far the thumb can go in the content box `r`.
    pub fn way(self, r: Rect) -> f32 {
        (if self.vertical { r.height } else { r.width } - 2.0 * Self::THUMB).max(0.0)
    }

    /// The middle of the thumb, `frac` (0 to 1) of the way along `r`.
    pub fn thumb(self, r: Rect, frac: f32) -> (f32, f32) {
        let along = Self::THUMB + self.way(r) * if self.back { 1.0 - frac } else { frac };
        match self.vertical {
            false => (r.x + along, r.y + r.height / 2.0),
            true => (r.x + r.width / 2.0, r.y + along),
        }
    }

    /// The `frac` of a thumb with its middle at `at`; it may be out of 0 to 1.
    pub fn frac(self, r: Rect, at: (f32, f32)) -> f32 {
        let along = if self.vertical { at.1 - r.y } else { at.0 - r.x } - Self::THUMB;
        let frac = along / self.way(r).max(1.0);
        if self.back { 1.0 - frac } else { frac }
    }
}

/// The arrow of a `<select>`, its middle at `at`.
pub(crate) fn chevron(at: (f32, f32), color: Rgba, out: &mut Vec<PaintCmd>) {
    let points = [
        (at.0 - 4.0, at.1 - 2.0),
        (at.0, at.1 + 2.0),
        (at.0 + 4.0, at.1 - 2.0),
    ];
    emit_shape(
        SvgGeom::Path(crate::svg_path::points_to_ops(&points, false)),
        None,
        Some(color),
        2.0,
        out,
    );
}

/// What opens the picker of a date (a calendar) or a time (a clock).
pub(crate) fn picker((cx, cy): (f32, f32), time: bool, color: Rgba, out: &mut Vec<PaintCmd>) {
    if time {
        emit_shape(
            SvgGeom::Ellipse {
                cx,
                cy,
                rx: 5.4,
                ry: 5.4,
            },
            None,
            Some(color),
            1.2,
            out,
        );
        let hands = [(cx, cy - 3.2), (cx, cy), (cx + 2.2, cy + 1.6)];
        emit_shape(
            SvgGeom::Path(crate::svg_path::points_to_ops(&hands, false)),
            None,
            Some(color),
            1.0,
            out,
        );
        return;
    }
    let (x, y) = ((cx - 5.0).round(), (cy - 5.5).round());
    let page = SvgGeom::Rect {
        x: x + 0.6,
        y: y + 0.6,
        w: 8.8,
        h: 9.8,
        rx: 0.8,
        ry: 0.8,
    };
    emit_shape(page, None, Some(color), 1.2, out);
    round(
        Rect {
            x,
            y,
            width: 10.0,
            height: 3.0,
        },
        0.5,
        color,
        out,
    );
    round(
        Rect {
            x: x + 1.5,
            y: y - 1.0,
            width: 1.0,
            height: 2.0,
        },
        0.0,
        color,
        out,
    );
    round(
        Rect {
            x: x + 7.5,
            y: y - 1.0,
            width: 1.0,
            height: 2.0,
        },
        0.0,
        color,
        out,
    );
}

/// What a field of a date or a time shows (as in American English).
// shortcut: while it is edited too, though the caret is where the value has it;
// upgrade with fields of their own for its parts.
pub(crate) fn date_text(doc: &Document, id: NodeId) -> String {
    const MONTHS: [&str; 12] = [
        "January",
        "February",
        "March",
        "April",
        "May",
        "June",
        "July",
        "August",
        "September",
        "October",
        "November",
        "December",
    ];
    let value = doc.control_value(id).to_string();
    let kind = doc
        .get_attribute(id, "type")
        .unwrap_or_default()
        .to_ascii_lowercase();
    let day = |v: &str| {
        let (rest, d) = v.rsplit_once('-')?;
        let (y, m) = rest.rsplit_once('-')?;
        Some(format!("{m}/{d}/{y}"))
    };
    let time = |v: &str| {
        let (h, rest) = v.split_once(':')?;
        let h: u32 = h.parse().ok()?;
        Some(format!(
            "{:02}:{rest} {}",
            (h + 11) % 12 + 1,
            if h < 12 { "AM" } else { "PM" }
        ))
    };
    let (empty, shown) = match kind.as_str() {
        "time" => ("--:-- --", time(&value)),
        "month" => (
            "--------- ----",
            value.split_once('-').and_then(|(y, m)| {
                Some(format!(
                    "{} {y}",
                    MONTHS.get(m.parse::<usize>().ok()?.checked_sub(1)?)?
                ))
            }),
        ),
        "week" => (
            "Week --, ----",
            value
                .split_once("-W")
                .map(|(y, w)| format!("Week {w}, {y}")),
        ),
        "datetime-local" => (
            "mm/dd/yyyy, --:-- --",
            value
                .split_once('T')
                .and_then(|(d, t)| Some(format!("{}, {}", day(d)?, time(t)?))),
        ),
        _ => ("mm/dd/yyyy", day(&value)),
    };
    if value.is_empty() {
        empty.to_string()
    } else {
        shown.unwrap_or(value)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates_and_times_as_they_are_read() {
        let shown = |html: &str| {
            let doc = starfish_html::parse(html);
            let mut n = doc.root();
            while let Some(c) = doc.last_child(n) {
                n = c;
            }
            date_text(&doc, n)
        };
        assert_eq!(shown("<input type=date>"), "mm/dd/yyyy");
        assert_eq!(shown("<input type=date value=2024-03-05>"), "03/05/2024");
        assert_eq!(shown("<input type=time value=00:07>"), "12:07 AM");
        assert_eq!(shown("<input type=month value=2024-12>"), "December 2024");
        assert_eq!(shown("<input type=week value=2024-W09>"), "Week 09, 2024");
        assert_eq!(
            shown("<input type=datetime-local value=2024-03-05T13:05>"),
            "03/05/2024, 01:05 PM"
        );
    }

    #[test]
    fn a_mark_is_seen_on_any_accent() {
        assert_eq!(mark_on(ACCENT), gray(0xff, 255));
        assert_eq!(
            mark_on(Rgba {
                r: 255,
                g: 255,
                b: 0,
                a: 255
            }),
            gray(0x3b, 255)
        );
    }
}
