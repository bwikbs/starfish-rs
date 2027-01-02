//! E217-M1: the bases of a ruby and what annotates them, as columns: inline-blocks whose rows
//! are the annotations and the base (CSS Ruby 1 §2).
//!
//! E216-M1: where the annotations of a ruby are: at the text of their base, in the half of
//! its leading there (CSS Ruby 1 §3.4), and where the emphasis marks of that text are:
//! outside them (CSS Text Decoration 4 §3.4).

use starfish_dom::{Document, NodeId};
use starfish_style::{ComputedStyle, Direction, Length, RubyPart, StyledTree, TabSize, Visibility, WritingMode};

use crate::boxtree::{is_normal_flow, style_of, take_floats, BoxKind, BoxStyleRef, LayoutBox};
use crate::inline::{clusters, CollectedItem, Mark, font_query, is_cjk, style_line_metrics, translate_box};
use crate::measure::TextMeasurer;

/// Which part of a ruby the box of an element (or a pseudo-element) is.
pub(crate) fn part(b: &LayoutBox, styled: &StyledTree) -> Option<RubyPart> {
    let own = b.kind != BoxKind::TextRun && !matches!(b.style, BoxStyleRef::Anonymous(_));
    own.then(|| style_of(styled, b).ruby).flatten()
}

fn blank(b: &LayoutBox) -> bool {
    b.kind == BoxKind::TextRun && b.text.as_ref().is_some_and(|t| t.trim_ascii().is_empty())
}

/// The boxes `raw` in the box of `elem`, the `at` part of a ruby or (not `inside`) none: on
/// one line, and parts that are not where they belong in a ruby of their own (§2.2).
pub(crate) fn children(raw: Vec<LayoutBox>, at: RubyPart, inside: bool, elem: NodeId, styled: &StyledTree) -> Vec<LayoutBox> {
    use RubyPart::*;
    let raw = if inside { inlinize(raw, styled) } else { raw };
    let of = |b: &LayoutBox| part(b, styled).filter(|&p| p != Ruby);
    if at == Ruby {
        return columns(raw, elem, styled);
    }
    let fits = |p: RubyPart| (at, p) == (BaseContainer, Base) || (at, p) == (TextContainer, Text);
    let stray = |b: &LayoutBox| of(b).is_some_and(|p| !fits(p));
    let (mut out, mut run) = (Vec::new(), Vec::new());
    let end = |run: &mut Vec<LayoutBox>, out: &mut Vec<LayoutBox>| {
        let after = run.iter().rposition(|b| !blank(b)).map_or(0, |i| i + 1);
        let rest = run.split_off(after);
        if !run.is_empty() {
            let mut ruby = LayoutBox::new(BoxKind::InlineBox, BoxStyleRef::Anonymous(elem));
            ruby.children = columns(std::mem::take(run), elem, styled);
            out.push(ruby);
        }
        out.extend(rest);
    };
    for b in raw {
        if stray(&b) || blank(&b) && !run.is_empty() {
            run.push(b);
        } else {
            end(&mut run, &mut out);
            out.push(b);
        }
    }
    end(&mut run, &mut out);
    out
}

/// Blocks are on the line they are in, and nothing breaks that (§2.1.2, §2.3).
fn inlinize(boxes: Vec<LayoutBox>, styled: &StyledTree) -> Vec<LayoutBox> {
    let mut out = Vec::new();
    for mut b in boxes {
        match b.kind {
            BoxKind::AnonymousBlock => {
                out.extend(inlinize(b.children, styled));
                continue;
            }
            // A `<br>`: its element has no other text.
            BoxKind::TextRun if b.text.as_deref() == Some("\n") && !style_of(styled, &b).white_space.preserves_newlines() => continue,
            BoxKind::InlineBox => b.children = inlinize(b.children, styled),
            BoxKind::BlockContainer if part(&b, styled).is_none_or(|p| p == RubyPart::Ruby) && is_normal_flow(&style_of(styled, &b)) => {
                b.kind = BoxKind::InlineBlock;
            }
            _ => {}
        }
        out.push(b);
    }
    out
}

/// The bases since the last annotated ones, each with the white space before it, and their
/// annotations: those that are paired with one, and those over all.
#[derive(Default)]
struct Segment {
    bases: Vec<(Option<LayoutBox>, Vec<LayoutBox>)>,
    rows: Vec<Vec<LayoutBox>>,
    over: Vec<LayoutBox>,
}

