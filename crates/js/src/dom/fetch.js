// E98-M5: the Fetch API — `Headers`, `Request`, `Response`, the Body mixin,
// `fetch` — plus the `AbortSignal` statics, around the natives `fetch.rs`
// passes in. Returns the internals `xhr.js` shares (body extraction, header
// checks, the CORS-checked network fetch).
(function (native) {
  'use strict';
  const g = globalThis;
  const defineProperty = Object.defineProperty;
  const hide = (o, k, v) => defineProperty(o, k, { value: v, writable: true, configurable: true });
  const tag = (C, name) => defineProperty(C.prototype, Symbol.toStringTag, { value: name, configurable: true });
  const expose = (C) => defineProperty(g, C.name, { value: C, writable: true, configurable: true });
  const lower = (s) => s.toLowerCase();

  // --- byte strings, header names and values (Fetch §2.2) ---
  function byteString(v) {
    const s = String(v);
    for (let i = 0; i < s.length; i++) {
      if (s.charCodeAt(i) > 0xff) throw new TypeError('Value is not a valid ByteString');
    }
    return s;
  }
  const TOKEN = /^[!#$%&'*+\-.^_`|~0-9A-Za-z]+$/;
  const isToken = (s) => TOKEN.test(s);
  const normalize = (v) => v.replace(/^[\t\n\r ]+|[\t\n\r ]+$/g, '');
  const validValue = (v) => !/[\0\r\n]/.test(v);
  function checkName(n) {
    n = byteString(n);
    if (!isToken(n)) throw new TypeError(`Invalid header name: ${n}`);
    return n;
  }
  function checkValue(v) {
    v = normalize(byteString(v));
    if (!validValue(v)) throw new TypeError(`Invalid header value: ${v}`);
    return v;
  }
  const FORBIDDEN = new Set(['accept-charset', 'accept-encoding', 'access-control-request-headers',
    'access-control-request-method', 'connection', 'content-length', 'cookie', 'cookie2', 'date',
    'dnt', 'expect', 'host', 'keep-alive', 'origin', 'referer', 'set-cookie', 'te', 'trailer',
    'transfer-encoding', 'upgrade', 'via']);
  const OVERRIDE = new Set(['x-http-method', 'x-http-method-override', 'x-method-override']);
  const FORBIDDEN_METHODS = new Set(['CONNECT', 'TRACE', 'TRACK']);
  // "get, decode, and split": commas outside quoted strings separate values.
  function splitList(v) {
    const out = [];
    let cur = '';
    let quoted = false;
    for (let i = 0; i < v.length; i++) {
      const c = v[i];
      if (quoted && c === '\\' && i + 1 < v.length) cur += v[++i];
      else if (c === '"') quoted = !quoted;
      else if (c === ',' && !quoted) { out.push(cur.trim()); cur = ''; } else cur += c;
    }
    out.push(cur.trim());
    return out;
  }
  function forbiddenRequestHeader(name, value) {
    const n = lower(name);
    if (FORBIDDEN.has(n) || n.startsWith('proxy-') || n.startsWith('sec-')) return true;
    return OVERRIDE.has(n) && splitList(value).some((m) => FORBIDDEN_METHODS.has(m.toUpperCase()));
  }
  const forbiddenResponseHeader = (n) => n === 'set-cookie' || n === 'set-cookie2';
  // CORS-safelisted request-header (Fetch §2.2.2).
  // shortcut: `range` is never safelisted, add it with Range requests.
  const UNSAFE_BYTE = /[\x00-\x08\x0a-\x1f"():<>?@[\\\]{}\x7f]/;
  const SIMPLE_TYPES = ['application/x-www-form-urlencoded', 'multipart/form-data', 'text/plain'];
  function safelisted(name, value) {
    if (value.length > 128) return false;
    switch (lower(name)) {
      case 'accept':
        return !UNSAFE_BYTE.test(value);
      case 'accept-language':
      case 'content-language':
        return /^[0-9A-Za-z *,\-.;=]*$/.test(value);
      case 'content-type':
        return !UNSAFE_BYTE.test(value) && SIMPLE_TYPES.includes(essence(value));
      default:
        return false;
    }
  }
  const NO_CORS_NAMES = ['accept', 'accept-language', 'content-language', 'content-type'];
  const SAFE_RESPONSE = ['cache-control', 'content-language', 'content-length', 'content-type',
    'expires', 'last-modified', 'pragma'];
  const SIMPLE_METHODS = ['GET', 'HEAD', 'POST'];
  // A MIME type's essence (`type/subtype`, lowercase), '' when unparsable.
  function essence(v) {
    const e = lower(v.split(';')[0].trim());
    return /^[^\s/]+\/[^\s/]+$/.test(e) ? e : '';
  }
  // A Content-Type value as a Blob type: lowercase type and parameter names.
  function blobType(v) {
    if (v === null || !essence(v)) return '';
    const parts = v.split(';');
    return [essence(v)].concat(parts.slice(1).map((p) => {
      const i = p.indexOf('=');
      return i < 0 ? lower(p.trim()) : lower(p.slice(0, i).trim()) + '=' + p.slice(i + 1).trim();
    }).filter((p) => p)).join(';');
  }

  // --- Headers ---
  const HS = new WeakMap();
  const hs = (o) => {
    const s = HS.get(o);
    if (!s) throw new TypeError('Illegal invocation');
    return s;
  };
  function sortAndCombine(list) {
    const names = [...new Set(list.map(([n]) => lower(n)))].sort();
    const out = [];
    for (const n of names) {
      const vals = list.filter(([m]) => lower(m) === n).map(([, v]) => v);
      if (n === 'set-cookie') vals.forEach((v) => out.push([n, v]));
      else out.push([n, vals.join(', ')]);
    }
    return out;
  }
  const getAll = (list, n) => list.filter(([m]) => lower(m) === n).map(([, v]) => v);
  const getCombined = (list, n) => {
    const vals = getAll(list, lower(n));
    return vals.length ? vals.join(', ') : null;
  };
  // Append (or, `replace`, set) under the guard; `false` when ignored.
  function headerAppend(s, name, value, replace) {
    name = checkName(name);
    value = checkValue(value);
    const n = lower(name);
    if (s.guard === 'immutable') throw new TypeError('Headers are immutable');
    if (s.guard === 'request' && forbiddenRequestHeader(name, value)) return false;
    if (s.guard === 'response' && forbiddenResponseHeader(n)) return false;
    if (s.guard === 'request-no-cors') {
      if (!NO_CORS_NAMES.includes(n)) return false;
      const old = replace ? null : getCombined(s.list, n);
      if (!safelisted(n, old === null ? value : old + ', ' + value)) return false;
    }
    if (replace) {
      const i = s.list.findIndex(([m]) => lower(m) === n);
      if (i >= 0) {
        s.list[i][1] = value;
        s.list = s.list.filter(([m], j) => j <= i || lower(m) !== n);
        return true;
      }
    }
    // Later values keep the first one's name casing (Fetch §2.2.2 append).
    const first = s.list.find(([m]) => lower(m) === n);
    s.list.push([first ? first[0] : name, value]);
    return true;
  }
  function fillHeaders(s, init) {
    if (init === undefined) return;
    if (init === null || (typeof init !== 'object' && typeof init !== 'function')) {
      throw new TypeError('Headers init must be an object');
    }
    if (HS.has(init)) {
      for (const [n, v] of hs(init).list) headerAppend(s, n, v, false);
      return;
    }
    const iter = init[Symbol.iterator];
    if (iter !== undefined) {
      if (typeof iter !== 'function') throw new TypeError('Headers init is not iterable');
      const pairs = [];
      for (const p of init) {
        if (p === null || typeof p !== 'object') throw new TypeError('Header pair is not a sequence');
        const pair = [...p].map(byteString);
        if (pair.length !== 2) throw new TypeError('Header pair must have exactly two items');
        pairs.push(pair);
      }
      for (const [n, v] of pairs) headerAppend(s, n, v, false);
      return;
    }
    const pairs = [];
    for (const k of Reflect.ownKeys(init)) {
      const d = Reflect.getOwnPropertyDescriptor(init, k);
      if (d === undefined || !d.enumerable) continue;
      pairs.push([byteString(k), byteString(init[k])]);
    }
    for (const [n, v] of pairs) headerAppend(s, n, v, false);
  }
  function makeHeaders(guard, list) {
    const h = Object.create(Headers.prototype);
    HS.set(h, { list: list || [], guard });
    return h;
  }
  class Headers {
    constructor(init) {
      const s = { list: [], guard: 'none' };
      HS.set(this, s);
      fillHeaders(s, init);
    }
    append(name, value) {
      headerAppend(hs(this), name, value, false);
    }
    set(name, value) {
      headerAppend(hs(this), name, value, true);
    }
    delete(name) {
      const s = hs(this);
      name = checkName(name);
      const n = lower(name);
      if (s.guard === 'immutable') throw new TypeError('Headers are immutable');
      if (s.guard === 'request' && forbiddenRequestHeader(name, '')) return;
      if (s.guard === 'request-no-cors' && !NO_CORS_NAMES.includes(n)) return;
      if (s.guard === 'response' && forbiddenResponseHeader(n)) return;
      s.list = s.list.filter(([m]) => lower(m) !== n);
    }
    get(name) {
      return getCombined(hs(this).list, checkName(name));
    }
    getSetCookie() {
      return getAll(hs(this).list, 'set-cookie');
    }
    has(name) {
      const n = lower(checkName(name));
      return hs(this).list.some(([m]) => lower(m) === n);
    }
    forEach(cb, thisArg) {
      const s = hs(this);
      if (typeof cb !== 'function') throw new TypeError('forEach callback is not a function');
      for (let i = 0; ; i++) {
        const pairs = sortAndCombine(s.list);
        if (i >= pairs.length) break;
        cb.call(thisArg, pairs[i][1], pairs[i][0], this);
      }
    }
    entries() {
      return headersIterator(this, 'entries');
    }
    keys() {
      return headersIterator(this, 'keys');
    }
    values() {
      return headersIterator(this, 'values');
    }
  }
  defineProperty(Headers.prototype, Symbol.iterator, { value: Headers.prototype.entries, writable: true, configurable: true });
  tag(Headers, 'Headers');
  const IteratorProto = Object.getPrototypeOf(Object.getPrototypeOf([][Symbol.iterator]()));
  const HI = new WeakMap();
  const HeadersIterator = Object.create(IteratorProto);
  hide(HeadersIterator, 'next', function next() {
    const it = HI.get(this);
    if (!it) throw new TypeError('Illegal invocation');
    const pairs = sortAndCombine(hs(it.h).list);
    if (it.i >= pairs.length) return { value: undefined, done: true };
    const [n, v] = pairs[it.i++];
    return { value: it.kind === 'keys' ? n : it.kind === 'values' ? v : [n, v], done: false };
  });
  defineProperty(HeadersIterator, Symbol.toStringTag, { value: 'Headers Iterator', configurable: true });
  function headersIterator(h, kind) {
    hs(h);
    const it = Object.create(HeadersIterator);
    HI.set(it, { h, kind, i: 0 });
    return it;
  }

  // --- FormData (XHR §4), E144-M5: entries are [name, string or File] ---
  const FD = new WeakMap();
  const fd = (o) => {
    const list = FD.get(o);
    if (!list) throw new TypeError('Illegal invocation');
    return list;
  };
  const usv = (v) => {
    if (typeof v === 'symbol') throw new TypeError('Cannot convert a Symbol value to a string');
    return String(v).toWellFormed();
  };
  const isBlob = (v) => typeof g.Blob === 'function' && v instanceof g.Blob;
  // "Create an entry": a Blob becomes a File, with the given name if any.
  function entry(args, what) {
    if (args.length < 2) {
      throw new TypeError(`Failed to execute '${what}' on 'FormData': 2 arguments required`);
    }
    const [name, value, filename] = args;
    if (!isBlob(value)) {
      if (args.length > 2) {
        throw new TypeError(`Failed to execute '${what}' on 'FormData': a filename needs a Blob`);
      }
      return [usv(name), usv(value)];
    }
    if (value instanceof g.File && filename === undefined) return [usv(name), value];
    const { type, lastModified } = value;
    return [usv(name), new g.File([value], filename === undefined ? value.name || 'blob' :
      usv(filename),
      lastModified === undefined ? { type } : { type, lastModified })];
  }
  class FormData {
    constructor(form, submitter) {
      const list = [];
      if (form !== undefined) {
        if (!g.HTMLFormElement || !(form instanceof g.HTMLFormElement)) {
          throw new TypeError('FormData: not an HTMLFormElement');
        }
        if (submitter !== undefined && submitter !== null) {
          const type = submitter instanceof g.HTMLButtonElement ||
            submitter instanceof g.HTMLInputElement ? submitter.type : '';
          if (type !== 'submit' &&
            type !== 'image') throw new TypeError('FormData: the submitter is not a submit button');
          if (submitter.form !== form) {
            throw new g.DOMException("The submitter is not owned by the form.", 'NotFoundError');
          }
        }
        for (const [n, v] of native.formEntries(form, submitter)) {
          list.push([n, v === null ? new g.File([], '', { type: 'application/octet-stream' }) : v]);
        }
      }
      FD.set(this, list);
      hide(this, '__sf_opaque', true); // not cloned (`worker/clone.rs`)
    }
    append(name, value) { const list = fd(this); list.push(entry(arguments, 'append')); }
    delete(name) { const list = fd(this); name = usv(name);
      list.splice(0, list.length, ...list.filter((e) => e[0] !== name)); }
    get(name) { name = usv(name); const e = fd(this).find((x) => x[0] === name); return e ? e[1] :
      null; }
    getAll(name) { name = usv(name); return fd(this).filter((e) => e[0] === name).map((e) => e[1]);
      }
    has(name) { name = usv(name); return fd(this).some((e) => e[0] === name); }
    set(name, value) {
      const list = fd(this), e = entry(arguments, 'set');
      const at = list.findIndex((x) => x[0] === e[0]);
      if (at < 0) { list.push(e); return; }
      const rest = list.slice(at + 1).filter((x) => x[0] !== e[0]);
      list.splice(at, list.length, e, ...rest);
    }
    entries() { return fdIterator(this, 'entries'); }
    keys() { return fdIterator(this, 'keys'); }
    values() { return fdIterator(this, 'values'); }
    forEach(cb, thisArg) {
      if (typeof cb !== 'function') throw new TypeError('forEach callback is not a function');
      const list = fd(this);
      for (let i = 0; i < list.length; i++) cb.call(thisArg, list[i][1], list[i][0], this);
    }
  }
  for (const k of ['append', 'delete', 'get', 'getAll', 'has', 'set', 'entries', 'keys', 'values',
    'forEach']) {
    defineProperty(FormData.prototype, k, { enumerable: true });
  }
  defineProperty(FormData.prototype, Symbol.iterator,
    { value: FormData.prototype.entries, writable: true, configurable: true });
  defineProperty(FormData, 'length', { value: 0, configurable: true });
  tag(FormData, 'FormData');
  expose(FormData);
  // Live iterators (WebIDL §3.7.10): entries changed mid-iteration show up.
  const FI = new WeakMap();
  const FormDataIterator = Object.create(IteratorProto);
  hide(FormDataIterator, 'next', function next() {
    const it = FI.get(this);
    if (!it) throw new TypeError('Illegal invocation');
    if (it.i >= it.list.length) return { value: undefined, done: true };
    const [n, v] = it.list[it.i++];
    return { value: it.kind === 'keys' ? n : it.kind === 'values' ? v : [n, v], done: false };
  });
  defineProperty(FormDataIterator, Symbol.toStringTag,
    { value: 'FormData Iterator', configurable: true });
  function fdIterator(o, kind) {
    const it = Object.create(FormDataIterator);
    FI.set(it, { list: fd(o), kind, i: 0 });
    return it;
  }

  // --- bodies (Fetch §5.2) ---
  const isFormData = (v) => typeof v === 'object' && FD.has(v);
  const isParams = (v) => typeof g.URLSearchParams === 'function' && v instanceof g.URLSearchParams;
  const isBuffer = (v) => v instanceof ArrayBuffer || ArrayBuffer.isView(v);
  // multipart/form-data (HTML §4.10.21.8) of a FormData's entries.
  function multipart(o) {
    const boundary = '----StarfishFormBoundary' + Math.random().toString(36).slice(2, 14);
    const lines = (t) => t.replace(/\r\n|\r|\n/g, '\r\n');
    const name = (t) => t.replace(/\n/g, '%0A').replace(/\r/g, '%0D').replace(/"/g, '%22');
    const parts = [];
    for (const [n, v] of fd(o)) {
      const head = `--${boundary}\r\nContent-Disposition: form-data; name="${name(lines(n))}"`;
      if (typeof v === 'string') parts.push(`${head}\r\n\r\n${lines(v)}\r\n`);
      else {
        const type = v.type || 'application/octet-stream';
        parts.push(`${head}; filename="${name(v.name)}"`,
          `\r\nContent-Type: ${type}\r\n\r\n`, v, '\r\n');
      }
    }
    parts.push(`--${boundary}--\r\n`);
    return { buf: native.bytes(new g.Blob(parts)), type:
      `multipart/form-data; boundary=${boundary}` };
  }
  // `{ buf: ArrayBuffer, type: string | null }`, or null for no body.
  // `streaming`: a ReadableStream may be one (`{ stream, type }`).
  function extractBody(v, streaming) {
    if (v === undefined || v === null) return null;
    if (streaming && isStream(v)) {
      if (unusable({ stream: v })) throw new TypeError('The stream is locked or disturbed');
      return { stream: v, type: null };
    }
    if (isBlob(v)) return { buf: native.bytes(v), type: v.type || null };
    if (isBuffer(v)) return { buf: native.bytes(v), type: null };
    if (isFormData(v)) return multipart(v);
    if (isParams(v)) return { buf: native.encode(String(v)), type: 'application/x-www-form-urlencoded;charset=UTF-8' };
    return { buf: native.encode(String(v)), type: 'text/plain;charset=UTF-8' };
  }
  // Body state of a Request / Response: `buf` (ArrayBuffer or null) and `used`,
  // or, once a script saw or gave it, the [SameObject] `stream`; the `signal`
  // aborting reads.
  const BS = new WeakMap();
  const bs = (o) => {
    const b = BS.get(o);
    if (!b) throw new TypeError('Illegal invocation');
    return b;
  };
  const setBody = (o, body, signal) => {
    BS.set(o, { buf: null, stream: null, used: false, signal: signal || null, ...body });
  };
  const hasBody = (b) => b.buf !== null || b.stream !== null;
  const copy = (buf) => (buf ? new Uint8Array(buf.slice(0)) : new Uint8Array(0));
  // E144-M4: the streams, evaluated when a page first needs one.
  // The globals stay accessors: Boa's inline cache takes a property that turned
  // from an accessor into a value for a getter still.
  const streams = native.streams;
  const replaced = new Map();
  for (const name of ['ReadableStream', 'ReadableStreamDefaultReader',
    'ReadableStreamDefaultController',
    'ReadableByteStreamController', 'WritableStream', 'WritableStreamDefaultWriter',
    'WritableStreamDefaultController', 'TransformStream', 'TransformStreamDefaultController',
    'CountQueuingStrategy', 'ByteLengthQueuingStrategy', 'TextEncoderStream',
      'TextDecoderStream']) {
    defineProperty(g, name, {
      get() { return replaced.has(name) ? replaced.get(name) : streams().interfaces[name]; },
      set(value) { replaced.set(name, value); },
      configurable: true,
    });
  }
  const isStream = (v) => typeof v === 'object' && v !== null && v.__sf_stream !== undefined &&
    streams().is(v);
  const disturbed = (b) => (b.stream ? streams().disturbed(b.stream) : b.used);
  const unusable = (b) => disturbed(b) || (b.stream !== null && streams().locked(b.stream));
  function bodyStream(o) {
    const b = bs(o);
    if (b.stream || b.buf === null) return b.stream;
    b.stream = streams().ofBytes(copy(b.buf));
    const { signal } = b;
    if (b.used) streams().lock(b.stream);
    else if (signal) {
      const abort = () => streams().error(b.stream, signal.reason);
      if (signal.aborted) abort(); else signal.addEventListener('abort', abort, { once: true });
    }
    return b.stream;
  }
  // The body of a clone; `o` keeps its own.
  function cloneBody(o) {
    const b = bs(o);
    if (unusable(b)) throw new TypeError('Body is already used');
    if (!b.stream) return { buf: b.buf };
    const [mine, stream] = streams().tee(b.stream, (v) => (ArrayBuffer.isView(v) ? v.slice() : v));
    b.stream = mine;
    return { stream };
  }
  if (typeof g.Blob === 'function') hide(g.Blob.prototype, 'stream',
    function stream() { return streams().ofBytes(new Uint8Array(native.bytes(this))); });
  function parseUrlencoded(text) {
    const out = new FormData();
    new g.URLSearchParams(text).forEach((v, k) => out.append(k, v));
    return out;
  }
  function parseMultipart(bytes, type) {
    const m = /;\s*boundary=("?)([^";]+)\1/i.exec(type);
    if (!m) throw new TypeError('Missing multipart boundary');
    // One character per byte, so a file's content survives.
    let raw = '';
    for (let i = 0; i < bytes.length; i += 8192) raw += String.fromCharCode(...bytes.subarray(i,
      i + 8192));
    const back = (t) => Uint8Array.from(t, (c) => c.charCodeAt(0));
    const text = (t) => native.decode(back(t));
    const unescape = (t) => text(t).replace(/%0A/gi, '\n').replace(/%0D/gi, '\r').replace(/%22/g,
      '"');
    const out = new FormData();
    const parts = raw.split('--' + m[2]);
    if (parts.length < 2) throw new TypeError('Invalid multipart body');
    for (const part of parts.slice(1)) {
      if (part.startsWith('--')) break;
      const end = part.indexOf('\r\n\r\n');
      if (end < 0) throw new TypeError('Invalid multipart part');
      const head = part.slice(0, end);
      const name = /[;\s]name="([^"]*)"/i.exec(head);
      if (!name) throw new TypeError('Multipart part without a name');
      const filename = /[;\s]filename="([^"]*)"/i.exec(head);
      const mime = /^content-type:[ \t]*(.*?)[ \t]*$/im.exec(head);
      const body = part.slice(end + 4).replace(/\r\n$/, '');
      out.append(unescape(name[1]), filename
        ? new g.File([back(body)], unescape(filename[1]), { type: mime ? mime[1] : 'text/plain' }) :
          text(body));
    }
    return out;
  }
  function convert(o, kind, bytes) {
    const type = getCombined(hs(o.headers).list, 'content-type');
    switch (kind) {
      case 'arrayBuffer': return bytes.buffer;
      case 'bytes': return bytes;
      case 'blob': return new g.Blob([bytes], { type: blobType(type) });
      case 'text': return native.decode(bytes);
      case 'json': return JSON.parse(native.decode(bytes));
      default: {
        const e = type === null ? '' : essence(type);
        if (e === 'multipart/form-data') return parseMultipart(bytes, type);
        if (e === 'application/x-www-form-urlencoded') return parseUrlencoded(native.decode(bytes));
        throw new TypeError('Body is not form data');
      }
    }
  }
  function consume(o, kind) {
    try {
      const b = bs(o);
      if (unusable(b)) throw new TypeError('Body has already been consumed.');
      if (b.signal && b.signal.aborted) throw b.signal.reason;
      if (b.stream) return streams().readAll(b.stream).then((bytes) => convert(o, kind, bytes));
      if (b.buf !== null) b.used = true;
      return Promise.resolve(convert(o, kind, copy(b.buf)));
    } catch (e) {
      return Promise.reject(e);
    }
  }
  function bodyMixin(C) {
    for (const kind of ['arrayBuffer', 'blob', 'bytes', 'formData', 'json', 'text']) {
      hide(C.prototype, kind, { [kind]() { return consume(this, kind); } }[kind]);
    }
    defineProperty(C.prototype, 'body', { get() { return bodyStream(this); }, configurable: true, enumerable: true });
    defineProperty(C.prototype, 'bodyUsed', { get() { return disturbed(bs(this)); }, configurable:
      true, enumerable: true });
  }

  // --- URLs, origins, referrers ---
  const resolve = (u) => native.resolve(String(u));
  const stripFragment = (u) => u.split('#')[0];
  function referrerUrl(u) {
    return stripFragment(u).replace(/^([a-z][a-z0-9+.-]*:\/\/)[^@/]*@/i, '$1');
  }
  // E98-M6: the document's referrer policy from `<meta name=referrer>` (HTML
  // §4.2.5.3; the last valid one wins), read once when this shim loads — after
  // parsing, so removing the meta later doesn't change it.
  // shortcut: a meta inserted by a script and the `Referrer-Policy` response
  // header are ignored; add them when a page needs them.
  const POLICIES = ['no-referrer', 'no-referrer-when-downgrade', 'same-origin', 'origin',
    'strict-origin', 'origin-when-cross-origin', 'strict-origin-when-cross-origin', 'unsafe-url'];
  const LEGACY = { never: 'no-referrer', default: 'strict-origin-when-cross-origin',
    always: 'unsafe-url', 'origin-when-crossorigin': 'origin-when-cross-origin' };
  let docPolicy = '';
  for (const m of document.querySelectorAll('meta[name]')) {
    if (m.getAttribute('name').toLowerCase() !== 'referrer') continue;
    const v = (m.getAttribute('content') || '').trim().toLowerCase();
    const p = LEGACY[v] || v;
    if (POLICIES.includes(p)) docPolicy = p;
  }
  // The `Referer` value for a request to `url` (Referrer Policy §8.3).
  function referrerFor(referrer, policy, url) {
    if (referrer === 'no-referrer') return null;
    const from = referrer === 'client' ? native.docUrl() : referrer;
    if (!/^https?:/i.test(from)) return null;
    const full = referrerUrl(from);
    const origin = native.origin(from) + '/';
    const same = native.origin(from) === native.origin(url);
    const downgrade = /^https:/i.test(from) && !/^https:/i.test(url);
    switch (policy || docPolicy || 'strict-origin-when-cross-origin') {
      case 'no-referrer': return null;
      case 'no-referrer-when-downgrade': return downgrade ? null : full;
      case 'origin': return origin;
      case 'origin-when-cross-origin': return same ? full : origin;
      case 'same-origin': return same ? full : null;
      case 'strict-origin': return downgrade ? null : origin;
      case 'unsafe-url': return full;
      default: return same ? full : downgrade ? null : origin;
    }
  }

  // --- the network fetch with the CORS check (Fetch §4) ---
  const LOCAL = ['data', 'file', 'blob', 'about'];
  function corsCheck(res, credentials) {
    const acao = getAll(res.headers, 'access-control-allow-origin');
    if (acao.length !== 1) return false;
    if (acao[0] === '*' && credentials !== 'include') return true;
    if (acao[0] !== native.origin()) return false;
    if (credentials !== 'include') return true;
    return getCombined(res.headers, 'access-control-allow-credentials') === 'true';
  }
  function networkError(msg) {
    return new TypeError(msg || 'Failed to fetch');
  }
  // CORS preflight (Fetch §4.8).
  // shortcut: no preflight cache, every non-simple request preflights.
  function preflight(r, unsafe, extra) {
    const headers = [['Accept', '*/*'], ['Origin', native.origin()],
      ['Access-Control-Request-Method', r.method]].concat(extra);
    if (unsafe.length) headers.push(['Access-Control-Request-Headers', unsafe.join(',')]);
    const res = native.request('OPTIONS', r.url, headers, null, false, 'error');
    if (!corsCheck(res, r.credentials) || res.status < 200 || res.status > 299) throw networkError('CORS preflight failed');
    const list = (n) => {
      const v = getCombined(res.headers, n);
      return v === null ? [] : v.split(',').map((x) => x.trim()).filter((x) => x);
    };
    const methods = list('access-control-allow-methods');
    const names = list('access-control-allow-headers').map(lower);
    const star = r.credentials !== 'include';
    if (!SIMPLE_METHODS.includes(r.method) && !methods.includes(r.method) && !(star && methods.includes('*'))) {
      throw networkError('CORS preflight: method not allowed');
    }
    for (const n of unsafe) {
      if (!names.includes(n) && !(star && names.includes('*') && n !== 'authorization')) {
        throw networkError('CORS preflight: header not allowed');
      }
    }
  }
  // `r`: { method, url, headers [[n, v]], body ArrayBuffer | null, mode,
  // credentials, redirect, referrer, referrerPolicy, streamed? }.
  // Returns { type, status, statusText, headers, body, url, redirected }.
  function netFetch(r) {
    const scheme = lower(r.url.slice(0, r.url.indexOf(':')));
    const http = scheme === 'http' || scheme === 'https';
    if (!http && !LOCAL.includes(scheme)) throw networkError('Unsupported URL scheme');
    let cross = http && native.origin(r.url) !== native.origin();
    if (cross && r.mode === 'same-origin') throw networkError('Cross-origin request in same-origin mode');
    const headers = r.headers.slice();
    const extra = [];
    if (http) {
      const ref = referrerFor(r.referrer, r.referrerPolicy, r.url);
      if (ref !== null) extra.push(['Referer', ref]);
      if (!getAll(headers, 'accept').length) headers.push(['Accept', '*/*']);
      if (!getAll(headers, 'accept-language').length) headers.push(['Accept-Language', 'en-US,en']);
    }
    if (http && ((cross && r.mode === 'cors') || !['GET', 'HEAD'].includes(r.method))) {
      extra.push(['Origin', native.origin()]);
    }
    if (cross && r.mode === 'cors') {
      const unsafe = [...new Set(headers.filter(([n, v]) => !safelisted(n, v)).map(([n]) => lower(n)))].sort();
      if (r.streamed || !SIMPLE_METHODS.includes(r.method) || unsafe.length) {
        preflight(r, unsafe, extra);
      }
    }
    const cookies = r.credentials === 'include' || (r.credentials === 'same-origin' && !cross);
    const redirect = r.streamed && r.redirect === 'follow' ? 'streamed' : r.redirect;
    const res = native.request(r.method, r.url, headers.concat(extra), r.body, cookies, redirect);
    // shortcut: a redirect is checked once, at the final URL (no per-hop
    // CORS / referrer / tainted origin); fine for one-hop test redirects.
    if (http && !cross && native.origin(res.url) !== native.origin()) {
      if (r.mode === 'same-origin') throw networkError('Redirect to another origin in same-origin mode');
      cross = true;
    }
    if (r.redirect === 'manual' && res.status >= 300 && res.status < 400 && getAll(res.headers, 'location').length) {
      return { type: 'opaqueredirect', status: 0, statusText: '', headers: [], body: null, url: '', redirected: false };
    }
    if (cross && r.mode === 'no-cors') {
      return { type: 'opaque', status: 0, statusText: '', headers: [], body: null, url: '', redirected: false };
    }
    if (cross) {
      if (!corsCheck(res, r.credentials)) throw networkError('CORS check failed');
      const exposed = (getCombined(res.headers, 'access-control-expose-headers') || '')
        .split(',').map((x) => lower(x.trim()));
      const all = exposed.includes('*') && r.credentials !== 'include';
      res.headers = res.headers.filter(([n]) => !forbiddenResponseHeader(n)
        && (all || SAFE_RESPONSE.includes(n) || exposed.includes(n)));
      res.type = 'cors';
    } else {
      res.headers = res.headers.filter(([n]) => !forbiddenResponseHeader(lower(n)));
      res.type = 'basic';
    }
    return res;
  }

  // --- AbortSignal statics (DOM §3.2) ---
  const AbortSignal = g.AbortSignal;
  const AbortController = g.AbortController;
  const abortError = () => new g.DOMException('signal is aborted without reason', 'AbortError');
  function followSignal(signals) {
    const c = new AbortController();
    for (const s of signals) {
      if (s.aborted) {
        c.abort(s.reason);
        return c.signal;
      }
    }
    for (const s of signals) s.addEventListener('abort', () => c.abort(s.reason));
    return c.signal;
  }
  if (AbortSignal) {
    hide(AbortSignal, 'abort', function abort(reason) {
      const c = new AbortController();
      c.abort(reason);
      return c.signal;
    });
    hide(AbortSignal, 'timeout', function timeout(ms) {
      const c = new AbortController();
      g.setTimeout(() => c.abort(new g.DOMException('signal timed out', 'TimeoutError')), Number(ms));
      return c.signal;
    });
    hide(AbortSignal, 'any', function any(signals) {
      return followSignal([...signals]);
    });
    hide(AbortSignal.prototype, 'throwIfAborted', function throwIfAborted() {
      if (this.aborted) throw this.reason;
    });
  }

  // --- Request (Fetch §5.4) ---
  const RS = new WeakMap();
  const rs = (o) => {
    const s = RS.get(o);
    if (!s) throw new TypeError('Illegal invocation');
    return s;
  };
  const ENUMS = {
    referrerPolicy: ['', 'no-referrer', 'no-referrer-when-downgrade', 'same-origin', 'origin',
      'strict-origin', 'origin-when-cross-origin', 'strict-origin-when-cross-origin', 'unsafe-url'],
    mode: ['navigate', 'same-origin', 'no-cors', 'cors'],
    credentials: ['omit', 'same-origin', 'include'],
    cache: ['default', 'no-store', 'reload', 'no-cache', 'force-cache', 'only-if-cached'],
    redirect: ['follow', 'error', 'manual'],
    priority: ['high', 'low', 'auto'],
    duplex: ['half'],
  };
  function enumValue(key, v) {
    const s = String(v);
    if (!ENUMS[key].includes(s)) throw new TypeError(`'${s}' is not a valid value for ${key}`);
    return s;
  }
  function normalizeMethod(m) {
    const u = m.toUpperCase();
    return ['DELETE', 'GET', 'HEAD', 'OPTIONS', 'POST', 'PUT'].includes(u) ? u : m;
  }
  function checkUrl(u) {
    if (/^[a-z][a-z0-9+.-]*:\/\/[^/?#]*@/i.test(u)) throw new TypeError('Request URL includes credentials');
    return u;
  }
  class Request {
    constructor(input, init) {
      if (arguments.length < 1) throw new TypeError("Failed to construct 'Request': 1 argument required");
      if (init !== undefined && init !== null && typeof init !== 'object' && typeof init !== 'function') {
        throw new TypeError('RequestInit is not an object');
      }
      init = init || {};
      let s;
      let inputBody = null;
      if (RS.has(input)) {
        const from = rs(input);
        s = Object.assign({}, from);
        s.headersList = hs(from.headers).list.map((p) => p.slice());
        inputBody = BS.get(input);
      } else {
        s = {
          method: 'GET', url: checkUrl(resolve(input)), referrer: 'client', referrerPolicy: '',
          mode: 'cors', credentials: 'same-origin', cache: 'default', redirect: 'follow',
          integrity: '', keepalive: false, priority: 'auto', signal: null, headersList: [],
        };
      }
      const has = (k) => init[k] !== undefined;
      const keys = ['method', 'headers', 'body', 'referrer', 'referrerPolicy', 'mode', 'credentials',
        'cache', 'redirect', 'integrity', 'keepalive', 'signal', 'window', 'priority', 'duplex'];
      if (keys.some(has)) {
        if (s.mode === 'navigate') s.mode = 'same-origin';
        s.referrer = 'client';
        s.referrerPolicy = '';
      }
      if (has('window') && init.window !== null) throw new TypeError('RequestInit.window must be null');
      if (has('referrer')) {
        const r = String(init.referrer);
        if (r === '') s.referrer = 'no-referrer';
        else {
          const u = resolve(r);
          s.referrer = u === 'about:client' || native.origin(u) !== native.origin() ? 'client' : u;
        }
      }
      if (has('referrerPolicy')) s.referrerPolicy = enumValue('referrerPolicy', init.referrerPolicy);
      if (has('mode')) {
        const m = enumValue('mode', init.mode);
        if (m === 'navigate') throw new TypeError("Request mode cannot be 'navigate'");
        s.mode = m;
      }
      if (has('credentials')) s.credentials = enumValue('credentials', init.credentials);
      if (has('cache')) s.cache = enumValue('cache', init.cache);
      if (s.cache === 'only-if-cached' && s.mode !== 'same-origin') {
        throw new TypeError("'only-if-cached' can be set only with 'same-origin' mode");
      }
      if (has('redirect')) s.redirect = enumValue('redirect', init.redirect);
      if (has('integrity')) s.integrity = String(init.integrity);
      if (has('keepalive')) s.keepalive = !!init.keepalive;
      if (has('priority')) s.priority = enumValue('priority', init.priority);
      if (has('duplex')) enumValue('duplex', init.duplex);
      if (has('method')) {
        const m = byteString(init.method);
        if (!isToken(m)) throw new TypeError(`'${m}' is not a valid HTTP method`);
        if (FORBIDDEN_METHODS.has(m.toUpperCase())) throw new TypeError(`'${m}' HTTP method is unsupported`);
        s.method = normalizeMethod(m);
      }
      let signal = s.signal;
      if (has('signal')) {
        if (init.signal !== null && !(AbortSignal && init.signal instanceof AbortSignal)) {
          throw new TypeError('RequestInit.signal is not an AbortSignal');
        }
        signal = init.signal;
      }
      s.signal = followSignal(signal ? [signal] : []);
      const guard = s.mode === 'no-cors' ? 'request-no-cors' : 'request';
      if (s.mode === 'no-cors' && !SIMPLE_METHODS.includes(s.method)) {
        throw new TypeError(`'${s.method}' is unsupported in no-cors mode`);
      }
      const headers = makeHeaders(guard);
      const hsState = hs(headers);
      if (has('headers')) {
        fillHeaders(hsState, init.headers);
      } else {
        for (const [n, v] of s.headersList) headerAppend(hsState, n, v, false);
      }
      if (inputBody && hasBody(inputBody) && (s.method === 'GET' || s.method === 'HEAD') &&
        !has('body')) {
        // A body carried over from `input` still forbids GET / HEAD.
        throw new TypeError('Request with GET/HEAD method cannot have body');
      }
      let body = null;
      if (has('body') && init.body !== null) {
        if (s.method === 'GET' || s.method === 'HEAD') throw new TypeError('Request with GET/HEAD method cannot have body');
        body = extractBody(init.body, true);
        if (body.stream &&
          !has('duplex')) throw new TypeError("A stream body needs duplex: 'half'");
        if (body.stream && s.mode !== 'cors' && s.mode !== 'same-origin') {
          throw new TypeError('A stream body needs the mode cors or same-origin');
        }
        if (body.type !== null && !getAll(hsState.list, 'content-type').length) {
          headerAppend(hsState, 'Content-Type', body.type, false);
        }
      }
      if (inputBody && hasBody(inputBody) && !(has('body') && init.body !== null)) {
        if (unusable(inputBody)) throw new TypeError('Request body is already used');
        body = inputBody.stream ? { stream: inputBody.stream } : { buf: inputBody.buf };
        // The input's body is moved into this request.
        Object.assign(inputBody, { buf: new ArrayBuffer(0), stream: null, used: true });
      }
      delete s.headersList;
      s.headers = headers;
      RS.set(this, s);
      setBody(this, body);
    }
    get method() { return rs(this).method; }
    get url() { return rs(this).url; }
    get headers() { return rs(this).headers; }
    get destination() { rs(this); return ''; }
    get referrer() {
      const r = rs(this).referrer;
      return r === 'client' ? 'about:client' : r === 'no-referrer' ? '' : r;
    }
    get referrerPolicy() { return rs(this).referrerPolicy; }
    get mode() { return rs(this).mode; }
    get credentials() { return rs(this).credentials; }
    get cache() { return rs(this).cache; }
    get redirect() { return rs(this).redirect; }
    get integrity() { return rs(this).integrity; }
    get keepalive() { return rs(this).keepalive; }
    get isReloadNavigation() { rs(this); return false; }
    get isHistoryNavigation() { rs(this); return false; }
    get signal() { return rs(this).signal; }
    get duplex() { rs(this); return 'half'; }
    clone() {
      const s = rs(this);
      const body = cloneBody(this);
      const r = Object.create(Request.prototype);
      const c = Object.assign({}, s);
      c.headers = makeHeaders(hs(s.headers).guard, hs(s.headers).list.map((p) => p.slice()));
      c.signal = followSignal([s.signal]);
      RS.set(r, c);
      setBody(r, body);
      return r;
    }
  }
  bodyMixin(Request);
  tag(Request, 'Request');

  // --- Response (Fetch §5.5) ---
  const PS = new WeakMap();
  const ps = (o) => {
    const s = PS.get(o);
    if (!s) throw new TypeError('Illegal invocation');
    return s;
  };
  const NULL_BODY = [101, 103, 204, 205, 304];
  function makeResponse(s, body, signal) {
    const r = Object.create(Response.prototype);
    PS.set(r, s);
    setBody(r, body, signal);
    return r;
  }
  function initResponse(s, init, body) {
    if (init !== undefined && init !== null && typeof init !== 'object') throw new TypeError('ResponseInit is not an object');
    init = init || {};
    if (init.status !== undefined) {
      const st = Number(init.status);
      if (!(st >= 200 && st <= 599)) throw new RangeError(`Invalid status: ${init.status}`);
      s.status = Math.trunc(st);
    }
    if (init.statusText !== undefined) {
      const t = byteString(init.statusText);
      if (!/^[\t\x20-\x7e\x80-\xff]*$/.test(t)) throw new TypeError('Invalid statusText');
      s.statusText = t;
    }
    const h = hs(s.headers);
    if (init.headers !== undefined) fillHeaders(h, init.headers);
    if (body !== null) {
      if (NULL_BODY.includes(s.status)) throw new TypeError('Response with null body status cannot have body');
      if (body.type !== null && !getAll(h.list, 'content-type').length) headerAppend(h, 'Content-Type', body.type, false);
    }
  }
  const baseState = () => ({ type: 'default', url: '', redirected: false, status: 200, statusText: '', headers: makeHeaders('response') });
  class Response {
    constructor(body, init) {
      const s = baseState();
      const b = body === undefined || body === null ? null : extractBody(body, true);
      initResponse(s, init, b);
      PS.set(this, s);
      setBody(this, b);
    }
    static error() {
      const s = baseState();
      s.type = 'error';
      s.status = 0;
      hs(s.headers).guard = 'immutable';
      return makeResponse(s, null);
    }
    static redirect(url, status) {
      const u = resolve(url);
      const st = status === undefined ? 302 : Number(status);
      if (![301, 302, 303, 307, 308].includes(st)) throw new RangeError(`Invalid redirect status: ${status}`);
      const s = baseState();
      s.status = st;
      s.headers = makeHeaders('immutable', [['Location', u]]);
      return makeResponse(s, null);
    }
    static json(data, init) {
      const text = JSON.stringify(data);
      if (text === undefined) throw new TypeError('Value is not JSON-serializable');
      const s = baseState();
      const b = { buf: native.encode(text), type: 'application/json' };
      initResponse(s, init, b);
      return makeResponse(s, b);
    }
    get type() { return ps(this).type; }
    get url() { return ps(this).url; }
    get redirected() { return ps(this).redirected; }
    get status() { return ps(this).status; }
    get ok() { const st = ps(this).status; return st >= 200 && st <= 299; }
    get statusText() { return ps(this).statusText; }
    get headers() { return ps(this).headers; }
    clone() {
      const s = ps(this);
      const body = cloneBody(this);
      const c = Object.assign({}, s);
      c.headers = makeHeaders(hs(s.headers).guard, hs(s.headers).list.map((p) => p.slice()));
      return makeResponse(c, body, bs(this).signal);
    }
  }
  bodyMixin(Response);
  tag(Response, 'Response');

  // --- fetch (Fetch §5.6) ---
  // shortcut: the load runs synchronously when `fetch` is called (the
  // promise still settles in a microtask); an abort after that only fails
  // the body reads.
  function fetch(input, init) {
    return new Promise((ok) => {
      const req = new Request(input, init);
      const s = rs(req);
      if (s.signal.aborted) throw s.signal.reason;
      const b = bs(req);
      if (b.stream) ok(streams().readAll(b.stream).then((bytes) => send(s, bytes.buffer, true)));
      else {
        if (b.buf !== null) b.used = true;
        ok(send(s, b.buf));
      }
    });
  }
  // `streamed`: the body was a stream: it asks first and goes once (Fetch §5.4, §4.4).
  function send(s, body, streamed) {
    const res = netFetch({
      method: s.method, url: stripFragment(s.url), headers: hs(s.headers).list, body,
      mode: s.mode, credentials: s.credentials, redirect: s.redirect, referrer: s.referrer,
      referrerPolicy: s.referrerPolicy, streamed,
    });
    const st = baseState();
    Object.assign(st, {
      type: res.type, url: res.url, redirected: res.redirected, status: res.status,
      statusText: res.statusText, headers: makeHeaders('immutable', res.headers),
    });
    const nullBody = res.body === null || NULL_BODY.includes(res.status) || s.method === 'HEAD';
    return makeResponse(st, nullBody ? null : { buf: res.body }, s.signal);
  }
  hide(fetch, 'length', 1);

  for (const C of [Headers, Request, Response]) expose(C);
  defineProperty(g, 'fetch', { value: fetch, writable: true, configurable: true, enumerable: true });

  return {
    extractBody, netFetch, checkName, checkValue, forbiddenRequestHeader, getAll, getCombined,
    sortAndCombine, blobType, essence, referrerUrl, stripFragment, byteString, isToken,
    normalizeMethod, FORBIDDEN_METHODS, abortError,
  };
})
