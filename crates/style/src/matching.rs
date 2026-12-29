//! Selector matching against the DOM (§3). Right-to-left with backtracking.

use starfish_css::{
    AttrOp, AttrSelector, Combinator, Compound, Nth, PseudoClass, PseudoElement, RelativeSelector,
    Selector, SelectorPart,
};
use starfish_dom::{Document, NodeId};

use std::cell::{Cell, RefCell};
use std::collections::HashMap;

/// E94-M5: `:has()` results of one `style_tree` scope, by (anchor element,
/// relative selector address). Only for selectors owned by that call's sheets,
/// which stay borrowed — so unmoved and unchanged — for the whole call.
pub(crate) type HasMemo = RefCell<HashMap<(NodeId, *const RelativeSelector), bool>>;

thread_local! {
    static SCOPE: Cell<Option<NodeId>> = const { Cell::new(None) };
}

/// E108-M4: `f` with `:scope` being `scope`, the element a query starts from.
pub fn with_scope<T>(scope: NodeId, f: impl FnOnce() -> T) -> T {
    let outer = SCOPE.replace(Some(scope));
    let out = f();
    SCOPE.set(outer);
    out
}

/// Whether `element` (guaranteed an Element node) matches `selector`.
pub fn matches(doc: &Document, element: NodeId, selector: &Selector) -> bool {
    matches_memo(doc, element, selector, None)
}

/// [`matches`], memoising `:has()` in `hm` (E94-M5).
pub(crate) fn matches_memo(
    doc: &Document,
    element: NodeId,
    selector: &Selector,
    hm: Option<&HasMemo>,
) -> bool {
    // Index of the rightmost (subject) compound.
    match last_compound_index(&selector.parts) {
        Some(i) => match_from(doc, element, &selector.parts, i, hm),
        None => false,
    }
}

fn last_compound_index(parts: &[SelectorPart]) -> Option<usize> {
    parts
        .iter()
        .rposition(|p| matches!(p, SelectorPart::Compound(_)))
}

fn compound_at(parts: &[SelectorPart], i: usize) -> &Compound {
    match &parts[i] {
        SelectorPart::Compound(c) => c,
        SelectorPart::Combinator(_) => unreachable!("expected compound at index {i}"),
    }
}

fn combinator_at(parts: &[SelectorPart], i: usize) -> &Combinator {
    match &parts[i] {
        SelectorPart::Combinator(c) => c,
        SelectorPart::Compound(_) => unreachable!("expected combinator at index {i}"),
    }
}

/// Match `parts[..=i]` (with `parts[i]` a Compound) ending at `node`.
fn match_from(
    doc: &Document,
    node: NodeId,
    parts: &[SelectorPart],
    i: usize,
    hm: Option<&HasMemo>,
) -> bool {
    if !compound_matches(doc, node, compound_at(parts, i), hm) {
        return false;
    }
    if i == 0 {
        return true;
    }
    // parts[i-1] is always a Combinator; parts[i-2] the next Compound.
    let comb = combinator_at(parts, i - 1);
    let left = i - 2;
    match comb {
        Combinator::Child => doc.parent(node).is_some_and(|p| match doc.tag_name(p) {
            Some(_) => match_from(doc, p, parts, left, hm),
            None => host_from(doc, p, parts, left, hm) == Some(true),
        }),
        Combinator::Descendant => {
            let mut anc = doc.parent(node);
            while let Some(a) = anc {
                if doc.tag_name(a).is_none() {
                    return host_from(doc, a, parts, left, hm) == Some(true);
                }
                if match_from(doc, a, parts, left, hm) {
                    return true;
                }
                anc = doc.parent(a);
            }
            false
        }
        Combinator::NextSibling => doc
            .prev_element_sibling(node)
            .is_some_and(|s| match_from(doc, s, parts, left, hm)),
        Combinator::SubsequentSibling => {
            let mut s = doc.prev_element_sibling(node);
            while let Some(p) = s {
                if match_from(doc, p, parts, left, hm) {
                    return true;
                }
                s = doc.prev_element_sibling(p);
            }
            false
        }
    }
}

/// E136-M2: `parts[..=i]` ending at the host of the shadow root `sr`, as seen
/// from inside its tree: it has no ancestors or siblings there and no features
/// (Selectors 4 §3.2.1, "featureless"). `None`: a compound that may not match
/// such an element at all. `sr` can also be the document.
fn host_from(
    doc: &Document,
    sr: NodeId,
    parts: &[SelectorPart],
    i: usize,
    hm: Option<&HasMemo>,
) -> Option<bool> {
    let host = doc.shadow_mode(sr).and(doc.parent(sr))?;
    let c = compound_at(parts, i);
    let plain = c.ids.is_empty() && c.classes.is_empty() && c.attrs.is_empty();
    if c.tag.is_some() || c.universal || !plain {
        return None;
    }
    let any = |list: &[Selector]| {
        let each = list.iter().filter_map(|s| host_matches(doc, sr, s, hm));
        each.reduce(|a, b| a | b)
    };
    let (mut allowed, mut all) = (false, i == 0);
    for p in &c.pseudos {
        all &= match p {
            // It reads the shadow tree, but does not allow the host to match.
            PseudoClass::Has(list) => {
                all &= list.iter().any(|r| has_matches_memo(doc, sr, r, hm));
                continue;
            }
            PseudoClass::Host(None) => true,
            PseudoClass::Host(Some(list)) => list.iter().any(|s| matches(doc, host, s)),
            PseudoClass::Is(list) | PseudoClass::Where(list) => any(list)?,
            PseudoClass::Not(list) => !any(list)?,
            _ => return None,
        };
        allowed = true;
    }
    allowed.then_some(all)
}

/// E136-M2: whether `selector`, in a sheet of the shadow tree `sr`, matches the
/// tree's host (`None`: as in [`host_from`]).
pub(crate) fn host_matches(
    doc: &Document,
    sr: NodeId,
    selector: &Selector,
    hm: Option<&HasMemo>,
) -> Option<bool> {
    host_from(doc, sr, &selector.parts, last_compound_index(&selector.parts)?, hm)
}

/// All simple selectors in `c` must hold (AND).
pub(crate) fn compound_matches(
    doc: &Document,
    element: NodeId,
    c: &Compound,
    hm: Option<&HasMemo>,
) -> bool {
    // tag (both already lowercased). `universal`/`None` impose no constraint.
    if let Some(t) = &c.tag {
        if doc.tag_name(element) != Some(t.as_str()) {
            return false;
        }
    }
    if c.ns.as_ref().is_some_and(|ns| ns != "*" && doc.namespace(element) != ns) {
        return false; // E136-M3
    }
    // ids: each requested id must equal the single id attribute.
    if !c.ids.is_empty() {
        match doc.get_attribute(element, "id") {
            Some(id) => {
                if c.ids.iter().any(|want| want != id) {
                    return false;
                }
            }
            None => return false,
        }
    }
    // classes: every requested class present in the space-split set.
    if !c.classes.is_empty() {
        let attr = doc.get_attribute(element, "class").unwrap_or("");
        for want in &c.classes {
            if !attr.split_ascii_whitespace().any(|cls| cls == want) {
                return false;
            }
        }
    }
    // attribute selectors (AND).
    for a in &c.attrs {
        if !attr_matches(doc, element, a) {
            return false;
        }
    }
    // structural / never-match pseudo-classes (AND).
    for p in &c.pseudos {
        if !pseudo_matches(doc, element, p, hm) {
            return false;
        }
    }
    true
}

