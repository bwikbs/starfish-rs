//! E98-M1: `Blob` and the shared byte helpers. M1 lands the data type, a
//! minimal `Blob` (constructor, `size`, `type`) and the helpers that
//! `fetch` / `XMLHttpRequest` / `FileReader` share; E98-M5 adds the `Body`
//! mixin on `Request` / `Response`.
//!
//! E98-M4: a WebIDL-exact constructor, `slice` / `text()` / `arrayBuffer()` /
//! `bytes()`, and the natives behind `blob.js` (`File`, `FileList`,
//! `FileReader`, `input.files`). A `File` is a `Blob` object whose prototype
//! is `File.prototype`, so `blob_data` / `bytes_of` serve it unchanged.
//! `blob:` URLs are in `url.rs` and `starfish_net::register_blob_url`.

use std::rc::Rc;

use boa_engine::class::{Class, ClassBuilder};
use boa_engine::object::builtins::{
    JsArrayBuffer, JsDataView, JsPromise, JsTypedArray, JsUint8Array,
};
use boa_engine::object::ObjectInitializer;
use boa_engine::{
    js_string, Context, Finalize, JsData, JsObject, JsResult, JsString, JsSymbol, JsValue,
    NativeFunction, Source, Trace,
};

use super::node::arg_str;
use super::{accessor, method, type_err};

/// A blob's bytes and MIME type. Cheap to clone (shared bytes).
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct BlobData {
    pub bytes: Rc<[u8]>,
    /// Lowercase; empty when unknown (File API §3.1 `type`).
    pub mime: String,
}

/// The `Blob` JS class: a [`BlobData`] (no GC pointers).
#[derive(Trace, Finalize, JsData, Default)]
pub(crate) struct Blob {
    #[unsafe_ignore_trace]
    pub data: BlobData,
}

impl Class for Blob {
    const NAME: &'static str = "Blob";
    const LENGTH: usize = 0;

