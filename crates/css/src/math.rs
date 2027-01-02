//! E109-M3: the specified value of a declaration's math functions (`calc()`,
//! `min()`, `max()`, `clamp()`), as CSS Values 4 §10.10–10.13 simplify and
//! serialize them: units stay (an absolute one becomes its canonical unit),
//! terms of one unit are added up, a comparison of values of one unit is
//! decided, and the result is written `calc(…)` with its terms sorted.
//! shortcut: other math functions (`round()`, `sin()`, …) are not read, and
//! a `calc()` holding one is dropped; a property's own type is not checked
//! here (`starfish_style` judges it).

/// The value with each math function rewritten, or `None` when one is not
/// valid (the declaration is then dropped).
pub fn serialize_specified_math(value: &str) -> Option<String> {
    let lower = value.to_ascii_lowercase();
    if !["calc(", "min(", "max(", "clamp("].iter().any(|f| lower.contains(f)) {
        return Some(value.to_string());
    }
    let bytes = value.as_bytes();
    let (mut out, mut i, mut quote) = (String::new(), 0, None);
    while i < value.len() {
        let c = bytes[i];
        if let Some(q) = quote {
            quote = (c != q).then_some(q);
        } else if c == b'"' || c == b'\'' {
            quote = Some(c);
        } else if let Some(name) = math_name(&lower, i) {
            let open = i + name.len();
            let close = matching(value, open)?;
            let unknown = std::cell::Cell::new(false);
            match Parser::new(&value[open + 1..close], &unknown).function(name) {
                Some(node) => out += &top(&simplify(node)?),
                // A function or constant this does not read: kept as written.
                None if unknown.get() => out += &value[i..=close],
                None => return None,
            }
            i = close + 1;
            continue;
        }
        let ch = value[i..].chars().next().expect("in bounds");
        out.push(ch);
        i += ch.len_utf8();
    }
    Some(out)
}

/// The value of a math function that is a number.
pub(crate) fn number(text: &str) -> Option<f64> {
    let name = math_name(&text.to_ascii_lowercase(), 0)?;
    let close = matching(text, name.len()).filter(|c| c + 1 == text.len())?;
    let node = Parser::new(&text[name.len() + 1..close], &std::cell::Cell::new(false)).function(name)?;
    match simplify(node)? {
        Node::Num(v, unit) if unit.is_empty() => Some(v),
        _ => None,
    }
}

/// E110-M5: the type of each top-level math function of `value` ("length",
/// "time", "angle", "number", "percent", …) and whether a percentage is in
/// it; `None` for a value whose math does not parse or type.
pub fn math_types(value: &str) -> Option<Vec<(&'static str, bool)>> {
    let lower = value.to_ascii_lowercase();
    let mut out = Vec::new();
    let mut i = 0;
    while i < lower.len() {
        if let Some(name) = math_name(&lower, i) {
            let close = matching(value, i + name.len())?;
            let unknown = std::cell::Cell::new(false);
            match Parser::new(&value[i + name.len() + 1..close], &unknown).function(name) {
                Some(node) => out.push((type_of(&node)?, has_percent(&node))),
                None if unknown.get() => {} // not read: not judged
                None => return None,
            }
            i = close + 1;
        } else {
            i += lower[i..].chars().next().map_or(1, char::len_utf8);
        }
    }
    Some(out)
}

fn has_percent(n: &Node) -> bool {
    match n {
        Node::Num(_, u) => u == "%",
        Node::Sum(ts) | Node::Product(ts) | Node::Fn(_, ts) => ts.iter().any(has_percent),
        Node::Invert(x) => has_percent(x),
        Node::Anchor(_) => false,
    }
}

/// The math function starting at `i`, if one does (not inside a longer name).
fn math_name(lower: &str, i: usize) -> Option<&'static str> {
    let before = lower[..i].chars().next_back();
    if before.is_some_and(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_') {
        return None;
    }
    ["calc", "min", "max", "clamp"].into_iter().find(|f| lower[i..].starts_with(f) && lower[i + f.len()..].starts_with('('))
}

