//! Font matching + per-face metrics + rasterization (E6-M1). A `fontdb::Database`
//! does the CSS font matching (family-list walk, generic mapping, weight/style
//! ladder); faces are read through ttf-parser by the resolved `fontdb::ID` and
//! back both layout's `TextMeasurer` (so measuring matches painting) and the
//! glyph blitting in `raster.rs`. Each glyph is rasterised when it is first
//! drawn (`glyph.rs`, E104-M3); those of large faces and of synthetic oblique
//! with tiny-skia (E88-M4).

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::rc::Rc;
use std::sync::{Arc, OnceLock};

use fontdb::{
    Database, FaceInfo, Family, Language, Query, Source, Stretch, Style as FdbStyle,
    Weight as FdbWeight, ID,
};
use rustybuzz::ttf_parser::{Face, GlyphId};
use starfish_css::{FaceDescriptors, FontFaceRule, FontFaceStyle};
use starfish_layout::{FontKerning, FontQuery, FontStyle, LineMetrics, TextMeasurer};
use starfish_layout::{FONT_SLANT, FONT_STRETCH, NO_BOLD, NO_OBLIQUE, NO_OPTICAL_SIZE};
use starfish_layout::{SIZE_ADJUST, SMALL_CAPS};
use starfish_style::BESIDE;
use starfish_layout::{FaceState, WebFonts};

use crate::lru::Lru;
use crate::shape::ShapedGlyph;
use crate::web_font::Web;

// Vendored faces, embedded for determinism (no I/O for these). Liberation Serif and Sans
// are what Chrome has for `serif` and `sans-serif` on Linux (E158-M1); DejaVu Sans has
// the most characters, for what they lack.
const DEJAVU_SANS: &[u8] = include_bytes!("../assets/DejaVuSans.ttf");
const DEJAVU_SANS_BOLD: &[u8] = include_bytes!("../assets/DejaVuSans-Bold.ttf");
const DEJAVU_SERIF: &[u8] = include_bytes!("../assets/DejaVuSerif.ttf");
const DEJAVU_SERIF_BOLD: &[u8] = include_bytes!("../assets/DejaVuSerif-Bold.ttf");
const LIB_SANS: &[u8] = include_bytes!("../assets/LiberationSans-Regular.ttf");
const LIB_SANS_IT: &[u8] = include_bytes!("../assets/LiberationSans-Italic.ttf");
const LIB_SANS_BD: &[u8] = include_bytes!("../assets/LiberationSans-Bold.ttf");
const LIB_SANS_BDIT: &[u8] = include_bytes!("../assets/LiberationSans-BoldItalic.ttf");
const DEJAVU_MONO: &[u8] = include_bytes!("../assets/DejaVuSansMono.ttf");
const DEJAVU_MONO_BOLD: &[u8] = include_bytes!("../assets/DejaVuSansMono-Bold.ttf");
const LIB_SERIF: &[u8] = include_bytes!("../assets/LiberationSerif-Regular.ttf");
const LIB_SERIF_IT: &[u8] = include_bytes!("../assets/LiberationSerif-Italic.ttf");
const LIB_SERIF_BD: &[u8] = include_bytes!("../assets/LiberationSerif-Bold.ttf");
const LIB_SERIF_BDIT: &[u8] = include_bytes!("../assets/LiberationSerif-BoldItalic.ttf");
// E10-M2: Arabic coverage for real RTL shaping (joining forms + ligatures).
// Resolves via its family name "Noto Sans Arabic"; not a generic, so no set_*.
const NOTO_ARABIC: &[u8] = include_bytes!("../assets/NotoSansArabic-Regular.ttf");
// E10-M3: Devanagari coverage so the per-cluster fallback has a real complex
// script to recover to (conjuncts + reordering). Family "Noto Sans Devanagari".
const NOTO_DEVANAGARI: &[u8] = include_bytes!("../assets/NotoSansDevanagari-Regular.ttf");

/// Every vendored face; borrowed from the binary, never copied (E104-M3).
pub(crate) static VENDORED: [&[u8]; 16] = [
    DEJAVU_SANS,
    DEJAVU_SANS_BOLD,
    DEJAVU_SERIF,
    DEJAVU_SERIF_BOLD,
    DEJAVU_MONO,
    DEJAVU_MONO_BOLD,
    LIB_SERIF,
    LIB_SERIF_IT,
    LIB_SERIF_BD,
    LIB_SERIF_BDIT,
    LIB_SANS,
    LIB_SANS_IT,
    LIB_SANS_BD,
    LIB_SANS_BDIT,
    NOTO_ARABIC,
    NOTO_DEVANAGARI,
];

// E87-M3: installed families tried first for a char no vendored face has
// (CJK, which nothing vendored covers); every other installed face follows.
const SYSTEM_FALLBACK_FAMILIES: &[&str] = &[
    "Noto Sans CJK KR",
    "Noto Sans CJK JP",
    "Noto Sans CJK SC",
    "Noto Sans CJK TC",
    "Noto Serif CJK KR",
    "Noto Serif CJK JP",
    "Noto Serif CJK SC",
    "Noto Serif CJK TC",
    "NanumGothic",
    "Droid Sans Fallback",
    "WenQuanYi Micro Hei",
];

/// Cache key for `shape()` (E11-M1): everything that determines the shaped output.
/// The full family LIST is kept (not just the resolved primary id) because font
/// fallback (E10-M3) walks the whole list, so two lists resolving to the same
/// primary can still shape differently. Floats are keyed by `to_bits()` (f32 is
/// not Hash/Eq). E94-M4: the text keys the outer map, so a lookup borrows it.
struct ShapeKey {
    family: Vec<String>,
    size_bits: u32,
    weight: u16,
    style: FontStyle,
    ls_bits: u32,
    ws_bits: u32,
    // E46-M1: features + kerning change the shaped output, so two runs differing
    // only by these must NOT collide in the cache. `[u8;4]` and `u32` are Hash/Eq.
    features: Vec<([u8; 4], u32)>,
    kerning: FontKerning,
    // E46-M3: variation axes change the shaped output (the face's variation
    // coordinates feed GSUB/GPOS + advances), so two runs differing only by
    // these must NOT collide. `f32` isn't Hash/Eq, so the coord is keyed by
    // `to_bits()` (mirrors `size_bits`/`ls_bits` above).
    variations: Vec<([u8; 4], u32)>,
}

impl ShapeKey {
    /// E94-M4: whether `q` builds this key (as `shape` does), without allocating.
    fn is(&self, q: &FontQuery) -> bool {
        self.family[..] == *q.family
            && self.size_bits == q.size.to_bits()
            && self.weight == q.weight.0
            && self.style == q.style
            && self.ls_bits == q.letter_spacing.to_bits()
            && self.ws_bits == q.word_spacing.to_bits()
            && self.features[..] == *q.features
            && self.kerning == q.kerning
            && self.variations.len() == q.variations.len()
            && self
                .variations
                .iter()
                .zip(q.variations)
                .all(|(a, b)| a.0 == b.0 && a.1 == b.1.to_bits())
    }
}

// E11-M1: counts `shape_uncached` calls so cache tests can assert hits/misses.
#[cfg(test)]
thread_local! {
    pub(crate) static SHAPE_UNCACHED_CALLS: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// Upper bound on the font size (px) glyphs are rasterised at. Sizes are clamped to
/// this to bound rasterization cost; far above any plausible real glyph size.
const MAX_FONT_PX: f32 = 4096.0;

/// E149-M2: how many times larger than its font size a page can make a font.
const MAX_ADJUST: f32 = 100.0;

/// E88-M4: the glyphs of faces larger than this (installed CJK fallback, big
/// web fonts) are filled by tiny-skia (`outline_bitmap`), those of the others
/// by `glyph::rasterize`. Every vendored face is well below it.
// shortcut: two rasterisers with slightly different edges, from when the
// other one had to parse a whole face up front; drop this one (and the limit)
// when the pixels of CJK text may change.
const LARGE_FACE_BYTES: usize = 4 << 20;

/// E94-M4: budget of the glyph cache: coverage bytes plus a per-entry
/// overhead (key, `Rc`, `GlyphBitmap`, table slot).
const GLYPH_CACHE_BYTES: usize = 16 << 20;
/// E108-M8: the budget of the outline cache.
const OUTLINE_CACHE_BYTES: usize = 1 << 20;
const GLYPH_ENTRY_BYTES: usize = 96;

/// E94-M7: distinct texts kept by the shape cache (E104-M3: the ones not used
/// lately go first).
const SHAPE_CACHE_TEXTS: usize = if cfg!(test) { 64 } else { 50_000 };

/// E88-M4: synthetic-oblique shear, tan(14°) ≈ 0.25, as browsers slant an
/// upright face for `font-style: italic | oblique`.
const OBLIQUE_SKEW: f32 = 0.25;

/// E104-M2: what a font database holds besides the installed faces.
// Leaves out: the files of installed faces (mapped per use, not held) and the
// vendored ones (part of the binary), fontdb's face list, and the small
// lookup tables (`resolved`, `system_fallback_cache`, `facts`).
impl crate::MemoryReport for FontDb {
    fn bytes(&self) -> Vec<(&'static str, usize)> {
        use std::mem::size_of;
        let shaped = |(key, glyphs): &(ShapeKey, Rc<[ShapedGlyph]>)| {
            size_of::<(ShapeKey, Rc<[ShapedGlyph]>)>()
                + key.family.iter().map(|f| size_of::<String>() + f.capacity()).sum::<usize>()
                + 2 * size_of::<usize>()
                + glyphs.len() * size_of::<ShapedGlyph>()
        };
        let slot = size_of::<(String, (ShapedRuns, usize))>();
        let text = |(text, runs): (&String, &ShapedRuns)| {
            slot + text.capacity() + runs.iter().map(shaped).sum::<usize>()
        };
        vec![
            ("web fonts", self.web.borrow().bytes()),
            ("glyph cache", self.glyphs.borrow().cost()),
            ("outline cache", self.outlines.borrow().cost()),
            ("shape cache", self.shape_cache.borrow().iter().map(text).sum()),
        ]
    }
}

/// Sanitize a font size before rasterising. Non-finite (inf/NaN) or
/// non-positive sizes collapse to 0 (an empty mask). Finite sizes are
/// clamped to `MAX_FONT_PX`; normal sizes pass through unchanged.
fn sane_size(px: f32) -> f32 {
    if px.is_finite() && px > 0.0 {
        px.min(MAX_FONT_PX)
    } else {
        0.0
    }
}

/// E236-M5: numbers go from left to right in Arabic, too: whether there is no letter beside
/// its digits.
fn only_arabic_digits(text: &str) -> bool {
    let digit = |c| matches!(c, '\u{0660}'..='\u{0669}' | '\u{06F0}'..='\u{06F9}');
    text.contains(digit) && !text.contains(char::is_alphabetic)
}

/// First strong-directional char decides the run direction (matches what
/// rustybuzz's guess_segment_properties does). Used only to compute per-cluster
/// byte extents for spacing, which differ for RTL (clusters decrease visually).
fn is_rtl_run(text: &str) -> bool {
    if only_arabic_digits(text) {
        return false;
    }
    text.chars()
        .find_map(|c| match c {
            '\u{0590}'..='\u{05FF}'
            | '\u{0600}'..='\u{06FF}'
            | '\u{0750}'..='\u{077F}'
            | '\u{08A0}'..='\u{08FF}'
            | '\u{FB1D}'..='\u{FDFF}'
            | '\u{FE70}'..='\u{FEFF}' => Some(true),
            'A'..='Z' | 'a'..='z' => Some(false),
            _ => None,
        })
        .unwrap_or(false)
}

/// E152-M2: what `read` finds in a font; `None` where the code of a font crate trips over
/// a broken one (rustybuzz does over a contextual lookup without its coverages).
pub(crate) fn unharmed<R>(read: impl FnOnce() -> Option<R>) -> Option<R> {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(read)).ok().flatten()
}

/// The name a face of `rule` has in the matcher. CSS family names match
/// case-insensitively (ASCII), fontdb compares them byte by byte: `resolve_id` asks for
/// this one. E149-M2: faces for some characters have a name for those.
fn web_family(rule: &FontFaceRule) -> String {
    let family = rule.family.trim().to_ascii_lowercase();
    match &rule.descriptors.unicode_range[..] {
        [] => family,
        range => format!("{family}\0{range:x?}"),
    }
}

/// Whether a CSS family name is a generic keyword (matched case-insensitively),
/// which maps to a `Family` variant rather than a `Family::Name`.
fn is_generic(name: &str) -> bool {
    matches!(
        name.to_ascii_lowercase().as_str(),
        "serif" | "sans-serif" | "monospace" | "cursive" | "fantasy" | "system-ui" | "sans"
    )
}

/// E108-M7: the free family with the widths of a common one (lowercased) that
/// may not be installed, as fontconfig's `30-metric-aliases.conf` has it.
fn metric_twin(name: &str) -> Option<&'static str> {
    match name {
        "arial" | "helvetica" => Some("Liberation Sans"),
        "times new roman" | "times" => Some("Liberation Serif"),
        "courier new" | "courier" => Some("Liberation Mono"),
        _ => None,
    }
}

/// One rasterized glyph: an 8-bit coverage mask + its placement relative to the
/// pen origin (baseline), in device pixels.
#[derive(Clone)]
pub struct GlyphBitmap {
    pub width: usize,
    pub height: usize,
    /// `metrics.xmin` — left side bearing (+x = right).
    pub left: i32,
    /// Distance from the baseline up to the mask's top (`ymin + height`).
    pub top: i32,
    pub advance: f32,
    /// `width * height` coverage values, 0..=255.
    pub coverage: Vec<u8>,
}

/// What text layout asks of a face for every line and glyph (E104-M3), kept
/// so that it does not open the face again: `fontdb` maps an installed face's
/// file per use.
#[derive(Clone, Copy)]
struct FaceFacts {
    units_per_em: f32,
    ascender: f32,
    descender: f32,
    line_gap: f32,
    x_height: Option<f32>,
    /// E108-M4: the top of the glyph of "x".
    x_top: Option<f32>,
    /// E218-M4: the height the font gives its capitals, or that of its "H".
    cap_height: Option<f32>,
    upright: bool,
    avg_char_width: f32,
    max_char_width: f32,
    /// Above `LARGE_FACE_BYTES`.
    large: bool,
    axes: Axes,
    /// E149-M1: `font-variant-caps` has small capitals in it.
    small_caps: bool,
}

/// E149-M2: what a variable font can do; one without axes is not variable.
#[derive(Clone, Copy, Default, PartialEq)]
struct Axes {
    any: bool,
    wght: bool,
    slnt: bool,
    ital: bool,
}

/// E149-M1: how large the capitals are that stand for small ones, as in Chrome.
const SMALL_CAPS_SIZE: f32 = 0.7;

/// E149-M2: `tag` among the entries of `FontQuery::variations`.
fn extra(q: &FontQuery, tag: [u8; 4]) -> Option<f32> {
    q.variations.iter().find(|v| v.0 == tag).map(|v| v.1)
}

/// The width class of `percent` (CSS Fonts 4 §2.5).
fn width_class(percent: f32) -> Stretch {
    use Stretch::*;
    let all = [
        (56.25, UltraCondensed),
        (68.75, ExtraCondensed),
        (81.25, Condensed),
        (93.75, SemiCondensed),
        (106.25, Normal),
        (118.75, SemiExpanded),
        (137.5, Expanded),
        (175.0, ExtraExpanded),
    ];
    all.iter().find(|c| percent < c.0).map_or(UltraExpanded, |c| c.1)
}

/// The shaped runs of one text, by the font it was asked for.
type ShapedRuns = Vec<(ShapeKey, Rc<[ShapedGlyph]>)>;

/// The font database: a `fontdb::Database` for matching, and caches of what
/// was read, shaped and rasterised from its faces.
pub struct FontDb {
    /// Shared with the other documents until this one has faces of its own.
    pub(crate) db: RefCell<Arc<Database>>,
    /// E152-M3: the faces of the document, which are in `db` as well.
    pub(crate) web: RefCell<Web>,
    /// Set by a lookup that needs one of those which is not loaded.
    missing: Cell<bool>,
    /// Per face read so far. RefCell because resolution happens behind the
    /// shared `&FontDb` that layout + paint both hold; interior mutability keeps
    /// the public API `&self`. Single-threaded render, so RefCell is enough.
    facts: RefCell<HashMap<ID, FaceFacts>>,
    /// The id of the vendored DejaVu Sans regular — the guaranteed default when
    /// a query yields None or a face fails to parse.
    default_id: ID,
    /// E10-M3: vendored faces tried, in coverage-priority order, when the
    /// resolved face leaves `.notdef` glyphs (the author family-list is tried
    /// first; this is the last-resort tail). Broadest face (DejaVu Sans) first.
    fallback_chain: Vec<ID>,
    /// E11-M1: shape cache — identical (text, q) runs are shaped once and shared
    /// as an `Rc<[ShapedGlyph]>`. RefCell mirrors the `facts` cache pattern
    /// (single-threaded render, &self API). E94-M7: a `Page` keeps its `FontDb`
    /// across frames, so the cache is capped at `SHAPE_CACHE_TEXTS` texts.
    shape_cache: RefCell<Lru<String, ShapedRuns>>,
    /// E87-M3: every installed face, regular faces first then by PostScript
    /// name (machine-independent order) — the tail after the vendored chain.
    /// Empty for `vendored_only()`, which therefore never falls back to them.
    system_faces: Vec<ID>,
    /// E87-M3: per (char, weight, style), the installed face that covers it
    /// (or `None`), so a page full of CJK scans the system faces once per char.
    system_fallback_cache: RefCell<HashMap<(char, u16, FontStyle), Option<ID>>>,
    /// E88-M4 / E94-M4: every rasterised glyph, kept across frames (the
    /// `Page` owns this FontDb), per (face, glyph, size bits, slant bits, bold, `Look`)
    /// — all `rasterize_indexed_glyph` reads.
    glyphs: RefCell<Lru<(ID, u16, u32, (u32, bool), Look), Rc<GlyphBitmap>>>,
    /// E108-M8: `glyph_outline` per (face, glyph, size bits, `Look`): each one reads
    /// the font file, and underlines ask for those of their text in every frame.
    outlines: RefCell<Lru<(ID, u16, u32, Look), Option<Rc<tiny_skia::Path>>>>,
    /// E94-M4: `resolve_id` per (weight, style, stretch bits) then family list — a
    /// fontdb query scans every installed face. Only `add_face` changes the answer.
    resolved: RefCell<HashMap<(u16, FontStyle, u32), HashMap<Vec<String>, ID>>>,
    /// E149-M2: the last face seen that is not variable.
    fixed: Cell<Option<ID>>,
    /// E149-M2: the descriptors of web faces that have any.
    descriptors: RefCell<HashMap<ID, Rc<FaceDescriptors>>>,
    /// E149-M2: per family with a `unicode-range`, those of its faces, the last
    /// one first, each with the name its faces are registered under.
    ranged: RefCell<Vec<(String, Vec<(CodePoints, String)>)>>,
    /// Which of `ranged` are for a character: a Korean family has some 120.
    covering: RefCell<HashMap<char, Covering>>,
    /// E158-M3: what two characters have between them, per pixel of the font size.
    /// (E162-M4: the last: a hash of what else of the query shapes them.)
    kerns: RefCell<HashMap<(ID, char, char, u64), f32>>,
}

