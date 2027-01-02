//! HTML presentational hints (HTML §15.3, E89-M5): legacy attributes such as
//! `bgcolor`, `align`, `width` or `<font color>` mapped to CSS declarations. The
//! cascade applies them as author declarations with zero specificity before
//! every author rule, so any author rule or inline style overrides them.

use starfish_dom::{Document, NodeId};

/// The CSS declaration text (`name:value;…`) `el`'s presentational hints map
/// to, or `None` when it has none.
pub(crate) fn hint_css(doc: &Document, el: NodeId) -> Option<String> {
    let tag = doc.tag_name(el)?;
    let attr = |name| doc.get_attribute(el, name);
    let cell = matches!(tag, "td" | "th");
    let row = matches!(tag, "tr" | "thead" | "tbody" | "tfoot");
    let mut d: Vec<(&str, Option<String>)> = Vec::new();
    if cell || row || matches!(tag, "body" | "table") {
        d.push(("background-color", attr("bgcolor").and_then(legacy_color)));
    }
    if matches!(tag, "ul" | "ol" | "dl" | "menu" | "dir") {
        // E108-M7: as the rules `ul ul { … }` would, which turn the cascade
        // cache off.
        let lists = std::iter::successors(doc.parent(el), |&p| doc.parent(p))
            .filter(|&p| matches!(doc.tag_name(p), Some("ul" | "ol" | "dl" | "menu" | "dir")))
            .filter(|&p| tag != "dl" || doc.tag_name(p) != Some("dl"))
            .count();
        d.push(("margin-top", (lists > 0).then(|| "0".into())));
        d.push(("margin-bottom", (lists > 0).then(|| "0".into())));
        let marker = if lists == 1 { "circle" } else { "square" };
        d.push(("list-style-type", (tag == "ul" && lists > 0).then(|| marker.into())));
    }
    if tag == "rt" && doc.parent(el).is_some_and(|p| doc.tag_name(p) == Some("rtc")) {
        // E141-M5: as the rule `rtc > rt { … }` would; an `<rtc>` is as small.
        d.push(("font-size", Some("inherit".into())));
    }
    if tag == "summary" {
        // E108-M7: as the rules `details > summary:first-of-type { … }` would.
        let details = doc.parent(el).filter(|&p| doc.tag_name(p) == Some("details"));
        let is_summary = |&c: &NodeId| doc.tag_name(c) == Some("summary");
        if let Some(p) = details.filter(|&p| doc.children(p).into_iter().find(is_summary) == Some(el)) {
            let open = doc.get_attribute(p, "open").is_some();
            let kind = if open { "disclosure-open inside" } else { "disclosure-closed inside" };
            d.push(("display", Some("list-item".into())));
            d.push(("list-style", Some(kind.into())));
        }
    }
    if matches!(tag, "ul" | "ol" | "li") {
        d.push(("list-style-type", attr("type").and_then(|t| {
            let kind = match t {
                _ if tag == "ul" && t.len() == 1 => return None,
                "1" => "decimal",
                "a" => "lower-alpha",
                "A" => "upper-alpha",
                "i" => "lower-roman",
                "I" => "upper-roman",
                _ if tag == "ol" => return None,
                t => ["none", "disc", "circle", "square"].into_iter().find(|k| t.eq_ignore_ascii_case(k))?,
            };
            Some(kind.into())
        })));
    }
    // E236-M2: HTML §15.3.8.
    if tag == "ol" {
        let (start, reversed) = (attr("start").and_then(signed), attr("reversed").is_some());
        d.push(("counter-reset", match (start, reversed) {
            (Some(n), true) => Some(format!("reversed(list-item) {}", n + 1)),
            (None, true) => Some("reversed(list-item)".into()),
            (start, false) => start.map(|n| format!("list-item {}", n - 1)),
        }));
    }
    if tag == "li" {
        d.push(("counter-set", attr("value").and_then(signed).map(|n| format!("list-item {n}"))));
    }
    if tag == "body" {
        d.push(("color", attr("text").and_then(legacy_color)));
        // E130-M1: HTML §15.3.3, then the `<iframe>`'s (HTML "container frame
        // element").
        let [width, height] = doc.frame_margins();
        let margin = |own: &'static str, side: &'static str, frame: &Option<String>| {
            let v = attr(own).or_else(|| attr(side)).or(frame.as_deref())?;
            integer(v).map(px)
        };
        d.push(("margin-top", margin("marginheight", "topmargin", height)));
        d.push(("margin-bottom", margin("marginheight", "bottommargin", height)));
        d.push(("margin-left", margin("marginwidth", "leftmargin", width)));
        d.push(("margin-right", margin("marginwidth", "rightmargin", width)));
    }
    if cell || matches!(tag, "table" | "col" | "colgroup" | "hr") {
        d.push(("width", attr("width").and_then(dimension)));
    }
    if cell || matches!(tag, "table" | "tr") {
        d.push(("height", attr("height").and_then(dimension)));
    }
    // E108-M7: replaced elements (a canvas draws at the size its attributes say).
    if matches!(tag, "img" | "iframe" | "embed" | "object" | "video" | "svg") || doc.is_image(el) {
        let length = |v: &str| match tag {
            "svg" => svg_length(v),
            _ => zero(v).or_else(|| dimension(v)),
        };
        let size = |name| attr(name).and_then(length);
        d.push(("width", size("width")));
        d.push(("height", size("height")));
    }
    if cell || row {
        let va = attr("valign").and_then(|v| keyword(v, &["top", "middle", "bottom", "baseline"]));
        d.push(("vertical-align", va));
    }
    if cell && attr("nowrap").is_some() {
        d.push(("white-space", Some("nowrap".into())));
    }
    if tag == "table" {
        match attr("align").and_then(|v| keyword(v, &["left", "right", "center"])) {
            Some(c) if c == "center" => {
                d.push(("margin-left", Some("auto".into())));
                d.push(("margin-right", Some("auto".into())));
            }
            side => d.push(("float", side)),
        }
        d.extend(table_borders(&attr));
        d.push((
            "border-spacing",
            attr("cellspacing").and_then(integer).map(px),
        ));
    } else if cell
        || row
        || matches!(
            tag,
            "div" | "p" | "h1" | "h2" | "h3" | "h4" | "h5" | "h6" | "caption"
        )
    {
        let ta = attr("align")
            .and_then(|v| keyword(v, &["left", "right", "center", "justify", "middle"]));
        d.push((
            "text-align",
            ta.map(|k| if k == "middle" { "center".into() } else { k }),
        ));
    }
    if cell {
        // The cell's nearest table's `border` and `cellpadding`.
        let table = std::iter::successors(doc.parent(el), |&p| doc.parent(p))
            .find(|&p| doc.tag_name(p) == Some("table"));
        if let Some(t) = table {
            let of = |name| doc.get_attribute(t, name);
            let solid = if of("bordercolor").is_some() { "solid" } else { "inset" };
            let (width, style) = match rules(&of).as_deref() {
                Some("all") => ("1px", "solid"),
                Some("rows") => ("1px 0", "solid none"),
                Some("cols") => ("0 1px", "none solid"),
                None if of("border").is_some_and(|b| table_border(b) > 0) => ("1px", solid),
                _ => ("", ""),
            };
            if !style.is_empty() {
                d.push(("border-width", Some(width.into())));
                d.push(("border-style", Some(style.into())));
                d.push(("border-color", Some("inherit".into())));
            }
            d.push((
                "padding",
                doc.get_attribute(t, "cellpadding")
                    .and_then(integer)
                    .map(px),
            ));
        }
    }
    // E108-M9
    if matches!(tag, "thead" | "tbody" | "tfoot" | "colgroup") {
        let table = doc.parent(el).filter(|&p| doc.tag_name(p) == Some("table"));
        if table.is_some_and(|t| rules(&|name| doc.get_attribute(t, name)).as_deref() == Some("groups")) {
            let columns = tag == "colgroup";
            d.push(("border-width", Some(if columns { "0 1px" } else { "1px 0" }.into())));
            d.push(("border-style", Some(if columns { "none solid" } else { "solid none" }.into())));
        }
    }
    if tag == "hr" {
        let side = attr("align").and_then(|v| keyword(v, &["left", "right"]));
        d.push(("margin-left", (side.as_deref() == Some("left")).then(|| "0".into())));
        d.push(("margin-right", (side.as_deref() == Some("right")).then(|| "0".into())));
        let color = attr("color").and_then(legacy_color);
        let gray = || attr("noshade").map(|_| "gray".to_string());
        if let Some(c) = color.or_else(gray) {
            d.push(("border-style", Some("solid".into())));
            d.push(("border-color", Some(c.clone())));
            d.push(("background-color", Some(c)));
        }
        match attr("size").and_then(integer) {
            Some(0 | 1) => d.push(("border-bottom-width", Some("0".into()))),
            n => d.push(("height", n.map(|n| px(n - 2)))),
        }
    }
    if tag == "img" {
        let width = attr("border").and_then(integer);
        d.push(("border", width.map(|n| format!("{n}px solid"))));
    }
    if tag == "iframe" {
        let none = attr("frameborder").is_some_and(|v| integer(v).unwrap_or(0) == 0);
        d.push(("border-width", none.then(|| "0".into())));
    }
    if tag == "br" {
        let sides = attr("clear").and_then(|v| keyword(v, &["left", "right", "all", "both"])); // E209-M8
        d.push(("clear", sides.map(|k| if k == "all" { "both".into() } else { k })));
    }
    if tag == "font" {
        d.push(("color", attr("color").and_then(legacy_color)));
        // Raw text spliced into CSS: refuse what could end the declaration.
        let face =
            attr("face").filter(|f| !f.trim().is_empty() && !f.contains([';', '{', '}', '!']));
        d.push(("font-family", face.map(str::to_string)));
        d.push(("font-size", attr("size").and_then(font_size)));
    }
    d.extend(crate::svg::attributes(doc, el)); // E137-M1
    let css: String = d
        .into_iter()
        .filter_map(|(p, v)| Some(format!("{p}:{};", v?)))
        .collect();
    (!css.is_empty()).then_some(css)
}

