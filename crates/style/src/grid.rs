//! Grid track lists and lines (CSS Grid §7, §8): `grid-template-columns` /
//! `-rows` with named lines, `grid-template`, `grid` and the placement
//! properties.

use std::cell::RefCell;

use starfish_css::{split_ws_top, Component};

use crate::calc::{eval_math_fn, extra_dim_px, is_math_fn};
use crate::computed::*;
use crate::Viewport;

/// E108-M7: the name of a grid line (lowercased): equal names are equal here.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LineName(u32);

thread_local! {
    // shortcut: names are never dropped; a script making up new ones for ever
    // would fill this.
    static NAMES: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
}

impl LineName {
    pub fn new(name: &str) -> LineName {
        NAMES.with_borrow_mut(|names| {
            let known = names.iter().position(|n| n == name);
            LineName(known.unwrap_or_else(|| {
                names.push(name.to_string());
                names.len() - 1
            }) as u32)
        })
    }

    /// E108-M3: the name as written.
    pub fn name(self) -> String {
        NAMES.with_borrow(|names| names[self.0 as usize].clone())
    }

    /// The name followed by `suffix` (`-start`, `-end`).
    pub fn with(self, suffix: &str) -> LineName {
        let name = NAMES.with_borrow(|names| names[self.0 as usize].clone() + suffix);
        LineName::new(&name)
    }
}

/// E108-M7: a name of the line before track `line` (counting from 0) of a
/// track list without its auto-repeat.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NamedLine {
    pub name: LineName,
    pub line: usize,
    pub part: ListPart,
}

/// Where in a track list with an auto-repeat a name is; `line` counts from the
/// start of the repeated tracks for one inside it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ListPart {
    Before,
    Repeat,
    After,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct TrackList {
    pub sizes: Vec<TrackSize>,
    pub names: Vec<NamedLine>,
    pub repeat: Option<GridAutoRepeat>,
    pub subgrid: Option<SubgridLines>, // E141-M3: no tracks then
}

/// What a length in a track list is relative to.
#[derive(Clone, Copy)]
pub(crate) struct Units {
    pub em: f32,
    pub rem: f32,
    pub vp: Viewport,
}

/// The text of a component list, its parts apart by spaces.
fn text_of(comps: &[Component]) -> Option<String> {
    let mut out = String::new();
    for c in comps {
        match c {
            Component::Keyword(k) | Component::Raw(k) => out.push_str(k),
            Component::Number(n) => out.push_str(&n.to_string()),
            Component::Dimension { value, unit } => out.push_str(&format!("{value}{unit}")),
            Component::Function { name, raw_args } => out.push_str(&format!("{name}({raw_args})")),
            Component::Comma | Component::Str(_) | Component::Color(_) => return None,
        }
        out.push(' ');
    }
    Some(out)
}

/// A `grid-template-columns` / `-rows` value; `None` when it is invalid.
pub(crate) fn track_list(comps: &[Component], u: Units) -> Option<TrackList> {
    if matches!(comps, [Component::Keyword(k)] if k.eq_ignore_ascii_case("none")) {
        return Some(TrackList::default());
    }
    let mut list = TrackList::default();
    if let [Component::Keyword(k), names @ ..] = comps {
        if k.eq_ignore_ascii_case("subgrid") {
            return subgrid_lines(&text_of(names)?);
        }
    }
    tracks(&text_of(comps)?, u, true, &mut list)?;
    // E213-M3: beside an auto-repeat the tracks have a definite size (Grid §7.2.3); in it
    // they may be sized by the items (Grid 3 §3.1.1), but are not `fr`.
    if let Some(r) = &list.repeat {
        let px = |s: &MinMaxSize| matches!(s, MinMaxSize::Px(_) | MinMaxSize::Percent(_) | MinMaxSize::Calc { .. });
        let fixed = |t: &TrackSize| match t {
            TrackSize::MinMax(a, b) => px(a) || px(b),
            t => matches!(t, TrackSize::Px(_) | TrackSize::Percent(_) | TrackSize::Calc { .. }),
        };
        let flex = |t: &TrackSize| matches!(t, TrackSize::Fr(_)) || matches!(t, TrackSize::MinMax(a, MinMaxSize::Fr(_)) if !px(a));
        if !list.sizes.iter().all(fixed) || r.tracks.iter().any(flex) {
            return None;
        }
    }
    (!list.sizes.is_empty() || list.repeat.is_some()).then_some(list)
}

