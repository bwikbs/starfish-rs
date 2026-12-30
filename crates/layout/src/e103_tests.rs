//! E103-M3: `relayout` on a kept box tree equals `layout`, under random
//! mutations. E103-M4: so does its partial layout, which takes the boxes no
//! damage reaches from the frame before.

use crate::boxtree::{build_box_tree, patch_box_tree};
use crate::measure::{NoImages, TextMeasurer};
use crate::{damaged_node, first_difference, layout, relayout, root_element, LayoutDamage};
use starfish_css::parse_stylesheet;
use starfish_dom::{Document, NodeId, NodeKind};
use starfish_html::parse;
use starfish_style::{style_tree, Viewport};

/// 10 px per character.
struct Fixed;
impl TextMeasurer for Fixed {
    fn measure(&self, text: &str, _font: &crate::FontQuery) -> f32 {
        text.chars().count() as f32 * 10.0
    }
}

const CSS: &str = "body { margin: 0 } .hide { display: none } .inl { display: inline } \
    .blk { display: block } .ib { display: inline-block } .flex { display: flex } \
    .grid { display: grid; grid-template-columns: 1fr 1fr } .cont { display: contents } \
    .flt { float: left } .abs { position: absolute } .pre { white-space: pre } \
    .upper { text-transform: uppercase } .big { font-size: 30px } .red { color: red } \
    .cell { display: table-cell } .nolist { list-style-type: none } \
    .q::before { content: 'q' } .qc::after { content: 'z'; display: contents } \
    .fl::first-letter { font-size: 40px } \
    li.m::marker { content: '>' } \
    .pad { padding: 7px 3px } .tall { height: 80px } .half { width: 50% } .pct { height: 50% } \
    .rel { position: relative; top: 5px } .relc { position: relative } .clr { clear: both } \
    .root { display: flow-root } .ovh { overflow: hidden; height: 60px } .fr { float: right } \
    .fix { position: fixed; top: 3px } .neg { margin-top: -12px } .tbl { display: table } \
    .cols { column-count: 2 } .vert { writing-mode: vertical-rl } .size { contain: size } \
    .col { display: flex; flex-direction: column } \
    .sub { display: grid; grid-template-columns: subgrid; grid-column: 1 / 3 }";

// E103-M4: the classes after "m".
const CLASSES: [&str; 38] = [
    "", "hide", "inl", "blk", "ib", "flex", "grid", "cont", "flt", "abs", "pre", "upper", "big",
    "red", "cell", "nolist", "q fl", "m", "pad", "tall", "half", "pct", "rel", "relc", "clr",
    "root", "ovh", "fr", "fix", "neg", "tbl", "cols", "vert", "size",
    "col", "sub", "col tall", // E108-M4
    "qc", // E136-M4
];

