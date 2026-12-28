//! Bugs of Boa we ran into: what `third_party/boa_*` fixes, what an update did.

use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};

use boa_engine::builtins::promise::PromiseState;
use boa_engine::{Context, JsValue, Module, Source};

#[test]
fn nested_arrow_functions_keep_this() {
    let code = "
        class C {
          constructor() { this.x = 7; }
          two() { return (() => (() => this.x)())(); }
          later() { return [1].map(() => [1].map((n) => { return this.x; })[0])[0]; }
          four() { return (() => () => () => () => this.x)()()()(); }
          field = () => () => this.x;
          own() { return (() => (function () { return (() => (() => this)())(); }).call(5) + 0)(); }
        }
        function F() { this.x = 7; }
        F.prototype.two = function () { return (() => (() => this.x)())(); };
        const c = new C(), o = { x: 7, two() { return (() => (() => this.x)())(); } };
        [c.two(), c.later(), c.four(), c.field()(), c.own(), new F().two(), o.two()].join()";
    let out = Context::default().eval(Source::from_bytes(code)).unwrap();
    assert_eq!(out.as_string().unwrap().to_std_string_escaped(), "7,7,7,7,5,7,7");
}

/// Boa 0.21 panicked when the garbage collector ran while a script went over a
/// `Set` that had left iterators behind.
#[test]
fn abandoned_set_iterators_are_collected() {
    let code = "const s = new Set([1, 2, 3]); let n = 0;
        for (let i = 0; i < 3000; i++) { for (const x of s) { n += x; break; } for (const x of s) n += [x].length; }
        n";
    let out = Context::default().eval(Source::from_bytes(code)).unwrap();
    assert_eq!(out.as_number(), Some(12000.0));
}

/// `third_party/boa_parser`: a line break before `,` goes on with the list.
#[test]
fn lexical_declarations_go_on_after_a_line_break() {
    let code = "let a = 1\n , b = 2\n const c = 3\n , d = 4\n let e\n [a, b, c, d].join()";
    let out = Context::default().eval(Source::from_bytes(code)).unwrap();
    assert_eq!(out.as_string().unwrap().to_std_string_escaped(), "1,2,3,4");
}

/// `third_party/boa_engine`: a caught throw from a called function gives its
/// registers back (it left them on the VM stack: "maximum stack size").
#[test]
fn caught_throws_free_the_stack() {
    let code = "function f(a, b, c) { const x = [a, b, c]; throw x; }
        let n = 0;
        for (let i = 0; i < 50000; i++) { try { f(1, 2, 3); } catch (e) { n += e.length; } }
        [1].forEach(() => { for (let i = 0; i < 20000; i++) { try { [1].map(() => f()); } catch (e) { n++; } } });
        n";
    let out = Context::default().eval(Source::from_bytes(code)).unwrap();
    assert_eq!(out.as_number(), Some(170000.0));
}

/// E117-M3: a function of one script sees a `let` / `const` a later script
/// declares (one global lexical environment for all of a realm's scripts).
#[test]
fn later_scripts_lexical_declarations_are_seen() {
    let mut ctx = Context::default();
    let first = "function f() { return typeof later + ':' + later; } function g() { n++; }";
    ctx.eval(Source::from_bytes(first)).unwrap();
    let second = "const later = 5; let n = 1; g(); [f(), n, 'n' in globalThis].join()";
    let out = ctx.eval(Source::from_bytes(second)).unwrap();
    assert_eq!(out.as_string().unwrap().to_std_string_escaped(), "number:5,2,false");
}

/// `third_party/boa_engine`: `sort` takes any function, is stable, stops at the
/// first throw, and keeps `undefined` and holes at the end.
#[test]
fn sort_takes_any_comparison() {
    let code = "const all = (a) => new Set(a).size;
        const n = [...Array(300).keys()];
        for (let i = 0; i < 30; i++) n.sort(() => Math.random() - 0.5);
        const one = [...n].sort(() => 1), typed = Float64Array.from(n).sort(() => Math.random() - 0.5);
        const pairs = [...Array(200).keys()].map((i) => [(i * 7) % 5, i]);
        pairs.sort((a, b) => a[0] - b[0]);
        const stable = pairs.every((p, i) => !i || pairs[i - 1][0] < p[0]
            || pairs[i - 1][0] === p[0] && pairs[i - 1][1] < p[1]);
        let calls = 0, thrown = '';
        try { [3, 2, 1].sort(() => { calls++; throw 'x'; }); } catch (e) { thrown = e; }
        const rest = [3, , undefined, 1, 10].sort();
        let few = 0; [...Array(1000).keys()].sort((a, b) => (few++, a - b));
        let back = 0; [...Array(1000).keys()].reverse().sort((a, b) => (back++, a - b));
        // Not a proper one, but it sorts in browsers.
        const half = [3, 1, 2, 5, 4].sort((a, b) => a < b ? -1 : 0).join('');
        [all(n), all(one), all(typed), stable, calls + thrown, rest.join('/'), 4 in rest, few, back, half,
         n.sort((a, b) => a - b).every((x, i) => x === i), [].sort().length].join()";
    let out = Context::default().eval(Source::from_bytes(code)).unwrap();
    let out = out.as_string().unwrap().to_std_string_escaped();
    assert_eq!(out, "300,300,300,true,1x,1/10/3//,false,999,1998,12345,true,0");
}

/// `Symbol.for` gives all threads one symbol for a key, also when they ask for it
/// at the same moment: the registry is shared, and each realm of a page asks again.
#[test]
fn symbol_for_is_one_symbol_in_all_threads() {
    const ROUNDS: usize = 300;
    let arrived = AtomicUsize::new(0);
    let ask = || {
        let mut ctx = Context::default();
        let ask = ctx.eval(Source::from_bytes("(i) => Symbol.for('race ' + i)")).unwrap();
        let ask = ask.as_callable().unwrap();
        let one = |i: usize| {
            arrived.fetch_add(1, Ordering::SeqCst);
            while arrived.load(Ordering::SeqCst) < 4 * (i + 1) {
                std::thread::yield_now();
            }
            let symbol = ask.call(&JsValue::undefined(), &[i.into()], &mut ctx).unwrap();
            symbol.as_symbol().unwrap().hash()
        };
        (0..ROUNDS).map(one).collect::<Vec<u64>>()
    };
    let all: Vec<Vec<u64>> = std::thread::scope(|s| {
        let threads: Vec<_> = (0..4).map(|_| s.spawn(ask)).collect();
        threads.into_iter().map(|t| t.join().unwrap()).collect()
    });
    let torn = (0..ROUNDS).filter(|&i| all.iter().any(|own| own[i] != all[0][i])).count();
    assert_eq!(torn, 0);
}

/// E147-M1: `files` (name, source) as modules that import each other by name. They
/// are linked and evaluated from the names in `roots`, one after another; what each
/// root gave, then the global `log`. `None`: the root does not link.
fn modules(files: &[(String, String)], roots: &[&str]) -> (Vec<Option<PromiseState>>, String) {
    let ctx = &mut Context::default();
    ctx.eval(Source::from_bytes("var log = [];")).unwrap();
    let parse = |code: &str, ctx: &mut Context| {
        Module::parse(Source::from_bytes(code.as_bytes()), None, ctx).unwrap()
    };
    let map: HashMap<&str, Module> =
        files.iter().map(|(name, code)| (name.as_str(), parse(code, ctx))).collect();
    for m in map.values() {
        for r in m.requests() {
            let to = map[r.specifier().to_std_string_escaped().as_str()].clone();
            m.set_loaded(r, to);
        }
    }
    let mut out = Vec::new();
    for root in roots {
        let m = &map[root];
        let promise = m.link(ctx).ok().map(|()| m.evaluate(ctx).unwrap());
        out.push(promise);
    }
    ctx.run_jobs().unwrap();
    let log = ctx.eval(Source::from_bytes("log.join()")).unwrap();
    let log = log.as_string().unwrap().to_std_string_escaped();
    (out.into_iter().map(|p| p.map(|p| p.state())).collect(), log)
}

