//! Text measurement abstraction (§4.1). M4 ships a crude default; M5 injects a
//! real font-backed implementation; E6-M1 threads a `FontQuery` so the measurer
//! resolves the same face the painter rasterizes.

use std::collections::HashSet;

use starfish_css::FontFaceRule;
use starfish_dom::{Document, NodeKind};
use starfish_style::{ComputedStyle, Display, FontKerning, FontStyle, FontWeight, StyledTree};

/// Ascent/descent for one line at a given font (used by M5 for baseline
/// placement; M4 only needs the trait to exist).
#[derive(Debug, Clone, Copy)]
pub struct LineMetrics {
    pub ascent: f32,
    pub descent: f32,
    /// E108-M7: the space the font asks for between lines.
    pub line_gap: f32,
    pub x_height: f32,
    pub cap_height: f32,
    /// What `cols` and `size` of a text control count in, and the width of the
    /// widest character.
    pub avg_char_width: f32,
    pub max_char_width: f32,
}

impl LineMetrics {
    /// The used `line-height: normal`.
    pub fn normal_line_height(&self) -> f32 {
        self.ascent + self.descent + self.line_gap
    }
}

/// Everything needed to resolve + measure with the right face (E6-M1 §2.1).
/// Borrows the family list from the owning `ComputedStyle` (no clone on the hot
/// path).
#[derive(Debug, Clone, Copy)]
pub struct FontQuery<'a> {
    /// the font-family list, in order; may be empty (→ UA default sans).
    pub family: &'a [String],
    pub style: FontStyle,
    pub weight: FontWeight,
    /// px.
    pub size: f32,
    /// `letter-spacing` in px, added after every char (E6-M3 §4).
    pub letter_spacing: f32,
    /// `word-spacing` in px, added at each U+0020 space (E6-M3 §4).
    pub word_spacing: f32,
    /// `font-feature-settings` (E46-M1): OpenType (tag, value) pairs threaded
    /// into shaping. Borrowed from the owning `ComputedStyle`; empty = none.
    pub features: &'a [([u8; 4], u32)],
    /// `font-kerning` (E46-M1): `None` disables the `kern` feature.
    pub kerning: FontKerning,
    /// `font-variation-settings` (E46-M3): variable-font (axis, coord) pairs set
    /// on the face via `set_variations` before shaping. Borrowed from the owning
    /// `ComputedStyle`; empty = none (→ shaping byte-identical, no `set_variations`).
    /// E149-M2: also `FONT_STRETCH`, `FONT_SLANT`, `NO_OBLIQUE`.
    pub variations: &'a [([u8; 4], f32)],
}

/// Extra advance from letter/word-spacing for `text` under `q`: `letter_spacing`
/// after every char + `word_spacing` at each word separator (CSS Text 3 §8.1,
/// E134-M5: not only the space). Shared by the default
/// measurer and the font-backed measurer/rasterizer so measure == paint (§4.2).
pub fn extra_spacing(text: &str, q: &FontQuery) -> f32 {
    if q.letter_spacing == 0.0 && q.word_spacing == 0.0 {
        return 0.0;
    }
    let mut extra = 0.0;
    let mut links = false; // (an Indic letter that a virama joins to the one before)
    for c in text.chars() {
        // E237-M6: letters that join stay together, and what has no width has no space after it.
        use unicode_properties::{GeneralCategory, GeneralCategoryGroup, UnicodeGeneralCategory};
        let none = starfish_style::is_cursive(c)
            || c.general_category_group() == GeneralCategoryGroup::Mark
            || c != '\u{AD}' && c.general_category() == GeneralCategory::Format;
        extra += if none || links { 0.0 } else { q.letter_spacing };
        links = matches!(c, '\u{94D}' | '\u{9CD}' | '\u{ACD}' | '\u{B4D}' | '\u{C4D}' | '\u{D4D}') || links && c == '\u{200D}';
        if " \u{a0}\u{1361}\u{10100}\u{10101}\u{1039f}\u{1091f}".contains(c) {
            extra += q.word_spacing;
        }
    }
    extra
}

