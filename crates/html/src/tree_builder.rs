//! Simplified HTML tree builder: a stack of open elements driven by a small
//! set of insertion modes. Synthesizes the `html`/`head`/`body` skeleton,
//! handles void elements, minimal `p`/`li`/`dt`/`dd`/`option` auto-closing, and
//! coalesces text. The full mode lattice and the adoption agency are out of
//! scope (see the M1 design note).

use crate::tokenizer::{Token, Tokenizer};
use starfish_dom::{is_shadow_host_name, Attr, Document, DocumentMode, NodeId, ShadowFlags, ShadowMode};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    Initial,
    BeforeHtml,
    BeforeHead,
    InHead,
    AfterHead,
    InBody,
    AfterBody,
}

const VOID_ELEMENTS: &[&str] = &[
    "area", "base", "br", "col", "embed", "hr", "img", "input", "link", "meta", "param", "source",
    "track", "wbr",
];

fn is_void(name: &str) -> bool {
    VOID_ELEMENTS.contains(&name)
}

/// Head-content element names that belong in `<head>`.
fn is_head_element(name: &str) -> bool {
    matches!(
        name,
        "base" | "basefont" | "bgsound" | "link" | "meta" | "title" | "style" | "script"
    )
}

/// E90-M5: public identifiers whose prefix selects quirks mode (HTML
/// §13.2.6.4.1, compared ASCII case-insensitively).
const QUIRKS_PUBLIC_PREFIXES: &[&str] = &[
    "+//Silmaril//dtd html Pro v0r11 19970101//",
    "-//AS//DTD HTML 3.0 asWedit + extensions//",
    "-//AdvaSoft Ltd//DTD HTML 3.0 asWedit + extensions//",
    "-//IETF//DTD HTML 2.0 Level 1//",
    "-//IETF//DTD HTML 2.0 Level 2//",
    "-//IETF//DTD HTML 2.0 Strict Level 1//",
    "-//IETF//DTD HTML 2.0 Strict Level 2//",
    "-//IETF//DTD HTML 2.0 Strict//",
    "-//IETF//DTD HTML 2.0//",
    "-//IETF//DTD HTML 2.1E//",
    "-//IETF//DTD HTML 3.0//",
    "-//IETF//DTD HTML 3.2 Final//",
    "-//IETF//DTD HTML 3.2//",
    "-//IETF//DTD HTML 3//",
    "-//IETF//DTD HTML Level 0//",
    "-//IETF//DTD HTML Level 1//",
    "-//IETF//DTD HTML Level 2//",
    "-//IETF//DTD HTML Level 3//",
    "-//IETF//DTD HTML Strict Level 0//",
    "-//IETF//DTD HTML Strict Level 1//",
    "-//IETF//DTD HTML Strict Level 2//",
    "-//IETF//DTD HTML Strict Level 3//",
    "-//IETF//DTD HTML Strict//",
    "-//IETF//DTD HTML//",
    "-//Metrius//DTD Metrius Presentational//",
    "-//Microsoft//DTD Internet Explorer 2.0 HTML Strict//",
    "-//Microsoft//DTD Internet Explorer 2.0 HTML//",
    "-//Microsoft//DTD Internet Explorer 2.0 Tables//",
    "-//Microsoft//DTD Internet Explorer 3.0 HTML Strict//",
    "-//Microsoft//DTD Internet Explorer 3.0 HTML//",
    "-//Microsoft//DTD Internet Explorer 3.0 Tables//",
    "-//Netscape Comm. Corp.//DTD HTML//",
    "-//Netscape Comm. Corp.//DTD Strict HTML//",
    "-//O'Reilly and Associates//DTD HTML 2.0//",
    "-//O'Reilly and Associates//DTD HTML Extended 1.0//",
    "-//O'Reilly and Associates//DTD HTML Extended Relaxed 1.0//",
    "-//SQ//DTD HTML 2.0 HoTMetaL + extensions//",
    "-//SoftQuad Software//DTD HoTMetaL PRO 6.0::19990601::extensions to HTML 4.0//",
    "-//SoftQuad//DTD HoTMetaL PRO 4.0::19971010::extensions to HTML 4.0//",
    "-//Spyglass//DTD HTML 2.0 Extended//",
    "-//Sun Microsystems Corp.//DTD HotJava HTML//",
    "-//Sun Microsystems Corp.//DTD HotJava Strict HTML//",
    "-//W3C//DTD HTML 3 1995-03-24//",
    "-//W3C//DTD HTML 3.2 Draft//",
    "-//W3C//DTD HTML 3.2 Final//",
    "-//W3C//DTD HTML 3.2//",
    "-//W3C//DTD HTML 3.2S Draft//",
    "-//W3C//DTD HTML 4.0 Frameset//",
    "-//W3C//DTD HTML 4.0 Transitional//",
    "-//W3C//DTD HTML Experimental 19960712//",
    "-//W3C//DTD HTML Experimental 970421//",
    "-//W3C//DTD W3 HTML//",
    "-//W3O//DTD W3 HTML 3.0//",
    "-//WebTechs//DTD Mozilla HTML 2.0//",
    "-//WebTechs//DTD Mozilla HTML//",
];