    /// `new Blob(blobParts?, { endings, type })` (File API §3.1).
    // E98-M4: WebIDL conversions — the parts are a sequence (any iterable),
    // each a `Blob`, a buffer source or a USVString; `endings` is an enum.
    fn data_constructor(_nt: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<Self> {
        let parts = blob_parts(args.first(), ctx)?;
        let (native, mime) = blob_options(args.get(1), ctx)?;
        let mut bytes = Vec::new();
        for part in parts {
            match part {
                Ok(b) => bytes.extend_from_slice(&b),
                Err(s) if native => bytes.extend_from_slice(native_endings(&s).as_bytes()),
                Err(s) => bytes.extend_from_slice(s.as_bytes()),
            }
        }
        Ok(Blob {
            data: BlobData {
                bytes: bytes.into(),
                mime,
            },
        })
    }

    fn init(class: &mut ClassBuilder<'_>) -> JsResult<()> {
        accessor(class, "size", blob_size, None);
        accessor(class, "type", blob_type, None);
        // E98-M4
        method(class, "slice", 0, blob_slice);
        method(class, "text", 0, blob_text);
        method(class, "arrayBuffer", 0, blob_array_buffer);
        method(class, "bytes", 0, blob_bytes);
        // shortcut: no `stream()` (there is no `ReadableStream` yet); add it
        // with streams.
        Ok(())
    }
}

/// E98-M4: the `blobParts` sequence, each part as bytes (`Ok`) or a string
/// (`Err`, so `endings: "native"` can rewrite it). `undefined` → no parts; a
/// non-object or a non-iterable → `TypeError`.
fn blob_parts(v: Option<&JsValue>, ctx: &mut Context) -> JsResult<Vec<Result<Vec<u8>, String>>> {
    let not_seq = || {
        type_err(
            "Failed to construct 'Blob': The provided value cannot be converted to a sequence.",
        )
    };
    let Some(v) = v.filter(|v| !v.is_undefined()) else {
        return Ok(Vec::new());
    };
    let obj = v.as_object().ok_or_else(not_seq)?;
    let method = obj.get(JsSymbol::iterator(), ctx)?;
    let method = method.as_callable().ok_or_else(not_seq)?;
    let iter = method.call(v, &[], ctx)?;
    let iter_obj = iter.as_object().ok_or_else(not_seq)?;
    let next = iter_obj.get(js_string!("next"), ctx)?;
    let next = next.as_callable().ok_or_else(not_seq)?;
    let mut parts = Vec::new();
    loop {
        let r = next.call(&iter, &[], ctx)?;
        let r = r
            .as_object()
            .ok_or_else(|| type_err("iterator result is not an object"))?;
        if r.get(js_string!("done"), ctx)?.to_boolean() {
            return Ok(parts);
        }
        let item = r.get(js_string!("value"), ctx)?;
        parts.push(match bytes_of(&item, ctx)? {
            Some(b) => Ok(b),
            None => Err(item.to_string(ctx)?.to_std_string_lossy()),
        });
    }
}

/// E98-M4: the `BlobPropertyBag` (`endings` then `type`, in WebIDL member
/// order): (`endings` is "native", the normalized type).
fn blob_options(v: Option<&JsValue>, ctx: &mut Context) -> JsResult<(bool, String)> {
    let Some(v) = v.filter(|v| !v.is_null_or_undefined()) else {
        return Ok((false, String::new()));
    };
    let o = v.as_object().ok_or_else(|| {
        type_err("Failed to construct 'Blob': The provided value is not of type 'BlobPropertyBag'.")
    })?;
    let endings = o.get(js_string!("endings"), ctx)?;
    let native = if endings.is_undefined() {
        false
    } else {
        match endings.to_string(ctx)?.to_std_string_lossy().as_str() {
            "transparent" => false,
            "native" => true,
            e => {
                return Err(type_err(&format!(
                    "Failed to construct 'Blob': '{e}' is not a valid value for 'endings'."
                )))
            }
        }
    };
    let t = o.get(js_string!("type"), ctx)?;
    let mime = if t.is_undefined() {
        String::new()
    } else {
        normalize_type(&t.to_string(ctx)?.to_std_string_lossy())
    };
    Ok((native, mime))
}

/// File API: a type with a char outside U+0020..U+007E becomes "", else it
/// is lowercased.
fn normalize_type(t: &str) -> String {
    if t.chars().all(|c| (' '..='~').contains(&c)) {
        t.to_ascii_lowercase()
    } else {
        String::new()
    }
}

/// "Convert line endings to native": CRLF and CR become LF (this is Unix).
fn native_endings(s: &str) -> String {
    s.replace("\r\n", "\n").replace('\r', "\n")
}

fn this_blob(this: &JsValue) -> JsResult<BlobData> {
    blob_data(this).ok_or_else(|| {
        boa_engine::JsNativeError::typ()
            .with_message("not a Blob")
            .into()
    })
}

fn blob_size(this: &JsValue, _a: &[JsValue], _ctx: &mut Context) -> JsResult<JsValue> {
    Ok(JsValue::from(this_blob(this)?.bytes.len() as f64))
}

fn blob_type(this: &JsValue, _a: &[JsValue], _ctx: &mut Context) -> JsResult<JsValue> {
    Ok(JsString::from(this_blob(this)?.mime.as_str()).into())
}

/// E98-M4: `slice(start, end, contentType)` — `[Clamp] long long` indices,
/// negative ones from the end (File API §3.3.1); always a plain `Blob`.
fn blob_slice(this: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let data = this_blob(this)?;
    let size = data.bytes.len() as f64;
    let mut index = |i: usize, default: f64| -> JsResult<f64> {
        let Some(v) = args.get(i).filter(|v| !v.is_undefined()) else {
            return Ok(default);
        };
        let n = v.to_number(ctx)?;
        let n = if n.is_nan() {
            0.0
        } else {
            n.clamp(-9_007_199_254_740_991.0, 9_007_199_254_740_991.0)
                .round_ties_even()
        };
        Ok(if n < 0.0 {
            (size + n).max(0.0)
        } else {
            n.min(size)
        })
    };
    let start = index(0, 0.0)?;
    let end = index(1, size)?.max(start);
    let mime = match args.get(2).filter(|v| !v.is_undefined()) {
        Some(v) => normalize_type(&v.to_string(ctx)?.to_std_string_lossy()),
        None => String::new(),
    };
    let bytes = data.bytes[start as usize..end as usize].into();
    Ok(new_blob(BlobData { bytes, mime }, ctx)?.into())
}

/// E98-M4: a promise settled with `f(blob)`, rejected when `this` is not a
/// `Blob`. The bytes never change, so it settles at once.
fn blob_promise(
    this: &JsValue,
    ctx: &mut Context,
    f: impl FnOnce(&BlobData, &mut Context) -> JsResult<JsValue>,
) -> JsResult<JsValue> {
    let result = this_blob(this).and_then(|d| f(&d, ctx));
    Ok(match result {
        Ok(v) => JsPromise::resolve(v, ctx),
        Err(e) => JsPromise::reject(e, ctx),
    }?
    .into())
}

/// `text()`: the bytes, UTF-8 decoded (BOM dropped, errors → U+FFFD).
fn blob_text(this: &JsValue, _a: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    blob_promise(this, ctx, |d, _| {
        let (text, _) = encoding_rs::UTF_8.decode_with_bom_removal(&d.bytes);
        Ok(JsString::from(&*text).into())
    })
}

fn blob_array_buffer(this: &JsValue, _a: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    blob_promise(this, ctx, |d, ctx| Ok(array_buffer(&d.bytes, ctx)?.into()))
}

fn blob_bytes(this: &JsValue, _a: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    blob_promise(this, ctx, |d, ctx| {
        let buf = JsArrayBuffer::from_object(array_buffer(&d.bytes, ctx)?)?;
        Ok(JsUint8Array::from_array_buffer(buf, ctx)?.into())
    })
}

// --- E98-M4: `blob.js` (File, FileList, FileReader) and its natives ---

const SHIM: &str = include_str!("blob.js");

/// Evaluate `blob.js` with its natives. Runs after `interfaces::install`
/// (it extends `EventTarget` and fires `ProgressEvent`s).
pub(crate) fn install(ctx: &mut Context) -> JsResult<()> {
    let shim = ctx.eval(Source::from_bytes(SHIM))?;
    let shim = shim
        .as_callable()
        .ok_or_else(|| type_err("blob shim is not a function"))?;
    let native = ObjectInitializer::new(ctx)
        .function(NativeFunction::from_fn_ptr(read), js_string!("read"), 3)
        .function(NativeFunction::from_fn_ptr(queue), js_string!("queue"), 1)
        .build();
    shim.call(&JsValue::undefined(), &[native.into()], ctx)?;
    Ok(())
}

/// `read(blob, kind, label)`: a `FileReader` result (File API §6.4 "package
/// data") — `"buffer"` an `ArrayBuffer`, `"binary"` a byte string,
/// `"dataurl"` a base64 `data:` URL, else text decoded per `label`, the
/// type's `charset`, then UTF-8 (a BOM wins over all three).
fn read(_t: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let data = this_blob(args.first().unwrap_or(&JsValue::undefined()))?;
    let kind = arg_str(args, 1, ctx)?;
    let label = arg_str(args, 2, ctx)?;
    let bytes = &data.bytes;
    Ok(match kind.as_str() {
        "buffer" => array_buffer(bytes, ctx)?.into(),
        "binary" => JsString::from(bytes.iter().map(|&b| b as char).collect::<String>()).into(),
        "dataurl" => {
            let mime = if data.mime.is_empty() {
                "application/octet-stream"
            } else {
                &data.mime
            };
            JsString::from(format!("data:{mime};base64,{}", base64(bytes))).into()
        }
        _ => {
            let charset = || {
                data.mime.split(';').skip(1).find_map(|p| {
                    let (k, v) = p.split_once('=')?;
                    let v = v.trim().trim_matches('"').as_bytes();
                    let charset = k.trim().eq_ignore_ascii_case("charset");
                    charset.then(|| encoding_rs::Encoding::for_label(v))?
                })
            };
            let enc = encoding_rs::Encoding::for_label(label.as_bytes())
                .or_else(charset)
                .unwrap_or(encoding_rs::UTF_8);
            JsString::from(&*enc.decode(bytes).0).into()
        }
    })
}

/// `queue(fn)`: run `fn` as a task (a 0 ms timer).
fn queue(_t: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    if let Some(cb) = args.first().and_then(JsValue::as_object) {
        if cb.is_callable() {
            super::timer::enqueue(ctx, cb.clone(), 0, None, false, &[]);
        }
    }
    Ok(JsValue::undefined())
}

/// Standard base64 with padding (RFC 4648 §4).
fn base64(bytes: &[u8]) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for c in bytes.chunks(3) {
        let n = c
            .iter()
            .enumerate()
            .fold(0u32, |n, (i, &b)| n | (b as u32) << (16 - 8 * i));
        for i in 0..4 {
            out.push(if i <= c.len() {
                T[(n >> (18 - 6 * i)) as usize & 63] as char
            } else {
                '='
            });
        }
    }
    out
}

