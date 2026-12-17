//! Testharness runner (E97-M2): each URL runs in a child
//! `starfish render --wpt`; our `/resources/testharnessreport.js` bridge
//! (`tools/wpt/testharnessreport.js`) prints `WPTR` console lines that are
//! parsed back into a [`TestResult`].

use super::{run_child, ChildRun, RunOptions, Subtest, TestResult, WptKind, WptOutcome};

/// Our bridge, served in place of the checkout's `testharnessreport.js`.
const BRIDGE: &str = include_str!("../../../../tools/wpt/testharnessreport.js");

/// E105-M4: our side of testdriver.js, in place of the checkout's empty file.
pub const VENDOR: &str = include_str!("../../../../tools/wpt/testdriver-vendor.js");

/// The exit code of a Rust panic.
const PANIC_EXIT: i32 = 101;

/// Run one testharness URL; `kind` says whether with user input.
pub fn run_one(url: &str, kind: WptKind, opts: &RunOptions) -> TestResult {
    // The network timeout is whole seconds; the child is killed at
    // `opts.timeout` either way. Only the console output is judged.
    let secs = opts.timeout.as_secs().max(1).to_string();
    let render = ["render", url, "-o", "/dev/null", "--wpt", "--timeout", &secs];
    let drive = ["wpt", "drive", url]; // E105-M4
    let args = if kind == WptKind::Testdriver { &drive[..] } else { &render[..] };
    let run = run_child(args, opts.timeout);
    let (outcome, subtests) = judge(&run);
    TestResult {
        url: url.to_string(),
        kind,
        outcome,
        subtests,
        ms: run.ms,
    }
}

/// The verdict and subtests of a child run from its `[console] WPTR …` lines.
fn judge(run: &ChildRun) -> (WptOutcome, Vec<Subtest>) {
    let mut subtests: Vec<Subtest> = Vec::new();
    let mut done = None;
    for line in run.stdout.lines() {
        let Some(rest) = line.strip_prefix("[console] WPTR ") else {
            continue;
        };
        if let Some(name) = rest.strip_prefix("PASS ") {
            subtests.push(Subtest {
                name: name.into(),
                pass: true,
                message: None,
            });
        } else if let Some(name) = rest.strip_prefix("FAIL ") {
            subtests.push(Subtest {
                name: name.into(),
                pass: false,
                message: None,
            });
        } else if let Some(detail) = rest.strip_prefix("DETAIL ") {
            // `<name>: <message>` right after that subtest's FAIL line.
            if let Some(last) = subtests.last_mut().filter(|s| !s.pass) {
                let msg = detail
                    .strip_prefix(last.name.as_str())
                    .and_then(|m| m.strip_prefix(": "));
                last.message = msg.map(Into::into);
            }
        } else if let Some(fields) = rest.strip_prefix("DONE ") {
            done = fields
                .split(' ')
                .find_map(|f| f.strip_prefix("status="))
                .and_then(|s| s.parse::<u32>().ok());
        }
    }
    let outcome = if run.timed_out {
        WptOutcome::Timeout
    } else if run.status.is_none() || run.status == Some(PANIC_EXIT) {
        WptOutcome::Crash
    } else {
        match done {
            // A harness that completed with no subtests proves nothing.
            Some(0) if !subtests.is_empty() && subtests.iter().all(|s| s.pass) => WptOutcome::Pass,
            // 3 = PRECONDITION_FAILED: an optional feature is missing.
            Some(0 | 3) => WptOutcome::Fail,
            Some(2) => WptOutcome::Timeout,
            // 1 = harness ERROR; no DONE = load error or the harness never ran.
            _ => WptOutcome::Error,
        }
    };
    (outcome, subtests)
}

/// Files `wpt serve` serves in place of the checkout's own: our bridges.
pub fn aliases() -> Vec<(&'static str, &'static str)> {
    vec![
        ("/resources/testharnessreport.js", BRIDGE),
        ("/resources/testdriver-vendor.js", VENDOR), // E105-M4
    ]
}

#[cfg(test)]
mod e97_tests {
    use super::*;
    use starfish_net::{LocalLoader, Url};
    use std::rc::Rc;

    fn child(stdout: &str, status: Option<i32>, timed_out: bool) -> ChildRun {
        ChildRun {
            stdout: stdout.into(),
            status,
            timed_out,
            ms: 1,
        }
    }

