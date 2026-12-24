//! E103-M2: `restyle_mutation` against the full cascade under random
//! mutations, and the property table of `ComputedStyle::damage`.

use std::collections::HashMap;

use starfish_css::{parse_stylesheet, Stylesheet};
use starfish_dom::{Document, Interaction, NodeId, NodeKind, ShadowMode};
use starfish_style::{
    apply_animations, prepare_restyle, restyle_interaction, restyle_mutation, style_tree_vp, RestyleDamage, StyledTree, Viewport,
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
    prepare_restyle(doc, sheets, vp, &mut tree);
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

/// E155-M1: a shadow tree for `host`.
fn shadow(doc: &mut Document, host: NodeId, kind: usize) {
    const CSS: [&str; 4] = [
        ":host(:hover) b { color: red } ::slotted(.b) { color: gray } p:hover { top: 1px }
         b:hover ::slotted(*) { top: 2px } :host(:focus-within) p { left: 1px } b:hover + p { left: 2px }
         :host(.a:active) { right: 1px } p:hover::before { content: 'z' }",
        ":host(.a) { color: red } ::slotted(.b) { margin: 1px } .c { top: 1px } .a .c { left: 1px }",
        ":host { font-size: 20px } :host(.b) p { color: teal } slot[name=s]::slotted(*) { top: 2px }
         .c ::slotted(p) { left: 2px } p::before { content: 'x' } ::slotted(.a)::after { content: 'y' }",
        ":host([title]) b { color: olive } :host(:has(.c)) b { top: 3px } b:has(.d) + p { left: 3px }
         p:first-child { color: gray } :host-x { top: 9px } ::slotted(:first-child) { right: 3px }",
    ];
    let root = doc.attach_shadow(host, ShadowMode::Open);
    let [style, b, slot, p] = ["style", "b", "slot", "p"].map(|t| doc.create_element(t));
    doc.append_text(style, CSS[kind % 4]);
    for (parent, child) in [(root, style), (root, b), (b, slot), (root, p)] {
        doc.append_child(parent, child);
    }
}

/// E155-M1: a random change of what shadow trees and their slots are about.
fn mutate_shadow(doc: &mut Document, rng: &mut Rng) {
    let (_, elements, _) = nodes(doc);
    if elements.is_empty() {
        return;
    }
    let el = rng.pick(&elements);
    let slots: Vec<NodeId> = elements.iter().copied().filter(|&n| doc.tag_name(n) == Some("slot")).collect();
    let hosts: Vec<NodeId> = elements.iter().copied().filter(|&n| doc.shadow_root(n).is_some()).collect();
    match rng.below(9) {
        0 if hosts.len() < 6 && !matches!(doc.tag_name(el), Some("style" | "slot")) => {
            shadow(doc, el, rng.below(4))
        }
        1 | 2 if !hosts.is_empty() => {
            let kids = doc.children(rng.pick(&hosts));
            let kids: Vec<NodeId> = kids.into_iter().filter(|&n| doc.tag_name(n).is_some()).collect();
            if !kids.is_empty() {
                doc.set_attribute(rng.pick(&kids), "slot", rng.pick(&["s", "", "t"]));
            }
        }
        3 if !slots.is_empty() => doc.set_attribute(rng.pick(&slots), "name", rng.pick(&["s", "", "t"])),
        4 if !hosts.is_empty() => {
            let slot = doc.create_element("slot");
            doc.set_attribute(slot, "name", rng.pick(&["s", "", "t"]));
            let fallback = doc.create_element("p");
            doc.append_child(slot, fallback);
            let root = doc.shadow_root(rng.pick(&hosts)).unwrap();
            let before = doc.children(root).first().copied().filter(|_| rng.below(2) == 0);
            doc.insert_before(root, slot, before).unwrap();
        }
        5 if !hosts.is_empty() => {
            let root = doc.shadow_root(rng.pick(&hosts)).unwrap();
            let style = doc.create_element("style");
            doc.append_text(style, rng.pick(&["p { bottom: 1px }", ":host { bottom: 2px }", "b { }"]));
            doc.append_child(root, style);
        }
        6 if !hosts.is_empty() => {
            // The CSSOM of one tree.
            let mut cssom = doc.cssom().clone();
            let root = doc.shadow_root(rng.pick(&hosts)).unwrap();
            cssom.adopted.insert(root, vec![rng.pick(&["p { bottom: 3px }", "* { bottom: 4px }"]).to_string()]);
            doc.set_cssom(cssom);
        }
        _ => {
            // Into a host, or out of one.
            let to = if hosts.is_empty() { el } else { rng.pick(&hosts) };
            let up = std::iter::successors(Some(to), |&c| doc.parent(c)).any(|a| a == el);
            if !up && doc.parent(el).is_some() {
                doc.detach(el);
                doc.append_child(to, el);
            }
        }
    }
}

/// E155-M1: what is under the pointer or has the focus, in shadow trees and out of them.
#[test]
fn interaction_in_shadow_trees_equals_the_full_cascade() {
    let sheets = [parse_stylesheet(
        "div:hover p { color: blue } i:hover { top: 5px } p:focus { left: 5px } .a:hover + * { right: 5px }
         i:focus-within { bottom: 5px } span:active { color: lime }
         @scope (div) to (.b) { p:hover { margin: 1px } i:hover * { padding: 2px } }",
    )];
    let vp = Viewport::from_width(800.0);
    let (mut answered, mut asked) = (0, 0);
    for seed in 0..60 {
        let mut rng = Rng(seed + 7);
        let mut doc = starfish_html::parse(HTML[[6, 11, 12][seed as usize % 3]]);
        for _ in 0..12 {
            mutate_shadow(&mut doc, &mut rng);
        }
        let elements = nodes(&doc).1;
        let mut tree = full(&doc, &sheets, vp);
        for step in 0..60 {
            let old = doc.interaction();
            let mut some = |was| match rng.below(3) {
                0 => was,
                1 => None,
                _ => Some(rng.pick(&elements)),
            };
            let (hover, active, focus) = (some(old.hover), some(old.active), some(old.focus));
            doc.set_interaction(Interaction { hover, active, focus, ..old });
            let expected = full(&doc, &sheets, vp);
            asked += 1;
            match restyle_interaction(&doc, &sheets, vp, &mut tree, old, Some(AT), None) {
                Some(_) => answered += 1,
                None => tree = expected.clone(),
            }
            if let Some(d) = tree.first_difference(&expected) {
                panic!("seed {seed} step {step}: {d}");
            }
        }
    }
    assert!(answered * 10 > asked * 9, "{answered} of {asked}");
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
        shadow(&mut doc, t, 1);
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
        if doc.has_shadow_trees() && step % 3 == 0 {
            mutate_shadow(&mut doc, &mut rng);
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

const HTML: [&str; 17] = [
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
    // E155-M1: more shadow trees, one in another.
    "<html><body><div class=a><i class=host><p class=b>1</p><span class=a slot=s>2</span></i></div>\
     <i class=host><li>3</li><i class=host><p>4</p></i></i><p class=c>5</p></body></html>",
    "<html><body><i class=host><p class=b>1</p><span class=a slot=s>2 <q>x</q></span></i>\
     <div dir=auto><i class=host title=t><li>3</li></i></div><p class=c>5</p></body></html>",
    // E163-M2: scopes.
    "<html><body><div class=a id=x><p class=b>one <span class=c>two</span></p><div class=b><p>3</p>\
     <span class=a><q class=c>4</q></span></div></div><div class=d><p class=a>5</p><li>6</li></div></body></html>",
    "<html><body><div class=a><p class=b>1</p><p class=b>2</p><div class=c><span class=d>3</span><p>4</p></div></div>\
     <div class=b><p class=a>5</p><div><p class=b>6</p></div></div><p class=c>7</p></body></html>",
    "<html><body><div class=a><p class=b>1</p><div class=c><span class=d>3</span><input></div><p>2</p></div>\
     <div class=b><p class=a>5</p><div lang=en><p class=b>6</p></div></div><p class=c>7</p></body></html>",
    // E164: what a child takes from its parent.
    "<html><body><div class=a><p class=b>1 <span class=c>2 <b class=d>3</b></span></p><div class=c><p>4</p></div></div>\
     <div class=d><ul class=b><li>5</li><li class=a><q>6</q></li></ul><p class=c>7</p></div></body></html>",
];

const CSS: [&str; 17] = [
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
    ".a .b { color: green } .a + .b { padding: 2px } .host p { font-size: 18px } i { display: block }
     .c b { margin: 1px } .d { font-weight: bold } p::first-line { color: navy }",
    ".host:has(.b) { color: red } .b ~ p { opacity: 0.5 } li { counter-increment: n }
     p:nth-child(2) { color: blue } .d ::before { color: red }",
    "@scope (.a) { p { color: red } :scope { padding: 1px } .b > p { margin: 2px } }
     @scope (.b) to (.c, [title]) { p, span { opacity: 0.5 } :scope > .a { left: 3px } li + p { top: 2px } }
     @scope (.a + .d) { :scope { width: 9px } p:first-child { color: teal } }
     @scope (div:has(.e)) to (p:empty) { * { font-size: 20px } } .c { color: blue }",
    "div:has(:nth-child(2 of .b)) p { color: red } .a:has(> :nth-last-child(1 of [title], .c)) { padding: 1px }
     p:has(+ .c .d) { top: 1px } .b:has(~ div p.a) span { left: 1px } div:has(+ .b > .a) { right: 1px }",
    "html:has(.d) p { color: red } body:has(.a > .b) span { top: 1px } div:has(.c .d) ~ p { left: 1px }
     div:has(:is(.a .d)) p { right: 1px } .a:has(:lang(fr)) p { bottom: 1px } .b:has(li:first-child):has(p) p { margin: 1px }
     :has(:active) b, p:has(:focus) { top: 2px }
     .a:not(:has(.e)) > * { padding: 1px } div:has([title]) + div p { width: 9px } .c:has(:empty) p { height: 9px }",
    ".a { opacity: 0.5; width: 90% } .b { display: flex; margin: 1px } .c { padding: inherit; float: left }
     .d { background: inherit; color: red } .e { all: inherit } li { --w: 3px; height: 5px } .a li { --w: 4px }
     span { border-left: inherit } .c > p { margin-top: var(--w); width: inherit } q { opacity: revert }
     .b::before { content: 'x'; opacity: inherit } :has(~ .c) > .b { top: 1px } p:has(+ .d) span { left: 1px }",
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

/// E155-M1: what is on a first line in a shadow tree follows the rules of that tree.
#[test]
fn a_first_line_goes_by_the_rules_of_its_tree() {
    let mut doc = starfish_html::parse("<html><body><div></div></body></html>");
    let host = nodes(&doc).1[0];
    let root = doc.attach_shadow(host, ShadowMode::Open);
    let b = doc.create_element("b");
    doc.append_text(b, "text");
    doc.append_child(root, b);
    let sheets = [parse_stylesheet("div::first-line { color: red } b { top: 9px }")];
    let tree = full(&doc, &sheets, Viewport::from_width(800.0));
    let line = tree.pseudo_style(b, starfish_css::PseudoElement::FirstLine).unwrap();
    assert_eq!(line.top, tree.get(b).unwrap().top);
}

/// E163-M4: each change is of a class in what a `:has()` looks at.
#[test]
fn a_has_beside_or_with_a_place_sees_a_class_change() {
    for (html, css, id, class) in [
        ("<p>1</p><div class=c><b><i id=x>2</i></b></div>", "p:has(+ .c .d) { top: 1px }", "x", "d"),
        ("<p>1</p><u></u><div class=c><b><i id=x>2</i></b></div>", "p:has(~ .c .d) i, p:has(~ .c .d) { top: 1px }", "x", "d"),
        ("<div><i class=d></i><i id=x></i></div>", "div:has(:nth-child(2 of .d)) { top: 1px }", "x", "d"),
        ("<i id=x></i><p></p><i class=d></i>", "p:has(+ :nth-child(2 of .d)) { top: 1px }", "x", "d"),
    ] {
        let mut doc = starfish_html::parse(&format!("<!DOCTYPE html><body>{html}"));
        let (sheets, vp) = ([parse_stylesheet(css)], Viewport::from_width(800.0));
        let mut tree = full(&doc, &sheets, vp);
        let x = nodes(&doc).1.into_iter().find(|&n| doc.get_attribute(n, "id") == Some(id)).unwrap();
        let changed = HashMap::from([(x, Some(doc.node(x).clone()))]);
        doc.set_attribute(x, "class", class);
        let expected = full(&doc, &sheets, vp);
        assert!(tree != expected, "{css}");
        if restyle_mutation(&doc, &sheets, vp, &mut tree, &changed, Some(AT), None).is_some() {
            assert_eq!(tree.first_difference(&expected), None, "{css}");
        }
    }
}
