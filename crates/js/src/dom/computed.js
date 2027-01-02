// E108-M3: `getComputedStyle(element, pseudo)`: a live, read-only
// `CSSStyleDeclaration`. Each property asks `native.value`, so the answer is
// the style as it is now.
(function (native) {
  'use strict';
  const g = globalThis;
  const { DOMException } = g;
  const NAMES = native.names;
  // E231-M5: what every declaration block has is `CSSStyleDeclaration`'s, the properties are
  // `CSSStyleProperties`'.
  const proto = g.CSSStyleProperties.prototype;
  class CSSStyleDeclaration { constructor() { throw new TypeError('Illegal constructor'); } }
  for (const k of ['cssText', 'length', 'item', 'getPropertyValue', 'getPropertyPriority', 'setProperty', 'removeProperty']) {
    Object.defineProperty(CSSStyleDeclaration.prototype, k, { ...Object.getOwnPropertyDescriptor(proto, k), enumerable: true });
    delete proto[k];
  }
  Object.defineProperty(CSSStyleDeclaration.prototype, Symbol.toStringTag, { value: 'CSSStyleDeclaration', configurable: true });
  Object.defineProperty(CSSStyleDeclaration.prototype, Symbol.iterator, { value: Array.prototype.values, writable: true, configurable: true });
  Object.defineProperty(proto, Symbol.toStringTag, { value: 'CSSStyleProperties', configurable: true });
  Object.setPrototypeOf(proto, CSSStyleDeclaration.prototype);
  Object.setPrototypeOf(g.CSSStyleProperties, CSSStyleDeclaration);
  Object.defineProperty(g, 'CSSStyleDeclaration', { value: CSSStyleDeclaration, writable: true, configurable: true });
  Object.defineProperty(g, 'CSSStyleProperties', { enumerable: false });
  // E146-M4: kept: a literal is compiled each time it is reached.
  const WEBKIT = /^[wW]ebkit(?=[A-Z])/, UPPER = /[A-Z]/g, INDEX = /^(0|[1-9]\d*)$/;
  const NAME = /^([a-z-]|Webkit[A-Z])/;
  const kebab = (k) => (k === 'cssFloat' ? 'float'
    : k.replace(WEBKIT, '-webkit').replace(UPPER, (c) => '-' + c.toLowerCase()));
  const index = (k) => (typeof k === 'string' && INDEX.test(k) ? +k : -1);
  const readOnly = (name) => new DOMException("Failed to execute 'setProperty' on 'CSSStyleDeclaration': These styles are computed, and therefore the '" + name + "' property is read-only.", 'NoModificationAllowedError');

  const needed = (args, n, name) => {
    if (args.length < n) throw new TypeError("Failed to execute '" + name + "' on 'CSSStyleDeclaration': " + n + ' argument(s) required, but only ' + args.length + ' present.');
  };

  // (One function for all, as on a prototype: pages compare styles by what is in them.)
  const parts = new WeakMap();
  const of = (style) => {
    const p = parts.get(style);
    if (!p) throw new TypeError('Illegal invocation');
    return p;
  };
  const methods = {
    getPropertyValue(name) {
      const { get } = of(this);
      needed(arguments, 1, 'getPropertyValue');
      const v = get(String(name));
      return v === undefined ? '' : v;
    },
    getPropertyPriority(name) { of(this); needed(arguments, 1, 'getPropertyPriority'); return ''; },
    item(i) { const { nth } = of(this); needed(arguments, 1, 'item'); return nth(i >>> 0) || ''; },
    setProperty(name, value) { of(this); needed(arguments, 2, 'setProperty'); throw readOnly(String(name)); },
    removeProperty(name) { of(this); needed(arguments, 1, 'removeProperty'); throw readOnly(String(name)); },
    [Symbol.iterator]: function* () { yield* of(this).names(); },
  };

  function getComputedStyle(element, pseudo = '') {
    if (!native.element(element)) { // E182-M1: also one of a frame
      throw new TypeError("Failed to execute 'getComputedStyle' on 'Window': parameter 1 is not of type 'Element'.");
    }
    pseudo = pseudo === null ? '' : String(pseudo);
    // An unknown pseudo-element: an empty declaration (Chrome).
    const known = native.pseudo(pseudo);
    // E182-M2: none while the element is in no page.
    const names = () => (known && native.shown(element) ? NAMES.concat(native.custom(element, pseudo)) : []);
    const nth = (i) => (i < NAMES.length ? known && native.shown(element) && NAMES[i] || undefined : names()[i]);
    const get = (name) => (known ? native.value(element, pseudo, name) : NAMES.includes(name) ? '' : undefined);
    const own = { get length() { return names().length; }, cssText: '', parentRule: null };
    const target = Object.create(proto);
    const style = new Proxy(target, {
      get(t, k) {
        if (k === Symbol.toStringTag) return 'CSSStyleProperties';
        if (typeof k === 'symbol') return k in methods ? methods[k] : Reflect.get(t, k);
        if (k in own) return own[k];
        if (Object.prototype.hasOwnProperty.call(methods, k)) return methods[k];
        const i = index(k);
        if (i >= 0) return nth(i);
        if (k !== 'constructor' && NAME.test(k)) {
          const v = get(kebab(k));
          if (v !== undefined) return v;
        }
        return k in Object.prototype || k === 'constructor' ? Reflect.get(t, k) : undefined;
      },
      set(t, k, v) {
        if (typeof k === 'string' && (index(k) >= 0 || k in own || get(kebab(k)) !== undefined || k in proto && !(k in methods))) {
          throw new DOMException("Failed to set the '" + k + "' property on 'CSSStyleDeclaration': These styles are computed, and therefore the '" + kebab(k) + "' property is read-only.", 'NoModificationAllowedError');
        }
        return Reflect.set(t, k, v);
      },
      has(t, k) {
        if (typeof k !== 'string') return k in methods || Reflect.has(t, k);
        if (k in own || k in methods) return true;
        const i = index(k);
        return i >= 0 ? i < names().length : get(kebab(k)) !== undefined || Reflect.has(t, k);
      },
      ownKeys(t) { return names().map((_, i) => String(i)).concat(Reflect.ownKeys(t)); },
      getOwnPropertyDescriptor(t, k) {
        const i = index(k);
        const name = i >= 0 && nth(i);
        if (name) return { value: name, writable: false, enumerable: true, configurable: true };
        return Reflect.getOwnPropertyDescriptor(t, k);
      },
    });
    parts.set(style, { get, nth, names });
    return style;
  }
  Object.defineProperty(g, 'getComputedStyle', { value: getComputedStyle, writable: true, enumerable: true, configurable: true });

})
