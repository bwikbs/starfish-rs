//! E157-M2: XPath 1.0 (<https://www.w3.org/TR/1999/REC-xpath-19991116/>) over the
//! document, for `document.evaluate()` and `XPathEvaluator` (`xpath.js`).
//!
//! In an HTML document a name without a prefix is one of HTML and its case does not
//! count, as browsers have it (DOM §8.3).

use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};

use boa_engine::object::builtins::JsArray;
use boa_engine::object::ObjectInitializer;
use boa_engine::{js_string, Context, JsObject, JsResult, JsValue, NativeFunction, Source};
use starfish_dom::{Document, NodeId, NodeKind};

use super::members::str_val;
use super::node::arg_str;
use super::{members, wrap_node, NodeHandle};

const XHTML: &str = "http://www.w3.org/1999/xhtml";
/// How deep an expression may be in itself.
const DEEP: u32 = 200;

// --- The expression ---

#[derive(Clone, Copy, PartialEq, Debug)]
enum Op {
    Or,
    And,
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
    Add,
    Sub,
    Mul,
    Div,
    Mod,
    Union,
}

/// The operators that bind alike, the loosest first.
const LEVELS: [&[Op]; 7] = [
    &[Op::Or],
    &[Op::And],
    &[Op::Eq, Op::Ne],
    &[Op::Lt, Op::Le, Op::Gt, Op::Ge],
    &[Op::Add, Op::Sub],
    &[Op::Mul, Op::Div, Op::Mod],
    &[Op::Union],
];

#[derive(Debug)]
enum Expr {
    /// `a op b op c`, from the left.
    Chain(Box<Expr>, Vec<(Op, Expr)>),
    Negative(Box<Expr>),
    Text(String),
    Number(f64),
    Call(&'static str, Vec<Expr>),
    /// From the root, from what an expression gives, or from the context.
    Path(Start, Vec<Step>),
}

#[derive(Debug)]
enum Start {
    Root,
    Context,
    /// With its predicates.
    Of(Box<Expr>, Vec<Expr>),
}

#[derive(Debug)]
struct Step {
    axis: Axis,
    test: Test,
    predicates: Vec<Expr>,
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Axis {
    Ancestor,
    AncestorOrSelf,
    Attribute,
    Child,
    Descendant,
    DescendantOrSelf,
    Following,
    FollowingSibling,
    Namespace,
    Parent,
    Preceding,
    PrecedingSibling,
    Itself,
}

const AXES: [(&str, Axis); 13] = [
    ("ancestor", Axis::Ancestor),
    ("ancestor-or-self", Axis::AncestorOrSelf),
    ("attribute", Axis::Attribute),
    ("child", Axis::Child),
    ("descendant", Axis::Descendant),
    ("descendant-or-self", Axis::DescendantOrSelf),
    ("following", Axis::Following),
    ("following-sibling", Axis::FollowingSibling),
    ("namespace", Axis::Namespace),
    ("parent", Axis::Parent),
    ("preceding", Axis::Preceding),
    ("preceding-sibling", Axis::PrecedingSibling),
    ("self", Axis::Itself),
];

#[derive(Debug)]
enum Test {
    /// (An index of the namespaces given, the local name.) `None`: any.
    Name(Option<usize>, Option<String>),
    Node,
    Text,
    Comment,
    Instruction(Option<String>),
}

/// The functions, and how many arguments they take.
const FUNCTIONS: [(&str, usize, usize); 27] = [
    ("last", 0, 0),
    ("position", 0, 0),
    ("count", 1, 1),
    ("id", 1, 1),
    ("local-name", 0, 1),
    ("namespace-uri", 0, 1),
    ("name", 0, 1),
    ("string", 0, 1),
    ("concat", 2, usize::MAX),
    ("starts-with", 2, 2),
    ("contains", 2, 2),
    ("substring-before", 2, 2),
    ("substring-after", 2, 2),
    ("substring", 2, 3),
    ("string-length", 0, 1),
    ("normalize-space", 0, 1),
    ("translate", 3, 3),
    ("boolean", 1, 1),
    ("not", 1, 1),
    ("true", 0, 0),
    ("false", 0, 0),
    ("lang", 1, 1),
    ("number", 0, 1),
    ("sum", 1, 1),
    ("floor", 1, 1),
    ("ceiling", 1, 1),
    ("round", 1, 1),
];

// --- Reading it ---

#[derive(Clone, PartialEq, Debug)]
enum Token {
    /// `( ) [ ] . .. @ , :: / // $`
    Sign(&'static str),
    Op(Op),
    /// A prefix and a local name (`*`: any).
    Name(Option<String>, String),
    Text(String),
    Number(f64),
}

const fn is_space(c: char) -> bool {
    matches!(c, ' ' | '\t' | '\r' | '\n')
}

fn name_len(s: &str) -> usize {
    let first = s.chars().next().is_some_and(|c| c.is_alphabetic() || c == '_');
    let end = |c: char| !(c.is_alphanumeric() || matches!(c, '-' | '_' | '.' | '\u{b7}'));
    if first { s.find(end).unwrap_or(s.len()) } else { 0 }
}

fn tokens(mut s: &str) -> Option<Vec<Token>> {
    const SIGNS: [&str; 12] = ["::", "//", "..", "(", ")", "[", "]", "@", ",", "/", ".", "$"];
    const OPS: [(&str, Op); 9] = [
        ("!=", Op::Ne),
        ("<=", Op::Le),
        (">=", Op::Ge),
        ("=", Op::Eq),
        ("<", Op::Lt),
        (">", Op::Gt),
        ("+", Op::Add),
        ("-", Op::Sub),
        ("|", Op::Union),
    ];
    let mut out: Vec<Token> = Vec::new();
    loop {
        s = s.trim_start_matches(is_space);
        let Some(c) = s.chars().next() else { return Some(out) };
        // §3.7: after an operand `*` and names are operators.
        let operand = !matches!(
            out.last(),
            None | Some(Token::Op(_) | Token::Sign("@" | "::" | "(" | "[" | "," | "/" | "//" | "$"))
        );
        let digits = |s: &str| s.bytes().take_while(u8::is_ascii_digit).count();
        let number = match digits(s) {
            0 if c == '.' => Some(1 + digits(&s[1..])).filter(|&n| n > 1),
            0 => None,
            n if s[n..].starts_with('.') => Some(n + 1 + digits(&s[n + 1..])),
            n => Some(n),
        };
        let (token, len) = if let Some(n) = number {
            (Token::Number(s[..n].parse().ok()?), n)
        } else if matches!(c, '"' | '\'') {
            let end = s[1..].find(c)?;
            (Token::Text(s[1..=end].to_string()), end + 2)
        } else if let Some(sign) = SIGNS.into_iter().find(|&t| s.starts_with(t)) {
            (Token::Sign(sign), sign.len())
        } else if let Some((text, op)) = OPS.into_iter().find(|o| s.starts_with(o.0)) {
            (Token::Op(op), text.len())
        } else if c == '*' {
            (if operand { Token::Op(Op::Mul) } else { Token::Name(None, "*".into()) }, 1)
        } else {
            let n = Some(name_len(s)).filter(|&n| n > 0)?;
            let (name, rest) = s.split_at(n);
            let op = [("or", Op::Or), ("and", Op::And), ("div", Op::Div), ("mod", Op::Mod)];
            if operand {
                (Token::Op(op.into_iter().find(|o| o.0 == name)?.1), n)
            } else if let Some(local) = rest.strip_prefix(':').filter(|r| !r.starts_with(':')) {
                let len = if local.starts_with('*') { 1 } else { name_len(local) };
                if len == 0 {
                    return None;
                }
                (Token::Name(Some(name.into()), local[..len].into()), n + 1 + len)
            } else {
                (Token::Name(None, name.into()), n)
            }
        };
        out.push(token);
        s = &s[len..];
    }
}

struct Parser {
    tokens: Vec<Token>,
    at: usize,
    depth: u32,
    /// The prefixes, in the order they are met.
    prefixes: Vec<String>,
}

impl Parser {
    fn peek(&self) -> Option<&Token> {
        self.tokens.get(self.at)
    }

