// E117-M1: the SVG DOM — the SMIL timeline of the document from script
// (`SVGSVGElement`). Evaluated after `interfaces.js` with the natives of
// `svg.rs`.
// shortcut: one timeline per document, not per outermost `<svg>`; split it
// when a page with two SVG fragments drives them apart.
// E117-M5: the rest of the SVG DOM is `svg_dom.js`, evaluated the first
// time a script meets an SVG element or one of the types below
// (`native.full()`): it costs every page with a script ~15 ms.
(function (native) {
  'use strict';
  const g = globalThis;
  const define = Object.defineProperty;
  const methods = (p, obj) => {
    for (const k of Object.keys(obj)) define(p, k, { value: obj[k], writable: true, enumerable: true, configurable: true });
  };
  const float = (v) => {
    const n = Number(v);
    if (!Number.isFinite(n)) throw new TypeError('The provided float value is non-finite.');
    return n;
  };

  methods(g.SVGSVGElement.prototype, {
    pauseAnimations() {
      if (!native.paused()) native.set(native.time(), true);
    },
    unpauseAnimations() {
      if (native.paused()) native.set(native.time(), false);
    },
    animationsPaused() { return native.paused(); },
    getCurrentTime() { return native.time(); },
    setCurrentTime(seconds) {
      native.set(Math.max(0, float(seconds)), native.paused());
    },
  });

  // --- E117-M4: geometry ---
  // A minimal DOMPoint (getPointAtLength, getScreenCTM tests). E235-M1: workers have it, too.
  // shortcut: no DOMPointReadOnly.fromPoint / matrixTransform with DOMMatrix;
  // add them with the rest of Geometry Interfaces.
  {
    const P = new WeakMap();
    const coord = (i, rw) => ({
      get() { return P.get(this)[i]; }, set: rw ? function (v) { P.get(this)[i] = Number(v); } : undefined,
      enumerable: true, configurable: true,
    });
    class DOMPointReadOnly {
      constructor(x = 0, y = 0, z = 0, w = 1) { P.set(this, [x, y, z, w].map(Number)); }
      matrixTransform(m) {
        const { a = 1, b = 0, c = 0, d = 1, e = 0, f = 0 } = m, [x, y, z, w] = P.get(this);
        return new g.DOMPoint(a * x + c * y + e, b * x + d * y + f, z, w);
      }
      toJSON() { return { x: this.x, y: this.y, z: this.z, w: this.w }; }
    }
    class DOMPoint extends DOMPointReadOnly {}
    'xyzw'.split('').forEach((k, i) => {
      define(DOMPointReadOnly.prototype, k, coord(i, false));
      define(DOMPoint.prototype, k, coord(i, true));
    });
    for (const C of [DOMPointReadOnly, DOMPoint]) define(g, C.name, { value: C, writable: true, configurable: true });
  }

  for (const name of ['SVGLength', 'SVGAngle', 'SVGNumber', 'SVGRect', 'SVGPoint', 'SVGMatrix', 'SVGPreserveAspectRatio', 'SVGTransform', 'SVGUnitTypes', 'SVGLengthList', 'SVGNumberList', 'SVGTransformList', 'SVGPointList', 'SVGAnimatedLength', 'SVGAnimatedNumber', 'SVGAnimatedInteger', 'SVGAnimatedEnumeration', 'SVGAnimatedBoolean', 'SVGAnimatedString', 'SVGAnimatedRect', 'SVGAnimatedAngle', 'SVGAnimatedPreserveAspectRatio', 'SVGAnimatedLengthList', 'SVGAnimatedNumberList', 'SVGAnimatedTransformList', 'TimeEvent']) {
    define(g, name, {
      get() {
        delete g[name];
        native.full();
        return g[name];
      },
      set(v) { define(g, name, { value: v, writable: true, configurable: true }); },
      configurable: true,
    });
  }
  // A document whose animations wait for events nobody touched from script.
  g.addEventListener('DOMContentLoaded', () => {
    if (g.document && g.document.querySelector('[onbegin], [onend], [onrepeat], animate, set, animateMotion, animateTransform')) native.full();
  });
})