/// A new `Blob` object holding `data`.
pub(crate) fn new_blob(data: BlobData, ctx: &mut Context) -> JsResult<JsObject> {
    Blob::from_data(Blob { data }, ctx)
}

/// The bytes and type of `v` if it is a `Blob` (or a subclass such as `File`).
pub(crate) fn blob_data(v: &JsValue) -> Option<BlobData> {
    v.as_object()?
        .downcast_ref::<Blob>()
        .map(|b| b.data.clone())
}

/// A new `ArrayBuffer` holding a copy of `bytes`.
pub(crate) fn array_buffer(bytes: &[u8], ctx: &mut Context) -> JsResult<JsObject> {
    let buf = JsArrayBuffer::new(bytes.len(), ctx)?;
    if let Some(mut d) = buf.data_mut() {
        d.copy_from_slice(bytes);
    }
    Ok(buf.into())
}

/// The bytes of a `BufferSource` (an `ArrayBuffer`, typed array or
/// `DataView`, honouring the view's offset and length) or of a `Blob`;
/// `None` for anything else.
pub(crate) fn bytes_of(v: &JsValue, ctx: &mut Context) -> JsResult<Option<Vec<u8>>> {
    let Some(obj) = v.as_object() else {
        return Ok(None);
    };
    if let Some(b) = obj.downcast_ref::<Blob>() {
        return Ok(Some(b.data.bytes.to_vec()));
    }
    if let Ok(buf) = JsArrayBuffer::from_object(obj.clone()) {
        return Ok(Some(buf.data().map(|d| d.to_vec()).unwrap_or_default()));
    }
    let (buffer, offset, len) = if let Ok(arr) = JsTypedArray::from_object(obj.clone()) {
        (
            arr.buffer(ctx)?,
            arr.byte_offset(ctx)?,
            arr.byte_length(ctx)?,
        )
    } else if let Ok(view) = JsDataView::from_object(obj.clone()) {
        let len = view.byte_length(ctx)? as usize;
        (view.buffer(ctx)?, view.byte_offset(ctx)? as usize, len)
    } else {
        return Ok(None);
    };
    let Some(buffer) = buffer.as_object() else {
        return Ok(None);
    };
    let data = JsArrayBuffer::from_object(buffer.clone())?;
    let bytes = data
        .data()
        .map(|d| d.get(offset..offset + len).unwrap_or_default().to_vec());
    Ok(Some(bytes.unwrap_or_default()))
}

