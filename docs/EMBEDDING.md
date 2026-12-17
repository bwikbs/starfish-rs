# Embedding starfish

The engine is a library (Epic 105). A **view** is one browser tab without a
window: it loads documents, runs their scripts, takes input, and gives back
pixels and events. The `starfish` program is an embedder like any other.

## From Rust

```toml
starfish-engine = { git = "https://github.com/bwikbs/starfish-rs" }
```

```rust
use std::time::Duration;
use starfish::{Event, Settings, WebView};

let mut view = WebView::new(Settings { width: 1024, height: 768, ..Default::default() });
view.load_url("https://example.com/")?;
view.advance(Duration::from_millis(500));
view.click(120.0, 80.0);
view.type_text("hello");
let title = view.evaluate("document.title");
view.screenshot().save_png("shot.png")?;
for event in view.take_events() {
    if let Event::Console(_, line) = event { println!("{line}") }
}
```

`crates/engine/examples/embed.rs` is a whole program; `cargo doc -p
starfish-engine --open` documents every type.

## From C and C++

```sh
cargo build --release -p starfish-capi      # target/release/libstarfish_c.so
cc app.c -Icrates/capi/include -Ltarget/release -lstarfish_c
```

`crates/capi/include/starfish.h` documents every function;
`crates/capi/tests/embed.c` uses each of them.

## What to know

- A view belongs to the thread that made it, and it does nothing on its own.
  Time passes for the page — timers, animation frames, animations, finished
  downloads — only in `advance`; a program with a display calls it with the
  time since its last call, then draws `screenshot`.
- `load_url` returns when the document, its style sheets and scripts are
  loaded and the scripts ran. Frames and images load with it.
- Evaluating code gives a JSON value. `WebView::with_script` reaches the rest:
  handles of objects, calling functions, waiting for promises.
- `Setup` puts scripts and functions of the embedder in place before a page's
  own scripts run; a call of such a function arrives as `Event::Message`.
- The features of `docs/BENCH.md` "Binary size" apply: `default-features =
  false` drops scripting, canvas, WebSocket and more.
