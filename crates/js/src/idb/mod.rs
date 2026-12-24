//! E106-M2: IndexedDB. `idb.js` is the API and keeps the databases of a page
//! in memory; the natives here keep each database in a file, so a page opened
//! again finds what it wrote: `origin()` (the document's, or null when it has
//! none), `load(origin, name)` (the value saved, or null), `save(origin, name,
//! value)` (a structured clone of `value`, written in the binary form below),
//! `remove(origin, name)` and `names(origin)`; and `clone(value)`
//! (the structured clone, as `postMessage`'s) and `afterMicrotasks(f)` (run
//! `f` once the microtasks of this task have run: a transaction is active
//! until then).

use std::path::PathBuf;

use boa_engine::object::builtins::JsArray;
use boa_engine::object::ObjectInitializer;
use boa_engine::{js_string, Context, JsResult, JsString, JsValue, NativeFunction, Source};

use boa_engine::builtins::typed_array::TypedArrayKind;

use crate::dom::{type_err, DomState};
use crate::worker::clone::{self, Cloned};

const SHIM: &str = include_str!("idb.js");

/// Evaluate `idb.js` with its natives. Runs after the interface objects exist
/// (it extends `EventTarget`, throws `DOMException`s).
pub(crate) fn install(ctx: &mut Context) {
    if let Err(e) = try_install(ctx) {
        debug_assert!(false, "idb shim failed: {e}");
    }
}

fn try_install(ctx: &mut Context) -> JsResult<()> {
    let shim = ctx.eval(Source::from_bytes(SHIM))?;
    let shim = shim.as_callable().ok_or_else(|| type_err("idb shim is not a function"))?;
    let native = ObjectInitializer::new(ctx)
        .function(NativeFunction::from_fn_ptr(origin), js_string!("origin"), 0)
        .function(NativeFunction::from_fn_ptr(load), js_string!("load"), 1)
        .function(NativeFunction::from_fn_ptr(save), js_string!("save"), 2)
        .function(NativeFunction::from_fn_ptr(remove), js_string!("remove"), 1)
        .function(NativeFunction::from_fn_ptr(names), js_string!("names"), 0)
        .function(NativeFunction::from_fn_ptr(clone), js_string!("clone"), 1)
        .function(NativeFunction::from_fn_ptr(after_microtasks), js_string!("afterMicrotasks"), 1)
        .build();
    shim.call(&JsValue::undefined(), &[native.into()], ctx)?;
    Ok(())
}

/// Where the databases live: `STARFISH_DATA_DIR`, else
/// `$XDG_DATA_HOME/starfish`, else `~/.local/share/starfish`; `idb/` in it.
fn data_dir() -> Option<PathBuf> {
    #[cfg(test)]
    if let Some(dir) = tests::DIR.with(|d| d.borrow().clone()) {
        return Some(dir);
    }
    let var = |k| std::env::var_os(k).filter(|v| !v.is_empty()).map(PathBuf::from);
    let base = var("STARFISH_DATA_DIR")
        .or_else(|| var("XDG_DATA_HOME").map(|d| d.join("starfish")))
        .or_else(|| var("HOME").map(|h| h.join(".local/share/starfish")))?;
    Some(base.join("idb"))
}

/// A name as a file name: its UTF-8 bytes in hex, so any name is safe.
fn hex(s: &str) -> String {
    s.bytes().map(|b| format!("{b:02x}")).collect()
}

fn from_hex(s: &str) -> Option<String> {
    let bytes = (0..s.len()).step_by(2).map(|i| u8::from_str_radix(s.get(i..i + 2)?, 16).ok());
    String::from_utf8(bytes.collect::<Option<Vec<u8>>>()?).ok()
}

fn str_arg(args: &[JsValue], i: usize, ctx: &mut Context) -> JsResult<String> {
    Ok(args.get(i).cloned().unwrap_or_default().to_string(ctx)?.to_std_string_escaped())
}