/// E141-M3: the sets of line names after `subgrid`: `[a b] repeat(2, [c])`, one
/// `repeat(auto-fill, …)` among them.
fn subgrid_lines(text: &str) -> Option<TrackList> {
    /// Add the sets of `text` from line `at` on; returns the line after them.
    fn sets(text: &str, part: ListPart, mut at: usize, to: &mut Vec<NamedLine>) -> Option<usize> {
        for tok in split_ws_top(&text.replace('[', " (").replace(']', ") ")) {
            for name in tok.strip_prefix('(')?.strip_suffix(')')?.split_ascii_whitespace() {
                is_name(name).then_some(())?;
                to.push(NamedLine { name: LineName::new(name), line: at, part });
            }
            at += 1;
        }
        Some(at)
    }
    let mut list = TrackList::default();
    let mut lines = SubgridLines::default();
    let mut rest = text;
    while !rest.trim().is_empty() {
        let part = if lines.repeat.is_some() { ListPart::After } else { ListPart::Before };
        let at = rest.to_ascii_lowercase().find("repeat(");
        let (before, after) = rest.split_at(at.unwrap_or(rest.len()));
        lines.sets = sets(before, part, lines.sets, &mut list.names)?;
        let Some((args, more)) = after.split_once(')') else { break };
        rest = more;
        let (count, names) = args.split_once('(')?.1.split_once(',')?;
        if names.trim().is_empty() {
            return None;
        }
        if count.trim().eq_ignore_ascii_case("auto-fill") {
            if lines.repeat.is_some() {
                return None;
            }
            let len = sets(names, ListPart::Repeat, 0, &mut list.names)?;
            lines.repeat = Some((lines.sets, len));
            continue;
        }
        let count: usize = count.trim().parse().ok().filter(|n| *n > 0)?;
        for _ in 0..count.min(1000) {
            lines.sets = sets(names, part, lines.sets, &mut list.names)?;
        }
    }
    list.subgrid = Some(lines);
    Some(list)
}

/// Add the tracks and line names of `text` to `list`.
fn tracks(text: &str, u: Units, top: bool, list: &mut TrackList) -> Option<()> {
    let text = text.replace('[', " [ ").replace(']', " ] ");
    let mut toks = split_ws_top(&text).into_iter().peekable();
    while let Some(tok) = toks.next() {
        let part = if list.repeat.is_some() { ListPart::After } else { ListPart::Before };
        if tok == "[" {
            loop {
                let name = toks.next()?;
                if name == "]" {
                    break;
                }
                if !is_name(name) {
                    return None;
                }
                let line = list.sizes.len();
                list.names.push(NamedLine { name: LineName::new(name), line, part });
            }
            // E201-M3: a line has one set of names.
            if toks.peek() == Some(&"[") {
                return None;
            }
            continue;
        }
        let Some(("repeat", args)) = function(tok) else {
            list.sizes.push(track_size(tok, u)?);
            continue;
        };
        if !top {
            return None;
        }
        let (count, rest) = args.split_once(',')?;
        let mut inner = TrackList::default();
        tracks(rest, u, false, &mut inner)?;
        if inner.sizes.is_empty() {
            return None;
        }
        let count = count.trim();
        let kind = match count.to_ascii_lowercase().as_str() {
            "auto-fill" => Some(AutoRepeatKind::AutoFill),
            "auto-fit" => Some(AutoRepeatKind::AutoFit),
            _ => None,
        };
        if let Some(kind) = kind {
            if list.repeat.is_some() {
                return None;
            }
            let names = inner.names.into_iter();
            list.names.extend(names.map(|n| NamedLine { part: ListPart::Repeat, ..n }));
            list.repeat = Some(GridAutoRepeat { kind, tracks: inner.sizes, at: list.sizes.len() });
            continue;
        }
        let n: usize = count.parse().ok().filter(|n| *n > 0)?;
        for _ in 0..n.min(1000 / inner.sizes.len()).max(1) {
            let at = list.sizes.len();
            let names = inner.names.iter();
            list.names.extend(names.map(|n| NamedLine { line: at + n.line, part, ..*n }));
            list.sizes.extend_from_slice(&inner.sizes);
        }
    }
    Some(())
}

/// `name(args)`, the name of a function this module looks at.
fn function(tok: &str) -> Option<(&'static str, &str)> {
    let (name, args) = tok.strip_suffix(')')?.split_once('(')?;
    let known = ["repeat", "minmax", "fit-content"];
    let name = known.into_iter().find(|k| name.eq_ignore_ascii_case(k))?;
    Some((name, args))
}

fn is_name(s: &str) -> bool {
    !s.starts_with(|c: char| c.is_ascii_digit())
        && s.chars().all(|c| c.is_alphanumeric() || c == '-' || c == '_' || !c.is_ascii())
        && !["auto", "span", "initial", "inherit", "unset", "revert", "revert-layer", "revert-rule", "default"].iter().any(|k| s.eq_ignore_ascii_case(k))
}

/// The first `,` of `s` outside parentheses.
fn split_comma(s: &str) -> Option<(&str, &str)> {
    let mut depth = 0;
    let at = s.find(|c| {
        depth += i32::from(c == '(') - i32::from(c == ')');
        c == ',' && depth == 0
    })?;
    Some((&s[..at], &s[at + 1..]))
}