fn files(list: &[(&str, &str)]) -> Vec<(String, String)> {
    list.iter().map(|(n, c)| (n.to_string(), c.to_string())).collect()
}

/// A chain of imports is not a chain of native calls, and a linked module leaves
/// nothing on the stack of the VM.
#[test]
fn module_chains_are_as_long_as_they_like() {
    let chain = |last: &str| {
        let mut all: Vec<(String, String)> = (0..20_000)
            .map(|i| (i, format!("import {{ n as m }} from '{}'; export let n = m + 1;", i + 1)))
            .map(|(i, code)| (i.to_string(), code))
            .collect();
        all.push(("20000".into(), last.to_string()));
        all[0].1 += "log.push(n);";
        modules(&all, &["0"])
    };
    assert_eq!(chain("export let n = 0;").1, "20000");
    assert_eq!(chain("await 1; export let n = 5;").1, "20005"); // it all waits
    for last in ["export let n; throw 7;", "await 1; export let n; throw 7;"] {
        assert_eq!(chain(last).0, [Some(PromiseState::Rejected(7.into()))]);
    }
}

/// A module of a cycle that fails to link leaves the others to link again, and one
/// that is of a cycle is not taken for linked before the whole of it is.
#[test]
fn a_cycle_that_does_not_link_is_unlinked() {
    let all = files(&[
        ("a", "import 'b'; import 'c'; import { no } from 'ok'; log.push('a');"),
        ("b", "import 'a'; log.push('b');"),
        ("c", "import 'b'; log.push('c');"),
        ("ok", "log.push('ok');"),
        ("self", "import * as me from 'self'; export let x = 1; log.push('self' + me.x);"),
    ]);
    let (out, log) = modules(&all, &["a", "c", "b", "ok", "self"]);
    assert_eq!(out.iter().filter(|p| p.is_none()).count(), 3);
    assert_eq!(log, "ok,self1");
}

/// Top-level `await` in a cycle, and a module that runs already for another root.
#[test]
fn modules_wait_for_each_other() {
    let all = files(&[
        ("root", "import 'a'; import 'late'; log.push('root');"),
        ("a", "import 'b'; import 'slow'; log.push('a');"),
        ("b", "import 'a'; log.push('b');"),
        ("slow", "log.push('s1'); await 1; await 1; log.push('s2');"),
        ("late", "import 'slow'; log.push('late');"),
        ("bad", "import 'slow'; import 'worse'; log.push('bad');"),
        ("worse", "import 'slow'; log.push('worse'); throw 'no';"),
        ("over", "import 'bad'; log.push('over');"),
    ]);
    let (out, log) = modules(&all, &["root", "b", "slow", "over"]);
    assert_eq!(log, "b,s1,s2,a,late,root,worse");
    assert!(out[..3].iter().all(|p| matches!(p, Some(PromiseState::Fulfilled(_)))), "{out:?}");
    assert!(matches!(&out[3], Some(PromiseState::Rejected(_))), "{:?}", out[3]);
}

/// Any graph, with cycles, top-level `await`, throws and missing exports, and from any
/// roots, ends: no panic, each module once, no promise left pending.
#[test]
fn random_module_graphs_end() {
    let mut seed = 7u32;
    let mut random = move |n: u32| {
        seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12_345);
        (seed >> 16) % n
    };
    for round in 0..1500 {
        let count = 2 + random(7);
        let all: Vec<(String, String)> = (0..count)
            .map(|i| {
                let mut code = format!("export let v{i};");
                for j in 0..random(4) {
                    let to = random(count);
                    code += &match random(8) {
                        0 => format!("import * as n{j} from '{to}';"),
                        1 => format!("export * from '{to}';"),
                        2 if round % 3 == 0 => format!("export {{ no as no{j} }} from '{to}';"),
                        _ => format!("import '{to}';"),
                    };
                }
                if random(4) == 0 {
                    code += "await 1;";
                }
                code += &format!("log.push({i});");
                if random(12) == 0 {
                    code += "throw 1;";
                }
                (i.to_string(), code)
            })
            .collect();
        let roots: Vec<String> = (0..3).map(|_| random(count).to_string()).collect();
        let roots: Vec<&str> = roots.iter().map(String::as_str).collect();
        let (out, log) = modules(&all, &roots);
        assert!(!out.iter().flatten().any(|p| *p == PromiseState::Pending), "{all:?} {roots:?}");
        let ran: Vec<&str> = log.split(',').filter(|n| !n.is_empty()).collect();
        let once: std::collections::HashSet<&&str> = ran.iter().collect();
        assert_eq!(once.len(), ran.len(), "{all:?} {roots:?} {log}");
    }
}

/// E147-M7, `third_party/boa_parser`: what minifiers leave of modules.
#[test]
fn module_declarations_as_minifiers_write_them() {
    let ctx = &mut Context::default();
    let mut parses = |code: &str| Module::parse(Source::from_bytes(code), None, ctx).is_ok();
    let good = [
        "let a;export{a}", "let a;export{a as b}", "export{}", "let a;export{a}\n",
        "let a;export{a}/* c */", "let a;export{a} // c", "let a;export{a}\nlet b",
        "export{}from'x'", "export*from'x'", "export*as n from'x'", "import'x'", "import{}from'x'",
        "export default async () => {}", "export default async x => x", "export default async",
        "export default\nasync x => x", "export default async\nfunction f(){}",
        "export default async function(){}", "export default\nasync function f(){}",
        "export default async function*(){}",
        "import{as}from'x'", "import{as as x}from'x'", "import{as as as}from'x'",
        "import async from'x'", "import{x as async}from'x'", "let async;async",
        "let as;export{as}", "let as;export{as as as}", "let as;export{as as x}",
    ];
    for code in good {
        assert!(parses(code), "{code}");
    }
    for code in ["let a;export{a}let b", "export{a", "import{as as}from'x'", "export default"] {
        assert!(!parses(code), "{code}");
    }
}

/// E147-M7: each module of a long chain of re-exports is gone into once.
#[test]
fn chains_of_re_exports_are_not_gone_through_again() {
    for link in ["export { v } from '@';", "export * from '@';"] {
        let mut all: Vec<(String, String)> =
            (0..10_000).map(|i| (i.to_string(), link.replace('@', &(i + 1).to_string()))).collect();
        all.push(("10000".into(), "export let v = 7;".into()));
        all.push(("root".into(), "import { v } from '0'; log.push(v);".into()));
        assert_eq!(modules(&all, &["root"]).1, "7", "{link}");
    }
}

/// Evaluates `code` in a context of its own, as text.
fn eval(code: &str) -> String {
    let mut ctx = Context::default();
    let out = ctx.eval(Source::from_bytes(code)).unwrap();
    out.to_string(&mut ctx).unwrap().to_std_string_escaped()
}

/// E150: `code` defines `run(n)`. The time of ten times as much work, at most 50
/// times as long (it is 100 times when each step goes over all that is there). The
/// smaller one is some milliseconds: a slow machine does not matter.
fn assert_not_quadratic(what: &str, n: u32, code: &str) {
    let mut ctx = Context::default();
    ctx.eval(Source::from_bytes(code)).unwrap();
    let mut time = |n: u32| {
        let start = std::time::Instant::now();
        ctx.eval(Source::from_bytes(&format!("run({n})"))).unwrap();
        start.elapsed().as_secs_f64()
    };
    let small = time(n).min(time(n)).min(time(n)).max(0.002);
    let large = time(n * 10);
    assert!(large < small * 50.0, "{what}: {small} s for {n}, {large} s for ten times that");
}

