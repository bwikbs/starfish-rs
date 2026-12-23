// E157-M2: `XPathEvaluator`, `XPathExpression`, `XPathResult` and the methods of
// `Document` (DOM §8), over the natives of `xpath.rs`.
(function (native) {
  'use strict';
  const g = globalThis;
  const { Attr, Document, DOMException, Node } = g;
  const define = Object.defineProperty;
  const TYPES = ['ANY_TYPE', 'NUMBER_TYPE', 'STRING_TYPE', 'BOOLEAN_TYPE', 'UNORDERED_NODE_ITERATOR_TYPE',
    'ORDERED_NODE_ITERATOR_TYPE', 'UNORDERED_NODE_SNAPSHOT_TYPE', 'ORDERED_NODE_SNAPSHOT_TYPE',
    'ANY_UNORDERED_NODE_TYPE', 'FIRST_ORDERED_NODE_TYPE'];
  const KEY = Symbol('new');
  const only = (key) => { if (key !== KEY) throw new TypeError('Illegal constructor'); };
  const need = (list, n) => {
    if (list.length < n) throw new TypeError(`${n} arguments required, but only ${list.length} present.`);
  };

  // Web IDL "call a user object's operation", for the callback interface `XPathNSResolver`;
  // what it throws is reported, and there is no namespace then.
  function lookup(resolver, prefix) {
    try {
      return ask(resolver, prefix);
    } catch (e) {
      g.reportError(e);
      return null;
    }
  }
  function ask(resolver, prefix) {
    let f = resolver, self;
    if (typeof resolver !== 'function') {
      f = resolver.lookupNamespaceURI;
      if (typeof f !== 'function') throw new TypeError('lookupNamespaceURI is not a function');
      self = resolver;
    }
    const ns = Reflect.apply(f, self, [prefix]);
    return ns === null || ns === undefined ? null : `${ns}`;
  }

  class XPathExpression {
    #text; #namespaces;
    constructor(key, text, resolver = null) {
      only(key);
      if (resolver !== null && typeof resolver !== 'object' && typeof resolver !== 'function') {
        throw new TypeError('The resolver is not an object.');
      }
      this.#text = `${text}`;
      const prefixes = native.prefixes(this.#text);
      if (!prefixes) throw new DOMException(`'${text}' is not a valid XPath expression.`, 'SyntaxError');
      this.#namespaces = prefixes.map((p) => {
        const ns = resolver && lookup(resolver, p);
        if (ns === null) throw new DOMException(`The prefix '${p}' has no namespace.`, 'NamespaceError');
        return ns;
      });
    }
    evaluate(contextNode, type = 0, result = null) {
      need(arguments, 1);
      if (!(contextNode instanceof Node)) throw new TypeError('The context is not a Node.');
      type &= 0xffff;
      if (type >= TYPES.length) throw new DOMException('There is no such type of result.', 'NotSupportedError');
      const doc = contextNode.nodeType === 9 ? contextNode : contextNode.ownerDocument;
      let at = contextNode, index;
      if (contextNode instanceof Attr) {
        at = contextNode.ownerElement;
        index = at && [...at.attributes].indexOf(contextNode);
      }
      // shortcut: from an attribute of no element nothing is found; have the engine
      // know such attributes when a page looks from one.
      const value = at === null ? [NaN, '', false][type - 1] ?? []
        : native.run(this.#text, this.#namespaces, doc.contentType === 'text/html', at, index, type);
      if (value === null) throw new TypeError('The expression does not give nodes where they are needed.');
      return new XPathResult(KEY, value, type, doc);
    }
  }

  class XPathResult {
    #type; #value; #doc; #version; #at = 0;
    constructor(key, value, type, doc) {
      only(key);
      this.#type = type || { number: 1, string: 2, boolean: 3 }[typeof value] || 4;
      this.#value = Array.isArray(value)
        ? value.map((n) => (Array.isArray(n) ? n[0].attributes[n[1]] : n)) : value;
      this.#doc = doc;
      this.#version = native.version(doc);
    }
    #of(...types) {
      if (!types.includes(this.#type)) throw new TypeError('The result is not of that type.');
      return this.#value;
    }
    get resultType() { return this.#type; }
    get numberValue() { return this.#of(1); }
    get stringValue() { return this.#of(2); }
    get booleanValue() { return this.#of(3); }
    get singleNodeValue() { return this.#of(8, 9)[0] ?? null; }
    get invalidIteratorState() {
      return (this.#type === 4 || this.#type === 5) && native.version(this.#doc) !== this.#version;
    }
    get snapshotLength() { return this.#of(6, 7).length; }
    iterateNext() {
      const nodes = this.#of(4, 5);
      if (this.invalidIteratorState) {
        throw new DOMException('The document changed since the result was made.', 'InvalidStateError');
      }
      return nodes[this.#at++] ?? null;
    }
    snapshotItem(index) {
      need(arguments, 1);
      return this.#of(6, 7)[index >>> 0] ?? null;
    }
  }

  const base = {
    createExpression(expression, resolver = null) {
      need(arguments, 1);
      return new XPathExpression(KEY, expression, resolver);
    },
    createNSResolver(nodeResolver) {
      need(arguments, 1);
      if (!(nodeResolver instanceof Node)) throw new TypeError('The argument is not a Node.');
      return nodeResolver;
    },
    evaluate(expression, contextNode, resolver = null, type = 0, result = null) {
      need(arguments, 2);
      return new XPathExpression(KEY, expression, resolver).evaluate(contextNode, type);
    },
  };
  class XPathEvaluator {}

  for (const [name, f] of Object.entries(base)) {
    for (const C of [Document, XPathEvaluator]) {
      define(C.prototype, name, { value: f, writable: true, enumerable: true, configurable: true });
    }
  }
  TYPES.forEach((name, value) => {
    for (const o of [XPathResult, XPathResult.prototype]) define(o, name, { value, enumerable: true });
  });
  for (const C of [XPathEvaluator, XPathExpression, XPathResult]) {
    for (const k of Object.getOwnPropertyNames(C.prototype)) {
      if (k !== 'constructor' && !(k in XPathResult && C === XPathResult)) define(C.prototype, k, { enumerable: true });
    }
    define(C.prototype, Symbol.toStringTag, { value: C.name, configurable: true });
    define(g, C.name, { value: C, writable: true, configurable: true });
  }
  define(XPathExpression, 'length', { value: 0 });
  define(XPathResult, 'length', { value: 0 });
})
