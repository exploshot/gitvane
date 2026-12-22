use crate::common;

use std::{collections::BTreeSet, path::PathBuf};

use common::{commit_all, scratch_repo_path, write_file};
use git_engine::preview_destructive_operation;
use git2::{Oid, Repository};
use shared_types::DestructiveOperation;
use test_support::stage;

const README_FILE: &str = "README.md";
const FILE_A: &str = "alpha.txt";
const FILE_B: &str = "beta.txt";
const INITIAL_CONTENT: &str = "initial fixture\n";
const CONTENT_A: &str = "alpha content\n";
const CONTENT_B: &str = "beta content\n";
const INITIAL_MESSAGE: &str = "initial commit";
const MESSAGE_A: &str = "add alpha";
const MESSAGE_B: &str = "add beta";
const HEAD_REF: &str = "HEAD";
const FEATURE_BRANCH: &str = "feature";
const FEATURE_WORKTREE_NAME: &str = "feature-worktree";
const FIRST_MAINLINE_INDEX: u32 = 1;
const DESTRUCTIVE_OPERATION_VARIANT_COUNT: usize = 4;

struct Fixture {
    path: PathBuf,
    repo: Repository,
    base: Oid,
    middle: Oid,
    tip: Oid,
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

impl Fixture {
    fn new(name: &str) -> Self {
        let path = scratch_repo_path(name);
        std::fs::create_dir_all(&path).expect("scratch directory must be creatable");
        let path = path.canonicalize().expect("scratch directory must be canonicalizable");
        let repo = Repository::init(&path).expect("repository must be initializable");
        write_file(&path, README_FILE, INITIAL_CONTENT);
        stage(&repo, README_FILE);
        let base = commit_all(&repo, INITIAL_MESSAGE, None);
        let middle = advance(&repo, FILE_A, CONTENT_A, MESSAGE_A);
        let tip = advance(&repo, FILE_B, CONTENT_B, MESSAGE_B);
        Self { path, repo, base, middle, tip }
    }

    fn repo_path(&self) -> &str {
        self.path.to_str().expect("scratch path must be valid UTF-8")
    }

    fn head_branch(&self) -> String {
        self.repo
            .head()
            .expect("HEAD must resolve")
            .shorthand()
            .expect("HEAD must be attached to a named branch")
            .to_string()
    }

    fn add_feature_worktree(&self) -> String {
        git_engine::add_worktree(
            self.repo_path(),
            FEATURE_WORKTREE_NAME,
            FEATURE_WORKTREE_NAME,
            FEATURE_BRANCH,
            git_engine::GitEnvironmentPolicy::ScrubInherited,
        )
        .expect("feature worktree must be creatable")
        .worktree
        .path
    }
}

fn advance(repo: &Repository, relative: &str, content: &str, message: &str) -> Oid {
    let workdir = repo.workdir().expect("fixture must have a working directory").to_path_buf();
    write_file(&workdir, relative, content);
    stage(repo, relative);
    let parent = repo
        .find_reference(HEAD_REF)
        .expect("HEAD must exist")
        .peel_to_commit()
        .expect("HEAD must peel to a commit")
        .id();
    commit_all(repo, message, Some(parent))
}

fn variant_tag(operation: &DestructiveOperation) -> &'static str {
    match operation {
        DestructiveOperation::ResetHard { .. } => "ResetHard",
        DestructiveOperation::DropCommit { .. } => "DropCommit",
        DestructiveOperation::RevertCommit { .. } => "RevertCommit",
        DestructiveOperation::RemoveWorktreeWithBranch { .. } => "RemoveWorktreeWithBranch",
    }
}

fn reset_hard(fixture: &Fixture) -> DestructiveOperation {
    DestructiveOperation::ResetHard {
        branch_name: fixture.head_branch(),
        target_oid: fixture.base.to_string(),
    }
}

fn drop_commit(fixture: &Fixture) -> DestructiveOperation {
    DestructiveOperation::DropCommit { commit_oid: fixture.middle.to_string() }
}

fn revert_commit(fixture: &Fixture) -> DestructiveOperation {
    DestructiveOperation::RevertCommit {
        commit_oid: fixture.tip.to_string(),
        mainline_parent_index: FIRST_MAINLINE_INDEX,
    }
}

fn remove_worktree_with_branch(worktree_path: &str) -> DestructiveOperation {
    DestructiveOperation::RemoveWorktreeWithBranch {
        worktree_path: worktree_path.to_string(),
        branch_name: FEATURE_BRANCH.to_string(),
    }
}

#[test]
fn every_destructive_operation_variant_reaches_a_preview() {
    let fixture = Fixture::new("consequences-coverage");
    let worktree_path = fixture.add_feature_worktree();
    let operations = [
        reset_hard(&fixture),
        drop_commit(&fixture),
        revert_commit(&fixture),
        remove_worktree_with_branch(&worktree_path),
    ];

    let mut exercised = BTreeSet::new();
    for operation in &operations {
        preview_destructive_operation(fixture.repo_path(), operation)
            .expect("every variant must dispatch to a preview");
        exercised.insert(variant_tag(operation));
    }

    assert_eq!(
        exercised.len(),
        DESTRUCTIVE_OPERATION_VARIANT_COUNT,
        "exercised variants: {exercised:?}"
    );
}
