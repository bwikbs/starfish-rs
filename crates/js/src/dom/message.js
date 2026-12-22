// E99-M4: web messaging (HTML §9.3 – §9.6) — `window.postMessage`,
// `MessageEvent` (extends the interface of `interfaces.js`), `MessageChannel`
// / `MessagePort` and `BroadcastChannel`, over the natives of `message.rs`:
// `clone(value)` (structured clone into this realm) and `sender()` (the
// window whose script is running, or null: this one).
//
// Evaluated once per realm. Everything a message needs on arrival (`env`:
// the clone, the task queue, the event constructor) belongs to the realm it
// arrives in: a port carries the `env` of the realm that owns it.
//
// E144-M10: a message goes from realm to realm serialized (`write` in the
// sender's, `read` in the receiver's), so neither gets an object of the other,
// and what goes wrong is an error of the caller. What a port or a window is
// bound to holds such objects: it is kept in `native.private`, in records
// without a prototype, and never handed to a function a page can replace.
(function (native) {
  'use strict';
  const g = globalThis;
  const defineProperty = Object.defineProperty;
  const { EventTarget, MessageEvent, DOMException, URL } = g;
  const dispatch = EventTarget.prototype.dispatchEvent;
  const setTimeout = g.setTimeout;
  const hide = (o, k, v) => defineProperty(o, k, { value: v, writable: true, configurable: true });
  const dataCloneError = (what) => new DOMException(what + ' could not be cloned.', 'DataCloneError');
  const { get: recordOf, set: remember } = native.private;

  // --- MessageEvent: `ports` is a frozen array (the same one each read) ---
  // shortcut: the constructor takes any `source` / `ports` (no TypeError for
  // a non-window, non-port), check them when a page relies on the throw.
  defineProperty(MessageEvent.prototype, 'ports', {
    get() {
      let p = this.__sf_ports;
      if (!Object.isFrozen(p)) p = this.__sf_ports = Object.freeze(Array.from(p));
      return p;
    },
    enumerable: true, configurable: true,
  });
  defineProperty(MessageEvent.prototype, 'initMessageEvent', {
    value: function initMessageEvent(type, bubbles, cancelable, data, origin, lastEventId, source, ports) {
      if (arguments.length < 1) throw new TypeError("Failed to execute 'initMessageEvent': 1 argument required");
      if (this.__sf_dispatch) return;
      this.initEvent(type, bubbles, cancelable);
      this.__sf_data = data === undefined ? null : data;
      this.__sf_origin = origin === undefined ? '' : String(origin);
      this.__sf_lastEventId = lastEventId === undefined ? '' : String(lastEventId);
      this.__sf_source = source === undefined ? null : source;
      this.__sf_ports = ports === undefined ? [] : ports;
    },
    writable: true, enumerable: true, configurable: true,
  });

  // A task in this realm: a zero-delay timer, so a pending message keeps the
  // event loop (`settle`) going and runs in posting order with the timers.
  // shortcut: messages share the timer queue (and its callback cap), give
  // them a task queue of their own if a page floods a port.
  const task = (f) => { setTimeout(f, 0); };
  const fire = (target, type, data, origin, source, ports) => {
    const ev = new MessageEvent(type, { origin, source, ports });
    ev.__sf_data = data; // `undefined` stays undefined (the init dictionary would make it null)
    ev.__sf_trusted = true;
    dispatch.call(target, ev);
  };

  // --- ports ---
  // A port's record. A transfer moves it to a new port object. `first`, `last`:
  // the messages that wait, serialized.
  const dead = () => ({
    __proto__: null, kind: 'port', peer: null, first: null, last: null, enabled: false,
    detached: true, port: null, env: null, onmessage: null, onmessageerror: null,
  });
  const isPort = (o) => { const s = recordOf(o); return !!s && s.kind === 'port'; };
  const portOf = (o) => {
    if (!isPort(o)) throw new TypeError('Illegal invocation');
    return recordOf(o);
  };

  class MessagePort extends EventTarget {
    constructor() { throw new TypeError('Illegal constructor'); }
    postMessage(message, options) {
      if (arguments.length < 1) throw new TypeError("Failed to execute 'postMessage' on 'MessagePort': 1 argument required, but only 0 present.");
      const s = portOf(this);
      // `(message, transfer)` or `(message, { transfer })`; null is the empty dictionary.
      const transfer = transferOf(options === null ? undefined
        : typeof options === 'object' && !isIterable(options) ? options.transfer : options);
      if (transfer.includes(this)) throw dataCloneError('The source port');
      const { peer } = s;
      // Sent into the void when the peer is gone or goes with the message.
      let doomed = !peer;
      for (let i = 0; !doomed && i < transfer.length; i++) doomed = transfer[i] === peer.port;
      const sent = pack(message, transfer);
      if (doomed) return;
      const last = { __proto__: null, message: sent.message, next: null };
      if (peer.last) peer.last.next = last; else peer.first = last;
      peer.last = last;
      sent.start();
      if (peer.enabled) peer.env.post(peer);
    }
    start() {
      const s = portOf(this);
      if (s.enabled || s.detached) return;
      s.enabled = true;
      for (let m = s.first; m; m = m.next) s.env.post(s);
    }
    close() {
      const s = portOf(this);
      s.detached = true;
      if (s.peer) s.peer.peer = null;
      s.peer = null;
    }
  }
  defineProperty(MessagePort.prototype, Symbol.toStringTag, { value: 'MessagePort', configurable: true });
  // `state(target)`: the record that keeps the handler.
  function handlerAttribute(proto, name, state, onSet) {
    const key = 'on' + name;
    defineProperty(proto, key, {
      get() { return state(this)[key] || null; },
      set(v) {
        const s = state(this);
        s[key] = typeof v === 'function' || (typeof v === 'object' && v !== null) ? v : null;
        if (onSet) onSet(this);
      },
      enumerable: true, configurable: true,
    });
  }
  handlerAttribute(MessagePort.prototype, 'message', portOf, (port) => port.start());
  handlerAttribute(MessagePort.prototype, 'messageerror', portOf);
  // shortcut: no `close` event (HTML's is tentative), add it with the spec.

  const env = {
    __proto__: null,
    // A task of this realm delivering the next queued message of port `s`.
    post(s) { task(() => deliver(s)); },
  };
  // One queued message of an enabled port (run as a task). A port that moved to
  // another realm meanwhile is that one's to serve.
  function deliver(s) {
    if (!s.enabled || s.detached || s.env !== env || !s.first) return;
    const { message, next } = s.first;
    s.first = next;
    if (!next) s.last = null;
    const m = receive(message);
    if (m) fire(s.port, 'message', m.data, '', null, m.ports);
    else fire(s.port, 'messageerror', null, '', null, []);
  }
  // Bind the record `s` to a new port object of this realm.
  function adopt(s) {
    const port = Object.create(MessagePort.prototype);
    defineProperty(port, '__sf_opaque', { value: true }); // not cloned (`worker/clone.rs`)
    remember(port, s);
    s.port = port;
    s.env = env;
    s.enabled = false;
    s.onmessage = s.onmessageerror = null;
    return port;
  }
  // The two ports of a channel.
  function channel() {
    const a = dead(), b = dead();
    a.detached = b.detached = false;
    a.peer = b;
    b.peer = a;
    return [adopt(a), adopt(b)];
  }
  const isStream = (o) => { const s = recordOf(o); return !!s && s.kind === 'readable'; };
  const isIterable = (v) => typeof v[Symbol.iterator] === 'function';
  const isBuffer = (o) => o instanceof ArrayBuffer || Object.prototype.toString.call(o) === '[object ArrayBuffer]';
  // A transfer list: `sequence<object>`; every port and buffer must be live, once.
  function transferOf(list) {
    if (list === undefined) return [];
    if (list === null || typeof list !== 'object' || !isIterable(list)) {
      throw new TypeError('The transfer list is not a sequence');
    }
    const out = Array.from(list);
    out.forEach((o, i) => {
      if (o === null || typeof o !== 'object') throw new TypeError('The transfer list holds a non-object');
      // E110-M4: a transferred ArrayBuffer is detached once cloned (`ship`).
      const s = isBuffer(o) ? { detached: native.detached(o) }
        : isStream(o) ? { detached: native.streams().locked(o) } : isPort(o) && recordOf(o);
      if (!s || s.detached || out.indexOf(o) !== i) throw dataCloneError('A transfer list entry');
    });
    return out;
  }
  // Serialize a message in this realm, its sender's, and take what it transfers
  // from here: { data, ports, count, 0: record, … } for `receive`. The first
  // `ports` records are of ports; the others are of ports that carry a stream
  // each (E144-M4), which `start()` sends once the message is on its way.
  // shortcut: ReadableStream only, add the other two when a page sends them.
  function pack(message, transfer) {
    const ports = transfer.filter(isPort), streams = transfer.filter(isStream);
    const m = {
      __proto__: null, data: native.write(message, ports.concat(streams)),
      ports: ports.length, count: ports.length + streams.length,
    };
    const move = (port, i) => {
      const s = m[i] = recordOf(port);
      s.enabled = false;
      s.port = s.env = null; // nobody's until `receive`
      remember(port, dead());
    };
    for (let i = 0; i < m.ports; i++) move(ports[i], i);
    const pipes = [];
    for (let i = m.ports; i < m.count; i++) {
      const [here, there] = channel();
      pipes.push(here);
      move(there, i);
    }
    transfer.filter(isBuffer).forEach((b) => native.detach(b)); // detached at the sender
    return {
      message: m,
      start() { streams.forEach((s, i) => native.streams().send(s, pipes[i])); },
    };
  }
  // The message in this realm, its receiver's; null when it cannot be read.
  function receive(m) {
    const objects = [];
    for (let i = 0; i < m.count; i++) {
      const port = adopt(m[i]);
      objects.push(i < m.ports ? port : native.streams().receive(port));
    }
    try {
      return { data: native.read(m.data, objects), ports: objects.slice(0, m.ports) };
    } catch (e) {
      return null;
    }
  }

  class MessageChannel {
    constructor() { hide(this, '__sf_ports', channel()); }
    get port1() { return this.__sf_ports[0]; }
    get port2() { return this.__sf_ports[1]; }
  }
  defineProperty(MessageChannel.prototype, Symbol.toStringTag, { value: 'MessageChannel', configurable: true });

  // --- window.postMessage ---
  // E99-M5: the document's origin (`frames.js`), not its URL's: "null" in a
  // sandboxed frame, the creator's in an `about:` document.
  const originOf = (w) => w[Symbol.for('sf.origin')] || String(w.location.origin);
  // `target.postMessage(...args)`, in the realm of the caller.
  function post(target, args) {
    if (args.length < 1) {
      throw new TypeError("Failed to execute 'postMessage' on 'Window': 1 argument required");
    }
    const a = args[1];
    let targetOrigin = '/';
    let transfer = args[2];
    if (a !== undefined && a !== null && typeof a === 'object') {
      if (a.targetOrigin !== undefined) targetOrigin = String(a.targetOrigin);
      transfer = a.transfer;
    } else if (a !== undefined && a !== null) targetOrigin = String(a);
    // The sender is the window whose script is running (see `message.rs`).
    const source = native.sender() || g;
    const origin = originOf(source);
    if (targetOrigin === '/') targetOrigin = source === target ? '*' : origin;
    else if (targetOrigin !== '*') {
      try {
        targetOrigin = new URL(targetOrigin).origin;
      } catch (e) {
        throw new DOMException("Invalid target origin '" + targetOrigin + "' in a call to 'postMessage'.", 'SyntaxError');
      }
    }
    const sent = pack(args[0], transferOf(transfer));
    recordOf(target).accept(sent.message, targetOrigin, origin, source);
    sent.start();
  }
  // For the other realms: `accept` takes a message for this window, and
  // `frames.js` posts to a cross-origin window by `post`.
  remember(g, {
    __proto__: null, kind: 'window', post,
    accept(message, targetOrigin, origin, source) {
      task(() => {
        // An opaque origin ("null") matches no target origin but `*`.
        if (targetOrigin !== '*'
          && (targetOrigin === 'null' || targetOrigin !== originOf(g))) return;
        // E99-M6: a cross-origin sender arrives as this realm's view of it (`frames.js`).
        const view = g[Symbol.for('sf.view')];
        const from = view ? view(source) : source;
        const m = receive(message);
        if (m) fire(g, 'message', m.data, origin, from, m.ports);
        else fire(g, 'messageerror', null, origin, from, []);
      });
    },
  });
  function postMessage(message, a, b) {
    // The target is the window the method was called on. Reached as
    // `otherWindow.postMessage`, that is this realm's window; called on a
    // window of another realm (`postMessage.call(other, …)`), its own does it.
    if (this !== undefined && this !== null && this !== g) {
      const f = this.postMessage;
      if (typeof f !== 'function' || f === postMessage) throw new TypeError('Illegal invocation');
      return f.apply(this, arguments);
    }
    post(g, arguments);
    return undefined;
  }
  for (const [k, v] of [['postMessage', postMessage], ['MessageChannel', MessageChannel], ['MessagePort', MessagePort]]) {
    defineProperty(g, k, { value: v, writable: true, configurable: true });
  }

  // `structuredClone(value, { transfer })`: the clone of `postMessage`
  // (E106-M3: also without a transfer list, so typed arrays, cycles and the
  // DataCloneError are kept).
  defineProperty(g, 'structuredClone', {
    value: function structuredClone(value, options) {
      if (arguments.length < 1) throw new TypeError("Failed to execute 'structuredClone' on 'Window': 1 argument required, but only 0 present.");
      const transfer = options === undefined || options === null ? [] : transferOf(options.transfer);
      const sent = pack(value, transfer);
      const m = receive(sent.message);
      if (!m) throw dataCloneError('The value');
      sent.start();
      return m.data;
    },
    writable: true, configurable: true,
  });

  // --- BroadcastChannel ---
  // shortcut: the channels of this realm only (not same-origin frames or
  // workers), share the registry when a page talks across them.
  const channels = new Set();
  const BC = '__sf_channel';
  const channelOf = (o) => {
    const s = o !== null && typeof o === 'object' ? o[BC] : undefined;
    if (!s) throw new TypeError('Illegal invocation');
    return s;
  };
  class BroadcastChannel extends EventTarget {
    constructor(name) {
      if (arguments.length < 1) throw new TypeError("Failed to construct 'BroadcastChannel': 1 argument required");
      super();
      hide(this, BC, { name: String(name), closed: false });
      channels.add(this);
    }
    get name() { return channelOf(this).name; }
    postMessage(message) {
      if (arguments.length < 1) throw new TypeError("Failed to execute 'postMessage' on 'BroadcastChannel': 1 argument required, but only 0 present.");
      const s = channelOf(this);
      if (s.closed) throw new DOMException('The channel is closed.', 'InvalidStateError');
      native.clone(message); // a DataCloneError is the sender's
      for (const c of channels) {
        const cs = c[BC];
        if (c === this || cs.name !== s.name) continue;
        const data = native.clone(message);
        task(() => { if (!cs.closed) fire(c, 'message', data, originOf(g), null, []); });
      }
    }
    close() {
      channelOf(this).closed = true;
      channels.delete(this);
    }
  }
  defineProperty(BroadcastChannel.prototype, Symbol.toStringTag, { value: 'BroadcastChannel', configurable: true });
  handlerAttribute(BroadcastChannel.prototype, 'message', channelOf);
  handlerAttribute(BroadcastChannel.prototype, 'messageerror', channelOf);
  defineProperty(g, 'BroadcastChannel', { value: BroadcastChannel, writable: true, configurable: true });
})