/// E108-M9: the borders of a `<table>` of the attributes `attr`.
fn table_borders<'a>(attr: &dyn Fn(&'static str) -> Option<&'a str>) -> Vec<(&'static str, Option<String>)> {
    let width = attr("border").map(table_border);
    let color = attr("bordercolor").and_then(legacy_color);
    let frame = attr("frame").and_then(|v| {
        let v = v.trim().to_ascii_lowercase();
        // Top, right, bottom, left.
        let sides = match v.as_str() {
            "void" => [false; 4],
            "above" => [true, false, false, false],
            "below" => [false, false, true, false],
            "hsides" => [true, false, true, false],
            "vsides" => [false, true, false, true],
            "lhs" => [false, false, false, true],
            "rhs" => [false, true, false, false],
            "box" | "border" => [true; 4],
            _ => return None,
        };
        Some(sides.map(|on| if on { "solid" } else { "hidden" }).join(" "))
    });
    let rules = rules(attr);
    let style = match (&frame, width) {
        (Some(sides), _) => Some(sides.clone()),
        (_, Some(_)) => Some(if color.is_some() { "solid" } else { "outset" }.into()),
        // Over those of the cells, where they meet.
        _ => rules.as_ref().map(|_| "hidden".to_string()),
    };
    let width = width.or(frame.map(|_| 1)).map(px);
    let collapse = rules.map(|_| "collapse".to_string());
    vec![("border-width", width), ("border-style", style), ("border-color", color), ("border-collapse", collapse)]
}

