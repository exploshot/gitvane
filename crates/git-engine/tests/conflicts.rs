use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process;

use git2::{build::CheckoutBuilder, Oid, Repository, Signature};
use shared_types::{ConflictResolution, ConflictResolutionChoice};

const EXPECTED_CONFLICT_COUNT: usize = 1;
const EXPECTED_HUNK_COUNT: usize = 1;
const CONFLICT_FILE: &str = "conflict.txt";
const SECOND_CONFLICT_DIR: &str = "conflict-dir";
const SECOND_CONFLICT_FILE: &str = "conflict-dir/second-conflict.txt";
const READONLY_DIR_MODE: u32 = 0o555;
const WRITABLE_DIR_MODE: u32 = 0o755;
const CONFLICT_MARKER: &[u8] = b"<<<<<<<";
const INITIAL_CONTENT: &str = "shared\n";
const OURS_CONTENT: &str = "ours\n";
const THEIRS_CONTENT: &str = "theirs\n";
const MERGED_CONTENT: &[u8] = b"merged\n";

struct Fixture {
    path: PathBuf,
    repo: Repository,
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

fn scratch_repo_path(name: &str) -> PathBuf {
    let mut path = std::env::temp_dir();
    path.push(format!("ngg-git-engine-test-conflicts-{name}-{}", process::id()));
    path
}

fn test_signature() -> Signature<'static> {
    Signature::now("Test Author", "author@example.test").expect("signature must be constructible")
}

fn write_file(repo_path: &Path, content: &str) {
    std::fs::write(repo_path.join(CONFLICT_FILE), content).expect("fixture file must be writable");
}

fn write_named_file(repo_path: &Path, file_name: &str, content: &str) {
    let file_path = repo_path.join(file_name);
    if let Some(parent) = file_path.parent() {
        std::fs::create_dir_all(parent).expect("fixture directory must be creatable");
    }
    std::fs::write(file_path, content).expect("fixture file must be writable");
}

struct ReadonlyDir {
    path: PathBuf,
}

impl ReadonlyDir {
    fn lock(path: PathBuf) -> Self {
        let mut permissions =
            std::fs::metadata(&path).expect("blocked directory must be readable").permissions();
        permissions.set_mode(READONLY_DIR_MODE);
        std::fs::set_permissions(&path, permissions).expect("blocked directory must be lockable");
        Self { path }
    }
}

impl Drop for ReadonlyDir {
    fn drop(&mut self) {
        if let Ok(metadata) = std::fs::metadata(&self.path) {
            let mut permissions = metadata.permissions();
            permissions.set_mode(WRITABLE_DIR_MODE);
            let _ = std::fs::set_permissions(&self.path, permissions);
        }
    }
}

fn stage(repo: &Repository) {
    let mut index = repo.index().expect("index must be readable");
    index.add_path(Path::new(CONFLICT_FILE)).expect("path must be stageable");
    index.write().expect("index must be writable");
}

fn stage_named_file(repo: &Repository, file_name: &str) {
    let mut index = repo.index().expect("index must be readable");
    index.add_path(Path::new(file_name)).expect("path must be stageable");
    index.write().expect("index must be writable");
}

fn commit(
    repo: &Repository,
    update_ref: Option<&str>,
    message: &str,
    parent: &git2::Commit<'_>,
) -> Oid {
    let mut index = repo.index().expect("index must be readable");
    let tree_oid = index.write_tree().expect("tree must be writable from index");
    let tree = repo.find_tree(tree_oid).expect("written tree must be findable");
    let signature = test_signature();
    repo.commit(update_ref, &signature, &signature, message, &tree, &[parent])
        .expect("commit must succeed")
}

fn build_fixture(name: &str) -> Fixture {
    let path = scratch_repo_path(name);
    let _ = std::fs::remove_dir_all(&path);
    std::fs::create_dir_all(&path).expect("scratch dir must be creatable");
    let repo = Repository::init(&path).expect("repository must be initializable");

    write_file(&path, INITIAL_CONTENT);
    stage(&repo);
    let signature = test_signature();
    let mut index = repo.index().expect("index must be readable");
    let base_tree_oid = index.write_tree().expect("tree must be writable from index");
    let base_tree = repo.find_tree(base_tree_oid).expect("base tree must be findable");
    let base_oid = repo
        .commit(Some("HEAD"), &signature, &signature, "base", &base_tree, &[])
        .expect("base commit must succeed");
    let base = repo.find_commit(base_oid).expect("base commit must be findable");

    write_file(&path, OURS_CONTENT);
    stage(&repo);
    commit(&repo, Some("HEAD"), "ours", &base);
    let ours =
        repo.head().expect("HEAD must be readable").peel_to_commit().expect("HEAD must peel");

    write_file(&path, THEIRS_CONTENT);
    stage(&repo);
    let theirs_oid = commit(&repo, Some("refs/heads/theirs"), "theirs", &base);
    let theirs = repo.find_commit(theirs_oid).expect("their commit must be findable");

    let mut checkout = CheckoutBuilder::new();
    checkout.force();
    repo.checkout_tree(ours.as_object(), Some(&mut checkout)).expect("ours must checkout");
    let annotated =
        repo.find_annotated_commit(theirs.id()).expect("their commit must be annotatable");
    repo.merge(&[&annotated], None, None).expect("merge must produce a conflict");

    drop(annotated);
    drop(theirs);
    drop(ours);
    drop(base);
    drop(base_tree);

    Fixture { path, repo }
}

