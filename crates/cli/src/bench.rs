//! `starfish bench`: how long a page takes to load and to render (E83-M4).

use std::time::{Duration, Instant};

use starfish_paint::{Interaction, Mutation, Page};

use crate::shell::band_around;

/// (min, median, max) of `samples`, which it sorts; the median of an even
/// number of samples is the mean of the two middle ones. Panics when empty.
pub fn stats(samples: &mut [f64]) -> (f64, f64, f64) {
    samples.sort_by(f64::total_cmp);
    let mid = samples.len() / 2;
    let median = if samples.len() % 2 == 1 {
        samples[mid]
    } else {
        (samples[mid - 1] + samples[mid]) / 2.0
    };
    (samples[0], median, samples[samples.len() - 1])
}

/// Milliseconds `f` takes.
fn ms(f: impl FnOnce()) -> f64 {
    let start = Instant::now();
    f();
    start.elapsed().as_secs_f64() * 1e3
}

/// Render `page` (loaded in `load`) `frames` (≥ 2) times at `width` and print
/// the timings. E96-M3: `viewport` renders as the window shell does at the
/// top of the page (`height`-row window); `scroll` rasterises the rows of
/// successive window heights down the page from the last render, as
/// scrolling past the rasterised rows does.
// shortcut: every render is at the same `seconds`, so an animated page is
// timed on one frame of its animation; step the clock when animation cost is
// what is measured.
pub fn run(
    mut page: Page<'static>,
    load: Duration,
    width: f32,
    height: usize,
    seconds: f32,
    frames: usize,
    memory: bool,
) {
    let mut first = None;
    let first_ms = ms(|| first = Some(page.render(width, seconds)));
    let (pixmap, info) = first.unwrap();
    let mut render: Vec<f64> = (1..frames)
        .map(|_| ms(|| drop(page.render(width, seconds))))
        .collect();
    let mut viewport: Vec<f64> = (1..frames)
        .map(|_| {
            let rows = Some(band_around(0.0, height));
            ms(|| drop(page.render_rows(width, seconds, rows)))
        })
        .collect();
    let mut scroll: Vec<f64> = (1..frames)
        .map(|i| {
            let y = (i * height) as u32 % pixmap.height();
            ms(|| drop(page.raster_rows(band_around(y as f32, height))))
        })
        .collect();
    // A state-driven re-render: hover toggling on the first hit box.
    let hover = info.hit.first().map(|&(_, node)| node);
    // E103-M5: onto the pixmap of the frame before, as the window does.
    let mut shown = page.render(width, seconds).0;
    let mut interact: Vec<f64> = (1..frames)
        .filter(|_| hover.is_some())
        .map(|i| {
            let hover = hover.filter(|_| i % 2 == 1);
            ms(|| {
                page.set_interaction(Interaction {
                    hover,
                    ..Interaction::default()
                });
                // E92-M4: as the window shell renders (a reuse keeps its frame).
                drop(page.render_changed_into(width, seconds, None, &mut shown));
            })
        })
        .collect();

    // E103-M1: a mutation frame, as the window renders it: the inline style
    // of a box in the middle of the first window changes — a colour (paint
    // only), then a padding (layout) — every other frame, and back.
    let in_window = |h: &&(starfish_paint::Rect, starfish_paint::NodeId)| {
        h.0.y >= 0.0 && h.0.y < height as f32 && h.1.index() < 1 << 31 // not a frame's node
    };
    let visible: Vec<_> = info.hit.iter().filter(in_window).collect();
    let target = visible.get(visible.len() / 2).map(|h| h.1);
    let mut mutate = |extra: &str| -> Vec<f64> {
        let Some(node) = target else { return Vec::new() };
        let plain = page.attribute(node, "style");
        let changed = format!("{}; {extra}", plain.as_deref().unwrap_or(""));
        let rows = Some(band_around(0.0, height));
        let mut shown = page.render_rows(width, seconds, rows.clone()).0; // E103-M5
        (1..frames)
            .map(|i| {
                let value = if i % 2 == 1 { Some(changed.clone()) } else { plain.clone() };
                ms(|| {
                    page.apply(&Mutation::SetAttribute(node, "style".into(), value));
                    drop(page.render_changed_into(width, seconds, rows.clone(), &mut shown));
                })
            })
            .collect()
    };
    let mut repaint = mutate("color: #c00");
    let mut reflow = mutate("padding-left: 7px");

    println!(
        "page          {}x{} px, {frames} frames",
        pixmap.width(),
        pixmap.height()
    );
    println!("load          {:8.1} ms", load.as_secs_f64() * 1e3);
    println!("first render  {first_ms:8.1} ms");
    println!("                   min   median      max");
    let rows = [
        ("render", &mut render),
        ("viewport", &mut viewport),
        ("scroll", &mut scroll),
        ("interact", &mut interact),
        ("mutate paint", &mut repaint),
        ("mutate layout", &mut reflow),
    ];
    for (name, samples) in rows {
        if !samples.is_empty() {
            let (min, median, max) = stats(samples);
            println!("{name:<14}{min:8.1} {median:8.1} {max:8.1} ms");
        }
    }
    if memory {
        // The pixmaps `bench` itself still holds: the first render's and the
        // one the interaction frames drew onto (each mutation run's is gone).
        let held = pixmap.data().len() + shown.data().len();
        print_memory(&page, held);
    }
}

/// E104-M2: a `kB` line of `/proc/self/status` (`VmHWM`, `VmRSS`) in bytes;
/// `None` off Linux.
fn proc_status_bytes(key: &str) -> Option<usize> {
    let status = std::fs::read_to_string("/proc/self/status").ok()?;
    let line = status.lines().find(|l| l.starts_with(key))?;
    let kb: usize = line[key.len()..]
        .trim_start_matches(':')
        .trim()
        .trim_end_matches("kB")
        .trim()
        .parse()
        .ok()?;
    Some(kb * 1024)
}

fn mb(bytes: usize) -> String {
    format!("{:9.2} MB", bytes as f64 / (1 << 20) as f64)
}

/// E104-M2: `bench --memory` — peak and current RSS, the allocator's heap in
/// use, then what the page holds after the last frame (`Page::memory`) and
/// the pixmaps `bench` holds, largest first.
fn print_memory(page: &Page, pixmaps: usize) {
    let rss = |key| proc_status_bytes(key).map_or_else(|| "      n/a".to_string(), mb);
    println!("memory");
    println!("peak RSS      {}", rss("VmHWM"));
    println!("RSS now       {}", rss("VmRSS"));
    let heap = starfish_paint::heap_in_use();
    println!(
        "heap in use   {}",
        heap.map_or_else(|| "      n/a".to_string(), mb)
    );
    let mut entries = page.memory();
    entries.push(("bench: pixmaps held".into(), pixmaps));
    let total: usize = entries.iter().map(|e| e.1).sum();
    entries.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    println!("named total   {}", mb(total));
    for (name, bytes) in entries {
        println!("  {name:<34}{}", mb(bytes));
    }
}

#[cfg(test)]
mod tests {
    use super::stats;

    #[test]
    fn min_median_max() {
        assert_eq!(stats(&mut [3.0, 1.0, 2.0]), (1.0, 2.0, 3.0));
        assert_eq!(stats(&mut [4.0, 1.0, 3.0, 2.0]), (1.0, 2.5, 4.0));
        assert_eq!(stats(&mut [7.5]), (7.5, 7.5, 7.5));
    }
}
