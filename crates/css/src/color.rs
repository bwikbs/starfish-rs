//! Small CSS color subset → [`Rgba`]: `#hex`, `rgb()/rgba()`, named colors.

use crate::model::Rgba;

/// E149-M3: a colour that may be outside of sRGB: its red, green and blue from 0 to
/// 255 there, beyond them elsewhere, and its alpha from 0 to 1.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct WideColor {
    pub rgb: [f32; 3],
    pub a: f32,
}

impl From<Rgba> for WideColor {
    fn from(c: Rgba) -> WideColor {
        WideColor { rgb: [c.r, c.g, c.b].map(f32::from), a: f32::from(c.a) / 255.0 }
    }
}

impl WideColor {
    /// The colour a screen shows: each channel clamped.
    pub fn rgba(self) -> Rgba {
        let [r, g, b] = self.rgb.map(|v| v.round().clamp(0.0, 255.0) as u8);
        Rgba { r, g, b, a: (self.a * 255.0).round().clamp(0.0, 255.0) as u8 }
    }

    pub fn in_srgb(self) -> bool {
        self.rgb.iter().all(|v| (-0.5..=255.5).contains(v))
    }

    fn from_linear(rgb: [f32; 3], a: f32) -> WideColor {
        WideColor { rgb: rgb.map(|v| encode(v) * 255.0), a }
    }

    fn linear(self) -> [f32; 3] {
        self.rgb.map(|v| srgb_to_linear(v / 255.0))
    }
}

/// E149-M3: `parse_color` that keeps what lies outside of sRGB.
pub fn parse_wide_color(token: &str) -> Option<WideColor> {
    let t = token.trim();
    if let Some(mix) = mix_text(t).or_else(|| relative_srgb(t)) {
        return Some(mix);
    }
    match strict_parse(t).and_then(|c| c.to_wide()) {
        Some(c) if !c.in_srgb() => Some(c),
        _ => parse_color(t).map(WideColor::from),
    }
}

/// The text of a whole `color-mix(…)`.
fn mix_text(t: &str) -> Option<WideColor> {
    const NAME: &str = "color-mix(";
    t.get(..NAME.len()).filter(|s| s.eq_ignore_ascii_case(NAME))?;
    mix_wide(t[NAME.len()..].strip_suffix(')')?)
}

/// Parse a `#hex` color body (the text after `#`). Supports 3/4/6/8 digit
/// forms. `None` if it isn't valid hex of a supported length.
pub(crate) fn parse_hex(body: &str) -> Option<Rgba> {
    let b = body.as_bytes();
    if !b.iter().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    let hx = |c: u8| (c as char).to_digit(16).unwrap() as u8;
    match b.len() {
        3 => Some(Rgba {
            r: hx(b[0]) * 17,
            g: hx(b[1]) * 17,
            b: hx(b[2]) * 17,
            a: 255,
        }),
        4 => Some(Rgba {
            r: hx(b[0]) * 17,
            g: hx(b[1]) * 17,
            b: hx(b[2]) * 17,
            a: hx(b[3]) * 17,
        }),
        6 => Some(Rgba {
            r: hx(b[0]) * 16 + hx(b[1]),
            g: hx(b[2]) * 16 + hx(b[3]),
            b: hx(b[4]) * 16 + hx(b[5]),
            a: 255,
        }),
        8 => Some(Rgba {
            r: hx(b[0]) * 16 + hx(b[1]),
            g: hx(b[2]) * 16 + hx(b[3]),
            b: hx(b[4]) * 16 + hx(b[5]),
            a: hx(b[6]) * 16 + hx(b[7]),
        }),
        _ => None,
    }
}

/// Parse a single CSS color token from verbatim text: `#hex`, `rgb()/rgba()`,
/// or a named color (case-insensitive). `None` if it isn't a color. Used by
/// `starfish_style` to parse colors inside `linear-gradient(...)` raw args,
/// whose contents the tokenizer keeps verbatim. Reuses the helpers below.
pub fn parse_color(token: &str) -> Option<Rgba> {
    // E107-M6: the CSS Color 4 forms the lenient parsers miss.
    parse_color_lenient(token)
        .or_else(|| parse_color_strict(token))
        .or_else(|| relative(token.trim()))
        .or_else(|| mix_text(token.trim()).or_else(|| relative_srgb(token.trim())).map(WideColor::rgba))
}

/// E215-M8: `rgb(from red r g b)` and the like.
fn relative(t: &str) -> Option<Rgba> {
    let (func, args) = t.strip_suffix(')')?.split_once('(')?;
    parse_relative_color(&func.to_ascii_lowercase(), args)
}

fn parse_color_lenient(token: &str) -> Option<Rgba> {
    let t = token.trim();
    if let Some(body) = t.strip_prefix('#') {
        return parse_hex(body);
    }
    let lower = t.to_ascii_lowercase();
    if lower == "transparent" {
        return Some(Rgba {
            r: 0,
            g: 0,
            b: 0,
            a: 0,
        });
    }
    if let Some(args) = lower
        .strip_prefix("rgb(")
        .or_else(|| lower.strip_prefix("rgba("))
    {
        let args = args.strip_suffix(')')?;
        return parse_rgb(args);
    }
    if let Some(args) = lower
        .strip_prefix("hsl(")
        .or_else(|| lower.strip_prefix("hsla("))
    {
        let args = args.strip_suffix(')')?;
        return parse_hsl(args);
    }
    // Modern perceptual color functions (E26-M1). Use the ORIGINAL-case token
    // body so component text is intact (lowercasing is harmless here, but keep
    // the un-lowered slice for symmetry with the parser's function dispatch).
    for (prefix, space) in [
        ("oklch(", ModernSpace::Oklch),
        ("oklab(", ModernSpace::Oklab),
        ("lab(", ModernSpace::Lab),
        ("lch(", ModernSpace::Lch),
    ] {
        if let Some(args) = lower.strip_prefix(prefix) {
            let args = args.strip_suffix(')')?;
            return parse_modern_color(space, args);
        }
    }
    // E44-M3: `color(<space> c1 c2 c3 [/ a])` and `hwb(...)`.
    if let Some(args) = lower.strip_prefix("color(") {
        let args = args.strip_suffix(')')?;
        return parse_color_function(args);
    }
    if let Some(args) = lower.strip_prefix("hwb(") {
        let args = args.strip_suffix(')')?;
        return parse_hwb(args);
    }
    named(&lower).or_else(|| system_color(&lower))
}

/// CSS system colors (E44-M2), resolved to sensible light-theme sRGB values.
/// Case-insensitive (the caller already lowercased). `None` for non-system
/// keywords. No dark theme / `forced-colors` (ROADMAP non-goals).
pub(crate) fn system_color(name: &str) -> Option<Rgba> {
    let (r, g, b) = match today(name) {
        "canvas" | "field" | "highlighttext" => (255, 255, 255),
        "buttonface" => (239, 239, 239),
        "canvastext" | "fieldtext" | "buttontext" | "marktext" => (0, 0, 0),
        "graytext" => (128, 128, 128),
        "buttonborder" => (118, 118, 118),
        "linktext" => (0, 0, 238),
        "visitedtext" => (85, 26, 139),
        "activetext" => (255, 0, 0),
        "highlight" => (0, 120, 215),
        "mark" => (255, 255, 0),
        _ => return None,
    };
    Some(Rgba { r, g, b, a: 255 })
}

/// E235-M2: what a deprecated system colour is the same as (CSS Color 4, appendix A).
fn today(name: &str) -> &str {
    match name {
        "activeborder" | "inactiveborder" | "threeddarkshadow" | "threedhighlight"
        | "threedlightshadow" | "threedshadow" | "windowframe" => "buttonborder",
        "activecaption" | "appworkspace" | "background" | "inactivecaption" | "infobackground"
        | "menu" | "scrollbar" | "window" => "canvas",
        "buttonhighlight" | "buttonshadow" | "threedface" => "buttonface",
        "captiontext" | "infotext" | "menutext" | "windowtext" => "canvastext",
        "inactivecaptiontext" => "graytext",
        _ => name,
    }
}

/// E149-M5: a system colour (lowercase) in a dark colour scheme, as in Chrome.
pub fn dark_system_color(name: &str) -> Option<Rgba> {
    let (r, g, b) = match today(name) {
        "canvas" => (18, 18, 18),
        "canvastext" | "fieldtext" | "buttontext" => (255, 255, 255),
        "field" => (59, 59, 59),
        "buttonface" => (107, 107, 107),
        "linktext" => (158, 158, 255),
        "visitedtext" => (208, 173, 240),
        "activetext" => (255, 158, 158),
        _ => return system_color(name),
    };
    Some(Rgba { r, g, b, a: 255 })
}

/// The full CSS Color 4 `<named-color>` set (148 keywords incl. `rebeccapurple`;
/// `gray`/`grey` aliases both present). Looked up case-insensitively via a sorted
/// table + binary search; `None` for anything else (kept as keyword).
/// `transparent` is handled by the callers, not here. (E44-M1)
pub(crate) fn named(name: &str) -> Option<Rgba> {
    NAMED_COLORS
        .binary_search_by(|(n, _)| n.cmp(&name))
        .ok()
        .map(|i| {
            let (r, g, b) = NAMED_COLORS[i].1;
            Rgba { r, g, b, a: 255 }
        })
}

/// Sorted `(name, (r, g, b))` table of the CSS named colors (E44-M1). Must stay
/// lexicographically sorted by name for `named()`'s binary search.
#[rustfmt::skip]
static NAMED_COLORS: &[(&str, (u8, u8, u8))] = &[
    ("aliceblue", (240, 248, 255)),
    ("antiquewhite", (250, 235, 215)),
    ("aqua", (0, 255, 255)),
    ("aquamarine", (127, 255, 212)),
    ("azure", (240, 255, 255)),
    ("beige", (245, 245, 220)),
    ("bisque", (255, 228, 196)),
    ("black", (0, 0, 0)),
    ("blanchedalmond", (255, 235, 205)),
    ("blue", (0, 0, 255)),
    ("blueviolet", (138, 43, 226)),
    ("brown", (165, 42, 42)),
    ("burlywood", (222, 184, 135)),
    ("cadetblue", (95, 158, 160)),
    ("chartreuse", (127, 255, 0)),
    ("chocolate", (210, 105, 30)),
    ("coral", (255, 127, 80)),
    ("cornflowerblue", (100, 149, 237)),
    ("cornsilk", (255, 248, 220)),
    ("crimson", (220, 20, 60)),
    ("cyan", (0, 255, 255)),
    ("darkblue", (0, 0, 139)),
    ("darkcyan", (0, 139, 139)),
    ("darkgoldenrod", (184, 134, 11)),
    ("darkgray", (169, 169, 169)),
    ("darkgreen", (0, 100, 0)),
    ("darkgrey", (169, 169, 169)),
    ("darkkhaki", (189, 183, 107)),
    ("darkmagenta", (139, 0, 139)),
    ("darkolivegreen", (85, 107, 47)),
    ("darkorange", (255, 140, 0)),
    ("darkorchid", (153, 50, 204)),
    ("darkred", (139, 0, 0)),
    ("darksalmon", (233, 150, 122)),
    ("darkseagreen", (143, 188, 143)),
    ("darkslateblue", (72, 61, 139)),
    ("darkslategray", (47, 79, 79)),
    ("darkslategrey", (47, 79, 79)),
    ("darkturquoise", (0, 206, 209)),
    ("darkviolet", (148, 0, 211)),
    ("deeppink", (255, 20, 147)),
    ("deepskyblue", (0, 191, 255)),
    ("dimgray", (105, 105, 105)),
    ("dimgrey", (105, 105, 105)),
    ("dodgerblue", (30, 144, 255)),
    ("firebrick", (178, 34, 34)),
    ("floralwhite", (255, 250, 240)),
    ("forestgreen", (34, 139, 34)),
    ("fuchsia", (255, 0, 255)),
    ("gainsboro", (220, 220, 220)),
    ("ghostwhite", (248, 248, 255)),
    ("gold", (255, 215, 0)),
    ("goldenrod", (218, 165, 32)),
    ("gray", (128, 128, 128)),
    ("green", (0, 128, 0)),
    ("greenyellow", (173, 255, 47)),
    ("grey", (128, 128, 128)),
    ("honeydew", (240, 255, 240)),
    ("hotpink", (255, 105, 180)),
    ("indianred", (205, 92, 92)),
    ("indigo", (75, 0, 130)),
    ("ivory", (255, 255, 240)),
    ("khaki", (240, 230, 140)),
    ("lavender", (230, 230, 250)),
    ("lavenderblush", (255, 240, 245)),
    ("lawngreen", (124, 252, 0)),
    ("lemonchiffon", (255, 250, 205)),
    ("lightblue", (173, 216, 230)),
    ("lightcoral", (240, 128, 128)),
    ("lightcyan", (224, 255, 255)),
    ("lightgoldenrodyellow", (250, 250, 210)),
    ("lightgray", (211, 211, 211)),
    ("lightgreen", (144, 238, 144)),
    ("lightgrey", (211, 211, 211)),
    ("lightpink", (255, 182, 193)),
    ("lightsalmon", (255, 160, 122)),
    ("lightseagreen", (32, 178, 170)),
    ("lightskyblue", (135, 206, 250)),
    ("lightslategray", (119, 136, 153)),
    ("lightslategrey", (119, 136, 153)),
    ("lightsteelblue", (176, 196, 222)),
    ("lightyellow", (255, 255, 224)),
    ("lime", (0, 255, 0)),
    ("limegreen", (50, 205, 50)),
    ("linen", (250, 240, 230)),
    ("magenta", (255, 0, 255)),
    ("maroon", (128, 0, 0)),
    ("mediumaquamarine", (102, 205, 170)),
    ("mediumblue", (0, 0, 205)),
    ("mediumorchid", (186, 85, 211)),
    ("mediumpurple", (147, 112, 219)),
    ("mediumseagreen", (60, 179, 113)),
    ("mediumslateblue", (123, 104, 238)),
    ("mediumspringgreen", (0, 250, 154)),
    ("mediumturquoise", (72, 209, 204)),
    ("mediumvioletred", (199, 21, 133)),
    ("midnightblue", (25, 25, 112)),
    ("mintcream", (245, 255, 250)),
    ("mistyrose", (255, 228, 225)),
    ("moccasin", (255, 228, 181)),
    ("navajowhite", (255, 222, 173)),
    ("navy", (0, 0, 128)),
    ("oldlace", (253, 245, 230)),
    ("olive", (128, 128, 0)),
    ("olivedrab", (107, 142, 35)),
    ("orange", (255, 165, 0)),
    ("orangered", (255, 69, 0)),
    ("orchid", (218, 112, 214)),
    ("palegoldenrod", (238, 232, 170)),
    ("palegreen", (152, 251, 152)),
    ("paleturquoise", (175, 238, 238)),
    ("palevioletred", (219, 112, 147)),
    ("papayawhip", (255, 239, 213)),
    ("peachpuff", (255, 218, 185)),
    ("peru", (205, 133, 63)),
    ("pink", (255, 192, 203)),
    ("plum", (221, 160, 221)),
    ("powderblue", (176, 224, 230)),
    ("purple", (128, 0, 128)),
    ("rebeccapurple", (102, 51, 153)),
    ("red", (255, 0, 0)),
    ("rosybrown", (188, 143, 143)),
    ("royalblue", (65, 105, 225)),
    ("saddlebrown", (139, 69, 19)),
    ("salmon", (250, 128, 114)),
    ("sandybrown", (244, 164, 96)),
    ("seagreen", (46, 139, 87)),
    ("seashell", (255, 245, 238)),
    ("sienna", (160, 82, 45)),
    ("silver", (192, 192, 192)),
    ("skyblue", (135, 206, 235)),
    ("slateblue", (106, 90, 205)),
    ("slategray", (112, 128, 144)),
    ("slategrey", (112, 128, 144)),
    ("snow", (255, 250, 250)),
    ("springgreen", (0, 255, 127)),
    ("steelblue", (70, 130, 180)),
    ("tan", (210, 180, 140)),
    ("teal", (0, 128, 128)),
    ("thistle", (216, 191, 216)),
    ("tomato", (255, 99, 71)),
    ("turquoise", (64, 224, 208)),
    ("violet", (238, 130, 238)),
    ("wheat", (245, 222, 179)),
    ("white", (255, 255, 255)),
    ("whitesmoke", (245, 245, 245)),
    ("yellow", (255, 255, 0)),
    ("yellowgreen", (154, 205, 50)),
];

