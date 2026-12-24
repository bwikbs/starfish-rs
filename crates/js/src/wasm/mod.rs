//! E165: WebAssembly (the JavaScript interface) over the interpreter `wasmi`. The classes
//! are in `wasm.js`; here are the store, the values that go in and out, and the calls.
//!
//! A module that calls a script stops there: `wasmi` gives the call back (a resumable one),
//! the script runs while nobody holds the store, and the module goes on with the result.
//! So a script may call the module again, or grow its memory.

mod binary;
#[cfg(test)]
mod tests;

use std::any::Any;
use std::cell::RefCell;
use std::collections::HashMap;
use std::fmt;
use std::rc::Rc;
use std::sync::Arc;

use boa_engine::object::builtins::{JsArray, JsArrayBuffer};
use boa_engine::object::{FunctionObjectBuilder, ObjectInitializer};
use boa_engine::property::Attribute;
use boa_engine::{
    js_string, Context, Finalize, JsBigInt, JsData, JsError, JsNativeError, JsObject, JsResult, JsString, JsValue,
    NativeFunction, Source, Trace,
};
use wasmi::errors::{ErrorKind, HostError};
use wasmi::{
    CompilationMode, Config, Engine, Error, Extern, ExternRef, ExternType, Func, FuncType, Global, GlobalType,
    Instance, Memory, MemoryType, Mutability, Nullable, Ref, RefType, ResumableCall, Store, StoreLimits,
    StoreLimitsBuilder, Table, TableType, TrapCode, Val, ValType, F32, F64,
};

use crate::dom::blob::{array_buffer, blob_data, bytes_of};
use crate::dom::type_err;

const SHIM: &str = include_str!("wasm.js");
/// The limits of the JavaScript interface, §"Implementation-defined limits".
const MAX_PAGES: u64 = 65_536;
/// 16 GiB, for a memory with addresses of 64 bits, as Chrome.
const MAX_PAGES_64: u64 = 262_144;
const MAX_TABLE: u64 = 10_000_000;

type Shared = Rc<RefCell<Store<StoreLimits>>>;

/// What the realms of a [`Context`] share: objects go from one to another.
// shortcut: nothing in the store is freed before the page is gone, `wasmi` keeps what it
// has; matters for a page that makes instances without end.
struct Wasm {
    engine: Engine,
    store: Shared,
    /// The functions that modules import, and what they are declared as.
    hosts: RefCell<Vec<(JsObject, FuncType)>>,
    /// What an `externref` stands for, and the ones there are for an object.
    values: RefCell<Vec<JsValue>>,
    refs: RefCell<HashMap<JsObject, ExternRef>>,
    /// The object for each function, memory, table and global, by [`key`].
    known: RefCell<HashMap<String, JsObject>>,
    funcs: RefCell<HashMap<JsObject, Func>>,
    /// The buffers over memories, by [`key`].
    lent: RefCell<HashMap<String, (Memory, JsArrayBuffer)>>,
}

/// What a page gives a module, and `[...value]`: from `wasm.js`, for each realm.
#[derive(Trace, Finalize, JsData)]
struct Shim(JsObject);

