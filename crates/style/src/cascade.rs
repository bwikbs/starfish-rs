//! The cascade (§4): collect matching declarations, order by precedence, apply.

use std::collections::HashMap;

use crate::custom::{Reading, Stage};
use std::rc::Rc;

use starfish_css::{
    Component, Compound, Declaration, PseudoClass, PseudoElement, Rule,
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
    /// E205-M1: how near the root of its `@scope` is ([`crate::matching::in_scope`]).
    near: u32,
    /// The `source_order` of the first one of its rule.
    rule: usize,
    source_order: usize,
    declaration: &'a Declaration,
    /// E136-M2: the tree the rule is in, from the outermost one, the
    /// element's own (0), inwards.
    context: i32,
}

/// E136-M2: a rule in a shadow tree that matches an element outside it, by
/// `:host` or `::slotted()`.
pub(crate) struct ForeignRule<'a> {
    pub(crate) rule: &'a Rule,
    layer: u32,
    specificity: Specificity,
    near: u32,
    context: i32,
    /// E229-M1: where it is in the sheets of its tree.
    at: (u32, u32),
}

/// E136-M2: the rules of the shadow trees `scoped` that match `node`, or its
/// pseudo-element `pe`, from outside: those of the tree it is slotted into, of
/// the one that slot is slotted into, ..., and of its own shadow tree. E229-M1: and those
/// with `::part()` of its own tree and of the ones that is in.
pub(crate) fn foreign_rules<'a>(
    doc: &Document,
    node: NodeId,
    pe: Option<&PseudoElement>,
    scoped: &'a crate::scoped::Scoped<'a>,
    around: Option<crate::container::Around>,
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
        let seen_from = slot.map_or(Some(sr), |_| None);
        let at = slot.unwrap_or(node);
        let author = sheets.iter().filter(|(origin, _)| *origin == Origin::Author);
        for (at_rule, &(rule, layer)) in (0..).zip(author.flat_map(|(_, rules)| rules)) {
            let of = |s: &Selector| Some((s.specificity, crate::matching::in_scope(doc, at, seen_from, rule, || hit(&s))?));
            let best = rule.selectors.iter().filter_map(of).max();
            if let Some((specificity, near)) = best.filter(|_| holds(rule, around)) {
                out.push(ForeignRule { rule, layer, specificity, near, context, at: (0, at_rule) });
            }
        }
    }
    part_rules(doc, node, pe, scoped, around, &mut out);
    out
}

fn part_rules<'a>(
    doc: &Document,
    node: NodeId,
    pe: Option<&PseudoElement>,
    scoped: &crate::scoped::Scoped<'a>,
    around: Option<crate::container::Around>,
    out: &mut Vec<ForeignRule<'a>>,
) {
    let Some(part) = doc.get_attribute(node, "part") else { return };
    let Some(mut tree) = doc.enclosing_shadow_root(node) else { return };
    let mut names: Vec<&str> = part.split_ascii_whitespace().collect();
    let first = out.len();
    for context in (i32::MIN..=0).rev() {
        let (Some(host), false) = (doc.parent(tree), names.is_empty()) else { break };
        let outer = doc.enclosing_shadow_root(host);
        // `:host::part()` in the tree, then what is around the host.
        for (rules, seen, context) in [(scoped.parts(Some(tree)), Some(tree), context), (scoped.parts(outer), None, context - 1)] {
            let hit = |sel: &Selector| match sel.pseudo_element() {
                Some(PseudoElement::Part(of, rest)) => {
                    rest.pseudo_element.as_ref() == pe
                        && of.iter().all(|n| names.contains(&&**n))
                        && crate::matching::compound_matches(doc, node, rest, None)
                        && match seen {
                            Some(sr) => host_matches(doc, sr, sel, None) == Some(true),
                            None => matches(doc, host, sel),
                        }
                }
                _ => false,
            };
            for &(rule, layer, at) in rules {
                let of = |s: &Selector| Some((s.specificity, crate::matching::in_scope(doc, host, seen, rule, || hit(s))?));
                let best = rule.selectors.iter().filter_map(of).max();
                if let Some((specificity, near)) = best.filter(|_| holds(rule, around)) {
                    out.push(ForeignRule { rule, layer, specificity, near, context, at });
                }
            }
        }
        let Some(outer) = outer else { break };
        // `exportparts="inner, inner: outer"`
        let list = doc.get_attribute(host, "exportparts").unwrap_or_default().split(',');
        let pairs = list.filter_map(|p| {
            let (from, to) = p.split_once(':').unwrap_or((p, p));
            let (from, to) = (from.trim_ascii(), to.trim_ascii());
            (names.contains(&from) && !to.is_empty() && !to.contains([':', ' '])).then_some(to)
        });
        names = pairs.collect();
        tree = outer;
    }
    out[first..].sort_by_key(|f| (-f.context, f.at));
}

