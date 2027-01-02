//! E155: the style sheets of shadow trees. Thousands of elements of one kind have the
//! same: they are parsed once, and share their rules' index and what matched.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use starfish_css::{PseudoElement, Rule, Stylesheet};
use starfish_dom::{Document, NodeId, SheetFile};

use crate::cascade::CascadeCache;
use crate::{active_sheets, gather_shadow_styles, ActiveSheets, Viewport};

/// The sheets of a shadow tree: the same allocation for the same texts.
pub(crate) type SheetList = Rc<Vec<Stylesheet>>;

/// The text and the `media` of each sheet, and the element it is of where a `@scope` may
/// begin there.
type Texts = Vec<(Rc<[SheetFile]>, Option<String>, Option<u32>)>;

thread_local! {
    static KEPT: RefCell<HashMap<Texts, SheetList>> = RefCell::default();
}

/// How many different ones are kept.
const MOST: usize = 256;

pub(crate) fn sheets_of(doc: &Document, sr: NodeId) -> SheetList {
    let texts: Texts =
        gather_shadow_styles(doc, sr).into_iter().map(|(t, m, n)| {
            let scoped = |f: &SheetFile| f.css.to_ascii_lowercase().contains("scope");
            let owner = n.map(NodeId::index).filter(|_| t.iter().any(scoped));
            (t, m.map(str::to_string), owner)
        }).collect();
    KEPT.with_borrow_mut(|kept| {
        if let Some(list) = kept.get(&texts) {
            return list.clone();
        }
        let parse = |(files, media, owner): &(Rc<[SheetFile]>, Option<String>, Option<u32>)| {
            let media = media.as_deref().map(starfish_css::parse_media_query);
            let mut sheets = parse_files(files);
            for sheet in &mut sheets {
                sheet.owner.set(*owner);
                sheet.media = media.clone();
            }
            sheets
        };
        let list: SheetList = Rc::new(texts.iter().flat_map(parse).collect());
        if kept.len() == MOST {
            kept.clear();
        }
        kept.insert(texts, list.clone());
        list
    })
}

/// E230-M2: the sheets of `files` in the order of the cascade: what one imports is before it.
fn parse_files(files: &[SheetFile]) -> Vec<Stylesheet> {
    let mut sheets: Vec<Stylesheet> = Vec::new();
    // Where each goes: after all it imports.
    let mut order: Vec<usize> = Vec::new();
    for (i, file) in files.iter().enumerate() {
        let importer = file.from.and_then(|(by, n)| Some((by, sheets.get(by)?, sheets[by].imports.get(n)?)));
        let (sheet, at) = match importer {
            Some((by, sheet, import)) => {
                let scopes = sheet.scopes.iter().chain(&import.scope).cloned().collect();
                let imported = starfish_css::parse_scoped_stylesheet(&file.css, scopes).imported(sheet, import);
                (imported, order.iter().position(|&o| o == by).unwrap_or(order.len()))
            }
            None => (starfish_css::parse_stylesheet(&file.css), order.len()),
        };
        sheets.push(sheet);
        order.insert(at, i);
    }
    let mut sheets: Vec<_> = sheets.into_iter().map(Some).collect();
    order.into_iter().filter_map(|i| sheets[i].take()).collect()
}

/// The active rules of the UA sheet and of the sheets of each shadow root.
#[derive(Default)]
pub(crate) struct Scoped<'a> {
    of: HashMap<NodeId, usize>,
    pub lists: Vec<ActiveSheets<'a>>,
    ids: Vec<Vec<starfish_css::SheetId>>,
    /// E229-M1: the rules with `::part()` in each of `lists`, and at the end those of the page.
    parts: Vec<Vec<PartRule<'a>>>,
}

/// The rule, its layer, and where it is in the sheets.
type PartRule<'a> = (&'a Rule, u32, (u32, u32));

fn part_rules<'a>(active: &ActiveSheets<'a>) -> Vec<PartRule<'a>> {
    let of_part = |r: &Rule| r.selectors.iter().any(|s| matches!(s.pseudo_element(), Some(PseudoElement::Part(..))));
    let rules = (0..).zip(active).filter(|(_, l)| l.0 == crate::Origin::Author);
    let rules = rules.flat_map(|(i, (_, rules))| (0..).zip(rules).map(move |(j, &(r, layer))| (r, layer, (i, j))));
    rules.filter(|r| of_part(r.0)).collect()
}

