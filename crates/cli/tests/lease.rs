use crate::common;

use common::{
    assert_failure, assert_success, close_and_wait, close_broken_and_wait, json_in, spawn_take,
    write_stdin,
};
use gitvane_cli::commands::lease;
use gitvane_cli::commands::lease::STDIN_DRAIN_BUFFER_BYTES;
#[cfg(target_os = "linux")]
use gitvane_cli::{GlobalArgs, Target};
use serde_json::Value;
#[cfg(unix)]
use std::os::fd::OwnedFd;
#[cfg(unix)]
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

const MAX_CHILD_OUTPUT_BYTES: usize = 65_536;
const BACKGROUND_CHILD_SLEEP_SECONDS: u64 = 5;
#[cfg(target_os = "linux")]
const LEAK_CHILD_SLEEP_SECONDS: u64 = 10;
#[cfg(target_os = "linux")]
const READER_LEAK_INVOCATIONS: usize = 2;
#[cfg(target_os = "linux")]
const READER_LEAK_CHILD_ENV: &str = "GITVANE_LEASE_READER_LEAK_CHILD";
#[cfg(target_os = "linux")]
const READER_LEAK_TEST_NAME: &str =
    "json_child_output_readers_finish_when_descendant_keeps_pipes_open";
const CHILD_REPLY_DEADLINE_SECONDS: u64 = 2;

const OWNER: &str = "marc";
const TASK: &str = "ngg-507";

fn child_take(repository: &Path, command: &[&str]) -> (i32, Vec<Value>) {
    let output = Command::new(env!("CARGO_BIN_EXE_gv"))
        .args([
            "--repo",
            repository.to_str().unwrap(),
            "--json",
            "lease",
            "take",
            "--owner",
            OWNER,
            "--task",
            TASK,
            "--",
        ])
        .args(command)
        .output()
        .unwrap();
    assert!(output.stderr.is_empty(), "{}", String::from_utf8_lossy(&output.stderr));
    let lines = String::from_utf8(output.stdout).unwrap();
    let replies = lines.lines().map(|line| serde_json::from_str(line).unwrap()).collect();
    (output.status.code().unwrap(), replies)
}

#[test]
fn take_holds_a_lease_that_list_reports_until_stdin_closes() {
    let fixture = common::repository();
    fixture.repo.remote("origin", fixture.path.to_str().unwrap()).unwrap();

    let mut held = spawn_take(&fixture.path, "marc", "ngg-474");
    assert_success(&held.reply, "lease.take", "lease");
    let lease_id = held.reply["result"]["data"]["leaseId"]
        .as_str()
        .unwrap_or_else(|| panic!("missing leaseId in {}", held.reply))
        .to_owned();
    assert_eq!(held.reply["result"]["data"]["owner"], "marc");
    assert_eq!(held.reply["result"]["data"]["state"], "active");
    let input = vec![b'x'; STDIN_DRAIN_BUFFER_BYTES + 1];
    write_stdin(&mut held, &input);

    let (list_exit, listed) = json_in(&fixture.path, ["lease", "list"]);
    assert_eq!(list_exit, 0, "{listed}");
    assert_success(&listed, "lease.list", "leases");
    let held_leases = listed["result"]["data"]
        .as_array()
        .unwrap_or_else(|| panic!("expected an array in {listed}"));
    assert!(!held_leases.is_empty(), "expected at least 1 held lease, got {}", held_leases.len());
    assert_eq!(held_leases.len(), 1);
    assert_eq!(held_leases[0]["leaseId"], lease_id);
    assert_eq!(held_leases[0]["owner"], "marc");
    assert_eq!(held_leases[0]["state"], "active");

    let (busy_exit, busy) = json_in(&fixture.path, ["fetch", "origin"]);
    assert_eq!(busy_exit, 6, "{busy}");
    assert_failure(&busy, "worktree_occupied_by_agent", "busy");

    let released_reply = close_and_wait(held);
    assert_success(&released_reply, "lease.release", "lease");
    assert_eq!(released_reply["result"]["data"]["leaseId"], lease_id);
    assert_eq!(released_reply["result"]["data"]["state"], "released");

    let (released_exit, released) = json_in(&fixture.path, ["lease", "list"]);
    assert_eq!(released_exit, 0, "{released}");
    assert_success(&released, "lease.list", "leases");
    let released_leases = released["result"]["data"]
        .as_array()
        .unwrap_or_else(|| panic!("expected an array in {released}"));
    assert!(
        !released_leases.is_empty(),
        "expected the released lease record to remain, got {}",
        released_leases.len()
    );
    assert_eq!(released_leases.len(), 1);
    assert_eq!(released_leases[0]["leaseId"], lease_id);
    assert_eq!(released_leases[0]["state"], "released");
}

