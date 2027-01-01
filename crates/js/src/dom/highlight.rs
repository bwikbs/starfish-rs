//! E222-M1: `CSS.highlights` (CSS Custom Highlight API 1). `highlight.js` has the interfaces;
//! what it registered goes to `Document::set_highlights`, where the painter finds it.

use boa_engine::object::builtins::JsArray;
use boa_engine::object::ObjectInitializer;
use boa_engine::{js_string, Context, JsResult, JsValue, NativeFunction};
use starfish_dom::{DocHighlight, HighlightRange, NodeId, Position};

use super::{geometry, range, NodeHandle};

const SHIM: &str = include_str!("highlight.js");

pub(crate) fn install(ctx: &mut Context) -> JsResult<()> {
    let shim = ctx.eval_shared(SHIM)?;
    let shim = shim.as_callable().ok_or_else(|| super::type_err("highlight shim is not a function"))?;
    let f = NativeFunction::from_fn_ptr;
    let native = ObjectInitializer::new(ctx)
        .function(f(set), js_string!("set"), 1)
        .function(f(at), js_string!("at"), 3)
        .build();
    shim.call(&JsValue::undefined(), &[native.into()], ctx).map(drop)
}

/// A range as the shim gives it: a `Range`, or the four values of a `StaticRange`. `None`
/// when it is in another document.
fn range_of(v: &JsValue, ctx: &mut Context) -> JsResult<Option<HighlightRange>> {
    if let Some((id, ..)) = range::points_of(v, ctx) {
        return Ok(Some(HighlightRange::Live(id)));
    }
    let parts = list(v, ctx)?;
    let shared = super::doc_state_shared(ctx)?;
    let mut point = |i: usize| -> JsResult<Option<Position>> {
        let node = NodeHandle::from_this(parts.get(i).unwrap_or(&JsValue::undefined()))?;
        let offset = parts.get(i + 1).cloned().unwrap_or_default().to_u32(ctx)?;
        Ok(std::rc::Rc::ptr_eq(&node.shared, &shared).then_some(Position { node: node.id, offset }))
    };
    Ok(point(0)?.zip(point(2)?).map(|(start, end)| HighlightRange::Static(start, end)))
}

fn list(v: &JsValue, ctx: &mut Context) -> JsResult<Vec<JsValue>> {
    let array = v.as_object().ok_or_else(|| super::type_err("not a list"))?;
    let array = JsArray::from_object(array.clone())?;
    (0..array.length(ctx)?).map(|i| array.get(i, ctx)).collect()
}

/// `set([[name, [range, …]], …])`: the highlights, the lowest first.
fn set(_t: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let mut out = Vec::new();
    for entry in list(args.first().unwrap_or(&JsValue::undefined()), ctx)? {
        let entry = list(&entry, ctx)?;
        let [name, of] = &*entry else { continue };
        let name = name.to_string(ctx)?.to_std_string_escaped();
        let mut ranges = Vec::new();
        for r in list(of, ctx)? {
            ranges.extend(range_of(&r, ctx)?);
        }
        out.push(DocHighlight { name, ranges });
    }
    super::doc_state_shared(ctx)?.borrow_mut().set_highlights(out);
    Ok(JsValue::undefined())
}

/// `at(range, x, y)`: whether text in the range is at that point of the window.
fn at(_t: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let range = range_of(args.first().unwrap_or(&JsValue::undefined()), ctx)?;
    let mut num = |i: usize| args.get(i).cloned().unwrap_or_default().to_number(ctx).map(|n| n as f32);
    let (x, y) = (num(1)?, num(2)?);
    let shared = super::doc_state_shared(ctx)?;
    let texts: Vec<(NodeId, u32, u32)> = {
        let doc = shared.borrow();
        let points = match range {
            Some(HighlightRange::Live(id)) => doc.range(id),
            Some(HighlightRange::Static(start, end)) => Some((start, end)),
            None => None,
        };
        points.map(|(start, end)| doc.text_in(start, end)).unwrap_or_default()
    };
    for (node, from, to) in texts {
        let boxes = geometry::range_boxes(ctx, ((node, from), (node, to)))?;
        if boxes.iter().any(|r| x >= r.x && x < r.x + r.width && y >= r.y && y < r.y + r.height) {
            return Ok(true.into());
        }
    }
    Ok(false.into())
}
