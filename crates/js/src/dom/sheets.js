// E108-M3: the live CSSOM: `document.styleSheets`, `style.sheet`, the
// `CSSStyleSheet` / `CSSRule` interfaces, `adoptedStyleSheets`, and `el.style`
// as one object per element with its indices. A sheet keeps its rules here;
// a change is written back (`native.commit`) as the sheet's text, which is
// what the page is styled with from then on.
(function (native) {
  'use strict';
  const g = globalThis;
  if (!g.Document || !g.HTMLElement) return; // a worker
  const { DOMException } = g;
  const KEY = Symbol('cssom');
  // E146-M4: kept: a literal is compiled each time it is reached.
  const INDEX = /^(0|[1-9]\d*)$/;
  const index = (k) => (typeof k === 'string' && INDEX.test(k) ? +k : -1);
  const syntax = (m) => new DOMException(m, 'SyntaxError');
  const define = (o, props) => {
    for (const [k, d] of Object.entries(Object.getOwnPropertyDescriptors(props))) {
      Object.defineProperty(o, k, { ...d, enumerable: true, configurable: true });
    }
  };

  // --- `CSSStyleDeclaration` with indices, one per element / rule ---
  function wrapDecl(t) {
    const bound = new Map();
    return new Proxy(t, {
      get(t, k) {
        const i = index(k);
        if (i >= 0) return i < t.length ? t.item(i) : undefined;
        const v = Reflect.get(t, k, t);
        if (typeof v !== 'function' || k === 'constructor') return v;
        let b = bound.get(k);
        if (!b || b.f !== v) bound.set(k, (b = { f: v, w: v.bind(t) }));
        return b.w;
      },
      set(t, k, v) { return index(k) >= 0 ? true : Reflect.set(t, k, v, t); },
      has(t, k) { const i = index(k); return i >= 0 ? i < t.length : Reflect.has(t, k); },
      ownKeys(t) { return [...Array.from({ length: t.length }, (_, i) => String(i)), ...Reflect.ownKeys(t)]; },
      getOwnPropertyDescriptor(t, k) {
        const i = index(k);
        if (i >= 0) return i < t.length ? { value: t.item(i), writable: false, enumerable: true, configurable: true } : undefined;
        return Reflect.getOwnPropertyDescriptor(t, k);
      },
    });
  }
  const styles = new WeakMap();
  for (const P of [g.HTMLElement, g.SVGElement, g.MathMLElement]) {
    const d = P && Object.getOwnPropertyDescriptor(P.prototype, 'style');
    if (!d || !d.get) continue;
    Object.defineProperty(P.prototype, 'style', {
      get() {
        let s = styles.get(this);
        if (!s) styles.set(this, (s = wrapDecl(d.get.call(this))));
        return s;
      },
      set: d.set, enumerable: d.enumerable, configurable: true,
    });
  }

  // --- reading sheets: top-level rules of a text ---
  // (E171-M2: in Rust; `selector`: `div>p,a` → `div > p, a`, as browsers keep it.)
  const { strip, selector } = native;
  function scan(css) {
    const f = native.scan(css), out = [];
    for (let i = 0; i < f.length; i += 2) out.push({ prelude: f[i], body: f[i + 1] });
    return out;
  }
  const media = (text) => strip(text).replace(/\(\s*([\w-]+)\s*:\s*/g, '($1: ').replace(/\s+\)/g, ')');
  let probeEl = null;
  const probe = () => probeEl || (probeEl = g.document.createElement('div'));
  // Chrome's pseudo-elements: the ones matches() does not take are left out
  // of the check (a rule with one is kept, even when nothing draws it).
  const PSEUDO_ELEMENTS = /::(before|after|marker|placeholder|selection|first-line|first-letter|backdrop|file-selector-button|cue|grammar-error|spelling-error|target-text|details-content|scroll-marker|scroll-marker-group|scroll-button|column|checkmark|picker-icon|search-text|-webkit-[\w-]+|view-transition[\w-]*|highlight|part|slotted|picker)(\([^)]*\))?/gi;
  const UNKNOWN = /::(scroll-marker|scroll-marker-group|scroll-button|column|view-transition[\w-]*|picker)(?![\w-])(\([^)]*\))?/gi;
  // E222-M2: the pseudo-elements of highlights are at the end, and only `::highlight()` has a name.
  const HIGHLIGHTS = /::(selection|target-text|spelling-error|grammar-error|highlight)(?![\w-])(\([^)]*\))?/gi;
  const NAMED = /^\(\s*(--|-?([a-z_]|[^\0-\x7f]|\\.))([\w-]|[^\0-\x7f]|\\.)*\s*\)$/i;
  function highlightsRight(text) {
    for (const m of text.matchAll(HIGHLIGHTS)) {
      const named = m[1].toLowerCase() === 'highlight';
      if (named ? !NAMED.test(m[2] || '') : m[2]) return false;
      if (!/^(:window-inactive)?\s*(,|$)/i.test(text.slice(m.index + m[0].length))) return false;
      if (/::(before|after|marker|placeholder)$/i.test(text.slice(0, m.index))) return false;
    }
    return true;
  }
  function validSelector(text) {
    if (!text || !highlightsRight(text)) return false;
    // E229-M1: what may follow these the engine knows.
    const bare = text.replace(/::(part|slotted)(?![\w-])/i.test(text) ? UNKNOWN : PSEUDO_ELEMENTS, '');
    const plain = bare === text ? text : bare.replace(/(^|[\s,>+~(])(?=$|[\s,>+~)])/g, '$1*');
    try { probe().matches(plain); return true; } catch (e) { return !(e instanceof DOMException) && e.name !== 'SyntaxError'; }
  }
  // E205-M3: right in a `@scope` it can begin with a combinator.
  const inScope = (rule) => { while (rule && !(rule instanceof CSSScopeRule)) rule = rule._parent; return !!rule; };
  const validIn = (parent, text) => validSelector(/^\s*[>+~]/.test(text) && inScope(parent) ? ':scope ' + text : text);
  const quoteUrl = (s) => {
    const m = /^url\(\s*(['"]?)(.*?)\1\s*\)/.exec(s) || /^(['"])(.*?)\1/.exec(s);
    return m ? { url: m[2], rest: s.slice(m[0].length).trim() } : null;
  };

  // --- rules ---
  class CSSRule {
    constructor(k) { if (k !== KEY) throw new TypeError('Illegal constructor'); }
    get type() { return 0; }
    get cssText() { return this._css(); }
    set cssText(v) {}
    get parentRule() { return this._parent || null; }
    get parentStyleSheet() { return this._sheet || null; }
    _changed() { if (this._sheet) this._sheet._changedIn(this); }
  }
  const TYPES = { STYLE_RULE: 1, CHARSET_RULE: 2, IMPORT_RULE: 3, MEDIA_RULE: 4, FONT_FACE_RULE: 5, PAGE_RULE: 6, KEYFRAMES_RULE: 7, KEYFRAME_RULE: 8, MARGIN_RULE: 9, NAMESPACE_RULE: 10, COUNTER_STYLE_RULE: 11, SUPPORTS_RULE: 12, FONT_FEATURE_VALUES_RULE: 14 };
  for (const [k, v] of Object.entries(TYPES)) {
    Object.defineProperty(CSSRule, k, { value: v, enumerable: true });
    Object.defineProperty(CSSRule.prototype, k, { value: v, enumerable: true });
  }
  // A rule with declarations: its `style` reads and writes `_text`.
  const withStyle = (C) => define(C.prototype, {
    get style() { return this._style || (this._style = wrapDecl(native.style(this))); },
    set style(v) { this.style.cssText = String(v); },
  });
  // E154-M5: made once for a text: a page may read the `cssText` of all its rules often.
  const block = (r) => {
    if (r._blockOf !== r._text) {
      const d = native.block(r._text, r.type === 5);
      r._block = d ? ' ' + d + ' ' : ' ';
      r._blockOf = r._text;
    }
    return r._block;
  };

  class CSSStyleRule extends CSSRule {
    get type() { return 1; }
    get selectorText() { return this._selector; }
    set selectorText(v) {
      v = String(v);
      if (validIn(this._parent, v)) { this._selector = selector(v); this._changed(); }
    }
    _css() { return this._selector + ' {' + block(this) + '}'; }
  }
  withStyle(CSSStyleRule);

  class CSSRuleList {
    constructor(k) { if (k !== KEY) throw new TypeError('Illegal constructor'); }
    get length() { return this._rules.length; }
    item(i) { return this._rules[i >>> 0] || null; }
    [Symbol.iterator]() { return this._rules[Symbol.iterator](); }
  }
  function ruleList(rules) {
    const list = new CSSRuleList(KEY);
    Object.defineProperty(list, '_rules', { value: rules });
    return new Proxy(list, {
      get(t, k) { const i = index(k); return i >= 0 ? rules[i] : Reflect.get(t, k, t); },
      has(t, k) { const i = index(k); return i >= 0 ? i < rules.length : Reflect.has(t, k); },
      ownKeys(t) { return [...rules.map((_, i) => String(i)), ...Reflect.ownKeys(t)]; },
      getOwnPropertyDescriptor(t, k) {
        const i = index(k);
        if (i >= 0) return i < rules.length ? { value: rules[i], writable: false, enumerable: true, configurable: true } : undefined;
        return Reflect.getOwnPropertyDescriptor(t, k);
      },
    });
  }

  // `insertRule` on a sheet or a grouping rule: `owner._rules`.
  function insert(owner, text, i, sheet, parent) {
    text = String(text);
    i = i === undefined ? 0 : i >>> 0;
    if (i > owner._rules.length) throw new DOMException("Failed to execute 'insertRule': The index provided (" + i + ') is larger than the maximum index (' + owner._rules.length + ').', 'IndexSizeError');
    const found = scan(text);
    if (found.length !== 1) throw syntax("Failed to execute 'insertRule': Failed to parse the rule '" + text + "'.");
    const rule = make(found[0], sheet, parent);
    if (!rule) throw syntax("Failed to execute 'insertRule': Failed to parse the rule '" + text + "'.");
    owner._rules.splice(i, 0, rule);
    if (parent) parent._changed();
    else if (sheet) sheet._commit(i, 0, rule);
    return i;
  }
  function remove(owner, i, sheet, parent) {
    i = i >>> 0;
    if (i >= owner._rules.length) throw new DOMException("Failed to execute 'deleteRule': The index provided (" + i + ') is larger than the maximum index (' + (owner._rules.length - 1) + ').', 'IndexSizeError');
    const [r] = owner._rules.splice(i, 1);
    r._sheet = r._parent = null;
    if (parent) parent._changed();
    else if (sheet) sheet._commit(i, 1);
  }

  const inset = (css) => (css.includes('\n') ? css.replace(/\n/g, '\n  ') : css);
  class CSSGroupingRule extends CSSRule {
    get cssRules() { return this._list || (this._list = ruleList(this._rules)); }
    insertRule(rule, i) { return insert(this, rule, i, this._sheet, this); }
    deleteRule(i) { remove(this, i, this._sheet, this); }
    _inner() { return this._rules.length ? ' {\n' + this._rules.map((r) => '  ' + inset(r._css())).join('\n') + '\n}' : ' {\n}'; }
  }
  class CSSConditionRule extends CSSGroupingRule {
    get conditionText() { return this._cond; }
  }
  class CSSMediaRule extends CSSConditionRule {
    get type() { return 4; }
    get media() { return this._media || (this._media = mediaList(() => this._cond, (v) => { this._cond = v; this._changed(); })); }
    _css() { return '@media ' + this._cond + this._inner(); }
  }
  class CSSSupportsRule extends CSSConditionRule {
    get type() { return 12; }
    _css() { return '@supports ' + this._cond + this._inner(); }
  }
  class CSSContainerRule extends CSSConditionRule {
    get containerName() { return this._parts.length === 2 ? this._parts[0] : ''; }
    get containerQuery() { return this._parts.length === 2 ? this._parts[1] : ''; }
    get conditions() {
      const p = this._parts;
      return this._conditions || (this._conditions = Object.freeze(p.filter((_, i) => i % 2 === 0).map((name, i) => ({ name, query: p[2 * i + 1] }))));
    }
    _css() { return '@container ' + this._cond + this._inner(); }
  }
  class CSSLayerBlockRule extends CSSGroupingRule {
    get name() { return this._name; }
    _css() { return '@layer' + (this._name ? ' ' + this._name : '') + this._inner(); }
  }
  class CSSScopeRule extends CSSGroupingRule {
    get start() { return this._start; }
    get end() { return this._end; }
    _css() { return '@scope' + (this._start === null ? '' : ' (' + this._start + ')') + (this._end === null ? '' : ' to (' + this._end + ')') + this._inner(); }
  }
  // E205-M3: the declarations right in a `@scope`.
  class CSSNestedDeclarations extends CSSRule {
    _css() { return block(this).trim(); }
  }
  withStyle(CSSNestedDeclarations);
  class CSSStartingStyleRule extends CSSGroupingRule {
    _css() { return '@starting-style' + this._inner(); }
  }
  class CSSLayerStatementRule extends CSSRule {
    get nameList() { return Object.freeze(this._names.slice()); }
    _css() { return '@layer ' + this._names.join(', ') + ';'; }
  }
  class CSSKeyframeRule extends CSSRule {
    get type() { return 8; }
    get keyText() { return this._key; }
    set keyText(v) {
      const k = keyText(String(v));
      if (!k) throw syntax("Failed to set the 'keyText' property on 'CSSKeyframeRule': The key '" + v + "' is invalid and cannot be parsed");
      this._key = k;
      this._changed();
    }
    _css() { return this._key + ' {' + block(this) + '}'; }
  }
  withStyle(CSSKeyframeRule);
  function keyText(v) {
    const keys = v.split(',').map((k) => k.trim().toLowerCase()).map((k) => (k === 'from' ? '0%' : k === 'to' ? '100%' : k));
    return keys.every((k) => /^(\d+(\.\d+)?|\.\d+)%$/.test(k) && parseFloat(k) <= 100) ? keys.map((k) => parseFloat(k) + '%').join(', ') : '';
  }
  class CSSKeyframesRule extends CSSRule {
    get type() { return 7; }
    get name() { return this._name; }
    set name(v) { this._name = String(v); this._changed(); }
    get cssRules() { return this._list || (this._list = ruleList(this._rules)); }
    get length() { return this._rules.length; }
    appendRule(text) {
      const [f] = scan(String(text));
      const k = f && f.body !== null && keyText(f.prelude);
      if (!k) throw syntax("Failed to execute 'appendRule' on 'CSSKeyframesRule': Failed to parse the rule '" + text + "'.");
      this._rules.push(keyframe(k, f.body, this));
      this._changed();
    }
    deleteRule(key) {
      const i = this._find(key);
      if (i >= 0) { this._rules.splice(i, 1); this._changed(); }
    }
    findRule(key) { const i = this._find(key); return i >= 0 ? this._rules[i] : null; }
    _find(key) {
      const k = keyText(String(key));
      for (let i = this._rules.length - 1; i >= 0; i--) if (this._rules[i]._key === k) return i;
      return -1;
    }
    _css() { return '@keyframes ' + this._name + ' { \n' + this._rules.map((r) => '  ' + r._css() + '\n').join('') + '}'; }
  }
  Object.defineProperty(CSSKeyframesRule.prototype, Symbol.iterator, { value() { return this._rules[Symbol.iterator](); } });
  function keyframe(key, body, parent) {
    const r = new CSSKeyframeRule(KEY);
    Object.assign(r, { _key: key, _text: body, _parent: parent });
    Object.defineProperty(r, '_sheet', { get: () => parent._sheet, set() {}, configurable: true });
    return r;
  }
  class CSSFontFaceRule extends CSSRule {
    get type() { return 5; }
    _css() { return '@font-face {' + block(this) + '}'; }
  }
  withStyle(CSSFontFaceRule);
  class CSSPageRule extends CSSGroupingRule {
    get type() { return 6; }
    get selectorText() { return this._selector; }
    set selectorText(v) { this._selector = strip(String(v)); this._changed(); }
    _css() { return '@page' + (this._selector ? ' ' + this._selector : '') + ' {' + block(this) + '}'; }
  }
  withStyle(CSSPageRule);
  class CSSCounterStyleRule extends CSSRule {
    get type() { return 11; }
    get name() { return this._name; }
    _desc(n) { const m = new RegExp('(?:^|;)\\s*' + n + '\\s*:\\s*([^;]*)').exec(this._text); return m ? m[1].trim() : ''; }
    _css() { return '@counter-style ' + this._name + ' {' + block(this) + '}'; }
  }
  for (const n of ['system', 'symbols', 'additiveSymbols', 'negative', 'prefix', 'suffix', 'range', 'pad', 'speakAs', 'fallback']) {
    Object.defineProperty(CSSCounterStyleRule.prototype, n, { get() { return this._desc(n.replace(/[A-Z]/g, (c) => '-' + c.toLowerCase())); }, enumerable: true, configurable: true });
  }
  class CSSPropertyRule extends CSSRule {
    get name() { return this._is[0]; }
    get syntax() { return this._is[1]; }
    get inherits() { return this._is[2]; }
    get initialValue() { return this._is[3]; }
    _css() {
      const quoted = '"' + this._is[1].replace(/["\\]/g, '\\$&') + '"';
      const initial = this._is[3] === null ? '' : ' initial-value: ' + this._is[3] + ';';
      return '@property ' + g.CSS.escape(this._is[0]) + ' { syntax: ' + quoted + '; inherits: ' + this._is[2] + ';' + initial + ' }';
    }
  }
  for (const n of ['name', 'syntax', 'inherits', 'initialValue']) Object.defineProperty(CSSPropertyRule.prototype, n, { enumerable: true });
  for (const n of ['escape', 'supports']) Object.defineProperty(g.CSS, n, { enumerable: true });
  // E228-M2
  Object.defineProperty(g.CSS, 'registerProperty', {
    value: { registerProperty(definition) {
      if (definition === null || typeof definition !== 'object' && typeof definition !== 'function') {
        throw new TypeError("Failed to execute 'registerProperty' on 'CSS': parameter 1 is not of type 'PropertyDefinition'.");
      }
      const { inherits, initialValue, name, syntax = '*' } = definition;
      for (const [k, v] of [['inherits', inherits], ['name', name]]) {
        if (v === undefined) throw new TypeError("Failed to execute 'registerProperty' on 'CSS': Failed to read the '" + k + "' property from 'PropertyDefinition': Required member is undefined.");
      }
      const why = native.registerProperty(g.document, String(name), String(syntax), !!inherits, initialValue === undefined ? undefined : String(initialValue));
      if (why) throw new DOMException("Failed to execute 'registerProperty' on 'CSS': " + (why === 'SyntaxError' ? 'The name, the syntax or the initial value is invalid.' : 'The name provided has already been registered.'), why);
    } }.registerProperty,
    enumerable: true, writable: true, configurable: true,
  });
  // E227-M4: as a declaration, but with the properties it takes alone.
  // shortcut: no `CSSStyleDeclaration`, whose prototype has all of them here; let it be one
  // when they move to `CSSStyleProperties`.
  class CSSPositionTryDescriptors { constructor() { throw new TypeError('Illegal constructor'); } }
  for (const n of ['cssText', 'length', 'item', 'getPropertyValue', 'getPropertyPriority', 'setProperty', 'removeProperty', ...native.positionTryNames()]) {
    for (const k of new Set([n, n.replace(/-(.)/g, (_, c) => c.toUpperCase())])) {
      const d = Object.getOwnPropertyDescriptor(g.CSSStyleDeclaration.prototype, k);
      if (d) Object.defineProperty(CSSPositionTryDescriptors.prototype, k, d);
    }
  }
  class CSSPositionTryRule extends CSSRule {
    get name() { return this._name; }
    get style() {
      if (this._style) return this._style;
      const d = native.style(this);
      Object.setPrototypeOf(d, CSSPositionTryDescriptors.prototype);
      return (this._style = wrapDecl(d));
    }
    set style(v) { this.style.cssText = String(v); }
    get _text() { return this._kept; }
    set _text(v) { this._kept = native.positionTry(v); }
    _css() { return '@position-try ' + this._name + ' {' + block(this) + '}'; }
  }
  class CSSImportRule extends CSSRule {
    get type() { return 3; }
    get href() { return this._href; }
    get media() { return this._media || (this._media = mediaList(() => this._cond, (v) => { this._cond = v; })); }
    get styleSheet() { return null; } // shortcut: the imported sheet's rules are not read; upgrade when a page walks them
    get layerName() { return this._layer; }
    get supportsText() { return null; }
    _css() { return '@import url("' + this._href + '")' + (this._layer !== null ? ' layer' + (this._layer ? '(' + this._layer + ')' : '') : '') + (this._cond ? ' ' + this._cond : '') + ';'; }
  }
  class CSSNamespaceRule extends CSSRule {
    get type() { return 10; }
    get namespaceURI() { return this._uri; }
    get prefix() { return this._prefix; }
    _css() { return '@namespace ' + (this._prefix ? this._prefix + ' ' : '') + 'url("' + this._uri + '");'; }
  }

  // A rule from its prelude and body (`null` for a statement); `null` when it
  // is not one (dropped, as browsers do).
  function make({ prelude, body }, sheet, parent) {
    const at = /^@([\w-]+)\s*/.exec(prelude);
    const set = (r, props) => { Object.assign(r, props); r._sheet = sheet; r._parent = parent || null; return r; };
    const scoped = inScope(parent);
    const children = (r) => {
      const found = scan(scoped || r instanceof CSSScopeRule ? body + ';' : body), rules = [];
      for (const f of found) {
        const rule = make(f, sheet, r), last = rules[rules.length - 1];
        if (rule instanceof CSSNestedDeclarations && last instanceof CSSNestedDeclarations) last._text += ';' + rule._text;
        else if (rule) rules.push(rule);
      }
      r._rules = rules;
      return r;
    };
    if (!at) {
      if (body === null) {
        return scoped && native.block(prelude, false) ? set(new CSSNestedDeclarations(KEY), { _text: prelude }) : null;
      }
      if (!validIn(parent, prelude)) return null;
      return set(new CSSStyleRule(KEY), { _selector: selector(prelude), _text: body });
    }
    const rest = prelude.slice(at[0].length).trim();
    switch (at[1].toLowerCase()) {
      case 'media': return body === null ? null : children(set(new CSSMediaRule(KEY), { _cond: media(rest) }));
      case 'supports': return body === null ? null : children(set(new CSSSupportsRule(KEY), { _cond: media(rest) }));
      case 'container': {
        // E204-M5 (what it does not know is kept as it is written)
        const parts = body === null ? null : native.container(rest.includes('/*') ? strip(rest) : rest);
        if (!parts) return null;
        const one = (i) => parts.slice(i, i + 2).filter(Boolean).join(' ');
        const cond = parts.map((_, i) => (i % 2 ? '' : one(i))).filter(Boolean).join(', ');
        return children(set(new CSSContainerRule(KEY), { _cond: cond, _parts: parts }));
      }
      case 'scope': {
        const at = body === null ? null : native.scope(strip(rest)); // E205-M3
        return at && children(set(new CSSScopeRule(KEY), { _start: at[0], _end: at[1] }));
      }
      case 'starting-style': return body === null ? null : children(set(new CSSStartingStyleRule(KEY), {}));
      case 'layer':
        if (body !== null) return children(set(new CSSLayerBlockRule(KEY), { _name: rest }));
        return rest ? set(new CSSLayerStatementRule(KEY), { _names: rest.split(',').map((n) => n.trim()) }) : null;
      case 'keyframes': case '-webkit-keyframes': {
        // E139-M6: one name, no CSS-wide keyword.
        const word = /^(none|default|initial|inherit|unset|revert|revert-layer|revert-rule)$/i.test(rest);
        const ident = /^(?!-?\d)(?:[\w-]|[^\x00-\x7f]|\\.)+$/.test(rest) && !word;
        const string = /^("(?:[^"\\]|\\.)+"|'(?:[^'\\]|\\.)+')$/.test(rest);
        if (body === null || !ident && !string) return null;
        const r = set(new CSSKeyframesRule(KEY), { _name: rest.replace(/^(['"])(.*)\1$/, '$2') });
        r._rules = scan(body).filter((f) => f.body !== null && keyText(f.prelude)).map((f) => keyframe(keyText(f.prelude), f.body, r));
        return r;
      }
      case 'font-face': return body === null ? null : set(new CSSFontFaceRule(KEY), { _text: body });
      case 'page': return body === null ? null : set(new CSSPageRule(KEY), { _selector: rest, _text: body, _rules: [] });
      case 'counter-style': return body === null || !rest ? null : set(new CSSCounterStyleRule(KEY), { _name: rest, _text: body });
      case 'property': {
        const is = body === null ? null : native.propertyRule(rest, body);
        return is && set(new CSSPropertyRule(KEY), { _is: is, _text: body });
      }
      case 'position-try': return body === null || !/^--(?:[\w-]|[^\x00-\x7f]|\\.)+$/.test(rest) ? null : set(new CSSPositionTryRule(KEY), { _name: rest, _text: body });
      case 'import': {
        const u = body === null && quoteUrl(rest);
        if (!u) return null;
        const layer = /^layer(?:\(([^)]*)\))?\s*/.exec(u.rest);
        return set(new CSSImportRule(KEY), { _href: u.url, _layer: layer ? (layer[1] || '').trim() : null, _cond: media(layer ? u.rest.slice(layer[0].length) : u.rest) });
      }
      case 'namespace': {
        const m = /^(?:([\w-]+)\s+)?(.*)$/.exec(rest);
        const u = body === null && m && quoteUrl(m[2]);
        return u ? set(new CSSNamespaceRule(KEY), { _prefix: m[1] || '', _uri: u.url }) : null;
      }
      default: return null;
    }
  }

  // --- `MediaList` ---
  class MediaList {
    constructor(k) { if (k !== KEY) throw new TypeError('Illegal constructor'); }
    get mediaText() { return this._get(); }
    set mediaText(v) { this._set(v === null ? '' : media(String(v))); }
    get length() { return this._items().length; }
    item(i) { return this._items()[i >>> 0] || null; }
    appendMedium(m) { m = media(String(m)); if (m && !this._items().includes(m)) this._set(this._items().concat(m).join(', ')); }
    deleteMedium(m) {
      const items = this._items(), i = items.indexOf(media(String(m)));
      if (i < 0) throw new DOMException("Failed to execute 'deleteMedium' on 'MediaList': Failed to delete '" + m + "'.", 'NotFoundError');
      items.splice(i, 1);
      this._set(items.join(', '));
    }
    toString() { return this.mediaText; }
    _items() { return this._get() ? this._get().split(/\s*,\s*/) : []; }
  }
  function mediaList(get, set) {
    const l = new MediaList(KEY);
    Object.defineProperties(l, { _get: { value: get }, _set: { value: set } });
    return new Proxy(l, {
      get(t, k) { const i = index(k); return i >= 0 ? t._items()[i] : Reflect.get(t, k, t); },
      set(t, k, v) { return Reflect.set(t, k, v, t); },
    });
  }

  // --- sheets ---
  class StyleSheet {
    constructor(k) { if (k !== KEY) throw new TypeError('Illegal constructor'); }
    get type() { return 'text/css'; }
    get href() { return this._node && this._node.localName === 'link' ? this._node.href : null; }
    get ownerNode() { return this._node || null; }
    get parentStyleSheet() { return null; }
    get title() { const n = this._node, t = n && n.getRootNode().nodeType !== 11 && n.getAttribute('title'); return t || null; }
    get media() {
      if (!this._mediaList) {
        this._mediaList = this._node
          ? mediaList(() => media(this._node.getAttribute('media') || ''), (v) => this._node.setAttribute('media', v))
          : mediaList(() => this._media, (v) => { this._media = v; });
      }
      return this._mediaList;
    }
    get disabled() { return !!this._disabled; }
    set disabled(v) {
      this._disabled = !!v;
      if (this._node) native.disable(this._node, this._disabled);
      else adoptedChanged(this);
    }
  }
  class CSSStyleSheet extends StyleSheet {
    constructor(options) {
      super(KEY);
      options = options || {};
      this._rules = [];
      this._media = typeof options.media === 'string' ? media(options.media) : options.media && options.media.mediaText !== undefined ? options.media.mediaText : '';
      this._disabled = !!options.disabled;
      this._constructed = true;
    }
    get ownerRule() { return null; }
    get cssRules() { this._fresh(); return this._list || (this._list = ruleList(this._rules)); }
    get rules() { return this.cssRules; }
    insertRule(rule, i) { this._fresh(); if (this._constructed && /^\s*@import/i.test(rule)) throw syntax("Failed to execute 'insertRule' on 'CSSStyleSheet': Can't insert @import rules into a constructed stylesheet."); return insert(this, rule, i, this, null); }
    deleteRule(i) { this._fresh(); remove(this, i, this); }
    addRule(sel, style, i) {
      this._fresh();
      sel = sel === undefined ? 'undefined' : String(sel);
      style = style === undefined ? 'undefined' : String(style);
      insert(this, sel + ' { ' + style + ' }', i === undefined ? this._rules.length : i, this, null);
      return -1;
    }
    removeRule(i) { this.deleteRule(i === undefined ? 0 : i); }
    replaceSync(text) {
      if (!this._constructed) throw new DOMException("Failed to execute 'replaceSync' on 'CSSStyleSheet': Can't call replaceSync on non-constructed CSSStyleSheets.", 'NotAllowedError');
      // `@import` is left out of a constructed sheet.
      this._rules.length = 0;
      for (const f of scan(String(text))) {
        const r = make(f, this, null);
        if (r && !(r instanceof CSSImportRule)) this._rules.push(r);
      }
      this._commit();
    }
    replace(text) {
      try { this.replaceSync(text); } catch (e) { return Promise.reject(e); }
      return Promise.resolve(this);
    }
    // The rules again from the source, when it is not what they were read from.
    _fresh() {
      if (!this._node) return;
      const now = native.version(this._node);
      if (now === this._seen) return;
      const src = native.source(this._node);
      if (src !== this._source) {
        this._read(native.text(this._node)); // (throws each time for a sheet of another origin)
        this._source = src;
      }
      this._seen = now;
    }
    _read(css) {
      this._rules.length = 0;
      for (const f of scan(css)) {
        const r = make(f, this, null);
        if (r) this._rules.push(r);
      }
    }
    // The rules changed: all, or `remove` were taken out at `at`, and `rule` put there (E171-M1).
    _commit(at, remove, rule) {
      if (this._node) {
        const known = at !== undefined && native.splice(this._node, at, remove, rule && rule._css());
        if (!known) native.commit(this._node, this._rules.map((r) => r._css()));
      } else {
        this._text = undefined;
        adoptedChanged(this);
      }
    }
    _changedIn(rule) {
      while (rule._parent) rule = rule._parent;
      const i = this._rules.indexOf(rule);
      if (i >= 0) this._commit(i, 1, rule);
      else this._commit();
    }
    _css() {
      if (this._text === undefined) this._text = this._rules.map((r) => r._css()).join('\n');
      return this._text;
    }
  }

  // The sheet of a `<style>` / `<link>`, the same object while it is one.
  const owned = new WeakMap();
  function sheetOf(node) {
    if (!node.isConnected) return null;
    if (node.localName === 'link' && !/(^|\s)stylesheet(\s|$)/i.test(node.getAttribute('rel') || '')) return null;
    let s = owned.get(node);
    if (!s) {
      s = new CSSStyleSheet();
      s._constructed = false;
      s._node = node;
      s._source = undefined;
      owned.set(node, s);
    }
    return s;
  }
  for (const [P, local] of [[g.HTMLStyleElement, 'style'], [g.HTMLLinkElement, 'link']]) {
    if (!P) continue;
    Object.defineProperty(P.prototype, 'sheet', {
      get() { return this.localName === local ? sheetOf(this) : null; },
      enumerable: true, configurable: true,
    });
  }

  class StyleSheetList {
    constructor(k) { if (k !== KEY) throw new TypeError('Illegal constructor'); }
    get length() { return this._sheets().length; }
    item(i) { return this._sheets()[i >>> 0] || null; }
    [Symbol.iterator]() { return this._sheets()[Symbol.iterator](); }
  }
  const lists = new WeakMap();
  function sheetList(root) {
    let l = lists.get(root);
    if (l) return l;
    const t = new StyleSheetList(KEY);
    let seen, last;
    const listed = () => {
      const now = native.version(root);
      if (now !== seen) [seen, last] = [now, native.list(root).map(sheetOf).filter(Boolean)];
      return last;
    };
    Object.defineProperty(t, '_sheets', { value: listed });
    l = new Proxy(t, {
      get(t, k) { const i = index(k); return i >= 0 ? t._sheets()[i] : Reflect.get(t, k, t); },
      has(t, k) { const i = index(k); return i >= 0 ? i < t.length : Reflect.has(t, k); },
      ownKeys(t) { return [...t._sheets().map((_, i) => String(i)), ...Reflect.ownKeys(t)]; },
      getOwnPropertyDescriptor(t, k) {
        const i = index(k), s = i >= 0 && t._sheets()[i];
        if (s) return { value: s, writable: false, enumerable: true, configurable: true };
        return i >= 0 ? undefined : Reflect.getOwnPropertyDescriptor(t, k);
      },
    });
    lists.set(root, l);
    return l;
  }

  // `adoptedStyleSheets`, by document or shadow root.
  const adopted = new WeakMap();
  const adopters = new Set(); // shortcut: roots are kept while they adopt a sheet, upgrade with WeakRef
  function adoptedChanged(sheet) {
    for (const root of adopters) if ((adopted.get(root) || []).includes(sheet)) push(root);
  }
  function push(root) {
    const list = (adopted.get(root) || []).filter((s) => s && !s.disabled);
    native.adopt(root, list.map((s) => s._css()));
  }
  const adoptable = (s, P) => {
    if (!(s instanceof CSSStyleSheet)) throw new TypeError("Failed to set the 'adoptedStyleSheets' property on '" + P.name + "': Failed to convert value to 'CSSStyleSheet'.");
    if (!s._constructed) throw new DOMException("Failed to set the 'adoptedStyleSheets' property on '" + P.name + "': Can't adopt non-constructed stylesheets.", 'NotAllowedError');
  };
  // E154-M3: the array a script sees: `adoptedStyleSheets.push(sheet)` styles too.
  const views = new WeakMap();
  function observed(root, P) {
    if (views.has(root)) return views.get(root);
    const list = [], told = () => { adopters.add(root); push(root); return true; };
    const view = new Proxy(list, {
      set(t, k, v) {
        if (k === 'length' && v === t.length) return true;
        if (typeof k === 'string' && /^\d+$/.test(k)) adoptable(v, P);
        t[k] = v;
        return told();
      },
      deleteProperty(t, k) { return delete t[k] && told(); },
    });
    adopted.set(root, list);
    views.set(root, view);
    return view;
  }
  for (const P of [g.Document, g.ShadowRoot]) {
    if (!P) continue;
    define(P.prototype, {
      get styleSheets() { return sheetList(this); },
      get adoptedStyleSheets() { return observed(this, P); },
      set adoptedStyleSheets(v) {
        const list = Array.from(v);
        for (const s of list) adoptable(s, P);
        observed(this, P);
        adopted.get(this).splice(0, Infinity, ...list);
        adopters.add(this);
        push(this);
      },
    });
  }

  const ifaces = {
    CSSRule, CSSStyleRule, CSSGroupingRule, CSSConditionRule, CSSMediaRule, CSSSupportsRule, CSSContainerRule,
    CSSLayerBlockRule, CSSLayerStatementRule, CSSScopeRule, CSSNestedDeclarations, CSSStartingStyleRule, CSSKeyframeRule, CSSKeyframesRule,
    CSSFontFaceRule, CSSPageRule, CSSCounterStyleRule, CSSPropertyRule, CSSPositionTryRule, CSSPositionTryDescriptors, CSSImportRule, CSSNamespaceRule, CSSRuleList,
    MediaList, StyleSheet, CSSStyleSheet, StyleSheetList,
  };
  for (const [name, C] of Object.entries(ifaces)) {
    Object.defineProperty(C.prototype, Symbol.toStringTag, { value: name, configurable: true });
    Object.defineProperty(g, name, { value: C, writable: true, configurable: true });
  }
})