/// Families and faces of `FontDb::ranged`, by their places.
type Covering = Rc<[(usize, usize)]>;

type CodePoints = Vec<(u32, u32)>;

/// E149-M2: the coordinates a variable font is drawn at (tag, bits); empty for others.
type Look = Vec<([u8; 4], u32)>;

impl FontDb {
    /// Runtime DB: system fonts + the vendored fallback faces, generics mapped
    /// to vendored families.
    pub fn new() -> FontDb {
        // E152-M3: read once: each document has fonts of its own.
        // shortcut: a font installed while the program runs is not seen; look at the
        // directories again when a browser runs for days.
        static INSTALLED: OnceLock<(Arc<Database>, Vec<ID>)> = OnceLock::new();
        let installed = || {
            let (db, system) = Self::installed();
            (Arc::new(Self::with_vendored(db)), system)
        };
        let (db, system) = INSTALLED.get_or_init(installed).clone();
        Self::finish(db, system)
    }

    fn installed() -> (Database, Vec<ID>) {
        let mut db = Database::new();
        db.load_system_fonts();
        // Everything loaded so far is an installed face.
        let mut system: Vec<&FaceInfo> = db.faces().collect();
        system.sort_by_key(|f| {
            (
                f.style != FdbStyle::Normal,
                f.weight.0.abs_diff(400),
                f.post_script_name.clone(),
            )
        });
        let system = system.iter().map(|f| f.id).collect();
        (db, system)
    }

    /// Deterministic DB for tests/golden: ONLY the vendored faces.
    pub fn vendored_only() -> FontDb {
        Self::finish(Arc::new(Self::with_vendored(Database::new())), Vec::new())
    }

    /// BACK-COMPAT shim so existing call sites (`FontDb::load()`) keep compiling.
    /// Infallible: embedded assets are validated at build time, and fontdb
    /// tolerates system-font load failures.
    pub fn load() -> Result<FontDb, String> {
        Ok(FontDb::new())
    }

    fn with_vendored(mut db: Database) -> Database {
        // Always register the vendored faces.
        for bytes in VENDORED {
            db.load_font_source(Source::Binary(std::sync::Arc::new(bytes)));
        }
        // E158-M1: the font of the desktop, in the place of `fantasy`, which is `serif` in
        // Chrome. The last of these is vendored.
        // shortcut: the order of fontconfig's `60-latin.conf`; read the settings of the
        // desktop when another font matters.
        let desktop = ["Adwaita Sans", "Cantarell", "Noto Sans UI", "Segoe UI", "Noto Sans", "DejaVu Sans"];
        let installed = |n: &&&str| db.faces().any(|f| f.families.iter().any(|f| f.0 == **n));
        let ui = desktop.iter().find(installed).copied();
        db.set_fantasy_family(ui.unwrap_or("DejaVu Sans"));
        // Map generics deterministically to vendored families.
        db.set_sans_serif_family("Liberation Sans");
        db.set_serif_family("Liberation Serif");
        db.set_monospace_family("DejaVu Sans Mono");
        db
    }

    fn finish(db: Arc<Database>, system_faces: Vec<ID>) -> FontDb {
        // The hard default: query for our serif regular; it is guaranteed present.
        let default_id = db
            .query(&Query {
                families: &[Family::Serif],
                weight: FdbWeight::NORMAL,
                stretch: Default::default(),
                style: FdbStyle::Normal,
            })
            .or_else(|| db.faces().next().map(|f| f.id))
            .expect("vendored Liberation Serif always present");
        // E10-M3: last-resort fallback tail, in coverage-priority order. DejaVu
        // Sans is broadest (Latin/Arabic/Hebrew/Emoji) so it comes first; the
        // specialized faces cover scripts DejaVu lacks (Devanagari) or sharpen
        // a script (Noto Arabic). Each name resolves to its vendored regular id.
        let fallback_chain: Vec<ID> = [
            "DejaVu Sans",
            "Noto Sans Arabic",
            "Noto Sans Devanagari",
            "Liberation Serif",
        ]
        .iter()
        .filter_map(|fam| {
            db.query(&Query {
                families: &[Family::Name(fam)],
                weight: FdbWeight::NORMAL,
                stretch: Default::default(),
                style: FdbStyle::Normal,
            })
        })
        .collect();
        FontDb {
            db: RefCell::new(db),
            web: Default::default(),
            missing: Cell::new(false),
            facts: RefCell::new(HashMap::new()),
            default_id,
            fallback_chain,
            shape_cache: RefCell::new(Lru::new(SHAPE_CACHE_TEXTS)),
            system_faces,
            system_fallback_cache: RefCell::new(HashMap::new()),
            glyphs: RefCell::new(Lru::new(GLYPH_CACHE_BYTES)),
            outlines: RefCell::new(Lru::new(OUTLINE_CACHE_BYTES)),
            resolved: RefCell::new(HashMap::new()),
            fixed: Cell::new(None),
            descriptors: Default::default(),
            ranged: Default::default(),
            covering: Default::default(),
            kerns: Default::default(),
        }
    }

    /// Register an `@font-face` (E6-M2) with these bytes under the author `family`
    /// name + weight/style. Returns `false` (and registers nothing) if the bytes are
    /// no font.
    pub fn add_face(
        &mut self,
        family: &str,
        weight: Option<u16>,
        style: Option<FontFaceStyle>,
        bytes: Vec<u8>,
    ) -> bool {
        self.add_face_with(family, weight, style, &FaceDescriptors::default(), bytes)
    }

    /// E149-M2: `add_face` with the other descriptors.
    pub fn add_face_with(
        &mut self,
        family: &str,
        weight: Option<u16>,
        style: Option<FontFaceStyle>,
        more: &FaceDescriptors,
        bytes: Vec<u8>,
    ) -> bool {
        let (family, descriptors) = (family.to_string(), more.clone());
        let (src, raw) = (Vec::new(), Vec::new());
        let rule = FontFaceRule { family, src, weight, style, descriptors, raw };
        let face = self.add(rule, Some(bytes));
        self.change(face, &mut |f| f.shown = true);
        self.faces().iter().any(|f| f.number == face && f.state == FaceState::Loaded)
    }

    /// Put a face of `rule` into the matcher, with its font if that is loaded.
    pub(crate) fn register(&self, rule: &FontFaceRule, file: Option<(Source, u32)>) -> ID {
        let more = &rule.descriptors;
        let width = more.stretch.map_or(100.0, |(from, to)| 100f32.clamp(from, to));
        let family = web_family(rule);
        let (source, index) = file.unwrap_or_else(|| (Source::Binary(Arc::new([])), 0));
        let id = Arc::make_mut(&mut self.db.borrow_mut()).push_face_info(FaceInfo {
            id: ID::dummy(),
            source,
            index,
            families: vec![(family.clone(), Language::English_UnitedStates)],
            post_script_name: family,
            style: match rule.style {
                Some(FontFaceStyle::Italic) => FdbStyle::Italic,
                Some(FontFaceStyle::Oblique) => FdbStyle::Oblique,
                _ => FdbStyle::Normal,
            },
            weight: FdbWeight(rule.weight.unwrap_or(400)),
            stretch: width_class(width),
            monospaced: false,
        });
        if *more != FaceDescriptors::default() {
            self.descriptors.borrow_mut().insert(id, Rc::new(more.clone()));
        }
        id
    }

