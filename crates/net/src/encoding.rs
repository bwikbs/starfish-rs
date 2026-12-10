//! E98-M1: decoding fetched bytes to text. M1 lands the signatures (UTF-8
//! only); E98-M2 implements them with `encoding_rs` (HTML §13.2.3).

/// Decode an HTML document: BOM, then the `charset` of `content_type`, then
/// a `<meta charset>` prescan of the first 1024 bytes, then windows-1252.
/// Returns the text and the encoding's name (`document.characterSet`).
// E98-M1: stub — UTF-8 until E98-M2.
pub fn decode_html(bytes: &[u8], content_type: Option<&str>) -> (String, &'static str) {
    let _ = content_type;
    (String::from_utf8_lossy(bytes).into_owned(), "UTF-8")
}

/// Decode a subresource (CSS, classic script): BOM, then the `charset` of
/// `content_type`, then `fallback` (the referring document's encoding, or a
/// `<link charset>` / `<script charset>`), else UTF-8. CSS `@charset` is
/// honoured by E98-M2.
// E98-M1: stub — UTF-8 until E98-M2.
pub fn decode_subresource(bytes: &[u8], content_type: Option<&str>, fallback: &str) -> String {
    let _ = (content_type, fallback);
    String::from_utf8_lossy(bytes).into_owned()
}
