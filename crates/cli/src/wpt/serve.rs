//! `wpt serve` for the length of a run (E97-M1): started in a WPT checkout,
//! healthy once `http://web-platform.test:8000/` answers, killed (its whole
//! process group — it forks one server per port) when dropped.

use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

/// How long `wpt serve` may take to come up (it builds its MANIFEST-free
/// routes and forks per-port servers; slow on a loaded machine).
const STARTUP: Duration = Duration::from_secs(120);

/// A running `wpt serve`.
pub struct WptServer {
    child: Child,
    /// Alias files and the server log.
    dir: PathBuf,
}

impl WptServer {
    /// Start `python3 wpt serve` in `wpt_dir`. Each `(url_path, contents)` of
    /// `aliases` replaces that file of the checkout (e.g. our own
    /// `/resources/testharnessreport.js`, through `--alias_file`).
    pub fn start(wpt_dir: &Path, aliases: &[(&str, &str)]) -> Result<Self, String> {
        if !wpt_dir.join("wpt").is_file() {
            return Err(format!(
                "no WPT checkout at {} (run tools/wpt/fetch.sh or pass --wpt-dir / WPT_DIR)",
                wpt_dir.display()
            ));
        }
        if port_open(8000) {
            return Err("port 8000 is in use: stop the other server or pass --no-serve".into());
        }
        let dir = std::env::temp_dir().join(format!("starfish-wpt-{}", std::process::id()));
        std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        let mut cmd = Command::new("python3");
        cmd.arg("wpt").arg("serve");
        if !aliases.is_empty() {
            let mut lines = String::new();
            for (i, (url_path, contents)) in aliases.iter().enumerate() {
                // One directory per alias: the alias maps `url_path` to the file
                // of the same name in that directory.
                let name = url_path.rsplit('/').next().unwrap_or("file");
                let sub = dir.join(format!("alias{i}"));
                std::fs::create_dir_all(&sub).map_err(|e| e.to_string())?;
                std::fs::write(sub.join(name), contents).map_err(|e| e.to_string())?;
                lines += &format!("{url_path}, {}\n", sub.display());
            }
            let file = dir.join("aliases.txt");
            std::fs::write(&file, lines).map_err(|e| e.to_string())?;
            cmd.arg("--alias_file").arg(file);
        }
        let log = std::fs::File::create(dir.join("serve.log")).map_err(|e| e.to_string())?;
        let err = log.try_clone().map_err(|e| e.to_string())?;
        let child = {
            use std::os::unix::process::CommandExt;
            cmd.current_dir(wpt_dir)
                .stdin(Stdio::null())
                .stdout(log)
                .stderr(err)
                .process_group(0)
                .spawn()
                .map_err(|e| format!("python3 wpt serve: {e}"))?
        };
        let mut server = WptServer { child, dir };
        let start = Instant::now();
        loop {
            if let Ok(Some(st)) = server.child.try_wait() {
                return Err(format!(
                    "wpt serve exited ({st}); log: {}",
                    server.log().display()
                ));
            }
            if port_open(8000) {
                return Ok(server);
            }
            if start.elapsed() > STARTUP {
                return Err(format!(
                    "wpt serve did not come up; log: {}",
                    server.log().display()
                ));
            }
            std::thread::sleep(Duration::from_millis(200));
        }
    }

    /// The server's log file.
    pub fn log(&self) -> PathBuf {
        self.dir.join("serve.log")
    }
}

impl Drop for WptServer {
    fn drop(&mut self) {
        // The whole group: `wpt serve` leaves its per-port servers running if
        // only the parent dies.
        let pgid = format!("-{}", self.child.id());
        let _ = Command::new("kill").args(["-TERM", "--", &pgid]).status();
        let _ = self.child.wait();
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn port_open(port: u16) -> bool {
    TcpStream::connect_timeout(&([127, 0, 0, 1], port).into(), Duration::from_millis(200)).is_ok()
}
