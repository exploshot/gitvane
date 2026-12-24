use crate::common;

use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
};

use common::{
    bare_remote::{BareRemoteFixture, MAIN_BRANCH, TRACKED_FILE},
    commit_all, write_file,
};
use git_engine::{reset_branch, reset_hard_consequence};
use git2::{Oid, Repository};
use shared_errors::Error;
use shared_types::{ResetMode, ResetRequest};

const FILE_A: &str = "alpha.txt";
const FILE_B: &str = "beta.txt";
const CONTENT_A: &str = "alpha content\n";
const CONTENT_B: &str = "beta content\n";
const MESSAGE_A: &str = "add alpha";
const MESSAGE_B: &str = "add beta";
const DIRTY_CONTENT: &str = "dirty tracked content\n";
const GIT_DIRECTORY: &str = ".git";
const MINIMUM_DISCARDED_COMMITS: usize = 2;
const CURRENT_COMMIT: &str = "HEAD";

fn repo_path(fixture: &BareRemoteFixture) -> String {
    fixture.local.workdir().unwrap().to_str().unwrap().to_string()
}

fn reopen(fixture: &BareRemoteFixture) -> Repository {
    Repository::open(fixture.local.workdir().unwrap()).unwrap()
}

fn advance(repo: &Repository, path: &str, content: &str, message: &str) -> Oid {
    write_file(repo.workdir().unwrap(), path, content);
    test_support::stage(repo, path);
    let parent = repo.head().unwrap().target().unwrap();
    commit_all(repo, message, Some(parent))
}

