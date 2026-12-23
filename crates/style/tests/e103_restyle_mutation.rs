//! E103-M2: `restyle_mutation` against the full cascade under random
//! mutations, and the property table of `ComputedStyle::damage`.

use std::collections::HashMap;

use starfish_css::{parse_stylesheet, Stylesheet};
use starfish_dom::{Document, NodeId, NodeKind, ShadowMode};
use starfish_style::{
    apply_animations, restyle_mutation, style_tree_vp, RestyleDamage, StyledTree, Viewport,
    REFLOW_FIELDS, REPAINT_FIELDS,
};

/// A small deterministic generator (no `rand` dependency).
struct Rng(u64);

impl Rng {
    fn below(&mut self, n: usize) -> usize {
        self.0 = self.0.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        ((self.0 >> 33) as usize) % n
    }

    fn pick<T: Copy>(&mut self, of: &[T]) -> T {
        of[self.below(of.len())]
    }
}

const AT: f32 = 0.5;

/// The styles as `Page` makes them (no transitions: there is no from-tree).
fn full(doc: &Document, sheets: &[Stylesheet], vp: Viewport) -> StyledTree {
    let mut tree = style_tree_vp(doc, sheets, vp);
    apply_animations(doc, sheets, &mut tree, AT, vp);
    tree
}

fn connected(doc: &Document, n: NodeId) -> bool {
    std::iter::successors(Some(n), |&c| doc.parent(c)).last() == Some(doc.root())
}

/// The nodes below `<body>` that are in the tree.
fn nodes(doc: &Document) -> (NodeId, Vec<NodeId>, Vec<NodeId>) {
    let all = (0..doc.node_count()).map(NodeId::from_index);
    let body = all.clone().find(|&n| doc.tag_name(n) == Some("body")).unwrap();
    let under = |&n: &NodeId| {
        n != body && std::iter::successors(Some(n), |&c| doc.parent(c)).any(|a| a == body)
    };
    let inside: Vec<NodeId> = all.filter(under).filter(|&n| connected(doc, n)).collect();
    let is_el = |n: &&NodeId| doc.tag_name(**n).is_some();
    let is_text = |n: &&NodeId| matches!(doc.kind(**n), NodeKind::Text(_));
    let texts = inside.iter().filter(is_text).copied().collect();
    (body, inside.iter().filter(is_el).copied().collect(), texts)
}

fn mutate(doc: &mut Document, rng: &mut Rng) {
    const CLASSES: [&str; 8] = ["a", "b", "c", "d", "a b", "c d", "e", ""];
    const STYLES: [&str; 6] = [
        "color: red",
        "padding-left: 7px",
        "display: none",
        "font-size: 20px",
        "float: left; width: 50%",
        "",
    ];
    const ATTRS: [(&str, &str); 8] = [
        ("id", "x"),
        ("id", "y"),
        ("title", "t"),
        ("lang", "fr"),
        ("dir", "auto"),
        ("dir", "rtl"),
        ("hidden", ""),
        ("data-k", "v"),
    ];
    const TAGS: [&str; 5] = ["p", "span", "li", "div", "q"];
    let (body, elements, texts) = nodes(doc);
    let parent = rng.pick(&[&elements[..], &[body]].concat());
    let el = (!elements.is_empty()).then(|| rng.pick(&[&elements[..], &[body]].concat()));
    match (rng.below(10), el) {
        (0..=2, Some(el)) => doc.set_attribute(el, "class", rng.pick(&CLASSES)),
        (3, Some(el)) => doc.set_attribute(el, "style", rng.pick(&STYLES)),
        (4, Some(el)) => {
            let (name, value) = rng.pick(&ATTRS);
            match rng.below(3) {
                0 => drop(doc.remove_attribute(el, name)),
                _ => doc.set_attribute(el, name, value),
            }
        }
        (5, _) if !texts.is_empty() => {
            let text = ["", "x", "\u{5d0}\u{5d1}", "more text"];
            doc.set_character_data(rng.pick(&texts), rng.pick(&text));
        }
        (6, _) => drop(doc.append_text(parent, "t")),
        (7, Some(el)) if el != body => doc.detach(el),
        (8, Some(el)) if el != body => {
            // Move: not into its own subtree.
            let inside = std::iter::successors(Some(parent), |&c| doc.parent(c)).any(|a| a == el);
            if !inside {
                doc.detach(el);
                let before = doc.children(parent).first().copied().filter(|_| rng.below(2) == 0);
                doc.insert_before(parent, el, before).unwrap();
            }
        }
        _ => {
            let new = doc.create_element(rng.pick(&TAGS));
            doc.set_attribute(new, "class", rng.pick(&CLASSES));
            let text = doc.create_text("n");
            doc.append_child(new, text);
            let kids = doc.children(parent);
            let before = (!kids.is_empty()).then(|| rng.pick(&kids)).filter(|_| rng.below(2) == 0);
            doc.insert_before(parent, new, before).unwrap();
        }
    }
}

