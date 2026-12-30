//! E204-M1: the sizes that `@container` and the `cq*` units are about.

use std::collections::HashMap;

use starfish_dom::NodeId;
use starfish_style::{ContainerType, Display, StyledTree};

use crate::LayoutBox;

/// How often styles and boxes are made again for each other: containers in each other
/// that deep settle.
pub const MOST_CONTAINER_PASSES: usize = 12;

/// The content-box size of each query container that has a box of its own (of an inline
/// box or a part of a table none can be asked for). Empty without a need for them.
pub fn container_sizes(root: &LayoutBox, styled: &StyledTree) -> HashMap<NodeId, (f32, f32)> {
    let mut out = HashMap::new();
    if !styled.has_containers() {
        return out;
    }
    let mut stack = vec![root];
    while let Some(b) = stack.pop() {
        let id = b.style.node();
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
            out.entry(id).or_insert((content.width, content.height));
        }
        stack.extend(b.children.iter().rev());
    }
    out
}
