//! E108-M2: what nothing caught: exceptions go to `window.onerror` (HTML §8.1.4.6),
//! rejected promises to `unhandledrejection` (§8.1.6.3). What those do not cancel
//! is an error of the page for the embedder.

use boa_engine::builtins::promise::{OperationType, PromiseState};
use boa_engine::object::builtins::JsPromise;
use boa_engine::object::ObjectInitializer;
use boa_engine::property::Attribute;
use boa_engine::{js_string, Context, Finalize, JsError, JsObject, JsString, JsValue, Trace};

use super::{event, DomState, WINDOW_KEY};

/// A rejected promise without a handler.
#[derive(Trace, Finalize, Clone)]
pub(crate) struct Rejection {
    promise: JsObject,
    /// Scripts were told of it.
    #[unsafe_ignore_trace]
    told: bool,
    /// It got a handler after that.
    #[unsafe_ignore_trace]
    handled: bool,
}

/// What an `ErrorEvent` says: message, filename, lineno, colno, error.
pub(crate) type Description = (String, String, u32, u32, JsValue);

/// The [`Description`] of an uncaught exception: an
/// `Error`'s kind, message and the position Boa recorded where it was made.
/// `url`: the file when that is not known. E145-M4: of a script the page may not
/// read, only that there was one.
pub(crate) fn describe(err: &JsError, url: String, ctx: &mut Context) -> Description {
    if muted(err, ctx) {
        return ("Script error.".into(), String::new(), 0, 0, JsValue::null());
    }
    let error = crate::inspect::error(err, ctx);
    let Ok(native) = err.try_native(ctx) else {
        let shown = error.display().to_string();
        return (format!("Uncaught {shown}"), url, 0, 0, error);
    };
    let head = match native.message() {
        "" => native.kind().to_string(),
        m => format!("{}: {m}", native.kind()),
    };
    let full = native.to_string();
    let at = full.strip_prefix(head.as_str()).and_then(|at| position(at.lines().next()?));
    // Code run by `eval` (an imported script) has no URL of its own.
    let named = |(file, _, _): &(String, u32, u32)| file.contains(':');
    // E145-M4: thrown where it was not made, or made without a position.
    let at = at.filter(named).or_else(|| frames(err).into_iter().next().filter(named));
    let (file, line, col) = at.unwrap_or((url, 0, 0));
    (format!("Uncaught {head}"), file, line, col, error)
}

/// The name of what `eval` and `new Function` make (`importScripts` too), as Boa
/// shows it.
pub(crate) const IMPORTED: &str = "eval at ";

/// What running code is about to be made by a script the page may not read: errors
/// in it are not told either.
// shortcut: nor in what `eval` made for others then: Boa gives it all one name.
pub(crate) fn makes_code(ctx: &Context) {
    if runs_muted(ctx) {
        if let Some(state) = ctx.realm().host_defined().get::<DomState>() {
            state.scripts.muted.borrow_mut().insert(IMPORTED.into());
        }
    }
}

/// Is the function that runs now one of such a script?
fn runs_muted(ctx: &Context) -> bool {
    let host = ctx.realm().host_defined();
    let Some(scripts) = host.get::<DomState>().map(|s| &s.scripts) else { return false };
    let muted = scripts.muted.borrow();
    let mut frames = ctx.stack_trace().map(|f| {
        let at = f.position();
        made_by(&at.function_name.to_std_string_lossy(), at.path.to_string())
    });
    !muted.is_empty() && frames.next().is_some_and(|p| muted.contains(&p))
}

/// The script of a function: Boa gives what `new Function` makes this name, and no path.
// shortcut: a function inside of it has the name of an inline script's, name its
// source in Boa when that matters.
fn made_by(name: &str, path: String) -> String {
    if name == "anonymous" && path == "unknown at " { IMPORTED.into() } else { path }
}

