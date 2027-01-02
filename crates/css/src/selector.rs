//! Selector model: pure data (strings + counts), no DOM coupling.

/// One complex selector — a single entry of a comma-separated selector list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Selector {
    /// Compound selectors and the combinators between them, interleaved in
    /// source order. M3's matcher walks this right-to-left.
    pub parts: Vec<SelectorPart>,
    pub specificity: Specificity,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SelectorPart {
    Compound(Compound),
    Combinator(Combinator),
}

/// A relative selector — a `:has()` argument: an optional leading combinator
/// relating the anchor element to the inner complex selector (E16-M1). An
/// absent combinator means Descendant (`:has(.x)` ≡ `:has(>>.x)` informally).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RelativeSelector {
    pub combinator: Combinator,
    pub selector: Selector,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Combinator {
    /// Whitespace, e.g. `div p`.
    Descendant,
    /// `>` direct child.
    Child,
    /// `+` adjacent sibling.
    NextSibling,
    /// `~` general (subsequent) sibling.
    SubsequentSibling,
}

/// A pseudo-element on a compound's subject (E7-M2). `::first-line` etc. are not
/// modeled — they invalidate the rule at parse time.
// E33-M3: `Slotted` carries an inner compound-selector list (`::slotted(span)`),
// so `PseudoElement` is no longer `Copy`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PseudoElement {
    Before,
    After,
    /// `::marker` (E35-M1): styles a list item's marker box.
    Marker,
    /// `::placeholder` (E35-M2): styles a form control's placeholder text.
    Placeholder,
    /// `::first-letter` (E35-M3): styles the first typographic letter of a
    /// block's first line.
    FirstLetter,
    /// E115-M3: `::first-line` — the first formatted line of a block.
    FirstLine,
    /// `::slotted(<compound-selector-list>)` (E33-M3): matches a distributed
    /// light child of the shadow host that matches one of the inner compounds.
    /// E136-M2: with the pseudo-element of it that follows, if any.
    Slotted(Vec<Selector>, Option<Box<PseudoElement>>),
    /// E229-M1: `::part(<names>)`, and what follows it: the pseudo-classes and the
    /// pseudo-element of the part. The rest of the compound is about the host.
    Part(Vec<String>, Box<Compound>),
    /// E101-M2: `::selection` — the highlight of selected text. Not cascaded
    /// per element: the painter asks for its style (`with_highlights`).
    Selection,
    /// E222-M2: `::highlight(name)`, as `::selection`.
    Highlight(String),
    /// E234-M1: one of a view transition.
    Transition(Box<TransitionPseudo>),
    /// E151-M10: `::backdrop` and others that are valid but have no box here: a
    /// selector with one matches nothing, those beside it in the list do.
    Unshown,
}

/// E234-M1: `::view-transition`, `::view-transition-group(name.class)`, … (CSS View
/// Transitions 2 §5).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TransitionPseudo {
    /// The name without what is in the parentheses, as the nodes of the document have it.
    pub tag: &'static str,
    /// `None`: `*`.
    pub name: Option<String>,
    pub classes: Vec<String>,
    /// `:only-child` follows.
    pub only_child: bool,
}

impl TransitionPseudo {
    /// Those with a name.
    pub const NAMED: [&str; 4] =
        ["view-transition-group", "view-transition-image-pair", "view-transition-old", "view-transition-new"];
    pub const ROOT: &str = "view-transition";
}

/// A compound selector: all simple selectors applying to the same element,
/// e.g. `div.item#main`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Compound {
    /// Type selector: `Some("div")`, or `None` when only `*`/class/id.
    pub tag: Option<String>,
    /// E136-M3: the namespace the element must be in, by name ("" for none);
    /// `None` or "*": any.
    pub ns: Option<String>,
    /// `*` present. Mutually exclusive with a tag in source.
    pub universal: bool,
    pub ids: Vec<String>,
    pub classes: Vec<String>,
    /// Attribute selectors `[…]`.
    pub attrs: Vec<AttrSelector>,
    /// Structural / never-matching pseudo-classes.
    pub pseudos: Vec<PseudoClass>,
    /// `::before` / `::after` on this compound (E7-M2). At most one; only ever
    /// set on the rightmost compound (the parser rejects it elsewhere).
    pub pseudo_element: Option<PseudoElement>,
}

