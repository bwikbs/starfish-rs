//! `querySelector` support: parse a selector string via `starfish-css`, then match via the *shared*
//! `starfish_style::matches` so `querySelector` and the cascade stay at exact
//! parity over the full selector subset (E7-M1 §6).

use boa_engine::{Context, JsResult};
use starfish_css::Selector;

/// E198-M3: the selector argument of `querySelector` and the like, which must be there.
pub(crate) fn selector_arg(args: &[boa_engine::JsValue], ctx: &mut Context) -> JsResult<String> {
    match args.is_empty() {
        true => Err(super::type_err("1 argument required, but only 0 present.")),
        false => super::node::arg_str(args, 0, ctx),
    }
}

/// E96-M2: the selector list for `querySelector*` / `matches` / `closest`, or
/// a `SyntaxError` when it does not parse or names a pseudo-class CSS does not
/// define (`:first`, `:visible`, …), so jQuery falls back to its own engine
/// instead of trusting an empty result.
pub(crate) fn selectors_or_throw(sel: &str, ctx: &mut Context) -> JsResult<Vec<Selector>> {
    match starfish_css::parse_selectors(sel) {
        // E151-M10: (no element is a pseudo-element.)
        Some(list) if !has_non_css_pseudo(sel) => {
            Ok(list.into_iter().filter(|s| s.pseudo_element().is_none()).collect())
        }
        _ => Err(super::interfaces::dom_err(ctx, "SyntaxError", &format!("'{sel}' is not a valid selector"))),
    }
}

/// Every standard pseudo-class name (Selectors 4 and the HTML spec), and the pseudo-elements
/// that one colon is enough for.
const CSS_PSEUDO_CLASSES: &str = "after before first-letter first-line active active-view-transition active-view-transition-type any-link autofill blank buffering checked closed \
    current default defined dir disabled empty enabled first-child first-of-type focus \
    focus-visible focus-within fullscreen future has has-slotted host host-context hover in-range \
    indeterminate invalid is lang last-child last-of-type link local-link modal muted not \
    nth-child nth-col nth-last-child nth-last-col nth-last-of-type nth-of-type only-child \
    only-of-type open optional out-of-range past paused picture-in-picture placeholder-shown \
    playing popover-open read-only read-write required root scope seeking stalled state \
    target target-within user-invalid user-valid valid visited volume-locked where";

/// Whether `sel` has a single-colon pseudo-class outside strings / attribute
/// brackets / escapes whose name is not a CSS one (vendor `-x-` names pass).
fn has_non_css_pseudo(sel: &str) -> bool {
    let b = sel.as_bytes();
    let (mut i, mut quote, mut bracket) = (0, 0u8, false);
    while i < b.len() {
        let c = b[i];
        i += 1;
        match c {
            b'\\' => i += 1,
            _ if quote != 0 => quote = if c == quote { 0 } else { quote },
            b'"' | b'\'' => quote = c,
            b'[' => bracket = true,
            b']' => bracket = false,
            b':' if !bracket => {
                if b.get(i) == Some(&b':') {
                    i += 1; // pseudo-element: left to the css parser
                    continue;
                }
                let start = i;
                while i < b.len() && (b[i].is_ascii_alphanumeric() || b"-_".contains(&b[i])) {
                    i += 1;
                }
                let name = sel[start..i].to_ascii_lowercase();
                let css = CSS_PSEUDO_CLASSES
                    .split_ascii_whitespace()
                    .any(|n| n == name);
                if !name.starts_with('-') && !css {
                    return true;
                }
            }
            _ => {}
        }
    }
    false
}

/// Whether `element` (an Element node) matches `selector`. Delegates to the
/// shared cascade matcher for parity.
pub(crate) use starfish_style::matches as matches_selector;