const DOCS: [&str; 8] = [
    // Blocks, inline content, lists.
    "<body><div id=a>one <b>two <i>three</i></b> four<p>para <span>s1 <span>s2</span></span></p>\
     tail</div><ul><li>i1</li><li><p>i2</p><ul><li><div>deep</div></li><li>n2</li></ul></li>\
     <li><a href=x>link <div>block in inline</div> after</a></li></ul><ol><li>a</li><li>b</li>\
     <li>c</li></ol><p class=fl>first letter <em>here</em></p><pre>  keep\n  this</pre></body>",
    // Tables, details, generated content.
    "<body><table><caption>cap</caption><thead><tr><th>h1</th><th>h2</th></tr></thead><tbody>\
     <tr><td>a <b>b</b></td><td><div>c</div><div>d</div></td></tr><tr><td colspan=2>wide \
     <span class=q>q</span></td></tr></tbody></table><details open><summary>sum <i>m</i>\
     </summary><p>body one</p>text<div>body two</div></details><details><summary>closed\
     </summary><p>x</p></details><div><div><div>nested <u>deep</u></div></div> x <ruby>base\
     <rt>rt</rt>more<rt>r2</rt></ruby></div>\
     <p>img <img src=a.png> <input value=v> <br> end</p></body>",
    // Flex, grid, floats, positioned boxes, display: contents.
    "<body><div class=flex><span>f1</span> <div>f2 <b>b</b></div>text<a>f3</a><img src=x.png>\
     </div><div class=grid><div>g1</div><span>g2 <i>i</i></span><p>g3</p><div class=cont><div>c1\
     </div><span>c2</span></div></div><div><div class=flt>float</div><p>beside the float <span \
     class=abs>abs</span> more</p><span><span class=flt>f in inline</span> x <div>split</div> y\
     </span></div><ul class=flex><li>fi1</li><li><span>fi2</span></li></ul><div class=ib>ib \
     <div>in ib</div></div></body>",
    // E103-M4: block flow with boundaries (definite height, clipped), floats
    // that leak out of their parents, clearance, a flow root.
    "<body><div><p>one two three four five six seven eight nine ten</p><div class=ovh><p>inside \
     a box of a definite height, which the text overflows</p><p>more</p></div><p>after the box\
     </p></div><div><p>para <span class=flt>leaking float</span> text beside it</p><p>next para \
     wraps beside the float above</p><div class=fr>right</div><p class=clr>cleared</p></div>\
     <div class=root><div class=flt>contained</div><p>in a flow root</p></div><section><h2>head\
     </h2><p>body text <b>bold</b> and <i>italic</i> words to wrap over several lines here</p>\
     <p>last</p></section></body>",
    // E103-M4: positioned boxes (containing block inside / outside), a fixed
    // box, relative offsets, percentage heights.
    "<body><div class=relc><p>text <span class=abs>abs in p</span> more</p><div class=abs>abs \
     child</div><p>after</p></div><div><p>static <span class=abs>abs to the root</span></p>\
     <div class=fix>fixed</div><div class=rel>shifted <b>b</b></div><p>below</p></div>\
     <div class=tall><div class=pct>half</div><p>x</p></div><div><div><div><p>deep one</p>\
     <p>deep two</p></div><p>mid</p></div><p>end</p></div></body>",
    // E103-M4: tables, flex and grid among blocks.
    "<body><p>before</p><table><tr><td>a</td><td><p>b one</p><p>b two</p></td></tr><tr><td>c\
     </td><td>d</td></tr></table><p>between</p><div class=flex><div><p>f1</p></div><div>f2 \
     <span>s</span></div></div><div class=grid><div>g1</div><div><p>g2</p><p>g2b</p></div>\
     <div>g3</div></div><div><p>tail one</p><p>tail two</p></div></body>",
    // E103-M4: inline content — floats, inline-blocks, blocks in inlines,
    // images and controls on lines.
    "<body><div><p>some <b>bold <i>nested</i></b> text <span class=ib>inline <div>block</div>\
     </span> then <img src=a.png> and <input value=v> end of the first paragraph</p><p>a <span \
     class=flt>fl</span> second <a href=x>link <div>block in a link</div> after</a></p><p>third \
     <span>s1 <span>s2 <span>s3</span></span></span></p></div><div>bare text <b>b</b><p>p in \
     mixed</p>more bare text</div><p>the last one</p></body>",
    // E108-M4: flex and grid containers in each other.
    "<body><div class=col><div class=flex><div class=col><div><p>a1</p><p>a2</p></div><div \
     class='col tall'><div class=pct>half</div><p>a3</p></div></div><div class=grid><div>g1\
     </div><div class=flex><p>g2</p><img src=a.png></div><div class=sub><p>s1 wide text</p>\
     <div class=col><p>s2</p><img src=b.png></div></div></div></div><table><tr><td><div \
     class=flex><p>t1</p><p>t2</p></div></td><td>t3</td></tr></table></div></body>",
];

struct Rng(u64);
impl Rng {
    fn next(&mut self, n: usize) -> usize {
        self.0 = self.0.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        ((self.0 >> 33) as usize) % n
    }
    fn pick<T: Copy>(&mut self, of: &[T]) -> T {
        of[self.next(of.len())]
    }
}

fn body(doc: &Document) -> NodeId {
    let html = root_element(doc).unwrap();
    let is_body = |n: &NodeId| doc.tag_name(*n) == Some("body");
    doc.children(html).into_iter().find(is_body).unwrap()
}

/// The nodes under `<body>`, split into elements and text nodes.
fn nodes(doc: &Document) -> (Vec<NodeId>, Vec<NodeId>) {
    let (mut elements, mut texts) = (Vec::new(), Vec::new());
    let mut stack = doc.children(body(doc));
    while let Some(n) = stack.pop() {
        match doc.kind(n) {
            NodeKind::Element(_) => elements.push(n),
            NodeKind::Text(_) => texts.push(n),
            _ => {}
        }
        stack.extend(doc.children(n));
        stack.extend(doc.shadow_root(n).map(|sr| doc.children(sr)).unwrap_or_default());
    }
    (elements, texts)
}