    fn sign(&mut self, sign: &str) -> bool {
        let found = matches!(self.peek(), Some(Token::Sign(s)) if *s == sign);
        self.at += usize::from(found);
        found
    }

    fn expr(&mut self) -> Option<Expr> {
        self.depth += 1;
        let out = if self.depth > DEEP { None } else { self.chain(0) };
        self.depth -= 1;
        out
    }

    fn chain(&mut self, level: usize) -> Option<Expr> {
        let Some(ops) = LEVELS.get(level) else { return self.path() };
        // `-` binds looser than `|` and tighter than the rest.
        let mut signs = 0;
        while level == LEVELS.len() - 1 && self.peek() == Some(&Token::Op(Op::Sub)) {
            self.at += 1;
            signs += 1;
        }
        let first = self.chain(level + 1)?;
        let mut more = Vec::new();
        while let Some(&Token::Op(op)) = self.peek().filter(|t| matches!(t, Token::Op(op) if ops.contains(op))) {
            self.at += 1;
            more.push((op, self.chain(level + 1)?));
        }
        let mut out = if more.is_empty() { first } else { Expr::Chain(Box::new(first), more) };
        if signs > 0 {
            out = Expr::Negative(Box::new(out));
            if signs % 2 == 0 {
                out = Expr::Negative(Box::new(out));
            }
        }
        Some(out)
    }

    fn predicates(&mut self) -> Option<Vec<Expr>> {
        let mut out = Vec::new();
        while self.sign("[") {
            out.push(self.expr()?);
            if !self.sign("]") {
                return None;
            }
        }
        Some(out)
    }

    fn path(&mut self) -> Option<Expr> {
        let every = || Step { axis: Axis::DescendantOrSelf, test: Test::Node, predicates: Vec::new() };
        let mut steps = Vec::new();
        let start = if self.sign("//") {
            steps.push(every());
            steps.push(self.step()?);
            Start::Root
        } else if self.sign("/") {
            // (`/` alone is the root.)
            if !matches!(self.peek(), Some(Token::Name(..) | Token::Sign("." | ".." | "@"))) {
                return Some(Expr::Path(Start::Root, steps));
            }
            steps.push(self.step()?);
            Start::Root
        } else if let Some(first) = self.primary()? {
            let predicates = self.predicates()?;
            if predicates.is_empty() && !matches!(self.peek(), Some(Token::Sign("/" | "//"))) {
                return Some(first);
            }
            Start::Of(Box::new(first), predicates)
        } else {
            steps.push(self.step()?);
            Start::Context
        };
        loop {
            if self.sign("//") {
                steps.push(every());
            } else if !self.sign("/") {
                return Some(Expr::Path(start, steps));
            }
            steps.push(self.step()?);
        }
    }

    /// What is no path; `Some(None)`: a step is there.
    #[allow(clippy::option_option)]
    fn primary(&mut self) -> Option<Option<Expr>> {
        let next = self.tokens.get(self.at + 1);
        let out = match self.peek()?.clone() {
            Token::Text(t) => Expr::Text(t),
            Token::Number(n) => Expr::Number(n),
            Token::Sign("$") => {
                // As in browsers: there are no variables, and none is an error.
                self.at += 1;
                let Some(Token::Name(..)) = self.peek() else { return None };
                Expr::Text(String::new())
            }
            Token::Sign("(") => {
                self.at += 1;
                let inner = self.expr()?;
                return self.sign(")").then_some(Some(inner));
            }
            Token::Name(None, name)
                if next == Some(&Token::Sign("("))
                    && !matches!(&*name, "node" | "text" | "comment" | "processing-instruction") =>
            {
                let (name, least, most) = FUNCTIONS.into_iter().find(|f| f.0 == name)?;
                self.at += 2;
                let mut args = Vec::new();
                while !self.sign(")") {
                    if !args.is_empty() && !self.sign(",") {
                        return None;
                    }
                    args.push(self.expr()?);
                }
                return (least..=most).contains(&args.len()).then_some(Some(Expr::Call(name, args)));
            }
            _ => return Some(None),
        };
        self.at += 1;
        Some(Some(out))
    }

