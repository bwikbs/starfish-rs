//! starfish-html — a hand-rolled HTML tokenizer + tree builder that turns an
//! HTML document string into a `starfish_dom::Document`. Pragmatic subset of
//! the WHATWG HTML spec; no JavaScript, no networking. See the M1 design note.

mod entities;
pub mod tokenizer;
mod tree_builder;
mod xml;

pub use starfish_dom::{Document, NodeId};
pub use tree_builder::{parse, parse_in_mode, parse_without_scripts};
pub use xml::{parse_xml, try_parse_xml};

/// E198-M2: the document of a response of type `ty` (a MIME type without parameters):
/// markup, or text that is shown as it is (HTML §7.5.4), so that nothing in it runs.
/// `html` parses HTML.
pub fn parse_as(ty: &str, text: &str, html: impl FnOnce(&str) -> Document) -> Document {
    let xml = ty.ends_with("+xml") || matches!(ty, "text/xml" | "application/xml");
    let plain = ty.starts_with("text/") && ty != "text/html"
        || matches!(ty, "application/json" | "application/javascript");
    let mut doc = match (xml, plain) {
        (true, _) => parse_xml(text),
        (_, true) => {
            let mut doc = html("<!DOCTYPE html><pre></pre>");
            let mut at = Some(doc.root());
            while let Some(n) = at.filter(|&n| doc.tag_name(n) != Some("pre")) {
                at = doc.last_child(n);
            }
            if let Some(pre) = at {
                let text = doc.create_text(text);
                doc.append_child(pre, text);
            }
            doc
        }
        _ => html(text),
    };
    doc.set_content_type(ty.to_string());
    doc
}

#[cfg(test)]
mod tests {
    use super::parse;
    use starfish_dom::{Document, NodeId};

    // Convenience: serialize the whole document for shape assertions.
    fn shape(html: &str) -> String {
        let doc = parse(html);
        doc.serialize(doc.root())
    }

