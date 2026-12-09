//! Testharness runner — filled in by E97-M2.

use super::{RunOptions, TestResult, WptKind, WptOutcome};

/// Run one testharness URL.
pub fn run_one(url: &str, _opts: &RunOptions) -> TestResult {
    // E97-M1: stub until E97-M2.
    TestResult {
        url: url.to_string(),
        kind: WptKind::Testharness,
        outcome: WptOutcome::Error,
        subtests: Vec::new(),
        ms: 0,
    }
}

/// Files `wpt serve` serves in place of the checkout's own (E97-M2: our
/// `/resources/testharnessreport.js` bridge).
pub fn aliases() -> Vec<(&'static str, &'static str)> {
    Vec::new()
}