impl Segment {
    /// The segment as inline content of `id` (§2.2, §3.1); a new one begins.
    fn end(&mut self, id: NodeId, styled: &StyledTree, out: &mut Vec<LayoutBox>) {
        let Segment { mut bases, rows, over } = std::mem::take(self);
        let n = rows.iter().map(Vec::len).fold(bases.len(), usize::max);
        bases.resize_with(n, Default::default);
        let mut rows: Vec<_> = rows.into_iter().map(Vec::into_iter).collect();
        let mut parts = Vec::new();
        for (space, base) in bases {
            parts.extend(space);
            match rows.is_empty() {
                true => parts.extend(base),
                false => parts.push(column(rows.iter_mut().filter_map(Iterator::next).collect(), base, id, styled)),
            }
        }
        match over.is_empty() {
            true => out.extend(parts),
            false => out.push(column(over, parts, id, styled)),
        }
    }
}

/// The content of the ruby `id`: a column for each annotated base.
// shortcut: containers only group what is in them, their own style (`direction`) is not used;
// upgrade when a page styles a `ruby-base-container`.
fn columns(raw: Vec<LayoutBox>, id: NodeId, styled: &StyledTree) -> Vec<LayoutBox> {
    let (mut out, mut segment, mut space) = (Vec::new(), Segment::default(), None);
    // Whether an annotation goes on with a row.
    let mut in_row = false;
    let notes = |b: Option<&LayoutBox>| b.is_some_and(|b| matches!(part(b, styled), Some(RubyPart::Text | RubyPart::TextContainer)));
    // White space before an annotation is nowhere.
    let mut shown: Vec<LayoutBox> = Vec::new();
    for b in raw {
        if notes(Some(&b)) {
            let end = shown.iter().rposition(|b| !blank(b)).map_or(0, |i| i + 1);
            shown.truncate(end);
        }
        shown.push(b);
    }
    let mut raw = shown.into_iter().peekable();
    while let Some(b) = raw.next() {
        let of = part(&b, styled).filter(|&p| p != RubyPart::Ruby);
        let annotated = !segment.rows.is_empty() || !segment.over.is_empty();
        match of {
            Some(RubyPart::Text) => {
                space = None;
                if !std::mem::replace(&mut in_row, true) {
                    segment.rows.push(Vec::new());
                }
                if let Some(row) = segment.rows.last_mut() {
                    row.push(b);
                }
                continue;
            }
            Some(RubyPart::TextContainer) => {
                (space, in_row) = (None, false);
                let is_note = |c: &LayoutBox| part(c, styled) == Some(RubyPart::Text);
                match b.children.iter().any(is_note) {
                    true => segment.rows.push(b.children.into_iter().filter(is_note).collect()),
                    false => segment.over.push(b),
                }
                continue;
            }
            _ => {}
        }
        // A base: what is up to the next part of the ruby.
        let mut bases = match of {
            // (One without annotations keeps its box.)
            Some(RubyPart::BaseContainer) if notes(raw.peek()) && b.children.iter().any(|c| part(c, styled) == Some(RubyPart::Base)) => {
                b.children.into_iter().filter(|c| !blank(c)).map(|c| vec![c]).collect()
            }
            Some(_) => vec![vec![b]],
            None => {
                let mut run = vec![b];
                while let Some(b) = raw.next_if(|b| part(b, styled).is_none_or(|p| p == RubyPart::Ruby)) {
                    run.push(b);
                }
                if run.iter().all(blank) {
                    // Not at the start; nor at the end or before an annotation, see above.
                    space = run.into_iter().next().filter(|_| annotated || !segment.bases.is_empty());
                    continue;
                }
                vec![run]
            }
        };
        if annotated || of == Some(RubyPart::BaseContainer) {
            segment.end(id, styled, &mut out);
            out.extend(space.take());
            in_row = false;
        }
        let first = bases.remove(0);
        segment.bases.push((space.take(), first));
        segment.bases.extend(bases.into_iter().map(|b| (None, b)));
        if of == Some(RubyPart::BaseContainer) && !notes(raw.peek()) {
            let next = raw.peek().is_some_and(blank);
            if !next {
                segment.end(id, styled, &mut out);
            }
        }
    }
    segment.end(id, styled, &mut out);
    // E141-M5: floats are beside the ruby.
    let mut floats = Vec::new();
    take_floats(&mut out, styled, &mut floats);
    out.splice(0..0, floats);
    out
}

