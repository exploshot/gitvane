use std::process::Command;
use std::time::{Duration, Instant};

use gitvane_core::browser::{launch, open};

const MAX_LAUNCH_TIME: Duration = Duration::from_secs(2);
const URL: &str = "https://example.com/a';&$(false)?q=hello%20world";

fn missing() -> Command {
    Command::new("/nonexistent/gitvane-browser")
}

fn failed() -> Command {
    let mut command = Command::new("/bin/sh");
    command.args(["-c", "exit 37"]);
    command
}

#[test]
fn browser_reports_spawn_and_exit_failures() {
    assert!(launch([missing()]).is_err());
    let error = launch([failed()]).expect_err("nonzero exit").to_string();
    assert!(error.contains("37"), "{error}");
    assert!(launch([]).is_err());
}

#[test]
fn browser_tries_next_command_after_spawn_or_exit_failure() {
    let directory = tempfile::tempdir().expect("directory");
    let marker = directory.path().join("opened");
    let mut succeeded = Command::new("/bin/sh");
    succeeded.args(["-c", ": > \"$1\"", "browser"]).arg(&marker);
    launch([missing(), failed(), succeeded]).expect("fallback launcher");
    assert!(marker.is_file());
}

#[test]
fn browser_returns_while_opener_is_still_running() {
    let mut command = Command::new("/bin/sh");
    command.args(["-c", "sleep 5"]);
    let start = Instant::now();
    launch([command]).expect("long running launcher");
    assert!(start.elapsed() < MAX_LAUNCH_TIME);
}

#[test]
fn browser_keeps_first_exit_failure_ahead_of_later_failures() {
    let mut later = Command::new("/bin/sh");
    later.args(["-c", "exit 42"]);
    let error = launch([missing(), failed(), later, missing()]).expect_err("exit failure");
    assert!(error.to_string().contains("37"), "{error}");
}

#[test]
fn browser_rejects_non_web_urls_before_launching() {
    assert!(matches!(open("file:///etc/passwd"), Err(shared_errors::Error::Validation { .. })));
    assert!(matches!(open("javascript:alert(1)"), Err(shared_errors::Error::Validation { .. })));
    assert!(matches!(open("mailto:a@example.com"), Err(shared_errors::Error::Validation { .. })));
    assert!(matches!(open("invalid"), Err(shared_errors::Error::Validation { .. })));
}

#[test]
fn browser_launch_passes_literal_http_and_https_urls_to_injected_command() {
    let directory = tempfile::tempdir().expect("directory");
    let capture = directory.path().join("url");
    for url in [URL.to_owned(), URL.replacen("https:", "http:", 1)] {
        let mut command = Command::new("/bin/sh");
        command.args(["-c", "printf '%s' \"$1\" > \"$2\"", "browser", &url]).arg(&capture);
        launch([command]).expect("injected browser command");
        assert_eq!(std::fs::read_to_string(&capture).expect("captured URL"), url);
    }
}

#[cfg(target_os = "linux")]
#[test]
fn browser_override_cannot_replace_the_system_opener() {
    use std::os::unix::fs::PermissionsExt;
    const CHILD: &str = "GITVANE_BROWSER_OVERRIDE_TEST";
    if std::env::var_os(CHILD).is_some() {
        open(URL).expect("system opener");
        return;
    }
    let root = tempfile::tempdir().unwrap();
    let system = root.path().join("system");
    let override_marker = root.path().join("override");
    for (name, marker) in [("xdg-open", &system), ("override-opener", &override_marker)] {
        let path = root.path().join(name);
        std::fs::write(&path, format!("#!/bin/sh\nprintf '%s' \"$1\" > '{}'\n", marker.display()))
            .unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    let output = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "browser_override_cannot_replace_the_system_opener", "--nocapture"])
        .env(CHILD, "1")
        .env("PATH", root.path())
        .env("BROWSER", root.path().join("override-opener"))
        .output()
        .unwrap();
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    assert_eq!(std::fs::read_to_string(system).unwrap(), URL);
    assert!(!override_marker.exists());
}