/// The callback of a promise threw `err` (`None`: it did not): `track` is told of the
/// rejection next, when none of its functions runs any more.
pub(crate) fn callback_threw(err: Option<&JsError>, ctx: &Context) {
    let hidden = err.is_some_and(|err| muted(err, ctx));
    state(ctx, |s| s.scripts.mute.set(hidden));
}

/// E145-M4: did `err` come from a script of another origin that did not allow the
/// page to read it (HTML §8.1.4.6 "muted errors")? It did when the innermost
/// function of a script on its way is one of such a script.
fn muted(err: &JsError, ctx: &Context) -> bool {
    let host = ctx.realm().host_defined();
    let Some(scripts) = host.get::<DomState>().map(|s| &s.scripts) else {
        return false;
    };
    let mute = scripts.mute.take();
    if scripts.muted.borrow().is_empty() {
        return false;
    }
    let muted = scripts.muted.borrow();
    let frames = frames(err);
    match frames.first() {
        Some((path, _, _)) if path.contains("://") || muted.contains(path) => muted.contains(path),
        // A function of an inline script, if a script that names itself called it.
        // Else the script did not even begin.
        _ => mute && !frames.iter().any(|(path, _, _)| path.contains("://")),
    }
}

/// The functions of scripts `err` came through, the innermost first: file, line,
/// column.
fn frames(err: &JsError) -> Vec<(String, u32, u32)> {
    let text = err.to_string();
    let frames = text.lines().filter_map(|l| l.strip_prefix("    at "));
    let place = |frame: &str| {
        let (name, at) = frame.rsplit_once(" (")?;
        let at = at.strip_suffix(')')?;
        let (at, col) = at.rsplit_once(':')?;
        let (path, line) = at.rsplit_once(':')?;
        let number = |n: &str| n.parse().unwrap_or(0); // `?` when Boa does not know
        Some((made_by(name, path.to_string()), number(line), number(col)))
    };
    frames.filter(|f| !f.contains(" (native")).filter_map(place).collect()
}

/// Boa's ` (file:line:col)` position suffix, split.
fn position(s: &str) -> Option<(String, u32, u32)> {
    let inner = s.trim().strip_prefix('(')?.strip_suffix(')')?;
    let mut parts = inner.rsplitn(3, ':');
    let number = |n: &str| if n == "?" { Some(0) } else { n.parse().ok() }; // E154-M1
    let col = number(parts.next()?)?;
    let line = number(parts.next()?)?;
    Some((parts.next()?.to_string(), line, col))
}

fn state<R>(ctx: &Context, f: impl FnOnce(&DomState) -> R) -> Option<R> {
    ctx.realm().host_defined().get::<DomState>().filter(|s| s.window.get()).map(f)
}

/// Those of a window, or of a worker.
fn dom<R>(ctx: &Context, f: impl FnOnce(&DomState) -> R) -> Option<R> {
    ctx.realm().host_defined().get::<DomState>().map(f)
}

/// Fire a cancelable event with the fields `init` at the window: whether it was
/// canceled.
fn fire(interface: &str, ty: &str, init: &[(&str, JsValue)], ctx: &mut Context) -> bool {
    let mut dict = ObjectInitializer::new(ctx);
    dict.property(js_string!("cancelable"), ty != "rejectionhandled", Attribute::all());
    for (k, v) in init {
        dict.property(JsString::from(*k), v.clone(), Attribute::all());
    }
    let dict = dict.build();
    let ev = event::construct(interface, ty, dict, ctx);
    event::set_hidden(&ev, "trusted", true, ctx);
    let window = ctx.realm().global_this().clone().into();
    !event::dispatch(&window, WINDOW_KEY, None, &ev, ctx)
}

