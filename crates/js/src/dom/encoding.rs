//! E98-M3: `TextEncoder` / `TextDecoder` (WHATWG Encoding §7, decoders from
//! `encoding_rs`) and `atob` / `btoa` (HTML §8.3, forgiving base64).

use std::cell::RefCell;

use boa_engine::builtins::typed_array::TypedArrayKind;
use boa_engine::class::{Class, ClassBuilder};
use boa_engine::object::builtins::{JsArrayBuffer, JsTypedArray, JsUint8Array};
use boa_engine::object::ObjectInitializer;
use boa_engine::property::Attribute;
use boa_engine::{
    js_string, string::CodePoint, Context, Finalize, JsData, JsNativeError, JsResult, JsString,
    JsSymbol, JsValue, NativeFunction, Trace,
};
use encoding_rs::{Decoder, DecoderResult, Encoding};

use super::{accessor, method, type_err};

/// Register `TextEncoder`, `TextDecoder`, `atob` and `btoa` on the global.
pub(crate) fn install(ctx: &mut Context) -> JsResult<()> {
    ctx.register_global_class::<TextEncoder>()?;
    ctx.register_global_class::<TextDecoder>()?;
    ctx.register_global_builtin_callable(js_string!("atob"), 1, NativeFunction::from_fn_ptr(atob))?;
    ctx.register_global_builtin_callable(js_string!("btoa"), 1, NativeFunction::from_fn_ptr(btoa))?;
    Ok(())
}

/// `Object.prototype.toString` names the interface.
fn to_string_tag(class: &mut ClassBuilder<'_>, name: &'static str) {
    class.property(
        JsSymbol::to_string_tag(),
        JsString::from(name),
        Attribute::CONFIGURABLE,
    );
}

// ---------------------------------------------------------------- TextEncoder

/// The `TextEncoder` JS class (always UTF-8; no state).
#[derive(Trace, Finalize, JsData)]
pub(crate) struct TextEncoder;

impl Class for TextEncoder {
    const NAME: &'static str = "TextEncoder";
    const LENGTH: usize = 0;

    fn data_constructor(_nt: &JsValue, _args: &[JsValue], _ctx: &mut Context) -> JsResult<Self> {
        Ok(TextEncoder)
    }

    fn init(class: &mut ClassBuilder<'_>) -> JsResult<()> {
        accessor(class, "encoding", encoder_encoding, None);
        method(class, "encode", 0, encode);
        method(class, "encodeInto", 2, encode_into);
        to_string_tag(class, "TextEncoder");
        Ok(())
    }
}

fn this_encoder(this: &JsValue) -> JsResult<()> {
    match this.as_object().map(|o| o.is::<TextEncoder>()) {
        Some(true) => Ok(()),
        _ => Err(type_err("not a TextEncoder")),
    }
}

fn encoder_encoding(this: &JsValue, _a: &[JsValue], _ctx: &mut Context) -> JsResult<JsValue> {
    this_encoder(this)?;
    Ok(js_string!("utf-8").into())
}

/// `encode(input = "")`: the input as a USVString (lone surrogates become
/// U+FFFD), UTF-8 encoded into a new `Uint8Array`.
fn encode(this: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    this_encoder(this)?;
    let s = match args.first() {
        Some(v) if !v.is_undefined() => v.to_string(ctx)?.to_std_string_lossy(),
        _ => String::new(),
    };
    Ok(JsUint8Array::from_iter(s.into_bytes(), ctx)?.into())
}

/// `encodeInto(source, destination)`: as many whole code points of `source`
/// as fit into the `Uint8Array`; returns `{read, written}` (UTF-16 code units
/// read, bytes written).
// shortcut: a destination over a `SharedArrayBuffer` throws a TypeError,
// support it when the engine gets SharedArrayBuffer-backed views in WPT.
fn encode_into(this: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    this_encoder(this)?;
    let source = args.first().cloned().unwrap_or_default().to_string(ctx)?;
    let not_u8 = || type_err("encodeInto: destination is not a Uint8Array");
    let dest = args
        .get(1)
        .and_then(JsValue::as_object)
        .and_then(|o| JsTypedArray::from_object(o.clone()).ok())
        .filter(|a| a.kind() == Some(TypedArrayKind::Uint8))
        .ok_or_else(not_u8)?;
    let (offset, len) = (dest.byte_offset(ctx)?, dest.byte_length(ctx)?);
    let buffer = dest.buffer(ctx)?.as_object().ok_or_else(not_u8)?;
    let buffer = JsArrayBuffer::from_object(buffer).map_err(|_| not_u8())?;
    let (mut read, mut written) = (0usize, 0usize);
    // A detached buffer has no data: nothing is read or written.
    if let Some(mut data) = buffer.data_mut() {
        let out = &mut data[offset..offset + len];
        for cp in source.code_points() {
            let (c, units) = match cp {
                CodePoint::Unicode(c) => (c, c.len_utf16()),
                CodePoint::UnpairedSurrogate(_) => ('\u{FFFD}', 1),
            };
            let n = c.len_utf8();
            if written + n > out.len() {
                break;
            }
            c.encode_utf8(&mut out[written..written + n]);
            read += units;
            written += n;
        }
    }
    let result = ObjectInitializer::new(ctx)
        .property(js_string!("read"), read as f64, Attribute::all())
        .property(js_string!("written"), written as f64, Attribute::all())
        .build();
    Ok(result.into())
}