/// A module, compiled.
#[derive(Trace, Finalize, JsData)]
struct Compiled(#[unsafe_ignore_trace] Rc<Module>);

struct Module {
    module: wasmi::Module,
    outline: binary::Outline,
    bytes: Arc<[u8]>,
}

/// A memory, table or global.
#[derive(Trace, Finalize, JsData)]
struct Handle(#[unsafe_ignore_trace] Extern);

/// What an exported function calls.
#[derive(Clone, Trace, Finalize)]
struct Exported(#[unsafe_ignore_trace] Func);

/// How a module's call of an import comes out of `wasmi`: the import, and the arguments.
#[derive(Debug)]
struct HostCall(usize, Vec<Val>);

impl fmt::Display for HostCall {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "a call of import {}", self.0)
    }
}

impl HostError for HostCall {}

/// `wasmi` has no equality of its own for these; what it prints has the store and the index.
fn key(of: &impl fmt::Debug) -> String {
    format!("{of:?}")
}

fn memory_key() -> JsValue {
    js_string!("WebAssembly.Memory").into()
}

fn wasm(ctx: &mut Context) -> Rc<Wasm> {
    if let Some(wasm) = ctx.get_data::<Rc<Wasm>>() {
        return wasm.clone();
    }
    let mut config = Config::default();
    // Validated at once, translated when called: most of a large module never runs.
    config.compilation_mode(CompilationMode::LazyTranslation);
    let engine = Engine::new(&config);
    let most = 1_000_000;
    let limits = StoreLimitsBuilder::new().table_elements(MAX_TABLE as usize);
    let mut store = Store::new(&engine, limits.instances(most).tables(most).memories(most).build());
    store.limiter(|limits| limits);
    let wasm = Rc::new(Wasm {
        engine,
        store: Rc::new(RefCell::new(store)),
        hosts: RefCell::default(),
        values: RefCell::default(),
        refs: RefCell::default(),
        known: RefCell::default(),
        funcs: RefCell::default(),
        lent: RefCell::default(),
    });
    ctx.insert_data(wasm.clone());
    wasm
}

/// Install `WebAssembly`. A shim failure must not take the page's other globals down.
pub(crate) fn install(ctx: &mut Context) {
    if let Err(e) = try_install(ctx) {
        debug_assert!(false, "wasm shim failed: {e}");
    }
}

fn try_install(ctx: &mut Context) -> JsResult<()> {
    let natives: [(&str, crate::dom::NativeFn); 19] = [
        ("validate", validate),
        ("compile", compile),
        ("imports", imports),
        ("exports", exports),
        ("sections", sections),
        ("instantiate", instantiate),
        ("wide", wide),
        ("memory", memory),
        ("grow", grow),
        ("buffer", buffer),
        ("table", table),
        ("length", length),
        ("growTable", grow_table),
        ("get", get),
        ("set", set),
        ("global", global),
        ("value", value),
        ("setValue", set_value),
        ("mutable", mutable),
    ];
    let mut init = ObjectInitializer::new(ctx);
    for (name, f) in natives {
        init.function(NativeFunction::from_fn_ptr(f), JsString::from(name), 0);
    }
    let private = crate::dom::private(init.context())?;
    init.property(js_string!("private"), private, Attribute::all());
    let native: JsValue = init.build().into();
    let shim = ctx.eval(Source::from_bytes(SHIM))?;
    let shim = shim.as_callable().ok_or_else(|| type_err("wasm shim is not a function"))?;
    let made = shim.call(&JsValue::undefined(), &[native], ctx)?;
    let made = made.as_object().ok_or_else(|| type_err("not an object"))?;
    ctx.realm().host_defined_mut().insert(Shim(made));
    Ok(())
}

/// Call what the shim of this realm has as `name`.
fn shim(name: &str, arg: JsValue, ctx: &mut Context) -> JsResult<JsValue> {
    let made = ctx.realm().host_defined().get::<Shim>().map(|s| s.0.clone());
    let made = made.ok_or_else(|| type_err("no WebAssembly here"))?;
    let f = made.get(JsString::from(name), ctx)?;
    let f = f.as_callable().ok_or_else(|| type_err("not a function"))?;
    f.call(&JsValue::undefined(), &[arg], ctx)
}

/// An error of the class `name` of `WebAssembly`.
fn error(name: &str, message: &str, ctx: &mut Context) -> JsError {
    match shim(name, JsString::from(message).into(), ctx) {
        Ok(e) => JsError::from_opaque(e),
        Err(e) => e,
    }
}

fn range_err(message: &str) -> JsError {
    JsNativeError::range().with_message(message.to_string()).into()
}

/// What `wasmi` says, as an error of the page.
fn failed(e: &Error, ctx: &mut Context) -> JsError {
    use wasmi::errors::InstantiationError as I;
    let code = match e.kind() {
        ErrorKind::Instantiation(I::ElementSegmentDoesNotFit { .. }) => Some(TrapCode::TableOutOfBounds),
        ErrorKind::Instantiation(I::FailedToInstantiateMemory(_)) => return range_err("Out of memory"),
        ErrorKind::Instantiation(I::FailedToInstantiateTable(_)) => return range_err("Out of memory"),
        ErrorKind::Instantiation(_) | ErrorKind::Linker(_) => return error("LinkError", &e.to_string(), ctx),
        _ => e.as_trap_code(),
    };
    // As Chrome says it; some scripts look for these.
    let message = match code {
        Some(TrapCode::StackOverflow) => return range_err("Maximum call stack size exceeded"),
        Some(TrapCode::UnreachableCodeReached) => "unreachable",
        Some(TrapCode::MemoryOutOfBounds) => "memory access out of bounds",
        Some(TrapCode::TableOutOfBounds) => "table index is out of bounds",
        Some(TrapCode::IndirectCallToNull | TrapCode::BadSignature) => "null function or function signature mismatch",
        Some(TrapCode::IntegerDivisionByZero) => "divide by zero",
        Some(TrapCode::IntegerOverflow) => "divide result unrepresentable",
        Some(TrapCode::BadConversionToInteger) => "float unrepresentable in integer range",
        _ => &e.to_string(),
    };
    error("RuntimeError", message, ctx)
}

fn arg(args: &[JsValue], i: usize) -> JsValue {
    args.get(i).cloned().unwrap_or_default()
}

fn compiled(args: &[JsValue]) -> JsResult<Rc<Module>> {
    let o = args.first().and_then(JsValue::as_object);
    let module = o.as_ref().and_then(|o| o.downcast_ref::<Compiled>()).map(|c| c.0.clone());
    module.ok_or_else(|| type_err("not a module"))
}

fn handle(v: &JsValue) -> Option<Extern> {
    v.as_object()?.downcast_ref::<Handle>().map(|h| h.0)
}

macro_rules! of_kind {
    ($name:ident, $kind:ident) => {
        fn $name(args: &[JsValue]) -> JsResult<$kind> {
            match args.first().and_then(handle) {
                Some(Extern::$kind(x)) => Ok(x),
                _ => Err(type_err(concat!("not a ", stringify!($kind)))),
            }
        }
    };
}
of_kind!(memory_of, Memory);
of_kind!(table_of, Table);
of_kind!(global_of, Global);

// --- Modules ---

/// The bytes of a `BufferSource`.
fn source(args: &[JsValue], ctx: &mut Context) -> JsResult<Vec<u8>> {
    let v = arg(args, 0);
    let bytes = if blob_data(&v).is_some() { None } else { bytes_of(&v, ctx)? };
    bytes.ok_or_else(|| type_err("The argument must be an ArrayBuffer or a view of one"))
}

impl Module {
    fn new(engine: &Engine, bytes: &[u8]) -> Result<Self, Error> {
        // What is not a module `wasmi` says better.
        let (outline, rewritten) = binary::outline(bytes).unwrap_or_default();
        let module = wasmi::Module::new(engine, rewritten.as_deref().unwrap_or(bytes))?;
        if let Some(name) = &outline.start {
            // It is no `start` for `wasmi` any more, so what is asked of one is asked here.
            let fits = |t: &FuncType| t.params().is_empty() && t.results().is_empty();
            if !matches!(module.get_export(name), Some(ExternType::Func(t)) if fits(&t)) {
                return Err(Error::new("invalid start function"));
            }
        }
        Ok(Self { module, outline, bytes: bytes.into() })
    }
}

/// If `v` is an object of `WebAssembly`, the bytes of a module; there are none of others.
pub(crate) fn module_bytes(v: &JsValue, ctx: &mut Context) -> JsResult<Option<Option<Arc<[u8]>>>> {
    if ctx.get_data::<Rc<Wasm>>().is_none() {
        return Ok(None); // the page has made nothing
    }
    let kept = shim("kept", v.clone(), ctx)?;
    Ok((!kept.is_undefined()).then(|| compiled(&[kept]).ok().map(|m| m.bytes.clone())))
}

/// A `WebAssembly.Module` of the bytes of another.
pub(crate) fn module_from(bytes: &[u8], ctx: &mut Context) -> JsResult<JsValue> {
    let made = module_object(bytes, ctx)?;
    shim("newModule", made, ctx)
}

fn module_object(bytes: &[u8], ctx: &mut Context) -> JsResult<JsValue> {
    let engine = wasm(ctx).engine.clone();
    let module = Module::new(&engine, bytes).map_err(|e| error("CompileError", &e.to_string(), ctx))?;
    Ok(JsObject::from_proto_and_data(None, Compiled(Rc::new(module))).into())
}

/// `validate(bytes)`
fn validate(_: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let bytes = source(args, ctx)?;
    Ok(Module::new(&wasm(ctx).engine, &bytes).is_ok().into())
}

/// `compile(bytes)`: a module, if the policy of the page has nothing against it.
fn compile(_: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let bytes = source(args, ctx)?;
    if !crate::dom::csp::policies(ctx).allows_wasm() {
        crate::dom::csp::violation(ctx, None, "script-src", "wasm-eval");
        let message = "Refused to compile or instantiate WebAssembly module because neither 'wasm-eval' nor \
                       'unsafe-eval' is an allowed source of script in the Content Security Policy";
        return Err(error("CompileError", message, ctx));
    }
    module_object(&bytes, ctx)
}

fn kind(ty: &ExternType) -> JsValue {
    match ty {
        ExternType::Func(_) => js_string!("function"),
        ExternType::Memory(_) => js_string!("memory"),
        ExternType::Table(_) => js_string!("table"),
        ExternType::Global(_) => js_string!("global"),
    }
    .into()
}

/// A list of lists.
fn rows(rows: Vec<Vec<JsValue>>, ctx: &mut Context) -> JsResult<JsValue> {
    let rows = rows.into_iter().map(|row| JsValue::from(JsArray::from_iter(row, ctx))).collect::<Vec<_>>();
    Ok(JsArray::from_iter(rows, ctx).into())
}

/// The imports in the order of the module, each with its place in the order of `wasmi`.
fn ordered(m: &Module) -> Vec<(usize, wasmi::ImportType<'_>)> {
    let mut of_kind: [Vec<_>; 4] = Default::default();
    for (i, import) in m.module.imports().enumerate() {
        let kind = match import.ty() {
            ExternType::Func(_) => 0,
            ExternType::Table(_) => 1,
            ExternType::Memory(_) => 2,
            ExternType::Global(_) => 3,
        };
        of_kind[kind].push(Some((i, import)));
    }
    let at = |&(kind, n): &binary::Import| of_kind[usize::from(kind)].get_mut(n)?.take();
    m.outline.imports.iter().filter_map(at).collect()
}

/// `imports(module)`: `[module, name, kind]` of each.
fn imports(_: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let m = compiled(args)?;
    let row = |(_, i): (usize, wasmi::ImportType<'_>)| {
        vec![JsString::from(i.module()).into(), JsString::from(i.name()).into(), kind(i.ty())]
    };
    rows(ordered(&m).into_iter().map(row).collect(), ctx)
}

/// `exports(module)`: `[name, kind]` of each.
fn exports(_: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let m = compiled(args)?;
    let row = |(name, _): &(String, u32)| {
        let ty = m.module.get_export(name)?;
        Some(vec![JsString::from(name.as_str()).into(), kind(&ty)])
    };
    rows(m.outline.exports.iter().filter_map(row).collect(), ctx)
}

/// `sections(module, name)`: the custom sections of that name.
fn sections(_: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let m = compiled(args)?;
    let name = arg(args, 1).to_string(ctx)?.to_vec();
    let list = JsArray::new(ctx)?;
    for s in m.module.custom_sections().filter(|s| s.name().encode_utf16().eq(name.iter().copied())) {
        let buffer = array_buffer(s.data(), ctx)?;
        list.push(buffer, ctx)?;
    }
    Ok(list.into())
}

// --- Values ---

impl Wasm {
    /// ToWebAssemblyValue
    fn take(&self, v: &JsValue, ty: ValType, ctx: &mut Context) -> JsResult<Val> {
        Ok(match ty {
            ValType::I32 => Val::I32(v.to_i32(ctx)?),
            ValType::I64 => Val::I64(v.to_big_int64(ctx)?),
            #[allow(clippy::cast_possible_truncation)]
            ValType::F32 => Val::F32(F32::from_float(v.to_number(ctx)? as f32)),
            ValType::F64 => Val::F64(F64::from_float(v.to_number(ctx)?)),
            ValType::V128 => return Err(type_err("type incompatibility when transforming from/to JS")),
            ValType::FuncRef => Val::FuncRef(self.func(v)?),
            ValType::ExternRef => Val::ExternRef(self.reference(v)),
        })
    }

    fn func(&self, v: &JsValue) -> JsResult<Nullable<Func>> {
        if v.is_null() {
            return Ok(Nullable::Null);
        }
        let func = v.as_object().and_then(|o| self.funcs.borrow().get(&o).copied());
        func.map(Nullable::Val).ok_or_else(|| type_err("function-typed object expected"))
    }

    // shortcut: a string or number given as an `externref` is kept until the page is gone,
    // each time anew; matters for a page that gives millions.
    fn reference(&self, v: &JsValue) -> Nullable<ExternRef> {
        if v.is_null() {
            return Nullable::Null;
        }
        let object = v.as_object();
        if let Some(r) = object.as_ref().and_then(|o| self.refs.borrow().get(o).copied()) {
            return Nullable::Val(r);
        }
        let mut values = self.values.borrow_mut();
        let made = ExternRef::new(&mut *self.store.borrow_mut(), values.len());
        values.push(v.clone());
        if let Some(o) = object {
            self.refs.borrow_mut().insert(o, made);
        }
        Nullable::Val(made)
    }

    /// ToJSValue
    fn give(&self, v: &Val, ctx: &mut Context) -> JsResult<JsValue> {
        Ok(match v {
            Val::I32(n) => (*n).into(),
            Val::I64(n) => JsBigInt::from(*n).into(),
            Val::F32(n) => f64::from(n.to_float()).into(),
            Val::F64(n) => n.to_float().into(),
            Val::V128(_) => return Err(type_err("type incompatibility when transforming from/to JS")),
            Val::FuncRef(Nullable::Val(f)) => self.function(*f, "", ctx).into(),
            Val::ExternRef(Nullable::Val(r)) => {
                let store = self.store.borrow();
                let i = r.data(&*store).downcast_ref::<usize>().copied();
                i.and_then(|i| self.values.borrow().get(i).cloned()).unwrap_or_default()
            }
            Val::FuncRef(Nullable::Null) | Val::ExternRef(Nullable::Null) => JsValue::null(),
        })
    }

    /// The Exported Function for `func`: one object, whoever asks.
    fn function(&self, func: Func, name: &str, ctx: &mut Context) -> JsObject {
        let key = key(&func);
        if let Some(o) = self.known.borrow().get(&key) {
            return o.clone();
        }
        let length = func.ty(&*self.store.borrow()).params().len();
        let run = |_: &JsValue, args: &[JsValue], f: &Exported, ctx: &mut Context| call(f.0, args, ctx);
        let run = NativeFunction::from_copy_closure_with_captures(run, Exported(func));
        let realm = ctx.realm().clone();
        let made = FunctionObjectBuilder::new(&realm, run).name(JsString::from(name)).length(length).build();
        let made = JsObject::from(made);
        self.known.borrow_mut().insert(key, made.clone());
        self.funcs.borrow_mut().insert(made.clone(), func);
        made
    }

    /// The object that stands for a memory, table or global.
    fn object(&self, of: &Extern) -> JsObject {
        let made = || JsObject::from_proto_and_data(None, Handle(*of));
        self.known.borrow_mut().entry(key(of)).or_insert_with(made).clone()
    }

    /// Detach the buffers of the memories that grew. To be called after whatever may grow
    /// one, before a script runs: that is what the `unsafe` of [`buffer`] stands on.
    fn settle(&self) {
        let store = self.store.borrow();
        self.lent.borrow_mut().retain(|_, (memory, buffer)| {
            let same = buffer.data().is_some_and(|d| {
                d.len() == memory.data_size(&*store) && (d.is_empty() || d.as_ptr() == memory.data_ptr(&*store))
            });
            if !same {
                // It has the key, and nobody else can detach it.
                let _ = buffer.detach(&memory_key());
            }
            same
        });
    }
}

/// Whether a value of the type may come from or go to a script.
fn passes(ty: &FuncType) -> bool {
    !ty.params().iter().chain(ty.results()).any(|t| *t == ValType::V128)
}

/// Call a function of the store, and run the scripts that it calls.
fn call(func: Func, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    if boa_engine::ast::stack::is_low() {
        return Err(range_err("Maximum call stack size exceeded"));
    }
    let wasm = wasm(ctx);
    let ty = func.ty(&*wasm.store.borrow());
    if !passes(&ty) {
        return Err(type_err("type incompatibility when transforming from/to JS"));
    }
    let mut input = Vec::with_capacity(args.len());
    for (i, t) in ty.params().iter().enumerate() {
        input.push(wasm.take(&arg(args, i), *t, ctx)?);
    }
    let mut output: Vec<Val> = ty.results().iter().map(|t| Val::default_for_ty(*t)).collect();
    let mut state = func.call_resumable(&mut *wasm.store.borrow_mut(), &input, &mut output);
    loop {
        wasm.settle();
        match state {
            Ok(ResumableCall::Finished) => break,
            Ok(ResumableCall::HostTrap(stopped)) => {
                let asked = stopped.host_error().downcast_ref::<HostCall>();
                let HostCall(i, args) = asked.ok_or_else(|| type_err("not a call"))?;
                let results = host(&wasm, *i, args, ctx)?;
                state = stopped.resume(&mut *wasm.store.borrow_mut(), &results, &mut output);
            }
            Ok(ResumableCall::OutOfFuel(_)) => return Err(type_err("out of fuel")), // there is none
            // An import that is exported again, and called by a script.
            Err(e) => match e.downcast_ref::<HostCall>() {
                Some(HostCall(i, args)) => {
                    output = host(&wasm, *i, args, ctx)?;
                    break;
                }
                None => return Err(failed(&e, ctx)),
            },
        }
    }
    let mut results = Vec::with_capacity(output.len());
    for v in &output {
        results.push(wasm.give(v, ctx)?);
    }
    Ok(match results.len() {
        0 | 1 => results.pop().unwrap_or_default(),
        _ => JsArray::from_iter(results, ctx).into(),
    })
}

/// Call the script that is import `i`.
fn host(wasm: &Wasm, i: usize, args: &[Val], ctx: &mut Context) -> JsResult<Vec<Val>> {
    let (f, ty) = wasm.hosts.borrow()[i].clone();
    if !passes(&ty) {
        return Err(type_err("type incompatibility when transforming from/to JS"));
    }
    let mut given = Vec::with_capacity(args.len());
    for v in args {
        given.push(wasm.give(v, ctx)?);
    }
    let got = f.call(&JsValue::undefined(), &given, ctx)?;
    let types = ty.results();
    let list = match types.len() {
        0 => Vec::new(),
        1 => vec![got],
        _ => {
            let list = shim("list", got, ctx)?;
            let list = JsArray::from_object(list.as_object().ok_or_else(|| type_err("not a list"))?)?;
            if list.length(ctx)? != types.len() as u64 {
                return Err(type_err("multi-return length mismatch"));
            }
            (0..types.len()).map(|i| list.get(i as u32, ctx)).collect::<JsResult<_>>()?
        }
    };
    types.iter().zip(&list).map(|(t, v)| wasm.take(v, *t, ctx)).collect()
}

// --- Instances ---

/// `instantiate(module, values)`: `[name, kind, value]` of the exports; the values are what
/// the page has for the imports, or what `wasm.js` keeps of a memory, table or global.
fn instantiate(_: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let m = compiled(args)?;
    let wasm = wasm(ctx);
    let given = JsArray::from_object(arg(args, 1).as_object().ok_or_else(|| type_err("not a list"))?)?;
    let mut links = Vec::new();
    for (i, (place, import)) in ordered(&m).into_iter().enumerate() {
        let v = given.get(i as u32, ctx)?;
        links.push(match link(&wasm, &v, import.ty(), ctx)? {
            Ok(x) => (place, x),
            Err(what) => {
                let message = format!("Import #{i} \"{}\" \"{}\": {what}", import.module(), import.name());
                return Err(error("LinkError", &message, ctx));
            }
        });
    }
    links.sort_unstable_by_key(|l| l.0);
    let links: Vec<Extern> = links.into_iter().map(|l| l.1).collect();
    let made = Instance::new(&mut *wasm.store.borrow_mut(), &m.module, &links);
    wasm.settle(); // before a failure is told: some of its data may be written
    let instance = made.map_err(|e| failed(&e, ctx))?;
    let find = |name: &str| instance.get_export(&*wasm.store.borrow(), name);
    let mut row = Vec::new();
    for (name, index) in &m.outline.exports {
        let Some(x) = find(name) else { continue };
        let (kind, value) = match &x {
            Extern::Func(f) => ("function", wasm.function(*f, &index.to_string(), ctx)),
            Extern::Memory(_) => ("memory", wasm.object(&x)),
            Extern::Table(_) => ("table", wasm.object(&x)),
            Extern::Global(_) => ("global", wasm.object(&x)),
        };
        row.push(vec![JsString::from(name.as_str()).into(), JsString::from(kind).into(), value.into()]);
    }
    if let Some(Extern::Func(start)) = m.outline.start.as_deref().and_then(find) {
        call(start, &[], ctx)?;
    }
    rows(row, ctx)
}

/// What goes in for an import, or why nothing does.
fn link(wasm: &Wasm, v: &JsValue, ty: &ExternType, ctx: &mut Context) -> JsResult<Result<Extern, &'static str>> {
    let given = handle(v);
    Ok(match (ty, given) {
        (ExternType::Func(ty), _) => {
            let Some(o) = v.as_object().filter(JsObject::is_callable) else {
                return Ok(Err("function import requires a callable"));
            };
            if let Some(f) = wasm.funcs.borrow().get(&o) {
                return Ok(Ok((*f).into()));
            }
            let i = wasm.hosts.borrow().len();
            wasm.hosts.borrow_mut().push((o, ty.clone()));
            // It stops the module: `call` runs the script.
            let stop = move |_: wasmi::Caller<'_, StoreLimits>, args: &[Val], _: &mut [Val]| {
                Err(Error::host(HostCall(i, args.to_vec())))
            };
            Ok(Func::new(&mut *wasm.store.borrow_mut(), ty.clone(), stop).into())
        }
        (ExternType::Memory(_), Some(x @ Extern::Memory(_)))
        | (ExternType::Table(_), Some(x @ Extern::Table(_)))
        | (ExternType::Global(_), Some(x @ Extern::Global(_))) => Ok(x),
        (ExternType::Memory(_), _) => Err("memory import must be a WebAssembly.Memory object"),
        (ExternType::Table(_), _) => Err("table import requires a WebAssembly.Table"),
        (ExternType::Global(t), _) => {
            let fits = match t.content() {
                ValType::I64 => v.is_bigint(),
                ValType::I32 | ValType::F32 | ValType::F64 => v.is_number(),
                ValType::V128 => false,
                ValType::FuncRef => wasm.func(v).is_ok(),
                ValType::ExternRef => true,
            };
            if t.mutability().is_mut() || !fits {
                return Ok(Err("global import must be a value of its type or a WebAssembly.Global object"));
            }
            let v = wasm.take(v, t.content(), ctx)?;
            Ok(Global::new(&mut *wasm.store.borrow_mut(), v, Mutability::Const).into())
        }
    })
}