/// E158-M3: the parts of the text of a canvas that are shaped on their own: browsers have
/// no kerning with spaces there.
// shortcut: they do when the font has it in `GPOS`; ask the font when a page shows it.
/// E235-M3: in the order they are drawn in, from the left.
pub fn canvas_words(text: &str, rtl: bool) -> Vec<&str> {
    fn words(text: &str) -> impl Iterator<Item = &str> {
        text.split_inclusive(' ').flat_map(|w| {
            let (word, space) = w.split_at(w.len() - w.ends_with(' ') as usize);
            [word, space].into_iter().filter(|w| !w.is_empty())
        })
    }
    if !rtl && text.chars().all(|c| c < '\u{590}') {
        return words(text).collect();
    }
    let level = if rtl { unicode_bidi::Level::rtl() } else { unicode_bidi::Level::ltr() };
    let bidi = unicode_bidi::ParagraphBidiInfo::new(text, Some(level));
    let (levels, runs) = bidi.visual_runs(0..text.len());
    runs.into_iter()
        .flat_map(|run| {
            let part = &text[run.clone()];
            match levels[run.start].is_rtl() {
                true => vec![part],
                false => words(part).collect(),
            }
        })
        .collect()
}

/// E235-M3: the box around both, `[left, top, right, bottom]`.
pub fn around(a: Option<[f32; 4]>, b: [f32; 4]) -> [f32; 4] {
    let a = a.unwrap_or(b);
    [a[0].min(b[0]), a[1].min(b[1]), a[2].max(b[2]), a[3].max(b[3])]
}

/// Measures the advance width of a text string at a given font.
pub trait TextMeasurer {
    /// E235-M3: the hanging and the ideographic baseline of the font, in px above the
    /// alphabetic one.
    fn script_baselines(&self, font: &FontQuery) -> (f32, f32) {
        let m = self.line_metrics(font);
        (m.ascent * 0.8, -m.descent)
    }

    /// E235-M3: the box of what is drawn of `text` from the origin, `y` down: `[left, top,
    /// right, bottom]`; `None`: nothing, or that is not known.
    fn ink(&self, _text: &str, _font: &FontQuery) -> Option<[f32; 4]> {
        None
    }

    /// Advance width in px of `text` for the queried face/size.
    fn measure(&self, text: &str, font: &FontQuery) -> f32;

    /// Ascent/descent for one line of the queried face. Default: 0.8/0.2 of size.
    fn line_metrics(&self, font: &FontQuery) -> LineMetrics {
        LineMetrics {
            ascent: font.size * 0.8,
            descent: font.size * 0.2,
            line_gap: font.size * 0.2,
            x_height: font.size * 0.5,
            cap_height: font.size * 0.7,
            avg_char_width: font.size * 0.5,
            max_char_width: font.size * 0.5,
        }
    }

    /// E158-M3: how much closer than their widths say `a` and `b` are, which end and
    /// start two texts in this font on a line, `spaced` by one space or more.
    fn kern(&self, _a: char, _spaced: bool, _b: char, _font: &FontQuery) -> f32 {
        0.0
    }

    /// E108-M7: the metrics of the other faces that draw characters of `text`
    /// which the queried one does not have.
    fn fallback_metrics(&self, _text: &str, _font: &FontQuery) -> Vec<LineMetrics> {
        Vec::new()
    }

    /// E149-M2: a font that has a letter may be not for it (`unicode-range`).
    fn has_ranges(&self, _font: &FontQuery) -> bool {
        false
    }

    /// E149-M6: itself, for paint to draw a canvas with the fonts it was measured with.
    fn as_any(&self) -> Option<&dyn std::any::Any> {
        None
    }

    /// E152-M3: itself, for paint to draw the document with, too.
    fn into_any(self: std::rc::Rc<Self>) -> Option<std::rc::Rc<dyn std::any::Any>> {
        None
    }

    /// E152-M3: the fonts a document brings, if this has any of those.
    fn web_fonts(&self) -> Option<&dyn WebFonts> {
        None
    }
}

/// E152-M3: the fonts a document brings (`@font-face`, `FontFace`). One is asked for
/// when text needs it; [`WebFonts::load`] gets those, and what was measured before that
/// does not count.
pub trait WebFonts {
    /// The rules of the style sheets are these now; the URLs in them are absolute.
    fn set_rules(&self, rules: Vec<FontFaceRule>);

    /// Whether text was measured that needs a font which is not loaded.
    fn waits(&self) -> bool;

    /// Load what was asked for. `fetch` gives the files at some URLs.
    fn load(&self, fetch: &dyn Fn(&[String]) -> Vec<Option<Vec<u8>>>);

    /// All faces: those of the rules in their order, then those of scripts.
    fn faces(&self) -> Vec<WebFace>;

