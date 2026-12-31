//! Gradient functions (CSS Images 3 §3, 4 §3).

use starfish_css::{parse_component_values, ColorMix, Component};

use crate::computed::{
    ConicGradient, GradientStop, GradientStopPos, LengthPct, LinearGradient, RadialGradient, RadialSize,
};
use crate::grid::Units;
use crate::properties::{comp_length_pct, parse_angle_rad, parse_position, split_layers};

const CENTER: (LengthPct, LengthPct) = (LengthPct::Percent(50.0), LengthPct::Percent(50.0));

fn is_word(c: &Component, word: &str) -> bool {
    matches!(c, Component::Keyword(k) if k.eq_ignore_ascii_case(word))
}

/// `<angle>` in degrees.
fn angle(c: &Component) -> Option<f32> {
    let text = match c {
        Component::Number(0.0) => return Some(0.0),
        Component::Dimension { value, unit } => format!("{value}{unit}"),
        _ => return None,
    };
    parse_angle_rad(&text).map(f32::to_degrees)
}

/// The arguments of a gradient: what is before the stops without its `in
/// <space>`, that, and the stops. `None`: not a gradient.
struct Args {
    prelude: Vec<Component>,
    mix: ColorMix,
    stops: Vec<GradientStop>,
}

fn args(raw: &str, position: impl Fn(&Component) -> Option<GradientStopPos>) -> Option<Args> {
    let comps = parse_component_values(raw);
    let groups = split_layers(&comps);
    let mut out = Args { prelude: Vec::new(), mix: ColorMix::SRGB, stops: Vec::new() };
    let is_color = |c: &Component| color(c).is_some();
    let mut hint = None;
    // E149-M3: a colour outside of sRGB is still there in the text.
    let texts = Some(split_commas(raw)).filter(|t| t.len() == groups.len()).unwrap_or_default();
    if texts.iter().any(|t| modern(t)) {
        out.mix = ColorMix::OKLAB;
    }
    for (i, g) in groups.iter().enumerate() {
        let mut positions = Vec::new();
        let mut paint = None;
        let first = i == 0 && !g.iter().any(is_color);
        if first {
            out.prelude = g.to_vec();
            continue;
        }
        for c in *g {
            match (color(c), position(c)) {
                (Some(c), _) if paint.is_none() => paint = Some(c),
                (None, Some(p)) => positions.push(p),
                _ => return None,
            }
        }
        match (paint, &positions[..]) {
            // A midpoint is between two stops.
            (None, [p]) if hint.is_none() && !out.stops.is_empty() => hint = Some(*p),
            (Some(color), [] | [_] | [_, _]) => {
                let pos = positions.first().copied();
                let wide = texts.get(i).filter(|t| t.contains('(')).and_then(|t| wide(t));
                out.stops.push(GradientStop { color, wide, pos, hint: hint.take() });
                let two = GradientStop { color, wide, pos: None, hint: None };
                let second = positions.get(1).map(|p| GradientStop { pos: Some(*p), ..two });
                out.stops.extend(second);
            }
            _ => return None,
        }
    }
    if let Some(i) = out.prelude.iter().position(|c| is_word(c, "in")) {
        // `in <space> [<method> hue]`
        let end = out.prelude[i..].iter().position(|c| is_word(c, "hue")).map_or(i + 2, |n| i + n + 1);
        let words = out.prelude.get(i..end)?.iter().map(|c| match c {
            Component::Keyword(k) => k.as_str(),
            _ => "",
        });
        out.mix = ColorMix::parse(&words.collect::<Vec<_>>().join(" "))?;
        out.prelude.drain(i..end);
    }
    // E149-M4: one stop is a colour everywhere (CSS Images 4 §3.4).
    if let [only] = out.stops[..] {
        out.stops.push(GradientStop { pos: None, ..only });
    }
    (!out.stops.is_empty() && hint.is_none()).then_some(out)
}

/// The arguments of `raw` between its own commas.
fn split_commas(raw: &str) -> Vec<&str> {
    let (mut depth, mut from, mut out) = (0, 0, Vec::new());
    for (i, b) in raw.bytes().enumerate() {
        match b {
            b'(' => depth += 1,
            b')' => depth -= 1,
            b',' if depth == 0 => {
                out.push(&raw[from..i]);
                from = i + 1;
            }
            _ => {}
        }
    }
    out.push(&raw[from..]);
    out
}

