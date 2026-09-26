pub mod common;

use std::{
    collections::{BTreeMap, BTreeSet},
    env, fs,
    os::unix::fs::PermissionsExt,
    path::Path,
    process::Command,
};

use common::{
    bare_remote::{BareRemoteFixture, MAIN_BRANCH, TRACKED_FILE},
    commit_all, write_file,
};
use git2::{Oid, Repository};
use git_engine::{reset_branch, reset_hard_consequence};
use shared_errors::Error;
use shared_types::{ConsequenceBlocker, ResetMode, ResetRequest};

const FILE_A: &str = "alpha.txt";
const FILE_B: &str = "beta.txt";
const CONTENT_A: &str = "alpha content\n";
const CONTENT_B: &str = "beta content\n";
const MESSAGE_A: &str = "add alpha";
const MESSAGE_B: &str = "add beta";
const DIRTY_CONTENT: &str = "dirty tracked content\n";
const TOPIC: &str = "topic";
const TOPIC_REF: &str = "refs/heads/topic";
const GIT_DIRECTORY: &str = ".git";
const MINIMUM_DISCARDED_COMMITS: usize = 2;
const PREVIOUS_COMMIT: &str = "HEAD~1";
const CURRENT_COMMIT: &str = "HEAD";
const RACE_REPO_ENV: &str = "NGG_RESET_RACE_REPO";
const RACE_TARGET_ENV: &str = "NGG_RESET_RACE_TARGET";
const RACE_REAL_GIT_ENV: &str = "NGG_RESET_RACE_REAL_GIT";
const RACE_MOVED_OID_ENV: &str = "NGG_RESET_RACE_MOVED_OID";
const RACE_WRAPPER: &str = "git";
const RACE_WRAPPER_SCRIPT: &str = "#!/bin/sh\n\"$NGG_RESET_RACE_REAL_GIT\" -C \"$NGG_RESET_RACE_REPO\" update-ref refs/heads/main \"$NGG_RESET_RACE_MOVED_OID\" || exit\nexec \"$NGG_RESET_RACE_REAL_GIT\" \"$@\"\n";

fn repo_path(fixture: &BareRemoteFixture) -> String {
    fixture.local.workdir().unwrap().to_str().unwrap().to_string()
}

fn reopen(fixture: &BareRemoteFixture) -> Repository {
    Repository::open(fixture.local.workdir().unwrap()).unwrap()
}

fn advance(repo: &Repository, path: &str, content: &str, message: &str) -> Oid {
    write_file(repo.workdir().unwrap(), path, content);
    let mut index = repo.index().unwrap();
    index.add_path(Path::new(path)).unwrap();
    index.write().unwrap();
    let parent = repo.head().unwrap().target().unwrap();
    commit_all(repo, message, Some(parent))
}

fn request(target: Oid, mode: ResetMode) -> ResetRequest {
    ResetRequest {
        branch_name: MAIN_BRANCH.to_string(),
        target_oid: target.to_string(),
        target_expression: None,
        mode,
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

    let outcome = reset_branch(&repo_path(&fixture), &request(base, ResetMode::Soft)).unwrap();

    assert_eq!(outcome.commit_oid, base.to_string());
    let repo = reopen(&fixture);
    assert_eq!(repo.head().unwrap().target().unwrap(), base);
    assert_eq!(index_tree(&repo), tip_tree);
    assert_eq!(std::fs::read_to_string(workdir.join(FILE_A)).unwrap(), CONTENT_A);
    assert_eq!(std::fs::read_to_string(workdir.join(FILE_B)).unwrap(), CONTENT_B);
}

#[test]
fn reset_refuses_expression_that_resolves_to_a_different_commit() {
    let fixture = BareRemoteFixture::new("reset-expression-mismatch");
    let (base, _, tip) = three_commit_history(&fixture);
    let mut request = request(base, ResetMode::Soft);
    request.target_expression = Some(CURRENT_COMMIT.to_string());

    let result = reset_branch(&repo_path(&fixture), &request);

    assert!(matches!(result, Err(Error::ResetRefused { .. })), "{result:?}");
    assert_eq!(reopen(&fixture).head().unwrap().target(), Some(tip));
}

#[test]
fn reset_uses_expression_in_head_reflog() {
    let fixture = BareRemoteFixture::new("reset-expression-reflog");
    let (_, middle, _) = three_commit_history(&fixture);
    let mut request = request(middle, ResetMode::Soft);
    request.target_expression = Some(PREVIOUS_COMMIT.to_string());

    let outcome = reset_branch(&repo_path(&fixture), &request).unwrap();

    assert_eq!(outcome.commit_oid, middle.to_string());
    let reflog = reopen(&fixture).reflog("HEAD").unwrap();
    assert_eq!(reflog.get(0).unwrap().message().unwrap(), Some("reset: moving to HEAD~1"));
}

#[test]
fn reset_pins_verified_target_when_head_moves_before_git_runs() {
    if let (Ok(repo_path), Ok(target)) = (env::var(RACE_REPO_ENV), env::var(RACE_TARGET_ENV)) {
        let target = Oid::from_str(&target).unwrap();
        let mut request = request(target, ResetMode::Hard);
        request.target_expression = Some(PREVIOUS_COMMIT.to_string());
        let outcome = reset_branch(&repo_path, &request).unwrap();
        assert_eq!(outcome.commit_oid, target.to_string());
        return;
    }

    let fixture = BareRemoteFixture::new("reset-expression-race");
    let (_, _, verified) = three_commit_history(&fixture);
    advance(&fixture.local, TRACKED_FILE, DIRTY_CONTENT, "race tip");
    let repo_path = repo_path(&fixture);
    let wrapper_dir = tempfile::tempdir().unwrap();
    let wrapper = wrapper_dir.path().join(RACE_WRAPPER);
    fs::write(&wrapper, RACE_WRAPPER_SCRIPT).unwrap();
    let mut permissions = fs::metadata(&wrapper).unwrap().permissions();
    permissions.set_mode(0o755);
    fs::set_permissions(&wrapper, permissions).unwrap();
    let real_git = Command::new("which").arg("git").output().unwrap();
    assert!(real_git.status.success());
    let real_git = String::from_utf8(real_git.stdout).unwrap().trim().to_string();
    let path = env::var_os("PATH").unwrap();
    let path = env::join_paths(
        std::iter::once(wrapper_dir.path().as_os_str().to_owned())
            .chain(env::split_paths(&path).map(|part| part.into_os_string())),
    )
    .unwrap();
    let output = Command::new(env::current_exe().unwrap())
        .arg("--exact")
        .arg("reset_pins_verified_target_when_head_moves_before_git_runs")
        .env("PATH", path)
        .env(RACE_REPO_ENV, &repo_path)
        .env(RACE_TARGET_ENV, verified.to_string())
        .env(RACE_REAL_GIT_ENV, real_git)
        .env(RACE_MOVED_OID_ENV, verified.to_string())
        .output()
        .unwrap();
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stdout));
    let repo = reopen(&fixture);
    assert_eq!(repo.head().unwrap().target(), Some(verified));
    for name in ["HEAD", "refs/heads/main"] {
        let reflog = repo.reflog(name).unwrap();
        assert_eq!(reflog.get(0).unwrap().message().unwrap(), Some("reset: moving to HEAD~1"));
    }
}