/// 200 random mutations of `html` styled by `css`: after each, a
/// `restyle_mutation` that answers equals the full cascade (the tree and the
/// damage list). Returns how many answered.
fn run(html: &str, css: &str, seed: u64) -> usize {
    let mut doc = starfish_html::parse(html);
    // E154-M5: an `<i class=host>` has a shadow tree: a `<slot>` in a `<b>`.
    let all = (0..doc.node_count()).map(NodeId::from_index);
    for t in all.filter(|&n| doc.tag_name(n) == Some("i")).collect::<Vec<_>>() {
        if doc.get_attribute(t, "class") != Some("host") {
            continue;
        }
        let root = doc.attach_shadow(t, ShadowMode::Open);
        let (style, b, slot) =
            (doc.create_element("style"), doc.create_element("b"), doc.create_element("slot"));
        doc.append_text(style, ":host(.a) { color: red } ::slotted(.b) { margin: 1px } .c { top: 1px }");
        doc.append_child(root, style);
        doc.append_child(root, b);
        doc.append_child(b, slot);
    }
    let sheets = [parse_stylesheet(css)];
    let vp = Viewport::from_width(800.0);
    let mut rng = Rng(seed);
    let mut tree = full(&doc, &sheets, vp);
    let mut answered = 0;
    for step in 0..200 {
        let old = doc.clone();
        // E139-M23: some frames have several.
        for _ in 0..if step % 6 == 5 { 4 } else { 1 } {
            mutate(&mut doc, &mut rng);
        }
        // E154-M5
        let popovers = nodes(&doc).1.into_iter().filter(|&n| doc.get_attribute(n, "popover").is_some());
        if let Some(n) = popovers.collect::<Vec<_>>().first().filter(|_| rng.below(4) == 0) {
            match rng.below(2) {
                0 => doc.set_popover_open(*n, !doc.is_popover_open(*n)),
                _ => doc.set_in_top_layer(*n, !doc.is_modal(*n)),
            }
        }
        let was = |n: NodeId| (n.index() < old.node_count()).then(|| old.node(n).clone());
        let changed: HashMap<_, _> =
            doc.changed_since(&old).into_iter().map(|n| (n, was(n))).collect();
        let expected = full(&doc, &sheets, vp);
        let before = full(&old, &sheets, vp);
        match restyle_mutation(&doc, &sheets, vp, &mut tree, &changed, Some(AT), None).map(|r| r.0) {
            Some(damage) => {
                answered += 1;
                if let Some(d) = tree.first_difference(&expected) {
                    panic!("seed {seed} step {step}: {d}");
                }
                assert!(tree == expected, "seed {seed} step {step}");
                assert_eq!(damage, expected.damage_since(&before), "seed {seed} step {step}");
            }
            None => {
                assert!(tree == before, "seed {seed} step {step}: a refusal changed the tree");
                tree = expected;
            }
        }
    }
    answered
}

