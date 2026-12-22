use crate::common;

use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
};

use common::{
    bare_remote::{BareRemoteFixture, DIRTY_CONTENT, MAIN_REF, TRACKED_FILE},
    commit_all, test_signature, write_file,
};
use git_engine::{
    abort_revert, continue_revert, revert_commit, revert_commit_aborting_conflicts,
    revert_commit_consequence,
};
use git2::{Oid, Repository, build::CheckoutBuilder};
use shared_errors::Error;
use shared_types::{ConsequenceBlocker, RevertRequest};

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
const USER_USE_CONFIG_ONLY: &str = "user.useConfigOnly";
const PREPARE_COMMIT_MSG_HOOK: &str = "prepare-commit-msg";
const HOOK_EDIT: &str = "edited by rejecting hook\n";
const GIT_DIRECTORY: &str = ".git";
const FIRST_MAINLINE: u32 = 1;
const SECOND_MAINLINE: u32 = 2;
const ZERO_MAINLINE: u32 = 0;
const BEYOND_MAINLINE: u32 = 3;
const MERGE_PARENT_COUNT: u32 = 2;
const SINGLE_PARENT: usize = 1;
const SINGLE_ENTRY: usize = 1;
const FIRST_PARENT: usize = 0;
const FIRST_ENTRY: usize = 0;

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

fn snapshot(workdir: &Path) -> BTreeMap<String, String> {
    let mut files = BTreeMap::new();
    for entry in std::fs::read_dir(workdir).unwrap() {
        let entry = entry.unwrap();
        let name = entry.file_name().to_string_lossy().into_owned();
        if name == GIT_DIRECTORY || !entry.file_type().unwrap().is_file() {
            continue;
        }
        files.insert(name, std::fs::read_to_string(entry.path()).unwrap());
    }
    files
}