    /// A face of a script, not in use yet, of `rule` or `file`; its number.
    fn add(&self, rule: FontFaceRule, file: Option<Vec<u8>>) -> u32;

    /// Change a face of a script; `shown`: whether text may use it.
    fn change(&self, face: u32, change: &mut dyn FnMut(&mut WebFace));

    /// Whether a font is not loaded that text may need.
    fn pending(&self) -> bool;

    /// Ask for the fonts that these characters need, as far as is known.
    fn want(&self, characters: &str, font: &FontQuery);

    /// The faces text in this font needs.
    fn needed(&self, text: &str, font: &FontQuery) -> Vec<u32>;

    /// Have `load` get this face, too.
    fn ask(&self, face: u32);

    /// The fonts for another document, without what this one brings.
    fn fresh(&self) -> std::rc::Rc<dyn TextMeasurer>;
}

/// E152-M3: one of [`WebFonts::faces`].
#[derive(Debug, Clone, PartialEq)]
pub struct WebFace {
    pub number: u32,
    /// Of an `@font-face` rule.
    pub css: bool,
    pub shown: bool,
    pub rule: FontFaceRule,
    pub state: FaceState,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FaceState {
    Unloaded,
    Loaded,
    Error,
}

/// E152-M3: ask for the fonts the texts of the document need, so that it is laid out
/// once with them. What this does not see (generated text, `text-transform`) asks when
/// it is measured.
pub fn want_fonts(doc: &Document, styled: &StyledTree, m: &dyn TextMeasurer) {
    let Some(web) = m.web_fonts().filter(|w| w.pending()) else { return };
    let mut wanted: Vec<(&ComputedStyle, HashSet<char>)> = Vec::new();
    let same = |a: &ComputedStyle, b: &ComputedStyle| {
        a.font_family == b.font_family
            && (a.font_weight, a.font_style) == (b.font_weight, b.font_style)
            && a.font_variations() == b.font_variations()
    };
    let mut stack = vec![doc.root()];
    while let Some(id) = stack.pop() {
        let style = styled.get(id);
        if style.is_some_and(|s| s.display == Display::None) {
            continue;
        }
        for child in doc.children(id) {
            let NodeKind::Text(text) = doc.kind(child) else {
                stack.push(child);
                continue;
            };
            // Spaces need no font of their own.
            let Some(s) = style.filter(|_| !text.trim().is_empty()) else { continue };
            let at = wanted.iter().rposition(|w| same(w.0, s)).unwrap_or_else(|| {
                wanted.push((s, HashSet::new()));
                wanted.len() - 1
            });
            wanted[at].1.extend(text.chars().filter(|c| !c.is_whitespace()));
        }
    }
    for (s, characters) in wanted {
        web.want(&characters.into_iter().collect::<String>(), &font_of(s));
    }
}

/// The font of an element, without what is between its letters.
pub fn font_of(s: &ComputedStyle) -> FontQuery<'_> {
    FontQuery {
        family: &s.font_family,
        style: s.font_style,
        weight: s.font_weight,
        size: s.font_size,
        letter_spacing: 0.0,
        word_spacing: 0.0,
        features: s.font_features(),
        kerning: s.font_kerning,
        variations: s.font_variations(),
    }
}

/// E108-M4: `ch` and `ex` are those of the fonts `m` measures.
pub fn set_font_units(m: std::rc::Rc<dyn TextMeasurer>) {
    starfish_style::set_font_units(std::rc::Rc::new(move |s| {
        let size = if s.font_size > 0.0 { s.font_size } else { 100.0 };
        let q = FontQuery { size, ..font_of(s) };
        let lm = m.line_metrics(&q);
        // E218-M4
        let (line, cap) = (lm.normal_line_height() / size, lm.cap_height / size);
        let ic = if m.fallback_metrics("水", &q).is_empty() { m.measure("水", &q) / size } else { 1.0 };
        starfish_style::FontUnits { ch: m.measure("0", &q) / size, ex: lm.x_height / size, cap, ic, line, ..Default::default() }
    }));
}

/// E108-M9: what an image says of its own size (CSS Images 3 §5.1): an SVG file
/// may have just a width, a height or a ratio (width / height).
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct NaturalSize {
    pub width: Option<f32>,
    pub height: Option<f32>,
    pub ratio: Option<f32>,
}

impl NaturalSize {
    pub fn of(w: f32, h: f32) -> NaturalSize {
        NaturalSize { width: Some(w), height: Some(h), ratio: (w > 0.0 && h > 0.0).then_some(w / h) }
    }