/// Parse `rgb()/rgba()` raw argument text into [`Rgba`]. Integer or percent
/// channels; alpha is a 0..1 float. `None` on anything unexpected.
pub(crate) fn parse_rgb(raw_args: &str) -> Option<Rgba> {
    // E107-M6: the strict grammar covers modern `rgb(r g b [/ a])` and the rest.
    parse_rgb_lenient(raw_args).or_else(|| parse_color_strict(&format!("rgb({raw_args})")))
}

fn parse_rgb_lenient(raw_args: &str) -> Option<Rgba> {
    let parts: Vec<&str> = raw_args.split(',').map(str::trim).collect();
    if parts.len() != 3 && parts.len() != 4 {
        return None;
    }
    // E121-M3: all numbers or all percentages (CSS 2.1 §4.3.6).
    if parts[..3]
        .iter()
        .any(|p| p.ends_with('%') != parts[0].ends_with('%'))
    {
        return None;
    }
    let chan = |s: &str| -> Option<u8> {
        if let Some(pct) = s.strip_suffix('%') {
            let v = number(pct.trim())?;
            Some((v / 100.0 * 255.0).round().clamp(0.0, 255.0) as u8)
        } else {
            let v = number(s)?;
            Some(v.round().clamp(0.0, 255.0) as u8)
        }
    };
    let r = chan(parts[0])?;
    let g = chan(parts[1])?;
    let b = chan(parts[2])?;
    let a = if parts.len() == 4 {
        let v = number(parts[3])?;
        (v * 255.0).round().clamp(0.0, 255.0) as u8
    } else {
        255
    };
    Some(Rgba { r, g, b, a })
}

/// Parse `hsl()/hsla()` raw argument text into [`Rgba`] (comma form
/// `h, s%, l% [, a]`). `h` is a number in degrees, `s`/`l` are percentages, and
/// the optional `a` is a 0..1 float (same rounding as `parse_rgb`'s alpha).
/// `None` on anything unexpected (wrong arg count, non-`%` s/l, …).
pub(crate) fn parse_hsl(raw_args: &str) -> Option<Rgba> {
    // E107-M6: the strict grammar covers modern `hsl(h s l [/ a])` and the rest.
    parse_hsl_lenient(raw_args).or_else(|| parse_color_strict(&format!("hsl({raw_args})")))
}

fn parse_hsl_lenient(raw_args: &str) -> Option<Rgba> {
    let parts: Vec<&str> = raw_args.split(',').map(str::trim).collect();
    if parts.len() != 3 && parts.len() != 4 {
        return None;
    }
    let h: f32 = number(parts[0])?.rem_euclid(360.0);
    let pct = |s: &str| -> Option<f32> {
        let v = number(s.strip_suffix('%')?.trim())?;
        Some((v / 100.0).clamp(0.0, 1.0))
    };
    let s = pct(parts[1])?;
    let l = pct(parts[2])?;
    let (r, g, b) = hsl_to_rgb(h, s, l);
    let a = if parts.len() == 4 {
        let v = number(parts[3])?;
        (v * 255.0).round().clamp(0.0, 255.0) as u8
    } else {
        255
    };
    Some(Rgba { r, g, b, a })
}

/// `light-dark(a, b)` → both (E26-M3).
pub(crate) fn parse_light_dark(raw_args: &str) -> Option<(Rgba, Rgba)> {
    let segs = split_top_level_commas(raw_args);
    match &segs[..] {
        [light, dark] => Some((parse_color(light)?, parse_color(dark)?)),
        _ => None,
    }
}

/// E235-M2: `color(from <color> srgb <r> <g> <b> [/ <alpha>])`.
// shortcut: of the spaces only sRGB; convert the origin when a page names another.
fn relative_srgb(t: &str) -> Option<WideColor> {
    let (func, args) = t.strip_suffix(')')?.split_once('(')?;
    let rest = args.trim().strip_prefix("from ").filter(|_| func.eq_ignore_ascii_case("color"))?;
    let origin = *split_ws_top(rest).first()?;
    let exact = strict_parse(origin).and_then(|c| c.to_wide());
    let c = exact.or_else(|| parse_wide_color(origin))?;
    let [r, g, b] = c.rgb.map(|v| v / 255.0);
    let chans = [("r", r), ("g", g), ("b", b), ("alpha", c.a)];
    let main = rest.trim_start()[origin.len()..].trim_start().strip_prefix("srgb ")?;
    let (main, alpha) = main.split_once('/').map_or((main, None), |(m, a)| (m, Some(a)));
    let [r, g, b] = split_ws_top(main)[..] else { return None };
    let channel = |t: &str| eval_channel(t.trim(), &chans, 1.0);
    let rgb = [channel(r)? * 255.0, channel(g)? * 255.0, channel(b)? * 255.0];
    let a = alpha.map_or(Some(c.a), channel)?;
    Some(WideColor { rgb, a: a.clamp(0.0, 1.0) })
}

/// Parse a relative color function body, `from <color> <c1> <c2> <c3> [/ <a>]`,
/// for `func` ∈ rgb/hsl/oklch/oklab/lab/lch (E26-M3). The origin color is
/// decomposed into `func`'s channels, exposed by name; each output channel is a
/// channel keyword, a number, a percentage, or a `calc()` over those. `None` if
/// it isn't a `from` form or a component fails to parse.
pub(crate) fn parse_relative_color(func: &str, raw_args: &str) -> Option<Rgba> {
    let body = raw_args.trim();
    let rest = body
        .strip_prefix("from ")
        .or_else(|| body.strip_prefix("FROM "))?
        .trim_start();
    // (The origin can have spaces in its brackets.)
    let origin_tok = *split_ws_top(rest).first()?;
    let rest = &rest[origin_tok.len()..];
    let origin = parse_color(origin_tok)?;

    // Decompose the origin into func-space channels (name → value) + alpha 0..1,
    // plus each output channel's percentage full-scale.
    let alpha01 = origin.a as f32 / 255.0;
    let (chans, scales): (Vec<(&str, f32)>, [f32; 3]) = match func {
        "rgb" => {
            let v = vec![
                ("r", origin.r as f32),
                ("g", origin.g as f32),
                ("b", origin.b as f32),
                ("alpha", alpha01),
            ];
            (v, [255.0, 255.0, 255.0])
        }
        "hsl" => {
            let [h, s, l] = rgba_to_hsl(origin);
            (
                vec![
                    ("h", h),
                    ("s", s * 100.0),
                    ("l", l * 100.0),
                    ("alpha", alpha01),
                ],
                [360.0, 100.0, 100.0],
            )
        }
        "oklab" => {
            let [l, a, b] = rgba_to_oklab(origin);
            (
                vec![("l", l), ("a", a), ("b", b), ("alpha", alpha01)],
                [1.0, 0.4, 0.4],
            )
        }
        "oklch" => {
            let [l, c, h] = to_polar(rgba_to_oklab(origin));
            (
                vec![("l", l), ("c", c), ("h", h), ("alpha", alpha01)],
                [1.0, 0.4, 360.0],
            )
        }
        "lab" => {
            let [l, a, b] = rgba_to_lab(origin);
            (
                vec![("l", l), ("a", a), ("b", b), ("alpha", alpha01)],
                [100.0, 125.0, 125.0],
            )
        }
        "lch" => {
            let [l, c, h] = to_polar(rgba_to_lab(origin));
            (
                vec![("l", l), ("c", c), ("h", h), ("alpha", alpha01)],
                [100.0, 150.0, 360.0],
            )
        }
        _ => return None,
    };

    let (main, alpha_s) = match rest.split_once('/') {
        Some((m, a)) => (m, Some(a)),
        None => (rest, None),
    };
    let toks = split_ws_top(main);
    if toks.len() != 3 {
        return None;
    }
    let c0 = eval_channel(toks[0], &chans, scales[0])?;
    let c1 = eval_channel(toks[1], &chans, scales[1])?;
    let c2 = eval_channel(toks[2], &chans, scales[2])?;
    let alpha = match alpha_s {
        Some(a) => (eval_channel(a.trim(), &chans, 1.0)? * 255.0)
            .round()
            .clamp(0.0, 255.0) as u8,
        None => origin.a,
    };

    let ch = |v: f32| v.round().clamp(0.0, 255.0) as u8;
    match func {
        "rgb" => Some(Rgba {
            r: ch(c0),
            g: ch(c1),
            b: ch(c2),
            a: alpha,
        }),
        "hsl" => {
            let (r, g, b) = hsl_to_rgb(
                c0.rem_euclid(360.0),
                (c1 / 100.0).clamp(0.0, 1.0),
                (c2 / 100.0).clamp(0.0, 1.0),
            );
            Some(Rgba { r, g, b, a: alpha })
        }
        "oklab" => oklab_to_rgba(c0, c1, c2, alpha),
        "oklch" => {
            let [l, a, b] = from_polar([c0, c1, c2]);
            oklab_to_rgba(l, a, b, alpha)
        }
        "lab" => lab_to_rgba(c0, c1, c2, alpha),
        "lch" => {
            let [l, a, b] = from_polar([c0, c1, c2]);
            lab_to_rgba(l, a, b, alpha)
        }
        _ => None,
    }
}

/// Split on top-level whitespace, keeping parenthesized groups (`calc(l * 0.5)`)
/// as one token.
pub fn split_ws_top(s: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut depth = 0i32;
    let mut last = 0usize;
    for (idx, ch) in s.char_indices() {
        match ch {
            '(' => depth += 1,
            ')' => depth -= 1,
            c if c.is_whitespace() && depth == 0 => {
                if idx > last {
                    out.push(&s[last..idx]);
                }
                last = idx + ch.len_utf8();
            }
            _ => {}
        }
    }
    if last < s.len() {
        out.push(&s[last..]);
    }
    out.into_iter().filter(|t| !t.is_empty()).collect()
}

/// Evaluate one relative-color channel expression: a channel keyword, number,
/// percentage (scaled by `full`), or a two-operand `calc()` over those.
fn eval_channel(expr: &str, chans: &[(&str, f32)], full: f32) -> Option<f32> {
    let e = expr.trim();
    let inner = e
        .strip_prefix("calc(")
        .and_then(|x| x.strip_suffix(')'))
        .map(str::trim)
        .unwrap_or(e);
    let lookup = |t: &str| -> Option<f32> {
        let t = t.trim();
        if let Some((_, v)) = chans.iter().find(|(n, _)| n.eq_ignore_ascii_case(t)) {
            Some(*v)
        } else if let Some(p) = t.strip_suffix('%') {
            Some(number(p.trim())? / 100.0 * full)
        } else {
            number(t)
        }
    };
    let parts: Vec<&str> = inner.split_whitespace().collect();
    match parts.as_slice() {
        [a] => lookup(a),
        [a, op, b] => {
            let (x, y) = (lookup(a)?, lookup(b)?);
            Some(match *op {
                "*" => x * y,
                "/" => x / y,
                "+" => x + y,
                "-" => x - y,
                _ => return None,
            })
        }
        _ => None,
    }
}

