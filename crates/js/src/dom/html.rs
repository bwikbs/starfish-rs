//! E108-M1: the members of the HTML element interfaces, in `html.js`.

use boa_engine::object::ObjectInitializer;
use boa_engine::property::Attribute;
use boa_engine::object::builtins::JsArray;
use boa_engine::{js_string, Context, JsObject, JsResult, JsString, JsValue, NativeFunction};

use std::collections::HashMap;

use starfish_dom::{Document, NodeId};

use super::NodeHandle;

const SHIM: &str = include_str!("html.js");

/// Evaluate `html.js`. Runs after `interfaces::install`.
/// Gives what `options.js` shares.
pub(crate) fn install(ctx: &mut Context, document: &JsObject) -> JsResult<JsValue> {
    let shim = ctx.eval_shared(SHIM)?;
    let shim = shim.as_callable().ok_or_else(|| super::type_err("html shim is not a function"))?;
    let handlers = super::handler::names(ctx);
    // E124-M1: this realm's two stores, which `html.js` wraps (or shares a
    // same-origin parent's).
    let (local, session) =
        super::storage::maps(ctx).ok_or_else(|| super::type_err("no DOM state"))?;
    let local = super::storage::build_storage_object(local, ctx);
    let session = super::storage::build_storage_object(session, ctx);
    let mut native = ObjectInitializer::new(ctx);
    native
        .property(js_string!("localStorage"), local, Attribute::all())
        .property(js_string!("sessionStorage"), session, Attribute::all())
        .function(super::on_arg(submit), js_string!("submit"), 1)
        .function(NativeFunction::from_fn_ptr(super::url::param), js_string!("param"), 2) // E147-M7
        .function(super::on_arg(super::handler::get), js_string!("handler"), 2) // E108-M2
        .function(super::on_arg(super::handler::set), js_string!("setHandler"), 3)
        .property(js_string!("handlers"), handlers, Attribute::all())
        .function(NativeFunction::from_fn_ptr(on_element), js_string!("onElement"), 1) // E108-M5
        .function(NativeFunction::from_fn_ptr(on_user), js_string!("onUser"), 1) // E153-M9
        .function(super::on_arg(open_in), js_string!("openIn"), 2) // E143-M3
        .function(NativeFunction::from_fn_ptr(follow), js_string!("follow"), 1) // E233-M4
        .function(super::on_arg(top_layer), js_string!("topLayer"), 2)
        .function(NativeFunction::from_fn_ptr(super::script::is_async), js_string!("isAsync"), 2)
        .function(super::on_arg(popover), js_string!("popover"), 2) // E154-M4
        .function(super::on_arg(inert), js_string!("inert"), 1)
        .function(NativeFunction::from_fn_ptr(crate::frames::activation), js_string!("activation"), 1) // E195
        .function(super::on_arg(delegating), js_string!("delegating"), 1)
        .function(NativeFunction::from_fn_ptr(super::parser::parse_unsafe), js_string!("parseUnsafe"), 1) // E230-M1
        .function(super::on_arg(super::node::get_html), js_string!("getHTML"), 3)
        .function(NativeFunction::from_fn_ptr(super::traversal::iterator), js_string!("iterator"), 1) // E230-M4
        .function(super::on_arg(super::traversal::walk), js_string!("walk"), 2)
        .function(super::on_arg(shadow_flag), js_string!("shadowFlag"), 2)
        .function(super::on_arg(super::view::boxes_of), js_string!("boxes"), 1) // E153-M2
        .function(NativeFunction::from_fn_ptr(super::node::move_before), js_string!("moveBefore"), 3) // E232-M2
        .function(super::on_arg(reset), js_string!("reset"), 1) // E114-M3
        .function(NativeFunction::from_fn_ptr(super::custom_elements::forms), js_string!("customForms"), 0) // E154-M3
        .function(super::on_arg(list_version), js_string!("listVersion"), 2) // E146-M2
        .function(NativeFunction::from_fn_ptr(named), js_string!("named"), 2) // E144-M6
        .function(super::on_arg(tokens), js_string!("tokens"), 2) // E146-M4
        .function(super::on_arg(kids), js_string!("kids"), 2)
        .function(super::on_arg(rows), js_string!("rows"), 1)
        .function(super::on_arg(version), js_string!("version"), 1) // E123-M1
        .function(NativeFunction::from_fn_ptr(is_node), js_string!("isNode"), 1)
        .function(
            super::on_arg(indeterminate),
            js_string!("indeterminate"),
            2,
        );
    let native = native.build();
    for (name, f) in super::live::NATIVES {
        let f = NativeFunction::from_fn_ptr(f).to_js_function(ctx.realm());
        native.create_data_property_or_throw(JsString::from(name), f, ctx)?; // E146-M8
    }
    shim.call(&JsValue::undefined(), &[document.clone().into(), native.into()], ctx)
}

