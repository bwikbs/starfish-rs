//! `wpt serve` for the length of a run (E97-M1): started in a WPT checkout
//! (its `tools.serve` directly — the `./wpt` launcher wants a pip-enabled venv),
//! healthy once `http://web-platform.test:8000/` answers, killed (its whole
//! process group — it forks one server per port) when dropped.

use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

/// `wpt serve` without the `./wpt` launcher: run from the checkout, with its
/// vendored third-party packages on the path.
const SERVE: &str = "import os, sys; sys.path.insert(0, os.getcwd()); \
                     from tools import localpaths; from tools.serve import serve; \
                     sys.exit(serve.main())";

/// How long `wpt serve` may take to come up (it builds its MANIFEST-free
/// routes and forks per-port servers; slow on a loaded machine).
const STARTUP: Duration = Duration::from_secs(120);

/// A running `wpt serve`.
pub struct WptServer {
    child: Child,
    /// Alias files and the server log.
    dir: PathBuf,
    /// The main HTTP port.
    http: u16,
}

impl WptServer {
    /// Start `python3 wpt serve` in `wpt_dir`. Each `(url_path, contents)` of
    /// `aliases` replaces that file of the checkout (e.g. our own
    /// `/resources/testharnessreport.js`, through `--alias_file`). A non-zero
    /// `port_offset` moves every fixed port by it (`--config`), so the server
    /// can run beside another `wpt serve` on a shared machine.
    pub fn start(
        wpt_dir: &Path,
        aliases: &[(&str, &str)],
        port_offset: u16,
    ) -> Result<Self, String> {
        let http = 8000 + port_offset;
        if !wpt_dir.join("tools/serve/serve.py").is_file() {
            return Err(format!(
                "no WPT checkout at {} (run tools/wpt/fetch.sh or pass --wpt-dir / WPT_DIR)",
                wpt_dir.display()
            ));
        }
        if port_open(http) {
            return Err(format!(
                "port {http} is in use: stop the other server, pass --port-offset N or --no-serve"
            ));
        }
        let dir = std::env::temp_dir().join(format!("starfish-wpt-{}", std::process::id()));
        std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        let mut cmd = Command::new("python3");
        cmd.arg("-c").arg(SERVE);
        // E102: always our ports, so the ws server's port is known and the
        // start-up can wait for it as well (tests run in its first second
        // were refused).
        let file = dir.join("ports.json");
        std::fs::write(&file, ports_config(port_offset)).map_err(|e| e.to_string())?;
        cmd.arg("--config").arg(file);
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
        let mut server = WptServer { child, dir, http };
        let start = Instant::now();
        loop {
            if let Ok(Some(st)) = server.child.try_wait() {
                return Err(format!("wpt serve exited ({st}):\n{}", server.log_tail()));
            }
            if ports_waited_for(http).into_iter().all(port_open) {
                return Ok(server);
            }
            if start.elapsed() > STARTUP {
                return Err(format!("wpt serve did not come up:\n{}", server.log_tail()));
            }
            std::thread::sleep(Duration::from_millis(200));
        }
    }

    /// The last lines of the server's log (it is removed with the server).
    fn log_tail(&self) -> String {
        let log = std::fs::read_to_string(self.dir.join("serve.log")).unwrap_or_default();
        let lines: Vec<&str> = log.lines().collect();
        lines[lines.len().saturating_sub(15)..].join("\n")
    }
}

impl Drop for WptServer {
    fn drop(&mut self) {
        // The whole group: `wpt serve` leaves its per-port servers running if
        // only the parent dies.
        let pgid = format!("-{}", self.child.id());
        let _ = Command::new("kill")
            .args(["-TERM", "--", &pgid])
            .stderr(Stdio::null())
            .status();
        let _ = self.child.wait();
        // The per-port servers exit after the parent: wait (bounded) until the
        // port is free, so the next list's server can start on it.
        let start = Instant::now();
        let busy = || ports_waited_for(self.http).into_iter().any(port_open);
        while busy() && start.elapsed() < Duration::from_secs(30) {
            std::thread::sleep(Duration::from_millis(100));
        }
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// E97: `wpt serve`'s default fixed ports, moved by `offset` (the `auto`
/// ones are picked free by the server; E102: `ws` is fixed at 8001). Keep in step with `shift_port`.
fn ports_config(offset: u16) -> String {
    let p = |port: u16| port + offset;
    format!(
        r#"{{"ports": {{"http": [{}, "auto"], "http-local": ["auto"], "http-public": ["auto"],
 "https": [{}, {}], "https-local": ["auto"], "https-public": ["auto"], "ws": [{}],
 "wss": ["auto"], "webtransport-h3": ["auto"], "dns": [{}], "h2": [{}]}}}}"#,
        p(8000),
        p(8443),
        p(8444),
        p(8001),
        p(8053),
        p(9000)
    )
}

/// A test URL (`…:8000/…`, `:8443`, `:8444`, `:9000`) for a server whose
/// fixed ports are moved by `offset`.
pub fn shift_port(url: &str, offset: u16) -> String {
    match starfish_net::Url::parse(url) {
        Ok(mut u) if offset != 0 => {
            if let Some(port) = u.port().filter(|p| FIXED_PORTS.contains(p)) {
                let _ = u.set_port(Some(port + offset));
            }
            u.to_string()
        }
        _ => url.to_string(),
    }
}

/// The ports a test URL can have and `shift_port` moves.
const FIXED_PORTS: [u16; 4] = [8000, 8443, 8444, 9000];

/// Undo `shift_port` in the name of a subtest that mentions its server, so
/// that a run compares with one on other ports.
pub fn unshift_ports(name: &str, offset: u16) -> String {
    FIXED_PORTS.iter().fold(name.to_string(), |name, port| {
        name.replace(&format!(":{}", port + offset), &format!(":{port}"))
    })
}

/// Those of the servers that tests need from the start: http, ws and both https (E184: a
/// list of https tests was sometimes run before that one listened).
fn ports_waited_for(http: u16) -> [u16; 4] {
    [http, http + 1, http + 443, http + 444]
}

fn port_open(port: u16) -> bool {
    TcpStream::connect_timeout(&([127, 0, 0, 1], port).into(), Duration::from_millis(200)).is_ok()
}
