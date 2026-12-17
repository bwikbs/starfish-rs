//! E100-M1/M2: an SVG `<filter>` as a graph of primitives.
//!
//! [`FilterGraph::build`] reads a `<filter>` element's primitive children in
//! document order, with their `in` / `in2` / `result` wiring, their
//! parameters (user units) and subregion attributes. [`resolve`] places the
//! graph on one element: the filter region and every primitive subregion in
//! device pixels (`filterUnits` / `primitiveUnits`), lengths scaled to device
//! pixels. The painter brackets the element with `PaintCmd::PushSvgFilter`;
//! on pop the rasterizer calls [`apply`], which evaluates the graph on the
//! element's offscreen layer (premultiplied f32 RGBA over the filter region,
//! `color-interpolation-filters` honoured per primitive) and returns the
//! output that replaces the element's painting.

use std::collections::HashMap;

use crate::display::{svg_style_prop, transformed_bounds, PaintCmd};
use crate::image_store::ImageStore;
use starfish_dom::{Document, NodeId};
use starfish_layout::Rect;
use starfish_style::{BlendMode, Rgba};
use tiny_skia::Pixmap;

/// Where a primitive reads its input from (`in` / `in2`).
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum FilterInput {
    /// The previous primitive's result, or `SourceGraphic` for the first one
    /// (no `in` attribute).
    Previous,
    SourceGraphic,
    SourceAlpha,
    /// `BackgroundImage`, `FillPaint`, … — unsupported keywords (transparent).
    Other(String),
    /// A named `result` of an earlier primitive.
    Result(String),
}

/// `edgeMode`: what a kernel reads past the input's edge.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum Edge {
    None,
    Duplicate,
    Wrap,
}

/// One `feFuncX` of `feComponentTransfer` (`None` = identity).
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Transfer {
    Identity,
    Table(Vec<f32>),
    Discrete(Vec<f32>),
    Linear {
        slope: f32,
        intercept: f32,
    },
    Gamma {
        amplitude: f32,
        exponent: f32,
        offset: f32,
    },
}

/// `feComposite operator`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum CompositeOp {
    Over,
    In,
    Out,
    Atop,
    Xor,
    Lighter,
    Arithmetic([f32; 4]),
}

/// A light source of `feDiffuseLighting` / `feSpecularLighting`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum Light {
    /// `feDistantLight`: the unit vector towards the light.
    Distant([f32; 3]),
    /// `fePointLight` at a position.
    Point([f32; 3]),
    /// `feSpotLight`: position, the point it aims at, `specularExponent`,
    /// `cos(limitingConeAngle)` (`None` = no cone).
    Spot {
        at: [f32; 3],
        to: [f32; 3],
        exponent: f32,
        cone: Option<f32>,
    },
}

/// A primitive and its parameters (user units from `build`, device px after
/// `resolve`).
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum PrimitiveKind {
    /// `feGaussianBlur stdDeviation="x [y]" edgeMode`.
    GaussianBlur { std_dev: (f32, f32), edge: Edge },
    /// `feOffset dx dy`.
    Offset { dx: f32, dy: f32 },
    /// `feFlood`: straight sRGB `flood-color` × `flood-opacity` (0..1).
    Flood { color: [f32; 4] },
    /// `feColorMatrix`: the 4×5 matrix every `type` reduces to.
    ColorMatrix(Box<[f32; 20]>),
    /// `feComponentTransfer`: `feFuncR`, `feFuncG`, `feFuncB`, `feFuncA`.
    ComponentTransfer(Box<[Transfer; 4]>),
    /// `feBlend mode`.
    Blend(BlendMode),
    /// `feComposite operator`.
    Composite(CompositeOp),
    /// `feMerge`: the inputs are its `feMergeNode`s.
    Merge,
    /// `feMorphology operator radius`.
    Morphology { dilate: bool, radius: (f32, f32) },
    /// `feDropShadow dx dy stdDeviation flood-color flood-opacity`.
    DropShadow {
        dx: f32,
        dy: f32,
        std_dev: (f32, f32),
        color: [f32; 4],
    },
    /// `feTurbulence`. `tile` is the primitive subregion in user space (for
    /// `stitchTiles`), filled by `resolve`.
    Turbulence {
        fractal: bool,
        freq: (f32, f32),
        octaves: u32,
        seed: i64,
        stitch: bool,
        tile: [f32; 4],
    },
    /// `feDisplacementMap scale xChannelSelector yChannelSelector`.
    DisplacementMap {
        scale: (f32, f32),
        x: usize,
        y: usize,
    },
    /// `feImage href`; `cmds` (filled by `resolve`) paint it in page space.
    Image { href: String, cmds: Vec<PaintCmd> },
    /// `feTile`.
    Tile,
    /// `feConvolveMatrix`.
    ConvolveMatrix {
        order: (usize, usize),
        kernel: Vec<f32>,
        divisor: f32,
        bias: f32,
        target: (usize, usize),
        edge: Edge,
        preserve_alpha: bool,
    },
    /// `feDiffuseLighting` (`specular: None`) / `feSpecularLighting`
    /// (`Some((specularConstant, specularExponent))`).
    Lighting {
        surface_scale: f32,
        constant: f32,
        specular: Option<f32>,
        color: [f32; 3],
        light: Option<Light>,
    },
    /// Any other primitive, by tag name: passes its input through.
    Other(String),
}

/// One `fe*` child of a `<filter>`.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct FilterPrimitive {
    pub kind: PrimitiveKind,
    /// `in`, then `in2` for the two-input primitives (`feMergeNode`s for
    /// `feMerge`).
    pub inputs: Vec<FilterInput>,
    /// `result`.
    pub result: Option<String>,
    /// The `x` / `y` / `width` / `height` attributes as written (resolved
    /// against `primitiveUnits` by `resolve`).
    pub subregion: [Option<String>; 4],
    /// `color-interpolation-filters` is `linearRGB` (the default).
    pub linear: bool,
    /// The primitive subregion in device px (set by `resolve`).
    pub area: Rect,
}

/// A `<filter>`'s primitives in document order.
#[derive(Debug, Clone, PartialEq, Default)]
pub(crate) struct FilterGraph {
    pub primitives: Vec<FilterPrimitive>,
}

/// E100-M2: a `<filter>` placed on one element (see [`resolve`]).
#[derive(Debug, Clone, PartialEq)]
pub struct SvgFilter {
    /// The filter region in device px.
    pub(crate) region: Rect,
    /// Device → user space (feTurbulence samples user space).
    pub(crate) to_user: [f32; 6],
    pub(crate) graph: FilterGraph,
    /// The source may hold `:visited` link colors: `SourceGraphic` /
    /// `SourceAlpha` are tainted (spec "tainted filter primitives").
    pub(crate) tainted: bool,
}

impl FilterGraph {
    /// The primitives of the `<filter>` element `filter`.
    pub(crate) fn build(doc: &Document, filter: NodeId) -> FilterGraph {
        let filter_linear = linear_of(doc, filter).unwrap_or(true);
        let primitives = doc
            .children(filter)
            .into_iter()
            .filter_map(|c| {
                let tag = doc.tag_name(c)?;
                if !tag.starts_with("fe") {
                    return None;
                }
                let kind = kind_of(doc, c, tag);
                let attr = |n: &str| doc.get_attribute(c, n).map(str::to_string);
                let inputs = if tag == "feMerge" {
                    doc.children(c)
                        .into_iter()
                        .filter(|&n| doc.tag_name(n) == Some("feMergeNode"))
                        .map(|n| {
                            doc.get_attribute(n, "in")
                                .map_or(FilterInput::Previous, |v| input(v.trim()))
                        })
                        .collect()
                } else {
                    let one = |n: &str| attr(n).map_or(FilterInput::Previous, |v| input(v.trim()));
                    match attr("in2") {
                        Some(_) => vec![one("in"), one("in2")],
                        None => vec![one("in")],
                    }
                };
                Some(FilterPrimitive {
                    kind,
                    inputs,
                    result: attr("result").filter(|r| !r.trim().is_empty()),
                    subregion: ["x", "y", "width", "height"].map(attr),
                    linear: linear_of(doc, c).unwrap_or(filter_linear),
                    area: Rect::default(),
                })
            })
            .collect();
        FilterGraph { primitives }
    }
}

/// `color-interpolation-filters` on `id` (attribute or `style`): `Some(true)`
/// for `linearRGB`, `Some(false)` for `sRGB`, `None` to inherit.
// shortcut: stylesheet rules for `color-interpolation-filters` are not seen,
// only the attribute / inline style; read the styled tree if pages need it.
fn linear_of(doc: &Document, id: NodeId) -> Option<bool> {
    let v = prop(doc, id, "color-interpolation-filters")?;
    match v.trim() {
        v if v.eq_ignore_ascii_case("sRGB") => Some(false),
        v if v.eq_ignore_ascii_case("linearRGB") => Some(true),
        _ => None,
    }
}

/// A presentation property: inline `style` first, then the attribute.
fn prop(doc: &Document, id: NodeId, name: &str) -> Option<String> {
    svg_style_prop(doc.get_attribute(id, "style"), name)
        .or_else(|| doc.get_attribute(id, name).map(str::to_string))
}

/// Whitespace / comma separated numbers.
fn numbers(s: &str) -> Vec<f32> {
    s.split(|c: char| c.is_whitespace() || c == ',')
        .filter(|p| !p.is_empty())
        .filter_map(number)
        .collect()
}

/// One or two numbers (`"3"` → (3, 3), `"3 1"` → (3, 1)).
fn pair(s: Option<&str>, default: f32) -> (f32, f32) {
    let v = s.map(numbers).unwrap_or_default();
    let x = v.first().copied().unwrap_or(default);
    (x, v.get(1).copied().unwrap_or(x))
}

/// A color property (`flood-color`, `lighting-color`) × an opacity property,
/// straight sRGB 0..1.
fn color_prop(
    doc: &Document,
    id: NodeId,
    color: &str,
    opacity: Option<&str>,
    default: Rgba,
) -> [f32; 4] {
    let c = prop(doc, id, color)
        .and_then(|v| {
            let v = v.trim();
            if v.eq_ignore_ascii_case("currentColor") {
                // shortcut: `currentColor` is black here (the painter's color is
                // not threaded into the build); pass it in if pages use it.
                Some(default)
            } else {
                starfish_css::parse_color(v)
            }
        })
        .unwrap_or(default);
    let o = opacity
        .and_then(|n| prop(doc, id, n))
        .and_then(|v| {
            let v = v.trim();
            match v.strip_suffix('%') {
                Some(p) => number(p).map(|p| p / 100.0),
                None => number(v),
            }
        })
        .unwrap_or(1.0)
        .clamp(0.0, 1.0);
    [
        c.r as f32 / 255.0,
        c.g as f32 / 255.0,
        c.b as f32 / 255.0,
        c.a as f32 / 255.0 * o,
    ]
}

const BLACK: Rgba = Rgba {
    r: 0,
    g: 0,
    b: 0,
    a: 255,
};
const WHITE: Rgba = Rgba {
    r: 255,
    g: 255,
    b: 255,
    a: 255,
};

