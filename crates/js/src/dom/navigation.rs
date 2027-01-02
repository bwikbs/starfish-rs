//! E19-M3 `location` / `history` host objects. Both reflect/mutate ONLY the
//! per-render navigation state in [`DomState`] (`current_url` / `history_state`
//! / `history_length`) — never the arena, never the network. `location.hash` /
//! `location.search` setters and `history.pushState`/`replaceState` update the
//! in-memory `Url` (the latter two and `location.hash` also queue a
//! `PushState`, E85-M3); everything navigational (`href =`/`assign`/`reload`/
//! `back`/...) only queues a [`HostRequest`] for the embedder (E81-M2) —
//! dropped by a one-shot render.

use std::rc::Rc;

use boa_engine::object::{FunctionObjectBuilder, ObjectInitializer};
use boa_engine::property::Attribute;
use boa_engine::{
    js_string, Context, JsObject, JsResult, JsString, JsValue, NativeFunction,
};
use starfish_dom::{Document, NodeId};
use starfish_net::{quirks, Url};

use super::joint::{Entry, How};
use super::DomState;
use crate::frames::{self, Load};
use crate::worker::clone::{self, Cloned};
use crate::HostRequest;

/// E81-M2: queue a request for the embedder (acted on after the script turn).
pub(crate) fn request(ctx: &mut Context, r: HostRequest) {
    // E99-M3: only the top window asks the embedder; a frame navigates
    // itself (`location.href = …` / `reload()` queue a load of the frame).
    let Some(r) = frames::navigate(ctx, r) else {
        return;
    };
    if let Some(state) = ctx.realm().host_defined().get::<DomState>() {
        state.requests.borrow_mut().push(r);
    }
}

/// E81-M2: `location.href = url` / `assign(url)` / `replace(url)` — resolve
/// against the current URL and queue `Navigate`; an unparsable URL throws.
pub(crate) fn navigate(ctx: &mut Context, args: &[JsValue]) -> JsResult<JsValue> {
    go(ctx, args, false)
}

fn go(ctx: &mut Context, args: &[JsValue], replace: bool) -> JsResult<JsValue> {
    if !frames::attached(ctx.realm()) {
        return Ok(JsValue::undefined()); // E233-M4: it is of no window any more
    }
    let rel = match args.first() {
        Some(v) => v.to_string(ctx)?.to_std_string_escaped(),
        None => String::new(),
    };
    // E108-M1: against the document of the script that asks, which may be
    // another than the one that navigates (`frame.contentWindow.location`).
    let base = frames::entry_base(ctx).unwrap_or_else(|| current_url(ctx));
    match base.join(&rel) {
        Ok(url) => to(ctx, url, replace, true),
        Err(e) => return Err(super::interfaces::dom_err(ctx, "SyntaxError", &format!("Invalid URL: {e}"))),
    }
    Ok(JsValue::undefined())
}

/// HTML "location-object navigate".
fn to(ctx: &mut Context, url: Url, replace: bool, early: bool) {
    if !frames::attached(ctx.realm()) || !frames::may_go(ctx) {
        return;
    }
    let replace = replace || if early { frames::replaces(ctx) } else { frames::is_first(ctx) };
    // E153-M4: to a fragment of its document a script is there at once.
    if url.fragment().is_some() && same_page(&url, &current_url(ctx)) {
        return to_fragment(ctx, url, replace);
    }
    let asker = frames::asker(ctx.realm()); // E143-M9
    if url.scheme() != "javascript" && !frames::before_unload(ctx) {
        return;
    }
    request(ctx, HostRequest::Navigate(url, asker, replace));
}

/// E233-M4: the user, or a script, clicked a link to `url` in the current document. (As it
/// loads that makes an entry, too.)
pub(crate) fn follow(ctx: &mut Context, url: Url) {
    to(ctx, url, false, false);
}

/// Whether the URLs differ in their fragments only.
pub(crate) fn same_page(a: &Url, b: &Url) -> bool {
    let page = |u: &Url| u.as_str().split('#').next().map(str::to_string);
    page(a) == page(b)
}

/// E85-M3, E153-M4: go to a fragment of the current document, `url`.
pub(crate) fn to_fragment(ctx: &mut Context, url: Url, replace: bool) {
    let old = current_url(ctx);
    commit(ctx, url.clone(), (JsValue::null(), None), replace || url == old, true);
    scroll_to_fragment(ctx);
    fire_popstate(ctx, JsValue::null());
    if url != old {
        // E233-M1: in a task of its own.
        let fire = NativeFunction::from_copy_closure(|_t, args, ctx| {
            let url = |i: usize| args.get(i).cloned().unwrap_or_default();
            super::event::fire_at_window("hashchange", &[("oldURL", url(0)), ("newURL", url(1))], ctx);
            Ok(JsValue::undefined())
        });
        let fire = FunctionObjectBuilder::new(&ctx.realm().clone(), fire).build();
        let urls = [&old, &url].map(|u| JsString::from(u.as_str()).into());
        super::timer::schedule(ctx, fire.into(), 0, None, false, &urls);
    }
}