const HTML: [&str; 11] = [
    "<html><body><div class=a id=x><p class=b>one <span class=c>two</span></p>\
     <p>three</p><ul><li>1</li><li class=a>2</li><li>3</li><li>4</li></ul></div>\
     <div class=d><span>s</span><i>i</i><b></b></div><p class='c d'>tail</p></body></html>",
    "<!DOCTYPE html><html><body><table border=1><tr><td>a</td><td class=a>b</td></tr>\
     <tr><td>c</td><td>d</td></tr></table><div dir=auto><p>text</p><span>x</span></div>\
     <ol><li class=b>1</li><li>2</li></ol><p lang=en>en <q>quote</q></p>\
     <div class=e><input><a href=x>l</a></div></body></html>",
    "<html><body><section class=a><h1>t</h1><div class=b><div class=c><p>deep</p>\
     <p class=d>deeper <em>em</em></p></div></div><p></p></section>\
     <section class=b><p class=a>x</p><p class=b>y</p><p class=c>z</p></section></body></html>",
    // E139-M18: siblings that stay (no `:has()`, which reads them all).
    "<html><body><div class=a><p>1</p><p class=b>2</p><span>3</span><p>4</p><li>5</li></div>\
     <ul class=d><li>1</li><li class=a>2</li><li>3</li><li>4</li></ul></body></html>",
    // E139-M23
    "<html><body><ul class=a><li>1</li><li class=b>2</li><li class=c>3</li><li>4</li></ul>\
     <div class=b><p>1</p><span class=a>2</span><p class=c>3</p><i>4</i><p>5</p></div>\
     </body></html>",
    "<html><body><div class=a><p class=a>1</p><p class=b>2</p><p class=c>3</p><p>4</p></div>\
     <section class=d><p>1</p><li class=b>2</li><p>3</p></section></body></html>",
    // E154-M5: a shadow tree beside the rest.
    "<html><body><div class=a><p class=a>1</p><p class=b>2</p><p class=c>3</p><p>4</p></div>\
     <div class=b><p>5</p><i class=host><span class=b>6</span>7</i><p class=d>8</p></div>\
     <ul class=d><li>9</li><li class=a>10</li></ul></body></html>",
    // E154-M5: `:nth-child(… of S)`.
    "<html><body><ul class=a><li>1</li><li class=b>2</li><li class=c>3</li><li>4</li></ul>\
     <div class=b><p>1</p><span class=a>2</span><p class=c>3</p><i>4</i><p>5</p></div>\
     </body></html>",
    // E154-M5: counters, quotes and popovers beside what changes.
    "<html><body><pre class=a><code>1</code><code class=b>2</code><code>3</code></pre>\
     <div class=b><q>a <q class=c>b</q></q><p popover>5</p><p class=c>6</p><q>c</q></div>\
     <div popover class=d><p>7</p></div><p>8</p><pre><code>9</code></pre></body></html>",
    // E154-M5: what the arguments of `:has()` read.
    "<html><body><div class=a><p class=b>1 <span class=c>2</span></p><p>3</p></div>\
     <section><div class=d><li>4</li><li class=c id=x>5</li></div><p title=t>6</p></section>\
     </body></html>",
    "<html><body><div class=a><p class=b>1 <span class=c>2</span></p><p>3</p></div>\
     <section><div class=d><input><li class=c id=x></li></div><p title=t>6</p></section>\
     </body></html>",
];