/// E90-M5: the document mode a DOCTYPE token selects (HTML §13.2.6.4.1).
fn doctype_mode(
    name: &str,
    public: Option<&str>,
    system: Option<&str>,
    force_quirks: bool,
) -> DocumentMode {
    let p = public.unwrap_or("");
    let is = |id: Option<&str>, v: &str| id.is_some_and(|id| id.eq_ignore_ascii_case(v));
    let starts = |prefixes: &[&str]| {
        prefixes
            .iter()
            .any(|x| p.get(..x.len()).is_some_and(|h| h.eq_ignore_ascii_case(x)))
    };
    let html401 = starts(&[
        "-//W3C//DTD HTML 4.01 Frameset//",
        "-//W3C//DTD HTML 4.01 Transitional//",
    ]);
    if force_quirks
        || name != "html"
        || is(public, "-//W3O//DTD W3 HTML Strict 3.0//EN//")
        || is(public, "-/W3C/DTD HTML 4.0 Transitional/EN")
        || is(public, "HTML")
        || is(
            system,
            "http://www.ibm.com/data/dtd/v11/ibmxhtml1-transitional.dtd",
        )
        || starts(QUIRKS_PUBLIC_PREFIXES)
        || (system.is_none() && html401)
    {
        DocumentMode::Quirks
    } else if html401
        || starts(&[
            "-//W3C//DTD XHTML 1.0 Frameset//",
            "-//W3C//DTD XHTML 1.0 Transitional//",
        ])
    {
        DocumentMode::LimitedQuirks
    } else {
        DocumentMode::NoQuirks
    }
}

struct TreeBuilder {
    doc: Document,
    open: Vec<NodeId>,
    mode: Mode,
    head: Option<NodeId>,
    /// E95-M7: the head was re-opened for a late head element (`</head><script>`)
    /// whose content is still being read; closing it returns to AfterHead.
    head_reopened: bool,
    /// E91-M5: the document mode when there is no doctype.
    no_doctype_mode: DocumentMode,
    /// E108-M7: of a fragment: the name of the element its content is for.
    context: Option<String>,
    /// E108-M7: the last character went before a table.
    fostering: bool,
    /// E151-M13: `Tokenizer::scripting`.
    scripting: bool,
}

impl TreeBuilder {
    fn new() -> Self {
        TreeBuilder {
            doc: Document::new(),
            open: Vec::new(),
            mode: Mode::Initial,
            head: None,
            head_reopened: false,
            no_doctype_mode: DocumentMode::Quirks,
            context: None,
            fostering: false,
            scripting: true,
        }
    }

    fn is_head_element(&self, name: &str) -> bool {
        is_head_element(name) || name == "noscript" && self.scripting
    }

    /// Whether we are inside SVG foreign content: an `<svg>` is on the
    /// open-elements stack (so SVG mode clears when it is popped by ANY
    /// mechanism — explicit `</svg>`, `</div>` truncation, etc., E9-M1 §1.3) and
    /// E108-M4: no element whose content is HTML again is open in it.
    fn in_svg(&self) -> bool {
        let names = self.open.iter().rev().filter_map(|&n| self.doc.tag_name(n));
        let mut ends = names.filter(|n| matches!(*n, "svg" | "foreignObject" | "desc" | "title"));
        ends.next() == Some("svg")
    }

    fn current(&self) -> NodeId {
        *self
            .open
            .last()
            .expect("open stack non-empty in body modes")
    }

    fn insert_element(&mut self, name: &str, attrs: Vec<Attr>) -> NodeId {
        let el = self.doc.create_element(name);
        if let starfish_dom::NodeKind::Element(e) = &mut self.doc.node_mut(el).kind {
            e.attrs = attrs;
        }
        // E108-M7: what is not a part of a table goes before it.
        let part = matches!(
            name,
            "caption" | "colgroup" | "tbody" | "thead" | "tfoot" | "tr" | "td" | "th" | "style" | "script" | "template"
                | "form"
        );
        let hidden = |a: &str| a.eq_ignore_ascii_case("hidden");
        let part = part || name == "input" && self.doc.get_attribute(el, "type").is_some_and(hidden);
        self.insert(el, !part && self.in_table());
        el
    }

    /// Insert an element with its tag/attr names stored case-preserved (SVG
    /// foreign content, E9-M1 §2).
    fn insert_element_ns(&mut self, name: &str, attrs: Vec<Attr>) -> NodeId {
        let el = self.doc.create_element_ns(name);
        if let starfish_dom::NodeKind::Element(e) = &mut self.doc.node_mut(el).kind {
            e.attrs = attrs;
        }
        self.insert(el, self.in_table());
        el
    }

    fn insert_text(&mut self, c: char) {
        let parent = self.current();
        let mut buf = [0u8; 4];
        let s = c.encode_utf8(&mut buf);
        // E108-M7: text in a table goes before it.
        // shortcut: not the white space it starts with.
        self.fostering = self.in_table() && (self.fostering || !c.is_ascii_whitespace());
        if self.fostering {
            let table = self.innermost(&["table"]).map(|i| self.open[i]);
            let before = table.and_then(|t| self.doc.prev_sibling(t));
            if let Some(starfish_dom::NodeKind::Text(t)) = before.map(|b| &mut self.doc.node_mut(b).kind) {
                t.push(c);
            } else {
                let t = self.doc.create_text(s);
                self.insert(t, true);
            }
            return;
        }
        if !self.doc.append_text(parent, s) {
            let t = self.doc.create_text(s);
            self.doc.append_child(parent, t);
        }
    }

    fn insert_comment_under(&mut self, parent: NodeId, data: &str) {
        let c = self.doc.create_comment(data);
        self.doc.append_child(parent, c);
    }

