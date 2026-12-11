#![cfg(unix)]

use crate::common;

use common::{AUTHOR, EMAIL, repository};
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

const FIRST_BRANCH: &str = "concurrent-first";
const SECOND_BRANCH: &str = "concurrent-second";
const FIRST_FILE: &str = "first.txt";
const SECOND_FILE: &str = "second.txt";
const FIRST_MESSAGE: &str = "first linked commit";
const SECOND_MESSAGE: &str = "second linked commit";
const HOOK_WAIT: Duration = Duration::from_secs(3);
const HOOK_MAX_POLLS: usize = 100;
const HOOK: &str = "#!/bin/sh\nif [ -n \"$GV_TEST_READY\" ]; then\n  touch \"$GV_TEST_READY\"\n  count=0\n  while [ ! -f \"$GV_TEST_RELEASE\" ]; do\n    count=$((count + 1))\n    if [ \"$count\" -ge \"$GV_TEST_MAX_POLLS\" ]; then exit 1; fi\n    sleep 0.1\n  done\nfi\n";

fn git(path: &Path, args: &[&str]) {
    let output = Command::new("git").arg("-C").arg(path).args(args).output().unwrap();
    assert!(output.status.success(), "{output:?}");
}

#[test]
fn commits_in_distinct_linked_worktrees_do_not_contend_and_both_succeed() {
    let fixture = repository();
    let first = fixture.temp.path().join("first-worktree");
    let second = fixture.temp.path().join("second-worktree");
    let mut config = fixture.repo.config().unwrap();
    config.set_str("user.name", AUTHOR).unwrap();
    config.set_str("user.email", EMAIL).unwrap();
    let hooks = fixture.temp.path().join("hooks");
    fs::create_dir(&hooks).unwrap();
    let hook = hooks.join("pre-commit");
    fs::write(&hook, HOOK).unwrap();
    fs::set_permissions(&hook, fs::Permissions::from_mode(0o755)).unwrap();
    config.set_str("core.hooksPath", hooks.to_str().unwrap()).unwrap();

    for (branch, path, file) in [
        (FIRST_BRANCH, first.as_path(), FIRST_FILE),
        (SECOND_BRANCH, second.as_path(), SECOND_FILE),
    ] {
        let output = Command::new("git")
            .arg("-C")
            .arg(&fixture.path)
            .args(["worktree", "add", "-b", branch])
            .arg(path)
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        fs::write(path.join(file), format!("{branch}\n")).unwrap();
        git(path, &["add", file]);
    }

    let ready = fixture.temp.path().join("first-ready");
    let release = fixture.temp.path().join("release-first");
    let contended = fixture.temp.path().join("second-contended");
    let first_child = Command::new(env!("CARGO_BIN_EXE_gv"))
        .args(["--repo"])
        .arg(&first)
        .args(["commit", "-m", FIRST_MESSAGE])
        .env("GV_TEST_READY", &ready)
        .env("GV_TEST_RELEASE", &release)
        .env("GV_TEST_MAX_POLLS", HOOK_MAX_POLLS.to_string())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let deadline = Instant::now() + HOOK_WAIT;
    while !ready.is_file() && Instant::now() < deadline {
        thread::yield_now();
    }
    assert!(ready.is_file());

    let mut second_child = Command::new(env!("CARGO_BIN_EXE_gv"))
        .args(["--repo"])
        .arg(&second)
        .args(["commit", "-m", SECOND_MESSAGE])
        .env("GITVANE_TEST_LEASE_CONTENDED_MARKER", &contended)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let deadline = Instant::now() + HOOK_WAIT;
    let mut second_exit = None;
    while second_exit.is_none() && Instant::now() < deadline {
        second_exit = second_child.try_wait().unwrap();
        thread::yield_now();
    }
    assert!(second_exit.is_some(), "second commit waited on the other worktree's lease");
    assert!(!contended.exists(), "distinct worktree leases must not contend");
    fs::write(&release, "").unwrap();
    let first_status = first_child.wait_with_output().unwrap();
    let second_status = second_child.wait_with_output().unwrap();
    assert!(first_status.status.success(), "{first_status:?}");
    assert!(second_status.status.success(), "{second_status:?}");

    for (path, file, message) in [
        (first.as_path(), FIRST_FILE, FIRST_MESSAGE),
        (second.as_path(), SECOND_FILE, SECOND_MESSAGE),
    ] {
        let repo = git2::Repository::open(path).unwrap();
        let head = repo.head().unwrap().peel_to_commit().unwrap();
        assert_eq!(head.parent_id(0).unwrap(), fixture.head);
        assert_eq!(head.message().unwrap(), format!("{message}\n"));
        assert!(head.tree().unwrap().get_path(Path::new(file)).is_ok());
    }
}
