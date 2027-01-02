//! The lenient parser: token stream → [`Stylesheet`]. Never panics; recovers
//! from malformed input the way CSS error handling does.

use crate::color;
use crate::container::ContainerQuery;
use crate::model::{property_name, SheetId};
use crate::model::{
    ColorScheme, Component, Contrast, CounterStyleRule, Declaration,
    FaceDescriptors, FontFaceRule, FontFaceStyle, FontSrc, Gate, Import, Keyframe, KeyframesRule,
        LayerBlock, MediaBlock,
    MediaCondition, MediaFeature, MediaQuery, MediaType, Orientation, Owner, PointerKind, PositionTryRule, PropertyRule, RangeAxis,
    RangeBound, RangeFeature, Rule, Scope, Stylesheet,
    SupportsBlock, SupportsCondition, Value,
};
use crate::selector::{
    AttrOp, AttrSelector, Combinator, Nth, PseudoClass, PseudoElement, RelativeSelector,
    Selector, SelectorBuilder, SelectorPart, TransitionPseudo,
};
use crate::tokenizer::{Token, Tokenizer};
use std::collections::HashMap;
use std::rc::Rc;

mod text;
pub use text::{escape_ident, media_text, quoted_string, selector_text}; // E231-M1

thread_local!(static HOST_CONTEXT_SEEN: std::cell::Cell<bool> = const { std::cell::Cell::new(false) });

/// E229-M2: whether a `:host-context()` was parsed yet, for a page of this thread: then a
/// shadow tree reads what it is in.
pub fn host_context_seen() -> bool {
    HOST_CONTEXT_SEEN.get()
}

static SNAP_SEEN: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// E226-M2: whether any `scroll-snap-type` was parsed yet: without one, no layout has to be
/// made to know how far something is scrolled.
pub fn snap_seen() -> bool {
    SNAP_SEEN.load(std::sync::atomic::Ordering::Relaxed)
}

/// A token paired with the byte span `[start, end)` it covers in the source.
struct Spanned {
    tok: Token,
    start: usize,
    end: usize,
}

/// Whether a name in the value of the property can be a colour: not in one that only has
/// names (E234-M1).
fn has_colors(property: &str) -> bool {
    !property.starts_with("--") && !property.starts_with("view-transition-")
}

/// Tokenize `s` and classify it into a list of [`Component`]s, reusing the same
/// value-building logic as declaration values. Used to re-parse value strings
/// (e.g. `var()` fallbacks). Whitespace-trimmed; no `!important` handling.
pub(crate) fn parse_component_values(s: &str, colors: bool) -> Vec<Component> {
    let mut tz = Tokenizer::new(s);
    let mut toks: Vec<Spanned> = Vec::new();
    loop {
        let start = tz.pos();
        let tok = tz.next_token();
        let end = tz.pos();
        let eof = tok == Token::Eof;
        toks.push(Spanned { tok, start, end });
        if eof {
            break;
        }
    }
    // Exclude the trailing Eof token (its empty span would yield a `Raw("")`).
    let hi = toks.len().saturating_sub(1);
    let p = Parser {
        css: s,
        toks,
        pos: 0,
        namespaces: HashMap::new(),
        layers: Vec::new(),
        in_has: Default::default(),
        owner: Owner::default(),
        place: Place::default(),
    };
    p.classify_components(0, hi, colors)
}

pub(crate) fn parse(css: &str, scopes: Vec<String>) -> Stylesheet {
    // Tokenize fully up front, recording spans so we can slice `raw` later.
    let mut tz = Tokenizer::new(css);
    let mut toks: Vec<Spanned> = Vec::new();
    loop {
        let start = tz.pos();
        let tok = tz.next_token();
        let end = tz.pos();
        let eof = tok == Token::Eof;
        toks.push(Spanned { tok, start, end });
        if eof {
            break;
        }
    }

    let mut p = Parser {
        css,
        toks,
        pos: 0,
        namespaces: HashMap::new(),
        layers: Vec::new(),
        in_has: Default::default(),
        owner: Owner::default(),
        place: Place::default(),
    };
    let mut rules = Vec::new();
    let mut font_faces = Vec::new();
    let mut media_blocks = Vec::new();
    let mut keyframes = Vec::new();
    let mut supports_blocks = Vec::new();
    let mut layer_blocks = Vec::new();
    let mut property_rules = Vec::new();
    let mut counter_style_rules = Vec::new();
    let mut position_try_rules = Vec::new();
    let mut imports = Vec::new(); // E107-M5
    for text in &scopes {
        // (`Import::scope` is of one that is valid.)
        let (roots, limits) = parse_scope(text).unwrap_or_default();
        let _ = p.place.push(Around::Scope(roots, limits), None, &p.owner);
    }
    p.parse_rule_list(
        &mut rules,
        &mut imports,
        &mut font_faces,
        &mut media_blocks,
        &mut keyframes,
        &mut supports_blocks,
        &mut layer_blocks,
        &mut property_rules,
        &mut counter_style_rules,
        &mut position_try_rules,
    );
    let mut order = Vec::new();
    p.layers.iter().for_each(|(name, _)| register_layer(&mut order, name));
    let (font_faces, property_rules) = (by_layer(&order, font_faces), by_layer(&order, property_rules));
    let counter_style_rules = by_layer(&order, counter_style_rules);
    let position_try_rules = by_layer(&order, position_try_rules);
    Stylesheet {
        id: SheetId::new(),
        media: None,
        gates: Vec::new(),
        layer: None,
        rules,
        imports,
        font_faces,
        media_blocks,
        keyframes,
        supports_blocks,
        layer_blocks,
        layer_order: p.layers,
        owner: p.owner,
        user_agent: false,
        scopes,
        property_rules,
        counter_style_rules,
        position_try_rules,
    }
}

struct Parser<'a> {
    css: &'a str,
    toks: Vec<Spanned>,
    pos: usize,
    /// E136-M3: the `@namespace` prefixes so far, with their names; "" is the
    /// default namespace.
    // shortcut: selectors of nested rules are parsed again without them (none
    // is limited by a default one); hand them down when a page nests such a rule.
    namespaces: HashMap<String, String>,
    /// `Stylesheet::layer_order`
    layers: Vec<(String, Vec<Gate>)>,
    /// E163-M1: the arguments of a `:has()` are being read.
    in_has: std::cell::Cell<bool>,
    /// `Stylesheet::owner`
    owner: Owner,
    /// Where the whole sheet is.
    place: Place,
}

impl<'a> Parser<'a> {
    fn peek(&self) -> &Token {
        &self.toks[self.pos].tok
    }

    fn bump(&mut self) -> &Spanned {
        let i = self.pos;
        if self.pos + 1 < self.toks.len() {
            self.pos += 1;
        }
        &self.toks[i]
    }

    fn skip_whitespace(&mut self) {
        while matches!(self.peek(), Token::Whitespace) {
            self.bump();
        }
    }

    // --- §4.1 top level ---

    #[allow(clippy::too_many_arguments)]
    fn parse_rule_list(
        &mut self,
        out: &mut Vec<Rule>,
        imports: &mut Vec<Import>, // E107-M5
        font_faces: &mut Vec<(FontFaceRule, Option<String>)>,
        media_blocks: &mut Vec<MediaBlock>,
        keyframes: &mut Vec<KeyframesRule>,
        supports_blocks: &mut Vec<SupportsBlock>,
        layer_blocks: &mut Vec<LayerBlock>,
        property_rules: &mut Vec<(PropertyRule, Option<String>)>,
        counter_style_rules: &mut Vec<(CounterStyleRule, Option<String>)>,
        position_try_rules: &mut Vec<(PositionTryRule, Option<String>)>,
    ) {
        // One ordinal counter across ALL captured at-blocks (E24-M2): the
        // cascade's k-way merge uses it to order blocks sharing a source_index.
        let mut at_ordinal = 0usize;
        let at = std::mem::take(&mut self.place); // E205-M1
        // E107-M5: `@import` is valid only before every rule but `@charset`
        // and `@layer` statements.
        let mut imports_ok = true;
        loop {
            // The blocks an at-rule or a rule leaves.
            let mut nested = Vec::new();
            self.skip_whitespace();
            match self.peek() {
                Token::Eof => return,
                Token::AtKeyword(name) => {
                    let keeps_imports = ["charset", "import", "layer"]
                        .iter()
                        .any(|n| name.eq_ignore_ascii_case(n));
                    if name.eq_ignore_ascii_case("import") {
                        if let Some(import) = self.parse_import() {
                            if imports_ok {
                                imports.push(import);
                            }
                        }
                    } else if name.eq_ignore_ascii_case("font-face") {
                        if let Some(ff) = self.parse_font_face() {
                            font_faces.push((ff, at.layer.clone()));
                        }
                    } else if ["media", "supports", "layer", "container", "scope"]
                        .iter()
                        .any(|n| name.eq_ignore_ascii_case(n))
                    {
                        // E121-M2: the blocks inside it follow it.
                        match name.eq_ignore_ascii_case("layer") {
                            true => self.parse_layer(&at, &mut nested),
                            false => self.parse_conditional(at.clone(), &mut nested),
                        }
                    } else if matches!(name.to_ascii_lowercase().as_str(), "keyframes" | "-webkit-keyframes") {
                        if let Some(kf) = self.parse_keyframes() {
                            keyframes.push(kf);
                        }
                    } else if name.eq_ignore_ascii_case("property") {
                        if let Some(pr) = self.parse_property() {
                            property_rules.push((pr, at.layer.clone()));
                        }
                    } else if name.eq_ignore_ascii_case("counter-style") {
                        // E42-M3: capture `@counter-style <name> { … }`.
                        if let Some(cr) = self.parse_counter_style() {
                            counter_style_rules.push((cr, at.layer.clone()));
                        }
                    } else if name.eq_ignore_ascii_case("position-try") {
                        position_try_rules.extend(self.parse_position_try().map(|r| (r, at.layer.clone())));
                    } else if name.eq_ignore_ascii_case("namespace") {
                        self.parse_namespace(out.is_empty()); // E136-M3
                    } else {
                        // E121-M3: an unknown at-rule is dropped and does not
                        // end the `@import`s.
                        let known = [
                            "page",
                            "font-feature-values",
                            "font-palette-values",
                        ]
                        .iter()
                        .any(|n| name.eq_ignore_ascii_case(n));
                        self.skip_at_rule();
                        if !known {
                            continue;
                        }
                    }
                    if !keeps_imports || !nested.is_empty() {
                        imports_ok = false;
                    }
                }
                // Stray closing/structural tokens at top level → ignore.
                Token::RightBrace | Token::Semicolon => {
                    self.bump();
                }
                _ => {
                    let rules = self.parse_qualified_rule(&at, &mut nested);
                    // E107-M5; E121-M3: a rule dropped as invalid does not count.
                    imports_ok &= rules.is_empty() && nested.is_empty();
                    out.extend(rules);
                }
            }
            for n in nested {
                // E28-M3: one nested in a rule is after that, to win ties over its
                // declarations.
                let index = (out.len(), at_ordinal);
                at_ordinal += 1;
                match n {
                    Nested::Media(mut b) => {
                        (b.source_index, b.at_ordinal) = index;
                        media_blocks.push(b);
                    }
                    Nested::Supports(mut b) => {
                        (b.source_index, b.at_ordinal) = index;
                        supports_blocks.push(b);
                    }
                    Nested::Layer(mut b) => {
                        (b.source_index, b.at_ordinal) = index;
                        layer_blocks.push(b);
                    }
                    Nested::Rules(rules) => out.extend(rules),
                    Nested::Property(p, layer) => property_rules.push((p, layer)),
                    Nested::FontFace(f, layer) => font_faces.push((f, layer)),
                    Nested::CounterStyle(c, layer) => counter_style_rules.push((c, layer)),
                    Nested::PositionTry(r, layer) => position_try_rules.push((r, layer)),
                    Nested::Keyframes(k) => keyframes.push(k),
                }
            }
        }
    }

    // --- §4.4 at-rules: skip statement (`;`) or block (`{…}`) ---

    fn skip_at_rule(&mut self) {
        self.bump(); // the AtKeyword
        self.recover_at_rule_tail();
    }

    /// E121-M3: consume one component value: a token, or a whole `( … )`,
    /// `[ … ]`, `{ … }` or function with what is inside it.
    fn consume_component(&mut self) {
        // E126-M3: a block ends at its own closer only: `[ ( ] ) }` is one
        // (an unquoted `url(…)` is one token since E126-M2).
        let mut open: Vec<Token> = Vec::new();
        loop {
            let close = match self.peek() {
                Token::Eof => return,
                Token::LeftParen | Token::Function(_) => Some(Token::RightParen),
                Token::LeftBracket => Some(Token::RightBracket),
                Token::LeftBrace => Some(Token::RightBrace),
                _ => None,
            };
            if let Some(c) = close {
                open.push(c);
            } else if open.last() == Some(self.peek()) {
                open.pop();
            }
            self.bump();
            if open.is_empty() {
                return;
            }
        }
    }

    /// Consume a balanced `{ … }` block (cursor must be on `{`).
    fn skip_block(&mut self) {
        self.bump(); // `{`
        let mut depth = 1;
        while depth > 0 {
            match self.peek() {
                Token::Eof => return,
                Token::LeftBrace => depth += 1,
                Token::RightBrace => depth -= 1,
                _ => {}
            }
            self.bump();
        }
    }

    // --- E107-M5: @import ---

    /// Parse `@import <url> [layer[(<name>)]] [supports(…)] [<media-query-list>];`
    /// (cursor on `@import`; leaves it past the `;`, or past a block, which
    /// makes the rule invalid). `None` when the rule is invalid or its media list
    /// can never match a screen.
    fn parse_import(&mut self) -> Option<Import> {
        let unnamed = format!("(import {})", self.pos);
        self.bump(); // @import
        self.skip_whitespace();
        let url = self.url_or_string();
        let mut prelude: Vec<Token> = Vec::new();
        let (mut layer, mut scope, mut gates) = (None, None, Vec::new()); // E151-M16
        loop {
            match self.peek().clone() {
                Token::Eof => break,
                Token::Semicolon => {
                    self.bump();
                    break;
                }
                Token::LeftBrace => {
                    self.skip_block();
                    return None;
                }
                Token::Ident(n) if prelude.is_empty() && n.eq_ignore_ascii_case("layer") => {
                    self.bump();
                    layer = Some(unnamed.clone());
                }
                Token::Function(f)
                    if prelude.is_empty()
                        && ["layer", "supports", "scope"].iter().any(|n| f.eq_ignore_ascii_case(n)) =>
                {
                    let open = self.pos;
                    self.bump();
                    let start = self.toks[self.pos].start;
                    let end = self.skip_to_close_paren()?;
                    if f.eq_ignore_ascii_case("layer") {
                        layer = Some(self.css[start..end].trim().to_string());
                    } else if f.eq_ignore_ascii_case("scope") {
                        let text = self.css[start..end].trim();
                        let text = match text.is_empty() || text.starts_with('(') {
                            true => text.to_string(),
                            false => format!("({text})"),
                        };
                        let (roots, limits) = parse_scope(&text)?;
                        Place::default().push(Around::Scope(roots, limits), None, &self.owner)?;
                        scope = Some(text);
                    } else {
                        self.toks[open].tok = Token::LeftParen; // `(…)`, a condition
                        let condition = self.parse_supports_condition(open, self.pos);
                        gates.push(Gate::Supports(condition));
                    }
                }
                Token::Whitespace => {
                    self.bump();
                }
                t => {
                    self.bump();
                    prelude.push(t);
                }
            }
        }
        let url = url.filter(|u| !u.is_empty())?;
        if !prelude.is_empty() {
            let query = parse_media_query_tokens(&prelude);
            let screen = |c: &MediaCondition| c.negated || c.media_type != MediaType::Print;
            if !query.conditions.iter().any(screen) {
                return None;
            }
            gates.push(Gate::Media(query));
        }
        if let Some(name) = &layer {
            self.layers.push((name.clone(), gates.clone()));
        }
        Some(Import { url, gates, layer, scope, layers: self.layers.len() })
    }

    /// Cursor just past a `(` or function token: consume through the matching
    /// `)` and return its start offset (the end of the contents); `None` at EOF.
    fn skip_to_close_paren(&mut self) -> Option<usize> {
        let mut depth = 1;
        loop {
            match self.peek() {
                Token::Eof => return None,
                Token::LeftParen | Token::Function(_) => depth += 1,
                Token::RightParen => {
                    depth -= 1;
                    if depth == 0 {
                        let end = self.toks[self.pos].start;
                        self.bump();
                        return Some(end);
                    }
                }
                _ => {}
            }
            self.bump();
        }
    }

    // --- E6-M2: @font-face capture ---

    /// Parse a `@font-face` rule. The cursor is on the `@font-face` keyword.
    /// Reuses `parse_declaration_block` for the `{…}` body and folds the
    /// descriptors into a `FontFaceRule`. Returns `None` (and resyncs the
    /// stream) for a malformed/blockless rule or one missing family/src.
    fn parse_font_face(&mut self) -> Option<FontFaceRule> {
        self.bump(); // @font-face
        self.skip_whitespace();
        if !matches!(self.peek(), Token::LeftBrace) {
            // statement form / malformed: behave like a skipped at-rule.
            self.recover_at_rule_tail();
            return None;
        }
        let decls = self.parse_declaration_block(); // leaves cursor past `}`
        fold_font_face(&decls)
    }

    /// Consume to (and past) the next top-level `;`, or skip a balanced `{…}`
    /// block, mirroring `skip_at_rule` after the keyword. Used when a
    /// `@font-face` is not followed by a block.
    fn recover_at_rule_tail(&mut self) {
        loop {
            match self.peek() {
                Token::Eof => return,
                Token::Semicolon => {
                    self.bump();
                    return;
                }
                Token::LeftBrace => {
                    self.skip_block();
                    return;
                }
                // E121-M3: a `;` or `{` inside `[ … ]` / `( … )` is not the end.
                _ => self.consume_component(),
            }
        }
    }

    // --- E13-M3: @media capture ---

    /// E121-M2: a `@media`, `@supports` or `@container` block (cursor on its keyword)
    /// and those inside it, each `at` what the blocks around it say, into `out`.
    fn parse_conditional(&mut self, mut at: Place, out: &mut Vec<Nested>) {
        if let Some(around) = self.parse_around() {
            match at.push(around, None, &self.owner) {
                Some(()) => self.parse_block(at, out),
                None => self.skip_block(),
            }
        }
    }

    /// E205-M1: the selectors in `[(<root>)] [to (<limit>)]`, as text; `None`: it is not one.
    fn scope_prelude(&self, lo: usize, hi: usize) -> Option<(Option<String>, Option<String>)> {
        let list = |lo: usize, hi: usize| {
            let end = matches!(self.toks[lo].tok, Token::LeftParen).then(|| self.matching_paren(lo, hi))??;
            Some((self.slice_raw(lo + 1, end), self.trim_ws_range(end + 1, hi).0))
        };
        let (mut at, hi) = self.trim_ws_range(lo, hi);
        let (mut roots, mut limits) = (None, None);
        if at < hi && matches!(self.toks[at].tok, Token::LeftParen) {
            let (text, next) = list(at, hi)?;
            (roots, at) = (Some(text), next);
        }
        if at < hi && matches!(&self.toks[at].tok, Token::Ident(to) if to.eq_ignore_ascii_case("to")) {
            let open = self.trim_ws_range(at + 1, hi).0;
            let (text, next) = (open < hi).then(|| list(open, hi))??;
            (limits, at) = (Some(text), next);
        }
        (at >= hi).then_some((roots, limits))
    }

