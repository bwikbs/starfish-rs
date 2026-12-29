//! E105-M2: the host's way into a page's script context — evaluate code, call
//! functions, look at the values that come back — and the two things it can put
//! there before the page's own scripts run ([`Setup`]).
//!
//! Values cross as [`RemoteValue`]s, shaped like the `Runtime.RemoteObject` of
//! the Chrome DevTools Protocol. One that is an object also gets a handle, and
//! lives until the handle is released.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use boa_engine::builtins::promise::PromiseState;
use boa_engine::object::builtins::JsPromise;
use boa_engine::{js_string, Context, JsObject, JsResult, JsValue, NativeFunction, Source};
use boa_gc::{Finalize, Trace};
/// What values cross as.
pub use serde_json::Value as Json;
use serde_json::Value;
use starfish_dom::NodeId;

use crate::dom::NodeHandle;
use crate::{dom, drain_timers, frames, run_microtasks, ScriptError, ScriptSession};

/// A value of the page as the host sees it.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct RemoteValue {
    /// What `typeof` says.
    pub kind: String,
    /// `null`, `array`, `node`, `error`, `promise`, …
    pub subtype: Option<String>,
    /// The name of an object's constructor.
    pub class_name: Option<String>,
    /// How a console would show it.
    pub description: Option<String>,
    /// The value itself: a primitive, or (asked for by value) an object as
    /// JSON. Missing for `undefined` and for what JSON has no form for.
    pub value: Option<Value>,
    /// A number or bigint JSON has no form for: `NaN`, `-0`, `Infinity`, `1n`.
    pub unserializable: Option<String>,
    /// The handle of an object; see [`ScriptSession::release`].
    pub object: Option<u32>,
}

/// How [`ScriptSession::evaluate`] gives back the result.
#[derive(Debug, Clone, Copy, Default)]
pub struct EvalOptions {
    /// An object comes as JSON instead of as a handle.
    pub by_value: bool,
    /// Wait for a promise and give what it settles to.
    pub await_promise: bool,
}

/// What an evaluation came to.
#[derive(Debug, Clone, PartialEq)]
pub enum Evaluated {
    Value(RemoteValue),
    /// It threw this (or the awaited promise was rejected with it).
    Thrown(RemoteValue),
    /// The awaited promise has not settled; ask [`ScriptSession::settled`]
    /// with this handle after letting time pass.
    Pending(u32),
}

/// An argument of [`ScriptSession::call_function`].
#[derive(Debug, Clone, PartialEq)]
pub enum Argument {
    Undefined,
    Json(Value),
    /// As [`RemoteValue::unserializable`].
    Unserializable(String),
    Object(u32),
}

/// One property of an object.
#[derive(Debug, Clone, PartialEq)]
pub struct Property {
    pub name: String,
    pub symbol: bool,
    pub configurable: bool,
    pub enumerable: bool,
    /// Not inherited.
    pub own: bool,
    pub writable: Option<bool>,
    pub value: Option<RemoteValue>,
    pub get: Option<RemoteValue>,
    pub set: Option<RemoteValue>,
}

/// What a document's scripts find in place (see [`with_setup`]).
// shortcut: in the page itself, not in its frames; run them in each frame's
// realm too (`frames::load`) when a tool needs to reach into one.
#[derive(Debug, Clone, Default)]
pub struct Setup {
    /// Global functions of one string; calling one is a message to the host
    /// ([`ScriptSession::take_messages`]).
    pub bindings: Vec<String>,
    /// Scripts to run before the document's own.
    pub preludes: Vec<String>,
    /// E186-M2: `navigator.userAgent`, `platform` and `languages`, if they are others.
    // shortcut: for the documents and frames loaded with the page; a frame made later and
    // workers say what they always do.
    pub user_agent: Option<String>,
    pub platform: Option<String>,
    pub languages: Vec<String>,
}

/// The thread's.
pub(crate) fn setup() -> Setup {
    SETUP.with_borrow(Clone::clone)
}

thread_local! {
    static SETUP: RefCell<Setup> = RefCell::default();
}

/// Run `load`; the sessions that start in it get `setup`.
pub fn with_setup<R>(setup: &Setup, load: impl FnOnce() -> R) -> R {
    let before = SETUP.replace(setup.clone());
    let out = load();
    SETUP.replace(before);
    out
}

