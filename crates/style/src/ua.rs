//! User-Agent default stylesheet (§6). Parsed via starfish-css at startup.

use std::rc::Rc;

use starfish_css::{parse_stylesheet, Stylesheet};

const UA_CSS: &str = r#"
/* E234-M5: view transitions; what each one adds is made with it. (`:root` would make each
   element match on its own.) */
html { view-transition-name: root }
html::view-transition { position: fixed !important; inset: 0 }
html::view-transition-group(*) { position: absolute; top: 0; left: 0; animation-duration: .25s; animation-fill-mode: both }
html::view-transition-image-pair(*) { position: absolute; inset: 0 }
html::view-transition-old(*), html::view-transition-new(*) {
  position: absolute; inset-block-start: 0; inline-size: 100%; block-size: auto }
html::view-transition-image-pair(*), html::view-transition-old(*), html::view-transition-new(*) {
  animation-duration: inherit; animation-fill-mode: inherit; animation-delay: inherit;
  animation-timing-function: inherit; animation-iteration-count: inherit;
  animation-direction: inherit; animation-play-state: inherit }
html, body, div, p, section, article, header, footer, nav, main, aside,
h1, h2, h3, h4, h5, h6, ul, ol, dl, dt, dd, blockquote, pre,
figure, figcaption, address, hr, form, center, listing, xmp, plaintext { display: block }

table   { display: table; border-collapse: separate; border-spacing: 2px; box-sizing: border-box }
tr      { display: table-row }
td, th  { display: table-cell }
thead   { display: table-header-group }
tbody   { display: table-row-group }
tfoot   { display: table-footer-group }
tr, thead, tbody, tfoot { border-color: inherit }
th      { font-weight: bold; text-align: center }
caption { display: table-caption }
/* E40-M3: they generate no boxes; the table layout reads them from the DOM. */
li       { display: list-item }
col      { display: table-column }
colgroup { display: table-column-group }

span, a, b, i, em, strong, small, code, label, abbr, cite, q, sub, sup,
u, s, mark, br { display: inline }

button, input, select, textarea { display: inline-block }

progress, meter { display: inline-block; vertical-align: -.2em } /* E39-M1: gauges get a replaced box */

slot { display: contents } /* E34-M1: slotted content lays out in the parent flow */

details, summary { display: block } /* E36-M1 */
summary { counter-increment: list-item 0 } /* HTML §15.5.5: no number in a list around it */

/* E217-M1: `layout/src/ruby.rs` pairs them; <rp> parenthesis fallback is not rendered. */
ruby { display: ruby }
rb   { display: ruby-base }
rtc  { display: ruby-text-container }
rt   { display: ruby-text }
rt, rtc { font-size: 50%; line-height: normal; text-emphasis: none }
rp   { display: none }

/* E36-M2: a <dialog> is block when open, hidden otherwise; the global `hidden`
   attribute hides any element. An open dialog gets a bordered, padded box. */
