//! starfish: explicit resource management: `DisposableStack`, `AsyncDisposableStack`,
//! `SuppressedError`, and what `using` and `await using` do at the end of a block.
//!
//! More information:
//!  - [TC39 proposal][spec]
//!
//! [spec]: https://tc39.es/proposal-explicit-resource-management/

use boa_gc::{Finalize, Gc, Trace};

use crate::{
    Context, JsArgs, JsData, JsError, JsExpect, JsNativeError, JsObject, JsResult, JsString,
    JsValue, NativeFunction,
    builtins::{
        BuiltInBuilder, BuiltInConstructor, BuiltInObject, IntrinsicObject, Promise,
        error::{Error, ErrorKind},
        promise::{PromiseCapability, ResolvingFunctions},
    },
    context::intrinsics::{Intrinsics, StandardConstructor, StandardConstructors},
    js_string,
    native_function::NativeFunctionPointer,
    object::{
        FunctionObjectBuilder, JsFunction, builtins::JsPromise,
        internal_methods::get_prototype_from_constructor,
    },
    property::Attribute,
    realm::Realm,
    string::StaticJsStrings,
    symbol::JsSymbol,
};

/// `SuppressedError`: an error that was thrown while another one was on its way.
#[derive(Debug, Clone, Copy)]
pub(crate) struct SuppressedError;

impl IntrinsicObject for SuppressedError {
    fn init(realm: &Realm) {
        let attribute = Attribute::WRITABLE | Attribute::NON_ENUMERABLE | Attribute::CONFIGURABLE;
        BuiltInBuilder::from_standard_constructor::<Self>(realm)
            .prototype(realm.intrinsics().constructors().error().constructor())
            .inherits(Some(realm.intrinsics().constructors().error().prototype()))
            .property(js_string!("name"), Self::NAME, attribute)
            .property(js_string!("message"), js_string!(), attribute)
            .build();
    }

    fn get(intrinsics: &Intrinsics) -> JsObject {
        Self::STANDARD_CONSTRUCTOR(intrinsics.constructors()).constructor()
    }
}

impl BuiltInObject for SuppressedError {
    const NAME: JsString = StaticJsStrings::SUPPRESSED_ERROR;
}

impl BuiltInConstructor for SuppressedError {
    const CONSTRUCTOR_ARGUMENTS: usize = 3;
    const PROTOTYPE_STORAGE_SLOTS: usize = 2;
    const CONSTRUCTOR_STORAGE_SLOTS: usize = 0;

    const STANDARD_CONSTRUCTOR: fn(&StandardConstructors) -> &StandardConstructor =
        StandardConstructors::suppressed_error;

    /// `SuppressedError ( error, suppressed, message )`
    fn constructor(
        new_target: &JsValue,
        args: &[JsValue],
        context: &mut Context,
    ) -> JsResult<JsValue> {
        let new_target = if new_target.is_undefined() {
            context
                .active_function_object()
                .unwrap_or_else(|| Self::get(context.intrinsics()))
                .into()
        } else {
            new_target.clone()
        };
        let prototype =
            get_prototype_from_constructor(&new_target, Self::STANDARD_CONSTRUCTOR, context)?;
        let message = args.get_or_undefined(2);
        let message = if message.is_undefined() {
            None
        } else {
            Some(message.to_string(context)?)
        };
        let [error, suppressed] = [0, 1].map(|i| args.get_or_undefined(i).clone());
        Ok(Self::create(prototype, message, error, suppressed, context))
    }
}

impl SuppressedError {
    fn create(
        prototype: JsObject,
        message: Option<JsString>,
        error: JsValue,
        suppressed: JsValue,
        context: &mut Context,
    ) -> JsValue {
        let o = JsObject::from_proto_and_data_with_shared_shape(
            context.root_shape(),
            prototype,
            Error::with_caller_position(ErrorKind::Error, context),
        )
        .upcast();
        if let Some(message) = message {
            o.create_non_enumerable_data_property_or_throw(js_string!("message"), message, context);
        }
        o.create_non_enumerable_data_property_or_throw(js_string!("error"), error, context);
        o.create_non_enumerable_data_property_or_throw(
            js_string!("suppressed"),
            suppressed,
            context,
        );
        o.into()
    }
}

