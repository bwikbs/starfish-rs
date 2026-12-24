// What `tests.rs` runs; `node test.js` prints the same lines (V8 is what they were made with).
// The module: `after(n)` calls the import `f(n)` and gives the byte at 65541 of its memory (1
// to 4 pages), `grow(n)`, `trap()`, `div(a, b)`, `pair(i64, f32)` gives them the other way
// round, `same(externref)`, `deep()` calls itself; `f` is exported again; its start is `f(7)`.
const bytes = Uint8Array.from(atob('AGFzbQEAAAABKwlgAX8Bf2ABfwF/YAF/AX9gAABgAn9/AX9gAn59An1+YAFvAW9gAABgAAACCQEDZW52AWYAAAMJCAECAwQFBgcIBQQBAQEEBzwJA21lbQIABWFmdGVyAAEEZ3JvdwACBHRyYXAAAwNkaXYABARwYWlyAAUEc2FtZQAGBGRlZXAABwFmAAAIAQgKPAgOACAAEAAaQYWABC0AAAsGACAAQAALAwAACwcAIAAgAW0LBgAgASAACwQAIAALBAAQBwsHAEEHEAAaCwA5BG5hbWUBMggBBWFmdGVyAgRncm93AwR0cmFwBANkaXYFBHBhaXIGBHNhbWUHBGRlZXAIBXN0YXJ0'), (c) => c.charCodeAt(0));
const say = (...a) => console.log(a.map((v) => (typeof v === 'bigint' ? v + 'n' : String(v))).join(' '));
const caught = (f) => { try { return f(); } catch (e) { return [e.constructor === WebAssembly.RuntimeError, e.name, e.message].join('|'); } };

const module = new WebAssembly.Module(bytes);
say(JSON.stringify(WebAssembly.Module.imports(module)), WebAssembly.Module.exports(module).map((e) => e.name + ':' + e.kind));
const calls = [];
let then = () => {};
const make = () => new WebAssembly.Instance(module, { env: { f(n) { calls.push(n); return then(n); } } }).exports;
const m = make();
say('start', calls, Object.keys(m), m.after.name, m.after.length);

// The memory is the buffer, both ways, and a script that a module calls may let it grow.
const first = m.mem.buffer;
say('buffer', first.byteLength, first === m.mem.buffer, m.mem.grow(0), first.byteLength, first === m.mem.buffer);
const second = new Uint8Array(m.mem.buffer);
then = () => { m.mem.grow(1); new Uint8Array(m.mem.buffer)[65541] = 42; };
say('grown by the import', m.after(1), second.length, m.mem.buffer.byteLength);
then = () => { m.grow(1); const seen = m.mem.buffer.byteLength; new Uint8Array(m.mem.buffer)[65541]++; return seen; };
say('called again by the import', m.after(2), m.mem.buffer.byteLength);
say('too much', m.grow(9), caught(() => m.mem.grow(9)).split('|')[1]);
for (const f of [() => structuredClone(m.mem.buffer, { transfer: [m.mem.buffer] }), () => m.mem.buffer.transfer()]) {
  say('not to be taken', typeof caught(f), m.mem.buffer.byteLength);
}

// What is thrown goes through; the instance can be used after it.
const mine = new Error('mine');
then = () => { throw mine; };
try { m.after(3); } catch (e) { say('thrown', e === mine); }
then = (n) => n + 0.9;
say('trap', caught(m.trap), caught(() => m.div(1, 0)), caught(() => m.div(-(2 ** 31), -1)), m.div(7, '2'));
say('deep', caught(m.deep));
let depth = 0;
then = () => { depth++; return m.after(1); };
say('deep both ways', caught(() => m.after(1)).split('|')[1], depth > 20);
then = (n) => n + 0.9;
say('f itself', m.f(5), m.f.name, caught(() => m.f(1n)).split('|')[1]);

const o = {};
say('values', m.pair(2n ** 64n - 1n, 1.1), caught(() => m.pair(1, 1)).split('|')[1], m.same(o) === o, m.same(null), m.same(), m.same('x'));
const table = new WebAssembly.Table({ element: 'anyfunc', initial: 1 });
say('table', table.get(0), (table.set(0, m.div), table.get(0) === m.div), caught(() => table.set(0, () => {})).split('|')[1], table.grow(2), table.length);
const other = make();
say('another instance', other.div === m.div, other.mem.buffer.byteLength);
const global = new WebAssembly.Global({ value: 'i64', mutable: true }, 5n);
global.value = -1n;
say('global', global.value, caught(() => { global.value = 1; }).split('|')[1]);
say('link', caught(() => new WebAssembly.Instance(module, { env: {} })).split('|')[1], caught(() => new WebAssembly.Module(bytes.slice(0, 50))).split('|')[1]);
say('copy', caught(() => new WebAssembly.Instance(structuredClone(module), { env: { f() {} } }).exports.div(6, 3)));
for (const x of [m.mem, table, make]) say('no copy', caught(() => structuredClone(x)).split('|')[1]);
WebAssembly.instantiate(bytes, { env: { f() {} } })
  .then(({ module, instance }) => say('promised', module instanceof WebAssembly.Module, instance.exports.div(8, 2)))
  .then(() => WebAssembly.compile(new Uint8Array(3))).catch((e) => say('promised', e instanceof WebAssembly.CompileError));
