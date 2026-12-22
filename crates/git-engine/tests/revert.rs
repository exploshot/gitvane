use crate::common;

use std::path::Path;

use common::{
    bare_remote::{BareRemoteFixture, DIRTY_CONTENT, MAIN_REF, TRACKED_FILE},
    commit_all, test_signature, write_file,
};
use git_engine::{continue_revert, revert_commit, revert_commit_aborting_conflicts};
use git2::{Oid, Repository, build::CheckoutBuilder};
use shared_errors::Error;
use shared_types::RevertRequest;

const FILE_A: &str = "alpha.txt";
const FILE_B: &str = "beta.txt";
const CONTENT_A: &str = "alpha content\n";
const CONTENT_B: &str = "beta content\n";
const MESSAGE_A: &str = "add alpha";
const MESSAGE_B: &str = "add beta";
const MERGE_MESSAGE: &str = "merge side into main";
const SIDE_BRANCH: &str = "side";
const SIDE_REF: &str = "refs/heads/side";
const CONFLICTING_LEFT: &str = "left rewrite\n";
const CONFLICTING_RIGHT: &str = "right rewrite\n";
const MESSAGE_LEFT: &str = "rewrite left";
const MESSAGE_RIGHT: &str = "rewrite right";
const USER_NAME_KEY: &str = "user.name";
const USER_EMAIL_KEY: &str = "user.email";
const USER_NAME: &str = "Revert Author";
const USER_EMAIL: &str = "revert@example.test";
const PREPARE_COMMIT_MSG_HOOK: &str = "prepare-commit-msg";
const HOOK_EDIT: &str = "edited by rejecting hook\n";
const FIRST_MAINLINE: u32 = 1;
const SINGLE_PARENT: usize = 1;
const FIRST_PARENT: usize = 0;

fn fixture(name: &str) -> BareRemoteFixture {
    let fixture = BareRemoteFixture::new(name);
    let mut config = fixture.local.config().unwrap();
    config.set_str(USER_NAME_KEY, USER_NAME).unwrap();
    config.set_str(USER_EMAIL_KEY, USER_EMAIL).unwrap();
    fixture
}

fn repo_path(fixture: &BareRemoteFixture) -> String {
    fixture.local.workdir().unwrap().to_str().unwrap().to_string()
}

fn reopen(fixture: &BareRemoteFixture) -> Repository {
    Repository::open(fixture.local.workdir().unwrap()).unwrap()
}

fn stage(repo: &Repository, path: &str, content: &str) {
    write_file(repo.workdir().unwrap(), path, content);
    let mut index = repo.index().unwrap();
    index.add_path(Path::new(path)).unwrap();
    index.write().unwrap();
}

fn advance(repo: &Repository, path: &str, content: &str, message: &str) -> Oid {
    stage(repo, path, content);
    let parent = repo.head().unwrap().target().unwrap();
    commit_all(repo, message, Some(parent))
}

fn checkout(repo: &Repository, refname: &str) {
    let object = repo.revparse_single(refname).unwrap();
    let mut builder = CheckoutBuilder::new();
    builder.force().remove_untracked(true);
    repo.checkout_tree(&object, Some(&mut builder)).unwrap();
    repo.set_head(refname).unwrap();
}

fn commit_merge(repo: &Repository, message: &str, first: Oid, second: Oid) -> Oid {
    let mut index = repo.index().unwrap();
    let tree_oid = index.write_tree().unwrap();
    let tree = repo.find_tree(tree_oid).unwrap();
    let signature = test_signature();
    let first = repo.find_commit(first).unwrap();
    let second = repo.find_commit(second).unwrap();
    repo.commit(Some(MAIN_REF), &signature, &signature, message, &tree, &[&first, &second]).unwrap()
}

fn request(commit_oid: Oid, mainline_parent_index: u32) -> RevertRequest {
    RevertRequest {
        commit_oid: commit_oid.to_string(),
        mainline_parent_index: Some(mainline_parent_index),
    }
}

fn linear_history(fixture: &BareRemoteFixture) -> (Oid, Oid) {
    let repo = &fixture.local;
    let alpha = advance(repo, FILE_A, CONTENT_A, MESSAGE_A);
    let beta = advance(repo, FILE_B, CONTENT_B, MESSAGE_B);
    (alpha, beta)
}