#[cfg(test)]
mod e98_tests {
    use std::rc::Rc;

    use starfish_net::{RouterLoader, Url};

    /// Console output of `js` (asserting no script errors).
    fn run(js: &str) -> String {
        let mut doc = starfish_html::parse(&format!("<script>{js}</script>"));
        let base = Url::parse("file:///x/index.html").unwrap();
        let loader = RouterLoader::new(); // E98-M4: serves `blob:` URLs
        let out = crate::run_scripts(&mut doc, &base, &loader, Rc::new(Vec::new()), 800.0);
        assert!(out.errors.is_empty(), "script errors: {:?}", out.errors);
        out.console
            .iter()
            .map(|m| m.text.clone())
            .collect::<Vec<_>>()
            .join("|")
    }

    #[test]
    fn blob_from_mixed_parts() {
        let js = "const u = new Uint8Array([0, 104, 105, 0]);\
                  const b = new Blob(['ab', u.subarray(1, 3), new Blob(['!']), new ArrayBuffer(2)], {type: 'Text/Plain'});\
                  console.log(b.size, b.type, b instanceof Blob, new Blob().size, new Blob([], {type: 'a\\u0001'}).type === '')";
        assert_eq!(run(js), "7 text/plain true 0 true");
    }

    // --- E98-M4 ---

