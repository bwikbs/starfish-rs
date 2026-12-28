//! starfish: base64 and hex of `Uint8Array`, which Boa does not have (E176).
//!
//! More information:
//!  - [ECMAScript reference][spec]
//!
//! [spec]: https://tc39.es/ecma262/#sec-uint8array.prototype.tobase64

use std::sync::atomic::Ordering;

use super::{BuiltinTypedArray, TypedArray, TypedArrayKind, Uint8Array};
use crate::{
    Context, JsArgs, JsObject, JsResult, JsString, JsValue,
    builtins::{
        BuiltInConstructor,
        array_buffer::utils::{BytesConstPtr, memcpy},
        options::get_options_object,
        string::String as JsStringObject,
    },
    js_error, js_string,
};

#[derive(Clone, Copy, PartialEq)]
enum LastChunk {
    Loose,
    Strict,
    StopBeforePartial,
}

/// What came of a string: how much of it was read, the bytes, and what was wrong with the rest.
struct Decoded {
    read: usize,
    bytes: Vec<u8>,
    error: Option<&'static str>,
}

const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
const URL_ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";

fn encode_base64(bytes: &[u8], url: bool, omit_padding: bool) -> Vec<u8> {
    let alphabet = if url { URL_ALPHABET } else { ALPHABET };
    let mut out = Vec::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let bits =
            chunk.iter().fold(0, |bits, b| bits << 8 | usize::from(*b)) << (8 * (3 - chunk.len()));
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(alphabet[bits >> (18 - 6 * i) & 63]);
            } else if !omit_padding {
                out.push(b'=');
            }
        }
    }
    out
}

/// `FromBase64 ( string, alphabet, lastChunkHandling [ , maxLength ] )`
fn decode_base64(string: &[u16], url: bool, last_chunk: LastChunk, max: usize) -> Decoded {
    let digit = |unit: u16| {
        let digit = match u8::try_from(unit).ok()? {
            c @ b'A'..=b'Z' => c - b'A',
            c @ b'a'..=b'z' => c - b'a' + 26,
            c @ b'0'..=b'9' => c - b'0' + 52,
            b'+' if !url => 62,
            b'/' if !url => 63,
            b'-' if url => 62,
            b'_' if url => 63,
            _ => return None,
        };
        Some(u32::from(digit))
    };
    let skip = |mut index: usize| {
        while matches!(string.get(index), Some(0x09 | 0x0A | 0x0C | 0x0D | 0x20)) {
            index += 1;
        }
        index
    };

    let mut out = Decoded {
        read: 0,
        bytes: Vec::new(),
        error: None,
    };
    if max == 0 {
        return out;
    }
    // The digits of the chunk that is not yet full, and how many they are.
    let (mut bits, mut count) = (0, 0);
    let mut index = 0;
    // The chunk at the end: two or three digits, for one or two bytes.
    let finish = |out: &mut Decoded, bits: u32, count: usize| {
        let extra = if count == 2 { 4 } else { 2 };
        if last_chunk == LastChunk::Strict && bits & ((1 << extra) - 1) != 0 {
            out.error = Some("the last chunk of base64 has extra bits");
            return;
        }
        let bytes = (bits >> extra).to_be_bytes();
        out.bytes.extend_from_slice(&bytes[5 - count..]);
        out.read = string.len();
    };
    loop {
        index = skip(index);
        let Some(&unit) = string.get(index) else {
            match (count, last_chunk) {
                (0, _) => out.read = string.len(),
                (_, LastChunk::StopBeforePartial) => {}
                (2 | 3, LastChunk::Loose) => finish(&mut out, bits, count),
                _ => out.error = Some("the last chunk of base64 is not complete"),
            }
            return out;
        };
        index += 1;

        if unit == u16::from(b'=') {
            if count < 2 {
                out.error = Some("padding in the wrong place of base64");
                return out;
            }
            index = skip(index);
            if count == 2 {
                match string.get(index) {
                    None if last_chunk == LastChunk::StopBeforePartial => return out,
                    Some(&unit) if unit == u16::from(b'=') => index = skip(index + 1),
                    _ => {
                        out.error = Some("the padding of base64 is not complete");
                        return out;
                    }
                }
            }
            if index < string.len() {
                out.error = Some("characters after the padding of base64");
            } else {
                finish(&mut out, bits, count);
            }
            return out;
        }

        let Some(digit) = digit(unit) else {
            out.error = Some("a character that is not base64");
            return out;
        };
        let remaining = max - out.bytes.len();
        if (remaining, count) == (1, 2) || (remaining, count) == (2, 3) {
            return out;
        }
        bits = bits << 6 | digit;
        count += 1;
        if count == 4 {
            out.bytes.extend_from_slice(&bits.to_be_bytes()[1..]);
            (bits, count) = (0, 0);
            out.read = index;
            if out.bytes.len() == max {
                return out;
            }
        }
    }
}

