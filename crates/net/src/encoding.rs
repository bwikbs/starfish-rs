//! E98-M1: decoding fetched bytes to text. E98-M2: implemented with
//! `encoding_rs` — the HTML encoding sniffing algorithm (HTML §13.2.3.1–2)
//! for documents and the CSS / classic-script rules for subresources.

use encoding_rs::{Encoding, UTF_16BE, UTF_16LE, UTF_8, WINDOWS_1252, X_USER_DEFINED};

/// Decode an HTML document: BOM, then the `charset` of `content_type`, then
/// a `<meta charset>` prescan of the first 1024 bytes, then windows-1252.
/// Returns the text and the encoding's name (`document.characterSet`).
/// E98-M2: an XML `content_type` skips the prescan and defaults to UTF-8.
pub fn decode_html(bytes: &[u8], content_type: Option<&str>) -> (String, &'static str) {
    let head = &bytes[..bytes.len().min(1024)];
    let xml = content_type.is_some_and(is_xml);
    // `decode` sniffs the BOM itself, so a BOM beats every other source.
    let enc = content_type
        .and_then(charset_param)
        .or_else(|| if xml { None } else { prescan(head) })
        .or_else(|| xml_declaration(head))
        .unwrap_or_else(|| {
            if xml {
                UTF_8
            } else {
                fallback(bytes, content_type)
            }
        });
    let (text, used, _) = enc.decode(bytes);
    (text.into_owned(), used.name())
}

/// An XML MIME type (`text/xml`, `application/xml`, `*/*+xml`).
pub fn is_xml(content_type: &str) -> bool {
    let essence = crate::mime_essence(content_type);
    essence.ends_with("+xml") || essence == "text/xml" || essence == "application/xml"
}

/// E198-M2: the MIME type of the document at `url`: the one its response said, else by the
/// extension.
pub fn document_type(content_type: Option<&str>, url: &url::Url) -> String {
    let said = content_type.map(crate::mime_essence).filter(|t| t.contains('/'));
    said.unwrap_or_else(|| {
        let ext = url.path().rsplit('.').next().unwrap_or_default().to_ascii_lowercase();
        let known = match ext.as_str() {
            "xht" | "xhtml" => "application/xhtml+xml",
            "xml" => "application/xml",
            "svg" => "image/svg+xml",
            _ => "text/html",
        };
        known.to_string()
    })
}

/// HTML §13.2.3.2 "get an XML encoding": `<?xml … encoding="label"` before
/// the first `>`.
fn xml_declaration(s: &[u8]) -> Option<&'static Encoding> {
    let decl = &s[..s.iter().position(|&b| b == b'>')?];
    let rest = decl.strip_prefix(b"<?xml")?;
    let mut i = rest.windows(8).position(|w| w == b"encoding")? + 8;
    let skip = |i: &mut usize| {
        while rest.get(*i).is_some_and(|&b| b <= 0x20) {
            *i += 1;
        }
    };
    skip(&mut i);
    if rest.get(i) != Some(&b'=') {
        return None;
    }
    i += 1;
    skip(&mut i);
    let q = *rest.get(i).filter(|&&b| b == b'"' || b == b'\'')?;
    let len = rest[i + 1..].iter().position(|&b| b == q)?;
    let enc = Encoding::for_label(&rest[i + 1..i + 1 + len])?;
    Some(if enc == UTF_16BE || enc == UTF_16LE {
        UTF_8
    } else {
        enc
    })
}

/// E98-M2: the encoding when nothing declares one.
/// shortcut: with no Content-Type at all (`file:` documents) valid UTF-8 stays
/// UTF-8 instead of windows-1252, as Firefox does for `file:` — the examples
/// and tests are UTF-8 without `<meta charset>`; no byte-frequency detector
/// (Chrome's CED / Firefox's chardetng) — add one if a legacy site needs it.
fn fallback(bytes: &[u8], content_type: Option<&str>) -> &'static Encoding {
    if content_type.is_none() && std::str::from_utf8(bytes).is_ok() {
        UTF_8
    } else {
        WINDOWS_1252
    }
}

