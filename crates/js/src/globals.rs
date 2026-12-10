//! Minimal globals so common scripts don't `ReferenceError`: `window` aliasing
//! `globalThis`, a read-only `navigator.userAgent`, a `location.*` reflecting the
//! document `Url`, and a trivial read-only `document` stub (`title`, `URL`). NO
//! DOM bindings — those are E4-M2 (§4.2 of the design note). The `&shared` handle
//! is taken now (unused in M1) so M2 clones it into the real `document` host
//! object at the same install seam.

use std::cell::RefCell;
use std::rc::Rc;

use boa_engine::object::builtins::{JsArray, JsArrayBuffer, JsTypedArray};
use boa_engine::{
    js_string, object::FunctionObjectBuilder, object::ObjectInitializer, property::Attribute,
    Context, JsNativeError, JsResult, JsString, JsValue, NativeFunction,
};

use crate::dom::{event, fetch, timer, type_err};
use starfish_dom::{Document, NodeKind};
use starfish_net::{ResourceLoader, Url};

/// The single UA literal the project standardizes on (placeholder).
pub(crate) const USER_AGENT: &str = "Mozilla/5.0 (compatible; starfish-rs/0.0)";

/// Register `window`/`navigator`/`location`/`document` on the global object.
/// `shared` is the in-flight `Rc<RefCell<Document>>` (read here for the
/// `document.title` probe; M2 clones it into the real DOM binding).
pub(crate) fn install(
    ctx: &mut Context,
    shared: &Rc<RefCell<Document>>,
    base: &Url,
    loader: &dyn ResourceLoader,
    sheets: Rc<Vec<starfish_css::Stylesheet>>,
    viewport_width: f32,
) {
    // window === globalThis: register `window` as the realm's global object so
    // `window.foo` and a bare `foo` reference the same global.
    let global = ctx.global_object();
    let _ = ctx.register_global_property(js_string!("window"), global.clone(), Attribute::all());
    // E97-M2: `self`, `parent` and `top` are the window too (testharness.js
    // walks `self` … `parent`).
    // shortcut: every document is a top-level one, give iframes their parent
    // when they get their own script context.
    for name in ["self", "parent", "top"] {
        let _ =
            ctx.register_global_property(JsString::from(name), global.clone(), Attribute::all());
    }
    // E96-M2: the window scroll position jQuery's `.offset()` adds.
    // shortcut: always 0 (scripts see the unscrolled page), wire the shell's
    // scroll offset in when a page reads it after scrolling.
    for name in ["pageXOffset", "pageYOffset", "scrollX", "scrollY"] {
        let _ = ctx.register_global_property(JsString::from(name), 0, Attribute::all());
    }

    // navigator.userAgent (read-only); E86-M3: language / languages / cookieEnabled.
    let languages = JsArray::from_iter([js_string!("en-US").into(), js_string!("en").into()], ctx);
    let navigator = ObjectInitializer::new(ctx)
        .property(
            js_string!("userAgent"),
            JsString::from(USER_AGENT),
            Attribute::READONLY,
        )
        .property(
            js_string!("language"),
            js_string!("en-US"),
            Attribute::READONLY,
        )
        .property(js_string!("languages"), languages, Attribute::READONLY)
        .property(js_string!("cookieEnabled"), true, Attribute::READONLY)
        // E96-M2: MediaWiki's `jquery.client` lower-cases it; "" = unknown.
        .property(js_string!("platform"), js_string!(""), Attribute::READONLY)
        .build();
    let _ = ctx.register_global_property(js_string!("navigator"), navigator, Attribute::all());

    // E86-M3: window.isSecureContext, fixed by the document URL.
    let secure = matches!(base.scheme(), "https" | "wss" | "file")
        || base.scheme() == "http"
            && matches!(base.host_str(), Some("localhost" | "127.0.0.1" | "[::1]"));
    let _ =
        ctx.register_global_property(js_string!("isSecureContext"), secure, Attribute::READONLY);
    install_crypto(ctx);

    // document: the real DOM binding (E4-M2) — a `Node` host object over the
    // arena root, plus a read-only `URL` own-property (the base href, which the
    // class can't carry). `install` registers the `Node` class + the cache.
    match crate::dom::install(ctx, shared, base, loader, sheets, viewport_width) {
        Ok(document) => {
            let _ = document.set(js_string!("URL"), JsString::from(base.as_str()), false, ctx);
            let _ =
                ctx.register_global_property(js_string!("document"), document, Attribute::all());
        }
        Err(_) => {
            // Should not happen, but never fail script setup: fall back to the
            // M1 read-only stub so `document.title`/`URL` still resolve.
            let document = build_document_stub(ctx, shared, base);
            let _ =
                ctx.register_global_property(js_string!("document"), document, Attribute::all());
        }
    }

    // E4-M3: timers, window-level EventTarget methods, the Event constructor.
    install_timers(ctx);
    install_window_events(ctx);
    install_event_constructor(ctx);

    // E8-M1: window.getComputedStyle(el).
    let _ = ctx.register_global_callable(
        js_string!("getComputedStyle"),
        1,
        NativeFunction::from_fn_ptr(crate::dom::computed::get_computed_style),
    );
    // E107-M6: the `CSS` namespace and the `CSSStyleDeclaration` interface.
    let _ = crate::dom::cssom::install(ctx);

    // E8-M2: fetch(url[, init]). (XMLHttpRequest is registered in dom::install.)
    let _ = ctx.register_global_callable(
        js_string!("fetch"),
        1,
        NativeFunction::from_fn_ptr(fetch::fetch),
    );

    // E8-M3: localStorage / sessionStorage — two independent in-memory stores
    // (READONLY global properties; the backing Vecs live in DomState, seeded by
    // dom::install above). URL/URLSearchParams are registered as classes there.
    if let Some((local_map, session_map)) = crate::dom::storage::maps(ctx) {
        let local = crate::dom::storage::build_storage_object(local_map, ctx);
        let session = crate::dom::storage::build_storage_object(session_map, ctx);
        let _ =
            ctx.register_global_property(js_string!("localStorage"), local, Attribute::READONLY);
        let _ = ctx.register_global_property(
            js_string!("sessionStorage"),
            session,
            Attribute::READONLY,
        );
    }

    // E33-M3: customElements registry (define + connectedCallback upgrade). The
    // backing map lives in DomState (seeded by dom::install above); the global
    // just exposes the methods. Born before scripts run, unused if never called.
    let custom_elements = crate::dom::custom_elements::build(ctx);
    let _ = ctx.register_global_property(
        js_string!("customElements"),
        custom_elements,
        Attribute::READONLY,
    );

    // E19-M3: location / history (reflect DomState.current_url etc.) + matchMedia.
    let location = crate::dom::navigation::build_location(ctx);
    // E81-M2: an accessor, so `location = 'x'` / `window.location = 'x'`
    // navigates instead of replacing the object.
    let realm = ctx.realm().clone();
    let get = NativeFunction::from_copy_closure_with_captures(
        |_t, _a, location, _ctx| Ok(location.clone().into()),
        location,
    );
    let set = NativeFunction::from_fn_ptr(|_t, args, ctx| {
        crate::dom::navigation::navigate(ctx, args)
    });
    let _ = ctx.global_object().define_property_or_throw(
        js_string!("location"),
        boa_engine::property::PropertyDescriptor::builder()
            .get(FunctionObjectBuilder::new(&realm, get).build())
            .set(FunctionObjectBuilder::new(&realm, set).build())
            .enumerable(true)
            .configurable(true),
        ctx,
    );
    let history = crate::dom::navigation::build_history(ctx);
    let _ = ctx.register_global_property(js_string!("history"), history, Attribute::all());
    let _ = ctx.register_global_callable(
        js_string!("matchMedia"),
        1,
        NativeFunction::from_fn_ptr(crate::dom::media::match_media),
    );

    // E43-M3: structuredClone + queueMicrotask (AbortController/AbortSignal are
    // registered as classes in dom::install above).
    crate::dom::util::install_globals(ctx);

    // E52-M2: NodeFilter (SHOW_*/FILTER_* constants). NodeIterator/TreeWalker are
    // registered as classes in dom::install above; minted by document factories.
    let node_filter = crate::dom::traversal::build_node_filter(ctx);
    let _ = ctx.register_global_property(js_string!("NodeFilter"), node_filter, Attribute::all());
}

