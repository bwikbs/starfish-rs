//! E58-M2 `FormData` — a JS-constructible native class over an ordered list of
//! `(name, value)` entries.
//!
//! `new FormData(form?)` walks the optional `<form>`'s descendant controls and
//! collects the "successful" named, non-disabled ones (per the HTML form data
//! set). Methods mirror `URLSearchParams`: `append`/`set`/`get`/`getAll`/`has`/
//! `delete` + `entries` (an array; E98-M5: `fetch.js` adds the live
//! `entries` / `keys` / `values` / `forEach` iterators over it). File
//! entries / `Blob` values are out of scope.

use boa_engine::class::{Class, ClassBuilder};
use boa_engine::object::builtins::JsArray;
use boa_engine::{Context, Finalize, JsData, JsNativeError, JsResult, JsString, JsValue, Trace};

use super::node::arg_str;
use super::{method, NodeHandle};

/// Ordered `(name, value)` form-data entries. Holds no GC pointers.
#[derive(Trace, Finalize, JsData, Default)]
pub(crate) struct FormData {
    #[unsafe_ignore_trace]
    entries: Vec<(String, String)>,
}

impl Class for FormData {
    const NAME: &'static str = "FormData";
    const LENGTH: usize = 0;

    fn data_constructor(_nt: &JsValue, args: &[JsValue], _ctx: &mut Context) -> JsResult<Self> {
        // Optional `<form>` arg: when present, collect its data set; E98-M5:
        // anything else but `undefined` is a TypeError.
        let form = args.first().filter(|v| !v.is_undefined());
        let entries = match form {
            None => Vec::new(),
            Some(v) => {
                let h = v
                    .as_object()
                    .and_then(|o| o.downcast_ref::<NodeHandle>().map(|h| h.clone()));
                let not_form =
                    || JsNativeError::typ().with_message("FormData: not an HTMLFormElement");
                let h = h.ok_or_else(not_form)?;
                let doc = h.shared.borrow();
                if doc.tag_name(h.id) != Some("form") {
                    return Err(not_form().into());
                }
                // E143-M3: as a submission by the second argument collects it.
                let by = args.get(1).and_then(JsValue::as_object);
                let by = by.and_then(|o| o.downcast_ref::<NodeHandle>().map(|h| h.id));
                starfish_layout::form_entries(&doc, h.id, by)
            }
        };
        Ok(FormData { entries })
    }

    fn init(class: &mut ClassBuilder<'_>) -> JsResult<()> {
        method(class, "get", 1, fd_get);
        method(class, "getAll", 1, fd_get_all);
        method(class, "has", 1, fd_has);
        method(class, "set", 2, fd_set);
        method(class, "append", 2, fd_append);
        method(class, "delete", 1, fd_delete);
        method(class, "entries", 0, fd_entries);
        Ok(())
    }
}

fn with_fd<R>(this: &JsValue, f: impl FnOnce(&FormData) -> R) -> JsResult<R> {
    let obj = this
        .as_object()
        .ok_or_else(|| JsNativeError::typ().with_message("not a FormData"))?;
    let data = obj
        .downcast_ref::<FormData>()
        .ok_or_else(|| JsNativeError::typ().with_message("not a FormData"))?;
    Ok(f(&data))
}

fn with_fd_mut<R>(this: &JsValue, f: impl FnOnce(&mut FormData) -> R) -> JsResult<R> {
    let obj = this
        .as_object()
        .ok_or_else(|| JsNativeError::typ().with_message("not a FormData"))?;
    let mut data = obj
        .downcast_mut::<FormData>()
        .ok_or_else(|| JsNativeError::typ().with_message("not a FormData"))?;
    Ok(f(&mut data))
}

fn fd_get(this: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let name = arg_str(args, 0, ctx)?;
    with_fd(this, |d| {
        match d.entries.iter().find(|(k, _)| *k == name) {
            Some((_, v)) => JsString::from(v.as_str()).into(),
            None => JsValue::null(),
        }
    })
}

fn fd_get_all(this: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let name = arg_str(args, 0, ctx)?;
    let values: Vec<JsValue> = with_fd(this, |d| {
        d.entries
            .iter()
            .filter(|(k, _)| *k == name)
            .map(|(_, v)| JsString::from(v.as_str()).into())
            .collect()
    })?;
    Ok(JsArray::from_iter(values, ctx).into())
}

fn fd_has(this: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let name = arg_str(args, 0, ctx)?;
    with_fd(this, |d| {
        JsValue::from(d.entries.iter().any(|(k, _)| *k == name))
    })
}

/// E98-M5: a filename (third argument) needs a `Blob` value.
fn check_filename(args: &[JsValue]) -> JsResult<()> {
    if args.len() > 2 && super::blob::blob_data(&args[1]).is_none() {
        return Err(JsNativeError::typ()
            .with_message("FormData: a filename needs a Blob value")
            .into());
    }
    Ok(())
}

fn fd_set(this: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    check_filename(args)?;
    let name = arg_str(args, 0, ctx)?;
    let value = arg_str(args, 1, ctx)?;
    with_fd_mut(this, |d| {
        d.entries.retain(|(k, _)| *k != name);
        d.entries.push((name, value));
    })?;
    Ok(JsValue::undefined())
}

fn fd_append(this: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    check_filename(args)?;
    let name = arg_str(args, 0, ctx)?;
    let value = arg_str(args, 1, ctx)?;
    with_fd_mut(this, |d| d.entries.push((name, value)))?;
    Ok(JsValue::undefined())
}

fn fd_delete(this: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let name = arg_str(args, 0, ctx)?;
    with_fd_mut(this, |d| d.entries.retain(|(k, _)| *k != name))?;
    Ok(JsValue::undefined())
}

/// `entries()` → an array of `[name, value]` pairs; E98-M5: `fetch.js` wraps
/// it (and `keys` / `values`) in live iterators.
fn fd_entries(this: &JsValue, _a: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let pairs = with_fd(this, |d| d.entries.clone())?;
    let items: Vec<JsValue> = pairs
        .into_iter()
        .map(|(k, v)| {
            let pair = [JsString::from(k).into(), JsString::from(v).into()];
            JsArray::from_iter(pair, ctx).into()
        })
        .collect();
    Ok(JsArray::from_iter(items, ctx).into())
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
