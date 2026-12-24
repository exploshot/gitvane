#![cfg(unix)]

use super::*;
use shared_types::{
    BranchDeleteRequest, BranchFastForwardRequest, BranchRenameRequest, ResetMode, ResetRequest,
};
use std::process::{Command, Output};

fn git(path: &Path, args: &[&str]) -> Output {
    Command::new("git")
        .current_dir(path)
        .args(args)
        .env("GIT_EDITOR", "true")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_COMMITTER_NAME", "Fixture")
        .env("GIT_COMMITTER_EMAIL", "fixture@example.test")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .output()
        .unwrap()
}

fn success(output: Output) {
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
}

#[test]
fn public_branch_mutations_preserve_real_linked_rebases_and_bisects() {
    let mut cases = 0;
    for rebase in [true, false] {
        let scenario =
            scenario("branch-operation-ownership", &[BRANCH_A, BRANCH_B], |repo, base| {
                let first = branch_file_commit(repo, BRANCH_A, base, "first", "first");
                let second = branch_file_commit(repo, BRANCH_A, first, "second", "second");
                let third = branch_file_commit(repo, BRANCH_A, second, "third", "third");
                branch_commit(repo, BRANCH_B, third);
            });
        let repo = scenario.repo();
        let original = scenario.original(BRANCH_A);
        let next = commit_file(repo, original, "next", "next", "next");
        let linked = scenario.fixture.root().join("held-checkout");
        success(git(
            Path::new(scenario.repo_path()),
            &["worktree", "add", linked.to_str().unwrap(), BRANCH_A],
        ));
        let linked_repo = Repository::open(&linked).unwrap();
        if rebase {
            let editor = common::script_fixture::write_executable(
                &scenario.fixture.root().join("sequence-editor"),
                "#!/bin/sh\nsed '1s/^pick /edit /' \"$1\" > \"$1.new\" && mv \"$1.new\" \"$1\"\n",
            );
            success(
                Command::new("git")
                    .current_dir(&linked)
                    .args(["rebase", "-i", "--force-rebase", MAIN_BRANCH, BRANCH_A])
                    .env("GIT_SEQUENCE_EDITOR", format!("'{}'", editor.display()))
                    .env("GIT_EDITOR", "true")
                    .env("GIT_CONFIG_GLOBAL", "/dev/null")
                    .env("GIT_COMMITTER_NAME", "Fixture")
                    .env("GIT_COMMITTER_EMAIL", "fixture@example.test")
                    .output()
                    .unwrap(),
            );
        } else {
            let base = repo
                .find_commit(original)
                .unwrap()
                .parent(0)
                .unwrap()
                .parent(0)
                .unwrap()
                .parent_id(0)
                .unwrap();
            success(git(&linked, &["bisect", "start", BRANCH_A, &base.to_string()]));
        }
        assert!(linked_repo.head_detached().unwrap());
        let state_file =
            linked_repo.path().join(if rebase { "rebase-merge/head-name" } else { "BISECT_START" });
        let state = fs::read(&state_file).unwrap();
        let head = fs::read(linked_repo.path().join("HEAD")).unwrap();
        for action in ["delete", "rename", "fast-forward", "reset", "restack", "remove-worktree"] {
            let error = match action {
                "delete" => git_engine::delete_branch(
                    scenario.repo_path(),
                    &BranchDeleteRequest {
                        branch_name: BRANCH_A.to_owned(),
                        force: true,
                        expected_tip_oid: None,
                    },
                    git_engine::GitEnvironmentPolicy::ScrubInherited,
                )
                .unwrap_err(),
                "rename" => git_engine::rename_branch(
                    scenario.repo_path(),
                    &BranchRenameRequest {
                        current_name: BRANCH_A.to_owned(),
                        new_name: "renamed".to_owned(),
                    },
                )
                .unwrap_err(),
                "fast-forward" => git_engine::fast_forward_branch(
                    scenario.repo_path(),
                    &BranchFastForwardRequest {
                        branch_name: BRANCH_A.to_owned(),
                        target: Some(next.to_string()),
                        expected_tip_oid: Some(original.to_string()),
                    },
                )
                .unwrap_err(),
                "reset" => git_engine::reset_branch(
                    scenario.repo_path(),
                    &ResetRequest {
                        branch_name: BRANCH_A.to_owned(),
                        target_oid: next.to_string(),
                        target_expression: None,
                        mode: ResetMode::Hard,
                        expected_oid: None,
                        confirm_without_backup: false,
                        confirmed_unsaved_paths: Vec::new(),
                    },
                    git_engine::GitEnvironmentPolicy::ScrubInherited,
                )
                .unwrap_err(),
                "restack" => {
                    apply_with(&scenario, &(), &mut RecordingJournal::default()).unwrap_err()
                }
                "remove-worktree" => crate::common::remove_branch_and_worktree(
                    scenario.repo_path(),
                    MAIN_BRANCH,
                    &shared_types::BranchRemovalRequest {
                        branch_name: BRANCH_A.to_owned(),
                        observed_tip_oid: original.to_string(),
                        observed_verdict: shared_types::BranchHygieneVerdict::Fresh,
                    },
                    git_engine::GitEnvironmentPolicy::ScrubInherited,
                )
                .unwrap_err(),
                _ => unreachable!(),
            };
            match action {
                "delete" => assert!(matches!(error, Error::BranchMutationRefused { .. })),
                "rename" => assert!(matches!(error, Error::BranchRenameRefused { .. })),
                "fast-forward" => assert!(matches!(error, Error::BranchFastForwardRefused { .. })),
                "reset" => assert!(matches!(error, Error::ResetRefused { .. })),
                "remove-worktree" => assert!(matches!(error, Error::BranchRemoval { .. })),
                "restack" => {
                    assert!(error.to_string().contains(linked.to_str().unwrap()), "{error}")
                }
                _ => unreachable!(),
            }
            assert_eq!(tip(repo, BRANCH_A), original, "{action}, rebase={rebase}");
            assert_eq!(fs::read(&state_file).unwrap(), state);
            assert_eq!(fs::read(linked_repo.path().join("HEAD")).unwrap(), head);
            cases += 1;
        }
        if rebase {
            success(git(&linked, &["rebase", "--continue"]));
        } else {
            success(git(&linked, &["bisect", "reset"]));
        }
        assert_eq!(linked_repo.state(), RepositoryState::Clean);
        assert_eq!(linked_repo.head().unwrap().shorthand().unwrap(), BRANCH_A);
    }
    assert_eq!(cases, 12);
}
