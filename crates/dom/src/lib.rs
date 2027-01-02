//! starfish-dom — arena-based DOM node tree.
//!
//! The whole tree is owned by a single [`Document`]; nodes live in a `Vec`
//! indexed by a `u32`-newtype [`NodeId`]. Sibling/parent links are plain
//! integers, so `append_child` is O(1) and traversal needs no borrow dance.

mod canvas; // E149-M6
pub use canvas::CanvasPixels;
pub mod editing; // E101-M4
mod forms; // E114-M1
mod memory; // E104-M2
mod image_map; // E178-M2
mod pointer; // E177-M1
pub use pointer::{Fires, Pointer, PointerType, TouchPoint};
mod sanitize; // E114-M1
pub use sanitize::input_number;
mod transition; // E234-M2
pub use transition::ViewTransition;
mod select; // E114-M1
mod sheet_text; // E171-M1
pub use sheet_text::SheetText;

pub use forms::{ControlState, CustomState}; // E114-M1

/// E104-M1: what a subsystem holds, for `starfish bench --memory`: named
/// byte counts (heap bytes it owns, estimated where the allocator's are not
/// known — capacities × element sizes). Here because every crate that holds
/// page state depends on this one.
pub trait MemoryReport {
    fn bytes(&self) -> Vec<(&'static str, usize)>;
}

/// Index into `Document::nodes`. 4 bytes, `Copy`. Only valid for the
/// `Document` that produced it.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct NodeId(u32);

impl NodeId {
    /// The raw arena index. Stable for the life of the `Document` (ids are
    /// never invalidated; the arena only grows). Useful as a plain-integer key
    /// for host-side caches that can't carry a `NodeId`.
    pub fn index(self) -> u32 {
        self.0
    }

    /// E33-M1: reconstruct a `NodeId` from a raw arena index. Only valid for
    /// the `Document` that produced indices in this range (the snapshot-walk
    /// helpers pass indices `< node_count()`).
    pub fn from_index(i: u32) -> NodeId {
        NodeId(i)
    }
}

/// Maximum DOM nesting depth the recursive serialize/copy routines descend.
/// Beyond this, those routines truncate the subtree (degrade gracefully)
/// instead of recursing further and overflowing the stack — a stack overflow
/// is an uncatchable `SIGABRT`. 512 is far deeper than any real page yet
/// shallow enough to never blow the stack.
const MAX_DOM_DEPTH: usize = 512;

#[derive(Debug, Clone, PartialEq)] // E103-M1: `changed_since`
pub struct Node {
    pub kind: NodeKind,
    parent: Option<NodeId>,
    first_child: Option<NodeId>,
    last_child: Option<NodeId>,
    prev_sibling: Option<NodeId>,
    next_sibling: Option<NodeId>,
}

impl Node {
    /// E103-M2: the node's tree links — parent, first child, last child,
    /// previous sibling, next sibling — for a reader of a node that is no
    /// longer in a document (`Document::copy_from`).
    pub fn links(&self) -> [Option<NodeId>; 5] {
        [self.parent, self.first_child, self.last_child, self.prev_sibling, self.next_sibling]
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum NodeKind {
    Document,
    Doctype(Doctype),
    Element(Element),
    Text(String),
    Comment(String),
    /// E110-M1: a processing instruction (`<?target data?>`): target, data.
    ProcessingInstruction(String, String),
    /// E33-M1: the root of a shadow tree. A real arena node whose children are
    /// the shadow tree; reached via [`Document::shadow_root`], NOT linked into
    /// its host's `first_child` chain (so `children(host)` stays light-DOM-only).
    ShadowRoot(ShadowMode),
    /// E63-M2: a `DocumentFragment` (`document.createDocumentFragment()`). A
    /// detached container whose children are moved (not the fragment itself)
    /// when it is appended/inserted into a tree.
    DocumentFragment,
}

/// E230-M1: what a shadow root was made with, besides its mode, `delegatesFocus` and
/// `slotAssignment`. `declarative`: by the parser, and no script took it over.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ShadowFlags {
    pub clonable: bool,
    pub serializable: bool,
    pub declarative: bool,
}

/// E230-M1: whether an element of this name can have a shadow root (DOM "valid shadow
/// host name").
pub fn is_shadow_host_name(name: &str) -> bool {
    const RESERVED: [&str; 8] = ["annotation-xml", "color-profile", "font-face", "font-face-src", "font-face-uri",
        "font-face-format", "font-face-name", "missing-glyph"];
    matches!(
        name,
        "article" | "aside" | "blockquote" | "body" | "div" | "footer" | "h1" | "h2" | "h3" | "h4" | "h5" | "h6"
            | "header" | "main" | "nav" | "p" | "section" | "span"
    ) || (name.contains('-') && name.starts_with(|c: char| c.is_ascii_lowercase()) && !RESERVED.contains(&name))
}

/// E33-M1: a shadow root's encapsulation mode. `Open` exposes the root via
/// `element.shadowRoot`; `Closed` returns `null` there.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShadowMode {
    Open,
    Closed,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Doctype {
    pub name: String,
    /// E91-M5: the doctype's public / system identifiers ("" when absent).
    pub public_id: String,
    pub system_id: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Element {
    /// Lowercased tag name, e.g. `"div"`.
    pub name: String,
    pub attrs: Vec<Attr>,
    /// E114-M1: the form control state apart from the attributes (`forms.rs`);
    /// `None` while it follows them.
    pub state: Option<Box<ControlState>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Attr {
    /// Lowercased attribute name.
    pub name: String,
    pub value: String,
}

/// E20-M1: an RGBA color resolved by the JS layer (dom has no css dep, so the
/// canvas 2D context stores already-resolved colors here rather than CSS strings).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct CanvasColor {
    pub r: u8,
    pub g: u8,
    pub b: u8,
    pub a: u8,
}

/// E20-M2: canvas `lineCap` mode.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum CanvasLineCap {
    Butt,
    Round,
    Square,
}

/// E20-M2: canvas `lineJoin` mode.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum CanvasLineJoin {
    Miter,
    Round,
    Bevel,
}

/// E20-M2: gradient geometry. Coordinates are in canvas user space (the same
/// space the path/rect ops use); the active transform is applied at paint time.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum CanvasGradientKind {
    Linear {
        x0: f32,
        y0: f32,
        x1: f32,
        y1: f32,
    },
    Radial {
        x0: f32,
        y0: f32,
        r0: f32,
        x1: f32,
        y1: f32,
        r1: f32,
    },
    /// E235-M2: around `(x, y)`, from the angle `start` on (radians, clockwise).
    Conic { start: f32, x: f32, y: f32 },
}

/// E235-M3: how the text of a canvas is set, next to its font.
#[derive(Clone, PartialEq, Debug, Default)]
pub struct CanvasTextStyle {
    pub rtl: bool,
    /// px.
    pub letter_spacing: f32,
    pub word_spacing: f32,
    /// `fontKerning` is `none`.
    pub no_kerning: bool,
    /// OpenType features, for `fontVariantCaps`.
    pub features: Vec<([u8; 4], u32)>,
}

/// E20-M2: a snapshot of a `CanvasGradient` (geometry + color stops) recorded
/// into the op stream. The JS `CanvasGradient` object is mutable (addColorStop);
/// the value pushed into an op captures the stops at the moment fillStyle/
/// strokeStyle is assigned.
#[derive(Clone, PartialEq, Debug)]
pub struct CanvasGradient {
    pub kind: CanvasGradientKind,
    /// `(offset, color)` stops in insertion order (offset typically in `0..=1`).
    pub stops: Vec<(f32, CanvasColor)>,
}

/// E100-M5: a `CanvasPattern` snapshot: the source image (an `<img>` URL or a
/// `<canvas>` snapshot taken at `createPattern` time), whether it repeats along
/// x / y, and its `setTransform` matrix `[a,b,c,d,e,f]`.
#[derive(Clone, PartialEq, Debug)]
pub struct CanvasPattern {
    pub source: CanvasImageSrc,
    pub repeat_x: bool,
    pub repeat_y: bool,
    pub transform: [f32; 6],
    /// E143-M10: a canvas filled with it is tainted (`Document::canvas_taint`).
    pub tainted: bool,
}

/// E143-M10: an image as it was when a script drew it on a canvas: its file, so
/// that what is painted is what was looked at then, whatever its URL gives later.
#[derive(Debug)]
pub struct CanvasImage {
    /// Unique in the process.
    pub id: u64,
    /// Not decoded; empty for a broken image.
    pub bytes: Vec<u8>,
}

impl CanvasImage {
    pub fn new(bytes: Vec<u8>) -> std::sync::Arc<CanvasImage> {
        static IDS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let id = IDS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        std::sync::Arc::new(CanvasImage { id, bytes })
    }
}

impl PartialEq for CanvasImage {
    fn eq(&self, other: &CanvasImage) -> bool {
        self.id == other.id
    }
}

/// E20-M3: canvas `textAlign` mode.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum CanvasTextAlign {
    Start,
    End,
    Left,
    Right,
    Center,
}

/// E20-M3: canvas `textBaseline` mode.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum CanvasTextBaseline {
    Hanging, // E235-M3
    Ideographic,
    Alphabetic,
    Top,
    Middle,
    Bottom,
}

/// E20-M3: the image source for `drawImage`: the file of an image, or (E149-M6) the
/// pixels a canvas or an `ImageBitmap` had when it was drawn.
#[derive(Clone, PartialEq, Debug)]
pub enum CanvasImageSrc {
    Image(std::sync::Arc<CanvasImage>),
    Pixels(std::sync::Arc<CanvasPixels>),
}

/// E20-M1: a single recorded `<canvas>` 2D drawing operation. The JS context
/// records these into [`Document::canvas_ops`]; paint replays them into a
/// backing pixmap. js can't rasterize (paint→js cycle), so the op list is the
/// hand-off boundary.
#[derive(Clone, PartialEq, Debug)]
pub enum CanvasOp {
    SetFillStyle(CanvasColor),
    SetStrokeStyle(CanvasColor),
    SetLineWidth(f32),
    FillRect(f32, f32, f32, f32),
    StrokeRect(f32, f32, f32, f32),
    ClearRect(f32, f32, f32, f32),
    BeginPath,
    MoveTo(f32, f32),
    LineTo(f32, f32),
    ClosePath,
    Rect(f32, f32, f32, f32),
    /// x, y, radius, start_angle, end_angle, counterclockwise
    Arc(f32, f32, f32, f32, f32, bool),
    Fill,
    Stroke,
    // --- E20-M2 (append-only; M1 variants above are unchanged) ---
    /// Push the current drawing state onto the save stack.
    Save,
    /// Pop the save stack back into the current drawing state.
    Restore,
    /// Multiply the current transform by `[a,b,c,d,e,f]` (translate/scale/rotate
    /// /transform all lower to this).
    Transform(f32, f32, f32, f32, f32, f32),
    /// Replace the current transform with `[a,b,c,d,e,f]` (`setTransform`).
    SetTransform(f32, f32, f32, f32, f32, f32),
    SetGlobalAlpha(f32),
    SetLineCap(CanvasLineCap),
    SetLineJoin(CanvasLineJoin),
    SetLineDash(Vec<f32>),
    /// Quadratic curve: control `(cx,cy)`, end `(x,y)`.
    QuadTo(f32, f32, f32, f32),
    /// Cubic curve: controls `(c1x,c1y)`,`(c2x,c2y)`, end `(x,y)`.
    BezierTo(f32, f32, f32, f32, f32, f32),
    /// Intersect the clip region with the current path.
    Clip,
    SetFillStyleGradient(CanvasGradient),
    SetStrokeStyleGradient(CanvasGradient),
    // --- E20-M3 (append-only) ---
    /// Set the current font (parsed from the `font` shorthand).
    SetFont {
        size_px: f32,
        family: Vec<String>,
        weight: u16,
        italic: bool,
    },
    /// E152-M3: `fontStretch`, in percent.
    SetFontStretch(f32),
    SetTextAlign(CanvasTextAlign),
    SetTextBaseline(CanvasTextBaseline),
    FillText {
        text: String,
        x: f32,
        y: f32,
        max_width: Option<f32>,
    },
    StrokeText {
        text: String,
        x: f32,
        y: f32,
        max_width: Option<f32>,
    },
    DrawImage {
        source: CanvasImageSrc,
        /// `(sx, sy, sw, sh)` source crop; `None` = whole image.
        src_rect: Option<(f32, f32, f32, f32)>,
        /// `(dx, dy, dw, dh)`; `dw`/`dh` `None` = intrinsic size.
        dst: (f32, f32, Option<f32>, Option<f32>),
    },
    // --- E100-M5 (append-only) ---
    /// `fill("evenodd")` / `clip("evenodd")` of the current path.
    FillEvenOdd,
    ClipEvenOdd,
    /// Fill / stroke / clip a `Path2D`: `path` holds path-building ops only
    /// (`MoveTo` … `Arc`); `op` is `Fill`, `FillEvenOdd`, `Stroke`, `Clip` or
    /// `ClipEvenOdd`. The current path is untouched.
    DrawPath {
        path: Vec<CanvasOp>,
        op: Box<CanvasOp>,
    },
    /// `putImageData`: straight-alpha RGBA `data` (`w`×`h`) written at `(x, y)`
    /// in backing pixels, replacing them (no transform, alpha, clip or
    /// compositing).
    PutImageData {
        x: i32,
        y: i32,
        w: u32,
        h: u32,
        data: Vec<u8>,
    },
    /// `globalCompositeOperation` keyword (validated by the context).
    SetComposite(String),
    SetLineDashOffset(f32),
    SetMiterLimit(f32),
    SetImageSmoothing(bool),
    SetShadow {
        color: CanvasColor,
        blur: f32,
        offset: (f32, f32),
    },
    /// `ctx.filter`: a CSS `filter` value (`none` clears).
    SetFilter(String),
    SetFillStylePattern(CanvasPattern),
    SetStrokeStylePattern(CanvasPattern),
    /// E149-M6: the whole bitmap is this from here on, whatever the state.
    Bitmap(std::sync::Arc<CanvasPixels>),
    /// E235-M2: always the first: `{ alpha: false }`, a bitmap without transparency.
    Opaque,
    /// E235-M2: `beginLayer()` / `endLayer()`: what is between them is drawn as one image.
    BeginLayer,
    EndLayer,
    SetTextStyle(CanvasTextStyle), // E235-M3
}

/// E77-M1: user-interaction state, set by a window shell and read by the
/// `:hover`/`:active`/`:focus`/`:target` matchers. Each is the innermost
/// element in that state (`:hover`/`:active` also match its ancestors).
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct Interaction {
    pub hover: Option<NodeId>,
    pub active: Option<NodeId>,
    pub focus: Option<NodeId>,
    pub target: Option<NodeId>,
    /// The pointer gave `focus`: `:focus-visible` is then for what one types in alone.
    pub by_pointer: bool,
}

/// E101-M1: a DOM boundary point. In a `Text` node `offset` counts UTF-16
/// code units of its data (what scripts see); in any other node it is a child
/// index (`0..=children`).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Position {
    pub node: NodeId,
    pub offset: u32,
}

/// E101-M1: the document's selection (one range): where it was started and
/// where it ends now — `focus` may precede `anchor` in tree order (a backward
/// selection); equal points are a caret. Set by a window shell (drag) or by
/// scripts (`getSelection()`); read by the painter and the clipboard.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct DocSelection {
    pub anchor: Position,
    pub focus: Position,
}

/// E222-M1: a custom highlight (`CSS.highlights`).
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct DocHighlight {
    pub name: String,
    pub ranges: Vec<HighlightRange>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum HighlightRange {
    /// A `Range`: what [`Document::range`] has under this number now.
    Live(u32),
    /// A `StaticRange`.
    Static(Position, Position),
}

/// E223-M1: a `Range` object.
#[derive(Clone, Debug)]
struct LiveRange {
    id: u32,
    points: (Position, Position),
    /// Gone with the object.
    object: std::sync::Weak<()>,
}

/// E230-M4: where a `NodeIterator` is: at a node below `root`, or before it.
#[derive(Clone, Debug)]
pub struct NodeWalk {
    pub root: NodeId,
    pub node: NodeId,
    pub before: bool,
}

/// E101-M3: the selection of a text control (`<input>` / `<textarea>`):
/// `start <= end`, UTF-16 offsets into its value (what scripts see); equal
/// offsets are a caret. `backward`: `Some(true)` the caret end is `start`,
/// `Some(false)` it is `end`, `None` no direction (`selectionDirection`).
/// The offsets are not adjusted when the value changes: readers clamp.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct TextSelection {
    pub start: u32,
    pub end: u32,
    pub backward: Option<bool>,
}

/// E101-M3: the char offset of UTF-16 offset `at` in `s` (clamped to its
/// end; an offset inside a surrogate pair is the pair's start).
pub fn utf16_to_char(s: &str, at: u32) -> usize {
    let mut units = 0;
    s.chars().take_while(|c| { units += c.len_utf16() as u32; units <= at }).count()
}

/// E101-M3: the UTF-16 offset of char offset `at` in `s` (clamped).
pub fn char_to_utf16(s: &str, at: usize) -> u32 {
    s.chars().take(at).map(|c| c.len_utf16() as u32).sum()
}

/// E90-M5: the document mode (HTML §13.2.6.4.1), chosen by the parser from the
/// doctype. Documents built in code are no-quirks.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum DocumentMode {
    #[default]
    NoQuirks,
    LimitedQuirks,
    Quirks,
}

/// E226-M2: an element, or (1, 2, 3) its `::before`, `::after` or another part of it, that a
/// scroll container snaps to.
pub type SnapTarget = (NodeId, u8);

/// E226-M2: of a scroll container with a `scroll-snap-type`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Snapped {
    /// Its scroll offset.
    pub at: (f32, f32),
    /// What is aligned with it on the x and the y axis, in tree order.
    pub on: [Vec<SnapTarget>; 2],
    /// It is on its way to another one.
    pub moving: bool,
}

