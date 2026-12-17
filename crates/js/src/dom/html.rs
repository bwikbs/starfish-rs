//! E108-M1: the members of the HTML element interfaces, in `html.js`.

use boa_engine::{Context, JsResult, JsValue, Source};

const SHIM: &str = include_str!("html.js");

/// Evaluate `html.js`. Runs after `interfaces::install`.
pub(crate) fn install(ctx: &mut Context) -> JsResult<()> {
    let shim = ctx.eval(Source::from_bytes(SHIM))?;
    let shim = shim.as_callable().ok_or_else(|| super::type_err("html shim is not a function"))?;
    shim.call(&JsValue::undefined(), &[], ctx).map(drop)
}
