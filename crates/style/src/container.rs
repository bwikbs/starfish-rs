//! `@container` conditions and the `cq*` units (E25-M1): unlike `@media`, they are about
//! the containers of each element. E204-M2: those are looked up in the tree being made,
//! which has the styles of the elements around one by then.

use starfish_css::container::Comparison;
use starfish_css::{Component, ContainerCondition, ContainerFeature, ContainerQuery, Rule};
use starfish_dom::{Document, NodeId};
use std::collections::HashMap;

use crate::properties::{as_length_no_auto, substitute_vars};
use crate::anchor::{Asked, TryOption};
use crate::{ComputedStyle, ContainerType, Direction, Length, StyledTree, Viewport, WritingMode};

/// E227-M6: how a box of `container-type: anchored` is placed: by which of its
/// `position-try-fallbacks`, in a containing block with which lines.
pub type Placed = Option<(TryOption, (WritingMode, Direction))>;

/// What is measured of the query containers: the sizes of their content boxes, and
/// (E225-M1) how those of `container-type: scroll-state` scroll or stick.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Containers {
    pub sizes: HashMap<NodeId, (f32, f32)>,
    pub scroll: HashMap<NodeId, ScrollState>,
    pub anchored: HashMap<NodeId, Placed>,
}

impl From<HashMap<NodeId, (f32, f32)>> for Containers {
    fn from(sizes: HashMap<NodeId, (f32, f32)>) -> Self {
        Containers { sizes, ..Containers::default() }
    }
}

/// E225-M1: each is for the top, right, bottom and left.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ScrollState {
    /// Where a sticky box is kept from going further.
    pub stuck: [bool; 4],
    /// Where the user can scroll to.
    pub scrollable: [bool; 4],
    /// Where it was scrolled to last, on each axis.
    pub scrolled: [bool; 4],
    /// E226-M5: the axes on which its scroll container is, or would come to be, snapped to it.
    pub snapped: [bool; 4],
}

/// The containers of something: `from`, and the elements around that.
#[derive(Clone, Copy)]
pub(crate) struct Around<'a> {
    pub doc: &'a Document,
    pub tree: &'a StyledTree,
    pub from: Option<NodeId>,
    /// The font size of the root element.
    pub rem: f32,
    pub vp: Viewport,
}

/// An element that may be one.
struct Container<'a> {
    node: NodeId,
    style: &'a ComputedStyle,
    /// The size of its content box, if it has been laid out as a container.
    size: Option<(f32, f32)>,
    scroll: ScrollState,
}

impl Container<'_> {
    fn vertical(&self) -> bool {
        self.style.writing_mode.is_vertical()
    }

    /// Whether its width and its height can be asked for.
    fn axes(&self) -> (bool, bool) {
        match self.style.container_type {
            ContainerType::Size => (true, true),
            ContainerType::InlineSize => (!self.vertical(), self.vertical()),
            ContainerType::Normal => (false, false),
        }
    }
}

