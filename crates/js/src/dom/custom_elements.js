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
  // E154-M3: a form-associated element has another form, or is on or off now?
  function refresh(el, touched) {
    const r = record(el);
    if (!r.def || !r.def.form || r.state !== 'custom') return;
    const form = native.form(el), disabled = native.disabled(el);
    if (form !== (r.form || null)) { r.form = form; enqueue(el, 'formAssociated', [form], touched); }
    if (disabled !== !!r.disabled) {
      r.disabled = disabled;
      check(el);
      enqueue(el, 'formDisabled', [disabled], touched);
    }
  }
  function enqueue(el, kind, args, touched) {
    const { def, queue } = record(el);
    const callback = def && def.callbacks[kind];
    if (kind === 'connectedMove' && !callback) { // E232-M2: then it left and came
      enqueue(el, 'disconnected', args, touched);
      return enqueue(el, 'connected', args, touched);
    }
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
      if (kind !== 'upgrade') {
        if (record(el).def && record(el).def.form) refresh(el, touched);
        if (kind !== 'formDisabled') enqueue(el, kind, args, touched);
      } else {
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
    if (kind === 'upgrade' || kind === 'connectedMove' || (callback && queue.length) || (def && def.form)) react([[el, kind, ...args]]);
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
    native.state(el, 'form', def.form);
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
      native.state(el, 'defined');
      refresh(el);
    } catch (e) {
      r.def = null;
      native.state(el, 'undefined');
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
    native.state(el, 'form', def.form);
    native.state(el, 'defined');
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
    for (const kind of ['connected', 'disconnected', 'adopted', 'connectedMove', 'attributeChanged']) {
      const f = proto[kind + 'Callback'];
      if (f === undefined) continue;
      if (typeof f !== 'function') {
        throw new TypeError(DEFINE + kind + 'Callback is not a function');
      }
      def.callbacks[kind] = f;
    }
    if (def.callbacks.attributeChanged) def.observed = sequence(ctor.observedAttributes);
    const without = sequence(ctor.disabledFeatures);
    def.noShadow = without.includes('shadow');
    def.noInternals = without.includes('internals');
    def.form = !!ctor.formAssociated && local === name;
    for (const kind of def.form ? ['formAssociated', 'formReset', 'formDisabled', 'formStateRestore'] : []) {
      const f = proto[kind + 'Callback'];
      if (f === undefined) continue;
      if (typeof f !== 'function') throw new TypeError(DEFINE + kind + 'Callback is not a function');
      def.callbacks[kind] = f;
    }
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
      if (def.form) forms.names.push(name);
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

  // --- ElementInternals (HTML §4.13.7), E154-M3 ---
  // shortcut: the ARIA properties are kept, the accessibility tree does not read them;
  // nothing is restored (`formStateRestoreCallback`), and no `formdata` event.
  const FLAGS = ['valueMissing', 'typeMismatch', 'patternMismatch', 'tooLong', 'tooShort',
    'rangeUnderflow', 'rangeOverflow', 'stepMismatch', 'badInput', 'customError'];
  const INTERNALS = new WeakMap();
  const { Event, FormData, Blob } = g;
  const { get: labels } = Object.getOwnPropertyDescriptor(g.HTMLButtonElement.prototype, 'labels');
  const { dispatchEvent, hasAttribute, closest, focus } = HTMLElement.prototype;
  const willValidate = (el) => !native.disabled(el) && !hasAttribute.call(el, 'readonly')
    && !closest.call(el, 'datalist');
  // What `:invalid` matches.
  const check = (el) => {
    const { flags } = record(el);
    if (flags) native.state(el, 'invalid', flags.size > 0 && willValidate(el));
  };
  const forms = {
    // The names of the form-associated elements.
    names: [],
    has: (el) => { const r = recordOf(el); return !!(r && r.def && r.def.form); },
    valid(el) { const { flags } = record(el); return !flags || !flags.size || !willValidate(el); },
    reset(el) { react([[el, 'formReset']]); },
    // The files of its submission value.
    files: (el) => record(el).files || [],
  };
  const element = (i, method) => {
    const el = INTERNALS.get(i);
    if (!el) throw new TypeError('Illegal invocation');
    if (method && !forms.has(el)) {
      throw unsupported(`Failed to execute '${method}' on 'ElementInternals': The target element is not a form-associated custom element.`);
    }
    return el;
  };
  const invalid = (el) => {
    if (forms.valid(el)) return null;
    const ev = new Event('invalid', { cancelable: true });
    ev.__sf_trusted = true;
    return dispatchEvent.call(el, ev);
  };
  class CustomStateSet extends Set {
    #el;
    constructor(el) { super(); this.#el = el; }
    #tell() { native.state(this.#el, 'states', [...this]); }
    add(v) { super.add(`${v}`); this.#tell(); return this; }
    delete(v) { const had = super.delete(`${v}`); if (had) this.#tell(); return had; }
    clear() { super.clear(); this.#tell(); }
  }
  class ValidityState {
    #el;
    constructor(el) { if (!forms.has(el)) throw new TypeError('Illegal constructor'); this.#el = el; }
    static has(v, k) { const { flags } = record(v.#el); return !!flags && flags.has(k); }
    get valid() { const { flags } = record(this.#el); return !flags || !flags.size; }
  }
  const { has: flagged } = ValidityState;
  delete ValidityState.has;
  for (const k of FLAGS) {
    defineProperty(ValidityState.prototype, k, { get() { return flagged(this, k); }, enumerable: true,
      configurable: true });
  }
  class ElementInternals {
    constructor(el, key) {
      if (key !== INTERNALS) throw new TypeError('Illegal constructor');
      INTERNALS.set(this, el);
    }
    get shadowRoot() { return native.shadow(element(this)); }
    get states() {
      const r = record(element(this));
      return r.states || (r.states = new CustomStateSet(element(this)));
    }
    get form() { return native.form(element(this, 'form')); }
    get willValidate() { return willValidate(element(this, 'willValidate')); }
    get validity() {
      const el = element(this, 'validity'), r = record(el);
      return r.validity || (r.validity = new ValidityState(el));
    }
    get validationMessage() { return record(element(this, 'validationMessage')).message || ''; }
    get labels() { return labels.call(element(this, 'labels')); }
    setFormValue(value) {
      const el = element(this, 'setFormValue');
      if (!arguments.length) throw new TypeError("Failed to execute 'setFormValue' on 'ElementInternals': 1 argument required, but only 0 present.");
      const list = value === null || value === undefined ? []
        : value instanceof FormData ? [...value] : [[null, value instanceof Blob ? value : `${value}`]];
      record(el).files = list.map((e) => e[1]).filter((v) => typeof v !== 'string');
      native.state(el, 'value', list.flatMap(([k, v]) => [k, typeof v === 'string' ? v : null]));
    }
    setValidity(flags = {}, message, anchor) {
      const el = element(this, 'setValidity'), r = record(el);
      const set = new Set(FLAGS.filter((k) => flags && flags[k]));
      message = message === undefined ? '' : `${message}`;
      if (set.size && !message) throw new TypeError("Failed to execute 'setValidity' on 'ElementInternals': The second argument should not be empty if one or more flags in the first argument are true.");
      if (anchor !== undefined && !(anchor instanceof HTMLElement)) throw new TypeError('The anchor is not an HTMLElement.');
      for (let n = anchor; n && n !== el; n = n.parentNode || n.host) {
        if (!(n.parentNode || n.host)) throw new DOMException('The anchor is not in the element.', 'NotFoundError');
      }
      r.flags = set;
      r.message = set.size ? message : '';
      check(el);
    }
    checkValidity() { return invalid(element(this, 'checkValidity')) === null; }
    reportValidity() {
      const el = element(this, 'reportValidity'), told = invalid(el);
      if (told) focus.call(el);
      return told === null;
    }
  }
  const ARIA = 'role ariaAtomic ariaAutoComplete ariaBrailleLabel ariaBrailleRoleDescription ariaBusy ariaChecked ariaColCount ariaColIndex ariaColSpan ariaCurrent ariaDescription ariaDisabled '
    + 'ariaExpanded ariaHasPopup ariaHidden ariaInvalid ariaKeyShortcuts ariaLabel ariaLevel ariaLive ariaModal ariaMultiLine ariaMultiSelectable '
    + 'ariaOrientation ariaPlaceholder ariaPosInSet ariaPressed ariaReadOnly ariaRequired ariaRoleDescription ariaRowCount ariaRowIndex ariaRowSpan '
    + 'ariaSelected ariaSetSize ariaSort ariaValueMax ariaValueMin ariaValueNow ariaValueText';
  for (const k of ARIA.split(' ')) {
    const aria = (i) => { const r = record(element(i)); return r.aria || (r.aria = {}); };
    defineProperty(ElementInternals.prototype, k, { get() { const v = aria(this)[k]; return v === undefined ? null : v; },
      set(v) { aria(this)[k] = v === null || v === undefined ? null : `${v}`; }, enumerable: true, configurable: true });
  }
  for (const k of ['shadowRoot', 'states', 'form', 'willValidate', 'validity', 'validationMessage', 'labels', 'setFormValue',
    'setValidity', 'checkValidity', 'reportValidity']) {
    defineProperty(ElementInternals.prototype, k, { enumerable: true });
  }
  defineProperty(ValidityState.prototype, 'valid', { enumerable: true });
  for (const C of [ElementInternals, CustomStateSet, ValidityState]) {
    defineProperty(C.prototype, Symbol.toStringTag, { value: C.name, configurable: true });
    defineProperty(g, C.name, { value: C, writable: true, configurable: true });
  }
  defineProperty(ElementInternals, 'length', { value: 0, configurable: true });
  // E230-M1: a definition can refuse a shadow root.
  const { attachShadow } = g.Element.prototype;
  defineProperty(g.Element.prototype, 'attachShadow', { value: { attachShadow(init) {
    const def = this instanceof HTMLElement && byName.size && (lookup(this.localName) || (recordOf(this) || {}).def);
    if (def && def.noShadow) throw unsupported("Failed to execute 'attachShadow' on 'Element': The element's definition disables it.");
    return attachShadow.call(this, init);
  } }.attachShadow, writable: true, enumerable: true, configurable: true });
  const { attachInternals } = {
    attachInternals() {
      const r = this instanceof HTMLElement && record(this), fail = (m) =>
        unsupported("Failed to execute 'attachInternals' on 'HTMLElement': " + m);
      if (!r) throw new TypeError('Illegal invocation');
      if (!r.def || r.def.local !== r.def.name) throw fail('Unable to attach ElementInternals to non-custom elements.');
      if (r.def.noInternals) throw fail('ElementInternals is disabled by disabledFeatures static field.');
      if (r.internals) throw fail('ElementInternals for the specified element was already attached.');
      r.internals = true;
      return new ElementInternals(this, INTERNALS);
    },
  };
  defineProperty(HTMLElement.prototype, 'attachInternals', { value: attachInternals, writable: true, enumerable: true, configurable: true });
  return { react, reactOne, create, superCall, forms };
})
