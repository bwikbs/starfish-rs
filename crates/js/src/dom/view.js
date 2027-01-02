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
  const born = new WeakMap(); // they hear of changes in the order they were made in
  let lists = 0;
  const watch = (list) => {
    if (!watched.has(list)) watched.set(list, list.matches);
  };
  class MediaQueryList extends EventTarget {
    #media;
    constructor(media) {
      super();
      this.#media = media;
      born.set(this, lists++);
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
  // What has a `scroll` event to come, elements or the document, and whether that is the end
  // ('only': it had that event).
  const scrolled = new Map();
  const sendScrolled = () => {
    if (scrolled.size + heading.size > 0) return;
    setTimer(() => {
      const [all, to] = [[...scrolled], [...heading]];
      scrolled.clear();
      heading.clear();
      const send = (t, type) => {
        fire(t, new Event(type, { bubbles: t === document }));
        if (t === document) fire(visualViewport, new Event(type));
      };
      for (const [t, ended] of all) if (ended !== 'only') send(t, 'scroll');
      for (const [t, on] of to) tellSnapped(t, 'scrollsnapchanging', on);
      for (const [t, ended] of all) {
        if (!ended) continue;
        tellSnapped(t, 'scrollsnapchange');
        send(t, 'scrollend');
      }
    }, 0);
  };
  const tellScrolled = (target, ended = true) => {
    sendScrolled();
    scrolled.set(target, ended);
  };
  // E226-M4: what each scroll container that snaps, an element or the document, was said to be
  // snapped to, and to be about to; on the block and the inline axis.
  class SnapEvent extends Event {
    #on;
    constructor(type, init = {}) {
      if (!arguments.length) throw new TypeError('SnapEvent: 1 argument required');
      super(type, init);
      const node = (n) => {
        if (n === undefined || n === null) return null;
        if (!(n instanceof g.Node)) throw new TypeError('The snap target is not a Node');
        return n;
      };
      this.#on = [node((init || {}).snapTargetBlock), node((init || {}).snapTargetInline)];
    }
    get snapTargetBlock() { return this.#on[0]; }
    get snapTargetInline() { return this.#on[1]; }
  }
  expose(SnapEvent);
  const snaps = new Map();
  // Where a scroll that is to be told of goes.
  const heading = new Map();
  const nodeOf = (t) => (t === document ? ROOT() : t);
  const noteSnaps = (t) => {
    const on = !snaps.has(t) && nodeOf(t) && native.snapTargets(nodeOf(t));
    if (on) snaps.set(t, { scrollsnapchange: [null, null, null], scrollsnapchanging: on });
  };
  const tellSnapped = (t, type, on = nodeOf(t) && native.snapTargets(nodeOf(t))) => {
    const known = snaps.get(t);
    if (!known || !on) return;
    const same = (was) => was[2] === on[2] || !was[0] && !was[1] && !on[0] && !on[1];
    if (type === 'scrollsnapchange') known.scrollsnapchanging = on;
    if (same(known[type])) return;
    known[type] = on;
    fire(t, new SnapEvent(type, { bubbles: t === document, snapTargetBlock: on[0], snapTargetInline: on[1] }));
  };
  // E207-M4: `null` when the `<body>` of a quirky document scrolls by itself.
  const { focus, blur } = g.HTMLElement ? g.HTMLElement.prototype : {};
  const quirky = () => document.compatMode === 'BackCompat';
  const scrollingElement = () => (quirky() ? native.scrollingBody() : ROOT());
  const isWindow = (el) => el === null || el === scrollingElement();
  const at = (el) => (isWindow(el) ? offset() : native.offset(el));
  // Whether it moved; or, when it is to go there in steps, where: [x, y].
  const move = (el, x, y, how) => (isWindow(el) ? native.scrollWindow(x, y, how) : native.scrollElement(el, x, y, how));

  // E207-M2: the smooth scrolls that are on their way, by what they scroll (`null`: the
  // window): what ends each.
  const gliding = new Map();
  const frame = g.requestAnimationFrame;
  const now = g.performance.now.bind(g.performance);
  const glide = (key, el, to) => {
    const old = gliding.get(key);
    // One that goes there already goes on.
    if (old && old.to[0] === to[0] && old.to[1] === to[1]) return old.done;
    if (old) old.end(true);
    const way = { to };
    gliding.set(key, way);
    way.done = new Promise((resolve) => glideTo(key, el, way, resolve));
    return way.done;
  };
  const glideTo = (key, el, way, resolve) => {
    const to = way.to;
    const from = at(el);
    const start = now();
    // shortcut: no spring and no speed of its own; as browsers do, longer for a longer way.
    const time = Math.min(600, 150 + Math.hypot(to[0] - from[0], to[1] - from[1]) / 4);
    let last = from;
    const end = way.end = (interrupted) => {
      gliding.delete(key);
      resolve({ interrupted });
    };
    const step = () => {
      if (gliding.get(key) !== way) return;
      const is = at(el);
      // The user scrolled it.
      if (Math.hypot(is[0] - last[0], is[1] - last[1]) > 1 || el && !el.isConnected) return end(true);
      const t = Math.min(1, (now() - start) / time);
      const k = t * t * (3 - 2 * t);
      const target = key === null ? document : el;
      if (t < 1) {
        const [x, y] = [0, 1].map((i) => Math.round(from[i] + (to[i] - from[i]) * k));
        if (move(el, x, y, 'instant')) tellScrolled(target, false);
        last = at(el);
        frame(step);
      } else {
        move(el, to[0], to[1], 'instant');
        if (el || ROOT()) native.rested(key || ROOT(), false);
        tellScrolled(target);
        end(false);
      }
    };
    frame(step);
  };
  // Scroll `el` there. Returns the promise of the end of a smooth scroll and where that goes.
  // E226-M1: to where it snaps from there; `by`: it is scrolled by some distance.
  const scrollTo = (el, x, y, how = 'auto', by = false) => {
    const key = isWindow(el) ? null : el;
    const node = key || ROOT();
    const snapped = node && native.snap(node, x, y, by);
    if (snapped) {
      [x, y] = snapped;
      noteSnaps(key || document);
      sendScrolled();
      heading.set(key || document, native.snapTargets(node, x, y));
    }
    const to = move(el, x, y, how);
    if (typeof to === 'object') {
      native.rested(node, true);
      return [glide(key, el, to), to];
    }
    if (node) native.rested(node, false);
    const old = gliding.get(key);
    if (old) old.end(true);
    if (to) tellScrolled(key || document);
    else if (old) tellScrolled(key || document);
    return [];
  };
  // E226-M3: the user let go of `el` (`null`: the window): it goes on to where it snaps. `by`:
  // as `native.snap` takes it.
  const settle = (el, by) => {
    const node = el || ROOT();
    const old = gliding.get(el);
    if (old) old.end(true);
    const [x, y] = at(el);
    const to = node && native.snap(node, x, y, by);
    if (to && (to[0] !== x || to[1] !== y)) return void scrollTo(el, x, y, 'smooth', by);
    if (node) native.rested(node, false);
    tellScrolled(el || document, 'only');
  };
  let settling = 0;
  let held = false; // by a finger
  let way = 'user';
  const settleSoon = () => {
    clearTimeout(settling);
    if (!ROOT() || !native.snap(ROOT(), ...offset(), way)) return false;
    if (held) return true;
    settling = setTimeout(() => {
      const by = way;
      way = 'user';
      settle(null, by);
    }, 100);
    return true;
  };
  const { setTimeout, clearTimeout } = g;
  const num = (v) => (Number.isFinite(+v) ? +v : 0);
  const oneOf = (name, value, all) => {
    if (value === undefined) return all[0];
    if (!all.includes(String(value))) throw new TypeError("'" + value + "' is not a valid value of '" + name + "'");
    return String(value);
  };
  // `scrollTo(x, y)` or `scrollTo({ left, top, behavior })`, from where `el` is.
  const scrollBy = (el, args, by) => {
    let [left, top] = args;
    let behavior;
    if (args.length === 1) {
      if (left !== undefined && left !== null && typeof left !== 'object' && typeof left !== 'function') {
        throw new TypeError('The provided value is not of type ScrollToOptions');
      }
      ({ left, top, behavior } = left || {});
    }
    behavior = oneOf('behavior', behavior, ['auto', 'instant', 'smooth']);
    if (!args.length) return undefined;
    const [x, y] = at(el);
    const to = (v, from) => (v === undefined ? from : num(v) + (by ? from : 0));
    const [done, end] = scrollTo(el, to(left, x), to(top, y), behavior, by);
    if (by) { // E225-M2
      const [a, b] = end || at(el);
      native.scrolledBy(isWindow(el) ? ROOT() : el, a - x, b - y);
    }
    return done;
  };
  const DONE = { interrupted: false };
  const scrollMethods = (of) => ({
    async scroll(...a) { return await scrollBy(of(this), a, false) || { ...DONE }; },
    async scrollTo(...a) { return await scrollBy(of(this), a, false) || { ...DONE }; },
    async scrollBy(...a) { return await scrollBy(of(this), a, true) || { ...DONE }; },
  });
  methods(g, scrollMethods(() => null));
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
    // E226-M4: only what is out of view goes to the middle.
    if (how === 'center' || how === 'needed' && (from + length <= 0 || from >= view)) return (from + end) / 2;
    if ((from >= 0 && end <= 0) || (from <= 0 && end >= 0)) return 0;
    return Math.abs(from) < Math.abs(end) ? from : end;
  };
  const place = (el) => {
    if (!(el instanceof g.SVGElement)) return box(el, 'border');
    const { x, y, width, height } = el.getBoundingClientRect();
    return [x, y, width, height];
  };
  // E207-M3: scroll what is around `el` so that `rect` of it, [x, y, width, height] in the
  // window (`undefined`: its box), is seen. Returns the promises of the smooth scrolls.
  const reveal = (el, rect, { block, inline, behavior, container }) => {
    const waits = [];
    const [far, vertical, margin, , stuck] = native.scrollArea(el);
    // How far what is on its way will have moved it.
    let [goneX, goneY] = [0, 0];
    for (let p of native.scrollers(el)) {
      const window = isWindow(p);
      if (window) p = null;
      const b = rect || place(el);
      if (!b) return waits;
      const port = window ? [0, 0, size()[0], size()[1]] : box(p, 'padding');
      // What is stuck there is not moved out of the scroll padding (as Chrome).
      const pad = stuck ? [0, 0, 0, 0] : native.scrollArea(p || ROOT())[3];
      const by = [0, 1].map((i) => {
        let how = vertical === (i === 1) ? inline : block;
        if (far[i]) how = { start: 'end', end: 'start' }[how] || how;
        const [before, after] = i ? [0, 2] : [3, 1];
        const from = b[i] + (i ? goneY : goneX) - margin[before] - port[i] - pad[before];
        const to = align(how, from, b[i + 2] + margin[before] + margin[after], port[i + 2] - pad[before] - pad[after]);
        return Math.round(to * 64) / 64; // (as far as layouts go)
      });
      const [x, y] = at(p);
      if (block === 'needed' && !by[0] && !by[1]) continue;
      const on = block === 'needed' ? [null, null] : native.snapTo(p || ROOT(), el); // E226-M1
      const [wait, to] = scrollTo(p, on[0] === null ? x + by[0] : on[0], on[1] === null ? y + by[1] : on[1], behavior);
      const [nowX, nowY] = at(p);
      if (wait) {
        waits.push(wait);
        [goneX, goneY] = [goneX + nowX - to[0], goneY + nowY - to[1]];
      }
      // What was given is not measured again.
      if (rect) rect = [rect[0] + x - nowX, rect[1] + y - nowY, rect[2], rect[3]];
      if (container === 'nearest') return waits;
    }
    const b = container ? null : rect || place(el);
    if (b) native.revealFrame({ block, inline, behavior, container }, b[0] + goneX, b[1] + goneY, b[2], b[3]);
    return waits;
  };
  methods(Element.prototype, {
    // Not in a standard. Only what is out of view on an axis is scrolled to there.
    scrollIntoViewIfNeeded(center = true) {
      const b = place(this);
      const p = b && native.scrollers(this)[0];
      if (!p) return;
      const port = isWindow(p) ? [0, 0, ...size()] : box(p, 'padding');
      const seen = [0, 1].map((i) => b[i] >= port[i] && b[i] + b[i + 2] <= port[i] + port[i + 2]);
      const side = (i) => (center && !seen[i] ? 'center' : 'nearest');
      reveal(this, undefined, { block: side(1), inline: side(0), behavior: 'auto', container: '' });
    },
    async scrollIntoView(arg) {
      const o = arg !== null && typeof arg === 'object' ? arg : { block: arg === undefined || arg === null || arg ? 'start' : 'end' };
      const sides = ['start', 'center', 'end', 'nearest'];
      const how = {
        behavior: oneOf('behavior', o.behavior, ['auto', 'instant', 'smooth']),
        block: oneOf('block', o.block, sides),
        inline: o.inline === undefined ? 'nearest' : oneOf('inline', o.inline, sides),
        container: oneOf('container', o.container, ['all', 'nearest']) === 'nearest' ? 'nearest' : '',
      };
      const ends = await Promise.all(reveal(this, undefined, how));
      return { interrupted: ends.some((e) => e.interrupted) };
    },
    scrollParent() {
      if (this === ROOT() || quirky() && this === document.body || !box(this, 'border')) return null;
      // Not one that is in a shadow tree which this is not in.
      return native.scrollers(this).find((p) => {
        const root = p.getRootNode();
        let n = this;
        while (n && n.getRootNode() !== root) n = n.getRootNode().host;
        return n;
      }) || null;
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
      // E207-M4: a table's border is that of its grid.
      if (border && /^(inline-)?table$/.test(getComputedStyle(this).display)) return 0;
      return border && this !== ROOT() ? Math.round(box(this, 'padding')[i] - border[i]) : 0;
    });
  }
  const elementsAt = (args, root) => {
    if (args.length < 2) throw new TypeError('2 arguments required');
    const [x, y] = [+args[0], +args[1]];
    if (!Number.isFinite(x) || !Number.isFinite(y)) throw new TypeError('The provided double value is non-finite');
    // E207-M4, E230-M3: as seen from `root`: the host for what is in a shadow tree that
    // `root` is not in.
    const around = [];
    for (let r = root; r; r = r.host && r.host.getRootNode()) around.push(r);
    const seen = native.elementsAt(x, y).map((el) => {
      let n = el;
      while (n && !around.includes(n.getRootNode())) n = n.getRootNode().host;
      return n; // (none for a document that is not in the window)
    });
    return seen.filter((el, i) => el && el !== seen[i - 1]);
  };
  // E231-M7: the node and the offset a caret at that point would be at.
  // shortcut: in a control always before its text, and in a shadow tree at its host; find
  // the place there when a page edits by these.
  const caretAt = (args, root) => {
    const at = elementsAt(args, root)[0];
    if (!at) return null;
    if (/^(img|video|audio|canvas|iframe|object|embed)$/.test(at.localName) && at.parentNode) {
      return [at.parentNode, [...at.parentNode.childNodes].indexOf(at)];
    }
    let [x, y] = [+args[0], +args[1]];
    const range = new g.Range();
    // The box of `n` from `a` to `b` that is nearest: how far it is, and its sides.
    const nearest = (n, a, b) => {
      range.setStart(n, a);
      range.setEnd(n, b);
      let least = null;
      for (const [left, top, width, height] of native.rangeBoxes(range)) {
        if (!width || !height) continue;
        const [down, across] = [Math.max(top - y, 0, y - top - height), Math.max(left - x, 0, x - left - width)];
        if (!least || down < least.down || down === least.down && across < least.across) least = { n, down, across, left, top, width, height };
      }
      return least;
    };
    let best = null;
    for (const walk = document.createTreeWalker(at, 4); walk.nextNode();) {
      const found = nearest(walk.currentNode, 0, walk.currentNode.length);
      if (found && (!best || found.down < best.down || found.down === best.down && found.across < best.across)) best = found;
    }
    if (!best) return [at, 0];
    x = Math.min(Math.max(x, best.left), best.left + best.width);
    y = Math.min(Math.max(y, best.top), best.top + best.height);
    let [from, to] = [0, best.n.length];
    while (to - from > 1) {
      const middle = (from + to) >> 1, half = nearest(best.n, from, middle);
      if (half && half.down + half.across < 0.01) to = middle;
      else from = middle;
    }
    const one = nearest(best.n, from, to);
    const right = one && x > one.left + one.width / 2;
    return [best.n, right === (getComputedStyle(best.n.parentElement || at).direction !== 'rtl') ? to : from];
  };
  const collapsed = ([node, offset]) => {
    const r = new g.Range();
    r.setStart(node, offset);
    return r;
  };
  const MADE = Symbol();
  class CaretPosition {
    #at;
    constructor(made, at) { if (made !== MADE) throw new TypeError('Illegal constructor'); this.#at = at; }
    get offsetNode() { return this.#at[0]; }
    get offset() { return this.#at[1]; }
    getClientRect() { return collapsed(this.#at).getBoundingClientRect(); }
  }
  Object.defineProperty(CaretPosition.prototype, Symbol.toStringTag, { value: 'CaretPosition', configurable: true });
  Object.defineProperty(g, 'CaretPosition', { value: CaretPosition, writable: true, configurable: true });
  methods(Document.prototype, {
    caretPositionFromPoint(x, y) {
      const at = caretAt(arguments, this);
      return at && new CaretPosition(MADE, at);
    },
    caretRangeFromPoint(x = 0, y = 0) {
      const at = caretAt([x, y], this);
      return at && collapsed(at);
    },
  });
  for (const C of [Document, g.ShadowRoot]) {
    methods(C.prototype, {
      elementFromPoint(x, y) { return elementsAt(arguments, this)[0] || null; },
      elementsFromPoint(x, y) { return elementsAt(arguments, this); },
    });
  }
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
  getter(Document.prototype, 'scrollingElement', function () { return this === document ? scrollingElement() : this.documentElement; });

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
      if (p !== ROOT() && p !== document.body && clips(p)) left = cut(left, box(p, 'padding') || [0, 0, 0, 0]);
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
      for (const [list, was] of [...watched].sort((a, b) => born.get(a[0]) - born.get(b[0]))) {
        const matches = list.matches;
        if (matches === was) continue;
        watched.set(list, matches);
        fire(list, new MediaQueryListEvent('change', { media: list.media, matches }));
        yield;
      }
      if (moved) {
        // E226-M3: the host does not say when the user is done.
        tellScrolled(document, !settleSoon());
      }
    },
    // E226-M4
    focused(el, stay) {
      if (!stay) reveal(el, undefined, { block: 'needed', inline: 'needed', behavior: 'auto', container: '' });
      // Of what is aligned it is the snap target now.
      if (!snaps.size) return;
      for (const p of native.scrollers(el)) {
        const node = isWindow(p) ? ROOT() : p;
        if (native.snapTargets(node)) native.rested(node, false);
      }
    },
    snapped() {
      const target = (el) => (el === ROOT() ? document : el);
      for (const el of native.resnapped()) tellScrolled(target(el));
      for (const el of native.snappers()) noteSnaps(target(el));
      for (const t of snaps.keys()) {
        if (!t.isConnected) snaps.delete(t);
        else if (!scrolled.has(t) && !heading.has(t) && !gliding.has(t === document ? null : t)) {
          const node = nodeOf(t);
          if (native.snapTargets(node)) {
            tellSnapped(t, 'scrollsnapchange');
            continue;
          }
          // The user still scrolls it.
          const to = native.snap(node, ...at(t === document ? null : t), 'user');
          if (to) tellSnapped(t, 'scrollsnapchanging', native.snapTargets(node, ...to));
        }
      }
    },
    held() {
      held = true;
      clearTimeout(settling);
    },
    // E226-M3: the user is done scrolling `el` (`null`: the window); `onward`: by keys.
    scrollEnded(el, onward) {
      const by = onward || 'user';
      if (el && el !== ROOT()) return void settle(el, by);
      held = false;
      way = by;
      settleSoon();
    },
    // E233-M2: to the element a fragment is for (`null`: to the top), which gets the focus,
    // or nothing has it. The documents around this one stay where they are.
    toFragment(el) {
      if (!el) return void scrollTo(null, at(null)[0], 0, 'auto');
      reveal(el, undefined, { block: 'start', inline: 'nearest', behavior: 'auto', container: 'document' });
      if (focus && document.activeElement !== el) {
        focus.call(el, { preventScroll: true });
        const now = document.activeElement;
        if (now && now !== el && now !== document.body) blur.call(now);
      }
    },
    scrollBack(x, y) { scrollTo(null, x, y, 'instant'); },
    // E207-M3: `reveal` for what is in the frame `el`, at x, y in that.
    reveal(el, how, x, y, w, h) {
      const [left, top] = box(el, 'content') || [];
      if (left !== undefined) reveal(el, [left + x, top + y, w, h], how);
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