/// E150-M1, `third_party/boa_string`: `s += x` writes behind `s`, and no string that
/// shares the room sees what another one put there.
#[test]
fn appended_strings_do_not_change_each_other() {
    let code = "
        const base = 'x'.repeat(300) + 'y';
        let a = base + '1', b = base + '2', c = a + '3', d = a + '4', e = a + '한';
        const all = [a, b, c, d, e, a + a, a].map((s) => s.length + s.slice(300));
        let s = '', t = '', half;
        for (let i = 0; i < 2000; i++) { s += 'ab'; t = `${t}ab`; if (i == 999) half = s; }
        for (let i = 0; i < 5; i++) { half += 'é'; t = t.concat('한', i); }
        let left = 'abc'.repeat(200000);
        while (left.length > 3) left = left.slice(3);
        [...all, s === 'ab'.repeat(2000), half === 'ab'.repeat(1000) + 'ééééé',
         t.slice(-10), left].join()";
    let y = |s: &str| format!("302y{s},302y{s2},303y{s}3,303y{s}4,303y{s}한", s2 = 2);
    let twice = format!("604y1{}y1", "x".repeat(300));
    let want = format!("{},{twice},302y1,true,true,한0한1한2한3한4,abc", y("1"));
    assert_eq!(eval(code), want);
}

/// E150-M1: text in either encoding is found from any index on.
#[test]
fn index_of_finds_text_in_both_encodings() {
    let code = "
        const s = 'aab,aaab,é,aab', k = '한' + s, u = k.slice(1);
        [s.indexOf('aab', 1), s.indexOf('aaab'), s.indexOf('é'), u.indexOf('aab', 1),
         k.indexOf('é'), s.indexOf('한'), s.indexOf('', 99), s.indexOf('b', 99), s.indexOf('aabb'),
         s.lastIndexOf('aab'), s.split('aab').length, u.split(',').length,
         s.replaceAll('a', '$&$&').length, s.indexOf(u)].join()";
    assert_eq!(eval(code), "5,4,9,5,10,-1,14,-1,-1,11,4,4,21,0");
}

/// E150-M1, M2: loops over a long text.
#[test]
fn loops_over_strings_are_not_quadratic() {
    let text = "const text = (n) => 'abc,de '.repeat(n);";
    for (what, n, run) in [
        ("+=", 20_000, "let s = ''; for (let i = 0; i < n; i++) s += 'ab<c>';"),
        ("indexOf", 10_000, "const s = text(n); let p = 0; while ((p = s.indexOf(',', p) + 1));"),
        ("split", 10_000, "text(n).split(','); text(n).replaceAll(',', ';;');"),
        ("exec", 3_000, r"const s = text(n), re = /\w+/g; while (re.exec(s));"),
        ("replace", 3_000, "text(n).replace(/,/g, ';');"),
        ("sticky", 3_000, r"const s = text(n), re = /\d+|\w+|,|\s/y; while (re.exec(s));"),
        ("split by a pattern", 2_000, "text(n).split(/[, ]/);"),
    ] {
        assert_not_quadratic(what, n, &format!("{text} function run(n) {{ {run} }}"));
    }
}

/// E150-M2, `third_party/boa_engine`: a sticky pattern has a matcher of its own, and
/// literals share theirs, not their state.
#[test]
fn regexes_match_as_before() {
    let code = r"
        const y = /(a)|(?<n>b)/y, out = [];
        for (const s of ['ab', 'cab', 'bab']) {
          y.lastIndex = 0; const m = y.exec(s);
          out.push(m && m.length, m?.groups?.n, y.lastIndex);
        }
        y.lastIndex = 1; out.push(y.test('cab'), y.test('cab'), y.test('cab'), y.lastIndex);
        out.push(/(a)\1/y.test('aa'), /$/y.test(''), /a/y.exec('ba'));
        out.push('a1b2'.split(/(\d)/y).join('|'), 'aab'.replace(/a/gy, '-'));
        const lit = () => /x/g, p = lit(), q = lit(); p.test('xx');
        out.push(p.lastIndex, q.lastIndex, p === q, /é+/.exec('caféé')[0]);
        out.push(/(b)(?<z>c)?/d.exec('abc').indices.groups.z.join('-'));
        out.push('x' + 'ab'.replace(/b/, '한$&'), 'indices' in /a/.exec('a'));
        out.join()";
    let want = "3,,1,,,0,3,b,1,true,true,false,0,true,true,,a|1|b|2|,--b,1,0,false,éé,2-3,xa한b,false";
    assert_eq!(eval(code), want);
}

/// E150-M3: arrays, maps, sets and objects that are taken apart from the front or in
/// the middle.
#[test]
fn removing_one_by_one_is_not_quadratic() {
    for (what, n, run) in [
        ("splice", 2_000, "const a = Array(n).fill(1); while (a.length > 2) a.splice(1, 1);"),
        ("unshift", 2_000, "const a = []; for (let i = 0; i < n; i++) a.unshift(i);"),
        ("Map", 5_000, "const m = new Map(Array(n).fill().map((_, i) => [i, i]));
            for (let i = 0; i < n; i++) m.delete(i);"),
        ("Set, oldest first", 5_000, "const s = new Set(Array(n).keys());
            while (s.size) s.delete(s.values().next().value);"),
        ("delete", 2_000, "const o = {}; for (let i = 0; i < n; i++) o['k' + i] = i;
            for (let i = 0; i < n; i++) delete o['k' + i];"),
    ] {
        assert_not_quadratic(what, n, &format!("function run(n) {{ {run} }}"));
    }
}

/// E150-M3: iterators over what changes meanwhile, and after a `clear`.
#[test]
fn collections_that_change_while_iterated() {
    let code = "
        const m = new Map(), s = new Set(), seen = [];
        for (let i = 0; i < 100; i++) { m.set(i, i); s.add(i); }
        const it = m.keys(); it.next();
        for (const k of m.keys()) {
          if (k % 3) m.delete(k);
          if (k == 50) m.set('new', 1);
          if (k % 10 == 0) seen.push(k);
        }
        for (const v of s) {
          s.delete(v); s.delete(v + 1);
          if (v == 90) s.add('last');
          if (v > 88) seen.push(v);
        }
        seen.push(it.next().value, m.size, s.size, [...m.keys()].slice(-2).join('-'));
        m.set('a', 1); it.next(); m.clear(); m.set('b', 2);
        seen.push(it.next().value, [...m.keys()].join());
        const d = new Set([1, 2, 3, 4]).difference(new Set([1, 2, 3])); seen.push([...d].join('-'));
        seen.join()";
    assert_eq!(eval(code), "0,10,20,30,40,50,60,70,80,90,90,92,94,96,98,3,35,0,99-new,b,b,4");
}

/// E150-M3: `splice` and `unshift` in one move, where that is allowed.
#[test]
fn splice_and_unshift_of_any_array() {
    let code = "
        const out = [];
        const show = (a) => out.push(a.length + ':' + Object.keys(a).map((k) => k + a[k]));
        const a = [1, 2, 3]; a.unshift(1.5, 'x'); show(a); show(a.splice(1, 3, 9)); show(a);
        a.splice(-1, 0, 7, 8, 9); show(a);
        const hole = [1, , 3]; hole.unshift(0); show(hole); hole.splice(0, 1); show(hole);
        const f = Object.preventExtensions([1, 2]);
        try { f.unshift(0); } catch (e) { out.push(e.name); } show(f);
        class B extends Array {} const b = B.from([1, 2, 3]);
        out.push(b.splice(0, 1) instanceof B); show(b);
        out.join()";
    let want = "5:01.5,1x,21,32,43,3:0x,11,22,3:01.5,19,23,6:01.5,19,27,38,49,53,\
                4:00,11,33,3:01,23,TypeError,2:01,12,true,2:02,13";
    assert_eq!(eval(code), want);
}

/// E150-M7: found by comparing random programs with another engine. A `delete` gave
/// other properties back the attributes they were made with; the second
/// `a.length = 0` in one place took nothing away; an inline cache wrote to a property
/// that became read-only.
#[test]
fn property_attributes_and_array_length_hold() {
    let code = "
        const o = { a: 1, b: 2, c: 3 }, out = [];
        Object.defineProperty(o, 'a', { enumerable: false }); delete o.b; out.push(Object.keys(o));
        Object.defineProperty(o, 'c', { get() { return 4; } }); out.push(Object.keys(o), o.c);
        for (let i = 0; i < 3; i++) { const a = [1, 2, 3]; a.length = 1; out.push(2 in a); }
        const m = {}, set = (v) => { m.x = v; }; for (let i = 0; i < 1100; i++) m['k' + i] = i;
        set(1); set(2); Object.defineProperty(m, 'x', { writable: false }); set(3); out.push(m.x);
        out.join()";
    assert_eq!(eval(code), "c,c,4,false,false,false,2");
}

/// E150-M7: the same: a variable that the right side of an operator assigns, `x++` of a
/// text, and `r = a ||= b` with an `a` that a closure uses.
#[test]
fn variables_assigned_within_an_expression() {
    let code = "(function () {
        let last = 10, now = 30; const d = now - (now = last), out = [d];
        let i = 1; out.push(i + i++, i < (i = 0), i + (i += 5) * 2);
        let t = '5'; out.push(typeof t++, t);
        var a = { v: 1 }, r = 5, k = [() => a, () => r]; r = a ||= {}; out.push(r === a);
        return out.join(); })()";
    assert_eq!(eval(code), "20,2,false,10,number,6,true");
}

/// E150-M4, `third_party/boa_ast`: each name of a bundle was looked for among all.
#[test]
fn many_functions_in_one_scope_are_compiled_fast() {
    let code = "function run(n) {
        const one = (_, i) => `function f${i}(a) { return f${i >> 1}(a) + f0(a) }`;
        return new Function(Array(n).fill().map(one).join(';')); }";
    assert_not_quadratic("scopes", 1_000, code);
    let code = "(function () { let a = 1; { let a0=0,a1=1,a2=2,a3=3,a4=4,a5=5,a6=6,a7=7,a8=8,a9=9,
          b0=0,b1=1,b2=2,b3=3,b4=4,b5=5,b6=6,a=2;
        const f = () => a + b6 + a0; a += 1; return [a, f(), typeof c0].join(); } })()";
    assert_eq!(eval(code), "3,9,undefined");
}

