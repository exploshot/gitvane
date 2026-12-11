use crate::common;
use serde_json::Value;
use std::path::Path;
use std::process::{Command, Output};

const CONTROLLER_ENV: &str = "GITVANE_DAEMON_RUNTIME_DIR";
const CLONE_COMMAND: &str = "clone.local";
const PROGRESS_COMMAND: &str = "clone.progress";

fn clone(root: &Path, source: &Path, destination: &Path, approved: bool) -> Output {
    let mut command = Command::new(env!("CARGO_BIN_EXE_gv"));
    command
        .args(["clone", "local"])
        .arg(format!("file://{}", source.display()))
        .arg(destination)
        .arg("--json")
        .env_remove(CONTROLLER_ENV)
        .env("GITVANE_DATA_DIR", root.join("app-data"));
    if approved {
        command.arg("--yes");
    }
    command.output().unwrap()
}

fn replies(output: &Output) -> Vec<Value> {
    let replies = output
        .stdout
        .split(|byte| *byte == b'\n')
        .filter(|line| !line.is_empty())
        .map(|line| serde_json::from_slice(line).unwrap())
        .collect::<Vec<_>>();
    assert!(!replies.is_empty());
    replies
}

#[test]
fn file_clone_without_controller_streams_progress_and_succeeds() {
    let fixture = common::repository();
    let destination = fixture.temp.path().join("cloned");
    let output = clone(fixture.temp.path(), &fixture.path, &destination, true);
    assert_eq!(output.status.code(), Some(0), "{}", String::from_utf8_lossy(&output.stdout));
    assert!(output.stderr.is_empty());
    let clone_replies = replies(&output);
    assert!(clone_replies.iter().all(|reply| reply["status"] == "success"));
    assert!(clone_replies.iter().any(|reply| reply["command"] == PROGRESS_COMMAND));
    let final_reply = clone_replies.last().unwrap();
    assert_eq!(final_reply["command"], CLONE_COMMAND);
    assert_eq!(final_reply["result"]["type"], "succeeded");
    assert_eq!(std::fs::read(destination.join(common::TRACKED)).unwrap(), b"one\n");
    let sql_store = store::open_peer_sql_store(&fixture.temp.path().join("app-data")).unwrap();
    let recorded =
        store::load_authorized_repositories(&sql_store, store::DurableGrantee::Cli).unwrap();
    assert_eq!(recorded.grants.len(), 1);
    assert_eq!(
        recorded.grants[0].canonical_path,
        destination.canonicalize().unwrap().to_str().unwrap()
    );
    drop(sql_store);

    let nested_destination = destination.join("nested");
    let nested = clone(fixture.temp.path(), &fixture.path, &nested_destination, true);
    assert_eq!(nested.status.code(), Some(4));
    assert_eq!(replies(&nested).last().unwrap()["class"], "refused");
    assert!(!nested_destination.exists());

    let human_destination = fixture.temp.path().join("human-clone");
    let human = Command::new(env!("CARGO_BIN_EXE_gv"))
        .args(["clone", "local"])
        .arg(format!("file://{}", fixture.path.display()))
        .arg(&human_destination)
        .arg("--yes")
        .env_remove(CONTROLLER_ENV)
        .env("GITVANE_DATA_DIR", fixture.temp.path().join("app-data"))
        .output()
        .unwrap();
    assert_eq!(human.status.code(), Some(0));
    assert!(String::from_utf8_lossy(&human.stderr).contains("Starting:"));
    assert!(human_destination.join(common::TRACKED).exists());
}

#[test]
fn explicit_controller_keeps_controller_routing() {
    let fixture = common::repository();
    let destination = fixture.temp.path().join("cloned");
    let output = Command::new(env!("CARGO_BIN_EXE_gv"))
        .args(["clone", "local"])
        .arg(format!("file://{}", fixture.path.display()))
        .arg(&destination)
        .args(["--yes", "--json", "--daemon"])
        .arg(fixture.temp.path().join("missing-controller"))
        .env_remove(CONTROLLER_ENV)
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(9));
    let replies = replies(&output);
    assert_eq!(replies.len(), 1);
    assert_eq!(replies[0]["code"], "remote_session_unavailable");
    assert!(!destination.exists());
}