/// Whether a document without scripts needs a context for its [`Setup`].
pub(crate) fn has_setup() -> bool {
    SETUP.with_borrow(|s| !s.bindings.is_empty() || !s.preludes.is_empty())
}

/// What the page's scripts sent through bindings: (name, payload).
pub(crate) type Messages = Rc<RefCell<Vec<(String, String)>>>;

/// Put the thread's [`Setup`] into a new context.
pub(crate) fn install(ctx: &mut Context, messages: &Messages, errors: &mut Vec<ScriptError>) {
    let setup = setup();
    for name in &setup.bindings {
        bind(ctx, messages, name);
    }
    for code in &setup.preludes {
        if let Err(e) = frames::eval(ctx, code) {
            errors.push(ScriptError { message: format!("{e}"), src: None });
        }
    }
}

#[derive(Clone, Finalize)]
struct Binding(Messages, String);

// SAFETY: no Boa `Gc` pointer in it, so there is nothing to trace.
unsafe impl Trace for Binding {
    boa_gc::empty_trace!();
}

fn bind(ctx: &mut Context, messages: &Messages, name: &str) {
    let send = NativeFunction::from_copy_closure_with_captures(
        |_, args, Binding(messages, name), ctx| {
            let payload = args.first().cloned().unwrap_or_default().to_string(ctx)?;
            messages.borrow_mut().push((name.clone(), payload.to_std_string_escaped()));
            Ok(JsValue::undefined())
        },
        Binding(messages.clone(), name.to_string()),
    );
    let _ = ctx.register_global_callable(js_string!(name), 1, send);
}

/// The values the host holds, and the helpers of `inspect.js`. A field of
/// the session, outside the garbage-collected heap, so what it holds is rooted.
pub(crate) struct Inspector {
    describe: JsObject,
    stringify: JsObject,
    properties: JsObject,
    is_minus_zero: JsObject,
    objects: HashMap<u32, JsValue>,
    next: u32,
}

impl Inspector {
    fn new(ctx: &mut Context) -> JsResult<Inspector> {
        let shim = ctx.eval(Source::from_bytes(include_str!("inspect.js")))?;
        let shim = shim.to_object(ctx)?;
        let mut part = |i: u32| shim.get(i, ctx)?.to_object(ctx);
        Ok(Inspector {
            describe: part(0)?,
            stringify: part(1)?,
            properties: part(2)?,
            is_minus_zero: part(3)?,
            objects: HashMap::new(),
            next: 1,
        })
    }

    fn keep(&mut self, value: JsValue) -> u32 {
        let id = self.next;
        self.next += 1;
        self.objects.insert(id, value);
        id
    }

    fn remote(&mut self, v: &JsValue, by_value: bool, ctx: &mut Context) -> JsResult<RemoteValue> {
        let undefined = JsValue::undefined();
        let mut out = RemoteValue { kind: v.type_of().to_string(), ..Default::default() };
        if v.is_null() {
            (out.subtype, out.value) = (Some("null".into()), Some(Value::Null));
        } else if let Some(b) = v.as_boolean() {
            out.value = Some(b.into());
        } else if let Some(s) = v.as_string() {
            out.value = Some(s.to_std_string_lossy().into());
        } else if let Some(n) = v.as_number() {
            let zero = self.is_minus_zero.call(&undefined, std::slice::from_ref(v), ctx)?.to_boolean();
            let text = if zero { "-0".into() } else { v.to_string(ctx)?.to_std_string_lossy() };
            if zero || !n.is_finite() {
                out.unserializable = Some(text.clone());
            } else {
                // `1`, not `1.0`, as `JSON.stringify` writes it.
                out.value = serde_json::from_str(&text).ok().or(Some(n.into()));
            }
            out.description = Some(text);
        } else if let Some(n) = v.as_bigint() {
            let text = format!("{n}n");
            (out.unserializable, out.description) = (Some(text.clone()), Some(text));
        } else if v.is_symbol() {
            out.description = v.as_symbol().map(|s| s.descriptive_string().to_std_string_lossy());
            out.object = Some(self.keep(v.clone()));
        } else if v.is_object() {
            if by_value {
                // A cycle throws, as it does in Chrome.
                let json = self.stringify.call(&undefined, std::slice::from_ref(v), ctx)?;
                let json = json.as_string().map(|s| s.to_std_string_lossy());
                out.value = json.and_then(|s| serde_json::from_str(&s).ok());
                return Ok(out);
            }
            let about = self.describe.call(&undefined, std::slice::from_ref(v), ctx)?.to_object(ctx)?;
            let mut part = |i: u32| -> JsResult<Option<String>> {
                let text = about.get(i, ctx)?.to_string(ctx)?.to_std_string_lossy();
                Ok(Some(text).filter(|t| !t.is_empty()))
            };
            (out.subtype, out.class_name, out.description) = (part(0)?, part(1)?, part(2)?);
            out.object = Some(self.keep(v.clone()));
        }
        Ok(out)
    }

