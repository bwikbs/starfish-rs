// E108-M2: what else pages expect of `window`, `document` and `navigator`, over the
// natives of `window.rs`. Evaluated once per script context, after `view.js`.
(function (native) {
  'use strict';
  const g = globalThis;
  const { document, EventTarget, DOMException, navigator, history } = g;
  const defineProperty = Object.defineProperty;
  const hide = (o, k, value) => defineProperty(o, k, { value, writable: true, configurable: true });
  const getter = (o, k, get, set) => defineProperty(o, k, { get, set, enumerable: true, configurable: true });
  const values = (o, all) => { for (const k of Object.keys(all)) getter(o, k, () => all[k]); };
  const methods = (o, fns) => {
    for (const k of Object.keys(fns)) defineProperty(o, k, { value: fns[k], writable: true, enumerable: true, configurable: true });
  };
  const expose = (C) => {
    defineProperty(C.prototype, Symbol.toStringTag, { value: C.name, configurable: true });
    hide(g, C.name, C);
  };
  const illegal = () => { throw new TypeError('Illegal constructor'); };
  const refuse = (name, message) => Promise.reject(new DOMException(message, name));

  // --- Uncaught exceptions ---
  methods(g, {
    reportError(e) {
      if (arguments.length < 1) throw new TypeError("Failed to execute 'reportError' on 'Window': 1 argument required, but only 0 present.");
      native.report(e);
    },
  });
  // The event listeners are called for now.
  defineProperty(g, 'event', { get: native.event, set(value) { hide(g, 'event', value); }, configurable: true });

  // --- Dialogs ---
  // shortcut: nobody is asked; the text goes to the console and the answer is that
  // of a dismissed dialog. Ask the embedder when a shell can show one.
  const say = (m) => g.console && g.console.info(m);
  methods(g, {
    alert(message) { say('alert: ' + (message === undefined ? '' : String(message))); },
    confirm(message) { say('confirm: ' + (message === undefined ? '' : String(message))); return false; },
    prompt(message) { say('prompt: ' + (message === undefined ? '' : String(message))); return null; },
    print() {},
    // shortcut: there is one window; what would open another is blocked.
    open(url, target) {
      const t = target === undefined ? '' : String(target).toLowerCase();
      const w = t === '_self' ? g : t === '_parent' ? g.parent : t === '_top' ? g.top : null;
      if (w && url !== undefined && String(url) !== '') w.location.href = new URL(String(url), document.baseURI).href;
      return w;
    },
    close() {},
    stop() {},
    focus() {},
    blur() {},
    find() { return false; },
    moveTo() {}, moveBy() {}, resizeTo() {}, resizeBy() {},
    captureEvents() {}, releaseEvents() {},
  });
  class BarProp { get visible() { return true; } }
  expose(BarProp);
  for (const k of ['locationbar', 'menubar', 'personalbar', 'scrollbars', 'statusbar', 'toolbar']) {
    const bar = new BarProp();
    getter(g, k, () => bar);
  }
  for (const [k, value] of [['status', ''], ['opener', null], ['crossOriginIsolated', false], ['originAgentCluster', false], ['clientInformation', navigator]]) {
    defineProperty(g, k, { value, writable: true, enumerable: true, configurable: true });
  }

  // --- Idle callbacks ---
  const setTimer = g.setTimeout, clearTimer = g.clearTimeout;
  const now = g.performance.now;
  class IdleDeadline {
    #end;
    #late;
    constructor(key, end, late) {
      if (key !== illegal) illegal();
      this.#end = end;
      this.#late = late;
    }
    timeRemaining() { return Math.max(0, this.#end - now()); }
    get didTimeout() { return this.#late; }
  }
  expose(IdleDeadline);
  methods(g, {
    // shortcut: the next task, whether or not there is a frame to make.
    requestIdleCallback(callback) {
      if (typeof callback !== 'function') throw new TypeError("Failed to execute 'requestIdleCallback' on 'Window': parameter 1 is not of type 'Function'.");
      return setTimer(() => callback(new IdleDeadline(illegal, now() + 50, false)), 1);
    },
    cancelIdleCallback(id) { clearTimer(id); },
  });

  // --- Performance (High Resolution Time, Performance Timeline, User Timing) ---
  const origin = Date.now() - now();
  const entries = [], observers = new Set();
  const KEY = Symbol('entry');
  const entryOf = (proto, type, o) => Object.assign(Object.create(proto), { [KEY]: Object.assign({ entryType: type }, o) });
  class PerformanceEntry {
    constructor() { illegal(); }
    toJSON() {
      const out = {};
      for (let p = Object.getPrototypeOf(this); p && p !== Object.prototype; p = Object.getPrototypeOf(p)) {
        for (const k of Object.keys(p)) if (typeof this[k] !== 'function') out[k] = this[k];
      }
      return out;
    }
  }
  const fields = (C, ...names) => { for (const k of names) getter(C.prototype, k, function () { return this[KEY][k]; }); };
  fields(PerformanceEntry, 'name', 'entryType', 'startTime', 'duration');
  expose(PerformanceEntry);
  const clone = (v) => (v === undefined || v === null ? null : g.structuredClone(v));
  class PerformanceMark extends PerformanceEntry {
    constructor(name, options) {
      if (arguments.length < 1) throw new TypeError("Failed to construct 'PerformanceMark': 1 argument required, but only 0 present.");
      name = String(name);
      const { startTime, detail } = options || {};
      if (name in timing) throw new DOMException("'" + name + "' is part of the PerformanceTiming interface, and cannot be used as a mark name.", 'SyntaxError');
      const at = startTime === undefined ? now() : Number(startTime);
      if (!(at >= 0)) throw new TypeError("'" + name + "' cannot have a negative start time.");
      return Object.setPrototypeOf(entryOf(PerformanceMark.prototype, 'mark', { name, startTime: at, duration: 0, detail: clone(detail) }), new.target.prototype);
    }
  }
  class PerformanceMeasure extends PerformanceEntry {}
  fields(PerformanceMark, 'detail');
  fields(PerformanceMeasure, 'detail');
  Object.setPrototypeOf(PerformanceMark, PerformanceEntry);
  expose(PerformanceMark);
  expose(PerformanceMeasure);
  class PerformanceResourceTiming extends PerformanceEntry {}
  class PerformanceNavigationTiming extends PerformanceResourceTiming {}
  expose(PerformanceResourceTiming);
  expose(PerformanceNavigationTiming);

  // When the page was made ready. What came before the scripts is at 0.
  const steps = { domInteractive: 0, domContentLoadedEventStart: 0, domContentLoadedEventEnd: 0, domComplete: 0, loadEventStart: 0, loadEventEnd: 0 };
  const BEFORE = ['redirectStart', 'redirectEnd', 'fetchStart', 'domainLookupStart', 'domainLookupEnd', 'connectStart', 'connectEnd',
    'secureConnectionStart', 'requestStart', 'responseStart', 'responseEnd', 'unloadEventStart', 'unloadEventEnd'];
  for (const k of BEFORE) getter(PerformanceNavigationTiming.prototype, k, () => 0);
  for (const k of Object.keys(steps)) getter(PerformanceNavigationTiming.prototype, k, () => steps[k]);
  values(PerformanceNavigationTiming.prototype, { initiatorType: 'navigation', type: 'navigate', redirectCount: 0, nextHopProtocol: '',
    transferSize: 0, encodedBodySize: 0, decodedBodySize: 0, serverTiming: Object.freeze([]), workerStart: 0 });
  const navigation = entryOf(PerformanceNavigationTiming.prototype, 'navigation', { name: document.URL, startTime: 0 });
  defineProperty(navigation[KEY], 'duration', { get: () => steps.loadEventEnd });
  entries.push(navigation);
  const reached = (...names) => { for (const k of names) steps[k] = now(); };
  g.addEventListener('DOMContentLoaded', () => reached('domInteractive', 'domContentLoadedEventStart', 'domContentLoadedEventEnd'), true);
  g.addEventListener('load', (e) => {
    if (e.target === g || e.target === document) reached('domComplete', 'loadEventStart', 'loadEventEnd');
  }, true);

  class PerformanceTiming { constructor() { illegal(); } toJSON() { return PerformanceEntry.prototype.toJSON.call(this); } }
  const started = Math.round(origin);
  for (const k of ['navigationStart', ...BEFORE, 'domLoading', ...Object.keys(steps)]) {
    // What did not happen (yet) is 0.
    const none = /^(redirect|unload|secure)/.test(k);
    getter(PerformanceTiming.prototype, k, () => (none || k in steps && !steps[k] ? 0 : started + Math.round(steps[k] || 0)));
  }
  expose(PerformanceTiming);
  const timing = Object.create(PerformanceTiming.prototype);
  class PerformanceNavigation { constructor() { illegal(); } toJSON() { return { type: 0, redirectCount: 0 }; } }
  values(PerformanceNavigation.prototype, { type: 0, redirectCount: 0 });
  for (const [i, k] of ['TYPE_NAVIGATE', 'TYPE_RELOAD', 'TYPE_BACK_FORWARD'].entries()) defineProperty(PerformanceNavigation, k, { value: i, enumerable: true });
  expose(PerformanceNavigation);

  const sorted = (list) => list.slice().sort((a, b) => a.startTime - b.startTime);
  const pick = (list, name, type) => sorted(list.filter((e) => (name === undefined || e.name === String(name)) && (type === undefined || e.entryType === String(type))));
  const add = (entry) => {
    entries.push(entry);
    for (const o of observers) o[KEY](entry);
    return entry;
  };
  const timeOf = (mark) => {
    if (typeof mark === 'number') {
      if (mark < 0) throw new TypeError('a negative time');
      return mark;
    }
    const name = String(mark);
    const last = entries.filter((e) => e.entryType === 'mark' && e.name === name).pop();
    if (last) return last.startTime;
    if (!(name in timing) || typeof timing[name] !== 'number') throw new DOMException("The mark '" + name + "' does not exist.", 'SyntaxError');
    if (name !== 'navigationStart' && !timing[name]) throw new DOMException("'" + name + "' is empty: either the event hasn't happened yet, or it would provide cross-origin timing information.", 'InvalidAccessError');
    return timing[name] - started;
  };
  const drop = (type, name) => {
    for (let i = entries.length; i--;) if (entries[i].entryType === type && (name === undefined || entries[i].name === String(name))) entries.splice(i, 1);
  };
  class Performance extends EventTarget {
    constructor(key) { if (key !== illegal) illegal(); super(); }
    now() { return now(); }
    toJSON() { return { timeOrigin: origin, timing: timing.toJSON(), navigation: performance.navigation.toJSON() }; }
    mark(name, options) {
      if (arguments.length < 1) throw new TypeError("Failed to execute 'mark' on 'Performance': 1 argument required, but only 0 present.");
      return add(new PerformanceMark(name, options));
    }
    measure(name, from, to) {
      if (arguments.length < 1) throw new TypeError("Failed to execute 'measure' on 'Performance': 1 argument required, but only 0 present.");
      const o = from !== null && typeof from === 'object' ? from : {};
      const given = Object.keys(o).some((k) => ['start', 'end', 'duration', 'detail'].includes(k) && o[k] !== undefined);
      if (given && (to !== undefined || o.start === undefined && o.end === undefined || [o.start, o.end, o.duration].every((v) => v !== undefined))) {
        throw new TypeError("Failed to execute 'measure' on 'Performance': the options do not name two of start, end and duration.");
      }
      const at = (v) => (v === undefined ? undefined : timeOf(v));
      let [start, end] = given ? [at(o.start), at(o.end)] : [at(from === null || typeof from === 'object' ? undefined : from), at(to)];
      if (o.duration !== undefined) {
        if (start === undefined) start = end - timeOf(o.duration);
        else end = start + timeOf(o.duration);
      }
      if (end === undefined) end = now();
      if (start === undefined) start = 0;
      return add(entryOf(PerformanceMeasure.prototype, 'measure', { name: String(name), startTime: start, duration: end - start, detail: clone(o.detail) }));
    }
    clearMarks(name) { drop('mark', name); }
    clearMeasures(name) { drop('measure', name); }
    clearResourceTimings() {}
    setResourceTimingBufferSize() {}
    getEntries() { return sorted(entries); }
    getEntriesByType(type) { return pick(entries, undefined, type); }
    getEntriesByName(name, type) { return pick(entries, name, type); }
  }
  for (const k of Object.getOwnPropertyNames(Performance.prototype)) if (k !== 'constructor') defineProperty(Performance.prototype, k, { enumerable: true });
  values(Performance.prototype, { timeOrigin: origin, timing, navigation: Object.create(PerformanceNavigation.prototype) });
  expose(Performance);
  const performance = new Performance(illegal);
  defineProperty(g, 'performance', { get: () => performance, set(value) { defineProperty(g, 'performance', { value, writable: true, enumerable: true, configurable: true }); }, enumerable: true, configurable: true });

  class PerformanceObserverEntryList {
    #list;
    constructor(key, list) { if (key !== illegal) illegal(); this.#list = list; }
    getEntries() { return sorted(this.#list); }
    getEntriesByType(type) { return pick(this.#list, undefined, type); }
    getEntriesByName(name, type) { return pick(this.#list, name, type); }
  }
  expose(PerformanceObserverEntryList);
  // shortcut: no `resource`, `paint`, … entries: the embedder measures those.
  const TYPES = Object.freeze(['mark', 'measure', 'navigation']);
  class PerformanceObserver {
    #callback;
    #types = new Set();
    #queue = [];
    #due = false;
    constructor(callback) {
      if (typeof callback !== 'function') throw new TypeError("Failed to construct 'PerformanceObserver': parameter 1 is not of type 'Function'.");
      this.#callback = callback;
    }
    static get supportedEntryTypes() { return TYPES; }
    observe(options) {
      const { entryTypes, type, buffered } = options || {};
      if (entryTypes === undefined && type === undefined) throw new TypeError("Failed to execute 'observe' on 'PerformanceObserver': An observe() call must include either entryTypes or type arguments.");
      if (entryTypes !== undefined && (type !== undefined || buffered !== undefined)) throw new TypeError("Failed to execute 'observe' on 'PerformanceObserver': An observe() call must not include both entryTypes and type arguments.");
      const all = (entryTypes === undefined ? [String(type)] : Array.from(entryTypes, String)).filter((t) => TYPES.includes(t));
      if (!all.length) return;
      if (entryTypes !== undefined) this.#types.clear();
      for (const t of all) this.#types.add(t);
      observers.add(this);
      if (buffered) for (const e of pick(entries, undefined, type)) this[KEY](e);
    }
    disconnect() { observers.delete(this); this.#types.clear(); this.#queue = []; }
    takeRecords() { const all = this.#queue; this.#queue = []; return all; }
    [KEY](entry) {
      if (!this.#types.has(entry.entryType)) return;
      this.#queue.push(entry);
      if (this.#due) return;
      this.#due = true;
      setTimer(() => {
        this.#due = false;
        const all = this.takeRecords();
        if (all.length) this.#callback.call(this, new PerformanceObserverEntryList(illegal, all), this, { droppedEntriesCount: 0 });
      }, 0);
    }
  }
  expose(PerformanceObserver);

  // --- navigator, screen, history ---
  class Navigator { constructor() { illegal(); } }
  expose(Navigator);
  Object.setPrototypeOf(navigator, Navigator.prototype);
  const none = (name, extra) => {
    const C = { [name]: class { constructor() { illegal(); } item() { return null; } namedItem() { return null; } } }[name];
    values(C.prototype, { length: 0 });
    defineProperty(C.prototype, Symbol.iterator, { value: Array.prototype[Symbol.iterator], writable: true, configurable: true });
    if (extra) methods(C.prototype, extra);
    expose(C);
    return Object.create(C.prototype);
  };
  values(navigator, {
    appCodeName: 'Mozilla', appName: 'Netscape', appVersion: navigator.userAgent.replace(/^Mozilla\//, ''), product: 'Gecko', productSub: '20030107',
    vendor: '', vendorSub: '', onLine: true, hardwareConcurrency: native.cores, maxTouchPoints: 0, doNotTrack: null, webdriver: false,
    pdfViewerEnabled: false, plugins: none('PluginArray', { refresh() {} }), mimeTypes: none('MimeTypeArray'),
    userActivation: Object.freeze({ hasBeenActive: false, isActive: false }),
  });
  methods(navigator, {
    javaEnabled() { return false; },
    sendBeacon(url, data) {
      url = new URL(String(url), document.baseURI);
      if (!/^https?:$/.test(url.protocol)) throw new TypeError("Failed to execute 'sendBeacon' on 'Navigator': Beacons are only supported over HTTP(S).");
      g.fetch(url.href, { method: 'POST', body: data, mode: 'no-cors', credentials: 'include', keepalive: true }).catch(() => {});
      return true;
    },
  });
  class ScreenOrientation extends EventTarget {
    constructor(key) { if (key !== illegal) illegal(); super(); }
    get type() { return g.innerWidth < g.innerHeight ? 'portrait-primary' : 'landscape-primary'; }
    get angle() { return 0; }
    lock() { return refuse('NotSupportedError', 'screen.orientation.lock() is not available on this device.'); }
    unlock() {}
  }
  ScreenOrientation.prototype.onchange = null;
  expose(ScreenOrientation);
  values(g.Screen.prototype, { availLeft: 0, availTop: 0, isExtended: false, orientation: new ScreenOrientation(illegal) });
  for (const [name, o] of [['Location', g.location], ['History', history]]) {
    const C = { [name]: class { constructor() { illegal(); } } }[name];
    expose(C);
    Object.setPrototypeOf(o, C.prototype);
  }
  let restoration = 'auto';
  getter(history, 'scrollRestoration', () => restoration, (v) => { if (v === 'auto' || v === 'manual') restoration = v; });

  // --- console ---
  // shortcut: groups are not indented.
  const console = g.console || {};
  const { log = () => {}, info = log, warn = log } = console;
  const counts = new Map(), timers = new Map();
  const label = (v) => (v === undefined ? 'default' : String(v));
  const lap = (k, rest, end) => {
    if (!timers.has(k)) return warn("Timer '" + k + "' does not exist");
    log(k + ': ' + (now() - timers.get(k)) + ' ms', ...rest);
    if (end) timers.delete(k);
    return undefined;
  };
  methods(console, {
    group(...data) { if (data.length) log(...data); },
    groupCollapsed(...data) { if (data.length) log(...data); },
    groupEnd() {},
    dirxml: log,
    clear() {},
    trace(...data) { info('Trace:', ...data); },
    count(k) { k = label(k); counts.set(k, (counts.get(k) || 0) + 1); log(k + ': ' + counts.get(k)); },
    countReset(k) { k = label(k); if (counts.has(k)) counts.set(k, 0); else warn("Count for '" + k + "' does not exist"); },
    time(k) { k = label(k); if (timers.has(k)) warn("Timer '" + k + "' already exists"); else timers.set(k, now()); },
    timeLog(k, ...data) { lap(label(k), data, false); },
    timeEnd(k) { lap(label(k), [], true); },
    timeStamp() {}, profile() {}, profileEnd() {},
  });

  // --- document ---
  const D = g.Document.prototype;
  const pad = (n) => String(n).padStart(2, '0');
  const loaded = new Date();
  const reflect = (k, el, attr) => getter(D, k, function () { const e = el(this); return e ? e.getAttribute(attr) || '' : ''; },
    function (v) { const e = el(this); if (e) e.setAttribute(attr, v === null && k !== 'dir' ? '' : String(v)); });
  for (const [k, attr] of [['fgColor', 'text'], ['bgColor', 'bgcolor'], ['linkColor', 'link'], ['vlinkColor', 'vlink'], ['alinkColor', 'alink']]) {
    reflect(k, (d) => d.body, attr);
  }
  getter(D, 'dir', function () {
    const v = (this.documentElement && this.documentElement.getAttribute('dir') || '').toLowerCase();
    return ['ltr', 'rtl', 'auto'].includes(v) ? v : '';
  }, function (v) { if (this.documentElement) this.documentElement.setAttribute('dir', String(v)); });
  getter(D, 'documentURI', function () { return this.URL; });
  // shortcut: the host only; a page cannot widen it.
  getter(D, 'domain', () => g.location.hostname, () => {});
  getter(D, 'lastModified', () => pad(loaded.getMonth() + 1) + '/' + pad(loaded.getDate()) + '/' + loaded.getFullYear() + ' ' + [loaded.getHours(), loaded.getMinutes(), loaded.getSeconds()].map(pad).join(':'));
  getter(D, 'rootElement', function () { const e = this.documentElement; return e && e.localName === 'svg' ? e : null; });
  values(D, { prerendering: false, wasDiscarded: false, fullscreenEnabled: false, fullscreenElement: null, pictureInPictureEnabled: false,
    pictureInPictureElement: null, pointerLockElement: null });
  methods(D, {
    exitFullscreen() { return Promise.reject(new TypeError('Document not active')); },
    exitPictureInPicture() { return refuse('InvalidStateError', 'There is no Picture-in-Picture element in this document.'); },
    exitPointerLock() {},
    clear() {}, captureEvents() {}, releaseEvents() {},
  });

  // --- Elements ---
  const E = g.Element.prototype;
  methods(E, {
    webkitMatchesSelector(selectors) { return this.matches(selectors); },
    scrollIntoViewIfNeeded(center) { this.scrollIntoView({ block: center === false ? 'nearest' : 'center', inline: 'nearest' }); },
    getHTML() { return this.innerHTML; },
    setHTMLUnsafe(html) { this.innerHTML = html; },
    requestFullscreen() { return Promise.reject(new TypeError('Permissions check failed')); },
    requestPointerLock() { return refuse('NotSupportedError', 'There is no pointer to lock.'); },
  });

  const parentLike = [g.Document, g.DocumentFragment, g.Element];
  for (const C of parentLike) {
    // shortcut: what `insertBefore` keeps, no more (focus, transitions, a frame's
    // document); keep the rest when a page moves such nodes.
    methods(C.prototype, {
      moveBefore(node, child) {
        if (!(node instanceof g.Element || node instanceof g.CharacterData) || node instanceof g.Text && this instanceof g.Document) {
          throw new DOMException("Failed to execute 'moveBefore' on '" + C.name + "': The node to be moved must be an Element or CharacterData node.", 'HierarchyRequestError');
        }
        const root = (n) => n.getRootNode({ composed: true });
        if (root(this) !== root(node)) {
          throw new DOMException("Failed to execute 'moveBefore' on '" + C.name + "': State-preserving atomic move cannot be performed on nodes participating in an invalid hierarchy.", 'HierarchyRequestError');
        }
        this.insertBefore(node, child);
      },
    });
  }

  // --- Namespaces (DOM "locate a namespace") ---
  const XML = 'http://www.w3.org/XML/1998/namespace', XMLNS = 'http://www.w3.org/2000/xmlns/';
  const up = (node) => (node.nodeType === 1 ? node : node.nodeType === 9 ? node.documentElement
    : node.nodeType === 2 ? node.ownerElement : node.nodeType === 10 || node.nodeType === 11 ? null : node.parentElement);
  const namespaceOf = (node, prefix) => {
    for (let e = up(node); e; e = e.parentElement) {
      if (e.namespaceURI !== null && (e.prefix || null) === prefix) return e.namespaceURI;
      const a = [...e.attributes].find((a) => a.namespaceURI === XMLNS && (prefix === null ? !a.prefix && a.localName === 'xmlns' : a.prefix === 'xmlns' && a.localName === prefix));
      if (a) return a.value || null;
    }
    return null;
  };
  methods(g.Node.prototype, {
    lookupNamespaceURI(prefix) {
      prefix = prefix === null || prefix === undefined || prefix === '' ? null : String(prefix);
      return prefix === 'xml' ? XML : prefix === 'xmlns' ? XMLNS : namespaceOf(this, prefix);
    },
    isDefaultNamespace(ns) {
      return (ns === undefined || ns === null || ns === '' ? null : String(ns)) === namespaceOf(this, null);
    },
    lookupPrefix(ns) {
      if (ns === undefined || ns === null || ns === '') return null;
      ns = String(ns);
      for (let e = up(this); e; e = e.parentElement) {
        if (e.namespaceURI === ns && e.prefix) return e.prefix;
        const a = [...e.attributes].find((a) => a.namespaceURI === XMLNS && a.prefix === 'xmlns' && a.value === ns);
        if (a) return a.localName;
      }
      return null;
    },
  });
  values(D, { xmlEncoding: null, xmlVersion: null, xmlStandalone: false });
  getter(D, 'contentType', function () { return g.XMLDocument && this instanceof g.XMLDocument ? 'application/xml' : 'text/html'; });
  getter(D, 'webkitHidden', function () { return this.hidden; });
  getter(D, 'webkitVisibilityState', function () { return this.visibilityState; });
  if (g.Selection) {
    for (const [k, from] of [['baseNode', 'anchorNode'], ['baseOffset', 'anchorOffset'], ['extentNode', 'focusNode'], ['extentOffset', 'focusOffset']]) {
      getter(g.Selection.prototype, k, function () { return this[from]; });
    }
  }

  // --- Custom elements ---
  const registry = g.customElements;
  if (registry) {
    const { define, get } = registry;
    const names = new Map(), waiting = new Map();
    const RESERVED = ['annotation-xml', 'color-profile', 'font-face', 'font-face-src', 'font-face-uri', 'font-face-format', 'font-face-name', 'missing-glyph'];
    const valid = (name) => /^[a-z][-.0-9_a-z\u00B7\u00C0-\u{EFFFF}]*-[-.0-9_a-z\u00B7\u00C0-\u{EFFFF}]*$/u.test(name) && !RESERVED.includes(name);
    const bad = (name, where) => new DOMException((where || '') + '"' + name + '" is not a valid custom element name', 'SyntaxError');
    const DEFINE = "Failed to execute 'define' on 'CustomElementRegistry': ";
    class CustomElementRegistry { constructor() { illegal(); } }
    expose(CustomElementRegistry);
    for (const k of Object.getOwnPropertyNames(registry)) delete registry[k];
    Object.setPrototypeOf(registry, CustomElementRegistry.prototype);
    methods(CustomElementRegistry.prototype, {
      define(name, ctor, options) {
        if (typeof ctor !== 'function') throw new TypeError("Failed to execute 'define' on 'CustomElementRegistry': The provided value is not of type 'CustomElementConstructor'.");
        name = String(name);
        if (!valid(name)) throw bad(name, DEFINE);
        if (get.call(this, name)) throw new DOMException(DEFINE + 'the name "' + name + '" has already been used with this registry', 'NotSupportedError');
        if (names.has(ctor)) throw new DOMException(DEFINE + 'this constructor has already been used with this registry', 'NotSupportedError');
        names.set(ctor, name);
        define.call(this, name, ctor, options);
        const w = waiting.get(name);
        if (w) { waiting.delete(name); w.resolve(ctor); }
      },
      get(name) { return get.call(this, name); },
      getName(ctor) { return names.has(ctor) ? names.get(ctor) : null; },
      whenDefined(name) {
        name = String(name);
        if (!valid(name)) return Promise.reject(bad(name));
        const ctor = get.call(this, name);
        if (ctor) return Promise.resolve(ctor);
        if (!waiting.has(name)) {
          let resolve;
          const promise = new Promise((r) => { resolve = r; });
          waiting.set(name, { promise, resolve });
        }
        return waiting.get(name).promise;
      },
      // shortcut: elements are upgraded when defined or connected only.
      upgrade() {},
    });
  }

  // --- Font loading ---
  // shortcut: the fonts of `@font-face` are loaded when the page is painted, and a
  // `FontFace` made by a script is not used at all; add its bytes to the engine's
  // fonts when a page draws with one.
  class FontFace {
    #family;
    #loaded;
    constructor(family, source, descriptors) {
      if (arguments.length < 2) throw new TypeError("Failed to construct 'FontFace': 2 arguments required, but only " + arguments.length + ' present.');
      this.#family = String(family);
      this.#loaded = null;
      Object.assign(this, { style: 'normal', weight: 'normal', stretch: 'normal', unicodeRange: 'U+0-10FFFF', featureSettings: 'normal', variationSettings: 'normal', display: 'auto' }, descriptors);
    }
    get family() { return this.#family; }
    set family(v) { this.#family = String(v); }
    get status() { return this.#loaded ? 'loaded' : 'unloaded'; }
    get loaded() { return this.load(); }
    load() { return this.#loaded || (this.#loaded = Promise.resolve(this)); }
  }
  expose(FontFace);
  class FontFaceSet extends EventTarget {
    #faces = new Set();
    #ready = null;
    constructor(key) { if (key !== illegal) illegal(); super(); }
    get ready() { return this.#ready || (this.#ready = Promise.resolve(this)); }
    get status() { return 'loaded'; }
    get size() { return this.#faces.size; }
    add(face) { if (!(face instanceof FontFace)) throw new TypeError("Failed to execute 'add' on 'FontFaceSet': parameter 1 is not of type 'FontFace'."); this.#faces.add(face); return this; }
    delete(face) { return this.#faces.delete(face); }
    has(face) { return this.#faces.has(face); }
    clear() { this.#faces.clear(); }
    forEach(f, that) { this.#faces.forEach((x) => f.call(that, x, x, this)); }
    keys() { return this.#faces.keys(); }
    values() { return this.#faces.values(); }
    entries() { return this.#faces.entries(); }
    [Symbol.iterator]() { return this.#faces.values(); }
    check() { return true; }
    load() { return Promise.resolve([]); }
  }
  for (const k of ['onloading', 'onloadingdone', 'onloadingerror']) FontFaceSet.prototype[k] = null;
  expose(FontFaceSet);
  const fonts = new FontFaceSet(illegal);
  getter(D, 'fonts', () => fonts);
})
