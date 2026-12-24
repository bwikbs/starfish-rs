// E105-M2: what `inspect.rs` asks about a value. Runs once per context, when
// the host first looks at one; keeps the built-ins as they are then.
(function () {
  "use strict";
  const { getOwnPropertyDescriptor, getPrototypeOf, is } = Object;
  const { ownKeys } = Reflect;
  const tag = Object.prototype.toString;
  const { stringify } = JSON;
  const kinds = {
    Array: "array", RegExp: "regexp", Date: "date", Map: "map", Set: "set",
    WeakMap: "weakmap", WeakSet: "weakset", Promise: "promise", Error: "error",
    ArrayBuffer: "arraybuffer", DataView: "dataview", "Map Iterator": "iterator",
    "Set Iterator": "iterator", "Array Iterator": "iterator", Generator: "generator",
  };

  function node(v) {
    switch (v.nodeType) {
      case 1: {
        const id = v.id ? "#" + v.id : "";
        const cls = (v.getAttribute("class") || "").replace(/\s*(\S+)\s*/g, ".$1");
        return v.localName + id + cls;
      }
      case 9: return "#document";
      default: return v.nodeName;
    }
  }

  // [subtype or "", class name, description] of an object or a function.
  function describe(v) {
    const kind = tag.call(v).slice(8, -1);
    let name = kind;
    try {
      const made = v.constructor;
      if (typeof made === "function" && made.name) name = made.name;
    } catch {}
    if (typeof v === "function") return ["", "Function", Function.prototype.toString.call(v)];
    try {
      if (v instanceof Node) return ["node", name, node(v)];
      const sized = (n) => name + "(" + n + ")";
      if (ArrayBuffer.isView(v) && kind !== "DataView") return ["typedarray", name, sized(v.length)];
      const sub = v instanceof Error ? "error" : kinds[kind] || "";
      switch (sub) {
        case "array": return [sub, name, sized(v.length)];
        case "map": case "set": return [sub, name, sized(v.size)];
        case "regexp": case "date": return [sub, name, String(v)];
        // The message first, like V8, also when a script made its own `stack`.
        case "error": {
          const [head, stack] = [String(v), String(v.stack || "")];
          return [sub, name, (stack.startsWith(head) ? stack : head + "\n" + stack).trimEnd()];
        }
        default: return [sub, name, name];
      }
    } catch {
      return ["", name, name];
    }
  }

  // Of each property: [name, is it a symbol, its descriptor, own?].
  function properties(v, own) {
    const out = [], seen = new Set();
    for (let at = v; at !== null && at !== undefined; at = own ? null : getPrototypeOf(at)) {
      for (const key of ownKeys(at)) {
        if (seen.has(key)) continue;
        seen.add(key);
        const d = getOwnPropertyDescriptor(at, key);
        if (d) out.push([String(key), typeof key === "symbol", d, at === v]);
      }
    }
    return out;
  }

  return [describe, (v) => stringify(v), properties, (v) => is(v, -0)];
})()
