//! E102-M5: the script side of Content Security Policy
//! (`starfish_net::csp`): the checks the bindings call before they run or
//! load something, `securitypolicyviolation` events, and the `eval` host hook.
//! The policies live on the document (`starfish_dom::Document::csp`, set by
//! the page loader).
// shortcut: nothing is reported (`report-uri` / `report-to`), and the event
// carries no `originalPolicy` / `sample` / source position; add them when a
// page reads them.

use boa_engine::builtins::promise::{OperationType, Promise};
use boa_engine::context::intrinsics::Intrinsics;
use boa_engine::context::HostHooks;
use boa_engine::job::JobCallback;
use boa_engine::object::builtins::JsFunction;
use boa_engine::object::ObjectInitializer;
use boa_engine::property::Attribute;
use boa_engine::realm::Realm;
use boa_engine::{
    js_string, Context, JsNativeError, JsObject, JsResult, JsString, JsValue, NativeFunction,
};
use starfish_dom::NodeId;
use starfish_net::csp::Csp;
use starfish_net::fetch::Load;
use starfish_net::{Resource, ResourceLoader, Ticket, Url};

use super::{wrap_node, DomState, NodeHandle};

/// The context's host hooks: `eval`, `new Function` and string timers ask
/// `script-src` for `'unsafe-eval'`.
pub(crate) struct Hooks;

thread_local! {
    /// The code made next is a script the engine loaded (`importScripts`).
    pub(crate) static LOADED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

impl HostHooks for Hooks {
    fn create_global_object(&self, intrinsics: &Intrinsics) -> JsObject {
        let proto = intrinsics.constructors().object().prototype();
        JsObject::from_proto_and_data(proto, crate::frames::Window::default())
    }

    fn create_global_this(&self, _: &Intrinsics) -> Option<JsObject> {
        crate::frames::WINDOW.take() // E167-M1
    }

    fn ensure_can_compile_strings(
        &self,
        _realm: Realm,
        _parameters: &[JsString],
        _body: &JsString,
        _direct: bool,
        ctx: &mut Context,
    ) -> JsResult<()> {
        super::report::makes_code(ctx);
        if LOADED.take() || policies(ctx).allows_eval() {
            return Ok(());
        }
        violation(ctx, None, "script-src", "eval");
        Err(JsNativeError::eval()
            .with_message("Refused to evaluate a string as JavaScript: 'unsafe-eval' is not allowed by the Content Security Policy")
            .into())
    }

    fn make_job_callback(&self, callback: JsFunction, ctx: &mut Context) -> JobCallback {
        super::message::job_callback(callback, ctx)
    }

    fn call_job_callback(
        &self,
        job: &JobCallback,
        this: &JsValue,
        args: &[JsValue],
        ctx: &mut Context,
    ) -> JsResult<JsValue> {
        let result = super::message::call_job(job, this, args, ctx);
        super::report::callback_threw(result.as_ref().err(), ctx);
        result
    }

    /// E172-M3
    #[cfg(not(feature = "intl"))]
    fn local_timezone_name(&self, at: i64) -> Option<String> {
        Some(crate::intl::local_name(at))
    }

    /// E108-M2
    fn promise_rejection_tracker(&self, promise: &JsObject<Promise>, operation: OperationType, ctx: &mut Context) {
        super::report::track(promise.clone().upcast(), operation, ctx);
    }
}

/// The document's policies (none outside a DOM context).
pub(crate) fn policies(ctx: &Context) -> Csp {
    let host = ctx.realm().host_defined();
    let state = host.get::<DomState>();
    let doc = state.and_then(|s| s.doc.try_borrow().ok());
    doc.map_or_else(Csp::default, |d| Csp::of(d.csp()))
}

/// The `nonce` attribute of element `el`.
fn nonce(ctx: &Context, el: Option<NodeId>) -> Option<String> {
    let host = ctx.realm().host_defined();
    let doc = host.get::<DomState>()?.doc.try_borrow().ok()?;
    doc.get_attribute(el?, "nonce").map(str::to_string)
}

/// E145-M1: may a script's request for `asked` go to `to` (a redirect's when
/// `redirected`) by `directive`? A block fires `securitypolicyviolation`.
pub(crate) fn allows_request(
    ctx: &mut Context,
    directive: &str,
    asked: &Url,
    (to, redirected): (&Url, bool),
) -> bool {
    let ok = policies(ctx).allows_script(directive, (to, redirected), None, false);
    if !ok {
        violation(ctx, None, directive, asked.as_str());
    }
    ok
}

/// E145-M3: the `nonce`, `crossorigin` and `integrity` of an element.
pub(crate) type Asks = [Option<String>; 3];

pub(crate) fn asks(doc: &starfish_dom::Document, el: NodeId) -> Asks {
    ["nonce", "crossorigin", "integrity"].map(|n| doc.get_attribute(el, n).map(str::to_string))
}

/// E145-M3: why [`load`] gave nothing.
pub(crate) enum Refused {
    /// The page's policy blocks it.
    Policy,
    Other(String),
}

impl std::fmt::Display for Refused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Refused::Policy => f.write_str("Content-Security-Policy refused it"),
            Refused::Other(why) => f.write_str(why),
        }
    }
}