/// `[name op value flag]`. `value` is `None` only for `Exists` (`[name]`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AttrSelector {
    /// E231-M1: the name of its namespace, "*" for any.
    pub ns: Option<String>,
    /// Lowercased (HTML attrs are ASCII-case-insensitive).
    pub name: String,
    /// E232-M1: as it is written, when that is another: for elements that are not of HTML.
    pub cased: Option<String>,
    pub op: AttrOp,
    /// Raw value (NOT lowercased; `case_insensitive` governs compares).
    pub value: Option<String>,
    /// The trailing `i`/`I` flag.
    pub case_insensitive: bool,
}

impl AttrSelector {
    /// E231-M1: the attributes it may be about, as they are called in a document.
    // shortcut: with a namespace, those whose prefix is the usual one; the DOM crate does not
    // keep the namespaces that scripts give.
    pub fn names(&self) -> Vec<String> {
        const KNOWN: [(&str, &str); 2] =
            [("http://www.w3.org/1999/xlink", "xlink"), ("http://www.w3.org/XML/1998/namespace", "xml")];
        let Some(ns) = &self.ns else { return Some(self.name.clone()).into_iter().chain(self.cased.clone()).collect() };
        let own = (ns == "*").then(|| self.name.clone());
        let known = KNOWN.iter().filter(|(uri, _)| ns == "*" || ns == uri);
        own.into_iter().chain(known.map(|(_, prefix)| format!("{prefix}:{}", self.name))).collect()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AttrOp {
    /// `[a]`
    Exists,
    /// `[a=v]`
    Equals,
    /// `[a~=v]` whitespace-separated word match
    Includes,
    /// `[a|=v]` `v` or `v-…`
    DashMatch,
    /// `[a^=v]`
    Prefix,
    /// `[a$=v]`
    Suffix,
    /// `[a*=v]`
    Substring,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PseudoClass {
    FirstChild,
    LastChild,
    OnlyChild,
    NthChild(Nth),
    NthOfType(Nth),
    // E29-M1: type-indexed + last structural pseudos.
    FirstOfType,
    LastOfType,
    OnlyOfType,
    NthLastChild(Nth),
    NthLastOfType(Nth),
    /// `:nth-child(An+B of S)` / `:nth-last-child(… of S)` (E29-M2): index only
    /// among siblings matching `of`. `from_end` for the last-* form.
    NthChildOf {
        nth: Nth,
        of: Vec<Selector>,
        from_end: bool,
    },
    Root,
    Empty,
    // E29-M3: link + UI pseudos.
    /// `:any-link`/`:link` — an `<a>`/`<area>` with an `href`.
    AnyLink,
    /// `:default` — a pre-checked checkbox/radio or a selected `<option>`.
    Default,
    /// `:placeholder-shown` — an empty `<input>`/`<textarea>` with `placeholder`.
    PlaceholderShown,
    /// `:scope` — the scoping root (the document element here).
    Scope,
    /// `:lang(xx)` — `lang` of the element/ancestor matches `xx` or `xx-*`.
    Lang(String),
    /// E108-M5: `:dir(ltr | rtl)`; any other ident is valid and never matches.
    Dir(String),
    /// E154-M3: `:defined` — not a custom element that waits for its definition.
    Defined,
    /// E154-M3: `:state(x)` — a custom element with the state `x`.
    State(String),
    /// `:not(<complex-selector-list>)` (E136-M1: was one compound).
    Not(Vec<Selector>),
    /// `:checked` — a checked checkbox/radio or a selected `<option>` (E14-M3).
    Checked,
    /// E114-M3: `:indeterminate` — a checkbox with its `indeterminate` flag,
    /// a radio whose group has no checked radio, a `<progress>` with no value.
    Indeterminate,
    /// `:disabled` — a disabled form control / option / fieldset (E14-M3).
    Disabled,
    /// `:enabled` — a non-disabled form control / option (E14-M3).
    Enabled,
    /// `:required` — a form control with the `required` attribute (E14-M3).
    Required,
    /// `:read-only` — a text-editable control with `readonly` (E14-M3).
    ReadOnly,
    /// `:read-write` — a text-editable control without `readonly` (E14-M3).
    ReadWrite,
    /// `:valid` — a validation-candidate control that passes constraints (E39-M3).
    Valid,
    /// `:invalid` — a validation-candidate control that fails constraints (E39-M3).
    Invalid,
    /// `:in-range` — a range-constrained numeric control within its min/max (E39-M3).
    InRange,
    /// `:out-of-range` — a range-constrained numeric control outside its min/max (E39-M3).
    OutOfRange,
    /// `:optional` — a validation candidate without `required` (E39-M3).
    Optional,
    /// `:popover-open` — a `[popover]` element with its internal open flag set
    /// (E36-M3). State lives on the `Document`, not as an attribute.
    PopoverOpen,
    /// E234-M1: `:active-view-transition`, or of one of these types.
    ActiveViewTransition(Option<Vec<String>>),
    /// E108-M5: `:modal` — a dialog opened with `showModal()`.
    Modal,
    // E77-M2: user-interaction pseudos, matched against `Document::interaction()`.
    /// `:hover` — the hovered element or one of its ancestors.
    Hover,
    /// `:active` — the pressed element or one of its ancestors.
    Active,
    /// `:focus` — the focused element.
    Focus,
    /// `:focus-visible` — the focused element, when it is to show it.
    FocusVisible,
    /// `:focus-within` — the focused element or one of its ancestors.
    FocusWithin,
    /// `:target` — the element the URL fragment points at.
    Target,
    /// `:is(<complex-selector-list>)` — matches if any listed selector matches;
    /// specificity is the max of the list. Forgiving parse (E16-M1).
    Is(Vec<Selector>),
    /// `:where(<complex-selector-list>)` — like `:is`, but zero specificity.
    Where(Vec<Selector>),
    /// `:has(<relative-selector-list>)` — matches if any relative selector,
    /// anchored at this element, matches a descendant/sibling.
    Has(Vec<RelativeSelector>),
    /// `:host` / `:host(<selector-list>)` (E33-M3): matches the shadow host from
    /// inside the shadow tree's scoped sheet. `None` → bare `:host`; `Some(list)`
    /// → matches only when the host matches one of the listed selectors. Matched
    /// specially in the cascade (host scope), never via the normal matcher.
    Host(Option<Vec<Selector>>),
    /// E229-M2: `:host-context(<compound-selector>)`: as `:host`, where the host or what it
    /// is in, out of its tree too, matches.
    HostContext(Vec<Selector>),
    /// E229-M2: `:has-slotted` — a slot that shows other nodes than its own.
    HasSlotted,
    /// E136-M1: `:visited` never matches, and unlike an unknown one is valid
    /// in `:not()`.
    Visited,
    /// An unknown pseudo-class (`:foo`). Parsed so the rule survives, but never
    /// matches.
    NeverMatch,
}

impl PseudoClass {
    /// E229-M1: whether it can follow `::part()` (CSS Shadow Parts §3): not what depends on
    /// the tree. What `:is()` may not have there is dropped.
    fn of_part(&mut self) -> bool {
        use PseudoClass::*;
        let fits = |s: &mut Selector| match &mut s.parts[..] {
            [SelectorPart::Compound(c)] => c.pseudos.iter_mut().all(Self::of_part),
            _ => false,
        };
        match self {
            Is(list) | Where(list) => {
                list.retain_mut(fits);
                true
            }
            Not(list) => list.iter_mut().all(fits),
            FirstChild | LastChild | OnlyChild | FirstOfType | LastOfType | OnlyOfType | NthChild(_) | NthOfType(_)
            | NthLastChild(_) | NthLastOfType(_) | NthChildOf { .. } | Root | Empty | Scope | Has(_) | Host(_)
            | HostContext(_) => false,
            _ => true,
        }
    }
}

/// `An+B`, e.g. `2n+1` → {a:2, b:1}; `odd` → {a:2, b:1}; `even` → {a:2, b:0};
/// `3` → {a:0, b:3}; `-n+3` → {a:-1, b:3}.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Nth {
    pub a: i32,
    pub b: i32,
}

impl Compound {
    pub(crate) fn new() -> Self {
        Compound {
            tag: None,
            ns: None,
            universal: false,
            ids: Vec::new(),
            classes: Vec::new(),
            attrs: Vec::new(),
            pseudos: Vec::new(),
            pseudo_element: None,
        }
    }

    /// Whether anything was actually written into this compound.
    pub(crate) fn is_empty(&self) -> bool {
        self.tag.is_none()
            && !self.universal
            && self.ids.is_empty()
            && self.classes.is_empty()
            && self.attrs.is_empty()
            && self.pseudos.is_empty()
            && self.pseudo_element.is_none()
    }
}

/// CSS specificity `(a, b, c)`. Derives `Ord` so M3 can compare
/// lexicographically.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Specificity {
    /// `#id` count.
    pub a: u32,
    /// `.class` count (+ attr + pseudo-class — none in M2).
    pub b: u32,
    /// type/tag count (+ pseudo-element — none in M2).
    pub c: u32,
}

impl Selector {
    /// The pseudo-element on the subject (rightmost) compound, if any (E7-M2).
    // E33-M3: returns a reference now that `PseudoElement` is no longer `Copy`.
    pub fn pseudo_element(&self) -> Option<&PseudoElement> {
        self.parts.iter().rev().find_map(|p| match p {
            SelectorPart::Compound(c) => Some(c.pseudo_element.as_ref()),
            SelectorPart::Combinator(_) => None,
        })?
    }