/// One track size.
pub(crate) fn track_size(tok: &str, u: Units) -> Option<TrackSize> {
    use MinMaxSize as M;
    match function(tok) {
        Some(("minmax", args)) => {
            let (min, max) = split_comma(args)?;
            let (min, max) = (breadth(min.trim(), u)?, breadth(max.trim(), u)?);
            return (!matches!(min, M::Fr(_))).then_some(TrackSize::MinMax(min, max));
        }
        Some(("fit-content", args)) => {
            return match breadth(args.trim(), u)? {
                v @ (M::Px(_) | M::Percent(_) | M::Calc { .. }) => Some(TrackSize::FitContent(v)),
                _ => None,
            };
        }
        Some(_) => return None,
        None => {}
    }
    Some(match breadth(tok, u)? {
        M::Px(v) => TrackSize::Px(v),
        M::Percent(p) => TrackSize::Percent(p),
        M::Calc { px, percent } => TrackSize::Calc { px, percent },
        M::Fr(f) => TrackSize::Fr(f),
        M::Auto => TrackSize::Auto,
        M::MinContent => TrackSize::MinContent,
        M::MaxContent => TrackSize::MaxContent,
    })
}

/// A track size that is not a function of others.
fn breadth(tok: &str, u: Units) -> Option<MinMaxSize> {
    use MinMaxSize as M;
    let low = tok.to_ascii_lowercase();
    match low.as_str() {
        "auto" => return Some(M::Auto),
        "min-content" => return Some(M::MinContent),
        "max-content" => return Some(M::MaxContent),
        _ => {}
    }
    if let Some((name, args)) = low.strip_suffix(')').and_then(|t| t.split_once('(')) {
        if !is_math_fn(name) {
            return None;
        }
        return match eval_math_fn(name, args, u.em, u.rem, u.vp)? {
            Length::Px(v) => Some(M::Px(v.max(0.0))),
            Length::Percent(p) => Some(M::Percent(p.max(0.0))),
            Length::Calc { px, percent } => Some(M::Calc { px, percent }),
            // shortcut: `min()` / `clamp()` mixing lengths and percentages.
            _ => None,
        };
    }
    let unit_at = low.find(|c: char| c.is_ascii_alphabetic() || c == '%').unwrap_or(low.len());
    // `1e3px` is not looked at.
    let n: f32 = low[..unit_at].parse().ok().filter(|n: &f32| *n >= 0.0)?;
    let vp = u.vp;
    Some(match &low[unit_at..] {
        "" if n == 0.0 => M::Px(0.0),
        "px" => M::Px(n),
        "fr" => M::Fr(n),
        "%" => M::Percent(n),
        "em" => M::Px(n * u.em),
        "rem" => M::Px(n * u.rem),
        "vw" => M::Px(n / 100.0 * vp.width),
        "vh" => M::Px(n / 100.0 * vp.height),
        "vmin" => M::Px(n / 100.0 * vp.width.min(vp.height)),
        "vmax" => M::Px(n / 100.0 * vp.width.max(vp.height)),
        _ => M::Px(extra_dim_px(&low, u.em, vp)?),
    })
}

/// E201-M3: whether the value of a `grid` longhand, `grid-row` … or `grid-area` is one;
/// `None`: not judged here.
pub(crate) fn valid(prop: &str, value: &str) -> Option<bool> {
    let comps = starfish_css::parse_component_values(value);
    let u = Units { em: 16.0, rem: 16.0, vp: Viewport::from_width(800.0) };
    // (`1.0` and `+-3` are no integers.)
    let integers = || split_ws_top(&value.replace('/', " / ")).iter().all(|t| {
        let digits = t.trim_start_matches(['+', '-']);
        !digits.starts_with(|c: char| c.is_ascii_digit() || c == '.')
            || t.len() - digits.len() < 2 && digits.chars().all(|c| c.is_ascii_digit())
    });
    let sides = || comps.split(|c| matches!(c, Component::Raw(s) if s == "/"));
    let ok = match prop {
        "grid-row-start" | "grid-row-end" | "grid-column-start" | "grid-column-end" => integers() && placement(&comps).is_some(),
        "grid-row" | "grid-column" => integers() && lines(&comps).is_some(),
        "grid-area" => integers() && sides().count() <= 4 && sides().all(|s| placement(s).is_some()),
        "grid-template-columns" | "grid-template-rows" => track_list(&comps, u).is_some(),
        "grid-template-areas" => template_areas(&comps).is_some(),
        "grid-auto-columns" | "grid-auto-rows" => auto_tracks(&comps, u).is_some_and(|t| !t.is_empty()),
        _ => return None,
    };
    // A math function may be one that is not known here: is it all right with another
    // value in its place?
    let plain = if ok { value.to_string() } else { without_math(value, if prop.contains("emplate") || prop.contains("auto") { "1px" } else { "1" }) };
    if plain != value {
        let count = plain.contains("repeat(1px"); // (a number of repetitions)
        return if count { None } else { valid(prop, &plain).filter(|v| !v) };
    }
    Some(ok)
}

/// `value` with `with` for each math function.
fn without_math(value: &str, with: &str) -> String {
    let (mut out, mut rest) = (String::new(), value);
    while let Some(open) = rest.find('(') {
        let name = rest[..open].trim_end_matches(|c: char| c.is_ascii_alphanumeric() || c == '-').len();
        let mut depth = 0;
        let end = rest[open..].find(|c| {
            depth += i32::from(c == '(') - i32::from(c == ')');
            depth == 0
        });
        match end {
            Some(end) if is_math_fn(&rest[name..open].to_ascii_lowercase()) => {
                out += &rest[..name];
                out += with;
                rest = &rest[open + end + 1..];
            }
            _ => {
                out += &rest[..=open];
                rest = &rest[open + 1..];
            }
        }
    }
    out + rest
}