    /// What a `@media`, `@supports` or `@container` (cursor on its keyword; leaves it
    /// on the `{`) says of its block. An at-rule whose prelude ends at a `;` (or at the
    /// end) is dropped there.
    fn parse_around(&mut self) -> Option<Around> {
        let Token::AtKeyword(name) = self.bump().tok.clone() else { return None };
        let prelude_start = self.pos;
        let mut depth = 0usize;
        loop {
            match self.peek() {
                Token::Eof => return None,
                Token::Semicolon if depth == 0 => {
                    self.bump();
                    return None;
                }
                Token::LeftBrace if depth == 0 => break,
                Token::LeftParen | Token::Function(_) | Token::LeftBracket => depth += 1,
                Token::RightParen | Token::RightBracket => depth = depth.saturating_sub(1),
                _ => {}
            }
            self.bump();
        }
        let prelude_end = self.pos; // index of the `{`
        Some(match name.to_ascii_lowercase().as_str() {
            "media" => {
                let prelude: Vec<Token> =
                    self.toks[prelude_start..prelude_end].iter().map(|s| s.tok.clone()).collect();
                Around::Gate(Gate::Media(parse_media_query_tokens(&prelude)))
            }
            "container" => {
                let text = self.slice_raw(prelude_start, prelude_end);
                match crate::container::parse_container_queries(&text) {
                    Some(queries) => Around::Container(queries),
                    None => {
                        self.skip_block(); // E204-M2: an invalid one is dropped
                        return None;
                    }
                }
            }
            "scope" => match self.scope_prelude(prelude_start, prelude_end) {
                Some((roots, limits)) => Around::Scope(roots, limits),
                None => {
                    self.skip_block();
                    return None;
                }
            },
            // E205-M5: in a style rule.
            "layer" => match self.slice_raw(prelude_start, prelude_end).trim() {
                "" => Around::Layer(format!("({prelude_start})")),
                n if n.contains(|c: char| c == ',' || c.is_whitespace()) => {
                    self.skip_block();
                    return None;
                }
                n => Around::Layer(n.to_string()),
            },
            _ => Around::Gate(Gate::Supports(self.parse_supports_condition(prelude_start, prelude_end))),
        })
    }

    /// E151-M16: what is in the `{ … }` of a `@media`, `@supports`, `@container` or
    /// `@layer` (cursor on the `{`; leaves it past the matching `}`), in source order:
    /// its rules in one block or, where others are between them, in several.
    fn parse_block(&mut self, at: Place, out: &mut Vec<Nested>) {
        self.bump(); // `{`
        let first = out.len();
        let mut rules = Vec::new();
        loop {
            self.skip_whitespace();
            let name = match self.peek() {
                Token::Eof => break, // unbalanced at EOF → close.
                Token::RightBrace => {
                    self.bump();
                    break;
                }
                Token::Semicolon => {
                    self.bump();
                    continue;
                }
                Token::AtKeyword(n) => n.to_ascii_lowercase(),
                // E205-M1: those right in a `@scope` are of what it begins at.
                _ if at.scope.is_some() && !self.next_is_nested_rule() => {
                    let mut declarations = Vec::new();
                    while !matches!(self.peek(), Token::Eof | Token::RightBrace | Token::AtKeyword(_)) && !self.next_is_nested_rule() {
                        match self.peek() {
                            Token::Semicolon | Token::Whitespace => drop(self.bump()),
                            _ => declarations.extend(self.parse_declaration()),
                        }
                    }
                    rules.extend(at.rule(SCOPED, declarations));
                    continue;
                }
                _ => {
                    let mut nested = Vec::new();
                    rules.extend(self.parse_qualified_rule(&at, &mut nested));
                    if !nested.is_empty() {
                        out.extend(at.block(&mut rules));
                        out.append(&mut nested);
                    }
                    continue;
                }
            };
            match name.as_str() {
                "media" | "supports" | "layer" | "container" | "scope" => {
                    out.extend(at.block(&mut rules));
                    match name.as_str() {
                        "layer" => self.parse_layer(&at, out),
                        _ => self.parse_conditional(at.clone(), out),
                    }
                }
                "keyframes" | "-webkit-keyframes" => {
                    out.extend(self.parse_keyframes().map(Nested::Keyframes));
                }
                // E205-M5: those in a layer or a scope.
                // shortcut: not in a `@media` or a `@supports`; keep them with its condition
                // when a page has one there.
                "property" if at.gates.is_empty() => {
                    out.extend(self.parse_property().map(|p| Nested::Property(p, at.layer.clone())));
                }
                "font-face" if at.gates.is_empty() => {
                    out.extend(self.parse_font_face().map(|f| Nested::FontFace(f, at.layer.clone())));
                }
                "counter-style" if at.gates.is_empty() => {
                    out.extend(self.parse_counter_style().map(|c| Nested::CounterStyle(c, at.layer.clone())));
                }
                "position-try" if at.gates.is_empty() => {
                    out.extend(self.parse_position_try().map(|r| Nested::PositionTry(r, at.layer.clone())));
                }
                _ => self.skip_at_rule(),
            }
        }
        match out.len() == first {
            true => out.push(at.wrap(rules)),
            false => out.extend(at.block(&mut rules)),
        }
    }

    // E62-M2: given `open` pointing at a `LeftParen` in `[open, hi)`, return the
    // index of the matching `RightParen` (nesting-aware), or `None` if unbalanced
    // within the range.
    fn matching_paren(&self, open: usize, hi: usize) -> Option<usize> {
        let mut depth = 0usize;
        for i in open..hi {
            match self.toks[i].tok {
                Token::LeftParen | Token::Function(_) => depth += 1,
                Token::RightParen => {
                    depth -= 1;
                    if depth == 0 {
                        return Some(i);
                    }
                }
                _ => {}
            }
        }
        None
    }

    /// Trim whitespace tokens off both ends of `[lo, hi)`.
    fn trim_ws_range(&self, mut lo: usize, mut hi: usize) -> (usize, usize) {
        while lo < hi && matches!(self.toks[lo].tok, Token::Whitespace) {
            lo += 1;
        }
        while hi > lo && matches!(self.toks[hi - 1].tok, Token::Whitespace) {
            hi -= 1;
        }
        (lo, hi)
    }

    /// Parse a `@supports` condition from tokens `[lo, hi)` (recursive descent):
    ///   cond      := `not` in-parens
    ///              | in-parens (`and` in-parens)*
    ///              | in-parens (`or` in-parens)*
    ///   in-parens := `(` cond `)` | `(` ident `:` value `)`
    /// `selector(…)` and the font functions are in-parens, too. Mixed `and`/`or` without parens and any
    /// other unrecognized shape → `Unknown` (never matches). NEVER panics.
    fn parse_supports_condition(&self, lo: usize, hi: usize) -> SupportsCondition {
        let (lo, hi) = self.trim_ws_range(lo, hi);
        if lo >= hi {
            return SupportsCondition::Unknown;
        }
        // `not <in-parens>` — must consume the whole range.
        if let Token::Ident(id) = &self.toks[lo].tok {
            if id.eq_ignore_ascii_case("not") {
                let (j, _) = self.trim_ws_range(lo + 1, hi);
                return match self.parse_supports_in_parens(j, hi) {
                    Some((c, next)) if self.trim_ws_range(next, hi).0 >= hi => {
                        SupportsCondition::Not(Box::new(c))
                    }
                    _ => SupportsCondition::Unknown,
                };
            }
        }
        // <in-parens> joined by a homogeneous run of `and` XOR `or`.
        let mut parts = Vec::new();
        let mut is_and: Option<bool> = None;
        let mut i = lo;
        loop {
            let Some((c, next)) = self.parse_supports_in_parens(i, hi) else {
                return SupportsCondition::Unknown;
            };
            parts.push(c);
            let (j, _) = self.trim_ws_range(next, hi);
            if j >= hi {
                break;
            }
            let this_and = match &self.toks[j].tok {
                Token::Ident(id) if id.eq_ignore_ascii_case("and") => true,
                Token::Ident(id) if id.eq_ignore_ascii_case("or") => false,
                _ => return SupportsCondition::Unknown,
            };
            match is_and {
                None => is_and = Some(this_and),
                // mixed `and`/`or` without parens → Unknown.
                Some(prev) if prev != this_and => return SupportsCondition::Unknown,
                _ => {}
            }
            let (k, _) = self.trim_ws_range(j + 1, hi);
            i = k;
        }
        match (parts.len(), is_and) {
            (1, _) => parts.into_iter().next().unwrap(),
            (_, Some(true)) => SupportsCondition::And(parts),
            _ => SupportsCondition::Or(parts),
        }
    }

    /// Parse one parenthesized `@supports` term starting at token `i`: returns
    /// the condition and the index just past the closing `)`. `None` when `i`
    /// is not an open paren with a matching close (e.g. a `Function(` token).
    /// Unparseable parenthesized content yields `Unknown` (general-enclosed),
    /// NOT `None`, so an `or` sibling can still match.
    fn parse_supports_in_parens(&self, i: usize, hi: usize) -> Option<(SupportsCondition, usize)> {
        // E152-M1: CSS Conditional 5 §2.2.
        if let Some(Token::Function(name)) = self.toks[..hi].get(i).map(|t| &t.tok) {
            let answer = |known| match known {
                true => SupportsCondition::And(vec![]),
                false => SupportsCondition::Or(vec![]),
            };
            if name.eq_ignore_ascii_case("selector") {
                let close = self.find_paren_close(i, hi)?;
                let sel = self.parse_complex_selector(i + 1, close);
                return Some((answer(sel.is_some_and(|s| s.is_known())), close + 1));
            }
            let supported: fn(&str) -> bool = match name.to_ascii_lowercase().as_str() {
                "font-format" => font_format_supported,
                "font-tech" => font_tech_supported,
                "named-feature" => |name| name == "single-axis-scroll-container", // E207-M4
                _ => return None,
            };
            let close = self.find_paren_close(i, hi)?;
            let (lo, end) = self.trim_ws_range(i + 1, close);
            let known = match self.toks[lo..end].iter().map(|t| &t.tok).collect::<Vec<_>>()[..] {
                [Token::Ident(word)] => supported(&word.to_ascii_lowercase()),
                _ => return Some((SupportsCondition::Unknown, close + 1)),
            };
            return Some((answer(known), close + 1));
        }
        if i >= hi || !matches!(self.toks[i].tok, Token::LeftParen) {
            return None;
        }
        let close = self.find_paren_close(i, hi)?;
        let (lo, ihi) = self.trim_ws_range(i + 1, close);
        // `( ident : value )` → Decl.
        if let Some(Token::Ident(name)) = self.toks.get(lo).map(|s| &s.tok) {
            let (j, _) = self.trim_ws_range(lo + 1, ihi);
            if j < ihi && matches!(self.toks[j].tok, Token::Colon) {
                // Custom properties keep case; others lowercased (like decls).
                let name = property_name(name);
                // build_value strips a trailing `!important` into the flag.
                let (value, important) = self.build_value(j + 1, ihi, has_colors(&name));
                // E121-M2: a `;` ends a declaration: `(margin: 0;)` is not one
                // (`[;]` is a block, which holds it).
                let mut depth = 0usize;
                let semicolon = self.toks[j + 1..ihi].iter().any(|t| match t.tok {
                    Token::LeftParen
                    | Token::LeftBracket
                    | Token::LeftBrace
                    | Token::Function(_) => {
                        depth += 1;
                        false
                    }
                    Token::RightParen | Token::RightBracket | Token::RightBrace => {
                        depth = depth.saturating_sub(1);
                        false
                    }
                    Token::Semicolon => depth == 0,
                    _ => false,
                });
                if value.raw.is_empty() && value.components.is_empty() || semicolon {
                    // `(display:)` — invalid → general-enclosed, never matches.
                    return Some((SupportsCondition::Unknown, close + 1));
                }
                return Some((
                    SupportsCondition::Decl(Declaration {
                        name,
                        value,
                        important,
                    }),
                    close + 1,
                ));
            }
        }
        // `( cond )` — recurse (garbage inside resolves to Unknown).
        Some((self.parse_supports_condition(lo, ihi), close + 1))
    }

    // --- E30-M1: @property capture ---

    /// Parse `@property --name { syntax; inherits; initial-value }`. Cursor on
    /// `@property`. Dropped (None) on a non-`--` name, no block, or a missing
    /// required `syntax`/`inherits` descriptor.
    fn parse_property(&mut self) -> Option<PropertyRule> {
        self.bump(); // @property
        let pstart = self.pos;
        while !matches!(self.peek(), Token::LeftBrace | Token::Eof) {
            self.bump();
        }
        if matches!(self.peek(), Token::Eof) {
            return None;
        }
        let prelude = &self.toks[pstart..self.pos];
        let mut prelude = prelude.iter().map(|t| &t.tok).filter(|t| !matches!(t, Token::Whitespace));
        let name = match (prelude.next(), prelude.next()) {
            (Some(Token::Ident(n)), None) => Some(n.clone()).filter(|n| n.starts_with("--") && n.len() > 2),
            _ => None,
        };
        let decls = self.parse_declaration_block();
        let name = name?;
        let mut syntax = None;
        let mut inherits = None;
        let mut initial = None; // E151-M6
        for d in &decls {
            match (d.name.as_str(), &d.value.components[..]) {
                ("syntax", [Component::Str(s)]) => syntax = Some(s.clone()),
                ("inherits", [Component::Keyword(k)]) => match k.to_ascii_lowercase().as_str() {
                    "true" => inherits = Some(true),
                    "false" => inherits = Some(false),
                    _ => {}
                },
                ("initial-value", _) => initial = Some(d.value.raw.clone()),
                _ => {}
            }
        }
        // (E228-M1: the crate for styles looks whether the syntax takes the value.)
        Some(PropertyRule {
            name,
            syntax: syntax?,
            inherits: inherits?,
            initial,
        })
    }

    /// E227-M4: parse `@position-try --name { … }`. Cursor on it.
    fn parse_position_try(&mut self) -> Option<PositionTryRule> {
        self.bump();
        let start = self.pos;
        while !matches!(self.peek(), Token::LeftBrace | Token::Eof) {
            self.bump();
        }
        if matches!(self.peek(), Token::Eof) {
            return None;
        }
        let name = self.css[self.toks[start].start..self.toks[self.pos].start].trim().to_string();
        let mut declarations = self.parse_declaration_block();
        declarations.retain(|d| !d.important && crate::in_position_try(&d.name));
        let ok = name.len() > 2 && name.starts_with("--") && !name.contains(char::is_whitespace);
        ok.then_some(PositionTryRule { name, declarations })
    }

    // --- E42-M3: @counter-style capture ---

    /// Parse `@counter-style <name> { system; symbols; additive-symbols;
    /// prefix; suffix }`. Cursor on `@counter-style`. Dropped (None) on a
    /// missing name or block.
    fn parse_counter_style(&mut self) -> Option<CounterStyleRule> {
        self.bump(); // @counter-style
        let pstart = self.pos;
        while !matches!(self.peek(), Token::LeftBrace | Token::Eof) {
            self.bump();
        }
        if matches!(self.peek(), Token::Eof) {
            return None;
        }
        let name = self.css[self.toks[pstart].start..self.toks[self.pos].start]
            .trim()
            .to_ascii_lowercase();
        let decls = self.parse_declaration_block();
        if name.is_empty() {
            return None;
        }
        let mut system = "symbolic".to_string();
        let mut symbols = Vec::new();
        let mut additive_symbols = Vec::new();
        let mut prefix = String::new();
        let mut suffix = None;
        for d in &decls {
            match d.name.as_str() {
                "system" => system = d.value.raw.trim().to_ascii_lowercase(),
                "symbols" => symbols = symbol_list(&d.value.components),
                "additive-symbols" => {
                    additive_symbols = additive_symbol_list(&d.value.components)
                }
                "prefix" => prefix = first_string(&d.value.components),
                "suffix" => suffix = Some(first_string(&d.value.components)),
                _ => {}
            }
        }
        // E108-M7: one without the symbols its system needs defines nothing.
        let (need, have) = match system.split_whitespace().next() {
            Some("additive") => (1, additive_symbols.len()),
            Some("alphabetic" | "numeric") => (2, symbols.len()),
            Some("extends") => (0, 0),
            _ => (1, symbols.len()),
        };
        if have < need {
            return None;
        }
        Some(CounterStyleRule {
            name,
            system,
            symbols,
            additive_symbols,
            prefix,
            suffix,
        })
    }

    // --- E24-M2: @layer capture ---

    /// `@layer a, b;` puts the names in order, `@layer a { … }` puts its rules into
    /// `out` (cursor on the keyword). E151-M16: a name in a layer or with a dot is
    /// that of a layer in another, one without a name is its own.
    // shortcut: the layers of two sheets without a name at the same place are one.
    fn parse_layer(&mut self, at: &Place, out: &mut Vec<Nested>) {
        let unnamed = format!("({})", self.pos);
        self.bump(); // @layer
        let mut names: Vec<String> = Vec::new();
        let mut joins = false; // after a dot
        loop {
            self.skip_whitespace();
            match self.peek().clone() {
                Token::Eof => return,
                Token::Semicolon | Token::LeftBrace => break,
                Token::Ident(n) => {
                    self.bump();
                    match names.last_mut().filter(|_| joins) {
                        Some(outer) => *outer += &format!(".{n}"),
                        None => names.push(n),
                    }
                    joins = false;
                }
                Token::Comma => {
                    self.bump();
                }
                Token::Delim('.') => {
                    self.bump();
                    joins = true;
                }
                // Unexpected token → behave like a skipped at-rule.
                _ => return self.recover_at_rule_tail(),
            }
        }
        let inside = |n: String| match &at.layer {
            Some(outer) => format!("{outer}.{n}"),
            None => n,
        };
        let mut names: Vec<String> = names.into_iter().map(inside).collect();
        if matches!(self.peek(), Token::Semicolon) {
            self.bump();
            self.layers.extend(names.into_iter().map(|n| (n, at.gates.clone())));
            return;
        }
        if names.len() > 1 {
            return self.skip_block();
        }
        let name = names.pop().unwrap_or_else(|| inside(unnamed));
        self.layers.push((name.clone(), at.gates.clone()));
        self.parse_block(Place { layer: Some(name), ..at.clone() }, out);
    }

    // --- E17-M1: @keyframes capture ---

