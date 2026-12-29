// E101-M3: the text-control selection API (HTML §4.10.20), `DataTransfer`
// (E179-M1), `navigator.clipboard` (`readText` / `writeText`) and
// the host's `copy` / `cut` / `paste` dispatch, over the natives of
// `clipboard.rs`: `sel(el)` (`[start, end, direction]` or null when none
// was set), `setSel(el, start, end, direction)`, `read()` / `write(text)`
// (the host clipboard). Returns the functions the host fires clipboard events (`fire`)
// and those of a drag (`open` before, `close` after) with.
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

  // --- DataTransfer (HTML §6.11.3), E179-M1 ---

  const { File, FileList } = g;
  const { freeze, create } = Object;
  const iterator = Array.prototype[Symbol.iterator];
  const DATA = new WeakMap(), LISTS = new WeakMap(), ITEMS = new WeakMap();
  const of = (map, o) => {
    const d = map.get(o);
    if (!d) throw new TypeError('Illegal invocation');
    return d;
  };
  const format = (f) => {
    f = String(f).toLowerCase();
    return f === 'text' ? 'text/plain' : f === 'url' ? 'text/uri-list' : f;
  };
  const need = (args, n, what) => {
    if (args.length < n) throw new TypeError("Failed to execute '" + what + "': " + n + ' argument(s) required');
  };
  // The entries of a list as its indexed properties.
  const fill = (list, values) => {
    for (let i = values.length; i in list; i++) delete list[i];
    values.forEach((value, i) => defineProperty(list, i, { value, enumerable: true, configurable: true }));
  };
  // The items of `d` are others now.
  const changed = (d) => {
    d.types = null;
    const files = d.mode === 'protected' ? [] : d.items.filter((i) => i.kind === 'file').map((i) => i.data);
    defineProperty(d.files, '__sf_list', { value: files, configurable: true });
    fill(d.files, files);
    fill(d.list, d.items.map((i) => i.object));
  };
  // What can be read: `rw` all, and written; `ro` all; `protected` only what there is.
  // Its event over, a `DataTransfer` of a drag is `off`: empty.
  const readable = (d) => d.mode === 'rw' || d.mode === 'ro';
  const put = (d, kind, type, data) => {
    const item = { d, kind, type, data, object: create(DataTransferItem.prototype) };
    ITEMS.set(item.object, item);
    d.items.push(item);
    changed(d);
    return item.object;
  };
  const drop = (d, gone) => {
    const left = d.items.filter((i) => !gone(i));
    if (left.length === d.items.length) return;
    d.items = left;
    changed(d);
  };
  const same = (type) => (i) => i.kind === 'string' && i.type === type;
  const EFFECTS = ['none', 'copy', 'link', 'move'];
  const ALLOWED = ['none', 'copy', 'copyLink', 'copyMove', 'link', 'linkMove', 'move', 'all', 'uninitialized'];

  class DataTransfer {
    constructor() {
      const d = { mode: 'rw', items: [], effect: 'none', allowed: 'none', files: create(FileList.prototype), list: create(DataTransferItemList.prototype) };
      DATA.set(this, d);
      LISTS.set(d.list, d);
      changed(d);
    }
    get dropEffect() { return of(DATA, this).effect; }
    set dropEffect(v) { if (EFFECTS.includes(v = String(v))) of(DATA, this).effect = v; }
    get effectAllowed() { return of(DATA, this).allowed; }
    set effectAllowed(v) {
      const d = of(DATA, this);
      if (d.mode === 'rw' && ALLOWED.includes(v = String(v))) d.allowed = v;
    }
    get items() { return of(DATA, this).list; }
    get files() { return of(DATA, this).files; }
    get types() {
      const d = of(DATA, this);
      if (d.types) return d.types;
      const types = d.items.filter((i) => i.kind === 'string').map((i) => i.type);
      if (types.length < d.items.length) types.push('Files');
      return (d.types = freeze(types));
    }
    getData(f) {
      need(arguments, 1, 'getData');
      const d = of(DATA, this), item = readable(d) && d.items.find(same(format(f)));
      if (!item) return '';
      if (String(f).toLowerCase() !== 'url') return item.data;
      return item.data.split(/\r?\n/).find((l) => l && l[0] !== '#') || '';
    }
    setData(f, value) {
      need(arguments, 2, 'setData');
      const d = of(DATA, this), type = format(f);
      value = String(value);
      if (d.mode !== 'rw') return;
      drop(d, same(type));
      put(d, 'string', type, value);
    }
    clearData(f) {
      const d = of(DATA, this);
      if (d.mode === 'rw') drop(d, f === undefined ? (i) => i.kind === 'string' : same(format(f)));
    }
    // shortcut: no image of an element is shown, only none in place of the usual one; show it
    // when a page is seen to need that.
    setDragImage(image, x, y) {
      need(arguments, 3, 'setDragImage');
      of(DATA, this).plain = true;
    }
  }
  class DataTransferItemList {
    constructor() { throw new TypeError('Illegal constructor'); }
    get length() { return of(LISTS, this).items.length; }
    add(data, type) {
      need(arguments, 1, 'add');
      const d = of(LISTS, this);
      if (data instanceof File) return d.mode === 'rw' ? put(d, 'file', data.type, data) : null;
      need(arguments, 2, 'add');
      [data, type] = [String(data), String(type).toLowerCase()];
      if (d.mode !== 'rw') return null;
      if (d.items.some(same(type))) throw new DOMException('An item of this type is there already.', 'NotSupportedError');
      return put(d, 'string', type, data);
    }
    remove(index) {
      need(arguments, 1, 'remove');
      const d = of(LISTS, this), item = d.items[index >>> 0];
      if (d.mode !== 'rw') throw new DOMException('The DataTransferItemList is not writable.', 'InvalidStateError');
      drop(d, (i) => i === item);
    }
    clear() {
      const d = of(LISTS, this);
      if (d.mode === 'rw') drop(d, () => true);
    }
  }
  const there = (o) => {
    const item = of(ITEMS, o);
    return item.d.items.includes(item) ? item : null;
  };
  class DataTransferItem {
    constructor() { throw new TypeError('Illegal constructor'); }
    get kind() { const i = there(this); return i ? i.kind : ''; }
    get type() { const i = there(this); return i ? i.type : ''; }
    getAsString(callback) {
      need(arguments, 1, 'getAsString');
      const i = there(this);
      if (typeof callback === 'function' && i && i.kind === 'string' && readable(i.d)) setTimeout(callback, 0, i.data);
    }
    getAsFile() {
      const i = there(this);
      return i && i.kind === 'file' && readable(i.d) ? i.data : null;
    }
  }
  defineProperty(DataTransferItemList.prototype, Symbol.iterator, { value: iterator, writable: true, configurable: true });
  for (const [name, C] of Object.entries({ DataTransfer, DataTransferItemList, DataTransferItem })) {
    for (const k of Object.getOwnPropertyNames(C.prototype)) {
      if (k !== 'constructor') defineProperty(C.prototype, k, { enumerable: true });
    }
    defineProperty(C.prototype, Symbol.toStringTag, { value: name, configurable: true });
    defineProperty(g, name, { value: C, writable: true, configurable: true });
  }

  // --- a drag of the user's (§6.11.5) ---

  // The `DataTransfer` for the event `type` at `target`. `was`: what `close` gave for the
  // `dragstart`, from the realm that was in; `effect`: what a drop would do now.
  // E181-M1: for a `dragstart` that of selected text `was`.
  const open = (type, target, was, effect) => {
    const dt = new DataTransfer(), d = of(DATA, dt);
    if (type === 'dragstart') {
      d.allowed = 'uninitialized';
      if (was !== null) {
        // shortcut: no `text/html`; add it when a page is seen to read that.
        put(d, 'string', 'text/plain', was);
        [d.usual, d.plain] = [effect, true];
        return dt;
      }
      const link = target.localName === 'a', url = link ? target.href : target.localName === 'img' && target.src;
      if (url) put(d, 'string', 'text/uri-list', String(url));
      if (url && link) put(d, 'string', 'text/plain', String(url));
      return dt;
    }
    for (const { kind, type, data, name, lastModified } of was.items) {
      put(d, kind, type, kind === 'file' ? new File([data], name, { type, lastModified }) : data);
    }
    d.allowed = was.allowed;
    d.mode = type === 'drop' ? 'ro' : 'protected';
    changed(d);
    if (type === 'drop' || type === 'dragend') d.effect = effect;
    if (type === 'dragenter' || type === 'dragover') {
      const all = d.allowed === 'uninitialized' ? was.usual : d.allowed;
      d.effect = all === 'all' ? 'copy' : EFFECTS.find((e) => all.startsWith(e)) || 'none';
    }
    return dt;
  };
  // The event is over. Gives the data after a `dragstart`, else what a drop would do.
  // `text`: the target is a text field, which takes text by itself (E181-M2).
  const close = (type, target, dt, effect, prevented, text) => {
    const d = of(DATA, dt), { items, allowed, plain } = d, found = items.find(same('text/plain'));
    [d.items, d.mode] = [[], 'off'];
    changed(d);
    if (type === 'dragstart') {
      const usual = d.usual || (target.localName === 'a' && target.href ? 'link' : 'copy');
      return { allowed, usual, plain: !!plain, text: found ? found.data : '', items: items.map(({ kind, type, data }) => (
        kind === 'file' ? { kind, type, data, name: data.name, lastModified: data.lastModified } : { kind, type, data })) };
    }
    if (type === 'dragleave' || (type === 'dragover' && !prevented && !(text && found))) return 'none';
    if (type !== 'dragover' && !(type === 'drop' && prevented)) return effect;
    const fits = allowed === 'all' || allowed === 'uninitialized' || allowed.toLowerCase().includes(d.effect);
    return fits ? d.effect : 'none';
  };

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

  // E191: what is pasted, to read.
  const transfer = (text, html) => {
    const dt = new DataTransfer(), d = of(DATA, dt);
    put(d, 'string', 'text/plain', text);
    if (html) put(d, 'string', 'text/html', html);
    d.mode = 'ro';
    return dt;
  };
  // The host's Ctrl+C / X / V: `[default prevented, the text/plain data the
  // listeners left (null: none), their text/html]`.
  function fire(target, type, text, html) {
    const dt = type === 'paste' ? transfer(text, html) : new DataTransfer(), d = of(DATA, dt);
    const ev = new g.ClipboardEvent(type, { bubbles: true, cancelable: true, composed: true, clipboardData: dt });
    ev.__sf_trusted = true;
    const kept = dispatch.call(target, ev);
    const left = (type) => (d.items.find(same(type)) || { data: null }).data;
    return [!kept, left('text/plain'), left('text/html')];
  }
  return { fire, open, close, transfer };
})