/// The parts of a `grid` or `grid-template` value: strings, `[names]`, `/`, sizes.
pub(crate) fn pieces(value: &str) -> Vec<&str> {
    let (mut out, mut depth, mut quote, mut from) = (Vec::new(), 0, None, 0);
    let mut end = |from: &mut usize, at: usize, next: usize| {
        if *from < at {
            out.push(&value[*from..at]);
        }
        *from = next;
    };
    for (i, c) in value.char_indices() {
        let next = i + c.len_utf8();
        match c {
            _ if quote.is_some() => {
                if quote == Some(c) {
                    quote = None;
                    if depth == 0 {
                        end(&mut from, next, next);
                    }
                }
            }
            '"' | '\'' => {
                if depth == 0 {
                    end(&mut from, i, i);
                }
                quote = Some(c);
            }
            '(' => depth += 1,
            '[' => {
                if depth == 0 {
                    end(&mut from, i, i);
                }
                depth += 1;
            }
            ')' | ']' => {
                depth -= 1;
                if depth == 0 {
                    end(&mut from, next, next);
                }
            }
            '/' if depth == 0 => {
                end(&mut from, i, i);
                end(&mut from, next, next);
            }
            _ if c.is_whitespace() && depth == 0 => end(&mut from, i, next),
            _ => {}
        }
    }
    end(&mut from, value.len(), value.len());
    out
}

/// E201-M3: the rows, columns and areas of a `grid-template` value, as specified.
fn split_template(value: &str) -> Option<[String; 3]> {
    let parts = pieces(value);
    if matches!(parts[..], [p] if p.eq_ignore_ascii_case("none")) {
        return Some(["none", "none", "none"].map(String::from));
    }
    let slash = parts.iter().position(|p| *p == "/");
    let (rows, cols) = (&parts[..slash.unwrap_or(parts.len())], slash.map(|i| parts[i + 1..].join(" ")));
    let list = |prop: &str, text: &str| {
        (valid(prop, text) != Some(false)).then(|| specified_grid(prop, text).unwrap_or_else(|| text.to_string()))
    };
    let is_string = |p: &str| p.starts_with(['"', '\'']);
    if !rows.iter().any(|p| is_string(p)) {
        return Some([list("grid-template-rows", &rows.join(" "))?, list("grid-template-columns", &cols?)?, "none".into()]);
    }
    let cols = match cols {
        // Only a list of tracks can be here.
        Some(c) if ["none", "subgrid", "repeat("].iter().any(|w| c.to_ascii_lowercase().contains(w)) => return None,
        Some(c) => list("grid-template-columns", &c)?,
        None => "none".into(),
    };
    let (mut sizes, mut strings) = (Vec::<String>::new(), Vec::new());
    // How many sets of names since the last string, and whether that has a size.
    let (mut names, mut sized) = (0, true);
    for p in rows {
        if is_string(p) {
            if !sized && names == 0 {
                sizes.push("auto".into());
            }
            if names > if strings.is_empty() { 1 } else { 2 } {
                return None;
            }
            strings.push(*p);
            (names, sized) = (0, false);
        } else if let Some(set) = p.strip_prefix('[') {
            if !sized && names == 0 {
                sizes.push("auto".into());
                sized = true;
            }
            names += 1;
            let set = set.strip_suffix(']')?.split_ascii_whitespace().collect::<Vec<_>>().join(" ");
            match sizes.last_mut().filter(|l| l.starts_with('[')) {
                _ if set.is_empty() => {}
                Some(last) => last.insert_str(last.len() - 1, &format!(" {set}")),
                None => sizes.push(format!("[{set}]")),
            }
        } else {
            if sized || valid("grid-auto-rows", p) == Some(false) {
                return None;
            }
            sizes.push(p.to_string());
            sized = true;
        }
    }
    if !sized {
        sizes.push("auto".into());
    }
    if names > 1 {
        return None;
    }
    let areas = template_areas(&starfish_css::parse_component_values(&strings.join(" ")))?;
    Some([list("grid-template-rows", &sizes.join(" "))?, cols, crate::serialize::areas(&areas)])
}