    /// E108-M4: give `el` the attributes it does not have yet (a second
    /// `<html>` / `<body>` start tag adds to the element there is).
    fn add_missing_attrs(&mut self, el: NodeId, attrs: Vec<Attr>) {
        if let starfish_dom::NodeKind::Element(e) = &mut self.doc.node_mut(el).kind {
            for a in attrs {
                if !e.attrs.iter().any(|b| b.name == a.name) {
                    e.attrs.push(a);
                }
            }
        }
    }

    /// Synthesize `<html>` under the document, push it, → BeforeHead.
    fn synthesize_html(&mut self) {
        let root = self.doc.root();
        let html = self.doc.create_element("html");
        self.doc.append_child(root, html);
        self.open.push(html);
        self.mode = Mode::BeforeHead;
    }

    /// Synthesize `<head>`, push it, record it, → InHead.
    fn synthesize_head(&mut self) {
        let head = self.insert_element("head", Vec::new());
        self.head = Some(head);
        self.open.push(head);
        self.mode = Mode::InHead;
    }

    /// Synthesize `<body>`, push it, → InBody.
    fn synthesize_body(&mut self) {
        let body = self.insert_element("body", Vec::new());
        self.open.push(body);
        self.mode = Mode::InBody;
    }

    fn build(mut self, input: &str) -> Document {
        let mut tok = Tokenizer::new(input);
        tok.scripting = self.scripting;
        // E134-M7: a line break right after these start tags is not content
        // (HTML §13.2.6.4.7).
        let mut after_start = false;
        loop {
            let token = tok.next_token();
            if after_start && token == Token::Character('\r') {
                continue; // of a `\r\n`
            }
            if std::mem::take(&mut after_start) && token == Token::Character('\n') {
                continue;
            }
            if let Token::StartTag { name, .. } = &token {
                after_start = matches!(name.as_str(), "pre" | "listing" | "textarea");
            }
            if matches!(token, Token::Eof) {
                self.process(Token::Eof);
                break;
            }
            self.process(token);
        }
        self.doc
    }

    /// Process one token in the current mode. Some branches re-enter `process`
    /// to "reprocess" the token after switching modes (the spec's reprocess).
    fn process(&mut self, token: Token) {
        // E108-M4: another `<html>` / `<body>` is not an element of its own.
        if let Token::StartTag { name, attrs, .. } = &token {
            let at = match name.as_str() {
                "html" => Some(0),
                "body" => Some(1),
                _ => None,
            };
            let el = at.and_then(|i| self.open.get(i).copied());
            let el = el.filter(|&n| self.doc.tag_name(n) == Some(name) && !self.in_svg());
            if let Some(el) = el {
                let attrs = attrs.clone();
                return self.add_missing_attrs(el, attrs);
            }
        }
        match self.mode {
            Mode::Initial => self.in_initial(token),
            Mode::BeforeHtml => self.in_before_html(token),
            Mode::BeforeHead => self.in_before_head(token),
            Mode::InHead => self.in_head(token),
            Mode::AfterHead => self.in_after_head(token),
            Mode::InBody => self.in_body(token),
            Mode::AfterBody => self.in_after_body(token),
        }
    }

    fn in_initial(&mut self, token: Token) {
        match token {
            Token::Doctype {
                name,
                public_id,
                system_id,
                force_quirks,
            } => {
                let root = self.doc.root();
                let dt = self.doc.create_doctype(&name);
                self.doc.append_child(root, dt);
                // E91-M5: carry the identifiers onto the DOM node.
                if let starfish_dom::NodeKind::Doctype(d) = &mut self.doc.node_mut(dt).kind {
                    d.public_id = public_id.clone().unwrap_or_default();
                    d.system_id = system_id.clone().unwrap_or_default();
                }
                let mode = doctype_mode(
                    &name,
                    public_id.as_deref(),
                    system_id.as_deref(),
                    force_quirks,
                );
                self.doc.set_mode(mode);
                self.mode = Mode::BeforeHtml;
            }
            Token::Comment(data) => {
                let root = self.doc.root();
                self.insert_comment_under(root, &data);
            }
            Token::Character(c) if c.is_ascii_whitespace() => {}
            other => {
                // E90-M5: no doctype → quirks mode (E91-M5: or the mode
                // `parse_in_mode` was given).
                self.doc.set_mode(self.no_doctype_mode);
                self.mode = Mode::BeforeHtml;
                self.process(other);
            }
        }
    }

    fn in_before_html(&mut self, token: Token) {
        match token {
            Token::Comment(data) => {
                let root = self.doc.root();
                self.insert_comment_under(root, &data);
            }
            Token::Character(c) if c.is_ascii_whitespace() => {}
            Token::StartTag { name, attrs, .. } if name == "html" => {
                self.synthesize_html();
                self.add_missing_attrs(self.current(), attrs);
            }
            Token::EndTag { ref name, .. }
                if !matches!(name.as_str(), "html" | "head" | "body") =>
            {
                // stray end tag before html: ignore
            }
            other => {
                self.synthesize_html();
                self.process(other);
            }
        }
    }

    fn in_before_head(&mut self, token: Token) {
        match token {
            Token::Comment(data) => {
                let parent = self.current();
                self.insert_comment_under(parent, &data);
            }
            Token::Character(c) if c.is_ascii_whitespace() => {}
            Token::StartTag { name, attrs, .. } if name == "head" => {
                let head = self.insert_element("head", attrs);
                self.head = Some(head);
                self.open.push(head);
                self.mode = Mode::InHead;
            }
            other => {
                self.synthesize_head();
                self.process(other);
            }
        }
    }