fn text_in(boxes: &[LayoutBox]) -> String {
    let own = |b: &LayoutBox| b.text.clone().unwrap_or_default() + &text_in(&b.children);
    boxes.iter().map(own).collect()
}

/// Whether all there is in `b` is out of the flow. (A box without anything has its line.)
fn hollow(b: &LayoutBox, styled: &StyledTree) -> bool {
    match b.kind {
        BoxKind::InlineBox => !b.children.is_empty() && b.children.iter().all(|c| hollow(c, styled)),
        BoxKind::TextRun => false,
        _ => !is_normal_flow(&style_of(styled, b)),
    }
}

/// Whether there is nothing but text in `b`.
fn is_text(b: &LayoutBox) -> bool {
    b.kind == BoxKind::TextRun || b.kind == BoxKind::InlineBox && b.children.iter().all(is_text)
}

/// White space that is all of a base is not that at the edge of a line.
fn keep_space(b: &mut LayoutBox) {
    if let Some(t) = b.text.as_mut().filter(|t| *t == " ") {
        *t = "\u{a0}".into();
    }
    b.children.iter_mut().for_each(keep_space);
}

/// The column of `base` in the ruby `id` with its annotations, the closest one first.
fn column(rows: Vec<LayoutBox>, mut base: Vec<LayoutBox>, id: NodeId, styled: &StyledTree) -> LayoutBox {
    let anonymous = |kind| LayoutBox::new(kind, BoxStyleRef::Anonymous(id));
    let text = text_in(&base).trim().to_string();
    if base.iter().all(|b| hollow(b, styled)) {
        // (It has the height of a line all the same.)
        let mut blank = anonymous(BoxKind::TextRun);
        blank.text = Some("\u{200b}".to_string());
        base.push(blank);
    } else if text.is_empty() && base.iter().all(is_text) {
        base.iter_mut().for_each(keep_space);
    }
    let (mut over, mut under) = (Vec::new(), Vec::new());
    for mut row in rows {
        // An annotation that says the same as its base is not shown (§2.3.2), nor
        // is a collapsed one.
        let style = style_of(styled, &row);
        let gone = style.visibility == Visibility::Collapse;
        // E216-M1: in `vertical-lr` lines go on to the right, where `over` is.
        let below = style.ruby_under() != (style.writing_mode == WritingMode::VerticalLr);
        drop(style);
        if gone || !text.is_empty() && text_in(&row.children).trim() == text {
            row.children.clear();
        }
        if below { under.push(row) } else { over.push(row) }
    }
    let mut line = anonymous(BoxKind::AnonymousBlock);
    line.children = base;
    let mut column = anonymous(BoxKind::InlineBlock);
    column.ruby_base = Some(over.len());
    column.children = over;
    column.children.reverse();
    column.children.push(line);
    column.children.extend(under);
    column
}