    /// Parse a `@keyframes` rule. The cursor is on the `@keyframes` keyword.
    /// Reads the animation name (an Ident, case preserved, or a quoted Str), then
    /// the `{ … }` body: a series of `<selector-list> { <declarations> }` keyframe
    /// blocks. A multi-selector block expands to one [`Keyframe`] per offset.
    /// Returns `None` (recovering) when there is no block before EOF.
    fn parse_keyframes(&mut self) -> Option<KeyframesRule> {
        self.bump(); // @keyframes
        self.skip_whitespace();
        // Name: an Ident (keep-case) or a quoted string (unquoted).
        let name = match self.peek().clone() {
            // E139-M6: not a reserved word.
            Token::Ident(n)
                if !["none", "default", "initial", "inherit", "unset", "revert", "revert-layer", "revert-rule"]
                    .contains(&&*n.to_ascii_lowercase()) =>
            {
                self.bump();
                n
            }
            Token::Str(s) => {
                self.bump();
                s
            }
            _ => {
                // No name → behave like a skipped at-rule.
                self.recover_at_rule_tail();
                return None;
            }
        };
        self.skip_whitespace();
        if !matches!(self.peek(), Token::LeftBrace) {
            self.recover_at_rule_tail();
            return None;
        }
        self.bump(); // `{`

        let mut keyframes = Vec::new();
        loop {
            self.skip_whitespace();
            match self.peek() {
                Token::Eof => break, // unbalanced at EOF → close.
                Token::RightBrace => {
                    self.bump();
                    break;
                }
                Token::Semicolon => {
                    self.bump();
                }
                _ => {
                    // Collect selector tokens up to the inner `{`.
                    let sel_start = self.pos;
                    loop {
                        match self.peek() {
                            Token::Eof | Token::RightBrace => break,
                            Token::LeftBrace => break,
                            _ => {
                                self.bump();
                            }
                        }
                    }
                    if !matches!(self.peek(), Token::LeftBrace) {
                        // Malformed keyframe block (no body) → stop.
                        break;
                    }
                    let offsets = self.parse_keyframe_selectors(sel_start, self.pos);
                    let decls = self.parse_declaration_block(); // past `}`
                    for off in offsets {
                        keyframes.push(Keyframe {
                            offset: off,
                            declarations: decls.clone(),
                        });
                    }
                }
            }
        }

        Some(KeyframesRule { name, keyframes })
    }

    /// Parse a keyframe selector list (the tokens `[start, end)` before the
    /// inner `{`) into normalized offsets in `0.0..=1.0`. Splits on `Comma`;
    /// `Percentage(p)`→`p/100`, `from`→0, `to`→1; clamps to `[0,1]`; garbage
    /// segments are dropped.
    fn parse_keyframe_selectors(&self, start: usize, end: usize) -> Vec<f32> {
        let mut out = Vec::new();
        for (lo, hi) in self.split_top_level_commas(start, end) {
            // The first significant token in the segment.
            let tok = (lo..hi)
                .map(|k| &self.toks[k].tok)
                .find(|t| !matches!(t, Token::Whitespace));
            let off = match tok {
                Some(Token::Percentage(p)) => *p / 100.0,
                Some(Token::Number(n)) if *n == 0.0 => 0.0,
                Some(Token::Ident(id)) if id.eq_ignore_ascii_case("from") => 0.0,
                Some(Token::Ident(id)) if id.eq_ignore_ascii_case("to") => 1.0,
                _ => continue, // garbage → drop.
            };
            out.push(off.clamp(0.0, 1.0));
        }
        out
    }

    // --- §4.2 qualified rule ---

    /// A rule `at` what is around it: with those nested in it, and into `out` the
    /// blocks of the at-rules in it.
    fn parse_qualified_rule(&mut self, at: &Place, out: &mut Vec<Nested>) -> Vec<Rule> {
        // Collect prelude token indices up to the first top-level `{`.
        let prelude_start = self.pos;
        let mut brace_depth = 0; // for stray parens/brackets in prelude
        loop {
            match self.peek() {
                Token::Eof => {
                    // malformed trailing rule with no block → discard.
                    return Vec::new();
                }
                Token::LeftBrace if brace_depth == 0 => break,
                // `Function(name)` consumed its own `(`, so it opens a paren too.
                Token::LeftParen | Token::LeftBracket | Token::Function(_) => {
                    brace_depth += 1;
                    self.bump();
                }
                Token::RightParen | Token::RightBracket => {
                    if brace_depth > 0 {
                        brace_depth -= 1;
                    }
                    self.bump();
                }
                _ => {
                    self.bump();
                }
            }
        }
        let prelude_end = self.pos; // index of the `{`

        // Parse the block: declarations + nested rules (E28-M1) + nested @media
        // (E28-M3).
        let mut block = self.parse_nested_block();

        let text = &self.css[self.toks[prelude_start].start..self.toks[prelude_end].start];
        // shortcut: no namespaces in a `@scope`, as in nested rules; keep them when a page
        // has both.
        let list = match &at.scope {
            Some(_) => parse_selectors_str(&scoped_selector(text)),
            None => self.parse_selector_list(prelude_start, prelude_end),
        };
        let Some(selectors) = list
            .filter(|s| !s.is_empty())
            .map(|list| self.subjects_in_default_namespace(list))
        else {
            let declarations = match block.first() {
                Some(Item::Declarations(list)) => &list[..],
                _ => &[],
            };
            return hidden_scrollbar_rule(text, declarations).into_iter().collect();
        };

        let mut rules = Vec::new();
        if let [] | [Item::Declarations(_)] = &block[..] {
            // Fast path: no nesting.
            let declarations = match block.pop() {
                Some(Item::Declarations(list)) => list,
                _ => Vec::new(),
            };
            rules.push(at.rule_of(selectors, declarations));
        } else {
            let parent_text = match &at.scope {
                Some(_) => scoped_selector(text),
                None => text.trim().to_string(),
            };
            let first = out.len();
            flatten(&parent_text, &selectors, block, at, &mut rules, out, &self.owner);
            // (The caller has those it is given before those in `out`.)
            if out.len() > first {
                out.extend(at.block(&mut rules));
            }
            for n in &out[first..] {
                if let Nested::Layer(b) = n {
                    self.layers.push((b.name.clone(), b.gates.clone()));
                }
            }
        }
        rules
    }

    // --- §4.3 selector list ---

    /// Parse tokens in `[start, end)` (the prelude) as a comma-separated
    /// selector list. `None` if any selector is invalid (per spec: one bad
    /// selector invalidates the whole list).
    fn parse_selector_list(&self, start: usize, end: usize) -> Option<Vec<Selector>> {
        // Split on TOP-LEVEL commas only — a comma nested inside `(...)`/`[...]`
        // (e.g. `:is(a, b)` / `[x="a,b"]`) is NOT a list separator (E16-M1).
        let mut selectors = Vec::new();
        for (seg_lo, seg_hi) in self.split_top_level_commas(start, end) {
            let sel = self.parse_complex_selector(seg_lo, seg_hi)?;
            selectors.push(sel);
        }
        if selectors.is_empty() {
            None
        } else {
            Some(selectors)
        }
    }

    fn parse_complex_selector(&self, start: usize, end: usize) -> Option<Selector> {
        // Trim leading/trailing whitespace so they don't become dangling
        // descendant combinators.
        let mut start = start;
        let mut end = end;
        while start < end && matches!(self.toks[start].tok, Token::Whitespace) {
            start += 1;
        }
        while end > start && matches!(self.toks[end - 1].tok, Token::Whitespace) {
            end -= 1;
        }

        let mut b = SelectorBuilder::new();
        let mut i = start;
        while i < end {
            if let Some((ns, len)) = self.namespace_prefix(i, end) {
                match ns {
                    Some(ns) => b.set_namespace(ns),
                    None => b.invalidate(),
                }
                i += len;
            }
            match &self.toks[i].tok {
                Token::Whitespace => b.push_combinator(Combinator::Descendant),
                Token::Ident(name) => b.set_tag(name.to_ascii_lowercase()),
                // E121-M3: an ID is an identifier (not `#6x`, `#-1x`; `#\36x`
                // is one), as its source text starts.
                Token::Hash(_)
                    if !ident_start(&self.css[self.toks[i].start + 1..self.toks[i].end]) =>
                {
                    b.invalidate()
                }
                Token::Hash(text) => b.push_id(text.clone()),
                Token::Delim('*') => b.set_universal(),
                Token::Delim('>') => b.push_combinator(Combinator::Child),
                Token::Delim('+') => b.push_combinator(Combinator::NextSibling),
                Token::Delim('~') => b.push_combinator(Combinator::SubsequentSibling),
                // E62-M3: the nesting selector `&`. Inside a `@scope` block it
                // refers to the scope root, which we model the same way as
                // `:scope` (`PseudoClass::Scope`); the cascade resolves it to the
                // current scope root. Outside `@scope` it matches the document
                // root (same as `:scope`), which is the closest non-nesting
                // approximation we support.
                // E231-M6: (without a specificity)
                Token::Delim('&') => b.push_pseudo(PseudoClass::Where(parse_selectors_str(":scope").expect("valid"))),
                Token::Delim('.') => {
                    // `.` then ident → class
                    if let Some(Token::Ident(name)) = self.toks.get(i + 1).map(|s| &s.tok) {
                        b.push_class(name.clone());
                        i += 1;
                    } else {
                        b.invalidate();
                    }
                }
                Token::LeftBracket => {
                    // Find the matching `]` (no nesting inside attr selectors).
                    let close = self.find_bracket_close(i, end);
                    match close.and_then(|c| self.parse_attr(i + 1, c)) {
                        Some(attr) => b.push_attr(attr),
                        None => b.invalidate(),
                    }
                    // Advance past `]` (or to `end` if unterminated).
                    i = close.unwrap_or(end);
                }
                Token::Colon
                    if matches!(self.toks.get(i + 1).map(|s| &s.tok), Some(Token::Colon)) =>
                {
                    // `::name` — modern pseudo-element (two adjacent colons).
                    match self.toks.get(i + 2).map(|s| &s.tok) {
                        Some(Token::Ident(name)) => {
                            match pseudo_element(name) {
                                Some(pe) => b.set_pseudo_element(pe),
                                // E35-M3: ::first-letter now supported.
                                // E115-M3: ::first-line too. Unknown → drop.
                                None => b.invalidate(),
                            }
                            i += 2; // consume the 2nd colon + the ident
                        }
                        // E33-M3: functional `::slotted(<compound-selector-list>)`.
                        Some(Token::Function(name)) if name.eq_ignore_ascii_case("slotted") => {
                            let close = self.find_paren_close(i + 2, end);
                            match close {
                                Some(c) => {
                                    match self.parse_compound_selector(i + 3, c) {
                                        Some(list) => {
                                            b.set_pseudo_element(PseudoElement::Slotted(list, None))
                                        }
                                        None => b.invalidate(),
                                    }
                                    i = c; // jump to the `)` (loop `i += 1` consumes it)
                                }
                                None => b.invalidate(),
                            }
                        }
                        // E229-M1: `::part(<ident>+)`.
                        Some(Token::Function(name)) if name.eq_ignore_ascii_case("part") => {
                            let close = self.find_paren_close(i + 2, end);
                            let inner = close.map_or(&[][..], |c| &self.toks[i + 3..c]);
                            let words = inner.iter().filter(|s| !matches!(s.tok, Token::Whitespace));
                            let names = words.map(|s| match &s.tok {
                                Token::Ident(name) => Some(name.clone()),
                                _ => None,
                            });
                            match names.collect::<Option<Vec<_>>>().filter(|n| !n.is_empty()) {
                                Some(names) => b.set_part(names),
                                None => b.invalidate(),
                            }
                            i = close.unwrap_or(end);
                        }
                        // E222-M2: `::highlight(name)`.
                        Some(Token::Function(name)) if name.eq_ignore_ascii_case("highlight") => {
                            let close = self.find_paren_close(i + 2, end);
                            let inner = close.map_or(&[][..], |c| &self.toks[i + 3..c]);
                            let mut inner = inner.iter().map(|s| &s.tok).filter(|t| !matches!(t, Token::Whitespace));
                            match (inner.next(), inner.next()) {
                                (Some(Token::Ident(name)), None) => {
                                    b.set_pseudo_element(PseudoElement::Highlight(name.clone()))
                                }
                                _ => b.invalidate(),
                            }
                            i = close.unwrap_or(end);
                        }
                        // E234-M1: `::view-transition-group([* | <ident>][.<ident>]*)`.
                        Some(Token::Function(name)) if transition_tag(name).is_some() => {
                            let close = self.find_paren_close(i + 2, end);
                            let inner = close.map_or(&[][..], |c| &self.toks[i + 3..c]);
                            let inner: Vec<&Token> = inner.iter().map(|s| &s.tok).collect();
                            match transition_args(&inner) {
                                Some((name_, classes)) => b.set_pseudo_element(PseudoElement::Transition(Box::new(TransitionPseudo {
                                    tag: transition_tag(name).expect("checked above"),
                                    name: name_,
                                    classes,
                                    only_child: false,
                                }))),
                                None => b.invalidate(),
                            }
                            i = close.unwrap_or(end);
                        }
                        // `::` then non-ident, or other functional `::foo()` → invalid.
                        _ => b.invalidate(),
                    }
                }
                Token::Colon => {
                    match self.toks.get(i + 1).map(|s| &s.tok) {
                        Some(Token::Ident(name)) => {
                            // Legacy single-colon pseudo-element `:before`/`:after`.
                            match pseudo_element(name).filter(|pe| !matches!(pe, PseudoElement::Unshown | PseudoElement::Transition(_))) {
                                Some(pe) => b.set_pseudo_element(pe),
                                None if name.eq_ignore_ascii_case("host-context") => b.invalidate(),
                                None => b.push_pseudo(bare_pseudo(name)),
                            }
                            i += 1;
                        }
                        Some(Token::Function(name)) => {
                            let fname = name.clone();
                            let close = self.find_paren_close(i + 1, end);
                            match close {
                                Some(c) => {
                                    match self.parse_functional_pseudo(&fname, i + 2, c) {
                                        Some(p) => b.push_pseudo(p),
                                        None => b.invalidate(),
                                    }
                                    i = c;
                                }
                                None => b.invalidate(),
                            }
                        }
                        // `::…` pseudo-element, or `:` at end → invalidate.
                        _ => b.invalidate(),
                    }
                }
                // Anything else → invalid.
                _ => b.invalidate(),
            }
            i += 1;
        }
        let mut sel = b.finish()?;
        // E136-M3: the default namespace is implied but for a subject without
        // a type selector: what depends on where the selector is (Selectors 4
        // §4.2, `:is()`).
        if let Some(ns) = self.namespaces.get("") {
            let subject = sel.parts.len() - 1;
            for (i, part) in sel.parts.iter_mut().enumerate() {
                if let SelectorPart::Compound(c) = part {
                    if i != subject || c.tag.is_some() || c.universal {
                        c.ns.get_or_insert_with(|| ns.clone());
                    }
                }
            }
        }
        Some(sel)
    }

    /// E136-M3: a style rule's own subjects have the default namespace, too.
    // shortcut: so should those in `:has()`, `:nth-child(… of S)` and
    // `::slotted()`; when a page limits one.
    fn subjects_in_default_namespace(&self, mut list: Vec<Selector>) -> Vec<Selector> {
        if let Some(ns) = self.namespaces.get("") {
            for sel in &mut list {
                if let Some(SelectorPart::Compound(c)) = sel.parts.last_mut() {
                    c.ns.get_or_insert_with(|| ns.clone());
                }
            }
        }
        list
    }

    /// E136-M3: the `ns|`, `*|` or `|` before a type selector at `i` (CSS
    /// Namespaces 3 §4), and how many tokens it is: the namespace's name, "*"
    /// for any; `None` when the prefix is not declared.
    fn namespace_prefix(&self, i: usize, end: usize) -> Option<(Option<String>, usize)> {
        let tok = |k: usize| self.toks[..end].get(k).map(|s| &s.tok);
        let (ns, len) = match (tok(i)?, tok(i + 1)?) {
            (Token::Delim('|'), _) => (Some(String::new()), 1),
            (Token::Delim('*'), Token::Delim('|')) => (Some("*".to_string()), 2),
            (Token::Ident(p), Token::Delim('|')) => (self.namespaces.get(p).cloned(), 2),
            _ => return None,
        };
        matches!(tok(i + len), Some(Token::Ident(_) | Token::Delim('*'))).then_some((ns, len))
    }

    /// E136-M3: `@namespace <prefix>? [ <string> | <url> ] ;`, which counts only
    /// before the style rules (`valid`).
    fn parse_namespace(&mut self, valid: bool) {
        self.bump(); // @namespace
        self.skip_whitespace();
        let prefix = match self.peek().clone() {
            Token::Ident(p) => {
                self.bump();
                self.skip_whitespace();
                p
            }
            _ => String::new(),
        };
        let name = self.url_or_string();
        self.skip_whitespace();
        if let (Some(name), true, Token::Semicolon | Token::Eof) = (name, valid, self.peek()) {
            self.namespaces.insert(prefix, name);
        }
        self.recover_at_rule_tail();
    }

    /// A `<string>` or `url(…)` at the cursor, consumed.
    fn url_or_string(&mut self) -> Option<String> {
        match self.peek().clone() {
            Token::Str(s) => {
                self.bump();
                Some(s)
            }
            Token::Function(f) if f.eq_ignore_ascii_case("url") => {
                let start = self.toks[self.pos].end;
                self.bump();
                let end = self.skip_to_close_paren()?;
                Some(strip_quotes(&self.css[start..end]))
            }
            _ => None,
        }
    }

    /// Index of the `]` matching the `[` at `open`, searching within `[.., end)`.
    /// Attribute selectors don't nest, so the first `]` wins. `None` if missing.
    fn find_bracket_close(&self, open: usize, end: usize) -> Option<usize> {
        let mut j = open + 1;
        while j < end {
            if matches!(self.toks[j].tok, Token::RightBracket) {
                return Some(j);
            }
            j += 1;
        }
        None
    }

    /// Index of the `)` matching the `Function(`/`LeftParen` at `open`,
    /// balanced, within `[.., end)`. `None` if missing.
    fn find_paren_close(&self, open: usize, end: usize) -> Option<usize> {
        let mut depth = 1;
        let mut j = open + 1;
        while j < end {
            match &self.toks[j].tok {
                Token::LeftParen | Token::Function(_) => depth += 1,
                Token::RightParen => {
                    depth -= 1;
                    if depth == 0 {
                        return Some(j);
                    }
                }
                _ => {}
            }
            j += 1;
        }
        None
    }