/// E201-M3: the longhands of `grid-template`, or of `grid` (then also the `auto` rows,
/// columns and flow).
pub(crate) fn split_shorthand(name: &str, value: &str) -> Option<Vec<String>> {
    let parts = pieces(value);
    let flows = |p: &&str| p.eq_ignore_ascii_case("auto-flow");
    if name == "grid-template" || !parts.iter().any(flows) {
        let mut out = split_template(value)?.to_vec();
        if name == "grid" {
            out.extend(["auto", "auto", "row"].map(String::from));
        }
        return Some(out);
    }
    let slash = parts.iter().position(|p| *p == "/")?;
    let (rows, cols) = (&parts[..slash], &parts[slash + 1..]);
    let by_column = cols.iter().any(flows);
    let (auto, given) = if by_column { (cols, rows) } else { (rows, cols) };
    let dense = |p: &str| p.eq_ignore_ascii_case("dense");
    let (is_dense, sizes) = match auto {
        [a, b, rest @ ..] if flows(a) && dense(b) || dense(a) && flows(b) => (true, rest),
        [a, rest @ ..] if flows(a) => (false, rest),
        _ => return None,
    };
    let list = |prop: &str, text: String| {
        (valid(prop, &text) != Some(false)).then(|| specified_grid(prop, &text).unwrap_or(text))
    };
    let auto = if sizes.is_empty() { "auto".into() } else { list("grid-auto-rows", sizes.join(" "))? };
    let given = list("grid-template-columns", given.join(" "))?;
    let (none, initial) = (String::from("none"), String::from("auto"));
    Some(match (by_column, is_dense) {
        (true, d) => vec![given, none.clone(), none, initial, auto, if d { "column dense" } else { "column" }.into()],
        (false, d) => vec![none.clone(), given, none, auto, initial, if d { "dense" } else { "row" }.into()],
    })
}

/// E201-M3: `grid-template` or `grid` from the values `v` of its longhands; empty when
/// it cannot say them.
pub(crate) fn join_shorthand(name: &str, v: &[String]) -> String {
    let [rows, cols, areas, auto @ ..] = v else { return String::new() };
    let of = |v: &str| if v == "auto" { String::new() } else { format!(" {v}") };
    if let ("grid", [auto_rows, auto_cols, flow]) = (name, auto) {
        if [auto_rows.as_str(), auto_cols, flow] != ["auto", "auto", "row"] {
            let dense = if flow.contains("dense") { " dense" } else { "" };
            return match flow.contains("column") {
                _ if areas != "none" => String::new(),
                true if cols == "none" && auto_rows == "auto" => format!("{rows} / auto-flow{dense}{}", of(auto_cols)),
                false if rows == "none" && auto_cols == "auto" => format!("auto-flow{dense}{} / {cols}", of(auto_rows)),
                _ => String::new(),
            };
        }
    }
    if areas == "none" {
        return if rows == "none" && cols == "none" { "none".into() } else { format!("{rows} / {cols}") };
    }
    let plain = |v: &str| !["repeat(", "subgrid"].iter().any(|w| v.contains(w));
    if !plain(cols) || !plain(rows) || rows == "none" {
        return String::new();
    }
    let mut strings = pieces(areas).into_iter();
    let mut out: Vec<String> = Vec::new();
    for p in pieces(rows) {
        if p.starts_with('[') {
            out.push(p.into());
            continue;
        }
        let Some(s) = strings.next() else { return String::new() };
        out.push(format!("{s}{}", of(p)));
    }
    if strings.next().is_some() {
        return String::new();
    }
    if cols != "none" {
        out.push(format!("/ {cols}"));
    }
    out.join(" ")
}

/// E201-M3: a `<grid-line>` as CSSOM writes it, and whether a missing line at its
/// other side has this name too.
pub(crate) fn line_text(value: &str) -> Option<(String, bool)> {
    let side = placement(&starfish_css::parse_component_values(value))?;
    Some((crate::serialize::placement(&side), opposite(side) != GridPlacement::Auto))
}

/// E201-M3: a value of a `grid` longhand as CSSOM writes it.
pub fn specified_grid(prop: &str, value: &str) -> Option<String> {
    match prop {
        "grid-row-start" | "grid-row-end" | "grid-column-start" | "grid-column-end" => Some(line_text(value)?.0),
        "grid-template-areas" => Some(crate::serialize::areas(&template_areas(&starfish_css::parse_component_values(value))?))
            .filter(|v| !v.is_empty()),
        "grid-auto-flow" => {
            let low = value.to_ascii_lowercase();
            let has = |w: &str| low.split_ascii_whitespace().any(|t| t == w);
            Some(match (has("column"), has("dense")) {
                (true, true) => "column dense",
                (true, false) => "column",
                (false, true) => "dense",
                (false, false) => "row",
            }.into())
        }
        "grid-template-columns" | "grid-template-rows" if !value.to_ascii_lowercase().starts_with("subgrid") => {
            let mut out = value.replace("[ ]", "[]");
            for (from, to) in [(" []", ""), ("[] ", "")] {
                out = out.replace(from, to);
            }
            Some(out.split(' ').map(|t| if t == "0" { "0px" } else { t }).collect::<Vec<_>>().join(" "))
        }
        _ => None,
    }
}

