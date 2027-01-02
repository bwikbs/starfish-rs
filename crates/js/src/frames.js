// E99-M3: the window and `<iframe>` members that reach other frames
// (`contentWindow`, `parent`, `top`, `frames`, `length`, `window[i]`,
// `window[name]`, `frameElement`, …) over the natives `frames.rs` passes in.
// One copy runs in every realm; `native` answers for that realm, and takes
// and returns real global objects. What a script gets is `view(w)`: the
// global itself, or for a cross-origin window a proxy that only lets the
// cross-origin-safe members through.
//
// `clean(f, a, b)` calls `f(a, b)` from a function with no scopes of its
// own on the stack: the natives that may set up a realm (they evaluate the
// engine's shims there) must be called through it — see `frames.rs`.
(function (native, clean) {
  'use strict';
  const g = globalThis;
  const frameOf = (el) => clean(native.frame, el);
  const childAt = (w, i) => clean(native.childAt, w, i);
  const define = Object.defineProperty;
  const data = (o, k, v) => define(o, k, { value: v, writable: true, enumerable: true, configurable: true });
  // (Not `native.deny` itself: it is called as a trap, too.)
  const deny = () => native.deny();

  // --- cross-origin windows (HTML §7.2.3.3, approximated with a Proxy) ---
  // E166-M1: one proxy per (origin that looks, target window), so that
  // `parent.parent === top` holds; who asks is known at each use, not here.
  // shortcut: no cross-origin `Location` object beyond `href =` / `replace()`
  // and no per-realm identity of the safe methods; make it exact when a page
  // compares them.
  const made = new WeakMap();
  // E143-M9: its methods are handed the windows: the page's own do not get them.
  for (const k of ['get', 'set']) define(made, k, { value: WeakMap.prototype[k] });
  const proxies = native.proxies(made, crossWindow);
  const INDEX = /^(0|[1-9]\d*)$/;
  const SAFE = ['window', 'self', 'location', 'close', 'closed', 'focus', 'blur', 'frames', 'length',
    'top', 'opener', 'parent', 'postMessage'];
  function crossWindow(t) {
    let p = proxies.get(t);
    if (p) return p;
    const methods = {
      // E144-M10: by this realm's own steps (`message.js`).
      postMessage() { native.private.get(native.asking()).post(t, arguments); },
      close() {},
      focus() {},
      blur() {},
    };
    const location = new Proxy(Object.create(null), {
      // E143-M9: the native knows which window asks.
      get(_, k) { return k === 'replace' ? (url) => native.navigate(t, url, true) : deny(); },
      set(_, k, v) {
        if (k !== 'href') deny();
        native.navigate(t, v);
        return true;
      },
      has: deny, ownKeys: deny, getOwnPropertyDescriptor: deny, defineProperty: deny, deleteProperty: deny,
      getPrototypeOf() { return null; },
      setPrototypeOf(_, v) { return v === null; },
    });
    // The value of a safe member, or `deny` itself for anything else.
    const member = (k) => {
      switch (k) {
        case 'window': case 'self': case 'frames': return view(t);
        case 'parent': return view(native.parentOf(t) || t);
        case 'top': return view(native.top());
        case 'opener': return null;
        case 'length': return native.count(t);
        case 'closed': return false;
        case 'location': return location;
        case 'postMessage': case 'close': case 'focus': case 'blur': return methods[k];
      }
      if (typeof k === 'string' && INDEX.test(k)) {
        const c = childAt(t, Number(k));
        if (c !== null) return view(c);
      }
      return deny;
    };
    p = new Proxy(Object.create(null), {
      get(_, k) {
        if (k === 'then' || k === Symbol.toStringTag || k === Symbol.hasInstance
          || k === Symbol.isConcatSpreadable) return undefined;
        const v = member(k);
        return v === deny ? deny() : v;
      },
      set(_, k, v) {
        if (k !== 'location') deny();
        native.navigate(t, v);
        return true;
      },
      has(_, k) { return member(k) !== deny; },
      getOwnPropertyDescriptor(_, k) {
        const v = member(k);
        return v === deny ? deny() : { value: v, writable: false, enumerable: false, configurable: true };
      },
      ownKeys() {
        const keys = [];
        for (let i = 0; i < native.count(t); i++) keys.push(String(i));
        return keys.concat(SAFE);
      },
      defineProperty: deny,
      deleteProperty: deny,
      getPrototypeOf() { return null; },
      setPrototypeOf(_, v) { return v === null; },
      preventExtensions() { return false; },
    });
    proxies.set(t, p);
    return p;
  }
  // E167-M1: a frame's window goes to `crossWindow` by itself, at each use: its
  // document may be of another origin by then.
  const view = (w) => (w !== null && !native.stable(w) && native.cross(w) ? crossWindow(w) : w);
  // E99-M6: `message.js` hands a cross-origin sender over as this realm sees it.
  Object.defineProperty(g, Symbol.for('sf.view'), { value: view });

  // --- window ---
  // shortcut: `parent`, `top`, `frameElement` and `name` are fixed when the
  // realm is set up (a discarded frame's window keeps them instead of
  // null / ""); make them accessors when a page reads them after removal.
  const parent = native.parentOf(g);
  const top = native.top();
  data(g, 'frames', g);
  data(g, 'parent', parent === null ? g : view(parent));
  data(g, 'top', view(top));
  data(g, 'frameElement', parent === null || native.cross(parent) ? null : clean(native.element));
  const nameOf = native.name;
  define(g, 'name', {
    get() { return nameOf(); },
    set(v) { nameOf(String(v)); }, // E233-M4
    enumerable: true,
    configurable: true,
  });
  data(g, 'closed', false);
  data(g, 'origin', native.origin()); // E99-M5: "null" for an opaque one
  define(g, 'length', {
    get() { return native.count(g); },
    set(v) { data(g, 'length', v); },
    enumerable: true,
    configurable: true,
  });
  if (g.document) data(g.document, 'referrer', native.referrer());
  // (A frame's timers and its console are its own functions over the page's
  // queue and sink: `timer.rs`, `console.rs`.)

  // `window[i]` / `window[name]`: a child frame, looked up below the
  // window's own properties (in front of the named elements of
  // `interfaces.js`).
  // shortcut: `window[i]` is inherited, not an own property of the window,
  // and a frame is named by its `name` attribute, not by `window.name`.
  const windowProto = Object.getPrototypeOf(g);
  const inner = windowProto && Object.getPrototypeOf(windowProto);
  if (inner) {
    const child = (k) => (typeof k === 'string' && !(k in Object.prototype) ? clean(native.named, k) : null);
    // `inner` is a proxy, too: as the target it would be asked again for each
    // `get`, to check the answer.
    const target = Object.create(Object.getPrototypeOf(inner));
    Object.setPrototypeOf(windowProto, new Proxy(target, {
      has(_, k) { return child(k) !== null || Reflect.has(inner, k); },
      get(_, k, r) {
        const c = child(k);
        return c !== null ? view(c) : Reflect.get(inner, k, r);
      },
      getOwnPropertyDescriptor(_, k) {
        const c = k in EventTarget.prototype ? null : child(k);
        return c === null ? Reflect.getOwnPropertyDescriptor(inner, k)
          : { value: view(c), writable: true, enumerable: false, configurable: true };
      },
      ownKeys() { return Reflect.ownKeys(inner); },
      set(_, k, v, r) { return Reflect.set(inner, k, v, r); },
      defineProperty() { return false; },
      deleteProperty(_, k) { return Reflect.deleteProperty(inner, k); },
      preventExtensions() { return false; },
    }));
  }

  // --- <iframe> ---
  const iframe = g.HTMLIFrameElement && g.HTMLIFrameElement.prototype;
  if (iframe) {
    const getter = (k, get, set) => define(iframe, k, { get, set, enumerable: true, configurable: true });
    getter('contentWindow', function () { return view(frameOf(this)); });
    getter('contentDocument', function () {
      const w = frameOf(this);
      return w === null || native.cross(w) ? null : w.document;
    });
    data(iframe, 'getSVGDocument', function getSVGDocument() { return this.contentDocument; });
    // E124-M2: setting `src` navigates the frame, also to the URL it shows.
    // shortcut: `setAttribute('src', same)` does not; wrap it when a page
    // reloads a frame that way.
    for (let p = iframe; p; p = Object.getPrototypeOf(p)) {
      const d = Object.getOwnPropertyDescriptor(p, 'src');
      if (!d) continue;
      getter('src', d.get, function (v) {
        d.set.call(this, v);
        native.srcSet(this);
      });
      break;
    }
    for (const a of ['name', 'srcdoc', 'width', 'height']) {
      getter(a, function () {
        const v = this.getAttribute(a);
        return v === null ? '' : v;
      }, function (v) { this.setAttribute(a, String(v)); });
    }
  }
})