#[test]
fn break_an_unknown_lease_id_is_refused_as_not_found() {
    let fixture = common::repository();

    let (exit, reply) = json_in(&fixture.path, ["lease", "break", "not-a-real-lease-id"]);
    assert_eq!(exit, 3, "{reply}");
    assert_failure(&reply, "agent_lease_not_found", "not_found");
}

#[cfg(unix)]
#[test]
fn take_broken_stdout_pipe_exits_quietly_in_text_and_json_modes() {
    let modes: [&[&str]; 2] = [&[], &["--json"]];
    assert_eq!(modes.len(), 2);

    for mode in modes {
        let fixture = common::repository();
        let (reader, writer) = UnixStream::pair().unwrap();
        drop(reader);
        let child = Command::new(env!("CARGO_BIN_EXE_gv"))
            .arg("--repo")
            .arg(&fixture.path)
            .args(mode)
            .args(["lease", "take", "--owner", "marc", "--task", "ngg-975"])
            .stdin(Stdio::null())
            .stdout(Stdio::from(OwnedFd::from(writer)))
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let output = child.wait_with_output().unwrap();

        assert_eq!(output.status.code(), Some(141));
        assert!(output.stderr.is_empty(), "{}", String::from_utf8_lossy(&output.stderr));
    }
}

#[cfg(unix)]
#[test]
fn take_broken_stdout_pipe_releases_lease_in_text_and_json_modes() {
    let modes: [&[&str]; 2] = [&[], &["--json"]];
    assert_eq!(modes.len(), 2);

    for mode in modes {
        let fixture = common::repository();
        let (reader, writer) = UnixStream::pair().unwrap();
        drop(reader);
        let output = Command::new(env!("CARGO_BIN_EXE_gv"))
            .arg("--repo")
            .arg(&fixture.path)
            .args(mode)
            .args(["lease", "take", "--owner", "marc", "--task", "ngg-975"])
            .stdin(Stdio::null())
            .stdout(Stdio::from(OwnedFd::from(writer)))
            .output()
            .unwrap();

        assert_eq!(output.status.code(), Some(141));
        assert!(output.stderr.is_empty(), "{}", String::from_utf8_lossy(&output.stderr));

        let (list_exit, listed) = json_in(&fixture.path, ["lease", "list"]);
        assert_eq!(list_exit, 0, "{listed}");
        assert_success(&listed, "lease.list", "leases");
        let leases = listed["result"]["data"].as_array().unwrap();
        assert!(!leases.is_empty(), "expected a released lease record");
        assert_eq!(leases.len(), 1);
        assert_eq!(leases[0]["state"], "released");
    }
}

