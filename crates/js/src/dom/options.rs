//! E114-M1: the natives of `options.js` — the selectedness of options as the
//! document keeps it (`starfish_dom`, `select.rs`). E114-M2: `optionSelect`,
//! `selectOnly`.

use boa_engine::object::builtins::JsArray;
use boa_engine::object::ObjectInitializer;
use boa_engine::{js_string, Context, JsObject, JsResult, JsValue, NativeFunction, Source};
use starfish_dom::NodeId;

use super::NodeHandle;

const SHIM: &str = include_str!("options.js");

/// Evaluate `options.js`. Runs after `html::install`.
pub(crate) fn install(ctx: &mut Context, document: &JsObject) -> JsResult<()> {
    let shim = ctx.eval(Source::from_bytes(SHIM))?;
    let shim = shim
        .as_callable()
        .ok_or_else(|| super::type_err("options shim is not a function"))?;
    let native = ObjectInitializer::new(ctx)
        .function(
            NativeFunction::from_fn_ptr(options),
            js_string!("options"),
            1,
        )
        .function(
            NativeFunction::from_fn_ptr(selected_options),
            js_string!("selectedOptions"),
            1,
        )
        .function(
            NativeFunction::from_fn_ptr(selectedness),
            js_string!("selectedness"),
            1,
        )
        .function(
            NativeFunction::from_fn_ptr(set_selectedness),
            js_string!("setSelectedness"),
            2,
        )
        .function(
            NativeFunction::from_fn_ptr(option_select),
            js_string!("optionSelect"),
            1,
        )
        .function(
            NativeFunction::from_fn_ptr(select_only),
            js_string!("selectOnly"),
            2,
        )
        .build();
    shim.call(
        &JsValue::undefined(),
        &[document.clone().into(), native.into()],
        ctx,
    )
    .map(drop)
}

fn node(args: &[JsValue]) -> JsResult<NodeHandle> {
    NodeHandle::from_this(args.first().unwrap_or(&JsValue::undefined()))
}

fn array(ids: Vec<NodeId>, ctx: &mut Context) -> JsResult<JsValue> {
    let items = ids
        .into_iter()
        .map(|id| super::wrap_node(id, ctx).map(JsValue::from))
        .collect::<JsResult<Vec<_>>>()?;
    Ok(JsArray::from_iter(items, ctx).into())
}

/// `options(select)`: its list of options.
fn options(_this: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let h = node(args)?;
    let ids = h.shared.borrow().select_options(h.id);
    array(ids, ctx)
}

/// `selectedOptions(select)`: its selected options, in tree order.
fn selected_options(_this: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let h = node(args)?;
    let ids = h.shared.borrow().selected_options(h.id);
    array(ids, ctx)
}

/// `selectedness(option)`.
fn selectedness(_this: &JsValue, args: &[JsValue], _ctx: &mut Context) -> JsResult<JsValue> {
    let h = node(args)?;
    let on = h.shared.borrow().selectedness(h.id);
    Ok(on.into())
}

/// `setSelectedness(option, on)`: what `option.selected = on` does.
fn set_selectedness(_this: &JsValue, args: &[JsValue], _ctx: &mut Context) -> JsResult<JsValue> {
    let h = node(args)?;
    let on = args.get(1).is_some_and(JsValue::to_boolean);
    h.shared.borrow_mut().set_selectedness(h.id, on);
    Ok(JsValue::undefined())
}

/// `optionSelect(option)`: the select whose list of options has it, or null.
fn option_select(_this: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let h = node(args)?;
    let select = h.shared.borrow().option_select(h.id);
    super::wrap_opt(select, ctx)
}

/// `selectOnly(select, option)`: what the `selectedIndex` / `value` setters
/// do (`option` null: none selected).
fn select_only(_this: &JsValue, args: &[JsValue], _ctx: &mut Context) -> JsResult<JsValue> {
    let h = node(args)?;
    let option = match args.get(1) {
        Some(v) if v.is_object() => Some(NodeHandle::from_this(v)?.id),
        _ => None,
    };
    h.shared.borrow_mut().select_only(h.id, option);
    Ok(JsValue::undefined())
}

#[cfg(test)]
mod e114_tests {
    // E114-M2

    /// The console lines of `js`, run after `body` (no script errors).
    fn run(body: &str, js: &str) -> Vec<String> {
        let html = format!("<body>{body}<script>{js}</script>");
        let mut doc = starfish_html::parse(&html);
        let base = starfish_net::Url::parse("file:///x/index.html").unwrap();
        let out = crate::run_scripts(
            &mut doc,
            &base,
            &starfish_net::LocalLoader,
            std::rc::Rc::new(Vec::new()),
            800.0,
        );
        assert!(out.errors.is_empty(), "script errors: {:?}", out.errors);
        out.console.iter().map(|m| m.text.clone()).collect()
    }

    #[test]
    fn the_collections_are_live_and_the_same() {
        let lines = run(
            "<select id=s><option>a<option selected>b</select>",
            "const s = document.getElementById('s'), o = s.options, so = s.selectedOptions;\
             console.log(o === s.options, so === s.selectedOptions, o instanceof HTMLOptionsCollection,\
               so instanceof HTMLCollection, o.length, so[0].text, s.selectedIndex, o.selectedIndex);\
             s.length = 4; console.log(o.length, s.children.length, o[3].value === '', o.item(9));\
             o[1] = null; o[5] = new Option('z'); console.log(o.length, o[5].text, o[4].text === '');\
             o.remove(0); s.remove(0); console.log(o.length, s.type);\
             s.selectedIndex = -1; console.log(s.selectedIndex, so.length, s.value === '');",
        );
        assert_eq!(
            lines,
            [
                "true true true true 2 b 1 1",
                "4 4 true null",
                "6 z true",
                "4 select-one",
                "-1 0 true",
            ]
        );
    }

    #[test]
    fn add_inserts_before_an_index_or_an_option() {
        let lines = run(
            "<select id=s><option>a<optgroup><option>b</optgroup></select>",
            "const s = document.getElementById('s'), t = (x) => [...s.options].map((o) => o.text).join();\
             s.add(new Option('c')); s.add(new Option('d'), 1); s.add(new Option('e'), s.options[2]);\
             console.log(t(), s.options[2].parentNode.localName, s.namedItem('x'));\
             try { s.add(document.createElement('div')); } catch (e) { console.log(e.name); }\
             try { s.add(new Option('f'), document.body); } catch (e) { console.log(e.name); }",
        );
        assert_eq!(
            lines,
            ["a,d,e,b,c optgroup null", "TypeError", "NotFoundError"]
        );
    }

    #[test]
    fn option_text_label_value_and_index() {
        let lines = run(
            "<select id=s><option id=a> x <b>y</b><script>0</script></option><option id=b label=L value=V>t</select>",
            "const a = document.getElementById('a'), b = document.getElementById('b');\
             a.setAttributeNS('http://example.com/', 'label', 'ns');\
             console.log(a.text, a.label, a.value, a.index, b.label, b.value, b.index);\
             b.selected = true; console.log(b.selected, b.defaultSelected, b.hasAttribute('selected'), a.selected);\
             a.disabled = true; console.log(a.disabled, a.getAttribute('disabled'));",
        );
        assert_eq!(
            lines,
            ["x y x y x y 0 L V 1", "true false false false", "true "]
        );
    }
}