#[test]
fn mixed_reset_moves_the_branch_and_index_and_leaves_the_worktree() {
    let fixture = BareRemoteFixture::new("reset-mixed");
    let (base, _, _) = three_commit_history(&fixture);
    let base_tree = fixture.local.find_commit(base).unwrap().tree_id();
    let workdir = fixture.local.workdir().unwrap().to_path_buf();

    reset_branch(&repo_path(&fixture), &request(base, ResetMode::Mixed)).unwrap();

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

    reset_branch(&repo_path(&fixture), &request(base, ResetMode::Hard)).unwrap();

    let repo = reopen(&fixture);
    assert_eq!(repo.head().unwrap().target().unwrap(), base);
    assert_eq!(index_tree(&repo), base_tree);
    assert!(!workdir.join(FILE_A).exists());
    assert!(!workdir.join(FILE_B).exists());
    assert_ne!(std::fs::read_to_string(workdir.join(TRACKED_FILE)).unwrap(), DIRTY_CONTENT);
}

#[test]
fn reset_refuses_a_branch_that_is_not_checked_out() {
    let fixture = BareRemoteFixture::new("reset-other-branch");
    let (base, _, tip) = three_commit_history(&fixture);
    let repo = &fixture.local;
    repo.branch(TOPIC, &repo.find_commit(tip).unwrap(), false).unwrap();

    let result = reset_branch(
        &repo_path(&fixture),
        &ResetRequest {
            branch_name: TOPIC.to_string(),
            target_oid: base.to_string(),
            target_expression: None,
            mode: ResetMode::Hard,
        },
    );

    assert!(matches!(result, Err(Error::ResetRefused { .. })), "{result:?}");
    let repo = reopen(&fixture);
    assert_eq!(repo.refname_to_id(TOPIC_REF).unwrap(), tip);
    assert_eq!(repo.head().unwrap().target().unwrap(), tip);
}

#[test]
fn reset_refuses_a_detached_head() {
    let fixture = BareRemoteFixture::new("reset-detached");
    let (base, _, tip) = three_commit_history(&fixture);
    fixture.local.set_head_detached(tip).unwrap();

    let result = reset_branch(&repo_path(&fixture), &request(base, ResetMode::Soft));

    assert!(matches!(result, Err(Error::ResetRefused { .. })), "{result:?}");
    assert_eq!(reopen(&fixture).head().unwrap().target().unwrap(), tip);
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
    reset_branch(&repo_path(&fixture), &request(base, ResetMode::Hard)).unwrap();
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

#[test]
fn reset_hard_consequence_reports_no_blockers_for_a_dirty_worktree() {
    let fixture = BareRemoteFixture::new("reset-consequence-dirty");
    let (base, _, _) = three_commit_history(&fixture);
    fixture.dirty_worktree();

    let consequence =
        reset_hard_consequence(&repo_path(&fixture), MAIN_BRANCH, &base.to_string()).unwrap();

    assert!(!consequence.discarded_paths.is_empty());
    assert!(consequence.discarded_paths.contains(&TRACKED_FILE.to_string()));
    assert!(!consequence
        .blockers
        .iter()
        .any(|blocker| matches!(blocker, ConsequenceBlocker::DirtyWorktree)));
}
