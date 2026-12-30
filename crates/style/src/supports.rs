//! `@supports` condition evaluation (E24-M2).

use starfish_css::SupportsCondition;

use crate::properties::declaration_supported;
use crate::Viewport;

/// Whether a `@supports` condition holds. `Unknown` never matches.
///
/// NOTE: this deviates from CSS's 3-valued logic for negated unknowns — the
/// spec keeps `not <general-enclosed>` false, while here `Not(Unknown)`
/// evaluates to true. Acceptable for the supported condition subset.
/// Whether the `@supports` condition `text` holds, also without the parentheses around
/// it (E204-M1: CSS Conditional 3 §7.5, `CSS.supports("width: 1px")`).
pub fn supports_text(text: &str) -> bool {
    let holds = |text: &str| {
        let sheet = starfish_css::parse_stylesheet(&format!("@supports {text} {{}}"));
        matches!(&sheet.supports_blocks[..], [b] if supports_matches(&b.condition, Viewport::from_width(800.0)))
    };
    holds(text) || holds(&format!("({text})"))
}

pub(crate) fn supports_matches(cond: &SupportsCondition, vp: Viewport) -> bool {
    match cond {
        SupportsCondition::Decl(d) => declaration_supported(d, vp),
        SupportsCondition::Not(inner) => !supports_matches(inner, vp),
        SupportsCondition::And(list) => list.iter().all(|c| supports_matches(c, vp)),
        SupportsCondition::Or(list) => list.iter().any(|c| supports_matches(c, vp)),
        SupportsCondition::Unknown => false,
    }
}

#[cfg(test)]
mod tests {
    use super::supports_text;

    #[test]
    fn a_declaration_needs_no_parentheses() {
        for (text, holds) in [
            ("width: 1px", true),
            ("(width: 1px)", true),
            ("not (width: 1px)", false),
            ("width: x", false),
            ("width", false),
            ("container-type: size", true),
            ("container-type: none", false),
            ("container: a b / size", true),
            ("container: a / b", false),
            ("container-name: none none", false),
        ] {
            assert_eq!(supports_text(text), holds, "{text}");
        }
    }
}