/// E233-M2: whether the scripts' side scrolls the window: that of a frame, and that of a
/// page without an embedder.
fn scrolls(ctx: &Context) -> bool {
    frames::spot(ctx.realm()).0 != 0 || super::timer::alone(ctx)
}

/// E233-M2: the fragment of the URL is the `:target` now, in view and focused. (An embedder
/// scrolls the page itself.)
pub(crate) fn scroll_to_fragment(ctx: &mut Context) {
    let url = current_url(ctx);
    let Some(name) = url.fragment() else { return };
    let Ok(shared) = super::doc_state_shared(ctx) else { return };
    let target = target_of(&mut shared.borrow_mut(), name);
    let top = name.is_empty() || name.eq_ignore_ascii_case("top");
    if !scrolls(ctx) || target.is_none() && !top {
        return;
    }
    let el = target.and_then(|id| super::wrap_node(id, ctx).ok()).map_or(JsValue::null(), JsValue::from);
    super::view::hook(ctx, "toFragment", &[el]);
}

/// The element the fragment `name` is for, which is the `:target` of `doc` now.
pub(crate) fn target_of(doc: &mut Document, name: &str) -> Option<NodeId> {
    let now = doc.interaction();
    let target = doc.fragment_target(name).or_else(|| doc.fragment_target(&starfish_net::percent_decode(name)));
    if target != now.target {
        doc.set_interaction(starfish_dom::Interaction { target, ..now });
    }
    target
}

/// E233-M2: a document came to its entry from another one: back to where it was scrolled,
/// or to its fragment.
pub(crate) fn place_loaded(ctx: &mut Context) {
    if !scrolls(ctx) {
        return;
    }
    let nav = frames::spot(ctx.realm()).0;
    let entry = frames::joint(ctx.realm(), |j| j.shown(nav).map(|e| (e.manual, e.scroll))).flatten();
    match entry {
        Some((false, Some(to))) => scroll(ctx, to),
        Some((true, Some(_))) => {}
        _ => scroll_to_fragment(ctx),
    }
}

fn scroll(ctx: &mut Context, (x, y): (f32, f32)) {
    super::view::hook(ctx, "scrollBack", &[x.into(), y.into()]);
}

fn fire_popstate(ctx: &mut Context, state: JsValue) {
    super::event::fire_at_window("popstate", &[("state", state)], ctx);
}

/// Read the current navigation `Url` from `DomState` (clone). Falls back to a
/// dummy `about:blank` if state is somehow missing (never panics).
pub(crate) fn current_url(ctx: &mut Context) -> Url {
    ctx.realm()
        .host_defined()
        .get::<DomState>()
        .map(|s| s.current_url.borrow().clone())
        .unwrap_or_else(|| Url::parse("about:blank").unwrap())
}

/// Mutate the current `Url` in `DomState`.
fn with_url_mut(ctx: &mut Context, f: impl FnOnce(&mut Url)) {
    if let Some(state) = ctx.realm().host_defined().get::<DomState>() {
        f(&mut state.current_url.borrow_mut());
    }
}

/// What `location[name] = value` makes of `url`: `Ok(None)`: nothing, `Err`: it is no value
/// for that.
type Set = fn(&mut Url, &str) -> Result<Option<()>, ()>;