    #[test]
    fn constructor_conversions() {
        let js = "const errs = [() => new Blob('x'), () => new Blob(null), () => new Blob({}),\
                    () => new Blob([], {endings: 'bad'}), () => new Blob([], 5)]\
                    .map(f => { try { f(); return 'ok'; } catch (e) { return e.name; } });\
                  const it = {[Symbol.iterator]: function* () { yield 'a'; yield 'b\\r\\nc\\rd'; yield 7; }};\
                  console.log(errs.join(), new Blob(it, {endings: 'native'}).size, new Blob(it).size,\
                    new Blob(['\\ud800']).size, Object.prototype.toString.call(new Blob()))";
        assert_eq!(
            run(js),
            "TypeError,TypeError,TypeError,TypeError,TypeError 7 8 3 [object Blob]"
        );
    }

    #[test]
    fn slice_and_read_methods() {
        let js = "const b = new Blob(['hello world'], {type: 'text/plain'});\
                  const t = b.slice(0, 5, 'X/Y');\
                  Promise.all([b.slice(-5).text(), t.arrayBuffer(), b.bytes(),\
                    new Blob([new Uint8Array([0xEF, 0xBB, 0xBF, 0x68, 0xFF])]).text()])\
                  .then(([a, buf, u8, bom]) => console.log(a, t.type, buf.byteLength,\
                    u8 instanceof Uint8Array, u8[4], bom, b.slice(3, 1).size,\
                    b.slice(NaN, Infinity).size, b.slice(-100, -6).size, b.slice().type === ''))";
        assert_eq!(run(js), "world x/y 5 true 111 h\u{FFFD} 0 11 5 true");
    }

    #[test]
    fn file_is_a_blob() {
        let js = "const f = new File(['ab'], 'n.txt', {type: 'Text/Plain', lastModified: 42.9});\
                  let e; try { new File(['a']); } catch (x) { e = x.name; }\
                  console.log(f instanceof Blob, f instanceof File, f.name, f.lastModified, f.size,\
                    f.type, f.webkitRelativePath === '', String(f), File.length, e,\
                    Object.prototype.toString.call(f.slice(1)), f.slice(1).size,\
                    new Blob([f, f]).size, typeof new File([], 'x').lastModified)";
        assert_eq!(
            run(js),
            "true true n.txt 42 2 text/plain true [object File] 2 TypeError [object Blob] 1 4 number"
        );
    }

