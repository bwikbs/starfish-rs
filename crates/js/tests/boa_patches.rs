//! Bugs of Boa we ran into: what `third_party/boa_*` fixes, what an update did.

use std::sync::atomic::{AtomicUsize, Ordering};

use boa_engine::{Context, JsValue, Source};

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