fn build_two_conflict_fixture(name: &str) -> Fixture {
    let path = scratch_repo_path(name);
    let _ = std::fs::remove_dir_all(&path);
    std::fs::create_dir_all(&path).expect("scratch dir must be creatable");
    let repo = Repository::init(&path).expect("repository must be initializable");

    for file_name in [CONFLICT_FILE, SECOND_CONFLICT_FILE] {
        write_named_file(&path, file_name, INITIAL_CONTENT);
        stage_named_file(&repo, file_name);
    }
    let signature = test_signature();
    let mut index = repo.index().expect("index must be readable");
    let base_tree_oid = index.write_tree().expect("tree must be writable from index");
    let base_tree = repo.find_tree(base_tree_oid).expect("base tree must be findable");
    let base_oid = repo
        .commit(Some("HEAD"), &signature, &signature, "base", &base_tree, &[])
        .expect("base commit must succeed");
    let base = repo.find_commit(base_oid).expect("base commit must be findable");

    for file_name in [CONFLICT_FILE, SECOND_CONFLICT_FILE] {
        write_named_file(&path, file_name, OURS_CONTENT);
        stage_named_file(&repo, file_name);
    }
    commit(&repo, Some("HEAD"), "ours", &base);
    let ours =
        repo.head().expect("HEAD must be readable").peel_to_commit().expect("HEAD must peel");

    for file_name in [CONFLICT_FILE, SECOND_CONFLICT_FILE] {
        write_named_file(&path, file_name, THEIRS_CONTENT);
        stage_named_file(&repo, file_name);
    }
    let theirs_oid = commit(&repo, Some("refs/heads/theirs"), "theirs", &base);
    let theirs = repo.find_commit(theirs_oid).expect("their commit must be findable");

    let mut checkout = CheckoutBuilder::new();
    checkout.force();
    repo.checkout_tree(ours.as_object(), Some(&mut checkout)).expect("ours must checkout");
    let annotated =
        repo.find_annotated_commit(theirs.id()).expect("their commit must be annotatable");
    repo.merge(&[&annotated], None, None).expect("merge must produce conflicts");

    drop(annotated);
    drop(theirs);
    drop(ours);
    drop(base);
    drop(base_tree);

    Fixture { path, repo }
}

fn repo_path(fixture: &Fixture) -> &str {
    fixture.path.to_str().expect("scratch path must be valid UTF-8")
}

fn single_conflict(fixture: &Fixture) -> shared_types::MergeConflict {
    let conflicts =
        git_engine::get_merge_conflicts(repo_path(fixture)).expect("conflicts must enumerate");
    let population = conflicts.len();
    assert!(population >= 1, "expected at least one conflict, got {population}");
    assert_eq!(population, EXPECTED_CONFLICT_COUNT, "unexpected conflict count");
    conflicts.into_iter().next().expect("fixture conflict must be present")
}

fn assert_resolved(fixture: &Fixture, expected_content: &[u8]) {
    let mut index = fixture.repo.index().expect("index must be readable");
    index.read(true).expect("index must reload from disk");
    assert!(!index.has_conflicts(), "resolution must clear index conflict stages");

    let content =
        std::fs::read(fixture.path.join(CONFLICT_FILE)).expect("resolved file must be readable");
    assert_eq!(content, expected_content, "resolution must update the working file");
}

