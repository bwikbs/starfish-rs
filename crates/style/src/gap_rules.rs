//! E214-M1: the lines in the gaps of a container (CSS Gaps 1 §3, §4): `row-rule-*` and
//! `column-rule-*`, their shorthands and lists with `repeat()`.

use std::rc::Rc;

use starfish_css::{Component, Rgba, parse_component_values, split_ws_top};

use crate::serialize::{color, length as length_text, num};
use crate::shorthands::{commas, line, longhands};
use crate::{BorderStyle, ComputedStyle, Length};

/// A value of a list, or a `repeat()` of some: how often, `None` for `auto`.
#[derive(Debug, Clone, PartialEq)]
enum Item<T> {
    One(T),
    Repeat(Option<u32>, Vec<T>),
}

impl<T> Item<T> {
    fn values(&self) -> &[T] {
        match self {
            Item::One(v) => std::slice::from_ref(v),
            Item::Repeat(_, v) => v,
        }
    }

    /// How many gaps it is for; an `auto` one: none for sure.
    fn len(&self) -> u64 {
        match self {
            Item::One(_) => 1,
            Item::Repeat(n, v) => u64::from(n.unwrap_or(0)) * v.len() as u64,
        }
    }

    fn is_auto(&self) -> bool {
        matches!(self, Item::Repeat(None, _))
    }

    fn map<U>(&self, f: impl FnMut(&T) -> U) -> Item<U> {
        match self {
            Item::One(v) => Item::One([v].map(f).into_iter().next().expect("one")),
            Item::Repeat(n, v) => Item::Repeat(*n, v.iter().map(f).collect()),
        }
    }
}

/// The value of `*-rule-width`, `-style` or `-color`.
#[derive(Debug, Clone, PartialEq)]
pub struct RuleList<T>(Vec<Item<T>>);

/// The `i`th value of `items`, which there is.
fn nth<T>(items: &[Item<T>], mut i: u64) -> Option<&T> {
    for item in items {
        if i < item.len() {
            return item.values().get((i % item.values().len() as u64) as usize);
        }
        i -= item.len();
    }
    None
}

impl<T> RuleList<T> {
    /// The value for gap `i` of `n` (§4.6).
    pub fn at(&self, i: u32, n: u32) -> &T {
        let (i, n) = (u64::from(i), u64::from(n));
        let count = |items: &[Item<T>]| items.iter().map(Item::len).sum::<u64>();
        let found = match self.0.iter().position(Item::is_auto) {
            None => nth(&self.0, i % count(&self.0)),
            Some(auto) => {
                let (before, after) = (&self.0[..auto], &self.0[auto + 1..]);
                let lead = count(before);
                let trail = n.saturating_sub(count(after)).max(lead);
                let values = self.0[auto].values();
                match i {
                    i if i < lead => nth(before, i),
                    i if i >= trail => nth(after, i - trail),
                    i => values.get(((i - lead) % values.len() as u64) as usize),
                }
            }
        };
        found.unwrap_or(&self.0[0].values()[0])
    }

    fn any(&self, f: impl Fn(&T) -> bool) -> bool {
        self.0.iter().any(|i| i.values().iter().any(&f))
    }

    fn map<U>(&self, mut f: impl FnMut(&T) -> U) -> RuleList<U> {
        RuleList(self.0.iter().map(|i| i.map(&mut f)).collect())
    }

    /// `text` as a list, each value read by `value`.
    fn parse(text: &str, value: impl Fn(&str) -> Option<T>) -> Option<Self> {
        let mut items = Vec::new();
        for part in commas(text) {
            let lower = part.to_ascii_lowercase();
            let Some(args) = lower
                .strip_prefix("repeat(")
                .and_then(|_| part[7..].strip_suffix(')'))
            else {
                items.push(Item::One(value(part)?));
                continue;
            };
            let args = commas(args);
            let (times, values) = args.split_first()?;
            let times = match times.eq_ignore_ascii_case("auto") {
                true => None,
                false => Some(integer(times)?),
            };
            if values.is_empty() || times.is_none() && items.iter().any(Item::is_auto) {
                return None;
            }
            items.push(Item::Repeat(
                times,
                values.iter().map(|v| value(v)).collect::<Option<_>>()?,
            ));
        }
        Some(RuleList(items))
    }
}