/// E150-M7: a collection while a `Set` is borrowed, with an iterator over it that nobody
/// holds, was a panic.
#[test]
fn iterators_left_behind_are_collected_at_any_time() {
    let code = "let n = 0; const s = new Set([1, 2, 3]), m = new Map([[1, 2]]);
        for (let i = 0; i < 60000; i++) {
          s.values().next(); m.keys().next(); n += (i % 2 ? s : m).size;
        }
        n";
    assert_eq!(eval(code), "120000");
}

/// E150-M8: `clear` while an iterator nobody finished still counts.
#[test]
fn clearing_with_an_iterator_left_behind_is_not_quadratic() {
    for (what, run) in [
        ("Map", "const m = new Map(); for (let r = 0; r < n; r++) {
            for (let i = 0; i < 20; i++) m.set(i, r); for (const [k] of m) break; m.clear(); }"),
        ("Set", "const s = new Set(); for (let r = 0; r < n; r++) {
            for (let i = 0; i < 20; i++) s.add(i); s.values().next(); s.clear(); }"),
        ("forEach", "const m = new Map(); for (let r = 0; r < n; r++) {
            m.set(1, r); m.keys().next(); m.clear(); m.forEach(() => 0); }"),
    ] {
        assert_not_quadratic(what, 500, &format!("function run(n) {{ {run} }}"));
    }
}

/// E150-M8: an inline cache keeps where a method is on the prototype: that may move, go,
/// be hidden by an own property, or be replaced by the getter that was called. It gave
/// another method, or ended the process.
#[test]
fn inline_caches_follow_the_prototype() {
    let code = "
        const out = [], b = (o) => o.b, last = (o) => o.z, set = (o, v) => { o.s = v; };
        const make = (n) => { const p = { a: 1, b: 2, c: 3, z: 4 };
          for (let i = 0; i < n; i++) p['p' + i] = i; return p; };
        for (const n of [0, 30, 1200]) {
          const p = make(n), o = Object.create(p); b(o); out.push(b(o)); last(o); last(o);
          delete p.a; out.push(b(o), last(o)); delete p.z; out.push(last(o));
          p.z = 5; out.push(last(o));
          delete p.b; p.b = 6; out.push(b(o)); Object.defineProperty(p, 'b', { get: () => 7 });
          out.push(b(o)); Object.defineProperty(o, 'b', { value: 8 }); out.push(b(o), '');
          const big = Object.setPrototypeOf({ ...make(n) }, p); delete big.z;
          last(big); out.push(last(big)); big.z = 9; out.push(last(big), '');
        }
        const lazy = { get b() {
          Object.defineProperty(this, 'b', { value: 'once' }); return 'made'; } };
        const l = Object.create(lazy); out.push(b(l), b(l), b(l));
        const p = { q: 1, set s(v) { out.push('set' + v); } }, o = Object.create(p);
        set(o, 1); set(o, 2); delete p.q; set(o, 3); delete p.s; set(o, 4); out.push(o.s);
        class A {} class B extends A {} Object.setPrototypeOf(B, null);
        try { new B(); } catch (e) { out.push(e.name); }
        out.join()";
    let one = "2,2,4,,5,6,7,8,,5,9,,";
    let want = format!("{one}{one}{one}made,once,once,set1,set2,set3,4,TypeError");
    assert_eq!(eval(code), want);
}

/// E150-M8: a `let` assigned before it is there; parameters of a function in a `case` are
/// no `var`s; the flag `v` steps over whole characters.
#[test]
fn syntax_and_patterns_bundles_meet() {
    let code = "const out = [];
        for (let i = 0; i < 2; i++) {
          try { let a = (a = 1); out.push(a); } catch (e) { out.push(e.name); }
        }
        for (const x of [1]) { let a = 2; switch (x) { case [1].some((a) => a) && 1: out.push(a); } }
        out.push('a😀b'.split(/(?:)/v).join('-'), 'a😀'.replace(/(?:)/gv, '-')); out.join()";
    assert_eq!(eval(code), "ReferenceError,ReferenceError,2,a-😀-b,-a-😀-");
}

/// E150-M8: a function in a block of strict code is that block's alone, also where the
/// function or the class around it is strict: it hid the variable outside.
#[test]
fn block_functions_of_strict_code_are_not_hoisted() {
    let code = "(function () { let b = 2; const out = [];
        class K { m() { b = 1; if (0) { function b() {} } return b; }
          n() { return (() => { b = 3; { function b() {} } return b; })(); }
          static s = (function () { b = 4; { function b() {} } return b; })(); }
        out.push(K.s, new K().m(), new K().n());
        out.push((function () { 'use strict';
          return (() => { b = 5; { function b() {} } return b; })(); })());
        out.push(b, (function () { b = 7; { function b() {} } return typeof b; })(), b);
        return out.join(); })()";
    assert_eq!(eval(code), "4,1,3,5,5,function,5");
}

