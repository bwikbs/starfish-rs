//! `starfish wpt` — run Web Platform Tests lists and report pass rates
//! (Epic 97). Each test runs in a child `starfish render --wpt` process, so a
//! crash or a hang costs one result, not the run.
//!
//! E97-M1 lands the shared types, the result JSON, the list reader, the child
//! runner, the `wpt serve` wrapper and the command line; the runners
//! (`harness`, `reftest`, `crashtest`) and `report` are filled in by M2–M4.

pub mod crashtest;
pub mod harness;
pub mod reftest;
pub mod report;
pub mod serve;
#[cfg(feature = "js")]
pub mod testdriver; // E105-M4

use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use serde_json::{json, Value};

pub const USAGE: &str =
    "usage: starfish wpt run <list.res> [--kind testharness|testdriver|reftest|crashtest] \
     [--out results.json] [--jobs N] [--timeout S] [--wpt-dir DIR] [--no-serve] [--port-offset N]\n\
     \x20      starfish wpt report <results.json|dir>... [--baseline <results.json|dir>]\n\
     \n\
     run     runs every URL of a WPT list (`#` lines are skipped) and writes the\n\
     \x20       result JSON (default tests/wpt/results/<list>.json). The kind comes\n\
     \x20       from the list's directory (testharness / testdriver / …) unless\n\
     \x20       --kind is given. `wpt serve` is started from --wpt-dir (default\n\
     \x20       $WPT_DIR, else target/wpt) unless --no-serve.\n\
     report  prints pass rates per area and kind; with --baseline, lists\n\
     \x20       regressions and exits 1 if there are any.";

/// What a WPT test is judged by.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum WptKind {
    /// testharness.js assertions (`WPTR` console lines).
    Testharness,
    /// The same, with user input (`testdriver.js`) (E105-M4).
    Testdriver,
    /// `<link rel=match|mismatch>` pixel comparison.
    Reftest,
    /// The page loads without crashing.
    Crashtest,
}

/// A test's verdict.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum WptOutcome {
    Pass,
    Fail,
    /// Did not finish within `--timeout`.
    Timeout,
    /// The child process died (signal / panic exit).
    Crash,
    /// Could not be run or judged (load error, harness error, no result).
    Error,
}

/// One testharness subtest.
#[derive(Clone, Debug, PartialEq)]
pub struct Subtest {
    pub name: String,
    pub pass: bool,
    pub message: Option<String>,
}

/// One test's result: an entry of `tests/wpt/results/<list>.json`.
#[derive(Clone, Debug, PartialEq)]
pub struct TestResult {
    pub url: String,
    pub kind: WptKind,
    pub outcome: WptOutcome,
    /// testharness only; empty for reftests / crashtests.
    pub subtests: Vec<Subtest>,
    /// Wall-clock time of the run.
    pub ms: u64,
}

impl WptKind {
    pub fn as_str(self) -> &'static str {
        match self {
            WptKind::Testharness => "testharness",
            WptKind::Testdriver => "testdriver",
            WptKind::Reftest => "reftest",
            WptKind::Crashtest => "crashtest",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        [WptKind::Testharness, WptKind::Testdriver, WptKind::Reftest, WptKind::Crashtest]
            .into_iter()
            .find(|k| k.as_str() == s)
    }

    /// The kind a list's directory names: `…/testharness/x.res` or the C++
    /// layout `…/testharness_lists/x.res`.
    pub fn of_list(list: &Path) -> Option<Self> {
        let dir = list.parent()?.file_name()?.to_str()?;
        Self::parse(dir.strip_suffix("_lists").unwrap_or(dir))
    }
}

impl WptOutcome {
    pub fn as_str(self) -> &'static str {
        match self {
            WptOutcome::Pass => "pass",
            WptOutcome::Fail => "fail",
            WptOutcome::Timeout => "timeout",
            WptOutcome::Crash => "crash",
            WptOutcome::Error => "error",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        use WptOutcome::*;
        [Pass, Fail, Timeout, Crash, Error]
            .into_iter()
            .find(|o| o.as_str() == s)
    }
}

/// The URLs of a `.res` list: one per line; blank lines and `#` lines (the C++
/// lists' `# [auto-fail…]` exclusions and the source-commit header) skipped.
pub fn parse_list(text: &str) -> Vec<String> {
    text.lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .map(str::to_string)
        .collect()
}

/// Results as the JSON array of `tests/wpt/results/<list>.json`.
pub fn results_to_json(results: &[TestResult]) -> String {
    let v: Vec<Value> = results
        .iter()
        .map(|r| {
            let subtests: Vec<Value> = r
                .subtests
                .iter()
                .map(|s| json!({"name": s.name, "pass": s.pass, "message": s.message}))
                .collect();
            json!({
                "url": r.url,
                "kind": r.kind.as_str(),
                "outcome": r.outcome.as_str(),
                "ms": r.ms,
                "subtests": subtests,
            })
        })
        .collect();
    serde_json::to_string_pretty(&v).unwrap_or_default() + "\n"
}

