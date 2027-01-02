//! CSS counters (CSS Lists 3 §4) and quotes: what the `content` of pseudo-elements and the
//! numbers of list items are. E236-M2: found in a walk over the styled tree, in the order it
//! is shown in, once all styles are there.

use std::collections::HashMap;
use std::rc::Rc;

use starfish_css::{quoted_string, Component};
use starfish_dom::{Document, NodeId};

use crate::computed::{ComputedStyle, Content, ContentParts, Display};
use crate::counter_style::{CounterStyle, CounterStyles};
use crate::{PseudoElement, StyledTree};

/// One counter of `counter-reset`.
#[derive(Debug, Clone, PartialEq)]
pub struct CounterReset {
    pub name: String,
    /// `None`: for a reversed one that ends at 0 or 1, by what counts it down.
    pub value: Option<i64>,
    pub reversed: bool,
}

/// A part of a `content` value.
#[derive(Debug, Clone, PartialEq)]
pub enum ContentPart {
    Text(Box<str>),
    /// `counter()`, or `counters()` with what is between the numbers. The style is `None`
    /// for `none`.
    Counter { name: Box<str>, between: Option<Box<str>>, style: Option<Rc<CounterStyle>> },
    Quote(QuoteOp),
    /// shortcut: one among others is not shown; give layout more than one thing to show when
    /// a page needs it.
    Image(Box<str>),
}

impl ContentPart {
    /// `counter(<name>, <style>?)` or `counters(<name>, <string>, <style>?)`.
    fn counter(raw: &str, all: bool, styles: &CounterStyles) -> Option<ContentPart> {
        let comps = starfish_css::parse_component_values(raw);
        let mut args = comps.split(|c| *c == Component::Comma);
        let name = match args.next()? {
            [Component::Keyword(k)] => counter_name(k)?,
            _ => return None,
        };
        let between = match (all, all.then(|| args.next())) {
            (true, Some(Some([Component::Str(s)]))) => Some(s.as_str().into()),
            (true, _) => return None,
            _ => None,
        };
        let style = match args.next() {
            None => styles.get("decimal"),
            Some([Component::Keyword(k)]) if k.eq_ignore_ascii_case("none") => None,
            Some([Component::Keyword(k)]) => Some(styles.get(k)?),
            Some([Component::Function { name, raw_args }]) if name.eq_ignore_ascii_case("symbols") => {
                Some(Rc::new(CounterStyle::symbols_fn(raw_args)?))
            }
            _ => return None,
        };
        args.next().is_none().then_some(ContentPart::Counter { name: name.into(), between, style })
    }

    /// The part that `c` is, if it is one of these; `Some(None)`: an invalid one.
    pub(crate) fn of(c: &Component, styles: &CounterStyles) -> Option<Option<ContentPart>> {
        match c {
            Component::Function { name, raw_args } if name.eq_ignore_ascii_case("counter") => {
                Some(ContentPart::counter(raw_args, false, styles))
            }
            Component::Function { name, raw_args } if name.eq_ignore_ascii_case("counters") => {
                Some(ContentPart::counter(raw_args, true, styles))
            }
            Component::Keyword(k) => QuoteOp::of(k).map(|q| Some(ContentPart::Quote(q))),
            Component::Str(s) => Some(Some(ContentPart::Text(s.as_str().into()))),
            _ => None,
        }
    }

    /// As the computed value has it.
    pub(crate) fn css(&self) -> String {
        match self {
            ContentPart::Text(t) => quoted_string(t),
            ContentPart::Quote(q) => q.keyword().into(),
            ContentPart::Image(u) => crate::serialize::url(u),
            ContentPart::Counter { name, between, style } => {
                let mut out = format!("{}({}", if between.is_some() { "counters" } else { "counter" }, starfish_css::escape_ident(name));
                out.extend(between.iter().map(|b| format!(", {}", quoted_string(b))));
                let style = style.as_ref().map_or("none", |s| &*s.name);
                if style != "decimal" {
                    out += &format!(", {style}");
                }
                out + ")"
            }
        }
    }
}

