// E100-M4: Web Animations over the natives of `animation.rs`: `now()` (the
// document timeline, ms), `easing(text)` (its serialization or null),
// `valid(property, value)`, `timing(timingJSON, localTime, backwards)` (the
// computed timing), `sync(id, target, stateJSON)` (the state the render
// samples from now on) and `cssAnims()` (the running CSS animations).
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
    return !!(d && d.get && d.set && k !== 'cssText');
  }
  const cssName = (k) => (k === 'cssFloat' ? 'float' : k === 'cssOffset' ? 'offset'
    : k.startsWith('--') ? k : k.replace(/[A-Z]/g, (c) => '-' + c.toLowerCase()));
  function offsetValue(v) {
    if (v === null) return null;
    const n = Number(v);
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
    return e;
  };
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
      changed(e);
    }
  }
  function changed(e) {
    if (!e.anim) return;
    const s = A.get(e.anim);
    updateFinished(s, false, false);
    touch(s);
  }
  function checkTarget(t) {
    if (t === undefined || t === null) return null;
    if (!(t instanceof Element)) throw new TypeError("The target is not of type 'Element'.");
    return t;
  }
  class KeyframeEffect extends AnimationEffect {
    constructor(target, keyframes, options) {
      super(TOKEN);
      let e;
      if (arguments.length === 1) { // KeyframeEffect(source)
        const src = FX.get(target);
        if (!src || !(target instanceof KeyframeEffect)) throw new TypeError("Failed to construct 'KeyframeEffect': parameter 1 is not of type 'KeyframeEffect'.");
        e = Object.assign({}, src, { anim: null, timing: Object.assign({}, src.timing),
          frames: src.frames.map((f) => Object.assign({}, f, { props: f.props.slice() })) });
      } else {
        target = checkTarget(target);
        e = { target, timing: DEFAULT_TIMING, composite: 'replace', iterationComposite: 'replace', anim: null };
        if (typeof options === 'number') e.timing = timingFrom({ duration: options });
        else if (options !== undefined && options !== null) {
          e.timing = timingFrom(options);
          if (options.composite !== undefined) e.composite = enumValue(options.composite, COMPOSITES, 'composite');
          if (options.iterationComposite !== undefined) e.iterationComposite = enumValue(options.iterationComposite, COMPOSITES, 'iterationComposite');
          const pseudo = options.pseudoElement;
          // shortcut: no pseudo-element targets; add them with the cascade's
          // `::before` / `::after` sampling.
          if (pseudo !== undefined && pseudo !== null) throw new g.DOMException(`'${pseudo}' is not a supported pseudo-element.`, 'SyntaxError');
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
    get pseudoElement() { fx(this); return null; }
    set pseudoElement(v) {
      fx(this);
      if (v !== null) throw new g.DOMException(`'${v}' is not a supported pseudo-element.`, 'SyntaxError');
    }
    get composite() { return fx(this).composite; }
    set composite(v) { const e = fx(this); e.composite = enumValue(v, COMPOSITES, 'composite'); }
    get iterationComposite() { return fx(this).iterationComposite; }
    set iterationComposite(v) { const e = fx(this); e.iterationComposite = enumValue(v, COMPOSITES, 'iterationComposite'); }
    getKeyframes() {
      return fx(this).frames.map((f) => {
        const o = { offset: f.offset, computedOffset: f.computed, easing: f.easing, composite: f.composite };
        for (const [k, v] of f.props) o[k] = v;
        return o;
      });
    }
    setKeyframes(keyframes) {
      const e = fx(this);
      e.frames = processKeyframes(keyframes);
      changed(e);
    }
  }
  defineProperty(KeyframeEffect, 'length', { value: 1 });

  // --- animations ---
  const A = new WeakMap(); // animation → its state
  const live = new Set(); // animations that may be current, for getAnimations()
  let lastId = 0;
  const st = (o) => {
    const s = A.get(o);
    if (!s) throw new TypeError('Illegal invocation');
    return s;
  };
  function currentTime(s) {
    if (s.hold !== null) return s.hold;
    const t = tlTime(s.timeline);
    return t === null || s.start === null ? null : (t - s.start) * s.rate + 0; // no -0
  }
  const effectiveRate = (s) => (s.pendingRate !== null ? s.pendingRate : s.rate);
  const effectEnd = (s) => (s.effect ? calc(FX.get(s.effect)).endTime : 0);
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
    if (playState(s) !== 'idle') {
      resetPending(s);
      reject(s.finished);
      s.finished = deferred();
      fire(s, 'cancel', null);
    }
    s.hold = null;
    s.start = null;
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
    if (sync) queueRemoval();
    else removeReplaced();
  }
  let removalQueued = false;
  function queueRemoval() {
    if (removalQueued) return;
    removalQueued = true;
    setT(() => { removalQueued = false; removeReplaced(); }, 0);
  }
  // E111-M4: §5.5 "remove replaced animations": a finished script
  // animation each of whose properties a later finished one on the same
  // target animates too is removed (no longer applied; a `remove` event).
  // Run when an animation finishes, and a task after any change to one.
  // shortcut: properties are compared by name (a shorthand or a logical
  // property does not cover its longhands); expand them when a page needs it.
  function removeReplaced() {
    const done = Array.from(live).map((a) => A.get(a))
      .filter((s) => !s.css && s.timeline && s.effect && FX.get(s.effect).target && playState(s) === 'finished'
        && calc(FX.get(s.effect)).activeTime !== null) // still in effect: filling
      .sort((a, b) => b.id - a.id); // the top of the composite order first
    const covered = new Map(); // target → the properties animations above animate
    for (const s of done) {
      const e = FX.get(s.effect);
      const props = new Set(e.frames.flatMap((f) => f.props.map(([k]) => cssName(k))));
      const above = covered.get(e.target) || new Set();
      if (s.replaceState === 'active' && props.size && [...props].every((p) => above.has(p))) {
        s.replaceState = 'removed';
        touch(s);
        const ct = currentTime(s);
        setT(() => fire(s, 'remove', ct), 0); // after the frame's finish events
      }
      for (const p of props) above.add(p);
      covered.set(e.target, above);
    }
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
    if (s.css || playState(s) !== 'running' || s.hold !== null || s.start === null || s.rate === 0) return;
    const ct = currentTime(s);
    const ms = s.rate > 0 ? (effectEnd(s) - ct) / s.rate : ct / -s.rate;
    if (ms >= 0 && ms !== Infinity) {
      s.timer = setT(() => { s.timer = 0; updateFinished(s, false, false); }, Math.ceil(ms));
    }
  }
  // Tell the render what this animation now does (natural finishing is not
  // a change: the render derives it from the start time).
  function touch(s) {
    if (s.css) return;
    const e = s.effect ? FX.get(s.effect) : null;
    if (!e || !e.target || playState(s) === 'idle' || s.replaceState === 'removed') {
      live.delete(s.self);
      native.sync(s.id, null, null);
      return;
    }
    live.add(s.self);
    queueRemoval(); // E111-M4
    const tl = s.timeline ? TL.get(s.timeline) : null;
    const start = s.start !== null && tl && tl.active ? s.start + tl.origin : null;
    native.sync(s.id, e.target, json({
      start, hold: s.hold, rate: s.rate, timing: resolved(e.timing),
      frames: e.frames.map((f) => [f.computed, f.easing, f.props.map(([k, v]) => [cssName(k), v])]),
    }));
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
        replaceState: 'active', handlers: {}, css: false };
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
      setStartTime(s, timeValue(v));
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
    play() { const s = st(this); play(s, true); touch(s); }
    pause() { const s = st(this); pause(s); touch(s); }
    finish() { const s = st(this); finish(s); touch(s); }
    cancel() { const s = st(this); cancel(s); touch(s); }
    reverse() {
      const s = st(this);
      if (tlTime(s.timeline) === null) throw invalidState('Cannot reverse an animation with no active timeline.');
      const original = s.pendingRate;
      s.pendingRate = 0 - effectiveRate(s);
      try {
        play(s, true);
      } catch (e) {
        s.pendingRate = original;
        throw e;
      }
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
    // shortcut: commits the value of the keyframe at or before the current
    // progress (no interpolation); interpolate once the style crate can
    // serialize an interpolated value.
    commitStyles() {
      const s = st(this);
      const e = s.effect ? FX.get(s.effect) : null;
      if (!e || !e.target) throw new g.DOMException('The animation has no target element.', 'NoModificationAllowedError');
      const p = calc(e).progress;
      if (p === null) return;
      const values = {};
      for (const f of e.frames) {
        for (const [k, v] of f.props) if (f.computed <= p || !(k in values)) values[k] = v;
      }
      for (const k of Object.keys(values)) e.target.style.setProperty(cssName(k), values[k]);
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

  // CSS animations as read-only `CSSAnimation`s, started at the time origin
  // (where the render's `apply_animations` clock starts).
  // shortcut: a snapshot — pausing or seeking it changes nothing on screen;
  // feed its state back to `apply_animations` if a page controls CSS
  // animations from script.
  class CSSAnimation extends Animation {
    constructor(token, effect, name) {
      if (token !== TOKEN) throw new TypeError('Illegal constructor');
      super(effect);
      const s = A.get(this);
      s.css = true;
      s.name = name;
      s.start = 0;
    }
    get animationName() { return st(this).name; }
  }
  class CSSTransition extends Animation {
    constructor() {
      throw new TypeError('Illegal constructor');
    }
    get transitionProperty() { return ''; }
  }
  const cssCache = new WeakMap(); // element → Map(name → CSSAnimation)
  function cssAnimations() {
    const out = [];
    for (const [el, name, duration, delay, iterations, direction, fill, easing] of native.cssAnims()) {
      let m = cssCache.get(el);
      if (!m) cssCache.set(el, (m = new Map()));
      let a = m.get(name);
      if (!a) {
        const effect = new KeyframeEffect(el, null, { duration, delay, iterations, direction, fill, easing });
        a = new CSSAnimation(TOKEN, effect, name);
        m.set(name, a);
      }
      out.push(a);
    }
    return out;
  }
  // Current or in effect (§5.4.3), so `getAnimations()` lists it.
  function relevant(s) {
    const e = s.effect ? FX.get(s.effect) : null;
    if (!e || !e.target || !e.target.isConnected) return false;
    const state = playState(s);
    if (state === 'idle') return false;
    const c = calc(e);
    return c.activeTime !== null || c.phase === 'active' || state !== 'finished'
      || (c.phase === 'before' && s.rate > 0) || (c.phase === 'after' && s.rate < 0);
  }
  function animations(root, subtree) {
    const pick = (a) => {
      const s = A.get(a);
      if (!relevant(s)) return false;
      const t = FX.get(s.effect).target;
      return root.nodeType === 9 ? t.ownerDocument === root : t === root || (subtree && root.contains(t));
    };
    const script = Array.from(live).filter(pick).sort((a, b) => A.get(a).id - A.get(b).id);
    return cssAnimations().filter(pick).concat(script);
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
      return animations(this, isObject(options) && !!options.subtree);
    },
    writable: true, enumerable: true, configurable: true,
  });
  defineProperty(g.Document.prototype, 'getAnimations', {
    value: function getAnimations() { return animations(this, true); },
    writable: true, enumerable: true, configurable: true,
  });
  defineProperty(g.Document.prototype, 'timeline', {
    get() { return timelineOf(this); },
    enumerable: true, configurable: true,
  });

  for (const C of [AnimationTimeline, DocumentTimeline, AnimationEffect, KeyframeEffect, Animation, CSSAnimation, CSSTransition]) {
    defineProperty(C.prototype, Symbol.toStringTag, { value: C.name, configurable: true });
    expose(C.name, C);
  }
})
