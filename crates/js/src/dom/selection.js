// E101-M2: the `Selection` interface (Selection API) over the natives of
// `selection.rs`. Evaluated once per script context by `selection::install`;
// `n` holds `get()` (`[anchorNode, anchorOffset, focusNode, focusOffset]` or
// null), `set(aNode, aOffset, fNode, fOffset)`, `clear()`, `add(range)`,
// `range()` (the associated Range or null), `cmp(nodeA, offsetA, nodeB,
// offsetB)`, `text()` and `inDoc(node)`.
// shortcut: no `modify()` and no `getComposedRanges()`; add them with caret
// movement by word / line and shadow-tree selections.
(function (n, document) {
  'use strict';
  const g = globalThis;
  const defineProperty = Object.defineProperty;
  const { Range, DOMException } = g;
  const fail = (name, message) => { throw new DOMException(message, name); };
  const DOCTYPE = 10;
  const length = (node) => {
    switch (node.nodeType) {
      case DOCTYPE: return 0;
      case 3: case 4: case 7: case 8: return node.length;
      default: return node.childNodes.length;
    }
  };
  // WebIDL: a Node argument, an `unsigned long` one.
  const node = (v) => {
    if (!(v instanceof g.Node)) throw new TypeError('The argument is not a Node');
    return v;
  };
  const ulong = (v) => v >>> 0;
  // A boundary point as "set the start or end" of a range validates it.
  const point = (v, offset) => {
    if (v.nodeType === DOCTYPE) fail('InvalidNodeTypeError', 'The node is a doctype');
    if (offset > length(v)) fail('IndexSizeError', 'The offset is greater than the node\'s length');
  };
  const range = (v) => {
    if (!(v instanceof Range)) throw new TypeError('The argument is not a Range');
    return v;
  };
  const collapsed = (s) => s[0] === s[2] && s[1] === s[3];

  class Selection {
    constructor() { throw new TypeError('Illegal constructor'); }
    getRangeAt(index) {
      const r = n.range();
      if (ulong(index) !== 0 || !r) fail('IndexSizeError', 'There is no range at that index');
      return r;
    }
    addRange(r) {
      range(r);
      if (!n.inDoc(r.startContainer) || n.get()) return;
      n.add(r);
    }
    removeRange(r) {
      if (n.range() !== range(r)) fail('NotFoundError', 'The range is not in the selection');
      n.clear();
    }
    removeAllRanges() { n.clear(); }
    empty() { n.clear(); }
    collapse(v, offset) {
      if (v === null || v === undefined) return n.clear();
      offset = ulong(offset);
      point(node(v), offset);
      if (n.inDoc(v)) n.set(v, offset, v, offset);
    }
    setPosition(v, offset) { return this.collapse(v, offset); }
    collapseToStart() {
      const r = n.range();
      if (!r) fail('InvalidStateError', 'The selection is empty');
      n.set(r.startContainer, r.startOffset, r.startContainer, r.startOffset);
    }
    collapseToEnd() {
      const r = n.range();
      if (!r) fail('InvalidStateError', 'The selection is empty');
      n.set(r.endContainer, r.endOffset, r.endContainer, r.endOffset);
    }
    extend(v, offset) {
      offset = ulong(offset);
      if (!n.inDoc(node(v))) return;
      const s = n.get();
      if (!s) fail('InvalidStateError', 'The selection is empty');
      point(v, offset);
      n.set(s[0], s[1], v, offset);
    }
    setBaseAndExtent(anchorNode, anchorOffset, focusNode, focusOffset) {
      if (arguments.length < 4) throw new TypeError('setBaseAndExtent needs 4 arguments');
      [anchorOffset, focusOffset] = [ulong(anchorOffset), ulong(focusOffset)];
      if (anchorOffset > length(node(anchorNode)) || focusOffset > length(node(focusNode))) {
        fail('IndexSizeError', 'The offset is greater than the node\'s length');
      }
      if (!n.inDoc(anchorNode) || !n.inDoc(focusNode)) return;
      n.set(anchorNode, anchorOffset, focusNode, focusOffset);
    }
    selectAllChildren(v) {
      if (node(v).nodeType === DOCTYPE) fail('InvalidNodeTypeError', 'The node is a doctype');
      if (n.inDoc(v)) n.set(v, 0, v, v.childNodes.length);
    }
    containsNode(v, allowPartial) {
      const r = n.range();
      if (!n.inDoc(node(v)) || !r) return false;
      // The boundary points before and after the node.
      const p = v.parentNode;
      const i = p ? Array.prototype.indexOf.call(p.childNodes, v) : 0;
      const [a, b] = p ? [[p, i], [p, i + 1]] : [[v, 0], [v, length(v)]];
      const before = n.cmp(a[0], a[1], r.endContainer, r.endOffset);
      const after = n.cmp(b[0], b[1], r.startContainer, r.startOffset);
      if (allowPartial) return before < 0 && after > 0;
      return n.cmp(a[0], a[1], r.startContainer, r.startOffset) >= 0
        && n.cmp(b[0], b[1], r.endContainer, r.endOffset) <= 0;
    }
    deleteFromDocument() {
      const r = n.range();
      if (r) r.deleteContents();
    }
    toString() { return n.text(); }
  }
  const getters = {
    anchorNode: (s) => (s ? s[0] : null),
    anchorOffset: (s) => (s ? s[1] : 0),
    focusNode: (s) => (s ? s[2] : null),
    focusOffset: (s) => (s ? s[3] : 0),
    isCollapsed: (s) => !s || collapsed(s),
    rangeCount: (s) => (s ? 1 : 0),
    type: (s) => (!s ? 'None' : collapsed(s) ? 'Caret' : 'Range'),
    direction: (s) => (!s || collapsed(s) ? 'none'
      : n.cmp(s[0], s[1], s[2], s[3]) > 0 ? 'backward' : 'forward'),
  };
  for (const k of Object.keys(getters)) {
    defineProperty(Selection.prototype, k, {
      get() { return getters[k](n.get()); }, enumerable: true, configurable: true });
  }
  for (const k of Object.getOwnPropertyNames(Selection.prototype)) {
    if (k !== 'constructor' && !(k in getters)) {
      defineProperty(Selection.prototype, k, { enumerable: true });
    }
  }
  defineProperty(Selection.prototype, Symbol.toStringTag, { value: 'Selection', configurable: true });
  defineProperty(g, 'Selection', { value: Selection, writable: true, configurable: true });

  const selection = Object.create(Selection.prototype);
  const getSelection = function getSelection() { return selection; };
  defineProperty(g, 'getSelection', { value: getSelection, writable: true, enumerable: true, configurable: true });
  // A document without a browsing context has no selection.
  const proto = g.Document ? g.Document.prototype : document;
  defineProperty(proto, 'getSelection', { value: function getSelection() {
    return this === document ? selection : null;
  }, writable: true, enumerable: true, configurable: true });
})