    fn step(&mut self) -> Option<Step> {
        for (sign, axis) in [("..", Axis::Parent), (".", Axis::Itself)] {
            if self.sign(sign) {
                return Some(Step { axis, test: Test::Node, predicates: Vec::new() });
            }
        }
        let at = self.sign("@");
        let axis = match (self.peek(), self.tokens.get(self.at + 1)) {
            _ if at => Axis::Attribute,
            (Some(Token::Name(None, name)), Some(Token::Sign("::"))) => {
                let axis = AXES.into_iter().find(|a| a.0 == name)?.1;
                self.at += 2;
                axis
            }
            _ => Axis::Child,
        };
        let Some(Token::Name(prefix, name)) = self.peek().cloned() else { return None };
        self.at += 1;
        let test = if prefix.is_none() && self.sign("(") {
            let test = match &*name {
                "node" => Test::Node,
                "text" => Test::Text,
                "comment" => Test::Comment,
                "processing-instruction" => Test::Instruction(match self.peek().cloned() {
                    Some(Token::Text(target)) => {
                        self.at += 1;
                        Some(target)
                    }
                    _ => None,
                }),
                _ => return None,
            };
            if !self.sign(")") {
                return None;
            }
            test
        } else {
            let prefix = prefix.map(|p| {
                self.prefixes.push(p);
                self.prefixes.len() - 1
            });
            Test::Name(prefix, (name != "*").then_some(name))
        };
        Some(Step { axis, test, predicates: self.predicates()? })
    }
}

/// The expression and the prefixes in it, or `None`: it is not one.
fn parse(text: &str) -> Option<(Expr, Vec<String>)> {
    let mut p = Parser { tokens: tokens(text)?, at: 0, depth: 0, prefixes: Vec::new() };
    let expr = p.expr()?;
    (p.at == p.tokens.len()).then_some((expr, p.prefixes))
}

// --- What it gives ---

/// A node: attributes are by their place in the element.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Item {
    Node(NodeId),
    Attr(NodeId, usize),
}

enum Value {
    Nodes(Vec<Item>),
    Bool(bool),
    Number(f64),
    Text(String),
}

/// There are nodes where they are needed, or it is no node-set.
struct NotNodes;

type Found<T> = Result<T, NotNodes>;

fn to_text(n: f64) -> String {
    match n {
        _ if n.is_infinite() => if n > 0.0 { "Infinity" } else { "-Infinity" }.into(),
        0.0 => "0".into(),
        _ => n.to_string(),
    }
}

fn to_number(s: &str) -> f64 {
    let s = s.trim_matches(is_space);
    let digits = s.strip_prefix('-').unwrap_or(s);
    let plain = digits.bytes().all(|b| b.is_ascii_digit() || b == b'.') && digits.bytes().any(|b| b.is_ascii_digit());
    if plain { s.parse().unwrap_or(f64::NAN) } else { f64::NAN }
}

/// Where an expression is evaluated.
#[derive(Clone, Copy)]
struct Place {
    item: Item,
    position: usize,
    size: usize,
}

struct Eval<'a> {
    doc: &'a Document,
    html: bool,
    /// Of the prefixes of the expression.
    namespaces: Vec<String>,
    /// The namespace of an attribute, "" for none.
    attr_ns: &'a dyn Fn(NodeId, &str) -> String,
    /// The namespace and local name of an element.
    names: &'a dyn Fn(NodeId) -> (String, String),
    /// Where each node of the tree is, once it is asked for.
    order: std::cell::OnceCell<HashMap<NodeId, usize>>,
}

impl Eval<'_> {
    /// The parent; a shadow root has none.
    fn up(&self, n: NodeId) -> Option<NodeId> {
        self.doc.parent(n).filter(|_| !matches!(self.doc.kind(n), NodeKind::ShadowRoot(_)))
    }

    fn root(&self, n: NodeId) -> NodeId {
        std::iter::successors(Some(n), |&n| self.up(n)).last().unwrap_or(n)
    }

    /// The next node of the tree of `top` in tree order.
    fn next(&self, n: NodeId, top: NodeId) -> Option<NodeId> {
        self.doc.first_child(n).or_else(|| self.after(n, top))
    }

    /// The next one that is not in `n`.
    fn after(&self, n: NodeId, top: NodeId) -> Option<NodeId> {
        let mut up = std::iter::successors(Some(n), |&n| self.up(n)).take_while(|&n| n != top);
        up.find_map(|n| self.doc.next_sibling(n))
    }

    fn attr(&self, el: NodeId, i: usize) -> Option<&starfish_dom::Attr> {
        match self.doc.kind(el) {
            NodeKind::Element(e) => e.attrs.get(i),
            _ => None,
        }
    }

    /// In tree order, each once.
    fn sort(&self, items: &mut Vec<Item>) {
        if items.len() < 2 {
            return;
        }
        let mut seen = HashSet::with_capacity(items.len());
        items.retain(|&i| seen.insert(i));
        let (Item::Node(some) | Item::Attr(some, _)) = items[0];
        let order = self.order.get_or_init(|| {
            let top = self.root(some);
            std::iter::successors(Some(top), |&n| self.next(n, top)).zip(0..).collect()
        });
        let key = |i: &Item| match *i {
            Item::Node(n) => (order.get(&n).copied(), 0),
            Item::Attr(n, a) => (order.get(&n).copied(), a + 1),
        };
        if !items.is_sorted_by_key(key) {
            items.sort_by_key(key);
        }
    }