/// Whether a stop has a colour that is not a legacy one: such a gradient is mixed in
/// Oklab unless it says otherwise (CSS Images 4 §3.1).
pub(crate) fn modern(stop: &str) -> bool {
    let stop = stop.trim_start().to_ascii_lowercase();
    ["lab(", "lch(", "oklab(", "oklch(", "color(", "color-mix("].iter().any(|f| stop.starts_with(f))
}

fn wide(stop: &str) -> Option<starfish_css::WideColor> {
    let words = starfish_css::split_ws_top(stop.trim());
    words.into_iter().find_map(starfish_css::parse_wide_color).filter(|c| !c.in_srgb())
}

pub(crate) fn color(c: &Component) -> Option<starfish_css::Rgba> {
    match c {
        Component::Color(c) => Some(*c),
        Component::Keyword(k) => starfish_css::parse_color(k),
        _ => None,
    }
}

/// A position along a line: a length or a percentage of it.
fn on_line(c: &Component, u: Units) -> Option<GradientStopPos> {
    Some(match comp_length_pct(c, u.em, u.rem, u.vp)? {
        LengthPct::Px(v) => GradientStopPos::Px(v),
        LengthPct::Percent(p) => GradientStopPos::Frac(p / 100.0),
        LengthPct::Calc { px, percent } => GradientStopPos::Calc { px, frac: percent / 100.0 },
    })
}

/// What is before `at` and the position after it.
fn at_position(prelude: &[Component], u: Units) -> Option<(&[Component], (LengthPct, LengthPct))> {
    match prelude.iter().position(|c| is_word(c, "at")) {
        Some(i) => Some((&prelude[..i], parse_position(&prelude[i + 1..], u.em, u.rem, u.vp)?)),
        None => Some((prelude, CENTER)),
    }
}

/// `linear-gradient([<angle> | to <side-or-corner>]?, <stops>)`
pub(crate) fn linear(raw: &str, repeating: bool, u: Units) -> Option<LinearGradient> {
    let Args { prelude, mix, stops } = args(raw, |c| on_line(c, u))?;
    let mut corner = None;
    let angle_deg = match &prelude[..] {
        [] => 180.0,
        [c] => angle(c)?,
        [to, sides @ ..] if is_word(to, "to") => {
            let side = |a, b| match (sides.iter().any(|c| is_word(c, a)), sides.iter().any(|c| is_word(c, b))) {
                (true, false) => -1.0,
                (false, true) => 1.0,
                _ => 0.0,
            };
            let to = (side("left", "right"), side("top", "bottom"));
            let words = usize::from(to.0 != 0.0) + usize::from(to.1 != 0.0);
            if words == 0 || words != sides.len() {
                return None;
            }
            corner = (words == 2).then_some(to);
            f32::atan2(to.0, -to.1).to_degrees().rem_euclid(360.0)
        }
        _ => return None,
    };
    Some(LinearGradient { angle_deg, corner, stops, repeating, mix })
}

/// `radial-gradient([<shape> || <size>]? [at <position>]?, <stops>)`
pub(crate) fn radial(raw: &str, repeating: bool, u: Units) -> Option<RadialGradient> {
    let Args { prelude, mix, stops } = args(raw, |c| on_line(c, u))?;
    let (shape, position) = at_position(&prelude, u)?;
    let (mut circle, mut side) = (None, None);
    let mut radii = Vec::new();
    for c in shape {
        match c {
            Component::Keyword(k) => match k.to_ascii_lowercase().as_str() {
                "circle" => circle = Some(true),
                "ellipse" => circle = Some(false),
                // far, corner
                "closest-side" => side = Some((false, false)),
                "closest-corner" => side = Some((false, true)),
                "farthest-side" => side = Some((true, false)),
                "farthest-corner" => side = Some((true, true)),
                _ => return None,
            },
            _ => radii.push(comp_length_pct(c, u.em, u.rem, u.vp)?),
        }
    }
    let size = match (&radii[..], side) {
        ([], side) => {
            let (far, corner) = side.unwrap_or((true, true));
            RadialSize::To { circle: circle == Some(true), far, corner }
        }
        (&[r @ LengthPct::Px(_)], None) if circle != Some(false) => RadialSize::Radii(r, r),
        (&[x, y], None) if circle != Some(true) => RadialSize::Radii(x, y),
        _ => return None,
    };
    Some(RadialGradient { size, position, stops, repeating, mix })
}