/// E155-M2: a shadow tree for `host`, with two slots.
fn shadow(doc: &mut Document, host: NodeId, rng: &mut Rng) {
    let root = doc.attach_shadow(host, starfish_dom::ShadowMode::Open);
    let [style, b, slot, p, named] = ["style", "b", "slot", "p", "slot"].map(|t| doc.create_element(t));
    let css = [
        ":host { display: block } p { margin: 3px } ::slotted(p) { padding: 2px }",
        "b { display: block } ::slotted(*) { float: left } p { display: flex }",
        ":host(.flt) { width: 90px } slot { display: inline-block } p::before { content: 'x' }",
    ];
    doc.append_text(style, rng.pick(&css));
    doc.append_text(b, "in the tree");
    doc.append_text(named, "else");
    doc.set_attribute(named, "name", "s");
    for (parent, child) in [(root, style), (root, b), (b, slot), (root, p), (p, named)] {
        doc.append_child(parent, child);
    }
}

/// E155-M2: a change of what the slots of shadow trees show.
fn mutate_shadow(doc: &mut Document, rng: &mut Rng) {
    let elements = nodes(doc).0;
    let slot = |n: &NodeId| doc.tag_name(*n) == Some("slot");
    let (slots, others): (Vec<_>, Vec<_>) = elements.iter().copied().partition(slot);
    let hosts: Vec<_> = others.iter().copied().filter(|&n| doc.shadow_root(n).is_some()).collect();
    match rng.next(4) {
        0 if hosts.len() < 6 && !others.is_empty() => {
            let el = rng.pick(&others);
            let taken = matches!(doc.tag_name(el), Some("style" | "img" | "input" | "br" | "details" | "summary"));
            if !taken && doc.shadow_root(el).is_none() {
                shadow(doc, el, rng);
            }
        }
        1 if !slots.is_empty() => doc.set_attribute(rng.pick(&slots), "name", rng.pick(&["s", "", "t"])),
        2 if !slots.is_empty() => doc.detach(rng.pick(&slots)),
        _ if !hosts.is_empty() => {
            let kids = doc.children(rng.pick(&hosts));
            let kids: Vec<_> = kids.into_iter().filter(|&n| doc.tag_name(n).is_some()).collect();
            if !kids.is_empty() {
                doc.set_attribute(rng.pick(&kids), "slot", rng.pick(&["s", "", "t"]));
            }
        }
        _ => {}
    }
}

fn mutate(doc: &mut Document, rng: &mut Rng) {
    let (elements, texts) = nodes(doc);
    let body = body(doc);
    let parent = if elements.is_empty() { body } else { rng.pick(&elements) };
    match rng.next(9) {
        0 | 1 if !elements.is_empty() => {
            doc.set_attribute(rng.pick(&elements), "class", rng.pick(&CLASSES));
        }
        2 if !elements.is_empty() => {
            let display = rng.pick(&["none", "block", "inline", "flex", "table-row", "list-item"]);
            let style = format!("display: {display}; padding-left: {}px", rng.next(9));
            doc.set_attribute(rng.pick(&elements), "style", &style);
        }
        3 if !texts.is_empty() => {
            let data = rng.pick(&["", " ", "new text", "  two  words ", "x\ny"]);
            doc.set_character_data(rng.pick(&texts), data);
        }
        4 | 5 => {
            // A new element (with text) or text node, before a random child.
            let tag = rng.pick(&["div", "span", "li", "p", "td", "tr", "b", "summary"]);
            let new = if rng.next(4) == 0 {
                doc.create_text(rng.pick(&[" ", "added", " added text "]))
            } else {
                let e = doc.create_element(tag);
                doc.append_text(e, "new");
                e
            };
            let kids = doc.children(parent);
            let before = (!kids.is_empty() && rng.next(3) > 0).then(|| rng.pick(&kids));
            doc.insert_before(parent, new, before).unwrap();
        }
        6 if elements.len() + texts.len() > 6 => {
            let all: Vec<NodeId> = elements.iter().chain(&texts).copied().collect();
            doc.detach(rng.pick(&all));
        }
        7 if !elements.is_empty() => {
            // Move an element (not into itself).
            let n = rng.pick(&elements);
            let mut up = Some(parent);
            while up.is_some_and(|a| a != n) {
                up = doc.parent(up.unwrap());
            }
            if up.is_none() {
                doc.append_child(parent, n);
            }
        }
        _ => {
            let details: Vec<NodeId> =
                elements.iter().copied().filter(|&e| doc.tag_name(e) == Some("details")).collect();
            match details.is_empty() {
                true => drop(doc.append_text(parent, " more")),
                false => {
                    let d = rng.pick(&details);
                    if !doc.remove_attribute(d, "open") {
                        doc.set_attribute(d, "open", "");
                    }
                }
            }
        }
    }
}