    #[test]
    fn full_document() {
        let html =
            "<!DOCTYPE html><html><head><title>T</title></head><body><p>Hi</p></body></html>";
        assert_eq!(
            shape(html),
            "\
(document
  (doctype html)
  (element html
    (element head
      (element title
        \"T\"))
    (element body
      (element p
        \"Hi\"))))"
        );
    }

    #[test]
    fn script_in_head_closes_before_the_body() {
        // Without and with explicit head / body tags: one body, after the head.
        let expected = "\
(document
  (element html
    (element head
      (element script
        \"x\"))
    (element body
      (element p
        \"hi\"))))";
        assert_eq!(shape("<script>x</script><p>hi"), expected);
        let full = "<html><head><script>x</script></head><body><p>hi</p></body></html>";
        assert_eq!(shape(full), expected);
    }

    #[test]
    fn implied_skeleton() {
        assert_eq!(
            shape("<p>hi"),
            "\
(document
  (element html
    (element head)
    (element body
      (element p
        \"hi\"))))"
        );
    }

    #[test]
    fn void_element() {
        // <br> is a leaf; "text" is a sibling of <br>, not its child.
        assert_eq!(
            shape("<div><br>text</div>"),
            "\
(document
  (element html
    (element head)
    (element body
      (element div
        (element br)
        \"text\"))))"
        );
    }

    #[test]
    fn auto_close_p() {
        assert_eq!(
            shape("<p>one<p>two"),
            "\
(document
  (element html
    (element head)
    (element body
      (element p
        \"one\")
      (element p
        \"two\"))))"
        );
    }

    /// E108-M4: every tag HTML §13.2.6.4.7 lists, `<dialog>` and all.
    #[test]
    fn block_tags_close_a_paragraph() {
        for tag in ["dialog", "details", "menu", "hgroup", "center", "li", "dd"] {
            let shape = shape(&format!("<p>one<{tag}>two</{tag}>"));
            let after = format!("        \"one\")\n      (element {tag}\n");
            assert!(shape.contains(&after), "{shape}");
        }
    }

    /// E108-M4: `<html>` and `<head>` keep their attributes; another `<html>`
    /// or `<body>` adds what is missing.
    #[test]
    fn html_and_body_attributes() {
        let html = "<!doctype html><html lang=ko class=a><head id=h></head><body class=b>x\
                    <html class=z style='color:red'><p>y<body id=i class=z>z</html>";
        let doc = parse(html);
        let root = doc.children(doc.root())[1]; // after the doctype
        let kids = doc.children(root);
        assert_eq!(kids.len(), 2);
        let all = [(root, "lang=ko class=a style=color:red"), (kids[0], "id=h"), (kids[1], "class=b id=i")];
        for (n, expected) in all {
            let starfish_dom::NodeKind::Element(e) = doc.kind(n) else { panic!() };
            let attrs: Vec<_> = e.attrs.iter().map(|a| format!("{}={}", a.name, a.value)).collect();
            assert_eq!(attrs.join(" "), expected);
        }
    }

    #[test]
    fn auto_close_li() {
        assert_eq!(
            shape("<ul><li>a<li>b</ul>"),
            "\
(document
  (element html
    (element head)
    (element body
      (element ul
        (element li
          \"a\")
        (element li
          \"b\")))))"
        );
    }

    #[test]
    fn auto_close_li_across_block() {
        // The second <li> closes the first one even though a <div> is open
        // inside it; "b" lands in the second <li>, a sibling of the first.
        assert_eq!(
            shape("<ul><li><div>a<li>b</ul>"),
            "\
(document
  (element html
    (element head)
    (element body
      (element ul
        (element li
          (element div
            \"a\"))
        (element li
          \"b\")))))"
        );
    }

    #[test]
    fn nested_list_keeps_inner_items_inside_inner_list() {
        // A nested <ol> inside an <li>: the inner <li>x/<li>y belong to the
        // inner <ol> (not siblings of the outer items), and <li>b stays under
        // the outer <ol> after the inner list closes.
        assert_eq!(
            shape("<ol><li>a<ol><li>x<li>y</ol></li><li>b</ol>"),
            "\
(document
  (element html
    (element head)
    (element body
      (element ol
        (element li
          \"a\"
          (element ol
            (element li
              \"x\")
            (element li
              \"y\")))
        (element li
          \"b\")))))"
        );
    }

    #[test]
    fn auto_close_dt_dd_siblings() {
        assert_eq!(
            shape("<dl><dt>a<dd>b<dt>c</dl>"),
            "\
(document
  (element html
    (element head)
    (element body
      (element dl
        (element dt
          \"a\")
        (element dd
          \"b\")
        (element dt
          \"c\")))))"
        );
    }

    /// E151-M12: the items of a list in an item are its own.
    #[test]
    fn items_of_a_list_in_an_item_stay_there() {
        for (html, tags) in [
            ("<dl><dt>a<dd><dl><dt>b<dd>c<dd>d</dl><dd>e</dl>", "dl(dt dd(dl(dt dd dd)) dd)"),
            ("<dl><dd><div>a<dt>b</dl>", "dl(dd(div) dt)"),
            ("<ul><li>a<menu><li>b<li>c</menu><li><section>d<li>e</section></ul>",
             "ul(li(menu(li li)) li(section(li)))"),
        ] {
            let doc = parse(html);
            fn names(doc: &Document, n: NodeId) -> String {
                let kids = doc.children(n).into_iter().filter(|&c| doc.tag_name(c).is_some());
                let kids: Vec<_> = kids.map(|c| names(doc, c)).collect();
                let name = doc.tag_name(n).unwrap_or_default();
                match kids.is_empty() {
                    true => name.to_string(),
                    false => format!("{name}({})", kids.join(" ")),
                }
            }
            let body = doc.children(doc.children(doc.root())[0])[1];
            assert_eq!(names(&doc, doc.children(body)[0]), tags);
        }
    }

    /// E151-M13: a `<noscript>` holds text where scripts run, else elements.
    #[test]
    fn noscript_holds_elements_without_scripts() {
        let elements = |doc: Document| {
            let mut all = vec![doc.root()];
            let mut at = 0;
            while let Some(&n) = all.get(at) {
                all.extend(doc.children(n));
                at += 1;
            }
            all.into_iter().filter(|&n| doc.tag_name(n) == Some("i")).count()
        };
        let html = "<!DOCTYPE html><body><noscript><i>x</i></noscript><i>y</i>";
        assert_eq!(elements(parse(html)), 1);
        assert_eq!(elements(crate::parse_without_scripts(html)), 2);
    }

    #[test]
    fn auto_close_option_across_inline() {
        // The second <option> closes the first even though a <b> is open
        // inside it; "y" lands in the second <option>.
        assert_eq!(
            shape("<select><option><b>x<option>y"),
            "\
(document
  (element html
    (element head)
    (element body
      (element select
        (element option
          (element b
            \"x\"))
        (element option
          \"y\")))))"
        );
    }

    #[test]
    fn auto_close_td_on_next_cell() {
        // The second <td> closes the first; both cells are siblings under <tr>.
        assert_eq!(
            shape("<table><tr><td>a<td>b"),
            "\
(document
  (element html
    (element head)
    (element body
      (element table
        (element tbody
          (element tr
            (element td
              \"a\")
            (element td
              \"b\")))))))"
        );
    }

    #[test]
    fn auto_close_tr_on_next_row() {
        // The second <tr> closes the open cell and row; two rows, one cell each.
        assert_eq!(
            shape("<table><tr><td>a<tr><td>b"),
            "\
(document
  (element html
    (element head)
    (element body
      (element table
        (element tbody
          (element tr
            (element td
              \"a\"))
          (element tr
            (element td
              \"b\")))))))"
        );
    }

    #[test]
    fn auto_close_table_sections() {
        // <tbody> closes the open cell/row/section; thead and tbody are siblings.
        assert_eq!(
            shape("<table><thead><tr><td>h<tbody><tr><td>b"),
            "\
(document
  (element html
    (element head)
    (element body
      (element table
        (element thead
          (element tr
            (element td
              \"h\")))
        (element tbody
          (element tr
            (element td
              \"b\")))))))"
        );
    }

    /// E108-M7: what is no part of a table goes before it, parts without a table
    /// and end tags of what is around it do nothing, and a fragment is read as
    /// content of its context element.
    #[test]
    fn table_contents() {
        let body = |html: &str| {
            let doc = parse(html);
            let body = doc.last_child(doc.first_child(doc.root()).unwrap()).unwrap();
            tree_of(&doc, body)
        };
        assert_eq!(body("<table>a b<b>c</b><tr>d<td>e"), "body('a b'+b('c')+'d'+table(tbody(tr(td('e')))))");
        assert_eq!(body("<div><table><tr><td>a</div>b</table>c"), "body(div(table(tbody(tr(td('ab'))))+'c'))");
        assert_eq!(body("<tr><td>a</td></tr>b"), "body('ab')");
        assert_eq!(body("<table><col><form><input type=hidden><input><tr>"), "body(input+table(colgroup(col)+form+input+tbody(tr)))");
        let fragment = |html: &str, context| {
            let doc = crate::parse_in_mode(&format!("<body>{html}"), Some(context), starfish_dom::DocumentMode::NoQuirks, true, true);
            let body = doc.last_child(doc.first_child(doc.root()).unwrap()).unwrap();
            tree_of(&doc, body)
        };
        assert_eq!(fragment("<tr><td>a", "table"), "body(tbody(tr(td('a'))))");
        assert_eq!(fragment("<tr><td>a", "tbody"), "body(tr(td('a')))");
        assert_eq!(fragment("<td>a<td>b", "tr"), "body(td('a')+td('b'))");
        assert_eq!(fragment("<td>a", "div"), "body('a')");
        assert_eq!(fragment("<td>a", "template"), "body(td('a'))");
    }

    /// `name(children)` of elements and `'text'`.
    fn tree_of(doc: &Document, n: NodeId) -> String {
        if let starfish_dom::NodeKind::Text(t) = doc.kind(n) {
            return format!("'{t}'");
        }
        let kids = doc.children(n).into_iter().map(|c| tree_of(doc, c)).collect::<Vec<_>>().join("+");
        let name = doc.tag_name(n).unwrap_or("?");
        if kids.is_empty() { name.to_string() } else { format!("{name}({kids})") }
    }

    #[test]
    fn auto_close_optgroup() {
        // The second <optgroup> closes the open option and the prior optgroup;
        // two sibling optgroups, one option each.
        assert_eq!(
            shape("<select><optgroup><option>x<optgroup><option>y"),
            "\
(document
  (element html
    (element head)
    (element body
      (element select
        (element optgroup
          (element option
            \"x\"))
        (element optgroup
          (element option
            \"y\"))))))"
        );
    }

    #[test]
    fn wellformed_table_byte_identical() {
        // Explicit closes → the new implied-end branches are no-ops, so a
        // fully-explicit table yields the same tree as its implicit logical form.
        let explicit = "<table><tr><td>a</td><td>b</td></tr><tr><td>c</td><td>d</td></tr></table>";
        let implicit = "<table><tr><td>a<td>b<tr><td>c<td>d";
        assert_eq!(shape(explicit), shape(implicit));
    }

    #[test]
    fn text_coalescing_across_reference() {
        // a&amp;b -> single text node "a&b"
        let doc = parse("<p>a&amp;b");
        let root = doc.root();
        let html = doc.children(root)[0];
        let body = doc.children(html)[1];
        let p = doc.children(body)[0];
        let kids = doc.children(p);
        assert_eq!(kids.len(), 1);
        match doc.kind(kids[0]) {
            starfish_dom::NodeKind::Text(s) => assert_eq!(s, "a&b"),
            _ => panic!("expected single text node"),
        }
    }

    #[test]
    fn entity_in_attribute_value_decodes() {
        // &copy; inside a quoted attribute value decodes to ©.
        let doc = parse(r#"<a title="&copy;">L</a>"#);
        let root = doc.root();
        let html = doc.children(root)[0];
        let body = doc.children(html)[1];
        let a = doc.children(body)[0];
        assert_eq!(doc.get_attribute(a, "title"), Some("\u{00A9}"));
    }

    #[test]
    fn stray_end_tag() {
        // The unmatched </div> is ignored; <p> holds text "xy".
        assert_eq!(
            shape("<p>x</div>y</p>"),
            "\
(document
  (element html
    (element head)
    (element body
      (element p
        \"xy\"))))"
        );
    }

    #[test]
    fn attributes_reach_dom() {
        let doc = parse(r#"<a href="u">L</a>"#);
        let root = doc.root();
        let html = doc.children(root)[0];
        let body = doc.children(html)[1];
        let a = doc.children(body)[0];
        assert_eq!(doc.get_attribute(a, "href"), Some("u"));
    }

    #[test]
    fn comment_placement() {
        assert_eq!(
            shape("<body><!--c--></body>"),
            "\
(document
  (element html
    (element head)
    (element body
      (comment \"c\"))))"
        );
    }

    #[test]
    fn xml_declaration_is_a_bogus_comment() {
        assert_eq!(
            shape("<?xml version=\"1.0\"?><p>a"),
            "\
(document
  (comment \"?xml version=\"1.0\"?\")
  (element html
    (element head)
    (element body
      (element p
        \"a\"))))"
        );
    }

    #[test]
    fn unclosed_at_eof() {
        assert_eq!(
            shape("<div><span>hi"),
            "\
(document
  (element html
    (element head)
    (element body
      (element div
        (element span
          \"hi\")))))"
        );
    }

    #[test]
    fn unterminated_comment_no_panic() {
        // should not panic; comment captured to EOF
        let doc = parse("<p><!-- oops");
        let _ = doc.serialize(doc.root());
    }

    // --- E9-M1: inline SVG foreign content ---

    /// Walk to the <svg> element under body (skeleton: doc>html>[head,body]>svg).
    fn svg_of(doc: &Document) -> NodeId {
        let html = doc.children(doc.root())[0];
        let body = doc.children(html)[1];
        doc.children(body)
            .into_iter()
            .find(|&c| doc.tag_name(c) == Some("svg"))
            .expect("an <svg> element under body")
    }

    #[test]
    fn svg_self_closing_shapes_are_siblings() {
        let doc = parse(
            "<svg width=\"100\" height=\"100\">\
             <rect x=\"10\" y=\"10\" width=\"80\" height=\"80\" fill=\"red\"/>\
             <circle cx=\"50\" cy=\"50\" r=\"20\" fill=\"blue\"/></svg>",
        );
        let svg = svg_of(&doc);
        let kids: Vec<_> = doc
            .children(svg)
            .into_iter()
            .filter(|&c| doc.tag_name(c).is_some())
            .collect();
        // rect and circle are SIBLINGS (self-closed → not nested).
        assert_eq!(
            kids.len(),
            2,
            "rect+circle siblings: {}",
            doc.serialize(svg)
        );
        assert_eq!(doc.tag_name(kids[0]), Some("rect"));
        assert_eq!(doc.tag_name(kids[1]), Some("circle"));
        // attrs preserved on the rect.
        assert_eq!(doc.get_attribute(kids[0], "x"), Some("10"));
        assert_eq!(doc.get_attribute(kids[0], "width"), Some("80"));
        assert_eq!(doc.get_attribute(kids[0], "fill"), Some("red"));
        assert_eq!(doc.get_attribute(kids[1], "r"), Some("20"));
    }

    #[test]
    fn svg_viewbox_attribute_keeps_case() {
        let doc = parse("<svg viewBox=\"0 0 10 10\"><rect/></svg>");
        let svg = svg_of(&doc);
        // The case-preserved attribute name `viewBox` is readable; `viewbox` is not.
        assert_eq!(doc.get_attribute(svg, "viewBox"), Some("0 0 10 10"));
        assert_eq!(doc.get_attribute(svg, "viewbox"), None);
    }

    /// E108-M4: SVG names get their capitals back; HTML inside and after.
    #[test]
    fn svg_names_and_integration_points() {
        let doc = parse(
            "<svg viewbox='0 0 1 1'><lineargradient GRADIENTUNITS=x></lineargradient><rect/>\
             <foreignobject><DIV TabIndex=1>a<br></div></foreignobject><circle/><p>b",
        );
        let svg = svg_of(&doc);
        assert_eq!(doc.get_attribute(svg, "viewBox"), Some("0 0 1 1"));
        assert_eq!(
            doc.serialize(svg),
            "(element svg viewBox=\"0 0 1 1\"\n  (element linearGradient gradientUnits=\"x\")\n  \
             (element rect)\n  (element foreignObject\n    (element div tabindex=\"1\"\n      \"a\"\n      \
             (element br)))\n  (element circle))"
        );
        let p = doc.next_sibling(svg).unwrap();
        assert_eq!(doc.serialize(p), "(element p\n  \"b\")");
    }

    #[test]
    fn svg_exits_and_html_resumes() {
        // </svg> exits SVG mode; the following <p> is a normal HTML sibling.
        let doc = parse("<svg><circle/></svg><p>after");
        let html = doc.children(doc.root())[0];
        let body = doc.children(html)[1];
        let kids: Vec<_> = doc
            .children(body)
            .into_iter()
            .filter(|&c| doc.tag_name(c).is_some())
            .collect();
        assert_eq!(doc.tag_name(kids[0]), Some("svg"));
        assert_eq!(doc.tag_name(kids[1]), Some("p"));
        // the circle is the svg's child, not nesting the <p>.
        let svg = kids[0];
        let circle = doc.children(svg)[0];
        assert_eq!(doc.tag_name(circle), Some("circle"));
    }

    #[test]
    fn svg_non_self_closed_shape_closes_with_end_tag() {
        // A <rect>…</rect> (no slash) is fine: the matching </rect> pops it.
        let doc = parse("<svg><rect></rect><circle/></svg>");
        let svg = svg_of(&doc);
        let kids: Vec<_> = doc
            .children(svg)
            .into_iter()
            .filter(|&c| doc.tag_name(c).is_some())
            .collect();
        assert_eq!(kids.len(), 2);
        assert_eq!(doc.tag_name(kids[0]), Some("rect"));
        assert_eq!(doc.tag_name(kids[1]), Some("circle"));
    }

    #[test]
    fn svg_unclosed_then_div_close_clears_svg_mode() {
        // No explicit </svg>: the </div> truncates the stack past <svg>, so SVG
        // mode must clear. The following <img> is then lowercased HTML and void
        // (a sibling, not an uppercase nested svg child).
        let doc = parse("<div><svg><rect/></div><img src=x>tail");
        let html = doc.children(doc.root())[0];
        let body = doc.children(html)[1];
        let body_kids: Vec<_> = doc
            .children(body)
            .into_iter()
            .filter(|&c| doc.tag_name(c).is_some())
            .collect();
        // div then img are body-level siblings.
        assert_eq!(doc.tag_name(body_kids[0]), Some("div"));
        let img = body_kids[1];
        // lowercased (not "IMG") and void (no children).
        assert_eq!(doc.tag_name(img), Some("img"));
        assert_eq!(doc.get_attribute(img, "src"), Some("x"));
        assert!(
            doc.children(img).is_empty(),
            "img is void, not nesting tail: {}",
            doc.serialize(body)
        );
        // the svg (with its rect) is the div's child; nothing leaked out.
        let div = body_kids[0];
        let svg = doc.children(div)[0];
        assert_eq!(doc.tag_name(svg), Some("svg"));
    }

    #[test]
    fn svg_unclosed_then_body_end_clears_svg_mode() {
        // </body> while inside an unclosed <svg> pops past it, so the following
        // <DIV> is parsed as ordinary HTML (lowercased), not stuck in svg mode
        // (which would have stored it verbatim as "DIV").
        let doc = parse("<body><svg><rect/></body><DIV>x");
        let out = doc.serialize(doc.root());
        // The trailing tag is a lowercased HTML <div>, never a verbatim "DIV".
        assert!(out.contains("(element div"), "div lowercased: {out}");
        assert!(!out.contains("DIV"), "no verbatim SVG-mode leak: {out}");
        // The svg subtree (rect) stayed inside the svg, didn't swallow the div.
        fn find_svg(doc: &Document, n: NodeId) -> Option<NodeId> {
            if doc.tag_name(n) == Some("svg") {
                return Some(n);
            }
            doc.children(n).into_iter().find_map(|c| find_svg(doc, c))
        }
        let svg = find_svg(&doc, doc.root()).expect("svg present");
        let svg_kids: Vec<_> = doc
            .children(svg)
            .into_iter()
            .filter(|&c| doc.tag_name(c).is_some())
            .collect();
        assert_eq!(svg_kids.len(), 1);
        assert_eq!(doc.tag_name(svg_kids[0]), Some("rect"));
    }

    #[test]
    fn svg_wellformed_siblings_then_html_resumes() {
        // Regression: a well-formed <svg> still works — rect+circle siblings,
        // case preserved, and <p> is a sibling of <svg> back in HTML mode.
        let doc = parse("<svg><rect/><circle/></svg><p>after</p>");
        let html = doc.children(doc.root())[0];
        let body = doc.children(html)[1];
        let body_kids: Vec<_> = doc
            .children(body)
            .into_iter()
            .filter(|&c| doc.tag_name(c).is_some())
            .collect();
        assert_eq!(doc.tag_name(body_kids[0]), Some("svg"));
        assert_eq!(doc.tag_name(body_kids[1]), Some("p"));
        let svg = body_kids[0];
        let shape_kids: Vec<_> = doc
            .children(svg)
            .into_iter()
            .filter(|&c| doc.tag_name(c).is_some())
            .collect();
        assert_eq!(shape_kids.len(), 2);
        assert_eq!(doc.tag_name(shape_kids[0]), Some("rect"));
        assert_eq!(doc.tag_name(shape_kids[1]), Some("circle"));
    }

    #[test]
    fn svg_nested_svg_stays_in_svg_until_both_pop() {
        // A nested <svg> inside an <svg>: in_svg() stays true until both pop.
        // The inner <rect> (after the inner </svg>) is still SVG content; the
        // trailing <p> after the outer </svg> is HTML again.
        let doc = parse("<svg><svg><circle/></svg><rect/></svg><p>x</p>");
        let html = doc.children(doc.root())[0];
        let body = doc.children(html)[1];
        let body_kids: Vec<_> = doc
            .children(body)
            .into_iter()
            .filter(|&c| doc.tag_name(c).is_some())
            .collect();
        // outer svg then p (HTML resumed after outer </svg>).
        assert_eq!(doc.tag_name(body_kids[0]), Some("svg"));
        assert_eq!(doc.tag_name(body_kids[1]), Some("p"));
        let outer = body_kids[0];
        let outer_kids: Vec<_> = doc
            .children(outer)
            .into_iter()
            .filter(|&c| doc.tag_name(c).is_some())
            .collect();
        // inner svg, then rect (still SVG content after inner </svg>).
        assert_eq!(doc.tag_name(outer_kids[0]), Some("svg"));
        assert_eq!(doc.tag_name(outer_kids[1]), Some("rect"));
    }

    #[test]
    fn non_svg_page_parses_identically() {
        // A page with no <svg> is byte-identical to before (no-regression).
        assert_eq!(
            shape("<div><p>hi</p><br>x</div>"),
            "\
(document
  (element html
    (element head)
    (element body
      (element div
        (element p
          \"hi\")
        (element br)
        \"x\"))))"
        );
    }

    // --- E23-M3: RAWTEXT / RCDATA in the tree ---

    /// The concatenated text of the single Text child of element `tag` found
    /// anywhere under the document root.
    fn first_element_text(doc: &Document, tag: &str) -> String {
        fn find(doc: &Document, n: NodeId, tag: &str) -> Option<NodeId> {
            if doc.tag_name(n) == Some(tag) {
                return Some(n);
            }
            doc.children(n).into_iter().find_map(|c| find(doc, c, tag))
        }
        let el = find(doc, doc.root(), tag).expect("element present");
        doc.children(el)
            .into_iter()
            .filter_map(|c| match doc.kind(c) {
                starfish_dom::NodeKind::Text(s) => Some(s.to_string()),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn script_body_with_lt_is_text_not_tags() {
        // `<b>` inside <script> is RAWTEXT, captured verbatim as the Text child.
        let doc = parse("<script>if(a<b){}</script>");
        assert_eq!(first_element_text(&doc, "script"), "if(a<b){}");
    }

    #[test]
    fn style_body_with_amp_is_literal() {
        let doc = parse("<style>a & b<c</style>");
        assert_eq!(first_element_text(&doc, "style"), "a & b<c");
    }

    #[test]
    fn textarea_decodes_entity_keeps_pseudotag_as_text() {
        let doc = parse("<textarea>a&amp;b<c></textarea>");
        assert_eq!(first_element_text(&doc, "textarea"), "a&b<c>");
    }

    #[test]
    fn title_decodes_entity() {
        let doc = parse("<title>x &amp; y</title>");
        assert_eq!(first_element_text(&doc, "title"), "x & y");
    }

    #[test]
    fn plain_script_byte_identical_text_child() {
        // A script body with no `<`/`&` yields the same Text child as a plain
        // element body would: the RAWTEXT path is byte-identical here.
        let doc = parse("<script>plain</script>");
        assert_eq!(first_element_text(&doc, "script"), "plain");
    }

    #[test]
    fn typical_static_page_smoke() {
        let html = "<!DOCTYPE html><html><head><title>Page</title></head><body>\
<h1>Title</h1><p>A <a href=\"l\">link</a>.</p>\
<ul><li>one<li>two</ul><img src=\"i.png\"><div><div>nested</div></div></body></html>";
        let doc = parse(html);
        let out = doc.serialize(doc.root());
        // Spot-check structural anchors rather than the whole string.
        assert!(out.starts_with("(document\n  (doctype html)\n  (element html"));
        assert!(out.contains("(element h1\n"));
        assert!(out.contains("(element a href=\"l\"\n"));
        assert!(out.contains("(element li\n          \"one\")"));
        assert!(out.contains("(element img src=\"i.png\")"));
        assert!(out.contains("(element div\n        (element div\n          \"nested\")"));
    }

    // --- E33-M1: declarative Shadow DOM ---

    /// First element with `tag` in document order (depth-first over the light
    /// tree), starting from the document root.
    fn find_element(doc: &Document, tag: &str) -> Option<NodeId> {
        fn walk(doc: &Document, id: NodeId, tag: &str) -> Option<NodeId> {
            if doc.tag_name(id) == Some(tag) {
                return Some(id);
            }
            for c in doc.children(id) {
                if let Some(found) = walk(doc, c, tag) {
                    return Some(found);
                }
            }
            None
        }
        walk(doc, doc.root(), tag)
    }

    #[test]
    fn declarative_shadow_root_attaches_and_moves_children() {
        let doc = parse("<div><template shadowrootmode=open><p>S</p></template></div>");
        let div = find_element(&doc, "div").unwrap();
        // The template is moved out of the light tree → the host has no light
        // children left.
        assert_eq!(doc.children(div), vec![]);
        // The host has a shadow root whose only child is the <p>.
        let sr = doc.shadow_root(div).expect("div has a shadow root");
        let kids = doc.children(sr);
        assert_eq!(kids.len(), 1);
        assert_eq!(doc.tag_name(kids[0]), Some("p"));
    }
}

#[cfg(test)]
mod e90_tests {
    use super::parse;
    use crate::tokenizer::{Token, Tokenizer};
    use starfish_dom::{Document, DocumentMode, NodeId};

    fn first(doc: &Document, tag: &str) -> NodeId {
        let mut stack = vec![doc.root()];
        while let Some(n) = stack.pop() {
            if doc.tag_name(n) == Some(tag) {
                return n;
            }
            stack.extend(doc.children(n).into_iter().rev());
        }
        panic!("no <{tag}>")
    }

    /// E90-M5: the tokenizer keeps a doctype's identifiers; malformed → force-quirks.
    #[test]
    fn doctype_identifiers_and_force_quirks() {
        let tok = |s: &str| Tokenizer::new(s).next_token();
        assert_eq!(
            tok(r#"<!DOCTYPE HTML PUBLIC "-//W3C//DTD HTML 4.01//EN" 'http://x/strict.dtd'>"#),
            Token::Doctype {
                name: "html".into(),
                public_id: Some("-//W3C//DTD HTML 4.01//EN".into()),
                system_id: Some("http://x/strict.dtd".into()),
                force_quirks: false,
            }
        );
        let quirky = |s: &str| {
            matches!(
                tok(s),
                Token::Doctype {
                    force_quirks: true,
                    ..
                }
            )
        };
        assert!(!quirky("<!doctype html system \"about:legacy-compat\">"));
        assert!(
            !quirky("<!DOCTYPE html SYSTEM \"x\" junk>"),
            "bogus, not quirks"
        );
        for bad in [
            "<!DOCTYPE>",
            "<!DOCTYPE html PUBLIC>",
            "<!DOCTYPE html PUBLIC \"x>",
            "<!DOCTYPE html PUBLIC x>",
            "<!DOCTYPE html \"x\" junk>",
            "<!DOCTYPE html",
        ] {
            assert!(quirky(bad), "{bad}");
        }
        // An identifier cut off by `>` ends the doctype there.
        let mut t = Tokenizer::new("<!DOCTYPE html PUBLIC \"x>y");
        t.next_token();
        assert_eq!(t.next_token(), Token::Character('y'));
    }

    /// E90-M5: doctype → document mode (HTML §13.2.6.4.1).
    #[test]
    fn document_mode_from_doctype() {
        use DocumentMode::*;
        let mode = |s: &str| parse(s).mode();
        assert_eq!(mode("<p>x"), Quirks, "no doctype");
        assert_eq!(mode("<!-- c --><p>x"), Quirks);
        assert_eq!(mode("<!DOCTYPE html><p>x"), NoQuirks);
        assert_eq!(mode("<!doctype HTML>"), NoQuirks);
        assert_eq!(mode("<!DOCTYPE svg>"), Quirks, "name not html");
        assert_eq!(mode("<!DOCTYPE html PUBLIC>"), Quirks, "force-quirks");
        let t401 = r#"<!DOCTYPE HTML PUBLIC "-//W3C//DTD HTML 4.01 Transitional//EN""#;
        assert_eq!(mode(&format!("{t401}>")), Quirks, "4.01 without system id");
        assert_eq!(
            mode(&format!(
                r#"{t401} "http://www.w3.org/TR/html4/loose.dtd">"#
            )),
            LimitedQuirks
        );
        assert_eq!(
            mode(r#"<!DOCTYPE html PUBLIC "-//W3C//DTD XHTML 1.0 Transitional//EN" "x">"#),
            LimitedQuirks
        );
        // Legacy public ids: prefix match, ASCII case-insensitive.
        assert_eq!(
            mode(r#"<!DOCTYPE HTML PUBLIC "-//w3c//dtd html 3.2 final//en">"#),
            Quirks
        );
        assert_eq!(mode(r#"<!DOCTYPE html PUBLIC "HTML">"#), Quirks);
        assert_eq!(
            mode(r#"<!DOCTYPE HTML PUBLIC "-//W3C//DTD HTML 4.01//EN" "x">"#),
            NoQuirks
        );
        assert_eq!(Document::new().mode(), NoQuirks, "built in code");
    }

    /// E90-M5: in quirks mode `<table>` does not close an open `<p>`; blocks in
    /// its cells then leave that `<p>` (and the table) alone.
    #[test]
    fn quirks_table_stays_in_p() {
        let html = "<p>a<table><tr><td><div>x</div><p>y</p></td></tr></table>b</p><div>z</div>";
        let doc = parse(html);
        let table = first(&doc, "table");
        assert_eq!(doc.tag_name(doc.parent(table).unwrap()), Some("p"));
        let td = first(&doc, "td");
        let tags: Vec<_> = doc.children(td).iter().map(|&c| doc.tag_name(c)).collect();
        assert_eq!(tags, [Some("div"), Some("p")]);
        let body = first(&doc, "body");
        assert_eq!(doc.children(body).len(), 2, "`</p>` closed the outer p");

        let doc = parse(&format!("<!DOCTYPE html>{html}"));
        let table = first(&doc, "table");
        assert_eq!(doc.tag_name(doc.parent(table).unwrap()), Some("body"));
    }
}

#[cfg(test)]
mod e91_tests {
    use super::*;
    use starfish_dom::{DocumentMode, NodeKind};

    /// E91-M5: the DOM doctype node carries the identifiers ("" when absent).
    #[test]
    fn doctype_node_identifiers() {
        let ids = |html: &str| {
            let doc = parse(html);
            let dt = doc.children(doc.root())[0];
            match doc.kind(dt) {
                NodeKind::Doctype(d) => (d.public_id.clone(), d.system_id.clone()),
                _ => panic!("no doctype"),
            }
        };
        assert_eq!(
            ids(
                r#"<!DOCTYPE HTML PUBLIC "-//W3C//DTD HTML 4.01 Transitional//EN" "http://www.w3.org/TR/html4/loose.dtd">"#
            ),
            (
                "-//W3C//DTD HTML 4.01 Transitional//EN".to_string(),
                "http://www.w3.org/TR/html4/loose.dtd".to_string()
            )
        );
        assert_eq!(ids("<!DOCTYPE html>"), (String::new(), String::new()));
    }

    /// E91-M5: `parse_in_mode` uses the given mode for a doctype-less string.
    #[test]
    fn parse_in_mode_sets_mode() {
        let doc = parse_in_mode("<p>a<table></table>", None, DocumentMode::NoQuirks, true, true);
        assert_eq!(doc.mode(), DocumentMode::NoQuirks);
        let table = (0..doc.node_count())
            .map(NodeId::from_index)
            .find(|&n| doc.tag_name(n) == Some("table"))
            .unwrap();
        assert_eq!(doc.tag_name(doc.parent(table).unwrap()), Some("body"));
        assert_eq!(
            parse_in_mode("<p>", None, DocumentMode::Quirks, true, true).mode(),
            DocumentMode::Quirks
        );
    }
}

#[cfg(test)]
mod e198_tests {
    #[test]
    fn text_is_no_markup() {
        let doc = super::parse_as("text/plain", "<script>x</script>&amp;", super::parse);
        let html = doc.outer_html(doc.root());
        assert!(html.contains("<pre>&lt;script&gt;x&lt;/script&gt;&amp;amp;</pre>"), "{html}");
        assert_eq!(doc.content_type(), "text/plain");
        let doc = super::parse_as("application/xml", "<a><b/></a>", super::parse);
        assert_eq!(doc.outer_html(doc.root()), "<a><b></b></a>");
    }
}
