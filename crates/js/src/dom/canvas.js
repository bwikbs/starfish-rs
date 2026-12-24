// E100-M5: the canvas 2D API surface. Evaluated once per script context by
// `canvas::install` (Rust) after the interface objects exist; `n` holds the
// natives (`canvas.rs`): `op` records one `CanvasOp` into the canvas's op
// list, `color` / `svgPath` / `gradient` / `pattern` parse, and `pixels` /
// `png` rasterize the op list so far through paint. The context keeps the
// state its getters read (with its own save/restore stack) and a mirror of
// the current path in user space for `isPointInPath` / `isPointInStroke`.
(function (n) {
  'use strict';
  const g = globalThis;
  const defineProperty = Object.defineProperty;
  const hide = (o, k, v) => defineProperty(o, k, { value: v, writable: true, configurable: true });
  const methods = (proto, obj) => {
    for (const k of Object.keys(obj)) {
      defineProperty(proto, k, { value: obj[k], writable: true, enumerable: true, configurable: true });
    }
  };
  const err = (name) => new DOMException(name, name);
  const TAU = 2 * Math.PI;

  // The first `k` arguments as numbers (all converted, in order), or null
  // when one isn't finite (the spec ignores such calls).
  function nums(args, k) {
    const out = [];
    for (let i = 0; i < k; i++) out.push(+args[i]);
    return out.every(Number.isFinite) ? out : null;
  }

  // CSS color serialization: `#rrggbb` when opaque, else `rgba(r, g, b, a)`
  // with the shortest alpha that round-trips to the same 8-bit value.
  function serialize(c) {
    const hex = (x) => (x < 16 ? '0' : '') + x.toString(16);
    if (c[3] === 255) return '#' + hex(c[0]) + hex(c[1]) + hex(c[2]);
    let a = Math.round(c[3] / 255 * 100) / 100;
    if (Math.round(a * 255) !== c[3]) a = Math.round(c[3] / 255 * 1000) / 1000;
    return 'rgba(' + c[0] + ', ' + c[1] + ', ' + c[2] + ', ' + a + ')';
  }

  // --- DOMMatrix (2D) ---
  // shortcut: a 2D-only DOMMatrix (a–f, m11/m12/m21/m22/m41/m42, multiply,
  // inverse); grow it into the full 4×4 geometry interface when a page needs it.
  if (!g.DOMMatrix) {
    const keys = ['a', 'b', 'c', 'd', 'e', 'f'];
    class DOMMatrix {
      constructor(init) {
        const m = init === undefined ? [1, 0, 0, 1, 0, 0] : typeof init === 'string' ? transform(init) : Array.from(init, Number);
        if (m.length === 16) m.splice(0, 16, m[0], m[1], m[4], m[5], m[12], m[13]);
        if (m.length !== 6) throw new TypeError('DOMMatrix: expected 6 or 16 values');
        keys.forEach((k, i) => { this[k] = m[i]; });
      }
      get is2D() { return true; }
      toString() { return `matrix(${toArray(this).join(', ')})`; }
      get isIdentity() { return this.a === 1 && this.b === 0 && this.c === 0 && this.d === 1 && this.e === 0 && this.f === 0; }
      multiply(o) { return new DOMMatrix(mul(toArray(this), matrixInit(o))); }
      inverse() { return new DOMMatrix(invert(toArray(this)) || [NaN, NaN, NaN, NaN, NaN, NaN]); }
      toFloat32Array() { return new Float32Array([this.a, this.b, 0, 0, this.c, this.d, 0, 0, 0, 0, 1, 0, this.e, this.f, 0, 1]); }
      toFloat64Array() { return new Float64Array(this.toFloat32Array()); }
    }
    const alias = { m11: 'a', m12: 'b', m21: 'c', m22: 'd', m41: 'e', m42: 'f' };
    for (const k of Object.keys(alias)) {
      defineProperty(DOMMatrix.prototype, k, {
        get() { return this[alias[k]]; }, set(v) { this[alias[k]] = +v; }, configurable: true,
      });
    }
    hide(g, 'DOMMatrix', DOMMatrix);
    hide(g, 'WebKitCSSMatrix', DOMMatrix);
  }
  // E153-M9: a CSS transform list as a matrix.
  // shortcut: px, deg, rad and turn, and of 3D only `matrix3d()`; when a page gives another.
  function transform(text) {
    const bad = () => new g.DOMException('Not a transform.', 'SyntaxError');
    let m = [1, 0, 0, 1, 0, 0];
    const rest = text.trim() === 'none' ? '' : text.replace(/([a-z0-9]+)\(([^()]*)\)/gi, (_, name, list) => {
      const v = list.split(',').map((x) => {
        const [, n, unit] = /^\s*([-+.\de]+?)(px|deg|rad|turn)?\s*$/i.exec(x) || [];
        if (n === undefined || Number.isNaN(+n)) throw bad();
        return n * ({ deg: Math.PI / 180, turn: 2 * Math.PI }[(unit || '').toLowerCase()] || 1);
      });
      const [a, b] = v, one = name.toLowerCase();
      const f = one === 'matrix' && v.length === 6 ? v
        : one === 'matrix3d' && v.length === 16 ? [v[0], v[1], v[4], v[5], v[12], v[13]]
        : v.length > 2 ? null
        : one === 'translate' ? [1, 0, 0, 1, a, b || 0] : one === 'translatex' ? [1, 0, 0, 1, a, 0] : one === 'translatey' ? [1, 0, 0, 1, 0, a]
        : one === 'scale' ? [a, 0, 0, b === undefined ? a : b, 0, 0] : one === 'scalex' ? [a, 0, 0, 1, 0, 0] : one === 'scaley' ? [1, 0, 0, a, 0, 0]
        : one === 'rotate' ? [Math.cos(a), Math.sin(a), -Math.sin(a), Math.cos(a), 0, 0]
        : one === 'skewx' ? [1, 0, Math.tan(a), 1, 0, 0] : one === 'skewy' ? [1, Math.tan(a), 0, 1, 0, 0] : null;
      if (!f) throw bad();
      m = mul(m, f);
      return '';
    });
    if (rest.trim()) throw bad();
    return m;
  }
  const toArray = (m) => [m.a, m.b, m.c, m.d, m.e, m.f];
  // A DOMMatrix2DInit dictionary as `[a, b, c, d, e, f]`.
  function matrixInit(o) {
    if (o === undefined || o === null) return [1, 0, 0, 1, 0, 0];
    if (typeof o !== 'object') throw new TypeError('not a matrix');
    const pick = (a, b, d) => (o[a] !== undefined ? +o[a] : o[b] !== undefined ? +o[b] : d);
    const m = [pick('a', 'm11', 1), pick('b', 'm12', 0), pick('c', 'm21', 0), pick('d', 'm22', 1), pick('e', 'm41', 0), pick('f', 'm42', 0)];
    if (!m.every(Number.isFinite)) throw new TypeError('matrix values must be finite');
    return m;
  }
  function mul(m, a) {
    return [m[0] * a[0] + m[2] * a[1], m[1] * a[0] + m[3] * a[1], m[0] * a[2] + m[2] * a[3],
      m[1] * a[2] + m[3] * a[3], m[0] * a[4] + m[2] * a[5] + m[4], m[1] * a[4] + m[3] * a[5] + m[5]];
  }
  function invert(m) {
    const det = m[0] * m[3] - m[1] * m[2];
    if (!det || !Number.isFinite(det)) return null;
    return [m[3] / det, -m[1] / det, -m[2] / det, m[0] / det,
      (m[2] * m[5] - m[3] * m[4]) / det, (m[1] * m[4] - m[0] * m[5]) / det];
  }
  const apply = (m, x, y) => [m[0] * x + m[2] * y + m[4], m[1] * x + m[3] * y + m[5]];

  // --- paths: shared by the context's current path and Path2D ---
  // A path is `{ path: [cmd…], cp, sp }`: commands `['M', x, y]`, `['L', x, y]`,
  // `['Q', cx, cy, x, y]`, `['C', …6]`, `['Z']`; `cp` / `sp` are the current
  // point and the subpath start. A Path2D is in user space; the context's
  // current path is in device space (points are transformed as they're
  // added). Arcs, ellipses, arcTo and roundRect are lowered to these (cubics
  // per ≤ 90°).
  function push(t, cmd) {
    const p = t.__sf;
    if (p.canvas) {
      const src = cmd;
      cmd = [src[0]];
      for (let i = 1; i < src.length; i += 2) cmd.push(...apply(p.s.m, src[i], src[i + 1]));
    }
    p.path.push(cmd);
    if (cmd[0] === 'Z') p.cp = p.sp;
    else {
      p.cp = cmd.slice(-2);
      if (cmd[0] === 'M') p.sp = p.cp;
    }
  }
  const CODE = { M: 0, L: 1, Q: 2, C: 3, Z: 4 };
  const NAME = { M: 'moveTo', L: 'lineTo', Q: 'quadraticCurveTo', C: 'bezierCurveTo', Z: 'closePath' };
  // Append `cmds`; on a context also record them (or `native` instead, when
  // there is a dedicated op such as `arc`).
  function emit(t, cmds, native) {
    const canvas = t.__sf.canvas;
    for (const c of cmds) {
      push(t, c);
      if (canvas && !native) n.op(canvas, NAME[c[0]], ...c.slice(1));
    }
    if (canvas && native) n.op(canvas, ...native);
  }
  // Start an arc / ellipse: a line from the current point, else a move.
  const startCmd = (t, x, y) => [t.__sf.cp ? 'L' : 'M', x, y];
  // The ellipse arc as cubics (HTML "ellipse" steps 3–8).
  function ellipseCmds(t, x, y, rx, ry, rot, a0, a1, ccw) {
    let sweep = a1 - a0;
    if (!ccw && sweep >= TAU) sweep = TAU;
    else if (ccw && -sweep >= TAU) sweep = -TAU;
    else {
      sweep %= TAU;
      if (!ccw && sweep < 0) sweep += TAU;
      if (ccw && sweep > 0) sweep -= TAU;
    }
    const cr = Math.cos(rot), sr = Math.sin(rot);
    const pt = (th) => [x + rx * Math.cos(th) * cr - ry * Math.sin(th) * sr, y + rx * Math.cos(th) * sr + ry * Math.sin(th) * cr];
    const dt = (th) => [-rx * Math.sin(th) * cr - ry * Math.cos(th) * sr, -rx * Math.sin(th) * sr + ry * Math.cos(th) * cr];
    const cmds = [startCmd(t, ...pt(a0))];
    const segs = Math.max(1, Math.ceil(Math.abs(sweep) / (Math.PI / 2) - 1e-9));
    const step = sweep / segs;
    const k = 4 / 3 * Math.tan(step / 4);
    for (let i = 0, th = a0; i < segs; i++, th += step) {
      const p0 = pt(th), d0 = dt(th), p1 = pt(th + step), d1 = dt(th + step);
      cmds.push(['C', p0[0] + k * d0[0], p0[1] + k * d0[1], p1[0] - k * d1[0], p1[1] - k * d1[1], p1[0], p1[1]]);
    }
    return cmds;
  }
  const pathMethods = {
    moveTo(x, y) { const a = nums(arguments, 2); if (a) emit(this, [['M', ...a]]); },
    lineTo(x, y) { const a = nums(arguments, 2); if (a) emit(this, [this.__sf.cp ? ['L', ...a] : ['M', ...a]], ['lineTo', ...a]); },
    quadraticCurveTo(cx, cy, x, y) {
      const a = nums(arguments, 4);
      if (!a) return;
      emit(this, (this.__sf.cp ? [] : [['M', a[0], a[1]]]).concat([['Q', ...a]]), ['quadraticCurveTo', ...a]);
    },
    bezierCurveTo(c1x, c1y, c2x, c2y, x, y) {
      const a = nums(arguments, 6);
      if (!a) return;
      emit(this, (this.__sf.cp ? [] : [['M', a[0], a[1]]]).concat([['C', ...a]]), ['bezierCurveTo', ...a]);
    },
    closePath() { if (this.__sf.cp) emit(this, [['Z']]); },
    rect(x, y, w, h) {
      const a = nums(arguments, 4);
      if (!a) return;
      [x, y, w, h] = a;
      emit(this, [['M', x, y], ['L', x + w, y], ['L', x + w, y + h], ['L', x, y + h], ['Z'], ['M', x, y]], ['rect', ...a]);
    },
    arc(x, y, r, a0, a1, ccw) {
      const a = nums(arguments, 5);
      if (!a) return;
      if (a[2] < 0) throw err('IndexSizeError');
      emit(this, ellipseCmds(this, a[0], a[1], a[2], a[2], 0, a[3], a[4], !!ccw), ['arc', ...a, !!ccw]);
    },
    ellipse(x, y, rx, ry, rot, a0, a1, ccw) {
      const a = nums(arguments, 7);
      if (!a) return;
      if (a[2] < 0 || a[3] < 0) throw err('IndexSizeError');
      emit(this, ellipseCmds(this, ...a, !!ccw));
    },
    // HTML "arcTo": a line to the first tangent point, then the arc.
    arcTo(x1, y1, x2, y2, r) {
      const a = nums(arguments, 5);
      if (!a) return;
      [x1, y1, x2, y2, r] = a;
      if (r < 0) throw err('IndexSizeError');
      const t = this.__sf, inv = t.canvas ? invert(t.s.m) : [1, 0, 0, 1, 0, 0];
      const p0 = t.cp && inv && apply(inv, ...t.cp);
      if (!p0) return emit(this, [['M', x1, y1]]);
      const [x0, y0] = p0;
      const cross = (x1 - x0) * (y2 - y1) - (y1 - y0) * (x2 - x1);
      if ((x0 === x1 && y0 === y1) || (x1 === x2 && y1 === y2) || r === 0 || Math.abs(cross) < 1e-9) {
        return emit(this, [['L', x1, y1]]);
      }
      const u = Math.hypot(x0 - x1, y0 - y1), v = Math.hypot(x2 - x1, y2 - y1);
      const ux = (x0 - x1) / u, uy = (y0 - y1) / u, vx = (x2 - x1) / v, vy = (y2 - y1) / v;
      const half = Math.acos(Math.max(-1, Math.min(1, ux * vx + uy * vy))) / 2;
      const d = r / Math.tan(half), h = r / Math.sin(half);
      const bx = ux + vx, by = uy + vy, bl = Math.hypot(bx, by);
      const cx = x1 + bx / bl * h, cy = y1 + by / bl * h;
      const t1 = [x1 + ux * d, y1 + uy * d], t2 = [x1 + vx * d, y1 + vy * d];
      const s = Math.atan2(t1[1] - cy, t1[0] - cx), e = Math.atan2(t2[1] - cy, t2[0] - cx);
      emit(this, ellipseCmds(this, cx, cy, r, r, 0, s, e, cross < 0));
    },
    roundRect(x, y, w, h, radii) {
      const a = nums(arguments, 4);
      if (!a) return;
      [x, y, w, h] = a;
      let list = radii === undefined ? [0] : (typeof radii === 'object' && radii !== null && Symbol.iterator in radii) ? Array.from(radii) : [radii];
      if (list.length < 1 || list.length > 4) throw new RangeError('roundRect: 1 to 4 radii');
      list = list.map((r) => (typeof r === 'object' && r !== null ? [+r.x || 0, +r.y || 0] : [+r, +r]));
      if (!list.every((r) => r.every(Number.isFinite))) return;
      if (list.some((r) => r[0] < 0 || r[1] < 0)) throw new RangeError('roundRect: negative radius');
      const pick = [[0, 0, 0, 0], [0, 1, 0, 1], [0, 1, 2, 1], [0, 1, 2, 3]][list.length - 1];
      let [tl, tr, br, bl] = pick.map((i) => list[i].slice());
      // Negative sizes flip the corners; then scale radii that overlap.
      if (w < 0) { x += w; w = -w; [tl, tr, br, bl] = [tr, tl, bl, br]; }
      if (h < 0) { y += h; h = -h; [tl, tr, br, bl] = [bl, br, tr, tl]; }
      const f = Math.min(1, w / (tl[0] + tr[0]) || 1, w / (bl[0] + br[0]) || 1, h / (tl[1] + bl[1]) || 1, h / (tr[1] + br[1]) || 1);
      for (const r of [tl, tr, br, bl]) { r[0] *= f; r[1] *= f; }
      const P = Math.PI / 2;
      const corner = (cx, cy, r, a0) => ellipseCmds({ __sf: { cp: 1 } }, cx, cy, r[0], r[1], 0, a0, a0 + P, false).slice(1);
      emit(this, [['M', x + tl[0], y], ['L', x + w - tr[0], y], ...corner(x + w - tr[0], y + tr[1], tr, -P),
        ['L', x + w, y + h - br[1]], ...corner(x + w - br[0], y + h - br[1], br, 0),
        ['L', x + bl[0], y + h], ...corner(x + bl[0], y + h - bl[1], bl, P),
        ['L', x, y + tl[1]], ...corner(x + tl[0], y + tl[1], tl, 2 * P), ['Z'], ['M', x, y]]);
    },
  };

  // The path as polylines in device space: `[{ pts, closed }]` (curves
  // sampled), for the hit tests.
  function polylines(path, m) {
    const out = [];
    let cur = null;
    let last = [0, 0];
    const add = (x, y) => { last = [x, y]; cur.pts.push(apply(m, x, y)); };
    for (const c of path) {
      if (c[0] === 'M' || !cur) { cur = { pts: [], closed: false }; out.push(cur); }
      if (c[0] === 'M' || c[0] === 'L') add(c[1], c[2]);
      else if (c[0] === 'Z') { cur.closed = true; const s = cur.pts[0]; cur = { pts: [s], closed: false }; out.push(cur); }
      else {
        const p0 = last;
        for (let i = 1; i <= 16; i++) {
          const t = i / 16, u = 1 - t;
          if (c[0] === 'Q') add(u * u * p0[0] + 2 * u * t * c[1] + t * t * c[3], u * u * p0[1] + 2 * u * t * c[2] + t * t * c[4]);
          else add(u * u * u * p0[0] + 3 * u * u * t * c[1] + 3 * u * t * t * c[3] + t * t * t * c[5],
            u * u * u * p0[1] + 3 * u * u * t * c[2] + 3 * u * t * t * c[4] + t * t * t * c[6]);
        }
      }
    }
    return out;
  }
  function inPath(path, m, x, y, rule) {
    let wind = 0, cross = 0;
    for (const { pts } of polylines(path, m)) {
      for (let i = 0; i < pts.length; i++) {
        const [ax, ay] = pts[i], [bx, by] = pts[(i + 1) % pts.length];
        // On an edge counts as inside.
        if (distSeg(x, y, ax, ay, bx, by) < 1e-6) return true;
        if ((ay <= y) !== (by <= y)) {
          const xi = ax + (y - ay) / (by - ay) * (bx - ax);
          if (xi > x) { cross++; wind += by > ay ? 1 : -1; }
        }
      }
    }
    return rule === 'evenodd' ? cross % 2 === 1 : wind !== 0;
  }
  function distSeg(x, y, ax, ay, bx, by) {
    const dx = bx - ax, dy = by - ay, l = dx * dx + dy * dy;
    const t = l ? Math.max(0, Math.min(1, ((x - ax) * dx + (y - ay) * dy) / l)) : 0;
    return Math.hypot(x - ax - t * dx, y - ay - t * dy);
  }
  // shortcut: a point within lineWidth/2 of a segment, in user space; caps,
  // joins and dashes are ignored — test the real stroke outline when a page
  // needs exactness. `toUser` maps the path's points to user space.
  function inStroke(path, toUser, ux, uy, lw) {
    for (const { pts, closed } of polylines(path, toUser)) {
      const k = closed ? pts.length : pts.length - 1;
      for (let i = 0; i < k; i++) {
        const [ax, ay] = pts[i], [bx, by] = pts[(i + 1) % pts.length];
        if (distSeg(ux, uy, ax, ay, bx, by) <= lw / 2) return true;
      }
    }
    return false;
  }
  // The flat `[code, …args]` numbers `op('path', …)` reads.
  const flat = (path) => path.flatMap((c) => [CODE[c[0]], ...c.slice(1)]);

  // --- Path2D ---
  class Path2D {
    constructor(src) {
      hide(this, '__sf', { path: [], cp: null, sp: null });
      if (src instanceof Path2D) {
        Object.assign(this.__sf, { path: src.__sf.path.slice(), cp: src.__sf.cp, sp: src.__sf.sp });
      } else if (src !== undefined) {
        const f = n.svgPath(String(src));
        for (let i = 0; i < f.length;) {
          const k = 'MLQCZ'[f[i]], len = [2, 2, 4, 6, 0][f[i]];
          push(this, [k, ...f.slice(i + 1, i + 1 + len)]);
          i += len + 1;
        }
      }
    }
    addPath(p, m) {
      if (!(p instanceof Path2D)) throw new TypeError('addPath: not a Path2D');
      const t = matrixInit(m);
      for (const c of p.__sf.path) {
        const out = [c[0]];
        for (let i = 1; i < c.length; i += 2) out.push(...apply(t, c[i], c[i + 1]));
        push(this, out);
      }
    }
  }
  methods(Path2D.prototype, pathMethods);
  hide(g, 'Path2D', Path2D);

  // --- ImageData ---
  const ulong = (v) => {
    v = +v;
    if (!Number.isFinite(v)) throw new TypeError('not a finite number');
    return Math.trunc(v) >>> 0;
  };
  class ImageData {
    constructor(a, b, c) {
      if (arguments.length < 2) throw new TypeError('ImageData: 2 arguments required');
      let data, w, h;
      if (a instanceof Uint8ClampedArray) {
        data = a;
        w = ulong(b);
        if (!data.length || data.length % 4) throw err('InvalidStateError');
        if (!w || (data.length / 4) % w) throw err('IndexSizeError');
        h = data.length / 4 / w;
        if (c !== undefined && ulong(c) !== h) throw err('IndexSizeError');
      } else {
        w = ulong(a);
        h = ulong(b);
        if (!w || !h) throw err('IndexSizeError');
        data = new Uint8ClampedArray(w * h * 4);
      }
      hide(this, '__sf', { w, h, data });
      hide(this, '__sf_image', true); // for `worker/clone.rs`
    }
    get width() { return this.__sf.w; }
    get height() { return this.__sf.h; }
    get data() { return this.__sf.data; }
    get colorSpace() { return 'srgb'; }
  }
  Object.defineProperty(ImageData.prototype, Symbol.toStringTag, { value: 'ImageData', configurable: true });
  hide(g, 'ImageData', ImageData);

  // --- CanvasGradient / CanvasPattern ---
  const Gradient = g.CanvasGradient, Pattern = g.CanvasPattern;
  const addStop = Gradient.prototype.addColorStop;
  methods(Gradient.prototype, {
    addColorStop(offset, color) {
      offset = +offset;
      if (!Number.isFinite(offset)) throw new TypeError('offset must be finite');
      if (offset < 0 || offset > 1) throw err('IndexSizeError');
      // A gradient has no element: its `currentColor` is black.
      if (String(color).trim().toLowerCase() === 'currentcolor') color = 'black';
      if (!n.color(String(color))) throw err('SyntaxError');
      addStop.call(this, offset, color);
    },
  });
  methods(Pattern.prototype, {
    setTransform(m) { n.patternTransform(this, ...matrixInit(m)); },
  });

  // --- CanvasRenderingContext2D ---
  const DEFAULTS = {
    fillStyle: '#000000', strokeStyle: '#000000', lineWidth: 1, globalAlpha: 1,
    lineCap: 'butt', lineJoin: 'miter', miterLimit: 10, lineDashOffset: 0,
    font: '10px sans-serif', textAlign: 'start', textBaseline: 'alphabetic',
    direction: 'inherit', letterSpacing: '0px', wordSpacing: '0px', fontKerning: 'auto',
    fontStretch: 'normal',
    globalCompositeOperation: 'source-over', imageSmoothingEnabled: true,
    imageSmoothingQuality: 'low', shadowColor: 'rgba(0, 0, 0, 0)', shadowBlur: 0,
    shadowOffsetX: 0, shadowOffsetY: 0, filter: 'none',
  };
  const fresh = () => Object.assign({}, DEFAULTS, { lineDash: [], m: [1, 0, 0, 1, 0, 0], shadowRGBA: [0, 0, 0, 0] });
  function C2D() { throw new TypeError('Illegal constructor'); }
  const proto = C2D.prototype;
  defineProperty(proto, Symbol.toStringTag, { value: 'CanvasRenderingContext2D', configurable: true });
  hide(g, 'CanvasRenderingContext2D', C2D);
  const rec = (c, ...a) => n.op(c.__sf.canvas, ...a);
  // A color for context `c`: `currentColor` is the canvas's computed `color`
  // when it is in a document (else black), taken at assignment time.
  function colorOf(c, v) {
    v = String(v);
    if (v.trim().toLowerCase() === 'currentcolor') {
      const el = c.__sf.canvas;
      v = el.isConnected ? g.getComputedStyle(el).color : 'black';
    }
    return n.color(v);
  }
  function clearState(c) {
    Object.assign(c.__sf, { s: fresh(), stack: [], path: [], cp: null, sp: null });
  }

  function attr(name, set) {
    defineProperty(proto, name, {
      get() { return this.__sf.s[name]; },
      set(v) { set.call(this, this.__sf.s, v); },
      enumerable: true, configurable: true,
    });
  }
  // A number attribute: kept (and recorded as `op`) when `ok`.
  function numAttr(name, ok, op) {
    attr(name, function (s, v) {
      v = +v;
      if (!Number.isFinite(v) || !ok(v)) return;
      s[name] = v;
      if (op) rec(this, op, v);
      else rec(this, 'shadow', ...s.shadowRGBA, s.shadowBlur, s.shadowOffsetX, s.shadowOffsetY);
    });
  }
  numAttr('lineWidth', (v) => v > 0, 'lineWidth');
  numAttr('globalAlpha', (v) => v >= 0 && v <= 1, 'globalAlpha');
  numAttr('miterLimit', (v) => v > 0, 'miterLimit');
  numAttr('lineDashOffset', () => true, 'lineDashOffset');
  numAttr('shadowBlur', (v) => v >= 0);
  numAttr('shadowOffsetX', () => true);
  numAttr('shadowOffsetY', () => true);
  // A keyword attribute: kept (and recorded as `op`, if any) when listed.
  function keyAttr(name, list, op) {
    attr(name, function (s, v) {
      v = String(v);
      if (!list.includes(v)) return;
      s[name] = v;
      if (op) rec(this, op, v);
    });
  }
  keyAttr('lineCap', ['butt', 'round', 'square'], 'lineCap');
  keyAttr('lineJoin', ['round', 'bevel', 'miter'], 'lineJoin');
  keyAttr('textAlign', ['start', 'end', 'left', 'right', 'center'], 'textAlign');
  keyAttr('textBaseline', ['top', 'hanging', 'middle', 'alphabetic', 'ideographic', 'bottom'], 'textBaseline');
  keyAttr('globalCompositeOperation', ['source-over', 'source-in', 'source-out', 'source-atop',
    'destination-over', 'destination-in', 'destination-out', 'destination-atop', 'lighter', 'copy',
    'xor', 'multiply', 'screen', 'overlay', 'darken', 'lighten', 'color-dodge', 'color-burn',
    'hard-light', 'soft-light', 'difference', 'exclusion', 'hue', 'saturation', 'color',
    'luminosity', 'clear'], 'composite');
  // shortcut: `direction`, `fontKerning`, `letterSpacing`, `wordSpacing` and
  // `imageSmoothingQuality` are kept for their getters but don't change
  // drawing; pass them to the text / image ops when a test draws with them.
  keyAttr('direction', ['ltr', 'rtl', 'inherit']);
  keyAttr('fontKerning', ['auto', 'normal', 'none']);
  keyAttr('fontStretch', ['ultra-condensed', 'extra-condensed', 'condensed', 'semi-condensed', 'normal',
    'semi-expanded', 'expanded', 'extra-expanded', 'ultra-expanded'], 'fontStretch'); // E152-M3
  keyAttr('imageSmoothingQuality', ['low', 'medium', 'high']);
  for (const k of ['letterSpacing', 'wordSpacing']) {
    attr(k, function (s, v) {
      v = String(v).trim();
      const m = /^(-?(?:\d+|\d*\.\d+))(px|em|rem|ex|ch|pt|pc|in|cm|mm|q)$/i.exec(v);
      if (m) s[k] = +m[1] + m[2].toLowerCase();
      else if (v === '0') s[k] = '0px';
    });
  }
  attr('imageSmoothingEnabled', function (s, v) {
    s.imageSmoothingEnabled = !!v;
    rec(this, 'smoothing', !!v);
  });
  attr('filter', function (s, v) {
    v = String(v);
    s.filter = v;
    rec(this, 'filter', v);
  });
  attr('font', function (s, v) {
    v = String(v);
    if (rec(this, 'font', v)) s.font = v;
  });
  attr('shadowColor', function (s, v) {
    const c = colorOf(this, v);
    if (!c) return;
    Object.assign(s, { shadowColor: serialize(c), shadowRGBA: c });
    rec(this, 'shadow', ...c, s.shadowBlur, s.shadowOffsetX, s.shadowOffsetY);
  });
  for (const k of ['fillStyle', 'strokeStyle']) {
    const kind = k === 'fillStyle' ? 'fill' : 'stroke';
    attr(k, function (s, v) {
      if (v instanceof Gradient) rec(this, kind + 'Gradient', v);
      else if (v instanceof Pattern) rec(this, kind + 'Pattern', v);
      else {
        const c = colorOf(this, v);
        if (!c) return;
        v = serialize(c);
        rec(this, kind + 'Color', ...c);
      }
      s[k] = v;
    });
  }
  defineProperty(proto, 'canvas', {
    get() { return this.__sf.of || this.__sf.canvas; }, enumerable: true, configurable: true,
  });

  // Multiply the transform by `m` and record it.
  function xf(c, m) {
    c.__sf.s.m = mul(c.__sf.s.m, m);
    rec(c, 'transform', ...m);
  }
  // E149-M6: what stands behind `v`: `{ source, w, h }` for the natives, for an
  // OffscreenCanvas `{ el, w, h }`, of any frame of the page; else null.
  function behind(v) {
    const size = n.bitmapSize(v);
    if (size) return { source: v, w: size[0], h: size[1] };
    const own = v !== null && typeof v === 'object' ? v.__sf_off : undefined;
    return own ? { source: own.el, w: own.w, h: own.h } : null;
  }
  const isImage = (v) => v instanceof g.HTMLImageElement || v instanceof g.HTMLCanvasElement;
  const otherImage = (v) => ['SVGImageElement', 'HTMLVideoElement', 'ImageBitmap', 'OffscreenCanvas', 'VideoFrame']
    .some((k) => g[k] && v instanceof g[k]);
  // `fill` / `clip` arguments: `([path], [fillRule])`.
  function pathArgs(args) {
    const p = args[0] instanceof Path2D ? args[0] : null;
    const rule = args[p ? 1 : 0] === undefined ? 'nonzero' : String(args[p ? 1 : 0]);
    if (rule !== 'nonzero' && rule !== 'evenodd') throw new TypeError('invalid fill rule');
    return [p, rule === 'evenodd' ? 'EvenOdd' : ''];
  }
  // `isPointIn*` arguments: `([path], x, y, [fillRule])`.
  function hitArgs(c, args) {
    const p = args[0] instanceof Path2D ? args[0] : null;
    const a = nums(Array.prototype.slice.call(args, p ? 1 : 0), 2);
    const rule = args[p ? 3 : 2] === undefined ? 'nonzero' : String(args[p ? 3 : 2]);
    return [(p || c).__sf.path, a, rule, !p];
  }

  methods(proto, Object.assign({}, pathMethods, {
    save() {
      const t = this.__sf;
      t.stack.push(Object.assign({}, t.s, { lineDash: t.s.lineDash.slice(), m: t.s.m.slice() }));
      rec(this, 'save');
    },
    restore() {
      const t = this.__sf;
      if (!t.stack.length) return;
      t.s = t.stack.pop();
      rec(this, 'restore');
    },
    reset() {
      n.reset(this.__sf.canvas);
      clearState(this);
    },
    isContextLost() { return false; },
    getContextAttributes() {
      return { alpha: true, colorSpace: 'srgb', desynchronized: false, willReadFrequently: false };
    },
    translate(x, y) { const a = nums(arguments, 2); if (a) xf(this, [1, 0, 0, 1, a[0], a[1]]); },
    scale(x, y) { const a = nums(arguments, 2); if (a) xf(this, [a[0], 0, 0, a[1], 0, 0]); },
    rotate(t) {
      const a = nums(arguments, 1);
      if (!a) return;
      const c = Math.cos(a[0]), s = Math.sin(a[0]);
      xf(this, [c, s, -s, c, 0, 0]);
    },
    transform(a, b, c, d, e, f) { const m = nums(arguments, 6); if (m) xf(this, m); },
    setTransform(a, b, c, d, e, f) {
      const m = arguments.length <= 1 ? matrixInit(a) : nums(arguments, 6);
      if (!m) return;
      this.__sf.s.m = m;
      rec(this, 'setTransform', ...m);
    },
    resetTransform() { this.setTransform(1, 0, 0, 1, 0, 0); },
    getTransform() { return new g.DOMMatrix(this.__sf.s.m); },
    setLineDash(segments) {
      const d = Array.from(segments, Number);
      if (!d.every((v) => Number.isFinite(v) && v >= 0)) return;
      const dash = d.length % 2 ? d.concat(d) : d;
      this.__sf.s.lineDash = dash;
      rec(this, 'setLineDash', dash.slice());
    },
    getLineDash() { return this.__sf.s.lineDash.slice(); },
    fillRect(x, y, w, h) { const a = nums(arguments, 4); if (a) rec(this, 'fillRect', ...a); },
    strokeRect(x, y, w, h) { const a = nums(arguments, 4); if (a) rec(this, 'strokeRect', ...a); },
    clearRect(x, y, w, h) { const a = nums(arguments, 4); if (a) rec(this, 'clearRect', ...a); },
    beginPath() {
      Object.assign(this.__sf, { path: [], cp: null, sp: null });
      rec(this, 'beginPath');
    },
    fill() {
      const [p, rule] = pathArgs(arguments);
      if (p) rec(this, 'path', 'fill' + rule, flat(p.__sf.path));
      else rec(this, 'fill' + rule);
    },
    stroke(p) {
      if (p instanceof Path2D) rec(this, 'path', 'stroke', flat(p.__sf.path));
      else rec(this, 'stroke');
    },
    clip() {
      const [p, rule] = pathArgs(arguments);
      if (p) rec(this, 'path', 'clip' + rule, flat(p.__sf.path));
      else rec(this, 'clip' + rule);
    },
    isPointInPath() {
      const [path, a, rule, own] = hitArgs(this, arguments);
      return !!a && inPath(path, own ? [1, 0, 0, 1, 0, 0] : this.__sf.s.m, a[0], a[1], rule);
    },
    isPointInStroke() {
      const [path, a, , own] = hitArgs(this, arguments);
      const inv = invert(this.__sf.s.m);
      if (!a || !inv) return false;
      return inStroke(path, own ? inv : [1, 0, 0, 1, 0, 0], ...apply(inv, a[0], a[1]), this.__sf.s.lineWidth);
    },
    fillText(text, x, y, maxWidth) { drawText(this, 'fillText', arguments); },
    strokeText(text, x, y, maxWidth) { drawText(this, 'strokeText', arguments); },
    // shortcut: the boxes are the font's, not the glyphs'; ask paint for the
    // outlines when a page aligns text by `actualBoundingBox*`.
    measureText(text) {
      // E105-M3c: with the page's fonts. White space is drawn as spaces.
      text = String(text).replace(/[\t\n\f\r]/g, ' ');
      const s = this.__sf.s;
      const [width, ascent, descent] = n.measure(text, s.font, s.fontStretch);
      const left = s.textAlign === 'center' ? width / 2
        : s.textAlign === 'right' || s.textAlign === 'end' ? width : 0;
      return {
        width, actualBoundingBoxLeft: left, actualBoundingBoxRight: width - left,
        fontBoundingBoxAscent: ascent, fontBoundingBoxDescent: descent,
        actualBoundingBoxAscent: ascent, actualBoundingBoxDescent: descent,
      };
    },
    drawImage(image) {
      const k = arguments.length;
      if (k !== 3 && k !== 5 && k !== 9) throw new TypeError('drawImage: 3, 5 or 9 arguments');
      const own = behind(image); // E149-M6
      if (own) {
        const { source, w, h } = own;
        if (!w || !h) throw err('InvalidStateError');
        const a = nums(Array.prototype.slice.call(arguments, 1), k - 1);
        if (a) rec(this, 'drawImage', source, ...(k === 5 ? [0, 0, w, h] : []), ...a);
        return;
      }
      if (!isImage(image)) {
        if (otherImage(image)) return;
        throw new TypeError('drawImage: not an image source');
      }
      if (image instanceof g.HTMLCanvasElement && (!image.width || !image.height)) throw err('InvalidStateError');
      const a = nums(Array.prototype.slice.call(arguments, 1), k - 1);
      if (a) rec(this, 'drawImage', image, ...a);
    },
    createLinearGradient(x0, y0, x1, y1) {
      const a = nums(arguments, 4);
      if (!a) throw new TypeError('createLinearGradient: non-finite argument');
      return n.gradient(...a);
    },
    createRadialGradient(x0, y0, r0, x1, y1, r1) {
      const a = nums(arguments, 6);
      if (!a) throw new TypeError('createRadialGradient: non-finite argument');
      if (a[2] < 0 || a[5] < 0) throw err('IndexSizeError');
      return n.gradient(...a);
    },
    createPattern(image, repetition) {
      const own = behind(image); // E149-M6
      if (own && (!own.w || !own.h)) throw err('InvalidStateError');
      if (own) image = own.source;
      if (!own && !isImage(image)) {
        if (otherImage(image)) return null;
        throw new TypeError('createPattern: not an image source');
      }
      if (image instanceof g.HTMLCanvasElement && (!image.width || !image.height)) throw err('InvalidStateError');
      const rep = repetition === null || repetition === '' ? 'repeat' : String(repetition);
      if (!['repeat', 'repeat-x', 'repeat-y', 'no-repeat'].includes(rep)) throw err('SyntaxError');
      return n.pattern(image, rep);
    },
    createImageData(w, h) {
      if (!this || !this.__sf) throw new TypeError('Illegal invocation');
      if (w instanceof ImageData) return new ImageData(w.width, w.height);
      const a = nums(arguments, 2);
      if (!a) throw new TypeError('createImageData: non-finite argument');
      const [aw, ah] = a.map((v) => Math.abs(Math.trunc(v)));
      if (!aw || !ah) throw err('IndexSizeError');
      return new ImageData(aw, ah);
    },
    getImageData(sx, sy, sw, sh) {
      const a = nums(arguments, 4);
      if (!a) throw new TypeError('getImageData: non-finite argument');
      let [x, y, w, h] = a.map(Math.trunc);
      if (!w || !h) throw err('IndexSizeError');
      if (w < 0) { x += w; w = -w; }
      if (h < 0) { y += h; h = -h; }
      return new ImageData(n.pixels(this.__sf.canvas, x, y, w, h), w, h);
    },
    putImageData(data, dx, dy, dirtyX, dirtyY, dirtyWidth, dirtyHeight) {
      const k = arguments.length;
      if (k !== 3 && k !== 7) throw new TypeError('putImageData: 3 or 7 arguments');
      if (!(data instanceof ImageData)) throw new TypeError('putImageData: not an ImageData');
      const v = Array.prototype.slice.call(arguments, 1).map((x) => (Number.isFinite(+x) ? Math.trunc(+x) : 0));
      const W = data.width, H = data.height;
      let [x, y, w, h] = k === 7 ? v.slice(2) : [0, 0, W, H];
      if (w < 0) { x += w; w = -w; }
      if (h < 0) { y += h; h = -h; }
      if (x < 0) { w += x; x = 0; }
      if (y < 0) { h += y; y = 0; }
      w = Math.min(w, W - x);
      h = Math.min(h, H - y);
      if (w <= 0 || h <= 0) return;
      const out = new Uint8ClampedArray(w * h * 4);
      for (let r = 0; r < h; r++) {
        out.set(data.data.subarray(((y + r) * W + x) * 4, ((y + r) * W + x + w) * 4), r * w * 4);
      }
      rec(this, 'putImageData', v[0] + x, v[1] + y, w, h, out);
    },
  }));
  function drawText(c, op, args) {
    const a = nums(Array.prototype.slice.call(args, 1), 2);
    if (!a) return;
    if (args[3] !== undefined) {
      const mw = +args[3];
      if (!Number.isFinite(mw) || mw <= 0) return;
      rec(c, op, String(args[0]), ...a, mw);
    } else rec(c, op, String(args[0]), ...a);
  }

  // --- HTMLCanvasElement ---
  const CP = g.HTMLCanvasElement.prototype;
  const find = (k) => {
    for (let p = CP; p; p = Object.getPrototypeOf(p)) {
      const d = Object.getOwnPropertyDescriptor(p, k);
      if (d) return d;
    }
    return undefined;
  };
  // Setting width / height clears the bitmap (Rust) and the context state.
  for (const k of ['width', 'height']) {
    const d = find(k);
    defineProperty(CP, k, {
      get: d.get,
      set(v) {
        d.set.call(this, v);
        if (this.__sf_ctx2d) clearState(this.__sf_ctx2d);
      },
      enumerable: true, configurable: true,
    });
  }
  function bytesToBase64(buf) {
    const u = new Uint8Array(buf);
    let s = '';
    for (let i = 0; i < u.length; i += 8192) s += String.fromCharCode.apply(null, u.subarray(i, i + 8192));
    return g.btoa(s);
  }
  function context(el, of) {
    n.init(el);
    const c = Object.create(of ? OffscreenC2D.prototype : proto);
    hide(c, '__sf', { canvas: el, of });
    clearState(c);
    hide(el, '__sf_ctx2d', c);
    return c;
  }
  methods(CP, {
    getContext(type) {
      // E143-M1
      if (arguments.length < 1) {
        throw new TypeError("Failed to execute 'getContext': 1 argument required");
      }
      type = String(type);
      const shown = this.__sf_shown;
      if (type === 'bitmaprenderer' && (shown || !this.__sf_ctx2d)) {
        if (shown) return shown;
        const r = Object.create(ImageBitmapRenderingContext.prototype);
        hide(r, '__sf', { canvas: this });
        hide(this, '__sf_shown', r);
        return r;
      }
      if (type !== '2d' || shown) return null;
      return this.__sf_ctx2d || context(this);
    },
    // shortcut: always PNG (the spec's fallback for any other type).
    toDataURL() {
      if (!this.width || !this.height) return 'data:,';
      return 'data:image/png;base64,' + bytesToBase64(n.png(this));
    },
    toBlob(callback) {
      if (typeof callback !== 'function') throw new TypeError('toBlob: callback is not a function');
      const blob = this.width && this.height ? new g.Blob([n.png(this)], { type: 'image/png' }) : null;
      g.setTimeout(() => callback(blob), 0);
    },
  });

  // --- E149-M6: OffscreenCanvas, ImageBitmap ---
  // An OffscreenCanvas has a canvas element behind it that is in no document; an
  // ImageBitmap is native (`canvas.rs`): what a page may read back is decided there.
  // shortcut: not in workers (`scope.js`), whose thread has no rasterizer, and none can
  // be sent there; hand them paint's when a page draws in one.
  const doc = n.document;
  const create = doc.createElement;
  const toBlob = CP.toBlob;
  const ImageBitmap = g.ImageBitmap;
  const dimension = (v) => {
    v = Math.trunc(Number(v));
    if (!(v >= 0 && v <= Number.MAX_SAFE_INTEGER)) throw new TypeError('not a canvas dimension');
    return v;
  };
  const MOST = 2 ** 28; // pixels
  class OffscreenCanvas extends g.EventTarget {
    constructor(width, height) {
      if (arguments.length < 2) throw new TypeError('OffscreenCanvas: 2 arguments required');
      const [w, h] = [dimension(width), dimension(height)];
      super();
      const el = create.call(doc, 'canvas');
      el.width = w;
      el.height = h;
      hide(this, '__sf_off', { el, w, h });
      hide(this, '__sf_opaque', true); // no structured clone
    }
    get width() { return this.__sf_off.w; }
    set width(v) { const t = this.__sf_off; t.el.width = t.w = dimension(v); }
    get height() { return this.__sf_off.h; }
    set height(v) { const t = this.__sf_off; t.el.height = t.h = dimension(v); }
    getContext(type) {
      const { el } = this.__sf_off;
      return String(type) === '2d' ? el.__sf_ctx2d || context(el, this) : null;
    }
    convertToBlob() {
      return new Promise((resolve, reject) => {
        const { el, w, h } = this.__sf_off;
        if (!w || !h) throw err('IndexSizeError');
        if (w * h > MOST) throw err('EncodingError');
        toBlob.call(el, (b) => (b ? resolve(b) : reject(err('EncodingError'))));
      });
    }
    transferToImageBitmap() {
      const { el, w, h } = this.__sf_off;
      if (!el.__sf_ctx2d || !w || !h) throw err('InvalidStateError');
      return n.take(el);
    }
  }
  function OffscreenC2D() { throw new TypeError('Illegal constructor'); }
  Object.defineProperties(OffscreenC2D.prototype, Object.getOwnPropertyDescriptors(proto));
  hide(OffscreenC2D.prototype, 'constructor', OffscreenC2D);
  class ImageBitmapRenderingContext {
    constructor() { throw new TypeError('Illegal constructor'); }
    get canvas() { return this.__sf.canvas; }
    transferFromImageBitmap(bitmap) {
      const { canvas } = this.__sf;
      if (bitmap === null) return void n.show(canvas, null);
      const size = n.bitmapSize(bitmap);
      if (!size) throw new TypeError('transferFromImageBitmap: not an ImageBitmap');
      if (!size[0]) throw err('InvalidStateError');
      // The bitmap is the whole of the canvas from now on.
      [canvas.width, canvas.height] = size;
      n.show(canvas, bitmap);
    }
  }
  // What `createImageBitmap` takes: `{ source, w, h }`.
  async function decoded(source) {
    if (source instanceof g.Blob) {
      source = n.decode(await source.arrayBuffer());
      if (!source) throw err('InvalidStateError');
    } else if (source instanceof ImageData) {
      source = n.bitmapOf(source.data, source.width, source.height);
    }
    const own = behind(source);
    if (own) {
      if (!own.w || !own.h) throw err('InvalidStateError');
      return own;
    }
    if (!isImage(source)) throw new TypeError('createImageBitmap: not an image source');
    const canvas = source instanceof g.HTMLCanvasElement;
    const [w, h] = canvas ? [source.width, source.height]
      : [source.naturalWidth, source.naturalHeight];
    if (!canvas && !source.complete || !w || !h) throw err('InvalidStateError');
    return { source, w, h };
  }
  const OPTIONS = {
    imageOrientation: ['from-image', 'flipY', 'none'],
    premultiplyAlpha: ['default', 'none', 'premultiply'],
    colorSpaceConversion: ['default', 'none'],
    resizeQuality: ['low', 'pixelated', 'medium', 'high'],
  };
  async function createImageBitmap(source, sx, sy, sw, sh, options) {
    const k = arguments.length;
    if (!k || k === 3 || k === 4) throw new TypeError('createImageBitmap: 1, 2, 5 or 6 arguments');
    const crop = k > 4;
    if (!crop) options = sx;
    const o = options === undefined || options === null ? {} : options;
    const chosen = {};
    for (const name of Object.keys(OPTIONS)) {
      const v = o[name];
      chosen[name] = v === undefined ? OPTIONS[name][0] : String(v);
      if (!OPTIONS[name].includes(chosen[name])) throw new TypeError(name + ': ' + chosen[name]);
    }
    if (crop) {
      [sx, sy, sw, sh] = [sx, sy, sw, sh].map((v) => Math.trunc(Number(v)) || 0);
      if (!sw || !sh) throw new RangeError('createImageBitmap: an empty part of the image');
    }
    const { source: from, w: W, h: H } = await decoded(source);
    if (!crop) [sx, sy, sw, sh] = [0, 0, W, H];
    if (sw < 0) { sx += sw; sw = -sw; }
    if (sh < 0) { sy += sh; sh = -sh; }
    const size = (v, other, a, b) => (v !== undefined ? Math.trunc(Number(v))
      : other !== undefined ? Math.ceil(Number(other) * a / b) : a);
    const w = size(o.resizeWidth, o.resizeHeight, sw, sh);
    const h = size(o.resizeHeight, o.resizeWidth, sh, sw);
    const flips = chosen.imageOrientation === 'flipY';
    const whole = w !== sw || h !== sh || flips;
    if (!(w > 0 && h > 0) || whole && w * h > MOST) throw err('InvalidStateError');
    // As much of it as has a part of the image.
    const part = (s, size, all) => Math.max(1, Math.min(size, all - s));
    const pixels = whole ? [w, h] : [part(sx, sw, W), part(sy, sh, H)];
    const smooth = chosen.resizeQuality !== 'pixelated';
    return n.bitmap(from, [w, h], pixels, [sx, sy, sw, sh, w, h], flips, smooth);
  }
  const all = { OffscreenCanvas, ImageBitmapRenderingContext, createImageBitmap };
  for (const k of Object.keys(all)) hide(g, k, all[k]);
  hide(g, 'OffscreenCanvasRenderingContext2D', OffscreenC2D);
  const names = [
    [OffscreenC2D, 'OffscreenCanvasRenderingContext2D'], [OffscreenCanvas, 'OffscreenCanvas'],
    [ImageBitmap, 'ImageBitmap'], [ImageBitmapRenderingContext, 'ImageBitmapRenderingContext'],
  ];
  for (const [c, name] of names) {
    defineProperty(c, 'name', { value: name, configurable: true });
    defineProperty(c.prototype, Symbol.toStringTag, { value: name, configurable: true });
  }
});
