//! `starfish bench`: how long a page takes to load and to render (E83-M4).

use std::time::{Duration, Instant};

use starfish_paint::{Interaction, Page};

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
/// the timings.
// shortcut: every render is at the same `seconds`, so an animated page is
// timed on one frame of its animation; step the clock when animation cost is
// what is measured.
pub fn run(mut page: Page<'static>, load: Duration, width: f32, seconds: f32, frames: usize) {
    let mut first = None;
    let first_ms = ms(|| first = Some(page.render(width, seconds)));
    let (pixmap, info) = first.unwrap();
    let mut render: Vec<f64> = (1..frames)
        .map(|_| {
            // E92-M4: time the full path, not a reuse of the kept frame.
            page.forget_frame();
            ms(|| drop(page.render(width, seconds)))
        })
        .collect();
    // A state-driven re-render: hover toggling on the first hit box.
    let hover = info.hit.first().map(|&(_, node)| node);
    let mut interact: Vec<f64> = (1..frames)
        .filter(|_| hover.is_some())
        .map(|i| {
            let hover = hover.filter(|_| i % 2 == 1);
            ms(|| {
                page.set_interaction(Interaction {
                    hover,
                    ..Interaction::default()
                });
                drop(page.render(width, seconds));
            })
        })
        .collect();

    println!(
        "page          {}x{} px, {frames} frames",
        pixmap.width(),
        pixmap.height()
    );
    println!("load          {:8.1} ms", load.as_secs_f64() * 1e3);
    println!("first render  {first_ms:8.1} ms");
    println!("                   min   median      max");
    for (name, samples) in [("render", &mut render), ("interact", &mut interact)] {
        if !samples.is_empty() {
            let (min, median, max) = stats(samples);
            println!("{name:<14}{min:8.1} {median:8.1} {max:8.1} ms");
        }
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