/// The parameters of primitive `c` (tag `tag`), in user units.
fn kind_of(doc: &Document, c: NodeId, tag: &str) -> PrimitiveKind {
    let attr = |n: &str| doc.get_attribute(c, n);
    let num = |n: &str, d: f32| attr(n).and_then(number).unwrap_or(d);
    let edge = |d: Edge| match attr("edgeMode").map(str::trim) {
        Some("none") => Edge::None,
        Some("duplicate") => Edge::Duplicate,
        Some("wrap") => Edge::Wrap,
        _ => d,
    };
    match tag {
        "feGaussianBlur" => PrimitiveKind::GaussianBlur {
            std_dev: pair(attr("stdDeviation"), 0.0),
            edge: edge(Edge::None),
        },
        "feOffset" => PrimitiveKind::Offset {
            dx: num("dx", 0.0),
            dy: num("dy", 0.0),
        },
        "feFlood" => PrimitiveKind::Flood {
            color: color_prop(doc, c, "flood-color", Some("flood-opacity"), BLACK),
        },
        "feDropShadow" => PrimitiveKind::DropShadow {
            dx: num("dx", 2.0),
            dy: num("dy", 2.0),
            std_dev: pair(attr("stdDeviation"), 2.0),
            color: color_prop(doc, c, "flood-color", Some("flood-opacity"), BLACK),
        },
        "feColorMatrix" => PrimitiveKind::ColorMatrix(Box::new(color_matrix(
            attr("type").map(str::trim).unwrap_or("matrix"),
            attr("values").map(numbers),
        ))),
        "feComponentTransfer" => {
            let mut funcs = [
                Transfer::Identity,
                Transfer::Identity,
                Transfer::Identity,
                Transfer::Identity,
            ];
            for f in doc.children(c) {
                let i = match doc.tag_name(f) {
                    Some("feFuncR") => 0,
                    Some("feFuncG") => 1,
                    Some("feFuncB") => 2,
                    Some("feFuncA") => 3,
                    _ => continue,
                };
                let a = |n: &str, d: f32| doc.get_attribute(f, n).and_then(number).unwrap_or(d);
                let table = doc
                    .get_attribute(f, "tableValues")
                    .map(numbers)
                    .unwrap_or_default();
                funcs[i] = match doc.get_attribute(f, "type").map(str::trim) {
                    Some("table") if !table.is_empty() => Transfer::Table(table),
                    Some("discrete") if !table.is_empty() => Transfer::Discrete(table),
                    Some("linear") => Transfer::Linear {
                        slope: a("slope", 1.0),
                        intercept: a("intercept", 0.0),
                    },
                    Some("gamma") => Transfer::Gamma {
                        amplitude: a("amplitude", 1.0),
                        exponent: a("exponent", 1.0),
                        offset: a("offset", 0.0),
                    },
                    _ => Transfer::Identity,
                };
            }
            PrimitiveKind::ComponentTransfer(Box::new(funcs))
        }
        "feBlend" => PrimitiveKind::Blend(blend_mode(attr("mode").unwrap_or("normal"))),
        "feComposite" => PrimitiveKind::Composite(match attr("operator").map(str::trim) {
            Some("in") => CompositeOp::In,
            Some("out") => CompositeOp::Out,
            Some("atop") => CompositeOp::Atop,
            Some("xor") => CompositeOp::Xor,
            Some("lighter") => CompositeOp::Lighter,
            Some("arithmetic") => CompositeOp::Arithmetic([
                num("k1", 0.0),
                num("k2", 0.0),
                num("k3", 0.0),
                num("k4", 0.0),
            ]),
            _ => CompositeOp::Over,
        }),
        "feMerge" => PrimitiveKind::Merge,
        "feMorphology" => PrimitiveKind::Morphology {
            dilate: attr("operator").map(str::trim) == Some("dilate"),
            radius: pair(attr("radius"), 0.0),
        },
        "feTurbulence" => PrimitiveKind::Turbulence {
            fractal: attr("type").map(str::trim) == Some("fractalNoise"),
            freq: pair(attr("baseFrequency"), 0.0),
            octaves: num("numOctaves", 1.0).max(0.0) as u32,
            seed: num("seed", 0.0).trunc() as i64,
            stitch: attr("stitchTiles").map(str::trim) == Some("stitch"),
            tile: [0.0; 4],
        },
        "feDisplacementMap" => {
            let chan = |n: &str| match attr(n).map(str::trim) {
                Some("R") => 0,
                Some("G") => 1,
                Some("B") => 2,
                _ => 3,
            };
            let s = num("scale", 0.0);
            PrimitiveKind::DisplacementMap {
                scale: (s, s),
                x: chan("xChannelSelector"),
                y: chan("yChannelSelector"),
            }
        }
        "feImage" => PrimitiveKind::Image {
            href: attr("href")
                .or_else(|| attr("xlink:href"))
                .unwrap_or("")
                .trim()
                .to_string(),
            cmds: Vec::new(),
        },
        "feTile" => PrimitiveKind::Tile,
        "feConvolveMatrix" => convolve_of(doc, c),
        "feDiffuseLighting" | "feSpecularLighting" => {
            let light = doc.children(c).into_iter().find_map(|l| {
                let a = |n: &str, d: f32| doc.get_attribute(l, n).and_then(number).unwrap_or(d);
                match doc.tag_name(l)? {
                    "feDistantLight" => {
                        let (az, el) = (
                            a("azimuth", 0.0).to_radians(),
                            a("elevation", 0.0).to_radians(),
                        );
                        Some(Light::Distant([
                            az.cos() * el.cos(),
                            az.sin() * el.cos(),
                            el.sin(),
                        ]))
                    }
                    "fePointLight" => Some(Light::Point([a("x", 0.0), a("y", 0.0), a("z", 0.0)])),
                    "feSpotLight" => Some(Light::Spot {
                        at: [a("x", 0.0), a("y", 0.0), a("z", 0.0)],
                        to: [
                            a("pointsAtX", 0.0),
                            a("pointsAtY", 0.0),
                            a("pointsAtZ", 0.0),
                        ],
                        exponent: a("specularExponent", 1.0),
                        cone: doc
                            .get_attribute(l, "limitingConeAngle")
                            .and_then(number)
                            .map(|d| d.abs().min(90.0).to_radians().cos()),
                    }),
                    _ => None,
                }
            });
            let col = color_prop(doc, c, "lighting-color", None, WHITE);
            let specular = (tag == "feSpecularLighting")
                .then(|| num("specularExponent", 1.0).clamp(1.0, 128.0));
            let constant = if specular.is_some() {
                num("specularConstant", 1.0)
            } else {
                num("diffuseConstant", 1.0)
            };
            PrimitiveKind::Lighting {
                surface_scale: num("surfaceScale", 1.0),
                constant,
                specular,
                color: [col[0], col[1], col[2]],
                light,
            }
        }
        other => PrimitiveKind::Other(other.to_string()),
    }
}

/// `feConvolveMatrix`'s parameters; a malformed kernel passes the input
/// through (spec).
fn convolve_of(doc: &Document, c: NodeId) -> PrimitiveKind {
    let attr = |n: &str| doc.get_attribute(c, n);
    let (ox, oy) = pair(attr("order"), 3.0);
    let kernel = attr("kernelMatrix").map(numbers).unwrap_or_default();
    let (ox, oy) = (ox as i64, oy as i64);
    if ox < 1 || oy < 1 || kernel.len() as i64 != ox * oy {
        return PrimitiveKind::Other("feConvolveMatrix".into());
    }
    let (ox, oy) = (ox as usize, oy as usize);
    let sum: f32 = kernel.iter().sum();
    let divisor = attr("divisor")
        .and_then(number)
        .filter(|d| *d != 0.0)
        .unwrap_or(if sum == 0.0 { 1.0 } else { sum });
    let target = |n: &str, o: usize| match attr(n).and_then(number) {
        Some(t) if t >= 0.0 && (t as usize) < o => Some(t as usize),
        Some(_) => None,
        None => Some(o / 2),
    };
    let (Some(tx), Some(ty)) = (target("targetX", ox), target("targetY", oy)) else {
        return PrimitiveKind::Other("feConvolveMatrix".into());
    };
    PrimitiveKind::ConvolveMatrix {
        order: (ox, oy),
        kernel,
        divisor,
        bias: attr("bias").and_then(number).unwrap_or(0.0),
        target: (tx, ty),
        edge: match attr("edgeMode").map(str::trim) {
            Some("none") => Edge::None,
            Some("wrap") => Edge::Wrap,
            _ => Edge::Duplicate,
        },
        preserve_alpha: attr("preserveAlpha").map(str::trim) == Some("true"),
    }
}

/// The 4×5 matrix of an `feColorMatrix type values`.
fn color_matrix(ty: &str, values: Option<Vec<f32>>) -> [f32; 20] {
    let mut m = [0.0; 20];
    for i in 0..4 {
        m[i * 5 + i] = 1.0;
    }
    match ty {
        "saturate" => {
            let s = values
                .and_then(|v| v.first().copied())
                .unwrap_or(1.0)
                .max(0.0);
            let rows = [
                [0.213 + 0.787 * s, 0.715 - 0.715 * s, 0.072 - 0.072 * s],
                [0.213 - 0.213 * s, 0.715 + 0.285 * s, 0.072 - 0.072 * s],
                [0.213 - 0.213 * s, 0.715 - 0.715 * s, 0.072 + 0.928 * s],
            ];
            for (r, row) in rows.iter().enumerate() {
                m[r * 5..r * 5 + 3].copy_from_slice(row);
            }
        }
        "hueRotate" => {
            let a = values
                .and_then(|v| v.first().copied())
                .unwrap_or(0.0)
                .to_radians();
            let (c, s) = (a.cos(), a.sin());
            let rows = [
                [
                    0.213 + c * 0.787 - s * 0.213,
                    0.715 - c * 0.715 - s * 0.715,
                    0.072 - c * 0.072 + s * 0.928,
                ],
                [
                    0.213 - c * 0.213 + s * 0.143,
                    0.715 + c * 0.285 + s * 0.140,
                    0.072 - c * 0.072 - s * 0.283,
                ],
                [
                    0.213 - c * 0.213 - s * 0.787,
                    0.715 - c * 0.715 + s * 0.715,
                    0.072 + c * 0.928 + s * 0.072,
                ],
            ];
            for (r, row) in rows.iter().enumerate() {
                m[r * 5..r * 5 + 3].copy_from_slice(row);
            }
        }
        "luminanceToAlpha" => {
            m = [0.0; 20];
            m[15..18].copy_from_slice(&[0.2125, 0.7154, 0.0721]);
        }
        _ => {
            if let Some(v) = values.filter(|v| v.len() == 20) {
                m.copy_from_slice(&v);
            }
        }
    }
    m
}

/// A blend-mode keyword (`normal` for anything else).
fn blend_mode(s: &str) -> BlendMode {
    match s.trim() {
        "multiply" => BlendMode::Multiply,
        "screen" => BlendMode::Screen,
        "overlay" => BlendMode::Overlay,
        "darken" => BlendMode::Darken,
        "lighten" => BlendMode::Lighten,
        "color-dodge" => BlendMode::ColorDodge,
        "color-burn" => BlendMode::ColorBurn,
        "hard-light" => BlendMode::HardLight,
        "soft-light" => BlendMode::SoftLight,
        "difference" => BlendMode::Difference,
        "exclusion" => BlendMode::Exclusion,
        "hue" => BlendMode::Hue,
        "saturation" => BlendMode::Saturation,
        "color" => BlendMode::Color,
        "luminosity" => BlendMode::Luminosity,
        _ => BlendMode::Normal,
    }
}

fn input(v: &str) -> FilterInput {
    match v {
        "SourceGraphic" => FilterInput::SourceGraphic,
        "SourceAlpha" => FilterInput::SourceAlpha,
        "BackgroundImage" | "BackgroundAlpha" | "FillPaint" | "StrokePaint" => {
            FilterInput::Other(v.to_string())
        }
        name => FilterInput::Result(name.to_string()),
    }
}

/// A plain number (`3`, `2.5`, `3px` tolerated).
fn number(s: &str) -> Option<f32> {
    s.trim()
        .trim_end_matches("px")
        .parse::<f32>()
        .ok()
        .filter(|v| v.is_finite())
}

// --- resolve: the graph placed on one element ---

/// The element a filter applies to.
pub(crate) struct Target {
    /// Its user-space bounding box (`objectBoundingBox` units).
    pub bbox: Rect,
    /// User space → device px.
    pub m: [f32; 6],
    /// The user-space viewport (`userSpaceOnUse` percentages).
    pub viewport: (f32, f32),
}

