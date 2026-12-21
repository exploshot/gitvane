use std::io::Read;
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::time::Duration;

use git_engine::network_timeouts::{CONNECT_TIMEOUT_ENV, SERVER_TIMEOUT_ENV};

#[test]
fn startup_rejects_invalid_network_limits_before_other_initialization() {
    for invalid in [CONNECT_TIMEOUT_ENV, SERVER_TIMEOUT_ENV] {
        let mut child = Command::new(super::NETWORK_STARTUP_BINARY)
            .arg("--help")
            .env(CONNECT_TIMEOUT_ENV, "100")
            .env(SERVER_TIMEOUT_ENV, "100")
            .env(invalid, "0")
            .env("GITVANE_DATA_DIR", "/dev/null/network-startup")
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let mut stderr = child.stderr.take().unwrap();
        let (sent, received) = mpsc::channel();
        let reader = std::thread::spawn(move || {
            let mut diagnostic = String::new();
            stderr.read_to_string(&mut diagnostic).unwrap();
            sent.send(diagnostic).unwrap();
        });
        let diagnostic = received.recv_timeout(Duration::from_secs(5));
        if diagnostic.is_err() {
            child.kill().unwrap();
        }
        let status = child.wait().unwrap();
        reader.join().unwrap();
        let diagnostic = diagnostic.expect("startup must fail promptly");
        assert!(!status.success(), "{invalid}: {diagnostic}");
        assert!(diagnostic.contains("Git network timeout"), "{invalid}: {diagnostic}");
    }
}