impl RuleList<String> {
    fn text(&self) -> String {
        let one = |i: &Item<String>| match i {
            Item::One(v) => v.clone(),
            Item::Repeat(n, v) => {
                format!(
                    "repeat({}, {})",
                    n.map_or("auto".into(), |n| n.to_string()),
                    v.join(", ")
                )
            }
        };
        self.0.iter().map(one).collect::<Vec<_>>().join(", ")
    }
}

/// `<integer [1,∞]>`, also as a math function.
fn integer(text: &str) -> Option<u32> {
    let n = match parse_component_values(text).as_slice() {
        [Component::Number(n)]
            if n.fract() == 0.0 && *n >= 1.0 && !text.contains(['.', 'e', 'E']) =>
        {
            *n
        }
        [Component::Function { name, raw_args }] if crate::calc::is_math_fn(name) => {
            crate::calc::eval_number(name, raw_args, 16.0, 16.0, Default::default())?
                .round()
                .max(1.0)
        }
        _ => return None,
    };
    Some(n as u32)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum RuleBreak {
    None,
    #[default]
    Normal,
    Intersection,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum RuleVisibility {
    All,
    Around,
    Between,
    #[default]
    Normal,
}

/// How the lines in the gaps of one axis go.
#[derive(Debug, Clone, PartialEq)]
pub struct GapRule {
    pub width: RuleList<f32>,
    pub style: RuleList<BorderStyle>,
    pub breaks: RuleBreak,
    pub visibility: RuleVisibility,
    /// At a cap: the start and the end; at a junction: the same. `None`: `overlap-join`.
    pub insets: [Option<Length>; 4],
}

impl GapRule {
    fn initial() -> GapRule {
        GapRule {
            width: RuleList(vec![Item::One(3.0)]),
            style: RuleList(vec![Item::One(BorderStyle::None)]),
            breaks: RuleBreak::Normal,
            visibility: RuleVisibility::Normal,
            insets: [const { Some(Length::Px(0.0)) }; 4],
        }
    }

    /// Whether there can be something to see.
    pub fn is_drawn(&self) -> bool {
        self.style.any(|s| !s.is_none()) && self.width.any(|w| *w > 0.0)
    }
}

/// Those of the row gaps, then those of the column gaps.
#[derive(Debug, Clone, PartialEq)]
pub struct GapRules {
    pub rules: [GapRule; 2],
    /// `rule-overlap: column-over-row`.
    pub column_over_row: bool,
}

fn initial() -> &'static GapRules {
    thread_local! {
        // (Once a thread: a `Length` does not go from one to another.)
        static INITIAL: &'static GapRules =
            Box::leak(Box::new(GapRules { rules: [GapRule::initial(), GapRule::initial()], column_over_row: false }));
    }
    INITIAL.with(|i| *i)
}

/// The colours of the lines in the row and the column gaps, `None` for `currentcolor`.
pub type RuleColors = [RuleList<Option<Rgba>>; 2];

fn plain() -> RuleList<Option<Rgba>> {
    RuleList(vec![Item::One(None)])
}

impl ComputedStyle {
    pub fn gap_rules(&self) -> &GapRules {
        self.gap_rules.as_deref().unwrap_or(initial())
    }

    /// The colour of the line in gap `i` of `n` of the axis `axis`, 0 the rows.
    pub fn rule_color(&self, axis: usize, i: u32, n: u32) -> Rgba {
        self.rule_colors
            .as_ref()
            .and_then(|c| *c[axis].at(i, n))
            .unwrap_or(self.color)
    }

    /// Whether the colours of the lines are all `currentcolor`.
    pub(crate) fn plain_rules(&self, axis: usize) -> bool {
        self.rule_colors.as_ref().is_none_or(|c| c[axis] == plain())
    }

    fn rules_mut(&mut self) -> &mut GapRules {
        Rc::make_mut(
            self.gap_rules
                .get_or_insert_with(|| Rc::new(initial().clone())),
        )
    }

    fn colors_mut(&mut self) -> &mut RuleColors {
        Rc::make_mut(
            self.rule_colors
                .get_or_insert_with(|| Rc::new([plain(), plain()])),
        )
    }
}

/// The axis and the rest of the name of a longhand: `row-rule-width` is `(0, "width")`.
fn parts(name: &str) -> Option<(usize, &str)> {
    match name.strip_prefix("row-rule-") {
        Some(part) => Some((0, part)),
        None => name.strip_prefix("column-rule-").map(|part| (1, part)),
    }
}

/// Whether `name` is a property here, a longhand or a shorthand.
pub(crate) fn is(name: &str) -> bool {
    let of = |p: &str| {
        name.strip_prefix(p)
            .is_some_and(|r| r.is_empty() || r.starts_with('-'))
    };
    of("rule") || of("row-rule") || of("column-rule")
}

const INSETS: [&str; 4] = [
    "inset-cap-start",
    "inset-cap-end",
    "inset-junction-start",
    "inset-junction-end",
];
const BREAKS: [(&str, RuleBreak); 3] = [
    ("none", RuleBreak::None),
    ("normal", RuleBreak::Normal),
    ("intersection", RuleBreak::Intersection),
];
const VISIBILITIES: [(&str, RuleVisibility); 4] = [
    ("all", RuleVisibility::All),
    ("around", RuleVisibility::Around),
    ("between", RuleVisibility::Between),
    ("normal", RuleVisibility::Normal),
];

/// What reads a value of one part of the page's grammar.
pub(crate) struct Read<'a> {
    pub width: &'a dyn Fn(&[Component]) -> Option<f32>,
    pub length: &'a dyn Fn(&[Component]) -> Option<Length>,
    /// (`None` for no colour; `currentcolor` is seen to here.)
    pub color: &'a dyn Fn(&[Component]) -> Option<Rgba>,
    pub style: &'a dyn Fn(&str) -> BorderStyle,
}