/// `FromHex ( string [ , maxLength ] )`
fn decode_hex(string: &[u16], max: usize) -> Decoded {
    let mut out = Decoded {
        read: 0,
        bytes: Vec::new(),
        error: None,
    };
    if string.len() % 2 != 0 {
        out.error = Some("a string of hex has an even length");
        return out;
    }
    let digit = |unit: u16| char::from_u32(unit.into()).and_then(|c| c.to_digit(16));
    for pair in string.chunks(2).take(max) {
        let (Some(high), Some(low)) = (digit(pair[0]), digit(pair[1])) else {
            out.error = Some("a character that is not hex");
            return out;
        };
        out.bytes.push((high << 4 | low) as u8);
        out.read += 2;
    }
    out
}

/// The option `name`: the place in `values` of a string that is not converted, or the first.
fn option(
    options: &JsObject,
    name: JsString,
    values: &[&str],
    context: &mut Context,
) -> JsResult<usize> {
    let value = options.get(name, context)?;
    if value.is_undefined() {
        return Ok(0);
    }
    value
        .as_string()
        .and_then(|value| values.iter().position(|v| value == *v))
        .ok_or_else(|| js_error!(TypeError: "expected one of: {}", values.join(", ")))
}

fn string_argument(args: &[JsValue]) -> JsResult<Vec<u16>> {
    let string = args.get_or_undefined(0).as_string();
    Ok(string
        .ok_or_else(|| js_error!(TypeError: "expected a string"))?
        .to_vec())
}

fn decode_options(args: &[JsValue], context: &mut Context) -> JsResult<(bool, LastChunk)> {
    let options = get_options_object(args.get_or_undefined(1))?;
    let url = option(
        &options,
        js_string!("alphabet"),
        &["base64", "base64url"],
        context,
    )? == 1;
    let values = ["loose", "strict", "stop-before-partial"];
    let last_chunk = match option(&options, js_string!("lastChunkHandling"), &values, context)? {
        0 => LastChunk::Loose,
        1 => LastChunk::Strict,
        _ => LastChunk::StopBeforePartial,
    };
    Ok((url, last_chunk))
}

/// `ValidateUint8Array ( ta )`
fn validate(this: &JsValue) -> JsResult<()> {
    let object = this.as_object();
    let array = object.as_ref().and_then(|o| o.downcast_ref::<TypedArray>());
    if array.is_some_and(|array| array.kind() == TypedArrayKind::Uint8) {
        return Ok(());
    }
    Err(js_error!(TypeError: "`this` is not a Uint8Array"))
}

/// `GetUint8ArrayBytes ( ta )`
fn bytes(this: &JsValue) -> JsResult<Vec<u8>> {
    let (array, len) = TypedArray::validate(this, Ordering::SeqCst)?;
    let array = array.borrow();
    let array = array.data();
    let start = array.byte_offset() as usize;
    let end = start + array.array_length(len) as usize;
    let buffer = array.viewed_array_buffer().as_buffer();
    let bytes = buffer
        .bytes(Ordering::SeqCst)
        .map(|b| b.subslice(start..end).to_vec());
    Ok(bytes.unwrap_or_default())
}

fn create(decoded: Decoded, context: &mut Context) -> JsResult<JsValue> {
    if let Some(error) = decoded.error {
        return Err(js_error!(SyntaxError: "{}", error));
    }
    let constructor = Uint8Array::STANDARD_CONSTRUCTOR(context.intrinsics().constructors());
    let constructor = constructor.constructor().into();
    let length = decoded.bytes.len() as u64;
    let array = BuiltinTypedArray::allocate::<Uint8Array>(&constructor, length, context)?.into();
    write(&array, &decoded.bytes)?;
    Ok(array)
}