/// E115-M4: the language of `el`: the nearest `lang` attribute up the
/// ancestor chain, else "". E134-M1: `xml:lang` counts too, and first.
// shortcut: also in an HTML document, where it has no effect; when the DOM
// knows which kind it holds, only in XML (then `lang_matches` can use this).
pub fn language(doc: &Document, el: NodeId) -> &str {
    std::iter::successors(Some(el), |&n| doc.parent(n))
        .find_map(|n| doc.get_attribute(n, "xml:lang").or_else(|| doc.get_attribute(n, "lang")))
        .unwrap_or_default()
}

/// E143-M1: the language a `<meta http-equiv=content-language>` in the head
/// gives the document (HTML "pragma-set default language").
fn default_language(doc: &Document) -> Option<&str> {
    let child = |of: NodeId, tag: &str| {
        let mut children = doc.children(of).into_iter();
        children.find(|&n| doc.tag_name(n) == Some(tag))
    };
    let head = child(child(doc.root(), "html")?, "head")?;
    let metas = doc.children(head).into_iter().filter(|&n| {
        let pragma = doc.get_attribute(n, "http-equiv");
        doc.tag_name(n) == Some("meta")
            && pragma.is_some_and(|v| v.eq_ignore_ascii_case("content-language"))
    });
    let content = metas.filter_map(|n| doc.get_attribute(n, "content")).next_back()?;
    content.split_ascii_whitespace().next().filter(|_| !content.contains(','))
}

/// `:lang(want)` (E29-M3): the nearest `lang` attribute up the ancestor chain
/// equals `want` or starts with `want-` (ASCII case-insensitive).
// shortcut: without a `lang` the `Content-Language` header is not looked at.
fn lang_matches(doc: &Document, el: NodeId, want: &str) -> bool {
    // A closer lang overrides; stop at the first one.
    let mut up = std::iter::successors(Some(el), |&n| doc.parent(n));
    let own = up.find_map(|n| doc.get_attribute(n, "lang"));
    own.or_else(|| default_language(doc)).is_some_and(|l| {
        l.eq_ignore_ascii_case(want)
            || l.len() > want.len()
                && l.as_bytes()[want.len()] == b'-'
                && l[..want.len()].eq_ignore_ascii_case(want)
    })
}

/// 1-based index of `el` among its siblings matching `of` (E29-M2). Counts from
/// the end when `from_end`. Returns 0 if `el` isn't among them (never matches).
fn nth_of_index(doc: &Document, el: NodeId, of: &[Selector], from_end: bool) -> i32 {
    let sibs: Vec<NodeId> = match doc.parent(el) {
        Some(p) => doc
            .children(p)
            .into_iter()
            .filter(|c| doc.tag_name(*c).is_some())
            .collect(),
        None => vec![el],
    };
    let matching: Vec<NodeId> = sibs
        .into_iter()
        .filter(|s| of.iter().any(|sel| matches(doc, *s, sel)))
        .collect();
    let Some(pos) = matching.iter().position(|s| *s == el) else {
        return 0;
    };
    if from_end {
        (matching.len() - pos) as i32
    } else {
        (pos + 1) as i32
    }
}

/// Whether `el` satisfies the attribute selector `a`.
fn attr_matches(doc: &Document, el: NodeId, a: &AttrSelector) -> bool {
    let Some(have) = doc.get_attribute(el, &a.name) else {
        return false;
    };
    let ci = a.case_insensitive;
    match a.op {
        AttrOp::Exists => true,
        AttrOp::Equals => eqv(have, want(a), ci),
        AttrOp::Prefix => {
            let w = want(a);
            !w.is_empty() && starts(have, w, ci)
        }
        AttrOp::Suffix => {
            let w = want(a);
            !w.is_empty() && ends(have, w, ci)
        }
        AttrOp::Substring => {
            let w = want(a);
            !w.is_empty() && contains(have, w, ci)
        }
        AttrOp::Includes => {
            // `~=`: a whitespace-separated word equals `w`.
            let w = want(a);
            !w.is_empty()
                && !w.contains(char::is_whitespace)
                && have.split_ascii_whitespace().any(|t| eqv(t, w, ci))
        }
        AttrOp::DashMatch => {
            // `|=`: equal to `w`, or starts with `w-`.
            let w = want(a);
            eqv(have, w, ci) || starts(have, &format!("{w}-"), ci)
        }
    }
}

/// The selector value (operators other than Exists always carry one).
fn want(a: &AttrSelector) -> &str {
    a.value.as_deref().unwrap_or("")
}

fn eqv(have: &str, w: &str, ci: bool) -> bool {
    if ci {
        have.eq_ignore_ascii_case(w)
    } else {
        have == w
    }
}

fn starts(have: &str, w: &str, ci: bool) -> bool {
    if ci {
        have.len() >= w.len() && have[..w.len()].eq_ignore_ascii_case(w)
    } else {
        have.starts_with(w)
    }
}

fn ends(have: &str, w: &str, ci: bool) -> bool {
    if ci {
        have.len() >= w.len() && have[have.len() - w.len()..].eq_ignore_ascii_case(w)
    } else {
        have.ends_with(w)
    }
}

fn contains(have: &str, w: &str, ci: bool) -> bool {
    if ci {
        have.to_ascii_lowercase().contains(&w.to_ascii_lowercase())
    } else {
        have.contains(w)
    }
}

/// The lowercased `type` of an `<input>` (defaulting to `text`), else `None`.
/// `starfish_style` can't depend on `starfish_layout`, so the small form-control
/// classification (E14-M3 state pseudos) is replicated inline here.
/// Whether `el` is a `<select>` that shows one option.
pub(crate) fn is_drop_down(doc: &Document, el: NodeId) -> bool {
    let size = doc.get_attribute(el, "size").and_then(|s| s.trim().parse::<u32>().ok());
    doc.tag_name(el) == Some("select") && doc.get_attribute(el, "multiple").is_none() && size.is_none_or(|n| n < 2)
}

/// Whether `el` is a checkbox or a radio button.
pub(crate) fn is_check(doc: &Document, el: NodeId) -> bool {
    doc.tag_name(el) == Some("input") && matches!(input_type(doc, el).as_deref(), Some("checkbox" | "radio"))
}

fn input_type(doc: &Document, el: NodeId) -> Option<String> {
    (doc.tag_name(el) == Some("input")).then(|| {
        doc.get_attribute(el, "type")
            .unwrap_or("text")
            .to_ascii_lowercase()
    })
}

/// Whether `el` is a form control (`input`/`textarea`/`select`/`button`).
fn is_form_control(doc: &Document, el: NodeId) -> bool {
    matches!(
        doc.tag_name(el),
        Some("input" | "textarea" | "select" | "button")
    )
}

/// E154-M3: whether a definition can give elements of the name `tag` (HTML §4.13.2).
fn is_custom_name(tag: &str) -> bool {
    const OTHERS: [&str; 8] = [
        "annotation-xml",
        "color-profile",
        "font-face",
        "font-face-src",
        "font-face-uri",
        "font-face-format",
        "font-face-name",
        "missing-glyph",
    ];
    tag.contains('-') && tag.starts_with(|c: char| c.is_ascii_lowercase()) && !OTHERS.contains(&tag)
}

/// Whether one types in the control `el`, so that it always shows its focus.
fn takes_keys(doc: &Document, el: NodeId) -> bool {
    const NOT: [&str; 10] =
        ["checkbox", "radio", "range", "color", "file", "button", "submit", "reset", "image", "hidden"];
    doc.tag_name(el) == Some("textarea") || input_type(doc, el).is_some_and(|t| !NOT.contains(&&*t))
}

