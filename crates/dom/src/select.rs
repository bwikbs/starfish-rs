//! E114-M1: the selectedness of `<option>`s and what a `<select>` has
//! selected (HTML §4.10.7, §4.10.10), for every reader: layout's closed
//! drop-down, the popup, form submission, `FormData`, `:checked`, the
//! accessibility tree and the script IDL (`options.js`).
//!
//! E114-M2: the selectedness is kept on each option (`ControlState::selected`,
//! `None` while it is its `selected` attribute) and kept right when it
//! changes — the selectedness setting algorithm and "ask for a reset" run
//! when options are inserted or removed (`lib.rs` calls the hooks below),
//! when the `selected` attribute of an option that is not dirty changes, and
//! when `multiple` / `size` change — so a reader looks at one option only.
// shortcut: the element and attribute namespaces are the script's side tables
// (`js/src/dom/interfaces.rs`), so here an `option` / `select` is one by its
// name and a namespaced `selected` / `value` attribute counts; move them here
// if a page builds selects with `createElementNS`.

use crate::{Document, NodeId, NodeKind};

impl Document {
    /// The `<select>` `option` is in the list of options of, if any (its
    /// "nearest ancestor select"): no `<datalist>`, `<hr>`, `<option>` or
    /// second `<optgroup>` between them.
    pub fn option_select(&self, option: NodeId) -> Option<NodeId> {
        let mut group = false;
        for n in std::iter::successors(self.parent(option), |&n| self.parent(n)) {
            match self.tag_name(n) {
                Some("select") => return Some(n),
                Some("datalist" | "hr" | "option") => return None,
                Some("optgroup") if group => return None,
                Some("optgroup") => group = true,
                _ => {}
            }
        }
        None
    }

    /// The list of options of `<select>` `select`, in tree order: the
    /// `<option>`s whose nearest ancestor select it is (`option_select`).
    pub fn select_options(&self, select: NodeId) -> Vec<NodeId> {
        fn walk(doc: &Document, n: NodeId, group: bool, out: &mut Vec<NodeId>) {
            for c in doc.children(n) {
                match doc.tag_name(c) {
                    Some("option") => out.push(c),
                    None | Some("select" | "datalist" | "hr") => {}
                    Some("optgroup") if group => {}
                    Some(t) => walk(doc, c, group || t == "optgroup", out),
                }
            }
        }
        let mut out = Vec::new();
        walk(self, select, false, &mut out);
        out
    }

    /// E114-M5: whether an option of `select`'s list of options is selected,
    /// walking the tree only until one is (the walk of `select_options`).
    fn has_selected_option(&self, select: NodeId) -> bool {
        fn walk(doc: &Document, n: NodeId, group: bool) -> bool {
            let mut c = doc.first_child(n);
            while let Some(k) = c {
                let found = match doc.tag_name(k) {
                    Some("option") => doc.selectedness(k),
                    None | Some("select" | "datalist" | "hr") => false,
                    Some("optgroup") if group => false,
                    Some(t) => walk(doc, k, group || t == "optgroup"),
                };
                if found {
                    return true;
                }
                c = doc.next_sibling(k);
            }
            false
        }
        walk(self, select, false)
    }

    /// The display size of `select`: its `size` as a non-negative integer,
    /// else 4 with `multiple` and 1 without.
    // E114-M2: `size=0` counts as absent, as in Chrome (the spec makes it 0).
    pub fn select_display_size(&self, select: NodeId) -> u32 {
        let size = self.get_attribute(select, "size").and_then(|s| {
            let s = s.trim_start_matches(['\t', '\n', '\x0c', '\r', ' ']);
            let end = s.find(|c: char| !c.is_ascii_digit()).unwrap_or(s.len());
            s[..end].parse::<u32>().ok().filter(|&n| n > 0)
        });
        size.unwrap_or(if self.multiple(select) { 4 } else { 1 })
    }

