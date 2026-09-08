use std::{fs, path::Path};

use git2::{BranchType, Oid, Repository, Signature};
use shared_errors::Error;
use shared_types::BranchRenameRequest;
use tempfile::TempDir;

const HEAD_REF: &str = "HEAD";
const SIGNATURE_NAME: &str = "Rename fixture";
const SIGNATURE_EMAIL: &str = "rename@example.test";
const SEED_MESSAGE: &str = "seed";
const FEATURE_BRANCH: &str = "feature";
const RENAMED_BRANCH: &str = "topic";
const OTHER_BRANCH: &str = "other";
const MISSING_BRANCH: &str = "absent";
const ILLEGAL_BRANCH: &str = "bad..name";
const UPSTREAM_REMOTE_KEY: &str = "branch.feature.remote";
const UPSTREAM_MERGE_KEY: &str = "branch.feature.merge";
const RENAMED_REMOTE_KEY: &str = "branch.topic.remote";
const RENAMED_MERGE_KEY: &str = "branch.topic.merge";
const UPSTREAM_REMOTE: &str = "origin";
const UPSTREAM_MERGE: &str = "refs/heads/feature";
const MIN_LOCAL_BRANCHES: usize = 2;
const NO_MATCHES: usize = 0;
const SINGLE_MATCH: usize = 1;

struct Fixture {
    directory: TempDir,
    repository: Repository,
    trunk: String,
}

impl Fixture {
    fn new() -> Self {
        let directory = tempfile::tempdir().unwrap();
        let repository = Repository::init(directory.path()).unwrap();
        commit(&repository, SEED_MESSAGE);
        let trunk = repository.head().unwrap().shorthand().unwrap().to_string();
        Self { directory, repository, trunk }
    }

    fn path(&self) -> &str {
        self.directory.path().to_str().unwrap()
    }

    fn branch_at_head(&self, name: &str) {
        let head = self.repository.head().unwrap().peel_to_commit().unwrap();
        self.repository.branch(name, &head, false).unwrap();
    }

    fn local_branch_names(&self) -> Vec<String> {
        self.repository
            .branches(Some(BranchType::Local))
            .unwrap()
            .map(|entry| entry.unwrap().0.name().unwrap().unwrap().to_string())
            .collect()
    }

    fn head_shorthand(&self) -> String {
        self.repository.head().unwrap().shorthand().unwrap().to_string()
    }

    fn head_commit(&self) -> Oid {
        self.repository.head().unwrap().peel_to_commit().unwrap().id()
    }

    fn config_value(&self, key: &str) -> Option<String> {
        self.repository.config().unwrap().get_string(key).ok()
    }
}

fn commit(repository: &Repository, message: &str) -> Oid {
    let path = format!("{message}.txt");
    fs::write(repository.workdir().unwrap().join(&path), message).unwrap();
    let mut index = repository.index().unwrap();
    index.add_path(Path::new(&path)).unwrap();
    index.write().unwrap();
    let tree_oid = index.write_tree().unwrap();
    let tree = repository.find_tree(tree_oid).unwrap();
    let parent = repository.head().ok().map(|head| head.peel_to_commit().unwrap());
    let signature = Signature::now(SIGNATURE_NAME, SIGNATURE_EMAIL).unwrap();
    repository
        .commit(
            Some(HEAD_REF),
            &signature,
            &signature,
            message,
            &tree,
            &parent.iter().collect::<Vec<_>>(),
        )
        .unwrap()
}

fn request(current: &str, new: &str) -> BranchRenameRequest {
    BranchRenameRequest { current_name: current.to_string(), new_name: new.to_string() }
}

fn refused_branch(error: Error) -> String {
    match error {
        Error::BranchRenameRefused { branch_name, .. } => branch_name,
        other => panic!("expected a branch rename refusal, got {other:?}"),
    }
}

fn occurrences(names: &[String], wanted: &str) -> usize {
    names.iter().filter(|name| name.as_str() == wanted).count()
}

