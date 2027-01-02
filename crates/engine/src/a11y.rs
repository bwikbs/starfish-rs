//! The accessibility tree (E105-M5): what a page is to assistive technology
//! and to tools that find things by role and name.
//!
//! Roles follow HTML-AAM and WAI-ARIA 1.2, names the accname 1.2 algorithm
//! (its steps are marked 2A … 2I).

use std::collections::{HashMap, HashSet};

use starfish_css::PseudoElement;
use starfish_layout::{transform_node_text, transform_text};
use starfish_paint::{Document, NodeId, NodeKind, StyledTree};
use starfish_style::{Content, Display, Visibility};

/// One object of the accessibility tree.
#[derive(Debug, Clone, PartialEq)]
pub struct AxNode {
    /// Its element, or the element or text node a `StaticText` comes from.
    pub node: NodeId,
    /// An ARIA role, or `RootWebArea` / `StaticText`.
    pub role: &'static str,
    pub name: String,
    pub description: String,
    /// What a control holds; empty for everything else.
    pub value: String,
    /// `checked`, `expanded`, `level`…: the ones that apply.
    pub states: Vec<(&'static str, String)>,
    pub children: Vec<AxNode>,
}

impl AxNode {
    /// An indented line per object: `button "Save" disabled=true`.
    pub fn outline(&self) -> String {
        let mut out = String::new();
        self.write(0, &mut out);
        out
    }

    fn write(&self, depth: usize, out: &mut String) {
        out.push_str(&"  ".repeat(depth));
        out.push_str(self.role);
        if !self.name.is_empty() {
            out.push_str(&format!(" {:?}", self.name));
        }
        if !self.value.is_empty() {
            out.push_str(&format!(" value={:?}", self.value));
        }
        if !self.description.is_empty() {
            out.push_str(&format!(" description={:?}", self.description));
        }
        for (name, value) in &self.states {
            out.push_str(&format!(" {name}={value}"));
        }
        out.push('\n');
        self.children.iter().for_each(|c| c.write(depth + 1, out));
    }
}

/// The concrete roles of WAI-ARIA 1.2 and Graphics-AAM.
const ROLES: &[&str] = &[
    "alert", "alertdialog", "application", "article", "banner", "blockquote", "button", "caption",
    "cell", "checkbox", "code", "columnheader", "combobox", "comment", "complementary",
    "contentinfo", "definition", "deletion", "dialog", "document", "emphasis", "feed", "figure",
    "form", "generic", "graphics-document", "graphics-object", "graphics-symbol", "grid",
    "gridcell", "group", "heading", "image", "insertion", "link", "list", "listbox", "listitem",
    "log", "main", "mark", "marquee", "math", "menu", "menubar", "menuitem", "menuitemcheckbox",
    "menuitemradio", "meter", "navigation", "none", "note", "option", "paragraph", "progressbar",
    "radio", "radiogroup", "region", "row", "rowgroup", "rowheader", "scrollbar", "search",
    "searchbox", "separator", "slider", "spinbutton", "status", "strong", "subscript",
    "suggestion", "superscript", "switch", "tab", "table", "tablist", "tabpanel", "term",
    "textbox", "time", "timer", "toolbar", "tooltip", "tree", "treegrid", "treeitem",
];

/// The attributes with which `role=none` is ignored.
const GLOBAL: &[&str] = &[
    "aria-atomic", "aria-busy", "aria-controls", "aria-current", "aria-describedby",
    "aria-description", "aria-details", "aria-dropeffect", "aria-flowto", "aria-grabbed",
    "aria-keyshortcuts", "aria-label", "aria-labelledby", "aria-live", "aria-owns",
    "aria-relevant", "aria-roledescription",
];

/// Elements that are never content.
const NOT_CONTENT: &[&str] = &[
    "script", "style", "template", "noscript", "head", "title", "desc", "metadata", "defs",
    "audio", "canvas", "iframe", "object", "video", "datalist",
];

/// A document with its computed styles, to ask for roles and names.
pub struct Accessibility<'a> {
    doc: &'a Document,
    styled: &'a StyledTree,
    /// By tree (document or shadow tree) and `id`; the first one counts.
    ids: HashMap<(Option<NodeId>, &'a str), NodeId>,
    labels: HashMap<NodeId, Vec<NodeId>>,
    /// `aria-owns`, both ways.
    owned: HashMap<NodeId, Vec<NodeId>>,
    owner: HashMap<NodeId, NodeId>,
}

/// How a name computation came to a node.
#[derive(Clone, Copy, PartialEq)]
enum Via {
    /// It is the one to be named.
    Root,
    /// `aria-labelledby` or `aria-describedby` refers to it.
    Reference,
    Content,
}

#[derive(Default)]
struct Walk {
    seen: HashSet<NodeId>,
    /// Inside of a reference, where no others are followed.
    by_reference: bool,
}

impl<'a> Accessibility<'a> {
    pub fn new(doc: &'a Document, styled: &'a StyledTree) -> Self {
        let mut ax = Accessibility {
            doc,
            styled,
            ids: HashMap::new(),
            labels: HashMap::new(),
            owned: HashMap::new(),
            owner: HashMap::new(),
        };
        let mut all = Vec::new();
        let mut stack = vec![doc.root()];
        while let Some(n) = stack.pop() {
            all.push(n);
            stack.extend(doc.children(n).into_iter().rev());
            stack.extend(doc.shadow_root(n));
        }
        all.retain(|&n| doc.tag_name(n).is_some());
        for &n in &all {
            if let Some(id) = ax.attr(n, "id") {
                ax.ids.entry((doc.enclosing_shadow_root(n), id)).or_insert(n);
            }
        }
        for &n in &all {
            if ax.tag(n) == "label" {
                let target = match ax.attr(n, "for") {
                    Some(id) => ax.by_id(n, id).filter(|&t| ax.is_labelable(t)),
                    None => all.iter().copied().find(|&c| ax.is_labelable(c) && ax.is_within(c, n)),
                };
                if let Some(target) = target {
                    ax.labels.entry(target).or_default().push(n);
                }
            }
            if ax.attr(n, "aria-owns").is_some() && !ax.is_hidden(n) {
                for target in ax.references(n, "aria-owns") {
                    let gone = ax.ancestors(target).any(|a| !ax.is_rendered(a));
                    if !gone && !ax.is_within(n, target) && !ax.owner.contains_key(&target) {
                        ax.owner.insert(target, n);
                        ax.owned.entry(n).or_default().push(target);
                    }
                }
            }
        }
        ax
    }

