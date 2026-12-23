//! E146-M8: `HTMLCollection` and `NodeList` (DOM §4.2.10) as proxies: `html.js` has
//! the handler, with [`get`] and [`has`] of here for what a loop asks. The target
//! is an object with the list's prototype and expandos, and a [`List`].

use std::cell::RefCell;

use boa_engine::object::builtins::{JsArray, JsFunction};
use boa_engine::realm::Realm;
use boa_engine::{
    js_string, Context, Finalize, JsData, JsObject, JsResult, JsString, JsSymbol, JsValue, Trace,
};
use starfish_dom::NodeId;

use super::{type_err, wrap_node, DomState, NodeHandle, SharedDoc};

/// Where the nodes of a list are.
#[derive(Trace, Finalize)]
enum Items {
    /// The child nodes, or elements, of a node, and the realm of its document.
    Children { node: JsObject, elements: bool, home: boa_gc::GcRefCell<Realm> },
    /// Those there were (`querySelectorAll`).
    Fixed(Vec<JsObject>),
    /// What the function gives, as an array: the same one while they are the same.
    Read(JsFunction),
}

#[derive(Trace, Finalize, JsData)]
struct List {
    items: Items,
    /// An `HTMLCollection`: the ids and names of its elements are properties.
    #[unsafe_ignore_trace]
    named: bool,
    /// What a name gives, where that is not the first such element.
    by_name: Option<JsFunction>,
    /// Of `Children`: the document, the number of the child list (`child_list_number`)
    /// and the nodes, as last read.
    #[unsafe_ignore_trace]
    kept: RefCell<Option<(SharedDoc, u64, Vec<NodeId>)>>,
}

/// What `html.js` gave: the handler of the lists and `Reflect.get`.
#[derive(Clone, Trace, Finalize)]
pub(crate) struct Maker {
    handler: JsObject,
    get: JsFunction,
}

/// What `html.js` calls.
pub(crate) const NATIVES: [(&str, super::NativeFn); 9] = [
    ("lists", lists),
    ("list", list),
    ("listTarget", list_target),
    ("listGet", get),
    ("listHas", has),
    ("listLength", length),
    ("item", item),
    ("items", items),
    ("namedItem", named),
];

thread_local! {
    /// The key a proxy gives its target for.
    static TARGET: JsSymbol = JsSymbol::new(None).expect("a symbol");
}

fn maker(ctx: &Context) -> Option<Maker> {
    ctx.realm().host_defined().get::<DomState>()?.list_maker.borrow().clone()
}

/// `lists(handler, Reflect.get)`: how to make lists in this realm.
fn lists(_t: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let object = |i: usize| args.get(i).and_then(JsValue::as_object);
    let made = object(0).zip(object(1).and_then(JsFunction::from_object));
    let maker = made.map(|(handler, get)| Maker { handler, get });
    if let Some(state) = ctx.realm().host_defined().get::<DomState>() {
        *state.list_maker.borrow_mut() = maker;
    }
    Ok(JsValue::undefined())
}

fn make(
    items: Items,
    iface: &str,
    by_name: Option<JsFunction>,
    ctx: &mut Context,
) -> JsResult<JsObject> {
    let named = !iface.ends_with("NodeList");
    let list = List { items, named, by_name, kept: RefCell::default() };
    let proto = super::interfaces::proto(ctx, iface);
    let target = JsObject::from_proto_and_data(proto, list);
    // (None yet: the shims are not all there.)
    let Some(maker) = maker(ctx) else { return Ok(target) };
    let proxy = ctx.intrinsics().constructors().proxy().constructor();
    proxy.construct(&[target.into(), maker.handler.clone().into()], None, ctx)
}

/// `list(read, interface, byName)`: a live list of what `read()` gives. `byName(name)`:
/// its element of that name, if it is not the first one.
fn list(_t: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let function = |i: usize| args.get(i)?.as_object().and_then(JsFunction::from_object);
    let read = function(0).ok_or_else(|| type_err("not a function"))?;
    let iface = super::node::arg_str(args, 1, ctx)?;
    Ok(make(Items::Read(read), &iface, function(2), ctx)?.into())
}

/// A `NodeList` of `nodes` for good.
pub(crate) fn fixed(nodes: &[NodeId], ctx: &mut Context) -> JsResult<JsValue> {
    let nodes = nodes.iter().map(|&n| wrap_node(n, ctx)).collect::<JsResult<_>>()?;
    Ok(make(Items::Fixed(nodes), "NodeList", None, ctx)?.into())
}

/// `node.childNodes`, or `children` (`elements`): the same object each time.
pub(crate) fn children(this: &JsValue, elements: bool, ctx: &mut Context) -> JsResult<JsValue> {
    let h = NodeHandle::from_this(this)?;
    let key = (h.id.index(), elements);
    let known = |ctx: &Context| {
        let host = ctx.realm().host_defined();
        let state = host.get::<DomState>()?;
        let list = state.child_lists.borrow().get(&key).cloned();
        list
    };
    if let Some(list) = known(ctx) {
        return Ok(list.into());
    }
    let node = wrap_node(h.id, ctx)?;
    let iface = if elements { "HTMLCollection" } else { "NodeList" };
    let home = boa_gc::GcRefCell::new(ctx.realm().clone());
    let list = make(Items::Children { node, elements, home }, iface, None, ctx)?;
    if let Some(state) = ctx.realm().host_defined().get::<DomState>() {
        if state.list_maker.borrow().is_none() {
            return Ok(list.into());
        }
        state.child_lists.borrow_mut().insert(key, list.clone());
    }
    Ok(list.into())
}