    /// Parse an attribute selector body — the tokens strictly between `[` and
    /// `]`, i.e. `[lo, hi)`. Returns `None` on any malformed input.
    fn parse_attr(&self, lo: usize, hi: usize) -> Option<AttrSelector> {
        // E231-M1: its namespace.
        let lo = (lo..hi).find(|&k| self.toks[k].tok != Token::Whitespace)?;
        let (ns, len) = match self.namespace_prefix(lo, hi) {
            Some((ns, len)) => (Some(ns?).filter(|ns| !ns.is_empty()), len),
            None => (None, 0),
        };
        // Significant (non-whitespace) tokens in order.
        let toks: Vec<&Token> = (lo + len..hi)
            .map(|k| &self.toks[k].tok)
            .filter(|t| !matches!(t, Token::Whitespace))
            .collect();
        let mut it = toks.iter().copied();

        // name
        let (name, cased) = match it.next() {
            Some(Token::Ident(n)) => (n.to_ascii_lowercase(), n.bytes().any(|b| b.is_ascii_uppercase()).then(|| n.clone())),
            _ => return None,
        };

        // optional operator
        let op_tok = it.next();
        let Some(op_first) = op_tok else {
            // `[name]` → Exists.
            return Some(AttrSelector {
                ns,
                name,
                cased,
                op: AttrOp::Exists,
                value: None,
                case_insensitive: false,
            });
        };

        let op = match op_first {
            Token::Delim('=') => AttrOp::Equals,
            Token::Delim(c @ ('~' | '|' | '^' | '$' | '*')) => {
                // must be followed immediately by `=`.
                if !matches!(it.next(), Some(Token::Delim('='))) {
                    return None;
                }
                match c {
                    '~' => AttrOp::Includes,
                    '|' => AttrOp::DashMatch,
                    '^' => AttrOp::Prefix,
                    '$' => AttrOp::Suffix,
                    '*' => AttrOp::Substring,
                    _ => unreachable!(),
                }
            }
            _ => return None,
        };

        // value: Str or Ident.
        let value = match it.next() {
            Some(Token::Str(s)) => s.clone(),
            Some(Token::Ident(s)) => s.clone(),
            _ => return None,
        };

        // optional case flag: `i`/`I` (insensitive) or `s`/`S` (sensitive,
        // E29-M2); nothing else allowed after.
        let case_insensitive = match it.next() {
            None => false,
            Some(Token::Ident(f)) if f.eq_ignore_ascii_case("i") => {
                if it.next().is_some() {
                    return None;
                }
                true
            }
            Some(Token::Ident(f)) if f.eq_ignore_ascii_case("s") => {
                if it.next().is_some() {
                    return None;
                }
                false
            }
            _ => return None,
        };

        Some(AttrSelector {
            ns,
            name,
            cased,
            op,
            value: Some(value),
            case_insensitive,
        })
    }

    /// Index of a top-level `of` ident token in `[lo, hi)` (E29-M2), or `None`.
    fn find_of(&self, lo: usize, hi: usize) -> Option<usize> {
        let mut depth = 0i32;
        for i in lo..hi {
            match &self.toks[i].tok {
                Token::LeftParen | Token::LeftBracket | Token::Function(_) => depth += 1,
                Token::RightParen | Token::RightBracket => depth -= 1,
                Token::Ident(s) if depth == 0 && s.eq_ignore_ascii_case("of") => return Some(i),
                _ => {}
            }
        }
        None
    }

    /// Parse a functional pseudo-class `name(args)`; `args` are tokens
    /// `[lo, hi)` strictly inside the parens. `None` → invalidate the selector.
    fn parse_functional_pseudo(&self, name: &str, lo: usize, hi: usize) -> Option<PseudoClass> {
        if name.eq_ignore_ascii_case("nth-child") {
            if let Some(ofp) = self.find_of(lo, hi) {
                let nth = self.parse_nth(lo, ofp)?;
                Some(PseudoClass::NthChildOf {
                    nth,
                    of: self.parse_forgiving_selector_list(ofp + 1, hi),
                    from_end: false,
                })
            } else {
                self.parse_nth(lo, hi).map(PseudoClass::NthChild)
            }
        } else if name.eq_ignore_ascii_case("nth-of-type") {
            self.parse_nth(lo, hi).map(PseudoClass::NthOfType)
        } else if name.eq_ignore_ascii_case("nth-last-child") {
            if let Some(ofp) = self.find_of(lo, hi) {
                let nth = self.parse_nth(lo, ofp)?;
                Some(PseudoClass::NthChildOf {
                    nth,
                    of: self.parse_forgiving_selector_list(ofp + 1, hi),
                    from_end: true,
                })
            } else {
                self.parse_nth(lo, hi).map(PseudoClass::NthLastChild)
            }
        } else if name.eq_ignore_ascii_case("nth-last-of-type") {
            self.parse_nth(lo, hi).map(PseudoClass::NthLastOfType)
        } else if name.eq_ignore_ascii_case("not") {
            self.parse_not(lo, hi)
        } else if name.eq_ignore_ascii_case("is") {
            Some(PseudoClass::Is(self.parse_forgiving_selector_list(lo, hi)))
        } else if name.eq_ignore_ascii_case("where") {
            Some(PseudoClass::Where(
                self.parse_forgiving_selector_list(lo, hi),
            ))
        } else if name.eq_ignore_ascii_case("has") {
            // E163-M1: not one in another (Selectors 4 §4.5).
            if self.in_has.replace(true) {
                return None;
            }
            let list = self.parse_relative_selector_list(lo, hi);
            self.in_has.set(false);
            list.map(PseudoClass::Has)
        } else if name.eq_ignore_ascii_case("host") {
            // E33-M3: `:host(<compound-selector>)`.
            self.parse_compound_selector(lo, hi).map(|c| PseudoClass::Host(Some(c)))
        } else if name.eq_ignore_ascii_case("host-context") {
            // E229-M2
            HOST_CONTEXT_SEEN.set(true);
            self.parse_compound_selector(lo, hi).map(PseudoClass::HostContext)
        } else if name.eq_ignore_ascii_case("lang") {
            // E29-M3: a single language ident (e.g. `en`).
            let sig: Vec<&Token> = self.toks[lo..hi]
                .iter()
                .map(|s| &s.tok)
                .filter(|t| !matches!(t, Token::Whitespace))
                .collect();
            match sig.as_slice() {
                [Token::Ident(s)] => Some(PseudoClass::Lang(s.to_ascii_lowercase())),
                _ => None,
            }
        } else if name.eq_ignore_ascii_case("dir") {
            // E108-M5: exactly one ident.
            match self.toks[lo..hi].iter().map(|s| &s.tok).filter(|t| !matches!(t, Token::Whitespace)).collect::<Vec<_>>().as_slice() {
                [Token::Ident(s)] => Some(PseudoClass::Dir(s.to_ascii_lowercase())),
                _ => None,
            }
        } else if name.eq_ignore_ascii_case("active-view-transition-type") {
            // E234-M1: `<custom-ident>#`
            let one = |(lo, hi): (usize, usize)| {
                let mut words = self.toks[lo..hi].iter().map(|s| &s.tok).filter(|t| !matches!(t, Token::Whitespace));
                match (words.next(), words.next()) {
                    (Some(Token::Ident(s)), None) if !css_wide(s) => Some(s.clone()),
                    _ => None,
                }
            };
            let types = self.split_top_level_commas(lo, hi).into_iter().map(one).collect::<Option<Vec<_>>>();
            types.filter(|t| !t.is_empty()).map(|t| PseudoClass::ActiveViewTransition(Some(t)))
        } else if name.eq_ignore_ascii_case("state") {
            // E154-M3
            match self.toks[lo..hi].iter().map(|s| &s.tok).filter(|t| !matches!(t, Token::Whitespace)).collect::<Vec<_>>().as_slice() {
                [Token::Ident(s)] => Some(PseudoClass::State(s.clone())),
                _ => None,
            }
        } else {
            // any other unknown functional pseudo → invalidate.
            None
        }
    }

    /// Split the token range `[lo, hi)` on TOP-LEVEL commas (parens/functions
    /// raise the depth so nested `,` inside e.g. `:not(a, b)` don't split here),
    /// parse each segment as a complex selector, and DROP segments that fail to
    /// parse (forgiving selector list, E16-M1), E151-M10: or that have a
    /// pseudo-element. Used by `:is()`/`:where()`.
    fn parse_forgiving_selector_list(&self, lo: usize, hi: usize) -> Vec<Selector> {
        let mut out = Vec::new();
        for (seg_lo, seg_hi) in self.split_top_level_commas(lo, hi) {
            let sel = self.parse_complex_selector(seg_lo, seg_hi);
            out.extend(sel.filter(|s| s.pseudo_element().is_none()));
        }
        out
    }

    /// E136-M2: the one compound selector `:host()` and `::slotted()` take.
    fn parse_compound_selector(&self, lo: usize, hi: usize) -> Option<Vec<Selector>> {
        self.parse_complex_selector(lo, hi).filter(|s| s.parts.len() == 1).map(|s| vec![s])
    }

    /// Parse a `:has()` relative-selector list from `[lo, hi)`: same top-level
    /// comma split, each segment a [`RelativeSelector`] (optional leading
    /// combinator + complex selector). `None`: one is invalid.
    fn parse_relative_selector_list(&self, lo: usize, hi: usize) -> Option<Vec<RelativeSelector>> {
        let list = self.split_top_level_commas(lo, hi);
        list.into_iter().map(|(lo, hi)| self.parse_relative(lo, hi)).collect()
    }

    /// Parse one relative selector: skip leading whitespace, read an optional
    /// leading combinator (`>`/`+`/`~`, else Descendant), then parse the rest as
    /// a complex selector. `None` if the complex selector is invalid.
    fn parse_relative(&self, lo: usize, hi: usize) -> Option<RelativeSelector> {
        let mut i = lo;
        while i < hi && matches!(self.toks[i].tok, Token::Whitespace) {
            i += 1;
        }
        let combinator = match self.toks.get(i).map(|s| &s.tok) {
            Some(Token::Delim('>')) => {
                i += 1;
                Combinator::Child
            }
            Some(Token::Delim('+')) => {
                i += 1;
                Combinator::NextSibling
            }
            Some(Token::Delim('~')) => {
                i += 1;
                Combinator::SubsequentSibling
            }
            _ => Combinator::Descendant,
        };
        let selector = self.parse_complex_selector(i, hi)?;
        if selector.pseudo_element().is_some() {
            return None;
        }
        Some(RelativeSelector {
            combinator,
            selector,
        })
    }

    /// Yield `(start, end)` token sub-ranges of `[lo, hi)` split on TOP-LEVEL
    /// commas. Paren/bracket/function depth is tracked so commas nested inside
    /// `(...)`/`[...]` don't split (E16-M1).
    fn split_top_level_commas(&self, lo: usize, hi: usize) -> Vec<(usize, usize)> {
        let mut out = Vec::new();
        let mut depth = 0i32;
        let mut seg_start = lo;
        let mut i = lo;
        while i < hi {
            match &self.toks[i].tok {
                Token::LeftParen | Token::Function(_) | Token::LeftBracket => depth += 1,
                // Defensive saturating decrement (unbalanced input never panics).
                Token::RightParen | Token::RightBracket => depth = depth.saturating_sub(1),
                Token::Comma if depth == 0 => {
                    out.push((seg_start, i));
                    seg_start = i + 1;
                }
                _ => {}
            }
            i += 1;
        }
        out.push((seg_start, hi));
        out
    }

    /// Parse an `An+B` micro-grammar from the token range `[lo, hi)`.
    fn parse_nth(&self, lo: usize, hi: usize) -> Option<Nth> {
        let toks: Vec<&Token> = (lo..hi)
            .map(|k| &self.toks[k].tok)
            .filter(|t| !matches!(t, Token::Whitespace))
            .collect();

        // keyword forms
        if toks.len() == 1 {
            if let Token::Ident(id) = toks[0] {
                if id.eq_ignore_ascii_case("odd") {
                    return Some(Nth { a: 2, b: 1 });
                }
                if id.eq_ignore_ascii_case("even") {
                    return Some(Nth { a: 2, b: 0 });
                }
                if id.eq_ignore_ascii_case("n") {
                    return Some(Nth { a: 1, b: 0 });
                }
                if id.eq_ignore_ascii_case("-n") {
                    return Some(Nth { a: -1, b: 0 });
                }
            }
            // plain integer `<int>` → {0, int}
            if let Token::Number(n) = toks[0] {
                let b = int_of(*n)?;
                return Some(Nth { a: 0, b });
            }
        }

        // Forms with an `n` term. The first token carries `a` (and, because of
        // the tokenizer's ident/dimension rules, sometimes the whole `±b` tail
        // is glued onto it). Tokenization realities:
        //   `n`      → Ident("n")
        //   `-n`     → Ident("-n")
        //   `2n`     → Dimension{2,"n"}
        //   `2n+1`   → Dimension{2,"n"}, Number(1)   (`+1` is a signed number)
        //   `2n-1`   → Dimension{2,"n-1"}            (`-1` glues onto the unit)
        //   `-n+2`   → Ident("-n"), Number(2)
        //   `-n-1`   → Ident("-n-1")
        // So: extract `a` and an optional inline `b` from the first token, then
        // an optional trailing `±<int>` from the remaining tokens.
        let (a, inline_b, rest) = match toks.first()? {
            Token::Ident(id) => {
                let (a, b) = parse_n_ident(id)?;
                (a, b, &toks[1..])
            }
            Token::Dimension { value, unit } => {
                let a = int_of(*value)?;
                let b = parse_n_unit(unit)?;
                (a, b, &toks[1..])
            }
            _ => return None,
        };

        let tail_b = match rest {
            [] => 0,
            // `<a>n+<b>`: trailing `+1` lexes as a signed Number.
            [Token::Number(n)] => int_of(*n)?,
            // whitespace-separated `<a>n + <b>` → Delim sign + magnitude.
            [Token::Delim(sign @ ('+' | '-')), Token::Number(n)] => {
                let mag = int_of(*n)?;
                if *sign == '-' {
                    -mag
                } else {
                    mag
                }
            }
            // whitespace-separated `<a>n - <b>`: a lone `-`/`+` between spaces
            // lexes as Ident, not Delim.
            [Token::Ident(sign), Token::Number(n)] if sign == "-" || sign == "+" => {
                let mag = int_of(*n)?;
                if sign == "-" {
                    -mag
                } else {
                    mag
                }
            }
            _ => return None,
        };

        // `inline_b` (glued onto the first token) and a separate tail can't both
        // be present (`2n-1` glues, `2n+1` separates) — guard anyway.
        if inline_b != 0 && tail_b != 0 {
            return None;
        }
        Some(Nth {
            a,
            b: inline_b + tail_b,
        })
    }

    /// E136-M1: the `:not()` argument, a list of complex selectors (Selectors 4
    /// §4.3). `None` when one is invalid, unknown or has a pseudo-element.
    fn parse_not(&self, lo: usize, hi: usize) -> Option<PseudoClass> {
        let list = self.parse_selector_list(lo, hi)?;
        let bad = |p: &SelectorPart| {
            matches!(p, SelectorPart::Compound(c)
                if c.pseudo_element.is_some() || c.pseudos.contains(&PseudoClass::NeverMatch))
        };
        (!list.iter().flat_map(|s| &s.parts).any(bad)).then_some(PseudoClass::Not(list))
    }

    // --- §4.5 declaration block ---

    /// Whether the upcoming tokens form a nested qualified rule (E28): a
    /// top-level `{` arrives before any top-level `;` or `}`. (A declaration
    /// value never contains a top-level `{`.)
    fn next_is_nested_rule(&self) -> bool {
        let mut depth = 0i32;
        let mut j = self.pos;
        while j < self.toks.len() {
            match self.toks[j].tok {
                Token::Semicolon | Token::RightBrace if depth == 0 => return false,
                Token::LeftBrace if depth == 0 => return true,
                Token::LeftParen | Token::LeftBracket | Token::Function(_) => depth += 1,
                Token::RightParen | Token::RightBracket => {
                    if depth > 0 {
                        depth -= 1;
                    }
                }
                Token::Eof => return false,
                _ => {}
            }
            j += 1;
        }
        false
    }

    /// Cursor must be on `{`. Parses the block as declarations + nested rules
    /// (E28-M1) + nested `@media` blocks (E28-M3), leaving the cursor just after
    /// the matching `}`.
    fn parse_nested_block(&mut self) -> Vec<Item> {
        self.bump(); // `{`
        let mut block = Vec::new();
        loop {
            self.skip_whitespace();
            match self.peek() {
                Token::Eof => break,
                Token::RightBrace => {
                    self.bump();
                    break;
                }
                Token::Semicolon => {
                    self.bump();
                }
                // E28-M3: a nested `@media` block. E151-M21: or another conditional one.
                Token::AtKeyword(name)
                    if ["media", "supports", "container", "scope", "layer"]
                        .iter()
                        .any(|n| name.eq_ignore_ascii_case(n)) =>
                {
                    if let Some(around) = self.parse_around() {
                        let inner = self.parse_nested_block();
                        block.push(Item::At(around, inner));
                    }
                }
                // Other nested at-rules are skipped (deferred).
                Token::AtKeyword(_) => self.skip_at_rule(),
                _ if self.next_is_nested_rule() => {
                    let pstart = self.pos;
                    while !matches!(self.peek(), Token::LeftBrace | Token::Eof) {
                        self.bump();
                    }
                    if matches!(self.peek(), Token::Eof) {
                        break;
                    }
                    let prelude = self.css[self.toks[pstart].start..self.toks[self.pos].start]
                        .trim()
                        .to_string();
                    // E121-M3: a rule with no selector is invalid.
                    let inner = self.parse_nested_block(); // consumes `{ … }`
                    if !prelude.is_empty() {
                        block.push(Item::Rule(prelude, inner));
                    }
                }
                _ => {
                    let Some(d) = self.parse_declaration() else { continue };
                    match block.last_mut() {
                        Some(Item::Declarations(list)) => list.push(d),
                        _ => block.push(Item::Declarations(vec![d])),
                    }
                }
            }
        }
        block
    }

    /// Cursor must be on `{`. Parses the `;`-separated declaration list and
    /// leaves the cursor just after the matching `}`.
    fn parse_declaration_block(&mut self) -> Vec<Declaration> {
        self.bump(); // `{`
        let mut decls = Vec::new();
        loop {
            self.skip_whitespace();
            match self.peek() {
                Token::Eof => return decls, // unbalanced at EOF → close.
                Token::RightBrace => {
                    self.bump();
                    return decls;
                }
                Token::Semicolon => {
                    self.bump();
                }
                _ => {
                    if let Some(d) = self.parse_declaration() {
                        decls.push(d);
                    }
                }
            }
        }
    }

    /// Parse one declaration. On any error, consumes up to (not past) the next
    /// top-level `;`/`}` and returns `None`.
    fn parse_declaration(&mut self) -> Option<Declaration> {
        // 1. name. Custom properties (`--name`) are case-sensitive; everything
        // else is lowercased.
        // E148-M1: Compatibility §3.2: just the old name takes a number.
        let unitless =
            matches!(self.peek(), Token::Ident(n) if n.eq_ignore_ascii_case("-webkit-perspective"));
        let name = match self.peek() {
            Token::Ident(n) => property_name(n),
            _ => {
                self.recover_declaration();
                return None;
            }
        };
        self.bump();
        self.skip_whitespace();

        // 2. colon
        if !matches!(self.peek(), Token::Colon) {
            self.recover_declaration();
            return None;
        }
        self.bump();
        self.skip_whitespace();

        // 3. value tokens up to top-level `;`/`}` (balanced parens defensive).
        // E121-M3: component values, so a `;` or `}` inside a block is not
        // the end.
        let val_start = self.pos;
        while !matches!(self.peek(), Token::Eof | Token::RightBrace | Token::Semicolon) {
            self.consume_component();
        }
        let val_end = self.pos;

        let (mut value, important) = self.build_value(val_start, val_end, has_colors(&name));
        if let ([Component::Number(v)], true) = (value.components.as_slice(), unitless) {
            value.components = vec![Component::Dimension { value: *v, unit: "px".into() }];
            value.raw += "px";
        }
        // empty value → bad declaration. E127-M1: a custom property's is a
        // value (`--a: ;`).
        // (E151-M6: so can the `initial-value` of one be.)
        let custom = name.starts_with("--") || name == "initial-value";
        if value.raw.is_empty() && value.components.is_empty() && !custom {
            return None;
        }
        // E121-M3: a `!` that is not `!important` makes it invalid (one in a
        // function, `var(--a, <!--)`, is the function's).
        let mut depth = 0usize;
        let bang = self.toks[val_start..val_end]
            .iter()
            .filter(|t| match t.tok {
                Token::LeftParen | Token::LeftBracket | Token::LeftBrace | Token::Function(_) => {
                    depth += 1;
                    false
                }
                Token::RightParen | Token::RightBracket | Token::RightBrace => {
                    depth = depth.saturating_sub(1);
                    false
                }
                Token::Delim('!') => depth == 0,
                _ => false,
            })
            .count();
        // E127-M1: a custom property's too (`--a: x !important !important`).
        if bang > usize::from(important) {
            return None;
        }
        // E126-M2: no grammar takes a bad url, a custom property's neither.
        if self.toks[val_start..val_end].iter().any(|t| t.tok == Token::BadUrl) {
            return None;
        }
        if name.eq_ignore_ascii_case("scroll-snap-type") {
            SNAP_SEEN.store(true, std::sync::atomic::Ordering::Relaxed);
        }
        if name.starts_with("position-") || name.starts_with("anchor-") {
            crate::anchor::SEEN.set(true); // E227-M5
        }
        Some(Declaration {
            name,
            value,
            important,
        })
    }

