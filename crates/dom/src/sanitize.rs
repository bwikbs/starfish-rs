//! E114-M1: the value sanitization algorithm of each `<input>` type (HTML
//! §4.10.5.1), applied where [`Document::control_value`] reads a value.
//! E114-M3 fills it in; until then a value is read as stored.

use std::borrow::Cow;

use crate::{Document, NodeId};

/// `raw` (the dirty value or the `value` attribute of `<input>` `id`) as its
/// type's sanitization algorithm leaves it.
pub(crate) fn sanitize<'a>(_doc: &Document, _id: NodeId, raw: &'a str) -> Cow<'a, str> {
    Cow::Borrowed(raw)
}
