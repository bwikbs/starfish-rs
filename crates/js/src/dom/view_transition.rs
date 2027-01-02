//! E234-M5: view transitions of a document (CSS View Transitions 1 §7, 2 §7). The phases are in
//! `view_transition.js`; here the elements with a name are captured, the pseudo-elements made
//! and their styles kept as the new elements are. The painter makes the pictures
//! (`Painting::capture`).
// shortcut: the pseudo-elements of all groups are beside each other, and a name is that of the
// whole page; do `view-transition-group`, `::view-transition-group-children` and names by tree
// when a page nests them.

use std::any::Any;
use std::cell::RefCell;
use std::collections::HashMap;
use std::fmt::Write;
use std::rc::Rc;

use boa_engine::object::builtins::JsArray;
use boa_engine::object::{JsObject, ObjectInitializer};
use boa_engine::realm::Realm;
use boa_engine::{js_string, Context, JsArgs, JsData, JsResult, JsString, JsValue, NativeFunction};
use boa_gc::{Finalize, GcRefCell, Trace};
use starfish_css::{escape_ident, PseudoElement, Stylesheet, TransitionPseudo};
use starfish_dom::{Document, NodeId, ViewTransition};
use starfish_layout::{BoxKind, BoxStyleRef, Dimensions, LayoutBox, Map, Rects};
use starfish_style::{serialize, ComputedStyle, StyledTree, Viewport};

use super::shown::Shown;
use super::DomState;

const SHIM: &str = include_str!("view_transition.js");

/// The animations that are not those of a group. (The other fixed rules are in `ua.rs`.)
const KEYFRAMES: &str = "\
@keyframes -ua-view-transition-fade-out{to{opacity:0}}
@keyframes -ua-view-transition-fade-in{from{opacity:0}}
@keyframes -ua-mix-blend-mode-plus-lighter{from{mix-blend-mode:plus-lighter}to{mix-blend-mode:plus-lighter}}
";

/// What the group of an element takes from it.
#[derive(Clone, PartialEq, Default)]
struct Look {
    size: (f32, f32),
    transform: String,
    backdrop: String,
    /// The other declarations.
    rest: String,
}

#[derive(Default)]
struct Captured {
    name: String,
    classes: String,
    old: Option<(Look, Rc<dyn Any>)>,
    new: Option<(NodeId, Look)>,
    /// Its `::view-transition-new()`.
    shown: Option<NodeId>,
}

#[derive(Default, Trace, Finalize, JsData)]
struct Registry {
    step: GcRefCell<Option<JsObject>>,
    #[unsafe_ignore_trace]
    captured: RefCell<Vec<Captured>>,
    /// The size of the window then.
    #[unsafe_ignore_trace]
    window: std::cell::Cell<(f32, f32)>,
}

pub(crate) fn install(ctx: &mut Context) -> JsResult<()> {
    ctx.realm().host_defined_mut().insert(Registry::default());
    let shim = ctx.eval_shared(SHIM)?;
    let shim = shim.as_callable().ok_or_else(|| super::type_err("view transition shim is not a function"))?;
    let f = NativeFunction::from_fn_ptr;
    let native = ObjectInitializer::new(ctx)
        .function(f(hook), js_string!("hook"), 1)
        .function(f(now), js_string!("now"), 0)
        .function(f(start), js_string!("start"), 1)
        .function(f(types), js_string!("types"), 1)
        .function(f(capture), js_string!("capture"), 0)
        .function(f(activate), js_string!("activate"), 0)
        .function(f(update), js_string!("update"), 0)
        .function(f(resized), js_string!("resized"), 0)
        .function(f(clear), js_string!("clear"), 0)
        .function(f(over), js_string!("over"), 0)
        .function(f(attached), js_string!("attached"), 0)
        .build();
    shim.call(&JsValue::undefined(), &[native.into()], ctx).map(drop)
}