dialog { display: block; border: 2px solid #767676; padding: 16px }
dialog:not([open]) { display: none }
/* E108-M5: as Chrome's: centred across the page, a modal one in the window.
   shortcut: a modal dialog is not in a real top layer; z-index puts it above
   the page unless an ancestor makes its own stacking context or containing
   block, and it has no ::backdrop. */
dialog { position: absolute; inset-inline: 0; width: fit-content; height: fit-content; margin: auto;
         border: solid; color: CanvasText; background-color: Canvas }
dialog:modal { position: fixed; inset-block: 0; overflow: auto; z-index: 2147483647;
               max-width: calc(100% - 6px - 2em); max-height: calc(100% - 6px - 2em) }
[hidden] { display: none }

/* E36-M3: a [popover] element is hidden until its internal open flag is set
   (via showPopover/togglePopover, reflected by :popover-open). The open one
   gets a bordered, padded box; :popover-open outspecs [popover] so it wins. */
[popover] { position: fixed; inset: 0; width: fit-content; height: fit-content; margin: auto;
  border: solid; padding: .25em; overflow: auto; color: CanvasText; background-color: Canvas }
[popover]:not(:popover-open):not(dialog[open]) { display: none }
[popover]:popover-open { display: block;
  z-index: 2147483647 /* E142-M1: above what is contained, as a modal dialog */ }

/* E39-M2: fieldset groups with a border + legend; datalist is not rendered. */
svg    { overflow: clip }
iframe { border: 2px inset }
fieldset { display: block; border: 2px groove #efefef; padding-block: .35em .625em; padding-inline: .75em; margin-inline: 2px }
legend { display: block; padding-inline: 2px }
datalist { display: none }

/* E53-M3: auto-quoting of <q>. E115-M4: `quotes` stays `auto` (the marks
   of the language, `counters::auto_quotes`). */
q::before { content: open-quote }
q::after  { content: close-quote }

head, title, meta, link, style, script, base { display: none }
track  { display: none } /* E61-M3: <track> is metadata, never rendered */
template { display: none } /* E63-M1: <template> content is inert, never rendered */
noscript { display: none } /* E63-M3: scripts run, so <noscript> content is not rendered */

body   { margin: 8px }
p      { margin-block: 1em }
h1     { margin-block: .67em; font-size: 2em; font-weight: bold }
h2     { margin-block: .83em; font-size: 1.5em; font-weight: bold }
h3     { margin-block: 1em; font-size: 1.17em; font-weight: bold }
h4     { margin-block: 1.33em; font-weight: bold }
h5     { margin-block: 1.67em; font-size: .83em; font-weight: bold }
h6     { margin-block: 2.33em; font-size: .67em; font-weight: bold }
/* A list in a list has no margins (and another marker): `hints.rs`. */
ul, ol { margin-block: 1em; padding-inline-start: 40px }
ul     { list-style-type: disc }
ol     { list-style-type: decimal }
ol, ul, menu { counter-reset: list-item } /* E236-M2; with `start` and `reversed`: `hints.rs` */
b, strong { font-weight: bold }

/* E87-M5: the rest of the common rendering defaults (HTML §15.3). */
i, em, cite, var, dfn, address { font-style: italic }
u, ins { text-decoration: underline }
s, strike, del { text-decoration: line-through }
/* `a[href]`, not `:any-link`: a pseudo-class here would turn the cascade
   cache off for every page. */
a[href] { color: LinkText; text-decoration: underline }
mark { background: yellow; color: black }
small, sub, sup { font-size: smaller }
big { font-size: larger }
/* E89-M1: vertical alignment (HTML §15.3.3, §15.3.8). */
sub { vertical-align: sub }
sup { vertical-align: super }
thead, tbody, tfoot, tr { vertical-align: middle }
td, th { vertical-align: inherit; padding: 1px }
code, kbd, samp, tt, pre, listing, xmp, plaintext { font-family: monospace; text-autospace: no-autospace }
pre, listing, xmp, plaintext { white-space: pre; margin-block: 1em }
video { object-fit: contain }
blockquote, figure { margin-block: 1em; margin-inline: 40px }
dl     { margin-block: 1em }
dd     { margin-inline-start: 40px }
center { text-align: center }
hr     { margin-block: .5em; margin-inline: auto; border: 1px inset; color: gray }

/* E108-M7: controls have a font of their own, at its own line height. */
input, textarea, select, button {
  font: 13.3333px Arial; letter-spacing: normal; word-spacing: normal; text-transform: none;
  text-indent: 0; text-align: start;
}
input[type=checkbox] { margin: 3px 3px 3px 4px; box-sizing: border-box }
input[type=radio] { margin: 3px 3px 0 5px; box-sizing: border-box }
input[type=range] { margin: 2px }
input[type=search], progress, meter { box-sizing: border-box } /* E159-M1 */
input[type=color] { box-sizing: border-box; border: 1px solid #767676; padding: 1px 2px; background: ButtonFace }
input:not([type]), input[type=""], input[type=text], input[type=search], input[type=email],
input[type=url], input[type=tel], input[type=password], input[type=number],
input[type=date], input[type=time], input[type=month], input[type=week],
input[type=datetime-local], textarea {
  border: 2px solid #767676; padding: 1px 2px; background: Field; color: FieldText;
}
textarea { border-width: 1px; padding: 2px; font-family: monospace }
input[type=date], input[type=time], input[type=month], input[type=week],
input[type=datetime-local] { padding: 0 0 0 1px; font-family: monospace }
input::placeholder, textarea::placeholder { color: #757575 } /* E136-M7 */
button, input[type=button], input[type=submit], input[type=reset] {
  border: 2px solid #767676; padding: 1px 6px; background: ButtonFace;
  color: ButtonText; text-align: center; box-sizing: border-box;
}
select { border: 1px solid #767676; background: ButtonFace; color: FieldText; box-sizing: border-box }
select[multiple], select[size]:not([size="1"]):not([size="0"]) { vertical-align: text-bottom; background: Field; border-radius: 2px } /* E108-M6: 0 is no size */
option, optgroup { display: none }

/* E64-M1: the HTML `dir` attribute is a presentational hint mapping to the CSS
   `direction` property. `<bdo>` additionally forces `unicode-bidi: bidi-override`
   so its content is laid out in the explicit base direction. These are
   exact-value selectors, so `dir=auto` (M3) does NOT match. <bdo>/<bdi> are
   absent from the inline list above and default to inline display already. */
[dir=ltr] { direction: ltr; unicode-bidi: isolate }
[dir=rtl] { direction: rtl; unicode-bidi: isolate }
[dir=auto i] { unicode-bidi: isolate }
pre[dir=auto i], textarea[dir=auto i] { unicode-bidi: plaintext }
bdo[dir] { unicode-bidi: isolate-override }
/* E64-M2: `<bdi>` isolates its content from the surrounding bidi paragraph —
   the surrounding text treats the bdi as a single neutral object, and the bdi's
   own content reorders internally per its own direction. */
bdi { unicode-bidi: isolate }

input[type=hidden] { display: none }
input:disabled, textarea:disabled, select:disabled, button:disabled,
option:disabled, optgroup:disabled {
  color: light-dark(#545454, #aaa); background: light-dark(#efefef4d, #3b3b3b4d); border-color: #7676764d;
}
button:disabled, input[type=button]:disabled, input[type=submit]:disabled, input[type=reset]:disabled {
  color: light-dark(#1010104d, #ffffff4d); background: ButtonFace;
}
select:disabled { color: light-dark(#1010104d, #ffffff4d) }
"#;

/// E90-M5: the quirks-mode additions (HTML §15.3.1, §15.3.7): tables do not
/// inherit font and text alignment. Plain tag selectors only — a pseudo-class
/// would turn the cascade cache off.
const QUIRKS_CSS: &str = r#"
form { margin-block-end: 1em }
table { text-indent: initial; font-weight: initial; font-style: initial; font-variant: initial; font-size: initial;
        line-height: initial; white-space: initial; text-align: initial }
"#;

thread_local! {
    // E94-M5: the text is constant, so each sheet is parsed once per thread.
    static UA: Rc<Stylesheet> = Rc::new(parse_stylesheet(UA_CSS));
    static UA_QUIRKS: Rc<Stylesheet> = Rc::new(parse_stylesheet(&[UA_CSS, QUIRKS_CSS].concat()));
}

/// The parsed UA default stylesheet (plus the quirks rules for a quirks-mode
/// document).
pub(crate) fn ua_stylesheet(quirks: bool) -> Rc<Stylesheet> {
    if quirks {
        UA_QUIRKS.with(Rc::clone)
    } else {
        UA.with(Rc::clone)
    }
}

#[cfg(test)]
mod e94_tests {
    use super::*;

    #[test]
    fn ua_sheets_are_parsed_once_and_match_the_text() {
        let (ua, quirks) = (ua_stylesheet(false), ua_stylesheet(true));
        assert!(Rc::ptr_eq(&ua, &ua_stylesheet(false)));
        assert!(Rc::ptr_eq(&quirks, &ua_stylesheet(true)));
        let text = |s: &Stylesheet| format!("{s:?}");
        assert_eq!(text(&ua), text(&parse_stylesheet(UA_CSS)));
        let q = parse_stylesheet(&[UA_CSS, QUIRKS_CSS].concat());
        assert_eq!(text(&quirks), text(&q));
    }
}
