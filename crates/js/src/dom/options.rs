//! E114-M1: the natives of `options.js` — the selectedness of options as the
//! document keeps it (`starfish_dom`, `select.rs`).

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
