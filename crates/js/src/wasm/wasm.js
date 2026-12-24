// E165: the classes of the WebAssembly JavaScript and web interfaces over the natives of
// `mod.rs`. What an object is, is in the store of `private.js`: `{ is, handle }`.
(function (native) {
  'use strict';
  const g = globalThis;
  const { create, defineProperty, freeze } = Object;
  const { Promise, Response, String } = g;
  const { construct, apply } = Reflect;
  const { isView } = ArrayBuffer;
  const { asUintN } = BigInt;
  const bufferLength = Object.getOwnPropertyDescriptor(ArrayBuffer.prototype, 'byteLength').get;
  const then = Promise.prototype.then;
  const hold = native.private;

  const isObject = (v) => (typeof v === 'object' && v !== null) || typeof v === 'function';
  function handleOf(object, is) {
    const s = hold.get(object);
    if (!s || s.is !== is) throw new TypeError(`The object is not a WebAssembly.${is}`);
    return s.handle;
  }
  const keep = (object, is, handle) => { hold.set(object, { is, handle }); return object; };
  // The object for a handle: one, whichever module exports it.
  function objectFor(C, is, handle) {
    const s = hold.get(handle);
    if (s) return s.object;
    const object = keep(create(C.prototype), is, handle);
    hold.set(handle, { object });
    return object;
  }

  // An AddressValue: [EnforceRange] unsigned long, or a BigInt where addresses are `wide`.
  function amount(v, what, wide) {
    if (wide) {
      const n = asUintN(128, v); // -1 is out of the range here as well
      if (n >= 1n << 64n) throw new TypeError(`${what} must be an integer of 64 bits`);
      return Number(n);
    }
    const n = +v;
    const whole = Math.trunc(n);
    if (!(whole >= 0 && whole <= 0xffffffff)) throw new TypeError(`${what} must be an integer of 32 bits`);
    return whole + 0;
  }
  function dictionary(v, what) {
    if (!isObject(v)) throw new TypeError(`${what} must be an object`);
    return v;
  }
  function required(v, what) {
    if (v === undefined) throw new TypeError(`${what} is required`);
    return v;
  }
  function isWide(descriptor) {
    const { address } = descriptor;
    const type = address === undefined ? 'i32' : `${address}`;
    if (type !== 'i32' && type !== 'i64') throw new TypeError("Property 'address' must be 'i32' or 'i64'");
    return type === 'i64';
  }
  function limits(descriptor, wide) {
    const initial = amount(required(descriptor.initial, "Property 'initial'"), "Property 'initial'", wide);
    const max = descriptor.maximum;
    return [initial, max === undefined ? undefined : amount(max, "Property 'maximum'", wide)];
  }
  const size = (n, handle) => (native.wide(handle) ? BigInt(n) : n);
  const needs = (args, n) => {
    if (args.length < n) throw new TypeError(`${n} argument${n > 1 ? 's' : ''} required, but only ${args.length} present.`);
  };
  function source(bytes) {
    if (!isView(bytes)) {
      try { apply(bufferLength, bytes, []); } catch {
        throw new TypeError('The first argument must be an ArrayBuffer or a view of one');
      }
    }
    return bytes;
  }

  function instance(object, module, imports) {
    if (imports !== undefined) dictionary(imports, 'The import object');
    const values = [];
    for (const [from, name, kind] of native.imports(module)) {
      if (imports === undefined) throw new TypeError('The import object is missing');
      const part = imports[from];
      if (!isObject(part)) throw new TypeError(`Import "${from}": module is not an object or function`);
      const value = part[name];
      const s = kind === 'function' ? undefined : hold.get(value);
      values.push(s && s.is.toLowerCase() === kind ? s.handle : value);
    }
    const exports = create(null);
    for (const [name, kind, value] of native.instantiate(module, values)) {
      exports[name] = kind === 'function' ? value
        : kind === 'memory' ? objectFor(Memory, 'Memory', value)
          : kind === 'table' ? objectFor(Table, 'Table', value) : objectFor(Global, 'Global', value);
    }
    return keep(object, 'Instance', freeze(exports));
  }

  class Module {
    constructor(bytes) {
      needs(arguments, 1);
      keep(this, 'Module', native.compile(source(bytes)));
    }
    static exports(moduleObject) {
      return native.exports(handleOf(moduleObject, 'Module')).map(([name, kind]) => ({ name, kind }));
    }
    static imports(moduleObject) {
      return native.imports(handleOf(moduleObject, 'Module')).map(([module, name, kind]) => ({ module, name, kind }));
    }
    static customSections(moduleObject, sectionName) {
      needs(arguments, 2);
      return native.sections(handleOf(moduleObject, 'Module'), `${sectionName}`);
    }
  }
  class Instance {
    constructor(module, importObject = undefined) {
      instance(this, handleOf(module, 'Module'), importObject);
    }
    get exports() { return handleOf(this, 'Instance'); }
  }
  class Memory {
    constructor(descriptor) {
      const wide = isWide(dictionary(descriptor, 'The descriptor'));
      const [initial, maximum] = limits(descriptor, wide);
      // shortcut: a shared memory needs threads, which `wasmi` has not.
      if (descriptor.shared) throw new TypeError('Shared memories are not supported');
      const handle = native.memory(wide, initial, maximum);
      hold.set(handle, { object: keep(this, 'Memory', handle) });
    }
    grow(delta) {
      const memory = handleOf(this, 'Memory');
      needs(arguments, 1);
      return size(native.grow(memory, amount(delta, 'The number of pages', native.wide(memory))), memory);
    }
    get buffer() { return native.buffer(handleOf(this, 'Memory')); }
  }
  class Table {
    constructor(descriptor, value = undefined) {
      const wide = isWide(dictionary(descriptor, 'The descriptor'));
      const element = `${required(descriptor.element, "Property 'element'")}`;
      if (element !== 'anyfunc' && element !== 'externref') {
        throw new TypeError("Property 'element' must be a WebAssembly reference type");
      }
      const [initial, maximum] = limits(descriptor, wide);
      const args = [element === 'anyfunc', wide, initial, maximum];
      if (value !== undefined) args.push(value);
      const handle = native.table(...args);
      hold.set(handle, { object: keep(this, 'Table', handle) });
    }
    grow(delta, value = undefined) {
      const table = handleOf(this, 'Table');
      needs(arguments, 1);
      const by = amount(delta, 'The number of elements', native.wide(table));
      return size(arguments.length > 1 ? native.growTable(table, by, value) : native.growTable(table, by), table);
    }
    get(index) {
      const table = handleOf(this, 'Table');
      needs(arguments, 1);
      return native.get(table, amount(index, 'The index', native.wide(table)));
    }
    set(index, value = undefined) {
      const table = handleOf(this, 'Table');
      needs(arguments, 1);
      const at = amount(index, 'The index', native.wide(table));
      if (arguments.length > 1) native.set(table, at, value); else native.set(table, at);
    }
    get length() {
      const table = handleOf(this, 'Table');
      return size(native.length(table), table);
    }
  }
  class Global {
    constructor(descriptor, v = undefined) {
      dictionary(descriptor, 'The descriptor');
      const mutable = !!descriptor.mutable;
      const type = `${required(descriptor.value, "Property 'value'")}`;
      const handle = native.global(type, mutable, v);
      hold.set(handle, { object: keep(this, 'Global', handle) });
    }
    valueOf() { return native.value(handleOf(this, 'Global')); }
    get value() { return native.value(handleOf(this, 'Global')); }
    set value(v) {
      const global = handleOf(this, 'Global');
      if (!native.mutable(global)) throw new TypeError("Can't set the value of an immutable global.");
      native.setValue(global, v);
    }
  }

  // As the error classes of the language: they may be called without `new`.
  function errorClass(name) {
    const C = {
      [name]: function (message) {
        return construct(Error, arguments, new.target || C);
      },
    }[name];
    Object.setPrototypeOf(C, Error);
    const proto = create(Error.prototype);
    for (const [k, value] of [['constructor', C], ['name', name], ['message', '']]) {
      defineProperty(proto, k, { value, writable: true, enumerable: false, configurable: true });
    }
    defineProperty(C, 'prototype', { value: proto, writable: false, enumerable: false, configurable: false });
    return C;
  }
  const CompileError = errorClass('CompileError');
  const LinkError = errorClass('LinkError');
  const RuntimeError = errorClass('RuntimeError');

  const attempt = (f) => new Promise((done) => done(f()));
  const after = (promise, f) => apply(then, promise, [f]);
  const newModule = (handle) => keep(create(Module.prototype), 'Module', handle);
  const newInstance = (module, imports) => instance(create(Instance.prototype), module, imports);
  function checkImports(imports) {
    if (imports !== undefined) dictionary(imports, 'The import object');
  }
  const both = (module, imports) => ({ module, instance: newInstance(handleOf(module, 'Module'), imports) });

  // The module in a response (WebAssembly Web API, §"Streaming modules").
  const part = (name) => Object.getOwnPropertyDescriptor(Response.prototype, name).get;
  const [type, ok, headers] = ['type', 'ok', 'headers'].map(part);
  const { arrayBuffer } = Response.prototype;
  const header = Headers.prototype.get;
  function streamed(source) {
    return after(attempt(() => source), (response) => {
      let mime;
      try { mime = apply(header, apply(headers, response, []), ['content-type']); } catch {
        throw new TypeError('The argument must be a Response or a promise of one');
      }
      if (!/^[\t\n\r ]*application\/wasm[\t\n\r ]*$/i.test(mime || '')) {
        throw new TypeError(`Incorrect response MIME type. Expected 'application/wasm'.`);
      }
      if (!['basic', 'cors', 'default'].includes(apply(type, response, []))) {
        throw new TypeError('The response must be of the origin of the page, or CORS');
      }
      if (!apply(ok, response, [])) throw new TypeError('HTTP status code is not ok');
      return after(apply(arrayBuffer, response, []), (bytes) => newModule(native.compile(bytes)));
    });
  }

  const functions = {
    validate(bytes) { return native.validate(source(bytes)); },
    compile(bytes) { return attempt(() => newModule(native.compile(source(bytes)))); },
    instantiate(bytes, importObject = undefined) {
      return attempt(() => {
        const s = hold.get(bytes);
        checkImports(importObject);
        if (s && s.is === 'Module') return newInstance(s.handle, importObject);
        const module = newModule(native.compile(source(bytes)));
        // Its imports are read once it is compiled, not in this call.
        return after(attempt(() => module), (m) => both(m, importObject));
      });
    },
    compileStreaming(source) { return streamed(source); },
    instantiateStreaming(source, importObject = undefined) {
      return attempt(() => {
        checkImports(importObject);
        return after(streamed(source), (m) => both(m, importObject));
      });
    },
  };

  const tag = (o, value) => defineProperty(o, Symbol.toStringTag, { value, configurable: true });
  const WebAssembly = {};
  tag(WebAssembly, 'WebAssembly');
  for (const name of Object.keys(functions)) {
    defineProperty(WebAssembly, name, { value: functions[name], writable: true, enumerable: true, configurable: true });
  }
  const classes = { Module, Instance, Memory, Table, Global, CompileError, LinkError, RuntimeError };
  for (const [name, C] of Object.entries(classes)) {
    defineProperty(WebAssembly, name, { value: C, writable: true, enumerable: false, configurable: true });
    if (name.endsWith('Error')) continue;
    tag(C.prototype, `WebAssembly.${name}`);
    for (const o of [C, C.prototype]) {
      for (const k of Object.getOwnPropertyNames(o)) {
        if (!['constructor', 'prototype', 'name', 'length'].includes(k) || (o === C.prototype && k === 'length')) {
          defineProperty(o, k, { enumerable: true });
        }
      }
    }
  }
  defineProperty(g, 'WebAssembly', { value: WebAssembly, writable: true, enumerable: false, configurable: true });

  return {
    CompileError: (m) => new CompileError(m),
    LinkError: (m) => new LinkError(m),
    RuntimeError: (m) => new RuntimeError(m),
    list: (v) => {
      if (!isObject(v)) throw new TypeError('multi-return value must be iterable');
      return [...v];
    },
    newModule,
    kept: (v) => { const s = hold.get(v); return s && s.is ? s.handle : undefined; },
  };
})
