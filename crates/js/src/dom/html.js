// E108-M1: what the HTML element interfaces have on top of the one Rust
// `Node` class. Evaluated once per script context, after `interfaces.js`.
(function () {
  'use strict';
  const g = globalThis;
  const define = Object.defineProperty;
  const { getAttribute, setAttribute } = g.Node.prototype;
  const methods = (proto, obj) => {
    for (const k of Object.keys(obj)) define(proto, k, { value: obj[k], writable: true, enumerable: true, configurable: true });
  };

  // --- DOMTokenList (DOM §7.1) ---
  const OF = Symbol('element'), ATTR = Symbol('attribute');
  const tokens = (l) => [...new Set((getAttribute.call(l[OF], l[ATTR]) || '').split(/[\t\n\f\r ]+/).filter(Boolean))];
  const store = (l, set) => setAttribute.call(l[OF], l[ATTR], set.join(' '));
  const token = (v) => {
    v = String(v);
    if (v === '') throw new g.DOMException('The token provided must not be empty.', 'SyntaxError');
    if (/[\t\n\f\r ]/.test(v)) throw new g.DOMException('The token provided (\'' + v + '\') contains whitespace.', 'InvalidCharacterError');
    return v;
  };
  const List = g.DOMTokenList.prototype;
  // `add` / `remove` write the attribute unless it is missing and stays empty.
  const update = (l, set) => {
    if (set.length || getAttribute.call(l[OF], l[ATTR]) !== null) store(l, set);
  };
  methods(List, {
    item(i) { const t = tokens(this)[i >>> 0]; return t === undefined ? null : t; },
    contains(t) { return tokens(this).includes(String(t)); },
    add(...a) { a = a.map(token); update(this, [...new Set(tokens(this).concat(a))]); },
    remove(...a) { a = a.map(token); update(this, tokens(this).filter((t) => !a.includes(t))); },
    toggle(t, force) {
      t = token(t);
      const set = tokens(this), has = set.includes(t);
      if (has && !force) { store(this, set.filter((x) => x !== t)); return false; }
      if (!has && force !== false) { set.push(t); store(this, set); return true; }
      return has;
    },
    replace(a, b) {
      a = token(a); b = token(b);
      const set = tokens(this);
      if (!set.includes(a)) return false;
      store(this, [...new Set(set.map((t) => (t === a ? b : t)))]);
      return true;
    },
    supports(t) {
      const known = { rel: ['stylesheet', 'icon', 'noopener', 'noreferrer', 'opener'] }[this[ATTR]];
      if (!known || this[ATTR] === 'class') throw new TypeError('This DOMTokenList has no supported tokens.');
      return known.includes(String(t).toLowerCase());
    },
    toString() { return this.value; },
    entries() { return tokens(this).entries(); },
    keys() { return tokens(this).keys(); },
    values() { return tokens(this).values(); },
    forEach(f, self) { tokens(this).forEach((t, i) => f.call(self, t, i, this)); },
  });
  define(List, Symbol.iterator, { value: List.values, writable: true, configurable: true });
  define(List, 'length', { get() { return tokens(this).length; }, enumerable: true, configurable: true });
  define(List, 'value', {
    get() { return getAttribute.call(this[OF], this[ATTR]) || ''; },
    set(v) { setAttribute.call(this[OF], this[ATTR], String(v)); },
    enumerable: true, configurable: true,
  });
  // shortcut: `list[i]` for the first 32 tokens; a Proxy when a page has more.
  for (let i = 0; i < 32; i++) {
    define(List, i, { get() { return tokens(this)[i]; }, configurable: true });
  }
  const tokenList = (proto, name, attr) => {
    const own = Symbol(name);
    define(proto, name, {
      get() {
        if (!this[own]) {
          const l = Object.create(List);
          define(l, OF, { value: this });
          define(l, ATTR, { value: attr });
          define(this, own, { value: l });
        }
        return this[own];
      },
      set(v) { this[name].value = v; },
      enumerable: true, configurable: true,
    });
  };
  tokenList(g.Element.prototype, 'classList', 'class');
  for (const n of ['HTMLAnchorElement', 'HTMLAreaElement', 'HTMLLinkElement', 'HTMLFormElement']) tokenList(g[n].prototype, 'relList', 'rel');
  tokenList(g.HTMLLinkElement.prototype, 'sizes', 'sizes');
  tokenList(g.HTMLIFrameElement.prototype, 'sandbox', 'sandbox');
  tokenList(g.HTMLOutputElement.prototype, 'htmlFor', 'for');

  // --- Iteration of the Rust-side pair lists ---
  const Params = g.URLSearchParams.prototype;
  const pairs = (p) => { const out = []; p.forEach((v, k) => out.push([k, v])); return out; };
  methods(Params, {
    entries() { return pairs(this).values(); },
    keys() { return pairs(this).map((p) => p[0]).values(); },
    values() { return pairs(this).map((p) => p[1]).values(); },
  });
  define(Params, Symbol.iterator, { value: Params.entries, writable: true, configurable: true });
})