impl<'a> Around<'a> {
    fn containers(self) -> impl Iterator<Item = Container<'a>> {
        let nodes = std::iter::successors(self.from, move |&n| self.doc.flat_parent(n));
        nodes.filter_map(move |node| {
            let style = self.tree.styles.get(&node)?;
            let Containers { sizes, scroll, .. } = &self.tree.containers;
            let scroll = scroll.get(&node).copied().unwrap_or_default();
            Some(Container { node, style, size: sizes.get(&node).copied(), scroll })
        })
    }

    /// `vp`, with what the `cq*` units are of: for each axis the nearest container that
    /// has it (without one, the small viewport: `Viewport::container_unit`).
    pub(crate) fn viewport(self) -> Viewport {
        let mut vp = self.vp;
        if self.tree.containers.sizes.is_empty() {
            return vp;
        }
        let parent = self.from.and_then(|n| self.tree.styles.get(&n));
        vp.container_vertical = parent.is_some_and(|s| s.writing_mode.is_vertical());
        for c in self.containers() {
            let (Some((w, h)), axes) = (c.size, c.axes()) else { continue };
            vp.container_width = vp.container_width.or(axes.0.then_some(w));
            vp.container_height = vp.container_height.or(axes.1.then_some(h));
            if vp.container_width.is_some() && vp.container_height.is_some() {
                break;
            }
        }
        vp
    }

    /// Whether the conditions `rule` is in all hold.
    pub(crate) fn applies(self, rule: &Rule) -> bool {
        rule.queries.iter().flat_map(|q| q.iter()).all(|list| list.iter().any(|q| self.holds(q)))
    }

    /// Whether `q` holds for the nearest container that has its name and what it asks for.
    fn holds(self, q: &ContainerQuery) -> bool {
        let mut needs = Needs::default();
        if let Some(c) = &q.condition {
            needs.collect(c);
        }
        if needs.unknown {
            return false;
        }
        let named = |c: &Container, name: &str| {
            c.style.container_name.as_ref().is_some_and(|n| n.split(' ').any(|n| n == name))
        };
        let found = self.containers().find(|c| {
            let ((w, h), v) = (c.axes(), c.vertical());
            let (inline, block) = if v { (h, w) } else { (w, h) };
            q.name.as_ref().is_none_or(|name| named(c, &name.0))
                && (w || !needs.width)
                && (h || !needs.height)
                && (inline || !needs.inline)
                && (block || !needs.block)
                && (c.style.container_scroll || !needs.scroll)
                && (c.style.container_anchored || !needs.anchored)
        });
        let Some(c) = found else { return false };
        q.condition.as_ref().is_none_or(|q| self.known(q, &c) == Some(true))
    }

    /// Three-valued: `None` where something in it cannot be told.
    fn known(self, q: &ContainerCondition, c: &Container) -> Option<bool> {
        use ContainerCondition::*;
        // One that is `is` decides; without it all have to be known.
        let decided = |list: &[ContainerCondition], is: bool| {
            let all: Vec<_> = list.iter().map(|q| self.known(q, c)).collect();
            let known = all.contains(&Some(is)) || !all.contains(&None);
            known.then(|| all.contains(&Some(is)) == is)
        };
        match q {
            Not(q) => self.known(q, c).map(|ok| !ok),
            All(list) => decided(list, false),
            Any(list) => decided(list, true),
            Group(q) | StyleFunction(q) | ScrollFunction(q) | AnchoredFunction(q) => self.known(q, c),
            Size(f) => self.size(f, c),
            Style(f) => self.style(f, c),
            Scroll(f) => Some(scroll(f, c)),
            Anchored(f) => self.anchored(f, c),
            Unknown(_) => None,
        }
    }

    fn size(self, f: &ContainerFeature, c: &Container) -> Option<bool> {
        let (w, h) = c.size?;
        let px = |v: f32| Some((Kind::Length, v));
        let of = |term: &str| match (bare(term), c.vertical()) {
            ("width", _) | ("inline-size", false) | ("block-size", true) => px(w),
            ("height", _) | ("inline-size", true) | ("block-size", false) => px(h),
            ("aspect-ratio", _) => Some((Kind::Number, w / h)),
            _ => None,
        };
        if f.terms[0] == "orientation" {
            let portrait = h >= w;
            return match f.terms.get(1).map(|t| t.to_ascii_lowercase()).as_deref() {
                None => Some(true),
                Some("portrait") => Some(portrait),
                Some("landscape") => Some(!portrait),
                _ => None,
            };
        }
        if f.ops.is_empty() {
            return of(&f.terms[0]).map(|v| v.1 > 0.0);
        }
        let ratio = f.terms.iter().any(|t| bare(t) == "aspect-ratio");
        let value = |term: &String| {
            let comps = self.substituted(term, c)?;
            let mut parts = comps.split(|c| ratio && matches!(c, Component::Raw(s) if s == "/"));
            let of = self.quantity(parts.next()?, c)?;
            let by = parts.next().map_or(Some((Kind::Number, 1.0)), |p| self.quantity(p, c))?;
            let kind = if ratio { Kind::Number } else { Kind::Length };
            // (0 is a length as well.)
            let fits = of.0 == kind || !ratio && of == (Kind::Number, 0.0);
            (fits && by.0 == Kind::Number && parts.next().is_none()).then_some((kind, of.1 / by.1))
        };
        let values: Option<Vec<_>> = f.terms.iter().map(|t| of(t).or_else(|| value(t))).collect();
        let is = match f.terms[0].get(..4) {
            Some("min-") => Comparison::GreaterEqual,
            Some("max-") => Comparison::LessEqual,
            _ => Comparison::Equal,
        };
        Some(compare(&values?, &f.ops, is))
    }

    /// E227-M6: of how `c` is placed.
    fn anchored(self, f: &ContainerFeature, c: &Container) -> Option<bool> {
        let placed = self.tree.containers.anchored.get(&c.node)?;
        let Some(asked) = f.terms.get(1) else { return Some(placed.is_some()) };
        let own = (c.style.writing_mode, c.style.direction);
        Some(match (crate::anchor::asked(asked)?, placed) {
            (None, _) | (_, None) => asked == "none" && placed.is_none(),
            (Some(Asked::Area(areas)), Some((TryOption::Area(is), around))) => {
                let (is, [a, b]) = (is.tracks(*around, own), areas.map(|a| a.tracks(*around, own)));
                // (`any` is the axis on which they are not the same.)
                (0..2).all(|i| a[i] != b[i] || a[i] == is[i])
            }
            (Some(Asked::Rule(asked)), Some((is, _))) => asked == *is,
            _ => false,
        })
    }

    /// Of the custom properties of `c`.
    fn style(self, f: &ContainerFeature, c: &Container) -> Option<bool> {
        let props = &c.style.custom_props;
        let own = |name: &str| {
            let name = match &starfish_css::parse_component_values(name)[..] {
                [Component::Keyword(name)] => name.clone(),
                _ => return None,
            };
            Some((props.get(&name).map(|v| v.to_vec()), props.initial_value(&name)))
        };
        // (`1em` is `16px` for a property that has a type.)
        let typed = props.initial_value(&f.terms[0]).is_some();
        let same = |a: &Option<Vec<Component>>, b: &Option<Vec<Component>>| {
            let number = |v: &Option<Vec<Component>>| v.as_ref().and_then(|v| self.quantity(v, c));
            a == b || typed && number(a).is_some_and(|a| number(b) == Some(a))
        };
        if f.ops.is_empty() {
            let (value, initial) = own(&f.terms[0])?;
            return Some(!same(&value, &initial));
        }
        if f.ops[0] == Comparison::Is {
            let (value, initial) = own(&f.terms[0])?;
            let text = f.terms[1].trim_end();
            let text = text.strip_suffix("!important").unwrap_or(text);
            let inherited = || {
                let parent = self.doc.flat_parent(c.node).and_then(|n| self.tree.styles.get(&n));
                parent.map_or(initial.clone(), |p| p.custom_props.get(&f.terms[0]).map(|v| v.to_vec()))
            };
            match text.trim().to_ascii_lowercase().as_str() {
                "initial" => return Some(same(&value, &initial)),
                "inherit" => return Some(same(&value, &inherited())),
                "unset" if props.inherits(&f.terms[0]) => return Some(same(&value, &inherited())),
                "unset" => return Some(same(&value, &initial)),
                _ => {}
            }
            return Some(same(&value, &self.substituted(text, c)));
        }
        let value = |term: &String| {
            let comps = match term.starts_with("--") {
                true => own(term)?.0?,
                false => self.substituted(term, c)?,
            };
            self.quantity(&comps, c)
        };
        let values: Option<Vec<_>> = f.terms.iter().map(value).collect();
        let Some(mut values) = values else { return Some(false) };
        // 0 is a length as well.
        if values.iter().any(|v| v.0 == Kind::Length) {
            values.iter_mut().filter(|v| **v == (Kind::Number, 0.0)).for_each(|v| v.0 = Kind::Length);
        }
        let alike = values.iter().all(|v| v.0 == values[0].0);
        Some(alike && compare(&values, &f.ops, Comparison::Equal))
    }

    /// `text` with the `var()` in it replaced by what they are on `c`.
    fn substituted(self, text: &str, c: &Container) -> Option<Vec<Component>> {
        let comps = starfish_css::parse_component_values(text);
        substitute_vars(&comps, &c.style.custom_props, &mut Vec::new())
    }

    /// A single number, with or without a unit, as on `c`.
    fn quantity(self, comps: &[Component], c: &Container) -> Option<(Kind, f32)> {
        let em = c.style.font_size;
        let mut vp = Around { from: self.doc.flat_parent(c.node), ..self }.viewport();
        if comps.iter().any(crate::properties::in_font_units) {
            let (own, lh) = (crate::font_units(c.style), crate::line_px(c.style, c.style.line_height));
            let root = vp.root.unwrap_or_else(|| crate::RootUnits::of(own, em, lh));
            vp.font = crate::FontUnits { lh, root, ..own }; // E218-M4
        }
        match comps {
            [Component::Number(n)] => return Some((Kind::Number, *n)),
            [Component::Dimension { value, unit }] => {
                let (kind, of) = match unit.to_ascii_lowercase().as_str() {
                    "deg" => (Kind::Angle, 1.0),
                    "grad" => (Kind::Angle, 0.9),
                    "rad" => (Kind::Angle, 180.0 / std::f32::consts::PI),
                    "turn" => (Kind::Angle, 360.0),
                    "s" => (Kind::Time, 1.0),
                    "ms" => (Kind::Time, 0.001),
                    "dppx" | "x" => (Kind::Resolution, 1.0),
                    "dpi" => (Kind::Resolution, 1.0 / 96.0),
                    "dpcm" => (Kind::Resolution, 2.54 / 96.0),
                    _ => (Kind::Length, 0.0),
                };
                if kind != Kind::Length {
                    return Some((kind, value * of));
                }
            }
            [Component::Function { name, raw_args }] if crate::calc::is_math_fn(name) => {
                if let Some(n) = crate::calc::eval_number(name, raw_args, em, self.rem, vp) {
                    return Some((Kind::Number, n));
                }
            }
            _ => return None,
        }
        match as_length_no_auto(comps, em, self.rem, vp)? {
            Length::Px(v) => Some((Kind::Length, v)),
            Length::Percent(v) => Some((Kind::Percentage, v)),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Kind {
    Number,
    Length,
    Percentage,
    Angle,
    Time,
    Resolution,
}

/// The size feature that `term` names, without its `min-` or `max-`.
fn bare(term: &str) -> &str {
    term.strip_prefix("min-").or(term.strip_prefix("max-")).unwrap_or(term)
}

/// E225-M1: of a feature of `scroll-state()`.
fn scroll(f: &ContainerFeature, c: &Container) -> bool {
    let on = match &*f.terms[0] {
        "stuck" => c.scroll.stuck,
        "scrollable" => c.scroll.scrollable,
        "snapped" => c.scroll.snapped,
        _ => c.scroll.scrolled,
    };
    // The sides where its lines and where its blocks start.
    let far = c.style.starts_far();
    let (inline, block) = match (c.vertical(), c.style.writing_mode.from_right()) {
        (false, _) => (if far { 1 } else { 3 }, 0),
        (true, right) => (if far { 2 } else { 0 }, if right { 1 } else { 3 }),
    };
    let both = |side: usize| on[side] || on[(side + 2) % 4];
    match f.terms.get(1).map(|v| &**v) {
        None => on.contains(&true),
        Some("none") => !on.contains(&true),
        Some("top") => on[0],
        Some("right") => on[1],
        Some("bottom") => on[2],
        Some("left") => on[3],
        Some("block-start") => on[block],
        Some("block-end") => on[(block + 2) % 4],
        Some("inline-start") => on[inline],
        Some("inline-end") => on[(inline + 2) % 4],
        Some("both") => both(0) && both(1),
        Some("x") => both(1),
        Some("y") => both(0),
        Some("block") => both(block),
        _ => both(inline),
    }
}

/// `is`: what a `:` between two says.
fn compare(values: &[(Kind, f32)], ops: &[Comparison], is: Comparison) -> bool {
    values.windows(2).zip(ops).all(|(v, op)| {
        let (a, b) = (v[0].1, v[1].1);
        match if *op == Comparison::Is { is } else { *op } {
            Comparison::Is | Comparison::Equal => (a - b).abs() < 1.0 / 128.0,
            Comparison::Less => a < b,
            Comparison::LessEqual => a <= b,
            Comparison::Greater => a > b,
            Comparison::GreaterEqual => a >= b,
        }
    })
}

/// What a condition asks of its container.
#[derive(Default)]
struct Needs {
    width: bool,
    height: bool,
    inline: bool,
    block: bool,
    scroll: bool,
    anchored: bool,
    unknown: bool,
}

impl Needs {
    fn collect(&mut self, q: &ContainerCondition) {
        use ContainerCondition::*;
        match q {
            Not(q) | Group(q) => self.collect(q),
            All(list) | Any(list) => list.iter().for_each(|q| self.collect(q)),
            Size(f) => {
                for t in &f.terms {
                    match bare(t) {
                        "width" => self.width = true,
                        "height" => self.height = true,
                        "inline-size" => self.inline = true,
                        "block-size" => self.block = true,
                        "aspect-ratio" | "orientation" => (self.width, self.height) = (true, true),
                        _ => {}
                    }
                }
            }
            Style(_) => {}
            Scroll(_) => self.scroll = true,
            Anchored(f) => {
                self.anchored = true;
                self.unknown |= f.terms.get(1).is_some_and(|v| crate::anchor::asked(v).is_none());
            }
            // (Whatever is unknown in there.)
            StyleFunction(q) | ScrollFunction(q) | AnchoredFunction(q) => self.collect(q),
            Unknown(_) => self.unknown = true,
        }
    }
}
