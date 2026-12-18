// E106-M2: IndexedDB 3 over the natives of `idb/mod.rs` (`origin`, `load`,
// `save`, `remove`, `names`). The databases of a page live here, in memory:
// an object store is an array of records sorted by key, an index one sorted
// by its key and then the record's; a transaction that changed something
// saves its database as JSON when it commits.
// shortcut: transactions run their requests one per task, and a readwrite
// one copies the records of its stores when it starts (to undo an abort);
// keep an undo log when databases grow past thousands of records.
(function (native) {
  'use strict';
  const g = globalThis;
  const def = Object.defineProperty;
  const EventTarget = g.EventTarget;
  const dispatch = EventTarget.prototype.dispatchEvent;
  const setTimeout = g.setTimeout;
  const clone = (v) => native.clone(v);
  const TOKEN = Symbol('IndexedDB');
  const S = new WeakMap(); // interface object → its state
  const later = (f) => setTimeout(f, 0);
  const ex = (name, msg) => new g.DOMException(msg || name, name);
  const state = (o, kind) => {
    const s = S.get(o);
    if (!s || (kind && s.kind !== kind)) throw new TypeError('Illegal invocation');
    return s;
  };
  const illegal = (t) => {
    if (t !== TOKEN) throw new TypeError('Illegal constructor');
  };

  // --- Keys (§2.7): [type, value], types in order number < date < string <
  // binary < array.
  const NUM = 1, DATE = 2, STR = 3, BIN = 4, ARR = 5;
  const isDate = (v) => Object.prototype.toString.call(v) === '[object Date]';
  const bytes = (v) => {
    if (v instanceof ArrayBuffer) return new Uint8Array(v.slice(0));
    if (ArrayBuffer.isView(v)) return new Uint8Array(v.buffer.slice(v.byteOffset, v.byteOffset + v.byteLength));
    return null;
  };
  function toKey(v, seen) {
    if (typeof v === 'number') return Number.isNaN(v) ? null : [NUM, v];
    if (typeof v === 'string') return [STR, v];
    if (isDate(v)) {
      const t = v.getTime();
      return Number.isNaN(t) ? null : [DATE, t];
    }
    const b = bytes(v);
    if (b) return [BIN, b];
    if (Array.isArray(v)) {
      seen = seen || new Set();
      if (seen.has(v)) return null;
      seen.add(v);
      const out = [];
      for (let i = 0; i < v.length; i++) {
        if (!Object.prototype.hasOwnProperty.call(v, i)) return null;
        const k = toKey(v[i], seen);
        if (!k) return null;
        def(out, i, { value: k, writable: true, enumerable: true, configurable: true });
      }
      seen.delete(v);
      return [ARR, out];
    }
    return null;
  }
  const mustKey = (v) => {
    const k = toKey(v);
    if (!k) throw ex('DataError', 'The parameter is not a valid key.');
    return k;
  };
  const order = (x, y) => (x === y ? 0 : x < y ? -1 : 1);
  function cmp(a, b) {
    if (a[0] !== b[0]) return a[0] < b[0] ? -1 : 1;
    if (a[0] < BIN) return order(a[1], b[1]);
    const [x, y] = [a[1], b[1]];
    for (let i = 0; i < Math.min(x.length, y.length); i++) {
      const c = a[0] === BIN ? order(x[i], y[i]) : cmp(x[i], y[i]);
      if (c) return c;
    }
    return order(x.length, y.length);
  }
  function fromKey(k) {
    switch (k[0]) {
      case DATE: return new Date(k[1]);
      case BIN: return k[1].slice().buffer;
      case ARR: return k[1].map(fromKey);
      default: return k[1];
    }
  }

  // --- Key paths (§2.6) ---
  const IDENT = /^[\p{L}\p{Nl}$_][\p{L}\p{Nl}\p{Mn}\p{Mc}\p{Nd}\p{Pc}$\u200c\u200d]*$/u;
  const validPath = (p) => p === '' || p.split('.').every((id) => IDENT.test(id));
  function keyPathOf(p) {
    if (p === null || p === undefined) return null;
    if (Array.isArray(p) || (typeof p === 'object' && typeof p[Symbol.iterator] === 'function' && typeof p !== 'string')) {
      const list = Array.from(p, String);
      if (!list.length || !list.every(validPath)) throw ex('SyntaxError', 'The keyPath argument is not a valid key path.');
      return list;
    }
    const s = String(p);
    if (!validPath(s)) throw ex('SyntaxError', 'The keyPath argument is not a valid key path.');
    return s;
  }
  const NONE = {};
  function evalPath(value, path) {
    if (Array.isArray(path)) {
      const out = [];
      for (const p of path) {
        const v = evalPath(value, p);
        if (v === NONE) return NONE;
        out.push(v);
      }
      return out;
    }
    if (path === '') return value;
    for (const id of path.split('.')) {
      if (typeof value === 'string' && id === 'length') value = value.length;
      else if (Array.isArray(value) && id === 'length') value = value.length;
      else if (g.Blob && value instanceof g.Blob && (id === 'size' || id === 'type')) value = value[id];
      else if (g.File && value instanceof g.File && (id === 'name' || id === 'lastModified')) value = value[id];
      else if (value !== null && typeof value === 'object' && Object.prototype.hasOwnProperty.call(value, id)) value = value[id];
      else return NONE;
    }
    return value;
  }
  // The key a value has at `path`: a key, NONE (nothing there) or null (not a key).
  const keyAt = (value, path) => {
    const v = evalPath(value, path);
    return v === NONE ? NONE : toKey(v);
  };
  function canInject(value, path) {
    const ids = path.split('.');
    for (let i = 0; i < ids.length - 1; i++) {
      if (value === null || typeof value !== 'object') return false;
      if (!Object.prototype.hasOwnProperty.call(value, ids[i])) return true;
      value = value[ids[i]];
    }
    return value !== null && typeof value === 'object';
  }
  function inject(value, path, key) {
    const ids = path.split('.');
    for (let i = 0; i < ids.length - 1; i++) {
      if (!Object.prototype.hasOwnProperty.call(value, ids[i])) def(value, ids[i], { value: {}, writable: true, enumerable: true, configurable: true });
      value = value[ids[i]];
    }
    def(value, ids[ids.length - 1], { value: fromKey(key), writable: true, enumerable: true, configurable: true });
  }
  const pathOut = (p) => (Array.isArray(p) ? p.slice() : p);

  // --- Values: cloned with the transaction inactive (§5.x "clone a value").
  function cloneValue(tx, v) {
    const was = tx.state;
    tx.state = INACTIVE;
    try { return clone(v); } finally { tx.state = was; }
  }

  // --- Sorted records ---
  // The first position in `recs` not before `key` (`pk`: and that primary key).
  function lowerBound(recs, key, pk) {
    let lo = 0, hi = recs.length;
    while (lo < hi) {
      const mid = (lo + hi) >> 1;
      const r = recs[mid];
      const c = cmp(r.k, key) || (pk ? cmp(r.p, pk) : 0);
      if (c < 0) lo = mid + 1; else hi = mid;
    }
    return lo;
  }
  const inRange = (r, k) => !r || ((!r.lo || cmp(k, r.lo) > (r.loOpen ? 0 : -1)) && (!r.hi || cmp(k, r.hi) < (r.hiOpen ? 0 : 1)));
  function inRangeRecs(recs, range) {
    const start = range && range.lo ? lowerBound(recs, range.lo) : 0;
    const out = [];
    for (let i = start; i < recs.length && (!range || !range.hi || cmp(recs[i].k, range.hi) < (range.hiOpen ? 0 : 1)); i++) {
      if (inRange(range, recs[i].k)) out.push(recs[i]);
    }
    return out;
  }

  // --- The databases of this page: name → model ---
  const DBS = new Map();
  let origin;
  function newStore(name, keyPath, autoInc) {
    return { name, keyPath, autoInc, gen: 1, recs: [], indexes: new Map(), deleted: false };
  }
  function newIndex(name, keyPath, unique, multi) {
    return { name, keyPath, unique, multi, recs: [], deleted: false };
  }
  // The index keys of value `v`.
  // (§ "multiEntry key": an array gives each of its elements that is a key.)
  function indexKeys(idx, v) {
    const at = evalPath(v, idx.keyPath);
    if (idx.multi && Array.isArray(at)) {
      const out = [];
      for (let i = 0; i < at.length; i++) {
        const sub = Object.prototype.hasOwnProperty.call(at, i) ? toKey(at[i]) : null;
        if (sub && !out.some((o) => cmp(o, sub) === 0)) out.push(sub);
      }
      return out;
    }
    const k = at === NONE ? null : toKey(at);
    return k ? [k] : [];
  }
  function indexAdd(idx, pk, v) {
    for (const k of indexKeys(idx, v)) idx.recs.splice(lowerBound(idx.recs, k, pk), 0, { k, p: pk });
  }
  function indexRemove(idx, pk) {
    idx.recs = idx.recs.filter((r) => cmp(r.p, pk) !== 0);
  }
  // Store `v` under `key` (§5.1 "store a record into an object store"); a
  // record that fails leaves the key generator as it was.
  function storeRecord(st, v, key, noOverwrite) {
    const gen = st.gen;
    try { return storeIn(st, v, key, noOverwrite); } catch (e) { st.gen = gen; throw e; }
  }
  function storeIn(st, v, key, noOverwrite) {
    if (st.autoInc) {
      if (!key) {
        if (st.gen > 2 ** 53) throw ex('ConstraintError', 'The key generator is exhausted.');
        key = [NUM, st.gen++];
        if (st.keyPath !== null) inject(v, st.keyPath, key);
      } else if (key[0] === NUM && key[1] >= st.gen) {
        st.gen = key[1] >= 2 ** 53 ? Infinity : Math.floor(key[1]) + 1;
      }
    }
    const at = lowerBound(st.recs, key);
    const there = at < st.recs.length && cmp(st.recs[at].k, key) === 0;
    if (there && noOverwrite) throw ex('ConstraintError', 'A record with that key exists already.');
    for (const idx of st.indexes.values()) {
      if (!idx.unique || idx.filling) continue;
      for (const k of indexKeys(idx, v)) {
        const i = lowerBound(idx.recs, k);
        if (i < idx.recs.length && cmp(idx.recs[i].k, k) === 0 && cmp(idx.recs[i].p, key) !== 0) {
          throw ex('ConstraintError', 'A unique index has that key already.');
        }
      }
    }
    const filled = Array.from(st.indexes.values()).filter((i) => !i.filling);
    if (there) for (const idx of filled) indexRemove(idx, key);
    st.recs.splice(at, there ? 1 : 0, { k: key, p: key, v });
    for (const idx of filled) indexAdd(idx, key, v);
    return key;
  }
  function deleteRange(st, range) {
    const gone = inRangeRecs(st.recs, range);
    if (!gone.length) return;
    const set = new Set(gone);
    st.recs = st.recs.filter((r) => !set.has(r));
    for (const idx of st.indexes.values()) idx.recs = idx.recs.filter((r) => !gone.some((x) => cmp(x.k, r.p) === 0));
  }

  // --- Saving: the database as one value, cloned and written by `native`
  // (keys as script values; an index is rebuilt from its store's records).
  function save(m) {
    const stores = Array.from(m.stores.values(), (st) => ({
      name: st.name, keyPath: st.keyPath, autoInc: st.autoInc, gen: st.gen,
      indexes: Array.from(st.indexes.values(), (i) => ({ name: i.name, keyPath: i.keyPath, unique: i.unique, multi: i.multi })),
      recs: st.recs.map((r) => [fromKey(r.k), r.v]),
    }));
    native.save(origin, m.name, { version: m.version, stores });
    m.saved = m.version;
  }
  function model(name) {
    let m = DBS.get(name);
    if (m) return m;
    m = { name, version: 0, saved: 0, stores: new Map(), conns: new Set(), txs: [], queue: [], busy: false };
    const j = native.load(origin, name);
    if (j) {
      try {
        m.version = m.saved = j.version;
        for (const s of j.stores) {
          const st = newStore(s.name, s.keyPath, s.autoInc);
          st.gen = s.gen;
          st.recs = s.recs.map(([k, v]) => {
            const key = mustKey(k);
            return { k: key, p: key, v };
          });
          for (const i of s.indexes) {
            const idx = newIndex(i.name, i.keyPath, i.unique, i.multi);
            for (const r of st.recs) indexAdd(idx, r.k, r.v);
            st.indexes.set(i.name, idx);
          }
          m.stores.set(st.name, st);
        }
      } catch (e) {
        m.version = 0; // an unreadable file is no database
        m.stores = new Map();
      }
    }
    DBS.set(name, m);
    return m;
  }

  // --- Events ---
  class IDBVersionChangeEvent extends g.Event {
    constructor(type, init) {
      super(type, init);
      const i = init || {};
      S.set(this, { kind: 'vce', oldVersion: Number(i.oldVersion) || 0, newVersion: i.newVersion === undefined || i.newVersion === null ? null : Number(i.newVersion) });
    }
    get oldVersion() { return state(this, 'vce').oldVersion; }
    get newVersion() { return state(this, 'vce').newVersion; }
  }
  function fire(target, type, init, versions) {
    const ev = versions ? new IDBVersionChangeEvent(type, Object.assign({}, init, versions)) : new g.Event(type, init);
    ev.__sf_trusted = true;
    dispatch.call(target, ev);
    return ev;
  }
  const handlerSlots = new WeakMap();
  function handlers(proto, names) {
    for (const n of names) {
      def(proto, 'on' + n, {
        get() { state(this); const h = handlerSlots.get(this); return (h && h[n]) || null; },
        set(v) {
          state(this);
          let h = handlerSlots.get(this);
          if (!h) handlerSlots.set(this, (h = {}));
          h[n] = typeof v === 'function' || (v !== null && typeof v === 'object') ? v : null;
        },
        enumerable: true, configurable: true,
      });
      const d = Object.getOwnPropertyDescriptor(proto, 'on' + n);
      def(d.get, 'name', { value: 'get on' + n });
      def(d.set, 'name', { value: 'set on' + n });
    }
  }
  const parent = (o, p) => def(o, '__sf_parent', { value: p, writable: true, configurable: true });

  // --- DOMStringList ---
  class DOMStringList {
    constructor() { illegal(arguments[0]); }
    get length() { return state(this, 'list').items.length; }
    item(i) { const a = state(this, 'list').items; i = Number(i) >>> 0; return i < a.length ? a[i] : null; }
    contains(s) { return state(this, 'list').items.includes(String(s)); }
    [Symbol.iterator]() { return state(this, 'list').items[Symbol.iterator](); }
  }
  function stringList(names) {
    const items = Array.from(names).sort((a, b) => order(a, b));
    const l = new DOMStringList(TOKEN);
    S.set(l, { kind: 'list', items });
    items.forEach((v, i) => def(l, i, { value: v, enumerable: true }));
    return l;
  }

  // --- Requests ---
  class IDBRequest extends EventTarget {
    constructor() { illegal(arguments[0]); super(); }
    get result() {
      const s = state(this);
      if (!s.done) throw ex('InvalidStateError', 'The request has not finished.');
      return s.result;
    }
    get error() {
      const s = state(this);
      if (!s.done) throw ex('InvalidStateError', 'The request has not finished.');
      return s.error;
    }
    get source() { return state(this).source; }
    get transaction() { const t = state(this).tx; return t ? t.obj : null; }
    get readyState() { return state(this).done ? 'done' : 'pending'; }
  }
  handlers(IDBRequest.prototype, ['success', 'error']);
  class IDBOpenDBRequest extends IDBRequest {
    constructor() { super(arguments[0]); }
  }
  handlers(IDBOpenDBRequest.prototype, ['blocked', 'upgradeneeded']);
  function newRequest(source, tx, Cls) {
    const r = new (Cls || IDBRequest)(TOKEN);
    S.set(r, { kind: 'req', source, tx, done: false, result: undefined, error: null });
    if (tx) parent(r, tx.obj);
    return r;
  }

  // --- Transactions ---
  const ACTIVE = 'active', INACTIVE = 'inactive', FINISHED = 'finished';
  const mustActive = (tx) => {
    if (tx.state !== ACTIVE) throw ex('TransactionInactiveError', 'The transaction is not active.');
  };
  const writes = (tx) => {
    if (tx.mode === 'readonly') throw ex('ReadOnlyError', 'The transaction is read-only.');
  };
  // Queue `op` on `tx`; its result or exception settles request `r`.
  function request(tx, source, op, r) {
    r = r || newRequest(source, tx);
    tx.queue.push({ r, op });
    pump(tx);
    return r;
  }
  function overlaps(a, b) {
    if (a.mode === 'versionchange' || b.mode === 'versionchange') return true;
    if (a.mode === 'readonly' && b.mode === 'readonly') return false;
    return a.scope.some((n) => b.scope.includes(n));
  }
  // Earlier transactions not yet finished whose scope overlaps (a finished
  // one leaves `model.txs` once its complete / abort event was fired).
  function blocked(tx) {
    for (const o of tx.model.txs) {
      if (o === tx) return false;
      if (overlaps(o, tx)) return true;
    }
    return false;
  }
  function snapshot(tx) {
    if (tx.mode === 'readonly') return;
    const m = tx.model;
    const stores = tx.mode === 'versionchange' ? Array.from(m.stores.values()) : tx.scope.map((n) => m.stores.get(n));
    tx.undo = {
      version: m.version,
      names: new Map(m.stores),
      stores: stores.map((st) => ({ st, name: st.name, gen: st.gen, recs: st.recs.slice(), indexes: new Map(st.indexes), idx: Array.from(st.indexes.values(), (i) => [i, i.name, i.recs.slice()]) })),
    };
  }
  const aborted = () => ex('AbortError', 'The transaction was aborted.');
  // After the listeners of `ev` and the microtasks they queued: inactive
  // again, and aborted if a listener threw (or `failed`, uncanceled).
  function afterEvent(tx, ev, failed) {
    native.afterMicrotasks(() => {
      if (tx.state === FINISHED) return;
      if (tx.state === ACTIVE) tx.state = INACTIVE;
      // (after commit() nothing stops the commit)
      if (ev.__sf_threw && !tx.committing) return abort(tx, aborted());
      if (failed && !ev.defaultPrevented) return abort(tx, failed);
      pump(tx);
    });
  }
  function pump(tx) {
    if (tx.state === FINISHED || tx.busy) return;
    if (!tx.started) {
      if (blocked(tx)) return;
      tx.started = true;
      snapshot(tx);
    }
    const item = tx.queue.shift();
    if (!item) {
      if (tx.state === INACTIVE) commit(tx);
      return;
    }
    tx.busy = true;
    tx.running = item; // (an abort meanwhile fails its request too)
    later(() => {
      tx.busy = false;
      tx.running = null;
      if (tx.state === FINISHED) return;
      if (!item.r) {
        // An operation without a request (an index being filled).
        try { item.op(); } catch (e) { return abort(tx, e); }
        return pump(tx);
      }
      const s = state(item.r);
      let ok = true, result;
      try { result = item.op(); } catch (e) { ok = false; result = e; }
      s.done = true;
      if (!tx.committing) tx.state = ACTIVE;
      s.result = ok ? result : undefined;
      s.error = ok ? undefined : result;
      const ev = ok ? fire(item.r, 'success', { bubbles: false, cancelable: false }) : fire(item.r, 'error', { bubbles: true, cancelable: true });
      afterEvent(tx, ev, ok ? null : result);
    });
  }
  function settle(tx) {
    const m = tx.model;
    m.txs = m.txs.filter((t) => t !== tx);
    tx.conn.txs.delete(tx);
    for (const t of m.txs.slice()) pump(t);
    closed(tx.conn);
  }
  function commit(tx) {
    tx.state = FINISHED;
    if (tx.mode !== 'readonly' && DBS.get(tx.model.name) === tx.model) save(tx.model);
    later(() => {
      if (tx.mode === 'versionchange') tx.conn.upgrade = null;
      fire(tx.obj, 'complete', { bubbles: false, cancelable: false });
      settle(tx);
      if (tx.done) tx.done(true);
    });
  }
  function abort(tx, error) {
    if (tx.state === FINISHED) return;
    tx.state = FINISHED;
    tx.error = error || null;
    const u = tx.undo;
    if (u) {
      const m = tx.model;
      m.version = u.version;
      m.stores = u.names;
      for (const s of u.stores) {
        Object.assign(s.st, { name: s.name, gen: s.gen, recs: s.recs, indexes: s.indexes, deleted: false });
        for (const [i, name, recs] of s.idx) Object.assign(i, { name, recs, deleted: false });
      }
      // What the transaction made is gone: its stores (with their indexes)
      // and the indexes it added to the others.
      for (const st of tx.created || []) {
        if (u.names.get(st.name) === st) continue;
        st.deleted = true;
        for (const i of st.indexes.values()) i.deleted = true;
        st.indexes = new Map();
      }
      for (const [st, i] of tx.createdIdx || []) if (st.indexes.get(i.name) !== i) i.deleted = true;
      for (const [st, h] of tx.stores) {
        const hs = S.get(h);
        hs.name = st.name;
        for (const [i, ih] of hs.indexes) S.get(ih).name = i.name;
      }
      if (tx.mode === 'versionchange') tx.conn.version = u.version;
    }
    const pending = [tx.running].concat(tx.queue.splice(0)).filter((item) => item && item.r);
    tx.running = null;
    for (const item of pending) Object.assign(state(item.r), { done: true, result: undefined, error: aborted() });
    later(() => {
      for (const item of pending) fire(item.r, 'error', { bubbles: true, cancelable: true });
      if (tx.mode === 'versionchange') tx.conn.upgrade = null;
      fire(tx.obj, 'abort', { bubbles: true, cancelable: false });
      settle(tx);
      if (tx.done) tx.done(false);
    });
  }
  function newTx(conn, scope, mode, durability) {
    const obj = new IDBTransaction(TOKEN);
    const tx = { kind: 'tx', obj, conn, model: conn.model, scope, mode, durability, state: ACTIVE, queue: [], error: null, stores: new Map(), started: false, busy: false };
    S.set(obj, tx);
    parent(obj, conn.obj);
    conn.txs.add(tx);
    conn.model.txs.push(tx);
    // An upgrade is made inactive after its upgradeneeded event (`runOpen`).
    if (mode !== 'versionchange') {
      native.afterMicrotasks(() => {
        if (tx.state === ACTIVE) tx.state = INACTIVE;
        pump(tx);
      });
    }
    return tx;
  }
  class IDBTransaction extends EventTarget {
    constructor() { illegal(arguments[0]); super(); }
    get objectStoreNames() { const tx = state(this, 'tx'); return stringList(tx.mode === 'versionchange' ? tx.model.stores.keys() : tx.scope); }
    get mode() { return state(this, 'tx').mode; }
    get durability() { return state(this, 'tx').durability; }
    get db() { return state(this, 'tx').conn.obj; }
    get error() { return state(this, 'tx').error; }
    objectStore(name) {
      const tx = state(this, 'tx');
      if (tx.state === FINISHED) throw ex('InvalidStateError', 'The transaction has finished.');
      name = String(name);
      const st = tx.model.stores.get(name);
      if (!st || (tx.mode !== 'versionchange' && !tx.scope.includes(name))) throw ex('NotFoundError', 'No object store named ' + name + '.');
      return storeHandle(tx, st);
    }
    abort() {
      const tx = state(this, 'tx');
      if (tx.state === FINISHED || tx.committing) throw ex('InvalidStateError', 'The transaction has finished.');
      abort(tx, null);
    }
    commit() {
      const tx = state(this, 'tx');
      if (tx.state !== ACTIVE) throw ex('InvalidStateError', 'The transaction is not active.');
      tx.committing = true;
      tx.state = INACTIVE;
      pump(tx);
    }
  }
  handlers(IDBTransaction.prototype, ['complete', 'error', 'abort']);

  // --- Object stores ---
  const need = (got, n, what) => {
    if (got < n) throw new TypeError("Failed to execute '" + what + "': " + n + ' argument' + (n > 1 ? 's' : '') + ' required.');
  };
  function storeHandle(tx, st) {
    let h = tx.stores.get(st);
    if (!h) {
      h = new IDBObjectStore(TOKEN);
      // A handle keeps its name and (outside an upgrade) index names from
      // when it was made: a later rename does not reach it.
      S.set(h, { kind: 'store', tx, st, name: st.name, keyPath: pathOut(st.keyPath), indexNames: Array.from(st.indexes.keys()), indexes: new Map() });
      tx.stores.set(st, h);
    }
    return h;
  }
  const live = (s) => {
    if (s.st.deleted) throw ex('InvalidStateError', 'The object store has been deleted.');
  };
  // `query` as a key range: a range, a key, or (when `all`) everything.
  function rangeOf(query, all) {
    if (query instanceof IDBKeyRange) return state(query, 'range');
    if ((query === undefined || query === null) && all) return null;
    const k = mustKey(query);
    return { lo: k, hi: k, loOpen: false, hiOpen: false };
  }
  const countOf = (c) => {
    if (c === undefined) return Infinity;
    const n = Number(c);
    if (!Number.isFinite(n) || n < 0 || n > 4294967295) throw new TypeError('The count is out of range.');
    return Math.floor(n) || Infinity;
  };
  const DIRS = ['next', 'nextunique', 'prev', 'prevunique'];
  const dirOf = (d) => {
    const dir = d === undefined ? 'next' : String(d);
    if (!DIRS.includes(dir)) throw new TypeError('The direction is not one of ' + DIRS.join(', ') + '.');
    return dir;
  };
  // `getAll(queryOrOptions, count)`: an object that is not a key (range) is an
  // IDBGetAllOptions dictionary.
  const keyish = (v) => v instanceof IDBKeyRange || isDate(v) || Array.isArray(v) || v instanceof ArrayBuffer || ArrayBuffer.isView(v);
  function allOptions(qo, count, dict) {
    if (dict || (qo !== null && typeof qo === 'object' && !keyish(qo))) {
      const o = qo === undefined || qo === null ? {} : qo;
      return { query: o.query, n: countOf(o.count), dir: dirOf(o.direction) };
    }
    return { query: qo, n: countOf(count), dir: 'next' };
  }
  // The records of `recs` in `range`, in direction `dir`, at most `n`.
  function collect(recs, range, dir, n) {
    let out = inRangeRecs(recs, range);
    if (dir.endsWith('unique')) out = out.filter((r, i) => i === 0 || cmp(out[i - 1].k, r.k) !== 0);
    if (dir.startsWith('prev')) out.reverse();
    return out.slice(0, n);
  }
  class IDBRecord {
    constructor() { illegal(arguments[0]); }
    get key() { return state(this, 'record').key; }
    get primaryKey() { return state(this, 'record').primaryKey; }
    get value() { return state(this, 'record').value; }
  }
  function record(key, primaryKey, value) {
    const r = new IDBRecord(TOKEN);
    S.set(r, { kind: 'record', key, primaryKey, value });
    return r;
  }
  // `getAll` / `getAllKeys` / `getAllRecords` of a store or index handle.
  function getAll(h, what, qo, count) {
    const s = state(h);
    const index = s.kind === 'index';
    const st = index ? s.store.st : s.st;
    live(index ? s.store : s);
    if (index && s.idx.deleted) throw ex('InvalidStateError', 'The index has been deleted.');
    mustActive(s.tx);
    const o = allOptions(qo, count, what === 'records');
    const range = rangeOf(o.query, true);
    return request(s.tx, h, () => collect(index ? s.idx.recs : st.recs, range, o.dir, o.n).map((r) => {
      const value = () => clone(index ? recordOf(st, r).v : r.v);
      if (what === 'values') return value();
      if (what === 'keys') return fromKey(r.p);
      return record(fromKey(r.k), fromKey(r.p), value());
    }));
  }
  function put(h, value, key, noOverwrite) {
    const s = state(h, 'store');
    live(s);
    mustActive(s.tx);
    writes(s.tx);
    const st = s.st;
    if (st.keyPath !== null && key !== undefined) throw ex('DataError', 'The object store uses in-line keys and the key parameter was provided.');
    if (st.keyPath === null && !st.autoInc && key === undefined) throw ex('DataError', 'The object store uses out-of-line keys and has no key generator and the key parameter was not provided.');
    let k = key === undefined ? null : mustKey(key);
    const v = cloneValue(s.tx, value);
    if (st.keyPath !== null) {
      const at = keyAt(v, st.keyPath);
      if (at === null) throw ex('DataError', 'Evaluating the object store\'s key path yielded a value that is not a valid key.');
      if (at === NONE) {
        if (!st.autoInc) throw ex('DataError', 'Evaluating the object store\'s key path did not yield a value.');
        if (!canInject(v, st.keyPath)) throw ex('DataError', 'A generated key could not be inserted into the value.');
      } else k = at;
    }
    return request(s.tx, h, () => fromKey(storeRecord(st, v, k, noOverwrite)));
  }
  function reader(h, query, all, op) {
    const s = state(h);
    live(s.kind === 'index' ? s.store : s);
    if (s.kind === 'index' && s.idx.deleted) throw ex('InvalidStateError', 'The index has been deleted.');
    mustActive(s.tx);
    const range = rangeOf(query, all);
    return request(s.tx, h, () => op(range));
  }
  const upgrading = (s) => {
    if (s.tx.mode !== 'versionchange') throw ex('InvalidStateError', 'Not in a version change transaction.');
  };
  class IDBObjectStore {
    constructor() { illegal(arguments[0]); }
    get name() { return state(this, 'store').name; }
    set name(n) {
      const s = state(this, 'store');
      n = String(n);
      upgrading(s);
      live(s);
      mustActive(s.tx);
      if (n === s.st.name) return;
      const m = s.tx.model;
      if (m.stores.has(n)) throw ex('ConstraintError', 'An object store named ' + n + ' exists already.');
      m.stores.delete(s.st.name);
      s.st.name = s.name = n;
      m.stores.set(n, s.st);
    }
    get keyPath() { return state(this, 'store').keyPath; }
    get indexNames() {
      const s = state(this, 'store');
      return stringList(s.tx.mode === 'versionchange' ? s.st.indexes.keys() : s.indexNames);
    }
    get transaction() { return state(this, 'store').tx.obj; }
    get autoIncrement() { return state(this, 'store').st.autoInc; }
    put(value, key) { need(arguments.length, 1, 'put'); return put(this, value, key, false); }
    add(value, key) { need(arguments.length, 1, 'add'); return put(this, value, key, true); }
    delete(query) {
      need(arguments.length, 1, 'delete');
      const s = state(this, 'store');
      live(s);
      mustActive(s.tx);
      writes(s.tx);
      const range = rangeOf(query, false);
      return request(s.tx, this, () => { deleteRange(s.st, range); return undefined; });
    }
    clear() {
      const s = state(this, 'store');
      live(s);
      mustActive(s.tx);
      writes(s.tx);
      return request(s.tx, this, () => { deleteRange(s.st, null); return undefined; });
    }
    get(query) {
      need(arguments.length, 1, 'get');
      const st = state(this, 'store').st;
      return reader(this, query, false, (r) => { const x = inRangeRecs(st.recs, r)[0]; return x ? clone(x.v) : undefined; });
    }
    getKey(query) {
      need(arguments.length, 1, 'getKey');
      const st = state(this, 'store').st;
      return reader(this, query, false, (r) => { const x = inRangeRecs(st.recs, r)[0]; return x ? fromKey(x.k) : undefined; });
    }
    getAll(query, count) { return getAll(this, 'values', query, count); }
    getAllKeys(query, count) { return getAll(this, 'keys', query, count); }
    getAllRecords(options) { return getAll(this, 'records', options); }
    count(query) {
      const st = state(this, 'store').st;
      return reader(this, query, true, (r) => inRangeRecs(st.recs, r).length);
    }
    openCursor(query, direction) { return openCursor(this, query, direction, false); }
    openKeyCursor(query, direction) { return openCursor(this, query, direction, true); }
    index(name) {
      need(arguments.length, 1, 'index');
      const s = state(this, 'store');
      live(s);
      if (s.tx.state === FINISHED) throw ex('InvalidStateError', 'The transaction has finished.');
      const idx = s.st.indexes.get(String(name));
      if (!idx || (s.tx.mode !== 'versionchange' && !s.indexNames.includes(idx.name))) throw ex('NotFoundError', 'No index named ' + name + '.');
      return indexHandle(s, idx);
    }
    createIndex(name, keyPath, options) {
      need(arguments.length, 2, 'createIndex');
      const s = state(this, 'store');
      upgrading(s);
      live(s);
      mustActive(s.tx);
      name = String(name);
      if (s.st.indexes.has(name)) throw ex('ConstraintError', 'An index named ' + name + ' exists already.');
      const path = keyPathOf(keyPath);
      const o = options || {};
      if (Array.isArray(path) && o.multiEntry) throw ex('InvalidAccessError', 'A multiEntry index cannot have an array key path.');
      const idx = newIndex(name, path, !!o.unique, !!o.multiEntry);
      idx.filling = true;
      const st = s.st, tx = s.tx;
      st.indexes.set(name, idx);
      (tx.createdIdx = tx.createdIdx || []).push([st, idx]);
      // Filled in turn with the requests before it; records that break a
      // unique index abort the transaction.
      tx.queue.push({ r: null, op: () => {
        idx.filling = false;
        idx.recs = [];
        for (const r of st.recs) {
          for (const k of indexKeys(idx, r.v)) {
            const i = lowerBound(idx.recs, k);
            if (idx.unique && i < idx.recs.length && cmp(idx.recs[i].k, k) === 0) throw ex('ConstraintError', 'Records break the unique index.');
            idx.recs.splice(lowerBound(idx.recs, k, r.k), 0, { k, p: r.k });
          }
        }
      } });
      pump(tx);
      return indexHandle(s, idx);
    }
    deleteIndex(name) {
      need(arguments.length, 1, 'deleteIndex');
      const s = state(this, 'store');
      upgrading(s);
      live(s);
      mustActive(s.tx);
      const idx = s.st.indexes.get(String(name));
      if (!idx) throw ex('NotFoundError', 'No index named ' + name + '.');
      s.st.indexes.delete(idx.name);
      idx.deleted = true;
    }
  }

  // --- Indexes ---
  function indexHandle(s, idx) {
    let h = s.indexes.get(idx);
    if (!h) {
      h = new IDBIndex(TOKEN);
      S.set(h, { kind: 'index', tx: s.tx, store: s, idx, name: idx.name, keyPath: pathOut(idx.keyPath), storeObj: storeHandle(s.tx, s.st) });
      s.indexes.set(idx, h);
    }
    return h;
  }
  // The store record of an index record.
  const recordOf = (st, r) => st.recs[lowerBound(st.recs, r.p)];
  class IDBIndex {
    constructor() { illegal(arguments[0]); }
    get name() { return state(this, 'index').name; }
    set name(n) {
      const s = state(this, 'index');
      n = String(n);
      upgrading(s);
      if (s.idx.deleted || s.store.st.deleted) throw ex('InvalidStateError', 'The index has been deleted.');
      mustActive(s.tx);
      if (n === s.idx.name) return;
      const map = s.store.st.indexes;
      if (map.has(n)) throw ex('ConstraintError', 'An index named ' + n + ' exists already.');
      map.delete(s.idx.name);
      s.idx.name = s.name = n;
      map.set(n, s.idx);
    }
    get objectStore() { return state(this, 'index').storeObj; }
    get keyPath() { return state(this, 'index').keyPath; }
    get multiEntry() { return state(this, 'index').idx.multi; }
    get unique() { return state(this, 'index').idx.unique; }
    get(query) {
      need(arguments.length, 1, 'get');
      const s = state(this, 'index');
      return reader(this, query, false, (r) => { const x = inRangeRecs(s.idx.recs, r)[0]; return x ? clone(recordOf(s.store.st, x).v) : undefined; });
    }
    getKey(query) {
      need(arguments.length, 1, 'getKey');
      const s = state(this, 'index');
      return reader(this, query, false, (r) => { const x = inRangeRecs(s.idx.recs, r)[0]; return x ? fromKey(x.p) : undefined; });
    }
    getAll(query, count) { return getAll(this, 'values', query, count); }
    getAllKeys(query, count) { return getAll(this, 'keys', query, count); }
    getAllRecords(options) { return getAll(this, 'records', options); }
    count(query) {
      const s = state(this, 'index');
      return reader(this, query, true, (r) => inRangeRecs(s.idx.recs, r).length);
    }
    openCursor(query, direction) { return openCursor(this, query, direction, false); }
    openKeyCursor(query, direction) { return openCursor(this, query, direction, true); }
  }

  // --- Key ranges ---
  class IDBKeyRange {
    constructor() { illegal(arguments[0]); }
    static only(v) { need(arguments.length, 1, 'only'); return newRange(mustKey(v), mustKey(v), false, false); }
    static lowerBound(v, open) { need(arguments.length, 1, 'lowerBound'); return newRange(mustKey(v), null, !!open, true); }
    static upperBound(v, open) { need(arguments.length, 1, 'upperBound'); return newRange(null, mustKey(v), true, !!open); }
    static bound(lo, hi, loOpen, hiOpen) {
      need(arguments.length, 2, 'bound');
      const [a, b] = [mustKey(lo), mustKey(hi)];
      const c = cmp(a, b);
      if (c > 0 || (c === 0 && (loOpen || hiOpen))) throw ex('DataError', 'The lower key is greater than the upper key.');
      return newRange(a, b, !!loOpen, !!hiOpen);
    }
    get lower() { const r = state(this, 'range'); return r.lo ? fromKey(r.lo) : undefined; }
    get upper() { const r = state(this, 'range'); return r.hi ? fromKey(r.hi) : undefined; }
    get lowerOpen() { return state(this, 'range').loOpen; }
    get upperOpen() { return state(this, 'range').hiOpen; }
    includes(v) { need(arguments.length, 1, 'includes'); return inRange(state(this, 'range'), mustKey(v)); }
  }
  function newRange(lo, hi, loOpen, hiOpen) {
    const r = new IDBKeyRange(TOKEN);
    S.set(r, { kind: 'range', lo, hi, loOpen, hiOpen });
    return r;
  }

  // --- Cursors ---
  function openCursor(h, query, direction, keyOnly) {
    const dir = dirOf(direction);
    const hs = state(h);
    let c;
    const r = reader(h, query, true, (range) => {
      c.range = range;
      return iterate(c, null, null, 1);
    });
    const cursor = new (keyOnly ? IDBCursor : IDBCursorWithValue)(TOKEN);
    c = { kind: 'cursor', obj: cursor, h, s: hs, tx: hs.tx, dir, keyOnly, req: r, range: null, pos: null, got: false, key: undefined, pk: undefined, value: undefined };
    S.set(cursor, c);
    return r;
  }
  // §5.x "iterate a cursor": move `count` records on (after `key` / `pk`).
  function iterate(c, key, pk, count) {
    const index = c.s.kind === 'index';
    const recs = index ? c.s.idx.recs : c.s.st.recs;
    const fwd = c.dir === 'next' || c.dir === 'nextunique';
    const unique = c.dir.endsWith('unique');
    let pos = c.pos;
    let found = null;
    while (count-- > 0) {
      found = null;
      if (fwd) {
        for (const r of recs) {
          if (!inRange(c.range, r.k)) continue;
          if (key && cmp(r.k, key) < 0) continue;
          if (key && pk && cmp(r.k, key) === 0 && cmp(r.p, pk) < 0) continue;
          if (pos) {
            const ck = cmp(r.k, pos.k);
            if (ck < 0 || (ck === 0 && (unique || !index || cmp(r.p, pos.p) <= 0))) continue;
          }
          found = r;
          break;
        }
      } else {
        for (let i = recs.length - 1; i >= 0; i--) {
          const r = recs[i];
          if (!inRange(c.range, r.k)) continue;
          if (key && cmp(r.k, key) > 0) continue;
          if (key && pk && cmp(r.k, key) === 0 && cmp(r.p, pk) > 0) continue;
          if (pos) {
            const ck = cmp(r.k, pos.k);
            if (ck > 0 || (ck === 0 && (unique || !index || cmp(r.p, pos.p) >= 0))) continue;
          }
          found = r;
          if (unique) {
            // The first record of that key.
            while (i > 0 && cmp(recs[i - 1].k, r.k) === 0 && inRange(c.range, recs[i - 1].k)) found = recs[--i];
          }
          break;
        }
      }
      if (!found) break;
      pos = found;
      key = pk = null;
    }
    if (!found) {
      Object.assign(c, { pos: null, got: false, key: undefined, pk: undefined, value: undefined });
      return null;
    }
    c.pos = found;
    c.key = fromKey(found.k);
    c.pk = fromKey(found.p);
    c.got = true;
    if (!c.keyOnly) c.value = clone(index ? recordOf(c.s.store.st, found).v : found.v);
    return c.obj;
  }
  function cursorStore(c) {
    return c.s.kind === 'index' ? c.s.store : c.s;
  }
  function sourceLive(c) {
    mustActive(c.tx);
    if (cursorStore(c).st.deleted || (c.s.kind === 'index' && c.s.idx.deleted)) throw ex('InvalidStateError', 'The source has been deleted.');
  }
  function ready(c) {
    sourceLive(c);
    if (!c.got) throw ex('InvalidStateError', 'The cursor is being iterated or has iterated past its end.');
  }
  function again(c, step) {
    ready(c);
    c.got = false;
    const s = state(c.req);
    s.done = false;
    request(c.tx, c.h, step, c.req);
  }
  class IDBCursor {
    constructor() { illegal(arguments[0]); }
    get source() { return state(this, 'cursor').h; }
    get direction() { return state(this, 'cursor').dir; }
    get key() { return state(this, 'cursor').key; }
    get primaryKey() { return state(this, 'cursor').pk; }
    get request() { return state(this, 'cursor').req; }
    advance(n) {
      const c = state(this, 'cursor');
      n = Number(n);
      if (!Number.isFinite(n) || n < 1 || n > 4294967295) throw new TypeError('The count must be at least 1.');
      again(c, () => iterate(c, null, null, Math.floor(n)));
    }
    continue(key) {
      const c = state(this, 'cursor');
      ready(c);
      let k = null;
      if (key !== undefined) {
        k = mustKey(key);
        const ck = cmp(k, c.pos.k);
        if (c.dir.startsWith('next') ? ck <= 0 : ck >= 0) throw ex('DataError', 'The key is not after the cursor\'s position.');
      }
      again(c, () => iterate(c, k, null, 1));
    }
    continuePrimaryKey(key, primaryKey) {
      need(arguments.length, 2, 'continuePrimaryKey');
      const c = state(this, 'cursor');
      sourceLive(c);
      if (c.s.kind !== 'index') throw ex('InvalidAccessError', 'The source is not an index.');
      if (c.dir.endsWith('unique')) throw ex('InvalidAccessError', 'The direction is unique.');
      ready(c);
      const [k, p] = [mustKey(key), mustKey(primaryKey)];
      const ck = cmp(k, c.pos.k);
      const fwd = c.dir === 'next';
      if (fwd ? ck < 0 || (ck === 0 && cmp(p, c.pos.p) <= 0) : ck > 0 || (ck === 0 && cmp(p, c.pos.p) >= 0)) {
        throw ex('DataError', 'The key is not after the cursor\'s position.');
      }
      again(c, () => iterate(c, k, p, 1));
    }
    update(value) {
      need(arguments.length, 1, 'update');
      const c = state(this, 'cursor');
      const s = cursorStore(c);
      mustActive(c.tx);
      writes(c.tx);
      live(s);
      if (!c.got || c.keyOnly) throw ex('InvalidStateError', 'The cursor has no value.');
      const v = cloneValue(c.tx, value);
      const pk = c.pos.p;
      if (s.st.keyPath !== null) {
        const k = keyAt(v, s.st.keyPath);
        if (!k || k === NONE || cmp(k, pk) !== 0) throw ex('DataError', 'The key of the value is not the cursor\'s primary key.');
      }
      return request(c.tx, this, () => fromKey(storeRecord(s.st, v, pk, false)));
    }
    delete() {
      const c = state(this, 'cursor');
      const s = cursorStore(c);
      mustActive(c.tx);
      writes(c.tx);
      live(s);
      if (!c.got || c.keyOnly) throw ex('InvalidStateError', 'The cursor has no value.');
      const pk = c.pos.p;
      return request(c.tx, this, () => { deleteRange(s.st, { lo: pk, hi: pk, loOpen: false, hiOpen: false }); return undefined; });
    }
  }
  class IDBCursorWithValue extends IDBCursor {
    constructor() { super(arguments[0]); }
    get value() { return state(this, 'cursor').value; }
  }

  // --- Connections ---
  class IDBDatabase extends EventTarget {
    constructor() { illegal(arguments[0]); super(); }
    get name() { return state(this, 'conn').model.name; }
    get version() { return state(this, 'conn').version; }
    get objectStoreNames() { return stringList(state(this, 'conn').model.stores.keys()); }
    createObjectStore(name, options) {
      const conn = state(this, 'conn');
      const tx = conn.upgrade;
      if (!tx) throw ex('InvalidStateError', 'Not in a version change transaction.');
      mustActive(tx);
      name = String(name);
      const o = options || {};
      const path = keyPathOf(o.keyPath);
      if (conn.model.stores.has(name)) throw ex('ConstraintError', 'An object store named ' + name + ' exists already.');
      if (o.autoIncrement && (path === '' || Array.isArray(path))) throw ex('InvalidAccessError', 'An autoIncrement store cannot have an empty or array key path.');
      const st = newStore(name, path, !!o.autoIncrement);
      conn.model.stores.set(name, st);
      (tx.created = tx.created || []).push(st);
      return storeHandle(tx, st);
    }
    deleteObjectStore(name) {
      const conn = state(this, 'conn');
      const tx = conn.upgrade;
      if (!tx) throw ex('InvalidStateError', 'Not in a version change transaction.');
      mustActive(tx);
      const st = conn.model.stores.get(String(name));
      if (!st) throw ex('NotFoundError', 'No object store named ' + name + '.');
      conn.model.stores.delete(st.name);
      st.deleted = true;
      for (const i of st.indexes.values()) i.deleted = true;
      st.indexes = new Map();
    }
    transaction(names, mode, options) {
      const conn = state(this, 'conn');
      if (conn.upgrade) throw ex('InvalidStateError', 'A version change transaction is running.');
      if (conn.closing) throw ex('InvalidStateError', 'The connection is closing.');
      const list = typeof names === 'string' || !names || typeof names[Symbol.iterator] !== 'function' ? [String(names)] : Array.from(names, String);
      const scope = Array.from(new Set(list)).sort((a, b) => order(a, b));
      for (const n of scope) if (!conn.model.stores.has(n)) throw ex('NotFoundError', 'No object store named ' + n + '.');
      if (!scope.length) throw ex('InvalidAccessError', 'The scope is empty.');
      const m = mode === undefined ? 'readonly' : String(mode);
      if (m !== 'readonly' && m !== 'readwrite') throw new TypeError('The mode is not readonly or readwrite.');
      const d = options === undefined || options === null || options.durability === undefined ? 'default' : String(options.durability);
      if (!['default', 'strict', 'relaxed'].includes(d)) throw new TypeError('The durability is not default, strict or relaxed.');
      return newTx(conn, scope, m, d).obj;
    }
    close() {
      const conn = state(this, 'conn');
      conn.closing = true;
      closed(conn);
    }
  }
  handlers(IDBDatabase.prototype, ['abort', 'close', 'error', 'versionchange']);
  // A closing connection is closed once its transactions are done; what waits
  // for the others to close may go on.
  function closed(conn) {
    if (!conn.closing || conn.txs.size) return;
    const m = conn.model;
    if (!m.conns.delete(conn)) return;
    const w = m.waiting;
    if (w && ![...m.conns].some((c) => c !== w.conn && !c.closing)) {
      m.waiting = null;
      later(w.go);
    }
  }

  // --- The factory: opens and deletes run one after another per name ---
  function enqueue(m, step) {
    m.queue.push(step);
    if (!m.busy) next(m);
  }
  function next(m) {
    const step = m.queue.shift();
    m.busy = !!step;
    if (step) step(() => next(m));
  }
  // Tell the other connections a version change comes, and go on once they closed.
  function others(m, conn, r, oldVersion, newVersion, go) {
    const open = [...m.conns].filter((c) => c !== conn && !c.closing);
    for (const c of open) if (!c.closing) fire(c.obj, 'versionchange', { bubbles: false, cancelable: false }, { oldVersion, newVersion });
    const stillOpen = () => [...m.conns].some((c) => c !== conn && !c.closing);
    if (!stillOpen()) return go();
    const w = (m.waiting = { conn, go });
    // blocked once the microtasks of the versionchange listeners ran: what
    // they closed is closed by then (a timer they set has not run).
    native.afterMicrotasks(() => {
      if (m.waiting === w && stillOpen()) fire(r, 'blocked', { bubbles: false, cancelable: false }, { oldVersion, newVersion });
    });
  }
  function settleRequest(r, result, error) {
    Object.assign(state(r), { done: true, result, error: error || null });
  }
  function runOpen(r, name, version, done) {
    const m = model(name);
    const v = version === undefined ? m.version || 1 : version;
    if (v < m.version) {
      settleRequest(r, undefined, ex('VersionError', 'The requested version is less than the existing version.'));
      fire(r, 'error', { bubbles: true, cancelable: true });
      return done();
    }
    const obj = new IDBDatabase(TOKEN);
    const conn = { kind: 'conn', obj, model: m, version: m.version, txs: new Set(), closing: false, upgrade: null };
    S.set(obj, conn);
    m.conns.add(conn);
    if (v === m.version) {
      settleRequest(r, obj);
      fire(r, 'success', { bubbles: false, cancelable: false });
      return done();
    }
    const old = m.version;
    others(m, conn, r, old, v, () => {
      if (conn.closing) {
        m.conns.delete(conn);
        settleRequest(r, undefined, ex('AbortError', 'The connection was closed.'));
        fire(r, 'error', { bubbles: true, cancelable: true });
        return done();
      }
      const tx = newTx(conn, [], 'versionchange', 'default');
      conn.upgrade = tx;
      m.version = v;
      conn.version = v;
      tx.started = !blocked(tx);
      if (tx.started) snapshot(tx);
      tx.undo = tx.undo || { version: old, names: new Map(m.stores), stores: [] };
      tx.undo.version = old;
      state(r).tx = tx;
      settleRequest(r, obj);
      tx.done = (ok) => {
        state(r).tx = null;
        conn.upgrade = null;
        if (ok && !conn.closing) {
          fire(r, 'success', { bubbles: false, cancelable: false });
        } else {
          if (old === 0) {
            DBS.delete(name);
            native.remove(origin, name);
          }
          conn.closing = true;
          closed(conn);
          settleRequest(r, undefined, ex('AbortError', 'The version change transaction was aborted.'));
          fire(r, 'error', { bubbles: true, cancelable: true });
        }
        done();
      };
      const ev = fire(r, 'upgradeneeded', { bubbles: false, cancelable: false }, { oldVersion: old, newVersion: v });
      afterEvent(tx, ev, null);
    });
  }
  function runDelete(r, name, done) {
    const m = model(name);
    const old = m.version;
    others(m, null, r, old, null, () => {
      DBS.delete(name);
      native.remove(origin, name);
      settleRequest(r, undefined);
      fire(r, 'success', { bubbles: false, cancelable: false }, { oldVersion: old, newVersion: null });
      done();
    });
  }
  const versionOf = (v) => {
    const n = Number(v);
    if (!Number.isFinite(n) || Math.trunc(n) < 1 || Math.trunc(n) > Number.MAX_SAFE_INTEGER) throw new TypeError('The version is not a positive integer.');
    return Math.trunc(n);
  };
  const ownOrigin = () => {
    // A frame's document: its origin as `frames.js` found it ("null" sandboxed).
    const framed = g[Symbol.for('sf.origin')];
    origin = framed === 'null' && location.protocol !== 'file:' ? null : native.origin();
    if (origin === null && framed && framed !== 'null') origin = framed;
    if (origin === null) throw ex('SecurityError', 'IndexedDB is not available in this document.');
  };
  class IDBFactory {
    constructor() { illegal(arguments[0]); }
    open(name, version) {
      state(this, 'factory');
      if (arguments.length < 1) throw new TypeError("Failed to execute 'open' on 'IDBFactory': 1 argument required.");
      name = String(name);
      const v = version === undefined ? undefined : versionOf(version);
      ownOrigin();
      const r = newRequest(null, null, IDBOpenDBRequest);
      later(() => enqueue(model(name), (done) => runOpen(r, name, v, done)));
      return r;
    }
    deleteDatabase(name) {
      state(this, 'factory');
      if (arguments.length < 1) throw new TypeError("Failed to execute 'deleteDatabase' on 'IDBFactory': 1 argument required.");
      name = String(name);
      ownOrigin();
      const r = newRequest(null, null, IDBOpenDBRequest);
      later(() => enqueue(model(name), (done) => runDelete(r, name, done)));
      return r;
    }
    databases() {
      try { state(this, 'factory'); ownOrigin(); } catch (e) { return Promise.reject(e); }
      const names = new Set(native.names(origin));
      for (const n of DBS.keys()) names.add(n);
      return Promise.resolve(Array.from(names, (n) => ({ name: n, version: model(n).saved })).filter((d) => d.version > 0));
    }
    cmp(a, b) {
      state(this, 'factory');
      if (arguments.length < 2) throw new TypeError("Failed to execute 'cmp' on 'IDBFactory': 2 arguments required.");
      return cmp(mustKey(a), mustKey(b));
    }
  }
  const factory = new IDBFactory(TOKEN);
  S.set(factory, { kind: 'factory' });

  const classes = { IDBFactory, IDBDatabase, IDBTransaction, IDBObjectStore, IDBIndex, IDBCursor, IDBCursorWithValue, IDBKeyRange, IDBRecord, IDBRequest, IDBOpenDBRequest, IDBVersionChangeEvent, DOMStringList };
  // The `length` of what has optional arguments (WebIDL counts the required).
  const LENGTHS = {
    IDBFactory: { open: 1 }, IDBDatabase: { transaction: 1, createObjectStore: 1 },
    IDBObjectStore: { put: 1, add: 1, getAll: 0, getAllKeys: 0, getAllRecords: 0, count: 0, openCursor: 0, openKeyCursor: 0, createIndex: 2 },
    IDBIndex: { getAll: 0, getAllKeys: 0, getAllRecords: 0, count: 0, openCursor: 0, openKeyCursor: 0 },
    IDBKeyRange: { lowerBound: 1, upperBound: 1, bound: 2 }, IDBCursor: { continue: 0 },
  };
  def(IDBVersionChangeEvent, 'length', { value: 1, configurable: true });
  for (const [name, C] of Object.entries(classes)) {
    if (name === 'DOMStringList' && g.DOMStringList) continue;
    for (const [k, n] of Object.entries(LENGTHS[name] || {})) def(C.prototype[k] ? C.prototype[k] : C[k], 'length', { value: n, configurable: true });
    // WebIDL members are enumerable (class members are not).
    for (const o of [C, C.prototype]) {
      for (const k of Object.getOwnPropertyNames(o)) {
        if (k === 'constructor' || (o === C && (k === 'prototype' || k === 'length' || k === 'name'))) continue;
        def(o, k, Object.assign(Object.getOwnPropertyDescriptor(o, k), { enumerable: true }));
      }
    }
    def(C.prototype, Symbol.toStringTag, { value: name, configurable: true });
    def(g, name, { value: C, writable: true, configurable: true });
  }
  def(g, 'indexedDB', { get() { return factory; }, enumerable: true, configurable: true });
});
