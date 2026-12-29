// E98-M5: `XMLHttpRequest` (XHR Standard) on the Fetch internals that
// `fetch.js` returns (`F`) and the natives of `fetch.rs`. An async request
// reports its answer in a later task
// (readystatechange 2 / 3 / 4, progress, load, loadend), a sync one at once.
(function (native, F) {
  'use strict';
  const g = globalThis;
  const defineProperty = Object.defineProperty;
  const EventTarget = g.EventTarget;
  const dispatch = EventTarget.prototype.dispatchEvent;
  const domErr = (name, msg) => new g.DOMException(msg || name, name);
  const { URL } = g;
  // E198-M3: a worker has no documents, and may block.
  const inWorker = () => g.document === undefined;
  const UNSENT = 0;
  const OPENED = 1;
  const HEADERS_RECEIVED = 2;
  const LOADING = 3;
  const DONE = 4;

  const handlers = new WeakMap();
  function handlerProps(proto, names) {
    for (const n of names) {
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
  }
  function fire(target, type, loaded, total) {
    const ev = loaded === undefined ? new g.Event(type)
      : new g.ProgressEvent(type, { lengthComputable: total > 0, loaded, total });
    dispatch.call(target, ev);
  }

  let internal = false;
  class XMLHttpRequestEventTarget extends EventTarget {
    constructor() {
      if (new.target === XMLHttpRequestEventTarget) throw new TypeError('Illegal constructor');
      super();
    }
  }
  handlerProps(XMLHttpRequestEventTarget.prototype, ['loadstart', 'progress', 'abort', 'error', 'load', 'timeout', 'loadend']);
  class XMLHttpRequestUpload extends XMLHttpRequestEventTarget {
    constructor() {
      if (!internal) throw new TypeError('Illegal constructor');
      super();
    }
  }

  const XS = new WeakMap();
  const xs = (o) => {
    const s = XS.get(o);
    if (!s) throw new TypeError('Illegal invocation');
    return s;
  };
  // A MIME type's `charset` parameter, or null.
  function charsetOf(type) {
    const m = type && /;\s*charset\s*=\s*"?([^";\s]+)/i.exec(type);
    return m ? m[1] : null;
  }
  function finalMime(s) {
    if (s.override !== null) return s.override;
    const ct = s.res ? F.getCombined(s.res.headers, 'content-type') : null;
    return ct === null ? 'text/xml' : ct;
  }
  const isXml = (e) => e === 'text/xml' || e === 'application/xml' || /\+xml$/.test(e);

  class XMLHttpRequest extends XMLHttpRequestEventTarget {
    constructor() {
      super();
      internal = true;
      let upload;
      try {
        upload = new XMLHttpRequestUpload();
      } finally {
        internal = false;
      }
      XS.set(this, {
        state: UNSENT, method: 'GET', url: '', sync: false, headers: [], send: false,
        timeout: 0, credentials: false, upload, uploadDone: false, responseType: '',
        override: null, res: null, cache: undefined, gen: 0,
      });
    }
    get readyState() { return xs(this).state; }
    get upload() { return xs(this).upload; }
    get timeout() { return xs(this).timeout; }
    set timeout(v) {
      const s = xs(this);
      if (s.sync && s.state === OPENED) throw domErr('InvalidAccessError', 'timeout cannot be set for a synchronous request');
      s.timeout = Number(v) >>> 0;
      if (s.expire) s.expire();
    }
    get withCredentials() { return xs(this).credentials; }
    set withCredentials(v) {
      const s = xs(this);
      if ((s.state !== UNSENT && s.state !== OPENED) || s.send) throw domErr('InvalidStateError');
      s.credentials = !!v;
    }
    open(method, url, async, user, password) {
      const s = xs(this);
      if (arguments.length < 2) throw new TypeError("Failed to execute 'open': 2 arguments required");
      const m = F.byteString(method);
      if (!F.isToken(m)) throw domErr('SyntaxError', `'${m}' is not a valid HTTP method`);
      if (F.FORBIDDEN_METHODS.has(m.toUpperCase())) throw domErr('SecurityError', `'${m}' HTTP method is unsupported`);
      let u;
      try {
        u = native.resolve(String(url));
      } catch (e) {
        throw domErr('SyntaxError', `Invalid URL: ${url}`);
      }
      // E198-M3: what is given here goes over what the URL has.
      const given = (v) => v !== undefined && v !== null;
      if ((given(user) || given(password)) && /^https?:/.test(u)) {
        const to = new URL(u);
        if (given(user)) to.username = String(user);
        if (given(password)) to.password = String(password);
        u = to.href;
      }
      const sync = arguments.length > 2 && !async;
      if (sync && !inWorker() && (s.timeout !== 0 || s.responseType !== '')) {
        throw domErr('InvalidAccessError', 'synchronous requests cannot have timeout or responseType');
      }
      s.gen++;
      if (s.drop) s.drop();
      Object.assign(s, {
        method: F.normalizeMethod(m), url: u, sync, headers: [], send: false, res: null,
        cache: undefined, uploadDone: false,
      });
      if (s.state !== OPENED) {
        s.state = OPENED;
        fire(this, 'readystatechange');
      }
    }
    setRequestHeader(name, value) {
      if (arguments.length < 2) throw new TypeError("Failed to execute 'setRequestHeader': 2 arguments required");
      value = F.byteString(value);
      const s = xs(this);
      if (s.state !== OPENED || s.send) throw domErr('InvalidStateError');
      const n = F.byteString(name);
      if (!F.isToken(n)) throw domErr('SyntaxError', `'${n}' is not a valid header name`);
      let v;
      try {
        v = F.checkValue(value);
      } catch (e) {
        throw domErr('SyntaxError', `'${value}' is not a valid header value`);
      }
      if (F.forbiddenRequestHeader(n, v)) return;
      const old = s.headers.find(([k]) => k.toLowerCase() === n.toLowerCase());
      if (old) old[1] += ', ' + v;
      else s.headers.push([n, v]);
    }
    send(body) {
      const s = xs(this);
      if (s.state !== OPENED || s.send) throw domErr('InvalidStateError');
      if (s.method === 'GET' || s.method === 'HEAD') body = null;
      let extracted = null;
      if (body !== undefined && body !== null) {
        if (typeof body === 'object' && body.nodeType === 9 && body.documentElement) {
          extracted = { buf: native.encode(body.documentElement.outerHTML), type: 'text/html;charset=UTF-8' };
        } else {
          extracted = F.extractBody(body);
        }
      }
      const headers = s.headers.slice();
      if (extracted && extracted.type !== null && !F.getAll(headers, 'content-type').length) {
        headers.push(['Content-Type', extracted.type]);
      }
      s.uploadDone = extracted === null;
      s.send = true;
      const gen = s.gen;
      const total = extracted ? extracted.buf.byteLength : 0;
      if (!s.sync) {
        fire(this, 'loadstart', 0, 0);
        if (extracted) fire(s.upload, 'loadstart', 0, total);
        if (s.gen !== gen || !s.send) return;
      }
      let res = null;
      let error = null;
      const start = Date.now();
      // E162-M2: the answer comes later, or the timeout does.
      let clock;
      const later = (answer, why) => {
        if (s.gen !== gen || !s.send) return;
        s.drop();
        arrive(answer, why || (answer ? null : 'error'));
      };
      try {
        res = F.netFetch({
          method: s.method, url: F.stripFragment(s.url), headers, body: extracted ? extracted.buf : null,
          mode: 'cors', credentials: s.credentials ? 'include' : 'same-origin', redirect: 'follow',
          referrer: 'client', referrerPolicy: '',
        }, s.sync ? undefined : (answer) => later(answer));
      } catch (e) {
        error = 'error';
      }
      if (!error && s.timeout > 0 && Date.now() - start > s.timeout) error = 'timeout';
      if (s.sync) {
        if (error) {
          s.state = DONE;
          s.send = false;
          throw domErr(error === 'timeout' ? 'TimeoutError' : 'NetworkError', 'Failed to load ' + s.url);
        }
        s.res = res;
        s.uploadDone = true;
        done(this, s);
        return;
      }
      const arrive = (res, error) => {
        if (s.gen !== gen) return;
        if (error) {
          requestError(this, s, error);
          return;
        }
        if (!s.uploadDone) {
          s.uploadDone = true;
          for (const t of ['progress', 'load', 'loadend']) fire(s.upload, t, total, total);
          if (s.gen !== gen) return;
        }
        s.res = res;
        s.state = HEADERS_RECEIVED;
        fire(this, 'readystatechange');
        if (s.gen !== gen) return;
        const len = res.body ? res.body.byteLength : 0;
        if (len > 0) {
          s.state = LOADING;
          fire(this, 'readystatechange');
          if (s.gen !== gen) return;
          fire(this, 'progress', len, len);
        } else {
          fire(this, 'progress', 0, 0);
        }
        if (s.gen !== gen) return;
        done(this, s);
      };
      if (typeof res !== 'function') {
        g.setTimeout(() => arrive(res, error), 0);
        return;
      }
      s.drop = () => {
        s.drop = s.expire = null;
        g.clearTimeout(clock);
        res();
      };
      s.expire = () => {
        g.clearTimeout(clock);
        if (s.timeout) clock = g.setTimeout(() => later(null, 'timeout'), Math.max(0, start + s.timeout - Date.now()));
      };
      s.expire();
    }
    abort() {
      const s = xs(this);
      s.gen++;
      if (s.drop) s.drop();
      if ((s.state === OPENED && s.send) || s.state === HEADERS_RECEIVED || s.state === LOADING) {
        requestError(this, s, 'abort');
      }
      if (s.state === DONE) {
        s.state = UNSENT;
        s.res = null;
      }
    }
    get responseURL() {
      const s = xs(this);
      return s.res ? F.stripFragment(s.res.url) : '';
    }
    get status() {
      const s = xs(this);
      return s.res ? s.res.status : 0;
    }
    get statusText() {
      const s = xs(this);
      return s.res ? s.res.statusText : '';
    }
    getResponseHeader(name) {
      const s = xs(this);
      const n = F.byteString(name).toLowerCase();
      return s.res ? F.getCombined(s.res.headers, n) : null;
    }
    getAllResponseHeaders() {
      const s = xs(this);
      if (!s.res) return '';
      return F.sortAndCombine(s.res.headers).map(([n, v]) => `${n}: ${v}\r\n`).join('');
    }
    overrideMimeType(mime) {
      const s = xs(this);
      if (s.state === LOADING || s.state === DONE) throw domErr('InvalidStateError');
      const m = String(mime);
      s.override = F.essence(m) ? m : 'application/octet-stream';
    }
    get responseType() { return xs(this).responseType; }
    set responseType(v) {
      const s = xs(this);
      const t = String(v);
      if (!['', 'arraybuffer', 'blob', 'document', 'json', 'text'].includes(t)) return;
      if (t === 'document' && inWorker()) return;
      if (s.state === LOADING || s.state === DONE) throw domErr('InvalidStateError');
      if (s.sync && s.state === OPENED && !inWorker()) throw domErr('InvalidAccessError', 'responseType cannot be set for a synchronous request');
      s.responseType = t;
    }
    get responseText() {
      const s = xs(this);
      if (s.responseType !== '' && s.responseType !== 'text') throw domErr('InvalidStateError');
      if (s.state !== LOADING && s.state !== DONE) return '';
      return text(s);
    }
    get response() {
      const s = xs(this);
      if (s.responseType === '' || s.responseType === 'text') {
        return s.state === LOADING || s.state === DONE ? text(s) : '';
      }
      if (s.state !== DONE || !s.res) return null;
      if (s.cache !== undefined) return s.cache;
      const body = s.res.body ? new Uint8Array(s.res.body) : new Uint8Array(0);
      switch (s.responseType) {
        case 'arraybuffer':
          s.cache = body.slice().buffer;
          break;
        case 'blob':
          s.cache = new g.Blob([body], { type: F.blobType(finalMime(s)) });
          break;
        case 'json':
          try {
            s.cache = JSON.parse(native.decode(body));
          } catch (e) {
            s.cache = null;
          }
          break;
        default:
          s.cache = documentOf(s, true);
      }
      return s.cache;
    }
    get responseXML() {
      const s = xs(this);
      if (s.responseType !== '' && s.responseType !== 'document') throw domErr('InvalidStateError');
      if (s.state !== DONE || !s.res) return null;
      if (s.cache === undefined) s.cache = documentOf(s, s.responseType === 'document');
      return s.cache;
    }
  }
  const proto = XMLHttpRequest.prototype;
  function text(s) {
    if (!s.res || !s.res.body) return '';
    return native.decode(new Uint8Array(s.res.body), charsetOf(finalMime(s)));
  }
  // shortcut: a document via DOMParser, without a `<meta charset>` scan; add it when a
  // page of another encoding is fetched so.
  function documentOf(s, html) {
    const e = F.essence(finalMime(s));
    const type = e === 'text/html' && html ? 'text/html' : isXml(e) ? 'application/xml' : null;
    if (type === null || typeof g.DOMParser !== 'function') return null;
    try {
      const doc = new g.DOMParser().parseFromString(text(s), type), root = doc.documentElement;
      return root && root.namespaceURI === 'http://www.mozilla.org/newlayout/xml/parsererror.xml' ? null : doc; // E157-M3
    } catch (err) {
      return null;
    }
  }
  // XHR §3.6.6 "handle response end-of-body" (after the last progress).
  function done(xhr, s) {
    s.state = DONE;
    s.send = false;
    fire(xhr, 'readystatechange');
    const len = s.res && s.res.body ? s.res.body.byteLength : 0;
    fire(xhr, 'load', len, len);
    fire(xhr, 'loadend', len, len);
  }
  // XHR §3.6.6 "request error steps" for `event` (error / abort / timeout).
  function requestError(xhr, s, event) {
    s.state = DONE;
    s.send = false;
    s.res = null;
    fire(xhr, 'readystatechange');
    if (!s.uploadDone) {
      s.uploadDone = true;
      fire(s.upload, event, 0, 0);
      fire(s.upload, 'loadend', 0, 0);
    }
    fire(xhr, event, 0, 0);
    fire(xhr, 'loadend', 0, 0);
  }
  handlerProps(proto, ['readystatechange']);
  const states = { UNSENT, OPENED, HEADERS_RECEIVED, LOADING, DONE };
  for (const k of Object.keys(states)) {
    defineProperty(XMLHttpRequest, k, { value: states[k], enumerable: true });
    defineProperty(proto, k, { value: states[k], enumerable: true });
  }
  for (const C of [XMLHttpRequestEventTarget, XMLHttpRequestUpload, XMLHttpRequest]) {
    defineProperty(C.prototype, Symbol.toStringTag, { value: C.name, configurable: true });
    defineProperty(g, C.name, { value: C, writable: true, configurable: true });
  }
})
