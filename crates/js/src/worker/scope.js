// E102-M4: the dedicated worker global scope (HTML §10.2.1). Evaluated in
// the worker's own context after the window globals (`globals::install`):
// drops what only a window has and adds `WorkerGlobalScope` /
// `DedicatedWorkerGlobalScope`, `location` (`WorkerLocation`), `postMessage`,
// `close`, `importScripts`, `name` and the event handlers, around the natives
// of `scope.rs`. Returns the hooks the worker loop fires events through.
(function (native) {
  'use strict';
  const g = globalThis;
  const defineProperty = Object.defineProperty;
  const { EventTarget, MessageEvent, ErrorEvent, PromiseRejectionEvent, URL } = g;
  const dispatch = EventTarget.prototype.dispatchEvent;

  const fonts = g.document.fonts; // E152-M4

  // shortcut: a fixed list (plus the HTML* / SVG* interfaces) of window-only
  // globals; derive it from [Exposed] once the interfaces carry it.
  const WINDOW_ONLY = ['window', 'parent', 'top', 'frames', 'document', 'location', 'history',
    'localStorage', 'sessionStorage', 'customElements', 'getComputedStyle', 'matchMedia',
    'NodeFilter', 'pageXOffset', 'pageYOffset', 'scrollX', 'scrollY', 'Window', 'Document',
    'XMLDocument', 'DocumentFragment', 'ShadowRoot', 'DocumentType', 'Attr', 'CharacterData',
    'Text', 'CDATASection', 'ProcessingInstruction', 'Comment', 'Element', 'Node', 'NodeList',
    'NamedNodeMap', 'DOMTokenList', 'DOMStringMap', 'CSSStyleDeclaration', 'CSSStyleProperties', 'DOMImplementation',
    'RadioNodeList', 'MathMLElement', 'MutationObserver', 'ResizeObserver',
    'DOMRectList', 'ResizeObserverEntry', 'ResizeObserverSize', 'IntersectionObserver', 'IntersectionObserverEntry',
    'innerWidth', 'innerHeight', 'outerWidth', 'outerHeight', 'devicePixelRatio', 'screenX', 'screenY',
    'screenLeft', 'screenTop', 'screen', 'Screen', 'visualViewport', 'VisualViewport', 'scroll', 'scrollTo',
    'scrollBy', 'MediaQueryList', 'MediaQueryListEvent', // E105-M3b: `view.js`
    'XPathEvaluator', 'XPathExpression', 'XPathResult', // E157-M2
    'NodeIterator', 'TreeWalker', 'Range', 'DOMParser',
    'XMLSerializer', 'CSS', 'Image', 'Option', 'Audio', 'UIEvent', 'MouseEvent',
    'KeyboardEvent', 'FocusEvent', 'InputEvent', 'CompositionEvent', 'WheelEvent',
    'PointerEvent', 'Touch', 'TouchList', 'TouchEvent', 'DragEvent', 'HashChangeEvent', 'PopStateEvent', 'PageTransitionEvent',
    'getSelection', 'Selection', 'CanvasRenderingContext2D',
    // E149-M6: a worker's thread rasterizes nothing.
    'OffscreenCanvas', 'OffscreenCanvasRenderingContext2D', 'ImageBitmap',
    'ImageBitmapRenderingContext', 'createImageBitmap',
    'StorageEvent', 'SubmitEvent', 'ToggleEvent', 'BeforeUnloadEvent', 'ClipboardEvent',
    'AnimationEvent', 'TransitionEvent',
    'MediaError', 'TextTrack', 'TextTrackCue', 'TextTrackCueList', 'TextTrackList', 'TimeRanges',
    'TrackEvent', 'VTTCue', // E143-M2
    'postMessage', 'onmessage', 'onmessageerror', // E99-M4: the window's (`message.js`)
    'alert', 'confirm', 'prompt', 'print', 'open', 'close', 'stop', 'focus', 'blur', 'find', 'moveTo', 'moveBy', 'resizeTo', 'resizeBy',
    'captureEvents', 'releaseEvents', 'BarProp', 'locationbar', 'menubar', 'personalbar', 'scrollbars', 'statusbar', 'toolbar',
    'status', 'opener', 'originAgentCluster', 'clientInformation', 'event', 'IdleDeadline', 'requestIdleCallback', 'cancelIdleCallback',
    'Navigator', 'PluginArray', 'MimeTypeArray', 'ScreenOrientation', 'PerformanceTiming', 'PerformanceNavigation',
    'PerformanceNavigationTiming', 'CustomElementRegistry', 'ElementInternals', 'CustomStateSet', 'ValidityState', 'History', 'Location', // E108-M2: `window.js`
    'frameElement', 'name', 'length', 'closed']; // E99-M3: the window's own (`frames.js`)
  for (const k of WINDOW_ONLY) Reflect.deleteProperty(g, k);
  for (const k of Object.getOwnPropertyNames(g)) {
    if (/^(HTML|SVG|on)/.test(k)) Reflect.deleteProperty(g, k);
  }

  // Interface objects: not constructible, with the usual prototype chain.
  function iface(name, parent) {
    const f = function () { throw new TypeError('Illegal constructor'); };
    defineProperty(f, 'name', { value: name, configurable: true });
    const proto = Object.create(parent ? parent.prototype : Object.prototype);
    defineProperty(proto, 'constructor', { value: f, writable: true, configurable: true });
    defineProperty(proto, Symbol.toStringTag, { value: name, configurable: true });
    defineProperty(f, 'prototype', { value: proto });
    if (parent) Object.setPrototypeOf(f, parent);
    defineProperty(g, name, { value: f, writable: true, configurable: true });
    return f;
  }
  const getter = (proto, k, get) =>
    defineProperty(proto, k, { get, enumerable: true, configurable: true });
  const method = (proto, k, value) =>
    defineProperty(proto, k, { value, writable: true, enumerable: true, configurable: true });

  const WorkerGlobalScope = iface('WorkerGlobalScope', EventTarget);
  const DedicatedWorkerGlobalScope = iface('DedicatedWorkerGlobalScope', WorkerGlobalScope);
  const WorkerLocation = iface('WorkerLocation', null);
  const WorkerNavigator = iface('WorkerNavigator', null);
  const WGS = WorkerGlobalScope.prototype;
  getter(WGS, 'fonts', () => fonts);
  const DWGS = DedicatedWorkerGlobalScope.prototype;
  Object.setPrototypeOf(g, DWGS);

  // `location`: the worker's URL, one object for the worker's lifetime.
  const url = new URL(native.href);
  const location = Object.create(WorkerLocation.prototype);
  for (const k of ['href', 'origin', 'protocol', 'host', 'hostname', 'port', 'pathname', 'search', 'hash']) {
    getter(WorkerLocation.prototype, k, function () { return url[k]; });
  }
  method(WorkerLocation.prototype, 'toString', function toString() { return url.href; });
  getter(WGS, 'location', () => location);

  // `navigator`: the members the window's has, as a WorkerNavigator.
  const navigator = g.navigator;
  for (const k of ['cookieEnabled', 'doNotTrack', 'javaEnabled', 'maxTouchPoints', 'mimeTypes', 'pdfViewerEnabled', 'plugins',
    'productSub', 'sendBeacon', 'userActivation', 'vendor', 'vendorSub', 'webdriver']) Reflect.deleteProperty(navigator, k);
  Reflect.deleteProperty(g, 'navigator');
  Object.setPrototypeOf(navigator, WorkerNavigator.prototype);
  getter(WGS, 'navigator', () => navigator);
  Reflect.deleteProperty(g, 'self');
  getter(WGS, 'self', () => g);
  getter(DWGS, 'name', () => native.name);

  method(WGS, 'importScripts', function importScripts() {
    native.importScripts(...arguments);
  });
  const messages = native.private.get(g); // of `message.js`
  method(DWGS, 'postMessage', function postMessage(message, options) {
    if (arguments.length < 1) {
      throw new TypeError("Failed to execute 'postMessage' on 'DedicatedWorkerGlobalScope': 1 argument required, but only 0 present.");
    }
    const m = messages.seal(message, options); // E161-M1
    native.postMessage(m.sent);
    m.start();
  });
  method(DWGS, 'close', function close() { native.close(); });

  // A string handler is evaluated as global code when the timer fires.
  // shortcut: worker only (the window's timers ignore strings), move it to
  // `dom::timer` when a page needs it.
  for (const k of ['setTimeout', 'setInterval']) {
    const timer = g[k];
    method(g, k, function (handler, ...rest) {
      const f = typeof handler === 'function' ? handler : () => (0, eval)(String(handler));
      return timer.call(g, f, ...rest);
    });
  }

  // Event handler attributes. The loop's own events call the handler itself
  // (after the listeners), so `onerror` gets its five arguments.
  const handlers = Object.create(null);
  let hidden = false;
  const handler = (proto, n) => defineProperty(proto, 'on' + n, {
    get() { return hidden ? null : handlers[n] || null; },
    set(v) { handlers[n] = typeof v === 'function' || (typeof v === 'object' && v !== null) ? v : null; },
    enumerable: true,
    configurable: true,
  });
  for (const n of ['error', 'languagechange', 'offline', 'online', 'rejectionhandled', 'unhandledrejection']) {
    handler(WGS, n);
  }
  handler(DWGS, 'message');
  handler(DWGS, 'messageerror');

  function fire(ev, args) {
    hidden = true;
    try {
      dispatch.call(g, ev);
    } finally {
      hidden = false;
    }
    const h = handlers[ev.type];
    if (typeof h !== 'function') return undefined;
    try {
      return args ? h.apply(g, args) : h.call(g, ev);
    } catch (e) {
      native.report(e);
      return undefined;
    }
  }

  return {
    message(sent) {
      const m = messages.open(sent);
      const ev = new MessageEvent(m ? 'message' : 'messageerror', { ports: m ? m.ports : [] });
      if (m) ev.__sf_data = m.data; // `undefined` stays undefined (the init dictionary would make it null)
      fire(ev);
    },
    // Whether the worker canceled the error (`preventDefault()` or
    // `onerror` returning true).
    error(message, filename, lineno, colno, error) {
      const ev = new ErrorEvent('error', { message, filename, lineno, colno, error, cancelable: true });
      const r = fire(ev, [message, filename, lineno, colno, error]);
      return ev.defaultPrevented || r === true;
    },
    // Whether the worker canceled it: `unhandledrejection` or `rejectionhandled`.
    rejection(type, promise, reason) {
      const cancelable = type === 'unhandledrejection';
      const ev = new PromiseRejectionEvent(type, { promise, reason, cancelable });
      const r = fire(ev);
      return ev.defaultPrevented || r === false;
    },
  };
})
