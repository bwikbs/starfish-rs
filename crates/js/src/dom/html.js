// E108-M1: what the HTML element interfaces have on top of the one Rust
// `Node` class. Evaluated once per script context, after `interfaces.js`,
// with the realm's document and the natives of `html.rs`.
(function (doc, native) {
  'use strict';
  const g = globalThis;
  const define = Object.defineProperty;
  const { getAttribute, setAttribute } = g.Element.prototype;
  const methods = (proto, obj) => {
    for (const k of Object.keys(obj)) define(proto, k, { value: obj[k], writable: true, enumerable: true, configurable: true });
  };
  // E153-M2: a page puts properties of its own on elements (React `value` and `checked` on
  // each control) and prototypes: what these shims do for the browser goes by the first ones.
  const { matches, closest, querySelectorAll, querySelector } = g.Element.prototype;
  const { getRootNode, contains } = g.Node.prototype;
  const { addEventListener } = g.EventTarget.prototype;
  const { getElementById } = g.Document.prototype;
  const first = (iface, k) => Object.getOwnPropertyDescriptor(g[iface].prototype, k);
  const getter = (iface, k) => { const { get } = first(iface, k); return (e) => get.call(e); };
  const setter = (iface, k) => { const { set } = first(iface, k); return (e, v) => { set.call(e, v); }; };
  const parentNode = getter('Node', 'parentNode'), connected = getter('Node', 'isConnected');
  const nodeType = getter('Node', 'nodeType'), localName = getter('Element', 'localName');
  const hostOf = getter('ShadowRoot', 'host'), hrefOf = getter('HTMLAnchorElement', 'href');
  // (One function for all interfaces that have it, but `<select>` and `<textarea>`.)
  const typeOf = getter('HTMLInputElement', 'type');
  const valueOf = getter('HTMLInputElement', 'value'), setValue = setter('HTMLInputElement', 'value');
  const checked = getter('HTMLInputElement', 'checked');
  const setChecked = setter('HTMLInputElement', 'checked');
  const attr = (e, k) => getAttribute.call(e, k);

  // --- DOMTokenList (DOM §7.1) ---
  const OF = Symbol('element'), ATTR = Symbol('attribute');
  const tokens = (l) => native.tokens(l[OF], l[ATTR]); // E146-M4
  const store = (l, set) => setAttribute.call(l[OF], l[ATTR], set.join(' '));
  const SPACE = /[\t\n\f\r ]/; // E146-M4: a literal is compiled each time it is reached
  const token = (v) => {
    v = String(v);
    if (v === '') throw new g.DOMException('The token provided must not be empty.', 'SyntaxError');
    if (SPACE.test(v)) {
      const message = 'The token provided (\'' + v + '\') contains whitespace.';
      throw new g.DOMException(message, 'InvalidCharacterError');
    }
    return v;
  };
  const List = g.DOMTokenList.prototype;
  // `add` / `remove` write the attribute unless it is missing and stays empty.
  const update = (l, set) => {
    if (set.length || getAttribute.call(l[OF], l[ATTR]) !== null) store(l, set);
  };
  methods(List, {
    item(i) { const t = tokens(this)[i >>> 0]; return t === undefined ? null : t; },
    contains(t) { return tokens(this).includes(String(t)); },
    add(...a) { a = a.map(token); update(this, [...new Set(tokens(this).concat(a))]); },
    remove(...a) { a = a.map(token); update(this, tokens(this).filter((t) => !a.includes(t))); },
    toggle(t, force) {
      t = token(t);
      const set = tokens(this), has = set.includes(t);
      if (has && !force) { store(this, set.filter((x) => x !== t)); return false; }
      if (!has && force !== false) { set.push(t); store(this, set); return true; }
      return has;
    },
    replace(a, b) {
      [a, b] = [String(a), String(b)];
      if (b === '') token(b); // (an empty one is told of first)
      a = token(a); b = token(b);
      const set = tokens(this);
      if (!set.includes(a)) return false;
      store(this, [...new Set(set.map((t) => (t === a ? b : t)))]);
      return true;
    },
    supports(t) {
      const known = {
        rel: this[OF] instanceof g.HTMLLinkElement ? ['stylesheet', 'icon', 'alternate', 'canonical', 'manifest', 'modulepreload',
          'preload', 'prefetch', 'preconnect', 'dns-prefetch'] : ['noopener', 'noreferrer', 'opener'],
        sandbox: ['downloads', 'forms', 'modals', 'orientation-lock', 'pointer-lock', 'popups', 'popups-to-escape-sandbox', 'presentation',
          'same-origin', 'scripts', 'storage-access-by-user-activation', 'top-navigation', 'top-navigation-by-user-activation',
          'top-navigation-to-custom-protocols'].map((t) => 'allow-' + t),
      }[this[ATTR]];
      if (!known || this[ATTR] === 'class') throw new TypeError('This DOMTokenList has no supported tokens.');
      return known.includes(String(t).toLowerCase());
    },
    toString() { return this.value; },
    entries() { return tokens(this).entries(); },
    keys() { return tokens(this).keys(); },
    forEach(f, self) { tokens(this).forEach((t, i) => f.call(self, t, i, this)); },
  });
  define(List, 'values', { value: g.Array.prototype.values, writable: true, enumerable: true, configurable: true });
  define(List, Symbol.iterator, { value: List.values, writable: true, configurable: true });
  define(List, 'length', { get() { return tokens(this).length; }, enumerable: true, configurable: true });
  define(List, 'value', {
    get() { return getAttribute.call(this[OF], this[ATTR]) || ''; },
    set(v) { setAttribute.call(this[OF], this[ATTR], String(v)); },
    enumerable: true, configurable: true,
  });
  // shortcut: `list[i]` for the first 32 tokens; a Proxy when a page has more.
  for (let i = 0; i < 32; i++) {
    define(List, i, { get() { return tokens(this)[i]; }, configurable: true });
  }
  const tokenList = (proto, name, attr) => {
    const own = Symbol(name);
    define(proto, name, {
      get() {
        if (!(this instanceof g.Element)) throw new TypeError('Illegal invocation');
        if (!this[own]) {
          const l = Object.create(List);
          define(l, OF, { value: this });
          define(l, ATTR, { value: attr });
          define(this, own, { value: l });
        }
        return this[own];
      },
      set(v) { this[name].value = v; },
      enumerable: true, configurable: true,
    });
  };
  tokenList(g.Element.prototype, 'classList', 'class');
  for (const n of ['HTMLAnchorElement', 'HTMLAreaElement', 'HTMLLinkElement', 'HTMLFormElement']) tokenList(g[n].prototype, 'relList', 'rel');
  if (g.SVGAElement) tokenList(g.SVGAElement.prototype, 'relList', 'rel');
  tokenList(g.HTMLLinkElement.prototype, 'sizes', 'sizes');
  tokenList(g.HTMLIFrameElement.prototype, 'sandbox', 'sandbox');
  tokenList(g.HTMLOutputElement.prototype, 'htmlFor', 'for');

  // --- Reflected attributes (HTML §2.6.1) ---
  // Per interface: `name` or `name:attribute` words, after the kind they have.
  // `str`, `bool`, `url`, `int` (`name=default`), `count` (the same, not below
  // 0), and enumerated `name=missing|invalid|value|…` (`-` for the empty string).
  const { removeAttribute, hasAttribute } = g.Element.prototype;
  const accessor = (proto, name, get, set) => define(proto, name, { get, set, enumerable: true, configurable: true });

  // --- Event handler attributes (HTML §8.1.8.1, E108-M2) ---
  const [forAll, forWindow, forDocument] = native.handlers;
  const handlers = (types, ...on) => {
    for (const type of types) {
      const get = function () { return native.handler(this, type); };
      const set = function (v) { native.setHandler(this, type, v); };
      for (const o of on) accessor(o, 'on' + type, get, set);
    }
  };
  const protos = (...names) => names.map((n) => g[n].prototype);
  handlers(forAll, g, ...protos('HTMLElement', 'SVGElement', 'MathMLElement', 'Document'));
  handlers(forWindow, g, ...protos('HTMLBodyElement', 'HTMLFrameSetElement'));
  handlers(forDocument, g.Document.prototype);
  if (g.ShadowRoot) handlers(['slotchange'], g.ShadowRoot.prototype); // E112-M2

  const integer = (v) => { const m = /^[\t\n\f\r ]*([+-]?\d+)/.exec(v || ''); return m && Math.abs(m[1]) < 2 ** 31 ? Number(m[1]) : null; };
  const kinds = {
    str: (attr) => [function () { return getAttribute.call(this, attr) || ''; }, function (v) { setAttribute.call(this, attr, String(v)); }],
    bool: (attr) => [function () { return hasAttribute.call(this, attr); },
      function (v) { if (v) setAttribute.call(this, attr, ''); else removeAttribute.call(this, attr); }],
    url: (attr) => [function () {
      const v = getAttribute.call(this, attr);
      if (v === null) return '';
      try { return new g.URL(v, doc.baseURI).href; } catch (e) { return v; }
    }, function (v) { setAttribute.call(this, attr, String(v)); }],
    int: (attr, d) => [function () { const n = integer(getAttribute.call(this, attr)); return n === null ? Number(d || 0) : n; },
      function (v) { setAttribute.call(this, attr, String(v | 0)); }],
    count: (attr, d) => [function () { const n = integer(getAttribute.call(this, attr)); return n === null || n < 0 ? Number(d || 0) : n; },
      function (v) { setAttribute.call(this, attr, String(v >>> 0)); }],
    enumerated: (attr, d) => {
      const [missing, invalid, ...values] = d.split('|').map((v) => (v === '-' ? '' : v));
      return [function () {
        const v = getAttribute.call(this, attr);
        if (v === null) return missing;
        const low = v.toLowerCase();
        return values.includes(low) ? low : invalid;
      }, function (v) { setAttribute.call(this, attr, String(v)); }];
    },
  };
  const reflect = (iface, table) => {
    if (!g[iface]) return;
    for (const kind of Object.keys(table)) {
      for (const word of table[kind].split(' ')) {
        const [, name, attr, d] = /^(\w+)(?::([\w-]+))?(?:=(.*))?$/.exec(word);
        accessor(g[iface].prototype, name, ...kinds[kind](attr || name.toLowerCase(), d));
      }
    }
  };
  const METHOD = 'get|get|get|post|dialog', ENCTYPE = 'application/x-www-form-urlencoded|multipart/form-data|text/plain';
  const CORS = (iface) => accessor(g[iface].prototype, 'crossOrigin', function () {
    const v = getAttribute.call(this, 'crossorigin');
    return v === null ? null : v.toLowerCase() === 'use-credentials' ? 'use-credentials' : 'anonymous';
  }, function (v) { if (v === null) removeAttribute.call(this, 'crossorigin'); else setAttribute.call(this, 'crossorigin', String(v)); });
  ['HTMLImageElement', 'HTMLLinkElement', 'HTMLScriptElement', 'HTMLMediaElement'].forEach(CORS);
  const REFERRER = 'referrerPolicy=-|-|no-referrer|no-referrer-when-downgrade|same-origin|origin|strict-origin|origin-when-cross-origin|strict-origin-when-cross-origin|unsafe-url';
  const PRIORITY = 'fetchPriority=auto|auto|high|low|auto';
  const ALIGN = 'align';
  const tables = {
    Element: { str: 'slot' }, // E111-M3
    HTMLElement: { bool: 'inert autofocus', enumerated: 'enterKeyHint=-|-|enter|done|go|next|previous|search|send inputMode=-|-|none|text|tel|url|email|numeric|decimal|search', str: 'nonce' },
    HTMLImageElement: { str: 'alt srcset sizes useMap lowsrc border ' + ALIGN + ' name', bool: 'isMap', url: 'longDesc', count: 'hspace vspace',
      enumerated: 'loading=eager|eager|lazy|eager decoding=auto|auto|sync|async|auto ' + REFERRER + ' ' + PRIORITY },
    HTMLLinkElement: { str: 'rel media hreflang integrity type imageSrcset imageSizes charset rev target', bool: 'disabled', enumerated: 'as=-|-|audio|document|embed|fetch|font|image|manifest|object|report|script|sharedworker|style|track|video|worker|xslt|json ' + REFERRER + ' ' + PRIORITY },
    HTMLAnchorElement: { str: 'target download ping rel hreflang type name charset coords rev shape', enumerated: REFERRER },
    HTMLAreaElement: { str: 'alt coords shape target download ping rel', bool: 'noHref', enumerated: REFERRER },
    HTMLScriptElement: { str: 'integrity charset event htmlFor:for', bool: 'defer noModule', enumerated: REFERRER + ' ' + PRIORITY },
    HTMLStyleElement: { str: 'media type' },
    HTMLMetaElement: { str: 'name content httpEquiv:http-equiv media scheme' },
    HTMLBaseElement: { str: 'target' },
    HTMLIFrameElement: { str: 'allow align scrolling frameBorder', url: 'longDesc', bool: 'allowFullscreen', enumerated: 'loading=eager|eager|lazy|eager ' + REFERRER },
    HTMLFormElement: { str: 'acceptCharset:accept-charset target', bool: 'noValidate', enumerated: 'method=' + METHOD + ' enctype=' + ENCTYPE.split('|')[0] + '|' + ENCTYPE.split('|')[0] + '|' + ENCTYPE + ' encoding:enctype=' + ENCTYPE.split('|')[0] + '|' + ENCTYPE.split('|')[0] + '|' + ENCTYPE + ' autocomplete=on|on|on|off' },
    HTMLInputElement: { str: 'accept alt autocomplete dirName max min pattern step formTarget align useMap', bool: 'multiple required formNoValidate',
      enumerated: 'formMethod=-|' + METHOD + ' formEnctype=-|' + ENCTYPE.split('|')[0] + '|' + ENCTYPE },
    HTMLButtonElement: { str: 'formTarget', bool: 'formNoValidate', enumerated: 'formMethod=-|' + METHOD + ' formEnctype=-|' + ENCTYPE.split('|')[0] + '|' + ENCTYPE },
    HTMLSelectElement: { str: 'autocomplete', bool: 'multiple required' },
    HTMLOptionElement: {},
    HTMLOptGroupElement: { str: 'label', bool: 'disabled' },
    HTMLFieldSetElement: { str: 'name', bool: 'disabled' },
    HTMLTextAreaElement: { str: 'autocomplete dirName wrap', bool: 'required', count: 'rows=2 cols=20' },
    HTMLLabelElement: { str: 'htmlFor:for' },
    HTMLDetailsElement: { str: 'name', bool: 'open' },
    HTMLDialogElement: { bool: 'open' },
    HTMLMediaElement: { bool: 'autoplay controls loop defaultMuted:muted', enumerated: 'preload=auto|auto|none|metadata|auto' },
    HTMLVideoElement: { url: 'poster', bool: 'playsInline', count: 'width height' },
    HTMLSourceElement: { str: 'type srcset sizes media', count: 'width height' },
    HTMLTrackElement: { str: 'srclang label', bool: 'default', enumerated: 'kind=subtitles|metadata|subtitles|captions|descriptions|chapters|metadata' },
    HTMLTableElement: { str: 'align border frame rules summary width bgColor cellPadding cellSpacing' },
    HTMLTableSectionElement: { str: 'align ch:char chOff:charoff vAlign' },
    HTMLTableRowElement: { str: 'align ch:char chOff:charoff vAlign bgColor' },
    HTMLTableCellElement: { str: 'headers abbr align axis height width ch:char chOff:charoff vAlign bgColor', bool: 'noWrap', enumerated: 'scope=-|-|row|col|rowgroup|colgroup' },
    HTMLTableColElement: { str: 'align ch:char chOff:charoff vAlign width' },
    HTMLTableCaptionElement: { str: 'align' },
    HTMLOListElement: { bool: 'reversed compact', int: 'start=1', str: 'type' },
    HTMLUListElement: { bool: 'compact', str: 'type' },
    HTMLLIElement: { int: 'value', str: 'type' },
    HTMLQuoteElement: { url: 'cite' },
    HTMLModElement: { url: 'cite', str: 'dateTime' },
    HTMLTimeElement: { str: 'dateTime' },
    HTMLDataElement: { str: 'value' },
    HTMLMapElement: { str: 'name' },
    HTMLObjectElement: { str: 'type useMap align archive border code codeType standby', url: 'data codeBase', bool: 'declare', count: 'hspace vspace' },
    HTMLEmbedElement: { str: 'type width height align' },
    HTMLParamElement: { str: 'value valueType' },
    HTMLHRElement: { str: 'align color size width', bool: 'noShade' },
    HTMLDivElement: { str: 'align' },
    HTMLParagraphElement: { str: 'align' },
    HTMLHeadingElement: { str: 'align' },
    HTMLBRElement: { str: 'clear' },
    HTMLBodyElement: { str: 'text link vLink aLink bgColor background' },
    HTMLFontElement: { str: 'color face size' },
    HTMLSlotElement: { str: 'name' },
    HTMLTemplateElement: { bool: 'shadowRootDelegatesFocus shadowRootClonable shadowRootSerializable', // E230-M1
      enumerated: 'shadowRootMode=-|-|open|closed shadowRootSlotAssignment=named|named|named|manual' },
    HTMLOutputElement: { str: 'name' },
  };
  for (const k of Object.keys(tables)) reflect(k, tables[k]);
  // E143-M1
  for (const k of ['HTMLIFrameElement', 'HTMLObjectElement']) reflect(k, { str: 'width height' });
  for (const [k, names] of [['HTMLTableCellElement', ['colSpan', 'rowSpan']], ['HTMLTableColElement', ['span']]]) {
    for (const n of names) {
      const [get, set] = kinds.count(n.toLowerCase(), 1);
      const max = n === 'rowSpan' ? 65534 : 1000, min = n === 'rowSpan' ? 0 : 1;
      accessor(g[k].prototype, n, function () { const v = get.call(this); return v < min ? 1 : Math.min(v, max); }, set);
    }
  }
  // `async` is on for a script made by `createElement` until it is set.
  const [marked, mark] = kinds.bool('async');
  accessor(g.HTMLScriptElement.prototype, 'async',
    function () { return marked.call(this) || native.isAsync(this); },
    function (v) { native.isAsync(this, true); mark.call(this, v); }); // E162-M2
  // E147-M3
  define(g.HTMLScriptElement, 'supports', {
    value: function supports(type) {
      if (!arguments.length) {
        throw new TypeError("Failed to execute 'supports' on 'HTMLScriptElement': 1 argument "
          + 'required, but only 0 present.');
      }
      return ['classic', 'module', 'importmap'].includes(String(type));
    },
    writable: true, enumerable: true, configurable: true,
  });
  // From the page's corner, without transforms.
  const fromPage = (el, side) => {
    let v = el['offset' + side];
    while ((el = el.offsetParent)) v += el['offset' + side] + el['client' + side];
    return v;
  };
  accessor(g.HTMLImageElement.prototype, 'x', function () { return fromPage(this, 'Left'); });
  accessor(g.HTMLImageElement.prototype, 'y', function () { return fromPage(this, 'Top'); });
  accessor(g.HTMLElement.prototype, 'draggable', function () {
    const v = (getAttribute.call(this, 'draggable') || '').toLowerCase();
    return v === 'true' || (v !== 'false' && (this.localName === 'img' || (this.localName === 'a' && hasAttribute.call(this, 'href'))));
  }, function (v) { setAttribute.call(this, 'draggable', String(!!v)); });
  // ARIA (`element.ariaLabel`): null without the attribute.
  for (const n of ('role ariaAtomic ariaAutoComplete ariaBrailleLabel ariaBrailleRoleDescription ariaBusy ariaChecked ariaColCount ariaColIndex ariaColSpan ariaCurrent ariaDescription ariaDisabled '
    + 'ariaExpanded ariaHasPopup ariaHidden ariaInvalid ariaKeyShortcuts ariaLabel ariaLevel ariaLive ariaModal ariaMultiLine ariaMultiSelectable '
    + 'ariaOrientation ariaPlaceholder ariaPosInSet ariaPressed ariaReadOnly ariaRequired ariaRoleDescription ariaRowCount ariaRowIndex ariaRowSpan '
    + 'ariaSelected ariaSetSize ariaSort ariaValueMax ariaValueMin ariaValueNow ariaValueText').split(' ')) {
    const attr = n === 'role' ? n : 'aria-' + n.slice(4).toLowerCase();
    accessor(g.Element.prototype, n, function () { return getAttribute.call(this, attr); },
      function (v) { if (v === null || v === undefined) removeAttribute.call(this, attr); else setAttribute.call(this, attr, String(v)); });
  }

  // --- Named constructors ---
  const create = (n) => doc.createElement(n);
  const named = (name, tag, length, build) => {
    const f = function () {
      if (new.target === undefined) throw new TypeError('Please use the \'new\' operator, this DOM object constructor cannot be called as a function.');
      const e = create(tag);
      build(e, ...arguments);
      return e;
    };
    define(f, 'name', { value: name, configurable: true });
    define(f, 'length', { value: length, configurable: true });
    define(f, 'prototype', { value: g['HTML' + (tag === 'img' ? 'Image' : name) + 'Element'].prototype, writable: false });
    define(g, name, { value: f, writable: true, configurable: true });
  };
  named('Image', 'img', 0, (e, w, h) => {
    if (w !== undefined) e.width = w;
    if (h !== undefined) e.height = h;
  });
  named('Audio', 'audio', 0, (e, src) => {
    e.setAttribute('preload', 'auto');
    if (src !== undefined) e.setAttribute('src', String(src));
  });
  named('Option', 'option', 0, (e, text, value, defaultSelected, selected) => {
    if (text !== undefined && String(text) !== '') e.textContent = String(text);
    if (value !== undefined) e.setAttribute('value', String(value));
    // E114-M5: the third argument is the attribute, the fourth the selectedness.
    if (defaultSelected) e.setAttribute('selected', '');
    // E143-M3: setting it makes the option dirty, so only where it differs.
    if (!!selected !== !!defaultSelected) e.selected = !!selected;
  });
  // `img.decode()`: the image is decoded when it is painted; wait for its load.
  methods(g.HTMLImageElement.prototype, {
    decode() {
      const broken = () => new g.DOMException('The source image cannot be decoded.', 'EncodingError');
      const settled = () => (this.naturalWidth || (this.complete && this.currentSrc && this.naturalHeight) ? Promise.resolve() : Promise.reject(broken()));
      if (this.complete) return settled();
      return new Promise((ok, no) => {
        addEventListener.call(this, 'load', () => ok(), { once: true });
        addEventListener.call(this, 'error', () => no(broken()), { once: true });
      });
    },
  });

  // --- Live collections (DOM §4.2.10) ---
  const index = (k) =>
    (typeof k === 'string' && String(k >>> 0) === k && k !== '4294967295' ? k >>> 0 : -1);
  // E146-M8: a list is a proxy the engine makes (`live.rs`), whose handler this is.
  // `SETTERS`: by target, what an index is set with, if it can be.
  // E153-M1: it has no prototype and calls no function a page can replace.
  const SETTERS = new WeakMap(), { items } = native;
  const { ownKeys, get, set: put, defineProperty: redefine, deleteProperty,
    getOwnPropertyDescriptor: described } = Reflect;
  const named = (t, k) => (typeof k === 'string' ? native.namedItem(t, k) : undefined);
  native.lists({
    __proto__: null,
    get: native.listGet,
    has: native.listHas,
    ownKeys(t) {
      const keys = native.listKeys(t);
      for (const k of ownKeys(t)) if (!keys.includes(k)) keys.push(k);
      return keys;
    },
    getOwnPropertyDescriptor(t, k) {
      const i = index(k), own = i < 0 ? described(t, k) : undefined;
      if (own) return own;
      const value = i >= 0 ? native.item(t, i) : k in t ? undefined : named(t, k);
      const writable = SETTERS.has(t) && i >= 0;
      return value ? { value, enumerable: i >= 0, configurable: true, writable } : undefined;
    },
    set(t, k, v, r) {
      if (index(k) < 0) return put(t, k, v, r);
      const set = SETTERS.get(t);
      if (set) set(index(k), v);
      return !!set;
    },
    defineProperty(t, k, d) {
      if (index(k) >= 0) {
        const set = SETTERS.get(t);
        if (set && 'value' in d) set(index(k), d.value);
        return !!set && 'value' in d;
      }
      if (!(k in t) && named(t, k)) return false;
      native.listWritten(t);
      return redefine(t, k, d);
    },
    deleteProperty(t, k) {
      if (index(k) >= 0) return index(k) >= native.listLength(t);
      return (k in t || !named(t, k)) && deleteProperty(t, k);
    },
    preventExtensions() { return false; },
  }, get);
  // A live list of what `list()` gives: the same array while it is the same.
  // `set(i, v)`: its indexed setter; `byName(k)`: see `list` in `live.rs`.
  const collection = (list, iface, set, byName) => {
    const c = native.list(list, iface || 'HTMLCollection', byName);
    if (set) SETTERS.set(native.listTarget(c), set);
    return c;
  };
  const need = (args, v) => {
    if (!args.length) throw new TypeError('1 argument required, but only 0 present.');
    return v;
  };
  methods(g.HTMLCollection.prototype, {
    item(i) { return need(arguments, native.item(this, i)); },
    namedItem(k) { return need(arguments, native.namedItem(this, String(k)) || null); },
  });
  const ARRAY = g.Array.prototype;
  for (const P of [g.HTMLCollection.prototype, g.NodeList.prototype]) {
    accessor(P, 'length', function () { return native.listLength(this); });
    define(P, Symbol.iterator, { value: ARRAY.values, writable: true, configurable: true });
  }
  // E143-M1: NodeList (DOM §4.2.10.1).
  const { entries, keys, values, forEach } = ARRAY;
  methods(g.NodeList.prototype, {
    item: g.HTMLCollection.prototype.item, entries, keys, values, forEach,
  });
  // Window named properties (HTML §7.2.2.3): an unresolved global names the
  // elements with that id, or the `embed`, `form`, `img` and `object`s of that
  // name, below `window`'s own properties. (Frames: `frames.js`.)
  const several = (k) => collection(() => [].concat(native.named(doc, k) || []));
  const namedObject = (k) => {
    if (typeof k !== 'string') return undefined;
    const found = native.named(doc, k);
    return Array.isArray(found) ? several(k) : found;
  };
  const windowProperties = Object.create(g.EventTarget.prototype);
  define(windowProperties, Symbol.toStringTag, { value: 'WindowProperties', configurable: true });
  Object.setPrototypeOf(g.Window.prototype, new Proxy(windowProperties, {
    has(t, k) { return k in t || namedObject(k) !== undefined; },
    get(t, k, r) { return k in t ? Reflect.get(t, k, r) : namedObject(k); },
    getOwnPropertyDescriptor(t, k) {
      const value = Reflect.has(t, k) ? undefined : namedObject(k);
      return value === undefined ? Reflect.getOwnPropertyDescriptor(t, k)
        : { value, writable: true, enumerable: false, configurable: true };
    },
    set(t, k, v, r) { return Reflect.set(Object.getPrototypeOf(t), k, v, r); },
    defineProperty() { return false; },
    deleteProperty(t, k) { return Reflect.has(t, k) || namedObject(k) === undefined; },
  }));
  // `read()`, run again only when the document of `root` has changed since.
  // E146-M2: `version`: a number that changes when what it reads may.
  const cached = (root, read, version = () => native.version(root)) => {
    let now = Array.from(read()), at = version();
    return () => {
      const v = version();
      if (v !== at) [at, now] = [v, Array.from(read())];
      return now;
    };
  };
  // A getter that gives an element the same collection each time.
  const live = (iface, name, list, kind) => {
    const own = Symbol(name);
    accessor(g[iface].prototype, name, function () {
      // E146-M4: read again only when the document has changed.
      if (!this[own]) {
        // (A name may stand for several controls of a form.)
        const byName = kind === 'HTMLFormControlsCollection'
          ? (k) => controls(this, () => items(this[own]), k) : undefined;
        const value = collection(cached(this, () => list(this)), kind, undefined, byName);
        define(this, own, { value });
      }
      return this[own];
    });
  };
  const { kids } = native; // E146-M4
  const within = (e, sel) => items(querySelectorAll.call(e, sel));
  // --- Web Storage (HTML §12.2), E124-M1 ---
  {
    const KEY = Symbol.for('starfish.storage');
    const domString = (v) => {
      if (typeof v === 'symbol') throw new TypeError('Cannot convert a Symbol to a string');
      return String(v);
    };
    const need = (args, n, what) => {
      if (args.length < n) throw new TypeError("Failed to execute '" + what + "' on 'Storage': " + n + ' argument(s) required');
    };
    // The stores of an origin, shared by the same-origin windows of the page
    // (kept on the top window), and those windows, for `storage` events.
    let entry = null;
    // A frame removed, or gone to another origin: its window hears nothing more.
    const shown = (w) => {
      try {
        const el = w.frameElement;
        return !el || el.contentWindow === w;
      } catch (err) {
        return false;
      }
    };
    const shared = () => {
      if (entry) return entry;
      let reg = null;
      try {
        const t = g.top;
        if (t && !t[KEY]) define(t, KEY, { value: new Map() });
        reg = t && t[KEY];
      } catch (e) { /* a cross-origin top */ }
      reg = reg || new Map();
      const origin = g.location.origin;
      if (!reg.has(origin)) reg.set(origin, { localStorage: native.localStorage, sessionStorage: native.sessionStorage, windows: [] });
      entry = reg.get(origin);
      // E145-M10: nor is it kept. (A frame's next document has the same window.)
      entry.windows = entry.windows.filter((w) => w !== g && shown(w));
      entry.windows.push(g);
      return entry;
    };
    // `top` is there once the realm is set up; a window that never touches
    // a store still hears its events.
    Promise.resolve().then(() => { try { shared(); } catch (e) { entry = null; } });

    // QuotaExceededError (WebIDL §2.8.2).
    const QUOTA = new WeakMap();
    class QuotaExceededError extends g.DOMException {
      constructor(message = '', options = {}) {
        super(message, 'QuotaExceededError');
        const n = (v) => (v === undefined || v === null ? null : Number(v));
        QUOTA.set(this, { quota: n(options && options.quota), requested: n(options && options.requested) });
      }
      get quota() { return QUOTA.get(this).quota; }
      get requested() { return QUOTA.get(this).requested; }
    }
    define(g, 'QuotaExceededError', { value: QuotaExceededError, writable: true, configurable: true });

    const S = new WeakMap();
    const area = (o) => {
      const name = S.get(o);
      if (!name) throw new TypeError('Illegal invocation');
      return [shared()[name], name];
    };
    // A `storage` event at every other window that shares the store.
    const announce = (name, key, oldValue, newValue) => {
      const url = g.location.href;
      const e = shared();
      e.windows = e.windows.filter(shown);
      for (const w of e.windows) {
        if (w === g) continue;
        g.setTimeout(() => {
          let storageArea;
          try { storageArea = w[name]; } catch (e) { return; }
          const ev = new w.StorageEvent('storage', { key, oldValue, newValue, url, storageArea });
          ev.__sf_trusted = true;
          w.dispatchEvent(ev);
        }, 0);
      }
    };
    function Storage() { throw new TypeError('Illegal constructor'); }
    const P = Storage.prototype;
    define(P, Symbol.toStringTag, { value: 'Storage', configurable: true });
    methods(P, {
      key(index) {
        need(arguments, 1, 'key');
        return area(this)[0].key(Number(index) >>> 0);
      },
      getItem(key) {
        need(arguments, 1, 'getItem');
        return area(this)[0].getItem(domString(key));
      },
      setItem(key, value) {
        need(arguments, 2, 'setItem');
        const [store, name] = area(this);
        [key, value] = [domString(key), domString(value)];
        const old = store.getItem(key);
        if (old === value) return;
        try {
          store.setItem(key, value);
        } catch (e) {
          if (e && e.name === 'QuotaExceededError') throw new QuotaExceededError(e.message);
          throw e;
        }
        announce(name, key, old, value);
      },
      removeItem(key) {
        need(arguments, 1, 'removeItem');
        const [store, name] = area(this);
        key = domString(key);
        const old = store.getItem(key);
        if (old === null) return;
        store.removeItem(key);
        announce(name, key, old, null);
      },
      clear() {
        const [store, name] = area(this);
        if (store.length === 0) return;
        store.clear();
        announce(name, null, null, null);
      },
    });
    accessor(P, 'length', function () { return area(this)[0].length; });
    define(g, 'Storage', { value: Storage, writable: true, configurable: true });

    // A legacy platform object with a named getter, setter and deleter
    // (WebIDL §3.9): a stored key is a property unless the prototype has it.
    const keys = (store) => Array.from({ length: store.length }, (_, i) => store.key(i));
    const make = (name) => {
      const store = () => shared()[name];
      const named = (t, k) => typeof k === 'string' && !(k in t) && store().getItem(k) !== null;
      const p = new Proxy(Object.create(P), {
        get(t, k, r) { return named(t, k) ? store().getItem(k) : Reflect.get(t, k, r); },
        set(t, k, v, r) {
          if (typeof k !== 'string' || r !== p) return Reflect.set(t, k, v, r);
          P.setItem.call(p, k, v);
          return true;
        },
        has(t, k) { return named(t, k) || Reflect.has(t, k); },
        deleteProperty(t, k) {
          if (!named(t, k)) return Reflect.deleteProperty(t, k);
          P.removeItem.call(p, k);
          return true;
        },
        ownKeys(t) { return [...keys(store()), ...Reflect.ownKeys(t)]; },
        getOwnPropertyDescriptor(t, k) {
          if (typeof k === 'string' && !Reflect.getOwnPropertyDescriptor(t, k) && store().getItem(k) !== null) {
            return { value: store().getItem(k), writable: true, enumerable: true, configurable: true };
          }
          return Reflect.getOwnPropertyDescriptor(t, k);
        },
        defineProperty(t, k, d) {
          if (typeof k !== 'string') return Reflect.defineProperty(t, k, d);
          if ('get' in d || 'set' in d) return false;
          P.setItem.call(p, k, d.value);
          return true;
        },
      });
      S.set(p, name);
      return p;
    };
    for (const name of ['localStorage', 'sessionStorage']) {
      let made = null;
      accessor(g, name, { [name]() { return made || (made = make(name)); } }[name]);
    }

    // StorageEvent.prototype.initStorageEvent (HTML §12.2.5).
    const initStorageEvent = function initStorageEvent(type, bubbles = false, cancelable = false, key = null, oldValue = null, newValue = null, url = '', storageArea = null) {
      if (arguments.length < 1) throw new TypeError("Failed to execute 'initStorageEvent': 1 argument required");
      if (storageArea !== null && !S.has(storageArea)) throw new TypeError("parameter 8 is not of type 'Storage'");
      if (this.__sf_dispatch) return;
      g.Event.prototype.initEvent.call(this, type, bubbles, cancelable);
      const maybe = (v) => (v === null ? null : domString(v));
      [this.__sf_key, this.__sf_oldValue, this.__sf_newValue] = [maybe(key), maybe(oldValue), maybe(newValue)];
      [this.__sf_url, this.__sf_storageArea] = [domString(url), storageArea];
    };
    define(initStorageEvent, 'length', { value: 1 });
    methods(g.StorageEvent.prototype, { initStorageEvent });
  }

  // --- TreeWalker (DOM §6.2), E123-M2: the algorithms as the spec writes them ---
  {
    const get = (name) => {
      for (let p = doc; p; p = Object.getPrototypeOf(p)) {
        const d = Object.getOwnPropertyDescriptor(p, name);
        if (d) return d.get;
      }
    };
    const [up, first, last, next, prev, type] = ['parentNode', 'firstChild', 'lastChild', 'nextSibling', 'previousSibling', 'nodeType'].map(get);
    // (Also one of another window.)
    const isNode = (n) => {
      try {
        return !!type.call(n);
      } catch {
        return false;
      }
    };
    const W = new WeakMap();
    const state = (w) => {
      const s = W.get(w);
      if (!s) throw new TypeError('Illegal invocation');
      return s;
    };
    const [ACCEPT, REJECT, SKIP] = [1, 2, 3];
    const filter = (s, node) => {
      if (s.active) throw new g.DOMException('The filter is running.', 'InvalidStateError');
      if (!(s.whatToShow & (1 << (type.call(node) - 1)))) return SKIP;
      if (s.filter === null) return ACCEPT;
      s.active = true;
      try {
        const f = s.filter;
        if (typeof f === 'function') return f.call(undefined, node) >>> 0 & 0xffff;
        const accept = f.acceptNode;
        if (typeof accept !== 'function') throw new TypeError('acceptNode is not a function');
        return accept.call(f, node) >>> 0 & 0xffff;
      } finally {
        s.active = false;
      }
    };
    const children = (w, fwd) => {
      const s = state(w);
      let node = (fwd ? first : last).call(s.current);
      while (node !== null) {
        const result = filter(s, node);
        if (result === ACCEPT) return (s.current = node);
        if (result === SKIP) {
          const child = (fwd ? first : last).call(node);
          if (child !== null) {
            node = child;
            continue;
          }
        }
        while (node !== null) {
          const sibling = (fwd ? next : prev).call(node);
          if (sibling !== null) {
            node = sibling;
            break;
          }
          const parent = up.call(node);
          if (parent === null || parent === s.root || parent === s.current) return null;
          node = parent;
        }
      }
      return null;
    };
    const siblings = (w, fwd) => {
      const s = state(w);
      let node = s.current;
      if (node === s.root) return null;
      for (;;) {
        let sibling = (fwd ? next : prev).call(node);
        while (sibling !== null) {
          node = sibling;
          const result = filter(s, node);
          if (result === ACCEPT) return (s.current = node);
          sibling = (fwd ? first : last).call(node);
          if (result === REJECT || sibling === null) sibling = (fwd ? next : prev).call(node);
        }
        node = up.call(node);
        if (node === null || node === s.root) return null;
        if (filter(s, node) === ACCEPT) return null;
      }
    };
    const P = g.TreeWalker.prototype;
    accessor(P, 'root', function () { return state(this).root; });
    accessor(P, 'whatToShow', function () { return state(this).whatToShow; });
    accessor(P, 'filter', function () { return state(this).filter; });
    accessor(P, 'currentNode', function () { return state(this).current; }, function (n) {
      if (!isNode(n)) throw new TypeError('currentNode must be a Node');
      state(this).current = n;
    });
    methods(P, {
      parentNode() {
        const s = state(this);
        let node = s.current;
        while (node !== null && node !== s.root) {
          node = up.call(node);
          if (node !== null && filter(s, node) === ACCEPT) return (s.current = node);
        }
        return null;
      },
      firstChild() { return children(this, true); },
      lastChild() { return children(this, false); },
      nextSibling() { return siblings(this, true); },
      previousSibling() { return siblings(this, false); },
      previousNode() {
        const s = state(this);
        let node = s.current;
        while (node !== s.root) {
          let sibling = prev.call(node);
          while (sibling !== null) {
            node = sibling;
            let result = filter(s, node);
            while (result !== REJECT && first.call(node) !== null) {
              node = last.call(node);
              result = filter(s, node);
            }
            if (result === ACCEPT) return (s.current = node);
            sibling = prev.call(node);
          }
          if (node === s.root || up.call(node) === null) return null;
          node = up.call(node);
          if (filter(s, node) === ACCEPT) return (s.current = node);
        }
        return null;
      },
      nextNode() {
        const s = state(this);
        let node = s.current, result = ACCEPT;
        for (;;) {
          while (result !== REJECT && first.call(node) !== null) {
            node = first.call(node);
            result = filter(s, node);
            if (result === ACCEPT) return (s.current = node);
          }
          let sibling = null;
          for (let t = node; t !== null; t = up.call(t)) {
            if (t === s.root) return null;
            sibling = next.call(t);
            if (sibling !== null) break;
          }
          if (sibling === null) return null;
          node = sibling;
          result = filter(s, node);
          if (result === ACCEPT) return (s.current = node);
        }
      },
    });
    // E230-M4: `NodeIterator`. The document keeps where it is (`traversal.rs`).
    const I = g.NodeIterator.prototype;
    const place = (it) => native.walk(state(it).root, it);
    const traverse = (it, fwd) => {
      const s = state(it);
      let [node, before] = place(it);
      for (;;) {
        if (fwd === before) before = !before;
        else {
          let to = null;
          if (fwd) {
            to = first.call(node);
            for (let t = node; to === null && t !== null && t !== s.root; t = up.call(t)) to = next.call(t);
          } else if (node !== s.root) {
            to = prev.call(node);
            if (to === null) to = up.call(node);
            else for (let t = last.call(to); t !== null; t = last.call(t)) to = t;
          }
          if (to === null) return null;
          node = to;
        }
        if (filter(s, node) === ACCEPT) {
          native.walk(s.root, it, node, before);
          return node;
        }
      }
    };
    for (const k of ['root', 'whatToShow', 'filter']) accessor(I, k, function () { return state(this)[k]; });
    accessor(I, 'referenceNode', function () { return place(this)[0]; });
    accessor(I, 'pointerBeforeReferenceNode', function () { return place(this)[1]; });
    methods(I, { nextNode() { return traverse(this, true); }, previousNode() { return traverse(this, false); }, detach() {} });
    const maker = (name, make) => {
      const f = { [name](root, whatToShow = 0xffffffff, f = null) {
        if (!isNode(root)) throw new TypeError("Failed to execute '" + name + "': parameter 1 is not of type 'Node'.");
        if (f !== null && f !== undefined && typeof f !== 'object' && typeof f !== 'function') throw new TypeError('The filter is not an object.');
        const w = make(root);
        W.set(w, { root, whatToShow: whatToShow >>> 0, filter: f ?? null, current: root, active: false });
        return w;
      } }[name];
      define(f, 'length', { value: 1 });
      methods(g.Document.prototype, { [name]: f });
    };
    maker('createTreeWalker', () => Object.create(P));
    maker('createNodeIterator', native.iterator);
  }

  // E123-M1: `getElementsBy*()` give a live HTMLCollection, read again
  // only when the document has changed since.
  for (const P of [g.Document.prototype, g.Element.prototype]) {
    for (const m of ['getElementsByTagName', 'getElementsByTagNameNS', 'getElementsByClassName',
      'getElementsByName']) {
      const read = P[m];
      if (!read) continue;
      const kind = m === 'getElementsByName' ? 'NodeList' : 'HTMLCollection';
      const f = function (...args) {
        const version = () => native.listVersion(this, m === 'getElementsByClassName'); // E146-M2
        return collection(cached(this, () => read.apply(this, args), version), kind); };
      define(f, 'length', { value: read.length });
      define(f, 'name', { value: m });
      methods(P, { [m]: f });
    }
  }
  for (const [k, sel] of [['forms', 'form'], ['images', 'img'], ['links', 'a[href],area[href]'], ['scripts', 'script'], ['anchors', 'a[name]'], ['embeds', 'embed'], ['plugins', 'embed'], ['applets', ':not(*)']]) {
    live('Document', k, (d) => within(d, sel)); // E108-M2
  }

  // --- Forms (HTML §4.10) ---
  const LISTED = 'button,fieldset,input,object,output,select,textarea';
  const owner = (e) => {
    const id = getAttribute.call(e, 'form');
    if (id === null || !connected(e)) return closest.call(e, 'form');
    const f = id ? getElementById.call(getRootNode.call(e), id) : null;
    return f && localName(f) === 'form' ? f : null;
  };
  const formOwner = { HTMLButtonElement: 0, HTMLFieldSetElement: 0, HTMLInputElement: 0, HTMLObjectElement: 0, HTMLOutputElement: 0, HTMLSelectElement: 0, HTMLTextAreaElement: 0 };
  for (const k of Object.keys(formOwner)) accessor(g[k].prototype, 'form', function () { return owner(this); });
  accessor(g.HTMLOptionElement.prototype, 'form', function () { const s = this.closest('select'); return s ? owner(s) : null; });
  accessor(g.HTMLLegendElement.prototype, 'form', function () { const f = this.parentNode; return f && f.localName === 'fieldset' ? owner(f) : null; });
  // E154-M3: the listed elements below `root`, with the form-associated custom ones.
  const listed = (root, sel = LISTED) => {
    const custom = native.customForms();
    if (!custom || !custom.names.length) return within(root, sel);
    return within(root, [sel, ...custom.names].join()).filter((e) => !localName(e).includes('-') || custom.has(e));
  };
  live('HTMLFormElement', 'elements', (f) => listed(getRootNode.call(f)).filter((e) => owner(e) === f && !(localName(e) === 'input' && typeOf(e) === 'image')), 'HTMLFormControlsCollection');
  live('HTMLFieldSetElement', 'elements', (f) => listed(f));
  live('HTMLDataListElement', 'options', (d) => within(d, 'option'));
  live('HTMLMapElement', 'areas', (m) => within(m, 'area'));
  accessor(g.HTMLFormElement.prototype, 'length', function () { return this.elements.length; });
  // E114-M3: "reset a form" (HTML §4.10.21.4): a cancelable `reset` event,
  // then the reset algorithm of each control it owns.
  // shortcut: an `<output>` has no default value override, so it stays as it
  // is; when a test list needs `output.defaultValue`.
  const resetting = new WeakSet();
  const method = getter('HTMLFormElement', 'method'), formMethod = getter('HTMLButtonElement', 'formMethod');
  const { checkValidity } = g.HTMLFormElement.prototype, barred = (e) => hasAttribute.call(e, 'readonly') || matches.call(e, ':disabled');
  // E154-M3: the controls of `form` that are not valid and whose `invalid` event no one
  // stopped; null when all are valid.
  const refused = (form) => {
    const custom = native.customForms();
    const bad = listed(getRootNode.call(form)).filter((e) => owner(e) === form
      && !(localName(e).includes('-') ? custom.valid(e) : barred(e) || checkValidity.call(e)));
    return bad.length ? bad.filter(tellInvalid) : null;
  };
  const tellInvalid = (e) => fire(e, Object.assign(new Event('invalid', { cancelable: true }), { __sf_trusted: true }));
  const FORM = {
    reset() {
      if (resetting.has(this)) return;
      resetting.add(this);
      try {
        const ev = new Event('reset', { bubbles: true, cancelable: true });
        ev.__sf_trusted = true;
        if (!fire(this, ev)) return;
        const own = listed(getRootNode.call(this), 'input,select,textarea').filter((e) => owner(e) === this);
        const custom = own.filter((e) => localName(e).includes('-'));
        for (const e of own) if (!custom.includes(e)) native.reset(e);
        for (const e of custom) native.customForms().reset(e);
      } finally { resetting.delete(this); }
    },
    submit() { if (connected(this)) native.submit(this); },
    requestSubmit(by) {
      if (by !== undefined && by !== null) {
        if (!(by instanceof HTMLElement && /^(input|button)$/.test(localName(by)) && /^(submit|image)$/.test(typeOf(by)))) {
          throw new TypeError('The submitter is not a submit button.');
        }
        if (owner(by) !== this) throw new g.DOMException('The submitter is not owned by this form.', 'NotFoundError');
      } else by = null;
      if (!connected(this)) return;
      if (submits(this, by)) native.submit(by || this);
    },
  };
  // E153-M9: whether `form`, submitted with the button `by` or null, makes a request.
  const SUBMITTING = new WeakSet(); // HTML's "firing submission events" flag
  const submits = (form, by) => {
    if (SUBMITTING.has(form)) return false;
    SUBMITTING.add(form);
    try {
      const unchecked = hasAttribute.call(form, 'novalidate') || (by && hasAttribute.call(by, 'formnovalidate'));
      if (!unchecked) {
        const told = refused(form);
        if (told) { if (told.length) focus.call(told[0]); return false; }
      }
      const ev = new SubmitEvent('submit', { bubbles: true, cancelable: true, submitter: by });
      ev.__sf_trusted = true;
      if (!fire(form, ev)) return false;
    } finally { SUBMITTING.delete(form); }
    const how = by && hasAttribute.call(by, 'formmethod') ? formMethod(by) : method(form);
    if (how !== 'dialog') return true;
    const box = closest.call(form, 'dialog');
    if (box) close(box, by && hasAttribute.call(by, 'value') ? valueOf(by) : undefined);
    return false;
  };
  Object.assign(FORM, {
    checkValidity() { return !refused(this); },
    reportValidity() { const told = refused(this); if (told && told.length) focus.call(told[0]); return !told; },
  });
  methods(g.HTMLFormElement.prototype, FORM);
  for (const k of ['Button', 'FieldSet', 'Input', 'Object', 'Output', 'Select', 'TextArea']) {
    methods(g['HTML' + k + 'Element'].prototype, {
      checkValidity() { return barred(this) || checkValidity.call(this) || (tellInvalid(this), false); },
      reportValidity() {
        if (barred(this) || checkValidity.call(this)) return true;
        if (tellInvalid(this)) focus.call(this);
        return false;
      },
    });
  }
  // E196-M2: one live object for each control.
  const VALIDITY = new WeakMap();
  for (const k of ['Button', 'FieldSet', 'Input', 'Object', 'Output', 'Select', 'TextArea']) {
    const { get } = first('HTML' + k + 'Element', 'validity');
    accessor(g['HTML' + k + 'Element'].prototype, 'validity', function () {
      let v = VALIDITY.get(this);
      if (!v) {
        const now = get.call(this);
        v = Object.create(g.ValidityState.prototype);
        for (const flag of Object.keys(now)) define(v, flag, { get: () => get.call(this)[flag], enumerable: true });
        VALIDITY.set(this, v);
      }
      return v;
    });
  }
  const LABELABLE = 'button,input:not([type=hidden i]),meter,output,progress,select,textarea';
  const controlOf = (l) => {
    const id = getAttribute.call(l, 'for');
    const custom = native.customForms();
    if (id === null) return listed(l, LABELABLE)[0] || null;
    const root = getRootNode.call(l), e = root.getElementById ? getElementById.call(root, id) : null;
    return e && (matches.call(e, LABELABLE) || (custom && custom.has(e))) ? e : null;
  };
  accessor(g.HTMLLabelElement.prototype, 'control', function () { return controlOf(this); });
  accessor(g.HTMLLabelElement.prototype, 'form', function () { const c = controlOf(this); return c && localName(c) in { meter: 0, progress: 0 } ? null : c && owner(c); });
  // E143-M1: a live NodeList, the same one each time.
  const LABELS = new WeakMap();
  const labels = function () {
    if (localName(this) === 'input' && typeOf(this) === 'hidden') return null;
    if (!LABELS.has(this)) {
      LABELS.set(this, collection(cached(this, () =>
        within(getRootNode.call(this), 'label').filter((l) => controlOf(l) === this)), 'NodeList'));
    }
    return LABELS.get(this);
  };
  for (const k of ['Button', 'Input', 'Meter', 'Output', 'Progress', 'Select', 'TextArea']) {
    if (g['HTML' + k + 'Element']) accessor(g['HTML' + k + 'Element'].prototype, 'labels', labels);
  }
  // `size`, `minLength`, `maxLength`: numbers with rules of their own.
  const limited = (iface, name, missing, min) => accessor(g[iface].prototype, name, function () {
    const n = integer(getAttribute.call(this, name.toLowerCase()));
    return n === null || n < min ? missing : n;
  }, function (v) {
    v |= 0;
    if (v < min) throw new g.DOMException('The value provided (' + v + ') is not allowed.', 'IndexSizeError');
    setAttribute.call(this, name.toLowerCase(), String(v));
  });
  limited('HTMLInputElement', 'size', 20, 1);
  limited('HTMLSelectElement', 'size', 0, 0);
  for (const k of ['HTMLInputElement', 'HTMLTextAreaElement']) { limited(k, 'minLength', -1, 0); limited(k, 'maxLength', -1, 0); }
  for (const k of ['HTMLInputElement', 'HTMLButtonElement']) {
    accessor(g[k].prototype, 'formAction', function () {
      const v = getAttribute.call(this, 'formaction');
      return new g.URL(v || '', v ? doc.baseURI : doc.URL).href;
    }, function (v) { setAttribute.call(this, 'formaction', String(v)); });
  }

  const Input = g.HTMLInputElement.prototype;
  accessor(Input, 'defaultValue', ...kinds.str('value'));
  accessor(Input, 'defaultChecked', ...kinds.bool('checked'));
  accessor(g.HTMLOptionElement.prototype, 'defaultSelected', ...kinds.bool('selected'));
  accessor(g.HTMLTextAreaElement.prototype, 'defaultValue', function () { return this.textContent; }, function (v) { this.textContent = v; });
  accessor(g.HTMLTextAreaElement.prototype, 'textLength', function () { return this.value.length; });
  accessor(g.HTMLOutputElement.prototype, 'value', function () { return this.textContent; }, function (v) { this.textContent = v; });
  accessor(Input, 'list', function () {
    const id = getAttribute.call(this, 'list'), root = this.getRootNode();
    const l = id && root.getElementById ? root.getElementById(id) : null;
    return l && l.localName === 'datalist' ? l : null;
  });
  // E114-M3: the flag is the control state, which `:indeterminate` reads.
  // shortcut: the box is painted unchecked (E108-M5).
  accessor(Input, 'indeterminate', function () { return native.indeterminate(this); }, function (v) { native.indeterminate(this, !!v); });

  // Values as numbers (HTML §4.10.5.1): [to number, from number, step unit, default step, step base].
  const DAY = 864e5, two = (n, w) => String(n).padStart(w || 2, '0');
  const date = (n) => { const d = new Date(n); return two(d.getUTCFullYear(), 4) + '-' + two(d.getUTCMonth() + 1) + '-' + two(d.getUTCDate()); };
  const time = (n) => {
    const s = Math.floor(n / 1e3) % 60, ms = n % 1e3;
    return two(Math.floor(n / 36e5)) + ':' + two(Math.floor(n / 6e4) % 60) + (s || ms ? ':' + two(s) + (ms ? '.' + two(ms, 3) : '') : '');
  };
  const utc = (v) => {
    const m = /^(\d{4,})-(\d\d)-(\d\d)$/.exec(v);
    const n = m ? Date.UTC(m[1], m[2] - 1, m[3]) : NaN;
    return m && date(n) === v ? n : NaN;
  };
  const clock = (v) => {
    const m = /^([01]\d|2[0-3]):([0-5]\d)(?::([0-5]\d)(?:\.(\d{1,3}))?)?$/.exec(v);
    return m ? m[1] * 36e5 + m[2] * 6e4 + (m[3] || 0) * 1e3 + Number((m[4] || '0').padEnd(3, '0')) : NaN;
  };
  const weekStart = (y) => { const j = Date.UTC(y, 0, 4); return j - ((new Date(j).getUTCDay() + 6) % 7) * DAY; };
  const float = (v) => (/^-?(\d+(\.\d+)?|\.\d+)(e[+-]?\d+)?$/i.test(v) ? Number(v) : NaN);
  const numeric = {
    number: [float, String, 1, 1, 0],
    range: [float, String, 1, 1, 0],
    date: [utc, date, DAY, 1, 0],
    month: [(v) => { const m = /^(\d{4,})-(0[1-9]|1[0-2])$/.exec(v); return m ? (m[1] - 1970) * 12 + (m[2] - 1) : NaN; },
      (n) => two(1970 + Math.floor(n / 12), 4) + '-' + two(((n % 12) + 12) % 12 + 1), 1, 1, 0],
    week: [(v) => { const m = /^(\d{4,})-W(0[1-9]|[1-4]\d|5[0-3])$/.exec(v); if (!m) return NaN; const n = weekStart(m[1]) + (m[2] - 1) * 7 * DAY; return n < weekStart(Number(m[1]) + 1) ? n : NaN; },
      (n) => { const y = new Date(n + 3 * DAY - ((new Date(n).getUTCDay() + 6) % 7) * DAY).getUTCFullYear(); return two(y, 4) + '-W' + two(Math.floor((n - weekStart(y)) / (7 * DAY)) + 1); }, 7 * DAY, 1, -2592e5],
    time: [clock, (n) => time(((n % DAY) + DAY) % DAY), 1e3, 60, 0],
    'datetime-local': [(v) => { const [d, t] = v.split(/[T ]/); return utc(d) + clock(t || ''); }, (n) => date(n) + 'T' + time(((n % DAY) + DAY) % DAY), 1e3, 60, 0],
  };
  const invalid = (m) => new g.DOMException(m, 'InvalidStateError');
  accessor(Input, 'valueAsNumber', function () { const t = numeric[typeOf(this)]; return t ? t[0](valueOf(this)) : NaN; }, function (v) {
    const t = numeric[typeOf(this)];
    v = Number(v);
    if (Math.abs(v) === Infinity) throw new TypeError('The value provided is infinite.');
    if (!t) throw invalid('This input element does not support Number values.');
    setValue(this, Number.isNaN(v) ? '' : t[1](v));
  });
  accessor(Input, 'valueAsDate', function () {
    const type = typeOf(this), t = numeric[type];
    const n = t && !/^(number|range|datetime-local)$/.test(type) ? t[0](valueOf(this)) : NaN;
    if (Number.isNaN(n)) return null;
    return new Date(type === 'month' ? Date.UTC(1970 + Math.floor(n / 12), ((n % 12) + 12) % 12) : n);
  }, function (v) {
    const type = typeOf(this);
    if (!numeric[type] || /^(number|range|datetime-local)$/.test(type)) throw invalid('This input element does not support Date values.');
    if (v !== null && !(v instanceof Date)) throw new TypeError('The provided value is not a Date.');
    if (v === null || Number.isNaN(v.getTime())) setValue(this, '');
    else setValue(this, numeric[type][1](type === 'month' ? (v.getUTCFullYear() - 1970) * 12 + v.getUTCMonth() : v.getTime()));
  });
  const stepBy = (e, by) => {
    const t = numeric[typeOf(e)];
    if (!t) throw invalid('This form element is not steppable.');
    const raw = getAttribute.call(e, 'step');
    if (raw !== null && raw.toLowerCase() === 'any') throw invalid('This form element does not have an allowed value step.');
    const step = (float(raw || '') > 0 ? float(raw) : t[3]) * t[2];
    const min = t[0](attr(e, 'min') || ''), max = t[0](attr(e, 'max') || ''), dflt = t[0](attr(e, 'value') || '');
    const base = !Number.isNaN(min) ? min : !Number.isNaN(dflt) ? dflt : t[4];
    if (min > max) return;
    const n = Number((((v) => (Number.isNaN(v) ? 0 : v))(t[0](valueOf(e)))).toPrecision(15));
    const on = (n - base) / step, whole = Math.abs(on - Math.round(on)) < 1e-9;
    let to = whole ? Math.round(on) + by : by > 0 ? Math.floor(on) + by : Math.ceil(on) + by;
    to = base + to * step;
    if (to < min) to = min;
    if (to > max) to = base + Math.floor((max - base) / step + 1e-9) * step;
    if ((by > 0 && to < n) || (by < 0 && to > n)) return;
    setValue(e, t[1](Number(to.toPrecision(15))));
  };
  methods(Input, {
    stepUp(n) { stepBy(this, n === undefined ? 1 : n | 0); },
    stepDown(n) { stepBy(this, -(n === undefined ? 1 : n | 0)); },
  });
  methods(g.HTMLSelectElement.prototype, {
    item(i) { return this.options[i >>> 0] || null; },
    namedItem(k) { return this.options.namedItem(k); },
    add(e, before) {
      const at = typeof before === 'number' ? this.options[before] : before;
      (at ? at.parentNode : this).insertBefore(e, at || null);
    },
    remove(i) {
      if (arguments.length === 0) return g.Element.prototype.remove.call(this);
      const o = this.options[i];
      if (o) o.remove();
    },
  });

  // --- Tables (HTML §4.9) ---
  const Table = g.HTMLTableElement.prototype;
  const SECTIONS = ['thead', 'tbody', 'tfoot'];
  const rowsOf = native.rows; // E146-M4
  live('HTMLTableElement', 'rows', rowsOf);
  live('HTMLTableElement', 'tBodies', (t) => kids(t, 'tbody'));
  live('HTMLTableSectionElement', 'rows', (s) => kids(s, 'tr'));
  live('HTMLTableRowElement', 'cells', (r) => kids(r, 'td', 'th'));
  const single = (name, tag, place) => {
    const names = tag === 'caption' ? [tag] : SECTIONS;
    accessor(Table, name, function () { return kids(this, tag)[0] || null; }, function (e) {
      // By name: an element of a frame's document is no instance here.
      if (e !== null && !(e && e.namespaceURI === 'http://www.w3.org/1999/xhtml'
        && names.includes(e.localName))) {
        throw new TypeError('Not a <' + names.join('>, <') + '> element.');
      }
      if (e && e.localName !== tag) throw new g.DOMException('Not a <' + tag + '> element.', 'HierarchyRequestError');
      const old = this[name];
      if (old && old !== e) old.remove();
      if (e) place(this, e);
    });
    const Name = name[0].toUpperCase() + name.slice(1);
    methods(Table, {
      ['create' + Name]() { if (!this[name]) place(this, create(tag)); return this[name]; },
      ['delete' + Name]() { if (this[name]) this[name].remove(); },
    });
  };
  single('caption', 'caption', (t, e) => t.insertBefore(e, t.firstChild));
  single('tHead', 'thead', (t, e) => t.insertBefore(e, items(t.children).find(
    (c) => !['caption', 'colgroup'].includes(c.localName) && c !== e) || null));
  single('tFoot', 'tfoot', (t, e) => t.appendChild(e));
  const range = () => new g.DOMException('The index is out of range.', 'IndexSizeError');
  const insertAt = (list, i, parent, tag) => {
    i = i === undefined ? -1 : i | 0;
    if (i < -1 || i > list.length) throw range();
    const e = create(tag), at = i < 0 ? undefined : list[i];
    (at ? at.parentNode : parent()).insertBefore(e, at || null);
    return e;
  };
  const deleteAt = (list, i) => {
    i |= 0;
    if (i < -1 || i >= list.length) throw range();
    const e = i < 0 ? list[list.length - 1] : list[i];
    if (e) e.remove();
  };
  methods(Table, {
    createTBody() { const b = create('tbody'), last = kids(this, 'tbody').pop(); this.insertBefore(b, last ? last.nextSibling : null); return b; },
    insertRow(i) {
      const rows = rowsOf(this);
      return insertAt(rows, i, () => (rows.length ? rows[rows.length - 1].parentNode : kids(this, 'tbody').pop() || this.createTBody()), 'tr');
    },
    deleteRow(i) { deleteAt(rowsOf(this), i); },
  });
  methods(g.HTMLTableSectionElement.prototype, {
    insertRow(i) { return insertAt(kids(this, 'tr'), i, () => this, 'tr'); },
    deleteRow(i) { deleteAt(kids(this, 'tr'), i); },
  });
  methods(g.HTMLTableRowElement.prototype, {
    insertCell(i) { return insertAt(kids(this, 'td', 'th'), i, () => this, 'td'); },
    deleteCell(i) { deleteAt(kids(this, 'td', 'th'), i); },
  });
  accessor(g.HTMLTableRowElement.prototype, 'rowIndex', function () {
    let t = this.parentNode;
    if (t instanceof g.HTMLTableSectionElement) t = t.parentNode;
    return t instanceof g.HTMLTableElement ? rowsOf(t).indexOf(this) : -1;
  });
  accessor(g.HTMLTableRowElement.prototype, 'sectionRowIndex', function () {
    const p = this.parentNode;
    return p && (SECTIONS.includes(p.localName) || p.localName === 'table') ? kids(p, 'tr').indexOf(this) : -1;
  });
  accessor(g.HTMLTableCellElement.prototype, 'cellIndex', function () { const r = this.parentNode; return r && r.localName === 'tr' ? kids(r, 'td', 'th').indexOf(this) : -1; });

  // --- <dialog> (HTML §4.11.4) ---
  // E108-M5: showModal() puts it in the top layer (`:modal`, the rest of the
  // page inert); Escape and, for closedby=any, a click outside it ask it to
  // close; the focus goes in on opening and back on closing.
  // shortcut: the cancel event of a close request is always cancelable (no
  // user activation gating).
  const RETURN = Symbol('returnValue'), MODAL = Symbol('modal'), BEFORE = Symbol('focused before');
  const task = (f) => g.setTimeout(f, 0);
  // One `toggle` task per element; a change before it runs updates it.
  const TOGGLING = new WeakMap();
  const queueToggle = (e, oldState, now, source = null) => {
    const was = TOGGLING.get(e);
    if (was) { was.newState = now; was.source = source; return; }
    const t = { oldState, newState: now, source };
    TOGGLING.set(e, t);
    task(() => {
      TOGGLING.delete(e);
      const ev = new ToggleEvent('toggle', t);
      ev.__sf_trusted = true; // E143-M1
      fire(e, ev);
    });
  };
  const OPENED = []; // open dialogs, the last opened last
  const CLOSED_BY = ['any', 'closerequest', 'none'];
  const closedBy = (d) => {
    const v = (getAttribute.call(d, 'closedby') || '').toLowerCase();
    return CLOSED_BY.includes(v) ? v : d[MODAL] ? 'closerequest' : 'none';
  };
  const flag = (d, k, value) => define(d, k, { value, writable: true, configurable: true });
  const open = (d, modal, source = null) => {
    if (hasAttribute.call(d, 'open')) {
      if (!!d[MODAL] === modal) return;
      throw invalid('The dialog is already open.');
    }
    if (modal && !connected(d)) throw invalid('The element is not in a Document.');
    if (modal && matches.call(d, ':popover-open')) throw invalid('The dialog is a showing popover.');
    if (!fire(d, new ToggleEvent('beforetoggle', { cancelable: true, oldState: 'closed', newState: 'open', source }))) return;
    if (hasAttribute.call(d, 'open') || (modal && !connected(d))) return;
    flag(d, MODAL, modal);
    setAttribute.call(d, 'open', '');
    queueToggle(d, 'closed', 'open', source);
    if (modal) native.topLayer(d, true);
    OPENED.push(d);
    flag(d, BEFORE, seenFrom(doc));
    hideUntil(nearest(d), false); // E154-M4
    focusDialog(d);
  };
  // E226-M4: dialogs and popovers move the focus without scrolling.
  const still = { preventScroll: true };
  // The dialog focusing steps: its autofocus element, else its first
  // focusable one, else the dialog itself.
  const focusDialog = (d) => {
    if (native.inert(d)) return;
    let to = hasAttribute.call(d, 'autofocus') ? d : null;
    if (!to) {
      const all = within(d, '*');
      to = all.find((e) => hasAttribute.call(e, 'autofocus') && focusable(e)) || all.find((e) => focusable(e) || delegate(e)) || d;
    }
    if (to === d) nativeFocus.call(d, still); else focus.call(to, still);
  };
  const close = (d, result, source = null) => {
    if (!hasAttribute.call(d, 'open')) return;
    fire(d, new ToggleEvent('beforetoggle', { oldState: 'open', newState: 'closed', source }));
    if (!hasAttribute.call(d, 'open')) return;
    queueToggle(d, 'open', 'closed', source);
    removeAttribute.call(d, 'open');
    if (d[MODAL]) native.topLayer(d, false);
    flag(d, MODAL, false);
    const i = OPENED.indexOf(d);
    if (i >= 0) OPENED.splice(i, 1);
    if (result !== undefined && result !== null) flag(d, RETURN, String(result));
    const before = d[BEFORE];
    flag(d, BEFORE, null);
    const now = seenFrom(doc);
    if (before && connected(before) && (now === doc.body || now === null || contains.call(d, now))) {
      focus.call(before, still);
    }
    task(() => fire(d, new Event('close')));
  };
  // A close request (Escape, a light dismiss, requestClose()): `cancel`, then close.
  const request = (d, result, source) => {
    if (fire(d, new Event('cancel', { cancelable: true }))) close(d, result, source);
  };
  methods(g.HTMLDialogElement.prototype, {
    show() { open(this, false); },
    showModal() { open(this, true); },
    close(v) { close(this, v); },
    // Only a dialog in a document can be asked.
    requestClose(v) { if (hasAttribute.call(this, 'open') && connected(this)) request(this, v); },
  });
  accessor(g.HTMLDialogElement.prototype, 'returnValue', function () { return this[RETURN] || ''; },
    function (v) { define(this, RETURN, { value: String(v), writable: true, configurable: true }); });
  accessor(g.HTMLDialogElement.prototype, 'closedBy', function () { return closedBy(this); },
    function (v) { setAttribute.call(this, 'closedby', String(v)); });
  // The open dialog opened last; one the parser opened is below those.
  const topmost = () => {
    const open = [...within(doc, 'dialog[open]')];
    open.sort((a, b) => OPENED.indexOf(a) - OPENED.indexOf(b));
    return open.pop() || null;
  };
  g.addEventListener('keydown', (e) => {
    if (!e.isTrusted || e.key !== 'Escape') return;
    task(() => {
      if (e.defaultPrevented) return;
      const p = shown().pop(), d = topmost();
      // (A dialog in the popover is above it.)
      if (p && !(d && d !== p && nearest(d) === p)) { hide(p, true); return; }
      if (d && closedBy(d) !== 'none') request(d);
    });
  });
  // Light dismiss: a press and a release both outside the topmost dialog,
  // when it is closedby=any.
  let pressed = null, pressedIn = null;
  const outside = (d, e) => !(e.target instanceof g.Node) || !contains.call(d, e.target);
  g.addEventListener('pointerdown', (e) => {
    const d = e.isTrusted && topmost();
    pressed = d && closedBy(d) === 'any' && outside(d, e) ? d : null;
    pressedIn = e.isTrusted && shown().length ? [under(e)] : null;
  }, true);
  g.addEventListener('pointerup', (e) => {
    const d = pressed;
    pressed = null;
    if (pressedIn && e.isTrusted && under(e) === pressedIn[0]) hideUntil(pressedIn[0], false);
    pressedIn = null;
    if (d && e.isTrusted && d === topmost() && outside(d, e)) request(d);
  }, true);

  // --- Popovers (HTML §6.12) and the buttons that open them (§4.10.6) --- E154-M4
  // The open `auto` and `hint` ones are a stack: one that opens closes those it is not
  // in, a press outside or Escape closes the last.
  const STACK = [], INVOKER = new WeakMap(), RESTORE = new WeakMap(), TARGET = new WeakMap(), CHANGING = new WeakSet();
  const isOpen = (e) => matches.call(e, ':popover-open');
  const shown = () => {
    for (let i = STACK.length - 1; i >= 0; i--) if (!isOpen(STACK[i])) STACK.splice(i, 1);
    return [...STACK];
  };
  const popoverType = (e) => typeOfPopover(getAttribute.call(e, 'popover'));
  const typeOfPopover = (v) => {
    if (v === null) return null;
    const low = v.toLowerCase();
    return low === '' || low === 'auto' ? 'auto' : low === 'hint' ? 'hint' : 'manual';
  };
  // What `e` is shown in: its slot, if one takes it.
  const slotOf = getter('Element', 'assignedSlot'), pathOf = g.Event.prototype.composedPath;
  const around = (e) => (nodeType(e) === 1 && slotOf(e)) || parentOf(e);
  // The last of the stack that holds `e` (or is it), itself or through the button that opened it.
  const nearest = (e, invoker, self) => {
    const all = shown();
    let best = -1;
    for (let start of [self ? e : around(e), invoker]) {
      for (const seen = new Set(); start && !seen.has(start); start = around(start)) {
        seen.add(start);
        const i = all.indexOf(start);
        if (i >= 0 && (self || start !== e)) { best = Math.max(best, i); break; }
      }
    }
    return best < 0 ? null : all[best];
  };
  const under = (ev) => {
    let at = pathOf.call(ev)[0];
    if (!(at instanceof g.Node)) at = null;
    // A press beside a modal dialog is one on its backdrop.
    const d = OPENED.filter((d) => d[MODAL] && connected(d) && hasAttribute.call(d, 'open')).pop();
    if (d) { let p = at; while (p && p !== d) p = around(p); if (!p) at = d; }
    if (!at) return null;
    const all = shown();
    let best = all.indexOf(nearest(at, null, true));
    for (let b = at; b; b = around(b)) {
      const t = nodeType(b) === 1 && (targetOf(b, 'popovertarget') || targetOf(b, 'commandfor'));
      if (t) { best = Math.max(best, all.indexOf(t)); break; }
    }
    return best < 0 ? null : all[best];
  };
  // Close those opened after `end` (null: all) that `which` lets.
  const hideUntil = (end, back, which = () => true) => {
    const all = shown();
    for (const p of all.slice(all.indexOf(end) + 1).reverse()) if (which(p) && isOpen(p)) hide(p, back);
  };
  const isHint = (p) => popoverType(p) === 'hint';
  // Whether `p` was opened in `e`, or in one that was.
  const inside = (e) => (p) => {
    while (p && p !== e) p = nearest(p, INVOKER.get(p));
    return !!p;
  };
  const failed = (m) => new DOMException(m, 'InvalidStateError');
  const ready = (e, want) => {
    if (popoverType(e) === null) throw new DOMException("Not supported on elements that do not have a valid value for the 'popover' attribute.", 'NotSupportedError');
    if (isOpen(e) !== want) return false;
    if (!connected(e)) throw failed('Invalid on disconnected popover elements.');
    if (!want && matches.call(e, ':modal')) throw failed('The dialog is open as a modal one.');
    return true;
  };
  const show = (e, invoker = null) => {
    if (!ready(e, false)) return;
    // Neither in one that opens or closes.
    for (let p = e; p; p = parentOf(p)) if (CHANGING.has(p)) throw failed('The popover is already being shown or hidden.');
    CHANGING.add(e);
    try {
      if (!fire(e, new ToggleEvent('beforetoggle', { cancelable: true, oldState: 'closed', newState: 'open', source: invoker }))) return;
      if (!ready(e, false)) return;
      const type = popoverType(e), before = seenFrom(doc);
      let first = false;
      if (type !== 'manual') {
        hideUntil(nearest(e, invoker), false, type === 'hint' ? isHint : undefined);
        if (popoverType(e) !== type) throw failed('The value of the popover attribute was changed while hiding the popover.');
        if (!ready(e, false)) return;
        first = !shown().length;
        STACK.push(e);
      }
      INVOKER.set(e, invoker);
      native.popover(e, true, invoker);
      const to = localName(e) === 'dialog' ? e : hasAttribute.call(e, 'autofocus') ? e : within(e, '[autofocus]').find(focusable);
      if (to) { if (localName(to) === 'dialog') focusDialog(to); else focus.call(to, still); }
      RESTORE.delete(e);
      if (first && before) RESTORE.set(e, before);
      queueToggle(e, 'closed', 'open', invoker);
    } finally { CHANGING.delete(e); }
  };
  const hide = (e, back, source = null, changed = false) => {
    if (changed ? !isOpen(e) : !ready(e, true)) return;
    if (STACK.includes(e)) hideUntil(e, back, isHint(e) ? isHint : (p) => !isHint(p) || inside(e)(p));
    const nested = CHANGING.has(e);
    CHANGING.add(e);
    try { fire(e, new ToggleEvent('beforetoggle', { oldState: 'open', newState: 'closed', source })); } finally { if (!nested) CHANGING.delete(e); }
    if (!isOpen(e) || !changed && popoverType(e) === null) return;
    const now = seenFrom(doc), before = RESTORE.get(e);
    const within = now && contains.call(e, now);
    native.popover(e, false);
    INVOKER.delete(e);
    RESTORE.delete(e);
    queueToggle(e, 'open', 'closed', source);
    if (back && before && connected(before) && (within || !now || now === doc.body)) focus.call(before, still);
    if (within) g.requestAnimationFrame(() => { const a = seenFrom(doc); if (a && contains.call(e, a) && !isOpen(e)) a.blur(); });
  };
  const sourceOf = (o) => {
    if (!o || typeof o !== 'object' || o.source === undefined) return null;
    if (!(o.source instanceof g.HTMLElement)) throw new TypeError("Failed to read the 'source' property: Failed to convert value to 'HTMLElement'.");
    return o.source;
  };
  methods(g.HTMLElement.prototype, {
    showPopover() { show(this, sourceOf(arguments[0])); },
    hidePopover() { hide(this, true); },
    togglePopover() {
      const o = arguments[0], force = typeof o === 'boolean' ? o : o && o.force;
      if (isOpen(this)) { if (force !== true) hide(this, true); } else if (force !== false) show(this, sourceOf(o));
      else if (popoverType(this) === null || !connected(this)) ready(this, false);
      return isOpen(this);
    },
  });
  accessor(g.HTMLElement.prototype, 'popover', function () { return popoverType(this); }, function (v) {
    if (v === null || v === undefined) removeAttribute.call(this, 'popover'); else setAttribute.call(this, 'popover', String(v));
  });
  // The element an attribute names: by its id, or the one a script gave.
  const targetOf = (e, name) => {
    if (!hasAttribute.call(e, name)) return null;
    const id = getAttribute.call(e, name), root = getRootNode.call(e), given = (TARGET.get(e) || {})[name];
    if (given && id === '') return getRootNode.call(given) === root ? given : null;
    return id && root.getElementById ? root.getElementById(id) : null;
  };
  const targets = (iface, prop, name) => accessor(g[iface].prototype, prop, function () { return targetOf(this, name); }, function (v) {
    if (v === null || v === undefined) { TARGET.delete(this); removeAttribute.call(this, name); return; }
    if (!(v instanceof g.Element)) throw new TypeError("Failed to set the '" + prop + "' property on '" + iface + "': Failed to convert value to 'Element'.");
    setAttribute.call(this, name, '');
    TARGET.set(this, { ...TARGET.get(this), [name]: v });
  });
  for (const iface of ['HTMLButtonElement', 'HTMLInputElement']) {
    targets(iface, 'popoverTargetElement', 'popovertarget');
    reflect(iface, { enumerated: 'popoverTargetAction=toggle|toggle|toggle|show|hide' });
  }
  targets('HTMLButtonElement', 'commandForElement', 'commandfor');
  const COMMANDS = ['toggle-popover', 'show-popover', 'hide-popover', 'show-modal', 'close', 'request-close'];
  const commandOf = (b) => {
    const v = getAttribute.call(b, 'command') || '', low = v.toLowerCase();
    return v.startsWith('--') ? v : COMMANDS.includes(low) ? low : '';
  };
  accessor(g.HTMLButtonElement.prototype, 'command', function () { return commandOf(this); }, function (v) { setAttribute.call(this, 'command', String(v)); });
  // What a click on button `b` does besides its form.
  const invoke = (b, target) => {
    // In a form it has to say that it is no submit button.
    if (owner(b) && (attr(b, 'type') || '').toLowerCase() !== 'button') return;
    const to = localName(b) === 'button' && targetOf(b, 'commandfor');
    if (to) {
      const command = commandOf(b), dialog = localName(to) === 'dialog' && connected(to), opened = hasAttribute.call(to, 'open');
      const popover = command.endsWith('-popover') && popoverType(to) !== null;
      if (!command.startsWith('--') && !(to instanceof HTMLElement && (command.endsWith('-popover') || dialog && command))) return;
      if (!fire(to, new g.CommandEvent('command', { command, source: b, cancelable: true }))) return;
      if (popover && popoverType(to) !== null && connected(to)) {
        if (isOpen(to)) { if (command !== 'show-popover') hide(to, true, b); } else if (command !== 'hide-popover') show(to, b);
      } else if (dialog && connected(to)) {
        const value = hasAttribute.call(b, 'value') ? getAttribute.call(b, 'value') : undefined;
        if (command === 'show-modal') { if (!opened && !isOpen(to)) open(to, true, b); } else if (!opened) return;
        else if (command === 'close') close(to, value, b);
        else if (command === 'request-close') request(to, value, b);
      }
      return;
    }
    const p = targetOf(b, 'popovertarget');
    if (!p || popoverType(p) === null || !connected(p)) return;
    if (b !== p && contains.call(b, p) && target instanceof Node && contains.call(p, target)) return;
    const how = (getAttribute.call(b, 'popovertargetaction') || '').toLowerCase();
    if (isOpen(p)) { if (how !== 'show') hide(p, true, b); } else if (how !== 'hide') show(p, b);
  };

  // --- <details> toggling (HTML §4.11.1) --- E108-M5
  // E143-M1: `opened` is undefined for one that came into a tree or got a
  // name. Of several open ones with a name, the one opened last stays, and one
  // that comes to an open one closes.
  const SEEN = new WeakSet(); // details whose `open` was told already
  const rivals = (d) =>
    (attr(d, 'name') ? within(getRootNode.call(d), 'details[open]').filter((x) => x !== d
      && attr(x, 'name') === attr(d, 'name')) : []);
  native.onElement((d, opened, name, was) => {
    if (name && name.toLowerCase() === 'popover') {
      if (typeOfPopover(was) !== popoverType(d)) hide(d, true, null, true);
      return;
    }
    if (opened === undefined) {
      if (!SEEN.has(d)) queueToggle(d, 'closed', 'open');
      SEEN.add(d);
      if (hasAttribute.call(d, 'open') && rivals(d).length) removeAttribute.call(d, 'open');
      return;
    }
    SEEN.add(d);
    queueToggle(d, opened ? 'closed' : 'open', opened ? 'open' : 'closed');
    if (opened) for (const x of rivals(d)) removeAttribute.call(x, 'open');
  });

  // --- Activation behaviour (DOM §2.9 dispatch, HTML §4.10) --- E108-M5
  // A script's click (click(), or dispatching a click MouseEvent) runs the
  // default action of the nearest element that has one; the window's own
  // clicks are run by the embedder.
  // shortcut: a link followed this way opens no new window and no
  // `download`; route those through the embedder when a page needs them.
  const parentOf = (e) => {
    const p = parentNode(e);
    return p && nodeType(p) === 11 && p instanceof g.ShadowRoot ? hostOf(p) : p;
  };
  const summaryOf = (d) => kids(d, 'summary')[0];
  const CHOICE = /^(checkbox|radio)$/, SUBMIT = /^(submit|image)$/;
  const PICKS = /^(color|date|datetime-local|file|month|time|week)$/;
  const activates = (e) => {
    if (!(e instanceof HTMLElement)) return false;
    switch (localName(e)) {
      case 'a': case 'area': return hasAttribute.call(e, 'href');
      case 'button': case 'label': return true;
      case 'input': { const t = typeOf(e); return CHOICE.test(t) || SUBMIT.test(t) || t === 'reset' || t === 'button' || PICKS.test(t); }
      case 'summary': { const d = parentNode(e); return !!d && nodeType(d) === 1 && localName(d) === 'details' && summaryOf(d) === e; }
      default: return false;
    }
  };
  const radios = (r) => {
    const name = attr(r, 'name'), form = owner(r);
    if (!name) return [r];
    return within(getRootNode.call(r), 'input[type=radio i]').filter((x) => attr(x, 'name') === name && owner(x) === form);
  };
  const disabledControl = (e) => matches.call(e, ':disabled') && /^(button|input|select|textarea)$/.test(localName(e));
  const INTERACTIVE = 'a[href],button,input,select,textarea,details,summary,[tabindex]';
  const act = (t, ev, target, saved) => {
    switch (localName(t)) {
      case 'input':
        if (PICKS.test(typeOf(t))) { native.activation(true); return; } // E195-M2: see `showPicker()`
        if (CHOICE.test(typeOf(t))) {
          if (connected(t) && (typeOf(t) === 'checkbox' || !saved[0])) {
            fire(t, new Event('input', { bubbles: true, composed: true }));
            fire(t, new Event('change', { bubbles: true }));
          }
          return;
        }
        // falls through: submit, image, reset
      case 'button': {
        const type = typeOf(t), form = owner(t);
        if (disabledControl(t)) return;
        if (form && SUBMIT.test(type)) FORM.requestSubmit.call(form, t);
        else if (form && type === 'reset') FORM.reset.call(form);
        else invoke(t, target);
        return;
      }
      case 'label': {
        const c = controlOf(t);
        const inside = target instanceof Node && within(t, INTERACTIVE).some((x) => contains.call(x, target));
        if (!c || inside || contains.call(c, target)) return;
        if (focusable(c)) focus.call(c); // E153-M3
        click(c);
        return;
      }
      case 'summary': {
        const d = parentNode(t);
        if (hasAttribute.call(d, 'open')) removeAttribute.call(d, 'open'); else setAttribute.call(d, 'open', '');
        return;
      }
      default: {
        if (hasAttribute.call(t, 'download')) return;
        const to = attr(t, 'target');
        if (!to || to.toLowerCase() === '_self') native.follow(hrefOf(t));
        else native.openIn(to, hrefOf(t)); // E143-M3
      }
    }
  };
  // E153-M9: what the user did, which the page let be. `submit`: at a button (or in it) or
  // with Enter in a text control; answers whether to make the request of the form.
  const LINE = { Home: 'backward lineboundary', End: 'forward lineboundary', ArrowUp: 'backward line', ArrowDown: 'forward line' };
  const { modify } = g.Selection.prototype, { getSelection } = g;
  native.onUser((what, at, key, shift) => {
    if (what === 'click') {
      let b = at;
      while (b && !(nodeType(b) === 1 && activates(b))) b = parentOf(b);
      if (!b || !/^(button|input)$/.test(localName(b)) || PICKS.test(typeOf(b)) || disabledControl(b)) return;
      invoke(b, at);
      return;
    }
    if (what === 'submit') {
      const t = closest.call(at, 'button,input'), form = t && owner(t);
      if (!form) return false;
      if (typeOf(t) === 'reset') { FORM.reset.call(form); return false; }
      if (SUBMIT.test(typeOf(t))) return submits(form, t);
      const first = within(getRootNode.call(form), 'button,input').find((e) => owner(e) === form && SUBMIT.test(typeOf(e)));
      if (!first) return submits(form, null);
      if (!disabledControl(first)) click(first); // which submits
      return false;
    }
    if (localName(at) === 'input' && typeOf(at) === 'number') {
      const by = { ArrowUp: 1, ArrowDown: -1 }[key], was = valueOf(at);
      if (!by || matches.call(at, ':disabled,:read-only')) return;
      // E193-M3: a listener may refuse it, or take the document away.
      const ask = new InputEvent('beforeinput', { bubbles: true, cancelable: true, composed: true });
      if (!fire(at, ask) || !connected(at) || !at.ownerDocument.defaultView) return;
      const any = (attr(at, 'step') || '').toLowerCase() === 'any';
      if (any) setValue(at, String((Number(was) || 0) + by)); else stepBy(at, by);
      if (valueOf(at) === was) return;
      fire(at, new Event('input', { bubbles: true, composed: true }));
      fire(at, new Event('change', { bubbles: true }));
    } else if (key in LINE && !/^(input|textarea|select)$/.test(localName(at)) && at.isContentEditable) {
      modify.call(getSelection(), shift ? 'extend' : 'move', ...LINE[key].split(' '));
    }
  });
  // Taken now: a worker's scope deletes the window's interfaces.
  const { MouseEvent, Node, HTMLElement, Event, InputEvent, ToggleEvent, SubmitEvent } = g;
  const eventType = getter('Event', 'type'), bubbles = getter('Event', 'bubbles');
  const prevented = getter('Event', 'defaultPrevented');
  const activated = (target, ev, run) => {
    let t = null;
    if (ev instanceof MouseEvent && eventType(ev) === 'click' && !ev.isTrusted && target instanceof Node) {
      for (let e = target; e; e = bubbles(ev) ? parentOf(e) : null) if (activates(e)) { t = e; break; }
    }
    if (!t) return run();
    // Legacy pre-activation: a checkbox flips, a radio checks, before listeners run.
    let saved = null;
    if (localName(t) === 'input' && CHOICE.test(typeOf(t))) {
      saved = [checked(t), native.indeterminate(t), radios(t).filter(checked)];
      if (typeOf(t) === 'checkbox') { setChecked(t, !saved[0]); native.indeterminate(t, false); } else {
        for (const x of saved[2]) setChecked(x, false);
        setChecked(t, true);
      }
    }
    const ok = run();
    if (prevented(ev)) {
      if (saved) {
        if (typeOf(t) === 'radio') {
          setChecked(t, false);
          for (const x of saved[2]) setChecked(x, true);
        } else { setChecked(t, saved[0]); native.indeterminate(t, saved[1]); }
      }
    } else act(t, ev, target, saved);
    return ok;
  };
  const dispatchEvent = g.EventTarget.prototype.dispatchEvent;
  const fire = (target, ev) => activated(target, ev, () => dispatchEvent.call(target, ev));
  methods(g.EventTarget.prototype, { dispatchEvent(ev) { return fire(this || g, ev); } });
  // E232-M1: a window has the same ones.
  for (const k of ['addEventListener', 'removeEventListener', 'dispatchEvent']) define(g, k, { value: g.EventTarget.prototype[k], writable: true, enumerable: true, configurable: true });
  const CLICKING = new WeakSet(); // HTML's "click in progress flag"
  const click = (e) => {
    if (disabledControl(e) || CLICKING.has(e)) return;
    CLICKING.add(e);
    try {
      fire(e, new g.PointerEvent('click', { pointerId: -1, bubbles: true, cancelable: true, composed: true, view: g }));
    } finally { CLICKING.delete(e); }
  };
  methods(HTMLElement.prototype, { click() { click(this); } });

  // --- Focus (HTML §6.6.3) --- E108-M5
  // focus() moves the focus only to a focusable area that is being rendered;
  // a host whose shadow root delegates the focus passes it to the first one
  // inside.
  // (The order of the Tab key is `Page::tab_order`.)
  const FOCUSABLE = 'a[href],area[href],button,input:not([type=hidden i]),select,textarea,iframe,[tabindex],[contenteditable]:not([contenteditable=false i])';
  const nativeFocus = g.HTMLElement.prototype.focus, { attachShadow } = g.Element.prototype;
  const up = (e) => { const p = parentOf(e); return p && nodeType(p) === 1 ? p : null; };
  const rendered = (e) => {
    if (localName(e) === 'area') return true;
    if (g.getComputedStyle(e).display === 'contents') { const p = up(e); return !p || rendered(p); }
    // E235-M2: what is in a canvas stands for what is drawn there (HTML "being rendered").
    const canvas = up(e) && up(e).closest('canvas');
    if (canvas) return rendered(canvas);
    return native.boxes(e).length > 0 && g.getComputedStyle(e).visibility !== 'hidden';
  };
  const focusable = (e) => connected(e) && !matches.call(e, ':disabled') && !native.inert(e)
    && (matches.call(e, FOCUSABLE) || (localName(e) === 'summary' && activates(e))) && rendered(e);
  // E232-M2: `moveBefore()`: what has the focus keeps it, until it turns out that it cannot
  // have it where it is now.
  // E232-M1: in any document; here `connected` is what is in that of the page.
  const rootOf = g.Node.prototype.getRootNode;
  accessor(g.Node.prototype, 'isConnected', function () {
    return connected(this) || nodeType(rootOf.call(this, { composed: true })) === 9;
  });
  for (const C of [g.Document, g.DocumentFragment, g.Element]) methods(C.prototype, {
    moveBefore(node, child) {
      native.moveBefore(this, ...arguments);
      const now = focused.call(doc);
      if (now && now !== doc.body && node.contains(now)) g.setTimeout(() => { if (focused.call(doc) === now && !focusable(now)) now.blur(); }, 0);
    },
  });
  const delegate = (host) => {
    const root = native.delegating(host);
    if (!root) return null;
    const all = [...within(root, '[autofocus]'), ...within(root, '*')]; // E194-M2
    for (const e of all) {
      const to = delegate(e) || (focusable(e) ? e : null);
      if (to) return to;
    }
    return null;
  };
  let early = []; // the shadow roots made until the document is parsed
  methods(g.Element.prototype, {
    attachShadow(o) {
      const root = attachShadow.call(this, o);
      if (early) early.push(root);
      return root;
    },
  });
  if (g.ShadowRoot) accessor(g.ShadowRoot.prototype, 'delegatesFocus', function () { return native.delegating(this.host) === this; });
  // E230-M1
  for (const k of g.ShadowRoot ? ['clonable', 'serializable'] : []) accessor(g.ShadowRoot.prototype, k, function () { return native.shadowFlag(this, k); });
  for (const C of g.ShadowRoot ? [g.Element, g.ShadowRoot] : []) methods(C.prototype, { getHTML(options) {
    const { serializableShadowRoots = false, shadowRoots = [] } = options || {}, roots = [...shadowRoots];
    if (!roots.every((r) => r instanceof g.ShadowRoot)) throw new TypeError("Failed to execute 'getHTML': not a ShadowRoot");
    return native.getHTML(this, serializableShadowRoots, ...roots);
  } });
  define(g.Document, 'parseHTMLUnsafe', { value: { parseHTMLUnsafe(html) { return native.parseUnsafe(html); } }.parseHTMLUnsafe, writable: true, enumerable: true, configurable: true });
  const focus = function focus() {
    let t = this;
    // E108-M6: a host that delegates the focus is not focused itself, whatever
    // its tabindex (HTML "focus delegate").
    if (native.delegating(t)) {
      for (let e = seenFrom(doc); e; e = up(e)) if (e === t) return; // the focus is inside already
      t = delegate(t);
    } else if (localName(t) === 'label' && !focusable(t)) {
      const c = controlOf(t); // a label passes the focus to its control
      t = c && focusable(c) ? c : null;
    } else if (!focusable(t)) t = null;
    if (t) nativeFocus.call(t, arguments[0]);
  };
  for (const k of ['HTMLElement', 'SVGElement', 'MathMLElement']) if (g[k]) methods(g[k].prototype, { focus });
  // `activeElement`: the focused element as seen from a tree, its host when
  // it is in a shadow tree below (DOM "retarget").
  const focused = Object.getOwnPropertyDescriptor(g.Document.prototype, 'activeElement').get;
  const seenFrom = (root) => {
    let n = focused.call(root.nodeType === 9 ? root : root.ownerDocument);
    while (n && n.getRootNode() !== root) {
      const r = n.getRootNode();
      n = r.nodeType === 11 && r.host ? r.host : null;
    }
    return n;
  };
  accessor(g.Document.prototype, 'activeElement', function () { return seenFrom(this); });
  if (g.ShadowRoot) accessor(g.ShadowRoot.prototype, 'activeElement', function () { return seenFrom(this); });
  // Autofocus (HTML §6.6.7): once parsed, the first [autofocus] element that
  // can take the focus, unless something has it.
  // shortcut: an element inserted later is no candidate, nor one in a declarative
  // shadow tree.
  const sameOriginUp = () => {
    try {
      for (let w = g; w.parent !== w; w = w.parent) if (w.parent.location.origin !== g.location.origin) return false;
      return true;
    } catch (e) { return false; }
  };
  doc.addEventListener('DOMContentLoaded', () => task(() => {
    const roots = [doc, ...early || []]; // E153-M8
    early = null;
    if ((doc.activeElement && doc.activeElement !== doc.body) || !sameOriginUp()) return;
    const e = roots.flatMap((r) => within(r, '[autofocus]')).find(focusable);
    if (e) focus.call(e);
  }));

  // --- `dataset` (HTML §3.2.6.6) --- E143-M1
  {
    const DATASET = new WeakMap();
    const attrOf = (k) =>
      (typeof k === 'string' && !/-[a-z]/.test(k)
        ? 'data-' + k.replace(/[A-Z]/g, (c) => '-' + c.toLowerCase()) : null);
    const read = (e, k) =>
      { const n = attrOf(k); return n === null ? null : getAttribute.call(e, n); };
    const names = (e) =>
      e.getAttributeNames().filter((n) => n.startsWith('data-') && !/[A-Z]/.test(n))
      .map((n) => n.slice(5).replace(/-([a-z])/g, (_, c) => c.toUpperCase()));
    const dataset = (e) => new Proxy(Object.create(g.DOMStringMap.prototype), {
      get(t, k, r) { const v = read(e, k); return v === null ? Reflect.get(t, k, r) : v; },
      has(t, k) { return read(e, k) !== null || Reflect.has(t, k); },
      set(t, k, v, r) {
        if (typeof k !== 'string') return Reflect.set(t, k, v, r);
        const n = attrOf(k);
        if (n === null) throw new g.DOMException("'" + k + "' is not a valid property name.",
          'SyntaxError');
        setAttribute.call(e, n, String(v));
        return true;
      },
      deleteProperty(t, k) {
        if (read(e, k) === null) return Reflect.deleteProperty(t, k);
        removeAttribute.call(e, attrOf(k));
        return true;
      },
      ownKeys(t) { return names(e).concat(Reflect.ownKeys(t)); },
      getOwnPropertyDescriptor(t, k) {
        const v = read(e, k);
        return v === null ? Reflect.getOwnPropertyDescriptor(t, k) : { value: v, writable: true,
          enumerable: true, configurable: true };
      },
    });
    for (const k of ['HTMLElement', 'SVGElement', 'MathMLElement']) {
      accessor(g[k].prototype, 'dataset', function () {
        if (!DATASET.has(this)) DATASET.set(this, dataset(this));
        return DATASET.get(this);
      });
    }
  }

  // --- Named and indexed members of forms and selects --- E143-M1
  // `form[0]`, `form.email`, `select[0]`: read after the element's own
  // interface and before `HTMLElement`, through its prototype.
  // shortcut: a control named like a member of HTMLFormElement (`action`)
  // does not hide it, as it does in browsers.
  const below = (iface, get, set) => {
    const P = g[iface].prototype, up = Object.getPrototypeOf(P);
    Object.setPrototypeOf(P, new Proxy(up, {
      get(t, k, e) {
        // (No prototype made from it, nor an element whose constructor has not run.)
        const v = typeof k === 'string' && e instanceof g[iface] && native.isNode(e)
          ? get(e, k) : undefined;
        return v === undefined ? Reflect.get(t, k, e) : v;
      },
      has: Reflect.has,
      set(t, k, v, e) {
        return (set && native.isNode(e) && set(e, k, v)) || Reflect.set(t, k, v, e);
      },
    }));
  };
  // The controls with one name, or one of them (HTML §4.10.3, §2.6.4.2).
  const RADIOS = new WeakMap();
  const group = (list, k) => list().filter((e) => e.id === k || getAttribute.call(e, 'name') === k);
  const controls = (key, list, k) => {
    const found = k === '' ? [] : group(list, k);
    if (found.length < 2) return found[0];
    if (!RADIOS.has(key)) RADIOS.set(key, new Map());
    const made = RADIOS.get(key);
    if (!made.has(k)) made.set(k, collection(() => group(list, k), 'RadioNodeList'));
    return made.get(k);
  };
  const ticked = (l) => items(l).filter((e) => localName(e) === 'input' && typeOf(e) === 'radio');
  accessor(g.RadioNodeList.prototype, 'value',
    function () { const r = ticked(this).find(checked); return r ? valueOf(r) : ''; },
    function (v) { const r = ticked(this).find((e) => valueOf(e) === String(v));
      if (r) setChecked(r, true); });
  below('HTMLFormElement', (f, k) => {
    if (index(k) >= 0) return items(f.elements)[index(k)];
    if (k in g.HTMLElement.prototype) return undefined;
    return controls(f, () => items(f.elements), k)
      || within(f, 'img').find((e) => e.id === k || e.name === k);
  });
  define(g.HTMLFormElement.prototype, Symbol.iterator,
    { value: function () { return items(this.elements)[Symbol.iterator](); }, writable: true,
      configurable: true });
  methods(g.HTMLFormControlsCollection.prototype,
    { namedItem(k) { return need(arguments, native.namedItem(this, String(k)) || null); } });
  below('HTMLSelectElement', (s, k) => (index(k) >= 0 ? s.options[k] : undefined),
    (s, k, v) => index(k) >= 0 && ((s.options[k] = v), true));
  define(g.HTMLSelectElement.prototype, Symbol.iterator, {
    value: function () { return this.options[Symbol.iterator](); },
    writable: true, configurable: true,
  });

  // --- Element leftovers ---
  // E143-M1
  for (const n of ['HTMLAnchorElement', 'HTMLAreaElement']) {
    const href = Object.getOwnPropertyDescriptor(g[n].prototype, 'href').get;
    methods(g[n].prototype, {
      toString() {
        if (!(this instanceof g[n])) throw new TypeError('Illegal invocation');
        return href.call(this);
      },
    });
  }
  accessor(g.HTMLTitleElement.prototype, 'text',
    function () { return [...this.childNodes].map((c) =>
      (c.nodeType === 3 ? c.data : '')).join(''); },
    function (v) { this.textContent = String(v); });
  for (const [k, type] of [['HTMLTextAreaElement', 'textarea'],
    ['HTMLFieldSetElement', 'fieldset'], ['HTMLOutputElement', 'output']]) {
    accessor(g[k].prototype, 'type', () => type);
  }
  accessor(g.HTMLStyleElement.prototype, 'disabled',
    function () { return !!this.sheet && this.sheet.disabled; },
    function (v) { if (this.sheet) this.sheet.disabled = !!v; });
  // Numbers of `<progress>` (HTML §4.10.13) and `<meter>` (§4.10.14).
  const num = (e, attr, d) =>
    { const n = parseFloat(getAttribute.call(e, attr)); return Number.isFinite(n) ? n : d; };
  const clamp = (n, lo, hi) => Math.max(lo, Math.min(hi, n));
  const setNum = (attr) => function (v) {
    v = Number(v);
    if (!Number.isFinite(v)) throw new TypeError('The provided double value is non-finite.');
    setAttribute.call(this, attr, String(v));
  };
  const Progress = g.HTMLProgressElement.prototype, Meter = g.HTMLMeterElement.prototype;
  accessor(Progress, 'max', function () { const n = num(this, 'max', 1); return n > 0 ? n : 1; },
    setNum('max'));
  accessor(Progress, 'value', function () { return clamp(num(this, 'value', 0), 0, this.max); },
    setNum('value'));
  accessor(Progress, 'position',
    function () { return hasAttribute.call(this, 'value') ? this.value / this.max : -1; });
  const meter = {
    min: (e) => num(e, 'min', 0),
    max: (e) => Math.max(num(e, 'max', 1), e.min),
    value: (e) => clamp(num(e, 'value', 0), e.min, e.max),
    low: (e) => clamp(num(e, 'low', e.min), e.min, e.max),
    high: (e) => clamp(num(e, 'high', e.max), e.low, e.max),
    optimum: (e) => clamp(num(e, 'optimum', (e.min + e.max) / 2), e.min, e.max),
  };
  for (const k of Object.keys(meter)) accessor(Meter, k, function () { return meter[k](this); },
    setNum(k));
  accessor(g.HTMLElement.prototype, 'outerText', function () { return this.innerText; }, function (v) {
    if (!this.parentNode) throw new g.DOMException('The element has no parent.', 'NoModificationAllowedError');
    this.replaceWith(String(v));
  });
  accessor(g.HTMLElement.prototype, 'translate', function () {
    for (let e = this; e && e.nodeType === 1; e = e.parentNode) {
      const v = getAttribute.call(e, 'translate');
      if (v === '' || /^yes$/i.test(v)) return true;
      if (/^no$/i.test(v)) return false;
    }
    return true;
  }, function (v) { setAttribute.call(this, 'translate', v ? 'yes' : 'no'); });
  accessor(g.HTMLElement.prototype, 'spellcheck', function () {
    const v = this.closest('[spellcheck]');
    return !v || !/^false$/i.test(getAttribute.call(v, 'spellcheck'));
  }, function (v) { setAttribute.call(this, 'spellcheck', String(!!v)); });
  accessor(g.Element.prototype, 'slot', ...kinds.str('slot'));
  tokenList(g.Element.prototype, 'part', 'part');
  methods(g.Element.prototype, {
    checkVisibility(o) {
      o = o || {};
      if (!this.isConnected || !this.getClientRects().length) return false;
      const s = g.getComputedStyle(this);
      if ((o.visibilityProperty || o.checkVisibilityCSS) && s.visibility !== 'visible') return false;
      for (let e = this; (o.opacityProperty || o.checkOpacity) && e; e = e.parentElement) if (g.getComputedStyle(e).opacity === '0') return false;
      return true;
    },
  });

  // --- Iteration of the Rust-side pair lists ---
  const Params = g.URLSearchParams.prototype;
  // E147-M7: an iterator goes over the pairs as they are when it comes to them.
  const Pairs = Object.setPrototypeOf({
    next() {
      const pair = this[PAIRS] && native.param(this[PAIRS], this[AT]++);
      if (!pair) return this[PAIRS] = null, { value: undefined, done: true };
      return { value: this[PICK] === undefined ? pair : pair[this[PICK]], done: false };
    },
  }, Object.getPrototypeOf(Object.getPrototypeOf([].values())));
  define(Pairs, Symbol.toStringTag, { value: 'URLSearchParams Iterator', configurable: true });
  const PAIRS = Symbol('pairs'), AT = Symbol('at'), PICK = Symbol('pick');
  const over = (params, pick) => {
    native.param(params, 0); // throws for anything else
    return Object.create(Pairs, {
      [PAIRS]: { value: params, writable: true },
      [AT]: { value: 0, writable: true },
      [PICK]: { value: pick },
    });
  };
  methods(Params, {
    entries() { return over(this); },
    keys() { return over(this, 0); },
    values() { return over(this, 1); },
  });
  define(Params, Symbol.iterator, { value: Params.entries, writable: true, configurable: true });
  // E232-M1: no interface object is enumerable.
  for (const [k, d] of Object.entries(Object.getOwnPropertyDescriptors(g))) {
    if (d.enumerable && d.configurable && k[0] >= 'A' && k[0] <= 'Z') define(g, k, { enumerable: false });
  }
  return { collection, cached, index }; // for `options.js`
})
