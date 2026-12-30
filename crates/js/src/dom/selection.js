// E101-M2: the `Selection` interface (Selection API) over the natives of
// `selection.rs`. Evaluated once per script context by `selection::install`;
// `n` holds `get()` (`[anchorNode, anchorOffset, focusNode, focusOffset]` or
// null), `set(aNode, aOffset, fNode, fOffset)`, `clear()`, `add(range)`,
// `range()` (the associated Range or null), `cmp(nodeA, offsetA, nodeB,
// offsetB)`, `text()`, `inDoc(node)` and `index(node)` (among its siblings).
// `next(node, offset, forward)` is the point one character on.
// shortcut: no `getComposedRanges()`; add it with shadow-tree selections.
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

  // E108-M5: the comparison and insertion members of Range (DOM §5.5), over
  // `n.cmp`; `undefined` from it means the two points are in different trees.
  // shortcut: ranges are not live, so only this range follows the splits and
  // insertions of `insertNode`; make them live when a site keeps ranges over
  // edits.
  const index = (v) => n.index(v);
  const how = { START_TO_START: 0, START_TO_END: 1, END_TO_END: 2, END_TO_START: 3 };
  for (const [k, v] of Object.entries(how)) {
    defineProperty(Range, k, { value: v, enumerable: true });
    defineProperty(Range.prototype, k, { value: v, enumerable: true });
  }
  // E157-M4: `StaticRange` and what it shares with `Range` (DOM §5.4).
  class AbstractRange { constructor() { throw new TypeError('Illegal constructor'); } }
  const parts = ['startContainer', 'startOffset', 'endContainer', 'endOffset'];
  const StaticRange = class StaticRange {
    #r;
    constructor(init) {
      if (init === null || typeof init !== 'object') throw new TypeError('The argument is not a StaticRangeInit');
      this.#r = parts.map((k) => {
        if (init[k] === undefined) throw new TypeError(`The member '${k}' is required`);
        return k.endsWith('Offset') ? ulong(init[k]) : node(init[k]);
      });
      if ([this.#r[0], this.#r[2]].some((v) => v.nodeType === DOCTYPE || v.nodeType === 2)) {
        fail('InvalidNodeTypeError', 'The node is a doctype or an attribute');
      }
    }
    static part(r, i) { return r.#r[i]; }
  };
  const { part } = StaticRange;
  delete StaticRange.part;
  const get = (k, f) => defineProperty(StaticRange.prototype, k, { get: f, enumerable: true, configurable: true });
  parts.forEach((k, i) => get(k, function () { return part(this, i); }));
  get('collapsed', function () { return part(this, 0) === part(this, 2) && part(this, 1) === part(this, 3); });
  for (const C of [Range, StaticRange]) {
    Object.setPrototypeOf(C, AbstractRange);
    Object.setPrototypeOf(C.prototype, AbstractRange.prototype);
  }
  for (const [name, C] of Object.entries({ AbstractRange, StaticRange })) {
    defineProperty(C.prototype, Symbol.toStringTag, { value: name, configurable: true });
    defineProperty(g, name, { value: C, writable: true, configurable: true });
  }
  // Where (v, offset) lies against the range: -1 before, 1 after, 0 inside,
  // undefined in another tree; the point is validated first.
  const where = (r, v, offset) => {
    node(v);
    offset = ulong(offset);
    if (n.cmp(v, 0, r.startContainer, r.startOffset) === undefined) return undefined;
    point(v, offset);
    if (n.cmp(v, offset, r.startContainer, r.startOffset) < 0) return -1;
    return n.cmp(v, offset, r.endContainer, r.endOffset) > 0 ? 1 : 0;
  };
  // DOM "ensure pre-insertion validity" of `v` into `parent` before `child`.
  const insertable = (v, parent, child) => {
    const t = parent.nodeType;
    if (t !== 1 && t !== 9 && t !== 11) fail('HierarchyRequestError', 'The parent cannot have children');
    for (let a = parent; a; a = a.parentNode || (a.nodeType === 11 ? a.host : null)) {
      if (a === v) fail('HierarchyRequestError', 'The node is an ancestor of the parent');
    }
    if (child && child.parentNode !== parent) fail('NotFoundError', 'The child is not in the parent');
    const k = v.nodeType;
    if (![1, 3, 4, 7, 8, 10, 11].includes(k) || (k === 3 && t === 9) || (k === 10 && t !== 9)) {
      fail('HierarchyRequestError', 'The node cannot be inserted here');
    }
    if (t !== 9) return;
    const kids = Array.from(parent.childNodes);
    const after = child ? kids.slice(kids.indexOf(child)) : [];
    const elements = k === 11 ? Array.from(v.childNodes).filter((c) => c.nodeType === 1).length : k === 1 ? 1 : 0;
    if (k === 11 && Array.from(v.childNodes).some((c) => c.nodeType === 3)) fail('HierarchyRequestError', 'Text in a document');
    if (elements > 1 || (elements && (parent.documentElement || after.some((c) => c.nodeType === 10)))) {
      fail('HierarchyRequestError', 'A document has one element, after its doctype');
    }
    if (k === 10 && (parent.doctype || kids.slice(0, child ? kids.indexOf(child) : kids.length).some((c) => c.nodeType === 1))) {
      fail('HierarchyRequestError', 'A document has one doctype, before its element');
    }
  };
  Object.assign(Range.prototype, {
    detach() {},
    compareBoundaryPoints(type, source) {
      range(source);
      type = Number(type) & 0xffff;
      if (type > 3) fail('NotSupportedError', 'Unknown comparison');
      const ends = (r, end) => (end ? [r.endContainer, r.endOffset] : [r.startContainer, r.startOffset]);
      // START_TO_START, START_TO_END, END_TO_END, END_TO_START: (this end?, source end?).
      const [mine, theirs] = [[false, false], [true, false], [true, true], [false, true]][type];
      const [a, b] = [ends(this, mine), ends(source, theirs)];
      const c = n.cmp(a[0], a[1], b[0], b[1]);
      if (c === undefined) fail('WrongDocumentError', 'The ranges are in different trees');
      return c;
    },
    isPointInRange(v, offset) { return where(this, v, offset) === 0; },
    comparePoint(v, offset) {
      const c = where(this, v, offset);
      if (c === undefined) fail('WrongDocumentError', 'The point is in another tree');
      return c;
    },
    intersectsNode(v) {
      node(v);
      if (n.cmp(v, 0, this.startContainer, this.startOffset) === undefined) return false;
      const parent = v.parentNode;
      if (!parent) return true;
      const i = index(v);
      return n.cmp(parent, i, this.endContainer, this.endOffset) < 0
        && n.cmp(parent, i + 1, this.startContainer, this.startOffset) > 0;
    },
    insertNode(v) {
      node(v);
      const start = this.startContainer, so = this.startOffset;
      const t = start.nodeType;
      if (t === 7 || t === 8 || (t === 3 && !start.parentNode) || start === v) {
        fail('HierarchyRequestError', 'Cannot insert here');
      }
      let ref = t === 3 ? start : start.childNodes[so] || null;
      const parent = ref ? ref.parentNode : start;
      insertable(v, parent, ref);
      // This range's points, moved as a live range's would be.
      const pts = [[start, so], [this.endContainer, this.endOffset]];
      const shift = (p, i, d) => { for (const q of pts) if (q[0] === p && q[1] > i) q[1] += d; };
      if (t === 3) {
        ref = start.splitText(so);
        for (const q of pts) if (q[0] === start && q[1] > so) [q[0], q[1]] = [ref, q[1] - so];
        shift(parent, index(start), 1);
      }
      if (v === ref) ref = v.nextSibling;
      if (v.parentNode) {
        const p = v.parentNode, i = index(v);
        v.remove();
        shift(p, i, -1);
      }
      const at = ref ? index(ref) : parent.childNodes.length;
      const count = v.nodeType === 11 ? v.childNodes.length : 1;
      parent.insertBefore(v, ref);
      const wasCollapsed = pts[0][0] === pts[1][0] && pts[0][1] === pts[1][1];
      shift(parent, at, count);
      if (wasCollapsed) pts[1] = [parent, at + count];
      this.setStart(...pts[0]);
      this.setEnd(...pts[1]);
    },
    surroundContents(v) {
      node(v);
      // A non-Text node holding one boundary but not the other is partially selected.
      const holds = (a, c) => a === c || a.contains(c);
      for (const [x, y] of [[this.startContainer, this.endContainer], [this.endContainer, this.startContainer]]) {
        for (let a = x; a; a = a.parentNode) {
          if (a.nodeType !== 3 && !holds(a, y)) fail('InvalidStateError', 'The range partially selects a non-Text node');
        }
      }
      const k = v.nodeType;
      if (k === 9 || k === 10 || k === 11) fail('InvalidNodeTypeError', 'Cannot surround with this node');
      const fragment = this.extractContents();
      while (v.firstChild) v.removeChild(v.firstChild);
      this.insertNode(v);
      v.appendChild(fragment);
      this.selectNode(v);
    },
  });
  for (const k of ['detach', 'compareBoundaryPoints', 'isPointInRange', 'comparePoint', 'intersectsNode', 'insertNode', 'surroundContents']) {
    defineProperty(Range.prototype, k, { enumerable: true });
  }

  // Where the caret at a point is; in an empty block, the block.
  const caret = ([v, offset]) => {
    const r = new Range();
    r.setStart(v, offset);
    const box = r.getBoundingClientRect();
    if (box.height || v.nodeType === 3) return box;
    const child = v.childNodes[offset], before = v.childNodes[offset - 1], of = child || before;
    if (of && of.nodeType === 3) return caret([of, child ? 0 : of.length]);
    const rect = (of && of.nodeType === 1 ? of : v).getBoundingClientRect();
    // After a line break it is on the next line.
    return !child && before && before.localName === 'br' ? new g.DOMRect(rect.x, rect.bottom, 0, rect.height) : rect;
  };
  const sameLine = (a, b) => Math.min(a.bottom, b.bottom) - Math.max(a.top, b.top) > Math.min(a.height, b.height) / 2;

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
    // E153-M9
    // shortcut: only in an editing host, not by sentence or paragraph, and lines have no
    // memory of the column; when a page moves the selection of its text so.
    modify(alter, direction, granularity) {
      const s = n.get();
      [alter, direction, granularity] = [alter, direction, granularity].map((v) => String(v).toLowerCase());
      if (!s || (alter !== 'move' && alter !== 'extend')) return;
      const forward = direction === 'forward' || direction === 'right';
      if (!forward && direction !== 'backward' && direction !== 'left') return;
      let at = [s[2], s[3]];
      const next = (p) => n.next(p[0], p[1], forward);
      if (granularity === 'character') {
        const r = n.range();
        if (alter === 'move' && !collapsed(s)) at = forward ? [r.endContainer, r.endOffset] : [r.startContainer, r.startOffset];
        else at = next(at) || at;
      } else if (granularity === 'word') {
        for (let p, inWord = false; (p = next(at)); at = p) {
          const r = new Range();
          r.setStart(...(forward ? at : p));
          r.setEnd(...(forward ? p : at));
          const word = /[\p{L}\p{N}_]/u.test(r.toString());
          if (inWord && !word) break;
          inWord = word;
        }
      } else if (granularity === 'documentboundary') {
        for (let p; (p = next(at));) at = p;
      } else if (granularity === 'lineboundary' || granularity === 'line') {
        const from = caret(at);
        let p = next(at);
        for (; p && sameLine(from, caret(p)); p = next(p)) at = p;
        if (granularity === 'line' && p) {
          const line = caret(p), off = (q) => Math.abs(caret(q).left - from.left);
          at = p;
          while ((p = next(p)) && sameLine(line, caret(p)) && off(p) <= off(at)) at = p;
        }
      } else return;
      n.set(...(alter === 'extend' ? s.slice(0, 2) : at), ...at);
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
      const i = index(v);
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
    toString() {
      // E191-M3: that of the text field with the focus (as Chrome).
      const at = document.activeElement;
      const field = at && (at.localName === 'textarea' || (at.localName === 'input' && at.type !== 'password'));
      const text = field && typeof at.selectionStart === 'number' ? at.value.slice(at.selectionStart, at.selectionEnd) : '';
      return text || n.text();
    }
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
