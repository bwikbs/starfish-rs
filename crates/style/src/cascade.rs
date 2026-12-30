//! The cascade (§4): collect matching declarations, order by precedence, apply.

use std::collections::HashMap;
use std::rc::Rc;

use starfish_css::{
    Component, Compound, Declaration, PseudoClass, PseudoElement, Rule, ScopeBlock,
    Selector, SelectorPart, Specificity,
};
use starfish_dom::{Document, NodeId};

use crate::computed::{BorderStyle, ComputedStyle, Content, Length, UnderlinePosition};
use crate::matching::{host_matches, matches};
use crate::properties::{
    apply_declaration, border_sides, border_width_mut, copy_property, css_wide_keyword,
    resolve_content, resolve_content_alt, substitute_attr_decl, EmContext,
};
use crate::rule_index::{AncestorMemo, RuleIndex, RuleMatch};

/// The `@container` blocks that may style an element, and the containers around it
/// (E25-M1).
#[derive(Clone, Copy)]
pub(crate) struct ContainerEnv<'a> {
    pub blocks: &'a [crate::container::Entry<'a>],
    pub around: Option<crate::container::Around<'a>>,
}

impl ContainerEnv<'_> {
    pub(crate) fn none() -> Self {
        ContainerEnv { blocks: &[], around: None }
    }

    /// The declarations of the rules in blocks that hold, for the element or its `side`.
    // shortcut: they come after all the other rules, also those later in the sheet;
    // number both together when a page has a later rule that must win.
    fn push<'d>(&'d self, doc: &Document, element: NodeId, side: Option<&PseudoElement>, matched: &mut Vec<MatchedDecl<'d>>, source_order: &mut usize) {
        for (origin, rank, cb) in self.blocks {
            if !self.around.is_some_and(|a| a.applies(cb)) {
                continue;
            }
            for rule in &cb.rules {
                let of = rule.selectors.iter().filter(|s| s.pseudo_element() == side && matches(doc, element, s));
                let Some(specificity) = of.map(|s| s.specificity).max() else { continue };
                for declaration in &rule.declarations {
                    matched.push(MatchedDecl {
                        origin: *origin,
                        inline: false,
                        layer: *rank,
                        specificity,
                        source_order: *source_order,
                        declaration,
                        context: 0,
                    });
                    *source_order += 1;
                }
            }
        }
    }
}

// Test-only counter: how many times the per-element match loop
// (`compute_matches`) actually ran. With caching ON, many elements share a
// result and never bump this — proving fewer full matches (E11-M2).
#[cfg(test)]
thread_local! {
    pub(crate) static CASCADE_MATCH_CALLS: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
    /// E139-M18: the elements cascaded.
    pub(crate) static CASCADE_CALLS: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Origin {
    UserAgent,
    Author,
    /// E139-M5: what an animation makes of the property at this time.
    Animation,
    Transition,
}

struct MatchedDecl<'a> {
    origin: Origin,
    /// Declaration came from the element's inline `style=""` attribute. Inline
    /// style outranks any author selector (normal declarations), so it sorts
    /// above non-inline author declarations regardless of specificity.
    inline: bool,
    /// Cascade-layer rank (E24-M2): `UNLAYERED` outside any `@layer`, else the
    /// layer's position in its sheet's declaration order. Among normal
    /// declarations larger wins; among `!important` the order inverts.
    layer: u32,
    specificity: Specificity,
    source_order: usize,
    declaration: &'a Declaration,
    /// E136-M2: the tree the rule is in, from the outermost one, the
    /// element's own (0), inwards.
    context: i32,
}

/// E136-M2: a rule in a shadow tree that matches an element outside it, by
/// `:host` or `::slotted()`.
pub(crate) struct ForeignRule<'a> {
    rule: &'a Rule,
    layer: u32,
    specificity: Specificity,
    context: i32,
}

/// E136-M2: the rules of the shadow trees `scoped` that match `node`, or its
/// pseudo-element `pe`, from outside: those of the tree it is slotted into, of
/// the one that slot is slotted into, ..., and of its own shadow tree.
pub(crate) fn foreign_rules<'a>(
    doc: &Document,
    node: NodeId,
    pe: Option<&PseudoElement>,
    scoped: &'a crate::scoped::Scoped<'a>,
    containers: Option<(&'a crate::container::Blocks<'a>, crate::container::Around)>,
) -> Vec<ForeignRule<'a>> {
    if scoped.is_empty() {
        return Vec::new();
    }
    let slots = std::iter::successors(doc.assigned_slot(node), |&s| doc.assigned_slot(s));
    let trees = slots.map(|slot| (doc.enclosing_shadow_root(slot), Some(slot)));
    let trees = trees.chain([(doc.shadow_root(node), None)]);
    let mut out = Vec::new();
    for (context, (sr, slot)) in (1..).zip(trees) {
        let Some((sr, sheets)) = sr.and_then(|sr| Some((sr, scoped.get(sr)?))) else {
            continue;
        };
        let hit = |sel: &&Selector| match (slot, sel.pseudo_element()) {
            // What is left of `::slotted()` is about the slot.
            (Some(slot), Some(PseudoElement::Slotted(list, inner))) => {
                inner.as_deref() == pe
                    && list.iter().any(|s| matches(doc, node, s))
                    && matches(doc, slot, sel)
            }
            (None, side) => side == pe && host_matches(doc, sr, sel, None) == Some(true),
            _ => false,
        };
        let author = sheets.iter().filter(|(origin, _)| *origin == Origin::Author);
        for &(rule, layer) in author.flat_map(|(_, rules)| rules) {
            let best = rule.selectors.iter().filter(hit).map(|s| s.specificity).max();
            if let Some(specificity) = best {
                out.push(ForeignRule { rule, layer, specificity, context });
            }
        }
        // E204-M4
        let Some((blocks, around)) = containers else { continue };
        for &(_, layer, cb) in blocks.within(Some(sr)).iter().filter(|b| around.applies(b.2)) {
            for rule in &cb.rules {
                let best = rule.selectors.iter().filter(hit).map(|s| s.specificity).max();
                if let Some(specificity) = best {
                    out.push(ForeignRule { rule, layer, specificity, context });
                }
            }
        }
    }
    out
}

fn push_foreign<'a>(
    foreign: &[ForeignRule<'a>],
    matched: &mut Vec<MatchedDecl<'a>>,
    source_order: &mut usize,
) {
    for f in foreign {
        for declaration in &f.rule.declarations {
            matched.push(MatchedDecl {
                origin: Origin::Author,
                inline: false,
                layer: f.layer,
                specificity: f.specificity,
                source_order: *source_order,
                declaration,
                context: f.context,
            });
            *source_order += 1;
        }
    }
}

/// The cascade's sort key (CSS Cascade 5 §6.1). E136-M2: with the context:
/// among normal declarations the outer tree wins, among important the inner.
fn cascade_key(m: &MatchedDecl) -> (u8, i32, bool, u32, Specificity, usize) {
    let important = m.declaration.important;
    (
        origin_rank(m.origin, important),
        if important { m.context } else { -m.context },
        m.inline,
        layer_key(m),
        m.specificity,
        m.source_order,
    )
}

/// Sort key contribution of the layer rank (E24-M2): for normal declarations
/// later-declared layers (larger rank) win, and unlayered (MAX) beats all; for
/// `!important` the order INVERTS — earlier layers win, and important unlayered
/// (MAX → 0) loses to any important layered declaration.
fn layer_key(m: &MatchedDecl) -> u32 {
    if m.declaration.important {
        u32::MAX - m.layer
    } else {
        m.layer
    }
}

/// Origin × importance rank, low→high precedence (§4.3 step 1):
/// UA-normal < Author-normal < animations < Author-important < UA-important
/// < transitions.
fn origin_rank(origin: Origin, important: bool) -> u8 {
    match (origin, important) {
        (Origin::UserAgent, false) => 0,
        (Origin::Author, false) => 1,
        (Origin::Animation, _) => 2,
        (Origin::Author, true) => 3,
        (Origin::UserAgent, true) => 4,
        (Origin::Transition, _) => 5,
    }
}

