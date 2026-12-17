//! E104-M2: `starfish bench --memory` — resident memory and what the page
//! holds, by subsystem.

use starfish_paint::Page;

/// A `kB` line of `/proc/self/status` (`VmRSS:`, `VmHWM:` — the peak), in
/// kB; `None` where there is no such file (not Linux).
pub fn status(key: &str) -> Option<u64> {
    let status = std::fs::read_to_string("/proc/self/status").ok()?;
    let line = status.lines().find(|l| l.starts_with(key))?;
    line.split_whitespace().nth(1)?.parse().ok()
}

/// The lines of the report: the resident memory at each phase of the run
/// (`rss`, kB) and at its peak, then every non-zero entry of `entries`
/// (bytes), largest first, and their sum.
pub fn report(rss: &[(&str, Option<u64>)], mut entries: Vec<(String, usize)>) -> Vec<String> {
    let mb = |kb: Option<u64>| kb.map_or("n/a".into(), |kb| format!("{:.1}", kb as f64 / 1024.0));
    let mut out = vec![String::new(), "resident memory".to_string()];
    out.extend(rss.iter().map(|(name, kb)| format!("  {name:<36}{:>8} MB", mb(*kb))));
    out.push("held after the last frame (estimates)".to_string());
    entries.retain(|e| e.1 > 0);
    entries.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
    let line = |name: &str, bytes: usize| format!("  {name:<36}{:8.1} MB", bytes as f64 / (1 << 20) as f64);
    out.extend(entries.iter().map(|(name, bytes)| line(name, *bytes)));
    out.push(line("total", entries.iter().map(|e| e.1).sum()));
    out
}

/// Print the report of `page` after its last frame. `held` is what the
/// caller itself keeps (bytes): `bench` owns the frames the page rendered
/// into, as a window does.
pub fn print(page: &Page, mut rss: Vec<(&str, Option<u64>)>, held: usize) {
    rss.push(("at the end", status("VmRSS:")));
    rss.push(("peak", status("VmHWM:")));
    let mut entries = page.memory();
    entries.push(("bench: frames it holds".to_string(), held));
    for line in report(&rss, entries) {
        println!("{line}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_report_lists_entries_largest_first_and_skips_empty_ones() {
        let entries = vec![("dom: nodes".to_string(), 1 << 20), ("js: document".into(), 0), ("fonts: glyph cache".into(), 3 << 20)];
        let lines = report(&[("after load", Some(2048)), ("peak", None)], entries);
        let text = lines.join("\n");
        assert!(text.contains("after load                               2.0 MB"), "{text}");
        assert!(text.contains("peak                                     n/a MB"), "{text}");
        assert!(!text.contains("js: document"), "{text}");
        let at = |name: &str| lines.iter().position(|l| l.contains(name)).unwrap();
        assert!(at("fonts: glyph cache") < at("dom: nodes"));
        assert!(lines.last().unwrap().ends_with("     4.0 MB"), "{text}");
    }

    #[test]
    #[cfg(target_os = "linux")]
    fn linux_reports_its_peak_resident_memory() {
        assert!(status("VmHWM:").unwrap() >= status("VmRSS:").unwrap() / 2);
        assert_eq!(status("NoSuchKey:"), None);
    }
}