    fn text_of(&self, item: Item) -> String {
        match item {
            Item::Attr(n, i) => self.attr(n, i).map_or(String::new(), |a| a.value.clone()),
            Item::Node(n) => match self.doc.kind(n) {
                NodeKind::Text(t) | NodeKind::Comment(t) | NodeKind::ProcessingInstruction(_, t) => t.clone(),
                _ => {
                    let mut out = String::new();
                    for n in std::iter::successors(Some(n), |&at| self.next(at, n)) {
                        if let NodeKind::Text(t) = self.doc.kind(n) {
                            out.push_str(t);
                        }
                    }
                    out
                }
            },
        }
    }

    /// (Namespace, prefix, local name.)
    fn name_of(&self, item: Item) -> (String, Option<String>, String) {
        let split = |name: &str| match name.split_once(':') {
            Some((p, l)) => (Some(p.to_string()), l.to_string()),
            None => (None, name.to_string()),
        };
        match item {
            Item::Attr(n, i) => {
                let Some(a) = self.attr(n, i) else { return Default::default() };
                let ns = (self.attr_ns)(n, &a.name);
                let (p, l) = if ns.is_empty() { (None, a.name.clone()) } else { split(&a.name) };
                (ns, p, l)
            }
            Item::Node(n) => match self.doc.kind(n) {
                NodeKind::Element(e) => {
                    let (ns, local) = (self.names)(n);
                    let prefix = e.name.strip_suffix(&local).and_then(|p| p.strip_suffix(':'));
                    (ns, prefix.map(Into::into), local)
                }
                NodeKind::ProcessingInstruction(target, _) => (String::new(), None, target.clone()),
                _ => Default::default(),
            },
        }
    }

    /// What is on `axis` from `item`, the nearest first.
    fn along(&self, axis: Axis, item: Item, out: &mut Vec<Item>) {
        let doc = self.doc;
        // (The type of a document is no node here.)
        let add = |n: NodeId| {
            if !matches!(doc.kind(n), NodeKind::Doctype(_)) {
                out.push(Item::Node(n));
            }
        };
        let up = |n: NodeId| std::iter::successors(self.up(n), |&n| self.up(n));
        match (axis, item) {
            (Axis::Itself, _) => out.push(item),
            (Axis::Namespace, _) => {}
            (Axis::Parent | Axis::Ancestor | Axis::AncestorOrSelf, Item::Attr(n, _)) => {
                if axis == Axis::AncestorOrSelf {
                    out.push(item);
                }
                out.push(Item::Node(n));
                if axis != Axis::Parent {
                    out.extend(up(n).map(Item::Node));
                }
            }
            (Axis::Following, Item::Attr(n, _)) => {
                let top = self.root(n);
                std::iter::successors(self.next(n, top), |&n| self.next(n, top)).for_each(add);
            }
            (Axis::Preceding, Item::Attr(n, _)) => self.along(axis, Item::Node(n), out),
            (Axis::DescendantOrSelf, Item::Attr(..)) => out.push(item),
            (_, Item::Attr(..)) => {}
            (Axis::Parent, Item::Node(n)) => out.extend(self.up(n).map(Item::Node)),
            (Axis::Ancestor, Item::Node(n)) => out.extend(up(n).map(Item::Node)),
            (Axis::AncestorOrSelf, Item::Node(n)) => {
                out.push(item);
                out.extend(up(n).map(Item::Node));
            }
            (Axis::Attribute, Item::Node(n)) => {
                if let NodeKind::Element(e) = doc.kind(n) {
                    let declares = |name: &str| name == "xmlns" || name.starts_with("xmlns:");
                    let shown = e.attrs.iter().enumerate().filter(|(_, a)| !declares(&a.name));
                    out.extend(shown.map(|(i, _)| Item::Attr(n, i)));
                }
            }
            (Axis::Child, Item::Node(n)) => {
                std::iter::successors(doc.first_child(n), |&n| doc.next_sibling(n)).for_each(add);
            }
            (Axis::Descendant, Item::Node(n)) => {
                std::iter::successors(self.next(n, n), |&at| self.next(at, n)).for_each(add);
            }
            (Axis::DescendantOrSelf, Item::Node(n)) => {
                std::iter::successors(Some(n), |&at| self.next(at, n)).for_each(add);
            }
            (Axis::Following, Item::Node(n)) => {
                let top = self.root(n);
                std::iter::successors(self.after(n, top), |&n| self.next(n, top)).for_each(add);
            }
            (Axis::FollowingSibling, Item::Node(n)) => {
                std::iter::successors(doc.next_sibling(n), |&n| doc.next_sibling(n)).for_each(add);
            }
            (Axis::PrecedingSibling, Item::Node(n)) => {
                std::iter::successors(doc.prev_sibling(n), |&n| doc.prev_sibling(n)).for_each(add);
            }
            (Axis::Preceding, Item::Node(n)) => {
                let (top, over) = (self.root(n), up(n).collect::<HashSet<_>>());
                let before = std::iter::successors(Some(top), |&n| self.next(n, top)).take_while(|&at| at != n);
                let before: Vec<_> = before.filter(|n| !over.contains(n)).collect();
                before.into_iter().rev().for_each(add);
            }
        }
    }

