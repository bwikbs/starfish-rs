// E144-M2: custom elements (HTML §4.13): the registry, upgrades and the
// reaction queues, over the natives of `custom_elements.rs`. The Rust side
// says what happened to which element (`react`); an element keeps its
// definition, state and queue (`private.js`) when it moves to the document of
// another frame.
(function (native) {
  'use strict';
  const g = globalThis;
  const { document, DOMException, HTMLElement, HTMLUnknownElement, Node } = g;
  const defineProperty = Object.defineProperty;
  const construct = Reflect.construct;
  const unsupported = (m) => new DOMException(m, 'NotSupportedError');
  const badName = (name) => new DOMException(
    `"${name}" is not a valid custom element name`, 'SyntaxError');
  const byName = new Map(), byCtor = new Map(), waiting = new Map();
  let defining = false;

  // --- Names (HTML §4.13.3, DOM's "valid element local name") ---
  const RESERVED = ['annotation-xml', 'color-profile', 'font-face', 'font-face-src',
    'font-face-uri', 'font-face-format', 'font-face-name', 'missing-glyph'];
  const valid = (name) => /^[a-z][^\0\t\n\f\r />A-Z]*$/u.test(name) && name.includes('-')
    && !RESERVED.includes(name);

  // --- Reactions ---
  const { get: recordOf, set: remember } = native.private;
  const record = (el) => {
    let r = recordOf(el);
    if (!r) remember(el, r = { def: null, state: 'undefined', queue: [] });
    return r;
  };
  function enqueue(el, kind, args, touched) {
    const { def, queue } = record(el);
    const callback = def && def.callbacks[kind];
    if (!callback || (kind === 'attributeChanged' && !def.observed.includes(args[0]))) return;
    queue.push(() => Reflect.apply(callback, el, args));
    if (touched) touched.add(el);
  }
  function flush(touched) {
    for (const el of touched) {
      const { queue } = record(el);
      while (queue.length) {
        try { queue.shift()(); } catch (e) { native.report(e); }
      }
    }
  }
  // `list`: [element, kind, ...arguments] in the order things happened.
  function react(list) {
    const touched = new Set();
    for (const [el, kind, ...args] of list) {
      if (kind !== 'upgrade') enqueue(el, kind, args, touched);
      else {
        const def = lookup(el.localName, args[0]);
        if (!def || record(el).state !== 'undefined') continue;
        record(el).queue.push(() => upgrade(def, el));
        touched.add(el);
      }
    }
    flush(touched);
  }
  // The same for one reaction, the common case.
  function reactOne(el, kind, ...args) {
    const { def, queue } = record(el);
    const callback = def && def.callbacks[kind];
    if (kind === 'upgrade' || (callback && queue.length)) react([[el, kind, ...args]]);
    else if (callback && (kind !== 'attributeChanged' || def.observed.includes(args[0]))) {
      try { Reflect.apply(callback, el, args); } catch (e) { native.report(e); }
    }
  }
  function lookup(local, is) {
    const def = byName.get(local);
    if (def && def.local === local) return def;
    const built = is && byName.get(is);
    return built && built.local === local ? built : null;
  }

  // --- Upgrade, `super()` and createElement ---
  const CONSTRUCTED = {};
  function upgrade(def, el) {
    const r = record(el);
    if (r.state !== 'undefined') return;
    r.def = def;
    r.state = 'failed';
    const connected = native.track(el);
    const list = native.attributes(el);
    for (let i = 0; i < list.length; i += 3) {
      const [name, ns, value] = [list[i], list[i + 1], list[i + 2]];
      const local = ns === null ? name : name.slice(name.indexOf(':') + 1);
      enqueue(el, 'attributeChanged', [local, null, value, ns]);
    }
    if (connected) enqueue(el, 'connected', []);
    def.stack.push(el);
    try {
      if (def.noShadow && el.shadowRoot) throw unsupported('The element has a shadow root already');
      if (construct(def.ctor, []) !== el) {
        throw new TypeError('The custom element constructor returned another element');
      }
      r.state = 'custom';
    } catch (e) {
      r.def = null;
      r.queue.length = 0;
      throw e;
    } finally {
      def.stack.pop();
    }
  }
  // The body of the `active` interface's constructor.
  function superCall(target, active) {
    const def = byCtor.get(target);
    if (!def || active !== (def.local === def.name ? 'HTMLElement' :
      native.htmlInterface(def.local))) {
      throw new TypeError('Illegal constructor');
    }
    const last = def.stack.length - 1;
    if (last >= 0) {
      const el = def.stack[last];
      if (el === CONSTRUCTED) throw new TypeError('This instance is already constructed');
      def.stack[last] = CONSTRUCTED;
      return el;
    }
    const el = native.create(def.local, def.local === def.name ? '' : def.name);
    Object.assign(record(el), { def, state: 'custom' });
    native.track(el);
    return el;
  }
  // `document.createElement(name, { is })`, or null without a definition.
  function create(name, is) {
    const def = lookup(name, is);
    if (!def) return null;
    if (def.local !== def.name) {
      const el = native.create(name, is);
      try { upgrade(def, el); } catch (e) { native.report(e); }
      flush([el]);
      return el;
    }
    try {
      const el = construct(def.ctor, []);
      if (!(el instanceof HTMLElement)) throw new TypeError('The result is not an HTMLElement');
      if (el.hasAttributes()) throw unsupported('The result must not have attributes');
      if (el.hasChildNodes()) throw unsupported('The result must not have children');
      if (el.parentNode) throw unsupported('The result must not have a parent');
      if (el.ownerDocument !== document) {
        throw unsupported('The result must be in the same document');
      }
      if (el.localName !== name) throw unsupported('The result must have the same local name');
      return el;
    } catch (e) {
      native.report(e);
      const el = native.create(name, '');
      Object.setPrototypeOf(el, HTMLUnknownElement.prototype);
      record(el).state = 'failed';
      return el;
    }
  }

  // --- The registry ---
  const DEFINE = "Failed to execute 'define' on 'CustomElementRegistry': ";
  const own = (r) => { if (r !== registry) throw new TypeError('Illegal invocation'); };
  const isConstructor = (f) => {
    try { return typeof f === 'function' && !!new (new Proxy(f, { construct: () => ({}) }))();
      } catch (e) { return false; }
  };
  const sequence = (v) => {
    if (v === undefined) return [];
    if (v === null ||
      typeof v !== 'object') throw new TypeError(DEFINE + 'the value is not a sequence');
    return Array.from({ [Symbol.iterator]: v[Symbol.iterator].bind(v) }, (s) => `${s}`);
  };
  function definition(name, ctor, local) {
    const def = { name, local, ctor, callbacks: {}, observed: [], stack: [] };
    const proto = ctor.prototype;
    if (proto === null || (typeof proto !== 'object' && typeof proto !== 'function')) {
      throw new TypeError(DEFINE + "the constructor's prototype is not an object");
    }
    for (const kind of ['connected', 'disconnected', 'adopted', 'attributeChanged']) {
      const f = proto[kind + 'Callback'];
      if (f === undefined) continue;
      if (typeof f !== 'function') {
        throw new TypeError(DEFINE + kind + 'Callback is not a function');
      }
      def.callbacks[kind] = f;
    }
    if (def.callbacks.attributeChanged) def.observed = sequence(ctor.observedAttributes);
    def.noShadow = sequence(ctor.disabledFeatures).includes('shadow');
    return def;
  }
  class CustomElementRegistry {
    constructor() { throw new TypeError('Illegal constructor'); }
    define(name, ctor, options) {
      own(this);
      if (!isConstructor(ctor)) throw new TypeError(DEFINE + 'parameter 2 is not a constructor');
      name = `${name}`;
      if (!valid(name)) {
        throw badName(name);
      }
      if (byName.has(name)) throw unsupported(DEFINE + `the name "${name}" has already been used`);
      if (byCtor.has(ctor)) throw unsupported(DEFINE + 'this constructor has already been used');
      let local = name;
      const base = options && options.extends;
      if (base !== undefined && base !== null) {
        local = `${base}`;
        if (valid(local)) throw unsupported(DEFINE + `"${local}" is a valid custom element name`);
        if (native.htmlInterface(local) === 'HTMLUnknownElement') {
          throw unsupported(DEFINE + `"${local}" is no HTML element`);
        }
      }
      if (defining) throw unsupported(DEFINE + 'another definition is running');
      defining = true;
      let def;
      try { def = definition(name, ctor, local); } finally { defining = false; }
      byName.set(name, def);
      byCtor.set(ctor, def);
      react(Array.from(native.defined(name, local), (el) => [el, 'upgrade', name]));
      const w = waiting.get(name);
      if (w) { waiting.delete(name); w.resolve(ctor); }
    }
    get(name) { own(this); const d = byName.get(`${name}`); return d && d.ctor; }
    getName(ctor) { own(this); const d = byCtor.get(ctor); return d ? d.name : null; }
    whenDefined(name) {
      own(this);
      name = `${name}`;
      if (!valid(name)) {
        return Promise.reject(badName(name));
      }
      if (byName.has(name)) return Promise.resolve(byName.get(name).ctor);
      if (!waiting.has(name)) {
        const w = {};
        w.promise = new Promise((r) => { w.resolve = r; });
        waiting.set(name, w);
      }
      return waiting.get(name).promise;
    }
    upgrade(root) {
      own(this);
      if (!(root instanceof Node)) {
        throw new TypeError('upgrade() takes a Node');
      }
      native.upgrade(root);
    }
  }
  for (const k of ['define', 'get', 'getName', 'whenDefined', 'upgrade']) {
    defineProperty(CustomElementRegistry.prototype, k, { enumerable: true });
  }
  defineProperty(CustomElementRegistry.prototype, Symbol.toStringTag,
    { value: 'CustomElementRegistry', configurable: true });
  defineProperty(g, 'CustomElementRegistry', { value: CustomElementRegistry, writable: true,
    configurable: true });
  const registry = Object.create(CustomElementRegistry.prototype);
  defineProperty(g, 'customElements', { get: () => registry, enumerable: true, configurable:
    true });
  return { react, reactOne, create, superCall };
})