pub(crate) fn resets_css(all: &[CounterReset]) -> String {
    let one = |r: &CounterReset| {
        let name = starfish_css::escape_ident(&r.name);
        let name = if r.reversed { format!("reversed({name})") } else { name };
        r.value.map_or(name.clone(), |v| format!("{name} {v}"))
    };
    if all.is_empty() { "none".into() } else { all.iter().map(one).collect::<Vec<_>>().join(" ") }
}

pub(crate) fn counters_css(all: &[(String, i64)]) -> String {
    let one = |(n, v): &(String, i64)| format!("{} {v}", starfish_css::escape_ident(n));
    if all.is_empty() { "none".into() } else { all.iter().map(one).collect::<Vec<_>>().join(" ") }
}

/// `ident` as the name of a counter.
pub(crate) fn counter_name(ident: &str) -> Option<String> {
    let not = ["none", "initial", "inherit", "unset", "default", "revert", "revert-layer", "revert-rule"];
    (!not.iter().any(|n| ident.eq_ignore_ascii_case(n))).then(|| ident.to_string())
}

const LIST_ITEM: &str = "list-item";

/// Whose `counter-reset` it is, and which counter.
type Maker = (NodeId, u8, String);

#[derive(Debug)]
struct Counter {
    value: i64,
    /// The tree level of the element that made it.
    level: u32,
    reversed: bool,
    /// For a reversed one without a value: the sum of what counts it down until one sets it,
    /// the last of those that is not 0, and whether one did.
    start: Option<(Maker, i64, i64, bool)>,
}

/// The live counters: by name those of the scopes, the innermost last.
#[derive(Debug, Default)]
struct State {
    map: HashMap<String, Vec<Counter>>,
    /// An element's pseudo-elements and children are one deeper than it.
    level: u32,
    /// The level of the nearest element with style containment: what is in there does not
    /// change the counters from around it.
    floor: u32,
    quotes: u32,
    /// What the reversed counters begin with.
    starts: HashMap<Maker, i64>,
    /// One was made whose start is not known yet.
    unknown: bool,
}

impl State {
    /// Do what `style` says, in the order of §4.4: reset, increment, set.
    fn apply(&mut self, n: NodeId, side: Option<&PseudoElement>, style: &ComputedStyle) {
        for r in &style.counter_reset {
            self.reset(n, side, r);
        }
        let sets = |name: &str| style.counter_set.iter().any(|s| s.0 == name);
        for (name, by) in &style.counter_increment {
            self.increment(name, *by, sets(name));
        }
        if style.list_item && !style.counter_increment.iter().any(|c| c.0 == LIST_ITEM) {
            let down = self.map.get(LIST_ITEM).and_then(|s| s.last()).is_some_and(|c| c.reversed);
            self.increment(LIST_ITEM, if down { -1 } else { 1 }, sets(LIST_ITEM));
        }
        for (name, value) in &style.counter_set {
            self.set(name, *value);
        }
    }

    /// After an element or a pseudo-element: what is next to it has the counters it made
    /// (§4.4.1), but not that of a list in a list, as in browsers: the items after it go on
    /// with the numbers of the outer one.
    fn done(&mut self) {
        let (level, floor) = (self.level, self.floor);
        let Some(stack) = self.map.get_mut(LIST_ITEM) else { return };
        let [.., around, own] = &stack[..] else { return };
        if own.level == level && around.level >= floor {
            let own = stack.pop().expect("one is there");
            self.ended(own);
        }
    }