/// Which perceptual color function a set of args belongs to (E26-M1).
#[derive(Clone, Copy)]
pub(crate) enum ModernSpace {
    Oklch,
    Oklab,
    Lab,
    Lch,
}

/// Map a lowercased function name to its [`ModernSpace`], if any (E26-M1).
pub(crate) fn modern_space(name: &str) -> Option<ModernSpace> {
    match name {
        "oklch" => Some(ModernSpace::Oklch),
        "oklab" => Some(ModernSpace::Oklab),
        "lab" => Some(ModernSpace::Lab),
        "lch" => Some(ModernSpace::Lch),
        _ => None,
    }
}

/// Parse a modern color function's raw args (`L C H [/ A]` etc.) to sRGB
/// [`Rgba`] (E26-M1). Components are space-separated with an optional `/ alpha`.
/// `None` on the wrong component count or an unparseable token.
pub(crate) fn parse_modern_color(space: ModernSpace, raw_args: &str) -> Option<Rgba> {
    // E107-M6: fall back to the strict grammar (`none`, `turn`, `calc()`, …).
    parse_modern_color_lenient(space, raw_args).or_else(|| {
        let name = match space {
            ModernSpace::Oklch => "oklch",
            ModernSpace::Oklab => "oklab",
            ModernSpace::Lab => "lab",
            ModernSpace::Lch => "lch",
        };
        parse_color_strict(&format!("{name}({raw_args})"))
    })
}

fn parse_modern_color_lenient(space: ModernSpace, raw_args: &str) -> Option<Rgba> {
    let (main, alpha_s) = match raw_args.split_once('/') {
        Some((m, a)) => (m, Some(a)),
        None => (raw_args, None),
    };
    let parts: Vec<&str> = main.split_whitespace().collect();
    if parts.len() != 3 {
        return None;
    }
    let alpha = match alpha_s {
        Some(a) => parse_alpha(a.trim())?,
        None => 255,
    };
    // Per-space component scales: (L-full, C/a-full, b-full-for-rect).
    let (c1, c2, c3) = match space {
        // OKLab/OKLCh L is 0..1; chroma/ab full-scale 0.4.
        ModernSpace::Oklch => {
            let l = num_or_pct(parts[0], 1.0)?;
            let c = num_or_pct(parts[1], 0.4)?;
            let h = parse_angle(parts[2])?;
            return oklab_to_rgba(l, c * h.to_radians().cos(), c * h.to_radians().sin(), alpha);
        }
        ModernSpace::Oklab => (
            num_or_pct(parts[0], 1.0)?,
            num_or_pct(parts[1], 0.4)?,
            num_or_pct(parts[2], 0.4)?,
        ),
        // CIE Lab L is 0..100; a/b full-scale 125; LCh chroma full-scale 150.
        ModernSpace::Lab => (
            num_or_pct(parts[0], 100.0)?,
            num_or_pct(parts[1], 125.0)?,
            num_or_pct(parts[2], 125.0)?,
        ),
        ModernSpace::Lch => {
            let l = num_or_pct(parts[0], 100.0)?;
            let c = num_or_pct(parts[1], 150.0)?;
            let h = parse_angle(parts[2])?;
            return lab_to_rgba(l, c * h.to_radians().cos(), c * h.to_radians().sin(), alpha);
        }
    };
    match space {
        ModernSpace::Oklab => oklab_to_rgba(c1, c2, c3, alpha),
        ModernSpace::Lab => lab_to_rgba(c1, c2, c3, alpha),
        _ => unreachable!(),
    }
}

/// E44-M3: Parse a `color(<space> c1 c2 c3 [/ a])` body to sRGB [`Rgba`]. The
/// three channels are 0..1 numbers or percentages; out-of-gamut values are
/// clamped to [0,1] before scaling to 8-bit. Supported spaces: `srgb`,
/// `srgb-linear`, `display-p3`, `rec2020`, `a98-rgb`, `prophoto-rgb`. The wide
/// gamuts are MVP best-effort: their linear channels are converted to
/// linear-sRGB via the proper per-space → XYZ(D65) → linear-sRGB matrices, then
/// clamped and gamma-encoded (so `display-p3 0 1 0` clamps to an sRGB-green).
/// `None` on a bad space, channel count, or unparseable token.
fn parse_color_function(raw_args: &str) -> Option<Rgba> {
    let (main, alpha_s) = match raw_args.split_once('/') {
        Some((m, a)) => (m, Some(a)),
        None => (raw_args, None),
    };
    let mut it = main.split_whitespace();
    let space = it.next()?;
    let parts: Vec<&str> = it.collect();
    if parts.len() != 3 {
        return None;
    }
    // Channels are 0..1 (100% → 1.0).
    let c1 = num_or_pct(parts[0], 1.0)?;
    let c2 = num_or_pct(parts[1], 1.0)?;
    let c3 = num_or_pct(parts[2], 1.0)?;
    let alpha = match alpha_s {
        Some(a) => parse_alpha(a.trim())?,
        None => 255,
    };

    // Resolve to *linear* sRGB, then gamma-encode (encode_srgb clamps to [0,1]).
    let lin = match space {
        // sRGB: the given channels are already gamma-encoded 0..1.
        "srgb" => {
            let s = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
            return Some(Rgba {
                r: s(c1),
                g: s(c2),
                b: s(c3),
                a: alpha,
            });
        }
        // Already linear-light sRGB: gamma-encode directly.
        "srgb-linear" => [c1, c2, c3],
        // Wide gamuts: gamma channels → linear (per-space) → linear sRGB.
        "display-p3" => p3_to_linear_srgb([c1, c2, c3].map(srgb_to_linear)),
        // E128-M1: linear-light display-p3 (CSS Color 4 §10.5).
        "display-p3-linear" => p3_to_linear_srgb([c1, c2, c3]),
        "rec2020" => rec2020_to_linear_srgb([c1, c2, c3]),
        "a98-rgb" => a98_to_linear_srgb([c1, c2, c3]),
        "prophoto-rgb" => prophoto_to_linear_srgb([c1, c2, c3]),
        _ => return None,
    };
    Some(Rgba {
        r: encode_srgb(lin[0]),
        g: encode_srgb(lin[1]),
        b: encode_srgb(lin[2]),
        a: alpha,
    })
}

/// E44-M3: linear display-p3 channels → linear sRGB (P3-linear → XYZ(D65) →
/// linear-sRGB, CSS Color 4 matrices). E128-M1: the caller linearizes (P3
/// uses the sRGB transfer curve).
fn p3_to_linear_srgb(l: [f32; 3]) -> [f32; 3] {
    // P3-linear → linear sRGB (composed via XYZ D65).
    [
        1.224_940_2 * l[0] - 0.224_940_18 * l[1] + 0.0 * l[2],
        -0.042_056_955 * l[0] + 1.042_056_9 * l[1] + 0.0 * l[2],
        -0.019_637_555 * l[0] - 0.078_636_04 * l[1] + 1.098_273_6 * l[2],
    ]
}

/// E44-M3: rec2020 (gamma) channels → linear sRGB: the rec2020-linear →
/// linear-sRGB matrix (CSS Color 4). E128-M1: after rec2020's own transfer
/// curve (it was the sRGB one).
fn rec2020_to_linear_srgb(c: [f32; 3]) -> [f32; 3] {
    const A: f32 = 1.099_296_8;
    const B: f32 = 0.018_053_97;
    let lin = |v: f32| match v.abs() {
        a if a < B * 4.5 => v / 4.5,
        a => v.signum() * ((a + A - 1.0) / A).powf(1.0 / 0.45),
    };
    let l = c.map(lin);
    [
        1.660_491 * l[0] - 0.587_641_3 * l[1] - 0.072_849_85 * l[2],
        -0.124_550_3 * l[0] + 1.132_899_8 * l[1] - 0.008_349_29 * l[2],
        -0.018_150_77 * l[0] - 0.100_578_91 * l[1] + 1.118_729_6 * l[2],
    ]
}

/// E44-M3: a98-rgb (gamma) channels → linear sRGB (a98-linear → linear-sRGB).
/// E128-M1: after a98's own curve, a 563/256 power (it was the sRGB one).
fn a98_to_linear_srgb(c: [f32; 3]) -> [f32; 3] {
    let l = c.map(|v| v.signum() * v.abs().powf(563.0 / 256.0));
    [
        1.398_242_7 * l[0] - 0.398_242_66 * l[1] + 0.0 * l[2],
        0.0 * l[0] + 1.0 * l[1] + 0.0 * l[2],
        0.0 * l[0] - 0.042_956_15 * l[1] + 1.042_956_2 * l[2],
    ]
}

/// E44-M3: prophoto-rgb (gamma) channels → linear sRGB (prophoto-linear →
/// linear-sRGB, CSS Color 4, D50→D65 Bradford composed). E128-M1: after
/// ProPhoto's own curve, a 1.8 power with a linear toe (it was the sRGB one).
fn prophoto_to_linear_srgb(c: [f32; 3]) -> [f32; 3] {
    let l = c.map(|v| match v.abs() {
        a if a <= 16.0 / 512.0 => v / 16.0,
        a => v.signum() * a.powf(1.8),
    });
    [
        2.034_367_7 * l[0] - 0.727_650_8 * l[1] - 0.306_716_94 * l[2],
        -0.228_206_25 * l[0] + 1.231_752_3 * l[1] - 0.003_546_03 * l[2],
        -0.008_561_88 * l[0] - 0.153_320_28 * l[1] + 1.161_882 * l[2],
    ]
}

/// Decode a gamma-encoded sRGB channel (0..1) to linear light. Inverse of
/// [`encode_srgb`]'s curve (float form of [`decode_srgb`]).
fn srgb_to_linear(c: f32) -> f32 {
    if c.abs() <= 0.04045 {
        c / 12.92
    } else {
        c.signum() * ((c.abs() + 0.055) / 1.055).powf(2.4)
    }
}

/// E44-M3: Parse an `hwb(<hue> <white>% <black>%[ / a])` body to sRGB [`Rgba`].
/// Hue in degrees (bare number or `deg`); white/black are percentages (clamped
/// to [0,1]). When `white + black >= 1`, the result is a gray. `None` on a bad
/// component count or unparseable token.
fn parse_hwb(raw_args: &str) -> Option<Rgba> {
    let (main, alpha_s) = match raw_args.split_once('/') {
        Some((m, a)) => (m, Some(a)),
        None => (raw_args, None),
    };
    let parts: Vec<&str> = main.split_whitespace().collect();
    if parts.len() != 3 {
        return None;
    }
    let h = parse_angle(parts[0])?.rem_euclid(360.0);
    let w = num_or_pct(parts[1], 1.0)?.clamp(0.0, 1.0);
    let b = num_or_pct(parts[2], 1.0)?.clamp(0.0, 1.0);
    let alpha = match alpha_s {
        Some(a) => parse_alpha(a.trim())?,
        None => 255,
    };
    let (r, g, bl) = hwb_to_rgb(h, w, b);
    Some(Rgba {
        r,
        g,
        b: bl,
        a: alpha,
    })
}

/// HWB → RGB (CSS Color 4): take the pure hue (fully saturated), then mix toward
/// white/black by `w`/`b`. If `w + b >= 1` the color is a gray `w/(w+b)`.
fn hwb_to_rgb(h: f32, w: f32, b: f32) -> (u8, u8, u8) {
    if w + b >= 1.0 {
        let gray = (w / (w + b) * 255.0).round().clamp(0.0, 255.0) as u8;
        return (gray, gray, gray);
    }
    // Pure hue via HSL(h, 100%, 50%) gives a fully saturated color in 0..1.
    let (pr, pg, pb) = hsl_to_rgb(h, 1.0, 0.5);
    let chan = |c: u8| {
        let v = c as f32 / 255.0;
        ((v * (1.0 - w - b) + w) * 255.0).round().clamp(0.0, 255.0) as u8
    };
    (chan(pr), chan(pg), chan(pb))
}

/// E235-M2: a CSS number: Rust also reads `NaN`, `inf` and `1.` as one.
fn number(s: &str) -> Option<f32> {
    let plain = |b: u8| b.is_ascii_digit() || b"+-.eE".contains(&b);
    let bare = s.ends_with('.') || s.contains(".e") || s.contains(".E");
    (s.bytes().all(plain) && !bare).then(|| s.parse().ok()).flatten()
}

/// Parse a number or percentage token; `%` scales by `full` (100% → `full`).
fn num_or_pct(s: &str, full: f32) -> Option<f32> {
    let s = s.trim();
    if let Some(p) = s.strip_suffix('%') {
        Some(number(p.trim())? / 100.0 * full)
    } else {
        number(s)
    }
}

/// Parse an angle: a bare number or a `deg` value, in degrees.
fn parse_angle(s: &str) -> Option<f32> {
    let s = s.trim();
    let s = s.strip_suffix("deg").unwrap_or(s);
    number(s.trim())
}

/// Parse an alpha token (`0..1` number or a percentage) to 0..255.
fn parse_alpha(s: &str) -> Option<u8> {
    let v = if let Some(p) = s.strip_suffix('%') {
        number(p.trim())? / 100.0
    } else {
        number(s)?
    };
    Some((v * 255.0).round().clamp(0.0, 255.0) as u8)
}

/// Gamma-encode a linear-light sRGB channel; 0..1 stays 0..1.
fn encode(c: f32) -> f32 {
    if c.abs() <= 0.0031308 {
        12.92 * c
    } else {
        c.signum() * (1.055 * c.abs().powf(1.0 / 2.4) - 0.055)
    }
}

/// `encode` to an 8-bit value.
fn encode_srgb(c: f32) -> u8 {
    (encode(c.clamp(0.0, 1.0)) * 255.0).round().clamp(0.0, 255.0) as u8
}

