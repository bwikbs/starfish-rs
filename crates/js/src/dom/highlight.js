// E222-M1: `Highlight`, `HighlightRegistry` and `CSS.highlights` over the natives of
// `highlight.rs`: `set([[name, ranges], …])` and `at(range, x, y)`. What a page does to
// `Set.prototype` or `Map.prototype` does not count here.
(function (n) {
  'use strict';
  const g = globalThis;
  const { Set, Map, AbstractRange, Range, StaticRange, ShadowRoot, TypeError } = g;
  const { getRootNode } = g.Node.prototype;
  const { defineProperty, getOwnPropertyDescriptor, create } = Object;
  const { apply } = Reflect;
  const { filter, push, reverse, sort } = Array.prototype;
  const S = {}, M = {};
  for (const k of ['add', 'has', 'delete', 'clear', 'entries', 'values', 'forEach']) S[k] = Set.prototype[k];
  for (const k of ['get', 'set', 'has', 'delete', 'clear', 'entries', 'keys', 'values', 'forEach']) M[k] = Map.prototype[k];
  const setSize = getOwnPropertyDescriptor(Set.prototype, 'size').get;
  const mapSize = getOwnPropertyDescriptor(Map.prototype, 'size').get;
  const points = ['startContainer', 'startOffset', 'endContainer', 'endOffset']
    .map((k) => getOwnPropertyDescriptor(StaticRange.prototype, k).get);
  const all = new Map();
  const TYPES = ['highlight', 'spelling-error', 'grammar-error'];

  // What the document highlights is brought up to date once the script is done.
  let waiting = false;
  const changed = () => {
    if (waiting) return;
    waiting = true;
    (async () => {
      await 0;
      waiting = false;
      n.set(inOrder().map(([name, h]) => [name, ranges(h).map(plain)]));
    })();
  };
  const ranges = (h) => {
    const out = [];
    apply(S.forEach, set(h), [(r) => { out[out.length] = r; }]);
    return out;
  };
  const plain = (r) => (r instanceof Range ? r : points.map((get) => apply(get, r, [])));
  // The lowest first: by priority, then as they were registered.
  const inOrder = () => {
    const out = [];
    apply(M.forEach, all, [(h, name) => { out[out.length] = [name, h]; }]);
    return apply(sort, out, [(a, b) => a[1].priority - b[1].priority]);
  };
  const range = (r) => {
    if (!(r instanceof AbstractRange)) throw new TypeError('The argument is not an AbstractRange');
    return r;
  };

  let set;
  class Highlight {
    #ranges = new Set();
    #priority = 0;
    #type = 'highlight';
    static { set = (h) => h.#ranges; }
    constructor(...initial) { for (let i = 0; i < initial.length; i++) apply(S.add, this.#ranges, [range(initial[i])]); }
    get priority() { return this.#priority; }
    set priority(v) { this.#priority = v | 0; changed(); }
    get type() { return this.#type; }
    set type(v) { v = '' + v; if (TYPES.includes(v)) this.#type = v; }
    get size() { return apply(setSize, this.#ranges, []); }
    add(r) { apply(S.add, this.#ranges, [range(r)]); changed(); return this; }
    has(r) { return apply(S.has, this.#ranges, [range(r)]); }
    delete(r) { const was = apply(S.delete, this.#ranges, [range(r)]); changed(); return was; }
    clear() { apply(S.clear, this.#ranges, []); changed(); }
    entries() { return apply(S.entries, this.#ranges, []); }
    values() { return apply(S.values, this.#ranges, []); }
    keys() { return apply(S.values, this.#ranges, []); }
    forEach(f, self) {
      if (typeof f !== 'function') throw new TypeError('The callback is not a function');
      apply(S.forEach, this.#ranges, [(r) => { apply(f, self, [r, r, this]); }]);
    }
  }

  const highlight = (h) => {
    if (!(h instanceof Highlight)) throw new TypeError('The argument is not a Highlight');
    return h;
  };
  const finite = (v) => {
    v = Number(v);
    if (v - v !== 0) throw new TypeError('The coordinate is not finite');
    return v;
  };
  class HighlightRegistry {
    constructor() { throw new TypeError('Illegal constructor'); }
    get size() { return apply(mapSize, all, []); }
    get(name) { return apply(M.get, all, ['' + name]); }
    set(name, h) {
      name = '' + name;
      apply(M.set, all, [name, highlight(h)]);
      changed();
      return this;
    }
    has(name) { return apply(M.has, all, ['' + name]); }
    delete(name) { const was = apply(M.delete, all, ['' + name]); changed(); return was; }
    clear() { apply(M.clear, all, []); changed(); }
    entries() { return apply(M.entries, all, []); }
    keys() { return apply(M.keys, all, []); }
    values() { return apply(M.values, all, []); }
    forEach(f, self) {
      if (typeof f !== 'function') throw new TypeError('The callback is not a function');
      apply(M.forEach, all, [(h, name) => { apply(f, self, [h, name, this]); }]);
    }
    highlightsFromPoint(x, y, options) {
      if (arguments.length < 2) throw new TypeError('highlightsFromPoint needs 2 arguments');
      [x, y] = [finite(x), finite(y)];
      if (options !== undefined && options !== null && typeof options !== 'object' && typeof options !== 'function') {
        throw new TypeError('The options are not an object');
      }
      // E230-M3: what is in a shadow tree counts if the caller has its root.
      const roots = options && options.shadowRoots !== undefined ? [...options.shadowRoots] : [];
      for (let i = 0; i < roots.length; i++) if (!(roots[i] instanceof ShadowRoot)) throw new TypeError('The value is not a ShadowRoot');
      const shown = (r) => {
        const root = apply(getRootNode, r.startContainer, []);
        if (!(root instanceof ShadowRoot)) return true;
        for (let i = 0; i < roots.length; i++) if (roots[i] === root) return true;
        return false;
      };
      const out = [];
      for (const [, h] of apply(reverse, inOrder(), [])) {
        const hit = apply(filter, ranges(h), [(r) => shown(r) && n.at(plain(r), x, y)]);
        if (hit.length) apply(push, out, [{ highlight: h, ranges: hit }]);
      }
      return out;
    }
  }

  for (const [name, C, iterator] of [['Highlight', Highlight, 'values'], ['HighlightRegistry', HighlightRegistry, 'entries']]) {
    for (const k of Object.getOwnPropertyNames(C.prototype)) {
      if (k !== 'constructor') defineProperty(C.prototype, k, { enumerable: true });
    }
    defineProperty(C.prototype, Symbol.iterator, { value: C.prototype[iterator], writable: true, configurable: true });
    defineProperty(C.prototype, Symbol.toStringTag, { value: name, configurable: true });
    defineProperty(g, name, { value: C, writable: true, configurable: true });
  }
  const registry = create(HighlightRegistry.prototype);
  defineProperty(g.CSS, 'highlights', { get: () => registry, enumerable: true, configurable: true });
})