// ---------------------------------------------------------------- TextDecoder

/// The `TextDecoder` JS class. `decoder` is the in-flight decoder between
/// `decode(…, {stream: true})` calls; `None` = start afresh.
#[derive(Trace, Finalize, JsData)]
pub(crate) struct TextDecoder {
    #[unsafe_ignore_trace]
    encoding: &'static Encoding,
    fatal: bool,
    ignore_bom: bool,
    #[unsafe_ignore_trace]
    decoder: RefCell<Option<Decoder>>,
}

/// A dictionary member as a boolean (`undefined` / `null` dictionary = all
/// defaults; any other non-object is a TypeError, WebIDL §3.2.17).
fn dict_bool(dict: Option<&JsValue>, key: &str, ctx: &mut Context) -> JsResult<bool> {
    match dict {
        None => Ok(false),
        Some(v) if v.is_null_or_undefined() => Ok(false),
        Some(v) => match v.as_object() {
            Some(o) => Ok(o.get(JsString::from(key), ctx)?.to_boolean()),
            None => Err(type_err("options is not a dictionary")),
        },
    }
}

impl Class for TextDecoder {
    const NAME: &'static str = "TextDecoder";
    const LENGTH: usize = 0;

    /// `new TextDecoder(label = "utf-8", {fatal, ignoreBOM})`: an unknown
    /// label or one for the "replacement" encoding is a RangeError.
    fn data_constructor(_nt: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<Self> {
        let label = match args.first() {
            Some(v) if !v.is_undefined() => v.to_string(ctx)?.to_std_string_lossy(),
            _ => "utf-8".to_string(),
        };
        let fatal = dict_bool(args.get(1), "fatal", ctx)?;
        let ignore_bom = dict_bool(args.get(1), "ignoreBOM", ctx)?;
        let encoding = Encoding::for_label_no_replacement(label.as_bytes()).ok_or_else(|| {
            JsNativeError::range().with_message(format!(
                "The encoding label provided ('{label}') is invalid."
            ))
        })?;
        Ok(TextDecoder {
            encoding,
            fatal,
            ignore_bom,
            decoder: RefCell::new(None),
        })
    }

    fn init(class: &mut ClassBuilder<'_>) -> JsResult<()> {
        accessor(class, "encoding", decoder_encoding, None);
        accessor(class, "fatal", decoder_fatal, None);
        accessor(class, "ignoreBOM", decoder_ignore_bom, None);
        method(class, "decode", 0, decode);
        to_string_tag(class, "TextDecoder");
        Ok(())
    }
}

fn this_decoder<T>(this: &JsValue, f: impl FnOnce(&TextDecoder) -> T) -> JsResult<T> {
    let obj = this
        .as_object()
        .ok_or_else(|| type_err("not a TextDecoder"))?;
    let d = obj
        .downcast_ref::<TextDecoder>()
        .ok_or_else(|| type_err("not a TextDecoder"))?;
    Ok(f(&d))
}

fn decoder_encoding(this: &JsValue, _a: &[JsValue], _ctx: &mut Context) -> JsResult<JsValue> {
    let name = this_decoder(this, |d| d.encoding.name().to_ascii_lowercase())?;
    Ok(JsString::from(name.as_str()).into())
}

fn decoder_fatal(this: &JsValue, _a: &[JsValue], _ctx: &mut Context) -> JsResult<JsValue> {
    Ok(this_decoder(this, |d| d.fatal)?.into())
}

fn decoder_ignore_bom(this: &JsValue, _a: &[JsValue], _ctx: &mut Context) -> JsResult<JsValue> {
    Ok(this_decoder(this, |d| d.ignore_bom)?.into())
}

/// `decode(input?, {stream})`: options are converted before the bytes are
/// read (a getter may detach the buffer). A non-streaming call flushes and
/// the next call starts a fresh decoder (BOM stripped again unless
/// `ignoreBOM`); `fatal` turns malformed input into a TypeError.
fn decode(this: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    this_decoder(this, |_| ())?;
    let stream = dict_bool(args.get(1), "stream", ctx)?;
    let bytes = match args.first() {
        None => Vec::new(),
        Some(v) if v.is_undefined() => Vec::new(),
        // `bytes_of` also takes blobs, which are not a BufferSource.
        Some(v) if super::blob::blob_data(v).is_some() => {
            return Err(type_err("decode: input is not a BufferSource"))
        }
        Some(v) => super::blob::bytes_of(v, ctx)?
            .ok_or_else(|| type_err("decode: input is not a BufferSource"))?,
    };
    let out = this_decoder(this, |d| {
        let mut slot = d.decoder.borrow_mut();
        let dec = slot.get_or_insert_with(|| {
            if d.ignore_bom {
                d.encoding.new_decoder_without_bom_handling()
            } else {
                d.encoding.new_decoder_with_bom_removal()
            }
        });
        let out = run_decoder(dec, &bytes, !stream, d.fatal);
        if !stream {
            *slot = None;
        }
        out
    })?;
    match out {
        Some(s) => Ok(JsString::from(s.as_str()).into()),
        None => Err(type_err("The encoded data was not valid.")),
    }
}

/// Decode `bytes` (`last` = end of stream); `None` when `fatal` and the
/// input is malformed.
fn run_decoder(dec: &mut Decoder, bytes: &[u8], last: bool, fatal: bool) -> Option<String> {
    if fatal {
        let cap = dec.max_utf8_buffer_length_without_replacement(bytes.len())?;
        let mut out = String::with_capacity(cap);
        let (r, _) = dec.decode_to_string_without_replacement(bytes, &mut out, last);
        // The capacity is the decoder's worst case, so `OutputFull` can't occur.
        matches!(r, DecoderResult::InputEmpty).then_some(out)
    } else {
        let mut out = String::with_capacity(dec.max_utf8_buffer_length(bytes.len())?);
        let _ = dec.decode_to_string(bytes, &mut out, last);
        Some(out)
    }
}

// ---------------------------------------------------------------- atob / btoa

const B64: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

fn invalid_char(ctx: &mut Context, msg: &str) -> boa_engine::JsError {
    super::interfaces::dom_err(ctx, "InvalidCharacterError", msg)
}

/// `btoa(data)`: base64 of the string's code units, each of which must be
/// at most U+00FF.
fn btoa(_this: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let s = args.first().cloned().unwrap_or_default().to_string(ctx)?;
    let Some(bytes) = s
        .iter()
        .map(|u| u8::try_from(u).ok())
        .collect::<Option<Vec<u8>>>()
    else {
        return Err(invalid_char(
            ctx,
            "The string to be encoded contains characters outside of the Latin1 range.",
        ));
    };
    Ok(JsString::from(base64_encode(&bytes).as_str()).into())
}

/// `atob(data)`: forgiving-base64 decode; each byte becomes a code unit.
fn atob(_this: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let s = args.first().cloned().unwrap_or_default().to_string(ctx)?;
    match forgiving_base64_decode(&s.to_vec()) {
        Some(bytes) => {
            let units: Vec<u16> = bytes.into_iter().map(u16::from).collect();
            Ok(JsString::from(units.as_slice()).into())
        }
        None => Err(invalid_char(
            ctx,
            "The string to be decoded is not correctly encoded.",
        )),
    }
}

fn base64_encode(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b = [
            chunk[0],
            *chunk.get(1).unwrap_or(&0),
            *chunk.get(2).unwrap_or(&0),
        ];
        let n = (u32::from(b[0]) << 16) | (u32::from(b[1]) << 8) | u32::from(b[2]);
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(B64[(n >> (18 - 6 * i) & 63) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

/// Infra "forgiving-base64 decode" over UTF-16 code units; `None` = failure.
fn forgiving_base64_decode(units: &[u16]) -> Option<Vec<u8>> {
    // Strip ASCII whitespace (TAB, LF, FF, CR, SPACE).
    let mut data: Vec<u16> = units
        .iter()
        .copied()
        .filter(|u| !matches!(u, 0x09 | 0x0A | 0x0C | 0x0D | 0x20))
        .collect();
    if data.len().is_multiple_of(4) {
        for _ in 0..2 {
            if data.last() == Some(&u16::from(b'=')) {
                data.pop();
            }
        }
    }
    if data.len() % 4 == 1 {
        return None;
    }
    let mut out = Vec::with_capacity(data.len() * 3 / 4);
    let (mut buf, mut bits) = (0u32, 0u32);
    for u in data {
        let v = B64.iter().position(|&c| u16::from(c) == u)? as u32;
        buf = (buf << 6) | v;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((buf >> bits) as u8);
            buf &= (1 << bits) - 1;
        }
    }
    Some(out)
}

#[cfg(test)]
mod e98_tests {
    use std::rc::Rc;

    use starfish_net::{LocalLoader, Url};

    use super::{base64_encode, forgiving_base64_decode};

    /// Console output of `js` (asserting no script errors).
    fn run(js: &str) -> String {
        let mut doc = starfish_html::parse(&format!("<script>{js}</script>"));
        let base = Url::parse("file:///x/index.html").unwrap();
        let out = crate::run_scripts(&mut doc, &base, &LocalLoader, Rc::new(Vec::new()), 800.0);
        assert!(out.errors.is_empty(), "script errors: {:?}", out.errors);
        out.console
            .iter()
            .map(|m| m.text.clone())
            .collect::<Vec<_>>()
            .join("|")
    }

    fn units(s: &str) -> Vec<u16> {
        s.encode_utf16().collect()
    }

    #[test]
    fn base64_round_trip_and_forgiving_rules() {
        assert_eq!(base64_encode(b""), "");
        assert_eq!(base64_encode(b"f"), "Zg==");
        assert_eq!(base64_encode(b"fo"), "Zm8=");
        assert_eq!(base64_encode(b"foobar"), "Zm9vYmFy");
        assert_eq!(
            forgiving_base64_decode(&units(" Zm9v\nYmE= ")),
            Some(b"fooba".to_vec())
        );
        assert_eq!(forgiving_base64_decode(&units("Zg")), Some(b"f".to_vec()));
        assert_eq!(forgiving_base64_decode(&units("Zg==")), Some(b"f".to_vec()));
        assert_eq!(forgiving_base64_decode(&units("Zg=")), None);
        assert_eq!(forgiving_base64_decode(&units("Zm9vY")), None);
        assert_eq!(forgiving_base64_decode(&units("Z===")), None);
        assert_eq!(forgiving_base64_decode(&units("Zm9v=Zg")), None);
    }

    #[test]
    fn atob_btoa_globals() {
        let js = "let e1, e2; try { btoa('\\u0100'); } catch (e) { e1 = e; }\
                  try { atob('a'); } catch (e) { e2 = e; }\
                  console.log(btoa('\\xff\\x00a'), atob('/wBh').charCodeAt(0), atob(' YQ== '),\
                  e1 instanceof DOMException, e1.name, e2.name)";
        assert_eq!(
            run(js),
            "/wBh 255 a true InvalidCharacterError InvalidCharacterError"
        );
    }

    #[test]
    fn text_encoder_encode_and_encode_into() {
        let js = "const t = new TextEncoder();\
                  const u = t.encode('a\\u00e9\\ud83d\\ude00\\ud800');\
                  const d = new Uint8Array(6);\
                  const r = t.encodeInto('a\\ud83d\\ude00b', d);\
                  let err; try { t.encodeInto('x', new Uint16Array(2)); } catch (e) { err = e.name; }\
                  console.log(t.encoding, u.length, Array.from(u).join(','), r.read, r.written, d[5], err, Object.prototype.toString.call(t))";
        assert_eq!(
            run(js),
            "utf-8 10 97,195,169,240,159,152,128,239,191,189 4 6 98 TypeError [object TextEncoder]"
        );
    }

    #[test]
    fn text_decoder_labels_bom_stream_fatal() {
        let js = "const d = new TextDecoder();\
                  const s1 = d.decode(new Uint8Array([0xEF, 0xBB, 0xBF, 0x41, 0xE2]), {stream: true});\
                  const s2 = d.decode(new Uint8Array([0x82, 0xAC]));\
                  const keep = new TextDecoder('utf-8', {ignoreBOM: true}).decode(new Uint8Array([0xEF, 0xBB, 0xBF])).length;\
                  const le = new TextDecoder('utf-16le').decode(new Uint8Array([0xFF, 0xFE, 0x41, 0x00]));\
                  const latin = new TextDecoder(' Latin1 ');\
                  const flush = d.decode(new Uint8Array([0xC9]), {stream: true}) + d.decode();\
                  let e1, e2, e3;\
                  try { new TextDecoder('utf-8', {fatal: true}).decode(new Uint8Array([0xFF])); } catch (e) { e1 = e.name; }\
                  try { new TextDecoder('bogus'); } catch (e) { e2 = e.name; }\
                  try { new TextDecoder('iso-2022-kr'); } catch (e) { e3 = e.name; }\
                  console.log(s1, s2 === '\\u20ac', keep, le, latin.encoding, latin.fatal, latin.ignoreBOM,\
                  flush === '\\ufffd', e1, e2, e3, new TextDecoder('euc-kr').decode(new Uint8Array([0xB0, 0xA1])) === '\\uac00')";
        assert_eq!(
            run(js),
            "A true 1 A windows-1252 false false true TypeError RangeError RangeError true"
        );
    }
}
