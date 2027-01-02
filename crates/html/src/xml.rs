//! XML / XHTML document parsing (E107). E107-M1 lands the entry point;
//! E107-M3 implements it: a small hand-written, non-validating XML parser
//! that builds the same `Document` shape as the HTML parser.

use starfish_dom::{Attr, Document, NodeId};

const XHTML_NS: &str = "http://www.w3.org/1999/xhtml";
const SVG_NS: &str = "http://www.w3.org/2000/svg";

/// Parse an XML document (XHTML served as `application/xhtml+xml`, `.xht`,
/// `.xml`).
// E107-M3: names keep their case. Elements in the XHTML or SVG namespace are
// stored by local name (the engine knows them by it, the SVG ones
// case-preserved as the HTML parser's foreign content); any other element
// keeps its qualified name. The document is always in no-quirks mode.
// shortcut: a document that is not well-formed falls back to the HTML parser
// instead of a browser's XML error page; build that page when a test or a
// user needs it.
pub fn parse_xml(text: &str) -> Document {
    parse_strict(text, false).unwrap_or_else(|_| crate::parse(text))
}

/// E157-M3: `parse_xml` for `DOMParser`: `Err` (a short reason) when `text` is not
/// well-formed.
pub fn try_parse_xml(text: &str) -> Result<Document, String> {
    parse_strict(text, true)
}

/// The XML parse proper; `Err` (a short reason) when not well-formed. `strict`: an
/// attribute with an unknown prefix is an error, too.
fn parse_strict(text: &str, strict: bool) -> Result<Document, String> {
    // XML end-of-line handling (§2.11): `\r\n` and `\r` become `\n`.
    let norm;
    let s = if text.contains('\r') {
        norm = text.replace("\r\n", "\n").replace('\r', "\n");
        norm.as_str()
    } else {
        text
    };
    Parser {
        s: s.strip_prefix('\u{feff}').unwrap_or(s),
        i: 0,
        doc: Document::new(),
        open: Vec::new(),
        ns: Vec::new(),
        root_seen: false,
        strict,
        entities: Vec::new(),
    }
    .run()
}

/// How long a document may get by its entities, how many there may be in it, and how deep
/// they may be in each other: a few lines of them can stand for any amount of text, or work.
const ENTITY_TEXT: usize = 4 << 20;
const ENTITY_COUNT: usize = 1 << 18;
const ENTITY_DEPTH: usize = 16;

/// E232-M3: `text` with what the `entities` of the document stand for in their place.
// shortcut: markup may start in an entity and end outside of it, which is no error here;
// check it when a test asks.
fn expand(text: &str, entities: &[(&str, String)], depth: usize, in_tag: bool, left: &mut usize, out: &mut String) -> Result<(), String> {
    if depth > ENTITY_DEPTH {
        return Err("entities in each other".into());
    }
    let (mut rest, mut tag, mut quote) = (text, in_tag, None);
    while let Some(c) = rest.chars().next() {
        if out.len() > ENTITY_TEXT {
            return Err("too much text from entities".into());
        }
        let verbatim = [("<!--", "-->"), ("<![CDATA[", "]]>"), ("<?", "?>")].into_iter().find(|(s, _)| !tag && rest.starts_with(s));
        if let Some((_, end)) = verbatim {
            let len = rest.find(end).map_or(rest.len(), |at| at + end.len());
            out.push_str(&rest[..len]);
            rest = &rest[len..];
            continue;
        }
        let name = rest.strip_prefix('&').and_then(|r| r.split_once([';', '&', '<'])).map(|(n, _)| n);
        let name = name.filter(|n| rest[n.len() + 1..].starts_with(';'));
        if let Some((n, value)) = name.and_then(|n| entities.iter().find(|e| e.0 == n)) {
            *left = left.checked_sub(1).ok_or("too many entities")?;
            expand(value, entities, depth + 1, tag, left, out)?;
            rest = &rest[n.len() + 2..];
            continue;
        }
        match c {
            // A quote in an entity does not end the value it is in.
            '"' | '\'' if in_tag => {
                out.push_str(if c == '"' { "&quot;" } else { "&apos;" });
                rest = &rest[1..];
                continue;
            }
            '"' | '\'' if tag && quote == Some(c) => quote = None,
            '"' | '\'' if tag && quote.is_none() => quote = Some(c),
            '<' if !in_tag => tag = true,
            '>' if !in_tag && quote.is_none() => tag = false,
            _ => {}
        }
        out.push(c);
        rest = &rest[c.len_utf8()..];
    }
    Ok(())
}