/// The `)` that closes the `(` at `open`.
fn matching(s: &str, open: usize) -> Option<usize> {
    let mut depth = 0;
    for (i, c) in s[open..].char_indices() {
        match c {
            '(' => depth += 1,
            ')' => {
                depth -= 1;
                if depth == 0 {
                    return Some(open + i);
                }
            }
            _ => {}
        }
    }
    None
}

#[derive(Clone, Debug, PartialEq)]
enum Node {
    /// A number, a percentage (`%`) or a dimension in its canonical unit.
    Num(f64, String),
    Sum(Vec<Node>),
    Product(Vec<Node>),
    /// `1 / x` in a product.
    Invert(Box<Node>),
    /// `min` / `max` / `clamp` and their arguments.
    Fn(&'static str, Vec<Node>),
    /// E227-M1: an `anchor()` or `anchor-size()`, a length.
    Anchor(String),
}

/// The canonical unit and the factor to it, of a known unit.
fn canonical(unit: &str) -> Option<(&'static str, f64)> {
    Some(match unit {
        "" => ("", 1.0),
        "%" => ("%", 1.0),
        "px" => ("px", 1.0),
        "cm" => ("px", 96.0 / 2.54),
        "mm" => ("px", 96.0 / 25.4),
        "q" => ("px", 96.0 / 101.6),
        "in" => ("px", 96.0),
        "pt" => ("px", 96.0 / 72.0),
        "pc" => ("px", 16.0),
        "deg" => ("deg", 1.0),
        "grad" => ("deg", 0.9),
        "rad" => ("deg", 180.0 / std::f64::consts::PI),
        "turn" => ("deg", 360.0),
        "s" => ("s", 1.0),
        "ms" => ("s", 0.001),
        "hz" => ("hz", 1.0),
        "khz" => ("hz", 1000.0),
        "dppx" | "x" => ("dppx", 1.0),
        "dpi" => ("dppx", 1.0 / 96.0),
        "dpcm" => ("dppx", 2.54 / 96.0),
        _ => return None,
    })
}

/// E151-M5: the length of the math function `name(args)` in a media query, in px,
/// where an `em` or `rem` is 16px and an `ex` or `ch` half of that. E151-M20: or in
/// `sizes`, where a `vw` is a part of `width`.
pub fn media_px(name: &str, args: &str, width: Option<f32>) -> Option<f32> {
    /// A value and the power of the length in it.
    fn value(n: &Node, width: Option<f32>) -> Option<(f64, i32)> {
        let all = |ts: &[Node]| ts.iter().map(|t| value(t, width)).collect::<Option<Vec<_>>>();
        Some(match n {
            Node::Num(v, u) => match u.as_str() {
                "" => (*v, 0),
                "px" => (*v, 1),
                "em" | "rem" => (v * 16.0, 1),
                "ex" | "ch" => (v * 8.0, 1),
                "vw" => (v * f64::from(width?) / 100.0, 1),
                _ => return None,
            },
            Node::Product(ts) => all(ts)?.into_iter().fold((1.0, 0), |p, t| (p.0 * t.0, p.1 + t.1)),
            Node::Invert(x) => value(x, width).map(|(v, p)| (1.0 / v, -p))?,
            Node::Anchor(_) => return None,
            Node::Sum(ts) | Node::Fn(_, ts) => {
                let ts = all(ts)?;
                let (first, power) = ts[0];
                if ts.iter().any(|t| t.1 != power) {
                    return None;
                }
                let values = ts.iter().map(|t| t.0);
                let v = match n {
                    Node::Fn("min", _) => values.fold(first, f64::min),
                    Node::Fn("clamp", _) => ts[1].0.min(ts[2].0).max(first),
                    Node::Fn(..) => values.fold(first, f64::max),
                    _ => values.sum(),
                };
                (v, power)
            }
        })
    }
    let name = ["calc", "min", "max", "clamp"].into_iter().find(|n| name.eq_ignore_ascii_case(n))?;
    let node = Parser::new(args, &std::cell::Cell::new(false)).function(name)?;
    value(&node, width).filter(|v| v.1 == 1 && v.0.is_finite()).map(|v| v.0 as f32)
}

/// A relative length unit (kept as it is).
fn relative(unit: &str) -> Option<&'static str> {
    const UNITS: &[&str] = &[
        "em", "rem", "ex", "rex", "cap", "rcap", "ch", "rch", "ic", "ric", "lh", "rlh", "vw", "vh", "vi", "vb", "vmin",
        "vmax", "svw", "svh", "svi", "svb", "svmin", "svmax", "lvw", "lvh", "lvi", "lvb", "lvmin", "lvmax", "dvw",
        "dvh", "dvi", "dvb", "dvmin", "dvmax", "cqw", "cqh", "cqi", "cqb", "cqmin", "cqmax", "fr",
    ];
    UNITS.iter().copied().find(|u| *u == unit)
}

