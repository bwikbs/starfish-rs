//! `@media` query evaluation (E13-M3). A query is a comma-separated list of
//! conditions (OR); a condition is a media type plus `and`-joined features,
//! optionally negated. Evaluated against the render [`Viewport`].

use starfish_css::{
    MediaCondition, MediaFeature, MediaQuery, MediaType, Orientation, RangeAxis, RangeFeature,
};

use crate::Viewport;

/// Whether `q` matches `vp`. Comma-separated conditions are OR'd; empty
/// conditions never match.
pub fn media_matches(q: &MediaQuery, vp: Viewport) -> bool {
    q.conditions.iter().any(|c| condition_matches(c, vp))
}

/// One condition: the media type must apply (screen-only engine: All/Screen →
/// true, Print → false) AND every feature must match; then `not` flips it.
fn condition_matches(c: &MediaCondition, vp: Viewport) -> bool {
    let type_ok = match c.media_type {
        MediaType::All | MediaType::Screen => true,
        MediaType::Print => false,
    };
    let ok = type_ok && c.features.iter().all(|f| feature_matches(f, vp));
    // E121-M2: an unknown feature is neither true nor false, and so is its
    // negation (Media Queries 4 §3.2).
    if c.negated {
        !ok && !c.features.contains(&MediaFeature::Unknown)
    } else {
        ok
    }
}

fn feature_matches(f: &MediaFeature, vp: Viewport) -> bool {
    match f {
        MediaFeature::MinWidth(v) => vp.width >= *v,
        MediaFeature::MaxWidth(v) => vp.width <= *v,
        MediaFeature::MinHeight(v) => vp.height >= *v,
        MediaFeature::MaxHeight(v) => vp.height <= *v,
        MediaFeature::Orientation(Orientation::Portrait) => vp.height > vp.width,
        MediaFeature::Orientation(Orientation::Landscape) => vp.width >= vp.height,
        // E27-M1 range syntax.
        MediaFeature::Range(r) => range_matches(r, vp),
        // E27-M2 user-preference + interaction features.
        MediaFeature::PrefersColorScheme(s) => vp.prefs.color_scheme == *s,
        MediaFeature::PrefersReducedMotion(b) => vp.prefs.reduced_motion == *b,
        MediaFeature::PrefersContrast(c) => vp.prefs.contrast == *c,
        MediaFeature::Pointer(p) => vp.prefs.pointer == *p,
        MediaFeature::Hover(h) => vp.prefs.hover == *h,
        // E27-M3 dimensional features.
        MediaFeature::MinAspectRatio(r) => vp.height > 0.0 && vp.width / vp.height >= *r,
        MediaFeature::MaxAspectRatio(r) => vp.height > 0.0 && vp.width / vp.height <= *r,
        MediaFeature::MinResolution(v) => vp.prefs.dpr >= *v,
        MediaFeature::MaxResolution(v) => vp.prefs.dpr <= *v,
        MediaFeature::Fixed(b) => *b, // E107-M5
        // Unknown / unmodelled feature → never matches.
        MediaFeature::Unknown => false,
    }
}

/// Evaluate a range feature against the viewport (E27-M1).
fn range_matches(r: &RangeFeature, vp: Viewport) -> bool {
    // E107-M5: the device is the viewport, an 8-bit-per-channel colour screen
    // (no palette, not monochrome, not a grid / tty).
    // shortcut: device-* = the viewport (no separate screen size), pass the
    // screen size through `Viewport` if a shell needs it.
    let ratio = if vp.height > 0.0 {
        vp.width / vp.height
    } else {
        0.0
    };
    let v = match r.axis {
        RangeAxis::Width | RangeAxis::DeviceWidth => vp.width,
        RangeAxis::Height | RangeAxis::DeviceHeight => vp.height,
        RangeAxis::AspectRatio | RangeAxis::DeviceAspectRatio => ratio,
        RangeAxis::Resolution => vp.prefs.dpr,
        RangeAxis::Color => 8.0,
        RangeAxis::ColorIndex | RangeAxis::Monochrome | RangeAxis::Grid => 0.0,
    };
    let lo_ok = r.lower.is_none_or(|b| {
        if b.inclusive {
            v >= b.value
        } else {
            v > b.value
        }
    });
    let hi_ok = r.upper.is_none_or(|b| {
        if b.inclusive {
            v <= b.value
        } else {
            v < b.value
        }
    });
    lo_ok && hi_ok
}

#[cfg(test)]
mod e107_tests {
    use super::*;
    use starfish_css::parse_media_query;

    fn m(q: &str) -> bool {
        media_matches(&parse_media_query(q), Viewport::from_width(800.0))
    }

    /// E107-M5: the device features of an 8-bit colour screen.
    #[test]
    fn color_grid_and_device_features() {
        for q in [
            "(color)",
            "(min-color: 1)",
            "(color: 8)",
            "(color-index: 0)",
            "(max-color-index: 0)",
            "(monochrome: 0)",
            "(grid: 0)",
            "(min-device-width: 1px)",
            "(device-width: 800px)",
            "(min-device-aspect-ratio: 1/100)",
            "(device-aspect-ratio: 4/3)",
            "(aspect-ratio: 4 / 3)",
            "(width: 800px)",
            "(width > 8in)",
            "(color > 2)",
            "(1 < color <= 8)",
        ] {
            assert!(m(q), "{q}");
        }
        for q in [
            "(color-index)",
            "(monochrome)",
            "(min-monochrome: 1)",
            "(grid)",
            "(grid: 1)",
            "(max-device-width: 799px)",
            "(color: 1.5)",
            "(color: 8px)",
        ] {
            assert!(!m(q), "{q}");
        }
    }

    #[test]
    fn resolution_units() {
        for q in [
            "(min-resolution: 96dpi)",
            "(resolution: 1dppx)",
            "(resolution: 1x)",
            "(max-resolution: 38dpcm)",
            "(resolution >= 1dppx)",
            "(resolution)",
        ] {
            assert!(m(q), "{q}");
        }
        assert!(!m("(min-resolution: 97dpi)"));
        assert!(!m("(resolution: 1px)"));
    }

    #[test]
    fn discrete_features_and_only() {
        for q in [
            "(scripting: enabled)",
            "(scripting)",
            "(update: fast)",
            "(update)",
            "(overflow-block: scroll)",
            "(overflow-inline: scroll)",
            "(display-mode: browser)",
            "(any-hover: hover)",
            "(any-pointer: fine)",
            "(hover)",
            "only screen and (min-width: 100px)",
            "not print",
        ] {
            assert!(m(q), "{q}");
        }
        for q in [
            "(scripting: none)",
            "(update: slow)",
            "(overflow-block: paged)",
            "(display-mode: standalone)",
            "(scan: progressive)",
            "only print",
        ] {
            assert!(!m(q), "{q}");
        }
    }
}