/// Parse what `results_to_json` wrote.
pub fn results_from_json(text: &str) -> Result<Vec<TestResult>, String> {
    let v: Value = serde_json::from_str(text).map_err(|e| e.to_string())?;
    let bad = |what: &str| format!("bad result entry: {what}");
    let arr = v.as_array().ok_or_else(|| bad("not an array"))?;
    arr.iter()
        .map(|e| {
            let s = |k: &str| e.get(k).and_then(Value::as_str);
            let subtests = e.get("subtests").and_then(Value::as_array);
            Ok(TestResult {
                url: s("url").ok_or_else(|| bad("url"))?.to_string(),
                kind: s("kind")
                    .and_then(WptKind::parse)
                    .ok_or_else(|| bad("kind"))?,
                outcome: s("outcome")
                    .and_then(WptOutcome::parse)
                    .ok_or_else(|| bad("outcome"))?,
                ms: e.get("ms").and_then(Value::as_u64).unwrap_or(0),
                subtests: subtests
                    .into_iter()
                    .flatten()
                    .map(|t| Subtest {
                        name: t.get("name").and_then(Value::as_str).unwrap_or("").into(),
                        pass: t.get("pass").and_then(Value::as_bool).unwrap_or(false),
                        message: t.get("message").and_then(Value::as_str).map(Into::into),
                    })
                    .collect(),
            })
        })
        .collect()
}

pub fn write_results(path: &Path, results: &[TestResult]) -> Result<(), String> {
    if let Some(dir) = path.parent().filter(|d| !d.as_os_str().is_empty()) {
        std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    }
    std::fs::write(path, results_to_json(results)).map_err(|e| format!("{}: {e}", path.display()))
}

pub fn read_results(path: &Path) -> Result<Vec<TestResult>, String> {
    let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
    results_from_json(&text).map_err(|e| format!("{}: {e}", path.display()))
}

/// What a child `starfish` process did.
#[derive(Debug)]
pub struct ChildRun {
    pub stdout: String,
    /// Exit code; `None` when killed by a signal (a crash) or by the timeout.
    pub status: Option<i32>,
    pub timed_out: bool,
    pub ms: u64,
}

/// Run this executable with `args`, killed after `timeout`.
pub fn run_child(args: &[&str], timeout: Duration) -> ChildRun {
    let exe = std::env::current_exe().unwrap_or_else(|_| PathBuf::from("starfish"));
    let mut cmd = Command::new(exe);
    cmd.args(args);
    // E106-M2: each test its own storage (IndexedDB), so tests run side by
    // side do not see each other's databases and none outlive the run.
    static RUN: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let n = RUN.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let data = std::env::temp_dir().join(format!("starfish-wpt-data-{}-{n}", std::process::id()));
    cmd.env("STARFISH_DATA_DIR", &data);
    let run = run_command(cmd, timeout);
    let _ = std::fs::remove_dir_all(&data);
    run
}

/// Run `cmd`, killed after `timeout`, capturing its output.
fn run_command(mut cmd: Command, timeout: Duration) -> ChildRun {
    let start = Instant::now();
    let spawned = cmd
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn();
    let mut child = match spawned {
        Ok(c) => c,
        Err(e) => {
            return ChildRun {
                stdout: e.to_string(),
                status: None,
                timed_out: false,
                ms: 0,
            }
        }
    };
    // Drain stdout on a thread so a chatty child cannot block on a full pipe
    // (stderr goes to /dev/null).
    let drain = |p: Option<Box<dyn Read + Send>>| {
        std::thread::spawn(move || {
            let mut s = Vec::new();
            if let Some(mut p) = p {
                let _ = p.read_to_end(&mut s);
            }
            String::from_utf8_lossy(&s).into_owned()
        })
    };
    let out = drain(child.stdout.take().map(|p| Box::new(p) as _));
    let mut timed_out = false;
    let status = loop {
        match child.try_wait() {
            Ok(Some(st)) => break st.code(),
            Ok(None) if start.elapsed() >= timeout => {
                let _ = child.kill();
                let _ = child.wait();
                timed_out = true;
                break None;
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(5)),
            Err(_) => break None,
        }
    };
    let ms = start.elapsed().as_millis() as u64;
    ChildRun {
        stdout: out.join().unwrap_or_default(),
        status,
        timed_out,
        ms,
    }
}