    fn in_head(&mut self, token: Token) {
        // If a head-child element (e.g. <title>, <style>) is open, its content
        // is parsed as ordinary markup (no RCDATA in M1): insert under it.
        let in_head_child = self.head != Some(self.current());

        match token {
            Token::Character(c) if in_head_child => self.insert_text(c),
            Token::Comment(data) => {
                let parent = self.current();
                self.insert_comment_under(parent, &data);
            }
            Token::Character(c) if c.is_ascii_whitespace() => {}
            // E108-M5: a second `<head>` is ignored here, after the head and
            // in the body (HTML §13.2.6.4.4-7); it used to hide what followed.
            Token::StartTag { ref name, .. } if name == "head" => {}
            Token::StartTag { name, attrs, .. } if self.is_head_element(&name) => {
                if is_void(&name) {
                    self.insert_element(&name, attrs);
                } else {
                    let el = self.insert_element(&name, attrs);
                    self.open.push(el);
                }
            }
            Token::EndTag { ref name, .. } if name == "head" => {
                self.open.pop();
                self.mode = Mode::AfterHead;
            }
            // `</script>` too: left to `other`, it popped the script instead of
            // the head and the body grew inside the head.
            Token::EndTag { ref name, .. } if self.is_head_element(name) => {
                // pop non-void head element if it is current
                if self.doc.tag_name(self.current()) == Some(name.as_str()) {
                    self.open.pop();
                }
                self.leave_reopened_head();
            }
            other => {
                // anything not belonging in head: pop head, → AfterHead, reprocess
                self.open.pop();
                self.mode = Mode::AfterHead;
                self.leave_reopened_head();
                self.process(other);
            }
        }
    }

    fn in_after_head(&mut self, token: Token) {
        match token {
            Token::Comment(data) => {
                let parent = self.current();
                self.insert_comment_under(parent, &data);
            }
            Token::Character(c) if c.is_ascii_whitespace() => {}
            Token::StartTag { ref name, .. } if name == "head" => {}
            Token::StartTag { ref name, .. } if name == "body" => {
                let attrs = match token {
                    Token::StartTag { attrs, .. } => attrs,
                    _ => unreachable!(),
                };
                let body = self.insert_element("body", attrs);
                self.open.push(body);
                self.mode = Mode::InBody;
            }
            Token::StartTag { ref name, .. } if self.is_head_element(name) => {
                // late head element: process in head temporarily
                if let Some(head) = self.head {
                    self.open.push(head);
                    self.mode = Mode::InHead;
                    self.process(token);
                    // E95-M7: a non-void element (`<script>`, `<style>`, `<title>`)
                    // stays open in head until its end tag, so its text lands
                    // in it (it used to become body text and never ran).
                    self.head_reopened = true;
                    self.leave_reopened_head();
                }
            }
            other => {
                self.synthesize_body();
                self.process(other);
            }
        }
    }

    /// E95-M7: once a re-opened head has no open child left, pop it and go
    /// back to AfterHead (HTML §13.2.6.4.6: "remove the head element pointer
    /// from the stack of open elements").
    fn leave_reopened_head(&mut self) {
        let Some(head) = self.head.filter(|_| self.head_reopened) else {
            return;
        };
        if self.open.contains(&head) && self.current() != head {
            return; // a child is still open
        }
        while let Some(n) = self.open.pop() {
            if n == head {
                break;
            }
        }
        self.mode = Mode::AfterHead;
        self.head_reopened = false;
    }

    fn in_body(&mut self, token: Token) {
        match token {
            Token::Character(c) => self.insert_text(c),
            Token::Comment(data) => {
                let parent = self.current();
                self.insert_comment_under(parent, &data);
            }
            Token::Doctype { .. } => {} // stray doctype in body: ignore
            Token::StartTag { ref name, .. } if name == "head" && !self.in_svg() => {}
            Token::StartTag {
                name,
                mut attrs,
                self_closing,
            } => {
                // SVG foreign content: in SVG mode (or entering it via <svg>),
                // E108-M4: give the names SVG's case, honor self-closing, and skip
                // HTML auto-close/void logic (E9-M1 §1.3). The `<svg>` element
                // itself isn't on `open` yet, so gate on `name == "svg"` too.
                if LEAVES_SVG.contains(&name.as_str()) {
                    while self.in_svg() {
                        self.open.pop();
                    }
                }
                let svg = name == "svg" || self.in_svg();
                if svg {
                    for a in &mut attrs {
                        a.name = svg_name(&a.name, SVG_ATTRS).to_string();
                    }
                    let el = self.insert_element_ns(svg_name(&name, SVG_TAGS), attrs);
                    if !self_closing {
                        self.open.push(el);
                    }
                } else {
                    self.auto_close_for(&name);
                    let part = matches!(
                        name.as_str(),
                        "caption" | "colgroup" | "col" | "tbody" | "thead" | "tfoot" | "tr" | "td" | "th"
                    );
                    if part && !self.open_table_part(&name) {
                        return; // E108-M7: not in a table
                    }
                    if !part && self.innermost(&["colgroup"]) == Some(self.open.len() - 1) {
                        self.open.pop(); // E108-M7: holds nothing but `<col>`
                    }
                    if name == "table" && self.in_table() {
                        self.close_element("table"); // E108-M7
                    }
                    if is_void(&name) || name == "form" && self.in_table() {
                        self.insert_element(&name, attrs);
                    } else {
                        let el = self.insert_element(&name, attrs);
                        self.open.push(el);
                    }
                }
            }
            Token::EndTag { name } => {
                if self.in_svg() || name == "foreignobject" {
                    self.close_element(svg_name(&name, SVG_TAGS));
                    return;
                }
                if name == "body" || name == "html" {
                    self.mode = Mode::AfterBody;
                    return;
                }
                // E211-M6: `</br>` is a `<br>` (HTML §13.2.6.4.7).
                if name == "br" {
                    return self.process(Token::StartTag { name, attrs: Vec::new(), self_closing: false });
                }
                if name == "p" && !self.p_in_scope() {
                    return; // E90-M5: a `</p>` in a cell spares a `<p>` around the table
                }
                self.close_element(&name);
            }
            Token::Eof => {
                self.open.clear();
            }
        }
    }

