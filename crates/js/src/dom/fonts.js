// E152-M4: the CSS Font Loading API over the natives of `fonts.rs`. Evaluated once per
// script context, after `window.js`.
//
// The engine loads a font when text needs it and does not say so: who asks for `ready`,
// for `loaded` or for events has the document laid out in a task, and is told what came
// of it.
// shortcut: fonts that text put in later needs are told of when `ready` or `load()` is
// asked for the next time; have the engine say it when a page waits for one of those.
(function (native) {
  'use strict';
  const g = globalThis;
  const { EventTarget, Event, DOMException } = g;
  const setTimer = g.setTimeout, P = Promise;
  const defineProperty = Object.defineProperty;
  const getter = (o, k, get, set) => defineProperty(o, k, { get, set, enumerable: true, configurable: true });
  const expose = (C) => {
    defineProperty(C.prototype, Symbol.toStringTag, { value: C.name, configurable: true });
    defineProperty(g, C.name, { value: C, writable: true, configurable: true });
  };
  const illegal = () => { throw new TypeError('Illegal constructor'); };
  const syntax = (what) => new DOMException(what, 'SyntaxError');
  const promise = () => {
    const p = {};
    p.promise = new P((resolve, reject) => { p.resolve = resolve; p.reject = reject; });
    return p;
  };

  // --- FontFace ---
  const NAMES = ['style', 'weight', 'stretch', 'unicodeRange', 'featureSettings', 'variationSettings',
    'display', 'ascentOverride', 'descentOverride', 'lineGapOverride', 'sizeAdjust'];
  const INITIAL = ['normal', 'normal', 'normal', 'U+0-10FFFF', 'normal', 'normal',
    'auto', 'normal', 'normal', 'normal', '100%'];
  const word = (s) => /^-?[a-zA-Z_\u0080-\uffff][-\w\u0080-\uffff]*$/.test(s)
    && !/^(serif|sans-serif|cursive|fantasy|monospace|system-ui|ui-.*|initial|inherit|unset|default|revert|revert-layer|revert-rule)$/i.test(s);
  let own; // the private parts of a FontFace
  class FontFace {
    // Its number there, 0 for one with something in it that is not valid.
    #n = 0;
    #family;
    #values;
    #busy = false;
    #broken = null;
    #loaded = null;
    #known = 'unloaded'; // what `loaded` says
    constructor(family, source, descriptors) {
      if (family === illegal) { // one of a rule
        this.#n = source;
        [this.#family, ...this.#values] = native.values(source);
        return;
      }
      if (arguments.length < 2) throw new TypeError("Failed to construct 'FontFace': 2 arguments required, but only " + arguments.length + ' present.');
      this.#family = String(family);
      const bytes = source instanceof ArrayBuffer || ArrayBuffer.isView(source);
      if (!bytes) source = String(source);
      descriptors = Object(descriptors);
      this.#values = NAMES.map((k) => { const v = descriptors[k]; return v === undefined ? null : String(v); });
      const n = native.add(this.#family, source, this.#values);
      if (n === null) {
        this.#broken = syntax('A descriptor or the source of the font face is not valid');
      } else {
        this.#n = n;
        this.#values = native.values(n) ? native.values(n).slice(1) : this.#values;
        this.#known = native.state(n);
        if (this.#known === 'error') this.#broken = syntax('The buffer holds no font');
      }
    }
    static {
      own = {
        number: (f) => f.#n,
        state: (f) => (f.#broken ? 'error' : native.state(f.#n)),
        busy: (f, on) => { f.#busy = on; },
        // Say what became of it, if that is new.
        settle(f) {
          const now = own.state(f);
          if (now === f.#known) return null;
          f.#known = now;
          if (f.#loaded) f.#tell();
          return now;
        },
      };
    }
    #tell() {
      if (this.#known === 'loaded') this.#loaded.resolve(this);
      if (this.#known !== 'error') return;
      this.#loaded.promise.catch(() => {}); // It need not be waited for.
      this.#loaded.reject(this.#broken || new DOMException('The font did not load', 'NetworkError'));
    }
    get family() { return word(this.#family) ? this.#family : JSON.stringify(this.#family); }
    set family(v) { this.#set(String(v), this.#values); }
    get status() { return this.#busy ? 'loading' : own.state(this); }
    get loaded() {
      if (!this.#loaded) {
        this.#loaded = promise();
        this.#known = own.state(this);
        this.#tell();
        if (this.#known === 'unloaded') watch();
      }
      return this.#loaded.promise;
    }
    load() {
      const all = this.loaded;
      if (this.status === 'unloaded') start([this]);
      return all;
    }
    #set(family, values) {
      if (this.#n) {
        if (!native.set(this.#n, family, values)) throw syntax('Not a valid descriptor');
        const now = native.values(this.#n);
        if (now) values = now.slice(1);
      }
      this.#family = family;
      this.#values = values;
    }
    static of(name, i) {
      getter(FontFace.prototype, name, function () { return this.#values[i] || INITIAL[i]; }, function (v) {
        const values = this.#values.slice();
        values[i] = String(v);
        this.#set(this.#family, values);
      });
    }
  }
  NAMES.forEach(FontFace.of);
  delete FontFace.of;
  expose(FontFace);

  class FontFaceSetLoadEvent extends Event {
    #faces;
    constructor(type, init) {
      if (arguments.length < 1) throw new TypeError("Failed to construct 'FontFaceSetLoadEvent': 1 argument required, but only 0 present.");
      super(type, init);
      this.#faces = Object.freeze([...((init && init.fontfaces) || [])]);
    }
    get fontfaces() { return this.#faces; }
  }
  expose(FontFaceSetLoadEvent);

  // --- FontFaceSet ---
  const rules = new Map(), added = new Set(); // the faces of rules by number; of scripts
  const all = () => {
    const numbers = native.rules(), now = new Set(numbers);
    for (const n of rules.keys()) if (!now.has(n)) rules.delete(n);
    const css = numbers.map((n) => {
      if (!rules.has(n)) rules.set(n, new FontFace(illegal, n));
      return rules.get(n);
    });
    return [...css, ...added];
  };
  const ofRule = (face) => all().includes(face) && !added.has(face);
  const check = (face, method) => {
    if (!(face instanceof FontFace)) throw new TypeError("Failed to execute '" + method + "' on 'FontFaceSet': parameter 1 is not of type 'FontFace'.");
  };
  const busy = new Set();
  let set, ready = null, over = false, watching = false;
  const fire = (type, fontfaces) => set.dispatchEvent(new FontFaceSetLoadEvent(type, { fontfaces }));
  const settle = () => {
    const faces = new Set([...all(), ...busy]), good = [], bad = [];
    for (const f of faces) {
      const now = own.settle(f);
      if (now === 'loaded') good.push(f);
      if (now === 'error') bad.push(f);
    }
    return [good, bad];
  };
  // (After those who wait for a face have heard of it.)
  const finish = ([good, bad]) => setTimer(() => {
    if (good.length + bad.length) fire('loadingdone', good);
    if (bad.length) fire('loadingerror', bad);
    if (busy.size) return;
    over = true;
    if (ready) ready.resolve(set);
  }, 0);
  const again = () => { if (over) { ready = null; over = false; } };
  // Load these faces, with others that are asked for until then, in a task.
  function start(faces) {
    again();
    if (!busy.size) {
      setTimer(() => {
        fire('loading', []);
        const faces = [...busy];
        native.load(faces.map(own.number));
        faces.forEach((f) => own.busy(f, false));
        const now = settle();
        busy.clear();
        finish(now);
      }, 0);
    }
    faces.forEach((f) => { busy.add(f); own.busy(f, true); });
  }
  // See in a task what the text of the document has loaded.
  function watch() {
    if (watching) return;
    watching = true;
    setTimer(() => {
      watching = false;
      native.flush();
      if (busy.size) return;
      const now = settle();
      if (now[0].length + now[1].length) fire('loading', []);
      finish(now);
    }, 0);
  }

  class FontFaceSet extends EventTarget {
    constructor(key) { if (key !== illegal) illegal(); super(); }
    get ready() {
      if (!ready) ready = promise();
      if (!busy.size) watch();
      return ready.promise;
    }
    get status() { return busy.size ? 'loading' : 'loaded'; }
    get size() { return all().length; }
    addEventListener(...args) {
      super.addEventListener(...args);
      watch();
    }
    add(face) {
      check(face, 'add');
      if (added.has(face)) return this;
      if (ofRule(face)) throw new DOMException('The face is of a rule of a style sheet', 'InvalidModificationError');
      added.add(face);
      if (own.number(face)) native.show(own.number(face), true);
      return this;
    }
    delete(face) {
      check(face, 'delete');
      if (!added.delete(face)) return false;
      if (own.number(face)) native.show(own.number(face), false);
      return true;
    }
    has(face) { return all().includes(face); }
    clear() { for (const f of [...added]) this.delete(f); }
    forEach(f, that) { all().forEach((x) => f.call(that, x, x, this)); }
    keys() { return this.values(); }
    values() { return all().values(); }
    entries() { return all().map((f) => [f, f]).values(); }
    [Symbol.iterator]() { return this.values(); }
    check(font, text) {
      if (arguments.length < 1) throw new TypeError("Failed to execute 'check' on 'FontFaceSet': 1 argument required, but only 0 present.");
      const faces = find(font, text);
      if (!faces) throw syntax("'" + font + "' is not a font");
      return faces.every((f) => f.status === 'loaded');
    }
    load(font, text) {
      if (arguments.length < 1) return P.reject(new TypeError("Failed to execute 'load' on 'FontFaceSet': 1 argument required, but only 0 present."));
      const faces = find(font, text);
      if (!faces) return P.reject(syntax("'" + font + "' is not a font"));
      const next = faces.filter((f) => f.status === 'unloaded');
      const loaded = faces.map((f) => f.loaded);
      if (next.length) start(next);
      return P.all(loaded);
    }
  }
  const find = (font, text) => {
    const numbers = native.needed(String(font), text === undefined ? ' ' : String(text));
    return numbers && all().filter((f) => numbers.includes(own.number(f)));
  };
  for (const type of ['loading', 'loadingdone', 'loadingerror']) {
    let handler = null; // `dispatchEvent` calls it
    getter(FontFaceSet.prototype, 'on' + type, () => handler, (f) => {
      handler = typeof f === 'function' ? f : null;
      if (handler) watch();
    });
  }
  expose(FontFaceSet);
  set = new FontFaceSet(illegal);
  getter(g.Document.prototype, 'fonts', () => set);
})