/// `conic-gradient([from <angle>]? [at <position>]?, <stops>)`
pub(crate) fn conic(raw: &str, repeating: bool, u: Units) -> Option<ConicGradient> {
    let Args { prelude, mix, stops } = args(raw, |c| match c {
        Component::Dimension { value, unit } if unit == "%" => Some(GradientStopPos::Frac(value / 100.0)),
        _ => angle(c).map(|a| GradientStopPos::Frac(a / 360.0)),
    })?;
    let (from, position) = at_position(&prelude, u)?;
    let from_deg = match from {
        [] => 0.0,
        [f, a] if is_word(f, "from") => angle(a)?,
        _ => return None,
    };
    Some(ConicGradient { from_deg, position, stops, repeating, mix })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Viewport;

    #[test]
    fn preludes() {
        let u = Units { em: 10.0, rem: 16.0, vp: Viewport::default() };
        let corner = |s: &str| linear(&format!("{s}, red, blue"), false, u).map(|g| (g.angle_deg, g.corner));
        assert_eq!(corner("to left"), Some((270.0, None)));
        assert_eq!(corner("to top right"), Some((45.0, Some((1.0, -1.0)))));
        assert_eq!(corner("0.25turn"), Some((90.0, None)));
        for bad in ["to", "to left right", "to middle", "left", "10px"] {
            assert_eq!(corner(bad), None, "{bad}");
        }
        let size = |s: &str| radial(&format!("{s}, red, blue"), false, u).map(|g| g.size);
        let to = |circle, far, corner| Some(RadialSize::To { circle, far, corner });
        assert_eq!(size("at left"), to(false, true, true));
        assert_eq!(size("closest-side circle at 0 0"), to(true, false, false));
        assert_eq!(size("2em"), Some(RadialSize::Radii(LengthPct::Px(20.0), LengthPct::Px(20.0))));
        for bad in ["circle 1px 2px", "ellipse 1px", "10%", "1px closest-side", "at"] {
            assert_eq!(size(bad), None, "{bad}");
        }
        let g = conic("from 90deg at 0 0 in oklch longer hue, red, blue 90deg", false, u).unwrap();
        assert_eq!((g.from_deg, g.stops[1].pos), (90.0, Some(GradientStopPos::Frac(0.25))));
        assert_eq!(Some(g.mix), ColorMix::parse("in oklch longer hue"));
    }

    /// E149-M3: a colour outside of sRGB stays what it is, and a modern one is mixed in
    /// Oklab.
    #[test]
    fn modern_colours() {
        let u = Units { em: 10.0, rem: 16.0, vp: Viewport::default() };
        let of = |s: &str| {
            let g = linear(s, false, u).unwrap();
            (g.mix, g.stops.iter().map(|s| s.wide.is_some()).collect::<Vec<_>>())
        };
        assert_eq!(of("red, rgb(0 0 255)"), (ColorMix::SRGB, vec![false, false]));
        let wide = vec![false, true, true];
        assert_eq!(of("90deg, red, oklch(0.8 0.4 150) 5px 9px"), (ColorMix::OKLAB, wide));
        assert_eq!(of("in srgb, lab(50 0 0), red"), (ColorMix::SRGB, vec![false, false]));
    }

    #[test]
    fn stops() {
        let u = Units { em: 10.0, rem: 16.0, vp: Viewport::default() };
        let stops = |s: &str| linear(s, false, u).map(|g| g.stops.iter().map(|s| (s.pos, s.hint)).collect::<Vec<_>>());
        use GradientStopPos::{Calc, Frac, Px};
        let hinted = vec![(None, None), (Some(Px(5.0)), Some(Frac(0.25))), (Some(Px(10.0)), None)];
        assert_eq!(stops("red, 25%, blue 5px 1em"), Some(hinted));
        let calc = Calc { px: 1.0, frac: 0.5 };
        assert_eq!(stops("red calc(50% + 1px), rgb(1, 2, 3)"), Some(vec![(Some(calc), None), (None, None)]));
        assert_eq!(stops("red 5px"), Some(vec![(Some(Px(5.0)), None), (None, None)])); // E149-M4
        let two = ["red, 10%, 20%, blue", "red 1 2, blue", "red, blue x"];
        for bad in ["", "10%", "red, 10%", "10%, red, blue"].into_iter().chain(two) {
            assert_eq!(stops(bad), None, "{bad}");
        }
    }
}