/// The user-space viewport of SVG element `id`: the nearest `<svg>`'s
/// `viewBox` size, else its `width` / `height`.
// shortcut: an `<svg>` sized only by CSS falls back to 300×150; read its
// layout box if percentage filter regions on such SVGs look off.
pub(crate) fn viewport(doc: &Document, id: NodeId) -> (f32, f32) {
    let mut n = doc.parent(id);
    while let Some(p) = n {
        if doc.tag_name(p) == Some("svg") {
            let vb = doc
                .get_attribute(p, "viewBox")
                .map(numbers)
                .unwrap_or_default();
            if vb.len() == 4 && vb[2] > 0.0 && vb[3] > 0.0 {
                return (vb[2], vb[3]);
            }
            let dim = |a: &str, d: f32| doc.get_attribute(p, a).and_then(number).unwrap_or(d);
            return (dim("width", 300.0), dim("height", 150.0));
        }
        n = doc.parent(p);
    }
    (300.0, 150.0)
}

/// A length attribute: `(value, is_percentage)`.
fn length(v: Option<&String>) -> Option<(f32, bool)> {
    let v = v?.trim();
    match v.strip_suffix('%') {
        Some(p) => number(p).map(|p| (p / 100.0, true)),
        None => number(v).map(|n| (n, false)),
    }
}

/// `x y width height` written in `obb` (objectBoundingBox) or user units, with
/// per-field defaults (`None` = keep `fallback`'s field).
fn place(attrs: [Option<&String>; 4], obb: bool, t: &Target, fallback: [f32; 4]) -> [f32; 4] {
    let mut out = fallback;
    for (i, a) in attrs.iter().enumerate() {
        let Some((v, pct)) = length(*a) else { continue };
        let horiz = i % 2 == 0;
        out[i] = if obb {
            let (base, size) = if horiz {
                (t.bbox.x, t.bbox.width)
            } else {
                (t.bbox.y, t.bbox.height)
            };
            if i < 2 {
                base + v * size
            } else {
                v * size
            }
        } else if pct {
            v * if horiz { t.viewport.0 } else { t.viewport.1 }
        } else {
            v
        };
    }
    out
}

fn rect_of(r: [f32; 4]) -> Rect {
    Rect {
        x: r[0],
        y: r[1],
        width: r[2],
        height: r[3],
    }
}

fn union(a: [f32; 4], b: [f32; 4]) -> [f32; 4] {
    let (x0, y0) = (a[0].min(b[0]), a[1].min(b[1]));
    let (x1, y1) = (
        (a[0] + a[2]).max(b[0] + b[2]),
        (a[1] + a[3]).max(b[1] + b[3]),
    );
    [x0, y0, x1 - x0, y1 - y0]
}

fn meet(a: [f32; 4], b: [f32; 4]) -> [f32; 4] {
    let (x0, y0) = (a[0].max(b[0]), a[1].max(b[1]));
    let (x1, y1) = (
        (a[0] + a[2]).min(b[0] + b[2]),
        (a[1] + a[3]).min(b[1] + b[3]),
    );
    [x0, y0, (x1 - x0).max(0.0), (y1 - y0).max(0.0)]
}

/// E100-M2: place `<filter>` `filter` on target `t`. `None` when the element
/// must not render (an empty filter region, or an empty bounding box under
/// `objectBoundingBox` units). `element` paints an `feImage href="#id"`
/// reference in page space.
pub(crate) fn resolve(
    doc: &Document,
    filter: NodeId,
    t: &Target,
    images: &ImageStore,
    element: &mut dyn FnMut(NodeId) -> Vec<PaintCmd>,
) -> Option<SvgFilter> {
    let fa = |n: &str| doc.get_attribute(filter, n).map(str::to_string);
    let fu_obb = fa("filterUnits").as_deref().map(str::trim) != Some("userSpaceOnUse");
    let pu_obb = fa("primitiveUnits").as_deref().map(str::trim) == Some("objectBoundingBox");
    if (fu_obb || pu_obb) && (t.bbox.width <= 0.0 || t.bbox.height <= 0.0) {
        return None;
    }
    let defaults =
        [Some("-10%"), Some("-10%"), Some("120%"), Some("120%")].map(|d| d.map(str::to_string));
    let raw = ["x", "y", "width", "height"].map(fa);
    let attrs: [Option<&String>; 4] =
        std::array::from_fn(|i| raw[i].as_ref().or(defaults[i].as_ref()));
    let region = place(attrs, fu_obb, t, [0.0; 4]);
    if region[2] <= 0.0 || region[3] <= 0.0 {
        return None;
    }
    let mut graph = FilterGraph::build(doc, filter);
    // Length scales: user → device (`sx`, `sy`) and, for objectBoundingBox
    // primitive units, bbox fractions → user (`ux`, `uy`).
    let m = t.m;
    let (sx, sy) = (m[0].hypot(m[1]), m[2].hypot(m[3]));
    let (ux, uy) = if pu_obb {
        (t.bbox.width, t.bbox.height)
    } else {
        (1.0, 1.0)
    };
    let vec = |dx: f32, dy: f32| {
        (
            m[0] * dx * ux + m[2] * dy * uy,
            m[1] * dx * ux + m[3] * dy * uy,
        )
    };
    let point = |p: [f32; 3]| {
        [
            m[0] * p[0] + m[2] * p[1] + m[4],
            m[1] * p[0] + m[3] * p[1] + m[5],
            p[2] * (sx + sy) / 2.0,
        ]
    };
    let mut named: HashMap<String, [f32; 4]> = HashMap::new();
    let mut prev: Option<[f32; 4]> = None;
    for p in &mut graph.primitives {
        // Default subregion: the union of the inputs' subregions when every
        // input is an earlier result, else (and for feTile) the filter region.
        let mut def: Option<[f32; 4]> = None;
        let sourceless = matches!(
            p.kind,
            PrimitiveKind::Flood { .. }
                | PrimitiveKind::Turbulence { .. }
                | PrimitiveKind::Image { .. }
                | PrimitiveKind::Tile
        );
        let mut standard = sourceless || p.inputs.is_empty();
        for i in p.inputs.iter().filter(|_| !sourceless) {
            let s = match i {
                FilterInput::Previous => prev,
                FilterInput::Result(n) => named.get(n).copied().or(prev),
                _ => None,
            };
            match s {
                Some(s) => def = Some(def.map_or(s, |d| union(d, s))),
                None => standard = true,
            }
        }
        let def = if standard {
            region
        } else {
            def.unwrap_or(region)
        };
        let sub = meet(
            place(
                std::array::from_fn(|i| p.subregion[i].as_ref()),
                pu_obb,
                t,
                def,
            ),
            region,
        );
        p.area = transformed_bounds(m, rect_of(sub));
        if let Some(r) = &p.result {
            named.insert(r.clone(), sub);
        }
        prev = Some(sub);
        match &mut p.kind {
            PrimitiveKind::GaussianBlur { std_dev, .. } => {
                *std_dev = (std_dev.0 * ux * sx, std_dev.1 * uy * sy)
            }
            PrimitiveKind::Offset { dx, dy } => (*dx, *dy) = vec(*dx, *dy),
            PrimitiveKind::DropShadow {
                dx, dy, std_dev, ..
            } => {
                (*dx, *dy) = vec(*dx, *dy);
                *std_dev = (std_dev.0 * ux * sx, std_dev.1 * uy * sy);
            }
            PrimitiveKind::Morphology { radius, .. } => {
                *radius = (radius.0 * ux * sx, radius.1 * uy * sy)
            }
            PrimitiveKind::DisplacementMap { scale, .. } => {
                *scale = (scale.0 * ux * sx, scale.1 * uy * sy)
            }
            // shortcut: `baseFrequency` stays in user units under
            // objectBoundingBox primitive units; scale it by the bbox if needed.
            PrimitiveKind::Turbulence { tile, .. } => *tile = sub,
            PrimitiveKind::Lighting { light, .. } => {
                // shortcut: light positions are user units even under
                // objectBoundingBox primitive units.
                match light {
                    Some(Light::Point(at)) => *at = point(*at),
                    Some(Light::Spot { at, to, .. }) => {
                        *at = point(*at);
                        *to = point(*to);
                    }
                    _ => {}
                }
            }
            PrimitiveKind::Image { href, cmds } => {
                if let Some(id) = href.strip_prefix('#') {
                    // shortcut: an element reference paints in the filtered
                    // element's user space (no `x` / `y` shift); follow the spec's
                    // `use`-like placement if tests need it.
                    if let Some(n) = find_by_id(doc, id) {
                        *cmds = element(n);
                    }
                } else if let Some(img) = images.peek(href) {
                    *cmds = image_cmds(
                        href,
                        img.width as f32,
                        img.height as f32,
                        img.orientation,
                        sub,
                        m,
                    );
                }
            }
            _ => {}
        }
    }
    let to_user = tiny_skia::Transform::from_row(m[0], m[1], m[2], m[3], m[4], m[5])
        .invert()
        .map(|t| [t.sx, t.ky, t.kx, t.sy, t.tx, t.ty])
        .unwrap_or([1.0, 0.0, 0.0, 1.0, 0.0, 0.0]);
    Some(SvgFilter {
        region: transformed_bounds(m, rect_of(region)),
        to_user,
        graph,
        tainted: false,
    })
}

/// `feImage href` (a `iw × ih` raster, EXIF `orientation`) fitted
/// `xMidYMid meet` into the user-space subregion `sub`, painted through `m`.
// shortcut: `preserveAspectRatio` is always `xMidYMid meet`; parse it if pages
// use another value.
fn image_cmds(
    href: &str,
    iw: f32,
    ih: f32,
    orientation: u8,
    sub: [f32; 4],
    m: [f32; 6],
) -> Vec<PaintCmd> {
    if iw <= 0.0 || ih <= 0.0 {
        return Vec::new();
    }
    // Stored pixels → upright pixels (EXIF 2–8 flip and / or rotate).
    let (w, h) = (iw, ih);
    let orient = match orientation {
        2 => [-1.0, 0.0, 0.0, 1.0, w, 0.0],
        3 => [-1.0, 0.0, 0.0, -1.0, w, h],
        4 => [1.0, 0.0, 0.0, -1.0, 0.0, h],
        5 => [0.0, 1.0, 1.0, 0.0, 0.0, 0.0],
        6 => [0.0, 1.0, -1.0, 0.0, h, 0.0],
        7 => [0.0, -1.0, -1.0, 0.0, h, w],
        8 => [0.0, -1.0, 1.0, 0.0, 0.0, w],
        _ => [1.0, 0.0, 0.0, 1.0, 0.0, 0.0],
    };
    let (uw, uh) = if orientation >= 5 { (ih, iw) } else { (iw, ih) };
    let s = (sub[2] / uw).min(sub[3] / uh);
    let (dw, dh) = (uw * s, uh * s);
    let fit = [
        s,
        0.0,
        0.0,
        s,
        sub[0] + (sub[2] - dw) / 2.0,
        sub[1] + (sub[3] - dh) / 2.0,
    ];
    let t = [m, fit, orient]
        .iter()
        .map(|a| tiny_skia::Transform::from_row(a[0], a[1], a[2], a[3], a[4], a[5]))
        .reduce(|a, b| a.pre_concat(b))
        .unwrap_or_default();
    vec![
        PaintCmd::PushTransform {
            matrix: [t.sx, t.ky, t.kx, t.sy, t.tx, t.ty],
        },
        PaintCmd::ImageBlit {
            dest: Rect {
                x: 0.0,
                y: 0.0,
                width: iw,
                height: ih,
            },
            src: href.to_string(),
            src_crop: Rect {
                x: 0.0,
                y: 0.0,
                width: iw,
                height: ih,
            },
            smooth: true,
            blend: BlendMode::Normal,
        },
        PaintCmd::PopTransform,
    ]
}

/// The element whose `id` is `target`.
pub(crate) fn find_by_id(doc: &Document, target: &str) -> Option<NodeId> {
    (0..doc.node_count())
        .map(NodeId::from_index)
        .find(|&n| doc.tag_name(n).is_some() && doc.get_attribute(n, "id") == Some(target))
}

// --- apply: evaluate the graph on the element's layer ---

/// A premultiplied RGBA image over the filter region, in sRGB or linearRGB.
#[derive(Clone)]
struct Img {
    px: Vec<[f32; 4]>,
    linear: bool,
}

/// A pixel area `[x0, y0, x1, y1)` in region coordinates.
type Area = [usize; 4];

