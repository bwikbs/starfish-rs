// E144-M10: what the shims know of an object, kept in a private field of it, so
// that no script can reach it. One for all realms of a page (`dom::private`).
(() => {
  'use strict';
  class Slot extends function (object) { return object; } {
    #state;
    constructor(object, state) { super(object); this.#state = state; }
    static get(object) {
      return object !== null && (typeof object === 'object' || typeof object === 'function')
        && #state in object ? object.#state : undefined;
    }
    static set(object, state) {
      if (#state in object) object.#state = state; else new Slot(object, state);
    }
  }
  return { __proto__: null, get: Slot.get, set: Slot.set };
})()
