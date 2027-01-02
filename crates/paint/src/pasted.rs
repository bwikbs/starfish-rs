//! E192-M2: the clipboard's HTML, which any page may have written, as nodes that are
//! safe in the page it is pasted into: only what is listed here gets through, so
//! nothing in it runs a script, loads a document or covers the page.

use starfish_dom::{Document, NodeId, NodeKind};
use starfish_net::Url;

/// These stay; of any other element only what is in it does.
#[rustfmt::skip]
const KEPT: &[&str] = &[
    "a", "abbr", "address", "article", "aside", "b", "blockquote", "br", "caption", "center", "cite",
    "code", "col", "colgroup", "dd", "del", "dfn", "div", "dl", "dt", "em", "figcaption", "figure",
    "font", "footer", "h1", "h2", "h3", "h4", "h5", "h6", "header", "hr", "i", "img", "ins", "kbd",
    "li", "main", "mark", "nav", "ol", "p", "pre", "q", "rp", "rt", "ruby", "s", "samp", "section",
    "small", "span", "strike", "strong", "sub", "sup", "table", "tbody", "td", "tfoot", "th",
    "thead", "time", "tr", "tt", "u", "ul", "var",
];

/// These go with all that is in them.
#[rustfmt::skip]
const DROPPED: &[&str] = &[
    "audio", "canvas", "embed", "head", "iframe", "math", "noembed", "noframes", "noscript",
    "object", "script", "select", "style", "svg", "template", "textarea", "title", "video", "xmp",
];

// No `id` and no `data-…`: scripts of the page look for theirs.
#[rustfmt::skip]
const ATTRIBUTES: &[&str] = &[
    "align", "alt", "cite", "class", "color", "colspan", "datetime", "dir", "face", "height", "href",
    "lang", "rowspan", "size", "span", "src", "start", "style", "title", "type", "valign", "width",
];

/// How text looks; nothing that places a box or loads a file.
#[rustfmt::skip]
const PROPERTIES: &[&str] = &[
    "background-color", "color", "font-family", "font-size", "font-style", "font-variant",
    "font-weight", "letter-spacing", "line-height", "list-style-type", "text-align",
    "text-decoration", "text-decoration-color", "text-decoration-line", "text-decoration-style",
    "text-indent", "text-transform", "vertical-align", "white-space",
];

const DEPTH: usize = 256;

fn parse(html: &str) -> (Document, Vec<NodeId>) {
    let doc = starfish_html::parse_in_mode(&format!("<body>{html}"), Some("body"), Default::default(), false, true);
    let find = |n: NodeId, tag: &str| doc.children(n).into_iter().find(|&c| doc.tag_name(c) == Some(tag));
    let body = find(doc.root(), "html").and_then(|h| find(h, "body"));
    let roots = body.map(|b| doc.children(b)).unwrap_or_default();
    (doc, roots)
}

/// The nodes for `html`. `None` when it is no more than its text.
pub(crate) fn clean(html: &str) -> Option<(Document, Vec<NodeId>)> {
    let (src, roots) = parse(html);
    let mut out = Document::new();
    let top = out.create_element("div");
    roots.into_iter().for_each(|n| copy(&src, n, &mut out, top, 0));
    let roots = out.children(top);
    roots.iter().any(|&n| out.tag_name(n).is_some()).then_some((out, roots))
}

fn copy(src: &Document, n: NodeId, out: &mut Document, into: NodeId, depth: usize) {
    let mut into = into;
    match src.kind(n) {
        NodeKind::Text(t) => {
            let t = out.create_text(t);
            out.append_child(into, t);
        }
        NodeKind::Element(e) if depth < DEPTH && !DROPPED.contains(&e.name.as_str()) => {
            if KEPT.contains(&e.name.as_str()) {
                let el = out.create_element(&e.name);
                for a in e.attrs.iter().filter(|a| ATTRIBUTES.contains(&a.name.as_str())) {
                    if let Some(v) = value(&a.name, &a.value) {
                        out.set_attribute(el, &a.name, &v);
                    }
                }
                out.append_child(into, el);
                into = el;
            }
            src.children(n).into_iter().for_each(|c| copy(src, c, out, into, depth + 1));
        }
        _ => {}
    }
}

fn value(name: &str, value: &str) -> Option<String> {
    let schemes: &[&str] = match name {
        "href" | "cite" => &["http", "https", "mailto", "tel", "ftp"],
        "src" => &["http", "https", "data", "blob"],
        "style" => {
            let known = |d: &&str| d.split_once(':').is_some_and(|(p, _)| PROPERTIES.contains(&p.trim().to_ascii_lowercase().as_str()));
            let kept: Vec<&str> = value.split(';').filter(known).map(str::trim).collect();
            return (!kept.is_empty()).then(|| kept.join("; "));
        }
        _ => return Some(value.to_string()),
    };
    // A relative one is of a page that is not known here (`absolute` made it whole).
    let url = Url::parse(value).ok()?;
    schemes.contains(&url.scheme()).then(|| url.to_string())
}

/// `html` with the URLs of its links and images resolved against `base`, for a copy.
pub(crate) fn absolute(html: &str, base: &Url) -> String {
    let (mut doc, roots) = parse(html);
    for n in (0..doc.node_count()).map(NodeId::from_index) {
        for name in ["href", "src"] {
            if let Some(url) = doc.get_attribute(n, name).and_then(|v| base.join(v).ok()) {
                doc.set_attribute(n, name, url.as_str());
            }
        }
    }
    roots.into_iter().map(|n| doc.outer_html(n)).collect()
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_paste_brings_formats_and_nothing_that_runs() {
        let clean = |html: &str| {
            let (doc, roots) = super::clean(html)?;
            Some(roots.into_iter().map(|n| doc.outer_html(n)).collect::<String>())
        };
        for (html, kept) in [
            ("a <b>b</b> <i class=x>c</i>", "a <b>b</b> <i class=\"x\">c</i>"),
            ("<p onclick=f() id=i data-x=1>a</p>", "<p>a</p>"),
            ("<b>a</b><script>f()</script><style>b{}</style><svg><script>f()</script></svg>", "<b>a</b>"),
            ("<b>a</b><iframe srcdoc=x></iframe><object data=x>o</object><form><button>c</button></form>", "<b>a</b>c"),
            ("<a href=\" java\tscript:f()\">a</a><a href=data:text/html,x>b</a>", "<a>a</a><a>b</a>"),
            ("<a href=https://a.test/x>a</a><img src=x onerror=f()>", "<a href=\"https://a.test/x\">a</a><img>"),
            ("<b style='color: red; position: fixed; background: url(x); Font-Size: 9px'>a</b>", "<b style=\"color: red; Font-Size: 9px\">a</b>"),
            ("<div><template shadowrootmode=open><b>x</b></template>a</div>", "<div>a</div>"),
            ("<html><head><title>t</title></head><body onload=f()><u>a</u></body></html>", "<u>a</u>"),
        ] {
            assert_eq!(clean(html).as_deref(), Some(kept), "{html}");
        }
        assert_eq!(clean("a &amp; b<!--c-->"), None);
        assert!(clean(&"<b>".repeat(1000)).is_some());
    }
}