/// E153-M1: a proxy that is its own prototype ended the process.
#[test]
fn proxies_in_a_circle_are_an_error() {
    let code = "const out = [], p = new Proxy({}, {}); Object.setPrototypeOf(p, p);
        for (const f of [() => p.a, () => 'a' in p, () => { p.a = 1; }]) {
          try { f(); out.push('no'); } catch (e) { out.push(e.name); }
        }
        let q = { a: 1 }; for (let i = 0; i < 100; i++) q = new Proxy(q, {}); out.push(q.a);
        for (const k in new Proxy(Object.create({ up: 1 }), {})) out.push(k);
        try { for (const k in p) out.push(k); } catch (e) { out.push(e.name); }
        out.join()";
    assert_eq!(eval(code), "RangeError,RangeError,RangeError,1,up,RangeError");
}

/// E153-M5: as deep as browsers go, also through built-in functions, and with many
/// arguments; it was 512 calls and 10,240 values.
#[test]
fn calls_go_deep() {
    let code = "const down = (n) => n && 1 + down(n - 1), some = (n) => n && [0].map(() => some(n - 1))[0] + 1;
        const many = Array.from({ length: 100000 }, (_, i) => i);
        [down(9000), some(1500), Math.max(...many), Math.max.apply(null, many)].join()";
    let big = std::thread::Builder::new().stack_size(64 << 20);
    let got = big.spawn(move || eval(code)).unwrap().join().unwrap();
    assert_eq!(got, "9000,1500,99999,99999");
}

/// E150-M9: what a page nests or calls without end is an error it can catch.
#[test]
fn depth_is_an_error_a_script_can_catch() {
    let code = r"
        const N = 50000, rp = (s) => s.repeat(N), out = [];
        const name = (f) => { try { f(); return 'ok'; } catch (e) { return e.name; } };
        for (const code of [rp('(') + '1' + rp(')'), rp('[') + rp(']'), rp('{') + rp('}'),
          rp('a=>') + '1', rp('if(0);else ') + '1', 'var ' + rp('[') + 'a' + rp(']') + '=[]'])
          out.push(name(() => (0, eval)(code)));
        const wrap = (o, f, n = N) => { for (let i = 0; i < n; i++) o = f(o); return o; };
        out.push(name(() => wrap({}, (o) => new Proxy(o, {})).x));
        out.push(name(() => 'x' in wrap({}, (o) => Object.create(o), 5 * N)));
        const f = () => f(), g = () => [1].map(g), h = { get a() { return h.a; } };
        out.push(name(f), name(g), name(() => h.a));
        out.join()";
    let (syntax, range) = ("SyntaxError,", "RangeError,");
    let want = format!("{}{}", syntax.repeat(6), range.repeat(5));
    // What is too deep depends on the stack, and the libc may give one four times as large
    // that another thread had.
    let small = std::thread::Builder::new().stack_size(2 << 20);
    let got = small.spawn(move || eval(code)).unwrap().join().unwrap();
    assert_eq!(got + ",", want);
}

/// E150-M9: what a call that did not begin had pushed stayed on the stack of the VM.
#[test]
fn a_throw_among_arguments_leaves_nothing_behind() {
    let code = "let n = 0; const f = () => {}, g = () => { throw 1; }; let a;
        for (let i = 0; i < 60000; i++) {
          try { f(1, g()); } catch { n++; }
          try { new Map(1, g()); } catch { n++; }
          try { [a = g()] = []; } catch { n++; }
        }
        n";
    assert_eq!(eval(&format!("String((() => {{ {code}; return n }})())")), "180000");
}

/// E150-M9: `using` is a name where no declaration starts (RxJS has a function of it).
#[test]
fn using_is_a_name() {
    let code = "function using(a) { return a + 1; } const o = { using: 2 };
        const out = [using(1), (({ using }) => using)(o)];
        (() => { let using = 3; using
          out.push(using); for (using of [4]) out.push(using); })();
        out.join()";
    assert_eq!(eval(code), "2,2,3,4");
}

/// E150-M9: names in a `switch`, a class or beside default values of parameters; `const`.
#[test]
fn names_are_those_of_their_scope() {
    let code = "const out = [], name = (f) => { try { return f(); } catch (e) { return e.name; } };
        out.push((() => { let a = 1; return (class { static x = eval('a'); }).x; })());
        for (const k of [0, 1]) switch (k) {
          case 0: const a = 5; out.push(a); break;
          default: out.push(name(() => a)); try { a; } catch (e) { out.push(e.name); }
        }
        out.push(name(() => { b = 1; const b = 2; }), name(() => { const b = 2; b = 1; }));
        out.push((function (a, b = () => a) { var a; const x = a; a = 9; return x + '' + a + b(); })(1));
        out.join()";
    let want = "1,5,ReferenceError,ReferenceError,ReferenceError,TypeError,191";
    assert_eq!(eval(code), want);
}

/// E150-M9: the source of a pattern, whole characters in `split`, sets that change.
#[test]
fn patterns_and_sets_as_specified() {
    let code = r"
        const out = [/a\/b/.source, new RegExp('/').source, String(new RegExp('a/b')), /[/]/.source];
        out.push(new RegExp(/a\/b/.source).test('a/b'), '😀x😀'.split(/x|/u).join('-'));
        for (const answer of [true, false]) {
          const s = new Set([1, 2, 3]), keys = () => [].values();
          const like = { size: 9, keys, has() { s.clear(); return answer; } };
          out.push([...s.intersection(like)].join('+'), s.isDisjointFrom(like));
        }
        out.join(' ')";
    let got = eval(code);
    assert_eq!(got, r"a\/b \/ /a\/b/ [/] true 😀-😀 1 true  true");
}

/// E154-M4
#[test]
fn errors_have_what_browsers_give_them() {
    let code = r"
        const o = {}, d = (Error.captureStackTrace(o), Object.getOwnPropertyDescriptor(o, 'stack'));
        let thrown; try { Error.captureStackTrace(1) } catch (e) { thrown = e.name }
        [typeof o.stack, d.enumerable, d.writable, thrown, Error.isError(new TypeError),
         Error.isError({ __proto__: Error.prototype })].join(' ')";
    assert_eq!(eval(code), "string false true TypeError true false");
}

/// E168: the form of V8, which sites and tools read.
#[test]
fn stacks_and_messages_are_those_of_v8() {
    let code = r"
        const at = (f) => { try { f() } catch (e) { return e } };
        class K { m() { throw new RangeError('no\nway') } }
        const out = [at(() => [1].map(function each() { new K().m() })).stack];
        Error.stackTraceLimit = 1; out.push(at(() => null.x).stack);
        Error.stackTraceLimit = 0; out.push(at(() => { throw new Error }).stack);
        Error.stackTraceLimit = 'x'; out.push(new Error('x').stack); Error.stackTraceLimit = 10;
        const o = { name: 'N', message: 'm' }; (function lib() { Error.captureStackTrace(o, lib) })(); out.push(o.stack);
        let u; const c = {};
        for (const f of [() => u.a, () => { c.b.d = 1 }, () => u[Symbol('s')], () => c.d(), () => c
          .e (), () => new c.F(), () => c.g?.h.i(), () => c.f()(), () => [1].map(c.x), () => zz, () => { y; let y },
          () => { const k = 1; k = 2 }, () => { '\u{1F600}'; '😀'; c.z() }]) out.push(at(f)?.message);
        out.join('|')";
    let want = "RangeError: no\nway\n    at m (<anonymous>:3:31)\n    at each (<anonymous>:4:66)\n    at map (<anonymous>)\n    \
        at <anonymous>:4:38\n    at at (<anonymous>:2:36)\n    at <anonymous>:4:24";
    let got = eval(code);
    let (stack, rest) = got.split_once('|').unwrap();
    assert_eq!(stack, want);
    let rest: Vec<_> = rest.split('|').collect();
    assert_eq!(
        rest,
        [
            "TypeError: Cannot read properties of null (reading 'x')\n    at <anonymous>:5:59",
            "Error",
            "",
            "N: m\n    at <anonymous>:8:100",
            "Cannot read properties of undefined (reading 'a')",
            "Cannot set properties of undefined (setting 'd')",
            "Cannot read properties of undefined (reading 'Symbol(s)')",
            "c.d is not a function",
            "(intermediate value).e is not a function",
            "c.F is not a constructor",
            "",
            "c.f is not a function",
            "Array.prototype.map: Callbackfn is not callable",
            "zz is not defined",
            "Cannot access 'y' before initialization",
            "Assignment to constant variable.",
            "c.z is not a function",
        ]
    );
}