/// A `<table>`'s `rules`.
fn rules<'a>(attr: &dyn Fn(&'static str) -> Option<&'a str>) -> Option<String> {
    attr("rules").and_then(|v| keyword(v, &["none", "groups", "rows", "cols", "all"]))
}

/// A number of 0, which `dimension` takes for nothing.
fn zero(v: &str) -> Option<String> {
    let v = v.trim();
    (v.trim_end_matches("px").parse::<f32>() == Ok(0.0)).then(|| "0".into())
}

/// An SVG length: a number is pixels, else a CSS length.
fn svg_length(v: &str) -> Option<String> {
    let v = v.trim();
    let number = v.bytes().all(|b| b.is_ascii_digit() || b == b'.');
    let safe = !v.is_empty() && v.bytes().all(|b| b.is_ascii_alphanumeric() || b".%".contains(&b));
    safe.then(|| if number { format!("{v}px") } else { v.to_string() })
}

fn px(n: u32) -> String {
    format!("{n}px")
}

/// `v` lowercased if it is one of `allowed` (ASCII case-insensitive).
fn keyword(v: &str, allowed: &[&str]) -> Option<String> {
    let v = v.trim().to_ascii_lowercase();
    allowed.contains(&v.as_str()).then_some(v)
}

/// HTML "rules for parsing non-negative integers": leading digits after
/// whitespace, the rest ignored.
fn integer(v: &str) -> Option<u32> {
    let v = v.trim_start();
    let end = v.find(|c: char| !c.is_ascii_digit()).unwrap_or(v.len());
    v[..end].parse().ok()
}

