use super::ProcessGuard;
use rustix::process::Pid;
use std::os::unix::process::CommandExt;
use std::process::Command;
use std::time::Duration;

const EXIT_SCRIPT: &str = "exit 0";
const SLEEP_SECONDS: &str = "10";
const CLEANUP_WAIT: Duration = Duration::from_secs(2);

#[test]
fn cleanup_does_not_signal_a_group_after_confirmed_disappearance() {
    let worker = Command::new("/bin/sh")
        .arg("-c")
        .arg(EXIT_SCRIPT)
        .process_group(0)
        .spawn()
        .expect("worker launches");
    let mut guard = ProcessGuard::new(worker);
    guard.child_mut().expect("worker available").wait().expect("worker reaped");

    let mut unrelated = Command::new("sleep")
        .arg(SLEEP_SECONDS)
        .process_group(0)
        .spawn()
        .expect("unrelated process launches");
    guard.group = Pid::from_child(&unrelated);
    guard.confirm_group_gone();
    guard.cleanup(CLEANUP_WAIT).expect("cleanup completes");
    assert!(unrelated.try_wait().expect("unrelated process status").is_none());
    unrelated.kill().expect("unrelated process stops");
    unrelated.wait().expect("unrelated process reaped");
}
