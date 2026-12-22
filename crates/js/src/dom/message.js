// E99-M4: web messaging (HTML §9.3 – §9.6) — `window.postMessage`,
// `MessageEvent` (extends the interface of `interfaces.js`), `MessageChannel`
// / `MessagePort` and `BroadcastChannel`, over the natives of `message.rs`:
// `clone(value)` (structured clone into this realm) and `sender()` (the
// window whose script is running, or null: this one).
//
// Evaluated once per realm. Everything a message needs on arrival (`env`:
// the clone, the task queue, the event constructor) belongs to the realm it
// arrives in: `otherWindow.postMessage` is the other realm's function, and a
// port carries the `env` of the realm that owns it.
(function (native) {
  'use strict';
  const g = globalThis;
  const defineProperty = Object.defineProperty;
  const { EventTarget, MessageEvent, DOMException, URL } = g;
  const dispatch = EventTarget.prototype.dispatchEvent;
  const setTimeout = g.setTimeout;
  const hide = (o, k, v) => defineProperty(o, k, { value: v, writable: true, configurable: true });
  const dataCloneError = (what) => new DOMException(what + ' could not be cloned.', 'DataCloneError');
  const XFER = '__sf_xfer';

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
  // A port's state is a hidden `__sf_port` of the port object (not a WeakMap:
  // another realm's shim must reach it): { peer, queue, enabled, detached,
  // port, env }. A transfer moves the state to a new port object.
  const stateOf = (o, key) => {
    const s = o !== null && typeof o === 'object' ? o[key || '__sf_port'] : undefined;
    if (!s) throw new TypeError('Illegal invocation');
    return s;
  };
  const dead = () => ({ peer: null, queue: [], enabled: false, detached: true, port: null, env: null });

  class MessagePort extends EventTarget {
    constructor() { throw new TypeError('Illegal constructor'); }
    postMessage(message, options) {
      if (arguments.length < 1) throw new TypeError("Failed to execute 'postMessage' on 'MessagePort': 1 argument required, but only 0 present.");
      const s = stateOf(this);
      // `(message, transfer)` or `(message, { transfer })`; null is the empty dictionary.
      const transfer = transferOf(options === null ? undefined
        : typeof options === 'object' && !isIterable(options) ? options.transfer : options);
      if (transfer.includes(this)) throw dataCloneError('The source port');
      const peer = s.peer;
      // Sent into the void when the peer is gone or goes with the message.
      const doomed = !peer || transfer.includes(peer.port);
      const m = ship(peer ? peer.env : env, message, transfer);
      if (doomed) return;
      peer.queue.push(m);
      if (peer.enabled) peer.env.post(peer);
    }
    start() {
      const s = stateOf(this);
      if (s.enabled || s.detached) return;
      s.enabled = true;
      for (let i = 0; i < s.queue.length; i++) s.env.post(s);
    }
    close() {
      const s = stateOf(this);
      s.detached = true;
      if (s.peer) s.peer.peer = null;
      s.peer = null;
    }
  }
  defineProperty(MessagePort.prototype, Symbol.toStringTag, { value: 'MessagePort', configurable: true });
  function handlerAttribute(proto, name, stateKey, onSet) {
    const key = '__sf_on' + name;
    defineProperty(proto, 'on' + name, {
      get() { return stateOf(this, stateKey)[key] || null; },
      set(v) {
        const s = stateOf(this, stateKey);
        s[key] = typeof v === 'function' || (typeof v === 'object' && v !== null) ? v : null;
        if (onSet) onSet(this);
      },
      enumerable: true, configurable: true,
    });
  }
  handlerAttribute(MessagePort.prototype, 'message', '__sf_port', (port) => port.start());
  handlerAttribute(MessagePort.prototype, 'messageerror', '__sf_port');
  // shortcut: no `close` event (HTML's is tentative), add it with the spec.

  // One queued message of an enabled port (run as a task).
  function deliver(s) {
    if (!s.enabled || s.detached) return;
    const m = s.queue.shift();
    if (m) fire(s.port, 'message', m.data, '', null, m.ports);
  }
  // Bind `state` to a port object of this realm (`o`: a clone's marker object
  // to turn into the port, so the message's references stay the same object).
  function adopt(state, o) {
    const port = Object.setPrototypeOf(o || {}, MessagePort.prototype);
    delete port[XFER];
    hide(port, '__sf_port', state);
    state.port = port;
    state.env = env;
    state.enabled = false;
    return port;
  }
  // The marker objects the clone made for the transferred ports, by index.
  function markers(v, found, seen) {
    if (v === null || typeof v !== 'object' || seen.has(v)) return;
    seen.add(v);
    if (Object.prototype.hasOwnProperty.call(v, XFER)) found[v[XFER]] = v;
    else if (v instanceof Map) v.forEach((x, k) => { markers(k, found, seen); markers(x, found, seen); });
    else if (v instanceof Set) v.forEach((x) => markers(x, found, seen));
    else for (const k of Object.keys(v)) markers(v[k], found, seen);
  }
  // `v` with each object `swap` knows replaced, at any depth.
  function replace(v, swap, seen) {
    if (swap.has(v)) return swap.get(v);
    if (v === null || typeof v !== 'object' || seen.has(v)) return v;
    seen.add(v);
    if (v instanceof Map) v.forEach((x, k) => v.set(k, replace(x, swap, seen)));
    else for (const k of Object.keys(v)) v[k] = replace(v[k], swap, seen);
    return v;
  }
  const env = {
    // A task of this realm delivering the next queued message of port `s`.
    post(s) { task(() => deliver(s)); },
    // Clone `message` into this realm; `states` are the transferred ports'.
    // The first `ports` are ports, the others carry a stream.
    receive(message, states, ports) {
      let data = native.clone(message);
      const found = [];
      if (states.length) markers(data, found, new Set());
      const all = states.map((s, i) => adopt(s, i < ports ? found[i] : undefined));
      if (all.length > ports) {
        const swap = new Map(found.slice(ports).map((o, i) =>
          [o, native.streams().receive(all[ports + i])]));
        data = replace(data, swap, new Set());
      }
      return { data, ports: all.slice(0, ports) };
    },
  };

  const isStream = (o) => o.__sf_stream !== undefined && native.streams().is(o);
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
        : isStream(o) ? { detached: native.streams().locked(o) } : o.__sf_port;
      if (!s || s.detached || out.indexOf(o) !== i) throw dataCloneError('A transfer list entry');
    });
    return out;
  }
  // Structured clone with transfer into the realm of `to` (an env): each
  // transferred port serializes as a marker object, then its state moves to
  // a new port there and the sender's port is neutered.
  function ship(to, message, transfer) {
    // E144-M4: a stream goes as a port that its chunks are sent through.
    // shortcut: ReadableStream only, add the other two when a page sends them.
    const streams = transfer.filter(isStream);
    const pipes = streams.map(() => new MessageChannel());
    const all = transfer.filter((o) => o.__sf_port);
    const ports = all.concat(streams);
    const states = all.map((p) => p.__sf_port).concat(pipes.map((c) => c.port2.__sf_port));
    ports.forEach((p, i) => {
      delete p.__sf_port; // (a port left in place is a DataCloneError, `worker/clone.rs`)
      defineProperty(p, XFER, { value: i, enumerable: true, configurable: true });
    });
    let m;
    try {
      m = to.receive(message, states, all.length);
    } catch (e) {
      ports.forEach((p, i) => { delete p[XFER]; if (i < all.length) hide(p, '__sf_port', states[i]);
        });
      throw e;
    }
    ports.forEach((p, i) => { delete p[XFER]; if (i < all.length) hide(p, '__sf_port', dead()); });
    streams.forEach((s, i) => native.streams().send(s, pipes[i].port1));
    transfer.filter(isBuffer).forEach((b) => native.detach(b)); // detached at the sender
    return m;
  }

  class MessageChannel {
    constructor() {
      const a = dead();
      const b = dead();
      a.detached = b.detached = false;
      a.peer = b;
      b.peer = a;
      hide(this, '__sf_ports', [adopt(a), adopt(b)]);
    }
    get port1() { return this.__sf_ports[0]; }
    get port2() { return this.__sf_ports[1]; }
  }
  defineProperty(MessageChannel.prototype, Symbol.toStringTag, { value: 'MessageChannel', configurable: true });

  // --- window.postMessage ---
  // E99-M5: the document's origin (`frames.js`), not its URL's: "null" in a
  // sandboxed frame, the creator's in an `about:` document.
  const originOf = (w) => w[Symbol.for('sf.origin')] || String(w.location.origin);
  function postMessage(message, a, b) {
    if (arguments.length < 1) throw new TypeError("Failed to execute 'postMessage' on 'Window': 1 argument required, but only 0 present.");
    // The target is the window the method was called on. Reached as
    // `otherWindow.postMessage`, that is this realm's window; called on a
    // window of another realm (`postMessage.call(other, …)`), its own does it.
    if (this !== undefined && this !== null && this !== g) {
      const f = this.postMessage;
      if (typeof f !== 'function' || f === postMessage) throw new TypeError('Illegal invocation');
      return f.apply(this, arguments);
    }
    let targetOrigin = '/';
    let transfer = b;
    if (a !== undefined && a !== null && typeof a === 'object') {
      if (a.targetOrigin !== undefined) targetOrigin = String(a.targetOrigin);
      transfer = a.transfer;
    } else if (a !== undefined && a !== null) targetOrigin = String(a);
    // The sender is the window whose script is running (see `message.rs`).
    const source = native.sender() || g;
    const origin = originOf(source);
    if (targetOrigin === '/') targetOrigin = source === g ? '*' : origin;
    else if (targetOrigin !== '*') {
      try {
        targetOrigin = new URL(targetOrigin).origin;
      } catch (e) {
        throw new DOMException("Invalid target origin '" + targetOrigin + "' in a call to 'postMessage'.", 'SyntaxError');
      }
    }
    const m = ship(env, message, transferOf(transfer));
    task(() => {
      // An opaque origin ("null") matches no target origin but `*`.
      if (targetOrigin !== '*' && (targetOrigin === 'null' || targetOrigin !== originOf(g))) return;
      // E99-M6: a cross-origin sender arrives as this realm's view of it (`frames.js`).
      const view = g[Symbol.for('sf.view')];
      fire(g, 'message', m.data, origin, view ? view(source) : source, m.ports);
    });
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
      return ship(env, value, transfer).data;
    },
    writable: true, configurable: true,
  });

  // --- BroadcastChannel ---
  // shortcut: the channels of this realm only (not same-origin frames or
  // workers), share the registry when a page talks across them.
  const channels = new Set();
  const BC = '__sf_channel';
  class BroadcastChannel extends EventTarget {
    constructor(name) {
      if (arguments.length < 1) throw new TypeError("Failed to construct 'BroadcastChannel': 1 argument required");
      super();
      hide(this, BC, { name: String(name), closed: false });
      channels.add(this);
    }
    get name() { return stateOf(this, BC).name; }
    postMessage(message) {
      if (arguments.length < 1) throw new TypeError("Failed to execute 'postMessage' on 'BroadcastChannel': 1 argument required, but only 0 present.");
      const s = stateOf(this, BC);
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
      stateOf(this, BC).closed = true;
      channels.delete(this);
    }
  }
  defineProperty(BroadcastChannel.prototype, Symbol.toStringTag, { value: 'BroadcastChannel', configurable: true });
  handlerAttribute(BroadcastChannel.prototype, 'message', BC);
  handlerAttribute(BroadcastChannel.prototype, 'messageerror', BC);
  defineProperty(g, 'BroadcastChannel', { value: BroadcastChannel, writable: true, configurable: true });
})
