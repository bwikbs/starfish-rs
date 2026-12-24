use std::rc::Rc;

use starfish_net::{RouterLoader, Url};

fn run(html: &str) -> Vec<String> {
    run_with("", html)
}

fn run_with(policy: &str, html: &str) -> Vec<String> {
    let mut doc = starfish_html::parse(html);
    if !policy.is_empty() {
        doc.set_csp("file:///x/index.html".to_string(), vec![policy.to_string()]);
    }
    let base = Url::parse("file:///x/index.html").unwrap();
    let out = crate::run_scripts(&mut doc, &base, &RouterLoader::new(), Rc::default(), 800.0);
    assert!(out.errors.is_empty(), "{:?}", out.errors);
    out.console.into_iter().map(|m| m.text).collect()
}

#[test]
fn a_module_and_a_script_call_each_other() {
    let got = run(&format!("<script>{}</script>", include_str!("test.js"))).join("\n");
    assert_eq!(got, include_str!("test.txt").trim_end());
}

#[test]
fn the_policy_of_a_page_is_asked() {
    let page = |policy: &str| {
        run_with(
            &format!("script-src 'unsafe-inline' {policy}"),
            "<script>
             const empty = new Uint8Array([0, 97, 115, 109, 1, 0, 0, 0]);
             console.log(WebAssembly.validate(empty));
             try { new WebAssembly.Module(empty); console.log('made') } catch (e) { console.log(e.name) }
             WebAssembly.instantiate(empty).then(() => console.log('made'), (e) => console.log(e.name));
             </script>",
        )
    };
    assert_eq!(page(""), ["true", "CompileError", "CompileError"]);
    assert_eq!(page("'wasm-unsafe-eval'"), ["true", "made", "made"]);
}

/// Cut or changed anywhere, a module is refused or runs; nothing panics.
#[test]
fn broken_modules_are_refused() {
    let js = include_str!("test.js");
    let line = js.lines().find(|l| l.starts_with("const bytes")).unwrap();
    let got = run(&format!(
        "<script>{line}
        let made = 0, refused = 0;
        const attempt = (b) => {{
          try {{ WebAssembly.Module.imports(new WebAssembly.Module(b)); made++ }}
          catch (e) {{ if (!(e instanceof WebAssembly.CompileError)) throw e; refused++ }}
        }};
        for (let i = 0; i < bytes.length; i++) {{
          attempt(bytes.slice(0, i));
          for (const x of [1, 0x80, 0xff]) {{ const b = bytes.slice(); b[i] ^= x; attempt(b) }}
        }}
        console.log(made + refused === 4 * bytes.length, made > 0, refused > made)</script>"
    ));
    assert_eq!(got, ["true true true"]);
}