    fn argument(&self, arg: &Argument, ctx: &mut Context) -> JsResult<JsValue> {
        Ok(match arg {
            Argument::Undefined => JsValue::undefined(),
            Argument::Json(v) => JsValue::from_json(v, ctx)?,
            Argument::Object(id) => self.objects.get(id).cloned().unwrap_or_default(),
            Argument::Unserializable(text) => match text.as_str() {
                "NaN" => JsValue::nan(),
                "Infinity" => f64::INFINITY.into(),
                "-Infinity" => f64::NEG_INFINITY.into(),
                "-0" => JsValue::new(-0.0),
                big => {
                    JsValue::from(js_string!(big.trim_end_matches('n'))).to_bigint(ctx)?.into()
                }
            },
        })
    }

    /// The property list of `inspect.js` as Rust values.
    fn list(&mut self, of: &JsValue, own: bool, ctx: &mut Context) -> JsResult<Vec<Property>> {
        let undefined = JsValue::undefined();
        let list = self.properties.call(&undefined, &[of.clone(), own.into()], ctx)?.to_object(ctx)?;
        let len = list.get(js_string!("length"), ctx)?.to_u32(ctx)?;
        let mut out = Vec::new();
        for i in 0..len {
            let item = list.get(i, ctx)?.to_object(ctx)?;
            let about = item.get(2, ctx)?.to_object(ctx)?;
            let mut flag = |name: &str| -> JsResult<bool> {
                Ok(about.get(js_string!(name), ctx)?.to_boolean())
            };
            let (configurable, enumerable, writable) =
                (flag("configurable")?, flag("enumerable")?, flag("writable")?);
            let mut part = |name: &str| -> JsResult<Option<RemoteValue>> {
                if !about.has_own_property(js_string!(name), ctx)? {
                    return Ok(None);
                }
                let v = about.get(js_string!(name), ctx)?;
                self.remote(&v, false, ctx).map(Some)
            };
            let (value, get, set) = (part("value")?, part("get")?, part("set")?);
            out.push(Property {
                name: item.get(0, ctx)?.to_string(ctx)?.to_std_string_lossy(),
                symbol: item.get(1, ctx)?.to_boolean(),
                own: item.get(3, ctx)?.to_boolean(),
                writable: value.is_some().then_some(writable),
                configurable,
                enumerable,
                value,
                get,
                set,
            });
        }
        Ok(out)
    }
}

impl ScriptSession {
    /// Evaluate `code` as a script of the page (its `let` and `const` are
    /// global, like a `<script>`'s) and let what it started run as after an
    /// event. The second result is what it logged and what else threw.
    pub fn evaluate(&mut self, code: &str, how: EvalOptions) -> (Evaluated, crate::EventOutcome) {
        self.inspect(how, |_, ctx| frames::eval(ctx, code))
    }

    /// Call the function `declaration` (the source of a function expression)
    /// with `this` and `args`.
    pub fn call_function(
        &mut self,
        declaration: &str,
        this: &Argument,
        args: &[Argument],
        how: EvalOptions,
    ) -> (Evaluated, crate::EventOutcome) {
        // The line break ends a `//` comment the source may end with.
        let code = format!("({declaration}\n)");
        self.inspect(how, |inspector, ctx| {
            let function = frames::eval(ctx, &code)?.to_object(ctx)?;
            let this = inspector.argument(this, ctx)?;
            let args = args.iter().map(|a| inspector.argument(a, ctx));
            let args = args.collect::<JsResult<Vec<_>>>()?;
            function.call(&this, &args, ctx)
        })
    }