    /// The faces are these now, in the order they were defined.
    pub(crate) fn registered<'a>(&self, rules: impl Iterator<Item = &'a FontFaceRule>) {
        let mut ranged = self.ranged.borrow_mut();
        ranged.clear();
        for rule in rules.filter(|r| !r.descriptors.unicode_range.is_empty()) {
            let family = rule.family.trim().to_ascii_lowercase();
            let at = ranged.iter().position(|r| r.0 == family).unwrap_or_else(|| {
                ranged.push((family, Vec::new()));
                ranged.len() - 1
            });
            let (range, name) = (&rule.descriptors.unicode_range, web_family(rule));
            if !ranged[at].1.iter().any(|r| r.1 == name) {
                ranged[at].1.insert(0, (range.clone(), name));
            }
        }
        // What was found and shaped may be of another face now.
        self.shape_cache.borrow_mut().clear();
        self.resolved.borrow_mut().clear(); // E94-M4
        self.covering.borrow_mut().clear();
    }

    pub(crate) fn unregister(&self, id: ID) {
        Arc::make_mut(&mut self.db.borrow_mut()).remove_face(id);
        self.descriptors.borrow_mut().remove(&id);
        self.facts.borrow_mut().remove(&id);
        self.kerns.borrow_mut().retain(|k, _| k.0 != id);
    }

    /// Resolve the matched face id for a query, delegating the CSS match to
    /// fontdb. Falls back to the vendored default on a miss.
    /// E152-M3: one that is not loaded is asked for; until then it is the default.
    fn resolve_id(&self, q: &FontQuery) -> ID {
        let id = self.find_id(q);
        match self.web.borrow_mut().asks(id) {
            true => {
                self.missing.set(true);
                self.default_id
            }
            false => id,
        }
    }

    /// The face for `q`, loaded or not.
    pub(crate) fn find_id(&self, q: &FontQuery) -> ID {
        // E94-M4: memoised; the `&[String]` lookup allocates nothing on a hit.
        let wk = (q.weight.0, q.style, extra(q, FONT_STRETCH).unwrap_or(100.0).to_bits());
        if let Some(&id) = self
            .resolved
            .borrow()
            .get(&wk)
            .and_then(|m| m.get(q.family))
        {
            return id;
        }
        let id = self.resolve_id_uncached(q);
        let mut r = self.resolved.borrow_mut();
        r.entry(wk).or_default().insert(q.family.to_vec(), id);
        id
    }

    fn resolve_id_uncached(&self, q: &FontQuery) -> ID {
        // Lowercased copies of the requested NAME families, owned so the
        // borrowed `Family::Name` entries below can reference them. Generics map
        // to their own Family variant and need no lowercased copy.
        let lowered: Vec<String> = q
            .family
            .iter()
            .filter(|name| !is_generic(name))
            .map(|name| name.to_ascii_lowercase())
            .collect();
        // E158-M1: the case of an installed family does not matter, either.
        let installed: Vec<Option<String>> = lowered
            .iter()
            .map(|low| {
                let db = self.db.borrow();
                let mut names = db.faces().flat_map(|f| &f.families);
                names.find(|(n, _)| n.eq_ignore_ascii_case(low)).map(|n| n.0.clone())
            })
            .collect();
        // Build the borrowed Family list: per requested family, a generic keyword
        // maps to its Family variant (so fontdb's set_*_family applies); a real
        // name pushes BOTH the original (exact-case system-font match) AND the
        // lowercased variant (matches @font-face faces indexed by normalized key).
        let mut lowered_iter = lowered.iter().zip(&installed);
        let mut families: Vec<Family> = Vec::with_capacity(q.family.len() * 2);
        for name in q.family {
            match name.to_ascii_lowercase().as_str() {
                "serif" | "cursive" | "fantasy" => families.push(Family::Serif),
                "sans-serif" => families.push(Family::SansSerif),
                // (fontconfig knows "sans", too, which pages take for a generic family.)
                "system-ui" | "sans" => families.push(Family::Fantasy),
                "monospace" => families.push(Family::Monospace),
                _ => {
                    // Paired lowercased copy (built in the same name order).
                    let (low, installed) = lowered_iter.next().expect("one lowered per name family");
                    // E149-M2: `@font-face` before an installed font of the name.
                    families.push(Family::Name(low.as_str()));
                    families.extend(installed.as_deref().map(Family::Name));
                    families.extend(metric_twin(low).map(Family::Name));
                }
            }
        }
        // None of them, or no `font-family` (E158-M1: as Chrome).
        families.push(Family::Serif);

        self.db
            .borrow()
            .query(&Query {
                families: &families,
                weight: FdbWeight(q.weight.0),
                stretch: width_class(extra(q, FONT_STRETCH).unwrap_or(100.0)),
                style: match q.style {
                    FontStyle::Normal => FdbStyle::Normal,
                    FontStyle::Italic => FdbStyle::Italic,
                    FontStyle::Oblique => FdbStyle::Oblique,
                },
            })
            .unwrap_or(self.default_id)
    }

    /// Run `read` on face `id`, or on the default face when `id` cannot be
    /// read (E104-M3).
    fn with_face<R>(&self, id: ID, read: impl Fn(&Face) -> R) -> R {
        let on = |id| {
            let face = |bytes: &[u8], index| {
                unharmed(|| Face::parse(bytes, index).ok().map(|f| read(&f)))
            };
            self.db.borrow().with_face_data(id, face).flatten()
        };
        on(id)
            .or_else(|| on(self.default_id))
            .expect("the vendored default face parses")
    }

    fn described(&self, id: ID) -> Option<Rc<FaceDescriptors>> {
        self.descriptors.borrow().get(&id).cloned()
    }

    fn facts(&self, id: ID) -> FaceFacts {
        if let Some(&facts) = self.facts.borrow().get(&id) {
            return facts;
        }
        let facts = self.with_face(id, |f| FaceFacts {
            units_per_em: f.units_per_em() as f32,
            ascender: f.ascender() as f32,
            descender: f.descender() as f32,
            line_gap: f.line_gap() as f32,
            x_height: f.x_height().map(|v| v as f32).filter(|v| *v > 0.0),
            cap_height: f.capital_height().map(f32::from).filter(|v| *v > 0.0)
                .or_else(|| f.glyph_index('H').and_then(|g| f.glyph_bounding_box(g)).map(|b| f32::from(b.y_max))),
            x_top: f.glyph_index('x').and_then(|g| f.glyph_bounding_box(g)).map(|b| f32::from(b.y_max)),
            upright: !f.is_italic() && !f.is_oblique(),
            avg_char_width: {
                let os2 = f.raw_face().table(rustybuzz::ttf_parser::Tag::from_bytes(b"OS/2"));
                let avg = os2.and_then(|t| Some(i16::from_be_bytes([*t.get(2)?, *t.get(3)?])));
                f32::from(avg.filter(|&w| w > 0).unwrap_or(f.units_per_em() as i16 / 2))
            },
            max_char_width: {
                let all = f.global_bounding_box();
                f32::from(all.x_max) - f32::from(all.x_min)
            },
            large: f.raw_face().data.len() > LARGE_FACE_BYTES,
            axes: {
                let all = f.variation_axes().into_iter();
                let has = |tag: &[u8; 4]| all.clone().any(|a| a.tag.to_bytes() == *tag);
                Axes {
                    any: f.is_variable(),
                    wght: has(b"wght"),
                    slnt: has(b"slnt"),
                    ital: has(b"ital"),
                }
            },
            small_caps: {
                let mut of = f.tables().gsub.into_iter().flat_map(|g| g.features);
                of.any(|x| matches!(&x.tag.to_bytes(), b"smcp" | b"pcap"))
            },
        });
        self.facts.borrow_mut().insert(id, facts);
        facts
    }

    /// Whether face `id` maps `c` to a glyph.
    fn has_glyph(&self, id: ID, c: char) -> bool {
        self.with_face(id, |f| f.glyph_index(c).is_some())
    }

    /// Shape `text` with the resolved face via rustybuzz (E10-M1): runs the
    /// face's GSUB/GPOS (Latin kerning + standard ligatures) and returns the
    /// glyph run in visual order. Direction/script are INFERRED from `text`
    /// (E10-M2): Latin/Common stays LTR (byte-identical to M1); strong-RTL text
    /// (Arabic/Hebrew) shapes RTL with the right script so joining/ligatures
    /// apply and rustybuzz returns glyphs in visual (L→R) order with clusters
    /// DECREASING. Layout passes LOGICAL-order text (no pre-reversal).
    ///
    /// Per-cluster letter/word-spacing (`extra_spacing`) is folded into each
    /// glyph that STARTS a new cluster, so `Σ x_advance == Σ(face advances) +
    /// extra_spacing(text, q)` even when ligatures collapse chars into one
    /// cluster. The per-cluster byte extent is computed direction-aware (LTR
    /// clusters increase, RTL decrease) so each cluster's spacing lands once.
    ///
    /// Falls back to a per-char path if the face data is missing or
    /// rustybuzz can't parse it, so shaping never panics.
    fn shape_uncached(&self, text: &str, q: &FontQuery) -> Vec<ShapedGlyph> {
        #[cfg(test)]
        SHAPE_UNCACHED_CALLS.with(|c| c.set(c.get() + 1));
        if !self.ranged(q) {
            return self.shape_in(text, q);
        }
        // What a generic family has, no family after it is asked for.
        if q.family.first().is_some_and(|f| is_generic(f)) {
            let (all, first) = (self.shape_in(text, q), self.resolve_id(q));
            if all.iter().all(|g| g.face == first && g.glyph_id != 0) {
                return all;
            }
        }
        // E149-M2: each stretch of characters with the faces that are for them.
        let mut runs: Vec<(usize, Covering)> = Vec::new();
        for (at, c) in text.char_indices() {
            // What modifies the character before it stays with it.
            let joins = matches!(c, '\u{300}'..='\u{36F}' | '\u{200D}' | '\u{FE00}'..='\u{FE0F}');
            if runs.is_empty() || !joins {
                let covering = self.covering(c);
                if runs.last().is_none_or(|r| r.1 != covering) {
                    runs.push((at, covering));
                }
            }
        }
        let ends: Vec<usize> = runs.iter().skip(1).map(|r| r.0).chain([text.len()]).collect();
        let mut parts: Vec<Vec<ShapedGlyph>> = runs
            .iter()
            .zip(ends)
            .map(|((from, covering), to)| {
                let feats = Self::features_in(q, text, *from, to);
                let q = FontQuery { family: &self.families_for(covering, q.family), features: &feats, ..*q };
                let mut part = self.shape_in(&text[*from..to], &q);
                part.iter_mut().for_each(|g| g.cluster += from);
                part
            })
            .collect();
        if is_rtl_run(text) {
            parts.reverse();
        }
        parts.concat()
    }

    /// Whether `q` names a family with a `unicode-range`.
    fn ranged(&self, q: &FontQuery) -> bool {
        let named = |r: &str| q.family.iter().any(|f| f.trim().eq_ignore_ascii_case(r));
        self.ranged.borrow().iter().any(|r| named(&r.0))
    }

    pub(crate) fn covering(&self, c: char) -> Covering {
        let find = || {
            let each = |(i, of): (usize, &(String, Vec<(CodePoints, String)>))| {
                let c = u32::from(c);
                let has = |r: &(CodePoints, _)| r.0.iter().any(|r| (r.0..=r.1).contains(&c));
                let all = of.1.iter().enumerate().filter(|(_, r)| has(r)).map(|(k, _)| (i, k));
                all.collect::<Vec<_>>()
            };
            self.ranged.borrow().iter().enumerate().flat_map(each).collect()
        };
        self.covering.borrow_mut().entry(c).or_insert_with(find).clone()
    }

    /// E149-M2: `family` with the faces of each that `covering` has before it.
    pub(crate) fn families_for(&self, covering: &Covering, family: &[String]) -> Vec<String> {
        let mut out = Vec::new();
        let ranged = self.ranged.borrow();
        for name in family {
            let is = |i: usize| ranged[i].0.eq_ignore_ascii_case(name.trim());
            let of = covering.iter().filter(|c| is(c.0));
            out.extend(of.map(|&(i, k)| ranged[i].1[k].1.clone()));
            out.push(name.clone());
        }
        out
    }

    /// E152-M3: the face of the family `name` for `q`; `None` if there is no such family.
    fn named(&self, name: &String, q: &FontQuery) -> Option<ID> {
        let q = FontQuery { family: std::slice::from_ref(name), ..*q };
        let is = |n: &str| {
            n.eq_ignore_ascii_case(name) || metric_twin(&name.to_ascii_lowercase()) == Some(n)
        };
        let there = |id| {
            let db = self.db.borrow();
            db.face(id).is_some_and(|f| f.families.iter().any(|n| is(&n.0)))
        };
        (is_generic(name) || there(self.find_id(&q))).then(|| self.resolve_id(&q))
    }

    /// E152-M3: whether the family `name` has `c`, or is asked for to see.
    pub(crate) fn has_or_waits(&self, name: &String, q: &FontQuery, c: char) -> bool {
        self.missing.set(false);
        self.named(name, q).is_some_and(|id| self.missing.get() || self.has_glyph(id, c))
    }

    /// The first available font (CSS Fonts 4 §5.2): the first one for a space.
    pub(crate) fn first_available(&self, q: &FontQuery) -> ID {
        match self.ranged(q) {
            true => {
                let family = self.families_for(&self.covering(' '), q.family);
                self.resolve_id(&FontQuery { family: &family, ..*q })
            }
            false => self.resolve_id(q),
        }
    }

    /// E149-M1: `text` with smaller capitals for its small letters, or, `all`, for
    /// everything.
    fn shape_small_caps(&self, text: &str, q: &FontQuery, all: bool) -> Vec<ShapedGlyph> {
        let features: Vec<_> = q.features.iter().filter(|f| f.0 != SMALL_CAPS).copied().collect();
        let mut runs: Vec<(bool, String, Vec<usize>)> = Vec::new();
        for (at, c) in text.char_indices() {
            let joins = matches!(c, '\u{300}'..='\u{36F}');
            let small = match runs.last() {
                Some(last) if joins => last.0,
                _ => all || c.is_lowercase() && !c.to_uppercase().eq([c]),
            };
            if runs.last().is_none_or(|r| r.0 != small) {
                runs.push((small, String::new(), Vec::new()));
            }
            let (_, run, from) = runs.last_mut().expect("just pushed");
            match small {
                true => run.extend(c.to_uppercase()),
                false => run.push(c),
            }
            from.resize(run.len(), at);
        }
        let mut out = Vec::new();
        for (small, run, from) in runs {
            let by = if small { SMALL_CAPS_SIZE } else { 1.0 };
            let q = FontQuery { size: q.size * by, features: &features, ..*q };
            out.extend(self.shape_in(&run, &q).into_iter().map(|g| ShapedGlyph {
                cluster: from.get(g.cluster).copied().unwrap_or(text.len()),
                scale: g.scale * by,
                ..g
            }));
        }
        out
    }

    fn shape_in(&self, text: &str, q: &FontQuery) -> Vec<ShapedGlyph> {
        if text.is_empty() {
            return Vec::new();
        }
        // E118-M1: a control character is drawn as a visible glyph
        // (css-text-3 §4.1.1), U+FFFD, not what a face happens to map it to.
        // shortcut: the pieces are joined in logical order, which is visual
        // order only in LTR runs; order them by direction if RTL text with
        // control characters turns up.
        let drawn_control = |c: char| c.is_control() && !matches!(c, '\t' | '\n' | '\r' | '\x0C');
        if let Some(at) = text.find(drawn_control) {
            let next = at + text[at..].chars().next().map_or(1, char::len_utf8);
            let mut out = self.shape_in(&text[..at], q);
            for (piece, from) in [("\u{FFFD}", at), (&text[next..], next)] {
                out.extend(self.shape_in(piece, q).into_iter().map(|mut g| {
                    g.cluster += from;
                    g
                }));
            }
            return out;
        }
        let size = sane_size(q.size);
        let id = self.resolve_id(q);
        if let Some(caps) = q.features.iter().find(|f| f.0 == SMALL_CAPS) {
            if !self.facts(id).small_caps {
                return self.shape_small_caps(text, q, caps.1 == 2);
            }
        }
        // Shape inside the borrowed face bytes; the closure returns an OWNED Vec
        // so no rustybuzz borrow escapes. None ⇒ missing data / parse failure.
        let adjust = self.adjust(id, q);
        let axes = self.axes(id, &FontQuery { size: q.size * adjust, ..*q });
        let face = self.described(id);
        let own = face.as_ref().map_or(&[][..], |f| &f.features);
        let shaped = self.db.borrow().with_face_data(id, |bytes, face_index| {
            unharmed(|| {
                Self::shape_with_bytes(id, bytes, face_index, text, q, size, &axes, adjust, own)
            })
        });
        let glyphs = match shaped.flatten() {
            Some(glyphs) => glyphs,
            None => return self.shape_fallback(text, q, size),
        };
        // E10-M3: no `.notdef` → the resolved face covered every char; the run
        // is byte-identical to the M1/M2 fast path. Only when a glyph came back
        // as glyph_id 0 (missing glyph) do we reshape those source ranges with a
        // covering fallback face.
        if glyphs.iter().all(|g| g.glyph_id != 0) {
            return glyphs;
        }
        self.splice_fallback(text, q, size, glyphs, &[id])
    }

    /// Shape `text` with `q`, memoized (E11-M1). Returns a shared `Rc<[ShapedGlyph]>`;
    /// a cache hit copies no glyph data (just bumps the Rc count). Both `advance_width`
    /// (measure) and `draw_glyph_run` (paint) call this, so an identical run is shaped
    /// once. Byte-identical to the uncached result — only timing differs.
    pub fn shape(&self, text: &str, q: &FontQuery) -> Rc<[ShapedGlyph]> {
        // E94-M4: a hit allocates nothing (a measured run is looked up per layout).
        let find = |runs: &ShapedRuns| runs.iter().find(|(k, _)| k.is(q)).map(|r| r.1.clone());
        if let Some(Some(hit)) = self.shape_cache.borrow_mut().get(text, find) {
            return hit;
        }
        let key = ShapeKey {
            family: q.family.to_vec(),
            size_bits: q.size.to_bits(),
            weight: q.weight.0,
            style: q.style,
            ls_bits: q.letter_spacing.to_bits(),
            ws_bits: q.word_spacing.to_bits(),
            features: q.features.to_vec(), // E46-M1
            kerning: q.kerning,
            // E46-M3: key the variation coords by bits (f32 isn't Hash/Eq).
            variations: q
                .variations
                .iter()
                .map(|(tag, v)| (*tag, v.to_bits()))
                .collect(),
        };
        debug_assert!(key.is(q), "E94-M4: ShapeKey::is matches the key it built");
        let glyphs: Rc<[ShapedGlyph]> = self.shape_uncached(text, q).into();
        let mut cache = self.shape_cache.borrow_mut();
        let mut runs = cache.remove(text).unwrap_or_default();
        runs.push((key, glyphs.clone()));
        cache.insert(text.to_string(), runs, 1);
        glyphs
    }

    /// E10-M3: source-byte span covered by a consecutive `.notdef` run
    /// `glyphs[i..j]`. `start` = the smallest cluster in the run; `end` = the
    /// smallest cluster among ALL glyphs that is strictly greater than the run's
    /// largest cluster, or `text_len` if none. Because a contiguous run's
    /// clusters map to a contiguous byte range (true for both LTR-increasing and
    /// RTL-decreasing order), this is the exact source slice to reshape.
    fn notdef_source_span(
        glyphs: &[ShapedGlyph],
        i: usize,
        j: usize,
        text_len: usize,
    ) -> (usize, usize) {
        let run = &glyphs[i..j];
        let start = run.iter().map(|g| g.cluster).min().unwrap_or(0);
        let run_max = run.iter().map(|g| g.cluster).max().unwrap_or(0);
        let end = glyphs
            .iter()
            .map(|g| g.cluster)
            .filter(|&c| c > run_max)
            .min()
            .unwrap_or(text_len);
        (start, end)
    }

    /// E10-M3: pick a fallback face for the missing slice `slice`. Candidates are
    /// the author family-list (each family resolved on its own) followed by the
    /// vendored `fallback_chain` tail, then an installed face (E87-M3). Returns
    /// the first candidate NOT already tried whose face has a glyph for the
    /// slice's FIRST char (a cheap, stable coverage proxy). `None` if nothing
    /// new covers it.
    fn resolve_fallback(&self, slice: &str, q: &FontQuery, already_tried: &[ID]) -> Option<ID> {
        let first = slice.chars().next()?;
        self.missing.set(false);
        let named = q.family.iter().filter_map(|name| self.named(name, q));
        let candidates = named.chain(self.fallback_chain.iter().copied());
        for id in candidates {
            // E152-M3: the next is asked for when this one is there and has it not.
            if self.missing.get() {
                return None;
            }
            if already_tried.contains(&id) {
                continue;
            }
            if self.has_glyph(id, first) {
                return Some(id);
            }
        }
        // E87-M3: nothing vendored has it → an installed face that does.
        self.system_fallback(first, q)
            .filter(|id| !already_tried.contains(id))
    }

    /// E87-M3: the installed face covering `c` — the preferred families (with
    /// the requested weight/style, so bold CJK stays bold where the family has
    /// a bold face), then every installed face in `system_faces` order. Cached
    /// per (char, weight, style), misses included.
    /// shortcut: the any-face tail ignores weight/style (regular faces sort
    /// first); upgrade if real pages need bold/italic from non-preferred faces.
    fn system_fallback(&self, c: char, q: &FontQuery) -> Option<ID> {
        if self.system_faces.is_empty() {
            return None; // vendored_only(): unchanged
        }
        let key = (c, q.weight.0, q.style);
        if let Some(&hit) = self.system_fallback_cache.borrow().get(&key) {
            return hit;
        }
        let style = match q.style {
            FontStyle::Normal => FdbStyle::Normal,
            FontStyle::Italic => FdbStyle::Italic,
            FontStyle::Oblique => FdbStyle::Oblique,
        };
        let preferred = SYSTEM_FALLBACK_FAMILIES.iter().filter_map(|fam| {
            self.db.borrow().query(&Query {
                families: &[Family::Name(fam)],
                weight: FdbWeight(q.weight.0),
                stretch: Default::default(),
                style,
            })
        });
        let found = preferred
            .chain(self.system_faces.iter().copied())
            .find(|&id| self.system_face_covers(id, c));
        self.system_fallback_cache.borrow_mut().insert(key, found);
        found
    }

    /// E87-M3: whether installed face `id` can draw `c`. A cheap ttf-parser
    /// cmap check; faces without glyf/CFF outlines (colour-bitmap emoji) can't be
    /// rasterized, so they don't count.
    /// shortcut: CFF2-only (variable CFF) faces are skipped; upgrade if one is
    /// the only face covering a script.
    fn system_face_covers(&self, id: ID, c: char) -> bool {
        let cmap_hit = self.db.borrow().with_face_data(id, |bytes, index| {
            Face::parse(bytes, index).is_ok_and(|f| {
                (f.tables().glyf.is_some() || f.tables().cff.is_some())
                    && f.glyph_index(c).is_some()
            })
        });
        cmap_hit == Some(true)
    }

    /// E10-M3: reshape `text[start..end]` with face `id`, rebasing each glyph's
    /// cluster back into the full-`text` coordinate space. `None` if the span is
    /// not a char boundary (guards a panic) or the face can't be shaped; an empty
    /// span yields `Some(vec![])`.
    fn shape_slice_with(
        &self,
        id: ID,
        text: &str,
        start: usize,
        end: usize,
        q: &FontQuery,
        size: f32,
    ) -> Option<Vec<ShapedGlyph>> {
        let slice = text.get(start..end)?;
        if slice.is_empty() {
            return Some(Vec::new());
        }
        let feats = Self::features_in(q, text, start, end);
        let q = &FontQuery { features: &feats, ..*q };
        let adjust = self.adjust(id, q);
        let axes = self.axes(id, &FontQuery { size: q.size * adjust, ..*q });
        let face = self.described(id);
        let own = face.as_ref().map_or(&[][..], |f| &f.features);
        let mut shaped = self
            .db
            .borrow()
            .with_face_data(id, |b, fi| {
                unharmed(|| {
                    Self::shape_with_bytes(id, b, fi, slice, q, size, &axes, adjust, own)
                })
            })
            .flatten()?;
        // Clusters from shaping the slice are slice-relative; shift them to the
        // full-text byte offsets so the painter/measurer see one coherent run.
        for g in &mut shaped {
            g.cluster += start;
        }
        Some(shaped)
    }

    /// E10-M3: walk `glyphs`, keeping covered glyphs and replacing each maximal
    /// consecutive `.notdef` run with the same source bytes reshaped through a
    /// covering fallback face. If a fallback still leaves `.notdef`, recurse with
    /// that face added to `tried` (a finite candidate set + a strictly growing
    /// `tried` guarantees termination). If no fallback covers the run (e.g. CJK
    /// with no vendored face), the original tofu glyphs are kept.
    fn splice_fallback(
        &self,
        text: &str,
        q: &FontQuery,
        size: f32,
        glyphs: Vec<ShapedGlyph>,
        tried: &[ID],
    ) -> Vec<ShapedGlyph> {
        let mut out: Vec<ShapedGlyph> = Vec::with_capacity(glyphs.len());
        let mut i = 0;
        while i < glyphs.len() {
            if glyphs[i].glyph_id != 0 {
                out.push(glyphs[i]);
                i += 1;
                continue;
            }
            // Extend over the maximal consecutive `.notdef` run [i, j).
            let mut j = i + 1;
            while j < glyphs.len() && glyphs[j].glyph_id == 0 {
                j += 1;
            }
            let (start, end) = Self::notdef_source_span(&glyphs, i, j, text.len());
            // `get` (not direct index): a span landing off a char boundary yields
            // None → keep the .notdef rather than panic (shouldn't happen, as
            // clusters are char-boundary byte offsets, but stay defensive).
            let replaced = text
                .get(start..end)
                .and_then(|slice| self.resolve_fallback(slice, q, tried))
                .and_then(|fb_id| {
                    let sub = self.shape_slice_with(fb_id, text, start, end, q, size)?;
                    if sub.is_empty() {
                        return None;
                    }
                    // The fallback face may itself miss some chars (e.g. a mixed
                    // span); recurse so a deeper face can recover those.
                    Some(if sub.iter().any(|g| g.glyph_id == 0) {
                        let mut next = tried.to_vec();
                        next.push(fb_id);
                        self.splice_fallback(text, q, size, sub, &next)
                    } else {
                        sub
                    })
                });
            match replaced {
                Some(sub) => out.extend(sub),
                // No covering face (or empty reshape) → keep the tofu as-is.
                None => out.extend_from_slice(&glyphs[i..j]),
            }
            i = j;
        }
        out
    }

    /// E237-M6: the features for the part `start..end` of `text`, with what its letters join.
    fn features_in(q: &FontQuery, text: &str, start: usize, end: usize) -> Vec<([u8; 4], u32)> {
        let beside = BESIDE.map(|tag| q.features.iter().find(|f| f.0 == tag).and_then(|f| char::from_u32(f.1)));
        let mut out: Vec<_> = q.features.iter().filter(|f| !BESIDE.contains(&f.0)).copied().collect();
        starfish_style::RunForm { half: false, beside }.cut(text, start, end).tell(&mut out);
        out
    }

    /// E46-M1: translate a `FontQuery`'s `font-feature-settings` + `font-kerning`
    /// into the whole-run `rustybuzz::Feature` list passed to `shape`. Empty when
    /// there are no settings and kerning is `auto`/`normal` (→ byte-identical to
    /// the old `&[]`). `font-kerning: none` appends `kern=0` to disable kerning.
    fn build_features(q: &FontQuery) -> Vec<rustybuzz::Feature> {
        use rustybuzz::ttf_parser::Tag;
        let mut feats = Vec::with_capacity(q.features.len() + 1);
        for (tag, value) in q.features.iter().filter(|f| f.0[0] != 0) {
            feats.push(rustybuzz::Feature::new(Tag::from_bytes(tag), *value, ..));
        }
        if q.kerning == FontKerning::None {
            feats.push(rustybuzz::Feature::new(Tag::from_bytes(b"kern"), 0, ..));
        }
        feats
    }

    /// E149-M2: the coordinates of face `id` for `q`; none when it is not variable.
    fn axes(&self, id: ID, q: &FontQuery) -> Vec<rustybuzz::Variation> {
        // Asked for each glyph drawn: most are of one face that is not variable.
        if self.fixed.get() == Some(id) {
            return Vec::new();
        }
        let has = self.facts(id).axes;
        if !has.any {
            self.fixed.set(Some(id));
            return Vec::new();
        }
        Self::build_variations(q, has, self.described(id).as_deref())
    }

    /// E46-M3 / E149-M2: the coordinates of a variable face with the axes `has`:
    /// `font-weight`, `font-stretch` and `font-style` within what the face is for,
    /// then those of `@font-face`, then those of the element; a later one counts.
    fn build_variations(
        q: &FontQuery,
        has: Axes,
        face: Option<&FaceDescriptors>,
    ) -> Vec<rustybuzz::Variation> {
        let within = |v: f32, of: Option<(f32, f32)>| of.map_or(v, |(from, to)| v.clamp(from, to));
        let stretch = extra(q, FONT_STRETCH).unwrap_or(100.0);
        let mut all = vec![
            (*b"wght", within(f32::from(q.weight.0), face.and_then(|f| f.weight))),
            (*b"wdth", within(stretch, face.and_then(|f| f.stretch))),
        ];
        // `font-optical-sizing: auto`
        if extra(q, NO_OPTICAL_SIZE).is_none() {
            all.push((*b"opsz", q.size));
        }
        let slant = face.and_then(|f| f.slant);
        if q.style != FontStyle::Normal && slant != Some((0.0, 0.0)) {
            all.push(match q.style {
                FontStyle::Italic if has.ital => (*b"ital", 1.0),
                _ => (*b"slnt", -within(extra(q, FONT_SLANT).unwrap_or(14.0), slant)),
            });
        }
        all.extend(face.iter().flat_map(|f| &f.variations));
        all.extend(q.variations.iter().filter(|v| v.0[0] != 0));
        let tag = rustybuzz::ttf_parser::Tag::from_bytes;
        all.iter().map(|(t, value)| rustybuzz::Variation { tag: tag(t), value: *value }).collect()
    }

    /// How large face `id` is drawn, by the font size: `font-size-adjust` of `q`, else
    /// `size-adjust`.
    fn adjust(&self, id: ID, q: &FontQuery) -> f32 {
        let aspect = |id| {
            let f = self.facts(id);
            f.x_height.or(f.x_top).filter(|x| *x > 0.0).map_or(0.5, |x| x / f.units_per_em)
        };
        match extra(q, SIZE_ADJUST) {
            Some(v) if v < 0.0 => aspect(self.first_available(q)) / aspect(id),
            Some(v) => v / aspect(id),
            None => self.described(id).and_then(|d| d.size_adjust).unwrap_or(1.0),
        }
        .clamp(0.0, MAX_ADJUST)
    }

    /// E88-M4: how much an upright face is slanted for `q`, whose font has nothing else.
    fn skew(&self, id: ID, q: &FontQuery) -> f32 {
        if q.style == FontStyle::Normal || extra(q, NO_OBLIQUE).is_some() {
            return 0.0;
        }
        let upright = self.db.borrow().face(id).is_some_and(|f| f.style == FdbStyle::Normal);
        let (has, face) = (self.facts(id).axes, self.described(id));
        // E149-M2: the axis does it, unless the face is said to be upright.
        let axis = has.slnt || has.ital && q.style == FontStyle::Italic;
        if !upright || axis && face.is_none_or(|f| f.slant != Some((0.0, 0.0))) {
            return 0.0;
        }
        match extra(q, FONT_SLANT) {
            Some(deg) if deg != 14.0 => deg.clamp(-60.0, 60.0).to_radians().tan(),
            _ => OBLIQUE_SKEW,
        }
    }

    /// E152-M1: whether face `id` is made bold for `q`, whose font has no bold one (CSS
    /// Fonts 4 §2.8.2, with the weights of Chrome). Its letters stay as far apart.
    // shortcut: not in text of an SVG or a canvas, nor where text is stroked; give
    // `glyph_outline` such outlines when a page needs that.
    fn bold(&self, id: ID, q: &FontQuery) -> bool {
        if q.weight.0 < 600 || extra(q, NO_BOLD).is_some() {
            return false;
        }
        match self.described(id).and_then(|f| f.weight) {
            Some((_, most)) => most < 600.0,
            None if self.facts(id).axes.wght => false,
            None => self.db.borrow().face(id).is_some_and(|f| f.weight.0 < 600),
        }
    }

    /// Build a short-lived rustybuzz face over `bytes` and shape `text` with the
    /// direction/script inferred from the text, scaling design-unit positions to
    /// px and folding in per-cluster spacing. `None` if the bytes don't parse as
    /// a rustybuzz face.
    #[allow(clippy::too_many_arguments)]
    fn shape_with_bytes(
        id: ID,
        bytes: &[u8],
        face_index: u32,
        text: &str,
        q: &FontQuery,
        size: f32,
        axes: &[rustybuzz::Variation],
        adjust: f32,
        own: &[([u8; 4], u32)], // E152-M1: the features of the face
    ) -> Option<Vec<ShapedGlyph>> {
        let mut face = rustybuzz::Face::from_slice(bytes, face_index)?;
        // E46-M3: apply the variable-font axes BEFORE shaping.
        if !axes.is_empty() {
            face.set_variations(axes);
        }
        let upem = face.units_per_em();
        // Same numeric formula as fontdue's advance (px / upem * advance), so
        // forcing this scale keeps measure == paint with the old per-char path.
        let scale = if upem > 0 { size * adjust / upem as f32 } else { 0.0 };

        let mut buffer = rustybuzz::UnicodeBuffer::new();
        buffer.push_str(text);
        // E10-M2: infer direction/script from the text. Latin/Common stays LTR
        // (byte-identical to M1); strong-RTL text (Arabic/Hebrew) becomes RTL with
        // the right script, so joining/ligatures apply and rustybuzz returns
        // glyphs in visual (L→R) order with clusters DECREASING.
        buffer.guess_segment_properties();
        // E237-M6
        for (tag, c) in q.features {
            let c = char::from_u32(*c).unwrap_or(' ').to_string();
            match BESIDE.iter().position(|b| b == tag) {
                Some(0) => buffer.set_pre_context(&c),
                Some(_) => buffer.set_post_context(&c),
                None => {}
            }
        }
        if only_arabic_digits(text) {
            buffer.set_direction(rustybuzz::Direction::LeftToRight);
        }
        // E46-M1: build the OpenType feature list. `font-feature-settings` pairs
        // apply to the whole run (range `..`); `font-kerning: none` appends an
        // explicit `kern` off so the shaper disables kerning. With no settings and
        // kerning auto/normal the list is empty → byte-identical to `&[]`.
        let mut features = Self::build_features(q);
        let own = own.iter().map(|f| {
            rustybuzz::Feature::new(rustybuzz::ttf_parser::Tag::from_bytes(&f.0), f.1, ..)
        });
        features.splice(0..0, own);
        let glyphs = rustybuzz::shape(&face, &features, buffer);
        // guess_segment_properties consumes the buffer into shape(), so recompute
        // the run direction from the text for the per-cluster extent math below.
        let rtl = is_rtl_run(text);

        let infos = glyphs.glyph_infos();
        let positions = glyphs.glyph_positions();
        let mut out = Vec::with_capacity(infos.len());
        for (i, (info, pos)) in infos.iter().zip(positions).enumerate() {
            let cluster = info.cluster as usize;
            // Spacing belongs to the glyph that STARTS a cluster; glyphs
            // continuing the same cluster (ligature parts) get 0.
            let prev_cluster = if i == 0 {
                usize::MAX
            } else {
                infos[i - 1].cluster as usize
            };
            let spacing = if cluster != prev_cluster {
                // A cluster's source-byte extent is [cluster, next_larger_cluster):
                let next = if rtl {
                    // RTL: clusters decrease visually; this cluster's byte extent
                    // ends at the smallest cluster strictly greater than it.
                    infos
                        .iter()
                        .map(|n| n.cluster as usize)
                        .filter(|&c| c > cluster)
                        .min()
                        .unwrap_or(text.len())
                } else {
                    // LTR (M1 behavior): next differing cluster among following glyphs.
                    infos[i + 1..]
                        .iter()
                        .map(|n| n.cluster as usize)
                        .find(|&c| c != cluster)
                        .unwrap_or(text.len())
                };
                // Clusters are byte offsets; `get` (not direct index) so a
                // cluster landing off a char boundary can't panic — it just
                // skips spacing for that glyph (never happens for LTR Latin).
                text.get(cluster..next)
                    .map_or(0.0, |s| starfish_layout::extra_spacing(s, q))
            } else {
                0.0
            };
            out.push(ShapedGlyph {
                face: id,
                // OpenType glyph indices are u16; rustybuzz's u32 always fits.
                glyph_id: info.glyph_id as u16,
                x_advance: pos.x_advance as f32 * scale + spacing,
                x_offset: pos.x_offset as f32 * scale,
                y_offset: pos.y_offset as f32 * scale,
                cluster,
                scale: adjust,
            });
        }
        Some(out)
    }

    /// Per-char fallback used when rustybuzz can't read the face: one glyph per
    /// char (no kerning/ligatures) of the face painting will use instead. Keeps
    /// the same advance formula + per-char spacing so measure == paint still
    /// holds.
    fn shape_fallback(&self, text: &str, q: &FontQuery, size: f32) -> Vec<ShapedGlyph> {
        let id = self.resolve_id(q);
        self.with_face(id, |f| {
            let scale = size / f.units_per_em() as f32;
            let glyph = |(byte, c): (usize, char)| {
                let glyph = f.glyph_index(c).unwrap_or_default();
                let advance = f.glyph_hor_advance(glyph).unwrap_or(0) as f32;
                let spacing = starfish_layout::extra_spacing(c.encode_utf8(&mut [0; 4]), q);
                ShapedGlyph {
                    face: id,
                    glyph_id: glyph.0,
                    x_advance: scale * advance + spacing,
                    x_offset: 0.0,
                    y_offset: 0.0,
                    cluster: byte,
                    scale: 1.0,
                }
            };
            text.char_indices().map(glyph).collect()
        })
    }

    /// Total advance width of `text` for the resolved face at `q.size` px,
    /// defined AS the sum of the shaped run's x_advances (which already fold in
    /// kerning/GPOS + per-cluster spacing) so it equals the painter's pen walk
    /// by construction.
    pub fn advance_width(&self, text: &str, q: &FontQuery) -> f32 {
        self.shape(text, q).iter().map(|g| g.x_advance).sum()
    }

    /// E158-M3: see `TextMeasurer::kern`.
    fn kern(&self, a: char, spaced: bool, b: char, q: &FontQuery) -> f32 {
        // shortcut: Latin, Greek, Cyrillic and punctuation; other scripts when a page
        // needs them (their letters join, or there are very many pairs).
        let kerns = |c| matches!(c, ' '..='\u{2ff}' | '\u{370}'..='\u{58f}' | '\u{1e00}'..='\u{2bff}');
        if q.kerning == FontKerning::None || !kerns(a) || !kerns(b) {
            return 0.0;
        }
        let id = self.resolve_id(q);
        let mut hasher = std::hash::DefaultHasher::new();
        (q.weight.0, q.features).hash(&mut hasher);
        q.variations.iter().for_each(|(tag, v)| (tag, v.to_bits()).hash(&mut hasher));
        let how = hasher.finish();
        let pair = |a: char, b: char| {
            let measure = || {
                let features = [&[(*b"liga", 0), (*b"clig", 0)], q.features].concat();
                let q = FontQuery { letter_spacing: 0.0, word_spacing: 0.0, features: &features, ..*q };
                let width = |t: String| self.shape_uncached(&t, &q).iter().map(|g| g.x_advance).sum::<f32>();
                (width(format!("{a}{b}")) - width(a.into()) - width(b.into())) / q.size.max(1.0)
            };
            if let Some(&k) = self.kerns.borrow().get(&(id, a, b, how)) {
                return k;
            }
            let k = measure();
            self.kerns.borrow_mut().insert((id, a, b, how), k);
            k
        };
        q.size * if spaced { pair(a, ' ') + pair(' ', b) } else { pair(a, b) }
    }

    /// E235-M3: see `TextMeasurer::script_baselines`.
    pub fn script_baselines(&self, q: &FontQuery) -> (f32, f32) {
        let id = self.first_available(q);
        let m = self.face_metrics(id, q);
        let size = sane_size(q.size) * self.adjust(id, q);
        let own = self.db.borrow().with_face_data(id, |bytes, index| unharmed(|| {
            let face = Face::parse(bytes, index).ok()?;
            let table = face.raw_face().table(rustybuzz::ttf_parser::Tag::from_bytes(b"BASE"))?;
            let [hang, ideo] = [b"hang", b"ideo"].map(|t| base_coord(table, t));
            Some([hang, ideo].map(|v| v.map(|v| v * size / f32::from(face.units_per_em()))))
        }));
        let [hang, ideo] = own.flatten().unwrap_or_default();
        (hang.unwrap_or(m.ascent * 0.8), ideo.unwrap_or(-m.descent))
    }

    /// E235-M3: see `TextMeasurer::ink`.
    fn ink(&self, text: &str, q: &FontQuery) -> Option<[f32; 4]> {
        let (mut pen, mut ink) = (0.0, None);
        for g in self.shape(text, q).iter() {
            if let Some(path) = self.glyph_outline(g.face, g.glyph_id, &g.query(q)) {
                let (b, x) = (path.bounds(), pen + g.x_offset);
                let own = [x + b.left(), b.top() - g.y_offset, x + b.right(), b.bottom() - g.y_offset];
                ink = Some(starfish_layout::around(ink, own));
            }
            pen += g.x_advance;
        }
        ink
    }

    /// Ascent/descent (both positive, pointing away from the baseline) for one
    /// line of the resolved face, from its horizontal line metrics.
    pub fn line_metrics(&self, q: &FontQuery) -> LineMetrics {
        self.face_metrics(self.first_available(q), q)
    }

    /// E216-M3: how far below the baseline the font has its underline, and how thick.
    pub(crate) fn underline(&self, q: &FontQuery) -> Option<(f32, f32)> {
        let id = self.first_available(q);
        let axes = self.axes(id, q);
        let size = sane_size(q.size) * self.adjust(id, q);
        self.db.borrow().with_face_data(id, |bytes, index| unharmed(|| {
            let mut f = Face::parse(bytes, index).ok()?;
            axes.iter().for_each(|v| _ = f.set_variation(v.tag, v.value));
            let (m, scale) = (f.underline_metrics()?, size / f32::from(f.units_per_em().max(1)));
            Some((-f32::from(m.position) * scale, f32::from(m.thickness) * scale))
        })).flatten()
    }

    /// E108-M7: see `TextMeasurer::fallback_metrics`.
    fn fallback_metrics(&self, text: &str, q: &FontQuery) -> Vec<LineMetrics> {
        let mut seen = vec![self.first_available(q)];
        for g in self.shape(text, q).iter() {
            if !seen.contains(&g.face) {
                seen.push(g.face);
            }
        }
        seen[1..].iter().map(|&id| self.face_metrics(id, q)).collect()
    }

    fn face_metrics(&self, id: ID, q: &FontQuery) -> LineMetrics {
        let facts = self.facts(id);
        let face = self.described(id);
        let size = sane_size(q.size) * self.adjust(id, q);
        let scale = size / facts.units_per_em;
        // E149-M2: `ascent-override` and the like are parts of the font size.
        let metrics = face.map_or([None; 3], |f| f.metrics);
        let [ascent, descent, gap] = metrics.map(|v| v.map(|v| v.min(MAX_ADJUST)));
        LineMetrics {
            // E108-M4: whole pixels, as browsers do: lines of `line-height:
            // normal` then start on whole pixels.
            ascent: ascent.map_or(facts.ascender * scale, |v| v * size).round(),
            // font descent is negative
            descent: descent.map_or(-facts.descender * scale, |v| v * size).round(),
            line_gap: gap.map_or(facts.line_gap * scale, |v| v * size).round().max(0.0),
            // E108-M4: a font that does not say has its "x" measured, which hinting
            // makes whole pixels high in browsers.
            // shortcut: where it rounds up is that of DejaVu Sans; read the font's
            // hints when another such font matters.
            x_height: match (facts.x_height, facts.x_top) {
                (Some(v), _) => v * scale,
                (None, Some(v)) if facts.upright => (v * scale - 0.125).ceil(),
                (None, Some(v)) => v * scale,
                (None, None) => 0.5 * size,
            },
            cap_height: facts.cap_height.map_or(0.7 * size, |v| v * scale),
            // E159-M1: only up, as Chrome.
            avg_char_width: (facts.avg_char_width * scale).round().max(facts.avg_char_width * scale),
            max_char_width: (facts.max_char_width * scale).round(),
        }
    }

    /// Rasterize one char with the resolved face. Whitespace yields an empty mask
    /// (width == 0) but a real advance.
    pub fn rasterize_glyph(&self, ch: char, q: &FontQuery) -> GlyphBitmap {
        self.with_face(self.resolve_id(q), |f| {
            let glyph = f.glyph_index(ch).unwrap_or_default();
            crate::glyph::rasterize(f, glyph.0, sane_size(q.size))
        })
    }

    /// Rasterize one glyph by its font glyph index (E10-M1), so the painter can
    /// draw the exact glyphs rustybuzz shaped (ligatures, substitutions) rather
    /// than re-mapping chars. Mirrors `rasterize_glyph` but by index. The glyph
    /// index is resolved against `face` (the `ShapedGlyph.face` it was shaped
    /// with) — NOT re-resolved from `q` — so font-fallback glyphs (E10-M3) read
    /// the correct face rather than indexing the primary face out of bounds.
    ///
    /// E88-M4: an italic / oblique request on an upright face is sheared
    /// (synthetic oblique), and a large face is read per glyph; both go
    /// through `outline_bitmap` and are cached. Advances are untouched.
    ///
    /// E94-M4: every glyph is cached (shared `Rc`, no copy per draw), so a
    /// repaint rasterises nothing it drew before.
    pub fn rasterize_indexed_glyph(
        &self,
        face: ID,
        glyph_id: u16,
        q: &FontQuery,
    ) -> Rc<GlyphBitmap> {
        let (skew, axes) = (self.skew(face, q), self.axes(face, q));
        let look: Look = axes.iter().map(|v| (v.tag.to_bytes(), v.value.to_bits())).collect();
        let bold = self.bold(face, q);
        let key = (face, glyph_id, sane_size(q.size).to_bits(), (skew.to_bits(), bold), look);
        if let Some(hit) = self.glyphs.borrow_mut().get(&key, Rc::clone) {
            return hit;
        }
        let bm = Rc::new(if skew != 0.0 || bold || self.facts(face).large {
            self.outline_bitmap(face, glyph_id, q, skew, bold)
        } else {
            self.with_face(face, |f| {
                // E149-M2: the outline and the advance of its coordinates.
                let mut f = f.clone();
                axes.iter().for_each(|v| _ = f.set_variation(v.tag, v.value));
                crate::glyph::rasterize(&f, glyph_id, sane_size(q.size))
            })
        });
        let cost = bm.coverage.len() + GLYPH_ENTRY_BYTES;
        self.glyphs.borrow_mut().insert(key, bm.clone(), cost);
        bm
    }

    /// E88-M4: fill glyph `glyph_id`'s ttf-parser outline with tiny-skia into
    /// the same mask layout `glyph::rasterize` produces, sheared right by `skew`
    /// per px above the baseline. A glyph without an outline
    /// (space) yields an empty mask with its advance.
    /// E152-M1: `bold`: with stems a 24th of the size thicker, as FreeType makes them.
    fn outline_bitmap(
        &self,
        face: ID,
        glyph_id: u16,
        q: &FontQuery,
        skew: f32,
        bold: bool,
    ) -> GlyphBitmap {
        let size = sane_size(q.size);
        let advance = self
            .db
            .borrow()
            .with_face_data(face, |bytes, index| {
                let f = Face::parse(bytes, index).ok()?;
                let adv = f.glyph_hor_advance(GlyphId(glyph_id))?;
                Some(adv as f32 * size / f.units_per_em() as f32)
            })
            .flatten()
            .unwrap_or(0.0);
        // Screen y is down, so x' = x - skew * y leans the top to the right.
        let shear = tiny_skia::Transform::from_row(1.0, 0.0, -skew, 1.0, 0.0, 0.0);
        let mask = self
            .glyph_outline(face, glyph_id, q)
            .and_then(|p| (*p).clone().transform(shear))
            .and_then(|path| {
                let extra = size / 24.0;
                let line = tiny_skia::Stroke { width: extra, ..Default::default() };
                let around = if bold { path.stroke(&line, 1.0) } else { None };
                let b = around.as_ref().unwrap_or(&path).bounds();
                // The left and lower edges stay where they are.
                let by = if around.is_some() { extra / 2.0 } else { 0.0 };
                let (left, top) = ((b.left() + by).floor(), (b.top() - by).floor());
                let w = ((b.right() + by).ceil() - left) as u32;
                let h = ((b.bottom() - by).ceil() - top) as u32;
                if !crate::glyph::reasonable(w as usize, h as usize, path.len()) {
                    return None; // E152-M2
                }
                let mut mask = tiny_skia::Mask::new(w, h)?;
                let at = tiny_skia::Transform::from_translate(by - left, -by - top);
                for path in [Some(&path), around.as_ref()].into_iter().flatten() {
                    mask.fill_path(path, tiny_skia::FillRule::Winding, true, at);
                }
                Some((left as i32, -top as i32, mask))
            });
        match mask {
            Some((left, top, mask)) => GlyphBitmap {
                width: mask.width() as usize,
                height: mask.height() as usize,
                left,
                top,
                advance,
                coverage: mask.data().to_vec(),
            },
            None => GlyphBitmap {
                width: 0,
                height: 0,
                left: 0,
                top: 0,
                advance,
                coverage: Vec::new(),
            },
        }
    }

    /// E20-M3: build the filled outline of one glyph as a `tiny_skia::Path`, in
    /// device pixels with the baseline at y=0 and the pen origin at x=0 (the
    /// caller translates by the pen + baseline). Scaled by `q.size / upem` and
    /// y-flipped (font y-up → screen y-down). `None` if the glyph has no outline
    /// (e.g. space) or the face can't be parsed as a ttf-parser face. Used by the
    /// canvas text path so glyph runs honour the CTM/clip/gradient uniformly.
    pub fn glyph_outline(&self, face: ID, glyph_id: u16, q: &FontQuery) -> Option<Rc<tiny_skia::Path>> {
        let size = sane_size(q.size);
        let axes = self.axes(face, q);
        let look: Look = axes.iter().map(|v| (v.tag.to_bytes(), v.value.to_bits())).collect();
        let key = (face, glyph_id, size.to_bits(), look);
        if let Some(hit) = self.outlines.borrow_mut().get(&key, Clone::clone) {
            return hit;
        }
        let path = self
            .db
            .borrow()
            .with_face_data(face, |bytes, face_index| unharmed(|| {
                let mut f = Face::parse(bytes, face_index).ok()?;
                axes.iter().for_each(|v| _ = f.set_variation(v.tag, v.value));
                let upem = f.units_per_em();
                if upem == 0 {
                    return None;
                }
                let scale = size / upem as f32;
                let mut builder = OutlinePathBuilder {
                    pb: PathBuilder::new(),
                    scale,
                };
                f.outline_glyph(GlyphId(glyph_id), &mut builder)?;
                builder.pb.finish()
            }))
            .flatten()
            .map(Rc::new);
        let bytes = path.as_ref().map_or(0, |p| p.points().len() * 8 + p.verbs().len());
        self.outlines.borrow_mut().insert(key, path.clone(), bytes + GLYPH_ENTRY_BYTES);
        path
    }
}

