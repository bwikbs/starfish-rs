//! E58-M2: the entries of a form for `new FormData(form, submitter)` ("construct
//! the entry list", HTML §4.10.21.4). E144-M5: the class itself is in `fetch.js`.

use boa_engine::object::builtins::JsArray;
use boa_engine::{Context, JsResult, JsString, JsValue};

use super::node::arg_node;

/// `formEntries(form, submitter)`: `[name, value]` of each entry; a file is null, or the
/// custom element that has it.
pub(crate) fn entries(_t: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let form = arg_node(args, 0)?;
    let submitter = arg_node(args, 1).ok().map(|h| h.id);
    let list = starfish_layout::entries_by_control(&form.shared.borrow(), form.id, submitter);
    let mut out = Vec::with_capacity(list.len());
    for (control, name, value) in list {
        let custom = value.is_none() && form.shared.borrow().is_form_custom(control);
        let value = match value {
            Some(v) => JsString::from(v).into(),
            None if custom => super::wrap_node(control, ctx)?.into(),
            None => JsValue::null(),
        };
        out.push(JsArray::from_iter([JsString::from(name).into(), value], ctx).into());
    }
    Ok(JsArray::from_iter(out, ctx).into())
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
