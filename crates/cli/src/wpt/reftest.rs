//! Reftest runner — filled in by E97-M3.

use super::{RunOptions, TestResult, WptKind, WptOutcome};

/// Run one reftest URL.
pub fn run_one(url: &str, _opts: &RunOptions) -> TestResult {
    // E97-M1: stub until E97-M3.
    TestResult {
        url: url.to_string(),
        kind: WptKind::Reftest,
        outcome: WptOutcome::Error,
        subtests: Vec::new(),
        ms: 0,
    }
}
