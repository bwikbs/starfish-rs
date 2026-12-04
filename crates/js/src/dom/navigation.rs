//! E19-M3 `location` / `history` host objects. Both reflect/mutate ONLY the
//! per-render navigation state in [`DomState`] (`current_url` / `history_state`
//! / `history_length`) — never the arena, never the network. `location.hash` /
//! `location.search` setters and `history.pushState`/`replaceState` update the
//! in-memory `Url`; everything navigational (`href =`/`assign`/`reload`/`back`/...)
//! only queues a [`HostRequest`] for the embedder (E81-M2) — dropped by a
//! one-shot render.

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
    if let Some(state) = ctx.realm().host_defined().get::<DomState>() {
        state.requests.borrow_mut().push(r);
    }
}

/// E81-M2: `location.href = url` / `assign(url)` / `replace(url)` — resolve
/// against the current URL and queue `Navigate`; an unparsable URL throws.
pub(crate) fn navigate(ctx: &mut Context, args: &[JsValue]) -> JsResult<JsValue> {
    let rel = match args.first() {
        Some(v) => v.to_string(ctx)?.to_std_string_escaped(),
        None => String::new(),
    };
    let url = current_url(ctx)
        .join(&rel)
        .map_err(|e| JsNativeError::typ().with_message(format!("Invalid URL: {e}")))?;
    request(ctx, HostRequest::Navigate(url));
    Ok(JsValue::undefined())
}

/// Read the current navigation `Url` from `DomState` (clone). Falls back to a
/// dummy `about:blank` if state is somehow missing (never panics).
fn current_url(ctx: &mut Context) -> Url {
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
            let frag = v.strip_prefix('#').unwrap_or(&v);
            with_url_mut(ctx, |u| {
                u.set_fragment(if frag.is_empty() { None } else { Some(frag) });
            });
            let url = current_url(ctx);
            request(ctx, HostRequest::Navigate(url)); // E81-M2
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

    for name in ["assign", "replace"] {
        init.function(
            NativeFunction::from_fn_ptr(|_t, args, ctx| navigate(ctx, args)),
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

/// `history.pushState(state, title, url)` — resolve `url` against the base, store
/// `state`, bump `length`. `replaceState` skips the length bump.
fn push_state(ctx: &mut Context, args: &[JsValue], bump_length: bool) -> JsResult<JsValue> {
    // Resolve the optional url arg against the base BEFORE borrowing state mut.
    let url_arg = match args.get(2) {
        Some(v) if v.is_string() => Some(v.to_string(ctx)?.to_std_string_escaped()),
        _ => None,
    };
    let state_val = args.first().cloned().unwrap_or(JsValue::null());
    if let Some(s) = ctx.realm().host_defined().get::<DomState>() {
        if let Some(rel) = url_arg {
            let resolved = s.base.join(&rel).ok();
            if let Some(u) = resolved {
                *s.current_url.borrow_mut() = u;
            }
        }
        *s.history_state.borrow_mut() = state_val;
        if bump_length {
            s.history_length
                .set(s.history_length.get().saturating_add(1));
        }
    }
    Ok(JsValue::undefined())
}

/// E81-M2: `history.go(n)` → `HistoryGo(n)`; a zero delta is a reload.
fn history_go(ctx: &mut Context, n: i32) -> JsResult<JsValue> {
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
        NativeFunction::from_fn_ptr(|_t, args, ctx| push_state(ctx, args, true)),
        js_string!("pushState"),
        3,
    );
    init.function(
        NativeFunction::from_fn_ptr(|_t, args, ctx| push_state(ctx, args, false)),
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
