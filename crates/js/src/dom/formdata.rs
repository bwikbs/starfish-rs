//! E58-M2: the entries of a form for `new FormData(form, submitter)` ("construct
//! the entry list", HTML §4.10.21.4). E144-M5: the class itself is in `fetch.js`.

use boa_engine::object::builtins::JsArray;
use boa_engine::{Context, JsResult, JsString, JsValue};
use starfish_dom::{Document, NodeId};

use super::node::arg_node;

/// An entry's value; `None`: the empty file of a file input.
type Entry = (String, Option<String>);

/// `formEntries(form, submitter)`: `[name, value or null]` of each entry.
pub(crate) fn entries(_t: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let form = arg_node(args, 0)?;
    let submitter = arg_node(args, 1).ok().map(|h| h.id);
    let list = collect_form_entries(&form.shared.borrow(), form.id, submitter);
    let mut out = Vec::with_capacity(list.len());
    for (name, value) in list {
        let value = value.map_or(JsValue::null(), |v| JsString::from(v).into());
        out.push(JsArray::from_iter([JsString::from(name).into(), value], ctx).into());
    }
    Ok(JsArray::from_iter(out, ctx).into())
}

/// The form's successful named controls (E58-M2), in tree order.
fn collect_form_entries(doc: &Document, form: NodeId, submitter: Option<NodeId>) -> Vec<Entry> {
    let mut out = Vec::new();
    for id in doc.form_controls(form) {
        let name = doc.get_attribute(id, "name").unwrap_or("").to_string();
        let in_datalist = std::iter::successors(doc.parent(id), |&n| doc.parent(n))
            .any(|n| doc.tag_name(n) == Some("datalist"));
        if in_datalist || doc.form_disabled(id) {
            continue;
        }
        let kind = doc.get_attribute(id, "type").unwrap_or("").to_ascii_lowercase();
        let input = doc.tag_name(id) == Some("input");
        // shortcut: an image button's coordinates are always 0; keep those of
        // the click when a page reads them.
        if input && kind == "image" && submitter == Some(id) {
            let prefix = if name.is_empty() { name } else { format!("{name}.") };
            out.extend(["x", "y"].map(|axis| (format!("{prefix}{axis}"), Some("0".to_string()))));
            continue;
        }
        if name.is_empty() {
            continue;
        }
        // E114-M2: one entry per selected option that is not disabled.
        if doc.tag_name(id) == Some("select") {
            for o in doc.selected_options(id) {
                if !doc.option_disabled(o) {
                    out.push((name.clone(), Some(doc.option_value(o))));
                }
            }
            continue;
        }
        if submitter == Some(id) {
            out.push((name, Some(doc.get_attribute(id, "value").unwrap_or("").to_string())));
            continue;
        }
        if input && kind == "file" {
            out.push((name, None));
            continue;
        }
        if let Some(value) = successful_value(doc, id) {
            out.push((name, Some(value)));
            // shortcut: `dirname` says "ltr" unless a `dir="rtl"` is around the
            // control; ask the text when `dir=auto` counts here.
            if let Some(dirname) = doc.get_attribute(id, "dirname").filter(|d| !d.is_empty()) {
                let dir = std::iter::successors(Some(id), |&n| doc.parent(n))
                    .find_map(|n| doc.get_attribute(n, "dir"));
                let rtl = dir.is_some_and(|d| d.eq_ignore_ascii_case("rtl"));
                let dir = if rtl { "rtl" } else { "ltr" };
                out.push((dirname.to_string(), Some(dir.to_string())));
            }
        }
    }
    out
}

/// The control's submitted value, or `None` when it is not successful (an
/// unchecked checkbox/radio, or a non-control element). E114-M1: from the
/// control state.
fn successful_value(doc: &Document, id: NodeId) -> Option<String> {
    match doc.tag_name(id) {
        Some("input") => {
            let kind = doc
                .get_attribute(id, "type")
                .unwrap_or("text")
                .to_ascii_lowercase();
            match kind.as_str() {
                "checkbox" | "radio" => {
                    if doc.checkedness(id) {
                        Some(doc.get_attribute(id, "value").unwrap_or("on").to_string())
                    } else {
                        None
                    }
                }
                // Non-submitting input kinds are not part of the data set.
                "submit" | "reset" | "button" | "image" | "file" => None,
                _ => Some(doc.control_value(id)),
            }
        }
        Some("textarea") => Some(doc.control_value(id)),
        _ => None,
    }
}

#[cfg(test)]
mod e114_tests {
    // E114-M2
    #[test]
    fn a_multiple_select_gives_each_selected_option() {
        let mut doc = starfish_html::parse(
            "<form id=f><select name=s multiple><option selected>a<option>b\
             <option selected value=c>C<option selected disabled>d</select>\
             <select name=one><option>x<option selected>y</select></form>\
             <script>const f = document.getElementById('f');\
             f.elements[0].options[1].selected = true;\
             console.log(new FormData(f).getAll('s').join(), new FormData(f).get('one'));</script>",
        );
        let base = starfish_net::Url::parse("file:///x/index.html").unwrap();
        let out = crate::run_scripts(
            &mut doc,
            &base,
            &starfish_net::LocalLoader,
            std::rc::Rc::new(Vec::new()),
            800.0,
        );
        assert!(out.errors.is_empty(), "{:?}", out.errors);
        assert_eq!(out.console[0].text, "a,b,c y");
    }
}
