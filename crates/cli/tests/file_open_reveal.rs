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
    WorkdirFileAction, handoff_verified_workdir_file, open_workdir_file, reveal_workdir_file,
};

const ACTIONS: [&str; 2] = ["open", "reveal"];
const OUTSIDE_FILE: &str = "outside.txt";
const EXECUTABLE_FILE: &str = "script.command";
#[cfg(target_os = "macos")]
const OPENER_PROGRAM: &str = "open";
#[cfg(target_os = "linux")]
const OPENER_PROGRAM: &str = "xdg-open";
#[cfg(debug_assertions)]
const TEST_FILE_ACTION_GATE: &str = "GITVANE_TEST_FILE_ACTION_GATE";
#[cfg(debug_assertions)]
const TEST_FILE_HANDOFF_GATE: &str = "GITVANE_TEST_FILE_HANDOFF_GATE";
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