    /// A new counter, which takes the place of one a previous sibling made.
    fn reset(&mut self, n: NodeId, side: Option<&PseudoElement>, r: &CounterReset) {
        let of = || (n, side.map_or(0, side_key), r.name.clone());
        let start = r.value.is_none().then(|| (of(), 0, 0, false));
        let value = r.value.or_else(|| self.starts.get(&of()).copied());
        self.unknown |= value.is_none();
        let new = Counter { value: value.unwrap_or(0), level: self.level, reversed: r.reversed, start };
        let stack = self.map.entry(r.name.clone()).or_default();
        let old = if stack.last().is_some_and(|c| c.level == self.level) { stack.pop() } else { None };
        stack.push(new);
        old.into_iter().for_each(|c| self.ended(c));
    }

    fn ended(&mut self, c: Counter) {
        if let Some((of, sum, last, _)) = c.start {
            self.starts.insert(of, sum.saturating_add(last));
        }
    }

    /// The innermost counter that may be changed here; one that begins at 0 if there is none.
    fn innermost(&mut self, name: &str) -> &mut Counter {
        let (level, floor) = (self.level, self.floor);
        let stack = self.map.entry(name.to_string()).or_default();
        if stack.last().is_none_or(|c| c.level < floor) {
            stack.push(Counter { value: 0, level, reversed: false, start: None });
        }
        stack.last_mut().expect("one is there")
    }

    /// `set`: the same element sets it, too.
    fn increment(&mut self, name: &str, by: i64, set: bool) {
        let c = self.innermost(name);
        // One that gets out of range is left out (§4.2).
        let range = i64::from(i32::MIN)..=i64::from(i32::MAX);
        let next = c.value.saturating_add(by);
        if range.contains(&next) || !range.contains(&c.value) {
            c.value = next;
        }
        if let Some((_, sum, last, false)) = &mut c.start {
            *last = if by != 0 { -by } else { *last };
            *sum = sum.saturating_sub(if set { 0 } else { by });
        }
    }

    fn set(&mut self, name: &str, value: i64) {
        let c = self.innermost(name);
        c.value = value;
        if let Some((_, sum, _, done @ false)) = &mut c.start {
            (*sum, *done) = (sum.saturating_add(value), true);
        }
    }

    /// Out of an element's pseudo-elements and children: the counters they made end.
    fn leave(&mut self) {
        let level = self.level;
        let mut ended = Vec::new();
        for stack in self.map.values_mut() {
            while stack.last().is_some_and(|c| c.level >= level) {
                ended.extend(stack.pop());
            }
        }
        ended.into_iter().for_each(|c| self.ended(c));
        self.level -= 1;
        self.done();
    }

    fn leave_all(&mut self) {
        for c in std::mem::take(&mut self.map).into_values().flatten() {
            self.ended(c);
        }
    }

    fn text(&mut self, parts: &[ContentPart], around: &ComputedStyle, pairs: &dyn Fn() -> Vec<(String, String)>) -> String {
        let mut out = String::new();
        for part in parts {
            match part {
                ContentPart::Text(t) => out += t,
                ContentPart::Quote(op) => out += &quote_mark(&mut self.quotes, *op, &pairs()),
                ContentPart::Counter { style: None, .. } | ContentPart::Image(_) => {}
                ContentPart::Counter { name, between, style: Some(style) } => {
                    let stack = self.map.get(&**name).map_or(&[][..], |s| s);
                    let values: Vec<i64> = match between {
                        // (One that is not there is 0.)
                        _ if stack.is_empty() => vec![0],
                        Some(_) => stack.iter().map(|c| c.value).collect(),
                        None => vec![stack[stack.len() - 1].value],
                    };
                    let texts: Vec<String> = values.iter().map(|&v| style.text(v, around)).collect();
                    out += &texts.join(between.as_deref().unwrap_or_default());
                }
            }
        }
        out
    }
}

/// What a walk finds.
#[derive(Default)]
struct Found {
    /// The numbers of the list items.
    numbers: HashMap<(NodeId, u8), i64>,
    /// The texts of the pseudo-elements with parts to fill in, and their alternatives.
    texts: HashMap<(NodeId, u8), (String, Option<Box<str>>)>,
}

