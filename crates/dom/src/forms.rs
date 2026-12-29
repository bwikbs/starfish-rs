//! E114-M1: the state of a form control apart from its attributes (HTML
//! §4.10.5.4 value modes, §4.10.6 checkedness, §4.10.10 selectedness). It is
//! kept on the element ([`Element::state`]), so it is part of the node:
//! `changed_since` / `copy_from` (E103) see it change and a copy of the
//! document carries it. Nothing serializes it.
//!
//! Every reader — layout, paint, `:checked`, form submission, `FormData`,
//! the accessibility tree, scripts — asks the functions here (and those of
//! `select.rs`), never the `value` / `checked` / `selected` attributes,
//! which are only the defaults.
//!
//! [`Element::state`]: crate::Element::state

use crate::sanitize::parse_float;
use crate::{Document, NodeId, NodeKind};

/// What a control holds beyond its attributes. All default: the control
/// follows its attributes (and the element keeps no state).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Default)]
pub struct ControlState {
    /// `<input>` / `<textarea>`: the value once its dirty value flag is set
    /// (the user edited it or a script set `.value`). `None`: the default —
    /// the `value` attribute, a `<textarea>`'s text.
    pub value: Option<String>,
    /// E196-M1: it was the user who changed `value` last.
    pub typed: bool,
    /// E196-M1: `setCustomValidity()` gave it a message.
    pub error: bool,
    /// checkbox / radio: the checkedness once its dirty checkedness flag is
    /// set. `None`: the `checked` attribute.
    pub checked: Option<bool>,
    /// `<option>`: its selectedness when it is not what the `selected`
    /// attribute says (a script, the user or its select changed it).
    /// `None`: the attribute.
    pub selected: Option<bool>,
    /// `<option>`: its dirtiness — a change of the `selected` attribute no
    /// longer sets its selectedness.
    pub dirty_selected: bool,
    /// `<input>`: its `indeterminate` IDL flag (`:indeterminate`).
    pub indeterminate: bool,
    /// What a custom element with a definition says of itself.
    pub custom: Option<Box<CustomState>>,
}

/// E154-M3: what a custom element says of itself through its `ElementInternals`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Default)]
pub struct CustomState {
    /// Its constructor has run.
    pub defined: bool,
    /// Its class is form-associated: it belongs to a form, as a control does.
    pub form: bool,
    /// Its submission value; without a name: the one of its `name`. `None` is a file.
    pub entries: Vec<(Option<String>, Option<String>)>,
    /// What `:state()` matches.
    pub states: Vec<String>,
    /// It is a candidate for validation that `setValidity()` gave a flag.
    pub invalid: bool,
}

impl Document {
    /// The state of element `id`; `None` when it follows its attributes.
    pub fn control_state(&self, id: NodeId) -> Option<&ControlState> {
        match &self.node(id).kind {
            NodeKind::Element(e) => e.state.as_deref(),
            _ => None,
        }
    }

    /// Change the state of element `id` (made on first use, dropped when it is
    /// back to the default). Bumps the mutation version when it changed; no
    /// mutation record (it is not an attribute). A no-op on a non-element.
    pub fn update_control_state(&mut self, id: NodeId, f: impl FnOnce(&mut ControlState)) {
        let NodeKind::Element(e) = &mut self.node_mut(id).kind else {
            return;
        };
        let mut s = e.state.take().map(|b| *b).unwrap_or_default();
        let before = s.clone();
        f(&mut s);
        let changed = s != before;
        e.state = (s != ControlState::default()).then(|| Box::new(s));
        if changed {
            self.mutation_version += 1;
        }
    }

