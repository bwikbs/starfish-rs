//! E231-M1: selectors and media queries as the CSSOM writes them (CSSOM 1 §5, §6.7).

use super::*;

/// CSSOM "serialize an identifier" (also `CSS.escape()`).
pub fn escape_ident(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let dash = s.starts_with('-');
    for (i, c) in s.chars().enumerate() {
        match c {
            '\0' => out.push('\u{FFFD}'),
            '\u{1}'..='\u{1f}' | '\u{7f}' => out.push_str(&format!("\\{:x} ", c as u32)),
            '0'..='9' if i == 0 || i == 1 && dash => out.push_str(&format!("\\{:x} ", c as u32)),
            '-' if s.len() == 1 => out.push_str("\\-"),
            c if c >= '\u{80}' || c == '-' || c == '_' || c.is_ascii_alphanumeric() => out.push(c),
            c => out.extend(['\\', c]),
        }
    }
    out
}

/// CSSOM "serialize a string".
pub fn quoted_string(s: &str) -> String {
    let mut out = String::from("\"");
    for c in s.chars() {
        match c {
            '\0' => out.push('\u{FFFD}'),
            '\u{1}'..='\u{1f}' | '\u{7f}' => out.push_str(&format!("\\{:x} ", c as u32)),
            '"' | '\\' => out.extend(['\\', c]),
            c => out.push(c),
        }
    }
    out + "\""
}

/// The selector list `text` in its canonical form. `namespaces`: the prefixes the sheet has
/// declared ("" is the default) with their names. `bare`: with `*|` in place of a prefix,
/// for who does not know them. `nested`: with the `&` that one in a style rule has without
/// saying. `None`: it has an undeclared prefix, or is no selector list
/// at all (what it is made of is not looked at any closer).
pub fn selector_text(text: &str, namespaces: Vec<(String, String)>, bare: bool, nested: bool) -> Option<String> {
    let mut p = selector_parser(text);
    p.namespaces = namespaces.into_iter().collect();
    let w = Writer { p: &p, bare };
    let parts = p.split_top_level_commas(0, p.toks.len() - 1).into_iter().map(|(lo, hi)| {
        let mut toks = p.toks[lo..hi].iter().map(|t| &t.tok);
        let relative = toks.clone().find(|t| **t != Token::Whitespace).is_some_and(|t| matches!(t, Token::Delim('>' | '+' | '~')));
        let own = nested && (relative || !toks.any(|t| *t == Token::Delim('&')));
        Some(format!("{}{}", if own { "& " } else { "" }, w.complex(lo, hi)?))
    });
    Some(parts.collect::<Option<Vec<_>>>()?.join(", "))
}

struct Writer<'a> {
    p: &'a Parser<'a>,
    bare: bool,
}

fn nth_text(Nth { a, b }: Nth) -> String {
    let n = match a {
        0 => return b.to_string(),
        1 => "n".to_string(),
        -1 => "-n".to_string(),
        a => format!("{a}n"),
    };
    if b == 0 { n } else { format!("{n}{b:+}") }
}

