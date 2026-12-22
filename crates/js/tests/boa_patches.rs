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