/// `starfish wpt run` options a runner needs.
#[derive(Clone, Debug)]
pub struct RunOptions {
    /// Per-test limit.
    pub timeout: Duration,
}

/// `starfish wpt <run|report> …`.
pub fn run(args: Vec<String>) -> Result<(), String> {
    let mut it = args.into_iter();
    match it.next().as_deref() {
        Some("run") => run_list(it.collect()),
        Some("report") => report::run(it.collect()),
        #[cfg(feature = "js")]
        Some("drive") => testdriver::drive(it.collect()), // a child of `run`
        Some("--help" | "-h" | "help") => {
            println!("{USAGE}");
            Ok(())
        }
        Some(other) => Err(format!("unknown wpt command '{other}'\n{USAGE}")),
        None => Err(format!("missing wpt command\n{USAGE}")),
    }
}

fn run_list(args: Vec<String>) -> Result<(), String> {
    let (mut list, mut kind, mut out, mut wpt_dir) = (None, None, None, None);
    let (mut jobs, mut timeout, mut serve) = (4usize, Duration::from_secs(20), true);
    let mut port_offset = 0u16;
    let mut it = args.into_iter();
    while let Some(a) = it.next() {
        let mut value = |name: &str| it.next().ok_or_else(|| format!("{name} needs a value"));
        match a.as_str() {
            "--kind" => {
                let v = value("--kind")?;
                kind = Some(WptKind::parse(&v).ok_or_else(|| format!("bad --kind '{v}'"))?);
            }
            "--out" => out = Some(PathBuf::from(value("--out")?)),
            "--jobs" => jobs = value("--jobs")?.parse().map_err(|_| "bad --jobs")?,
            "--timeout" => {
                let s: f64 = value("--timeout")?.parse().map_err(|_| "bad --timeout")?;
                timeout = Duration::from_secs_f64(s);
            }
            "--wpt-dir" => wpt_dir = Some(PathBuf::from(value("--wpt-dir")?)),
            "--no-serve" => serve = false,
            "--port-offset" => {
                port_offset = value("--port-offset")?
                    .parse()
                    .map_err(|_| "bad --port-offset")?
            }
            "--help" | "-h" => {
                println!("{USAGE}");
                return Ok(());
            }
            f if f.starts_with('-') => return Err(format!("unknown flag '{f}'\n{USAGE}")),
            p => list = Some(PathBuf::from(p)),
        }
    }
    let list = list.ok_or_else(|| format!("missing <list.res>\n{USAGE}"))?;
    let kind = kind
        .or_else(|| WptKind::of_list(&list))
        .ok_or("cannot tell the list's kind from its directory: pass --kind")?;
    let text = std::fs::read_to_string(&list).map_err(|e| format!("{}: {e}", list.display()))?;
    let urls = parse_list(&text);
    let out = out.unwrap_or_else(|| {
        let stem = list
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("results");
        PathBuf::from(format!("tests/wpt/results/{}/{stem}.json", kind.as_str()))
    });

    let _server = if serve {
        let dir = wpt_dir
            .or_else(|| std::env::var_os("WPT_DIR").map(PathBuf::from))
            .unwrap_or_else(|| PathBuf::from("target/wpt"));
        // E102-M5: the children trust the server's test CA (https:// tests).
        std::env::set_var("STARFISH_WPT_CA", dir.join("tools/certs/cacert.pem"));
        Some(serve::WptServer::start(
            &dir,
            &harness::aliases(),
            port_offset,
        )?)
    } else {
        None
    };

    let opts = RunOptions { timeout };
    let results = run_parallel(&urls, jobs.max(1), |url| {
        // Run against the moved ports; record the list's URL.
        let at = serve::shift_port(url, port_offset);
        let mut r = match kind {
            WptKind::Testharness | WptKind::Testdriver => harness::run_one(&at, kind, &opts),
            WptKind::Reftest => reftest::run_one(&at, &opts),
            WptKind::Crashtest => crashtest::run_one(&at, &opts),
        };
        r.url = url.to_string();
        for t in &mut r.subtests {
            t.name = serve::unshift_ports(&t.name, port_offset);
        }
        r
    });
    write_results(&out, &results)?;
    let pass = results
        .iter()
        .filter(|r| r.outcome == WptOutcome::Pass)
        .count();
    println!(
        "{}: {pass}/{} pass → {}",
        list.display(),
        results.len(),
        out.display()
    );
    Ok(())
}