/// The pseudo-element that `arg` names, if it is one of a view transition.
pub(super) fn pseudo_of(arg: &str) -> Option<TransitionPseudo> {
    arg.get(..17).filter(|a| a.eq_ignore_ascii_case("::view-transition"))?;
    let sheet = starfish_css::parse_stylesheet(&format!("{arg}{{}}"));
    let ([rule], true) = (&*sheet.rules, !arg.contains(['{', '}'])) else { return None };
    let [selector] = &*rule.selectors else { return None };
    match selector.pseudo_element().filter(|_| selector.parts.len() == 1)? {
        PseudoElement::Transition(p) if p.classes.is_empty() && !p.only_child => {
            (p.name.is_some() || p.tag == TransitionPseudo::ROOT).then(|| *p.clone())
        }
        _ => None,
    }
}

/// The node of it on `element`.
pub(super) fn node_of(doc: &Document, element: NodeId, p: &TransitionPseudo) -> Option<NodeId> {
    let mut stack = vec![doc.transition()?.root.filter(|_| doc.document_element() == Some(element))?];
    while let Some(n) = stack.pop() {
        if doc.tag_name(n) == Some(p.tag) && doc.get_attribute(n, "name") == p.name.as_deref() {
            return Some(n);
        }
        stack.extend(doc.children(n));
    }
    None
}

/// The style of a pseudo-element of `node` that is not there.
pub(super) fn boxless(doc: &Document, sheets: &[Stylesheet], vp: Viewport, node: NodeId, p: &TransitionPseudo) -> Option<ComputedStyle> {
    if doc.document_element() != Some(node) {
        return None;
    }
    let mut doc = doc.clone();
    let now = doc.transition().map(|t| (**t).clone()).unwrap_or_default();
    let root = doc.create_element(TransitionPseudo::ROOT);
    let mut n = root;
    if let Some(name) = &p.name {
        let [group, pair, ..] = TransitionPseudo::NAMED;
        let chain = [group, pair, p.tag];
        let depth = chain.iter().position(|t| *t == p.tag).unwrap_or(2);
        // (`:only-child`: what is beside it in the tree that is there.)
        let pair_now = TransitionPseudo { tag: pair, ..p.clone() };
        let beside = node_of(&doc, node, &pair_now).is_some_and(|pair| doc.children(pair).iter().any(|&c| doc.tag_name(c) != Some(p.tag)));
        for tag in &chain[..=depth] {
            if depth == 2 && *tag == p.tag && beside {
                let other = doc.create_element(pair);
                doc.append_child(n, other);
            }
            let child = doc.create_element(tag);
            doc.set_attribute(child, "name", name);
            doc.append_child(n, child);
            n = child;
        }
    }
    doc.set_transition(Some(ViewTransition { root: Some(root), ..now }));
    starfish_style::style_tree_vp(&doc, sheets, vp).get(n).cloned()
}

/// The name of the pseudo-element that `n` is, or was in a transition that is over.
pub(super) fn name_of_node(doc: &Document, n: NodeId) -> Option<String> {
    let tag = doc.tag_name(n).filter(|t| t.starts_with(TransitionPseudo::ROOT))?;
    let top = std::iter::successors(Some(n), |&n| doc.parent(n)).last()?;
    if doc.tag_name(top) != Some(TransitionPseudo::ROOT) {
        return None;
    }
    let name = doc.get_attribute(n, "name").map(|n| format!("({})", escape_ident(n)));
    Some(format!("::{tag}{}", name.unwrap_or_default()))
}

fn window(state: &DomState) -> (f32, f32) {
    let vp = state.viewport.get();
    (vp.width, vp.height)
}

/// The page of this realm is shown.
pub(crate) fn frame(ctx: &mut Context) {
    let step = {
        let host = ctx.realm().host_defined();
        let active = host.get::<DomState>().is_some_and(|s| s.doc.borrow().transition().is_some());
        let step = host.get::<Registry>().filter(|_| active).and_then(|r| r.step.borrow().clone());
        step
    };
    if let Some(step) = step {
        if let Err(e) = step.call(&JsValue::undefined(), &[], ctx) {
            debug_assert!(false, "view transition shim failed: {e}");
        }
    }
}

