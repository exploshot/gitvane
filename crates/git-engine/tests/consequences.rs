use crate::common;

use std::{
    collections::BTreeSet,
    path::{Path, PathBuf},
};

use common::{commit_all, scratch_repo_path, write_file};
use git_engine::{
    preview_destructive_operation, preview_drop_commit, preview_worktree_removal_with_branch,
    reset_hard_consequence, revert_commit_consequence,
};
use git2::{Oid, Repository};
use serde_json::Value;
use shared_types::{DestructiveOperation, OperationConsequence, WorktreeRemoveWithBranchRequest};
use specta::{DataType, Generics, Type, TypeMap};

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
const INTEGRATION_BASE_CONFIG: &str = "gitvane.integrationBase";
const FEATURE_WORKTREE_NAME: &str = "feature-worktree";
const FIRST_MAINLINE_INDEX: u32 = 1;
const MINIMUM_VARIANT_COUNT: usize = 1;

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
        self.repo
            .config()
            .expect("repository config must load")
            .set_str(INTEGRATION_BASE_CONFIG, &self.head_branch())
            .expect("integration base must be configured");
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

fn stage(repo: &Repository, relative: &str) {
    let mut index = repo.index().expect("index must be readable");
    index.add_path(Path::new(relative)).expect("file must be stageable");
    index.write().expect("index must be writable");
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

fn as_value(consequence: &OperationConsequence) -> Value {
    serde_json::to_value(consequence).expect("a consequence must serialize")
}

fn dispatched(fixture: &Fixture, operation: &DestructiveOperation) -> Value {
    as_value(
        &preview_destructive_operation(fixture.repo_path(), operation)
            .expect("the dispatcher must produce a consequence"),
    )
}

fn variant_tag(operation: &DestructiveOperation) -> &'static str {
    match operation {
        DestructiveOperation::ResetHard { .. } => "ResetHard",
        DestructiveOperation::DropCommit { .. } => "DropCommit",
        DestructiveOperation::RevertCommit { .. } => "RevertCommit",
        DestructiveOperation::RemoveWorktreeWithBranch { .. } => "RemoveWorktreeWithBranch",
    }
}