    fn in_after_body(&mut self, token: Token) {
        match token {
            Token::Comment(data) => {
                // trailing comments go under <html> (open[0])
                let html = self
                    .open
                    .first()
                    .copied()
                    .unwrap_or_else(|| self.doc.root());
                self.insert_comment_under(html, &data);
            }
            Token::Character(c) if c.is_ascii_whitespace() => {}
            Token::Eof => {
                self.open.clear();
            }
            other => {
                // stray content after body: reprocess in body (lenient)
                self.mode = Mode::InBody;
                self.process(other);
            }
        }
    }

    /// Minimal auto-close: a new start tag closes a currently-open implied
    /// element. `<p>`-ish block tags close an open `<p>`; list/def items close
    /// a same-kind open item; `<option>` closes an open `<option>`.
    fn auto_close_for(&mut self, name: &str) {
        // a <p> in scope is closed by p and common block tags
        const CLOSES_P: &[&str] = &[
            "address",
            "article",
            "aside",
            "blockquote",
            "center",
            "dd",
            "details",
            "dialog",
            "dir",
            "div",
            "dl",
            "dt",
            "fieldset",
            "figcaption",
            "figure",
            "footer",
            "form",
            "h1",
            "h2",
            "h3",
            "h4",
            "h5",
            "h6",
            "header",
            "hgroup",
            "hr",
            "li",
            "listing",
            "main",
            "menu",
            "nav",
            "ol",
            "p",
            "plaintext",
            "pre",
            "search",
            "section",
            "summary",
            "table",
            "ul",
            "xmp",
        ];
        // E90-M5: in quirks mode a `<table>` does not close an open `<p>`.
        let quirks_table = name == "table" && self.doc.mode() == DocumentMode::Quirks;
        if CLOSES_P.contains(&name) && !quirks_table && self.p_in_scope() {
            self.close_element("p");
        }
        // E151-M12: a new <li> closes the nearest open <li>, a <dt> or <dd> one of
        // these, also across a <div> or <p> (e.g. <li><div>a<li>b nests the second li
        // under <ul>), but not across another block: a nested list has its own.
        let items: &[&str] = match name {
            "li" => &["li"],
            "dt" | "dd" => &["dt", "dd"],
            _ => &[],
        };
        let stops = |t: &str| {
            items.contains(&t) || SPECIAL.contains(&t) && !matches!(t, "address" | "div" | "p")
        };
        let open = self.open.iter().rposition(|&n| self.doc.tag_name(n).is_some_and(stops));
        let tag = |i: usize| self.doc.tag_name(self.open[i]);
        let is_item = |&i: &usize| tag(i).is_some_and(|t| items.contains(&t));
        if let Some(i) = open.filter(|i| !items.is_empty() && is_item(i)) {
            self.open.truncate(i);
        }
        // E217-M1: the part of a ruby before this one ends (HTML §13.2.6.4.7).
        if matches!(name, "rb" | "rt" | "rtc" | "rp") {
            let scope = self.innermost(&["ruby", "applet", "caption", "table", "td", "th", "marquee", "object", "template"]);
            if scope.is_some_and(|i| self.doc.tag_name(self.open[i]) == Some("ruby")) {
                let ends = |t: &str| {
                    matches!(t, "dd" | "dt" | "li" | "optgroup" | "option" | "p" | "rb" | "rp" | "rt")
                        || t == "rtc" && matches!(name, "rb" | "rtc")
                };
                while self.doc.tag_name(self.current()).is_some_and(ends) {
                    self.open.pop();
                }
            }
        }
        if name == "option" && self.open_has("option") {
            self.close_element("option");
        }
        // optgroup closes an open option, then a previous optgroup.
        if name == "optgroup" {
            if self.open_has("option") {
                self.close_element("option");
            }
            if self.open_has("optgroup") {
                self.close_element("optgroup");
            }
        }
    }

    /// Whether an open `<p>` is in button scope (HTML §13.2.4.2): on the stack
    /// above the innermost boundary element (E90-M5: only a quirks-mode `<p>`
    /// can be outside a table), so a block in a cell does not close it and pop
    /// the table.
    // E92-M5: the full button-scope set. The stack keeps no namespaces, so the
    // MathML / SVG integration points match by (case-preserved) name.
    // shortcut: `annotation-xml` (an integration point only with an HTML
    // `encoding`) is not a boundary; add it when MathML gets a namespace.
    fn p_in_scope(&self) -> bool {
        for &n in self.open.iter().rev() {
            match self.doc.tag_name(n) {
                Some("p") => return true,
                Some(
                    "applet" | "caption" | "html" | "table" | "td" | "th" | "marquee" | "object"
                    | "template" | "button" | "mi" | "mo" | "mn" | "ms" | "mtext" | "foreignObject"
                    | "desc" | "title",
                ) => return false,
                _ => {}
            }
        }
        false
    }