fn merge_history(fixture: &BareRemoteFixture) -> (Oid, Oid, Oid) {
    let repo = &fixture.local;
    let base = repo.head().unwrap().target().unwrap();
    let alpha = advance(repo, FILE_A, CONTENT_A, MESSAGE_A);
    repo.branch(SIDE_BRANCH, &repo.find_commit(base).unwrap(), false).unwrap();
    checkout(repo, SIDE_REF);
    let beta = advance(repo, FILE_B, CONTENT_B, MESSAGE_B);
    checkout(repo, MAIN_REF);
    stage(repo, FILE_A, CONTENT_A);
    stage(repo, FILE_B, CONTENT_B);
    let merge = commit_merge(repo, MERGE_MESSAGE, alpha, beta);
    checkout(repo, MAIN_REF);
    (alpha, beta, merge)
}

#[test]
fn revert_of_a_plain_commit_records_the_inverse_and_advances_head() {
    let fixture = fixture("revert-plain");
    let (alpha, beta) = linear_history(&fixture);
    let workdir = fixture.local.workdir().unwrap().to_path_buf();

    let outcome = revert_commit(
        &repo_path(&fixture),
        &request(alpha, FIRST_MAINLINE),
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap();

    let repo = reopen(&fixture);
    let head = repo.head().unwrap().target().unwrap();
    assert_eq!(head.to_string(), outcome.commit_oid);
    let commit = repo.find_commit(head).unwrap();
    assert_eq!(commit.parent_count(), SINGLE_PARENT);
    assert_eq!(commit.parent_id(FIRST_PARENT).unwrap(), beta);
    assert_eq!(commit.summary().unwrap().unwrap(), format!("Revert \"{MESSAGE_A}\""));
    assert!(commit.message().unwrap().contains(&alpha.to_string()));
    assert!(!workdir.join(FILE_A).exists());
    assert_eq!(std::fs::read_to_string(workdir.join(FILE_B)).unwrap(), CONTENT_B);
}

#[test]
fn revert_of_a_merge_commit_with_the_first_mainline_index_restores_the_first_parent_tree() {
    let fixture = fixture("revert-merge-first");
    let (alpha, _, merge) = merge_history(&fixture);
    let alpha_tree = fixture.local.find_commit(alpha).unwrap().tree_id();
    let workdir = fixture.local.workdir().unwrap().to_path_buf();

    revert_commit(
        &repo_path(&fixture),
        &request(merge, FIRST_MAINLINE),
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap();

    let repo = reopen(&fixture);
    let commit = repo.head().unwrap().peel_to_commit().unwrap();
    assert_eq!(commit.parent_id(FIRST_PARENT).unwrap(), merge);
    assert_eq!(commit.tree_id(), alpha_tree);
    assert_eq!(std::fs::read_to_string(workdir.join(FILE_A)).unwrap(), CONTENT_A);
    assert!(!workdir.join(FILE_B).exists());
}

#[test]
fn gui_revert_conflict_aborts_and_reports_typed_conflict() {
    let fixture = fixture("gui-revert-conflict");
    let repo = &fixture.local;
    let left = advance(repo, TRACKED_FILE, CONFLICTING_LEFT, MESSAGE_LEFT);
    let right = advance(repo, TRACKED_FILE, CONFLICTING_RIGHT, MESSAGE_RIGHT);

    let result = revert_commit_aborting_conflicts(
        &repo_path(&fixture),
        &request(left, FIRST_MAINLINE),
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    );

    match result {
        Err(Error::RevertConflict { paths, .. }) => {
            assert!(!paths.is_empty());
            assert!(paths.contains(&TRACKED_FILE.to_owned()));
        }
        other => panic!("{other:?}"),
    }
    let repo = reopen(&fixture);
    assert_eq!(repo.state(), git2::RepositoryState::Clean);
    assert_eq!(repo.head().unwrap().target(), Some(right));
    assert!(!repo.index().unwrap().has_conflicts());
    assert_eq!(
        std::fs::read_to_string(repo.workdir().unwrap().join(TRACKED_FILE)).unwrap(),
        CONFLICTING_RIGHT
    );
}

#[test]
fn conflicted_revert_continues_after_staging_the_resolution() {
    let fixture = fixture("revert-conflict-continue");
    let repo = &fixture.local;
    let left = advance(repo, TRACKED_FILE, CONFLICTING_LEFT, MESSAGE_LEFT);
    let right = advance(repo, TRACKED_FILE, CONFLICTING_RIGHT, MESSAGE_RIGHT);

    let error = revert_commit(
        &repo_path(&fixture),
        &request(left, FIRST_MAINLINE),
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap_err();
    assert!(matches!(error, Error::RevertConflict { .. }));
    stage(repo, TRACKED_FILE, CONTENT_A);
    let outcome =
        continue_revert(&repo_path(&fixture), git_engine::GitEnvironmentPolicy::ScrubInherited)
            .unwrap();

    let repo = reopen(&fixture);
    let head = repo.head().unwrap().peel_to_commit().unwrap();
    assert_eq!(head.id().to_string(), outcome.commit_oid);
    assert_eq!(head.parent_id(FIRST_PARENT).unwrap(), right);
    assert_eq!(repo.state(), git2::RepositoryState::Clean);
    assert!(!repo.index().unwrap().has_conflicts());
}

#[cfg(unix)]
#[test]
fn failing_prepare_commit_msg_hook_preserves_tracked_edits_for_cli_and_gui_revert() {
    for (name, gui) in [("revert-hook-cli", false), ("revert-hook-gui", true)] {
        let fixture = fixture(name);
        let (alpha, beta) = linear_history(&fixture);
        let hook = fixture.local.path().join("hooks").join(PREPARE_COMMIT_MSG_HOOK);
        common::script_fixture::write_executable(
            &hook,
            &format!("#!/bin/sh\nprintf '%s' '{HOOK_EDIT}' > {FILE_B}\nexit 1\n"),
        );
        let workdir = fixture.local.workdir().unwrap();

        let result = if gui {
            revert_commit_aborting_conflicts(
                &repo_path(&fixture),
                &request(alpha, FIRST_MAINLINE),
                git_engine::GitEnvironmentPolicy::ScrubInherited,
            )
        } else {
            revert_commit(
                &repo_path(&fixture),
                &request(alpha, FIRST_MAINLINE),
                git_engine::GitEnvironmentPolicy::ScrubInherited,
            )
        };

        assert!(matches!(result, Err(Error::RevertRefused { .. })), "{result:?}");
        let repo = reopen(&fixture);
        assert_eq!(repo.head().unwrap().target(), Some(beta));
        assert_eq!(std::fs::read_to_string(workdir.join(FILE_B)).unwrap(), HOOK_EDIT);
    }
}

#[test]
fn revert_refuses_a_dirty_worktree() {
    let fixture = fixture("revert-dirty");
    let (alpha, beta) = linear_history(&fixture);
    fixture.dirty_worktree();

    let result = revert_commit(
        &repo_path(&fixture),
        &request(alpha, FIRST_MAINLINE),
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    );

    assert!(matches!(result, Err(Error::RevertRefused { .. })), "{result:?}");
    let repo = reopen(&fixture);
    assert_eq!(repo.head().unwrap().target().unwrap(), beta);
    let workdir = repo.workdir().unwrap().to_path_buf();
    assert_eq!(std::fs::read_to_string(workdir.join(TRACKED_FILE)).unwrap(), DIRTY_CONTENT);
}

#[test]
fn scrubbed_revert_accepts_role_configuration_without_user_identity() {
    let fixture = fixture("role-identity");
    let oid = advance(&fixture.local, FILE_A, CONTENT_A, MESSAGE_A);
    let mut config = fixture.local.config().unwrap();
    config.remove(USER_NAME_KEY).unwrap();
    config.remove(USER_EMAIL_KEY).unwrap();
    for role in ["author", "committer"] {
        config.set_str(&format!("{role}.name"), USER_NAME).unwrap();
        config.set_str(&format!("{role}.email"), USER_EMAIL).unwrap();
    }
    let outcome = revert_commit(
        &repo_path(&fixture),
        &RevertRequest { commit_oid: oid.to_string(), mainline_parent_index: None },
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap();
    let commit = fixture.local.find_commit(Oid::from_str(&outcome.commit_oid).unwrap()).unwrap();
    assert_eq!(commit.author().name().unwrap(), USER_NAME);
    assert_eq!(commit.committer().email().unwrap(), USER_EMAIL);
}