    /// The `type` of `<input>` `id` as its state reads it: lowercased, `text`
    /// when missing or unknown. `None` when `id` is not an `<input>`.
    pub fn input_kind(&self, id: NodeId) -> Option<&'static str> {
        if self.tag_name(id) != Some("input") {
            return None;
        }
        Some(kind_of(self.get_attribute(id, "type")))
    }

    /// E154-M4: what `<button>` `id` does: `submit` unless it says another thing, or has a
    /// command and does not say. `None` when `id` is not a `<button>`.
    pub fn button_kind(&self, id: NodeId) -> Option<&'static str> {
        if self.tag_name(id) != Some("button") {
            return None;
        }
        let kind = self.get_attribute(id, "type").unwrap_or("").to_ascii_lowercase();
        let commands = || ["command", "commandfor"].iter().any(|a| self.get_attribute(id, a).is_some());
        Some(match &*kind {
            "reset" => "reset",
            "button" => "button",
            "submit" => "submit",
            _ if commands() => "button",
            _ => "submit",
        })
    }

    /// E143-M1: whether `id` shows the image its `src` names: an `<img>`, an
    /// `<input type=image>`.
    pub fn is_image(&self, id: NodeId) -> bool {
        self.tag_name(id) == Some("img") || self.input_kind(id) == Some("image")
    }

    /// E114-M3: the value mode of `<input>` `id` (HTML §4.10.5.4): `"value"`,
    /// `"default"`, `"default/on"` or `"filename"`. `None` off an `<input>`.
    pub fn value_mode(&self, id: NodeId) -> Option<&'static str> {
        self.input_kind(id).map(mode_of)
    }

    /// E114-M3: the `type` attribute of `id` is about to become `new` (`None`:
    /// removed). An `<input>` leaving the value mode "value" writes its dirty
    /// value to the `value` attribute (as Chrome, only a dirty one: the
    /// spec's "the value is not empty" would rewrite a parsed attribute) and
    /// drops it; one staying in it keeps its value as its old type sanitized
    /// it, sanitized again by the new one. Entering "value" needs nothing: no
    /// dirty value is kept outside it.
    pub(crate) fn input_type_changing(&mut self, id: NodeId, new: Option<&str>) {
        let Some(old) = self.input_kind(id) else {
            return;
        };
        let new = kind_of(new);
        let dirty = self.control_state(id).is_some_and(|s| s.value.is_some());
        if old == new || mode_of(old) != "value" || !dirty {
            return;
        }
        let value = self.control_value(id);
        let value = crate::sanitize::sanitize(self, id, old, &value).into_owned();
        if mode_of(new) == "value" {
            let value = crate::sanitize::sanitize(self, id, new, &value).into_owned();
            self.set_control_value(id, &value);
            return;
        }
        if !value.is_empty() {
            self.set_attribute(id, "value", &value);
        }
        self.update_control_state(id, |s| s.value = None);
    }

    /// The value of `<input>` / `<textarea>` `id`, what `.value` reads and the
    /// user sees: the dirty value, else the default (the `value` attribute; a
    /// `<textarea>`'s child text), an `<input>`'s sanitized for its type
    /// (`sanitize.rs`). Another element: its `value` attribute, or "".
    pub fn control_value(&self, id: NodeId) -> String {
        let dirty = self.control_state(id).and_then(|s| s.value.as_deref());
        match (self.tag_name(id), dirty) {
            (Some("textarea" | "input"), Some(v)) => v.to_string(),
            (Some("textarea"), None) => self.child_text(id),
            (Some("input"), None) => {
                let raw = self.get_attribute(id, "value").unwrap_or("");
                let kind = self.input_kind(id).unwrap_or("text");
                crate::sanitize::sanitize(self, id, kind, raw).into_owned()
            }
            _ => self.get_attribute(id, "value").unwrap_or("").to_string(),
        }
    }

    /// E114-M3: a script's `.value =`: [`Document::set_control_value`] with
    /// the value an `<input>`'s type sanitizes it to.
    pub fn set_sanitized_value(&mut self, id: NodeId, value: &str) {
        let value = match self.input_kind(id) {
            Some(kind) => crate::sanitize::sanitize(self, id, kind, value).into_owned(),
            None => value.to_string(),
        };
        self.set_control_value(id, &value);
        self.update_control_state(id, |s| s.typed = false);
    }

    /// E196-M1: the user typed `value`.
    pub fn type_value(&mut self, id: NodeId, value: &str) {
        self.set_control_value(id, value);
        self.update_control_state(id, |s| s.typed = true);
    }

    /// E196-M1: what `.value` reads: [`Document::control_value`], which the user sees, without
    /// what they typed that is no value of the type.
    pub fn api_value(&self, id: NodeId) -> String {
        let value = match self.tag_name(id) {
            Some("select") => return self.select_value(id),
            _ => self.control_value(id),
        };
        match self.input_kind(id) {
            Some("number") if value.ends_with('.') => {
                let whole = &value[..value.len() - 1];
                crate::sanitize::sanitize(self, id, "number", whole).into_owned()
            }
            Some(kind @ ("number" | "email" | "url")) => crate::sanitize::sanitize(self, id, kind, &value).into_owned(),
            _ => value,
        }
    }

    /// Set the value of `<input>` / `<textarea>` `id` and its dirty value flag
    /// (a script's `.value =`, the user's typing).
    pub fn set_control_value(&mut self, id: NodeId, value: &str) {
        self.update_control_state(id, |s| s.value = Some(value.to_string()));
    }

    /// E178-M1: the value of `<input type=range>` `id` when its thumb is at `at` of its way
    /// (0 to 1).
    pub fn range_at(&self, id: NodeId, at: f64) -> String {
        let (min, max) = self.range_ends(id);
        let value = (min + (max - min) * at).to_string();
        crate::sanitize::sanitize(self, id, "range", &value).into_owned()
    }

    /// The least and the greatest value of a slider.
    fn range_ends(&self, id: NodeId) -> (f64, f64) {
        let attr = |name| self.get_attribute(id, name).and_then(parse_float);
        let min = attr("min").unwrap_or(0.0);
        (min, attr("max").unwrap_or(100.0).max(min))
    }

    /// E178-M1: the value of the slider `id` after the key `key` (as `KeyboardEvent.key`);
    /// `None` when the key is not for it.
    pub fn range_after(&self, id: NodeId, key: &str) -> Option<String> {
        let (min, max) = self.range_ends(id);
        let step = match self.get_attribute(id, "step") {
            Some(s) if s.trim().eq_ignore_ascii_case("any") => (max - min) / 100.0,
            s => s.and_then(parse_float).filter(|&s| s > 0.0).unwrap_or(1.0),
        };
        let page = ((max - min) / 10.0).max(step);
        let now = parse_float(&self.control_value(id)).unwrap_or(min);
        let to = match key {
            "ArrowUp" | "ArrowRight" => now + step,
            "ArrowDown" | "ArrowLeft" => now - step,
            "PageUp" => now + page,
            "PageDown" => now - page,
            "Home" => min,
            "End" => max,
            _ => return None,
        };
        Some(crate::sanitize::sanitize(self, id, "range", &to.to_string()).into_owned())
    }

    /// Whether checkbox / radio `id` is checked: its dirty checkedness, else
    /// the `checked` attribute.
    pub fn checkedness(&self, id: NodeId) -> bool {
        match self.control_state(id).and_then(|s| s.checked) {
            Some(on) => on,
            None => self.get_attribute(id, "checked").is_some(),
        }
    }

    /// Set the checkedness of `id` and its dirty checkedness flag. Checking a
    /// radio unchecks the rest of its group.
    pub fn set_checkedness(&mut self, id: NodeId, on: bool) {
        if on && self.input_kind(id) == Some("radio") {
            for n in self.radio_group(id) {
                if n != id && self.checkedness(n) {
                    self.update_control_state(n, |s| s.checked = Some(false));
                }
            }
        }
        self.update_control_state(id, |s| s.checked = Some(on));
    }

    /// The radio group of radio `id` (HTML §4.10.5.1.18), itself included, in
    /// tree order: the radios of the same tree and form owner with the same
    /// non-empty name. Just `[id]` when it has no name.
    pub fn radio_group(&self, id: NodeId) -> Vec<NodeId> {
        let name = self.get_attribute(id, "name").filter(|n| !n.is_empty());
        let Some(name) = name else {
            return vec![id];
        };
        let top = std::iter::successors(Some(id), |&n| self.parent(n))
            .last()
            .unwrap_or(id);
        let owner = self.form_owner(id);
        let mut group = self.subtree(top);
        group.retain(|&n| {
            n == id
                || self.input_kind(n) == Some("radio")
                    && self.get_attribute(n, "name") == Some(name)
                    && self.form_owner(n) == owner
        });
        group
    }

    /// E154-M3: what custom element `id` said of itself; `None` without a definition.
    pub fn custom_state(&self, id: NodeId) -> Option<&CustomState> {
        self.control_state(id)?.custom.as_deref()
    }

    /// E154-M3: whether `id` is a custom element that belongs to forms.
    pub fn is_form_custom(&self, id: NodeId) -> bool {
        self.custom_state(id).is_some_and(|c| c.form)
    }

    /// `<input>` `id`'s `indeterminate` flag.
    pub fn indeterminate(&self, id: NodeId) -> bool {
        self.control_state(id).is_some_and(|s| s.indeterminate)
    }

    pub fn set_indeterminate(&mut self, id: NodeId, on: bool) {
        self.update_control_state(id, |s| s.indeterminate = on);
    }

    /// The reset algorithm of control `id` (a form's `reset()`): the dirty
    /// flags go, so it follows its attributes again. E114-M3: a `<select>`
    /// resets its options.
    pub fn reset_control(&mut self, id: NodeId) {
        if self.tag_name(id) == Some("select") {
            return self.reset_select(id); // E114-M5
        }
        self.update_control_state(id, |s| {
            s.value = None;
            s.typed = false;
            s.checked = None;
            s.selected = None;
            s.dirty_selected = false;
        });
    }

    /// The concatenated data of `id`'s `Text` children ("child text content").
    pub(crate) fn child_text(&self, id: NodeId) -> String {
        let mut s = String::new();
        for c in self.children(id) {
            if let NodeKind::Text(t) = self.kind(c) {
                s.push_str(t);
            }
        }
        s
    }
}