    fn multiple(&self, select: NodeId) -> bool {
        self.get_attribute(select, "multiple").is_some()
    }

    /// Whether `select` shows a list box (`multiple`, or a display size above
    /// 1) rather than a drop-down.
    pub fn select_is_list(&self, select: NodeId) -> bool {
        self.multiple(select) || self.select_display_size(select) > 1
    }

    /// The selected options of `<select>` `select`, in tree order (what it
    /// submits and shows).
    pub fn selected_options(&self, select: NodeId) -> Vec<NodeId> {
        let mut options = self.select_options(select);
        options.retain(|&o| self.selectedness(o));
        options
    }

    /// Whether `<option>` `option` is selected (`option.selected`, `:checked`):
    /// what a script, the user or its select set, else its `selected`
    /// attribute.
    pub fn selectedness(&self, option: NodeId) -> bool {
        match self.control_state(option).and_then(|s| s.selected) {
            Some(on) => on,
            None => self.get_attribute(option, "selected").is_some(),
        }
    }

    /// Set the selectedness of `option` and its dirtiness, then it asks for a
    /// reset (a script's `option.selected =`, a pick in the popup).
    pub fn set_selectedness(&mut self, option: NodeId, on: bool) {
        self.update_control_state(option, |st| {
            st.selected = Some(on);
            st.dirty_selected = true;
        });
        self.ask_for_reset(option);
    }

    /// Select `option` alone in `select` (`None`: none), the way the
    /// `selectedIndex` and `value` setters do: every other option deselected,
    /// `option` selected and dirty. The selectedness setting algorithm does
    /// not run, so a drop-down can be left with none.
    pub fn select_only(&mut self, select: NodeId, option: Option<NodeId>) {
        for o in self.select_options(select) {
            if Some(o) != option {
                self.set_own_selectedness(o, false);
            }
        }
        if let Some(o) = option {
            self.update_control_state(o, |st| {
                st.selected = Some(true);
                st.dirty_selected = true;
            });
        }
    }

    /// The reset algorithm of `<select>` `select` (a form's `reset()`): each
    /// option back to its `selected` attribute and not dirty, then the
    /// selectedness setting algorithm.
    pub fn reset_select(&mut self, select: NodeId) {
        for o in self.select_options(select) {
            self.update_control_state(o, |st| {
                st.selected = None;
                st.dirty_selected = false;
            });
        }
        self.selectedness_setting(select);
    }

    /// The selectedness of `option` set without making it dirty.
    fn set_own_selectedness(&mut self, option: NodeId, on: bool) {
        if self.selectedness(option) != on {
            self.update_control_state(option, |st| st.selected = Some(on));
        }
    }

    /// The selectedness setting algorithm of `select` (no-op with `multiple`):
    /// a drop-down with none selected selects its first enabled option; of
    /// several selected, the last stays.
    fn selectedness_setting(&mut self, select: NodeId) {
        if self.multiple(select) {
            return;
        }
        let options = self.select_options(select);
        let selected: Vec<NodeId> = options
            .iter()
            .copied()
            .filter(|&o| self.selectedness(o))
            .collect();
        match selected.split_last() {
            None if self.select_display_size(select) == 1 => {
                if let Some(&o) = options.iter().find(|&&o| !self.option_disabled(o)) {
                    self.set_own_selectedness(o, true);
                }
            }
            Some((_, rest)) => {
                for &o in rest {
                    self.set_own_selectedness(o, false);
                }
            }
            None => {}
        }
    }

    /// Whether `option` is disabled: its `disabled` attribute, or that of an
    /// `<optgroup>` around it in its select.
    // E114-M2: through wrappers (`<optgroup disabled><div><option>`); `:disabled`
    // (`Document::form_disabled`) looks at the parent only.
    pub fn option_disabled(&self, option: NodeId) -> bool {
        std::iter::successors(Some(option), |&n| self.parent(n))
            .take_while(|&n| n == option || self.tag_name(n) != Some("select"))
            .any(|n| {
                matches!(self.tag_name(n), Some("option" | "optgroup"))
                    && self.get_attribute(n, "disabled").is_some()
            })
    }