/// What a unit measures, for the type checks of sums and comparisons.
fn kind(unit: &str) -> &'static str {
    match unit {
        "" => "number",
        "%" => "percent",
        "deg" => "angle",
        "s" => "time",
        "hz" => "frequency",
        "dppx" => "resolution",
        "fr" => "flex",
        _ => "length",
    }
}

struct Parser<'a> {
    s: &'a [u8],
    src: &'a str,
    at: usize,
    /// Set when the input holds a name this does not read.
    unknown: &'a std::cell::Cell<bool>,
}

impl<'a> Parser<'a> {
    fn new(src: &'a str, unknown: &'a std::cell::Cell<bool>) -> Self {
        Parser { s: src.as_bytes(), src, at: 0, unknown }
    }

    fn space(&mut self) -> bool {
        let start = self.at;
        while self.s.get(self.at).is_some_and(u8::is_ascii_whitespace) {
            self.at += 1;
        }
        self.at > start
    }

    /// The arguments of `name(…)`, up to the end of the input.
    fn function(mut self, name: &'static str) -> Option<Node> {
        let mut args = Vec::new();
        loop {
            self.space();
            args.push(self.sum()?);
            self.space();
            match self.s.get(self.at) {
                Some(b',') if name != "calc" => self.at += 1,
                None => break,
                _ => return None,
            }
        }
        match (name, args.len()) {
            ("calc", 1) => args.pop(),
            ("min" | "max", _) => Some(Node::Fn(name, args)),
            ("clamp", 3) => Some(Node::Fn("clamp", args)),
            _ => None,
        }
    }

    fn sum(&mut self) -> Option<Node> {
        let mut terms = vec![self.product()?];
        loop {
            let before = self.space();
            let op = match self.s.get(self.at) {
                Some(b'+') => 1.0,
                Some(b'-') => -1.0,
                _ => break,
            };
            self.at += 1;
            if !before || !self.space() {
                return None; // `+` and `-` need white space on both sides
            }
            let t = self.product()?;
            terms.push(if op < 0.0 { negate(t) } else { t });
        }
        Some(if terms.len() == 1 { terms.pop().expect("one") } else { Node::Sum(terms) })
    }

    fn product(&mut self) -> Option<Node> {
        let mut factors = vec![self.value()?];
        loop {
            let save = self.at;
            self.space();
            match self.s.get(self.at) {
                Some(b'*') => {
                    self.at += 1;
                    self.space();
                    factors.push(self.value()?);
                }
                Some(b'/') => {
                    self.at += 1;
                    self.space();
                    factors.push(Node::Invert(Box::new(self.value()?)));
                }
                _ => {
                    self.at = save;
                    break;
                }
            }
        }
        Some(if factors.len() == 1 { factors.pop().expect("one") } else { Node::Product(factors) })
    }