/// OKLab → sRGB [`Rgba`] (CSS Color 4 matrices: OKLab → LMS → linear sRGB).
fn oklab_to_rgba(l: f32, a: f32, b: f32, alpha: u8) -> Option<Rgba> {
    Some(oklab_to_wide(l, a, b, f32::from(alpha) / 255.0).rgba())
}

fn oklab_to_wide(l: f32, a: f32, b: f32, alpha: f32) -> WideColor {
    let l = l.clamp(0.0, 1.0); // E128-M1: lightness clamps (CSS Color 4 §9)
    let l_ = l + 0.396_337_78 * a + 0.215_803_76 * b;
    let m_ = l - 0.105_561_346 * a - 0.063_854_17 * b;
    let s_ = l - 0.089_484_18 * a - 1.291_485_5 * b;
    let (l3, m3, s3) = (l_ * l_ * l_, m_ * m_ * m_, s_ * s_ * s_);
    let lr = 4.076_741_7 * l3 - 3.307_711_6 * m3 + 0.230_969_94 * s3;
    let lg = -1.268_438 * l3 + 2.609_757_4 * m3 - 0.341_319_38 * s3;
    let lb = -0.004_196_086_3 * l3 - 0.703_418_6 * m3 + 1.707_614_7 * s3;
    WideColor::from_linear([lr, lg, lb], alpha)
}

/// CIE Lab (D50) → sRGB [`Rgba`] (Lab → XYZ D50 → linear sRGB → gamma).
fn lab_to_rgba(l: f32, a: f32, b: f32, alpha: u8) -> Option<Rgba> {
    Some(lab_to_wide(l, a, b, f32::from(alpha) / 255.0).rgba())
}

fn lab_to_wide(l: f32, a: f32, b: f32, alpha: f32) -> WideColor {
    let l = l.clamp(0.0, 100.0); // E128-M1: lightness clamps (CSS Color 4 §9)
    const KAPPA: f32 = 24389.0 / 27.0;
    const EPS: f32 = 216.0 / 24389.0;
    let fy = (l + 16.0) / 116.0;
    let fx = fy + a / 500.0;
    let fz = fy - b / 200.0;
    let f_inv = |t: f32| {
        let t3 = t * t * t;
        if t3 > EPS {
            t3
        } else {
            (116.0 * t - 16.0) / KAPPA
        }
    };
    // D50 reference white.
    let (xn, yn, zn) = (0.964_22, 1.0, 0.825_21);
    let x = f_inv(fx) * xn;
    let y = f_inv(fy) * yn;
    let z = f_inv(fz) * zn;
    // XYZ (D50) → linear sRGB (CSS Color 4 composed Bradford-adapted matrix).
    let lr = 3.134_136 * x - 1.617_386 * y - 0.490_662 * z;
    let lg = -0.978_795 * x + 1.916_142 * y + 0.033_454 * z;
    let lb = 0.071_959_4 * x - 0.228_994 * y + 1.405_248_6 * z;
    WideColor::from_linear([lr, lg, lb], alpha)
}

/// sRGB [`Rgba`] → OKLab `[L, a, b]`.
fn rgba_to_oklab(c: impl Into<WideColor>) -> [f32; 3] {
    let [r, g, b] = c.into().linear();
    let l = 0.412_221_46 * r + 0.536_332_55 * g + 0.051_445_995 * b;
    let m = 0.211_903_5 * r + 0.680_699_5 * g + 0.107_396_96 * b;
    let s = 0.088_302_46 * r + 0.281_718_85 * g + 0.629_978_7 * b;
    let (l_, m_, s_) = (l.cbrt(), m.cbrt(), s.cbrt());
    [
        0.210_454_26 * l_ + 0.793_617_8 * m_ - 0.004_072_047 * s_,
        1.977_998_5 * l_ - 2.428_592_2 * m_ + 0.450_593_7 * s_,
        0.025_904_037 * l_ + 0.782_771_77 * m_ - 0.808_675_77 * s_,
    ]
}

/// sRGB [`Rgba`] → CIE Lab (D50) `[L, a, b]`.
fn rgba_to_lab(c: impl Into<WideColor>) -> [f32; 3] {
    let [r, g, b] = c.into().linear();
    let x = 0.436_074_7 * r + 0.385_064_9 * g + 0.143_080_4 * b;
    let y = 0.222_504_5 * r + 0.716_878_6 * g + 0.060_616_9 * b;
    let z = 0.013_932_2 * r + 0.097_104_5 * g + 0.714_173_3 * b;
    const EPS: f32 = 216.0 / 24389.0;
    const KAPPA: f32 = 24389.0 / 27.0;
    let f = |t: f32| {
        if t > EPS {
            t.cbrt()
        } else {
            (KAPPA * t + 16.0) / 116.0
        }
    };
    let (fx, fy, fz) = (f(x / 0.964_22), f(y), f(z / 0.825_21));
    [116.0 * fy - 16.0, 500.0 * (fx - fy), 200.0 * (fy - fz)]
}

/// sRGB [`Rgba`] → HSL `[H(deg), S(0..1), L(0..1)]`.
fn rgba_to_hsl(c: impl Into<WideColor>) -> [f32; 3] {
    let [r, g, b] = c.into().rgb.map(|v| v / 255.0);
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let l = (max + min) / 2.0;
    let d = max - min;
    if d.abs() < 1e-6 {
        return [0.0, 0.0, l];
    }
    let s = d / (1.0 - (2.0 * l - 1.0).abs());
    let h = if max == r {
        60.0 * (((g - b) / d) % 6.0)
    } else if max == g {
        60.0 * ((b - r) / d + 2.0)
    } else {
        60.0 * ((r - g) / d + 4.0)
    };
    [h.rem_euclid(360.0), s, l]
}

/// A `color-mix` interpolation space (E26-M2).
#[derive(Debug, Clone, Copy, PartialEq)]
enum MixSpace {
    Srgb,
    Oklab,
    Oklch,
    Lab,
    Lch,
    Hsl,
    Hwb, // E215-M7
    /// E128-M2: `srgb-linear`, `xyz`, `xyz-d50`, `xyz-d65` — linear maps of
    /// one another, so a mix in any of them is the same colour.
    Linear,
}

/// A hue-interpolation method for polar spaces (E26-M2).
#[derive(Debug, Clone, Copy, PartialEq)]
enum HueMethod {
    Shorter,
    Longer,
    Increasing,
    Decreasing,
}

/// E108-M9: how a gradient mixes the colours of its stops: `in <space>
/// [<hue> hue]`, by default sRGB.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ColorMix(MixSpace, HueMethod);

impl ColorMix {
    pub const SRGB: ColorMix = ColorMix(MixSpace::Srgb, HueMethod::Shorter);
    pub const OKLAB: ColorMix = ColorMix(MixSpace::Oklab, HueMethod::Shorter);

    /// Where between 0 and 1 the way from `a` to `b` turns: in HSL it goes straight from
    /// one multiple of 60° to the next.
    pub fn turns(self, a: WideColor, b: WideColor) -> Vec<f32> {
        if !matches!(self.0, MixSpace::Hsl | MixSpace::Hwb) {
            return (1..8).map(|k| k as f32 / 8.0).collect();
        }
        let (k1, k2, _) = decompose(self.0, a, b);
        let (from, to) = hue_ends(k1[0], k2[0], self.1);
        let mut at: Vec<f32> = (0..=12).map(|k| (k as f32 * 60.0 - from) / (to - from)).collect();
        at.retain(|t| *t > 0.0 && *t < 1.0);
        at.sort_by(f32::total_cmp);
        at
    }

    /// From `in oklch longer hue`.
    pub fn parse(s: &str) -> Option<ColorMix> {
        parse_mix_prelude(s.trim()).map(|(space, hue)| ColorMix(space, hue))
    }

    /// The colour `t` (0 to 1) of the way from `a` to `b`.
    pub fn at(self, a: WideColor, b: WideColor, t: f32) -> WideColor {
        let (p, q) = (Some(100.0 * (1.0 - t)), Some(100.0 * t));
        mix(self.0, self.1, a, p, b, q)
    }
}

/// Parse `color-mix(in <space> [<hue> hue], A [p%], B [q%])` to the mixed
/// [`Rgba`] (E24-M3 srgb; E26-M2 oklch/oklab/lab/lch/hsl + hue methods). Mixing
/// is premultiplied by alpha; polar spaces interpolate hue per the method
/// (default `shorter`). `None` on a bad space, arg count, or unparseable colors.
pub(crate) fn parse_color_mix(raw_args: &str) -> Option<Rgba> {
    mix_wide(raw_args).map(WideColor::rgba)
}

fn mix_wide(raw_args: &str) -> Option<WideColor> {
    let segs = split_top_level_commas(raw_args);
    if segs.len() != 3 {
        return None;
    }
    let (space, hue) = parse_mix_prelude(segs[0].trim())?;
    let (c1, p1) = parse_color_with_pct(&segs[1])?;
    let (c2, p2) = parse_color_with_pct(&segs[2])?;
    Some(mix(space, hue, c1, p1, c2, p2))
}

/// Parse the `in <space> [<hue> hue]` prelude.
fn parse_mix_prelude(s: &str) -> Option<(MixSpace, HueMethod)> {
    let lower = s.to_ascii_lowercase();
    let rest = lower.strip_prefix("in ")?.trim();
    let mut it = rest.split_whitespace();
    let space = match it.next()? {
        "srgb" => MixSpace::Srgb,
        "oklab" => MixSpace::Oklab,
        "oklch" => MixSpace::Oklch,
        "lab" => MixSpace::Lab,
        "lch" => MixSpace::Lch,
        "hsl" => MixSpace::Hsl,
        "hwb" => MixSpace::Hwb,
        "srgb-linear" | "xyz" | "xyz-d50" | "xyz-d65" => MixSpace::Linear,
        _ => return None,
    };
    let hue = match it.next() {
        Some("longer") => HueMethod::Longer,
        Some("increasing") => HueMethod::Increasing,
        Some("decreasing") => HueMethod::Decreasing,
        _ => HueMethod::Shorter,
    };
    Some((space, hue))
}

/// Mix two colors in a space (E26-M2) by weight (percentages, default 50/50). One
/// percentage given implies the other is `100 - p`. Mixing is premultiplied; an original
/// weight sum below 100% multiplies the result's alpha (CSS Color 5).
fn mix(
    space: MixSpace,
    hue: HueMethod,
    c1: WideColor,
    p1: Option<f32>,
    c2: WideColor,
    p2: Option<f32>,
) -> WideColor {
    let (w1, w2) = mix_weights(p1, p2);
    let sum = w1 + w2;
    if sum <= 0.0 {
        return WideColor { rgb: [0.0; 3], a: 0.0 };
    }
    let alpha_mult = if sum < 100.0 { sum / 100.0 } else { 1.0 };
    let (n1, n2) = (w1 / sum, w2 / sum);
    let (a1, a2) = (c1.a, c2.a);
    let am = n1 * a1 + n2 * a2;

    let (k1, k2, hue_idx) = decompose(space, c1, c2);
    let mut out = [0.0f32; 3];
    for i in 0..3 {
        out[i] = if Some(i) == hue_idx {
            interp_hue(k1[i], k2[i], n2, hue)
        } else if am <= 0.0 {
            0.0
        } else {
            (n1 * a1 * k1[i] + n2 * a2 * k2[i]) / am
        };
    }
    recompose(space, out, am * alpha_mult)
}

/// Decompose both colors into `space`'s components; also report which component
/// index is the (polar) hue, if any.
fn decompose(space: MixSpace, c1: WideColor, c2: WideColor) -> ([f32; 3], [f32; 3], Option<usize>) {
    // E149-M3: a grey has no hue; it takes that of the other one (CSS Color 4 §12.2).
    let hues = |a: [f32; 3], b: [f32; 3], hue: usize, least: f32| {
        let (mut p, mut q) = (a, b);
        if a[1] < least {
            p[hue] = b[hue];
        }
        if b[1] < least {
            q[hue] = a[hue];
        }
        (p, q, Some(hue))
    };
    match space {
        MixSpace::Oklab => (rgba_to_oklab(c1), rgba_to_oklab(c2), None),
        MixSpace::Lab => (rgba_to_lab(c1), rgba_to_lab(c2), None),
        MixSpace::Oklch => hues(to_polar(rgba_to_oklab(c1)), to_polar(rgba_to_oklab(c2)), 2, 1e-4),
        MixSpace::Lch => hues(to_polar(rgba_to_lab(c1)), to_polar(rgba_to_lab(c2)), 2, 0.02),
        MixSpace::Hsl => hues(rgba_to_hsl(c1), rgba_to_hsl(c2), 0, 1e-3),
        MixSpace::Hwb => {
            // (Which has a hue is as in HSL.)
            let (p, q, hue) = hues(rgba_to_hsl(c1), rgba_to_hsl(c2), 0, 1e-3);
            let of = |h: f32, c: WideColor| {
                let (low, high) = (c.rgb.iter().fold(f32::MAX, |a, b| a.min(*b)), c.rgb.iter().fold(f32::MIN, |a, b| a.max(*b)));
                [h, low / 255.0, 1.0 - high / 255.0]
            };
            (of(p[0], c1), of(q[0], c2), hue)
        }
        MixSpace::Linear => (c1.linear(), c2.linear(), None),
        MixSpace::Srgb => (c1.rgb, c2.rgb, None),
    }
}