    /// Skip to (not past) the next top-level `;` or `}`.
    fn recover_declaration(&mut self) {
        loop {
            match self.peek() {
                Token::Eof | Token::Semicolon | Token::RightBrace => return,
                _ => self.consume_component(), // E121-M3
            }
        }
    }

    // --- §4.6 value building ---

    /// Build a `Value` from the token range `[start, end)`, detecting and
    /// stripping a trailing `!important`.
    /// `colors`: a colour is made one; what a custom property has stays as written (E228-M1).
    fn build_value(&self, start: usize, end: usize, colors: bool) -> (Value, bool) {
        // Trim trailing/leading whitespace token indices.
        let mut lo = start;
        let mut hi = end;
        while lo < hi && matches!(self.toks[lo].tok, Token::Whitespace) {
            lo += 1;
        }
        while hi > lo && matches!(self.toks[hi - 1].tok, Token::Whitespace) {
            hi -= 1;
        }

        // Detect trailing `! important` (whitespace-tolerant): scan from the
        // end for `important` ident preceded (ignoring ws) by `!` delim.
        let mut important = false;
        let mut value_hi = hi;
        {
            let mut j = hi;
            // last non-ws token
            while j > lo && matches!(self.toks[j - 1].tok, Token::Whitespace) {
                j -= 1;
            }
            if j > lo {
                if let Token::Ident(id) = &self.toks[j - 1].tok {
                    if id.eq_ignore_ascii_case("important") {
                        // look back for `!`
                        let mut k = j - 1;
                        while k > lo && matches!(self.toks[k - 1].tok, Token::Whitespace) {
                            k -= 1;
                        }
                        if k > lo && matches!(self.toks[k - 1].tok, Token::Delim('!')) {
                            important = true;
                            value_hi = k - 1;
                            // re-trim trailing whitespace before the `!`
                            while value_hi > lo
                                && matches!(self.toks[value_hi - 1].tok, Token::Whitespace)
                            {
                                value_hi -= 1;
                            }
                        }
                    }
                }
            }
        }

        let mut raw = self.slice_raw(lo, value_hi);
        // E126-M2: blocks the end of the input left open are closed, as CSS
        // Syntax serializes them (`rotate(calc(50grad)` is `…grad))`).
        let mut open: Vec<char> = Vec::new();
        for t in &self.toks[lo..value_hi] {
            match t.tok {
                Token::LeftParen | Token::Function(_) => open.push(')'),
                Token::LeftBracket => open.push(']'),
                Token::LeftBrace => open.push('}'),
                Token::RightParen | Token::RightBracket | Token::RightBrace => {
                    let c = match t.tok {
                        Token::RightParen => ')',
                        Token::RightBracket => ']',
                        _ => '}',
                    };
                    if open.last() == Some(&c) {
                        open.pop();
                    }
                }
                _ => {}
            }
        }
        raw.extend(open.into_iter().rev());
        let components = self.classify_components(lo, value_hi, colors);
        (Value { raw, components }, important)
    }

    /// Slice the original source for `[lo, hi)` token range, collapsing internal
    /// whitespace runs to single spaces and trimming.
    fn slice_raw(&self, lo: usize, hi: usize) -> String {
        // Rebuild from token spans (rather than one source slice) so any
        // comments interleaved in the value are dropped, and internal
        // whitespace runs collapse to single spaces.
        let mut out = String::new();
        let mut prev_ws = false;
        for s in &self.toks[lo..hi] {
            if matches!(s.tok, Token::Whitespace) {
                if !out.is_empty() {
                    prev_ws = true;
                }
                continue;
            }
            if prev_ws {
                out.push(' ');
            }
            prev_ws = false;
            out.push_str(&self.css[s.start..s.end]);
        }
        out
    }

    /// Classify value tokens `[lo, hi)` into `Component`s (§1.1). A `Function(`
    /// token's argument tokens (up to the matching `RightParen`) are folded
    /// into one `Function`/`Color` component and skipped.
    fn classify_components(&self, lo: usize, hi: usize, colors: bool) -> Vec<Component> {
        let mut out = Vec::new();
        let mut i = lo;
        while i < hi {
            let s = &self.toks[i];
            match &s.tok {
                Token::Whitespace => {}
                Token::Comma => out.push(Component::Comma),
                Token::Number(n) => out.push(Component::Number(*n)),
                Token::Percentage(n) => out.push(Component::Dimension {
                    value: *n,
                    unit: "%".into(),
                }),
                Token::Dimension { value, unit } => out.push(Component::Dimension {
                    value: *value,
                    unit: unit.clone(),
                }),
                Token::Str(text) => out.push(Component::Str(text.clone())),
                Token::Hash(text) => match color::parse_hex(text).filter(|_| colors) {
                    Some(rgba) => out.push(Component::Color(rgba)),
                    None => out.push(Component::Raw(format!("#{text}"))),
                },
                Token::Ident(name) => {
                    let lower = name.to_ascii_lowercase();
                    match color::named(&lower).filter(|_| colors) {
                        Some(rgba) => out.push(Component::Color(rgba)),
                        None => out.push(Component::Keyword(name.clone())),
                    }
                }
                Token::Function(name) => {
                    let (component, next) = self.parse_function(name.clone(), i, hi, colors);
                    out.push(component);
                    i = next;
                    continue;
                }
                _ => out.push(Component::Raw(self.css[s.start..s.end].to_string())),
            }
            i += 1;
        }
        out
    }

    /// Build a `Function`/`Color` component for the `Function(` token at index
    /// `idx`. Returns the component and the token index just past the matching
    /// `RightParen` (or `hi` at EOF). `raw_args` is sliced from the source.
    fn parse_function(&self, name: String, idx: usize, hi: usize, colors: bool) -> (Component, usize) {
        let open_end = self.toks[idx].end; // byte offset just after `(`
                                           // Walk tokens to find the matching RightParen (balanced).
        let mut depth = 1;
        let mut j = idx + 1;
        let mut args_byte_end = open_end;
        while j < self.toks.len() {
            match self.toks[j].tok {
                // `Function(name)` consumed its own `(`, so it opens a paren too.
                Token::LeftParen | Token::Function(_) => depth += 1,
                Token::RightParen => {
                    depth -= 1;
                    if depth == 0 {
                        break;
                    }
                }
                // Unterminated function: don't swallow the block's `}`.
                Token::RightBrace | Token::Eof => break,
                _ => {}
            }
            args_byte_end = self.toks[j].end;
            j += 1;
        }
        let mut raw_args = self.css[open_end..args_byte_end].trim().to_string();
        let next = (j + 1).min(hi);

        let lower = name.to_ascii_lowercase();
        // E121-M3: the escapes of an unquoted `url(…)` (`\'`, `\ `) are its text.
        if lower == "url" && !raw_args.starts_with(['"', '\'']) && raw_args.contains('\\') {
            raw_args = unescape(&raw_args);
        }
        if !colors {
        } else if lower == "rgb" || lower == "rgba" {
            // E26-M3: `rgb(from <c> …)` relative color, else the plain form.
            if let Some(rgba) = color::parse_relative_color("rgb", &raw_args) {
                return (Component::Color(rgba), next);
            }
            if let Some(rgba) = color::parse_rgb(&raw_args) {
                return (Component::Color(rgba), next);
            }
        } else if lower == "hsl" || lower == "hsla" {
            if let Some(rgba) = color::parse_relative_color("hsl", &raw_args) {
                return (Component::Color(rgba), next);
            }
            if let Some(rgba) = color::parse_hsl(&raw_args) {
                return (Component::Color(rgba), next);
            }
        } else if lower == "color-mix" {
            // E24-M3: `color-mix(in srgb, A p%, B q%)` folds to a literal color.
            if let Some(rgba) = color::parse_color_mix(&raw_args) {
                return (Component::Color(rgba), next);
            }
        } else if lower == "light-dark" {
            // E149-M5: one colour for both schemes; else the style knows which.
            if let Some((light, dark)) = color::parse_light_dark(&raw_args) {
                if light == dark {
                    return (Component::Color(light), next);
                }
            }
        } else if let Some(space) = color::modern_space(&lower) {
            // E26-M1/M3: oklch()/oklab()/lab()/lch(), incl. the `from …` form.
            if let Some(rgba) = color::parse_relative_color(&lower, &raw_args) {
                return (Component::Color(rgba), next);
            }
            if let Some(rgba) = color::parse_modern_color(space, &raw_args) {
                return (Component::Color(rgba), next);
            }
        } else if lower == "color" {
            // E44-M3: `color(<space> c1 c2 c3 [/ a])` folds to a literal sRGB color.
            if let Some(rgba) = color::parse_color(&format!("color({raw_args})")) {
                return (Component::Color(rgba), next);
            }
        } else if lower == "hwb" {
            // E44-M3: `hwb(<hue> <white>% <black>%)` folds to a literal sRGB color.
            if let Some(rgba) = color::parse_color(&format!("hwb({raw_args})")) {
                return (Component::Color(rgba), next);
            }
        }
        (
            Component::Function {
                // E228-M1: `translateX()` stays so in a custom property.
                name: if colors || matches!(&*lower, "var" | "env" | "attr" | "url") { lower } else { name },
                raw_args,
            },
            next,
        )
    }
}

// --- E7-M1: selector pseudo-class / An+B helpers ---

/// Map a bare `:ident` to its `PseudoClass`. Known structural pseudos map to
/// themselves; everything else (unknown) → NeverMatch.
/// Map a pseudo-element name to its variant; `None` for any other `::name`
/// (unknown) → caller drops the rule (E7-M2).
/// E121-M3: `s` with its CSS escapes decoded.
fn unescape(s: &str) -> String {
    let mut out = String::new();
    let mut rest = s;
    while let Some(i) = rest.find('\\') {
        out.push_str(&rest[..i]);
        let esc = &rest[i + 1..];
        let hex: String = esc.chars().take_while(char::is_ascii_hexdigit).take(6).collect();
        if !hex.is_empty() {
            let c = u32::from_str_radix(&hex, 16).ok().and_then(char::from_u32).unwrap_or('\u{fffd}');
            out.push(c);
            let after = &esc[hex.len()..];
            rest = after.strip_prefix([' ', '\t', '\n']).unwrap_or(after);
        } else if let Some(c) = esc.chars().next() {
            out.push(c);
            rest = &esc[c.len_utf8()..];
        } else {
            rest = esc;
        }
    }
    out.push_str(rest);
    out
}

/// E121-M3: whether `s` starts as an identifier does.
fn ident_start(s: &str) -> bool {
    let mut c = s.chars();
    match c.next() {
        Some('-') => !matches!(c.next(), None | Some('0'..='9')),
        Some(ch) => !ch.is_ascii_digit(),
        None => false,
    }
}

fn transition_tag(name: &str) -> Option<&'static str> {
    TransitionPseudo::NAMED.into_iter().find(|t| name.eq_ignore_ascii_case(t))
}

/// E234-M1: the name (`None` for `*` or only classes) and the classes in the parentheses.
fn transition_args(toks: &[&Token]) -> Option<(Option<String>, Vec<String>)> {
    let space = |t: &&Token| matches!(t, Token::Whitespace);
    let from = toks.iter().position(|t| !space(t))?;
    let to = toks.iter().rposition(|t| !space(t))? + 1;
    let mut rest = &toks[from..to];
    let mut name = None;
    match rest {
        [Token::Ident(n), tail @ ..] if !css_wide(n) => (name, rest) = (Some(n.clone()), tail),
        [Token::Delim('*'), tail @ ..] => rest = tail,
        [Token::Delim('.'), ..] => {}
        _ => return None,
    }
    let class = |c: &[&Token]| match c {
        [Token::Delim('.'), Token::Ident(c)] => Some(c.clone()),
        _ => None,
    };
    Some((name, rest.chunks(2).map(class).collect::<Option<_>>()?))
}

fn pseudo_element(name: &str) -> Option<PseudoElement> {
    if name.eq_ignore_ascii_case("before") {
        Some(PseudoElement::Before)
    } else if name.eq_ignore_ascii_case("after") {
        Some(PseudoElement::After)
    } else if name.eq_ignore_ascii_case("marker") {
        // E35-M1
        Some(PseudoElement::Marker)
    } else if name.eq_ignore_ascii_case("placeholder") {
        // E35-M2
        Some(PseudoElement::Placeholder)
    } else if name.eq_ignore_ascii_case("first-letter") {
        // E35-M3
        Some(PseudoElement::FirstLetter)
    } else if name.eq_ignore_ascii_case("first-line") {
        Some(PseudoElement::FirstLine) // E115-M3
    } else if name.eq_ignore_ascii_case("selection") {
        Some(PseudoElement::Selection) // E101-M2
    } else if name.eq_ignore_ascii_case(TransitionPseudo::ROOT) {
        let (name, classes) = (None, Vec::new());
        Some(PseudoElement::Transition(Box::new(TransitionPseudo { tag: TransitionPseudo::ROOT, name, classes, only_child: false })))
    } else {
        // E151-M10
        const UNSHOWN: &[&str] = &[
            "backdrop", "file-selector-button", "cue", "target-text", "grammar-error",
            "spelling-error", "details-content", "checkmark", "picker-icon", "search-text",
        ];
        let name = name.to_ascii_lowercase();
        match name.strip_prefix("-webkit-") {
            Some("input-placeholder") => Some(PseudoElement::Placeholder),
            // (`hidden_scrollbar_rule` has those that are no selector.)
            Some(part) if part.starts_with("scrollbar") => None,
            Some(_) => Some(PseudoElement::Unshown), // Compatibility §3.2
            None => UNSHOWN.contains(&&*name).then_some(PseudoElement::Unshown),
        }
    }
}

fn bare_pseudo(name: &str) -> PseudoClass {
    if name.eq_ignore_ascii_case("first-child") {
        PseudoClass::FirstChild
    } else if name.eq_ignore_ascii_case("last-child") {
        PseudoClass::LastChild
    } else if name.eq_ignore_ascii_case("only-child") {
        PseudoClass::OnlyChild
    } else if name.eq_ignore_ascii_case("first-of-type") {
        PseudoClass::FirstOfType
    } else if name.eq_ignore_ascii_case("last-of-type") {
        PseudoClass::LastOfType
    } else if name.eq_ignore_ascii_case("only-of-type") {
        PseudoClass::OnlyOfType
    } else if name.eq_ignore_ascii_case("root") {
        PseudoClass::Root
    } else if name.eq_ignore_ascii_case("empty") {
        PseudoClass::Empty
    } else if name.eq_ignore_ascii_case("checked") {
        PseudoClass::Checked
    } else if name.eq_ignore_ascii_case("indeterminate") {
        PseudoClass::Indeterminate // E114-M3
    } else if name.eq_ignore_ascii_case("defined") {
        PseudoClass::Defined // E154-M3
    } else if name.eq_ignore_ascii_case("disabled") {
        PseudoClass::Disabled
    } else if name.eq_ignore_ascii_case("enabled") {
        PseudoClass::Enabled
    } else if name.eq_ignore_ascii_case("required") {
        PseudoClass::Required
    } else if name.eq_ignore_ascii_case("read-only") {
        PseudoClass::ReadOnly
    } else if name.eq_ignore_ascii_case("read-write") {
        PseudoClass::ReadWrite
    } else if name.eq_ignore_ascii_case("valid") {
        // E39-M3
        PseudoClass::Valid
    } else if name.eq_ignore_ascii_case("invalid") {
        PseudoClass::Invalid
    } else if name.eq_ignore_ascii_case("in-range") {
        PseudoClass::InRange
    } else if name.eq_ignore_ascii_case("out-of-range") {
        PseudoClass::OutOfRange
    } else if name.eq_ignore_ascii_case("optional") {
        PseudoClass::Optional
    } else if name.eq_ignore_ascii_case("popover-open") {
        // E36-M3
        PseudoClass::PopoverOpen
    } else if name.eq_ignore_ascii_case("modal") {
        PseudoClass::Modal // E108-M5
    } else if name.eq_ignore_ascii_case("active-view-transition") {
        PseudoClass::ActiveViewTransition(None) // E234-M1
    } else if name.eq_ignore_ascii_case("hover") {
        // E77-M2
        PseudoClass::Hover
    } else if name.eq_ignore_ascii_case("active") {
        PseudoClass::Active
    } else if name.eq_ignore_ascii_case("focus") {
        PseudoClass::Focus
    } else if name.eq_ignore_ascii_case("focus-visible") {
        PseudoClass::FocusVisible
    } else if name.eq_ignore_ascii_case("focus-within") {
        PseudoClass::FocusWithin
    } else if name.eq_ignore_ascii_case("target") {
        PseudoClass::Target
    } else if name.eq_ignore_ascii_case("any-link") || name.eq_ignore_ascii_case("link") {
        PseudoClass::AnyLink
    } else if name.eq_ignore_ascii_case("default") {
        PseudoClass::Default
    } else if name.eq_ignore_ascii_case("placeholder-shown") {
        PseudoClass::PlaceholderShown
    } else if name.eq_ignore_ascii_case("scope") {
        PseudoClass::Scope
    } else if name.eq_ignore_ascii_case("host") {
        // E33-M3: bare `:host`.
        PseudoClass::Host(None)
    } else if name.eq_ignore_ascii_case("has-slotted") {
        PseudoClass::HasSlotted // E229-M2
    } else if name.eq_ignore_ascii_case("visited") {
        PseudoClass::Visited // E136-M1
    } else {
        PseudoClass::NeverMatch
    }
}

/// Parse an `An+B` ident term such as `"n"`, `"-n"`, `"n-1"`, `"-n+2"`,
/// returning `(a, b_inline)` where `a` is ±1 and `b_inline` is the glued tail
/// (0 if absent). The string starts with an optional `-`, then `n`/`N`.
fn parse_n_ident(s: &str) -> Option<(i32, i32)> {
    let (a, rest) = if let Some(r) = s.strip_prefix('-') {
        (-1, r)
    } else {
        (1, s)
    };
    let tail = rest.strip_prefix(['n', 'N'])?;
    Some((a, parse_b_tail(tail)?))
}