/// Whether `el` is a text-editable control: a `<textarea>`, or an `<input>` of a
/// text-entry type (text/search/email/url/tel/number/password/empty).
fn is_text_editable(doc: &Document, el: NodeId) -> bool {
    if doc.tag_name(el) == Some("textarea") {
        return true;
    }
    matches!(
        input_type(doc, el).as_deref(),
        Some("text" | "search" | "email" | "url" | "tel" | "number" | "password" | "")
    )
}

// E39-M3: constraint-validation helpers. The `style` crate can't depend on
// `layout`, so the candidate/tag/type checks are replicated inline (mirroring
// the form-state pseudos above).

/// Whether `el` is a constraint-validation candidate: a non-hidden/non-button
/// `<input>`, a `<textarea>`, or a `<select>` (E39-M3).
fn is_validation_candidate(doc: &Document, el: NodeId) -> bool {
    match doc.tag_name(el) {
        Some("textarea" | "select") => true,
        Some("input") => !matches!(
            input_type(doc, el).as_deref(),
            Some("hidden" | "button" | "submit" | "reset" | "image")
        ),
        _ => doc.is_form_custom(el), // E154-M3
    }
}

/// The control's current value as a string (E39-M3), from its state (E114-M1);
/// a `<select>`'s is its selected option's (E114-M2).
// shortcut: a `required` select misses its value when the selected option's
// value is empty, not only when it is the placeholder label option; check that
// option if a page selects an empty-valued option that is not the first.
fn control_value(doc: &Document, el: NodeId) -> String {
    match doc.tag_name(el) {
        Some("select") => doc.select_value(el),
        _ => doc.control_value(el),
    }
}

/// Basic `type=email` validity: a single `@` with non-empty local + domain.
fn email_ok(v: &str) -> bool {
    match v.split_once('@') {
        Some((local, domain)) => !local.is_empty() && !domain.is_empty() && !domain.contains('@'),
        None => false,
    }
}

/// Basic `type=url` validity: contains `://`, or starts with a scheme (`a-z`
/// letters followed by `:`).
fn url_ok(v: &str) -> bool {
    if v.contains("://") {
        return true;
    }
    match v.split_once(':') {
        Some((scheme, _)) => {
            !scheme.is_empty() && scheme.chars().all(|c| c.is_ascii_alphabetic())
        }
        None => false,
    }
}

/// The `(min, max)` numeric range limits, if any are present and parse (E39-M3).
fn range_limits(doc: &Document, el: NodeId) -> (Option<f64>, Option<f64>) {
    let parse = |name: &str| {
        doc.get_attribute(el, name)
            .and_then(|s| s.trim().parse::<f64>().ok())
    };
    (parse("min"), parse("max"))
}

/// Whether control `el` is `required` and has no value: a checkbox is not checked, no
/// radio of a group with a required one is.
fn value_missing(doc: &Document, el: NodeId, value: &str) -> bool {
    let required = |n| doc.get_attribute(n, "required").is_some();
    match doc.input_kind(el) {
        Some("checkbox") => required(el) && !doc.checkedness(el),
        Some("radio") => {
            let group = doc.radio_group(el);
            group.iter().any(|r| required(*r)) && !group.iter().any(|r| doc.checkedness(*r))
        }
        _ => required(el) && value.trim().is_empty(),
    }
}

/// E154-M3: whether other elements make `el` invalid; `None`: it is of no such kind.
pub(crate) fn invalid_around(doc: &Document, el: NodeId) -> Option<bool> {
    let radio = || (doc.input_kind(el) == Some("radio")).then(|| value_missing(doc, el, ""));
    holds_invalid(doc, el).or_else(radio)
}

/// E154-M3: a form or fieldset holds a control that is not valid; `None`: not one of them.
fn holds_invalid(doc: &Document, el: NodeId) -> Option<bool> {
    let bad = |&n: &NodeId| {
        let barred = doc.form_disabled(n) || doc.get_attribute(n, "readonly").is_some();
        !barred && is_validation_candidate(doc, n) && is_invalid_control(doc, n)
    };
    match doc.tag_name(el) {
        Some("form") => Some(doc.form_controls(el).iter().any(bad)),
        Some("fieldset") => {
            let mut stack = doc.children(el);
            while let Some(n) = stack.pop() {
                if bad(&n) {
                    return Some(true);
                }
                stack.extend(doc.children(n));
            }
            Some(false)
        }
        _ => None,
    }
}

/// Whether a validation candidate is currently INVALID (E39-M3): empty while
/// `required`; or malformed `type=email`/`url`; or a numeric value outside
/// `min`/`max`.
fn is_invalid_control(doc: &Document, el: NodeId) -> bool {
    if let Some(custom) = doc.custom_state(el) {
        return custom.invalid; // E154-M3
    }
    let value = control_value(doc, el);
    if value_missing(doc, el, &value) {
        return true;
    }
    // Type-specific format checks (only when non-empty).
    if !value.is_empty() {
        match input_type(doc, el).as_deref() {
            Some("email") if !email_ok(&value) => return true,
            Some("url") if !url_ok(&value) => return true,
            _ => {}
        }
        // Range overflow/underflow.
        if let Ok(n) = value.trim().parse::<f64>() {
            let (min, max) = range_limits(doc, el);
            if min.is_some_and(|m| n < m) || max.is_some_and(|m| n > m) {
                return true;
            }
        }
    }
    false
}

/// Whether `el` has a range constraint and a numeric value (E39-M3). Returns the
/// numeric value plus its in-range flag, or `None` when no range applies.
fn range_state(doc: &Document, el: NodeId) -> Option<bool> {
    let (min, max) = range_limits(doc, el);
    if min.is_none() && max.is_none() {
        return None;
    }
    let n = control_value(doc, el).trim().parse::<f64>().ok()?;
    let in_range = !(min.is_some_and(|m| n < m) || max.is_some_and(|m| n > m));
    Some(in_range)
}

// E58-M3: per-flag constraint-validation result, computed from the E39-M3
// helpers above so the JS Constraint Validation API and the CSS `:valid`/
// `:invalid` pseudo-classes share one source of truth. `valid` excludes
// `customError` (the JS layer ORs in its own custom-message flag).
/// The constraint-validation flags for a control (E58-M3).
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Validity {
    pub value_missing: bool,
    pub type_mismatch: bool,
    pub range_underflow: bool,
    pub range_overflow: bool,
    pub pattern_mismatch: bool,
    /// True when `el` is a validation candidate (so the JS `validity` getter and
    /// `willValidate` can short-circuit non-candidates).
    pub candidate: bool,
}

impl Validity {
    /// Whether the control is valid (no built-in error flag set). Does NOT
    /// account for a JS custom error (the caller ORs that in).
    pub fn is_valid(&self) -> bool {
        !(self.value_missing
            || self.type_mismatch
            || self.range_underflow
            || self.range_overflow
            || self.pattern_mismatch)
    }
}

/// Whether `pattern` definitely does NOT match `value`, for the simple literal
/// patterns supported in this MVP (E58-M3). Patterns containing regex
/// metacharacters are treated as a match (no false positives) since there is no
/// regex engine in the style crate. An empty value never mismatches.
fn pattern_mismatch(pattern: &str, value: &str) -> bool {
    if value.is_empty() {
        return false;
    }
    let has_meta = pattern
        .chars()
        .any(|c| "\\^$.|?*+()[]{}".contains(c));
    !has_meta && pattern != value
}