    /// Whether an element named `name` is anywhere on the open stack.
    fn open_has(&self, name: &str) -> bool {
        self.open
            .iter()
            .any(|&n| self.doc.tag_name(n) == Some(name))
    }

    /// E108-M7: the name of an open element; the body of a fragment has that of
    /// its context element (HTML §13.4).
    fn context_name(&self, n: NodeId) -> Option<&str> {
        match &self.context {
            Some(c) if self.open.get(1) == Some(&n) => Some(c),
            _ => self.doc.tag_name(n),
        }
    }

    /// The index on the open stack of the innermost element that is one of `names`.
    fn innermost(&self, names: &[&str]) -> Option<usize> {
        self.open.iter().rposition(|&n| self.context_name(n).is_some_and(|t| names.contains(&t)))
    }

    /// E108-M7: make the current element one the part `name` of a table can be
    /// in (HTML §13.2.6.4.9 and on): close what is open in the table and add the
    /// `<tbody>` / `<tr>` / `<colgroup>` left out. False if there is no table.
    fn open_table_part(&mut self, name: &str) -> bool {
        let parents: &[&str] = match name {
            "td" | "th" => &["tr", "tbody", "thead", "tfoot", "table", "template"],
            "tr" => &["tbody", "thead", "tfoot", "table", "template"],
            "col" => &["colgroup", "table", "template"],
            _ => &["table", "template"],
        };
        let scope = self.innermost(&["table", "template"]).unwrap_or(0);
        let Some(parent) = self.innermost(parents).filter(|i| *i >= scope) else {
            return false;
        };
        self.open.truncate(parent + 1);
        let implied: &[&str] = match (name, self.context_name(self.open[parent])) {
            ("td" | "th", Some("table")) => &["tbody", "tr"],
            ("td" | "th", Some("tbody" | "thead" | "tfoot")) => &["tr"],
            ("tr", Some("table")) => &["tbody"],
            ("col", Some("table")) => &["colgroup"],
            _ => &[],
        };
        for name in implied {
            let el = self.insert_element(name, Vec::new());
            self.open.push(el);
        }
        true
    }

    /// Whether the current element is a table, row group or row, which hold
    /// nothing but their parts.
    fn in_table(&self) -> bool {
        self.open
            .last()
            .and_then(|&n| self.context_name(n))
            .is_some_and(|t| matches!(t, "table" | "tbody" | "thead" | "tfoot" | "tr"))
    }

    /// E108-M7: put `node` where the next content goes: in the current element,
    /// or before the table when `foster` (HTML §13.2.6.1).
    fn insert(&mut self, node: NodeId, foster: bool) {
        let table = self.innermost(&["table"]).map(|i| self.open[i]).filter(|_| foster);
        match table.and_then(|t| Some((t, self.doc.parent(t)?))) {
            Some((table, parent)) => {
                let _ = self.doc.insert_before(parent, node, Some(table));
            }
            None => self.doc.append_child(self.current(), node),
        }
    }

    /// Search the open stack top-down for `name`; if found, pop through it.
    /// Void elements are never on the stack, so their end tags are ignored.
    fn close_element(&mut self, name: &str) {
        let Some(idx) = self.open.iter().rposition(|&n| self.doc.tag_name(n) == Some(name)) else {
            return; // not found: stray end tag, ignore
        };
        // E108-M7: not out of the table (or the cell) it is in.
        let scope = match name {
            "table" | "caption" | "tbody" | "thead" | "tfoot" | "tr" | "td" | "th" => {
                self.innermost(&["table", "template"])
            }
            _ => self.innermost(&["table", "template", "td", "th", "caption"]),
        };
        if idx >= scope.unwrap_or(0) {
            self.open.truncate(idx);
        }
    }
}

/// The special elements of HTML §13.2.4.2 that hold others.
#[rustfmt::skip]
const SPECIAL: &[&str] = &[
    "address", "applet", "article", "aside", "blockquote", "body", "button", "caption", "center",
    "colgroup", "dd", "details", "dir", "div", "dl", "dt", "fieldset", "figcaption", "figure",
    "footer", "form", "h1", "h2", "h3", "h4", "h5", "h6", "header", "hgroup", "html", "li",
    "listing", "main", "marquee", "menu", "nav", "noscript", "object", "ol", "p", "pre", "search",
    "section", "select", "summary", "table", "tbody", "td", "template", "tfoot", "th", "thead",
    "tr", "ul", "xmp", "mi", "mo", "mn", "ms", "mtext", "foreignObject", "desc", "title",
];