/// `name: text` is declared; an invalid value changes nothing.
pub(crate) fn apply(style: &mut ComputedStyle, name: &str, text: &str, read: &Read) {
    if longhands(name).is_some() {
        for (name, text) in expand(name, text).unwrap_or_default() {
            apply(style, name, &text, read);
        }
        return;
    }
    if crate::grammar::check(name, text) != Some(true) {
        return;
    }
    let word = text.trim().to_ascii_lowercase();
    if name == "rule-overlap" {
        style.rules_mut().column_over_row = word == "column-over-row";
        return;
    }
    let Some((axis, part)) = parts(name) else {
        return;
    };
    let values = |t: &str| parse_component_values(t);
    match part {
        "color" => {
            let one = |t: &str| match t.eq_ignore_ascii_case("currentcolor") {
                true => Some(None),
                false => (read.color)(&values(t)).map(Some),
            };
            if let Some(list) = RuleList::parse(text, one) {
                style.colors_mut()[axis] = list;
            }
            return;
        }
        "width" => {
            if let Some(list) = RuleList::parse(text, |t| (read.width)(&values(t))) {
                style.rules_mut().rules[axis].width = list;
            }
            return;
        }
        _ => {}
    }
    let rule = &mut style.rules_mut().rules[axis];
    match part {
        "style" => {
            if let Some(list) = RuleList::parse(text, |t| Some((read.style)(t))) {
                rule.style = list;
            }
        }
        "break" => {
            rule.breaks = BREAKS
                .iter()
                .find(|b| b.0 == word)
                .map_or(rule.breaks, |b| b.1)
        }
        "visibility-items" => {
            rule.visibility = VISIBILITIES
                .iter()
                .find(|v| v.0 == word)
                .map_or(rule.visibility, |v| v.1);
        }
        _ => {
            let Some(i) = INSETS.iter().position(|n| *n == part) else {
                return;
            };
            let length = (read.length)(&values(text));
            if word == "overlap-join" || length.is_some() {
                rule.insets[i] = length.filter(|_| word != "overlap-join");
            }
        }
    }
}

