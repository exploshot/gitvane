use crate::common;

use gitvane_cli::json_requested;
use gitvane_cli::reply::{EXIT_INTERNAL, EXIT_SUCCESS, Failure, Output, Reply};
use shared_errors::Error;
use std::ffi::OsString;
use std::os::unix::fs::PermissionsExt;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

const WAIT: Duration = Duration::from_secs(20);
const POLL: Duration = Duration::from_millis(20);
const EXIT_INTERRUPTED: i32 = 130;

#[test]
fn an_interrupted_push_says_that_it_may_have_arrived() {
    let fixture = common::repository();
    let remote = fixture.temp.path().join("remote.git");
    git2::Repository::init_bare(&remote).unwrap();
    fixture.repo.remote("origin", remote.to_str().unwrap()).unwrap();
    let branch = fixture.repo.head().unwrap().shorthand().unwrap().to_owned();
    let marker = fixture.temp.path().join("hook-started");
    let hook = fixture.repo.path().join("hooks/pre-push");
    std::fs::write(&hook, format!("#!/bin/sh\n: > '{}'\nexec sleep 5\n", marker.display()))
        .unwrap();
    std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();
    let mut child = Command::new(env!("CARGO_BIN_EXE_gv"))
        .arg("--repo")
        .arg(&fixture.path)
        .args(["push", "origin", &branch, "--json"])
        .env("GITVANE_DATA_DIR", fixture.temp.path().join("app-data"))
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let start = Instant::now();
    while !marker.exists() && start.elapsed() < WAIT {
        assert!(child.try_wait().unwrap().is_none());
        std::thread::sleep(POLL);
    }
    assert!(marker.exists());
    assert_eq!(unsafe { libc::kill(child.id() as i32, libc::SIGINT) }, 0);
    let output = child.wait_with_output().unwrap();
    assert_eq!(output.status.code(), Some(EXIT_INTERRUPTED), "{output:?}");
    let reply: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(reply["code"], "incomplete_outcome");
    assert_eq!(reply["command"], "push");
    assert!(reply["message"].as_str().unwrap().contains("gv fetch"), "{reply}");
}

#[test]
fn exit_codes_answers_and_the_json_option_keep_their_meaning() {
    let mut cases = 0;
    for raw in [1, 2, 128] {
        let failure = Failure::from(Error::GitExit {
            operation: "fixture",
            exit_code: raw,
            stdout: String::new(),
            stderr: String::new(),
        });
        let reply = serde_json::to_value(Reply::failure(&failure)).unwrap();
        assert_eq!(failure.exit_code(), EXIT_INTERNAL);
        assert_eq!(reply["gitExitCode"], raw);
        cases += 1;
    }
    for (status, carried) in [(1, Some(1)), (EXIT_SUCCESS, None)] {
        let output = Output::new("fixture", &(), String::new()).unwrap().with_exit_status(status);
        let reply = serde_json::to_value(Reply::from_output(&output)).unwrap();
        assert_eq!(reply["status"], "success");
        assert_eq!(reply.get("exitCode").and_then(serde_json::Value::as_u64), carried);
        cases += 1;
    }
    for (arguments, json) in [
        (&["gv", "status", "--json"][..], true),
        (&["gv", "no-such-command", "--json"][..], true),
        (&["gv", "no-such-command", "--", "--json"][..], false),
        (&["gv", "add", "--", "--json"][..], false),
    ] {
        let arguments: Vec<OsString> = arguments.iter().map(OsString::from).collect();
        assert_eq!(json_requested(&arguments), json, "{arguments:?}");
        cases += 1;
    }
    assert_eq!(cases, 9);
}