    fn passes(&self, test: &Test, axis: Axis, item: Item) -> bool {
        let kind = match item {
            Item::Node(n) => Some(self.doc.kind(n)),
            Item::Attr(..) => None,
        };
        let (prefix, local) = match test {
            Test::Node => return true,
            Test::Text => return matches!(kind, Some(NodeKind::Text(_))),
            Test::Comment => return matches!(kind, Some(NodeKind::Comment(_))),
            Test::Instruction(target) => {
                return matches!(kind, Some(NodeKind::ProcessingInstruction(t, _)) if target.as_ref().is_none_or(|w| w == t))
            }
            Test::Name(prefix, local) => (prefix, local),
        };
        let attribute = matches!(item, Item::Attr(..));
        if attribute != (axis == Axis::Attribute) || !attribute && !matches!(kind, Some(NodeKind::Element(_))) {
            return false; // not of the kind the axis is about
        }
        if prefix.is_none() && local.is_none() {
            return true;
        }
        let (ns, _, name) = self.name_of(item);
        let of_html = match item {
            Item::Attr(n, _) => ns.is_empty() && (self.names)(n).0 == XHTML,
            Item::Node(_) => ns == XHTML,
        };
        let loose = self.html && of_html;
        let space = match prefix {
            Some(i) => self.namespaces.get(*i).is_some_and(|w| *w == ns),
            None => ns.is_empty() || loose,
        };
        space && local.as_ref().is_none_or(|l| if loose { l.eq_ignore_ascii_case(&name) } else { *l == name })
    }

    /// Those of `items`, the nearest first, that all predicates hold for.
    fn filter(&self, mut items: Vec<Item>, predicates: &[Expr]) -> Found<Vec<Item>> {
        for p in predicates {
            let size = items.len();
            let mut kept = Vec::new();
            for (i, item) in items.into_iter().enumerate() {
                let place = Place { item, position: i + 1, size };
                let holds = match self.value(p, place)? {
                    Value::Number(n) => n == place.position as f64,
                    v => self.bool_of(&v),
                };
                if holds {
                    kept.push(item);
                }
            }
            items = kept;
        }
        Ok(items)
    }

    fn walk(&self, start: Vec<Item>, steps: &[Step]) -> Found<Vec<Item>> {
        let mut items = start;
        for step in steps {
            let mut next = Vec::new();
            for &item in &items {
                let mut there = Vec::new();
                self.along(step.axis, item, &mut there);
                there.retain(|&i| self.passes(&step.test, step.axis, i));
                next.extend(self.filter(there, &step.predicates)?);
            }
            self.sort(&mut next);
            items = next;
        }
        Ok(items)
    }

    fn bool_of(&self, v: &Value) -> bool {
        match v {
            Value::Nodes(n) => !n.is_empty(),
            Value::Bool(b) => *b,
            Value::Number(n) => *n != 0.0 && !n.is_nan(),
            Value::Text(t) => !t.is_empty(),
        }
    }

    fn string_of(&self, v: Value) -> String {
        match v {
            Value::Nodes(n) => n.first().map_or(String::new(), |&n| self.text_of(n)),
            Value::Bool(b) => b.to_string(),
            Value::Number(n) => to_text(n),
            Value::Text(t) => t,
        }
    }

    fn number_of(&self, v: Value) -> f64 {
        match v {
            Value::Bool(b) => f64::from(u8::from(b)),
            Value::Number(n) => n,
            v => to_number(&self.string_of(v)),
        }
    }

    /// §3.4: with a node-set, whether there is a node in it for which it holds.
    fn compare(&self, op: Op, a: Value, b: Value) -> bool {
        let numbers = |a: f64, b: f64| match op {
            Op::Eq => a == b,
            Op::Ne => a != b,
            Op::Lt => a < b,
            Op::Le => a <= b,
            Op::Gt => a > b,
            _ => a >= b,
        };
        let equality = matches!(op, Op::Eq | Op::Ne);
        let texts = |a: &str, b: &str| {
            if equality { (a == b) == (op == Op::Eq) } else { numbers(to_number(a), to_number(b)) }
        };
        match (a, b) {
            (Value::Nodes(a), Value::Nodes(b)) => {
                let b: Vec<String> = b.into_iter().map(|n| self.text_of(n)).collect();
                a.into_iter().any(|n| {
                    let a = self.text_of(n);
                    b.iter().any(|b| texts(&a, b))
                })
            }
            (a @ Value::Nodes(_), Value::Bool(b)) => numbers(f64::from(u8::from(self.bool_of(&a))), f64::from(u8::from(b))),
            (Value::Bool(a), b @ Value::Nodes(_)) => numbers(f64::from(u8::from(a)), f64::from(u8::from(self.bool_of(&b)))),
            (Value::Nodes(a), Value::Number(b)) => a.into_iter().any(|n| numbers(to_number(&self.text_of(n)), b)),
            (Value::Number(a), Value::Nodes(b)) => b.into_iter().any(|n| numbers(a, to_number(&self.text_of(n)))),
            (Value::Nodes(a), Value::Text(b)) => a.into_iter().any(|n| texts(&self.text_of(n), &b)),
            (Value::Text(a), Value::Nodes(b)) => b.into_iter().any(|n| texts(&a, &self.text_of(n))),
            (a, b) if equality && matches!((&a, &b), (Value::Bool(_), _) | (_, Value::Bool(_))) => {
                (self.bool_of(&a) == self.bool_of(&b)) == (op == Op::Eq)
            }
            (Value::Text(a), Value::Text(b)) => texts(&a, &b),
            (a, b) => numbers(self.number_of(a), self.number_of(b)),
        }
    }

    fn nodes(&self, e: &Expr, at: Place) -> Found<Vec<Item>> {
        match self.value(e, at)? {
            Value::Nodes(n) => Ok(n),
            _ => Err(NotNodes),
        }
    }