#[derive(Clone)]
pub struct Document {
    nodes: Vec<Node>,
    root: NodeId,
    /// E11-M3: monotonic counter bumped by every structural/attribute mutation.
    /// Lets host-side caches (e.g. getComputedStyle's styled-tree memo) detect
    /// "did the DOM change since I last looked" in O(1). A pure "did it change"
    /// signal — not an exact mutation count (double-bumps are harmless).
    mutation_version: u64,
    /// E20-M1: recorded `<canvas>` 2D drawing ops, keyed by canvas NodeId.
    /// Op append does NOT bump `mutation_version` (it's neither structural nor
    /// an attribute change).
    canvas_ops: std::collections::HashMap<NodeId, Vec<CanvasOp>>,
    /// E143-M10: the canvases with pixels scripts may not read.
    canvas_tainted: std::collections::HashSet<NodeId>,
    /// E149-M6: what the ops of a canvas hold, in bytes.
    canvas_weight: std::collections::HashMap<NodeId, usize>,
    /// E33-M1: host NodeId → its shadow-root NodeId. The shadow root lives in
    /// `nodes` but is reached only through this side map (one root per host).
    shadow_roots: std::collections::HashMap<NodeId, NodeId>,
    /// E112-M1: slot → its manually assigned nodes (`slot.assign()`), for the
    /// shadow roots made with `slotAssignment: "manual"` (`manual_roots`).
    manual_slots: std::collections::HashMap<NodeId, Vec<NodeId>>,
    manual_roots: std::collections::HashSet<NodeId>,
    /// E194-M1: the hosts whose shadow root was made with `delegatesFocus`.
    delegating: std::collections::HashSet<NodeId>,
    /// E230-M1: shadow root → what else it was made with.
    shadow_flags: std::collections::HashMap<NodeId, ShadowFlags>,
    /// E154-M5: see `shadow_version`.
    shadow_version: u64,
    /// E112-M3: `<template>` → its content, a detached DocumentFragment.
    template_contents: std::collections::HashMap<NodeId, NodeId>,
    /// E36-M3: NodeIds of `[popover]` elements whose internal "open" flag is set
    /// (via `showPopover`/`togglePopover`). Read by the `:popover-open` matcher.
    /// Kept off the node arena so it never pollutes attribute serialization.
    popover_open: std::collections::HashSet<NodeId>,
    /// E232-M2: a node is on its way (`move_before`): it keeps its state.
    moving: bool,
    /// E232-M2: what had the focus was taken out (`take_focus_lost`).
    focus_lost: bool,
    /// E234-M2: see [`Document::transition`], and how many there were.
    transition: (u64, Option<std::rc::Rc<ViewTransition>>),
    /// E227-M6: see `implicit_anchor`.
    sources: std::collections::HashMap<NodeId, NodeId>,
    /// E227-M5: what layout keeps from one frame for the next ones, and how far the window is
    /// scrolled. (The document stays the same version.)
    pub layout_memory: std::cell::RefCell<Option<std::rc::Rc<dyn std::any::Any>>>,
    pub window_scroll: std::cell::Cell<(f32, f32)>,
    /// E234-M4: what is under it shows through: a frame's.
    pub see_through: std::cell::Cell<bool>,
    /// E108-M5: the modal dialogs in the top layer, the topmost last.
    top_layer: Vec<NodeId>,
    /// E37-M2: per-element scroll offset (x = scrollLeft, y = scrollTop), set via
    /// JS `scrollTop`/`scrollLeft`. Absent → (0, 0). Negatives are clamped to 0
    /// here; the full clamp to scrollHeight/scrollWidth needs layout, so the
    /// painter clamps the applied offset at paint time.
    scroll_offsets: std::collections::HashMap<NodeId, (f32, f32)>,
    /// E225-M2: see [`Document::scrolled_by`].
    scroll_directions: std::collections::HashMap<NodeId, (f32, f32)>,
    /// E226-M2: see [`Document::snapped`].
    snapped: std::collections::HashMap<NodeId, Snapped>,
    /// E77-M1: see [`Interaction`].
    interaction: Interaction,
    /// E101-M1: see [`DocSelection`].
    selection: Option<DocSelection>,
    /// E222-M1: the points of every `Range` a script has, by their numbers.
    ranges: Vec<LiveRange>,
    /// E230-M4: by the address of its object, which is no other's as long as the entry is there.
    walks: std::collections::HashMap<usize, (NodeWalk, std::sync::Weak<()>)>,
    next_range: u32,
    /// The custom highlights, the lowest first.
    highlights: Vec<DocHighlight>,
    /// E101-M4: `document.designMode` is "on" (see `editing`).
    design_mode: bool,
    /// E101-M3: see [`TextSelection`], by text control.
    text_selections: std::collections::HashMap<NodeId, TextSelection>,
    /// E90-M5: see [`DocumentMode`].
    mode: DocumentMode,
    /// E98-M2: the encoding the document was decoded from (WHATWG name,
    /// `document.characterSet`).
    encoding: &'static str,
    /// E198-M2: the MIME type it came as, and the referrer policy its response set.
    content_type: String,
    referrer_policy: String,
    /// E102-M5: the Content-Security-Policy the document enforces: the URL
    /// whose origin is `'self'` and the policies (header values, then
    /// `<meta http-equiv>` contents), as `starfish_net::csp::Csp::of` reads it.
    csp: Option<(String, Vec<String>)>,
    /// E145-M3: its URL, also without a policy (`None` until a loader said it). A
    /// document made by another one (`srcdoc`, `about:blank`) has that one's.
    own_url: Option<String>,
    /// E145-M7: it is in a page that came over https.
    in_secure: bool,
    /// E130-M1: the `marginwidth` / `marginheight` attributes of the
    /// `<iframe>` the document is in, for its body's margins.
    frame_margins: [Option<String>; 2],
    /// E108-M3: see [`Cssom`].
    cssom: Cssom,
    /// E109-M2: see [`Change`]; `None` while nothing observes.
    journal: Option<Vec<Change>>,
    /// E153-M9: the journal of the user's edits (`editing::apply`), to be told to scripts.
    edited: Vec<Change>,
    /// E144-M11: see [`Document::take_renamed`]: the nodes it knows are below the
    /// number.
    renamed: (u32, Option<Vec<(NodeId, bool)>>),
    /// E146-M2: see [`Document::number_child_list`].
    kept_lists: std::collections::HashMap<NodeId, u64>,
    /// E146-M2: see [`Document::list_version`].
    list_versions: [u64; 3],
    /// E146-M5: see `count_siblings`: the `mutation_version` and, by parent, end,
    /// kind and tag, the last node asked for and its count.
    counted: std::cell::RefCell<(u64, SiblingCounts)>,
    /// E139-M10: see [`Document::written`].
    written: (u64, Vec<NodeId>),
    /// How far the `written` of the document was that `copy_from` made of this
    /// one what it is.
    copied: Option<(u64, usize)>,
    /// E117-M1: what scripts did to the SMIL timeline, as (clock, document
    /// time, paused) from that clock on (see [`Document::smil_time`]).
    smil_clock: Vec<(f64, f64, bool)>,
    /// E117-M4: instance times scripts added to animation elements, as
    /// (element, document time, an end time).
    smil_instances: Vec<(NodeId, f64, bool)>,
    /// E136-M3: the namespaces of the elements the tree does not tell them of
    /// (see [`Document::namespace`]).
    namespaces: std::collections::HashMap<NodeId, String>,
    /// E230-M2: see [`Document::shadow_sheet`].
    shadow_sheets: std::cell::RefCell<std::collections::HashMap<NodeId, std::rc::Rc<[SheetFile]>>>,
}

/// E230-M2: the text of a style sheet file, whose URLs are absolute, and if another imports
/// it the place of that one and which of its `@import`s it is.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct SheetFile {
    pub css: String,
    pub from: Option<(usize, usize)>,
}

type SiblingCounts =
    std::collections::HashMap<(Option<NodeId>, bool, bool, u32), (NodeId, u32)>;

/// A new number for [`Document::written`].
fn list_number() -> u64 {
    static LAST: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    LAST.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
}

/// How many nodes [`Document::take_renamed`] lists at most.
const RENAMED_MAX: usize = 4096;

/// E109-M2: what a mutation replaced, kept while a `MutationObserver`
/// observes (`set_journal`): the records' `oldValue`, and the siblings a
/// removed node had.
#[derive(Clone, Debug, PartialEq)]
pub enum Change {
    /// An attribute's value before it was set or removed (`None`: absent).
    Attr(NodeId, String, Option<String>),
    /// A text or comment node's data before it changed.
    Data(NodeId, String),
    /// A node detached from `parent`, between `prev` and `next`.
    Detached { parent: NodeId, node: NodeId, prev: Option<NodeId>, next: Option<NodeId> },
    /// E153-M9: a node put into `parent`, between `prev` and `next`.
    Inserted { parent: NodeId, node: NodeId, prev: Option<NodeId>, next: Option<NodeId> },
}

/// E108-M3: what scripts made of the document's style sheets through the
/// CSSOM (`insertRule`, `disabled`, `adoptedStyleSheets`, …).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Cssom {
    /// A `<style>` / `<link>` sheet's rules as text now, with the source they
    /// were read from (its text, or its `href`): a new source drops them.
    pub rewritten: std::collections::HashMap<NodeId, (String, SheetText)>,
    /// The `<style>` / `<link>` sheets that are `disabled`.
    pub disabled: std::collections::HashSet<NodeId>,
    /// E231-M3: those that a script turned on, whatever their title.
    pub enabled: std::collections::HashSet<NodeId>,
    /// E231-M3: the preferred set, once a script put a sheet with a title in.
    pub preferred: Option<String>,
    /// `adoptedStyleSheets` as text, by document or shadow root.
    pub adopted: std::collections::HashMap<NodeId, Vec<String>>,
    /// E228-M2: what `CSS.registerProperty()` was given.
    pub registered: Vec<RegisteredProperty>,
}

/// E228-M2: see [`Cssom::registered`].
#[derive(Clone, Debug, PartialEq)]
pub struct RegisteredProperty {
    pub name: String,
    pub syntax: String,
    pub inherits: bool,
    pub initial: Option<String>,
}

impl Default for Document {
    fn default() -> Self {
        Self::new()
    }
}

impl Document {
    /// New document containing only the `Document` root node (always `nodes[0]`).
    pub fn new() -> Document {
        let root = NodeId(0);
        let nodes = vec![Node {
            kind: NodeKind::Document,
            parent: None,
            first_child: None,
            last_child: None,
            prev_sibling: None,
            next_sibling: None,
        }];
        Document {
            nodes,
            root,
            mutation_version: 0,
            canvas_ops: std::collections::HashMap::new(),
            canvas_tainted: Default::default(),
            canvas_weight: Default::default(),
            shadow_roots: std::collections::HashMap::new(),
            manual_slots: std::collections::HashMap::new(),
            manual_roots: std::collections::HashSet::new(),
            delegating: Default::default(),
            shadow_flags: Default::default(),
            shadow_version: 0,
            template_contents: std::collections::HashMap::new(),
            popover_open: std::collections::HashSet::new(),
            moving: false,
            focus_lost: false,
            transition: (0, None),
            sources: std::collections::HashMap::new(),
            layout_memory: Default::default(),
            window_scroll: Default::default(),
            see_through: Default::default(),
            top_layer: Vec::new(), // E108-M5
            scroll_offsets: std::collections::HashMap::new(),
            scroll_directions: std::collections::HashMap::new(),
            snapped: std::collections::HashMap::new(),
            interaction: Interaction::default(),
            selection: None,
            ranges: Vec::new(),
            walks: Default::default(),
            next_range: 0,
            highlights: Vec::new(),
            design_mode: false, // E101-M4
            text_selections: std::collections::HashMap::new(), // E101-M3
            mode: DocumentMode::NoQuirks,
            encoding: "UTF-8",
            content_type: "text/html".into(),
            referrer_policy: String::new(),
            csp: None,
            own_url: None,
            in_secure: false,
            frame_margins: [None, None], // E130-M1
            cssom: Cssom::default(), // E108-M3
            journal: None, // E109-M2
            edited: Vec::new(),
            renamed: Default::default(),
            kept_lists: Default::default(),
            list_versions: [0; 3],
            counted: Default::default(),
            written: (list_number(), Vec::new()),
            copied: None,
            smil_clock: Vec::new(),  // E117-M1
            smil_instances: Vec::new(), // E117-M4
            namespaces: Default::default(),
            shadow_sheets: Default::default(),
        }
    }

    /// E139-M10: the nodes that may have changed, in order, so that who follows
    /// the document need not look at them all. Those that are new are not in it.
    /// The list begins anew at times: the number tells the lists of all apart.
    pub fn written(&self) -> (u64, &[NodeId]) {
        (self.written.0, &self.written.1)
    }

    /// E144-M11: for an index of names kept outside: what happened since it asked
    /// last. The number of nodes there were, and the nodes whose `id` or `name`
    /// attribute was set or removed or (`true`, E146-M7) that got a parent, of
    /// those; `None`: too much, or it is the first time.
    pub fn take_renamed(&mut self) -> Option<(u32, Vec<(NodeId, bool)>)> {
        let now = (self.node_count(), Some(Vec::new()));
        let (known, list) = std::mem::replace(&mut self.renamed, now);
        list.map(|list| (known, list))
    }

    fn note_renamed(&mut self, id: NodeId, placed: bool) {
        let (known, list) = &mut self.renamed;
        if id.0 < *known {
            if let Some(nodes) = list {
                nodes.push((id, placed));
                if nodes.len() > RENAMED_MAX {
                    *list = None;
                }
            }
        }
    }

    /// E146-M2: a number that changes when the tree does, or, with `class`, also when
    /// a `class` attribute does: for a list of the elements of a name or class.
    pub fn list_version(&self, class: bool) -> u64 {
        self.list_versions[0] + if class { self.list_versions[1] } else { 0 }
    }

    /// E153-M1: a number that changes when an `id` or `name` attribute does.
    pub fn names_version(&self) -> u64 {
        self.list_versions[2]
    }

    /// The child list of `parent` changes.
    fn relist(&mut self, parent: NodeId) {
        if !self.cssom.rewritten.is_empty() {
            self.cssom.rewritten.remove(&parent); // E231-M6: a `<style>` is read again
        }
        self.kept_lists.remove(&parent);
        self.list_versions[0] += 1;
    }

    /// E146-M2: a number for the child list of `n` as it is now. It has the same one
    /// ([`Document::child_list_number`]) until it changes.
    pub fn number_child_list(&mut self, n: NodeId) -> u64 {
        *self.kept_lists.entry(n).or_insert_with(list_number)
    }

    /// E146-M2: the number of the child list of `n`, if it has one.
    pub fn child_list_number(&self, n: NodeId) -> Option<u64> {
        self.kept_lists.get(&n).copied()
    }

    /// E109-M2: keep a [`Change`] for each mutation from now on (or stop).
    pub fn set_journal(&mut self, on: bool) {
        if on != self.journal.is_some() {
            self.journal = on.then(Vec::new);
        }
    }

    /// E109-M2: the changes kept since the last call.
    pub fn take_journal(&mut self) -> Vec<Change> {
        self.journal.as_mut().map(std::mem::take).unwrap_or_default()
    }

    /// E153-M9: `edit`, whose changes [`Self::take_edited`] gives.
    pub(crate) fn journaled<R>(&mut self, edit: impl FnOnce(&mut Self) -> R) -> R {
        let before = self.take_journal();
        let out = edit(self);
        let changes = self.take_journal();
        self.edited.extend(changes);
        if let Some(journal) = &mut self.journal {
            *journal = before;
        }
        out
    }

    /// E153-M9: what the user's edits changed since the last call, while scripts observe.
    pub fn take_edited(&mut self) -> Vec<Change> {
        std::mem::take(&mut self.edited)
    }

    fn note(&mut self, change: impl FnOnce(&Self) -> Option<Change>) {
        if self.journal.is_some() {
            if let Some(c) = change(self) {
                self.journal.as_mut().expect("on").push(c);
            }
        }
    }

    fn note_attr(&mut self, id: NodeId, name: &str) {
        if matches!(name, "id" | "name") {
            self.note_renamed(id, false);
        }
        self.list_versions[1] += u64::from(name == "class");
        self.list_versions[2] += u64::from(matches!(name, "id" | "name"));
        self.note(|d| {
            let NodeKind::Element(e) = &d.node(id).kind else { return None };
            let old = e.attrs.iter().find(|a| a.name == name).map(|a| a.value.clone());
            Some(Change::Attr(id, name.to_string(), old))
        });
    }

    /// E90-M5: the document mode (quirks / limited-quirks / no-quirks).
    pub fn mode(&self) -> DocumentMode {
        self.mode
    }

    /// E90-M5: set the document mode (the HTML parser does, from the doctype).
    pub fn set_mode(&mut self, mode: DocumentMode) {
        self.mode = mode;
    }