impl Writer<'_> {
    fn tok(&self, i: usize, end: usize) -> Option<&Token> {
        self.p.toks[..end].get(i).map(|s| &s.tok)
    }

    fn raw(&self, lo: usize, hi: usize) -> &str {
        if lo < hi { self.p.css[self.p.toks[lo].start..self.p.toks[hi - 1].end].trim() } else { "" }
    }

    /// What is wrong stays as it was written.
    fn list(&self, lo: usize, hi: usize) -> String {
        let parts = self.p.split_top_level_commas(lo, hi).into_iter().map(|(lo, hi)| {
            self.complex(lo, hi).unwrap_or_else(|| self.raw(lo, hi).to_string())
        });
        parts.collect::<Vec<_>>().join(", ")
    }

    fn complex(&self, mut i: usize, hi: usize) -> Option<String> {
        let (mut out, mut between) = (String::new(), None);
        while i < hi {
            match self.tok(i, hi)? {
                Token::Whitespace => {
                    between.get_or_insert(' ');
                    i += 1;
                }
                Token::Delim(c @ ('>' | '+' | '~')) => {
                    if between.is_some_and(|b| b != ' ') {
                        return None;
                    }
                    between = Some(*c);
                    i += 1;
                }
                _ => {
                    match between.take() {
                        Some(' ') if !out.is_empty() => out.push(' '),
                        Some(c) if c != ' ' => {
                            out.push_str(if out.is_empty() { "" } else { " " });
                            out.extend([c, ' ']);
                        }
                        _ => {}
                    }
                    let (text, next) = self.compound(i, hi)?;
                    out += &text;
                    i = next;
                }
            }
        }
        (!out.is_empty() && between.is_none_or(|b| b == ' ')).then_some(out)
    }

    /// The prefix before a name at `i` as it is shown, and how many tokens it is.
    fn prefix(&self, i: usize, hi: usize, attribute: bool) -> Option<(String, usize)> {
        let Some((ns, len)) = self.p.namespace_prefix(i, hi) else { return Some((String::new(), 0)) };
        let ns = ns?;
        let any = matches!(self.tok(i, hi), Some(Token::Delim('*')));
        let default = self.p.namespaces.get("");
        let shown = match self.tok(i, hi)? {
            Token::Delim('|') if attribute => String::new(),
            Token::Delim('|') => "|".into(),
            _ if any && !attribute && default.is_none() && !self.bare => String::new(),
            _ if any || self.bare => "*|".into(),
            _ if !attribute && default == Some(&ns) => String::new(),
            Token::Ident(p) => escape_ident(p) + "|",
            _ => return None,
        };
        Some((shown, len))
    }

    /// The compound selector at `i`, and where it ends.
    fn compound(&self, mut i: usize, hi: usize) -> Option<(String, usize)> {
        let (ns, len) = self.prefix(i, hi, false)?;
        i += len;
        let start = match self.tok(i, hi)? {
            Token::Delim('*') => ns.clone() + "*",
            Token::Ident(_) if self.raw(i, i + 1) == "-" => return None,
            Token::Ident(name) => ns.clone() + &escape_ident(name),
            _ => String::new(),
        };
        i += usize::from(!start.is_empty());
        let mut out = String::new();
        while let Some(t) = self.tok(i, hi) {
            match t {
                Token::Whitespace | Token::Delim('>' | '+' | '~') => break,
                Token::Hash(_) if !ident_start(&self.p.css[self.p.toks[i].start + 1..self.p.toks[i].end]) => return None,
                Token::Hash(id) => out += &format!("#{}", escape_ident(id)),
                Token::Delim('&') => out.push('&'),
                Token::Delim('.') => match self.tok(i + 1, hi)? {
                    Token::Ident(class) => {
                        out += &format!(".{}", escape_ident(class));
                        i += 1;
                    }
                    _ => return None,
                },
                Token::LeftBracket => {
                    let close = self.p.find_bracket_close(i, hi)?;
                    out += &self.attribute(i + 1, close)?;
                    i = close;
                }
                Token::Colon => i = self.pseudo(i + 1, hi, &mut out)?,
                _ => return None,
            }
            i += 1;
        }
        // `*` is implied, but for its namespace.
        let implied = ns.is_empty() && start == "*" && !out.is_empty() && !out.starts_with('&');
        Some((if implied { out } else { start + &out }, i))
    }

    fn attribute(&self, mut lo: usize, hi: usize) -> Option<String> {
        while matches!(self.tok(lo, hi), Some(Token::Whitespace)) {
            lo += 1;
        }
        let a = self.p.parse_attr(lo, hi)?;
        let (ns, len) = self.prefix(lo, hi, true)?;
        let Some(Token::Ident(name)) = self.tok(lo + len, hi) else { return None };
        let op = match a.op {
            AttrOp::Exists => "",
            AttrOp::Equals => "=",
            AttrOp::Includes => "~=",
            AttrOp::DashMatch => "|=",
            AttrOp::Prefix => "^=",
            AttrOp::Suffix => "$=",
            AttrOp::Substring => "*=",
        };
        let value = a.value.as_deref().map(quoted_string).unwrap_or_default();
        let last = (lo..hi).rev().map(|k| &self.p.toks[k].tok).find(|t| !matches!(t, Token::Whitespace));
        let flag = match last {
            Some(Token::Ident(f)) if a.case_insensitive && f.eq_ignore_ascii_case("i") => " i",
            // (`[a=s]` has a value, not a flag.)
            Some(Token::Ident(f)) if f.eq_ignore_ascii_case("s") && self.values(lo + len, hi) > 1 => " s",
            _ => "",
        };
        Some(format!("[{ns}{}{op}{value}{flag}]", escape_ident(name)))
    }

    /// How many words are after the operator of an attribute selector.
    fn values(&self, lo: usize, hi: usize) -> usize {
        let words = self.p.toks[lo + 1..hi].iter();
        words.filter(|s| matches!(s.tok, Token::Ident(_) | Token::Str(_))).count()
    }

    /// What is after the colon before `i`; where its last token is.
    fn pseudo(&self, mut i: usize, hi: usize, out: &mut String) -> Option<usize> {
        let element = matches!(self.tok(i, hi), Some(Token::Colon));
        i += usize::from(element);
        out.push_str(if element { "::" } else { ":" });
        match self.tok(i, hi)? {
            Token::Ident(name) => {
                let name = name.to_ascii_lowercase();
                if !element && matches!(&*name, "before" | "after" | "first-letter" | "first-line") {
                    out.push(':');
                }
                *out += &escape_ident(&name);
                Some(i)
            }
            Token::Function(name) => {
                let close = self.p.find_paren_close(i, hi)?;
                let (name, lo) = (name.to_ascii_lowercase(), i + 1);
                let args = match &*name {
                    "is" | "where" | "not" | "has" | "matches" | "host" | "host-context" | "slotted" | "-webkit-any" => {
                        self.list(lo, close)
                    }
                    "nth-child" | "nth-last-child" | "nth-of-type" | "nth-last-of-type" => {
                        let of = self.p.find_of(lo, close);
                        let nth = nth_text(self.p.parse_nth(lo, of.unwrap_or(close))?);
                        match of {
                            Some(of) => format!("{nth} of {}", self.list(of + 1, close)),
                            None => nth,
                        }
                    }
                    _ => self.words(lo, close),
                };
                *out += &format!("{name}({args})");
                Some(close)
            }
            _ => None,
        }
    }

    /// Names, strings and commas with one space between them.
    fn words(&self, lo: usize, hi: usize) -> String {
        let mut out = String::new();
        let mut gap = false;
        for i in lo..hi {
            let word = match &self.p.toks[i].tok {
                Token::Whitespace => {
                    gap = true;
                    continue;
                }
                Token::Comma => ",".to_string(),
                Token::Ident(name) => escape_ident(name),
                Token::Str(s) => quoted_string(s),
                _ => self.raw(i, i + 1).to_string(),
            };
            if (gap || out.ends_with(',')) && !out.is_empty() && word != "," {
                out.push(' ');
            }
            gap = false;
            out += &word;
        }
        out
    }
}