/// E108-M4: `name` (lowercase, as every name in HTML source) with the capitals
/// the element or attribute has in SVG (HTML §13.2.6.5).
fn svg_name<'a>(name: &'a str, table: &[&'static str]) -> &'a str {
    table.iter().find(|n| n.eq_ignore_ascii_case(name)).copied().unwrap_or(name)
}

#[rustfmt::skip]
const SVG_TAGS: &[&str] = &[
    "altGlyph", "altGlyphDef", "altGlyphItem", "animateColor", "animateMotion",
    "animateTransform", "clipPath", "feBlend", "feColorMatrix", "feComponentTransfer",
    "feComposite", "feConvolveMatrix", "feDiffuseLighting", "feDisplacementMap",
    "feDistantLight", "feDropShadow", "feFlood", "feFuncA", "feFuncB", "feFuncG", "feFuncR",
    "feGaussianBlur", "feImage", "feMerge", "feMergeNode", "feMorphology", "feOffset",
    "fePointLight", "feSpecularLighting", "feSpotLight", "feTile", "feTurbulence",
    "foreignObject", "glyphRef", "linearGradient", "radialGradient", "textPath",
];

#[rustfmt::skip]
const SVG_ATTRS: &[&str] = &[
    "attributeName", "attributeType", "baseFrequency", "baseProfile", "calcMode",
    "clipPathUnits", "diffuseConstant", "edgeMode", "filterUnits", "glyphRef",
    "gradientTransform", "gradientUnits", "kernelMatrix", "kernelUnitLength", "keyPoints",
    "keySplines", "keyTimes", "lengthAdjust", "limitingConeAngle", "markerHeight",
    "markerUnits", "markerWidth", "maskContentUnits", "maskUnits", "numOctaves", "pathLength",
    "patternContentUnits", "patternTransform", "patternUnits", "pointsAtX", "pointsAtY",
    "pointsAtZ", "preserveAlpha", "preserveAspectRatio", "primitiveUnits", "refX", "refY",
    "repeatCount", "repeatDur", "requiredExtensions", "requiredFeatures", "specularConstant",
    "specularExponent", "spreadMethod", "startOffset", "stdDeviation", "stitchTiles",
    "surfaceScale", "systemLanguage", "tableValues", "targetX", "targetY", "textLength",
    "viewBox", "viewTarget", "xChannelSelector", "yChannelSelector", "zoomAndPan",
];

/// E108-M4: HTML start tags that end SVG content (HTML §13.2.6.5).
#[rustfmt::skip]
const LEAVES_SVG: &[&str] = &[
    "b", "big", "blockquote", "body", "br", "center", "code", "dd", "div", "dl", "dt", "em",
    "embed", "h1", "h2", "h3", "h4", "h5", "h6", "head", "hr", "i", "img", "li", "listing",
    "menu", "meta", "nobr", "ol", "p", "pre", "ruby", "s", "small", "span", "strong", "strike",
    "sub", "sup", "table", "tt", "u", "ul", "var",
];

/// Parse an HTML document string into a DOM `Document`. Infallible/lenient.
pub fn parse(html: &str) -> Document {
    let mut doc = TreeBuilder::new().build(html);
    attach_declarative_shadow_roots(&mut doc, false);
    doc.move_template_contents(); // E112-M3
    doc
}

/// E151-M13: `parse` for a document whose scripts do not run: a `<noscript>` holds
/// elements.
pub fn parse_without_scripts(html: &str) -> Document {
    let mut doc = TreeBuilder { scripting: false, ..TreeBuilder::new() }.build(html);
    attach_declarative_shadow_roots(&mut doc, false);
    doc.move_template_contents(); // E112-M3
    doc
}

/// E91-M5: parse a doctype-less string in document mode `mode` — fragment
/// parsing (`innerHTML` etc.) follows the owner document's mode. E108-M7:
/// `context`: the name of the element that a fragment is for, which is then the
/// `<body>` (`html` starts with one).
/// `scripting`: whether scripts run there, as in [`parse_without_scripts`].
/// `shadows`: whether a `<template shadowrootmode>` is a shadow root (E230-M1).
pub fn parse_in_mode(html: &str, context: Option<&str>, mode: DocumentMode, scripting: bool, shadows: bool) -> Document {
    // E232-M3: "normalize newlines" (Infra).
    let lines = html.contains('\r').then(|| html.replace("\r\n", "\n").replace('\r', "\n"));
    let html = lines.as_deref().unwrap_or(html);
    let mut tb = TreeBuilder { scripting, ..TreeBuilder::new() };
    tb.context = context.map(str::to_string);
    tb.no_doctype_mode = mode;
    let mut doc = tb.build(html);
    if shadows {
        attach_declarative_shadow_roots(&mut doc, context.is_some());
    }
    doc.move_template_contents(); // E112-M3
    doc
}

/// E33-M1: declarative Shadow DOM. After the tree is built, turn every
/// `<template shadowrootmode="open|closed">` into a shadow root on its parent
/// element: attach the shadow root, MOVE the template's children into it, then
/// detach the template from the light tree. Only the first qualifying template
/// per host applies (one shadow root per host). `fragment`: the `<body>` stands for the
/// element the markup is for, which gets none.
fn attach_declarative_shadow_roots(doc: &mut Document, fragment: bool) {
    // Snapshot all node ids before mutating (children move + detach).
    let all: Vec<NodeId> = (0..doc.node_count()).map(NodeId::from_index).collect();
    for t in all {
        if doc.tag_name(t) != Some("template") {
            continue;
        }
        let mode = match doc.get_attribute(t, "shadowrootmode") {
            Some(v) if v.eq_ignore_ascii_case("open") => ShadowMode::Open,
            Some(v) if v.eq_ignore_ascii_case("closed") => ShadowMode::Closed,
            _ => continue,
        };
        let Some(host) = doc.parent(t) else { continue };
        // Host must be an element that does not already have a shadow root, and may.
        // shortcut: the definition of a custom element is not known here (`disabledFeatures`).
        let fits = doc.tag_name(host).is_some_and(|n| is_shadow_host_name(n) && !(fragment && n == "body"));
        if !fits || doc.shadow_root(host).is_some() {
            continue;
        }
        let sr = doc.attach_shadow(host, mode);
        if doc.get_attribute(t, "shadowrootdelegatesfocus").is_some() {
            doc.set_delegates_focus(host); // E194-M1
        }
        // E230-M1
        let has = |name| doc.get_attribute(t, name).is_some();
        let (clonable, serializable) = (has("shadowrootclonable"), has("shadowrootserializable"));
        let manual = doc.get_attribute(t, "shadowrootslotassignment").is_some_and(|v| v.eq_ignore_ascii_case("manual"));
        doc.set_shadow_flags(sr, ShadowFlags { clonable, serializable, declarative: true });
        if manual {
            doc.set_manual_slot_assignment(sr);
        }
        for c in doc.children(t) {
            doc.append_child(sr, c);
        }
        doc.detach(t);
    }
}

#[cfg(test)]
mod e92_tests {
    use super::*;

    /// The tag chain from the `n`-th `<p>` up to `<body>`.
    fn p_ancestors(html: &str, n: usize) -> Vec<String> {
        let doc = crate::parse(html);
        let mut id = (0..doc.node_count())
            .map(NodeId::from_index)
            .filter(|&i| doc.tag_name(i) == Some("p"))
            .nth(n)
            .unwrap();
        let mut chain = Vec::new();
        while let Some(t) = doc.tag_name(id).filter(|t| *t != "body") {
            chain.push(t.to_string());
            id = doc.parent(id).unwrap();
        }
        chain
    }

    /// E217-M1
    #[test]
    fn parts_of_a_ruby_end_the_one_before() {
        let doc = parse("<ruby><rb>a<rb>b<rt>c<rt>d<rtc>e<rt>f<rtc>g</ruby><rb><rt>h");
        let shape = |n: NodeId| doc.outer_html(n);
        let body = doc.first_child(doc.root()).and_then(|h| doc.last_child(h)).unwrap();
        assert_eq!(shape(body), "<body><ruby><rb>a</rb><rb>b</rb><rt>c</rt><rt>d</rt><rtc>e<rt>f</rt></rtc><rtc>g</rtc></ruby><rb><rt>h</rt></rb></body>");
    }

    /// E92-M5: `button` / `object` bound the `p` button scope, so a `<p>` in
    /// them nests instead of closing the outer `<p>`.
    #[test]
    fn p_button_scope_boundaries() {
        for b in ["button", "object", "marquee"] {
            let html = format!("<!DOCTYPE html><p>a<{b}><p>b");
            assert_eq!(p_ancestors(&html, 1), ["p", b, "p"], "{html}");
        }
        // Without a boundary the second `<p>` still closes the first.
        assert_eq!(p_ancestors("<!DOCTYPE html><p>a<span><p>b", 1), ["p"]);
    }
}

#[cfg(test)]
mod e95_tests {
    use super::*;

    #[test]
    fn the_line_break_after_a_pre_tag_is_dropped() {
        // E134-M7: one, and only right after the tag.
        let text = |html: &str| {
            let doc = crate::parse(&format!("<!DOCTYPE html><body>{html}"));
            let nodes = (0..doc.node_count()).map(NodeId::from_index);
            let texts = nodes.filter_map(|n| match doc.kind(n) {
                starfish_dom::NodeKind::Text(t) => Some(t.clone()),
                _ => None,
            });
            texts.collect::<Vec<_>>()
        };
        assert_eq!(text("<pre>\n\na\n</pre>"), ["\na\n"]);
        assert_eq!(text("<textarea>\r\na</textarea>"), ["a"]);
        assert_eq!(text("<pre><b>\na</b></pre><p>\na"), ["\na", "\na"]);
    }

    /// E95-M7: a `<script>` / `<style>` / `<title>` after `</head>` goes into
    /// the head with its text (it used to stay empty, its text becoming body
    /// text), and the parser returns to AfterHead for what follows.
    #[test]
    fn late_head_element_keeps_its_text() {
        let doc = crate::parse(
            "<!DOCTYPE html><head></head><script>var a=1</script> <link rel=x><body><p>t",
        );
        let find = |tag: &str| {
            (0..doc.node_count())
                .map(NodeId::from_index)
                .find(|&n| doc.tag_name(n) == Some(tag))
                .unwrap()
        };
        let script = find("script");
        assert_eq!(doc.tag_name(doc.parent(script).unwrap()), Some("head"));
        let text = doc.first_child(script).map(|t| doc.kind(t));
        assert!(
            matches!(text, Some(starfish_dom::NodeKind::Text(t)) if t == "var a=1"),
            "{text:?}"
        );
        assert_eq!(
            doc.tag_name(doc.parent(find("link")).unwrap()),
            Some("head")
        );
        let body = find("body");
        assert_eq!(doc.tag_name(doc.parent(body).unwrap()), Some("html"));
        assert_eq!(doc.tag_name(doc.first_child(body).unwrap()), Some("p"));
    }

    // E108-M5
    #[test]
    fn a_second_head_is_ignored() {
        for html in ["<head><style></style><head><body><p>x", "<p>a<head><b>x"] {
            let doc = crate::parse(html);
            let heads = (0..doc.node_count()).filter(|&i| doc.tag_name(NodeId::from_index(i)) == Some("head")).count();
            assert_eq!(heads, 1, "{html}");
        }
    }
}
