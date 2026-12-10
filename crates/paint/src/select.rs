//! E101-M5: what the window's drop-down popup needs from a `<select>`: its
//! rows, and picking one.

use crate::{frames, NodeId, Page};
use starfish_dom::Document;
use starfish_layout::{
    select_listbox_rows, select_listbox_rows_list, select_option_label, SelectRow,
};

/// A row of a `<select>`'s popup: an `<option>`, or (`header`) the label of an
/// `<optgroup>`, which cannot be picked.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SelectOption {
    pub label: String,
    /// Its own `disabled`, or its `<optgroup>`'s.
    pub disabled: bool,
    /// The option the closed control shows.
    pub selected: bool,
    pub header: bool,
    /// An option inside an `<optgroup>`.
    pub indented: bool,
}

/// The popup rows of the enabled drop-down `<select>` `node`, each with its
/// `<option>` (`None` for a header). `None` for anything else, a list box
/// (`multiple` / `size > 1`) included.
// shortcut: `disabled` is the control's own attribute, as for focus (a
// disabled `<fieldset>` around it does not count); share one check when
// fieldsets disable.
fn rows(doc: &Document, node: NodeId) -> Option<Vec<(Option<NodeId>, SelectOption)>> {
    let has = |n, a| doc.get_attribute(n, a).is_some();
    if doc.tag_name(node) != Some("select")
        || has(node, "disabled")
        || select_listbox_rows(doc, node).is_some()
    {
        return None;
    }
    let mut out: Vec<(Option<NodeId>, SelectOption)> = select_listbox_rows_list(doc, node)
        .into_iter()
        .map(|row| match row {
            SelectRow::Group(label) => {
                let (header, disabled) = (true, true);
                (
                    None,
                    SelectOption {
                        label,
                        header,
                        disabled,
                        ..Default::default()
                    },
                )
            }
            SelectRow::Option {
                id,
                selected,
                indented,
            } => {
                let group = doc.parent(id).filter(|_| indented);
                let option = SelectOption {
                    label: select_option_label(doc, id),
                    disabled: has(id, "disabled") || group.is_some_and(|g| has(g, "disabled")),
                    selected,
                    header: false,
                    indented,
                };
                (Some(id), option)
            }
        })
        .collect();
    // One is selected: the first with `selected`, else the first option
    // (what the closed control shows, `selected_option_text`).
    let options = || (0..out.len()).filter(|&i| !out[i].1.header);
    let chosen = options().find(|&i| out[i].1.selected).or(options().next());
    for (i, (_, o)) in out.iter_mut().enumerate() {
        o.selected = Some(i) == chosen;
    }
    Some(out)
}

impl Page<'_> {
    /// The rows of the popup a click on the enabled drop-down `<select>`
    /// `node` opens; `None` when `node` is not one (a list box is not).
    pub fn select_options(&self, node: NodeId) -> Option<Vec<SelectOption>> {
        if let Some(out) = frames::peek(self, node, |p, n| p.select_options(n)) {
            return out;
        }
        Some(rows(&self.doc, node)?.into_iter().map(|(_, o)| o).collect())
    }

    /// The user picked row `row` of `select_options(node)`: that option
    /// becomes the selected one. Returns whether the selection changed
    /// (not for a header, a disabled option or the one already selected);
    /// the caller then fires `input` and `change`.
    // shortcut: selectedness is the `selected` content attribute, as
    // everywhere in the engine (form data, paint, `option.selected`), so a
    // pick shows in `[selected]` selectors and `defaultSelected`; split
    // the two when the script side gets real selectedness.
    pub fn choose_option(&mut self, node: NodeId, row: usize) -> bool {
        if let Some(out) = frames::with(self, node, |p, n| p.choose_option(n, row)) {
            return out;
        }
        let Some(rows) = rows(&self.doc, node) else {
            return false;
        };
        let Some((Some(pick), o)) = rows.get(row) else {
            return false;
        };
        if o.disabled || o.selected {
            return false;
        }
        self.mutate(|doc| {
            for &(id, _) in &rows {
                let Some(id) = id else { continue };
                if id == *pick {
                    doc.set_attribute(id, "selected", "");
                } else if doc.get_attribute(id, "selected").is_some() {
                    doc.remove_attribute(id, "selected");
                }
            }
        })
    }
}

#[cfg(test)]
mod e101_tests {
    use crate::{MediaPrefs, Page, Url};
    use starfish_net::LocalLoader;

    fn page(body: &str) -> Page<'static> {
        let base = Url::parse("http://example.com/").unwrap();
        Page::load_live(
            body,
            &base,
            200.0,
            std::rc::Rc::new(LocalLoader),
            MediaPrefs::default(),
        )
    }

    fn labels(page: &Page, id: &str) -> Option<String> {
        let rows = page.select_options(page.fragment_target(id)?)?;
        let show = |o: &super::SelectOption| {
            let mark = [
                (o.header, "#"),
                (o.indented, ">"),
                (o.disabled, "!"),
                (o.selected, "*"),
            ];
            let mark: String = mark.iter().filter(|m| m.0).map(|m| m.1).collect();
            format!("{mark}{}", o.label)
        };
        Some(rows.iter().map(show).collect::<Vec<_>>().join(","))
    }

    #[test]
    fn rows_of_a_drop_down() {
        let p = page(
            "<select id=a><option>one<option disabled>two<optgroup label=G disabled>\
             <option>three</optgroup><optgroup label=H><option selected>four</optgroup></select>\
             <select id=first><option>x<option>y</select><select id=empty></select>\
             <select id=list size=3><option>x</select><select id=multi multiple><option>x</select>\
             <select id=off disabled><option>x</select><p id=p>p</p>",
        );
        assert_eq!(labels(&p, "a").unwrap(), "one,!two,#!G,>!three,#!H,>*four");
        // Nothing `selected`: the first option is.
        assert_eq!(labels(&p, "first").unwrap(), "*x,y");
        assert_eq!(labels(&p, "empty").unwrap(), "");
        // List boxes, disabled controls and other elements open nothing.
        for id in ["list", "multi", "off", "p"] {
            assert_eq!(labels(&p, id), None, "{id}");
        }
    }

    #[test]
    fn choosing_moves_the_selection_once() {
        let mut p = page(
            "<select id=a><option>one<option disabled>two<optgroup label=G>\
             <option selected>three</optgroup></select>",
        );
        let a = p.fragment_target("a").unwrap();
        // The selected one, a disabled one, a header, no such row: no change.
        for row in [3, 1, 2, 9] {
            assert!(!p.choose_option(a, row), "{row}");
        }
        assert!(p.choose_option(a, 0));
        assert_eq!(labels(&p, "a").unwrap(), "*one,!two,#!G,>three");
        assert!(!p.choose_option(a, 0));
    }
}
