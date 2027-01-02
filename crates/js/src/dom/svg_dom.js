// E117-M2: the SVG DOM types (`SVGLength`, `SVGAngle`, the lists, …) and the
// animated attributes of the elements (`rect.width.baseVal`): `baseVal`
// reads the attribute each time and writes it back. E117-M3: `animVal` is
// what SMIL animates it to now. E117-M4: geometry and the animation
// elements. Evaluated by `svg.rs` on first need (see `svg.js`).
(function (native) {
  'use strict';
  const g = globalThis;
  const define = Object.defineProperty;
  const XLINK = 'http://www.w3.org/1999/xlink';
  const methods = (p, obj) => {
    for (const k of Object.keys(obj)) define(p, k, { value: obj[k], writable: true, enumerable: true, configurable: true });
  };
  const accessors = (p, obj) => {
    for (const k of Object.keys(obj)) define(p, k, { get: obj[k][0], set: obj[k][1], enumerable: true, configurable: true });
  };
  const float = (v) => {
    const n = Number(v);
    if (!Number.isFinite(n)) throw new TypeError('The provided float value is non-finite.');
    return n;
  };
  // WebIDL `unsigned short` / `unsigned long` / `long`.
  const uint = (v, bits) => {
    const n = Math.trunc(Number(v));
    return Number.isFinite(n) ? ((n % 2 ** bits) + 2 ** bits) % 2 ** bits : 0;
  };
  const long = (v) => uint(v, 32) | 0;
  const err = (name, msg) => new DOMException(msg || name, name);
  const readOnly = () => err('NoModificationAllowedError', 'The object is read-only.');
  const args = (a, n) => {
    if (a.length < n) throw new TypeError(`${n} argument(s) required, but only ${a.length} present.`);
  };

  // --- interface objects of the types (not constructible) ---
  const S = new WeakMap(); // object → its state
  function type(name, consts) {
    const f = function () { throw new TypeError('Illegal constructor'); };
    define(f, 'name', { value: name, configurable: true });
    const proto = {};
    define(proto, 'constructor', { value: f, writable: true, configurable: true });
    define(proto, Symbol.toStringTag, { value: name, configurable: true });
    define(f, 'prototype', { value: proto, writable: false });
    constants(f, consts);
    define(g, name, { value: f, writable: true, configurable: true });
    return f;
  }
  function constants(f, consts) {
    for (const k of Object.keys(consts || {})) {
      define(f, k, { value: consts[k], enumerable: true });
      define(f.prototype, k, { value: consts[k], enumerable: true });
    }
  }
  const make = (T, state) => {
    const o = Object.create(T.prototype);
    S.set(o, state);
    return o;
  };
  const st = (o) => {
    const s = S.get(o);
    if (!s) throw new TypeError('Illegal invocation');
    return s;
  };

  // --- numbers ---
  const NUM = '[+-]?(?:\\d+\\.?\\d*|\\.\\d+)(?:[eE][+-]?\\d+)?';
  const NUM_RE = new RegExp(`^${NUM}$`);
  const number = (s) => (NUM_RE.test(s = String(s).trim()) ? Number(s) : null);
  // As browsers write a float: at most 6 significant digits.
  const fmt = (n) => String(Number.isInteger(n) ? n + 0 : Number(n.toPrecision(6)));
  // Items of a list attribute (white space and / or one comma between).
  const items = (s) => {
    s = String(s).trim();
    if (s === '') return [];
    const parts = s.split(/\s*,\s*|\s+/);
    return /^,|,$|,\s*,/.test(s) ? null : parts;
  };

  // --- lengths ---
  const UNITS = ['', '', '%', 'em', 'ex', 'px', 'cm', 'mm', 'in', 'pt', 'pc'];
  const CSS_UNITS = ['rem', 'ch', 'ic', 'cap', 'lh', 'rlh', 'vw', 'vh', 'vmin', 'vmax', 'q', 'rex', 'rch',
    'rcap', 'ric', 'vi', 'vb', 'svw', 'svh', 'lvw', 'lvh', 'dvw', 'dvh'];
  const LENGTH_RE = new RegExp(`^(${NUM})(%|[a-zA-Z]+)?$`);
  // `{ n, unit }` or null.
  function parseLength(s) {
    const m = LENGTH_RE.exec(String(s).trim());
    if (!m) return null;
    const unit = (m[2] || '').toLowerCase();
    return UNITS.includes(unit) || CSS_UNITS.includes(unit) ? { n: Number(m[1]), unit } : null;
  }
  const unitType = (unit) => (unit === '' ? 1 : Math.max(0, UNITS.indexOf(unit)));
  const lengthString = (l) => fmt(l.n) + l.unit;
  // The size of the SVG viewport of `el`: its nearest `<svg>` ancestor's
  // `viewBox`, else that element's size.
  function viewport(el) {
    const svg = el && el.parentElement && el.parentElement.closest('svg');
    if (!svg) return null;
    const vb = parseRect(svg.getAttribute('viewBox'));
    if (vb) return [vb.w, vb.h];
    if (svg.parentElement && svg.parentElement.closest('svg')) {
      return [svg.width.baseVal.value, svg.height.baseVal.value];
    }
    const r = svg.getBoundingClientRect();
    return [r.width, r.height];
  }
  const ABSOLUTE = { '': 1, px: 1, in: 96, cm: 96 / 2.54, mm: 96 / 25.4, q: 96 / 101.6, pt: 4 / 3, pc: 16 };
  // One `unit` in user units for `el`, against the viewport side `dir`.
  function factor(unit, el, dir) {
    if (ABSOLUTE[unit]) return ABSOLUTE[unit];
    if (unit === '%') {
      const v = viewport(el);
      if (!v) return 1; // no viewport: as browsers, 1% is 1
      const [w, h] = v;
      return (dir === 'x' ? w : dir === 'y' ? h : Math.sqrt((w * w + h * h) / 2)) / 100;
    }
    const px = el ? native.unitPx(el, unit) : null;
    return px === null ? 0 : px;
  }
  const toUser = (l, el, dir) => l.n * factor(l.unit, el, dir);

  const SVGLength = type('SVGLength', {
    SVG_LENGTHTYPE_UNKNOWN: 0, SVG_LENGTHTYPE_NUMBER: 1, SVG_LENGTHTYPE_PERCENTAGE: 2, SVG_LENGTHTYPE_EMS: 3,
    SVG_LENGTHTYPE_EXS: 4, SVG_LENGTHTYPE_PX: 5, SVG_LENGTHTYPE_CM: 6, SVG_LENGTHTYPE_MM: 7,
    SVG_LENGTHTYPE_IN: 8, SVG_LENGTHTYPE_PT: 9, SVG_LENGTHTYPE_PC: 10,
  });
  // A value holder: `get()`, `set(v)` (absent: read-only), `el`, `dir`.
  const own = (v, el, dir) => ({ get: () => v, set: (n) => { v = n; }, el, dir });
  const writable = (h) => {
    if (!h.set) throw readOnly();
    return h;
  };
  const length = (h) => make(SVGLength, h);
  const unitOf = (t) => {
    if (t < 1 || t > 10) throw err('NotSupportedError', 'Invalid unit type.');
    return UNITS[t];
  };
  accessors(SVGLength.prototype, {
    unitType: [function () { return unitType(st(this).get().unit); }],
    value: [function () { const h = st(this); return toUser(h.get(), h.el, h.dir); }, function (v) {
      const h = st(this), n = float(v), unit = writable(h).get().unit, f = factor(unit, h.el, h.dir);
      h.set({ n: f ? n / f : 0, unit });
    }],
    valueInSpecifiedUnits: [function () { return st(this).get().n; }, function (v) {
      const h = st(this), n = float(v);
      writable(h).set({ n, unit: h.get().unit });
    }],
    valueAsString: [function () { return lengthString(st(this).get()); }, function (v) {
      const h = writable(st(this)), l = parseLength(String(v));
      if (!l) throw err('SyntaxError', 'Invalid length.');
      h.set(l);
    }],
  });
  methods(SVGLength.prototype, {
    newValueSpecifiedUnits(t, v) {
      args(arguments, 2);
      const h = st(this), n = float(v), unit = unitOf(uint(t, 16));
      writable(h).set({ n, unit });
    },
    convertToSpecifiedUnits(t) {
      args(arguments, 1);
      const h = st(this), unit = unitOf(uint(t, 16));
      const user = toUser(writable(h).get(), h.el, h.dir), f = factor(unit, h.el, h.dir);
      h.set({ n: f ? user / f : 0, unit });
    },
  });

  // --- angles ---
  const ANGLE_UNITS = ['', '', 'deg', 'rad', 'grad', 'turn'];
  const ANGLE_RE = new RegExp(`^(${NUM})(deg|rad|grad|turn)?$`, 'i');
  function parseAngle(s) {
    const m = ANGLE_RE.exec(String(s).trim());
    return m ? { n: Number(m[1]), unit: (m[2] || '').toLowerCase() } : null;
  }
  const DEG = { '': 1, deg: 1, rad: 180 / Math.PI, grad: 0.9, turn: 360 };
  const SVGAngle = type('SVGAngle', {
    SVG_ANGLETYPE_UNKNOWN: 0, SVG_ANGLETYPE_UNSPECIFIED: 1, SVG_ANGLETYPE_DEG: 2, SVG_ANGLETYPE_RAD: 3,
    SVG_ANGLETYPE_GRAD: 4,
  });
  const angle = (h) => make(SVGAngle, h);
  const angleUnit = (t) => {
    if (t < 1 || t > 4) throw err('NotSupportedError', 'Invalid unit type.');
    return ANGLE_UNITS[t];
  };
  accessors(SVGAngle.prototype, {
    unitType: [function () { const u = st(this).get().unit; return u === '' ? 1 : [2, 3, 4][['deg', 'rad', 'grad'].indexOf(u)] || 0; }],
    value: [function () { const a = st(this).get(); return a.n * DEG[a.unit]; }, function (v) {
      const h = st(this), n = float(v), unit = writable(h).get().unit;
      h.set({ n: n / DEG[unit], unit });
    }],
    valueInSpecifiedUnits: [function () { return st(this).get().n; }, function (v) {
      const h = st(this), n = float(v);
      writable(h).set({ n, unit: h.get().unit });
    }],
    valueAsString: [function () { const a = st(this).get(); return fmt(a.n) + a.unit; }, function (v) {
      const h = writable(st(this)), a = parseAngle(String(v));
      if (!a) throw err('SyntaxError', 'Invalid angle.');
      h.set(a);
    }],
  });
  methods(SVGAngle.prototype, {
    newValueSpecifiedUnits(t, v) {
      args(arguments, 2);
      const h = st(this), n = float(v), unit = angleUnit(uint(t, 16));
      writable(h).set({ n, unit });
    },
    convertToSpecifiedUnits(t) {
      args(arguments, 1);
      const h = st(this), unit = angleUnit(uint(t, 16)), a = writable(h).get();
      h.set({ n: (a.n * DEG[a.unit]) / DEG[unit], unit });
    },
  });

  // --- numbers, rects, points, matrices, preserveAspectRatio ---
  const SVGNumber = type('SVGNumber');
  accessors(SVGNumber.prototype, {
    value: [function () { return st(this).get(); }, function (v) { const n = float(v); writable(st(this)).set(n); }],
  });
  function parseRect(s) {
    const p = s === null || s === undefined ? null : items(s);
    const n = p && p.length === 4 ? p.map(number) : null;
    return n && n.every((x) => x !== null) && n[2] >= 0 && n[3] >= 0 ? { x: n[0], y: n[1], w: n[2], h: n[3] } : null;
  }
  const SVGRect = type('SVGRect');
  const rectKey = { x: 'x', y: 'y', width: 'w', height: 'h' };
  for (const k of Object.keys(rectKey)) {
    accessors(SVGRect.prototype, {
      [k]: [function () { return st(this).get()[rectKey[k]]; }, function (v) {
        const h = st(this), n = float(v);
        writable(h).set({ ...h.get(), [rectKey[k]]: n });
      }],
    });
  }
  const SVGPoint = type('SVGPoint');
  for (const k of ['x', 'y']) {
    accessors(SVGPoint.prototype, {
      [k]: [function () { return st(this).get()[k]; }, function (v) {
        const h = st(this), n = float(v);
        writable(h).set({ ...h.get(), [k]: n });
      }],
    });
  }
  methods(SVGPoint.prototype, {
    matrixTransform(m) {
      const p = st(this).get(), a = st(m).get();
      return make(SVGPoint, own({ x: a[0] * p.x + a[2] * p.y + a[4], y: a[1] * p.x + a[3] * p.y + a[5] }));
    },
  });
  // A matrix is `[a, b, c, d, e, f]`.
  const mul = (m, a) => [m[0] * a[0] + m[2] * a[1], m[1] * a[0] + m[3] * a[1], m[0] * a[2] + m[2] * a[3],
    m[1] * a[2] + m[3] * a[3], m[0] * a[4] + m[2] * a[5] + m[4], m[1] * a[4] + m[3] * a[5] + m[5]];
  const rad = (d) => (d * Math.PI) / 180;
  const SVGMatrix = type('SVGMatrix');
  const matrix = (h) => make(SVGMatrix, h);
  const free = (m) => matrix(own(m));
  'abcdef'.split('').forEach((k, i) => accessors(SVGMatrix.prototype, {
    [k]: [function () { return st(this).get()[i]; }, function (v) {
      const h = st(this), n = float(v), m = writable(h).get().slice();
      m[i] = n;
      h.set(m);
    }],
  }));
  // An SVGMatrix's values, or a DOMMatrix2DInit dictionary's.
  const M = (o) => (o instanceof SVGMatrix ? st(o).get()
    : [o.a ?? 1, o.b ?? 0, o.c ?? 0, o.d ?? 1, o.e ?? 0, o.f ?? 0].map(float));
  methods(SVGMatrix.prototype, {
    multiply(o) { return free(mul(M(this), M(o))); },
    inverse() {
      const m = M(this), det = m[0] * m[3] - m[1] * m[2];
      if (!det) throw err('InvalidStateError', 'The matrix is not invertible.');
      return free([m[3] / det, -m[1] / det, -m[2] / det, m[0] / det,
        (m[2] * m[5] - m[3] * m[4]) / det, (m[1] * m[4] - m[0] * m[5]) / det]);
    },
    translate(x, y) { return free(mul(M(this), [1, 0, 0, 1, float(x), float(y)])); },
    scale(s) { s = float(s); return free(mul(M(this), [s, 0, 0, s, 0, 0])); },
    scaleNonUniform(x, y) { return free(mul(M(this), [float(x), 0, 0, float(y), 0, 0])); },
    rotate(a) { a = rad(float(a)); return free(mul(M(this), [Math.cos(a), Math.sin(a), -Math.sin(a), Math.cos(a), 0, 0])); },
    rotateFromVector(x, y) {
      x = float(x); y = float(y);
      if (!x || !y) throw err('InvalidAccessError', 'Arguments cannot be zero.');
      const a = Math.atan2(y, x);
      return free(mul(M(this), [Math.cos(a), Math.sin(a), -Math.sin(a), Math.cos(a), 0, 0]));
    },
    flipX() { return free(mul(M(this), [-1, 0, 0, 1, 0, 0])); },
    flipY() { return free(mul(M(this), [1, 0, 0, -1, 0, 0])); },
    skewX(a) { return free(mul(M(this), [1, 0, Math.tan(rad(float(a))), 1, 0, 0])); },
    skewY(a) { return free(mul(M(this), [1, Math.tan(rad(float(a))), 0, 1, 0, 0])); },
  });

  const ALIGN = ['', 'none', 'xMinYMin', 'xMidYMin', 'xMaxYMin', 'xMinYMid', 'xMidYMid', 'xMaxYMid', 'xMinYMax',
    'xMidYMax', 'xMaxYMax'];
  function parsePar(s) {
    const p = s === null ? ['xMidYMid'] : String(s).trim().split(/\s+/);
    const align = ALIGN.indexOf(p[0]);
    const meet = p.length === 1 ? 1 : p[1] === 'meet' ? 1 : p[1] === 'slice' ? 2 : 0;
    return align > 0 && meet && p.length <= 2 ? { align, meet } : { align: 6, meet: 1 };
  }
  const SVGPreserveAspectRatio = type('SVGPreserveAspectRatio', {
    SVG_PRESERVEASPECTRATIO_UNKNOWN: 0, SVG_PRESERVEASPECTRATIO_NONE: 1, SVG_PRESERVEASPECTRATIO_XMINYMIN: 2,
    SVG_PRESERVEASPECTRATIO_XMIDYMIN: 3, SVG_PRESERVEASPECTRATIO_XMAXYMIN: 4, SVG_PRESERVEASPECTRATIO_XMINYMID: 5,
    SVG_PRESERVEASPECTRATIO_XMIDYMID: 6, SVG_PRESERVEASPECTRATIO_XMAXYMID: 7, SVG_PRESERVEASPECTRATIO_XMINYMAX: 8,
    SVG_PRESERVEASPECTRATIO_XMIDYMAX: 9, SVG_PRESERVEASPECTRATIO_XMAXYMAX: 10, SVG_MEETORSLICE_UNKNOWN: 0,
    SVG_MEETORSLICE_MEET: 1, SVG_MEETORSLICE_SLICE: 2,
  });
  accessors(SVGPreserveAspectRatio.prototype, {
    align: [function () { return st(this).get().align; }, function (v) {
      const h = st(this), a = uint(v, 16);
      if (a < 1 || a > 10) throw new TypeError('Invalid align.');
      writable(h).set({ ...h.get(), align: a });
    }],
    meetOrSlice: [function () { return st(this).get().meet; }, function (v) {
      const h = st(this), m = uint(v, 16);
      if (m < 1 || m > 2) throw new TypeError('Invalid meetOrSlice.');
      writable(h).set({ ...h.get(), meet: m });
    }],
  });
  const parString = (p) => ALIGN[p.align] + (p.meet === 2 ? ' slice' : '');

  // --- transforms ---
  const SVGTransform = type('SVGTransform', {
    SVG_TRANSFORM_UNKNOWN: 0, SVG_TRANSFORM_MATRIX: 1, SVG_TRANSFORM_TRANSLATE: 2, SVG_TRANSFORM_SCALE: 3,
    SVG_TRANSFORM_ROTATE: 4, SVG_TRANSFORM_SKEWX: 5, SVG_TRANSFORM_SKEWY: 6,
  });
  const TRANSFORMS = ['', 'matrix', 'translate', 'scale', 'rotate', 'skewX', 'skewY'];
  // A transform is `{ type, args }` (the arguments as written).
  function transformMatrix(t) {
    const a = t.args;
    switch (t.type) {
      case 1: return a.slice(0, 6);
      case 2: return [1, 0, 0, 1, a[0], a[1] || 0];
      case 3: return [a[0], 0, 0, a.length > 1 ? a[1] : a[0], 0, 0];
      case 4: {
        const r = rad(a[0]), [cx, cy] = [a[1] || 0, a[2] || 0];
        const m = [Math.cos(r), Math.sin(r), -Math.sin(r), Math.cos(r), 0, 0];
        return mul(mul([1, 0, 0, 1, cx, cy], m), [1, 0, 0, 1, -cx, -cy]);
      }
      case 5: return [1, 0, Math.tan(rad(a[0])), 1, 0, 0];
      case 6: return [1, Math.tan(rad(a[0])), 0, 1, 0, 0];
    }
    return [1, 0, 0, 1, 0, 0];
  }
  const ARITY = [[], [6], [1, 2], [1, 2], [1, 3], [1], [1]];
  function parseTransforms(s) {
    if (s === null) return [];
    const out = [];
    const re = /\s*(matrix|translate|scale|rotate|skewX|skewY)\s*\(([^)]*)\)\s*,?/gy;
    const text = String(s).trim();
    let m;
    while (re.lastIndex < text.length && (m = re.exec(text))) {
      const type = TRANSFORMS.indexOf(m[1]), a = items(m[2]);
      const n = a && a.map(number);
      if (!n || n.some((x) => x === null) || !ARITY[type].includes(n.length)) return null;
      out.push({ type, args: n });
    }
    return re.lastIndex === text.length || text === '' ? out : null;
  }
  const transformString = (t) => `${TRANSFORMS[t.type]}(${t.args.map(fmt).join(' ')})`;
  const angleOf = (t) => (t.type >= 4 ? t.args[0] : 0);
  // The transform held by `h`, its matrix a live view of it.
  const transform = (h) => make(SVGTransform, h);
  function matrixOf(h) {
    if (!h.matrix) {
      const set = h.set && function (m) { h.set({ type: 1, args: m }); };
      h.matrix = matrix({ get() { return transformMatrix(h.get()); }, set });
    }
    return h.matrix;
  }
  accessors(SVGTransform.prototype, {
    type: [function () { return st(this).get().type; }],
    angle: [function () { return angleOf(st(this).get()); }],
    matrix: [function () { return matrixOf(st(this)); }],
  });
  const setter = (type, n) => function () {
    const a = Array.from(arguments).slice(0, n).map(float);
    writable(st(this)).set({ type, args: a });
  };
  methods(SVGTransform.prototype, {
    setMatrix(m) {
      writable(st(this)).set({ type: 1, args: M(m) });
    },
    setTranslate: setter(2, 2),
    setScale: setter(3, 2),
    setRotate: setter(4, 3),
    setSkewX: setter(5, 1),
    setSkewY: setter(6, 1),
  });

  // --- lists ---
  // A list over `src`: `read()` the attribute's text (null: absent),
  // `write(text)` (absent: read-only), `parse(text)` → values or null,
  // `string(values)`, `item(holder)` → the item object, `copy(item)` → the
  // value of an item of the list's type (else throws TypeError).
  function listType(name, kind) {
    const T = type(name);
    const sync = (s) => {
      const text = s.read();
      if (s.items && text === s.text) return s.items;
      for (const it of s.items || []) it.list = null;
      s.text = text;
      const values = (text === null ? [] : s.parse(text)) || [];
      s.items = values.map((v) => entry(s, v));
      return s.items;
    };
    // An item: its value, kept with the list it is in.
    const entry = (s, v) => {
      const e = { v, list: s };
      e.obj = s.item({
        get: () => e.v,
        set: s.write && ((n) => { e.v = n; if (e.list) commit(e.list); }),
        el: s.el,
        dir: s.dir,
      });
      S.get(e.obj).entry = e;
      return e;
    };
    const commit = (s) => {
      s.text = s.string(s.items.map((e) => e.v));
      s.write(s.text);
    };
    const value = (s, item) => {
      if (item === null || typeof item !== 'object' || !S.has(item)) throw new TypeError(`Not a ${kind}.`);
      return s.copy(item);
    };
    const edit = (o) => {
      const s = st(o);
      if (!s.write) throw readOnly();
      return s;
    };
    const index = (s, i) => {
      const items = sync(s);
      if (i >= items.length) throw err('IndexSizeError', 'The index is out of range.');
      return items;
    };
    accessors(T.prototype, {
      numberOfItems: [function () { return sync(st(this)).length; }],
      length: [function () { return sync(st(this)).length; }],
    });
    methods(T.prototype, {
      clear() {
        const s = edit(this);
        sync(s).forEach((e) => { e.list = null; });
        s.items = [];
        commit(s);
      },
      initialize(item) {
        args(arguments, 1);
        const s = edit(this), v = value(s, item);
        sync(s).forEach((e) => { e.list = null; });
        s.items = [entry(s, v)];
        commit(s);
        return s.items[0].obj;
      },
      getItem(i) {
        args(arguments, 1);
        const s = st(this), n = uint(i, 32);
        return index(s, n)[n].obj;
      },
      insertItemBefore(item, i) {
        args(arguments, 2);
        const s = edit(this), v = value(s, item), items = sync(s);
        const e = entry(s, v);
        items.splice(Math.min(uint(i, 32), items.length), 0, e);
        commit(s);
        return e.obj;
      },
      replaceItem(item, i) {
        args(arguments, 2);
        const s = edit(this), v = value(s, item), n = uint(i, 32), items = index(s, n);
        items[n].list = null;
        items[n] = entry(s, v);
        commit(s);
        return items[n].obj;
      },
      removeItem(i) {
        args(arguments, 1);
        const s = edit(this), n = uint(i, 32), items = index(s, n);
        const [e] = items.splice(n, 1);
        e.list = null; // the item keeps its value, detached
        commit(s);
        return e.obj;
      },
      appendItem(item) {
        args(arguments, 1);
        const s = edit(this), v = value(s, item), items = sync(s);
        const e = entry(s, v);
        items.push(e);
        commit(s);
        return e.obj;
      },
    });
    // `list[i]`, `list[i] = item`.
    const isIndex = (k) => typeof k === 'string' && /^(0|[1-9]\d*)$/.test(k);
    return (state) => {
      const o = make(T, state);
      const p = new Proxy(o, {
        get(t, k) {
          if (isIndex(k)) {
            const items = sync(state);
            return Number(k) < items.length ? items[Number(k)].obj : undefined;
          }
          const v = Reflect.get(t, k, t);
          return typeof v === 'function' ? v.bind(p) : v;
        },
        set(t, k, v) {
          if (isIndex(k)) {
            T.prototype.replaceItem.call(p, v, Number(k));
            return true;
          }
          return Reflect.set(t, k, v, t);
        },
        has(t, k) { return isIndex(k) ? Number(k) < sync(state).length : Reflect.has(t, k); },
      });
      S.set(p, state);
      return p;
    };
  }
  const copyOf = (T) => (item) => {
    if (!(item instanceof T)) throw new TypeError(`Not a ${T.name}.`);
    const v = st(item).get();
    return typeof v === 'object' ? (Array.isArray(v) ? v.slice() : { ...v }) : v;
  };
  const lengthList = listType('SVGLengthList', 'SVGLength');
  const numberList = listType('SVGNumberList', 'SVGNumber');
  const transformList = listType('SVGTransformList', 'SVGTransform');
  const pointList = listType('SVGPointList', 'SVGPoint');
  methods(g.SVGTransformList.prototype, {
    createSVGTransformFromMatrix(m) { return transform(own({ type: 1, args: M(m).slice() })); },
    consolidate() {
      const list = Array.from({ length: this.numberOfItems }, (_, i) => this.getItem(i));
      if (list.length === 0) return null;
      const m = list.map((t) => transformMatrix(st(t).get())).reduce(mul);
      return this.initialize(transform(own({ type: 1, args: m })));
    },
  });
  const listOf = (kind, parse) => (text) => {
    const p = items(text);
    if (!p) return null;
    const v = p.map(parse);
    return v.every((x) => x !== null) ? v : null;
  };
  // An incomplete last pair is dropped.
  const parsePoints = (text) => {
    const n = String(text).trim().split(/\s*,\s*|\s+/).filter((t) => t !== '').map(number);
    if (n.some((x) => x === null)) return null;
    const out = [];
    for (let i = 0; i + 1 < n.length; i += 2) out.push({ x: n[i], y: n[i + 1] });
    return out;
  };
  const LISTS = {
    lengthList: { make: lengthList, parse: listOf('length', parseLength), string: (v) => v.map(lengthString).join(' '),
      item: length, copy: copyOf(SVGLength) },
    numberList: { make: numberList, parse: listOf('number', number), string: (v) => v.map(fmt).join(' '),
      item: (h) => make(SVGNumber, h), copy: copyOf(SVGNumber) },
    transformList: { make: transformList, parse: parseTransforms, string: (v) => v.map(transformString).join(' '),
      item: transform, copy: copyOf(SVGTransform) },
    pointList: { make: pointList, parse: parsePoints, string: (v) => v.map((p) => `${fmt(p.x)},${fmt(p.y)}`).join(' '),
      item: (h) => make(SVGPoint, h), copy: copyOf(SVGPoint) },
  };

  // --- the animated attribute types ---
  const SVGUnitTypes = type('SVGUnitTypes', {
    SVG_UNIT_TYPE_UNKNOWN: 0, SVG_UNIT_TYPE_USERSPACEONUSE: 1, SVG_UNIT_TYPE_OBJECTBOUNDINGBOX: 2,
  });
  void SVGUnitTypes;
  const animated = {};
  for (const n of ['Length', 'Number', 'Integer', 'Enumeration', 'Boolean', 'String', 'Rect', 'Angle',
    'PreserveAspectRatio', 'LengthList', 'NumberList', 'TransformList']) {
    const T = type(`SVGAnimated${n}`);
    animated[n] = T;
    accessors(T.prototype, {
      baseVal: [function () { return st(this).base(); }, function (v) { st(this).setBase(v); }],
      animVal: [function () { return st(this).anim(); }],
    });
  }
  // `baseVal` of the plain types is a value with a setter; of the others an
  // object ([SameObject]) with no setter.
  const noSet = () => {};
  const once = (f) => {
    let v;
    return () => v || (v = f());
  };

  // The attribute `attr` of `el`: its text, setting it.
  const attrRead = (el, attr) => () => (attr === 'href'
    ? (el.getAttribute('href') ?? el.getAttributeNS(XLINK, 'href'))
    : el.getAttribute(attr));
  const attrWrite = (el, attr) => (text) => {
    if (attr === 'href' && !el.hasAttribute('href') && el.hasAttributeNS(XLINK, 'href')) {
      el.setAttributeNS(XLINK, 'xlink:href', text);
    } else {
      el.setAttribute(attr, text);
    }
  };

  // number-optional-number: `[x, y]` of the text.
  const pair = (text, int) => {
    const p = text === null ? null : items(text);
    const n = p && (p.length === 1 || p.length === 2) ? p.map(number) : null;
    if (!n || n.some((x) => x === null || (int && !Number.isInteger(x)))) return null;
    return n.length === 1 ? [n[0], n[0]] : n;
  };

  // The animated attribute `spec` = [kind, attribute, initial, extra] of `el`.
  function build(el, spec) {
    const [kind, attr, init, extra] = spec;
    const read = attrRead(el, attr), write = attrWrite(el, attr);
    // E117-M3: `animVal` reads the attribute as SMIL animates it now; an
    // animation to a value that is not one of the attribute has no effect.
    const names = attr === 'href' ? ['href', 'xlink:href'] : [attr];
    let valid = () => true;
    const anim = () => {
      for (const n of names) {
        const v = native.animated(el, n);
        if (v !== null && valid(v)) return v;
      }
      return read();
    };
    const T = animated[kind === 'orientType' ? 'Enumeration' : kind[0].toUpperCase() + kind.slice(1)];
    const obj = (base, animVal, setBase) => make(T, { base, anim: animVal, setBase: setBase || noSet });
    // `get(r)`: the value as the reader `r` gives the text; `both(get)`.
    const both = (get) => [() => get(read), () => get(anim)];
    const objects = (make1, h) => obj(once(() => make1(h(read, false))), once(() => make1(h(anim, true))));
    switch (kind) {
      case 'length': {
        valid = (v) => !!parseLength(v);
        const h = (r, ro) => ({ get: () => parseLength(r() ?? '') || parseLength(init),
          set: ro ? null : (l) => write(lengthString(l)), el, dir: extra });
        return objects(length, h);
      }
      case 'number': case 'integer': {
        const int = kind === 'integer';
        valid = (v) => (extra ? !!pair(v, int) : attr === 'offset' || number(v) !== null);
        const get = (r) => {
          const text = r();
          if (extra) {
            const p = pair(text, int);
            return p ? p[extra === 'x' ? 0 : 1] : init;
          }
          if (text === null) return init;
          const pct = attr === 'offset' && /%\s*$/.test(text);
          const n = number(pct ? text.trim().slice(0, -1) : text);
          return n === null || (int && !Number.isInteger(n)) ? init : pct ? n / 100 : n;
        };
        const set = (v) => {
          const n = int ? long(v) : float(v);
          if (!extra) return write(fmt(n));
          const p = pair(read(), int) || [init, init];
          p[extra === 'x' ? 0 : 1] = n;
          write(p.map(fmt).join(' '));
        };
        return obj(...both(get), set);
      }
      case 'enumeration': {
        const keys = Object.keys(extra);
        valid = (v) => extra[v.trim()] !== undefined;
        const get = (r) => {
          const t = r();
          return t !== null && extra[t.trim()] !== undefined ? extra[t.trim()] : init;
        };
        const set = (v) => {
          const n = uint(v, 16), k = keys.find((key) => extra[key] === n);
          if (!k) throw new TypeError('Invalid enumeration value.');
          write(k);
        };
        return obj(...both(get), set);
      }
      case 'boolean':
        valid = (v) => /^(true|false)$/.test(v.trim());
        return obj(...both((r) => (r() ?? '').trim() === 'true'), (v) => write(v ? 'true' : 'false'));
      case 'string':
        return obj(...both((r) => r() ?? ''), (v) => write(String(v)));
      case 'rect': {
        valid = (v) => !!parseRect(v);
        const h = (r, ro) => ({ get: () => parseRect(r()) || { x: 0, y: 0, w: 0, h: 0 },
          set: ro ? null : (b) => write([b.x, b.y, b.w, b.h].map(fmt).join(' ')) });
        return objects((x) => make(SVGRect, x), h);
      }
      case 'angle': {
        valid = (v) => !!parseAngle(v);
        const h = (r, ro) => ({ get: () => parseAngle(r() ?? '') || { n: 0, unit: '' },
          set: ro ? null : (a) => write(fmt(a.n) + a.unit) });
        return objects(angle, h);
      }
      case 'orientType': {
        const get = (r) => {
          const t = (r() ?? '').trim();
          return t === 'auto' ? 1 : t === 'auto-start-reverse' ? 3 : 2;
        };
        const set = (v) => {
          const n = uint(v, 16);
          if (n < 1 || n > 3) throw new TypeError('Invalid orient type.');
          write(n === 1 ? 'auto' : n === 3 ? 'auto-start-reverse' : parseAngle(read() ?? '') ? read() : '0');
        };
        return obj(...both(get), set);
      }
      case 'preserveAspectRatio': {
        const h = (r, ro) => ({ get: () => parsePar(r()), set: ro ? null : (p) => write(parString(p)) });
        return objects((x) => make(SVGPreserveAspectRatio, x), h);
      }
      default: { // the lists; `points` / `animatedPoints` are a list themselves
        const L = LISTS[kind === 'points' || kind === 'animatedPoints' ? 'pointList' : kind];
        valid = (v) => L.parse(v) !== null;
        const list = (r, ro) => L.make({ el, dir: extra, read: r, write: ro ? null : write, parse: L.parse,
          string: L.string, item: L.item, copy: L.copy });
        if (kind === 'points') return list(read, false);
        if (kind === 'animatedPoints') return list(anim, true);
        return objects((x) => x, list);
      }
    }
  }

  // [SameObject] per element and property.
  const objects = new WeakMap();
  function reflect(T, props) {
    if (!T) return;
    for (const name of Object.keys(props)) {
      define(T.prototype, name, {
        get() {
          if (!(this instanceof T)) throw new TypeError('Illegal invocation');
          let m = objects.get(this);
          if (!m) objects.set(this, (m = new Map()));
          if (!m.has(name)) m.set(name, build(this, props[name]));
          return m.get(name);
        },
        enumerable: true,
        configurable: true,
      });
    }
  }
  const I = (n) => g[n];
  const len = (attr, init, dir) => ['length', attr, init || '0', dir];
  const num = (attr, init, part) => ['number', attr, init || 0, part];
  const xywh = (x, y, w, h) => ({ x: len('x', x, 'x'), y: len('y', y, 'y'), width: len('width', w, 'x'),
    height: len('height', h, 'y') });
  const UNIT_ENUM = { userSpaceOnUse: 1, objectBoundingBox: 2 };
  const units = (attr, init) => ['enumeration', attr, init, UNIT_ENUM];
  const in1 = { in1: ['string', 'in'] };

  reflect(I('SVGElement'), { className: ['string', 'class'] });
  for (const name of ['ownerSVGElement', 'viewportElement']) {
    Object.defineProperty(I('SVGElement').prototype, name, { get() {
      let p = this.parentNode;
      // The nearest <symbol> or so is no viewport here: Chrome's are the same two.
      while (p && !(p instanceof I('SVGSVGElement'))) p = p.parentNode;
      return p || null;
    }, enumerable: true, configurable: true });
  }
  reflect(I('SVGGraphicsElement'), { transform: ['transformList', 'transform'] });
  reflect(I('SVGGeometryElement'), { pathLength: num('pathLength') });
  reflect(I('SVGRectElement'), { ...xywh(), rx: len('rx', 0, 'x'), ry: len('ry', 0, 'y') });
  reflect(I('SVGCircleElement'), { cx: len('cx', 0, 'x'), cy: len('cy', 0, 'y'), r: len('r', 0, 'xy') });
  reflect(I('SVGEllipseElement'), { cx: len('cx', 0, 'x'), cy: len('cy', 0, 'y'), rx: len('rx', 0, 'x'),
    ry: len('ry', 0, 'y') });
  reflect(I('SVGLineElement'), { x1: len('x1', 0, 'x'), y1: len('y1', 0, 'y'), x2: len('x2', 0, 'x'),
    y2: len('y2', 0, 'y') });
  for (const n of ['SVGPolylineElement', 'SVGPolygonElement']) {
    reflect(I(n), { points: ['points', 'points'], animatedPoints: ['animatedPoints', 'points'] });
  }
  reflect(I('SVGSVGElement'), { ...xywh(0, 0, '100%', '100%') });
  reflect(I('SVGUseElement'), { ...xywh(), href: ['string', 'href'] });
  reflect(I('SVGImageElement'), { ...xywh(), href: ['string', 'href'],
    preserveAspectRatio: ['preserveAspectRatio', 'preserveAspectRatio'] });
  reflect(I('SVGForeignObjectElement'), xywh());
  reflect(I('SVGPatternElement'), { ...xywh(), patternUnits: units('patternUnits', 2),
    patternContentUnits: units('patternContentUnits', 1), patternTransform: ['transformList', 'patternTransform'],
    href: ['string', 'href'] });
  reflect(I('SVGMaskElement'), { ...xywh('-10%', '-10%', '120%', '120%'), maskUnits: units('maskUnits', 2),
    maskContentUnits: units('maskContentUnits', 1) });
  reflect(I('SVGFilterElement'), { ...xywh('-10%', '-10%', '120%', '120%'), filterUnits: units('filterUnits', 2),
    primitiveUnits: units('primitiveUnits', 1), href: ['string', 'href'] });
  reflect(I('SVGClipPathElement'), { clipPathUnits: units('clipPathUnits', 1) });
  for (const n of ['SVGSVGElement', 'SVGSymbolElement', 'SVGMarkerElement', 'SVGPatternElement', 'SVGViewElement']) {
    reflect(I(n), { viewBox: ['rect', 'viewBox'], preserveAspectRatio: ['preserveAspectRatio', 'preserveAspectRatio'] });
  }
  reflect(I('SVGMarkerElement'), { refX: len('refX', 0, 'x'), refY: len('refY', 0, 'y'),
    markerWidth: len('markerWidth', 3, 'x'), markerHeight: len('markerHeight', 3, 'y'),
    markerUnits: ['enumeration', 'markerUnits', 2, { userSpaceOnUse: 1, strokeWidth: 2 }],
    orientAngle: ['angle', 'orient'], orientType: ['orientType', 'orient'] });
  constants(I('SVGMarkerElement'), { SVG_MARKERUNITS_UNKNOWN: 0, SVG_MARKERUNITS_USERSPACEONUSE: 1,
    SVG_MARKERUNITS_STROKEWIDTH: 2, SVG_MARKER_ORIENT_UNKNOWN: 0, SVG_MARKER_ORIENT_AUTO: 1,
    SVG_MARKER_ORIENT_ANGLE: 2, SVG_MARKER_ORIENT_AUTO_START_REVERSE: 3 });
  methods(I('SVGMarkerElement').prototype, {
    setOrientToAuto() { this.setAttribute('orient', 'auto'); },
    setOrientToAngle(a) {
      if (!(a instanceof SVGAngle)) throw new TypeError('Not an SVGAngle.');
      this.setAttribute('orient', a.valueAsString);
    },
  });
  reflect(I('SVGGradientElement'), { gradientUnits: units('gradientUnits', 2),
    gradientTransform: ['transformList', 'gradientTransform'], href: ['string', 'href'],
    spreadMethod: ['enumeration', 'spreadMethod', 1, { pad: 1, reflect: 2, repeat: 3 }] });
  constants(I('SVGGradientElement'), { SVG_SPREADMETHOD_UNKNOWN: 0, SVG_SPREADMETHOD_PAD: 1,
    SVG_SPREADMETHOD_REFLECT: 2, SVG_SPREADMETHOD_REPEAT: 3 });
  reflect(I('SVGLinearGradientElement'), { x1: len('x1', '0%', 'x'), y1: len('y1', '0%', 'y'),
    x2: len('x2', '100%', 'x'), y2: len('y2', '0%', 'y') });
  reflect(I('SVGRadialGradientElement'), { cx: len('cx', '50%', 'x'), cy: len('cy', '50%', 'y'),
    r: len('r', '50%', 'xy'), fx: len('fx', '50%', 'x'), fy: len('fy', '50%', 'y'), fr: len('fr', '0%', 'xy') });
  reflect(I('SVGStopElement'), { offset: num('offset') });
  const lengthAdjust = ['enumeration', 'lengthAdjust', 1, { spacing: 1, spacingAndGlyphs: 2 }];
  reflect(I('SVGTextContentElement'), { textLength: len('textLength', 0, 'x'), lengthAdjust });
  constants(I('SVGTextContentElement'), { LENGTHADJUST_UNKNOWN: 0, LENGTHADJUST_SPACING: 1,
    LENGTHADJUST_SPACINGANDGLYPHS: 2 });
  reflect(I('SVGTextPositioningElement'), { x: ['lengthList', 'x', 0, 'x'], y: ['lengthList', 'y', 0, 'y'],
    dx: ['lengthList', 'dx', 0, 'x'], dy: ['lengthList', 'dy', 0, 'y'], rotate: ['numberList', 'rotate'] });
  reflect(I('SVGTextPathElement'), { startOffset: len('startOffset', 0, 'x'), href: ['string', 'href'],
    method: ['enumeration', 'method', 1, { align: 1, stretch: 2 }],
    spacing: ['enumeration', 'spacing', 2, { auto: 1, exact: 2 }],
    side: ['enumeration', 'side', 1, { left: 1, right: 2 }] });
  constants(I('SVGTextPathElement'), { TEXTPATH_METHODTYPE_UNKNOWN: 0, TEXTPATH_METHODTYPE_ALIGN: 1,
    TEXTPATH_METHODTYPE_STRETCH: 2, TEXTPATH_SPACINGTYPE_UNKNOWN: 0, TEXTPATH_SPACINGTYPE_AUTO: 1,
    TEXTPATH_SPACINGTYPE_EXACT: 2, TEXTPATH_SIDETYPE_UNKNOWN: 0, TEXTPATH_SIDETYPE_LEFT: 1,
    TEXTPATH_SIDETYPE_RIGHT: 2 });
  reflect(I('SVGAElement'), { href: ['string', 'href'], target: ['string', 'target'] });
  for (const n of ['SVGScriptElement', 'SVGMPathElement', 'SVGFEImageElement']) reflect(I(n), { href: ['string', 'href'] });
  reflect(I('SVGFEImageElement'), { preserveAspectRatio: ['preserveAspectRatio', 'preserveAspectRatio'] });

  // Filter primitives (SVGFilterPrimitiveStandardAttributes).
  const primitive = { ...xywh('0%', '0%', '100%', '100%'), result: ['string', 'result'] };
  for (const n of Object.getOwnPropertyNames(g).filter((k) => /^SVGFE[A-Za-z]+Element$/.test(k))) {
    if (!/Light(?:ing)?Element$|Func|MergeNode/.test(n) || /Lighting/.test(n)) reflect(I(n), primitive);
  }
  const mode = { normal: 1, multiply: 2, screen: 3, darken: 4, lighten: 5, overlay: 6, 'color-dodge': 7,
    'color-burn': 8, 'hard-light': 9, 'soft-light': 10, difference: 11, exclusion: 12, hue: 13, saturation: 14,
    color: 15, luminosity: 16 };
  reflect(I('SVGFEBlendElement'), { ...in1, in2: ['string', 'in2'], mode: ['enumeration', 'mode', 1, mode] });
  constants(I('SVGFEBlendElement'), Object.fromEntries([['SVG_FEBLEND_MODE_UNKNOWN', 0],
    ...Object.entries(mode).map(([k, v]) => [`SVG_FEBLEND_MODE_${k.replace('-', '_').toUpperCase()}`, v])]));
  reflect(I('SVGFEColorMatrixElement'), { ...in1, values: ['numberList', 'values'],
    type: ['enumeration', 'type', 1, { matrix: 1, saturate: 2, hueRotate: 3, luminanceToAlpha: 4 }] });
  constants(I('SVGFEColorMatrixElement'), { SVG_FECOLORMATRIX_TYPE_UNKNOWN: 0, SVG_FECOLORMATRIX_TYPE_MATRIX: 1,
    SVG_FECOLORMATRIX_TYPE_SATURATE: 2, SVG_FECOLORMATRIX_TYPE_HUEROTATE: 3, SVG_FECOLORMATRIX_TYPE_LUMINANCETOALPHA: 4 });
  reflect(I('SVGFEComponentTransferElement'), in1);
  reflect(I('SVGComponentTransferFunctionElement'), {
    type: ['enumeration', 'type', 1, { identity: 1, table: 2, discrete: 3, linear: 4, gamma: 5 }],
    tableValues: ['numberList', 'tableValues'], slope: num('slope', 1), intercept: num('intercept'),
    amplitude: num('amplitude', 1), exponent: num('exponent', 1), offset: num('offset') });
  constants(I('SVGComponentTransferFunctionElement'), { SVG_FECOMPONENTTRANSFER_TYPE_UNKNOWN: 0,
    SVG_FECOMPONENTTRANSFER_TYPE_IDENTITY: 1, SVG_FECOMPONENTTRANSFER_TYPE_TABLE: 2,
    SVG_FECOMPONENTTRANSFER_TYPE_DISCRETE: 3, SVG_FECOMPONENTTRANSFER_TYPE_LINEAR: 4,
    SVG_FECOMPONENTTRANSFER_TYPE_GAMMA: 5 });
  reflect(I('SVGFECompositeElement'), { ...in1, in2: ['string', 'in2'], k1: num('k1'), k2: num('k2'), k3: num('k3'),
    k4: num('k4'), operator: ['enumeration', 'operator', 1,
      { over: 1, in: 2, out: 3, atop: 4, xor: 5, arithmetic: 6, lighter: 7 }] });
  constants(I('SVGFECompositeElement'), { SVG_FECOMPOSITE_OPERATOR_UNKNOWN: 0, SVG_FECOMPOSITE_OPERATOR_OVER: 1,
    SVG_FECOMPOSITE_OPERATOR_IN: 2, SVG_FECOMPOSITE_OPERATOR_OUT: 3, SVG_FECOMPOSITE_OPERATOR_ATOP: 4,
    SVG_FECOMPOSITE_OPERATOR_XOR: 5, SVG_FECOMPOSITE_OPERATOR_ARITHMETIC: 6, SVG_FECOMPOSITE_OPERATOR_LIGHTER: 7 });
  reflect(I('SVGFEConvolveMatrixElement'), { ...in1, orderX: ['integer', 'order', 3, 'x'],
    orderY: ['integer', 'order', 3, 'y'], kernelMatrix: ['numberList', 'kernelMatrix'], divisor: num('divisor', 1),
    bias: num('bias'), targetX: ['integer', 'targetX', 0], targetY: ['integer', 'targetY', 0],
    edgeMode: ['enumeration', 'edgeMode', 1, { duplicate: 1, wrap: 2, none: 3 }],
    kernelUnitLengthX: num('kernelUnitLength', 0, 'x'), kernelUnitLengthY: num('kernelUnitLength', 0, 'y'),
    preserveAlpha: ['boolean', 'preserveAlpha'] });
  constants(I('SVGFEConvolveMatrixElement'), { SVG_EDGEMODE_UNKNOWN: 0, SVG_EDGEMODE_DUPLICATE: 1,
    SVG_EDGEMODE_WRAP: 2, SVG_EDGEMODE_NONE: 3 });
  const lighting = { ...in1, surfaceScale: num('surfaceScale', 1), kernelUnitLengthX: num('kernelUnitLength', 0, 'x'),
    kernelUnitLengthY: num('kernelUnitLength', 0, 'y') };
  reflect(I('SVGFEDiffuseLightingElement'), { ...lighting, diffuseConstant: num('diffuseConstant', 1) });
  reflect(I('SVGFESpecularLightingElement'), { ...lighting, specularConstant: num('specularConstant', 1),
    specularExponent: num('specularExponent', 1) });
  const channel = { R: 1, G: 2, B: 3, A: 4 };
  reflect(I('SVGFEDisplacementMapElement'), { ...in1, in2: ['string', 'in2'], scale: num('scale'),
    xChannelSelector: ['enumeration', 'xChannelSelector', 4, channel],
    yChannelSelector: ['enumeration', 'yChannelSelector', 4, channel] });
  constants(I('SVGFEDisplacementMapElement'), { SVG_CHANNEL_UNKNOWN: 0, SVG_CHANNEL_R: 1, SVG_CHANNEL_G: 2,
    SVG_CHANNEL_B: 3, SVG_CHANNEL_A: 4 });
  reflect(I('SVGFEDistantLightElement'), { azimuth: num('azimuth'), elevation: num('elevation') });
  reflect(I('SVGFEPointLightElement'), { x: num('x'), y: num('y'), z: num('z') });
  reflect(I('SVGFESpotLightElement'), { x: num('x'), y: num('y'), z: num('z'), pointsAtX: num('pointsAtX'),
    pointsAtY: num('pointsAtY'), pointsAtZ: num('pointsAtZ'), specularExponent: num('specularExponent', 1),
    limitingConeAngle: num('limitingConeAngle') });
  const deviation = (init) => ({ stdDeviationX: num('stdDeviation', init, 'x'),
    stdDeviationY: num('stdDeviation', init, 'y') });
  const setDeviation = {
    setStdDeviation(x, y) { this.setAttribute('stdDeviation', `${fmt(float(x))} ${fmt(float(y))}`); },
  };
  reflect(I('SVGFEGaussianBlurElement'), { ...in1, ...deviation(0) });
  methods(I('SVGFEGaussianBlurElement').prototype, setDeviation);
  reflect(I('SVGFEDropShadowElement'), { ...in1, dx: num('dx', 2), dy: num('dy', 2), ...deviation(2) });
  methods(I('SVGFEDropShadowElement').prototype, setDeviation);
  reflect(I('SVGFEOffsetElement'), { ...in1, dx: num('dx'), dy: num('dy') });
  reflect(I('SVGFEMorphologyElement'), { ...in1, radiusX: num('radius', 0, 'x'), radiusY: num('radius', 0, 'y'),
    operator: ['enumeration', 'operator', 1, { erode: 1, dilate: 2 }] });
  constants(I('SVGFEMorphologyElement'), { SVG_MORPHOLOGY_OPERATOR_UNKNOWN: 0, SVG_MORPHOLOGY_OPERATOR_ERODE: 1,
    SVG_MORPHOLOGY_OPERATOR_DILATE: 2 });
  reflect(I('SVGFEMergeNodeElement'), in1);
  reflect(I('SVGFETileElement'), in1);
  reflect(I('SVGFETurbulenceElement'), { baseFrequencyX: num('baseFrequency', 0, 'x'),
    baseFrequencyY: num('baseFrequency', 0, 'y'), numOctaves: ['integer', 'numOctaves', 1], seed: num('seed'),
    stitchTiles: ['enumeration', 'stitchTiles', 2, { stitch: 1, noStitch: 2 }],
    type: ['enumeration', 'type', 2, { fractalNoise: 1, turbulence: 2 }] });
  constants(I('SVGFETurbulenceElement'), { SVG_TURBULENCE_TYPE_UNKNOWN: 0, SVG_TURBULENCE_TYPE_FRACTALNOISE: 1,
    SVG_TURBULENCE_TYPE_TURBULENCE: 2, SVG_STITCHTYPE_UNKNOWN: 0, SVG_STITCHTYPE_STITCH: 1,
    SVG_STITCHTYPE_NOSTITCH: 2 });

  // The factories of `SVGSVGElement`.
  methods(g.SVGSVGElement.prototype, {
    createSVGLength() { return length(own({ n: 0, unit: '' }, this)); },
    createSVGNumber() { return make(SVGNumber, own(0)); },
    createSVGAngle() { return angle(own({ n: 0, unit: '' })); },
    createSVGRect() { return make(SVGRect, own({ x: 0, y: 0, w: 0, h: 0 })); },
    createSVGPoint() { return make(SVGPoint, own({ x: 0, y: 0 })); },
    createSVGMatrix() { return free([1, 0, 0, 1, 0, 0]); },
    createSVGTransform() { return transform(own({ type: 1, args: [1, 0, 0, 1, 0, 0] })); },
    createSVGTransformFromMatrix(m) { return transform(own({ type: 1, args: M(m).slice() })); },
  });

  // --- E117-M4: geometry ---
  // A minimal DOMPoint (getPointAtLength, getScreenCTM tests).
  // shortcut: no DOMPointReadOnly.fromPoint / matrixTransform with DOMMatrix;
  // add them with the rest of Geometry Interfaces.
  if (typeof g.DOMPoint !== 'function') {
    const P = new WeakMap();
    const coord = (i, rw) => [function () { return P.get(this)[i]; }, rw ? function (v) { P.get(this)[i] = Number(v); } : undefined];
    class DOMPointReadOnly {
      constructor(x = 0, y = 0, z = 0, w = 1) { P.set(this, [x, y, z, w].map(Number)); }
      matrixTransform(m) {
        const [a, b, c, d, e, f] = M(m), [x, y, z, w] = P.get(this);
        return new g.DOMPoint(a * x + c * y + e, b * x + d * y + f, z, w);
      }
      toJSON() { return { x: this.x, y: this.y, z: this.z, w: this.w }; }
    }
    class DOMPoint extends DOMPointReadOnly {}
    'xyzw'.split('').forEach((k, i) => {
      accessors(DOMPointReadOnly.prototype, { [k]: coord(i, false) });
      accessors(DOMPoint.prototype, { [k]: coord(i, true) });
    });
    for (const C of [DOMPointReadOnly, DOMPoint]) define(g, C.name, { value: C, writable: true, configurable: true });
  }

  const IDENTITY = [1, 0, 0, 1, 0, 0];
  const isSvg = (e) => e instanceof g.SVGElement;
  // The transform attribute as SMIL animates it now; E148-M4: what a style adds to
  // it, or has in its place.
  function ownTransform(e) {
    const animated = native.animated(e, 'transform');
    const text = animated ?? e.getAttribute('transform');
    const m = (parseTransforms(text) || []).reduce((m, t) => mul(m, transformMatrix(t)), IDENTITY);
    const box = animated == null ? native.transform(e, text !== null) : null;
    if (box === null) return m;
    const of = box === 'ViewBox' ? viewport(e) : bboxOf(e) || [0, 0, 0, 0];
    const [x, y, w, h] = of, cs = g.getComputedStyle(e);
    const stroked = /^(Stroke|Border)Box$/.test(box) && cs.stroke !== 'none';
    const line = stroked ? parseFloat(cs.strokeWidth) || 0 : 0, attr = text === null ? null : m;
    return native.transform(e, attr, x - line / 2, y - line / 2, w + line, h + line);
  }
  // The box percentages of `e` are of.
  function viewport(e) {
    const p = e.parentElement && e.parentElement.closest('svg');
    if (!p) return [0, 0, 0, 0];
    const vb = parseRect(native.animated(p, 'viewBox') ?? p.getAttribute('viewBox'));
    return [0, 0, ...(vb && vb.w > 0 && vb.h > 0 ? [vb.w, vb.h] : svgSize(p))];
  }
  // The content box of an outermost `<svg>` on the page: [x, y, w, h].
  function contentBox(e) {
    const r = e.getBoundingClientRect(), cs = g.getComputedStyle(e);
    const px = (k) => parseFloat(cs.getPropertyValue(k)) || 0;
    const l = px('border-left-width') + px('padding-left'), t = px('border-top-width') + px('padding-top');
    const w = r.width - l - px('border-right-width') - px('padding-right');
    return [r.left + l, r.top + t, w, r.height - t - px('border-bottom-width') - px('padding-bottom')];
  }
  // The size of the viewport an `<svg>` establishes.
  function svgSize(e) {
    if (e.parentElement && e.parentElement.closest('svg')) return [e.width.animVal.value, e.height.animVal.value];
    return contentBox(e).slice(2);
  }
  // What an `<svg>`'s viewBox and preserveAspectRatio map its user space by.
  function viewBoxMatrix(e) {
    const vb = parseRect(native.animated(e, 'viewBox') ?? e.getAttribute('viewBox'));
    if (!vb || vb.w <= 0 || vb.h <= 0) return IDENTITY;
    const [w, h] = svgSize(e), par = parsePar(e.getAttribute('preserveAspectRatio'));
    let sx = w / vb.w, sy = h / vb.h;
    if (par.align !== 1) sx = sy = par.meet === 2 ? Math.max(sx, sy) : Math.min(sx, sy);
    const ax = par.align === 1 ? 0 : (par.align - 2) % 3, ay = par.align === 1 ? 0 : Math.floor((par.align - 2) / 3);
    const tx = -vb.x * sx + ((w - vb.w * sx) * ax) / 2, ty = -vb.y * sy + ((h - vb.h * sy) * ay) / 2;
    return [sx, 0, 0, sy, tx, ty];
  }
  // The transform of an element's user space into its parent's.
  function local(e) {
    if (e.localName !== 'svg') return ownTransform(e);
    const inner = e.parentElement && e.parentElement.closest('svg');
    const xy = inner ? [1, 0, 0, 1, e.x.animVal.value, e.y.animVal.value] : IDENTITY;
    return mul(xy, viewBoxMatrix(e));
  }
  // The matrix from `e`'s user space to its nearest viewport's (or, with
  // `screen`, to the page).
  function ctm(e, screen) {
    let m = local(e);
    for (let p = e.parentElement; p && isSvg(p); p = p.parentElement) {
      if (p.localName === 'svg' && !screen) return mul(viewBoxMatrix(p), m);
      m = mul(local(p), m);
      if (p.localName === 'svg' && !(p.parentElement && p.parentElement.closest('svg'))) {
        const [x, y] = contentBox(p);
        return mul([1, 0, 0, 1, x, y], m);
      }
    }
    return m;
  }
  const union = (a, b) => {
    if (!a) return b;
    if (!b) return a;
    const x = Math.min(a[0], b[0]), y = Math.min(a[1], b[1]);
    return [x, y, Math.max(a[0] + a[2], b[0] + b[2]) - x, Math.max(a[1] + a[3], b[1] + b[3]) - y];
  };
  function mapBox(m, b) {
    const pts = [[b[0], b[1]], [b[0] + b[2], b[1]], [b[0], b[1] + b[3]], [b[0] + b[2], b[1] + b[3]]]
      .map(([x, y]) => [m[0] * x + m[2] * y + m[4], m[1] * x + m[3] * y + m[5]]);
    const xs = pts.map((p) => p[0]), ys = pts.map((p) => p[1]);
    const x = Math.min(...xs), y = Math.min(...ys);
    return [x, y, Math.max(...xs) - x, Math.max(...ys) - y];
  }
  const NOT_RENDERED = ['defs', 'symbol', 'clipPath', 'mask', 'pattern', 'marker', 'linearGradient',
    'radialGradient', 'filter', 'title', 'desc', 'metadata', 'style', 'script'];
  // The bounding box of `e`'s geometry in its user space, or null.
  function bboxOf(e) {
    const shape = native.bbox(e);
    if (shape) return shape;
    if (e.localName === 'use') {
      const t = e.href && document.getElementById(String(e.href.animVal).replace(/^#/, ''));
      const b = t && t !== e ? bboxOf(t) : null;
      return b && [b[0] + e.x.animVal.value, b[1] + e.y.animVal.value, b[2], b[3]];
    }
    let box = null;
    for (const c of e.children) {
      if (!isSvg(c) || NOT_RENDERED.includes(c.localName) || /^(animate|set)/.test(c.localName)) continue;
      const b = bboxOf(c);
      if (b) box = union(box, mapBox(local(c), b));
    }
    return box;
  }
  function getBBox() {
    if (!(this instanceof g.SVGGraphicsElement)) throw new TypeError('Illegal invocation');
    const b = bboxOf(this) || [0, 0, 0, 0];
    return make(SVGRect, own({ x: b[0], y: b[1], w: b[2], h: b[3] }));
  }
  function getCTM() { return free(ctm(this, false)); }
  function getScreenCTM() { return this.isConnected ? free(ctm(this, true)) : null; }
  methods(g.SVGGraphicsElement.prototype, { getBBox, getCTM, getScreenCTM });
  function getTotalLength() {
    const l = native.length(this);
    return l === null ? 0 : l;
  }
  function getPointAtLength(distance) {
    args(arguments, 1);
    const p = native.pointAt(this, float(distance)) || [0, 0];
    return new g.DOMPoint(p[0], p[1]);
  }
  methods(g.SVGGeometryElement.prototype, { getTotalLength, getPointAtLength });
  // E156-M3: a shape is in the window where its box is, as an area of a CSS box.
  const boundsOf = Object.getOwnPropertyDescriptor(g.Element.prototype, 'getBoundingClientRect').value;
  const rectsOf = Object.getOwnPropertyDescriptor(g.Element.prototype, 'getClientRects').value;
  const isShape = (e) => e.localName !== 'svg' || !!(e.parentElement && e.parentElement.closest('svg'));
  function getBoundingClientRect() {
    if (!isShape(this)) return boundsOf.call(this);
    const b = this.isConnected && bboxOf(this);
    return new g.DOMRect(...(b ? mapBox(ctm(this, true), b) : []));
  }
  function getClientRects() {
    const list = rectsOf.call(this);
    if (isShape(this) && this.isConnected && bboxOf(this)) list[0] = this.getBoundingClientRect();
    return list;
  }
  methods(g.SVGGraphicsElement.prototype, { getBoundingClientRect, getClientRects });
  // shortcut: no `getStartPositionOfChar()` and the like; add them when a page asks.
  methods(g.SVGTextContentElement.prototype, {
    getNumberOfChars() { return this.textContent.length; },
    getComputedTextLength() { return (bboxOf(this) || [0, 0, 0, 0])[2]; },
  });

  // --- E117-M4: animation elements ---
  const A = g.SVGAnimationElement;
  function targetOf(e) {
    const href = e.getAttribute('href') ?? e.getAttributeNS(XLINK, 'href');
    if (href === null) return e.parentElement;
    return href.startsWith('#') ? e.ownerDocument.getElementById(href.slice(1)) : null;
  }
  accessors(A.prototype, { targetElement: [function () { return targetOf(this); }] });
  function getStartTime() {
    const ivs = native.intervals(this), now = native.time();
    const iv = ivs && ivs.slice(0, -1).find((v) => now < v[1]);
    if (!iv) throw err('InvalidStateError', 'No current interval.');
    return iv[0];
  }
  function getSimpleDuration() {
    const ivs = native.intervals(this), dur = ivs && ivs[ivs.length - 1];
    if (dur === null || dur === undefined) throw err('NotSupportedError', 'The simple duration is not determined.');
    return dur;
  }
  function instance(e, offset, end) {
    const t = native.time() + float(offset);
    native.addInstance(e, t, end);
    if (last !== null) last = Math.min(last, t - 1e-6); // its events are still to come
    kick();
  }
  methods(A.prototype, {
    getStartTime,
    getCurrentTime() { return native.time(); },
    getSimpleDuration,
    beginElement() { instance(this, 0, false); },
    beginElementAt(offset) { args(arguments, 1); instance(this, offset, false); },
    endElement() { instance(this, 0, true); },
    endElementAt(offset) { args(arguments, 1); instance(this, offset, true); },
  });

  // `TimeEvent` and the begin / end / repeat events. They are sent only once
  // a page listens for them (or an animation waits for an event), each when
  // the timeline gets to it.
  // A seek sends `beginEvent` to what is active after it and was not before,
  // `endEvent` to what was and is not.
  // shortcut: no repeatEvent on a seek, nor events of the intervals a seek
  // jumps over (as Chrome).
  const TYPES = ['beginEvent', 'endEvent', 'repeatEvent'];
  const ON = ['onbegin', 'onend', 'onrepeat'];
  class TimeEvent extends g.Event {
    constructor(type, init) {
      super(type, init);
      define(this, '_detail', { value: (init && init.detail) | 0 });
    }
    get detail() { return this._detail; }
    get view() { return null; }
    initTimeEvent(type, view, detail) { define(this, '_detail', { value: detail | 0 }); }
  }
  define(g, 'TimeEvent', { value: TimeEvent, writable: true, configurable: true });
  let wanted = false, last = null, timer = null, seekedFrom = null;
  function activeAt(e, t) {
    const ivs = native.intervals(e);
    return !!ivs && ivs.slice(0, -1).some((v) => v[0] <= t && t < v[1]);
  }
  const bound = new WeakSet();
  const addListener = g.EventTarget.prototype.addEventListener;
  define(g.EventTarget.prototype, 'addEventListener', {
    value: function addEventListener(type, callback) { // eslint-disable-line no-unused-vars
      if (TYPES.includes(String(type))) { wanted = true; bindAll(); kick(); }
      return addListener.apply(this, arguments);
    },
    writable: true,
    configurable: true,
  });
  define(g, 'addEventListener', { value: g.EventTarget.prototype.addEventListener });
  // `begin="x.click+1s"` / `end="beginEvent"`: an instance time when the
  // event comes.
  function bind(e) {
    if (bound.has(e)) return;
    bound.add(e);
    for (const [attr, end] of [['begin', false], ['end', true]]) {
      for (const v of (e.getAttribute(attr) || '').split(';').map((x) => x.trim()).filter(Boolean)) {
        const m = /^(?:((?:\\.|[^.\s+-])+)\.)?([A-Za-z]+)\s*(?:([+-])\s*(.+))?$/.exec(v);
        if (!m || ['begin', 'end', 'indefinite', 'wallclock', 'accessKey'].includes(m[2]) || /^repeat$/.test(m[2])) continue;
        const off = m[3] ? (m[3] === '-' ? -1 : 1) * (parseClock(m[4]) ?? NaN) : 0;
        if (Number.isNaN(off)) continue;
        const base = m[1] ? e.ownerDocument.getElementById(m[1].replace(/\\(.)/g, '$1')) : targetOf(e);
        if (!base) continue;
        wanted = true;
        addListener.call(base, m[2], () => instance(e, off, end));
      }
    }
  }
  function parseClock(t) {
    const m = /^(\d+(?:\.\d+)?)(h|min|s|ms)?$/.exec(t.trim());
    if (!m) return null;
    return +m[1] * { h: 3600, min: 60, s: 1, ms: 0.001 }[m[2] || 's'];
  }
  const handlers = new WeakMap();
  ON.forEach((name, kind) => accessors(A.prototype, {
    [name]: [function () { return (handlers.get(this) || [])[kind] ?? null; }, function (f) {
      if (!handlers.has(this)) handlers.set(this, []);
      handlers.get(this)[kind] = typeof f === 'function' ? f : null;
      if (typeof f === 'function') { wanted = true; kick(); }
    }],
  }));
  function fire(e, kind, iter) {
    const ev = new TimeEvent(TYPES[kind], { detail: iter });
    e.dispatchEvent(ev);
    const idl = (handlers.get(e) || [])[kind];
    const code = idl ? null : e.getAttribute(ON[kind]);
    if (idl) {
      try { idl.call(e, ev); } catch (x) { if (g.reportError) g.reportError(x); }
    } else if (code !== null) {
      try { new Function('evt', code).call(e, ev); } catch (x) { g.reportError ? g.reportError(x) : null; }
    }
  }
  function bindAll() {
    for (const e of document.querySelectorAll(ANIMS)) {
      bind(e);
      if (ON.some((n) => e.hasAttribute(n))) wanted = true;
    }
  }
  function pump() {
    timer = null;
    bindAll();
    if (!wanted) return;
    const now = native.time();
    if (seekedFrom !== null) {
      const from = seekedFrom;
      seekedFrom = null;
      for (const e of document.querySelectorAll(ANIMS)) {
        const was = activeAt(e, from), is = activeAt(e, now);
        if (was !== is) fire(e, is ? 0 : 1, 0);
      }
      last = now;
    }
    if (last === null) last = now - 1e-6;
    const [list, next] = native.events(last, now);
    last = now;
    for (const [, e, kind, iter] of list) fire(e, kind, iter);
    if (next !== null && !native.paused()) {
      timer = g.setTimeout(pump, Math.max(1, Math.ceil((next - native.time()) * 1000)));
    }
  }
  function kick() {
    if (timer !== null) g.clearTimeout(timer);
    timer = g.setTimeout(pump, 0);
  }
  const ANIMS = 'animate, set, animateMotion, animateTransform';
  const start = () => {
    if (document.querySelector(ANIMS)) { bindAll(); kick(); }
  };
  if (g.document && document.readyState !== 'loading') start();
  else addListener.call(g, 'DOMContentLoaded', start);
  const svgProto = g.SVGSVGElement.prototype;
  for (const k of ['setCurrentTime', 'unpauseAnimations', 'pauseAnimations']) {
    const f = svgProto[k];
    methods(svgProto, { [k]: function () {
      const before = native.time();
      const r = f.apply(this, arguments);
      if (k === 'setCurrentTime' && seekedFrom === null) seekedFrom = last ?? before;
      if (wanted) kick();
      return r;
    } });
  }
})