struct Parser<'a> {
    s: &'a str,
    i: usize,
    doc: Document,
    /// Open elements: node, qualified name, `ns` length to restore on close.
    open: Vec<(NodeId, &'a str, usize)>,
    /// In-scope namespace declarations (prefix, URI); "" is the default.
    ns: Vec<(&'a str, String)>,
    root_seen: bool,
    strict: bool,
    /// E232-M3: the general entities the document declares, with their text.
    entities: Vec<(&'a str, String)>,
}

impl<'a> Parser<'a> {
    fn rest(&self) -> &'a str {
        &self.s[self.i..]
    }

    /// Skip past the next `end`; `Err` at EOF.
    fn skip_past(&mut self, end: &str, what: &str) -> Result<&'a str, String> {
        let rest = self.rest();
        let at = rest
            .find(end)
            .ok_or_else(|| format!("unterminated {what}"))?;
        self.i += at + end.len();
        Ok(&rest[..at])
    }

    fn parent(&self) -> NodeId {
        self.open.last().map_or(self.doc.root(), |o| o.0)
    }

    fn run(mut self) -> Result<Document, String> {
        while self.i < self.s.len() {
            let rest = self.rest();
            if rest.starts_with("<!--") {
                self.i += 4;
                let data = self.skip_past("-->", "comment")?;
                let c = self.doc.create_comment(data);
                let p = self.parent();
                self.doc.append_child(p, c);
            } else if rest.starts_with("<![CDATA[") {
                if self.open.is_empty() {
                    return Err("CDATA outside the root element".into());
                }
                self.i += 9;
                let data = self.skip_past("]]>", "CDATA section")?;
                self.text(data);
            } else if rest.starts_with("<!DOCTYPE") {
                self.doctype()?;
                if !self.entities.is_empty() {
                    let mut text = String::new();
                    expand(self.rest(), &self.entities, 0, false, &mut { ENTITY_COUNT }, &mut text)?;
                    return Parser { s: &text, i: 0, doc: self.doc, open: Vec::new(), ns: Vec::new(), root_seen: false, strict: self.strict, entities: Vec::new() }.run();
                }
            } else if rest.starts_with("<?") {
                // E110-M1: a processing instruction is a node; the XML
                // declaration is not.
                // shortcut: `<?xml-stylesheet?>` is not applied; apply its
                // sheet when a test or a page needs it.
                self.i += 2;
                let body = self.skip_past("?>", "processing instruction")?;
                let (target, data) = body.split_once(|c: char| c.is_ascii_whitespace()).unwrap_or((body, ""));
                if !target.eq_ignore_ascii_case("xml") {
                    let pi = self.doc.create_processing_instruction(target, data.trim_start());
                    let p = self.parent();
                    self.doc.append_child(p, pi);
                }
            } else if rest.starts_with("</") {
                self.end_tag()?;
            } else if rest.starts_with('<') {
                self.start_tag()?;
            } else {
                let len = rest.find('<').unwrap_or(rest.len());
                let raw = &rest[..len];
                self.i += len;
                if raw.contains("]]>") {
                    return Err("`]]>` in text".into());
                }
                if self.open.is_empty() {
                    // Outside the root element only whitespace may appear (and
                    // it is not part of the DOM).
                    if !raw.chars().all(is_xml_space) {
                        return Err("text outside the root element".into());
                    }
                    continue;
                }
                let t = decode(raw, false)?;
                self.text(&t);
            }
        }
        if !self.open.is_empty() {
            return Err("unclosed element at EOF".into());
        }
        if !self.root_seen {
            return Err("no root element".into());
        }
        Ok(self.doc)
    }

    fn text(&mut self, t: &str) {
        let p = self.parent();
        if !t.is_empty() && !self.doc.append_text(p, t) {
            let n = self.doc.create_text(t);
            self.doc.append_child(p, n);
        }
    }

    fn skip_ws(&mut self) -> bool {
        let n = self.rest().len() - self.rest().trim_start_matches(is_xml_space).len();
        self.i += n;
        n > 0
    }

    fn name(&mut self) -> Result<&'a str, String> {
        let rest = self.rest();
        let len = rest
            .find(|c: char| is_xml_space(c) || "/>=<\"'&[]".contains(c))
            .unwrap_or(rest.len());
        let name = &rest[..len];
        match name.chars().next() {
            Some(c) if !c.is_ascii_digit() && !"-.:".contains(c) => {
                self.i += len;
                Ok(name)
            }
            _ => Err("expected a name".into()),
        }
    }

    fn quoted(&mut self) -> Result<&'a str, String> {
        let q = match self.rest().chars().next() {
            Some(q @ ('"' | '\'')) => q,
            _ => return Err("expected a quoted value".into()),
        };
        self.i += 1;
        let mut buf = [0u8; 4];
        self.skip_past(q.encode_utf8(&mut buf), "quoted value")
    }

    /// `<!DOCTYPE name (PUBLIC "p" "s" | SYSTEM "s")? [subset]? >` → a doctype
    /// node with its identifiers.
    // shortcut: of the internal subset only the entities with a text of their own are
    // read; not those in another file, nor default values of attributes.
    fn doctype(&mut self) -> Result<(), String> {
        if self.root_seen {
            return Err("misplaced DOCTYPE".into());
        }
        self.i += 9;
        self.skip_ws();
        let name = self.name()?;
        self.skip_ws();
        let (mut public, mut system) = ("", "");
        if self.rest().starts_with("PUBLIC") {
            self.i += 6;
            self.skip_ws();
            public = self.quoted()?;
            self.skip_ws();
            system = self.quoted()?;
        } else if self.rest().starts_with("SYSTEM") {
            self.i += 6;
            self.skip_ws();
            system = self.quoted()?;
        }
        self.skip_ws();
        if self.rest().starts_with('[') {
            // Skip the internal subset; `]` inside quoted literals or comments
            // does not end it.
            self.i += 1;
            loop {
                let rest = self.rest();
                if rest.starts_with(']') {
                    self.i += 1;
                    break;
                } else if rest.starts_with("<!--") {
                    self.i += 4;
                    self.skip_past("-->", "comment")?;
                } else if rest.starts_with("<!ENTITY") {
                    self.i += 8;
                    self.skip_ws();
                    if self.rest().starts_with('%') {
                        continue;
                    }
                    let name = self.name()?;
                    self.skip_ws();
                    if self.rest().starts_with(['"', '\'']) {
                        let value = char_refs(self.quoted()?);
                        if !self.entities.iter().any(|e| e.0 == name) {
                            self.entities.push((name, value));
                        }
                    }
                } else if rest.starts_with('"') || rest.starts_with('\'') {
                    self.quoted()?;
                } else if let Some(c) = rest.chars().next() {
                    self.i += c.len_utf8();
                } else {
                    return Err("unterminated DOCTYPE".into());
                }
            }
            self.skip_ws();
        }
        if !self.rest().starts_with('>') {
            return Err("malformed DOCTYPE".into());
        }
        self.i += 1;
        let dt = self.doc.create_doctype(name);
        if let starfish_dom::NodeKind::Doctype(d) = &mut self.doc.node_mut(dt).kind {
            d.public_id = public.to_string();
            d.system_id = system.to_string();
        }
        let root = self.doc.root();
        self.doc.append_child(root, dt);
        Ok(())
    }

    fn start_tag(&mut self) -> Result<(), String> {
        if self.open.is_empty() && self.root_seen {
            return Err("a second root element".into());
        }
        self.i += 1;
        let qname = self.name()?;
        let mut attrs: Vec<Attr> = Vec::new();
        let ns_len = self.ns.len();
        let self_closing = loop {
            let ws = self.skip_ws();
            let rest = self.rest();
            if rest.starts_with("/>") {
                self.i += 2;
                break true;
            } else if rest.starts_with('>') {
                self.i += 1;
                break false;
            } else if !ws {
                return Err(format!("malformed start tag <{qname}>"));
            }
            let an = self.name()?;
            self.skip_ws();
            if !self.rest().starts_with('=') {
                return Err(format!("attribute {an} without a value"));
            }
            self.i += 1;
            self.skip_ws();
            let value = decode(self.quoted()?, true)?;
            if attrs.iter().any(|a| a.name == an) {
                return Err(format!("duplicate attribute {an}"));
            }
            if an == "xmlns" {
                self.ns.push(("", value.clone()));
            } else if let Some(p) = an.strip_prefix("xmlns:") {
                if p.is_empty() || p == "xmlns" {
                    return Err(format!("{an} declares no prefix"));
                }
                self.ns.push((p, value.clone()));
            }
            attrs.push(Attr {
                name: an.to_string(),
                value,
            });
        };
        let (prefix, local) = qname.split_once(':').unwrap_or(("", qname));
        let uri = self.ns.iter().rev().find(|(p, _)| *p == prefix);
        if uri.is_none() && !prefix.is_empty() {
            return Err(format!("unbound prefix {prefix}"));
        }
        let known = |p: &str| matches!(p, "xml" | "xmlns") || self.ns.iter().any(|n| n.0 == p && !p.is_empty());
        if self.strict && attrs.iter().any(|a| a.name.split_once(':').is_some_and(|(p, _)| !known(p))) {
            return Err(format!("an unbound prefix in <{qname}>"));
        }
        let uri = uri.map_or(String::new(), |(_, u)| u.clone());
        let stored = match uri.as_str() {
            XHTML_NS | SVG_NS => local,
            _ => qname,
        };
        let el = self.doc.create_element_ns(stored);
        if let starfish_dom::NodeKind::Element(e) = &mut self.doc.node_mut(el).kind {
            e.attrs = attrs;
        }
        let p = self.parent();
        self.doc.append_child(p, el);
        if self.doc.namespace(el) != uri {
            self.doc.set_namespace(el, &uri); // E136-M3
        }
        self.root_seen = true;
        if self_closing {
            self.ns.truncate(ns_len);
        } else {
            self.open.push((el, qname, ns_len));
        }
        Ok(())
    }

    fn end_tag(&mut self) -> Result<(), String> {
        self.i += 2;
        let name = self.name()?;
        self.skip_ws();
        if !self.rest().starts_with('>') {
            return Err(format!("malformed end tag </{name}>"));
        }
        self.i += 1;
        match self.open.pop() {
            Some((_, open, ns_len)) if open == name => {
                self.ns.truncate(ns_len);
                Ok(())
            }
            _ => Err(format!("mismatched end tag </{name}>")),
        }
    }
}

