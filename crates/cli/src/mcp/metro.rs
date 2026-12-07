//! The Metro `iosway mcp` starts when none is running, with its output kept.

use std::collections::VecDeque;
use std::io::{BufRead, BufReader, Read};
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use iosway_core::{metro, Error, Result};

use crate::platform;

/// How many output lines are kept.
const RING: usize = 2000;
/// How long a new Metro gets to answer on its port.
const START_WAIT: Duration = Duration::from_secs(60);
/// How many output lines the error shows when it doesn't.
const SHOWN_ON_FAILURE: usize = 20;

/// Whose Metro answers on the port.
pub enum MetroState {
    /// Started here; stopped when dropped.
    Ours(OwnedMetro),
    /// Already running (the user's own); never stopped here, its output isn't ours.
    Theirs,
}

/// A Metro this process started: its process tree and its last output lines
/// (stdout and stderr together). Dropping it ends the tree.
pub struct OwnedMetro {
    tree: platform::Tree,
    lines: Arc<Mutex<Ring>>,
    port: u16,
}

impl OwnedMetro {
    /// `Theirs` when something already answers as Metro on `port`; else starts
    /// `npx expo start [--dev-client] --port <port>` in `root` (`--dev-client` as
    /// `metro::expo_start_command` decides). No `CI=1`: it turns off Metro's file
    /// watching, so the agent's edits would never reach the app. Expo doesn't
    /// prompt anyway: stdin is null and the output is piped.
    pub async fn ensure(root: &Path, port: u16) -> Result<MetroState> {
        if metro::metro_running(port).await {
            return Ok(MetroState::Theirs);
        }
        let mut cmd = platform::npx();
        cmd.args(["expo", "start"]);
        if metro::has_dev_client(root) {
            cmd.arg("--dev-client");
        }
        cmd.arg("--port").arg(port.to_string()).current_dir(root);
        Ok(MetroState::Ours(Self::spawn(cmd, port).await?))
    }

    /// Starts `cmd` (stdin null, output kept) and waits up to 60 s for Metro to
    /// answer on `port`. If it exits or doesn't answer by then, the tree is
    /// ended and the error holds its last 20 output lines.
    pub async fn spawn(mut cmd: Command, port: u16) -> Result<OwnedMetro> {
        cmd.stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut tree = platform::spawn_tree(&mut cmd)
            .map_err(|e| Error::Other(format!("Couldn't start Metro: {e}")))?;
        let lines = Arc::new(Mutex::new(Ring::default()));
        let mut readers = Vec::new();
        if let Some(out) = tree.child.stdout.take() {
            readers.push(keep_lines(out, &lines));
        }
        if let Some(err) = tree.child.stderr.take() {
            readers.push(keep_lines(err, &lines));
        }
        let mut m = OwnedMetro { tree, lines, port };
        let until = Instant::now() + START_WAIT;
        loop {
            if metro::metro_running(port).await {
                return Ok(m);
            }
            let exited = matches!(m.tree.child.try_wait(), Ok(Some(_)));
            if exited || Instant::now() >= until {
                m.tree.kill();
                for r in readers {
                    let _ = r.join();
                }
                let why = if exited {
                    format!("Metro exited before it answered on port {port}.")
                } else {
                    format!("Metro didn't answer on port {port} within 60 s.")
                };
                let (all, _) = m.lines_since(0);
                let tail = &all[all.len().saturating_sub(SHOWN_ON_FAILURE)..];
                return Err(Error::Other(format!(
                    "{why} Its last output:\n{}",
                    tail.join("\n")
                )));
            }
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
    }

    /// The output lines after `cursor` (0 for all that are still kept), and the
    /// cursor to pass next time.
    pub fn lines_since(&self, cursor: usize) -> (Vec<String>, usize) {
        self.lines.lock().unwrap().since(cursor)
    }

    /// The port it answers on.
    pub fn port(&self) -> u16 {
        self.port
    }

    /// Ends Metro's whole process tree (as dropping it does).
    pub fn stop(mut self) {
        self.tree.kill();
    }
}

/// Reads `r` line by line into `lines`, on its own thread, until it closes.
fn keep_lines(r: impl Read + Send + 'static, lines: &Arc<Mutex<Ring>>) -> JoinHandle<()> {
    let lines = Arc::clone(lines);
    std::thread::spawn(move || {
        let mut r = BufReader::new(r);
        let mut buf = Vec::new();
        while matches!(r.read_until(b'\n', &mut buf), Ok(n) if n > 0) {
            let line = String::from_utf8_lossy(&buf);
            lines
                .lock()
                .unwrap()
                .push(line.trim_end_matches(['\r', '\n']).to_string());
            buf.clear();
        }
    })
}

/// The last [`RING`] lines, numbered from 0 since the start (also the
/// native log buffer in `tools.rs`).
#[derive(Default)]
pub(super) struct Ring {
    lines: VecDeque<String>,
    /// The number the next line gets.
    next: usize,
}

impl Ring {
    pub(super) fn push(&mut self, line: String) {
        if self.lines.len() == RING {
            self.lines.pop_front();
        }
        self.lines.push_back(line);
        self.next += 1;
    }

