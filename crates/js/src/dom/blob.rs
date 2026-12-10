//! E98-M1: `Blob` and the shared byte helpers. M1 lands the data type, a
//! minimal `Blob` (constructor, `size`, `type`) and the helpers that
//! `fetch` / `XMLHttpRequest` / `FileReader` share; E98-M4 adds `File`,
//! `slice`, `text()` / `arrayBuffer()` / `stream()`, `FileReader` and `blob:`
//! URLs, E98-M5 the `Body` mixin on `Request` / `Response`.

use std::rc::Rc;

use boa_engine::class::{Class, ClassBuilder};
use boa_engine::object::builtins::{JsArrayBuffer, JsDataView, JsTypedArray};
use boa_engine::{Context, Finalize, JsData, JsObject, JsResult, JsString, JsValue, Trace};

use super::accessor;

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

    /// `new Blob(parts?, { type })`: parts are strings (UTF-8), buffer
    /// sources or blobs, concatenated.
    // shortcut: `endings: "native"` is ignored, and a part that is none of
    // those is stringified; E98-M4 makes the conversions WebIDL-exact.
    fn data_constructor(_nt: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<Self> {
        let mut bytes = Vec::new();
        if let Some(parts) = args.first().and_then(|v| v.as_object()) {
            let len = parts
                .get(boa_engine::js_string!("length"), ctx)?
                .to_length(ctx)?;
            for i in 0..len {
                let part = parts.get(i, ctx)?;
                match bytes_of(&part, ctx)? {
                    Some(b) => bytes.extend_from_slice(&b),
                    None => bytes
                        .extend_from_slice(part.to_string(ctx)?.to_std_string_escaped().as_bytes()),
                }
            }
        }
        let mut mime = String::new();
        if let Some(opts) = args.get(1).and_then(|v| v.as_object()) {
            let t = opts.get(boa_engine::js_string!("type"), ctx)?;
            if !t.is_undefined() {
                let t = t.to_string(ctx)?.to_std_string_escaped();
                // File API: a type with a non-printable-ASCII char becomes "".
                if t.chars().all(|c| (' '..='~').contains(&c)) {
                    mime = t.to_ascii_lowercase();
                }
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
        Ok(())
    }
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

/// A new `Blob` object holding `data`.
#[allow(dead_code)] // E98-M1: first callers land in E98-M4 / E98-M5.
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
#[allow(dead_code)] // E98-M1: first callers land in E98-M4 / E98-M5.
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

    use starfish_net::{LocalLoader, Url};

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

    #[test]
    fn blob_from_mixed_parts() {
        let js = "const u = new Uint8Array([0, 104, 105, 0]);\
                  const b = new Blob(['ab', u.subarray(1, 3), new Blob(['!']), new ArrayBuffer(2)], {type: 'Text/Plain'});\
                  console.log(b.size, b.type, b instanceof Blob, new Blob().size, new Blob([], {type: 'a\\u0001'}).type === '')";
        assert_eq!(run(js), "7 text/plain true 0 true");
    }
}
