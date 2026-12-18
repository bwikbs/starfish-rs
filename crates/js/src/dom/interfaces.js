// E107-M4: DOM interface objects, DOMException and the Event family.
// Evaluated once per script context by `interfaces::install` (Rust), which
// passes the `Node` class, the main `document` and a few natives, and stores
// the returned interface objects so `wrap_node` can give each node the
// prototype of its interface. Event state lives in non-enumerable `__sf_*`
// own properties that the Rust dispatcher (`event.rs`) reads and writes.
(function (Node, doc, native) {
  'use strict';
  const g = globalThis;
  const defineProperty = Object.defineProperty;
  const setPrototypeOf = Object.setPrototypeOf;
  const hide = (o, k, v) => defineProperty(o, k, { value: v, writable: true, configurable: true });
  const expose = (name, v) => defineProperty(g, name, { value: v, writable: true, configurable: true });
  const str = (v) => {
    if (typeof v === 'symbol') throw new TypeError('Cannot convert a Symbol value to a string');
    return String(v);
  };
  const ifaces = {};
  const impls = {};

  // An interface object: `impl(newTarget, args)` builds the instance (no impl
  // → "Illegal constructor"); calling it without `new` always throws.
  function iface(name, parent, impl, length) {
    const f = function () {
      if (new.target === undefined || !impl) throw new TypeError('Illegal constructor');
      return impl(new.target, arguments);
    };
    defineProperty(f, 'name', { value: name, configurable: true });
    defineProperty(f, 'length', { value: length || 0, configurable: true });
    const proto = Object.create(parent ? parent.prototype : Object.prototype);
    defineProperty(proto, 'constructor', { value: f, writable: true, configurable: true });
    defineProperty(proto, Symbol.toStringTag, { value: name, configurable: true });
    defineProperty(f, 'prototype', { value: proto, writable: false });
    if (parent) setPrototypeOf(f, parent);
    expose(name, f);
    ifaces[name] = f;
    impls[name] = impl;
    return f;
  }
  function getters(proto, names, read) {
    for (const k of names) {
      defineProperty(proto, k, { get: function () { return read(this, k); }, enumerable: true, configurable: true });
    }
  }
  function methods(proto, obj) {
    for (const k of Object.keys(obj)) {
      defineProperty(proto, k, { value: obj[k], writable: true, enumerable: true, configurable: true });
    }
  }
  function constants(targets, obj) {
    for (const k of Object.keys(obj)) {
      for (const t of targets) defineProperty(t, k, { value: obj[k], enumerable: true });
    }
  }
  function protoOf(o, nt) {
    setPrototypeOf(o, nt.prototype);
    return o;
  }

  // --- EventTarget / Node tree ---
  const EventTarget = iface('EventTarget', null, (nt) => Object.create(nt.prototype), 0);
  methods(EventTarget.prototype, {
    addEventListener: native.addEventListener,
    removeEventListener: native.removeEventListener,
    dispatchEvent: native.dispatchEvent,
  });
  setPrototypeOf(Node, EventTarget);
  setPrototypeOf(Node.prototype, EventTarget.prototype);
  defineProperty(Node.prototype, Symbol.toStringTag, { value: 'Node', configurable: true });
  ifaces.Node = Node;
  constants([Node, Node.prototype], {
    ELEMENT_NODE: 1, ATTRIBUTE_NODE: 2, TEXT_NODE: 3, CDATA_SECTION_NODE: 4,
    ENTITY_REFERENCE_NODE: 5, ENTITY_NODE: 6, PROCESSING_INSTRUCTION_NODE: 7,
    COMMENT_NODE: 8, DOCUMENT_NODE: 9, DOCUMENT_TYPE_NODE: 10,
    DOCUMENT_FRAGMENT_NODE: 11, NOTATION_NODE: 12,
    DOCUMENT_POSITION_DISCONNECTED: 1, DOCUMENT_POSITION_PRECEDING: 2,
    DOCUMENT_POSITION_FOLLOWING: 4, DOCUMENT_POSITION_CONTAINS: 8,
    DOCUMENT_POSITION_CONTAINED_BY: 16, DOCUMENT_POSITION_IMPLEMENTATION_SPECIFIC: 32,
  });

  const P = Node.prototype;
  const { createDocumentFragment, createTextNode } = P;
  const Document = iface('Document', Node);
  iface('HTMLDocument', Document);
  iface('XMLDocument', Document);
  const DocumentFragment = iface('DocumentFragment', Node,
    (nt) => protoOf(createDocumentFragment.call(doc), nt), 0);
  iface('ShadowRoot', DocumentFragment);
  iface('DocumentType', Node);
  iface('Attr', Node);
  iface('MutationRecord'); // E108-M2
  const CharacterData = iface('CharacterData', Node);
  const Text = iface('Text', CharacterData,
    (nt, a) => protoOf(createTextNode.call(doc, a[0] === undefined ? '' : str(a[0])), nt), 0);
  iface('CDATASection', Text);
  iface('ProcessingInstruction', CharacterData);
  iface('Comment', CharacterData,
    (nt, a) => protoOf(Document.prototype.createComment.call(doc, a[0] === undefined ? '' : str(a[0])), nt), 0);
  const Element = iface('Element', Node);
  const HTMLElement = iface('HTMLElement', Element, (nt) => protoOf(native.constructCustom(nt), nt), 0);
  const SVGElement = iface('SVGElement', Element);
  iface('HTMLMediaElement', HTMLElement);
  iface('SVGGraphicsElement', SVGElement);
  iface('SVGSVGElement', ifaces.SVGGraphicsElement);
  iface('MathMLElement', Element);
  // The HTML element interfaces (`interfaces.rs` `HTML_INTERFACES`).
  for (const n of native.htmlInterfaces) {
    if (!ifaces[n]) iface(n, n === 'HTMLVideoElement' || n === 'HTMLAudioElement' ? ifaces.HTMLMediaElement : HTMLElement);
  }
  for (const n of ['NodeList', 'HTMLCollection', 'NamedNodeMap', 'DOMTokenList', 'DOMStringMap', 'CSSStyleDeclaration', 'DOMImplementation', 'HTMLFormControlsCollection', 'HTMLOptionsCollection', 'RadioNodeList']) {
    iface(n, n === 'HTMLFormControlsCollection' || n === 'HTMLOptionsCollection' ? ifaces.HTMLCollection : n === 'RadioNodeList' ? ifaces.NodeList : null);
  }
  iface('Window', EventTarget);
  // Window named properties (HTML §7.2.2.3): an unresolved global names the
  // element with that id (`test1` for `<div id=test1>`), below `window`'s own
  // properties like WindowProperties in browsers.
  // shortcut: ids only (no `name` of form / img / embed / object), add them
  // when a page relies on it.
  const byId = P.getElementById;
  const named = (k) => (typeof k === 'string' && k !== '' ? byId.call(doc, k) : null);
  setPrototypeOf(ifaces.Window.prototype, new Proxy(Object.create(EventTarget.prototype), {
    has(t, k) { return Reflect.has(t, k) || named(k) !== null; },
    get(t, k, r) {
      if (Reflect.has(t, k)) return Reflect.get(t, k, r);
      const e = named(k);
      return e === null ? undefined : e;
    },
  }));
  // [Unscopable] ChildNode / ParentNode members.
  const unscopables = (proto, names) => defineProperty(proto, Symbol.unscopables, {
    value: Object.assign(Object.create(null), ...names.map((n) => ({ [n]: true }))), configurable: true });
  const childNode = ['after', 'before', 'remove', 'replaceWith'];
  const parentNode = ['append', 'prepend', 'replaceChildren'];
  unscopables(Element.prototype, [...childNode, ...parentNode, 'slot']);
  unscopables(CharacterData.prototype, childNode);
  unscopables(ifaces.DocumentType.prototype, childNode);
  unscopables(Document.prototype, parentNode);
  unscopables(DocumentFragment.prototype, parentNode);
  // Class names for the Rust-side interfaces (`Object.prototype.toString`).
  for (const n of ['TreeWalker', 'NodeIterator', 'Range', 'MutationObserver', 'XMLHttpRequest', 'URL', 'URLSearchParams', 'FormData',
    'AbortController', 'AbortSignal', 'DOMParser', 'XMLSerializer']) {
    const C = g[n];
    if (typeof C === 'function' && C.prototype) {
      defineProperty(C.prototype, Symbol.toStringTag, { value: n, configurable: true });
    }
  }

  // --- DOMException ---
  const names = ['', 'IndexSizeError', 'DOMStringSizeError', 'HierarchyRequestError',
    'WrongDocumentError', 'InvalidCharacterError', 'NoDataAllowedError',
    'NoModificationAllowedError', 'NotFoundError', 'NotSupportedError',
    'InUseAttributeError', 'InvalidStateError', 'SyntaxError', 'InvalidModificationError',
    'NamespaceError', 'InvalidAccessError', 'ValidationError', 'TypeMismatchError',
    'SecurityError', 'NetworkError', 'AbortError', 'URLMismatchError',
    'QuotaExceededError', 'TimeoutError', 'InvalidNodeTypeError', 'DataCloneError'];
  const legacy = ['', 'INDEX_SIZE_ERR', 'DOMSTRING_SIZE_ERR', 'HIERARCHY_REQUEST_ERR',
    'WRONG_DOCUMENT_ERR', 'INVALID_CHARACTER_ERR', 'NO_DATA_ALLOWED_ERR',
    'NO_MODIFICATION_ALLOWED_ERR', 'NOT_FOUND_ERR', 'NOT_SUPPORTED_ERR',
    'INUSE_ATTRIBUTE_ERR', 'INVALID_STATE_ERR', 'SYNTAX_ERR', 'INVALID_MODIFICATION_ERR',
    'NAMESPACE_ERR', 'INVALID_ACCESS_ERR', 'VALIDATION_ERR', 'TYPE_MISMATCH_ERR',
    'SECURITY_ERR', 'NETWORK_ERR', 'ABORT_ERR', 'URL_MISMATCH_ERR', 'QUOTA_EXCEEDED_ERR',
    'TIMEOUT_ERR', 'INVALID_NODE_TYPE_ERR', 'DATA_CLONE_ERR'];
  const DOMException = iface('DOMException', null, (nt, a) => {
    const o = Object.create(nt.prototype);
    hide(o, '__sf_message', a[0] === undefined ? '' : str(a[0]));
    hide(o, '__sf_name', a[1] === undefined ? 'Error' : str(a[1]));
    return o;
  }, 0);
  setPrototypeOf(DOMException.prototype, Error.prototype);
  getters(DOMException.prototype, ['name', 'message', 'code'], (o, k) => {
    if (k === 'code') {
      const i = names.indexOf(o.__sf_name);
      return i > 0 ? i : 0;
    }
    return o['__sf_' + k];
  });
  const codes = {};
  legacy.forEach((k, i) => { if (i) codes[k] = i; });
  constants([DOMException, DOMException.prototype], codes);

  // --- Event family ---
  const dict = (init) => {
    if (init === undefined || init === null) return {};
    if (typeof init !== 'object' && typeof init !== 'function') throw new TypeError('The event init is not an object');
    return init;
  };
  const isTrusted = function () { return this.__sf_trusted; };
  function eventState(o, type, init) {
    hide(o, '__sf_type', type);
    hide(o, '__sf_bubbles', !!init.bubbles);
    hide(o, '__sf_cancelable', !!init.cancelable);
    hide(o, '__sf_composed', !!init.composed);
    for (const k of ['target', 'current']) hide(o, '__sf_' + k, null);
    hide(o, '__sf_phase', 0);
    for (const k of ['stop', 'imm', 'canceled', 'passive', 'dispatch', 'trusted']) hide(o, '__sf_' + k, false);
    hide(o, '__sf_init', true);
    hide(o, '__sf_path', []);
    hide(o, '__sf_ts', g.performance && g.performance.now ? g.performance.now() : 0);
    defineProperty(o, 'isTrusted', { get: isTrusted, enumerable: true });
  }
  const Event = iface('Event', null, (nt, a) => {
    if (a.length < 1) throw new TypeError("Failed to construct 'Event': 1 argument required");
    const o = Object.create(nt.prototype);
    eventState(o, str(a[0]), dict(a[1]));
    return o;
  }, 1);
  const phases = { NONE: 0, CAPTURING_PHASE: 1, AT_TARGET: 2, BUBBLING_PHASE: 3 };
  constants([Event, Event.prototype], phases);
  const evMap = { type: 'type', target: 'target', currentTarget: 'current', srcElement: 'target',
    eventPhase: 'phase', bubbles: 'bubbles', cancelable: 'cancelable', composed: 'composed',
    defaultPrevented: 'canceled', timeStamp: 'ts' };
  getters(Event.prototype, Object.keys(evMap), (o, k) => o['__sf_' + evMap[k]]);
  const cancel = (o) => { if (o.__sf_cancelable && !o.__sf_passive) o.__sf_canceled = true; };
  defineProperty(Event.prototype, 'cancelBubble', {
    get() { return this.__sf_stop; },
    set(v) { if (v) this.__sf_stop = true; },
    enumerable: true, configurable: true,
  });
  defineProperty(Event.prototype, 'returnValue', {
    get() { return !this.__sf_canceled; },
    set(v) { if (!v) cancel(this); },
    enumerable: true, configurable: true,
  });
  methods(Event.prototype, {
    // E112-M4: DOM §2.3 composedPath(): what is inside a closed shadow tree
    // that `currentTarget` is not in stays hidden.
    composedPath() {
      if (!this.__sf_dispatch) return [];
      const path = this.__sf_path, flags = this.__sf_pathflags || [];
      const closedRoot = (i) => flags[i] & 1, closedSlot = (i) => flags[i] & 2;
      const current = this.__sf_current;
      let at = path.length - 1, level = 0;
      for (; at >= 0; at--) {
        if (closedRoot(at)) level++;
        if (path[at] === current) break;
        if (closedSlot(at)) level--;
      }
      if (at < 0) return path.slice();
      const out = [current];
      for (let i = at - 1, cur = level, max = level; i >= 0; i--) {
        if (closedRoot(i)) cur++;
        if (cur <= max) out.unshift(path[i]);
        if (closedSlot(i)) { cur--; if (cur < max) max = cur; }
      }
      for (let i = at + 1, cur = level, max = level; i < path.length; i++) {
        if (closedSlot(i)) cur++;
        if (cur <= max) out.push(path[i]);
        if (closedRoot(i)) { cur--; if (cur < max) max = cur; }
      }
      return out;
    },
    stopPropagation() { this.__sf_stop = true; },
    stopImmediatePropagation() { this.__sf_stop = true; this.__sf_imm = true; },
    preventDefault() { cancel(this); },
    initEvent(type, bubbles, cancelable) {
      if (arguments.length < 1) throw new TypeError("Failed to execute 'initEvent': 1 argument required");
      if (this.__sf_dispatch) return;
      this.__sf_init = true;
      this.__sf_stop = this.__sf_imm = this.__sf_canceled = false;
      this.__sf_target = null;
      this.__sf_type = str(type);
      this.__sf_bubbles = !!bubbles;
      this.__sf_cancelable = !!cancelable;
    },
  });

  // `fields`: [name, default]; the default's type picks the init conversion.
  function eventIface(name, parent, fields, extra) {
    const parentImpl = impls[parent.name];
    const C = iface(name, parent, (nt, a) => {
      const o = parentImpl(nt, a);
      const init = dict(a[1]);
      for (const [k, d] of fields) {
        const v = init[k];
        hide(o, '__sf_' + k, v === undefined ? d
          : typeof d === 'number' ? Number(v)
          : typeof d === 'boolean' ? !!v
          : typeof d === 'string' ? str(v) : v);
      }
      return o;
    }, 1);
    getters(C.prototype, fields.map((f) => f[0]), (o, k) => o['__sf_' + k]);
    if (extra) methods(C.prototype, extra);
    return C;
  }
  const initEvent = Event.prototype.initEvent;
  const initWith = (o, a, keys) => {
    initEvent.call(o, a[0], a[1], a[2]);
    keys.forEach((k, i) => { if (a[3 + i] !== undefined) o['__sf_' + k] = a[3 + i]; });
  };
  eventIface('CustomEvent', Event, [['detail', null]], {
    initCustomEvent(type, bubbles, cancelable, detail) {
      if (arguments.length < 1) throw new TypeError("Failed to execute 'initCustomEvent': 1 argument required");
      if (this.__sf_dispatch) return;
      initWith(this, arguments, ['detail']);
    },
  });
  const UIEvent = eventIface('UIEvent', Event, [['view', null], ['detail', 0], ['which', 0]], {
    initUIEvent(type, bubbles, cancelable, view, detail) {
      if (arguments.length < 1) throw new TypeError("Failed to execute 'initUIEvent': 1 argument required");
      if (this.__sf_dispatch) return;
      initWith(this, arguments, ['view', 'detail']);
    },
  });
  const mods = [['ctrlKey', false], ['shiftKey', false], ['altKey', false], ['metaKey', false]];
  const modifierState = {
    getModifierState(key) {
      const k = { Control: 'ctrlKey', Shift: 'shiftKey', Alt: 'altKey', Meta: 'metaKey' }[key];
      return k ? this['__sf_' + k] : false;
    },
  };
  const MouseEvent = eventIface('MouseEvent', UIEvent, [['screenX', 0], ['screenY', 0],
    ['clientX', 0], ['clientY', 0], ...mods, ['button', 0], ['buttons', 0],
    ['relatedTarget', null], ['movementX', 0], ['movementY', 0]], Object.assign({
    initMouseEvent(type, bubbles, cancelable, view, detail, screenX, screenY, clientX, clientY,
      ctrlKey, altKey, shiftKey, metaKey, button, relatedTarget) {
      if (arguments.length < 1) throw new TypeError("Failed to execute 'initMouseEvent': 1 argument required");
      if (this.__sf_dispatch) return;
      initWith(this, arguments, ['view', 'detail', 'screenX', 'screenY', 'clientX', 'clientY',
        'ctrlKey', 'altKey', 'shiftKey', 'metaKey', 'button', 'relatedTarget']);
    },
  }, modifierState));
  // x / y / pageX / pageY / offsetX / offsetY alias the client coordinates
  // (the page never scrolls for scripts; see globals `pageXOffset`).
  for (const [k, from] of [['x', 'clientX'], ['y', 'clientY'], ['pageX', 'clientX'], ['pageY', 'clientY'], ['offsetX', 'clientX'], ['offsetY', 'clientY']]) {
    defineProperty(MouseEvent.prototype, k, { get() { return this['__sf_' + from]; }, enumerable: true, configurable: true });
  }
  const KeyboardEvent = eventIface('KeyboardEvent', UIEvent, [['key', ''], ['code', ''],
    ['location', 0], ...mods, ['repeat', false], ['isComposing', false], ['charCode', 0],
    ['keyCode', 0]], modifierState);
  constants([KeyboardEvent, KeyboardEvent.prototype], { DOM_KEY_LOCATION_STANDARD: 0,
    DOM_KEY_LOCATION_LEFT: 1, DOM_KEY_LOCATION_RIGHT: 2, DOM_KEY_LOCATION_NUMPAD: 3 });
  eventIface('FocusEvent', UIEvent, [['relatedTarget', null]]);
  eventIface('InputEvent', UIEvent, [['data', null], ['inputType', ''], ['isComposing', false], ['dataTransfer', null]]);
  eventIface('CompositionEvent', UIEvent, [['data', '']]);
  const WheelEvent = eventIface('WheelEvent', MouseEvent, [['deltaX', 0], ['deltaY', 0], ['deltaZ', 0], ['deltaMode', 0]]);
  constants([WheelEvent, WheelEvent.prototype], { DOM_DELTA_PIXEL: 0, DOM_DELTA_LINE: 1, DOM_DELTA_PAGE: 2 });
  eventIface('PointerEvent', MouseEvent, [['pointerId', 0], ['width', 1], ['height', 1],
    ['pressure', 0], ['tangentialPressure', 0], ['tiltX', 0], ['tiltY', 0], ['twist', 0],
    ['pointerType', ''], ['isPrimary', false]]);
  eventIface('DragEvent', MouseEvent, [['dataTransfer', null]]);
  eventIface('ErrorEvent', Event, [['message', ''], ['filename', ''], ['lineno', 0], ['colno', 0], ['error', null]]);
  eventIface('SecurityPolicyViolationEvent', Event, [['documentURI', ''], ['referrer', ''], ['blockedURI', ''], ['effectiveDirective', ''], ['violatedDirective', ''], ['originalPolicy', ''], ['sourceFile', ''], ['sample', ''], ['disposition', 'enforce'], ['statusCode', 0], ['lineNumber', 0], ['columnNumber', 0]]); // E102-M5
  eventIface('PromiseRejectionEvent', Event, [['promise', null], ['reason', undefined]]);
  eventIface('ProgressEvent', Event, [['lengthComputable', false], ['loaded', 0], ['total', 0]]);
  eventIface('HashChangeEvent', Event, [['oldURL', ''], ['newURL', '']]);
  eventIface('PopStateEvent', Event, [['state', null]]);
  eventIface('PageTransitionEvent', Event, [['persisted', false]]);
  eventIface('MessageEvent', Event, [['data', null], ['origin', ''], ['lastEventId', ''], ['source', null], ['ports', []]]);
  eventIface('CloseEvent', Event, [['wasClean', false], ['code', 0], ['reason', '']]); // E102-M2
  eventIface('StorageEvent', Event, [['key', null], ['oldValue', null], ['newValue', null], ['url', ''], ['storageArea', null]]);
  eventIface('AnimationEvent', Event, [['animationName', ''], ['elapsedTime', 0], ['pseudoElement', '']]);
  eventIface('AnimationPlaybackEvent', Event, [['currentTime', null], ['timelineTime', null]]); // E100-M4
  eventIface('TransitionEvent', Event, [['propertyName', ''], ['elapsedTime', 0], ['pseudoElement', '']]);
  eventIface('SubmitEvent', Event, [['submitter', null]]);
  eventIface('ToggleEvent', Event, [['oldState', ''], ['newState', ''], ['source', null]]); // E108-M5: source
  eventIface('BeforeUnloadEvent', Event, []);
  eventIface('ClipboardEvent', Event, [['clipboardData', null]]);

  // `document.createEvent(interface)` (DOM §4.5 legacy names); `initEvent` arms it.
  const legacyEvents = { beforeunloadevent: 'BeforeUnloadEvent', compositionevent: 'CompositionEvent',
    customevent: 'CustomEvent', dragevent: 'DragEvent', event: 'Event', events: 'Event',
    focusevent: 'FocusEvent', hashchangeevent: 'HashChangeEvent', htmlevents: 'Event',
    keyboardevent: 'KeyboardEvent', messageevent: 'MessageEvent', mouseevent: 'MouseEvent',
    mouseevents: 'MouseEvent', storageevent: 'StorageEvent', svgevents: 'Event',
    textevent: 'CompositionEvent', uievent: 'UIEvent', uievents: 'UIEvent' };
  methods(Document.prototype, {
    createEvent(name) {
      if (arguments.length < 1) throw new TypeError("Failed to execute 'createEvent': 1 argument required");
      const C = ifaces[legacyEvents[str(name).toLowerCase()]];
      if (!C) throw new DOMException('The provided event type is not supported.', 'NotSupportedError');
      const o = impls[C.name](C, ['']);
      o.__sf_init = false;
      return o;
    },
  });

  // E111-M2: `document.all` (HTML §2.7.2): every element in tree order,
  // indexed, named (an `id`, or the `name` of the elements that have one)
  // and callable.
  // shortcut: it is not falsy and `typeof` says "function" — [[IsHTMLDDA]]
  // needs the engine; add it there if a page tests `if (document.all)`. A
  // name matching several elements gives a static collection, not a live one.
  {
    const HTMLAllCollection = iface('HTMLAllCollection');
    const withName = new Set(['a', 'button', 'embed', 'form', 'frame', 'frameset', 'iframe', 'img', 'input', 'map', 'meta', 'object', 'select', 'textarea']);
    const isIndex = (k) => /^(0|[1-9][0-9]*)$/.test(k) && Number(k) < 4294967295;
    const docOf = (o) => {
      const d = o && o.__sf_all;
      if (!d) throw new TypeError('Illegal invocation');
      return d;
    };
    const elements = (d) => d.getElementsByTagName('*');
    const named = (d, name) => name === '' ? [] : Array.from(elements(d)).filter((e) => e.id === name
      || withName.has(e.localName) && e.namespaceURI === 'http://www.w3.org/1999/xhtml' && e.getAttribute('name') === name);
    const one = (list) => {
      if (list.length < 2) return list.length ? list[0] : null;
      const c = Object.create(ifaces.HTMLCollection.prototype);
      list.forEach((e, i) => defineProperty(c, i, { value: e, enumerable: true }));
      defineProperty(c, 'length', { value: list.length });
      return c;
    };
    const lookup = (d, k) => isIndex(k) ? elements(d)[Number(k)] || null : one(named(d, k));
    // An optional argument: `undefined` is no argument.
    function item(...args) {
      const d = docOf(this);
      return args[0] === undefined ? null : lookup(d, str(args[0]));
    }
    methods(HTMLAllCollection.prototype, {
      item,
      namedItem(name) {
        if (arguments.length < 1) throw new TypeError("Failed to execute 'namedItem': 1 argument required");
        return one(named(docOf(this), str(name)));
      },
    });
    defineProperty(HTMLAllCollection.prototype, 'length', {
      get() { return elements(docOf(this)).length; }, configurable: true, enumerable: true,
    });
    const alls = new WeakMap();
    defineProperty(Document.prototype, 'all', {
      get() {
        let all = alls.get(this);
        if (!all) {
          const t = () => {};
          delete t.length;
          delete t.name;
          setPrototypeOf(t, HTMLAllCollection.prototype);
          hide(t, '__sf_all', this);
          all = new Proxy(t, {
            get: (t, k, r) => typeof k === 'symbol' || k in t ? Reflect.get(t, k, r) : lookup(this, k) || undefined,
            has: (t, k) => typeof k === 'symbol' || k in t ? Reflect.has(t, k) : lookup(this, k) !== null,
            apply: (t, self, args) => item.apply(all, args),
          });
          alls.set(this, all);
        }
        return all;
      },
      configurable: true, enumerable: true,
    });
  }

  // E101-M6: the script view of a `<select>`'s choice.
  // shortcut: selectedness is the `selected` attribute (what paint, form
  // submission and the popup read), so `option.selected` and
  // `defaultSelected` are one flag; split them when a page resets a form
  // or reads `defaultSelected` after a pick. (So a drop-down with nothing
  // selected reports its first option, never -1.)
  {
    const S = ifaces.HTMLSelectElement.prototype, O = ifaces.HTMLOptionElement.prototype;
    const opts = (s) => Array.from(s.querySelectorAll('option'));
    const list = (s) => s.hasAttribute('multiple') || parseInt(s.getAttribute('size')) > 1;
    const index = (s) => {
      const o = opts(s), i = o.findIndex((x) => x.hasAttribute('selected'));
      return i >= 0 || list(s) || !o.length ? i : 0;
    };
    const pick = (s, o) => {
      for (const x of opts(s)) x === o ? x.setAttribute('selected', '') : x.removeAttribute('selected');
    };
    const prop = (p, k, get, set) => defineProperty(p, k, { get, set, enumerable: true, configurable: true });
    prop(S, 'options', function () { return this.querySelectorAll('option'); });
    prop(S, 'length', function () { return opts(this).length; });
    prop(S, 'selectedIndex', function () { return index(this); }, function (i) { pick(this, opts(this)[i]); });
    prop(S, 'selectedOptions', function () {
      const i = index(this);
      return opts(this).filter((x, j) => x.hasAttribute('selected') || j === i);
    });
    prop(S, 'value', function () { const o = opts(this)[index(this)]; return o ? o.value : ''; },
      function (v) { pick(this, opts(this).find((o) => o.value === String(v))); });
    prop(O, 'selected', function () {
      const s = this.closest('select');
      return this.hasAttribute('selected') || (!!s && opts(s)[index(s)] === this);
    }, function (v) {
      const s = this.closest('select');
      if (v && s && !list(s)) pick(s, this);
      else if (v) this.setAttribute('selected', '');
      else this.removeAttribute('selected');
    });
  }

  // E108-M2: the members the Rust `Node` class has for some nodes only go to the
  // interfaces that have them, so that `'value' in div` is false and an inline
  // handler finds `action` on its form.
  {
    const parent = ['Document', 'DocumentFragment', 'Element'];
    const child = ['Element', 'CharacterData', 'DocumentType'];
    const html = (...tags) => tags.map((t) => 'HTML' + t + 'Element');
    const validated = html('Button', 'FieldSet', 'Input', 'Object', 'Output', 'Select', 'TextArea');
    const homes = {
      Document: ['activeElement', 'body', 'characterSet', 'charset', 'compatMode', 'cookie', 'createDocumentFragment',
        'createElement', 'createNodeIterator', 'createRange', 'createTextNode', 'createTreeWalker', 'currentScript',
        'defaultView', 'doctype', 'documentElement', 'getElementsByName', 'hasFocus', 'head', 'implementation',
        'inputEncoding', 'location'],
      'Document DocumentFragment': ['getElementById'],
      'Document ShadowRoot': ['styleSheets'],
      [parent.join(' ')]: ['append', 'prepend', 'replaceChildren', 'children', 'childElementCount', 'firstElementChild',
        'lastElementChild', 'querySelector', 'querySelectorAll'],
      'Document Element': ['getElementsByClassName', 'getElementsByTagName'],
      [child.join(' ')]: ['after', 'before', 'remove', 'replaceWith'],
      'Element CharacterData': ['nextElementSibling', 'previousElementSibling'],
      'Element Text': ['assignedSlot'],
      'Element ShadowRoot': ['innerHTML'],
      ShadowRoot: ['host', 'mode', 'slotAssignment'], // E108-M5, E112-M1
      DocumentType: ['publicId', 'systemId'],
      Element: ['attributes', 'attachShadow', 'className', 'clientHeight', 'clientWidth', 'closest', 'getAttribute',
        'getAttributeNames', 'hasAttribute', 'id', 'insertAdjacentElement', 'insertAdjacentHTML', 'insertAdjacentText',
        'matches', 'outerHTML', 'removeAttribute', 'scrollHeight', 'scrollWidth', 'setAttribute', 'shadowRoot', 'tagName',
        'toggleAttribute'],
      'HTMLElement SVGElement MathMLElement': ['dataset', 'style', 'blur', 'focus'],
      'Document HTMLElement': ['title'],
      HTMLElement: ['offsetHeight', 'offsetLeft', 'offsetParent', 'offsetTop', 'offsetWidth', 'showPopover', 'hidePopover',
        'togglePopover'],
      HTMLSlotElement: ['assignedElements', 'assignedNodes', 'assign'],
      HTMLTemplateElement: ['content'],
      HTMLCanvasElement: ['getContext'],
      HTMLFormElement: ['action', 'elements'],
      HTMLInputElement: ['checked'],
      [html('Button', 'FieldSet', 'Input', 'OptGroup', 'Option', 'Select', 'TextArea', 'Link').join(' ')]: ['disabled'],
      [html('Image', 'Canvas', 'Video', 'IFrame', 'Embed', 'Object', 'Input', 'Source').join(' ')]: ['height', 'width'],
      [html('Anchor', 'Area', 'Link', 'Base').join(' ')]: ['href'],
      [html('Button', 'Form', 'FieldSet', 'IFrame', 'Image', 'Input', 'Map', 'Meta', 'Object', 'Output', 'Param', 'Select',
        'Slot', 'TextArea', 'Embed', 'Frame', 'Anchor').concat('DocumentType').join(' ')]: ['name'],
      [html('Input', 'TextArea').join(' ')]: ['placeholder', 'readOnly'],
      [html('Image', 'Script', 'IFrame', 'Input', 'Embed', 'Video', 'Audio', 'Source', 'Track', 'Frame').join(' ')]: ['src'],
      [html('Anchor', 'Script', 'Option', 'Title').join(' ')]: ['text'],
      [html('Button', 'Input', 'Select', 'TextArea', 'Script', 'Link', 'Source', 'Style', 'OList', 'Embed', 'Object', 'Anchor', 'Output', 'FieldSet').join(' ')]: ['type'],
      [html('Button', 'Input', 'Option', 'Select', 'TextArea', 'Output', 'LI', 'Data', 'Param', 'Meter', 'Progress').join(' ')]: ['value'],
      [validated.join(' ')]: ['validity', 'validationMessage', 'willValidate', 'setCustomValidity'],
      [validated.concat('HTMLFormElement').join(' ')]: ['checkValidity', 'reportValidity'],
    };
    const P = Node.prototype;
    for (const [where, names] of Object.entries(homes)) {
      for (const k of names) {
        const d = Object.getOwnPropertyDescriptor(P, k);
        if (!d) continue;
        for (const n of where.split(' ')) {
          const proto = ifaces[n] && ifaces[n].prototype;
          if (proto && !Object.getOwnPropertyDescriptor(proto, k)) defineProperty(proto, k, d);
        }
      }
    }
    for (const names of Object.values(homes)) for (const k of names) delete P[k];
  }

  return ifaces;
})
