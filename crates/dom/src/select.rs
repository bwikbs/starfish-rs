//! E114-M1: the selectedness of `<option>`s and what a `<select>` has
//! selected (HTML §4.10.7, §4.10.10), for every reader: layout's closed
//! drop-down, the popup, form submission, `FormData`, `:checked`, the
//! accessibility tree and the script IDL (`select.js`).
// shortcut: these keep the engine's earlier rules — every `<option>` in the
// select is in its list (layout's rows take only its children and those of
// its `<optgroup>`s), a single-select shows its first selected option (else
// its first option), and nothing runs when options are inserted or removed;
// E114-M2 brings the list of options and the selectedness setting algorithm
// of the spec.

use crate::{Document, NodeId, NodeKind};

impl Document {
    /// The `<select>` `option` is in the list of options of, if any: the
    /// nearest around it.
    pub fn option_select(&self, option: NodeId) -> Option<NodeId> {
        std::iter::successors(self.parent(option), |&n| self.parent(n))
            .find(|&n| self.tag_name(n) == Some("select"))
    }

    /// The list of options of `<select>` `select`, in tree order: every
    /// `<option>` in it.
    pub fn select_options(&self, select: NodeId) -> Vec<NodeId> {
        let mut all = self.subtree(select);
        all.retain(|&n| n != select && self.tag_name(n) == Some("option"));
        all
    }

    /// Whether `select` shows a list box (`multiple`, or `size` above 1)
    /// rather than a drop-down.
    pub fn select_is_list(&self, select: NodeId) -> bool {
        self.get_attribute(select, "multiple").is_some()
            || self
                .get_attribute(select, "size")
                .and_then(|s| s.trim().parse::<i64>().ok())
                .is_some_and(|n| n > 1)
    }

    /// An option's own selectedness: what a script, the user or its select
    /// set, else its `selected` attribute.
    fn own_selectedness(&self, option: NodeId) -> bool {
        match self.control_state(option).and_then(|s| s.selected) {
            Some(on) => on,
            None => self.get_attribute(option, "selected").is_some(),
        }
    }

    /// The selected options of `<select>` `select`, in tree order (what it
    /// submits and shows).
    pub fn selected_options(&self, select: NodeId) -> Vec<NodeId> {
        let options = self.select_options(select);
        let mut picked: Vec<NodeId> = options
            .iter()
            .copied()
            .filter(|&o| self.own_selectedness(o))
            .collect();
        if self.get_attribute(select, "multiple").is_none() {
            picked.truncate(1);
        }
        if picked.is_empty() && !self.select_is_list(select) {
            picked.extend(options.first());
        }
        picked
    }

    /// Whether `<option>` `option` is selected (`option.selected`, `:checked`).
    pub fn selectedness(&self, option: NodeId) -> bool {
        match self.option_select(option) {
            Some(s) => self.selected_options(s).contains(&option),
            None => self.own_selectedness(option),
        }
    }

    /// Set the selectedness of `option` and its dirtiness (a script's
    /// `option.selected =`, a pick in the popup). Selecting an option of a
    /// select without `multiple` deselects the others.
    pub fn set_selectedness(&mut self, option: NodeId, on: bool) {
        let select = self.option_select(option);
        if let Some(s) = select.filter(|&s| on && self.get_attribute(s, "multiple").is_none()) {
            for o in self.select_options(s) {
                if o != option && self.own_selectedness(o) {
                    self.update_control_state(o, |st| st.selected = Some(false));
                }
            }
        }
        self.update_control_state(option, |st| {
            st.selected = Some(on);
            st.dirty_selected = true;
        });
    }

    /// The value of `<option>` `option`: its `value` attribute, else its
    /// text with white space stripped and collapsed.
    pub fn option_value(&self, option: NodeId) -> String {
        match self.get_attribute(option, "value") {
            Some(v) => v.to_string(),
            None => self.option_text(option),
        }
    }

    /// The text of `<option>` `option` (`option.text`): its descendant text
    /// outside `<script>`, white space stripped and collapsed.
    pub fn option_text(&self, option: NodeId) -> String {
        let mut s = String::new();
        let mut stack = vec![option];
        while let Some(n) = stack.pop() {
            match self.kind(n) {
                NodeKind::Text(t) => s.push_str(t),
                NodeKind::Element(e) if n == option || e.name != "script" => {
                    stack.extend(self.children(n).into_iter().rev());
                }
                _ => {}
            }
        }
        s.split_ascii_whitespace().collect::<Vec<_>>().join(" ")
    }

    /// The value of `<select>` `select`: that of its first selected option,
    /// or "".
    pub fn select_value(&self, select: NodeId) -> String {
        self.selected_options(select)
            .first()
            .map_or_else(String::new, |&o| self.option_value(o))
    }
}

#[cfg(test)]
mod e114_tests {
    use crate::Document;

    fn select(doc: &mut Document, options: &[Option<&str>]) -> (crate::NodeId, Vec<crate::NodeId>) {
        let s = doc.create_element("select");
        doc.append_child(doc.root(), s);
        let ids = options
            .iter()
            .map(|sel| {
                let o = doc.create_element("option");
                if let Some(v) = sel {
                    doc.set_attribute(o, "selected", v);
                }
                doc.append_child(s, o);
                o
            })
            .collect();
        (s, ids)
    }

    #[test]
    fn a_pick_does_not_touch_the_attributes() {
        let mut doc = Document::new();
        let (s, o) = select(&mut doc, &[None, Some(""), None]);
        assert_eq!(doc.selected_options(s), [o[1]]);
        doc.set_selectedness(o[2], true);
        assert_eq!(doc.selected_options(s), [o[2]]);
        assert!(!doc.selectedness(o[1]) && doc.selectedness(o[2]));
        assert_eq!(
            doc.get_attribute(o[1], "selected"),
            Some(""),
            "defaultSelected stays"
        );
        assert_eq!(doc.get_attribute(o[2], "selected"), None);
    }

    #[test]
    fn a_drop_down_falls_back_to_its_first_option() {
        let mut doc = Document::new();
        let (s, o) = select(&mut doc, &[None, None]);
        assert_eq!(doc.selected_options(s), [o[0]]);
        doc.set_attribute(s, "multiple", "");
        assert_eq!(doc.selected_options(s), []);
    }

    #[test]
    fn option_text_collapses_white_space() {
        let mut doc = Document::new();
        let (s, o) = select(&mut doc, &[None]);
        let t = doc.create_text("  a \n b ");
        doc.append_child(o[0], t);
        assert_eq!(doc.option_value(o[0]), "a b");
        assert_eq!(doc.select_value(s), "a b");
        doc.set_attribute(o[0], "value", " v ");
        assert_eq!(doc.select_value(s), " v ");
    }
}