/// `name` of `dst` as `src` has it.
pub(crate) fn copy(dst: &mut ComputedStyle, src: &ComputedStyle, name: &str) {
    if let Some(all) = longhands(name) {
        all.iter().for_each(|n| copy(dst, src, n));
        return;
    }
    if name.ends_with("-rule-color") {
        let Some((axis, _)) = parts(name) else { return };
        if dst.rule_colors.is_some() || src.rule_colors.is_some() {
            dst.colors_mut()[axis] = src
                .rule_colors
                .as_ref()
                .map_or_else(plain, |c| c[axis].clone());
        }
        return;
    }
    if dst.gap_rules.is_none() && src.gap_rules.is_none() {
        return;
    }
    let from = src.gap_rules();
    if name == "rule-overlap" {
        dst.rules_mut().column_over_row = from.column_over_row;
        return;
    }
    let Some((axis, part)) = parts(name) else {
        return;
    };
    let (to, from) = (&mut dst.rules_mut().rules[axis], &from.rules[axis]);
    match part {
        "width" => to.width.clone_from(&from.width),
        "style" => to.style.clone_from(&from.style),
        "break" => to.breaks = from.breaks,
        "visibility-items" => to.visibility = from.visibility,
        _ => {
            if let Some(i) = INSETS.iter().position(|n| *n == part) {
                to.insets[i].clone_from(&from.insets[i]);
            }
        }
    }
}

/// The computed value of the longhand `name`.
pub(crate) fn text(s: &ComputedStyle, name: &str) -> Option<String> {
    let rules = s.gap_rules();
    if name == "rule-overlap" {
        return Some(
            if rules.column_over_row {
                "column-over-row"
            } else {
                "row-over-column"
            }
            .into(),
        );
    }
    let (axis, part) = parts(name)?;
    let rule = &rules.rules[axis];
    Some(match part {
        "width" => rule.width.map(|w| num(*w) + "px").text(),
        "style" => rule
            .style
            .map(|s| format!("{s:?}").to_ascii_lowercase())
            .text(),
        "color" => match &s.rule_colors {
            Some(c) => c[axis].map(|c| color(c.unwrap_or(s.color))).text(),
            None => color(s.color),
        },
        "break" => BREAKS.iter().find(|b| b.1 == rule.breaks)?.0.into(),
        "visibility-items" => VISIBILITIES
            .iter()
            .find(|v| v.1 == rule.visibility)?
            .0
            .into(),
        _ => {
            let i = INSETS.iter().position(|n| *n == part)?;
            rule.insets[i]
                .as_ref()
                .map_or("overlap-join".into(), length_text)
        }
    })
}

/// Whether `value` is in the grammar of the longhand `name`; `ok` tells for a value of a list.
pub(crate) fn valid(name: &str, value: &str, ok: impl Fn(&str, &str) -> bool) -> bool {
    let word = value.trim();
    if name == "rule-overlap" {
        return matches!(word, "row-over-column" | "column-over-row");
    }
    match parts(name).map(|p| p.1) {
        Some(part @ ("width" | "style" | "color")) => {
            RuleList::parse(value, |t| ok(part, t).then_some(())).is_some()
        }
        Some("break") => BREAKS.iter().any(|b| b.0 == word),
        Some("visibility-items") => VISIBILITIES.iter().any(|v| v.0 == word),
        Some(part) if INSETS.contains(&part) => word == "overlap-join" || ok("inset", word),
        _ => false,
    }
}

/// `value` of the shorthand `name` as the values of its longhands.
pub(crate) fn expand(name: &str, value: &str) -> Option<Vec<(&'static str, String)>> {
    let names = longhands(name)?;
    let part = name
        .trim_start_matches("row-")
        .trim_start_matches("column-")
        .trim_start_matches("rule");
    let part = part.trim_start_matches('-');
    let all =
        |of: &dyn Fn(&str) -> String| Some(names.iter().map(|n| (*n, of(n))).collect::<Vec<_>>());
    if part.is_empty() {
        let lines = RuleList::parse(value, |t| {
            line(t, ["medium", "none", "currentcolor"]).filter(|l| !t.is_empty() && l[1] != "auto")
        })?;
        return all(&|n| {
            let i = ["width", "style", "color"]
                .iter()
                .position(|p| n.ends_with(p))
                .unwrap_or(0);
            lines.map(|l| l[i].clone()).text()
        });
    }
    if !part.starts_with("inset") {
        return all(&|_| value.trim().into());
    }
    let two = |v: &str| match split_ws_top(v).as_slice() {
        [a] => Some([zero(a), zero(a)]),
        [a, b] => Some([zero(a), zero(b)]),
        _ => None,
    };
    // `inset-start` and `inset-end` have one value, just `inset` has a `/`.
    let sides = match value.split_once('/').filter(|_| part == "inset") {
        Some((cap, junction)) => [two(cap)?, two(junction)?],
        None => [two(value)?, two(value)?],
    };
    if part.ends_with("start") || part.ends_with("end") {
        split_ws_top(value).get(1).is_none().then_some(())?;
    }
    all(&|n| sides[usize::from(n.contains("junction"))][usize::from(n.ends_with("end"))].clone())
}