/// Whether `pc` is a structural / positional pseudo-class whose match depends on
/// the element's position among siblings or in the tree — which the cache key
/// (own features only) cannot capture.
fn pseudo_is_position_dependent(pc: &PseudoClass) -> bool {
    match pc {
        PseudoClass::FirstChild
        | PseudoClass::LastChild
        | PseudoClass::OnlyChild
        | PseudoClass::NthChild(_)
        | PseudoClass::NthOfType(_)
        | PseudoClass::FirstOfType
        | PseudoClass::LastOfType
        | PseudoClass::OnlyOfType
        | PseudoClass::NthLastChild(_)
        | PseudoClass::NthLastOfType(_)
        | PseudoClass::NthChildOf { .. }
        | PseudoClass::Root
        | PseudoClass::Empty
        // E29-M3: ancestor-/attribute-dependent → keep the cache off (safe).
        | PseudoClass::AnyLink
        | PseudoClass::Default
        | PseudoClass::PlaceholderShown
        | PseudoClass::Scope
        | PseudoClass::Lang(_)
        | PseudoClass::Dir(_) // E108-M5
        // E77-M2: interaction state lives on the Document (and `:hover`/`:active`/
        // `:focus-within` reach ancestors), which the key cannot capture → cache off.
        | PseudoClass::Hover
        | PseudoClass::Active
        | PseudoClass::Focus
        | PseudoClass::FocusVisible
        | PseudoClass::FocusWithin
        | PseudoClass::Target => true,
        // E36-M3: `:popover-open` reads a Document-side flag, not an attribute,
        // so `collect_attr_names` cannot key it. It IS own-feature only (depends
        // only on `el`'s own open state), so it stays position-INDEPENDENT (cache
        // ON); the `ElementKey` captures the open flag instead (see `key_for`) so
        // open/closed `[popover]` elements never alias.
        PseudoClass::PopoverOpen => false,
        PseudoClass::Modal => false, // E108-M5: keyed like `:popover-open`
        PseudoClass::Indeterminate => true, // E114-M3: a radio reads its group
        // `:has()` is ALWAYS position-dependent: its match reads the element's
        // subtree/siblings, which the own-feature cache key cannot capture.
        PseudoClass::Has(_) => true,
        // `:is()`/`:where()`/`:not()` are position-dependent iff any of their argument
        // selectors are (a combinator or a structural/`:has` pseudo inside).
        // `:is(.a, .b)` (plain compounds) stays position-INDEPENDENT (cache ON).
        PseudoClass::Is(list) | PseudoClass::Where(list) | PseudoClass::Not(list) => {
            list.iter().any(selector_is_position_dependent)
        }
        // E14-M3 form-state pseudos read only the element's own attributes (the
        // cache key captures those via `collect_attr_names`), so position-
        // INDEPENDENT — the cache stays ON.
        PseudoClass::Checked
        | PseudoClass::Defined // E154-M3: the element's name and state are in the key
        | PseudoClass::State(_)
        | PseudoClass::Disabled
        | PseudoClass::Enabled
        | PseudoClass::Required
        | PseudoClass::ReadOnly
        | PseudoClass::ReadWrite
        // E39-M3 validity pseudos read only the element's own attributes
        // (value/required/min/max/type/pattern), captured via collect_attr_names,
        // so position-INDEPENDENT — the cache stays ON.
        | PseudoClass::Valid
        | PseudoClass::Invalid
        | PseudoClass::InRange
        | PseudoClass::OutOfRange
        | PseudoClass::Optional
        // E33-M3: `:host` never matches via the ordinary matcher (always false),
        // so it is position-INDEPENDENT for caching purposes.
        | PseudoClass::Host(_)
        // tag/id/class/attr and unknown-pseudo NeverMatch are own-feature only.
        | PseudoClass::Visited
        | PseudoClass::NeverMatch => false,
    }
}

/// Whether a complete (`:is`/`:where` argument) selector is position-dependent:
/// it contains a combinator, or any compound carries a position-dependent
/// pseudo-class. Used to keep the cache OFF only when an `:is()`/`:where()`
/// argument actually needs tree/sibling context (E16-M1).
fn selector_is_position_dependent(sel: &Selector) -> bool {
    sel.parts.iter().any(|p| match p {
        SelectorPart::Combinator(_) => true,
        SelectorPart::Compound(c) => compound_is_position_dependent(c),
    })
}

/// E136-M3: with the namespace, which an ancestor can decide.
fn compound_is_position_dependent(c: &Compound) -> bool {
    c.ns.is_some() || c.pseudos.iter().any(pseudo_is_position_dependent)
}

/// Collect every attribute name a compound's matching depends on — including
/// names referenced INSIDE `:not(...)` — into `names`. The `ElementKey` must
/// record these attrs' values, else two elements differing only in a
/// `:not([attr])`-referenced attribute would share a key and mis-share the rule
/// match. Mirrors the `:not` recursion in `pseudo_is_position_dependent`.
fn collect_attr_names(c: &Compound, names: &mut Vec<String>) {
    for a in &c.attrs {
        names.push(a.name.clone());
    }
    for p in &c.pseudos {
        match p {
            // E14-M3 form-state pseudos read the element's own attributes (and the
            // input `type`); the key must capture them so two elements differing
            // only in e.g. `disabled` don't alias. (sort+dedup handles repeats.)
            PseudoClass::Checked => {
                names.push("checked".into());
                names.push("selected".into());
                names.push("type".into());
            }
            PseudoClass::Defined => names.push("is".into()),
            PseudoClass::Disabled | PseudoClass::Enabled => {
                names.push("disabled".into());
                names.push("type".into());
            }
            PseudoClass::Required => {
                names.push("required".into());
                names.push("type".into());
            }
            PseudoClass::ReadOnly | PseudoClass::ReadWrite => {
                names.push("readonly".into());
                names.push("type".into());
            }
            // E39-M3 validity pseudos read value/required/min/max/type/pattern; the
            // key must capture them so two controls differing only in e.g.
            // `required`/`value` don't alias in the CascadeCache.
            PseudoClass::Valid
            | PseudoClass::Invalid
            | PseudoClass::InRange
            | PseudoClass::OutOfRange
            | PseudoClass::Optional => {
                names.push("value".into());
                names.push("required".into());
                names.push("min".into());
                names.push("max".into());
                names.push("type".into());
                names.push("pattern".into());
            }
            // `:is()`/`:where()` keep the cache ON when their arguments are
            // own-feature only, so their referenced attr names must be keyed too
            // (E16-M1). Recurse into each argument compound.
            PseudoClass::Is(list) | PseudoClass::Where(list) | PseudoClass::Not(list) => {
                for s in list {
                    for part in &s.parts {
                        if let SelectorPart::Compound(c) = part {
                            collect_attr_names(c, names);
                        }
                    }
                }
            }
            // `:has()` disables the cache anyway, but collecting is harmless.
            PseudoClass::Has(list) => {
                for r in list {
                    for part in &r.selector.parts {
                        if let SelectorPart::Compound(c) = part {
                            collect_attr_names(c, names);
                        }
                    }
                }
            }
            _ => {}
        }
    }
}

/// The cache is safe only when every selector across all sheets is a single
/// compound matching purely on the element's own (position-independent)
/// features — tag/id/class/attr. Any combinator (descendant/child/sibling) or
/// structural/positional pseudo-class makes a match position-dependent, so a
/// per-element key can no longer identify the match set: disable caching.
fn sheets_are_position_independent(sheets: &[(Origin, Vec<(&Rule, u32)>)]) -> bool {
    for (_, rules) in sheets {
        for (rule, _) in rules {
            for sel in &rule.selectors {
                for part in &sel.parts {
                    match part {
                        SelectorPart::Combinator(_) => return false,
                        SelectorPart::Compound(c) => {
                            if compound_is_position_dependent(c) {
                                return false;
                            }
                        }
                    }
                }
            }
        }
    }
    true
}

/// Cache key for an element's selector-relevant features. Two elements with an
/// equal key are matched identically by every (position-independent) selector,
/// so they share a `compute_matches` result. `class` is the raw attribute string
/// (the matcher splits it the same way every time), and `attrs` carries this
/// element's value for each attr NAME any sheet selector references.
#[derive(PartialEq, Eq, Hash, Clone)]
struct ElementKey {
    tag: Option<String>,
    id: Option<String>,
    class: Option<String>,
    attrs: Vec<(String, Option<String>)>,
    /// E36-M3: the element's `:popover-open` state. Always `false` unless a sheet
    /// actually references `:popover-open` (else it stays out of the picture so
    /// non-popover pages key identically to before). Captured here — not via
    /// `attrs` — because the open flag lives on the `Document`, not an attribute.
    popover_open: bool,
    /// E108-M5: `:disabled`, which a `<fieldset disabled>` around it can set,
    /// and `:modal`.
    disabled: bool,
    modal: bool,
    /// E114-M1: the form control state (`:checked`, the validity pseudos and
    /// `:placeholder-shown` read it, not the attributes).
    state: Option<starfish_dom::ControlState>,
    /// E154-M3: what `:invalid` reads beyond the element: a radio's group, a form's controls.
    around: Option<bool>,
}

/// E36-M3: whether any sheet selector references `:popover-open` (recursing into
/// `:not`/`:is`/`:where`/`:has`). When false, the cache key omits the open flag
/// so non-popover pages key exactly as before.
fn sheets_use_popover_open(sheets: &[(Origin, Vec<(&Rule, u32)>)]) -> bool {
    fn compound_has(c: &Compound) -> bool {
        c.pseudos.iter().any(pseudo_has)
    }
    fn pseudo_has(p: &PseudoClass) -> bool {
        match p {
            PseudoClass::PopoverOpen => true,
            PseudoClass::Is(list) | PseudoClass::Where(list) | PseudoClass::Not(list) => {
                list.iter().any(selector_has)
            }
            PseudoClass::Has(list) => list.iter().any(|r| selector_has(&r.selector)),
            _ => false,
        }
    }
    fn selector_has(sel: &Selector) -> bool {
        sel.parts.iter().any(|p| match p {
            SelectorPart::Compound(c) => compound_has(c),
            SelectorPart::Combinator(_) => false,
        })
    }
    sheets
        .iter()
        .any(|(_, rules)| rules.iter().any(|(r, _)| r.selectors.iter().any(selector_has)))
}

/// What the cascade works out from the sheets alone (E108-M3: kept from call
/// to call, see `SheetFacts::of`).
struct SheetFacts {
    enabled: bool,
    /// Attr NAMES referenced by any attribute selector, sorted+deduped.
    attr_names: Vec<String>,
    /// E36-M3: whether any sheet references `:popover-open` (gates the key flag).
    uses_popover_open: bool,
    index: Rc<RuleIndex>,
}

/// The active rules the facts are of: the addresses of the rules, in order,
/// and the sheets they are in. A sheet never changes after it is parsed, and
/// with its id the address of a freed rule is not taken for a new one.
type FactsKey = (Vec<starfish_css::SheetId>, Vec<usize>);

