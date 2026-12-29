// E105-M3b: the window as scripts see it (CSSOM View): its size, the scroll
// position, `matchMedia`, the geometry of elements, `IntersectionObserver` and
// `ResizeObserver`, over the natives of `view.rs`. Returns the hooks
// `changed(resized, scrolled)`, after the host moved or resized the window, and
// `update()`, the end of a frame.
(function (native) {
  'use strict';
  const g = globalThis;
  const { document, EventTarget, Event, Element, Document, DOMException } = g;
  const defineProperty = Object.defineProperty;
  const dispatch = EventTarget.prototype.dispatchEvent;
  const setTimer = g.setTimeout;
  const getComputedStyle = g.getComputedStyle;
  const hide = (o, k, value) => defineProperty(o, k, { value, writable: true, configurable: true });
  const getter = (o, k, get, set) => defineProperty(o, k, { get, set, enumerable: true, configurable: true });
  const methods = (o, fns) => {
    for (const k of Object.keys(fns)) {
      defineProperty(o, k, { value: fns[k], writable: true, enumerable: true, configurable: true });
    }
  };
  // `innerWidth = 5` makes it a plain property (`[Replaceable]`).
  const replaceable = (k, get) => getter(g, k, get, function (value) {
    defineProperty(g, k, { value, writable: true, enumerable: true, configurable: true });
  });
  const tag = (C) => defineProperty(C.prototype, Symbol.toStringTag, { value: C.name, configurable: true });
  const expose = (C) => {
    tag(C);
    hide(g, C.name, C);
  };
  const fire = (target, ev) => {
    ev.__sf_trusted = true;
    dispatch.call(target, ev);
  };

  // --- The pointers (E105-M4, E177-M1) ---
  const pressed = (id) => {
    const down = native.pressed(+id);
    if (down === undefined) throw new DOMException('No active pointer with the given id is found.', 'NotFoundError');
    return down;
  };
  methods(Element.prototype, {
    setPointerCapture(pointerId) {
      const down = pressed(pointerId);
      if (!this.isConnected) throw new DOMException('The element is not in a document.', 'InvalidStateError');
      if (down) native.capture(+pointerId, this);
    },
    releasePointerCapture(pointerId) {
      pressed(pointerId);
      if (native.capturing(+pointerId) === this) native.capture(+pointerId, null);
    },
    hasPointerCapture(pointerId) { return native.capturing(+pointerId) === this; },
  });

  // --- DOMRect ---
  class DOMRectReadOnly {
    #r;
    constructor(x = 0, y = 0, width = 0, height = 0) {
      this.#r = [+x, +y, +width, +height];
    }
    static fromRect(o = {}) { return new this(o.x, o.y, o.width, o.height); }
    static set(rect, i, v) { rect.#r[i] = +v; }
    get x() { return this.#r[0]; }
    get y() { return this.#r[1]; }
    get width() { return this.#r[2]; }
    get height() { return this.#r[3]; }
    get left() { return Math.min(this.#r[0], this.#r[0] + this.#r[2]); }
    get top() { return Math.min(this.#r[1], this.#r[1] + this.#r[3]); }
    get right() { return Math.max(this.#r[0], this.#r[0] + this.#r[2]); }
    get bottom() { return Math.max(this.#r[1], this.#r[1] + this.#r[3]); }
    toJSON() {
      const { x, y, width, height, top, right, bottom, left } = this;
      return { x, y, width, height, top, right, bottom, left };
    }
  }
  const setRect = DOMRectReadOnly.set;
  delete DOMRectReadOnly.set;
  class DOMRect extends DOMRectReadOnly {}
  ['x', 'y', 'width', 'height'].forEach((k, i) => {
    const { get } = Object.getOwnPropertyDescriptor(DOMRectReadOnly.prototype, k);
    getter(DOMRect.prototype, k, get, function (v) { setRect(this, i, v); });
  });
  for (const k of ['x', 'y', 'width', 'height', 'left', 'top', 'right', 'bottom']) {
    getter(DOMRectReadOnly.prototype, k, Object.getOwnPropertyDescriptor(DOMRectReadOnly.prototype, k).get);
  }
  class DOMRectList {
    item(i) { return this[i] || null; }
    get length() { return Object.keys(this).length; }
  }
  hide(DOMRectList.prototype, Symbol.iterator, Array.prototype[Symbol.iterator]);
  const rectList = (rects) => Object.assign(new DOMRectList(), rects);
  expose(DOMRectReadOnly);
  expose(DOMRect);
  expose(DOMRectList);

  // An element's 'border', 'padding' or 'content' box as it is in the window:
  // [x, y, width, height], or null without a box.
  const box = native.box;
  const boundingRect = (el) => new DOMRect(...(box(el, 'border') || []));

  // --- The window ---
  const size = native.size; // [width, height, device pixel ratio]
  const offset = native.offset; // [x, y]
  const zoom = native.zoom; // E185: [scale, x, y]
  for (const [k, i] of [['innerWidth', 0], ['innerHeight', 1], ['outerWidth', 0], ['outerHeight', 1],
    ['devicePixelRatio', 2]]) {
    replaceable(k, () => size()[i]);
  }
  for (const [k, i] of [['scrollX', 0], ['scrollY', 1], ['pageXOffset', 0], ['pageYOffset', 1]]) {
    replaceable(k, () => offset()[i]);
  }
  for (const k of ['screenX', 'screenY', 'screenLeft', 'screenTop']) replaceable(k, () => 0);

  class Screen {}
  for (const [k, i] of [['width', 0], ['height', 1], ['availWidth', 0], ['availHeight', 1]]) {
    // shortcut: the window fills the screen; tell the two apart when a shell
    // passes the monitor's size.
    getter(Screen.prototype, k, () => size()[i]);
  }
  for (const k of ['colorDepth', 'pixelDepth']) getter(Screen.prototype, k, () => 24);
  expose(Screen);
  const screen = new Screen();
  replaceable('screen', () => screen);

  // `on<type>`: the dispatcher calls what it finds there.
  const handlers = new WeakMap();
  const handler = (proto, type, set = () => {}) => getter(proto, 'on' + type, function () {
    return (handlers.get(this) || {})[type] || null;
  }, function (f) {
    handlers.set(this, { ...handlers.get(this), [type]: typeof f === 'function' ? f : null });
    set(this);
  });

  class VisualViewport extends EventTarget {
    get width() { return size()[0] / zoom()[0]; }
    get height() { return size()[1] / zoom()[0]; }
    get scale() { return zoom()[0]; }
    get offsetLeft() { return zoom()[1]; }
    get offsetTop() { return zoom()[2]; }
    get pageLeft() { return offset()[0] + zoom()[1]; }
    get pageTop() { return offset()[1] + zoom()[2]; }
  }
  for (const t of ['resize', 'scroll', 'scrollend']) handler(VisualViewport.prototype, t);
  expose(VisualViewport);
  const visualViewport = new VisualViewport();
  replaceable('visualViewport', () => visualViewport);

  // --- matchMedia ---
  // Lists somebody listens to, and what they last said.
  const watched = new Map();
  const watch = (list) => {
    if (!watched.has(list)) watched.set(list, list.matches);
  };
  class MediaQueryList extends EventTarget {
    #media;
    constructor(media) {
      super();
      this.#media = media;
    }
    get media() { return this.#media; }
    get matches() { return native.matches(this.#media); }
    addEventListener(type, ...rest) {
      watch(this);
      super.addEventListener(type, ...rest);
    }
    addListener(f) { this.addEventListener('change', f); }
    removeListener(f) { this.removeEventListener('change', f); }
  }
  handler(MediaQueryList.prototype, 'change', watch);
  class MediaQueryListEvent extends Event {
    constructor(type, init = {}) {
      super(type, init);
      getter(this, 'media', () => init.media === undefined ? '' : String(init.media));
      getter(this, 'matches', () => !!init.matches);
    }
  }
  expose(MediaQueryList);
  expose(MediaQueryListEvent);
  hide(g, 'matchMedia', function matchMedia(query) {
    if (arguments.length < 1) throw new TypeError('matchMedia: 1 argument required');
    return new MediaQueryList(String(query));
  });

  // --- Scrolling ---
  const ROOT = () => document.documentElement;
  // What has a `scroll` event to come: elements, or the document.
  const scrolled = new Set();
  const tellScrolled = (target) => {
    if (scrolled.size === 0) {
      setTimer(() => {
        const all = [...scrolled];
        scrolled.clear();
        for (const t of all) {
          for (const type of ['scroll', 'scrollend']) {
            fire(t, new Event(type, { bubbles: t === document }));
            if (t === document) fire(visualViewport, new Event(type));
          }
        }
      }, 0);
    }
    scrolled.add(target);
  };
  const isWindow = (el) => el === ROOT();
  // shortcut: `behavior: 'smooth'` jumps; animate it when a page waits for the
  // steps in between.
  const scrollTo = (el, x, y) => {
    if (isWindow(el) ? native.scrollWindow(x, y) : native.scrollElement(el, x, y)) {
      tellScrolled(isWindow(el) ? document : el);
    }
  };
  const at = (el) => (isWindow(el) ? offset() : native.offset(el));
  const num = (v) => (Number.isFinite(+v) ? +v : 0);
  // `scrollTo(x, y)` or `scrollTo({ left, top })`, from where `el` is.
  const target = (el, args, by) => {
    const [x, y] = at(el);
    let left = args[0];
    let top = args[1];
    if (args.length === 1) {
      if (left !== undefined && left !== null && typeof left !== 'object') {
        throw new TypeError('The provided value is not of type ScrollToOptions');
      }
      ({ left, top } = left || {});
    }
    const to = (v, from) => (v === undefined ? from : num(v) + (by ? from : 0));
    return [to(left, x), to(top, y)];
  };
  const scrollMethods = (of) => ({
    scroll(...a) { if (a.length) scrollTo(of(this), ...target(of(this), a, false)); },
    scrollTo(...a) { if (a.length) scrollTo(of(this), ...target(of(this), a, false)); },
    scrollBy(...a) { if (a.length) scrollTo(of(this), ...target(of(this), a, true)); },
  });
  methods(g, scrollMethods(ROOT));
  methods(Element.prototype, scrollMethods((el) => el));
  getter(Element.prototype, 'scrollLeft', function () { return at(this)[0]; },
    function (v) { scrollTo(this, num(v), at(this)[1]); });
  getter(Element.prototype, 'scrollTop', function () { return at(this)[1]; },
    function (v) { scrollTo(this, at(this)[0], num(v)); });

  // Where to scroll by so that [from, from + length] is shown in [0, view].
  const align = (how, from, length, view) => {
    const end = from + length - view;
    if (how === 'start') return from;
    if (how === 'end') return end;
    if (how === 'center') return (from + end) / 2;
    if ((from >= 0 && end <= 0) || (from <= 0 && end >= 0)) return 0;
    return Math.abs(from) < Math.abs(end) ? from : end;
  };
  const scrolls = (el) => !isWindow(el) && native.scrollable(el);
  methods(Element.prototype, {
    scrollIntoView(arg) {
      const o = arg !== null && typeof arg === 'object' ? arg : { block: arg === false ? 'end' : 'start' };
      const { block = 'start', inline = 'nearest' } = o;
      const into = (el, [x, y, w, h]) => {
        const rect = box(this, 'border');
        if (!rect) return;
        const dx = align(inline, rect[0] - x, rect[2], w);
        const dy = align(block, rect[1] - y, rect[3], h);
        const [left, top] = at(el);
        scrollTo(el, left + dx, top + dy);
      };
      for (let p = this.parentElement; p; p = p.parentElement) {
        if (scrolls(p)) into(p, box(p, 'padding'));
      }
      if (ROOT()) into(ROOT(), [0, 0, size()[0], size()[1]]);
    },
    getBoundingClientRect() { return boundingRect(this); },
    // E96-M2: jQuery's `:visible` / `.offset()` test.
    getClientRects() { return rectList(native.boxes(this).map((r) => new DOMRect(...r))); },
  });
  // E151-M3
  methods(g.Range.prototype, {
    getClientRects() { return rectList(native.rangeBoxes(this).map((r) => new DOMRect(...r))); },
    getBoundingClientRect() {
      const all = native.rangeBoxes(this);
      const some = all.filter((r) => r[2] && r[3]);
      if (!some.length) return new DOMRect(...(all[0] || []));
      const least = (f) => some.reduce((v, r) => Math.min(v, f(r)), Infinity);
      const [x, y] = [least((r) => r[0]), least((r) => r[1])];
      const [right, bottom] = [-least((r) => -r[0] - r[2]), -least((r) => -r[1] - r[3])];
      return new DOMRect(x, y, right - x, bottom - y);
    },
  });
  for (const [k, i] of [['clientLeft', 0], ['clientTop', 1]]) {
    getter(Element.prototype, k, function () {
      const border = box(this, 'border');
      return border && !isWindow(this) ? Math.round(box(this, 'padding')[i] - border[i]) : 0;
    });
  }
  const elementsAt = (args) => {
    if (args.length < 2) throw new TypeError('2 arguments required');
    const [x, y] = [+args[0], +args[1]];
    if (!Number.isFinite(x) || !Number.isFinite(y)) throw new TypeError('The provided double value is non-finite');
    return native.elementsAt(x, y);
  };
  methods(Document.prototype, {
    elementFromPoint(x, y) { return elementsAt(arguments)[0] || null; },
    elementsFromPoint(x, y) { return elementsAt(arguments); },
  });
  // E156-M1: from the padding edge of the target; of a shape, from that of its SVG.
  ['offsetX', 'offsetY'].forEach((k, i) => getter(g.MouseEvent.prototype, k, function () {
    let t = this.target;
    while (t instanceof g.SVGElement && t.ownerSVGElement) t = t.ownerSVGElement;
    const at = t instanceof g.Element && native.pointIn(t, this.clientX, this.clientY);
    return at ? at[i] : [this.pageX, this.pageY][i];
  }));
  // `write.rs`.
  methods(Document.prototype, {
    open(...a) { return native.open.apply(this, a); },
    write(...a) { native.write.apply(this, a); },
    writeln(...a) { native.writeln.apply(this, a); },
    close() { native.close.call(this); },
  });
  // shortcut: a page is shown as long as it lives; have the host say so when a
  // shell can hide a tab.
  getter(Document.prototype, 'hidden', () => false);
  getter(Document.prototype, 'visibilityState', () => 'visible');
  getter(Document.prototype, 'readyState', function () { return native.readyState.call(this); });
  getter(Document.prototype, 'scrollingElement', function () { return this.documentElement; });

  // --- Observers ---
  const observers = new Set(); // those with targets
  const keep = (o, targets) => {
    observers[targets.size ? 'add' : 'delete'](o);
    native.watch(observers.size > 0);
  };
  const call = (callback, self, entries) => {
    try {
      callback.call(self, entries, self);
    } catch (e) {
      native.report(e);
    }
  };
  const elementArg = (name, el) => {
    if (!el || el.nodeType !== 1) throw new TypeError(name + ": parameter 1 is not of type 'Element'");
    return el;
  };
  const callbackArg = (name, f) => {
    if (typeof f !== 'function') throw new TypeError(name + ' requires a callback');
    return f;
  };

  class IntersectionObserverEntry {
    constructor(init) {
      for (const k of ['time', 'rootBounds', 'boundingClientRect', 'intersectionRect', 'isIntersecting',
        'intersectionRatio', 'target']) {
        defineProperty(this, k, { value: init[k], enumerable: true, configurable: true });
      }
    }
  }
  const margins = (text) => {
    const parts = String(text).trim().split(/\s+/).filter((s) => s !== '');
    const all = (parts.length ? parts : ['0px']).map((s) => {
      const m = /^([+-]?(?:\d+\.?\d*|\.\d+))(px|%)$/i.exec(s);
      if (!m && !/^[+-]?0+(\.0*)?$/.test(s)) {
        throw new DOMException('rootMargin must be specified in pixels or percent.', 'SyntaxError');
      }
      return m ? [+m[1], m[2].toLowerCase()] : [0, 'px'];
    });
    if (all.length > 4) throw new DOMException('rootMargin has more than four parts.', 'SyntaxError');
    const [top, right = top, bottom = top, left = right] = all;
    return [top, right, bottom, left];
  };
  class IntersectionObserver {
    #callback;
    #root;
    #margins;
    #thresholds;
    #targets = new Map(); // element → the threshold index it was last told
    #queue = [];
    constructor(callback, options = {}) {
      this.#callback = callbackArg('IntersectionObserver', callback);
      const { root = null, rootMargin = '0px', threshold = 0 } = options || {};
      if (root !== null && !(root instanceof Element) && !(root instanceof Document)) {
        throw new TypeError("IntersectionObserver: 'root' is not an Element or a Document");
      }
      this.#root = root;
      this.#margins = margins(rootMargin);
      const list = (typeof threshold === 'object' && threshold !== null ? [...threshold] : [threshold]).map(Number);
      if (list.some((t) => !Number.isFinite(t))) throw new TypeError('The threshold is not a finite number');
      if (list.some((t) => t < 0 || t > 1)) throw new RangeError('Threshold values must be numbers between 0 and 1');
      this.#thresholds = Object.freeze(list.length ? list.sort((a, b) => a - b) : [0]);
    }
    get root() { return this.#root; }
    get rootMargin() { return this.#margins.map((m) => m.join('')).join(' '); }
    get thresholds() { return this.#thresholds; }
    observe(el) {
      if (!this.#targets.has(elementArg('observe', el))) this.#targets.set(el, -1);
      keep(this, this.#targets);
    }
    unobserve(el) {
      this.#targets.delete(elementArg('unobserve', el));
      keep(this, this.#targets);
    }
    disconnect() {
      this.#targets.clear();
      keep(this, this.#targets);
    }
    takeRecords() { return this.#queue.splice(0); }
    static gather(o) {
      const root = o.#root instanceof Element ? o.#root : null;
      const [w, h] = size();
      let area = root ? box(root, clips(root) ? 'padding' : 'border') : [0, 0, w, h];
      if (area) {
        const m = o.#margins.map(([v, unit], i) => (unit === '%' ? v * area[i % 2 ? 2 : 3] / 100 : v));
        area = [area[0] - m[3], area[1] - m[0], area[2] + m[1] + m[3], area[3] + m[0] + m[2]];
      }
      for (const [el, last] of o.#targets) {
        // shortcut: an element of a frame is measured in the frame's window.
        const own = el.ownerDocument === document;
        const rect = !el.isConnected ? null : own ? box(el, 'border') : foreign(el);
        const part = rect && area ? visible(el, rect, root, area) : null;
        const full = rect ? rect[2] * rect[3] : 0;
        const ratio = part ? (full > 0 ? Math.min(1, part[2] * part[3] / full) : 1) : 0;
        // The first threshold above the ratio (0: not intersecting).
        const above = o.#thresholds.findIndex((t) => t > ratio);
        const step = part ? (above < 0 ? o.#thresholds.length : above) : 0;
        const isIntersecting = !!part && step > 0;
        if (step === last) continue;
        o.#targets.set(el, step);
        o.#queue.push(new IntersectionObserverEntry({
          time: g.performance.now(),
          rootBounds: new DOMRectReadOnly(...(area || [])),
          boundingClientRect: new DOMRectReadOnly(...(rect || [])),
          intersectionRect: new DOMRectReadOnly(...(part || [])),
          isIntersecting,
          intersectionRatio: ratio,
          target: el,
        }));
      }
    }
    static notify(o) {
      if (o.#queue.length) call(o.#callback, o, o.#queue.splice(0));
    }
  }
  const foreign = (el) => {
    const { x, y, width, height } = el.getBoundingClientRect();
    return [x, y, width, height];
  };
  const clips = (el) => native.scrollable(el, true);
  const cut = (a, b) => {
    const x = Math.max(a[0], b[0]);
    const y = Math.max(a[1], b[1]);
    const w = Math.min(a[0] + a[2], b[0] + b[2]) - x;
    const h = Math.min(a[1] + a[3], b[1] + b[3]) - y;
    return w < 0 || h < 0 ? null : [x, y, w, h]; // an edge in common counts
  };
  // The part of `rect`, the box of `el`, inside `area`: what the scrollers and
  // clips between them leave of it.
  // shortcut: every ancestor clips, also one that does not contain the box (an
  // absolutely positioned element's static parents); follow the containing
  // blocks when a page depends on it.
  const visible = (el, rect, root, area) => {
    let left = rect;
    let p = el.parentElement;
    for (; p && p !== root && left; p = p.parentElement) {
      if (!isWindow(p) && p !== document.body && clips(p)) left = cut(left, box(p, 'padding') || [0, 0, 0, 0]);
    }
    if (root && p !== root && left) return null; // not a descendant of the root
    return left && cut(left, area);
  };

  class ResizeObserverSize {
    constructor(inlineSize, blockSize) {
      defineProperty(this, 'inlineSize', { value: inlineSize, enumerable: true });
      defineProperty(this, 'blockSize', { value: blockSize, enumerable: true });
    }
  }
  class ResizeObserverEntry {
    constructor(init) {
      for (const k of Object.keys(init)) {
        defineProperty(this, k, { value: init[k], enumerable: true, configurable: true });
      }
    }
  }
  class ResizeObserver {
    #callback;
    #targets = new Map(); // element → { box, last: [width, height] told }
    #queue = [];
    constructor(callback) {
      this.#callback = callbackArg('ResizeObserver', callback);
    }
    observe(el, options = {}) {
      const which = (options || {}).box || 'content-box';
      if (!['content-box', 'border-box', 'device-pixel-content-box'].includes(which)) {
        throw new TypeError("The provided value '" + which + "' is not a valid ResizeObserverBoxOptions");
      }
      const old = this.#targets.get(elementArg('observe', el));
      if (!old || old.box !== which) this.#targets.set(el, { box: which, last: [0, 0] });
      keep(this, this.#targets);
    }
    unobserve(el) {
      this.#targets.delete(elementArg('unobserve', el));
      keep(this, this.#targets);
    }
    disconnect() {
      this.#targets.clear();
      keep(this, this.#targets);
    }
    static gather(o) {
      for (const [el, seen] of o.#targets) {
        const none = [0, 0, 0, 0];
        const content = (el.isConnected && box(el, 'content')) || none;
        const border = (el.isConnected && box(el, 'border')) || none;
        const padding = (el.isConnected && box(el, 'padding')) || none;
        const [, , w, h] = seen.box === 'border-box' ? border : content;
        if (seen.last[0] === w && seen.last[1] === h) continue;
        seen.last = [w, h];
        // shortcut: `inlineSize` is the width also in vertical writing modes.
        const sizes = ([, , a, b], by) => Object.freeze([new ResizeObserverSize(a * by, b * by)]);
        o.#queue.push(new ResizeObserverEntry({
          target: el,
          contentRect: new DOMRectReadOnly(content[0] - padding[0], content[1] - padding[1], content[2], content[3]),
          borderBoxSize: sizes(border, 1),
          contentBoxSize: sizes(content, 1),
          devicePixelContentBoxSize: sizes(content, size()[2]),
        }));
      }
    }
    static notify(o) {
      if (o.#queue.length) call(o.#callback, o, o.#queue.splice(0));
    }
  }
  const steps = new Map();
  for (const C of [IntersectionObserver, ResizeObserver]) {
    steps.set(C, [C.gather, C.notify]);
    delete C.gather;
    delete C.notify;
    expose(C);
  }
  for (const C of [IntersectionObserverEntry, ResizeObserverEntry, ResizeObserverSize]) expose(C);

  // E145-M10: what runs callbacks stops after each, for the microtasks (`view.rs`, `hook`).
  return {
    * changed(resized, moved) {
      if (resized) {
        fire(g, new Event('resize'));
        yield;
        fire(visualViewport, new Event('resize'));
        yield;
      }
      for (const [list, was] of watched) {
        const matches = list.matches;
        if (matches === was) continue;
        watched.set(list, matches);
        fire(list, new MediaQueryListEvent('change', { media: list.media, matches }));
        yield;
      }
      if (moved) tellScrolled(document);
    },
    * zoomed(scaled, moved) {
      for (const type of [scaled && 'resize', moved && 'scroll', moved && 'scrollend']) {
        if (!type) continue;
        fire(visualViewport, new Event(type));
        yield;
      }
    },
    captured(type, target, pointerId, pointerType, isPrimary) {
      fire(target, new g.PointerEvent(type, { bubbles: true, composed: true, pointerId, pointerType, isPrimary, view: g }));
    },
    // HTML "update the rendering": sizes first, then what is in sight.
    * update() {
      for (const C of [ResizeObserver, IntersectionObserver]) {
        const [gather, notify] = steps.get(C);
        const of = [...observers].filter((o) => o instanceof C);
        of.forEach(gather);
        for (const o of of) {
          notify(o);
          yield;
        }
      }
    },
  };
})