    fn value(&self, e: &Expr, at: Place) -> Found<Value> {
        Ok(match e {
            Expr::Text(t) => Value::Text(t.clone()),
            Expr::Number(n) => Value::Number(*n),
            Expr::Negative(e) => Value::Number(-self.number_of(self.value(e, at)?)),
            Expr::Call(name, args) => self.call(name, args, at)?,
            Expr::Path(start, steps) => {
                let start = match start {
                    Start::Context => vec![at.item],
                    Start::Root => {
                        let (Item::Node(n) | Item::Attr(n, _)) = at.item;
                        vec![Item::Node(self.root(n))]
                    }
                    Start::Of(e, predicates) => self.filter(self.nodes(e, at)?, predicates)?,
                };
                Value::Nodes(self.walk(start, steps)?)
            }
            Expr::Chain(first, more) => {
                let mut left = self.value(first, at)?;
                for (op, right) in more {
                    left = match op {
                        Op::Or | Op::And => {
                            let done = self.bool_of(&left) == (*op == Op::Or);
                            Value::Bool(if done { *op == Op::Or } else { self.bool_of(&self.value(right, at)?) })
                        }
                        Op::Union => {
                            let Value::Nodes(mut all) = left else { return Err(NotNodes) };
                            all.extend(self.nodes(right, at)?);
                            Value::Nodes(all)
                        }
                        Op::Add | Op::Sub | Op::Mul | Op::Div | Op::Mod => {
                            let (a, b) = (self.number_of(left), self.number_of(self.value(right, at)?));
                            Value::Number(match op {
                                Op::Add => a + b,
                                Op::Sub => a - b,
                                Op::Mul => a * b,
                                Op::Div => a / b,
                                _ => a % b,
                            })
                        }
                        _ => Value::Bool(self.compare(*op, left, self.value(right, at)?)),
                    };
                }
                if let Value::Nodes(all) = &mut left {
                    self.sort(all);
                }
                left
            }
        })
    }

    fn call(&self, name: &str, args: &[Expr], at: Place) -> Found<Value> {
        // An argument as text; without one, the text of the context.
        let text = |i: usize| match args.get(i) {
            Some(e) => Ok(self.string_of(self.value(e, at)?)),
            None => Ok(self.text_of(at.item)),
        };
        let number = |i: usize| Ok(self.number_of(self.value(&args[i], at)?));
        let named = || match args.first() {
            Some(e) => Ok(self.nodes(e, at)?.first().map(|&n| self.name_of(n)).unwrap_or_default()),
            None => Ok(self.name_of(at.item)),
        };
        Ok(match name {
            "last" => Value::Number(at.size as f64),
            "position" => Value::Number(at.position as f64),
            "count" => Value::Number(self.nodes(&args[0], at)?.len() as f64),
            "id" => {
                let ids = match self.value(&args[0], at)? {
                    Value::Nodes(n) => n.into_iter().map(|n| self.text_of(n)).collect::<Vec<_>>().join(" "),
                    v => self.string_of(v),
                };
                let ids: HashSet<&str> = ids.split(is_space).filter(|t| !t.is_empty()).collect();
                let (Item::Node(n) | Item::Attr(n, _)) = at.item;
                let top = self.root(n);
                let all = std::iter::successors(Some(top), |&n| self.next(n, top));
                let there = all.filter(|&n| self.doc.get_attribute(n, "id").is_some_and(|id| ids.contains(id)));
                Value::Nodes(there.map(Item::Node).collect())
            }
            "local-name" => Value::Text(named()?.2),
            "namespace-uri" => Value::Text(named()?.0),
            "name" => {
                let (_, prefix, local) = named()?;
                Value::Text(prefix.map_or(local.clone(), |p| format!("{p}:{local}")))
            }
            "string" => Value::Text(text(0)?),
            "concat" => Value::Text((0..args.len()).map(text).collect::<Found<String>>()?),
            "starts-with" => Value::Bool(text(0)?.starts_with(&text(1)?)),
            "contains" => Value::Bool(text(0)?.contains(&text(1)?)),
            "substring-before" => Value::Text(text(0)?.split_once(&text(1)?).map_or(String::new(), |s| s.0.into())),
            "substring-after" => Value::Text(text(0)?.split_once(&text(1)?).map_or(String::new(), |s| s.1.into())),
            "substring" => {
                let from = round(number(1)?);
                let to = if args.len() > 2 { from + round(number(2)?) } else { f64::INFINITY };
                let within = |i: usize| (i + 1) as f64 >= from && ((i + 1) as f64) < to;
                Value::Text(text(0)?.chars().enumerate().filter(|c| within(c.0)).map(|c| c.1).collect())
            }
            "string-length" => Value::Number(text(0)?.chars().count() as f64),
            "normalize-space" => {
                let s = text(0)?;
                Value::Text(s.split(is_space).filter(|t| !t.is_empty()).collect::<Vec<_>>().join(" "))
            }
            "translate" => {
                let (s, from, to) = (text(0)?, text(1)?, text(2)?.chars().collect::<Vec<_>>());
                let mut map: HashMap<char, Option<char>> = HashMap::new();
                for (i, c) in from.chars().enumerate() {
                    map.entry(c).or_insert_with(|| to.get(i).copied());
                }
                Value::Text(s.chars().filter_map(|c| map.get(&c).copied().unwrap_or(Some(c))).collect())
            }
            "boolean" => Value::Bool(self.bool_of(&self.value(&args[0], at)?)),
            "not" => Value::Bool(!self.bool_of(&self.value(&args[0], at)?)),
            "true" | "false" => Value::Bool(name == "true"),
            "lang" => {
                let want = text(0)?.to_ascii_lowercase();
                let (Item::Node(n) | Item::Attr(n, _)) = at.item;
                let up = std::iter::successors(Some(n), |&n| self.up(n));
                let mut langs = up.filter_map(|n| self.doc.get_attribute(n, "xml:lang"));
                let has = langs.next().map(str::to_ascii_lowercase);
                Value::Bool(has.is_some_and(|l| l == want || l.strip_prefix(&want).is_some_and(|r| r.starts_with('-'))))
            }
            "number" => match args.is_empty() {
                true => Value::Number(to_number(&self.text_of(at.item))),
                false => Value::Number(number(0)?),
            },
            "sum" => {
                let nodes = self.nodes(&args[0], at)?;
                Value::Number(nodes.into_iter().map(|n| to_number(&self.text_of(n))).fold(0.0, |a, b| a + b))
            }
            "floor" => Value::Number(number(0)?.floor()),
            "ceiling" => Value::Number(number(0)?.ceil()),
            _ => Value::Number(round(number(0)?)),
        })
    }
}