/// E146-M3: the changed nodes as the callers of `relayout` list them.
fn changed(doc: &Document, old: &Document) -> Vec<NodeId> {
    let was = |n: NodeId| (n.index() < old.node_count()).then(|| old.node(n));
    doc.changed_since(old).into_iter().filter_map(|n| damaged_node(doc, n, was(n))).collect()
}

#[test]
fn relayout_equals_layout_under_random_mutations() {
    let sheets = [parse_stylesheet(CSS)];
    let vp = Viewport::from_width(400.0);
    let (mut patched, mut steps) = (0, 0);
    // (E155-M2: and once more, with shadow trees.)
    for (d, html) in DOCS.iter().chain(&DOCS).enumerate() {
        let mut rng = Rng(d as u64 + 1);
        let mut doc = parse(html);
        let mut styled = style_tree(&doc, &sheets);
        let none = LayoutDamage { nodes: &[], styles: &[] };
        let mut prev = relayout(None, Some(none), &doc, &styled, 400.0, &Fixed, &NoImages);
        for i in 0..std::env::var("E103_STEPS").map_or(100, |s| s.parse().unwrap()) {
            let (old_doc, old_styled) = (doc.clone(), styled);
            mutate(&mut doc, &mut rng);
            if d >= DOCS.len() && i % 3 == 0 {
                mutate_shadow(&mut doc, &mut rng);
            }
            styled = style_tree(&doc, &sheets);
            let (nodes, styles) = (changed(&doc, &old_doc), styled.damage_since(&old_styled));
            let damage = LayoutDamage { nodes: &nodes, styles: &styles };

            // The kept tree, patched, is the tree built from scratch.
            let root_el = root_element(&doc).unwrap();
            let mut kept = prev.unlaid.clone().unwrap().root;
            steps += 1;
            if patch_box_tree(&mut kept, damage, &doc, &styled, root_el, vp, &NoImages).is_some() {
                patched += 1;
                let built = build_box_tree(&doc, &styled, root_el, vp, &NoImages);
                if let Some(diff) = first_difference(&kept, &built) {
                    panic!("document {d}, mutation {i}: box tree: {diff}");
                }
            }

            let root = relayout(Some(prev), Some(damage), &doc, &styled, 400.0, &Fixed, &NoImages);
            let full = layout(&doc, &styled, 400.0, &Fixed, &NoImages);
            if let Some(diff) = first_difference(&root, &full) {
                panic!("document {d}, mutation {i}: {diff}");
            }
            prev = root;
        }
    }
    // Most mutations are local: the tree is patched, not built again.
    assert!(patched * 2 > steps, "patched {patched} of {steps}");
}

/// E103-M4: change only how `el`'s own box is sized (nothing inherited, no
/// box made or dropped), keeping the rest of its `style` attribute.
fn resize(doc: &mut Document, el: NodeId, rng: &mut Rng) {
    let old = doc.get_attribute(el, "style").unwrap_or_default().to_string();
    let keep = old.split(";;").next().unwrap();
    let height = rng.pick(&["auto", "40px", "50%"]);
    let width = rng.pick(&["auto", "auto", "70%", "120px"]);
    let (pad, margin) = (rng.next(9), rng.next(9));
    let style = format!(
        "{keep};;padding-left: {pad}px; margin-bottom: {margin}px; height: {height}; width: {width}"
    );
    doc.set_attribute(el, "style", &style);
}

/// E103-M4: `Reflow` damage — the same boxes, laid out again — as a style
/// rule (not a changed node) would cause it.
#[test]
fn relayout_equals_layout_under_reflow_damage() {
    use starfish_style::RestyleDamage::Reflow;
    let sheets = [parse_stylesheet(CSS)];
    let vp = Viewport::from_width(400.0);
    let reused = || crate::cache::REUSED_BOXES.with(|c| c.get());
    let before = reused();
    for (d, html) in DOCS.iter().enumerate() {
        let mut rng = Rng(d as u64 + 77);
        let mut doc = parse(html);
        let mut styled = style_tree(&doc, &sheets);
        let none = LayoutDamage { nodes: &[], styles: &[] };
        let mut prev = relayout(None, Some(none), &doc, &styled, 400.0, &Fixed, &NoImages);
        for i in 0..100 {
            // Every fifth step changes the boxes, so the tree keeps moving.
            let els = nodes(&doc).0;
            let rebuild = i % 5 == 4 || els.is_empty();
            let (old_doc, old_styled) = (doc.clone(), styled);
            match rebuild {
                true => mutate(&mut doc, &mut rng),
                false => resize(&mut doc, rng.pick(&els), &mut rng),
            }
            styled = style_tree(&doc, &sheets);
            let styles = styled.damage_since(&old_styled);
            let nodes = changed(&doc, &old_doc);
            let reflow: Vec<_> = styles.iter().map(|d| (d.0, Reflow)).collect();
            let damage = match rebuild {
                true => LayoutDamage { nodes: &nodes, styles: &styles },
                false => {
                    // The premise: the boxes are the same.
                    let root_el = root_element(&doc).unwrap();
                    let built = build_box_tree(&doc, &styled, root_el, vp, &NoImages);
                    let kept = &prev.unlaid.as_ref().unwrap().root;
                    assert_eq!(first_difference(kept, &built), None, "document {d}, step {i}");
                    LayoutDamage { nodes: &[], styles: &reflow }
                }
            };
            let root = relayout(Some(prev), Some(damage), &doc, &styled, 400.0, &Fixed, &NoImages);
            let full = layout(&doc, &styled, 400.0, &Fixed, &NoImages);
            if let Some(diff) = first_difference(&root, &full) {
                panic!("document {d}, step {i}: {diff}");
            }
            prev = root;
        }
    }
    assert!(reused() - before > 300, "reused {}", reused() - before);
}