#[test]
fn break_frees_worktree_while_original_holder_is_still_running() {
    let fixture = common::repository();
    let first = spawn_take(&fixture.path, "holder", "stuck");
    assert_success(&first.reply, "lease.take", "lease");
    let lease_id = first.reply["result"]["data"]["leaseId"].as_str().unwrap();
    let first_fence = first.reply["result"]["data"]["fence"].as_u64().unwrap();
    let (break_exit, broken) = json_in(&fixture.path, ["lease", "break", lease_id]);
    assert_eq!(break_exit, 0, "{broken}");
    assert_success(&broken, "lease.break", "lease");
    assert_eq!(broken["result"]["data"]["state"], "broken");

    let successor = spawn_take(&fixture.path, "second", "recovery");
    assert_success(&successor.reply, "lease.take", "lease");
    assert!(successor.reply["result"]["data"]["fence"].as_u64().unwrap() > first_fence);
    let failed_release = close_broken_and_wait(first);
    assert_eq!(failed_release["status"], "failure");
    let (list_exit, listed) = json_in(&fixture.path, ["lease", "list"]);
    assert_eq!(list_exit, 0, "{listed}");
    assert_success(&listed, "lease.list", "leases");
    let leases = listed["result"]["data"].as_array().unwrap();
    assert!(!leases.is_empty());
    assert_eq!(leases.len(), 1);
    assert_eq!(leases[0]["owner"], "second");
    assert_eq!(leases[0]["state"], "active");
    assert_success(&close_and_wait(successor), "lease.release", "lease");
}

#[test]
fn child_branch_mutation_publishes_under_the_holders_fence() {
    let fixture = common::repository();
    let binary = env!("CARGO_BIN_EXE_gv");
    let (exit, replies) = child_take(
        &fixture.path,
        &[
            binary,
            "--repo",
            fixture.path.to_str().unwrap(),
            "--json",
            "branch",
            "create",
            "handoff",
        ],
    );
    assert_eq!(exit, 0);
    assert_eq!(replies.len(), 1, "{replies:?}");
    assert_success(&replies[0], "lease.release", "lease");
    let child: Value =
        serde_json::from_str(replies[0]["result"]["data"]["child"]["stdout"].as_str().unwrap())
            .unwrap();
    assert_success(&child, "branch.create", "createBranch");
    assert_eq!(replies[0]["result"]["data"]["child"]["exitCode"], 0);
    assert!(fixture.repo.find_branch("handoff", git2::BranchType::Local).is_ok());
    let held = spawn_take(&fixture.path, OWNER, TASK);
    let (busy_exit, busy) = json_in(&fixture.path, ["branch", "create", "unrelated"]);
    assert_eq!(busy_exit, 6);
    assert_failure(&busy, "worktree_occupied_by_agent", "busy");
    close_and_wait(held);
}

#[test]
fn child_failure_has_one_json_reply_and_its_exit_status() {
    const CHILD_EXIT: i32 = 23;
    let fixture = common::repository();
    let (exit, replies) =
        child_take(&fixture.path, &["sh", "-c", "printf 'child output'; exit 23"]);
    assert_eq!(exit, CHILD_EXIT);
    assert_eq!(replies.len(), 1, "{replies:?}");
    assert_eq!(replies[0]["status"], "failure");
    assert_eq!(replies[0]["command"], "lease.release");
    assert_eq!(replies[0]["result"]["data"]["state"], "released");
    assert_eq!(replies[0]["result"]["data"]["child"]["exitCode"], CHILD_EXIT);
    assert_eq!(replies[0]["result"]["data"]["child"]["stdout"], "child output");
}

#[cfg(unix)]
#[test]
fn json_child_setup_failure_kills_and_waits_for_child() {
    let fixture = common::repository();
    let marker = fixture.path.join("child-setup-marker");
    let mut child = Command::new("sh")
        .args(["-c", "while :; do :; done; : > \"$1\"", "lease-child", marker.to_str().unwrap()])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();

    let result = lease::with_child_setup::<()>(&mut child, |_| {
        Err(shared_errors::Error::Validation { reason: "injected setup failure".to_owned() })
    });

    assert!(matches!(result, Err(shared_errors::Error::Validation { .. })));
    assert!(child.try_wait().unwrap().is_some());
    assert!(!marker.exists());
}