/// The cloning steps of an `<input>` / `<textarea>`: the state of `from` (in
/// `src`) a copy of it gets — the value and the checkedness with their dirty
/// flags. `None`: the copy follows its attributes.
pub(crate) fn cloned_state(src: &Document, from: NodeId) -> Option<ControlState> {
    if !matches!(src.tag_name(from), Some("input" | "textarea")) {
        return None;
    }
    let s = src.control_state(from)?;
    let state = ControlState {
        value: s.value.clone(),
        typed: s.typed,
        checked: s.checked,
        ..Default::default()
    };
    Some(state)
}

/// The `type` keyword `ty` stands for: lowercased, `text` when missing or
/// unknown.
fn kind_of(ty: Option<&str>) -> &'static str {
    let ty = ty.unwrap_or("").trim().to_ascii_lowercase();
    INPUT_TYPES
        .iter()
        .find(|&&t| t == ty)
        .copied()
        .unwrap_or("text")
}

/// E114-M3: the value mode of input type `kind`.
fn mode_of(kind: &str) -> &'static str {
    match kind {
        "hidden" | "submit" | "image" | "reset" | "button" => "default",
        "checkbox" | "radio" => "default/on",
        "file" => "filename",
        _ => "value",
    }
}

/// The `type` keywords of `<input>` (HTML §4.10.5).
const INPUT_TYPES: &[&str] = &[
    "hidden",
    "text",
    "search",
    "tel",
    "url",
    "email",
    "password",
    "date",
    "month",
    "week",
    "time",
    "datetime-local",
    "number",
    "range",
    "color",
    "checkbox",
    "radio",
    "file",
    "submit",
    "image",
    "reset",
    "button",
];

