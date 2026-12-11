use crate::common::{self, assert_failure, json_in};
use shared_errors::Error;
use std::fs;
use std::io;
#[cfg(debug_assertions)]
use std::os::unix::net::UnixListener;
use std::path::Path;
#[cfg(debug_assertions)]
use std::process::{Command, Output, Stdio};
#[cfg(debug_assertions)]
use std::thread;
#[cfg(debug_assertions)]
use std::time::{Duration, Instant};
use workspace_runtime::workdir_files::{
    WorkdirFileAction, handoff_verified_workdir_file, open_bound_workdir_file, open_workdir_file,
    reveal_bound_workdir_file, reveal_workdir_file,
};

const ACTIONS: [&str; 2] = ["open", "reveal"];
const OUTSIDE_FILE: &str = "outside.txt";
const FILE_ALIAS: &str = "alias.txt";
const EXECUTABLE_FILE: &str = "script.command";
const OPENER_FAILURE: &str = "platform opener failed";
#[cfg(any(target_os = "linux", target_os = "macos"))]
const OPENER_ARGS_ENV: &str = "GITVANE_TEST_OPENER_ARGS";
#[cfg(any(target_os = "linux", target_os = "macos"))]
const OPENER_ARGS_FILE: &str = "opener-args.txt";
#[cfg(any(target_os = "linux", target_os = "macos"))]
const OPENER_SCRIPT: &str = "#!/bin/sh\nprintf '%s\\n' \"$@\" > \"$GITVANE_TEST_OPENER_ARGS\"\n";
#[cfg(any(target_os = "linux", target_os = "macos"))]
const FAILING_OPENER_SCRIPT: &str = "#!/bin/sh\nexit 1\n";
#[cfg(target_os = "macos")]
const OPENER_PROGRAM: &str = "open";
#[cfg(target_os = "linux")]
const OPENER_PROGRAM: &str = "xdg-open";
#[cfg(debug_assertions)]
const TEST_FILE_ACTION_GATE: &str = "GITVANE_TEST_FILE_ACTION_GATE";
#[cfg(debug_assertions)]
const TEST_FILE_HANDOFF_GATE: &str = "GITVANE_TEST_FILE_HANDOFF_GATE";
#[cfg(debug_assertions)]
const TEST_FILE_BOUND_GATE: &str = "GITVANE_TEST_FILE_BOUND_GATE";
#[cfg(debug_assertions)]
const TEST_FILE_OPENER_FAILURE: &str = "GITVANE_TEST_FILE_OPENER_FAILURE";
#[cfg(debug_assertions)]
const TEST_FAILURE_ENABLED: &str = "1";
#[cfg(debug_assertions)]
const GATE_SOCKET: &str = "file-action.sock";
#[cfg(debug_assertions)]
const GATE_WAIT: Duration = Duration::from_secs(10);
#[cfg(debug_assertions)]
const GATE_POLL: Duration = Duration::from_millis(10);
#[cfg(debug_assertions)]
const GATE_RELEASE: [u8; 1] = [1];

#[cfg(debug_assertions)]
fn json_at_file_action_gate(
    repository: &Path,
    action: &str,
    gate: &str,
    change: impl FnOnce(),
) -> (i32, serde_json::Value) {
    use std::io::Write;

    let socket = repository.parent().unwrap().join(GATE_SOCKET);
    let listener = UnixListener::bind(&socket).unwrap();
    listener.set_nonblocking(true).unwrap();
    let child = Command::new(env!("CARGO_BIN_EXE_gv"))
        .arg("--repo")
        .arg(repository)
        .arg("--json")
        .args(["git", "file", action, common::TRACKED])
        .env(gate, &socket)
        .env(TEST_FILE_OPENER_FAILURE, TEST_FAILURE_ENABLED)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let deadline = Instant::now() + GATE_WAIT;
    let mut stream = loop {
        match listener.accept() {
            Ok((stream, _)) => break stream,
            Err(error)
                if error.kind() == io::ErrorKind::WouldBlock && Instant::now() < deadline =>
            {
                thread::sleep(GATE_POLL);
            }
            Err(error) => panic!("gv did not reach the file action gate: {error}"),
        }
    };
    change();
    stream.write_all(&GATE_RELEASE).unwrap();
    let Output { status, stdout, stderr } = child.wait_with_output().unwrap();
    assert!(stderr.is_empty(), "{}", String::from_utf8_lossy(&stderr));
    (status.code().unwrap(), serde_json::from_slice(&stdout).unwrap())
}