/// Go through the text in `b` from left to right and add `gap` where a line may be stretched:
/// between words and beside CJK characters (§3.4.1). `state`: how many such places there were
/// (to be counted with a `gap` of 0) and the last character.
fn spread(b: &mut LayoutBox, gap: f32, state: &mut (usize, Option<char>), styled: &StyledTree, m: &dyn TextMeasurer) {
    // (Before a space and after it: there is twice as much between words.)
    let place = |p: char, c: char| p.is_whitespace() != c.is_whitespace() || is_cjk(p) || is_cjk(c);
    let wide = |p: Option<char>, c: char| p.is_some_and(|p| place(p, c));
    let mut out = Vec::new();
    for mut c in std::mem::take(&mut b.children) {
        let before = state.0;
        if c.oof_on_line {
            out.push(c);
            continue;
        }
        let Some(text) = c.text.clone().filter(|_| c.kind == BoxKind::TextRun) else {
            if c.kind == BoxKind::InlineBox {
                translate_box(&mut c, state.0 as f32 * gap, 0.0);
                let inside = state.0;
                // (What is in it moves by the places in it only.)
                let mut own = (0, state.1);
                spread(&mut c, gap, &mut own, styled, m);
                *state = (inside + own.0, own.1);
                c.dimensions.content.width += own.0 as f32 * gap;
            } else {
                state.0 += 2 * usize::from(c.space.is_some());
                translate_box(&mut c, state.0 as f32 * gap, 0.0);
                state.1 = Some('\u{fffc}');
            }
            out.push(c);
            continue;
        };
        let Some(first) = text.chars().next() else { continue };
        state.0 += if c.space.is_some() { 2 } else { usize::from(wide(state.1, first)) };
        // Its parts between which there is a place.
        let mut parts: Vec<String> = Vec::new();
        let rtl = text.chars().any(|c| ('\u{590}'..='\u{8ff}').contains(&c));
        for piece in if rtl { vec![text.clone()] } else { clusters(&text) } {
            let last = parts.last().and_then(|p| p.chars().next_back());
            let c = piece.chars().next().unwrap_or(' ');
            match parts.last_mut() {
                Some(p) if !wide(last, c) => p.push_str(&piece),
                _ => parts.push(piece),
            }
        }
        state.1 = text.chars().next_back();
        if gap == 0.0 || parts.len() == 1 {
            translate_box(&mut c, state.0 as f32 * gap, 0.0);
            state.0 += parts.len() - 1;
            debug_assert!(gap == 0.0 || before <= state.0);
            out.push(c);
            continue;
        }
        let style = style_of(styled, &c).into_owned();
        let feats = style.run_features(c.form);
        let q = font_query(&style, &feats);
        let (mut from, mut said) = (0.0, String::new());
        for (i, p) in parts.into_iter().enumerate() {
            state.0 += usize::from(i > 0);
            said.push_str(&p);
            let to = m.measure(&said, &q);
            let mut piece = c.clone();
            piece.text = Some(p);
            piece.space = piece.space.filter(|_| i == 0);
            piece.dimensions.content.x += from + state.0 as f32 * gap;
            piece.dimensions.content.width = to - from;
            from = to;
            out.push(piece);
        }
    }
    b.children = out;
}

/// E217-M3: place the line in the row `row` of a column by `ruby-align` (§3.4.1); how much
/// free space is at its left and right then.
fn align(row: &mut LayoutBox, styled: &StyledTree, m: &dyn TextMeasurer) -> (f32, f32) {
    let (style, band) = (style_of(styled, row).into_owned(), row.dimensions.content);
    // (It is inherited: an `<rb>` has its own.)
    let own = row.children.first().and_then(|line| line.children.first()).map(|c| style_of(styled, c).into_owned());
    let how = own.as_ref().unwrap_or(&style).ruby_align().to_string();
    let mut free = (0.0, 0.0);
    for line in row.children.iter_mut().filter(|c| c.kind == BoxKind::LineBox) {
        let on = |c: &&LayoutBox| !c.oof_on_line;
        let edges = line.children.iter().filter(on).map(|c| c.dimensions.margin_box()).map(|r| (r.x, r.x + r.width));
        let Some((left, right)) = edges.reduce(|a, b| (a.0.min(b.0), a.1.max(b.1))) else { continue };
        let slack = band.width - (right - left);
        let mut count = (0, None);
        if slack > 0.0 && how.starts_with("space") {
            spread(line, 0.0, &mut count, styled, m);
        }
        let n = count.0 as f32;
        let (before, gap) = match &*how {
            "start" if style.direction == Direction::Rtl => (slack, 0.0),
            "start" => (0.0, 0.0),
            "space-between" if n > 0.0 => (0.0, slack / n),
            "space-around" if n > 0.0 => (slack / (n + 1.0) / 2.0, slack / (n + 1.0)),
            _ => (slack / 2.0, 0.0),
        };
        for c in line.children.iter_mut().filter(|c| !c.oof_on_line) {
            translate_box(c, band.x + before - left, 0.0);
        }
        if gap > 0.0 {
            spread(line, gap, &mut (0, None), styled, m);
        }
        free = (before, slack - before - n * gap);
    }
    free
}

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
    for (i, row) in b.children.iter_mut().enumerate() {
        let free = align(row, styled, m);
        if i == base {
            b.ruby_free = free;
        }
    }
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