use tiny_skia::PathBuilder;

/// Adapts ttf-parser's `OutlineBuilder` to a `tiny_skia::PathBuilder`, scaling
/// design units to px and y-flipping (font y-up → screen y-down) so the baseline
/// sits at y=0.
struct OutlinePathBuilder {
    pb: PathBuilder,
    scale: f32,
}

impl rustybuzz::ttf_parser::OutlineBuilder for OutlinePathBuilder {
    fn move_to(&mut self, x: f32, y: f32) {
        self.pb.move_to(x * self.scale, -y * self.scale);
    }
    fn line_to(&mut self, x: f32, y: f32) {
        self.pb.line_to(x * self.scale, -y * self.scale);
    }
    fn quad_to(&mut self, x1: f32, y1: f32, x: f32, y: f32) {
        self.pb.quad_to(
            x1 * self.scale,
            -y1 * self.scale,
            x * self.scale,
            -y * self.scale,
        );
    }
    fn curve_to(&mut self, x1: f32, y1: f32, x2: f32, y2: f32, x: f32, y: f32) {
        self.pb.cubic_to(
            x1 * self.scale,
            -y1 * self.scale,
            x2 * self.scale,
            -y2 * self.scale,
            x * self.scale,
            -y * self.scale,
        );
    }
    fn close(&mut self) {
        self.pb.close();
    }
}