/// Parse a dimension unit such as `"n"`, `"n-1"`, returning the glued `b` tail.
fn parse_n_unit(unit: &str) -> Option<i32> {
    let tail = unit.strip_prefix(['n', 'N'])?;
    parse_b_tail(tail)
}

/// Parse an optional glued `±<int>` tail (e.g. `""`, `"-1"`, `"+2"`).
fn parse_b_tail(tail: &str) -> Option<i32> {
    if tail.is_empty() {
        Some(0)
    } else {
        // must be a signed integer like `-1` / `+2`.
        let signed = tail.strip_prefix('+').unwrap_or(tail);
        signed.parse::<i32>().ok()
    }
}

/// Convert an `f32` token value to an `i32`, rejecting non-integers (`2.5`).
fn int_of(n: f32) -> Option<i32> {
    if n.fract() == 0.0 && n.is_finite() {
        Some(n as i32)
    } else {
        None
    }
}

// --- E13-M3: @media prelude mini-parser ---

/// Parse a media-query / media-condition *string* into a [`MediaQuery`] (E15-M2,
/// reused for `<source media>` + `sizes` media-conditions). Tokenizes `s` then
/// delegates to the token-based parser. NEVER panics.
pub fn parse_media_query(s: &str) -> MediaQuery {
    let mut tz = Tokenizer::new(s);
    let mut toks: Vec<Token> = Vec::new();
    loop {
        let tok = tz.next_token();
        if matches!(tok, Token::Eof) {
            break;
        }
        toks.push(tok);
    }
    parse_media_query_tokens(&toks)
}

/// Parse a `@media` prelude token slice into a [`MediaQuery`]. NEVER panics:
/// malformed input yields empty conditions (never match) or `Unknown` features.
/// Splits on top-level `Comma` into conditions (OR).
/// What the block of a rule has before flattening (E28): declarations, a rule with its raw
/// prelude text, or an at-rule (E28-M3).
enum Item {
    Declarations(Vec<Declaration>),
    Rule(String, Vec<Item>),
    At(Around, Vec<Item>),
}

/// E151-M21: what one conditional at-rule says of its block.
#[derive(Clone)]
enum Around {
    Gate(Gate),
    Container(Vec<ContainerQuery>),
    /// E205-M1: the text of where it begins and of where it ends.
    Scope(Option<String>, Option<String>),
    Layer(String),
}

/// E121-M2: a block [`Parser::parse_conditional`] read.
enum Nested {
    Media(MediaBlock),
    Supports(SupportsBlock),
    Layer(LayerBlock),
    /// E205-M5: with their layer.
    Property(PropertyRule, Option<String>),
    FontFace(FontFaceRule, Option<String>),
    CounterStyle(CounterStyleRule, Option<String>),
    PositionTry(PositionTryRule, Option<String>),
    /// Without a condition or a layer: in a `@scope` or a `@container`.
    Rules(Vec<Rule>),
    Keyframes(KeyframesRule),
}

/// E151-M16: what the at-rules around a rule say: their conditions and its layer.
#[derive(Clone, Default)]
struct Place {
    gates: Vec<Gate>,
    layer: Option<String>,
    queries: Option<Rc<Vec<Vec<ContainerQuery>>>>,
    scope: Option<Rc<Scope>>,
}

impl Place {
    /// `parent`: the selector of the rule it is in. `None`: it is invalid.
    fn push(&mut self, around: Around, parent: Option<&str>, owner: &Owner) -> Option<()> {
        match around {
            Around::Gate(g) => self.gates.push(g),
            Around::Layer(n) => self.layer = Some(self.layer.as_ref().map_or(n.clone(), |outer| format!("{outer}.{n}"))),
            Around::Container(q) => Rc::make_mut(self.queries.get_or_insert_default()).push(q),
            Around::Scope(roots, limits) => {
                let list = |text: String| {
                    let list = parse_selectors_str(&text).filter(|l| !l.is_empty())?;
                    list.iter().all(|s| s.pseudo_element().is_none()).then_some(list)
                };
                let root = |text: String| match parent {
                    Some(parent) => compose_selector(parent, &text),
                    None if self.scope.is_some() => {
                        let one = |s: &str| match s.starts_with(['>', '+', '~']) {
                            true => format!("{SCOPED} {s}"),
                            false => s.to_string(),
                        };
                        selector_texts(&text.replace('&', SCOPED)).into_iter().map(one).collect::<Vec<_>>().join(", ")
                    }
                    None => text,
                };
                let roots = roots.map(|t| list(root(t)).ok_or(())).transpose().ok()?;
                let limits = limits.map_or(Some(Vec::new()), |t| list(scoped_selector(&t)))?;
                let (outer, owner) = (self.scope.take(), owner.clone());
                self.scope = Some(Rc::new(Scope { roots, limits, outer, owner }));
            }
        }
        Some(())
    }

    fn rule_of(&self, selectors: Vec<Selector>, declarations: Vec<Declaration>) -> Rule {
        Rule { selectors, declarations, scope: self.scope.clone(), queries: self.queries.clone() }
    }

    /// `None`: `selector` is not one.
    fn rule(&self, selector: &str, declarations: Vec<Declaration>) -> Option<Rule> {
        let selectors = parse_selectors_str(selector).filter(|s| !s.is_empty())?;
        (!declarations.is_empty()).then(|| self.rule_of(selectors, declarations))
    }

    /// The block of `rules` here, if there are any; they are taken.
    fn block(&self, rules: &mut Vec<Rule>) -> Option<Nested> {
        (!rules.is_empty()).then(|| self.wrap(std::mem::take(rules)))
    }

    fn wrap(&self, rules: Vec<Rule>) -> Nested {
        let mut gates = self.gates.clone();
        let (source_index, at_ordinal) = (0, 0);
        if let Some(name) = self.layer.clone() {
            return Nested::Layer(LayerBlock { name, rules, source_index, at_ordinal, gates });
        }
        match gates.pop() {
            Some(Gate::Supports(condition)) => {
                Nested::Supports(SupportsBlock {
                    condition,
                    rules,
                    source_index,
                    at_ordinal,
                    gates,
                })
            }
            Some(Gate::Media(query)) => {
                Nested::Media(MediaBlock { query, rules, source_index, at_ordinal, gates })
            }
            None => Nested::Rules(rules),
        }
    }
}

/// E205-M5: the last one of a name counts: those of the later layers, then those in none.
// shortcut: by the order in this sheet alone; when a page has layers in several, order them
// as `layer_names` does.
fn by_layer<T>(order: &[String], mut rules: Vec<(T, Option<String>)>) -> Vec<T> {
    rules.sort_by_key(|(_, layer)| layer.as_ref().map_or(order.len(), |l| order.iter().position(|n| n == l).unwrap_or(0)));
    rules.into_iter().map(|r| r.0).collect()
}

/// E151-M16: add a layer to those in order, if it is a new one: at the end, or in
/// another layer before the rules that this has itself (CSS Cascade 5 §6.4.3).
pub fn register_layer(order: &mut Vec<String>, name: &str) {
    if order.iter().any(|n| n == name) {
        return;
    }
    match name.rsplit_once('.') {
        Some((outer, _)) => {
            register_layer(order, outer);
            let at = order.iter().position(|n| n == outer).expect("registered");
            order.insert(at, name.to_string());
        }
        None => order.push(name.to_string()),
    }
}

/// E231-M6: the declarations of a `style` attribute, or another text with just them: rules
/// between them do not count.
pub fn parse_declarations(text: &str) -> Vec<Declaration> {
    let css = format!("{{{text}");
    let items = selector_parser(&css).parse_nested_block();
    items.into_iter().flat_map(|i| if let Item::Declarations(list) = i { list } else { Vec::new() }).collect()
}

/// Flatten what is in a rule into top-level `Rule`s (E28), in source order (E231-M6): `rules`
/// has the last ones, `out` the blocks before them. `parent` is its selector list as text, for
/// those of the rules in it, and `own` the same for the declarations.
fn flatten(parent: &str, own: &[Selector], items: Vec<Item>, at: &Place, rules: &mut Vec<Rule>, out: &mut Vec<Nested>, owner: &Owner) {
    for item in items {
        match item {
            Item::Declarations(d) => rules.push(at.rule_of(own.to_vec(), d)),
            Item::Rule(prelude, items) => {
                let text = match parent {
                    SCOPED => scoped_selector(&prelude),
                    _ => compose_selector(parent, &prelude),
                };
                if let Some(own) = parse_selectors_str(&text).filter(|s| !s.is_empty()) {
                    flatten(&text, &own, items, at, rules, out, owner);
                }
            }
            // E28-M3
            Item::At(around, items) => {
                let mut inner = at.clone();
                let scope = matches!(around, Around::Scope(..));
                if inner.push(around, Some(parent), owner).is_none() {
                    continue;
                }
                out.extend(at.block(rules));
                let scoped = scope.then(|| parse_selectors_str(SCOPED).expect("valid"));
                let (parent, own) = scoped.as_ref().map_or((parent, own), |s| (SCOPED, &s[..]));
                let mut last = Vec::new();
                flatten(parent, own, items, &inner, &mut last, out, owner);
                out.extend(inner.block(&mut last));
            }
        }
    }
}

/// E205-M1: where a `@scope` with this prelude begins and ends, as text; `None`: it is
/// invalid.
pub fn parse_scope(prelude: &str) -> Option<(Option<String>, Option<String>)> {
    let p = selector_parser(prelude);
    let (roots, limits) = p.scope_prelude(0, p.toks.len() - 1)?;
    // (As in another one: there it can begin with a combinator.)
    let mut place = Place::default();
    place.push(Around::Scope(None, None), None, &p.owner)?;
    place.push(Around::Scope(roots.clone(), limits.clone()), None, &p.owner)?;
    Some((roots, limits))
}

/// What `&` is right in a `@scope`: an element it begins at.
const SCOPED: &str = ":where(:scope)";

/// E205-M1: the selectors of the list `text` right in a `@scope`, or of its limit: each
/// is about what is in an element it begins at, but for one that says where that is.
fn scoped_selector(text: &str) -> String {
    let one = |s: &str| {
        let relative = s.starts_with(['>', '+', '~']);
        let says = s.contains('&') || s.to_ascii_lowercase().contains(":scope");
        match s.replace('&', SCOPED) {
            s if s.is_empty() || says && !relative => s,
            s => format!("{SCOPED} {s}"),
        }
    };
    selector_texts(text).into_iter().map(one).collect::<Vec<_>>().join(", ")
}

/// Compose a child nested selector against its parent (E28). `&` is replaced by
/// the parent (wrapped in `:is(…)` when it is a list, or a complex selector that `&` does not
/// begin with); a child without `&` is treated as a descendant (`parent child`).
fn compose_selector(parent: &str, child: &str) -> String {
    // E140-M3: each selector of the child's list on its own; the parent's list as
    // one also where there is no `&`.
    let p = if selector_texts(parent).len() > 1 {
        format!(":is({parent})")
    } else {
        parent.to_string()
    };
    // E163-M4
    let simple = parent.starts_with(['.', '#']) && !parent.contains([' ', '\n', '\t', '>', '+', '~', ':', ',']);
    let inner = if simple { parent.to_string() } else { format!(":is({parent})") };
    let one = |child: &str| match child {
        "" => String::new(), // not a selector: the rule is dropped
        child if child.contains('&') => match child.strip_prefix('&') {
            Some(rest) => p.clone() + &rest.replace('&', &inner),
            None => child.replace('&', &inner),
        },
        child => format!("{p} {child}"),
    };
    selector_texts(child).into_iter().map(one).collect::<Vec<_>>().join(", ")
}

/// E108-M3: `sel::-webkit-scrollbar { display: none }` (or `width: 0`) hides the
/// scrollbar of `sel`, as `scrollbar-width: none` does.
// shortcut: the pseudo-element's other properties and parts are ignored; add
// them when a page styles its scrollbar with more than this.
fn hidden_scrollbar_rule(prelude: &str, declarations: &[Declaration]) -> Option<Rule> {
    let hidden = declarations.iter().find(|d| {
        matches!(
            (d.name.as_str(), d.value.raw.as_str()),
            ("display", "none") | ("width", "0" | "0px")
        )
    })?;
    let bases: Vec<&str> = prelude
        .split(',')
        .map(|s| s.trim().strip_suffix("::-webkit-scrollbar"))
        .collect::<Option<_>>()?;
    let list = bases.iter().map(|s| if s.is_empty() { "*" } else { s });
    let mut rules = crate::parse_stylesheet(&format!(
        "{}{{scrollbar-width:none}}",
        list.collect::<Vec<_>>().join(",")
    ))
    .rules;
    let mut rule = rules.pop()?;
    rule.declarations[0].important = hidden.important;
    Some(rule)
}

/// E232-M1: the selector list `text`, as `querySelector()` takes it: brackets that are open at
/// its end are closed there. `None` if it is invalid.
pub fn parse_selectors(text: &str) -> Option<Vec<Selector>> {
    let mut text = text.replace('\0', "\u{FFFD}");
    if text.bytes().rev().take_while(|b| *b == b'\\').count() % 2 == 1 {
        text.pop();
        text.push('\u{FFFD}');
    }
    let mut p = selector_parser(&text);
    let mut open = Vec::new();
    for t in &p.toks {
        match t.tok {
            Token::LeftBracket => open.push(Token::RightBracket),
            Token::LeftParen | Token::Function(_) => open.push(Token::RightParen),
            Token::RightBracket | Token::RightParen => drop(open.pop()),
            _ => {}
        }
    }
    let end = p.toks.len().saturating_sub(1);
    let at = text.len();
    p.toks.splice(end..end, open.into_iter().rev().map(|tok| Spanned { tok, start: at, end: at }));
    p.parse_selector_list(0, p.toks.len().saturating_sub(1)).filter(|s| !s.is_empty())
}

/// Parse a selector-list string into [`Selector`]s (E28 flattening). Tokenizes
/// the text and reuses `parse_selector_list`. `None` if any selector is invalid.
fn parse_selectors_str(s: &str) -> Option<Vec<Selector>> {
    let p = selector_parser(s);
    p.parse_selector_list(0, p.toks.len().saturating_sub(1)) // without the trailing Eof
}

/// E140-M3: the text of each selector of the list `s` (a comma in a string, in
/// brackets or escaped is not one between them).
fn selector_texts(s: &str) -> Vec<&str> {
    let p = selector_parser(s);
    let ranges = p.split_top_level_commas(0, p.toks.len().saturating_sub(1));
    ranges.into_iter().map(|(lo, hi)| s[p.toks[lo].start..p.toks[hi].start].trim()).collect()
}

fn selector_parser(s: &str) -> Parser<'_> {
    let mut tz = Tokenizer::new(s);
    let mut toks: Vec<Spanned> = Vec::new();
    loop {
        let start = tz.pos();
        let tok = tz.next_token();
        let end = tz.pos();
        let eof = tok == Token::Eof;
        toks.push(Spanned { tok, start, end });
        if eof {
            break;
        }
    }
    Parser {
        css: s,
        toks,
        pos: 0,
        namespaces: HashMap::new(),
        layers: Vec::new(),
        in_has: Default::default(),
        owner: Owner::default(),
        place: Place::default(),
    }
}

fn parse_media_query_tokens(tokens: &[Token]) -> MediaQuery {
    // E121-M2: an empty media query list (`@media {`) is `all`.
    if tokens.iter().all(|t| matches!(t, Token::Whitespace)) {
        let all = MediaCondition { negated: false, media_type: MediaType::All, features: Vec::new() };
        return MediaQuery { conditions: vec![all] };
    }
    let mut conditions = Vec::new();
    let mut depth = 0; // E151-M5: a comma can be in `min()`
    let comma = |t: &Token| {
        depth += i32::from(opens(t)) - i32::from(matches!(t, Token::RightParen));
        depth <= 0 && matches!(t, Token::Comma)
    };
    for seg in tokens.split(comma) {
        if let Some(c) = parse_media_condition(seg) {
            conditions.push(c);
        }
        // A condition that fully fails to parse is dropped (→ that OR branch
        // never matches); an unknown feature becomes `MediaFeature::Unknown`.
    }
    MediaQuery { conditions }
}

fn opens(t: &Token) -> bool {
    matches!(t, Token::LeftParen | Token::Function(_))
}

/// Parse one comma-separated condition. Grammar (lenient):
/// `[not] [<media-type> [and]] (<feature>)*` where features are `and`-joined
/// `( ident : value )` groups. Returns `None` only when the whole segment is
/// empty/garbage with no usable content.
fn parse_media_condition(seg: &[Token]) -> Option<MediaCondition> {
    // Significant (non-whitespace) tokens.
    let toks: Vec<&Token> = seg
        .iter()
        .filter(|t| !matches!(t, Token::Whitespace))
        .collect();
    if toks.is_empty() {
        return None;
    }
    let mut i = 0;
    let mut negated = false;
    // optional leading `not`
    if let Some(Token::Ident(id)) = toks.get(i).copied() {
        if id.eq_ignore_ascii_case("not") {
            negated = true;
            i += 1;
        }
    }
    // E107-M5: `only` merely hides a query from legacy UAs (it was read as an
    // unknown media type, so `only screen and …` never matched).
    if let Some(Token::Ident(id)) = toks.get(i).copied() {
        if !negated && id.eq_ignore_ascii_case("only") {
            i += 1;
        }
    }
    // optional media type ident (anything that isn't `(` and isn't `and`)
    let mut media_type = MediaType::All;
    let mut saw_type = false;
    if let Some(Token::Ident(id)) = toks.get(i).copied() {
        if !id.eq_ignore_ascii_case("and") {
            media_type = match id.to_ascii_lowercase().as_str() {
                "all" => MediaType::All,
                "screen" => MediaType::Screen,
                "print" => MediaType::Print,
                // unknown type → Print-ish (never matches screen).
                _ => MediaType::Print,
            };
            saw_type = true;
            i += 1;
        }
    }
    // optional `and` joining type and the first feature group.
    if saw_type {
        if let Some(Token::Ident(id)) = toks.get(i).copied() {
            if id.eq_ignore_ascii_case("and") {
                i += 1;
            }
        }
    }

    Some(MediaCondition { negated, media_type, features: media_features(&toks[i..]) })
}

/// Zero or more `( ident : value )` feature groups joined by `and`. E151-M5: or by
/// `or`; each a feature or a condition in parentheses.
fn media_features(toks: &[&Token]) -> Vec<MediaFeature> {
    media_features_in(toks, 0)
}