/// E233-M4: the parts of the URL, and what setting them goes to.
const PARTS: [(&str, fn(&Url) -> &str, Set); 7] = [
    ("protocol", quirks::protocol, |u, v| {
        let v: String = v.chars().filter(|c| !matches!(c, '\t' | '\n' | '\r')).collect();
        let v = v.split(':').next().unwrap_or("");
        let ok = |c: char| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.');
        if !v.starts_with(|c: char| c.is_ascii_alphabetic()) || !v.chars().all(ok) {
            return Err(());
        }
        Ok((quirks::set_protocol(u, v).is_ok() && matches!(u.scheme(), "http" | "https")).then_some(()))
    }),
    ("host", quirks::host, |u, v| Ok((!u.cannot_be_a_base() && quirks::set_host(u, v).is_ok()).then_some(()))),
    ("hostname", quirks::hostname, |u, v| {
        Ok((!u.cannot_be_a_base() && quirks::set_hostname(u, v).is_ok()).then_some(()))
    }),
    ("port", quirks::port, |u, v| Ok(quirks::set_port(u, v).ok())),
    ("pathname", quirks::pathname, |u, v| {
        Ok((!u.cannot_be_a_base()).then(|| quirks::set_pathname(u, v)))
    }),
    ("search", quirks::search, |u, v| {
        quirks::set_search(u, v);
        Ok(Some(()))
    }),
    ("hash", quirks::hash, |u, v| {
        let old = u.fragment().map(str::to_string);
        quirks::set_hash(u, v);
        if u.fragment().is_none() {
            u.set_fragment(Some("")); // (no load)
        }
        Ok((u.fragment().unwrap_or("") != old.as_deref().unwrap_or("")).then_some(()))
    }),
];

/// Build the `location` object: accessors over the current `Url`, whose setters navigate,
/// `assign`/`replace`/`reload`, `toString`. None of them can be changed.
pub(crate) fn build_location(ctx: &mut Context) -> JsObject {
    let realm = ctx.realm().clone();
    let function = |f: NativeFunction, name: &str, length: usize| {
        FunctionObjectBuilder::new(&realm, f).name(JsString::from(name)).length(length).build()
    };
    let href_getter = NativeFunction::from_fn_ptr(|_t, _a, ctx| {
        Ok(JsString::from(current_url(ctx).as_str()).into())
    });
    let href_setter = NativeFunction::from_fn_ptr(|_t, args, ctx| navigate(ctx, args));
    let mut init = ObjectInitializer::new(ctx);
    // E81-M2: `href` is settable → `Navigate`.
    init.accessor(
        js_string!("href"),
        Some(function(href_getter.clone(), "get href", 0)),
        Some(function(href_setter, "set href", 1)),
        Attribute::ENUMERABLE,
    );
    let origin = NativeFunction::from_fn_ptr(|_t, _a, ctx| {
        Ok(JsString::from(current_url(ctx).origin().ascii_serialization()).into())
    });
    init.accessor(js_string!("origin"), Some(function(origin, "get origin", 0)), None, Attribute::ENUMERABLE);
    for (i, (name, ..)) in PARTS.iter().enumerate() {
        let get = NativeFunction::from_copy_closure(move |_t, _a, ctx| {
            Ok(JsString::from(PARTS[i].1(&current_url(ctx))).into())
        });
        let set = NativeFunction::from_copy_closure(move |_t, args, ctx| {
            let v = args.first().cloned().unwrap_or_default().to_string(ctx)?.to_std_string_escaped();
            let mut url = current_url(ctx);
            match PARTS[i].2(&mut url, &v) {
                Ok(Some(())) => to(ctx, url, false, true),
                Ok(None) => {}
                Err(()) => {
                    return Err(super::interfaces::dom_err(ctx, "SyntaxError", &format!("'{v}' is not a scheme")));
                }
            }
            Ok(JsValue::undefined())
        });
        let (get, set) = (function(get, &format!("get {name}"), 0), function(set, &format!("set {name}"), 1));
        init.accessor(JsString::from(*name), Some(get), Some(set), Attribute::ENUMERABLE);
    }
    let reload = NativeFunction::from_fn_ptr(|_t, _a, ctx| {
        request(ctx, HostRequest::Reload);
        Ok(JsValue::undefined())
    });
    let go_to = |replace| NativeFunction::from_copy_closure(move |_t, args, ctx| go(ctx, args, replace));
    for (name, f, length) in
        [("assign", go_to(false), 1), ("replace", go_to(true), 1), ("reload", reload, 0), ("toString", href_getter, 0)]
    {
        init.property(JsString::from(name), function(f, name, length), Attribute::ENUMERABLE);
    }
    init.build()
}

/// E85-M3: make `url` the current entry: store `state` (the value, and how it is kept),
/// update `location` / `document.URL` / `history.state` and tell the embedder. No load,
/// no events.
fn commit(ctx: &mut Context, url: Url, (value, state): (JsValue, Option<Rc<Cloned>>), replace: bool, jump: bool) {
    let realm = ctx.realm().clone();
    let (nav, doc) = frames::spot(&realm);
    let asker = frames::asker(&realm);
    let how = if replace { How::Replace } else { How::Auto };
    frames::leave_entry(&realm);
    let Some((pushed, id)) = frames::joint(&realm, |j| {
        let load = match j.shown(nav).map(|e| &e.load) {
            Some(Load::Url(..)) if url.scheme() != "about" => Load::Url(url.clone(), None, asker.map(Box::new)),
            shown => shown.cloned().unwrap_or(Load::Attrs),
        };
        (j.commit(nav, how, url.clone(), state, Some(doc), load), j.at)
    }) else {
        return;
    };
    if let Some(s) = realm.host_defined().get::<DomState>() {
        *s.history_state.borrow_mut() = value;
    }
    set_current_url(ctx, &url);
    if nav == 0 {
        request(ctx, HostRequest::PushState { url, replace, id, jump });
    } else {
        frames::tell(&realm, pushed.then_some(id));
    }
}

