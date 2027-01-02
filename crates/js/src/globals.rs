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
/// What `navigator.userAgent` says.
pub const USER_AGENT: &str = "Mozilla/5.0 (compatible; starfish-rs/0.0)";

/// Register `window`/`navigator`/`location`/`document` on the global object.
/// `shared` is the in-flight `Rc<RefCell<Document>>` (read here for the
/// `document.title` probe; M2 clones it into the real DOM binding).
pub(crate) fn install(
    ctx: &mut Context,
    shared: &Rc<RefCell<Document>>,
    base: &Url,
    loader: &dyn ResourceLoader,
    sheets: Option<Rc<Vec<starfish_css::Stylesheet>>>,
    viewport: starfish_style::Viewport,
) {
    let host = ctx.set_host_sources(true); // E168-M1: our scripts are in no `stack`
    // window === globalThis: register `window` as the realm's global object so
    // `window.foo` and a bare `foo` reference the same global.
    let global = ctx.realm().global_this().clone();
    let _ = ctx.register_global_property(js_string!("window"), global.clone(), Attribute::all());
    // E97-M2: `self` is the window too (testharness.js walks `self` …
    // `parent`). E99-M3: `parent`, `top` and `frames` come from
    // `frames::install` below (a frame's are its embedder's).
    let _ = ctx.register_global_property(js_string!("self"), global.clone(), Attribute::all());

    // navigator.userAgent (read-only); E86-M3: language / languages / cookieEnabled.
    let mut own = crate::inspect::setup(); // E186-M2
    if own.languages.is_empty() {
        own.languages = vec!["en-US".into(), "en".into()];
    }
    let languages = own.languages.iter().map(|l| JsString::from(l.as_str()).into());
    let languages = JsArray::from_iter(languages, ctx);
    let navigator = ObjectInitializer::new(ctx)
        .property(
            js_string!("userAgent"),
            JsString::from(own.user_agent.as_deref().unwrap_or(USER_AGENT)),
            Attribute::READONLY,
        )
        .property(
            js_string!("language"),
            JsString::from(own.languages[0].as_str()),
            Attribute::READONLY,
        )
        .property(js_string!("languages"), languages, Attribute::READONLY)
        .property(js_string!("cookieEnabled"), true, Attribute::READONLY)
        // E96-M2: MediaWiki's `jquery.client` lower-cases it; "" = unknown.
        .property(js_string!("platform"), JsString::from(own.platform.unwrap_or_default().as_str()), Attribute::READONLY)
        .build();
    let _ = ctx.register_global_property(js_string!("navigator"), navigator, Attribute::all());

    // E86-M3: window.isSecureContext, fixed by the document URL.
    let secure = matches!(base.scheme(), "https" | "wss" | "file")
        || base.scheme() == "http"
            && matches!(base.host_str(), Some("localhost" | "127.0.0.1" | "[::1]"));
    // E190-M4: a frame in a page that is not secure is not either, and `about:blank` and
    // `srcdoc` are what the page is.
    let secure = match crate::frames::parent_window(ctx) {
        Some(page) => (secure || base.scheme() == "about") && crate::dom::handler::secure(&page, ctx),
        None => secure,
    };
    let _ =
        ctx.register_global_property(js_string!("isSecureContext"), secure, Attribute::READONLY);
    install_crypto(ctx);

    // document: the real DOM binding (E4-M2) — a `Node` host object over the
    // arena root, plus a read-only `URL` own-property (the base href, which the
    // class can't carry). `install` registers the `Node` class + the cache.
    install_window_events(ctx); // (before `html.js`, which replaces them)
    match crate::dom::install(ctx, shared, base, loader, sheets, viewport) {
        Ok(document) => {
            let _ = document.create_data_property(js_string!("URL"), JsString::from(base.as_str()), ctx);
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

    // E4-M3: timers. (E107-M4: `Event` and the other interfaces come from
    // `dom::interfaces`.)
    install_timers(ctx);

    // E107-M6: the `CSS` namespace and the `CSSStyleDeclaration` interface.
    let _ = crate::dom::cssom::install(ctx);
    // E8-M1: window.getComputedStyle(el). E108-M3: in `computed.js`.
    crate::dom::computed::install(ctx);
    crate::dom::sheets::install(ctx); // E108-M3: the live CSSOM
    if let Err(e) = crate::dom::highlight::install(ctx) {
        debug_assert!(false, "highlight shim failed: {e}"); // E222-M1
    }

    // E98-M5: fetch, Headers / Request / Response and XMLHttpRequest (a
    // shim over `dom::interfaces`, so after `dom::install` and the timers).
    fetch::install(ctx);
    crate::dom::media::install(ctx); // E143-M2
    crate::dom::eventsource::install(ctx); // E102-M3
    #[cfg(feature = "websocket")] // E104-M5
    crate::dom::websocket::install(ctx); // E102-M2
    crate::dom::animation::install(ctx); // E100-M4
    if let Err(e) = crate::dom::view_transition::install(ctx) {
        debug_assert!(false, "view transition shim failed: {e}"); // E234-M5
    }
    #[cfg(feature = "workers")] // E104-M5
    crate::worker::install(ctx); // E102-M4
    #[cfg(feature = "wasm")]
    crate::wasm::install(ctx); // E165: after `fetch`
    #[cfg(feature = "idb")]
    crate::idb::install(ctx); // E106-M2
    #[cfg(feature = "webcrypto")]
    crate::crypto::install(ctx); // E106-M3: after `crypto` (install_crypto)

    // E8-M3: localStorage / sessionStorage. E124-M1: `html.js` makes them,
    // over the stores `dom::install` gave it.

    // E33-M3: the customElements registry.
    crate::dom::custom_elements::install(ctx);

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

    // E43-M3: structuredClone + queueMicrotask (AbortController/AbortSignal are
    // registered as classes in dom::install above).
    crate::dom::util::install_globals(ctx);
    crate::dom::message::install(ctx); // E99-M4
    crate::dom::clipboard::install(ctx); // E101-M3
    crate::dom::view::install(ctx); // E105-M3b
    crate::dom::window::install(ctx); // E108-M2
    crate::dom::fonts::install(ctx); // E152-M4
    #[cfg(not(feature = "intl"))]
    crate::intl::install(ctx); // E154-M2

    // E52-M2: NodeFilter (SHOW_*/FILTER_* constants). NodeIterator/TreeWalker are
    // registered as classes in dom::install above; minted by document factories.
    let node_filter = crate::dom::traversal::build_node_filter(ctx);
    let _ = ctx.register_global_property(js_string!("NodeFilter"), node_filter, Attribute::WRITABLE | Attribute::CONFIGURABLE);

    // E99-M3: the realm's place in the page's frame tree: `parent`, `top`,
    // `frames`, `length`, `frameElement`, `iframe.contentWindow`, ….
    crate::frames::install(ctx);
    ctx.set_host_sources(host);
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
    let not_int = || type_err("getRandomValues needs an integer typed array");
    let obj = args
        .first()
        .and_then(JsValue::as_object)
        .ok_or_else(not_int)?;
    // E106-M3: a float array or a DataView is a TypeMismatchError (WebCrypto §10.1.1).
    let mismatch = |ctx: &mut Context| crate::dom::interfaces::dom_err(ctx, "TypeMismatchError", "getRandomValues needs an integer typed array");
    let Ok(arr) = JsTypedArray::from_object(obj.clone()) else {
        return Err(if obj.is::<boa_engine::builtins::dataview::DataView>() { mismatch(ctx) } else { not_int() });
    };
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
        return Err(mismatch(ctx));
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
pub(crate) fn random_uuid(_t: &JsValue, _a: &[JsValue], _ctx: &mut Context) -> JsResult<JsValue> {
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
/// under `WINDOW_KEY` (E107-M4: the generic `EventTarget` methods).
fn install_window_events(ctx: &mut Context) {
    for (name, len, f) in [
        (
            "addEventListener",
            2,
            event::add_event_listener as crate::dom::NativeFn,
        ),
        ("removeEventListener", 2, event::remove_event_listener),
        ("dispatchEvent", 1, event::dispatch_event),
    ] {
        // (`html.js` puts those of `EventTarget.prototype` in their place.)
        let _ =
            ctx.register_global_callable(JsString::from(name), len, NativeFunction::from_fn_ptr(f));
    }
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