/// Register `setTimeout`/`setInterval`/`clearTimeout`/`clearInterval` as global
/// callables (they enqueue into the host-defined timer queue).
fn install_timers(ctx: &mut Context) {
    let _ = ctx.register_global_callable(
        js_string!("setTimeout"),
        2,
        NativeFunction::from_fn_ptr(timer::set_timeout),
    );
    let _ = ctx.register_global_callable(
        js_string!("setInterval"),
        2,
        NativeFunction::from_fn_ptr(timer::set_interval),
    );
    let _ = ctx.register_global_callable(
        js_string!("clearTimeout"),
        1,
        NativeFunction::from_fn_ptr(timer::clear_timer),
    );
    let _ = ctx.register_global_callable(
        js_string!("clearInterval"),
        1,
        NativeFunction::from_fn_ptr(timer::clear_timer),
    );
    let _ = ctx.register_global_callable(
        js_string!("requestAnimationFrame"),
        1,
        NativeFunction::from_fn_ptr(timer::request_animation_frame),
    );
    let _ = ctx.register_global_callable(
        js_string!("cancelAnimationFrame"),
        1,
        NativeFunction::from_fn_ptr(timer::cancel_animation_frame),
    );
    // E80-M1: `performance.now()` reads the same virtual clock.
    let performance = ObjectInitializer::new(ctx)
        .function(
            NativeFunction::from_fn_ptr(timer::performance_now),
            js_string!("now"),
            0,
        )
        .build();
    let _ = ctx.register_global_property(js_string!("performance"), performance, Attribute::all());
}