/// Whether the rendering of a document is suppressed: its animation frames wait.
pub(super) fn suppressed(realm: &Realm) -> bool {
    let host = realm.host_defined();
    let held = host.get::<DomState>().is_some_and(|s| s.doc.borrow().transition().is_some_and(|t| t.held.is_some()));
    held
}

/// `over()`: a test page has had its picture taken, which is made of what is there last.
fn over(_t: &JsValue, _a: &[JsValue], _ctx: &mut Context) -> JsResult<JsValue> {
    Ok(crate::pictured().into())
}

/// `attached()`: whether the document is in a window.
fn attached(_t: &JsValue, _a: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    Ok(crate::frames::attached(ctx.realm()).into())
}

fn hook(_t: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    if let Some(reg) = ctx.realm().host_defined().get::<Registry>() {
        *reg.step.borrow_mut() = args.get_or_undefined(0).as_object();
    }
    Ok(JsValue::undefined())
}

fn now(_t: &JsValue, _a: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    Ok(JsValue::from(super::timer::clock(ctx) as f64))
}

fn names(v: &JsValue, ctx: &mut Context) -> JsResult<Vec<String>> {
    let Some(list) = v.as_object() else { return Ok(Vec::new()) };
    let list = JsArray::from_object(list)?;
    (0..list.length(ctx)?).map(|i| Ok(list.get(i, ctx)?.to_string(ctx)?.to_std_string_escaped())).collect()
}

/// `start(types)`: a transition is active.
fn start(_t: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let types = names(args.get_or_undefined(0), ctx)?;
    super::doc_state_shared(ctx)?.borrow_mut().set_transition(Some(ViewTransition { types, ..Default::default() }));
    Ok(JsValue::undefined())
}

fn types(_t: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let types = names(args.get_or_undefined(0), ctx)?;
    let shared = super::doc_state_shared(ctx)?;
    let now = shared.borrow().transition().map(|t| ViewTransition { types, ..(**t).clone() });
    if now.is_some() {
        shared.borrow_mut().set_transition(now);
    }
    Ok(JsValue::undefined())
}

fn clear(_t: &JsValue, _a: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    super::doc_state_shared(ctx)?.borrow_mut().set_transition(None);
    if let Some(reg) = ctx.realm().host_defined().get::<Registry>() {
        reg.captured.take();
    }
    Ok(JsValue::undefined())
}

fn resized(_t: &JsValue, _a: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let host = ctx.realm().host_defined();
    let (Some(state), Some(reg)) = (host.get::<DomState>(), host.get::<Registry>()) else { return Ok(false.into()) };
    Ok((window(state) != reg.window.get()).into())
}

/// An element that is to be captured.
struct Named {
    node: NodeId,
    name: String,
    classes: String,
    look: Look,
}

/// Those with a `view-transition-name`, in the order they are painted in.
fn named(state: &DomState, shown: &Shown) -> Result<Vec<Named>, &'static str> {
    let (root, doc, styled) = (shown.root.as_ref().expect("laid out"), &shown.doc, &shown.styled);
    let mut found: HashMap<*const LayoutBox, NodeId> = HashMap::new();
    let mut stack = vec![root];
    while let Some(b) = stack.pop() {
        stack.extend(b.children());
        let BoxStyleRef::Node(n) = b.style else { continue };
        let own = !matches!(b.kind(), BoxKind::LineBox | BoxKind::TextRun | BoxKind::AnonymousBlock);
        if own && styled.get(n).is_some_and(|s| !s.view_transition("view-transition-name").is_empty()) && !doc.in_transition(n) {
            found.insert(b, n);
        }
    }
    let Some(painting) = super::geometry::painting() else { return Ok(Vec::new()) };
    let mut out: Vec<Named> = Vec::new();
    // (Once the elements of a transition are not painted in their place, they are not in it.)
    let order = (painting.order)(root, styled, doc);
    let all = order.iter().filter_map(|b| found.get(b)).copied();
    for node in all {
        if out.iter().any(|o| o.node == node) {
            continue;
        }
        let Some((name, look)) = name_of(doc, styled, node).zip(look(state, shown, node)) else { continue };
        if out.iter().any(|o| o.name == name) {
            return Err("Two elements have the same view-transition-name");
        }
        out.push(Named { node, name, classes: classes_of(styled, node), look });
    }
    Ok(out)
}

