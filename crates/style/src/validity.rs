//! E196-M1: constraint validation (HTML §4.10.20): what `el.validity` says, and `:valid`,
//! `:invalid`, `:in-range` and `:out-of-range` match.

use std::cell::RefCell;
use std::collections::HashMap;

use starfish_dom::{Document, NodeId};

/// What is wrong with a control, by the names of `ValidityState`.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Validity {
    pub value_missing: bool,
    pub type_mismatch: bool,
    pub pattern_mismatch: bool,
    pub too_long: bool,
    pub too_short: bool,
    pub range_underflow: bool,
    pub range_overflow: bool,
    pub step_mismatch: bool,
    pub bad_input: bool,
    pub custom_error: bool,
}

impl Validity {
    pub fn is_valid(&self) -> bool {
        *self == Self::default()
    }
}

/// Whether `el` is a candidate for constraint validation (`willValidate`).
pub fn will_validate(doc: &Document, el: NodeId) -> bool {
    let kind = match doc.tag_name(el) {
        Some("textarea" | "select") => true,
        Some("input") => !matches!(doc.input_kind(el), Some("hidden" | "button" | "reset")),
        Some("button") => doc.button_kind(el) == Some("submit"),
        _ => doc.is_form_custom(el), // E154-M3
    };
    let up = || std::iter::successors(doc.parent(el), |&n| doc.parent(n));
    kind && !doc.form_disabled(el) && !read_only(doc, el) && !up().any(|n| doc.tag_name(n) == Some("datalist"))
}

fn read_only(doc: &Document, el: NodeId) -> bool {
    matches!(doc.tag_name(el), Some("input" | "textarea")) && doc.get_attribute(el, "readonly").is_some()
}

/// E136-M5: whether `el` is `required`, where that applies.
pub(crate) fn required(doc: &Document, el: NodeId) -> bool {
    let applies = match doc.input_kind(el) {
        Some(kind) => !matches!(kind, "hidden" | "range" | "color" | "submit" | "image" | "reset" | "button"),
        None => matches!(doc.tag_name(el), Some("select" | "textarea")),
    };
    applies && doc.get_attribute(el, "required").is_some()
}

fn value_missing(doc: &Document, el: NodeId, value: &str) -> bool {
    match (doc.tag_name(el), doc.input_kind(el)) {
        (_, Some("checkbox")) => required(doc, el) && !doc.checkedness(el),
        (_, Some("radio")) if doc.get_attribute(el, "name").is_none_or(str::is_empty) => false,
        (_, Some("radio")) => {
            let group = doc.radio_group(el);
            group.iter().any(|&r| required(doc, r)) && !group.iter().any(|&r| doc.checkedness(r))
        }
        _ if !required(doc, el) => false,
        (Some("select"), _) => {
            // The placeholder label option does not count.
            let first = doc.select_options(el).first().copied();
            let placeholder = first.filter(|&o| {
                !doc.select_is_list(el) && doc.parent(o) == Some(el) && doc.option_value(o).is_empty()
            });
            doc.selected_options(el).into_iter().all(|o| Some(o) == placeholder)
        }
        (_, Some("file")) => value.is_empty(),
        // The user has to be able to put it right.
        _ => value.is_empty() && !doc.form_disabled(el) && !read_only(doc, el),
    }
}

/// The spec's pattern of an e-mail address.
fn email_ok(v: &str) -> bool {
    let Some((local, domain)) = v.split_once('@') else { return false };
    let label = |l: &str| {
        (1..=63).contains(&l.len())
            && l.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
            && !l.starts_with('-')
            && !l.ends_with('-')
    };
    let atom = |b: u8| b.is_ascii_alphanumeric() || b".!#$%&'*+/=?^_`{|}~-".contains(&b);
    !local.is_empty() && local.bytes().all(atom) && domain.split('.').all(label)
}

/// Whether `v` is an absolute URL.
// shortcut: its scheme and, where it needs one, that there is a host without characters no
// host has; use the URL parser when that lets a wrong one through that matters.
fn url_ok(v: &str) -> bool {
    let Some((scheme, rest)) = v.split_once(':') else { return false };
    let named = scheme.starts_with(|c: char| c.is_ascii_alphabetic())
        && scheme.bytes().all(|b| b.is_ascii_alphanumeric() || b"+-.".contains(&b));
    let special = ["http", "https", "ws", "wss", "ftp"].iter().any(|s| scheme.eq_ignore_ascii_case(s));
    if !named || !special {
        return named;
    }
    let host = rest.trim_start_matches(['/', '\\']).split(['/', '\\', '?', '#']).next().unwrap_or("");
    let host = host.rsplit('@').next().unwrap_or("");
    !host.is_empty() && !host.starts_with(':') && !host.contains([' ', '<', '>', '^', '|'])
}