    /// Whether no pseudo-class in it is unknown and no pseudo-element never shown, for `@supports selector(…)`.
    // shortcut: one that `:is()` or `:has()` dropped is not seen; keep them when a page asks.
    pub(crate) fn is_known(&self) -> bool {
        self.parts.iter().all(|p| match p {
            SelectorPart::Compound(c) => c.is_known(),
            _ => true,
        })
    }
}

impl Compound {
    fn is_known(&self) -> bool {
        let shown = match &self.pseudo_element {
            Some(PseudoElement::Unshown) => false,
            Some(PseudoElement::Part(_, rest)) => rest.is_known(),
            Some(PseudoElement::Slotted(list, _)) => !list.is_empty(),
            _ => true,
        };
        shown && self.pseudos.iter().all(|p| match p {
                PseudoClass::NeverMatch => false,
                PseudoClass::Is(l) | PseudoClass::Where(l) | PseudoClass::Not(l) => !l.is_empty() && l.iter().all(Selector::is_known),
                PseudoClass::Has(l) => !l.is_empty() && l.iter().all(|r| r.selector.is_known()),
                _ => true,
        })
    }
}

impl Selector {
    /// E62-M3: a synthetic `:root` selector, used as the implicit scope root of
    /// a prelude-less `@scope { … }` block (MVP: bare `@scope` scopes to the
    /// document root rather than to its parent context).
    pub fn root() -> Self {
        let mut c = Compound::new();
        c.pseudos.push(PseudoClass::Root);
        Selector::from_parts(vec![SelectorPart::Compound(c)])
    }