    /// E98-M2: the document's encoding name ("UTF-8" unless set).
    pub fn encoding(&self) -> &'static str {
        self.encoding
    }

    /// E98-M2: set by the loader from `starfish_net::decode_html`.
    pub fn set_encoding(&mut self, encoding: &'static str) {
        self.encoding = encoding;
    }

    /// E198-M2: see the `content_type` field.
    pub fn content_type(&self) -> &str {
        &self.content_type
    }

    /// E198-M2: set by the loader from `starfish_net::document_type`.
    pub fn set_content_type(&mut self, ty: String) {
        self.content_type = ty;
    }

    /// E198-M2: the `Referrer-Policy` of the response, or empty.
    pub fn referrer_policy(&self) -> &str {
        &self.referrer_policy
    }

    /// E198-M2: see [`Self::referrer_policy`].
    pub fn set_referrer_policy(&mut self, policy: String) {
        self.referrer_policy = policy;
    }

    /// E130-M1: see the `frame_margins` field.
    pub fn frame_margins(&self) -> &[Option<String>; 2] {
        &self.frame_margins
    }

    /// E130-M1: what the `<iframe>` `el` of `container` gives its document.
    pub fn set_frame_margins(&mut self, container: &Document, el: NodeId) {
        let attr = |name| container.get_attribute(el, name).map(str::to_string);
        self.frame_margins = [attr("marginwidth"), attr("marginheight")];
    }

    /// E102-M5: see the `csp` field.
    pub fn csp(&self) -> Option<&(String, Vec<String>)> {
        self.csp.as_ref()
    }

    /// E145-M3: the URL [`Self::set_csp`] was told.
    pub fn own_url(&self) -> Option<&str> {
        self.own_url.as_deref()
    }

    /// E145-M7: for a document that has its policies from another one, and no more.
    pub fn set_own_url(&mut self, url: String) {
        self.own_url = Some(url);
    }

    /// E145-M7: see the `in_secure` field.
    pub fn in_secure(&self) -> bool {
        self.in_secure
    }

    pub fn set_in_secure(&mut self, secure: bool) {
        self.in_secure = secure;
    }

    /// E108-M3: see [`Cssom`].
    pub fn cssom(&self) -> &Cssom {
        &self.cssom
    }

    /// E108-M3: what the CSSOM changed; restyles when it is new.
    pub fn set_cssom(&mut self, cssom: Cssom) {
        if self.cssom != cssom {
            self.cssom = cssom;
            self.shadow_version += 1;
            self.mutation_version += 1;
        }
    }

    /// E102-M5: set by the loader (`starfish_paint::Page`).
    pub fn set_csp(&mut self, self_url: String, policies: Vec<String>) {
        self.own_url = Some(self_url.clone());
        self.csp = (!policies.is_empty()).then_some((self_url, policies));
    }

    /// E77-M1: current user-interaction state.
    pub fn interaction(&self) -> Interaction {
        self.interaction
    }

    /// E77-M1: replace the user-interaction state. Bumps `mutation_version` so
    /// style caches re-evaluate.
    pub fn set_interaction(&mut self, i: Interaction) {
        self.interaction = i;
        self.mutation_version += 1;
    }

    /// E103-M1: the nodes that differ from `old` — an earlier state of this
    /// document (a clone taken before some mutations): a node whose kind
    /// (tag, attributes, character data) or tree links changed, and every
    /// node created since. A node's children changed when it is listed
    /// itself (its first / last child) or a child is (its sibling links).
    /// The other document state (interaction, selection, scroll offsets,
    /// canvas ops, popovers) is not looked at.
    pub fn changed_since(&self, old: &Document) -> Vec<NodeId> {
        let same = self.nodes.iter().zip(&old.nodes);
        let mut out: Vec<NodeId> = same
            .enumerate()
            .filter(|(_, (new, old))| new != old)
            .map(|(i, _)| NodeId(i as u32))
            .collect();
        out.extend((old.nodes.len()..self.nodes.len()).map(|i| NodeId(i as u32)));
        out
    }

    /// E103-M2: make this document — an earlier state of `src` (a clone of
    /// it taken before some mutations) — equal to `src`, copying only what
    /// differs: what `*self = src.clone()` does without the allocations of
    /// the nodes that are the same. Returns the nodes of
    /// `self.changed_since(&before)` with what each was (`None`: created
    /// since).
    pub fn copy_from(&mut self, src: &Document) -> Vec<(NodeId, Option<Node>)> {
        fn set<T: PartialEq + Clone>(to: &mut T, from: &T) {
            if to != from {
                to.clone_from(from);
            }
        }
        self.nodes.truncate(src.nodes.len());
        let mut out = Vec::new();
        let mut update = |i: usize, to: &mut Node| {
            let from = &src.nodes[i];
            if to != from {
                out.push((NodeId(i as u32), Some(std::mem::replace(to, from.clone()))));
            }
        };
        // E139-M10: when nobody wrote to it since the last time.
        let since = self.copied.filter(|c| self.written.1.is_empty() && c.0 == src.written.0);
        match since.and_then(|c| src.written.1.get(c.1..)) {
            Some(written) => {
                let mut ids: Vec<usize> = written.iter().map(|n| n.index() as usize).collect();
                ids.sort_unstable();
                ids.dedup();
                for i in ids {
                    if let Some(to) = self.nodes.get_mut(i) {
                        update(i, to);
                    }
                }
            }
            None => self.nodes.iter_mut().enumerate().for_each(|(i, to)| update(i, to)),
        }
        self.written = (list_number(), Vec::new());
        self.copied = Some((src.written.0, src.written.1.len()));
        for i in self.nodes.len()..src.nodes.len() {
            out.push((NodeId(i as u32), None));
        }
        let kept = self.nodes.len();
        self.nodes.extend_from_slice(&src.nodes[kept..]);
        // Every other field (a new field must be added here: the pattern is
        // exhaustive).
        let Document {
            nodes: _,
            root,
            mutation_version,
            canvas_ops,
            canvas_tainted,
            canvas_weight,
            shadow_roots,
            manual_slots,
            manual_roots,
            delegating,
            shadow_flags,
            shadow_version,
            template_contents,
            popover_open,
            transition,
            sources,
            layout_memory,
            window_scroll,
            see_through,
            top_layer,
            scroll_offsets,
            scroll_directions,
            snapped,
            interaction,
            selection,
            ranges,
            walks: _, // the script's document alone has them
            next_range,
            highlights,
            design_mode,
            text_selections,
            mode,
            encoding,
            content_type,
            referrer_policy,
            csp,
            own_url,
            in_secure,
            frame_margins,
            cssom,
            journal,
            edited: _,
            renamed: _,
            kept_lists: _, // the script's document alone has them
            list_versions,
            counted,
            written: _,
            copied: _,
            smil_clock,
            smil_instances,
            namespaces,
            moving: _,
            focus_lost: _,
            shadow_sheets: _, // who loads the sheets of this document puts them in
        } = self;
        (*root, *mutation_version) = (src.root, src.mutation_version);
        counted.take();
        *list_versions = src.list_versions;
        set(canvas_ops, &src.canvas_ops);
        set(canvas_tainted, &src.canvas_tainted);
        set(canvas_weight, &src.canvas_weight);
        set(shadow_roots, &src.shadow_roots);
        set(manual_slots, &src.manual_slots);
        set(manual_roots, &src.manual_roots);
        set(delegating, &src.delegating);
        set(shadow_flags, &src.shadow_flags);
        *shadow_version = src.shadow_version;
        set(template_contents, &src.template_contents);
        set(popover_open, &src.popover_open);
        transition.clone_from(&src.transition);
        sources.clone_from(&src.sources);
        layout_memory.clone_from(&src.layout_memory);
        window_scroll.clone_from(&src.window_scroll);
        see_through.clone_from(&src.see_through);
        set(top_layer, &src.top_layer);
        set(scroll_offsets, &src.scroll_offsets);
        set(scroll_directions, &src.scroll_directions);
        set(snapped, &src.snapped);
        (*interaction, *selection, *design_mode) = (src.interaction, src.selection, src.design_mode);
        ranges.clone_from(&src.ranges);
        *next_range = src.next_range;
        set(highlights, &src.highlights);
        set(text_selections, &src.text_selections);
        (*mode, *encoding) = (src.mode, src.encoding);
        set(content_type, &src.content_type);
        set(referrer_policy, &src.referrer_policy);
        set(csp, &src.csp);
        set(own_url, &src.own_url);
        *in_secure = src.in_secure;
        set(frame_margins, &src.frame_margins);
        set(cssom, &src.cssom);
        set(journal, &src.journal);
        set(smil_clock, &src.smil_clock);
        set(smil_instances, &src.smil_instances);
        set(namespaces, &src.namespaces);
        out
    }

    /// E101-M1: the document's selection. Its points are not adjusted when
    /// the tree changes: a reader must cope with a node that left the tree
    /// or an offset past the end.
    pub fn selection(&self) -> Option<DocSelection> {
        self.selection
    }

    /// E101-M1: replace the selection. Bumps `mutation_version` when it
    /// changed, so a kept frame is repainted.
    pub fn set_selection(&mut self, selection: Option<DocSelection>) {
        if self.selection != selection {
            self.selection = selection;
            self.mutation_version += 1;
        }
    }

    /// E222-M1: a new `Range`, at the start of the document; its number. It is there as long
    /// as `object`.
    pub fn add_range(&mut self, object: &std::sync::Arc<()>) -> u32 {
        if self.ranges.len() == self.ranges.capacity() {
            self.ranges.retain(|r| r.object.strong_count() > 0);
        }
        let at = Position { node: self.root, offset: 0 };
        let id = self.next_range;
        self.next_range += 1;
        self.ranges.push(LiveRange { id, points: (at, at), object: std::sync::Arc::downgrade(object) });
        id
    }

    pub fn range(&self, id: u32) -> Option<(Position, Position)> {
        let i = self.ranges.binary_search_by_key(&id, |r| r.id).ok()?;
        Some(self.ranges[i].points)
    }

    pub fn set_range(&mut self, id: u32, points: (Position, Position)) {
        let Ok(i) = self.ranges.binary_search_by_key(&id, |r| r.id) else { return };
        if self.ranges[i].points != points {
            self.ranges[i].points = points;
            if !self.highlights.is_empty() {
                self.mutation_version += 1;
            }
        }
    }

    /// E230-M4: where the `NodeIterator` of `object` is in the tree of `root`: at the start
    /// if this document does not know it.
    pub fn walk(&mut self, root: NodeId, object: &std::sync::Arc<()>) -> &mut NodeWalk {
        let key = std::sync::Arc::as_ptr(object) as usize;
        if !self.walks.contains_key(&key) {
            self.walks.retain(|_, w| w.1.strong_count() > 0);
        }
        let new = || (NodeWalk { root, node: root, before: true }, std::sync::Arc::downgrade(object));
        &mut self.walks.entry(key).or_insert_with(new).0
    }

    /// DOM "`NodeIterator` pre-remove steps": those at or in `child`, still in `parent`.
    fn walks_before_remove(&mut self, parent: NodeId, child: NodeId) {
        let mut walks = std::mem::take(&mut self.walks);
        for (w, _) in walks.values_mut() {
            let inside = |n: NodeId| self.tree_up(n).any(|n| n == child);
            if inside(w.root) || !inside(w.node) {
                continue;
            }
            if w.before {
                let up = self.tree_up(child).take_while(|&n| n != w.root);
                if let Some(next) = up.into_iter().find_map(|n| self.next_sibling(n)) {
                    w.node = next;
                    continue;
                }
                w.before = false;
            }
            let last = |n| std::iter::successors(Some(n), |&n| self.last_child(n)).last();
            w.node = self.prev_sibling(child).and_then(last).unwrap_or(parent);
        }
        self.walks = walks;
    }

    /// E223-M1: whether `is` holds for a point of a `Range` or of the selection.
    fn any_point(&self, is: impl Fn(Position) -> bool) -> bool {
        let of = self.selection.iter().flat_map(|s| [s.anchor, s.focus]);
        self.ranges.iter().flat_map(|r| [r.points.0, r.points.1]).chain(of).any(is)
    }

    /// Every point of a `Range` and of the selection is where `to` says.
    pub fn move_points(&mut self, to: impl Fn(Position) -> Position) {
        for r in &mut self.ranges {
            r.points = (to(r.points.0), to(r.points.1));
        }
        if let Some(s) = &mut self.selection {
            *s = DocSelection { anchor: to(s.anchor), focus: to(s.focus) };
        }
    }

    /// How many siblings are before `n`.
    pub fn index_of(&self, n: NodeId) -> u32 {
        std::iter::successors(self.prev_sibling(n), |&p| self.prev_sibling(p)).count() as u32
    }

    /// DOM §4.2.3 "insert": the points after `child`, which is new in `parent`.
    fn points_after_insert(&mut self, parent: NodeId, child: NodeId) {
        if self.any_point(|p| p.node == parent && p.offset > 0) {
            let index = self.index_of(child);
            self.move_points(|p| match p.node == parent && p.offset > index {
                true => Position { offset: p.offset + 1, ..p },
                false => p,
            });
        }
    }

    /// DOM "live range pre-remove steps": the points in and after `child`, still in `parent`.
    fn points_before_remove(&mut self, parent: NodeId, child: NodeId) {
        let up = |n: &NodeId| self.parent(*n).filter(|_| self.shadow_mode(*n).is_none());
        let inside = |n: NodeId| std::iter::successors(Some(n), up).any(|n| n == child);
        if !self.any_point(|p| p.node == parent && p.offset > 0 || inside(p.node)) {
            return;
        }
        let index = self.index_of(child);
        let nodes = self.ranges.iter().flat_map(|r| [r.points.0.node, r.points.1.node]);
        let nodes = nodes.chain(self.selection.iter().flat_map(|s| [s.anchor.node, s.focus.node]));
        let gone: std::collections::HashSet<NodeId> = nodes.filter(|&n| inside(n)).collect();
        self.move_points(|p| match p {
            _ if gone.contains(&p.node) => Position { node: parent, offset: index },
            _ if p.node == parent && p.offset > index => Position { offset: p.offset - 1, ..p },
            _ => p,
        });
    }

    pub fn highlights(&self) -> &[DocHighlight] {
        &self.highlights
    }

    /// Replace the custom highlights; the lowest comes first.
    pub fn set_highlights(&mut self, highlights: Vec<DocHighlight>) {
        if self.highlights != highlights {
            self.highlights = highlights;
            self.mutation_version += 1;
        }
    }

    /// The text in each range of each custom highlight, as `selected_ranges`.
    // (E230-M3: the shadow trees follow the document, each in one piece.)
    pub fn highlighted_ranges(&self) -> Vec<(&str, Vec<Vec<(NodeId, u32, u32)>>)> {
        if self.highlights.is_empty() {
            return Vec::new();
        }
        let mut order = self.tree_order();
        // What is between two points is in one tree.
        order.extend(self.shadow_roots.values().flat_map(|&r| self.subtree(r)));
        let index: std::collections::HashMap<NodeId, usize> = order.iter().enumerate().map(|(i, &n)| (n, i)).collect();
        let at = |n| index.get(&n).copied();
        let text = |r: &HighlightRange| {
            let (start, end) = match *r {
                HighlightRange::Live(id) => self.range(id)?,
                HighlightRange::Static(start, end) => {
                    let valid = |p: Position| p.offset as usize <= match self.kind(p.node) {
                        NodeKind::Text(t) => t.encode_utf16().count(),
                        _ => self.children(p.node).len(),
                    };
                    (valid(start) && valid(end)).then_some((start, end))?
                }
            };
            if self.tree_up(start.node).last() != self.tree_up(end.node).last() {
                return None;
            }
            Some(self.text_between(&order, self.order_key(&at, start)?, self.order_key(&at, end)?))
        };
        self.highlights.iter().map(|h| (&*h.name, h.ranges.iter().filter_map(text).collect())).collect()
    }

    /// E101-M3: the selection of text control `node`; `None` until the host
    /// or a script set one.
    pub fn text_selection(&self, node: NodeId) -> Option<TextSelection> {
        self.text_selections.get(&node).copied()
    }

    /// E101-M3: set the selection of text control `node`. Bumps
    /// `mutation_version` when it changed, so a kept frame is repainted.
    pub fn set_text_selection(&mut self, node: NodeId, selection: TextSelection) {
        if self.text_selections.insert(node, selection) != Some(selection) {
            self.mutation_version += 1;
        }
    }

    /// E101-M1: where a boundary point is in tree order: (the pre-order index
    /// of the node it is in or before, the offset inside a text node).
    fn order_key(&self, at: &dyn Fn(NodeId) -> Option<usize>, p: Position) -> Option<(usize, u32)> {
        if matches!(self.kind(p.node), NodeKind::Text(_)) {
            return Some((at(p.node)?, p.offset));
        }
        match self.children(p.node).get(p.offset as usize) {
            Some(&child) => Some((at(child)?, 0)),
            None => {
                // After the last child: before whatever follows the subtree.
                let mut last = p.node;
                while let Some(c) = self.last_child(last) {
                    last = c;
                }
                Some((at(last)? + 1, 0))
            }
        }
    }

    /// E101-M1: the selection's points in tree order (start, end), each as
    /// `order_key` gives it, with the pre-order list of the tree's nodes.
    /// `None` without a selection or when a point is not in the document.
    fn selection_span(&self) -> Option<(Vec<NodeId>, (usize, u32), (usize, u32))> {
        let sel = self.selection?;
        let order = self.tree_order();
        let at = |n: NodeId| order.iter().position(|&o| o == n);
        let a = self.order_key(&at, sel.anchor)?;
        let b = self.order_key(&at, sel.focus)?;
        Some((order, a.min(b), a.max(b)))
    }

    /// The nodes of the document, in tree order.
    fn tree_order(&self) -> Vec<NodeId> {
        let mut order = Vec::new();
        let mut stack = vec![self.root];
        while let Some(n) = stack.pop() {
            order.push(n);
            stack.extend(self.children(n).into_iter().rev());
        }
        order
    }

    /// E101-M1: the selected part of every text node, in tree order: (node,
    /// UTF-16 start, UTF-16 end), empty parts left out — what a highlight
    /// covers and what a copy takes.
    pub fn selected_ranges(&self) -> Vec<(NodeId, u32, u32)> {
        let Some((order, start, end)) = self.selection_span() else {
            return Vec::new();
        };
        self.text_between(&order, start, end)
    }

    /// The part of every text node between two points, as `selected_ranges`.
    pub fn text_in(&self, start: Position, end: Position) -> Vec<(NodeId, u32, u32)> {
        let order = self.subtree(self.tree_up(start.node).last().unwrap_or(self.root)); // E230-M3
        let at = |n: NodeId| order.iter().position(|&o| o == n);
        let points = self.order_key(&at, start).zip(self.order_key(&at, end));
        points.map(|(a, b)| self.text_between(&order, a, b)).unwrap_or_default()
    }

    /// The part of every text node between two points of `order`.
    fn text_between(&self, order: &[NodeId], start: (usize, u32), end: (usize, u32)) -> Vec<(NodeId, u32, u32)> {
        let mut out = Vec::new();
        for (i, &n) in order.iter().enumerate().take(end.0 + 1).skip(start.0) {
            let NodeKind::Text(data) = self.kind(n) else {
                continue;
            };
            let len = data.encode_utf16().count() as u32;
            let from = if i == start.0 { start.1.min(len) } else { 0 };
            let to = if i == end.0 { end.1.min(len) } else { len };
            if from < to {
                out.push((n, from, to));
            }
        }
        out
    }

    /// E191-M2: the selection as HTML, with the formats and the list or the table it is in.
    // shortcut: styles from a sheet are not written out (Chrome puts them in `style`); add
    // them when text pasted elsewhere should look the same.
    pub fn selected_html(&self) -> String {
        let Some((order, start, end)) = self.selection_span() else { return String::new() };
        let texts: std::collections::HashMap<NodeId, (u32, u32)> = self.selected_ranges().into_iter().map(|(n, a, b)| (n, (a, b))).collect();
        let alone = |n: &NodeId| matches!(self.kind(*n), NodeKind::Element(_)) && self.first_child(*n).is_none();
        let inside = order.get(start.0..end.0).unwrap_or_default().iter().copied().filter(alone);
        let ways: Vec<Vec<NodeId>> = inside
            .chain(texts.keys().copied())
            .map(|n| std::iter::successors(Some(n), |&n| self.parent(n)).collect())
            .collect();
        let taken: std::collections::HashSet<NodeId> = ways.iter().flatten().copied().collect();
        // What all of it is in.
        let Some(way) = ways.first() else { return String::new() };
        let Some(mut top) = way.iter().copied().find(|n| ways.iter().all(|w| w.contains(n))) else {
            return String::new();
        };
        // A format goes along; the block or the host it is in does not.
        let ends = |n: NodeId| match self.kind(n) {
            NodeKind::Element(e) => {
                matches!(e.name.as_str(), "html" | "body") || editing::is_block(self, n) || self.get_attribute(n, "contenteditable").is_some()
            }
            NodeKind::Text(_) => false,
            _ => true,
        };
        let bare = loop {
            let up = self.parent(top);
            match (self.tag_name(top), up) {
                (Some("ul" | "ol" | "table"), _) => break false,
                (Some("tr" | "tbody" | "thead" | "tfoot"), Some(up)) => top = up,
                _ if ends(top) => break true,
                (_, Some(up)) if !ends(up) => top = up,
                _ => break false,
            }
        };
        let mut out = String::new();
        if bare {
            self.children(top).into_iter().for_each(|c| self.selected_html_into(c, 0, &taken, &texts, &mut out));
        } else {
            self.selected_html_into(top, 0, &taken, &texts, &mut out);
        }
        out
    }

    fn selected_html_into(
        &self,
        id: NodeId,
        depth: usize,
        taken: &std::collections::HashSet<NodeId>,
        texts: &std::collections::HashMap<NodeId, (u32, u32)>,
        out: &mut String,
    ) {
        if depth > MAX_DOM_DEPTH || !taken.contains(&id) {
            return;
        }
        match self.kind(id) {
            NodeKind::Element(e) if !matches!(e.name.as_str(), "script" | "style") => {
                open_tag(e, out);
                if !is_void(&e.name) {
                    self.children(id).into_iter().for_each(|c| self.selected_html_into(c, depth + 1, taken, texts, out));
                    out.push_str("</");
                    out.push_str(&e.name);
                    out.push('>');
                }
            }
            NodeKind::Text(t) => {
                let units: Vec<u16> = t.encode_utf16().collect();
                let (from, to) = texts.get(&id).copied().unwrap_or_default();
                escape_text(&String::from_utf16_lossy(units.get(from as usize..to as usize).unwrap_or_default()), out);
            }
            _ => {}
        }
    }

    /// E101-M1: the selected text.
    // shortcut: the text nodes' data as it is in the DOM — no line breaks
    // between blocks, `display: none` / `user-select` not looked at; go
    // through layout when a copy must read like the page.
    pub fn selected_text(&self) -> String {
        let mut out = String::new();
        for (n, from, to) in self.selected_ranges() {
            if let NodeKind::Text(data) = self.kind(n) {
                let units: Vec<u16> = data.encode_utf16().collect();
                out.push_str(&String::from_utf16_lossy(&units[from as usize..to as usize]));
            }
        }
        out
    }

    pub fn root(&self) -> NodeId {
        self.root
    }

    /// E33-M1: number of nodes in the arena (ids `0..node_count()` are valid).
    /// Used by post-parse passes that snapshot every node id before mutating.
    pub fn node_count(&self) -> u32 {
        self.nodes.len() as u32
    }

    /// E11-M3: current DOM mutation version (see [`Document::mutation_version`]).
    #[inline]
    pub fn mutation_version(&self) -> u64 {
        self.mutation_version
    }

    /// E36-M3: set/clear the internal popover "open" flag for `id` (a `[popover]`
    /// element). Bumps `mutation_version` so style caches re-evaluate.
    pub fn set_popover_open(&mut self, id: NodeId, open: bool) {
        let changed = if open {
            self.popover_open.insert(id)
        } else {
            self.popover_open.remove(&id)
        };
        if changed {
            self.mutation_version += 1;
        }
    }

    /// E154-M5: the open popovers and (`true`) the modal dialogs, of which no node tells.
    pub fn raised(&self) -> std::collections::HashSet<(NodeId, bool)> {
        let popovers = self.popover_open.iter().map(|&n| (n, false));
        popovers.chain(self.top_layer().into_iter().map(|n| (n, true))).collect()
    }

    /// E108-M5: put the modal dialog `id` on top of the top layer, or take it
    /// out of it.
    pub fn set_in_top_layer(&mut self, id: NodeId, on: bool) {
        self.top_layer.retain(|&n| n != id);
        if on {
            self.top_layer.push(id);
        }
        self.mutation_version += 1;
    }

    /// E108-M5: the modal dialogs in the top layer that are in the document,
    /// the topmost last (one a script removed is out of it).
    pub fn top_layer(&self) -> Vec<NodeId> {
        self.top_layer.iter().copied().filter(|&n| self.is_connected(n)).collect()
    }

    /// E108-M5: whether `n` is in the document's tree.
    pub fn is_connected(&self, n: NodeId) -> bool {
        std::iter::successors(Some(n), |&c| self.parent(c)).any(|c| c == self.root)
    }

    /// E108-M5: whether `n` is a modal dialog in the top layer (`:modal`).
    pub fn is_modal(&self, n: NodeId) -> bool {
        self.top_layer.contains(&n) && self.top_layer().contains(&n)
    }

    /// E108-M5: whether `n` is inert: under an `inert` attribute, or outside
    /// the topmost modal dialog (HTML "blocked by a modal dialog").
    pub fn is_inert(&self, n: NodeId) -> bool {
        let up = || std::iter::successors(Some(n), |&c| self.parent(c));
        if up().any(|c| self.get_attribute(c, "inert").is_some()) {
            return true;
        }
        if self.top_layer.is_empty() {
            return false;
        }
        self.top_layer().last().is_some_and(|&top| !up().any(|c| c == top))
    }

    /// E108-M5: whether form control `el` (button, input, select, textarea,
    /// fieldset, option, optgroup) is disabled: by its own attribute, an
    /// `<optgroup disabled>` or a disabled select around an option, or a `<fieldset disabled>`
    /// around it outside that fieldset's first legend.
    pub fn form_disabled(&self, el: NodeId) -> bool {
        let tag = self.tag_name(el);
        let own = |n| self.get_attribute(n, "disabled").is_some();
        match tag {
            Some("option" | "optgroup") => return own(el) || self.in_disabled_select(el),
            Some("button" | "input" | "select" | "textarea" | "fieldset") if own(el) => return true,
            Some("button" | "input" | "select" | "textarea" | "fieldset") => {}
            _ if !self.is_form_custom(el) => return false,
            _ if own(el) => return true, // E154-M3
            _ => {}
        }
        let mut child = el;
        while let Some(p) = self.parent(child) {
            if self.tag_name(p) == Some("fieldset") && own(p) {
                let legend = self.children(p).into_iter().find(|&c| self.tag_name(c) == Some("legend"));
                if legend != Some(child) {
                    return true;
                }
            }
            child = p;
        }
        false
    }

    /// E143-M3: whether `<option>` / `<optgroup>` `el` is disabled by the
    /// `<optgroup>` it is in, through wrappers, or by its select.
    fn in_disabled_select(&self, el: NodeId) -> bool {
        let mut group = self.tag_name(el) == Some("optgroup");
        for n in std::iter::successors(self.parent(el), |&n| self.parent(n)) {
            match self.tag_name(n) {
                Some("select") => return self.form_disabled(n),
                Some("datalist" | "hr" | "option") => return false,
                Some("optgroup") if group => return false,
                Some("optgroup") if self.get_attribute(n, "disabled").is_some() => return true,
                Some("optgroup") => group = true,
                _ => {}
            }
        }
        false
    }

    /// E36-M3: whether `id`'s internal popover "open" flag is set.
    #[inline]
    pub fn is_popover_open(&self, id: NodeId) -> bool {
        self.popover_open.contains(&id)
    }

    /// E103-M5: every stored scroll offset (a frame's hit lists hold while
    /// these do).
    pub fn scroll_offsets(&self) -> &std::collections::HashMap<NodeId, (f32, f32)> {
        &self.scroll_offsets
    }

    /// E117-M1: the SMIL document time (seconds) at the render / script
    /// clock `clock` (seconds): the clock itself until a script pauses or
    /// seeks the timeline.
    pub fn smil_time(&self, clock: f64) -> f64 {
        match self.smil_clock.iter().rfind(|e| e.0 <= clock) {
            Some(&(_, time, true)) => time.max(0.0),
            Some(&(at, time, false)) => (time + clock - at).max(0.0),
            None => clock,
        }
    }

    /// E117-M1: whether a script paused the timeline at `clock`.
    pub fn smil_paused(&self, clock: f64) -> bool {
        self.smil_clock
            .iter()
            .rfind(|e| e.0 <= clock)
            .is_some_and(|e| e.2)
    }

    /// E117-M1: from `clock` on the document time is `time`, then still
    /// (`paused`) or running with the clock.
    // shortcut: the oldest of 64 changes go, so a render before them sees the
    // clock; keep more if a page seeks that often and renders far back.
    pub fn set_smil_clock(&mut self, clock: f64, time: f64, paused: bool) {
        self.smil_clock.retain(|e| e.0 < clock);
        if self.smil_clock.len() >= 64 {
            self.smil_clock.remove(0);
        }
        self.smil_clock.push((clock, time, paused));
        self.mutation_version += 1;
    }

    /// E117-M4: the begin (`end` false) or end instance times scripts gave
    /// the animation element `el` (`beginElement`, an event it waits for).
    pub fn smil_instances(&self, el: NodeId, end: bool) -> impl Iterator<Item = f64> + '_ {
        self.smil_instances
            .iter()
            .filter(move |i| i.0 == el && i.2 == end)
            .map(|i| i.1)
    }

    /// E117-M4: add an instance time (document seconds) to `el`.
    // shortcut: the oldest of 256 go; keep them per element if a page adds
    // that many and needs the old ones.
    pub fn add_smil_instance(&mut self, el: NodeId, time: f64, end: bool) {
        if self.smil_instances.len() >= 256 {
            self.smil_instances.remove(0);
        }
        self.smil_instances.push((el, time, end));
        self.mutation_version += 1;
    }

    /// E37-M2: `id`'s scroll offset `(scrollLeft, scrollTop)`, default `(0, 0)`.
    #[inline]
    pub fn scroll_offset(&self, id: NodeId) -> (f32, f32) {
        self.scroll_offsets.get(&id).copied().unwrap_or((0.0, 0.0))
    }

    /// E37-M2: store `id`'s scroll offset, negative where it scrolls to the left or up
    /// (E207-M1). To clamp it needs layout, so that is done at paint.
    /// Bumps `mutation_version` so dependent caches re-evaluate.
    pub fn set_scroll_offset(&mut self, id: NodeId, x: f32, y: f32) {
        self.scroll_offsets.insert(id, (x, y));
        self.mutation_version += 1;
    }

    /// E225-M2: the user, or a script from where it was, scrolled `id` (the root element: the
    /// window) by this much. On each axis the last way is kept (`scroll-state(scrolled)`).
    pub fn scrolled_by(&mut self, id: NodeId, x: f32, y: f32) {
        let was = self.scroll_direction(id);
        let way = |by: f32, was: f32| if by == 0.0 { was } else { by.signum() };
        let now = (way(x, was.0), way(y, was.1));
        if now != was {
            self.scroll_directions.insert(id, now);
            self.mutation_version += 1;
        }
    }

    /// E226-M2: where the scroll container `id` (the root element: the window) came to rest.
    pub fn snapped(&self, id: NodeId) -> Option<&Snapped> {
        self.snapped.get(&id)
    }

    /// (Nothing that is shown depends on it, so the document stays the same version.)
    pub fn set_snapped(&mut self, id: NodeId, to: Option<Snapped>) {
        match to {
            Some(to) => self.snapped.insert(id, to),
            None => self.snapped.remove(&id),
        };
    }

    /// It is on its way from `at`, where it was at rest, until `set_snapped`.
    pub fn leave_snapped(&mut self, id: NodeId, at: (f32, f32)) {
        self.snapped.entry(id).or_insert(Snapped { at, ..Snapped::default() }).moving = true;
    }

    /// Which way `id` was scrolled last: -1, 0 (not yet) or 1 on each axis.
    pub fn scroll_direction(&self, id: NodeId) -> (f32, f32) {
        self.scroll_directions.get(&id).copied().unwrap_or_default()
    }

    fn push(&mut self, kind: NodeKind) -> NodeId {
        self.mutation_version += 1;
        let id = NodeId(self.nodes.len() as u32);
        self.nodes.push(Node {
            kind,
            parent: None,
            first_child: None,
            last_child: None,
            prev_sibling: None,
            next_sibling: None,
        });
        id
    }

    // --- node creation (returns a detached node owned by the arena) ---

    pub fn create_element(&mut self, name: &str) -> NodeId {
        self.push(NodeKind::Element(Element {
            name: name.to_ascii_lowercase(),
            attrs: Vec::new(),
            state: None,
        }))
    }

    /// Create an element with the name stored VERBATIM (no lowercasing). Used
    /// for SVG foreign content where tag/attr case is significant (`viewBox`).
    pub fn create_element_ns(&mut self, name: &str) -> NodeId {
        self.push(NodeKind::Element(Element {
            name: name.to_string(),
            attrs: Vec::new(),
            state: None,
        }))
    }

    /// E136-M3: the namespace name of element `id` ("" for none): as set, else
    /// by the tree: SVG / MathML in an `<svg>` / `<math>` outside of a
    /// `<foreignObject>`, else XHTML.
    pub fn namespace(&self, id: NodeId) -> &str {
        if let Some(ns) = self.namespaces.get(&id) {
            return ns;
        }
        let mut cur = Some(id);
        while let Some(n) = cur {
            match self.tag_name(n) {
                Some("svg") => return "http://www.w3.org/2000/svg",
                Some("math") => return "http://www.w3.org/1998/Math/MathML",
                Some(t) if t.eq_ignore_ascii_case("foreignobject") && n != id => break,
                _ => {}
            }
            cur = self.parent(n);
        }
        "http://www.w3.org/1999/xhtml"
    }

    /// E157-M3: whether the namespace of element `id` was said, not told by the tree.
    pub fn has_own_namespace(&self, id: NodeId) -> bool {
        self.namespaces.contains_key(&id)
    }

    /// E136-M3: say what namespace element `id` is in.
    pub fn set_namespace(&mut self, id: NodeId, ns: &str) {
        self.namespaces.insert(id, ns.to_string());
    }

    pub fn create_text(&mut self, data: &str) -> NodeId {
        self.push(NodeKind::Text(data.to_string()))
    }

    pub fn create_comment(&mut self, data: &str) -> NodeId {
        self.push(NodeKind::Comment(data.to_string()))
    }

    /// E110-M1: a processing instruction node.
    pub fn create_processing_instruction(&mut self, target: &str, data: &str) -> NodeId {
        self.push(NodeKind::ProcessingInstruction(target.to_string(), data.to_string()))
    }

    pub fn create_doctype(&mut self, name: &str) -> NodeId {
        self.push(NodeKind::Doctype(Doctype {
            name: name.to_ascii_lowercase(),
            public_id: String::new(),
            system_id: String::new(),
        }))
    }

    /// E63-M2: create a detached `DocumentFragment` node.
    pub fn create_document_fragment(&mut self) -> NodeId {
        self.push(NodeKind::DocumentFragment)
    }

    /// E63-M2: whether `id` is a `DocumentFragment`.
    pub fn is_document_fragment(&self, id: NodeId) -> bool {
        matches!(self.kind(id), NodeKind::DocumentFragment)
    }

    // --- tree mutation ---

    /// Append `child` as the last child of `parent`. If `child` is already in
    /// the tree it is detached from its old parent first (a move / re-parent).
    pub fn append_child(&mut self, parent: NodeId, child: NodeId) {
        self.mutation_version += 1;
        self.detach(child);
        self.relist(parent);
        self.note_renamed(child, true);
        let last = self.node(parent).last_child;
        self.note(|_| Some(Change::Inserted { parent, node: child, prev: last, next: None }));
        self.node_mut(child).parent = Some(parent);
        match last {
            Some(prev) => {
                self.node_mut(prev).next_sibling = Some(child);
                self.node_mut(child).prev_sibling = Some(prev);
            }
            None => {
                self.node_mut(parent).first_child = Some(child);
            }
        }
        self.node_mut(parent).last_child = Some(child);
        self.select_inserted(child); // E114-M2
    }

    /// Unlink `id` from its current parent, fixing sibling/parent links. A
    /// no-op if `id` is already detached (has no parent). Keeps every
    /// parent/first_child/last_child/prev/next link mutually consistent.
    pub fn detach(&mut self, id: NodeId) {
        self.mutation_version += 1;
        let (parent, prev, next) = {
            let n = self.node(id);
            (n.parent, n.prev_sibling, n.next_sibling)
        };
        let Some(parent) = parent else { return };
        // E232-M2: HTML's focus fixup: also of one that is put somewhere else at once.
        let focus = self.interaction.focus.filter(|_| !self.moving);
        if focus.is_some_and(|f| std::iter::successors(Some(f), |&n| self.parent(n)).any(|n| n == id)) {
            self.interaction.focus = None;
            self.focus_lost = true;
        }
        if !self.popover_open.is_empty() && !self.moving {
            // E154-M4: a popover that is taken out closes, without events.
            let mut open = std::mem::take(&mut self.popover_open);
            open.retain(|&p| !std::iter::successors(Some(p), |&n| self.parent(n)).any(|n| n == id));
            self.popover_open = open;
        }
        self.points_before_remove(parent, id);
        if !self.walks.is_empty() {
            self.walks_before_remove(parent, id);
        }
        self.relist(parent);
        self.note(|_| Some(Change::Detached { parent, node: id, prev, next })); // E109-M2
        match prev {
            Some(p) => self.node_mut(p).next_sibling = next,
            None => self.node_mut(parent).first_child = next,
        }
        match next {
            Some(nx) => self.node_mut(nx).prev_sibling = prev,
            None => self.node_mut(parent).last_child = prev,
        }
        let n = self.node_mut(id);
        n.parent = None;
        n.prev_sibling = None;
        n.next_sibling = None;
        self.select_removed(parent, id); // E114-M2
    }

    /// E232-M2: whether the focus went with a node that was taken out, since the last call.
    pub fn take_focus_lost(&mut self) -> bool {
        std::mem::take(&mut self.focus_lost)
    }

    /// The element a URL fragment targets: the first with that `id`, else the
    /// first `<a name>` (E77-M1).
    pub fn fragment_target(&self, fragment: &str) -> Option<NodeId> {
        if fragment.is_empty() {
            return None;
        }
        let all = || (0..self.node_count()).map(NodeId::from_index);
        all()
            .find(|&n| self.get_attribute(n, "id") == Some(fragment))
            .or_else(|| {
                all().find(|&n| {
                    self.tag_name(n) == Some("a") && self.get_attribute(n, "name") == Some(fragment)
                })
            })
    }

    /// E232-M2: `insert_before` for a node that keeps its state (DOM "move").
    pub fn move_before(&mut self, parent: NodeId, child: NodeId, reference: Option<NodeId>) {
        self.moving = true;
        let _ = self.insert_before(parent, child, reference);
        self.moving = false;
    }

    /// Remove `child` iff it is currently a child of `parent`. `Ok(child)` on
    /// success; `Err(())` if `child`'s parent is not `parent` (the JS layer
    /// maps this to a thrown NotFoundError). The unit error is the deliberate
    /// "not a child" signal — a custom error type is overkill for this binding.
    #[allow(clippy::result_unit_err)]
    pub fn remove_child(&mut self, parent: NodeId, child: NodeId) -> Result<NodeId, ()> {
        self.mutation_version += 1;
        if self.node(child).parent != Some(parent) {
            return Err(());
        }
        self.detach(child);
        Ok(child)
    }

    /// Insert `child` immediately before `reference` (a child of `parent`). A
    /// `None` reference appends. `child` is detached from any old parent first.
    /// `Err(())` if `reference` is `Some` but not a child of `parent` (the JS
    /// layer throws on it; the unit error is a deliberate signal).
    #[allow(clippy::result_unit_err)]
    pub fn insert_before(
        &mut self,
        parent: NodeId,
        child: NodeId,
        reference: Option<NodeId>,
    ) -> Result<(), ()> {
        self.mutation_version += 1;
        match reference {
            None => {
                self.append_child(parent, child);
                Ok(())
            }
            Some(r) => {
                if self.node(r).parent != Some(parent) {
                    return Err(());
                }
                // Before itself: it stays put (spec: the reference becomes its
                // next sibling). Linking it to itself would loop the sibling list.
                if r == child {
                    return Ok(());
                }
                self.detach(child);
                self.relist(parent);
                self.note_renamed(child, true);
                let prev = self.node(r).prev_sibling;
                self.note(|_| Some(Change::Inserted { parent, node: child, prev, next: Some(r) }));
                {
                    let n = self.node_mut(child);
                    n.parent = Some(parent);
                    n.next_sibling = Some(r);
                    n.prev_sibling = prev;
                }
                self.node_mut(r).prev_sibling = Some(child);
                match prev {
                    Some(p) => self.node_mut(p).next_sibling = Some(child),
                    None => self.node_mut(parent).first_child = Some(child),
                }
                self.points_after_insert(parent, child);
                self.select_inserted(child); // E114-M2
                Ok(())
            }
        }
    }

    // --- access ---

    pub fn node(&self, id: NodeId) -> &Node {
        &self.nodes[id.0 as usize]
    }

    pub fn node_mut(&mut self, id: NodeId) -> &mut Node {
        // E139-M10
        if self.written.1.len() > self.nodes.len().max(1024) {
            self.written = (list_number(), Vec::new());
        }
        self.written.1.push(id);
        &mut self.nodes[id.0 as usize]
    }

    pub fn kind(&self, id: NodeId) -> &NodeKind {
        &self.node(id).kind
    }

    pub fn parent(&self, id: NodeId) -> Option<NodeId> {
        self.node(id).parent
    }

    pub fn first_child(&self, id: NodeId) -> Option<NodeId> {
        self.node(id).first_child
    }

    pub fn next_sibling(&self, id: NodeId) -> Option<NodeId> {
        self.node(id).next_sibling
    }

    pub fn last_child(&self, id: NodeId) -> Option<NodeId> {
        self.node(id).last_child
    }

    pub fn prev_sibling(&self, id: NodeId) -> Option<NodeId> {
        self.node(id).prev_sibling
    }

    /// Collect children in order (convenience; allocates).
    pub fn children(&self, id: NodeId) -> Vec<NodeId> {
        let mut out = Vec::new();
        let mut cur = self.first_child(id);
        while let Some(c) = cur {
            out.push(c);
            cur = self.next_sibling(c);
        }
        out
    }

    // --- element helpers ---

    /// Tag name if `id` is an element, else `None`.
    pub fn tag_name(&self, id: NodeId) -> Option<&str> {
        match self.kind(id) {
            NodeKind::Element(e) => Some(&e.name),
            _ => None,
        }
    }

    /// First attribute value with this (already-lowercased) name.
    pub fn get_attribute(&self, id: NodeId, name: &str) -> Option<&str> {
        match self.kind(id) {
            NodeKind::Element(e) => e
                .attrs
                .iter()
                .find(|a| a.name == name)
                .map(|a| a.value.as_str()),
            _ => None,
        }
    }

    /// All attribute names (lowercased) on an element, in document order.
    /// Empty if `id` is not an element. Read-only: does not bump the mutation version.
    pub fn attribute_names(&self, id: NodeId) -> Vec<String> {
        match self.kind(id) {
            NodeKind::Element(e) => e.attrs.iter().map(|a| a.name.clone()).collect(),
            _ => Vec::new(),
        }
    }

    /// Set (or replace the first) attribute `name` (lowercased) on an element.
    /// A no-op if `id` is not an element.
    pub fn set_attribute(&mut self, id: NodeId, name: &str, value: &str) {
        self.mutation_version += 1;
        let name = name.to_ascii_lowercase();
        self.note_attr(id, &name); // E109-M2
        if name == "type" {
            self.input_type_changing(id, Some(value)); // E114-M3
        }
        if let NodeKind::Element(e) = &mut self.node_mut(id).kind {
            match e.attrs.iter_mut().find(|a| a.name == name) {
                Some(a) => a.value = value.to_string(),
                None => e.attrs.push(Attr {
                    name: name.clone(),
                    value: value.to_string(),
                }),
            }
        }
        self.select_attribute_changed(id, &name); // E114-M2
    }

    /// Remove every attribute named `name`. Returns whether any existed.
    pub fn remove_attribute(&mut self, id: NodeId, name: &str) -> bool {
        self.mutation_version += 1;
        let name = name.to_ascii_lowercase();
        self.note_attr(id, &name); // E109-M2
        if name == "type" {
            self.input_type_changing(id, None); // E114-M3
        }
        if let NodeKind::Element(e) = &mut self.node_mut(id).kind {
            let before = e.attrs.len();
            e.attrs.retain(|a| a.name != name);
            let removed = e.attrs.len() != before;
            if removed {
                self.select_attribute_changed(id, &name); // E114-M2
            }
            return removed;
        }
        false
    }

    /// E107-M4: set (or replace the first) attribute with exactly `name` (case
    /// kept, for `setAttributeNS` / non-HTML elements). No-op on non-elements.
    pub fn set_attribute_raw(&mut self, id: NodeId, name: &str, value: &str) {
        self.mutation_version += 1;
        self.note_attr(id, name); // E109-M2
        if name == "type" {
            self.input_type_changing(id, Some(value)); // E114-M3
        }
        if let NodeKind::Element(e) = &mut self.node_mut(id).kind {
            match e.attrs.iter_mut().find(|a| a.name == name) {
                Some(a) => a.value = value.to_string(),
                None => e.attrs.push(Attr {
                    name: name.to_string(),
                    value: value.to_string(),
                }),
            }
        }
        self.select_attribute_changed(id, name); // E114-M2
    }

    /// E107-M4: remove the attribute with exactly `name` (case kept).
    pub fn remove_attribute_raw(&mut self, id: NodeId, name: &str) -> bool {
        self.mutation_version += 1;
        self.note_attr(id, name); // E109-M2
        if let NodeKind::Element(e) = &mut self.node_mut(id).kind {
            let before = e.attrs.len();
            e.attrs.retain(|a| a.name != name);
            let removed = e.attrs.len() != before;
            if removed {
                self.select_attribute_changed(id, name); // E114-M2
            }
            return removed;
        }
        false
    }

    /// E107-M4: replace a text / comment node's data (`CharacterData.data`).
    pub fn set_character_data(&mut self, id: NodeId, data: &str) {
        self.write_data(id, data.to_string(), |_| 0);
    }

    /// E223-M1: DOM §4.10 "replace data": `with` is there for `count` UTF-16 units at `offset`.
    pub fn replace_data(&mut self, id: NodeId, offset: u32, count: u32, with: &[u16]) {
        let (NodeKind::Text(t) | NodeKind::Comment(t) | NodeKind::ProcessingInstruction(_, t)) = self.kind(id) else { return };
        let mut units: Vec<u16> = t.encode_utf16().collect();
        let from = (offset as usize).min(units.len());
        let to = from + (count as usize).min(units.len() - from);
        units.splice(from..to, with.iter().copied());
        let (from, to, added) = (from as u32, to as u32, with.len() as u32);
        self.write_data(id, String::from_utf16_lossy(&units), |at| match at {
            _ if at <= from => at,
            _ if at <= to => from,
            _ => at - (to - from) + added,
        });
    }

    /// The data of `id`; the points in it are where `to` says.
    fn write_data(&mut self, id: NodeId, data: String, to: impl Fn(u32) -> u32) {
        if self.any_point(|p| p.node == id) {
            self.move_points(|p| if p.node == id { Position { offset: to(p.offset), ..p } } else { p });
        }
        self.mutation_version += 1;
        self.note(|d| match &d.node(id).kind {
            NodeKind::Text(t) | NodeKind::Comment(t) | NodeKind::ProcessingInstruction(_, t) => {
                Some(Change::Data(id, t.clone())) // E109-M2
            }
            _ => None,
        });
        if let NodeKind::Text(t) | NodeKind::Comment(t) | NodeKind::ProcessingInstruction(_, t) =
            &mut self.node_mut(id).kind
        {
            *t = data;
        }
    }

    // --- E20-M1: canvas 2D op recording ---

    /// Reset (or create) the op list for a canvas. Called on the first
    /// `getContext("2d")` and whenever `width`/`height` is set (per spec, a
    /// dimension change clears the bitmap). Does NOT bump `mutation_version`.
    pub fn canvas_reset(&mut self, id: NodeId) {
        let ops = self.canvas_ops.entry(id).or_default();
        let opaque = ops.first() == Some(&CanvasOp::Opaque); // E235-M2
        ops.truncate(opaque as usize);
        self.canvas_tainted.remove(&id); // E143-M10
        self.canvas_weight.remove(&id);
    }

    /// E143-M10: canvas `id` got pixels scripts may not read (its "origin-clean
    /// flag" is false, HTML §4.12.5). E149-M6: what was made of it before is not
    /// changed by that.
    pub fn canvas_taint(&mut self, id: NodeId) {
        self.canvas_tainted.insert(id);
    }

    /// E143-M10: whether scripts may not read canvas `id`.
    pub fn canvas_tainted(&self, id: NodeId) -> bool {
        self.canvas_tainted.contains(&id)
    }

    /// Append one recorded drawing op for a canvas. Does NOT bump
    /// `mutation_version` (op append is neither structural nor an attr change).
    pub fn canvas_push(&mut self, id: NodeId, op: CanvasOp) {
        *self.canvas_weight.entry(id).or_default() += canvas::weight(&op);
        self.canvas_ops.entry(id).or_default().push(op);
    }

    /// Recorded ops for a canvas, or `None` if `getContext` was never called.
    pub fn canvas_ops(&self, id: NodeId) -> Option<&[CanvasOp]> {
        self.canvas_ops.get(&id).map(|v| v.as_slice())
    }

    // --- E33-M1: shadow DOM attach + composed-tree side map ---

    /// Attach a shadow root to `host` and return its NodeId. Per spec a host has
    /// at most one shadow root: a second call returns the existing one. The root
    /// is a real arena node whose `parent` is the host (so upward traversal
    /// works) but it is kept OUT of the host's `first_child` chain.
    pub fn attach_shadow(&mut self, host: NodeId, mode: ShadowMode) -> NodeId {
        if let Some(&existing) = self.shadow_roots.get(&host) {
            return existing;
        }
        let sr = self.push(NodeKind::ShadowRoot(mode));
        self.node_mut(sr).parent = Some(host);
        self.shadow_roots.insert(host, sr);
        self.shadow_version += 1;
        self.mutation_version += 1;
        sr
    }

    /// E231-M3: `added` came into the tree: the first sheet there with a title names the
    /// preferred set, after those that were there.
    pub fn prefer_sheet(&mut self, added: &[NodeId]) {
        if self.cssom.preferred.is_some() {
            return;
        }
        let titled = |d: &Document, n: NodeId| {
            matches!(d.tag_name(n), Some("style" | "link")) && d.get_attribute(n, "title").is_some_and(|t| !t.is_empty())
        };
        let below = |d: &Document, root: NodeId, skip: &[NodeId]| {
            let (mut stack, mut found) = (vec![root], Vec::new());
            while let Some(n) = stack.pop() {
                found.extend(titled(d, n).then_some(n));
                stack.extend(d.children(n).into_iter().rev().filter(|c| !skip.contains(c)));
            }
            found
        };
        let new: Vec<_> = added.iter().flat_map(|&n| below(self, n, &[])).collect();
        if new.is_empty() {
            return;
        }
        let mut preferred = None;
        for n in below(self, self.root(), added).into_iter().chain(new) {
            let sheet = self.tag_name(n) == Some("style")
                || self.get_attribute(n, "rel").is_some_and(|r| r.split_ascii_whitespace().any(|r| r.eq_ignore_ascii_case("stylesheet")));
            if sheet {
                self.sheet_applies(n, &mut preferred);
            }
        }
        self.cssom.preferred = preferred;
    }

    /// E231-M3: whether the sheet of `n`, a `<style>` or a `<link>`, applies: not if it is
    /// disabled, or has a title and is not of the preferred set, which the first one with a
    /// title names (CSSOM 1 §6.2). `preferred`: the name so far, in document order.
    pub fn sheet_applies(&self, n: NodeId, preferred: &mut Option<String>) -> bool {
        let link = self.tag_name(n) == Some("link");
        if link && self.get_attribute(n, "disabled").is_some() {
            return false;
        }
        let rel = self.get_attribute(n, "rel").unwrap_or_default();
        let alternate = link && rel.split_ascii_whitespace().any(|r| r.eq_ignore_ascii_case("alternate"));
        let title = self.get_attribute(n, "title").filter(|t| !t.is_empty());
        let of_set = match title {
            _ if alternate => false,
            Some(_) if self.enclosing_shadow_root(n).is_some() => true,
            Some(title) => {
                let named = self.cssom.preferred.as_deref();
                named.unwrap_or_else(|| preferred.get_or_insert_with(|| title.to_string())) == title
            }
            None => true,
        };
        !self.cssom.disabled.contains(&n) && (of_set || self.cssom.enabled.contains(&n))
    }

    /// E230-M2: the files of the sheet of `n`, a `<link>` in a shadow tree or a `<style>`
    /// there that is not its text alone: the loader put them in. An importer is before what
    /// it imports.
    pub fn shadow_sheet(&self, n: NodeId) -> Option<std::rc::Rc<[SheetFile]>> {
        self.shadow_sheets.borrow().get(&n).cloned()
    }

    pub fn set_shadow_sheets(&self, sheets: std::collections::HashMap<NodeId, std::rc::Rc<[SheetFile]>>) {
        self.shadow_sheets.replace(sheets);
    }

    /// E230-M1: see [`ShadowFlags`].
    pub fn shadow_flags(&self, shadow_root: NodeId) -> ShadowFlags {
        self.shadow_flags.get(&shadow_root).copied().unwrap_or_default()
    }

    pub fn set_shadow_flags(&mut self, shadow_root: NodeId, flags: ShadowFlags) {
        self.shadow_flags.insert(shadow_root, flags);
    }

    /// E230-M1: give `host` a shadow root made as `root` of `src` was (`None`: of this
    /// document), without its nodes.
    pub fn attach_shadow_like(&mut self, host: NodeId, src: Option<&Document>, root: NodeId) -> NodeId {
        let from = src.unwrap_or(self);
        let mode = from.shadow_mode(root).unwrap_or(ShadowMode::Open);
        let (flags, manual) = (from.shadow_flags(root), from.is_manual_slot_assignment(root));
        let delegates = from.parent(root).is_some_and(|h| from.delegates_focus(h));
        let new = self.attach_shadow(host, mode);
        self.set_shadow_flags(new, flags);
        if manual {
            self.set_manual_slot_assignment(new);
        }
        if delegates {
            self.set_delegates_focus(host);
        }
        new
    }

    /// E154-M5: another number when a shadow root, the style sheets of one or what
    /// `slot.assign()` made is another: what no node tells.
    pub fn shadow_version(&self) -> u64 {
        self.shadow_version
    }

    /// E154-M5: whether `n` is a shadow host, a child of one (which a slot may show), or
    /// in a shadow tree: it does not get its style and its boxes as others do.
    pub fn near_shadow(&self, n: NodeId) -> bool {
        self.has_shadow_trees()
            && (self.shadow_roots.contains_key(&n)
                || self.parent(n).is_some_and(|p| self.shadow_roots.contains_key(&p))
                || self.shadow_mode(n).is_some()
                || self.enclosing_shadow_root(n).is_some())
    }

    /// E155-M1: the parent in the tree that is shown, as `composed_children` has it.
    /// `None`, too, where `n` is not shown: no slot takes it, or a slot shows others.
    pub fn flat_parent(&self, n: NodeId) -> Option<NodeId> {
        let parent = self.parent_shown(n)?;
        if !self.has_shadow_trees() || self.shadow_mode(n).is_some() {
            return Some(parent);
        }
        if self.shadow_mode(parent).is_some() {
            return self.parent(parent);
        }
        if self.shadow_roots.contains_key(&parent) {
            return self.assigned_slot(n);
        }
        let others = self.tag_name(parent) == Some("slot") && !self.slot_assigned_nodes(parent).is_empty();
        (!others).then_some(parent)
    }

    /// E155-M1: whether `n` is in the tree that is shown.
    pub fn is_shown(&self, n: NodeId) -> bool {
        std::iter::successors(Some(n), |&c| self.flat_parent(c)).last() == Some(self.root)
    }

    /// E154-M5: whether `slot.assign()` is in use, of which the nodes do not tell.
    pub fn has_manual_slots(&self) -> bool {
        !self.manual_roots.is_empty()
    }

    /// E154-M5: the parent in the tree that is shown: the host for what is in a shadow
    /// root, the slot for what is in one.
    pub fn composed_parent(&self, n: NodeId) -> Option<NodeId> {
        let parent = self.parent_shown(n)?;
        if !self.has_shadow_trees() {
            return Some(parent);
        }
        if self.shadow_mode(parent).is_some() {
            return self.parent(parent);
        }
        self.assigned_slot(n).or(Some(parent))
    }

    /// E227-M6: the element a popover was opened from.
    pub fn implicit_anchor(&self, n: NodeId) -> Option<NodeId> {
        self.sources.get(&n).copied()
    }

    /// E227-M6: see `implicit_anchor`.
    pub fn set_implicit_anchor(&mut self, n: NodeId, source: Option<NodeId>) {
        match source {
            Some(source) => self.sources.insert(n, source),
            None => self.sources.remove(&n),
        };
    }

    /// The shadow root attached to `host`, if any.
    pub fn shadow_root(&self, host: NodeId) -> Option<NodeId> {
        self.shadow_roots.get(&host).copied()
    }

    /// E33-M3: every host that has a shadow root attached. Order is unspecified.
    pub fn shadow_hosts(&self) -> Vec<NodeId> {
        self.shadow_roots.keys().copied().collect()
    }

    /// E194-M1: make `host` pass the focus on into its shadow tree.
    pub fn set_delegates_focus(&mut self, host: NodeId) {
        self.delegating.insert(host);
    }

    pub fn delegates_focus(&self, host: NodeId) -> bool {
        self.delegating.contains(&host)
    }

    /// E194-M3: whether what has the focus is in the shadow tree of `host`, or in one in it.
    pub fn focus_in_shadow(&self, host: NodeId) -> bool {
        if !self.has_shadow_trees() {
            return false;
        }
        let host_of = |n: &NodeId| self.enclosing_shadow_root(*n).and_then(|r| self.parent(r));
        std::iter::successors(self.interaction.focus, host_of).skip(1).any(|h| h == host)
    }

    /// Whether there is any shadow root.
    pub fn has_shadow_trees(&self) -> bool {
        !self.shadow_roots.is_empty()
    }

    /// E112-M1: make `shadow_root` assign its slots' nodes by `slot.assign()`.
    pub fn set_manual_slot_assignment(&mut self, shadow_root: NodeId) {
        self.manual_roots.insert(shadow_root);
        self.shadow_version += 1;
    }

    /// E112-M3: the content of `<template>` `t` (made empty on first use).
    pub fn template_content(&mut self, t: NodeId) -> NodeId {
        if let Some(&c) = self.template_contents.get(&t) {
            return c;
        }
        let c = self.create_document_fragment();
        self.template_contents.insert(t, c);
        c
    }

    /// E154-M1: the content of `t` if it is a `<template>` whose content was made.
    pub fn template_content_of(&self, t: NodeId) -> Option<NodeId> {
        self.template_contents.get(&t).copied()
    }

    /// E112-M3: what the parser put in each `<template>` becomes its content
    /// (HTML §4.12.3): out of the tree, so selectors and scripts do not see it.
    pub fn move_template_contents(&mut self) {
        let all: Vec<NodeId> = (0..self.nodes.len() as u32).map(NodeId).collect();
        for t in all {
            if self.tag_name(t) == Some("template") && !self.template_contents.contains_key(&t) {
                let c = self.template_content(t);
                for k in self.children(t) {
                    self.append_child(c, k);
                }
            }
        }
    }

    /// E144-M2: whether `n` is the content of a `<template>`.
    pub fn is_template_content(&self, n: NodeId) -> bool {
        self.is_document_fragment(n) && self.template_contents.values().any(|&c| c == n)
    }

    /// The children a serialization writes: a template's are its content's.
    fn serialized_children(&self, id: NodeId) -> Vec<NodeId> {
        match self.template_contents.get(&id) {
            Some(&c) => self.children(c),
            None => self.children(id),
        }
    }

    /// E112-M2: the `<slot>` elements in `host`'s shadow tree, in tree order.
    pub fn shadow_slots(&self, host: NodeId) -> Vec<NodeId> {
        let Some(sr) = self.shadow_root(host) else {
            return Vec::new();
        };
        self.subtree(sr).into_iter().filter(|&n| n != sr && self.tag_name(n) == Some("slot")).collect()
    }

    /// E112-M1: whether `shadow_root` was made with `slotAssignment: "manual"`.
    pub fn is_manual_slot_assignment(&self, shadow_root: NodeId) -> bool {
        self.manual_roots.contains(&shadow_root)
    }

    /// E112-M1: `slot.assign(nodes)`: the nodes leave any other slot.
    pub fn assign_slot(&mut self, slot: NodeId, nodes: &[NodeId]) {
        let mut list: Vec<NodeId> = Vec::new();
        for &n in nodes {
            if !list.contains(&n) {
                list.push(n);
            }
        }
        for v in self.manual_slots.values_mut() {
            v.retain(|n| !list.contains(n));
        }
        self.manual_slots.insert(slot, list);
        self.shadow_version += 1;
        self.mutation_version += 1;
    }

    /// E112-M1: only elements and text nodes are assigned to slots.
    fn is_slottable(&self, id: NodeId) -> bool {
        matches!(self.kind(id), NodeKind::Element(_) | NodeKind::Text(_))
    }

    /// The mode of `id` if it is a shadow root, else `None`.
    pub fn shadow_mode(&self, id: NodeId) -> Option<ShadowMode> {
        match self.kind(id) {
            NodeKind::ShadowRoot(m) => Some(*m),
            _ => None,
        }
    }

    // --- E33-M2: <slot> distribution (composed-tree expansion) ---

    /// E33-M2: nearest ancestor that is a shadow root (walking `parent` up), if
    /// `id` lives inside a shadow tree. A shadow root's parent is its host, so
    /// this stops at the root of the tree `id` is in.
    pub fn enclosing_shadow_root(&self, id: NodeId) -> Option<NodeId> {
        let mut cur = self.parent(id);
        while let Some(p) = cur {
            if self.shadow_mode(p).is_some() {
                return Some(p);
            }
            cur = self.parent(p);
        }
        None
    }

    /// E33-M2: first `<slot>` element (tree order) in `shadow_root`'s subtree
    /// whose `name` attribute (absent → `""`) equals `name`. Recursion is bounded
    /// like the other dom walks ([`MAX_DOM_DEPTH`]).
    fn first_slot_for_name(&self, shadow_root: NodeId, name: &str) -> Option<NodeId> {
        self.first_slot_inner(shadow_root, name, 0)
    }

    fn first_slot_inner(&self, id: NodeId, name: &str, depth: usize) -> Option<NodeId> {
        if depth > MAX_DOM_DEPTH {
            return None;
        }
        for c in self.children(id) {
            if self.tag_name(c) == Some("slot")
                && self.get_attribute(c, "name").unwrap_or("") == name
            {
                return Some(c);
            }
            if let Some(found) = self.first_slot_inner(c, name, depth + 1) {
                return Some(found);
            }
        }
        None
    }

    /// E33-M2: light-DOM children of the host distributed into `slot`. Empty
    /// unless `slot` is a `<slot>` inside a shadow tree AND is the first slot of
    /// its name (per spec, only the first slot of a given name receives nodes).
    pub fn slot_assigned_nodes(&self, slot: NodeId) -> Vec<NodeId> {
        if self.tag_name(slot) != Some("slot") {
            return Vec::new();
        }
        let Some(sr) = self.enclosing_shadow_root(slot) else {
            return Vec::new(); // slot not in a shadow tree → no assignment
        };
        let host = match self.parent(sr) {
            Some(h) => h,
            None => return Vec::new(),
        };
        if self.manual_roots.contains(&sr) {
            let list = self.manual_slots.get(&slot).map(Vec::as_slice).unwrap_or_default();
            return list.iter().copied().filter(|&n| self.parent(n) == Some(host)).collect();
        }
        let sname = self.get_attribute(slot, "name").unwrap_or("");
        // only the FIRST slot of a given name receives nodes (spec)
        if self.first_slot_for_name(sr, sname) != Some(slot) {
            return Vec::new();
        }
        self.children(host)
            .into_iter()
            .filter(|&c| self.is_slottable(c) && self.get_attribute(c, "slot").unwrap_or("") == sname)
            .collect()
    }

    /// E112-M1: `assignedNodes({ flatten: true })` (DOM "find flattened
    /// slottables"): a slot's assigned nodes, else its slottable children
    /// (fallback), with each slot among them replaced by its own.
    pub fn slot_flattened_nodes(&self, slot: NodeId) -> Vec<NodeId> {
        if self.enclosing_shadow_root(slot).is_none() {
            return Vec::new();
        }
        let mut list = self.slot_assigned_nodes(slot);
        if list.is_empty() {
            list = self.children(slot).into_iter().filter(|&c| self.is_slottable(c)).collect();
        }
        let mut out = Vec::new();
        for n in list {
            if self.tag_name(n) == Some("slot") && self.enclosing_shadow_root(n).is_some() {
                out.extend(self.slot_flattened_nodes(n));
            } else {
                out.push(n);
            }
        }
        out
    }

    /// E33-M2: the `<slot>` a light-DOM `node` is distributed into, if any
    /// (`node.assignedSlot`). `None` if `node`'s parent has no shadow root or no
    /// matching slot.
    pub fn assigned_slot(&self, node: NodeId) -> Option<NodeId> {
        let host = self.parent(node)?;
        let sr = self.shadow_root(host)?;
        if !self.is_slottable(node) {
            return None;
        }
        if self.manual_roots.contains(&sr) {
            let (&slot, _) = self.manual_slots.iter().find(|(_, v)| v.contains(&node))?;
            return (self.enclosing_shadow_root(slot) == Some(sr)).then_some(slot);
        }
        let nslot = self.get_attribute(node, "slot").unwrap_or("");
        self.first_slot_for_name(sr, nslot)
    }

    /// E33-M2: the children the cascade/layout walk should descend into for `id`.
    /// Subsumes the M1 shadow-root redirection and adds `<slot>` expansion:
    /// a `<slot>` expands to its assigned light children (or its own fallback
    /// children when nothing is assigned); a shadow host expands to its shadow
    /// tree; any other node returns plain `children(id)` (byte-identical default).
    pub fn composed_children(&self, id: NodeId) -> Vec<NodeId> {
        // E234-M2
        if let Some(root) = self.transition().and_then(|t| t.root).filter(|_| self.document_element() == Some(id)) {
            let mut all = self.own_composed_children(id);
            all.push(root);
            return all;
        }
        self.own_composed_children(id)
    }

    fn own_composed_children(&self, id: NodeId) -> Vec<NodeId> {
        if self.tag_name(id) == Some("slot") {
            let assigned = self.slot_assigned_nodes(id);
            if !assigned.is_empty() {
                return assigned;
            }
            return self.children(id); // fallback content (empty slot)
        }
        if let Some(sr) = self.shadow_root(id) {
            return self.children(sr);
        }
        self.children(id)
    }

    // --- E7-M1: element-only sibling / index / structural helpers ---

    /// E108-M7: the form a control belongs to (HTML §4.10.17.3): the one its
    /// `form` attribute names, else the nearest around it. The parser leaves a
    /// `<form>` right in a table empty: what comes after it there is its own.
    pub fn form_owner(&self, control: NodeId) -> Option<NodeId> {
        let is_form = |n: &NodeId| self.tag_name(*n) == Some("form");
        let up = || self.tree_up(control);
        if let Some(id) = self.get_attribute(control, "form") {
            let top = up().last()?;
            return self.subtree(top).into_iter().find(|&n| self.get_attribute(n, "id") == Some(id)).filter(is_form);
        }
        up().find_map(|n| {
            let parent = self.parent(n).filter(|p| {
                matches!(self.tag_name(*p), Some("table" | "tbody" | "thead" | "tfoot" | "tr"))
            });
            let before = parent.and_then(|_| {
                let before = std::iter::successors(self.prev_sibling(n), |&n| self.prev_sibling(n));
                before.filter(is_form).find(|f| self.first_child(*f).is_none())
            });
            before.or(Some(n).filter(is_form))
        })
    }

    /// E108-M7: the controls that belong to `form`, in tree order.
    pub fn form_controls(&self, form: NodeId) -> Vec<NodeId> {
        let top = self.tree_up(form).last().unwrap_or(form);
        let control = |n: &NodeId| matches!(self.tag_name(*n), Some("input" | "select" | "textarea" | "button"));
        let mut all = self.subtree(top);
        all.retain(|n| (control(n) || self.is_form_custom(*n)) && self.form_owner(*n) == Some(form));
        all
    }

    /// E230-M3: `n` and what it is in, up to the root of its tree, which may be a shadow root.
    fn tree_up(&self, n: NodeId) -> impl Iterator<Item = NodeId> + '_ {
        std::iter::successors(Some(n), |&n| self.parent(n).filter(|_| self.shadow_mode(n).is_none()))
    }

    /// `top` and what is in it, in tree order.
    fn subtree(&self, top: NodeId) -> Vec<NodeId> {
        let (mut out, mut stack) = (Vec::new(), vec![top]);
        while let Some(n) = stack.pop() {
            out.push(n);
            let from = stack.len();
            stack.extend(self.children(n));
            stack[from..].reverse();
        }
        out
    }

    /// Nearest previous sibling that is an Element (skips text/comment).
    pub fn prev_element_sibling(&self, id: NodeId) -> Option<NodeId> {
        let mut cur = self.prev_sibling(id);
        while let Some(s) = cur {
            if self.tag_name(s).is_some() {
                return Some(s);
            }
            cur = self.prev_sibling(s);
        }
        None
    }

    /// Nearest following sibling that is an Element (skips text/comment).
    pub fn next_element_sibling(&self, id: NodeId) -> Option<NodeId> {
        let mut cur = self.next_sibling(id);
        while let Some(s) = cur {
            if self.tag_name(s).is_some() {
                return Some(s);
            }
            cur = self.next_sibling(s);
        }
        None
    }

    /// E146-M5: `id` and the siblings before it (or, with `end`, after it) that are
    /// `alike`. In a long list the last answer is kept: a cascade asks for one
    /// element after the other, and must not count from the first each time.
    fn count_siblings(&self, id: NodeId, end: bool, of_type: bool) -> u32 {
        const SHORT: usize = 16;
        let alike = |n: &NodeId| !of_type || self.tag_name(*n) == self.tag_name(id);
        let prev = |&n: &NodeId| self.prev_element_sibling(n);
        let next = |&n: &NodeId| self.next_element_sibling(n);
        let count = |most: usize| match end {
            true => std::iter::successors(next(&id), next).filter(alike).take(most).count(),
            false => std::iter::successors(prev(&id), prev).filter(alike).take(most).count(),
        };
        let near = count(SHORT);
        if near < SHORT {
            return near as u32 + 1;
        }
        let tag = self.tag_name(id).filter(|_| of_type).unwrap_or_default();
        let tag = tag.bytes().fold(0u32, |h, b| h.wrapping_mul(31).wrapping_add(b.into()));
        let key = (self.parent(id), end, of_type, tag);
        let mut kept = self.counted.borrow_mut();
        if kept.0 != self.mutation_version {
            *kept = (self.mutation_version, Default::default());
        }
        let known = kept.1.get(&key).and_then(|&(last, count)| {
            let mut back = std::iter::once(id).chain(std::iter::successors(prev(&id), prev));
            let on = back.by_ref().filter(alike).position(|n| n == last)? as u32;
            Some(if end { count - on } else { count + on })
        });
        let n = known.unwrap_or_else(|| count(usize::MAX) as u32 + 1);
        kept.1.insert(key, (id, n));
        n
    }

    /// 1-based index of `id` among its element siblings (text/comment ignored).
    /// Returns 1 for a first/only element child. (Caller guarantees `id` is an
    /// Element.)
    pub fn element_index(&self, id: NodeId) -> u32 {
        self.count_siblings(id, false, false)
    }

    /// 1-based index counting from the end (for `:last-child`/symmetry).
    pub fn element_index_from_end(&self, id: NodeId) -> u32 {
        self.count_siblings(id, true, false)
    }

    /// 1-based index of `id` among its same-tag element siblings (for
    /// `:nth-of-type`). (Caller guarantees `id` is an Element.)
    pub fn element_type_index(&self, id: NodeId) -> u32 {
        self.count_siblings(id, false, true)
    }

    /// 1-based index of `id` among its same-tag siblings, counting from the end
    /// (for `:nth-last-of-type`/`:last-of-type`). (Caller guarantees Element.)
    pub fn element_type_index_from_end(&self, id: NodeId) -> u32 {
        self.count_siblings(id, true, true)
    }

    /// `:empty` — `id` has no element children and no text in it, not even
    /// white space. Comments are ignored. (Caller guarantees `id`
    /// is an Element.)
    pub fn is_empty_element(&self, id: NodeId) -> bool {
        for c in self.children(id) {
            match self.kind(c) {
                NodeKind::Element(_) => return false,
                NodeKind::Text(t) if !t.is_empty() => return false,
                _ => {}
            }
        }
        true
    }

    /// `:root` — `id` is an Element whose parent is the Document node (i.e. the
    /// document element).
    pub fn is_root_element(&self, id: NodeId) -> bool {
        self.tag_name(id).is_some()
            && matches!(
                self.parent(id).map(|p| self.kind(p)),
                Some(NodeKind::Document)
            )
    }

    /// If `parent`'s last child is a `Text` node, push `s` onto it and return
    /// `true`; otherwise return `false` (caller then creates a new Text node).
    /// Text-coalescing helper for the tree builder.
    pub fn append_text(&mut self, parent: NodeId, s: &str) -> bool {
        self.mutation_version += 1;
        if let Some(last) = self.node(parent).last_child {
            if let NodeKind::Text(t) = &mut self.node_mut(last).kind {
                t.push_str(s);
                return true;
            }
        }
        false
    }

    // --- E8-M1: HTML serialization + subtree copy ---

    /// Serialize the CHILDREN of `id` to an HTML string (`innerHTML` read).
    pub fn inner_html(&self, id: NodeId) -> String {
        self.html_with_shadows(id, &|_| false)
    }

    /// E230-M1: `inner_html` with the shadow roots that `shown` names (`getHTML()`).
    pub fn html_with_shadows(&self, id: NodeId, shown: &dyn Fn(NodeId) -> bool) -> String {
        let mut out = String::new();
        self.serialize_shadow_into(id, 0, shown, &mut out);
        for c in self.serialized_children(id) {
            self.serialize_html_into(c, 0, shown, &mut out);
        }
        out
    }

    /// The shadow root of `host` as a `<template>`, if `shown` names it.
    fn serialize_shadow_into(&self, host: NodeId, depth: usize, shown: &dyn Fn(NodeId) -> bool, out: &mut String) {
        let Some(root) = self.shadow_root(host).filter(|&r| shown(r)) else { return };
        let flags = self.shadow_flags(root);
        let closed = self.shadow_mode(root) == Some(ShadowMode::Closed);
        out.push_str(if closed { "<template shadowrootmode=\"closed\"" } else { "<template shadowrootmode=\"open\"" });
        for (on, attr) in [
            (self.delegates_focus(host), " shadowrootdelegatesfocus=\"\""),
            (flags.serializable, " shadowrootserializable=\"\""),
            (self.is_manual_slot_assignment(root), " shadowrootslotassignment=\"manual\""),
            (flags.clonable, " shadowrootclonable=\"\""),
        ] {
            out.push_str(if on { attr } else { "" });
        }
        out.push('>');
        for c in self.children(root) {
            self.serialize_html_into(c, depth + 1, shown, out);
        }
        out.push_str("</template>");
    }

    /// Serialize `id` ITSELF (open tag → children → close tag) to an HTML string
    /// (`outerHTML` read). A non-element root falls back to its inner content.
    pub fn outer_html(&self, id: NodeId) -> String {
        let mut out = String::new();
        self.serialize_html_into(id, 0, &|_| false, &mut out);
        out
    }

    /// Whether the text of `id` is read as it is written, without `&lt;`. A
    /// `<noscript>` holds elements where scripts do not run.
    fn holds_raw_text(&self, id: NodeId) -> bool {
        matches!(
            self.tag_name(id),
            Some(
                "script" | "style" | "xmp" | "iframe" | "noembed" | "noframes" | "plaintext"
                    | "noscript"
            )
        )
    }

    /// Recursive serializer. `depth` bounds recursion so pathologically deep
    /// node nesting truncates the subtree instead of overflowing the stack
    /// (see [`MAX_DOM_DEPTH`]).
    fn serialize_html_into(&self, id: NodeId, depth: usize, shown: &dyn Fn(NodeId) -> bool, out: &mut String) {
        if depth > MAX_DOM_DEPTH {
            return;
        }
        match self.kind(id) {
            NodeKind::Element(e) => {
                open_tag(e, out);
                if is_void(&e.name) {
                    return;
                }
                self.serialize_shadow_into(id, depth, shown, out);
                for c in self.serialized_children(id) {
                    self.serialize_html_into(c, depth + 1, shown, out);
                }
                out.push_str("</");
                out.push_str(&e.name);
                out.push('>');
            }
            // E151-M13: (HTML §13.3).
            NodeKind::Text(t) if self.parent(id).is_some_and(|p| self.holds_raw_text(p)) => {
                out.push_str(t)
            }
            NodeKind::Text(t) => escape_text(t, out),
            NodeKind::Comment(c) => {
                out.push_str("<!--");
                out.push_str(c);
                out.push_str("-->");
            }
            NodeKind::ProcessingInstruction(t, d) => {
                out.push_str("<?");
                out.push_str(t);
                out.push(' ');
                out.push_str(d);
                out.push('>');
            }
            NodeKind::Doctype(d) => {
                out.push_str("<!DOCTYPE ");
                out.push_str(&d.name);
                out.push('>');
            }
            NodeKind::Document => {
                for c in self.children(id) {
                    self.serialize_html_into(c, depth + 1, shown, out);
                }
            }
            // E33-M1: a shadow root is not part of the light tree; serializing
            // it (or reaching it via children()) emits nothing.
            NodeKind::ShadowRoot(_) => {}
            // E63-M2: a fragment serializes as just its children (HTML has no
            // tag for it). In practice a fragment is detached and not reached
            // via document serialization.
            NodeKind::DocumentFragment => {
                for c in self.children(id) {
                    self.serialize_html_into(c, depth + 1, shown, out);
                }
            }
        }
    }

    /// Deep-copy the subtree rooted at `src_id` (living in `src`) into `self`,
    /// minting fresh detached nodes. Returns the new root's `NodeId` in `self`.
    /// The new subtree is detached (the caller attaches it).
    pub fn import_subtree(&mut self, src: &Document, src_id: NodeId) -> NodeId {
        self.mutation_version += 1;
        self.import_subtree_inner(src, src_id, 0, true)
    }

    /// E230-M1: `import_subtree` for a clone: of the shadow roots, those that are clonable.
    pub fn import_clone(&mut self, src: &Document, src_id: NodeId) -> NodeId {
        self.mutation_version += 1;
        self.import_subtree_inner(src, src_id, 0, false)
    }

    /// Recursive import. `depth` bounds recursion so a pathologically deep source
    /// subtree is truncated at the cap instead of overflowing the stack
    /// (see [`MAX_DOM_DEPTH`]).
    fn import_subtree_inner(&mut self, src: &Document, src_id: NodeId, depth: usize, moved: bool) -> NodeId {
        let new_id = match src.kind(src_id) {
            NodeKind::Element(e) => {
                let id = self.create_element_ns(&e.name); // E153-M9: SVG's names have capitals
                for a in &e.attrs {
                    self.set_attribute_raw(id, &a.name, &a.value);
                }
                if let Some(state) = forms::cloned_state(src, src_id) {
                    self.update_control_state(id, |s| *s = state); // E114-M1
                }
                if let Some(ns) = src.namespaces.get(&src_id) {
                    self.set_namespace(id, ns); // E157-M3
                }
                id
            }
            NodeKind::Text(t) => self.create_text(t),
            NodeKind::Comment(c) => self.create_comment(c),
            NodeKind::ProcessingInstruction(t, d) => self.push(NodeKind::ProcessingInstruction(t.clone(), d.clone())),
            // E91-M5: keep the identifiers.
            NodeKind::Doctype(d) => self.push(NodeKind::Doctype(d.clone())),
            NodeKind::Document => self.push(NodeKind::Document), // E96-M2: a detached document
            // E33-M1: bare clone (deep shadow-clone of imports is a non-goal).
            NodeKind::ShadowRoot(m) => self.push(NodeKind::ShadowRoot(*m)),
            // E63-M2: clone as an empty fragment; children imported below.
            NodeKind::DocumentFragment => self.create_document_fragment(),
        };
        if depth >= MAX_DOM_DEPTH {
            return new_id; // truncate deeper copying; node itself is kept
        }
        for child in src.children(src_id) {
            let new_child = self.import_subtree_inner(src, child, depth + 1, moved);
            self.append_child(new_id, new_child);
        }
        if let Some(root) = src.shadow_root(src_id).filter(|&r| moved || src.shadow_flags(r).clonable) {
            let new_root = self.attach_shadow_like(new_id, Some(src), root);
            for child in src.children(root) {
                let new_child = self.import_subtree_inner(src, child, depth + 1, moved);
                self.append_child(new_root, new_child);
            }
        }
        // E112-M3: a template brings its content.
        if let Some(&c) = src.template_contents.get(&src_id) {
            let content = self.template_content(new_id);
            for child in src.children(c) {
                let new_child = self.import_subtree_inner(src, child, depth + 1, moved);
                self.append_child(content, new_child);
            }
        }
        new_id
    }

    /// Shallow-copy `id` (tag+attrs, or text/comment data) into a new detached
    /// node with no children. E230-M1: with its shadow tree, if that is clonable.
    pub fn clone_node_shallow(&mut self, id: NodeId) -> NodeId {
        self.clone_with_shadow(id, 0)
    }

    fn clone_with_shadow(&mut self, id: NodeId, depth: usize) -> NodeId {
        let new = self.clone_alone(id);
        let root = self.shadow_root(id).filter(|&r| self.shadow_flags(r).clonable);
        if let Some(root) = root.filter(|_| depth < MAX_DOM_DEPTH) {
            let new_root = self.attach_shadow_like(new, None, root);
            for child in self.children(root) {
                let nc = self.clone_node_deep_inner(child, depth + 1);
                self.append_child(new_root, nc);
            }
        }
        new
    }

    fn clone_alone(&mut self, id: NodeId) -> NodeId {
        self.mutation_version += 1;
        match self.kind(id).clone() {
            NodeKind::Element(e) => {
                let new = self.create_element_ns(&e.name); // E153-M9
                for a in &e.attrs {
                    self.set_attribute_raw(new, &a.name, &a.value);
                }
                if let Some(state) = forms::cloned_state(self, id) {
                    self.update_control_state(new, |s| *s = state); // E114-M1
                }
                if let Some(ns) = self.namespaces.get(&id).cloned() {
                    self.set_namespace(new, &ns); // E157-M3
                }
                new
            }
            NodeKind::Text(t) => self.create_text(&t),
            NodeKind::Comment(c) => self.create_comment(&c),
            NodeKind::ProcessingInstruction(t, d) => self.push(NodeKind::ProcessingInstruction(t, d)),
            // E91-M5: keep the identifiers.
            NodeKind::Doctype(d) => self.push(NodeKind::Doctype(d)),
            // E123-M3: a detached document, as `createDocument()` makes.
            NodeKind::Document => self.push(NodeKind::Document),
            // E33-M1: bare clone (deep shadow-clone is a non-goal).
            NodeKind::ShadowRoot(m) => self.push(NodeKind::ShadowRoot(m)),
            // E63-M2: shallow clone → a fresh empty fragment.
            NodeKind::DocumentFragment => self.create_document_fragment(),
        }
    }

    /// Deep-clone the subtree rooted at `id` into a new detached subtree; returns
    /// its root. The clone has no parent.
    pub fn clone_node_deep(&mut self, id: NodeId) -> NodeId {
        self.mutation_version += 1;
        self.clone_node_deep_inner(id, 0)
    }

    /// Recursive deep-clone. `depth` bounds recursion so a pathologically deep
    /// subtree is truncated at the cap instead of overflowing the stack
    /// (see [`MAX_DOM_DEPTH`]).
    fn clone_node_deep_inner(&mut self, id: NodeId, depth: usize) -> NodeId {
        let new = self.clone_with_shadow(id, depth);
        if depth >= MAX_DOM_DEPTH {
            return new; // truncate deeper copying; node itself is kept
        }
        for child in self.children(id) {
            let nc = self.clone_node_deep_inner(child, depth + 1);
            self.append_child(new, nc);
        }
        // E112-M3: a template's cloning steps copy its content.
        if let Some(&c) = self.template_contents.get(&id) {
            let content = self.template_content(new);
            for child in self.children(c) {
                let nc = self.clone_node_deep_inner(child, depth + 1);
                self.append_child(content, nc);
            }
        }
        new
    }

    /// Serialize the subtree at `id` to an indented S-expr-ish string (for
    /// tests). The whole document is `serialize(self.root())`.
    pub fn serialize(&self, id: NodeId) -> String {
        let mut out = String::new();
        self.serialize_into(id, 0, &mut out);
        out
    }

    fn serialize_into(&self, id: NodeId, depth: usize, out: &mut String) {
        for _ in 0..depth {
            out.push_str("  ");
        }
        match self.kind(id) {
            NodeKind::Document => out.push_str("(document"),
            NodeKind::Doctype(d) => {
                out.push_str("(doctype ");
                out.push_str(&d.name);
            }
            NodeKind::Element(e) => {
                out.push_str("(element ");
                out.push_str(&e.name);
                for a in &e.attrs {
                    out.push(' ');
                    out.push_str(&a.name);
                    out.push_str("=\"");
                    out.push_str(&a.value);
                    out.push('"');
                }
            }
            NodeKind::Text(t) => {
                out.push('"');
                out.push_str(t);
                out.push('"');
                return;
            }
            NodeKind::Comment(c) => {
                out.push_str("(comment \"");
                out.push_str(c);
                out.push_str("\")");
                return;
            }
            NodeKind::ProcessingInstruction(t, d) => {
                out.push_str(&format!("(pi {t} \"{d}\")"));
                return;
            }
            // E33-M1: shadow root — labelled but not reached via children().
            NodeKind::ShadowRoot(_) => out.push_str("(#shadow-root"),
            // E63-M2: a document fragment.
            NodeKind::DocumentFragment => out.push_str("(#document-fragment"),
        }
        let children = self.serialized_children(id);
        for c in children {
            out.push('\n');
            self.serialize_into(c, depth + 1, out);
        }
        out.push(')');
    }
}