/// E229-M1: `own`, and the rules with `:host::part()` of the same tree where they are among them.
fn with_parts<'r>(own: &'r [RuleMatch], foreign: &[ForeignRule]) -> std::borrow::Cow<'r, [RuleMatch]> {
    let mut parts = foreign.iter().filter(|f| f.context == 0).map(|f| (f.at.0, f.at.1, f.specificity, f.near)).peekable();
    if parts.peek().is_none() {
        return own.into();
    }
    let mut all: Vec<RuleMatch> = own.iter().copied().chain(parts).collect();
    all.sort_by_key(|m| (m.0, m.1));
    all.into()
}

/// Whether the `@container` queries `rule` is in hold.
fn holds(rule: &Rule, around: Option<crate::container::Around>) -> bool {
    rule.queries.is_none() || around.is_some_and(|a| a.applies(rule))
}

/// Those of `matched` that hold.
fn holding(
    matched: Rc<Vec<RuleMatch>>,
    sheets: &[(Origin, Vec<(&Rule, u32)>)],
    around: Option<crate::container::Around>,
) -> Rc<Vec<RuleMatch>> {
    let rule = |m: &RuleMatch| sheets[m.0 as usize].1[m.1 as usize].0;
    match matched.iter().all(|m| rule(m).queries.is_none()) {
        true => matched,
        false => Rc::new(matched.iter().filter(|m| holds(rule(m), around)).copied().collect()),
    }
}

fn push_foreign<'a>(
    foreign: &[ForeignRule<'a>],
    matched: &mut Vec<MatchedDecl<'a>>,
    source_order: &mut usize,
) {
    for f in foreign.iter().filter(|f| f.context != 0) {
        let rule = *source_order;
        for declaration in &f.rule.declarations {
            matched.push(MatchedDecl {
                origin: Origin::Author,
                inline: false,
                layer: f.layer,
                specificity: f.specificity,
                near: f.near,
                rule,
                source_order: *source_order,
                declaration,
                context: f.context,
            });
            *source_order += 1;
        }
    }
}

/// The shadow tree the declaration at `context` (`MatchedDecl::context`) of `element` is in;
/// `None`: the document.
pub(crate) fn tree_of(doc: &Document, element: NodeId, context: i32) -> Option<NodeId> {
    let Ok(inwards) = usize::try_from(context) else {
        // E229-M1: by `::part()`.
        let outer = std::iter::successors(doc.enclosing_shadow_root(element), |&sr| doc.enclosing_shadow_root(sr));
        return outer.skip(1).nth(context.unsigned_abs() as usize - 1);
    };
    let slots: Vec<_> = std::iter::successors(doc.assigned_slot(element), |&s| doc.assigned_slot(s)).collect();
    match inwards.checked_sub(1) {
        None => doc.enclosing_shadow_root(element),
        Some(i) if i < slots.len() => doc.enclosing_shadow_root(slots[i]),
        Some(i) if i == slots.len() => doc.shadow_root(element),
        Some(_) => None,
    }
}

/// E229-M3: the names of animations in the declaration of `name` just applied are of its tree.
fn names_of_tree(style: &mut ComputedStyle, name: &str, context: i32, doc: &Document, element: NodeId) {
    if matches!(name, "animation" | "animation-name") && !style.animation.is_empty() && doc.has_shadow_trees() {
        let tree = tree_of(doc, element, context);
        style.animation.iter_mut().for_each(|a| a.tree = tree);
    }
}