#[test]
fn file_open_and_reveal_handoff_only_the_verified_canonical_file() {
    let fixture = common::repository();
    let expected = fixture.path.join(common::TRACKED).canonicalize().unwrap();
    let repository = fixture.path.to_str().unwrap();
    let mut handed_off = 0;
    open_workdir_file(repository, common::TRACKED, |path| {
        assert_eq!(path, expected);
        handed_off += 1;
        Ok::<(), io::Error>(())
    })
    .unwrap();
    reveal_workdir_file(repository, common::TRACKED, |path| {
        assert_eq!(path, expected);
        handed_off += 1;
        Ok::<(), io::Error>(())
    })
    .unwrap();
    assert_eq!(handed_off, ACTIONS.len());
}

#[test]
fn file_open_and_reveal_bound_handoff_uses_the_admitted_directory() {
    let fixture = common::repository();
    let directory = fs::File::open(&fixture.path).unwrap();
    let expected = fixture.path.join(common::TRACKED).canonicalize().unwrap();
    let mut handed_off = 0;
    open_bound_workdir_file(&directory, &fixture.path, common::TRACKED, |path| {
        assert_eq!(path, expected);
        handed_off += 1;
        Ok::<(), io::Error>(())
    })
    .unwrap();
    reveal_bound_workdir_file(&directory, &fixture.path, common::TRACKED, |path| {
        assert_eq!(path, expected);
        handed_off += 1;
        Ok::<(), io::Error>(())
    })
    .unwrap();
    assert_eq!(handed_off, ACTIONS.len());
}

#[test]
fn file_open_and_reveal_cli_refuse_traversal_git_directory_and_missing_file() {
    let fixture = common::repository();
    fs::write(fixture.temp.path().join(OUTSIDE_FILE), "outside\n").unwrap();
    std::os::unix::fs::symlink(
        fixture.temp.path().join(OUTSIDE_FILE),
        fixture.path.join("escape.txt"),
    )
    .unwrap();
    let cases = [
        ("../outside.txt", "validation", "invalid_input", 2),
        ("escape.txt", "validation", "invalid_input", 2),
        (".git/config", "git_directory_access_refused", "refused", 4),
        ("missing.txt", "validation", "invalid_input", 2),
    ];
    let mut checked = 0;
    for action in ACTIONS {
        for (path, code, class, exit) in cases {
            let (actual_exit, reply) = json_in(&fixture.path, ["git", "file", action, path]);
            assert_eq!(actual_exit, exit, "{reply}");
            assert_failure(&reply, code, class);
            checked += 1;
        }
    }
    assert_eq!(checked, ACTIONS.len() * cases.len());
}

#[test]
fn file_open_refuses_executable_and_reveal_allows_it() {
    use std::os::unix::fs::PermissionsExt;

    let fixture = common::repository();
    let executable = fixture.path.join(EXECUTABLE_FILE);
    fs::write(&executable, "echo safe\n").unwrap();
    fs::set_permissions(&executable, fs::Permissions::from_mode(0o755)).unwrap();
    let (exit, reply) = json_in(&fixture.path, ["git", "file", "open", EXECUTABLE_FILE]);
    assert_eq!(exit, 4, "{reply}");
    assert_failure(&reply, "executable_file_access_refused", "refused");
    let mut revealed = false;
    reveal_workdir_file(fixture.path.to_str().unwrap(), EXECUTABLE_FILE, |path| {
        assert_eq!(path, executable.canonicalize().unwrap());
        revealed = true;
        Ok::<(), io::Error>(())
    })
    .unwrap();
    assert!(revealed);
}

#[test]
fn file_open_and_reveal_refuse_a_changed_path_before_handoff() {
    let mut checked = 0;
    for action in [WorkdirFileAction::Open, WorkdirFileAction::Reveal] {
        let fixture = common::repository();
        let repository = fixture.path.to_str().unwrap();
        let verified = match action {
            WorkdirFileAction::Open => {
                git_engine::resolve_workdir_file_for_open(repository, common::TRACKED).unwrap()
            }
            WorkdirFileAction::Reveal => {
                git_engine::resolve_workdir_file(repository, common::TRACKED).unwrap()
            }
        };
        let target = fixture.path.join(common::TRACKED);
        fs::remove_file(&target).unwrap();
        std::os::unix::fs::symlink(fixture.temp.path().join(OUTSIDE_FILE), &target).unwrap();
        let mut handed_off = false;
        let error = handoff_verified_workdir_file(&verified, action, |_path: &Path| {
            handed_off = true;
            Ok::<(), io::Error>(())
        })
        .unwrap_err();
        assert!(matches!(error, Error::WorkdirFileReplaced { .. }), "{error}");
        assert!(!handed_off);
        checked += 1;
    }
    assert_eq!(checked, ACTIONS.len());
}