impl Default for FontDb {
    fn default() -> Self {
        FontDb::new()
    }
}

/// E235-M3: where the baseline `tag` is above the alphabetic one in a `BASE` table: that of
/// its first script for horizontal text, in font units.
fn base_coord(table: &[u8], tag: &[u8; 4]) -> Option<f32> {
    let u16_at = |at: usize| Some(u16::from_be_bytes(table.get(at..at + 2)?.try_into().ok()?) as usize);
    let axis = u16_at(4).filter(|v| *v != 0)?;
    let (tags, scripts) = (axis + u16_at(axis)?, axis + u16_at(axis + 2)?);
    let at = (0..u16_at(tags)?).find(|i| table.get(tags + 2 + i * 4..tags + 6 + i * 4) == Some(tag))?;
    let script = scripts + u16_at(scripts + 6)?;
    let values = script + u16_at(script).filter(|v| *v != 0)?;
    let coord = values + u16_at(values + 4 + at * 2)?;
    Some(f32::from(u16_at(coord + 2)? as u16 as i16))
}

/// Adapts a `FontDb` (by ref) to layout's `TextMeasurer`, so line-breaking
/// during layout uses the same advances the painter draws.
pub struct FontMeasurer<'a>(pub &'a FontDb);

/// E105-M3c: for scripts (`starfish_js::set_text_measurer`), which outlive a
/// borrow of the page's fonts.
impl TextMeasurer for FontDb {
    fn measure(&self, text: &str, font: &FontQuery) -> f32 {
        self.advance_width(text, font)
    }
    fn line_metrics(&self, font: &FontQuery) -> LineMetrics {
        FontDb::line_metrics(self, font)
    }
    fn fallback_metrics(&self, text: &str, font: &FontQuery) -> Vec<LineMetrics> {
        FontDb::fallback_metrics(self, text, font)
    }
    fn kern(&self, a: char, spaced: bool, b: char, font: &FontQuery) -> f32 {
        FontDb::kern(self, a, spaced, b, font)
    }
    fn has_ranges(&self, font: &FontQuery) -> bool {
        self.ranged(font)
    }
    fn script_baselines(&self, font: &FontQuery) -> (f32, f32) {
        FontDb::script_baselines(self, font)
    }
    fn ink(&self, text: &str, font: &FontQuery) -> Option<[f32; 4]> {
        FontDb::ink(self, text, font)
    }
    fn as_any(&self) -> Option<&dyn std::any::Any> {
        Some(self)
    }
    fn into_any(self: Rc<Self>) -> Option<Rc<dyn std::any::Any>> {
        Some(self)
    }
    fn web_fonts(&self) -> Option<&dyn WebFonts> {
        cfg!(feature = "web-fonts").then_some(self)
    }
}

impl TextMeasurer for FontMeasurer<'_> {
    fn as_any(&self) -> Option<&dyn std::any::Any> {
        self.0.as_any() // E212-M3
    }
    fn measure(&self, text: &str, font: &FontQuery) -> f32 {
        self.0.advance_width(text, font)
    }
    fn line_metrics(&self, font: &FontQuery) -> LineMetrics {
        self.0.line_metrics(font)
    }
    fn fallback_metrics(&self, text: &str, font: &FontQuery) -> Vec<LineMetrics> {
        self.0.fallback_metrics(text, font)
    }
    fn kern(&self, a: char, spaced: bool, b: char, font: &FontQuery) -> f32 {
        self.0.kern(a, spaced, b, font)
    }
    fn has_ranges(&self, font: &FontQuery) -> bool {
        self.0.ranged(font)
    }
}