#[cfg(test)]
mod e114_tests {
    use crate::Document;

    fn input(doc: &mut Document, attrs: &[(&str, &str)]) -> crate::NodeId {
        let i = doc.create_element("input");
        for (k, v) in attrs {
            doc.set_attribute(i, k, v);
        }
        doc.append_child(doc.root(), i);
        i
    }

    #[test]
    fn a_select_resets_to_its_selected_attributes() {
        // E114-M5: `reset_control` on a select runs its reset algorithm.
        let mut doc = Document::new();
        let s = doc.create_element("select");
        doc.append_child(doc.root(), s);
        let (a, b) = (doc.create_element("option"), doc.create_element("option"));
        doc.set_attribute(b, "selected", "");
        doc.append_child(s, a);
        doc.append_child(s, b);
        doc.set_selectedness(a, true);
        assert_eq!(doc.selected_options(s), [a]);
        doc.reset_control(s);
        assert_eq!(doc.selected_options(s), [b]);
    }

    #[test]
    fn the_dirty_value_hides_the_attribute() {
        let mut doc = Document::new();
        let i = input(&mut doc, &[("value", "a")]);
        assert_eq!(doc.control_value(i), "a");
        assert!(doc.control_state(i).is_none());
        let v = doc.mutation_version();
        doc.set_control_value(i, "typed");
        assert!(doc.mutation_version() > v);
        doc.set_attribute(i, "value", "b");
        assert_eq!(doc.control_value(i), "typed");
        assert_eq!(doc.get_attribute(i, "value"), Some("b"));
        doc.reset_control(i);
        assert_eq!(doc.control_value(i), "b");
        assert!(
            doc.control_state(i).is_none(),
            "back to the default: no state kept"
        );
    }

    #[test]
    fn a_textarea_defaults_to_its_text() {
        let mut doc = Document::new();
        let t = doc.create_element("textarea");
        let text = doc.create_text("hi");
        doc.append_child(t, text);
        assert_eq!(doc.control_value(t), "hi");
        doc.set_control_value(t, "x");
        assert_eq!(doc.control_value(t), "x");
        assert_eq!(doc.child_text(t), "hi");
    }

    #[test]
    fn checking_a_radio_unchecks_its_group() {
        let mut doc = Document::new();
        let a = input(
            &mut doc,
            &[("type", "radio"), ("name", "g"), ("checked", "")],
        );
        let b = input(&mut doc, &[("type", "RADIO"), ("name", "g")]);
        let other = input(
            &mut doc,
            &[("type", "radio"), ("name", "h"), ("checked", "")],
        );
        assert_eq!(doc.radio_group(a), [a, b]);
        let before = doc.clone();
        doc.set_checkedness(b, true);
        assert!(!doc.checkedness(a) && doc.checkedness(b) && doc.checkedness(other));
        assert_eq!(
            doc.get_attribute(a, "checked"),
            Some(""),
            "the attribute stays"
        );
        // The state is in the node: the incremental frames see it change.
        assert_eq!(doc.changed_since(&before), [a, b]);
    }