fn dir_of(origin: &str) -> Option<PathBuf> {
    Some(data_dir()?.join(hex(origin)))
}

fn clone(_t: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let cloned = crate::worker::clone::write_stored(&args.first().cloned().unwrap_or_default(), ctx)?;
    crate::worker::clone::read(&cloned, ctx)
}

fn after_microtasks(_t: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let f = args.first().and_then(JsValue::as_object).filter(|f| f.is_callable());
    let f = f.ok_or_else(|| type_err("afterMicrotasks needs a function"))?;
    if let Some(state) = ctx.realm().host_defined().get::<DomState>() {
        state.after_microtasks.borrow_mut().push(f);
    }
    Ok(JsValue::undefined())
}

/// The origin whose databases the document has (`None`: opaque). Asked by each
/// native: scripts have no say in it.
fn own(ctx: &Context) -> Option<String> {
    let client = crate::frames::client(ctx);
    if client.origin.scheme() == "file" {
        return Some("file://".into());
    }
    Some(client.serialized()).filter(|o| o != "null")
}

/// `origin()`: is there one?
fn origin(_t: &JsValue, _args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    Ok(own(ctx).is_some().into())
}

/// The file of a database: magic, then its value (`put`).
const MAGIC: &[u8] = b"SFIDB1\n";
const EXT: &str = ".idb";

fn load(_t: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let (origin, name) = (own(ctx).unwrap_or_default(), str_arg(args, 0, ctx)?);
    let bytes = dir_of(&origin).and_then(|d| std::fs::read(d.join(hex(&name) + EXT)).ok());
    // An unreadable file is no database.
    let Some(value) = bytes.as_deref().and_then(|b| take(&mut b.strip_prefix(MAGIC)?)) else {
        return Ok(JsValue::null());
    };
    clone::read(&value, ctx)
}

/// `save(…)`: written to a temporary file first, so a crash leaves the old one.
// shortcut: the whole database is written at each commit that changed it;
// write per store (or a log) when pages keep databases of many megabytes.
fn save(_t: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let (origin, name) = (own(ctx).unwrap_or_default(), str_arg(args, 0, ctx)?);
    let value = clone::write(&args.get(1).cloned().unwrap_or_default(), ctx)?;
    let Some(dir) = dir_of(&origin) else { return Ok(false.into()) };
    let mut bytes = MAGIC.to_vec();
    put(&value, &mut bytes);
    let file = dir.join(hex(&name) + EXT);
    let tmp = dir.join(hex(&name) + ".tmp");
    let done = std::fs::create_dir_all(&dir)
        .and_then(|()| std::fs::write(&tmp, bytes))
        .and_then(|()| std::fs::rename(&tmp, &file));
    Ok(done.is_ok().into())
}

const KINDS: [TypedArrayKind; 12] = [
    TypedArrayKind::Int8,
    TypedArrayKind::Uint8,
    TypedArrayKind::Uint8Clamped,
    TypedArrayKind::Int16,
    TypedArrayKind::Uint16,
    TypedArrayKind::Int32,
    TypedArrayKind::Uint32,
    TypedArrayKind::BigInt64,
    TypedArrayKind::BigUint64,
    TypedArrayKind::Float16,
    TypedArrayKind::Float32,
    TypedArrayKind::Float64,
];

fn put_len(n: usize, out: &mut Vec<u8>) {
    out.extend_from_slice(&(n as u64).to_le_bytes());
}
fn put_bytes(b: &[u8], out: &mut Vec<u8>) {
    put_len(b.len(), out);
    out.extend_from_slice(b);
}
fn put_u16s(s: &[u16], out: &mut Vec<u8>) {
    put_len(s.len(), out);
    s.iter().for_each(|u| out.extend_from_slice(&u.to_le_bytes()));
}

