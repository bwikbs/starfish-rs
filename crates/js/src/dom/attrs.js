// E144-M3: `Attr` and `NamedNodeMap` (DOM §4.9.1, §4.9.2) over the attribute
// list of `members.rs`: `list(el)` gives [qualified name, namespace, value, …].
(function (document, native) {
  'use strict';
  const g = globalThis;
  const { Attr, Document, DOMException, Element, HTMLElement, NamedNodeMap } = g;
  const define = Object.defineProperty;
  const accessor = (o, k, get, set) => define(o, k,
    { get, set, enumerable: true, configurable: true });
  const methods = (o, all) => {
    for (const k of Object.keys(all)) define(o, k,
      { value: all[k], writable: true, enumerable: true, configurable: true });
  };

  const str =
    (v) => {
    if (typeof v === 'symbol') throw new TypeError('Cannot convert a Symbol value to a string');
    return String(v); };

  // --- Attr: { name, ns, value (as last seen), owner } ---
  const state = new WeakMap();
  const of = (a) => {
    const s = state.get(a);
    if (!s) throw new TypeError('Illegal invocation');
    return s;
  };
  const make = (name, ns, value, owner) => {
    const a = Object.create(Attr.prototype);
    state.set(a, { name, ns, value, owner });
    return a;
  };
  const split = (s) => { const i = s.ns === null ? -1 : s.name.indexOf(':'); return i < 0 ?
    [null, s.name] : [s.name.slice(0, i), s.name.slice(i + 1)]; };
  const key = (ns, local) => (ns === null ? '' : ns) + '\n' + local;

  // --- The attributes of an element: { version, all: Map(key → Attr), map } ---
  // shortcut: an attribute taken away and given again between two looks keeps
  // its `Attr`; tell them apart when a page compares such nodes.
  const known = new WeakMap();
  function attributes(el) {
    let k = known.get(el);
    if (!k) known.set(el, k = { version: -1, all: new Map(), map: null });
    const version = native.version(el);
    if (k.version === version) return k;
    k.version = version;
    const list = native.list(el), old = k.all;
    k.all = new Map();
    for (let i = 0; i < list.length; i += 3) {
      const [name, ns, value] = [list[i], list[i + 1], list[i + 2]];
      const id = key(ns, split({ name, ns })[1]);
      const a = old.get(id) || make(name, ns, value, el);
      old.delete(id);
      state.get(a).value = value;
      k.all.set(id, a);
    }
    for (const a of old.values()) state.get(a).owner = null;
    return k;
  }
  const list = (el) => [...attributes(el).all.values()];
  // An `Attr`'s state now.
  const now = (a) => { const s = of(a); if (s.owner) attributes(s.owner); return s; };

  const nsOf = (ns) => (ns === null || ns === undefined || ns === '' ? null : String(ns));
  const byNs = (el, ns, local) => attributes(el).all.get(key(nsOf(ns), String(local))) || null;
  const byName = (el, name) => {
    name = String(name);
    if (el instanceof HTMLElement) name = name.toLowerCase();
    return list(el).find((a) => of(a).name === name) || null;
  };
  function put(el, a) {
    if (!(a instanceof Attr)) throw new TypeError("The provided value is not of type 'Attr'.");
    const s = now(a);
    if (s.owner === el) return a;
    if (s.owner) throw new DOMException('The attribute is in use by another element.',
      'InUseAttributeError');
    const k = attributes(el), id = key(s.ns, split(s)[1]);
    const old = k.all.get(id) || null;
    if (old) state.get(old).owner = null;
    k.all.set(id, a);
    s.owner = el;
    native.set(el, s.name, s.ns, s.value);
    return old;
  }
  function take(el, a) {
    if (!a || now(a).owner !== el) throw new DOMException('The attribute was not found.',
      'NotFoundError');
    const s = of(a);
    attributes(el).all.delete(key(s.ns, split(s)[1]));
    s.owner = null;
    native.remove(el, s.ns, split(s)[1]);
    return a;
  }

  const value = [function () { return now(this).value; }, function (v) {
    const s = now(this);
    v = v === null ? '' : str(v);
    s.value = v;
    if (s.owner) native.set(s.owner, s.name, s.ns, v);
  }];
  const A = Attr.prototype;
  for (const k of ['value', 'nodeValue', 'textContent']) accessor(A, k, ...value);
  for (const k of ['name', 'nodeName']) accessor(A, k, function () { return of(this).name; });
  accessor(A, 'namespaceURI', function () { return of(this).ns; });
  accessor(A, 'prefix', function () { return split(of(this))[0]; });
  accessor(A, 'localName', function () { return split(of(this))[1]; });
  accessor(A, 'ownerElement', function () { return now(this).owner; });
  accessor(A, 'specified', () => true);
  // It is no node of the tree: the `Node` members would not know it.
  accessor(A, 'nodeType', () => 2);
  accessor(A, 'ownerDocument', function () { const e = now(this).owner; return e ? e.ownerDocument :
    document; });
  accessor(A, 'isConnected', () => false);
  for (const k of ['parentNode', 'parentElement', 'firstChild', 'lastChild', 'nextSibling',
    'previousSibling']) accessor(A, k, () => null);
  methods(A, {
    cloneNode() { const s = now(this); return make(s.name, s.ns, s.value, null); },
    getRootNode() { return this; },
    hasChildNodes() { return false; },
    isEqualNode(o) {
      if (!(o instanceof Attr)) return false;
      const a = now(this), b = now(o);
      return key(a.ns, split(a)[1]) === key(b.ns, split(b)[1]) && a.value === b.value;
    },
  });

  // --- NamedNodeMap ---
  const elements = new WeakMap();
  const own = (m) => {
    const el = elements.get(m);
    if (!el) throw new TypeError('Illegal invocation');
    return el;
  };
  const need = (args, n) => {
    if (args.length < n) throw new TypeError(n + ' argument(s) required');
  };
  const M = NamedNodeMap.prototype;
  accessor(M, 'length', function () { return attributes(own(this)).all.size; });
  methods(M, {
    item(i) { need(arguments, 1); return list(own(this))[i >>> 0] || null; },
    getNamedItem(name) { need(arguments, 1); return byName(own(this), name); },
    getNamedItemNS(ns, local) { need(arguments, 2); return byNs(own(this), ns, local); },
    setNamedItem(a) { need(arguments, 1); return put(own(this), a); },
    setNamedItemNS(a) { need(arguments, 1); return put(own(this), a); },
    removeNamedItem(name) { need(arguments, 1); return take(own(this), byName(own(this), name)); },
    removeNamedItemNS(ns, local) { need(arguments, 2);
      return take(own(this), byNs(own(this), ns, local)); },
  });
  define(M, Symbol.iterator, { value: Array.prototype.values, writable: true, configurable: true });
  const index = (k) => (typeof k === 'string' && /^(0|[1-9]\d*)$/.test(k) && k < 2 ** 32 - 1 ?
    Number(k) : -1);
  // The supported property names: no upper-case one on an HTML element.
  const names = (el) => [...new Set(list(el).map((a) => of(a).name))]
    .filter((n) => !(el instanceof HTMLElement) || n === n.toLowerCase());
  const pick = (el, t, k) => {
    const i = index(k);
    if (i >= 0) return list(el)[i];
    return typeof k !== 'string' || k in t || !names(el).includes(k) ? undefined : byName(el, k);
  };
  accessor(Element.prototype, 'attributes', function () {
    const k = attributes(this), el = this;
    if (k.map) return k.map;
    k.map = new Proxy(Object.create(M), {
      get(t, p, r) { const a = pick(el, t, p); return a === undefined ? Reflect.get(t, p, r) : a; },
      has(t, p) { return pick(el, t, p) !== undefined || p in t; },
      ownKeys(t) { return [...attributes(el).all.keys()].map((_, i) =>
        String(i)).concat(names(el).filter((n) => !(n in t)), Reflect.ownKeys(t)); },
      getOwnPropertyDescriptor(t, p) {
        const a = pick(el, t, p);
        return a === undefined ? Reflect.getOwnPropertyDescriptor(t, p)
          : { value: a, enumerable: index(p) >= 0, configurable: true, writable: false };
      },
      set(t, p, v, r) { return pick(el, t, p) === undefined && index(p) < 0 &&
        Reflect.set(t, p, v, r); },
      deleteProperty(t, p) { return pick(el, t, p) === undefined && Reflect.deleteProperty(t, p); },
    });
    elements.set(k.map, el);
    return k.map;
  });

  // --- DOMStringMap (HTML §3.2.6.6): `el.dataset`, live and writable ---
  const { getAttribute, setAttribute, removeAttribute } = Element.prototype;
  const { DOMStringMap } = g;
  const dataName = (k) => 'data-' + k.replace(/[A-Z]/g, (c) => '-' + c.toLowerCase());
  const dataKeys = (el) => list(el).map((a) => of(a).name)
    .filter((n) => n.startsWith('data-') && !/[A-Z]/.test(n))
    .map((n) => n.slice(5).replace(/-([a-z])/g, (_, c) => c.toUpperCase()));
  const entry = (el, k) => (typeof k !== 'string' || /-[a-z]/.test(k) ? null :
    getAttribute.call(el, dataName(k)));
  const datasets = new WeakMap();
  for (const iface of ['HTMLElement', 'SVGElement', 'MathMLElement']) {
    accessor(g[iface].prototype, 'dataset', function () {
      const el = this;
      if (datasets.has(el)) return datasets.get(el);
      getAttribute.call(el, 'x'); // throws unless it is an element
      const map = new Proxy(Object.create(DOMStringMap.prototype), {
        get(t, k, r) { const v = entry(el, k); return v === null ? Reflect.get(t, k, r) : v; },
        has(t, k) { return entry(el, k) !== null || k in t; },
        set(t, k, v, r) {
          if (typeof k !== 'string') return Reflect.set(t, k, v, r);
          if (/-[a-z]/.test(k)) throw new DOMException("'" + k + "' is not a valid property name.",
            'SyntaxError');
          const name = dataName(k);
          v = str(v);
          native.check(null, name, true);
          setAttribute.call(el, name, v);
          return true;
        },
        defineProperty(t, k, d) { return typeof k === 'string' && 'value' in d ?
          this.set(t, k, d.value) : Reflect.defineProperty(t, k, d); },
        deleteProperty(t, k) {
          if (entry(el, k) === null) return Reflect.deleteProperty(t, k);
          removeAttribute.call(el, dataName(k));
          return true;
        },
        ownKeys(t) { return dataKeys(el).concat(Reflect.ownKeys(t)); },
        getOwnPropertyDescriptor(t, k) {
          const value = entry(el, k);
          return value === null ? Reflect.getOwnPropertyDescriptor(t, k) :
            { value, writable: true, enumerable: true, configurable: true };
        },
      });
      datasets.set(el, map);
      return map;
    });
  }

  methods(Element.prototype, {
    getAttributeNode(name) { need(arguments, 1); return byName(this, name); },
    getAttributeNodeNS(ns, local) { need(arguments, 2); return byNs(this, ns, local); },
    setAttributeNode(a) { need(arguments, 1); return put(this, a); },
    setAttributeNodeNS(a) { need(arguments, 1); return put(this, a); },
    removeAttributeNode(a) { need(arguments, 1); of(a); return take(this, a); },
  });
  methods(Document.prototype, {
    createAttribute(name) {
      need(arguments, 1);
      name = str(name);
      native.check(null, name, true);
      return make(this.contentType === 'text/html' ? name.toLowerCase() : name, null, '', null);
    },
    createAttributeNS(ns, name) {
      need(arguments, 2);
      name = str(name);
      native.check(ns, name);
      return make(name, nsOf(ns), '', null);
    },
  });
})