#[test]
fn rename_succeeds_and_preserves_upstream_tracking_configuration() {
    let fixture = Fixture::new();
    fixture.branch_at_head(FEATURE_BRANCH);
    let mut config = fixture.repository.config().unwrap();
    config.set_str(UPSTREAM_REMOTE_KEY, UPSTREAM_REMOTE).unwrap();
    config.set_str(UPSTREAM_MERGE_KEY, UPSTREAM_MERGE).unwrap();
    let before = fixture.local_branch_names();
    assert!(before.len() >= MIN_LOCAL_BRANCHES);
    assert_eq!(occurrences(&before, FEATURE_BRANCH), SINGLE_MATCH);
    let target = fixture.repository.find_branch(FEATURE_BRANCH, BranchType::Local).unwrap();
    let tip = target.get().peel_to_commit().unwrap().id();

    git_engine::rename_branch(fixture.path(), &request(FEATURE_BRANCH, RENAMED_BRANCH)).unwrap();

    let after = fixture.local_branch_names();
    assert_eq!(after.len(), before.len());
    assert_eq!(occurrences(&after, FEATURE_BRANCH), NO_MATCHES);
    assert_eq!(occurrences(&after, RENAMED_BRANCH), SINGLE_MATCH);
    let renamed = fixture.repository.find_branch(RENAMED_BRANCH, BranchType::Local).unwrap();
    assert_eq!(renamed.get().peel_to_commit().unwrap().id(), tip);
    assert_eq!(fixture.config_value(RENAMED_REMOTE_KEY), Some(UPSTREAM_REMOTE.to_string()));
    assert_eq!(fixture.config_value(RENAMED_MERGE_KEY), Some(UPSTREAM_MERGE.to_string()));
    assert_eq!(fixture.config_value(UPSTREAM_REMOTE_KEY), None);
    assert_eq!(fixture.config_value(UPSTREAM_MERGE_KEY), None);
    assert_eq!(fixture.head_shorthand(), fixture.trunk);
}

#[test]
fn rename_onto_an_existing_branch_name_is_refused() {
    let fixture = Fixture::new();
    fixture.branch_at_head(FEATURE_BRANCH);
    fixture.branch_at_head(OTHER_BRANCH);
    let before = fixture.local_branch_names();
    assert!(before.len() >= MIN_LOCAL_BRANCHES);
    assert_eq!(occurrences(&before, OTHER_BRANCH), SINGLE_MATCH);

    let error = git_engine::rename_branch(fixture.path(), &request(FEATURE_BRANCH, OTHER_BRANCH))
        .unwrap_err();

    assert_eq!(refused_branch(error), FEATURE_BRANCH);
    let after = fixture.local_branch_names();
    assert_eq!(after.len(), before.len());
    assert_eq!(occurrences(&after, FEATURE_BRANCH), SINGLE_MATCH);
    assert_eq!(occurrences(&after, OTHER_BRANCH), SINGLE_MATCH);
}

#[test]
fn rename_of_the_checked_out_branch_moves_head_to_the_new_name() {
    let fixture = Fixture::new();
    fixture.branch_at_head(OTHER_BRANCH);
    let before = fixture.local_branch_names();
    assert!(before.len() >= MIN_LOCAL_BRANCHES);
    assert_eq!(occurrences(&before, &fixture.trunk), SINGLE_MATCH);
    assert_eq!(fixture.head_shorthand(), fixture.trunk);
    let tip = fixture.head_commit();

    git_engine::rename_branch(fixture.path(), &request(&fixture.trunk, RENAMED_BRANCH)).unwrap();

    let after = fixture.local_branch_names();
    assert_eq!(after.len(), before.len());
    assert_eq!(occurrences(&after, &fixture.trunk), NO_MATCHES);
    assert_eq!(occurrences(&after, RENAMED_BRANCH), SINGLE_MATCH);
    assert_eq!(fixture.head_shorthand(), RENAMED_BRANCH);
    assert_eq!(fixture.head_commit(), tip);
}

#[test]
fn rename_of_a_missing_branch_is_refused() {
    let fixture = Fixture::new();
    fixture.branch_at_head(FEATURE_BRANCH);
    let before = fixture.local_branch_names();
    assert!(before.len() >= MIN_LOCAL_BRANCHES);
    assert_eq!(occurrences(&before, MISSING_BRANCH), NO_MATCHES);

    let error = git_engine::rename_branch(fixture.path(), &request(MISSING_BRANCH, RENAMED_BRANCH))
        .unwrap_err();

    assert_eq!(refused_branch(error), MISSING_BRANCH);
    assert_eq!(fixture.local_branch_names(), before);
}

#[test]
fn an_illegal_new_name_is_refused() {
    let fixture = Fixture::new();
    fixture.branch_at_head(FEATURE_BRANCH);
    let before = fixture.local_branch_names();
    assert!(before.len() >= MIN_LOCAL_BRANCHES);

    let error = git_engine::rename_branch(fixture.path(), &request(FEATURE_BRANCH, ILLEGAL_BRANCH))
        .unwrap_err();

    assert_eq!(refused_branch(error), FEATURE_BRANCH);
    assert_eq!(fixture.local_branch_names(), before);
}

#[test]
fn renaming_a_branch_onto_its_own_name_is_refused() {
    let fixture = Fixture::new();
    fixture.branch_at_head(FEATURE_BRANCH);
    let before = fixture.local_branch_names();
    assert!(before.len() >= MIN_LOCAL_BRANCHES);

    let error = git_engine::rename_branch(fixture.path(), &request(FEATURE_BRANCH, FEATURE_BRANCH))
        .unwrap_err();

    assert_eq!(refused_branch(error), FEATURE_BRANCH);
    assert_eq!(fixture.local_branch_names(), before);
}
