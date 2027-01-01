//! E204-M1: what `@container` and the `cq*` units are about.

use starfish_dom::Document;
use starfish_style::container::{Containers, ScrollState};
use starfish_style::{ContainerType, Display, Overflow, StyledTree};

use crate::{pin, unpin, LayoutBox, Rect};

/// How often styles and boxes are made again for each other: containers in each other
/// that deep settle.
pub const MOST_CONTAINER_PASSES: usize = 12;

/// The content-box size of each query container that has a box of its own (of an inline
/// box or a part of a table none can be asked for), and (E225-M1) how those of
/// `scroll-state` scroll or stick while the window shows `window` of the page and the scroll
/// containers are `scrolled`. Empty without a need for them. `pass`: how often the styles
/// were made for what this returned.
pub fn containers(
    root: &mut LayoutBox,
    styled: &StyledTree,
    doc: &Document,
    window: Rect,
    scrolled: &dyn Fn(&LayoutBox) -> (f32, f32),
    pass: usize,
) -> Containers {
    let mut out = Containers::default();
    if !styled.has_containers() {
        return out;
    }
    // A box that sticks for its styles, which let it go, has those of the second pass:
    // browsers turn from one to the other with each frame.
    let scroll = styled.asks_scroll() && pass < 2;
    if scroll {
        pin(root, styled, window, scrolled);
    } else if pass >= 2 {
        out.scroll.clone_from(&styled.containers().scroll);
    }
    let page = scroll.then(|| crate::page_extent(root, styled, doc, (window.width, window.height)));
    let html = root.style.node();
    let mut stack = vec![&*root];
    while let Some(b) = stack.pop() {
        let id = b.style.node();
        // (An inline box is there once for each line.)
        if scroll && b.own_style(styled).is_some_and(|s| s.container_scroll) && !out.scroll.contains_key(&id) {
            let (at, ranges, free) = if id == html {
                let end = page.expect("made above");
                let ranges = [(0.0, end.0 - window.width), (0.0, end.1 - window.height)];
                ((window.x, window.y), ranges, [true, window.height.is_finite()])
            } else {
                let o = b.overflow(styled);
                let free = [o.x, o.y].map(|o| matches!(o, Overflow::Scroll | Overflow::Auto));
                (scrolled(b), b.scroll_range(styled), free)
            };
            // Whether there is something to scroll to before and after where it is.
            let room = |at: f32, (from, to): (f32, f32), free: bool| {
                let at = at.min(to).max(from);
                (free && at - from > 0.5, free && to - at > 0.5)
            };
            let ((left, right), (up, down)) = (room(at.0, ranges[0], free[0]), room(at.1, ranges[1], free[1]));
            let (stuck, way) = (b.stuck, doc.scroll_direction(id));
            out.scroll.insert(id, ScrollState {
                stuck: [stuck.1 > 0.0, stuck.0 < 0.0, stuck.1 < 0.0, stuck.0 > 0.0],
                scrollable: [up, right, down, left],
                scrolled: [way.1 < 0.0, way.0 > 0.0, way.1 > 0.0, way.0 < 0.0],
            });
        }
        let style = styled.get(id).filter(|s| s.container_type != ContainerType::Normal);
        let sized = style.is_some_and(|s| {
            !matches!(
                s.display,
                Display::Inline
                    | Display::Contents
                    | Display::None
                    | Display::Table
                    | Display::InlineTable
                    | Display::TableCell
                    | Display::TableRow
                    | Display::TableRowGroup
                    | Display::TableHeaderGroup
                    | Display::TableFooterGroup
                    | Display::TableColumn
                    | Display::TableColumnGroup
            )
        });
        if sized {
            let content = b.dimensions.content;
            out.sizes.entry(id).or_insert((content.width, content.height));
        }
        stack.extend(b.children.iter().rev());
    }
    unpin(root);
    out
}