/// Decode a subresource (CSS, classic script): BOM, then the `charset` of
/// `content_type`, then a CSS `@charset "…";` at byte 0, then `fallback` (the
/// referring document's encoding, or a `<link charset>` / `<script charset>`),
/// else UTF-8.
pub fn decode_subresource(bytes: &[u8], content_type: Option<&str>, fallback: &str) -> String {
    // E98-M2: a JS file can't start with `@charset "`, so the CSS rule is safe
    // for scripts too.
    let enc = content_type
        .and_then(charset_param)
        .or_else(|| css_charset(bytes))
        .or_else(|| Encoding::for_label(fallback.as_bytes()))
        .unwrap_or(UTF_8);
    enc.decode(bytes).0.into_owned()
}

/// The `charset` parameter of a MIME type (`text/html; charset="EUC-KR"`).
fn charset_param(content_type: &str) -> Option<&'static Encoding> {
    content_type.split(';').skip(1).find_map(|p| {
        let (name, value) = p.split_once('=')?;
        if !name.trim().eq_ignore_ascii_case("charset") {
            return None;
        }
        Encoding::for_label(
            value
                .trim()
                .trim_matches(|c| c == '"' || c == '\'')
                .as_bytes(),
        )
    })
}

/// CSS Syntax §3.2: `@charset "<label>";` exactly at byte 0.
fn css_charset(bytes: &[u8]) -> Option<&'static Encoding> {
    let rest = bytes.strip_prefix(b"@charset \"")?;
    let end = rest.windows(2).take(1024).position(|w| w == b"\";")?;
    let enc = Encoding::for_label(&rest[..end])?;
    Some(if enc == UTF_16BE || enc == UTF_16LE {
        UTF_8
    } else {
        enc
    })
}

fn is_space(b: u8) -> bool {
    matches!(b, b'\t' | b'\n' | b'\x0c' | b'\r' | b' ')
}

/// HTML §13.2.3.2 "prescan a byte stream to determine its encoding" over `s`
/// (the first 1024 bytes).
fn prescan(s: &[u8]) -> Option<&'static Encoding> {
    let at = |i: usize, pat: &[u8]| {
        s.len() >= i + pat.len() && s[i..i + pat.len()].eq_ignore_ascii_case(pat)
    };
    let mut i = 0;
    while i < s.len() {
        if at(i, b"<!--") {
            // The `-->` may share its dashes with `<!--` (`<!-->`).
            i = (i + 2..s.len()).find(|&j| s[j] == b'>' && s[j - 2..j] == *b"--")?;
        } else if at(i, b"<meta") && s.get(i + 5).is_some_and(|&b| is_space(b) || b == b'/') {
            i += 6;
            if let Some(enc) = meta(s, &mut i) {
                return Some(enc);
            }
        } else if s[i] == b'<' && {
            let j = i + 1 + usize::from(s.get(i + 1) == Some(&b'/'));
            s.get(j).is_some_and(u8::is_ascii_alphabetic)
        } {
            // A start or end tag: skip its name, then its attributes.
            i = (i..s.len()).find(|&j| is_space(s[j]) || s[j] == b'>')?;
            while attribute(s, &mut i).is_some() {}
        } else if at(i, b"<!") || at(i, b"</") || at(i, b"<?") {
            i = (i + 2..s.len()).find(|&j| s[j] == b'>')?;
        }
        i += 1;
    }
    None
}

/// The attributes of a `<meta` (from just past its name): the encoding it
/// declares, if the prescan stops here.
fn meta(s: &[u8], i: &mut usize) -> Option<&'static Encoding> {
    let mut seen: Vec<Vec<u8>> = Vec::new();
    let (mut got_pragma, mut need_pragma, mut charset) = (false, None, None);
    while let Some((name, value)) = attribute(s, i) {
        if seen.contains(&name) {
            continue;
        }
        match &name[..] {
            b"http-equiv" if value == b"content-type" => got_pragma = true,
            b"content" if charset.is_none() => {
                if let Some(enc) = charset_from_content(&value) {
                    charset = Some(enc);
                    need_pragma = Some(true);
                }
            }
            b"charset" => {
                charset = Encoding::for_label(&value);
                need_pragma = Some(false);
            }
            _ => {}
        }
        seen.push(name);
    }
    if need_pragma? && !got_pragma {
        return None;
    }
    Some(match charset? {
        e if e == UTF_16BE || e == UTF_16LE => UTF_8,
        e if e == X_USER_DEFINED => WINDOWS_1252,
        e => e,
    })
}

