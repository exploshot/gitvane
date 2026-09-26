use crate::common;

use common::{gv_in, repository};
use std::process::Command;

const MISSING_PATH: &str = "nope.txt";
const GIT_PATHSPEC_EXIT: i32 = 128;

#[test]
fn nonexistent_untracked_path_matches_git_add() {
    let fixture = repository();
    let before = Command::new("git")
        .arg("-C")
        .arg(&fixture.path)
        .args(["status", "--porcelain=v2"])
        .output()
        .unwrap();
    assert!(before.status.success());

    let git = Command::new("git")
        .arg("-C")
        .arg(&fixture.path)
        .args(["add", MISSING_PATH])
        .output()
        .unwrap();
    let gv = gv_in(&fixture.path, ["stage", MISSING_PATH]);

    assert_eq!(git.status.code(), Some(GIT_PATHSPEC_EXIT));
    assert_eq!(gv.status.code(), git.status.code());
    assert!(git.stdout.is_empty());
    assert!(gv.stdout.is_empty());
    let git_error = String::from_utf8(git.stderr).unwrap();
    let gv_error = String::from_utf8(gv.stderr).unwrap();
    let pathspec_error = format!("pathspec '{MISSING_PATH}' did not match any files");
    assert!(git_error.contains(&pathspec_error), "{git_error}");
    assert!(gv_error.contains(&pathspec_error), "{gv_error}");

    let after = Command::new("git")
        .arg("-C")
        .arg(&fixture.path)
        .args(["status", "--porcelain=v2"])
        .output()
        .unwrap();
    assert!(after.status.success());
    assert_eq!(after.stdout, before.stdout);
}