/// `SetUint8ArrayBytes ( into, bytes )`; `bytes` are no more than there is room for.
fn write(array: &JsValue, bytes: &[u8]) -> JsResult<()> {
    let (array, len) = TypedArray::validate(array, Ordering::SeqCst)?;
    let array = array.borrow();
    let array = array.data();
    assert!(bytes.len() as u64 <= array.array_length(len));
    let start = array.byte_offset() as usize;
    let mut buffer = array.viewed_array_buffer().as_buffer_mut();
    if let Some(mut buffer) = buffer.bytes(Ordering::SeqCst) {
        let mut target = buffer.subslice_mut(start..start + bytes.len());
        // SAFETY: `target` has the length of `bytes`, and `bytes` is a `Vec` of its own.
        unsafe {
            memcpy(
                BytesConstPtr::Bytes(bytes.as_ptr()),
                target.as_ptr(),
                bytes.len(),
            )
        };
    }
    Ok(())
}

/// The bytes that fit into `this` are written, also if there is an error behind them.
fn set(
    this: &JsValue,
    decode: impl FnOnce(usize) -> Decoded,
    context: &mut Context,
) -> JsResult<JsValue> {
    let (array, len) = TypedArray::validate(this, Ordering::SeqCst)?;
    let room = array.borrow().data().array_length(len) as usize;
    let decoded = decode(room);
    write(this, &decoded.bytes)?;
    if let Some(error) = decoded.error {
        return Err(js_error!(SyntaxError: "{}", error));
    }
    let result = JsObject::with_object_proto(context.intrinsics());
    result.create_data_property_or_throw(js_string!("read"), decoded.read, context)?;
    result.create_data_property_or_throw(js_string!("written"), decoded.bytes.len(), context)?;
    Ok(result.into())
}

fn ascii(bytes: Vec<u8>) -> JsValue {
    JsString::from(String::from_utf8(bytes).expect("only digits")).into()
}

/// `Uint8Array.fromBase64 ( string [ , options ] )`
pub(super) fn from_base64(
    _: &JsValue,
    args: &[JsValue],
    context: &mut Context,
) -> JsResult<JsValue> {
    let string = string_argument(args)?;
    let (url, last_chunk) = decode_options(args, context)?;
    create(decode_base64(&string, url, last_chunk, usize::MAX), context)
}

/// `Uint8Array.fromHex ( string )`
pub(super) fn from_hex(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    create(decode_hex(&string_argument(args)?, usize::MAX), context)
}

/// `Uint8Array.prototype.setFromBase64 ( string [ , options ] )`
pub(super) fn set_from_base64(
    this: &JsValue,
    args: &[JsValue],
    context: &mut Context,
) -> JsResult<JsValue> {
    validate(this)?;
    let string = string_argument(args)?;
    let (url, last_chunk) = decode_options(args, context)?;
    set(
        this,
        |max| decode_base64(&string, url, last_chunk, max),
        context,
    )
}

/// `Uint8Array.prototype.setFromHex ( string )`
pub(super) fn set_from_hex(
    this: &JsValue,
    args: &[JsValue],
    context: &mut Context,
) -> JsResult<JsValue> {
    validate(this)?;
    let string = string_argument(args)?;
    set(this, |max| decode_hex(&string, max), context)
}

/// `Uint8Array.prototype.toBase64 ( [ options ] )`
pub(super) fn to_base64(
    this: &JsValue,
    args: &[JsValue],
    context: &mut Context,
) -> JsResult<JsValue> {
    validate(this)?;
    let options = get_options_object(args.get_or_undefined(0))?;
    let url = option(
        &options,
        js_string!("alphabet"),
        &["base64", "base64url"],
        context,
    )? == 1;
    let omit_padding = options
        .get(js_string!("omitPadding"), context)?
        .to_boolean();
    let bytes = bytes(this)?;
    JsStringObject::check_length(bytes.len().div_ceil(3).saturating_mul(4))?;
    Ok(ascii(encode_base64(&bytes, url, omit_padding)))
}

/// `Uint8Array.prototype.toHex ( )`
pub(super) fn to_hex(this: &JsValue, _: &[JsValue], _: &mut Context) -> JsResult<JsValue> {
    validate(this)?;
    let bytes = bytes(this)?;
    JsStringObject::check_length(bytes.len().saturating_mul(2))?;
    let digits = b"0123456789abcdef";
    let hex = bytes
        .iter()
        .flat_map(|b| [digits[usize::from(b >> 4)], digits[usize::from(b & 15)]]);
    Ok(ascii(hex.collect()))
}