    // --- The document ---

    fn attr(&self, n: NodeId, name: &str) -> Option<&'a str> {
        self.doc.get_attribute(n, name)
    }

    /// An attribute that says something.
    fn text_attr(&self, n: NodeId, name: &str) -> Option<&'a str> {
        self.attr(n, name).filter(|v| !is_blank(v))
    }

    /// The local name, of an HTML or SVG element.
    fn tag(&self, n: NodeId) -> &'a str {
        let name = self.doc.tag_name(n).unwrap_or_default();
        name.rsplit(':').next().unwrap_or(name)
    }

    fn input_type(&self, n: NodeId) -> String {
        self.attr(n, "type").unwrap_or("text").trim().to_ascii_lowercase()
    }

    fn ancestors(&self, n: NodeId) -> impl Iterator<Item = NodeId> + 'a {
        let doc = self.doc;
        std::iter::successors(Some(n), move |&n| doc.parent(n))
    }

    fn is_within(&self, n: NodeId, of: NodeId) -> bool {
        self.ancestors(n).any(|a| a == of)
    }

    fn by_id(&self, from: NodeId, id: &str) -> Option<NodeId> {
        self.ids.get(&(self.doc.enclosing_shadow_root(from), id)).copied()
    }

    fn references(&self, n: NodeId, name: &str) -> Vec<NodeId> {
        let list = self.attr(n, name).unwrap_or_default();
        list.split_ascii_whitespace().filter_map(|id| self.by_id(n, id)).collect()
    }

    fn is_labelable(&self, n: NodeId) -> bool {
        match self.tag(n) {
            "input" => self.input_type(n) != "hidden",
            "button" | "meter" | "output" | "progress" | "select" | "textarea" => true,
            _ => false,
        }
    }

    fn is_focusable(&self, n: NodeId) -> bool {
        let natively = match self.tag(n) {
            "a" | "area" => self.attr(n, "href").is_some(),
            "button" | "select" | "textarea" => self.attr(n, "disabled").is_none(),
            "input" => self.attr(n, "disabled").is_none() && self.input_type(n) != "hidden",
            "summary" => true,
            _ => self.attr(n, "contenteditable").is_some_and(|v| v != "false"),
        };
        natively || self.attr(n, "tabindex").is_some_and(|v| v.trim().parse::<i32>().is_ok())
    }

    /// The children, with slots filled and `aria-owns` applied.
    fn children(&self, n: NodeId) -> Vec<NodeId> {
        let mut all = self.doc.composed_children(n);
        if !self.owner.is_empty() {
            all.retain(|c| !self.owner.contains_key(c));
            all.extend(self.owned.get(&n).into_iter().flatten());
        }
        all
    }

    // --- Hidden or not (2A) ---

    /// Not `display: none` itself.
    fn is_rendered(&self, n: NodeId) -> bool {
        self.doc.tag_name(n).is_none()
            || self.styled.get(n).is_some_and(|s| s.display != Display::None)
    }

    fn is_visible(&self, n: NodeId) -> bool {
        self.styled.get(n).is_some_and(|s| s.visibility == Visibility::Visible)
    }

    /// Itself the reason that nothing in it is exposed.
    fn is_excluded(&self, n: NodeId) -> bool {
        !self.is_rendered(n) || self.attr(n, "aria-hidden") == Some("true")
    }

    fn is_hidden(&self, n: NodeId) -> bool {
        !self.is_visible(n) || self.ancestors(n).any(|a| self.is_excluded(a))
    }

    // --- Roles ---

    /// The computed role: an ARIA role, `generic` for nothing in particular.
    pub fn role(&self, n: NodeId) -> &'static str {
        for token in self.attr(n, "role").unwrap_or_default().split_ascii_whitespace() {
            let token = token.to_ascii_lowercase();
            let token = match token.as_str() {
                "img" => "image",
                "presentation" => "none",
                "directory" => "list",
                other => other,
            };
            let Some(role) = ROLES.iter().find(|r| **r == token) else { continue };
            match *role {
                "form" | "region" if self.author_name(n).is_empty() => {}
                "none" if self.is_focusable(n) => return self.native_role(n),
                "none" if GLOBAL.iter().any(|a| self.attr(n, a).is_some()) => {
                    return self.native_role(n)
                }
                role => return role,
            }
        }
        self.native_role(n)
    }

    /// The role of the HTML element.
    fn native_role(&self, n: NodeId) -> &'static str {
        let within = |tags: &[&str]| {
            self.ancestors(n).skip(1).any(|a| {
                // A section without a name is no landmark.
                let tag = self.tag(a);
                tags.contains(&tag) && (tag != "section" || !self.author_name(a).is_empty())
            })
        };
        let named = || !self.author_name(n).is_empty();
        match self.tag(n) {
            "a" | "area" if self.attr(n, "href").is_some() => "link",
            "address" | "details" | "fieldset" | "hgroup" | "optgroup" => "group",
            "article" => "article",
            "aside" if within(&["article", "aside", "nav", "section"]) && !named() => "generic",
            "aside" => "complementary",
            "blockquote" => "blockquote",
            // The HTML mapping has no role for a summary; browsers say button.
            "button" | "summary" => "button",
            "caption" => self.in_table(n, "caption", "caption"),
            "code" => "code",
            "datalist" => "listbox",
            "dd" => "definition",
            "del" | "s" => "deletion",
            "dfn" | "dt" => "term",
            "dialog" => "dialog",
            "em" => "emphasis",
            "figure" => "figure",
            "footer" | "header"
                if within(&["article", "aside", "main", "nav", "section"]) => "generic",
            "footer" => "contentinfo",
            "header" => "banner",
            "form" if named() => "form",
            "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => "heading",
            "hr" => "separator",
            "html" => "document",
            "img" => {
                let nameless = ["aria-label", "aria-labelledby"].iter().all(|a| self.text_attr(n, a).is_none());
                if self.attr(n, "alt").is_some_and(str::is_empty) && nameless { "none" } else { "image" }
            }
            "input" => match self.input_type(n).as_str() {
                "button" | "color" | "file" | "image" | "reset" | "submit" => "button",
                "checkbox" => "checkbox",
                "hidden" => "none",
                "number" => "spinbutton",
                "radio" => "radio",
                "range" => "slider",
                _ if self.attr(n, "list").is_some() => "combobox",
                "search" => "searchbox",
                _ => "textbox",
            },
            "ins" => "insertion",
            "li" => {
                let list = self.doc.parent(n).filter(|&p| matches!(self.tag(p), "ul" | "ol" | "menu"));
                if list.is_some_and(|p| self.role(p) == "list") { "listitem" } else { "generic" }
            }
            "main" => "main",
            "mark" => "mark",
            "math" => "math",
            "menu" | "ol" | "ul" => "list",
            "meter" => "meter",
            "nav" => "navigation",
            "option" => "option",
            "output" => "status",
            "p" => "paragraph",
            "progress" => "progressbar",
            "search" => "search",
            "section" if named() => "region",
            "select" => {
                let size = self.attr(n, "size").and_then(|v| v.trim().parse::<u32>().ok());
                let list = size.unwrap_or(1) > 1 || self.attr(n, "multiple").is_some();
                if list { "listbox" } else { "combobox" }
            }
            "strong" => "strong",
            "sub" => "subscript",
            "sup" => "superscript",
            "svg" => "graphics-document",
            "table" => "table",
            "tbody" | "tfoot" | "thead" => self.in_table(n, "rowgroup", "rowgroup"),
            "td" => self.in_table(n, "cell", "gridcell"),
            "textarea" => "textbox",
            "th" => {
                let role = match self.attr(n, "scope").map(str::to_ascii_lowercase).as_deref() {
                    Some("row" | "rowgroup") => "rowheader",
                    Some("col" | "colgroup") => "columnheader",
                    // Without: it heads its row when there are cells in it.
                    _ => {
                        let row = self.doc.parent(n).map(|r| self.doc.children(r)).unwrap_or_default();
                        let cells = row.iter().any(|&c| self.tag(c) == "td");
                        if cells { "rowheader" } else { "columnheader" }
                    }
                };
                self.in_table(n, role, role)
            }
            "time" => "time",
            "tr" => self.in_table(n, "row", "row"),
            _ => "generic",
        }
    }

    /// The role of a part of a table, which depends on the table's.
    fn in_table(&self, n: NodeId, table: &'static str, grid: &'static str) -> &'static str {
        match self.ancestors(n).find(|&a| self.tag(a) == "table").map(|t| self.role(t)) {
            Some("table") | None => table,
            Some("grid" | "treegrid") => grid,
            Some(_) => "generic",
        }
    }

    /// The name that attributes give, which some roles need to apply.
    fn author_name(&self, n: NodeId) -> String {
        let by_reference = self.referenced(n, "aria-labelledby", &mut Walk::default());
        let label = || self.text_attr(n, "aria-label").or_else(|| self.text_attr(n, "title"));
        by_reference.unwrap_or_else(|| label().unwrap_or_default().to_string())
    }

    // --- Names ---

    /// The accessible name.
    pub fn name(&self, n: NodeId) -> String {
        collapse(&self.text(n, &mut Walk::default(), Via::Root, false))
    }

    /// The accessible description; empty when it is the name.
    pub fn description(&self, n: NodeId) -> String {
        let text = self.referenced(n, "aria-describedby", &mut Walk::default());
        let other = || self.text_attr(n, "aria-description").or_else(|| self.text_attr(n, "title"));
        let text = collapse(&text.unwrap_or_else(|| other().unwrap_or_default().to_string()));
        if text == self.name(n) { String::new() } else { text }
    }

    /// The text of the elements an attribute refers to, if there is any.
    fn referenced(&self, n: NodeId, name: &str, walk: &mut Walk) -> Option<String> {
        let targets = self.references(n, name);
        let outer = std::mem::replace(&mut walk.by_reference, true);
        let parts = targets.into_iter().map(|t| self.text(t, walk, Via::Reference, self.is_hidden(t)));
        let text = parts.collect::<Vec<_>>().join(" ");
        walk.by_reference = outer;
        Some(text).filter(|t| !is_blank(t))
    }

    /// The text alternative of `n`. `all`: what is hidden counts, because `n`
    /// is in a hidden element that was referred to.
    fn text(&self, n: NodeId, walk: &mut Walk, from: Via, all: bool) -> String {
        let tag = self.tag(n);
        let again = !walk.seen.insert(n) && from == Via::Content;
        let hidden = from == Via::Content && !all && self.is_excluded(n); // 2A
        if again || hidden || (NOT_CONTENT.contains(&tag) && from == Via::Content && tag != "iframe") {
            return String::new();
        }
        if !walk.by_reference {
            if let Some(text) = self.referenced(n, "aria-labelledby", walk) {
                return text; // 2B
            }
        }
        if from != Via::Root {
            let value = self.value(n, walk);
            if !is_blank(&value) {
                return value; // 2C
            }
        }
        if let Some(label) = self.text_attr(n, "aria-label").filter(|_| tag != "slot") {
            return label.to_string(); // 2D
        }
        if let Some(text) = self.native_name(n, walk).filter(|t| !is_blank(t)) {
            return text; // 2E
        }
        let mut text = String::new();
        if from != Via::Root || self.is_named_by_content(n) {
            text = self.content(n, walk, all); // 2F, 2G, 2H
        }
        let tips = ["title", "placeholder", "aria-placeholder"];
        match tips.iter().find_map(|a| self.text_attr(n, a)).filter(|_| is_blank(&text)) {
            Some(tip) => tip.to_string(), // 2I
            None => text, // the space in `a<b> </b>c` counts
        }
    }

    fn is_named_by_content(&self, n: NodeId) -> bool {
        matches!(
            self.role(n),
            "button" | "cell" | "checkbox" | "columnheader" | "gridcell" | "heading" | "link"
                | "menuitem" | "menuitemcheckbox" | "menuitemradio" | "option" | "radio" | "row"
                | "rowheader" | "switch" | "tab" | "tooltip" | "treeitem"
        ) && !matches!(self.tag(n), "input" | "select" | "textarea")
    }

    /// The name that HTML gives an element.
    fn native_name(&self, n: NodeId, walk: &mut Walk) -> Option<String> {
        let mut first = |tag: &str| {
            let part = self.doc.children(n).into_iter().find(|&c| self.tag(c) == tag)?;
            Some(self.text(part, walk, Via::Content, false))
        };
        match self.tag(n) {
            "area" | "img" => return self.attr(n, "alt").map(str::to_string),
            "fieldset" => return first("legend"),
            "table" => return first("caption"),
            "svg" => {
                let title = self.doc.children(n).into_iter().find(|&c| self.tag(c) == "title")?;
                return Some(self.content(title, walk, true));
            }
            "optgroup" | "option" => return self.attr(n, "label").map(str::to_string),
            _ => {}
        }
        if let Some(labels) = self.labels.get(&n) {
            let parts = labels.iter().map(|&l| self.text(l, walk, Via::Content, false));
            let text = parts.collect::<Vec<_>>().join(" ");
            if !is_blank(&text) {
                return Some(text);
            }
        }
        if self.tag(n) != "input" {
            return None;
        }
        let (value, title) = (self.text_attr(n, "value"), self.text_attr(n, "title"));
        let text = match self.input_type(n).as_str() {
            "button" => value,
            "submit" => value.or(Some("Submit")),
            "reset" => value.or(Some("Reset")),
            "image" => self.text_attr(n, "alt").or(title).or(Some("Submit")),
            _ => None,
        };
        text.map(str::to_string)
    }

    /// The text of what is in an element.
    fn content(&self, n: NodeId, walk: &mut Walk, all: bool) -> String {
        let seen = all || self.is_visible(n);
        let mut out = self.generated(n, PseudoElement::Before);
        for child in self.children(n) {
            match self.doc.kind(child) {
                // (`full-size-kana` is for the eye: it makes other words.)
                NodeKind::Text(text) if seen && self.styled.get(n).is_some_and(|s| s.text_forms[1]) => out.push_str(text),
                NodeKind::Text(text) if seen => {
                    out.push_str(&transform_node_text(self.doc, self.styled, child, text))
                }
                NodeKind::Element(_) => {
                    let text = self.text(child, walk, Via::Content, all);
                    push(&mut out, &text, self.tag(child) == "br" || self.stands_apart(child));
                }
                _ => {}
            }
        }
        out.push_str(&self.generated(n, PseudoElement::After));
        out
    }

    fn stands_apart(&self, n: NodeId) -> bool {
        let display = self.styled.get(n).map(|s| s.display);
        !matches!(display, None | Some(Display::Inline | Display::Contents | Display::None))
    }

    /// The text of `::before` or `::after`.
    fn generated(&self, n: NodeId, side: PseudoElement) -> String {
        let Some((style, text)) = self.styled.pseudo(n, side) else { return String::new() };
        let mut out = String::new();
        if style.visibility == Visibility::Visible && style.display != Display::None {
            let text = match (&style.content_alt, &style.content) {
                (Some(alt), _) => alt,
                (None, Content::Url(_)) => "",
                _ => text.as_str(),
            };
            let apart = style.content_alt.is_some() || style.display != Display::Inline;
            let lang = starfish_style::language(self.doc, n);
            push(&mut out, &transform_text(text, style, lang), apart);
        }
        out
    }

    /// What a control holds, as text.
    fn value(&self, n: NodeId, walk: &mut Walk) -> String {
        let attr = |name| self.text_attr(n, name).map(str::to_string);
        let (tag, role) = (self.tag(n), self.role(n));
        let text = match role {
            "textbox" | "searchbox" | "combobox" | "spinbutton" if tag == "input" => {
                Some(self.doc.control_value(n)).filter(|_| self.input_type(n) != "password")
            }
            "combobox" if tag == "select" => Some(starfish_layout::selected_option_text(self.doc, n)),
            "textbox" if tag == "textarea" => Some(starfish_layout::textarea_value(self.doc, n)),
            "listbox" => {
                let mut chosen = Vec::new();
                let mut stack = vec![n];
                while let Some(o) = stack.pop() {
                    stack.extend(self.children(o).into_iter().rev());
                    if self.attr(o, "aria-selected") == Some("true") || (self.tag(o) == "option" && self.doc.selectedness(o)) {
                        // All: no box is made for the options of a `<select>`.
                        chosen.push(self.text(o, walk, Via::Content, self.tag(o) == "option"));
                    }
                }
                Some(chosen.join(" "))
            }
            "textbox" | "searchbox" | "combobox" => Some(self.content(n, walk, false)),
            "slider" if tag == "input" => Some(starfish_layout::range_values(self.doc, n).0.to_string()),
            "slider" | "spinbutton" | "scrollbar" | "progressbar" | "meter" => {
                attr("aria-valuetext").or(attr("aria-valuenow")).or(attr("value"))
            }
            _ => None,
        };
        text.unwrap_or_default()
    }

    // --- The tree ---

    /// The tree of the document: without what is hidden, and without elements
    /// that are neither named nor anything in particular.
    // shortcut: the document in a frame is not part of it; add its tree under
    // the frame's element when a client asks for one.
    pub fn tree(&self) -> AxNode {
        let root = self.doc.root();
        let mut children = Vec::new();
        self.children(root).into_iter().for_each(|c| self.expose(c, &mut children));
        let mut stack = vec![root];
        let title = std::iter::from_fn(|| {
            let n = stack.pop()?;
            stack.extend(self.doc.children(n).into_iter().rev());
            Some(n)
        })
        .find(|&n| self.tag(n) == "title");
        AxNode {
            node: root,
            role: "RootWebArea",
            name: title.map_or(String::new(), |t| collapse(&self.content(t, &mut Walk::default(), true))),
            description: String::new(),
            value: String::new(),
            states: vec![("focusable", "true".into())],
            children,
        }
    }

    fn expose(&self, n: NodeId, out: &mut Vec<AxNode>) {
        let is_seen = |n| self.doc.parent(n).is_some_and(|p| self.doc.tag_name(p).is_none() || self.is_visible(p));
        let role = match self.doc.kind(n) {
            NodeKind::Text(text) if is_seen(n) => return static_text(n, text, out),
            NodeKind::Element(_) if !self.is_excluded(n) => self.role(n),
            _ => return,
        };
        let mut inside = Vec::new();
        static_text(n, &self.generated(n, PseudoElement::Before), &mut inside);
        // The name says all there is to these.
        let leaf = matches!(
            role,
            "button" | "checkbox" | "image" | "menuitemcheckbox" | "menuitemradio" | "meter"
                | "option" | "progressbar" | "radio" | "scrollbar" | "separator" | "slider"
                | "switch" | "tab"
        ) || matches!(self.tag(n), "input" | "textarea")
            || (NOT_CONTENT.contains(&self.tag(n)));
        if !leaf {
            self.children(n).into_iter().for_each(|c| self.expose(c, &mut inside));
        }
        static_text(n, &self.generated(n, PseudoElement::After), &mut inside);
        if leaf {
            inside.clear();
        }
        let plain = matches!(role, "generic" | "none" | "document");
        let name = if self.is_visible(n) { self.name(n) } else { String::new() };
        if !self.is_visible(n) || (plain && (name.is_empty() || role == "none") && self.attr(n, "tabindex").is_none()) {
            return out.append(&mut inside);
        }
        out.push(AxNode {
            node: n,
            role,
            name,
            description: self.description(n),
            value: collapse(&self.value(n, &mut Walk::default())),
            states: self.states(n, role),
            children: inside,
        });
    }

    fn states(&self, n: NodeId, role: &str) -> Vec<(&'static str, String)> {
        let (tag, mut out) = (self.tag(n), Vec::new());
        let has = |name| self.attr(n, name).is_some();
        let mut set = |name, value: Option<&str>| out.extend(value.map(|v| (name, v.to_string())));
        let flag = |on: bool| on.then_some("true");
        let aria = |name| self.text_attr(n, name).map(str::trim);
        let box_like = matches!(self.input_type(n).as_str(), "checkbox" | "radio") && tag == "input";
        set("disabled", flag(has("disabled") || aria("aria-disabled") == Some("true")));
        set("focused", flag(self.doc.interaction().focus == Some(n)));
        set("focusable", flag(self.is_focusable(n)));
        set("readonly", flag(has("readonly") || aria("aria-readonly") == Some("true")));
        set("required", flag(has("required") || aria("aria-required") == Some("true")));
        set("multiline", flag(tag == "textarea" || aria("aria-multiline") == Some("true")));
        set("level", match tag.as_bytes() {
            _ if role != "heading" => aria("aria-level"),
            [b'h', b'1'..=b'6'] => aria("aria-level").or(Some(&tag[1..])),
            _ => aria("aria-level").or(Some("2")),
        });
        let checked = box_like.then_some(if self.doc.checkedness(n) { "true" } else { "false" });
        set("checked", checked.or(aria("aria-checked")));
        set("pressed", aria("aria-pressed"));
        let selected = (tag == "option").then(|| flag(self.doc.selectedness(n))).flatten();
        set("selected", selected.or(aria("aria-selected")));
        let details = (tag == "summary").then(|| self.doc.parent(n)).flatten();
        let open = details.map(|d| if self.attr(d, "open").is_some() { "true" } else { "false" });
        set("expanded", aria("aria-expanded").or(open));
        out
    }
}