/// Those in `outer` parentheses.
fn media_features_in(toks: &[&Token], outer: u32) -> Vec<MediaFeature> {
    if outer > 32 {
        return vec![MediaFeature::Unknown];
    }
    let media_features = |toks| media_features_in(toks, outer + 1);
    let word = |t: &Token, w: &str| matches!(t, Token::Ident(id) if id.eq_ignore_ascii_case(w));
    let mut features = Vec::new();
    let mut i = 0;
    let (mut ands, mut ors) = (false, false);
    while i < toks.len() {
        if word(toks[i], "or") && i > 0 {
            ors = true;
            i += 1;
            continue;
        }
        // optional `and` between feature groups.
        if let Some(Token::Ident(id)) = toks.get(i).copied() {
            if id.eq_ignore_ascii_case("and") {
                ands = true;
                i += 1;
                continue;
            }
        }
        match toks.get(i).copied() {
            Some(Token::LeftParen) => {
                // find the matching `)`.
                let open = i;
                let mut depth = 1;
                let mut j = i + 1;
                while j < toks.len() {
                    match toks[j] {
                        t if opens(t) => depth += 1,
                        Token::RightParen => {
                            depth -= 1;
                            if depth == 0 {
                                break;
                            }
                        }
                        _ => {}
                    }
                    j += 1;
                }
                if j >= toks.len() {
                    // unterminated `(` → structural break, this feature never matches.
                    features.push(MediaFeature::Unknown);
                    break;
                }
                let inner = &toks[open + 1..j];
                features.push(match inner {
                    [t, rest @ ..] if word(t, "not") && !rest.is_empty() => {
                        MediaFeature::Not(Box::new(MediaFeature::All(media_features(rest))))
                    }
                    [Token::LeftParen, ..] => MediaFeature::All(media_features(inner)),
                    _ => parse_media_feature(inner),
                });
                i = j + 1;
            }
            // Any non-paren token here is unexpected → unknown feature; advance
            // to avoid an infinite loop.
            _ => {
                features.push(MediaFeature::Unknown);
                i += 1;
            }
        }
    }

    match (ands, ors) {
        (true, true) => vec![MediaFeature::Unknown], // `and` and `or` need parentheses
        (_, true) => vec![MediaFeature::Any(features)],
        _ => features,
    }
}

/// E151-M5: the length at the start of `toks`, which can be a `calc()`, and how many
/// tokens it has.
fn media_length(toks: &[&Token]) -> Option<(f32, usize)> {
    let Some(Token::Function(name)) = toks.first() else {
        return media_length_px(toks.first()?).map(|v| (v, 1));
    };
    let (mut depth, mut args) = (0, String::new());
    for (i, t) in toks.iter().enumerate().skip(1) {
        args += &match t {
            Token::RightParen if depth == 0 => {
                return crate::math::media_px(name, &args, None).map(|v| (v, i + 1));
            }
            Token::Function(f) => f.clone() + "(",
            Token::LeftParen => "(".into(),
            Token::RightParen => ")".into(),
            Token::Comma => ",".into(),
            Token::Number(n) => n.to_string(),
            Token::Dimension { value, unit } => format!("{value}{unit}"),
            Token::Delim(c) => format!(" {c} "),
            Token::Ident(minus) if minus == "-" => " - ".into(),
            _ => return None,
        };
        depth += i32::from(opens(t)) - i32::from(matches!(t, Token::RightParen));
    }
    None
}

/// A length in a media feature, in px: `em` / `rem` are relative to the
/// initial font size (16px, Media Queries 4 §1.3), and a bare `0` is valid.
fn media_length_px(t: &Token) -> Option<f32> {
    match t {
        Token::Dimension { value, unit } => match unit.to_ascii_lowercase().as_str() {
            "px" => Some(*value),
            "em" | "rem" => Some(*value * 16.0),
            // E107-M5: absolute units; `ex` / `ch` ≈ 0.5em (no font metrics).
            "in" => Some(*value * 96.0),
            "cm" => Some(*value * 96.0 / 2.54),
            "mm" => Some(*value * 96.0 / 25.4),
            "q" => Some(*value * 96.0 / 101.6),
            "pt" => Some(*value * 96.0 / 72.0),
            "pc" => Some(*value * 16.0),
            "ex" | "ch" => Some(*value * 8.0),
            _ => None,
        },
        Token::Number(n) if *n == 0.0 => Some(0.0),
        _ => None,
    }
}

/// E107-M5: a `<resolution>` in dppx (`dppx` / `x` / `dpi` / `dpcm`).
fn media_resolution_dppx(t: &Token) -> Option<f32> {
    let Token::Dimension { value, unit } = t else {
        return None;
    };
    Some(match unit.to_ascii_lowercase().as_str() {
        "dppx" | "x" => *value,
        "dpi" => *value / 96.0,
        "dpcm" => *value * 2.54 / 96.0,
        _ => return None,
    })
}

/// E107-M5: the [`RangeAxis`] a (lowercased, prefix-less) feature name queries.
fn range_axis(name: &str) -> Option<RangeAxis> {
    Some(match name {
        "width" => RangeAxis::Width,
        "height" => RangeAxis::Height,
        "aspect-ratio" => RangeAxis::AspectRatio,
        "device-width" => RangeAxis::DeviceWidth,
        "device-height" => RangeAxis::DeviceHeight,
        "device-aspect-ratio" => RangeAxis::DeviceAspectRatio,
        "resolution" => RangeAxis::Resolution,
        "color" => RangeAxis::Color,
        "color-index" => RangeAxis::ColorIndex,
        "monochrome" => RangeAxis::Monochrome,
        "grid" => RangeAxis::Grid,
        _ => return None,
    })
}

/// E107-M5: one value of a range feature at `toks[*i]` in `axis`'s unit (px,
/// a `w [/ h]` ratio, dppx, or a non-negative integer); advances `*i`.
fn range_value(axis: RangeAxis, toks: &[&Token], i: &mut usize) -> Option<f32> {
    let t = *toks.get(*i)?;
    let v = match axis {
        RangeAxis::Width | RangeAxis::Height | RangeAxis::DeviceWidth | RangeAxis::DeviceHeight => {
            let (v, n) = media_length(&toks[*i..])?;
            *i += n - 1;
            v
        }
        RangeAxis::Resolution => media_resolution_dppx(t)?,
        RangeAxis::AspectRatio | RangeAxis::DeviceAspectRatio => {
            let Token::Number(w) = t else {
                return None;
            };
            if matches!(toks.get(*i + 1), Some(Token::Delim('/'))) {
                let Some(Token::Number(h)) = toks.get(*i + 2).copied() else {
                    return None;
                };
                if *h == 0.0 {
                    return None;
                }
                *i += 2;
                w / h
            } else {
                *w
            }
        }
        _ => match t {
            Token::Number(n) if *n >= 0.0 && n.fract() == 0.0 => *n,
            _ => return None,
        },
    };
    *i += 1;
    Some(v)
}

/// E107-M5: a feature in boolean context, `(name)`: a range feature matches
/// when its value is not zero; discrete features when not `none`.
fn boolean_feature(name: &str) -> MediaFeature {
    if let Some(axis) = range_axis(name) {
        return MediaFeature::Range(RangeFeature {
            axis,
            lower: Some(RangeBound {
                value: 0.0,
                inclusive: false,
            }),
            upper: None,
        });
    }
    match name {
        "hover" | "any-hover" => MediaFeature::Hover(true),
        "prefers-reduced-motion" => MediaFeature::PrefersReducedMotion(true),
        "scripting"
        | "update"
        | "overflow-block"
        | "overflow-inline"
        | "display-mode"
        | "orientation"
        | "prefers-color-scheme" => MediaFeature::Fixed(true),
        _ => MediaFeature::Unknown,
    }
}

/// Parse the tokens strictly inside a feature's parens: `ident : value`, or the
/// E27-M1 range syntax (`width >= 400px`, `400px <= width < 800px`).
fn parse_media_feature(inner: &[&Token]) -> MediaFeature {
    // Range syntax has no top-level colon but a comparison delim (`<`/`>`/`=`).
    let has_colon = inner.iter().any(|t| matches!(t, Token::Colon));
    let has_cmp = inner
        .iter()
        .any(|t| matches!(t, Token::Delim('<') | Token::Delim('>') | Token::Delim('=')));
    if !has_colon && has_cmp {
        return parse_range_feature(inner);
    }
    let mut it = inner.iter().copied();
    let name = match it.next() {
        Some(Token::Ident(n)) => n.to_ascii_lowercase(),
        _ => return MediaFeature::Unknown,
    };
    if inner.len() == 1 {
        return boolean_feature(&name); // E107-M5
    }
    if !matches!(it.next(), Some(Token::Colon)) {
        return MediaFeature::Unknown;
    }
    let val = it.next();
    match name.as_str() {
        "min-width" | "max-width" | "min-height" | "max-height" => {
            let Some((px, _)) = media_length(&inner[2..]) else {
                return MediaFeature::Unknown;
            };
            match name.as_str() {
                "min-width" => MediaFeature::MinWidth(px),
                "max-width" => MediaFeature::MaxWidth(px),
                "min-height" => MediaFeature::MinHeight(px),
                "max-height" => MediaFeature::MaxHeight(px),
                _ => unreachable!(),
            }
        }
        "orientation" => match val {
            Some(Token::Ident(o)) if o.eq_ignore_ascii_case("portrait") => {
                MediaFeature::Orientation(Orientation::Portrait)
            }
            Some(Token::Ident(o)) if o.eq_ignore_ascii_case("landscape") => {
                MediaFeature::Orientation(Orientation::Landscape)
            }
            _ => MediaFeature::Unknown,
        },
        // E27-M2: user-preference + interaction features.
        "prefers-color-scheme" => match ident_val(val).as_deref() {
            Some("dark") => MediaFeature::PrefersColorScheme(ColorScheme::Dark),
            Some("light") => MediaFeature::PrefersColorScheme(ColorScheme::Light),
            _ => MediaFeature::Unknown,
        },
        "prefers-reduced-motion" => match ident_val(val).as_deref() {
            Some("reduce") => MediaFeature::PrefersReducedMotion(true),
            Some("no-preference") => MediaFeature::PrefersReducedMotion(false),
            _ => MediaFeature::Unknown,
        },
        "prefers-contrast" => match ident_val(val).as_deref() {
            Some("more") => MediaFeature::PrefersContrast(Contrast::More),
            Some("less") => MediaFeature::PrefersContrast(Contrast::Less),
            Some("no-preference") => MediaFeature::PrefersContrast(Contrast::NoPreference),
            _ => MediaFeature::Unknown,
        },
        // E107-M5: one input device, so `any-*` = the primary one.
        "pointer" | "any-pointer" => match ident_val(val).as_deref() {
            Some("fine") => MediaFeature::Pointer(PointerKind::Fine),
            Some("coarse") => MediaFeature::Pointer(PointerKind::Coarse),
            Some("none") => MediaFeature::Pointer(PointerKind::None),
            _ => MediaFeature::Unknown,
        },
        "hover" | "any-hover" => match ident_val(val).as_deref() {
            Some("hover") => MediaFeature::Hover(true),
            Some("none") => MediaFeature::Hover(false),
            _ => MediaFeature::Unknown,
        },
        // E27-M3 dimensional features. `aspect-ratio` is `<w> [/ <h>]`.
        "min-aspect-ratio" | "max-aspect-ratio" => {
            let w = match val {
                Some(Token::Number(n)) => *n,
                _ => return MediaFeature::Unknown,
            };
            let mut h = 1.0;
            if matches!(it.next(), Some(Token::Delim('/'))) {
                match it.next() {
                    Some(Token::Number(n)) => h = *n,
                    _ => return MediaFeature::Unknown,
                }
            }
            if h == 0.0 {
                return MediaFeature::Unknown;
            }
            let ratio = w / h;
            if name == "min-aspect-ratio" {
                MediaFeature::MinAspectRatio(ratio)
            } else {
                MediaFeature::MaxAspectRatio(ratio)
            }
        }
        "min-resolution" | "max-resolution" => {
            // E107-M5: `dpi` / `dpcm` too.
            let Some(v) = val.and_then(media_resolution_dppx) else {
                return MediaFeature::Unknown;
            };
            if name == "min-resolution" {
                MediaFeature::MinResolution(v)
            } else {
                MediaFeature::MaxResolution(v)
            }
        }
        // E107-M5: discrete features with a fixed value in this engine.
        // shortcut: `scripting` is always `enabled` (scripts may be off in a
        // non-JS render path), pass the real state through `MediaPrefs` if one
        // appears.
        "scripting" => fixed_feature(val, &["enabled"], &["initial-only", "none"]),
        "update" => fixed_feature(val, &["fast"], &["slow", "none"]),
        "overflow-block" => fixed_feature(val, &["scroll"], &["none", "paged", "optional-paged"]),
        "overflow-inline" => fixed_feature(val, &["scroll"], &["none"]),
        "display-mode" => fixed_feature(
            val,
            &["browser"],
            &[
                "fullscreen",
                "standalone",
                "minimal-ui",
                "picture-in-picture",
            ],
        ),
        // E107-M5: every other range feature, `[min-|max-]<name>: <value>`.
        _ => {
            let (base, min, max) = match (name.strip_prefix("min-"), name.strip_prefix("max-")) {
                (Some(b), _) => (b, true, false),
                (_, Some(b)) => (b, false, true),
                _ => (name.as_str(), true, true),
            };
            let Some(axis) = range_axis(base) else {
                return MediaFeature::Unknown;
            };
            let mut i = 2; // past `name :`
            let Some(value) = range_value(axis, inner, &mut i) else {
                return MediaFeature::Unknown;
            };
            if i != inner.len() {
                return MediaFeature::Unknown;
            }
            let b = Some(RangeBound {
                value,
                inclusive: true,
            });
            MediaFeature::Range(RangeFeature {
                axis,
                lower: if min { b } else { None },
                upper: if max { b } else { None },
            })
        }
    }
}

/// E107-M5: a discrete feature's value → `Fixed(true)` for a `yes` keyword,
/// `Fixed(false)` for a `no` one, `Unknown` otherwise.
fn fixed_feature(val: Option<&Token>, yes: &[&str], no: &[&str]) -> MediaFeature {
    match ident_val(val) {
        Some(v) if yes.contains(&v.as_str()) => MediaFeature::Fixed(true),
        Some(v) if no.contains(&v.as_str()) => MediaFeature::Fixed(false),
        _ => MediaFeature::Unknown,
    }
}

/// The lowercased ident text of a feature value token, if it is an ident.
fn ident_val(val: Option<&Token>) -> Option<String> {
    match val {
        Some(Token::Ident(s)) => Some(s.to_ascii_lowercase()),
        _ => None,
    }
}

/// A parsed comparison operator from one or two `<`/`>`/`=` delims.
#[derive(Clone, Copy)]
enum CmpOp {
    Lt,
    Le,
    Gt,
    Ge,
    Eq,
}

/// One operand of a range feature: the queried axis, or a px value.
enum Operand {
    Axis(RangeAxis),
    Value(f32),
}

/// Parse the range-syntax interior (E27-M1). Supports `<feat> <op> <val>`,
/// `<val> <op> <feat>`, and `<val> <op> <feat> <op> <val>`. `Unknown` on any
/// shape/feature/unit we don't model.
fn parse_range_feature(inner: &[&Token]) -> MediaFeature {
    // E107-M5: find the feature first so each value parses in its unit.
    let Some(axis) = inner.iter().find_map(|t| match t {
        Token::Ident(n) => range_axis(&n.to_ascii_lowercase()),
        _ => None,
    }) else {
        return MediaFeature::Unknown;
    };
    let mut i = 0;
    let read_operand = |i: &mut usize| -> Option<Operand> {
        match inner.get(*i).copied() {
            Some(Token::Ident(n)) => {
                *i += 1;
                (range_axis(&n.to_ascii_lowercase()) == Some(axis)).then_some(Operand::Axis(axis))
            }
            Some(_) => range_value(axis, inner, i).map(Operand::Value),
            _ => None,
        }
    };
    let read_op = |i: &mut usize| -> Option<CmpOp> {
        let first = match inner.get(*i).copied() {
            Some(Token::Delim(c @ ('<' | '>' | '='))) => *c,
            _ => return None,
        };
        *i += 1;
        // optional trailing `=` for `<=`/`>=`.
        let eq = matches!(inner.get(*i).copied(), Some(Token::Delim('=')));
        if eq && first != '=' {
            *i += 1;
        }
        Some(match (first, eq) {
            ('<', false) => CmpOp::Lt,
            ('<', true) => CmpOp::Le,
            ('>', false) => CmpOp::Gt,
            ('>', true) => CmpOp::Ge,
            _ => CmpOp::Eq,
        })
    };

    let Some(first) = read_operand(&mut i) else {
        return MediaFeature::Unknown;
    };
    let Some(op1) = read_op(&mut i) else {
        return MediaFeature::Unknown;
    };
    let Some(second) = read_operand(&mut i) else {
        return MediaFeature::Unknown;
    };

    // Three-part form: value op axis op value.
    if i < inner.len() {
        let (Operand::Value(lo), Operand::Axis(axis)) = (&first, &second) else {
            return MediaFeature::Unknown;
        };
        let Some(op2) = read_op(&mut i) else {
            return MediaFeature::Unknown;
        };
        let Some(Operand::Value(hi)) = read_operand(&mut i) else {
            return MediaFeature::Unknown;
        };
        // `lo op1 axis` ⇒ lower bound; `axis op2 hi` ⇒ upper bound.
        let lower = lower_from(*lo, op1);
        let upper = upper_from(hi, op2);
        return MediaFeature::Range(RangeFeature {
            axis: *axis,
            lower,
            upper,
        });
    }

    // Two-part form: either `axis op value` or `value op axis`.
    let (axis, val, op) = match (first, second) {
        (Operand::Axis(a), Operand::Value(v)) => (a, v, op1),
        // `value op axis` ⇒ flip the operator so it reads `axis flip(op) value`.
        (Operand::Value(v), Operand::Axis(a)) => (a, v, flip_op(op1)),
        _ => return MediaFeature::Unknown,
    };
    let (lower, upper) = match op {
        CmpOp::Ge => (
            Some(RangeBound {
                value: val,
                inclusive: true,
            }),
            None,
        ),
        CmpOp::Gt => (
            Some(RangeBound {
                value: val,
                inclusive: false,
            }),
            None,
        ),
        CmpOp::Le => (
            None,
            Some(RangeBound {
                value: val,
                inclusive: true,
            }),
        ),
        CmpOp::Lt => (
            None,
            Some(RangeBound {
                value: val,
                inclusive: false,
            }),
        ),
        CmpOp::Eq => (
            Some(RangeBound {
                value: val,
                inclusive: true,
            }),
            Some(RangeBound {
                value: val,
                inclusive: true,
            }),
        ),
    };
    MediaFeature::Range(RangeFeature { axis, lower, upper })
}

/// A lower bound from `value op axis` (op applies to the value side).
fn lower_from(value: f32, op: CmpOp) -> Option<RangeBound> {
    match op {
        CmpOp::Lt => Some(RangeBound {
            value,
            inclusive: false,
        }),
        CmpOp::Le => Some(RangeBound {
            value,
            inclusive: true,
        }),
        _ => None,
    }
}

/// An upper bound from `axis op value`.
fn upper_from(value: f32, op: CmpOp) -> Option<RangeBound> {
    match op {
        CmpOp::Lt => Some(RangeBound {
            value,
            inclusive: false,
        }),
        CmpOp::Le => Some(RangeBound {
            value,
            inclusive: true,
        }),
        _ => None,
    }
}

/// Flip a comparison so `value op axis` becomes `axis flip(op) value`.
fn flip_op(op: CmpOp) -> CmpOp {
    match op {
        CmpOp::Lt => CmpOp::Gt,
        CmpOp::Le => CmpOp::Ge,
        CmpOp::Gt => CmpOp::Lt,
        CmpOp::Ge => CmpOp::Le,
        CmpOp::Eq => CmpOp::Eq,
    }
}

