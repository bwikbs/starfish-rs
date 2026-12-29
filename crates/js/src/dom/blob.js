// E98-M4: `File`, `FileList`, `FileReader` and `<input type=file>.files`
// over the native `Blob` class (`blob.rs`). Evaluated once per script context
// by `blob::install` after the interface objects exist; `native` holds
// `read(blob, kind, label)` (a reader's result) and `queue(fn)` (a task).
(function (native) {
  'use strict';
  const g = globalThis;
  const defineProperty = Object.defineProperty;
  const { Blob, EventTarget, ProgressEvent, DOMException } = g;
  const dispatch = EventTarget.prototype.dispatchEvent;
  const sizeOf = Object.getOwnPropertyDescriptor(Blob.prototype, 'size').get;
  const expose = (name, v) => defineProperty(g, name, { value: v, writable: true, configurable: true });
  const tag = (C, name) => defineProperty(C.prototype, Symbol.toStringTag, { value: name, configurable: true });
  const getters = (C, obj) => {
    for (const k of Object.keys(obj)) {
      defineProperty(C.prototype, k, { get: obj[k], enumerable: true, configurable: true });
    }
  };
  const state = (map) => (o) => {
    const s = map.get(o);
    if (!s) throw new TypeError('Illegal invocation');
    return s;
  };
  tag(Blob, 'Blob');

  // --- File (File API §4): a native Blob with File.prototype ---
  const files = new WeakMap();
  const file = state(files);
  class File extends Blob {
    constructor(fileBits, fileName, options) {
      if (arguments.length < 2) {
        throw new TypeError(`Failed to construct 'File': 2 arguments required, but only ${arguments.length} present.`);
      }
      if (fileBits === undefined) throw new TypeError("Failed to construct 'File': The provided value cannot be converted to a sequence.");
      super(fileBits, options);
      const name = `${fileName}`;
      const lm = options == null ? undefined : options.lastModified;
      const n = lm === undefined ? Date.now() : Number(lm);
      files.set(this, { name, lastModified: Number.isFinite(n) ? Math.trunc(n) : 0 });
    }
  }
  defineProperty(File, 'length', { value: 2, configurable: true });
  getters(File, {
    name() { return file(this).name; },
    lastModified() { return file(this).lastModified; },
    webkitRelativePath() { file(this); return ''; },
  });
  tag(File, 'File');
  expose('File', File);

  // --- FileList (§5): that of an `<input>` is empty (no file picker); `clipboard.js` puts
  // the files of a `DataTransfer` in `__sf_list` ---
  function FileList() { throw new TypeError('Illegal constructor'); }
  defineProperty(FileList.prototype, 'item', {
    value: function item(index) { return (this.__sf_list || [])[index >>> 0] || null; }, writable: true, enumerable: true, configurable: true,
  });
  getters(FileList, { length() { return (this.__sf_list || []).length; } });
  defineProperty(FileList.prototype, Symbol.iterator, { value: Array.prototype[Symbol.iterator], writable: true, configurable: true });
  tag(FileList, 'FileList');
  expose('FileList', FileList);
  const lists = new WeakMap();
  const input = g.HTMLInputElement && g.HTMLInputElement.prototype;
  if (input) {
    defineProperty(input, 'files', {
      get() {
        if (String(this.getAttribute('type')).toLowerCase() !== 'file') return null;
        let l = lists.get(this);
        if (!l) lists.set(this, (l = Object.create(FileList.prototype)));
        return l;
      },
      set(v) {},
      enumerable: true,
      configurable: true,
    });
  }

  // --- FileReader (§6) ---
  const EMPTY = 0, LOADING = 1, DONE = 2;
  const readers = new WeakMap();
  const reader = state(readers);
  const fire = (r, type, total) => {
    dispatch.call(r, new ProgressEvent(type, { lengthComputable: true, loaded: total, total }));
  };
  // The read operation (§6.2): every step is its own task and is dropped once
  // `abort()` or a later read bumped `gen`. `loadend` gets its own task after
  // `load`, so promise reactions to `load` run before it as in browsers
  // (which run microtasks after each listener).
  function read(r, args, kind) {
    const s = reader(r);
    if (args.length < 1) throw new TypeError(`Failed to execute 'read' on 'FileReader': 1 argument required, but only 0 present.`);
    const blob = args[0];
    const total = sizeOf.call(blob);
    const label = args[1] === undefined ? '' : `${args[1]}`;
    if (s.state === LOADING) {
      throw new DOMException('The object is already busy reading Blobs.', 'InvalidStateError');
    }
    s.state = LOADING;
    s.result = null;
    s.error = null;
    const gen = ++s.gen;
    const result = native.read(blob, kind, label);
    const step = (f) => native.queue(() => { if (s.gen === gen) f(); });
    step(() => {
      fire(r, 'loadstart', 0);
      step(() => {
        if (total) fire(r, 'progress', total);
        step(() => {
          s.state = DONE;
          s.result = result;
          fire(r, 'load', total);
          step(() => fire(r, 'loadend', total));
        });
      });
    });
  }
  class FileReader extends EventTarget {
    constructor() {
      super();
      readers.set(this, { state: EMPTY, result: null, error: null, gen: 0, on: {} });
    }
  }
  const methods = {
    readAsArrayBuffer(blob) { read(this, arguments, 'buffer'); },
    readAsBinaryString(blob) { read(this, arguments, 'binary'); },
    readAsText(blob) { read(this, arguments, 'text'); },
    readAsDataURL(blob) { read(this, arguments, 'dataurl'); },
    abort() {
      const s = reader(this);
      if (s.state !== LOADING) {
        s.result = null;
        return;
      }
      s.state = DONE;
      s.result = null;
      s.gen++;
      fire(this, 'abort', 0);
      if (s.state !== LOADING) fire(this, 'loadend', 0);
    },
  };
  for (const k of Object.keys(methods)) {
    defineProperty(FileReader.prototype, k, { value: methods[k], writable: true, enumerable: true, configurable: true });
  }
  getters(FileReader, {
    readyState() { return reader(this).state; },
    result() { return reader(this).result; },
    error() { return reader(this).error; },
  });
  for (const t of ['loadstart', 'progress', 'load', 'abort', 'error', 'loadend']) {
    defineProperty(FileReader.prototype, 'on' + t, {
      get() { return reader(this).on[t] ?? null; },
      set(v) { reader(this).on[t] = typeof v === 'function' || (typeof v === 'object' && v) ? v : null; },
      enumerable: true,
      configurable: true,
    });
  }
  for (const [k, v] of [['EMPTY', EMPTY], ['LOADING', LOADING], ['DONE', DONE]]) {
    for (const t of [FileReader, FileReader.prototype]) defineProperty(t, k, { value: v, enumerable: true });
  }
  tag(FileReader, 'FileReader');
  expose('FileReader', FileReader);
})