impl<'a> Scoped<'a> {
    /// `page`: the rules of the document.
    pub(crate) fn new(ua: &'a Stylesheet, all: &'a [(NodeId, SheetList)], vp: Viewport, page: &ActiveSheets<'a>) -> Self {
        let mut out = Scoped::default();
        let mut known = HashMap::new();
        for (sr, list) in all {
            let at = *known.entry(Rc::as_ptr(list)).or_insert_with(|| {
                out.lists.push(active_sheets(ua, list, vp));
                out.ids.push(std::iter::once(ua.id).chain(list.iter().map(|s| s.id)).collect());
                out.lists.len() - 1
            });
            out.of.insert(*sr, at);
        }
        if !out.is_empty() {
            out.parts = out.lists.iter().chain([page]).map(part_rules).collect();
        }
        out
    }

    /// One for each of `lists`.
    pub(crate) fn caches(&self) -> Vec<CascadeCache> {
        self.lists.iter().zip(&self.ids).map(|(l, ids)| CascadeCache::new(l, ids.clone())).collect()
    }

    pub(crate) fn at(&self, sr: NodeId) -> Option<usize> {
        self.of.get(&sr).copied()
    }

    pub(crate) fn get(&self, sr: NodeId) -> Option<&ActiveSheets<'a>> {
        self.at(sr).map(|i| &self.lists[i])
    }

    /// E229-M1: `None`: of the page.
    pub(crate) fn parts(&self, sr: Option<NodeId>) -> &[PartRule<'a>] {
        let list = match sr {
            Some(sr) => self.at(sr).and_then(|i| self.parts.get(i)),
            None => self.parts.last(),
        };
        list.map_or(&[], |l| l)
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.of.is_empty()
    }

    /// Whether the rules of all the shadow trees that count for `n` are here.
    pub(crate) fn covers(&self, doc: &Document, n: NodeId) -> bool {
        let slots = std::iter::successors(Some(n), |&n| doc.assigned_slot(n));
        // (E229-M1: a part has rules in the trees its own is in.)
        let own = std::iter::successors(doc.enclosing_shadow_root(n), |&sr| doc.enclosing_shadow_root(sr));
        let trees = slots.map(|s| doc.enclosing_shadow_root(s)).chain([doc.shadow_root(n)]).chain(own.map(Some));
        trees.flatten().all(|sr| self.of.contains_key(&sr))
    }
}

/// The shadow trees whose rules may read or style one of `nodes`: those around them,
/// and those their own or an element around them is slotted into.
pub(crate) fn around(doc: &Document, nodes: impl IntoIterator<Item = NodeId>) -> HashSet<NodeId> {
    let (mut seen, mut out) = (HashSet::new(), HashSet::new());
    let mut stack: Vec<NodeId> = nodes.into_iter().collect();
    while let Some(n) = stack.pop() {
        if seen.insert(n) {
            out.extend(doc.shadow_root(n));
            stack.extend(doc.parent(n));
            stack.extend(doc.assigned_slot(n));
        }
    }
    out
}

/// Those that count when the elements in `roots`, and what is in them, are cascaded.
pub(crate) fn within(doc: &Document, roots: &HashSet<NodeId>) -> HashSet<NodeId> {
    let mut out = around(doc, roots.iter().copied());
    // What is known of a node: whether it is in one of `roots`.
    let mut known: HashMap<NodeId, bool> = HashMap::new();
    for host in doc.shadow_hosts() {
        let (mut path, mut cur, mut inside) = (Vec::new(), Some(host), false);
        while let Some(n) = cur {
            if let Some(&k) = known.get(&n) {
                inside = k;
                break;
            }
            path.push(n);
            if roots.contains(&n) {
                inside = true;
                break;
            }
            cur = doc.parent(n);
        }
        known.extend(path.into_iter().map(|n| (n, inside)));
        if inside {
            out.extend(doc.shadow_root(host));
        }
    }
    out
}