    pub(super) fn since(&self, cursor: usize) -> (Vec<String>, usize) {
        let first = self.next - self.lines.len();
        let skip = cursor.saturating_sub(first);
        (self.lines.iter().skip(skip).cloned().collect(), self.next)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::{TcpListener, TcpStream};
    use std::path::PathBuf;

    /// A port nothing listens on (never 8081 or 7878).
    fn free_port() -> u16 {
        loop {
            let port = TcpListener::bind("127.0.0.1:0")
                .unwrap()
                .local_addr()
                .unwrap()
                .port();
            if port != 8081 && port != 7878 {
                return port;
            }
        }
    }

    /// A fake Metro: prints its pid on stdout and a line on stderr, then
    /// answers `/status` like Metro on the port in argv[2].
    fn fake_metro(dir: &Path) -> PathBuf {
        let js = dir.join("metro.js");
        std::fs::write(
            &js,
            r#"console.log("pid " + process.pid);
console.error("warming up");
require("http")
  .createServer((_, res) => res.end("packager-status:running"))
  .listen(Number(process.argv[2]), "127.0.0.1");
"#,
        )
        .unwrap();
        js
    }

    fn node(js: &Path, port: u16) -> Command {
        let mut cmd = Command::new("node");
        cmd.arg(js).arg(port.to_string());
        cmd
    }

    /// Through a shell that stays as the parent, so there's a tree to end.
    fn node_in_shell(js: &Path, port: u16) -> Command {
        let mut cmd = if cfg!(windows) {
            let mut c = Command::new("cmd");
            c.arg("/c").arg("node");
            c
        } else {
            let mut c = Command::new("sh");
            c.args(["-c", r#"node "$0" "$1"; exit 0"#]);
            c
        };
        cmd.arg(js).arg(port.to_string());
        cmd
    }

    /// The lines seen so far, waiting up to 5 s for at least `n`.
    fn wait_lines(m: &OwnedMetro, n: usize) -> (Vec<String>, usize) {
        let until = Instant::now() + Duration::from_secs(5);
        loop {
            let got = m.lines_since(0);
            if got.0.len() >= n || Instant::now() > until {
                return got;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    fn eventually(what: &str, mut ok: impl FnMut() -> bool) {
        let until = Instant::now() + Duration::from_secs(5);
        while !ok() {
            assert!(Instant::now() < until, "{what}");
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    #[tokio::test]
    async fn keeps_the_output_and_gives_each_line_once() {
        let dir = tempfile::tempdir().unwrap();
        let port = free_port();
        let m = OwnedMetro::spawn(node(&fake_metro(dir.path()), port), port)
            .await
            .unwrap();
        let (mut lines, cursor) = wait_lines(&m, 2);
        lines.sort();
        assert_eq!(lines.len(), 2, "{lines:?}");
        assert!(lines[0].starts_with("pid "), "{lines:?}");
        assert_eq!(lines[1], "warming up");
        assert_eq!(cursor, 2);
        assert_eq!(m.lines_since(cursor), (vec![], 2));
        assert_eq!(m.port(), port);
        m.stop();
    }

    #[tokio::test]
    async fn uses_a_metro_that_already_runs() {
        let dir = tempfile::tempdir().unwrap();
        let port = free_port();
        let mut theirs = node(&fake_metro(dir.path()), port)
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .unwrap();
        let up = Instant::now() + Duration::from_secs(10);
        while !metro::metro_running(port).await {
            assert!(Instant::now() < up, "the fake Metro didn't start");
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        let state = OwnedMetro::ensure(dir.path(), port).await.unwrap();
        assert!(matches!(state, MetroState::Theirs));
        drop(state);
        // Still theirs, still running.
        assert!(metro::metro_running(port).await);
        let _ = theirs.kill();
        let _ = theirs.wait();
    }

    #[tokio::test]
    async fn stop_ends_the_whole_tree_and_frees_the_port() {
        let dir = tempfile::tempdir().unwrap();
        let port = free_port();
        let m = OwnedMetro::spawn(node_in_shell(&fake_metro(dir.path()), port), port)
            .await
            .unwrap();
        let (lines, _) = wait_lines(&m, 2);
        let pid: u32 = lines
            .iter()
            .find_map(|l| l.strip_prefix("pid "))
            .expect("node's pid")
            .trim()
            .parse()
            .unwrap();
        assert!(platform::pid_alive(pid));
        m.stop();
        eventually("node outlived stop", || !platform::pid_alive(pid));
        eventually("the port stayed taken", || {
            TcpStream::connect(("127.0.0.1", port)).is_err()
        });
        assert!(!metro::metro_running(port).await);
    }

    #[tokio::test]
    async fn an_early_exit_says_why() {
        let mut cmd = Command::new("node");
        cmd.args(["-e", "console.error('Port is taken'); process.exit(1)"]);
        let err = match OwnedMetro::spawn(cmd, free_port()).await {
            Ok(_) => panic!("it exited, so it can't be running"),
            Err(e) => e.to_string(),
        };
        assert!(err.contains("Port is taken"), "{err}");
    }

    #[test]
    fn the_ring_keeps_the_last_lines() {
        let mut ring = Ring::default();
        for i in 0..RING + 5 {
            ring.push(format!("{i}"));
        }
        let (lines, cursor) = ring.since(0);
        assert_eq!(lines.len(), RING);
        assert_eq!(lines[0], "5");
        assert_eq!(cursor, RING + 5);
        let (lines, _) = ring.since(RING + 3);
        assert_eq!(lines, ["2003", "2004"]);
    }
}
