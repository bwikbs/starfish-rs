//! E235-M3: the CSS of the text attributes of a canvas 2D context.

use crate::computed::ComputedStyle;
use crate::properties::{apply_declaration, declaration_valid, has_var, EmContext};
use crate::{serialize, Viewport};
use starfish_css::Component;

/// What `ctx.font = text` sets, as the getter gives it; `None`: it is ignored. `base`: the
/// style that relative sizes are about, that of the canvas element.
// shortcut: `rem` is that of `base`; give it the root's when a page shows it.
pub fn font(text: &str, base: Option<&ComputedStyle>) -> Option<String> {
    // (The size `math` is the initial one without a parent.)
    let math = text.strip_prefix("math ").map(|family| format!("medium {family}"));
    let text = math.as_deref().filter(|_| base.is_none()).unwrap_or(text);
    let sheet = starfish_css::parse_stylesheet(&format!("*{{font:{text}"));
    let [rule] = &sheet.rules[..] else { return None };
    let [decl] = &rule.declarations[..] else { return None };
    let plain = !text.trim_end().ends_with(';') && !decl.important;
    let wide = |c: &Component| {
        let words = ["inherit", "initial", "unset", "revert", "revert-layer", "default"];
        matches!(c, Component::Keyword(k) if words.iter().any(|w| k.eq_ignore_ascii_case(w)))
    };
    let parts = &decl.value.components;
    let fixed = !parts.iter().any(wide) && !has_var(parts);
    if !plain || !fixed || declaration_valid("font", text) == Some(false) {
        return None;
    }
    let mut style = base.cloned().unwrap_or_else(|| {
        let mut s = ComputedStyle::initial();
        (s.font_size, s.font_family) = (10.0, vec!["sans-serif".into()]);
        s
    });
    apply(&mut style, decl);
    for name in &mut style.font_family {
        let lower = name.to_ascii_lowercase();
        if ["serif", "sans-serif", "monospace", "cursive", "fantasy", "system-ui", "math"].contains(&lower.as_str()) {
            *name = lower;
        }
    }
    let get = |name: &str| match name {
        "line-height" => "normal".into(),
        "font-weight" if style.font_weight.0 == 700 => "bold".into(),
        name => serialize::value(&style, None, name).unwrap_or_default(),
    };
    serialize::shorthand("font", &get).filter(|s| !s.is_empty())
}

/// The style of text with these declarations, `font` first.
pub fn text(declarations: &str) -> ComputedStyle {
    let mut style = ComputedStyle::initial();
    let sheet = starfish_css::parse_stylesheet(&format!("*{{{declarations}}}"));
    sheet.rules.iter().flat_map(|r| &r.declarations).for_each(|d| apply(&mut style, d));
    style
}

fn apply(style: &mut ComputedStyle, decl: &starfish_css::Declaration) {
    let none = Default::default();
    let ctx = EmContext {
        parent_font_size: style.font_size,
        root_font_size: style.font_size,
        viewport: Viewport::default(),
        counter_styles: &none,
    };
    let ctx = ctx.of_font(style, None);
    apply_declaration(style, decl, ctx, &Default::default());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_font_is_kept_as_css_has_it() {
        let of = |t: &str| font(t, None);
        for (text, want) in [
            ("20PX   SERIF", "20px serif"),
            ("small-caps italic 400 12px/2 Unknown Font, sans-serif", "italic small-caps 12px \"Unknown Font\", sans-serif"),
            ("bold 1em a", "bold 10px a"),
            ("300 1000% serif", "300 100px serif"),
            ("math serif", "16px serif"),
        ] {
            assert_eq!(of(text).as_deref(), Some(want), "{text}");
        }
        for bad in ["", "bogus", "inherit", "10px {bogus}", "10px initial", "var(--x, 10px a)", "1em a; margin: 1px", "1em a;", "1em a !important", "1em a} b{color:red"] {
            assert_eq!(of(bad), None, "{bad}");
        }
        let base = text("font: 144px serif");
        assert_eq!(font("50% serif", Some(&base)).as_deref(), Some("72px serif"));
    }

    #[test]
    fn spacing_follows_the_font() {
        let s = text("font:20px serif;letter-spacing:1em;word-spacing:-2px;font-kerning:none");
        assert_eq!((s.letter_spacing, s.word_spacing), (20.0, -2.0));
        assert_eq!(s.font_kerning, crate::FontKerning::None);
    }
}