fn changed_paths(
    before: &BTreeMap<String, String>,
    after: &BTreeMap<String, String>,
) -> Vec<String> {
    let mut names: BTreeSet<String> = before.keys().cloned().collect();
    names.extend(after.keys().cloned());
    names.into_iter().filter(|name| before.get(name) != after.get(name)).collect()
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
fn revert_of_a_merge_commit_with_the_second_mainline_index_restores_the_second_parent_tree() {
    let fixture = fixture("revert-merge-second");
    let (_, beta, merge) = merge_history(&fixture);
    let beta_tree = fixture.local.find_commit(beta).unwrap().tree_id();
    let workdir = fixture.local.workdir().unwrap().to_path_buf();

    revert_commit(
        &repo_path(&fixture),
        &request(merge, SECOND_MAINLINE),
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap();

    let repo = reopen(&fixture);
    let commit = repo.head().unwrap().peel_to_commit().unwrap();
    assert_eq!(commit.parent_id(FIRST_PARENT).unwrap(), merge);
    assert_eq!(commit.tree_id(), beta_tree);
    assert_eq!(std::fs::read_to_string(workdir.join(FILE_B)).unwrap(), CONTENT_B);
    assert!(!workdir.join(FILE_A).exists());
}

#[test]
fn revert_refuses_a_mainline_index_that_names_no_parent() {
    let fixture = fixture("revert-mainline-range");
    let (_, _, merge) = merge_history(&fixture);
    let head_before = fixture.local.head().unwrap().target().unwrap();

    for index in [ZERO_MAINLINE, BEYOND_MAINLINE] {
        let result = revert_commit(
            &repo_path(&fixture),
            &request(merge, index),
            git_engine::GitEnvironmentPolicy::ScrubInherited,
        );
        match result {
            Err(Error::RevertMainlineInvalid {
                commit_oid,
                mainline_parent_index,
                parent_count,
            }) => {
                assert_eq!(commit_oid, merge.to_string());
                assert_eq!(mainline_parent_index, index);
                assert_eq!(parent_count, MERGE_PARENT_COUNT);
            }
            other => panic!("{other:?}"),
        }
        let preview = revert_commit_consequence(&repo_path(&fixture), &merge.to_string(), index);
        assert!(matches!(preview, Err(Error::RevertMainlineInvalid { .. })), "{preview:?}");
    }

    assert_eq!(reopen(&fixture).head().unwrap().target().unwrap(), head_before);
}

#[test]
fn explicit_max_mainline_is_invalid_even_for_a_merge() {
    let fixture = fixture("revert-mainline-max");
    let (_, _, merge) = merge_history(&fixture);
    let head_before = fixture.local.head().unwrap().target().unwrap();
    let result = revert_commit(
        &repo_path(&fixture),
        &request(merge, u32::MAX),
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    );
    assert!(matches!(
        result,
        Err(Error::RevertMainlineInvalid { mainline_parent_index: u32::MAX, .. })
    ));
    assert_eq!(fixture.local.head().unwrap().target().unwrap(), head_before);
}

#[test]
fn revert_reports_conflicting_paths_and_leaves_head_unchanged() {
    let fixture = fixture("revert-conflict");
    let repo = &fixture.local;
    let left = advance(repo, TRACKED_FILE, CONFLICTING_LEFT, MESSAGE_LEFT);
    let right = advance(repo, TRACKED_FILE, CONFLICTING_RIGHT, MESSAGE_RIGHT);
    let workdir = repo.workdir().unwrap().to_path_buf();

    let result = revert_commit(
        &repo_path(&fixture),
        &request(left, FIRST_MAINLINE),
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    );

    match result {
        Err(Error::RevertConflict { commit_oid, paths }) => {
            assert_eq!(commit_oid, left.to_string());
            assert!(!paths.is_empty());
            assert!(paths.contains(&TRACKED_FILE.to_string()), "{paths:?}");
        }
        other => panic!("{other:?}"),
    }
    let repo = reopen(&fixture);
    assert_eq!(repo.head().unwrap().target().unwrap(), right);
    assert_eq!(repo.state(), git2::RepositoryState::Revert);
    let conflicts =
        repo.index().unwrap().conflicts().unwrap().collect::<Result<Vec<_>, _>>().unwrap();
    assert!(!conflicts.is_empty());
    assert_eq!(conflicts.len(), 1);
    let conflict = &conflicts[0];
    assert!(conflict.ancestor.is_some());
    assert!(conflict.our.is_some());
    assert!(conflict.their.is_some());
    let content = std::fs::read_to_string(workdir.join(TRACKED_FILE)).unwrap();
    for marker in ["<<<<<<<", "=======", ">>>>>>>"] {
        assert!(content.contains(marker), "{content}");
    }
    abort_revert(&repo_path(&fixture), git_engine::GitEnvironmentPolicy::ScrubInherited).unwrap();
    let repo = reopen(&fixture);
    assert_eq!(repo.state(), git2::RepositoryState::Clean);
    assert_eq!(repo.head().unwrap().target().unwrap(), right);
    assert_eq!(std::fs::read_to_string(workdir.join(TRACKED_FILE)).unwrap(), CONFLICTING_RIGHT);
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

#[test]
fn missing_identity_refuses_revert_before_changing_checkout() {
    let fixture = fixture("revert-missing-identity");
    let (alpha, beta) = linear_history(&fixture);
    let mut config = fixture.local.config().unwrap();
    config.set_bool(USER_USE_CONFIG_ONLY, true).unwrap();
    config.set_str(USER_NAME_KEY, "").unwrap();
    config.set_str(USER_EMAIL_KEY, "").unwrap();
    drop(config);
    let workdir = fixture.local.workdir().unwrap();
    let before = snapshot(workdir);
    assert!(before.len() >= 2);

    let result = revert_commit(
        &repo_path(&fixture),
        &request(alpha, FIRST_MAINLINE),
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    );

    assert!(matches!(result, Err(Error::RevertRefused { .. })), "{result:?}");
    let repo = reopen(&fixture);
    assert_eq!(repo.state(), git2::RepositoryState::Clean);
    assert_eq!(repo.head().unwrap().target(), Some(beta));
    assert_eq!(
        repo.index().unwrap().write_tree().unwrap(),
        repo.find_commit(beta).unwrap().tree_id()
    );
    assert_eq!(snapshot(workdir), before);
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
fn revert_controls_without_an_active_revert_return_validation() {
    let fixture = fixture("revert-no-active-operation");
    assert!(matches!(
        continue_revert(&repo_path(&fixture), git_engine::GitEnvironmentPolicy::ScrubInherited),
        Err(Error::Validation { .. })
    ));
    assert!(matches!(
        abort_revert(&repo_path(&fixture), git_engine::GitEnvironmentPolicy::ScrubInherited),
        Err(Error::Validation { .. })
    ));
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
fn revert_commit_consequence_agrees_with_the_revert_it_previews() {
    let fixture = fixture("revert-consequence");
    let (alpha, _) = linear_history(&fixture);
    let workdir = fixture.local.workdir().unwrap().to_path_buf();

    let consequence =
        revert_commit_consequence(&repo_path(&fixture), &alpha.to_string(), FIRST_MAINLINE)
            .unwrap();

    assert_eq!(consequence.discarded_commits.len(), SINGLE_ENTRY);
    assert_eq!(consequence.discarded_commits[FIRST_ENTRY].sha, alpha.to_string());
    assert!(consequence.deleted_refs.is_empty());
    assert!(consequence.removed_worktree_paths.is_empty());
    assert!(!consequence.truncated);
    assert_eq!(consequence.blockers.len(), 0);
    assert!(consequence.discarded_paths.is_empty());
    assert!(!consequence.changed_paths.is_empty());

    let before = snapshot(&workdir);
    assert!(before.len() > SINGLE_ENTRY);
    revert_commit(
        &repo_path(&fixture),
        &request(alpha, FIRST_MAINLINE),
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap();
    let after = snapshot(&workdir);
    let changed = changed_paths(&before, &after);
    assert!(!changed.is_empty());
    assert_eq!(consequence.changed_paths, changed);
}

#[test]
fn revert_commit_consequence_reports_the_dirty_worktree_that_refuses_the_revert() {
    let fixture = fixture("revert-consequence-dirty");
    let (alpha, _) = linear_history(&fixture);
    fixture.dirty_worktree();

    let consequence =
        revert_commit_consequence(&repo_path(&fixture), &alpha.to_string(), FIRST_MAINLINE)
            .unwrap();

    assert_eq!(consequence.blockers.len(), SINGLE_ENTRY);
    assert!(
        consequence
            .blockers
            .iter()
            .any(|blocker| matches!(blocker, ConsequenceBlocker::DirtyWorktree))
    );
    let result = revert_commit(
        &repo_path(&fixture),
        &request(alpha, FIRST_MAINLINE),
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    );
    assert!(matches!(result, Err(Error::RevertRefused { .. })), "{result:?}");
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
