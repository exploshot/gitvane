use crate::common::{self, assert_failure, json_in};
use shared_errors::Error;
use std::fs;
use std::io;
use std::path::Path;
use workspace_runtime::workdir_files::{
    WorkdirFileAction, handoff_verified_workdir_file, open_workdir_file, reveal_workdir_file,
};

const ACTIONS: [&str; 2] = ["open", "reveal"];
const OUTSIDE_FILE: &str = "outside.txt";
const EXECUTABLE_FILE: &str = "script.command";
const OPENER_FAILURE: &str = "platform opener failed";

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
