use crate::common;
use crate::common::assert_failure;
use crate::common::json_in;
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

#[tokio::test]
async fn file_open_and_reveal_cli_refuse_a_replaced_repository_grant_as_json() {
    use gitvane_cli::commands::git::{FileCommand, GitCommand};

    let mut checked = 0;
    for action in ACTIONS {
        let fixture = common::repository();
        let replacement = common::repository();
        let global =
            gitvane_cli::GlobalArgs { repo: Some(fixture.path.clone()), ..Default::default() };
        let target = gitvane_cli::Target::open(&global).await.unwrap();
        let moved = fixture.temp.path().join("moved-repository");
        fs::rename(&fixture.path, &moved).unwrap();
        fs::rename(&replacement.path, &fixture.path).unwrap();
        let command = match action {
            "open" => FileCommand::Open { path: common::TRACKED.to_owned() },
            "reveal" => FileCommand::Reveal { path: common::TRACKED.to_owned() },
            other => panic!("unexpected action: {other}"),
        };
        let failure = gitvane_cli::commands::git::run(GitCommand::File { command }, &target, false)
            .await
            .unwrap_err();
        assert_eq!(failure.exit_code(), 4);
        let reply = gitvane_cli::Reply::failure(&failure);
        let reply = serde_json::from_str(&reply.to_json().unwrap()).unwrap();
        assert_failure(&reply, "repository_not_in_session", "refused");
        checked += 1;
    }
    assert_eq!(checked, ACTIONS.len());
}