/// E103-M4: the boxes before the damage are taken from the frame before;
/// those after it too when the damaged box keeps its size, or when a box
/// around it does (a boundary).
#[test]
fn only_what_the_damage_moves_is_laid_out_again() {
    let sheets = [parse_stylesheet(
        "body { margin: 0 } p { margin: 0 } .box { height: 50px; overflow: hidden }",
    )];
    let html = "<body><p>a1</p><p>a2</p><div><p id=t>target</p><p>b1</p></div>\
        <div class=box><p id=u>in the box</p><p>c1</p></div><p>d1</p><p>d2</p></body>";
    let mut doc = parse(html);
    let mut styled = style_tree(&doc, &sheets);
    let none = LayoutDamage { nodes: &[], styles: &[] };
    let mut prev = relayout(None, Some(none), &doc, &styled, 400.0, &Fixed, &NoImages);
    let text_of = |doc: &Document, id: &str| {
        let el = nodes(doc).0.into_iter().find(|&e| doc.get_attribute(e, "id") == Some(id));
        doc.children(el.unwrap())[0]
    };
    let reused = || crate::cache::REUSED_BOXES.with(|c| c.get());
    // (the paragraph, its new text, the children taken from the frame before)
    let steps = [
        // Same height: a1, a2 | b1 | the box, d1, d2.
        ("t", "other", 6),
        // One line more: a1, a2 only — everything after moves down.
        ("t", "a text long enough to need a second line in four hundred px", 2),
        // In the box, one line more: a1, a2, the first div | d1, d2 (the box
        // is as high as it was); c1 moves.
        ("u", "a text long enough to need a second line in four hundred px", 5),
    ];
    for (id, text, taken) in steps {
        let old = doc.clone();
        let t = text_of(&doc, id);
        doc.set_character_data(t, text);
        let old_styled = std::mem::replace(&mut styled, style_tree(&doc, &sheets));
        let (nodes, styles) = (doc.changed_since(&old), styled.damage_since(&old_styled));
        let damage = LayoutDamage { nodes: &nodes, styles: &styles };
        let before = reused();
        let root = relayout(Some(prev), Some(damage), &doc, &styled, 400.0, &Fixed, &NoImages);
        assert_eq!(reused() - before, taken, "{id}: {text}");
        let full = layout(&doc, &styled, 400.0, &Fixed, &NoImages);
        assert_eq!(first_difference(&root, &full), None);
        prev = root;
    }
    // No damage: the frame before is the answer.
    let root = relayout(Some(prev), Some(none), &doc, &styled, 400.0, &Fixed, &NoImages);
    assert_eq!(first_difference(&root, &layout(&doc, &styled, 400.0, &Fixed, &NoImages)), None);
}