#[cfg(test)]
impl FontDb {
    /// What `fontdue` makes of face `id`, to compare with.
    fn face_by_id(&self, id: ID) -> fontdue::Font {
        let parse = |bytes: &[u8], index| {
            let settings = fontdue::FontSettings { collection_index: index, ..Default::default() };
            fontdue::Font::from_bytes(bytes, settings).unwrap()
        };
        self.db.borrow().with_face_data(id, parse).unwrap()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use starfish_style::FontWeight;

    fn db() -> FontDb {
        FontDb::vendored_only()
    }

    /// Build a query borrowing a family slice.
    fn q<'a>(family: &'a [String], style: FontStyle, weight: u16, size: f32) -> FontQuery<'a> {
        FontQuery {
            family,
            style,
            weight: FontWeight(weight),
            size,
            letter_spacing: 0.0,
            word_spacing: 0.0,
            features: &[],
            kerning: FontKerning::Auto,
            variations: &[], // E46-M3
        }
    }

    fn fam(names: &[&str]) -> Vec<String> {
        names.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn advance_monotonic_and_empty_zero() {
        let f = db();
        let sans = fam(&["DejaVu Sans"]);
        assert_eq!(
            f.advance_width("", &q(&sans, FontStyle::Normal, 400, 16.0)),
            0.0
        );
        let short = f.advance_width("Hi", &q(&sans, FontStyle::Normal, 400, 16.0));
        let long = f.advance_width("Hello world", &q(&sans, FontStyle::Normal, 400, 16.0));
        assert!(long > short);
        assert!(short > 0.0);
    }

    #[test]
    fn advance_scales_with_size() {
        let f = db();
        let sans = fam(&["DejaVu Sans"]);
        let small = f.advance_width("Mmm", &q(&sans, FontStyle::Normal, 400, 10.0));
        let big = f.advance_width("Mmm", &q(&sans, FontStyle::Normal, 400, 20.0));
        assert!(big > small);
    }

    #[test]
    fn mono_differs_from_sans() {
        let f = db();
        let sans = fam(&["DejaVu Sans"]);
        let mono = fam(&["DejaVu Sans Mono"]);
        let a = f.advance_width("Illili", &q(&sans, FontStyle::Normal, 400, 16.0));
        let b = f.advance_width("Illili", &q(&mono, FontStyle::Normal, 400, 16.0));
        // proportional sans vs fixed-width mono → different total advances.
        assert_ne!(a, b);
    }

    #[test]
    fn monospace_generic_maps_to_mono_face() {
        let f = db();
        let mono = fam(&["DejaVu Sans Mono"]);
        let generic = fam(&["monospace"]);
        let a = f.advance_width("Hello", &q(&mono, FontStyle::Normal, 400, 16.0));
        let b = f.advance_width("Hello", &q(&generic, FontStyle::Normal, 400, 16.0));
        assert_eq!(a, b, "monospace generic resolves to DejaVu Sans Mono");
    }

    #[test]
    fn serif_resolves_to_serif_face() {
        let f = db();
        let serif = fam(&["DejaVu Serif", "serif"]);
        let sans = fam(&["DejaVu Sans"]);
        // distinct faces → distinct glyph advances for the same text/size, and a
        // distinct resolved id.
        let serif_id = f.resolve_id(&q(&serif, FontStyle::Normal, 400, 16.0));
        let sans_id = f.resolve_id(&q(&sans, FontStyle::Normal, 400, 16.0));
        assert_ne!(
            serif_id, sans_id,
            "serif resolves to a different face than sans"
        );
        let a = f.advance_width("Reading", &q(&serif, FontStyle::Normal, 400, 16.0));
        let b = f.advance_width("Reading", &q(&sans, FontStyle::Normal, 400, 16.0));
        assert_ne!(a, b, "serif advances differ from sans");
        // E158-M1: the generic families are those of Chrome.
        let id = |name: &str| f.resolve_id(&q(&fam(&[name]), FontStyle::Normal, 400, 16.0));
        assert_eq!(id("serif"), id("Liberation Serif"));
        assert_eq!(id("sans-serif"), id("Liberation Sans"));
        assert_eq!(id("monospace"), id("DejaVu Sans Mono"));
        assert_eq!(id("ui-sans-serif"), id("serif"), "no such family");
        assert_eq!(id("system-ui"), id("DejaVu Sans"), "nothing is installed");
    }

    #[test]
    fn italic_resolves_to_distinct_face() {
        let f = db();
        let lib = fam(&["Liberation Serif"]);
        let normal_id = f.resolve_id(&q(&lib, FontStyle::Normal, 400, 16.0));
        let italic_id = f.resolve_id(&q(&lib, FontStyle::Italic, 400, 16.0));
        assert_ne!(
            normal_id, italic_id,
            "Liberation Serif italic is a distinct face"
        );
        // DejaVu has no italic → italic falls back to the same regular face.
        let serif = fam(&["DejaVu Serif"]);
        let dn = f.resolve_id(&q(&serif, FontStyle::Normal, 400, 16.0));
        let di = f.resolve_id(&q(&serif, FontStyle::Italic, 400, 16.0));
        assert_eq!(dn, di, "DejaVu Serif has no italic → same face");
    }

    #[test]
    fn weight_700_differs_from_400() {
        let f = db();
        let sans = fam(&["DejaVu Sans"]);
        let reg_id = f.resolve_id(&q(&sans, FontStyle::Normal, 400, 16.0));
        let bold_id = f.resolve_id(&q(&sans, FontStyle::Normal, 700, 16.0));
        assert_ne!(reg_id, bold_id, "bold resolves to a different face");
        let reg = f.advance_width("Mmm", &q(&sans, FontStyle::Normal, 400, 16.0));
        let bold = f.advance_width("Mmm", &q(&sans, FontStyle::Normal, 700, 16.0));
        assert!(bold > 0.0);
        assert_ne!(reg, bold);
    }

    #[test]
    fn unknown_family_falls_back_to_sans() {
        let f = db();
        let nonexist = fam(&["No Such Font 12345", "sans-serif"]);
        let sans_generic = fam(&["sans-serif"]);
        // resolves without panic and matches the sans-serif advance.
        let a = f.advance_width("fallback", &q(&nonexist, FontStyle::Normal, 400, 16.0));
        let b = f.advance_width("fallback", &q(&sans_generic, FontStyle::Normal, 400, 16.0));
        assert_eq!(a, b);
    }

    #[test]
    fn empty_family_behaves_as_serif() {
        let f = db();
        let empty: Vec<String> = Vec::new();
        let generic = fam(&["serif"]);
        let a = f.advance_width("xyz", &q(&empty, FontStyle::Normal, 400, 16.0));
        let b = f.advance_width("xyz", &q(&generic, FontStyle::Normal, 400, 16.0));
        assert_eq!(a, b);
    }

    /// E158-M3: over a space and between texts; the values are those of Chrome.
    #[test]
    fn kerning_between_texts() {
        let f = db();
        let serif = fam(&["serif"]);
        let query = q(&serif, FontStyle::Normal, 400, 100.0);
        let kern = |a, spaced, b| f.kern(a, spaced, b, &query).round();
        assert_eq!([kern('A', true, 'x'), kern('x', true, 'A'), kern('A', true, 'A')], [-6.0, -6.0, -11.0]);
        assert_eq!([kern('A', false, 'V'), kern('x', false, 'x'), kern('f', false, 'i')], [-13.0, 0.0, 0.0]);
        let none = FontQuery { kerning: FontKerning::None, ..query };
        assert_eq!(f.kern('A', false, 'V', &none), 0.0);
        // E162-M4: measured once, and apart, for each set of features.
        let before = SHAPE_UNCACHED_CALLS.with(|c| c.get());
        let off = FontQuery { features: &[(*b"kern", 0)], ..query };
        assert_eq!([(); 3].map(|()| f.kern('A', false, 'V', &off)), [0.0; 3]);
        assert_eq!(SHAPE_UNCACHED_CALLS.with(|c| c.get()) - before, 3);
    }

    #[test]
    fn line_metrics_positive_and_sane() {
        let f = db();
        let sans = fam(&["DejaVu Sans"]);
        let lm = f.line_metrics(&q(&sans, FontStyle::Normal, 400, 20.0));
        assert!(lm.ascent > 0.0);
        assert!(lm.descent > 0.0);
        let total = lm.ascent + lm.descent;
        assert!(total > 0.9 * 20.0 && total < 1.5 * 20.0, "total={total}");
    }

    #[test]
    fn rasterize_glyph_has_coverage() {
        let f = db();
        let sans = fam(&["DejaVu Sans"]);
        let g = f.rasterize_glyph('x', &q(&sans, FontStyle::Normal, 400, 24.0));
        assert!(g.width > 0 && g.height > 0);
        assert!(g.coverage.iter().any(|&c| c > 0));
        assert!(g.advance > 0.0);
    }

    #[test]
    fn rasterize_space_is_empty_but_advances() {
        let f = db();
        let sans = fam(&["DejaVu Sans"]);
        let g = f.rasterize_glyph(' ', &q(&sans, FontStyle::Normal, 400, 24.0));
        assert_eq!(g.width, 0);
        assert!(g.advance > 0.0);
    }

    #[test]
    fn pathological_sizes_do_not_panic() {
        let f = db();
        let sans = fam(&["DejaVu Sans"]);
        for size in [f32::INFINITY, f32::NEG_INFINITY, f32::NAN, 1e9_f32] {
            let query = q(&sans, FontStyle::Normal, 400, size);

            let adv = f.advance_width("Hello", &query);
            assert!(
                adv.is_finite() && adv >= 0.0,
                "advance_width({size}) = {adv}"
            );

            let lm = f.line_metrics(&query);
            assert!(
                lm.ascent.is_finite() && lm.ascent >= 0.0,
                "ascent({size}) = {}",
                lm.ascent
            );
            assert!(
                lm.descent.is_finite() && lm.descent >= 0.0,
                "descent({size}) = {}",
                lm.descent
            );

            let g = f.rasterize_glyph('x', &query);
            assert!(
                g.advance.is_finite() && g.advance >= 0.0,
                "raster advance({size}) = {}",
                g.advance
            );
            assert_eq!(
                g.width * g.height,
                g.coverage.len(),
                "coverage len for size {size}"
            );
        }
    }

    #[test]
    fn normal_size_unchanged_by_clamp() {
        // The sanitizer must not perturb ordinary sizes: advance at 16px is
        // exactly what fontdue reports for 16px.
        let f = db();
        let sans = fam(&["DejaVu Sans"]);
        let query = q(&sans, FontStyle::Normal, 400, 16.0);
        let measured = f.advance_width("Hello, world!", &query);

        // advance_width is defined as the shaped run's x_advance sum; at a normal
        // size the sanitizer leaves it untouched (no clamp perturbation).
        let expected: f32 = f
            .shape("Hello, world!", &query)
            .iter()
            .map(|g| g.x_advance)
            .sum();
        assert_eq!(measured, expected);
    }

    // --- E6-M2: @font-face registration via add_face ---

    #[test]
    fn add_face_registers_and_resolves() {
        // Register Liberation Serif bytes under a novel author family, then a
        // query for that family resolves to it — advances differ from the
        // vendored default sans for the same string (a distinct face drove it).
        let mut f = db();
        let myfont = fam(&["MyFont"]);
        let sans = fam(&["MyFont", "sans-serif"]);
        // Before registering, "MyFont" is unknown → falls back to sans default.
        let before = f.advance_width("Reading", &q(&sans, FontStyle::Normal, 400, 16.0));
        assert!(f.add_face("MyFont", None, None, LIB_SERIF.to_vec()));
        let after = f.advance_width("Reading", &q(&myfont, FontStyle::Normal, 400, 16.0));
        let sans_only = f.advance_width(
            "Reading",
            &q(&fam(&["sans-serif"]), FontStyle::Normal, 400, 16.0),
        );
        assert_eq!(
            before, sans_only,
            "pre-registration MyFont == sans fallback"
        );
        assert_ne!(
            after, sans_only,
            "registered MyFont resolves to the loaded face"
        );
    }

    #[test]
    fn add_face_resolves_case_insensitively() {
        // CSS family names match case-insensitively (ASCII). A @font-face
        // registered as "MyFont" must resolve for any casing of the query name,
        // and all to the SAME loaded face (distinct from the sans fallback).
        let mut f = db();
        assert!(f.add_face("MyFont", None, None, LIB_SERIF.to_vec()));
        let sans_only = f.advance_width(
            "Reading",
            &q(&fam(&["sans-serif"]), FontStyle::Normal, 400, 16.0),
        );
        let exact = f.advance_width(
            "Reading",
            &q(&fam(&["MyFont"]), FontStyle::Normal, 400, 16.0),
        );
        let lower = f.advance_width(
            "Reading",
            &q(&fam(&["myfont"]), FontStyle::Normal, 400, 16.0),
        );
        let upper = f.advance_width(
            "Reading",
            &q(&fam(&["MYFONT"]), FontStyle::Normal, 400, 16.0),
        );
        assert_ne!(
            exact, sans_only,
            "registered MyFont resolves to the loaded face"
        );
        assert_eq!(exact, lower, "lowercase myfont resolves to the same face");
        assert_eq!(exact, upper, "uppercase MYFONT resolves to the same face");
    }

    #[test]
    fn system_family_still_resolves_with_doubled_query() {
        // The doubled (original + lowercased) query list must not regress a
        // normal vendored/system family: "DejaVu Sans" still resolves to the
        // sans face, distinct from serif.
        let f = db();
        let sans_id = f.resolve_id(&q(&fam(&["DejaVu Sans"]), FontStyle::Normal, 400, 16.0));
        let serif_id = f.resolve_id(&q(&fam(&["DejaVu Serif"]), FontStyle::Normal, 400, 16.0));
        assert_ne!(
            sans_id, serif_id,
            "DejaVu Sans still resolves distinctly from serif"
        );
        let a = f.advance_width(
            "Reading",
            &q(&fam(&["DejaVu Sans"]), FontStyle::Normal, 400, 16.0),
        );
        let b = f.advance_width(
            "Reading",
            &q(&fam(&["dejavu sans"]), FontStyle::Normal, 400, 16.0),
        );
        assert_eq!(a, b, "the case of a name does not matter");
    }

    #[test]
    fn add_face_bad_bytes_returns_false_and_falls_back() {
        let mut f = db();
        assert!(!f.add_face("X", None, None, b"not a font".to_vec()));
        // A query for the unregistered family falls back to sans, no panic.
        let x = fam(&["X", "sans-serif"]);
        let a = f.advance_width("hi", &q(&x, FontStyle::Normal, 400, 16.0));
        let b = f.advance_width(
            "hi",
            &q(&fam(&["sans-serif"]), FontStyle::Normal, 400, 16.0),
        );
        assert_eq!(a, b);
    }

    #[test]
    fn add_face_weight_picks_bold() {
        // Two faces for the same family: weight 400 (regular) + weight 700
        // (bold), with distinct metrics. Query weight 700 → the bold face;
        // weight 400 → the regular; weight 600 → nearest (bold).
        let mut f = db();
        let myfont = fam(&["MyFont"]);
        assert!(f.add_face("MyFont", Some(400), None, LIB_SERIF.to_vec()));
        assert!(f.add_face("MyFont", Some(700), None, LIB_SERIF_BD.to_vec()));
        let reg = f.advance_width("Reading", &q(&myfont, FontStyle::Normal, 400, 16.0));
        let bold = f.advance_width("Reading", &q(&myfont, FontStyle::Normal, 700, 16.0));
        let mid = f.advance_width("Reading", &q(&myfont, FontStyle::Normal, 600, 16.0));
        assert_ne!(reg, bold, "regular vs bold faces have distinct advances");
        assert_eq!(mid, bold, "weight 600 matches the nearest (700) face");
    }

    #[test]
    fn add_face_style_picks_italic() {
        // Regular + italic faces for one family; query italic → the italic face.
        let mut f = db();
        let myfont = fam(&["MyFont"]);
        assert!(f.add_face("MyFont", None, None, LIB_SERIF.to_vec()));
        assert!(f.add_face(
            "MyFont",
            None,
            Some(FontFaceStyle::Italic),
            LIB_SERIF_IT.to_vec()
        ));
        let normal_id = f.resolve_id(&q(&myfont, FontStyle::Normal, 400, 16.0));
        let italic_id = f.resolve_id(&q(&myfont, FontStyle::Italic, 400, 16.0));
        assert_ne!(
            normal_id, italic_id,
            "italic resolves to a distinct registered face"
        );
    }

    #[test]
    fn add_face_measure_equals_paint() {
        // The measure == paint invariant holds for a registered @font-face family.
        let mut f = db();
        f.add_face("MyFont", None, None, LIB_SERIF.to_vec());
        let myfont = fam(&["MyFont"]);
        let query = q(&myfont, FontStyle::Normal, 400, 18.0);
        let measured = f.advance_width("Hello, world!", &query);
        // Paint side = the shaped run the rasterizer walks (one pen step per
        // shaped glyph), per §4.
        let painted: f32 = f
            .shape("Hello, world!", &query)
            .iter()
            .map(|g| g.x_advance)
            .sum();
        assert!(
            (measured - painted).abs() < 1e-3,
            "measure {measured} == paint {painted}"
        );
    }

    #[test]
    fn spacing_measure_equals_paint() {
        // letter/word-spacing: the measured advance equals the rasterizer's pen
        // walk (g.advance + letter_spacing + word_spacing at spaces), per §4.
        let f = db();
        let sans = fam(&["DejaVu Sans"]);
        let mut query = q(&sans, FontStyle::Normal, 400, 18.0);
        query.letter_spacing = 4.0;
        query.word_spacing = 7.0;
        let text = "a b c";
        let measured = f.advance_width(text, &query);
        // Paint side = the shaped run's pen walk; per-cluster spacing is folded
        // into each x_advance.
        let painted: f32 = f.shape(text, &query).iter().map(|g| g.x_advance).sum();
        assert!(
            (measured - painted).abs() < 1e-3,
            "measure {measured} == paint {painted}"
        );
        // and spacing actually widens vs the unspaced measure.
        let plain = f.advance_width(text, &q(&sans, FontStyle::Normal, 400, 18.0));
        // 5 chars * 4 letter-spacing + 2 spaces * 7 word-spacing = 34.
        assert!(
            (measured - plain - 34.0).abs() < 1e-3,
            "extra={}",
            measured - plain
        );
    }

    #[test]
    fn measure_equals_paint_advance() {
        // The invariant guaranteeing text fits its measured box: the width the
        // measurer sums equals the pen advance the rasterizer walks, per face.
        let f = db();
        let cases = [
            (fam(&["DejaVu Sans"]), FontStyle::Normal, 400u16),
            (fam(&["DejaVu Serif"]), FontStyle::Normal, 400),
            (fam(&["DejaVu Sans Mono"]), FontStyle::Normal, 400),
            (fam(&["Liberation Serif"]), FontStyle::Italic, 400),
            (fam(&["DejaVu Sans"]), FontStyle::Normal, 700),
        ];
        for (family, style, weight) in cases {
            let query = q(&family, style, weight, 18.0);
            let measured = f.advance_width("Hello, world!", &query);
            let painted: f32 = f
                .shape("Hello, world!", &query)
                .iter()
                .map(|g| g.x_advance)
                .sum();
            assert!(
                (measured - painted).abs() < 1e-3,
                "measure {measured} == paint {painted} for {family:?}"
            );
        }
    }

    // --- E10-M1: rustybuzz shaping ---

    #[test]
    fn shape_sum_equals_advance_width() {
        // advance_width is DEFINED as the shaped x_advance sum, so they must be
        // bit-identical across faces/sizes/texts (incl. empty + spaces).
        let f = db();
        let faces = [
            fam(&["DejaVu Sans"]),
            fam(&["DejaVu Serif"]),
            fam(&["DejaVu Sans Mono"]),
        ];
        let texts = ["", " ", "Hi", "AVA Wave", "a b c", "Hello, world!"];
        for face in &faces {
            for size in [10.0, 16.0, 32.0] {
                let query = q(face, FontStyle::Normal, 400, size);
                for t in texts {
                    let aw = f.advance_width(t, &query);
                    let sum: f32 = f.shape(t, &query).iter().map(|g| g.x_advance).sum();
                    assert_eq!(aw, sum, "advance_width == Σ x_advance for {t:?}");
                }
            }
        }
    }

    #[test]
    fn shape_with_spacing_sum_equals_advance_width() {
        // Per-cluster spacing must keep advance_width == Σ x_advance.
        let f = db();
        let sans = fam(&["DejaVu Sans"]);
        let mut query = q(&sans, FontStyle::Normal, 400, 18.0);
        query.letter_spacing = 4.0;
        query.word_spacing = 7.0;
        for t in ["", "a b c", "Wave To"] {
            let aw = f.advance_width(t, &query);
            let sum: f32 = f.shape(t, &query).iter().map(|g| g.x_advance).sum();
            assert_eq!(aw, sum, "spaced advance_width == Σ x_advance for {t:?}");
        }
    }

    #[test]
    fn kerning_applied() {
        // rustybuzz applies the face's kerning, so the shaped total differs from
        // a naive per-char metrics sum (which has no kerning). DejaVu Sans kerns
        // "AV"/"Wa"/"To" negatively, so the shaped width is strictly smaller.
        let f = db();
        let sans = fam(&["DejaVu Sans"]);
        let query = q(&sans, FontStyle::Normal, 400, 32.0);
        let face = f.face_by_id(f.resolve_id(&query));
        let mut any_kerned = false;
        for t in ["AVAW", "To", "Wave", "Vo"] {
            let shaped = f.advance_width(t, &query);
            let naive: f32 = t.chars().map(|c| face.metrics(c, 32.0).advance_width).sum();
            assert!(
                shaped <= naive + 1e-3,
                "kerned width {shaped} should not exceed naive {naive} for {t:?}"
            );
            if shaped < naive - 1e-3 {
                any_kerned = true;
            }
        }
        assert!(any_kerned, "at least one pair must kern in DejaVu Sans");
    }

    #[test]
    fn shaped_glyph_count_le_char_count_for_ligature() {
        // Standard ligatures (liga) are on by default in rustybuzz. DejaVu Sans
        // forms the "fi"/"fl" ligatures (2 chars → 1 glyph), so shaping must
        // collapse them. Other faces (e.g. Liberation Serif) may not ligate;
        // those only get the weaker `<=` guarantee.
        let f = db();
        let dejavu = fam(&["DejaVu Sans"]);
        let query = q(&dejavu, FontStyle::Normal, 400, 16.0);
        assert_eq!(
            f.shape("fi", &query).len(),
            1,
            "DejaVu Sans forms the fi ligature"
        );
        assert_eq!(
            f.shape("fl", &query).len(),
            1,
            "DejaVu Sans forms the fl ligature"
        );
        // Shaping never EXPANDS a run beyond the char count for any vendored face.
        for face in [fam(&["DejaVu Serif"]), fam(&["Liberation Serif"])] {
            let fq = q(&face, FontStyle::Normal, 400, 16.0);
            for t in ["fi", "fl"] {
                let n = f.shape(t, &fq).len();
                assert!(
                    n <= t.chars().count(),
                    "shaped count {n} <= chars for {t:?} {face:?}"
                );
            }
        }
    }

    // E46-M1: `font-feature-settings: "liga" 0` disables the standard ligature,
    // so the ligature-prone "fi" shapes to a DIFFERENT (longer) glyph run than
    // the default, proving the features reach rustybuzz through shape().
    #[test]
    fn font_feature_settings_liga_off_changes_shaping() {
        let f = db();
        let dejavu = fam(&["DejaVu Sans"]);
        let default = q(&dejavu, FontStyle::Normal, 400, 16.0);
        // Default: liga on → "fi" collapses to 1 glyph (verified above).
        assert_eq!(f.shape("fi", &default).len(), 1);
        // liga off → no ligature → 2 glyphs.
        let liga_off = FontQuery {
            features: &[(*b"liga", 0)],
            ..default
        };
        let off = f.shape("fi", &liga_off);
        assert_eq!(off.len(), 2, "liga 0 must disable the fi ligature");
        // The runs genuinely differ (glyph ids), not just count.
        let on = f.shape("fi", &default);
        assert_ne!(
            on.iter().map(|g| g.glyph_id).collect::<Vec<_>>(),
            off.iter().map(|g| g.glyph_id).collect::<Vec<_>>(),
        );
    }

    // E46-M1: the build_features translation. No settings + kerning auto → empty
    // (so `rustybuzz::shape(&face, &[], buf)` is reproduced byte-identically);
    // settings + `font-kerning: none` produce the expected Feature list.
    #[test]
    fn build_features_translation() {
        let dejavu = fam(&["DejaVu Sans"]);
        // Empty case → byte-identical to the old `&[]`.
        let default = q(&dejavu, FontStyle::Normal, 400, 16.0);
        assert!(FontDb::build_features(&default).is_empty());
        // Features + kerning none.
        let custom = FontQuery {
            features: &[(*b"smcp", 1)],
            kerning: FontKerning::None,
            ..default
        };
        let feats = FontDb::build_features(&custom);
        assert_eq!(feats.len(), 2, "smcp + the kern-off");
        assert_eq!(feats[0].tag.to_bytes(), *b"smcp");
        assert_eq!(feats[0].value, 1);
        // kern explicitly disabled.
        assert_eq!(feats[1].tag.to_bytes(), *b"kern");
        assert_eq!(feats[1].value, 0);
    }

    // E46-M2: a variant-derived feature list (as produced by
    // ComputedStyle::effective_font_features) reaches rustybuzz through the same
    // build_features path. Here: tabular-nums → tnum 1, with a font-feature-
    // settings override appended last (liga 1) so it stays authoritative.
    #[test]
    fn build_features_variant_list() {
        let dejavu = fam(&["DejaVu Sans"]);
        let default = q(&dejavu, FontStyle::Normal, 400, 16.0);
        let variant = FontQuery {
            // effective order: variant features first, feature-settings last.
            features: &[(*b"liga", 0), (*b"tnum", 1), (*b"liga", 1)],
            ..default
        };
        let feats = FontDb::build_features(&variant);
        assert_eq!(feats.len(), 3);
        assert_eq!(feats[1].tag.to_bytes(), *b"tnum");
        assert_eq!(feats[1].value, 1);
        // last liga entry (value 1) is added last → wins per HarfBuzz last-wins.
        assert_eq!(feats[2].tag.to_bytes(), *b"liga");
        assert_eq!(feats[2].value, 1);
    }

    // E46-M1: two runs differing ONLY by features must not collide in the shape
    // cache (the key includes the feature list).
    #[test]
    fn shape_cache_key_includes_features() {
        let f = db();
        let dejavu = fam(&["DejaVu Sans"]);
        let default = q(&dejavu, FontStyle::Normal, 400, 16.0);
        let liga_off = FontQuery {
            features: &[(*b"liga", 0)],
            ..default
        };
        // Warm both; if the key ignored features, the second would return the
        // first's cached run and the lengths would match (1 vs 2).
        let a = f.shape("fi", &default);
        let b = f.shape("fi", &liga_off);
        assert_ne!(a.len(), b.len(), "feature variants must not share a cache entry");
    }

    // --- E46-M3: variable fonts (font-variation-settings) ---
    //
    // NOTE: none of the vendored faces are variable (no `fvar` table), so per the
    // roadmap's plumbing-only clause these tests verify the WIRING — the variation
    // list is built correctly (incl. the font-weight→wght default), reaches
    // `set_variations`, and participates in the shape cache key — rather than
    // asserting axis-driven outline/advance changes (which need a variable face).

    // E46-M3 / E149-M2: what the element asks for, within what the face is for, and
    // the settings of both after it.
    #[test]
    fn coordinates_of_a_variable_face() {
        let sans = fam(&["DejaVu Sans"]);
        let of = |q: &FontQuery, has: Axes, face: Option<&FaceDescriptors>| {
            let mut last: Vec<(String, f32)> = Vec::new();
            for v in FontDb::build_variations(q, has, face) {
                let tag = v.tag.to_string();
                last.retain(|l| l.0 != tag);
                last.push((tag, v.value));
            }
            last.sort_by(|a, b| a.0.cmp(&b.0));
            last.iter().map(|(tag, v)| format!("{tag}{v}")).collect::<Vec<_>>().join(" ")
        };
        let has = Axes { any: true, slnt: true, ..Default::default() };
        let bold = q(&sans, FontStyle::Normal, 800, 16.0);
        assert_eq!(of(&bold, has, None), "opsz16 wdth100 wght800");
        let own = FontQuery { variations: &[(*b"wght", 300.0), (FONT_STRETCH, 75.0)], ..bold };
        assert_eq!(of(&own, has, None), "opsz16 wdth75 wght300");
        let face = FaceDescriptors {
            weight: Some((100.0, 500.0)),
            slant: Some((0.0, 10.0)),
            variations: vec![(*b"wdth", 125.0)],
            ..Default::default()
        };
        let oblique = FontQuery { style: FontStyle::Oblique, ..bold };
        assert_eq!(of(&oblique, has, Some(&face)), "opsz16 slnt-10 wdth125 wght500");
        let variations = &[(NO_OPTICAL_SIZE, 1.0)];
        let italic = FontQuery { style: FontStyle::Italic, variations, ..bold };
        assert_eq!(of(&italic, Axes { ital: true, ..has }, None), "ital1 wdth100 wght800");
    }

    /// E149-M1: a font without small capitals has its own ones, drawn smaller.
    #[test]
    fn small_capitals_are_made() {
        let f = db();
        let sans = fam(&["DejaVu Sans"]);
        let plain = q(&sans, FontStyle::Normal, 400, 20.0);
        let caps = FontQuery { features: &[(*b"smcp", 1), (SMALL_CAPS, 1)], ..plain };
        let of = |text: &str, q: &FontQuery| {
            let all = f.shape(text, q);
            all.iter().map(|g| (g.glyph_id, g.scale, g.cluster)).collect::<Vec<_>>()
        };
        let glyph = |c: &str| f.shape(c, &plain)[0].glyph_id;
        assert_eq!(of("Aéb", &caps), [
            (glyph("A"), 1.0, 0),
            (glyph("É"), 0.7, 1),
            (glyph("B"), 0.7, 3),
        ]);
        let s = (glyph("S"), 0.7, 0);
        assert_eq!(of("ß1", &caps), [s, s, (glyph("1"), 1.0, 2)]);
        let all = FontQuery { features: &[(SMALL_CAPS, 2)], ..plain };
        assert_eq!(of("A", &all), [(glyph("A"), 0.7, 0)]);
        // `font-feature-settings` alone asks the font.
        let setting = FontQuery { features: &[(*b"smcp", 1)], ..plain };
        assert_eq!(of("a", &setting), of("a", &plain));
        let upper = f.advance_width("B", &plain) * 0.7;
        assert!((f.advance_width("b", &caps) - upper).abs() < 0.01);
    }

    /// E149-M2: `unicode-range`, `size-adjust`, `ascent-override`, `font-size-adjust`.
    #[test]
    fn descriptors_of_a_web_face() {
        let mut f = db();
        let ranged = |from, to| FaceDescriptors {
            unicode_range: vec![(from, to)],
            size_adjust: Some(2.0),
            metrics: [Some(0.5), None, None],
            ..Default::default()
        };
        assert!(f.add_face_with("Web", None, None, &ranged(0x61, 0x61), LIB_SERIF.to_vec()));
        assert!(f.add_face_with("Web", None, None, &ranged(0x62, 0x62), DEJAVU_SERIF.to_vec()));
        let web = fam(&["web", "DejaVu Sans"]);
        let query = q(&web, FontStyle::Normal, 400, 10.0);
        let glyphs = f.shape("abc", &query);
        let faces: Vec<_> = glyphs.iter().map(|g| g.face).collect();
        assert!(faces[0] != faces[1] && faces[1] != faces[2] && faces[0] != faces[2]);
        assert_eq!(glyphs.iter().map(|g| g.cluster).collect::<Vec<_>>(), [0, 1, 2]);
        let serif = fam(&["Liberation Serif"]);
        let wide = f.advance_width("a", &q(&serif, FontStyle::Normal, 400, 20.0));
        assert!((glyphs[0].x_advance - wide).abs() < 0.01 && glyphs[0].scale == 2.0);
        // The first available font is the one for a space.
        let sans = fam(&["DejaVu Sans"]);
        let first = f.line_metrics(&q(&sans, FontStyle::Normal, 400, 10.0));
        assert_eq!(f.line_metrics(&query).ascent, first.ascent);
        assert_eq!(f.face_metrics(faces[0], &query).ascent, 10.0);
        // A generic family that has it is asked alone.
        let generic = fam(&["sans-serif", "web"]);
        let q3 = q(&generic, FontStyle::Normal, 400, 10.0);
        assert!(f.shape("ab", &q3).iter().all(|g| g.face == f.resolve_id(&q3)));
        // An "x" half as high as the font size.
        let high = FontQuery { variations: &[(SIZE_ADJUST, 0.5)], ..query };
        assert!((f.face_metrics(faces[0], &high).x_height - 5.0).abs() < 0.01);
    }

    /// E152-M1: the edges of large letters go round, without corners: they are those that
    /// tiny-skia draws from the curves.
    #[test]
    fn large_letters_are_smooth() {
        let f = db();
        let sans = fam(&["DejaVu Sans"]);
        let q = q(&sans, FontStyle::Normal, 400, 600.0);
        let g = f.shape("o", &q)[0];
        let ours = f.rasterize_indexed_glyph(g.face, g.glyph_id, &q);
        let exact = f.outline_bitmap(g.face, g.glyph_id, &q, 0.0, false);
        assert_eq!((ours.width, ours.height), (exact.width, exact.height));
        let off = ours.coverage.iter().zip(&exact.coverage).filter(|(a, b)| a.abs_diff(**b) > 128);
        let off = off.count();
        assert!(off < 20, "{off}");
    }

    /// E152-M1: a family without a bold face has its letters made bold, as wide as they
    /// were; and a feature its `@font-face` turns off is off.
    #[test]
    fn bold_letters_are_made() {
        let mut f = db();
        assert!(f.add_face("One", Some(400), None, LIB_SERIF.to_vec()));
        let off = FaceDescriptors { features: vec![(*b"liga", 0)], ..Default::default() };
        assert!(f.add_face_with("Off", None, None, &off, DEJAVU_SANS.to_vec()));
        let (one, off, on) = (fam(&["one"]), fam(&["off"]), fam(&["DejaVu Sans"]));
        let ink = |q: &FontQuery| {
            let g = f.shape("H", q)[0];
            let bm = f.rasterize_indexed_glyph(g.face, g.glyph_id, q);
            (bm.coverage.iter().map(|&c| f32::from(c)).sum::<f32>(), bm.advance, bm.left)
        };
        let plain = q(&one, FontStyle::Normal, 400, 40.0);
        let wide = q(&one, FontStyle::Normal, 700, 40.0);
        let (a, b) = (ink(&plain), ink(&wide));
        assert!(b.0 > a.0 * 1.2, "{a:?} {b:?}");
        assert_eq!((a.1, a.2), (b.1, b.2));
        let none = FontQuery { variations: &[(NO_BOLD, 1.0)], ..wide };
        assert_eq!(ink(&none).0, a.0);
        let glyphs = |family| f.shape("fi", &q(family, FontStyle::Normal, 400, 40.0)).len();
        assert_eq!((glyphs(&on), glyphs(&off)), (1, 2));
    }

    // E46-M3: two runs differing ONLY by font-variation-settings must not collide
    // in the shape cache (the key includes the variation coords, keyed by bits).
    #[test]
    fn shape_cache_key_includes_variations() {
        let f = db();
        let sans = fam(&["DejaVu Sans"]);
        let default = q(&sans, FontStyle::Normal, 400, 16.0);
        let varied = FontQuery {
            variations: &[(*b"wght", 800.0)],
            ..default
        };
        SHAPE_UNCACHED_CALLS.with(|c| c.set(0));
        let _ = f.shape("Hello", &default);
        let _ = f.shape("Hello", &default); // hit
        let _ = f.shape("Hello", &varied); // distinct key → miss
        assert_eq!(
            SHAPE_UNCACHED_CALLS.with(|c| c.get()),
            2,
            "variation variants must not share a cache entry"
        );
    }

    // E46-M3: with no font-variation-settings and weight 400, set_variations is
    // never called (empty list guard) → shaping is byte-identical to pre-M3. (On
    // the non-variable vendored faces a wght default would be a no-op anyway, but
    // the guard guarantees byte-identity regardless of weight.)
    #[test]
    fn no_variations_is_byte_identical() {
        let f = db();
        let sans = fam(&["DejaVu Sans"]);
        let default = q(&sans, FontStyle::Normal, 400, 16.0);
        // No coordinates → the shape path never touches set_variations.
        assert!(f.axes(f.resolve_id(&default), &default).is_empty());
        let shaped = f.shape("Hello, world!", &default);
        assert!(shaped.iter().all(|g| g.glyph_id != 0));
        // Advance still equals the run's x_advance sum (unperturbed by M3).
        let aw = f.advance_width("Hello, world!", &default);
        let sum: f32 = shaped.iter().map(|g| g.x_advance).sum();
        assert_eq!(aw, sum);
    }

    // --- E10-M2: Arabic / RTL shaping ---

    #[test]
    fn arabic_joins_into_connected_forms() {
        // Shaping a connected Arabic word activates joining: the glyph ids of the
        // word differ from concatenating each char shaped in isolation (where
        // every char takes its ISOLATED form). Same face, same size.
        let f = db();
        let arabic = fam(&["Noto Sans Arabic"]);
        let query = q(&arabic, FontStyle::Normal, 400, 16.0);
        let word = "مرحبا";
        let joined: Vec<u16> = f.shape(word, &query).iter().map(|g| g.glyph_id).collect();
        // Per-char isolated shaping (each char alone → isolated form).
        let isolated: Vec<u16> = word
            .chars()
            .flat_map(|c| {
                f.shape(&c.to_string(), &query)
                    .iter()
                    .map(|g| g.glyph_id)
                    .collect::<Vec<_>>()
            })
            .collect();
        assert_ne!(
            joined, isolated,
            "joining must change glyph ids vs isolated forms"
        );
    }

    #[test]
    fn arabic_digits_go_from_left_to_right() {
        let (f, sans) = (db(), fam(&["DejaVu Sans"]));
        let at = |text: &str| f.shape(text, &q(&sans, FontStyle::Normal, 400, 20.0)).iter().map(|g| g.cluster).collect::<Vec<_>>();
        assert_eq!(at("\u{6F1}\u{6F2}."), [0, 2, 4]);
        assert_eq!(at("\u{661}\u{662}"), [0, 2]);
    }

    #[test]
    fn arabic_clusters_decrease_visual_ltr() {
        // RTL shaping returns glyphs in visual (L→R) order, so source-byte
        // clusters are non-increasing along the run.
        let f = db();
        let arabic = fam(&["Noto Sans Arabic"]);
        let query = q(&arabic, FontStyle::Normal, 400, 16.0);
        let shaped = f.shape("سلام", &query);
        assert!(shaped.len() >= 2, "need a multi-glyph run to test ordering");
        assert!(
            shaped.windows(2).all(|w| w[0].cluster >= w[1].cluster),
            "RTL clusters must not increase (visual L→R order)"
        );
    }

    #[test]
    fn arabic_measure_equals_paint() {
        // measure == paint for an Arabic word: advance_width equals the shaped
        // run's x_advance sum (the painter's pen walk), and is positive.
        let f = db();
        let arabic = fam(&["Noto Sans Arabic"]);
        let query = q(&arabic, FontStyle::Normal, 400, 16.0);
        let s = "سلام";
        let measured = f.advance_width(s, &query);
        let painted: f32 = f.shape(s, &query).iter().map(|g| g.x_advance).sum();
        assert!(measured > 0.0, "Arabic advance must be positive");
        assert!(
            (measured - painted).abs() < 1e-3,
            "measure {measured} == paint {painted}"
        );
    }

    #[test]
    fn spacing_and_the_letters_that_join() {
        // E237-M6: no letter-spacing within a cursive script, but what is beside a run
        // changes its form.
        let f = db();
        let arabic = fam(&["Noto Sans Arabic"]);
        let s = "سلام";
        let plain = q(&arabic, FontStyle::Normal, 400, 16.0);
        let mut spaced = plain;
        spaced.letter_spacing = 5.0;
        assert_eq!(f.advance_width(s, &spaced), f.advance_width(s, &plain));
        let glyph = |form: starfish_style::RunForm| {
            let mut features = Vec::new();
            form.tell(&mut features);
            f.shape("ع", &FontQuery { features: &features, ..plain })[0].glyph_id
        };
        let form = starfish_style::RunForm::default();
        let forms = [(0, 2), (0, 4), (2, 4), (4, 6)].map(|(a, b)| glyph(form.cut(&"ععع"[..b.max(2)], a, a + 2)));
        assert_eq!(forms.iter().collect::<std::collections::BTreeSet<_>>().len(), 3, "{forms:?}");
        let distinct: std::collections::BTreeSet<usize> =
            f.shape(s, &plain).iter().map(|g| g.cluster).collect();
        assert!(
            distinct.len() < s.chars().count(),
            "lam-alef ligature collapses a cluster"
        );
    }

    // --- E10-M3: combining-mark positioning ---

    #[test]
    fn combining_mark_is_zero_advance_and_offset() {
        // "b" + U+0301 COMBINING ACUTE on DejaVu Sans stays 2 glyphs (no
        // precomposed b-acute exists, so ccmp can't fuse it). The mark glyph
        // carries (near-)zero advance and a non-zero GPOS offset that stacks it
        // over the base — exactly what draw_glyph_run blits.
        let f = db();
        let sans = fam(&["DejaVu Sans"]);
        let g = f.shape("b\u{0301}", &q(&sans, FontStyle::Normal, 400, 32.0));
        assert_eq!(
            g.len(),
            2,
            "b + combining acute stays 2 glyphs on DejaVu Sans"
        );
        assert!(
            g.iter().all(|g| g.glyph_id != 0),
            "both glyphs present (no tofu)"
        );
        assert!(
            g[1].x_advance.abs() < 0.5,
            "mark advance ~0, got {}",
            g[1].x_advance
        );
        assert!(
            g[1].x_offset != 0.0 || g[1].y_offset != 0.0,
            "mark must be positioned by GPOS offset, got ({}, {})",
            g[1].x_offset,
            g[1].y_offset
        );
    }

    #[test]
    fn combining_mark_does_not_shift_pen() {
        // A zero-advance mark must not widen the run: "b" and "b\u{0301}" advance
        // the pen the same amount (the mark sits over the base).
        let f = db();
        let sans = fam(&["DejaVu Sans"]);
        let base = f.advance_width("b", &q(&sans, FontStyle::Normal, 400, 32.0));
        let marked = f.advance_width("b\u{0301}", &q(&sans, FontStyle::Normal, 400, 32.0));
        assert!(
            (base - marked).abs() < 0.5,
            "mark shifted pen: {base} vs {marked}"
        );
    }

    // --- E10-M3: per-cluster font fallback ---

    #[test]
    fn fallback_covers_arabic_under_serif() {
        // DejaVu Serif genuinely lacks Arabic, so shaping an Arabic word with it
        // as primary yields `.notdef` for those clusters — the fallback path must
        // recover them (DejaVu Sans / Noto Arabic cover Arabic).
        let f = db();
        let serif = fam(&["DejaVu Serif"]);
        let query = q(&serif, FontStyle::Normal, 400, 16.0);
        assert!(
            !f.face_by_id(f.resolve_id(&query)).has_glyph('س'),
            "precondition: DejaVu Serif lacks Arabic"
        );
        let shaped = f.shape("سلام", &query);
        assert!(!shaped.is_empty());
        assert!(
            shaped.iter().all(|g| g.glyph_id != 0),
            "fallback covered all Arabic clusters"
        );
    }

    #[test]
    fn fallback_latin_under_arabic_primary() {
        // Noto Sans Arabic lacks Latin; "abc" under it as primary must fall back
        // to DejaVu Sans (Latin) with no leftover tofu.
        let f = db();
        let arabic = fam(&["Noto Sans Arabic"]);
        let query = q(&arabic, FontStyle::Normal, 400, 16.0);
        assert!(
            !f.face_by_id(f.resolve_id(&query)).has_glyph('a'),
            "precondition: Noto Sans Arabic lacks Latin"
        );
        let shaped = f.shape("abc", &query);
        assert!(
            shaped.iter().all(|g| g.glyph_id != 0),
            "fallback covered Latin"
        );
    }

    #[test]
    fn fallback_devanagari() {
        // No Latin/Arabic vendored face covers Devanagari; the newly-vendored
        // Noto Sans Devanagari (in the fallback chain) must recover it.
        let f = db();
        let sans = fam(&["DejaVu Sans"]);
        let query = q(&sans, FontStyle::Normal, 400, 16.0);
        assert!(
            !f.face_by_id(f.resolve_id(&query)).has_glyph('न'),
            "precondition: DejaVu Sans lacks Devanagari"
        );
        let shaped = f.shape("नमस्ते", &query);
        assert!(!shaped.is_empty());
        assert!(
            shaped.iter().all(|g| g.glyph_id != 0),
            "fallback covered Devanagari"
        );
    }

    #[test]
    fn tofu_when_no_face_covers() {
        // No vendored face covers CJK, so a `.notdef` for "中" must REMAIN after
        // fallback gives up — gracefully, with no panic / infinite loop.
        let f = db();
        let sans = fam(&["DejaVu Sans"]);
        let shaped = f.shape("中", &q(&sans, FontStyle::Normal, 400, 16.0));
        assert!(!shaped.is_empty(), "tofu still produces a glyph");
        assert!(
            shaped.iter().any(|g| g.glyph_id == 0),
            "CJK stays tofu (no covering face)"
        );
    }

    #[test]
    fn fallback_measure_equals_paint() {
        // measure == paint must survive the splice: advance_width equals Σ
        // x_advance for fallback cases (Arabic under serif, mixed, diacritic).
        let f = db();
        let serif = fam(&["DejaVu Serif"]);
        let sans = fam(&["DejaVu Sans"]);
        let cases: [(&str, &Vec<String>); 3] = [("سلام", &serif), ("abमc", &sans), ("café", &sans)];
        for (s, family) in cases {
            let query = q(family, FontStyle::Normal, 400, 16.0);
            let measured = f.advance_width(s, &query);
            let painted: f32 = f.shape(s, &query).iter().map(|g| g.x_advance).sum();
            assert!(
                (measured - painted).abs() < 1e-3,
                "measure {measured} == paint {painted} for {s:?}"
            );
        }
        // Spacing must not be dropped or doubled across the splice.
        let word = "abमc";
        let plain = q(&serif, FontStyle::Normal, 400, 16.0);
        let mut spaced = plain;
        spaced.letter_spacing = 5.0;
        let delta = f.advance_width(word, &spaced) - f.advance_width(word, &plain);
        let expected = 5.0 * word.chars().count() as f32;
        assert!(
            (delta - expected).abs() < 1e-3,
            "fallback spacing delta {delta} == {expected}"
        );
    }

    #[test]
    fn no_fallback_is_byte_identical() {
        // The fast path (no `.notdef`) must be untouched by M3: pure Latin under
        // DejaVu Sans and pure Arabic under Noto Arabic shape with no tofu, just
        // as in M2.
        let f = db();
        let sans = fam(&["DejaVu Sans"]);
        let arabic = fam(&["Noto Sans Arabic"]);
        let latin = f.shape("Hello", &q(&sans, FontStyle::Normal, 400, 16.0));
        assert!(
            latin.iter().all(|g| g.glyph_id != 0),
            "Latin fast path: no tofu"
        );
        let ar = f.shape("سلام", &q(&arabic, FontStyle::Normal, 400, 16.0));
        assert!(
            ar.iter().all(|g| g.glyph_id != 0),
            "Arabic fast path: no tofu"
        );
    }

    // --- E11-M1: shape cache ---

    #[test]
    fn shape_cache_hits_second_call() {
        let f = db();
        let sans = fam(&["DejaVu Sans"]);
        let query = q(&sans, FontStyle::Normal, 400, 16.0);
        SHAPE_UNCACHED_CALLS.with(|c| c.set(0));
        let first = f.shape("The quick brown fox", &query);
        let after_first = SHAPE_UNCACHED_CALLS.with(|c| c.get());
        let second = f.shape("The quick brown fox", &query);
        let after_second = SHAPE_UNCACHED_CALLS.with(|c| c.get());
        assert_eq!(
            after_second, after_first,
            "second identical call must hit the cache"
        );
        assert_eq!(&first[..], &second[..], "cached run is byte-identical");
        assert!(Rc::ptr_eq(&first, &second), "cache hands back the same Rc");
        let _ = f.shape("different text", &query);
        let mut big = query;
        big.size = 32.0;
        let _ = f.shape("The quick brown fox", &big);
        assert_eq!(
            SHAPE_UNCACHED_CALLS.with(|c| c.get()),
            after_second + 2,
            "distinct keys miss"
        );
    }

    #[test]
    fn measure_then_paint_shapes_once() {
        let f = db();
        let sans = fam(&["DejaVu Sans"]);
        let query = q(&sans, FontStyle::Normal, 400, 16.0);
        let para = "Lorem ipsum dolor sit amet consectetur adipiscing elit";
        SHAPE_UNCACHED_CALLS.with(|c| c.set(0));
        let _ = f.advance_width(para, &query); // miss
        let _ = f.advance_width(para, &query); // hit
        let _ = f.shape(para, &query); // hit
        assert_eq!(
            SHAPE_UNCACHED_CALLS.with(|c| c.get()),
            1,
            "shaped exactly once across measure+remeasure+paint"
        );
    }

    // --- E87-M3: system font fallback ---

    const CJK: &str = "한국어 日本語 中文";

    #[test]
    fn system_fallback_shapes_cjk() {
        let f = FontDb::new();
        // Skip unless some installed face covers all three scripts (checked
        // without the code under test).
        let db = f.db.borrow();
        let installed = db.faces().any(|fi| {
            db.with_face_data(fi.id, |b, i| {
                Face::parse(b, i)
                    .is_ok_and(|p| "한日中".chars().all(|c| p.glyph_index(c).is_some()))
            }) == Some(true)
        });
        if !installed {
            eprintln!("note: no installed CJK font; skipping system_fallback_shapes_cjk");
            return;
        }
        let sans = fam(&["sans-serif"]);
        let query = q(&sans, FontStyle::Normal, 400, 16.0);
        let shaped = f.shape(CJK, &query);
        assert!(
            shaped.iter().all(|g| g.glyph_id != 0),
            "no .notdef with a CJK system font installed"
        );
        // Painting reads the face shaping picked (a .ttc face at its index):
        // the glyph rasterizes with ink.
        let g = shaped[0];
        assert!(!f.fallback_chain.contains(&g.face), "an installed face");
        let bm = f.rasterize_indexed_glyph(g.face, g.glyph_id, &query);
        assert!(bm.coverage.iter().any(|&c| c > 0), "CJK glyph has ink");
        assert_eq!(f.face_by_id(g.face).lookup_glyph_index('한'), g.glyph_id);
        // Bold stays bold when the fallback family has a bold face.
        let bold = f.shape("한", &q(&sans, FontStyle::Normal, 700, 16.0));
        assert_ne!(bold[0].face, g.face, "bold picks another face");
        // Answers are cached per char, misses included.
        assert_eq!(f.system_fallback('\u{10FFFD}', &query), None);
        assert!(f.system_fallback_cache.borrow().contains_key(&(
            '\u{10FFFD}',
            400,
            FontStyle::Normal
        )));
    }

    #[test]
    fn vendored_only_cjk_stays_tofu() {
        // vendored_only() never reaches installed fonts: every CJK char stays
        // .notdef from the primary face, exactly as before E87-M3.
        let f = db();
        let serif = fam(&["serif"]);
        let shaped = f.shape(CJK, &q(&serif, FontStyle::Normal, 400, 16.0));
        assert_eq!(shaped.iter().filter(|g| g.glyph_id == 0).count(), 8);
        assert!(shaped.iter().all(|g| g.face == f.default_id));
        assert!(f.system_fallback_cache.borrow().is_empty());
    }

    // --- E88-M4: synthetic oblique, large faces rasterised on demand ---

    /// Coverage-weighted mean x (bitmap-relative) of rows `rows`.
    fn ink_centre(bm: &GlyphBitmap, rows: std::ops::Range<usize>) -> f32 {
        let (mut sum, mut weight) = (0.0, 0.0);
        for row in rows {
            for col in 0..bm.width {
                let c = bm.coverage[row * bm.width + col] as f32;
                sum += c * col as f32;
                weight += c;
            }
        }
        sum / weight
    }

    #[test]
    fn synthetic_oblique_shears_upright_face() {
        let f = db();
        let sans = fam(&["DejaVu Sans"]);
        let upright = q(&sans, FontStyle::Normal, 400, 48.0);
        let italic = q(&sans, FontStyle::Italic, 400, 48.0);
        let g = f.shape("l", &upright)[0];
        assert_eq!(f.shape("l", &italic)[0], g, "measurement unchanged");
        // An upright request is fontdue's bitmap, untouched.
        let up = f.rasterize_indexed_glyph(g.face, g.glyph_id, &upright);
        let (m, coverage) = f.face_by_id(g.face).rasterize_indexed(g.glyph_id, 48.0);
        assert_eq!(
            (up.width, up.height, up.coverage.clone()),
            (m.width, m.height, coverage)
        );
        // Italic on the upright DejaVu Sans: the vertical stem of `l` leans
        // right — top rows' ink centre right of the bottom rows' by ≈ 0.25 per
        // row (tan 14°).
        let it = f.rasterize_indexed_glyph(g.face, g.glyph_id, &italic);
        let h = it.height;
        let lean = ink_centre(&it, 0..h / 4) - ink_centre(&it, h - h / 4..h);
        let rise = (h - h / 4) as f32;
        assert!(
            lean > 0.2 * rise && lean < 0.3 * rise,
            "lean {lean} over {rise} rows"
        );
        assert!(it.width > up.width);
        assert!((it.advance - up.advance).abs() < 1e-3, "advance kept");
        // A real italic face (Liberation Serif Italic) is not sheared again.
        let lib = fam(&["Liberation Serif"]);
        let lib_it = q(&lib, FontStyle::Italic, 400, 48.0);
        let g = f.shape("l", &lib_it)[0];
        let bm = f.rasterize_indexed_glyph(g.face, g.glyph_id, &lib_it);
        let (_, coverage) = f.face_by_id(g.face).rasterize_indexed(g.glyph_id, 48.0);
        assert_eq!(bm.coverage, coverage);
    }

    #[test]
    fn outline_bitmap_matches_fontdue_placement() {
        // The on-demand rasteriser lays its mask out like fontdue's (same
        // box within a pixel, same advance), checked on a vendored glyph.
        let f = db();
        let sans = fam(&["DejaVu Sans"]);
        let query = q(&sans, FontStyle::Normal, 400, 24.0);
        for c in ['g', 'W', '1'] {
            let gid = f.face_by_id(f.default_id).lookup_glyph_index(c);
            let a = f.outline_bitmap(f.default_id, gid, &query, 0.0, false);
            let (m, _) = f.face_by_id(f.default_id).rasterize_indexed(gid, 24.0);
            let b = (
                m.width as i32,
                m.height as i32,
                m.xmin,
                m.ymin + m.height as i32,
            );
            assert!(a.coverage.iter().any(|&c| c > 0), "{c} has ink");
            assert!((a.width as i32 - b.0).abs() <= 1, "{c} width");
            assert!((a.height as i32 - b.1).abs() <= 1, "{c} height");
            assert!((a.left - b.2).abs() <= 1, "{c} left");
            assert!((a.top - b.3).abs() <= 1, "{c} top");
            assert!((a.advance - m.advance_width).abs() < 1e-3, "{c} advance");
        }
    }

    #[test]
    fn large_face_rasterises_on_demand() {
        let f = FontDb::new();
        let sans = fam(&["sans-serif"]);
        let query = q(&sans, FontStyle::Normal, 400, 16.0);
        let shaped = f.shape("中文한국", &query);
        if shaped.iter().any(|g| g.glyph_id == 0) || !f.facts(shaped[0].face).large {
            eprintln!(
                "note: no large installed CJK face; skipping large_face_rasterises_on_demand"
            );
            return;
        }
        for g in shaped.iter() {
            let bm = f.rasterize_indexed_glyph(g.face, g.glyph_id, &query);
            assert!(bm.width > 0 && bm.coverage.iter().any(|&c| c > 0));
            // The glyph's own advance agrees with the shaped (measured) one.
            assert!((bm.advance - g.x_advance).abs() < 1e-3);
            let key = (g.face, g.glyph_id, 16f32.to_bits(), (0, false), Look::new());
            assert!(f.glyphs.borrow_mut().get(&key, |_| ()).is_some());
        }
        // As the primary family too, its line metrics come without a parse.
        let family = vec![f.db.borrow().face(shaped[0].face).unwrap().families[0].0.clone()];
        let lm = f.line_metrics(&q(&family, FontStyle::Normal, 400, 16.0));
        assert!(lm.ascent > 0.0 && lm.descent > 0.0);
    }
}