/// Puts what was thrown by a disposal into `error`, together with what is there.
pub(crate) fn suppress(error: &mut Option<JsValue>, thrown: JsValue, context: &mut Context) {
    *error = Some(match error.take() {
        None => thrown,
        Some(suppressed) => {
            let prototype = context
                .intrinsics()
                .constructors()
                .suppressed_error()
                .prototype();
            SuppressedError::create(prototype, None, thrown, suppressed, context)
        }
    });
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Hint {
    Sync,
    Async,
    /// `await using` of an object that has `Symbol.dispose` only: its result is not awaited.
    AsyncFromSync,
}

#[derive(Debug, Clone, Trace, Finalize)]
struct Resource {
    this: JsValue,
    argument: Option<JsValue>,
    /// `None`: `await using x = null`, which only waits.
    method: Option<JsObject>,
    #[unsafe_ignore_trace]
    hint: Hint,
}

/// The resources of a block or of a stack, to be disposed of from the last to the first.
#[derive(Debug, Default, Trace, Finalize, JsData)]
pub(crate) struct DisposeCapability {
    resources: Vec<Resource>,
    needs_await: bool,
    has_awaited: bool,
}

impl DisposeCapability {
    pub(crate) fn create() -> JsObject {
        JsObject::from_proto_and_data(None, Self::default())
    }

    fn push(capability: &JsObject, resource: Resource) -> JsResult<()> {
        capability
            .downcast_mut::<Self>()
            .js_expect("must be a dispose capability")?
            .resources
            .push(resource);
        Ok(())
    }

    /// `AddDisposableResource ( disposeCapability, V, hint )`
    pub(crate) fn add(
        capability: &JsObject,
        value: &JsValue,
        is_async: bool,
        context: &mut Context,
    ) -> JsResult<()> {
        if value.is_null_or_undefined() {
            if is_async {
                let resource = Resource {
                    this: JsValue::undefined(),
                    argument: None,
                    method: None,
                    hint: Hint::Async,
                };
                Self::push(capability, resource)?;
            }
            return Ok(());
        }
        let Some(object) = value.as_object() else {
            return Err(JsNativeError::typ()
                .with_message("a disposable resource must be an object, null or undefined")
                .into());
        };
        let mut found = None;
        if is_async {
            found = object
                .get_method(JsSymbol::async_dispose(), context)?
                .map(|method| (method, Hint::Async));
        }
        if found.is_none() {
            let hint = if is_async {
                Hint::AsyncFromSync
            } else {
                Hint::Sync
            };
            found = object
                .get_method(JsSymbol::dispose(), context)?
                .map(|method| (method, hint));
        }
        let Some((method, hint)) = found else {
            return Err(JsNativeError::typ()
                .with_message(if is_async {
                    "the resource has neither [Symbol.asyncDispose] nor [Symbol.dispose]"
                } else {
                    "the resource has no [Symbol.dispose]"
                })
                .into());
        };
        let resource = Resource {
            this: value.clone(),
            argument: None,
            method: Some(method),
            hint,
        };
        Self::push(capability, resource)
    }

    /// `DisposeResources ( disposeCapability, completion )`, up to the next value to await:
    /// call it again after that. `None`: all is done.
    pub(crate) fn dispose(
        capability: &JsObject,
        error: &mut Option<JsValue>,
        context: &mut Context,
    ) -> JsResult<Option<JsValue>> {
        loop {
            let resource = {
                let mut this = capability
                    .downcast_mut::<Self>()
                    .js_expect("must be a dispose capability")?;
                let wait = this.needs_await && !this.has_awaited;
                if wait && this.resources.last().is_none_or(|r| r.hint == Hint::Sync) {
                    this.needs_await = false;
                    return Ok(Some(JsValue::undefined()));
                }
                let Some(resource) = this.resources.pop() else {
                    return Ok(None);
                };
                if resource.method.is_none() {
                    this.needs_await = true;
                }
                resource
            };
            let Some(method) = &resource.method else {
                continue;
            };
            let result = method.call(&resource.this, resource.argument.as_slice(), context);
            let result = match result {
                Ok(value) => Ok(value),
                Err(thrown) => Err(thrown.into_opaque(context)?),
            };
            let value = match (resource.hint, result) {
                (Hint::Sync, Ok(_)) => continue,
                (Hint::Sync | Hint::Async, Err(thrown)) => {
                    suppress(error, thrown, context);
                    continue;
                }
                (Hint::Async, Ok(value)) => value,
                (Hint::AsyncFromSync, Ok(_)) => JsValue::undefined(),
                (Hint::AsyncFromSync, Err(thrown)) => {
                    JsPromise::reject(JsError::from_opaque(thrown), context)?.into()
                }
            };
            capability
                .downcast_mut::<Self>()
                .js_expect("must be a dispose capability")?
                .has_awaited = true;
            return Ok(Some(value));
        }
    }
}

/// What `disposeAsync()` still has to do.
#[derive(Debug, Clone, Trace, Finalize)]
struct AsyncDisposal {
    capability: JsObject,
    promise: ResolvingFunctions,
    error: Option<JsValue>,
}

impl AsyncDisposal {
    fn run(mut self, context: &mut Context) -> JsResult<JsValue> {
        let undefined = JsValue::undefined();
        while let Some(value) =
            DisposeCapability::dispose(&self.capability, &mut self.error, context)?
        {
            let promise = match JsPromise::resolve(value, context) {
                Ok(promise) => promise,
                Err(thrown) => {
                    let thrown = thrown.into_opaque(context)?;
                    suppress(&mut self.error, thrown, context);
                    continue;
                }
            };
            let promise = JsObject::from(promise)
                .downcast::<Promise>()
                .ok()
                .js_expect("must be a promise")?;
            let state = Gc::new(self);
            let fulfilled = NativeFunction::from_copy_closure_with_captures(
                |_, _, state: &Gc<Self>, context| Self::clone(state).run(context),
                state.clone(),
            );
            let rejected = NativeFunction::from_copy_closure_with_captures(
                |_, args, state: &Gc<Self>, context| {
                    let mut state = Self::clone(state);
                    let thrown = args.get_or_undefined(0).clone();
                    suppress(&mut state.error, thrown, context);
                    state.run(context)
                },
                state,
            );
            let [fulfilled, rejected] = [fulfilled, rejected]
                .map(|f| FunctionObjectBuilder::new(context.realm(), f).build());
            Promise::perform_promise_then(&promise, Some(fulfilled), Some(rejected), None, context);
            return Ok(undefined);
        }
        match &self.error {
            None => self.promise.resolve.call(&undefined, &[], context),
            Some(error) => {
                self.promise
                    .reject
                    .call(&undefined, std::slice::from_ref(error), context)
            }
        }
    }
}

/// `DisposableStack`, and `AsyncDisposableStack` if `ASYNC`.
#[derive(Debug, Trace, Finalize, JsData)]
struct StackData {
    is_async: bool,
    /// `None`: it is disposed.
    capability: Option<JsObject>,
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct Stack<const ASYNC: bool>;

pub(crate) type DisposableStack = Stack<false>;
pub(crate) type AsyncDisposableStack = Stack<true>;

impl<const ASYNC: bool> IntrinsicObject for Stack<ASYNC> {
    fn init(realm: &Realm) {
        let (symbol, name, function) = if ASYNC {
            let function: NativeFunctionPointer = Self::dispose_async;
            (
                JsSymbol::async_dispose(),
                js_string!("disposeAsync"),
                function,
            )
        } else {
            let function: NativeFunctionPointer = Self::dispose;
            (JsSymbol::dispose(), js_string!("dispose"), function)
        };
        let dispose = BuiltInBuilder::callable(realm, function)
            .name(name.clone())
            .build();
        let disposed = BuiltInBuilder::callable(realm, Self::disposed)
            .name(js_string!("get disposed"))
            .build();
        let attribute = Attribute::WRITABLE | Attribute::NON_ENUMERABLE | Attribute::CONFIGURABLE;
        BuiltInBuilder::from_standard_constructor::<Self>(realm)
            .method(Self::adopt, js_string!("adopt"), 2)
            .method(Self::defer, js_string!("defer"), 1)
            .property(name, dispose.clone(), attribute)
            .accessor(
                js_string!("disposed"),
                Some(disposed),
                None,
                Attribute::CONFIGURABLE,
            )
            .method(Self::r#move, js_string!("move"), 0)
            .method(Self::r#use, js_string!("use"), 1)
            .property(symbol, dispose, attribute)
            .property(
                JsSymbol::to_string_tag(),
                Self::NAME,
                Attribute::CONFIGURABLE,
            )
            .build();
    }

    fn get(intrinsics: &Intrinsics) -> JsObject {
        Self::STANDARD_CONSTRUCTOR(intrinsics.constructors()).constructor()
    }
}

impl<const ASYNC: bool> BuiltInObject for Stack<ASYNC> {
    const NAME: JsString = if ASYNC {
        StaticJsStrings::ASYNC_DISPOSABLE_STACK
    } else {
        StaticJsStrings::DISPOSABLE_STACK
    };
}

impl<const ASYNC: bool> BuiltInConstructor for Stack<ASYNC> {
    const CONSTRUCTOR_ARGUMENTS: usize = 0;
    const PROTOTYPE_STORAGE_SLOTS: usize = 9;
    const CONSTRUCTOR_STORAGE_SLOTS: usize = 0;

    const STANDARD_CONSTRUCTOR: fn(&StandardConstructors) -> &StandardConstructor = if ASYNC {
        StandardConstructors::async_disposable_stack
    } else {
        StandardConstructors::disposable_stack
    };

    fn constructor(
        new_target: &JsValue,
        _: &[JsValue],
        context: &mut Context,
    ) -> JsResult<JsValue> {
        if new_target.is_undefined() {
            return Err(JsNativeError::typ()
                .with_message("cannot call the constructor of a stack without `new`")
                .into());
        }
        let prototype =
            get_prototype_from_constructor(new_target, Self::STANDARD_CONSTRUCTOR, context)?;
        Ok(Self::create(
            prototype,
            DisposeCapability::create(),
            context,
        ))
    }
}

impl<const ASYNC: bool> Stack<ASYNC> {
    fn create(prototype: JsObject, capability: JsObject, context: &mut Context) -> JsValue {
        JsObject::from_proto_and_data_with_shared_shape(
            context.root_shape(),
            prototype,
            StackData {
                is_async: ASYNC,
                capability: Some(capability),
            },
        )
        .into()
    }

    /// Does `f` with the state of the stack `this`.
    fn with<T>(this: &JsValue, f: impl FnOnce(&mut Option<JsObject>) -> T) -> JsResult<T> {
        this.as_object()
            .and_then(|object| {
                let mut data = object.downcast_mut::<StackData>()?;
                (data.is_async == ASYNC).then(|| f(&mut data.capability))
            })
            .ok_or_else(|| {
                JsNativeError::typ()
                    .with_message("`this` is not a disposable stack of this kind")
                    .into()
            })
    }

    fn active(capability: Option<JsObject>) -> JsResult<JsObject> {
        capability.ok_or_else(|| {
            JsNativeError::reference()
                .with_message("the stack is already disposed")
                .into()
        })
    }

    fn disposed(this: &JsValue, _: &[JsValue], _: &mut Context) -> JsResult<JsValue> {
        Self::with(this, |capability| capability.is_none().into())
    }

    fn r#use(this: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
        let capability = Self::active(Self::with(this, |c| c.clone())?)?;
        let value = args.get_or_undefined(0);
        DisposeCapability::add(&capability, value, ASYNC, context)?;
        Ok(value.clone())
    }

    /// Adds a function that is called with `argument` at the end.
    fn add_callback(this: &JsValue, callback: &JsValue, argument: Option<JsValue>) -> JsResult<()> {
        let capability = Self::active(Self::with(this, |c| c.clone())?)?;
        let Some(method) = callback.as_callable() else {
            return Err(JsNativeError::typ()
                .with_message("the callback is not a function")
                .into());
        };
        let resource = Resource {
            this: JsValue::undefined(),
            argument,
            method: Some(method),
            hint: if ASYNC { Hint::Async } else { Hint::Sync },
        };
        DisposeCapability::push(&capability, resource)
    }

    fn adopt(this: &JsValue, args: &[JsValue], _: &mut Context) -> JsResult<JsValue> {
        let value = args.get_or_undefined(0);
        Self::add_callback(this, args.get_or_undefined(1), Some(value.clone()))?;
        Ok(value.clone())
    }

    fn defer(this: &JsValue, args: &[JsValue], _: &mut Context) -> JsResult<JsValue> {
        Self::add_callback(this, args.get_or_undefined(0), None)?;
        Ok(JsValue::undefined())
    }

    fn r#move(this: &JsValue, _: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
        let capability = Self::active(Self::with(this, Option::take)?)?;
        let prototype = Self::STANDARD_CONSTRUCTOR(context.intrinsics().constructors()).prototype();
        Ok(Self::create(prototype, capability, context))
    }

    fn dispose(this: &JsValue, _: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
        let mut error = None;
        if let Some(capability) = Self::with(this, Option::take)? {
            DisposeCapability::dispose(&capability, &mut error, context)?;
        }
        match error {
            None => Ok(JsValue::undefined()),
            Some(error) => Err(JsError::from_opaque(error)),
        }
    }

    fn dispose_async(this: &JsValue, _: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
        let (promise, functions) = JsPromise::new_pending(context);
        match Self::with(this, Option::take) {
            Err(error) => {
                let error = error.into_opaque(context)?;
                functions
                    .reject
                    .call(&JsValue::undefined(), &[error], context)?;
            }
            Ok(None) => {
                functions
                    .resolve
                    .call(&JsValue::undefined(), &[], context)?;
            }
            Ok(Some(capability)) => {
                let disposal = AsyncDisposal {
                    capability,
                    promise: functions,
                    error: None,
                };
                disposal.run(context)?;
            }
        }
        Ok(promise.into())
    }
}

/// `%Iterator.prototype% [ @@dispose ] ( )`
pub(crate) fn dispose_iterator(
    this: &JsValue,
    _: &[JsValue],
    context: &mut Context,
) -> JsResult<JsValue> {
    if let Some(method) = this.get_method(js_string!("return"), context)? {
        method.call(this, &[], context)?;
    }
    Ok(JsValue::undefined())
}

/// `%AsyncIteratorPrototype% [ @@asyncDispose ] ( )`
pub(crate) fn dispose_async_iterator(
    this: &JsValue,
    _: &[JsValue],
    context: &mut Context,
) -> JsResult<JsValue> {
    let constructor = context.intrinsics().constructors().promise().constructor();
    let capability = PromiseCapability::new(&constructor, context)?;
    let promise = capability.promise().clone();
    let result = this
        .get_method(js_string!("return"), context)
        .and_then(|method| match method {
            None => Ok(None),
            Some(method) => {
                let result = method.call(this, &[], context)?;
                JsPromise::resolve(result, context).map(Some)
            }
        });
    match result {
        Ok(None) => {
            capability
                .resolve()
                .call(&JsValue::undefined(), &[], context)?;
        }
        Ok(Some(result)) => {
            let result = JsObject::from(result)
                .downcast::<Promise>()
                .ok()
                .js_expect("must be a promise")?;
            let unwrap: JsFunction = FunctionObjectBuilder::new(
                context.realm(),
                NativeFunction::from_fn_ptr(|_, _, _| Ok(JsValue::undefined())),
            )
            .length(1)
            .build();
            Promise::perform_promise_then(&result, Some(unwrap), None, Some(capability), context);
        }
        Err(error) => {
            let error = error.into_opaque(context)?;
            capability
                .reject()
                .call(&JsValue::undefined(), &[error], context)?;
        }
    }
    Ok(promise.into())
}
