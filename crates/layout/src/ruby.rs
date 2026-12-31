//! E216-M1: where the annotations of a ruby are: at the text of their base, in the half of
//! its leading there (CSS Ruby 1 §3.4), and where the emphasis marks of that text are:
//! outside them (CSS Text Decoration 4 §3.4).

use starfish_style::{ComputedStyle, Length, StyledTree};

use crate::boxtree::{style_of, BoxKind, LayoutBox};
use crate::inline::{style_line_metrics, translate_box};
use crate::measure::TextMeasurer;

/// How much room emphasis marks take over or under the text of `style`; 0 without any.
pub(crate) fn marks_height(style: &ComputedStyle, m: &dyn TextMeasurer) -> f32 {
    if style.text_emphasis.is_none() {
        return 0.0;
    }
    let mut style = style.clone();
    style.font_size /= 2.0;
    let lm = style_line_metrics(&style, m);
    lm.ascent + lm.descent
}

/// The top and the bottom of the text in `b`, and of other boxes on its lines.
fn ink(b: &LayoutBox, styled: &StyledTree) -> Option<(f32, f32)> {
    let outer = b.dimensions.margin_box();
    let own = Some((outer.y, outer.y + outer.height));
    let inside = || b.children.iter().filter_map(|c| ink(c, styled)).reduce(|a, b| (a.0.min(b.0), a.1.max(b.1)));
    match b.kind {
        _ if b.oof_on_line => None,
        BoxKind::InlineBlock if b.ruby_base.is_none() => {
            // The leading in it does not count, unless it says how high it is.
            let auto = style_of(styled, b).height == Length::Auto;
            inside().filter(|_| auto).map(|i| with_edges(b, i)).or(own)
        }
        BoxKind::LineBox | BoxKind::InlineBox | BoxKind::AnonymousBlock | BoxKind::BlockContainer | BoxKind::InlineBlock => {
            inside()
        }
        _ => own,
    }
}

/// `inside` with the margins, borders and paddings of `b` around it.
fn with_edges(b: &LayoutBox, inside: (f32, f32)) -> (f32, f32) {
    let (outer, inner) = (b.dimensions.margin_box(), b.dimensions.content);
    (inside.0 - (inner.y - outer.y), inside.1 + (outer.y + outer.height - inner.y - inner.height))
}

/// Move the rows of the ruby column `b` to the text of its base, the child `base`.
pub(crate) fn annotate(b: &mut LayoutBox, base: usize, styled: &StyledTree, mirrored: bool, m: &dyn TextMeasurer) {
    let line = b.children[base].dimensions.content;
    let (mut top, mut bottom) = ink(&b.children[base], styled).unwrap_or((line.y, line.y + line.height));
    let count = b.children.len();
    for i in (0..base).rev().chain(base + 1..count) {
        let row = &mut b.children[i];
        let outer = row.dimensions.margin_box();
        let at = ink(row, styled).map(|i| with_edges(row, i));
        let (from, to) = at.unwrap_or((outer.y, outer.y));
        if i < base {
            translate_box(row, 0.0, top - to);
            top -= to - from;
        } else {
            translate_box(row, 0.0, bottom - from);
            bottom += to - from;
        }
    }
    let (mut from, mut to) = (top.min(line.y), bottom.max(line.y + line.height));
    let mut mark = |run: &mut LayoutBox| {
        let style = style_of(styled, run);
        let height = marks_height(&style, m);
        if height == 0.0 {
            return;
        }
        let r = run.dimensions.content;
        if style.text_emphasis_over != mirrored {
            run.mark_gap = r.y - top;
            from = from.min(top - height);
        } else {
            run.mark_gap = bottom - r.y - r.height;
            to = to.max(bottom + height);
        }
    };
    each_run(&mut b.children[base], &mut mark);
    let up = b.dimensions.content.y - from;
    b.children.iter_mut().for_each(|c| translate_box(c, 0.0, up));
    b.dimensions.content.height = to - from;
}

/// The text of the base `b`: not that of annotations in it.
fn each_run(b: &mut LayoutBox, f: &mut dyn FnMut(&mut LayoutBox)) {
    if b.kind == BoxKind::TextRun {
        return f(b);
    }
    match b.ruby_base {
        Some(i) => each_run(&mut b.children[i], f),
        None => b.children.iter_mut().for_each(|c| each_run(c, f)),
    }
}

#[cfg(test)]
mod tests {
    use crate::{layout_default, BoxKind, LayoutBox};

    #[test]
    fn an_annotation_without_text_has_its_height() {
        let doc = starfish_html::parse(
            "<div><ruby><i></i><rt><i></i></rt></ruby></div><div class=t><ruby>x<rt>y</rt></ruby></div><div class=t>x</div>",
        );
        let css = "body { margin: 0 } div { line-height: 0 } i { display: inline-block; width: 9px; height: 50px }
                   .t { line-height: 90px }";
        let styled = starfish_style::style_tree(&doc, &[starfish_css::parse_stylesheet(css)]);
        fn heights(b: &LayoutBox, out: &mut Vec<f32>) {
            if b.kind == BoxKind::LineBox {
                return out.push(b.dimensions.content.height);
            }
            b.children.iter().for_each(|c| heights(c, out));
        }
        let mut found = Vec::new();
        heights(&layout_default(&doc, &styled, 400.0), &mut found);
        // An annotation of text is in the leading.
        assert_eq!(found.iter().map(|h| h.round()).collect::<Vec<_>>(), [100.0, 90.0, 90.0]);
    }
}