/// A serialized value as bytes: a tag, then its parts (lengths as u64 LE).
fn put(c: &Cloned, out: &mut Vec<u8>) {
    let pairs = |props: &[(Vec<u16>, Cloned)], out: &mut Vec<u8>| {
        put_len(props.len(), out);
        props.iter().for_each(|(k, v)| {
            put_u16s(k, out);
            put(v, out);
        });
    };
    match c {
        Cloned::Undefined => out.push(0),
        Cloned::Null => out.push(1),
        Cloned::Bool(b) => out.extend([2, u8::from(*b)]),
        Cloned::Number(n) => {
            out.push(3);
            out.extend_from_slice(&n.to_le_bytes());
        }
        Cloned::BigInt(s) => {
            out.push(4);
            put_bytes(s.as_bytes(), out);
        }
        Cloned::String(s) => {
            out.push(5);
            put_u16s(s, out);
        }
        Cloned::Ref(i) => {
            out.push(6);
            put_len(*i, out);
        }
        Cloned::Array(len, props) => {
            out.push(7);
            out.extend_from_slice(&len.to_le_bytes());
            pairs(props, out);
        }
        Cloned::Object(props) => {
            out.push(8);
            pairs(props, out);
        }
        Cloned::Date(t) => {
            out.push(9);
            out.extend_from_slice(&t.to_le_bytes());
        }
        Cloned::RegExp(source, flags) => {
            out.push(10);
            put_bytes(source.as_bytes(), out);
            put_bytes(flags.as_bytes(), out);
        }
        Cloned::Map(entries) => {
            out.push(11);
            put_len(entries.len(), out);
            entries.iter().for_each(|(k, v)| {
                put(k, out);
                put(v, out);
            });
        }
        Cloned::Set(items) => {
            out.push(12);
            put_len(items.len(), out);
            items.iter().for_each(|v| put(v, out));
        }
        Cloned::ArrayBuffer(b) => {
            out.push(13);
            put_bytes(b, out);
        }
        Cloned::View { kind, buffer, offset, len } => {
            out.push(14);
            out.push(kind.and_then(|k| KINDS.iter().position(|x| *x == k)).map_or(0, |i| i as u8 + 1));
            put(buffer, out);
            put_len(*offset, out);
            put_len(*len, out);
        }
        Cloned::Blob(bytes, mime) => {
            out.push(15);
            put_bytes(bytes, out);
            put_bytes(mime.as_bytes(), out);
        }
        Cloned::Error(name, message) => {
            out.push(16);
            put_bytes(name.as_bytes(), out);
            put_bytes(message.as_bytes(), out);
        }
        #[cfg(feature = "wasm")]
        Cloned::Module(_) => out.push(0), // `write_stored` lets none come here
        Cloned::Wrapper(v) => {
            out.push(17);
            put(v, out);
        }
        // E149-M7
        #[cfg(feature = "canvas")]
        Cloned::Bitmap(b) => {
            let (size, [w, h], data) = b.parts();
            out.push(18);
            size.iter().for_each(|v| out.extend_from_slice(&v.to_le_bytes()));
            put_len(w as usize, out);
            put_len(h as usize, out);
            put_bytes(data, out);
        }
        #[cfg(feature = "canvas")]
        Cloned::ImageData(width, data) => {
            out.push(19);
            out.extend_from_slice(&width.to_le_bytes());
            put(data, out);
        }
    }
}