/// Whether all of `value` matches `pattern`; `true` for one that is no pattern.
// shortcut: no limit on how long it may take, so a page can hang itself, as it can with a
// script; stop it when the regex engine can be told to.
fn pattern_ok(pattern: &str, value: &str) -> bool {
    thread_local! {
        /// Selectors ask for each element again.
        static KEPT: RefCell<HashMap<String, Option<regress::Regex>>> = RefCell::default();
    }
    KEPT.with_borrow_mut(|kept| {
        if kept.len() > 64 {
            kept.clear();
        }
        let regex = kept.entry(pattern.to_string()).or_insert_with(|| {
            regress::Regex::with_flags(pattern, "v").ok()?; // as it is: `)(` is none
            regress::Regex::with_flags(&format!("^(?:{pattern})$"), "v").ok()
        });
        regex.as_ref().is_none_or(|r| r.find(value).is_some())
    })
}

/// What a step of 1 is worth, the default step and the step base of an input type.
fn step_of(kind: &str) -> Option<(f64, f64, f64)> {
    const DAY: f64 = 864e5;
    Some(match kind {
        "number" | "range" | "month" => (1.0, 1.0, 0.0),
        "date" => (DAY, 1.0, 0.0),
        "week" => (7.0 * DAY, 1.0, -3.0 * DAY),
        "time" | "datetime-local" => (1e3, 60.0, 0.0),
        _ => return None,
    })
}

/// The number `el` has and its limits; `None` where it has no number.
fn range(doc: &Document, el: NodeId, value: &str) -> Option<(f64, Option<f64>, Option<f64>)> {
    let kind = doc.input_kind(el)?;
    let slider = |n: f64| (kind == "range").then_some(n);
    let limit = |name| doc.get_attribute(el, name).and_then(|v| starfish_dom::input_number(kind, v));
    Some((starfish_dom::input_number(kind, value)?, limit("min").or(slider(0.0)), limit("max").or(slider(100.0))))
}

/// Whether the value is in the limits `el` has; `None`: it has none, or no number.
pub(crate) fn in_range(doc: &Document, el: NodeId) -> Option<bool> {
    let (n, min, max) = range(doc, el, &doc.api_value(el))?;
    (min.is_some() || max.is_some()).then(|| !under_over(doc, el, n, min, max).0 && !under_over(doc, el, n, min, max).1)
}

fn under_over(doc: &Document, el: NodeId, n: f64, min: Option<f64>, max: Option<f64>) -> (bool, bool) {
    let (under, over) = (min.is_some_and(|m| n < m), max.is_some_and(|m| n > m));
    // A time may go over midnight: from `min` on, or up to `max`.
    let over_midnight = doc.input_kind(el) == Some("time") && min.zip(max).is_some_and(|(a, b)| b < a);
    if over_midnight { (under && over, under && over) } else { (under, over) }
}

fn step_mismatch(doc: &Document, el: NodeId, kind: &str, n: f64) -> bool {
    let Some((scale, default, base)) = step_of(kind) else { return false };
    let attr = |name| doc.get_attribute(el, name);
    if attr("step").is_some_and(|s| s.eq_ignore_ascii_case("any")) {
        return false;
    }
    let number = |v| starfish_dom::input_number(kind, v);
    let step = attr("step").and_then(|s| starfish_dom::input_number("number", s)).filter(|&s| s > 0.0);
    let base = attr("min").and_then(number).or_else(|| attr("value").and_then(number)).unwrap_or(base);
    let steps = (n - base) / (step.unwrap_or(default) * scale);
    (steps - steps.round()).abs() > 1e-9_f64.max(steps.abs() * 4.0 * f64::EPSILON)
}