    fn value(&mut self) -> Option<Node> {
        match self.s.get(self.at)? {
            b'(' => {
                let close = matching(self.src, self.at)?;
                let inner = Parser::new(&self.src[self.at + 1..close], self.unknown).function("calc")?;
                self.at = close + 1;
                Some(inner)
            }
            c if c.is_ascii_alphabetic() => {
                let start = self.at;
                while self.s.get(self.at).is_some_and(|c| c.is_ascii_alphanumeric() || *c == b'-') {
                    self.at += 1;
                }
                let name = self.src[start..self.at].to_ascii_lowercase();
                if matches!(&*name, "anchor" | "anchor-size") && self.s.get(self.at) == Some(&b'(') {
                    let close = matching(self.src, self.at)? + 1;
                    self.at = close;
                    return Some(Node::Anchor(crate::AnchorFn::parse(&self.src[start..close])?.to_string()));
                }
                let Some(name) = ["calc", "min", "max", "clamp"].into_iter().find(|n| *n == name) else {
                    self.unknown.set(true);
                    return None;
                };
                if self.s.get(self.at) != Some(&b'(') {
                    return None;
                }
                let close = matching(self.src, self.at)?;
                let inner = Parser::new(&self.src[self.at + 1..close], self.unknown).function(name)?;
                self.at = close + 1;
                Some(inner)
            }
            _ => self.number(),
        }
    }

    fn number(&mut self) -> Option<Node> {
        let start = self.at;
        if matches!(self.s.get(self.at), Some(b'+' | b'-')) {
            self.at += 1;
        }
        let digits = |p: &mut Self| {
            let s = p.at;
            while p.s.get(p.at).is_some_and(u8::is_ascii_digit) {
                p.at += 1;
            }
            p.at > s
        };
        let mut any = digits(self);
        if self.s.get(self.at) == Some(&b'.') && self.s.get(self.at + 1).is_some_and(u8::is_ascii_digit) {
            self.at += 1;
            any |= digits(self);
        }
        if !any {
            return None;
        }
        if matches!(self.s.get(self.at), Some(b'e' | b'E'))
            && (self.s.get(self.at + 1).is_some_and(u8::is_ascii_digit)
                || matches!(self.s.get(self.at + 1), Some(b'+' | b'-')) && self.s.get(self.at + 2).is_some_and(u8::is_ascii_digit))
        {
            self.at += 2;
            digits(self);
        }
        let n: f64 = self.src[start..self.at].parse().ok()?;
        let u0 = self.at;
        if self.s.get(self.at) == Some(&b'%') {
            self.at += 1;
        } else {
            while self.s.get(self.at).is_some_and(u8::is_ascii_alphabetic) {
                self.at += 1;
            }
        }
        let unit = self.src[u0..self.at].to_ascii_lowercase();
        if let Some((canon, k)) = canonical(&unit) {
            return Some(Node::Num(n * k, canon.to_string()));
        }
        relative(&unit).map(|u| Node::Num(n, u.to_string()))
    }
}

fn negate(n: Node) -> Node {
    match n {
        Node::Num(v, u) => Node::Num(-v, u),
        other => Node::Product(vec![Node::Num(-1.0, String::new()), other]),
    }
}

/// The value of one type a node has, if its type is known and consistent.
fn type_of(n: &Node) -> Option<&'static str> {
    match n {
        Node::Num(_, u) => Some(kind(u)),
        Node::Anchor(_) => Some("length"),
        Node::Sum(ts) | Node::Fn(_, ts) => {
            let mut k = type_of(ts.first()?)?;
            for t in &ts[1..] {
                k = match (k, type_of(t)?) {
                    (a, b) if a == b => a,
                    // A percentage goes with the type it resolves against.
                    ("percent", b) | (b, "percent") if b != "number" => b,
                    _ => return None,
                };
            }
            Some(k)
        }
        Node::Product(fs) => {
            let mut k = "number";
            for f in fs {
                match (k, type_of(f)?) {
                    (_, "number") => {}
                    ("number", b) => k = b,
                    _ => return None, // a dimension times a dimension
                }
            }
            Some(k)
        }
        Node::Invert(x) => (type_of(x)? == "number").then_some("number"),
    }
}