/// Recompose `space`'s components (+ alpha) back to a colour.
fn recompose(space: MixSpace, k: [f32; 3], alpha: f32) -> WideColor {
    match space {
        MixSpace::Oklab => oklab_to_wide(k[0], k[1], k[2], alpha),
        MixSpace::Lab => lab_to_wide(k[0], k[1], k[2], alpha),
        MixSpace::Oklch => {
            let [l, a, b] = from_polar(k);
            oklab_to_wide(l, a, b, alpha)
        }
        MixSpace::Lch => {
            let [l, a, b] = from_polar(k);
            lab_to_wide(l, a, b, alpha)
        }
        MixSpace::Hsl => {
            WideColor { rgb: hsl_to_wide(k[0].rem_euclid(360.0), k[1], k[2]), a: alpha }
        }
        MixSpace::Hwb => {
            let [h, w, b] = k;
            let sum = (w + b).max(1.0);
            let (w, b) = (w / sum, b / sum);
            let rgb = hsl_to_wide(h.rem_euclid(360.0), 1.0, 0.5);
            WideColor { rgb: rgb.map(|v| v * (1.0 - w - b) + w * 255.0), a: alpha }
        }
        MixSpace::Linear => WideColor::from_linear(k, alpha),
        MixSpace::Srgb => WideColor { rgb: k, a: alpha },
    }
}

/// `[L, a, b]` → `[L, C, H(deg)]`.
fn to_polar(lab: [f32; 3]) -> [f32; 3] {
    let c = (lab[1] * lab[1] + lab[2] * lab[2]).sqrt();
    let h = lab[2].atan2(lab[1]).to_degrees().rem_euclid(360.0);
    [lab[0], c, h]
}

/// `[L, C, H(deg)]` → `[L, a, b]`.
fn from_polar(lch: [f32; 3]) -> [f32; 3] {
    let hr = lch[2].to_radians();
    [lch[0], lch[1] * hr.cos(), lch[1] * hr.sin()]
}

/// Interpolate hue (deg) by `t` (weight of the 2nd color) per the method.
fn interp_hue(h1: f32, h2: f32, t: f32, method: HueMethod) -> f32 {
    let (a, b) = hue_ends(h1, h2, method);
    (a + t * (b - a)).rem_euclid(360.0)
}

/// Both hues, one of them a turn further where the method goes that way.
fn hue_ends(h1: f32, h2: f32, method: HueMethod) -> (f32, f32) {
    let mut a = h1.rem_euclid(360.0);
    let mut b = h2.rem_euclid(360.0);
    let d = b - a;
    match method {
        HueMethod::Shorter => {
            if d > 180.0 {
                a += 360.0;
            } else if d < -180.0 {
                b += 360.0;
            }
        }
        HueMethod::Longer => {
            if (0.0..=180.0).contains(&d) {
                a += 360.0;
            } else if d > -180.0 && d <= 0.0 {
                b += 360.0;
            }
        }
        HueMethod::Increasing => {
            if d < 0.0 {
                b += 360.0;
            }
        }
        HueMethod::Decreasing => {
            if d > 0.0 {
                a += 360.0;
            }
        }
    }
    (a, b)
}

/// Resolve the two percentage weights (default 50/50; one given ⇒ `100-p`).
fn mix_weights(p1: Option<f32>, p2: Option<f32>) -> (f32, f32) {
    match (p1, p2) {
        (None, None) => (50.0, 50.0),
        (Some(a), None) => (a, 100.0 - a),
        (None, Some(b)) => (100.0 - b, b),
        (Some(a), Some(b)) => (a, b),
    }
}

/// Split `s` on top-level commas (ignoring commas inside parens, so nested
/// `rgb(0, 0, 255)` stays one segment).
fn split_top_level_commas(s: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut depth = 0i32;
    let mut cur = String::new();
    for ch in s.chars() {
        match ch {
            '(' => {
                depth += 1;
                cur.push(ch);
            }
            ')' => {
                depth -= 1;
                cur.push(ch);
            }
            ',' if depth == 0 => {
                out.push(cur.trim().to_string());
                cur.clear();
            }
            _ => cur.push(ch),
        }
    }
    out.push(cur.trim().to_string());
    out
}

/// Parse a `<color> [<percentage>]` segment for `color-mix`. The percentage is
/// the trailing whitespace-separated `N%` token (if any); the rest is a color.
fn parse_color_with_pct(seg: &str) -> Option<(WideColor, Option<f32>)> {
    let s = seg.trim();
    if let Some((rest, last)) = s.rsplit_once(char::is_whitespace) {
        if let Some(num) = last.strip_suffix('%') {
            if let Ok(v) = num.trim().parse::<f32>() {
                return Some((parse_wide_color(rest)?, Some(v)));
            }
        }
    }
    Some((parse_wide_color(s)?, None))
}

/// Standard CSS Color HSL→RGB. `h` in degrees [0,360), `s`/`l` in [0,1].
fn hsl_to_rgb(h: f32, s: f32, l: f32) -> (u8, u8, u8) {
    let [r, g, b] = hsl_to_wide(h, s, l).map(|v| v.round().clamp(0.0, 255.0) as u8);
    (r, g, b)
}

fn hsl_to_wide(h: f32, s: f32, l: f32) -> [f32; 3] {
    let c = (1.0 - (2.0 * l - 1.0).abs()) * s;
    let x = c * (1.0 - ((h / 60.0) % 2.0 - 1.0).abs());
    let m = l - c / 2.0;
    let (r1, g1, b1) = if h < 60.0 {
        (c, x, 0.0)
    } else if h < 120.0 {
        (x, c, 0.0)
    } else if h < 180.0 {
        (0.0, c, x)
    } else if h < 240.0 {
        (0.0, x, c)
    } else if h < 300.0 {
        (x, 0.0, c)
    } else {
        (c, 0.0, x)
    };
    [r1, g1, b1].map(|v| (v + m) * 255.0)
}

// --- E107-M6: strict CSS Color 4/5 grammar for the CSSOM -------------------
//
// The paint-path parsers above are lenient (they take `rgb(10%, 20, 30%)`), but
// `el.style.color = …` must drop what a browser drops and serialise what it
// keeps. This tokenises the value, type-checks every component (number /
// percentage / angle / `none`; `calc()` / `min()` / `max()` / `clamp()` typed),
// and resolves absolute colours. It is also the paint fallback for the modern
// forms the lenient parsers miss (`rgb(1 2 3 / 50%)`, `none`, `turn`, `xyz`).

#[derive(Clone, Debug, PartialEq)]
enum CTok {
    Num(f32),
    Pct(f32),
    Dim(f32, String),
    Ident(String),
    Hash(String),
    Func(String, Vec<CTok>),
    Comma,
    Slash,
    Delim(char),
}

fn at(cs: &[char], j: usize) -> char {
    cs.get(j).copied().unwrap_or('\0')
}

fn name_start(c: char) -> bool {
    c.is_ascii_alphabetic() || c == '_' || !c.is_ascii()
}

fn name_char(c: char) -> bool {
    name_start(c) || c.is_ascii_digit() || c == '-'
}

fn starts_number(cs: &[char], j: usize) -> bool {
    let (c0, c1, c2) = (at(cs, j), at(cs, j + 1), at(cs, j + 2));
    c0.is_ascii_digit()
        || (c0 == '.' && c1.is_ascii_digit())
        || ((c0 == '+' || c0 == '-') && (c1.is_ascii_digit() || (c1 == '.' && c2.is_ascii_digit())))
}

fn starts_ident(cs: &[char], j: usize) -> bool {
    let (c0, c1) = (at(cs, j), at(cs, j + 1));
    name_start(c0) || (c0 == '-' && (name_start(c1) || c1 == '-'))
}

fn read_name(cs: &[char], i: &mut usize) -> String {
    let st = *i;
    while *i < cs.len() && name_char(cs[*i]) {
        *i += 1;
    }
    cs[st..*i].iter().collect::<String>().to_ascii_lowercase()
}

/// Tokenise a colour value (whitespace and comments dropped; functions and
/// bare parentheses nest; an unclosed function closes at the end, as in CSS).
fn ctokens(cs: &[char], i: &mut usize, nested: bool) -> Vec<CTok> {
    let mut out = Vec::new();
    while *i < cs.len() {
        let c = cs[*i];
        if c.is_whitespace() {
            *i += 1;
        } else if c == '/' && at(cs, *i + 1) == '*' {
            *i += 2;
            while *i < cs.len() && !(cs[*i] == '*' && at(cs, *i + 1) == '/') {
                *i += 1;
            }
            *i = (*i + 2).min(cs.len());
        } else if c == ')' {
            *i += 1;
            if nested {
                return out;
            }
            out.push(CTok::Delim(')'));
        } else if starts_number(cs, *i) {
            let st = *i;
            let mut j = *i;
            if matches!(cs[j], '+' | '-') {
                j += 1;
            }
            while at(cs, j).is_ascii_digit() {
                j += 1;
            }
            if at(cs, j) == '.' && at(cs, j + 1).is_ascii_digit() {
                j += 1;
                while at(cs, j).is_ascii_digit() {
                    j += 1;
                }
            }
            if matches!(at(cs, j), 'e' | 'E') {
                let k = if matches!(at(cs, j + 1), '+' | '-') {
                    j + 2
                } else {
                    j + 1
                };
                if at(cs, k).is_ascii_digit() {
                    j = k;
                    while at(cs, j).is_ascii_digit() {
                        j += 1;
                    }
                }
            }
            let v: f32 = cs[st..j]
                .iter()
                .collect::<String>()
                .parse()
                .unwrap_or(f32::NAN);
            *i = j;
            if at(cs, j) == '%' {
                *i += 1;
                out.push(CTok::Pct(v));
            } else if starts_ident(cs, j) {
                out.push(CTok::Dim(v, read_name(cs, i)));
            } else {
                out.push(CTok::Num(v));
            }
        } else if starts_ident(cs, *i) {
            let name = read_name(cs, i);
            if at(cs, *i) == '(' {
                *i += 1;
                let inner = ctokens(cs, i, true);
                out.push(CTok::Func(name, inner));
            } else {
                out.push(CTok::Ident(name));
            }
        } else if c == '#' {
            *i += 1;
            let st = *i;
            while *i < cs.len() && name_char(cs[*i]) {
                *i += 1;
            }
            out.push(CTok::Hash(cs[st..*i].iter().collect()));
        } else if c == '(' {
            *i += 1;
            let inner = ctokens(cs, i, true);
            out.push(CTok::Func(String::new(), inner));
        } else {
            *i += 1;
            out.push(match c {
                ',' => CTok::Comma,
                '/' => CTok::Slash,
                _ => CTok::Delim(c),
            });
        }
    }
    out
}

/// A component's type, for `calc()` checking and per-channel grammar.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Ty {
    Num,
    Pct,
    Angle,
}

/// A typed component value (angles in degrees); `None` is the `none` keyword.
type Comp = Option<(Ty, f32)>;

const NP: &[Ty] = &[Ty::Num, Ty::Pct];
const NA: &[Ty] = &[Ty::Num, Ty::Angle];
const P: &[Ty] = &[Ty::Pct];

fn angle_deg(v: f32, unit: &str) -> Option<f32> {
    match unit {
        "deg" => Some(v),
        "grad" => Some(v * 0.9),
        "rad" => Some(v.to_degrees()),
        "turn" => Some(v * 360.0),
        _ => None,
    }
}

/// Split on top-level commas; `None` on an empty item (`,0`, `0,,0`, `0,`).
fn split_commas(t: &[CTok]) -> Option<Vec<&[CTok]>> {
    let items: Vec<&[CTok]> = t.split(|x| *x == CTok::Comma).collect();
    if items.iter().any(|it| it.is_empty()) {
        return None;
    }
    Some(items)
}

/// A math expression's `(type, value)`. Channel keywords (`kw`, relative
/// colours only) are numbers of unknown value (0).
fn calc_sum(t: &[CTok], kw: &[&str]) -> Option<(Ty, f32)> {
    // A leading or trailing operator has a missing operand.
    let is_op = |x: &CTok| matches!(x, CTok::Delim('+' | '-'));
    if t.first().is_some_and(is_op) || t.last().is_some_and(is_op) {
        return None;
    }
    let mut acc: Option<(Ty, f32)> = None;
    let mut sign = 1.0;
    for part in t.split_inclusive(|x| matches!(x, CTok::Delim('+' | '-'))) {
        let (body, next) = match part.split_last() {
            Some((CTok::Delim('+'), b)) => (b, 1.0),
            Some((CTok::Delim('-'), b)) => (b, -1.0),
            _ => (part, 1.0),
        };
        let (ty, v) = calc_product(body, kw)?;
        acc = match acc {
            None => Some((ty, sign * v)),
            Some((t0, a)) if t0 == ty => Some((ty, a + sign * v)),
            _ => return None,
        };
        sign = next;
    }
    acc
}

fn calc_product(t: &[CTok], kw: &[&str]) -> Option<(Ty, f32)> {
    let mut it = t.iter();
    let (mut ty, mut v) = calc_unit(it.next()?, kw)?;
    while let Some(op) = it.next() {
        let (t2, v2) = calc_unit(it.next()?, kw)?;
        match op {
            CTok::Delim('*') if ty == Ty::Num => (ty, v) = (t2, v * v2),
            CTok::Delim('*') if t2 == Ty::Num => v *= v2,
            CTok::Slash if t2 == Ty::Num => v /= v2,
            _ => return None,
        }
    }
    Some((ty, v))
}