fn zero(t: &str) -> String {
    if t == "0" {
        "0px".into()
    } else {
        t.to_ascii_lowercase()
    }
}

/// The value of the shorthand `name` of longhands that are as `get` tells, empty where there
/// is none (§4.8). `line` writes a width, a style and a colour as one.
pub(crate) fn shorthand(
    name: &str,
    get: &dyn Fn(&str) -> String,
    line: &dyn Fn([&str; 3]) -> String,
) -> String {
    if let Some(part) = name.strip_prefix("rule") {
        let of = |axis: &str| {
            let name = format!("{axis}-rule{part}");
            if longhands(&name).is_some() {
                shorthand(&name, get, line)
            } else {
                get(&name)
            }
        };
        let (row, column) = (of("row"), of("column"));
        return if row == column { row } else { String::new() };
    }
    let same = |a: String, b: String| if a == b { a } else { String::new() };
    let pair = |edge: &str| match [get(&format!("{edge}-start")), get(&format!("{edge}-end"))] {
        [a, b] if a == b => a,
        [a, b] => format!("{a} {b}"),
    };
    if let Some(axis) = name.strip_suffix("-inset-start") {
        return same(
            get(&format!("{axis}-inset-cap-start")),
            get(&format!("{axis}-inset-junction-start")),
        );
    }
    if let Some(axis) = name.strip_suffix("-inset-end") {
        return same(
            get(&format!("{axis}-inset-cap-end")),
            get(&format!("{axis}-inset-junction-end")),
        );
    }
    if name.ends_with("-cap") || name.ends_with("-junction") {
        return pair(name);
    }
    if name.ends_with("-inset") {
        let [a, b, c, d] = INSETS.map(|i| get(&format!("{}-{i}", name.trim_end_matches("-inset"))));
        return if a == b && b == c && c == d {
            a
        } else {
            format!("{a} {b} / {c} {d}")
        };
    }
    let list = |p: &str| RuleList::parse(&get(&format!("{name}-{p}")), |t| Some(t.to_string()));
    let (Some(w), Some(s), Some(c)) = (list("width"), list("style"), list("color")) else {
        return String::new();
    };
    let shape = |l: &RuleList<String>| l.map(|_| ());
    if shape(&w) != shape(&s) || shape(&w) != shape(&c) {
        return String::new();
    }
    let rest = |l: &RuleList<String>| {
        l.0.iter()
            .flat_map(|i| i.values().to_vec())
            .collect::<Vec<_>>()
    };
    let mut rest = rest(&s).into_iter().zip(rest(&c));
    w.map(|w| {
        rest.next()
            .map_or(String::new(), |(s, c)| line([w, &s, &c]))
    })
    .text()
}