#[test]
fn json_child_exits_before_background_process_closes_stdout() {
    let fixture = common::repository();
    let script = format!("sleep {BACKGROUND_CHILD_SLEEP_SECONDS} & printf child-output");
    let mut process = Command::new(env!("CARGO_BIN_EXE_gv"))
        .args([
            "--repo",
            fixture.path.to_str().unwrap(),
            "--json",
            "lease",
            "take",
            "--owner",
            OWNER,
            "--task",
            TASK,
            "--",
            "sh",
            "-c",
            &script,
        ])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(CHILD_REPLY_DEADLINE_SECONDS);
    let status = loop {
        if let Some(status) = process.try_wait().unwrap() {
            break status;
        }
        if Instant::now() >= deadline {
            process.kill().unwrap();
            process.wait().unwrap();
            panic!("gv waited for a background process to close child stdout");
        }
        std::thread::sleep(Duration::from_millis(10));
    };
    assert!(status.success(), "{status:?}");
    let output = process.wait_with_output().unwrap();
    let replies: Vec<Value> = String::from_utf8(output.stdout)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(replies.len(), 1, "{replies:?}");
    assert_success(&replies[0], "lease.release", "lease");
    assert_eq!(replies[0]["result"]["data"]["state"], "released");
    assert_eq!(replies[0]["result"]["data"]["child"]["stdout"], "child-output");
    assert_eq!(replies[0]["result"]["data"]["child"]["stdoutTruncated"], true);
    assert_eq!(replies[0]["result"]["data"]["child"]["stderrTruncated"], true);
    let (exit, listed) = json_in(&fixture.path, ["lease", "list"]);
    assert_eq!(exit, 0, "{listed}");
    assert_eq!(listed["result"]["data"][0]["state"], "released");
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn json_child_output_readers_finish_when_descendant_keeps_pipes_open() {
    if std::env::var_os(READER_LEAK_CHILD_ENV).is_none() {
        let output = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", READER_LEAK_TEST_NAME, "--nocapture"])
            .env(READER_LEAK_CHILD_ENV, "1")
            .output()
            .unwrap();
        assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
        return;
    }

    assert_reader_threads_finish().await;
}

#[cfg(target_os = "linux")]
async fn assert_reader_threads_finish() {
    let fixture = common::repository();
    let global =
        GlobalArgs { repo: Some(fixture.path.clone()), json: true, ..GlobalArgs::default() };
    let target = Target::open(&global).await.unwrap();
    let before = thread_count();

    for _ in 0..READER_LEAK_INVOCATIONS {
        let command = format!("sleep {LEAK_CHILD_SLEEP_SECONDS} & printf child-output");
        let output = lease::run(
            lease::LeaseCommand::Take {
                owner: OWNER.to_owned(),
                task: TASK.to_owned(),
                command: ["sh", "-c", command.as_str()].into_iter().map(Into::into).collect(),
            },
            &target,
            &global,
        )
        .await
        .unwrap();
        assert_eq!(output.exit_code(), 0);
    }

    let after = thread_count();
    assert_eq!(after, before, "child output reader threads remained alive");
    target.close().await.unwrap();
}

#[cfg(target_os = "linux")]
fn thread_count() -> usize {
    let threads: Vec<_> =
        std::fs::read_dir("/proc/self/task").unwrap().collect::<Result<_, _>>().unwrap();
    assert!(!threads.is_empty(), "expected at least one process thread");
    threads.len()
}

#[test]
fn child_record_and_exit_survive_release_failure() {
    const CHILD_EXIT: i32 = 23;
    let fixture = common::repository();
    let marker = fixture.temp.path().join("child-ready");
    let proceed = fixture.temp.path().join("child-proceed");
    let script = "printf ready > \"$1\"; while [ ! -e \"$2\" ]; do sleep 0.01; done; printf child-output; exit 23";
    let process = Command::new(env!("CARGO_BIN_EXE_gv"))
        .args([
            "--repo",
            fixture.path.to_str().unwrap(),
            "--json",
            "lease",
            "take",
            "--owner",
            OWNER,
            "--task",
            TASK,
            "--",
            "sh",
            "-c",
            script,
            "sh",
            marker.to_str().unwrap(),
            proceed.to_str().unwrap(),
        ])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    while !marker.exists() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(marker.exists(), "child did not start");
    let (list_exit, listed) = json_in(&fixture.path, ["lease", "list"]);
    assert_eq!(list_exit, 0, "{listed}");
    let lease_id = listed["result"]["data"][0]["leaseId"].as_str().unwrap();
    let (break_exit, broken) = json_in(&fixture.path, ["lease", "break", lease_id]);
    assert_eq!(break_exit, 0, "{broken}");
    std::fs::write(&proceed, "go").unwrap();
    let output = process.wait_with_output().unwrap();
    assert_eq!(output.status.code(), Some(CHILD_EXIT), "{output:?}");
    let replies: Vec<Value> = String::from_utf8(output.stdout)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(replies.len(), 1, "{replies:?}");
    let reply = &replies[0];
    assert_eq!(reply["status"], "failure", "{reply}");
    assert_eq!(reply["result"]["data"]["child"]["exitCode"], CHILD_EXIT);
    assert_eq!(reply["result"]["data"]["child"]["stdout"], "child-output");
    assert_eq!(reply["result"]["data"]["releaseFailure"]["status"], "failure");
}

#[test]
fn successful_child_exits_nonzero_when_lease_release_fails() {
    let fixture = common::repository();
    let marker = fixture.temp.path().join("child-ready");
    let proceed = fixture.temp.path().join("child-proceed");
    let script =
        "printf ready > \"$1\"; while [ ! -e \"$2\" ]; do sleep 0.01; done; printf child-output";
    let process = Command::new(env!("CARGO_BIN_EXE_gv"))
        .args([
            "--repo",
            fixture.path.to_str().unwrap(),
            "--json",
            "lease",
            "take",
            "--owner",
            OWNER,
            "--task",
            TASK,
            "--",
            "sh",
            "-c",
            script,
            "sh",
            marker.to_str().unwrap(),
            proceed.to_str().unwrap(),
        ])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    while !marker.exists() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(marker.exists(), "child did not start");
    let (list_exit, listed) = json_in(&fixture.path, ["lease", "list"]);
    assert_eq!(list_exit, 0, "{listed}");
    let lease_id = listed["result"]["data"][0]["leaseId"].as_str().unwrap();
    let (break_exit, broken) = json_in(&fixture.path, ["lease", "break", lease_id]);
    assert_eq!(break_exit, 0, "{broken}");
    std::fs::write(&proceed, "go").unwrap();
    let output = process.wait_with_output().unwrap();
    let exit = output.status.code().unwrap();
    assert_ne!(exit, 0, "{output:?}");
    let replies: Vec<Value> = String::from_utf8(output.stdout)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(replies.len(), 1, "{replies:?}");
    let reply = &replies[0];
    assert_eq!(reply["status"], "failure", "{reply}");
    assert_eq!(reply["result"]["data"]["child"]["exitCode"], 0);
    assert_eq!(reply["result"]["data"]["child"]["stdout"], "child-output");
    assert_eq!(reply["result"]["data"]["releaseFailure"]["status"], "failure");
}

#[test]
fn json_child_output_is_bounded_and_reports_truncation() {
    let fixture = common::repository();
    let output_bytes = MAX_CHILD_OUTPUT_BYTES + 1;
    let script =
        "head -c \"$1\" /dev/zero | tr '\\000' x; head -c \"$1\" /dev/zero | tr '\\000' y >&2";
    let count = output_bytes.to_string();
    let (exit, replies) = child_take(&fixture.path, &["sh", "-c", script, "sh", &count]);
    assert_eq!(exit, 0, "{replies:?}");
    assert_eq!(replies.len(), 1, "{replies:?}");
    let child = &replies[0]["result"]["data"]["child"];
    assert_eq!(child["stdout"].as_str().unwrap().len(), MAX_CHILD_OUTPUT_BYTES);
    assert_eq!(child["stderr"].as_str().unwrap().len(), MAX_CHILD_OUTPUT_BYTES);
    assert_eq!(child["stdoutTruncated"], true);
    assert_eq!(child["stderrTruncated"], true);
}

#[test]
fn handoff_rejects_wrong_fence_and_different_repository() {
    let fixture = common::repository();
    let other = common::repository();
    let binary = env!("CARGO_BIN_EXE_gv");
    let wrong_fence = "GITVANE_LEASE_FENCE=$((GITVANE_LEASE_FENCE + 1)) \"$1\" --repo \"$2\" --json branch create wrong-fence; true";
    let (exit, replies) = child_take(
        &fixture.path,
        &["sh", "-c", wrong_fence, "sh", binary, fixture.path.to_str().unwrap()],
    );
    assert_eq!(exit, 0);
    assert_eq!(replies.len(), 1, "{replies:?}");
    let child: Value =
        serde_json::from_str(replies[0]["result"]["data"]["child"]["stdout"].as_str().unwrap())
            .unwrap();
    assert_failure(&child, "repository_lease_handoff_refused", "refused");

    let other_repository = "\"$1\" --repo \"$2\" --json branch create other-repository; true";
    let (exit, replies) = child_take(
        &fixture.path,
        &["sh", "-c", other_repository, "sh", binary, other.path.to_str().unwrap()],
    );
    assert_eq!(exit, 0);
    assert_eq!(replies.len(), 1, "{replies:?}");
    let child: Value =
        serde_json::from_str(replies[0]["result"]["data"]["child"]["stdout"].as_str().unwrap())
            .unwrap();
    assert_failure(&child, "repository_lease_handoff_refused", "refused");
}

#[test]
fn forged_and_released_handoff_environment_is_refused() {
    let fixture = common::repository();
    let common = fixture.repo.path().canonicalize().unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_gv"))
        .args(["--repo", fixture.path.to_str().unwrap(), "--json", "branch", "create", "forged"])
        .env("GITVANE_LEASE_FD", "98765")
        .env("GITVANE_LEASE_FENCE", "1")
        .env("GITVANE_LEASE_COMMON", &common)
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(4));
    let forged: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_failure(&forged, "repository_lease_handoff_refused", "refused");

    let handoff_file = fixture.temp.path().join("handoff.txt");
    let capture = "printf '%s\\n' \"$GITVANE_LEASE_FD\" \"$GITVANE_LEASE_FENCE\" \"$GITVANE_LEASE_COMMON\" > \"$1\"";
    let (exit, replies) =
        child_take(&fixture.path, &["sh", "-c", capture, "sh", handoff_file.to_str().unwrap()]);
    assert_eq!(exit, 0);
    assert_eq!(replies.len(), 1, "{replies:?}");
    let handoff = std::fs::read_to_string(&handoff_file).unwrap();
    let values: Vec<&str> = handoff.lines().collect();
    assert_eq!(values.len(), 3, "{values:?}");
    let released = Command::new(env!("CARGO_BIN_EXE_gv"))
        .args(["--repo", fixture.path.to_str().unwrap(), "--json", "branch", "create", "released"])
        .env("GITVANE_LEASE_FD", values[0])
        .env("GITVANE_LEASE_FENCE", values[1])
        .env("GITVANE_LEASE_COMMON", values[2])
        .output()
        .unwrap();
    assert_eq!(released.status.code(), Some(4));
    let reply: Value = serde_json::from_slice(&released.stdout).unwrap();
    assert_failure(&reply, "repository_lease_handoff_refused", "refused");
}
