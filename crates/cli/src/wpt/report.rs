//! `starfish wpt report` (E97-M4): pass rates per area and kind as a markdown
//! table, and regressions against a baseline run.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};

use super::{read_results, TestResult, WptKind, WptOutcome};

/// A result with its area: the stem of the result file it came from
/// (`tests/wpt/results/testharness/dom_basic.json` → `dom_basic`).
type AreaResult = (String, TestResult);

/// `starfish wpt report <results.json|dir>... [--baseline <results.json|dir>]`.
pub fn run(args: Vec<String>) -> Result<(), String> {
    let (mut paths, mut baseline) = (Vec::new(), None);
    let mut it = args.into_iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--baseline" => {
                baseline = Some(PathBuf::from(it.next().ok_or("--baseline needs a value")?))
            }
            "--help" | "-h" => {
                println!("{}", super::USAGE);
                return Ok(());
            }
            f if f.starts_with('-') => return Err(format!("unknown flag '{f}'\n{}", super::USAGE)),
            p => paths.push(PathBuf::from(p)),
        }
    }
    if paths.is_empty() {
        return Err(format!("missing <results.json|dir>\n{}", super::USAGE));
    }
    let now = load(&paths)?;
    print!("{}", table(&now));
    let Some(baseline) = baseline else {
        return Ok(());
    };
    let regs = regressions(&load(std::slice::from_ref(&baseline))?, &now);
    if regs.is_empty() {
        println!("\nNo regressions against {}.", baseline.display());
        return Ok(());
    }
    println!("\n## Regressions ({})\n", regs.len());
    for r in &regs {
        println!("- {r}");
    }
    Err(format!(
        "{} regression(s) against {}",
        regs.len(),
        baseline.display()
    ))
}

/// Every result in `paths`; directories are walked for `*.json`.
fn load(paths: &[PathBuf]) -> Result<Vec<AreaResult>, String> {
    let mut files = Vec::new();
    for p in paths {
        json_files(p, &mut files)?;
    }
    let mut out = Vec::new();
    for f in files {
        let area = f.file_stem().map(|s| s.to_string_lossy().into_owned());
        let area = area.unwrap_or_default();
        out.extend(read_results(&f)?.into_iter().map(|r| (area.clone(), r)));
    }
    Ok(out)
}

fn json_files(path: &Path, out: &mut Vec<PathBuf>) -> Result<(), String> {
    if !path.is_dir() {
        out.push(path.to_path_buf());
        return Ok(());
    }
    let err = |e: std::io::Error| format!("{}: {e}", path.display());
    let mut entries: Vec<PathBuf> = std::fs::read_dir(path)
        .map_err(err)?
        .map(|e| e.map(|e| e.path()).map_err(err))
        .collect::<Result<_, _>>()?;
    entries.sort();
    for e in entries {
        if e.is_dir() {
            json_files(&e, out)?;
        } else if e.extension().is_some_and(|x| x == "json") {
            out.push(e);
        }
    }
    Ok(())
}

/// pass / total of tests and of testharness subtests.
#[derive(Default, Clone, Copy)]
struct Tally {
    pass: usize,
    total: usize,
    sub_pass: usize,
    sub_total: usize,
}

impl Tally {
    fn add(&mut self, r: &TestResult) {
        self.pass += (r.outcome == WptOutcome::Pass) as usize;
        self.total += 1;
        self.sub_pass += r.subtests.iter().filter(|s| s.pass).count();
        self.sub_total += r.subtests.len();
    }

    fn row(&self, area: &str, kind: &str) -> String {
        let pct = 100.0 * self.pass as f64 / self.total.max(1) as f64;
        let subs = if self.sub_total > 0 {
            format!("{}/{}", self.sub_pass, self.sub_total)
        } else {
            "–".into()
        };
        format!(
            "| {area} | {kind} | {}/{} | {pct:.1}% | {subs} |\n",
            self.pass, self.total
        )
    }
}

/// The markdown table: one row per (kind, area), a total per kind, a total.
fn table(results: &[AreaResult]) -> String {
    let mut by_area: BTreeMap<(WptKind, &str), Tally> = BTreeMap::new();
    let mut by_kind: BTreeMap<WptKind, Tally> = BTreeMap::new();
    let mut all = Tally::default();
    for (area, r) in results {
        by_area.entry((r.kind, area)).or_default().add(r);
        by_kind.entry(r.kind).or_default().add(r);
        all.add(r);
    }
    let mut s = String::from("| Area | Kind | Pass | Rate | Subtests |\n|---|---|---|---|---|\n");
    for ((kind, area), t) in &by_area {
        s += &t.row(area, kind.as_str());
    }
    for (kind, t) in &by_kind {
        s += &t.row("**total**", kind.as_str());
    }
    s += &all.row("**total**", "all");
    s
}