/// E86-M3: `crypto.getRandomValues(typedArray)` / `crypto.randomUUID()` from OS
/// randomness.
fn install_crypto(ctx: &mut Context) {
    let crypto = ObjectInitializer::new(ctx)
        .function(
            NativeFunction::from_fn_ptr(get_random_values),
            js_string!("getRandomValues"),
            1,
        )
        .function(
            NativeFunction::from_fn_ptr(random_uuid),
            js_string!("randomUUID"),
            0,
        )
        .build();
    let _ = ctx.register_global_property(js_string!("crypto"), crypto, Attribute::all());
}

/// Fill an integer typed array in place (its view of the buffer) and return it.
fn get_random_values(_t: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    use boa_engine::builtins::typed_array::TypedArrayKind as K;
    let not_int = || type_err("TypeMismatchError: getRandomValues needs an integer typed array");
    let obj = args
        .first()
        .and_then(JsValue::as_object)
        .ok_or_else(not_int)?;
    let arr = JsTypedArray::from_object(obj.clone())?;
    if !matches!(
        arr.kind(),
        Some(
            K::Int8
                | K::Uint8
                | K::Uint8Clamped
                | K::Int16
                | K::Uint16
                | K::Int32
                | K::Uint32
                | K::BigInt64
                | K::BigUint64
        )
    ) {
        return Err(not_int());
    }
    let (offset, len) = (arr.byte_offset(ctx)?, arr.byte_length(ctx)?);
    if len > 65536 {
        // shortcut: a RangeError named in the message (no DOMException type),
        // add DOMException when a site checks `e.name === 'QuotaExceededError'`.
        return Err(JsNativeError::range()
            .with_message("QuotaExceededError: getRandomValues over 65536 bytes")
            .into());
    }
    let buffer = arr.buffer(ctx)?.as_object().ok_or_else(not_int)?;
    if let Some(mut data) = JsArrayBuffer::from_object(buffer)?.data_mut() {
        getrandom::fill(&mut data[offset..offset + len]).map_err(|e| type_err(&e.to_string()))?;
    }
    Ok(obj.into())
}

/// An RFC 4122 version-4 UUID, lowercase.
fn random_uuid(_t: &JsValue, _a: &[JsValue], _ctx: &mut Context) -> JsResult<JsValue> {
    let mut b = [0u8; 16];
    getrandom::fill(&mut b).map_err(|e| type_err(&e.to_string()))?;
    b[6] = (b[6] & 0x0f) | 0x40;
    b[8] = (b[8] & 0x3f) | 0x80;
    let h: String = b.iter().map(|x| format!("{x:02x}")).collect();
    let uuid = format!(
        "{}-{}-{}-{}-{}",
        &h[..8],
        &h[8..12],
        &h[12..16],
        &h[16..20],
        &h[20..]
    );
    Ok(JsString::from(uuid).into())
}

/// `window === globalThis`, so a bare `addEventListener('load', …)` and
/// `window.addEventListener('load', …)` both hit these global callables, keyed
/// under `WINDOW_KEY`.
fn install_window_events(ctx: &mut Context) {
    let _ = ctx.register_global_callable(
        js_string!("addEventListener"),
        2,
        NativeFunction::from_fn_ptr(event::window_add_listener),
    );
    let _ = ctx.register_global_callable(
        js_string!("removeEventListener"),
        2,
        NativeFunction::from_fn_ptr(event::window_remove_listener),
    );
}

/// Expose a minimal `Event` constructor: `new Event('x')` / `Event('x')`.
fn install_event_constructor(ctx: &mut Context) {
    let realm = ctx.realm().clone();
    let ctor = FunctionObjectBuilder::new(
        &realm,
        NativeFunction::from_fn_ptr(event::event_constructor),
    )
    .name(js_string!("Event"))
    .constructor(true)
    .build();
    // `ev instanceof Event` needs a prototype object (`build_event` chains to it).
    let proto = boa_engine::JsObject::with_object_proto(ctx.intrinsics());
    let _ = ctor.set(js_string!("prototype"), proto, false, ctx);
    let _ = ctx.register_global_property(js_string!("Event"), ctor, Attribute::all());
}

/// Trivial read-only `document` stub: `title` (first `<title>` text) + `URL`.
/// NOT the DOM binding (that is M2 — it replaces this stub at the same seam).
fn build_document_stub(
    ctx: &mut Context,
    shared: &Rc<RefCell<Document>>,
    base: &Url,
) -> boa_engine::JsObject {
    let title = document_title(&shared.borrow());
    ObjectInitializer::new(ctx)
        .property(
            js_string!("title"),
            JsString::from(title),
            Attribute::READONLY,
        )
        .property(
            js_string!("URL"),
            JsString::from(base.as_str()),
            Attribute::READONLY,
        )
        .build()
}

/// Text of the document's first `<title>` element, or `""`.
fn document_title(doc: &Document) -> String {
    let mut stack = vec![doc.root()];
    while let Some(id) = stack.pop() {
        if doc.tag_name(id) == Some("title") {
            let mut s = String::new();
            for c in doc.children(id) {
                if let NodeKind::Text(t) = doc.kind(c) {
                    s.push_str(t);
                }
            }
            return s;
        }
        for c in doc.children(id).into_iter().rev() {
            stack.push(c);
        }
    }
    String::new()
}
