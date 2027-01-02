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
  defineProperty(g, 'Node', { enumerable: false });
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
  const Document = iface('Document', Node,
    (nt) => protoOf(doc.implementation.createDocument(null, ''), nt), 0); // E157-M3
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
  // E144-M2: `super()` in a custom element class.
  const html = (name) => (nt) => protoOf(native.constructCustom(nt, name), nt);
  const HTMLElement = iface('HTMLElement', Element, html('HTMLElement'), 0);
  const SVGElement = iface('SVGElement', Element);
  iface('HTMLMediaElement', HTMLElement);
  for (const [n, p] of native.svgInterfaces) iface(n, ifaces[p]); // E117-M1
  iface('MathMLElement', Element);
  // The HTML element interfaces (`interfaces.rs` `HTML_INTERFACES`).
  for (const n of native.htmlInterfaces) {
    if (!ifaces[n]) iface(n, n === 'HTMLVideoElement' || n === 'HTMLAudioElement' ?
      ifaces.HTMLMediaElement : HTMLElement, html(n));
  }
  for (const n of ['NodeList', 'HTMLCollection', 'NamedNodeMap', 'DOMTokenList', 'DOMStringMap', 'CSSStyleDeclaration', 'DOMImplementation', 'HTMLFormControlsCollection', 'HTMLOptionsCollection', 'RadioNodeList']) {
    iface(n, n === 'HTMLFormControlsCollection' || n === 'HTMLOptionsCollection' ? ifaces.HTMLCollection : n === 'RadioNodeList' ? ifaces.NodeList : null);
  }
  iface('Window', EventTarget);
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
  for (const n of ['TreeWalker', 'NodeIterator', 'Range', 'MutationObserver', 'XMLHttpRequest',
    'URL', 'URLSearchParams',
    'AbortController', 'AbortSignal', 'DOMParser', 'XMLSerializer']) {
    const C = g[n];
    if (typeof C === 'function' && C.prototype) {
      defineProperty(C.prototype, Symbol.toStringTag, { value: n, configurable: true });
    }
  }

  // --- DOMException ---
  const { captureStackTrace } = Error;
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
    captureStackTrace(o); // E168-M1
    return o;
  }, 0);
  setPrototypeOf(DOMException.prototype, Error.prototype);
  getters(DOMException.prototype, ['name', 'message', 'code'], (o, k) => {
    if (o === DOMException.prototype) throw new TypeError('Illegal invocation'); // E198-M3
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
  const Event = iface('Event', null, (nt, a) => {
    if (a.length < 1) throw new TypeError("Failed to construct 'Event': 1 argument required");
    const proto = nt.prototype, type = str(a[0]), init = dict(a[1]);
    // E146-M4: made in one go, not a property at a time.
    return native.event(proto, type, !!init.bubbles, !!init.cancelable, !!init.composed,
      g.performance && g.performance.now ? g.performance.now() : 0, isTrusted);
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
        if (k === 'view') aWindow(v, "Failed to construct '" + name + "'");
        if (k === 'elapsedTime' && v !== undefined && !isFinite(Number(v))) {
          throw new TypeError(`Failed to construct '${name}': elapsedTime is not finite.`);
        }
        hide(o, '__sf_' + k, v === undefined ? d
          : typeof d === 'number' ? Number(v)
          : typeof d === 'boolean' ? !!v
          : typeof d === 'string' ? str(v) : v);
      }
      return o;
    }, 1);
    getters(C.prototype, fields.map((f) => f[0]), (o, k) => {
      if (o === C.prototype) throw new TypeError('Illegal invocation'); // E198-M3
      return o['__sf_' + k];
    });
    if (extra) methods(C.prototype, extra);
    return C;
  }
  const initEvent = Event.prototype.initEvent;
  const initWith = (o, a, keys) => {
    initEvent.call(o, a[0], a[1], a[2]);
    keys.forEach((k, i) => { if (a[3 + i] !== undefined) o['__sf_' + k] = a[3 + i]; });
  };
  // E232-M1: `UIEventInit.view`.
  const aWindow = (v, what) => {
    if (v !== undefined && v !== null && !(g.Window && v instanceof g.Window || v.window === v)) throw new TypeError(what + ": member view is not of type Window.");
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
  // x / y are the client coordinates, pageX / pageY those in the page as it is scrolled
  // now (E207-M4); those of a click have their own.
  for (const [k, from, by] of [['x', 'clientX'], ['y', 'clientY'], ['pageX', 'clientX', 'scrollX'], ['pageY', 'clientY', 'scrollY']]) {
    defineProperty(MouseEvent.prototype, k, { get() { return this['__sf_' + from] + (by && g[by] || 0); }, enumerable: true, configurable: true });
  }
  // E157-M7: that of one a script makes comes from its other fields (as Chrome).
  const which = (C, made) => defineProperty(C.prototype, 'which', {
    get() { return this.__sf_trusted ? this.__sf_which : made(this); }, enumerable: true, configurable: true,
  });
  which(MouseEvent, (o) => o.__sf_button + 1);
  const KeyboardEvent = eventIface('KeyboardEvent', UIEvent, [['key', ''], ['code', ''],
    ['location', 0], ...mods, ['repeat', false], ['isComposing', false], ['charCode', 0],
    ['keyCode', 0]], Object.assign({
    initKeyboardEvent(type, bubbles, cancelable, view, key, location, ctrlKey, altKey, shiftKey, metaKey) {
      if (arguments.length < 1) throw new TypeError("Failed to execute 'initKeyboardEvent': 1 argument required");
      if (this.__sf_dispatch) return;
      initWith(this, arguments, ['view', 'key', 'location', 'ctrlKey', 'altKey', 'shiftKey', 'metaKey']);
    },
  }, modifierState));
  which(KeyboardEvent, (o) => o.__sf_which || o.__sf_keyCode);
  constants([KeyboardEvent, KeyboardEvent.prototype], { DOM_KEY_LOCATION_STANDARD: 0,
    DOM_KEY_LOCATION_LEFT: 1, DOM_KEY_LOCATION_RIGHT: 2, DOM_KEY_LOCATION_NUMPAD: 3 });
  eventIface('FocusEvent', UIEvent, [['relatedTarget', null]]);
  eventIface('InputEvent', UIEvent, [['data', null], ['inputType', ''], ['isComposing', false], ['dataTransfer', null]], {
    // E157-M4: a list for as long as the event is on its way (Input Events).
    getTargetRanges() {
      const r = this.__sf_dispatch && this.__sf_targetRange;
      return r ? [new g.StaticRange({ startContainer: r[0], startOffset: r[1], endContainer: r[2], endOffset: r[3] })] : [];
    },
  });
  eventIface('CompositionEvent', UIEvent, [['data', '']]);
  const WheelEvent = eventIface('WheelEvent', MouseEvent, [['deltaX', 0], ['deltaY', 0], ['deltaZ', 0], ['deltaMode', 0]]);
  constants([WheelEvent, WheelEvent.prototype], { DOM_DELTA_PIXEL: 0, DOM_DELTA_LINE: 1, DOM_DELTA_PAGE: 2 });
  // E190-M2: the moves that became this one event. The engine makes an event of each
  // move it hears of, so there is that one.
  // shortcut: it hears of one a frame in a window, and predicts none; have the back end
  // keep all of them when drawing pages look coarse.
  const alone = (e) => {
    const o = Object.create(Object.getPrototypeOf(e), Object.getOwnPropertyDescriptors(e));
    return Object.assign(o, { __sf_bubbles: false, __sf_cancelable: false, __sf_canceled: false, __sf_stop: false,
      __sf_imm: false, __sf_dispatch: false, __sf_current: null, __sf_phase: 0,
      __sf_coalescedEvents: [], __sf_predictedEvents: [] });
  };
  const PointerEvent = eventIface('PointerEvent', MouseEvent, [['pointerId', 0], ['width', 1], ['height', 1],
    ['pressure', 0], ['tangentialPressure', 0], ['tiltX', 0], ['tiltY', 0], ['twist', 0],
    ['pointerType', ''], ['isPrimary', false], ['coalescedEvents', null], ['predictedEvents', null]], {
    getCoalescedEvents() {
      const moves = this.__sf_trusted && (this.type === 'pointermove' || this.type === 'pointerrawupdate');
      if (!this.__sf_coalescedEvents) this.__sf_coalescedEvents = moves ? [alone(this)] : [];
      // What a listener sees of a shadow tree changes on the way.
      if (moves) this.__sf_coalescedEvents.forEach((e) => { e.__sf_target = this.__sf_target; });
      return [...this.__sf_coalescedEvents];
    },
    getPredictedEvents() { return [...this.__sf_predictedEvents || []]; },
  });
  delete PointerEvent.prototype.coalescedEvents;
  delete PointerEvent.prototype.predictedEvents;
  if (!g.isSecureContext) delete PointerEvent.prototype.getCoalescedEvents;
  // E177-M3: Touch Events. The classes are there without a touch screen, too (as Chrome).
  const touchFields = [['screenX', 0], ['screenY', 0], ['clientX', 0], ['clientY', 0], ['pageX', 0], ['pageY', 0],
    ['radiusX', 0], ['radiusY', 0], ['rotationAngle', 0], ['force', 0]];
  const Touch = iface('Touch', null, (nt, a) => {
    const init = a[0];
    if (init === null || typeof init !== 'object') throw new TypeError("Failed to construct 'Touch': 1 argument required, an object");
    if (init.identifier === undefined) throw new TypeError("Failed to construct 'Touch': Required member is undefined: identifier");
    if (!(init.target instanceof EventTarget)) throw new TypeError("Failed to construct 'Touch': member target is not of type EventTarget");
    const o = Object.create(nt.prototype);
    hide(o, '__sf_identifier', init.identifier | 0);
    hide(o, '__sf_target', init.target);
    for (const [k, d] of touchFields) hide(o, '__sf_' + k, init[k] === undefined ? d : Number(init[k]));
    return o;
  }, 1);
  getters(Touch.prototype, ['identifier', 'target', ...touchFields.map((f) => f[0])], (o, k) => o['__sf_' + k]);
  const TouchList = iface('TouchList', null);
  getters(TouchList.prototype, ['length'], (o) => o.__sf_length);
  methods(TouchList.prototype, { item(index) { return this[index >>> 0] || null; } });
  defineProperty(TouchList.prototype, Symbol.iterator, { value: Array.prototype[Symbol.iterator], writable: true, configurable: true });
  const touchList = (from) => {
    if (from instanceof TouchList) return from;
    const o = Object.create(TouchList.prototype);
    let n = 0;
    for (const t of from || []) {
      if (!(t instanceof Touch)) throw new TypeError("Failed to construct 'TouchEvent': an entry is not of type Touch");
      defineProperty(o, n++, { value: t, enumerable: true, configurable: true });
    }
    hide(o, '__sf_length', n);
    return o;
  };
  const touchLists = ['touches', 'targetTouches', 'changedTouches'];
  const TouchEvent = eventIface('TouchEvent', UIEvent, [...touchLists.map((k) => [k, null]), ...mods]);
  getters(TouchEvent.prototype, touchLists, (o, k) => {
    const list = o['__sf_' + k];
    return list instanceof TouchList ? list : (o['__sf_' + k] = touchList(list));
  });
  eventIface('DragEvent', MouseEvent, [['dataTransfer', null]]);
  eventIface('ErrorEvent', Event, [['message', ''], ['filename', ''], ['lineno', 0], ['colno', 0], ['error', null]]);
  eventIface('SecurityPolicyViolationEvent', Event, [['documentURI', ''], ['referrer', ''], ['blockedURI', ''], ['effectiveDirective', ''], ['violatedDirective', ''], ['originalPolicy', ''], ['sourceFile', ''], ['sample', ''], ['disposition', 'enforce'], ['statusCode', 0], ['lineNumber', 0], ['columnNumber', 0]]); // E102-M5
  eventIface('PromiseRejectionEvent', Event, [['promise', null], ['reason', undefined]]);
  eventIface('ProgressEvent', Event, [['lengthComputable', false], ['loaded', 0], ['total', 0]]);
  eventIface('HashChangeEvent', Event, [['oldURL', ''], ['newURL', '']]);
  eventIface('PopStateEvent', Event, [['state', null], ['hasUAVisualTransition', false]]);
  eventIface('PageTransitionEvent', Event, [['persisted', false]]);
  eventIface('MessageEvent', Event, [['data', null], ['origin', ''], ['lastEventId', ''], ['source', null], ['ports', []]]);
  eventIface('CloseEvent', Event, [['wasClean', false], ['code', 0], ['reason', '']]); // E102-M2
  eventIface('StorageEvent', Event, [['key', null], ['oldValue', null], ['newValue', null], ['url', ''], ['storageArea', null]]);
  // E139-M2: `animation`
  const played = [['elapsedTime', 0], ['pseudoElement', ''], ['animation', null]];
  eventIface('AnimationEvent', Event, [['animationName', ''], ...played]);
  eventIface('AnimationPlaybackEvent', Event, [['currentTime', null], ['timelineTime', null]]); // E100-M4
  eventIface('TransitionEvent', Event, [['propertyName', ''], ...played]);
  eventIface('SubmitEvent', Event, [['submitter', null]]);
  eventIface('ToggleEvent', Event, [['oldState', ''], ['newState', ''], ['source', null]]); // E108-M5: source
  eventIface('CommandEvent', Event, [['command', ''], ['source', null]]); // E154-M4
  // E233-M3: `returnValue` is a string here; a handler's return value gets into it.
  const BeforeUnload = eventIface('BeforeUnloadEvent', Event, []);
  defineProperty(BeforeUnload.prototype, '__sf_answer', { value: '', writable: true });
  defineProperty(BeforeUnload.prototype, 'returnValue', {
    get() { return this.__sf_answer; },
    set(v) { defineProperty(this, '__sf_answer', { value: str(v), writable: true, configurable: true }); },
    enumerable: true, configurable: true,
  });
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

  // E101-M6: the script view of a `<select>`'s choice is in `options.js` (E114-M1).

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
      'Element ShadowRoot': ['innerHTML', 'setHTMLUnsafe'],
      ShadowRoot: ['host', 'mode', 'slotAssignment'], // E108-M5, E112-M1
      DocumentType: ['publicId', 'systemId'],
      Element: ['attachShadow', 'className', 'clientHeight', 'clientWidth', 'closest',
        'getAttribute',
        'getAttributeNames', 'hasAttribute', 'id', 'insertAdjacentElement', 'insertAdjacentHTML', 'insertAdjacentText',
        'matches', 'outerHTML', 'removeAttribute', 'scrollHeight', 'scrollWidth', 'setAttribute', 'shadowRoot', 'tagName',
        'toggleAttribute'],
      'HTMLElement SVGElement MathMLElement': ['style', 'blur', 'focus'],
      'Document HTMLElement': ['title'],
      HTMLElement: ['offsetHeight', 'offsetLeft', 'offsetParent', 'offsetTop', 'offsetWidth'],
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

  // E198-M1: `document.implementation`: one object for each document.
  {
    const D = Document.prototype, made = new WeakMap();
    const { get } = Object.getOwnPropertyDescriptor(D, 'implementation');
    const I = ifaces.DOMImplementation.prototype;
    const all = Object.getOwnPropertyDescriptors(get.call(doc));
    for (const k in all) defineProperty(I, k, { ...all[k], enumerable: true });
    const { createDocumentType } = I, documents = new WeakMap();
    methods(I, {
      createDocumentType(name, publicId, systemId) {
        return documents.get(this).adoptNode(createDocumentType(name, publicId, systemId));
      },
    });
    getters(D, ['implementation'], (o) => {
      if (!made.has(o)) {
        const i = Object.create((get.call(o), I)); // which throws for what is no document
        made.set(o, i);
        documents.set(i, o);
      }
      return made.get(o);
    });
    // Those of a page and its frames have their own; one that a script made has none.
    getters(D, ['URL'], () => 'about:blank');
  }
  // What `encoding.rs` made, as Web IDL has it.
  for (const [n, names, statics] of [['TextEncoder', ['encode', 'encodeInto']], ['TextDecoder', ['decode']],
    ['URL', ['toString', 'toJSON'], ['parse', 'canParse', 'createObjectURL', 'revokeObjectURL']]]) {
    if (!g[n]) continue;
    for (const k of names) if (k in g[n].prototype) defineProperty(g[n].prototype, k, { enumerable: true });
    for (const k of statics || []) if (k in g[n]) defineProperty(g[n], k, { enumerable: true });
    defineProperty(g, n, { enumerable: false });
  }

  return ifaces;
})