    fn from_parts(parts: Vec<SelectorPart>) -> Self {
        let mut spec = Specificity { a: 0, b: 0, c: 0 };
        for p in &parts {
            if let SelectorPart::Compound(c) = p {
                add_compound_specificity(&mut spec, c);
            }
        }
        Selector {
            parts,
            specificity: spec,
        }
    }
}

/// Sum a compound's specificity contribution.
fn add_compound_specificity(spec: &mut Specificity, c: &Compound) {
    spec.a += c.ids.len() as u32;
    spec.b += c.classes.len() as u32;
    spec.c += c.tag.is_some() as u32;
    // Attribute selectors are class-level.
    spec.b += c.attrs.len() as u32;
    for p in &c.pseudos {
        match p {
            // `:is()` / `:not()` contribute the max specificity among their
            // arguments and add nothing themselves. Empty list → adds nothing.
            PseudoClass::Is(list) | PseudoClass::Not(list) => {
                if let Some(max) = list.iter().map(|s| s.specificity).max() {
                    spec.a += max.a;
                    spec.b += max.b;
                    spec.c += max.c;
                }
            }
            // `:where()` always contributes zero specificity.
            PseudoClass::Where(_) => {}
            // `:has()` contributes the max specificity among its arguments.
            PseudoClass::Has(list) => {
                if let Some(max) = list.iter().map(|r| r.selector.specificity).max() {
                    spec.a += max.a;
                    spec.b += max.b;
                    spec.c += max.c;
                }
            }
            // E33-M3: `:host` is a pseudo-class (b += 1); `:host(sel)` adds the
            // max specificity of its inner list on top (mirrors `:is`).
            PseudoClass::Host(opt) => {
                spec.b += 1;
                if let Some(list) = opt {
                    if let Some(max) = list.iter().map(|s| s.specificity).max() {
                        spec.a += max.a;
                        spec.b += max.b;
                        spec.c += max.c;
                    }
                }
            }
            PseudoClass::HostContext(list) => {
                spec.b += 1;
                if let Some(max) = list.iter().map(|s| s.specificity).max() {
                    spec.a += max.a;
                    spec.b += max.b;
                    spec.c += max.c;
                }
            }
            // Every other pseudo-class (incl. NeverMatch) is class-level.
            _ => spec.b += 1,
        }
    }
    // A pseudo-element contributes element-level (0,0,1) (CSS Selectors §16).
    // E33-M3: `::slotted(list)` adds the max specificity of its inner compound
    // list on top of the element-level contribution (mirrors `:is`).
    match &c.pseudo_element {
        Some(PseudoElement::Slotted(list, inner)) => {
            spec.c += 1 + inner.is_some() as u32;
            if let Some(max) = list.iter().map(|s| s.specificity).max() {
                spec.a += max.a;
                spec.b += max.b;
                spec.c += max.c;
            }
        }
        Some(PseudoElement::Part(_, rest)) => {
            spec.c += 1;
            add_compound_specificity(spec, rest);
        }
        // E234-M1: `*` alone counts for nothing.
        Some(PseudoElement::Transition(t)) => {
            let any = t.tag != TransitionPseudo::ROOT && t.name.is_none() && t.classes.is_empty();
            spec.c += !any as u32;
            spec.b += t.only_child as u32;
        }
        Some(_) => spec.c += 1,
        None => {}
    }
}

pub(crate) use builder::SelectorBuilder;

/// Selector-building state machine used by the parser. Kept here so the
/// `Compound`/`Selector` internals (`new`, `is_empty`, `from_parts`) stay
/// private to this module.
mod builder {
    use super::{
        AttrSelector, Combinator, Compound, PseudoClass, PseudoElement, Selector, SelectorPart,
    };