    /// Run `f`, then the tasks it queued, and describe its result.
    fn inspect(
        &mut self,
        how: EvalOptions,
        f: impl FnOnce(&mut Inspector, &mut Context) -> JsResult<JsValue>,
    ) -> (Evaluated, crate::EventOutcome) {
        self.with_inspector(|inspector, ctx| {
            let mut errors = Vec::new();
            let result = f(inspector, ctx);
            run_microtasks(ctx, &mut errors);
            dom::timer::reset_budget(ctx);
            frames::reset_budget(ctx);
            drain_timers(ctx, &mut errors);
            (inspector.evaluated(result, how, ctx), errors)
        })
    }

    /// What the promise of [`Evaluated::Pending`] came to (`Pending` again when
    /// it still has not settled; `Thrown` for a handle that is gone).
    pub fn settled(&mut self, pending: u32, how: EvalOptions) -> Evaluated {
        let how = EvalOptions { await_promise: true, ..how };
        let out = self.with_inspector(|inspector, ctx| {
            let promise = inspector.objects.remove(&pending);
            (inspector.evaluated(Ok(promise.unwrap_or_default()), how, ctx), Vec::new())
        });
        out.0
    }

    /// The properties of an object: its `own`, or the inherited ones too.
    /// Empty for a handle that is gone.
    pub fn properties(&mut self, object: u32, own: bool) -> Vec<Property> {
        let list = self.with_inspector(|inspector, ctx| {
            let of = inspector.objects.get(&object).cloned();
            let list = of.map(|of| inspector.list(&of, own, ctx).unwrap_or_default());
            (list.unwrap_or_default(), Vec::new())
        });
        list.0
    }

    /// Let go of a handle.
    pub fn release(&mut self, object: u32) {
        if let Some(inspector) = &mut self.inspector {
            inspector.objects.remove(&object);
        }
    }

    /// The node of the page's document an object is the wrapper of.
    pub fn node_of(&self, object: u32) -> Option<NodeId> {
        let object = self.inspector.as_ref()?.objects.get(&object)?.as_object()?;
        let handle = object.downcast_ref::<NodeHandle>()?;
        Rc::ptr_eq(&handle.shared, &self.shared).then_some(handle.id)
    }

    /// A handle of a node's wrapper object.
    pub fn object_of(&mut self, node: NodeId) -> Option<RemoteValue> {
        if node.index() >= self.shared.borrow().node_count() {
            return None;
        }
        let out = self.with_inspector(|inspector, ctx| {
            let wrapper = dom::wrap_node(node, ctx);
            (wrapper.and_then(|w| inspector.remote(&w.into(), false, ctx)).ok(), Vec::new())
        });
        out.0
    }

    /// Add a binding (see [`Setup`]) to the loaded page.
    pub fn bind(&mut self, name: &str) {
        let messages = self.messages.clone();
        self.with_inspector(|_, ctx| (bind(ctx, &messages, name), Vec::new()));
    }

    /// What scripts sent through bindings since the last call: (name, payload).
    pub fn take_messages(&mut self) -> Vec<(String, String)> {
        self.messages.take()
    }

    /// Run `f` in the page's context, made now for a page without scripts.
    fn with_inspector<R>(
        &mut self,
        f: impl FnOnce(&mut Inspector, &mut Context) -> (R, Vec<ScriptError>),
    ) -> (R, crate::EventOutcome) {
        self.ensure_context();
        let ctx = self.ctx.as_mut().expect("made above");
        let mut inspector = self
            .inspector
            .take()
            .unwrap_or_else(|| Inspector::new(ctx).expect("inspect.js runs"));
        let (out, errors) = f(&mut inspector, ctx);
        self.inspector = Some(inspector);
        self.note_frames();
        let outcome =
            crate::EventOutcome { default_prevented: false, console: self.console.take(), errors };
        (out, outcome)
    }
}

impl Inspector {
    fn evaluated(
        &mut self,
        result: JsResult<JsValue>,
        how: EvalOptions,
        ctx: &mut Context,
    ) -> Evaluated {
        let result = match result {
            Ok(v) if how.await_promise && v.is_promise() => {
                let object = v.as_object().expect("a promise is an object");
                match JsPromise::from_object(object).map(|p| p.state()) {
                    Ok(PromiseState::Pending) => return Evaluated::Pending(self.keep(v)),
                    Ok(PromiseState::Fulfilled(v)) => Ok(v),
                    Ok(PromiseState::Rejected(e)) => Err(e),
                    Err(e) => Err(error(&e, ctx)),
                }
            }
            Ok(v) => Ok(v),
            Err(e) => Err(error(&e, ctx)),
        };
        let remote = match result {
            Ok(v) => match self.remote(&v, how.by_value, ctx) {
                Ok(remote) => return Evaluated::Value(remote),
                Err(e) => error(&e, ctx),
            },
            Err(e) => e,
        };
        let described = self.remote(&remote, false, ctx).unwrap_or_default();
        Evaluated::Thrown(described)
    }
}