/// The first or the last character of the base of the column `b`: `None` for another box, or
/// a base without text.
pub(crate) fn edge(b: &LayoutBox, last: bool) -> Option<char> {
    let text = text_in(std::slice::from_ref(b.children.get(b.ruby_base?)?));
    let text = text.trim_matches('\u{200b}');
    if last { text.chars().next_back() } else { text.chars().next() }
}

/// E217-M4: `ruby-overhang` (§3.4.2): the columns in `atomics` that have free space beside
/// their base are narrower by the blank text next to them, or by half a character of the
/// annotation over other text.
// shortcut: also at the start and the end of a line that breaks there; upgrade when a page shows annotations cut off at an edge.
pub(crate) fn overhang(
    mut items: Vec<CollectedItem>,
    atomics: &mut [LayoutBox],
    (dir, doc, styled): (Direction, &Document, &StyledTree),
    style: &dyn Fn(&BoxStyleRef) -> ComputedStyle,
    m: &dyn TextMeasurer,
) -> Vec<CollectedItem> {
    for i in 0..items.len() {
        let CollectedItem::Atomic { atom, space_before, .. } = &items[i] else { continue };
        let b = &atomics[*atom];
        // (Nor is what annotates nothing over the text beside that.)
        let Some(base) = b.ruby_base.filter(|_| b.ruby_free != (0.0, 0.0) && edge(b, true).is_some()) else { continue };
        let measure = |text: &str, r: &BoxStyleRef| {
            let style = style(r);
            m.measure(text, &font_query(&style, &style.effective_font_features()))
        };
        // How far the annotation may go over the words `next`, whose text is at their end
        // (`before` the ruby) or their start.
        let room = |next: &mut dyn Iterator<Item = &CollectedItem>, before: bool| {
            let (mut blank, mut any) = (0.0, false);
            for item in next {
                if let CollectedItem::Tab { style_ref, .. } = item {
                    // shortcut: as wide as a whole tab, wherever its stop is; upgrade when
                    // a page has one beside a ruby.
                    blank += match style(style_ref).tab_size {
                        TabSize::Number(n) => n * measure(" ", style_ref),
                        TabSize::Px(w) => w,
                    };
                    continue;
                }
                let CollectedItem::Word { text, style_ref, form, spaces_before, space_from, .. } = item else { break };
                any = true;
                let space = || f32::from(*spaces_before) * measure(" ", space_from.as_ref().unwrap_or(style_ref));
                let letters = if before { text.trim_end() } else { text.trim_start() };
                blank += if before { 0.0 } else { space() };
                blank += if letters.len() < text.len() { measure(if before { &text[letters.len()..] } else { &text[..text.len() - letters.len()] }, style_ref) } else { 0.0 };
                if !letters.is_empty() {
                    let c = if before { letters.chars().next_back() } else { letters.chars().next() }.unwrap_or(' ');
                    let part = match Mark::of(c, style_ref, doc) {
                        Some(Mark::Close) if before && !form.half => 0.5,
                        Some(Mark::Open) if !before && !form.half => 0.5,
                        Some(Mark::Middle) => 0.25,
                        _ => 0.0,
                    };
                    // (With `halt` it is half as wide already.)
                    let mut buf = [0; 4];
                    let wide = part == 0.25 || part > 0.0 && measure(c.encode_utf8(&mut buf), style_ref) > 0.9 * style(style_ref).font_size;
                    blank += if wide { part * style(style_ref).font_size } else { 0.0 };
                    break;
                }
                blank += if before { space() } else { 0.0 };
            }
            (blank, any)
        };
        let how = style_of(styled, b);
        let auto = how.ruby_overhangs();
        let rows = b.children.iter().enumerate().filter(|(i, _)| *i != base);
        let small = rows.map(|(_, r)| style_of(styled, r).font_size / 2.0).fold(0.0, f32::max);
        let over = |(blank, any): (f32, bool), free: f32| free.min(if auto && any { blank.max(small) } else { blank }).max(0.0);
        let mut before = room(&mut items[..i].iter().rev(), true);
        if let Some(r) = space_before {
            // (What is before the space is not next to it, nor does it add up with it.)
            before = (measure(" ", r) + before.0, true);
        }
        let mut after = room(&mut items[i + 1..].iter(), false);
        if let Some(CollectedItem::Atomic { space_before: Some(r), .. }) = items.get(i + 1) {
            after = (measure(" ", r), false);
        }
        let (left, right) = if dir == Direction::Rtl { (after, before) } else { (before, after) };
        let (left, right) = (over(left, b.ruby_free.0), over(right, b.ruby_free.1));
        let atom = *atom;
        let margin = &mut atomics[atom].dimensions.margin;
        (margin.left, margin.right) = (margin.left - left, margin.right - right);
        if let CollectedItem::Atomic { width, .. } = &mut items[i] {
            *width -= left + right;
        }
    }
    items
}