/// Set the current `Url` and mirror it into the `document.URL` data property.
fn set_current_url(ctx: &mut Context, url: &Url) {
    with_url_mut(ctx, |u| *u = url.clone());
    let document = ctx.global_object().get(js_string!("document"), ctx);
    if let Some(document) = document.ok().and_then(|d| d.as_object()) {
        let _ = document.create_data_property(js_string!("URL"), JsString::from(url.as_str()), ctx);
    }
}

fn fire_hashchange(ctx: &mut Context, old: &Url, new: &Url) {
    let urls = [
        ("oldURL", JsString::from(old.as_str()).into()),
        ("newURL", JsString::from(new.as_str()).into()),
    ];
    super::event::fire_at_window("hashchange", &urls, ctx);
}

/// E85-M3 `ScriptSession::traverse`: the embedder went to the step `id` (`None`: the
/// first), where the window is at `url` and its frames where they were. `popstate` and
/// (fragment changed) `hashchange` come at those that stay in their document.
/// Returns the messages of the listener throws.
/// E153-M4: `new`: that is a new entry, after this one.
pub(crate) fn traverse(ctx: &mut Context, url: &Url, id: Option<u32>, new: bool) -> Vec<String> {
    let step = id.unwrap_or(0);
    frames::joint(ctx.realm(), |j| j.at_window(url, step, new));
    if let Some(s) = ctx.realm().host_defined().get::<DomState>() {
        s.event_errors.take(); // drop throws left over from an earlier dispatch
    }
    frames::go_to(ctx, step, show);
    match ctx.realm().host_defined().get::<DomState>() {
        Some(s) => s.event_errors.take(),
        None => Vec::new(),
    }
}

/// E233-M1: the current document goes to its entry `to`.
fn show(ctx: &mut Context, to: &Entry) {
    let state = to.state.as_ref().and_then(|s| clone::read(s, ctx).ok()).unwrap_or(JsValue::null());
    if let Some(s) = ctx.realm().host_defined().get::<DomState>() {
        *s.history_state.borrow_mut() = state.clone();
    }
    let old = current_url(ctx);
    set_current_url(ctx, &to.url);
    if let Ok(shared) = super::doc_state_shared(ctx) {
        target_of(&mut shared.borrow_mut(), to.url.fragment().unwrap_or(""));
    }
    fire_popstate(ctx, state);
    if let Some(at) = to.scroll.filter(|_| !to.manual && scrolls(ctx)) {
        scroll(ctx, at);
    }
    if old.fragment() != to.url.fragment() {
        fire_hashchange(ctx, &old, &to.url);
    }
}

/// `history.pushState(state, unused, url)` / `replaceState`: resolve `url`
/// against the current URL (absent / null → unchanged); a cross-origin or
/// unparsable one throws a `SecurityError`.
fn push_state(ctx: &mut Context, args: &[JsValue], replace: bool) -> JsResult<JsValue> {
    active(ctx)?;
    let cur = current_url(ctx);
    let origin = |u: &Url| {
        (
            u.scheme().to_string(),
            u.host_str().map(str::to_string),
            u.port_or_known_default(),
            // E145-M5: nor may the user name or the password change.
            (u.username().to_string(), u.password().map(str::to_string)),
        )
    };
    let url = match args.get(2) {
        Some(v) if !v.is_null_or_undefined() => {
            let rel = v.to_string(ctx)?.to_std_string_escaped();
            // E144-M7: "" is the URL as it is, with its fragment.
            let to = if rel.is_empty() { Ok(cur.clone()) } else { cur.join(&rel) };
            match to {
                Ok(u) if origin(&u) == origin(&cur) => u,
                _ => {
                    let message = format!("cannot push a cross-origin URL: {rel}");
                    return Err(super::interfaces::dom_err(ctx, "SecurityError", &message));
                }
            }
        }
        _ => cur,
    };
    // E144-M7: a clone; what cannot be cloned throws a `DataCloneError`.
    let state = clone::write_stored(&args.first().cloned().unwrap_or_default(), ctx)?;
    let value = clone::read(&state, ctx)?;
    let replace = replace || frames::is_first(ctx);
    commit(ctx, url, (value, Some(Rc::new(state))), replace, false);
    Ok(JsValue::undefined())
}