struct Walk<'a> {
    doc: &'a Document,
    tree: &'a StyledTree,
    state: State,
    found: Found,
}

impl Walk<'_> {
    fn element(&mut self, n: NodeId) {
        let Some(style) = self.tree.get(n).filter(|s| s.display != Display::None) else { return };
        // Without a box of its own it does nothing, and is not around what is in it.
        if style.display == Display::Contents {
            self.pseudo(n, PseudoElement::Before, style);
            self.doc.composed_children(n).into_iter().for_each(|c| self.element(c));
            return self.pseudo(n, PseudoElement::After, style);
        }
        self.state.apply(n, None, style);
        self.number(n, 0, style);
        self.state.level += 1;
        let contained = (self.state.floor, self.state.quotes);
        if style.contain_style || style.content_visibility != crate::computed::ContentVisibility::Visible {
            self.state.floor = self.state.level;
        }
        self.pseudo(n, PseudoElement::Marker, style);
        self.pseudo(n, PseudoElement::Before, style);
        for child in self.doc.composed_children(n) {
            self.element(child);
        }
        self.pseudo(n, PseudoElement::After, style);
        if self.state.floor != contained.0 {
            (self.state.floor, self.state.quotes) = contained;
        }
        self.state.leave();
    }

    fn number(&mut self, n: NodeId, side: u8, style: &ComputedStyle) {
        if style.list_item {
            let number = self.state.map.get(LIST_ITEM).and_then(|s| s.last()).map_or(0, |c| c.value);
            self.found.numbers.insert((n, side), number);
        }
    }

    fn pseudo(&mut self, n: NodeId, side: PseudoElement, element: &ComputedStyle) {
        let Some((style, _)) = self.tree.pseudo(n, side.clone()) else { return };
        if style.display == Display::None || side == PseudoElement::Marker && !matches!(style.content, Content::Text(_) | Content::Url(_)) {
            return;
        }
        self.state.apply(n, Some(&side), style);
        self.number(n, side_key(&side), style);
        if let Some(parts) = &style.content_parts {
            self.fill(n, side, element, style, parts);
        }
        self.state.done();
    }

    fn fill(&mut self, n: NodeId, side: PseudoElement, element: &ComputedStyle, style: &ComputedStyle, parts: &ContentParts) {
        // E115-M4: `auto` takes the marks of the parent's language, as Chrome (`quotes-030`:
        // a `<q lang=ja>` in English text gets `‘`).
        let pairs = || match element.quotes.as_deref() {
            Some(p) => p.clone(),
            None => {
                let at = self.doc.parent(n).filter(|&p| self.doc.tag_name(p).is_some());
                auto_quotes(crate::matching::language(self.doc, at.unwrap_or(n)))
            }
        };
        let text = self.state.text(&parts.shown, style, &pairs);
        // (The alternative has no quotes.)
        let alt = parts.alt.as_ref().map(|alt| self.state.text(alt, style, &Vec::new).into());
        self.found.texts.insert((n, side_key(&side)), (text, alt));
    }
}

fn walk(doc: &Document, tree: &StyledTree) -> Found {
    let mut starts = HashMap::new();
    // The second time the reversed counters have their starts.
    for _ in 0..2 {
        let mut walk = Walk { doc, tree, state: State { starts, ..State::default() }, found: Found::default() };
        for child in doc.children(doc.root()) {
            walk.element(child);
        }
        if !walk.state.unknown {
            return walk.found;
        }
        // (Those of the root element end here.)
        walk.state.leave_all();
        starts = walk.state.starts;
    }
    unreachable!("every start is known after the first walk")
}

/// The numbers of all list items: elements (0) and pseudo-elements ([`side_key`]).
pub fn list_numbers(doc: &Document, tree: &StyledTree) -> HashMap<(NodeId, u8), i64> {
    walk(doc, tree).numbers
}

