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

  for (const name of ['SVGLength', 'SVGAngle', 'SVGNumber', 'SVGRect', 'SVGPoint', 'SVGMatrix', 'SVGPreserveAspectRatio', 'SVGTransform', 'SVGUnitTypes', 'SVGLengthList', 'SVGNumberList', 'SVGTransformList', 'SVGPointList', 'SVGAnimatedLength', 'SVGAnimatedNumber', 'SVGAnimatedInteger', 'SVGAnimatedEnumeration', 'SVGAnimatedBoolean', 'SVGAnimatedString', 'SVGAnimatedRect', 'SVGAnimatedAngle', 'SVGAnimatedPreserveAspectRatio', 'SVGAnimatedLengthList', 'SVGAnimatedNumberList', 'SVGAnimatedTransformList', 'TimeEvent', 'DOMPoint', 'DOMPointReadOnly']) {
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