#[cfg(debug_assertions)]
#[test]
fn file_open_and_reveal_cli_refuse_a_changed_path_as_json() {
    let mut checked = 0;
    for action in ACTIONS {
        let fixture = common::repository();
        let target = fixture.path.join(common::TRACKED);
        let (exit, reply) =
            json_at_file_action_gate(&fixture.path, action, TEST_FILE_HANDOFF_GATE, || {
                fs::remove_file(&target).unwrap();
                std::os::unix::fs::symlink(fixture.temp.path().join(OUTSIDE_FILE), &target)
                    .unwrap();
            });
        assert_eq!(exit, 4, "{reply}");
        assert_failure(&reply, "workdir_file_replaced", "refused");
        checked += 1;
    }
    assert_eq!(checked, ACTIONS.len());
}

#[cfg(debug_assertions)]
#[test]
fn file_open_and_reveal_cli_refuse_a_replaced_repository_grant_as_json() {
    let mut checked = 0;
    for action in ACTIONS {
        let fixture = common::repository();
        let replacement = common::repository();
        let moved = fixture.temp.path().join("moved-repository");
        let (exit, reply) =
            json_at_file_action_gate(&fixture.path, action, TEST_FILE_ACTION_GATE, || {
                fs::rename(&fixture.path, &moved).unwrap();
                fs::rename(&replacement.path, &fixture.path).unwrap();
            });
        assert_eq!(exit, 4, "{reply}");
        assert_failure(&reply, "repository_not_in_session", "refused");
        checked += 1;
    }
    assert_eq!(checked, ACTIONS.len());
}

#[cfg(debug_assertions)]
#[test]
fn file_open_and_reveal_cli_refuse_a_repository_swap_during_bound_resolution() {
    let mut checked = 0;
    for action in ACTIONS {
        let fixture = common::repository();
        let replacement = common::repository();
        let moved = fixture.temp.path().join("moved-repository");
        let (exit, reply) =
            json_at_file_action_gate(&fixture.path, action, TEST_FILE_BOUND_GATE, || {
                fs::rename(&fixture.path, &moved).unwrap();
                fs::rename(&replacement.path, &fixture.path).unwrap();
            });
        assert_eq!(exit, 4, "{reply}");
        assert_failure(&reply, "workdir_file_replaced", "refused");
        checked += 1;
    }
    assert_eq!(checked, ACTIONS.len());
}

#[cfg(debug_assertions)]
#[test]
fn file_open_and_reveal_cli_refuse_a_repository_swap_after_bound_resolution() {
    let mut checked = 0;
    for action in ACTIONS {
        let fixture = common::repository();
        let replacement = common::repository();
        let replacement_file = replacement.path.join(common::TRACKED);
        fs::remove_file(&replacement_file).unwrap();
        fs::hard_link(fixture.path.join(common::TRACKED), &replacement_file).unwrap();
        let moved = fixture.temp.path().join("moved-repository");
        let (exit, reply) =
            json_at_file_action_gate(&fixture.path, action, TEST_FILE_HANDOFF_GATE, || {
                fs::rename(&fixture.path, &moved).unwrap();
                fs::rename(&replacement.path, &fixture.path).unwrap();
            });
        assert_eq!(exit, 3, "{reply}");
        assert_failure(&reply, "repository_path_unavailable", "not_found");
        checked += 1;
    }
    assert_eq!(checked, ACTIONS.len());
}