/// The strings of `parts` alone.
pub(crate) fn plain(parts: &[ContentPart]) -> String {
    parts.iter().map(|p| if let ContentPart::Text(t) = p { t } else { "" }).collect()
}

/// Whether there are counters or quotes to fill in.
fn counted(style: &ComputedStyle) -> bool {
    let live = |p: &[ContentPart]| p.iter().any(|p| matches!(p, ContentPart::Counter { .. } | ContentPart::Quote(_)));
    style.content_parts.as_ref().is_some_and(|p| live(&p.shown) || p.alt.as_deref().is_some_and(live))
}

/// For a table: there is no hash of a `PseudoElement`.
pub fn side_key(side: &PseudoElement) -> u8 {
    match side {
        PseudoElement::Before => 1,
        PseudoElement::After => 2,
        _ => 3,
    }
}

/// A pseudo-element, and what it was.
pub(crate) type Changed = (NodeId, PseudoElement, Box<(ComputedStyle, String)>);

/// Fill in the counters and quotes of `content`. Returns what has another text now.
pub(crate) fn fill_in(doc: &Document, tree: &mut StyledTree) -> Vec<Changed> {
    let mut all = tree.before.values().chain(tree.after.values()).chain(tree.marker.values());
    if !all.any(|e| counted(&e.0)) {
        return Vec::new();
    }
    let mut texts = walk(doc, tree).texts;
    let mut changed = Vec::new();
    for side in [PseudoElement::Before, PseudoElement::After, PseudoElement::Marker] {
        for (&n, entry) in tree.pseudo_map(&side).iter_mut().filter(|e| counted(&e.1 .0)) {
            // (One that is not shown has none.)
            let parts = entry.0.content_parts.clone().expect("it is counted");
            let none = || (plain(&parts.shown), parts.alt.as_deref().map(|a| plain(a).into()));
            let (text, alt) = texts.remove(&(n, side_key(&side))).unwrap_or_else(none);
            if entry.1 != text || entry.0.content_alt != alt {
                let was = entry.clone();
                if let Content::Text(shown) = &mut entry.0.content {
                    shown.clone_from(&text);
                    entry.1 = text;
                }
                entry.0.content_alt = alt;
                changed.push((n, side.clone(), was));
            }
        }
    }
    changed.sort_by_key(|c| c.0.index());
    changed
}

/// E53-M3: the mark of `op` at quote depth `depth`, which it changes: of `pairs`, or the last
/// one where it is deeper. E120-M3: a close-quote at depth 0 is ignored (CSS 2.1 §12.3.2).
pub(crate) fn quote_mark(depth: &mut u32, op: QuoteOp, pairs: &[(String, String)]) -> String {
    let last = pairs.len().saturating_sub(1);
    match op {
        QuoteOp::Open => {
            let mark = pairs
                .get((*depth as usize).min(last))
                .map(|p| p.0.clone())
                .unwrap_or_default();
            *depth += 1;
            mark
        }
        QuoteOp::Close if *depth == 0 => String::new(),
        QuoteOp::Close => {
            *depth -= 1;
            pairs
                .get((*depth as usize).min(last))
                .map(|p| p.1.clone())
                .unwrap_or_default()
        }
        QuoteOp::NoOpen => {
            *depth += 1;
            String::new()
        }
        QuoteOp::NoClose => {
            *depth = depth.saturating_sub(1);
            String::new()
        }
    }
}

