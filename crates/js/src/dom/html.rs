//! E108-M1: the members of the HTML element interfaces, in `html.js`.

use boa_engine::object::ObjectInitializer;
use boa_engine::property::Attribute;
use boa_engine::{js_string, Context, JsObject, JsResult, JsValue, NativeFunction, Source};

use super::NodeHandle;

const SHIM: &str = include_str!("html.js");

/// Evaluate `html.js`. Runs after `interfaces::install`.
pub(crate) fn install(ctx: &mut Context, document: &JsObject) -> JsResult<()> {
    let shim = ctx.eval(Source::from_bytes(SHIM))?;
    let shim = shim.as_callable().ok_or_else(|| super::type_err("html shim is not a function"))?;
    let handlers = super::handler::names(ctx);
    let native = ObjectInitializer::new(ctx)
        .function(NativeFunction::from_fn_ptr(submit), js_string!("submit"), 1)
        .function(NativeFunction::from_fn_ptr(super::handler::get), js_string!("handler"), 2) // E108-M2
        .function(NativeFunction::from_fn_ptr(super::handler::set), js_string!("setHandler"), 3)
        .property(js_string!("handlers"), handlers, Attribute::all())
        .function(NativeFunction::from_fn_ptr(on_toggle), js_string!("onToggle"), 1) // E108-M5
        .function(NativeFunction::from_fn_ptr(top_layer), js_string!("topLayer"), 2)
        .function(NativeFunction::from_fn_ptr(inert), js_string!("inert"), 1)
        .build();
    shim.call(&JsValue::undefined(), &[document.clone().into(), native.into()], ctx).map(drop)
}

/// E108-M5: `onToggle(f)`: `f(details, open)` runs when a `<details>` opens or
/// closes.
fn on_toggle(_this: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let hook = args.first().and_then(JsValue::as_object).filter(|f| f.is_callable());
    if let Some(state) = ctx.realm().host_defined().get::<super::DomState>() {
        *state.toggle_hook.borrow_mut() = hook;
    }
    Ok(JsValue::undefined())
}

/// E108-M5: `topLayer(dialog, on)`: put a modal dialog in the top layer or
/// take it out.
fn top_layer(_this: &JsValue, args: &[JsValue], _ctx: &mut Context) -> JsResult<JsValue> {
    let h = NodeHandle::from_this(args.first().unwrap_or(&JsValue::undefined()))?;
    let on = args.get(1).is_some_and(JsValue::to_boolean);
    h.shared.borrow_mut().set_in_top_layer(h.id, on);
    Ok(JsValue::undefined())
}

/// E108-M5: `inert(node)`: whether it is inert.
fn inert(_this: &JsValue, args: &[JsValue], _ctx: &mut Context) -> JsResult<JsValue> {
    let h = NodeHandle::from_this(args.first().unwrap_or(&JsValue::undefined()))?;
    let inert = h.shared.borrow().is_inert(h.id);
    Ok(inert.into())
}

/// `submit(form or submitter)`: the embedder navigates.
fn submit(_this: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let id = NodeHandle::from_this(args.first().unwrap_or(&JsValue::undefined()))?.id;
    super::navigation::request(ctx, crate::HostRequest::Submit(id));
    Ok(JsValue::undefined())
}