const CSS: [&str; 11] = [
    // Combinators and structural pseudo-classes.
    ".a .b { color: red } .a > p { margin-left: 4px } .b + p { color: green }
     .a ~ .d span { font-size: 20px } li:nth-child(2n) { background-color: silver }
     li:first-child { font-weight: bold } li:last-child { padding-left: 3px }
     p:only-child { color: blue } b:empty { display: block } .d > :nth-last-child(2) { color: teal }
     #x p { text-indent: 2px } .c.d { border-top: 1px solid red } [title] + * { opacity: 0.5 }
     .e::before { content: 'e' } :not(.a) > .c { letter-spacing: 1px }
     p:has(> .c) { outline: 1px solid red } li:has(+ .a) { color: maroon }
     div:has(span:first-child) { border-left: 2px solid } ul:has(.b .e, [title]) { width: 90% }
     .a:has(.e) > p { text-align: right } li:not(.b):has(span) + li i { color: fuchsia }",
    // Attribute-reading pseudo-classes, hints, quotes, counters.
    "td.a + td { color: red } :lang(fr) > span { color: blue } [hidden] ~ p { margin-top: 9px }
     ol { counter-reset: n } ol > li { counter-increment: n } ol > li::before { content: counter(n) }
     .e a:any-link { color: purple } input:placeholder-shown + a { padding: 2px }
     .b:first-of-type { font-style: italic } p:empty { height: 5px } .c > .d { float: left }
     :is(.a, .b) > p { text-decoration: underline } tr:nth-of-type(2) td { padding: 6px }",
    // Inheritance, custom properties, animations, `:where`, deep descendants.
    "@keyframes k { from { opacity: 0 } to { opacity: 1 } }
     .a { --w: 3px; font-size: 18px } .a p { padding-left: var(--w) } .d { animation: k 1s }
     section.b > p:nth-child(odd) { color: red } .c p + p { margin-top: 1em }
     :where(.a, .c) em { font-weight: bold } section:first-child h1 { font-size: 2em }
     .b .c .d { color: navy } p:empty + section p { color: olive } [data-k] p { color: gray }
     h1::before { counter-increment: h 2; content: counter(h) }
     .e > * { display: inline-block } .a.b { width: 50% } h1 ~ p { line-height: 2 }",
    ".a + .b span { color: red } p:first-child { color: blue } p ~ li { margin-left: 4px }
     li:not(:last-child) { padding: 2px } div > :nth-child(3) p { color: teal }
     :is(p:only-of-type, .c) { opacity: 0.5 } .d + * > * { font-size: 20px }",
    "li:last-child { color: red } p:nth-of-type(2n+1) { color: blue } .a ~ .c { opacity: 0.5 }
     .b + * + p { padding: 2px } :not(:nth-last-child(2)) > span { color: teal }
     p:last-of-type ~ i { margin: 1px } span:only-of-type b { color: red }
     .d:has(b) { width: 9px }",
    ".a + .b ~ .c > * { color: red } p:nth-last-of-type(2) { color: blue } .b ~ p { opacity: 0.5 }
     .d:not(:only-child, .c + *) { padding: 1px } li:nth-child(-n + 2) span { color: teal }
     :is(.a ~ .d, .b:first-child) + p { margin: 2px } .c:has(+ .b) { height: 3px }",
    ":host { color: red } .a .b { color: green } .a + .b { padding: 2px } .d > * { font-size: 20px }
     p:first-child { color: blue } .b p ~ p { opacity: 0.5 } .c b { margin: 1px }",
    ":nth-child(2 of .a, .b) { color: red } li:nth-last-child(1 of :not(.c)) { padding: 2px }
     :nth-child(odd of .a + *) span { opacity: 0.5 } .d > :nth-child(1 of [title]) ~ p { margin: 3px }
     :not(:nth-child(1 of .b .c)) > i { color: teal }",
    "pre { counter-reset: line } code::before { counter-increment: line; content: counter(line) }
     .a code { color: red } .b.a code::before { content: 'x' } .c::after { content: close-quote }
     .d > code::before { color: teal } :popover-open { color: red } :popover-open + p { top: 1px }
     .b :popover-open > p, :not(:popover-open) > .c { margin: 2px } div:has(> :popover-open) { width: 9px }
     :modal { left: 1px } :modal ~ p { right: 1px }",
    "body:has(.a .c) p { color: red } div:has(> .b) > * { padding: 1px } :has(#x) + p { top: 2px }
     section:has([title]) li { margin: 3px } .d:has(q.e) { width: 5px } .a:has(li) span { left: 4px }",
    "body:has(li:empty) p { color: red } div:has(> .b + .c) > * { padding: 1px }
     :has(:placeholder-shown) + p { top: 2px } section:has(p:first-child) li { margin: 3px }
     :has(+ .c) span { left: 4px } .a:has(:is(.b, .d) .c:lang(fr)) { width: 5px }",
];

#[test]
fn random_mutations_equal_the_full_cascade() {
    for (i, (html, css)) in HTML.iter().zip(CSS).enumerate() {
        // `E103_SEEDS=50` for a longer run.
        let seeds = std::env::var("E103_SEEDS").ok().and_then(|s| s.parse().ok()).unwrap_or(3);
        let answered: usize = (1..=seeds).map(|seed| run(html, css, seed * 7 + i as u64)).sum();
        println!("document {i}: {answered} of {} answered", seeds * 200);
        // Most mutations are answered (the rest restyle in full).
        assert!(answered > seeds as usize * 100, "document {i}: {answered} answered");
    }
}