    #[test]
    fn judge_outcomes() {
        let ok =
            "[console] WPTR PASS a\n[console] WPTR PASS b\n[console] WPTR DONE status=0 count=2\n";
        let (o, subs) = judge(&child(ok, Some(0), false));
        assert_eq!(o, WptOutcome::Pass);
        assert_eq!(subs.len(), 2);

        let fail = "[console] WPTR PASS a\n[console] WPTR FAIL b: c\n\
                    [console] WPTR DETAIL b: c: x != y\nwrote x.png\n\
                    [console] WPTR DONE status=0 count=2\n";
        let (o, subs) = judge(&child(fail, Some(0), false));
        assert_eq!(o, WptOutcome::Fail);
        assert_eq!(subs[1].name, "b: c");
        assert_eq!(subs[1].message.as_deref(), Some("x != y"));
        assert_eq!(subs[0].message, None);

        let to = "[console] WPTR FAIL a\n[console] WPTR DONE status=2 count=1\n";
        assert_eq!(judge(&child(to, Some(0), false)).0, WptOutcome::Timeout);
        let err = "[console] WPTR DONE status=1 count=0\n";
        assert_eq!(judge(&child(err, Some(0), false)).0, WptOutcome::Error);
        let empty = "[console] WPTR DONE status=0 count=0\n";
        assert_eq!(judge(&child(empty, Some(0), false)).0, WptOutcome::Fail);
        // No DONE: a load error (exit 1) or a page that never ran the harness.
        assert_eq!(judge(&child("", Some(1), false)).0, WptOutcome::Error);
        assert_eq!(
            judge(&child("[console] WPTR PASS a\n", Some(0), false)).0,
            WptOutcome::Error
        );
        // Killed by the runner's deadline, by a signal, or a panic.
        assert_eq!(judge(&child("", None, true)).0, WptOutcome::Timeout);
        assert_eq!(judge(&child(ok, None, false)).0, WptOutcome::Crash);
        assert_eq!(judge(&child("", Some(101), false)).0, WptOutcome::Crash);
    }

    /// A stand-in for testharness.js with the API the bridge uses: subtests
    /// finish at `load` unless one is still running, then only `timeout()`
    /// (the bridge's give-up timer) completes the harness.
    const FAKE_HARNESS: &str = r#"
        var tests = [], callbacks = [], complete = false;
        function setup(o) { console.log("setup " + JSON.stringify(o)); }
        function add_completion_callback(f) { callbacks.push(f); }
        function finish(status) {
          if (complete) return;
          complete = true;
          callbacks.forEach(function (f) { f(tests, { status: status }); });
        }
        function timeout() {
          tests.forEach(function (t) {
            if (t.status === null) { t.status = 2; t.message = null; }
          });
          finish(2);
        }
        function test(f, name) {
          var t = { name: name, status: 0, message: null };
          try { f(); } catch (e) { t.status = 1; t.message = "assert:\n" + e; }
          tests.push(t);
        }
        function async_test(name) {
          var t = { name: name, status: null, message: null };
          tests.push(t);
          return t;
        }
        window.addEventListener("load", function () {
          if (tests.every(function (t) { return t.status !== null; })) finish(0);
        });
    "#;

    /// Run `body` after the fake harness and our bridge, in this engine;
    /// judge its console as a child's stdout.
    fn run_page(body: &str) -> (WptOutcome, Vec<Subtest>, String) {
        let html = format!(
            "<!doctype html><script>{FAKE_HARNESS}</script>\
             <script>{BRIDGE}</script><script>{body}</script>"
        );
        let mut doc = starfish_html::parse(&html);
        let base = Url::parse("file:///wpt/test.html").unwrap();
        let out =
            starfish_js::run_scripts(&mut doc, &base, &LocalLoader, Rc::new(Vec::new()), 800.0);
        assert!(out.errors.is_empty(), "{:?}", out.errors);
        let stdout: String = out
            .console
            .iter()
            .map(|m| format!("[console] {}\n", m.text))
            .collect();
        let (o, subs) = judge(&child(&stdout, Some(0), false));
        (o, subs, stdout)
    }

    #[test]
    fn bridge_reports_pass_fail_and_hang() {
        let (o, subs, out) = run_page(r#"test(function () {}, "fine");"#);
        assert_eq!(o, WptOutcome::Pass, "{out}");
        assert_eq!(subs[0].name, "fine");
        assert!(out.contains(r#"setup {"output":false,"explicit_timeout":true}"#));

        let (o, subs, out) = run_page(
            r#"test(function () {}, "fine");
               test(function () { throw "1 != 2"; }, " two\n lines ");"#,
        );
        assert_eq!(o, WptOutcome::Fail, "{out}");
        assert_eq!(subs[1].name, "two lines");
        assert_eq!(subs[1].message.as_deref(), Some("assert: 1 != 2"));

        // Never done: the bridge times the harness out (virtual time).
        let (o, subs, out) = run_page(r#"test(function () {}, "fine"); async_test("hangs");"#);
        assert_eq!(o, WptOutcome::Timeout, "{out}");
        assert_eq!(subs[1].message.as_deref(), Some("TIMEOUT"));
    }
}
