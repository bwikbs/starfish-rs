//! E198-M4: a node as XML, for `XMLSerializer` ("the XML serialization", DOM
//! Parsing §3.2.1). Nothing is refused: what is not well-formed is written as it is.

use boa_engine::Context;
use starfish_dom::{Document, NodeId, NodeKind};

use super::interfaces::{split_qname, XHTML_NS, XMLNS_NS, XML_NS};
use super::members::{attrs_with_ns, element_names};
use super::NodeHandle;

/// The prefixes of the namespaces in scope, (namespace, prefix), the nearest last.
type Prefixes = Vec<(String, String)>;

/// As `outerHTML` has it: what is nested deeper is left out.
const MAX_DEPTH: usize = 512;

pub(crate) fn serialize(ctx: &Context, node: &NodeHandle) -> String {
    let mut w = Writer { ctx, out: String::new(), made: 0 };
    w.node(node, "", &vec![(XML_NS.into(), "xml".into())], 0);
    w.out
}

/// The children of `node`: `innerHTML` in a document of XML.
pub(crate) fn serialize_children(ctx: &Context, node: &NodeHandle) -> String {
    let mut w = Writer { ctx, out: String::new(), made: 0 };
    w.children(node, node.id, "", &vec![(XML_NS.into(), "xml".into())], 0);
    w.out
}

/// `markup` for `innerHTML` and the like in `context`, a node in a document of XML ("XML
/// fragment parsing algorithm", HTML §14.4), or why it is not well-formed.
pub(crate) fn parse(ctx: &Context, context: &NodeHandle, markup: &str) -> Result<(Document, Vec<NodeId>), String> {
    let mut names = Vec::<(String, String)>::new();
    let mut ns = XHTML_NS.to_string();
    if context.shared.borrow().tag_name(context.id).is_some() {
        ns = element_names(ctx, context).0;
        let up = |id: &NodeId| context.shared.borrow().parent(*id);
        for id in std::iter::successors(Some(context.id), up) {
            let doc = context.shared.borrow();
            for name in doc.attribute_names(id) {
                if name.starts_with("xmlns:") && !names.iter().any(|(n, _)| *n == name) {
                    let value = doc.get_attribute(id, &name).unwrap_or_default().to_string();
                    names.push((name, value));
                }
            }
        }
    }
    let mut text = "<x xmlns=\"".to_string();
    escape(&ns, true, &mut text);
    for (name, value) in names {
        text.push_str(&format!("\" {name}=\""));
        escape(&value, true, &mut text);
    }
    text.push_str(&format!("\">{markup}</x>"));
    let doc = starfish_html::try_parse_xml(&text)?;
    let roots = doc.first_child(doc.root()).map(|x| doc.children(x)).unwrap_or_default();
    // `</x><x>` closes what is around it.
    if doc.children(doc.root()).len() != 1 {
        return Err("a tag that was not opened".into());
    }
    Ok((doc, roots))
}

struct Writer<'a> {
    ctx: &'a Context,
    out: String,
    /// How many prefixes were made up.
    made: u32,
}

fn escape(s: &str, attribute: bool, out: &mut String) {
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' if attribute => out.push_str("&quot;"),
            '\t' if attribute => out.push_str("&#9;"),
            '\n' if attribute => out.push_str("&#xA;"),
            '\r' if attribute => out.push_str("&#xD;"),
            c => out.push(c),
        }
    }
}

/// The prefix for `ns`: `like` if it is one, else the nearest.
fn prefix_for(prefixes: &Prefixes, ns: &str, like: Option<&str>) -> Option<String> {
    let mut all = prefixes.iter().rev().filter(|(n, _)| n == ns).map(|(_, p)| p);
    let same = all.clone().find(|p| Some(p.as_str()) == like);
    same.or_else(|| all.next()).cloned()
}