/// E169: the realms of a thread share what is compiled, and nothing else.
#[test]
fn shared_scripts_are_as_if_compiled_for_each_realm() {
    const CODE: &str = "(o => ((typeof hidden) + [1, 2].map(x => x + o.a).join() + (o.n = (o.n || 0) + 1)))";
    let mut functions = Vec::new();
    for i in 0..6 {
        let mut ctx = Context::default();
        // Not the host's turn: a `let` of the page is seen, and is not kept for the others.
        ctx.set_host_sources(i == 0);
        if i > 0 {
            ctx.eval(Source::from_bytes("let hidden = 1")).unwrap();
        }
        let late = ctx.eval_shared(CODE).unwrap();
        ctx.set_host_sources(true);
        let realm = ctx.create_realm().unwrap();
        ctx.enter_realm(realm);
        let f = ctx.eval_shared(CODE).unwrap();
        for (f, want) in [(&f, "undefined"), (&late, if i > 0 { "number" } else { "undefined" })] {
            let o = ctx.eval(Source::from_bytes(format!("({{ {}a: {i} }})", "b: 1, ".repeat(i % 2)).as_str())).unwrap();
            let got = f.as_callable().unwrap().call(&JsValue::undefined(), &[o], &mut ctx).unwrap();
            assert_eq!(got.to_string(&mut ctx).unwrap().to_std_string_lossy(), format!("{want}{},{}1", 1 + i, 2 + i));
        }
        functions.push((f, ctx));
    }
}

/// E170-M3: dates as servers and people write them. The times are Chrome's.
#[test]
fn dates_are_read_as_v8_reads_them() {
    let code = "[
        ['2015-01-02T03:04:05.123456Z', 1420167845123], ['2015-01-02 03:04:05.5+02:00', 1420160645500],
        ['2015-01-02T03:04:05+0000', 1420167845000], ['2015-01-02Z', 1420156800000],
        ['Fri, 02 Jan 2015 03:04:05 GMT', 1420167845000], ['2 January 2015 10:20 GMT+0100', 1420190400000],
        ['Fri Jan 02 2015 03:04:05 GMT+0900 (Korean (Standard) Time)', 1420135445000],
        ['1/2/2015 5:06\u{202f}PM UTC', 1420218360000], ['Jan 2, 2015 24:00 z', 1420243200000],
        ['2/3/49 utc', new Date(Date.UTC(2049, 1, 3)).getTime()], ['2/3/50 est', Date.UTC(1950, 1, 3, 5)],
        ['2015', 1420070400000], ['-000001-01-01T00:00:00Z', -62198755200000],
        ['Jan 2, 2015', new Date(2015, 0, 2).getTime()], ['2015/1/2', new Date(2015, 0, 2).getTime()],
        ['2015-01-02T03:04', new Date(2015, 0, 2, 3, 4).getTime()], ['2015-1-2', new Date(2015, 0, 2).getTime()],
        ['x', NaN], ['', NaN], ['12:00', NaN], ['2015-13-01', NaN], ['2015-01-02T25:00Z', NaN], ['Jan 32 2015', NaN],
        ['2015-01-02T03:04:05,123Z', NaN], ['20150102 x', NaN], ['1/2/2015 13:00 PM', NaN], ['-000000', NaN],
      ].filter(([s, want]) => !Object.is(Date.parse(s), want)).map(([s]) => s + ' = ' + Date.parse(s)).join('; ')";
    assert_eq!(eval(code), "");
}

/// E157-M1
#[test]
fn a_property_that_is_a_pattern_is_not_in_the_rest() {
    let code = r"
        const o = () => ({ a: { x: 1 }, b: [2], c: 3, d: { y: 4 }, e: 5 }), k = 'a', all = [];
        { const { a: { x }, b: [q], ...r } = o(); all.push(x + q, r) }
        { const { [k]: { x } = {}, ...r } = o(); all.push(x, r) }
        { let r, v = {}; ({ a: { x: v.x }, d: {}, ...r } = o()); all.push(v, r) }
        all.push((({ d: { y, ...s }, ...r }) => [s, r])(o()));
        JSON.stringify(all)";
    let want = r#"[3,{"c":3,"d":{"y":4},"e":5},1,{"b":[2],"c":3,"d":{"y":4},"e":5},{"x":1},{"b":[2],"c":3,"e":5},[{},{"a":{"x":1},"b":[2],"c":3,"e":5}]]"#;
    assert_eq!(eval(code), want);
}

/// E145-M10: a realm nobody has any more is freed.
#[test]
fn realms_are_collected() {
    static GONE: AtomicUsize = AtomicUsize::new(0);
    #[derive(boa_engine::Trace, boa_engine::JsData)]
    struct Mark;
    impl boa_engine::Finalize for Mark {
        fn finalize(&self) {
            GONE.fetch_add(1, Ordering::Relaxed);
        }
    }
    let mut ctx = Context::default();
    for _ in 0..5 {
        ctx.create_realm().unwrap().host_defined_mut().insert(Mark);
    }
    boa_gc::force_collect();
    assert_eq!(GONE.load(Ordering::Relaxed), 5);
}

/// E173-M2: a set that adds a property remembers the prototypes that had nothing to say.
#[test]
fn a_set_that_adds_a_property_looks_at_the_prototypes() {
    let code = r"
        const out = [], put = (o, v) => { 'use strict'; try { o.k = v; return 'k' in o ? o.k : 'none' } catch (e) { return e.name } };
        const own = (o) => Object.hasOwn(o, 'k'), warm = (f) => { for (let i = 0; i < 9; i++) put(f(), i); };
        class A {} class B extends A {}
        const b = () => new B();
        warm(b); out.push(put(b(), 1));
        let seen; Object.defineProperty(A.prototype, 'k', { set(v) { seen = v }, configurable: true });
        out.push(put(b(), 2), seen, own(b())); delete A.prototype.k;
        warm(b); Object.defineProperty(Object.prototype, 'k', { value: 0, configurable: true });
        out.push(put(b(), 3)); delete Object.prototype.k;
        warm(b); Object.setPrototypeOf(B.prototype, { set k(v) { seen = -v } });
        out.push(put(b(), 4), seen); Object.setPrototypeOf(B.prototype, A.prototype);
        warm(b); out.push(put(Object.freeze(b()), 5), put(Object.preventExtensions(b()), 6));
        warm(() => ({})); out.push(put({}, 7), put(new Proxy({}, { set: (t, k, v) => { t[k] = v * 2; return true } }), 8));
        out.push(put(Object.create({ get k() { return 'got' } }), 9), put(5, 1), Object.keys(Object.assign(b(), { k: 1 })).join());
        warm(() => Object.create(null)); out.push(put(Object.create(null), 10));
        const d = Object.create(new Proxy({}, { set: () => true })); out.push(put(d, 1), own(d));
        const same = { a: 1, a: 2, get b() { return 1 }, b: 3, 0: 'x', c: 4 }; out.push(JSON.stringify(same));
        out.join()";
    let want = "1,,2,false,TypeError,,-4,TypeError,TypeError,7,16,TypeError,TypeError,k,10,none,false,{\"0\":\"x\",\"a\":2,\"b\":3,\"c\":4}";
    assert_eq!(eval(code), want);
}

