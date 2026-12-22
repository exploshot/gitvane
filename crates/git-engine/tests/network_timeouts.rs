use git_engine::network_timeouts::{
    MAX_SERVER_TIMEOUT_MILLISECONDS, NetworkTimeouts, SERVER_CONNECT_TIMEOUT_MILLISECONDS,
    SERVER_TIMEOUT_MILLISECONDS,
};
use shared_errors::Error;

#[test]
fn network_timeouts_preserve_defaults_without_overrides() {
    let timeouts = NetworkTimeouts::from_overrides(None, None).unwrap();
    assert_eq!(timeouts.connect_milliseconds, SERVER_CONNECT_TIMEOUT_MILLISECONDS);
    assert_eq!(timeouts.server_milliseconds, SERVER_TIMEOUT_MILLISECONDS);
}

#[test]
fn slow_server_timeout_can_be_configured_before_startup() {
    let value = MAX_SERVER_TIMEOUT_MILLISECONDS.to_string();
    let timeouts = NetworkTimeouts::from_overrides(None, Some(&value)).unwrap();
    assert_eq!(timeouts.server_milliseconds, MAX_SERVER_TIMEOUT_MILLISECONDS);
    assert_eq!(timeouts.connect_milliseconds, SERVER_CONNECT_TIMEOUT_MILLISECONDS);
}

#[test]
fn invalid_timeout_overrides_fail_without_echoing_input() {
    let value = (MAX_SERVER_TIMEOUT_MILLISECONDS + 1).to_string();
    let error = NetworkTimeouts::from_overrides(None, Some(&value)).expect_err("oversized timeout");
    assert!(matches!(error, Error::Validation { .. }));
    let error = NetworkTimeouts::from_overrides(Some("secret-invalid-value"), None)
        .expect_err("invalid timeout");
    assert!(!error.to_string().contains("secret-invalid-value"));
    assert!(NetworkTimeouts::from_overrides(None, Some("0")).is_err());
    assert!(NetworkTimeouts::from_overrides(None, Some("-1")).is_err());
}

#[test]
fn silent_fetch_uses_shared_startup_limits() {
    use git_engine::network_timeouts::{
        CONNECT_TIMEOUT_ENV, SERVER_TIMEOUT_ENV, configure_network_timeouts,
    };
    use std::net::TcpListener;
    use std::sync::mpsc;
    use std::time::{Duration, Instant};

    const CHILD: &str = "GITVANE_TEST_SILENT_FETCH";
    const LIMIT: &str = "100";
    const DEADLINE: Duration = Duration::from_secs(5);
    const COMPLETED: &str = "GITVANE_SILENT_FETCH_COMPLETED";

    if std::env::var_os(CHILD).is_none() {
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "network_timeouts::silent_fetch_uses_shared_startup_limits",
                "--nocapture",
            ])
            .env(CHILD, "1")
            .env(CONNECT_TIMEOUT_ENV, LIMIT)
            .env(SERVER_TIMEOUT_ENV, LIMIT)
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        assert!(String::from_utf8_lossy(&output.stdout).contains(COMPLETED), "{output:?}");
        return;
    }

    unsafe { configure_network_timeouts() }.unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let (accepted, connection) = mpsc::channel();
    let server = std::thread::spawn(move || {
        accepted.send(listener.accept().unwrap().0).unwrap();
    });
    let (completed, outcome) = mpsc::channel();
    let fetch = std::thread::spawn(move || {
        let directory = tempfile::tempdir().unwrap();
        let repository = git2::Repository::init(directory.path()).unwrap();
        let mut remote = repository.remote_anonymous(&format!("git://{address}/silent")).unwrap();
        let started = Instant::now();
        let error = remote.fetch(&["refs/heads/main"], None, None).unwrap_err();
        completed.send((started.elapsed(), error)).unwrap();
    });
    let silent_connection = connection.recv_timeout(DEADLINE).expect("fetch must connect");
    let (elapsed, error) = outcome.recv_timeout(DEADLINE).expect("silent fetch must time out");
    assert!(elapsed < DEADLINE, "{elapsed:?}: {error}");
    let message = error.message().to_lowercase();
    assert!(message.contains("timed out") || message.contains("timeout"), "{error}");
    drop(silent_connection);
    fetch.join().unwrap();
    server.join().unwrap();
    println!("{COMPLETED}");
}
