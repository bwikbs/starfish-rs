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
        if (typeof v !== 'function' || k === 'constructor' || k === Symbol.iterator) return v;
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
    define(P.prototype, {
      get style() {
        let s = styles.get(this);
        if (!s) styles.set(this, (s = wrapDecl(d.get.call(this))));
        return s;
      },
      set style(v) { d.set.call(this, v); },
    });
  }

  // --- reading sheets: top-level rules of a text ---
  // (E171-M2: in Rust.)
  const { strip, quote } = native;
  function scan(css) {
    const f = native.scan(css), out = [];
    for (let i = 0; i < f.length; i += 2) out.push({ prelude: f[i], body: f[i + 1] });
    return out;
  }
  const condition = (text) => strip(text).replace(/\(\s*([\w-]+)\s*:\s*/g, '($1: ').replace(/\s+\)/g, ')');
  let probeEl = null;
  const probe = () => probeEl || (probeEl = g.document.createElement('div'));
  // Chrome's pseudo-elements: the ones matches() does not take are left out
  // of the check (a rule with one is kept, even when nothing draws it).
  const PSEUDO_ELEMENTS = /::(before|after|marker|placeholder|selection|first-line|first-letter|backdrop|file-selector-button|cue|grammar-error|spelling-error|target-text|details-content|scroll-marker|scroll-marker-group|scroll-button|column|checkmark|picker-icon|search-text|-webkit-[\w-]+|highlight|part|slotted|picker)(\([^)]*\))?/gi;
  const UNKNOWN = /::(scroll-marker|scroll-marker-group|scroll-button|column|picker)(?![\w-])(\([^)]*\))?/gi;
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
    // E234-M1: these are as the engine reads them.
    if (/::view-transition/i.test(text)) return text.split(/,(?![^(]*\))/).every((s) => g.CSS.supports('selector(' + s + ')'));
    // E229-M1: what may follow these the engine knows.
    const bare = text.replace(/::(part|slotted)(?![\w-])/i.test(text) ? UNKNOWN : PSEUDO_ELEMENTS, '');
    const plain = bare === text ? text : bare.replace(/(^|[\s,>+~(])(?=$|[\s,>+~)])/g, '$1*');
    try { probe().matches(plain); return true; } catch (e) { return !(e instanceof DOMException) && e.name !== 'SyntaxError'; }
  }
  // E231-M2: what selectors and declarations right in `rule` are relative to: the style rule
  // or the `@scope` around them.
  const within = (rule) => {
    while (rule && !(rule instanceof CSSScopeRule || rule instanceof CSSStyleRule)) rule = rule._parent;
    return rule ? (rule instanceof CSSStyleRule ? 'style' : 'scope') : '';
  };
  const NO_NAMES = [];
  // E231-M1: `text` as the selector of a rule in `parent` is written; null if it is invalid.
  function selector(text, parent, sheet) {
    const at = within(parent), nested = at === 'style', names = sheet ? sheet._namespaces() : NO_NAMES;
    const shown = native.selector(text, names, false, nested);
    if (shown === null) return null;
    let plain = shown.includes('|') ? native.selector(text, names, true, nested) : shown;
    // E205-M3: right in a `@scope` it can begin with a combinator.
    if (at === 'scope' && /^[>+~]/.test(plain)) plain = ':scope ' + plain;
    if (plain.includes('&')) plain = plain.replace(/&/g, ':scope');
    return validSelector(plain) ? shown : null;
  }
  // What an identifier or a string stands for.
  const unescaped = (s) => s.replace(/\\(?:([0-9a-f]{1,6})\s?|([^]))/gi, (_, hex, c) => (hex ? String.fromCodePoint(parseInt(hex, 16) || 0xfffd) : c));
  const quoteUrl = (s) => {
    const m = /^url\(\s*(?:(["'])((?:\\.|(?!\1).)*)\1|((?:\\.|[^)\s"'])*))\s*\)/i.exec(s) || /^(["'])((?:\\.|(?!\1).)*)\1/.exec(s);
    return m ? { url: unescaped(m[2] || m[3] || ''), rest: s.slice(m[0].length).trim() } : null;
  };
  // The text in the brackets that `s` begins with, and what is after them.
  const bracketed = (s) => {
    for (let i = 0, depth = 0; i < s.length; i++) {
      if (s[i] === '(') depth++;
      else if (s[i] === ')' && --depth === 0) return [s.slice(1, i).trim(), s.slice(i + 1).trim()];
    }
    return [s.slice(1).trim(), ''];
  };
  // E231-M5: members as Web IDL has them: not for another object, nor with too few arguments.
  const guarded = (C, k, f, needs) => {
    const checked = { [k](...args) {
      const late = k === 'replace'; // (a promise)
      const wrong = this === null || typeof this !== 'object' || this[KEY] !== true ? 'Illegal invocation'
        : args.length < needs ? "Failed to execute '" + k + "' on '" + C + "': " + needs + ' argument' + (needs > 1 ? 's' : '') + ' required, but only ' + args.length + ' present.' : '';
      if (!wrong) return f.apply(this, args);
      if (late) return Promise.reject(new TypeError(wrong));
      throw new TypeError(wrong);
    } }[k];
    return Object.defineProperties(checked, { name: { value: f.name, configurable: true }, length: { value: f.length, configurable: true } });
  };

  // --- rules ---
  class CSSRule {
    constructor(k) { if (k !== KEY) throw new TypeError('Illegal constructor'); Object.defineProperty(this, KEY, { value: true }); }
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
  const ruleOf = new WeakMap(); // E231-M5: by the declaration block
  define(g.CSSStyleDeclaration.prototype, { get parentRule() { return ruleOf.get(this) || null; } });
  const declared = (rule) => { const d = native.style(rule); ruleOf.set(d, rule); return d; };
  // A rule with declarations: its `style` reads and writes `_text`.
  const withStyle = (C) => define(C.prototype, {
    get style() { return this._style || (this._style = wrapDecl(declared(this))); },
    set style(v) { this.style.cssText = String(v); },
  });
  // E154-M5: made once for a text: a page may read the `cssText` of all its rules often.
  const block = (r) => {
    if (r._blockOf !== r._text) {
      const d = native.block(r._text, r.type);
      r._block = d ? ' ' + d + ' ' : ' ';
      r._blockOf = r._text;
    }
    return r._block;
  };

  class CSSRuleList {
    constructor(k) { if (k !== KEY) throw new TypeError('Illegal constructor'); Object.defineProperty(this, KEY, { value: true }); }
    get length() { return this._rules.length; }
    item(i) { return this._rules[i >>> 0] || null; }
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

  // E231-M2: whether the rules are in the order CSS wants: `@import`s, then `@namespace`s,
  // then the rest (an `@layer` statement can be before them).
  const leads = (r) => r instanceof CSSImportRule || r instanceof CSSNamespaceRule;
  function after(state, r) {
    if (r instanceof CSSImportRule) return state < 2 ? 1 : -1;
    if (r instanceof CSSNamespaceRule) return state < 3 ? 2 : -1;
    return r instanceof CSSLayerStatementRule && state < 3 ? (state ? 2 : 0) : 3;
  }
  function ordered(rules, i, rule) {
    const next = rules[i];
    if (!leads(rule) && !(next && (leads(next) || next instanceof CSSLayerStatementRule))) return true;
    let state = 0;
    for (const r of [...rules.slice(0, i), rule, ...rules.slice(i)]) if ((state = after(state, r)) < 0) return false;
    return true;
  }
  const hierarchy = (m) => new DOMException("Failed to execute 'insertRule': " + m, 'HierarchyRequestError');
  const namespacesKept = (rules, method) => {
    if (!rules.every(leads)) throw new DOMException("Failed to execute '" + method + "': @namespace rules cannot be changed while there are other rules.", 'InvalidStateError');
  };
  // `insertRule` on a sheet or a grouping rule: `owner._rules`.
  function insert(owner, text, i, sheet, parent) {
    text = String(text);
    i = i >>> 0;
    if (i > owner._rules.length) throw new DOMException("Failed to execute 'insertRule': The index provided (" + i + ') is larger than the maximum index (' + owner._rules.length + ').', 'IndexSizeError');
    const wrong = () => syntax("Failed to execute 'insertRule': Failed to parse the rule '" + text + "'.");
    const found = scan(text + ';'); // (so that what is after a rule is seen too)
    const decls = within(parent) ? found.map(declaration) : [];
    const [f] = decls.length && decls.every((d) => d !== null) ? [{ prelude: decls.join(';'), body: null }] : found.length === 1 ? found : [];
    if (!f) throw wrong();
    if (parent && f.body === null && /^@(import|namespace)\b/i.test(f.prelude)) throw hierarchy('The rule cannot be in another one.');
    const rule = make(f, sheet, parent);
    // E231-M2: only what groups rules can be in a style rule.
    if (!rule && within(parent) === 'style' && /^@(font-face|page|keyframes|counter-style|property|font-feature-values|position-try)\b/i.test(f.prelude)) throw hierarchy('The rule cannot be in a style rule.');
    if (!rule) throw wrong();
    if (!parent) {
      if (!ordered(owner._rules, i, rule)) throw hierarchy('The rule cannot be at that place.');
      if (rule instanceof CSSNamespaceRule) namespacesKept(owner._rules, 'insertRule');
    }
    owner._rules.splice(i, 0, rule);
    if (parent) parent._changed();
    else if (sheet) sheet._commit(i, 0, rule);
    return i;
  }
  function remove(owner, i, sheet, parent) {
    i = i >>> 0;
    if (i >= owner._rules.length) throw new DOMException("Failed to execute 'deleteRule': The index provided (" + i + ') is larger than the maximum index (' + (owner._rules.length - 1) + ').', 'IndexSizeError');
    if (owner._rules[i] instanceof CSSNamespaceRule) namespacesKept(owner._rules, 'deleteRule');
    const [r] = owner._rules.splice(i, 1);
    r._sheet = r._parent = null;
    if (parent) parent._changed();
    else if (sheet) sheet._commit(i, 1);
  }

  const written = (rules) => rules.map((r) => r._css()).filter(Boolean);
  // E231-M2: a rule with declarations and the rules in it.
  const blockWith = (r) => {
    const rules = written(r._rules);
    return rules.length ? ' {\n' + [block(r).trim(), ...rules].filter(Boolean).map((t) => '  ' + t).join('\n') + '\n}' : ' {' + block(r) + '}';
  };
  class CSSGroupingRule extends CSSRule {
    get cssRules() { return this._list || (this._list = ruleList(this._rules)); }
    insertRule(rule, i = 0) { return insert(this, rule, i, this._sheet, this); }
    deleteRule(i) { remove(this, i, this._sheet, this); }
    _inner() { return ' {\n' + written(this._rules).map((t) => '  ' + t + '\n').join('') + '}'; }
  }
  class CSSStyleRule extends CSSGroupingRule {
    get type() { return 1; }
    get selectorText() { return this._selector; }
    set selectorText(v) {
      const text = selector(String(v), this._parent, this._sheet);
      if (text !== null) { this._selector = text; this._changed(); }
    }
    _css() { return this._selector + blockWith(this); }
  }
  withStyle(CSSStyleRule);
  class CSSConditionRule extends CSSGroupingRule {
    get conditionText() { return this._cond; }
  }
  class CSSMediaRule extends CSSConditionRule {
    get type() { return 4; }
    get media() { return this._media || (this._media = mediaList(() => this._cond, (v) => { this._cond = v; this._changed(); })); }
    set media(v) { this.media.mediaText = v; }
    _css() { return '@media ' + (this._cond ? this._cond : '') + this._inner(); }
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
  const NOT_A_NAME = /^(none|default|initial|inherit|unset|revert|revert-layer|revert-rule|)$/i;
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
    _css() { return '@keyframes ' + (NOT_A_NAME.test(this._name) ? quote(this._name) : g.CSS.escape(this._name)) + ' { \n' + this._rules.map((r) => '  ' + r._css() + '\n').join('') + '}'; }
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
  // E231-M4: `a:First , :left` → `a:first, :left`; null if it is invalid.
  function pageSelector(text) {
    const one = /^((?!auto(?![\w-]))(?:--|-?(?:[a-z_]|[^\0-\x7f]|\\.))(?:[\w-]|[^\0-\x7f]|\\.)*)?((?::(?:first|left|right|blank))*)$/i;
    if (!text) return text;
    const all = text.split(',').map((t) => one.exec(t.trim()));
    return all.every((m) => m && m[0]) ? all.map((m) => (m[1] || '') + m[2].toLowerCase()).join(', ') : null;
  }
  class CSSPageRule extends CSSGroupingRule {
    get type() { return 6; }
    get selectorText() { return this._selector; }
    set selectorText(v) {
      const text = pageSelector(strip(String(v)));
      if (text !== null) { this._selector = text; this._changed(); }
    }
    _css() { return '@page' + (this._selector ? ' ' + this._selector : '') + blockWith(this); }
  }
  const MARGINS = /^(top|bottom)-(left|right)(-corner)?$|^(top|bottom)-center$|^(left|right)-(top|middle|bottom)$/;
  class CSSMarginRule extends CSSRule {
    get type() { return 9; }
    get name() { return this._name; }
    _css() { return '@' + this._name + ' {' + block(this) + '}'; }
  }
  withStyle(CSSMarginRule);
  class CSSCounterStyleRule extends CSSRule {
    get type() { return 11; }
    get name() { return this._name; }
    // E236-M3
    set name(v) {
      const name = native.counterStyleName(String(v));
      if (name) { this._name = name; this._changed(); }
    }
    _css() {
      return '@counter-style ' + g.CSS.escape(this._name) + ' { ' + descriptors(this._is) + '}';
    }
  }
  const descriptors = (is) => DESCRIPTORS.filter((n) => is[n] !== undefined).map((n) => n + ': ' + is[n] + '; ').join('');
  const defines = (is) => native.counterStyle('a', descriptors(is)).pop();
  const DESCRIPTORS = ['system', 'symbols', 'additive-symbols', 'negative', 'prefix', 'suffix', 'range', 'pad', 'speak-as', 'fallback'];
  Object.defineProperty(CSSCounterStyleRule.prototype, 'name', { enumerable: true });
  for (const n of DESCRIPTORS) {
    const attribute = n.replace(/-(.)/g, (_, c) => c.toUpperCase());
    Object.defineProperty(CSSCounterStyleRule.prototype, attribute, {
      ...Object.getOwnPropertyDescriptor({
        get [attribute]() { return this._is[n] ?? ''; },
        set [attribute](v) {
          const value = native.counterDescriptor(n, String(v));
          const kind = (is) => (is.system ?? 'symbolic').split(' ')[0];
          const now = { ...this._is, [n]: value };
          // (Nor one with which the rule is none, or works in another way.)
          if (value === null || kind(now) !== kind(this._is) || defines(this._is) && !defines(now)) return;
          this._is[n] = value;
          this._changed();
        },
      }, attribute),
      enumerable: true, configurable: true,
    });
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
  const { CSSStyleDeclaration } = g;
  class CSSPositionTryDescriptors extends CSSStyleDeclaration {}
  class CSSFontFaceDescriptors extends CSSStyleDeclaration {}
  class CSSPageDescriptors extends CSSStyleDeclaration {}
  for (const [C, names] of [
    [CSSPositionTryDescriptors, native.positionTryNames()],
    [CSSFontFaceDescriptors, 'src font-family font-style font-weight font-stretch font-width unicode-range font-feature-settings font-variation-settings font-named-instance font-display font-language-override ascent-override descent-override line-gap-override size-adjust'.split(' ')],
    [CSSPageDescriptors, 'margin margin-top margin-right margin-bottom margin-left size page-orientation'.split(' ')],
  ]) {
    for (const n of names) {
      for (const k of new Set([n, n.replace(/-(.)/g, (_, c) => c.toUpperCase())])) {
        define(C.prototype, { get [k]() { return this.getPropertyValue(n); }, set [k](v) { this.setProperty(n, v); } });
      }
    }
  }
  const withDescriptors = (C, D) => define(C.prototype, {
    get style() {
      if (this._style) return this._style;
      const d = declared(this);
      Object.setPrototypeOf(d, D.prototype);
      return (this._style = wrapDecl(d));
    },
    set style(v) { this.style.cssText = String(v); },
  });
  withDescriptors(CSSFontFaceRule, CSSFontFaceDescriptors);
  withDescriptors(CSSPageRule, CSSPageDescriptors);
  class CSSPositionTryRule extends CSSRule {
    get name() { return this._name; }
    get _text() { return this._kept; }
    set _text(v) { this._kept = native.positionTry(v); }
    _css() { return '@position-try ' + this._name + ' {' + block(this) + '}'; }
  }
  withDescriptors(CSSPositionTryRule, CSSPositionTryDescriptors);
  // E231-M2: `@font-feature-values`.
  // shortcut: nothing is drawn by it; let the cascade read it when `font-variant-alternates` works.
  const FEATURES = { annotation: 1, ornaments: 1, stylistic: 1, swash: 1, 'character-variant': 2, styleset: Infinity };
  class CSSFontFeatureValuesMap {
    constructor(k) { if (k !== KEY) throw new TypeError('Illegal constructor'); Object.defineProperty(this, KEY, { value: true }); }
    get size() { return this._map.size; }
    get(k) { const v = this._map.get(String(k)); return v && v.slice(); }
    has(k) { return this._map.has(String(k)); }
    set(k, v) {
      const list = (v !== null && typeof v === 'object' ? Array.from(v) : [v]).map((n) => n >>> 0);
      if (!list.length || list.length > this._most) throw new DOMException("Failed to execute 'set' on 'CSSFontFeatureValuesMap': Too many or no values.", 'InvalidAccessError');
      this._map.set(String(k), list);
      this._rule._changed();
      return this;
    }
    delete(k) { const had = this._map.delete(String(k)); if (had) this._rule._changed(); return had; }
    clear() { this._map.clear(); this._rule._changed(); }
    forEach(f, self) { this._map.forEach((v, k) => f.call(self, v.slice(), k, this)); }
    keys() { return this._map.keys(); }
    values() { return this._map.values(); }
    entries() { return this._map.entries(); }
    [Symbol.iterator]() { return this._map.entries(); }
  }
  class CSSFontFeatureValuesRule extends CSSRule {
    get type() { return 14; }
    get fontFamily() { return this._family; }
    set fontFamily(v) { this._family = String(v); this._changed(); }
    _css() {
      const blocks = Object.keys(FEATURES).filter((n) => this._maps[n]._map.size).map((n) => '  @' + n + ' { ' + [...this._maps[n]._map].map(([k, v]) => g.CSS.escape(k) + ': ' + v.join(' ') + ';').join(' ') + ' }\n');
      return '@font-feature-values ' + this._family + ' {\n' + blocks.join('') + '}';
    }
  }
  for (const n of Object.keys(FEATURES)) {
    Object.defineProperty(CSSFontFeatureValuesRule.prototype, n.replace(/-(.)/g, (_, c) => c.toUpperCase()), { get() { return this._maps[n]; }, configurable: true });
  }
  function featureValues(r, body) {
    r._maps = {};
    for (const n of Object.keys(FEATURES)) Object.assign((r._maps[n] = new CSSFontFeatureValuesMap(KEY)), { _map: new Map(), _rule: r, _most: FEATURES[n] });
    for (const f of scan(body)) {
      const map = f.body !== null && r._maps[f.prelude.slice(1).toLowerCase()];
      for (const d of map ? scan(f.body + ';') : []) {
        const m = /^((?:[\w-]|[^\0-\x7f]|\\.)+)\s*:\s*(\d+(?:\s+\d+)*)$/.exec(d.prelude);
        const values = m && m[2].split(/\s+/).map(Number);
        if (values && values.length <= map._most) map._map.set(unescaped(m[1]), values);
      }
    }
    return r;
  }
  class CSSImportRule extends CSSRule {
    get type() { return 3; }
    get href() { return this._href; }
    get media() { return this._media || (this._media = mediaList(() => this._cond, (v) => { this._cond = v; this._changed(); })); }
    set media(v) { this.media.mediaText = v; }
    // shortcut: a change of its rules does not style the page; write them in place of the
    // `@import` when a page makes one.
    get styleSheet() {
      if (this._supports !== null && !g.CSS.supports(this._supports)) return null;
      if (!this._imported) Object.assign((this._imported = new CSSStyleSheet()), { _constructed: false, _rule: this });
      return this._imported;
    }
    get layerName() { return this._layer; }
    get supportsText() { return this._supports; }
    _css() { return '@import url(' + quote(this._href) + ')' + (this._layer !== null ? ' layer' + (this._layer ? '(' + this._layer + ')' : '') : '') + (this._supports !== null ? ' supports(' + this._supports + ')' : '') + (this._cond ? ' ' + this._cond : '') + ';'; }
  }
  class CSSNamespaceRule extends CSSRule {
    get type() { return 10; }
    get namespaceURI() { return this._uri; }
    get prefix() { return this._prefix; }
    _css() { return '@namespace ' + (this._prefix ? g.CSS.escape(this._prefix) + ' ' : '') + 'url(' + quote(this._uri) + ');'; }
  }

  // E231-M2: the declaration that one piece of a block is (`scan` cuts it at `{` and `;`).
  const declaration = ({ prelude, body }) => {
    if (body !== null) return /^--[^\s:]*\s*:/.test(prelude) ? prelude + '{' + body + '}' : null;
    return prelude.startsWith('@') ? null : prelude;
  };
  // Reads the rules in the body of `r`. The declarations before them are `r`'s own, if it has
  // some, and those after them are a rule.
  function children(r, body) {
    const own = r instanceof CSSStyleRule || r instanceof CSSPageRule, mixed = own || !!within(r), rules = [];
    let run = [], first = own;
    const end = () => {
      const text = run.join(';');
      if (first) r._text = text;
      else if (text) {
        const d = make({ prelude: text, body: null }, r._sheet, r);
        if (d) rules.push(d);
      }
      [run, first] = [[], false];
    };
    for (const f of scan(mixed ? body + ';' : body)) {
      const d = mixed ? declaration(f) : null;
      if (d !== null) { run.push(d); continue; }
      const rule = make(f, r._sheet, r);
      if (!rule) continue;
      end();
      rules.push(rule);
    }
    end();
    r._rules = rules;
    return r;
  }
  const IN_STYLE = /^(media|supports|container|scope|starting-style|layer)$/;
  // A rule from its prelude and body (`null` for a statement); `null` when it
  // is not one (dropped, as browsers do).
  function make({ prelude, body }, sheet, parent) {
    const at = /^@([\w-]+)\s*/.exec(prelude);
    const set = (r, props) => { Object.assign(r, props); r._sheet = sheet; r._parent = parent || null; return r; };
    const inside = within(parent);
    if (!at) {
      if (body === null) return inside && native.block(prelude) ? set(new CSSNestedDeclarations(KEY), { _text: prelude }) : null;
      const text = selector(prelude, parent, sheet);
      if (text === null) return null;
      const r = set(new CSSStyleRule(KEY), { _selector: text, _text: body, _rules: [] });
      return /[{@]/.test(body) ? children(r, body) : r;
    }
    const rest = prelude.slice(at[0].length).trim();
    const name = at[1].toLowerCase();
    if (parent instanceof CSSPageRule) {
      return body !== null && MARGINS.test(name) ? set(new CSSMarginRule(KEY), { _name: name, _text: body }) : null;
    }
    if (inside === 'style' && !(IN_STYLE.test(name) && body !== null)) return null;
    switch (name) {
      case 'media': return body === null ? null : children(set(new CSSMediaRule(KEY), { _cond: native.media(rest) }), body);
      case 'supports': return body === null ? null : children(set(new CSSSupportsRule(KEY), { _cond: condition(rest) }), body);
      case 'container': {
        // E204-M5 (what it does not know is kept as it is written)
        const parts = body === null ? null : native.container(rest.includes('/*') ? strip(rest) : rest);
        if (!parts) return null;
        const one = (i) => parts.slice(i, i + 2).filter(Boolean).join(' ');
        const cond = parts.map((_, i) => (i % 2 ? '' : one(i))).filter(Boolean).join(', ');
        return children(set(new CSSContainerRule(KEY), { _cond: cond, _parts: parts }), body);
      }
      case 'scope': {
        const at = body === null ? null : native.scope(strip(rest)); // E205-M3
        return at && children(set(new CSSScopeRule(KEY), { _start: at[0], _end: at[1] }), body);
      }
      case 'starting-style': return body === null ? null : children(set(new CSSStartingStyleRule(KEY), {}), body);
      case 'layer':
        if (body !== null) return children(set(new CSSLayerBlockRule(KEY), { _name: rest }), body);
        return rest ? set(new CSSLayerStatementRule(KEY), { _names: rest.split(',').map((n) => n.trim()) }) : null;
      case 'keyframes': case '-webkit-keyframes': {
        // E139-M6: one name, no CSS-wide keyword.
        const ident = /^(?!-?\d)(?:[\w-]|[^\x00-\x7f]|\\.)+$/.test(rest) && !NOT_A_NAME.test(rest);
        const string = /^("(?:[^"\\]|\\.)+"|'(?:[^'\\]|\\.)+')$/.test(rest);
        if (body === null || !ident && !string) return null;
        // E231-M2: with its keyframes as `rule[0]`, ….
        const r = new Proxy(set(new CSSKeyframesRule(KEY), { _name: unescaped(string ? rest.slice(1, -1) : rest) }), {
          get(t, k, self) { const i = index(k); return i >= 0 ? t._rules[i] : Reflect.get(t, k, self); },
          has(t, k) { const i = index(k); return i >= 0 ? i < t._rules.length : Reflect.has(t, k); },
        });
        r._rules = scan(body).filter((f) => f.body !== null && keyText(f.prelude)).map((f) => keyframe(keyText(f.prelude), f.body, r));
        return r;
      }
      case 'font-face': return body === null ? null : set(new CSSFontFaceRule(KEY), { _text: body });
      case 'page': {
        const text = body === null ? null : pageSelector(rest);
        return text === null ? null : children(set(new CSSPageRule(KEY), { _selector: text }), body);
      }
      case 'font-feature-values': return body === null || !rest ? null : featureValues(set(new CSSFontFeatureValuesRule(KEY), { _family: rest }), body);
      case 'counter-style': {
        const is = body === null ? null : native.counterStyle(rest, body);
        return is && set(new CSSCounterStyleRule(KEY), { _name: is[0], _is: Object.fromEntries(is[1]), _text: body });
      }
      case 'property': {
        const is = body === null ? null : native.propertyRule(rest, body);
        return is && set(new CSSPropertyRule(KEY), { _is: is, _text: body });
      }
      case 'position-try': return body === null || !/^--(?:[\w-]|[^\x00-\x7f]|\\.)+$/.test(rest) ? null : set(new CSSPositionTryRule(KEY), { _name: rest, _text: body });
      case 'import': {
        const u = body === null && !parent && quoteUrl(rest);
        if (!u) return null;
        let { rest: more } = u, layer = null, supports = null;
        if (/^layer(?![\w-])/i.test(more)) {
          more = more.slice(5);
          [layer, more] = more[0] === '(' ? bracketed(more) : ['', more.trim()];
        }
        if (/^supports\(/i.test(more)) [supports, more] = bracketed(more.slice(8));
        return set(new CSSImportRule(KEY), { _href: u.url, _layer: layer, _supports: supports, _cond: native.media(more) });
      }
      case 'namespace': {
        const m = /^((?:[\w-]|[^\0-\x7f]|\\[0-9a-f]{1,6}\s?|\\.)*?)\s*(["'].*|url\(.*)$/i.exec(rest);
        const u = body === null && !parent && m && quoteUrl(m[2]);
        return u && !u.rest ? set(new CSSNamespaceRule(KEY), { _prefix: unescaped(m[1]), _uri: u.url }) : null;
      }
      default: return null;
    }
  }

  // --- `MediaList` ---
  class MediaList {
    constructor(k) { if (k !== KEY) throw new TypeError('Illegal constructor'); Object.defineProperty(this, KEY, { value: true }); }
    get mediaText() { return this._get(); }
    set mediaText(v) { this._set(v === null ? '' : native.media(String(v))); }
    get length() { return this._items().length; }
    item(i) { return this._items()[i >>> 0] || null; }
    appendMedium(m) { m = native.media(String(m)); if (m && !this._items().includes(m)) this._set(this._items().concat(m).join(', ')); }
    deleteMedium(m) {
      const items = this._items(), i = items.indexOf(native.media(String(m)));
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
    constructor(k) { if (k !== KEY) throw new TypeError('Illegal constructor'); Object.defineProperty(this, KEY, { value: true }); }
    get type() { return 'text/css'; }
    get href() {
      // E231-M2: of an imported one: against the sheet it is imported in.
      if (this._rule) {
        const { _sheet } = this._rule;
        try { return new g.URL(this._rule._href, _sheet && _sheet.href || g.document.baseURI).href; } catch (e) { return null; }
      }
      return this._node && this._node.localName === 'link' ? this._node.href : null;
    }
    get ownerNode() { const n = this._node; return n && sheetOf(n) === this ? n : null; }
    get parentStyleSheet() { return this._rule && this._rule._sheet || null; }
    get title() { const n = this._node, t = n && n.getRootNode().nodeType !== 11 && n.getAttribute('title'); return t || null; }
    get media() {
      if (this._rule) return this._rule.media;
      if (!this._mediaList) {
        this._mediaList = this._node
          ? mediaList(() => native.media(this._node.getAttribute('media') || ''), (v) => this._node.setAttribute('media', v))
          : mediaList(() => this._media, (v) => { this._media = v; });
      }
      return this._mediaList;
    }
    set media(v) { this.media.mediaText = v; }
    get disabled() { return this._node ? native.isOff(this._node) : !!this._disabled; }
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
      this._doc = g.document;
      this._media = typeof options.media === 'string' ? native.media(options.media) : options.media && options.media.mediaText !== undefined ? options.media.mediaText : '';
      this._disabled = !!options.disabled;
      this._constructed = true;
      if (options.baseURL !== undefined) {
        try { this._base = new g.URL(String(options.baseURL), g.document.baseURI).href; } catch (e) {
          throw new DOMException("Failed to construct 'CSSStyleSheet': The base URL is invalid.", 'NotAllowedError');
        }
      }
    }
    get ownerRule() { return this._rule && this._rule._sheet ? this._rule : null; }
    get cssRules() { this._fresh(); return this._list || (this._list = ruleList(this._rules)); }
    get rules() { return this.cssRules; }
    insertRule(rule, i = 0) { this._fresh(); if (this._constructed && /^\s*@import/i.test(rule)) throw syntax("Failed to execute 'insertRule' on 'CSSStyleSheet': Can't insert @import rules into a constructed stylesheet."); return insert(this, rule, i, this, null); }
    deleteRule(i) { this._fresh(); remove(this, i, this); }
    addRule(sel = 'undefined', style = 'undefined', i) {
      this._fresh();
      insert(this, sel + ' { ' + style + ' }', i === undefined ? this._rules.length : i, this, null);
      return -1;
    }
    removeRule(i = 0) { this.deleteRule(i); }
    replaceSync(text) {
      if (!this._constructed) throw new DOMException("Failed to execute 'replaceSync' on 'CSSStyleSheet': Can't call replaceSync on non-constructed CSSStyleSheets.", 'NotAllowedError');
      // `@import` is left out of a constructed sheet.
      this._read(String(text));
      this._commit();
    }
    replace(text) {
      try { this.replaceSync(text); } catch (e) { return Promise.reject(e); }
      return Promise.resolve(this);
    }
    // The rules again from the source, when it is not what they were read from.
    _fresh() {
      if (this._rule && !this._seen) {
        let top = this._rule._sheet;
        while (top && top._rule) top = top._rule._sheet;
        if (top && top._node) this._read(native.imported(top._node, this.href || ''));
        this._seen = true;
      }
      if (!this._node) return;
      const now = native.version(this._node);
      if (now === this._seen) return;
      const src = native.source(this._node);
      if (src !== this._source || this._made && !native.kept(this._node)) {
        this._read(native.text(this._node)); // (throws each time for a sheet of another origin)
        this._source = src;
        this._made = false;
      }
      this._seen = now;
    }
    _read(css) {
      this._rules.length = 0;
      let state = 0;
      for (const f of scan(css)) {
        const r = make(f, this, null), next = r ? after(state, r) : -1;
        // (E231-M2: one that is out of order is dropped.)
        if (next < 0 || this._constructed && r instanceof CSSImportRule) continue;
        state = next;
        this._rules.push(r);
      }
    }
    // E231-M1: the prefixes of its `@namespace`s, each with its namespace.
    _namespaces() {
      const out = [];
      for (const r of this._rules) {
        if (r instanceof CSSNamespaceRule) out.push(r._prefix, r._uri);
        else if (!(r instanceof CSSImportRule || r instanceof CSSLayerStatementRule)) break;
      }
      return out;
    }
    // The rules changed: all, or `remove` were taken out at `at`, and `rule` put there (E171-M1).
    _commit(at, remove, rule) {
      if (this._node) {
        const known = at !== undefined && native.splice(this._node, at, remove, rule && rule._css());
        if (!known) native.commit(this._node, this._rules.map((r) => r._css()));
        this._made = true;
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
      if (this._text === undefined) {
        this._text = this._rules.map((r) => r._css()).join('\n');
        if (this._base) this._text = native.absolute(this._text, this._base);
      }
      return this._text;
    }
  }

  // The sheet of a `<style>` / `<link>`, the same object while it is one.
  const owned = new WeakMap();
  function sheetOf(node) {
    // (E232-M3: a `<style>` also in a document that is not shown.)
    if (!node.isConnected || (node.localName === 'link' && !node.ownerDocument.defaultView)) return null;
    if (node.localName === 'link' && !/(^|\s)stylesheet(\s|$)/i.test(node.getAttribute('rel') || '')) return null;
    let s = owned.get(node);
    if (node.localName === 'link' && node.hasAttribute('disabled')) { // E231-M3: then it has none
      if (s) s._node = null;
      owned.delete(node);
      return null;
    }
    if (!s) {
      s = new CSSStyleSheet();
      s._constructed = false;
      s._node = node;
      s._source = undefined;
      owned.set(node, s);
    }
    return s;
  }
  for (const [P, local] of [[g.HTMLStyleElement, 'style'], [g.SVGStyleElement, 'style'], [g.HTMLLinkElement, 'link']]) {
    if (!P) continue;
    define(P.prototype, {
      get sheet() {
        if (!(this instanceof P)) throw new TypeError('Illegal invocation');
        return this.localName === local ? sheetOf(this) : null;
      },
    });
  }

  class StyleSheetList {
    constructor(k) { if (k !== KEY) throw new TypeError('Illegal constructor'); Object.defineProperty(this, KEY, { value: true }); }
    get length() { return this._sheets().length; }
    item(i) { return this._sheets()[i >>> 0] || null; }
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
  const adoptable = (s, P, root) => {
    // (E231-M2: one of another frame is a sheet too, but of another document.)
    const foreign = s && typeof s === 'object' && !(s instanceof CSSStyleSheet) && s[Symbol.toStringTag] === 'CSSStyleSheet';
    if (foreign || s instanceof CSSStyleSheet && s._constructed && s._doc !== (root.nodeType === 9 ? root : root.ownerDocument)) {
      throw new DOMException("Failed to set the 'adoptedStyleSheets' property on '" + P.name + "': Sharing constructed stylesheets in multiple documents is not allowed", 'NotAllowedError');
    }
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
        if (typeof k === 'string' && /^\d+$/.test(k)) adoptable(v, P, root);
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
        for (const s of list) adoptable(s, P, this);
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
    CSSFontFaceRule, CSSFontFaceDescriptors, CSSFontFeatureValuesRule, CSSFontFeatureValuesMap, CSSPageRule, CSSPageDescriptors, CSSMarginRule, CSSCounterStyleRule, CSSPropertyRule, CSSPositionTryRule, CSSPositionTryDescriptors, CSSImportRule, CSSNamespaceRule, CSSRuleList,
    MediaList, StyleSheet, CSSStyleSheet, StyleSheetList,
  };
  Object.defineProperty(g.CSS, Symbol.toStringTag, { value: 'CSS', configurable: true });
  for (const C of [CSSRuleList, StyleSheetList]) Object.defineProperty(C.prototype, Symbol.iterator, { value: Array.prototype.values, writable: true, configurable: true });
  for (const [name, C] of Object.entries(ifaces)) {
    // E231-M5: as Web IDL has them.
    for (const [k, d] of Object.entries(Object.getOwnPropertyDescriptors(C.prototype))) {
      if (k === 'constructor' || k[0] === '_' || C.prototype instanceof CSSStyleDeclaration || typeof d.value === 'number') continue;
      if (d.get) d.get = guarded(name, k, d.get, 0);
      if (d.set) d.set = guarded(name, k, d.set, 0);
      if (d.value) d.value = guarded(name, k, d.value, d.value.length);
      Object.defineProperty(C.prototype, k, { ...d, enumerable: true });
    }
    Object.defineProperty(C, 'length', { value: 0, configurable: true });
    Object.defineProperty(C.prototype, Symbol.toStringTag, { value: name, configurable: true });
    Object.defineProperty(g, name, { value: C, writable: true, configurable: true });
  }
})
