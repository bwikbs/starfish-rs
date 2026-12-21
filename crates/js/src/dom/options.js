// E114-M1: the script view of a `<select>`'s choice (E101-M6), over the
// selectedness the engine keeps (`starfish_dom`, `select.rs`), so a pick in
// the popup, form submission and `:checked` see what scripts set, and the
// `selected` attribute stays `defaultSelected`. Evaluated after `html.js`
// with the natives of `options.rs`.
// E114-M2: `options` (an HTMLOptionsCollection) and `selectedOptions` are
// live and [SameObject], over the select's list of options; the collection's
// and the select's `length` setter, `add`, `remove`, `item`, `namedItem` and
// indexed setter, `select.type`, and `option.index` / `text` / `label` /
// `value` / `disabled` by the spec.
// shortcut: a collection answers `length`, `item`, `namedItem` and its
// iterator itself (html.js keeps its lists private), so
// `HTMLCollection.prototype.item.call(select.options, 0)` throws; and a
// `<select>` has no indexed getter / setter (`select[0]`: use `options`).
// Share html.js's collection maker when a page needs either.
(function (doc, native) {
  'use strict';
  const g = globalThis;
  const S = g.HTMLSelectElement.prototype, O = g.HTMLOptionElement.prototype, C = g.HTMLOptionsCollection.prototype;
  const XHTML = 'http://www.w3.org/1999/xhtml', SVG = 'http://www.w3.org/2000/svg';
  const define = Object.defineProperty;
  const prop = (p, k, get, set) => define(p, k, { get, set, enumerable: true, configurable: true });
  const methods = (p, obj) => {
    for (const k of Object.keys(obj)) define(p, k, { value: obj[k], writable: true, enumerable: true, configurable: true });
  };
  const opts = (s) => native.options(s);
  const index = (k) => (typeof k === 'string' && /^(0|[1-9]\d*)$/.test(k) && k < 2 ** 32 - 1 ? Number(k) : -1);
  const nameOf = (list, k) => (k === '' ? null : list.find((e) => e.id === k || e.getAttribute('name') === k) || null);

  // A live collection of `list()`; `setAt(i, v)` / `setLength(n)`: its
  // indexed and `length` setters, if it has them.
  const collection = (proto, list, setAt, setLength) => {
    const own = {
      item(i) { return list()[i >>> 0] || null; },
      namedItem(k) { return nameOf(list(), String(k)); },
      [Symbol.iterator]() { return list()[Symbol.iterator](); },
    };
    const get = (t, k) => {
      const i = index(k);
      if (i >= 0) return list()[i];
      return typeof k === 'string' && !(k in t) ? nameOf(list(), k) || undefined : undefined;
    };
    return new Proxy(Object.create(proto), {
      get(t, k, r) {
        if (k === 'length') return list().length;
        if (Object.prototype.hasOwnProperty.call(own, k)) return own[k];
        const e = get(t, k);
        return e === undefined ? Reflect.get(t, k, r) : e;
      },
      has(t, k) { return get(t, k) !== undefined || k in t; },
      ownKeys(t) { return [...list().keys()].map(String).concat(Reflect.ownKeys(t)); },
      getOwnPropertyDescriptor(t, k) {
        const e = get(t, k);
        return e === undefined ? Reflect.getOwnPropertyDescriptor(t, k) : { value: e, enumerable: index(k) >= 0, configurable: true, writable: !!setAt };
      },
      set(t, k, v, r) {
        if (setLength && k === 'length') { setLength(v); return true; }
        if (index(k) >= 0) { if (!setAt) return false; setAt(index(k), v); return true; }
        return Reflect.set(t, k, v, r);
      },
    });
  };

  const blank = (s) => s.ownerDocument.createElementNS(XHTML, 'option');
  const setLength = (s, v) => {
    const n = v >>> 0, list = opts(s);
    if (n > 100000) return;
    if (n > list.length) {
      const f = s.ownerDocument.createDocumentFragment();
      for (let i = list.length; i < n; i++) f.appendChild(blank(s));
      s.appendChild(f);
    } else for (const o of list.slice(n)) o.remove();
  };
  const removeAt = (s, i) => {
    const o = opts(s)[i | 0];
    if (o) o.remove();
  };
  const setAt = (s, i, v) => {
    if (v === null) return removeAt(s, i);
    if (!(v instanceof g.HTMLOptionElement)) throw new TypeError("Failed to set an indexed property on 'HTMLOptionsCollection': the value is not an HTMLOptionElement.");
    const list = opts(s), n = i - list.length;
    if (n > 0) {
      const f = s.ownerDocument.createDocumentFragment();
      for (let k = 0; k < n; k++) f.appendChild(blank(s));
      s.appendChild(f);
    }
    if (n >= 0) s.appendChild(v);
    else list[i].parentNode.replaceChild(v, list[i]);
  };
  const add = (s, e, before) => {
    if (!(e instanceof g.HTMLOptionElement || e instanceof g.HTMLOptGroupElement)) throw new TypeError("Failed to execute 'add': the element is not an option or optgroup.");
    if (e.contains(s)) throw new g.DOMException('The new element is an ancestor of the select.', 'HierarchyRequestError');
    let at = null;
    if (before instanceof g.HTMLElement) {
      if (before === s || !s.contains(before)) throw new g.DOMException('The node before which the new element is to be inserted is not in the select.', 'NotFoundError');
      at = before;
    } else if (before !== undefined && before !== null) at = opts(s)[before | 0] || null;
    if (at === e) return;
    (at ? at.parentNode : s).insertBefore(e, at);
  };
  const selectedIndex = (s) => {
    const o = native.selectedOptions(s)[0];
    return o ? opts(s).indexOf(o) : -1;
  };
  const setSelectedIndex = (s, i) => native.selectOnly(s, opts(s)[i | 0] || null);

  // [SameObject]: one collection per select.
  const once = () => {
    const made = new WeakMap();
    return (s, make) => {
      let c = made.get(s);
      if (!c) made.set(s, (c = make()));
      return c;
    };
  };
  const optionsOf = once(), selectedOf = once(), owner = new WeakMap();
  prop(S, 'options', function () {
    return optionsOf(this, () => {
      const c = collection(C, () => opts(this), (i, v) => setAt(this, i, v), (n) => setLength(this, n));
      owner.set(c, this);
      return c;
    });
  });
  prop(S, 'selectedOptions', function () {
    return selectedOf(this, () => collection(g.HTMLCollection.prototype, () => native.selectedOptions(this)));
  });
  prop(S, 'length', function () { return opts(this).length; }, function (n) { setLength(this, n); });
  prop(S, 'type', function () { return this.hasAttribute('multiple') ? 'select-multiple' : 'select-one'; });
  prop(S, 'selectedIndex', function () { return selectedIndex(this); }, function (i) { setSelectedIndex(this, i); });
  prop(S, 'value', function () { const o = native.selectedOptions(this)[0]; return o ? o.value : ''; },
    function (v) { v = String(v); native.selectOnly(this, opts(this).find((o) => o.value === v) || null); });
  methods(S, {
    item(i) { return opts(this)[i >>> 0] || null; },
    namedItem(k) { return nameOf(opts(this), String(k)); },
    add(e, before) { add(this, e, before); },
    remove(i) {
      if (arguments.length === 0) return g.Element.prototype.remove.call(this);
      removeAt(this, i);
    },
  });
  prop(C, 'selectedIndex', function () { return selectedIndex(owner.get(this)); }, function (i) { setSelectedIndex(owner.get(this), i); });
  methods(C, {
    add(e, before) { add(owner.get(this), e, before); },
    remove(i) { removeAt(owner.get(this), i); },
  });

  // `option.text`: the descendant text, not in an HTML or SVG `<script>`,
  // ASCII white space stripped and collapsed.
  const text = (o) => {
    let s = '';
    const walk = (n) => {
      for (let c = n.firstChild; c; c = c.nextSibling) {
        if (c.nodeType === 3 || c.nodeType === 4) s += c.data;
        else if (c.nodeType === 1 && !(c.localName === 'script' && (c.namespaceURI === XHTML || c.namespaceURI === SVG))) walk(c);
      }
    };
    walk(o);
    return s.replace(/[\t\n\f\r ]+/g, ' ').replace(/^ | $/g, '');
  };
  // `label` / `value`: the attribute in no namespace, else the text.
  const orText = (name) => [
    function () { const v = this.getAttributeNS(null, name); return v === null ? text(this) : v; },
    function (v) { this.setAttribute(name, String(v)); },
  ];
  prop(O, 'text', function () { return text(this); }, function (v) { this.textContent = String(v); });
  prop(O, 'label', ...orText('label'));
  prop(O, 'value', ...orText('value'));
  prop(O, 'disabled', function () { return this.hasAttribute('disabled'); },
    function (v) { if (v) this.setAttribute('disabled', ''); else this.removeAttribute('disabled'); });
  prop(O, 'index', function () { const s = native.optionSelect(this); return s ? opts(s).indexOf(this) : 0; });
  prop(O, 'selected', function () { return native.selectedness(this); },
    function (v) { native.setSelectedness(this, !!v); });
})