/// `put`'s inverse; `None` for bytes it did not write.
fn take(b: &mut &[u8]) -> Option<Cloned> {
    fn n<const N: usize>(b: &mut &[u8]) -> Option<[u8; N]> {
        let (head, rest) = b.split_at_checked(N)?;
        *b = rest;
        head.try_into().ok()
    }
    fn len(b: &mut &[u8]) -> Option<usize> {
        usize::try_from(u64::from_le_bytes(n::<8>(b)?)).ok()
    }
    fn bytes(b: &mut &[u8]) -> Option<Vec<u8>> {
        let l = len(b)?;
        let (head, rest) = b.split_at_checked(l)?;
        *b = rest;
        Some(head.to_vec())
    }
    fn text(b: &mut &[u8]) -> Option<String> {
        String::from_utf8(bytes(b)?).ok()
    }
    fn u16s(b: &mut &[u8]) -> Option<Vec<u16>> {
        let l = len(b)?;
        (0..l).map(|_| Some(u16::from_le_bytes(n::<2>(b)?))).collect()
    }
    fn pairs(b: &mut &[u8]) -> Option<Vec<(Vec<u16>, Cloned)>> {
        let l = len(b)?;
        (0..l).map(|_| Some((u16s(b)?, take(b)?))).collect()
    }
    let [tag] = n::<1>(b)?;
    Some(match tag {
        0 => Cloned::Undefined,
        1 => Cloned::Null,
        2 => Cloned::Bool(n::<1>(b)?[0] != 0),
        3 => Cloned::Number(f64::from_le_bytes(n::<8>(b)?)),
        4 => Cloned::BigInt(text(b)?),
        5 => Cloned::String(u16s(b)?),
        6 => Cloned::Ref(len(b)?),
        7 => Cloned::Array(u64::from_le_bytes(n::<8>(b)?), pairs(b)?),
        8 => Cloned::Object(pairs(b)?),
        9 => Cloned::Date(f64::from_le_bytes(n::<8>(b)?)),
        10 => Cloned::RegExp(text(b)?, text(b)?),
        11 => {
            let l = len(b)?;
            Cloned::Map((0..l).map(|_| Some((take(b)?, take(b)?))).collect::<Option<_>>()?)
        }
        12 => {
            let l = len(b)?;
            Cloned::Set((0..l).map(|_| take(b)).collect::<Option<_>>()?)
        }
        13 => Cloned::ArrayBuffer(bytes(b)?),
        14 => {
            let k = n::<1>(b)?[0];
            let kind = if k == 0 { None } else { Some(*KINDS.get(usize::from(k) - 1)?) };
            Cloned::View { kind, buffer: Box::new(take(b)?), offset: len(b)?, len: len(b)? }
        }
        15 => Cloned::Blob(bytes(b)?, text(b)?),
        16 => Cloned::Error(text(b)?, text(b)?),
        17 => Cloned::Wrapper(Box::new(take(b)?)),
        #[cfg(feature = "canvas")]
        18 => {
            let size = [f64::from_le_bytes(n::<8>(b)?), f64::from_le_bytes(n::<8>(b)?)];
            let of = [u32::try_from(len(b)?).ok()?, u32::try_from(len(b)?).ok()?];
            Cloned::Bitmap(crate::dom::canvas::BitmapData::of(size, of, bytes(b)?)?)
        }
        #[cfg(feature = "canvas")]
        19 => Cloned::ImageData(f64::from_le_bytes(n::<8>(b)?), Box::new(take(b)?)),
        _ => return None,
    })
}

fn remove(_t: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let (origin, name) = (own(ctx).unwrap_or_default(), str_arg(args, 0, ctx)?);
    if let Some(d) = dir_of(&origin) {
        let _ = std::fs::remove_file(d.join(hex(&name) + EXT));
    }
    Ok(JsValue::undefined())
}