    /// Its size where there is no box to fit it in: at most 300×150 for what it
    /// does not say.
    pub fn concrete(self) -> (f32, f32) {
        match (self.width, self.height, self.ratio) {
            (Some(w), Some(h), _) => (w, h),
            (Some(w), None, r) => (w, r.map_or(150.0, |r| w / r)),
            (None, Some(h), r) => (r.map_or(300.0, |r| h * r), h),
            (None, None, Some(r)) if r < 2.0 => (150.0 * r, 150.0),
            (None, None, r) => (300.0, 300.0 / r.unwrap_or(2.0)),
        }
    }
}

/// Supplies intrinsic image sizes to layout (§3.2). paint's `ImageStore`
/// implements it; tests use a stub. Mirrors the `TextMeasurer` injection pattern.
pub trait ImageSource {
    /// Intrinsic `(width, height)` in px of the image at `src`, or `None` for a
    /// missing / undecodable image (→ broken-image sizing).
    fn intrinsic_size(&self, src: &str) -> Option<(f32, f32)>;

    /// E160-M1: whether there is none, rather than that it is still on its way.
    fn missing(&self, src: &str) -> bool {
        self.intrinsic_size(src).is_none()
    }

    /// E108-M9: what it says of that itself.
    fn natural_size(&self, src: &str) -> Option<NaturalSize> {
        self.intrinsic_size(src).map(|(w, h)| NaturalSize::of(w, h))
    }

    /// E212-M3: from where to where each pixel row of `image`, drawn in this size, is more
    /// opaque than `threshold`. `None` where nothing is known of its pixels.
    fn filled_rows(
        &self,
        _image: &starfish_style::BgImage,
        _size: (f32, f32),
        _threshold: f32,
        _m: &dyn TextMeasurer,
    ) -> Option<Vec<Option<(u32, u32)>>> {
        None
    }
}

/// No-op source: every image is broken. Used by `layout_default` and tests that
/// don't exercise images.
pub struct NoImages;

impl ImageSource for NoImages {
    fn intrinsic_size(&self, _src: &str) -> Option<(f32, f32)> {
        None
    }
}

/// Crude default: every char (incl. space) advances `0.5 * font_size`; bold is
/// unchanged. Makes word widths predictable for wrapping tests.
pub struct DefaultMeasurer;

impl TextMeasurer for DefaultMeasurer {
    fn measure(&self, text: &str, font: &FontQuery) -> f32 {
        text.chars().count() as f32 * 0.5 * font.size + extra_spacing(text, font)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn q(size: f32, weight: u16) -> FontQuery<'static> {
        FontQuery {
            family: &[],
            style: FontStyle::Normal,
            weight: FontWeight(weight),
            size,
            letter_spacing: 0.0,
            word_spacing: 0.0,
            features: &[],
            kerning: FontKerning::Auto,
            variations: &[], // E46-M3
        }
    }

    #[test]
    fn default_per_char_width() {
        let m = DefaultMeasurer;
        // 5 chars * 0.5 * 16 = 40.
        assert_eq!(m.measure("hello", &q(16.0, 400)), 40.0);
        // space counts as a char.
        assert_eq!(m.measure(" ", &q(20.0, 700)), 10.0);
        assert_eq!(m.measure("", &q(16.0, 400)), 0.0);
    }

    #[test]
    fn default_letter_spacing_widens_per_char() {
        let m = DefaultMeasurer;
        let mut spaced = q(16.0, 400);
        spaced.letter_spacing = 5.0;
        // "abc": base 3*0.5*16=24, + 3*5 = 39.
        assert_eq!(m.measure("abc", &spaced), 24.0 + 15.0);
    }

    #[test]
    fn default_word_spacing_widens_at_spaces() {
        let m = DefaultMeasurer;
        let mut spaced = q(16.0, 400);
        spaced.word_spacing = 10.0;
        // "a b": base 3*0.5*16=24, + 1 space * 10 = 34.
        assert_eq!(m.measure("a b", &spaced), 24.0 + 10.0);
        // E134-M5: a no-break space separates words too.
        assert_eq!(m.measure("a\u{a0}b", &spaced), 24.0 + 10.0);
    }

    #[test]
    fn default_line_metrics() {
        let m = DefaultMeasurer;
        let lm = m.line_metrics(&q(10.0, 400));
        assert_eq!(lm.ascent, 8.0);
        assert_eq!(lm.descent, 2.0);
    }
}