// --- E6-M2: fold @font-face declarations into a FontFaceRule ---

/// Strip a single pair of matching surrounding quotes (`"…"` or `'…'`) from a
/// `url()`/`format()`/`local()` raw argument; returns it trimmed otherwise.
fn strip_quotes(raw: &str) -> String {
    let t = raw.trim();
    let bytes = t.as_bytes();
    if bytes.len() >= 2 {
        let first = bytes[0];
        if (first == b'"' || first == b'\'') && bytes[bytes.len() - 1] == first {
            return t[1..t.len() - 1].to_string();
        }
    }
    t.to_string()
}

// E42-M3: a `@counter-style` `symbols` list is a sequence of strings and/or
// idents. Collect each as one symbol (quotes already stripped on `Str`).
fn symbol_list(comps: &[Component]) -> Vec<String> {
    comps
        .iter()
        .filter_map(|c| match c {
            Component::Str(s) => Some(s.clone()),
            Component::Keyword(k) => Some(k.clone()),
            Component::Raw(r) => Some(r.clone()),
            _ => None,
        })
        .collect()
}

// E42-M3: `additive-symbols` is a comma list of `<integer> <symbol>` pairs.
// MVP captures them but the formatter does not consume them.
fn additive_symbol_list(comps: &[Component]) -> Vec<(i32, String)> {
    let mut out = Vec::new();
    let mut weight: Option<i32> = None;
    for c in comps {
        match c {
            Component::Number(n) => weight = Some(*n as i32),
            Component::Str(s) | Component::Keyword(s) | Component::Raw(s) => {
                if let Some(w) = weight.take() {
                    out.push((w, s.clone()));
                }
            }
            Component::Comma => weight = None,
            _ => {}
        }
    }
    out
}

// E42-M3: the first string/ident in a descriptor value (for `prefix`/`suffix`).
fn first_string(comps: &[Component]) -> String {
    comps
        .iter()
        .find_map(|c| match c {
            Component::Str(s) => Some(s.clone()),
            Component::Keyword(k) => Some(k.clone()),
            Component::Raw(r) => Some(r.clone()),
            _ => None,
        })
        .unwrap_or_default()
}

/// Fold an `@font-face` declaration list into a `FontFaceRule`. Returns `None`
/// when the required `font-family` or `src` descriptor is missing/empty.
fn fold_font_face(decls: &[Declaration]) -> Option<FontFaceRule> {
    let mut family: Option<String> = None;
    let mut src: Vec<FontSrc> = Vec::new();
    let mut weight: Option<u16> = None;
    let mut style: Option<FontFaceStyle> = None;
    let mut more = FaceDescriptors::default(); // E149-M2

    for d in decls {
        let comps = &d.value.components[..];
        match d.name.as_str() {
            "font-family" => {
                // First quoted string, else the raw value (unquoted ident(s)).
                let name = d
                    .value
                    .components
                    .iter()
                    .find_map(|c| match c {
                        Component::Str(s) => Some(s.clone()),
                        _ => None,
                    })
                    .unwrap_or_else(|| d.value.raw.trim().to_string());
                if !name.is_empty() {
                    family = Some(name);
                }
            }
            "src" => {
                src = parse_src(&d.value.components);
            }
            "font-weight" => {
                more.weight = span(comps, |c| match c {
                    Component::Number(n) => Some(*n),
                    Component::Keyword(k) if k.eq_ignore_ascii_case("bold") => Some(700.0),
                    Component::Keyword(k) if k.eq_ignore_ascii_case("normal") => Some(400.0),
                    _ => None,
                });
                // E149-M2: a range stands for the weight in it next to 400.
                weight = more.weight.map(|(from, to)| 400f32.clamp(from, to) as u16);
            }
            "font-style" => {
                style = d.value.components.iter().find_map(|c| match c {
                    Component::Keyword(k) if k.eq_ignore_ascii_case("italic") => {
                        Some(FontFaceStyle::Italic)
                    }
                    Component::Keyword(k) if k.eq_ignore_ascii_case("oblique") => {
                        Some(FontFaceStyle::Oblique)
                    }
                    Component::Keyword(k) if k.eq_ignore_ascii_case("normal") => {
                        Some(FontFaceStyle::Normal)
                    }
                    _ => None,
                });
                // E149-M2
                more.slant = match (comps, style) {
                    ([_], Some(FontFaceStyle::Normal)) => Some((0.0, 0.0)),
                    ([_, angles @ ..], Some(FontFaceStyle::Oblique)) => span(angles, |c| match c {
                        Component::Dimension { value, unit } if unit == "deg" => Some(*value),
                        Component::Number(0.0) => Some(0.0),
                        _ => None,
                    }),
                    _ => None,
                };
            }
            "font-stretch" => more.stretch = span(comps, |c| match c {
                Component::Keyword(k) => crate::model::font_stretch_keyword(k),
                _ => percent(c),
            }),
            "font-variation-settings" => more.variations = axes(comps),
            "font-feature-settings" => more.features = features(comps),
            "unicode-range" => {
                // An invalid one is as none at all.
                let all: Option<Vec<_>> = d.value.raw.split(',').map(code_points).collect();
                more.unicode_range = all.unwrap_or_default();
            }
            "size-adjust" => more.size_adjust = part(comps),
            "ascent-override" => more.metrics[0] = part(comps),
            "descent-override" => more.metrics[1] = part(comps),
            "line-gap-override" => more.metrics[2] = part(comps),
            // shortcut: the fonts are there when a page is painted, so `font-display`
            // has nothing to say; use it when a page is shown before they are.
            _ => {}
        }
    }

    let family = family?;
    if src.is_empty() {
        return None;
    }
    Some(FontFaceRule {
        family,
        src,
        weight,
        style,
        descriptors: more,
        raw: decls.iter().map(|d| (d.name.clone(), d.value.raw.trim().to_string())).collect(),
    })
}

/// E152-M4: the rule of a `FontFace` of a script, with these descriptors; `None` when one
/// of them is not valid.
pub fn font_face(
    family: &str,
    src: &str,
    descriptors: &[(String, String)],
) -> Option<FontFaceRule> {
    let own = |raw: &str, components| Value { raw: raw.to_string(), components };
    let of = |name: &str, value| Declaration { name: name.into(), value, important: false };
    let mut decls = vec![
        of("font-family", own(family, vec![Component::Str("-".into())])),
        of("src", own(src, parse_component_values(src, true))),
    ];
    for (name, value) in descriptors {
        let value = font_descriptor(name, value)?;
        let components = parse_component_values(&value, true);
        decls.push(of(name, own(&value, components)));
    }
    // (Its own name may be any string.)
    fold_font_face(&decls).map(|rule| FontFaceRule { family: family.into(), ..rule })
}

/// E152-M4: the value of a descriptor of `@font-face` as scripts read it, if it is valid.
pub fn font_descriptor(name: &str, value: &str) -> Option<String> {
    let value = value.trim();
    let comps = parse_component_values(value, true);
    let word = |c: &Component| match c {
        Component::Keyword(k) => Some(k.to_ascii_lowercase()),
        _ => None,
    };
    let only = comps.first().filter(|_| comps.len() == 1).and_then(word);
    let is = |all: &[&str]| only.as_deref().is_some_and(|k| all.contains(&k));
    // `"liga" 1, "wght" 700`: the tags and what is after them.
    let tagged = |number: fn(&Component) -> Option<String>| {
        let one = |group: &[Component]| match group {
            [Component::Str(tag), rest @ ..] if tag.len() == 4 && rest.len() < 2 => {
                let to = rest.first().map(number);
                let to = to.map_or(Some(String::new()), |n| n.map(|n| format!(" {n}")))?;
                Some(format!("\"{tag}\"{}", if to == " 1" { "" } else { &to }))
            }
            _ => None,
        };
        let all: Option<Vec<_>> = comps.split(|c| matches!(c, Component::Comma)).map(one).collect();
        all.map(|a| a.join(", "))
    };
    let lower = || {
        let words: Vec<_> = value.split_ascii_whitespace().collect();
        words.join(" ").to_ascii_lowercase()
    };
    let valid = match name {
        "font-weight" | "font-stretch" | "font-style" if is(&["auto"]) => true,
        "font-weight" => span(&comps, |c| match c {
            Component::Number(n) => Some(*n).filter(|n| (1.0..=1000.0).contains(n)),
            c => word(c).filter(|k| k == "normal" || k == "bold").map(|_| 400.0),
        }).is_some(),
        "font-stretch" => span(&comps, |c| match c {
            Component::Keyword(k) => crate::model::font_stretch_keyword(k),
            _ => percent(c),
        }).is_some(),
        "font-style" => is(&["normal", "italic", "oblique"]) || match &comps[..] {
            [style, angles @ ..] if word(style).as_deref() == Some("oblique") => {
                let angle = |c: &Component| match c {
                    Component::Dimension { value, unit } if unit == "deg" => Some(*value),
                    Component::Number(0.0) => Some(0.0),
                    _ => None,
                };
                span(angles, angle).is_some_and(|(a, b)| a >= -90.0 && b <= 90.0)
            }
            _ => false,
        },
        "unicode-range" => {
            let all: Option<Vec<_>> = value.split(',').map(code_points).collect();
            let one = |&(from, to): &(u32, u32)| match from == to {
                true => format!("U+{from:X}"),
                false => format!("U+{from:X}-{to:X}"),
            };
            return Some(all?.iter().map(one).collect::<Vec<_>>().join(", "));
        }
        "font-feature-settings" if !is(&["normal"]) => {
            return tagged(|c| match c {
                Component::Number(n) if *n >= 0.0 && n.fract() == 0.0 => Some(n.to_string()),
                Component::Keyword(k) if k.eq_ignore_ascii_case("on") => Some("1".into()),
                Component::Keyword(k) if k.eq_ignore_ascii_case("off") => Some("0".into()),
                _ => None,
            });
        }
        "font-variation-settings" if !is(&["normal"]) => {
            return tagged(|c| match c {
                Component::Number(n) => Some(n.to_string()),
                _ => None,
            }).filter(|v| axes(&comps).len() == v.split(',').count());
        }
        "font-display" => is(&["auto", "block", "swap", "fallback", "optional"]),
        "ascent-override" | "descent-override" | "line-gap-override" => {
            is(&["normal"]) || comps.len() == 1 && percent(&comps[0]).is_some()
        }
        "size-adjust" => comps.len() == 1 && percent(&comps[0]).is_some(),
        _ => is(&["normal"]),
    };
    let upright = |v: String| if v == "oblique 0deg" { "normal".into() } else { v };
    valid.then(lower).map(upright)
}

/// E149-M2: one value or two of a descriptor, the lower first.
fn span(comps: &[Component], of: impl Fn(&Component) -> Option<f32>) -> Option<(f32, f32)> {
    let (a, b) = (of(comps.first()?)?, of(comps.last()?)?);
    (comps.len() <= 2).then_some((a.min(b), a.max(b)))
}

fn percent(c: &Component) -> Option<f32> {
    match c {
        Component::Dimension { value, unit } if unit == "%" && *value >= 0.0 => Some(*value),
        _ => None,
    }
}

fn part(comps: &[Component]) -> Option<f32> {
    comps.first().and_then(percent).map(|p| p / 100.0)
}

/// `"wght" 700, "wdth" 75`
fn axes(comps: &[Component]) -> Vec<([u8; 4], f32)> {
    let one = |group: &[Component]| match group {
        [Component::Str(tag), Component::Number(n)] => Some((tag.as_bytes().try_into().ok()?, *n)),
        _ => None,
    };
    comps.split(|c| matches!(c, Component::Comma)).filter_map(one).collect()
}

/// `"smcp", "liga" off, "salt" 2`
fn features(comps: &[Component]) -> Vec<([u8; 4], u32)> {
    let one = |group: &[Component]| {
        let (tag, value) = match group {
            [Component::Str(tag)] => (tag, 1),
            [Component::Str(tag), Component::Number(n)] => (tag, *n as u32),
            [Component::Str(tag), Component::Keyword(k)] => (tag, u32::from(k != "off")),
            _ => return None,
        };
        Some((tag.as_bytes().try_into().ok()?, value))
    };
    comps.split(|c| matches!(c, Component::Comma)).filter_map(one).collect()
}

/// `U+26`, `U+0-7F`, `U+4??`
fn code_points(range: &str) -> Option<(u32, u32)> {
    let range = range.trim();
    let hex = range.strip_prefix("U+").or_else(|| range.strip_prefix("u+"))?;
    let of = |s: &str| u32::from_str_radix(s, 16).ok();
    let (from, to) = match hex.split_once('-') {
        Some((a, b)) => (of(a)?, of(b)?),
        None => (of(&hex.replace('?', "0"))?, of(&hex.replace('?', "F"))?),
    };
    (from <= to && to <= 0x10_FFFF).then_some((from, to))
}

/// The entries of `src` that are valid (CSS Fonts 4 §4.3.1) and of a kind we read:
/// the others do not make it invalid.
fn parse_src(components: &[Component]) -> Vec<FontSrc> {
    components.split(|c| matches!(c, Component::Comma)).filter_map(font_src).collect()
}

/// E152-M1: `url() [format()]? [tech()]?` or `local()`.
fn font_src(entry: &[Component]) -> Option<FontSrc> {
    let call = |c: &Component| match c {
        Component::Function { name, raw_args } => Some((name.clone(), raw_args.trim().to_string())),
        _ => None,
    };
    let calls: Vec<_> = entry.iter().map(call).collect::<Option<_>>()?;
    let quoted = |s: &str| s.starts_with(['"', '\'']);
    let mut rest = calls.iter().map(|(name, args)| (name.as_str(), args.as_str()));
    let mut src = match rest.next()? {
        ("url", url) => FontSrc::Url { url: strip_quotes(url), format: None },
        ("local", name) if !name.is_empty() && (quoted(name) || !css_wide(name)) => {
            FontSrc::Local(strip_quotes(name))
        }
        _ => return None,
    };
    let mut next = rest.next();
    if let (FontSrc::Url { format, .. }, Some(("format", name))) = (&mut src, next) {
        let name = strip_quotes(name).to_ascii_lowercase();
        if !font_format_supported(&name) {
            return None;
        }
        *format = Some(name);
        next = rest.next();
    }
    if let (FontSrc::Url { .. }, Some(("tech", names))) = (&src, next) {
        if !names.split(',').all(|n| font_tech_supported(n.trim())) {
            return None;
        }
        next = rest.next();
    }
    next.is_none().then_some(src)
}

fn css_wide(word: &str) -> bool {
    let all = ["default", "inherit", "initial", "revert", "revert-layer", "revert-rule", "unset"];
    all.iter().any(|w| word.eq_ignore_ascii_case(w))
}

/// E152-M1: what `format()` may name; the names with `-variations` are older ones.
pub fn font_format_supported(name: &str) -> bool {
    let name = name.strip_suffix("-variations").unwrap_or(name);
    matches!(name, "collection" | "opentype" | "truetype" | "woff" | "woff2")
        // What an older draft (and this engine) had.
        || matches!(name, "truetype-collection" | "opentype-collection")
}

/// E152-M1: what `tech()` may name. (Glyphs with colours are not drawn.)
pub fn font_tech_supported(name: &str) -> bool {
    let all = ["features-opentype", "features-aat", "variations"];
    all.iter().any(|t| name.eq_ignore_ascii_case(t))
}

/// E152-M1: `css` of a sheet at `base` with every `url()` in it absolute, for a sheet
/// that is used in a document elsewhere. A `url(#id)` stays: it is of the document.
/// E215-M6: the strings of an `image-set()` that are images become a `url()`.
pub fn absolute_urls(css: &str, join: impl Fn(&str) -> Option<String>) -> String {
    let mut out = String::with_capacity(css.len());
    let mut rest = css;
    let mut done = 0; // of `rest`, copied with the next piece
    let mut set = 0; // how many brackets of an `image-set()` are open
    while let Some(c) = rest[done..].chars().next() {
        let at = &rest[done..];
        let next = match c {
            '/' if at.starts_with("/*") => at[2..].find("*/").map_or(at.len(), |i| i + 4),
            '"' | '\'' if set == 1 => {
                let url = strip_quotes(&at[..string_end(at)]);
                let to = Some(url).filter(|u| !u.is_empty() && !u.contains('\\')).and_then(|u| join(&u));
                if let Some(to) = to {
                    out.push_str(&rest[..done]);
                    out.push_str(&format!("url(\"{}\")", to.replace('"', "%22").replace('\\', "%5C")));
                    (rest, done) = (&at[string_end(at)..], 0);
                    continue;
                }
                string_end(at)
            }
            '"' | '\'' => string_end(at),
            '\\' => 1 + at[1..].chars().next().map_or(0, char::len_utf8),
            '(' => {
                let before = &rest.as_bytes()[..done];
                let name = before.len().checked_sub(9).map(|i| &before[i..]);
                set += i32::from(set > 0 || name.is_some_and(|n| n.eq_ignore_ascii_case(b"image-set")));
                1
            }
            ')' => {
                set = (set - 1).max(0);
                1
            }
            'u' | 'U' if at.get(..4).is_some_and(|w| w.eq_ignore_ascii_case("url(")) => {
                set += i32::from(set > 0);
                let word = |c: char| c.is_alphanumeric() || matches!(c, '-' | '_') || !c.is_ascii();
                let inner = at[4..].trim_start();
                let end = match inner.starts_with(['"', '\'']) {
                    true => string_end(inner),
                    false => inner.find(')').unwrap_or(inner.len()),
                };
                let url = strip_quotes(inner[..end].trim());
                let whole = !rest[..done].ends_with(word) && !url.contains('\\');
                let own = url.is_empty() || url.starts_with('#');
                if let Some(to) = Some(url).filter(|_| whole && !own).and_then(|u| join(&u)) {
                    out.push_str(&rest[..done]);
                    out.push_str("url(\"");
                    out.push_str(&to.replace('"', "%22").replace('\\', "%5C"));
                    out.push('"');
                    (rest, done) = (&inner[end..], 0);
                    continue;
                }
                at.len() - inner.len() + end
            }
            _ => c.len_utf8(),
        };
        done += next;
    }
    out + rest
}

/// E152-M3: the `@font-face` rules of `sheets`, with the URLs `join` makes.
pub fn font_faces(
    sheets: &[Stylesheet],
    join: impl Fn(&str) -> Option<String>,
) -> Vec<FontFaceRule> {
    let mut faces: Vec<_> = sheets.iter().flat_map(|s| &s.font_faces).cloned().collect();
    for src in faces.iter_mut().flat_map(|f| &mut f.src) {
        if let FontSrc::Url { url, .. } = src {
            *url = join(url).unwrap_or_default();
        }
    }
    faces
}

/// Where the string `s` starts with ends.
fn string_end(s: &str) -> usize {
    let quote = s.as_bytes()[0];
    let mut skip = false;
    let end = s.bytes().skip(1).position(|b| !std::mem::take(&mut skip) && {
        skip = b == b'\\';
        b == quote || b == b'\n'
    });
    end.map_or(s.len(), |i| i + 2)
}