/// E206-M6: what `align-content` moved is not moved again, and a collapsed flex item is as
/// high as it was.
#[test]
fn a_box_its_container_moved_or_collapsed_is_laid_out_again() {
    let sheets = [parse_stylesheet(
        "p { margin: 0 } section { height: 90px; align-content: end } main { display: flex } main p { flex: 1 } \
         .c { visibility: collapse }",
    )];
    let html = "<body><section><div>a</div><div><p id=t>b</p></div></section>\
        <main><p id=c class=c>c<br>d</p><p id=u>e</p></main></body>";
    let mut doc = parse(html);
    let mut styled = style_tree(&doc, &sheets);
    let none = LayoutDamage { nodes: &[], styles: &[] };
    let mut prev = relayout(None, Some(none), &doc, &styled, 400.0, &Fixed, &NoImages);
    for id in ["t", "u", "t", "c", "c"] {
        let old = doc.clone();
        let el = nodes(&doc).0.into_iter().find(|&e| doc.get_attribute(e, "id") == Some(id));
        if id == "c" {
            // It comes and goes.
            let class = if doc.get_attribute(el.unwrap(), "class") == Some("c") { "" } else { "c" };
            doc.set_attribute(el.unwrap(), "class", class);
        } else {
            let text = doc.children(el.unwrap())[0];
            doc.set_character_data(text, "other");
            doc.append_text(el.unwrap(), " text");
        }
        let old_styled = std::mem::replace(&mut styled, style_tree(&doc, &sheets));
        let (nodes, styles) = (doc.changed_since(&old), styled.damage_since(&old_styled));
        let damage = LayoutDamage { nodes: &nodes, styles: &styles };
        let root = relayout(Some(prev), Some(damage), &doc, &styled, 400.0, &Fixed, &NoImages);
        assert_eq!(first_difference(&root, &layout(&doc, &styled, 400.0, &Fixed, &NoImages)), None, "{id}");
        prev = root;
    }
}

/// E208-M4: vertical lines are as long as the scroller around them is high, also where
/// only that changes.
#[test]
fn vertical_lines_follow_the_height_of_their_scroller() {
    let sheets = [parse_stylesheet(
        "section { height: 200px; overflow: scroll } .c { height: 50px } b { float: left } i { writing-mode: vertical-rl; display: block }",
    )];
    let mut doc = parse("<body><section id=s><div><b><i>some words on lines that go down</i></b></div></section></body>");
    let mut styled = style_tree(&doc, &sheets);
    let none = LayoutDamage { nodes: &[], styles: &[] };
    let prev = relayout(None, Some(none), &doc, &styled, 400.0, &Fixed, &NoImages);
    let old = doc.clone();
    let el = nodes(&doc).0.into_iter().find(|&e| doc.get_attribute(e, "id") == Some("s"));
    doc.set_attribute(el.unwrap(), "class", "c");
    let old_styled = std::mem::replace(&mut styled, style_tree(&doc, &sheets));
    let (nodes, styles) = (doc.changed_since(&old), styled.damage_since(&old_styled));
    let damage = LayoutDamage { nodes: &nodes, styles: &styles };
    let root = relayout(Some(prev), Some(damage), &doc, &styled, 400.0, &Fixed, &NoImages);
    assert_eq!(first_difference(&root, &layout(&doc, &styled, 400.0, &Fixed, &NoImages)), None);
}

/// E146-M3: a change below a `::first-letter` or in a ruby builds the box that is
/// made of it all again.
#[test]
fn a_first_letter_and_a_ruby_are_built_whole() {
    let sheets = [parse_stylesheet(CSS)];
    let vp = Viewport::from_width(400.0);
    // (E146-M7: and a list, whose later items count those put in before them.)
    let html = "<body><div class=fl><p>one</p></div>\
        <div>x <ruby>b<rt>r</rt>c<rt>s</rt></ruby></div>\
        <ol><li>1</li><section><div><li>2</li></div></section><li>3</li></ol>\
        <main style='list-style-type: decimal'><nav><b>x</b></nav><li>2</li></main>";
    for (tag, new) in [("p", "span"), ("rt", "div"), ("section", "li"), ("nav", "li")] {
        let mut doc = parse(html);
        let styled = style_tree(&doc, &sheets);
        let root_el = root_element(&doc).unwrap();
        let mut tree = build_box_tree(&doc, &styled, root_el, vp, &NoImages);
        let old = doc.clone();
        let el = nodes(&doc).0.into_iter().find(|&e| doc.tag_name(e) == Some(tag)).unwrap();
        let child = doc.create_element(new);
        doc.append_text(child, "new");
        doc.insert_before(el, child, doc.first_child(el)).unwrap();
        let styled = style_tree(&doc, &sheets);
        let nodes = changed(&doc, &old);
        let damage = LayoutDamage { nodes: &nodes, styles: &[] };
        patch_box_tree(&mut tree, damage, &doc, &styled, root_el, vp, &NoImages).unwrap();
        let built = build_box_tree(&doc, &styled, root_el, vp, &NoImages);
        assert_eq!(first_difference(&tree, &built), None, "{tag}");
    }
}

