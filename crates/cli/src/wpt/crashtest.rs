//! Crashtest runner (E97-M4): a crashtest passes when the page loads, runs and
//! paints without the process dying.
//!
//! `starfish render` runs the page's scripts, `DOMContentLoaded` / `load` and
//! the virtual-time timer / `requestAnimationFrame` queue to quiescence before
//! it paints, so a `test-wait` / `reftest-wait` class cleared from those is
//! already handled when the child exits.

use std::sync::atomic::{AtomicUsize, Ordering};

use super::{run_child, ChildRun, RunOptions, TestResult, WptKind, WptOutcome};

/// Rust's exit code for a panic on the main thread.
const PANIC_EXIT: i32 = 101;

/// Run one crashtest URL.
pub fn run_one(url: &str, opts: &RunOptions) -> TestResult {
    // E97-M4: each run paints into its own temp PNG (runs are parallel).
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let png = std::env::temp_dir().join(format!(
        "starfish-crashtest-{}-{}.png",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    let png_arg = png.to_string_lossy();
    let run = run_child(&["render", url, "-o", &png_arg, "--wpt"], opts.timeout);
    let _ = std::fs::remove_file(&png);
    TestResult {
        url: url.to_string(),
        kind: WptKind::Crashtest,
        outcome: classify(&run),
        subtests: Vec::new(),
        ms: run.ms,
    }
}

/// The verdict for a finished `render` child.
// shortcut: a `test-wait` class that is never cleared (or cleared only after
// the 10 virtual-second timer budget) still counts as Pass; check the class
// after the run if `render` ever reports the final DOM.
fn classify(run: &ChildRun) -> WptOutcome {
    match run.status {
        _ if run.timed_out => WptOutcome::Timeout,
        Some(0) => WptOutcome::Pass,
        // Killed by a signal (SIGSEGV, stack overflow abort) or a panic.
        None | Some(PANIC_EXIT) => WptOutcome::Crash,
        // `starfish: fetching …` and other errors exit 1.
        Some(_) => WptOutcome::Error,
    }
}

#[cfg(test)]
mod e97_tests {
    use super::*;

    fn child(status: Option<i32>, timed_out: bool) -> ChildRun {
        ChildRun {
            stdout: String::new(),
            stderr: String::new(),
            status,
            timed_out,
            ms: 1,
        }
    }

    #[test]
    fn crash_classification() {
        assert_eq!(classify(&child(Some(0), false)), WptOutcome::Pass);
        assert_eq!(classify(&child(None, false)), WptOutcome::Crash);
        assert_eq!(classify(&child(Some(101), false)), WptOutcome::Crash);
        assert_eq!(classify(&child(Some(1), false)), WptOutcome::Error);
        assert_eq!(classify(&child(None, true)), WptOutcome::Timeout);
    }
}
