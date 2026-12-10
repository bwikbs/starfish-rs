// E101-M3: the text-control selection API (HTML §4.10.20), `DataTransfer`
// (text formats only), `navigator.clipboard` (`readText` / `writeText`) and
// the host's `copy` / `cut` / `paste` dispatch, over the natives of
// `clipboard.rs`: `sel(el)` (`[start, end, direction]` or null when none
// was set), `setSel(el, start, end, direction)`, `read()` / `write(text)`
// (the host clipboard). Returns the function the host fires clipboard
// events with.
(function (native) {
  'use strict';
  const g = globalThis;
  const defineProperty = Object.defineProperty;
  const dispatch = g.EventTarget.prototype.dispatchEvent;
  const setTimeout = g.setTimeout;

  // --- selectionStart / selectionEnd / selectionDirection / select() … ---

  // Input types the selection API does not apply to; an unknown type is text.
  const NO_SELECTION = new Set(['hidden', 'email', 'number', 'date', 'month', 'week', 'time',
    'datetime-local', 'range', 'color', 'checkbox', 'radio', 'file', 'submit', 'image', 'reset',
    'button']);
  const applies = (el) => el.localName === 'textarea'
    || !NO_SELECTION.has((el.getAttribute('type') || '').toLowerCase());
  const check = (el) => {
    if (!applies(el)) throw new DOMException('The input element\'s type does not support selection.', 'InvalidStateError');
  };

  // The `value` accessor the element inherits (also used to write the value
  // without moving the selection).
  const inherited = (proto) => {
    for (let p = proto; p; p = Object.getPrototypeOf(p)) {
      const d = Object.getOwnPropertyDescriptor(p, 'value');
      if (d) return d;
    }
  };

  // The `select` events to fire: one task for all that were queued in a
  // turn (each a timer would use up the page's timer budget).
  let selected = [];
  const queueSelect = (el) => {
    if (!selected.length) {
      setTimeout(() => {
        const all = selected;
        selected = [];
        for (const el of all) {
          const ev = new g.Event('select', { bubbles: true });
          ev.__sf_trusted = true;
          dispatch.call(el, ev);
        }
      }, 0);
    }
    selected.push(el);
  };

  const install = (C) => {
    const value = inherited(C.prototype);
    const len = (el) => value.get.call(el).length;
    const get = (el) => {
      const s = native.sel(el);
      const n = len(el);
      return s ? [Math.min(s[0], n), Math.min(s[1], n), s[2]] : [0, 0, 'none'];
    };
    // HTML "set the selection range"; a change queues a `select` event.
    const set = (el, start, end, dir) => {
      const n = len(el);
      end = Math.min(end, n);
      start = Math.min(start, end);
      dir = dir === 'forward' || dir === 'backward' ? dir : 'none';
      const old = get(el);
      native.setSel(el, start, end, dir);
      if (old[0] !== start || old[1] !== end || old[2] !== dir) queueSelect(el);
    };
    const accessor = (name, getter, setter) => defineProperty(C.prototype, name, {
      get() { return applies(this) ? getter(get(this)) : null; },
      set(v) { check(this); setter(this, v, get(this)); },
      enumerable: true,
      configurable: true,
    });
    accessor('selectionStart', (s) => s[0], (el, v, s) => set(el, v >>> 0, Math.max(s[1], v >>> 0), s[2]));
    accessor('selectionEnd', (s) => s[1], (el, v, s) => set(el, s[0], v >>> 0, s[2]));
    accessor('selectionDirection', (s) => s[2], (el, v, s) => set(el, s[0], s[1], String(v)));
    // Setting a different value puts the caret at its end.
    defineProperty(C.prototype, 'value', {
      get() { return value.get.call(this); },
      set(v) {
        const old = value.get.call(this);
        value.set.call(this, v);
        const now = value.get.call(this);
        if (now !== old && typeof now === 'string') native.setSel(this, now.length, now.length, 'none');
      },
      enumerable: true,
      configurable: true,
    });
    const methods = {
      select() {
        if (applies(this)) set(this, 0, Infinity, 'none');
      },
      setSelectionRange(start, end, direction) {
        if (arguments.length < 2) throw new TypeError("Failed to execute 'setSelectionRange': 2 arguments required");
        check(this);
        set(this, start >>> 0, end >>> 0, direction === undefined ? 'none' : String(direction));
      },
      setRangeText(replacement, start, end, mode) {
        const args = arguments.length;
        if (args < 1 || args === 2) throw new TypeError("Failed to execute 'setRangeText': 1 or 3 arguments required");
        check(this);
        replacement = String(replacement);
        mode = mode === undefined ? 'preserve' : String(mode);
        if (!['select', 'start', 'end', 'preserve'].includes(mode)) {
          throw new TypeError("Failed to execute 'setRangeText': invalid selection mode");
        }
        let [selStart, selEnd] = get(this);
        if (args === 1) {
          [start, end] = [selStart, selEnd];
        } else {
          [start, end] = [start >>> 0, end >>> 0];
          if (start > end) throw new DOMException('The start is past the end.', 'IndexSizeError');
        }
        const text = value.get.call(this);
        end = Math.min(end, text.length);
        start = Math.min(start, end);
        value.set.call(this, text.slice(0, start) + replacement + text.slice(end));
        const newEnd = start + replacement.length;
        if (mode === 'select') {
          [selStart, selEnd] = [start, newEnd];
        } else if (mode === 'start') {
          selStart = selEnd = start;
        } else if (mode === 'end') {
          selStart = selEnd = newEnd;
        } else {
          const delta = replacement.length - (end - start);
          if (selStart > end) selStart += delta;
          else if (selStart > start) selStart = start;
          if (selEnd > end) selEnd += delta;
          else if (selEnd > start) selEnd = newEnd;
        }
        set(this, selStart, selEnd, 'none');
      },
    };
    for (const k of Object.keys(methods)) {
      defineProperty(C.prototype, k, { value: methods[k], writable: true, enumerable: true, configurable: true });
    }
  };
  install(g.HTMLInputElement);
  install(g.HTMLTextAreaElement);

  // --- DataTransfer ---
  // shortcut: string formats only — `items` / `files` are absent and
  // `setDragImage` does nothing; add them with drag and drop / file paste.

  const DATA = new WeakMap();
  const data = (o) => {
    const d = DATA.get(o);
    if (!d) throw new TypeError('Illegal invocation');
    return d;
  };
  const format = (f) => {
    f = String(f).toLowerCase();
    return f === 'text' ? 'text/plain' : f === 'url' ? 'text/uri-list' : f;
  };
  class DataTransfer {
    constructor() {
      DATA.set(this, new Map());
      this.dropEffect = 'none';
      this.effectAllowed = 'none';
    }
    get types() { return Object.freeze([...data(this).keys()]); }
    getData(f) {
      if (arguments.length < 1) throw new TypeError("Failed to execute 'getData': 1 argument required");
      return data(this).get(format(f)) || '';
    }
    setData(f, value) {
      if (arguments.length < 2) throw new TypeError("Failed to execute 'setData': 2 arguments required");
      data(this).set(format(f), String(value));
    }
    clearData(f) {
      if (f === undefined) data(this).clear();
      else data(this).delete(format(f));
    }
    setDragImage() {}
  }
  defineProperty(g, 'DataTransfer', { value: DataTransfer, writable: true, configurable: true });

  // --- navigator.clipboard ---
  // shortcut: text only and no permission model (`read` / `write` of
  // `ClipboardItem`s are absent); add them when a page copies rich content.

  let constructing = false;
  class Clipboard extends g.EventTarget {
    constructor() {
      if (!constructing) throw new TypeError('Illegal constructor');
      super();
    }
    readText() {
      return new Promise((resolve) => resolve(native.read()));
    }
    writeText(text) {
      if (arguments.length < 1) return Promise.reject(new TypeError("Failed to execute 'writeText': 1 argument required"));
      return new Promise((resolve) => resolve(native.write(String(text))));
    }
  }
  constructing = true;
  const clipboard = new Clipboard();
  constructing = false;
  defineProperty(g, 'Clipboard', { value: Clipboard, writable: true, configurable: true });
  defineProperty(g.navigator, 'clipboard', { get() { return clipboard; }, enumerable: true, configurable: true });

  // The host's Ctrl+C / X / V: `[default prevented, the text/plain data the
  // listeners left (null: none)]`.
  return function fire(target, type, text) {
    const dt = new DataTransfer();
    if (type === 'paste') dt.setData('text/plain', text);
    const ev = new g.ClipboardEvent(type, { bubbles: true, cancelable: true, composed: true, clipboardData: dt });
    ev.__sf_trusted = true;
    const kept = dispatch.call(target, ev);
    const left = data(dt);
    return [!kept, left.has('text/plain') ? left.get('text/plain') : null];
  };
})