fn calc_unit(t: &CTok, kw: &[&str]) -> Option<(Ty, f32)> {
    match t {
        CTok::Num(v) => Some((Ty::Num, *v)),
        CTok::Pct(v) => Some((Ty::Pct, *v)),
        CTok::Dim(v, u) => Some((Ty::Angle, angle_deg(*v, u)?)),
        CTok::Ident(k) if kw.contains(&k.as_str()) => Some((Ty::Num, 0.0)),
        CTok::Ident(k) => Some((
            Ty::Num,
            match k.as_str() {
                "e" => std::f32::consts::E,
                "pi" => std::f32::consts::PI,
                "infinity" => f32::INFINITY,
                "-infinity" => f32::NEG_INFINITY,
                "nan" => f32::NAN,
                _ => return None,
            },
        )),
        CTok::Func(n, inner) if n.is_empty() || n == "calc" => calc_sum(inner, kw),
        CTok::Func(n, inner) if n == "min" || n == "max" || n == "clamp" => {
            let args = split_commas(inner)?
                .into_iter()
                .map(|a| calc_sum(a, kw))
                .collect::<Option<Vec<_>>>()?;
            let ty = args.first()?.0;
            if args.iter().any(|a| a.0 != ty) || (n == "clamp" && args.len() != 3) {
                return None;
            }
            let vals = args.iter().map(|a| a.1);
            Some((
                ty,
                match n.as_str() {
                    "min" => vals.fold(f32::INFINITY, f32::min),
                    "max" => vals.fold(f32::NEG_INFINITY, f32::max),
                    _ => args[1].1.min(args[2].1).max(args[0].1),
                },
            ))
        }
        // shortcut: other math functions (round(), abs(), sin(), …) reject the
        // colour, add them when a page needs one.
        _ => None,
    }
}

/// One colour component of an allowed type, or `none` where `none_ok`.
fn comp(t: &CTok, kw: &[&str], allow: &[Ty], none_ok: bool) -> Option<Comp> {
    if let CTok::Ident(k) = t {
        if k == "none" {
            return none_ok.then_some(None);
        }
        if !kw.contains(&k.as_str()) {
            return None;
        }
    }
    if matches!(t, CTok::Func(n, _) if n.is_empty()) {
        return None;
    }
    let v = calc_unit(t, kw)?;
    allow.contains(&v.0).then_some(Some(v))
}

/// A colour that passed the strict grammar.
#[derive(Debug, PartialEq)]
enum Strict {
    /// `currentcolor`, `transparent`, a named or system colour (lowercase).
    Keyword(String),
    Hex(Rgba),
    /// An absolute colour function: `func` is rgb/hsl/hwb/lab/lch/oklab/oklch
    /// or `color` (then `space` is its colour space).
    Abs {
        func: &'static str,
        space: String,
        c: [Comp; 3],
        alpha: Comp,
    },
    /// `color-mix()`, `light-dark()`, relative colours: valid, kept as written.
    Other,
}

const COLOR_SPACES: &[&str] = &[
    "srgb",
    "srgb-linear",
    "display-p3",
    "display-p3-linear",
    "a98-rgb",
    "prophoto-rgb",
    "rec2020",
    "xyz",
    "xyz-d50",
    "xyz-d65",
];

fn strict_color(t: &CTok) -> Option<Strict> {
    match t {
        CTok::Ident(k) => (k == "currentcolor"
            || k == "transparent"
            || named(k).is_some()
            || system_color(k).is_some())
        .then(|| Strict::Keyword(k.clone())),
        CTok::Hash(h) => parse_hex(h).map(Strict::Hex),
        CTok::Func(name, args) => strict_function(name, args),
        _ => None,
    }
}

/// `[main, alpha]` around at most one `/`; the alpha side is one token.
fn split_slash(t: &[CTok]) -> Option<(&[CTok], Option<&CTok>)> {
    match t.iter().position(|x| *x == CTok::Slash) {
        None => Some((t, None)),
        Some(k) if t.len() == k + 2 => Some((&t[..k], Some(&t[k + 1]))),
        _ => None,
    }
}

/// `from <color>` prefix of a relative colour: `Some(rest)`, or `None` if
/// there is no `from` (outer `None`: an invalid origin).
fn strip_from(args: &[CTok]) -> Option<Option<&[CTok]>> {
    if args.first() != Some(&CTok::Ident("from".into())) {
        return Some(None);
    }
    strict_color(args.get(1)?)?;
    Some(Some(&args[2..]))
}

fn strict_function(name: &str, args: &[CTok]) -> Option<Strict> {
    let func: &'static str = match name {
        "rgb" | "rgba" => "rgb",
        "hsl" | "hsla" => "hsl",
        "hwb" => "hwb",
        "lab" => "lab",
        "lch" => "lch",
        "oklab" => "oklab",
        "oklch" => "oklch",
        "color" => return strict_color_fn(args),
        "color-mix" => return strict_color_mix(args).then_some(Strict::Other),
        "light-dark" => {
            let items = split_commas(args)?;
            let ok = items.len() == 2
                && items
                    .iter()
                    .all(|it| it.len() == 1 && strict_color(&it[0]).is_some());
            return ok.then_some(Strict::Other);
        }
        _ => return None,
    };
    let allow: [&[Ty]; 3] = match func {
        "hsl" | "hwb" => [NA, NP, NP],
        "lch" | "oklch" => [NP, NP, NA],
        _ => [NP, NP, NP],
    };
    // Legacy comma syntax: rgb()/hsl() only, no `none`, no `/`.
    if args.contains(&CTok::Comma) {
        let items = split_commas(args)?;
        if !matches!(func, "rgb" | "hsl")
            || !(3..=4).contains(&items.len())
            || items.iter().any(|it| it.len() != 1)
        {
            return None;
        }
        let allow: [&[Ty]; 3] = if func == "rgb" { allow } else { [NA, P, P] };
        let mut c: [Comp; 3] = [None; 3];
        for k in 0..3 {
            c[k] = comp(&items[k][0], &[], allow[k], false)?;
        }
        // Legacy rgb(): all numbers or all percentages.
        let ty = |k: usize| c[k].map(|v| v.0);
        if func == "rgb" && (ty(0) != ty(1) || ty(1) != ty(2)) {
            return None;
        }
        let alpha = match items.get(3) {
            Some(a) => comp(&a[0], &[], NP, false)?,
            None => Some((Ty::Num, 1.0)),
        };
        return Some(Strict::Abs {
            func,
            space: String::new(),
            c,
            alpha,
        });
    }
    let rel = strip_from(args)?;
    let kw: &[&str] = match (rel.is_some(), func) {
        (false, _) => &[],
        (true, "rgb") => &["r", "g", "b", "alpha"],
        (true, "hsl") => &["h", "s", "l", "alpha"],
        (true, "hwb") => &["h", "w", "b", "alpha"],
        (true, "lab" | "oklab") => &["l", "a", "b", "alpha"],
        _ => &["l", "c", "h", "alpha"],
    };
    let (main, a) = split_slash(rel.unwrap_or(args))?;
    if main.len() != 3 {
        return None;
    }
    let mut c: [Comp; 3] = [None; 3];
    for k in 0..3 {
        c[k] = comp(&main[k], kw, allow[k], true)?;
    }
    let alpha = match a {
        Some(a) => comp(a, kw, NP, true)?,
        None => Some((Ty::Num, 1.0)),
    };
    if rel.is_some() {
        return Some(Strict::Other);
    }
    Some(Strict::Abs {
        func,
        space: String::new(),
        c,
        alpha,
    })
}

fn strict_color_fn(args: &[CTok]) -> Option<Strict> {
    let rel = strip_from(args)?;
    let rest = rel.unwrap_or(args);
    let space = match rest.first()? {
        CTok::Ident(s) if COLOR_SPACES.contains(&s.as_str()) => s.clone(),
        _ => return None,
    };
    let kw: &[&str] = match (rel.is_some(), space.starts_with("xyz")) {
        (false, _) => &[],
        (true, true) => &["x", "y", "z", "alpha"],
        (true, false) => &["r", "g", "b", "alpha"],
    };
    let (main, a) = split_slash(&rest[1..])?;
    if main.len() != 3 {
        return None;
    }
    let mut c: [Comp; 3] = [None; 3];
    for k in 0..3 {
        c[k] = comp(&main[k], kw, NP, true)?;
    }
    let alpha = match a {
        Some(a) => comp(a, kw, NP, true)?,
        None => Some((Ty::Num, 1.0)),
    };
    if rel.is_some() {
        return Some(Strict::Other);
    }
    Some(Strict::Abs {
        func: "color",
        space,
        c,
        alpha,
    })
}

/// `color-mix([in <space> [<hue-method> hue]]?, <color> && <percentage [0,100]>?, …)`.
fn strict_color_mix(args: &[CTok]) -> bool {
    let Some(items) = split_commas(args) else {
        return false;
    };
    let mut colors = &items[..];
    if items[0].first() == Some(&CTok::Ident("in".into())) {
        let polar = |s: &str| matches!(s, "hsl" | "hwb" | "lch" | "oklch");
        let ok = match items[0] {
            [_, CTok::Ident(s)] => {
                polar(s) || COLOR_SPACES.contains(&s.as_str()) || s == "lab" || s == "oklab"
            }
            [_, CTok::Ident(s), CTok::Ident(m), CTok::Ident(h)] => {
                polar(s)
                    && matches!(
                        m.as_str(),
                        "shorter" | "longer" | "increasing" | "decreasing"
                    )
                    && h == "hue"
            }
            _ => false,
        };
        if !ok {
            return false;
        }
        colors = &items[1..];
    }
    let pct_ok = |t: &CTok| {
        comp(t, &[], P, false)
            .flatten()
            .is_some_and(|(_, v)| (0.0..=100.0).contains(&v))
    };
    !colors.is_empty()
        && colors.iter().all(|it| match it {
            [c] => strict_color(c).is_some(),
            [a, b] => {
                (strict_color(a).is_some() && pct_ok(b)) || (pct_ok(a) && strict_color(b).is_some())
            }
            _ => false,
        })
}

fn strict_parse(text: &str) -> Option<Strict> {
    let cs: Vec<char> = text.chars().collect();
    let toks = ctokens(&cs, &mut 0, false);
    match toks.as_slice() {
        [t] => strict_color(t),
        _ => None,
    }
}

impl Strict {
    /// A component as a plain number: `none` → 0, a percentage scaled so
    /// 100% = `full`, an angle in degrees.
    fn num(c: Comp, full: f32) -> f32 {
        match c {
            None => 0.0,
            Some((Ty::Pct, v)) => v / 100.0 * full,
            Some((_, v)) => v,
        }
    }

    /// Alpha in 0..1 (`none` → 0).
    fn alpha01(alpha: Comp) -> f32 {
        Self::num(alpha, 1.0).clamp(0.0, 1.0)
    }

    /// Channels of a perceptual / `color()` function as CSS Color 4 serialises
    /// them: percentages resolved, L clamped, chroma ≥ 0, `none` kept.
    fn canonical(func: &str, c: &[Comp; 3]) -> [Option<f32>; 3] {
        let (full, max_l): ([f32; 3], f32) = match func {
            "lab" => ([100.0, 125.0, 125.0], 100.0),
            "lch" => ([100.0, 150.0, 1.0], 100.0),
            "oklab" => ([1.0, 0.4, 0.4], 1.0),
            "oklch" => ([1.0, 0.4, 1.0], 1.0),
            _ => ([1.0, 1.0, 1.0], f32::INFINITY),
        };
        let mut out = [None; 3];
        for k in 0..3 {
            out[k] = c[k].map(|v| Self::num(Some(v), full[k]));
        }
        if func != "color" {
            out[0] = out[0].map(|l| l.clamp(0.0, max_l));
            if func.ends_with("lch") {
                out[1] = out[1].map(|c| c.max(0.0));
            }
        }
        out
    }

    fn to_rgba(&self) -> Option<Rgba> {
        self.to_wide().map(WideColor::rgba)
    }

    fn to_wide(&self) -> Option<WideColor> {
        let (func, space, c, alpha) = match self {
            Strict::Hex(rgba) => return Some((*rgba).into()),
            Strict::Keyword(_) | Strict::Other => return None,
            Strict::Abs {
                func,
                space,
                c,
                alpha,
            } => (*func, space, c, *alpha),
        };
        let a = Self::alpha01(alpha);
        let n = |k: usize, full: f32| Self::num(c[k], full);
        let ch = |v: f32| v.round().clamp(0.0, 255.0) as u8;
        let unit = |v: f32| (v / 100.0).clamp(0.0, 1.0);
        let (r, g, b) = match func {
            "rgb" => (ch(n(0, 255.0)), ch(n(1, 255.0)), ch(n(2, 255.0))),
            "hsl" => hsl_to_rgb(
                n(0, 1.0).rem_euclid(360.0),
                unit(n(1, 100.0)),
                unit(n(2, 100.0)),
            ),
            "hwb" => hwb_to_rgb(
                n(0, 1.0).rem_euclid(360.0),
                unit(n(1, 100.0)),
                unit(n(2, 100.0)),
            ),
            _ => {
                let k = Self::canonical(func, c).map(|v| v.unwrap_or(0.0));
                let rect = |k: [f32; 3]| {
                    let h = k[2].to_radians();
                    [k[0], k[1] * h.cos(), k[1] * h.sin()]
                };
                let lin = match (func, space.as_str()) {
                    ("lab", _) => return Some(lab_to_wide(k[0], k[1], k[2], a)),
                    ("oklab", _) => return Some(oklab_to_wide(k[0], k[1], k[2], a)),
                    ("lch", _) => {
                        let p = rect(k);
                        return Some(lab_to_wide(p[0], p[1], p[2], a));
                    }
                    ("oklch", _) => {
                        let p = rect(k);
                        return Some(oklab_to_wide(p[0], p[1], p[2], a));
                    }
                    (_, "srgb") => return Some(WideColor { rgb: k.map(|v| v * 255.0), a }),
                    // color(): to linear sRGB.
                    (_, "srgb-linear") => k,
                    (_, "display-p3") => p3_to_linear_srgb(k.map(srgb_to_linear)),
                    (_, "display-p3-linear") => p3_to_linear_srgb(k),
                    (_, "a98-rgb") => a98_to_linear_srgb(k),
                    (_, "prophoto-rgb") => prophoto_to_linear_srgb(k),
                    (_, "rec2020") => rec2020_to_linear_srgb(k),
                    // XYZ (D50) → linear sRGB, as in lab_to_rgba.
                    (_, "xyz-d50") => [
                        3.134_136 * k[0] - 1.617_386 * k[1] - 0.490_662 * k[2],
                        -0.978_795 * k[0] + 1.916_142 * k[1] + 0.033_454 * k[2],
                        0.071_959_4 * k[0] - 0.228_994 * k[1] + 1.405_248_6 * k[2],
                    ],
                    // XYZ (D65) → linear sRGB (CSS Color 4).
                    _ => [
                        3.240_97 * k[0] - 1.537_383 * k[1] - 0.498_610_8 * k[2],
                        -0.969_243_6 * k[0] + 1.875_967_5 * k[1] + 0.041_555_06 * k[2],
                        0.055_630_08 * k[0] - 0.203_977 * k[1] + 1.056_971_5 * k[2],
                    ],
                };
                return Some(WideColor::from_linear(lin, a));
            }
        };
        Some(WideColor { rgb: [r, g, b].map(f32::from), a })
    }
}