/// What passed in `baseline` and does not now, per URL in both runs: the
/// test's outcome, and each testharness subtest that passed (a subtest that
/// is now missing — e.g. the test crashed — counts).
fn regressions(baseline: &[AreaResult], now: &[AreaResult]) -> Vec<String> {
    let now: HashMap<&str, &TestResult> = now.iter().map(|(_, r)| (r.url.as_str(), r)).collect();
    let mut out = Vec::new();
    for (_, b) in baseline {
        // A URL the current run did not cover is not a regression.
        let Some(n) = now.get(b.url.as_str()) else {
            continue;
        };
        if b.outcome == WptOutcome::Pass && n.outcome != WptOutcome::Pass {
            out.push(format!("{}: pass → {}", b.url, n.outcome.as_str()));
        }
        for s in b.subtests.iter().filter(|s| s.pass) {
            let state = match n.subtests.iter().find(|t| t.name == s.name) {
                Some(t) if t.pass => continue,
                Some(_) => "fail",
                None => "missing",
            };
            out.push(format!("{} › {}: pass → {state}", b.url, s.name));
        }
    }
    out
}

#[cfg(test)]
mod e97_tests {
    use super::super::{write_results, Subtest};
    use super::*;

    fn result(url: &str, kind: WptKind, outcome: WptOutcome, subs: &[(&str, bool)]) -> TestResult {
        TestResult {
            url: url.into(),
            kind,
            outcome,
            subtests: subs
                .iter()
                .map(|&(name, pass)| Subtest {
                    name: name.into(),
                    pass,
                    message: None,
                })
                .collect(),
            ms: 1,
        }
    }

    fn area(a: &str, r: TestResult) -> AreaResult {
        (a.into(), r)
    }

    #[test]
    fn table_per_area_and_kind() {
        use WptKind::*;
        use WptOutcome::*;
        let rs = [
            area(
                "dom_basic",
                result("a", Testharness, Pass, &[("x", true), ("y", true)]),
            ),
            area(
                "dom_basic",
                result("b", Testharness, Fail, &[("x", true), ("y", false)]),
            ),
            area("css_CSS2", result("c", Crashtest, Pass, &[])),
            area("css_CSS2", result("d", Crashtest, Crash, &[])),
            area("css_CSS2", result("e", Crashtest, Pass, &[])),
        ];
        assert_eq!(
            table(&rs),
            "| Area | Kind | Pass | Rate | Subtests |\n\
             |---|---|---|---|---|\n\
             | dom_basic | testharness | 1/2 | 50.0% | 3/4 |\n\
             | css_CSS2 | crashtest | 2/3 | 66.7% | – |\n\
             | **total** | testharness | 1/2 | 50.0% | 3/4 |\n\
             | **total** | crashtest | 2/3 | 66.7% | – |\n\
             | **total** | all | 3/5 | 60.0% | 3/4 |\n"
        );
    }

    #[test]
    fn regressions_by_url_and_subtest() {
        use WptKind::*;
        use WptOutcome::*;
        let base = [
            area("l", result("a", Crashtest, Pass, &[])),
            area(
                "l",
                result(
                    "b",
                    Testharness,
                    Fail,
                    &[("x", true), ("y", false), ("z", true)],
                ),
            ),
            area("l", result("c", Crashtest, Fail, &[])),
            area("l", result("gone", Crashtest, Pass, &[])),
        ];
        let now = [
            area("l", result("a", Crashtest, Timeout, &[])),
            area(
                "l",
                result("b", Testharness, Fail, &[("x", false), ("y", true)]),
            ),
            area("l", result("c", Crashtest, Crash, &[])),
        ];
        assert_eq!(
            regressions(&base, &now),
            [
                "a: pass → timeout",
                "b › x: pass → fail",
                "b › z: pass → missing"
            ]
        );
        assert!(regressions(&base, &base).is_empty());
    }

    #[test]
    fn run_exits_err_on_regression_only() {
        use WptOutcome::*;
        let dir = std::env::temp_dir().join(format!("starfish-e97-m4-{}", std::process::id()));
        let r = |o| [result("u", WptKind::Reftest, o, &[])];
        write_results(&dir.join("base/reftest/l.json"), &r(Pass)).unwrap();
        write_results(&dir.join("good/reftest/l.json"), &r(Pass)).unwrap();
        write_results(&dir.join("bad/l.json"), &r(Fail)).unwrap();
        let s = |p: &str| dir.join(p).to_string_lossy().into_owned();
        let run_with = |now: &str| run(vec![s(now), "--baseline".into(), s("base")]);
        assert_eq!(run_with("good"), Ok(()));
        let err = run_with("bad").unwrap_err();
        assert!(err.starts_with("1 regression(s)"), "{err}");
        assert_eq!(run(vec![s("bad")]), Ok(()));
        assert!(run(vec![s("missing")]).is_err());
        assert!(run(vec![]).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