// --- Memories ---

/// An amount that `wasm.js` has checked; none for `undefined`.
fn amount(args: &[JsValue], i: usize) -> Option<u64> {
    arg(args, i).as_number().map(|n| n as u64)
}

/// `wide(object)`: whether the addresses of a memory or table have 64 bits.
fn wide(_: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let wasm = wasm(ctx);
    let store = wasm.store.borrow();
    Ok(match args.first().and_then(handle) {
        Some(Extern::Memory(m)) => m.ty(&*store).is_64(),
        Some(Extern::Table(t)) => t.ty(&*store).is_64(),
        _ => false,
    }
    .into())
}

/// `memory(wide, initial, maximum)`
fn memory(_: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let (wide, initial, maximum) = (arg(args, 0).to_boolean(), amount(args, 1).unwrap_or(0), amount(args, 2));
    let most = if wide { MAX_PAGES_64 } else { MAX_PAGES };
    if initial > most || maximum.is_some_and(|m| m < initial) {
        return Err(range_err("WebAssembly.Memory(): the size is above the limit"));
    }
    let wasm = wasm(ctx);
    let mut ty = MemoryType::builder();
    ty.memory64(wide).min(initial).max(maximum.map(|m| m.min(most)));
    let ty = ty.build().map_err(|e| range_err(&e.to_string()))?;
    let made = Memory::new(&mut *wasm.store.borrow_mut(), ty);
    let made = made.map_err(|_| range_err("WebAssembly.Memory(): could not allocate memory"))?;
    Ok(wasm.object(&made.into()).into())
}

