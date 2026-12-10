// E102-M2: `WebSocket` (HTML §9.3) over the natives of `websocket.rs`:
// `parse(url)` (the resolved ws: / wss: URL, or null), `connect(url,
// protocols, deliver)` (a connection handle; the socket's events come back
// as `deliver(kind, a, b, c)` tasks), `send(handle, data)` (the byte count;
// a null handle only measures) and `close(handle, code, reason)`.
(function (native) {
  'use strict';
  const g = globalThis;
  const defineProperty = Object.defineProperty;
  const { EventTarget, Event, MessageEvent, CloseEvent, Blob, URL, TextEncoder } = g;
  const dispatch = EventTarget.prototype.dispatchEvent;
  const domErr = (name, msg) => new g.DOMException(msg || name, name);
  const CONNECTING = 0;
  const OPEN = 1;
  const CLOSING = 2;
  const CLOSED = 3;
  // RFC 6455 §4.1: a subprotocol is a non-empty RFC 7230 token.
  const TOKEN = /^[!#$%&'*+\-.^_`|~0-9A-Za-z]+$/;

  const WS = new WeakMap();
  const ws = (o) => {
    const s = WS.get(o);
    if (!s) throw new TypeError('Illegal invocation');
    return s;
  };

  // One event from the socket thread, run as a task.
  function deliver(t, kind, a, b, c) {
    const s = WS.get(t);
    if (kind === 'sent') {
      s.buffered -= a;
    } else if (kind === 'open') {
      if (s.state !== CONNECTING) return;
      s.state = OPEN;
      s.protocol = a;
      s.extensions = b;
      dispatch.call(t, new Event('open'));
    } else if (kind === 'message') {
      if (s.state !== OPEN) return;
      const data = typeof a === 'string' || s.binaryType === 'arraybuffer' ? a : new Blob([a]);
      dispatch.call(t, new MessageEvent('message', { data, origin: new URL(s.url).origin }));
    } else if (kind === 'close') {
      s.state = CLOSED;
      // close() while connecting failed the connection (§9.3.3).
      const clean = c && !s.failed;
      if (!clean) dispatch.call(t, new Event('error'));
      const init = clean ? { wasClean: true, code: a, reason: b } : { wasClean: false, code: 1006, reason: '' };
      dispatch.call(t, new CloseEvent('close', init));
    }
  }

  class WebSocket extends EventTarget {
    constructor(url, protocols = []) {
      if (arguments.length < 1) throw new TypeError("Failed to construct 'WebSocket': 1 argument required");
      super();
      const href = native.parse(String(url));
      if (href === null) throw domErr('SyntaxError', `The URL '${url}' is invalid.`);
      if (typeof protocols === 'string' || typeof protocols !== 'object' || protocols === null
        || typeof protocols[Symbol.iterator] !== 'function') {
        protocols = [protocols];
      }
      protocols = Array.from(protocols, String);
      const seen = new Set();
      for (const p of protocols) {
        if (!TOKEN.test(p) || seen.has(p.toLowerCase())) {
          throw domErr('SyntaxError', `The subprotocol '${p}' is invalid.`);
        }
        seen.add(p.toLowerCase());
      }
      const s = {
        url: href, state: CONNECTING, protocol: '', extensions: '', buffered: 0,
        binaryType: 'blob', failed: false, handle: null,
      };
      WS.set(this, s);
      s.handle = native.connect(href, protocols, (kind, a, b, c) => deliver(this, kind, a, b, c));
    }
    get url() { return ws(this).url; }
    get readyState() { return ws(this).state; }
    get bufferedAmount() { return ws(this).buffered; }
    get protocol() { return ws(this).protocol; }
    get extensions() { return ws(this).extensions; }
    get binaryType() { return ws(this).binaryType; }
    set binaryType(v) {
      const s = ws(this);
      v = String(v);
      if (v === 'blob' || v === 'arraybuffer') s.binaryType = v;
    }
    send(data) {
      const s = ws(this);
      if (arguments.length < 1) throw new TypeError("Failed to execute 'send' on 'WebSocket': 1 argument required");
      if (s.state === CONNECTING) throw domErr('InvalidStateError', 'Still in CONNECTING state.');
      const binary = data instanceof Blob || data instanceof ArrayBuffer || ArrayBuffer.isView(data);
      // After close() the data is counted but not sent (§9.3.4).
      s.buffered += native.send(s.state === OPEN ? s.handle : null, binary ? data : String(data));
    }
    close(code, reason) {
      const s = ws(this);
      if (code !== undefined) {
        // [Clamp] unsigned short
        code = Number(code);
        code = Number.isNaN(code) ? 0 : Math.min(Math.max(Math.round(code), 0), 65535);
        if (code !== 1000 && (code < 3000 || code > 4999)) {
          throw domErr('InvalidAccessError', `The code must be 1000 or between 3000 and 4999. ${code} is neither.`);
        }
      }
      if (reason !== undefined) {
        reason = String(reason);
        if (new TextEncoder().encode(reason).length > 123) {
          throw domErr('SyntaxError', 'The close reason must not be greater than 123 UTF-8 bytes.');
        }
      }
      if (s.state === CLOSING || s.state === CLOSED) return;
      s.failed = s.state === CONNECTING;
      s.state = CLOSING;
      if (code === undefined && reason !== undefined) code = 1000;
      native.close(s.handle, code, reason === undefined ? '' : reason);
    }
  }
  for (const n of ['open', 'message', 'error', 'close']) {
    const key = 'on' + n;
    defineProperty(WebSocket.prototype, key, {
      get() { return ws(this)[key] || null; },
      set(v) { ws(this)[key] = typeof v === 'function' || (v !== null && typeof v === 'object') ? v : null; },
      enumerable: true,
      configurable: true,
    });
  }
  for (const [k, v] of [['CONNECTING', CONNECTING], ['OPEN', OPEN], ['CLOSING', CLOSING], ['CLOSED', CLOSED]]) {
    for (const t of [WebSocket, WebSocket.prototype]) defineProperty(t, k, { value: v, enumerable: true });
  }
  defineProperty(WebSocket.prototype, Symbol.toStringTag, { value: 'WebSocket', configurable: true });
  defineProperty(g, 'WebSocket', { value: WebSocket, writable: true, configurable: true });
})