/// The value of an entity: its character references are read where it is declared.
fn char_refs(raw: &str) -> String {
    let mut out = String::new();
    let mut rest = raw;
    while let Some((before, after)) = rest.split_once("&#") {
        out.push_str(before);
        let digits = after.split_once(';').map(|(d, _)| d);
        let code = digits.and_then(|d| match d.strip_prefix('x') {
            Some(hex) => u32::from_str_radix(hex, 16).ok(),
            None => d.parse().ok(),
        });
        match code.and_then(char::from_u32) {
            Some(c) => {
                out.push(c);
                rest = &after[digits.map_or(0, str::len) + 1..];
            }
            None => {
                out.push_str("&#");
                rest = after;
            }
        }
    }
    out + rest
}

fn is_xml_space(c: char) -> bool {
    matches!(c, ' ' | '\t' | '\n' | '\r')
}

/// Expand character and entity references in text or an attribute value
/// (`attr`: also normalize literal whitespace to spaces, XML §3.3.3; a `<` is
/// an error).
// E107-M3: past the five predefined entities, HTML named references are
// accepted, as browsers do for documents with an XHTML DOCTYPE (`&nbsp;`).
// shortcut: they are accepted with any DOCTYPE or none; make them depend on
// the XHTML public id if a non-XHTML test needs the error.
fn decode(raw: &str, attr: bool) -> Result<String, String> {
    let mut out = String::with_capacity(raw.len());
    let mut rest = raw;
    while let Some(c) = rest.chars().next() {
        rest = &rest[c.len_utf8()..];
        match c {
            '<' if attr => return Err("`<` in an attribute value".into()),
            '\t' | '\n' if attr => out.push(' '),
            '&' => {
                let end = rest.find(';').ok_or("unterminated reference")?;
                let name = &rest[..end];
                let num = |digits: &str, radix| {
                    u32::from_str_radix(digits, radix)
                        .ok()
                        .filter(|&n| n != 0)
                        .and_then(char::from_u32)
                };
                let ch = if let Some(hex) = name.strip_prefix("#x") {
                    num(hex, 16)
                } else if let Some(dec) = name.strip_prefix('#') {
                    num(dec, 10)
                } else {
                    None
                };
                match (ch, name) {
                    (Some(ch), _) => out.push(ch),
                    (None, "lt") => out.push('<'),
                    (None, "gt") => out.push('>'),
                    (None, "amp") => out.push('&'),
                    (None, "apos") => out.push('\''),
                    (None, "quot") => out.push('"'),
                    _ => match crate::entities::lookup_named(rest) {
                        Some((v, len)) if len == end + 1 => out.push_str(v),
                        _ => return Err(format!("undefined entity &{name};")),
                    },
                }
                rest = &rest[end + 1..];
            }
            _ => out.push(c),
        }
    }
    Ok(out)
}