#[cfg(test)]
mod tests {
    use crate::{layout_default, BoxKind, LayoutBox};

    #[test]
    fn the_shorter_line_is_spread() {
        let at = |html: &str, css: &str| {
            let doc = starfish_html::parse(html);
            let css = format!("body {{ margin: 0; font-size: 20px }} rt {{ font-size: 20px }} i {{ display: inline-block; width: 100px }} {css}");
            let styled = starfish_style::style_tree(&doc, &[starfish_css::parse_stylesheet(&css)]);
            fn texts(b: &LayoutBox, out: &mut Vec<(String, f32)>) {
                if let Some(t) = b.text.as_ref().filter(|_| b.kind == BoxKind::TextRun) {
                    out.push((t.trim().to_string(), b.dimensions.content.x.round()));
                }
                b.children.iter().for_each(|c| texts(c, out));
            }
            let mut out = Vec::new();
            texts(&layout_default(&doc, &styled, 400.0), &mut out);
            out.into_iter().filter(|t| !t.0.is_empty()).map(|t| t.1).collect::<Vec<_>>()
        };
        // (Every character is 10px wide.)
        let ruby = "<ruby>あい<rt><i></i></ruby>";
        assert_eq!(at(ruby, ""), [20.0, 70.0]);
        assert_eq!(at(ruby, "ruby { ruby-align: space-between }"), [0.0, 90.0]);
        assert_eq!(at(ruby, "ruby { ruby-align: start }"), [0.0, 10.0]);
        assert_eq!(at(ruby, "ruby { ruby-align: center }"), [40.0, 50.0]);
        // Stray parts are a ruby, too, and each base has its annotation.
        assert_eq!(at("<rb>x</rb><rb>y</rb><rt><i></i></rt><rt><i></i></rt>", "* { ruby-align: center }"), [45.0, 145.0]);
    }

    #[test]
    fn an_annotation_goes_over_the_text_beside_it() {
        let width = |html: &str, css: &str| {
            let doc = starfish_html::parse(&format!("<div>{html}</div>"));
            let css = format!("div {{ width: max-content; font-size: 20px }} rt {{ letter-spacing: 3px }} {css}");
            let styled = starfish_style::style_tree(&doc, &[starfish_css::parse_stylesheet(&css)]);
            fn find(b: &LayoutBox, styled: &starfish_style::StyledTree) -> Option<f32> {
                let of = styled.get(b.style.node()).is_some_and(|s| s.font_size == 20.0 && s.display == starfish_style::Display::Block);
                of.then_some(b.dimensions.content.width).or_else(|| b.children.iter().find_map(|c| find(c, styled)))
            }
            find(&layout_default(&doc, &styled, 900.0), &styled).unwrap()
        };
        let ruby = "a<ruby>b<rt>rrrrrrrrrrrr</rt></ruby>a";
        let none = width(ruby, "ruby { ruby-overhang: none }");
        assert_eq!(width(ruby, ""), none - 10.0);
        // Over all of a space, but no more.
        let wide = "a <ruby>b<rt>rrrrrrrrrrrr</rt></ruby>a";
        assert_eq!(width(wide, "ruby { ruby-overhang: none }"), none);
        assert_eq!(width("a<ruby><rt>rrrrrr</rt></ruby>a", ""), width("a<ruby><rt>rrrrrr</rt></ruby>a", "ruby { ruby-overhang: none }"));
    }

    #[test]
    fn an_annotation_without_text_has_its_height() {
        let doc = starfish_html::parse(
            "<div><ruby> <i></i> <rt> <i></i> </rt></ruby></div><div class=t><ruby>x<rt>y</rt></ruby></div><div class=t>x</div>",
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
