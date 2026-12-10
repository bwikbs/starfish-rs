// E102-M3: `EventSource` (HTML §9.2) over the natives of `eventsource.rs`:
// `resolve(url)` (the absolute URL, or null), `open(url, withCredentials,
// onTask)` (starts the connection thread; `onTask(kind, ...)` runs as a task
// for each `open` / `message` / `error` / `fail` it reports) and
// `close(handle)`.
(function (native) {
  'use strict';
  const g = globalThis;
  const defineProperty = Object.defineProperty;
  const EventTarget = g.EventTarget;
  const dispatch = EventTarget.prototype.dispatchEvent;
  const CONNECTING = 0;
  const OPEN = 1;
  const CLOSED = 2;

  const ES = new WeakMap();
  const es = (o) => {
    const s = ES.get(o);
    if (!s) throw new TypeError('Illegal invocation');
    return s;
  };
  const fire = (target, ev) => {
    ev.__sf_trusted = true;
    dispatch.call(target, ev);
  };

  class EventSource extends EventTarget {
    constructor(url, init) {
      if (arguments.length < 1) throw new TypeError("Failed to construct 'EventSource': 1 argument required");
      super();
      const href = native.resolve(String(url));
      if (href === null) throw new g.DOMException('Invalid URL: ' + url, 'SyntaxError');
      const s = { url: href, cred: !!(init && init.withCredentials), state: CONNECTING, origin: '' };
      ES.set(this, s);
      s.handle = native.open(href, s.cred, (kind, a, b, c) => {
        if (s.state === CLOSED) return;
        if (kind === 'open') {
          s.state = OPEN;
          s.origin = a;
          fire(this, new g.Event('open'));
        } else if (kind === 'message') {
          fire(this, new g.MessageEvent(a, { data: b, origin: s.origin, lastEventId: c }));
        } else {
          // `error`: reconnecting; `fail`: for good.
          s.state = kind === 'error' ? CONNECTING : CLOSED;
          fire(this, new g.Event('error'));
        }
      });
    }
    get url() { return es(this).url; }
    get withCredentials() { return es(this).cred; }
    get readyState() { return es(this).state; }
    close() {
      const s = es(this);
      s.state = CLOSED;
      native.close(s.handle);
    }
  }
  const proto = EventSource.prototype;
  const handlers = new WeakMap();
  for (const n of ['open', 'message', 'error']) {
    defineProperty(proto, 'on' + n, {
      get() {
        const h = handlers.get(this);
        return (h && h[n]) || null;
      },
      set(v) {
        let h = handlers.get(this);
        if (!h) handlers.set(this, (h = {}));
        h[n] = typeof v === 'function' || (v !== null && typeof v === 'object') ? v : null;
      },
      enumerable: true,
      configurable: true,
    });
  }
  const states = { CONNECTING, OPEN, CLOSED };
  for (const k of Object.keys(states)) {
    defineProperty(EventSource, k, { value: states[k], enumerable: true });
    defineProperty(proto, k, { value: states[k], enumerable: true });
  }
  defineProperty(proto, Symbol.toStringTag, { value: 'EventSource', configurable: true });
  defineProperty(g, 'EventSource', { value: EventSource, writable: true, configurable: true });
})
