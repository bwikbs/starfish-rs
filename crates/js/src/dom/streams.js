// E144-M4: the Streams standard — `ReadableStream`, `WritableStream`,
// `TransformStream`, the queuing strategies and the text codec streams. The
// steps and their names follow the standard. Returns what `fetch.js`, `blob`
// and `message.js` build on.
//
// The state of an object is in the page's private store (`private.js`): a stream
// of another frame works as well.
// shortcut: no BYOB readers (`getReader({ mode: 'byob' })` throws and
// `byobRequest` is null); add them when a page reads into its own buffers.
(function (store, codecs) {
  'use strict';
  const g = globalThis;
  const { AbortController, DOMException, TextDecoder, TextEncoder, queueMicrotask } = g;
  const defineProperty = Object.defineProperty;
  const recordOf = store.get;
  const init = (o, s) => {
    defineProperty(o, '__sf_opaque', { value: true }); // not cloned (`worker/clone.rs`)
    store.set(o, s);
    s.self = o;
    return s;
  };
  const stateOf = (o, kind) => {
    const s = recordOf(o);
    if (!s || s.kind !== kind) throw new TypeError('Illegal invocation');
    return s;
  };
  const is = (o, kind) => { const s = recordOf(o); return !!s && s.kind === kind; };

  // --- promises (not through what a page may have replaced) ---
  const P = Promise;
  const nativeThen = P.prototype.then;
  const then = (p, ok, no) => Reflect.apply(nativeThen, p, [ok, no]);
  const handled = (p) => { then(p, undefined, () => {}); return p; };
  const resolved = (v) => new P((ok) => ok(v));
  const rejected = (e) => new P((ok, no) => no(e));
  const deferred = () => {
    const d = { pending: true };
    d.promise = new P((ok, no) => {
      d.resolve = (v) => { d.pending = false; ok(v); };
      d.reject = (e) => { d.pending = false; no(e); };
    });
    return d;
  };
  const settled = (v) => { const d = deferred(); d.resolve(v); return d; };
  const failed = (e) => { const d = deferred(); handled(d.promise); d.reject(e); return d; };
  const attempt = (f) => { try { return resolved(f()); } catch (e) { return rejected(e); } };
  const nothing = () => resolved(undefined);

  // --- dictionaries, callbacks and strategies ---
  const dict = (v) => {
    if (v === undefined || v === null) return {};
    if (typeof v !== 'object' &&
      typeof v !== 'function') throw new TypeError('The value is not an object');
    return v;
  };
  function callbacks(o, names) {
    const out = {};
    for (const n of names) {
      const f = o[n];
      if (f !== undefined && n !== 'type' && n !== 'readableType' && n !== 'writableType' &&
        typeof f !== 'function') {
        throw new TypeError(n + ' is not a function');
      }
      out[n] = f;
    }
    return out;
  }
  function strategyOf(v) {
    const o = dict(v);
    const highWaterMark = o.highWaterMark === undefined ? undefined : Number(o.highWaterMark);
    const { size } = callbacks(o, ['size']);
    return { highWaterMark, size };
  }
  function highWaterMark(strategy, fallback) {
    const n = strategy.highWaterMark;
    if (n === undefined) return fallback;
    if (!(n >= 0)) throw new RangeError('Invalid highWaterMark');
    return n;
  }
  const one = () => 1;
  const sizeOf = ({ size }) => (size === undefined ? one : (chunk) => size(chunk));
  const interfaces = {};
  const expose = (C, members) => {
    for (const k of members) {
      defineProperty(C.prototype, k, { enumerable: true });
    }
    defineProperty(C.prototype, Symbol.toStringTag, { value: C.name, configurable: true });
    interfaces[C.name] = C;
  };

  // --- queue-with-sizes ---
  function enqueueSized(c, value, size) {
    size = Number(size);
    if (!(size >= 0) || size === Infinity) {
      throw new RangeError('The size of a chunk is not a finite number');
    }
    c.queue.push({ value, size });
    c.total += size;
  }
  function dequeue(c) {
    const { value, size } = c.queue.shift();
    c.total = Math.max(0, c.total - size);
    return value;
  }
  const reset = (c) => { c.queue = []; c.total = 0; };

  // --- ReadableStream (§4) ---
  // A read request is { chunk(value), close(), error(e) }.
  function newReadable(o, start, pull, cancel, hwm, size, bytes) {
    const s = init(o, { kind: 'readable', state: 'readable', reader: null, error: undefined,
      disturbed: false });
    const c = init(Object.create((bytes ? ReadableByteStreamController :
      ReadableStreamDefaultController).prototype), {
      kind: 'rc', stream: s, queue: [], total: 0, started: false, closeRequested: false,
      pulling: false, pullAgain: false, hwm, size, pull, cancel, bytes,
    });
    s.controller = c;
    const started = start(c);
    then(resolved(started), () => {
      c.started = true;
      callPull(c);
    }, (e) => controllerError(c, e));
    return s;
  }
  const createReadable = (start, pull, cancel, hwm, size, bytes) => (
    newReadable(Object.create(ReadableStream.prototype), start, pull || nothing, cancel || nothing,
      hwm === undefined ? 1 : hwm, size || one, bytes));
  const mayEnqueue = (c) => !c.closeRequested && c.stream.state === 'readable';
  const waiting = (s) => (s.reader ? s.reader.requests.length : 0);
  const desired = (c) => {
    const { state } = c.stream;
    return state === 'errored' ? null : state === 'closed' ? 0 : c.hwm - c.total;
  };
  const shouldPull = (c) => mayEnqueue(c) && c.started && (waiting(c.stream) > 0 || desired(c) > 0);
  function callPull(c) {
    if (!shouldPull(c)) return;
    if (c.pulling) { c.pullAgain = true; return; }
    c.pulling = true;
    then(c.pull(), () => {
      c.pulling = false;
      if (c.pullAgain) { c.pullAgain = false; callPull(c); }
    }, (e) => controllerError(c, e));
  }
  const forget = (c) => { c.pull = c.cancel = c.size = undefined; };
  function controllerClose(c) {
    if (!mayEnqueue(c)) return;
    c.closeRequested = true;
    if (!c.queue.length) { forget(c); closeReadable(c.stream); }
  }
  function controllerEnqueue(c, chunk) {
    if (!mayEnqueue(c)) return;
    if (waiting(c.stream)) c.stream.reader.requests.shift().chunk(chunk);
    else {
      try {
        enqueueSized(c, chunk, c.bytes ? chunk.byteLength : c.size(chunk));
      } catch (e) {
        controllerError(c, e);
        throw e;
      }
    }
    callPull(c);
  }
  function controllerError(c, e) {
    const s = c.stream;
    if (s.state !== 'readable') return;
    reset(c);
    forget(c);
    s.state = 'errored';
    s.error = e;
    const r = s.reader;
    if (!r) return;
    r.closed.reject(e);
    handled(r.closed.promise);
    failRequests(r, e);
  }
  const failRequests = (r, e) => { for (const q of r.requests.splice(0)) q.error(e); };
  function closeReadable(s) {
    s.state = 'closed';
    const r = s.reader;
    if (!r) return;
    r.closed.resolve(undefined);
    for (const q of r.requests.splice(0)) q.close();
  }
  function cancelReadable(s, reason) {
    s.disturbed = true;
    if (s.state === 'closed') return nothing();
    if (s.state === 'errored') return rejected(s.error);
    closeReadable(s);
    const c = s.controller;
    reset(c);
    const done = c.cancel(reason);
    forget(c);
    return then(done, () => undefined);
  }
  function acquireReader(s, o) {
    if (s.reader) throw new TypeError('The stream is locked to a reader');
    const r = init(o || Object.create(ReadableStreamDefaultReader.prototype),
      { kind: 'reader', stream: s, requests: [] });
    s.reader = r;
    r.closed = s.state === 'readable' ? deferred() : s.state === 'closed' ? settled() :
      failed(s.error);
    return r;
  }
  function read(r, request) {
    const s = r.stream;
    s.disturbed = true;
    if (s.state === 'closed') request.close();
    else if (s.state === 'errored') request.error(s.error);
    else {
      const c = s.controller;
      if (!c.queue.length) {
        r.requests.push(request);
        callPull(c);
        return;
      }
      const chunk = dequeue(c);
      if (c.closeRequested && !c.queue.length) { forget(c); closeReadable(s); } else callPull(c);
      request.chunk(chunk);
    }
  }
  const readPromise = (r) => new P((ok, no) => read(r, {
    chunk: (value) => ok({ value, done: false }),
    close: () => ok({ value: undefined, done: true }),
    error: no,
  }));
  function releaseReader(r) {
    const e = new TypeError('The reader was released');
    if (r.closed.pending) r.closed.reject(e); else r.closed = failed(e);
    handled(r.closed.promise);
    r.stream.reader = null;
    r.stream = null;
    failRequests(r, e);
  }
  const released = () => new TypeError('The reader is released');

  // `copy`: the second branch gets a copy of each chunk (§4.9.1 with
  // cloneForBranch2, for a body's bytes).
  function tee(s, copy) {
    const r = acquireReader(s);
    let reading = false, again = false;
    const canceled = [false, false], reasons = [], done = deferred();
    const both = (f) => branches.forEach((b, i) => { if (!canceled[i]) f(b.controller, i); });
    const finish = () => { if (!canceled[0] || !canceled[1]) done.resolve(undefined); };
    const pull = () => {
      if (reading) { again = true; return nothing(); }
      reading = true;
      read(r, {
        chunk(v) {
          queueMicrotask(() => {
            again = false;
            both((c, i) => controllerEnqueue(c, i && copy ? copy(v) : v));
            reading = false;
            if (again) pull();
          });
        },
        close() { reading = false; both((c) => controllerClose(c)); finish(); },
        error() { reading = false; },
      });
      return nothing();
    };
    const branch = (i) => createReadable(() => undefined, pull, (reason) => {
      canceled[i] = true;
      reasons[i] = reason;
      if (canceled[1 - i]) done.resolve(cancelReadable(s, reasons));
      return done.promise;
    });
    const branches = [branch(0), branch(1)];
    then(r.closed.promise, undefined, (e) => {
      branches.forEach((b) => controllerError(b.controller, e));
      finish();
    });
    return branches;
  }

  function pipe(src, dst, { preventClose, preventAbort, preventCancel }, signal) {
    const reader = acquireReader(src), writer = acquireWriter(dst), done = deferred();
    src.disturbed = true;
    let stopping = false, written = nothing();
    const finish = (failure) => {
      releaseWriter(writer);
      releaseReader(reader);
      if (signal) signal.removeEventListener('abort', aborted);
      if (failure) done.reject(failure[0]); else done.resolve(undefined);
    };
    const flushed = () => { const w = written;
      return then(w, () => (w === written ? undefined : flushed())); };
    // Stop, after what was read is written: run `action`, then finish.
    const stop = (action, failure) => {
      if (stopping) return;
      stopping = true;
      const go = () => (action ? then(action(), () => finish(failure), (e) => finish([e])) :
        finish(failure));
      if (dst.state === 'writable' && !closing(dst)) then(flushed(), go); else go();
    };
    function aborted() {
      const e = signal.reason, actions = [];
      if (!preventAbort) actions.push(() => (dst.state === 'writable' ? abortWritable(dst, e) :
        nothing()));
      if (!preventCancel) actions.push(() => (src.state === 'readable' ? cancelReadable(src, e) :
        nothing()));
      stop(() => P.all(actions.map((f) => f())), [e]);
    }
    if (signal) {
      if (signal.aborted) { aborted(); return done.promise; }
      signal.addEventListener('abort', aborted);
    }
    const when = (s, state, closed, ok) => {
      if (s.state === state) ok(s.error);
      else if (state === 'closed') then(closed.promise, ok, () => {});
      else then(closed.promise, undefined, ok);
    };
    when(src, 'errored', reader.closed, (e) =>
      stop(preventAbort ? null : () => abortWritable(dst, e), [e]));
    when(dst, 'errored', writer.closed, (e) =>
      stop(preventCancel ? null : () => cancelReadable(src, e), [e]));
    when(src, 'closed', reader.closed, () => stop(preventClose ? null : () => (
      closing(dst) || dst.state === 'closed' ? nothing() : dst.state === 'errored' ?
        rejected(dst.error) : closeWritable(dst))));
    if (closing(dst) || dst.state === 'closed') {
      const e = new TypeError('The destination is closed');
      stop(preventCancel ? null : () => cancelReadable(src, e), [e]);
    }
    const next = () => {
      if (stopping) return;
      if (dst.state !== 'writable' || dst.backpressure) {
        then(writer.ready.promise, next, () => {}); return; }
      read(reader, {
        // Not while the source enqueues it.
        chunk(v) {
          written = new P((ok) => queueMicrotask(() => {
            ok(then(write(writer, v), undefined, () => {}));
            next();
          }));
        },
        close() {},
        error() {},
      });
    };
    next();
    return done.promise;
  }
  function pipeOptions(v) {
    const o = dict(v);
    const { preventAbort, preventCancel, preventClose, signal } = o;
    if (signal !== undefined &&
      !(signal instanceof g.AbortSignal)) throw new TypeError('signal is not an AbortSignal');
    return [{ preventAbort: !!preventAbort, preventCancel: !!preventCancel, preventClose:
      !!preventClose }, signal];
  }
  const readable = (o) => stateOf(o, 'readable');
  const unlocked = (s) => { if (s.reader) throw new TypeError('The stream is locked'); return s; };

  class ReadableStream {
    constructor(underlyingSource, strategy) {
      if (underlyingSource === null || !['undefined', 'object',
        'function'].includes(typeof underlyingSource)) {
        throw new TypeError('The underlying source is not an object');
      }
      const how = strategyOf(strategy);
      const source = underlyingSource === undefined ? {} : underlyingSource;
      const { cancel, pull, start, type } = callbacks(source, ['cancel', 'pull', 'start', 'type']);
      const bytes = type !== undefined;
      if (bytes &&
        String(type) !== 'bytes') throw new TypeError('Invalid type of an underlying source');
      if (bytes && how.size !== undefined) throw new RangeError('A byte stream takes no size()');
      const hwm = highWaterMark(how, bytes ? 0 : 1);
      const call = (f, x) => Reflect.apply(f, source, [x]);
      newReadable(this, (c) => (start ? call(start, c.self) : undefined),
        pull ? () => attempt(() => call(pull, recordOf(this).controller.self)) : nothing,
        cancel ? (reason) => attempt(() => call(cancel, reason)) : nothing, hwm, sizeOf(how),
          bytes);
    }
    static from(iterable) {
      if (iterable === undefined ||
        iterable === null) throw new TypeError('The value is not iterable');
      const async = iterable[Symbol.asyncIterator];
      const make = async === undefined || async === null ? iterable[Symbol.iterator] : async;
      if (typeof make !== 'function') throw new TypeError('The value is not iterable');
      const it = Reflect.apply(make, iterable, []);
      if (it === null || (typeof it !== 'object' &&
        typeof it !== 'function')) throw new TypeError('The iterator is not an object');
      const { next } = it;
      const object = (r) => {
        if (r === null || (typeof r !== 'object' &&
          typeof r !== 'function')) throw new TypeError('The iterator result is not an object');
        return r;
      };
      const s = createReadable(() => undefined, () =>
        then(attempt(() => Reflect.apply(next, it, [])), (r) => {
        if (object(r).done) { controllerClose(s.controller); return undefined; }
        return then(resolved(r.value), (v) => controllerEnqueue(s.controller, v));
      }), (reason) => {
        let f;
        try { f = it.return; } catch (e) { return rejected(e); }
        if (f === undefined || f === null) return nothing();
        return then(attempt(() => Reflect.apply(f, it, [reason])), (r) => { object(r); });
      }, 0);
      return s.self;
    }
    get locked() { return readable(this).reader !== null; }
    cancel(reason) {
      try { return cancelReadable(unlocked(readable(this)), reason); } catch (e) {
        return rejected(e); }
    }
    getReader(options) {
      const s = readable(this);
      const { mode } = dict(options);
      if (mode === undefined) return acquireReader(s).self;
      throw new TypeError(String(mode) === 'byob' ? 'BYOB readers are not supported' :
        'Invalid mode');
    }
    pipeThrough(transform, options) {
      const s = readable(this);
      if (arguments.length < 1) throw new TypeError('1 argument required');
      const pair = dict(transform);
      const out = pair.readable;
      if (!is(out, 'readable')) throw new TypeError('readable is not a ReadableStream');
      const into = pair.writable;
      if (!is(into, 'writable')) throw new TypeError('writable is not a WritableStream');
      const [how, signal] = pipeOptions(options);
      unlocked(s);
      if (recordOf(into).writer) throw new TypeError('The writable side is locked');
      handled(pipe(s, recordOf(into), how, signal));
      return out;
    }
    pipeTo(destination, options) {
      try {
        const s = readable(this);
        if (!is(destination,
          'writable')) throw new TypeError('The destination is not a WritableStream');
        const [how, signal] = pipeOptions(options);
        unlocked(s);
        if (recordOf(destination).writer) throw new TypeError('The destination is locked');
        return pipe(s, recordOf(destination), how, signal);
      } catch (e) {
        return rejected(e);
      }
    }
    tee() { return tee(readable(this)).map((b) => b.self); }
    values(options) {
      const s = readable(this);
      const preventCancel = !!dict(options).preventCancel;
      const it = Object.create(IteratorPrototype);
      init(it, { kind: 'iterator', reader: acquireReader(s), preventCancel, done: false, ongoing:
        null });
      return it;
    }
  }
  defineProperty(ReadableStream.prototype, Symbol.asyncIterator,
    { value: ReadableStream.prototype.values, writable: true, configurable: true });
  const IteratorPrototype =
    Object.create(Object.getPrototypeOf(Object.getPrototypeOf(async function* () {}).prototype));
  // Each call waits for the one before it.
  const chained = (it, f) => {
    const s = is(it, 'iterator') && recordOf(it);
    if (!s) return rejected(new TypeError('Illegal invocation'));
    s.ongoing = s.ongoing ? then(s.ongoing, () => f(s), () => f(s)) : f(s);
    return s.ongoing;
  };
  Object.assign(IteratorPrototype, {
    next() {
      return chained(this, (s) => {
        if (s.done) return resolved({ value: undefined, done: true });
        const end = () => { s.done = true; releaseReader(s.reader); };
        return new P((ok, no) => read(s.reader, {
          chunk: (value) => ok({ value, done: false }),
          close() { end(); ok({ value: undefined, done: true }); },
          error(e) { end(); no(e); },
        }));
      });
    },
    return(value) {
      return chained(this, (s) => {
        if (s.done) return resolved({ value, done: true });
        s.done = true;
        const done = s.preventCancel ? nothing() : cancelReadable(s.reader.stream, value);
        releaseReader(s.reader);
        return then(done, () => ({ value, done: true }));
      });
    },
  });
  expose(ReadableStream, ['locked', 'cancel', 'getReader', 'pipeThrough', 'pipeTo', 'tee',
    'values']);

  class ReadableStreamDefaultReader {
    constructor(stream) { acquireReader(readable(stream), this); }
    get closed() {
      return is(this, 'reader') ? recordOf(this).closed.promise :
        rejected(new TypeError('Illegal invocation'));
    }
    cancel(reason) {
      try {
        const r = stateOf(this, 'reader');
        if (!r.stream) throw released();
        return cancelReadable(r.stream, reason);
      } catch (e) { return rejected(e); }
    }
    read() {
      try {
        const r = stateOf(this, 'reader');
        if (!r.stream) throw released();
        return readPromise(r);
      } catch (e) { return rejected(e); }
    }
    releaseLock() { const r = stateOf(this, 'reader'); if (r.stream) releaseReader(r); }
  }
  expose(ReadableStreamDefaultReader, ['closed', 'cancel', 'read', 'releaseLock']);

  const controller = (o) => stateOf(o, 'rc');
  const checked =
    (c) => { if (!mayEnqueue(c)) throw new TypeError('The stream is closed or closing'); return c;
    };
  class ReadableStreamDefaultController {
    constructor() { throw new TypeError('Illegal constructor'); }
    get desiredSize() { return desired(controller(this)); }
    close() { controllerClose(checked(controller(this))); }
    enqueue(chunk) { controllerEnqueue(checked(controller(this)), chunk); }
    error(e) { controllerError(controller(this), e); }
  }
  expose(ReadableStreamDefaultController, ['desiredSize', 'close', 'enqueue', 'error']);
  class ReadableByteStreamController {
    constructor() { throw new TypeError('Illegal constructor'); }
    get byobRequest() { controller(this); return null; }
    get desiredSize() { return desired(controller(this)); }
    close() { controllerClose(checked(controller(this))); }
    enqueue(chunk) {
      const c = controller(this);
      if (!ArrayBuffer.isView(chunk)) throw new TypeError('The chunk is not a view');
      if (!chunk.byteLength) throw new TypeError('The chunk is empty');
      controllerEnqueue(checked(c), new Uint8Array(chunk.buffer, chunk.byteOffset,
        chunk.byteLength));
    }
    error(e) { controllerError(controller(this), e); }
  }
  expose(ReadableByteStreamController, ['byobRequest', 'desiredSize', 'close', 'enqueue', 'error']);

  // --- WritableStream (§5) ---
  const CLOSE = {};
  function newWritable(o, start, writeTo, close, abort, hwm, size) {
    const s = init(o, {
      kind: 'writable', state: 'writable', error: undefined, writer: null, requests: [], writing:
        null,
      closeRequest: null, closingNow: null, pendingAbort: null, backpressure: false,
    });
    const c = init(Object.create(WritableStreamDefaultController.prototype), {
      kind: 'wc', stream: s, queue: [], total: 0, started: false, hwm, size, write: writeTo, close,
        abort,
      abortController: new AbortController(),
    });
    s.controller = c;
    setBackpressure(s, c.hwm - c.total <= 0);
    const started = start(c);
    then(resolved(started), () => { c.started = true; advance(c); },
      (e) => { c.started = true; rejectedBy(s, e); });
    return s;
  }
  const createWritable = (start, writeTo, close, abort, hwm, size) => (
    newWritable(Object.create(WritableStream.prototype), start, writeTo, close, abort,
      hwm === undefined ? 1 : hwm, size || one));
  const closing = (s) => !!(s.closeRequest || s.closingNow);
  const over = (s) => s.state === 'closed' || s.state === 'errored';
  const drop = (c) => { c.write = c.close = c.abort = c.size = undefined; };
  function setBackpressure(s, on) {
    if (s.writer && on !== s.backpressure) {
      if (on) s.writer.ready = deferred(); else s.writer.ready.resolve(undefined);
    }
    s.backpressure = on;
  }
  function abortWritable(s, reason) {
    if (over(s)) return nothing();
    s.controller.abortController.abort(reason);
    if (over(s)) return nothing();
    if (s.pendingAbort) return s.pendingAbort.promise;
    const wasErroring = s.state === 'erroring';
    s.pendingAbort = Object.assign(deferred(),
      { reason: wasErroring ? undefined : reason, wasErroring });
    const { promise } = s.pendingAbort;
    if (!wasErroring) startErroring(s, reason);
    return promise;
  }
  function closeWritable(s) {
    if (over(s)) return rejected(new TypeError('The stream is closed or errored'));
    s.closeRequest = deferred();
    const { promise } = s.closeRequest;
    if (s.writer && s.backpressure && s.state === 'writable') s.writer.ready.resolve(undefined);
    enqueueSized(s.controller, CLOSE, 0);
    advance(s.controller);
    return promise;
  }
  function rejectedBy(s, e) {
    if (s.state === 'writable') startErroring(s, e); else finishErroring(s);
  }
  function failReady(w, e) {
    if (w.ready.pending) w.ready.reject(e); else w.ready = failed(e);
    handled(w.ready.promise);
  }
  function startErroring(s, reason) {
    s.state = 'erroring';
    s.error = reason;
    if (s.writer) failReady(s.writer, reason);
    if (!s.writing && !s.closingNow && s.controller.started) finishErroring(s);
  }
  function finishErroring(s) {
    s.state = 'errored';
    reset(s.controller);
    for (const q of s.requests.splice(0)) q.reject(s.error);
    const a = s.pendingAbort;
    s.pendingAbort = null;
    if (!a) return failClosed(s);
    if (a.wasErroring) { a.reject(s.error); return failClosed(s); }
    const done = s.controller.abort(a.reason);
    drop(s.controller);
    then(done, () => { a.resolve(undefined); failClosed(s); },
      (e) => { a.reject(e); failClosed(s); });
    return undefined;
  }
  function failClosed(s) {
    if (s.closeRequest) { s.closeRequest.reject(s.error); s.closeRequest = null; }
    if (s.writer) { s.writer.closed.reject(s.error); handled(s.writer.closed.promise); }
  }
  function advance(c) {
    const s = c.stream;
    if (!c.started || s.writing) return;
    if (s.state === 'erroring') { finishErroring(s); return; }
    if (!c.queue.length) return;
    const { value } = c.queue[0];
    if (value === CLOSE) {
      s.closingNow = s.closeRequest;
      s.closeRequest = null;
      dequeue(c);
      const done = c.close();
      drop(c);
      then(done, () => {
        s.closingNow.resolve(undefined);
        s.closingNow = null;
        if (s.state === 'erroring') {
          s.error = undefined;
          if (s.pendingAbort) { s.pendingAbort.resolve(undefined); s.pendingAbort = null; }
        }
        s.state = 'closed';
        if (s.writer) s.writer.closed.resolve(undefined);
      }, (e) => {
        s.closingNow.reject(e);
        s.closingNow = null;
        if (s.pendingAbort) { s.pendingAbort.reject(e); s.pendingAbort = null; }
        rejectedBy(s, e);
      });
      return;
    }
    s.writing = s.requests.shift();
    then(c.write(value), () => {
      s.writing.resolve(undefined);
      s.writing = null;
      dequeue(c);
      if (!closing(s) && s.state === 'writable') setBackpressure(s, c.hwm - c.total <= 0);
      advance(c);
    }, (e) => {
      if (s.state === 'writable') drop(c);
      s.writing.reject(e);
      s.writing = null;
      rejectedBy(s, e);
    });
  }
  const errorWritable = (c, e) => { if (c.stream.state === 'writable') { drop(c);
    startErroring(c.stream, e); } };
  function write(w, chunk) {
    const s = w.stream, c = s.controller;
    let size = 1;
    if (c.size) {
      try { size = c.size(chunk); } catch (e) { errorWritable(c, e); }
    }
    if (s !== w.stream) return rejected(new TypeError('The writer was released'));
    if (s.state === 'errored') return rejected(s.error);
    if (closing(s) ||
      s.state === 'closed') return rejected(new TypeError('The stream is closed or closing'));
    if (s.state === 'erroring') return rejected(s.error);
    const d = deferred();
    s.requests.push(d);
    try {
      enqueueSized(c, chunk, size);
    } catch (e) {
      errorWritable(c, e);
      return d.promise;
    }
    if (!closing(s) && s.state === 'writable') setBackpressure(s, c.hwm - c.total <= 0);
    advance(c);
    return d.promise;
  }
  function acquireWriter(s, o) {
    if (s.writer) throw new TypeError('The stream is locked to a writer');
    const w = init(o || Object.create(WritableStreamDefaultWriter.prototype),
      { kind: 'writer', stream: s });
    s.writer = w;
    const { state, error } = s;
    w.ready = state === 'erroring' || state === 'errored' ? failed(error)
      : state === 'writable' && !closing(s) && s.backpressure ? deferred() : settled();
    w.closed = state === 'errored' ? failed(error) : state === 'closed' ? settled() : deferred();
    return w;
  }
  function releaseWriter(w) {
    const e = new TypeError('The writer was released');
    failReady(w, e);
    if (w.closed.pending) w.closed.reject(e); else w.closed = failed(e);
    handled(w.closed.promise);
    w.stream.writer = null;
    w.stream = null;
  }

  const writable = (o) => stateOf(o, 'writable');
  class WritableStream {
    constructor(underlyingSink, strategy) {
      if (underlyingSink === null || !['undefined', 'object',
        'function'].includes(typeof underlyingSink)) {
        throw new TypeError('The underlying sink is not an object');
      }
      const how = strategyOf(strategy);
      const sink = underlyingSink === undefined ? {} : underlyingSink;
      const { abort, close, start, type, write: put } =
        callbacks(sink, ['abort', 'close', 'start', 'type', 'write']);
      if (type !== undefined) throw new RangeError('Invalid type of an underlying sink');
      const size = sizeOf(how);
      const hwm = highWaterMark(how, 1);
      const call = (f, ...args) => Reflect.apply(f, sink, args);
      newWritable(this, (c) => (start ? call(start, c.self) : undefined),
        put ? (chunk) => attempt(() => call(put, chunk, recordOf(this).controller.self)) : nothing,
        close ? () => attempt(() => call(close)) : nothing,
        abort ? (reason) => attempt(() => call(abort, reason)) : nothing, hwm, size);
    }
    get locked() { return writable(this).writer !== null; }
    abort(reason) {
      try {
        const s = writable(this);
        if (s.writer) throw new TypeError('The stream is locked');
        return abortWritable(s, reason);
      } catch (e) { return rejected(e); }
    }
    close() {
      try {
        const s = writable(this);
        if (s.writer) throw new TypeError('The stream is locked');
        if (closing(s)) throw new TypeError('The stream is closing');
        return closeWritable(s);
      } catch (e) { return rejected(e); }
    }
    getWriter() { return acquireWriter(writable(this)).self; }
  }
  expose(WritableStream, ['locked', 'abort', 'close', 'getWriter']);

  class WritableStreamDefaultWriter {
    constructor(stream) { acquireWriter(writable(stream), this); }
    get closed() { return is(this, 'writer') ? recordOf(this).closed.promise :
      rejected(new TypeError('Illegal invocation')); }
    get ready() { return is(this, 'writer') ? recordOf(this).ready.promise :
      rejected(new TypeError('Illegal invocation')); }
    get desiredSize() {
      const { stream } = stateOf(this, 'writer');
      if (!stream) throw new TypeError('The writer is released');
      if (stream.state === 'errored' || stream.state === 'erroring') return null;
      return stream.state === 'closed' ? 0 : stream.controller.hwm - stream.controller.total;
    }
    abort(reason) {
      try {
        const { stream } = stateOf(this, 'writer');
        if (!stream) throw new TypeError('The writer is released');
        return abortWritable(stream, reason);
      } catch (e) { return rejected(e); }
    }
    close() {
      try {
        const { stream } = stateOf(this, 'writer');
        if (!stream) throw new TypeError('The writer is released');
        if (closing(stream)) throw new TypeError('The stream is closing');
        return closeWritable(stream);
      } catch (e) { return rejected(e); }
    }
    releaseLock() { const w = stateOf(this, 'writer'); if (w.stream) releaseWriter(w); }
    write(chunk) {
      try {
        const w = stateOf(this, 'writer');
        if (!w.stream) throw new TypeError('The writer is released');
        return write(w, chunk);
      } catch (e) { return rejected(e); }
    }
  }
  expose(WritableStreamDefaultWriter, ['closed', 'desiredSize', 'ready', 'abort', 'close',
    'releaseLock', 'write']);

  class WritableStreamDefaultController {
    constructor() { throw new TypeError('Illegal constructor'); }
    get signal() { return stateOf(this, 'wc').abortController.signal; }
    error(e) { errorWritable(stateOf(this, 'wc'), e); }
  }
  expose(WritableStreamDefaultController, ['signal', 'error']);

  // --- TransformStream (§6) ---
  // `t`: { readable, writable, backpressure, change (deferred), transform,
  // flush, cancel, finish (deferred) }.
  function setTransformBackpressure(t, on) {
    if (t.change) t.change.resolve(undefined);
    t.change = deferred();
    t.backpressure = on;
  }
  function errorWritableSide(t, e) {
    t.transform = t.flush = t.cancel = undefined;
    errorWritable(t.writable.controller, e);
    if (t.backpressure) setTransformBackpressure(t, false);
  }
  function transformEnqueue(t, chunk) {
    const c = t.readable.controller;
    checked(c);
    try {
      controllerEnqueue(c, chunk);
    } catch (e) {
      errorWritableSide(t, e);
      throw t.readable.error;
    }
    if (!shouldPull(c) && !t.backpressure) setTransformBackpressure(t, true);
  }
  function newTransform(o, start, transform, flush, cancel, writableHow, readableHow) {
    const t = init(o, { kind: 'transform', transform, flush, cancel, change: null, finish: null });
    t.controller = init(Object.create(TransformStreamDefaultController.prototype),
      { kind: 'tc', t });
    const started = deferred();
    const run = (chunk) => then(t.transform(chunk), undefined, (e) => {
      controllerError(t.readable.controller, e);
      errorWritableSide(t, e);
      throw e;
    });
    // Once: run `action`, then settle the other side.
    const finishWith = (action, ok, no) => {
      if (t.finish) return t.finish.promise;
      t.finish = deferred();
      const { promise } = t.finish;
      const done = action();
      t.transform = t.flush = t.cancel = undefined;
      then(done, () => ok(t.finish), (e) => { no(e); t.finish.reject(e); });
      return promise;
    };
    const readableError = (e) => controllerError(t.readable.controller, e);
    t.writable = createWritable(() => started.promise, (chunk) => {
      if (!t.backpressure) return run(chunk);
      return then(t.change.promise, () => {
        if (t.writable.state === 'erroring') throw t.writable.error;
        return run(chunk);
      });
    }, () => finishWith(() => t.flush(), (d) => {
      if (t.readable.state === 'errored') { d.reject(t.readable.error); return; }
      controllerClose(t.readable.controller);
      d.resolve(undefined);
    }, readableError), (reason) => finishWith(() => t.cancel(reason), (d) => {
      if (t.readable.state === 'errored') { d.reject(t.readable.error); return; }
      readableError(reason);
      d.resolve(undefined);
    }, readableError), ...writableHow);
    const unblock = (e) => {
      errorWritable(t.writable.controller, e);
      if (t.backpressure) setTransformBackpressure(t, false);
    };
    t.readable = createReadable(() => started.promise, () => {
      setTransformBackpressure(t, false);
      return t.change.promise;
    }, (reason) => finishWith(() => t.cancel(reason), (d) => {
      if (t.writable.state === 'errored') { d.reject(t.writable.error); return; }
      unblock(reason);
      d.resolve(undefined);
    }, unblock), ...readableHow);
    setTransformBackpressure(t, true);
    started.resolve(start(t.controller.self));
    return t;
  }
  class TransformStream {
    constructor(transformer, writableStrategy, readableStrategy) {
      const o = transformer === undefined ? {} : transformer;
      if (o === null || (typeof o !== 'object' &&
        typeof o !== 'function')) throw new TypeError('The transformer is not an object');
      const into = strategyOf(writableStrategy), out = strategyOf(readableStrategy);
      const names = ['cancel', 'flush', 'readableType', 'start', 'transform', 'writableType'];
      const { cancel, flush, readableType, start, transform, writableType } = callbacks(o, names);
      if (readableType !== undefined) throw new RangeError('Invalid readableType');
      if (writableType !== undefined) throw new RangeError('Invalid writableType');
      const outHow = [highWaterMark(out, 0), sizeOf(out)], intoHow =
        [highWaterMark(into, 1), sizeOf(into)];
      const call = (f, ...args) => Reflect.apply(f, o, args);
      const self = () => recordOf(this).controller.self;
      newTransform(this, (c) => (start ? call(start, c) : undefined),
        transform ? (chunk) => attempt(() => call(transform, chunk, self())) : (chunk) =>
          attempt(() => transformEnqueue(recordOf(this), chunk)),
        flush ? () => attempt(() => call(flush, self())) : nothing,
        cancel ? (reason) => attempt(() => call(cancel, reason)) : nothing, intoHow, outHow);
    }
    get readable() { return stateOf(this, 'transform').readable.self; }
    get writable() { return stateOf(this, 'transform').writable.self; }
  }
  expose(TransformStream, ['readable', 'writable']);
  class TransformStreamDefaultController {
    constructor() { throw new TypeError('Illegal constructor'); }
    get desiredSize() { return desired(stateOf(this, 'tc').t.readable.controller); }
    enqueue(chunk) { transformEnqueue(stateOf(this, 'tc').t, chunk); }
    error(e) {
      const { t } = stateOf(this, 'tc');
      controllerError(t.readable.controller, e);
      errorWritableSide(t, e);
    }
    terminate() {
      const { t } = stateOf(this, 'tc');
      controllerClose(t.readable.controller);
      errorWritableSide(t, new TypeError('The transform stream was terminated'));
    }
  }
  expose(TransformStreamDefaultController, ['desiredSize', 'enqueue', 'error', 'terminate']);

  // --- Queuing strategies (§7) ---
  function strategy(name, size) {
    const C = { [name]: class {
      constructor(how) {
        if (how === undefined || how === null ||
          (typeof how !== 'object' && typeof how !== 'function')) {
          throw new TypeError("Failed to construct '" + name + "': 1 argument required");
        }
        if (how.highWaterMark === undefined) throw new TypeError('highWaterMark is required');
        init(this, { kind: name, highWaterMark: Number(how.highWaterMark) });
      }
      get highWaterMark() { return stateOf(this, name).highWaterMark; }
      get size() { stateOf(this, name); return size; }
    } }[name];
    expose(C, ['highWaterMark', 'size']);
  }
  strategy('CountQueuingStrategy', { size: () => 1 }.size);
  strategy('ByteLengthQueuingStrategy', { size: (chunk) => chunk.byteLength }.size);

  // --- TextEncoderStream / TextDecoderStream (Encoding §8) ---
  const codec = (o, transform, flush, extra) => {
    const t = newTransform({}, () => undefined, (chunk) => attempt(() => transform(chunk, t)), () =>
      attempt(() => flush(t)), nothing, [], [0]);
    init(o, Object.assign({ kind: 'codec', t }, extra));
  };
  const pairOf = (C) => {
    for (const k of ['readable', 'writable']) {
      defineProperty(C.prototype, k, { get() { return stateOf(this, 'codec').t[k].self; },
        enumerable: true, configurable: true });
    }
  };
  class TextEncoderStream {
    constructor() {
      const encoder = new TextEncoder();
      let high = '';
      codec(this, (chunk, t) => {
        let s = high + String(chunk);
        high = '';
        // Half of a surrogate pair waits for the other half.
        if (/[\ud800-\udbff]$/.test(s)) { high = s.slice(-1); s = s.slice(0, -1); }
        if (s) transformEnqueue(t, encoder.encode(s));
      }, (t) => { if (high) transformEnqueue(t, encoder.encode(high)); });
    }
    get encoding() { stateOf(this, 'codec'); return 'utf-8'; }
  }
  class TextDecoderStream {
    constructor(label, options) {
      const decoder = new TextDecoder(label === undefined ? 'utf-8' : label, dict(options));
      codec(this, (chunk, t) => {
        if (!ArrayBuffer.isView(chunk) &&
          !(chunk instanceof ArrayBuffer)) throw new TypeError('The chunk is not a BufferSource');
        const s = decoder.decode(chunk, { stream: true });
        if (s) transformEnqueue(t, s);
      }, (t) => { const s = decoder.decode(); if (s) transformEnqueue(t, s); }, { decoder });
    }
    get encoding() { return stateOf(this, 'codec').decoder.encoding; }
    get fatal() { return stateOf(this, 'codec').decoder.fatal; }
    get ignoreBOM() { return stateOf(this, 'codec').decoder.ignoreBOM; }
  }
  if (TextEncoder && TextDecoder) {
    pairOf(TextEncoderStream);
    pairOf(TextDecoderStream);
    expose(TextEncoderStream, ['encoding']);
    expose(TextDecoderStream, ['encoding', 'fatal', 'ignoreBOM']);
  }

  // --- CompressionStream / DecompressionStream (Compression §5) ---
  const FORMATS = ['deflate', 'deflate-raw', 'gzip'];
  const compression = (name, compress) => {
    const C = { [name]: class {
      constructor(format) {
        if (arguments.length === 0) throw new TypeError("Failed to construct '" + name + "': 1 argument required, but only 0 present.");
        format = String(format);
        if (!FORMATS.includes(format)) throw new TypeError("Failed to construct '" + name + "': Unsupported compression format: '" + format + "'");
        const state = codecs.make(FORMATS.indexOf(format), compress);
        const step = (t, chunk) => {
          const { bytes, ok } = codecs.step(state, chunk);
          if (bytes.byteLength) transformEnqueue(t, new Uint8Array(bytes));
          if (!ok) throw new TypeError('The compressed data was not valid.');
        };
        codec(this, (chunk, t) => {
          if (!ArrayBuffer.isView(chunk) && !(chunk instanceof ArrayBuffer)) throw new TypeError('The chunk is not a BufferSource');
          step(t, chunk);
        }, step);
      }
    } }[name];
    pairOf(C);
    expose(C, []);
  };
  compression('CompressionStream', true);
  compression('DecompressionStream', false);

  // --- for the platform ---
  // The bytes of a body or a blob as a byte stream, in one chunk.
  function ofBytes(bytes) {
    const s = createReadable(() => undefined, () => {
      if (bytes.byteLength) controllerEnqueue(s.controller, bytes);
      controllerClose(s.controller);
      return nothing();
    }, null, 0, null, true);
    return s.self;
  }
  // All bytes of a stream of `Uint8Array`s.
  function readAll(stream) {
    const r = acquireReader(readable(stream));
    return new P((ok, no) => {
      const chunks = [];
      let size = 0;
      const next = () => read(r, {
        chunk(v) {
          if (!(v instanceof Uint8Array)) {
            const e = new TypeError('A chunk of the body is not a Uint8Array');
            handled(cancelReadable(r.stream, e));
            no(e);
            return;
          }
          chunks.push(v);
          size += v.byteLength;
          queueMicrotask(next);
        },
        close() {
          const all = new Uint8Array(size);
          let at = 0;
          for (const c of chunks) { all.set(c, at); at += c.byteLength; }
          ok(all);
        },
        error: no,
      });
      next();
    });
  }
  // Transfer (§4.2.5): `send` pipes the stream into a port, `receive` makes a
  // stream of what arrives at one (§8.2, cross-realm transforms).
  function send(stream, port) {
    const s = unlocked(readable(stream));
    let ready = deferred();
    // A `DOMException` is not cloned (`worker/clone.rs`): send its parts.
    const fail = (e) => port.postMessage(e instanceof DOMException
      ? { type: 'error', dom: [e.message, e.name] } : { type: 'error', value: e });
    const w = createWritable(() => undefined, (chunk) => then(ready.promise, () => {
      ready = deferred();
      try { port.postMessage({ type: 'chunk', value: chunk }); } catch (e) { fail(e); port.close();
        throw e; }
    }), () => { port.postMessage({ type: 'close' }); port.close(); return nothing(); },
    (e) => { try { fail(e); } catch (x) { return rejected(x); } finally { port.close();
      } return nothing(); });
    port.onmessage = ({ data }) => {
      if (data.type === 'error') errorWritable(w.controller, data.value);
      ready.resolve(undefined);
    };
    handled(pipe(s, w, {}));
  }
  function receive(port) {
    const s = createReadable(() => undefined,
      () => { port.postMessage({ type: 'pull' }); return nothing(); }, (e) => {
      try { port.postMessage({ type: 'error', value: e }); } catch (x) { return rejected(x);
        } finally { port.close(); }
      return nothing();
    }, 0);
    port.onmessage = ({ data }) => {
      const c = s.controller;
      if (data.type === 'chunk') controllerEnqueue(c, data.value);
      else {
        if (data.type === 'close') controllerClose(c);
        else controllerError(c, data.dom ? new DOMException(...data.dom) : data.value);
        port.close();
      }
    };
    return s.self;
  }

  return {
    interfaces,
    is: (o) => is(o, 'readable'),
    locked: (o) => readable(o).reader !== null,
    disturbed: (o) => readable(o).disturbed,
    error: (o, e) => controllerError(readable(o).controller, e),
    lock: (o) => { const s = readable(o); s.disturbed = true; acquireReader(s); },
    tee: (o, copy) => tee(readable(o), copy).map((b) => b.self),
    ofBytes, readAll, send, receive,
  };
})