/// What is wrong with `el`, whether it is a candidate or not.
pub fn validity(doc: &Document, el: NodeId) -> Validity {
    let state = doc.control_state(el);
    let mut v = Validity { custom_error: state.is_some_and(|s| s.error), ..Default::default() };
    let kind = doc.input_kind(el);
    if kind.is_none() && !matches!(doc.tag_name(el), Some("textarea" | "select")) {
        return v;
    }
    let value = doc.api_value(el);
    v.value_missing = value_missing(doc, el, &value);
    v.bad_input = kind == Some("number") && value.is_empty() && !doc.control_value(el).is_empty();
    if value.is_empty() || doc.tag_name(el) == Some("select") {
        return v;
    }
    let several = kind == Some("email") && doc.get_attribute(el, "multiple").is_some();
    let each = |ok: &dyn Fn(&str) -> bool| if several { value.split(',').all(ok) } else { ok(&value) };
    v.type_mismatch = match kind {
        Some("email") => !each(&email_ok),
        Some("url") => !url_ok(&value),
        _ => false,
    };
    let line = matches!(kind, Some("text" | "search" | "url" | "tel" | "email" | "password"));
    if let Some(p) = doc.get_attribute(el, "pattern").filter(|_| line) {
        v.pattern_mismatch = !each(&|part| pattern_ok(p, part));
    }
    // Only what the user typed may be too long or short.
    if (line || kind.is_none()) && state.is_some_and(|s| s.typed) {
        let len = value.replace("\r\n", "\n").encode_utf16().count();
        let limit = |name| doc.get_attribute(el, name).and_then(|m| m.trim().parse::<usize>().ok());
        v.too_long = limit("maxlength").is_some_and(|m| len > m);
        v.too_short = limit("minlength").is_some_and(|m| len < m);
    }
    if let Some((n, min, max)) = range(doc, el, &value) {
        (v.range_underflow, v.range_overflow) = under_over(doc, el, n, min, max);
        v.step_mismatch = kind.is_some_and(|k| step_mismatch(doc, el, k, n));
    }
    v
}

/// E39-M3: whether `el` is a control that holds up its form.
pub(crate) fn invalid(doc: &Document, el: NodeId) -> bool {
    will_validate(doc, el)
        && match doc.custom_state(el) {
            Some(custom) => custom.invalid, // E154-M3
            None => !validity(doc, el).is_valid(),
        }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The flags of an `<input>` with these attributes.
    fn wrong(attrs: &str) -> String {
        let doc = starfish_html::parse(&format!("<input id=i {attrs}>"));
        let el = (0..doc.node_count()).map(NodeId::from_index).find(|&n| doc.tag_name(n) == Some("input")).unwrap();
        let v = validity(&doc, el);
        let all = [
            (v.value_missing, "missing"), (v.type_mismatch, "type"), (v.pattern_mismatch, "pattern"),
            (v.range_underflow, "under"), (v.range_overflow, "over"), (v.step_mismatch, "step"),
        ];
        all.iter().filter(|f| f.0).map(|f| f.1).collect::<Vec<_>>().join(" ")
    }

    #[test]
    fn what_is_wrong_with_a_value() {
        for (attrs, want) in [
            ("required", "missing"),
            ("required value=' '", ""),
            ("required readonly", ""),
            ("pattern='[0-9]{3}' value=123", ""),
            ("pattern='[0-9]{3}' value=1234", "pattern"),
            ("pattern='a|b' value=ab", "pattern"),
            ("pattern=')(' value=x", ""),
            ("pattern='' value=x", "pattern"),
            ("type=email value=a@b.c", ""),
            ("type=email value='a b@c'", "type"),
            ("type=email multiple value='a@b, c'", "type"),
            ("type=url value=https://a.b/c", ""),
            ("type=url value=a.b/c", "type"),
            ("type=number step=2 value=3", "step"),
            ("type=number step=0.1 value=0.3", ""),
            ("type=number min=1 step=2 value=3", ""),
            ("type=number min=7 value=5", "under"),
            ("type=date min=2020-01-01 value=2019-12-31", "under"),
            ("type=date step=2 value=1970-01-03", ""),
            ("type=month max=2020-01 value=2020-02", "over"),
            ("type=week value=2020-W10", ""),
            ("type=datetime-local max=2020-01-01T10:00 value=2020-01-01T10:01", "over"),
            ("type=time min=22:00 max=06:00 value=23:00", ""),
            ("type=time min=22:00 max=06:00 value=12:00", "under over"),
        ] {
            // (The attribute `value` is the step base where there is no `min`.)
            let attrs = attrs.replace("step=2 value=3", "step=2 min=0 value=3");
            assert_eq!(wrong(&attrs), want, "{attrs}");
        }
    }
}
