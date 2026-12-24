// E102-M4: the `Worker` interface (HTML §10.2.6.3) around the natives of
// `worker/mod.rs` (`spawn`, `post`, `terminate`). Returns `deliver(id, kind,
// …)`, through which a worker's task source fires what the worker sent.
(function (native) {
  'use strict';
  const g = globalThis;
  const defineProperty = Object.defineProperty;
  const { EventTarget, Event, MessageEvent, ErrorEvent } = g;
  const dispatch = EventTarget.prototype.dispatchEvent;
  const ids = new WeakMap();
  // Running workers stay reachable until their thread ends.
  const running = new Map();
  const handlers = new WeakMap();
  const recordOf = native.private.get;
  const messages = () => recordOf(g); // of `message.js`, which comes later

  function idOf(w) {
    const id = ids.get(w);
    if (id === undefined) throw new TypeError('Illegal invocation');
    return id;
  }

  class Worker extends EventTarget {
    constructor(url, options) {
      super();
      let type = 'classic';
      let name = '';
      let credentials = 'same-origin';
      if (options !== undefined && options !== null) {
        if (typeof options !== 'object' && typeof options !== 'function') {
          throw new TypeError("Failed to construct 'Worker': The provided value is not of type 'WorkerOptions'.");
        }
        if (options.type !== undefined) type = String(options.type);
        if (options.name !== undefined) name = String(options.name);
        if (options.credentials !== undefined) credentials = String(options.credentials);
      }
      if (type !== 'classic' && type !== 'module') {
        throw new TypeError(`Failed to construct 'Worker': '${type}' is not a valid WorkerType.`);
      }
      if (!['omit', 'same-origin', 'include'].includes(credentials)) {
        throw new TypeError("Failed to construct 'Worker': '" + credentials
          + "' is not a valid RequestCredentials.");
      }
      const id = native.spawn(String(url), name, type, credentials);
      ids.set(this, id);
      handlers.set(this, {});
      running.set(id, this);
    }

    postMessage(message, options) {
      if (arguments.length < 1) {
        throw new TypeError("Failed to execute 'postMessage' on 'Worker': 1 argument required, but only 0 present.");
      }
      const id = idOf(this);
      const m = messages().seal(message, options); // E161-M1
      native.post(id, m.sent);
      m.start();
    }

    terminate() {
      const id = idOf(this);
      running.delete(id);
      native.terminate(id);
    }
  }
  defineProperty(Worker.prototype, Symbol.toStringTag, { value: 'Worker', configurable: true });
  for (const n of ['message', 'messageerror', 'error']) {
    defineProperty(Worker.prototype, 'on' + n, {
      get() { return handlers.get(this)[n] || null; },
      set(v) { handlers.get(this)[n] = typeof v === 'function' || (typeof v === 'object' && v !== null) ? v : null; },
      enumerable: true,
      configurable: true,
    });
  }
  defineProperty(g, 'Worker', { value: Worker, writable: true, configurable: true });

  return function deliver(id, kind, a, b, c, d) {
    if (kind === 'end') {
      running.delete(id);
      return;
    }
    const w = running.get(id);
    if (!w) return;
    let ev;
    if (kind === 'message') {
      const m = messages().open(a);
      ev = new MessageEvent(m ? 'message' : 'messageerror', { ports: m ? m.ports : [] });
      if (m) ev.__sf_data = m.data; // `undefined` stays undefined (the init dictionary would make it null)
    } else if (kind === 'error') {
      ev = new ErrorEvent('error', { message: a, filename: b, lineno: c, colno: d, cancelable: true });
    } else ev = new Event('error');
    dispatch.call(w, ev);
  };
})