/// An exception nothing caught: tell the window's `error` listeners. Returns what
/// is left to say about it.
pub(crate) fn exception(ctx: &mut Context, err: &JsError) -> Option<String> {
    let text = format!("{err}").replace(super::script::MUTED, "");
    // What such a listener throws is not reported to them again.
    if state(ctx, |s| s.reporting.replace(true)) != Some(false) {
        return Some(text);
    }
    let url = state(ctx, |s| s.current_url.borrow().to_string()).unwrap_or_default();
    let (message, filename, lineno, colno, error) = describe(err, url, ctx);
    let init = [
        ("message", JsString::from(message).into()),
        ("filename", JsString::from(filename).into()),
        ("lineno", lineno.into()),
        ("colno", colno.into()),
        ("error", error),
    ];
    let canceled = fire("ErrorEvent", "error", &init, ctx);
    state(ctx, |s| s.reporting.set(false));
    (!canceled).then_some(text)
}

/// `reportError(e)`.
pub(crate) fn report_error(_t: &JsValue, args: &[JsValue], ctx: &mut Context) -> boa_engine::JsResult<JsValue> {
    let err = JsError::from_opaque(args.first().cloned().unwrap_or_default());
    event::record_throw(&err, ctx);
    Ok(JsValue::undefined())
}

/// The engine's note that `promise` was rejected, or got a handler after that.
pub(crate) fn track(promise: JsObject, operation: OperationType, ctx: &Context) {
    // E145-M4: not one a script the page may not read rejects.
    let reject = matches!(operation, OperationType::Reject);
    if reject && (dom(ctx, |s| s.scripts.mute.take()) == Some(true) || runs_muted(ctx)) {
        return;
    }
    dom(ctx, |s| {
        let mut list = s.rejections.borrow_mut();
        match operation {
            OperationType::Reject => list.push(Rejection { promise, told: false, handled: false }),
            OperationType::Handle => {
                list.retain(|r| r.told || r.promise != promise);
                list.iter_mut().filter(|r| r.promise == promise).for_each(|r| r.handled = true);
            }
        }
    });
}

/// After the microtasks: tell the window of the promises that are still without a
/// handler, and of those that have one by now. Returns what is left to say (`None`:
/// there was none).
pub(crate) fn rejections(ctx: &mut Context) -> Option<Vec<String>> {
    rejections_to(ctx, |ctx, ty, promise, reason| {
        let init = [("promise", promise.clone()), ("reason", reason.clone())];
        fire("PromiseRejectionEvent", ty, &init, ctx)
    })
}

/// As [`rejections`]: `tell` a global of the event `(type, promise, reason)`, and
/// whether it canceled it.
pub(crate) fn rejections_to(
    ctx: &mut Context,
    tell: impl Fn(&mut Context, &str, &JsValue, &JsValue) -> bool,
) -> Option<Vec<String>> {
    /// How many the page knows of are kept, to say that they got a handler.
    const KEPT: usize = 100;
    let due = dom(ctx, |s| {
        let mut list = s.rejections.borrow_mut();
        let due: Vec<Rejection> = list.iter().filter(|r| !r.told || r.handled).cloned().collect();
        list.retain(|r| !r.handled);
        list.iter_mut().for_each(|r| r.told = true);
        let old = list.len().saturating_sub(KEPT);
        list.drain(..old);
        due
    });
    let due = due.filter(|due| !due.is_empty())?;
    let mut left = Vec::new();
    for r in due {
        let Ok(promise) = JsPromise::from_object(r.promise.clone()) else { continue };
        let PromiseState::Rejected(reason) = promise.state() else { continue };
        let ty = if r.handled { "rejectionhandled" } else { "unhandledrejection" };
        // E145-M4: `track` did not see the script; the error itself names it.
        if muted(&JsError::from_opaque(reason.clone()), ctx) {
            continue;
        }
        if !tell(ctx, ty, &r.promise.clone().into(), &reason) && !r.handled {
            left.push(format!("Uncaught (in promise) {}", JsError::from_opaque(reason)));
        }
    }
    Some(left)
}
