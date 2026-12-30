//! `@container` conditions and the `cq*` units (E25-M1): unlike `@media`, they are about
//! the containers of each element. E204-M2: those are looked up in the tree being made,
//! which has the styles of the elements around one by then.

use std::collections::HashMap;

use starfish_css::container::Comparison;
use starfish_css::{Component, ContainerBlock, ContainerCondition, ContainerFeature, ContainerQuery};
use starfish_dom::{Document, NodeId};

use crate::cascade::Origin;
use crate::properties::{as_length_no_auto, substitute_vars};
use crate::{gates_match, layer_names, layer_rank, scoped, ComputedStyle, ContainerType, Length, StyledTree, Viewport};

/// A block, with where its sheet comes from and the rank of its layer.
pub(crate) type Entry<'a> = (Origin, u32, &'a ContainerBlock);

/// The `@container` blocks of the document (`None`) and of each shadow tree.
#[derive(Default)]
pub(crate) struct Blocks<'a>(HashMap<Option<NodeId>, Vec<Entry<'a>>>);

impl<'a> Blocks<'a> {
    pub(crate) fn new(
        sheets: &'a [starfish_css::Stylesheet],
        scopes: &'a [(NodeId, scoped::SheetList)],
        vp: Viewport,
    ) -> Self {
        let mut out = Blocks::default();
        let all = scopes.iter().map(|(sr, list)| (Some(*sr), &list[..]));
        for (scope, sheets) in std::iter::once((None, sheets)).chain(all) {
            if sheets.iter().all(|s| s.container_blocks.is_empty()) {
                continue;
            }
            let layers = layer_names(sheets, vp);
            let mut list = Vec::new();
            for s in sheets.iter().filter(|s| crate::applies(s, vp)) {
                for cb in s.container_blocks.iter().filter(|b| gates_match(&b.gates, vp)) {
                    let rank = layer_rank(&layers, cb.layer.as_ref().or(s.layer.as_ref()));
                    list.push((Origin::Author, rank, cb));
                }
            }
            if !list.is_empty() {
                out.0.insert(scope, list);
            }
        }
        out
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// Their rules, whether the conditions hold or not: for what a change may reach.
    pub(crate) fn rules(&self) -> crate::ActiveSheets<'a> {
        let of = |l: &Vec<Entry<'a>>| l.iter().flat_map(|&(_, rank, cb)| cb.rules.iter().map(move |r| (r, rank))).collect();
        self.0.values().map(|l| (Origin::Author, of(l))).collect()
    }

    /// Those whose rules may style `node`.
    pub(crate) fn of(&self, doc: &Document, node: NodeId) -> &[Entry<'a>] {
        match self.0.is_empty() {
            true => &[],
            false => self.within(doc.enclosing_shadow_root(node)),
        }
    }

    /// Those of a shadow tree (`None`: of the document).
    pub(crate) fn within(&self, scope: Option<NodeId>) -> &[Entry<'a>] {
        self.0.get(&scope).map_or(&[], |l| l)
    }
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
            Some(Container { node, style, size: self.tree.sizes.get(&node).copied() })
        })
    }

    /// `vp`, with what the `cq*` units are of: for each axis the nearest container that
    /// has it (without one, the small viewport: `Viewport::container_unit`).
    pub(crate) fn viewport(self) -> Viewport {
        let mut vp = self.vp;
        if self.tree.sizes.is_empty() {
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

    /// Whether the conditions `cb` is in all hold.
    pub(crate) fn applies(self, cb: &ContainerBlock) -> bool {
        cb.queries.iter().all(|list| list.iter().any(|q| self.holds(q)))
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
            Group(q) | StyleFunction(q) => self.known(q, c),
            Size(f) => self.size(f, c),
            Style(f) => self.style(f, c),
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
        let vp = Around { from: self.doc.flat_parent(c.node), ..self }.viewport();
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
            // (Whatever is unknown in there.)
            StyleFunction(q) => self.collect(q),
            Unknown(_) => self.unknown = true,
        }
    }
}
