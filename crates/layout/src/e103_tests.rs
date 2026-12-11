//! E103-M3: `relayout` on a kept box tree equals `layout`, under random
//! mutations.

use crate::boxtree::{build_box_tree, patch_box_tree};
use crate::measure::{NoImages, TextMeasurer};
use crate::{first_difference, layout, relayout, root_element, LayoutDamage};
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
    .q::before { content: 'q' } .fl::first-letter { font-size: 40px } \
    li.m::marker { content: '>' }";

const CLASSES: [&str; 18] = [
    "", "hide", "inl", "blk", "ib", "flex", "grid", "cont", "flt", "abs", "pre", "upper", "big",
    "red", "cell", "nolist", "q fl", "m",
];

const DOCS: [&str; 3] = [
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
     <rt>rt</rt></ruby></div><p>img <img src=a.png> <input value=v> <br> end</p></body>",
    // Flex, grid, floats, positioned boxes, display: contents.
    "<body><div class=flex><span>f1</span> <div>f2 <b>b</b></div>text<a>f3</a><img src=x.png>\
     </div><div class=grid><div>g1</div><span>g2 <i>i</i></span><p>g3</p><div class=cont><div>c1\
     </div><span>c2</span></div></div><div><div class=flt>float</div><p>beside the float <span \
     class=abs>abs</span> more</p><span><span class=flt>f in inline</span> x <div>split</div> y\
     </span></div><ul class=flex><li>fi1</li><li><span>fi2</span></li></ul><div class=ib>ib \
     <div>in ib</div></div></body>",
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
    }
    (elements, texts)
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

#[test]
fn relayout_equals_layout_under_random_mutations() {
    let sheets = [parse_stylesheet(CSS)];
    let vp = Viewport::from_width(400.0);
    let (mut patched, mut steps) = (0, 0);
    for (d, html) in DOCS.iter().enumerate() {
        let mut rng = Rng(d as u64 + 1);
        let mut doc = parse(html);
        let mut styled = style_tree(&doc, &sheets);
        let none = LayoutDamage { nodes: &[], styles: &[] };
        let mut prev = relayout(None, Some(none), &doc, &styled, 400.0, &Fixed, &NoImages);
        for i in 0..100 {
            let (old_doc, old_styled) = (doc.clone(), styled);
            mutate(&mut doc, &mut rng);
            styled = style_tree(&doc, &sheets);
            let (nodes, styles) = (doc.changed_since(&old_doc), styled.damage_since(&old_styled));
            let damage = LayoutDamage { nodes: &nodes, styles: &styles };

            // The kept tree, patched, is the tree built from scratch.
            let root_el = root_element(&doc).unwrap();
            let mut kept = prev.unlaid.clone().unwrap().root;
            steps += 1;
            if patch_box_tree(&mut kept, damage, &doc, &styled, root_el, vp, &NoImages) {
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
    assert!(patch_box_tree(&mut tree, damage, &doc, &styled, root_el, vp, &NoImages));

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