fn name_of(doc: &Document, styled: &StyledTree, node: NodeId) -> Option<String> {
    let name = styled.get(node)?.view_transition("view-transition-name").pop()?;
    let own = || format!("-ua-element-{}", node.index());
    Some(match &*name {
        "match-element" => own(),
        "auto" => doc.get_attribute(node, "id").filter(|id| !id.is_empty()).map_or_else(own, |id| format!("-ua-id-{id}")),
        _ => name,
    })
}

fn classes_of(styled: &StyledTree, node: NodeId) -> String {
    styled.get(node).filter(|s| !s.view_transition_inside[1]).map(|s| s.view_transition("view-transition-class").join(" ")).unwrap_or_default()
}

fn look(state: &DomState, shown: &Shown, node: NodeId) -> Option<Look> {
    let (root, doc, styled) = (shown.root.as_ref().expect("laid out"), &shown.doc, &shown.styled);
    let style = styled.get(node)?;
    // Scoping 1 §3.5.1: a name that the style sheet of a shadow tree gives is not the document's.
    if style.view_transition_inside[0] {
        return None;
    }
    let value = |name: &str| serialize::value(style, None, name).unwrap_or_default();
    let mut rest = String::new();
    for name in ["writing-mode", "direction", "text-orientation", "mix-blend-mode", "color-scheme"] {
        let _ = write!(rest, "{name}:{};", value(name));
    }
    let backdrop = value("backdrop-filter");
    if node == root.style.node() {
        let size = window(state);
        return Some(Look { size, transform: "none".into(), backdrop, rest });
    }
    // One in several columns is not captured.
    let mut parts = 0;
    let mut stack = vec![root];
    while let Some(b) = stack.pop() {
        let own = b.style == BoxStyleRef::Node(node);
        parts += usize::from(own && !matches!(b.kind(), BoxKind::InlineBox | BoxKind::LineBox | BoxKind::TextRun | BoxKind::AnonymousBlock));
        stack.extend(b.children());
    }
    if parts > 1 {
        return None;
    }
    let measurer = state.measurer.borrow();
    let rects = Rects { doc, styled, measurer: &**measurer, area: Dimensions::border_box, seen: true };
    let (r, m) = rects.placed(root, node)?;
    // From a box at the top left of the window, around its middle.
    let (x, y) = state.view.scroll.get();
    let to = |x: f32, y: f32| Map::Flat([1.0, 0.0, 0.0, 1.0, x, y]);
    let (cx, cy) = (r.width / 2.0, r.height / 2.0);
    let m = to(-cx - x, -cy - y).then(&m).then(&to(r.x + cx, r.y + cy));
    let text = |v: &[f32]| v.iter().map(|v| serialize::num(*v)).collect::<Vec<_>>().join(", ");
    let transform = match m {
        Map::Flat(m) => format!("matrix({})", text(&m)),
        Map::Deep(m) => format!("matrix3d({})", text(&m)),
    };
    Some(Look { size: (r.width, r.height), transform, backdrop, rest })
}