#[cfg(test)]
mod e94_tests {
    use super::*;
    use starfish_style::FontWeight;

    fn q(family: &[String], style: FontStyle, size: f32) -> FontQuery<'_> {
        FontQuery {
            family,
            style,
            weight: FontWeight(400),
            size,
            letter_spacing: 0.0,
            word_spacing: 0.0,
            features: &[],
            kerning: FontKerning::Auto,
            variations: &[],
        }
    }

    /// E94-M4: a second draw shares the first bitmap, identical to a fresh
    /// fontdue rasterisation; another size or a synthetic oblique is its own entry.
    #[test]
    fn glyph_cache_hit_is_identical() {
        let f = FontDb::vendored_only();
        let sans = vec!["DejaVu Sans".to_string()];
        let q16 = q(&sans, FontStyle::Normal, 16.0);
        let g = f.shape("g", &q16)[0];
        let a = f.rasterize_indexed_glyph(g.face, g.glyph_id, &q16);
        let b = f.rasterize_indexed_glyph(g.face, g.glyph_id, &q16);
        assert!(Rc::ptr_eq(&a, &b), "second draw is a cache hit");
        let (m, coverage) = f.face_by_id(g.face).rasterize_indexed(g.glyph_id, 16.0);
        assert_eq!(
            (a.width, a.height, a.left, a.top, a.advance, &a.coverage),
            (
                m.width,
                m.height,
                m.xmin,
                m.ymin + m.height as i32,
                m.advance_width,
                &coverage
            )
        );
        let c = f.rasterize_indexed_glyph(g.face, g.glyph_id, &q(&sans, FontStyle::Normal, 17.0));
        let d = f.rasterize_indexed_glyph(g.face, g.glyph_id, &q(&sans, FontStyle::Italic, 16.0));
        assert!(!Rc::ptr_eq(&a, &c) && !Rc::ptr_eq(&a, &d) && a.coverage != d.coverage);
        // E108-M8: and the outlines.
        let outline = |px| f.glyph_outline(g.face, g.glyph_id, &q(&sans, FontStyle::Normal, px)).unwrap();
        assert!(Rc::ptr_eq(&outline(16.0), &outline(16.0)) && outline(16.0) != outline(17.0));
    }

    /// E94-M4: the cached bytes never exceed the budget; reaching it evicts.
    #[test]
    fn glyph_cache_bound_holds() {
        let f = FontDb::vendored_only();
        let sans = vec!["DejaVu Sans".to_string()];
        let g = f.shape("W", &q(&sans, FontStyle::Normal, 16.0))[0];
        let mut evicted = false;
        let mut prev = 0;
        for px in 200..600 {
            let bm = f.rasterize_indexed_glyph(
                g.face,
                g.glyph_id,
                &q(&sans, FontStyle::Normal, px as f32),
            );
            let (n, bytes) = {
                let c = f.glyphs.borrow();
                (c.iter().count(), c.cost())
            };
            assert!(bytes <= GLYPH_CACHE_BYTES);
            assert_eq!(bytes, c_bytes(&f));
            evicted |= n < prev;
            prev = n;
            assert!(bm.width > 0);
        }
        assert!(evicted, "the loop overflows the budget");
    }

    fn c_bytes(f: &FontDb) -> usize {
        f.glyphs
            .borrow()
            .iter()
            .map(|(_, b)| b.coverage.len() + GLYPH_ENTRY_BYTES)
            .sum()
    }

    /// E94-M4: a resolved family list is memoised and `add_face` drops it.
    #[test]
    fn resolve_memo_cleared_by_add_face() {
        let mut f = FontDb::vendored_only();
        let fam = vec!["MyFace".to_string()];
        let before = f.resolve_id(&q(&fam, FontStyle::Normal, 16.0));
        assert_eq!(
            before,
            f.resolve_id_uncached(&q(&fam, FontStyle::Normal, 16.0))
        );
        assert!(f.add_face("MyFace", None, None, DEJAVU_SERIF.to_vec()));
        let after = f.resolve_id(&q(&fam, FontStyle::Normal, 16.0));
        assert_ne!(before, after);
        assert_eq!(
            after,
            f.resolve_id_uncached(&q(&fam, FontStyle::Normal, 16.0))
        );
    }

    /// E94-M7: the shape cache holds at most `SHAPE_CACHE_TEXTS` distinct
    /// texts (E104-M3: one in use stays), so a long-lived page's cache stays bounded.
    #[test]
    fn shape_cache_is_bounded() {
        let f = FontDb::vendored_only();
        let sans = vec!["DejaVu Sans".to_string()];
        let q16 = q(&sans, FontStyle::Normal, 16.0);
        for i in 0..SHAPE_CACHE_TEXTS + 10 {
            f.shape(&i.to_string(), &q16);
            SHAPE_UNCACHED_CALLS.with(|c| c.set(0));
            f.shape("0", &q16);
            assert_eq!(SHAPE_UNCACHED_CALLS.with(|c| c.get()), 0, "after {i}");
        }
        assert!(f.shape_cache.borrow().iter().count() <= SHAPE_CACHE_TEXTS);
    }
}