/// `grow(memory, pages)`: how many there were.
fn grow(_: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let (memory, by) = (memory_of(args)?, amount(args, 1).unwrap_or(0));
    let wasm = wasm(ctx);
    let old = memory.grow(&mut *wasm.store.borrow_mut(), by);
    let old = old.map_err(|_| range_err("WebAssembly.Memory.grow(): Maximum memory size exceeded"))?;
    if by == 0 {
        // There is a new buffer all the same.
        if let Some((_, buffer)) = wasm.lent.borrow_mut().remove(&key(&memory)) {
            buffer.detach(&memory_key())?;
        }
    }
    wasm.settle();
    Ok((old as f64).into())
}

/// `buffer(memory)`: the `ArrayBuffer` that is its memory, the same until it grows.
fn buffer(_: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let memory = memory_of(args)?;
    let (wasm, key) = (wasm(ctx), key(&memory));
    if let Some((_, buffer)) = wasm.lent.borrow().get(&key) {
        return Ok(buffer.clone().into());
    }
    let owner: Rc<dyn Any> = wasm.store.clone();
    let (ptr, len) = {
        let store = wasm.store.borrow();
        (memory.data_ptr(&*store), memory.data_size(&*store))
    };
    // SAFETY: a memory lives as long as its store, which `owner` keeps. It moves only when it
    // grows: in `grow` or while a module runs, and `settle` comes before the next script. A
    // module does not run while a script does, and there is one buffer for a memory (`lent`).
    let made = unsafe { JsArrayBuffer::lent(ptr, len, owner, memory_key(), ctx) };
    wasm.lent.borrow_mut().insert(key, (memory, made.clone()));
    Ok(made.into())
}

