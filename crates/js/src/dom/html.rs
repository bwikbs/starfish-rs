//! E108-M1: the members of the HTML element interfaces, in `html.js`.

use boa_engine::object::ObjectInitializer;
use boa_engine::{js_string, Context, JsObject, JsResult, JsValue, NativeFunction, Source};

use super::NodeHandle;

const SHIM: &str = include_str!("html.js");

/// Evaluate `html.js`. Runs after `interfaces::install`.
pub(crate) fn install(ctx: &mut Context, document: &JsObject) -> JsResult<()> {
    let shim = ctx.eval(Source::from_bytes(SHIM))?;
    let shim = shim.as_callable().ok_or_else(|| super::type_err("html shim is not a function"))?;
    let native = ObjectInitializer::new(ctx)
        .function(NativeFunction::from_fn_ptr(submit), js_string!("submit"), 1)
        .build();
    shim.call(&JsValue::undefined(), &[document.clone().into(), native.into()], ctx).map(drop)
}

/// `submit(form or submitter)`: the embedder navigates.
fn submit(_this: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let id = NodeHandle::from_this(args.first().unwrap_or(&JsValue::undefined()))?.id;
    super::navigation::request(ctx, crate::HostRequest::Submit(id));
    Ok(JsValue::undefined())
}
