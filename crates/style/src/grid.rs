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
            let known = names.iter().position(|n| n.eq_ignore_ascii_case(name));
            LineName(known.unwrap_or_else(|| {
                names.push(name.to_ascii_lowercase());
                names.len() - 1
            }) as u32)
        })
    }

    /// E108-M3: the name as written (lowercased).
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
    let mut toks = split_ws_top(&text).into_iter();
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
        && !["auto", "span"].iter().any(|k| s.eq_ignore_ascii_case(k))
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
            tracks(&text_of(part)?, u, false, &mut list)?;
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
    style.grid_masonry_rows = false;
}

/// `grid-template-areas`: a list of quoted row strings → a 2D name grid, names
/// lowercased, a run of `.` as `"."`. `None` when no row strings are present.
pub(crate) fn template_areas(comps: &[Component]) -> Option<Vec<Vec<String>>> {
    if matches!(comps, [Component::Keyword(k)] if k.eq_ignore_ascii_case("none")) {
        return Some(Vec::new());
    }
    // E141-M2: a name is made of what an identifier is.
    let part = |ch: char| ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_') || !ch.is_ascii();
    let cell = |tok: &str| match tok.chars().all(|ch| ch == '.') {
        true => Some(".".to_string()),
        false => tok.chars().all(part).then(|| tok.to_ascii_lowercase()),
    };
    let row = |c: &Component| match c {
        Component::Str(s) => s.split_ascii_whitespace().map(cell).collect::<Option<_>>(),
        _ => None,
    };
    let rows: Vec<Vec<String>> = comps.iter().map(row).collect::<Option<_>>()?;
    // Each row is as long as the first, with at least a cell.
    let cells = rows.first()?.len();
    (cells > 0 && rows.iter().all(|r| r.len() == cells)).then_some(rows)
}

/// One `<grid-line>`: `auto`, or `span` and a number and a name in any order.
pub(crate) fn placement(comps: &[Component]) -> Option<GridPlacement> {
    let (mut span, mut number, mut name) = (false, None, None);
    for c in comps {
        match c {
            Component::Keyword(k) if k.eq_ignore_ascii_case("auto") => {
                return (comps.len() == 1).then_some(GridPlacement::Auto);
            }
            Component::Keyword(k) if !span && k.eq_ignore_ascii_case("span") => span = true,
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
        (Some(name), n) => Some(GridPlacement::Named { name, nth: n.unwrap_or(1), span }),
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
        GridPlacement::Named { nth: 1, span: false, .. } => side,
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
        assert_eq!(lines(&parse_component_values("x")).unwrap().end, named(1, false));
        assert_eq!(lines(&parse_component_values("2 x / span x")).unwrap().end, named(1, true));
        assert_eq!(lines(&parse_component_values("1 2")), None);
    }
}
