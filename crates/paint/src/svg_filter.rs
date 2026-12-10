//! E100-M1: an SVG `<filter>` as a graph of primitives.
//!
//! [`FilterGraph::build`] reads a `<filter>` element's primitive children in
//! document order, with their `in` / `in2` / `result` wiring and subregion
//! attributes. Today the painter uses only the first `feGaussianBlur`
//! (`display.rs` `svg_filter_blur`); E100-M2 adds the other primitives, the
//! filter region (`filterUnits` / `primitiveUnits`) and the evaluation of
//! the graph on an offscreen layer.

use starfish_dom::{Document, NodeId};

/// Where a primitive reads its input from (`in` / `in2`).
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum FilterInput {
    /// The previous primitive's result, or `SourceGraphic` for the first one
    /// (no `in` attribute).
    Previous,
    SourceGraphic,
    SourceAlpha,
    /// `BackgroundImage`, `FillPaint`, … — unsupported keywords.
    Other(String),
    /// A named `result` of an earlier primitive.
    Result(String),
}

/// A primitive and its parameters.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum PrimitiveKind {
    /// `feGaussianBlur stdDeviation="x [y]"`.
    GaussianBlur { std_dev: (f32, f32) },
    /// Any other primitive, by tag name (E100-M2 fills these in).
    Other(String),
}

/// One `fe*` child of a `<filter>`.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct FilterPrimitive {
    pub kind: PrimitiveKind,
    /// `in`, then `in2` for the two-input primitives.
    pub inputs: Vec<FilterInput>,
    /// `result`.
    pub result: Option<String>,
    /// The `x` / `y` / `width` / `height` attributes as written (resolved
    /// against `primitiveUnits` by M2).
    pub subregion: [Option<String>; 4],
}

/// A `<filter>`'s primitives in document order.
#[derive(Debug, Clone, PartialEq, Default)]
pub(crate) struct FilterGraph {
    pub primitives: Vec<FilterPrimitive>,
}

impl FilterGraph {
    /// The primitives of the `<filter>` element `filter`.
    pub(crate) fn build(doc: &Document, filter: NodeId) -> FilterGraph {
        let primitives = doc
            .children(filter)
            .into_iter()
            .filter_map(|c| {
                let tag = doc.tag_name(c)?;
                if !tag.starts_with("fe") {
                    return None;
                }
                let attr = |n: &str| doc.get_attribute(c, n).map(str::to_string);
                let kind = match tag {
                    "feGaussianBlur" => {
                        let sd = attr("stdDeviation").unwrap_or_default();
                        let mut it = sd.split(|ch: char| ch.is_whitespace() || ch == ',');
                        let mut next = || it.find(|p| !p.is_empty()).and_then(number);
                        let x = next().unwrap_or(0.0);
                        let y = next().unwrap_or(x);
                        PrimitiveKind::GaussianBlur { std_dev: (x, y) }
                    }
                    other => PrimitiveKind::Other(other.to_string()),
                };
                let inputs = ["in", "in2"]
                    .iter()
                    .filter_map(|n| attr(n))
                    .map(|v| input(v.trim()))
                    .collect::<Vec<_>>();
                let inputs = if inputs.is_empty() {
                    vec![FilterInput::Previous]
                } else {
                    inputs
                };
                Some(FilterPrimitive {
                    kind,
                    inputs,
                    result: attr("result"),
                    subregion: ["x", "y", "width", "height"].map(attr),
                })
            })
            .collect();
        FilterGraph { primitives }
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

#[cfg(test)]
mod e100_tests {
    use super::*;

    #[test]
    fn builds_primitives_with_wiring() {
        let doc = starfish_html::parse(
            "<svg><filter id='f'><feGaussianBlur stdDeviation='3 1' result='b'/>\
             <feOffset dx='2' in='SourceAlpha'/><feComposite in='SourceGraphic' in2='b' x='10%'/>\
             </filter></svg>",
        );
        let f = (0..doc.node_count())
            .map(NodeId::from_index)
            .find(|&n| doc.tag_name(n) == Some("filter"))
            .unwrap();
        let g = FilterGraph::build(&doc, f);
        assert_eq!(g.primitives.len(), 3);
        assert_eq!(
            g.primitives[0].kind,
            PrimitiveKind::GaussianBlur {
                std_dev: (3.0, 1.0)
            }
        );
        assert_eq!(g.primitives[0].inputs, [FilterInput::Previous]);
        assert_eq!(g.primitives[0].result.as_deref(), Some("b"));
        assert_eq!(
            g.primitives[1].kind,
            PrimitiveKind::Other("feOffset".into())
        );
        assert_eq!(g.primitives[1].inputs, [FilterInput::SourceAlpha]);
        assert_eq!(
            g.primitives[2].inputs,
            [FilterInput::SourceGraphic, FilterInput::Result("b".into())]
        );
        assert_eq!(g.primitives[2].subregion[0].as_deref(), Some("10%"));
    }
}