    #[test]
    fn a_clone_keeps_the_value_and_checkedness() {
        let mut doc = Document::new();
        let i = input(&mut doc, &[("type", "checkbox")]);
        doc.set_checkedness(i, true);
        doc.set_indeterminate(i, true);
        doc.set_control_value(i, "v");
        let c = doc.clone_node_deep(i);
        assert!(doc.checkedness(c) && !doc.indeterminate(c));
        assert_eq!(
            doc.control_state(c).and_then(|s| s.value.as_deref()),
            Some("v")
        );
        let mut other = Document::new();
        let imported = other.import_subtree(&doc, i);
        assert!(other.checkedness(imported));
        // An option has no cloning steps.
        let o = doc.create_element("option");
        doc.set_selectedness(o, true);
        let oc = doc.clone_node_shallow(o);
        assert!(doc.control_state(oc).is_none());
    }

    #[test]
    fn input_kind_reads_like_the_type_idl() {
        let mut doc = Document::new();
        let i = input(&mut doc, &[("type", " Number ")]);
        assert_eq!(doc.input_kind(i), Some("number"));
        doc.set_attribute(i, "type", "bogus");
        assert_eq!(doc.input_kind(i), Some("text"));
        assert_eq!(doc.input_kind(doc.root()), None);
    }

    #[test]
    fn the_default_is_sanitized_the_typing_kept() {
        let mut doc = Document::new();
        let i = input(&mut doc, &[("type", "number"), ("value", "1e")]);
        assert_eq!(doc.control_value(i), "");
        doc.set_control_value(i, "1e");
        assert_eq!(doc.control_value(i), "1e", "the user's typing, as typed");
        doc.set_sanitized_value(i, "1e");
        assert_eq!(doc.control_value(i), "");
    }

    #[test]
    fn value_modes() {
        let mut doc = Document::new();
        let cases = [
            ("text", "value"),
            ("range", "value"),
            ("hidden", "default"),
            ("reset", "default"),
            ("radio", "default/on"),
            ("file", "filename"),
        ];
        for (ty, mode) in cases {
            let i = input(&mut doc, &[("type", ty)]);
            assert_eq!(doc.value_mode(i), Some(mode), "{ty}");
        }
        assert_eq!(doc.value_mode(doc.root()), None);
    }

    #[test]
    fn a_type_change_moves_the_dirty_value() {
        let mut doc = Document::new();
        // Out of "value": the dirty value goes to the attribute.
        let i = input(&mut doc, &[("value", "a")]);
        doc.set_control_value(i, "v");
        doc.set_attribute(i, "type", "checkbox");
        assert_eq!(doc.get_attribute(i, "value"), Some("v"));
        assert!(doc.control_state(i).is_none());
        // Back in: the attribute's, with no dirty flag.
        doc.set_attribute(i, "type", "text");
        assert_eq!(doc.control_value(i), "v");
        doc.set_attribute(i, "value", "w");
        assert_eq!(doc.control_value(i), "w");
        // Staying in "value": sanitized by the old type, then the new one.
        let n = input(&mut doc, &[("type", "number")]);
        doc.set_control_value(n, "abc");
        doc.remove_attribute(n, "type");
        assert_eq!(doc.control_value(n), "");
        let t = input(&mut doc, &[]);
        doc.set_control_value(t, "a\nb");
        doc.set_attribute(t, "type", "hidden");
        assert_eq!(doc.get_attribute(t, "value"), Some("ab"));
        // A parsed value attribute is never rewritten (no dirty value).
        let p = input(&mut doc, &[("value", "a\nb"), ("type", "hidden")]);
        assert_eq!(doc.get_attribute(p, "value"), Some("a\nb"));
    }

    #[test]
    fn reset_puts_a_select_back() {
        let mut doc = Document::new();
        let s = doc.create_element("select");
        let a = doc.create_element("option");
        let b = doc.create_element("option");
        doc.set_attribute(b, "selected", "");
        doc.append_child(s, a);
        doc.append_child(s, b);
        doc.set_selectedness(a, true);
        assert_eq!(doc.selected_options(s), [a]);
        doc.reset_control(s);
        assert_eq!(doc.selected_options(s), [b]);
        assert!(doc.control_state(a).is_none() && doc.control_state(b).is_none());
    }
}
