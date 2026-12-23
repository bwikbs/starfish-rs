//! `@container` size-condition evaluation (E25-M1). Unlike `@media`, it is evaluated
//! per element against its nearest query container's content-box size (inline + block
//! px), not the viewport.

use starfish_css::{ContainerBlock, ContainerQuery};

use crate::{media, Viewport};

/// E151-M21: a query container around an element, and the one around that.
#[derive(Clone, Copy)]
pub(crate) struct Container<'a> {
    pub inline: f32,
    /// 0 for one of its inline size only.
    pub block: f32,
    /// Its names, with spaces between.
    pub name: Option<&'a str>,
    pub outer: Option<&'a Container<'a>>,
}

/// Whether the conditions `cb` is in all hold.
pub(crate) fn applies(cb: &ContainerBlock, at: Option<&Container>, vp: Viewport) -> bool {
    cb.queries.iter().all(|q| holds(q, at, vp))
}

/// Whether the condition of `q` holds for the nearest container with its name.
/// E151-M21: conditions are those of `@media`, with a container for the window
/// (`width` for the inline size, `height` for the block size).
// shortcut: an `em` is 16px, not the font size of the container; no `style()` queries.
fn holds(q: &ContainerQuery, at: Option<&Container>, vp: Viewport) -> bool {
    let named = |c: &Container, name: &str| c.name.is_some_and(|n| n.split(' ').any(|n| n == name));
    let mut around = std::iter::successors(at, |c| c.outer);
    let Some(c) = around.find(|c| q.name.as_deref().is_none_or(|name| named(c, name))) else {
        return false;
    };
    // (No comparison holds for a size that cannot be asked for.)
    let height = if c.block > 0.0 { c.block } else { f32::NAN };
    media::known(&q.condition, Viewport { width: c.inline, height, ..vp }) == Some(true)
}