#[test]
fn file_clone_without_approval_refuses_destination() {
    let fixture = common::repository();
    let destination = fixture.temp.path().join("cloned");
    let output = clone(fixture.temp.path(), &fixture.path, &destination, false);
    assert_eq!(output.status.code(), Some(2));
    let replies = replies(&output);
    assert_eq!(replies.len(), 1);
    assert_eq!(replies[0]["code"], "validation");
    assert!(!destination.exists());
}

#[test]
fn file_clone_refuses_nonempty_destination_without_removing_it() {
    let fixture = common::repository();
    let destination = fixture.temp.path().join("cloned");
    std::fs::create_dir(&destination).unwrap();
    let existing = destination.join("existing.txt");
    std::fs::write(&existing, b"keep").unwrap();
    let output = clone(fixture.temp.path(), &fixture.path, &destination, true);
    assert_eq!(output.status.code(), Some(4));
    let replies = replies(&output);
    let final_reply = replies.last().unwrap();
    assert_eq!(final_reply["status"], "failure");
    // see NGG-1974
    assert_eq!(final_reply["code"], "remote_clone_invalid_destination");
    assert_eq!(final_reply["class"], "refused");
    assert_eq!(std::fs::read(existing).unwrap(), b"keep");
}

#[cfg(unix)]
#[test]
fn ctrl_c_after_staging_claim_cleans_owned_directory() {
    use std::os::unix::fs::PermissionsExt;
    use std::time::{Duration, Instant};

    const POLL_INTERVAL: Duration = Duration::from_millis(20);
    const START_TIMEOUT: Duration = Duration::from_secs(5);
    const STOP_TIMEOUT: Duration = Duration::from_secs(5);
    const FAKE_GIT: &str = "#!/bin/sh\nexec /bin/sleep 30\n";
    const STAGING_PREFIX: &str = ".gitvane-clone-";

    let fixture = common::repository();
    let destination = fixture.temp.path().join("partial");
    let bin = fixture.temp.path().join("bin");
    std::fs::create_dir(&bin).unwrap();
    let executable = bin.join("git");
    std::fs::write(&executable, FAKE_GIT).unwrap();
    std::fs::set_permissions(&executable, std::fs::Permissions::from_mode(0o700)).unwrap();
    let mut child = Command::new(env!("CARGO_BIN_EXE_gv"))
        .args(["clone", "local"])
        .arg(format!("file://{}", fixture.path.display()))
        .arg(&destination)
        .args(["--yes", "--json"])
        .env_remove(CONTROLLER_ENV)
        .env("PATH", format!("{}:/usr/bin:/bin", bin.display()))
        .env("GITVANE_DATA_DIR", fixture.temp.path().join("app-data"))
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let start = Instant::now();
    let staging_exists = || {
        std::fs::read_dir(fixture.temp.path())
            .unwrap()
            .any(|entry| entry.unwrap().file_name().to_str().unwrap().starts_with(STAGING_PREFIX))
    };
    while !staging_exists() && start.elapsed() < START_TIMEOUT {
        assert!(child.try_wait().unwrap().is_none());
        std::thread::sleep(POLL_INTERVAL);
    }
    assert!(staging_exists());
    assert!(!destination.exists());
    assert_eq!(unsafe { libc::kill(child.id() as i32, libc::SIGINT) }, 0);
    let stop = Instant::now();
    while child.try_wait().unwrap().is_none() && stop.elapsed() < STOP_TIMEOUT {
        std::thread::sleep(POLL_INTERVAL);
    }
    if child.try_wait().unwrap().is_none() {
        child.kill().unwrap();
        panic!("clone did not stop after Ctrl-C");
    }
    let output = child.wait_with_output().unwrap();
    assert_eq!(output.status.code(), Some(4));
    let replies = replies(&output);
    assert_eq!(replies.last().unwrap()["code"], "remote_clone");
    assert!(!destination.exists());
    assert!(!staging_exists());
}
