//! E108-M2: the members of `window`, `navigator`, `performance` and `document`
//! that need nothing of the engine, in `window.js`.

use boa_engine::object::ObjectInitializer;
use boa_engine::property::Attribute;
use boa_engine::{js_string, Context, JsResult, JsValue, NativeFunction};

use super::DomState;

const SHIM: &str = include_str!("window.js");

/// Evaluate `window.js`. Runs after `view::install`.
pub(crate) fn install(ctx: &mut Context) {
    if let Err(e) = try_install(ctx) {
        debug_assert!(false, "window shim failed: {e}");
    }
}

fn try_install(ctx: &mut Context) -> JsResult<()> {
    let shim = ctx.eval_shared(SHIM)?;
    let shim = shim.as_callable().ok_or_else(|| super::type_err("window shim is not a function"))?;
    let cores = std::thread::available_parallelism().map_or(1, |n| n.get() as u32);
    let touch_points = if super::view::touch_screen(ctx) { 10 } else { 0 }; // E177-M3
    let native = ObjectInitializer::new(ctx)
        .function(NativeFunction::from_fn_ptr(super::report::report_error), js_string!("report"), 1)
        .function(NativeFunction::from_fn_ptr(event), js_string!("event"), 0)
        .function(NativeFunction::from_fn_ptr(manual_scroll), js_string!("manualScroll"), 1)
        .function(NativeFunction::from_fn_ptr(crate::frames::open), js_string!("open"), 2) // E233-M4
        .function(NativeFunction::from_fn_ptr(crate::frames::stop), js_string!("stop"), 0)
        .function(NativeFunction::from_fn_ptr(crate::frames::activation), js_string!("activation"), 1) // E195
        .function(NativeFunction::from_fn_ptr(crate::frames::like_top), js_string!("likeTop"), 0)
        .function(NativeFunction::from_fn_ptr(picker), js_string!("picker"), 1)
        .property(js_string!("cores"), cores, Attribute::all())
        .property(js_string!("touchPoints"), touch_points, Attribute::all())
        .build();
    shim.call(&JsValue::undefined(), &[native.into()], ctx).map(drop)
}

/// E180-M1: `manualScroll(manual)`: `history.scrollRestoration` was set; `manualScroll()`:
/// whether the entry that is shown has it (E233-M2).
fn manual_scroll(_t: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    super::navigation::active(ctx)?;
    let new = args.first().map(JsValue::to_boolean);
    let nav = crate::frames::spot(ctx.realm()).0;
    let manual = crate::frames::joint(ctx.realm(), |j| {
        let entry = j.shown_mut(nav)?;
        entry.manual = new.unwrap_or(entry.manual);
        Some(entry.manual)
    });
    if let Some(new) = new {
        super::navigation::request(ctx, crate::HostRequest::ManualScroll(new));
    }
    Ok(manual.flatten().unwrap_or(false).into())
}

/// E195-M2: `picker(select)`: show its options.
// shortcut: a frame's request is dropped (`frames::navigate`), so nothing opens in one; pass
// it on when a framed page needs it.
fn picker(_t: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let id = super::node::arg_node(args, 0)?.id;
    super::navigation::request(ctx, crate::HostRequest::Picker(id));
    Ok(JsValue::undefined())
}

/// `window.event`.
fn event(_t: &JsValue, _a: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let host = ctx.realm().host_defined();
    let event = host.get::<DomState>().and_then(|s| s.event.borrow().clone());
    Ok(event.map_or(JsValue::undefined(), JsValue::from))
}