/// E173-M1: the environments of `with`, `eval` and closures in one chain.
#[test]
fn environments_are_a_chain() {
    let code = r"
        const out = [];
        (function (o) {
          let a = 1;
          with (o) { let c = 3; with ({ d: 4 }) { out.push([1].map((e) => a + b + c + d + e)[0]); b = 20; } }
          eval('var v = 5; var w = 6'); out.push(v, delete v, typeof v, w, delete a, o.b);
          eval('var v = 7'); out.push((() => { eval('var u = v + w'); return [u, delete u, typeof u].join(':') })());
          const fs = []; for (let i = 0; i < 3; i++) fs.push(() => i++);
          fs[1](); out.push(fs.map((f) => f()).join(':'));
        })({ b: 2 });
        out.join()";
    assert_eq!(eval(code), "11,5,true,undefined,6,false,20,13:true:undefined,0:2:2");
}

/// E174-M1: `Atomics` looks at the buffer again after the arguments ran; it panicked.
#[test]
fn atomics_on_a_buffer_that_shrinks() {
    let code = r"
        const out = [];
        for (const [f, ...rest] of [['load'], ['store', 1], ['add', 1], ['compareExchange', 1, 2]]) {
          const rab = new ArrayBuffer(16, { maxByteLength: 16 });
          const go = (from, bytes) => {
            rab.resize(16); const view = new Int32Array(rab, ...from);
            try { Atomics[f](view, { valueOf() { rab.resize(bytes); return 1; } }, ...rest); return 'ok'; } catch (e) { return e.name; }
          };
          out.push([go([], 7), go([8, 2], 15), go([], 8)].join(':'));
        }
        out.join()";
    let one = "RangeError:TypeError:ok";
    assert_eq!(eval(code), [one; 4].join(","));
}

/// E174-M2: `continue` with the outer one of two labels of a loop began the loop anew, for ever.
#[test]
fn continue_with_any_label_of_a_loop() {
    let code = r"
        const out = []; let n = 0, closed = 0;
        a: b: for (var i = 0; i < 3; i++) { c: for (;;) { n++; if (i == 0) continue a; if (i == 1) continue b; break a; } }
        out.push(n, i); n = 0;
        const endless = { [Symbol.iterator]: () => ({ next: () => ({ done: false }), return() { closed++; return {}; } }) };
        a: b: for (let i = 0; i < 3; i++) { const f = () => i; for (const _ of endless) { try { n++; continue a; } finally { n += 10; } } }
        out.push(n, closed); n = 0;
        a: b: do { if (++n < 5) continue a; } while (n < 5);
        a: b: while (n < 9) { n++; continue a; }
        a: b: for (const _ in { p: 1, q: 2 }) { n++; continue a; }
        a: b: for (const _ of [1, 2]) { n++; continue a; }
        out.push(n);
        out.join()";
    assert_eq!(eval(code), "3,2,33,3,13");
}

/// E174-M3: the names of `using` in a function or an `eval` had no place, which panicked.
/// They are constants. (Nothing is disposed of yet.)
#[test]
fn using_declares_its_names() {
    let code = r"
        const name = (f) => { try { return f(); } catch (e) { return e.name; } };
        [name(() => { using x = null; return x; }), name(() => { using x = null; x = 1; }),
         name(() => { const f = () => x; f(); using x = null; }), name(() => eval('{ using y = null; y }')),
         name(() => { { using z = null; return (() => z)(); } })].join()";
    assert_eq!(eval(code), ",TypeError,ReferenceError,,");
}

/// E174-M4: `next` of an array iterator from the getter of the `length` it reads.
#[test]
fn an_array_iterator_that_is_called_while_it_runs() {
    let code = r"
        let it, nested; const list = { get length() { nested ??= (nested = 0, it.next().value); return 2; } };
        it = Array.prototype.keys.call(list);
        [it.next().value, nested, it.next().value, it.next().done].join()";
    assert_eq!(eval(code), "0,0,1,true");
}

/// E174-M5: a variable that `eval` adds is there in that call of the function only.
#[test]
fn variables_of_eval_belong_to_one_call() {
    let code = r"
        var b = 1; const out = [];
        function f(s) { eval(s); return { get: () => b, set: (v) => { b = v; }, type: () => typeof c, del: () => delete b }; }
        const g = [f(''), f('var b = 2'), f('var c = 5, b = 7; function d() { return b; }'), f('')];
        out.push(...g.map((x) => x.get()), ...g.map((x) => x.type()));
        g[0].set(10); g[1].set(20); out.push(...g.map((x) => x.get()));
        out.push(g[1].del(), g[1].get(), g[2].get());
        function o(s) { eval(s); return (t) => { eval(t); return () => v; }; } var v = 'g';
        out.push(o('var v = 1')('var v = 2')(), o('')('')(), o('var v = 3')('')(), o('')('var v = 4')());
        out.join()";
    let want = "1,2,7,1,undefined,undefined,number,undefined,10,20,7,10,true,10,7,2,g,3,4";
    assert_eq!(eval(code), want);
}

/// E174-M6: a string that gets too long is an error, as in V8; it took all memory.
#[test]
fn strings_have_an_end() {
    let code = r"
        const name = (f) => { try { return f().length; } catch (e) { return e.name + ' ' + e.message; } };
        const half = 'x'.repeat(2 ** 28), part = 'x'.repeat(1 << 20), page = 'y'.repeat(1 << 12);
        const all = [() => half + half, () => `${half}${half}`, () => half.concat(half), () => half.repeat(2), () => 'x'.padEnd(2 ** 30),
          () => part.replace(/(.+)/, '$1'.repeat(1 << 10)), () => part.replace(part, '$&'.repeat(1 << 10)), () => part.replaceAll('x', page),
          () => Array(1 << 10).join(part), () => Array(2 ** 32 - 1).join(page), () => Array.prototype.join.call({ length: 2 ** 53 - 1 }, part)];
        [new Set(all.map(name)).size, name(all[0]), half.length, 'abc'.repeat(5000).length, 'ab'.repeat(3),
         'a-b'.replace(/(\w)-(\w)/, '$2$1$$$&$`|$3'), (page + '한').replace(/(y+)(.)/, '<$2$1$1>$&') === '<한' + page + page + '>' + page + '한'].join()";
    let want = "1,RangeError Invalid string length,268435456,15000,ababab,ba$a-b|$3,true";
    assert_eq!(eval(code), want);
}

/// E174-M6: the length that an object claims to have is not made ready for at once.
#[test]
fn a_huge_length_is_not_allocated() {
    let code = r"
        let n = 0;
        const list = new Proxy([], { get(t, k) { if (k === 'length') return 2 ** 53 - 1; if (k !== 'toJSON' && ++n > 5) throw 'end'; } });
        const name = (f) => { try { return f(); } catch (e) { return e; } };
        [name(() => JSON.stringify(list)), n].join()";
    assert_eq!(eval(code), "end,6");
}

/// E175-M1: `using` disposes of what it names, from the last to the first, however the block ends.
#[test]
fn using_disposes_at_the_end_of_the_block() {
    let code = r"
        const log = [], r = (n, f) => ({ n, [Symbol.dispose]() { log.push(n); f?.(); } }), fail = (m) => { throw m; };
        const name = (f) => { try { return f(); } catch (e) { return e; } };
        { using a = r('a'), b = null, c = r('c'); log.push('body'); }
        log.push(name(() => { using a = r(1); return log.length; }));
        for (using f = r('f'), n = { i: 0, [Symbol.dispose]() {} }; n.i < 2; n.i++) log.push(n.i);
        outer: for (const x of [1, 2]) for (using y of [r('y' + x), r('no')]) { if (x == 1) continue outer; break outer; }
        function* g() { using a = r('g'); yield 1; yield 2; }
        for (const v of g()) { log.push('v' + v); break; }
        const it = g(); it.next(); log.push(it.return(7).value);
        const e = name(() => { using a = r('p', () => fail('A')), b = r('q', () => fail('B')); throw 'body'; });
        log.push(e instanceof SuppressedError, e.error, e.suppressed.error, e.suppressed.suppressed);
        log.push(name(() => { using a = r('s', () => fail('only')); return 1; }));
        log.push(name(() => { using a = r('t'), b = {}; }).name, name(() => { using a = 1; }).name);
        class S { static { using a = r('static'); log.push('in'); } }
        log.push(eval('4; { using a = null; }'));
        log.join()";
    let want = "body,c,a,1,3,0,1,f,y1,y2,v1,g,g,7,q,p,true,A,B,body,s,only,t,TypeError,TypeError,in,static,4";
    assert_eq!(eval(code), want);
}