/// E145-M3: load `url` for element `el`, which `asks` for this, as `directive`:
/// the answer, and whether scripts of the page may read it. `None`: an element of
/// another document of the page. With `tell`, the page is told of what its policy
/// blocks.
pub(crate) fn load(
    ctx: &mut Context,
    el: Option<NodeId>,
    asks: &Asks,
    (directive, url): (&str, &Url),
    tell: bool,
) -> Result<(Resource, bool), Refused> {
    let ask = |loader: &dyn ResourceLoader, ask: &Load| {
        (starfish_net::fetch::load(loader, ask), ask.was_blocked())
    };
    let Some((res, blocked)) = asking(ctx, el, asks, (directive, url), ask) else {
        return Err(Refused::Other("no loader".into()));
    };
    if blocked && tell {
        violation(ctx, el, directive, url.as_str());
    }
    match res {
        Err(_) if blocked => Err(Refused::Policy),
        res => res.map_err(|e| Refused::Other(e.to_string())),
    }
}

/// E162-M2: send what [`load`] will ask for, on a thread. `None`: it need not be waited
/// for.
pub(crate) fn start(
    ctx: &mut Context,
    el: Option<NodeId>,
    asks: &Asks,
    what: (&str, &Url),
) -> Option<Ticket> {
    asking(ctx, el, asks, what, starfish_net::fetch::start)?
}

fn asking<R>(
    ctx: &mut Context,
    el: Option<NodeId>,
    asks: &Asks,
    (directive, url): (&str, &Url),
    f: impl FnOnce(&dyn ResourceLoader, &Load) -> R,
) -> Option<R> {
    let (loader, _) = super::loader_and_base(ctx)?;
    let (client, csp) = (crate::frames::client(ctx), policies(ctx));
    let [nonce, crossorigin, integrity] = asks;
    let ask = Load {
        nonce: nonce.as_deref(),
        crossorigin: crossorigin.as_deref(),
        integrity: integrity.as_deref(),
        parser: el.is_none_or(|el| !super::script::by_script(ctx, el)), // E147-M7
        ..Load::plain(&client, &csp, directive, url)
    };
    Some(f(loader, &ask))
}

/// May inline code run: element `el`'s `text` (a `<script>`), or with `text`
/// `None` an `on*` attribute of `el`?
pub(crate) fn allows_inline(
    ctx: &mut Context,
    directive: &str,
    el: Option<NodeId>,
    text: Option<&str>,
) -> bool {
    let csp = policies(ctx);
    let parser = el.is_none_or(|el| !super::script::by_script(ctx, el)); // E154-M1
    if csp.is_empty() || csp.allows_inline(directive, nonce(ctx, el).as_deref(), text, parser) {
        return true;
    }
    violation(ctx, el, directive, "inline");
    false
}

/// Queue a task that fires a bubbling `SecurityPolicyViolationEvent` at `el`
/// (else the document); it reaches `window`.
pub(crate) fn violation(ctx: &mut Context, el: Option<NodeId>, directive: &str, blocked: &str) {
    let Ok(shared) = super::doc_state_shared(ctx) else {
        return;
    };
    let host = ctx.realm().host_defined();
    let url = host.get::<DomState>().map(|s| s.current_url.borrow().to_string());
    drop(host);
    let id = el.unwrap_or_else(|| shared.borrow().root());
    // CSP3 §5.4 "strip URL for use in reports": of a URL without a server its scheme.
    let blocked = match Url::parse(blocked) {
        Ok(u) if matches!(u.scheme(), "data" | "blob" | "file") => u.scheme().to_string(),
        _ => blocked.split('#').next().unwrap_or_default().to_string(),
    };
    let dict = [
        ("blockedURI", blocked),
        ("violatedDirective", directive.to_string()),
        ("effectiveDirective", directive.to_string()),
        ("documentURI", url.unwrap_or_default()),
        ("disposition", "enforce".to_string()),
    ];
    let mut init = ObjectInitializer::new(ctx);
    init.property(js_string!("bubbles"), true, Attribute::all());
    init.property(js_string!("composed"), true, Attribute::all());
    for (k, v) in dict {
        init.property(JsString::from(k), JsString::from(v), Attribute::all());
    }
    let init = init.build();
    let ty = JsValue::from(js_string!("securitypolicyviolation"));
    let made = super::interfaces::ctor(ctx, "SecurityPolicyViolationEvent")
        .and_then(|c| c.construct(&[ty, init.into()], None, ctx).ok());
    let (Some(ev), Ok(target)) = (made, wrap_node(id, ctx)) else {
        return;
    };
    let fire = |_: &JsValue, _: &[JsValue], (target, ev, id): &(JsObject, JsObject, u32), ctx: &mut Context| {
        let id = NodeId::from_index(*id);
        if let Ok(shared) = super::doc_state_shared(ctx) {
            let handle = NodeHandle { shared, id };
            super::event::dispatch(&target.clone().into(), id.index(), Some(handle), ev, ctx);
        }
        Ok(JsValue::undefined())
    };
    let task = NativeFunction::from_copy_closure_with_captures(fire, (target, ev, id.index()));
    let task = task.to_js_function(ctx.realm());
    super::timer::enqueue(ctx, JsObject::from(task), 0, None, false, &[]);
}