/// The per-flag constraint validity of `el` (E58-M3). Computed entirely from the
/// E39-M3 candidate/value/range/format helpers so it matches `:valid`/`:invalid`.
/// Non-candidates report all flags false (and `candidate=false`).
pub fn validity(doc: &Document, el: NodeId) -> Validity {
    let mut v = Validity::default();
    if !is_validation_candidate(doc, el) {
        return v;
    }
    v.candidate = true;
    let value = control_value(doc, el);
    v.value_missing = value_missing(doc, el, &value);
    if !value.is_empty() {
        match input_type(doc, el).as_deref() {
            Some("email") if !email_ok(&value) => v.type_mismatch = true,
            Some("url") if !url_ok(&value) => v.type_mismatch = true,
            _ => {}
        }
        if let Ok(n) = value.trim().parse::<f64>() {
            let (min, max) = range_limits(doc, el);
            if min.is_some_and(|m| n < m) {
                v.range_underflow = true;
            }
            if max.is_some_and(|m| n > m) {
                v.range_overflow = true;
            }
        }
        if let Some(p) = doc.get_attribute(el, "pattern") {
            if pattern_mismatch(p, &value) {
                v.pattern_mismatch = true;
            }
        }
    }
    v
}

/// Whether `el` satisfies the pseudo-class `p`.
fn pseudo_matches(doc: &Document, el: NodeId, p: &PseudoClass, hm: Option<&HasMemo>) -> bool {
    let tag = doc.tag_name(el);
    let has = |name: &str| doc.get_attribute(el, name).is_some();
    match p {
        PseudoClass::FirstChild => doc.element_index(el) == 1,
        PseudoClass::LastChild => doc.element_index_from_end(el) == 1,
        // E146-M5: without counting them all.
        PseudoClass::OnlyChild => {
            doc.parent(el).is_some()
                && doc.prev_element_sibling(el).is_none()
                && doc.next_element_sibling(el).is_none()
        }
        PseudoClass::NthChild(nth) => nth_matches(*nth, doc.element_index(el) as i32),
        PseudoClass::NthOfType(nth) => nth_matches(*nth, doc.element_type_index(el) as i32),
        // E29-M1: type-indexed + last structural pseudos.
        PseudoClass::FirstOfType => doc.element_type_index(el) == 1,
        PseudoClass::LastOfType => doc.element_type_index_from_end(el) == 1,
        PseudoClass::OnlyOfType => {
            doc.element_type_index(el) == 1 && doc.element_type_index_from_end(el) == 1
        }
        PseudoClass::NthLastChild(nth) => nth_matches(*nth, doc.element_index_from_end(el) as i32),
        PseudoClass::NthLastOfType(nth) => {
            nth_matches(*nth, doc.element_type_index_from_end(el) as i32)
        }
        // E29-M2: `:nth-child(An+B of S)` — index among S-matching siblings.
        PseudoClass::NthChildOf { nth, of, from_end } => {
            of.iter().any(|s| matches_memo(doc, el, s, hm))
                && nth_matches(*nth, nth_of_index(doc, el, of, *from_end))
        }
        PseudoClass::Root => doc.is_root_element(el),
        PseudoClass::Empty => doc.is_empty_element(el),
        // E29-M3: link + UI pseudos.
        PseudoClass::AnyLink => matches!(tag, Some("a" | "area")) && has("href"),
        PseudoClass::Default => {
            matches!(input_type(doc, el).as_deref(), Some("checkbox" | "radio")) && has("checked")
                || (tag == Some("option") && has("selected"))
        }
        PseudoClass::PlaceholderShown => {
            is_text_editable(doc, el) // E136-M5: the types a placeholder applies to
                && has("placeholder")
                && doc.control_value(el).is_empty()
        }
        // E108-M4: the element a query started from, else the root.
        PseudoClass::Scope => SCOPE.get().map_or_else(|| doc.is_root_element(el), |s| s == el),
        PseudoClass::Lang(want) => lang_matches(doc, el, want),
        PseudoClass::Defined => doc.custom_state(el).is_some_and(|c| c.defined) || !has("is") && !tag.is_some_and(is_custom_name),
        PseudoClass::State(want) => doc.custom_state(el).is_some_and(|c| c.states.contains(want)),
        // E108-M5: the element's directionality.
        PseudoClass::Dir(want) => crate::directionality(doc, el) == want,
        PseudoClass::Not(list) => !list.iter().any(|s| matches_memo(doc, el, s, hm)),
        // E14-M3 form-state pseudo-classes (own-attribute based).
        // E114-M1: the state, not the attributes (those are `:default`);
        // E114-M2: an option's selectedness is kept on it.
        PseudoClass::Checked => {
            matches!(input_type(doc, el).as_deref(), Some("checkbox" | "radio"))
                && doc.checkedness(el)
                || (tag == Some("option") && doc.selectedness(el))
        }
        // E114-M3.
        // shortcut: a radio's match changes with the rest of its group, which
        // the incremental restyle does not redo; when a page needs it.
        PseudoClass::Indeterminate => match input_type(doc, el).as_deref() {
            Some("checkbox") => doc.indeterminate(el),
            Some("radio") => !doc.radio_group(el).into_iter().any(|r| doc.checkedness(r)),
            _ => tag == Some("progress") && !has("value"),
        },
        // E108-M5: a fieldset or optgroup disables what it holds.
        // shortcut: styles are not redone below a fieldset whose `disabled`
        // changes; restyle its subtree when a page toggles one.
        PseudoClass::Disabled => doc.form_disabled(el),
        PseudoClass::Enabled => {
            (is_form_control(doc, el) || doc.is_form_custom(el) || matches!(tag, Some("option" | "optgroup" | "fieldset")))
                && !doc.form_disabled(el)
        }
        PseudoClass::Required => {
            // E136-M5: only where the attribute applies.
            let applies = match input_type(doc, el).as_deref() {
                Some(ty) => !matches!(
                    ty,
                    "hidden" | "range" | "color" | "submit" | "image" | "reset" | "button"
                ),
                None => matches!(tag, Some("select" | "textarea")),
            };
            applies && has("required")
        }
        // E108-M5: a disabled control is read-only too.
        PseudoClass::ReadOnly => is_text_editable(doc, el) && (has("readonly") || doc.form_disabled(el)),
        PseudoClass::ReadWrite => is_text_editable(doc, el) && !has("readonly") && !doc.form_disabled(el),
        // E39-M3: constraint-validation pseudo-classes (own-attribute based).
        // shortcut: a radio's match changes with the rest of its group, as `:indeterminate`.
        PseudoClass::Valid | PseudoClass::Invalid => {
            let invalid = holds_invalid(doc, el).or_else(|| is_validation_candidate(doc, el).then(|| is_invalid_control(doc, el)));
            invalid == Some(*p == PseudoClass::Invalid)
        }
        PseudoClass::InRange => {
            is_validation_candidate(doc, el) && range_state(doc, el) == Some(true)
        }
        PseudoClass::OutOfRange => {
            is_validation_candidate(doc, el) && range_state(doc, el) == Some(false)
        }
        PseudoClass::Optional => is_validation_candidate(doc, el) && !has("required"),
        // E36-M3: open flag lives on the Document, set by show/togglePopover.
        PseudoClass::PopoverOpen => doc.is_popover_open(el),
        PseudoClass::Modal => doc.is_modal(el), // E108-M5
        // E77-M2: user-interaction state lives on the Document.
        PseudoClass::Hover => is_or_contains(doc, el, doc.interaction().hover),
        PseudoClass::Active => is_or_contains(doc, el, doc.interaction().active),
        PseudoClass::Focus => doc.interaction().focus == Some(el) || doc.focus_in_shadow(el), // E194-M3
        PseudoClass::FocusVisible => {
            let i = doc.interaction();
            i.focus == Some(el) && (!i.by_pointer || takes_keys(doc, el) || starfish_dom::editing::editing_host(doc, el).is_some())
        }
        PseudoClass::FocusWithin => is_or_contains(doc, el, doc.interaction().focus),
        PseudoClass::Target => doc.interaction().target == Some(el),
        // `:is()`/`:where()` match if any listed selector matches `el` (E16-M1).
        PseudoClass::Is(list) | PseudoClass::Where(list) => {
            list.iter().any(|s| matches_memo(doc, el, s, hm))
        }
        // `:has()` matches if any relative selector, anchored at `el`, matches.
        PseudoClass::Has(list) => list.iter().any(|r| has_matches_memo(doc, el, r, hm)),
        // E33-M3: `:host` never matches via the ordinary matcher — it is matched
        // only against the shadow host (`host_from`).
        PseudoClass::Host(_) => false,
        PseudoClass::NeverMatch | PseudoClass::Visited => false,
    }
}