fn declared_variant_count() -> usize {
    let mut type_map = TypeMap::default();
    match <DestructiveOperation as Type>::inline(&mut type_map, Generics::Definition) {
        DataType::Enum(declared) => declared.variants().len(),
        other => panic!("DestructiveOperation must describe itself as an enum: {other:?}"),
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
fn reset_hard_dispatches_to_the_reset_preview() {
    let fixture = Fixture::new("consequences-reset");
    let operation = reset_hard(&fixture);

    let expected = reset_hard_consequence(
        fixture.repo_path(),
        &fixture.head_branch(),
        &fixture.base.to_string(),
    )
    .expect("the reset preview must succeed");

    assert_eq!(dispatched(&fixture, &operation), as_value(&expected));
}

#[test]
fn drop_commit_dispatches_to_the_history_edit_preview() {
    let fixture = Fixture::new("consequences-drop");
    let operation = drop_commit(&fixture);

    let expected = preview_drop_commit(fixture.repo_path(), &fixture.middle.to_string())
        .expect("the drop preview must succeed");

    assert_eq!(dispatched(&fixture, &operation), as_value(&expected));
}

#[test]
fn revert_commit_dispatches_to_the_revert_preview() {
    let fixture = Fixture::new("consequences-revert");
    let operation = revert_commit(&fixture);

    let expected = revert_commit_consequence(
        fixture.repo_path(),
        &fixture.tip.to_string(),
        FIRST_MAINLINE_INDEX,
    )
    .expect("the revert preview must succeed");

    assert_eq!(dispatched(&fixture, &operation), as_value(&expected));
}

#[test]
fn remove_worktree_with_branch_dispatches_to_the_worktree_preview() {
    let fixture = Fixture::new("consequences-worktree");
    let worktree_path = fixture.add_feature_worktree();
    let operation = remove_worktree_with_branch(&worktree_path);

    let expected = preview_worktree_removal_with_branch(
        fixture.repo_path(),
        &WorktreeRemoveWithBranchRequest {
            worktree_path: worktree_path.clone(),
            branch_name: FEATURE_BRANCH.to_string(),
        },
    )
    .expect("the worktree removal preview must succeed");

    assert_eq!(dispatched(&fixture, &operation), as_value(&expected));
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

    let declared = declared_variant_count();
    assert!(declared >= MINIMUM_VARIANT_COUNT, "DestructiveOperation must declare variants");

    let mut exercised = BTreeSet::new();
    for operation in &operations {
        preview_destructive_operation(fixture.repo_path(), operation)
            .expect("every variant must dispatch to a preview");
        exercised.insert(variant_tag(operation));
    }

    assert_eq!(exercised.len(), declared, "exercised variants: {exercised:?}");
}

const CONSEQUENCE_CAP: usize = 5_000;

#[test]
fn reset_and_drop_previews_mark_history_beyond_the_actual_cap() {
    let fixture = Fixture::new("consequences-history-cap");
    let tree = fixture.repo.find_commit(fixture.tip).unwrap().tree().unwrap();
    let signature = common::test_signature();
    let mut parent = fixture.tip;
    let mut first = None;
    for ordinal in 0..=CONSEQUENCE_CAP {
        let previous = fixture.repo.find_commit(parent).unwrap();
        parent = fixture
            .repo
            .commit(
                Some(HEAD_REF),
                &signature,
                &signature,
                &format!("bounded {ordinal}"),
                &tree,
                &[&previous],
            )
            .unwrap();
        first.get_or_insert(parent);
        if ordinal + 1 >= CONSEQUENCE_CAP {
            let reset = reset_hard_consequence(
                fixture.repo_path(),
                &fixture.head_branch(),
                &fixture.tip.to_string(),
            )
            .unwrap();
            assert_eq!(reset.discarded_commits.len(), CONSEQUENCE_CAP);
            assert_eq!(reset.truncated, ordinal + 1 > CONSEQUENCE_CAP);
            let drop =
                preview_drop_commit(fixture.repo_path(), &first.unwrap().to_string()).unwrap();
            assert_eq!(drop.discarded_commits.len(), 1);
            assert_eq!(drop.truncated, ordinal + 1 > CONSEQUENCE_CAP);
        }
    }
    assert_eq!(fixture.repo.head().unwrap().target(), Some(parent));
}

#[test]
fn reset_revert_and_worktree_previews_bound_real_path_populations() {
    let fixture = Fixture::new("consequences-path-cap");
    let linked = fixture.add_feature_worktree();
    let removal = WorktreeRemoveWithBranchRequest {
        worktree_path: linked.clone(),
        branch_name: FEATURE_BRANCH.to_owned(),
    };
    let mut index = fixture.repo.index().unwrap();
    let mut tip = fixture.tip;
    let signature = common::test_signature();
    for ordinal in 0..=CONSEQUENCE_CAP {
        let name = format!("bounded-{ordinal:05}.txt");
        write_file(&fixture.path, &name, CONTENT_A);
        write_file(Path::new(&linked), &name, CONTENT_A);
        index.add_path(Path::new(&name)).unwrap();
        if ordinal + 1 >= CONSEQUENCE_CAP {
            index.write().unwrap();
            let tree = fixture.repo.find_tree(index.write_tree().unwrap()).unwrap();
            let parent = fixture.repo.find_commit(fixture.tip).unwrap();
            tip = fixture
                .repo
                .commit(None, &signature, &signature, "bounded paths", &tree, &[&parent])
                .unwrap();
            fixture.repo.head().unwrap().set_target(tip, "bounded fixture").unwrap();
            let reset = reset_hard_consequence(
                fixture.repo_path(),
                &fixture.head_branch(),
                &fixture.tip.to_string(),
            )
            .unwrap();
            let revert = revert_commit_consequence(
                fixture.repo_path(),
                &tip.to_string(),
                FIRST_MAINLINE_INDEX,
            )
            .unwrap();
            let remove =
                preview_worktree_removal_with_branch(fixture.repo_path(), &removal).unwrap();
            assert_eq!(reset.discarded_paths.len(), CONSEQUENCE_CAP);
            assert_eq!(revert.changed_paths.len(), CONSEQUENCE_CAP);
            assert_eq!(remove.discarded_paths.len(), CONSEQUENCE_CAP);
            for consequence in [reset, revert, remove] {
                assert_eq!(consequence.truncated, ordinal + 1 > CONSEQUENCE_CAP);
            }
        }
    }
    assert_eq!(fixture.repo.head().unwrap().target(), Some(tip));
    assert!(Path::new(&linked).is_dir());
}
