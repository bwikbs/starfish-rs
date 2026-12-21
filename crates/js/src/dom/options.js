// E114-M1: the script view of a `<select>`'s choice (E101-M6), over the
// selectedness the engine keeps (`starfish_dom`, `select.rs`), so a pick in
// the popup, form submission and `:checked` see what scripts set, and the
// `selected` attribute stays `defaultSelected`. Evaluated after `html.js`
// with the natives of `options.rs`.
// shortcut: `options` is a static NodeList of every `<option>` below the
// select, not an HTMLOptionsCollection of its list of options; E114-M2.
(function (doc, native) {
  'use strict';
  const g = globalThis;
  const S = g.HTMLSelectElement.prototype, O = g.HTMLOptionElement.prototype;
  const prop = (p, k, get, set) => Object.defineProperty(p, k, { get, set, enumerable: true, configurable: true });
  const opts = (s) => native.options(s);
  // Select `o` (none when it is undefined), deselecting every other option.
  const pick = (s, o) => {
    for (const x of opts(s)) if (x !== o) native.setSelectedness(x, false);
    if (o) native.setSelectedness(o, true);
  };
  prop(S, 'options', function () { return this.querySelectorAll('option'); });
  prop(S, 'length', function () { return opts(this).length; });
  prop(S, 'selectedIndex', function () { return opts(this).indexOf(native.selectedOptions(this)[0]); },
    function (i) { pick(this, opts(this)[i]); });
  prop(S, 'selectedOptions', function () { return native.selectedOptions(this); });
  prop(S, 'value', function () { const o = native.selectedOptions(this)[0]; return o ? o.value : ''; },
    function (v) { pick(this, opts(this).find((o) => o.value === String(v))); });
  prop(O, 'selected', function () { return native.selectedness(this); },
    function (v) { native.setSelectedness(this, !!v); });
})