/// E146-M3: a block that comes or goes leaves those before it alone, a new width
/// of one those after it, and an attribute no box reads leaves them all.
#[test]
fn siblings_stay_when_one_is_added_or_resized() {
    let sheets = [parse_stylesheet("body, p { margin: 0 }")];
    // (The ones beside it and the first are walked: what is in them stays.)
    let mut doc = parse("<body><div><p>a</p><p>b</p></div><p>c</p><p>d</p><p>e</p></body>");
    let mut styled = style_tree(&doc, &sheets);
    let none = LayoutDamage { nodes: &[], styles: &[] };
    let mut prev = relayout(None, Some(none), &doc, &styled, 400.0, &Fixed, &NoImages);
    let reused = || crate::cache::REUSED_BOXES.with(|c| c.get());
    let new = doc.create_element("p");
    let steps: [(&dyn Fn(&mut Document), u64); 5] = [
        (&|d| d.append_child(body(d), new), 2 + 2),
        (&|d| d.set_attribute(d.children(body(d))[1], "style", "width: 50px"), 4),
        (&|d| d.set_attribute(d.children(body(d))[1], "data-x", "1"), 0), // nothing at all
        (&|d| d.detach(d.children(body(d))[2]), 1),
        (&|d| d.detach(new), 1 + 2),
    ];
    for (i, (step, taken)) in steps.into_iter().enumerate() {
        let (old, old_styled) = (doc.clone(), styled);
        step(&mut doc);
        styled = style_tree(&doc, &sheets);
        let (nodes, styles) = (changed(&doc, &old), styled.damage_since(&old_styled));
        let damage = LayoutDamage { nodes: &nodes, styles: &styles };
        let before = reused();
        let root = relayout(Some(prev), Some(damage), &doc, &styled, 400.0, &Fixed, &NoImages);
        assert_eq!(reused() - before, taken, "step {i}");
        let full = layout(&doc, &styled, 400.0, &Fixed, &NoImages);
        assert_eq!(first_difference(&root, &full), None, "step {i}");
        prev = root;
    }
}

/// E103-M4: an image that loads changes the layout with no damage.
#[test]
fn a_loaded_image_is_not_missed() {
    struct One(Option<(f32, f32)>);
    impl crate::ImageSource for One {
        fn intrinsic_size(&self, _src: &str) -> Option<(f32, f32)> {
            self.0
        }
    }
    let sheets = [parse_stylesheet("")];
    let mut doc = parse("<body><p>a <img src=a.png> b</p><p id=t>t</p></body>");
    let styled = style_tree(&doc, &sheets);
    let none = LayoutDamage { nodes: &[], styles: &[] };
    let prev = relayout(None, Some(none), &doc, &styled, 400.0, &Fixed, &One(None));
    let loaded = One(Some((30.0, 90.0)));
    let root = relayout(Some(prev), Some(none), &doc, &styled, 400.0, &Fixed, &loaded);
    assert_eq!(first_difference(&root, &layout(&doc, &styled, 400.0, &Fixed, &loaded)), None);
    // And with damage elsewhere.
    let old = doc.clone();
    let t = nodes(&doc).1.into_iter().find(|&t| doc.kind(t) == &NodeKind::Text("t".into()));
    doc.set_character_data(t.unwrap(), "u");
    let styled = style_tree(&doc, &sheets);
    let nodes = doc.changed_since(&old);
    let damage = LayoutDamage { nodes: &nodes, styles: &[] };
    let bigger = One(Some((30.0, 120.0)));
    let root = relayout(Some(root), Some(damage), &doc, &styled, 400.0, &Fixed, &bigger);
    assert_eq!(first_difference(&root, &layout(&doc, &styled, 400.0, &Fixed, &bigger)), None);
}

/// E103-M4: a node between `display: none` siblings leaves its parent: only
/// the siblings are listed (their links), and they have no box.
#[test]
fn a_node_removed_between_hidden_siblings_leaves_no_box() {
    let sheets = [parse_stylesheet(CSS)];
    let html = "<body><div><p class=hide>h1</p><p>gone</p><p class=hide>h2</p></div><p>x</p>";
    let mut doc = parse(html);
    let styled = style_tree(&doc, &sheets);
    let none = LayoutDamage { nodes: &[], styles: &[] };
    let prev = relayout(None, Some(none), &doc, &styled, 400.0, &Fixed, &NoImages);
    let old = doc.clone();
    let gone = nodes(&doc).1.into_iter().find(|&t| doc.kind(t) == &NodeKind::Text("gone".into()));
    doc.detach(doc.parent(gone.unwrap()).unwrap());
    let old_styled = styled;
    let styled = style_tree(&doc, &sheets);
    let (nodes, styles) = (doc.changed_since(&old), styled.damage_since(&old_styled));
    let damage = LayoutDamage { nodes: &nodes, styles: &styles };
    let root = relayout(Some(prev), Some(damage), &doc, &styled, 400.0, &Fixed, &NoImages);
    assert_eq!(first_difference(&root, &layout(&doc, &styled, 400.0, &Fixed, &NoImages)), None);
}

