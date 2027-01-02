//! E52-M2 DOM traversal: `document.createNodeIterator` / `createTreeWalker`.
//!
//! The interface objects and the constants; the algorithms are in `html.js`. Where a
//! `NodeIterator` is the document keeps, for it moves when nodes are removed (E230-M4).

use boa_engine::class::{Class, ClassBuilder};
use boa_engine::{
    js_string, Context, Finalize, JsData, JsNativeError, JsObject, JsResult, JsValue, Trace,
};

use super::wrap_node;

// --- NodeFilter constants -------------------------------------------------

pub(crate) const SHOW_ALL: u32 = 0xFFFF_FFFF;
pub(crate) const SHOW_ELEMENT: u32 = 0x1;
pub(crate) const SHOW_TEXT: u32 = 0x4;
pub(crate) const SHOW_COMMENT: u32 = 0x80;

pub(crate) const FILTER_ACCEPT: i32 = 1;
pub(crate) const FILTER_REJECT: i32 = 2;
pub(crate) const FILTER_SKIP: i32 = 3;

// --- NodeIterator ---------------------------------------------------------

/// E230-M4: the document keeps where it is (`Document::walk`) as long as this is there.
#[derive(Trace, Finalize, JsData)]
pub(crate) struct NodeIterator {
    #[unsafe_ignore_trace]
    object: std::sync::Arc<()>,
}

impl Class for NodeIterator {
    const NAME: &'static str = "NodeIterator";
    const LENGTH: usize = 0;

    fn data_constructor(_t: &JsValue, _a: &[JsValue], _c: &mut Context) -> JsResult<Self> {
        Err(JsNativeError::typ()
            .with_message("Illegal constructor")
            .into())
    }

    // Its members are in `html.js`.
    fn init(_class: &mut ClassBuilder<'_>) -> JsResult<()> {
        Ok(())
    }
}

/// `iterator(root)`: a new one, of the calling realm.
pub(crate) fn iterator(_t: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let root = super::node::arg_node(args, 0)?;
    let object = Default::default();
    root.shared.borrow_mut().walk(root.id, &object);
    Ok(NodeIterator::from_data(NodeIterator { object }, ctx)?.into())
}

/// `walk(root, iterator)`: the node it is at, and whether it is before that.
/// `walk(root, iterator, node, before)`: it is there now.
// shortcut: starts anew once its root is in another document; take it along if pages need that.
pub(crate) fn walk(_t: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let root = super::node::arg_node(args, 0)?;
    let it = args.get(1).and_then(JsValue::as_object);
    let object = it.and_then(|o| o.downcast_ref::<NodeIterator>().map(|i| i.object.clone()));
    let object = object.ok_or_else(|| super::type_err("not a NodeIterator"))?;
    if args.len() > 2 {
        let node = super::node::arg_node(args, 2)?;
        let mut doc = root.shared.borrow_mut();
        let walk = doc.walk(root.id, &object);
        (walk.node, walk.before) = (node.id, args.get(3).is_some_and(JsValue::to_boolean));
        return Ok(JsValue::undefined());
    }
    let walk = root.shared.borrow_mut().walk(root.id, &object).clone();
    let node = wrap_node(walk.node, ctx)?;
    Ok(boa_engine::object::builtins::JsArray::from_iter([node.into(), walk.before.into()], ctx).into())
}

// --- TreeWalker -----------------------------------------------------------

/// E123-M2: the interface object only (`html.js` makes the walkers).
#[derive(Trace, Finalize, JsData)]
pub(crate) struct TreeWalker;

impl Class for TreeWalker {
    const NAME: &'static str = "TreeWalker";
    const LENGTH: usize = 0;

    fn data_constructor(_t: &JsValue, _a: &[JsValue], _c: &mut Context) -> JsResult<Self> {
        Err(JsNativeError::typ()
            .with_message("Illegal constructor")
            .into())
    }

    // E123-M2: its members and `createTreeWalker` are in `html.js`.
    fn init(_class: &mut ClassBuilder<'_>) -> JsResult<()> {
        Ok(())
    }
}

/// Build the `NodeFilter` global: the `SHOW_*` / `FILTER_*` constants.
pub(crate) fn build_node_filter(ctx: &mut Context) -> JsObject {
    use boa_engine::object::ObjectInitializer;
    use boa_engine::property::Attribute;
    let attr = Attribute::READONLY | Attribute::ENUMERABLE;
    ObjectInitializer::new(ctx)
        .property(js_string!("SHOW_ALL"), SHOW_ALL, attr)
        .property(js_string!("SHOW_ELEMENT"), SHOW_ELEMENT, attr)
        .property(js_string!("SHOW_ATTRIBUTE"), 0x2, attr) // E123-M2: the rest
        .property(js_string!("SHOW_TEXT"), SHOW_TEXT, attr)
        .property(js_string!("SHOW_CDATA_SECTION"), 0x8, attr)
        .property(js_string!("SHOW_ENTITY_REFERENCE"), 0x10, attr)
        .property(js_string!("SHOW_ENTITY"), 0x20, attr)
        .property(js_string!("SHOW_PROCESSING_INSTRUCTION"), 0x40, attr)
        .property(js_string!("SHOW_COMMENT"), SHOW_COMMENT, attr)
        .property(js_string!("SHOW_DOCUMENT"), 0x100, attr)
        .property(js_string!("SHOW_DOCUMENT_TYPE"), 0x200, attr)
        .property(js_string!("SHOW_DOCUMENT_FRAGMENT"), 0x400, attr)
        .property(js_string!("SHOW_NOTATION"), 0x800, attr)
        .property(js_string!("FILTER_ACCEPT"), FILTER_ACCEPT, attr)
        .property(js_string!("FILTER_REJECT"), FILTER_REJECT, attr)
        .property(js_string!("FILTER_SKIP"), FILTER_SKIP, attr)
        .build()
}