/// HTML "rules for parsing integers".
fn signed(v: &str) -> Option<i64> {
    let v = v.trim_start();
    let digits = v.strip_prefix(['-', '+']).unwrap_or(v);
    let end = digits.find(|c: char| !c.is_ascii_digit()).unwrap_or(digits.len());
    let n: i32 = v[..v.len() - digits.len() + end].parse().ok()?;
    Some(n.into())
}

/// A `<table border>` width: an empty or unparsable value means 1.
fn table_border(v: &str) -> u32 {
    integer(v).unwrap_or(1)
}

/// HTML "rules for parsing dimension values": `85%` → a percentage, `200` /
/// `200px` → px; zero and garbage → `None`.
// shortcut: zero is ignored for every attribute (HTML keeps it for `<col>` /
// `<hr>` width and `<tr>` height), upgrade if a page relies on those zeros.
fn dimension(v: &str) -> Option<String> {
    let v = v.trim_start();
    let end = v
        .find(|c: char| !(c.is_ascii_digit() || c == '.'))
        .unwrap_or(v.len());
    let n = v[..end].parse::<f32>().ok().filter(|&n| n > 0.0)?;
    let unit = if v[end..].starts_with('%') { "%" } else { "px" };
    Some(format!("{n}{unit}"))
}

/// HTML "rules for parsing a legacy colour value" → a CSS colour: a named
/// colour as is, anything else read as (garbled) hex `#rrggbb`.
fn legacy_color(v: &str) -> Option<String> {
    let v = v.trim();
    if v.is_empty() || v.eq_ignore_ascii_case("transparent") {
        return None;
    }
    if v.bytes().all(|b| b.is_ascii_alphabetic()) && starfish_css::parse_color(v).is_some() {
        return Some(v.to_string());
    }
    if v.len() == 4 && v.starts_with('#') && v[1..].bytes().all(|b| b.is_ascii_hexdigit()) {
        return Some(v.to_string());
    }
    // Non-BMP → "00", at most 128 chars, one leading '#' dropped, non-hex → '0'.
    let mut s: Vec<u8> = Vec::new();
    for c in v.chars().take(128) {
        match c {
            c if c as u32 > 0xFFFF => s.extend(b"00"),
            c if c.is_ascii_hexdigit() => s.push(c as u8),
            _ => s.push(b'0'),
        }
    }
    if v.starts_with('#') {
        s.remove(0);
    }
    while s.is_empty() || !s.len().is_multiple_of(3) {
        s.push(b'0');
    }
    let len = s.len() / 3;
    let mut parts: Vec<&[u8]> = s.chunks(len).map(|p| &p[len.saturating_sub(8)..]).collect();
    while parts[0].len() > 2 && parts.iter().all(|p| p[0] == b'0') {
        parts.iter_mut().for_each(|p| *p = &p[1..]);
    }
    let byte = |p: &[u8]| {
        let hex = std::str::from_utf8(&p[..p.len().min(2)]).unwrap_or("0");
        u8::from_str_radix(hex, 16).unwrap_or(0)
    };
    Some(format!(
        "#{:02x}{:02x}{:02x}",
        byte(parts[0]),
        byte(parts[1]),
        byte(parts[2])
    ))
}