/// To the nearest, up from the middle.
fn round(n: f64) -> f64 {
    match (n - n.floor()).partial_cmp(&0.5) {
        Some(Ordering::Less) => n.floor(),
        Some(_) => n.ceil(),
        None => n,
    }
}

// --- The natives of `xpath.js` ---

/// `prefixes(expression)`: those in it, or null: it is no expression.
fn prefixes(_t: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let Some((_, found)) = parse(&arg_str(args, 0, ctx)?) else { return Ok(JsValue::null()) };
    let found = found.into_iter().map(|p| str_val(&p));
    Ok(JsArray::from_iter(found, ctx).into())
}

/// `run(expression, namespaces, html, node, attribute, type)`: the value, as `type` (of
/// `XPathResult`) has it; nodes are in an array, an attribute as [its element, its
/// index]. Null: what is needed to be nodes is none.
fn run(_t: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let Some((expr, found)) = parse(&arg_str(args, 0, ctx)?) else { return Ok(JsValue::null()) };
    let mut namespaces = Vec::new();
    let given = args.get(1).and_then(JsValue::as_object);
    for i in 0..found.len() {
        let ns = given.as_ref().map(|g| g.get(i as u32, ctx)).transpose()?.unwrap_or_default();
        namespaces.push(ns.to_string(ctx)?.to_std_string_escaped());
    }
    let html = args.get(2).is_some_and(JsValue::to_boolean);
    let h = NodeHandle::from_this(args.get(3).unwrap_or(&JsValue::undefined()))?;
    let item = match args.get(4).and_then(JsValue::as_number) {
        Some(i) => Item::Attr(h.id, i as usize),
        None => Item::Node(h.id),
    };
    let ty = args.get(5).and_then(JsValue::as_number).unwrap_or(0.0) as u32;
    let value = {
        let ctx = &*ctx;
        let doc = h.shared.borrow();
        let host = ctx.realm().host_defined();
        let Some(state) = host.get::<super::DomState>() else { return Ok(JsValue::null()) };
        let attr_ns = |n: NodeId, name: &str| members::attr_namespace(state, &doc, n, name);
        let names = |n: NodeId| {
            let (ns, _, local) = members::element_names(ctx, &NodeHandle { shared: h.shared.clone(), id: n });
            (ns, local)
        };
        let order = std::cell::OnceCell::new();
        let eval = Eval { doc: &doc, html, namespaces, attr_ns: &attr_ns, names: &names, order };
        eval.value(&expr, Place { item, position: 1, size: 1 }).and_then(|v| match (ty, v) {
            (0, v) | (4.., v @ Value::Nodes(_)) => Ok(v),
            (1, v) => Ok(Value::Number(eval.number_of(v))),
            (2, v) => Ok(Value::Text(eval.string_of(v))),
            (3, v) => Ok(Value::Bool(eval.bool_of(&v))),
            _ => Err(NotNodes),
        })
    };
    Ok(match value {
        Err(NotNodes) => JsValue::null(),
        Ok(Value::Bool(b)) => b.into(),
        Ok(Value::Number(n)) => n.into(),
        Ok(Value::Text(t)) => str_val(&t),
        Ok(Value::Nodes(items)) => {
            let mut out = Vec::with_capacity(items.len());
            for item in items {
                out.push(match item {
                    Item::Node(n) => wrap_node(n, ctx)?.into(),
                    Item::Attr(n, i) => {
                        let el = wrap_node(n, ctx)?.into();
                        JsArray::from_iter([el, JsValue::from(i as u32)], ctx).into()
                    }
                });
            }
            JsArray::from_iter(out, ctx).into()
        }
    })
}