/// The cascade's sort key (CSS Cascade 5 §6.1). E136-M2: with the context:
/// among normal declarations the outer tree wins, among important the inner.
fn cascade_key(m: &MatchedDecl) -> (u8, i32, bool, u32, Specificity, u32, usize) {
    let important = m.declaration.important;
    (
        origin_rank(m.origin, important),
        if important { m.context } else { -m.context },
        m.inline,
        layer_key(m),
        m.specificity,
        m.near,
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
        | PseudoClass::HasSlotted // E229-M2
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
        | PseudoClass::HostContext(_)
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
            if rule.scope.is_some() {
                return false;
            }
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
    rules: Rc<Vec<RuleMatch>>,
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

/// E218-M4: `ctx` with the `line-height` that wins, for `lh` in what is set before that.
// shortcut: one a `revert` or an `attr()` gives is not seen there; upgrade when a page has both.
fn with_line<'a>(
    style: &mut ComputedStyle,
    matched: &[MatchedDecl],
    mut ctx: EmContext<'a>,
    custom: &crate::custom::Values,
    parent: &ComputedStyle,
) -> EmContext<'a> {
    let last = matched.iter().rfind(|m| matches!(m.declaration.name.as_str(), "line-height" | "font"));
    if let Some(m) = last {
        let was = style.line_height; // (The first pass has set that of a `font`.)
        if m.declaration.name == "line-height" {
            apply_cascaded(style, m.declaration, ctx, custom, parent, &mut [false; 4]);
        }
        ctx.viewport.line = Some(std::mem::replace(&mut style.line_height, was));
    }
    ctx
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
    if crate::properties::negative_line(decl) {
        return;
    }
    // E218-M4: `lh` in what makes the height of a line is the parent's.
    let mut ctx = ctx;
    if crate::properties::lines(&decl.name) && decl.value.components.iter().any(|c| crate::properties::in_font_units(c) || matches!(c, starfish_css::Component::Function { .. })) {
        ctx.viewport.font.lh = crate::line_px(parent, parent.line_height);
    }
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
        let mut owned;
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
                medium_borders(&mut owned);
                &owned
            }
            _ => {
                owned = parent.inherit_from();
                medium_borders(&mut owned);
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
                // E209-M6: `currentcolor` is inherited as that (CSS Color 4 §4.4).
                border_color_set[i] = kw == "inherit" && !parent.border_current[i];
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

/// E227-M4: `decl`, of a `@position-try`, on top of a finished style.
// shortcut: `inherit` and `revert` are `unset`, and `revert-layer` leaves what is there; ask
// the parent when a page has one.
pub(crate) fn apply_over(style: &mut ComputedStyle, decl: &Declaration, ctx: EmContext<'_>) {
    if matches!(&decl.value.components[..], [Component::Keyword(k)] if k.eq_ignore_ascii_case("revert-layer")) {
        return;
    }
    let custom = style.custom_props.clone();
    apply_cascaded(style, decl, ctx, &custom, &ComputedStyle::initial(), &mut [false; 4]);
}

/// E108-M7: whole pixels, at least one (CSS Values 4 §6.2, "snap as a border width").
pub(crate) fn line_width(px: f32) -> f32 {
    if px > 0.0 { px.floor().max(1.0) } else { px }
}

/// E211-M2: `text-align: match-parent` is the side of the parent.
fn match_parent(style: &mut ComputedStyle, parent: &ComputedStyle, root: bool) {
    use crate::{Direction::Rtl, TextAlign};
    if style.text_align == TextAlign::MatchParent {
        style.text_align = match (parent.text_align, parent.direction) {
            _ if root => TextAlign::Start,
            (TextAlign::Start, Rtl) | (TextAlign::End, crate::Direction::Ltr) => TextAlign::Right,
            (TextAlign::Start | TextAlign::End, _) => TextAlign::Left,
            (other, _) => other,
        };
    }
}

/// E209-M6: the initial width of a border; `finish_borders` takes it away again where there
/// is no style.
fn medium_borders(style: &mut ComputedStyle) {
    (0..4).for_each(|i| *border_width_mut(style, i) = 3.0);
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
    if style.box_orient_vertical && style.line_clamp.how != crate::clamp::Continue::Normal {
        use crate::Display::{FlowRoot, InlineBlock};
        style.display = if inline { InlineBlock } else { FlowRoot };
    } else if style.box_orient_vertical {
        style.flex_direction = crate::FlexDirection::Column;
    }
}

/// E208-M2: an inline box whose lines go another way than those it is on is a block with
/// its own (CSS Writing Modes 4 §3.2).
fn finish_writing_mode(style: &mut ComputedStyle, parent: &ComputedStyle) {
    if style.display == crate::Display::Inline && style.writing_mode != parent.writing_mode {
        style.display = crate::Display::InlineBlock;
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
            crate::BgImage::CrossFade(parts) => parts.iter_mut().for_each(|(i, _)| name(i, of)),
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
    around: Option<crate::container::Around>,
    foreign: &[ForeignRule],
) {
    let per_rule = holding(match_rules(doc, element, sheets, cache), sheets, around);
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
        foreign,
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
    around: Option<crate::container::Around>,
    foreign: &[ForeignRule],
) -> Rc<ComputedStyle> {
    #[cfg(test)]
    CASCADE_CALLS.set(CASCADE_CALLS.get() + 1);
    let per_rule = holding(match_rules(doc, element, sheets, cache), sheets, around);
    let hint = crate::hints::hint_css(doc, element);
    let plain = hint.is_none()
        && doc
            .get_attribute(element, "style")
            .is_none_or(|s| s.trim().is_empty())
        && foreign.is_empty()
        && !cache.animated.contains_key(&element);
    let key = plain.then(|| ShareKey {
        parent: Rc::as_ptr(parent) as usize,
        rules: per_rule.clone(),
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
        foreign,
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
        // E213-M5: it is a block for what its text is decorated with, too (CSS Display §2.7).
        if !matches!(style.position, crate::Position::Absolute | crate::Position::Fixed) {
            style.display = match style.display {
                Display::InlineBlock => Display::Block,
                Display::InlineFlex => Display::Flex,
                Display::InlineGrid => Display::Grid,
                Display::InlineTable => Display::Table,
                // E217-M1
                _ if style.ruby == Some(crate::RubyPart::Ruby) => Display::Block,
                d => d,
            };
        }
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
    foreign: &[ForeignRule],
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
        let from = source_order;
        for decl in &rule.declarations {
            matched.push(MatchedDecl {
                origin: Origin::Author,
                inline: false,
                layer: 0,
                specificity: Specificity { a: 0, b: 0, c: 0 },
                near: 0,
                rule: from,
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
    for &(si, ri, spec, near) in with_parts(per_rule, foreign).iter() {
        let (origin, rules) = &sheets[si as usize];
        let (rule, rank) = &rules[ri as usize];
        let from = source_order;
        for decl in &rule.declarations {
            matched.push(MatchedDecl {
                origin: *origin,
                inline: false,
                layer: *rank,
                specificity: spec,
                near,
                rule: from,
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
            let from = source_order;
            for decl in &rule.declarations {
                matched.push(MatchedDecl {
                    origin: Origin::Author,
                    inline: true,
                    layer: crate::UNLAYERED,
                    specificity: Specificity { a: 0, b: 0, c: 0 },
                    near: 0,
                    rule: from,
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
            near: 0,
            rule: source_order,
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
    let mut waiting = None; // E228-M3
    let mut before = Before::new(&matched, |d| d.name.starts_with("--"));
    for m in matched
        .iter()
        .filter(|m| m.declaration.name.starts_with("--"))
    {
        let map = custom_map.get_or_insert_with(|| (*style.custom_props).clone());
        before.keep(m, || map.clone());
        match before.at(m, None) {
            Some(was) => match was.get(&m.declaration.name) {
                Some(v) => map.set(&m.declaration.name, v),
                None => map.reset(&m.declaration.name),
            },
            None => set_custom(map, m.declaration, parent),
        }
        before.keep_fallback(m, |was| was.get(&m.declaration.name).cloned());
    }
    if let Some(map) = custom_map {
        let names = matched.iter().map(|m| m.declaration.name.as_str());
        let names = names.filter(|n| n.starts_with("--"));
        let from = style.custom_props.clone();
        let raw = names.clone().any(|n| map.typed(n)).then(|| map.clone());
        let reading = Reading { stage: Stage::First, style, ctx, root: doc.parent(element) == Some(doc.root()), font: &[] };
        let (props, later) = map.declared(&from, names, &before.fallbacks, reading);
        style.custom_props = props;
        waiting = raw.map(|raw| (raw, from, std::mem::take(&mut before.fallbacks), later, style.dark));
    }
    let mut custom = style.custom_props.clone();

    // E149-M5: the initial `color` is CanvasText, which the scheme of the root decides.
    let of_scheme;
    let mut parent = parent;
    apply_scheme(style, &matched, ctx, &custom, parent);
    if style.dark && doc.parent(element) == Some(doc.root()) {
        of_scheme = ComputedStyle { color: canvas_text(true), ..parent.clone() };
        style.color = of_scheme.color;
        parent = &of_scheme;
    }

    // Pass 1: apply font-size first so `em` on other lengths resolves against
    // this element's own computed font-size (§5.3). `--*` are excluded (already
    // handled in pass 0). A `font` shorthand (E85-M2) sets the size too, so it
    // is applied here in cascade order with the `font-size` declarations; pass 2
    // applies it again in its place for the other longhands, keeping this size.
    let mut border_color_set = [false; 4];
    medium_borders(style);
    let mut before = Before::new(&matched, |d| !d.name.starts_with("--"));
    for m in matched.iter().filter(|m| goes_first(m.declaration) || m.declaration.name == "all") {
        if matches!(m.declaration.name.as_str(), "font-size" | "font") {
            style.font_size_absolute = parent.font_size_absolute;
        }
        before.keep(m, || (style.clone(), border_color_set));
        if before.revert(style, m, &custom, &mut border_color_set) || m.declaration.name == "all" {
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
        crate::anchor::from_tree(style, &m.declaration.name, m.context, doc, element);
        names_of_tree(style, &m.declaration.name, m.context, doc, element);
    }
    monospace_size(style, parent);
    let mut of_line = custom.clone();
    // (A system colour depends on the scheme, which may be set by now.)
    if let Some((raw, from, back, ..)) = waiting.filter(|w| w.3 || w.4 != style.dark) {
        let names = matched.iter().map(|m| m.declaration.name.as_str()).filter(|n| n.starts_with("--"));
        let sizes = matched.iter().filter(|m| crate::properties::lines(&m.declaration.name));
        let sizes: Vec<_> = sizes.map(|m| (m.declaration.name == "line-height", &m.declaration.value.components[..])).collect();
        let root = doc.parent(element) == Some(doc.root());
        let reading = Reading { stage: Stage::Line, style, ctx, root, font: &sizes };
        of_line = raw.clone().declared(&from, names.clone(), &back, reading).0;
        let ctx = with_line(style, &matched, ctx, &of_line, parent);
        let reading = Reading { stage: Stage::All, style, ctx, root, font: &sizes };
        custom = raw.declared(&from, names, &back, reading).0;
        style.custom_props = custom.clone();
    }
    let ctx = with_line(style, &matched, ctx, &of_line, parent);
    before.again();
    // E215-M8: `currentcolor` is the colour that wins, also in a rule before that one.
    // shortcut: not where there is an `all`, which sets the colour again; have the first pass
    // apply it when a page has both.
    let all = matched.iter().any(|m| m.declaration.name == "all");
    for m in matched
        .iter()
        .filter(|m| !matches!(m.declaration.name.as_str(), "font-size" | "color-scheme"))
        .filter(|m| all || m.declaration.name != "color")
        .filter(|m| !m.declaration.name.starts_with("--"))
    {
        let custom = if crate::properties::lines(&m.declaration.name) { &of_line } else { &custom };
        before.keep(m, || (style.clone(), border_color_set));
        if before.revert(style, m, custom, &mut border_color_set) {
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
            custom,
            parent,
            &mut border_color_set,
        );
        crate::anchor::from_tree(style, &decl.name, m.context, doc, element);
        names_of_tree(style, &decl.name, m.context, doc, element);
        if decl.name == "font" {
            let own = std::mem::replace(&mut style.font_size, font_size.0);
            style.font_size_absolute = font_size.1;
            if own != font_size.0 {
                crate::properties::font_line_height(style, &decl.value.components, ctx);
            }
        }
    }

    crate::anchor::settle(style, ctx); // E227-M2
    let wins = |m: &&MatchedDecl| m.declaration.important || matches!(m.origin, Origin::Animation | Origin::Transition);
    matched.iter().filter(wins).for_each(|m| crate::anchor::hold(style, &m.declaration.name));
    finish_borders(style, border_color_set);
    finish_webkit_box(style);
    finish_writing_mode(style, parent);
    match_parent(style, parent, doc.parent(element) == Some(doc.root()));
    // E217-M1: what is out of flow, or the root, is a block; and no part of a ruby.
    let out = style.float != crate::Float::None || matches!(style.position, crate::Position::Absolute | crate::Position::Fixed);
    if style.ruby.is_some() && (out || doc.parent(element) == Some(doc.root())) {
        style.display = crate::Display::Block;
        style.ruby = style.ruby.filter(|&r| r == crate::RubyPart::Ruby);
    }
    style.overflow = style.overflow.computed();
    // E142-M1: containment has no effect on the parts of a ruby (CSS Contain 2 §3).
    // shortcut: `getComputedStyle` has none there either; upgrade when a page asks for it.
    if style.ruby.is_some_and(|r| r != crate::RubyPart::Ruby) {
        (style.contain_size, style.contain_inline_size) = (false, false);
        // E217-M1: nor have transforms.
        style.transform.clear();
        (style.contain_layout, style.contain_paint, style.contain_style) = (false, false, false);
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
    // E216-M1: `auto` is what it is at first, too.
    let marks = |m: &MatchedDecl| matches!(&*m.declaration.name, "text-emphasis" | "text-emphasis-style");
    let auto = style.kept("text-emphasis-position").is_none_or(|v| v == "auto");
    let emphasis = emphasis.map_or(auto && matched.iter().any(marks), |m| keyword(m.declaration, "auto"));
    if emphasis {
        style.text_emphasis_over = !is(&["zh"]);
        style.text_emphasis_right = true;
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

/// E205-M4: what a declaration whose whole value is `word` goes back to: what was before
/// its origin (0), its layer (1) or its rule (2).
pub(crate) fn goes_back(word: &str) -> Option<usize> {
    ["revert", "revert-layer", "revert-rule"].iter().position(|w| word.eq_ignore_ascii_case(w))
}

fn is_revert(decl: &Declaration) -> bool {
    matches!(decl.value.components.as_slice(), [Component::Keyword(w)] if goes_back(w).is_some())
}

/// E205-M4: what the declarations so far made (`T`) where the origin, the layer and the rule
/// of the one that is next began (CSS Cascade 5 §7.3): applied in the order of the cascade,
/// that is all a `revert`, `revert-layer` or `revert-rule` goes back to.
// shortcut: a `revert-rule !important` also goes back to what its rule says without; leave
// that out when a page has both.
struct Before<T> {
    /// Which of the three a declaration asks for.
    asked: [bool; 3],
    kept: [(Option<Part>, Option<T>); 3],
    /// What was where each layer began: an `!important` one goes back to before the ones of
    /// its layer that are not.
    layers: Vec<(Part, T)>,
    /// For the custom properties that may be a `var()` with one of the three words.
    fallbacks: crate::custom::Fallbacks,
}

/// What is the same for all the declarations of an origin, a layer or a rule.
type Part = (u8, i32, bool, u32, usize);

impl<T: Clone> Before<T> {
    fn new(matched: &[MatchedDecl], of: impl Fn(&Declaration) -> bool) -> Self {
        let mut asked = [false; 3];
        for m in matched.iter().filter(|m| of(m.declaration)) {
            match m.declaration.value.components.as_slice() {
                [Component::Keyword(w)] => goes_back(w).into_iter().for_each(|i| asked[i] = true),
                // (What a `var()` falls back to.)
                comps if crate::properties::has_var(comps) && m.declaration.value.raw.contains("revert") => asked = [true; 3],
                _ => {}
            }
        }
        Before { asked, kept: [const { (None, None) }; 3], layers: Vec::new(), fallbacks: Default::default() }
    }

    fn any(&self) -> bool {
        self.asked.contains(&true)
    }

    fn parts(m: &MatchedDecl) -> [Part; 3] {
        let (rank, context, inline, layer, ..) = cascade_key(m);
        [(rank.min(1), 0, false, 0, 0), (rank, context, inline, layer, 0), (rank, context, inline, layer, m.rule + 1)]
    }

    /// `m` is next, and `now` is what there is.
    fn keep(&mut self, m: &MatchedDecl, now: impl Fn() -> T) {
        if !self.any() {
            return;
        }
        for (i, part) in Self::parts(m).into_iter().enumerate() {
            if self.asked[i] && self.kept[i].0 != Some(part) {
                let now = now();
                if i == 1 {
                    self.layers.push((part, now.clone()));
                }
                self.kept[i] = (Some(part), Some(now));
            }
        }
    }

    /// What each of the words is for the custom property `m` sets.
    fn keep_fallback(&mut self, m: &MatchedDecl, value: impl Fn(&T) -> Option<Rc<[Component]>>) {
        if self.asked == [true; 3] {
            let was = std::array::from_fn(|i| self.kept[i].1.as_ref().and_then(&value));
            self.fallbacks.insert(m.declaration.name.clone(), was);
        }
    }

    /// From the first one again.
    fn again(&mut self) {
        self.kept = [const { (None, None) }; 3];
        self.layers.clear();
    }

    /// What `m` goes back to, if it does.
    fn at(&self, m: &MatchedDecl, custom: Option<&crate::custom::Values>) -> Option<&T> {
        let i = self.which(m, custom)?;
        // (What is before a `style` attribute is so for its important ones, too.)
        if i == 1 && m.declaration.important && !m.inline {
            let rank = origin_rank(m.origin, false);
            let own = (rank, -m.context, m.inline, m.layer, 0);
            return self.layers.iter().find(|l| l.0 >= own).map(|l| &l.1);
        }
        self.kept[i].1.as_ref()
    }

    fn which(&self, m: &MatchedDecl, custom: Option<&crate::custom::Values>) -> Option<usize> {
        if !self.any() || m.origin == Origin::UserAgent {
            return None;
        }
        let word = |comps: &[Component]| match comps {
            [Component::Keyword(w)] => goes_back(w),
            _ => None,
        };
        let comps = &m.declaration.value.components;
        let given = || crate::properties::substitute_vars(comps, custom?, &mut Vec::new());
        word(comps).or_else(|| crate::properties::has_var(comps).then(given)?.and_then(|c| word(&c)))
    }
}

impl Before<(ComputedStyle, [bool; 4])> {
    /// Whether `m` goes back to something, which `style` has for its property then.
    fn revert(&self, style: &mut ComputedStyle, m: &MatchedDecl, custom: &crate::custom::Values, set: &mut [bool; 4]) -> bool {
        let Some((was, was_set)) = self.at(m, Some(custom)) else { return false };
        let name = m.declaration.name.as_str();
        let sides = crate::properties::border_sides(style, name).map(|s| s.0);
        let takes = style.takes_parent || was.takes_parent; // E164-M1
        let copied = copy_property(style, was, name);
        style.takes_parent = takes;
        if !copied {
            return false;
        }
        let sides = if name == "all" { vec![0, 1, 2, 3] } else { sides.unwrap_or_default() };
        for i in sides {
            set[i] = was_set[i];
        }
        true
    }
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
    around: Option<crate::container::Around>, // E204-M4
    counters: &mut crate::counters::CounterState,
    foreign: &[ForeignRule], // E136-M2
    // E53-M3: boxed return so the large `(ComputedStyle, String)` result lives on
    // the heap, not in the recursive caller's (`style_node`) stack frame.
) -> Option<Box<(ComputedStyle, String)>> {
    let mut matched: Vec<MatchedDecl> = Vec::new();
    let mut source_order = 0usize;

    // E91-M4: candidate rules from the index, in (sheet, rule) order.
    let found = holding(Rc::new(index.matches(doc, element, sheets, Some(&side), anc)), sheets, around);
    for &(si, ri, spec, near) in with_parts(&found, foreign).iter() {
        let (origin, rules) = &sheets[si as usize];
        let (rule, rank) = &rules[ri as usize];
        let from = source_order;
        for decl in &rule.declarations {
            matched.push(MatchedDecl {
                origin: *origin,
                inline: false,
                layer: *rank,
                specificity: spec,
                near,
                rule: from,
                source_order,
                declaration: decl,
                context: 0,
            });
            source_order += 1;
        }
    }
    push_foreign(foreign, &mut matched, &mut source_order);
    if matches!(side, PseudoElement::Selection | PseudoElement::Highlight(_)) {
        matched.retain(|m| crate::highlight::applies(&m.declaration.name)); // E222-M2
    }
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
    // E222-M2: a highlight from all that `with_highlights` gives.
    let mut style = match side {
        PseudoElement::Selection | PseudoElement::Highlight(_) => element_style.clone(),
        _ => element_style.inherit_from(),
    };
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
    let mut waiting = None; // E228-M3
    let mut before = Before::new(&matched, |d| d.name.starts_with("--"));
    for m in matched
        .iter()
        .filter(|m| m.declaration.name.starts_with("--"))
    {
        let map = custom_map.get_or_insert_with(|| (*style.custom_props).clone());
        before.keep(m, || map.clone());
        match before.at(m, None) {
            Some(was) => match was.get(&m.declaration.name) {
                Some(v) => map.set(&m.declaration.name, v),
                None => map.reset(&m.declaration.name),
            },
            None => set_custom(map, m.declaration, element_style),
        }
        before.keep_fallback(m, |was| was.get(&m.declaration.name).cloned());
    }
    if let Some(map) = custom_map {
        let names = matched.iter().map(|m| m.declaration.name.as_str());
        let names = names.filter(|n| n.starts_with("--"));
        let from = style.custom_props.clone();
        let raw = names.clone().any(|n| map.typed(n)).then(|| map.clone());
        let reading = Reading { stage: Stage::First, style: &style, ctx: pctx, root: false, font: &[] };
        let (props, later) = map.declared(&from, names, &before.fallbacks, reading);
        style.custom_props = props;
        waiting = raw.map(|raw| (raw, from, std::mem::take(&mut before.fallbacks), later, style.dark));
    }
    let mut custom = style.custom_props.clone();

    apply_scheme(&mut style, &matched, pctx, &custom, element_style); // E149-M5

    // font-size first (so `em` resolves), then the rest; `content` resolved from
    // the winning (last) `content` declaration.
    let mut content = Content::Normal;
    let mut content_decl = None;
    let mut border_color_set = [false; 4];
    medium_borders(&mut style);
    let mut before = Before::new(&matched, |d| !d.name.starts_with("--"));
    for m in matched.iter().filter(|m| goes_first(m.declaration) || m.declaration.name == "all") {
        if matches!(m.declaration.name.as_str(), "font-size" | "font") {
            style.font_size_absolute = element_style.font_size_absolute;
        }
        before.keep(m, || (style.clone(), border_color_set));
        if before.revert(&mut style, m, &custom, &mut border_color_set) || m.declaration.name == "all" {
            continue;
        }
        apply_cascaded(
            &mut style,
            m.declaration,
            pctx,
            &custom,
            element_style,
            &mut border_color_set,
        );
        crate::anchor::from_tree(&mut style, &m.declaration.name, m.context, doc, element);
        names_of_tree(&mut style, &m.declaration.name, m.context, doc, element);
    }
    monospace_size(&mut style, element_style);
    let mut of_line = custom.clone();
    // (A system colour depends on the scheme, which may be set by now.)
    if let Some((raw, from, back, ..)) = waiting.filter(|w| w.3 || w.4 != style.dark) {
        let names = matched.iter().map(|m| m.declaration.name.as_str()).filter(|n| n.starts_with("--"));
        let sizes = matched.iter().filter(|m| crate::properties::lines(&m.declaration.name));
        let sizes: Vec<_> = sizes.map(|m| (m.declaration.name == "line-height", &m.declaration.value.components[..])).collect();
        let root = false;
        let reading = Reading { stage: Stage::Line, style: &style, ctx: pctx, root, font: &sizes };
        of_line = raw.clone().declared(&from, names.clone(), &back, reading).0;
        let ctx = with_line(&mut style, &matched, pctx, &of_line, element_style);
        let reading = Reading { stage: Stage::All, style: &style, ctx, root, font: &sizes };
        custom = raw.declared(&from, names, &back, reading).0;
        style.custom_props = custom.clone();
    }
    let pctx = with_line(&mut style, &matched, pctx, &of_line, element_style);
    before.again();
    let all = matched.iter().any(|m| m.declaration.name == "all");
    for m in matched
        .iter()
        .filter(|m| !matches!(m.declaration.name.as_str(), "font-size" | "color-scheme"))
        .filter(|m| all || m.declaration.name != "color")
        .filter(|m| !m.declaration.name.starts_with("--"))
    {
        let custom = if crate::properties::lines(&m.declaration.name) { &of_line } else { &custom };
        before.keep(m, || (style.clone(), border_color_set));
        // shortcut: not `content`, which is no part of the style here; keep it when a page
        // reverts one.
        if m.declaration.name != "content" && before.revert(&mut style, m, custom, &mut border_color_set) {
            continue;
        }
        if m.declaration.name == "content" {
            // E127-M3: its `var()`s substituted; one that does not resolve
            // makes it `normal`.
            let decl = crate::properties::substitute_var_decl(m.declaration, custom);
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
                custom,
                element_style,
                &mut border_color_set,
            );
            crate::anchor::from_tree(&mut style, &decl.name, m.context, doc, element);
            names_of_tree(&mut style, &decl.name, m.context, doc, element);
            if decl.name == "font" {
                let own = std::mem::replace(&mut style.font_size, font_size.0);
                style.font_size_absolute = font_size.1;
                if own != font_size.0 {
                    crate::properties::font_line_height(&mut style, &decl.value.components, pctx);
                }
            }
        }
    }
    crate::anchor::settle(&mut style, pctx); // E227-M2
    finish_borders(&mut style, border_color_set);
    finish_webkit_box(&mut style);
    finish_writing_mode(&mut style, element_style);
    match_parent(&mut style, element_style, false);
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
            if !matches!(side, PseudoElement::Before | PseudoElement::After) =>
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
            None,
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
            None,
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
            None,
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
            None,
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
                None,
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