/// HTML §13.2.3.2 "get an attribute": `(name, value)`, both lowercased, or
/// `None` at `>` or the end of the input.
fn attribute(s: &[u8], i: &mut usize) -> Option<(Vec<u8>, Vec<u8>)> {
    while *i < s.len() && (is_space(s[*i]) || s[*i] == b'/') {
        *i += 1;
    }
    if *s.get(*i)? == b'>' {
        return None;
    }
    let (mut name, mut value) = (Vec::new(), Vec::new());
    loop {
        match *s.get(*i)? {
            b'=' if !name.is_empty() => break,
            b if is_space(b) => {
                while *i < s.len() && is_space(s[*i]) {
                    *i += 1;
                }
                if s.get(*i) != Some(&b'=') {
                    return Some((name, value));
                }
                break;
            }
            b'/' | b'>' => return Some((name, value)),
            b => name.push(b.to_ascii_lowercase()),
        }
        *i += 1;
    }
    *i += 1; // past `=`
    while *i < s.len() && is_space(s[*i]) {
        *i += 1;
    }
    match *s.get(*i)? {
        q @ (b'"' | b'\'') => loop {
            *i += 1;
            match *s.get(*i)? {
                b if b == q => {
                    *i += 1;
                    return Some((name, value));
                }
                b => value.push(b.to_ascii_lowercase()),
            }
        },
        b'>' => return Some((name, value)),
        _ => {}
    }
    loop {
        match *s.get(*i)? {
            b if is_space(b) || b == b'>' => return Some((name, value)),
            b => value.push(b.to_ascii_lowercase()),
        }
        *i += 1;
    }
}

/// HTML §2.6.4 "extracting a character encoding from a meta element" (the
/// `content` of `<meta http-equiv=content-type>`); `content` is lowercased.
fn charset_from_content(content: &[u8]) -> Option<&'static Encoding> {
    let mut i = 0;
    loop {
        i += content[i..].windows(7).position(|w| w == b"charset")? + 7;
        while content.get(i).is_some_and(|&b| is_space(b)) {
            i += 1;
        }
        if content.get(i) == Some(&b'=') {
            break;
        }
    }
    i += 1;
    while content.get(i).is_some_and(|&b| is_space(b)) {
        i += 1;
    }
    let rest = &content[i..];
    match *rest.first()? {
        q @ (b'"' | b'\'') => {
            let end = rest[1..].iter().position(|&b| b == q)?;
            Encoding::for_label(&rest[1..1 + end])
        }
        _ => {
            let end = rest
                .iter()
                .position(|&b| is_space(b) || b == b';')
                .unwrap_or(rest.len());
            Encoding::for_label(&rest[..end])
        }
    }
}

#[cfg(test)]
mod e98_tests {
    use super::*;

