// E117-M1: the SVG DOM — the SMIL timeline of the document from script
// (`SVGSVGElement`). Evaluated after `interfaces.js` with the natives of
// `svg.rs`.
// shortcut: one timeline per document, not per outermost `<svg>`; split it
// when a page with two SVG fragments drives them apart.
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
})
