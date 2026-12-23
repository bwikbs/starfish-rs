//! E154-M4: what `CompressionStream` and `DecompressionStream` (`streams.js`) work with:
//! zlib, raw deflate and gzip, a chunk at a time.

use std::cell::RefCell;
use std::io::Write;

use boa_engine::object::ObjectInitializer;
use boa_engine::property::Attribute;
use boa_engine::{
    js_string, Context, Finalize, JsData, JsObject, JsResult, JsValue, NativeFunction, Trace,
};
use flate2::write::{DeflateEncoder, GzDecoder, GzEncoder, ZlibEncoder};
use flate2::{Compression, Decompress, FlushDecompress, Status};

use super::blob::{array_buffer, bytes_of};
use super::type_err;

enum Codec {
    Zlib(ZlibEncoder<Vec<u8>>),
    Deflate(DeflateEncoder<Vec<u8>>),
    Gzip(GzEncoder<Vec<u8>>),
    /// zlib and raw data; whether it has ended.
    Inflate(Decompress, bool),
    Gunzip(GzDecoder<Vec<u8>>),
}

#[derive(Trace, Finalize, JsData)]
struct State(#[unsafe_ignore_trace] RefCell<Codec>);

/// `{ make(format, compress), step(state, chunk) }`; no chunk ends the data.
pub(crate) fn native(ctx: &mut Context) -> JsObject {
    ObjectInitializer::new(ctx)
        .function(NativeFunction::from_fn_ptr(make), js_string!("make"), 2)
        .function(NativeFunction::from_fn_ptr(step), js_string!("step"), 2)
        .build()
}

fn make(_: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let format = args.first().map_or(Ok(0), |v| v.to_u32(ctx))?;
    let compress = args.get(1).is_some_and(JsValue::to_boolean);
    let level = Compression::default();
    let codec = match (format, compress) {
        (0, true) => Codec::Zlib(ZlibEncoder::new(Vec::new(), level)),
        (1, true) => Codec::Deflate(DeflateEncoder::new(Vec::new(), level)),
        (_, true) => Codec::Gzip(GzEncoder::new(Vec::new(), level)),
        (0 | 1, false) => Codec::Inflate(Decompress::new(format == 0), false),
        (_, false) => Codec::Gunzip(GzDecoder::new(Vec::new())),
    };
    Ok(JsObject::from_proto_and_data(None, State(RefCell::new(codec))).into())
}

/// The output so far, as `{ bytes, ok }`: not `ok` when the input is bad.
fn step(_: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let chunk = args.get(1).filter(|v| !v.is_undefined());
    let chunk = chunk.map(|v| bytes_of(v, ctx)).transpose()?.flatten();
    let (bytes, ok) = {
        let state = args.first().and_then(JsValue::as_object);
        let state = state.as_ref().and_then(|o| o.downcast_ref::<State>());
        let state = state.ok_or_else(|| type_err("not a codec"))?;
        let mut codec = state.0.borrow_mut();
        codec.step(chunk.as_deref())
    };
    let bytes = array_buffer(&bytes, ctx)?;
    let mut out = ObjectInitializer::new(ctx);
    out.property(js_string!("bytes"), bytes, Attribute::all());
    out.property(js_string!("ok"), ok, Attribute::all());
    Ok(out.build().into())
}

impl Codec {
    fn step(&mut self, chunk: Option<&[u8]>) -> (Vec<u8>, bool) {
        macro_rules! through {
            ($w:expr) => {{
                let ok = match chunk {
                    Some(c) => $w.write_all(c).is_ok(),
                    None => $w.try_finish().is_ok(),
                };
                (std::mem::take($w.get_mut()), ok)
            }};
        }
        match self {
            Codec::Zlib(w) => through!(w),
            Codec::Deflate(w) => through!(w),
            Codec::Gzip(w) => through!(w),
            Codec::Gunzip(w) => through!(w),
            Codec::Inflate(d, ended) => match chunk {
                Some(c) => inflate(d, ended, c),
                None => (Vec::new(), *ended),
            },
        }
    }
}

fn inflate(d: &mut Decompress, ended: &mut bool, mut input: &[u8]) -> (Vec<u8>, bool) {
    let mut out = Vec::new();
    loop {
        if *ended {
            return (out, input.is_empty()); // nothing may follow
        }
        out.reserve(input.len().max(1024) * 2);
        let (before, had) = (d.total_in(), out.len());
        let status = d.decompress_vec(input, &mut out, FlushDecompress::None);
        let read = (d.total_in() - before) as usize;
        input = &input[read..];
        match status {
            Ok(Status::StreamEnd) => *ended = true,
            // All read, and it did not fill the room there was.
            Ok(_) if input.is_empty() && out.len() < out.capacity() => return (out, true),
            Ok(_) if read == 0 && out.len() == had => return (out, input.is_empty()),
            Ok(_) => {}
            Err(_) => return (out, false),
        }
    }
}
