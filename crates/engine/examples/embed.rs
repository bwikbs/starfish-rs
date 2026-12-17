//! The smallest embedder: load a page, let it run for a second, save what it
//! shows.
//!
//! ```sh
//! cargo run -p starfish-engine --example embed -- docs/examples/demo.html out.png
//! ```

use std::time::Duration;

use starfish::{Settings, WebView};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = std::env::args().skip(1);
    let usage = "usage: embed <url|path> <out.png>";
    let (page, out) = (args.next().ok_or(usage)?, args.next().ok_or(usage)?);

    let mut view = WebView::new(Settings::default());
    view.load_url(&page)?;
    view.advance(Duration::from_secs(1));
    view.screenshot().save_png(&out)?;
    println!("{}: {}", view.url(), view.title().unwrap_or("(no title)"));
    Ok(())
}