/// The simplified tree (§10.10), or `None` when its types do not add up.
fn simplify(n: Node) -> Option<Node> {
    type_of(&n)?;
    Some(simp(n))
}

fn simp(n: Node) -> Node {
    match n {
        Node::Num(..) | Node::Anchor(_) => n,
        Node::Sum(ts) => {
            let mut out: Vec<Node> = Vec::new();
            for t in ts.into_iter().map(simp) {
                let parts = match t {
                    Node::Sum(inner) => inner,
                    t => vec![t],
                };
                for p in parts {
                    match p {
                        Node::Num(v, u) => match out.iter_mut().find(|o| matches!(o, Node::Num(_, ou) if *ou == u)) {
                            Some(Node::Num(ov, _)) => *ov += v,
                            _ => out.push(Node::Num(v, u)),
                        },
                        p => out.push(p),
                    }
                }
            }
            if out.len() == 1 { out.pop().expect("one") } else { Node::Sum(out) }
        }
        Node::Product(fs) => {
            let fs: Vec<Node> = fs.into_iter().map(simp).collect();
            let mut k = 1.0;
            let mut rest = Vec::new();
            for f in fs {
                match f {
                    Node::Num(v, u) if u.is_empty() => k *= v,
                    Node::Invert(x) => match *x {
                        Node::Num(v, u) if u.is_empty() => k /= v,
                        x => rest.push(Node::Invert(Box::new(x))),
                    },
                    f => rest.push(f),
                }
            }
            match rest.len() {
                0 => Node::Num(k, String::new()),
                1 => match rest.pop().expect("one") {
                    Node::Num(v, u) => Node::Num(v * k, u),
                    Node::Sum(ts) if ts.iter().all(|t| matches!(t, Node::Num(..))) => {
                        Node::Sum(ts.into_iter().map(|t| if let Node::Num(v, u) = t { Node::Num(v * k, u) } else { t }).collect())
                    }
                    r if k == 1.0 => r,
                    r => Node::Product(vec![Node::Num(k, String::new()), r]),
                },
                _ => {
                    if k != 1.0 {
                        rest.insert(0, Node::Num(k, String::new()));
                    }
                    Node::Product(rest)
                }
            }
        }
        Node::Invert(x) => match simp(*x) {
            Node::Num(v, u) if u.is_empty() => Node::Num(1.0 / v, u),
            x => Node::Invert(Box::new(x)),
        },
        Node::Fn(name, args) => {
            let mut args: Vec<Node> = args.into_iter().map(simp).collect();
            if args.len() == 1 {
                return args.pop().expect("one"); // `min(x)` is `x`
            }
            let unit = match &args[0] {
                Node::Num(_, u) => Some(u.clone()),
                _ => None,
            };
            // Percentages are not resolved yet: a comparison of them stays.
            let same = unit.as_ref().filter(|u| *u != "%" && args.iter().all(|a| matches!(a, Node::Num(_, au) if au == *u)));
            let v = |a: &Node| if let Node::Num(v, _) = a { *v } else { 0.0 };
            match (name, same) {
                ("min", Some(u)) => Node::Num(args.iter().map(v).fold(f64::INFINITY, f64::min), u.clone()),
                ("max", Some(u)) => Node::Num(args.iter().map(v).fold(f64::NEG_INFINITY, f64::max), u.clone()),
                ("clamp", Some(u)) => Node::Num(v(&args[0]).max(v(&args[1]).min(v(&args[2]))), u.clone()),
                _ => Node::Fn(name, args),
            }
        }
    }
}

/// A number as CSSOM writes it (at most six decimals).
fn num(v: f64) -> String {
    let v = if v.abs() < 5e-7 { 0.0 } else { v };
    let s = format!("{v:.6}");
    let s = s.trim_end_matches('0').trim_end_matches('.');
    if s == "-0" { "0".to_string() } else { s.to_string() }
}

