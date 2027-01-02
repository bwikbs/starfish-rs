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
  const hide = (o, k, v) => defineProperty(o, k, { value: v, writable: true, configurable: true });
  const dataCloneError = (what) => new DOMException(what + ' could not be cloned.', 'DataCloneError');
  const { get: recordOf, set: remember } = native.private;

  // E235-M1: what `canvas.js` left for us; nothing in a build without canvases.
  const canvases = recordOf(g.HTMLCanvasElement && g.HTMLCanvasElement.prototype) || {};
  const isCanvas = (o) => { const s = recordOf(o); return !!s && s.kind === 'canvas'; };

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
  const { task } = native; // E145-M10: this window's, whoever sends
  const fire = (target, type, data, origin, source, ports) => {
    const ev = new MessageEvent(type, { origin, source, ports });
    ev.__sf_data = data; // `undefined` stays undefined (the init dictionary would make it null)
    ev.__sf_trusted = true;
    dispatch.call(target, ev);
  };

  // --- ports ---
  // A port's record. A transfer moves it to a new port object. `first`, `last`:
  // the messages that wait, serialized. With its peer in another thread (E161-M1) it has
  // an `end` in place of `peer` and these; `id`: what it listens as.
  const dead = () => ({
    __proto__: null, kind: 'port', peer: null, first: null, last: null, enabled: false,
    detached: true, port: null, env: null, onmessage: null, onmessageerror: null,
    end: null, id: 0, take: null,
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
      const transfer = transferIn(options);
      if (transfer.includes(this)) throw dataCloneError('The source port');
      const { peer } = s;
      // Sent into the void when the peer is gone or goes with the message.
      let doomed = !peer && !s.end;
      for (let i = 0; !doomed && i < transfer.length; i++) {
        const t = recordOf(transfer[i]);
        doomed = peer ? transfer[i] === peer.port
          : !!t && t.kind === 'port' && !!t.end && native.entangled(s.end, t.end);
      }
      const sent = pack(message, transfer);
      if (doomed) return;
      if (s.end) {
        native.put(s.end, wire(sent.message));
        sent.start();
        return;
      }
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
      if (s.end) s.env.listen(s);
      for (let m = s.first; m; m = m.next) s.env.post(s);
    }
    close() {
      const s = portOf(this);
      s.detached = true;
      if (s.peer) s.peer.peer = null;
      if (s.end) s.env.unlisten(s, true);
      s.peer = s.end = null;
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

  const { start, close, postMessage: postTo } = MessagePort.prototype;
  // E235-M1: a frame for the element at the other end of `port`.
  canvases.send = (port, bitmap) => postTo.call(port, bitmap, [bitmap]);

  const env = {
    __proto__: null,
    // A task of this realm delivering the next queued message of port `s`.
    post(s) { task(() => deliver(s)); },
    // What comes from other threads for `s`, a port or a channel, goes to `arrive`.
    listen(s) {
      s.id = ++lastId;
      listening[s.id] = s;
      native.listen(s.id, s.end);
    },
    unlisten(s, close) {
      delete listening[s.id];
      native.unlisten(s.id, s.end, close);
      s.id = 0;
    },
    // A task of this realm for a message to the channel `c`.
    hear(c, data, origin) { task(() => heard(c, data, origin)); },
  };
  const listening = { __proto__: null };
  let lastId = 0;
  // One queued message of an enabled port (run as a task). A port that moved to
  // another realm meanwhile is that one's to serve.
  function deliver(s) {
    if (!s.enabled || s.detached || s.env !== env || !s.first) return;
    const { message, next } = s.first;
    s.first = next;
    if (!next) s.last = null;
    show(s, receive(message));
  }
  function show(s, m) {
    if (s.take) s.take(m); // E235-M1
    else if (m) fire(s.port, 'message', m.data, '', null, m.ports);
    else fire(s.port, 'messageerror', null, '', null, []);
  }

  // --- ports with the peer in another thread (E161-M1, `port.rs`) ---
  // The end of the port `s`, whose peer gets the other one if they were still together.
  function endOf(s) {
    if (s.end) return s.end;
    const { peer } = s, ends = native.pipe();
    s.end = ends[0];
    s.peer = null;
    handOver(s);
    if (!peer) native.unlisten(0, ends[1], true);
    else {
      peer.end = ends[1];
      peer.peer = null;
      handOver(peer);
      if (peer.enabled) peer.env.listen(peer);
    }
    return s.end;
  }
  // What waits for `s` waits at its end from now on.
  function handOver(s) {
    for (let m = s.first; m; m = m.next) native.put(s.end, wire(m.message), true);
    s.first = s.last = null;
  }
  // The message of `pack` for another thread.
  function wire(m) {
    const ends = [];
    for (let i = 0; i < m.count; i++) ends[i] = endOf(m[i]);
    return native.seal(m.data, m.ports, ends, m.canvases);
  }
  // As `receive`, of such a message.
  function open(sent) {
    const { data, ports, ends, canvases } = native.unseal(sent);
    const m = { __proto__: null, data, ports, canvases, count: ends.length };
    for (let i = 0; i < m.count; i++) {
      m[i] = dead();
      m[i].detached = false;
      m[i].end = ends[i];
    }
    return receive(m);
  }
  // Called in a task of this realm for what came to the end that listens as `id`.
  function arrive(id, sent) {
    const s = listening[id];
    if (!s) return;
    if (s.kind === 'channel') heard(s, native.unseal(sent).data, originOf(g));
    else show(s, open(sent));
  }

  // Bind the record `s` to a new port object of this realm.
  function adopt(s) {
    const port = Object.create(MessagePort.prototype);
    defineProperty(port, '__sf_opaque', { value: true }); // not cloned (`worker/clone.rs`)
    remember(port, s);
    s.port = port;
    s.env = env;
    s.enabled = false;
    s.id = 0;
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
  // `(message, transfer)` or `(message, { transfer })`; null is the empty dictionary.
  const transferIn = (options) => transferOf(options === null ? undefined
    : typeof options === 'object' && !isIterable(options) ? options.transfer : options);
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
      // E149-M6: so is an ImageBitmap.
      const detached = native.detached(o);
      const s = detached !== undefined ? { detached }
        : isStream(o) ? { detached: native.streams().locked(o) }
          : (isPort(o) || isCanvas(o)) && recordOf(o);
      if (!s || s.detached || out.indexOf(o) !== i) throw dataCloneError('A transfer list entry');
      if (isCanvas(o) && canvases.used(s)) {
        throw new DOMException('The OffscreenCanvas has a context', 'InvalidStateError');
      }
    });
    return out;
  }
  // Serialize a message in this realm, its sender's, and take what it transfers
  // from here: { data, ports, count, 0: record, … } for `receive`. The first
  // `ports` records are of ports; the others are of ports that carry a stream
  // each (E144-M4), which `start()` sends once the message is on its way, and then of
  // ports to the element that shows an OffscreenCanvas each (E235-M1), with its width, its
  // height, whether there is such an element and whether its text is from the right.
  // shortcut: ReadableStream only, add the other two when a page sends them.
  function pack(message, transfer) {
    const ports = transfer.filter(isPort), streams = transfer.filter(isStream);
    const drawn = transfer.filter(isCanvas), first = ports.length + streams.length;
    const m = {
      __proto__: null, data: native.write(message, ports.concat(streams, drawn)),
      ports: ports.length, count: first + drawn.length, canvases: [],
    };
    const move = (port, i) => {
      const s = m[i] = recordOf(port);
      if (s.id) s.env.unlisten(s, false);
      s.enabled = false;
      s.port = s.env = null; // nobody's until `receive`
      remember(port, dead());
    };
    for (let i = 0; i < m.ports; i++) move(ports[i], i);
    const pipes = [];
    for (let i = m.ports; i < first; i++) {
      const [here, there] = channel();
      pipes.push(here);
      move(there, i);
    }
    drawn.forEach((o, i) => {
      const s = recordOf(o), { shown } = s;
      m.canvases.push(s.w, s.h, +!!(shown || s.port), +s.rtl);
      let { port } = s;
      if (!port) {
        const [here, there] = channel();
        port = there;
        if (shown) {
          recordOf(here).take = (sent) => { if (sent) canvases.show(shown, sent.data); };
          start.call(here);
        } else close.call(here);
      }
      move(port, first + i);
      canvases.leave(s);
    });
    transfer.forEach((o) => native.detach(o)); // buffers and bitmaps, at the sender
    return {
      message: m,
      start() { streams.forEach((s, i) => native.streams().send(s, pipes[i])); },
    };
  }
  // The message in this realm, its receiver's; null when it cannot be read.
  function receive(m) {
    const objects = [], first = m.count - m.canvases.length / 4;
    for (let i = 0; i < m.count; i++) {
      const port = adopt(m[i]), at = (i - first) * 4;
      objects.push(i < m.ports ? port : i < first ? native.streams().receive(port)
        : canvases.make(m.canvases[at], m.canvases[at + 1], m.canvases[at + 2] ? port : null, !!m.canvases[at + 3]));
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
  // E99-M5: the document's origin, not its URL's: "null" in a sandboxed frame, the
  // creator's in an `about:` document.
  const originOf = native.originOf;
  const VIEW = Symbol.for('sf.view');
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
    __proto__: null, kind: 'window', post, open,
    // For `worker.js` and `scope.js`: a message on its way to another thread.
    seal(message, options) {
      const { message: m, start } = pack(message, transferIn(options));
      return { __proto__: null, sent: wire(m), start };
    },
    accept(message, targetOrigin, origin, source) {
      task(() => {
        // An opaque origin ("null") matches no target origin but `*`.
        if (targetOrigin !== '*'
          && (targetOrigin === 'null' || targetOrigin !== originOf(g))) return;
        // E99-M6: a cross-origin sender arrives as this realm's view of it (`frames.js`).
        const view = g[VIEW];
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
  // E161-M2: the records of those of all realms of the page, in the order they were made;
  // the ones of its workers hear by `native.broadcast`.
  let channels = recordOf(native.private);
  if (!channels) remember(native.private, channels = { __proto__: null, kind: 'channels', next: null });
  const channelOf = (o) => {
    const s = recordOf(o);
    if (!s || s.kind !== 'channel') throw new TypeError('Illegal invocation');
    return s;
  };
  function heard(c, packed, origin) {
    if (c.closed || !native.active()) return;
    let data;
    try {
      data = native.read(packed, []);
    } catch (e) {
      fire(c.port, 'messageerror', null, origin, null, []);
      return;
    }
    fire(c.port, 'message', data, origin, null, []);
  }
  class BroadcastChannel extends EventTarget {
    constructor(name) {
      if (arguments.length < 1) throw new TypeError("Failed to construct 'BroadcastChannel': 1 argument required");
      super();
      const s = {
        __proto__: null, kind: 'channel', name: String(name), origin: native.originKey(), closed: false,
        port: this, env, end: null, id: 0, next: null, onmessage: null, onmessageerror: null,
      };
      remember(this, s);
      let last = channels;
      while (last.next) last = last.next;
      last.next = s;
      s.end = native.join(s.origin, s.name);
      env.listen(s);
    }
    get name() { return channelOf(this).name; }
    postMessage(message) {
      if (arguments.length < 1) throw new TypeError("Failed to execute 'postMessage' on 'BroadcastChannel': 1 argument required, but only 0 present.");
      const s = channelOf(this);
      if (s.closed) throw new DOMException('The channel is closed.', 'InvalidStateError');
      const data = native.write(message, []); // a DataCloneError is the sender's
      if (!native.active()) return;
      const { name, origin } = s, from = originOf(g);
      for (let c = channels.next; c; c = c.next) {
        if (c !== s && c.origin === origin && c.name === name) c.env.hear(c, data, from);
      }
      native.broadcast(origin, name, data);
    }
    close() {
      const s = channelOf(this);
      if (s.closed) return;
      s.closed = true;
      let before = channels;
      while (before.next !== s) before = before.next;
      before.next = s.next;
      s.env.unlisten(s, true);
    }
  }
  defineProperty(BroadcastChannel.prototype, Symbol.toStringTag, { value: 'BroadcastChannel', configurable: true });
  handlerAttribute(BroadcastChannel.prototype, 'message', channelOf);
  handlerAttribute(BroadcastChannel.prototype, 'messageerror', channelOf);
  defineProperty(g, 'BroadcastChannel', { value: BroadcastChannel, writable: true, configurable: true });
  return arrive;
})