/// The node of `children`'s `list` is in the document of the current realm now.
pub(crate) fn adopted(list: &JsObject, ctx: &mut Context) {
    let Ok(object) = target(Some(&list.clone().into()), ctx) else { return };
    let list = object.downcast_ref::<List>();
    if let Some(Items::Children { home, .. }) = list.as_ref().map(|l| &l.items) {
        *home.borrow_mut() = ctx.realm().clone();
    }
}

impl List {
    /// Run `f` on the children `h` has now.
    fn ids<R>(&self, h: &NodeHandle, elements: bool, f: impl FnOnce(&[NodeId]) -> R) -> R {
        let mut kept = self.kept.borrow_mut();
        let doc = h.shared.borrow();
        let same = kept.as_ref().is_some_and(|(of, number, _)| {
            std::rc::Rc::ptr_eq(of, &h.shared) && doc.child_list_number(h.id) == Some(*number)
        });
        if !same {
            drop(doc);
            let number = h.shared.borrow_mut().number_child_list(h.id);
            let doc = h.shared.borrow();
            let mut ids = kept.take().map(|k| k.2).unwrap_or_default();
            ids.clear();
            let all = std::iter::successors(doc.first_child(h.id), |&c| doc.next_sibling(c));
            ids.extend(all.filter(|&c| !elements || doc.tag_name(c).is_some()));
            *kept = Some((h.shared.clone(), number, ids));
        }
        f(&kept.as_ref().expect("read above").2)
    }

    /// The function to ask first: with no borrow of the list, for it may run what
    /// a page wrote.
    fn read(&self) -> Option<JsFunction> {
        match &self.items {
            Items::Read(read) => Some(read.clone()),
            _ => None,
        }
    }

    fn len(&self) -> JsResult<usize> {
        Ok(match &self.items {
            Items::Children { node, elements, .. } => {
                self.ids(&handle(node)?, *elements, <[_]>::len)
            }
            Items::Fixed(nodes) => nodes.len(),
            Items::Read(_) => 0,
        })
    }

    fn at(&self, i: usize, ctx: &mut Context) -> JsResult<Option<JsValue>> {
        Ok(match &self.items {
            Items::Children { node, elements, .. } => {
                match self.ids(&handle(node)?, *elements, |ids| ids.get(i).copied()) {
                    Some(id) => Some(wrap_node(id, ctx)?.into()),
                    None => None,
                }
            }
            Items::Fixed(nodes) => nodes.get(i).cloned().map(JsValue::from),
            Items::Read(_) => None,
        })
    }

    fn all(&self, ctx: &mut Context) -> JsResult<JsArray> {
        let nodes: Vec<JsValue> = match &self.items {
            Items::Children { node, elements, .. } => {
                let ids = self.ids(&handle(node)?, *elements, <[_]>::to_vec);
                let wrapped = ids.into_iter().map(|id| wrap_node(id, ctx).map(JsValue::from));
                wrapped.collect::<JsResult<_>>()?
            }
            Items::Fixed(nodes) => nodes.iter().cloned().map(JsValue::from).collect(),
            Items::Read(_) => Vec::new(),
        };
        Ok(JsArray::from_iter(nodes, ctx))
    }
}

fn handle(node: &JsObject) -> JsResult<NodeHandle> {
    let h = node.downcast_ref::<NodeHandle>().map(|h| h.clone());
    h.ok_or_else(|| type_err("not a DOM node"))
}

/// The target of the list `v`: itself, or that of the proxy.
fn target(v: Option<&JsValue>, ctx: &mut Context) -> JsResult<JsObject> {
    let illegal = || type_err("Illegal invocation");
    let object = v.and_then(JsValue::as_object).ok_or_else(illegal)?;
    if object.is::<List>() {
        return Ok(object);
    }
    let target = object.get(TARGET.with(JsSymbol::clone), ctx)?;
    target.as_object().filter(|t| t.is::<List>()).ok_or_else(illegal)
}

/// Run `f` on the list, in the realm of the document its node is in, or `g` on the
/// array it reads.
fn with_list<R>(
    v: Option<&JsValue>,
    ctx: &mut Context,
    f: impl FnOnce(&List, &mut Context) -> JsResult<R>,
    g: impl FnOnce(JsArray, &mut Context) -> JsResult<R>,
) -> JsResult<R> {
    let object = target(v, ctx)?;
    let list = || object.downcast_ref::<List>().ok_or_else(|| type_err("Illegal invocation"));
    let read = list()?.read();
    if let Some(read) = read {
        let made = read.call(&JsValue::undefined(), &[], ctx)?;
        let made = made.as_object().ok_or_else(|| type_err("not a list"))?;
        return g(JsArray::from_object(made)?, ctx);
    }
    let list = list()?;
    let Items::Children { home, .. } = &list.items else { return f(&list, ctx) };
    let realm = home.borrow().clone();
    let old = ctx.enter_realm(realm);
    let r = f(&list, ctx);
    ctx.enter_realm(old);
    r
}