// --- Tables ---

fn element(ty: RefType) -> ValType {
    match ty {
        RefType::Func => ValType::FuncRef,
        RefType::Extern => ValType::ExternRef,
    }
}

impl Wasm {
    /// The value at `i` of `args` as an element, or what there is without one.
    fn entry(&self, args: &[JsValue], i: usize, ty: RefType, ctx: &mut Context) -> JsResult<Ref> {
        let v = match (args.get(i), ty) {
            (Some(v), _) => v.clone(),
            (None, RefType::Func) => JsValue::null(),
            (None, RefType::Extern) => JsValue::undefined(),
        };
        Ok(match self.take(&v, element(ty), ctx)? {
            Val::FuncRef(f) => Ref::Func(f),
            Val::ExternRef(r) => Ref::Extern(r),
            _ => Ref::null(ty),
        })
    }
}

/// `table(functions, wide, initial, maximum[, value])`
fn table(_: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let ty = if arg(args, 0).to_boolean() { RefType::Func } else { RefType::Extern };
    let (wide, initial, maximum) = (arg(args, 1).to_boolean(), amount(args, 2).unwrap_or(0), amount(args, 3));
    if initial > MAX_TABLE || maximum.is_some_and(|m| m < initial) {
        return Err(range_err("WebAssembly.Table(): the size is above the limit"));
    }
    let wasm = wasm(ctx);
    let first = wasm.entry(args, 4, ty, ctx)?;
    let ty = match (wide, u32::try_from(initial)) {
        (false, Ok(n)) => TableType::new(ty, n, maximum.map(|m| m as u32)),
        _ => TableType::new64(ty, initial, maximum),
    };
    let made = Table::new(&mut *wasm.store.borrow_mut(), ty, first);
    let made = made.map_err(|_| range_err("WebAssembly.Table(): could not allocate the table"))?;
    Ok(wasm.object(&made.into()).into())
}