/// Evaluate `xpath.js`. Runs after `interfaces::install`.
pub(crate) fn install(ctx: &mut Context) -> JsResult<()> {
    let shim = ctx.eval(Source::from_bytes(include_str!("xpath.js")))?;
    let shim: JsObject = shim.as_callable().ok_or_else(|| super::type_err("not a function"))?;
    let native = ObjectInitializer::new(ctx)
        .function(NativeFunction::from_fn_ptr(prefixes), js_string!("prefixes"), 1)
        .function(NativeFunction::from_fn_ptr(run), js_string!("run"), 6)
        .function(NativeFunction::from_fn_ptr(super::html::version), js_string!("version"), 1)
        .build();
    shim.call(&JsValue::undefined(), &[native.into()], ctx).map(drop)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn eval(doc: &Document, at: NodeId, text: &str) -> Option<String> {
        let (expr, _) = parse(text)?;
        let names = |n: NodeId| (doc.namespace(n).to_string(), doc.tag_name(n).unwrap_or("").to_string());
        let order = std::cell::OnceCell::new();
        let e = Eval { doc, html: true, namespaces: Vec::new(), attr_ns: &|_, _| String::new(), names: &names, order };
        let v = e.value(&expr, Place { item: Item::Node(at), position: 1, size: 1 }).ok()?;
        Some(match v {
            Value::Nodes(n) => {
                let label = |i: &Item| match *i {
                    Item::Node(n) => doc.get_attribute(n, "id").or(doc.tag_name(n)).unwrap_or("-").to_string(),
                    Item::Attr(..) => format!("@{}={}", e.name_of(*i).2, e.text_of(*i)),
                };
                n.iter().map(label).collect::<Vec<_>>().join(" ")
            }
            v => e.string_of(v),
        })
    }

    #[test]
    fn expressions() {
        let doc = starfish_html::parse(
            "<!doctype html><body><ul id=u><li id=a class=x>one<li id=b>two <b id=c>2</b><li id=d hx-on:e=1>3</ul>\
             <!--n--><p id=p title='a  b '>t</p>",
        );
        let body = doc.children(doc.children(doc.root())[1])[1];
        for (text, want) in [
            ("//LI", "a b d"),
            ("//li[2]", "b"),
            ("(//li)[last()]/preceding-sibling::*[1]", "b"),
            ("ul/li[position() > 1]//b/ancestor::*", "html body u b"),
            ("//p/preceding::b | //li[@class]", "a c"),
            ("//b/following::*", "d p"),
            ("//b/following::node()[3]", "-"),
            (".//*[@*[starts-with(name(), 'hx-on:')]]", "d"),
            ("//li/@*[name() != 'id']", "@class=x @hx-on:e=1"),
            ("//@class/..", "a"),
            ("count(//li) * 2 - -1 div 2", "6.5"),
            ("//li = 3 and not(//li = 4) or false()", "true"),
            ("//li != 'one'", "true"),
            ("normalize-space(p/@title)", "a b"),
            ("substring('12345', 1.5, 2.6)", "234"),
            ("substring('12345', 0 div 0)", ""),
            ("translate('--aaa--', 'abc-', 'AB')", "AAA"),
            ("concat(-0, 1 div 0, number('x'), 1e3)", ""),
            ("concat(-0, 1 div 0, number('x'), 0.50)", "0InfinityNaN0.5"),
            ("round(-2.5) + 5 mod -3", "0"),
            ("sum(//b) = string-length('2é')", "true"),
            ("id('d a')", "a d"),
            ("string(comment())", "n"),
            ("/", "-"),
            ("div div div", "NaN"),
            ("//*[self::b or self::p]", "c p"),
        ] {
            assert_eq!(eval(&doc, body, text).unwrap_or_default(), want, "{text}");
        }
        for bad in ["", "//", "li[", "foo()", "count()", "a b", "'x", "@", "1 +", "x:", "/ /", "!", "a::b", "count(1)"] {
            assert_eq!(eval(&doc, body, bad), None, "{bad}");
        }
        // Deep and long ones end, too.
        assert!(parse(&"(".repeat(100_000)).is_none());
        assert!(parse(&format!("{}1", "a[".repeat(100_000))).is_none());
        assert_eq!(eval(&doc, body, &format!("1{}", " + 1".repeat(50_000))).unwrap(), "50001");
        assert_eq!(eval(&doc, body, &format!("{}1", "-".repeat(50_001))).unwrap(), "-1");
    }

    /// Console output of `js` run in a small page (asserting no script errors).
    fn page(js: &str) -> String {
        let html = format!("<body><div id=d Foo=1><p id=p>x</p></div><svg><a id=a xlink:href=u /></svg><script>{js}</script>");
        let mut doc = starfish_html::parse(&html);
        let base = starfish_net::Url::parse("file:///x/index.html").unwrap();
        let sheets = std::rc::Rc::new(Vec::new());
        let out = crate::run_scripts(&mut doc, &base, &starfish_net::LocalLoader, sheets, 800.0);
        assert!(out.errors.is_empty(), "script errors: {:?}", out.errors);
        out.console.iter().map(|m| m.text.clone()).collect::<Vec<_>>().join("|")
    }

    #[test]
    fn results() {
        assert_eq!(
            page(
                "const r = document.evaluate('//p | //div/@foo', document, null, 7), l = console.log;\
                 l(r.snapshotLength, r.snapshotItem(0) === d.attributes[1], r.snapshotItem(1) === p, r.snapshotItem(2));\
                 const x = 'http://www.w3.org/1999/xlink', i = document.evaluate('//@x:href', document, () => x);\
                 l(i.resultType, i.iterateNext().ownerElement === a, i.iterateNext()); d.append('');\
                 l(i.invalidIteratorState, new XPathEvaluator().createExpression('count(//*)').evaluate(d).numberValue);\
                 for (const f of [() => document.evaluate('//', d), () => document.evaluate('//y:a', d),\
                   () => document.evaluate('1', d, null, 7), () => r.numberValue, () => i.iterateNext()])\
                   try { f() } catch (e) { l(e.name) }"
            ),
            "2 true true null|4 true null|true 8|SyntaxError|NamespaceError|TypeError|TypeError|InvalidStateError"
        );
    }

    /// E157-M3: documents of XML.
    #[test]
    fn xml_documents() {
        assert_eq!(
            page(
                "const l = console.log, X = (s) => new DOMParser().parseFromString(s, 'text/xml');\
                 const x = X('<r xmlns:q=\\'urn:q\\'><Item q:k=\\'1\\'/><q:Item/></r>'), [m, n] = x.documentElement.children;\
                 l(x.contentType, m.tagName, m.namespaceURI, n.localName, n.prefix, n.namespaceURI, m.getAttributeNS('urn:q', 'k'));\
                 l(x.evaluate('count(//Item)', x).numberValue, x.evaluate('count(//item)', x).numberValue);\
                 l(m.cloneNode().namespaceURI, x.createElement('Ab').tagName, X('<a>').documentElement.localName);\
                 l(document.implementation.createDocument('urn:q', 'q:z') instanceof XMLDocument, document.contentType);\
                 d.setAttribute('@click', 1); try { d.setAttribute('a b', 1) } catch (e) { l(e.name) }"
            ),
            "text/xml Item null Item q urn:q 1|1 0|null Ab parsererror|true text/html|InvalidCharacterError"
        );
    }
}