/// A number as CSS serialises it: at most 6 decimals, no trailing zeros.
fn fmt_css_num(v: f32) -> String {
    let r = (v as f64 * 1e6).round() / 1e6;
    if r == 0.0 {
        "0".into()
    } else {
        format!("{r}")
    }
}

/// E107-M6: an sRGB colour as CSSOM serialises it: `rgb(r, g, b)`, or
/// `rgba(r, g, b, a)` with the alpha rounded to the shortest of 2 or 3
/// decimals that maps back to the same 8-bit value.
pub fn serialize_rgba(c: Rgba) -> String {
    if c.a == 255 {
        return format!("rgb({}, {}, {})", c.r, c.g, c.b);
    }
    let a = c.a as f64 / 255.0;
    let two = (a * 100.0).round() / 100.0;
    let a = if (two * 255.0).round() as u8 == c.a {
        two
    } else {
        (a * 1000.0).round() / 1000.0
    };
    format!("rgba({}, {}, {}, {a})", c.r, c.g, c.b)
}

/// E107-M6: the CSSOM serialisation of a specified `<color>` value, or `None`
/// if the text is not a valid colour (so `el.style.color = …` ignores it).
/// Keywords serialise lowercase; hex / rgb() / hsl() / hwb() as `rgb(…)` /
/// `rgba(…)`; lab() / lch() / oklab() / oklch() / color() in their own
/// function with resolved numbers.
/// shortcut: color-mix(), light-dark() and relative colours keep the text as
/// written (browsers re-serialise their parts), upgrade with a test that checks it.
pub fn serialize_specified_color(text: &str) -> Option<String> {
    let s = strict_parse(text)?;
    Some(match &s {
        Strict::Keyword(k) => k.clone(),
        Strict::Other => text.trim().to_string(),
        Strict::Hex(_)
        | Strict::Abs {
            func: "rgb" | "hsl" | "hwb",
            ..
        } => serialize_rgba(s.to_rgba()?),
        Strict::Abs {
            func,
            space,
            c,
            alpha,
        } => {
            let parts: Vec<String> = Strict::canonical(func, c)
                .iter()
                .map(|v| v.map_or("none".into(), fmt_css_num))
                .collect();
            let head = match *func {
                "color" if space == "xyz" => "color(xyz-d65 ".to_string(),
                "color" => format!("color({space} "),
                f => format!("{f}("),
            };
            let tail = match alpha {
                None => " / none".to_string(),
                Some(_) if Strict::alpha01(*alpha) == 1.0 => String::new(),
                Some(_) => format!(" / {}", fmt_css_num(Strict::alpha01(*alpha))),
            };
            format!("{head}{}{tail})", parts.join(" "))
        }
    })
}

/// E235-M2: a colour as a canvas gives it back, in its own function; `None`: it is one of
/// the older kinds, which are serialised as HTML says, or no colour.
// shortcut: a mixed or relative colour as `color(srgb …)` whatever its space; give it that
// space when a page reads it.
pub fn serialize_canvas_color(text: &str) -> Option<String> {
    match strict_parse(text)? {
        Strict::Abs { func: "rgb" | "hsl" | "hwb", .. } | Strict::Keyword(_) | Strict::Hex(_) => None,
        Strict::Abs { .. } => serialize_specified_color(text),
        Strict::Other => {
            let (c, lower) = (parse_wide_color(text)?, text.to_ascii_lowercase());
            if !lower.contains("color-mix(") && !lower.contains("from ") {
                return None;
            }
            let [r, g, b] = c.rgb.map(|v| fmt_css_num(v / 255.0));
            let alpha = if c.a < 1.0 { format!(" / {}", fmt_css_num(c.a)) } else { String::new() };
            Some(format!("color(srgb {r} {g} {b}{alpha})"))
        }
    }
}

/// E107-M6: paint fallback — an absolute colour the lenient parsers reject
/// but the CSS Color 4 grammar accepts (`rgb(1 2 3 / 50%)`, `hsl(10 20% 30%)`,
/// `none`, `turn`, `calc()`, `color(xyz …)`).
fn parse_color_strict(text: &str) -> Option<Rgba> {
    strict_parse(text)?.to_rgba()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// E235-M2.
    #[test]
    fn a_canvas_keeps_the_function_of_a_newer_colour() {
        let of = |t| serialize_canvas_color(t);
        assert_eq!(of("color(srgb 1 0 1/0)").as_deref(), Some("color(srgb 1 0 1 / 0)"));
        assert_eq!(of("color-mix(in srgb, red, blue)").as_deref(), Some("color(srgb 0.5 0 0.5)"));
        assert_eq!(of("rgb(from red g r b)").as_deref(), Some("color(srgb 0 1 0)"));
        let of_color = "color(from color(srgb 0.25 0.5 0.75 / 0.5) srgb r g b / alpha)";
        assert_eq!(of(of_color).as_deref(), Some("color(srgb 0.25 0.5 0.75 / 0.5)"));
        for older in ["red", "#f00", "hsl(0 100% 50%)", "menu", "bogus"] {
            assert_eq!(of(older), None, "{older}");
        }
        for bad in ["rgb(NaN%, NaN%, NaN%)", "rgba(255, 0, 0, 1. )", "hsl(0, 100.%, 50%)", "rgb(inf, 0, 0)"] {
            assert_eq!(parse_color(bad), None, "{bad}");
        }
        assert_eq!(parse_color("ThreeDDarkShadow"), parse_color("ButtonBorder"));
    }

    #[test]
    fn transparent_keyword() {
        assert_eq!(
            parse_color("transparent"),
            Some(Rgba {
                r: 0,
                g: 0,
                b: 0,
                a: 0
            })
        );
        // case-insensitive, with surrounding whitespace.
        assert_eq!(
            parse_color("  TRANSPARENT  "),
            Some(Rgba {
                r: 0,
                g: 0,
                b: 0,
                a: 0
            })
        );
    }

    #[test]
    fn color_mix_red_blue_is_purple() {
        // 50/50 red+blue in srgb → (128, 0, 128).
        assert_eq!(
            parse_color_mix("in srgb, red, blue"),
            Some(Rgba {
                r: 128,
                g: 0,
                b: 128,
                a: 255
            })
        );
    }

    #[test]
    fn color_mix_weighted_and_nested() {
        // 100% one side wins; nested rgb() with internal commas stays one seg.
        assert_eq!(
            parse_color_mix("in srgb, red 100%, blue"),
            Some(Rgba {
                r: 255,
                g: 0,
                b: 0,
                a: 255
            })
        );
        assert_eq!(
            parse_color_mix("in srgb, rgb(0, 0, 255), white"),
            Some(Rgba {
                r: 128,
                g: 128,
                b: 255,
                a: 255
            })
        );
    }

    #[test]
    fn color_mix_rejects_other_spaces() {
        assert_eq!(parse_color_mix("red, blue"), None);
    }

    fn close_tol(a: Option<Rgba>, r: u8, g: u8, b: u8, tol: i32) {
        let c = a.expect("a color");
        let near = |x: u8, y: u8| (x as i32 - y as i32).abs() <= tol;
        assert!(
            near(c.r, r) && near(c.g, g) && near(c.b, b),
            "got {c:?}, want ~({r},{g},{b})"
        );
    }
    fn close(a: Option<Rgba>, r: u8, g: u8, b: u8) {
        close_tol(a, r, g, b, 2);
    }

    #[test]
    fn oklch_white_black_red() {
        // L=1, C=0 → white; L=0 → black; sRGB red ≈ oklch(0.628 0.2577 29.23).
        close(
            parse_modern_color(ModernSpace::Oklch, "1 0 0"),
            255,
            255,
            255,
        );
        close(parse_modern_color(ModernSpace::Oklab, "0 0 0"), 0, 0, 0);
        close(
            parse_modern_color(ModernSpace::Oklch, "0.628 0.2577 29.23"),
            255,
            0,
            0,
        );
    }

    #[test]
    fn lab_white_and_red() {
        close(
            parse_modern_color(ModernSpace::Lab, "100 0 0"),
            255,
            255,
            255,
        );
        // CIE Lab of sRGB red ≈ (53.24, 80.09, 67.20); D50 matrix rounding makes
        // the round-trip land within a few levels of pure red.
        close_tol(
            parse_modern_color(ModernSpace::Lab, "53.24 80.09 67.20"),
            255,
            0,
            0,
            8,
        );
        // percentage L (50% → L=50) parses.
        assert!(parse_modern_color(ModernSpace::Lab, "50% 40 30").is_some());
    }

    #[test]
    fn color_mix_oklch_differs_from_srgb() {
        let ok = parse_color_mix("in oklch, white, black").unwrap();
        let srgb = parse_color_mix("in srgb, white, black").unwrap();
        // Perceptual midpoint is darker than the gamma-srgb 50% gray.
        assert_ne!(ok, srgb);
        assert!(ok.r < srgb.r);
    }

    /// E149-M3: a mix keeps what is outside of sRGB for the next one, and a grey has no hue.
    #[test]
    fn a_mix_outside_of_srgb() {
        let mid = parse_wide_color("color-mix(in lch longer hue, red, blue)").unwrap();
        assert!(!mid.in_srgb());
        // It stays where the arc was, not where its 8-bit colour is.
        let back = "color-mix(in lch, color-mix(in lch longer hue, red, blue) 100%, red)";
        assert_eq!(parse_color_mix(&back[10..back.len() - 1]), Some(mid.rgba()));
        let p3 = parse_wide_color("color(display-p3 0 1 0)").unwrap();
        assert!(p3.rgb[0] < -100.0 && p3.rgb[1] > 255.0);
        let half = "rgb(1 2 3 / 50%)";
        assert_eq!(parse_wide_color(half), parse_color(half).map(Into::into));
        // Between white and blue it stays blue.
        let c = parse_color("color-mix(in oklch, white, blue)").unwrap();
        assert!(c.b > 240 && c.r < 160 && c.g < 190, "{c:?}");
    }

    #[test]
    fn color_mix_longer_hue_goes_around() {
        // Same hue + longer ⇒ the interpolation travels 360°, landing opposite.
        let c = parse_color_mix("in oklch longer hue, red, red").unwrap();
        assert_ne!(c, named("red").unwrap());
    }

    #[test]
    fn color_mix_srgb_still_purple() {
        // E24-M3 behavior preserved.
        assert_eq!(
            parse_color_mix("in srgb, red, blue"),
            Some(Rgba {
                r: 128,
                g: 0,
                b: 128,
                a: 255
            })
        );
    }

    #[test]
    fn color_mix_hsl_space() {
        // hsl mix of red+lime sits on the hue circle (yellow-ish), not the srgb avg.
        let c = parse_color_mix("in hsl, red, lime").unwrap();
        assert!(c.r > 100 && c.g > 100);
    }

    #[test]
    fn relative_rgb_drop_and_keep() {
        // from red 0 g b → black (g and b are 0 for red).
        assert_eq!(
            parse_relative_color("rgb", "from red 0 g b"),
            Some(Rgba {
                r: 0,
                g: 0,
                b: 0,
                a: 255
            })
        );
        // identity: from red r g b → red.
        close(parse_relative_color("rgb", "from red r g b"), 255, 0, 0);
    }

    #[test]
    fn relative_oklch_darkens() {
        // Halving OKLCh lightness darkens red but keeps it reddish.
        let c = parse_relative_color("oklch", "from red calc(l * 0.5) c h").unwrap();
        assert!(c.r < 200 && c.r > c.g && c.r > c.b, "got {c:?}");
    }

    #[test]
    fn light_dark_picks_first() {
        assert_eq!(parse_light_dark("red, blue"), named("red").zip(named("blue")));
        assert_eq!(parse_light_dark("only-one"), None);
    }

    #[test]
    fn modern_color_alpha_and_via_parse_color() {
        // `/ alpha` and dispatch through parse_color (verbatim token).
        let c = parse_modern_color(ModernSpace::Oklch, "1 0 0 / 0.5").unwrap();
        assert_eq!(c.a, 128);
        close(parse_color("oklch(1 0 0)"), 255, 255, 255);
    }

    // E44-M1
    #[test]
    fn named_full_set_and_basics_unchanged() {
        let rgb = |o: Option<Rgba>| o.map(|c| (c.r, c.g, c.b));
        // New CSS named colors resolve to their exact RGB.
        assert_eq!(rgb(named("rebeccapurple")), Some((102, 51, 153)));
        assert_eq!(rgb(named("tomato")), Some((255, 99, 71)));
        assert_eq!(rgb(named("darkslategray")), Some((47, 79, 79)));
        assert_eq!(rgb(named("cornflowerblue")), Some((100, 149, 237)));
        // Existing basics are byte-identical (note: named green is 0,128,0).
        assert_eq!(rgb(named("red")), Some((255, 0, 0)));
        assert_eq!(rgb(named("green")), Some((0, 128, 0)));
        assert_eq!(rgb(named("blue")), Some((0, 0, 255)));
        // gray/grey aliases agree; unknown keyword is None.
        assert_eq!(named("gray"), named("grey"));
        assert_eq!(named("notacolor"), None);
    }

    // E44-M1: the lookup table must stay sorted for the binary search.
    #[test]
    fn named_colors_table_is_sorted() {
        assert!(NAMED_COLORS.windows(2).all(|w| w[0].0 < w[1].0));
    }

    // E44-M1: case-insensitive entry through parse_color (caller lowercases).
    #[test]
    fn named_via_parse_color_case_insensitive() {
        let rgb = |o: Option<Rgba>| o.map(|c| (c.r, c.g, c.b));
        assert_eq!(rgb(parse_color("ReBeCcaPurple")), Some((102, 51, 153)));
        assert_eq!(rgb(parse_color("  TOMATO ")), Some((255, 99, 71)));
    }
}