/// E100-M2: evaluate `f` on the element's `layer` (page-sized, premultiplied).
/// Returns the filter output and where it goes on the page, `None` when
/// nothing paints (an empty region, or a `<filter>` without primitives —
/// the element is transparent). `render` paints commands into a page-sized
/// transparent pixmap (`feImage`).
// shortcut: every primitive allocates a full-region f32 buffer and inputs
// are cloned (a 450×450 drop shadow ≈ 11 ms); work in place / skip
// transparent rows if filtered pages show up in profiles.
pub(crate) fn apply(
    f: &SvgFilter,
    layer: &Pixmap,
    render: &mut dyn FnMut(&[PaintCmd]) -> Option<Pixmap>,
) -> Option<(Pixmap, i32, i32)> {
    // E104-M5: a build without `svg-filters` makes no filter layer (the
    // display list gates it); this keeps the graph code out of that binary.
    if cfg!(not(feature = "svg-filters")) {
        return None;
    }
    let (lw, lh) = (layer.width() as i32, layer.height() as i32);
    let r = f.region;
    let to_px = |v: f32, lim: i32| (v as i64).clamp(0, lim as i64) as i32;
    let (x0, y0) = (to_px(r.x.floor(), lw), to_px(r.y.floor(), lh));
    let (x1, y1) = (
        to_px((r.x + r.width).ceil(), lw),
        to_px((r.y + r.height).ceil(), lh),
    );
    if x1 <= x0 || y1 <= y0 || f.graph.primitives.is_empty() {
        return None;
    }
    let (w, h) = ((x1 - x0) as usize, (y1 - y0) as usize);
    let g = Grid { w, h };
    let source = Img {
        px: read_pixmap(layer, x0, y0, w, h),
        linear: false,
    };
    let full: Area = [0, 0, w, h];
    let area_of = |rc: Rect| -> Area {
        let c = |v: f32, o: i32, lim: usize| {
            ((v.round() as i64 - o as i64).clamp(0, lim as i64)) as usize
        };
        [
            c(rc.x, x0, w),
            c(rc.y, y0, h),
            c(rc.x + rc.width, x0, w),
            c(rc.y + rc.height, y0, h),
        ]
    };
    let mut named: HashMap<&str, (Img, Area)> = HashMap::new();
    let mut prev: Option<(Img, Area)> = None;
    // Taint follows the wiring: a result is tainted when an input is.
    let mut named_taint: HashMap<&str, bool> = HashMap::new();
    let mut prev_taint = f.tainted;
    for p in &f.graph.primitives {
        let area = area_of(p.area);
        let taint_of = |i: usize| match p.inputs.get(i).unwrap_or(&FilterInput::Previous) {
            FilterInput::SourceGraphic | FilterInput::SourceAlpha => f.tainted,
            FilterInput::Other(_) => false,
            FilterInput::Result(n) => named_taint.get(n.as_str()).copied().unwrap_or(prev_taint),
            FilterInput::Previous => prev_taint,
        };
        let taint = match &p.kind {
            PrimitiveKind::Flood { .. } | PrimitiveKind::Turbulence { .. } => false,
            PrimitiveKind::Image { href, .. } => f.tainted && href.starts_with('#'),
            _ => (0..p.inputs.len().max(1)).any(taint_of),
        };
        let get = |i: usize| -> (Img, Area) {
            let which = p.inputs.get(i).unwrap_or(&FilterInput::Previous);
            let previous = || prev.clone().unwrap_or_else(|| (source.clone(), full));
            match which {
                FilterInput::SourceGraphic => (source.clone(), full),
                FilterInput::SourceAlpha => (alpha_only(&source), full),
                FilterInput::Other(_) => (g.blank(false), full),
                FilterInput::Result(n) => named.get(n.as_str()).cloned().unwrap_or_else(previous),
                FilterInput::Previous => previous(),
            }
        };
        let lin = p.linear;
        let mut out = match &p.kind {
            PrimitiveKind::GaussianBlur { std_dev, edge } => {
                let mut i = to_space(get(0).0, lin);
                g.blur(&mut i, *std_dev, *edge);
                i
            }
            PrimitiveKind::Offset { dx, dy } => {
                g.offset(&get(0).0, dx.round() as i64, dy.round() as i64)
            }
            PrimitiveKind::Flood { color } => {
                let c = premul(space_color(*color, lin));
                let mut i = g.blank(lin);
                i.px.iter_mut().for_each(|p| *p = c);
                i
            }
            PrimitiveKind::ColorMatrix(mx) => {
                let mut i = to_space(get(0).0, lin);
                per_pixel(&mut i, |c| {
                    let u = unpremul(c);
                    let row = |r: usize| {
                        (mx[r * 5] * u[0]
                            + mx[r * 5 + 1] * u[1]
                            + mx[r * 5 + 2] * u[2]
                            + mx[r * 5 + 3] * u[3]
                            + mx[r * 5 + 4])
                            .clamp(0.0, 1.0)
                    };
                    premul([row(0), row(1), row(2), row(3)])
                });
                i
            }
            PrimitiveKind::ComponentTransfer(funcs) => {
                let mut i = to_space(get(0).0, lin);
                per_pixel(&mut i, |c| {
                    let u = unpremul(c);
                    premul(std::array::from_fn(|k| transfer(&funcs[k], u[k])))
                });
                i
            }
            PrimitiveKind::Blend(mode) => {
                let (top, bottom) = (to_space(get(0).0, lin), to_space(get(1).0, lin));
                zip(top, &bottom, |s, b| blend(*mode, s, b))
            }
            PrimitiveKind::Composite(op) => {
                let (a, b) = (to_space(get(0).0, lin), to_space(get(1).0, lin));
                zip(a, &b, |a, b| composite(*op, a, b))
            }
            PrimitiveKind::Merge => {
                let mut acc = g.blank(lin);
                for k in 0..p.inputs.len() {
                    let top = to_space(get(k).0, lin);
                    acc = zip(top, &acc, over);
                }
                acc
            }
            PrimitiveKind::Morphology { dilate, radius } => {
                let mut i = to_space(get(0).0, lin);
                if radius.0 > 0.0 && radius.1 > 0.0 {
                    g.morph(
                        &mut i,
                        radius.0.round() as usize,
                        radius.1.round() as usize,
                        *dilate,
                    );
                }
                i
            }
            PrimitiveKind::DropShadow {
                dx,
                dy,
                std_dev,
                color,
            } => {
                let src = to_space(get(0).0, lin);
                let mut sh = src.clone();
                g.blur(&mut sh, *std_dev, Edge::None);
                let mut sh = g.offset(&sh, dx.round() as i64, dy.round() as i64);
                let c = space_color(*color, lin);
                per_pixel(&mut sh, |p| premul([c[0], c[1], c[2], c[3] * p[3]]));
                zip(src, &sh, over)
            }
            PrimitiveKind::Turbulence {
                fractal,
                freq,
                octaves,
                seed,
                stitch,
                tile,
            } => {
                let t = Turbulence::new(*seed);
                let mut i = g.blank(lin);
                let u = f.to_user;
                for y in area[1]..area[3] {
                    for x in area[0]..area[2] {
                        let (px, py) = ((x as i32 + x0) as f32, (y as i32 + y0) as f32);
                        let pt = [
                            (u[0] * px + u[2] * py + u[4]) as f64,
                            (u[1] * px + u[3] * py + u[5]) as f64,
                        ];
                        let c: [f32; 4] = std::array::from_fn(|ch| {
                            let v =
                                t.sum(ch, pt, *freq, *octaves, *fractal, stitch.then_some(*tile));
                            let v = if *fractal { (v + 1.0) / 2.0 } else { v };
                            (v as f32).clamp(0.0, 1.0)
                        });
                        i.px[y * w + x] = premul(c);
                    }
                }
                i
            }
            // A tainted map must not move pixels (it could read out
            // `:visited` colors): the input passes through.
            PrimitiveKind::DisplacementMap { .. } if taint_of(1) => get(0).0,
            PrimitiveKind::DisplacementMap {
                scale,
                x: xc,
                y: yc,
            } => {
                let src = get(0).0;
                let map = to_space(get(1).0, lin);
                let mut i = Img {
                    px: vec![[0.0; 4]; w * h],
                    linear: src.linear,
                };
                for y in area[1]..area[3] {
                    for x in area[0]..area[2] {
                        let m = unpremul(map.px[y * w + x]);
                        let sx = x as f32 + scale.0 * (m[*xc] - 0.5);
                        let sy = y as f32 + scale.1 * (m[*yc] - 0.5);
                        let (sx, sy) = (sx.round() as i64, sy.round() as i64);
                        if sx >= 0 && sy >= 0 && (sx as usize) < w && (sy as usize) < h {
                            i.px[y * w + x] = src.px[sy as usize * w + sx as usize];
                        }
                    }
                }
                i
            }
            PrimitiveKind::Image { cmds, .. } => {
                let mut i = g.blank(false);
                if !cmds.is_empty() {
                    if let Some(pm) = render(cmds) {
                        i.px = read_pixmap(&pm, x0, y0, w, h);
                    }
                }
                to_space(i, lin)
            }
            PrimitiveKind::Tile => {
                let (src, t) = get(0);
                let (tw, th) = (t[2].saturating_sub(t[0]), t[3].saturating_sub(t[1]));
                let mut i = Img {
                    px: vec![[0.0; 4]; w * h],
                    linear: src.linear,
                };
                if tw > 0 && th > 0 {
                    for y in area[1]..area[3] {
                        let sy = t[1] + (y as i64 - t[1] as i64).rem_euclid(th as i64) as usize;
                        for x in area[0]..area[2] {
                            let sx = t[0] + (x as i64 - t[0] as i64).rem_euclid(tw as i64) as usize;
                            i.px[y * w + x] = src.px[sy * w + sx];
                        }
                    }
                }
                i
            }
            PrimitiveKind::ConvolveMatrix {
                order,
                kernel,
                divisor,
                bias,
                target,
                edge,
                preserve_alpha,
            } => {
                let src = to_space(get(0).0, lin);
                g.convolve(
                    &src,
                    *order,
                    kernel,
                    *divisor,
                    *bias,
                    *target,
                    *edge,
                    *preserve_alpha,
                )
            }
            PrimitiveKind::Lighting {
                surface_scale,
                constant,
                specular,
                color,
                light,
            } => {
                let src = to_space(get(0).0, lin);
                let col = space_color([color[0], color[1], color[2], 1.0], lin);
                g.light(
                    &src,
                    *surface_scale,
                    *constant,
                    *specular,
                    [col[0], col[1], col[2]],
                    *light,
                    [x0, y0],
                )
            }
            // shortcut: unknown primitives pass their input through; implement
            // them when pages use them.
            PrimitiveKind::Other(_) => get(0).0,
        };
        clip_to(&mut out, g, area);
        if let Some(name) = &p.result {
            named.insert(name.as_str(), (out.clone(), area));
            named_taint.insert(name.as_str(), taint);
        }
        prev = Some((out, area));
        prev_taint = taint;
    }
    let out = to_space(prev?.0, false);
    let mut pm = Pixmap::new(w as u32, h as u32)?;
    for (d, s) in pm.data_mut().chunks_exact_mut(4).zip(&out.px) {
        let a = s[3].clamp(0.0, 1.0);
        for k in 0..4 {
            let v = if k == 3 { a } else { s[k].clamp(0.0, a) };
            d[k] = (v * 255.0).round() as u8;
        }
    }
    Some((pm, x0, y0))
}

/// The region's `w × h` grid.
#[derive(Clone, Copy)]
struct Grid {
    w: usize,
    h: usize,
}

fn read_pixmap(pm: &Pixmap, x0: i32, y0: i32, w: usize, h: usize) -> Vec<[f32; 4]> {
    let pw = pm.width() as usize;
    let data = pm.data();
    let mut px = vec![[0.0; 4]; w * h];
    for y in 0..h {
        let row = (y0 as usize + y) * pw + x0 as usize;
        for x in 0..w {
            let i = (row + x) * 4;
            px[y * w + x] = std::array::from_fn(|k| data[i + k] as f32 / 255.0);
        }
    }
    px
}