fn names(_t: &JsValue, _args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let origin = own(ctx).unwrap_or_default();
    let mut out: Vec<String> = dir_of(&origin)
        .and_then(|d| std::fs::read_dir(d).ok())
        .into_iter()
        .flatten()
        .filter_map(|e| from_hex(e.ok()?.file_name().to_str()?.strip_suffix(EXT)?))
        .collect();
    out.sort();
    let values = out.into_iter().map(|n| JsValue::from(JsString::from(n)));
    Ok(JsArray::from_iter(values, ctx).into())
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::path::PathBuf;
    use std::rc::Rc;

    use starfish_net::{RouterLoader, Url};

    thread_local!(pub(super) static DIR: RefCell<Option<PathBuf>> = const { RefCell::new(None) });

    /// Console lines of `js` run as a fresh page `http://page.test/`.
    fn run(js: &str) -> Vec<String> {
        let mut doc = starfish_html::parse(&format!("<body><script>{js}</script>"));
        let base = Url::parse("http://page.test/").unwrap();
        let out = crate::run_scripts(&mut doc, &base, &RouterLoader::new(), Rc::new(Vec::new()), 800.0);
        assert!(out.errors.is_empty(), "script errors: {:?}", out.errors);
        out.console.iter().map(|m| m.text.clone()).collect()
    }

    #[test]
    fn a_page_without_an_origin_has_no_databases() {
        let js = "Symbol.for = () => 'forged'; window.forged = 'http://page.test';\
            try { indexedDB.open('db'); } catch (e) { console.log(e.name); }";
        let mut doc = starfish_html::parse(&format!("<body><script>{js}</script>"));
        let base = Url::parse("data:text/html,x").unwrap();
        let (net, media) = (RouterLoader::new(), Rc::new(Vec::new()));
        let out = crate::run_scripts(&mut doc, &base, &net, media, 800.0);
        assert_eq!(out.console[0].text, "SecurityError");
    }

    #[test]
    fn a_database_outlives_its_page() {
        let dir = std::env::temp_dir().join(format!("starfish-idb-test-{}", std::process::id()));
        DIR.with(|d| *d.borrow_mut() = Some(dir.clone()));
        let write = "const r = indexedDB.open('db', 1);\
            r.onupgradeneeded = () => r.result.createObjectStore('s').put({ when: new Date(7), tags: new Set(['a']) }, 'k');\
            r.onsuccess = () => console.log('written', r.result.version);";
        assert_eq!(run(write), ["written 1"]);
        let read = "const r = indexedDB.open('db');\
            r.onupgradeneeded = () => console.log('upgraded: lost');\
            r.onsuccess = () => {\
              const g = r.result.transaction('s').objectStore('s').get('k');\
              g.onsuccess = () => console.log(r.result.version, g.result.when.getTime(), g.result.tags.has('a'));\
            };";
        assert_eq!(run(read), ["1 7 true"]);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn names_are_hex_both_ways() {
        assert_eq!(super::hex("a/ é"), "612f20c3a9");
        assert_eq!(super::from_hex("612f20c3a9").as_deref(), Some("a/ é"));
        assert_eq!(super::from_hex("6"), None);
    }

    #[test]
    fn values_round_trip_through_bytes() {
        use super::Cloned;
        let s = |t: &str| t.encode_utf16().collect::<Vec<u16>>();
        let value = Cloned::Array(
            3,
            vec![
                (s("0"), Cloned::Number(f64::INFINITY)),
                (s("2"), Cloned::View { kind: Some(super::KINDS[1]), buffer: Box::new(Cloned::ArrayBuffer(vec![1, 2])), offset: 0, len: 2 }),
                (s("id"), Cloned::Map(vec![(Cloned::String(vec![0xD800]), Cloned::Ref(0))])),
            ],
        );
        let mut bytes = Vec::new();
        super::put(&value, &mut bytes);
        assert_eq!(super::take(&mut bytes.as_slice()), Some(value));
        assert_eq!(super::take(&mut &bytes[..bytes.len() - 1]), None);
        #[cfg(feature = "canvas")]
        {
            let of = |n| crate::dom::canvas::BitmapData::of([3.0, 1.0], [2, 1], vec![7; n]);
            assert!(of(7).is_none());
            let mut bytes = Vec::new();
            super::put(&Cloned::Bitmap(of(8).unwrap()), &mut bytes);
            let Some(Cloned::Bitmap(b)) = super::take(&mut bytes.as_slice()) else { panic!() };
            assert_eq!(b.parts(), ([3.0, 1.0], [2, 1], &[7; 8][..]));
            let image = Cloned::ImageData(1.0, Box::new(Cloned::ArrayBuffer(vec![7; 4])));
            let mut bytes = Vec::new();
            super::put(&image, &mut bytes);
            assert_eq!(super::take(&mut bytes.as_slice()), Some(image));
        }
    }
}
