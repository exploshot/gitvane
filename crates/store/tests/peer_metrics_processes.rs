use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc;

use store::engine::{DEFAULT_COMMIT_LIMITS, Engine};

const CHILD_LINE_LIMIT: std::time::Duration = std::time::Duration::from_secs(300);
const CHILD_ROOT: &str = "GITVANE_TEST_PEER_ROOT";
const CHILD_ROLE: &str = "GITVANE_TEST_PEER_ROLE";
const ANCHOR_ROLE: &str = "anchor";
const TRANSIENT_ROLE: &str = "transient";
const READY_LINE: &str = "ready";
const REPORT_PREFIX: &str = "report:";
const TEST_NAME: &str = "peer_metrics_processes::peers_survive_concurrent_enroll_sweep_retire";
const ANCHOR_COUNT: usize = 4;
const ANCHOR_ROUND_TRIPS: usize = 60;
const TRANSIENT_COUNT: usize = 6;
const TRANSIENT_CYCLES: usize = 15;
const ENGINE_FILE: &str = "peer-metrics-race.redb";

struct ChildGuard {
    child: Child,
    lines: mpsc::Receiver<String>,
}

impl Drop for ChildGuard {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl ChildGuard {
    fn spawn(root: &Path, role: &str) -> Self {
        let mut child = Command::new(std::env::current_exe().expect("test executable"))
            .arg(TEST_NAME)
            .arg("--exact")
            .arg("--nocapture")
            .env(CHILD_ROOT, root)
            .env(CHILD_ROLE, role)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .expect("spawn child");
        let stdout = child.stdout.take().expect("child stdout");
        let (sender, lines) = mpsc::channel();
        std::thread::spawn(move || {
            for line in BufReader::new(stdout).lines().map_while(Result::ok) {
                if sender.send(line).is_err() {
                    return;
                }
            }
        });
        Self { child, lines }
    }

    fn line_with_prefix(&self, prefix: &str) -> String {
        loop {
            let line = self.lines.recv_timeout(CHILD_LINE_LIMIT).expect("child line in time");
            if line.starts_with(prefix) {
                return line;
            }
        }
    }

    fn release(&mut self) {
        self.child.stdin.as_mut().expect("child stdin").write_all(&[1]).expect("signal child");
    }

    fn finish(mut self) -> (usize, usize) {
        let report = self.line_with_prefix(REPORT_PREFIX);
        assert!(self.child.wait().expect("wait").success());
        let (missing, errors) =
            report[REPORT_PREFIX.len()..].split_once(',').expect("report shape");
        (missing.parse().expect("missing count"), errors.parse().expect("error count"))
    }
}

fn announce(line: &str) {
    println!("\n{line}");
    std::io::stdout().flush().expect("flush");
}

fn wait_for_release() {
    let mut signal = [0];
    std::io::stdin().read_exact(&mut signal).expect("release signal");
}

fn engine_path(root: &Path) -> PathBuf {
    root.join(ENGINE_FILE)
}

fn anchor_main(root: &Path) -> (usize, usize) {
    let engine = Engine::open(&engine_path(root), DEFAULT_COMMIT_LIMITS).expect("anchor open");
    let pid = std::process::id();
    announce(READY_LINE);
    wait_for_release();
    let mut missing = 0_usize;
    let mut errors = 0_usize;
    for _ in 0..ANCHOR_ROUND_TRIPS {
        match engine.peer_metrics() {
            Ok(peers) if peers.iter().any(|peer| peer.process_id == pid) => {}
            Ok(_) => missing += 1,
            Err(_) => errors += 1,
        }
    }
    engine.close().expect("anchor close");
    (missing, errors)
}

fn transient_main(root: &Path) -> (usize, usize) {
    announce(READY_LINE);
    wait_for_release();
    let mut missing = 0_usize;
    let mut errors = 0_usize;
    let pid = std::process::id();
    for _ in 0..TRANSIENT_CYCLES {
        let engine = match Engine::open(&engine_path(root), DEFAULT_COMMIT_LIMITS) {
            Ok(engine) => engine,
            Err(_) => {
                errors += 1;
                continue;
            }
        };
        match engine.peer_metrics() {
            Ok(peers) if peers.iter().any(|peer| peer.process_id == pid) => {}
            Ok(_) => missing += 1,
            Err(_) => errors += 1,
        }
        if engine.close().is_err() {
            errors += 1;
        }
    }
    (missing, errors)
}

#[test]
fn peers_survive_concurrent_enroll_sweep_retire() {
    if let Some(root) = std::env::var_os(CHILD_ROOT) {
        let role = std::env::var(CHILD_ROLE).expect("role");
        let (missing, errors) = match role.as_str() {
            ANCHOR_ROLE => anchor_main(Path::new(&root)),
            TRANSIENT_ROLE => transient_main(Path::new(&root)),
            other => panic!("unknown peer test role {other}"),
        };
        announce(&format!("{REPORT_PREFIX}{missing},{errors}"));
        return;
    }

    let root = tempfile::tempdir().expect("root");
    let mut anchors: Vec<ChildGuard> =
        (0..ANCHOR_COUNT).map(|_| ChildGuard::spawn(root.path(), ANCHOR_ROLE)).collect();
    let mut transients: Vec<ChildGuard> =
        (0..TRANSIENT_COUNT).map(|_| ChildGuard::spawn(root.path(), TRANSIENT_ROLE)).collect();
    assert_eq!(anchors.len(), ANCHOR_COUNT);
    assert_eq!(transients.len(), TRANSIENT_COUNT);

    for child in anchors.iter().chain(transients.iter()) {
        child.line_with_prefix(READY_LINE);
    }
    for child in anchors.iter_mut().chain(transients.iter_mut()) {
        child.release();
    }

    let reports: Vec<(usize, usize)> =
        anchors.into_iter().chain(transients).map(ChildGuard::finish).collect();

    assert_eq!(reports.len(), ANCHOR_COUNT + TRANSIENT_COUNT);
    let total_missing: usize = reports.iter().map(|(missing, _)| missing).sum();
    let total_errors: usize = reports.iter().map(|(_, errors)| errors).sum();
    assert_eq!(total_missing, 0, "a live peer's own entry went missing under concurrent sweep");
    assert_eq!(total_errors, 0, "peer metrics failed under concurrent enroll, sweep and retire");
}