    /// `option` asks for a reset: in a select without `multiple`, a selected
    /// option deselects the others; then the selectedness setting algorithm.
    fn ask_for_reset(&mut self, option: NodeId) {
        let Some(select) = self.option_select(option) else {
            return;
        };
        if self.selectedness(option) && !self.multiple(select) {
            for o in self.select_options(select) {
                if o != option {
                    self.set_own_selectedness(o, false);
                }
            }
        }
        self.selectedness_setting(select);
    }

    /// The nearest `<select>` around `n`, itself included.
    fn select_around(&self, n: NodeId) -> Option<NodeId> {
        std::iter::successors(Some(n), |&n| self.parent(n))
            .find(|&n| self.tag_name(n) == Some("select"))
    }

    /// E114-M2: `node` was inserted (`append_child`, `insert_before`) with
    /// options for a select's list of options: as if they asked for a reset in
    /// tree order, the last selected one wins, else the selectedness setting
    /// algorithm runs.
    pub(crate) fn select_inserted(&mut self, node: NodeId) {
        if self.tag_name(node).is_none() {
            return;
        }
        let Some(select) = self.parent(node).and_then(|p| self.select_around(p)) else {
            return;
        };
        // E114-M5: a parser appending options one by one. An option that is
        // not selected changes nothing when the select keeps no choice of its
        // own (`multiple`, a list box) or already has one selected (the
        // algorithm ran at the last insertion): found from the front, so
        // filling a select of n options is not O(n²).
        if self.tag_name(node) == Some("option")
            && !self.selectedness(node)
            && (self.multiple(select)
                || self.select_display_size(select) != 1
                || self.has_selected_option(select))
        {
            return;
        }
        let mut options = self.subtree(node);
        options.retain(|&o| {
            self.tag_name(o) == Some("option") && self.option_select(o) == Some(select)
        });
        // The last selected one asks last: the earlier ones are deselected.
        match options.iter().rev().find(|&&o| self.selectedness(o)) {
            Some(&o) => self.ask_for_reset(o),
            None if !options.is_empty() => self.selectedness_setting(select),
            None => {}
        }
    }

    /// E114-M2: `node` was taken out of `parent` (`detach`): if it held
    /// options, the select around runs the selectedness setting algorithm.
    /// An option that is not dirty leaves with its default selectedness: the
    /// removing steps run for each child, so `innerHTML = ''` selects each
    /// option it has not removed yet in turn, and appending them again would
    /// pick the last (whatwg/html#11825, `select-clear-reappend`).
    pub(crate) fn select_removed(&mut self, parent: NodeId, node: NodeId) {
        if self.tag_name(node).is_none() {
            return;
        }
        let Some(select) = self.select_around(parent) else {
            return;
        };
        let mut options = self.subtree(node);
        options.retain(|&o| self.tag_name(o) == Some("option"));
        if options.is_empty() {
            return;
        }
        for o in options {
            if !self.moving && !self.control_state(o).is_some_and(|s| s.dirty_selected) {
                self.update_control_state(o, |st| st.selected = None);
            }
        }
        self.selectedness_setting(select);
    }