/// `length(table)`
fn length(_: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    Ok((table_of(args)?.size(&*wasm(ctx).store.borrow()) as f64).into())
}

/// `growTable(table, by[, value])`: how many there were.
fn grow_table(_: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let (table, by) = (table_of(args)?, amount(args, 1).unwrap_or(0));
    let wasm = wasm(ctx);
    let ty = table.ty(&*wasm.store.borrow()).element();
    let v = wasm.entry(args, 2, ty, ctx)?;
    let old = table.grow(&mut *wasm.store.borrow_mut(), by, v);
    Ok((old.map_err(|_| range_err("WebAssembly.Table.grow(): failed to grow table"))? as f64).into())
}

/// `get(table, i)`
fn get(_: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let (table, i) = (table_of(args)?, amount(args, 1).unwrap_or(0));
    let wasm = wasm(ctx);
    let v = table.get(&*wasm.store.borrow(), i);
    let v = match v.ok_or_else(|| range_err("WebAssembly.Table.get(): invalid address"))? {
        Ref::Func(f) => Val::FuncRef(f),
        Ref::Extern(r) => Val::ExternRef(r),
    };
    wasm.give(&v, ctx)
}

/// `set(table, i[, value])`
fn set(_: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let (table, i) = (table_of(args)?, amount(args, 1).unwrap_or(0));
    let wasm = wasm(ctx);
    let ty = table.ty(&*wasm.store.borrow()).element();
    let v = wasm.entry(args, 2, ty, ctx)?;
    let done = table.set(&mut *wasm.store.borrow_mut(), i, v);
    done.map_err(|_| range_err("WebAssembly.Table.set(): invalid address"))?;
    Ok(JsValue::undefined())
}