/// The serialization of a top-level math function (§10.13).
fn top(n: &Node) -> String {
    match n {
        Node::Fn(..) | Node::Anchor(_) => inner(n),
        _ => format!("calc({})", inner(n)),
    }
}

/// Where a sum's term goes: numbers, percentages, then dimensions by unit.
fn rank(n: &Node) -> (u8, String) {
    match n {
        Node::Num(_, u) if u.is_empty() => (0, String::new()),
        Node::Num(_, u) if u == "%" => (1, String::new()),
        Node::Num(_, u) => (2, u.clone()),
        _ => (3, String::new()),
    }
}

fn inner(n: &Node) -> String {
    match n {
        Node::Num(v, u) => format!("{}{u}", num(*v)),
        Node::Sum(ts) => {
            let mut ts: Vec<&Node> = ts.iter().collect();
            ts.sort_by_key(|t| rank(t));
            let mut out = String::new();
            for (i, t) in ts.into_iter().enumerate() {
                let (neg, body) = match t {
                    Node::Num(v, u) if *v < 0.0 && i > 0 => (true, format!("{}{u}", num(-v))),
                    t => (false, inner(t)),
                };
                if i > 0 {
                    out += if neg { " - " } else { " + " };
                }
                out += &body;
            }
            out
        }
        Node::Product(fs) => {
            let mut out = String::new();
            for (i, f) in fs.iter().enumerate() {
                let (op, f) = match f {
                    Node::Invert(x) => (" / ", &**x),
                    f => (" * ", f),
                };
                if i > 0 {
                    out += op;
                }
                out += &match f {
                    Node::Sum(_) => format!("({})", inner(f)),
                    f => inner(f),
                };
            }
            out
        }
        Node::Invert(x) => format!("1 / {}", inner(x)),
        Node::Anchor(text) => text.clone(),
        Node::Fn(name, args) => format!("{name}({})", args.iter().map(inner).collect::<Vec<_>>().join(", ")),
    }
}

#[cfg(test)]
mod tests {
    use super::serialize_specified_math as s;

    #[test]
    fn math_functions_simplify_and_serialize() {
        let ok = |v: &str| s(v).unwrap();
        assert_eq!(ok("calc(1px + 2px)"), "calc(3px)");
        assert_eq!(ok("min(1px + 1%)"), "calc(1% + 1px)");
        assert_eq!(ok("min(1px, 2px)"), "calc(1px)");
        assert_eq!(ok("min(1px, 1em)"), "min(1px, 1em)");
        assert_eq!(ok("calc(10px - 1em)"), "calc(-1em + 10px)");
        assert_eq!(ok("calc(2 * (3px + 1%))"), "calc(2% + 6px)");
        assert_eq!(ok("rotate(min(.25turn))"), "rotate(calc(90deg))");
        assert_eq!(ok("min(1ms, 1s)"), "calc(0.001s)");
        assert_eq!(ok("clamp(1px, 5px, 3px)"), "calc(3px)");
        assert_eq!(ok("min(3%, 1%)"), "min(3%, 1%)");
        assert_eq!(ok("calc(1in)"), "calc(96px)");
        assert_eq!(ok("calc(1 / 3)"), "calc(0.333333)");
        assert_eq!(ok("1px solid red"), "1px solid red");
        assert_eq!(ok("url(\"min(1px)\")"), "url(\"min(1px)\")");
        assert_eq!(ok("calc(100% - env(x, 1px))"), "calc(100% - env(x, 1px))");
        assert_eq!(ok("calc(pi * 1px)"), "calc(pi * 1px)");
        assert_eq!(super::math_types("min(1s, 2%) calc(1px * 2)"), Some(vec![("time", true), ("length", false)]));
        assert_eq!(super::math_types("calc(1px + env(x))"), Some(vec![]));
        for bad in ["min()", "min( )", "min(,)", "min(1mt)", "min(1s, )", "min(, 1s)", "calc(1px+2px)", "calc(1px + 1s)", "clamp(1px, 2px)"] {
            assert_eq!(s(bad), None, "{bad}");
        }
    }
}