/// The value a script would catch. There is none for a runtime limit it ran
/// into: the message then.
pub(crate) fn error(e: &boa_engine::JsError, ctx: &mut Context) -> JsValue {
    e.clone().into_opaque(ctx).unwrap_or_else(|e| js_string!(format!("{e}")).into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use starfish_net::{Url, LocalLoader};

    const VALUE: EvalOptions = EvalOptions { by_value: true, await_promise: false };
    const WAIT: EvalOptions = EvalOptions { by_value: true, await_promise: true };
    const HANDLE: EvalOptions = EvalOptions { by_value: false, await_promise: false };

    fn session(html: &str) -> ScriptSession {
        let base = Url::parse("http://example.com/").unwrap();
        let doc = starfish_html::parse(html);
        ScriptSession::start_realtime(doc, &base, Rc::new(LocalLoader), Default::default(), 800.0).0
    }

    fn value(s: &mut ScriptSession, code: &str, how: EvalOptions) -> RemoteValue {
        match s.evaluate(code, how).0 {
            Evaluated::Value(v) => v,
            other => panic!("{code}: {other:?}"),
        }
    }

    #[test]
    fn values_cross_as_what_they_are() {
        let mut s = session("<p id=p class='a b'>x</p>"); // no script: no context yet
        let mut v = |code| value(&mut s, code, VALUE);
        assert_eq!(v("6 * 7").value, Some(json!(42)));
        assert_eq!(v("1 / 8").value, Some(json!(0.125)));
        assert_eq!(v("'한' + '글'").value, Some(json!("한글")));
        assert_eq!(v("({a: [1, null, 'x'], b: undefined})").value, Some(json!({"a": [1, null, "x"]})));
        assert_eq!((v("undefined").kind.as_str(), v("undefined").value), ("undefined", None));
        assert_eq!((v("null").subtype.as_deref(), v("null").value), (Some("null"), Some(Value::Null)));
        for text in ["NaN", "-0", "-Infinity", "12345678901234567890n"] {
            assert_eq!(v(text).unserializable.as_deref(), Some(text));
        }
        // Like a `<script>`'s, its declarations stay.
        v("let kept = document.querySelector('p').textContent; 0");
        assert_eq!(v("kept").value, Some(json!("x")));
        let mut about = |code| {
            let v = value(&mut s, code, HANDLE);
            assert!(v.object.is_some() && v.value.is_none());
            (v.subtype.unwrap_or_default(), v.class_name.unwrap_or_default(), v.description.unwrap())
        };
        let is = |a: &str, b: &str, c: &str| (a.to_string(), b.to_string(), c.to_string());
        assert_eq!(about("document.querySelector('p')"), is("node", "HTMLParagraphElement", "p#p.a.b"));
        assert_eq!(about("[1, 2]"), is("array", "Array", "Array(2)"));
        assert_eq!(about("new Map([[1, 2]])"), is("map", "Map", "Map(1)"));
        assert_eq!(about("new Uint8Array(3)"), is("typedarray", "Uint8Array", "Uint8Array(3)"));
        assert_eq!(about("(class Foo {}, new (class Bar {}))"), is("", "Bar", "Bar"));
        assert_eq!(about("(a) => a"), is("", "Function", "(a) => a"));
    }

    #[test]
    fn a_throw_and_a_cycle_are_reported_not_raised() {
        let mut s = session("");
        let thrown = |s: &mut ScriptSession, code: &str| match s.evaluate(code, VALUE).0 {
            Evaluated::Thrown(v) => v.description.or(v.value.map(|v| v.to_string())).unwrap(),
            other => panic!("{code}: {other:?}"),
        };
        assert!(thrown(&mut s, "missing").starts_with("ReferenceError: missing"));
        assert!(thrown(&mut s, "syntax error here").starts_with("SyntaxError"));
        assert_eq!(thrown(&mut s, "throw 'text'"), "\"text\"");
        assert!(thrown(&mut s, "var o = {}; o.o = o").starts_with("TypeError"));
        let recursion = thrown(&mut s, "(function f() { f() })()");
        assert!(!recursion.is_empty());
        assert_eq!(value(&mut s, "1 + 1", VALUE).value, Some(json!(2)), "still usable");
    }

    #[test]
    fn promises_are_waited_for() {
        let mut s = session("");
        assert_eq!(value(&mut s, "Promise.resolve(5)", WAIT).value, Some(json!(5)));
        let rejected = s.evaluate("Promise.reject(new Error('no'))", WAIT).0;
        assert!(matches!(rejected, Evaluated::Thrown(v) if v.description.as_deref().unwrap().starts_with("Error: no")));
        let Evaluated::Pending(id) = s.evaluate("new Promise(r => setTimeout(r, 50, 'late'))", WAIT).0
        else {
            panic!("not pending");
        };
        s.advance(20.0);
        let Evaluated::Pending(id) = s.settled(id, WAIT) else { panic!("too early") };
        s.advance(40.0);
        assert!(matches!(s.settled(id, WAIT), Evaluated::Value(v) if v.value == Some(json!("late"))));
    }

    #[test]
    fn functions_take_handles_and_values() {
        let mut s = session("<ul><li>a<li>b</ul>");
        let list = value(&mut s, "document.querySelector('ul')", HANDLE).object.unwrap();
        let args = [Argument::Json(json!(1)), Argument::Unserializable("2n".into()), Argument::Object(list)];
        let code = "function (i, big, same) { return [this.children[i].textContent, big === 2n, same === this] } // end";
        let (out, _) = s.call_function(code, &Argument::Object(list), &args, VALUE);
        assert!(matches!(out, Evaluated::Value(v) if v.value == Some(json!(["b", true, true]))));
        // A node and its wrapper are one thing from both sides.
        let node = s.node_of(list).unwrap();
        assert_eq!(s.document().tag_name(node), Some("ul"));
        let again = s.object_of(node).unwrap();
        let (out, _) = s.call_function("(a, b) => a === b", &Argument::Undefined,
            &[Argument::Object(list), Argument::Object(again.object.unwrap())], VALUE);
        assert!(matches!(out, Evaluated::Value(v) if v.value == Some(json!(true))));
        s.release(list);
        assert_eq!((s.node_of(list), s.properties(list, true).len()), (None, 0));
    }

    #[test]
    fn properties_are_listed_with_what_they_hold() {
        let mut s = session("");
        let o = value(&mut s, "({ a: 1, get b() { throw 1 }, [Symbol('s')]: [] })", HANDLE);
        let list = s.properties(o.object.unwrap(), true);
        let names: Vec<_> = list.iter().map(|p| (p.name.as_str(), p.symbol)).collect();
        assert_eq!(names, [("a", false), ("b", false), ("Symbol(s)", true)]);
        assert_eq!(list[0].value.as_ref().unwrap().value, Some(json!(1)));
        assert!(list[1].value.is_none() && list[1].get.as_ref().unwrap().kind == "function");
        assert_eq!(list[2].value.as_ref().unwrap().subtype.as_deref(), Some("array"));
        let all = s.properties(o.object.unwrap(), false);
        assert!(all.iter().any(|p| p.name == "hasOwnProperty" && !p.own));
    }

    #[test]
    fn a_setup_is_in_place_before_the_pages_scripts() {
        let setup = Setup {
            bindings: vec!["tell".into()],
            preludes: vec!["window.early = 1; tell('prelude')".into(), "throw new Error('p')".into()],
            ..Setup::default()
        };
        let page = "<script>tell('page ' + early)</script>";
        let mut s = with_setup(&setup, || session(page));
        let say = |text: &str| ("tell".to_string(), text.to_string());
        assert_eq!(s.take_messages(), [say("prelude"), say("page 1")]);
        s.bind("other");
        s.evaluate("other(2)", VALUE);
        assert_eq!(s.take_messages(), [("other".to_string(), "2".to_string())]);
        // Only inside `with_setup`; and it gives a script-less page a context.
        assert_eq!(value(&mut session(page), "typeof tell", VALUE).value, Some(json!("undefined")));
        let mut bare = with_setup(&setup, || session("<p>"));
        assert_eq!(bare.take_messages(), [say("prelude")]);
    }
}