#[test]
fn file_open_and_reveal_return_platform_opener_failures() {
    let fixture = common::repository();
    let repository = fixture.path.to_str().unwrap();
    let open_error = open_workdir_file(repository, common::TRACKED, |_path| {
        Err::<(), _>(io::Error::other(OPENER_FAILURE))
    })
    .unwrap_err();
    let reveal_error = reveal_workdir_file(repository, common::TRACKED, |_path| {
        Err::<(), _>(io::Error::other(OPENER_FAILURE))
    })
    .unwrap_err();
    for (action, error) in [("opened", open_error), ("revealed", reveal_error)] {
        let Error::Ipc { detail } = error else {
            panic!("{action} failure was not propagated");
        };
        assert!(detail.contains(OPENER_FAILURE), "{detail}");
        assert!(detail.contains(action), "{detail}");
    }
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
#[test]
fn file_open_and_reveal_dispatch_to_the_platform_opener_and_report_exit_failures() {
    use std::os::unix::fs::PermissionsExt;

    let fixture = common::repository();
    let binary_dir = fixture.temp.path().join("bin");
    fs::create_dir(&binary_dir).unwrap();
    let opener = binary_dir.join(OPENER_PROGRAM);
    fs::write(&opener, OPENER_SCRIPT).unwrap();
    fs::set_permissions(&opener, fs::Permissions::from_mode(0o700)).unwrap();
    let recorded = fixture.temp.path().join(OPENER_ARGS_FILE);
    let inherited_path = std::env::var_os("PATH").unwrap();
    let path = std::env::join_paths(
        std::iter::once(binary_dir.clone()).chain(std::env::split_paths(&inherited_path)),
    )
    .unwrap();
    let expected_path = fixture.path.join(common::TRACKED).canonicalize().unwrap();
    let expected_file = expected_path.to_str().unwrap();

    for action in ACTIONS {
        let output = Command::new(env!("CARGO_BIN_EXE_gv"))
            .arg("--repo")
            .arg(&fixture.path)
            .arg("--json")
            .args(["git", "file", action, common::TRACKED])
            .env("PATH", &path)
            .env(OPENER_ARGS_ENV, &recorded)
            .output()
            .unwrap();
        assert!(output.stderr.is_empty());
        assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stdout));
        let actual = fs::read_to_string(&recorded).unwrap();
        #[cfg(target_os = "macos")]
        let expected =
            if action == "open" { vec![expected_file] } else { vec!["-R", expected_file] };
        #[cfg(target_os = "linux")]
        let expected = if action == "open" {
            vec![expected_file]
        } else {
            vec![expected_path.parent().unwrap().to_str().unwrap()]
        };
        assert_eq!(actual.lines().collect::<Vec<_>>(), expected, "{action}");
    }

    fs::write(&opener, FAILING_OPENER_SCRIPT).unwrap();
    for action in ACTIONS {
        let output = Command::new(env!("CARGO_BIN_EXE_gv"))
            .arg("--repo")
            .arg(&fixture.path)
            .arg("--json")
            .args(["git", "file", action, common::TRACKED])
            .env("PATH", &path)
            .output()
            .unwrap();
        assert!(output.stderr.is_empty());
        assert_eq!(output.status.code(), Some(common::INTERNAL_EXIT));
        let reply: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_failure(&reply, "ipc", "internal");
        assert!(reply["message"].as_str().unwrap().contains("system opener exited unsuccessfully"));
    }
}

#[cfg(debug_assertions)]
#[test]
fn file_open_and_reveal_cli_return_platform_opener_failures_as_json() {
    let fixture = common::repository();
    let mut checked = 0;
    for action in ACTIONS {
        let output = Command::new(env!("CARGO_BIN_EXE_gv"))
            .arg("--repo")
            .arg(&fixture.path)
            .arg("--json")
            .args(["git", "file", action, common::TRACKED])
            .env(TEST_FILE_OPENER_FAILURE, TEST_FAILURE_ENABLED)
            .output()
            .unwrap();
        assert!(output.stderr.is_empty());
        let reply: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(output.status.code(), Some(common::INTERNAL_EXIT), "{reply}");
        assert_failure(&reply, "ipc", "internal");
        assert!(reply["message"].as_str().unwrap().contains(OPENER_FAILURE), "{reply}");
        checked += 1;
    }
    assert_eq!(checked, ACTIONS.len());
}

#[cfg(debug_assertions)]
#[test]
fn file_open_and_reveal_cli_resolve_internal_file_symlinks() {
    let fixture = common::repository();
    std::os::unix::fs::symlink(common::TRACKED, fixture.path.join(FILE_ALIAS)).unwrap();
    let mut checked = 0;
    for action in ACTIONS {
        let output = Command::new(env!("CARGO_BIN_EXE_gv"))
            .arg("--repo")
            .arg(&fixture.path)
            .arg("--json")
            .args(["git", "file", action, FILE_ALIAS])
            .env(TEST_FILE_OPENER_FAILURE, TEST_FAILURE_ENABLED)
            .output()
            .unwrap();
        assert!(output.stderr.is_empty());
        let reply: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(output.status.code(), Some(common::INTERNAL_EXIT), "{reply}");
        assert_failure(&reply, "ipc", "internal");
        checked += 1;
    }
    assert_eq!(checked, ACTIONS.len());
}