/// `grid-template`: `none`, rows `/` columns, or strings of areas with the
/// size of their row after them `/` columns.
pub(crate) fn apply_template(style: &mut ComputedStyle, comps: &[Component], u: Units) -> Option<()> {
    let slash = comps.iter().position(|c| matches!(c, Component::Raw(t) if t == "/"));
    let (rows, cols) = match slash {
        Some(i) => (&comps[..i], Some(&comps[i + 1..])),
        None => (comps, None),
    };
    let none = matches!(comps, [Component::Keyword(k)] if k.eq_ignore_ascii_case("none"));
    let mut areas = Vec::new();
    let rows = if rows.iter().any(|c| matches!(c, Component::Str(_))) {
        let strings = rows.iter().filter(|c| matches!(c, Component::Str(_)));
        areas = template_areas(&strings.cloned().collect::<Vec<_>>())?;
        let mut list = TrackList::default();
        for (strings, part) in rows.split(|c| matches!(c, Component::Str(_))).enumerate() {
            // What follows a string: the size of its row, then line names.
            if matches!(part.first(), None | Some(Component::Raw(_))) {
                list.sizes.resize(strings, TrackSize::Auto);
            }
            // (The names after a row and those before the next are at one line.)
            tracks(&text_of(part)?.replace("] [", " "), u, false, &mut list)?;
            if list.sizes.len() != strings {
                return None;
            }
        }
        list
    } else if none || slash.is_some() {
        track_list(rows, u)?
    } else {
        return None;
    };
    let cols = match cols {
        Some(c) => track_list(c, u)?,
        None => TrackList::default(),
    };
    set_rows(style, rows);
    set_columns(style, cols);
    style.grid_template_areas = areas;
    Some(())
}

/// `grid`: `grid-template`, or one axis of `auto-flow` and tracks in the other.
pub(crate) fn apply_grid(style: &mut ComputedStyle, comps: &[Component], u: Units) -> Option<()> {
    let is = |c: &Component, kw: &str| matches!(c, Component::Keyword(k) if k.eq_ignore_ascii_case(kw));
    let mut style_then = style.clone();
    let s = &mut style_then;
    (s.grid_auto_rows, s.grid_auto_columns) = (Vec::new(), Vec::new());
    (s.grid_auto_flow_dense, s.grid_auto_flow_column) = (false, false);
    if !comps.iter().any(|c| is(c, "auto-flow")) {
        apply_template(s, comps, u)?;
    } else {
        let slash = comps.iter().position(|c| matches!(c, Component::Raw(t) if t == "/"))?;
        let (rows, cols) = (&comps[..slash], &comps[slash + 1..]);
        let by_column = cols.iter().any(|c| is(c, "auto-flow"));
        let (auto, given) = if by_column { (cols, rows) } else { (rows, cols) };
        s.grid_auto_flow_column = by_column;
        s.grid_auto_flow_dense = auto.iter().any(|c| is(c, "dense"));
        let sizes: Vec<Component> =
            auto.iter().filter(|c| !is(c, "auto-flow") && !is(c, "dense")).cloned().collect();
        let sizes = auto_tracks(&sizes, u)?;
        let given = track_list(given, u)?;
        if by_column {
            s.grid_auto_columns = sizes;
            set_rows(s, given);
            set_columns(s, TrackList::default());
        } else {
            s.grid_auto_rows = sizes;
            set_columns(s, given);
            set_rows(s, TrackList::default());
        }
        s.grid_template_areas = Vec::new();
    }
    *style = style_then;
    Some(())
}

/// `grid-auto-rows` / `-columns`: track sizes alone.
pub(crate) fn auto_tracks(comps: &[Component], u: Units) -> Option<Vec<TrackSize>> {
    let text = text_of(comps)?;
    split_ws_top(&text).into_iter().map(|t| track_size(t, u)).collect()
}

pub(crate) fn set_columns(style: &mut ComputedStyle, list: TrackList) {
    style.grid_template_columns = list.sizes;
    style.grid_template_columns_autorepeat = list.repeat;
    style.grid_column_names = list.names;
    style.subgrid_columns = list.subgrid;
}

pub(crate) fn set_rows(style: &mut ComputedStyle, list: TrackList) {
    style.grid_template_rows = list.sizes;
    style.grid_template_rows_autorepeat = list.repeat;
    style.grid_row_names = list.names;
    style.subgrid_rows = list.subgrid;
}

/// `grid-template-areas`: a list of quoted row strings → a 2D name grid, names
/// as written, a run of `.` as `"."`. `None` when no row strings are present.
pub(crate) fn template_areas(comps: &[Component]) -> Option<Vec<Vec<String>>> {
    if matches!(comps, [Component::Keyword(k)] if k.eq_ignore_ascii_case("none")) {
        return Some(Vec::new());
    }
    // E141-M2: a name is made of what an identifier is.
    let part = |ch: char| ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_') || !ch.is_ascii();
    let cell = |tok: &str| match tok.chars().all(|ch| ch == '.') {
        true => Some(".".to_string()),
        false => tok.chars().all(part).then(|| tok.to_string()),
    };
    let row = |c: &Component| match c {
        Component::Str(s) => s.split_ascii_whitespace().map(cell).collect::<Option<_>>(),
        _ => None,
    };
    let rows: Vec<Vec<String>> = comps.iter().map(row).collect::<Option<_>>()?;
    // Each row is as long as the first, with at least a cell.
    let cells = rows.first()?.len();
    // E201-M3: and each name is a rectangle.
    let filled = |name: &String| {
        let at = |r: &Vec<String>| (r.iter().position(|c| c == name), r.iter().rposition(|c| c == name));
        let of: Vec<_> = rows.iter().enumerate().map(|(i, r)| (i, at(r))).filter(|r| r.1 .0.is_some()).collect();
        let (Some((top, (Some(l), Some(r)))), Some((bottom, _))) = (of.first(), of.last()) else { return true };
        rows[*top..=*bottom].iter().all(|row| row.get(*l..=*r).is_some_and(|c| c.iter().all(|c| c == name)))
            && of.iter().all(|x| x.1 == (Some(*l), Some(*r)))
    };
    let ok = cells > 0 && rows.iter().all(|r| r.len() == cells);
    (ok && rows.iter().flatten().filter(|c| *c != ".").all(filled)).then_some(rows)
}

