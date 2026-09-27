#![cfg(unix)]

use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::Command;

use git2::Repository;
use git_engine::{create_commit, GitEnvironmentPolicy};
use shared_types::{CommitRequest, Signature};

const TRACKED_FILE: &str = "tracked.txt";
const HOOK_STDOUT: &str = "pre-commit notice on stdout\n";
const HOOK_STDERR: &str = "pre-commit notice on stderr\n";
const HOOK_BODY: &str = "#!/bin/sh\nprintf 'pre-commit notice on stdout\\n'\nprintf 'pre-commit notice on stderr\\n' >&2\n";

fn repository() -> (tempfile::TempDir, Repository) {
    let directory = tempfile::tempdir().expect("temporary directory");
    let repo = Repository::init(directory.path()).expect("repository");
    let mut config = repo.config().expect("configuration");
    config.set_str("user.name", "Hook Output Test").expect("name");
    config.set_str("user.email", "hook@example.test").expect("email");
    let hook = repo.path().join("hooks/pre-commit");
    std::fs::write(&hook, HOOK_BODY).expect("hook");
    std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).expect("permissions");
    std::fs::write(directory.path().join(TRACKED_FILE), "content\n").expect("tracked file");
    let mut index = repo.index().expect("index");
    index.add_path(Path::new(TRACKED_FILE)).expect("stage");
    index.write().expect("write index");
    (directory, repo)
}

#[test]
fn successful_hook_output_matches_stock_git() {
    let (cli_directory, _) = repository();
    let stock = Command::new("git")
        .arg("-C")
        .arg(cli_directory.path())
        .args(["commit", "--quiet", "-m", "message"])
        .output()
        .expect("stock git commit");
    assert!(stock.status.success(), "{stock:?}");
    assert!(stock.stdout.is_empty(), "{stock:?}");
    assert_eq!(stock.stderr, [HOOK_STDOUT, HOOK_STDERR].concat().as_bytes());

    let (gui_directory, _) = repository();
    let request = CommitRequest {
        message: "message".to_owned(),
        author: Signature {
            name: "Hook Output Test".to_owned(),
            email: "hook@example.test".to_owned(),
            timestamp: 1_700_000_000,
            offset_minutes: 0,
        },
        author_date: None,
        committer_date: None,
        no_verify: false,
    };
    let result = create_commit(
        gui_directory.path().to_str().expect("path"),
        &request,
        GitEnvironmentPolicy::ScrubInherited,
    )
    .expect("GitVane commit");
    assert_eq!(result.stdout.as_deref(), Some(std::str::from_utf8(&stock.stdout).expect("stdout")));
    assert_eq!(result.stderr.as_deref(), Some(std::str::from_utf8(&stock.stderr).expect("stderr")));
}
