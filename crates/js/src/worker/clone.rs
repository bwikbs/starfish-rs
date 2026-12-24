//! E102-M4: structured clone across threads (HTML §2.7). A message is
//! serialized on the sending thread into a [`Cloned`] tree of plain Rust data
//! (`Send`), handed over a channel and rebuilt in the receiving context.
//! Objects get an index in visit order, so a second visit (a shared
//! sub-object or a cycle) becomes a [`Cloned::Ref`] to it.

use boa_engine::builtins::typed_array::TypedArrayKind;
use boa_engine::object::builtins::{
    JsArray, JsArrayBuffer, JsDataView, JsDate, JsMap, JsRegExp, JsSet, JsTypedArray,
};
use boa_engine::{js_string, Context, JsBigInt, JsError, JsObject, JsResult, JsString, JsValue};

use crate::dom::blob::{array_buffer, blob_data, new_blob, BlobData};
use crate::dom::interfaces::dom_err;

/// A serialized value. Strings stay UTF-16 so lone surrogates survive.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Cloned {
    Undefined,
    Null,
    Bool(bool),
    Number(f64),
    BigInt(String),
    String(Vec<u16>),
    /// The object serialized `n`-th (a shared reference or a cycle).
    Ref(usize),
    /// E106-M2: an array's length and own enumerable properties (so holes
    /// and named properties survive).
    Array(u64, Vec<(Vec<u16>, Cloned)>),
    Object(Vec<(Vec<u16>, Cloned)>),
    Date(f64),
    RegExp(String, String),
    Map(Vec<(Cloned, Cloned)>),
    Set(Vec<Cloned>),
    ArrayBuffer(Vec<u8>),
    /// A typed array (`Some(kind)`) or `DataView` (`None`) over a buffer.
    View {
        kind: Option<TypedArrayKind>,
        buffer: Box<Cloned>,
        offset: usize,
        len: usize,
    },
    Blob(Vec<u8>, String),
    /// E149-M6
    #[cfg(feature = "canvas")]
    Bitmap(crate::dom::canvas::BitmapData),
    /// E161-M3: an `ImageData`: its width and pixels.
    #[cfg(feature = "canvas")]
    ImageData(f64, Box<Cloned>),
    /// E165-M4: a `WebAssembly.Module`: its bytes.
    #[cfg(feature = "wasm")]
    Module(std::sync::Arc<[u8]>),
    /// An `Error` object: its constructor name and message.
    Error(String, String),
    /// E106-M2: a `Boolean` / `Number` / `String` / `BigInt` object.
    Wrapper(Box<Cloned>),
}

/// Serialize `v` (StructuredSerialize). Functions, symbols, DOM nodes and
/// other platform objects throw a `DataCloneError`.
pub(crate) fn write(v: &JsValue, ctx: &mut Context) -> JsResult<Cloned> {
    write_with(v, Vec::new(), ctx)
}