/// E175-M1: `using` is a name where it declares nothing, at the start of a line too.
#[test]
fn using_as_a_name() {
    let code = "
        var using = (x) => x + 1, of = [[4]], out = [];
        using(1);
        out.push(using(1));
        for (using of of [0]) out.push(using);
        using
        out.push(typeof using);
        const bad = (s) => { try { Function(s); return s; } catch (e) { return e.name[0]; } };
        const evil = (s) => { try { eval(s); return s; } catch (e) { return e.name[0]; } };
        out.push(bad('switch (1) { case 1: using x = null; }'), bad('for (using x in {}) ;'), bad('using x;'),
                 bad('for (using x;;) ;'), evil('using x = null'));
        out.join()";
    assert_eq!(eval(code), "2,4,number,S,S,S,S,S");
}

/// Runs `code` and its jobs, then `then`.
fn eval_later(code: &str, then: &str) -> String {
    let mut ctx = Context::default();
    ctx.eval(Source::from_bytes(code)).unwrap();
    ctx.run_jobs().unwrap();
    let out = ctx.eval(Source::from_bytes(then)).unwrap();
    out.as_string().unwrap().to_std_string_escaped()
}

/// E175-M2: `await using` waits for each disposal, and once if there was nothing to wait for.
#[test]
fn await_using_waits() {
    let code = r"
        const log = [], r = (n, bad) => ({ async [Symbol.asyncDispose]() { log.push(n); await 0; log.push(n + '!'); if (bad) throw n; } });
        const s = (n) => ({ [Symbol.dispose]() { log.push(n); return new Promise(() => {}); } });
        (async () => {
            { await using a = r('a'), b = s('b'), c = r('c'); log.push('body'); }
            { Promise.resolve().then(() => log.push('tick')); await using n = null; log.push('null'); } log.push('after');
            for (await using x of [r('x1'), r('x2')]) { if (log.includes('x1')) break; }
            async function* g() { await using a = r('g'); yield 1; }
            for await (const v of g()) break;
            const st = new AsyncDisposableStack(); st.use(r('u', 1)); st.adopt('v', async (v) => { log.push(v); throw 'w'; }); st.defer(() => log.push('d'));
            const m = st.move(); log.push(st.disposed, m.disposed);
            await m.disposeAsync().catch((e) => log.push(e.error, e.suppressed));
            return await (async () => { await using a = r('z', 1); throw 'y'; })().catch((e) => e.error + e.suppressed);
        })().then((v) => log.push(v), (e) => log.push('failed ' + e));";
    let want = "body,c,c!,b,a,a!,null,tick,after,x1,x1!,x2,x2!,g,g!,true,false,d,v,u,u!,u,w,z,z!,zy";
    assert_eq!(eval_later(code, "log.join()"), want);
}

/// E175-M3: what Chrome has and an option of Boa kept out.
#[test]
fn from_async_and_transfer() {
    let code = r"
        const log = []; const b = new ArrayBuffer(8), c = b.transfer(4);
        log.push(b.detached, b.byteLength, c.byteLength, typeof Promise.allKeyed);
        Array.fromAsync((async function* () { yield 1; yield 2; })(), (x) => x * 2).then((v) => log.push(...v));";
    assert_eq!(eval_later(code, "log.join()"), "true,0,4,undefined,2,4");
}

/// E176-M1: the wanted text is what Chrome 159 gives.
#[test]
fn base64_and_hex_of_bytes() {
    let code = r"
        const out = [], bad = (f) => { try { f(); return 'ok'; } catch (e) { return e.name; } };
        const U = Uint8Array, bytes = U.of(251, 255, 254, 1);
        out.push(bytes.toBase64(), bytes.toBase64({ alphabet: 'base64url', omitPadding: true }), bytes.toHex());
        out.push(U.fromBase64(' +//+ AQ= =\n'), U.fromBase64('-__-AQ', { alphabet: 'base64url' }), U.fromHex('fbFF'));
        const strict = { lastChunkHandling: 'strict' }, stop = { lastChunkHandling: 'stop-before-partial' };
        out.push(bad(() => U.fromBase64('AR==', strict)), bad(() => U.fromBase64('AQ', strict)), U.fromBase64('AAAAAQ', stop).length);
        out.push(bad(() => U.fromBase64('A')), bad(() => U.fromBase64('AQ=')), bad(() => U.fromHex('abc')), bad(() => U.fromBase64(1)));
        const whole = new U(8), part = whole.subarray(2, 5), r = part.setFromBase64('AQIDBAUG');
        out.push(r.read + '/' + r.written, whole.toHex(), bad(() => part.setFromHex('0909zz')), whole.toHex());
        out.push(bad(() => U.prototype.toHex.call(new Int8Array(1))), typeof Int8Array.fromHex);
        const gone = new U(4); gone.buffer.transfer(); out.push(bad(() => gone.toHex()), bad(() => gone.setFromHex('00')));
        out.join(' ')";
    let want = "+//+AQ== -__-AQ fbfffe01 251,255,254,1 251,255,254,1 251,255 SyntaxError SyntaxError 3 \
        SyntaxError SyntaxError SyntaxError TypeError 4/3 0000010203000000 SyntaxError 0000090903000000 \
        TypeError undefined TypeError TypeError";
    assert_eq!(eval(code), want);
}

/// E176-M2: which iterators are closed, and in what order, is in the text too. As in Chrome 159.
#[test]
fn iterators_side_by_side() {
    let code = r#"
        const out = [], log = [], bad = (f) => { try { return f(); } catch (e) { return e.name ?? e; } };
        const it = (name, n, i = 0) => ({ [Symbol.iterator]() { return this; }, return() { log.push(name); return {}; },
            next() { return i < n ? { value: name + i++, done: false } : { value: undefined, done: true }; } });
        const all = (i) => [...i].map((x) => x.join('')).join('|'), zip = (options, ...n) => bad(() => all(Iterator.zip(n.map((n, i) => it('abc'[i], n)), options)));
        out.push(zip(undefined, 3, 1, 3), log.splice(0).join(''));
        out.push(zip({ mode: 'longest', padding: ['-'] }, 1, 2, 0), log.splice(0).join(''));
        out.push(zip({ mode: 'strict' }, 2, 2), zip({ mode: 'strict' }, 1, 2, 2), log.splice(0).join(''));
        out.push(bad(() => Iterator.zip([], { mode: 'x' })));
        out.push(JSON.stringify([...Iterator.zipKeyed({ a: [1, 2], b: [3], c: undefined }, { mode: 'longest', padding: { b: 0 } })]));
        const early = Iterator.zip([it('a', 1), it('b', 1)]); early.return(); out.push(log.splice(0).join(''), early.next().done);
        out.push(bad(() => it.call.call(Iterator.prototype.take, it('t', 1), 2 ** 53)), log.splice(0).join(''));
        out.join(' ')"#;
    let want = r#"a0b0c0 ca a0b0|-b1  a0b0|a1b1 TypeError cb TypeError [{"a":1,"b":3},{"a":2,"b":0}] ba true RangeError t"#;
    assert_eq!(eval(code), want);
    assert_eq!(eval("[1, null, 'x'].values().join('-') + [].values().join()"), "1--x");
}