#[cfg(test)]
mod e107_tests {
    use super::*;

    #[test]
    fn entities_of_the_document() {
        let text = |body: &str| {
            let subset = r#"<!ENTITY x "y"><!ENTITY b "<b id='i'>&x;</b>"><!ENTITY q '"'><!ENTITY x "no">"#;
            read(&format!("<!DOCTYPE r [{subset}]>{body}")).map(|d| d.outer_html(d.root()))
        };
        assert!(text("<r>&x;&b;</r>").unwrap().contains("<r>y<b id=\"i\">y</b></r>"));
        assert!(text("<r a='&x;&q;'><![CDATA[&x;]]></r>").unwrap().contains("<r a=\"y&quot;\">&amp;x;</r>"));
        assert!(text("<r>&z;</r>").is_err());
        // Neither without an end nor too long.
        assert!(read(r#"<!DOCTYPE r [<!ENTITY a "&b;"><!ENTITY b "&a;">]><r>&a;</r>"#).is_err());
        for first in ["0123456789", ""] {
            let mut many = format!("<!ENTITY e0 \"{first}\">");
            (1..12).for_each(|n| many += &format!("<!ENTITY e{n} \"{}\">", format!("&e{};", n - 1).repeat(10)));
            assert!(read(&format!("<!DOCTYPE r [{many}]><r>&e11;</r>")).is_err());
        }
    }

    fn shape(xml: &str) -> String {
        let doc = read(xml).expect("well-formed");
        doc.serialize(doc.root())
    }

    const X: &str = r#"xmlns="http://www.w3.org/1999/xhtml""#;

    fn read(src: &str) -> Result<Document, String> {
        parse_strict(src, false).map_err(|e| format!("{e:?}"))
    }

    #[test]
    fn prolog_pi_comment_doctype_and_whitespace() {
        let src = format!(
            "\u{feff}<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
             <?xml-stylesheet href=\"a.css\"?>\n\
             <!DOCTYPE html PUBLIC \"-//W3C//DTD XHTML 1.1//EN\" \"http://www.w3.org/TR/xhtml11/DTD/xhtml11.dtd\" [\n\
             <!ENTITY e \"]\">\n]>\n<!--c-->\n<html {X}>\n <body><p>a <b>b</b></p></body>\n</html>\n"
        );
        assert_eq!(
            shape(&src),
            format!(
                "(document\n  (pi xml-stylesheet \"href=\"a.css\"\")\n  (doctype html)\n  (comment \"c\")\n  (element html xmlns=\"{XHTML_NS}\"\n    \"\n \"\n    \
                 (element body\n      (element p\n        \"a \"\n        (element b\n          \"b\")))\n    \"\n\"))"
            )
        );
        let doc = read(&src).unwrap();
        let pi = doc.first_child(doc.root()).unwrap();
        assert!(matches!(doc.kind(pi), starfish_dom::NodeKind::ProcessingInstruction(t, d) if t == "xml-stylesheet" && d == "href=\"a.css\""));
        let dt = doc.next_sibling(pi).unwrap();
        match doc.kind(dt) {
            starfish_dom::NodeKind::Doctype(d) => {
                assert_eq!(d.public_id, "-//W3C//DTD XHTML 1.1//EN");
                assert!(d.system_id.ends_with("xhtml11.dtd"));
            }
            k => panic!("{k:?}"),
        }
        assert_eq!(doc.mode(), starfish_dom::DocumentMode::NoQuirks);
    }

    #[test]
    fn self_closing_tags_are_empty() {
        assert_eq!(
            shape(&format!("<html {X}><div/><p>x</p><br /></html>")),
            format!(
                "(document\n  (element html xmlns=\"{XHTML_NS}\"\n    (element div)\n    \
                 (element p\n      \"x\")\n    (element br)))"
            )
        );
    }

    #[test]
    fn cdata_is_text_and_script_style_are_plain_text() {
        let doc = read(&format!(
            "<html {X}><style><![CDATA[a > b {{}}]]></style>\
             <script>if (a &lt; b) <![CDATA[x && y]]></script></html>"
        ))
        .unwrap();
        let html = doc.first_child(doc.root()).unwrap();
        let kids = doc.children(html);
        let text = |n| match doc.kind(doc.first_child(n).unwrap()) {
            starfish_dom::NodeKind::Text(t) => t.clone(),
            k => panic!("{k:?}"),
        };
        assert_eq!(text(kids[0]), "a > b {}");
        // One coalesced text node from text + CDATA.
        assert_eq!(doc.children(kids[1]).len(), 1);
        assert_eq!(text(kids[1]), "if (a < b) x && y");
    }

    #[test]
    fn entities_predefined_numeric_and_html_fallback() {
        let doc = read(&format!(
            "<p {X} title=\"&quot;&#65;&#x42;&apos;\">&lt;&gt;&amp;&#233;&nbsp;&times;</p>"
        ))
        .unwrap();
        let p = doc.first_child(doc.root()).unwrap();
        assert_eq!(doc.get_attribute(p, "title"), Some("\"AB'"));
        match doc.kind(doc.first_child(p).unwrap()) {
            starfish_dom::NodeKind::Text(t) => assert_eq!(t, "<>&\u{e9}\u{a0}\u{d7}"),
            k => panic!("{k:?}"),
        }
        assert!(read("<p>&bogus;</p>").is_err());
        assert!(read("<p>a & b</p>").is_err());
        assert!(read("<p>&#0;</p>").is_err());
    }

    #[test]
    fn attributes_quotes_case_and_xml_lang() {
        let doc = read(&format!(
            "<svg xmlns=\"{SVG_NS}\" viewBox='0 0 1 1' xml:lang=\"en\" a=\"x\ty\nz\"/>"
        ))
        .unwrap();
        let svg = doc.first_child(doc.root()).unwrap();
        assert_eq!(doc.get_attribute(svg, "viewBox"), Some("0 0 1 1"));
        assert_eq!(doc.get_attribute(svg, "xml:lang"), Some("en"));
        assert_eq!(doc.get_attribute(svg, "a"), Some("x y z"));
    }

    #[test]
    fn namespaces_svg_children_and_prefixes() {
        let doc = read(&format!(
            "<html {X} xmlns:h=\"{XHTML_NS}\" xmlns:o=\"urn:o\"><body>\
             <svg xmlns=\"{SVG_NS}\"><foreignObject><h:div/></foreignObject><linearGradient/></svg>\
             <o:x/></body></html>"
        ))
        .unwrap();
        let out = doc.serialize(doc.root());
        assert!(out.contains("(element foreignObject\n"), "{out}");
        assert!(out.contains("(element div)"), "{out}");
        assert!(out.contains("(element linearGradient)"), "{out}");
        assert!(out.contains("(element o:x)"), "{out}");
        assert!(read("<a:b/>").is_err(), "unbound prefix");
    }

    #[test]
    fn crlf_normalized() {
        assert_eq!(
            shape("<p>a\r\nb\rc</p>"),
            "(document\n  (element p\n    \"a\nb\nc\"))"
        );
    }

    #[test]
    fn not_well_formed_falls_back_to_html() {
        for bad in [
            "<p><b>x</p></b>",
            "<p>",
            "<p></p><p></p>",
            "text<p/>",
            "<p a=b/>",
            "<p a='1' a='2'/>",
            "<p a='<'/>",
            "<!-- x",
            "",
        ] {
            assert!(read(bad).is_err(), "{bad}");
        }
        // The HTML parser takes over: <html>/<head>/<body> are synthesized.
        let doc = parse_xml("<p><b>x</p></b>");
        assert!(doc.serialize(doc.root()).contains("(element body"));
    }
}