thread_local! {
    static STORED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// E165-M4: as [`write`], for what outlives the page (StructuredSerializeForStorage).
pub(crate) fn write_stored(v: &JsValue, ctx: &mut Context) -> JsResult<Cloned> {
    STORED.set(true);
    let made = write(v, ctx);
    STORED.set(false);
    made
}

/// E144-M10: as [`write`]; the objects `transferred` count as serialized first,
/// so what stands for them is a [`Cloned::Ref`] to 0, 1, ….
pub(crate) fn write_with(
    v: &JsValue,
    mut transferred: Vec<JsObject>,
    ctx: &mut Context,
) -> JsResult<Cloned> {
    write_value(v, &mut transferred, ctx)
}

fn data_clone_error(what: &str, ctx: &mut Context) -> JsError {
    dom_err(
        ctx,
        "DataCloneError",
        &format!("{what} could not be cloned."),
    )
}

fn write_value(v: &JsValue, seen: &mut Vec<JsObject>, ctx: &mut Context) -> JsResult<Cloned> {
    if boa_engine::ast::stack::is_low() {
        return Err(boa_engine::JsNativeError::range().with_message("Maximum call stack size exceeded").into());
    }
    if v.is_undefined() {
        return Ok(Cloned::Undefined);
    }
    if v.is_null() {
        return Ok(Cloned::Null);
    }
    if let Some(b) = v.as_boolean() {
        return Ok(Cloned::Bool(b));
    }
    if let Some(n) = v.as_number() {
        return Ok(Cloned::Number(n));
    }
    if let Some(s) = v.as_string() {
        return Ok(Cloned::String(s.to_vec()));
    }
    if let Some(b) = v.as_bigint() {
        return Ok(Cloned::BigInt(b.to_string()));
    }
    let Some(obj) = v.as_object() else {
        return Err(data_clone_error("A symbol", ctx));
    };
    if let Some(i) = seen.iter().position(|o| o == &obj) {
        return Ok(Cloned::Ref(i));
    }
    if obj.is_callable() {
        return Err(data_clone_error("A function", ctx));
    }
    seen.push(obj.clone());
    if let Some(blob) = blob_data(v) {
        return Ok(Cloned::Blob(blob.bytes.to_vec(), blob.mime));
    }
    #[cfg(feature = "canvas")]
    if let Some(data) = crate::dom::canvas::bitmap_data(v) {
        return data.map(Cloned::Bitmap).map_err(|()| data_clone_error("This ImageBitmap", ctx));
    }
    #[cfg(feature = "canvas")]
    if obj.has_own_property(js_string!("__sf_image"), ctx)? {
        let width = obj.get(js_string!("width"), ctx)?.to_number(ctx)?;
        let data = obj.get(js_string!("data"), ctx)?;
        return Ok(Cloned::ImageData(width, Box::new(write_value(&data, seen, ctx)?)));
    }
    if let Ok(buf) = JsArrayBuffer::from_object(obj.clone()) {
        let bytes = buf.data().map(|d| d.to_vec()).unwrap_or_default();
        return Ok(Cloned::ArrayBuffer(bytes));
    }
    if let Ok(arr) = JsTypedArray::from_object(obj.clone()) {
        let (buffer, offset, len) = (arr.buffer(ctx)?, arr.byte_offset(ctx)?, arr.length(ctx)?);
        let buffer = Box::new(write_value(&buffer, seen, ctx)?);
        return Ok(Cloned::View {
            kind: arr.kind(),
            buffer,
            offset,
            len,
        });
    }
    if let Ok(view) = JsDataView::from_object(obj.clone()) {
        let (offset, len) = (
            view.byte_offset(ctx)? as usize,
            view.byte_length(ctx)? as usize,
        );
        let buffer = Box::new(write_value(&view.buffer(ctx)?, seen, ctx)?);
        return Ok(Cloned::View {
            kind: None,
            buffer,
            offset,
            len,
        });
    }
    if let Ok(date) = JsDate::from_object(obj.clone()) {
        return Ok(Cloned::Date(
            date.get_time(ctx)?.as_number().unwrap_or(f64::NAN),
        ));
    }
    if let Ok(re) = JsRegExp::from_object(obj.clone()) {
        return Ok(Cloned::RegExp(re.source(ctx)?, re.flags(ctx)?));
    }
    if let Ok(map) = JsMap::from_object(obj.clone()) {
        let mut raw = Vec::new();
        map.for_each_native(|k, v| {
            raw.push((k, v));
            Ok(())
        })?;
        let mut out = Vec::with_capacity(raw.len());
        for (k, v) in raw {
            out.push((write_value(&k, seen, ctx)?, write_value(&v, seen, ctx)?));
        }
        return Ok(Cloned::Map(out));
    }
    if let Ok(set) = JsSet::from_object(obj.clone()) {
        let mut raw = Vec::new();
        set.for_each_native(|v| {
            raw.push(v);
            Ok(())
        })?;
        let mut out = Vec::with_capacity(raw.len());
        for v in raw {
            out.push(write_value(&v, seen, ctx)?);
        }
        return Ok(Cloned::Set(out));
    }
    if obj.is_array() {
        let len = JsArray::from_object(obj.clone())?.length(ctx)?;
        return Ok(Cloned::Array(len, own_properties(&obj, v, seen, ctx)?));
    }
    if let Ok(native) = JsError::from_opaque(v.clone()).try_native(ctx) {
        // E106-M2: Boa names `URIError` "UriError".
        let name = native.kind().to_string().replace("UriError", "URIError");
        return Ok(Cloned::Error(name, native.message().to_string()));
    }
    if let Some(p) = wrapped(&obj, ctx) {
        return Ok(Cloned::Wrapper(Box::new(write_value(&p, seen, ctx)?)));
    }
    #[cfg(feature = "wasm")]
    match crate::wasm::module_bytes(v, ctx)? {
        Some(Some(bytes)) if !STORED.get() => return Ok(Cloned::Module(bytes)),
        Some(_) => return Err(data_clone_error("The object", ctx)),
        None => {}
    }
    if !obj.is_ordinary() {
        // A DOM node, `URL`, `Promise`, `WeakMap`, a proxy, …
        return Err(data_clone_error("The object", ctx));
    }
    // E99-M4: a `MessagePort` only crosses by transfer, E144-M4: a stream too, and
    // a `FormData` not at all. The shims mark theirs.
    // shortcut: so a port never reaches a worker (another thread), give
    // ports a channel-backed state when a page hands one to a worker.
    if obj.has_own_property(js_string!("__sf_opaque"), ctx)? {
        return Err(data_clone_error("The object", ctx));
    }
    // shortcut: an ordinary object made by a JS shim (`Headers`, an `Event`)
    // clones as a plain object instead of throwing, tag the shims' instances
    // when a page relies on the DataCloneError.
    Ok(Cloned::Object(own_properties(&obj, v, seen, ctx)?))
}

/// Own enumerable string keys, in order (`Object.keys`), and their values.
fn own_properties(
    obj: &JsObject,
    v: &JsValue,
    seen: &mut Vec<JsObject>,
    ctx: &mut Context,
) -> JsResult<Vec<(Vec<u16>, Cloned)>> {
    let object = ctx.intrinsics().constructors().object().constructor();
    let keys = object.get(js_string!("keys"), ctx)?;
    let keys = keys
        .as_callable()
        .ok_or_else(|| crate::dom::type_err("no Object.keys"))?
        .call(&object.into(), std::slice::from_ref(v), ctx)?;
    let keys = JsArray::from_object(keys.as_object().unwrap_or_else(JsObject::with_null_proto))?;
    let mut out = Vec::new();
    for i in 0..keys.length(ctx)? {
        let key = keys.get(i, ctx)?.to_string(ctx)?;
        let item = obj.get(key.clone(), ctx)?;
        out.push((key.to_vec(), write_value(&item, seen, ctx)?));
    }
    Ok(out)
}

/// E106-M2: the primitive a `Boolean` / `Number` / `String` / `BigInt` object
/// wraps: its prototype's `valueOf` accepts nothing else.
fn wrapped(obj: &JsObject, ctx: &mut Context) -> Option<JsValue> {
    let c = ctx.intrinsics().constructors();
    let protos = [c.boolean().prototype(), c.number().prototype(), c.string().prototype(), c.bigint().prototype()];
    protos.into_iter().find_map(|proto| {
        let value_of = proto.get(js_string!("valueOf"), ctx).ok()?;
        value_of.as_callable()?.call(&obj.clone().into(), &[], ctx).ok()
    })
}

/// Rebuild a value (StructuredDeserialize) in `ctx`.
pub(crate) fn read(c: &Cloned, ctx: &mut Context) -> JsResult<JsValue> {
    read_with(c, Vec::new(), ctx)
}

/// E144-M10: as [`read`], with what the transferred objects became.
pub(crate) fn read_with(
    c: &Cloned,
    mut transferred: Vec<JsObject>,
    ctx: &mut Context,
) -> JsResult<JsValue> {
    read_value(c, &mut transferred, ctx)
}

/// Remember `obj` as the next object in visit order and return it.
fn made(obj: JsObject, memory: &mut Vec<JsObject>) -> JsObject {
    memory.push(obj.clone());
    obj
}

fn read_value(c: &Cloned, memory: &mut Vec<JsObject>, ctx: &mut Context) -> JsResult<JsValue> {
    Ok(match c {
        Cloned::Undefined => JsValue::undefined(),
        Cloned::Null => JsValue::null(),
        Cloned::Bool(b) => (*b).into(),
        Cloned::Number(n) => (*n).into(),
        Cloned::BigInt(s) => JsBigInt::from_string(s).map_or(JsValue::undefined(), Into::into),
        Cloned::String(s) => JsString::from(s.as_slice()).into(),
        Cloned::Ref(i) => memory
            .get(*i)
            .cloned()
            .map_or(JsValue::undefined(), Into::into),
        Cloned::Array(len, props) => {
            let arr = made(JsArray::new(ctx)?.into(), memory);
            arr.set(js_string!("length"), *len, true, ctx)?;
            for (k, item) in props {
                let v = read_value(item, memory, ctx)?;
                // E106-M2: not through setters
                arr.create_data_property_or_throw(JsString::from(k.as_slice()), v, ctx)?;
            }
            arr.into()
        }
        Cloned::Object(props) => {
            let obj = made(JsObject::with_object_proto(ctx.intrinsics()), memory);
            for (k, item) in props {
                let v = read_value(item, memory, ctx)?;
                obj.create_data_property_or_throw(JsString::from(k.as_slice()), v, ctx)?;
            }
            obj.into()
        }
        Cloned::Date(t) => {
            let date = JsDate::new(ctx);
            date.set_time(*t, ctx)?;
            made(date.into(), memory).into()
        }
        Cloned::RegExp(source, flags) => {
            let re = JsRegExp::new(
                JsString::from(source.as_str()),
                JsString::from(flags.as_str()),
                ctx,
            )?;
            made(re.into(), memory).into()
        }
        Cloned::Map(entries) => {
            let map = JsMap::new(ctx);
            made(map.clone().into(), memory);
            for (k, v) in entries {
                let (k, v) = (read_value(k, memory, ctx)?, read_value(v, memory, ctx)?);
                map.set(k, v, ctx)?;
            }
            JsObject::from(map).into()
        }
        Cloned::Set(items) => {
            let set = JsSet::new(ctx);
            made(set.clone().into(), memory);
            for item in items {
                let v = read_value(item, memory, ctx)?;
                set.add(v, ctx)?;
            }
            JsObject::from(set).into()
        }
        Cloned::ArrayBuffer(bytes) => made(array_buffer(bytes, ctx)?, memory).into(),
        Cloned::View {
            kind,
            buffer,
            offset,
            len,
        } => {
            // The view comes before its buffer in visit order.
            let slot = memory.len();
            memory.push(JsObject::with_null_proto());
            let buffer = read_value(buffer, memory, ctx)?;
            let view = match kind {
                Some(kind) => {
                    let name = JsString::from(format!("{kind:?}Array"));
                    let ctor = ctx.global_object().get(name, ctx)?;
                    let ctor = ctor
                        .as_constructor()
                        .ok_or_else(|| crate::dom::type_err("no typed array constructor"))?;
                    ctor.construct(&[buffer, (*offset).into(), (*len).into()], None, ctx)?
                }
                None => {
                    let buf = buffer
                        .as_object()
                        .ok_or_else(|| crate::dom::type_err("no buffer"))?;
                    let buf = JsArrayBuffer::from_object(buf)?;
                    let view = JsDataView::from_js_array_buffer(
                        buf,
                        Some(*offset as u64),
                        Some(*len as u64),
                        ctx,
                    )?;
                    view.into()
                }
            };
            memory[slot] = view.clone();
            view.into()
        }
        #[cfg(feature = "wasm")]
        Cloned::Module(bytes) => {
            let module = crate::wasm::module_from(bytes, ctx)?;
            module.as_object().map(|o| made(o, memory));
            module
        }
        Cloned::Blob(bytes, mime) => {
            let data = BlobData {
                bytes: bytes.as_slice().into(),
                mime: mime.clone(),
            };
            made(new_blob(data, ctx)?, memory).into()
        }
        #[cfg(feature = "canvas")]
        Cloned::Bitmap(data) => {
            let bitmap = crate::dom::canvas::new_bitmap(data, ctx)?;
            bitmap.as_object().map(|o| made(o, memory));
            bitmap
        }
        #[cfg(feature = "canvas")]
        Cloned::ImageData(width, data) => {
            // It comes before its pixels in visit order.
            let slot = memory.len();
            memory.push(JsObject::with_null_proto());
            let data = read_value(data, memory, ctx)?;
            let ctor = ctx.global_object().get(js_string!("ImageData"), ctx)?;
            let ctor = ctor.as_constructor().ok_or_else(|| crate::dom::type_err("no ImageData"))?;
            let image = ctor.construct(&[data, (*width).into()], None, ctx)?;
            memory[slot] = image.clone();
            image.into()
        }
        Cloned::Error(name, message) => {
            let ctor = ctx
                .global_object()
                .get(JsString::from(name.as_str()), ctx)?;
            let ctor = match ctor.as_constructor() {
                Some(c) => c,
                None => ctx
                    .global_object()
                    .get(js_string!("Error"), ctx)?
                    .as_constructor()
                    .ok_or_else(|| crate::dom::type_err("no Error constructor"))?,
            };
            let err = ctor.construct(&[JsString::from(message.as_str()).into()], None, ctx)?;
            made(err, memory).into()
        }
        Cloned::Wrapper(p) => {
            let object = read_value(p, memory, ctx)?.to_object(ctx)?;
            made(object, memory).into()
        }
    })
}
