//! E155: the style sheets of shadow trees. Thousands of elements of one kind have the
//! same: they are parsed once, and share their rules' index and what matched.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use starfish_css::Stylesheet;
use starfish_dom::{Document, NodeId};

use crate::cascade::CascadeCache;
use crate::{active_sheets, gather_shadow_styles, ActiveSheets, Viewport};

/// The sheets of a shadow tree: the same allocation for the same texts.
pub(crate) type SheetList = Rc<Vec<Stylesheet>>;

/// The text and the `media` of each sheet, and the element it is of where a `@scope` may
/// begin there.
type Texts = Vec<(String, Option<String>, Option<u32>)>;

thread_local! {
    static KEPT: RefCell<HashMap<Texts, SheetList>> = RefCell::default();
}

/// How many different ones are kept.
const MOST: usize = 256;

pub(crate) fn sheets_of(doc: &Document, sr: NodeId) -> SheetList {
    let texts: Texts =
        gather_shadow_styles(doc, sr).into_iter().map(|(t, m, n)| {
            let owner = n.map(NodeId::index).filter(|_| t.to_ascii_lowercase().contains("@scope"));
            (t, m.map(str::to_string), owner)
        }).collect();
    KEPT.with_borrow_mut(|kept| {
        if let Some(list) = kept.get(&texts) {
            return list.clone();
        }
        let parse = |(css, media, owner): &(String, Option<String>, Option<u32>)| {
            let media = media.as_deref().map(starfish_css::parse_media_query);
            let sheet = starfish_css::parse_stylesheet(css);
            sheet.owner.set(*owner);
            Stylesheet { media, ..sheet }
        };
        let list: SheetList = Rc::new(texts.iter().map(parse).collect());
        if kept.len() == MOST {
            kept.clear();
        }
        kept.insert(texts, list.clone());
        list
    })
}

/// The active rules of the UA sheet and of the sheets of each shadow root.
#[derive(Default)]
pub(crate) struct Scoped<'a> {
    of: HashMap<NodeId, usize>,
    pub lists: Vec<ActiveSheets<'a>>,
    ids: Vec<Vec<starfish_css::SheetId>>,
}

impl<'a> Scoped<'a> {
    pub(crate) fn new(ua: &'a Stylesheet, all: &'a [(NodeId, SheetList)], vp: Viewport) -> Self {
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

    pub(crate) fn is_empty(&self) -> bool {
        self.of.is_empty()
    }

    /// Whether the rules of all the shadow trees that count for `n` are here.
    pub(crate) fn covers(&self, doc: &Document, n: NodeId) -> bool {
        let slots = std::iter::successors(Some(n), |&n| doc.assigned_slot(n));
        let trees = slots.map(|s| doc.enclosing_shadow_root(s)).chain([doc.shadow_root(n)]);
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