fn request(target: Oid, mode: ResetMode) -> ResetRequest {
    ResetRequest {
        branch_name: MAIN_BRANCH.to_string(),
        target_oid: target.to_string(),
        target_expression: None,
        mode,
        expected_oid: None,
        confirm_without_backup: false,
        confirmed_unsaved_paths: Vec::new(),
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

fn index_tree(repo: &Repository) -> Oid {
    repo.index().unwrap().write_tree().unwrap()
}

fn three_commit_history(fixture: &BareRemoteFixture) -> (Oid, Oid, Oid) {
    let repo = &fixture.local;
    let base = repo.head().unwrap().target().unwrap();
    let middle = advance(repo, FILE_A, CONTENT_A, MESSAGE_A);
    let tip = advance(repo, FILE_B, CONTENT_B, MESSAGE_B);
    (base, middle, tip)
}

#[test]
fn soft_reset_moves_the_branch_and_leaves_the_index_and_worktree() {
    let fixture = BareRemoteFixture::new("reset-soft");
    let (base, _, tip) = three_commit_history(&fixture);
    let tip_tree = fixture.local.find_commit(tip).unwrap().tree_id();
    let workdir = fixture.local.workdir().unwrap().to_path_buf();

    let outcome = reset_branch(
        &repo_path(&fixture),
        &request(base, ResetMode::Soft),
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap();

    assert_eq!(outcome.commit.commit_oid, base.to_string());
    assert_eq!(outcome.discard.discard_id, None);
    let repo = reopen(&fixture);
    assert_eq!(repo.head().unwrap().target().unwrap(), base);
    assert_eq!(index_tree(&repo), tip_tree);
    assert_eq!(std::fs::read_to_string(workdir.join(FILE_A)).unwrap(), CONTENT_A);
    assert_eq!(std::fs::read_to_string(workdir.join(FILE_B)).unwrap(), CONTENT_B);
}

#[test]
fn reset_never_runs_the_fsmonitor_command() {
    let fixture = BareRemoteFixture::new("reset-fsmonitor");
    let (base, _, _) = three_commit_history(&fixture);
    let marker = fixture.local.path().join("fsmonitor-ran");
    fixture
        .local
        .config()
        .unwrap()
        .set_str("core.fsmonitor", &format!("touch {}", marker.display()))
        .unwrap();

    reset_branch(
        &repo_path(&fixture),
        &request(base, ResetMode::Hard),
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap();

    assert_eq!(reopen(&fixture).head().unwrap().target(), Some(base));
    assert!(!marker.exists());
}

#[test]
fn reset_refuses_expression_that_resolves_to_a_different_commit() {
    let fixture = BareRemoteFixture::new("reset-expression-mismatch");
    let (base, _, tip) = three_commit_history(&fixture);
    let mut request = request(base, ResetMode::Soft);
    request.target_expression = Some(CURRENT_COMMIT.to_string());

    let result = reset_branch(
        &repo_path(&fixture),
        &request,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    );

    assert!(matches!(result, Err(Error::ResetRefused { .. })), "{result:?}");
    assert_eq!(reopen(&fixture).head().unwrap().target(), Some(tip));
}

#[test]
fn mixed_reset_moves_the_branch_and_index_and_leaves_the_worktree() {
    let fixture = BareRemoteFixture::new("reset-mixed");
    let (base, _, _) = three_commit_history(&fixture);
    let base_tree = fixture.local.find_commit(base).unwrap().tree_id();
    let workdir = fixture.local.workdir().unwrap().to_path_buf();

    reset_branch(
        &repo_path(&fixture),
        &request(base, ResetMode::Mixed),
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap();

    let repo = reopen(&fixture);
    assert_eq!(repo.head().unwrap().target().unwrap(), base);
    assert_eq!(index_tree(&repo), base_tree);
    assert_eq!(std::fs::read_to_string(workdir.join(FILE_A)).unwrap(), CONTENT_A);
    assert_eq!(std::fs::read_to_string(workdir.join(FILE_B)).unwrap(), CONTENT_B);
}

#[test]
fn hard_reset_moves_the_branch_and_discards_the_index_and_worktree() {
    let fixture = BareRemoteFixture::new("reset-hard");
    let (base, _, _) = three_commit_history(&fixture);
    let base_tree = fixture.local.find_commit(base).unwrap().tree_id();
    let workdir = fixture.local.workdir().unwrap().to_path_buf();
    write_file(&workdir, TRACKED_FILE, DIRTY_CONTENT);

    reset_branch(
        &repo_path(&fixture),
        &request(base, ResetMode::Hard),
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap();

    let repo = reopen(&fixture);
    assert_eq!(repo.head().unwrap().target().unwrap(), base);
    assert_eq!(index_tree(&repo), base_tree);
    assert!(!workdir.join(FILE_A).exists());
    assert!(!workdir.join(FILE_B).exists());
    assert_ne!(std::fs::read_to_string(workdir.join(TRACKED_FILE)).unwrap(), DIRTY_CONTENT);
}

#[test]
fn reset_hard_consequence_names_the_commits_and_paths_the_reset_then_discards() {
    let fixture = BareRemoteFixture::new("reset-consequence");
    let (base, middle, tip) = three_commit_history(&fixture);
    let workdir = fixture.local.workdir().unwrap().to_path_buf();
    write_file(&workdir, TRACKED_FILE, DIRTY_CONTENT);

    let consequence =
        reset_hard_consequence(&repo_path(&fixture), MAIN_BRANCH, &base.to_string()).unwrap();

    let expected_commits = vec![tip.to_string(), middle.to_string()];
    assert!(expected_commits.len() >= MINIMUM_DISCARDED_COMMITS);
    let previewed_commits: Vec<String> =
        consequence.discarded_commits.iter().map(|node| node.sha.clone()).collect();
    assert_eq!(previewed_commits, expected_commits);
    assert!(consequence.deleted_refs.is_empty());
    assert!(consequence.removed_worktree_paths.is_empty());
    assert!(!consequence.truncated);
    assert_eq!(consequence.blockers.len(), 0);

    let before = snapshot(&workdir);
    assert!(before.len() >= expected_commits.len());
    reset_branch(
        &repo_path(&fixture),
        &request(base, ResetMode::Hard),
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap();
    let after = snapshot(&workdir);
    let changed = changed_paths(&before, &after);
    assert!(!changed.is_empty());
    assert_eq!(consequence.discarded_paths, changed);

    let repo = reopen(&fixture);
    let reachable: BTreeSet<String> = {
        let mut walk = repo.revwalk().unwrap();
        walk.push_head().unwrap();
        walk.map(|oid| oid.unwrap().to_string()).collect()
    };
    assert!(!reachable.is_empty());
    for sha in &previewed_commits {
        assert!(!reachable.contains(sha), "{sha} is still reachable");
    }
}