impl Writer<'_> {
    fn node(&mut self, h: &NodeHandle, inherited: &str, prefixes: &Prefixes, depth: usize) {
        if depth > MAX_DEPTH {
            return;
        }
        let kind = h.shared.borrow().kind(h.id).clone();
        match kind {
            NodeKind::Element(_) => self.element(h, inherited, prefixes, depth),
            NodeKind::Text(t) if super::is_cdata(self.ctx, &h.shared, h.id) => {
                self.out.push_str(&format!("<![CDATA[{t}]]>"));
            }
            NodeKind::Text(t) => escape(&t, false, &mut self.out),
            NodeKind::Comment(c) => self.out.push_str(&format!("<!--{c}-->")),
            NodeKind::ProcessingInstruction(t, d) => self.out.push_str(&format!("<?{t} {d}?>")),
            NodeKind::Doctype(d) => {
                let ids = match (d.public_id.as_str(), d.system_id.as_str()) {
                    ("", "") => String::new(),
                    (p, "") => format!(" PUBLIC \"{p}\""),
                    ("", s) => format!(" SYSTEM \"{s}\""),
                    (p, s) => format!(" PUBLIC \"{p}\" \"{s}\""),
                };
                self.out.push_str(&format!("<!DOCTYPE {}{ids}>", d.name));
            }
            NodeKind::Document | NodeKind::DocumentFragment | NodeKind::ShadowRoot(_) => {
                self.children(h, h.id, inherited, prefixes, depth);
            }
        }
    }

    fn children(&mut self, h: &NodeHandle, of: NodeId, ns: &str, prefixes: &Prefixes, depth: usize) {
        let children = h.shared.borrow().children(of);
        for id in children {
            self.node(&NodeHandle { shared: h.shared.clone(), id }, ns, prefixes, depth + 1);
        }
    }

    /// Make a prefix for `ns` and declare it in the tag being written.
    fn declare(&mut self, prefix: Option<&str>, ns: &str, prefixes: &mut Prefixes) -> String {
        let prefix = prefix.map(str::to_string).unwrap_or_else(|| {
            self.made += 1;
            format!("ns{}", self.made)
        });
        prefixes.push((ns.into(), prefix.clone()));
        prefix
    }

    fn attribute(&mut self, prefix: Option<&str>, local: &str, value: &str) {
        self.out.push(' ');
        if let Some(p) = prefix {
            self.out.push_str(p);
            self.out.push(':');
        }
        self.out.push_str(local);
        self.out.push_str("=\"");
        escape(value, true, &mut self.out);
        self.out.push('"');
    }

    fn element(&mut self, h: &NodeHandle, inherited: &str, outer: &Prefixes, depth: usize) {
        let (ns, prefix, local) = element_names(self.ctx, h);
        let mut attrs = attrs_with_ns(self.ctx, h);
        // `setAttribute("xmlns", …)` declares nothing. `setAttribute("xmlns:a", …)` neither, but
        // pages mean it so, and to declare it twice would not be XML.
        attrs.retain(|(name, ns, _)| name != "xmlns" || !ns.is_empty());
        for a in attrs.iter_mut().filter(|a| a.1.is_empty() && a.0.starts_with("xmlns:")) {
            a.1 = XMLNS_NS.into();
        }
        let mut prefixes = outer.clone();
        // What this element declares itself: its default namespace and its prefixes.
        let mut default = None;
        let mut own: Vec<(String, String)> = Vec::new();
        for (name, _, value) in attrs.iter().filter(|a| a.1 == XMLNS_NS) {
            match split_qname(name, true) {
                (None, _) => default = Some(value.clone()),
                _ if value == XML_NS => {}
                (_, p) => {
                    own.push((p.into(), value.clone()));
                    let entry = (value.clone(), p.to_string());
                    if !prefixes.contains(&entry) {
                        prefixes.push(entry);
                    }
                }
            }
        }

        self.out.push('<');
        let mut below = inherited.to_string();
        let mut skip_default = false;
        // `xmlns` or `xmlns:prefix` to write after the name.
        let mut declared = None;
        let name = if inherited == ns {
            skip_default = default.is_some();
            if ns == XML_NS { format!("xml:{local}") } else { local.clone() }
        } else if let Some(p) = prefix_for(&prefixes, &ns, prefix.as_deref()).filter(|_| !ns.is_empty()) {
            if let Some(d) = default.as_ref().filter(|d| *d != XML_NS) {
                below = d.clone();
            }
            format!("{p}:{local}")
        } else if let Some(p) = prefix.as_deref().filter(|_| !ns.is_empty()) {
            let free = !own.iter().any(|(o, _)| o == p);
            let p = self.declare(free.then_some(p), &ns, &mut prefixes);
            if let Some(d) = &default {
                below = d.clone();
            }
            declared = Some(p.clone());
            own.push((p.clone(), ns.clone()));
            format!("{p}:{local}")
        } else {
            below = ns.clone();
            if default.as_deref() != Some(&ns) {
                skip_default = true;
                declared = Some(String::new());
            }
            local.clone()
        };
        self.out.push_str(&name);
        match declared.as_deref() {
            Some("") => self.attribute(None, "xmlns", &ns),
            Some(p) => self.attribute(Some("xmlns"), p, &ns),
            None => {}
        }

        for (name, a_ns, value) in &attrs {
            let (a_prefix, a_local) = split_qname(name, !a_ns.is_empty());
            if a_ns.is_empty() {
                self.attribute(None, a_local, value);
            } else if a_ns == XMLNS_NS {
                // One that says again what is so already is left out.
                let said = || outer.iter().rev().find(|(_, p)| p == a_local);
                let skip = value == XML_NS
                    || a_prefix.is_none() && skip_default
                    || a_prefix.is_some() && said().is_some_and(|(n, _)| n == value);
                if !skip {
                    self.attribute(a_prefix.map(|_| "xmlns"), a_local, value);
                }
            } else {
                let p = prefix_for(&prefixes, a_ns, a_prefix).unwrap_or_else(|| {
                    // E232-M3: its own prefix is not kept, but for XLink.
                    let free = a_prefix.filter(|p| a_ns == "http://www.w3.org/1999/xlink" && !own.iter().any(|(o, _)| o == p));
                    let p = self.declare(free, a_ns, &mut prefixes);
                    own.push((p.clone(), a_ns.clone()));
                    self.attribute(Some("xmlns"), &p, a_ns);
                    p
                });
                self.attribute(Some(&p), a_local, value);
            }
        }

        let content = match local == "template" && ns == XHTML_NS {
            true => h.shared.borrow().template_content_of(h.id).unwrap_or(h.id),
            false => h.id,
        };
        if h.shared.borrow().first_child(content).is_none() {
            if ns != XHTML_NS {
                return self.out.push_str("/>");
            }
            if starfish_dom::is_void(&local) {
                return self.out.push_str(" />");
            }
        }
        self.out.push('>');
        self.children(h, content, &below, &prefixes, depth);
        self.out.push_str(&format!("</{name}>"));
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn namespaces_are_declared_where_they_are_needed() {
        let js = "const S = (n) => console.log(new XMLSerializer().serializeToString(n));\
            S(document.body.firstChild);\
            const svg = document.createElementNS('http://www.w3.org/2000/svg', 'svg'), X = 'http://www.w3.org/1999/xlink';\
            svg.setAttribute('xmlns', 'http://www.w3.org/2000/svg'); svg.setAttribute('xmlns:xlink', X);\
            const use = document.createElementNS('http://www.w3.org/2000/svg', 'use');\
            use.setAttributeNS(X, 'xlink:href', '#a\"<'); svg.append(use); S(svg);\
            S(document.implementation.createDocumentType('a', 'b', 'c'));\
            const r = new DOMParser().parseFromString('<r xmlns:x=\"u\"><x:a/><b xmlns=\"v\">t &lt;</b></r>', 'text/xml'); S(r);\
            r.documentElement.firstChild.setAttributeNS('w', 'k', '1'); S(r);";
        let html = format!("<body><p id=a>x<br>&amp;</p><script>{js}</script>");
        let mut doc = starfish_html::parse(&html);
        let base = starfish_net::Url::parse("file:///x/").unwrap();
        let loader = starfish_net::LocalLoader;
        let out = crate::run_scripts(&mut doc, &base, &loader, Default::default(), 800.0);
        assert!(out.errors.is_empty(), "{:?}", out.errors);
        let lines: Vec<_> = out.console.iter().map(|m| m.text.as_str()).collect();
        assert_eq!(lines, [
            "<p xmlns=\"http://www.w3.org/1999/xhtml\" id=\"a\">x<br />&amp;</p>",
            "<svg xmlns=\"http://www.w3.org/2000/svg\" xmlns:xlink=\"http://www.w3.org/1999/xlink\">\
             <use xlink:href=\"#a&quot;&lt;\"/></svg>",
            "<!DOCTYPE a PUBLIC \"b\" \"c\">",
            "<r xmlns:x=\"u\"><x:a/><b xmlns=\"v\">t &lt;</b></r>",
            "<r xmlns:x=\"u\"><x:a xmlns:ns1=\"w\" ns1:k=\"1\"/><b xmlns=\"v\">t &lt;</b></r>",
        ]);
    }
}