/// `f` over `urls` on `jobs` threads, results in list order.
fn run_parallel(
    urls: &[String],
    jobs: usize,
    f: impl Fn(&str) -> TestResult + Sync,
) -> Vec<TestResult> {
    let next = AtomicUsize::new(0);
    let done = Mutex::new(Vec::with_capacity(urls.len()));
    std::thread::scope(|s| {
        for _ in 0..jobs.min(urls.len()) {
            s.spawn(|| loop {
                let i = next.fetch_add(1, Ordering::Relaxed);
                let Some(url) = urls.get(i) else { break };
                let r = f(url);
                done.lock().unwrap_or_else(|e| e.into_inner()).push((i, r));
            });
        }
    });
    let mut done = done.into_inner().unwrap_or_else(|e| e.into_inner());
    done.sort_by_key(|(i, _)| *i);
    done.into_iter().map(|(_, r)| r).collect()
}

#[cfg(test)]
mod e97_tests {
    use super::*;

    #[test]
    fn list_skips_comments_and_blanks() {
        let text = "# from bwikbs/starfish bfb7295\n\
                    http://web-platform.test:8000/a.html\n\
                    # [auto-fail] http://web-platform.test:8000/b.html\n\
                    \n  http://web-platform.test:8000/c.html  \n";
        assert_eq!(
            parse_list(text),
            [
                "http://web-platform.test:8000/a.html",
                "http://web-platform.test:8000/c.html"
            ]
        );
    }

    #[test]
    fn kind_from_list_directory() {
        let k = |p: &str| WptKind::of_list(Path::new(p));
        assert_eq!(k("tests/wpt/lists/reftest/x.res"), Some(WptKind::Reftest));
        assert_eq!(
            k("tool/wpt/testharness_lists/x.res"),
            Some(WptKind::Testharness)
        );
        assert_eq!(k("crashtest/x.res"), Some(WptKind::Crashtest));
        assert_eq!(k("x.res"), None);
    }

    #[test]
    fn results_json_round_trips() {
        let results = vec![
            TestResult {
                url: "http://web-platform.test:8000/dom/a.html".into(),
                kind: WptKind::Testharness,
                outcome: WptOutcome::Fail,
                subtests: vec![
                    Subtest {
                        name: "one".into(),
                        pass: true,
                        message: None,
                    },
                    Subtest {
                        name: "two \"q\"".into(),
                        pass: false,
                        message: Some("x != y".into()),
                    },
                ],
                ms: 42,
            },
            TestResult {
                url: "http://web-platform.test:8000/css/b.html".into(),
                kind: WptKind::Reftest,
                outcome: WptOutcome::Timeout,
                subtests: vec![],
                ms: 20000,
            },
        ];
        let json = results_to_json(&results);
        assert!(json.contains("\"outcome\": \"timeout\""));
        assert_eq!(results_from_json(&json).unwrap(), results);
        assert!(results_from_json("[{\"url\":\"u\"}]").is_err());
    }

    #[test]
    fn child_exit_timeout_and_crash() {
        let sh = |script: &str, ms: u64| {
            let mut c = Command::new("sh");
            c.args(["-c", script]);
            run_command(c, Duration::from_millis(ms))
        };
        let r = sh("echo out; echo err >&2; exit 3", 5000);
        assert_eq!((r.stdout.as_str(), r.status), ("out\n", Some(3)));
        assert!(!r.timed_out);
        let r = sh("exec sleep 5", 100);
        assert!(r.timed_out && r.status.is_none() && r.ms < 4000);
        let r = sh("kill -SEGV $$", 5000);
        assert!(!r.timed_out && r.status.is_none());
    }

    #[test]
    fn port_offset_moves_fixed_ports_only() {
        let s = |u: &str| serve::shift_port(u, 100);
        assert_eq!(
            s("http://web-platform.test:8000/a.html?x#y"),
            "http://web-platform.test:8100/a.html?x#y"
        );
        assert_eq!(
            s("https://www.web-platform.test:8443/b"),
            "https://www.web-platform.test:8543/b"
        );
        assert_eq!(
            s("https://web-platform.test:9000/c"),
            "https://web-platform.test:9100/c"
        );
        assert_eq!(s("http://example.com:8080/d"), "http://example.com:8080/d");
        assert_eq!(
            serve::shift_port("http://web-platform.test:8000/a", 0),
            "http://web-platform.test:8000/a"
        );
        assert_eq!(
            serve::unshift_ports("Allow .test:8100, https://a:8543/x, :1", 100),
            "Allow .test:8000, https://a:8443/x, :1"
        );
    }

    #[test]
    fn parallel_keeps_list_order() {
        let urls: Vec<String> = (0..20).map(|i| i.to_string()).collect();
        let r = run_parallel(&urls, 3, |u| TestResult {
            url: u.into(),
            kind: WptKind::Crashtest,
            outcome: WptOutcome::Pass,
            subtests: vec![],
            ms: 0,
        });
        assert_eq!(r.iter().map(|r| r.url.clone()).collect::<Vec<_>>(), urls);
    }
}