thread_local! {
    /// The facts last used come last.
    static FACTS: std::cell::RefCell<Vec<(FactsKey, Rc<SheetFacts>)>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// How many sets of sheets are remembered: a page, its frames and scopes.
// shortcut: those of closed pages stay until others push them out (some
// 100 KB each); clear them with the page if that shows in the memory budget.
const FACTS_KEPT: usize = 8;

/// Per-`style_tree`-call memo: maps an `ElementKey` to the shared per-rule
/// match result (each rule's max matching specificity, or `None`). Stack-local
/// to one `style_tree` call, so it stays correct across getComputedStyle's
/// repeated calls and across multiple documents.
pub(crate) struct CascadeCache {
    facts: Rc<SheetFacts>,
    map: HashMap<ElementKey, Rc<Vec<RuleMatch>>>,
    /// E91-M4: candidate-rule index over the same sheets (shared with the
    /// pseudo-element cascades via `Rc`).
    pub(crate) index: Rc<RuleIndex>,
    /// E93-M3: this call's ancestor-feature memo (shared with the pseudos).
    pub(crate) anc: Rc<AncestorMemo>,
    /// E96-M4: computed styles by what an element's cascade reads (see
    /// `ShareKey`), each with its parent kept alive so the parent's address
    /// is not reused while the entry exists.
    shared: HashMap<ShareKey, (Rc<ComputedStyle>, Rc<ComputedStyle>)>,
    /// E139-M5: the declarations animations add to an element's.
    pub(crate) animated: Animated,
    /// E154-M5: the custom properties the next element had before.
    pub(crate) props: Option<Rc<crate::custom::CustomProps>>,
}

pub(crate) type Animated = HashMap<NodeId, Vec<(Origin, Declaration)>>;

/// E96-M4: everything a cascade without element-specific input (inline style,
/// presentational hints, `attr()`, `@container` / `@scope` / shadow rules)
/// reads: the parent style (by address), the matched rules with their
/// specificities, the root font size and the query-container size.
#[derive(PartialEq, Eq, Hash)]
struct ShareKey {
    parent: usize,
    rules: Vec<(u32, u32, u32, u32, u32)>,
    rfs: u32,
    cq: (Option<u32>, Option<u32>),
}

impl SheetFacts {
    fn of(sheets: &[(Origin, Vec<(&Rule, u32)>)], ids: Vec<starfish_css::SheetId>) -> Rc<Self> {
        if ids.is_empty() {
            return Rc::new(SheetFacts::new(sheets));
        }
        // The end of each list, too: which sheet a rule is in is in the index.
        let rules = sheets.iter().flat_map(|(_, rules)| {
            let each = rules.iter().map(|(r, _)| std::ptr::from_ref::<Rule>(r) as usize);
            each.chain([0])
        });
        let key = (ids, rules.collect());
        FACTS.with_borrow_mut(|kept| {
            let found = kept.iter().position(|(k, _)| *k == key);
            let entry = match found {
                Some(i) => kept.remove(i),
                None => (key, Rc::new(SheetFacts::new(sheets))),
            };
            let facts = entry.1.clone();
            if kept.len() == FACTS_KEPT {
                kept.remove(0);
            }
            kept.push(entry);
            facts
        })
    }

    fn new(sheets: &[(Origin, Vec<(&Rule, u32)>)]) -> Self {
        let mut attr_names: Vec<String> = Vec::new();
        for (_, rules) in sheets {
            for (rule, _) in rules {
                for sel in &rule.selectors {
                    for part in &sel.parts {
                        if let SelectorPart::Compound(c) = part {
                            collect_attr_names(c, &mut attr_names);
                        }
                    }
                }
            }
        }
        attr_names.sort();
        attr_names.dedup();
        SheetFacts {
            enabled: sheets_are_position_independent(sheets),
            attr_names,
            uses_popover_open: sheets_use_popover_open(sheets),
            index: Rc::new(RuleIndex::new(sheets)),
        }
    }
}

impl CascadeCache {
    /// `ids`: the sheets the rules of `sheets` are in; empty: not worth
    /// remembering (parsed for this call only).
    pub(crate) fn new(
        sheets: &[(Origin, Vec<(&Rule, u32)>)],
        ids: Vec<starfish_css::SheetId>,
    ) -> Self {
        let facts = SheetFacts::of(sheets, ids);
        CascadeCache {
            index: facts.index.clone(),
            facts,
            map: HashMap::new(),
            anc: Rc::default(),
            shared: HashMap::new(),
            animated: HashMap::new(),
            props: None,
        }
    }

    /// Build the key for `element`, reading the same attributes the matcher does.
    fn key_for(&self, doc: &Document, element: NodeId) -> ElementKey {
        ElementKey {
            tag: doc.tag_name(element).map(str::to_string),
            id: doc.get_attribute(element, "id").map(str::to_string),
            class: doc.get_attribute(element, "class").map(str::to_string),
            attrs: self
                .facts
                .attr_names
                .iter()
                .map(|n| (n.clone(), doc.get_attribute(element, n).map(str::to_string)))
                .collect(),
            popover_open: self.facts.uses_popover_open && doc.is_popover_open(element),
            disabled: doc.form_disabled(element),
            around: crate::matching::invalid_around(doc, element),
            modal: doc.is_modal(element),
            state: doc.control_state(element).cloned(),
        }
    }
}

/// The per-element match loop, factored out so its result can be memoized.
/// Returns the matching rules in fixed (sheet, rule) precedence order, each
/// with its max matching specificity. Pseudo-element selectors are skipped
/// (cascaded separately by `cascade_pseudo`).
// E91-M4: only the index's candidate selectors are tested, and the result is
// sparse (matched rules only) instead of one `Option` per rule.
fn compute_matches(
    doc: &Document,
    element: NodeId,
    sheets: &[(Origin, Vec<(&Rule, u32)>)],
    index: &RuleIndex,
    anc: &AncestorMemo,
) -> Vec<RuleMatch> {
    #[cfg(test)]
    CASCADE_MATCH_CALLS.with(|c| c.set(c.get() + 1));

    index.matches(doc, element, sheets, None, anc)
}

/// Record one custom-property declaration in `map`. A CSS-wide keyword (E84-M3)
/// takes the parent's value instead — custom properties are inherited, so
/// `unset` = `inherit`; `initial` (or no parent value) leaves it undefined.
fn set_custom(
    map: &mut crate::custom::CustomProps,
    decl: &Declaration,
    parent: &ComputedStyle,
) {
    let value = match css_wide_keyword(decl) {
        None => Some(&decl.value.components[..]),
        Some("initial") => None,
        Some("inherit") => parent.custom_props.get(&decl.name).map(|v| &**v),
        Some(_) => parent.custom_props.get(&decl.name).filter(|_| map.inherits(&decl.name)).map(|v| &**v),
    };
    match value {
        Some(v) => map.set(&decl.name, v),
        None => map.reset(&decl.name),
    };
}

/// Whether `decl` belongs to the cascade's first pass, for what other values
/// depend on: the font size (E85-M2: the `font` shorthand sets it as well; the
/// family can change it), E108-M4: what `ch` and `ex` are, the colour (`currentColor`), E108-M7: which
/// sides the logical properties are.
fn goes_first(decl: &Declaration) -> bool {
    matches!(
        decl.name.as_str(),
        "font-size" | "font" | "font-family" | "font-weight" | "font-style" | "color" | "direction" | "writing-mode"
    )
}

/// E108-M7: as in browsers, whose default font sizes are 16px and, for
/// `monospace` alone, 13px: a size that is not an absolute length changes with
/// the family.
fn monospace_size(style: &mut ComputedStyle, parent: &ComputedStyle) {
    let mono = |s: &ComputedStyle| matches!(&s.font_family[..], [f] if f.eq_ignore_ascii_case("monospace"));
    if style.font_size_absolute {
        return;
    }
    match (mono(parent), mono(style)) {
        (false, true) => style.font_size *= 13.0 / 16.0,
        (true, false) => style.font_size *= 16.0 / 13.0,
        _ => {}
    }
}

/// E149-M5: the initial `color`.
pub(crate) fn canvas_text(dark: bool) -> starfish_css::Rgba {
    match dark {
        true => starfish_css::dark_system_color("canvastext").expect("a system colour"),
        false => ComputedStyle::initial().color,
    }
}

/// E149-M5: the `color-scheme` of an element, which the colours of all its declarations
/// depend on, also those before it.
fn apply_scheme(
    style: &mut ComputedStyle,
    matched: &[MatchedDecl],
    ctx: EmContext<'_>,
    custom: &crate::custom::Values,
    parent: &ComputedStyle,
) {
    for m in matched {
        match m.declaration.name.as_str() {
            "color-scheme" => {
                apply_cascaded(style, m.declaration, ctx, custom, parent, &mut [false; 4]);
            }
            "all" => {
                let initial = css_wide_keyword(m.declaration) == Some("initial");
                style.dark = if initial { style.normal_dark } else { parent.dark };
            }
            _ => {}
        }
    }
}

/// Apply one cascaded declaration onto `style`, noting in `border_color_set`
/// whether each side's border color is explicit. A CSS-wide keyword value
/// (E84-M3) is not parsed: the property is copied from `parent` (`inherit`),
/// the initial style (`initial`) or the inheritance base (`unset`).
fn apply_cascaded(
    style: &mut ComputedStyle,
    decl: &Declaration,
    ctx: EmContext<'_>,
    custom: &crate::custom::Values,
    parent: &ComputedStyle,
    border_color_set: &mut [bool; 4],
) {
    // The sides whose border color `decl` sets, and whether it is a shorthand.
    let (sides, shorthand) = match border_sides(style, &decl.name) {
        Some((s, part @ ("" | "color"))) => (s, part.is_empty()),
        _ => (vec![], false),
    };
    // E127-M2: also one a `var()` gives.
    let kw = css_wide_keyword(decl).or_else(|| crate::properties::var_wide_keyword(decl, custom));
    // E137-M1
    if crate::svg::is_property(&decl.name) {
        match kw {
            Some(kw) => {
                style.takes_parent |= kw == "inherit"; // E164-M1
                return crate::svg::set_wide(style, &decl.name, kw, parent);
            }
            None if crate::properties::has_var(&decl.value.components) => {
                crate::svg::set_wide(style, &decl.name, "unset", parent);
            }
            None => {}
        }
    }
    if let Some(kw) = kw {
        let takes = style.takes_parent || kw == "inherit"; // E164-M1
        // E94-M5: `inherit` copies from `parent` itself, not a clone of it.
        let owned;
        let src = match kw {
            "inherit" => parent,
            "initial" => {
                // E149-M5
                owned = ComputedStyle {
                    color: canvas_text(style.dark),
                    dark: style.normal_dark,
                    normal_dark: style.normal_dark,
                    ..ComputedStyle::initial()
                };
                &owned
            }
            _ => {
                owned = parent.inherit_from();
                &owned
            }
        };
        let copied = copy_property(style, src, &decl.name);
        style.takes_parent = takes;
        if copied {
            // An inherited border color is explicit; the initial one is
            // currentColor again.
            let sides = if decl.name == "all" {
                vec![0, 1, 2, 3]
            } else {
                sides
            };
            for i in sides {
                border_color_set[i] = kw == "inherit";
            }
            return;
        }
    }
    // E127-M3: a `var()` value that does not resolve or fit leaves the
    // property unset (invalid at computed-value time), not as cascaded before.
    if crate::properties::has_var(&decl.value.components) {
        copy_property(style, &parent.inherit_from(), &decl.name);
    }
    // E149-M5: `currentColor` in a `color` is the parent's, also the second time.
    if decl.name == "color" && crate::properties::uses_current_color(&decl.value.components) {
        style.color = parent.color;
    }
    let explicit = apply_declaration(style, decl, ctx, custom);
    // A shorthand without a color resets it to currentColor.
    if explicit || shorthand {
        for i in sides {
            border_color_set[i] = explicit;
        }
    }
}

/// E108-M7: whole pixels, at least one (CSS Values 4 §6.2, "snap as a border width").
fn line_width(px: f32) -> f32 {
    if px > 0.0 { px.floor().max(1.0) } else { px }
}

/// End of the cascade (E87-M2): a border color not set explicitly is
/// currentColor (§1.3); a side whose style is `none` / `hidden` has a computed
/// width of 0.
// shortcut: the colour that isn't set is what a border with a light and a dark
// side is drawn in (E108-M9), also in `getComputedStyle`; keep both when a page
// reads it.
fn finish_borders(style: &mut ComputedStyle, border_color_set: [bool; 4]) {
    for (i, set) in border_color_set.into_iter().enumerate() {
        if !set {
            let kind = style.border_style[i];
            let shaded = matches!(kind, BorderStyle::Groove | BorderStyle::Ridge | BorderStyle::Inset | BorderStyle::Outset);
            let table = matches!(style.display, crate::Display::Table | crate::Display::InlineTable | crate::Display::TableCell);
            // As browsers do, or black would have no light side.
            style.border_color[i] = if shaded && !table { starfish_css::Rgba { r: 238, g: 238, b: 238, a: 255 } } else { style.color };
            style.border_current[i] = !shaded || table; // E139-M8
        } else {
            style.border_current[i] = false;
        }
        let shown = !style.border_style[i].is_none();
        let width = border_width_mut(style, i);
        // E122-M3: a `calc()` below 0 is clamped to it.
        *width = if shown {
            line_width(width.max(0.0))
        } else {
            0.0
        };
    }
    style.outline.width = line_width(style.outline.width);
    style.column_rule_width = line_width(style.column_rule_width); // E142-M3
    // E122-M3: so is a size or padding in px; one with a percent is clamped
    // where it is resolved.
    for l in [
        &mut style.width,
        &mut style.height,
        &mut style.min_width,
        &mut style.min_height,
        &mut style.max_width,
        &mut style.max_height,
        &mut style.padding_top,
        &mut style.padding_right,
        &mut style.padding_bottom,
        &mut style.padding_left,
    ] {
        if matches!(l, Length::Px(v) if *v < 0.0) {
            *l = Length::Px(0.0);
        }
    }
}

/// E125-M1: a `-webkit-box` that clamps lines (vertical, `-webkit-line-clamp`)
/// is a block container of its own (CSS Overflow 4 §4.2); another is a legacy
/// flexbox, a column when vertical.
fn finish_webkit_box(style: &mut ComputedStyle) {
    if !style.webkit_box {
        return;
    }
    let inline = style.display == crate::Display::InlineFlex;
    if style.box_orient_vertical && style.line_clamp.is_some() {
        use crate::Display::{FlowRoot, InlineBlock};
        style.display = if inline { InlineBlock } else { FlowRoot };
    } else if style.box_orient_vertical {
        style.flex_direction = crate::FlexDirection::Column;
    }
}

/// E108-M9: name the images as `image-orientation` wants them.
fn finish_images(style: &mut ComputedStyle, parent: &ComputedStyle) {
    if !style.image_orientation_none && !parent.image_orientation_none {
        return;
    }
    let none = ComputedStyle { image_orientation_none: style.image_orientation_none, ..ComputedStyle::initial() };
    fn name(image: &mut crate::BgImage, of: &ComputedStyle) {
        match image {
            crate::BgImage::Url(src) => *src = of.image_src(std::mem::take(src)),
            crate::BgImage::CrossFade { a, b, .. } => {
                name(a, of);
                name(b, of);
            }
            _ => {}
        }
    }
    let layers = style.background_layers.iter_mut().chain(style.mask.iter_mut().map(|m| &mut m.layer));
    let border = style.border_image.as_mut().and_then(|b| b.source.as_mut());
    for image in layers.map(|l| &mut l.image).chain(border) {
        name(image, &none);
    }
    if let Some(src) = style.list_style_image.take() {
        style.list_style_image = Some(none.image_src(src.into()).into());
    }
    if let crate::Content::Url(src) = &mut style.content {
        *src = none.image_src(std::mem::take(src));
    }
}

/// Cascade matching declarations from `sheets` (each tagged with an origin, in
/// precedence-base order) onto `style`, seeded by inheritance/initial.
// `foreign`: the matching rules of shadow trees around it (E136-M2).
#[cfg(test)]
#[allow(clippy::too_many_arguments)]
pub(crate) fn cascade(
    doc: &Document,
    element: NodeId,
    sheets: &[(Origin, Vec<(&Rule, u32)>)],
    ctx: EmContext<'_>,
    // E84-M3: the parent's computed style (the initial style for the root) —
    // what `inherit` copies from.
    parent: &ComputedStyle,
    style: &mut ComputedStyle,
    cache: &mut CascadeCache,
    containers: ContainerEnv,
    foreign: &[ForeignRule],
    // E62-M1: `@scope` blocks (UA + author) in precedence order. Empty on pages
    // without `@scope` → the loop below is skipped (byte-identical path).
    scope_blocks: &[(Origin, &ScopeBlock)],
) {
    let per_rule = match_rules(doc, element, sheets, cache);
    let hint = crate::hints::hint_css(doc, element);
    apply_rules(
        doc,
        element,
        sheets,
        ctx,
        parent,
        style,
        &per_rule,
        hint,
        containers,
        foreign,
        scope_blocks,
        &[],
    );
}

/// E96-M4: `parent.inherit_from()` cascaded like `cascade`, shared through
/// `cache` with every earlier element of the walk whose cascade read the same
/// inputs (`ShareKey`): siblings and cousins with the same matched rules get
/// one allocation.
#[allow(clippy::too_many_arguments)]
pub(crate) fn cascade_shared(
    doc: &Document,
    element: NodeId,
    sheets: &[(Origin, Vec<(&Rule, u32)>)],
    ctx: EmContext<'_>,
    parent: &Rc<ComputedStyle>,
    cache: &mut CascadeCache,
    containers: ContainerEnv,
    foreign: &[ForeignRule],
    scope_blocks: &[(Origin, &ScopeBlock)],
) -> Rc<ComputedStyle> {
    #[cfg(test)]
    CASCADE_CALLS.set(CASCADE_CALLS.get() + 1);
    let per_rule = match_rules(doc, element, sheets, cache);
    let hint = crate::hints::hint_css(doc, element);
    let plain = hint.is_none()
        && doc
            .get_attribute(element, "style")
            .is_none_or(|s| s.trim().is_empty())
        && containers.blocks.is_empty()
        && scope_blocks.is_empty()
        && foreign.is_empty()
        && !cache.animated.contains_key(&element);
    let key = plain.then(|| ShareKey {
        parent: Rc::as_ptr(parent) as usize,
        rules: per_rule
            .iter()
            .map(|&(si, ri, s)| (si, ri, s.a, s.b, s.c))
            .collect(),
        rfs: ctx.root_font_size.to_bits(),
        cq: (
            ctx.viewport.container_width.map(f32::to_bits),
            ctx.viewport.container_height.map(f32::to_bits),
        ),
    });
    if let Some(hit) = key.as_ref().and_then(|k| cache.shared.get(k)) {
        return hit.1.clone();
    }
    let mut style = parent.inherit_from();
    let uses_attr = apply_rules(
        doc,
        element,
        sheets,
        ctx,
        parent,
        &mut style,
        &per_rule,
        hint,
        containers,
        foreign,
        scope_blocks,
        cache.animated.get(&element).map_or(&[], |d| d),
    );
    // E154-M5: those it had, when they are the same: then so are its children's, without
    // a look at each of hundreds.
    if let Some(was) = &cache.props {
        if !Rc::ptr_eq(was, &style.custom_props) && was.same(&style.custom_props) {
            style.custom_props = was.clone();
        }
    }
    // E108-M4: a flex / grid item does not float (Flexbox §3).
    // shortcut: not for a child of a `display: contents` box in between, nor
    // a pseudo-element, and `getComputedStyle` says `none` too; pass the
    // container down when a page floats one.
    use crate::{Display, Float};
    if matches!(parent.display, Display::Flex | Display::InlineFlex | Display::Grid | Display::InlineGrid) {
        style.float = Float::None;
    }
    let style = Rc::new(style);
    if let Some(key) = key.filter(|_| !uses_attr) {
        cache.shared.insert(key, (parent.clone(), style.clone()));
    }
    style
}

/// The matched rules of `element` (E96-M4: split out of `cascade`).
fn match_rules(
    doc: &Document,
    element: NodeId,
    sheets: &[(Origin, Vec<(&Rule, u32)>)],
    cache: &mut CascadeCache,
) -> Rc<Vec<RuleMatch>> {
    // Per-rule match set (one entry per rule, in the same fixed (sheet, rule)
    // order `compute_matches` walks). Shared across elements with equal keys
    // when caching is enabled.
    if cache.facts.enabled {
        let key = cache.key_for(doc, element);
        if let Some(hit) = cache.map.get(&key) {
            hit.clone()
        } else {
            let v = Rc::new(compute_matches(
                doc,
                element,
                sheets,
                &cache.index,
                &cache.anc,
            ));
            cache.map.insert(key, v.clone());
            v
        }
    } else {
        Rc::new(compute_matches(
            doc,
            element,
            sheets,
            &cache.index,
            &cache.anc,
        ))
    }
}

/// Cascade `per_rule` (and `hint`, the element's presentational hints) onto
/// `style`, seeded by inheritance / initial. Returns whether an `attr()` was
/// substituted (the result then depends on the element's attributes).
// E96-M4: the declaration half of `cascade`.
#[allow(clippy::too_many_arguments)]
fn apply_rules(
    doc: &Document,
    element: NodeId,
    sheets: &[(Origin, Vec<(&Rule, u32)>)],
    ctx: EmContext<'_>,
    parent: &ComputedStyle,
    style: &mut ComputedStyle,
    per_rule: &[RuleMatch],
    hint: Option<String>,
    containers: ContainerEnv,
    foreign: &[ForeignRule],
    scope_blocks: &[(Origin, &ScopeBlock)],
    animated: &[(Origin, Declaration)],
) -> bool {
    let mut uses_attr = false;
    let mut matched: Vec<MatchedDecl> = Vec::new();
    let mut source_order = 0usize;

    // E89-M5: HTML presentational hints — author declarations with zero
    // specificity, in the lowest layer and first in source order, so every
    // author rule (layered or not) and the inline style beat them. Built per
    // element outside the match cache, so attributes never alias in it.
    let hint_sheet = hint.map(|css| starfish_css::parse_stylesheet(&format!("*{{{css}")));
    if let Some(rule) = hint_sheet.as_ref().and_then(|s| s.rules.first()) {
        for decl in &rule.declarations {
            matched.push(MatchedDecl {
                origin: Origin::Author,
                inline: false,
                layer: 0,
                specificity: Specificity { a: 0, b: 0, c: 0 },
                source_order,
                declaration: decl,
                context: i32::MAX, // E136-M2: below every tree's rules
            });
            source_order += 1;
        }
    }

    // Rebuild the `MatchedDecl` list from `per_rule` (matched rules in the SAME
    // (sheet, rule) order the full scan walked), preserving the per-rule
    // source_order increments so the downstream sort tiebreak is identical.
    for &(si, ri, spec) in per_rule.iter() {
        let (origin, rules) = &sheets[si as usize];
        let (rule, rank) = &rules[ri as usize];
        for decl in &rule.declarations {
            matched.push(MatchedDecl {
                origin: *origin,
                inline: false,
                layer: *rank,
                specificity: spec,
                source_order,
                declaration: decl,
                context: 0,
            });
            source_order += 1;
        }
    }

    // Inline `style=""` attribute: parsed as one Author rule whose declarations
    // outrank every author selector (normal declarations). Held in a local so
    // its declarations can be borrowed for the lifetime of the cascade. `!important`
    // inside the inline style is honored via `decl.important` + `origin_rank`.
    let inline_sheet = doc
        .get_attribute(element, "style")
        .filter(|s| !s.trim().is_empty())
        // E126-M2: closed by the end (an unclosed `url(` would take a `}` in).
        .map(|s| starfish_css::parse_stylesheet(&format!("*{{{s}")));
    if let Some(sheet) = &inline_sheet {
        if let Some(rule) = sheet.rules.first() {
            for decl in &rule.declarations {
                matched.push(MatchedDecl {
                    origin: Origin::Author,
                    inline: true,
                    layer: crate::UNLAYERED,
                    specificity: Specificity { a: 0, b: 0, c: 0 },
                    source_order,
                    declaration: decl,
                    context: 0,
                });
                source_order += 1;
            }
        }
    }

    containers.push(doc, element, None, &mut matched, &mut source_order); // E25-M1

    // E62-M1: `@scope (<root>) { … }` blocks. For each block, a rule applies to
    // this element iff the element matches the inner selector AND is in scope
    // (a descendant-or-self of an element matching the scope root). The scope
    // root adds NO specificity (MVP): scoping is a match filter. Appended after
    // source-order rules so a matching scoped rule wins ties at equal
    // specificity (it appeared later in source order). Skipped entirely when
    // there are no blocks (byte-identical path).
    for (origin, sb) in scope_blocks {
        if !element_in_scope(doc, element, &sb.root, &sb.limit) {
            continue;
        }
        for rule in &sb.rules {
            let mut best: Option<Specificity> = None;
            for sel in &rule.selectors {
                if sel.pseudo_element().is_none()
                    && scope_rule_matches(doc, element, sel, &sb.root)
                {
                    best =
                        Some(best.map_or(sel.specificity, |b: Specificity| b.max(sel.specificity)));
                }
            }
            let Some(spec) = best else { continue };
            for decl in &rule.declarations {
                matched.push(MatchedDecl {
                    origin: *origin,
                    inline: false,
                    layer: crate::UNLAYERED,
                    specificity: spec,
                    source_order,
                    declaration: decl,
                    context: 0,
                });
                source_order += 1;
            }
        }
    }

    push_foreign(foreign, &mut matched, &mut source_order);
    // E139-M5
    for (origin, declaration) in animated {
        matched.push(MatchedDecl {
            origin: *origin,
            inline: false,
            layer: crate::UNLAYERED,
            specificity: Specificity { a: 0, b: 0, c: 0 },
            source_order,
            declaration,
            context: 0,
        });
        source_order += 1;
    }

    // Ascending sort: applied first → last wins (stable preserves source order
    // already encoded, but key includes it explicitly). `inline` orders just
    // above non-inline within the same origin/importance rank.
    matched.sort_by_key(cascade_key);

    // Pass 0 (E13-M2): resolve custom properties (`--name`) first, in cascade
    // order, before any `var()` is consumed. Only rebuild the Rc map if at least
    // one custom prop is declared on this element; otherwise the inherited Rc is
    // shared unchanged (the common, byte-identical case).
    let mut custom_map: Option<crate::custom::CustomProps> = None;
    for m in matched
        .iter()
        .filter(|m| m.declaration.name.starts_with("--"))
    {
        let map = custom_map.get_or_insert_with(|| (*style.custom_props).clone());
        set_custom(map, m.declaration, parent);
    }
    if let Some(map) = custom_map {
        let names = matched.iter().map(|m| m.declaration.name.as_str());
        let names = names.filter(|n| n.starts_with("--"));
        style.custom_props = map.declared(&style.custom_props, names);
    }
    let custom = style.custom_props.clone();

    // E149-M5: the initial `color` is CanvasText, which the scheme of the root decides.
    let of_scheme;
    let mut parent = parent;
    apply_scheme(style, &matched, ctx, &custom, parent);
    if style.dark && doc.parent(element) == Some(doc.root()) {
        of_scheme = ComputedStyle { color: canvas_text(true), ..parent.clone() };
        style.color = of_scheme.color;
        parent = &of_scheme;
    }

    // E116-M1: an author `revert` takes the property's value from the UA
    // origin: the style of the UA declarations alone, computed only then.
    // shortcut: `revert-layer` reverts to the UA origin too (not to the layer
    // before), and the UA pass skips `attr()`; both are rare.
    let reverts = |m: &MatchedDecl| m.origin == Origin::Author && is_revert(m.declaration);
    let ua = matched.iter().any(reverts).then(|| {
        let (mut ua, mut set) = (style.clone(), [false; 4]);
        let decls = || {
            let ua_origin = |m: &&MatchedDecl| m.origin == Origin::UserAgent;
            matched
                .iter()
                .filter(ua_origin)
                .filter(|m| !m.declaration.name.starts_with("--"))
        };
        for m in decls().filter(|m| goes_first(m.declaration)) {
            apply_cascaded(&mut ua, m.declaration, ctx, &custom, parent, &mut set);
        }
        monospace_size(&mut ua, parent);
        for m in decls().filter(|m| m.declaration.name != "font-size") {
            apply_cascaded(&mut ua, m.declaration, ctx, &custom, parent, &mut set);
        }
        (ua, set)
    });
    let revert = |style: &mut ComputedStyle, m: &MatchedDecl, set: &mut [bool; 4]| {
        let Some((ua, ua_set)) = ua.as_ref().filter(|_| reverts(m)) else {
            return false;
        };
        let name = m.declaration.name.as_str();
        let sides = crate::properties::border_sides(style, name).map(|s| s.0);
        let takes = style.takes_parent || ua.takes_parent; // E164-M1
        let copied = copy_property(style, ua, name);
        style.takes_parent = takes;
        if !copied {
            return false;
        }
        let sides = if name == "all" {
            vec![0, 1, 2, 3]
        } else {
            sides.unwrap_or_default()
        };
        for i in sides {
            set[i] = ua_set[i];
        }
        true
    };

    // Pass 1: apply font-size first so `em` on other lengths resolves against
    // this element's own computed font-size (§5.3). `--*` are excluded (already
    // handled in pass 0). A `font` shorthand (E85-M2) sets the size too, so it
    // is applied here in cascade order with the `font-size` declarations; pass 2
    // applies it again in its place for the other longhands, keeping this size.
    let mut border_color_set = [false; 4];
    for m in matched.iter().filter(|m| goes_first(m.declaration)) {
        if matches!(m.declaration.name.as_str(), "font-size" | "font") {
            style.font_size_absolute = parent.font_size_absolute;
        }
        if revert(style, m, &mut border_color_set) {
            continue;
        }
        apply_cascaded(
            style,
            m.declaration,
            ctx,
            &custom,
            parent,
            &mut border_color_set,
        );
    }
    monospace_size(style, parent);
    for m in matched
        .iter()
        .filter(|m| !matches!(m.declaration.name.as_str(), "font-size" | "color-scheme"))
        .filter(|m| !m.declaration.name.starts_with("--"))
    {
        if revert(style, m, &mut border_color_set) {
            continue;
        }
        // E24-M3: expand `attr()` against this element before applying.
        let font_size = (style.font_size, style.font_size_absolute);
        let sub = substitute_attr_decl(m.declaration, doc, element);
        uses_attr |= sub.is_some();
        let decl = sub.as_ref().unwrap_or(m.declaration);
        apply_cascaded(
            style,
            decl,
            ctx,
            &custom,
            parent,
            &mut border_color_set,
        );
        if decl.name == "font" {
            let own = std::mem::replace(&mut style.font_size, font_size.0);
            style.font_size_absolute = font_size.1;
            if own != font_size.0 {
                crate::properties::font_line_height(style, &decl.value.components, ctx);
            }
        }
    }

    finish_borders(style, border_color_set);
    finish_webkit_box(style);
    style.overflow = style.overflow.computed();
    // E142-M1: containment has no effect on the parts of a ruby (CSS Contain 2 §3).
    // shortcut: `getComputedStyle` has none there either; upgrade with ruby boxes.
    if matches!(doc.tag_name(element), Some("rt" | "rb" | "rtc" | "rbc" | "rp")) {
        (style.contain_size, style.contain_inline_size) = (false, false);
        (style.contain_layout, style.contain_paint) = (false, false);
    }
    finish_images(style, parent);
    style.appearance_fallback = disables_appearance(&matched, || crate::matching::is_drop_down(doc, element));
    // E159-M1: a native checkbox or radio button has no padding and no border.
    if !style.appearance_none && crate::matching::is_check(doc, element) {
        let none = Length::Px(0.0);
        (style.padding_top, style.padding_right) = (none.clone(), none.clone());
        (style.padding_bottom, style.padding_left) = (none.clone(), none);
        (style.border_top_width, style.border_right_width) = (0.0, 0.0);
        (style.border_bottom_width, style.border_left_width) = (0.0, 0.0);
    }
    let uses_lang = auto_by_language(style, &matched, doc, element);
    uses_attr || uses_lang
}

/// E134-M4: `auto` positions of emphasis marks and of the underline of vertical
/// text, which depend on the language of `element`. Returns whether there are
/// any: such a style is not shared.
// shortcut: the computed value is the side used, so a child in another language
// keeps the marks of its parent; keep `auto` when a page mixes them.
fn auto_by_language(
    style: &mut ComputedStyle,
    matched: &[MatchedDecl],
    doc: &Document,
    element: NodeId,
) -> bool {
    let is = |of: &[&str]| {
        let lang = crate::matching::language(doc, element).split('-').next().unwrap_or("");
        of.iter().any(|l| lang.eq_ignore_ascii_case(l))
    };
    let emphasis = matched.iter().rev().find(|m| m.declaration.name == "text-emphasis-position");
    let emphasis = emphasis.is_some_and(|m| keyword(m.declaration, "auto"));
    if emphasis {
        style.text_emphasis_over = !is(&["zh"]);
    }
    let underline = style.writing_mode.is_vertical()
        && !style.text_decoration_line.is_none()
        && style.text_underline_position == UnderlinePosition::Auto;
    if underline && is(&["ja", "ko", "mn"]) {
        style.text_underline_position = UnderlinePosition::Right;
    }
    emphasis || underline
}

/// Whether `decl`'s whole value is the keyword `k` (ASCII case-insensitive).
fn keyword(decl: &Declaration, k: &str) -> bool {
    matches!(decl.value.components.as_slice(), [Component::Keyword(w)] if w.eq_ignore_ascii_case(k))
}

/// E116-M1: `revert` or `revert-layer`.
fn is_revert(decl: &Declaration) -> bool {
    keyword(decl, "revert") || keyword(decl, "revert-layer")
}

/// E116-M1: whether the winning declaration of an appearance-disabling
/// property (CSS UI 4 §7.1.1: the background and border properties) is an
/// author one and not `revert`. `matched` is in cascade order. `appearance:
/// menulist-button` keeps the drop-down select's look whatever the author
/// background (CSS UI 4 §7.1.2).
// shortcut: a shorthand and its longhand count apart (`border: …` then a UA
// `border-top-color` wins over neither), as no page relies on it.
fn disables_appearance(matched: &[MatchedDecl], drop_down: impl Fn() -> bool) -> bool {
    let disabling = |n: &str| {
        (n.starts_with("background") || n.starts_with("border"))
            && !matches!(
                n,
                "border-collapse"
                    | "border-spacing"
                    | "border-shape"
                    | "background-repeat"
                    | "background-blend-mode"
            )
    };
    let appearance = matched
        .iter()
        .rev()
        .find(|m| m.declaration.name == "appearance");
    // E159-M4: a drop-down with a box of its own; for all others it is `auto`.
    if appearance.is_some_and(|m| keyword(m.declaration, "menulist-button")) {
        return drop_down();
    }
    let mut seen: Vec<&str> = Vec::new();
    for m in matched.iter().rev() {
        let name = m.declaration.name.as_str();
        if !disabling(name) || seen.contains(&name) {
            continue;
        }
        seen.push(name);
        if m.origin == Origin::Author && !is_revert(m.declaration) {
            return true;
        }
    }
    false
}

/// Cascade the `::before`/`::after` pseudo-element of `element` for one `side`
/// (E7-M2). Only rules whose subject selector targets this pseudo-element side
/// (and that match `element`) are considered. The pseudo is a child of the
/// element, so it inherits from `element_style`. Returns `Some((style, text))`
/// iff a box-generating `content` (a `Text`, including `""`) was resolved;
/// `None` for no matching rule, no `content`, or `content:none/normal`.
#[allow(clippy::too_many_arguments)]
pub(crate) fn cascade_pseudo(
    doc: &Document,
    element: NodeId,
    side: PseudoElement,
    element_style: &ComputedStyle,
    sheets: &[(Origin, Vec<(&Rule, u32)>)],
    // E91-M4: the index over `sheets` (the scope's `CascadeCache::index`).
    index: &RuleIndex,
    // E93-M3: the scope's `CascadeCache::anc`.
    anc: &AncestorMemo,
    ctx: EmContext<'_>,
    containers: ContainerEnv, // E204-M4
    counters: &mut crate::counters::CounterState,
    foreign: &[ForeignRule], // E136-M2
    // E53-M3: boxed return so the large `(ComputedStyle, String)` result lives on
    // the heap, not in the recursive caller's (`style_node`) stack frame.
) -> Option<Box<(ComputedStyle, String)>> {
    let mut matched: Vec<MatchedDecl> = Vec::new();
    let mut source_order = 0usize;

    // E91-M4: candidate rules from the index, in (sheet, rule) order.
    for (si, ri, spec) in index.matches(doc, element, sheets, Some(&side), anc) {
        let (origin, rules) = &sheets[si as usize];
        let (rule, rank) = &rules[ri as usize];
        for decl in &rule.declarations {
            matched.push(MatchedDecl {
                origin: *origin,
                inline: false,
                layer: *rank,
                specificity: spec,
                source_order,
                declaration: decl,
                context: 0,
            });
            source_order += 1;
        }
    }
    push_foreign(foreign, &mut matched, &mut source_order);
    containers.push(doc, element, Some(&side), &mut matched, &mut source_order);
    if matched.is_empty() {
        return None; // no ::side rule at all → no box.
    }
    // E93-M3: `::before`/`::after` without a `content` declaration resolve to
    // `Content::Normal` → no box (and no counter / quote side effect), so skip
    // computing a style that would be dropped.
    if matches!(side, PseudoElement::Before | PseudoElement::After)
        && !matched.iter().any(|m| m.declaration.name == "content")
    {
        return None;
    }

    // Base = inherit from the originating element (the pseudo is its child). The
    // pseudo's `em` basis is the element's font-size (the pseudo inherits it).
    let mut style = element_style.inherit_from();
    let pctx = EmContext {
        parent_font_size: element_style.font_size,
        root_font_size: ctx.root_font_size,
        viewport: ctx.viewport,
        counter_styles: ctx.counter_styles, // E42-M3
    };

    matched.sort_by_key(cascade_key);

    // Custom properties declared on the pseudo (E13-M2), resolved before any
    // `var()`. The pseudo inherits the element's custom props via `inherit_from`.
    let mut custom_map: Option<crate::custom::CustomProps> = None;
    for m in matched
        .iter()
        .filter(|m| m.declaration.name.starts_with("--"))
    {
        let map = custom_map.get_or_insert_with(|| (*style.custom_props).clone());
        set_custom(map, m.declaration, element_style);
    }
    if let Some(map) = custom_map {
        let names = matched.iter().map(|m| m.declaration.name.as_str());
        let names = names.filter(|n| n.starts_with("--"));
        style.custom_props = map.declared(&style.custom_props, names);
    }
    let custom = style.custom_props.clone();

    apply_scheme(&mut style, &matched, pctx, &custom, element_style); // E149-M5

    // font-size first (so `em` resolves), then the rest; `content` resolved from
    // the winning (last) `content` declaration.
    let mut content = Content::Normal;
    let mut content_decl = None;
    let mut border_color_set = [false; 4];
    for m in matched.iter().filter(|m| goes_first(m.declaration)) {
        if matches!(m.declaration.name.as_str(), "font-size" | "font") {
            style.font_size_absolute = element_style.font_size_absolute;
        }
        apply_cascaded(
            &mut style,
            m.declaration,
            pctx,
            &custom,
            element_style,
            &mut border_color_set,
        );
    }
    monospace_size(&mut style, element_style);
    for m in matched
        .iter()
        .filter(|m| !matches!(m.declaration.name.as_str(), "font-size" | "color-scheme"))
        .filter(|m| !m.declaration.name.starts_with("--"))
    {
        if m.declaration.name == "content" {
            // E127-M3: its `var()`s substituted; one that does not resolve
            // makes it `normal`.
            let decl = crate::properties::substitute_var_decl(m.declaration, &custom);
            // E120-M3: an invalid one is dropped.
            match decl {
                Some(decl) if content_valid(&decl) => {
                    if content_uses_counters(&decl) {
                        counters.touch(); // E95-M2
                    }
                    content_decl = Some(decl); // E105-M5: the last one, below
                }
                Some(_) => {}
                None => content_decl = None,
            }
        } else {
            let font_size = (style.font_size, style.font_size_absolute);
            let sub = substitute_attr_decl(m.declaration, doc, element);
            let decl = sub.as_ref().unwrap_or(m.declaration);
            apply_cascaded(
                &mut style,
                decl,
                pctx,
                &custom,
                element_style,
                &mut border_color_set,
            );
            if decl.name == "font" {
                let own = std::mem::replace(&mut style.font_size, font_size.0);
                style.font_size_absolute = font_size.1;
                if own != font_size.0 {
                    crate::properties::font_line_height(&mut style, &decl.value.components, pctx);
                }
            }
        }
    }
    finish_borders(&mut style, border_color_set);
    finish_webkit_box(&mut style);
    style.overflow = style.overflow.computed();
    finish_images(&mut style, element_style);

    // E115-M4: `auto` takes the marks of the parent's language, as
    // Chrome (`quotes-030`: a `<q lang=ja>` in English text gets `‘`).
    let pairs = || match element_style.quotes.as_deref() {
        Some(p) => p.clone(),
        None => {
            let at = doc.parent(element).filter(|&p| doc.tag_name(p).is_some());
            crate::counters::auto_quotes(crate::matching::language(doc, at.unwrap_or(element)))
        }
    };
    // E105-M5: a pseudo-element that is generated changes counters itself,
    // before its own `content` reads them (E120-M2: for what follows it too).
    // E120-M3: quote keywords among other values move a depth of their own,
    // which is the live one once the content is final.
    let mut depth = counters.quote_depth;
    if let Some(decl) = &content_decl {
        let mut quote = |op| crate::counters::quote_mark(&mut depth, op, &pairs());
        content = resolve_content(doc, element, decl, counters, &mut quote);
        if crate::counters::counts(&style)
            && style.display != crate::Display::None
            && !matches!(content, Content::None | Content::Normal)
        {
            counters.touch();
            counters.apply(&style);
            depth = counters.quote_depth;
            let mut quote = |op| crate::counters::quote_mark(&mut depth, op, &pairs());
            content = resolve_content(doc, element, decl, counters, &mut quote);
        }
        style.content_alt = resolve_content_alt(doc, element, decl, counters);
    }
    counters.quote_depth = depth;

    // E53-M3: a quote `content` keyword resolves to its mark here, using + updating
    // the live quote depth. The pair set is the originating element's `quotes`
    // (the UA default when `auto`/unset). The resolved string replaces the quote
    // variant with `Content::Text` so layout treats it as ordinary text.
    if let Content::OpenQuote | Content::CloseQuote | Content::NoOpenQuote
    | Content::NoCloseQuote = content
    {
        let op = match content {
            Content::OpenQuote => crate::counters::QuoteOp::Open,
            Content::CloseQuote => crate::counters::QuoteOp::Close,
            Content::NoOpenQuote => crate::counters::QuoteOp::NoOpen,
            _ => crate::counters::QuoteOp::NoClose,
        };
        let mark = counters.apply_quote(op, &pairs());
        content = Content::Text(mark);
    }

    // E53-M2: carry the resolved `content` on the pseudo's style so the box tree
    // can tell a `url(...)` image pseudo apart from a text pseudo.
    style.content = content.clone();
    match content {
        Content::Text(s) => Some(Box::new((style, s))),
        // E53-M2: `content: url(...)` → keep the url in the content string so the
        // box tree can build an image replaced box (style.content marks it a Url).
        Content::Url(src) => Some(Box::new((style, src))),
        // E35-M1: `::marker` produces a styled marker box even without an explicit
        // `content` (color/font-only rules); the empty string means "keep the
        // default bullet/ordinal text". For ::before/::after, no `content` →
        // no generated box.
        // E35-M2: `::placeholder` likewise keeps a style-only rule (its text comes
        // from the control's `placeholder` attribute, not `content`).
        // E35-M3: `::first-letter` likewise keeps a style-only rule; the styled
        // letter comes from the block's first text run, not `content`.
        Content::None | Content::Normal
            if side == PseudoElement::Marker
                || side == PseudoElement::Placeholder
                || side == PseudoElement::FirstLetter
                || side == PseudoElement::FirstLine =>
        {
            Some(Box::new((style, String::new())))
        }
        Content::None | Content::Normal => None,
        // E53-M3: quote variants were already resolved to `Content::Text` above.
        Content::OpenQuote | Content::CloseQuote | Content::NoOpenQuote
        | Content::NoCloseQuote => unreachable!("quote content resolved to Text above"),
    }
}

/// E95-M2: whether a `content` declaration reads the counter / quote state.
/// E120-M3: whether each `counter()` / `counters()` of a `content` value has
/// the arguments it takes.
fn content_valid(decl: &Declaration) -> bool {
    decl.value.components.iter().all(|c| match c {
        Component::Function { name, raw_args } if name.eq_ignore_ascii_case("counter") => {
            crate::counters::counter_args_valid(raw_args, false)
        }
        Component::Function { name, raw_args } if name.eq_ignore_ascii_case("counters") => {
            crate::counters::counter_args_valid(raw_args, true)
        }
        _ => true,
    })
}

pub(crate) fn content_uses_counters(decl: &Declaration) -> bool {
    decl.value.components.iter().any(|c| match c {
        Component::Function { name, .. } => {
            name.eq_ignore_ascii_case("counter") || name.eq_ignore_ascii_case("counters")
        }
        Component::Keyword(k) => k.to_ascii_lowercase().ends_with("-quote"),
        _ => false,
    })
}

// E62-M1: `@scope` membership. An element is in scope iff it, or one of its
// ancestors, matches any of the scope-root selectors (descendant-or-self of a
// root). Walks up the parent chain from `element` (inclusive) to the document
// root.
//
// E62-M2: `to (<limit>)` bounds the scope (a "donut"). The limit is exclusive:
// an element matching `<limit>`, and everything below it, is OUT of scope. The
// element is in scope iff there is an ancestor-or-self `R` matching `root` such
// that, on the path `element → R` (excluding `R`), no node (including `element`
// itself) matches `limit`. `limit` empty = no boundary (M1 behavior).
fn element_in_scope(
    doc: &Document,
    element: NodeId,
    root: &[Selector],
    limit: &[Selector],
) -> bool {
    let mut cur = Some(element);
    while let Some(node) = cur {
        if doc.tag_name(node).is_some() {
            // Reaching a root match: in scope, since no limit was crossed on the
            // way up (we'd have returned false already). The root itself is never
            // treated as a limit boundary.
            if root.iter().any(|s| matches(doc, node, s)) {
                return true;
            }
            // A non-root node on the path matching the limit cuts off the scope
            // (the limit element and its descendants are excluded).
            if !limit.is_empty() && limit.iter().any(|s| matches(doc, node, s)) {
                return false;
            }
        }
        cur = doc.parent(node);
    }
    false
}

// E62-M3: match a `@scope` block's inner rule selector against `element`, with
// `:scope` / `&` (both modeled as `PseudoClass::Scope`) resolving to the scope
// root rather than the document root. The element is already known to be in
// scope (the caller checked `element_in_scope`). Three cases:
//   * The selector references no `:scope`/`&` → ordinary match.
//   * The selector IS exactly `:scope` (a single bare-`Scope` compound) → it
//     targets the scope root itself: matches iff `element` matches the scope
//     `root` selector (i.e. it is a scope-root element, and — being in scope —
//     scoped under itself).
//   * The selector's LEADING compound references `:scope`/`&` (e.g. `:scope .x`,
//     `& p`): MVP simplification — the `:scope`/`&` part is treated as
//     satisfied-by-scope (E62-M1 already restricts matching to scoped
//     descendants), so we strip the leading `:scope` compound + its combinator
//     and match the remaining sub-selector against `element`. A `:scope`/`&`
//     that appears anywhere else falls back to the ordinary matcher (where
//     `Scope` matches the document root).
fn scope_rule_matches(
    doc: &Document,
    element: NodeId,
    sel: &Selector,
    root: &[Selector],
) -> bool {
    // Index of the leftmost compound (selectors always start with a compound).
    let Some(SelectorPart::Compound(first)) = sel.parts.first() else {
        return matches(doc, element, sel);
    };
    if !compound_is_bare_scope(first) {
        return matches(doc, element, sel);
    }
    // The leading compound is exactly `:scope` / `&`.
    if sel.parts.len() == 1 {
        // `:scope { … }` — target the scope root itself.
        return root.iter().any(|s| matches(doc, element, s));
    }
    // `:scope <combinator> <rest>` — strip the leading `:scope` + combinator and
    // match the remainder; scope membership already pins it under the root.
    let rest = Selector {
        parts: sel.parts[2..].to_vec(),
        specificity: sel.specificity,
    };
    matches(doc, element, &rest)
}

// E62-M3: whether a compound is exactly a single `:scope` / `&` (no tag, class,
// id, attr, other pseudo, or pseudo-element).
fn compound_is_bare_scope(c: &Compound) -> bool {
    c.tag.is_none()
        && !c.universal
        && c.ids.is_empty()
        && c.classes.is_empty()
        && c.attrs.is_empty()
        && c.pseudo_element.is_none()
        && matches!(c.pseudos.as_slice(), [PseudoClass::Scope])
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::computed::Rgba;
    use starfish_css::parse_stylesheet;
    use starfish_html::parse;

    /// Tag each rule with the UNLAYERED rank (the tests don't use `@layer`).
    fn pairs(rules: &[Rule]) -> Vec<(&Rule, u32)> {
        rules.iter().map(|r| (r, crate::UNLAYERED)).collect()
    }

    /// E42-M3: an empty `@counter-style` map for `EmContext` in tests.
    fn no_counter_styles() -> &'static HashMap<String, crate::CounterStyleData> {
        use std::sync::OnceLock;
        static M: OnceLock<HashMap<String, crate::CounterStyleData>> = OnceLock::new();
        M.get_or_init(HashMap::new)
    }

    /// UA-important outranks author-important (origin_rank 3 > 2): when both an
    /// UA and an author sheet set the same property `!important`, UA wins.
    #[test]
    fn ua_important_beats_author_important() {
        let doc = parse("<p>x</p>");
        let p = doc
            .children(doc.root())
            .into_iter()
            .find(|n| doc.tag_name(*n) == Some("p"))
            .or_else(|| {
                // Walk to find the <p> regardless of html/body wrapping.
                let mut stack = doc.children(doc.root());
                while let Some(n) = stack.pop() {
                    if doc.tag_name(n) == Some("p") {
                        return Some(n);
                    }
                    stack.extend(doc.children(n));
                }
                None
            })
            .expect("<p>");

        let ua = parse_stylesheet("p { color: #ff0000 !important }");
        let author = parse_stylesheet("p { color: #0000ff !important }");
        let sheets = [
            (Origin::UserAgent, pairs(&ua.rules)),
            (Origin::Author, pairs(&author.rules)),
        ];
        let ctx = EmContext {
            parent_font_size: 16.0,
            root_font_size: 16.0,
            viewport: crate::Viewport::from_width(800.0),
            counter_styles: no_counter_styles(),
        };

        let mut style = ComputedStyle::initial();
        let mut cache = CascadeCache::new(&sheets, Vec::new());
        cascade(
            &doc,
            p,
            &sheets,
            ctx,
            &ComputedStyle::initial(),
            &mut style,
            &mut cache,
            ContainerEnv::none(),
            &[],
            &[],
        );
        assert_eq!(
            style.color,
            Rgba {
                r: 255,
                g: 0,
                b: 0,
                a: 255
            }
        );
    }

    /// A `::before` rule's declarations apply to the pseudo, NOT the element —
    /// the general cascade must skip pseudo-element selectors.
    /// E108-M3: the facts of the same rules are kept; other rules, or the
    /// rules of a sheet parsed from the same text, have their own.
    #[test]
    fn sheet_facts_are_kept_for_the_same_rules() {
        let css = "a { color: red } .b { color: blue }";
        let (one, two) = (parse_stylesheet(css), parse_stylesheet(css));
        let of = |s: &starfish_css::Stylesheet, n: usize| {
            let rules = pairs(&s.rules).into_iter().take(n).collect();
            SheetFacts::of(&[(Origin::Author, rules)], vec![s.id])
        };
        let first = of(&one, 2);
        assert!(!Rc::ptr_eq(&first, &of(&two, 2)));
        assert!(!Rc::ptr_eq(&first, &of(&one, 1)));
        assert!(Rc::ptr_eq(&first, &of(&one, 2)));
    }

    #[test]
    fn pseudo_element_rule_does_not_leak_to_element() {
        let doc = parse("<p>x</p>");
        let p = find_p(&doc);
        let author =
            parse_stylesheet("p { color: #000000 } p::before { color: #ff0000; content: \"y\" }");
        let sheets = [(Origin::Author, pairs(&author.rules))];
        let ctx = EmContext {
            parent_font_size: 16.0,
            root_font_size: 16.0,
            viewport: crate::Viewport::from_width(800.0),
            counter_styles: no_counter_styles(),
        };
        let mut style = ComputedStyle::initial();
        let mut cache = CascadeCache::new(&sheets, Vec::new());
        cascade(
            &doc,
            p,
            &sheets,
            ctx,
            &ComputedStyle::initial(),
            &mut style,
            &mut cache,
            ContainerEnv::none(),
            &[],
            &[],
        );
        // The element keeps black; the red is the pseudo's, not the element's.
        assert_eq!(
            style.color,
            Rgba {
                r: 0,
                g: 0,
                b: 0,
                a: 255
            }
        );
    }

    fn find_p(doc: &Document) -> NodeId {
        let mut stack = doc.children(doc.root());
        while let Some(n) = stack.pop() {
            if doc.tag_name(n) == Some("p") {
                return n;
            }
            stack.extend(doc.children(n));
        }
        panic!("<p>");
    }

    /// Inline `style=""` declarations beat an author selector rule.
    #[test]
    fn inline_style_beats_author() {
        let doc = parse("<p style='color:#00ff00'>x</p>");
        let p = find_p(&doc);
        let author = parse_stylesheet("p { color: #ff0000 }");
        let sheets = [(Origin::Author, pairs(&author.rules))];
        let ctx = EmContext {
            parent_font_size: 16.0,
            root_font_size: 16.0,
            viewport: crate::Viewport::from_width(800.0),
            counter_styles: no_counter_styles(),
        };
        let mut style = ComputedStyle::initial();
        let mut cache = CascadeCache::new(&sheets, Vec::new());
        cascade(
            &doc,
            p,
            &sheets,
            ctx,
            &ComputedStyle::initial(),
            &mut style,
            &mut cache,
            ContainerEnv::none(),
            &[],
            &[],
        );
        assert_eq!(
            style.color,
            Rgba {
                r: 0,
                g: 255,
                b: 0,
                a: 255
            }
        );
    }

    /// An author `!important` still beats a normal inline declaration.
    #[test]
    fn author_important_beats_inline_normal() {
        let doc = parse("<p style='color:#00ff00'>x</p>");
        let p = find_p(&doc);
        let author = parse_stylesheet("p { color: #ff0000 !important }");
        let sheets = [(Origin::Author, pairs(&author.rules))];
        let ctx = EmContext {
            parent_font_size: 16.0,
            root_font_size: 16.0,
            viewport: crate::Viewport::from_width(800.0),
            counter_styles: no_counter_styles(),
        };
        let mut style = ComputedStyle::initial();
        let mut cache = CascadeCache::new(&sheets, Vec::new());
        cascade(
            &doc,
            p,
            &sheets,
            ctx,
            &ComputedStyle::initial(),
            &mut style,
            &mut cache,
            ContainerEnv::none(),
            &[],
            &[],
        );
        assert_eq!(
            style.color,
            Rgba {
                r: 255,
                g: 0,
                b: 0,
                a: 255
            }
        );
    }

    /// E39-M3: two inputs differing only in `required` (hence `:invalid`) must
    /// NOT alias in the CascadeCache — `input:invalid` colors only the empty
    /// required one, not the optional one.
    #[test]
    fn validity_pseudo_does_not_alias_in_cache() {
        let doc = parse("<input id='req' required><input id='opt'>");
        let find = |id: &str| {
            let mut stack = doc.children(doc.root());
            while let Some(n) = stack.pop() {
                if doc.get_attribute(n, "id") == Some(id) {
                    return n;
                }
                stack.extend(doc.children(n));
            }
            panic!("#{id}");
        };
        let author = parse_stylesheet("input:invalid { color: #ff0000 }");
        let sheets = [(Origin::Author, pairs(&author.rules))];
        let ctx = EmContext {
            parent_font_size: 16.0,
            root_font_size: 16.0,
            viewport: crate::Viewport::from_width(800.0),
            counter_styles: no_counter_styles(),
        };
        let mut cache = CascadeCache::new(&sheets, Vec::new());
        let run = |el, cache: &mut CascadeCache| {
            let mut style = ComputedStyle::initial();
            cascade(
                &doc,
                el,
                &sheets,
                ctx,
                &ComputedStyle::initial(),
                &mut style,
                cache,
                ContainerEnv::none(),
                &[],
                &[],
            );
            style.color
        };
        let red = Rgba {
            r: 255,
            g: 0,
            b: 0,
            a: 255,
        };
        // The required-empty input is :invalid → red.
        assert_eq!(run(find("req"), &mut cache), red);
        // The optional input is :valid; despite identical other features it must
        // not pick up the cached red from `req`.
        assert_ne!(run(find("opt"), &mut cache), red);
    }
}

#[cfg(test)]
mod e93_tests {
    /// E93-M3: a `::before`/`::after` rule without `content` makes no box; the
    /// side that also matches a `content` rule still gets one.
    #[test]
    fn pseudo_without_content_makes_no_box() {
        let doc = starfish_html::parse("<p>x</p><p class=c>y</p>");
        let sheet = starfish_css::parse_stylesheet(
            "p::before, p::after { color: red } .c::after { content: 'z' }",
        );
        let tree = crate::style_tree(&doc, &[sheet]);
        assert!(tree.before.is_empty());
        let after: Vec<&str> = tree.after.values().map(|e| e.1.as_str()).collect();
        assert_eq!(after, ["z"]);
    }
}
