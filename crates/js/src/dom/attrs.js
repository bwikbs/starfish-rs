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

  const str = (v) => {
    if (typeof v === 'symbol') throw new TypeError('Cannot convert a Symbol value to a string');
    return String(v);
  };

  // --- Attr: `__sf_name`, `__sf_ns`, `__sf_value` (as last seen), `__sf_owner` ---
  const of = (a) => {
    if (a.__sf_name === undefined) throw new TypeError('Illegal invocation');
    return a;
  };
  const make = native.node;
  const split = (s) => {
    const name = s.__sf_name, i = s.__sf_ns === null ? -1 : name.indexOf(':');
    return i < 0 ? [null, name] : [name.slice(0, i), name.slice(i + 1)];
  };
  const local = (s) => split(s)[1];

  // --- The attributes of an element: { version, list: [Attr, …], map } ---
  // Read again when the document changed; once there is a map, the engine says
  // when an attribute of the element changed (`refresh`), for the map holds them
  // as plain properties.
  // shortcut: an attribute taken away and given again between two looks keeps
  // its `Attr`; tell them apart when a page compares such nodes.
  // (Behind a symbol: a WeakMap of so many elements costs the collector.)
  const STATE = Symbol.for('sf.attributes');
  const known = (el) => {
    if (!el[STATE]) define(el, STATE, { value: { version: -1, list: [], map: null } });
    return el[STATE];
  };
  function attributes(el) {
    const version = native.version(el), k = known(el);
    if (k.version !== version) read(el, k, version);
    return k;
  }
  function read(el, k, version) {
    k.version = version;
    const old = k.list, list = native.nodes(el, k.map === null ? undefined : k.map, old);
    for (let j = 0; j < old.length; j++) if (!list.includes(old[j])) old[j].__sf_owner = null;
    k.list = list;
  }
  const refresh = (el) => { if (el[STATE]) attributes(el); };
  const list = (el) => attributes(el).list;
  // An `Attr`'s state now.
  const now = (a) => {
    const el = of(a).__sf_owner;
    if (el !== null && el[STATE].map === null) attributes(el);
    return a;
  };

  const nsOf = (ns) => (ns === null || ns === undefined || ns === '' ? null : String(ns));
  const byNs = (el, ns, name) => {
    ns = nsOf(ns);
    name = String(name);
    return list(el).find((a) => a.__sf_ns === ns && local(a) === name) || null;
  };
  const byName = (el, name) => {
    name = String(name);
    if (el instanceof HTMLElement) name = name.toLowerCase();
    return list(el).find((a) => a.__sf_name === name) || null;
  };
  function put(el, a) {
    if (!(a instanceof Attr)) throw new TypeError("The provided value is not of type 'Attr'.");
    if (now(a).__sf_owner === el) return a;
    if (a.__sf_owner) throw new DOMException('The attribute is in use by another element.',
      'InUseAttributeError');
    const old = byNs(el, a.__sf_ns, local(a)), k = attributes(el);
    if (old) {
      old.__sf_owner = null;
      if (k.map !== null && k.map[old.__sf_name] === old) delete k.map[old.__sf_name];
    }
    // `native.nodes` finds `a` for the attribute that is set now.
    k.list = k.list.filter((x) => x !== old).concat([a]);
    a.__sf_owner = el;
    native.set(el, a.__sf_name, a.__sf_ns, a.__sf_value);
    attributes(el);
    return old;
  }
  function take(el, a) {
    if (!a || now(a).__sf_owner !== el) throw new DOMException('The attribute was not found.',
      'NotFoundError');
    native.remove(el, a.__sf_ns, local(a));
    attributes(el);
    return a;
  }

  const value = [function () { return now(this).__sf_value; }, function (v) {
    const el = now(this).__sf_owner;
    v = v === null ? '' : str(v);
    this.__sf_value = v;
    if (el) native.set(el, this.__sf_name, this.__sf_ns, v);
  }];
  const A = Attr.prototype;
  for (const k of ['value', 'nodeValue', 'textContent']) accessor(A, k, ...value);
  for (const k of ['name', 'nodeName']) accessor(A, k, function () { return of(this).__sf_name; });
  accessor(A, 'namespaceURI', function () { return of(this).__sf_ns; });
  accessor(A, 'prefix', function () { return split(of(this))[0]; });
  accessor(A, 'localName', function () { return local(of(this)); });
  accessor(A, 'ownerElement', function () { return now(this).__sf_owner; });
  accessor(A, 'specified', () => true);
  // It is no node of the tree: the `Node` members would not know it.
  accessor(A, 'nodeType', () => 2);
  accessor(A, 'ownerDocument', function () {
    const el = now(this).__sf_owner;
    return el ? el.ownerDocument : document;
  });
  accessor(A, 'isConnected', () => false);
  for (const k of ['parentNode', 'parentElement', 'firstChild', 'lastChild', 'nextSibling',
    'previousSibling']) accessor(A, k, () => null);
  methods(A, {
    cloneNode() { const s = now(this); return make(s.__sf_name, s.__sf_ns, s.__sf_value); },
    getRootNode() { return this; },
    hasChildNodes() { return false; },
    isEqualNode(o) {
      if (!(o instanceof Attr)) return false;
      const a = now(this), b = now(o);
      return a.__sf_ns === b.__sf_ns && local(a) === local(b) && a.__sf_value === b.__sf_value;
    },
  });

  // --- NamedNodeMap ---
  const ELEMENT = Symbol('element');
  const own = (m) => {
    const el = m[ELEMENT];
    if (!el) throw new TypeError('Illegal invocation');
    return el;
  };
  const need = (args, n) => {
    if (args.length < n) throw new TypeError(n + ' argument(s) required');
  };
  const M = NamedNodeMap.prototype;
  accessor(M, 'length', function () { return list(own(this)).length; });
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
  accessor(Element.prototype, 'attributes', function () {
    const version = native.version(this), k = known(this);
    if (k.map === null) {
      k.map = Object.create(M);
      define(k.map, ELEMENT, { value: this });
      native.watch(this);
      read(this, k, version);
    } else if (k.version !== version) read(this, k, version);
    return k.map;
  });

  // --- DOMStringMap (HTML §3.2.6.6): `el.dataset`, live and writable ---
  const { getAttribute, setAttribute, removeAttribute } = Element.prototype;
  const { DOMStringMap } = g;
  const dataName = (k) => 'data-' + k.replace(/[A-Z]/g, (c) => '-' + c.toLowerCase());
  const DATASET = Symbol('dataset');
  const hidden = (k) => k !== ELEMENT;
  // One handler for all: the target knows its element.
  const dataHandler = {
    get(t, k, r) {
      const v = native.data(t[ELEMENT], k);
      return v === undefined ? (hidden(k) ? Reflect.get(t, k, r) : undefined) : v;
    },
    has(t, k) { return native.data(t[ELEMENT], k) !== undefined || (hidden(k) && k in t); },
    set(t, k, v, r) {
      if (typeof k !== 'string') return Reflect.set(t, k, v, r);
      if (/-[a-z]/.test(k)) {
        throw new DOMException("'" + k + "' is not a valid property name.", 'SyntaxError');
      }
      const name = dataName(k);
      v = str(v);
      native.check(null, name, true);
      setAttribute.call(t[ELEMENT], name, v);
      return true;
    },
    defineProperty(t, k, d) {
      if (typeof k === 'string' && 'value' in d) return dataHandler.set(t, k, d.value);
      return Reflect.defineProperty(t, k, d);
    },
    deleteProperty(t, k) {
      if (native.data(t[ELEMENT], k) === undefined) return Reflect.deleteProperty(t, k);
      removeAttribute.call(t[ELEMENT], dataName(k));
      return true;
    },
    ownKeys(t) { return native.dataNames(t[ELEMENT]).concat(Reflect.ownKeys(t).filter(hidden)); },
    getOwnPropertyDescriptor(t, k) {
      const value = native.data(t[ELEMENT], k);
      if (value !== undefined) {
        return { value, writable: true, enumerable: true, configurable: true };
      }
      return hidden(k) ? Reflect.getOwnPropertyDescriptor(t, k) : undefined;
    },
  };
  for (const iface of ['HTMLElement', 'SVGElement', 'MathMLElement']) {
    accessor(g[iface].prototype, 'dataset', function () {
      if (this[DATASET]) return this[DATASET];
      getAttribute.call(this, 'x'); // throws unless it is an element
      const target = Object.create(DOMStringMap.prototype);
      define(target, ELEMENT, { value: this, configurable: true }); // (hidden by the handler)
      const map = new Proxy(target, dataHandler);
      define(this, DATASET, { value: map });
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
      return make(this.contentType === 'text/html' ? name.toLowerCase() : name, null, '');
    },
    createAttributeNS(ns, name) {
      need(arguments, 2);
      name = str(name);
      native.check(ns, name);
      return make(name, nsOf(ns), '');
    },
  });
  return refresh;
})
