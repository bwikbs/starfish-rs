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

use crate::{Document, NodeId, NodeKind};

/// What a control holds beyond its attributes. All default: the control
/// follows its attributes (and the element keeps no state).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Default)]
pub struct ControlState {
    /// `<input>` / `<textarea>`: the value once its dirty value flag is set
    /// (the user edited it or a script set `.value`). `None`: the default —
    /// the `value` attribute, a `<textarea>`'s text.
    pub value: Option<String>,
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
        let ty = self
            .get_attribute(id, "type")
            .unwrap_or("")
            .trim()
            .to_ascii_lowercase();
        Some(
            INPUT_TYPES
                .iter()
                .find(|&&t| t == ty)
                .copied()
                .unwrap_or("text"),
        )
    }

    /// The value of `<input>` / `<textarea>` `id`, what `.value` reads and the
    /// user sees: the dirty value, else the default (the `value` attribute; a
    /// `<textarea>`'s child text), an `<input>`'s sanitized for its type
    /// (`sanitize.rs`). Another element: its `value` attribute, or "".
    pub fn control_value(&self, id: NodeId) -> String {
        let dirty = self.control_state(id).and_then(|s| s.value.as_deref());
        match self.tag_name(id) {
            Some("textarea") => dirty.map_or_else(|| self.child_text(id), str::to_string),
            Some("input") => {
                let raw = dirty
                    .or_else(|| self.get_attribute(id, "value"))
                    .unwrap_or("");
                crate::sanitize::sanitize(self, id, raw).into_owned()
            }
            _ => self.get_attribute(id, "value").unwrap_or("").to_string(),
        }
    }

    /// Set the value of `<input>` / `<textarea>` `id` and its dirty value flag
    /// (a script's `.value =`, the user's typing).
    pub fn set_control_value(&mut self, id: NodeId, value: &str) {
        self.update_control_state(id, |s| s.value = Some(value.to_string()));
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

    /// `<input>` `id`'s `indeterminate` flag.
    pub fn indeterminate(&self, id: NodeId) -> bool {
        self.control_state(id).is_some_and(|s| s.indeterminate)
    }

    pub fn set_indeterminate(&mut self, id: NodeId, on: bool) {
        self.update_control_state(id, |s| s.indeterminate = on);
    }

    /// The reset algorithm of control `id` (a form's `reset()`): the dirty
    /// flags go, so it follows its attributes again.
    // shortcut: a `<select>`'s options are not reset here; E114-M2/M3 own the
    // per-element reset algorithms.
    pub fn reset_control(&mut self, id: NodeId) {
        self.update_control_state(id, |s| {
            s.value = None;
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
        checked: s.checked,
        ..Default::default()
    };
    Some(state)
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
}