/// E77-M2: whether `el` is `state` or one of its ancestors.
fn is_or_contains(doc: &Document, el: NodeId, state: Option<NodeId>) -> bool {
    let mut cur = state;
    while let Some(n) = cur {
        if n == el {
            return true;
        }
        cur = doc.parent(n);
    }
    false
}

/// Whether the `:has()` relative selector `r`, anchored at `el`, matches some
/// element in `el`'s subtree or among its later siblings and what is in them.
// E94-M5: each (anchor, relative selector) is walked once per memo.
fn has_matches_memo(
    doc: &Document,
    el: NodeId,
    r: &RelativeSelector,
    hm: Option<&HasMemo>,
) -> bool {
    let Some(memo) = hm else {
        return has_matches(doc, el, r, None);
    };
    let key = (el, r as *const RelativeSelector);
    if let Some(&hit) = memo.borrow().get(&key) {
        return hit;
    }
    let v = has_matches(doc, el, r, hm);
    memo.borrow_mut().insert(key, v);
    v
}

fn has_matches(doc: &Document, el: NodeId, r: &RelativeSelector, hm: Option<&HasMemo>) -> bool {
    has_from(doc, el, &r.combinator, &r.selector.parts, hm)
}

/// E163-M4: whether something is where `by` says from `el`, and the rest of `parts`
/// from there on.
fn has_from(doc: &Document, el: NodeId, by: &Combinator, parts: &[SelectorPart], hm: Option<&HasMemo>) -> bool {
    let Some((SelectorPart::Compound(c), rest)) = parts.split_first() else {
        return false;
    };
    let is = |n: NodeId| {
        doc.tag_name(n).is_some() && compound_matches(doc, n, c, hm)
    };
    let on = |n: NodeId| match rest {
        [SelectorPart::Combinator(by), rest @ ..] => has_from(doc, n, by, rest, hm),
        _ => true,
    };
    let later = |n: Option<NodeId>| std::iter::successors(n, |&s| doc.next_sibling(s));
    match by {
        Combinator::Child => later(doc.first_child(el)).any(|n| is(n) && on(n)),
        Combinator::NextSibling => doc.next_element_sibling(el).is_some_and(|n| is(n) && on(n)),
        Combinator::SubsequentSibling => later(doc.next_sibling(el)).any(|n| is(n) && on(n)),
        Combinator::Descendant => {
            // What is not below one is not below another in it.
            let below = matches!(rest.first(), Some(SelectorPart::Combinator(Combinator::Descendant)));
            let mut next = doc.first_child(el);
            while let Some(n) = next {
                let found = is(n);
                if found && on(n) {
                    return true;
                }
                next = doc.first_child(n).filter(|_| !(found && below));
                let mut up = n;
                while next.is_none() && up != el {
                    next = doc.next_sibling(up);
                    match doc.parent(up) {
                        Some(p) => up = p,
                        None => break,
                    }
                }
            }
            false
        }
    }
}

/// Whether a 1-based index `i` (`i ≥ 1`) matches `An+B`, i.e. `∃ n ≥ 0 :
/// i = a·n + b`.
pub(crate) fn nth_matches(nth: Nth, i: i32) -> bool {
    let Nth { a, b } = nth;
    if a == 0 {
        return i == b;
    }
    let diff = i - b;
    diff % a == 0 && diff / a >= 0
}

// --- E95-M2: what an interaction-state change can restyle ---

/// E95-M2: interaction states, as bits.
pub(crate) const HOVER: u8 = 1;
pub(crate) const ACTIVE: u8 = 2;
/// `:focus` / `:focus-visible`.
pub(crate) const FOCUS: u8 = 4;
pub(crate) const FOCUS_WITHIN: u8 = 8;
pub(crate) const TARGET: u8 = 16;

/// E95-M2: a compound left of a selector's subject that uses interaction
/// state. A flipped element (one entering / leaving one of `states`) that
/// matches `filter` (the compound without its state pseudo-classes) can
/// restyle its subtree, or with `siblings` its later siblings' subtrees.
pub(crate) struct StateReach {
    pub states: u8,
    pub filter: Compound,
    pub siblings: bool,
}

/// E95-M2: the states `sel` uses; its non-subject compounds using state go to
/// `out`. `Err` where the reach is not worked out: state inside `:has()`,
/// `:nth-child(… of S)`, `::slotted()` or a non-subject compound of an
/// `:is()` / `:where()` argument.
pub(crate) fn state_reach(sel: &Selector, out: &mut Vec<StateReach>) -> Result<u8, ()> {
    let subject = last_compound_index(&sel.parts);
    let mut all = 0;
    for (i, part) in sel.parts.iter().enumerate() {
        let SelectorPart::Compound(c) = part else {
            continue;
        };
        let states = compound_states(c)?;
        all |= states;
        if states != 0 && Some(i) != subject {
            let siblings = !matches!(
                sel.parts.get(i + 1),
                Some(SelectorPart::Combinator(
                    Combinator::Descendant | Combinator::Child
                ))
            );
            let mut filter = c.clone();
            // (E155-M1: `:host` matches in its own way.)
            filter.pseudos.retain(|p| pseudo_states(p) == Ok(0) && !matches!(p, PseudoClass::Host(_)));
            out.push(StateReach {
                states,
                filter,
                siblings,
            });
        }
    }
    Ok(all)
}

fn compound_states(c: &Compound) -> Result<u8, ()> {
    if let Some(PseudoElement::Slotted(list, _)) = &c.pseudo_element {
        if list.iter().any(uses_state) {
            return Err(());
        }
    }
    c.pseudos
        .iter()
        .try_fold(0, |s, p| Ok(s | pseudo_states(p)?))
}

fn pseudo_states(p: &PseudoClass) -> Result<u8, ()> {
    match p {
        PseudoClass::Hover => Ok(HOVER),
        PseudoClass::Active => Ok(ACTIVE),
        PseudoClass::Focus | PseudoClass::FocusVisible => Ok(FOCUS),
        PseudoClass::FocusWithin => Ok(FOCUS_WITHIN),
        PseudoClass::Target => Ok(TARGET),
        PseudoClass::Not(list)
        | PseudoClass::Is(list)
        | PseudoClass::Where(list)
        | PseudoClass::Host(Some(list)) => {
            let mut s = 0;
            for sel in list {
                let mut inner = Vec::new();
                s |= state_reach(sel, &mut inner)?;
                if !inner.is_empty() {
                    return Err(());
                }
            }
            Ok(s)
        }
        PseudoClass::Has(list) if list.iter().any(|r| uses_state(&r.selector)) => Err(()),
        PseudoClass::NthChildOf { of, .. } if of.iter().any(uses_state) => Err(()),
        _ => Ok(0),
    }
}