/// A `history` is of use only while its document is shown.
pub(crate) fn active(ctx: &mut Context) -> JsResult<()> {
    if frames::attached(ctx.realm()) {
        return Ok(());
    }
    Err(super::interfaces::dom_err(ctx, "SecurityError", "The document is not fully active"))
}

/// E81-M2: `history.go(n)` → `HistoryGo(n)`; a zero delta is a reload.
/// E144-M7: a page that runs to its end without an embedder (virtual time) goes
/// between its own entries by itself, in a task.
fn history_go(ctx: &mut Context, n: i32) -> JsResult<JsValue> {
    active(ctx)?;
    if n == 0 {
        request(ctx, HostRequest::Reload);
        return Ok(JsValue::undefined());
    }
    let n = i64::from(n);
    let top = frames::top_of(ctx.realm());
    let (at, step, own) = frames::joint(&top, |j| (j.at, j.from_here(n), j.len() > 1)).unwrap_or_default();
    if !frames::may_step(ctx, step) {
        return Ok(JsValue::undefined());
    }
    if own && super::timer::alone(ctx) {
        if frames::joint(&top, |j| j.queue(n)) == Some(false) {
            return Ok(JsValue::undefined());
        }
        let go = NativeFunction::from_fn_ptr(|_t, _a, ctx| {
            for step in frames::joint(ctx.realm(), |j| j.take_queue()).unwrap_or_default() {
                frames::go_to(ctx, step, show);
            }
            Ok(JsValue::undefined())
        });
        let go = FunctionObjectBuilder::new(&top, go).build();
        // 1 ms on: a page that goes back and forth for ever lets its timers run.
        super::timer::schedule(ctx, go.into(), 1, None, false, &[]);
        return Ok(JsValue::undefined());
    }
    // (The embedder counts every step, also those of frames that are gone.)
    let n = step.map_or(n, |step| i64::from(step) - i64::from(at));
    if let Some(state) = top.host_defined().get::<DomState>() {
        state.requests.borrow_mut().push(HostRequest::HistoryGo(n as i32));
    }
    Ok(JsValue::undefined())
}

/// Build the `history` object: `pushState`/`replaceState`, `state`/`length`
/// getters, and request-queuing `back`/`forward`/`go` (E81-M2).
pub(crate) fn build_history(ctx: &mut Context) -> JsObject {
    let mut init = ObjectInitializer::new(ctx);

    init.function(
        NativeFunction::from_fn_ptr(|_t, args, ctx| push_state(ctx, args, false)),
        js_string!("pushState"),
        3,
    );
    init.function(
        NativeFunction::from_fn_ptr(|_t, args, ctx| push_state(ctx, args, true)),
        js_string!("replaceState"),
        3,
    );
    init.function(
        NativeFunction::from_fn_ptr(|_t, _a, ctx| history_go(ctx, -1)),
        js_string!("back"),
        0,
    );
    init.function(
        NativeFunction::from_fn_ptr(|_t, _a, ctx| history_go(ctx, 1)),
        js_string!("forward"),
        0,
    );
    init.function(
        NativeFunction::from_fn_ptr(|_t, args, ctx| {
            let n = match args.first() {
                Some(v) => v.to_i32(ctx)?,
                None => 0,
            };
            history_go(ctx, n)
        }),
        js_string!("go"),
        1,
    );

    let realm = init.context().realm().clone();
    let state_getter = NativeFunction::from_copy_closure(|_t, _a, ctx| {
        active(ctx)?;
        Ok(ctx
            .realm()
            .host_defined()
            .get::<DomState>()
            .map(|s| s.history_state.borrow().clone())
            .unwrap_or(JsValue::null()))
    });
    let state_getter = FunctionObjectBuilder::new(&realm, state_getter).build();
    init.accessor(
        js_string!("state"),
        Some(state_getter),
        None,
        Attribute::all(),
    );

    let len_getter = NativeFunction::from_copy_closure(|_t, _a, ctx| {
        active(ctx)?;
        let n = frames::joint(ctx.realm(), |j| j.len()).unwrap_or(1) as u32;
        Ok(JsValue::from(n))
    });
    let len_getter = FunctionObjectBuilder::new(&realm, len_getter).build();
    init.accessor(
        js_string!("length"),
        Some(len_getter),
        None,
        Attribute::all(),
    );

    init.build()
}