/// `property: value` (on a `<p>`), the damage of adding it.
const DAMAGE: &[(&str, RestyleDamage)] = {
    use RestyleDamage::{Rebuild, Reflow, Repaint};
    &[
        ("color: red", Repaint),
        ("background-color: #123", Reflow), // transparent → opaque
        ("border-color: red", Repaint),
        ("border-radius: 3px", Repaint),
        ("box-shadow: 1px 1px red", Repaint),
        ("text-shadow: 1px 1px red", Repaint),
        ("outline: 1px solid red", Repaint),
        ("opacity: 0.5", Repaint),
        ("transform: scale(2)", Rebuild),
        ("filter: blur(1px)", Rebuild),
        ("mix-blend-mode: multiply", Repaint),
        ("z-index: 2", Repaint),
        ("visibility: hidden", Repaint),
        ("cursor: pointer", Repaint),
        ("pointer-events: none", Repaint),
        ("text-decoration-color: red", Repaint),
        ("caret-color: red", Repaint),
        ("clip-path: circle(5px)", Repaint),
        ("width: 10px", Reflow),
        ("height: 10px", Reflow),
        ("min-width: 10px", Reflow),
        ("max-height: 10px", Reflow),
        ("margin-top: 3px", Reflow),
        ("padding-left: 7px", Reflow),
        ("border-top: 2px solid red", Reflow),
        ("box-sizing: border-box", Reflow),
        ("font-size: 30px", Reflow),
        ("font-weight: bold", Reflow),
        ("font-style: italic", Reflow),
        ("font-family: monospace", Reflow),
        ("line-height: 3", Reflow),
        ("text-align: center", Reflow),
        ("text-indent: 5px", Reflow),
        ("letter-spacing: 2px", Reflow),
        ("word-spacing: 2px", Reflow),
        ("vertical-align: top", Reflow),
        ("text-decoration: underline", Reflow),
        ("background-image: linear-gradient(red, blue)", Reflow),
        ("top: 3px", Reflow),
        ("flex-grow: 2", Reflow),
        ("align-self: center", Reflow),
        ("row-gap: 3px", Reflow),
        ("display: none", Rebuild),
        ("display: flex", Rebuild),
        ("position: absolute", Rebuild),
        ("float: left", Rebuild),
        ("clear: both", Rebuild),
        ("white-space: pre", Rebuild),
        ("text-transform: uppercase", Rebuild),
        ("list-style-type: square", Rebuild),
        ("overflow: hidden", Rebuild),
        ("direction: rtl", Rebuild),
        ("writing-mode: vertical-rl", Rebuild),
        ("column-count: 2", Rebuild),
        ("grid-template-columns: 1fr 1fr", Rebuild),
        ("counter-reset: n", Rebuild),
        ("color: red; width: 10px", Reflow),
        ("width: 10px; float: left", Rebuild),
    ]
};

#[test]
fn damage_by_property() {
    let style = |decl: &str| {
        let doc = starfish_html::parse(&format!("<p style='{decl}'>x</p>"));
        let all = (0..doc.node_count()).map(NodeId::from_index);
        let p = all.clone().find(|&n| doc.tag_name(n) == Some("p")).unwrap();
        style_tree_vp(&doc, &[], Viewport::from_width(800.0)).computed(p).clone()
    };
    let plain = style("");
    assert_eq!(plain.damage(&plain), RestyleDamage::None);
    for &(decl, expected) in DAMAGE {
        let changed = style(decl);
        assert_ne!(changed, plain, "`{decl}` changes nothing");
        assert_eq!(changed.damage(&plain), expected, "adding `{decl}`");
        assert_eq!(plain.damage(&changed), expected, "removing `{decl}`");
    }
    // E108-M7: without a transform, the box holds no fixed boxes.
    let turned = |v: &str| style(&format!("transform: {v}"));
    assert_eq!(turned("scale(2)").damage(&turned("scale(1)")), RestyleDamage::Repaint);
    // A background colour that stays opaque is paint only.
    assert_eq!(
        style("background-color: red").damage(&style("background-color: blue")),
        RestyleDamage::Repaint
    );
    // The two lists name each field once.
    let mut names: Vec<&str> = REPAINT_FIELDS.iter().chain(REFLOW_FIELDS).copied().collect();
    names.sort_unstable();
    let count = names.len();
    names.dedup();
    assert_eq!(names.len(), count);
}