#[test]
fn only_the_damaged_block_is_built_again() {
    let sheets = [parse_stylesheet(CSS)];
    let mut doc = parse("<body><div><p>one</p><p>two <b>bold</b></p></div><div>other</div>");
    let styled = style_tree(&doc, &sheets);
    let vp = Viewport::from_width(400.0);
    let root_el = root_element(&doc).unwrap();
    let mut tree = build_box_tree(&doc, &styled, root_el, vp, &NoImages);
    // Mark every box; a box built again loses the mark.
    fn mark(b: &mut crate::LayoutBox) {
        b.deco_trail = 1.0;
        b.children.iter_mut().for_each(mark);
    }
    mark(&mut tree);

    let old = doc.clone();
    let bold = nodes(&doc).1.into_iter().find(|&t| doc.kind(t) == &NodeKind::Text("bold".into()));
    doc.set_character_data(bold.unwrap(), "BOLD");
    let styled = style_tree(&doc, &sheets);
    let nodes = doc.changed_since(&old);
    let damage = LayoutDamage { nodes: &nodes, styles: &[] };
    assert!(patch_box_tree(&mut tree, damage, &doc, &styled, root_el, vp, &NoImages).is_some());

    let (mut fresh, mut kept) = (Vec::new(), 0);
    tree.walk(&mut |b| match b.deco_trail == 0.0 {
        true => fresh.push((b.kind, b.text.clone())),
        false => kept += 1,
    });
    // The second <p>, its text, <b> and its text; everything else is kept.
    assert_eq!(fresh.len(), 4, "{fresh:?}");
    assert!(fresh.iter().any(|f| f.1.as_deref() == Some("BOLD")));
    assert_eq!(kept, 7); // html, body, div, p, "one", div, "other"
}

/// E108-M4: nested containers keep what they measured: after a change in one
/// item only it and the items around it are measured again. An image that
/// got its size damages its element (no other damage is given).
#[test]
fn measurements_and_image_sizes_carry_over() {
    struct Sized(std::cell::Cell<f32>);
    impl crate::ImageSource for Sized {
        fn intrinsic_size(&self, src: &str) -> Option<(f32, f32)> {
            let w = self.0.get();
            (src == "a.png" && w > 0.0).then_some((w, w))
        }
    }
    let sheets = [parse_stylesheet("body { margin: 0 } .c { display: flex; flex-direction: column }")];
    let item = |i: usize| format!("<div class=c><div class=c><p>{i}</p><p>x</p></div></div>");
    let items: String = (0..20).map(item).collect();
    let html = format!("<body><p>top</p><div class=c>{items}<div><img src=a.png></div></div><p>end</p></body>");
    let mut doc = parse(&html);
    let styled = style_tree(&doc, &sheets);
    let images = Sized(Default::default());
    let measured = || crate::cache::MEASURE_UNCACHED_CALLS.with(|c| c.replace(0));
    let none = LayoutDamage { nodes: &[], styles: &[] };
    let prev = relayout(None, Some(none), &doc, &styled, 400.0, &Fixed, &images);
    let all = measured();

    let old = doc.clone();
    let text = nodes(&doc).1.into_iter().find(|&t| matches!(doc.kind(t), NodeKind::Text(s) if s == "7"));
    doc.set_character_data(text.unwrap(), "seven");
    let changed = doc.changed_since(&old);
    let damage = LayoutDamage { nodes: &changed, styles: &[] };
    let prev = relayout(Some(prev), Some(damage), &doc, &styled, 400.0, &Fixed, &images);
    let again = measured();
    // `STARFISH_CHECK_INCREMENTAL` lays out in full besides.
    let few = |again: u64| again * 10 < all || crate::check_incremental();
    assert!(few(again), "{again} of {all} measured again");
    assert_eq!(first_difference(&prev, &layout(&doc, &styled, 400.0, &Fixed, &images)), None);

    images.0.set(50.0);
    measured();
    let root = relayout(Some(prev), Some(none), &doc, &styled, 400.0, &Fixed, &images);
    let again = measured();
    assert!(few(again), "{again} of {all} measured again for the image");
    assert_eq!(first_difference(&root, &layout(&doc, &styled, 400.0, &Fixed, &images)), None);
}