#[cfg(test)]
mod e44m3_tests {
    use super::*;

    fn close_tol(a: Option<Rgba>, r: u8, g: u8, b: u8, tol: i32) {
        let c = a.expect("a color");
        let near = |x: u8, y: u8| (x as i32 - y as i32).abs() <= tol;
        assert!(
            near(c.r, r) && near(c.g, g) && near(c.b, b),
            "got {c:?}, want ~({r},{g},{b})"
        );
    }

    #[test]
    fn color_srgb_red_and_blue() {
        assert_eq!(
            parse_color("color(srgb 1 0 0)"),
            Some(Rgba { r: 255, g: 0, b: 0, a: 255 })
        );
        assert_eq!(
            parse_color("color(srgb 0 0 1)"),
            Some(Rgba { r: 0, g: 0, b: 255, a: 255 })
        );
    }

    #[test]
    fn color_srgb_alpha_half_white() {
        let c = parse_color("color(srgb 1 1 1 / 0.5)").expect("a color");
        assert_eq!((c.r, c.g, c.b), (255, 255, 255));
        assert!((c.a as i32 - 128).abs() <= 1, "alpha {}", c.a);
    }

    #[test]
    fn color_srgb_percent_channels() {
        assert_eq!(
            parse_color("color(srgb 100% 0% 0%)"),
            Some(Rgba { r: 255, g: 0, b: 0, a: 255 })
        );
    }

    #[test]
    fn color_srgb_linear_white() {
        // linear 1 → gamma-encoded 1 → white.
        assert_eq!(
            parse_color("color(srgb-linear 1 1 1)"),
            Some(Rgba { r: 255, g: 255, b: 255, a: 255 })
        );
    }

    #[test]
    fn color_display_p3_green_clamps_to_green() {
        let c = parse_color("color(display-p3 0 1 0)").expect("a color");
        // After clamp, the green channel dominates (an sRGB-ish green).
        assert!(c.g > c.r && c.g > c.b, "got {c:?}");
        assert!(c.g > 200, "green not bright: {c:?}");
    }

    #[test]
    fn color_wide_gamut_white_round_trips() {
        // White is in every gamut; should land on (255,255,255) after clamp.
        for sp in ["display-p3", "rec2020", "a98-rgb", "prophoto-rgb"] {
            close_tol(parse_color(&format!("color({sp} 1 1 1)")), 255, 255, 255, 2);
        }
    }

    #[test]
    fn wide_gamut_curves_linear_mix_and_lightness_clamp() {
        // E128: sRGB #008000 in each space (the css-color reftests' values).
        for c in [
            "color(a98-rgb 0.281363 0.498012 0.116746)",
            "color(prophoto-rgb 0.230479 0.395789 0.129968)",
            "color(rec2020 0.235202 0.431704 0.085432)",
            "color(display-p3-linear 0.0383 0.2087 0.0156)",
        ] {
            close_tol(parse_color(c), 0, 128, 0, 1);
        }
        close_tol(parse_color_mix("in xyz, red, green"), 188, 92, 0, 1);
        close_tol(parse_color_mix("in srgb-linear, red, green"), 188, 92, 0, 1);
        assert_eq!(parse_color("lab(150 150 20)"), parse_color("lab(100 150 20)"));
        assert_eq!(parse_color("oklch(1.5 0.5 50)"), parse_color("oklch(1 0.5 50)"));
    }

    #[test]
    fn color_rejects_bad_space_and_count() {
        assert_eq!(parse_color("color(notaspace 1 0 0)"), None);
        assert_eq!(parse_color("color(srgb 1 0)"), None);
    }

    #[test]
    fn hwb_pure_hues() {
        // hwb(0 0% 0%) = red; 120 = green-ish; 240 = blue.
        assert_eq!(
            parse_color("hwb(0 0% 0%)"),
            Some(Rgba { r: 255, g: 0, b: 0, a: 255 })
        );
        close_tol(parse_color("hwb(240 0% 0%)"), 0, 0, 255, 1);
    }

    #[test]
    fn mixes_in_hwb() {
        // E215-M7
        close_tol(parse_color("color-mix(in hwb, red, lime)"), 255, 255, 0, 1);
        close_tol(parse_color("color-mix(in hwb, red, white)"), 255, 128, 128, 1);
        close_tol(parse_color("color-mix(in hwb, white, black)"), 128, 128, 128, 1);
        close_tol(parse_color("RGB(from rgb(1, 2, 3) b g r)"), 3, 2, 1, 0);
    }

    #[test]
    fn hwb_white_and_black_and_gray() {
        // Full whiteness → white; full blackness → black; w+b>=1 → gray.
        close_tol(parse_color("hwb(0 100% 0%)"), 255, 255, 255, 1);
        close_tol(parse_color("hwb(0 0% 100%)"), 0, 0, 0, 1);
        close_tol(parse_color("hwb(0 50% 50%)"), 128, 128, 128, 1);
    }

    #[test]
    fn hwb_alpha() {
        let c = parse_color("hwb(0 0% 0% / 0.5)").expect("a color");
        assert!((c.a as i32 - 128).abs() <= 1, "alpha {}", c.a);
    }
}

#[cfg(test)]
mod e44m2_tests {
    use super::*;
    #[test]
    fn system_colors_resolve() {
        assert_eq!(parse_color("CanvasText"), Some(Rgba { r: 0, g: 0, b: 0, a: 255 }));
        assert_eq!(parse_color("Canvas"), Some(Rgba { r: 255, g: 255, b: 255, a: 255 }));
        assert_eq!(parse_color("GrayText"), Some(Rgba { r: 128, g: 128, b: 128, a: 255 }));
        assert_eq!(parse_color("ButtonFace"), Some(Rgba { r: 239, g: 239, b: 239, a: 255 }));
        assert_eq!(parse_color("LinkText"), Some(Rgba { r: 0, g: 0, b: 238, a: 255 }));
        assert_eq!(parse_color("notasystemcolor"), None);
    }
}

#[cfg(test)]
mod e107_tests {
    use super::*;

    fn ser(s: &str) -> Option<String> {
        serialize_specified_color(s)
    }

    #[test]
    fn legacy_and_keywords_serialise_like_browsers() {
        assert_eq!(ser("#234").as_deref(), Some("rgb(34, 51, 68)"));
        assert_eq!(ser("#FEDCBA").as_deref(), Some("rgb(254, 220, 186)"));
        assert_eq!(ser("rgb(100%, 0%, 0%)").as_deref(), Some("rgb(255, 0, 0)"));
        assert_eq!(
            ser("rgba(2, 3, 4, 50%)").as_deref(),
            Some("rgba(2, 3, 4, 0.5)")
        );
        assert_eq!(
            ser("hsla(120, 100%, 50%, 0.25)").as_deref(),
            Some("rgba(0, 255, 0, 0.25)")
        );
        assert_eq!(
            ser("rgb(20, 10, 0, -10)").as_deref(),
            Some("rgba(20, 10, 0, 0)")
        );
        assert_eq!(
            ser("rgb(100, 200, 300)").as_deref(),
            Some("rgb(100, 200, 255)")
        );
        assert_eq!(ser("RED").as_deref(), Some("red"));
        assert_eq!(ser("CurrentColor").as_deref(), Some("currentcolor"));
        assert_eq!(
            ser("light-dark(black, white)").as_deref(),
            Some("light-dark(black, white)")
        );
        // Modern syntax (Tailwind's `rgb(59 130 246 / .5)`).
        assert_eq!(
            ser("rgb(59 130 246 / .5)").as_deref(),
            Some("rgba(59, 130, 246, 0.5)")
        );
        assert_eq!(
            ser("hsl(120deg 100% 50% / 25%)").as_deref(),
            Some("rgba(0, 255, 0, 0.25)")
        );
        assert_eq!(ser("hwb(120 0% 0%)").as_deref(), Some("rgb(0, 255, 0)"));
        assert_eq!(ser("rgb(none 255 0)").as_deref(), Some("rgb(0, 255, 0)"));
        assert_eq!(
            ser("hsl(0.5turn 100% 50%)").as_deref(),
            Some("rgb(0, 255, 255)")
        );
        assert_eq!(
            ser("rgb(calc(100 + 28) 0 0)").as_deref(),
            Some("rgb(128, 0, 0)")
        );
    }

    #[test]
    fn modern_functions_serialise_in_their_own_space() {
        assert_eq!(ser("lab(10% 20 30)").as_deref(), Some("lab(10 20 30)"));
        assert_eq!(
            ser("lab(110 20% 30 / 50%)").as_deref(),
            Some("lab(100 25 30 / 0.5)")
        );
        assert_eq!(
            ser("oklch(50% 0.2 120deg)").as_deref(),
            Some("oklch(0.5 0.2 120)")
        );
        assert_eq!(
            ser("oklch(0.5 -1 none)").as_deref(),
            Some("oklch(0.5 0 none)")
        );
        assert_eq!(
            ser("color(srgb 0.1 20% 0.3)").as_deref(),
            Some("color(srgb 0.1 0.2 0.3)")
        );
        assert_eq!(
            ser("color(xyz 1 1 1 / none)").as_deref(),
            Some("color(xyz-d65 1 1 1 / none)")
        );
    }

    #[test]
    fn invalid_colours_are_rejected() {
        for s in [
            "",
            "4",
            "top",
            "current-Color",
            "blac\u{212A}",
            "#12",
            "#fffffg",
            "rgb",
            "rgb(1)",
            "rgb(none, none, none)",
            "rgb(10%, 50%, 0)",
            "rgb(0, 0 0)",
            "rgb(0 0, 0)",
            "rgb(,0, 0, 0)",
            "rgb(0, 0, 0,)",
            "rgb(0, 0, 0deg)",
            "rgb(257, 0, 5 / 0)",
            "rgb(0 0 0 / alpha)",
            "hsl(10, 50%, 0)",
            "hsl(50%, 50%, 0%)",
            "hsl(0, 50, 30%)",
            "hsl(calc(0.56turn * -0.43turn), 47%, 4884.6%)",
            "hwb(90, 50%, 50%)",
            "hwba(120 30% 50%)",
            "lab(0% 0 0deg)",
            "lab(0% 0 0 1)",
            "lch(20% 10 10deg 10)",
            "color(lab 20% 0 10 / 50%)",
            "color(srgb 0 0 0 0)",
            "color(srgb 1 1 1 / 1 x)",
            "color(displayp3 1 1 1)",
            "srgb(0 0 0)",
            "color-layers(red, blue)",
            "alpha(from red / 0.5)",
            "rgb(from rebeccapurple r 10deg 10)",
            "rgb(from rebeccapurple calc(r + 1%) g b)",
            "hsl(from rebeccapurple 10% s l)",
            "hsl(from rebeccapurple calc(h + 1deg) s l)",
            "lch(from lch(.7 45 30) l c 10%)",
            "color(from color(srgb 0.7 0.5 0.3) srgb x g b)",
            "rgb(from rebeccapurple, r, g, b)",
            "color-mix(in hsl, red -10%, blue)",
            "color-mix(in hsl, red 150%, blue)",
            "color-mix(in hsl hue, red, blue)",
            "color-mix(in lab longer hue, red, blue)",
            "color-mix(in srgb, red blue)",
            "color-mix(red, blue, in srgb)",
            "color-mix(in srgb, red, blue blue)",
            "red blue",
        ] {
            assert_eq!(ser(s), None, "{s:?} should be invalid");
        }
        for s in [
            "rgb(from rebeccapurple r g b)",
            "hsl(from red calc(h + 10) s l / alpha)",
            "color(from red xyz x y z)",
            "color-mix(in oklch longer hue, red 30%, blue)",
            "color-mix(red, blue)",
            "color-mix(in srgb, red)",
        ] {
            assert!(ser(s).is_some(), "{s:?} should be valid");
        }
    }

    #[test]
    fn modern_syntax_paints_and_legacy_paint_is_unchanged() {
        let rgba = |r, g, b, a| Some(Rgba { r, g, b, a });
        assert_eq!(parse_color("rgb(59 130 246 / .5)"), rgba(59, 130, 246, 128));
        assert_eq!(parse_rgb("59 130 246 / 50%"), rgba(59, 130, 246, 128));
        assert_eq!(parse_hsl("120 100% 50%"), rgba(0, 255, 0, 255));
        assert_eq!(parse_color("color(xyz-d65 0 0 0)"), rgba(0, 0, 0, 255));
        assert_eq!(
            parse_modern_color(ModernSpace::Oklab, "none 0 0"),
            rgba(0, 0, 0, 255)
        );
        // E121-M3: legacy rgb() does not mix numbers and percentages.
        assert_eq!(parse_rgb("10%, 20, 30%"), None);
        assert_eq!(
            serialize_rgba(Rgba {
                r: 1,
                g: 2,
                b: 3,
                a: 128
            }),
            "rgba(1, 2, 3, 0.5)"
        );
        assert_eq!(
            serialize_rgba(Rgba {
                r: 1,
                g: 2,
                b: 3,
                a: 1
            }),
            "rgba(1, 2, 3, 0.004)"
        );
    }
}
