//! Bugs of Boa we ran into: what `third_party/boa_*` fixes, what an update did.

use boa_engine::{Context, Source};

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