    /// Accumulates one complex selector. The parser feeds simple selectors and
    /// combinators; `finish` validates and produces a `Selector`, or `None` if
    /// the selector was malformed/empty.
    ///
    /// Combinators are *pending*: whitespace sets a pending `Descendant`, an
    /// explicit `>` sets/upgrades a pending `Child` (absorbing adjacent
    /// whitespace). The pending combinator materializes only when the next
    /// simple selector arrives — so a trailing combinator simply never emits.
    pub(crate) struct SelectorBuilder {
        parts: Vec<SelectorPart>,
        current: Compound,
        /// Combinator buffered after the current compound was flushed, awaiting
        /// the next simple selector.
        pending: Option<Combinator>,
        invalid: bool,
    }

    impl SelectorBuilder {
        pub(crate) fn new() -> Self {
            SelectorBuilder {
                parts: Vec::new(),
                current: Compound::new(),
                pending: None,
                invalid: false,
            }
        }

        pub(crate) fn invalidate(&mut self) {
            self.invalid = true;
        }

        pub(crate) fn set_tag(&mut self, name: String) {
            self.before_simple();
            // A second tag in one compound is invalid.
            if self.current.tag.is_some() {
                self.invalid = true;
            }
            self.current.tag = Some(name);
        }

        /// E136-M3: before the type selector it belongs to.
        pub(crate) fn set_namespace(&mut self, ns: String) {
            self.before_simple();
            self.invalid |= !self.current.is_empty();
            self.current.ns = Some(ns);
        }

        pub(crate) fn set_universal(&mut self) {
            self.before_simple();
            self.current.universal = true;
        }

        pub(crate) fn push_id(&mut self, id: String) {
            self.before_simple();
            self.current.ids.push(id);
        }

        pub(crate) fn push_class(&mut self, class: String) {
            self.before_simple();
            self.current.classes.push(class);
        }

        pub(crate) fn push_attr(&mut self, attr: AttrSelector) {
            self.before_simple();
            self.current.attrs.push(attr);
        }