fn alpha_only(i: &Img) -> Img {
    Img {
        px: i.px.iter().map(|p| [0.0, 0.0, 0.0, p[3]]).collect(),
        linear: i.linear,
    }
}

fn clip_to(i: &mut Img, g: Grid, a: Area) {
    if a == [0, 0, g.w, g.h] {
        return;
    }
    for y in 0..g.h {
        for x in 0..g.w {
            if y < a[1] || y >= a[3] || x < a[0] || x >= a[2] {
                i.px[y * g.w + x] = [0.0; 4];
            }
        }
    }
}

fn per_pixel(i: &mut Img, f: impl Fn([f32; 4]) -> [f32; 4]) {
    for p in &mut i.px {
        *p = f(*p);
    }
}

/// `f(a[i], b[i])` into `a` (both in `a`'s color space).
fn zip(mut a: Img, b: &Img, f: impl Fn([f32; 4], [f32; 4]) -> [f32; 4]) -> Img {
    for (p, q) in a.px.iter_mut().zip(&b.px) {
        *p = f(*p, *q);
    }
    a
}

fn premul(c: [f32; 4]) -> [f32; 4] {
    [c[0] * c[3], c[1] * c[3], c[2] * c[3], c[3]]
}

fn unpremul(c: [f32; 4]) -> [f32; 4] {
    if c[3] <= 0.0 {
        return [0.0; 4];
    }
    let a = c[3];
    [
        (c[0] / a).min(1.0),
        (c[1] / a).min(1.0),
        (c[2] / a).min(1.0),
        a,
    ]
}

fn over(s: [f32; 4], b: [f32; 4]) -> [f32; 4] {
    std::array::from_fn(|k| s[k] + b[k] * (1.0 - s[3]))
}

// --- color spaces ---

fn srgb_to_linear(c: f32) -> f32 {
    if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

fn linear_to_srgb(c: f32) -> f32 {
    if c <= 0.003_130_8 {
        c * 12.92
    } else {
        1.055 * c.powf(1.0 / 2.4) - 0.055
    }
}

/// Lookup tables (sRGB → linear by 8-bit value, linear → sRGB by 1/4095
/// steps): conversion is per pixel and `powf` dominated the cost.
fn luts() -> &'static (Vec<f32>, Vec<f32>) {
    static L: std::sync::OnceLock<(Vec<f32>, Vec<f32>)> = std::sync::OnceLock::new();
    L.get_or_init(|| {
        (
            (0..256).map(|i| srgb_to_linear(i as f32 / 255.0)).collect(),
            (0..4096)
                .map(|i| linear_to_srgb(i as f32 / 4095.0))
                .collect(),
        )
    })
}

/// A straight color in sRGB converted to the operating space.
fn space_color(c: [f32; 4], linear: bool) -> [f32; 4] {
    if !linear {
        return c;
    }
    [
        srgb_to_linear(c[0]),
        srgb_to_linear(c[1]),
        srgb_to_linear(c[2]),
        c[3],
    ]
}

/// `i` in the `linear` (or sRGB) space.
fn to_space(mut i: Img, linear: bool) -> Img {
    if i.linear == linear {
        return i;
    }
    let (to_lin, to_srgb) = luts();
    for p in &mut i.px {
        if p[3] <= 0.0 {
            continue;
        }
        let u = unpremul(*p);
        let conv = |c: f32| {
            let c = c.clamp(0.0, 1.0);
            if linear {
                to_lin[(c * 255.0).round() as usize]
            } else {
                to_srgb[(c * 4095.0).round() as usize]
            }
        };
        *p = premul([conv(u[0]), conv(u[1]), conv(u[2]), u[3]]);
    }
    i.linear = linear;
    i
}

// --- per-pixel operators ---

fn transfer(f: &Transfer, c: f32) -> f32 {
    let v = match f {
        Transfer::Identity => c,
        Transfer::Table(t) => {
            let n = t.len() - 1;
            if n == 0 {
                t[0]
            } else {
                let k = ((c * n as f32).floor() as usize).min(n - 1);
                t[k] + (c - k as f32 / n as f32) * n as f32 * (t[k + 1] - t[k])
            }
        }
        Transfer::Discrete(t) => {
            let n = t.len();
            t[((c * n as f32).floor() as usize).min(n - 1)]
        }
        Transfer::Linear { slope, intercept } => slope * c + intercept,
        Transfer::Gamma {
            amplitude,
            exponent,
            offset,
        } => amplitude * c.powf(*exponent) + offset,
    };
    v.clamp(0.0, 1.0)
}

fn composite(op: CompositeOp, a: [f32; 4], b: [f32; 4]) -> [f32; 4] {
    let (aa, ab) = (a[3], b[3]);
    let r: [f32; 4] = match op {
        CompositeOp::Over => over(a, b),
        CompositeOp::In => a.map(|c| c * ab),
        CompositeOp::Out => a.map(|c| c * (1.0 - ab)),
        CompositeOp::Atop => std::array::from_fn(|k| a[k] * ab + b[k] * (1.0 - aa)),
        CompositeOp::Xor => std::array::from_fn(|k| a[k] * (1.0 - ab) + b[k] * (1.0 - aa)),
        CompositeOp::Lighter => std::array::from_fn(|k| a[k] + b[k]),
        CompositeOp::Arithmetic([k1, k2, k3, k4]) => {
            std::array::from_fn(|k| k1 * a[k] * b[k] + k2 * a[k] + k3 * b[k] + k4)
        }
    };
    let al = r[3].clamp(0.0, 1.0);
    [
        r[0].clamp(0.0, al),
        r[1].clamp(0.0, al),
        r[2].clamp(0.0, al),
        al,
    ]
}

/// `feBlend`: `s` (`in`) over `b` (`in2`) through `mode`, premultiplied.
fn blend(mode: BlendMode, s: [f32; 4], b: [f32; 4]) -> [f32; 4] {
    let (sa, ba) = (s[3], b[3]);
    let (cs, cb) = (unpremul(s), unpremul(b));
    let mixed: [f32; 3] = match mode {
        BlendMode::Hue | BlendMode::Saturation | BlendMode::Color | BlendMode::Luminosity => {
            let (cs3, cb3) = ([cs[0], cs[1], cs[2]], [cb[0], cb[1], cb[2]]);
            match mode {
                BlendMode::Hue => set_lum(set_sat(cs3, sat(cb3)), lum(cb3)),
                BlendMode::Saturation => set_lum(set_sat(cb3, sat(cs3)), lum(cb3)),
                BlendMode::Color => set_lum(cs3, lum(cb3)),
                _ => set_lum(cb3, lum(cs3)),
            }
        }
        _ => std::array::from_fn(|k| blend_channel(mode, cb[k], cs[k])),
    };
    let mut out = [0.0; 4];
    for k in 0..3 {
        out[k] = (1.0 - ba) * s[k] + (1.0 - sa) * b[k] + sa * ba * mixed[k];
    }
    out[3] = sa + ba - sa * ba;
    out
}

fn blend_channel(mode: BlendMode, cb: f32, cs: f32) -> f32 {
    let multiply = |a: f32, b: f32| a * b;
    let screen = |a: f32, b: f32| a + b - a * b;
    let hard = |cb: f32, cs: f32| {
        if cs <= 0.5 {
            multiply(cb, 2.0 * cs)
        } else {
            screen(cb, 2.0 * cs - 1.0)
        }
    };
    match mode {
        BlendMode::Multiply => multiply(cb, cs),
        BlendMode::Screen => screen(cb, cs),
        BlendMode::Overlay => hard(cs, cb),
        BlendMode::Darken => cb.min(cs),
        BlendMode::Lighten => cb.max(cs),
        BlendMode::ColorDodge => {
            if cb == 0.0 {
                0.0
            } else if cs >= 1.0 {
                1.0
            } else {
                (cb / (1.0 - cs)).min(1.0)
            }
        }
        BlendMode::ColorBurn => {
            if cb >= 1.0 {
                1.0
            } else if cs <= 0.0 {
                0.0
            } else {
                1.0 - ((1.0 - cb) / cs).min(1.0)
            }
        }
        BlendMode::HardLight => hard(cb, cs),
        BlendMode::SoftLight => {
            if cs <= 0.5 {
                cb - (1.0 - 2.0 * cs) * cb * (1.0 - cb)
            } else {
                let d = if cb <= 0.25 {
                    ((16.0 * cb - 12.0) * cb + 4.0) * cb
                } else {
                    cb.sqrt()
                };
                cb + (2.0 * cs - 1.0) * (d - cb)
            }
        }
        BlendMode::Difference => (cb - cs).abs(),
        BlendMode::Exclusion => cb + cs - 2.0 * cb * cs,
        _ => cs,
    }
}

fn lum(c: [f32; 3]) -> f32 {
    0.3 * c[0] + 0.59 * c[1] + 0.11 * c[2]
}

fn set_lum(c: [f32; 3], l: f32) -> [f32; 3] {
    let d = l - lum(c);
    let c = c.map(|v| v + d);
    let l = lum(c);
    let (n, x) = (c[0].min(c[1]).min(c[2]), c[0].max(c[1]).max(c[2]));
    c.map(|v| {
        let mut v = v;
        if n < 0.0 && l - n != 0.0 {
            v = l + (v - l) * l / (l - n);
        }
        if x > 1.0 && x - l != 0.0 {
            v = l + (v - l) * (1.0 - l) / (x - l);
        }
        v
    })
}

fn sat(c: [f32; 3]) -> f32 {
    c[0].max(c[1]).max(c[2]) - c[0].min(c[1]).min(c[2])
}

fn set_sat(c: [f32; 3], s: f32) -> [f32; 3] {
    let (n, x) = (c[0].min(c[1]).min(c[2]), c[0].max(c[1]).max(c[2]));
    if x <= n {
        return [0.0; 3];
    }
    c.map(|v| (v - n) * s / (x - n))
}

// --- neighbourhood operators ---

impl Grid {
    fn blank(&self, linear: bool) -> Img {
        Img {
            px: vec![[0.0; 4]; self.w * self.h],
            linear,
        }
    }

    fn offset(&self, i: &Img, dx: i64, dy: i64) -> Img {
        let mut o = self.blank(i.linear);
        let (w, h) = (self.w as i64, self.h as i64);
        for y in 0..h {
            let sy = y - dy;
            if sy < 0 || sy >= h {
                continue;
            }
            for x in 0..w {
                let sx = x - dx;
                if sx >= 0 && sx < w {
                    o.px[(y * w + x) as usize] = i.px[(sy * w + sx) as usize];
                }
            }
        }
        o
    }

    /// Gaussian blur, separable: a true kernel under σ 2, else the spec's
    /// three box blurs (`d = floor(σ·3·√(2π)/4 + 0.5)`).
    fn blur(&self, i: &mut Img, (sx, sy): (f32, f32), edge: Edge) {
        let mut line = Vec::new();
        let mut tmp = Vec::new();
        if sx > 0.0 {
            for y in 0..self.h {
                line.clear();
                line.extend_from_slice(&i.px[y * self.w..(y + 1) * self.w]);
                blur_line(&mut line, &mut tmp, sx, edge);
                i.px[y * self.w..(y + 1) * self.w].copy_from_slice(&line);
            }
        }
        if sy > 0.0 {
            for x in 0..self.w {
                line.clear();
                line.extend((0..self.h).map(|y| i.px[y * self.w + x]));
                blur_line(&mut line, &mut tmp, sy, edge);
                for (y, p) in line.iter().enumerate() {
                    i.px[y * self.w + x] = *p;
                }
            }
        }
    }