    /// E114-M2: attribute `name` of `id` was set or removed: the `selected`
    /// attribute of an option that is not dirty is its selectedness (and it
    /// asks for a reset); `multiple` / `size` of a select rerun its
    /// selectedness setting algorithm.
    // shortcut: setting a `selected` attribute that is already there counts as
    // adding it (the hook runs after the change); pass the old value if a page
    // relies on it.
    pub(crate) fn select_attribute_changed(&mut self, id: NodeId, name: &str) {
        match (name, self.tag_name(id)) {
            ("selected", Some("option")) => {
                if self.control_state(id).is_some_and(|s| s.dirty_selected) {
                    return;
                }
                self.update_control_state(id, |st| st.selected = None);
                self.ask_for_reset(id);
            }
            ("multiple" | "size", Some("select")) => self.selectedness_setting(id),
            _ => {}
        }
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
    fn appending_options_keeps_the_choice_cheaply() {
        // E114-M5: the fast path of `select_inserted`.
        let mut doc = Document::new();
        let (s, o) = select(&mut doc, &[None, None, None]);
        assert_eq!(doc.selected_options(s), [o[0]]);
        // All disabled: none is selected; an enabled one appended is.
        let (t, d) = select(&mut doc, &[None]);
        doc.set_attribute(d[0], "disabled", "");
        doc.reset_select(t);
        assert_eq!(doc.selected_options(t), []);
        let e = doc.create_element("option");
        doc.append_child(t, e);
        assert_eq!(doc.selected_options(t), [e]);
        // A list box keeps none.
        let (l, _) = select(&mut doc, &[None]);
        doc.set_attribute(l, "size", "3");
        doc.reset_select(l);
        let f = doc.create_element("option");
        doc.append_child(l, f);
        assert_eq!(doc.selected_options(l), []);
        // A selected one appended still wins.
        let g = doc.create_element("option");
        doc.set_attribute(g, "selected", "");
        doc.append_child(s, g);
        assert_eq!(doc.selected_options(s), [g]);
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
        // E114-M2: the first option's selectedness is kept on it.
        doc.set_attribute(s, "multiple", "");
        assert_eq!(doc.selected_options(s), [o[0]]);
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

    // E114-M2
    #[test]
    fn the_last_selected_option_wins_and_removal_falls_back() {
        let mut doc = Document::new();
        let (s, o) = select(&mut doc, &[Some(""), Some(""), None]);
        assert_eq!(doc.selected_options(s), [o[1]]);
        assert_eq!(
            doc.get_attribute(o[0], "selected"),
            Some(""),
            "attributes stay"
        );
        doc.detach(o[1]);
        assert_eq!(doc.selected_options(s), [o[0]]);
        // A selected option inserted before the others wins.
        let b = doc.create_element("option");
        doc.set_selectedness(b, true);
        doc.insert_before(s, b, Some(o[0])).unwrap();
        assert_eq!(doc.selected_options(s), [b]);
        // A list box does not fall back.
        doc.set_attribute(s, "size", "2");
        doc.detach(b);
        assert_eq!(doc.selected_options(s), []);
    }

    #[test]
    fn options_cleared_and_appended_again_keep_the_choice() {
        let mut doc = Document::new();
        let (s, o) = select(&mut doc, &[None, Some(""), None]);
        for &x in &o {
            doc.detach(x);
        }
        for &x in &o {
            doc.append_child(s, x);
        }
        assert_eq!(doc.selected_options(s), [o[1]]);
    }

    #[test]
    fn a_group_inserted_whole_gives_its_last_selected_option() {
        let mut doc = Document::new();
        let (s, _) = select(&mut doc, &[None]);
        let g = doc.create_element("optgroup");
        let a = doc.create_element("option");
        let b = doc.create_element("option");
        for o in [a, b] {
            doc.set_attribute(o, "selected", "");
            doc.append_child(g, o);
        }
        doc.append_child(s, g);
        assert_eq!(doc.selected_options(s), [b]);
        // A disabled optgroup around a wrapper disables what it holds.
        let (s, o) = select(&mut doc, &[None]);
        let g = doc.create_element("optgroup");
        doc.set_attribute(g, "disabled", "");
        let div = doc.create_element("div");
        doc.append_child(g, div);
        doc.insert_before(s, g, Some(o[0])).unwrap();
        let w = doc.create_element("option");
        doc.append_child(div, w);
        assert!(doc.option_disabled(w) && !doc.option_disabled(o[0]));
        doc.select_only(s, None);
        doc.reset_select(s);
        assert_eq!(doc.selected_options(s), [o[0]]);
    }

    #[test]
    fn the_selected_attribute_moves_a_clean_option_only() {
        let mut doc = Document::new();
        let (s, o) = select(&mut doc, &[None, None]);
        doc.set_attribute(o[1], "selected", "");
        assert_eq!(doc.selected_options(s), [o[1]]);
        doc.remove_attribute(o[1], "selected");
        assert_eq!(doc.selected_options(s), [o[0]], "first enabled option");
        // Dirty: the attribute no longer counts.
        doc.set_selectedness(o[1], true);
        doc.remove_attribute(o[1], "selected");
        doc.set_attribute(o[0], "selected", "");
        assert!(doc.selectedness(o[0]), "o[0] is clean");
        doc.set_attribute(o[1], "selected", "");
        doc.remove_attribute(o[1], "selected");
        assert!(!doc.selectedness(o[1]) && doc.selectedness(o[0]));
        // The reset algorithm: back to the attributes, clean again.
        doc.set_selectedness(o[1], true);
        doc.reset_select(s);
        assert_eq!(doc.selected_options(s), [o[0]]);
        assert!(!doc.control_state(o[1]).is_some_and(|st| st.dirty_selected));
    }

    #[test]
    fn select_only_can_leave_none_and_multiple_keeps_the_last() {
        let mut doc = Document::new();
        let (s, o) = select(&mut doc, &[None, None, None]);
        doc.select_only(s, None);
        assert_eq!(doc.selected_options(s), []);
        doc.set_attribute(s, "multiple", "");
        doc.set_selectedness(o[0], true);
        doc.set_selectedness(o[2], true);
        assert_eq!(doc.selected_options(s), [o[0], o[2]]);
        doc.remove_attribute(s, "multiple");
        assert_eq!(doc.selected_options(s), [o[2]]);
        // A disabled first option is skipped by the fallback.
        doc.set_attribute(o[0], "disabled", "");
        doc.set_selectedness(o[2], false);
        assert_eq!(doc.selected_options(s), [o[1]]);
    }

    #[test]
    fn the_list_of_options_skips_nested_groups() {
        let mut doc = Document::new();
        let s = doc.create_element("select");
        let add = |doc: &mut Document, parent, tag: &str| {
            let n = doc.create_element(tag);
            doc.append_child(parent, n);
            n
        };
        let div = add(&mut doc, s, "div");
        let g = add(&mut doc, div, "optgroup");
        let a = add(&mut doc, g, "option");
        let g2 = add(&mut doc, g, "optgroup");
        let in_g2 = add(&mut doc, g2, "option");
        let hr = add(&mut doc, s, "hr");
        let in_hr = add(&mut doc, hr, "option");
        let in_a = add(&mut doc, a, "option");
        let inner = add(&mut doc, s, "select");
        let in_inner = add(&mut doc, inner, "option");
        assert_eq!(doc.select_options(s), [a]);
        assert_eq!(doc.option_select(a), Some(s));
        for o in [in_g2, in_hr, in_a] {
            assert_eq!(doc.option_select(o), None);
        }
        assert_eq!(doc.option_select(in_inner), Some(inner));
        // Selecting an option outside the list leaves the select alone.
        doc.set_attribute(in_hr, "selected", "");
        assert_eq!(doc.selected_options(s), [a]);
    }

    #[test]
    fn display_size_parses_like_a_non_negative_integer() {
        let mut doc = Document::new();
        let (s, _) = select(&mut doc, &[]);
        assert_eq!(doc.select_display_size(s), 1);
        doc.set_attribute(s, "multiple", "");
        assert_eq!(doc.select_display_size(s), 4);
        for (v, n) in [(" 3px", 3), ("x", 4), ("0", 4), ("-2", 4)] {
            doc.set_attribute(s, "size", v);
            assert_eq!(doc.select_display_size(s), n, "{v:?}");
        }
    }
}