/// HTML "rules for parsing a legacy font size": `1`–`7`, or `+N` / `-N`
/// relative to 3, clamped → px equivalents of `x-small` … `xxx-large`.
// shortcut: emits px (10/13/16/18/24/32/48) instead of absolute-size keywords
// because the `font-size` longhand does not parse keywords yet; switch back to
// keywords once `properties.rs` supports them.
fn font_size(v: &str) -> Option<String> {
    let v = v.trim_start();
    let (sign, digits) = match v.as_bytes().first() {
        Some(b'+') => (1, &v[1..]),
        Some(b'-') => (-1, &v[1..]),
        _ => (0, v),
    };
    let n = i64::from(integer(digits)?);
    let size = if sign == 0 { n } else { 3 + sign * n }.clamp(1, 7);
    let sizes = [10, 13, 16, 18, 24, 32, 48];
    Some(px(sizes[size as usize - 1]))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn legacy_colors() {
        let c = |v| legacy_color(v);
        assert_eq!(c("#ff6600").as_deref(), Some("#ff6600"));
        assert_eq!(c("ff6600").as_deref(), Some("#ff6600"));
        assert_eq!(c("#abc").as_deref(), Some("#abc"));
        assert_eq!(c("Beige").as_deref(), Some("Beige"));
        // Not a name: read as hex, non-hex digits → 0.
        assert_eq!(c("chucknorris").as_deref(), Some("#c00000"));
        assert_eq!(c("#f6f6ef0").as_deref(), Some("#f66e00"));
        assert_eq!(c("transparent"), None);
        assert_eq!(c(" "), None);
    }

    #[test]
    fn borders_of_tables() {
        let css = |attrs: &'static [(&'static str, &'static str)]| {
            let attr = |name: &'static str| attrs.iter().find(|a| a.0 == name).map(|a| a.1);
            let d = table_borders(&attr).into_iter().filter_map(|(p, v)| Some(format!("{p}:{}", v?)));
            d.collect::<Vec<_>>().join(";")
        };
        assert_eq!(css(&[("border", "")]), "border-width:1px;border-style:outset");
        assert_eq!(css(&[("border", "3"), ("bordercolor", "red")]), "border-width:3px;border-style:solid;border-color:red");
        assert_eq!(css(&[("rules", "all")]), "border-style:hidden;border-collapse:collapse");
        assert_eq!(css(&[("frame", "above")]), "border-width:1px;border-style:solid hidden hidden hidden");
    }

    #[test]
    fn dimensions_and_sizes() {
        assert_eq!([" -5x", "+7", "x", "99999999999"].map(signed), [Some(-5), Some(7), None, None]);
        assert_eq!(dimension("85%").as_deref(), Some("85%"));
        assert_eq!(dimension(" 200").as_deref(), Some("200px"));
        assert_eq!(dimension("200px").as_deref(), Some("200px"));
        assert_eq!(dimension("0"), None);
        assert_eq!(dimension("auto"), None);
        assert_eq!(font_size("1").as_deref(), Some("10px"));
        assert_eq!(font_size("+1").as_deref(), Some("18px"));
        assert_eq!(font_size("-5").as_deref(), Some("10px"));
        assert_eq!(font_size("9").as_deref(), Some("48px"));
        assert_eq!(font_size("x"), None);
        assert_eq!(table_border(""), 1);
        assert_eq!(table_border("3"), 3);
    }
}