    /// `feMorphology`: per-channel min (erode) / max (dilate) over a
    /// `(2rx+1) × (2ry+1)` window; outside the region is transparent.
    fn morph(&self, i: &mut Img, rx: usize, ry: usize, dilate: bool) {
        let pick = |a: f32, b: f32| if dilate { a.max(b) } else { a.min(b) };
        let pass = |line: &[[f32; 4]], r: usize| -> Vec<[f32; 4]> {
            let n = line.len();
            (0..n)
                .map(|k| {
                    let mut acc = if !dilate && (k < r || k + r >= n) {
                        [0.0; 4] // the window reaches past the edge: transparent
                    } else {
                        line[k]
                    };
                    for q in &line[k.saturating_sub(r)..(k + r + 1).min(n)] {
                        acc = std::array::from_fn(|c| pick(acc[c], q[c]));
                    }
                    acc
                })
                .collect()
        };
        for y in 0..self.h {
            let row = pass(&i.px[y * self.w..(y + 1) * self.w], rx);
            i.px[y * self.w..(y + 1) * self.w].copy_from_slice(&row);
        }
        for x in 0..self.w {
            let col: Vec<_> = (0..self.h).map(|y| i.px[y * self.w + x]).collect();
            for (y, p) in pass(&col, ry).into_iter().enumerate() {
                i.px[y * self.w + x] = p;
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn convolve(
        &self,
        src: &Img,
        (ox, oy): (usize, usize),
        kernel: &[f32],
        divisor: f32,
        bias: f32,
        (tx, ty): (usize, usize),
        edge: Edge,
        preserve_alpha: bool,
    ) -> Img {
        let (w, h) = (self.w as i64, self.h as i64);
        let at = |x: i64, y: i64| -> [f32; 4] {
            let (x, y) = match edge {
                Edge::Duplicate => (x.clamp(0, w - 1), y.clamp(0, h - 1)),
                Edge::Wrap => (x.rem_euclid(w), y.rem_euclid(h)),
                Edge::None if x < 0 || y < 0 || x >= w || y >= h => return [0.0; 4],
                Edge::None => (x, y),
            };
            let p = src.px[(y * w + x) as usize];
            if preserve_alpha {
                unpremul(p)
            } else {
                p
            }
        };
        let mut o = self.blank(src.linear);
        for y in 0..h {
            for x in 0..w {
                let mut sum = [0.0f32; 4];
                for i in 0..oy {
                    for j in 0..ox {
                        let k = kernel[(oy - i - 1) * ox + (ox - j - 1)];
                        let s = at(x - tx as i64 + j as i64, y - ty as i64 + i as i64);
                        for c in 0..4 {
                            sum[c] += s[c] * k;
                        }
                    }
                }
                let own = src.px[(y * w + x) as usize];
                let r = if preserve_alpha {
                    let a = own[3];
                    premul([
                        (sum[0] / divisor + bias).clamp(0.0, 1.0),
                        (sum[1] / divisor + bias).clamp(0.0, 1.0),
                        (sum[2] / divisor + bias).clamp(0.0, 1.0),
                        a,
                    ])
                } else {
                    let a = (sum[3] / divisor + bias).clamp(0.0, 1.0);
                    let c = |v: f32| (v / divisor + bias * a).clamp(0.0, a);
                    [c(sum[0]), c(sum[1]), c(sum[2]), a]
                };
                o.px[(y * w + x) as usize] = r;
            }
        }
        o
    }

    /// `feDiffuseLighting` / `feSpecularLighting` with the spec's Sobel
    /// surface normals over the input's alpha. Lights are in device px;
    /// `origin` is the region's page position.
    #[allow(clippy::too_many_arguments)]
    fn light(
        &self,
        src: &Img,
        surface_scale: f32,
        constant: f32,
        specular: Option<f32>,
        color: [f32; 3],
        light: Option<Light>,
        origin: [i32; 2],
    ) -> Img {
        let (w, h) = (self.w as i64, self.h as i64);
        let mut o = self.blank(src.linear);
        let a = |x: i64, y: i64| src.px[(y.clamp(0, h - 1) * w + x.clamp(0, w - 1)) as usize][3];
        let Some(light) = light else {
            // No light source: transparent black for diffuse… and specular.
            return o;
        };
        for y in 0..h {
            for x in 0..w {
                // Sobel gradient (edge pixels reuse the clamped neighbours).
                let nx = -surface_scale / 4.0
                    * ((a(x + 1, y - 1) + 2.0 * a(x + 1, y) + a(x + 1, y + 1))
                        - (a(x - 1, y - 1) + 2.0 * a(x - 1, y) + a(x - 1, y + 1)));
                let ny = -surface_scale / 4.0
                    * ((a(x - 1, y + 1) + 2.0 * a(x, y + 1) + a(x + 1, y + 1))
                        - (a(x - 1, y - 1) + 2.0 * a(x, y - 1) + a(x + 1, y - 1)));
                let n = norm([nx, ny, 1.0]);
                let z = surface_scale * a(x, y);
                let p = [
                    (x + origin[0] as i64) as f32,
                    (y + origin[1] as i64) as f32,
                    z,
                ];
                let (l, lc) = match light {
                    Light::Distant(v) => (v, color),
                    Light::Point(at) => (norm(sub3(at, p)), color),
                    Light::Spot {
                        at,
                        to,
                        exponent,
                        cone,
                    } => {
                        let l = norm(sub3(at, p));
                        let s = norm(sub3(to, at));
                        let minus_l_dot_s = -dot(l, s);
                        let k = if minus_l_dot_s <= 0.0 || cone.is_some_and(|c| minus_l_dot_s < c) {
                            0.0
                        } else {
                            minus_l_dot_s.powf(exponent)
                        };
                        (l, color.map(|c| c * k))
                    }
                };
                o.px[(y * w + x) as usize] = match specular {
                    None => {
                        let k = constant * dot(n, l);
                        let c = lc.map(|c| (k * c).clamp(0.0, 1.0));
                        [c[0], c[1], c[2], 1.0]
                    }
                    Some(exp) => {
                        let hv = norm([l[0], l[1], l[2] + 1.0]);
                        let k = constant * dot(n, hv).max(0.0).powf(exp);
                        let c = lc.map(|c| (k * c).clamp(0.0, 1.0));
                        // Alpha is the largest channel; the channels are
                        // already premultiplied by it.
                        [c[0], c[1], c[2], c[0].max(c[1]).max(c[2])]
                    }
                };
            }
        }
        o
    }
}

fn sub3(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn dot(a: [f32; 3], b: [f32; 3]) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn norm(v: [f32; 3]) -> [f32; 3] {
    let l = dot(v, v).sqrt();
    if l == 0.0 {
        v
    } else {
        v.map(|c| c / l)
    }
}

/// One line blurred in place (σ in px).
fn blur_line(line: &mut [[f32; 4]], tmp: &mut Vec<[f32; 4]>, sigma: f32, edge: Edge) {
    let n = line.len() as i64;
    if n == 0 {
        return;
    }
    let at = |l: &[[f32; 4]], j: i64| -> [f32; 4] {
        match edge {
            Edge::None if j < 0 || j >= n => [0.0; 4],
            Edge::None => l[j as usize],
            Edge::Duplicate => l[j.clamp(0, n - 1) as usize],
            Edge::Wrap => l[j.rem_euclid(n) as usize],
        }
    };
    if sigma < 2.0 {
        let r = (sigma * 3.0).ceil() as i64;
        let k: Vec<f32> = (-r..=r)
            .map(|i| (-(i * i) as f32 / (2.0 * sigma * sigma)).exp())
            .collect();
        let total: f32 = k.iter().sum();
        tmp.clear();
        tmp.extend_from_slice(line);
        for (i, p) in line.iter_mut().enumerate() {
            let mut s = [0.0f32; 4];
            for (j, kv) in k.iter().enumerate() {
                let q = at(tmp, i as i64 + j as i64 - r);
                for c in 0..4 {
                    s[c] += q[c] * kv;
                }
            }
            *p = s.map(|v| v / total);
        }
        return;
    }
    let d = (sigma * 3.0 * (2.0 * std::f32::consts::PI).sqrt() / 4.0 + 0.5).floor() as i64;
    let passes: [(i64, i64); 3] = if d % 2 == 1 {
        [(d / 2, d / 2); 3]
    } else {
        [(d / 2, d / 2 - 1), (d / 2 - 1, d / 2), (d / 2, d / 2)]
    };
    for (lo, hi) in passes {
        tmp.clear();
        tmp.extend_from_slice(line);
        let size = (lo + hi + 1) as f32;
        let mut s = [0.0f32; 4];
        for j in -lo..=hi {
            let q = at(tmp, j);
            for c in 0..4 {
                s[c] += q[c];
            }
        }
        for i in 0..n {
            line[i as usize] = s.map(|v| v / size);
            let (add, drop) = (at(tmp, i + hi + 1), at(tmp, i - lo));
            for c in 0..4 {
                s[c] += add[c] - drop[c];
            }
        }
    }
}

// --- feTurbulence: the spec's reference Perlin noise ---

const BSIZE: usize = 0x100;
const BM: i64 = 0xff;
const PERLIN_N: i64 = 0x1000;

struct Turbulence {
    lattice: [usize; BSIZE + BSIZE + 2],
    gradient: Box<[[[f64; 2]; BSIZE + BSIZE + 2]; 4]>,
}

impl Turbulence {
    fn new(seed: i64) -> Turbulence {
        const RAND_M: i64 = 2147483647;
        let random = |s: i64| {
            let r = 16807 * (s % 127773) - 2836 * (s / 127773);
            if r <= 0 {
                r + RAND_M
            } else {
                r
            }
        };
        let mut s = seed;
        if s <= 0 {
            s = -(s % (RAND_M - 1)) + 1;
        }
        if s > RAND_M - 1 {
            s = RAND_M - 1;
        }
        let mut lattice = [0usize; BSIZE + BSIZE + 2];
        let mut gradient = Box::new([[[0.0f64; 2]; BSIZE + BSIZE + 2]; 4]);
        for g in gradient.iter_mut() {
            for (i, l) in lattice.iter_mut().enumerate().take(BSIZE) {
                *l = i;
                for v in g[i].iter_mut() {
                    s = random(s);
                    *v = ((s % (BSIZE as i64 * 2)) - BSIZE as i64) as f64 / BSIZE as f64;
                }
                let len = (g[i][0] * g[i][0] + g[i][1] * g[i][1]).sqrt();
                if len > 0.0 {
                    g[i][0] /= len;
                    g[i][1] /= len;
                }
            }
        }
        for i in (1..BSIZE).rev() {
            s = random(s);
            let j = (s % BSIZE as i64) as usize;
            lattice.swap(i, j);
        }
        for i in 0..BSIZE + 2 {
            lattice[BSIZE + i] = lattice[i];
            for g in gradient.iter_mut() {
                g[BSIZE + i] = g[i];
            }
        }
        Turbulence { lattice, gradient }
    }

    fn noise2(&self, ch: usize, v: [f64; 2], st: Option<&Stitch>) -> f64 {
        let t = v[0] + PERLIN_N as f64;
        let (mut bx0, mut bx1) = ((t as i64) & BM, ((t as i64) & BM) + 1);
        let rx0 = t - (t as i64) as f64;
        let rx1 = rx0 - 1.0;
        let t = v[1] + PERLIN_N as f64;
        let (mut by0, mut by1) = ((t as i64) & BM, ((t as i64) & BM) + 1);
        let ry0 = t - (t as i64) as f64;
        let ry1 = ry0 - 1.0;
        bx1 &= BM;
        by1 &= BM;
        if let Some(st) = st {
            if bx0 >= st.wrap_x {
                bx0 -= st.width;
            }
            if bx1 >= st.wrap_x {
                bx1 -= st.width;
            }
            if by0 >= st.wrap_y {
                by0 -= st.height;
            }
            if by1 >= st.wrap_y {
                by1 -= st.height;
            }
        }
        let (bx0, bx1, by0, by1) = (
            (bx0 & BM) as usize,
            (bx1 & BM) as usize,
            (by0 & BM) as usize,
            (by1 & BM) as usize,
        );
        let i = self.lattice[bx0];
        let j = self.lattice[bx1];
        let (b00, b10) = (self.lattice[i + by0], self.lattice[j + by0]);
        let (b01, b11) = (self.lattice[i + by1], self.lattice[j + by1]);
        let curve = |t: f64| t * t * (3.0 - 2.0 * t);
        let lerp = |t: f64, a: f64, b: f64| a + t * (b - a);
        let (sx, sy) = (curve(rx0), curve(ry0));
        let g = &self.gradient[ch];
        let u = rx0 * g[b00][0] + ry0 * g[b00][1];
        let v = rx1 * g[b10][0] + ry0 * g[b10][1];
        let a = lerp(sx, u, v);
        let u = rx0 * g[b01][0] + ry1 * g[b01][1];
        let v = rx1 * g[b11][0] + ry1 * g[b11][1];
        let b = lerp(sx, u, v);
        lerp(sy, a, b)
    }

    /// The turbulence sum for channel `ch` at user-space `p`; `tile` (x, y,
    /// w, h) enables `stitchTiles`.
    fn sum(
        &self,
        ch: usize,
        p: [f64; 2],
        freq: (f32, f32),
        octaves: u32,
        fractal: bool,
        tile: Option<[f32; 4]>,
    ) -> f64 {
        let (mut fx, mut fy) = (freq.0 as f64, freq.1 as f64);
        if fx < 0.0 || fy < 0.0 {
            return 0.0;
        }
        let mut st = tile.map(|t| {
            let (tx, ty, tw, th) = (t[0] as f64, t[1] as f64, t[2] as f64, t[3] as f64);
            let fit = |f: f64, size: f64| {
                if f == 0.0 || size <= 0.0 {
                    return f;
                }
                let lo = (size * f).floor() / size;
                let hi = (size * f).ceil() / size;
                if lo > 0.0 && f / lo < hi / f {
                    lo
                } else {
                    hi
                }
            };
            fx = fit(fx, tw);
            fy = fit(fy, th);
            let width = (tw * fx + 0.5) as i64;
            let height = (th * fy + 0.5) as i64;
            Stitch {
                width,
                height,
                wrap_x: (tx * fx + PERLIN_N as f64 + width as f64) as i64,
                wrap_y: (ty * fy + PERLIN_N as f64 + height as f64) as i64,
            }
        });
        let mut v = [p[0] * fx, p[1] * fy];
        let (mut total, mut ratio) = (0.0, 1.0);
        for _ in 0..octaves {
            let n = self.noise2(ch, v, st.as_ref());
            total += if fractal { n } else { n.abs() } / ratio;
            v = [v[0] * 2.0, v[1] * 2.0];
            ratio *= 2.0;
            if let Some(s) = &mut st {
                s.width *= 2;
                s.wrap_x = 2 * s.wrap_x - PERLIN_N;
                s.height *= 2;
                s.wrap_y = 2 * s.wrap_y - PERLIN_N;
            }
        }
        total
    }
}

struct Stitch {
    width: i64,
    height: i64,
    wrap_x: i64,
    wrap_y: i64,
}

#[cfg(all(test, feature = "svg-filters"))] // E104-M5
mod e100_tests {
    use super::*;

    #[test]
    fn builds_primitives_with_wiring() {
        let doc = starfish_html::parse(
            "<svg><filter id='f'><feGaussianBlur stdDeviation='3 1' result='b'/>\
             <feOffset dx='2' in='SourceAlpha'/><feComposite in='SourceGraphic' in2='b' x='10%'/>\
             </filter></svg>",
        );
        let f = find_by_id(&doc, "f").unwrap();
        let g = FilterGraph::build(&doc, f);
        assert_eq!(g.primitives.len(), 3);
        assert_eq!(
            g.primitives[0].kind,
            PrimitiveKind::GaussianBlur {
                std_dev: (3.0, 1.0),
                edge: Edge::None
            }
        );
        assert_eq!(g.primitives[0].inputs, [FilterInput::Previous]);
        assert_eq!(g.primitives[0].result.as_deref(), Some("b"));
        assert_eq!(
            g.primitives[1].kind,
            PrimitiveKind::Offset { dx: 2.0, dy: 0.0 }
        );
        assert_eq!(g.primitives[1].inputs, [FilterInput::SourceAlpha]);
        assert_eq!(
            g.primitives[2].inputs,
            [FilterInput::SourceGraphic, FilterInput::Result("b".into())]
        );
        assert_eq!(g.primitives[2].subregion[0].as_deref(), Some("10%"));
        assert!(g.primitives.iter().all(|p| p.linear));
    }

    // --- pixel tests: a page with one filtered SVG element ---

    fn page(body: &str) -> Pixmap {
        crate::render_html_cwd(
            &format!("<html><body style='margin:0'>{body}</body></html>"),
            200.0,
        )
    }

    /// An `<svg>` at the page origin with `<filter id='f'>` (sRGB math, a
    /// userSpaceOnUse region over the whole svg) and `content`.
    fn svg(filter: &str, content: &str) -> Pixmap {
        page(&format!(
            "<svg width='200' height='120'><defs><filter id='f' \
             color-interpolation-filters='sRGB' filterUnits='userSpaceOnUse' \
             x='0' y='0' width='200' height='120'>{filter}</filter></defs>{content}</svg>"
        ))
    }

    /// A 20×20 red square at (20, 20) with filter `#f`.
    const SQUARE: &str = "<rect x='20' y='20' width='20' height='20' fill='red' filter='url(#f)'/>";

    fn px(p: &Pixmap, x: u32, y: u32) -> [u8; 4] {
        let i = ((y * p.width() + x) * 4) as usize;
        p.data()[i..i + 4].try_into().unwrap()
    }

    #[track_caller]
    fn near(p: &Pixmap, x: u32, y: u32, want: [u8; 4]) {
        let got = px(p, x, y);
        let ok = got.iter().zip(want).all(|(g, w)| g.abs_diff(w) <= 2);
        assert!(ok, "pixel ({x}, {y}): got {got:?}, want {want:?}");
    }

    const WHITE: [u8; 4] = [255, 255, 255, 255];
    const RED: [u8; 4] = [255, 0, 0, 255];
    const BLUE: [u8; 4] = [0, 0, 255, 255];

    #[test]
    fn gaussian_blur_spreads_and_keeps_far_pixels() {
        let p = svg("<feGaussianBlur stdDeviation='4'/>", SQUARE);
        let (c, edge) = (px(&p, 30, 30), px(&p, 20, 30));
        assert!(c[1] < 40, "centre stays red: {c:?}");
        assert!(edge[1] > 60 && edge[1] < 200, "edge half blurred: {edge:?}");
        near(&p, 6, 30, WHITE);
        // Symmetric: the left and right edges match.
        assert!(px(&p, 20, 30)[1].abs_diff(px(&p, 39, 30)[1]) <= 3);
        // stdDeviation "4 0" blurs only horizontally.
        let p = svg("<feGaussianBlur stdDeviation='4 0'/>", SQUARE);
        near(&p, 30, 19, WHITE);
        assert!(px(&p, 19, 30)[1] < 230, "x blurred");
    }

    #[test]
    fn offset_moves_the_source() {
        let p = svg("<feOffset dx='30' dy='10'/>", SQUARE);
        near(&p, 25, 25, WHITE);
        near(&p, 55, 35, RED);
    }

    #[test]
    fn flood_fills_the_subregion() {
        let p = svg(
            "<feFlood flood-color='#00f' flood-opacity='0.5' x='10' y='10' width='50' height='20'/>",
            SQUARE,
        );
        near(&p, 15, 15, [127, 127, 255, 255]);
        near(&p, 30, 35, WHITE); // the flood replaced the square
        near(&p, 65, 15, WHITE);
    }

    #[test]
    fn color_matrix_types() {
        let swap = "0 0 1 0 0  0 1 0 0 0  1 0 0 0 0  0 0 0 1 0";
        let cm = |f: &str| svg(&format!("<feColorMatrix {f}/>"), SQUARE);
        near(&cm(&format!("values='{swap}'")), 30, 30, BLUE);
        // saturate(0): red → its luminance.
        near(&cm("type='saturate' values='0'"), 30, 30, [54, 54, 54, 255]);
        // hueRotate(180) of red is the matrix's first column, clamped.
        near(
            &cm("type='hueRotate' values='180'"),
            30,
            30,
            [0, 109, 109, 255],
        );
        // luminanceToAlpha: black at alpha 0.2125 over white.
        near(&cm("type='luminanceToAlpha'"), 30, 30, [201, 201, 201, 255]);
    }

    #[test]
    fn component_transfer_functions() {
        let ct = |f: &str| {
            svg(
                &format!("<feComponentTransfer>{f}</feComponentTransfer>"),
                SQUARE,
            )
        };
        let p = ct(
            "<feFuncR type='table' tableValues='1 0'/><feFuncG type='table' tableValues='1 0'/>",
        );
        near(&p, 30, 30, [0, 255, 0, 255]);
        let p = ct("<feFuncR type='linear' slope='0.5' intercept='0'/>");
        near(&p, 30, 30, [128, 0, 0, 255]);
        let p = ct("<feFuncR type='discrete' tableValues='0 0.2'/>");
        near(&p, 30, 30, [51, 0, 0, 255]);
        let p = ct("<feFuncR type='gamma' amplitude='0.5' exponent='2' offset='0.1'/>");
        near(&p, 30, 30, [153, 0, 0, 255]);
        let p = ct("<feFuncA type='linear' slope='0' intercept='0.5'/>");
        near(&p, 30, 30, [255, 127, 127, 255]);
    }

    #[test]
    fn blend_modes() {
        let blend = |mode: &str| {
            svg(
                &format!(
                    "<feFlood flood-color='#00f' result='b'/>\
                     <feBlend in='SourceGraphic' in2='b' mode='{mode}'/>"
                ),
                SQUARE,
            )
        };
        near(&blend("multiply"), 30, 30, [0, 0, 0, 255]);
        near(&blend("screen"), 30, 30, [255, 0, 255, 255]);
        near(&blend("normal"), 30, 30, RED);
        near(&blend("normal"), 10, 10, BLUE); // the flood around the square
        near(&blend("difference"), 30, 30, [255, 0, 255, 255]);
        near(&blend("darken"), 30, 30, [0, 0, 0, 255]);
        // luminosity: the backdrop's (blue) hue, the source's luminosity.
        let l = px(&blend("luminosity"), 30, 30);
        assert!(l[2] > l[0], "luminosity keeps the backdrop hue: {l:?}");
    }

    #[test]
    fn composite_operators() {
        // A blue flood over x 30..60; the square spans 20..40.
        let comp = |op: &str| {
            svg(
                &format!(
                    "<feFlood flood-color='#00f' x='30' y='0' width='30' height='120' result='b'/>\
                     <feComposite in='SourceGraphic' in2='b' {op} x='0' width='200'/>"
                ),
                SQUARE,
            )
        };
        let p = comp("operator='in'");
        near(&p, 25, 30, WHITE);
        near(&p, 35, 30, RED);
        let p = comp("operator='out'");
        near(&p, 25, 30, RED);
        near(&p, 35, 30, WHITE);
        let p = comp("operator='over'");
        near(&p, 35, 30, RED);
        near(&p, 50, 30, BLUE);
        let p = comp("operator='atop'");
        near(&p, 25, 30, WHITE);
        near(&p, 35, 30, RED);
        near(&p, 50, 30, BLUE);
        let p = comp("operator='xor'");
        near(&p, 25, 30, RED);
        near(&p, 35, 30, WHITE);
        near(&p, 50, 30, BLUE);
        let p = comp("operator='arithmetic' k2='1' k3='1'");
        near(&p, 35, 30, [255, 0, 255, 255]);
        let p = comp("operator='lighter'");
        near(&p, 35, 30, [255, 0, 255, 255]);
    }

    #[test]
    fn merge_and_named_results() {
        let p = svg(
            "<feOffset dx='40' result='moved'/>\
             <feMerge><feMergeNode in='SourceGraphic'/><feMergeNode in='moved'/></feMerge>",
            SQUARE,
        );
        near(&p, 30, 30, RED);
        near(&p, 70, 30, RED);
        near(&p, 50, 30, WHITE);
    }

    #[test]
    fn source_alpha_is_black() {
        let p = svg("<feMerge><feMergeNode in='SourceAlpha'/></feMerge>", SQUARE);
        near(&p, 30, 30, [0, 0, 0, 255]);
    }

    #[test]
    fn morphology_dilate_and_erode() {
        let p = svg("<feMorphology operator='dilate' radius='5'/>", SQUARE);
        near(&p, 16, 30, RED);
        near(&p, 13, 30, WHITE);
        let p = svg("<feMorphology operator='erode' radius='5'/>", SQUARE);
        near(&p, 22, 30, WHITE);
        near(&p, 30, 30, RED);
    }

    #[test]
    fn drop_shadow_paints_under_the_source() {
        let p = svg(
            "<feDropShadow dx='10' dy='10' stdDeviation='0' flood-color='#00f'/>",
            SQUARE,
        );
        near(&p, 30, 30, RED);
        near(&p, 45, 45, BLUE);
        near(&p, 25, 45, WHITE);
    }

    #[test]
    fn turbulence_is_deterministic_noise() {
        let f = "<feTurbulence type='fractalNoise' baseFrequency='0.05' numOctaves='2' seed='3'/>";
        let a = svg(f, SQUARE);
        let b = svg(f, SQUARE);
        assert_eq!(a.data(), b.data(), "same seed, same noise");
        let vals: Vec<[u8; 4]> = (0..10).map(|i| px(&a, 10 + i * 15, 50)).collect();
        assert!(
            vals.windows(2).any(|w| w[0] != w[1]),
            "noise varies: {vals:?}"
        );
        let c = svg(&f.replace("seed='3'", "seed='4'"), SQUARE);
        assert_ne!(a.data(), c.data(), "another seed, other noise");
        let t = svg(&f.replace("fractalNoise", "turbulence"), SQUARE);
        assert_ne!(a.data(), t.data(), "turbulence differs from fractal noise");
        // The spec's noise is 0 on lattice points and bounded.
        let n = Turbulence::new(0);
        assert_eq!(n.noise2(0, [0.0, 0.0], None), 0.0);
        assert!(n.sum(0, [3.3, 7.1], (0.5, 0.5), 1, true, None).abs() <= 1.0);
    }

    #[test]
    fn displacement_map_shifts_by_the_map() {
        // R = 1: x reads the source at x + 20 × 0.5 (the square moves left
        // by 10); G = 0: y reads y − 10 (it moves down by 10).
        let p = svg(
            "<feFlood flood-color='rgb(255,0,0)' result='map'/>\
             <feDisplacementMap in='SourceGraphic' in2='map' scale='20' \
             xChannelSelector='R' yChannelSelector='G'/>",
            "<rect x='20' y='20' width='20' height='20' fill='blue' filter='url(#f)'/>",
        );
        near(&p, 15, 35, BLUE);
        near(&p, 35, 35, WHITE);
        near(&p, 15, 25, WHITE);
    }

    #[test]
    fn image_references_an_element() {
        let p = page(
            "<svg width='200' height='120'><defs>\
             <rect id='r' x='60' y='10' width='20' height='20' fill='blue'/>\
             <filter id='f' filterUnits='userSpaceOnUse' x='0' y='0' width='200' height='120'>\
             <feImage href='#r'/></filter></defs>\
             <rect x='20' y='20' width='20' height='20' fill='red' filter='url(#f)'/></svg>",
        );
        near(&p, 70, 20, BLUE);
        near(&p, 30, 35, WHITE);
    }

    #[test]
    fn tile_repeats_the_input_subregion() {
        let p = svg(
            "<feOffset x='20' y='20' width='10' height='20'/><feTile/>",
            "<g filter='url(#f)'><rect x='20' y='20' width='5' height='20' fill='red'/>\
             <rect x='25' y='20' width='5' height='20' fill='blue'/></g>",
        );
        near(&p, 52, 30, RED);
        near(&p, 57, 30, BLUE);
        near(&p, 2, 2, RED);
        near(&p, 7, 2, BLUE);
    }

    #[test]
    fn convolve_matrix_shifts_with_a_unit_kernel() {
        // The kernel applies rotated 180°: a 1 right of the centre reads the
        // left neighbour, moving the image right by one.
        let p = svg(
            "<feConvolveMatrix kernelMatrix='0 0 0 0 0 1 0 0 0'/>",
            SQUARE,
        );
        near(&p, 20, 30, WHITE);
        near(&p, 40, 30, RED);
        // A malformed kernel passes the input through.
        let p = svg("<feConvolveMatrix kernelMatrix='1 1'/>", SQUARE);
        near(&p, 20, 30, RED);
    }

    #[test]
    fn diffuse_and_specular_lighting() {
        // A light straight above a flat surface: N·L = 1, the light color.
        let p = svg(
            "<feDiffuseLighting lighting-color='#0f0' diffuseConstant='1'>\
             <feDistantLight azimuth='0' elevation='90'/></feDiffuseLighting>",
            SQUARE,
        );
        near(&p, 30, 30, [0, 255, 0, 255]);
        near(&p, 100, 100, [0, 255, 0, 255]); // opaque over the whole region
                                              // Specular: the alpha is the brightest channel.
        let p = svg(
            "<feSpecularLighting lighting-color='#00f' specularConstant='1' specularExponent='1'>\
             <feDistantLight azimuth='0' elevation='90'/></feSpecularLighting>",
            SQUARE,
        );
        near(&p, 30, 30, BLUE);
        // No light source: transparent.
        near(&svg("<feDiffuseLighting/>", SQUARE), 30, 30, WHITE);
    }

    #[test]
    fn unknown_primitive_passes_through() {
        near(&svg("<feBogus/>", SQUARE), 30, 30, RED);
    }

    #[test]
    fn empty_filter_hides_the_element() {
        let p = page(
            "<svg width='200' height='120'><filter id='f'/>\
             <rect x='20' y='20' width='20' height='20' fill='red' filter='url(#f)'/></svg>",
        );
        near(&p, 30, 30, WHITE);
    }

    #[test]
    fn region_and_primitive_units() {
        // The default objectBoundingBox region: the bbox −10% … +120%.
        let p = page(
            "<svg width='200' height='200'><filter id='f'><feFlood flood-color='#00f'/></filter>\
             <rect x='50' y='50' width='100' height='100' fill='red' filter='url(#f)'/></svg>",
        );
        near(&p, 41, 100, BLUE);
        near(&p, 158, 100, BLUE);
        near(&p, 38, 100, WHITE);
        near(&p, 162, 100, WHITE);
        // primitiveUnits=objectBoundingBox: the subregion is a bbox fraction.
        let p = page(
            "<svg width='200' height='200'><filter id='f' primitiveUnits='objectBoundingBox'>\
             <feFlood flood-color='#00f' x='0.5' y='0' width='0.5' height='1'/></filter>\
             <rect x='50' y='50' width='100' height='100' fill='red' filter='url(#f)'/></svg>",
        );
        near(&p, 95, 100, WHITE);
        near(&p, 105, 100, BLUE);
        near(&p, 145, 100, BLUE);
        near(&p, 155, 100, WHITE);
        // A transform scales the region and the lengths.
        let p = page(
            "<svg width='200' height='200'><filter id='f' filterUnits='userSpaceOnUse' \
             x='0' y='0' width='100' height='100'><feOffset dx='10'/></filter>\
             <g transform='scale(2)'><rect x='10' y='10' width='20' height='20' fill='red' \
             filter='url(#f)'/></g></svg>",
        );
        near(&p, 35, 40, WHITE);
        near(&p, 45, 40, RED);
        near(&p, 75, 40, RED);
        near(&p, 85, 40, WHITE);
    }

    #[test]
    fn linear_rgb_is_the_default_space() {
        let red_of = |cif: &str| {
            let p = page(&format!(
                "<svg width='200' height='120'><filter id='f' {cif}><feComponentTransfer>\
                 <feFuncR type='linear' slope='0.5'/></feComponentTransfer></filter>\
                 <rect x='20' y='20' width='20' height='20' fill='red' filter='url(#f)'/></svg>"
            ));
            px(&p, 30, 30)[0]
        };
        // linearRGB: half of linear 1.0 is 188 in sRGB; sRGB math gives 128.
        assert!(red_of("").abs_diff(188) <= 2, "linear: {}", red_of(""));
        let s = red_of("color-interpolation-filters='sRGB'");
        assert!(s.abs_diff(128) <= 2, "sRGB: {s}");
    }

    #[test]
    fn css_filter_url_on_a_box() {
        let swap = "0 0 1 0 0  0 1 0 0 0  1 0 0 0 0  0 0 0 1 0";
        let p = page(&format!(
            "<div style='width:40px;height:40px;background:red;filter:url(#f)'></div>\
             <svg width='0' height='0'><filter id='f'><feColorMatrix values='{swap}'/></filter></svg>"
        ));
        near(&p, 20, 20, BLUE);
        // A missing filter: no filter at all.
        let p = page("<div style='width:40px;height:40px;background:red;filter:url(#nope)'></div>");
        near(&p, 20, 20, RED);
        // `opacity(0)` runs first, so SourceAlpha is empty.
        let p = page(
            "<div style='width:40px;height:40px;background:red;filter:opacity(0) url(#f)'></div>\
             <svg width='0' height='0'><filter id='f'><feMerge><feMergeNode in='SourceAlpha'/>\
             </feMerge></filter></svg>",
        );
        near(&p, 20, 20, WHITE);
        // Chained: the url() filter, then a CSS function.
        let p = page(&format!(
            "<div style='width:40px;height:40px;background:red;filter:url(#f) invert(1)'></div>\
             <svg width='0' height='0'><filter id='f'><feColorMatrix values='{swap}'/></filter></svg>"
        ));
        near(&p, 20, 20, [255, 255, 0, 255]);
    }

    #[test]
    fn css_filter_url_region_takes_in_transformed_children() {
        // The child paints 0..100 (scale(2) about its centre, then +25): the
        // bbox is 0..100, so the 25%..75% region keeps x 25..75.
        let p = page(
            "<svg width='0' height='0' style='position:absolute'><filter id='f' x='25%' y='0%'              width='50%' height='100%'><feOffset/></filter></svg>             <div style='display:inline-block;filter:url(#f)'><div style='background:blue;             width:50px;height:50px;transform:translate(25px,25px) scale(2)'></div></div>",
        );
        near(&p, 20, 25, WHITE);
        near(&p, 30, 25, BLUE);
        near(&p, 70, 25, BLUE);
        near(&p, 80, 25, WHITE);
    }

    #[test]
    fn frames_and_links_limit_url_filters() {
        let swap = "0 0 1 0 0  0 1 0 0 0  1 0 0 0 0  0 0 0 1 0";
        // No `url()` filter on a frame (its content may be cross-origin).
        let p = page(&format!(
            "<iframe style='border:0;width:40px;height:40px;background:red;filter:url(#f)'></iframe>             <svg width='0' height='0'><filter id='f'><feColorMatrix values='{swap}'/></filter></svg>"
        ));
        near(&p, 20, 20, RED);
        // A link's source is tainted: a displacement map read from it does not
        // move pixels.
        let p = page(
            "<a href='x' style='display:block;width:40px;height:40px;background:blue;             filter:url(#d)'></a><svg width='0' height='0'><filter id='d'              color-interpolation-filters='sRGB'><feDisplacementMap in='SourceGraphic'              in2='SourceGraphic' xChannelSelector='R' scale='200'/></filter></svg>",
        );
        near(&p, 20, 20, BLUE);
    }

    #[test]
    fn image_orientation_maps_stored_pixels_upright() {
        // EXIF 6 (rotated 90° clockwise): a 20×10 stored image stands 10×20.
        let cmds = image_cmds(
            "i.jpg",
            20.0,
            10.0,
            6,
            [0.0, 0.0, 10.0, 20.0],
            [1.0, 0.0, 0.0, 1.0, 0.0, 0.0],
        );
        let PaintCmd::PushTransform { matrix: m } = cmds[0] else {
            panic!("{cmds:?}")
        };
        let at = |x: f32, y: f32| (m[0] * x + m[2] * y + m[4], m[1] * x + m[3] * y + m[5]);
        assert_eq!(at(0.0, 0.0), (10.0, 0.0), "stored top-left goes top-right");
        assert_eq!(
            at(20.0, 10.0),
            (0.0, 20.0),
            "stored bottom-right goes bottom-left"
        );
    }
}
