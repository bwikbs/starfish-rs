//! E117-M1: the natives of `svg.js` — the document's SMIL timeline
//! (`Document::smil_time`) at the script clock.

use boa_engine::object::ObjectInitializer;
use boa_engine::{js_string, Context, JsResult, JsValue, NativeFunction, Source};

use super::DomState;

const SHIM: &str = include_str!("svg.js");

/// Evaluate `svg.js`. Runs after `interfaces::install`.
pub(crate) fn install(ctx: &mut Context) -> JsResult<()> {
    let shim = ctx.eval(Source::from_bytes(SHIM))?;
    let shim = shim
        .as_callable()
        .ok_or_else(|| super::type_err("svg shim is not a function"))?;
    let native = ObjectInitializer::new(ctx)
        .function(NativeFunction::from_fn_ptr(time), js_string!("time"), 0)
        .function(NativeFunction::from_fn_ptr(paused), js_string!("paused"), 0)
        .function(NativeFunction::from_fn_ptr(set), js_string!("set"), 2)
        .build();
    shim.call(&JsValue::undefined(), &[native.into()], ctx).map(drop)
}

/// The script clock in seconds, with the document.
fn clock<R>(ctx: &Context, f: impl FnOnce(f64, &DomState) -> R) -> Option<R> {
    let host = ctx.realm().host_defined();
    let state = host.get::<DomState>()?;
    let now = state.timers.borrow().now_ms as f64 / 1000.0;
    Some(f(now, state))
}

/// `time()`: the document time (seconds).
fn time(_t: &JsValue, _a: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let t = clock(ctx, |now, s| s.doc.borrow().smil_time(now));
    Ok(JsValue::from(t.unwrap_or(0.0)))
}

/// `paused()`: whether a script paused the timeline.
fn paused(_t: &JsValue, _a: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let p = clock(ctx, |now, s| s.doc.borrow().smil_paused(now));
    Ok(JsValue::from(p.unwrap_or(false)))
}

/// `set(time, paused)`: the document time is `time` from now on.
fn set(_t: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let time = args.first().cloned().unwrap_or_default().to_number(ctx)?;
    let paused = args.get(1).is_some_and(JsValue::to_boolean);
    clock(ctx, |now, s| {
        s.doc.borrow_mut().set_smil_clock(now, time, paused)
    });
    Ok(JsValue::undefined())
}
