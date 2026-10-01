#![cfg(unix)]

use std::{env, path::Path, process::Command};

use crate::common::script_fixture;

const GIT: &str = "git";
const EXPECTED_ADD_PATH_COUNT: usize = 3;
const FILE_CONTENT: &str = "committed\n";
const ISOLATED_WORKTREE_HOOK_TEST: &str = "GITVANE_WORKTREE_HOOK_ISOLATED";

fn git(directory: &Path, args: &[&str]) {
    let output = Command::new(GIT).arg("-C").arg(directory).args(args).output().expect("git runs");
    assert!(output.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&output.stderr));
}

#[test]
fn worktree_add_paths_succeed_without_hook_or_git_hook_subcommand() {
    if env::var_os(ISOLATED_WORKTREE_HOOK_TEST).is_none() {
        let output = Command::new(env::current_exe().expect("test executable"))
            .args([
                "--exact",
                "worktree_hook_compatibility::worktree_add_paths_succeed_without_hook_or_git_hook_subcommand",
                "--nocapture",
            ])
            .env(ISOLATED_WORKTREE_HOOK_TEST, "1")
            .output()
            .expect("isolated fixture runs");
        assert!(
            output.status.success(),
            "{}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(String::from_utf8_lossy(&output.stdout).contains("1 passed"));
        return;
    }
    let root = tempfile::tempdir().expect("temporary directory exists");
    git(root.path(), &["init", "-q", "-b", "main"]);
    git(root.path(), &["config", "user.name", "Test"]);
    git(root.path(), &["config", "user.email", "test@example.test"]);
    git(root.path(), &["config", "core.hooksPath", "absent-hooks"]);
    std::fs::write(root.path().join("file.txt"), FILE_CONTENT).expect("fixture file is writable");
    git(root.path(), &["add", "."]);
    git(root.path(), &["commit", "-qm", "initial"]);
    let repo = git2::Repository::open(root.path()).expect("repository opens");
    let commit = repo.head().expect("HEAD exists").peel_to_commit().expect("commit exists");
    repo.branch("existing", &commit, false).expect("existing branch is created");

    let search_path = env::var_os("PATH").expect("PATH is available");
    let real_git = env::split_paths(&search_path)
        .map(|directory| directory.join(GIT))
        .find(|candidate| candidate.is_file())
        .expect("Git executable is on PATH");
    let shim_directory = tempfile::tempdir().expect("shim directory exists");
    let shim = shim_directory.path().join(GIT);
    script_fixture::write_executable(
        &shim,
        "#!/bin/sh\nfor argument in \"$@\"; do\n  if [ \"$argument\" = hook ]; then exit 1; fi\ndone\nexec \"$REAL_GIT\" \"$@\"\n",
    );
    let paths = [shim_directory.path().to_path_buf()]
        .into_iter()
        .chain(env::split_paths(&search_path))
        .collect::<Vec<_>>();
    unsafe { env::set_var("PATH", env::join_paths(paths).expect("shim PATH is valid")) };
    unsafe { env::set_var("REAL_GIT", real_git) };

    let cases = ["existing", "from-start", "revision"];
    assert_eq!(cases.len(), EXPECTED_ADD_PATH_COUNT);
    for case in cases {
        let name = format!("linked-{case}");
        let repo_path = root.path().to_str().expect("UTF-8 repository path");
        let result = match case {
            "existing" => git_engine::add_worktree(
                repo_path,
                &name,
                &name,
                "existing",
                git_engine::GitEnvironmentPolicy::ScrubInherited,
            ),
            "from-start" => git_engine::add_worktree_from_start(
                repo_path,
                &name,
                &name,
                &name,
                "HEAD",
                git_engine::GitEnvironmentPolicy::ScrubInherited,
            ),
            "revision" => git_engine::add_worktree_at_revision(
                repo_path,
                &name,
                &name,
                "HEAD",
                git_engine::GitEnvironmentPolicy::ScrubInherited,
            ),
            _ => unreachable!(),
        };
        let state = result.expect("worktree creation does not need git hook run");
        assert_eq!(
            std::fs::read_to_string(Path::new(&state.worktree.path).join("file.txt"))
                .expect("checkout created the file"),
            FILE_CONTENT
        );
    }
}