/// E108-M5: `onElement(f)`: `f(details, open)` runs when a `<details>` opens or
/// closes. E143-M2: and `f(element)` when a media element, a `<source>` or a
/// `<track>` comes into a tree or gets a `src`; gives back the hook before.
pub(crate) fn on_element(
    _this: &JsValue,
    args: &[JsValue],
    ctx: &mut Context,
) -> JsResult<JsValue> {
    let hook = args.first().and_then(JsValue::as_object).filter(|f| f.is_callable());
    if let Some(state) = ctx.realm().host_defined().get::<super::DomState>() {
        let before = std::mem::replace(&mut *state.toggle_hook.borrow_mut(), hook);
        return Ok(before.map_or_else(JsValue::undefined, JsValue::from));
    }
    Ok(JsValue::undefined())
}

/// E153-M9: `onUser(f)`: `f(what, node, …)` does what the user asked for, once the page let it.
fn on_user(_this: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let hook = args.first().and_then(JsValue::as_object).filter(|f| f.is_callable());
    if let Some(state) = ctx.realm().host_defined().get::<super::DomState>() {
        *state.user_hook.borrow_mut() = hook;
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

/// E154-M4: `popover(element, open, from)`: what `:popover-open` matches, and (E227-M6) the
/// element it was opened from.
fn popover(_this: &JsValue, args: &[JsValue], _ctx: &mut Context) -> JsResult<JsValue> {
    let h = NodeHandle::from_this(args.first().unwrap_or(&JsValue::undefined()))?;
    let on = args.get(1).is_some_and(JsValue::to_boolean);
    let from = args.get(2).and_then(|a| NodeHandle::from_this(a).ok()).filter(|f| std::rc::Rc::ptr_eq(&f.shared, &h.shared));
    let mut doc = h.shared.borrow_mut();
    doc.set_implicit_anchor(h.id, from.map(|f| f.id));
    doc.set_popover_open(h.id, on);
    Ok(JsValue::undefined())
}

/// E108-M5: `inert(node)`: whether it is inert.
fn inert(_this: &JsValue, args: &[JsValue], _ctx: &mut Context) -> JsResult<JsValue> {
    let h = NodeHandle::from_this(args.first().unwrap_or(&JsValue::undefined()))?;
    let inert = h.shared.borrow().is_inert(h.id);
    Ok(inert.into())
}

/// E194-M1: `delegating(host)`: its shadow root, if that delegates the focus.
fn delegating(_this: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let h = NodeHandle::from_this(args.first().unwrap_or(&JsValue::undefined()))?;
    let root = {
        let doc = h.shared.borrow();
        doc.shadow_root(h.id).filter(|_| doc.delegates_focus(h.id))
    };
    match root {
        Some(id) => Ok(super::wrap_node(id, ctx)?.into()),
        None => Ok(JsValue::null()),
    }
}

/// E230-M1: `shadowFlag(root, name)`: what it was made with.
fn shadow_flag(_this: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let h = NodeHandle::from_this(args.first().unwrap_or(&JsValue::undefined()))?;
    let name = super::node::arg_str(args, 1, ctx)?;
    let flags = h.shared.borrow().shadow_flags(h.id);
    Ok(if name == "clonable" { flags.clonable } else { flags.serializable }.into())
}

/// E146-M2: `listVersion(node, class)`: `Document::list_version` of its document.
fn list_version(_this: &JsValue, args: &[JsValue], _ctx: &mut Context) -> JsResult<JsValue> {
    let h = super::node::arg_node(args, 0)?;
    let class = args.get(1).is_some_and(JsValue::to_boolean);
    let version = h.shared.borrow().list_version(class);
    Ok((version as f64).into())
}

/// E123-M1: `version(node)`: a number that changes when its document does.
pub(crate) fn version(_this: &JsValue, args: &[JsValue], _ctx: &mut Context) -> JsResult<JsValue> {
    let h = NodeHandle::from_this(args.first().unwrap_or(&JsValue::undefined()))?;
    let v = h.shared.borrow().mutation_version();
    Ok((v as f64).into())
}

/// E146-M4: `tokens(element, attribute)`: its different words (DOM "ordered set").
fn tokens(_this: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let h = super::node::arg_node(args, 0)?;
    let attr = super::node::arg_str(args, 1, ctx)?;
    let mut words: Vec<&str> = Vec::new();
    let doc = h.shared.borrow();
    for word in doc.get_attribute(h.id, &attr).unwrap_or_default().split_ascii_whitespace() {
        if !words.contains(&word) {
            words.push(word);
        }
    }
    let words = words.into_iter().map(|w| JsString::from(w).into());
    Ok(JsArray::from_iter(words, ctx).into())
}

/// E146-M4: the child HTML elements of `at` with one of the local names, each with it.
fn named_kids(
    ctx: &Context,
    h: &NodeHandle,
    at: NodeId,
    names: &[&str],
) -> Vec<(NodeId, String)> {
    let kids = h.shared.borrow().children(at);
    let host = ctx.realm().host_defined();
    let Some(state) = host.get::<super::DomState>() else { return Vec::new() };
    let xhtml = super::interfaces::XHTML_NS;
    let local = |&c: &NodeId| {
        let doc = h.shared.borrow();
        let tag = doc.tag_name(c)?;
        if !tag.contains(':') {
            // (A prefix needs a colon: the name is the local one.)
            let html = || match state.element_ns.borrow().get(&c.index()) {
                Some(ns) => ns == xhtml,
                None => doc.namespace(c) == xhtml,
            };
            return (names.contains(&tag) && html()).then(|| (c, tag.to_string()));
        }
        let el = NodeHandle { shared: h.shared.clone(), id: c };
        let (ns, _, local) = super::members::element_names(ctx, &el);
        (ns == xhtml && names.contains(&&*local)).then_some((c, local))
    };
    kids.iter().filter_map(local).collect()
}

/// `kids(node, …names)`: them.
fn kids(_this: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let h = super::node::arg_node(args, 0)?;
    let names: Vec<String> =
        (1..args.len()).map(|i| super::node::arg_str(args, i, ctx)).collect::<JsResult<_>>()?;
    let names: Vec<&str> = names.iter().map(|n| &**n).collect();
    let found: Vec<NodeId> = named_kids(ctx, &h, h.id, &names).into_iter().map(|k| k.0).collect();
    super::node::nodes_to_array(&found, ctx)
}

/// `rows(table)`: its rows, those of the head first, those of the foot last (HTML
/// "table.rows").
fn rows(_this: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let h = super::node::arg_node(args, 0)?;
    let mut rows = Vec::new();
    for parts in [&["thead"][..], &["tr", "tbody"], &["tfoot"]] {
        for (part, name) in named_kids(ctx, &h, h.id, parts) {
            match &*name {
                "tr" => rows.push(part),
                _ => rows.extend(named_kids(ctx, &h, part, &["tr"]).into_iter().map(|k| k.0)),
            }
        }
    }
    super::node::nodes_to_array(&rows, ctx)
}

/// Whether the argument is a node, and not just an object with the prototype of one.
fn is_node(_this: &JsValue, args: &[JsValue], _ctx: &mut Context) -> JsResult<JsValue> {
    Ok(NodeHandle::from_this(args.first().unwrap_or(&JsValue::undefined())).is_ok().into())
}

/// E144-M6: `named(document, name)`: what `window[name]` finds: `undefined`, the
/// element, or an array of several.
fn named(_this: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let h = super::node::arg_node(args, 0)?;
    let name = super::node::arg_str(args, 1, ctx)?;
    if name.is_empty() {
        return Ok(JsValue::undefined());
    }
    let found = {
        let host = ctx.realm().host_defined();
        let state = host.get::<super::DomState>();
        state.map(|s| s.named.borrow_mut().find(&h.shared, &name, true, true)).unwrap_or_default()
    };
    match found[..] {
        [] => Ok(JsValue::undefined()),
        [one] => Ok(super::wrap_node(one, ctx)?.into()),
        _ => super::node::nodes_to_array(&found, ctx),
    }
}

/// E144-M11: which elements of the document have which `id` or `name`. Kept over
/// changes of the tree: a script that appends to the element of a global each time
/// around a loop must not look through the document each time.
// E146-M2: of all names at once, for a page asks for many. E146-M7: one that is
// found to have left the document is dropped (a page that renders again and again
// leaves many), and comes back when it is put in.
#[derive(Default)]
pub(crate) struct NameIndex {
    ids: HashMap<String, Vec<NodeId>>,
    /// Of the elements a name of the window finds.
    names: HashMap<String, Vec<NodeId>>,
}

/// Whether `n` is in the tree of the document (not in a shadow tree).
fn in_document(doc: &Document, n: NodeId) -> bool {
    let up = |&n: &NodeId| doc.parent(n).filter(|_| doc.shadow_mode(n).is_none());
    std::iter::successors(Some(n), up).last() == Some(doc.root())
}

fn has_name(doc: &Document, n: NodeId) -> bool {
    matches!(doc.tag_name(n), Some("embed" | "form" | "img" | "object"))
}

impl NameIndex {
    fn add(&mut self, doc: &Document, n: NodeId) {
        for (attr, list) in [("id", &mut self.ids), ("name", &mut self.names)] {
            let Some(name) = doc.get_attribute(n, attr) else { continue };
            if attr == "name" && !has_name(doc, n) {
                continue;
            }
            let Some(with) = list.get_mut(name) else {
                list.insert(name.to_string(), vec![n]);
                continue;
            };
            with.push(n);
            // Those nobody asks for: looked at each time there are twice as many.
            if with.len() >= 16 && with.len().is_power_of_two() {
                with.sort_unstable_by_key(|n| n.index());
                with.dedup();
                with.retain(|&n| doc.get_attribute(n, attr) == Some(name) && in_document(doc, n));
            }
        }
    }

    fn update(&mut self, shared: &super::SharedDoc) {
        let news = shared.borrow_mut().take_renamed();
        let doc = &*shared.borrow();
        let Some((known, nodes)) = news else {
            *self = NameIndex::default();
            return super::document::descendants(doc, doc.root()).for_each(|n| self.add(doc, n));
        };
        (known..doc.node_count()).for_each(|n| self.add(doc, NodeId::from_index(n)));
        for (n, placed) in nodes {
            self.add(doc, n);
            if placed {
                super::document::descendants(doc, n).for_each(|n| self.add(doc, n));
            }
        }
    }

    /// The elements of the document with the id `name`, or (`named`) that `name`
    /// names in the window, in tree order: all of them, or the first.
    fn find(
        &mut self,
        shared: &super::SharedDoc,
        name: &str,
        named: bool,
        all: bool,
    ) -> Vec<NodeId> {
        self.update(shared);
        let doc = &*shared.borrow();
        let mut found = None;
        let lists = [("id", &mut self.ids), ("name", &mut self.names)];
        for (attr, list) in lists.into_iter().take(if named { 2 } else { 1 }) {
            let Some(with) = list.get_mut(name) else { continue };
            let mut i = 0;
            while let Some(&n) = with.get(i) {
                if doc.get_attribute(n, attr) != Some(name) || !in_document(doc, n) {
                    with.swap_remove(i);
                } else if found.is_some_and(|f| f != n) {
                    // More than one: the tree says which comes first.
                    let is = |n, attr| doc.get_attribute(n, attr) == Some(name);
                    let fits =
                        |&n: &NodeId| is(n, "id") || named && has_name(doc, n) && is(n, "name");
                    let limit = if all { usize::MAX } else { 1 };
                    let tree = super::document::descendants(doc, doc.root());
                    return tree.filter(fits).take(limit).collect();
                } else if i > 0 {
                    with.swap_remove(i); // listed twice
                } else {
                    (found, i) = (Some(n), 1);
                }
            }
        }
        found.into_iter().collect()
    }
}

/// E146-M2: the elements below `h` whose `id` is `id`, in tree order: all of them,
/// or the first.
pub(crate) fn by_id(ctx: &Context, h: &NodeHandle, id: &str, all: bool) -> Vec<NodeId> {
    let host = ctx.realm().host_defined();
    let root = h.shared.borrow().root();
    // (Other trees are small, and may share their ids with many of their kind.)
    if let Some(state) = host.get::<super::DomState>().filter(|_| h.id == root) {
        return state.named.borrow_mut().find(&h.shared, id, false, all);
    }
    let doc = h.shared.borrow();
    let fits = |&n: &NodeId| doc.get_attribute(n, "id") == Some(id);
    let limit = if all { usize::MAX } else { 1 };
    super::document::descendants(&doc, h.id).filter(fits).take(limit).collect()
}

/// E114-M3: `reset(control)`: its reset algorithm.
fn reset(_this: &JsValue, args: &[JsValue], _ctx: &mut Context) -> JsResult<JsValue> {
    let h = NodeHandle::from_this(args.first().unwrap_or(&JsValue::undefined()))?;
    h.shared.borrow_mut().reset_control(h.id);
    Ok(JsValue::undefined())
}

/// E114-M3: `indeterminate(input)`: its flag; `indeterminate(input, on)`
/// sets it.
fn indeterminate(_this: &JsValue, args: &[JsValue], _ctx: &mut Context) -> JsResult<JsValue> {
    let h = NodeHandle::from_this(args.first().unwrap_or(&JsValue::undefined()))?;
    if let Some(on) = args.get(1) {
        h.shared
            .borrow_mut()
            .set_indeterminate(h.id, on.to_boolean());
        return Ok(JsValue::undefined());
    }
    let on = h.shared.borrow().indeterminate(h.id);
    Ok(on.into())
}

/// E143-M3: `openIn(target, url)`: load it in the frame `target` names.
fn open_in(_this: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let target = super::node::arg_str(args, 0, ctx)?;
    let url = super::node::arg_str(args, 1, ctx)?;
    let found = starfish_net::Url::parse(&url)
        .is_ok_and(|url| crate::frames::open_in(ctx, &target, url, None, false));
    Ok(found.into())
}

/// E233-M4: `follow(url)`: go there, from a link.
fn follow(_this: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    if let Ok(url) = starfish_net::Url::parse(&super::node::arg_str(args, 0, ctx)?) {
        super::navigation::follow(ctx, url);
    }
    Ok(JsValue::undefined())
}

/// `submit(form or submitter)`: the embedder navigates.
fn submit(_this: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let id = NodeHandle::from_this(args.first().unwrap_or(&JsValue::undefined()))?.id;
    super::navigation::request(ctx, crate::HostRequest::Submit(id));
    Ok(JsValue::undefined())
}

#[cfg(test)]
mod e114_tests {
    use std::rc::Rc;

    use starfish_net::{RouterLoader, Url};

    /// Console lines of `js` run after `body`.
    fn run(body: &str, js: &str) -> Vec<String> {
        let mut doc = starfish_html::parse(&format!("<body>{body}<script>{js}</script>"));
        let base = Url::parse("http://page.test/index.html").unwrap();
        let loader = RouterLoader::new();
        let out = crate::run_scripts(&mut doc, &base, &loader, Rc::new(Vec::new()), 800.0);
        assert!(out.errors.is_empty(), "script errors: {:?}", out.errors);
        out.console.iter().map(|m| m.text.clone()).collect()
    }

    #[test]
    fn value_modes() {
        let body = "<input id=c type=checkbox><input id=h type=hidden value=x>\
                    <input id=f type=file><input id=n type=number>\
                    <textarea id=t></textarea>";
        let js = "const g = (x) => document.getElementById(x);\
            const c = g('c'), h = g('h'), f = g('f'), n = g('n'), t = g('t');\
            console.log(c.value, h.value, JSON.stringify(f.value));\
            c.value = 'v'; h.value = 'y'; f.value = '';\
            console.log(c.getAttribute('value'), h.getAttribute('value'));\
            try { f.value = 'a'; } catch (e) { console.log(e.name); }\
            n.value = '1e'; console.log(JSON.stringify(n.value));\
            t.value = 'a\\r\\nb\\rc'; console.log(JSON.stringify(t.value));";
        assert_eq!(
            run(body, js),
            [
                "on x \"\"",
                "v y",
                "InvalidStateError",
                "\"\"",
                "\"a\\nb\\nc\""
            ]
        );
    }

    #[test]
    fn reset_fires_then_puts_the_defaults_back() {
        let body = "<form id=f><input id=i value=a><input id=c type=checkbox checked>\
                    <textarea id=t>x</textarea></form><input id=o form=f value=b>";
        let js = "const g = (x) => document.getElementById(x);\
            const f = g('f'), i = g('i'), c = g('c'), t = g('t'), o = g('o');\
            i.value = 'typed'; c.checked = false; t.value = 'y'; o.value = 'z';\
            f.addEventListener('reset', (e) => { console.log(e.type, e.cancelable, e.isTrusted); e.preventDefault(); }, { once: true });\
            f.reset(); console.log(i.value, c.checked, t.value, o.value);\
            f.reset(); console.log(i.value, c.checked, t.value, o.value);";
        assert_eq!(
            run(body, js),
            ["reset true true", "typed false y z", "a true x b"]
        );
    }

    #[test]
    fn indeterminate_is_the_state() {
        let body = "<input id=c type=checkbox><input id=r type=radio name=g>\
                    <input id=s type=radio name=g><progress id=p></progress>";
        let js = "const g = (x) => document.getElementById(x);\
            const c = g('c'), r = g('r'), s = g('s'), p = g('p');\
            const m = (e) => e.matches(':indeterminate');\
            console.log(c.indeterminate, m(c), m(r), m(p));\
            c.indeterminate = true; s.checked = true; p.setAttribute('value', '1');\
            console.log(c.indeterminate, m(c), m(r), m(p), c.hasAttribute('indeterminate'));";
        assert_eq!(
            run(body, js),
            ["false false true true", "true true false false false"]
        );
    }

    /// E146-M7: a page that renders again and again with the same ids.
    #[test]
    fn the_index_of_names_forgets_what_left() {
        let mut doc = starfish_html::parse("<body><div></div>");
        let body = crate::dom::document::descendants(&doc, doc.root()).last().expect("the div");
        let old = doc.create_element("p");
        doc.set_attribute(old, "id", "old");
        let inner = doc.create_element("b");
        doc.set_attribute(inner, "id", "inner");
        doc.append_child(old, inner);
        let doc: crate::dom::SharedDoc = std::rc::Rc::new(std::cell::RefCell::new(doc));
        let mut index = super::NameIndex::default();
        let mut find = |name: &str| index.find(&doc, name, false, false);
        for i in 0..300 {
            let mut d = doc.borrow_mut();
            let new = d.create_element("p");
            for name in ["same", "never"] {
                let e = d.create_element("b");
                d.set_attribute(e, "id", name);
                d.append_child(new, e);
            }
            d.children(body).into_iter().for_each(|c| d.detach(c));
            d.append_child(body, new);
            drop(d);
            assert_eq!(find("same").len(), 1, "{i}");
            assert!(find("old").is_empty());
            if i % 100 == 99 {
                // One it has dropped comes back with all that is in it.
                doc.borrow_mut().append_child(body, old);
                assert_eq!((find("old"), find("inner")), (vec![old], vec![inner]));
                doc.borrow_mut().detach(old);
            }
        }
        let most = index.ids.values().map(Vec::len).max();
        assert!(most < Some(16), "{most:?}");
    }
}