/// E115-M4: the marks of `quotes: auto` for language tag `lang` (CLDR
/// delimiters, as Chrome's table): the outer then the inner pair. The tag is
/// matched whole, then without its last subtag; English marks otherwise.
// shortcut: the languages of the WPT tests and the widely used ones, not
// all of CLDR; add rows when a page needs them.
pub(crate) fn auto_quotes(lang: &str) -> Vec<(String, String)> {
    const TABLE: &[(&str, [&str; 4])] = &[
        ("am", ["«", "»", "‹", "›"]),
        ("ar", ["”", "“", "’", "‘"]),
        ("cs", ["„", "“", "‚", "‘"]),
        ("da", ["“", "”", "‘", "’"]),
        ("de", ["„", "“", "‚", "‘"]),
        ("el", ["«", "»", "“", "”"]),
        ("es", ["«", "»", "“", "”"]),
        ("fa", ["«", "»", "‹", "›"]),
        ("fi", ["”", "”", "’", "’"]),
        ("fr", ["«", "»", "«", "»"]),
        ("fr-ch", ["«", "»", "‹", "›"]),
        ("he", ["”", "”", "’", "’"]),
        ("hu", ["„", "”", "»", "«"]),
        ("it", ["«", "»", "“", "”"]),
        ("ja", ["「", "」", "『", "』"]),
        ("nb", ["«", "»", "‘", "’"]),
        ("nl", ["‘", "’", "‘", "’"]),
        ("pl", ["„", "”", "«", "»"]),
        ("pt-pt", ["«", "»", "“", "”"]),
        ("ru", ["«", "»", "„", "“"]),
        ("sv", ["”", "”", "’", "’"]),
        ("uk", ["«", "»", "„", "“"]),
        ("zh-hant", ["「", "」", "『", "』"]),
        ("zh-hk", ["「", "」", "『", "』"]),
        ("zh-tw", ["「", "」", "『", "』"]),
    ];
    let mut tag = lang.to_ascii_lowercase();
    let marks = loop {
        if let Some((_, m)) = TABLE.iter().find(|(t, _)| *t == tag) {
            break *m;
        }
        match tag.rfind('-') {
            Some(i) => tag.truncate(i),
            None => break ["“", "”", "‘", "’"],
        }
    };
    vec![
        (marks[0].into(), marks[1].into()),
        (marks[2].into(), marks[3].into()),
    ]
}

/// E53-M3: a `content` quote operation (the four `*-quote` keywords).
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum QuoteOp {
    Open,
    Close,
    NoOpen,
    NoClose,
}

impl QuoteOp {
    pub(crate) fn keyword(self) -> &'static str {
        match self {
            QuoteOp::Open => "open-quote",
            QuoteOp::Close => "close-quote",
            QuoteOp::NoOpen => "no-open-quote",
            QuoteOp::NoClose => "no-close-quote",
        }
    }

    /// E120-M3: the operation keyword `k` names.
    pub(crate) fn of(k: &str) -> Option<QuoteOp> {
        Some(match k.to_ascii_lowercase().as_str() {
            "open-quote" => QuoteOp::Open,
            "close-quote" => QuoteOp::Close,
            "no-open-quote" => QuoteOp::NoOpen,
            "no-close-quote" => QuoteOp::NoClose,
            _ => return None,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parts() {
        let styles = CounterStyles::default();
        let of = |raw: &str| {
            let comps = starfish_css::parse_component_values(raw);
            ContentPart::of(&comps[0], &styles).expect("a part").map(|p| p.css())
        };
        for (raw, is) in [
            ("counter( a )", "counter(a)"), ("counter(a, DECIMAL)", "counter(a)"), ("counter(a, Foo)", "counter(a, Foo)"),
            ("counters(a, '.')", "counters(a, \".\")"), ("counters(a, ',', Hebrew)", "counters(a, \",\", hebrew)"),
            ("counter(a, symbols(cyclic 'x'))", "counter(a, symbols(cyclic \"x\"))"), ("Open-Quote", "open-quote"),
        ] {
            assert_eq!(of(raw).as_deref(), Some(is));
        }
        for raw in ["counter()", "counter(none)", "counter(inherit)", "counter(a b)", "counters(a)", "counter(a, '.')", "counters(a, '.', x, y)"] {
            assert_eq!(of(raw), None, "{raw}");
        }
    }
}
