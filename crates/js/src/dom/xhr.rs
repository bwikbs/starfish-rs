//! E98-M5: `XMLHttpRequest` (XHR Standard), built by `xhr.js` on the Fetch
//! internals of `fetch.js` (body extraction, header checks, the CORS-checked
//! network fetch) and the natives of `fetch.rs`. It replaces the E8-M2
//! native class: `send()` loads synchronously; an async request reports
//! `readystatechange` (2 / 3 / 4), `progress`, `load` and `loadend` in a
//! later task, a sync one before `send()` returns.

use boa_engine::{Context, JsResult, JsValue, Source};

use super::type_err;

const SHIM: &str = include_str!("xhr.js");

/// Evaluate `xhr.js` and call it with the natives and `fetch.js` internals.
pub(crate) fn install(ctx: &mut Context, native: JsValue, internals: JsValue) -> JsResult<()> {
    let shim = ctx.eval(Source::from_bytes(SHIM))?;
    let shim = shim
        .as_callable()
        .ok_or_else(|| type_err("xhr shim is not a function"))?;
    shim.call(&JsValue::undefined(), &[native, internals], ctx)?;
    Ok(())
}