fn len_of(v: Option<&JsValue>, ctx: &mut Context) -> JsResult<usize> {
    with_list(v, ctx, |l, _| l.len(), |a, ctx| Ok(a.length(ctx)? as usize))
}

fn at(v: Option<&JsValue>, i: usize, ctx: &mut Context) -> JsResult<JsValue> {
    let own = |l: &List, ctx: &mut Context| Ok(l.at(i, ctx)?.unwrap_or_default());
    with_list(v, ctx, own, |a, ctx| a.get(i, ctx))
}

fn all(v: Option<&JsValue>, ctx: &mut Context) -> JsResult<JsArray> {
    with_list(v, ctx, |l, ctx| l.all(ctx), |a, _| Ok(a))
}

/// The first element of the `HTMLCollection` with the id `name`, or HTML element with
/// that name.
fn by_name(v: Option<&JsValue>, name: &JsString, ctx: &mut Context) -> JsResult<JsValue> {
    let object = target(v, ctx)?;
    let own = object.downcast_ref::<List>().filter(|l| l.named).map(|l| l.by_name.clone());
    let Some(own) = own.filter(|_| !name.is_empty()) else { return Ok(JsValue::undefined()) };
    if let Some(own) = own {
        return own.call(&JsValue::undefined(), &[name.clone().into()], ctx);
    }
    let (name, all) = (name.to_std_string_escaped(), all(v, ctx)?);
    for i in 0..all.length(ctx)? {
        let v = all.get(i, ctx)?;
        let Ok(h) = NodeHandle::from_this(&v) else { continue };
        let is = |attr| h.shared.borrow().get_attribute(h.id, attr) == Some(&*name);
        let html = |ctx| super::members::element_names(ctx, &h).0 == super::interfaces::XHTML_NS;
        if is("id") || is("name") && html(ctx) {
            return Ok(v);
        }
    }
    Ok(JsValue::undefined())
}

/// An array index ("0", "17"), of a property key.
fn index(key: &JsString) -> Option<usize> {
    let s = key.as_str();
    let len = s.len();
    if len == 0 || len > 10 || len > 1 && s.get(0) == Some(u16::from(b'0')) {
        return None;
    }
    let digit = |c: u16| (48..58).contains(&c).then(|| u64::from(c) - 48);
    let n = s.iter().try_fold(0, |n, c| Some(n * 10 + digit(c)?))?;
    (n < u64::from(u32::MAX)).then_some(n as usize)
}

/// The `get` trap: `(target, key, receiver)`.
fn get(_t: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let key = args.get(1).cloned().unwrap_or_default();
    if let Some(name) = key.as_string() {
        if let Some(i) = index(&name) {
            return at(args.first(), i, ctx);
        }
        if name == js_string!("length") {
            return Ok((len_of(args.first(), ctx)? as u32).into());
        }
        if !target(args.first(), ctx)?.has_property(name.clone(), ctx)? {
            return by_name(args.first(), &name, ctx);
        }
    } else if key.as_symbol().is_some_and(|s| TARGET.with(|t| *t == s)) {
        return Ok(args.first().cloned().unwrap_or_default());
    }
    match maker(ctx) {
        Some(maker) => maker.get.call(&JsValue::undefined(), args, ctx),
        None => Ok(JsValue::undefined()),
    }
}

/// The `has` trap: `(target, key)`.
fn has(_t: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let key = args.get(1).cloned().unwrap_or_default();
    if let Some(i) = key.as_string().and_then(|k| index(&k)) {
        return Ok((i < len_of(args.first(), ctx)?).into());
    }
    let own = key.to_property_key(ctx)?;
    if target(args.first(), ctx)?.has_property(own, ctx)? {
        return Ok(true.into());
    }
    let Some(name) = key.as_string() else { return Ok(false.into()) };
    Ok((!by_name(args.first(), &name, ctx)?.is_undefined()).into())
}

/// `listTarget(list)`: the target of its proxy.
fn list_target(_t: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    Ok(target(args.first(), ctx)?.into())
}

/// `listLength(list)`.
fn length(_t: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    Ok((len_of(args.first(), ctx)? as u32).into())
}

/// `item(list, i)`: that node, or null.
fn item(_t: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let i = args.get(1).cloned().unwrap_or_default().to_u32(ctx)?;
    let v = at(args.first(), i as usize, ctx)?;
    Ok(if v.is_undefined() { JsValue::null() } else { v })
}

/// `items(list)`: an array of its nodes, not to be changed.
fn items(_t: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    Ok(all(args.first(), ctx)?.into())
}

/// `namedItem(list, name)`: that element, or `undefined`.
fn named(_t: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let name = args.get(1).cloned().unwrap_or_default().to_string(ctx)?;
    by_name(args.first(), &name, ctx)
}