// --- Globals ---

/// `global(type, mutable, value)`
fn global(_: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let ty = match arg(args, 0).to_string(ctx)?.to_std_string_escaped().as_str() {
        "i32" => ValType::I32,
        "i64" => ValType::I64,
        "f32" => ValType::F32,
        "f64" => ValType::F64,
        "anyfunc" => ValType::FuncRef,
        "externref" => ValType::ExternRef,
        _ => return Err(type_err("WebAssembly.Global(): the type of the value is not one for a script")),
    };
    let (mutable, v, wasm) = (arg(args, 1).to_boolean(), arg(args, 2), wasm(ctx));
    let v = match ty {
        _ if !v.is_undefined() => wasm.take(&v, ty, ctx)?,
        ValType::ExternRef => wasm.take(&v, ty, ctx)?,
        _ => Val::default_for_ty(ty),
    };
    let mutability = if mutable { Mutability::Var } else { Mutability::Const };
    let made = Global::new(&mut *wasm.store.borrow_mut(), v, mutability);
    Ok(wasm.object(&made.into()).into())
}

/// `value(global)`
fn value(_: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let wasm = wasm(ctx);
    let v = global_of(args)?.get(&*wasm.store.borrow());
    wasm.give(&v, ctx)
}

fn global_type(args: &[JsValue], ctx: &mut Context) -> JsResult<GlobalType> {
    Ok(global_of(args)?.ty(&*wasm(ctx).store.borrow()))
}

/// `setValue(global, value)`: of a mutable one.
fn set_value(_: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let (wasm, ty) = (wasm(ctx), global_type(args, ctx)?);
    let v = wasm.take(&arg(args, 1), ty.content(), ctx)?;
    let done = global_of(args)?.set(&mut *wasm.store.borrow_mut(), v);
    done.map_err(|_| type_err("Can't set the value of an immutable global."))?;
    Ok(JsValue::undefined())
}

/// `mutable(global)`
fn mutable(_: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    Ok(global_type(args, ctx)?.mutability().is_mut().into())
}