pub(crate) fn uses_state(sel: &Selector) -> bool {
    state_reach(sel, &mut Vec::new()) != Ok(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use starfish_css::parse_stylesheet;
    use starfish_html::parse;

    /// Parse a single selector via the throwaway-stylesheet trick.
    fn sel(s: &str) -> Selector {
        let sheet = parse_stylesheet(&format!("{s}{{x:1}}"));
        sheet
            .rules
            .into_iter()
            .next()
            .expect("a rule")
            .selectors
            .into_iter()
            .next()
            .expect("a selector")
    }

    fn dfs(doc: &Document) -> Vec<NodeId> {
        let mut out = Vec::new();
        let mut stack = vec![doc.root()];
        while let Some(n) = stack.pop() {
            out.push(n);
            for c in doc.children(n).into_iter().rev() {
                stack.push(c);
            }
        }
        out
    }

    /// Element ids (document order) that match `selector`.
    fn matched(doc: &Document, selector: &str) -> Vec<NodeId> {
        let s = sel(selector);
        dfs(doc)
            .into_iter()
            .filter(|&n| doc.tag_name(n).is_some() && matches(doc, n, &s))
            .collect()
    }

    fn find_id(doc: &Document, id: &str) -> NodeId {
        dfs(doc)
            .into_iter()
            .find(|&n| doc.get_attribute(n, "id") == Some(id))
            .unwrap_or_else(|| panic!("no #{id}"))
    }

    fn matches_id(doc: &Document, id: &str, selector: &str) -> bool {
        let s = sel(selector);
        matches(doc, find_id(doc, id), &s)
    }

    // --- attribute operators ---

    #[test]
    fn attr_ops_match() {
        let doc = parse(
            "<input id='a' type='text' class='foo bar' \
             href='https://x' data-x lang='en-US'>",
        );
        assert!(matches_id(&doc, "a", "[type=text]"));
        assert!(!matches_id(&doc, "a", "[type=submit]"));
        assert!(matches_id(&doc, "a", "[class~=foo]"));
        assert!(!matches_id(&doc, "a", "[class~=fo]"));
        assert!(matches_id(&doc, "a", "[href^=\"https\"]"));
        assert!(!matches_id(&doc, "a", "[href^=\"ftp\"]"));
        assert!(matches_id(&doc, "a", "[href$=\"x\"]"));
        assert!(matches_id(&doc, "a", "[href*=\"//\"]"));
        assert!(matches_id(&doc, "a", "[data-x]"));
        assert!(!matches_id(&doc, "a", "[data-y]"));
        assert!(matches_id(&doc, "a", "[lang|=en]"));
        assert!(!matches_id(&doc, "a", "[lang|=fr]"));
    }

    #[test]
    fn attr_case_insensitive() {
        let doc = parse("<input id='a' type='TEXT'>");
        assert!(!matches_id(&doc, "a", "[type=text]"));
        assert!(matches_id(&doc, "a", "[type=text i]"));
    }

    #[test]
    fn attr_empty_value_edge_cases() {
        let doc = parse("<input id='a' type='text'>");
        // ^=/$=/*= with empty value never match.
        assert!(!matches_id(&doc, "a", "[type^=\"\"]"));
        assert!(!matches_id(&doc, "a", "[type$=\"\"]"));
        assert!(!matches_id(&doc, "a", "[type*=\"\"]"));
    }

    // --- structural pseudo-classes ---

    #[test]
    fn first_last_only_child() {
        let doc = parse("<ul><li id='a'>1</li><li id='b'>2</li><li id='c'>3</li></ul>");
        assert!(matches_id(&doc, "a", "li:first-child"));
        assert!(!matches_id(&doc, "b", "li:first-child"));
        assert!(matches_id(&doc, "c", "li:last-child"));
        assert!(!matches_id(&doc, "b", "li:last-child"));
        assert!(!matches_id(&doc, "a", "li:only-child"));
        let only = parse("<ul><li id='x'>1</li></ul>");
        assert!(matches_id(&only, "x", "li:only-child"));
    }

    #[test]
    fn nth_child_striping() {
        let doc = parse(
            "<ul><li id='1'>1</li><li id='2'>2</li><li id='3'>3</li>\
             <li id='4'>4</li></ul>",
        );
        let even = matched(&doc, "li:nth-child(even)");
        assert_eq!(even, vec![find_id(&doc, "2"), find_id(&doc, "4")]);
        let odd = matched(&doc, "li:nth-child(odd)");
        assert_eq!(odd, vec![find_id(&doc, "1"), find_id(&doc, "3")]);
        // (2n) == even.
        assert_eq!(matched(&doc, "li:nth-child(2n)"), even);
        // (2n+1) == odd.
        assert_eq!(matched(&doc, "li:nth-child(2n+1)"), odd);
        // fixed position.
        assert_eq!(matched(&doc, "li:nth-child(3)"), vec![find_id(&doc, "3")]);
        // -n+3 → first three.
        assert_eq!(
            matched(&doc, "li:nth-child(-n+3)"),
            vec![find_id(&doc, "1"), find_id(&doc, "2"), find_id(&doc, "3")]
        );
    }

    #[test]
    fn nth_matches_an_b_cases() {
        // a==0 fixed.
        assert!(nth_matches(Nth { a: 0, b: 2 }, 2));
        assert!(!nth_matches(Nth { a: 0, b: 2 }, 3));
        // 2n (even).
        assert!(nth_matches(Nth { a: 2, b: 0 }, 2));
        assert!(!nth_matches(Nth { a: 2, b: 0 }, 3));
        // -n+3.
        assert!(nth_matches(Nth { a: -1, b: 3 }, 1));
        assert!(nth_matches(Nth { a: -1, b: 3 }, 3));
        assert!(!nth_matches(Nth { a: -1, b: 3 }, 4));
    }

    #[test]
    fn nth_of_type_vs_child() {
        // span, p, p — for the first p: type-index 1, child-index 2.
        let doc = parse("<div><span id='s'>x</span><p id='p1'>1</p><p id='p2'>2</p></div>");
        assert!(matches_id(&doc, "p1", "p:nth-of-type(1)"));
        assert!(!matches_id(&doc, "p1", "p:nth-child(1)"));
        assert!(matches_id(&doc, "p2", "p:nth-of-type(2)"));
    }

    #[test]
    fn empty_pseudo() {
        let doc = parse("<div id='e'></div><div id='ws'>  </div><div id='x'>hi</div>");
        assert!(matches_id(&doc, "e", "div:empty"));
        assert!(!matches_id(&doc, "ws", "div:empty")); // E164-M3
        assert!(!matches_id(&doc, "x", "div:empty"));
    }

    #[test]
    fn root_pseudo() {
        let doc = parse("<html><body id='b'>x</body></html>");
        let html = matched(&doc, ":root");
        assert_eq!(html.len(), 1);
        assert_eq!(doc.tag_name(html[0]), Some("html"));
        assert!(!matches_id(&doc, "b", ":root"));
    }

    #[test]
    fn not_pseudo() {
        let doc = parse("<div id='a' class='x'>a</div><div id='b'>b</div><span id='s'>s</span>");
        assert!(!matches_id(&doc, "a", "div:not(.x)"));
        assert!(matches_id(&doc, "b", "div:not(.x)"));
        assert!(matches_id(&doc, "a", ":not(span)"));
        assert!(!matches_id(&doc, "s", ":not(span)"));
    }

    // --- sibling combinators ---

    #[test]
    fn adjacent_sibling() {
        let doc = parse(
            "<div><h1 id='h'>t</h1><p id='p1'>a</p><p id='p2'>b</p>\
             <p id='before'>z</p></div>",
        );
        // h1 + p matches only the p immediately after the h1.
        let m = matched(&doc, "h1 + p");
        assert_eq!(m, vec![find_id(&doc, "p1")]);
        // a p before the h1 never matches.
        let doc2 = parse("<div><p id='pre'>x</p><h1>t</h1></div>");
        assert!(matched(&doc2, "h1 + p").is_empty());
    }

    #[test]
    fn general_sibling_backtracking() {
        let doc = parse(
            "<div><p id='pre'>0</p><h1 id='h'>t</h1><span>x</span>\
             <p id='p1'>a</p><p id='p2'>b</p></div>",
        );
        // h1 ~ p matches every p after the h1 (p1, p2), not the p before it.
        let m = matched(&doc, "h1 ~ p");
        assert_eq!(m, vec![find_id(&doc, "p1"), find_id(&doc, "p2")]);
        assert!(!m.contains(&find_id(&doc, "pre")));
    }

    // --- E14-M3 form-state pseudo-classes ---

    #[test]
    fn checked_pseudo() {
        let doc = parse(
            "<input id='cb' type='checkbox' checked>\
             <input id='cbn' type='checkbox'>\
             <input id='rd' type='radio' checked>\
             <input id='txt' type='text' checked>\
             <select><option id='o1' selected>A<option id='o2'>B</select>",
        );
        assert!(matches_id(&doc, "cb", ":checked"));
        assert!(!matches_id(&doc, "cbn", ":checked"));
        assert!(matches_id(&doc, "rd", ":checked"));
        // A text input is never :checked even with a stray `checked` attr.
        assert!(!matches_id(&doc, "txt", ":checked"));
        assert!(matches_id(&doc, "o1", ":checked"));
        assert!(!matches_id(&doc, "o2", ":checked"));
    }

    // E77-M2: user-interaction pseudo-classes read `Document::interaction()`.
    #[test]
    fn interaction_pseudos() {
        use starfish_dom::Interaction;
        let mut doc = parse(
            "<div id='outer'><p id='p'><a id='a' href='#x'>t</a></p><p id='sib'>s</p></div>",
        );
        let ids = |doc: &Document, s: &str| -> Vec<String> {
            matched(doc, s)
                .into_iter()
                .filter_map(|n| doc.get_attribute(n, "id").map(String::from))
                .collect()
        };
        // Default state: nothing matches.
        for s in [":hover", ":active", ":focus", ":focus-visible", ":focus-within", ":target"] {
            assert!(matched(&doc, s).is_empty(), "{s}");
        }
        let a = Some(find_id(&doc, "a"));
        doc.set_interaction(Interaction { hover: a, ..Default::default() });
        // The hovered element and its ancestors, not the sibling.
        assert_eq!(ids(&doc, "[id]:hover"), ["outer", "p", "a"]);
        assert!(matches_id(&doc, "sib", ":not(:hover)"));
        assert!(matched(&doc, ":active").is_empty());

        doc.set_interaction(Interaction { active: a, ..Default::default() });
        assert_eq!(ids(&doc, "[id]:active"), ["outer", "p", "a"]);
        assert!(matched(&doc, ":hover").is_empty());

        doc.set_interaction(Interaction { focus: a, ..Default::default() });
        assert_eq!(ids(&doc, ":focus"), ["a"]);
        assert_eq!(ids(&doc, ":focus-visible"), ["a"]);
        assert_eq!(ids(&doc, "[id]:focus-within"), ["outer", "p", "a"]);

        doc.set_interaction(Interaction { target: a, ..Default::default() });
        assert_eq!(ids(&doc, ":target"), ["a"]);
        assert!(matched(&doc, ":focus-within").is_empty());
    }

    // E136-M3
    #[test]
    fn the_namespace_of_a_compound_counts() {
        let mut doc = parse("<a id=h></a><svg><g id=g><a id=s></a></g></svg><b id=t></b>");
        let t = find_id(&doc, "t");
        doc.set_namespace(t, "test");
        let hits = |sel: &str| -> Vec<&str> {
            let css = "@namespace 'http://www.w3.org/2000/svg'; @namespace t 'test';";
            let sheet = starfish_css::parse_stylesheet(&format!("{css} {sel} {{}}"));
            let hit = |id: &&str| matches(&doc, find_id(&doc, id), &sheet.rules[0].selectors[0]);
            ["h", "g", "s", "t"].into_iter().filter(hit).collect()
        };
        assert_eq!(hits("a"), ["s"]);
        assert_eq!(hits("*|a"), ["h", "s"]);
        assert_eq!(hits("t|*"), ["t"]);
        assert_eq!(hits("[id]"), ["g", "s"]);
        assert_eq!(hits("*|*:is([id])"), ["h", "g", "s", "t"]);
        assert_eq!(hits("*|*:not(*)"), ["h", "t"]);
    }

    #[test]
    fn disabled_enabled_pseudo() {
        let doc = parse(
            "<input id='i' disabled>\
             <input id='e'>\
             <div id='d' disabled>x</div>\
             <select><option id='od' disabled>A<option id='oe'>B</select>",
        );
        assert!(matches_id(&doc, "i", ":disabled"));
        assert!(!matches_id(&doc, "e", ":disabled"));
        // A plain <div disabled> is not a form control → not :disabled.
        assert!(!matches_id(&doc, "d", ":disabled"));
        assert!(matches_id(&doc, "od", ":disabled"));
        // :enabled is the complement for form controls / options.
        assert!(matches_id(&doc, "e", ":enabled"));
        assert!(!matches_id(&doc, "i", ":enabled"));
        assert!(matches_id(&doc, "oe", ":enabled"));
        assert!(!matches_id(&doc, "od", ":enabled"));
        // A <div> is neither :enabled nor :disabled.
        assert!(!matches_id(&doc, "d", ":enabled"));
    }

    #[test]
    fn required_pseudo() {
        let doc = parse("<input id='r' required><input id='n'><div id='d' required>x</div>");
        assert!(matches_id(&doc, "r", ":required"));
        assert!(!matches_id(&doc, "n", ":required"));
        assert!(!matches_id(&doc, "d", ":required"));
        // E136-M5: nor where the attribute does not apply; the same for a placeholder.
        let doc = parse(
            "<input id=b type=button required placeholder=x><input id=t type='' required \
             placeholder=x><button id=k required></button>",
        );
        let hits = |sel: &str| ["b", "t", "k"].map(|id| matches_id(&doc, id, sel));
        assert_eq!(hits(":required"), [false, true, false]);
        assert_eq!(hits(":placeholder-shown"), [false, true, false]);
    }

    #[test]
    fn read_only_read_write_pseudo() {
        let doc = parse(
            "<input id='ro' readonly>\
             <input id='rw'>\
             <textarea id='ta' readonly></textarea>\
             <input id='cb' type='checkbox' readonly>",
        );
        assert!(matches_id(&doc, "ro", ":read-only"));
        assert!(!matches_id(&doc, "rw", ":read-only"));
        assert!(matches_id(&doc, "ta", ":read-only"));
        assert!(matches_id(&doc, "rw", ":read-write"));
        assert!(!matches_id(&doc, "ro", ":read-write"));
        // A checkbox is not text-editable → neither :read-only nor :read-write.
        assert!(!matches_id(&doc, "cb", ":read-only"));
        assert!(!matches_id(&doc, "cb", ":read-write"));
    }

    // --- E16-M1: :is / :where / :has ---

    #[test]
    fn is_matches_any_in_list() {
        let doc = parse(
            "<div id='a' class='a'>x</div><div id='b' class='b'>y</div>\
             <div id='c' class='c'>z</div>",
        );
        assert!(matches_id(&doc, "a", ":is(.a, .b)"));
        assert!(matches_id(&doc, "b", ":is(.a, .b)"));
        assert!(!matches_id(&doc, "c", ":is(.a, .b)"));
    }

    #[test]
    fn where_matches_like_is() {
        let doc = parse("<p id='p'>x</p><span id='s'>y</span>");
        assert!(matches_id(&doc, "p", ":where(p, span)"));
        assert!(matches_id(&doc, "s", ":where(p, span)"));
    }

    #[test]
    fn has_descendant() {
        let doc = parse(
            "<div id='with'><span><p>x</p></span></div>\
             <div id='without'><span>y</span></div>",
        );
        assert!(matches_id(&doc, "with", ":has(p)"));
        assert!(!matches_id(&doc, "without", ":has(p)"));
    }

    // E163-M4
    #[test]
    fn a_has_begins_at_its_element() {
        let doc = parse(
            "<div class=a><p id=x><b class=c><i class=d></i></b></p><p id=y></p>\
             <u class=c><s><i class=d></i></s></u></div>",
        );
        let hits = |sel: &str| {
            let sheet = starfish_css::parse_stylesheet(&format!("{sel} {{}}"));
            let all = (0..doc.node_count()).map(NodeId::from_index);
            let is = |n: &NodeId| doc.tag_name(*n) == Some("p") && matches(&doc, *n, &sheet.rules[0].selectors[0]);
            all.filter(is).filter_map(|n| doc.get_attribute(n, "id")).collect::<String>()
        };
        for (sel, want) in [
            ("p:has(> .c .d)", "x"),
            ("p:has(.a .d)", ""),
            ("p:has(.c > .d)", "x"),
            ("p:has(> .c + .d)", ""),
            ("p:has(+ .c .d)", "y"),
            ("p:has(+ .c > .d)", ""),
            ("p:has(~ .c .d)", "xy"),
            ("p:has(+ p + .c .d)", "x"),
            ("p:has(:is(.a .d))", "x"),
        ] {
            assert_eq!(hits(sel), want, "{sel}");
        }
    }

    #[test]
    fn has_child_only() {
        let doc = parse(
            "<div id='direct'><p>x</p></div>\
             <div id='nested'><span><p>y</p></span></div>",
        );
        // `:has(> p)` requires a DIRECT child p.
        assert!(matches_id(&doc, "direct", ":has(> p)"));
        assert!(!matches_id(&doc, "nested", ":has(> p)"));
        // descendant form matches both.
        assert!(matches_id(&doc, "nested", ":has(p)"));
    }

    #[test]
    fn has_next_and_subsequent_sibling() {
        let doc = parse(
            "<div><h1 id='h'>t</h1><p>a</p><span>b</span><p>c</p></div>\
             <div><h1 id='lone'>t</h1></div>",
        );
        // `:has(+ p)`: immediately-following sibling is a p.
        assert!(matches_id(&doc, "h", ":has(+ p)"));
        assert!(!matches_id(&doc, "lone", ":has(+ p)"));
        // `:has(~ span)`: some following sibling is a span.
        assert!(matches_id(&doc, "h", ":has(~ span)"));
        assert!(!matches_id(&doc, "lone", ":has(~ span)"));
    }

    // --- E39-M3 constraint-validation pseudos ---

    #[test]
    fn validity_required_empty_vs_filled() {
        let doc = parse(
            "<input id='empty' required>\
             <input id='filled' required value='x'>",
        );
        assert!(matches_id(&doc, "empty", ":invalid"));
        assert!(!matches_id(&doc, "empty", ":valid"));
        assert!(matches_id(&doc, "filled", ":valid"));
        assert!(!matches_id(&doc, "filled", ":invalid"));
    }

    #[test]
    fn validity_email_format() {
        let doc = parse(
            "<input id='bad' type='email' value='bad'>\
             <input id='good' type='email' value='a@b.com'>",
        );
        assert!(matches_id(&doc, "bad", ":invalid"));
        assert!(matches_id(&doc, "good", ":valid"));
    }

    #[test]
    fn validity_number_range() {
        let doc = parse(
            "<input id='over' type='number' min='1' max='10' value='20'>\
             <input id='ok' type='number' min='1' max='10' value='5'>",
        );
        assert!(matches_id(&doc, "over", ":out-of-range"));
        assert!(matches_id(&doc, "over", ":invalid"));
        assert!(matches_id(&doc, "ok", ":in-range"));
        assert!(matches_id(&doc, "ok", ":valid"));
        // No range constraint → neither in-range nor out-of-range.
        let nr = parse("<input id='n' type='number' value='5'>");
        assert!(!matches_id(&nr, "n", ":in-range"));
        assert!(!matches_id(&nr, "n", ":out-of-range"));
    }

    #[test]
    fn validity_optional_vs_required() {
        let doc = parse(
            "<input id='opt'>\
             <input id='req' required>",
        );
        assert!(matches_id(&doc, "opt", ":optional"));
        assert!(!matches_id(&doc, "opt", ":required"));
        assert!(!matches_id(&doc, "req", ":optional"));
        assert!(matches_id(&doc, "req", ":required"));
    }

    /// E154-M3
    #[test]
    fn a_custom_element_is_undefined_until_it_has_its_state() {
        let mut doc = parse("<x-a id='a'></x-a><b id='b' is='x-b'></b><p id='p'></p><font-face id='f'></font-face>");
        let defined = |doc: &Document| ["a", "b", "p", "f"].map(|id| matches_id(doc, id, ":defined"));
        assert_eq!(defined(&doc), [false, false, true, true]);
        let a = find_id(&doc, "a");
        let state = starfish_dom::CustomState { defined: true, form: true, states: vec!["On".into()], ..Default::default() };
        doc.update_control_state(a, |s| s.custom = Some(Box::new(state)));
        assert_eq!(defined(&doc), [true, false, true, true]);
        for (sel, hit) in [(":state(On)", true), (":state(on)", false), (":valid", true), (":enabled", true), (":not(:state(x))", true)] {
            assert_eq!(matches_id(&doc, "a", sel), hit, "{sel}");
        }
    }

    #[test]
    fn validity_non_candidate_matches_none() {
        let doc = parse("<div id='d'>x</div><input id='h' type='hidden'>");
        for p in [":valid", ":invalid", ":in-range", ":out-of-range", ":optional"] {
            assert!(!matches_id(&doc, "d", p), "div should not match {p}");
            assert!(!matches_id(&doc, "h", p), "hidden input should not match {p}");
        }
    }

    #[test]
    fn validity_textarea_text_content() {
        // `<textarea>` value is its text content; empty + required → invalid.
        let doc = parse(
            "<textarea id='empty' required></textarea>\
             <textarea id='filled' required>hi</textarea>",
        );
        assert!(matches_id(&doc, "empty", ":invalid"));
        assert!(matches_id(&doc, "filled", ":valid"));
    }
}
