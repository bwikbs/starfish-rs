//! `@container` size-condition evaluation (E25-M1). Unlike `@media`, it is evaluated
//! per element against its nearest query container's content-box size (inline + block
//! px), not the viewport.

use starfish_css::ContainerBlock;

use crate::{media, Viewport};

/// E151-M21: a query container around an element, and the one around that.
#[derive(Clone, Copy)]
pub(crate) struct Container<'a> {
    pub inline: f32,
    /// 0 for one of its inline size only.
    pub block: f32,
    pub name: Option<&'a str>,
    pub outer: Option<&'a Container<'a>>,
}

/// Whether the condition of `cb` holds for the nearest container with its name.
/// E151-M21: conditions are those of `@media`, with a container for the window
/// (`width` for the inline size, `height` for the block size).
// shortcut: an `em` is 16px, not the font size of the container; no `style()` queries.
pub(crate) fn applies(cb: &ContainerBlock, at: Option<&Container>, vp: Viewport) -> bool {
    let mut around = std::iter::successors(at, |c| c.outer);
    let Some(c) = around.find(|c| cb.name.is_none() || c.name == cb.name.as_deref()) else {
        return false;
    };
    // (No comparison holds for a size that cannot be asked for.)
    let height = if c.block > 0.0 { c.block } else { f32::NAN };
    media::known(&cb.condition, Viewport { width: c.inline, height, ..vp }) == Some(true)
}