#[cfg(test)]
mod e118_tests {
    use super::*;
    use starfish_style::FontWeight;

    /// E118-M1: a control character shapes as the visible U+FFFD at its own
    /// cluster; tab and line feed do not.
    #[test]
    fn a_control_character_is_drawn() {
        let f = FontDb::vendored_only();
        let sans = vec!["DejaVu Sans".to_string()];
        let q = FontQuery {
            family: &sans,
            style: FontStyle::Normal,
            weight: FontWeight(400),
            size: 16.0,
            letter_spacing: 0.0,
            word_spacing: 0.0,
            features: &[],
            kerning: FontKerning::Auto,
            variations: &[],
        };
        let fffd = f.shape("\u{FFFD}", &q)[0];
        let run = f.shape("a\u{9F}b", &q);
        assert_eq!(run.iter().map(|g| g.cluster).collect::<Vec<_>>(), [0, 1, 3]);
        assert_eq!((run[1].face, run[1].glyph_id), (fffd.face, fffd.glyph_id));
        assert!(run[1].x_advance > 0.0);
        assert_ne!(f.shape("\t", &q)[0].glyph_id, fffd.glyph_id);
    }
}

/// Set and draw text in the font `bytes`, if it is one.
#[cfg(all(test, feature = "web-fonts"))]
pub(crate) fn draws_with(bytes: Vec<u8>) -> bool {
    let mut fonts = FontDb::vendored_only();
    if !fonts.add_face("web", None, None, bytes) {
        return false;
    }
    let family = ["web".to_string()];
    let query = |size| FontQuery {
        family: &family,
        style: FontStyle::Normal,
        weight: starfish_layout::FontWeight(700),
        size,
        letter_spacing: 0.0,
        word_spacing: 0.0,
        features: &[],
        kerning: FontKerning::Auto,
        variations: &[],
    };
    let q = query(16.0);
    fonts.line_metrics(&q);
    let texts = ["Hamburgefonstiv AVATAR fi é", "가나다 한글", "العربية", "\u{e5d2}\u{f015}"];
    for text in texts {
        for g in fonts.shape(text, &q).iter() {
            fonts.rasterize_indexed_glyph(g.face, g.glyph_id, &q);
            fonts.glyph_outline(g.face, g.glyph_id, &query(100.0));
        }
    }
    true
}
