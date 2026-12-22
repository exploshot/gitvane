use std::process::Command;
use std::time::{Duration, Instant};

use shared_types::browser::launch;

const MAX_LAUNCH_TIME: Duration = Duration::from_secs(2);

fn missing() -> Command {
    Command::new("/nonexistent/gitvane-browser")
}

#[test]
fn browser_reports_spawn_and_exit_failures() {
    assert!(launch([missing()]).is_err());
    let mut command = Command::new("false");
    command.env_clear();
    assert!(launch([command]).is_err());
    assert!(launch([]).is_err());
}

#[test]
fn browser_tries_next_command_after_spawn_or_exit_failure() {
    let failed = Command::new("false");
    let succeeded = Command::new("true");
    launch([missing(), failed, succeeded]).expect("fallback launcher");
}

#[test]
fn browser_returns_while_opener_is_still_running() {
    let mut command = Command::new("sleep");
    command.arg("5");
    let start = Instant::now();
    launch([command]).expect("long running launcher");
    assert!(start.elapsed() < MAX_LAUNCH_TIME);
}

#[test]
fn browser_url_remains_one_literal_argument() {
    let url = "https://example.com/a';&$(false)?q=hello world";
    let mut command = Command::new("test");
    command.args([url, "=", url]);
    launch([command]).expect("literal URL");
}