/// The media query list `text` in its canonical form.
// shortcut: of what is wrong only an empty query and one without a type or a condition are
// "not all"; check the features when a page reads them back.
pub fn media_text(text: &str) -> String {
    let p = selector_parser(text);
    let end = p.toks.len() - 1;
    if p.toks[..end].iter().all(|t| t.tok == Token::Whitespace) {
        return String::new();
    }
    let w = Writer { p: &p, bare: false };
    let queries = p.split_top_level_commas(0, end).into_iter().map(|(lo, hi)| {
        let text = w.media_query(lo, hi);
        let rest = text.strip_prefix("all and ").filter(|r| !r.starts_with("all"));
        rest.map(str::to_string).unwrap_or(text)
    });
    queries.collect::<Vec<_>>().join(", ")
}

impl Writer<'_> {
    fn media_query(&self, lo: usize, hi: usize) -> String {
        let toks = || (lo..hi).filter(|&i| self.p.toks[i].tok != Token::Whitespace);
        let word = |i: Option<usize>| match i.map(|i| &self.p.toks[i].tok) {
            Some(Token::Ident(w)) => Some(w.to_ascii_lowercase()),
            _ => None,
        };
        let first = word(toks().next());
        let negated = matches!(first.as_deref(), Some("not" | "only"));
        let kind = if negated { word(toks().nth(1)) } else { first };
        let group = |i: Option<usize>| i.is_some_and(|i| matches!(self.p.toks[i].tok, Token::LeftParen | Token::Function(_)));
        let opens = group(toks().nth(usize::from(negated)));
        if !opens && kind.is_none_or(|k| matches!(&*k, "and" | "or" | "not" | "only" | "layer")) {
            return "not all".into();
        }
        let mut out = String::new();
        // What is open: whether names there are those of features.
        let mut open: Vec<bool> = Vec::new();
        let mut gap = false;
        for i in lo..hi {
            let text = match &self.p.toks[i].tok {
                Token::Whitespace => {
                    gap = true;
                    continue;
                }
                // (A custom property's name keeps its case.)
                Token::Ident(w) if !w.starts_with("--") && open.last().copied().unwrap_or(true) => escape_ident(&w.to_ascii_lowercase()),
                Token::Dimension { .. } => self.raw(i, i + 1).to_ascii_lowercase(),
                _ => self.raw(i, i + 1).to_string(),
            };
            let t = &self.p.toks[i].tok;
            let sign = matches!(t, Token::Delim('<' | '>' | '=' | '/'));
            let joined = text == "=" && out.ends_with(['<', '>']);
            let after = gap || out.ends_with([':', '<', '>', '=', '/']);
            if (after || sign) && !out.is_empty() && !out.ends_with(['(', ' ']) && !joined
                && !matches!(t, Token::RightParen | Token::Colon | Token::Comma)
            {
                out.push(' ');
            }
            match t {
                Token::LeftParen => open.push(true),
                Token::Function(_) => open.push(false),
                Token::RightParen => drop(open.pop()),
                _ => {}
            }
            gap = false;
            out += &text;
        }
        out.extend(open.iter().map(|_| ')'));
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plain(s: &str) -> Option<String> {
        selector_text(s, Vec::new(), false, false)
    }

    #[test]
    fn selectors_are_written_in_one_way() {
        for (from, to) in [
            (" a>b ,  c+d  e ", "a > b, c + d e"),
            ("*.a, *|*#i, *", ".a, #i, *"),
            ("|e, *|e", "|e, e"),
            (":BEFORE, a:After", "::before, a::after"),
            (":nth-child( even ), :nth-child(3n - 0), :nth-last-child(+1n+5 OF a>b)", ":nth-child(2n), :nth-child(3n), :nth-last-child(n+5 of a > b)"),
            ("[ a = 'b\"' I ], [a=s], [a=b S], [*|x], [|x]", "[a=\"b\\\"\" i], [a=\"s\"], [a=\"b\" s], [*|x], [x]"),
            ("[\\30zonk], .\\31 a, \\*", "[\\30 zonk], .\\31 a, \\*"),
            (":is(!& .foo,.b), :not( a>b )", ":is(!& .foo, .b), :not(a > b)"),
            ("::part( a  b ), :lang(en , \"de\")", "::part(a b), :lang(en, \"de\")"),
            ("> a", "> a"),
        ] {
            assert_eq!(plain(from).as_deref(), Some(to), "{from}");
        }
        for bad in ["", "a,", "a > > b", "a >", "x|e", "[x|a]", "#1", "a%", ".", "a:", "-"] {
            assert_eq!(plain(bad), None, "{bad}");
        }
        let ns = || vec![(String::new(), "d".to_string()), ("p".into(), "u".into()), ("q".into(), "d".into())];
        let with = |s, bare| selector_text(s, ns(), bare, false).unwrap();
        assert_eq!(with("p|a, q|a, *|a, |a, p|*.c, q|*.c, [p|b]", false), "p|a, a, *|a, |a, p|*.c, .c, [p|b]");
        assert_eq!(with("p|a, p|*.c, [p|b]", true), "*|a, *|*.c, [*|b]");
        assert_eq!(selector_text(".b, > a, p &", Vec::new(), false, true).unwrap(), "& .b, & > a, p &");
    }

    /// E234-M1
    #[test]
    fn selectors_of_view_transitions() {
        for (s, ok) in [
            ("::view-transition", true),
            ("html::view-transition-group(*.a.b)", true),
            ("::view-transition-old(.a)", true),
            ("::view-transition-new( x ):only-child", true),
            (":root:active-view-transition-type(a, b)", true),
            ("::view-transition(x)", false),
            ("::view-transition:only-child", false),
            ("::view-transition-group", false),
            ("::view-transition-group()", false),
            ("::view-transition-group(* .a)", false),
            ("::view-transition-group(default)", false),
            ("::view-transition-old(x):hover", false),
            (":not(::view-transition)", false),
        ] {
            assert_eq!(crate::parser::parse_selectors(s).is_some(), ok, "{s}");
        }
    }

    #[test]
    fn media_queries_are_written_in_one_way() {
        for (from, to) in [
            ("", ""),
            ("spEech", "speech"),
            ("all and (COLOR)", "(color)"),
            ("not all and (color)", "not all and (color)"),
            ("SCREEN  and ( MIN-width :480PX ),print", "screen and (min-width: 480px), print"),
            ("(width>=1px) and (1px<height < 2px)", "(width >= 1px) and (1px < height < 2px)"),
            ("(min-aspect-ratio:16/9)", "(min-aspect-ratio: 16 / 9)"),
            ("(--Foo: BAR)", "(--Foo: bar)"),
            ("screen, , and", "screen, not all, not all"),
        ] {
            assert_eq!(media_text(from), to, "{from}");
        }
    }
}
