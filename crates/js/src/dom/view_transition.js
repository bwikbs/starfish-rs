// E234-M5: `document.startViewTransition()` (CSS View Transitions 1 §6, 2 §4): the phases and
// the promises. What is captured and styled is `view_transition.rs`'s.
(function (native) {
  'use strict';
  const g = globalThis;
  const { defineProperty } = Object;
  const DOMException = g.DOMException;
  const { setTimeout, clearTimeout } = g;
  const requestFrame = g.requestAnimationFrame;
  const allAnimations = g.Document.prototype.getAnimations;
  const TOKEN = {};
  const T = new WeakMap();
  const error = (name, text) => new DOMException(text, name);
  const TIMEOUT = 4000; // as Chrome
  // The one that `document.activeViewTransition` is, and those skipped whose callback is due.
  let active = null;
  let due = [];

  // The page is shown again after that time.
  let timer = 0;
  function look(ms) {
    clearTimeout(timer);
    timer = setTimeout(() => {}, ms);
  }

  const of = (o) => {
    const t = T.get(o);
    if (!t) throw new TypeError('Illegal invocation');
    return t;
  };
  function deferred() {
    const d = {};
    d.promise = new Promise((resolve, reject) => { d.resolve = resolve; d.reject = reject; });
    return d;
  }

  const SETS = new WeakMap();
  const setOf = (o) => {
    const s = SETS.get(o);
    if (!s) throw new TypeError('Illegal invocation');
    return s;
  };
  // Reserved names stay in the set and match nothing.
  const real = (n) => !/^(-ua-|none$)/i.test(n);
  const tell = (s) => { if (active && active.types === s) native.types(Array.from(s.set).filter(real)); };
  class ViewTransitionTypeSet {
    constructor() { if (arguments[0] !== TOKEN) throw new TypeError('Illegal constructor'); }
    get size() { return setOf(this).set.size; }
    has(v) { return setOf(this).set.has(String(v)); }
    add(v) { const s = setOf(this); s.set.add(String(v)); tell(s); return this; }
    delete(v) { const s = setOf(this); const had = s.set.delete(String(v)); tell(s); return had; }
    clear() { const s = setOf(this); s.set.clear(); tell(s); }
    entries() { return setOf(this).set.entries(); }
    values() { return setOf(this).set.values(); }
    keys() { return setOf(this).set.values(); }
    forEach(f) { const self = arguments[1]; setOf(this).set.forEach((v) => f.call(self, v, v, this)); }
  }
  defineProperty(ViewTransitionTypeSet.prototype, Symbol.iterator, { value: ViewTransitionTypeSet.prototype.values, writable: true, configurable: true });

  // (A getter of a promise rejects it.)
  const promised = (o, name) => { try { return of(o)[name].promise; } catch (e) { return Promise.reject(e); } };
  class ViewTransition {
    constructor() { if (arguments[0] !== TOKEN) throw new TypeError('Illegal constructor'); }
    get updateCallbackDone() { return promised(this, 'updated'); }
    get ready() { return promised(this, 'ready'); }
    get finished() { return promised(this, 'finished'); }
    get types() { return of(this).types.self; }
    get transitionRoot() { of(this); return g.document.documentElement; }
    skipTransition() {
      const t = of(this);
      if (t.phase !== 'done') skip(t, error('AbortError', 'Transition was skipped'));
    }
    waitUntil(promise) {
      const t = of(this);
      if (!arguments.length) throw new TypeError('1 argument required.');
      t.waits++;
      const over = () => { t.waits--; look(0); };
      Promise.resolve(promise).then(over, over);
    }
  }

  function start(arg) {
    let update = null;
    let types = null;
    if (typeof arg === 'function') update = arg;
    else if (arg !== undefined && arg !== null) {
      if (typeof arg !== 'object') throw new TypeError("The argument is neither a function nor a dictionary.");
      const list = arg.types;
      if (list !== undefined && list !== null) types = Array.from(list, String);
      const f = arg.update;
      if (f !== undefined && f !== null) {
        if (typeof f !== 'function') throw new TypeError("'update' is not a function.");
        update = f;
      }
    }
    const self = new ViewTransition(TOKEN);
    const t = { self, update, phase: 'pending', updated: deferred(), ready: deferred(), finished: deferred(), waits: 0, called: false,
      types: { set: new Set(types || []), self: new ViewTransitionTypeSet(TOKEN) }, began: 0 };
    T.set(self, t);
    SETS.set(t.types.self, t.types);
    if (!native.attached()) {
      skip(t, error('AbortError', 'The document is in no window'));
      Promise.resolve().then(flushDue);
      return self;
    }
    if (g.document.visibilityState === 'hidden') {
      skip(t, error('InvalidStateError', 'The document is hidden'));
      return self;
    }
    if (active) skip(active, error('AbortError', 'Another transition was started'));
    active = t;
    native.start(Array.from(t.types.set).filter(real));
    return self;
  }

  // "Call the update callback"
  function callUpdate(t) {
    if (t.called) return;
    t.called = true;
    if (t.phase !== 'done') t.phase = 'called';
    let result;
    try { result = Promise.resolve(t.update ? t.update() : undefined); } catch (e) { result = Promise.reject(e); }
    result.then(() => {
      t.updated.resolve();
      if (t.phase === 'done') t.finished.resolve();
      else activate(t);
    }, (e) => {
      t.updated.reject(e);
      if (t.phase !== 'done') skip(t, e);
      t.finished.reject(e);
    });
    if (t.phase !== 'done') {
      setTimeout(() => {
        if (t.phase === 'called' && !native.over()) skip(t, error('TimeoutError', 'The update callback took too long'));
      }, TIMEOUT);
    }
  }
  function flushDue() {
    const all = due;
    due = [];
    all.forEach(callUpdate);
  }

  function end(t) {
    t.phase = 'done';
    if (active === t) {
      active = null;
      native.clear();
    }
  }
  // "Skip the view transition"
  function skip(t, reason) {
    if (!t.called) {
      due.push(t);
      setTimeout(flushDue, 0);
    }
    end(t);
    t.ready.reject(reason);
    // (`finished` is as `updateCallbackDone`, which nobody listens to for that.)
    if (t.animated) t.finished.resolve();
  }

  function activate(t) {
    if (t.phase === 'done' || native.over()) return;
    const failed = native.activate();
    if (failed) {
      skip(t, error('InvalidStateError', failed));
      return t.finished.resolve();
    }
    t.phase = 'animating';
    t.animated = true;
    t.began = native.now();
    t.ready.resolve();
    requestFrame(() => {});
  }

  // Each time that the page is shown.
  function step(again) {
    const t = active;
    if (!t || native.over()) return;
    if (t.phase === 'pending') {
      flushDue();
      if (active !== t) return;
      const failed = native.capture();
      if (failed) return skip(t, error('InvalidStateError', failed));
      t.phase = 'captured';
      setTimeout(() => callUpdate(t), 0);
    } else if (t.phase === 'captured' || t.phase === 'called') {
      if (native.resized()) skip(t, error('InvalidStateError', 'The window has another size'));
    } else if (t.phase === 'animating') {
      const failed = native.resized() ? 'The window has another size' : native.update();
      if (failed) return skip(t, error('InvalidStateError', failed));
      if (t.waits) return;
      // When the last one is over; `null`: one is not for now.
      let last = 0;
      let some = false;
      for (const a of allAnimations.call(g.document)) {
        const e = a.effect;
        if (!/^::view-transition/.test(e && e.pseudoElement || '')) continue;
        some = true;
        if (a.playState === 'paused' || a.pending) return;
        if (a.playState !== 'running') continue;
        const { endTime, localTime } = e.getComputedTiming();
        const left = (a.playbackRate > 0 ? endTime - localTime : localTime) / Math.abs(a.playbackRate);
        last = Math.max(last, left || 0, 1);
      }
      // (Nothing is over in the frame it began in, but for one without any after the callbacks of it.)
      if (!some && !again) return requestFrame(() => step(true));
      if (some && native.now() <= t.began) return;
      if (!last) {
        end(t);
        t.finished.resolve();
      } else if (Number.isFinite(last)) look(Math.ceil(last));
    }
  }
  native.hook(step);

  const methods = {
    startViewTransition(callbackOptions) {
      if (this !== g.document) throw new TypeError('Illegal invocation');
      return start(callbackOptions);
    },
  };
  defineProperty(methods.startViewTransition, 'length', { value: 0 });
  defineProperty(g.Document.prototype, 'startViewTransition', { value: methods.startViewTransition, writable: true, enumerable: true, configurable: true });
  defineProperty(g.Document.prototype, 'activeViewTransition', {
    get() { return this === g.document && active ? active.self : null; }, enumerable: true, configurable: true,
  });
  for (const C of [ViewTransition, ViewTransitionTypeSet]) {
    defineProperty(C.prototype, Symbol.toStringTag, { value: C.name, configurable: true });
    for (const k of Object.getOwnPropertyNames(C.prototype)) {
      if (k !== 'constructor') defineProperty(C.prototype, k, { enumerable: true });
    }
    defineProperty(g, C.name, { value: C, writable: true, configurable: true });
  }
})