/// The pictures of `of`, after that of the page if it is wanted (`None`).
fn pictures(state: &DomState, shown: &Shown, framed: bool, of: &[Option<NodeId>]) -> Vec<Option<Rc<dyn Any>>> {
    let loader = state.loader.get();
    let Some(p) = super::geometry::painting().filter(|_| !loader.is_null()) else { return vec![None; of.len()] };
    let (root, measurer) = (shown.root.as_ref().expect("laid out"), state.measurer.borrow());
    shown.doc.window_scroll.set(state.view.scroll.get());
    shown.doc.see_through.set(framed);
    let base = state.document_base();
    // SAFETY: as `loader_and_base`: non-null only while the loader lives.
    let loader = unsafe { &*loader };
    (p.capture)((root, &shown.styled, &shown.doc), &**measurer, (&base, loader), state.viewport.get(), of)
}

/// `capture()`: what is there now is the old state, and the page goes on to show it. What
/// it gives back is why it cannot be.
fn capture(_t: &JsValue, _a: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    super::geometry::laid_out(ctx)?;
    let framed = crate::frames::top_of(ctx.realm()) != *ctx.realm();
    let now = |state: &DomState, held, taken| {
        let mut doc = state.doc.borrow_mut();
        let now = doc.transition().map(|t| ViewTransition { held, taken, ..(**t).clone() });
        doc.set_transition(now);
    };
    let (named, held) = {
        let host = ctx.realm().host_defined();
        let (Some(state), Some(reg)) = (host.get::<DomState>(), host.get::<Registry>()) else { return Ok(JsValue::null()) };
        reg.window.set(window(state));
        let (named, held) = {
            let shown = state.laid_out();
            match named(state, &shown) {
                Ok(named) => (named, pictures(state, &shown, framed, &[None]).pop().flatten()),
                Err(e) => return Ok(JsString::from(e).into()),
            }
        };
        // None of them is in the picture of another.
        now(state, None, named.iter().map(|n| (n.node, n.node)).collect());
        (named, held)
    };
    super::geometry::laid_out(ctx)?;
    let host = ctx.realm().host_defined();
    let (Some(state), Some(reg)) = (host.get::<DomState>(), host.get::<Registry>()) else { return Ok(JsValue::null()) };
    let of: Vec<_> = named.iter().map(|n| Some(n.node)).collect();
    let pictures = pictures(state, &state.laid_out(), framed, &of);
    let all = named.into_iter().zip(pictures).filter_map(|(n, p)| {
        Some(Captured { name: n.name, classes: n.classes, old: Some((n.look, p?)), ..Default::default() })
    });
    reg.captured.replace(all.collect());
    now(state, held, Vec::new());
    Ok(JsValue::null())
}

/// `activate()`: what is there now is the new state.
fn activate(_t: &JsValue, _a: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    super::geometry::laid_out(ctx)?;
    let host = ctx.realm().host_defined();
    let (Some(state), Some(reg)) = (host.get::<DomState>(), host.get::<Registry>()) else { return Ok(JsValue::null()) };
    if window(state) != reg.window.get() {
        return Ok(js_string!("The window has another size").into());
    }
    let found = named(state, &state.laid_out());
    let found = match found {
        Ok(named) => named,
        Err(e) => return Ok(JsString::from(e).into()),
    };
    let mut captured = reg.captured.borrow_mut();
    for n in found {
        let new = Some((n.node, n.look));
        match captured.iter_mut().find(|c| c.name == n.name) {
            Some(c) => (c.new, c.classes) = (new, n.classes),
            None => captured.push(Captured { name: n.name, classes: n.classes, new, ..Default::default() }),
        }
    }
    let mut doc = state.doc.borrow_mut();
    let Some(types) = doc.transition().map(|t| t.types.clone()) else { return Ok(JsValue::null()) };
    let root = doc.create_element("view-transition");
    let mut now = ViewTransition { root: Some(root), types, ..Default::default() };
    for c in captured.iter_mut() {
        let mut make = |tag: &str, parent: NodeId| {
            let n = doc.create_element(tag);
            doc.set_attribute(n, "name", &c.name);
            doc.set_attribute(n, "class", &c.classes);
            doc.append_child(parent, n);
            n
        };
        let group = make("view-transition-group", root);
        let pair = make("view-transition-image-pair", group);
        let old = c.old.as_ref().map(|(look, picture)| (make("view-transition-old", pair), look.size, picture.clone()));
        c.shown = c.new.is_some().then(|| make("view-transition-new", pair));
        if let Some((n, size, picture)) = old {
            set_size(&mut doc, n, size);
            now.pictures.push((n, picture));
        }
        if let Some(((element, look), n)) = c.new.as_ref().zip(c.shown) {
            set_size(&mut doc, n, look.size);
            now.taken.push((*element, n));
        }
    }
    now.css = css(&captured);
    doc.set_transition(Some(now));
    Ok(JsValue::null())
}