    fn name(bytes: &[u8], ct: Option<&str>) -> &'static str {
        decode_html(bytes, ct).1
    }

    #[test]
    fn bom_wins_over_content_type_and_meta() {
        let mut b = b"\xEF\xBB\xBF<meta charset=euc-kr>".to_vec();
        b.extend("é".as_bytes());
        let (text, enc) = decode_html(&b, Some("text/html; charset=shift_jis"));
        assert_eq!(enc, "UTF-8");
        assert_eq!(text, "<meta charset=euc-kr>é");
        assert_eq!(name(b"\xFF\xFEa\0", None), "UTF-16LE");
    }

    #[test]
    fn content_type_charset_beats_meta() {
        let b = b"<meta charset=shift_jis>\xC7\xD1";
        assert_eq!(name(b, Some("text/html; charset=\"EUC-KR\"")), "EUC-KR");
        assert_eq!(
            decode_html(b, Some("text/html;charset=euc-kr")).0,
            "<meta charset=shift_jis>한"
        );
        // An unknown label is ignored.
        assert_eq!(name(b, Some("text/html; charset=bogus")), "Shift_JIS");
    }

    #[test]
    fn meta_prescan() {
        assert_eq!(
            name(b"<!doctype html><META CharSet='EUC-KR'>", Some("text/html")),
            "EUC-KR"
        );
        assert_eq!(name(b"<meta/charset=sjis>", Some("text/html")), "Shift_JIS");
        let pragma = b"<meta http-equiv=\"Content-Type\" content=\"text/html; charset=euc-kr\">";
        assert_eq!(name(pragma, Some("text/html")), "EUC-KR");
        // `content` without the pragma doesn't count.
        assert_eq!(
            name(
                b"<meta content=\"text/html; charset=euc-kr\">",
                Some("text/html")
            ),
            "windows-1252"
        );
        assert_eq!(
            name(
                b"<meta content='charset=\"gbk\"' http-equiv=content-type>",
                Some("text/html")
            ),
            "GBK"
        );
        // Comments and other tags' attributes hide look-alikes.
        assert_eq!(
            name(
                b"<!-- <meta charset=euc-kr> --><meta charset=sjis>",
                Some("text/html")
            ),
            "Shift_JIS"
        );
        assert_eq!(
            name(b"<!--><meta charset=euc-kr>", Some("text/html")),
            "EUC-KR"
        );
        assert_eq!(
            name(b"<p title='<meta charset=euc-kr>'>", Some("text/html")),
            "windows-1252"
        );
        // UTF-16 in a meta means UTF-8; x-user-defined means windows-1252.
        assert_eq!(name(b"<meta charset=utf-16le>", Some("text/html")), "UTF-8");
        assert_eq!(
            name(b"<meta charset=x-user-defined>", Some("text/html")),
            "windows-1252"
        );
        // Only the first 1024 bytes are scanned.
        let mut late = vec![b' '; 1024];
        late.extend(b"<meta charset=euc-kr>");
        assert_eq!(name(&late, Some("text/html")), "windows-1252");
    }

    #[test]
    fn xml_declaration_and_xml_types() {
        let decl = b"<?xml version='1.0' encoding = \"EUC-KR\"?><p>";
        assert_eq!(name(decl, Some("text/html")), "EUC-KR");
        assert_eq!(name(decl, Some("application/xhtml+xml")), "EUC-KR");
        // XML ignores `<meta>` and defaults to UTF-8.
        assert_eq!(
            name(
                b"<meta charset=euc-kr>caf\xE9",
                Some("application/xhtml+xml")
            ),
            "UTF-8"
        );
        assert_eq!(
            name(
                b"<?xml version='1.0'?><p encoding='sjis'>",
                Some("text/html")
            ),
            "windows-1252"
        );
    }

    #[test]
    fn fallback_windows_1252_or_utf8_for_local_files() {
        assert_eq!(decode_html(b"caf\xE9", Some("text/html")).0, "café");
        assert_eq!(name(b"caf\xE9", None), "windows-1252");
        assert_eq!(name("café".as_bytes(), None), "UTF-8");
        assert_eq!(name("café".as_bytes(), Some("text/html")), "windows-1252");
    }

    #[test]
    fn subresource_order() {
        let sjis = b"\x83\x65\x83\x58\x83\x67"; // テスト
        assert_eq!(decode_subresource(sjis, None, "Shift_JIS"), "テスト");
        assert_eq!(
            decode_subresource(sjis, Some("text/css; charset=utf-8"), "Shift_JIS"),
            "\u{FFFD}e\u{FFFD}X\u{FFFD}g"
        );
        let mut css = b"@charset \"shift_jis\"; a{content:'".to_vec();
        css.extend(sjis);
        assert!(decode_subresource(&css, None, "UTF-8").ends_with("'テスト"));
        assert_eq!(
            decode_subresource(b"\xEF\xBB\xBFx", Some("text/css; charset=euc-kr"), "EUC-KR"),
            "x"
        );
        assert_eq!(decode_subresource("é".as_bytes(), None, "bogus"), "é");
    }
}