/// One `<grid-line>`: `auto`, or `span` and a number and a name in any order.
pub(crate) fn placement(comps: &[Component]) -> Option<GridPlacement> {
    let (mut span, mut number, mut name) = (false, None, None);
    for (i, c) in comps.iter().enumerate() {
        match c {
            Component::Keyword(k) if k.eq_ignore_ascii_case("auto") => {
                return (comps.len() == 1).then_some(GridPlacement::Auto);
            }
            // (`span` is not between the number and the name.)
            Component::Keyword(k) if k.eq_ignore_ascii_case("span") && !span && (i == 0 || i + 1 == comps.len()) => span = true,
            Component::Keyword(k) if name.is_none() && is_name(k) => name = Some(LineName::new(k)),
            Component::Number(n) if number.is_none() && *n != 0.0 && n.fract() == 0.0 => {
                number = Some(*n as i32);
            }
            _ => return None,
        }
    }
    if span && number.is_some_and(|n| n < 0) {
        return None;
    }
    match (name, number) {
        (Some(name), n) => Some(GridPlacement::Named { name, nth: n.filter(|n| !span || *n != 1).unwrap_or(0), span }),
        (None, Some(n)) if span => Some(GridPlacement::Span(n as u32)),
        (None, Some(n)) => Some(GridPlacement::Line(n)),
        (None, None) => None,
    }
}

/// `grid-column` / `grid-row`: a start and, after a `/`, an end.
pub(crate) fn lines(comps: &[Component]) -> Option<GridLine> {
    let sides: Vec<_> = comps.split(|c| matches!(c, Component::Raw(s) if s == "/")).collect();
    let start = placement(sides[0])?;
    let end = match sides.get(1) {
        Some(s) => placement(s)?,
        None => opposite(start),
    };
    (sides.len() <= 2).then_some(GridLine { start, end })
}

/// The other line when only `side` is given: the same name, else `auto`.
fn opposite(side: GridPlacement) -> GridPlacement {
    match side {
        GridPlacement::Named { nth: 0, span: false, .. } => side,
        _ => GridPlacement::Auto,
    }
}