        pub(crate) fn push_pseudo(&mut self, mut pseudo: PseudoClass) {
            match &mut self.current.pseudo_element {
                // E229-M1: what an element is by itself, not where it is.
                Some(PseudoElement::Part(_, rest)) if self.pending.is_none() => {
                    self.invalid |= rest.pseudo_element.is_some() || !pseudo.of_part();
                    return rest.pseudos.push(pseudo);
                }
                // No pseudo-class is allowed here: the forgiving ones match nothing.
                Some(PseudoElement::Slotted(list, None)) if self.pending.is_none() => {
                    self.invalid |= !matches!(pseudo, PseudoClass::Is(_) | PseudoClass::Where(_));
                    return list.clear();
                }
                // E234-M1
                Some(PseudoElement::Transition(t)) if self.pending.is_none() => {
                    let fits = pseudo == PseudoClass::OnlyChild && t.tag != super::TransitionPseudo::ROOT;
                    self.invalid |= !fits || t.only_child;
                    t.only_child = true;
                    return;
                }
                _ => {}
            }
            self.before_simple();
            self.current.pseudos.push(pseudo);
        }

        pub(crate) fn set_part(&mut self, names: Vec<String>) {
            self.set_pseudo_element(PseudoElement::Part(names, Box::new(Compound::new())));
        }

        pub(crate) fn set_pseudo_element(&mut self, pe: PseudoElement) {
            use PseudoElement::{After, Before, Marker, Part, Placeholder, Slotted, Unshown};
            // E229-M1
            if let Some(Part(_, rest)) = &mut self.current.pseudo_element {
                self.invalid |= self.pending.is_some() || rest.pseudo_element.is_some() || matches!(pe, Part(..) | Slotted(..));
                rest.pseudo_element = Some(pe);
                return;
            }
            // E136-M2: a tree-abiding pseudo-element may follow `::slotted()`.
            if let Some(Slotted(_, inner @ None)) = &mut self.current.pseudo_element {
                if self.pending.is_none() && matches!(pe, Before | After | Marker | Placeholder | Unshown) {
                    *inner = Some(Box::new(pe));
                    return;
                }
            }
            self.before_simple();
            // A second pseudo-element on one compound is invalid. (Any simple
            // selector or combinator appearing AFTER it is caught by the
            // `pseudo_element.is_some()` guard in `before_simple`.)
            if self.current.pseudo_element.is_some() {
                self.invalid = true;
            }
            self.current.pseudo_element = Some(pe);
        }

        /// Called before adding any simple selector: materialize a pending
        /// combinator (flushing the previous compound) so the new simple
        /// selector starts a fresh compound.
        fn before_simple(&mut self) {
            // A pseudo-element terminates the selector: nothing may follow it
            // (no further simple selector, no combinator). E7-M2.
            if self.current.pseudo_element.is_some() {
                self.invalid = true;
            }
            if let Some(comb) = self.pending.take() {
                if self.current.is_empty() {
                    // combinator with no left-hand compound → invalid.
                    self.invalid = true;
                    return;
                }
                self.flush_current();
                self.parts.push(SelectorPart::Combinator(comb));
            }
        }

        /// Buffer a combinator. Whitespace → Descendant; an explicit combinator
        /// (`>`/`+`/`~`) overrides an adjacent pending Descendant. Two explicit
        /// combinators in a row → invalid.
        pub(crate) fn push_combinator(&mut self, comb: Combinator) {
            let new_explicit = !matches!(comb, Combinator::Descendant);
            match &self.pending {
                None => self.pending = Some(comb),
                Some(Combinator::Descendant) => {
                    // explicit overrides a pending Descendant; Descendant after
                    // Descendant is a no-op.
                    if new_explicit {
                        self.pending = Some(comb);
                    }
                }
                // pending is explicit:
                Some(_) => {
                    if new_explicit {
                        // explicit then explicit (`> >`, `+ +`, …) → invalid.
                        self.invalid = true;
                    }
                    // explicit then whitespace: keep the explicit.
                }
            }
        }

        fn flush_current(&mut self) {
            let done = std::mem::replace(&mut self.current, Compound::new());
            self.parts.push(SelectorPart::Compound(done));
        }

        /// Finalize. `None` when the selector is invalid or empty.
        pub(crate) fn finish(mut self) -> Option<Selector> {
            if self.invalid {
                return None;
            }
            // A trailing explicit combinator with no right-hand compound
            // (e.g. `div >`, `div +`) is malformed. The combinator is still
            // pending (never materialized), and `current` holds the left-hand
            // compound — so a non-empty `current` here means the combinator is
            // dangling.
            if matches!(self.pending, Some(ref c) if !matches!(c, Combinator::Descendant)) {
                return None;
            }
            if !self.current.is_empty() {
                self.flush_current();
            }
            if self.parts.is_empty() {
                return None;
            }
            Some(Selector::from_parts(self.parts))
        }
    }
}
