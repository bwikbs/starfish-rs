//! E19-M3 `location` / `history` host objects. Both reflect/mutate ONLY the
//! per-render navigation state in [`DomState`] (`current_url` / `history_state`
//! / `history_length`) — never the arena, never the network. `location.hash` /
//! `location.search` setters and `history.pushState`/`replaceState` update the
//! in-memory `Url` (the latter two and `location.hash` also queue a
//! `PushState`, E85-M3); everything navigational (`href =`/`assign`/`reload`/
//! `back`/...) only queues a [`HostRequest`] for the embedder (E81-M2) —
//! dropped by a one-shot render.

use boa_engine::object::{FunctionObjectBuilder, ObjectInitializer};
use boa_engine::property::Attribute;
use boa_engine::{
    js_string, Context, JsNativeError, JsObject, JsResult, JsString, JsValue, NativeFunction,
};
use starfish_net::Url;

use super::DomState;
use crate::HostRequest;

/// E81-M2: queue a request for the embedder (acted on after the script turn).
pub(crate) fn request(ctx: &mut Context, r: HostRequest) {
    // E99-M3: only the top window asks the embedder; a frame navigates
    // itself (`location.href = …` / `reload()` queue a load of the frame).
    let Some(r) = crate::frames::navigate(ctx, r) else {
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
    let rel = match args.first() {
        Some(v) => v.to_string(ctx)?.to_std_string_escaped(),
        None => String::new(),
    };
    // E108-M1: against the document of the script that asks, which may be
    // another than the one that navigates (`frame.contentWindow.location`).
    let url = crate::frames::entry_base(ctx)
        .unwrap_or_else(|| current_url(ctx))
        .join(&rel)
        .map_err(|e| JsNativeError::typ().with_message(format!("Invalid URL: {e}")))?;
    // E153-M4: to a fragment of its own document a script is there at once.
    let old = current_url(ctx);
    let page = |u: &Url| u.as_str().split('#').next().map(str::to_string);
    if url.fragment().is_some()
        && page(&url) == page(&old)
        && crate::frames::entered(ctx) == *ctx.realm()
    {
        to_fragment(ctx, old, url, replace);
        return Ok(JsValue::undefined());
    }
    let asker = crate::frames::asker(ctx.realm()); // E143-M9
    request(ctx, HostRequest::Navigate(url, asker));
    Ok(JsValue::undefined())
}

/// E85-M3, E153-M4: a script goes from `old` to a fragment of its document, `url`.
// shortcut: the events are fired at once and not in a task; queue them when a page
// depends on the order.
fn to_fragment(ctx: &mut Context, old: Url, url: Url, replace: bool) {
    commit(ctx, url.clone(), JsValue::null(), replace || url == old, true);
    super::event::fire_at_window("popstate", &[("state", JsValue::null())], ctx);
    if url != old {
        fire_hashchange(ctx, &old, &url);
    }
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

/// A `location` getter closure that derives a string from the current `Url`.
fn loc_getter(
    init: &mut ObjectInitializer<'_>,
    name: &str,
    f: impl Fn(&Url) -> String + Copy + 'static,
) {
    let realm = init.context().realm().clone();
    let getter = NativeFunction::from_copy_closure(move |_t, _a, ctx| {
        let url = current_url(ctx);
        Ok(JsString::from(f(&url)).into())
    });
    let getter = FunctionObjectBuilder::new(&realm, getter).build();
    init.accessor(js_string!(name), Some(getter), None, Attribute::all());
}

/// Mutate the current `Url` in `DomState`, then echo it (used by setters).
fn with_url_mut(ctx: &mut Context, f: impl FnOnce(&mut Url)) {
    if let Some(state) = ctx.realm().host_defined().get::<DomState>() {
        f(&mut state.current_url.borrow_mut());
    }
}

/// Build the `location` object: read accessors over the current `Url`, settable
/// `href`/`hash`/`search`, request-queuing `assign`/`replace`/`reload`, `toString`.
pub(crate) fn build_location(ctx: &mut Context) -> JsObject {
    let mut init = ObjectInitializer::new(ctx);

    // E81-M2: `href` is settable → `Navigate`.
    let realm = init.context().realm().clone();
    let href_getter = NativeFunction::from_fn_ptr(|_t, _a, ctx| {
        Ok(JsString::from(current_url(ctx).as_str()).into())
    });
    let href_setter = NativeFunction::from_fn_ptr(|_t, args, ctx| navigate(ctx, args));
    init.accessor(
        js_string!("href"),
        Some(FunctionObjectBuilder::new(&realm, href_getter).build()),
        Some(FunctionObjectBuilder::new(&realm, href_setter).build()),
        Attribute::all(),
    );
    loc_getter(&mut init, "protocol", |u| format!("{}:", u.scheme()));
    loc_getter(&mut init, "host", |u| match u.port() {
        Some(p) => format!("{}:{}", u.host_str().unwrap_or(""), p),
        None => u.host_str().unwrap_or("").to_string(),
    });
    loc_getter(&mut init, "hostname", |u| {
        u.host_str().unwrap_or("").to_string()
    });
    loc_getter(&mut init, "port", |u| {
        u.port().map(|p| p.to_string()).unwrap_or_default()
    });
    loc_getter(&mut init, "origin", |u| u.origin().ascii_serialization());
    loc_getter(&mut init, "pathname", |u| u.path().to_string());
    loc_getter(&mut init, "search", |u| match u.query() {
        Some(q) if !q.is_empty() => format!("?{q}"),
        _ => String::new(),
    });
    loc_getter(&mut init, "hash", |u| match u.fragment() {
        Some(f) if !f.is_empty() => format!("#{f}"),
        _ => String::new(),
    });

    // Settable hash / search (strip the leading sigil).
    settable(
        &mut init,
        "hash",
        |u| match u.fragment() {
            Some(f) if !f.is_empty() => format!("#{f}"),
            _ => String::new(),
        },
        |ctx, v| {
            // E85-M3: a fragment change is a new same-document entry (no state).
            let frag = v.strip_prefix('#').unwrap_or(&v);
            let old = current_url(ctx);
            let mut url = old.clone();
            url.set_fragment(if frag.is_empty() { None } else { Some(frag) });
            if url == old {
                return;
            }
            to_fragment(ctx, old, url, false);
        },
    );
    settable(
        &mut init,
        "search",
        |u| match u.query() {
            Some(q) if !q.is_empty() => format!("?{q}"),
            _ => String::new(),
        },
        |ctx, v| {
            let q = v.strip_prefix('?').unwrap_or(&v);
            with_url_mut(ctx, |u| {
                u.set_query(if q.is_empty() { None } else { Some(q) });
            });
        },
    );

    for (name, replace) in [("assign", false), ("replace", true)] {
        init.function(
            NativeFunction::from_copy_closure(move |_t, args, ctx| go(ctx, args, replace)),
            js_string!(name),
            1,
        );
    }
    init.function(
        NativeFunction::from_fn_ptr(|_t, _a, ctx| {
            request(ctx, HostRequest::Reload);
            Ok(JsValue::undefined())
        }),
        js_string!("reload"),
        0,
    );
    init.function(
        NativeFunction::from_fn_ptr(|_t, _a, ctx| {
            Ok(JsString::from(current_url(ctx).as_str()).into())
        }),
        js_string!("toString"),
        0,
    );

    init.build()
}

/// Add a read+write accessor (`hash`/`search`): a getter mirroring the current
/// value plus a setter that mutates the `Url`. (Re-defines the name set by
/// `loc_getter` WITH a setter, so it must run after `loc_getter`.)
fn settable(
    init: &mut ObjectInitializer<'_>,
    name: &str,
    get: impl Fn(&Url) -> String + Copy + 'static,
    set: impl Fn(&mut Context, String) + Copy + 'static,
) {
    let realm = init.context().realm().clone();
    let getter = NativeFunction::from_copy_closure(move |_t, _a, ctx| {
        let url = current_url(ctx);
        Ok(JsString::from(get(&url)).into())
    });
    let setter = NativeFunction::from_copy_closure(move |_t, args, ctx| {
        let v = match args.first() {
            Some(v) => v.to_string(ctx)?.to_std_string_escaped(),
            None => String::new(),
        };
        set(ctx, v);
        Ok(JsValue::undefined())
    });
    let getter = FunctionObjectBuilder::new(&realm, getter).build();
    let setter = FunctionObjectBuilder::new(&realm, setter).build();
    init.accessor(
        js_string!(name),
        Some(getter),
        Some(setter),
        Attribute::all(),
    );
}

/// E85-M3: make `url` the current entry: store `state` under a fresh id,
/// update `location` / `document.URL` / `history.state` (+ `length` unless
/// `replace`) and queue `PushState`. No load, no events.
fn commit(ctx: &mut Context, url: Url, state: JsValue, replace: bool, jump: bool) {
    let Some(id) = ctx.realm().host_defined().get::<DomState>().map(|s| {
        // shortcut: entries are never dropped (one slot per pushState).
        let mut states = s.history_states.borrow_mut();
        states.push(state.clone());
        let id = (states.len() - 1) as u32;
        *s.history_state.borrow_mut() = state;
        // shortcut: the shell's real session-history length is not known to
        // scripts; this only counts the document's own entries.
        let (entries, at) = &mut *s.history_entries.borrow_mut();
        if entries.is_empty() {
            entries.push((s.current_url.borrow().clone(), None));
        }
        if replace {
            entries[*at] = (url.clone(), Some(id));
        } else {
            entries.truncate(*at + 1);
            entries.push((url.clone(), Some(id)));
            *at += 1;
        }
        s.history_length.set(entries.len() as u32);
        id
    }) else {
        return;
    };
    set_current_url(ctx, &url);
    request(ctx, HostRequest::PushState { url, replace, id, jump });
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

/// E85-M3 `ScriptSession::traverse`: switch to the same-document entry
/// `(url, id)`, then fire `popstate` and (fragment changed) `hashchange` at the
/// window. Returns the messages of the listener throws.
/// E153-M4: `new`: that is a new entry, after this one.
pub(crate) fn traverse(ctx: &mut Context, url: &Url, id: Option<u32>, new: bool) -> Vec<String> {
    let Some(state) = ctx.realm().host_defined().get::<DomState>().map(|s| {
        let (entries, at) = &mut *s.history_entries.borrow_mut();
        if new {
            if entries.is_empty() {
                entries.push((s.current_url.borrow().clone(), None));
            }
            entries.truncate(*at + 1);
            entries.push((url.clone(), id));
            *at += 1;
            s.history_length.set(entries.len() as u32);
        } else if let Some(i) = entries.iter().position(|e| e.0 == *url && e.1 == id) {
            *at = i;
        }
        s.event_errors.take(); // drop throws left over from an earlier dispatch
        let state = id
            .and_then(|i| s.history_states.borrow().get(i as usize).cloned())
            .unwrap_or(JsValue::null());
        *s.history_state.borrow_mut() = state.clone();
        state
    }) else {
        return Vec::new();
    };
    let old = current_url(ctx);
    set_current_url(ctx, url);
    super::event::fire_at_window("popstate", &[("state", state)], ctx);
    if old.fragment() != url.fragment() {
        fire_hashchange(ctx, &old, url);
    }
    match ctx.realm().host_defined().get::<DomState>() {
        Some(s) => s.event_errors.take(),
        None => Vec::new(),
    }
}

/// `history.pushState(state, unused, url)` / `replaceState`: resolve `url`
/// against the current URL (absent / null → unchanged); a cross-origin or
/// unparsable one throws a `SecurityError`.
fn push_state(ctx: &mut Context, args: &[JsValue], replace: bool) -> JsResult<JsValue> {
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
    let state = crate::worker::clone::write_stored(&args.first().cloned().unwrap_or_default(), ctx)?;
    let state = crate::worker::clone::read(&state, ctx)?;
    commit(ctx, url, state, replace, false);
    Ok(JsValue::undefined())
}

/// E81-M2: `history.go(n)` → `HistoryGo(n)`; a zero delta is a reload.
/// E144-M7: a page that runs to its end without an embedder (virtual time) goes
/// between its own same-document entries by itself, in a task.
fn history_go(ctx: &mut Context, n: i32) -> JsResult<JsValue> {
    let alone = super::timer::alone(ctx);
    let target = ctx.realm().host_defined().get::<DomState>().and_then(|s| {
        let (entries, at) = &*s.history_entries.borrow();
        let i = usize::try_from(*at as i64 + i64::from(n)).ok()?;
        (n != 0 && alone && i < entries.len()).then_some(())
    });
    if target.is_some() {
        let go = NativeFunction::from_fn_ptr(|_t, args, ctx| {
            let n = args.first().map_or(Ok(0), |v| v.to_i32(ctx))?;
            let entry = ctx.realm().host_defined().get::<DomState>().and_then(|s| {
                let (entries, at) = &*s.history_entries.borrow();
                entries.get(usize::try_from(*at as i64 + i64::from(n)).ok()?).cloned()
            });
            if let Some((url, id)) = entry {
                for message in traverse(ctx, &url, id, false) {
                    super::script::record(ctx, message);
                }
            }
            Ok(JsValue::undefined())
        });
        let go = FunctionObjectBuilder::new(&ctx.realm().clone(), go).build();
        // 1 ms on: a page that goes back and forth for ever lets its timers run.
        super::timer::schedule(ctx, go.into(), 1, None, false, &[n.into()]);
        return Ok(JsValue::undefined());
    }
    let r = if n == 0 {
        HostRequest::Reload
    } else {
        HostRequest::HistoryGo(n)
    };
    request(ctx, r);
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
        let n = ctx
            .realm()
            .host_defined()
            .get::<DomState>()
            .map(|s| s.history_length.get())
            .unwrap_or(1);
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
