// starfish-rs WPT bridge (E97-M2), served as /resources/testharnessreport.js
// by `starfish wpt run` (`wpt serve --alias_file`). testharness.js loads it
// right after itself; it turns the harness's results into console lines that
// crates/cli/src/wpt/harness.rs reads back:
//
//   WPTR PASS <subtest>
//   WPTR FAIL <subtest>
//   WPTR DETAIL <subtest>: <why, at most 500 chars>
//   WPTR DONE status=<harness status> count=<subtests>
//
// Harness status: 0 OK, 1 ERROR, 2 TIMEOUT, 3 PRECONDITION_FAILED.
(function () {
  "use strict";
  // Subtest status names, indexed by testharness.js's Test status codes.
  var NAMES = ["PASS", "FAIL", "TIMEOUT", "NOTRUN", "PRECONDITION_FAILED"];
  // Virtual ms after which a still-running harness is timed out. starfish runs
  // timers in virtual time and drops those due past 10 s, so a test that waits
  // forever would otherwise just stop without a result.
  // A driven page (`wpt drive`) drops none: a `timeout=long` test has WPT's 60 s there.
  var LONG = window.__sfDriver && document.querySelector('meta[name="timeout"][content="long"]');
  var GIVE_UP_MS = LONG ? 59900 : 9900;

  function oneLine(s) {
    return String(s).replace(/\s+/g, " ").trim();
  }

  function report(tests, harness) {
    for (var i = 0; i < tests.length; i++) {
      var t = tests[i];
      var name = oneLine(t.name);
      console.log("WPTR " + (t.status === 0 ? "PASS " : "FAIL ") + name);
      if (t.status !== 0) {
        var why = t.message ? oneLine(t.message) : NAMES[t.status] || "status " + t.status;
        console.log("WPTR DETAIL " + name + ": " + why.slice(0, 500));
      }
    }
    console.log("WPTR DONE status=" + harness.status + " count=" + tests.length);
  }

  // The runner owns the deadline (`explicit_timeout`); no results table.
  setup({ output: false, explicit_timeout: true });
  add_completion_callback(report);
  // `timeout()` is how a runner ends an `explicit_timeout` harness.
  setTimeout(function () {
    timeout();
  }, GIVE_UP_MS);
})();
