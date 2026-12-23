//! E103: incremental frames — what is shared by the milestones.
//!
//! A frame after a mutation must be byte-identical to a frame rendered from
//! scratch; `assert_incremental_eq` is the check every milestone's tests
//! (and `STARFISH_CHECK_INCREMENTAL`, E103-M6) go through.

use crate::{NodeId, Page, PageInfo, Pixmap};

/// A DOM mutation applied from outside the page's scripts: what the tests
/// and `starfish bench` drive a page with.
#[derive(Clone, Debug)]
pub enum Mutation {
    /// Set (`Some`) or remove (`None`) an attribute of an element.
    SetAttribute(NodeId, String, Option<String>),
    /// Replace the data of a `Text` node.
    SetText(NodeId, String),
    /// Append a new `Text` node to an element.
    AppendText(NodeId, String),
    /// Take a node (and its subtree) out of the tree.
    Remove(NodeId),
}

impl Page<'_> {
    /// The value of an attribute of an element of the top document.
    pub fn attribute(&self, node: NodeId, name: &str) -> Option<String> {
        self.doc.get_attribute(node, name).map(str::to_string)
    }

    /// Apply `m` to the document scripts see (as a default action does).
    /// Returns whether the document changed.
    pub fn apply(&mut self, m: &Mutation) -> bool {
        self.mutate(|doc| match m {
            Mutation::SetAttribute(n, name, Some(value)) => doc.set_attribute(*n, name, value),
            Mutation::SetAttribute(n, name, None) => drop(doc.remove_attribute(*n, name)),
            Mutation::SetText(n, data) => doc.set_character_data(*n, data),
            Mutation::AppendText(n, data) => drop(doc.append_text(*n, data)),
            Mutation::Remove(n) => doc.detach(*n),
        })
    }
}

/// What two frames must agree on.
fn same(a: &(Pixmap, PageInfo), b: &(Pixmap, PageInfo)) -> Result<(), String> {
    same_pixels(&a.0, &b.0)?;
    same_info(&a.1, &b.1)
}

// E103-M5: the two halves of `same`, for `paint_only::check`.
pub(crate) fn same_pixels(pa: &Pixmap, pb: &Pixmap) -> Result<(), String> {
    same_pixels_in(pa, pb, 0..pa.height())
}

/// `same_pixels` in the rows `band` only.
pub(crate) fn same_pixels_in(
    pa: &Pixmap,
    pb: &Pixmap,
    band: std::ops::Range<u32>,
) -> Result<(), String> {
    if (pa.width(), pa.height()) != (pb.width(), pb.height()) {
        return Err(format!("size {}x{} != {}x{}", pa.width(), pa.height(), pb.width(), pb.height()));
    }
    let at = |row: u32| row.min(pa.height()) as usize * pa.width() as usize * 4;
    let (start, end) = (at(band.start), at(band.end));
    let (da, db) = (&pa.data()[start..end], &pb.data()[start..end]);
    if let Some(i) = da.iter().zip(db).position(|(x, y)| x != y) {
        let i = start + i;
        let (x, y) = ((i / 4) as u32 % pa.width(), (i / 4) as u32 / pa.width());
        return Err(format!("pixel ({x}, {y}) differs"));
    }
    Ok(())
}

pub(crate) fn same_info(ia: &PageInfo, ib: &PageInfo) -> Result<(), String> {
    let lists = [
        ("hit", format!("{:?}", ia.hit) == format!("{:?}", ib.hit)),
        ("svgs", format!("{:?}", ia.svgs) == format!("{:?}", ib.svgs)),
        ("scrollers", format!("{:?}", ia.scrollers) == format!("{:?}", ib.scrollers)),
        ("links", format!("{:?}", ia.links) == format!("{:?}", ib.links)),
        ("anchors", ia.anchors == ib.anchors),
        ("caret", format!("{:?}", ia.caret) == format!("{:?}", ib.caret)),
        ("title", ia.title == ib.title),
        ("animated", ia.animated == ib.animated),
    ];
    match lists.iter().find(|l| !l.1) {
        Some((name, _)) => Err(format!("PageInfo::{name} differs")),
        None => Ok(()),
    }
}

/// Apply `mutations` one by one to two pages loaded from the same source:
/// `inc` renders each frame as a window does (`Page::render_changed`, which
/// builds on the frame before), `full` from scratch (`Page::render`). Every
/// frame must be the same: pixels and `PageInfo`. Panics naming the first
/// mutation after which they differ.
pub fn assert_incremental_eq(
    inc: &mut Page<'_>,
    full: &mut Page<'_>,
    width: f32,
    mutations: &[Mutation],
) {
    let mut shown = inc.render(width, 0.0);
    if let Err(e) = same(&shown, &full.render(width, 0.0)) {
        panic!("before any mutation: {e}");
    }
    for (i, m) in mutations.iter().enumerate() {
        inc.apply(m);
        full.apply(m);
        // `None`: the window keeps the frame it shows. E103-M5: as the
        // window does, onto the pixmap it holds (dirty rows).
        if let Some(info) = inc.render_changed_into(width, 0.0, None, &mut shown.0) {
            shown.1 = info;
        }
        if let Err(e) = same(&shown, &full.render(width, 0.0)) {
            panic!("after mutation {i} ({m:?}): {e}");
        }
    }
}

#[cfg(test)]
mod e103_tests {
    use super::*;
    use crate::{MediaPrefs, Url};
    use starfish_net::LocalLoader;

    fn load(html: &str) -> Page<'static> {
        let base = Url::parse("about:blank").unwrap();
        Page::load(html, &base, 300.0, LocalLoader, MediaPrefs::default())
    }

    fn by_id(page: &Page, id: &str) -> NodeId {
        page.fragment_target(id).unwrap()
    }

    #[test]
    fn mutated_frames_equal_full_renders() {
        let html = "<style>.big { font-size: 30px } .red { color: red } .gone { display: none }\
             </style><p id=a>one <b id=b>two</b></p><p id=c>three</p><div id=d>four</div>";
        let (mut inc, mut full) = (load(html), load(html));
        let (a, b, c, d) = (by_id(&inc, "a"), by_id(&inc, "b"), by_id(&inc, "c"), by_id(&inc, "d"));
        let class = |n, v: &str| Mutation::SetAttribute(n, "class".into(), Some(v.into()));
        let mutations = [
            class(b, "red"),
            class(a, "big"),
            Mutation::AppendText(c, " and more text that wraps onto another line".into()),
            class(c, "gone"),
            Mutation::SetAttribute(c, "class".into(), None),
            Mutation::Remove(d),
            class(b, "red"), // no change: the frame is kept
        ];
        assert_incremental_eq(&mut inc, &mut full, 300.0, &mutations);
    }

    #[test]
    fn a_frame_that_differs_is_reported() {
        let frame = |html| load(html).render(300.0, 0.0);
        let one = frame("<p id=a>one</p>");
        assert_eq!(same(&one, &frame("<p id=a>one</p>")), Ok(()));
        let e = same(&one, &frame("<p id=a style='color: red'>one</p>")).unwrap_err();
        assert!(e.starts_with("pixel ("), "{e}");
        let e = same(&one, &frame("<p id=a>one</p><p>two</p>")).unwrap_err();
        assert!(e.starts_with("size "), "{e}");
        // The same pixels, another box.
        let e = same(&one, &frame("<p id=a><span>one</span></p>")).unwrap_err();
        assert_eq!(e, "PageInfo::hit differs");
    }
}