    #[test]
    fn file_reader_events_and_results() {
        let js = "const r = new FileReader(); const log = [];\
                  for (const t of ['loadstart', 'progress', 'load', 'loadend']) r.addEventListener(t, (e) => log.push(t + r.readyState + e.loaded));\
                  r.readAsText(new Blob([new Uint8Array([0xFE, 0xFF, 0, 0x68])]));\
                  log.push('sync' + r.readyState);\
                  let busy; try { r.readAsText(new Blob()); } catch (e) { busy = e.name; }\
                  r.onloadend = () => {\
                    console.log(log.join(' '), r.result, busy, r.onload, FileReader.DONE);\
                    const out = [];\
                    const next = (kind, blob, ...a) => new Promise((ok) => { const q = new FileReader(); q.onload = () => ok(q.result); q[kind](blob, ...a); });\
                    const b = new Blob(['\\u03c3'], {type: 'text/plain;charset=utf-16le'});\
                    Promise.all([next('readAsDataURL', b), next('readAsDataURL', new Blob(['TEST'])),\
                      next('readAsBinaryString', b), next('readAsArrayBuffer', b), next('readAsText', b),\
                      next('readAsText', b, 'utf-8')])\
                    .then(([d1, d2, bin, buf, t16, t8]) => console.log(d1, d2, bin.length, bin.charCodeAt(0), buf.byteLength, t16.length, t8));\
                  };";
        assert_eq!(
            run(js),
            "sync1 loadstart10 progress14 load24 loadend24 h InvalidStateError null 2\
             |data:text/plain;charset=utf-16le;base64,z4M= data:application/octet-stream;base64,VEVTVA== 2 207 2 1 \u{3c3}"
        );
    }

    #[test]
    fn file_reader_abort() {
        let js = "const r = new FileReader(); const log = [];\
                  for (const t of ['loadstart', 'progress', 'load', 'abort', 'loadend']) r.addEventListener(t, () => log.push(t));\
                  r.abort(); log.push('idle' + r.readyState);\
                  r.readAsArrayBuffer(new Blob(['x']));\
                  r.onloadstart = () => { r.abort(); log.push(r.readyState + String(r.result));\
                    r.onloadstart = null; r.readAsText(new Blob(['y'])); };\
                  setTimeout(() => console.log(log.join(' '), r.result), 50);";
        assert_eq!(
            run(js),
            "idle0 loadstart abort loadend 2null loadstart progress load loadend y"
        );
    }

    #[test]
    fn blob_urls_fetch_xhr_revoke() {
        let js = "const u = URL.createObjectURL(new Blob(['hi'], {type: 'text/plain'}));\
                  fetch(u + '#f').then((r) => r.text()).then((t) => {\
                    const x = new XMLHttpRequest(); x.open('GET', u, false); x.send();\
                    URL.revokeObjectURL(u);\
                    return fetch(u).then(() => 'resolved', (e) => e.name).then((e) => console.log(\
                      /^blob:null\\/[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/.test(u),\
                      t, x.responseText, x.getResponseHeader('content-type'), e,\
                      URL.createObjectURL(new File([], 'f')) !== u));\
                  });\
                  try { URL.createObjectURL('x'); } catch (e) { console.log(e.name); }";
        assert_eq!(run(js), "TypeError|true hi hi text/plain TypeError true");
    }

    #[test]
    fn input_files_is_an_empty_file_list() {
        let js = "const i = document.createElement('input'); i.setAttribute('type', 'FILE');\
                  const l = i.files;\
                  console.log(l instanceof FileList, l.length, l.item(0), l === i.files,\
                    document.createElement('input').files, 'item' in l && !l.hasOwnProperty('item'));\
                  try { new FileList(); } catch (e) { console.log(e.name); }";
        assert_eq!(run(js), "true 0 null true null true|TypeError");
    }
}