#[test]
fn get_merge_conflicts_exposes_all_three_stages_and_hunks() {
    let fixture = build_fixture("enumerate");
    let conflict = single_conflict(&fixture);

    assert_eq!(conflict.path, CONFLICT_FILE);
    assert_eq!(conflict.ancestor.expect("ancestor must exist").content, INITIAL_CONTENT.as_bytes());
    assert_eq!(conflict.ours.expect("ours must exist").content, OURS_CONTENT.as_bytes());
    assert_eq!(conflict.theirs.expect("theirs must exist").content, THEIRS_CONTENT.as_bytes());

    let hunk_population = conflict.hunks.len();
    assert!(hunk_population >= 1, "expected at least one conflict hunk, got {hunk_population}");
    assert_eq!(hunk_population, EXPECTED_HUNK_COUNT, "unexpected conflict hunk count");
    let hunk = conflict.hunks.into_iter().next().expect("fixture hunk must be present");
    assert_eq!(hunk.ancestor, None, "normal merge conflicts omit a diff3 ancestor hunk");
    assert_eq!(hunk.ours, OURS_CONTENT.as_bytes());
    assert_eq!(hunk.theirs, THEIRS_CONTENT.as_bytes());
}

#[test]
fn resolve_merge_conflicts_accepts_ours() {
    let fixture = build_fixture("ours");
    let conflict = single_conflict(&fixture);
    let resolutions =
        vec![ConflictResolution { path: conflict.path, choice: ConflictResolutionChoice::Ours }];

    git_engine::resolve_merge_conflicts(repo_path(&fixture), &resolutions)
        .expect("ours resolution must succeed");

    assert_resolved(&fixture, OURS_CONTENT.as_bytes());
}

#[test]
fn resolve_merge_conflicts_accepts_theirs() {
    let fixture = build_fixture("theirs");
    let conflict = single_conflict(&fixture);
    let resolutions =
        vec![ConflictResolution { path: conflict.path, choice: ConflictResolutionChoice::Theirs }];

    git_engine::resolve_merge_conflicts(repo_path(&fixture), &resolutions)
        .expect("theirs resolution must succeed");

    assert_resolved(&fixture, THEIRS_CONTENT.as_bytes());
}

#[test]
fn resolve_merge_conflicts_accepts_supplied_merged_content() {
    let fixture = build_fixture("merged");
    let conflict = single_conflict(&fixture);
    let resolutions = vec![ConflictResolution {
        path: conflict.path,
        choice: ConflictResolutionChoice::Merged { content: MERGED_CONTENT.to_vec() },
    }];

    git_engine::resolve_merge_conflicts(repo_path(&fixture), &resolutions)
        .expect("merged resolution must succeed");

    assert_resolved(&fixture, MERGED_CONTENT);
}

#[test]
fn resolve_merge_conflicts_rejects_path_traversal() {
    let fixture = build_fixture("traversal");
    let resolutions = vec![ConflictResolution {
        path: "../escape.txt".to_string(),
        choice: ConflictResolutionChoice::Ours,
    }];

    let err = git_engine::resolve_merge_conflicts(repo_path(&fixture), &resolutions)
        .expect_err("path traversal must be rejected");

    assert!(matches!(err, shared_errors::Error::Validation { .. }));
}

#[test]
fn resolve_merge_conflicts_leaves_index_conflicted_when_checkout_fails() {
    let fixture = build_two_conflict_fixture("atomic-checkout-failure");
    let blocked_dir = fixture.path.join(SECOND_CONFLICT_DIR);
    let blocked_path = fixture.path.join(SECOND_CONFLICT_FILE);
    std::fs::remove_file(&blocked_path).expect("second conflict file must be removable");
    let readonly_dir = ReadonlyDir::lock(blocked_dir);

    let resolutions = vec![
        ConflictResolution {
            path: CONFLICT_FILE.to_string(),
            choice: ConflictResolutionChoice::Ours,
        },
        ConflictResolution {
            path: SECOND_CONFLICT_FILE.to_string(),
            choice: ConflictResolutionChoice::Ours,
        },
    ];

    let result = git_engine::resolve_merge_conflicts(repo_path(&fixture), &resolutions);
    assert!(result.is_err(), "checkout must fail when the target directory is read-only");

    drop(readonly_dir);

    let conflicts =
        git_engine::get_merge_conflicts(repo_path(&fixture)).expect("conflicts must enumerate");
    let population = conflicts.len();
    assert!(population >= 2, "expected at least two conflicts, got {population}");
    assert!(conflicts.iter().any(|conflict| conflict.path == CONFLICT_FILE));
    assert!(conflicts.iter().any(|conflict| conflict.path == SECOND_CONFLICT_FILE));

    let first_content = std::fs::read(fixture.path.join(CONFLICT_FILE))
        .expect("first conflict file must be readable");
    assert!(first_content.windows(CONFLICT_MARKER.len()).any(|window| window == CONFLICT_MARKER));
}