/// `grid-area`: one name (an area, or lines of that name), or up to four lines:
/// row start, column start, row end, column end.
pub(crate) fn apply_area(style: &mut ComputedStyle, comps: &[Component]) -> Option<()> {
    let sides = comps.split(|c| matches!(c, Component::Raw(s) if s == "/"));
    let sides = sides.map(placement).collect::<Option<Vec<_>>>()?;
    let (row, get) = (sides[0], |i: usize| sides.get(i).copied());
    let col = get(1).unwrap_or(opposite(row));
    let row_end = get(2).unwrap_or(opposite(row));
    let col_end = get(3).unwrap_or(opposite(col));
    if sides.len() > 4 {
        return None;
    }
    style.grid_row = GridLine { start: row, end: row_end };
    style.grid_column = GridLine { start: col, end: col_end };
    Some(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use starfish_css::parse_component_values;

    fn units() -> Units {
        Units { em: 10.0, rem: 16.0, vp: Viewport::from_width(800.0) }
    }

    fn list(text: &str) -> Option<TrackList> {
        track_list(&parse_component_values(text), units())
    }

    #[test]
    fn track_lists() {
        use TrackSize as T;
        let l = list("[a] 20px [b c] repeat(2, [x] 1fr 2em [y]) [z]").unwrap();
        assert_eq!(l.sizes, [T::Px(20.0), T::Fr(1.0), T::Px(20.0), T::Fr(1.0), T::Px(20.0)]);
        let names: Vec<_> = l.names.iter().map(|n| (n.name, n.line)).collect();
        let at = |n, line| (LineName::new(n), line);
        assert_eq!(
            names,
            [at("a", 0), at("b", 1), at("c", 1), at("x", 1), at("y", 3), at("x", 3), at("y", 5), at("z", 5)]
        );
        let l = list("10px repeat(auto-fill, minmax(min(100%, 50px), 1fr) 5px) 20px");
        assert_eq!(l, None, "a `min()` of a percentage is not supported");
        let l = list("10px repeat(auto-fit, minmax(calc(2 * 25px), 1fr) 5px) [e] 20px").unwrap();
        let repeat = l.repeat.unwrap();
        assert_eq!(repeat.tracks, [T::MinMax(MinMaxSize::Px(50.0), MinMaxSize::Fr(1.0)), T::Px(5.0)]);
        assert_eq!((repeat.at, l.sizes.len(), l.names[0].part), (1, 2, ListPart::After));
        assert_eq!(list("calc(100% - 10px)").unwrap().sizes, [T::Calc { px: -10.0, percent: 100.0 }]);
        for bad in ["10px foo", "minmax(1fr, 10px)", "[auto] 10px", "-5px", "repeat(0, 1px)", "[a]", "1px / 2px"] {
            assert_eq!(list(bad), None, "{bad}");
        }
    }

    #[test]
    fn shorthands() {
        let mut s = ComputedStyle::initial();
        let c = parse_component_values("[top] 'a b' 40px [mid] 'c c' / 1fr auto");
        apply_template(&mut s, &c, units()).unwrap();
        assert_eq!(s.grid_template_rows, [TrackSize::Px(40.0), TrackSize::Auto]);
        assert_eq!(s.grid_row_names.iter().map(|n| n.line).collect::<Vec<_>>(), [0, 1]);
        assert_eq!((s.grid_template_columns.len(), s.grid_template_areas.len()), (2, 2));
        apply_grid(&mut s, &parse_component_values("auto-flow dense 20px / 1fr 1fr"), units()).unwrap();
        assert_eq!(s.grid_auto_rows, [TrackSize::Px(20.0)]);
        assert!(s.grid_auto_flow_dense && !s.grid_auto_flow_column);
        assert!(s.grid_template_rows.is_empty() && s.grid_template_areas.is_empty());
        let named = |nth, span| GridPlacement::Named { name: LineName::new("x"), nth, span };
        assert_eq!(lines(&parse_component_values("x")).unwrap().end, named(0, false));
        assert_eq!(lines(&parse_component_values("2 x / span x")).unwrap().end, named(0, true));
        assert_eq!(lines(&parse_component_values("1 2")), None);
    }

    /// E201-M3
    #[test]
    fn lines_and_lists_as_cssom_has_them() {
        for (p, v) in [("grid-row", "1.0"), ("grid-column", "4 5"), ("grid-row", "8 / /"), ("grid-row-start", "+-3"),
            ("grid-area", "'a'"), ("grid-template-rows", "-5fr"), ("grid-auto-rows", "none")] {
            assert_eq!(valid(p, v), Some(false), "{p}: {v}");
        }
        for (p, v) in [("grid-row", "span 2 / Az"), ("grid-area", "auto / 1 / 2 / -3"), ("grid-template-columns", "none")] {
            assert_eq!(valid(p, v), Some(true), "{p}: {v}");
        }
        for (p, v) in [("grid-row", "2 span a"), ("grid-template-rows", "minmax(5fr, calc(1em + 1px))"),
            ("grid-template-rows", "minmax(-1px, auto)"), ("grid-template-areas", "'a b a'"), ("grid-template-areas", "'a b' 'b b'")] {
            assert_eq!(valid(p, v), Some(false), "{p}: {v}");
        }
        assert_eq!(valid("grid-template-areas", "'a a b' 'a a .'"), Some(true));
        assert_eq!(line_text("a 1").unwrap().0, "1 a");
        assert_eq!(valid("grid-template-rows", "émin(1px"), Some(false));
        assert_eq!(valid("grid-template-rows", "émin(1px) é("), Some(false));
        let mut s = ComputedStyle::initial();
        let c = parse_component_values("'a' [x] [y] 'b' / 1px");
        apply_template(&mut s, &c, units()).expect("a set after a row and one before the next");
        assert_eq!(s.grid_row_names.iter().map(|n| n.line).collect::<Vec<_>>(), [1, 1]);
        assert_eq!(line_text("az -2 "), Some(("-2 az".into(), false)));
        assert_eq!(line_text("AuTo"), Some(("auto".into(), false)));
        assert_eq!(specified_grid("grid-auto-flow", "dense row").as_deref(), Some("dense"));
        assert_eq!(specified_grid("grid-template-rows", "[] 1px [] 2em []").as_deref(), Some("1px 2em"));
        for (name, given, want) in [
            ("grid-template", "[a] 'x x' [b] [c] 'y .' 1fr [d] / auto 1fr", "[a] \"x x\" [b c] \"y .\" 1fr [d] / auto 1fr"),
            ("grid-template", "none / []  2px", "none / 2px"),
            ("grid", "10px / dense auto-flow 20px", "10px / auto-flow dense 20px"),
            ("grid", "auto-flow auto / 1px", "none / 1px"),
        ] {
            assert_eq!(join_shorthand(name, &split_shorthand(name, given).unwrap()), want);
        }
        assert_eq!(split_shorthand("grid-template", "[a] 'x x' [b] [c] 'y .' 1fr").unwrap()[0], "[a] auto [b c] 1fr");
        for bad in ["'a' 1px 2px", "[] [] 'a'", "'a' [b] [c]", "1px", "'a' / repeat(2, 1px)", "auto-flow / auto-flow"] {
            assert_eq!(split_shorthand("grid", bad), None, "{bad}");
        }
        let mut s = ComputedStyle::initial();
        let text = "[A] 1px repeat(auto-fill, [b] minmax(1px, 2fr) [c]) [d] 3px";
        set_columns(&mut s, list(text).unwrap());
        assert_eq!(crate::serialize::value(&s, None, "grid-template-columns").as_deref(), Some(text));
    }
}