/// How large the picture is that `n` shows.
fn set_size(doc: &mut Document, n: NodeId, (w, h): (f32, f32)) {
    for (name, v) in [("width", w), ("height", h)] {
        let v = v.to_string();
        if doc.get_attribute(n, name) != Some(&v) {
            doc.set_attribute(n, name, &v);
        }
    }
}

/// The "dynamic view transition style sheet".
fn css(captured: &[Captured]) -> String {
    let mut out = KEYFRAMES.to_string();
    for c in captured {
        let n = escape_ident(&c.name);
        let now = c.new.as_ref().map(|n| &n.1).or(c.old.as_ref().map(|o| &o.0));
        let Some(now) = now else { continue };
        let place = |l: &Look| {
            let (w, h) = l.size;
            format!("width:{w}px;height:{h}px;transform:{};backdrop-filter:{}", l.transform, l.backdrop)
        };
        let _ = writeln!(out, ":root::view-transition-group({n}){{{}{}}}", now.rest, place(now));
        let _ = match (&c.old, &c.new) {
            (Some((old, _)), Some(_)) => writeln!(
                out,
                "@keyframes -ua-view-transition-group-anim-{n}{{from{{{}}}}}
:root::view-transition-group({n}){{animation-name:-ua-view-transition-group-anim-{n}}}
:root::view-transition-image-pair({n}){{isolation:isolate}}
:root::view-transition-old({n}){{animation-name:-ua-view-transition-fade-out,-ua-mix-blend-mode-plus-lighter}}
:root::view-transition-new({n}){{animation-name:-ua-view-transition-fade-in,-ua-mix-blend-mode-plus-lighter}}",
                place(old)
            ),
            (Some(_), None) => writeln!(out, ":root::view-transition-old({n}){{animation-name:-ua-view-transition-fade-out}}"),
            (None, _) => writeln!(out, ":root::view-transition-new({n}){{animation-name:-ua-view-transition-fade-in}}"),
        };
    }
    out
}

/// `update()`: the groups follow the new elements. What it gives back is why one cannot.
fn update(_t: &JsValue, _a: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    super::geometry::laid_out(ctx)?;
    let host = ctx.realm().host_defined();
    let (Some(state), Some(reg)) = (host.get::<DomState>(), host.get::<Registry>()) else { return Ok(JsValue::null()) };
    let mut captured = reg.captured.borrow_mut();
    let mut sizes = Vec::new();
    {
        let shown = state.laid_out();
        for c in captured.iter_mut() {
            let Some((element, was)) = &mut c.new else { continue };
            let Some(now) = look(state, &shown, *element) else {
                return Ok(js_string!("An element of the transition is not rendered any more").into());
            };
            if *was != now {
                sizes.extend(c.shown.map(|n| (n, now.size)));
                *was = now;
            }
        }
    }
    if !sizes.is_empty() {
        let mut doc = state.doc.borrow_mut();
        for (n, size) in sizes {
            set_size(&mut doc, n, size);
        }
        let now = doc.transition().map(|t| ViewTransition { css: css(&captured), ..(**t).clone() });
        doc.set_transition(now);
    }
    Ok(JsValue::null())
}
