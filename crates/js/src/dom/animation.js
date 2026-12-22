// E100-M4: Web Animations over the natives of `animation.rs`: `now()` (the
// document timeline, ms), `easing(text)` (its serialization or null),
// `valid(property, value)`, `timing(timingJSON, localTime, backwards)` (the
// computed timing), `sync(id, element, pseudo, stateJSON)` (the state the
// render samples from now on), and for CSS animations and transitions
// (E139-M1) `hook(f)`, `flush()`, `styleChange()`, `keyframes(name, easing)`,
// `transition(…)`, `current(…)`, `commit(…)`, `listens(type)`: see there.
// Procedures follow Web Animations Level 1 §4.4 (play, pause, finish …).
(function (native) {
  'use strict';
  const g = globalThis;
  const defineProperty = Object.defineProperty;
  const EventTarget = g.EventTarget;
  const dispatch = EventTarget.prototype.dispatchEvent;
  const setT = g.setTimeout;
  const clearT = g.clearTimeout;
  const Element = g.Element;
  const mainDoc = g.document;
  const styleProto = g.CSSStyleDeclaration ? g.CSSStyleDeclaration.prototype : {};
  const TOKEN = {};
  const expose = (name, v) => defineProperty(g, name, { value: v, writable: true, configurable: true });
  const invalidState = (msg) => new g.DOMException(msg, 'InvalidStateError');
  const abortError = () => new g.DOMException('The animation was aborted.', 'AbortError');
  const isObject = (v) => v !== null && (typeof v === 'object' || typeof v === 'function');
  const iterable = (v) => isObject(v) && typeof v[Symbol.iterator] === 'function';
  const json = (o) => JSON.stringify(o, (k, v) => (typeof v === 'number' && !isFinite(v) ? String(v) : v));
  const later = (f) => Promise.resolve().then(f);
  function deferred() {
    const d = { done: false };
    d.p = new Promise((res, rej) => { d.res = res; d.rej = rej; });
    return d;
  }
  const settled = (v) => ({ p: Promise.resolve(v), done: true, res() {}, rej() {} });
  function reject(d) {
    d.rej(abortError());
    d.p.catch(() => {}); // [[PromiseIsHandled]]
  }

  // --- timelines ---
  const TL = new WeakMap(); // timeline → { origin, active }
  class AnimationTimeline {
    constructor(token) {
      if (token !== TOKEN) throw new TypeError('Illegal constructor');
    }
    get currentTime() {
      if (!TL.has(this)) throw new TypeError('Illegal invocation');
      return tlTime(this);
    }
    get duration() { return null; }
  }
  class DocumentTimeline extends AnimationTimeline {
    constructor(options) {
      super(TOKEN);
      const v = isObject(options) ? options.originTime : undefined;
      const origin = v === undefined ? 0 : Number(v);
      if (!isFinite(origin)) throw new TypeError("Failed to construct 'DocumentTimeline': originTime is not finite.");
      TL.set(this, { origin, active: true });
    }
  }
  defineProperty(DocumentTimeline, 'length', { value: 0 });
  const tlTime = (tl) => {
    const t = tl ? TL.get(tl) : null;
    return t && t.active ? native.now() - t.origin : null;
  };
  const docTimeline = new DocumentTimeline();
  const otherTimelines = new WeakMap();
  // shortcut: only the main document has an active timeline (documents
  // without a browsing context are inactive per spec anyway); give iframe
  // documents their own once they get a browsing context.
  function timelineOf(doc) {
    if (doc === mainDoc) return docTimeline;
    let t = otherTimelines.get(doc);
    if (!t) {
      t = Object.create(DocumentTimeline.prototype);
      TL.set(t, { origin: 0, active: false });
      otherTimelines.set(doc, t);
    }
    return t;
  }

  // --- timing input ---
  const FILLS = ['none', 'forwards', 'backwards', 'both', 'auto'];
  const DIRECTIONS = ['normal', 'reverse', 'alternate', 'alternate-reverse'];
  const COMPOSITES = ['replace', 'add', 'accumulate'];
  const DEFAULT_TIMING = { delay: 0, endDelay: 0, fill: 'auto', iterationStart: 0, iterations: 1, duration: 'auto', direction: 'normal', easing: 'linear' };
  function enumValue(v, list, what) {
    const s = String(v);
    if (list.indexOf(s) < 0) throw new TypeError(`'${s}' is not a valid value for ${what}.`);
    return s;
  }
  function finiteNumber(v, what) {
    const n = Number(v);
    if (!isFinite(n)) throw new TypeError(`${what} must be finite.`);
    return n;
  }
  function easingValue(v) {
    const e = native.easing(String(v));
    if (e === null) throw new TypeError(`'${v}' is not a valid easing.`);
    return e;
  }
  // An `EffectTiming` / `OptionalEffectTiming` dictionary over `base`
  // (members in IDL order; validated before anything changes).
  function timingFrom(o, base) {
    const t = Object.assign({}, base || DEFAULT_TIMING);
    if (o === undefined || o === null) return t;
    if (!isObject(o)) throw new TypeError('The timing argument is not an object.');
    let v;
    if ((v = o.delay) !== undefined) t.delay = finiteNumber(v, 'delay');
    if ((v = o.direction) !== undefined) t.direction = enumValue(v, DIRECTIONS, 'direction');
    if ((v = o.duration) !== undefined) {
      if (typeof v === 'number') {
        if (isNaN(v) || v < 0) throw new TypeError('duration must be non-negative.');
        t.duration = v;
      } else if (String(v) === 'auto') t.duration = 'auto';
      else throw new TypeError(`'${v}' is not a valid duration.`);
    }
    if ((v = o.easing) !== undefined) t.easing = easingValue(v);
    if ((v = o.endDelay) !== undefined) t.endDelay = finiteNumber(v, 'endDelay');
    if ((v = o.fill) !== undefined) t.fill = enumValue(v, FILLS, 'fill');
    if ((v = o.iterationStart) !== undefined) {
      t.iterationStart = finiteNumber(v, 'iterationStart');
      if (t.iterationStart < 0) throw new TypeError('iterationStart must be non-negative.');
    }
    if ((v = o.iterations) !== undefined) {
      const n = Number(v);
      if (isNaN(n) || n < 0) throw new TypeError('iterations must be non-negative.');
      t.iterations = n;
    }
    return t;
  }
  const resolved = (t) => ({
    delay: t.delay, endDelay: t.endDelay, fill: t.fill === 'auto' ? 'none' : t.fill,
    iterationStart: t.iterationStart, iterations: t.iterations,
    duration: t.duration === 'auto' ? 0 : t.duration, direction: t.direction, easing: t.easing,
  });

  // --- keyframes (§5.10.3 "process a keyframes argument") ---
  // E108-M6: `offset`, `composite` and `easing` are the keyframe's own (the
  // `offset` property is `cssOffset`), not the `style` accessors of that name.
  const NOT_ANIMATABLE = /^(animation|transition)|^(contain|direction|textCombineUpright|textOrientation|unicodeBidi|willChange|writingMode|offset|composite|easing)$/;
  // shortcut: the animatable properties are the `style` accessors the
  // engine knows (`CSSStyleDeclaration`); extend that list to animate more.
  function animatable(k) {
    if (k.startsWith('--')) return true;
    if (k === 'float' || k.indexOf('-') >= 0 || NOT_ANIMATABLE.test(k)) return false;
    const d = Object.getOwnPropertyDescriptor(styleProto, k);
    if (!(k in styleProto)) return native.known(cssName(k));
    return !!(d && d.get && d.set && k !== 'cssText');
  }
  const cssName = (k) => (k === 'cssFloat' ? 'float' : k === 'cssOffset' ? 'offset'
    : k.startsWith('--') ? k : k.replace(/[A-Z]/g, (c) => '-' + c.toLowerCase()));
  function offsetValue(v) {
    if (v === null) return null;
    const calc = /^\s*calc\(([^()]+)\)\s*$/i.exec(typeof v === 'string' ? v : '');
    const n = Number(calc ? calc[1] : v);
    if (!isFinite(n)) throw new TypeError('Keyframe offsets must be finite numbers.');
    return n;
  }
  function compositeValue(v) {
    return enumValue(v, COMPOSITES.concat('auto'), 'composite');
  }
  // `(T or sequence<T>)`: an iterable → its items, else one value.
  const oneOrList = (v, conv) => (iterable(v) ? Array.from(v, conv) : conv(v));
  // §5.10.3 "process a keyframe-like object".
  function keyframeLike(input, lists) {
    if (input !== undefined && input !== null && !isObject(input)) throw new TypeError('Keyframes must be objects.');
    const o = input == null ? {} : input;
    const out = {};
    let v = o.composite;
    out.composite = v === undefined ? (lists ? [] : 'auto') : lists ? oneOrList(v, compositeValue) : compositeValue(v);
    v = o.easing;
    out.easing = v === undefined ? (lists ? [] : 'linear') : lists ? oneOrList(v, String) : String(v);
    v = o.offset;
    out.offset = v === undefined ? (lists ? [] : null) : lists ? oneOrList(v, offsetValue) : offsetValue(v);
    out.props = [];
    for (const k of Object.keys(o).filter(animatable).sort()) {
      const raw = o[k];
      out.props.push([k, lists ? (iterable(raw) ? Array.from(raw, String) : [String(raw)]) : String(raw)]);
    }
    return out;
  }
  function computeOffsets(frames) {
    for (const f of frames) f.computed = f.offset;
    const n = frames.length;
    if (!n) return;
    if (n > 1 && frames[0].computed === null) frames[0].computed = 0;
    if (frames[n - 1].computed === null) frames[n - 1].computed = 1;
    let a = 0;
    for (let i = 1; i < n; i++) {
      if (frames[i].computed === null) continue;
      for (let k = a + 1; k < i; k++) {
        frames[k].computed = frames[a].computed + (frames[i].computed - frames[a].computed) * (k - a) / (i - a);
      }
      a = i;
    }
  }
  const asList = (v) => (Array.isArray(v) ? v : [v]);
  function processKeyframes(object) {
    if (object === undefined || object === null) return [];
    if (!isObject(object)) throw new TypeError('Keyframes must be an object.');
    let frames = [];
    let unused = [];
    const method = object[Symbol.iterator];
    if (method !== undefined && method !== null) {
      if (typeof method !== 'function') throw new TypeError('Keyframes @@iterator is not callable.');
      for (const item of { [Symbol.iterator]: () => method.call(object) }) {
        const k = keyframeLike(item, false);
        frames.push({ offset: k.offset, easing: k.easing, composite: k.composite, props: k.props });
      }
    } else {
      const pk = keyframeLike(object, true);
      const list = [];
      for (const [name, values] of pk.props) {
        values.forEach((v, i) => list.push({
          offset: null, computed: values.length === 1 ? 1 : i / (values.length - 1),
          easing: 'linear', composite: 'auto', props: [[name, v]],
        }));
      }
      list.sort((a, b) => a.computed - b.computed);
      for (const f of list) {
        const last = frames[frames.length - 1];
        if (last && last.computed === f.computed) last.props.push(...f.props);
        else frames.push(f);
      }
      asList(pk.offset).forEach((o, i) => { if (i < frames.length) frames[i].offset = o; });
      let easings = asList(pk.easing);
      if (!easings.length) easings = ['linear'];
      unused = easings.slice(frames.length);
      frames.forEach((f, i) => { f.easing = easings[i % easings.length]; });
      const composites = asList(pk.composite);
      if (composites.length) frames.forEach((f, i) => { f.composite = composites[i % composites.length]; });
    }
    let previous = -Infinity;
    for (const f of frames) {
      if (f.offset === null) continue;
      if (f.offset < 0 || f.offset > 1) throw new TypeError('Keyframe offsets must be in [0, 1].');
      if (f.offset < previous) throw new TypeError('Keyframe offsets must be loosely sorted.');
      previous = f.offset;
    }
    for (const f of frames) {
      // E108-M6: a value with `var()` is known when it is computed.
      f.props = f.props.filter(([k, v]) => /var\(/i.test(v) || native.valid(cssName(k), v));
      f.easing = easingValue(f.easing);
    }
    unused.forEach(easingValue);
    computeOffsets(frames);
    return frames;
  }

  // --- effects ---
  const FX = new WeakMap(); // effect → { target, frames, timing, composite, iterationComposite, anim }
  const fx = (o) => {
    const e = FX.get(o);
    if (!e) throw new TypeError('Illegal invocation');
    if (e.own) native.flush();
    return e;
  };
  const PSEUDO = new RegExp('^(:(before|after|first-line|first-letter)'
    + '|::(before|after|marker|placeholder|first-line|first-letter'
    + '|backdrop|selection|file-selector-button|view-transition'
    + '|(part|highlight|view-transition-[a-z-]+)\\([^()]+\\)))$');
  // E139-M4: `null` or the name of a pseudo-element.
  // shortcut: the render animates `::before`, `::after` and `::marker` only.
  function pseudoValue(v) {
    if (v === null || v === undefined) return null;
    const s = String(v).toLowerCase();
    if (!PSEUDO.test(s)) {
      throw new g.DOMException(`'${v}' is not a supported pseudo-element.`, 'SyntaxError');
    }
    return s[1] === ':' ? s : ':' + s;
  }
  // The computed timing at the effect's local time (its animation's current time).
  function calc(e) {
    const s = e.anim ? A.get(e.anim) : null;
    const local = s ? currentTime(s) : null;
    const c = native.timing(json(resolved(e.timing)), local, !!s && s.rate < 0);
    c.localTime = local;
    return c;
  }
  class AnimationEffect {
    constructor(token) {
      if (token !== TOKEN) throw new TypeError('Illegal constructor');
    }
    getTiming() {
      const t = fx(this).timing;
      return { delay: t.delay, endDelay: t.endDelay, fill: t.fill, iterationStart: t.iterationStart,
        iterations: t.iterations, duration: t.duration, direction: t.direction, easing: t.easing };
    }
    getComputedTiming() {
      const e = fx(this);
      const c = calc(e);
      const t = resolved(e.timing);
      return { delay: t.delay, endDelay: t.endDelay, fill: t.fill, iterationStart: t.iterationStart,
        iterations: t.iterations, duration: t.duration, direction: t.direction, easing: t.easing,
        endTime: c.endTime, activeDuration: c.activeDuration, localTime: c.localTime,
        progress: c.progress, currentIteration: c.currentIteration };
    }
    updateTiming(timing) {
      const e = fx(this);
      e.timing = timingFrom(timing, e.timing);
      // E139-M1: what a script sets, the style does not any more.
      if (e.own && isObject(timing)) {
        for (const k of Object.keys(DEFAULT_TIMING)) if (timing[k] !== undefined) e.own[k] = true;
      }
      changed(e);
    }
  }
  function changed(e) {
    if (!e.anim) return;
    const s = A.get(e.anim);
    live.delete(s.self); // it may have another target
    updateFinished(s, false, false);
    touch(s);
  }
  function checkTarget(t) {
    if (t === undefined || t === null) return null;
    // Or one of a frame.
    const element = t instanceof Element || isObject(t) && t.nodeType === 1 && t.ownerDocument;
    if (!element) throw new TypeError("The target is not of type 'Element'.");
    return t;
  }
  class KeyframeEffect extends AnimationEffect {
    constructor(target, keyframes, options) {
      super(TOKEN);
      let e;
      if (arguments.length === 1) { // KeyframeEffect(source)
        const src = FX.get(target);
        if (!src || !(target instanceof KeyframeEffect)) throw new TypeError("Failed to construct 'KeyframeEffect': parameter 1 is not of type 'KeyframeEffect'.");
        e = Object.assign({}, src, { anim: null, own: null, timing: Object.assign({}, src.timing),
          frames: src.frames.map((f) => Object.assign({}, f, { props: f.props.slice() })) });
      } else {
        target = checkTarget(target);
        e = { target, pseudo: null, timing: DEFAULT_TIMING, composite: 'replace',
          iterationComposite: 'replace', anim: null, own: null };
        if (typeof options === 'number') e.timing = timingFrom({ duration: options });
        else if (options !== undefined && options !== null) {
          e.timing = timingFrom(options);
          if (options.composite !== undefined) e.composite = enumValue(options.composite, COMPOSITES, 'composite');
          if (options.iterationComposite !== undefined) e.iterationComposite = enumValue(options.iterationComposite, COMPOSITES, 'iterationComposite');
          e.pseudo = pseudoValue(options.pseudoElement);
        }
        e.frames = processKeyframes(keyframes);
      }
      FX.set(this, e);
    }
    get target() { return fx(this).target; }
    set target(v) {
      const e = fx(this);
      e.target = checkTarget(v);
      changed(e);
    }
    get pseudoElement() { return fx(this).pseudo; }
    set pseudoElement(v) {
      const e = fx(this);
      e.pseudo = pseudoValue(v);
      changed(e);
    }
    get composite() { return fx(this).composite; }
    set composite(v) {
      const e = fx(this);
      e.composite = enumValue(v, COMPOSITES, 'composite');
      if (e.own) e.own.composite = true;
      changed(e);
    }
    get iterationComposite() { return fx(this).iterationComposite; }
    set iterationComposite(v) {
      const e = fx(this);
      e.iterationComposite = enumValue(v, COMPOSITES, 'iterationComposite');
      changed(e);
    }
    getKeyframes() {
      const e = fx(this);
      return (e.own ? withEnds(e) : e.frames).map((f) => {
        const o = { offset: f.offset, computedOffset: f.computed, easing: f.easing, composite: f.composite };
        for (const [k, v] of f.props) o[k] = specified(cssName(k), v);
        return o;
      });
    }
    setKeyframes(keyframes) {
      const e = fx(this);
      e.frames = processKeyframes(keyframes);
      if (e.own) e.own.frames = true;
      changed(e);
    }
  }
  defineProperty(KeyframeEffect, 'length', { value: 1 });

  // E139-M4: a value as a declaration gives it back.
  let scratch = null;
  function specified(name, v) {
    if (/var\(/i.test(v)) return v;
    if (!scratch) scratch = mainDoc.createElement('div').style;
    scratch.cssText = '';
    scratch.setProperty(name, v);
    return scratch.getPropertyValue(name) || v;
  }

  // --- animations ---
  const A = new WeakMap(); // animation → its state
  const live = new Set(); // animations that may be current, for getAnimations()
  let lastId = 0;
  const st = (o) => {
    const s = A.get(o);
    if (!s) throw new TypeError('Illegal invocation');
    if (s.css) native.flush(); // E139-M1: the style may have changed it
    return s;
  };
  function currentTime(s) {
    if (s.hold !== null) return s.hold;
    const t = tlTime(s.timeline);
    return t === null || s.start === null ? null : (t - s.start) * s.rate + 0; // no -0
  }
  const effectiveRate = (s) => (s.pendingRate !== null ? s.pendingRate : s.rate);
  function effectEnd(s) {
    if (!s.effect) return 0;
    const t = resolved(FX.get(s.effect).timing);
    const active = t.duration === 0 || t.iterations === 0 ? 0 : t.duration * t.iterations;
    return Math.max(t.delay + active + t.endDelay, 0);
  }
  function applyPendingRate(s) {
    if (s.pendingRate !== null) {
      s.rate = s.pendingRate;
      s.pendingRate = null;
    }
  }
  function playState(s) {
    const ct = currentTime(s);
    if (ct === null && s.start === null && !s.play && !s.pause) return 'idle';
    if (s.pause || (s.start === null && !s.play)) return 'paused';
    const rate = effectiveRate(s);
    if (ct !== null && ((rate > 0 && ct >= effectEnd(s)) || (rate < 0 && ct <= 0))) return 'finished';
    return 'running';
  }
  const resolveReady = (s) => {
    if (!s.ready.done) {
      s.ready.done = true;
      s.ready.res(s.self);
    }
  };
  // The pending play / pause task runs when the animation is "ready": the
  // next task at this timeline time.
  function schedule(s) {
    if (s.task) clearT(s.task);
    s.task = 0;
    if ((s.play || s.pause) && tlTime(s.timeline) !== null) {
      s.task = setT(() => { s.task = 0; runPending(s); }, 0);
    }
  }
  function runPending(s) {
    const ready = tlTime(s.timeline);
    if (ready === null) return;
    if (s.play) {
      s.play = false;
      if (s.hold !== null) {
        applyPendingRate(s);
        s.start = s.rate === 0 ? ready : ready - s.hold / s.rate;
        if (s.rate !== 0) s.hold = null;
      } else if (s.start !== null && s.pendingRate !== null) {
        const match = (ready - s.start) * s.rate;
        applyPendingRate(s);
        if (s.rate === 0) s.hold = match;
        s.start = s.rate === 0 ? ready : ready - match / s.rate;
      }
    } else if (s.pause) {
      s.pause = false;
      if (s.start !== null && s.hold === null) s.hold = (ready - s.start) * s.rate;
      applyPendingRate(s);
      s.start = null;
    } else return;
    resolveReady(s);
    updateFinished(s, false, false);
    touch(s);
  }
  function play(s, autoRewind) {
    const abortedPause = s.pause;
    let hasPendingReady = false;
    let seek = null;
    const ct = currentTime(s);
    const rate = effectiveRate(s);
    if (autoRewind) {
      const end = effectEnd(s);
      if (rate >= 0 && (ct === null || ct < 0 || ct >= end)) seek = 0;
      else if (rate < 0 && (ct === null || ct <= 0 || ct > end)) {
        if (end === Infinity) throw invalidState('Cannot play a reversed animation with an infinite end.');
        seek = end;
      }
    }
    if (seek === null && s.start === null && ct === null) seek = 0;
    if (seek !== null) s.hold = seek;
    if (s.hold !== null) s.start = null;
    if (s.play || s.pause) {
      s.play = s.pause = false;
      hasPendingReady = true;
    }
    if (s.hold === null && seek === null && !abortedPause && s.pendingRate === null) return;
    if (!hasPendingReady) s.ready = deferred();
    s.play = true;
    schedule(s);
    updateFinished(s, false, false);
  }
  function pause(s) {
    if (s.pause || playState(s) === 'paused') return;
    if (currentTime(s) === null) {
      if (s.rate >= 0) s.hold = 0;
      else {
        const end = effectEnd(s);
        if (end === Infinity) throw invalidState('Cannot pause a reversed animation with an infinite end.');
        s.hold = end;
      }
    }
    if (s.play) s.play = false;
    else s.ready = deferred();
    s.pause = true;
    schedule(s);
    updateFinished(s, false, false);
  }
  function silentlySetCurrent(s, seek) {
    if (seek === null) {
      if (currentTime(s) !== null) throw new TypeError('currentTime may not be set to null.');
      return;
    }
    const t = tlTime(s.timeline);
    if (s.hold !== null || s.start === null || t === null || s.rate === 0) s.hold = seek;
    else s.start = t - seek / s.rate;
    if (t === null) s.start = null;
    s.prevCurrent = null;
  }
  function setCurrentTime(s, seek) {
    silentlySetCurrent(s, seek);
    if (s.pause) {
      s.hold = seek;
      applyPendingRate(s);
      s.start = null;
      s.pause = false;
      schedule(s);
      resolveReady(s);
    }
    updateFinished(s, true, false);
  }
  function setStartTime(s, v) {
    const t = tlTime(s.timeline);
    if (t === null && v !== null) s.hold = null;
    const previous = currentTime(s);
    applyPendingRate(s);
    s.start = v;
    if (v !== null) {
      if (s.rate !== 0) s.hold = null;
    } else s.hold = previous;
    if (s.play || s.pause) {
      s.play = s.pause = false;
      schedule(s);
      resolveReady(s);
    }
    updateFinished(s, true, false);
  }
  function finish(s) {
    const rate = effectiveRate(s);
    const end = effectEnd(s);
    if (rate === 0 || (rate > 0 && end === Infinity)) throw invalidState('Cannot finish an animation with a zero rate or an infinite end.');
    applyPendingRate(s);
    const limit = s.rate > 0 ? end : 0;
    silentlySetCurrent(s, limit);
    const t = tlTime(s.timeline);
    if (s.start === null && t !== null) s.start = t - limit / s.rate;
    if (s.pause && s.start !== null) {
      s.hold = null;
      s.pause = false;
      resolveReady(s);
    }
    if (s.play && s.start !== null) {
      s.play = false;
      resolveReady(s);
    }
    schedule(s);
    updateFinished(s, true, true);
  }
  function resetPending(s) {
    if (!s.play && !s.pause) return;
    s.play = s.pause = false;
    schedule(s);
    applyPendingRate(s);
    reject(s.ready);
    s.ready = settled(s.self);
  }
  function cancel(s) {
    if (s.css) s.css.cancelled = activeTime(s);
    if (playState(s) !== 'idle') {
      resetPending(s);
      reject(s.finished);
      s.finished = deferred();
      fire(s, 'cancel', null);
    }
    s.hold = null;
    s.start = null;
    arm(s); // E139-M1: no end to wait for
    if (s.css) eventsOf(s, events); // it may play again before they are sent
  }
  function fire(s, type, current) {
    const ev = new g.AnimationPlaybackEvent(type, { currentTime: current, timelineTime: tlTime(s.timeline) });
    // Queued like the spec's pending animation events: a later task.
    setT(() => {
      ev.__sf_trusted = true;
      dispatch.call(s.self, ev);
    }, 0);
  }
  function notifyFinish(s, sync) {
    if (playState(s) !== 'finished') return;
    s.finished.done = true;
    s.finished.res(s.self);
    fire(s, 'finish', currentTime(s));
    // Finishing as time passes is the frame's update; `finish()` waits for it.
    if (sync) queueRemoval(s);
    else {
      queueRemoval(s);
      removeReplaced();
    }
  }
  let removalQueued = false;
  const finishedOn = new Set(); // the targets to look at
  function queueRemoval(s) {
    if (s.effect) finishedOn.add(FX.get(s.effect).target);
    if (removalQueued) return;
    removalQueued = true;
    setT(() => { removalQueued = false; removeReplaced(); }, 0);
  }
  // E111-M4: §5.5 "remove replaced animations": a finished script
  // animation each of whose properties a later finished one on the same
  // target animates too is removed (no longer applied; a `remove` event).
  // Run when an animation finishes, and a task after any change to one.
  function longhandsOf(e, el) {
    const names = e.frames.flatMap((f) => f.props.map(([k]) => native.longhands(cssName(k), el)));
    return new Set(names.flatMap((n) => n.split(' ')));
  }
  function removeReplaced() {
    const done = Array.from(live).map((a) => A.get(a))
      .filter((s) => s.effect && finishedOn.has(FX.get(s.effect).target))
      .filter((s) => !(s.css && s.css.t) && s.timeline && FX.get(s.effect).target
        && playState(s) === 'finished'
        && calc(FX.get(s.effect)).activeTime !== null) // still in effect: filling
      .sort((a, b) => b.id - a.id); // the top of the composite order first
    const covered = new Map(); // target → pseudo → the properties animations above animate
    const removed = [];
    finishedOn.clear();
    for (const s of done) {
      const e = FX.get(s.effect);
      const props = longhandsOf(e, e.target);
      const at = covered.get(e.target) || {};
      const above = at[e.pseudo] || new Set();
      if (s.replaceState === 'active' && props.size && [...props].every((p) => above.has(p))) {
        s.replaceState = 'removed';
        touch(s);
        removed.unshift([s, currentTime(s)]);
      }
      for (const p of props) above.add(p);
      at[e.pseudo] = above;
      covered.set(e.target, at);
    }
    // After the frame's finish events.
    for (const [s, ct] of removed) setT(() => fire(s, 'remove', ct), 0);
  }
  // §4.4.15 "update an animation's finished state".
  function updateFinished(s, didSeek, syncNotify) {
    const t = tlTime(s.timeline);
    const unconstrained = didSeek ? currentTime(s) : t === null || s.start === null ? null : (t - s.start) * s.rate;
    if (unconstrained !== null && s.start !== null && !s.play && !s.pause) {
      const end = effectEnd(s);
      if (s.rate > 0 && unconstrained >= end) {
        s.hold = didSeek ? unconstrained : s.prevCurrent === null ? end : Math.max(s.prevCurrent, end);
      } else if (s.rate < 0 && unconstrained <= 0) {
        s.hold = didSeek ? unconstrained : s.prevCurrent === null ? 0 : Math.min(s.prevCurrent, 0);
      } else if (s.rate !== 0 && t !== null) {
        if (didSeek && s.hold !== null) s.start = t - s.hold / s.rate;
        s.hold = null;
      }
    }
    s.prevCurrent = currentTime(s);
    const finished = playState(s) === 'finished';
    if (finished && !s.finished.done) {
      if (syncNotify) {
        s.finishQueued = false;
        notifyFinish(s, true);
      } else if (!s.finishQueued) {
        s.finishQueued = true;
        later(() => {
          if (s.finishQueued) {
            s.finishQueued = false;
            notifyFinish(s);
          }
        });
      }
    }
    if (!finished && s.finished.done) s.finished = deferred();
    arm(s);
  }
  // A timer at the moment a running animation reaches its end, so it
  // finishes (promise, event) as the timeline gets there.
  function arm(s) {
    if (s.timer) clearT(s.timer);
    s.timer = 0;
    if (playState(s) !== 'running' || s.hold !== null || s.start === null || s.rate === 0) return;
    const ct = currentTime(s);
    const end = s.rate > 0 ? (effectEnd(s) - ct) / s.rate : ct / -s.rate;
    const ms = s.css ? Math.min(end, boundary(s, ct)) : end;
    if (ms >= 0 && ms !== Infinity) {
      s.timer = setT(() => {
        s.timer = 0;
        updateFinished(s, false, false);
        if (s.css) sendEvents();
      }, Math.ceil(ms));
    }
  }
  // Tell the render what this animation now does (natural finishing is not
  // a change: the render derives it from the start time).
  function touch(s) {
    if (s.css && !watched.has(s)) watched.add(s);
    if (s.css && !eventsTask) eventsTask = setT(() => { eventsTask = 0; sendEvents(); }, 0);
    const e = s.effect ? FX.get(s.effect) : null;
    if (!e || !e.target || playState(s) === 'idle' || s.replaceState === 'removed') {
      live.delete(s.self);
      native.sync(s.id, null, null, null);
      return;
    }
    live.add(s.self);
    if (playState(s) === 'finished') queueRemoval(s); // E111-M4
    native.sync(s.id, e.target, e.pseudo, stateOf(s, e));
  }
  function stateOf(s, e) {
    const tl = s.timeline ? TL.get(s.timeline) : null;
    const start = s.start !== null && tl && tl.active ? s.start + tl.origin : null;
    const { level, order } = place(s);
    return json({
      start, hold: s.hold, rate: s.rate, timing: resolved(e.timing), level, order,
      composite: e.composite, accumulate: e.iterationComposite === 'accumulate',
      frames: e.frames.map((f) => [f.computed, f.easing,
        f.composite === 'auto' ? null : f.composite, f.props.map(([k, v]) => [cssName(k), v])]),
    });
  }
  function setEffect(s, effect) {
    if (effect === s.effect) return;
    if (effect) {
      const e = FX.get(effect);
      if (e.anim && e.anim !== s.self) {
        const other = A.get(e.anim);
        setEffect(other, null);
        touch(other);
      }
      e.anim = s.self;
    }
    if (s.effect) FX.get(s.effect).anim = null;
    s.effect = effect;
    updateFinished(s, false, false);
  }
  function setTimeline(s, timeline) {
    if (timeline === s.timeline) return;
    if (s.css) s.css.cancelled = activeTime(s);
    s.timeline = timeline;
    if (s.start !== null) s.hold = null;
    schedule(s);
    updateFinished(s, false, false);
  }
  const timeValue = (v) => (v === null ? null : Number(v));

  class Animation extends EventTarget {
    constructor(effect, timeline) {
      super();
      if (effect !== undefined && effect !== null && !FX.has(effect)) throw new TypeError("Failed to construct 'Animation': parameter 1 is not of type 'AnimationEffect'.");
      if (timeline !== undefined && timeline !== null && !TL.has(timeline)) throw new TypeError("Failed to construct 'Animation': parameter 2 is not of type 'AnimationTimeline'.");
      const s = { self: this, id: ++lastId, name: '', effect: null, timeline: timeline === undefined ? docTimeline : timeline,
        start: null, hold: null, rate: 1, pendingRate: null, play: false, pause: false, task: 0, timer: 0,
        prevCurrent: null, ready: settled(this), finished: deferred(), finishQueued: false,
        replaceState: 'active', handlers: {}, css: null };
      A.set(this, s);
      setEffect(s, effect === undefined ? null : effect);
    }
    get id() { return st(this).name; }
    set id(v) { st(this).name = String(v); }
    get effect() { return st(this).effect; }
    set effect(v) {
      const s = st(this);
      if (v === undefined) v = null;
      if (v !== null && !FX.has(v)) throw new TypeError("The effect is not of type 'AnimationEffect'.");
      setEffect(s, v);
      touch(s);
    }
    get timeline() { return st(this).timeline; }
    set timeline(v) {
      const s = st(this);
      if (v !== null && !TL.has(v)) throw new TypeError("The timeline is not of type 'AnimationTimeline'.");
      setTimeline(s, v);
      touch(s);
    }
    get startTime() { return st(this).start; }
    set startTime(v) {
      const s = st(this);
      const paused = playState(s) === 'paused';
      setStartTime(s, timeValue(v));
      byScript(s, paused);
      touch(s);
    }
    get currentTime() { return currentTime(st(this)); }
    set currentTime(v) {
      const s = st(this);
      setCurrentTime(s, timeValue(v));
      touch(s);
    }
    get playbackRate() { return st(this).rate; }
    set playbackRate(v) {
      const s = st(this);
      s.pendingRate = null;
      const previous = currentTime(s);
      s.rate = Number(v);
      if (previous !== null) setCurrentTime(s, previous);
      touch(s);
    }
    get playState() { return playState(st(this)); }
    get overallProgress() {
      const s = st(this);
      const ct = currentTime(s);
      if (!s.effect || ct === null) return null;
      const end = effectEnd(s);
      if (end === 0) return ct < 0 ? 0 : 1;
      return end === Infinity ? 0 : Math.min(Math.max(ct / end, 0), 1);
    }
    get replaceState() { return st(this).replaceState; }
    get pending() { const s = st(this); return s.play || s.pause; }
    get ready() { return st(this).ready.p; }
    get finished() { return st(this).finished.p; }
    play() { const s = st(this); play(s, true); byScript(s); touch(s); }
    pause() { const s = st(this); pause(s); byScript(s); touch(s); }
    finish() {
      const s = st(this);
      const paused = playState(s) === 'paused';
      finish(s);
      byScript(s, paused);
      touch(s);
    }
    cancel() { const s = st(this); cancel(s); touch(s); }
    reverse() {
      const s = st(this);
      if (tlTime(s.timeline) === null) throw invalidState('Cannot reverse an animation with no active timeline.');
      const original = s.pendingRate;
      const paused = playState(s) === 'paused';
      s.pendingRate = 0 - effectiveRate(s);
      try {
        play(s, true);
      } catch (e) {
        s.pendingRate = original;
        throw e;
      }
      byScript(s, paused);
      touch(s);
    }
    updatePlaybackRate(rate) {
      const s = st(this);
      const previous = playState(s);
      s.pendingRate = Number(rate);
      if (!s.play && !s.pause) {
        if (previous === 'idle' || previous === 'paused' || currentTime(s) === null) applyPendingRate(s);
        else if (previous === 'finished') {
          const t = tlTime(s.timeline);
          const unconstrained = t === null || s.start === null ? null : (t - s.start) * s.rate;
          s.start = s.pendingRate === 0 ? t : t - unconstrained / s.pendingRate;
          applyPendingRate(s);
          updateFinished(s, false, false);
        } else play(s, false);
      }
      touch(s);
    }
    persist() {
      const s = st(this);
      s.replaceState = 'persisted';
      touch(s); // E111-M4: a removed one is applied (and listed) again
    }
    commitStyles() {
      const s = st(this);
      const e = s.effect ? FX.get(s.effect) : null;
      const style = e && e.target && e.target.style;
      if (!style || e.pseudo) {
        throw new g.DOMException('No element with a style.', 'NoModificationAllowedError');
      }
      const props = longhandsOf(e);
      native.flush();
      // The end of the active interval belongs to it here (§5.4.5).
      const c = calc(e);
      const active = c.localTime === null ? null : c.localTime - e.timing.delay;
      const inside = active !== null && active >= 0 && active <= c.activeDuration;
      const both = Object.assign({}, e, { timing: Object.assign({}, e.timing, { fill: 'both' }) });
      const state = stateOf(s, inside ? both : e);
      const values = native.commit(s.id, e.target, null, state, [...props].join(' '));
      if (values === null) throw invalidState('The target element is not rendered.');
      if (c.progress === null && !inside) return;
      [...props].forEach((k, i) => {
        if (style.getPropertyValue(k) !== values[i]) style.setProperty(k, values[i]);
      });
    }
  }
  defineProperty(Animation, 'length', { value: 0 });
  for (const type of ['finish', 'cancel', 'remove']) {
    defineProperty(Animation.prototype, 'on' + type, {
      // The dispatcher calls `on<type>` itself.
      get() { return st(this).handlers[type] || null; },
      set(f) { st(this).handlers[type] = typeof f === 'function' ? f : null; },
      enumerable: true, configurable: true,
    });
  }

  // --- E139-M1: CSS animations (CSS Animations 2 §2) ---
  // `s.css` of such an animation: `t` the target it belongs to (null once the
  // style drops it), `play`: a script plays or pauses it, `prop` of a transition.
  const targets = new WeakMap(); // element → Map(pseudo → target)
  const styled = new Set(); // the targets with animations or transitions
  // `paused`: whether it was, where only a change of that counts.
  const byScript = (s, paused) => {
    if (s.css && paused !== (playState(s) === 'paused')) s.css.play = true;
  };
  function targetOf(el, pseudo) {
    let m = targets.get(el);
    if (!m) targets.set(el, (m = new Map()));
    let t = m.get(pseudo);
    if (!t) m.set(pseudo, (t = { el, pseudo, anims: [], trans: new Map() }));
    return t;
  }
  class CSSAnimation extends Animation {
    constructor(token, effect, css) {
      if (token !== TOKEN) throw new TypeError('Illegal constructor');
      super(effect);
      A.get(this).css = css;
      FX.get(effect).own = {};
    }
    get animationName() { return st(this).css.name; }
  }
  class CSSTransition extends Animation {
    constructor(token, effect, css) {
      if (token !== TOKEN) throw new TypeError('Illegal constructor');
      super(effect);
      A.get(this).css = css;
      FX.get(effect).own = {};
    }
    get transitionProperty() { return st(this).css.prop; }
  }
  const jsName = (k) => (k === 'float' ? 'cssFloat' : k === 'offset' ? 'cssOffset'
    : k.startsWith('--') ? k : k.replace(/-([a-z])/g, (_, c) => c.toUpperCase()));
  // An effect on `t`, its keyframes as the native gives them.
  function cssEffect(t, timing, composite, frames) {
    const effect = new KeyframeEffect(t.el, null, timing);
    Object.assign(FX.get(effect), { pseudo: t.pseudo, composite, frames: cssFrames(frames) });
    return effect;
  }
  const cssFrames = (rows) => rows.map(([offset, easing, composite, props]) => ({
    offset, computed: offset, easing, composite: composite || 'auto',
    props: props.map(([k, v]) => [jsName(k), v]),
  }));
  // The keyframes of a CSS animation as `getKeyframes` lists them: those with
  // properties, and at both ends what is missing as the style has it.
  function withEnds(e) {
    const frames = e.frames.filter((f) => f.props.length);
    if (e.own.frames) return e.frames;
    const all = new Set(frames.flatMap((f) => f.props.map(([k]) => k)));
    for (const at of [0, 1]) {
      const here = frames.filter((f) => f.computed === at);
      const missing = [...all].filter((k) => !here.some((f) => f.props.some(([p]) => p === k)));
      if (!missing.length) continue;
      const easing = e.frames.find((f) => f.computed === at);
      const props = missing.map((k) => [k, native.base(e.target, e.pseudo, cssName(k))]);
      const auto = here.find((f) => f.composite === 'auto' && f.easing === e.easing);
      if (auto) {
        frames[frames.indexOf(auto)] = Object.assign({}, auto, { props: auto.props.concat(props) });
      } else {
        const f = { offset: at, computed: at, composite: 'replace', props,
          easing: here.length || !easing ? e.easing : easing.easing };
        if (at) frames.push(f); else frames.unshift(f);
      }
    }
    return frames;
  }
  // `t` now has the animations `list` (rows of `styleChange`).
  function updateAnimations(t, list) {
    const old = t.anims.slice();
    const next = [];
    for (let i = list.length - 1; i >= 0; i--) {
      const [name, duration, delay, iterations, direction, fill, easing, ...more] = list[i];
      const [composite, paused] = more;
      const rule = native.keyframes(name, easing);
      if (rule === null) continue;
      const timing = { duration, delay, iterations, direction, fill, easing: 'linear' };
      let k = old.length - 1;
      while (k >= 0 && A.get(old[k]).css.name !== name) k--;
      let a;
      if (k < 0) {
        const effect = cssEffect(t, timing, composite, JSON.parse(rule));
        const css = { t, home: t, name, order: i, paused, rule, play: false };
        a = new CSSAnimation(TOKEN, effect, css);
        const s = A.get(a);
        FX.get(s.effect).easing = easing;
        play(s, true);
        if (paused) pause(s);
        touch(s);
      } else {
        a = old.splice(k, 1)[0];
        const s = A.get(a);
        s.css.order = i;
        const e = s.effect && FX.get(s.effect);
        if (e && e.own) {
          for (const p of Object.keys(timing)) {
            if (!e.own[p]) e.timing = Object.assign({}, e.timing, { [p]: timing[p] });
          }
          if (!e.own.composite) e.composite = composite;
          if (!e.own.frames && rule !== s.css.rule) e.frames = cssFrames(JSON.parse(rule));
          e.easing = easing;
        }
        s.css.rule = rule;
        if (paused !== s.css.paused) {
          s.css.paused = paused;
          if (!s.css.play && playState(s) !== 'idle') {
            if (paused) pause(s);
            else if (playState(s) === 'paused') play(s, false);
          }
        }
        updateFinished(s, false, false);
        touch(s);
      }
      next.unshift(a);
    }
    for (const a of old) drop(A.get(a));
    t.anims = next;
  }
  // The style does not ask for it any more.
  function drop(s) {
    cancel(s);
    s.css.t = null;
    touch(s);
  }
  // --- E139-M2: CSS transitions (CSS Transitions 1 §3, 2 §2.1) ---
  function startTransition(t, prop, from, to, duration, delay, easing, start, factor) {
    const frames = [[0, 'linear', null, [[prop, from]]], [1, 'linear', null, [[prop, to]]]];
    const timing = { duration: Math.max(duration, 0), delay, easing, fill: 'backwards' };
    const css = { t, home: t, prop, from, to, start, factor, order: ++lastTransition,
      when: generation, play: false };
    const a = new CSSTransition(TOKEN, cssEffect(t, timing, 'replace', frames), css);
    const s = A.get(a);
    t.trans.set(prop, a);
    play(s, true);
    touch(s);
  }
  let lastTransition = 0;
  let generation = 0; // of the style change
  // Where the running transitions of `t` are after a style change. Returns
  // the properties that had one.
  function updateTransitions(t) {
    const had = new Set(t.trans.keys());
    const other = [];
    for (const [prop, a] of t.trans) {
      const now = native.transition(t.el, t.pseudo, prop);
      if (now === undefined || now && now[0] === A.get(a).css.to) continue;
      other.push([prop, a, now, now && native.current(t.el, t.pseudo, prop, now[0])]);
    }
    for (const [prop, a, now, current] of other) {
      const s = A.get(a);
      const progress = s.effect ? calc(FX.get(s.effect)).progress : null;
      t.trans.delete(prop);
      drop(s);
      if (!now) continue;
      const [to, duration, delay, easing, discrete] = now;
      const at = progress === null ? 1 : progress;
      if (Math.max(duration, 0) + delay <= 0 || !current || current[0] === to) continue;
      if (!current[1] && !discrete) continue;
      if (s.css.start === to) {
        const f = Math.min(Math.max(Math.abs(at * s.css.factor + 1 - s.css.factor), 0), 1);
        const wait = delay < 0 ? delay * f : delay;
        startTransition(t, prop, current[0], to, duration * f, wait, easing, s.css.to, f);
      } else startTransition(t, prop, current[0], to, duration, delay, easing, current[0], 1);
    }
    return had;
  }
  native.hook(() => {
    const [anims, changed] = native.styleChange();
    generation++;
    for (const [el, pseudo, list] of anims) {
      const t = targetOf(el, pseudo);
      updateAnimations(t, list);
      styled.add(t);
    }
    const had = new Map();
    for (const t of styled) {
      if (t.trans.size) had.set(t, updateTransitions(t));
      if (!t.trans.size && !t.anims.length) styled.delete(t);
    }
    for (const [el, pseudo, prop, from, to, duration, delay, easing, startable] of changed) {
      const t = targetOf(el, pseudo);
      if (!startable || had.has(t) && had.get(t).has(prop)) continue;
      // An animation of the property hides its change.
      const hidden = [...live].some((a) => {
        const e = FX.get(A.get(a).effect);
        return e.target === el && e.pseudo === pseudo && calc(e).progress !== null
          && e.frames.some((f) => f.props.some(([k]) => cssName(k) === prop));
      });
      if (hidden) continue;
      startTransition(t, prop, from, to, duration, delay, easing, from, 1);
      styled.add(t);
    }
  });
  // The composite order (§5.4.2): transitions, CSS animations, scripts'.
  function place(s, once) {
    if (!s.css || !s.css.t && !once) return { level: 2, order: 0 };
    return { level: s.css.prop ? 0 : 1, order: s.css.order };
  }
  const SIDES = [null, '::marker', '::before', '::after'];
  // `once`: as they were while the style asked for them.
  function compare(a, b, once) {
    const [p, q] = [place(a, once), place(b, once)];
    if (p.level !== q.level) return p.level - q.level;
    if (p.level === 2) return a.id - b.id;
    const [s, t] = [a.css.home, b.css.home];
    if (p.level === 0 && a.css.when !== b.css.when) return a.css.when - b.css.when;
    if (s.el !== t.el) return s.el.compareDocumentPosition(t.el) & 4 ? -1 : 1;
    if (s.pseudo !== t.pseudo) return SIDES.indexOf(s.pseudo) - SIDES.indexOf(t.pseudo);
    if (p.level) return p.order - q.order;
    return a.css.prop < b.css.prop ? -1 : a.css.prop > b.css.prop ? 1 : 0;
  }

  // --- their events (CSS Animations 2 §4.2, CSS Transitions 2 §6) ---
  // The active time, also where the effect does not fill.
  function activeTime(s) {
    const e = s.effect && FX.get(s.effect);
    if (!e) return 0;
    const local = currentTime(s);
    const timing = Object.assign(resolved(e.timing), { fill: 'both' });
    const t = native.timing(json(timing), local, s.rate < 0);
    return t.activeTime === null ? 0 : t.activeTime;
  }
  // How long until a boundary at which it may send an event.
  function boundary(s, ct) {
    const t = resolved(FX.get(s.effect).timing);
    const at = [Math.max(t.delay, 0)];
    if (t.duration > 0 && !s.css.prop && t.iterations > 1 && native.listens('animationiteration')) {
      const n = (ct - t.delay) / t.duration;
      const next = (s.rate > 0 ? Math.floor(n) + 1 : Math.ceil(n) - 1) * t.duration + t.delay;
      if (next > t.delay) at.push(next);
    }
    at.push(t.delay + t.duration * t.iterations);
    return Math.min(...at.map((x) => (x - ct) / s.rate).filter((x) => x > 0), Infinity);
  }
  const watched = new Set(); // those that may send events
  let eventsTask = 0;
  let events = [];
  function eventsOf(s, out) {
    const css = s.css;
    const e = s.effect && FX.get(s.effect);
    // Without an effect it has ended.
    const c = e ? calc(e) : { phase: 'after' };
    let phase = c.phase;
    if (playState(s) === 'idle' || !s.timeline) phase = 'idle';
    const was = css.phase || 'idle';
    const iteration = e ? c.currentIteration : null;
    const t = e ? resolved(e.timing) : null;
    const active = e ? c.activeDuration : 0;
    const from = e ? Math.max(Math.min(-t.delay, active), 0) : 0;
    const to = e ? Math.max(Math.min(c.endTime - t.delay, active), 0) : css.to || 0;
    css.to = to;
    // The time on the timeline an active time stands for.
    const when = (at) => (s.start === null || !e || s.rate === 0 ? tlTime(s.timeline)
      : s.start + (at + t.delay) / s.rate);
    let last = -Infinity;
    const add = (type, at) => {
      const time = type.endsWith('cancel') ? tlTime(s.timeline) || native.now() : when(at);
      last = Math.max(last, time);
      out.push({ s, type, at, when: last });
    };
    if (css.prop) {
      const known = was !== 'idle';
      if (phase === 'idle') {
        if (known && was !== 'after') add('transitioncancel', css.cancelled || 0);
      } else {
        if (!known) add('transitionrun', from);
        if ((!known || was === 'before') && phase !== 'before') add('transitionstart', from);
        if (phase === 'after' && was !== 'after') add('transitionend', to);
        if (was === 'after' && phase !== 'after') add('transitionstart', to);
        if (phase === 'before' && (was === 'active' || was === 'after')) add('transitionend', from);
      }
    } else if (phase === 'idle') {
      if (was !== 'idle' && was !== 'after') add('animationcancel', css.cancelled || 0);
    } else if (was === 'idle' || was === 'before') {
      if (phase === 'active' || phase === 'after') add('animationstart', from);
      if (phase === 'after') add('animationend', to);
    } else if (was === 'active') {
      if (phase === 'before') add('animationend', from);
      else if (phase === 'after') add('animationend', to);
      else if (iteration !== css.iteration) {
        const n = Math.max(iteration, css.iteration);
        add('animationiteration', t.duration * (n - t.iterationStart));
      }
    } else if (phase === 'active') add('animationstart', to);
    else if (phase === 'before') {
      add('animationstart', to);
      add('animationend', from);
    }
    css.phase = phase;
    css.iteration = iteration;
    // A finished transition is over (§3 "completed").
    if (css.prop && phase === 'after' && css.t && css.t.trans.get(css.prop) === s.self) {
      css.t.trans.delete(css.prop);
      // Nor is it kept for the render, or a page would hold every one it had.
      if (c.progress === null) {
        live.delete(s.self);
        native.sync(s.id, null, null, null);
      }
    }
    if (phase === 'idle' || phase === 'after') watched.delete(s);
  }
  // Queue the events of what changed since the last frame, in order.
  function sendEvents() {
    const out = events;
    events = [];
    for (const s of [...watched]) eventsOf(s, out);
    if (!out.length) return;
    out.sort((a, b) => a.when - b.when || compare(a.s, b.s, true) || a.s.id - b.s.id);
    for (const { s, type, at } of out) {
      const { el, pseudo } = s.css.home;
      const init = { bubbles: true, pseudoElement: pseudo || '', animation: s.self,
        elapsedTime: Number.isFinite(at) ? Math.round(at * 1e3) / 1e6 : 0 };
      const ev = s.css.prop
        ? new g.TransitionEvent(type, Object.assign(init, { propertyName: s.css.prop }))
        : new g.AnimationEvent(type, Object.assign(init, { animationName: s.css.name }));
      setT(() => {
        ev.__sf_trusted = true;
        dispatch.call(el, ev);
      }, 0);
    }
  }
  // Current or in effect (§5.4.3), so `getAnimations()` lists it.
  function relevant(s) {
    const e = s.effect ? FX.get(s.effect) : null;
    if (!e || !e.target || !e.target.isConnected) return false;
    if (playState(s) === 'idle') return false;
    const c = calc(e);
    return c.activeTime !== null || c.phase === 'active'
      || (c.phase === 'before' && s.rate > 0) || (c.phase === 'after' && s.rate < 0);
  }
  function animations(root, subtree, only) {
    native.flush();
    const tree = root.nodeType === 1 ? root.getRootNode() : root;
    const pick = (a) => {
      const s = A.get(a);
      if (!relevant(s)) return false;
      const { target: t, pseudo } = FX.get(s.effect);
      if (only !== undefined && !subtree) return t === root && pseudo === only;
      if (t.getRootNode() !== tree) return false;
      return root === tree || t === root && (!pseudo || subtree) || subtree && root.contains(t);
    };
    return Array.from(live).filter(pick).map((a) => A.get(a)).sort(compare).map((s) => s.self);
  }

  defineProperty(Element.prototype, 'animate', {
    value: function animate(keyframes, options) {
      const effect = new KeyframeEffect(this, keyframes, options);
      let timeline = timelineOf(this.ownerDocument);
      let id = '';
      if (isObject(options)) {
        if (options.id !== undefined) id = String(options.id);
        if (options.timeline !== undefined) timeline = options.timeline;
      }
      const a = new Animation(effect, timeline);
      st(a).name = id;
      a.play();
      return a;
    },
    writable: true, enumerable: true, configurable: true,
  });
  defineProperty(Element.prototype, 'getAnimations', {
    value: function getAnimations(options) {
      const o = isObject(options) ? options : {};
      const pseudo = pseudoValue(o.pseudoElement);
      return animations(this, !!o.subtree, pseudo === null ? undefined : pseudo);
    },
    writable: true, enumerable: true, configurable: true,
  });
  for (const C of [g.Document, g.ShadowRoot]) {
    if (C) defineProperty(C.prototype, 'getAnimations', {
      value: function getAnimations() { return animations(this, true); },
      writable: true, enumerable: true, configurable: true,
    });
  }
  defineProperty(g.Document.prototype, 'timeline', {
    get() { return timelineOf(this); },
    enumerable: true, configurable: true,
  });

  for (const C of [AnimationTimeline, DocumentTimeline, AnimationEffect, KeyframeEffect, Animation, CSSAnimation, CSSTransition]) {
    defineProperty(C.prototype, Symbol.toStringTag, { value: C.name, configurable: true });
    // Members of an interface are enumerable, those of a class are not.
    for (const k of Object.getOwnPropertyNames(C.prototype)) {
      if (k !== 'constructor') defineProperty(C.prototype, k, { enumerable: true });
    }
    expose(C.name, C);
  }
})
