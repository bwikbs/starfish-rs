//! E108-M1: the members of the HTML element interfaces, in `html.js`.

use boa_engine::object::ObjectInitializer;
use boa_engine::property::Attribute;
use boa_engine::object::builtins::JsArray;
use boa_engine::{js_string, Context, JsObject, JsResult, JsString, JsValue, NativeFunction, Source};

use starfish_dom::{Document, NodeId};

use super::NodeHandle;

const SHIM: &str = include_str!("html.js");

/// Evaluate `html.js`. Runs after `interfaces::install`.
pub(crate) fn install(ctx: &mut Context, document: &JsObject) -> JsResult<()> {
    let shim = ctx.eval(Source::from_bytes(SHIM))?;
    let shim = shim.as_callable().ok_or_else(|| super::type_err("html shim is not a function"))?;
    let handlers = super::handler::names(ctx);
    // E124-M1: this realm's two stores, which `html.js` wraps (or shares a
    // same-origin parent's).
    let (local, session) =
        super::storage::maps(ctx).ok_or_else(|| super::type_err("no DOM state"))?;
    let local = super::storage::build_storage_object(local, ctx);
    let session = super::storage::build_storage_object(session, ctx);
    let native = ObjectInitializer::new(ctx)
        .property(js_string!("localStorage"), local, Attribute::all())
        .property(js_string!("sessionStorage"), session, Attribute::all())
        .function(super::on_arg(submit), js_string!("submit"), 1)
        .function(super::on_arg(super::handler::get), js_string!("handler"), 2) // E108-M2
        .function(super::on_arg(super::handler::set), js_string!("setHandler"), 3)
        .property(js_string!("handlers"), handlers, Attribute::all())
        .function(NativeFunction::from_fn_ptr(on_element), js_string!("onElement"), 1) // E108-M5
        .function(super::on_arg(open_in), js_string!("openIn"), 2) // E143-M3
        .function(super::on_arg(top_layer), js_string!("topLayer"), 2)
        .function(super::on_arg(inert), js_string!("inert"), 1)
        .function(super::on_arg(reset), js_string!("reset"), 1) // E114-M3
        .function(super::on_arg(list_version), js_string!("listVersion"), 2) // E146-M2
        .function(NativeFunction::from_fn_ptr(named), js_string!("named"), 2) // E144-M6
        .function(super::on_arg(tokens), js_string!("tokens"), 2) // E146-M4
        .function(super::on_arg(kids), js_string!("kids"), 2)
        .function(super::on_arg(rows), js_string!("rows"), 1)
        .function(super::on_arg(version), js_string!("version"), 1) // E123-M1
        .function(
            super::on_arg(indeterminate),
            js_string!("indeterminate"),
            2,
        )
        .build();
    shim.call(&JsValue::undefined(), &[document.clone().into(), native.into()], ctx).map(drop)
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
    let local = |&c: &NodeId| {
        let tag = h.shared.borrow().tag_name(c)?.to_string();
        if !tag.contains(':') && !names.contains(&&*tag) {
            return None; // (a prefix needs a colon)
        }
        let el = NodeHandle { shared: h.shared.clone(), id: c };
        let (ns, _, local) = super::members::element_names(ctx, &el);
        let html = ns == super::interfaces::XHTML_NS;
        (html && names.contains(&&*local)).then_some((c, local))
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
        let doc = h.shared.borrow();
        let mut index = host.get::<super::DomState>().map(|s| s.named.borrow_mut());
        let mut unkept = NameIndex::default();
        let fits = |n| {
            doc.get_attribute(n, "id") == Some(&name)
                || doc.get_attribute(n, "name") == Some(&name)
                    && matches!(doc.tag_name(n), Some("embed" | "form" | "img" | "object"))
        };
        index.as_deref_mut().unwrap_or(&mut unkept).find(&doc, h.id, &name, fits, true)
    };
    match found[..] {
        [] => Ok(JsValue::undefined()),
        [one] => Ok(super::wrap_node(one, ctx)?.into()),
        _ => super::node::nodes_to_array(&found, ctx),
    }
}

/// E144-M11: which nodes have which `id` or `name`. Kept over changes of the
/// tree: a script that appends to the element of a global each time around a loop
/// must not look through the document each time.
// E146-M2: of all names at once, for a page asks for many.
#[derive(Default)]
pub(crate) struct NameIndex {
    /// The list of [`Document::renamed`] the entries know, and how much of it.
    epoch: u32,
    seen: usize,
    /// How many nodes were looked at.
    nodes: u32,
    /// By name: the nodes that have it, or had it.
    names: std::collections::HashMap<String, Vec<NodeId>>,
}

impl NameIndex {
    fn update(&mut self, doc: &Document) {
        let (epoch, renamed) = doc.renamed();
        if self.epoch != epoch || self.nodes == 0 {
            *self = NameIndex { epoch, seen: renamed.len(), ..Default::default() };
        }
        let again = renamed[self.seen..].iter().copied().filter(|n| n.index() < self.nodes);
        for n in again.chain((self.nodes..doc.node_count()).map(NodeId::from_index)) {
            for name in ["id", "name"].into_iter().filter_map(|a| doc.get_attribute(n, a)) {
                match self.names.get_mut(name) {
                    Some(with) => with.push(n),
                    None => drop(self.names.insert(name.to_string(), vec![n])),
                }
            }
        }
        (self.nodes, self.seen) = (doc.node_count(), renamed.len());
    }

    /// The elements below `root` that `fits`, a test of an `id` or `name` that is
    /// `name`, in tree order: all of them, or the first.
    pub(crate) fn find(
        &mut self,
        doc: &Document,
        root: NodeId,
        name: &str,
        fits: impl Fn(NodeId) -> bool,
        all: bool,
    ) -> Vec<NodeId> {
        self.update(doc);
        let Some(with) = self.names.get_mut(name) else { return Vec::new() };
        with.sort_unstable_by_key(|n| n.index());
        with.dedup();
        with.retain(|&n| ["id", "name"].iter().any(|a| doc.get_attribute(n, a) == Some(name)));
        let shadow = |n| matches!(doc.kind(n), starfish_dom::NodeKind::ShadowRoot(_));
        let inside = |&n: &NodeId| {
            let up = |&n: &NodeId| doc.parent(n).filter(|_| !shadow(n));
            n != root && std::iter::successors(Some(n), up).any(|n| n == root)
        };
        let mut found: Vec<NodeId> = Vec::new();
        for n in with.iter().copied().filter(|&n| fits(n)).filter(inside) {
            found.push(n);
            if found.len() == 2 {
                let limit = if all { usize::MAX } else { 1 };
                let tree = super::document::descendants(doc, root);
                return tree.filter(|&n| fits(n)).take(limit).collect();
            }
        }
        found
    }
}

/// E146-M2: the elements below `h` whose `id` is `id`, in tree order: all of them,
/// or the first.
pub(crate) fn by_id(ctx: &Context, h: &NodeHandle, id: &str, all: bool) -> Vec<NodeId> {
    let host = ctx.realm().host_defined();
    let mut index = host.get::<super::DomState>().map(|s| s.named.borrow_mut());
    let mut unkept = NameIndex::default();
    let doc = h.shared.borrow();
    let fits = |n| doc.get_attribute(n, "id") == Some(id);
    index.as_deref_mut().unwrap_or(&mut unkept).find(&doc, h.id, id, fits, all)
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
        .is_ok_and(|url| crate::frames::open_in(ctx, &target, url, None));
    Ok(found.into())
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
}