/// HTML-escape a text node's content (`&` `<` `>`, no-break space).
fn open_tag(e: &Element, out: &mut String) {
    out.push('<');
    out.push_str(&e.name);
    for a in &e.attrs {
        out.push(' ');
        out.push_str(&a.name);
        out.push_str("=\"");
        escape_attr(&a.value, out);
        out.push('"');
    }
    out.push('>');
}

fn escape_text(s: &str, out: &mut String) {
    for ch in s.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '\u{a0}' => out.push_str("&nbsp;"), // E189
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            _ => out.push(ch),
        }
    }
}

/// HTML-escape an attribute value (`&` `"`, no-break space).
fn escape_attr(s: &str, out: &mut String) {
    for ch in s.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '\u{a0}' => out.push_str("&nbsp;"), // E189
            '"' => out.push_str("&quot;"),
            _ => out.push(ch),
        }
    }
}

/// HTML void elements: serialized as an open tag only (no children, no close tag).
pub fn is_void(name: &str) -> bool {
    matches!(
        name,
        "area"
            | "base"
            | "br"
            | "col"
            | "embed"
            | "hr"
            | "img"
            | "input"
            | "link"
            | "meta"
            | "param"
            | "source"
            | "track"
            | "wbr"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    // E117-M1: the SMIL time runs with the clock, stops while paused and
    // restarts from where it was sought.
    #[test]
    fn the_smil_clock_maps_the_render_clock() {
        let mut d = Document::new();
        assert_eq!(d.smil_time(3.0), 3.0);
        d.set_smil_clock(1.0, 1.0, true);
        d.set_smil_clock(2.0, 5.0, true);
        d.set_smil_clock(4.0, 5.0, false);
        let at = |t| (d.smil_time(t), d.smil_paused(t));
        assert_eq!(
            [at(0.5), at(1.5), at(3.0), at(6.0)],
            [(0.5, false), (1.0, true), (5.0, true), (7.0, false)]
        );
    }

    // E108-M5
    #[test]
    fn disabled_fieldsets_and_inert_outside_a_modal_dialog() {
        let mut doc = Document::new();
        let root = doc.root();
        let el = |doc: &mut Document, parent, tag| {
            let n = doc.create_element(tag);
            doc.append_child(parent, n);
            n
        };
        let set = el(&mut doc, root, "fieldset");
        let legend = el(&mut doc, set, "legend");
        let (kept, off) = (el(&mut doc, legend, "input"), el(&mut doc, set, "input"));
        assert!(!doc.form_disabled(off));
        doc.set_attribute(set, "disabled", "");
        // The first legend's controls stay enabled.
        assert!(doc.form_disabled(off) && !doc.form_disabled(kept));
        let dialog = el(&mut doc, root, "dialog");
        let inside = el(&mut doc, dialog, "button");
        assert!(!doc.is_inert(off));
        doc.set_in_top_layer(dialog, true);
        assert!(doc.is_modal(dialog) && doc.is_inert(off) && !doc.is_inert(inside));
        doc.set_attribute(inside, "inert", "");
        assert!(doc.is_inert(inside));
        doc.set_in_top_layer(dialog, false);
        assert!(!doc.is_inert(off));
    }

    // E103-M1
    #[test]
    fn changed_since_lists_mutated_and_new_nodes() {
        let mut doc = Document::new();
        let (a, b) = (doc.create_element("p"), doc.create_element("p"));
        let t = doc.create_text("x");
        doc.append_child(doc.root(), a);
        doc.append_child(doc.root(), b);
        doc.append_child(a, t);
        let old = doc.clone();
        assert_eq!(doc.changed_since(&old), []);
        // State that is not a node does not count.
        doc.set_scroll_offset(a, 1.0, 2.0);
        assert_eq!(doc.changed_since(&old), []);
        doc.set_attribute(b, "class", "c");
        assert_eq!(doc.changed_since(&old), [b]);
        doc.set_character_data(t, "y");
        assert_eq!(doc.changed_since(&old), [b, t]);
        // A new child: its parent's last-child link, and the node itself.
        let old = doc.clone();
        let n = doc.create_element("i");
        doc.append_child(b, n);
        assert_eq!(doc.changed_since(&old), [b, n]);
        // A removal: the parent and the removed node (its links).
        let old = doc.clone();
        doc.detach(t);
        assert_eq!(doc.changed_since(&old), [a, t]);
    }

    // E103-M2
    #[test]
    fn copy_from_equals_a_clone_and_lists_what_changed() {
        let mut live = Document::new();
        let (a, b) = (live.create_element("p"), live.create_element("p"));
        let t = live.create_text("x");
        live.append_child(live.root(), a);
        live.append_child(live.root(), b);
        live.append_child(a, t);
        let mut copy = live.clone();
        assert!(copy.copy_from(&live).is_empty());
        live.set_attribute(b, "class", "c");
        live.set_character_data(t, "y");
        let n = live.create_element("i");
        live.append_child(b, n);
        live.detach(a);
        live.set_scroll_offset(b, 1.0, 2.0);
        live.set_popover_open(b, true);
        let before = copy.clone();
        let changed = copy.copy_from(&live);
        let ids: Vec<NodeId> = changed.iter().map(|c| c.0).collect();
        assert_eq!(ids, live.changed_since(&before));
        for (id, was) in &changed {
            let old = (id.index() < before.node_count()).then(|| before.node(*id));
            assert_eq!(was.as_ref(), old);
        }
        assert_eq!(copy.nodes, live.nodes);
        assert_eq!(copy.mutation_version(), live.mutation_version());
        assert_eq!(copy.scroll_offset(b), (1.0, 2.0));
        assert!(copy.is_popover_open(b));
        assert_eq!(copy.serialize(copy.root()), live.serialize(live.root()));
    }

    // E139-M10: a node written to again counts again, and a copy somebody wrote
    // to is compared as a whole.
    #[test]
    fn copy_from_follows_what_was_written() {
        let mut live = Document::new();
        let (a, b) = (live.create_element("p"), live.create_element("p"));
        let mut copy = live.clone();
        assert!(copy.copy_from(&live).is_empty());
        for v in ["1", "2", "3"] {
            live.set_attribute(a, "class", v);
            assert_eq!(copy.copy_from(&live).len(), 1);
            assert_eq!(copy.nodes, live.nodes);
        }
        copy.set_attribute(b, "class", "own");
        live.set_attribute(a, "class", "4");
        assert_eq!(copy.copy_from(&live).len(), 2);
        assert_eq!(copy.nodes, live.nodes);
        for _ in 0..3000 {
            live.set_attribute(b, "id", "x"); // the list begins anew
        }
        copy.copy_from(&live);
        assert_eq!(copy.nodes, live.nodes);
    }

    // E101-M1
    #[test]
    fn selected_text_spans_nodes_in_either_direction() {
        let mut doc = Document::new();
        let (p, b) = (doc.create_element("p"), doc.create_element("b"));
        let (t1, t2, t3) = (doc.create_text("he😀llo "), doc.create_text("big"), doc.create_text(" world"));
        doc.append_child(doc.root(), p);
        doc.append_child(p, t1);
        doc.append_child(p, b);
        doc.append_child(b, t2);
        doc.append_child(p, t3);
        let at = |node, offset| Position { node, offset };
        assert_eq!(doc.selected_text(), "");
        // Mid text (UTF-16 offsets: the emoji is two units) to mid text.
        let v = doc.mutation_version();
        doc.set_selection(Some(DocSelection { anchor: at(t1, 4), focus: at(t3, 3) }));
        assert!(doc.mutation_version() > v);
        assert_eq!(doc.selected_text(), "llo big wo");
        assert_eq!(doc.selected_ranges(), [(t1, 4, 8), (t2, 0, 3), (t3, 0, 3)]);
        // Backward, with element boundary points: after <b> … before <b>.
        doc.set_selection(Some(DocSelection { anchor: at(p, 2), focus: at(p, 1) }));
        assert_eq!(doc.selected_text(), "big");
        // To the end of the element; an offset past the end is clamped.
        doc.set_selection(Some(DocSelection { anchor: at(t2, 1), focus: at(p, 3) }));
        assert_eq!(doc.selected_text(), "ig world");
        doc.set_selection(Some(DocSelection { anchor: at(t3, 1), focus: at(t3, 99) }));
        assert_eq!(doc.selected_text(), "world");
        // A caret, and a point outside the document, select nothing.
        doc.set_selection(Some(DocSelection { anchor: at(t1, 2), focus: at(t1, 2) }));
        assert_eq!(doc.selected_text(), "");
        let stray = doc.create_text("x");
        doc.set_selection(Some(DocSelection { anchor: at(stray, 0), focus: at(t3, 2) }));
        assert_eq!(doc.selected_text(), "");
    }

    // E37-M2: scroll offset round-trip.
    #[test]
    fn scroll_offset_round_trips() {
        let mut doc = Document::new();
        let e = doc.create_element("div");
        // default is (0, 0)
        assert_eq!(doc.scroll_offset(e), (0.0, 0.0));
        // round-trip
        doc.set_scroll_offset(e, 30.0, 40.0);
        assert_eq!(doc.scroll_offset(e), (30.0, 40.0));
        // E207-M1: also to the left and up (clamped at paint).
        doc.set_scroll_offset(e, -5.0, -10.0);
        assert_eq!(doc.scroll_offset(e), (-5.0, -10.0));
    }

    #[test]
    fn mutation_version_bumps_on_mutation_not_on_read() {
        let mut doc = Document::new();
        let e = doc.create_element("div");
        let after_create = doc.mutation_version();

        // a read-only op does not change the version
        let _ = doc.get_attribute(e, "class");
        assert_eq!(doc.mutation_version(), after_create);

        // a mutation bumps it
        doc.set_attribute(e, "class", "hi");
        assert!(doc.mutation_version() > after_create);

        // another read-only op still does not change it
        let v = doc.mutation_version();
        let _ = doc.tag_name(e);
        assert_eq!(doc.mutation_version(), v);
    }

    #[test]
    fn append_child_links() {
        let mut doc = Document::new();
        let root = doc.root();
        let a = doc.create_element("a");
        let b = doc.create_element("b");
        let c = doc.create_element("c");
        doc.append_child(root, a);
        doc.append_child(a, b);
        doc.append_child(a, c);

        assert_eq!(doc.parent(b), Some(a));
        assert_eq!(doc.parent(c), Some(a));
        assert_eq!(doc.first_child(a), Some(b));
        assert_eq!(doc.next_sibling(b), Some(c));
        assert_eq!(doc.next_sibling(c), None);
        // children() in insertion order
        assert_eq!(doc.children(a), vec![b, c]);
    }

    #[test]
    fn get_attribute_first_wins_and_missing() {
        let mut doc = Document::new();
        let e = doc.create_element("div");
        if let NodeKind::Element(el) = &mut doc.node_mut(e).kind {
            el.attrs.push(Attr {
                name: "class".into(),
                value: "first".into(),
            });
            el.attrs.push(Attr {
                name: "class".into(),
                value: "second".into(),
            });
        }
        assert_eq!(doc.get_attribute(e, "class"), Some("first"));
        assert_eq!(doc.get_attribute(e, "id"), None);
    }

    #[test]
    fn tag_name_none_for_non_element() {
        let mut doc = Document::new();
        let t = doc.create_text("hi");
        assert_eq!(doc.tag_name(t), None);
        let e = doc.create_element("p");
        assert_eq!(doc.tag_name(e), Some("p"));
    }

    #[test]
    fn append_text_coalesces() {
        let mut doc = Document::new();
        let p = doc.create_element("p");

        // first append: no existing text child
        assert!(!doc.append_text(p, "a"));
        let t = doc.create_text("a");
        doc.append_child(p, t);
        // second append: coalesces into the existing text node
        assert!(doc.append_text(p, "b"));
        assert_eq!(doc.children(p).len(), 1);
        match doc.kind(doc.children(p)[0]) {
            NodeKind::Text(s) => assert_eq!(s, "ab"),
            _ => panic!("expected text"),
        }

        // a non-text child intervenes: next text append must not coalesce
        let br = doc.create_element("br");
        doc.append_child(p, br);
        assert!(!doc.append_text(p, "c"));
    }

    #[test]
    fn names_lowercased() {
        let mut doc = Document::new();
        let e = doc.create_element("DIV");
        assert_eq!(doc.tag_name(e), Some("div"));
    }

    #[test]
    fn append_child_reparents() {
        let mut doc = Document::new();
        let a = doc.create_element("a");
        let b = doc.create_element("b");
        let c = doc.create_element("c");
        doc.append_child(a, c);
        doc.append_child(b, c); // move c from a to b
        assert_eq!(doc.children(a), vec![]);
        assert_eq!(doc.children(b), vec![c]);
        assert_eq!(doc.parent(c), Some(b));
    }

    #[test]
    fn detach_middle_keeps_links() {
        let mut doc = Document::new();
        let p = doc.create_element("p");
        let a = doc.create_element("a");
        let b = doc.create_element("b");
        let c = doc.create_element("c");
        doc.append_child(p, a);
        doc.append_child(p, b);
        doc.append_child(p, c);
        doc.detach(b);
        assert_eq!(doc.children(p), vec![a, c]);
        assert_eq!(doc.next_sibling(a), Some(c));
        assert_eq!(doc.prev_sibling(c), Some(a));
        assert_eq!(doc.parent(b), None);
        // detach last
        doc.detach(c);
        assert_eq!(doc.children(p), vec![a]);
        assert_eq!(doc.last_child(p), Some(a));
        assert_eq!(doc.next_sibling(a), None);
    }

    #[test]
    fn remove_child_only_own() {
        let mut doc = Document::new();
        let p = doc.create_element("p");
        let q = doc.create_element("q");
        let a = doc.create_element("a");
        doc.append_child(p, a);
        assert_eq!(doc.remove_child(q, a), Err(()));
        assert_eq!(doc.remove_child(p, a), Ok(a));
        assert_eq!(doc.children(p), vec![]);
        assert_eq!(doc.parent(a), None);
    }

    #[test]
    fn insert_before_orders() {
        let mut doc = Document::new();
        let p = doc.create_element("p");
        let a = doc.create_element("a");
        let b = doc.create_element("b");
        let x = doc.create_element("x");
        doc.append_child(p, a);
        doc.append_child(p, b);
        assert_eq!(doc.insert_before(p, x, Some(b)), Ok(()));
        assert_eq!(doc.children(p), vec![a, x, b]);
        assert_eq!(doc.prev_sibling(x), Some(a));
        assert_eq!(doc.next_sibling(x), Some(b));
        // insert before first child
        let y = doc.create_element("y");
        assert_eq!(doc.insert_before(p, y, Some(a)), Ok(()));
        assert_eq!(doc.children(p), vec![y, a, x, b]);
        assert_eq!(doc.first_child(p), Some(y));
        // None reference appends
        let z = doc.create_element("z");
        assert_eq!(doc.insert_before(p, z, None), Ok(()));
        assert_eq!(doc.children(p), vec![y, a, x, b, z]);
        // bad reference errors
        let lone = doc.create_element("lone");
        let w = doc.create_element("w");
        assert_eq!(doc.insert_before(p, w, Some(lone)), Err(()));
        // Before itself (`body.prepend(body.firstChild)`): nothing moves.
        assert_eq!(doc.insert_before(p, y, Some(y)), Ok(()));
        assert_eq!(doc.children(p), vec![y, a, x, b, z]);
        assert_eq!(doc.insert_before(p, x, Some(x)), Ok(()));
        assert_eq!(doc.children(p), vec![y, a, x, b, z]);
    }

    #[test]
    fn set_remove_attribute() {
        let mut doc = Document::new();
        let e = doc.create_element("div");
        doc.set_attribute(e, "class", "a");
        assert_eq!(doc.get_attribute(e, "class"), Some("a"));
        doc.set_attribute(e, "CLASS", "b"); // case-insensitive, replaces first
        assert_eq!(doc.get_attribute(e, "class"), Some("b"));
        assert!(doc.remove_attribute(e, "class"));
        assert_eq!(doc.get_attribute(e, "class"), None);
        assert!(!doc.remove_attribute(e, "class"));
        // no-op on non-element
        let t = doc.create_text("hi");
        doc.set_attribute(t, "x", "y");
        assert_eq!(doc.get_attribute(t, "x"), None);
    }

    // --- E7-M1: element-only structural helpers ---

    /// Build `<parent>` with the given children: 'e'+tag for an element with
    /// that tag char, 't'+text, 'c'+comment. Returns (doc, parent, element ids
    /// in order added).
    fn build_children(spec: &[(&str, &str)]) -> (Document, NodeId, Vec<NodeId>) {
        let mut doc = Document::new();
        let parent = doc.create_element("ul");
        doc.append_child(doc.root(), parent);
        let mut ids = Vec::new();
        for (kind, data) in spec {
            let id = match *kind {
                "e" => doc.create_element(data),
                "t" => doc.create_text(data),
                "c" => doc.create_comment(data),
                _ => unreachable!(),
            };
            doc.append_child(parent, id);
            ids.push(id);
        }
        (doc, parent, ids)
    }

    /// E146-M5: the kept counts say what counting from the end says, in any order of
    /// questions and changes.
    #[test]
    fn sibling_counts_do_not_go_stale() {
        let kinds: Vec<_> = (0..60).map(|i| ("e", ["li", "p"][i % 5 % 2])).collect();
        let (mut doc, parent, _) = build_children(&kinds);
        let mut seed = 7u32;
        let mut next = |n: usize| {
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            (seed >> 16) as usize % n
        };
        for _ in 0..2000 {
            let kids = doc.children(parent);
            let (at, id) = { let i = next(kids.len()); (i, kids[i]) };
            match next(12) {
                0 => {
                    let to = kids[next(kids.len())];
                    doc.insert_before(parent, id, Some(to)).unwrap();
                    continue;
                }
                1 if kids.len() < 70 => {
                    let new = doc.create_element(["li", "p"][next(2)]);
                    doc.append_child(parent, new);
                    continue;
                }
                2 if kids.len() > 40 => {
                    doc.detach(id);
                    continue;
                }
                _ => {}
            }
            let of_type = |s: &[NodeId]| {
                s.iter().filter(|&&n| doc.tag_name(n) == doc.tag_name(id)).count() as u32
            };
            assert_eq!(doc.element_index(id), at as u32 + 1);
            assert_eq!(doc.element_index_from_end(id), (kids.len() - at) as u32);
            assert_eq!(doc.element_type_index(id), of_type(&kids[..=at]));
            assert_eq!(doc.element_type_index_from_end(id), of_type(&kids[at..]));
        }
        // Asked in order, only the first one is counted from the start.
        let kids = doc.children(parent);
        for (i, &n) in kids[..30].iter().enumerate() {
            assert_eq!(doc.element_index(n), i as u32 + 1);
        }
        assert!(doc.counted.borrow().1.values().any(|&last| last == (kids[29], 30)));
        // An earlier state brought up to date has another tree at the same version.
        let mut copy = doc.clone();
        copy.set_attribute(parent, "x", "");
        let first = doc.children(parent)[0];
        assert_eq!(copy.element_index(first), 1);
        doc.append_child(parent, first);
        copy.copy_from(&doc);
        assert_eq!(copy.element_index(first), doc.children(parent).len() as u32);
    }

    #[test]
    fn element_index_skips_non_elements() {
        // text, li, comment, li, text → two element children.
        let (doc, _p, ids) = build_children(&[
            ("t", "  "),
            ("e", "li"),
            ("c", "x"),
            ("e", "li"),
            ("t", "\n"),
        ]);
        let li1 = ids[1];
        let li2 = ids[3];
        assert_eq!(doc.element_index(li1), 1);
        assert_eq!(doc.element_index(li2), 2);
        assert_eq!(doc.element_index_from_end(li1), 2);
        assert_eq!(doc.element_index_from_end(li2), 1);
        assert_eq!(doc.prev_element_sibling(li2), Some(li1));
        assert_eq!(doc.next_element_sibling(li1), Some(li2));
        assert_eq!(doc.prev_element_sibling(li1), None);
        assert_eq!(doc.next_element_sibling(li2), None);
    }

    #[test]
    fn element_type_index_vs_element_index() {
        // p, span, p → second p has type-index 2 but element-index 3.
        let (doc, _p, ids) = build_children(&[("e", "p"), ("e", "span"), ("e", "p")]);
        let p2 = ids[2];
        assert_eq!(doc.element_index(p2), 3);
        assert_eq!(doc.element_type_index(p2), 2);
        // first p: both 1.
        assert_eq!(doc.element_type_index(ids[0]), 1);
    }

    #[test]
    fn is_empty_element_cases() {
        // <p></p>
        let mut doc = Document::new();
        let empty = doc.create_element("p");
        assert!(doc.is_empty_element(empty));
        // <p>  </p> whitespace only: text, as in browsers
        let ws = doc.create_element("p");
        let t = doc.create_text("   \n");
        doc.append_child(ws, t);
        assert!(!doc.is_empty_element(ws));
        // <p><!--c--></p>
        let comm = doc.create_element("p");
        let c = doc.create_comment("c");
        doc.append_child(comm, c);
        assert!(doc.is_empty_element(comm));
        // <p>x</p>
        let text = doc.create_element("p");
        let x = doc.create_text("x");
        doc.append_child(text, x);
        assert!(!doc.is_empty_element(text));
        // <p><b></b></p>
        let elem = doc.create_element("p");
        let b = doc.create_element("b");
        doc.append_child(elem, b);
        assert!(!doc.is_empty_element(elem));
    }

    #[test]
    fn is_root_element_check() {
        let mut doc = Document::new();
        let html = doc.create_element("html");
        doc.append_child(doc.root(), html);
        let body = doc.create_element("body");
        doc.append_child(html, body);
        assert!(doc.is_root_element(html));
        assert!(!doc.is_root_element(body));
    }

    #[test]
    fn document_clones_preserving_ids() {
        let mut doc = Document::new();
        let p = doc.create_element("p");
        doc.append_child(doc.root(), p);
        let t = doc.create_text("hi");
        doc.append_child(p, t);
        let clone = doc.clone();
        assert_eq!(clone.serialize(clone.root()), doc.serialize(doc.root()));
        // NodeId indices stay valid against the clone.
        assert_eq!(clone.tag_name(p), Some("p"));
    }

    // --- E8-M1: HTML serializer + import/clone ---

    #[test]
    fn inner_outer_html_tags_text_attrs() {
        let mut doc = Document::new();
        let div = doc.create_element("div");
        doc.append_child(doc.root(), div);
        doc.set_attribute(div, "id", "d");
        let span = doc.create_element("span");
        doc.append_child(div, span);
        let t = doc.create_text("x");
        doc.append_child(span, t);

        assert_eq!(doc.inner_html(div), "<span>x</span>");
        assert_eq!(doc.outer_html(div), "<div id=\"d\"><span>x</span></div>");
    }

    #[test]
    fn serialize_html_escapes_text_and_attrs() {
        let mut doc = Document::new();
        let p = doc.create_element("p");
        doc.append_child(doc.root(), p);
        doc.set_attribute(p, "title", "x&\"y");
        let t = doc.create_text("a&b<c>d\u{a0}");
        doc.append_child(p, t);
        assert_eq!(
            doc.outer_html(p),
            "<p title=\"x&amp;&quot;y\">a&amp;b&lt;c&gt;d&nbsp;</p>"
        );
    }

    #[test]
    fn serialize_html_void_and_comment() {
        let mut doc = Document::new();
        let div = doc.create_element("div");
        doc.append_child(doc.root(), div);
        let br = doc.create_element("br");
        doc.append_child(div, br);
        let c = doc.create_comment(" hi ");
        doc.append_child(div, c);
        assert_eq!(doc.inner_html(div), "<br><!-- hi -->");
    }

    #[test]
    fn import_subtree_copies_into_other_document() {
        let mut src = Document::new();
        let div = src.create_element("div");
        src.set_attribute(div, "class", "c");
        let t = src.create_text("hi");
        src.append_child(div, t);

        let mut dst = Document::new();
        let new = dst.import_subtree(&src, div);
        dst.append_child(dst.root(), new);
        assert_eq!(dst.outer_html(new), "<div class=\"c\">hi</div>");
        // distinct documents → the new ids belong to dst.
        assert_eq!(dst.parent(new), Some(dst.root()));
    }

    #[test]
    fn clone_node_deep_and_shallow() {
        let mut doc = Document::new();
        let div = doc.create_element("div");
        doc.set_attribute(div, "id", "d");
        doc.append_child(doc.root(), div);
        let span = doc.create_element("span");
        doc.append_child(div, span);
        let t = doc.create_text("z");
        doc.append_child(span, t);

        let deep = doc.clone_node_deep(div);
        assert_ne!(deep, div);
        assert_eq!(doc.parent(deep), None); // detached
        assert_eq!(doc.outer_html(deep), "<div id=\"d\"><span>z</span></div>");

        let shallow = doc.clone_node_shallow(div);
        assert_eq!(doc.children(shallow).len(), 0);
        assert_eq!(doc.outer_html(shallow), "<div id=\"d\"></div>");
    }

    /// Build a single chain of `n` nested `<div>` elements under `root` and
    /// return the deepest (innermost) element id.
    fn build_div_chain(doc: &mut Document, n: usize) -> NodeId {
        let mut cur = doc.root();
        let mut deepest = cur;
        for _ in 0..n {
            let d = doc.create_element("div");
            doc.append_child(cur, d);
            cur = d;
            deepest = d;
        }
        deepest
    }

    #[test]
    fn deeply_nested_serialize_does_not_overflow() {
        // ~2000-deep chain: well past MAX_DOM_DEPTH (512). Must not panic or
        // overflow the stack; output is truncated at the cap but finite.
        let mut doc = Document::new();
        let root = doc.root();
        build_div_chain(&mut doc, 2000);

        // inner_html / outer_html return without aborting.
        let inner = doc.inner_html(root);
        let outer = doc.outer_html(root);
        // Truncated at the cap, so far fewer than 2000 open tags survive.
        let opens = inner.matches("<div>").count();
        assert!(opens <= MAX_DOM_DEPTH + 1, "got {opens} open tags");
        assert!(opens > 0);
        assert!(outer.contains("<div>"));
    }

    #[test]
    fn deeply_nested_import_and_clone_do_not_overflow() {
        // ~2000-deep chain copied across documents and deep-cloned in place.
        // Must not panic or overflow; the copy is truncated at the cap.
        let mut src = Document::new();
        let top = {
            let mut cur = src.root();
            let d = src.create_element("div");
            src.append_child(cur, d);
            cur = d;
            for _ in 1..2000 {
                let next = src.create_element("div");
                src.append_child(cur, next);
                cur = next;
            }
            d
        };

        let mut dst = Document::new();
        let imported = dst.import_subtree(&src, top); // no overflow
        assert_eq!(dst.tag_name(imported), Some("div"));

        let cloned = src.clone_node_deep(top); // no overflow
        assert_eq!(src.parent(cloned), None);
        assert_eq!(src.tag_name(cloned), Some("div"));
    }

    #[test]
    fn depth_cap_leaves_normal_trees_identical() {
        // A normal shallow tree must serialize/import/clone EXACTLY as before;
        // the cap only affects pathologically deep nesting.
        let mut doc = Document::new();
        let div = doc.create_element("div");
        doc.set_attribute(div, "id", "d");
        doc.append_child(doc.root(), div);
        let span = doc.create_element("span");
        doc.append_child(div, span);
        let t = doc.create_text("z");
        doc.append_child(span, t);

        assert_eq!(doc.inner_html(div), "<span>z</span>");
        assert_eq!(doc.outer_html(div), "<div id=\"d\"><span>z</span></div>");

        let mut dst = Document::new();
        let imported = dst.import_subtree(&doc, div);
        assert_eq!(
            dst.outer_html(imported),
            "<div id=\"d\"><span>z</span></div>"
        );

        let cloned = doc.clone_node_deep(div);
        assert_eq!(doc.outer_html(cloned), "<div id=\"d\"><span>z</span></div>");
    }

    // --- E33-M1: shadow attach + composed-tree side map ---

    #[test]
    fn attach_shadow_side_map_and_idempotent() {
        let mut doc = Document::new();
        let host = doc.create_element("div");
        doc.append_child(doc.root(), host);
        let light = doc.create_element("span");
        doc.append_child(host, light);

        let sr = doc.attach_shadow(host, ShadowMode::Open);
        assert_eq!(doc.shadow_root(host), Some(sr));
        assert_eq!(doc.shadow_mode(sr), Some(ShadowMode::Open));
        assert_eq!(doc.parent(sr), Some(host));
        // a second attach returns the same root (one root per host).
        assert_eq!(doc.attach_shadow(host, ShadowMode::Closed), sr);
        // the shadow root is NOT linked into the host's light child chain.
        assert_eq!(doc.children(host), vec![light]);
    }

    // --- E33-M2: <slot> distribution ---

    #[test]
    fn a_range_is_kept_as_long_as_its_object() {
        // E223-M1
        let mut doc = Document::new();
        let kept = std::sync::Arc::new(());
        let id = doc.add_range(&kept);
        (0..1000).for_each(|_| { doc.add_range(&std::sync::Arc::new(())); });
        assert!(doc.ranges.len() < 10);
        assert!(doc.range(id).is_some());
    }

    #[test]
    fn slot_distribution_assigns_by_name() {
        let mut doc = Document::new();
        let host = doc.create_element("div");
        doc.append_child(doc.root(), host);
        // light children: a <span> (default), a <b slot="x">, a text node.
        let span = doc.create_element("span");
        doc.append_child(host, span);
        let b = doc.create_element("b");
        doc.set_attribute(b, "slot", "x");
        doc.append_child(host, b);
        let txt = doc.create_text("hi");
        doc.append_child(host, txt);

        // shadow tree: <slot></slot> (default) then <slot name="x"></slot>, plus
        // a duplicate default <slot> that must receive nothing.
        let sr = doc.attach_shadow(host, ShadowMode::Open);
        let default_slot = doc.create_element("slot");
        doc.append_child(sr, default_slot);
        let named_slot = doc.create_element("slot");
        doc.set_attribute(named_slot, "name", "x");
        doc.append_child(sr, named_slot);
        let dup_default = doc.create_element("slot");
        doc.append_child(sr, dup_default);

        // default slot collects the no-slot light children, in order.
        assert_eq!(doc.slot_assigned_nodes(default_slot), vec![span, txt]);
        // named slot collects the slot="x" child.
        assert_eq!(doc.slot_assigned_nodes(named_slot), vec![b]);
        // a duplicate default slot receives nothing (only the first wins).
        assert_eq!(doc.slot_assigned_nodes(dup_default), Vec::<NodeId>::new());
        // assignedSlot maps each light child back to its slot.
        assert_eq!(doc.assigned_slot(b), Some(named_slot));
        assert_eq!(doc.assigned_slot(span), Some(default_slot));

        // composed_children expands the default slot to its assigned nodes.
        assert_eq!(doc.composed_children(default_slot), vec![span, txt]);
        // an empty slot (no matching light children) falls back to its own
        // children.
        let empty_named = doc.create_element("slot");
        doc.set_attribute(empty_named, "name", "none");
        let fallback = doc.create_text("fallback");
        doc.append_child(empty_named, fallback);
        doc.append_child(sr, empty_named);
        assert_eq!(doc.composed_children(empty_named), vec![fallback]);

        // a <slot> outside any shadow tree gets no assignment → fallback.
        let lone_slot = doc.create_element("slot");
        doc.append_child(doc.root(), lone_slot);
        let lone_kid = doc.create_text("x");
        doc.append_child(lone_slot, lone_kid);
        assert_eq!(doc.slot_assigned_nodes(lone_slot), Vec::<NodeId>::new());
        assert_eq!(doc.composed_children(lone_slot), vec![lone_kid]);
    }
}