/// Two lists of values with one between each two of them by `mix` (§4.7); `None` where
/// they do not go together.
// shortcut: of lists longer than 1000 there is none; upgrade when a page moves such.
pub(crate) fn mix(a: &str, b: &str, mix: &dyn Fn(&str, &str) -> Option<String>) -> Option<String> {
    let list = |v: &str| RuleList::parse(v, |t| Some(t.to_string()));
    let (a, b) = (list(a)?.0, list(b)?.0);
    let expand = |items: &[Item<String>]| -> Option<Vec<String>> {
        let n = items.iter().map(Item::len).sum::<u64>();
        (n <= 1000).then(|| (0..n).filter_map(|i| nth(items, i).cloned()).collect())
    };
    let cycled = |a: &[String], b: &[String]| -> Option<Vec<String>> {
        let n = (1..)
            .map(|k| k * a.len())
            .find(|n| n % b.len() == 0)
            .filter(|n| *n <= 1000)?;
        let mut out: Vec<String> = Vec::new();
        for i in 0..n {
            out.push(mix(&a[i % a.len()], &b[i % b.len()])?);
        }
        Some(out)
    };
    let auto = |l: &[Item<String>]| l.iter().position(Item::is_auto);
    match (auto(&a), auto(&b)) {
        (None, None) => cycled(&expand(&a)?, &expand(&b)?).map(|v| v.join(", ")),
        (Some(i), Some(j)) => {
            let ends = |a: &[Item<String>], b: &[Item<String>]| -> Option<Vec<String>> {
                let (a, b) = (expand(a)?, expand(b)?);
                match a.len() == b.len() {
                    true if a.is_empty() => Some(Vec::new()),
                    true => cycled(&a, &b),
                    false => None,
                }
            };
            let mut out = ends(&a[..i], &b[..j])?;
            out.push(format!(
                "repeat(auto, {})",
                cycled(a[i].values(), b[j].values())?.join(", ")
            ));
            out.extend(ends(&a[i + 1..], &b[j + 1..])?);
            Some(out.join(", "))
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn list(text: &str) -> RuleList<String> {
        RuleList::parse(text, |t| Some(t.to_string())).unwrap()
    }

    #[test]
    fn values_go_to_gaps() {
        let of = |text: &str, n: u32| {
            (0..n)
                .map(|i| list(text).at(i, n).clone())
                .collect::<String>()
        };
        assert_eq!(of("a, b", 5), "ababa");
        assert_eq!(of("a, repeat(2, b, c)", 6), "abcbca");
        assert_eq!(of("a, repeat(auto, b, c), d", 6), "abcbcd");
        // Those before come first, and what is left has the first of those after.
        assert_eq!(of("a, b, repeat(auto, x), c, d", 3), "abc");
        assert_eq!(of("a, repeat(auto, x)", 1), "a");
        assert_eq!(
            list("repeat(4294967295, a, b), c").at(u32::MAX, u32::MAX),
            "b"
        );
    }

    #[test]
    fn lists_that_are_none() {
        for text in [
            "",
            "a,",
            "repeat(0, a)",
            "repeat(1.5, a)",
            "repeat(2)",
            "repeat(auto, a), repeat(auto, b)",
        ] {
            let value = |t: &str| (!t.is_empty()).then(|| t.to_string());
            assert!(RuleList::parse(text, value).is_none(), "{text}");
        }
    }

    #[test]
    fn lists_between_lists() {
        let mix = |a, b| mix(a, b, &|a, b| Some(format!("{a}{b}")));
        assert_eq!(mix("a", "1, 2").as_deref(), Some("a1, a2"));
        assert_eq!(
            mix("repeat(2, a, b)", "1").as_deref(),
            Some("a1, b1, a1, b1")
        );
        assert_eq!(
            mix("a, repeat(auto, b), c", "1, repeat(auto, 2, 3), 4").as_deref(),
            Some("a1, repeat(auto, b2, b3), c4")
        );
        assert_eq!(mix("a, repeat(auto, b)", "repeat(auto, 2)"), None);
        assert_eq!(mix("a, repeat(auto, b)", "2"), None);
    }

    #[test]
    fn a_line_of_lists() {
        let of = |w: &str, s: &str, c: &str| {
            let get = |n: &str| {
                [w, s, c][["width", "style", "color"]
                    .iter()
                    .position(|p| n.ends_with(p))
                    .unwrap()]
                .to_string()
            };
            shorthand("rule", &get, &|l| l.join(" "))
        };
        assert_eq!(
            of(
                "1px, repeat(2, 2px)",
                "solid, repeat(2, dotted)",
                "red, repeat(2, blue)"
            ),
            "1px solid red, repeat(2, 2px dotted blue)"
        );
        assert_eq!(of("1px, 2px", "solid", "red"), "");
        assert_eq!(
            of("repeat(2, 1px)", "repeat(3, solid)", "repeat(2, red)"),
            ""
        );
        let parts = expand("column-rule", "repeat(auto, red 1px, dotted), solid").unwrap();
        assert_eq!(parts[0].1, "repeat(auto, 1px, medium), medium");
        assert_eq!(parts[2].1.matches("currentcolor").count(), 2);
        assert_eq!(
            expand("rule-inset", "1px / 2px 3px").unwrap()[3],
            ("column-rule-inset-junction-end", "3px".to_string())
        );
    }
}
