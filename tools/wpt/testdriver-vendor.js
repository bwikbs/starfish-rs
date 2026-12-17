// starfish-rs: the automation behind testdriver.js (E105-M4), served as
// /resources/testdriver-vendor.js by `starfish wpt run`. Everything comes
// down to a few steps of one mouse and one keyboard, which the host
// (crates/cli/src/wpt/testdriver.rs) runs one at a time:
//
//   __sfDriver('{"id": 1, "do": "move" | "down" | "up" | "wheel" | "keydown"
//               | "keyup" | "wait" | "resize" | "role" | "label", ...}')
//     →  __sfDriverDone(1, error, value)
//
// Outside `starfish wpt drive` there is no host: testdriver.js keeps its own
// behaviour (it waits for a person).
(function () {
  'use strict';
  if (typeof window.__sfDriver !== 'function') return;
  const send = window.__sfDriver;
  const waiting = new Map();
  let last = 0;

  function step(what, args) {
    return new Promise((resolve, reject) => {
      const id = ++last;
      waiting.set(id, (error, value) => (error ? reject(new Error(error)) : resolve(value)));
      send(JSON.stringify(Object.assign({ id, do: what }, args)));
    });
  }
  window.__sfDriverDone = (id, error, value) => {
    const done = waiting.get(id);
    waiting.delete(id);
    done(error, value);
  };

  // Where `win`'s viewport is in the window.
  function offset(win) {
    let x = 0, y = 0;
    for (; win && win.frameElement; win = win.parent) {
      const frame = win.frameElement, box = frame.getBoundingClientRect();
      x += box.left + frame.clientLeft;
      y += box.top + frame.clientTop;
    }
    return { x, y };
  }

  // The middle of what is seen of `element` (WebDriver's "in-view center point").
  function center(element) {
    const win = element.ownerDocument.defaultView;
    const box = element.getClientRects()[0] || element.getBoundingClientRect();
    const left = Math.max(0, box.left), right = Math.min(win.innerWidth, box.right);
    const top = Math.max(0, box.top), bottom = Math.min(win.innerHeight, box.bottom);
    const at = offset(win);
    return { x: at.x + (left + right) / 2, y: at.y + (top + bottom) / 2 };
  }

  const driver = window.test_driver_internal;
  driver.in_automation = true;

  driver.click = async (element) => {
    await step('move', center(element));
    await step('down', { button: 0 });
    await step('up', { button: 0 });
  };

  const MODIFIERS = '\uE008\uE009\uE00A\uE03D\uE050\uE051\uE052\uE053';
  driver.send_keys = async (element, keys) => {
    if (element.ownerDocument.activeElement !== element) {
      element.focus();
      // WebDriver types at the end.
      const end = element.value && element.value.length;
      try { if (end) element.setSelectionRange(end, end); } catch (e) { /* no text in it */ }
    }
    const held = [];
    for (const key of keys) {
      if (key === '\uE000') { // NULL: let go of the modifiers
        while (held.length) await step('keyup', { key: held.pop() });
        continue;
      }
      await step('keydown', { key });
      if (MODIFIERS.includes(key)) held.push(key);
      else await step('keyup', { key });
    }
    while (held.length) await step('keyup', { key: held.pop() });
  };

  let at = { x: 0, y: 0 };
  async function act(action, context) {
    const point = (from) => {
      if (action.origin === 'pointer') return { x: from.x + action.x, y: from.y + action.y };
      const o = action.origin instanceof Object ? center(action.origin) : offset(context || window);
      return { x: o.x + action.x, y: o.y + action.y };
    };
    switch (action.type) {
      case 'pause': return undefined;
      case 'pointerMove': at = point(at); return step('move', at);
      case 'pointerDown': return step('down', { button: action.button });
      case 'pointerUp': return step('up', { button: action.button });
      case 'scroll': {
        await step('move', point({ x: 0, y: 0 }));
        return step('wheel', { x: action.deltaX, y: action.deltaY });
      }
      case 'keyDown': return step('keydown', { key: action.value });
      case 'keyUp': return step('keyup', { key: action.value });
      default: throw new Error('no action ' + action.type);
    }
  }
  driver.action_sequence = async (sources, context) => {
    const pointers = sources.filter((s) => s.type === 'pointer');
    if (pointers.length > 1 || pointers.some((s) => s.parameters.pointerType !== 'mouse')) {
      throw new Error('there is only a mouse');
    }
    const ticks = Math.max(0, ...sources.map((s) => s.actions.length));
    for (let i = 0; i < ticks; i++) {
      const tick = sources.map((s) => s.actions[i]).filter(Boolean);
      for (const action of tick) await act(action, context);
      const ms = Math.max(0, ...tick.map((a) => a.duration || 0));
      if (ms) await step('wait', { ms });
    }
  };

  // How the host finds an element: see `element` in testdriver.rs.
  // shortcut: of the top document only, the engine's tree ends at frames.
  function path(element) {
    const out = [];
    for (let n = element; n !== document; n = n.parentNode || n.host) {
      if (!n) throw new Error('not in the document');
      out.unshift(n.parentNode ? Array.prototype.indexOf.call(n.parentNode.childNodes, n) : -1);
    }
    return out;
  }
  driver.get_computed_role = (element) => step('role', { path: path(element) });
  driver.get_computed_label = (element) => step('label', { path: path(element) });

  driver.get_window_rect = async () =>
    ({ x: 0, y: 0, width: window.outerWidth, height: window.outerHeight });
  driver.set_window_rect = async (rect) => {
    await step('resize', { width: rect.width, height: rect.height });
    return driver.get_window_rect();
  };
})();