fn static_text(n: NodeId, text: &str, out: &mut Vec<AxNode>) {
    let name = collapse(text);
    if !name.is_empty() {
        let (description, value) = Default::default();
        out.push(AxNode { node: n, role: "StaticText", name, description, value, states: vec![], children: vec![] });
    }
}

fn push(out: &mut String, text: &str, apart: bool) {
    if apart {
        out.push(' ');
    }
    out.push_str(text);
    if apart {
        out.push(' ');
    }
}

fn is_blank(s: &str) -> bool {
    s.bytes().all(|b| b.is_ascii_whitespace())
}

/// ASCII whitespace to single spaces, none around; other spaces are text.
fn collapse(s: &str) -> String {
    s.split_ascii_whitespace().collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
mod tests {
    use crate::{Settings, WebView};

    fn view(html: &str) -> WebView {
        let mut view = WebView::new(Settings::default());
        view.load_html(html, None);
        view
    }

    /// The names of the elements with a `want` attribute, which says what they
    /// should be; `role:` in front of it is about the role.
    fn check(html: &str) {
        let view = view(html);
        let (doc, mut stack, mut count) = (view.page().document(), vec![view.page().root()], 0);
        while let Some(n) = stack.pop() {
            stack.extend(doc.children(n));
            let Some(want) = doc.get_attribute(n, "want") else { continue };
            let (role, name) = view.accessibility(|ax| (ax.role(n), ax.name(n)));
            match want.strip_prefix("role:") {
                Some(want) => assert_eq!(role, want, "{}", doc.outer_html(n)),
                None => assert_eq!(name, want, "{}", doc.outer_html(n)),
            }
            count += 1;
        }
        assert_eq!(count, html.matches(" want=").count());
    }

    #[test]
    fn roles() {
        check(
            "<section want=role:generic>x</section><section title=t want=role:region>
             <aside want=role:generic></aside><aside aria-label=a want=role:complementary></aside></section>
             <a want=role:generic>x</a><a href=x role='foo Button' want=role:button>x</a>
             <nav role='region group' want=role:group></nav><nav role=widget want=role:navigation></nav>
             <h1 role=none want=role:none>x</h1><h1 role=none tabindex=0 want=role:heading>x</h1>
             <ul role=none><li want=role:generic></ul><ul><li want=role:listitem></ul>
             <img alt='' want=role:none><img want=role:image><input type=search list=l want=role:combobox>
             <select size=2 want=role:listbox></select>
             <table><tr><th want=role:columnheader><th></tr><tr><th want=role:rowheader><td want=role:cell></tr></table>
             <table role=grid><tr><td want=role:gridcell></table>",
        );
    }

    #[test]
    fn names() {
        check(
            "<style>.b::before { content: 'shown' / 'b' attr(id) } .u { text-transform: uppercase }</style>
             <button want='a b c'>a<div>b</div>c</button><button want='abc'>a<b>b</b>c</button>
             <a href=x id=1 class='b u' want='B1 X'>x</a>
             <button aria-labelledby='h v none' aria-label=no want='hid den seen'>x</button>
             <p id=h hidden>hid <span style='display:none'>den</span></p><p id=v>seen<i hidden>no</i></p>
             <label>Flash <input type=checkbox want='Flash 3 times'><input value=3 aria-label=n want=n> times</label>
             <label for=t>One</label><label for=t>Two</label><input id=t title=no want='One Two'>
             <input placeholder=p want=p><input type=submit want=Submit><img alt='' title=t want=t>
             <fieldset want=L><legend>L</legend>x</fieldset><div want=''>x</div>",
        );
        check("<h2 want='x own'>x <i aria-owns=o></i></h2><p aria-hidden=true><b id=o>own</b></p>");
    }

    #[test]
    fn the_tree_has_what_is_exposed() {
        let html = "<title>T</title><div><p>a <b>b</b></p></div><p hidden>no</p><p aria-hidden=true>no</p>
            <p style='visibility:hidden'>no<b style='visibility:visible'>yes</b></p>
            <label>N<input value=v required></label><button disabled title=d>Go</button>";
        let tree = view(html).accessibility(|ax| ax.tree());
        assert_eq!(
            tree.outline().lines().map(str::trim).collect::<Vec<_>>(),
            [
                "RootWebArea \"T\" focusable=true",
                "paragraph",
                "StaticText \"a\"",
                "StaticText \"b\"",
                "StaticText \"yes\"",
                "StaticText \"N\"",
                "textbox \"N\" value=\"v\" focusable=true required=true",
                "button \"Go\" description=\"d\" disabled=true",
            ]
        );
    }
}
